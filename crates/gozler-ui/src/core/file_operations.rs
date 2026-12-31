//! File operations' presentation decisions (DESIGN.md: File operations): the
//! texts that the page, the status bar and the dialogs share, and the speed,
//! which the window works out from the counts it polls, because the engine
//! reports counts only.
//!
//! The engine's queue owns the operations, their order and which ones wait;
//! this module only words what the queue reports.

pub(super) mod batch;
#[cfg(windows)]
pub(crate) mod cost;
mod devices;
mod drive_row;
pub(crate) mod failed;
mod layout;
pub(crate) mod page;
pub(crate) mod retries;
#[cfg(windows)]
pub(crate) mod transfer;
pub(crate) mod unseen;
#[cfg(windows)]
pub(crate) use drive_row::{DriveMetrics, DriveRow};
#[cfg(windows)]
pub(crate) use layout::{FactRects, Labels, Layout, LineRects, Metrics, Parts, SilentParts};

use super::captions::{BoxButton, Guard, Question, QuestionBody};
use super::commands::{Mark, MenuNode};
use super::glyph::Glyph;
use super::header_sort::HeaderSort;
use super::panel::{join, same_folder};
use super::text::{Numbers, Strings, bytes, name_of, without_access_key};
use super::unlock::{ACCESS_DENIED, Words};
use gozler_fileops::names::fold;
use gozler_fileops::{
    Destination, End, InUse, Listed, Lookup, NoFit, Operation, OperationId, Outcome, Reason,
    Refusal, Request, Running, Skipped, SourcesFolder, State, Total, Wait, parent_of,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Stands in where the engine has no facts, so no operation has a cost.
#[cfg(not(windows))]
pub(crate) mod cost {
    use super::Words;
    use super::page::Value;

    #[derive(Debug)]
    pub(crate) enum Cost {}

    #[derive(Debug)]
    pub(crate) struct Line {
        pub(crate) text: String,
    }

    impl Cost {
        pub(crate) fn replaces(&self, _: &Words, _: bool) -> Line {
            match *self {}
        }

        pub(super) fn uses_value(&self, _: &Words) -> Value {
            match *self {}
        }
    }
}

pub(crate) fn policy_name(strings: &Strings, policy: gozler_fileops::Policy) -> &str {
    use gozler_fileops::Policy;
    strings.text(match policy {
        Policy::UpdateChanged => "copy_policy.update_changed",
        Policy::UpdateNewer => "copy_policy.update_newer",
        Policy::KeepBoth => "copy_policy.keep_both",
        Policy::Skip => "copy_policy.skip",
        Policy::Replace => "file_operations.replace",
    })
}

pub(crate) fn policy_names(strings: &Strings) -> [&str; 4] {
    gozler_fileops::Policy::ALL.map(|policy| policy_name(strings, policy))
}

/// How far back the speed looks: long enough that one slow file does not
/// make the speed jump, short enough that a change shows within seconds.
const SPEED_SPAN: Duration = Duration::from_secs(5);

/// How long the counts must run before a speed shows, because two polls
/// half a second apart give a speed that jumps.
const SPEED_START: Duration = Duration::from_secs(1);

/// The counts of one running operation as the window polled them, from
/// which it works out the speed.
#[derive(Debug, Default)]
pub(crate) struct Meter {
    samples: VecDeque<Sample>,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Instant,
    items: u64,
    bytes: u64,
    calls: u64,
}

/// What an operation does in a second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Speed {
    /// Only the time left of work without bytes needs it.
    pub(crate) items: f64,
    pub(crate) bytes: f64,
    pub(crate) iops: f64,
}

impl Meter {
    /// Adds the counts of `running`, polled `at`.
    pub(crate) fn record(&mut self, at: Instant, running: &Running) {
        self.samples.push_back(Sample {
            at,
            items: running.items,
            bytes: running.bytes,
            calls: running.calls,
        });
        while let Some(first) = self.samples.front()
            && at.duration_since(first.at) > SPEED_SPAN
        {
            self.samples.pop_front();
        }
    }

    /// Forgets the counts, so a paused operation's speed starts again when
    /// it resumes instead of counting the pause.
    pub(crate) fn clear(&mut self) {
        self.samples.clear();
    }

    /// The speed over the last [`SPEED_SPAN`], once the counts have run for
    /// [`SPEED_START`].
    pub(crate) fn speed(&self) -> Option<Speed> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let span = last.at.duration_since(first.at);
        if span < SPEED_START {
            return None;
        }
        let rate =
            |of: fn(&Sample) -> u64| of(last).saturating_sub(of(first)) as f64 / span.as_secs_f64();
        Some(Speed {
            items: rate(|sample| sample.items),
            bytes: rate(|sample| sample.bytes),
            iops: rate(|sample| sample.calls),
        })
    }
}

/// "177 IOPS".
pub(crate) fn iops_text(strings: &Strings, numbers: &dyn Numbers, iops: f64) -> String {
    let number = numbers.integer(iops.round() as u64);
    strings.format("file_operations.iops", &[&number])
}

/// A speed in bytes, as "5.10 MB/s".
pub(crate) fn bytes_per_second(strings: &Strings, numbers: &dyn Numbers, speed: f64) -> String {
    strings.format(
        "file_operations.per_second",
        &[&bytes(strings, numbers, speed as u64)],
    )
}

#[derive(Debug, PartialEq)]
pub(crate) struct Rows {
    entries: Vec<Row>,
    positions: HashMap<OperationId, usize>,
    movable: Vec<usize>,
}

impl From<Vec<Row>> for Rows {
    fn from(entries: Vec<Row>) -> Self {
        Self {
            positions: entries
                .iter()
                .enumerate()
                .map(|(at, row)| (row.id, at))
                .collect(),
            movable: entries
                .iter()
                .enumerate()
                .filter(|(_, row)| row.movable)
                .map(|(at, _)| at)
                .collect(),
            entries,
        }
    }
}

impl std::ops::Deref for Rows {
    type Target = [Row];

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl Rows {
    pub(crate) fn position(&self, id: OperationId) -> Option<usize> {
        self.positions.get(&id).copied()
    }

    pub(crate) fn same_order(&self, other: &Self) -> bool {
        (self.iter().map(|row| row.id)).eq(other.iter().map(|row| row.id))
    }
}

pub(crate) fn is_transfer(request: &Request) -> bool {
    request.is_transfer()
}

pub(crate) fn is_delete(request: &Request) -> bool {
    matches!(request, Request::Delete { .. })
}

/// How far one operation is, as the page's bars and their texts show it.
#[derive(Debug, PartialEq)]
pub(crate) struct Card {
    /// Stops bar animation for manual Pause and priority admission alike.
    pub(crate) paused: bool,
    /// The current file; while there is none, the one selected entry, or
    /// empty for more.
    pub(crate) file: String,
    /// The current file's full source path, and its destination path.
    pub(crate) file_tip: String,
    /// The current file's bar; `None` for a delete and a move by rename,
    /// which move no data.
    pub(crate) file_bar: Option<Bar>,
    pub(crate) file_bytes: String,
    pub(crate) total_bar: Bar,
    /// "3,812 of 31,233 files", or "6,240 deleted".
    pub(crate) items: String,
    /// "1.11 GB of 9.27 GB", or empty when no bytes move.
    pub(crate) bytes: String,
}

/// `done` of `total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Measure {
    pub(crate) done: u64,
    pub(crate) total: u64,
}

impl Measure {
    /// The whole percent done, rounded down, so 100 % shows only at the end.
    pub(crate) fn percent(self) -> u64 {
        if self.total == 0 {
            return 0;
        }
        u64::try_from(u128::from(self.done.min(self.total)) * 100 / u128::from(self.total))
            .expect("a percentage is at most 100")
    }

    /// The place in the bar that `done` reaches, of [`Gap::WHOLE`].
    fn share(self) -> u64 {
        let done = u128::from(self.done.min(self.total)) * u128::from(Gap::WHOLE);
        u64::try_from(done / u128::from(self.total.max(1)))
            .expect("a share is at most the whole bar")
    }
}

/// Progress whose total may not yet be known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bar {
    /// With its percentage beside it.
    Measured(Measure),
    /// The total is unknown, or combines incomparable units.
    Moving,
}

/// The piece of a progress bar that belongs to work whose location stopped
/// answering, as places in the bar from 0 to [`Gap::WHOLE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Gap {
    pub(crate) start: u64,
    /// Where the work that waits ends; the work up to `end` goes on again.
    pub(crate) stuck: u64,
    pub(crate) end: u64,
    /// Where the work done after the piece ends.
    pub(crate) done: u64,
}

impl Gap {
    pub(crate) const WHOLE: u64 = 1000;

    /// Everything that `bar` has left waits.
    pub(crate) fn rest(bar: Bar) -> Gap {
        Gap {
            start: match bar {
                Bar::Measured(measure) => measure.share(),
                Bar::Moving => 0,
            },
            stuck: Gap::WHOLE,
            end: Gap::WHOLE,
            done: Gap::WHOLE,
        }
    }
}

/// What the taskbar button shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taskbar {
    None,
    Measured(Measure),
    /// No running operation knows its total.
    Moving,
    /// Every running operation is paused or waits for a location that does
    /// not answer.
    Paused(Measure),
    /// Files failed while the window was behind another one.
    Failed,
}

/// One row of the queue list.
#[derive(Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) id: OperationId,
    pub(crate) glyph: Glyph,
    /// A transfer that waits, which the person can put elsewhere in the
    /// queue, or one that runs, which it can go before. Not one whose drive
    /// went away, because the queue lets nothing go before that.
    pub(crate) movable: bool,
    /// Why the operation cannot go on now, while its location does not
    /// answer ([`stuck`]).
    pub(crate) stuck: Option<String>,
    /// The texts of the [`page::columns`] of its list.
    pub(crate) cells: Vec<String>,
}

/// What the person can do to the transfer that the status bar shows, from its
/// menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueAction {
    Pause,
    Resume,
    Cancel,
    /// Shows the files that were not done.
    Report,
}

impl QueueAction {
    pub(crate) const ALL: [QueueAction; 4] = [
        QueueAction::Pause,
        QueueAction::Resume,
        QueueAction::Cancel,
        QueueAction::Report,
    ];

    /// Its ID in the context menu, which is never 0.
    pub(crate) fn id(self) -> u16 {
        let index = QueueAction::ALL
            .iter()
            .position(|action| *action == self)
            .expect("every action is in ALL");
        u16::try_from(index).expect("ALL is short") + 1
    }

    pub(crate) fn from_id(id: u16) -> Option<QueueAction> {
        QueueAction::ALL
            .get(usize::from(id).checked_sub(1)?)
            .copied()
    }

    fn label(self) -> &'static str {
        match self {
            QueueAction::Pause => "file_operations.menu_pause",
            QueueAction::Resume => "file_operations.menu_resume",
            QueueAction::Cancel => "file_operations.menu_cancel",
            QueueAction::Report => "file_operations.report",
        }
    }

    pub(crate) fn glyph(self) -> Glyph {
        match self {
            QueueAction::Pause => Glyph::Pause,
            QueueAction::Resume => Glyph::Play,
            QueueAction::Cancel => Glyph::Cancel,
            QueueAction::Report => Glyph::Document,
        }
    }
}

/// Where a row dropped at `gap`, a place between the rows, lands: the gap
/// before the next running or waiting operation, or the end of their order.
pub(crate) fn landing(rows: &Rows, gap: usize) -> (usize, Option<OperationId>) {
    match rows
        .movable
        .get(rows.movable.partition_point(|&at| at < gap))
    {
        Some(&index) => (index, Some(rows[index].id)),
        None => {
            let after = rows.movable.last().map_or(gap, |last| last + 1);
            (after, None)
        }
    }
}

/// Whether putting `id` before `before` leaves its order unchanged.
pub(crate) fn stays_in_place(rows: &Rows, id: OperationId, before: Option<OperationId>) -> bool {
    let next = rows
        .position(id)
        .filter(|at| rows.movable.binary_search(at).is_ok())
        .and_then(|at| {
            rows.movable
                .get(rows.movable.partition_point(|&next| next <= at))
        })
        .map(|&at| rows[at].id);
    before == Some(id) || before == next
}

/// The place before which Move up or Move down puts `id`,
/// or `None` when it is first or last already. The
/// inner `None` is the end of the queue.
pub(crate) fn move_step(rows: &Rows, id: OperationId, up: bool) -> Option<Option<OperationId>> {
    let index = rows.movable.binary_search(&rows.position(id)?).ok()?;
    if up {
        Some(Some(rows[*rows.movable.get(index.checked_sub(1)?)?].id))
    } else {
        rows.movable.get(index + 1)?;
        Some(rows.movable.get(index + 2).map(|&at| rows[at].id))
    }
}

/// The nodes of a context menu of `actions`.
pub(crate) fn menu_nodes(strings: &Strings, actions: &[QueueAction]) -> Vec<MenuNode> {
    (actions.iter())
        .map(|action| MenuNode::Item {
            id: action.id(),
            text: strings.text(action.label()).to_owned(),
            mark: Mark::None,
            glyph: Some(action.glyph()),
        })
        .collect()
}

/// The icon of an operation of the kind of `request`.
pub(crate) fn glyph_of(request: &Request) -> Glyph {
    match request {
        _ if renamed(request).is_some() => Glyph::Rename,
        Request::Rename { .. } => Glyph::Rename,
        Request::Copy { .. } => Glyph::CopyTo,
        Request::Synchronize { .. } => Glyph::Refresh,
        Request::Move { .. } => Glyph::MoveToFolder,
        Request::Delete { .. } => Glyph::Delete,
        Request::NewFolder { .. } => Glyph::Folder,
    }
}

/// The entry and its new name when `request` renames one entry in its own
/// folder: a move to a new name, as `F6` with one makes (DESIGN.md: Copy and
/// Move), or a batch of that entry alone whose new name is kept as asked, as
/// Rename makes (DESIGN.md: Rename). A batch that numbers a taken name can
/// give another name, so it does not read as one.
fn renamed(request: &Request) -> Option<(String, String)> {
    match request {
        Request::Move {
            sources,
            destination: Destination::Named { folder, name },
            ..
        } => {
            let [source] = sources.as_slice() else {
                return None;
            };
            let source = text_of(source);
            (same_folder(parent_of(&source), &text_of(folder)))
                .then(|| (source, name.to_string_lossy().into_owned()))
        }
        Request::Rename {
            entries,
            in_use: InUse::Fail,
        } => {
            let [entry] = entries.as_slice() else {
                return None;
            };
            let name = text_of(&entry.name);
            (!name.contains('\\')).then(|| (text_of(&entry.path), name))
        }
        _ => None,
    }
}

/// The icons the queue list shows, in the order [`icon_index`] numbers.
pub(crate) const ROW_GLYPHS: [Glyph; 9] = [
    Glyph::Refresh,
    Glyph::CopyTo,
    Glyph::MoveToFolder,
    Glyph::Delete,
    Glyph::Rename,
    Glyph::Folder,
    Glyph::Recent,
    Glyph::Pause,
    Glyph::Warning,
];

/// The index of the icon of `row` in the queue list, which holds
/// [`ROW_GLYPHS`] in the text's colour, then all of them in yellow.
pub(crate) fn icon_index(row: &Row) -> usize {
    let glyph = ROW_GLYPHS
        .iter()
        .position(|glyph| *glyph == row.glyph)
        .expect("every operation's glyph is a row glyph");
    if row.glyph == Glyph::Warning {
        ROW_GLYPHS.len() + glyph
    } else {
        glyph
    }
}

/// The words of one kind of operation.
struct Kind {
    /// "Copy".
    name: &'static str,
    /// "Copying", before the current file.
    doing: &'static str,
}

fn kind_of(request: &Request) -> Kind {
    let kind = |name, doing| Kind { name, doing };
    match request {
        _ if renamed(request).is_some() => {
            kind("file_operations.rename", "file_operations.renaming")
        }
        Request::Rename { .. } => kind("file_operations.rename", "file_operations.renaming"),
        Request::Copy { .. } => kind("file_operations.copy", "file_operations.copying"),
        Request::Move { .. } => kind("file_operations.move", "file_operations.moving"),
        Request::Synchronize { .. } => kind("sync.synchronize", "sync.synchronizing"),
        Request::Delete { .. } => kind("file_operations.delete", "file_operations.deleting"),
        Request::NewFolder { .. } => kind("file_operations.new_folder", "file_operations.creating"),
    }
}

fn doing(request: &Request, running: &Running) -> &'static str {
    if running.phase == gozler_fileops::RunningPhase::Comparing {
        "sync.comparing"
    } else {
        kind_of(request).doing
    }
}

/// Where an operation reads and where it writes.
#[derive(Debug, PartialEq)]
struct Ends {
    from: String,
    to: Option<String>,
}

pub(crate) fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The whole path that an operation writes to: the destination folder of a
/// copy, a move and a synchronization, and the new path of a rename.
fn target_of(request: &Request) -> Option<String> {
    if let Some((path, name)) = renamed(request) {
        return Some(join(parent_of(&path), &name));
    }
    match request {
        Request::Copy { destination, .. } | Request::Move { destination, .. } => {
            Some(text_of(&destination.path()))
        }
        Request::Synchronize { destination, .. } => Some(text_of(destination)),
        Request::Delete { .. } | Request::Rename { .. } | Request::NewFolder { .. } => None,
    }
}

/// The folder that holds an operation's `count` sources: "Several folders"
/// when they are on different drives or servers, and their count, "4,210
/// items", until the queue has worked the folder out.
fn sources_text(
    strings: &Strings,
    numbers: &dyn Numbers,
    folder: &SourcesFolder,
    count: usize,
) -> String {
    match folder {
        SourcesFolder::Shared(folder) => folder.clone(),
        SourcesFolder::Several => strings.text("file_operations.several_folders").to_owned(),
        SourcesFolder::Pending => {
            strings.count("file_operations.size_items", count as u64, numbers, &[])
        }
    }
}

/// Where an operation reads and writes, which stays the same for the whole
/// operation: a copy, a move, a delete and a batch rename read from the
/// folder that holds their entries, also for one.
fn card_ends(strings: &Strings, numbers: &dyn Numbers, operation: &Operation) -> Ends {
    let from = |count: usize| sources_text(strings, numbers, &operation.folder, count);
    match &*operation.request {
        Request::Copy {
            sources,
            destination,
            ..
        }
        | Request::Move {
            sources,
            destination,
            ..
        } => Ends {
            from: from(sources.len()),
            to: Some(text_of(&destination.path())),
        },
        Request::Delete { sources } => Ends {
            from: from(sources.len()),
            to: None,
        },
        Request::Rename { entries, .. } => Ends {
            from: from(entries.len()),
            to: None,
        },
        Request::Synchronize {
            source,
            destination,
            ..
        } => Ends {
            from: text_of(source),
            to: Some(text_of(destination)),
        },
        Request::NewFolder { path } => Ends {
            from: text_of(path),
            to: None,
        },
    }
}

fn card_for(strings: &Strings, numbers: &dyn Numbers, operation: &Operation) -> Card {
    let total = match &operation.state {
        State::Running(running) => return card(strings, numbers, operation, running),
        State::Prepared(prepared) => prepared.total,
        State::Waiting { total, .. } => *total,
        _ => None,
    };
    let (total_bar, items, bytes) = match &operation.state {
        State::Ended(outcome) => (
            Bar::Measured(Measure { done: 1, total: 1 }),
            strings.count("file_operations.done", outcome.completed, numbers, &[]),
            bytes(strings, numbers, outcome.bytes),
        ),
        _ => (
            total.map_or(Bar::Moving, |total| {
                Bar::Measured(Measure {
                    done: 0,
                    total: if total.bytes > 0 {
                        total.bytes
                    } else {
                        total.items
                    },
                })
            }),
            String::new(),
            String::new(),
        ),
    };
    Card {
        paused: false,
        file: String::new(),
        file_tip: String::new(),
        file_bar: None,
        file_bytes: String::new(),
        total_bar,
        items,
        bytes,
    }
}

/// Whether a running operation's progress is in bytes: a copy or a move
/// across volumes with data to move. A move by rename and a copy of empty
/// files count their entries.
pub(super) fn moves_bytes(running: &Running) -> bool {
    running.phase != gozler_fileops::RunningPhase::Synchronizing
        && !running.renames
        && running.total.is_some_and(|total| total.bytes > 0)
}

/// What a running operation has done, and its total; `None` without a
/// total. Each count done is at most its total, because gozlerd's total can
/// miss entries, such as those a delete removed before gozlerd answered.
fn done_of(running: &Running) -> Option<(Total, Total)> {
    let total = running.total?;
    let done = Total {
        items: running.items.min(total.items),
        bytes: (running.bytes + running.passed).min(total.bytes),
    };
    Some((done, total))
}

/// How much of a running operation is done: its bytes where it moves bytes,
/// otherwise its entries, and nothing measured without a total.
fn measure_of(running: &Running) -> Option<Measure> {
    let (done, total) = done_of(running)?;
    Some(if moves_bytes(running) {
        Measure {
            done: done.bytes,
            total: total.bytes,
        }
    } else {
        Measure {
            done: done.items,
            total: total.items,
        }
    })
}

/// Every running operation's progress together, as File Explorer shows its
/// copies on the taskbar button: measured while any running operation
/// knows its total, moving while none does.
pub(crate) fn taskbar(operations: &[Operation]) -> Taskbar {
    let running: Vec<&Running> = operations
        .iter()
        .filter_map(|operation| match retries::state(operation) {
            State::Running(running) => Some(running),
            _ => None,
        })
        .collect();
    if running.is_empty() {
        return Taskbar::None;
    }
    let measured: Vec<Measure> = running.iter().filter_map(|r| measure_of(r)).collect();
    if measured.is_empty() {
        return if running.iter().any(|r| r.is_active()) {
            Taskbar::Moving
        } else {
            // The whole button, because no share is known.
            Taskbar::Paused(Measure { done: 1, total: 1 })
        };
    }
    // In thousandths of each operation, so a small copy beside a large
    // one still moves the bar.
    let done: u64 = measured
        .iter()
        .map(|m| u128::from(m.done) * 1000 / u128::from(m.total.max(1)))
        .map(|done| done as u64)
        .sum();
    let total = Measure {
        done,
        total: 1000 * measured.len() as u64,
    };
    if running.iter().all(|r| !r.is_active()) {
        Taskbar::Paused(total)
    } else {
        Taskbar::Measured(total)
    }
}

fn card(
    strings: &Strings,
    numbers: &dyn Numbers,
    operation: &Operation,
    running: &Running,
) -> Card {
    let measure = measure_of(running);
    let (file, file_tip, file_bar) = match &running.current {
        Some(current) => {
            let source = text_of(&current.source);
            let tip = match &current.destination {
                Some(destination) => format!("{source}\n→ {}", text_of(destination)),
                None => source.clone(),
            };
            let bar = current
                .destination
                .is_some()
                .then_some(Bar::Measured(Measure {
                    done: current.done,
                    total: current.size,
                }));
            (source, tip, bar)
        }
        // A delete and a move by rename report no current file, so the
        // line names their one selected entry, as it does before a copy's
        // first file.
        None => {
            let one = match &*operation.request {
                Request::Copy { sources, .. }
                | Request::Move { sources, .. }
                | Request::Delete { sources } => match sources.as_slice() {
                    [one] => text_of(one),
                    _ => String::new(),
                },
                Request::Rename { entries, .. } => match entries.as_slice() {
                    [one] => text_of(&one.path),
                    _ => String::new(),
                },
                Request::NewFolder { .. } | Request::Synchronize { .. } => String::new(),
            };
            (
                one.clone(),
                one,
                moves_bytes(running).then_some(Bar::Moving),
            )
        }
    };
    let (items, bytes_text) = counts(strings, numbers, &operation.request, running);
    Card {
        paused: held(running).is_some(),
        file,
        file_tip,
        file_bytes: match file_bar {
            Some(Bar::Measured(m)) => strings.format(
                "file_operations.bytes_of",
                &[
                    &bytes(strings, numbers, m.done),
                    &bytes(strings, numbers, m.total),
                ],
            ),
            Some(Bar::Moving) => strings.text("file_operations.total_unknown").to_owned(),
            None => String::new(),
        },
        file_bar,
        total_bar: measure.map_or(Bar::Moving, Bar::Measured),
        items,
        bytes: bytes_text,
    }
}

fn held(running: &Running) -> Option<&'static str> {
    if running.paused {
        Some("file_operations.paused")
    } else if running.yielded {
        Some("file_operations.waiting")
    } else {
        None
    }
}

/// Why `running` cannot go on now: its location does not answer. A pause
/// holds it first.
fn stuck(strings: &Strings, request: &Request, running: &Running) -> Option<String> {
    let location = running.waiting_for.as_ref()?;
    held(running)
        .is_none()
        .then(|| not_answering(strings, request, location))
}

fn not_answering(strings: &Strings, request: &Request, location: &Path) -> String {
    let key = match request {
        Request::Copy { .. } => "file_operations.copy_waits",
        _ => "file_operations.transfer_waits",
    };
    strings.format(key, &[&text_of(location)])
}

/// What the status bar says of `operation`, a transfer that has not ended.
pub(crate) fn transfer_caption(
    words: &Words,
    operation: &StatusOperation,
    speed: Option<Speed>,
    batch: &batch::Batch,
) -> Option<super::status_transfer::Caption> {
    use super::captions::JobProgress;
    use super::status_transfer::Caption;
    let (strings, numbers) = (words.strings, words.numbers);
    let (request, state, paused) = match operation {
        StatusOperation::Running {
            request, running, ..
        } => (
            request,
            if stuck(strings, request, running).is_some() {
                "operations_page.is_blocked"
            } else {
                held(running).unwrap_or_else(|| doing(request, running))
            },
            Some(running.paused),
        ),
        StatusOperation::Pending { request, phase, .. } => (request, phase.text(), None),
        StatusOperation::Summary { .. } => return None,
    };
    let kind = kind_of(request).name;
    let active =
        matches!(operation, StatusOperation::Running { running, .. } if running.is_active());
    let activity = if active {
        strings.format(
            "file_operations.running_label",
            &[strings.text(state), &page::subject(words, request)],
        )
    } else {
        strings.format(
            "file_operations.state_label",
            &[strings.text(kind), strings.text(state)],
        )
    };
    let (progress, percent) = match batch.bar() {
        _ if matches!(
            operation,
            StatusOperation::Pending {
                phase: Pending::Review,
                ..
            }
        ) =>
        {
            (JobProgress::None, String::new())
        }
        Bar::Measured(m) => (
            JobProgress::Measured {
                done: m.done,
                total: m.total,
            },
            strings.format("file_operations.percent", &[&m.percent().to_string()]),
        ),
        Bar::Moving => (
            JobProgress::Unmeasured,
            strings.text("file_operations.total_unknown").to_owned(),
        ),
    };
    let gap = batch.gap();
    let progress = match (progress, gap) {
        (JobProgress::Unmeasured, Some(gap)) if gap.end < Gap::WHOLE => JobProgress::Unmeasured,
        (JobProgress::Unmeasured | JobProgress::Measured { .. }, Some(gap)) => {
            JobProgress::Measured {
                done: gap.done,
                total: Gap::WHOLE,
            }
        }
        (progress, _) => progress,
    };
    let rate = speed.filter(|_| active);
    let left = match operation {
        StatusOperation::Running { running, .. } => {
            rate.and_then(|speed| page::remaining(running, speed))
        }
        _ => None,
    };
    Some(Caption {
        id: operation.id(),
        activity,
        brief: strings.text(state).to_owned(),
        glyph: Some(glyph_of(request)),
        progress,
        gap,
        paused: matches!(operation, StatusOperation::Running { running, .. } if held(running).is_some()),
        percent,
        left: left.map_or_else(String::new, |time| {
            strings.format("operations_page.time", &[&page::time_text(words, time)])
        }),
        byte_rate: rate.map_or_else(String::new, |s| bytes_per_second(strings, numbers, s.bytes)),
        iops: rate.map_or_else(String::new, |s| iops_text(strings, numbers, s.iops)),
        pause: paused.map(|paused| {
            if paused {
                QueueAction::Resume
            } else {
                QueueAction::Pause
            }
        }),
        cancel: operation.can_cancel().then_some(QueueAction::Cancel),
        report: None,
        summary_tip: (batch.waits()).map_or_else(String::new, |(request, location)| {
            not_answering(strings, request, location)
        }),
    })
}

/// What the status bar says once transfers ended and left files alone, which
/// is no failure: `report` is the newest of them, and `says` counts the files.
pub(crate) fn kept_caption(
    words: &Words,
    report: &Operation,
    says: String,
) -> super::status_transfer::Caption {
    let kind = words.text(kind_of(&report.request).name);
    let activity = (words.strings).format("file_operations.state_label", &[&kind, &says]);
    super::status_transfer::Caption {
        id: report.id,
        activity,
        brief: says,
        glyph: Some(glyph_of(&report.request)),
        progress: super::captions::JobProgress::None,
        gap: None,
        paused: false,
        percent: String::new(),
        left: String::new(),
        byte_rate: String::new(),
        iops: String::new(),
        pause: None,
        cancel: None,
        report: Some(QueueAction::Report),
        summary_tip: String::new(),
    }
}

fn counts(
    strings: &Strings,
    numbers: &dyn Numbers,
    request: &Request,
    running: &Running,
) -> (String, String) {
    match done_of(running) {
        Some((done, total)) => (
            strings.count(
                "file_operations.items_of",
                total.items,
                numbers,
                &[&numbers.integer(done.items)],
            ),
            if !running.renames && total.bytes > 0 {
                strings.format(
                    "file_operations.bytes_of",
                    &[
                        &bytes(strings, numbers, done.bytes),
                        &bytes(strings, numbers, total.bytes),
                    ],
                )
            } else {
                String::new()
            },
        ),
        None => (
            items_done(strings, numbers, request, running.items),
            String::new(),
        ),
    }
}

/// A speed in entries, as "120 items/s".
fn items_per_second(strings: &Strings, numbers: &dyn Numbers, speed: Speed) -> String {
    strings.count(
        "file_operations.items_per_second",
        speed.items.round() as u64,
        numbers,
        &[],
    )
}

/// The items a running operation without a total has done: "6,240
/// deleted", "6,240 copied"; nothing for a rename or a new folder, which is
/// one step, nor for a batch rename, which prepare always gives a total.
fn items_done(strings: &Strings, numbers: &dyn Numbers, request: &Request, items: u64) -> String {
    let key = match request {
        _ if renamed(request).is_some() => return String::new(),
        Request::Copy { .. } => "file_operations.copied",
        Request::Move { .. } => "file_operations.moved",
        Request::Delete { .. } => "file_operations.deleted",
        Request::Synchronize { .. } => "sync.processed",
        Request::NewFolder { .. } | Request::Rename { .. } => return String::new(),
    };
    strings.count(key, items, numbers, &[])
}

pub(crate) type LastEnded = (OperationId, Completion);

/// The status retains counts and at most two paths, independently of the
/// selected entries and the report's potentially large failure list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Completion {
    kind: Completed,
    end: End,
    items: u64,
    /// The bytes of the files done, which a delete's line shows.
    bytes: u64,
    failed: u64,
    /// How gozlerd's answer about the largest files fell short, so the
    /// status says that the copy went on without it.
    lookup: Option<Lookup>,
    /// Keep both can have given an entry a numbered name, which the window
    /// does not know.
    numbered: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Completed {
    Copy(PathBuf),
    Move(PathBuf),
    Synchronize(PathBuf),
    Rename {
        source: String,
        name: String,
    },
    /// A batch rename.
    Renames,
    Delete,
    NewFolder(PathBuf),
}

impl Completion {
    pub(crate) fn of(request: &Request, outcome: &Outcome) -> Self {
        let kind = match request {
            _ if renamed(request).is_some() => {
                let (source, name) = renamed(request).expect("the request is a rename");
                Completed::Rename { source, name }
            }
            Request::Copy { destination, .. } => Completed::Copy(destination.path()),
            Request::Move { destination, .. } => Completed::Move(destination.path()),
            Request::Synchronize { destination, .. } => Completed::Synchronize(destination.clone()),
            Request::Delete { .. } => Completed::Delete,
            Request::Rename { .. } => Completed::Renames,
            Request::NewFolder { path } => Completed::NewFolder(path.clone()),
        };
        Self {
            kind,
            end: outcome.end.clone(),
            items: outcome.completed,
            bytes: outcome.bytes,
            failed: outcome.listed.len() as u64,
            lookup: outcome.shortfalls.lookup,
            numbered: request.policy() == Some(gozler_fileops::Policy::KeepBoth),
        }
    }
}

/// A status snapshot. Operations owns which live work or retained outcome
/// remains visible; transfers retain only reports the person has not cleared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StatusOperation {
    Summary {
        id: OperationId,
        completion: Completion,
    },
    Pending {
        id: OperationId,
        request: Arc<Request>,
        phase: Pending,
    },
    Running {
        id: OperationId,
        request: Arc<Request>,
        running: Running,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pending {
    Preparing,
    /// Windows asks the person for administrator rights.
    Asking,
    Waiting,
    Review,
}

impl Pending {
    fn text(self) -> &'static str {
        match self {
            Pending::Preparing => "file_operations.preparing",
            Pending::Asking => "operations_page.asks",
            Pending::Waiting => "file_operations.waiting",
            Pending::Review => "sync.review",
        }
    }
}

impl StatusOperation {
    pub(crate) fn succeeded(&self) -> bool {
        match self {
            Self::Summary { completion, .. } => {
                completion.end == End::Complete && completion.failed == 0
            }
            Self::Pending { .. } | Self::Running { .. } => false,
        }
    }

    pub(crate) fn id(&self) -> OperationId {
        match self {
            StatusOperation::Summary { id, .. }
            | StatusOperation::Running { id, .. }
            | StatusOperation::Pending { id, .. } => *id,
        }
    }

    pub(crate) fn can_cancel(&self) -> bool {
        matches!(self, Self::Pending { .. } | Self::Running { .. })
    }

    /// Whether it ended and its line says how gozlerd's answer about the
    /// largest files fell short.
    pub(crate) fn reports_lookup(&self) -> bool {
        match self {
            Self::Summary { completion, .. } => completion.lookup.is_some(),
            Self::Pending { .. } | Self::Running { .. } => false,
        }
    }

    pub(crate) fn is_transfer(&self) -> bool {
        let request = match self {
            Self::Summary { completion, .. } => {
                return matches!(
                    completion.kind,
                    Completed::Copy(_)
                        | Completed::Move(_)
                        | Completed::Synchronize(_)
                        | Completed::Rename { .. }
                        | Completed::Renames
                );
            }
            Self::Running { request, .. } | Self::Pending { request, .. } => request,
        };
        is_transfer(request)
    }

    /// What runs or waits among `operations`, else `ended`, the one that
    /// ended last. An ended operation can stay in the queue while a list
    /// keeps it, so only `ended` tells which one that was. The status bar's
    /// warning counts interrupted work.
    pub(crate) fn of(
        operations: &[Operation],
        ended: Option<&LastEnded>,
    ) -> Option<StatusOperation> {
        let active = || {
            operations.iter().find(|operation| {
                matches!(&operation.state, State::Running(running) if running.is_active())
            })
        };
        let pending = || {
            operations.iter().find(|operation| {
                matches!(
                    operation.state,
                    State::Preparing
                        | State::Prepared(_)
                        | State::Compared(_)
                        | State::Waiting { .. }
                )
            })
        };
        let current = active()
            .or_else(|| {
                operations.iter().find(|operation| {
                    matches!(&operation.state, State::Running(running) if running.paused && !running.yielded)
                })
            })
            .or_else(|| {
                operations.iter().find(|operation| {
                    matches!(&operation.state, State::Running(running) if running.waiting_for.is_some())
                })
            })
            .or_else(pending)
            .or_else(|| {
                operations
                    .iter()
                    .find(|op| matches!(op.state, State::Running(_)))
            });
        if let Some(operation) = current {
            return Some(match &operation.state {
                State::Running(running) => StatusOperation::Running {
                    id: operation.id,
                    request: Arc::clone(&operation.request),
                    running: running.clone(),
                },
                state => StatusOperation::Pending {
                    id: operation.id,
                    request: Arc::clone(&operation.request),
                    phase: match state {
                        State::Waiting { .. } => Pending::Waiting,
                        State::Compared(_) => Pending::Review,
                        _ if retries::asks(operation) => Pending::Asking,
                        _ => Pending::Preparing,
                    },
                },
            });
        }
        ended.map(|(id, completion)| StatusOperation::Summary {
            id: *id,
            completion: completion.clone(),
        })
    }
}

/// The middle group's line for `operation`, with the bar beside a running
/// one: "Deleting Projects · 6,240 deleted", or "Deleted 3,310 items
/// (1.2 GB)". One that was refused, or that a full disk stopped, says only
/// that it couldn't finish, because its files are listed with the reason.
pub(crate) fn status_line(
    strings: &Strings,
    numbers: &dyn Numbers,
    operation: &StatusOperation,
    speed: Option<Speed>,
) -> (String, Option<Bar>) {
    match operation {
        StatusOperation::Summary { completion, .. } => {
            (completion_line(strings, numbers, completion), None)
        }
        StatusOperation::Pending { request, phase, .. } => {
            let text = strings.join_parts([
                doing_line(strings, numbers, request),
                strings.text(phase.text()).to_owned(),
            ]);
            (text, (*phase != Pending::Review).then_some(Bar::Moving))
        }
        StatusOperation::Running {
            request, running, ..
        } => {
            let (text, bar) = running_line(strings, numbers, request, running, speed);
            (text, Some(bar))
        }
    }
}

/// The line of a delete or a new folder that runs, because the transfer
/// summary shows every other operation: what it does, how far it is, and
/// whether it is paused.
fn running_line(
    strings: &Strings,
    numbers: &dyn Numbers,
    request: &Request,
    running: &Running,
    speed: Option<Speed>,
) -> (String, Bar) {
    let measure = measure_of(running);
    let progress = match measure {
        Some(measure) => {
            strings.format("file_operations.percent", &[&measure.percent().to_string()])
        }
        None => items_done(strings, numbers, request, running.items),
    };
    let paused = held(running).map(|key| strings.text(key).to_owned());
    let rate = speed
        .filter(|_| running.is_active() && matches!(request, Request::Delete { .. }))
        .map(|speed| iops_text(strings, numbers, speed.iops));
    let text = strings.join_parts(
        [
            if running.is_active() {
                doing_line(strings, numbers, request)
            } else {
                strings.text(kind_of(request).name).to_owned()
            },
            progress,
        ]
        .into_iter()
        .chain(rate)
        .chain(paused),
    );
    (text, measure.map_or(Bar::Moving, Bar::Measured))
}

/// The [`running_line`]s at their widest, with `total` items, which the
/// layout sizes the middle group for. The path is a short sample, because
/// the window shortens a long one to fit.
pub(crate) fn status_widest(strings: &Strings, numbers: &dyn Numbers, total: u64) -> Vec<String> {
    let requests = [
        Request::Delete {
            sources: vec![PathBuf::new(); 2],
        },
        Request::NewFolder {
            path: PathBuf::from(r"D:\Backup\Projects 2026"),
        },
    ];
    let lines = requests.iter().flat_map(|request| {
        let measured = Some(Total {
            items: total,
            bytes: total,
        });
        [measured, None].map(|known| {
            let running = Running {
                phase: gozler_fileops::RunningPhase::Executing,
                items: total,
                bytes: total,
                passed: 0,
                failures: Default::default(),
                total: known,
                renames: false,
                paused: true,
                yielded: false,
                waiting_for: None,
                current: None,
                calls: 0,
            };
            running_line(strings, numbers, request, &running, None).0
        })
    });
    lines.collect()
}

/// What a running operation does: "Copying Projects", "Deleting 12 items".
fn doing_line(strings: &Strings, numbers: &dyn Numbers, request: &Request) -> String {
    let what = |sources: &[PathBuf]| {
        let one = sources.first().map(PathBuf::as_path);
        page::entries(strings, numbers, sources.len(), one)
    };
    match request {
        Request::Copy { sources, .. } => {
            strings.format("operations_page.now_copying", &[&what(sources)])
        }
        Request::Move { sources, .. } => {
            strings.format("operations_page.now_moving", &[&what(sources)])
        }
        Request::Delete { sources } => {
            strings.format("file_operations.status_deleting", &[&what(sources)])
        }
        Request::Rename { entries, .. } => match renamed(request) {
            Some((path, name)) => {
                strings.format("file_operations.status_renaming", &[name_of(&path), &name])
            }
            None => {
                let one = entries.first().map(|entry| entry.path.as_path());
                let what = page::entries(strings, numbers, entries.len(), one);
                strings.format("file_operations.status_renaming_items", &[&what])
            }
        },
        Request::NewFolder { path } => {
            strings.format("file_operations.status_creating", &[&text_of(path)])
        }
        Request::Synchronize { destination, .. } => {
            strings.format("sync.running", &[&text_of(destination)])
        }
    }
}

/// What an ended operation did, with the count of the items it finished
/// and, after them, how many failed or were skipped.
fn completion_line(strings: &Strings, numbers: &dyn Numbers, completion: &Completion) -> String {
    let lookup = completion.lookup.map(|lookup| match lookup {
        Lookup::Slow(waited) => {
            let millis = u64::try_from(waited.as_millis()).unwrap_or(u64::MAX);
            strings.format("file_operations.lookup_slow", &[&numbers.integer(millis)])
        }
        Lookup::Failed => strings.text("file_operations.lookup_failed").to_owned(),
    });
    let cancelled = match completion.end {
        End::Complete => false,
        End::Cancelled => true,
        End::DiskFull(_) | End::Refused(_) => {
            let line = strings.text("file_operations.could_not_finish").to_owned();
            return strings.join_parts(std::iter::once(line).chain(lookup));
        }
    };
    let failed = completion.failed;
    let done = completion.items;
    let count = |key: &str, to: &[&str]| strings.count(key, done, numbers, to);
    let size = bytes(strings, numbers, completion.bytes);
    // A rename and a new folder are one step, which succeeded or failed;
    // cancelled, it did nothing, as the person chose, so it shows no line.
    if let Completed::Rename { source: path, name } = &completion.kind {
        return match (cancelled, failed, completion.numbered) {
            (true, ..) => String::new(),
            (false, 0, false) => {
                strings.format("file_operations.ended_rename", &[name_of(path), name])
            }
            (false, 0, true) => {
                strings.format("file_operations.ended_rename_numbered", &[name_of(path)])
            }
            (false, _, _) => strings.format("file_operations.rename_failed", &[name_of(path)]),
        };
    }
    let line = match &completion.kind {
        Completed::Copy(destination) | Completed::Move(destination) => {
            let moves = matches!(completion.kind, Completed::Move(_));
            let key = match (moves, cancelled) {
                (false, false) => "file_operations.ended_copy",
                (false, true) => "file_operations.cancelled_copy",
                (true, false) => "file_operations.ended_move",
                (true, true) => "file_operations.cancelled_move",
            };
            count(key, &[&text_of(destination)])
        }
        Completed::Delete if cancelled => count("file_operations.cancelled_delete", &[&size]),
        Completed::Synchronize(destination) => {
            let key = if cancelled {
                "sync.cancelled"
            } else {
                "sync.completed"
            };
            strings.format(key, &[&text_of(destination)])
        }
        Completed::Delete => count("file_operations.ended_delete", &[&size]),
        Completed::Renames if cancelled => count("file_operations.cancelled_rename_items", &[]),
        Completed::Renames => count("file_operations.ended_rename_items", &[]),
        Completed::NewFolder(_) if cancelled => return String::new(),
        Completed::NewFolder(path) => {
            let key = match failed {
                0 => "file_operations.ended_new_folder",
                _ => "file_operations.new_folder_failed",
            };
            return strings.format(key, &[&text_of(path)]);
        }
        Completed::Rename { .. } => unreachable!("renames returned their own line"),
    };
    let failed =
        (failed > 0).then(|| strings.count("file_operations.ended_failed", failed, numbers, &[]));
    strings.join_parts(std::iter::once(line).chain(failed).chain(lookup))
}

/// The Delete question (DESIGN.md: File operations): the one entry's name, or
/// the count, because Select all reaches rows the person never saw.
pub(crate) fn delete_question(
    strings: &Strings,
    numbers: &dyn Numbers,
    sources: &[PathBuf],
) -> Question {
    let count = sources.len() as u64;
    let instruction = match sources {
        [one] => strings.format("file_operations.delete_name", &[name_of(&text_of(one))]),
        _ => strings.count("file_operations.delete_items", count, numbers, &[]),
    };
    Question {
        title: strings.text("file_operations.delete").to_owned(),
        instruction,
        body: QuestionBody::Text(strings.count("file_operations.delete_body", count, numbers, &[])),
        footer: None,
        confirm: BoxButton::new(strings, "file_operations.delete_button"),
        cancel: BoxButton::new(strings, "button.cancel"),
        guard: Guard::CancelFirst,
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ExitCounts {
    running: u64,
    waiting: u64,
}

impl ExitCounts {
    pub(crate) fn with_pending(mut self, pending: usize) -> Self {
        self.waiting = self.waiting.saturating_add(pending as u64);
        self
    }

    pub(crate) fn of(operations: &[Operation]) -> Self {
        let mut counts = Self::default();
        for operation in &*retries::split(operations) {
            match operation.state {
                State::Running(_) => counts.running += 1,
                State::Preparing
                | State::Prepared(_)
                | State::Compared(_)
                | State::Waiting { .. } => counts.waiting += 1,
                State::Ended(_) | State::Interrupted => {}
            }
        }
        counts
    }
}

/// The Exit question while operations run or wait (DESIGN.md: File
/// operations), or `None` while none does: the running ones stop and are
/// offered again as Interrupted, and the waiting ones, which are not saved,
/// never run. A prepared operation waits for its answer.
pub(crate) fn exit_question(
    strings: &Strings,
    numbers: &dyn Numbers,
    counts: ExitCounts,
) -> Option<Question> {
    let ExitCounts { running, waiting } = counts;
    if running + waiting == 0 {
        return None;
    }
    let (instruction, body) = if running > 0 {
        let mut body = strings.count("file_operations.exit_body", running, numbers, &[]);
        if waiting > 0 {
            body.push(' ');
            body.push_str(&strings.count("file_operations.exit_waiting", waiting, numbers, &[]));
        }
        (
            strings.count("file_operations.exit", running, numbers, &[]),
            body,
        )
    } else {
        (
            strings.count("file_operations.exit_waiting_only", waiting, numbers, &[]),
            strings.text("file_operations.exit_waiting_body").to_owned(),
        )
    };
    Some(Question {
        title: without_access_key(strings.text("command.exit")),
        instruction,
        body: QuestionBody::Text(body),
        footer: None,
        confirm: BoxButton::new(strings, "file_operations.exit_button"),
        cancel: BoxButton::new(strings, "button.cancel"),
        guard: Guard::CancelFirst,
    })
}

/// Why `operation`, a new folder that ended with something to report, did
/// not create its folder: "Couldn't create Projects." and the reason.
pub(crate) fn new_folder_failure(words: &Words, operation: &Operation) -> Option<String> {
    let (Request::NewFolder { path }, State::Ended(outcome)) =
        (&*operation.request, &operation.state)
    else {
        return None;
    };
    let reason = match outcome.end {
        End::Refused(refusal) => Reason::Refused(refusal),
        End::DiskFull(_) => Reason::NoSpace,
        End::Complete | End::Cancelled => outcome.listed.first()?.reason,
    };
    let reason = reason_text(words.strings, words.numbers, reason, words.windows);
    let name = page::entries(words.strings, words.numbers, 1, Some(path));
    Some((words.strings).format("message.new_folder_failed", &[&name, &reason]))
}

pub(super) fn reason_text(
    strings: &Strings,
    numbers: &dyn Numbers,
    reason: Reason,
    windows_text: &dyn Fn(u32) -> String,
) -> String {
    match reason {
        Reason::Failed(code) | Reason::RecoveryFailed(code) | Reason::CleanupFailed(code) => {
            windows_text(code)
        }
        Reason::NoSpace | Reason::LeftOut(NoFit::NoSpace) => {
            strings.text("file_operations.reason_no_space").to_owned()
        }
        Reason::LeftOut(NoFit::FileTooLarge) => windows_text(FILE_TOO_LARGE),
        Reason::LinkUnsupported => strings.text("operations_page.link_tip").to_owned(),
        Reason::Refused(refusal) => refusal_text(strings, numbers, refusal, windows_text),
        Reason::Skipped(_) => strings.text("file_operations.reason_skipped").to_owned(),
        Reason::SynchronizationChanged => strings.text("sync.changed").to_owned(),
        Reason::ExtrasKept => strings.text("sync.extras_kept").to_owned(),
        Reason::SourceKept => strings
            .text("file_operations.reason_source_kept")
            .to_owned(),
        Reason::SourceChanged => strings
            .text("file_operations.reason_source_changed")
            .to_owned(),
    }
}

/// Windows' `ERROR_CRC` and `ERROR_READ_FAULT`. Its other device errors do
/// not say whether a read or a write failed.
const DAMAGED: u32 = 23;
const READ_FAULT: u32 = 30;
/// Windows' `ERROR_HANDLE_DISK_FULL` and `ERROR_DISK_FULL`.
const HANDLE_DISK_FULL: u32 = 39;
const DISK_FULL: u32 = 112;
/// Windows' `ERROR_FILE_TOO_LARGE`.
const FILE_TOO_LARGE: u32 = 223;

impl failed::Cause {
    /// The one place that groups Windows' error codes. A code that it does
    /// not name is a cause of its own with Windows' text, so no failure is
    /// hidden or called something it is not. `request` is what the operation
    /// that lists the file was for.
    pub(crate) fn of(request: &Request, reason: Reason) -> failed::Cause {
        use failed::Cause;
        match reason {
            Reason::Failed(code) | Reason::RecoveryFailed(code) | Reason::CleanupFailed(code) => {
                match code {
                    _ if super::unlock::is_held(code) => Cause::InUse,
                    ACCESS_DENIED => Cause::Denied,
                    DAMAGED | READ_FAULT => Cause::Unreadable,
                    FILE_TOO_LARGE => Cause::TooLarge,
                    HANDLE_DISK_FULL | DISK_FULL => Cause::NoSpace,
                    _ => Cause::Other(Reason::Failed(code)),
                }
            }
            Reason::NoSpace
            | Reason::LeftOut(NoFit::NoSpace)
            | Reason::Refused(Refusal::TooLittleSpace { .. }) => Cause::NoSpace,
            Reason::LeftOut(NoFit::FileTooLarge) => Cause::TooLarge,
            Reason::LinkUnsupported => Cause::Link,
            Reason::Skipped(Skipped::Newer) => Cause::Newer,
            Reason::Skipped(Skipped::Exists) | Reason::SourceKept => Cause::Exists,
            Reason::SourceChanged if matches!(request, Request::Delete { .. }) => Cause::Another,
            Reason::Refused(_)
            | Reason::SynchronizationChanged
            | Reason::ExtrasKept
            | Reason::SourceChanged => Cause::Other(reason),
        }
    }
}

/// Whether an operation that ended as `outcome` has something to report:
/// something failed or was skipped, the disk filled, or the engine refused
/// the operation.
pub(crate) fn reports(outcome: &Outcome) -> bool {
    !(matches!(outcome.end, End::Complete | End::Cancelled) && outcome.listed.is_empty())
}

/// Why the engine did not start an operation.
pub(crate) fn refusal_text(
    strings: &Strings,
    numbers: &dyn Numbers,
    refusal: Refusal,
    windows_text: &dyn Fn(u32) -> String,
) -> String {
    match refusal {
        Refusal::SynchronizationRootsOverlap => strings.text("sync.overlap").to_owned(),
        Refusal::SynchronizationChanged => strings.text("sync.changed").to_owned(),
        Refusal::SynchronizationConflicts => strings.text("sync.conflicts").to_owned(),
        Refusal::ComparisonFailed(code) => strings.format("sync.failed", &[&windows_text(code)]),
        Refusal::SourceUnavailable => strings
            .text("file_operations.source_unavailable")
            .to_owned(),
        Refusal::RecoveryUnavailable(code) => strings.format(
            "file_operations.recovery_unavailable",
            &[&windows_text(code)],
        ),
        Refusal::DestinationInsideSource => {
            strings.text("file_operations.refused_inside").to_owned()
        }
        Refusal::DestinationMissing => strings.text("file_operations.refused_missing").to_owned(),
        Refusal::DestinationUnreadable(code) => {
            strings.format("file_operations.refused_unreadable", &[&windows_text(code)])
        }
        Refusal::TooLittleSpace {
            needed,
            free,
            at_least,
        } => {
            let mut needs = bytes(strings, numbers, needed);
            if at_least {
                needs = strings.format("cell.at_least", &[&needs]);
            }
            let free = bytes(strings, numbers, free);
            strings.format("file_operations.refused_space", &[&needs, &free])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};
    use gozler_fileops::{Destination, Shortfalls};

    /// An ended operation's line counts what the operation did, apart from
    /// what failed or was skipped (DESIGN.md: File operations).
    #[test]
    fn an_ended_operation_counts_what_it_did_and_what_failed() {
        let request = Request::Copy {
            policy: gozler_fileops::Policy::default(),
            sources: vec![PathBuf::from(r"C:\f\a"), PathBuf::from(r"C:\f\b")],
            destination: Destination::Folder(PathBuf::from(r"D:\Backup")),
            left_out: Vec::new(),
        };
        let outcome = Outcome {
            end: End::Complete,
            items: 3_311,
            completed: 3_310,
            succeeded: false,
            bytes: 0,
            listed: vec![Listed::new(PathBuf::from(r"C:\f\a\x"), Reason::Failed(5))],
            shortfalls: Shortfalls::default(),
            renamed: Vec::new(),
        };
        assert_eq!(
            completion_line(&english(), &English, &Completion::of(&request, &outcome)),
            r"Copied 3,310 items to D:\Backup · 1 failed or skipped"
        );
    }

    /// `F6` renames by moving the entry to a new name in its own folder, so
    /// that move reads as a rename and no other does.
    /// A cancelled rename did nothing, and Keep both may have written a
    /// numbered name that the window does not know, so neither line names
    /// the new name.
    #[test]
    fn a_move_to_a_new_name_in_its_own_folder_is_a_rename() {
        use gozler_fileops::Policy;
        let line = |folder: &str, end, policy| {
            let request = Request::Move {
                policy,
                sources: vec![PathBuf::from(r"C:\f\report.pdf")],
                destination: Destination::Named {
                    folder: PathBuf::from(folder),
                    name: "report-old.pdf".into(),
                },
                left_out: Vec::new(),
            };
            let outcome = Outcome::new(end, 1, 0, Vec::new(), Shortfalls::default());
            completion_line(&english(), &English, &Completion::of(&request, &outcome))
        };
        assert_eq!(
            line(r"C:\F\", End::Complete, Policy::UpdateNewer),
            "Renamed report.pdf to report-old.pdf"
        );
        assert_eq!(
            line(r"C:\f", End::Complete, Policy::KeepBoth),
            "Renamed report.pdf"
        );
        assert_eq!(line(r"C:\f", End::Cancelled, Policy::UpdateNewer), "");
        // The new path joins with the OS's separator, which is `\` only on
        // Windows, where the window runs.
        if cfg!(windows) {
            assert_eq!(
                line(r"D:\g", End::Complete, Policy::UpdateNewer),
                r"Moved 1 item to D:\g\report-old.pdf"
            );
        }
    }

    /// Rename of one entry names both names, as `F6`'s does. Multi-Rename can
    /// number a taken name, so its line counts and never names a name that
    /// the entry may not have.
    #[test]
    fn only_a_rename_that_keeps_the_typed_name_says_it() {
        let line = |in_use| {
            let request = Request::Rename {
                entries: vec![gozler_fileops::Rename::new(
                    PathBuf::from(r"C:\f\report.pdf"),
                    PathBuf::from("report-old.pdf"),
                )],
                in_use,
            };
            let outcome = Outcome::new(End::Complete, 1, 0, Vec::new(), Shortfalls::default());
            completion_line(&english(), &English, &Completion::of(&request, &outcome))
        };
        assert_eq!(line(InUse::Fail), "Renamed report.pdf to report-old.pdf");
        assert_eq!(line(InUse::Number), "Renamed 1 item");
    }

    /// A recovery-file error does not undo a successfully copied item.
    #[test]
    fn a_recovery_error_preserves_completed_item_counts() {
        let request = Request::Delete {
            sources: vec![r"C:\f\a".into()],
        };
        let outcome = Outcome::new(
            End::Complete,
            1,
            512,
            vec![Listed::new(
                "operations.json".into(),
                Reason::RecoveryFailed(5),
            )],
            Shortfalls::default(),
        );
        assert_eq!(
            completion_line(&english(), &English, &Completion::of(&request, &outcome)),
            "Deleted 1 item (512 bytes) · 1 failed or skipped"
        );
    }

    #[test]
    fn the_speed_counts_the_last_seconds_once_a_second_has_run() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut meter = Meter::default();
        let mut record = |ms, items, bytes, calls| {
            let running = Running {
                phase: gozler_fileops::RunningPhase::Executing,
                items,
                bytes,
                passed: 0,
                failures: Default::default(),
                total: None,
                renames: false,
                paused: false,
                yielded: false,
                waiting_for: None,
                current: None,
                calls,
            };
            meter.record(at(ms), &running);
            meter.speed()
        };
        record(0, 0, 0, 0);
        assert_eq!(record(500, 50, 5_000, 150), None);
        assert_eq!(
            record(1_000, 100, 10_000, 300),
            Some(Speed {
                items: 100.0,
                bytes: 10_000.0,
                iops: 300.0,
            })
        );
        // Ten seconds on, the first samples no longer count: 200 items in
        // the last 5 seconds.
        for second in 2..=10 {
            record(second * 1_000, 100 + (second - 1) * 40, 0, 0);
        }
        assert_eq!(meter.speed().map(|speed| speed.items), Some(40.0));
    }

    /// The bytes done include the passed files' bytes, and neither count
    /// shows more than gozlerd's total, which a delete can outrun.
    #[test]
    fn done_counts_passed_bytes_and_never_exceeds_the_total() {
        let running = |items, bytes, passed| Running {
            phase: gozler_fileops::RunningPhase::Executing,
            items,
            bytes,
            passed,
            failures: Default::default(),
            total: Some(Total {
                items: 10_000,
                bytes: 100,
            }),
            renames: false,
            paused: false,
            yielded: false,
            waiting_for: None,
            current: None,
            calls: 0,
        };
        let done = |running: Running| done_of(&running).map(|(of, _)| (of.items, of.bytes));
        assert_eq!(done(running(10, 10, 80)), Some((10, 90)));
        assert_eq!(done(running(10_050, 90, 30)), Some((10_000, 100)));
    }

    #[test]
    fn synchronization_progress_includes_pending_mirror_deletions() {
        let total = Some(Total {
            items: 2,
            bytes: 100,
        });
        let mut operation = Operation {
            id: OperationId::for_tests(1),
            request: Arc::new(Request::Synchronize {
                source: PathBuf::from(r"C:\source"),
                destination: PathBuf::from(r"D:\backup"),
                mirror: true,
            }),
            folder: SourcesFolder::Shared(r"C:\source".into()),
            state: State::Waiting {
                on: vec![OperationId::for_tests(2)],
                reason: Wait::Disk,
                total,
                short: None,
                silent: None,
            },
            restored: false,
            asks: false,
            editable: false,
            devices: Vec::new(),
            retries: Vec::new(),
        };
        let mut batch = batch::Batch::default();
        batch.record(std::slice::from_ref(&operation));
        assert_eq!(batch.bar(), Bar::Measured(Measure { done: 0, total: 2 }));
        let running = Running {
            phase: gozler_fileops::RunningPhase::Synchronizing,
            items: 1,
            bytes: 100,
            passed: 0,
            failures: Default::default(),
            total,
            renames: false,
            paused: false,
            yielded: false,
            waiting_for: None,
            current: Some(gozler_fileops::Current {
                source: PathBuf::from(r"C:\source\a.txt"),
                destination: Some(PathBuf::from(r"D:\backup\a.txt")),
                done: 100,
                size: 100,
            }),
        };
        operation.state = State::Running(running.clone());
        batch.record(std::slice::from_ref(&operation));
        assert_eq!(batch.bar(), Bar::Measured(Measure { done: 1, total: 2 }));
        let card = card(&english(), &English, &operation, &running);
        assert_eq!(
            card.file_bar,
            Some(Bar::Measured(Measure {
                done: 100,
                total: 100
            }))
        );
    }

    #[test]
    fn a_waiting_row_can_be_promoted_before_running_work() {
        let id = OperationId::for_tests;
        let row = |n, movable| Row {
            id: id(n),
            glyph: Glyph::Copy,
            movable,
            stuck: None,
            cells: Default::default(),
        };
        let rows = Rows::from(vec![
            row(1, true),
            row(2, true),
            row(3, true),
            row(4, true),
            row(5, false),
        ]);
        assert_eq!(landing(&rows, 0), (0, Some(id(1))));
        assert_eq!(landing(&rows, 3), (3, Some(id(4))));
        assert_eq!(landing(&rows, 5), (4, None));
        assert!(stays_in_place(&rows, id(3), Some(id(3))));
        assert!(stays_in_place(&rows, id(3), Some(id(4))));
        assert!(stays_in_place(&rows, id(4), None));
        assert!(!stays_in_place(&rows, id(3), Some(id(2))));
        assert_eq!(move_step(&rows, id(3), true), Some(Some(id(2))));
        assert_eq!(move_step(&rows, id(3), false), Some(None));
        assert_eq!(move_step(&rows, id(2), false), Some(Some(id(4))));
        assert_eq!(move_step(&rows, id(2), true), Some(Some(id(1))));
        assert_eq!(move_step(&rows, id(4), false), None);
    }
}
