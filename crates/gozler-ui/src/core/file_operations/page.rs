//! What the File operations page says and decides (DESIGN.md: What the queue
//! and its failed files say): the head, the progress of what works now, the
//! queue's rows, the facts of what is selected, and what each button does.
//! The two Failed tabs are in [`super::failed`]. The window places controls
//! and copies these texts and states into them.

use super::batch::Batch;
use super::cost::Cost;
use super::devices;
use super::failed::{self, Cause, Key};
use super::retries::{self, Busy, Chosen, LocalDrives, Tried, Tries};
use super::*;
use crate::core::captions::ButtonIcon;
use crate::core::drives::Use;
use crate::core::status_transfer::Warning;
use crate::core::work::SLOW;
use gozler_fileops::{Retry, Retrying};

/// The columns of the queue.
pub(crate) const COLUMNS: [&str; 7] = [
    "operations_page.operation",
    "file_operations.from",
    "file_operations.to",
    "operations_page.status",
    "operations_page.left",
    "operations_page.speed",
    "operations_page.time_left",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Queue,
    Reasons,
    Folders,
}

/// What the person did on the page.
#[derive(Debug)]
pub(crate) enum Change {
    /// Opens the page, on the tab and the operations that it chooses.
    Open,
    /// Opens the page on these operations: on the files that they left, or in
    /// the queue when none of them left any. A page that is open turns to them.
    Attend(Vec<OperationId>),
    Close,
    /// Selects these rows of the queue.
    Select(Vec<OperationId>),
    /// Goes to another tab. `files` holds the operations of the files that
    /// are selected on a Failed tab, and is empty when none is.
    Tab {
        tab: Tab,
        files: Vec<OperationId>,
    },
    /// Selects these groups on a Failed tab.
    Groups(Vec<Key>),
    /// Selects these rows of `lists`; `None` when none is selected, so the
    /// commands act on every file that is shown.
    Files {
        lists: Arc<failed::Lists>,
        rows: Option<Vec<usize>>,
    },
    /// Opens or closes this group, or with `None` changes it to the other.
    Fold(Key, Option<bool>),
    /// A click on the header of this column of the files.
    Sort(usize),
    Find(String),
    /// What this operation costs, which the window found out. `None` forgets
    /// it, and the page asks again.
    Cost(OperationId, Option<Box<Cost>>),
}

/// The operations as one pass of the follower sees them.
pub(crate) struct Now<'a> {
    /// The queue's own list, where every operation ends.
    pub(crate) snapshot: &'a [Operation],
    /// What the page lists: work, and what ended and still lists files.
    pub(crate) listed: Vec<Operation>,
    pub(crate) meters: &'a HashMap<OperationId, Meter>,
    pub(crate) batch: &'a Batch,
}

/// How far the work stood when it last ran, which stays in the bars when it
/// stopped short.
#[derive(Debug)]
struct Stood {
    id: OperationId,
    /// `None` for one that did not run yet.
    running: Option<Running>,
    whole: Option<(Measure, bool)>,
}

/// How many files an ended operation lists for each cause, counted once for
/// each list and each change of its retries, because a list can hold 100,000
/// files.
#[derive(Debug)]
struct Tally {
    outcome: Arc<Outcome>,
    causes: Vec<(Cause, u64)>,
    failed: u64,
    /// The items that the dialog showed as not fitting on the drive.
    left_out: u64,
    tries: Tries,
    busy: Arc<Busy>,
}

impl Tally {
    /// Of an operation for `request` that ended as `outcome` and has the
    /// unfinished `retries`.
    fn of(
        request: &Request,
        outcome: &Arc<Outcome>,
        retries: &[&Retrying],
        local: &LocalDrives,
    ) -> Tally {
        let busy = Busy::of(retries, &outcome.listed);
        let mut causes: Vec<(Cause, u64)> = Vec::new();
        let (mut failed, mut left_out) = (0, 0);
        let mut tries = Tries::default();
        for (index, entry) in outcome.listed.iter().enumerate() {
            tries.add(request, entry, busy.says(index).is_some(), local);
            failed += u64::from(entry.reason.is_failure());
            left_out += u64::from(matches!(entry.reason, Reason::LeftOut(_)));
            let cause = Cause::of(request, entry.reason);
            match causes.iter_mut().find(|(counted, _)| *counted == cause) {
                Some((_, count)) => *count += 1,
                None => causes.push((cause, 1)),
            }
        }
        causes.sort_by_key(|(cause, _)| cause.rank());
        Tally {
            outcome: Arc::clone(outcome),
            causes,
            failed,
            left_out,
            tries,
            busy: Arc::new(busy),
        }
    }

    fn failed(&self) -> u64 {
        self.failed
    }

    fn left_alone(&self) -> u64 {
        self.outcome.listed.len() as u64 - self.failed
    }
}

/// What the page keeps between two snapshots.
#[derive(Debug, Default)]
pub(crate) struct Page {
    open: bool,
    tab: Tab,
    selected: HashSet<OperationId>,
    /// The one selected operation, while it had not ended.
    watched: Option<OperationId>,
    /// The operation that worked last, as the queue last had it.
    latest: Option<Operation>,
    stood: Option<Stood>,
    /// The last operation ended while the page was open.
    finished: bool,
    /// Of every ended operation that lists files, also while the page is
    /// closed, because the status bar counts them too.
    tallies: HashMap<OperationId, Tally>,
    choice: failed::Choice,
    /// The person selected something on a Failed tab since they came from
    /// the queue, so the selection goes along when they go back.
    touched: bool,
    lists: Option<Arc<failed::Lists>>,
    /// The selected files of `lists`. `Some` without any after the selected
    /// files left the list, so a second press acts on no others.
    marked: Option<Arc<[usize]>>,
    /// The footer for `lists` and `marked`, counted once for each, because a
    /// list can hold 100,000 files.
    footer: Option<Arc<failed::Footer>>,
    /// Of the operations whose cost is known, as it was before they started.
    costs: HashMap<OperationId, Cost>,
    /// A retry is under way.
    retrying: bool,
    /// Since when each operation and each retry in the queue is known.
    since: HashMap<OperationId, Instant>,
    /// Those that are slow by now.
    slow: HashSet<OperationId>,
    /// What the retries since the last pause between them came to.
    tried: HashMap<OperationId, Tried>,
    /// The ended retries in the queue that `tried` has.
    counted: HashSet<OperationId>,
    local: Arc<LocalDrives>,
}

/// The rows of `lists` that show the files of `rows` in `prior`.
fn same_files(rows: &[usize], prior: &failed::Lists, lists: &failed::Lists) -> Vec<usize> {
    let files: HashSet<_> = rows.iter().filter_map(|&row| prior.file(row)).collect();
    (0..lists.count())
        .filter(|&row| lists.file(row).is_some_and(|file| files.contains(&file)))
        .collect()
}

fn runs(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Running(running) if running.is_active())
}

/// Whether its location does not answer and nothing else holds it.
fn is_blocked(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Running(running)
        if running.waiting_for.is_some() && held(running).is_none())
}

/// Whether the queue still has work with it.
pub(super) fn is_live(operation: &Operation) -> bool {
    !matches!(
        retries::state(operation),
        State::Ended(_) | State::Interrupted
    )
}

fn has_started(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Running(_))
}

/// The word for what `operation` does while it runs.
fn doing_key(operation: &Operation, running: &Running) -> &'static str {
    retries::shown(operation).map_or_else(
        || doing(&operation.request, running),
        |retry| retries::doing(retry.how),
    )
}

/// Whether it ended and lists files, so the Failed tabs show it.
fn lists_files(operation: &Operation) -> bool {
    matches!(&operation.state, State::Ended(outcome) if !outcome.listed.is_empty())
}

/// The file, the folder or the number of items that an operation works on.
pub(super) fn subject(words: &Words, request: &Request) -> String {
    let what = |count: usize, one: Option<&Path>| match (count, one) {
        (1, Some(path)) => name_of(&text_of(path)).to_owned(),
        _ => words.count("file_operations.size_items", count as u64, &[]),
    };
    match request {
        Request::Copy { sources, .. }
        | Request::Move { sources, .. }
        | Request::Delete { sources } => what(sources.len(), sources.first().map(PathBuf::as_path)),
        Request::Rename { entries, .. } => {
            what(entries.len(), entries.first().map(|one| one.path.as_path()))
        }
        Request::Synchronize {
            destination: path, ..
        }
        | Request::NewFolder { path } => what(1, Some(path)),
    }
}

/// "Copy Music", the one name an operation has everywhere on the page.
pub(super) fn name(words: &Words, request: &Request) -> String {
    let kind = words.text(kind_of(request).name);
    let subject = subject(words, request);
    (words.strings).format("file_operations.running_label", &[&kind, &subject])
}

/// "D:" of a path on a drive, and "\\nas" of one on a server.
pub(super) fn drive(path: &str) -> &str {
    let server = if path.starts_with(r"\\") { 2 } else { 0 };
    match path[server..].find('\\') {
        Some(cut) => &path[..server + cut],
        None => path,
    }
}

fn source_drive(words: &Words, operation: &Operation) -> String {
    let first = match &*operation.request {
        Request::Copy { sources, .. }
        | Request::Move { sources, .. }
        | Request::Delete { sources } => sources.first(),
        Request::Rename { entries, .. } => entries.first().map(|entry| &entry.path),
        Request::Synchronize { source: path, .. } | Request::NewFolder { path } => Some(path),
    };
    match (&operation.folder, first) {
        (SourcesFolder::Several, _) => words.text("file_operations.several_folders"),
        (_, Some(path)) => drive(&text_of(path)).to_owned(),
        (_, None) => String::new(),
    }
}

/// "A", "A and B", or "A, B and C".
pub(super) fn list(words: &Words, names: &[String]) -> String {
    let Some((last, before)) = names.split_last() else {
        return String::new();
    };
    let Some((first, more)) = before.split_first() else {
        return last.clone();
    };
    let before = more.iter().fold(first.clone(), |all, name| {
        words.strings.format("operations_page.comma", &[&all, name])
    });
    words
        .strings
        .format("operations_page.and", &[&before, last])
}

/// The time that `running` still needs at `speed`; `None` without a total or
/// while nothing moves, because any number would be invented.
pub(super) fn remaining(running: &Running, speed: Speed) -> Option<Duration> {
    let measure = measure_of(running)?;
    let speed = if moves_bytes(running) {
        speed.bytes
    } else {
        speed.items
    };
    let left = measure.total.saturating_sub(measure.done) as f64;
    (speed > 0.0)
        .then(|| Duration::try_from_secs_f64(left / speed).ok())
        .flatten()
}

pub(super) fn time_text(words: &Words, time: Duration) -> String {
    let number = |n: u64| words.numbers.integer(n);
    let seconds = time.as_secs_f64().round() as u64;
    let minutes = (seconds + 30) / 60;
    let strings = words.strings;
    if seconds < 60 {
        strings.format("operations_page.seconds", &[&number(seconds.max(1))])
    } else if minutes < 60 {
        strings.format("operations_page.minutes", &[&number(minutes)])
    } else {
        strings.format(
            "operations_page.hours",
            &[&number(minutes / 60), &number(minutes % 60)],
        )
    }
}

/// The speed and the time left of `operation`, both empty unless it runs.
fn pace(words: &Words, operation: &Operation, now: &Now) -> [String; 2] {
    let speed = (now.meters.get(&retries::id(operation))).and_then(Meter::speed);
    let (State::Running(running), Some(speed)) = (retries::state(operation), speed) else {
        return Default::default();
    };
    if !running.is_active() {
        return Default::default();
    }
    let rate = if moves_bytes(running) {
        bytes_per_second(words.strings, words.numbers, speed.bytes)
    } else {
        items_per_second(words.strings, words.numbers, speed)
    };
    let left = remaining(running, speed).map(|time| time_text(words, time));
    [rate, left.unwrap_or_default()]
}

/// The bytes that `operation` still has to move.
fn bytes_left(operation: &Operation) -> Option<u64> {
    let (done, total) = match retries::state(operation) {
        State::Running(running) if moves_bytes(running) => done_of(running)?,
        State::Waiting { total, .. } => (Total { items: 0, bytes: 0 }, (*total)?),
        _ => return None,
    };
    (total.bytes > 0).then(|| total.bytes - done.bytes)
}

/// Whether `operation` still has data to move and nobody knows how much.
fn has_unknown_size(operation: &Operation) -> bool {
    let total = match retries::state(operation) {
        State::Ended(_) => return false,
        State::Running(running) if running.renames => return false,
        State::Running(running) => running.total,
        State::Waiting { total, .. } => *total,
        State::Prepared(prepared) => prepared.total,
        State::Preparing | State::Compared(_) | State::Interrupted => None,
    };
    let renames = matches!(*operation.request, Request::Rename { .. });
    total.is_none() && is_transfer(&operation.request) && !renames
}

/// The known bytes that `these` still have to move, worded by `write`, with
/// how many sizes are missing in them: "10.0 GB, 1 size unknown". `None`
/// when no size is known.
fn left_text(
    words: &Words,
    these: &[&Operation],
    write: impl FnOnce(String) -> String,
) -> Option<String> {
    let left: u64 = these.iter().filter_map(|one| bytes_left(one)).sum();
    let known = (left > 0).then(|| write(bytes(words.strings, words.numbers, left)))?;
    Some(match sizes_unknown(words, these) {
        Some(unknown) => (words.strings).format("operations_page.comma", &[&known, &unknown]),
        None => known,
    })
}

/// "2 sizes unknown"; `None` when every size in `these` is known.
fn sizes_unknown(words: &Words, these: &[&Operation]) -> Option<String> {
    let unknown = these.iter().filter(|one| has_unknown_size(one)).count() as u64;
    (unknown > 0).then(|| words.count("operations_page.sizes_unknown", unknown, &[]))
}

/// The operations that hold what `operation` waits for. One with the same
/// subject is named with what it does too.
fn holders(words: &Words, operation: &Operation, now: &Now) -> Vec<String> {
    let State::Waiting { on, silent, .. } = retries::state(operation) else {
        return Vec::new();
    };
    let own = subject(words, &operation.request);
    let mut names: Vec<String> = (silent.iter())
        .map(|location| drive(&text_of(location)).to_string())
        .collect();
    // A retry can wait for an earlier one, which the same row shows.
    for other in on
        .iter()
        .filter(|id| **id != operation.id)
        .filter_map(|id| now.listed.iter().find(|other| other.id == *id))
    {
        let mut named = subject(words, &other.request);
        if named == own {
            named = name(words, &other.request);
        }
        if !names.contains(&named) {
            names.push(named);
        }
    }
    names
}

/// A bar with its texts.
#[derive(Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) name: String,
    pub(crate) bar: Bar,
    /// The yellow piece that waits for a drive that does not answer.
    pub(crate) gap: Option<Gap>,
    pub(crate) paused: bool,
    /// "38%", or empty without a total.
    pub(crate) share: String,
    /// "18.8 GB of 88.3 GB", or empty when no bytes move.
    pub(crate) amount: String,
    pub(crate) tip: String,
}

impl Line {
    fn new(words: &Words, name: String, bar: Bar, amount: String) -> Line {
        Line {
            name,
            bar,
            gap: None,
            paused: false,
            share: match bar {
                Bar::Measured(measure) => percent(words, measure),
                Bar::Moving => String::new(),
            },
            amount,
            tip: String::new(),
        }
    }
}

fn percent(words: &Words, measure: Measure) -> String {
    (words.strings).format("file_operations.percent", &[&measure.percent().to_string()])
}

/// The line under the bar of the whole queue.
#[derive(Debug, PartialEq)]
pub(crate) struct Silent {
    /// "\\nas isn't answering".
    pub(crate) warning: String,
    /// The link, "32.9 GB blocked, 1 size unknown".
    pub(crate) amount: String,
    /// What a click on the link selects in the queue.
    pub(crate) operations: Vec<OperationId>,
}

/// The progress of what works now, whatever is selected.
#[derive(Debug, PartialEq)]
pub(crate) struct Progress {
    /// "Copying Music to D:\Backup · 12 failed".
    pub(crate) activity: String,
    /// "143 MB/s · 9 min left".
    pub(crate) speed: String,
    /// The operation, named by its items.
    pub(crate) operation: Line,
    pub(crate) file: Option<Line>,
    /// Only when more than one operation counts or a drive does not answer.
    pub(crate) whole: Option<Line>,
    pub(crate) silent: Option<Silent>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    /// A size, its share, and what it is a share of, which stand in columns
    /// of their own.
    Parts([String; 3]),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fact {
    pub(crate) label: String,
    pub(crate) value: Value,
}

/// Two columns of four. Each fact has the same place for every operation,
/// so the eye finds it without reading, and one without a value leaves its
/// place empty.
///
/// Left: the operation, From, To, and Waits for or Not done. Right: Existing
/// files, Replaces, Uses and Done.
pub(crate) type Facts = [[Option<Fact>; 4]; 2];

/// What a button, a key or the row's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    CancelAll,
    /// Pause, Resume or Continue.
    Hold,
    First,
    /// Opens the dialog of the one selected copy or move.
    Edit,
    /// Cancel or Dismiss.
    End,
    /// Runs again what the selected operations left.
    Retry,
    Clear,
    /// The `Delete` key, which has no button.
    Delete,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Button {
    pub(crate) command: Command,
    pub(crate) caption: String,
    pub(crate) tip: String,
    pub(crate) icon: ButtonIcon,
    pub(crate) enabled: bool,
}

/// One call to the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Pause(OperationId, bool),
    Continue(OperationId),
    /// Puts the first before the second.
    Move(OperationId, OperationId),
    Edit(OperationId),
    Cancel(OperationId),
    /// Cancels it unless it has started by the time the queue is asked,
    /// which this page can't know yet.
    Withdraw(OperationId),
    Dismiss(OperationId),
    /// Takes everything off the operation's list.
    Clear(OperationId),
}

/// The page as the window shows it.
#[derive(Debug)]
pub(crate) struct Sheet {
    /// "2 running · 18 waiting", or "Finished · 34 failed · 156 kept".
    pub(crate) counts: String,
    /// What the drive cards follow.
    pub(crate) uses: Vec<Use>,
    /// `None` when the page opened on a queue where nothing works.
    pub(crate) progress: Option<Progress>,
    pub(crate) tab: Tab,
    /// The captions of the three tabs.
    pub(crate) tabs: [String; 3],
    pub(crate) rows: Rows,
    pub(crate) facts: Facts,
    /// Cancel all, which stands at the left, then the others in their order.
    pub(crate) buttons: Vec<Button>,
    /// The two lists of the Failed tab that is in front.
    pub(crate) lists: Option<Arc<failed::Lists>>,
    /// What stands in place of the files when none is shown.
    pub(crate) nothing: String,
    /// The files of `lists` that are selected, as [`Change::Files`] gave
    /// them, at their places of now.
    pub(crate) marked: Option<Arc<[usize]>>,
    pub(crate) footer: Option<Arc<failed::Footer>>,
    /// What the files are filtered by.
    pub(crate) find: String,
    operations: Vec<Operation>,
    selected: HashSet<OperationId>,
    /// The operation whose progress shows while it works.
    working: Option<OperationId>,
    /// The waiting operation whose facts lack its cost.
    unpriced: Option<OperationId>,
    /// What the ended operations left, and what of it their retries have.
    left: HashMap<OperationId, (Tries, Arc<Busy>)>,
}

impl Page {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn change(&mut self, change: Change, listed: &[Operation]) {
        match change {
            Change::Open => self.show(listed),
            Change::Attend(ids) => self.attend(ids, listed),
            Change::Close => {
                self.open = false;
                self.lists = None;
                self.mark(None);
            }
            Change::Select(ids) => self.select(ids),
            Change::Tab { tab, files } => {
                self.mark(None);
                self.turn(tab, files, listed);
            }
            Change::Files { lists, rows } => {
                let Some(shown) = &self.lists else {
                    return;
                };
                // The window can still show the lists before these, whose rows
                // name other files here.
                let rows = match rows {
                    Some(rows) if !shown.same_rows(&lists) => {
                        Some(same_files(&rows, &lists, shown))
                    }
                    rows => rows,
                };
                self.touched = true;
                self.mark(rows);
            }
            Change::Groups(keys) => {
                self.mark(None);
                self.touched = true;
                self.choice.select(keys);
            }
            Change::Fold(key, open) => self.choice.fold(key, open),
            Change::Sort(column) => {
                self.choice.sort = Some(HeaderSort::clicked(self.choice.sort, column));
            }
            Change::Find(text) => {
                self.mark(None);
                self.choice.find(text);
            }
            Change::Cost(id, cost) => {
                self.costs
                    .retain(|known, _| listed.iter().any(|one| one.id == *known));
                match cost {
                    Some(cost) => self.costs.insert(id, *cost),
                    None => self.costs.remove(&id),
                };
            }
        }
    }

    fn mark(&mut self, rows: Option<Vec<usize>>) {
        self.marked = rows.map(Arc::from);
        self.footer = None;
    }

    /// Keeps the same files selected in `lists`, which take the place of the
    /// lists that showed.
    fn follow_marked(&mut self, lists: &failed::Lists) {
        self.footer = None;
        let (Some(marked), Some(prior)) = (&self.marked, &self.lists) else {
            return;
        };
        if !lists.same_rows(prior) {
            self.marked = Some(same_files(marked, prior, lists).into());
        }
    }

    fn select(&mut self, ids: impl IntoIterator<Item = OperationId>) {
        self.selected = ids.into_iter().collect();
        self.watched = None;
    }

    /// Opens on what runs or waits, with the operation that was started
    /// last, else on the files that were not done.
    fn show(&mut self, listed: &[Operation]) {
        self.open = true;
        self.tried.clear();
        self.retrying = false;
        self.tab = Tab::Queue;
        self.choice = failed::Choice::default();
        let live = (listed.iter()).filter(|operation| is_live(operation));
        if let Some(newest) = live.map(|operation| operation.id).max() {
            return self.select([newest]);
        }
        // What the head kept of the last operation is over.
        (self.latest, self.stood, self.finished) = (None, None, false);
        let left = files_left(listed);
        if left.is_empty() {
            let interrupted =
                (listed.iter()).find(|one| matches!(retries::state(one), State::Interrupted));
            return self.select(interrupted.or(listed.first()).map(|one| one.id));
        }
        self.select(left);
        self.turn(Tab::Reasons, Vec::new(), listed);
    }

    fn attend(&mut self, ids: Vec<OperationId>, listed: &[Operation]) {
        if !self.open {
            self.show(listed);
        }
        self.mark(None);
        // Find could hide the files that the person comes for.
        self.choice.find(String::new());
        // Of files that a retry has, the queue says more.
        let left = (listed.iter())
            .filter(|one| ids.contains(&one.id) && lists_files(one))
            .any(|one| (self.tallies.get(&one.id)).is_none_or(|tally| tally.tries.free() > 0));
        self.tab = Tab::Queue;
        self.select(ids);
        if left {
            self.turn(Tab::Reasons, Vec::new(), listed);
        }
    }

    /// A look at the files changes no selection in the queue, and a choice
    /// among them does.
    fn turn(&mut self, tab: Tab, files: Vec<OperationId>, listed: &[Operation]) {
        let was = std::mem::replace(&mut self.tab, tab);
        if tab != Tab::Queue {
            self.choice.by_folder = tab == Tab::Folders;
        }
        if was == Tab::Queue && tab != Tab::Queue {
            self.touched = false;
            let these: Vec<Key> = (listed.iter())
                .filter(|one| lists_files(one) && self.selected.contains(&one.id))
                .map(|one| Key::Operation(one.id))
                .collect();
            self.choice.show(these);
        } else if was != Tab::Queue && tab == Tab::Queue {
            if !files.is_empty() {
                self.select(files);
            } else if self.touched {
                let operations: Vec<OperationId> = self.choice.operations();
                if !operations.is_empty() {
                    self.select(operations);
                }
            }
        } else if was != tab {
            // The groups of one tab are not those of the other, so its
            // operations stay selected.
            let operations = self.choice.operations();
            let keys = operations.into_iter().map(Key::Operation).collect();
            self.choice.show(keys);
        }
    }

    /// Follows the queue and says what the page shows of it.
    pub(crate) fn sheet(&mut self, words: &Words, now: Now) -> Sheet {
        self.follow(&now);
        let lists = (self.tab != Tab::Queue).then(|| {
            let busy = failed::ended(&now.listed)
                .map(|(operation, _)| Arc::clone(&self.tallies[&operation.id].busy))
                .collect();
            let listed = (&now.listed[..], busy);
            let prior = self.lists.as_deref();
            match failed::Lists::of(words, listed, &mut self.choice, prior) {
                Some(lists) => {
                    self.follow_marked(&lists);
                    Arc::new(lists)
                }
                None => Arc::clone(self.lists.as_ref().expect("only shown lists stay the same")),
            }
        });
        self.lists = lists.clone();
        if let (Some(lists), None) = (&lists, &self.footer) {
            let mut footer = lists.footer(words, self.marked.as_deref(), &self.local);
            if let Some(tried) = self.tried.values().copied().reduce(Tried::plus) {
                let parts = [footer.summary, tried.text(words)];
                let parts = parts.into_iter().filter(|part| !part.is_empty());
                footer.summary = joined_parts(words.strings, parts);
            }
            self.footer = Some(Arc::new(footer));
        }
        let failed: u64 = self.tallies.values().map(Tally::failed).sum();
        let by_reason = match failed {
            0 => words.text("operations_page.by_reason"),
            _ => words.strings.format(
                "operations_page.by_reason_count",
                &[&words.numbers.integer(failed)],
            ),
        };
        let in_turn = in_turn(&now.listed).len();
        let mut sheet = Sheet {
            counts: self.counts(words, &now),
            uses: devices::uses(words, &now.listed, now.meters),
            progress: self.progress(words, &now),
            tab: self.tab,
            tabs: [
                words.text("file_operations.queue_none"),
                by_reason,
                words.text("operations_page.by_folder"),
            ],
            rows: (now.listed.iter().enumerate())
                .map(|(at, operation)| self.row(words, operation, &now, at < in_turn))
                .collect::<Vec<_>>()
                .into(),
            facts: self.facts(words, &now),
            buttons: Vec::new(),
            nothing: (lists.as_deref())
                .map_or_else(String::new, |lists| nothing(words, lists, &now.listed)),
            lists,
            marked: self.marked.clone(),
            footer: self.footer.clone(),
            find: self.choice.text().to_owned(),
            selected: self.selected.clone(),
            working: self.at_work(&now.listed).map(|operation| operation.id),
            unpriced: (self.shown(&now.listed))
                .filter(|one| {
                    matches!(one.state, State::Waiting { .. })
                        && matches!(*one.request, Request::Copy { .. } | Request::Move { .. })
                        && !self.costs.contains_key(&one.id)
                })
                .map(|one| one.id),
            left: (now.listed.iter())
                .filter_map(|one| {
                    let tally = self.tallies.get(&one.id)?;
                    Some((one.id, (tally.tries, Arc::clone(&tally.busy))))
                })
                .collect(),
            operations: now.listed,
        };
        sheet.buttons = sheet.buttons(words, &sheet.selected);
        sheet
    }

    /// The operation that works now: the selected one when it runs, else the
    /// first that does, else the first that something holds up.
    fn at_work<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let first = |fits: fn(&Operation) -> bool| operations.iter().find(|one| fits(one));
        self.only(operations)
            .filter(|one| runs(one))
            .or_else(|| first(runs))
            .or_else(|| first(is_blocked))
            .or_else(|| first(has_started))
            .or_else(|| {
                first(|one| matches!(retries::state(one), State::Preparing | State::Prepared(_)))
            })
    }

    /// The operation whose facts show; `None` also for several.
    fn shown<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        (self.selected.len() < 2)
            .then(|| self.only(operations).or_else(|| self.at_work(operations)))
            .flatten()
    }

    fn only<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let mut selected = (operations.iter()).filter(|one| self.selected.contains(&one.id));
        selected.next().filter(|_| self.selected.len() == 1)
    }

    /// Which files Retry runs as administrator depends on their drives.
    pub(crate) fn know_drives(&mut self, local: &Arc<LocalDrives>) {
        if self.local != *local {
            self.local = Arc::clone(local);
            self.tallies.clear();
            self.footer = None;
        }
    }

    /// Notes the time of a snapshot, whose `work` has each retry as an
    /// operation of its own.
    pub(crate) fn clock(&mut self, work: &[Operation], now: Instant) {
        let mut before = std::mem::take(&mut self.since);
        self.since = (work.iter())
            .map(|one| (one.id, before.remove(&one.id).unwrap_or(now)))
            .collect();
        self.slow = (self.since.iter())
            .filter(|(_, since)| now.saturating_duration_since(**since) >= SLOW)
            .map(|(id, _)| *id)
            .collect();
    }

    /// Counts what the ended operations of `listed` left. A list that did not
    /// change, with the same unfinished retries, is not counted again.
    pub(crate) fn count(&mut self, listed: &[Operation]) {
        let mut tallies = std::mem::take(&mut self.tallies);
        let (slow, local) = (&self.slow, &self.local);
        self.tallies = (listed.iter())
            .filter_map(|operation| {
                let State::Ended(outcome) = &operation.state else {
                    return None;
                };
                // One that ends at once changes only the list, so no button
                // turns off for a moment. The queue leaves its files out of a
                // press meanwhile.
                let retries: Vec<&Retrying> = retries::unfinished(operation)
                    .filter(|retry| {
                        slow.contains(&retry.id) || matches!(retry.state, State::Interrupted)
                    })
                    .collect();
                let known = (tallies.remove(&operation.id))
                    .filter(|tally| {
                        Arc::ptr_eq(&tally.outcome, outcome) && tally.busy.is_of(&retries)
                    })
                    .unwrap_or_else(|| Tally::of(&operation.request, outcome, &retries, local));
                Some((operation.id, known))
            })
            .collect();
    }

    /// The status bar's warning: the files that failed, also so far, and the
    /// operations that were interrupted, until the person did or cleared them.
    /// Follows [`Self::count`] of `listed`.
    pub(crate) fn warning(&self, words: &Words, listed: &[Operation]) -> Option<Warning> {
        let these = |fits: &dyn Fn(&Operation) -> bool| -> Vec<OperationId> {
            (listed.iter())
                .filter(|one| fits(one))
                .map(|one| one.id)
                .collect()
        };
        let so_far = |one: &Operation| match &one.state {
            State::Running(running) => running.failed,
            _ => 0,
        };
        let interrupted = these(&|one| matches!(retries::state(one), State::Interrupted));
        let failed: u64 = self.tallies.values().map(Tally::failed).sum();
        let more: u64 = listed.iter().map(so_far).sum();
        let mut says = Vec::new();
        if failed > 0 {
            let files = words.count("operations_page.warning_failed", failed, &[]);
            says.push(match more {
                0 => files,
                _ => words.count("operations_page.warning_more", more, &[&files]),
            });
        } else if more > 0 {
            says.push(words.count("operations_page.warning_so_far", more, &[]));
        }
        if !interrupted.is_empty() {
            let count = interrupted.len() as u64;
            says.push(words.count("operations_page.warning_interrupted", count, &[]));
        }
        let (tip, operations) = if failed > 0 {
            let fails = |one: &Operation| self.tallies.get(&one.id).is_some_and(|t| t.failed() > 0);
            ("operations_page.warning_failed_tip", these(&fails))
        } else if more > 0 {
            (
                "operations_page.warning_more_tip",
                these(&|one| so_far(one) > 0),
            )
        } else if !interrupted.is_empty() {
            ("operations_page.warning_interrupted_tip", interrupted)
        } else {
            return None;
        };
        Some(Warning {
            text: joined_parts(words.strings, says),
            tip: words.text(tip),
            operations,
        })
    }

    /// "156 kept · 12 not moved", of the files that ended transfers of
    /// `listed` left alone, with the newest of those transfers.
    pub(crate) fn kept<'a>(
        &self,
        words: &Words,
        listed: &'a [Operation],
    ) -> Option<(&'a Operation, String)> {
        let left = |one: &&Operation| {
            is_transfer(&one.request)
                && (self.tallies.get(&one.id)).is_some_and(|tally| tally.left_alone() > 0)
        };
        let newest = listed.iter().filter(left).max_by_key(|one| one.id)?;
        let all =
            (listed.iter().filter(left)).filter_map(|one| Some((one, self.tallies.get(&one.id)?)));
        Some((newest, joined_parts(words.strings, left_alone(words, all))))
    }

    fn follow(&mut self, now: &Now) {
        self.count(&now.listed);
        self.follow_retries(now);
        let live = now.listed.iter().any(is_live);
        let was_finished = std::mem::replace(&mut self.finished, false);
        if let Some(working) = self.at_work(&now.listed) {
            let working = working.clone();
            let before = (self.stood.take()).filter(|stood| stood.id == working.id);
            self.stood = Some(Stood {
                id: working.id,
                running: match retries::state(&working) {
                    State::Running(running) => Some(running.clone()),
                    _ => before.and_then(|stood| stood.running),
                },
                whole: now.batch.amount(),
            });
            self.latest = Some(working);
        } else if live {
            self.latest = None;
        } else if let Some(latest) = &mut self.latest {
            if let Some(newest) = now.snapshot.iter().find(|one| one.id == latest.id) {
                *latest = newest.clone();
            }
            self.finished = true;
        }

        self.release(now);
        if self.finished && !was_finished && self.selected.is_empty() {
            self.select(files_left(&now.listed));
        }
    }

    /// Keeps what the retries come to. Those of one press on several
    /// operations count together, and the next press starts anew.
    fn follow_retries(&mut self, now: &Now) {
        let under_way = |one: &Operation| !one.retries.is_empty() && is_live(one);
        let retrying = now.listed.iter().any(under_way);
        if retrying && !self.retrying && !self.tried.is_empty() {
            self.tried.clear();
            self.footer = None;
        }
        self.retrying = retrying;
        // The queue's own list also has an operation whose files are all done.
        let mut before = std::mem::take(&mut self.counted);
        for operation in now.snapshot {
            for retry in &operation.retries {
                let Some(tried) = Tried::of(retry) else {
                    continue;
                };
                self.counted.insert(retry.id);
                if !before.remove(&retry.id) {
                    (self.tried.entry(operation.id))
                        .and_modify(|all| *all = all.then(tried))
                        .or_insert(tried);
                    self.footer = None;
                }
            }
        }
    }

    /// When the selected operation ends and another works, nothing is
    /// selected any more. The selection never moves to another operation by
    /// itself, because Cancel would then stop one that the person did not
    /// pick. A row picked after it ended stays selected, also while its files
    /// are tried again.
    fn release(&mut self, now: &Now) {
        let present: HashSet<OperationId> = now.listed.iter().map(|one| one.id).collect();
        self.selected.retain(|id| present.contains(id));
        let Some(only) = self.only(&now.listed) else {
            self.watched = None;
            return;
        };
        if !only.retries.is_empty() {
            self.watched = None;
        } else if is_live(only) {
            self.watched = Some(only.id);
        } else if self.watched == Some(only.id) && now.listed.iter().any(runs) {
            self.select([]);
        }
    }

    fn counts(&self, words: &Words, now: &Now) -> String {
        let count = |key, fits: &dyn Fn(&Operation) -> bool| {
            let count = now.listed.iter().filter(|one| fits(one)).count() as u64;
            (count > 0).then(|| words.count(key, count, &[]))
        };
        let on_hold =
            |one: &Operation| matches!(retries::state(one), State::Running(r) if r.paused);
        let interrupted = |one: &Operation| matches!(retries::state(one), State::Interrupted);
        let mut parts = Vec::new();
        if now.listed.iter().any(is_live) {
            parts.extend(count("operations_page.running", &runs));
            parts.extend(count("operations_page.blocked", &is_blocked));
            parts.extend(count("operations_page.waiting", &|one| {
                is_live(one) && !runs(one) && !is_blocked(one) && !on_hold(one)
            }));
            parts.extend(count("operations_page.paused", &on_hold));
            parts.extend(count("operations_page.interrupted", &interrupted));
            return joined_parts(words.strings, parts);
        }
        if self.finished || !self.tallies.is_empty() {
            parts.push(words.text(if self.was_cancelled() {
                "file_operations.cancelled"
            } else {
                "operations_page.finished"
            }));
        }
        let all = (now.listed.iter()).filter_map(|one| Some((one, self.tallies.get(&one.id)?)));
        parts.extend(tally(words, all));
        parts.extend(count("operations_page.interrupted", &interrupted));
        joined_parts(words.strings, parts)
    }

    /// Whether a Cancel ended the last operation, so the rest was not done.
    fn was_cancelled(&self) -> bool {
        let Some(latest) = self.latest.as_ref().filter(|_| self.finished) else {
            return false;
        };
        match self.tried.get(&latest.id) {
            Some(tried) => tried.cancelled,
            None => {
                matches!(&latest.state, State::Ended(outcome) if outcome.end == End::Cancelled)
            }
        }
    }

    /// Whether the last operation ended before its work was done: after a
    /// Cancel, on a full disk or by a refusal.
    fn stopped_short(&self) -> bool {
        let Some(latest) = self.latest.as_ref().filter(|_| self.finished) else {
            return false;
        };
        match self.tried.get(&latest.id) {
            Some(tried) => tried.stopped,
            None => {
                matches!(&latest.state, State::Ended(outcome) if outcome.end != End::Complete)
            }
        }
    }

    /// The files that `operation` could not do so far.
    fn failed(&self, operation: &Operation) -> u64 {
        match (retries::state(operation), &operation.state) {
            (State::Running(running), _) => running.failed,
            (State::Ended(_) | State::Interrupted, State::Ended(outcome)) => {
                self.tallies.get(&operation.id).map_or_else(
                    || Tally::of(&operation.request, outcome, &[], &self.local).failed(),
                    Tally::failed,
                )
            }
            _ => 0,
        }
    }

    fn progress(&self, words: &Words, now: &Now) -> Option<Progress> {
        let shown = self.latest.as_ref()?;
        let operation = &*retries::work(shown);
        let (strings, numbers) = (words.strings, words.numbers);
        // The bars of one that stopped short stay where they were.
        let short = self.stopped_short();
        let stood = (self.stood.as_ref()).filter(|stood| short && stood.id == operation.id);
        let tried = self.tried.get(&operation.id);
        let card = match stood.and_then(|stood| stood.running.as_ref()) {
            Some(running) => card(strings, numbers, operation, running),
            None => {
                let mut card = card_for(strings, numbers, operation);
                if short {
                    // It never ran, and an operation that ended has a full bar.
                    card.total_bar = Bar::Measured(Measure { done: 0, total: 1 });
                }
                if let (State::Ended(_), Some(tried)) = (&operation.state, tried) {
                    // The outcome also has the bytes of the runs before.
                    card.bytes = bytes(strings, numbers, tried.bytes);
                }
                card
            }
        };
        let items = match &operation.state {
            State::Ended(outcome) if !self.was_cancelled() => {
                let done = tried.map_or(outcome.completed, |tried| tried.done);
                words.count("file_operations.size_items", done, &[])
            }
            _ => card.items.clone(),
        };
        let blocked = is_blocked(operation);
        let line = |name: String, bar: Bar, amount: String| Line {
            gap: blocked.then(|| Gap::rest(bar)),
            paused: card.paused,
            ..Line::new(words, name, bar, amount)
        };
        let file = (card.file_bar)
            .filter(|_| !self.finished && !card.file.is_empty())
            .map(|bar| Line {
                tip: card.file_tip.clone(),
                ..line(name_of(&card.file).to_owned(), bar, card.file_bytes.clone())
            });
        let [rate, left] = pace(words, operation, now);
        let left = (!left.is_empty()).then(|| strings.format("operations_page.time", &[&left]));
        let blocked: Vec<&Operation> = now.listed.iter().filter(|one| is_blocked(one)).collect();
        Some(Progress {
            activity: self.activity(words, operation),
            speed: joined_parts(strings, [rate].into_iter().chain(left)),
            operation: line(items, card.total_bar, card.bytes.clone()),
            file,
            whole: (now.batch.count() > 1 || !blocked.is_empty())
                .then(|| self.whole(words, now.batch)),
            silent: silent(words, &blocked),
        })
    }

    fn whole(&self, words: &Words, batch: &Batch) -> Line {
        let amount = match &self.stood {
            Some(stood) if self.was_cancelled() => stood.whole,
            _ => batch.amount(),
        };
        let bar = amount.map_or_else(|| batch.bar(), |(measure, _)| Bar::Measured(measure));
        let size = |n| bytes(words.strings, words.numbers, n);
        let bytes = match amount {
            Some((all, true)) => (words.strings).format(
                "file_operations.bytes_of",
                &[&size(all.done), &size(all.total)],
            ),
            _ => String::new(),
        };
        Line {
            gap: batch.gap(),
            ..Line::new(words, words.text("operations_page.whole"), bar, bytes)
        }
    }

    /// What `operation` does, or how it ended.
    fn activity(&self, words: &Words, operation: &Operation) -> String {
        let (strings, numbers) = (words.strings, words.numbers);
        let request = &operation.request;
        let state = |key: &str| joined_parts(strings, [words.text(key), name(words, request)]);
        if matches!(retries::state(operation), State::Ended(_))
            && let Some(tried) = self.tried.get(&operation.id)
        {
            return joined_parts(strings, [name(words, request), tried.text(words)]);
        }
        let says = match retries::state(operation) {
            _ if is_blocked(operation) => state("operations_page.is_blocked"),
            State::Running(running) => match held(running) {
                Some(key) => state(key),
                None if running.phase == gozler_fileops::RunningPhase::Comparing => {
                    words.text("sync.comparing")
                }
                None if retries::shown(operation).is_some() => strings.format(
                    "file_operations.running_label",
                    &[
                        strings.text(doing_key(operation, running)),
                        &subject(words, request),
                    ],
                ),
                None => doing_line(strings, numbers, request),
            },
            State::Ended(outcome) if outcome.end == End::Cancelled => {
                state("file_operations.cancelled")
            }
            State::Ended(outcome) => {
                let mut completion = Completion::of(request, outcome);
                // The page counts what failed apart from what was left
                // alone. One rename has no count: it says that it failed.
                if !matches!(completion.kind, Completed::Rename { .. }) {
                    completion.failed = 0;
                }
                completion_line(strings, numbers, &completion)
            }
            _ => state(retries::preparing(operation)),
        };
        let failed = self.failed(operation);
        let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
        joined_parts(strings, [says].into_iter().chain(failed))
    }

    /// The row of `operation`, which is one of [`in_turn`] or not.
    fn row(&self, words: &Words, operation: &Operation, now: &Now, in_turn: bool) -> Row {
        let (strings, numbers) = (words.strings, words.numbers);
        let [speed, left] = pace(words, operation, now);
        Row {
            id: operation.id,
            glyph: glyph_of(&operation.request),
            // Its own state: a retry goes first by itself.
            movable: is_transfer(&operation.request)
                && match operation.state {
                    State::Waiting { .. } => true,
                    State::Running(_) => in_turn,
                    _ => false,
                },
            stuck: match retries::state(operation) {
                State::Running(running) => stuck(strings, &operation.request, running),
                _ => None,
            },
            cells: [
                name(words, &operation.request),
                source_drive(words, operation),
                target_of(&operation.request).unwrap_or_default(),
                self.status(words, operation, now),
                bytes_left(operation).map_or_else(String::new, |n| bytes(strings, numbers, n)),
                speed,
                left,
            ],
        }
    }

    /// The few words of the Status column.
    fn status(&self, words: &Words, operation: &Operation, now: &Now) -> String {
        let strings = words.strings;
        let state = match retries::state(operation) {
            State::Running(running) => {
                let share = measure_of(running).map(|measure| percent(words, measure));
                let done = || items_done(strings, words.numbers, &operation.request, running.items);
                match (held(running), &running.waiting_for, share) {
                    (Some(_), _, Some(share)) if running.paused => {
                        strings.format("operations_page.paused_at", &[&share])
                    }
                    (Some(key), _, Some(share)) => {
                        strings.format("operations_page.comma", &[strings.text(key), &share])
                    }
                    (Some(key), _, None) => words.text(key),
                    (None, Some(location), share) => {
                        let silent =
                            words.count("operations_page.silent", 1, &[drive(&text_of(location))]);
                        match share {
                            Some(share) => {
                                strings.format("operations_page.comma", &[&silent, &share])
                            }
                            None => silent,
                        }
                    }
                    (None, None, share) => {
                        let doing = strings.text(retries::shown(operation).map_or_else(
                            || doing(&operation.request, running),
                            |retry| retries::busy_text(retry.how),
                        ));
                        match share {
                            Some(share) => {
                                strings.format("file_operations.running_label", &[doing, &share])
                            }
                            None => joined_parts(strings, [doing.to_owned(), done()]),
                        }
                    }
                }
            }
            State::Waiting {
                reason: Wait::Edit, ..
            } => words.text("operations_page.editing"),
            State::Waiting {
                reason: Wait::Paused,
                ..
            } => words.text("file_operations.paused"),
            State::Waiting {
                short: Some(drive), ..
            } => strings.format("operations_page.short", &[&text_of(drive)]),
            State::Waiting { .. } => match holders(words, operation, now) {
                names if names.is_empty() => words.text("file_operations.waiting"),
                names => strings.format("operations_page.waits_for", &[&list(words, &names)]),
            },
            State::Preparing | State::Prepared(_) => words.text(retries::preparing(operation)),
            State::Compared(_) => words.text("sync.review"),
            State::Interrupted => words.text("file_operations.interrupted"),
            State::Ended(_) if self.tried.contains_key(&operation.id) => {
                let tried = self.tried[&operation.id];
                // Files that this retry did not have can have failed too.
                let failed = (self.failed(operation).saturating_sub(tried.failed) > 0)
                    .then(|| words.count("operations_page.failed", self.failed(operation), &[]));
                let known = (self.tallies.get(&operation.id)).map(|known| (operation, known));
                let says = [tried.text(words)].into_iter().chain(failed);
                return joined_parts(strings, says.chain(left_alone(words, known)));
            }
            State::Ended(outcome) => {
                let cancelled = (outcome.end == End::Cancelled)
                    .then(|| words.text("file_operations.cancelled"));
                let known = self
                    .tallies
                    .get(&operation.id)
                    .map(|known| (operation, known));
                let says: Vec<String> = cancelled.into_iter().chain(tally(words, known)).collect();
                return if says.is_empty() {
                    words.text("file_operations.completed")
                } else {
                    joined_parts(strings, says)
                };
            }
        };
        let failed = self.failed(operation);
        let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
        joined_parts(strings, [state].into_iter().chain(failed))
    }

    fn facts(&self, words: &Words, now: &Now) -> Facts {
        if self.selected.len() > 1 {
            let these = (now.listed.iter()).filter(|one| self.selected.contains(&one.id));
            return self.together(words, &these.collect::<Vec<_>>());
        }
        let selected = self.only(&now.listed);
        let working = self.at_work(&now.listed);
        let Some(operation) = selected.or(working) else {
            return Default::default();
        };
        let operation = &*retries::work(operation);
        let (strings, numbers) = (words.strings, words.numbers);
        let label = match &operation.state {
            _ if selected.is_some() => "operations_page.selected",
            _ if is_blocked(operation) => "operations_page.is_blocked",
            State::Running(running) => held(running).unwrap_or("operations_page.is_running"),
            _ => "file_operations.preparing",
        };
        let ends = card_ends(strings, numbers, operation);
        let items = match &operation.state {
            State::Running(running) => counts(strings, numbers, &operation.request, running).0,
            State::Waiting {
                total: Some(total), ..
            } => words.count("file_operations.size_items", total.items, &[]),
            State::Ended(outcome) => {
                words.count("file_operations.size_items", outcome.completed, &[])
            }
            _ => String::new(),
        };
        let named = [name(words, &operation.request), items]
            .into_iter()
            .filter(|part| !part.is_empty())
            .reduce(|all, part| strings.format("operations_page.comma", &[&all, &part]));
        let waits = match &operation.state {
            State::Running(running) if is_blocked(operation) => {
                (running.waiting_for.as_ref()).map(|location| {
                    let location = text_of(location);
                    strings.format("operations_page.to_answer", &[drive(&location)])
                })
            }
            _ => Some(list(words, &holders(words, operation, now))),
        };
        let last = match self.tallies.get(&operation.id) {
            Some(tally) => fact(
                words,
                "operations_page.not_done",
                Some(failed::causes_text(words, &tally.causes)),
            ),
            None => fact(words, "operations_page.waits", waits),
        };
        let is_working = working.is_some_and(|working| working.id == operation.id);
        let cost = self.costs.get(&operation.id);
        let moves = matches!(*operation.request, Request::Move { .. });
        [
            [
                fact(words, label, named),
                fact(words, "file_operations.from", Some(ends.from)),
                fact(words, "file_operations.to", ends.to),
                last,
            ],
            [
                fact(words, "operations_page.existing", rule(words, operation)),
                cost.and_then(|cost| {
                    let replaces = cost.replaces(words, moves).text;
                    fact(words, "operations_page.replaces", Some(replaces))
                }),
                cost.map(|cost| Fact {
                    label: words.text("operations_page.uses"),
                    value: cost.uses_value(words),
                }),
                // The progress says it for the operation that works.
                (!is_working).then(|| done_fact(words, operation)).flatten(),
            ],
        ]
    }

    /// Of several operations, what they have in common to decide on.
    fn together(&self, words: &Words, these: &[&Operation]) -> Facts {
        let jobs = words.count("file_operations.jobs", these.len() as u64, &[]);
        let listed: u64 = (these.iter())
            .filter_map(|one| self.tallies.get(&one.id))
            .map(|tally| tally.failed() + tally.left_alone())
            .sum();
        let mut rules: Vec<String> = these.iter().filter_map(|one| rule(words, one)).collect();
        rules.sort_unstable();
        rules.dedup();
        let rule = match rules.len() {
            0 | 1 => rules.pop(),
            _ => Some(words.text("operations_page.different")),
        };
        let left = left_text(words, these, |known| known).or_else(|| sizes_unknown(words, these));
        let files = (listed > 0).then(|| words.count("operations_page.files", listed, &[]));
        [
            [
                fact(words, "operations_page.selected", Some(jobs)),
                None,
                None,
                fact(words, "operations_page.not_done", files),
            ],
            [
                fact(words, "operations_page.existing", rule),
                None,
                None,
                fact(words, "operations_page.left", left),
            ],
        ]
    }
}

/// `None` when there is nothing to say.
fn fact(words: &Words, label: &str, value: Option<String>) -> Option<Fact> {
    let value = value.filter(|value| !value.is_empty())?;
    Some(Fact {
        label: words.text(label),
        value: Value::Text(value),
    })
}

fn done_fact(words: &Words, operation: &Operation) -> Option<Fact> {
    let size = |n| bytes(words.strings, words.numbers, n);
    let value = match &operation.state {
        State::Running(running) if moves_bytes(running) => {
            let (done, total) = done_of(running)?;
            let measure = Measure {
                done: done.bytes,
                total: total.bytes,
            };
            let of = size(total.bytes);
            Value::Parts([
                size(done.bytes),
                percent(words, measure),
                words.strings.format("operations_page.share_of", &[&of]),
            ])
        }
        // An ended operation keeps no total.
        State::Ended(outcome) if outcome.bytes > 0 => Value::Text(size(outcome.bytes)),
        _ => return None,
    };
    Some(Fact {
        label: words.text("operations_page.done"),
        value,
    })
}

/// The rule for existing files, which a rename in place does not use.
fn rule(words: &Words, operation: &Operation) -> Option<String> {
    if renamed(&operation.request).is_some() {
        return None;
    }
    let policy = operation.request.policy()?;
    Some(without_access_key(policy_name(words.strings, policy)))
}

/// "34 failed · 156 kept · 1 not copied · 12 not moved": files that failed,
/// that a rule left alone, that the dialog left out of a copy, and that a
/// move left at their source.
fn tally<'a>(
    words: &Words,
    these: impl IntoIterator<Item = (&'a Operation, &'a Tally)>,
) -> Vec<String> {
    let these: Vec<_> = these.into_iter().collect();
    let failed: u64 = these.iter().map(|(_, tally)| tally.failed()).sum();
    let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
    failed.into_iter().chain(left_alone(words, these)).collect()
}

/// The counts of the files that did not fail. "Kept" says that the
/// destination has the file, which is not so for an item that the dialog
/// left out.
fn left_alone<'a>(
    words: &Words,
    these: impl IntoIterator<Item = (&'a Operation, &'a Tally)>,
) -> Vec<String> {
    let (mut kept, mut uncopied, mut unmoved) = (0, 0, 0);
    for (operation, tally) in these {
        if matches!(*operation.request, Request::Move { .. }) {
            unmoved += tally.left_alone();
        } else {
            kept += tally.left_alone() - tally.left_out;
            uncopied += tally.left_out;
        }
    }
    [
        ("operations_page.kept", kept),
        ("operations_page.uncopied", uncopied),
        ("operations_page.unmoved", unmoved),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| words.count(key, count, &[]))
    .collect()
}

/// The operations whose files the Failed tabs are opened for. An interrupted
/// retry is continued or dismissed on the queue.
fn files_left(listed: &[Operation]) -> Vec<OperationId> {
    (listed.iter())
        .filter(|one| lists_files(one) && !matches!(retries::state(one), State::Interrupted))
        .map(|operation| operation.id)
        .collect()
}

fn silent(words: &Words, blocked: &[&Operation]) -> Option<Silent> {
    let mut drives: Vec<String> = Vec::new();
    for operation in blocked {
        if let State::Running(running) = retries::state(operation)
            && let Some(location) = &running.waiting_for
        {
            let location = text_of(location);
            let drive = drive(&location).to_owned();
            if !drives.contains(&drive) {
                drives.push(drive);
            }
        }
    }
    if drives.is_empty() {
        return None;
    }
    let left = left_text(words, blocked, |known| {
        (words.strings).format("operations_page.blocked_amount", &[&known])
    });
    Some(Silent {
        warning: words.count(
            "operations_page.silent",
            drives.len() as u64,
            &[&list(words, &drives)],
        ),
        amount: left
            .unwrap_or_else(|| words.count("operations_page.blocked", blocked.len() as u64, &[])),
        operations: blocked.iter().map(|one| one.id).collect(),
    })
}

/// Why no file is shown.
fn nothing(words: &Words, lists: &failed::Lists, listed: &[Operation]) -> String {
    if lists.count() > 0 {
        return String::new();
    }
    if lists.has_groups() {
        return words.text("operations_page.choose");
    }
    if lists.is_filtered() {
        return words.text("operations_page.no_matches");
    }
    let failing: u64 = (listed.iter())
        .map(|one| match &one.state {
            State::Running(running) => running.failed,
            _ => 0,
        })
        .sum();
    match failing {
        0 => words.text("operations_page.no_files"),
        _ => words.count("operations_page.failed_so_far", failing, &[]),
    }
}

impl Sheet {
    pub(crate) fn selected(&self) -> &HashSet<OperationId> {
        &self.selected
    }

    /// Whether `command` can act on `operation`.
    fn applies(&self, command: Command, operation: &Operation) -> bool {
        let state = retries::state(operation);
        let is_transfer = operation.request.is_transfer();
        match command {
            Command::CancelAll => is_live(operation),
            Command::End => !matches!(state, State::Ended(_)),
            Command::Hold => {
                // Pause does not stop one that waits, but Resume goes on
                // with one that was paused before it started.
                is_on_hold(operation) || is_transfer && matches!(state, State::Running(_))
            }
            // A retry goes first by itself.
            Command::First => {
                is_transfer
                    && match &operation.state {
                        State::Waiting { .. } => true,
                        State::Running(running) => running.yielded,
                        _ => false,
                    }
            }
            Command::Edit => operation.editable,
            Command::Retry => {
                (self.left.get(&operation.id)).is_some_and(|(tries, _)| tries.can(Retry::Again) > 0)
            }
            Command::Clear => match &operation.state {
                // A cancelled operation gets its list when its threads have
                // ended, and has nothing to clear until then.
                State::Ended(outcome)
                    if outcome.end == End::Cancelled && outcome.listed.is_empty() =>
                {
                    false
                }
                // An unfinished retry keeps its files on the list.
                State::Ended(outcome) => {
                    let busy = self.busy(operation);
                    busy == 0 || outcome.listed.len() as u64 > busy
                }
                _ => false,
            },
            // It never stops what has started, and what is interrupted has.
            Command::Delete => !has_started(operation) && !matches!(state, State::Interrupted),
        }
    }

    /// How many files of `operation` its unfinished retries have.
    fn busy(&self, operation: &Operation) -> u64 {
        (self.left.get(&operation.id)).map_or(0, |(tries, _)| tries.busy())
    }

    /// Whether `command` takes the files of `operation` off its list, instead
    /// of stopping the work on them.
    fn clears(command: Command, operation: &Operation) -> bool {
        matches!(operation.state, State::Ended(_))
            && (command == Command::Clear || matches!(retries::state(operation), State::Ended(_)))
    }

    /// What Retry on the queue runs again. `None` when a delete is among other
    /// operations: the person looks at its files first.
    pub(crate) fn retried(&self, targets: &[OperationId]) -> Option<Chosen> {
        let these = self.still(Command::Retry, targets);
        let these: Vec<(&Operation, &(Tries, Arc<Busy>))> = (these.into_iter())
            .filter_map(|one| Some((one, self.left.get(&one.id)?)))
            .collect();
        let deleting = (these.iter())
            .filter(|(_, (tries, _))| tries.deletes())
            .count();
        (deleting == 0 || deleting == these.len()).then(|| {
            let files = these.into_iter();
            Chosen::Operations(
                files
                    .map(|(one, (_, busy))| (one.clone(), Arc::clone(busy)))
                    .collect(),
            )
        })
    }

    /// The operations that `command` acts on while `selected` are selected,
    /// in the queue's order. The list can be ahead of this sheet. With
    /// nothing selected only Pause acts, on the operation that is shown,
    /// because a wrong Pause loses nothing.
    pub(crate) fn targets(
        &self,
        command: Command,
        selected: &HashSet<OperationId>,
    ) -> Vec<OperationId> {
        let acts = |one: &&Operation| match command {
            Command::CancelAll => true,
            // Its dialog changes one operation.
            Command::Edit if selected.len() > 1 => false,
            Command::Hold if selected.is_empty() => self.working == Some(one.id),
            _ => selected.contains(&one.id),
        };
        (self.operations.iter())
            .filter(acts)
            .filter(|one| self.applies(command, one))
            .map(|one| one.id)
            .collect()
    }

    /// The operations of `targets` that `command` still applies to.
    fn still(&self, command: Command, targets: &[OperationId]) -> Vec<&Operation> {
        let targets: HashSet<&OperationId> = targets.iter().collect();
        (self.operations.iter())
            .filter(|one| targets.contains(&one.id) && self.applies(command, one))
            .collect()
    }

    fn front(&self) -> Option<OperationId> {
        front(&self.operations)
    }

    /// The waiting operation whose cost the page wants to show and lacks.
    pub(crate) fn unpriced(&self) -> Option<&Operation> {
        let id = self.unpriced?;
        self.operations.iter().find(|one| one.id == id)
    }

    /// What the window asks the queue to do for `command` once the person
    /// agreed. The queue went on while a question was open, so an operation
    /// that ended or started meanwhile is left out where the command no
    /// longer applies to it.
    pub(crate) fn steps(&self, command: Command, targets: &[OperationId]) -> Vec<Step> {
        let mut these = self.still(command, targets);
        match command {
            Command::Hold => {
                let resumes = these.iter().all(|one| is_on_hold(one));
                (these.iter())
                    .filter(|one| is_on_hold(one) == resumes)
                    .map(|one| {
                        if is_continued(one) {
                            Step::Continue(one.id)
                        } else {
                            Step::Pause(one.id, !resumes)
                        }
                    })
                    .collect()
            }
            // Each one goes before those put first earlier, so the last
            // goes first and their order stays.
            Command::First => (self.front().into_iter())
                .flat_map(|front| these.iter().rev().map(move |one| Step::Move(one.id, front)))
                .collect(),
            Command::Edit => these.iter().map(|one| Step::Edit(one.id)).collect(),
            // [`Self::retried`] says what it runs.
            Command::Retry => Vec::new(),
            Command::CancelAll | Command::End | Command::Clear | Command::Delete => {
                // What waits goes first, so it does not start when the one
                // before it stops.
                these.sort_by_key(|one| has_started(one));
                (these.iter())
                    .map(|one| match retries::state(one) {
                        _ if Self::clears(command, one) => Step::Clear(one.id),
                        State::Interrupted => Step::Dismiss(one.id),
                        _ if command == Command::Delete => Step::Withdraw(one.id),
                        _ => Step::Cancel(one.id),
                    })
                    .collect()
            }
        }
    }

    /// What the page asks before `command` acts on `targets`. Clear always
    /// asks, because a key meant for a panel can land on the page just as it
    /// opens, and nothing brings the list back.
    pub(crate) fn question(
        &self,
        words: &Words,
        command: Command,
        targets: &[OperationId],
    ) -> Option<Question> {
        if matches!(
            command,
            Command::Hold | Command::First | Command::Edit | Command::Retry
        ) {
            return None;
        }
        let these = self.still(command, targets);
        let files = |one: &&Operation| match &one.state {
            State::Ended(outcome) if Self::clears(command, one) => {
                Some((outcome.listed.len() as u64).saturating_sub(self.busy(one)))
            }
            _ => None,
        };
        let ended = these.iter().filter_map(files).count();
        let stops = (these.len() - ended) as u64;
        if ended > 0 {
            let files: u64 = these.iter().filter_map(files).sum();
            return Some(clear_question(words, files, stops));
        }
        if stops == 0 || (stops == 1 && command != Command::CancelAll) {
            return None;
        }
        let (title, asks) = match command {
            Command::CancelAll => ("file_operations.cancel_all", "operations_page.cancel"),
            _ if self.dismisses(&these) => ("file_operations.dismiss", "operations_page.dismiss"),
            _ => ("file_operations.cancel", "operations_page.cancel"),
        };
        Some(asked(
            words,
            words.text(title),
            words.count(asks, stops, &[]),
            words.text("operations_page.cancel_body"),
        ))
    }

    fn dismisses(&self, these: &[&Operation]) -> bool {
        !these.is_empty()
            && (these.iter()).all(|one| matches!(retries::state(one), State::Interrupted))
    }

    /// The buttons while `selected` are selected.
    pub(crate) fn buttons(&self, words: &Words, selected: &HashSet<OperationId>) -> Vec<Button> {
        let held = self.still(Command::Hold, &self.targets(Command::Hold, selected));
        let (hold, play) = if !held.is_empty() && held.iter().all(|one| is_continued(one)) {
            ("file_operations.continue", Glyph::Play)
        } else if !held.is_empty() && held.iter().all(|one| is_on_hold(one)) {
            ("file_operations.resume", Glyph::Play)
        } else {
            ("file_operations.pause", Glyph::Pause)
        };
        let ends = self.still(Command::End, &self.targets(Command::End, selected));
        let (end, end_tip) = if self.dismisses(&ends) {
            ("file_operations.dismiss", "operations_page.dismiss_tip")
        } else {
            ("file_operations.cancel", "operations_page.cancel_tip")
        };
        let left = (selected.iter())
            .filter_map(|id| self.left.get(id).map(|(tries, _)| *tries))
            .fold(Tries::default(), Tries::plus);
        [
            (
                Command::CancelAll,
                "file_operations.cancel_all",
                "operations_page.cancel_all_tip",
                Glyph::Cancel,
            ),
            (Command::Hold, hold, "", play),
            (
                Command::First,
                "operations_page.run_first",
                "operations_page.run_first_tip",
                Glyph::Upload,
            ),
            (
                Command::Edit,
                "operations_page.edit",
                "operations_page.edit_tip",
                Glyph::Edit,
            ),
            (Command::End, end, end_tip, Glyph::Cancel),
            (Command::Retry, "operations_page.retry", "", Glyph::Refresh),
            (
                Command::Clear,
                "button.clear",
                "operations_page.clear_tip",
                Glyph::EraseTool,
            ),
        ]
        .map(|(command, caption, tip, glyph)| Button {
            command,
            caption: words.text(caption),
            tip: if command == Command::Retry {
                left.tip(words, Retry::Again)
            } else if tip.is_empty() {
                String::new()
            } else {
                words.text(tip)
            },
            icon: if command == Command::Retry {
                left.icon(Retry::Again, glyph)
            } else {
                ButtonIcon::Glyph(glyph)
            },
            enabled: !self.targets(command, selected).is_empty()
                && (command != Command::First || self.front().is_some()),
        })
        .into()
    }
}

/// Those of `operations` that stand before all that wait. A waiting transfer
/// can go before one that runs among them. One that runs after them lost its
/// drive, and the queue lets nothing go before it.
fn in_turn(operations: &[Operation]) -> &[Operation] {
    let waits = |one: &Operation| matches!(one.state, State::Waiting { .. });
    let end = operations.iter().position(waits);
    &operations[..end.unwrap_or(operations.len())]
}

/// The running transfer that Run first goes before. A retry goes on first all
/// the same, and the chosen operation comes right after it.
pub(crate) fn front(operations: &[Operation]) -> Option<OperationId> {
    (in_turn(operations).iter())
        .find(|one| {
            one.request.is_transfer()
                && matches!(retries::state(one), State::Running(running) if !running.yielded)
        })
        .map(retries::id)
}

/// Whether only the person can let it go on: a pause, or what Continue is
/// for.
fn is_on_hold(operation: &Operation) -> bool {
    match retries::state(operation) {
        State::Running(running) => running.paused,
        State::Waiting { reason, .. } => *reason == Wait::Paused,
        _ => is_continued(operation),
    }
}

/// Whether Continue lets it go on: work that a crash cut, or a
/// synchronization whose comparison waits for the person, which the
/// Synchronize dialog then shows.
fn is_continued(operation: &Operation) -> bool {
    matches!(
        retries::state(operation),
        State::Interrupted | State::Compared(_)
    )
}

/// The question before `files` leave the list, and before `stops` operations
/// that wait are cancelled with them.
pub(super) fn clear_question(words: &Words, files: u64, stops: u64) -> Question {
    let mut body = words.text("operations_page.clear_body");
    if stops > 0 {
        body.push('\n');
        body.push_str(&words.count("operations_page.clear_cancels", stops, &[]));
    }
    asked(
        words,
        words.text("button.clear"),
        words.count("operations_page.clear", files, &[]),
        body,
    )
}

/// Yes and No, because "Cancel" under "Cancel 3 operations?" says two things.
pub(super) fn asked(words: &Words, title: String, instruction: String, body: String) -> Question {
    Question {
        title,
        instruction,
        body: QuestionBody::Text(body),
        footer: None,
        confirm: words.text("button.yes"),
        cancel: words.text("button.no"),
        guard: Guard::Warning,
        elevates: false,
    }
}

#[cfg(test)]
mod tests;
