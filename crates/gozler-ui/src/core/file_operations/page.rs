//! What the File operations page says and decides (DESIGN.md: What the queue
//! and its failed files say): the title, the rows of the queue and of the
//! deletes, the facts of one operation, and what each button does. The
//! progress is in [`progress`], and the files that were not done are in
//! [`super::failed`]. The window places controls and copies these texts and
//! states into them.

mod progress;

pub(crate) use progress::{Fast, Line};

use super::batch::Batch;
use super::cost::Cost;
use super::devices;
use super::failed::{self, Cause, Grouping, Key, Source};
use super::retries::{self, Busy, Chosen, Hold, LocalDrives, Tried, Tries};
use super::*;
use crate::core::captions::ButtonIcon;
use crate::core::drives::Use;
use crate::core::status_transfer::{self, Warning};
use crate::core::work::{BUSY, SLOW};
use gozler_fileops::{Disk, Retry, Retrying};

const QUEUE: [&str; 8] = [
    "operations_page.operation",
    "file_operations.from",
    "file_operations.to",
    "operations_page.status",
    "operations_page.left",
    "operations_page.speed",
    "drives.operations_unit",
    "operations_page.time_left",
];

/// A delete goes nowhere and moves no bytes, so it has no To and no Speed. Its
/// other columns stand where those of the queue do.
const DELETES: [&str; 6] = [
    "operations_page.operation",
    "file_operations.from",
    "operations_page.status",
    "operations_page.left",
    "drives.operations_unit",
    "operations_page.time_left",
];

/// The columns of the list of operations on `tab`.
pub(crate) fn columns(tab: Tab) -> &'static [&'static str] {
    match tab {
        Tab::Queue => &QUEUE,
        Tab::Deletes => &DELETES,
    }
}

/// How many of [`columns`], at their end, hold numbers.
pub(crate) fn numbers(tab: Tab) -> usize {
    match tab {
        Tab::Queue => 4,
        Tab::Deletes => 3,
    }
}

/// Which of its two sides the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    /// The drives, the progress, and the operations on two tabs.
    #[default]
    Operations,
    /// The files that were not done, of every operation.
    Failures,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    /// Copies, moves and whatever else is not a delete.
    #[default]
    Queue,
    /// A delete starts at once and waits for no drive, so it is not in the
    /// queue's order.
    Deletes,
}

impl Tab {
    pub(crate) const ALL: [Tab; 2] = [Tab::Queue, Tab::Deletes];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Tab::Queue => "operations_page.transfers",
            Tab::Deletes => "operations_page.deletes",
        }
    }

    /// The tab whose list has `operation`.
    fn of(operation: &Operation) -> Tab {
        if is_delete(&operation.request) {
            Tab::Deletes
        } else {
            Tab::Queue
        }
    }

    fn lists(self, operation: &Operation) -> bool {
        self == Tab::of(operation)
    }
}

/// A tab as the row of tabs shows it.
#[derive(Debug, PartialEq)]
pub(crate) struct TabLabel {
    /// "Deletes 39%" or "Deletes (2)".
    pub(crate) caption: String,
    /// What the number in the caption counts; empty without one.
    pub(crate) tip: String,
}

/// The link at the top right of the page, which goes to its other view. It has
/// one place on both, so a second click goes back.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Flip {
    /// "3 failed", "634 not copied" or "File operations".
    pub(crate) text: String,
    pub(crate) glyph: Glyph,
    pub(crate) tip: String,
}

/// What the person did on the page.
#[derive(Debug)]
pub(crate) enum Change {
    /// Opens the page on the operations, or takes the open one there. The tab
    /// goes before the other when it has a row: the status bar's entry of the
    /// transfers opens the queue, and its entry of a delete opens the deletes.
    Open(Option<Tab>),
    /// Opens the page on every file that was not done, or takes the open one
    /// there.
    Failures,
    /// Shows the files that these operations left, or their own tab when none
    /// of them left any.
    Attend(Vec<OperationId>),
    /// Returns to the view that the person came from ([`Sheet::returns`]).
    Back,
    Close,
    /// Selects these rows of the queue or of the deletes.
    Select(Vec<OperationId>),
    /// Goes to another tab.
    Turn(Tab),
    /// One press paused these.
    Paused(Vec<OperationId>),
    Regroup(Grouping),
    /// Selects these groups of files.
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
    /// What the window read of the file that [`Sheet::unread`] named.
    Read(LookAt, Look),
}

/// A listed file that the facts say more of than its operation told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LookAt {
    pub(crate) path: PathBuf,
    /// The one that the destination has, for a file that a rule left alone.
    /// `None` for a link that the destination can't hold, whose target counts.
    pub(crate) other: Option<PathBuf>,
}

/// What the window read of a [`LookAt`]; `None` where it could not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// Of the file, and of the one at the destination.
    Files([Option<Version>; 2]),
    /// What the link points to.
    Link(Option<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Version {
    pub(crate) bytes: u64,
    /// A `FILETIME`.
    pub(crate) modified: i64,
}

impl Version {
    /// "3.20 MB, 12 May 2025 14:02".
    fn text(self, words: &Words) -> String {
        let size = bytes(words.strings, words.numbers, self.bytes);
        commas(words, [size, words.numbers.date_time(self.modified)])
    }
}

/// The operations as one pass of the follower sees them.
pub(crate) struct Now<'a> {
    /// The queue's own list, where every operation ends.
    pub(crate) snapshot: &'a [Operation],
    /// What the page lists: work, and what ended until the person clears it.
    pub(crate) listed: Vec<Operation>,
    pub(crate) meters: &'a HashMap<OperationId, Meter>,
    /// Counts the transfers.
    pub(crate) batch: &'a Batch,
    pub(crate) deletes: &'a Batch,
}

impl<'a> Now<'a> {
    /// The counter of everything on `tab`.
    fn counts(&self, tab: Tab) -> &'a Batch {
        match tab {
            Tab::Queue => self.batch,
            Tab::Deletes => self.deletes,
        }
    }

    /// How fast `operation` or its retry goes; `None` unless it runs, and
    /// until its speed is known.
    fn speed(&self, operation: &Operation) -> Option<Speed> {
        let State::Running(running) = retries::state(operation) else {
            return None;
        };
        let meter = self.meters.get(&retries::id(operation))?;
        meter.speed().filter(|_| running.is_active())
    }
}

/// How many files an operation lists for each cause, counted once for each
/// list and each change of its retries, because a list can hold 100,000 files.
#[derive(Debug)]
struct Tally {
    source: Source,
    causes: Vec<(Cause, u64)>,
    failed: u64,
    /// The items that did not fail and that the destination lacks: the dialog
    /// showed that they don't fit, or the drive can't hold links.
    absent: u64,
    /// The size of the files whose size is known.
    bytes: u64,
    unknown_sizes: u64,
    tries: Tries,
    busy: Arc<Busy>,
}

impl Tally {
    /// Of an operation for `request` that lists `source` and has the
    /// unfinished `retries`.
    fn of(request: &Request, source: Source, retries: &[&Retrying], local: &LocalDrives) -> Tally {
        let busy = Busy::of(retries, source.entries());
        let mut causes: Vec<(Cause, u64)> = Vec::new();
        let (mut failed, mut absent) = (0, 0);
        let (mut bytes, mut unknown_sizes) = (0u64, 0);
        let mut tries = Tries::default();
        for (index, entry) in source.entries().enumerate() {
            let hold = match source.runs() {
                true => Hold::Running,
                false => busy.hold(index),
            };
            tries.add(request, entry, hold, local);
            failed += u64::from(has_failed(entry.reason));
            absent += u64::from(matches!(
                entry.reason,
                Reason::LeftOut(_) | Reason::LinkUnsupported
            ));
            match entry.size {
                Some(size) => bytes = bytes.saturating_add(size),
                None => unknown_sizes += 1,
            }
            Cause::of(request, entry.reason).count_in(&mut causes);
        }
        causes.sort_by_key(|(cause, _)| cause.rank());
        Tally {
            source,
            causes,
            failed,
            absent,
            bytes,
            unknown_sizes,
            tries,
            busy: Arc::new(busy),
        }
    }

    fn left_alone(&self) -> u64 {
        self.source.len() as u64 - self.failed
    }

    /// The files that a rule kept because the destination has a newer one.
    fn newer(&self) -> u64 {
        (self.causes.iter())
            .find(|(cause, _)| *cause == Cause::Newer)
            .map_or(0, |(_, count)| *count)
    }
}

/// What the page says of the work on one tab.
#[derive(Clone, Debug, PartialEq)]
struct Said {
    tab: Tab,
    title: String,
    progress: [Option<Line>; 3],
    fast: Fast,
}

/// What the page keeps between two snapshots.
#[derive(Debug, Default)]
pub(crate) struct Page {
    open: bool,
    view: View,
    /// Where Back goes; `None` when it closes the page.
    before: Option<View>,
    tab: Tab,
    /// The operations and retries that were there as the page opened. The page
    /// shows them at once, and others once they last.
    early: HashSet<OperationId>,
    /// What the page last said of the work, which stays while the only work is
    /// too new to show.
    said: Option<Said>,
    selected: HashSet<OperationId>,
    /// The one selected operation, while it had not ended.
    watched: Option<OperationId>,
    /// What the last press on Pause paused on each tab, in the order of
    /// [`Tab::ALL`]. With no row selected the next press resumes that, and not
    /// the copy that started meanwhile.
    held: [Vec<OperationId>; 2],
    /// What each operation had done when it last ran, and its total when that
    /// was known, because an ended one keeps neither.
    reached: HashMap<OperationId, (Total, Option<Total>)>,
    /// The current file, while it is one that takes long.
    long: Option<PathBuf>,
    /// Of every operation that lists files, also while the page is closed,
    /// because the status bar counts them too.
    tallies: HashMap<OperationId, Tally>,
    choice: failed::Choice,
    lists: Option<Arc<failed::Lists>>,
    /// The selected files of `lists`. `Some` without any after the selected
    /// files left the list, so a second press acts on no others.
    marked: Option<Arc<[usize]>>,
    /// The footer for `lists` and `marked`, counted once for each, because a
    /// list can hold 100,000 files.
    footer: Option<Arc<failed::Footer>>,
    /// Of the operations whose cost is known, as it was before they started.
    costs: HashMap<OperationId, Cost>,
    /// What the window read last of a listed file.
    read: Option<(LookAt, Look)>,
    /// A retry is under way.
    retrying: bool,
    /// Since when each operation and each retry in the queue is known.
    since: HashMap<OperationId, Instant>,
    /// Those that are slow by now.
    slow: HashSet<OperationId>,
    /// Those that have run long enough to show in a tab's name.
    busy: HashSet<OperationId>,
    /// What the retries since the last pause between them came to, until the
    /// page opens again.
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

/// Whether the queue still has work with its retries.
fn is_retrying(operation: &Operation) -> bool {
    !operation.retries.is_empty() && is_live(operation)
}

fn has_started(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Running(_))
}

/// The tab that shows first: `asked` when it has a row, else that of the work,
/// else the one that lists something.
fn first_tab(asked: Option<Tab>, listed: &[Operation]) -> Tab {
    let has = |tab: Tab, fits: fn(&Operation) -> bool| {
        listed.iter().any(|one| tab.lists(one) && fits(one))
    };
    (asked.filter(|&tab| has(tab, |_| true)))
        .or_else(|| Tab::ALL.into_iter().find(|&tab| has(tab, is_live)))
        .or_else(|| Tab::ALL.into_iter().find(|&tab| has(tab, |_| true)))
        .unwrap_or_default()
}

fn is_interrupted(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Interrupted)
}

fn is_cancelled(operation: &Operation) -> bool {
    matches!(retries::state(operation), State::Ended(outcome) if outcome.end == End::Cancelled)
}

/// Whether the person paused it.
fn is_paused(operation: &Operation) -> bool {
    match retries::state(operation) {
        State::Running(running) => running.paused,
        State::Waiting { reason, .. } => *reason == Wait::Paused,
        _ => false,
    }
}

/// Whether it waits because its destination has too little room.
fn lacks_room(operation: &Operation) -> bool {
    matches!(
        retries::state(operation),
        State::Waiting { reason, short: Some(_), .. }
            if !matches!(reason, Wait::Paused | Wait::Edit)
    )
}

/// The word for what `operation` does while it runs.
fn doing_key(operation: &Operation, running: &Running) -> &'static str {
    retries::shown(operation).map_or_else(
        || doing(&operation.request, running),
        |retry| retries::doing(retry.how),
    )
}

/// The file, the folder or the number of items that an operation works on.
pub(super) fn subject(words: &Words, request: &Request) -> String {
    let what = |count, one| entries(words.strings, words.numbers, count, one);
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

/// The name of the `one` entry, or how many of them there are.
pub(super) fn entries(
    strings: &Strings,
    numbers: &dyn Numbers,
    count: usize,
    one: Option<&Path>,
) -> String {
    match (count, one) {
        (1, Some(path)) => name_of(&text_of(path)).to_owned(),
        _ => strings.count("file_operations.size_items", count as u64, numbers, &[]),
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

/// What the row of an operation says of how fast it goes, all of it empty
/// unless it runs.
#[derive(Default)]
struct Pace {
    /// "143 MB/s"; empty for work that moves no bytes.
    speed: String,
    iops: String,
    /// "9 min".
    left: String,
}

impl Pace {
    fn of(words: &Words, operation: &Operation, now: &Now) -> Pace {
        let State::Running(running) = retries::state(operation) else {
            return Pace::default();
        };
        let Some(speed) = now.speed(operation) else {
            return Pace::default();
        };
        let left = remaining(running, speed).map(|time| time_text(words, time));
        Pace {
            speed: match running.renames || is_delete(&operation.request) {
                true => String::new(),
                false => bytes_per_second(words.strings, words.numbers, speed.bytes),
            },
            iops: words.numbers.integer(speed.iops.round() as u64),
            left: left.unwrap_or_default(),
        }
    }
}

/// `measure` of work that left files undone, which is never all of it.
fn short_of(measure: Measure) -> Measure {
    if measure.percent() < 100 {
        measure
    } else {
        Measure {
            done: 99,
            total: 100,
        }
    }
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

/// The items that `operation` still has to delete; `None` without a total.
fn items_left(operation: &Operation) -> Option<u64> {
    match retries::state(operation) {
        State::Running(running) => {
            let (done, total) = done_of(running)?;
            Some(total.items - done.items)
        }
        State::Waiting { total, .. } => total.map(|total| total.items),
        State::Prepared(prepared) => prepared.total.map(|total| total.items),
        _ => None,
    }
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

/// Everything that `operation` waits for.
fn waits_for(words: &Words, operation: &Operation, now: &Now) -> Vec<String> {
    let strings = words.strings;
    match retries::state(operation) {
        State::Running(running) if is_blocked(operation) => (running.waiting_for.iter())
            .map(|place| strings.format("operations_page.to_answer", &[drive(&text_of(place))]))
            .collect(),
        State::Waiting {
            short: Some(drive), ..
        } if lacks_room(operation) => {
            vec![strings.format("operations_page.room_on", &[&text_of(drive)])]
        }
        _ => holders(words, operation, now),
    }
}

fn percent(words: &Words, measure: Measure) -> String {
    (words.strings).format("file_operations.percent", &[&measure.percent().to_string()])
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    /// The name of an operation, and what follows it: ", 128,369 items".
    Named([String; 2]),
    /// `brief` stands in for a `text` that has no room.
    Fitted {
        text: String,
        brief: String,
    },
    /// As `Fitted`, and a click shows the files that `operations` left.
    Files {
        text: String,
        brief: String,
        operations: Vec<OperationId>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fact {
    pub(crate) label: String,
    pub(crate) value: Value,
}

/// The place of a fact. It is the same for every operation, so the eye finds
/// it without reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Operation,
    From,
    To,
    /// Waits for, or Not done.
    Last,
    /// The rule for existing files.
    Rule,
    Replaces,
    Uses,
    Done,
}

impl Place {
    pub(crate) const ALL: [Place; 8] = [
        Place::Operation,
        Place::From,
        Place::To,
        Place::Last,
        Place::Rule,
        Place::Replaces,
        Place::Uses,
        Place::Done,
    ];
}

/// The facts in the order of [`Place::ALL`]; one without a value leaves its
/// place empty.
pub(crate) type Facts = [Option<Fact>; Place::ALL.len()];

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
    pub(crate) view: View,
    /// Back goes to the other view instead of closing the page.
    pub(crate) returns: bool,
    /// What the work does, "2 running · 18 waiting", or came to; or what was
    /// not done, "3 failed · 631 not copied".
    pub(crate) title: String,
    /// `None` while there is no file that was not done.
    pub(crate) flip: Option<Flip>,
    /// What the drive cards follow.
    pub(crate) uses: Vec<Use>,
    /// Everything on the open tab, the operation at work and its current file,
    /// each at its own place.
    pub(crate) progress: [Option<Line>; 3],
    pub(crate) fast: Fast,
    pub(crate) tab: Tab,
    /// In the order of [`Tab::ALL`].
    pub(crate) tabs: [TabLabel; 2],
    /// The operations in the list of `tab`, with the texts of its
    /// [`columns`].
    pub(crate) rows: Rows,
    /// The operation that the facts are about while no row is selected.
    pub(crate) about: Option<OperationId>,
    pub(crate) facts: Facts,
    /// What the person does with the files of `lists`.
    pub(crate) advice: Option<failed::Advice>,
    /// Cancel all, which stands at the left, then the others in their order.
    pub(crate) buttons: Vec<Button>,
    /// The two lists of the failures while they are in front.
    pub(crate) lists: Option<Arc<failed::Lists>>,
    /// What stands in place of the rows or the files when none is shown.
    pub(crate) nothing: String,
    /// The files of `lists` that are selected, as [`Change::Files`] gave
    /// them, at their places of now.
    pub(crate) marked: Option<Arc<[usize]>>,
    pub(crate) footer: Option<Arc<failed::Footer>>,
    /// What the files are filtered by.
    pub(crate) find: String,
    operations: Vec<Operation>,
    selected: HashSet<OperationId>,
    /// What Pause, Resume or Continue acts on while no row is selected.
    held: Vec<OperationId>,
    /// The waiting operation whose facts lack its cost.
    unpriced: Option<OperationId>,
    /// The listed file whose facts lack what the window reads of it.
    pub(crate) unread: Option<LookAt>,
    /// What the ended operations left, and what of it their retries have.
    left: HashMap<OperationId, (Tries, Arc<Busy>)>,
}

impl Page {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn change(&mut self, change: Change, listed: &[Operation]) {
        match change {
            Change::Open(tab) => {
                let has_opened = !self.open;
                self.enter(View::Operations, listed);
                if has_opened || tab.is_some() {
                    self.tab = first_tab(tab, listed);
                }
            }
            Change::Failures => {
                if !self.open || self.view != View::Failures {
                    self.enter(View::Failures, listed);
                    self.choice.show(Vec::new());
                }
            }
            Change::Attend(ids) => self.attend(&ids, listed),
            Change::Back => {
                if let Some(view) = self.before.take() {
                    self.view = view;
                    self.mark(None);
                }
            }
            Change::Close => {
                self.open = false;
                self.lists = None;
                self.mark(None);
            }
            Change::Select(ids) => self.select(ids),
            Change::Turn(tab) => self.tab = tab,
            Change::Paused(ids) => {
                for tab in Tab::ALL {
                    let these = (listed.iter())
                        .filter(|one| ids.contains(&one.id) && tab.lists(one))
                        .map(|one| one.id);
                    let these: Vec<OperationId> = these.collect();
                    if !these.is_empty() {
                        self.held[tab as usize] = these;
                    }
                }
            }
            Change::Regroup(grouping) => {
                if self.choice.regroup(grouping) {
                    self.mark(None);
                }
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
                self.mark(rows);
            }
            Change::Groups(keys) => {
                self.mark(None);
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
            Change::Read(file, look) => self.read = Some((file, look)),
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

    /// Opens the page on `view`, or turns the open page to it. Back then
    /// returns to the view that showed before, and closes the page once the
    /// person is back where they came from.
    fn enter(&mut self, view: View, listed: &[Operation]) {
        if !self.open {
            self.start(listed);
            (self.view, self.before) = (view, None);
        } else if self.view != view {
            self.before = (self.before != Some(view)).then_some(self.view);
            self.view = view;
            self.mark(None);
        }
    }

    /// Nothing is selected as the page opens, so that no single press ends
    /// work that the person did not pick.
    fn start(&mut self, listed: &[Operation]) {
        self.open = true;
        self.tab = first_tab(None, listed);
        self.choice = self.choice.anew();
        self.select([]);
        self.said = None;
        self.read = None;
        self.early = (listed.iter())
            .flat_map(|one| std::iter::once(one.id).chain(one.retries.iter().map(|retry| retry.id)))
            .collect();
        // The result of retries that ended would read as that of a later copy.
        // Those of one press count together, so it stays while one still works.
        if !listed.iter().any(is_retrying) {
            self.tried.clear();
            self.footer = None;
        }
    }

    fn attend(&mut self, ids: &[OperationId], listed: &[Operation]) {
        // Of files that a retry has, the queue says more, and an interrupted
        // retry is continued or dismissed there.
        let left: Vec<OperationId> = failed::sources(listed)
            .filter(|(one, source)| {
                let is_free = |tally: &Tally| tally.tries.free() > 0;
                ids.contains(&one.id)
                    && !is_interrupted(one)
                    && (source.runs() || self.tallies.get(&one.id).is_none_or(is_free))
            })
            .map(|(one, _)| one.id)
            .collect();
        if !left.is_empty() {
            let is_all = left.len() == failed::sources(listed).count();
            self.enter(View::Failures, listed);
            self.mark(None);
            self.choice.show(if is_all { Vec::new() } else { left });
            return;
        }
        self.enter(View::Operations, listed);
        // A copy and a delete together show on the queue first.
        let these = || listed.iter().filter(|one| ids.contains(&one.id));
        if let Some(tab) = Tab::ALL
            .into_iter()
            .find(|tab| these().any(|one| tab.lists(one)))
        {
            self.tab = tab;
        }
    }

    /// Whether the work of `operation` is no longer too new to show, because
    /// what shows for a moment flashes. One that a crash cut does not end by
    /// itself.
    fn lasts(&self, operation: &Operation) -> bool {
        let id = retries::id(operation);
        is_interrupted(operation) || self.busy.contains(&id) || self.early.contains(&id)
    }

    /// `listed` as the page shows it.
    fn settle(&self, listed: &mut [Operation]) {
        for one in listed {
            // A short retry shows only in the files that it takes.
            one.retries.retain(|retry| {
                matches!(retry.state, State::Ended(_) | State::Interrupted)
                    || self.slow.contains(&retry.id)
                    || self.early.contains(&retry.id)
            });
        }
    }

    /// Follows the queue and says what the page shows of it.
    pub(crate) fn sheet(&mut self, words: &Words, mut now: Now) -> Sheet {
        self.follow(&now);
        self.settle(&mut now.listed);
        let lists = (self.view == View::Failures).then(|| {
            let busy = failed::sources(&now.listed)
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
            let footer = lists.footer(words, self.marked.as_deref(), &self.local, self.all_tried());
            self.footer = Some(Arc::new(footer));
        }
        let in_turn = in_turn(&now.listed).len();
        let rows: Vec<Row> = (now.listed.iter().enumerate())
            .filter(|(_, one)| self.tab.lists(one))
            .map(|(at, operation)| self.row(words, operation, &now, at < in_turn))
            .collect();
        let nothing = match (lists.as_deref(), self.tab) {
            (Some(lists), _) => nothing(words, lists, self.all_tried()),
            (None, _) if !rows.is_empty() => String::new(),
            (None, Tab::Deletes) => words.text("operations_page.no_deletes"),
            (None, Tab::Queue) => words.text("file_operations.queue_empty"),
        };
        let live = || now.listed.iter().filter(|one| is_live(one));
        let is_new = live().next().is_some() && !live().any(|one| self.lasts(one));
        let said = match self.said.take() {
            Some(said) if is_new && said.tab == self.tab => said,
            _ => Said {
                tab: self.tab,
                title: self.title(words, &now.listed),
                progress: self.progress(words, &now),
                fast: self.fast(words, &now),
            },
        };
        self.said = Some(said.clone());
        let not_done = self.not_done(words, &now.listed);
        let picked: HashSet<OperationId> = (now.listed.iter())
            .filter(|one| self.is_picked(one))
            .map(|one| one.id)
            .collect();
        let uses = (now.listed.iter()).filter(|one| is_live(one) && self.lasts(one));
        let one = self.footer.as_ref().and_then(|footer| footer.one.clone());
        let mut sheet = Sheet {
            view: self.view,
            returns: self.before.is_some(),
            title: match self.view {
                View::Operations => said.title,
                View::Failures if not_done.is_empty() => words.text("operations_page.failures"),
                View::Failures => words.strings.join_parts(not_done.iter().cloned()),
            },
            flip: self.flip(words, not_done),
            uses: devices::uses(words, uses, now.meters),
            progress: said.progress,
            fast: said.fast,
            tab: self.tab,
            tabs: Tab::ALL.map(|tab| self.label(words, tab, &now)),
            rows: rows.into(),
            about: self.shown(&now.listed).map(|one| one.id),
            facts: self.facts(words, &now),
            advice: self.advice(words, &now),
            buttons: Vec::new(),
            nothing,
            lists,
            marked: self.marked.clone(),
            footer: self.footer.clone(),
            find: self.choice.text().to_owned(),
            selected: self.selected.clone(),
            held: self.held(&now.listed),
            unpriced: (self.shown(&now.listed))
                .filter(|one| {
                    matches!(one.state, State::Waiting { .. })
                        && matches!(*one.request, Request::Copy { .. } | Request::Move { .. })
                        && !self.costs.contains_key(&one.id)
                })
                .map(|one| one.id),
            unread: one.filter(|file| self.look(file).is_none()),
            left: (now.listed.iter())
                .filter_map(|one| {
                    let tally = self.tallies.get(&one.id)?;
                    Some((one.id, (tally.tries, Arc::clone(&tally.busy))))
                })
                .collect(),
            operations: now.listed,
        };
        sheet.buttons = sheet.buttons(words, &picked);
        sheet
    }

    /// "3 failed", "631 not copied": the files that are not done yet, so the
    /// first number falls while a retry runs.
    fn not_done(&self, words: &Words, listed: &[Operation]) -> Vec<String> {
        let all = || {
            listed
                .iter()
                .filter_map(|one| Some((one, self.tallies.get(&one.id)?)))
        };
        let failed: u64 = all()
            .map(|(one, tally)| tally.failed.saturating_sub(retries::recovered(one)))
            .sum();
        let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
        failed.into_iter().chain(undone(words, all())).collect()
    }

    fn flip(&self, words: &Words, not_done: Vec<String>) -> Option<Flip> {
        if self.view == View::Failures {
            return Some(Flip {
                text: words.text("operations_page.title"),
                glyph: Glyph::CopyTo,
                tip: words.text("operations_page.title_tip"),
            });
        }
        if self.tallies.is_empty() {
            return None;
        }
        let has_failed = self.tallies.values().any(|tally| tally.failed > 0);
        Some(Flip {
            text: match not_done.is_empty() {
                true => words.text("operations_page.failures"),
                // Only what failed needs the person.
                false if has_failed => not_done.into_iter().take(1).collect(),
                false => words.strings.join_parts(not_done),
            },
            glyph: match has_failed {
                true => Glyph::Warning,
                false => Glyph::Info,
            },
            tip: words.text("operations_page.failures_tip"),
        })
    }

    /// The name of `tab` with how far its work is: the percent of its whole,
    /// or how many of its operations are not finished while no percent is
    /// known. Once all of them ended it says how many it lists.
    fn label(&self, words: &Words, tab: Tab, now: &Now) -> TabLabel {
        let name = words.text(tab.name());
        // A short operation shows no number, as it shows no entry in the
        // status bar.
        let these = (now.listed.iter())
            .filter(|one| tab.lists(one) && (!is_live(one) || self.has_run(one)));
        let (ended, unfinished): (Vec<_>, Vec<_>) =
            these.partition(|one| matches!(retries::state(one), State::Ended(_)));
        let [share_tip, count_tip, ended_tip] = match tab {
            Tab::Queue => [
                "operations_page.queue_share_tip",
                "operations_page.queue_unfinished",
                "operations_page.queue_ended",
            ],
            Tab::Deletes => [
                "operations_page.deletes_share_tip",
                "operations_page.deletes_unfinished",
                "operations_page.deletes_ended",
            ],
        };
        let share = now.counts(tab).share();
        if let Some(measure) = share.filter(|_| unfinished.iter().any(|one| is_live(one))) {
            let share = percent(words, measure);
            return TabLabel {
                caption: (words.strings).format("operations_page.tab_share", &[&name, &share]),
                tip: words.strings.format(share_tip, &[&share]),
            };
        }
        let (count, tip) = match (unfinished.len(), ended.len()) {
            (0, 0) => {
                return TabLabel {
                    caption: name,
                    tip: String::new(),
                };
            }
            (0, ended) => (ended as u64, ended_tip),
            (unfinished, _) => (unfinished as u64, count_tip),
        };
        let number = words.numbers.integer(count);
        TabLabel {
            caption: (words.strings).format("operations_page.tab_count", &[&name, &number]),
            tip: words.count(tip, count, &[]),
        }
    }

    /// The operation on the open tab that works now: the selected one when it
    /// runs, else the first that does, else the first that something holds up.
    fn at_work<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        (self.only(operations).filter(|one| runs(one))).or_else(|| self.working(operations))
    }

    /// [`Self::at_work`], whatever is selected.
    fn working<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let first = |fits: fn(&Operation) -> bool| {
            (operations.iter()).find(|one| self.tab.lists(one) && self.lasts(one) && fits(one))
        };
        first(runs)
            .or_else(|| first(is_blocked))
            .or_else(|| first(has_started))
            .or_else(|| {
                first(|one| matches!(retries::state(one), State::Preparing | State::Prepared(_)))
            })
    }

    /// The operation whose facts show; `None` also for several. With none
    /// selected it is the one that matters most.
    fn shown<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        if operations.iter().any(|one| self.is_picked(one)) {
            return self.only(operations);
        }
        self.foremost(operations)
    }

    /// The operation on the open tab that matters most: that the last press
    /// paused, else that works, else that waits, else that was interrupted,
    /// else the first.
    fn foremost<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let mine = || operations.iter().filter(|one| self.tab.lists(one));
        let paused = self.paused(operations).pop();
        mine()
            .find(|one| Some(one.id) == paused)
            .or_else(|| self.working(operations))
            .or_else(|| mine().find(|one| is_live(one)))
            .or_else(|| mine().find(|one| is_interrupted(one)))
            .or_else(|| mine().next())
    }

    /// What the last press on Pause paused on the open tab and is still paused.
    fn paused(&self, operations: &[Operation]) -> Vec<OperationId> {
        (self.held[self.tab as usize].iter().copied())
            .filter(|id| operations.iter().any(|one| one.id == *id && is_paused(one)))
            .collect()
    }

    /// What Pause, Resume or Continue acts on while no row is selected: what
    /// the last press paused, else the operation whose facts then show.
    fn held(&self, operations: &[Operation]) -> Vec<OperationId> {
        let paused = self.paused(operations);
        if !paused.is_empty() {
            return paused;
        }
        (self.foremost(operations).into_iter())
            .filter(|one| has_started(one) || is_paused(one) || is_interrupted(one))
            .map(|one| one.id)
            .collect()
    }

    /// The one operation that is selected in the list of the open tab.
    fn only<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let mut picked = operations.iter().filter(|one| self.is_picked(one));
        picked.next().filter(|_| picked.next().is_none())
    }

    /// Whether `operation` is selected in the list of the open tab, where the
    /// buttons act on it. The selection can also hold rows of the other list.
    fn is_picked(&self, operation: &Operation) -> bool {
        self.selected.contains(&operation.id) && self.tab.lists(operation)
    }

    /// What the retries since the last pause between them came to together.
    fn all_tried(&self) -> Option<Tried> {
        self.tried.values().copied().reduce(Tried::plus)
    }

    /// What the window read of `file`.
    fn look(&self, file: &LookAt) -> Option<&Look> {
        let (known, look) = self.read.as_ref()?;
        (known == file).then_some(look)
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
        let known_for = |least: Duration| -> HashSet<OperationId> {
            (self.since.iter())
                .filter(|(_, since)| now.saturating_duration_since(**since) >= least)
                .map(|(id, _)| *id)
                .collect()
        };
        (self.slow, self.busy) = (known_for(SLOW), known_for(BUSY));
    }

    /// Whether one of `work` is still too new to show in full, so the page
    /// needs the time again. One that prepares on a drive that does not answer
    /// brings no snapshot of its own.
    pub(crate) fn has_new(&self, work: &[Operation]) -> bool {
        (work.iter()).any(|one| {
            !matches!(one.state, State::Ended(_) | State::Interrupted)
                && !self.slow.contains(&one.id)
        })
    }

    /// Counts what the operations of `listed` left. A list that did not
    /// change, with the same unfinished retries, is not counted again.
    pub(crate) fn count(&mut self, listed: &[Operation]) {
        let mut tallies = std::mem::take(&mut self.tallies);
        let (slow, local) = (&self.slow, &self.local);
        self.tallies = failed::sources(listed)
            .map(|(operation, source)| {
                // One that ends at once changes only the list, so no button
                // turns off for a moment. The queue leaves its files out of a
                // press meanwhile.
                let retries: Vec<&Retrying> = retries::unfinished(operation)
                    .filter(|retry| {
                        slow.contains(&retry.id) || matches!(retry.state, State::Interrupted)
                    })
                    .collect();
                let known = (tallies.remove(&operation.id))
                    .filter(|tally| tally.source.is(&source) && tally.busy.is_of(&retries))
                    .unwrap_or_else(|| Tally::of(&operation.request, source, &retries, local));
                (operation.id, known)
            })
            .collect();
    }

    /// The status bar's warnings: the files that failed, also so far, and the
    /// operations that were interrupted, until the person did or cleared them.
    /// Follows [`Self::count`] of `listed`.
    pub(crate) fn warnings(&self, words: &Words, listed: &[Operation]) -> Vec<Warning> {
        let these = |fits: &dyn Fn(&Operation) -> bool| -> Vec<OperationId> {
            (listed.iter())
                .filter(|one| fits(one))
                .map(|one| one.id)
                .collect()
        };
        let sum = |runs: bool| -> u64 {
            (self.tallies.values())
                .filter(|tally| tally.source.runs() == runs)
                .map(|tally| tally.failed)
                .sum()
        };
        let (failed, more) = (sum(false), sum(true));
        let mut warnings = Vec::new();
        if failed + more > 0 {
            let files = words.count("operations_page.warning_failed", failed, &[]);
            // What the queue's Clear takes of the ended ones: all that they
            // list, except what an unfinished retry has.
            let ended = |one: &Operation| {
                (self.tallies.get(&one.id))
                    .filter(|tally| tally.failed > 0 && !tally.source.runs())
                    .map(|tally| (tally.source.len() as u64).saturating_sub(tally.tries.busy()))
            };
            let items: u64 = listed.iter().filter_map(ended).sum();
            let tip = match items {
                0 => "operations_page.clear_off",
                _ => "operations_page.warning_clear_tip",
            };
            warnings.push(Warning {
                clear: Some(status_transfer::Clear {
                    operations: these(&|one| ended(one).is_some()),
                    items,
                    name: words.text("button.clear"),
                    tip: words.text(tip),
                }),
                text: match (failed, more) {
                    (_, 0) => files,
                    (0, _) => words.count("operations_page.warning_so_far", more, &[]),
                    _ => words.count("operations_page.warning_more", more, &[&files]),
                },
                brief: words.count("operations_page.failed", failed + more, &[]),
                tip: words.text("operations_page.failures_tip"),
                operations: these(&|one| {
                    (self.tallies.get(&one.id)).is_some_and(|tally| tally.failed > 0)
                }),
            });
        }
        let interrupted = these(&|one| matches!(retries::state(one), State::Interrupted));
        if !interrupted.is_empty() {
            let count = interrupted.len() as u64;
            warnings.push(Warning {
                text: words.count("operations_page.warning_interrupted", count, &[]),
                brief: words.count("operations_page.interrupted", count, &[]),
                tip: words.text("operations_page.warning_interrupted_tip"),
                operations: interrupted,
                clear: None,
            });
        }
        warnings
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
        Some((newest, words.strings.join_parts(left_alone(words, all))))
    }

    fn follow(&mut self, now: &Now) {
        self.count(&now.listed);
        self.follow_retries(now);
        self.follow_file(now);
        let present: HashSet<OperationId> = now.listed.iter().map(|one| one.id).collect();
        self.selected.retain(|id| present.contains(id));
        self.reached.retain(|id, _| present.contains(id));
        for one in &now.listed {
            if let State::Running(running) = &one.state {
                self.reached.insert(one.id, reached(running));
            }
        }
        self.release(now);
    }

    /// Keeps what the retries come to. Those of one press on several
    /// operations count together, and the next press starts anew.
    fn follow_retries(&mut self, now: &Now) {
        let retrying = now.listed.iter().any(is_retrying);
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
    /// selected any more, so Pause acts on what runs. The selection never
    /// moves to another operation by itself, because Cancel would then stop
    /// one that the person did not pick. A row picked after it ended stays
    /// selected, also while its files are tried again, and so does one that
    /// Continue can go on with.
    fn release(&mut self, now: &Now) {
        let Some(only) = self.only(&now.listed) else {
            self.watched = None;
            return;
        };
        if !only.retries.is_empty() || only.can_continue {
            self.watched = None;
        } else if is_live(only) {
            self.watched = Some(only.id);
        } else if self.watched == Some(only.id) && now.listed.iter().any(runs) {
            self.select([]);
        }
    }

    /// How much of each state the work is in, or what it came to once nothing
    /// goes on.
    fn title(&self, words: &Words, listed: &[Operation]) -> String {
        let count = |key, fits: &dyn Fn(&Operation) -> bool| {
            let count = listed.iter().filter(|one| fits(one)).count() as u64;
            (count > 0).then(|| words.count(key, count, &[]))
        };
        let waits = |one: &Operation| {
            is_live(one) && !runs(one) && !is_blocked(one) && !is_paused(one) && !lacks_room(one)
        };
        let does: Vec<String> = [
            count("operations_page.running", &|one| {
                runs(one) && !is_retrying(one)
            }),
            count("operations_page.retrying_count", &|one| {
                runs(one) && is_retrying(one)
            }),
            count("operations_page.blocked", &is_blocked),
            count("operations_page.interrupted", &is_interrupted),
            count("operations_page.lacks_room", &lacks_room),
            count("operations_page.waiting", &waits),
            count("operations_page.paused", &is_paused),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !does.is_empty() {
            return words.strings.join_parts(does);
        }
        let cancelled = listed.iter().filter(|one| is_cancelled(one)).count();
        if listed.is_empty() {
            words.text("operations_page.title")
        } else if cancelled == listed.len() {
            words.text("file_operations.cancelled")
        } else {
            let has_failed = self.tallies.values().any(|tally| tally.failed > 0);
            let finished = words.text(match has_failed {
                true => "operations_page.finished_failed",
                false => "operations_page.finished",
            });
            commas(
                words,
                [finished]
                    .into_iter()
                    .chain(count("operations_page.cancelled", &is_cancelled)),
            )
        }
    }

    /// The files that `operation` could not do so far.
    fn failed(&self, operation: &Operation) -> u64 {
        let source = match retries::state(operation) {
            // While a retry runs, these are its own files.
            State::Running(running) => Some(Source::Running(Arc::clone(&running.failures))),
            State::Ended(_) | State::Interrupted => Source::of(operation),
            _ => None,
        };
        let Some(source) = source else {
            return 0;
        };
        match self.tallies.get(&operation.id) {
            Some(tally) if tally.source.is(&source) => tally.failed,
            _ => (source.entries().filter(|entry| has_failed(entry.reason))).count() as u64,
        }
    }

    /// Whether the work of `operation` has run long enough to say what is not
    /// known of it, which a copy that has just started finds out in a moment.
    fn has_run(&self, operation: &Operation) -> bool {
        self.busy.contains(&retries::id(operation))
    }

    /// The row of `operation`, which is one of [`in_turn`] or not.
    fn row(&self, words: &Words, operation: &Operation, now: &Now, in_turn: bool) -> Row {
        let (strings, numbers) = (words.strings, words.numbers);
        let is_delete = is_delete(&operation.request);
        let pace = Pace::of(words, operation, now);
        let mut cells = vec![name(words, &operation.request)];
        if is_delete {
            cells.push(card_ends(strings, numbers, operation).from);
        } else {
            cells.push(source_drive(words, operation));
            cells.push(target_of(&operation.request).unwrap_or_default());
        }
        cells.push(self.status(words, operation, now));
        cells.push(self.left(words, operation));
        if !is_delete {
            cells.push(pace.speed);
        }
        cells.extend([pace.iops, pace.left]);
        Row {
            id: operation.id,
            glyph: self.glyph(operation),
            // Its own state: a retry goes first by itself.
            movable: is_transfer(&operation.request)
                && match operation.state {
                    State::Waiting { .. } => true,
                    State::Running(_) => in_turn,
                    _ => false,
                },
            waits: matches!(operation.state, State::Waiting { .. }),
            stuck: match retries::state(operation) {
                State::Running(running) => stuck(strings, &operation.request, running),
                _ => None,
            },
            cells,
        }
    }

    /// What `operation` still has to do; empty once nothing of it goes on.
    fn left(&self, words: &Words, operation: &Operation) -> String {
        if !is_live(operation) {
            return String::new();
        }
        let (left, is_unknown) = if is_delete(&operation.request) {
            let left = items_left(operation);
            let text = left.map(|left| words.count("file_operations.size_items", left, &[]));
            (text, left.is_none())
        } else {
            let left = bytes_left(operation);
            let text = left.map(|left| bytes(words.strings, words.numbers, left));
            (text, has_unknown_size(operation))
        };
        match left {
            Some(left) => left,
            None if is_unknown && self.has_run(operation) => words.text("operations_page.unknown"),
            None => String::new(),
        }
    }

    /// What `operation` does while it runs, else its state: it waits, it needs
    /// the person, or how it ended.
    fn glyph(&self, operation: &Operation) -> Glyph {
        match retries::state(operation) {
            _ if is_paused(operation) => Glyph::Pause,
            _ if is_blocked(operation) || lacks_room(operation) => Glyph::Warning,
            _ if is_cancelled(operation) => Glyph::Cancel,
            State::Interrupted => Glyph::Warning,
            State::Running(running) if running.yielded => Glyph::Recent,
            State::Waiting { .. } | State::Preparing | State::Prepared(_) => Glyph::Recent,
            State::Ended(_) if self.failed(operation) > 0 => Glyph::Warning,
            State::Ended(_) => Glyph::Completed,
            State::Running(_) | State::Compared(_) => glyph_of(&operation.request),
        }
    }

    /// The few words of the Status column.
    fn status(&self, words: &Words, operation: &Operation, now: &Now) -> String {
        let strings = words.strings;
        let failed = self.failed(operation);
        let state = match retries::state(operation) {
            State::Running(running) => {
                let share = measure_of(running).map(|measure| percent(words, measure));
                let with_share = |state: &str| match &share {
                    Some(share) => strings.format("operations_page.comma", &[state, share]),
                    None => state.to_owned(),
                };
                match (held(running), &share) {
                    (Some(_), Some(share)) if running.paused => {
                        strings.format("operations_page.paused_at", &[share])
                    }
                    (Some(key), _) => with_share(strings.text(key)),
                    (None, _) if running.waiting_for.is_some() => {
                        with_share(strings.text("operations_page.is_blocked"))
                    }
                    (None, share) => {
                        let doing = strings.text(retries::shown(operation).map_or_else(
                            || doing(&operation.request, running),
                            |retry| retries::busy_text(retry.how),
                        ));
                        match share {
                            Some(share) => {
                                strings.format("file_operations.running_label", &[doing, share])
                            }
                            None => strings.join_parts([
                                doing.to_owned(),
                                items_done(
                                    strings,
                                    words.numbers,
                                    &operation.request,
                                    running.items,
                                ),
                            ]),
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
            State::Ended(outcome) => {
                let known = (self.tallies.get(&operation.id)).map(|known| (operation, known));
                let (state, failed) = match (self.tried.get(&operation.id), &outcome.end) {
                    // Files that this retry did not have can have failed too.
                    (Some(tried), _) => {
                        let has_more = failed > tried.failed;
                        (Some(tried.text(words)), if has_more { failed } else { 0 })
                    }
                    (None, End::Cancelled) => (Some(self.cancelled(words, operation)), failed),
                    (None, _) if failed > 0 => (None, failed),
                    (None, End::DiskFull(_) | End::Refused(_)) => {
                        (Some(words.text("operations_page.unfinished")), 0)
                    }
                    (None, End::Complete) => (Some(words.text("operations_page.finished")), 0),
                };
                let failed =
                    (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
                let says = state.into_iter().chain(failed);
                return strings.join_parts(says.chain(left_alone(words, known)));
            }
        };
        let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
        strings.join_parts([state].into_iter().chain(failed))
    }

    /// "Cancelled 17%".
    fn cancelled(&self, words: &Words, operation: &Operation) -> String {
        let cancelled = words.text("file_operations.cancelled");
        let measure = self.came_to(operation).and_then(|(done, total)| {
            let total = total?;
            Some(match is_transfer(&operation.request) && total.bytes > 0 {
                true => Measure {
                    done: done.bytes,
                    total: total.bytes,
                },
                false => Measure {
                    done: done.items,
                    total: total.items,
                },
            })
        });
        match measure.filter(|measure| measure.total > measure.done) {
            Some(measure) => (words.strings).format(
                "file_operations.running_label",
                &[&cancelled, &percent(words, measure)],
            ),
            None => cancelled,
        }
    }

    fn facts(&self, words: &Words, now: &Now) -> Facts {
        if self.view == View::Failures {
            return self.file_facts(words, now);
        }
        let picked: Vec<&Operation> = (now.listed.iter())
            .filter(|one| self.is_picked(one))
            .collect();
        if picked.len() > 1 {
            return self.together(words, &picked);
        }
        let Some(operation) = self.shown(&now.listed) else {
            return Default::default();
        };
        let operation = &*retries::work(operation);
        let ends = card_ends(words.strings, words.numbers, operation);
        let last = match self.tallies.get(&operation.id) {
            Some(tally) => Some(Fact {
                label: words.text("operations_page.not_done"),
                value: Value::Files {
                    text: failed::causes_text(words, &tally.causes),
                    brief: commas(words, self.not_done(words, std::slice::from_ref(operation))),
                    operations: vec![operation.id],
                },
            }),
            None => fact(
                words,
                "operations_page.waits",
                Some(list(words, &waits_for(words, operation, now))),
            ),
        };
        let cost = self.costs.get(&operation.id);
        let moves = matches!(*operation.request, Request::Move { .. });
        Place::ALL.map(|place| match place {
            Place::Operation => Some(self.named(words, operation)),
            Place::From => fact(words, "file_operations.from", Some(ends.from.clone())),
            Place::To => fact(words, "file_operations.to", ends.to.clone()),
            Place::Last => last.clone(),
            Place::Rule => fact(words, "operations_page.existing", rule(words, operation)),
            Place::Replaces => cost.and_then(|cost| {
                let replaces = cost.replaces(words, moves).text;
                fact(words, "operations_page.replaces", Some(replaces))
            }),
            Place::Uses => cost
                .and_then(|cost| fact(words, "operations_page.uses", Some(cost.uses(words).text))),
            Place::Done => fact(words, "operations_page.done", self.done(words, operation)),
        })
    }

    /// "Copy Music" and ", 128,369 items".
    fn named(&self, words: &Words, operation: &Operation) -> Fact {
        let items = match retries::state(operation) {
            State::Running(running) => running.total.map(|total| total.items),
            State::Waiting { total, .. } => total.map(|total| total.items),
            State::Prepared(prepared) => prepared.total.map(|total| total.items),
            State::Ended(_) => (self.came_to(operation))
                .and_then(|(_, total)| total)
                .map(|total| total.items),
            _ => None,
        };
        let counted = items.map_or_else(String::new, |items| {
            let items = words.count("file_operations.size_items", items, &[]);
            words.strings.format("operations_page.comma", &["", &items])
        });
        Fact {
            label: words.text("operations_page.operation"),
            value: Value::Named([name(words, &operation.request), counted]),
        }
    }

    /// "18.8 GB, 21% of 88.3 GB", or the items where no bytes move.
    fn done(&self, words: &Words, operation: &Operation) -> Option<String> {
        let (done, total) = match retries::state(operation) {
            State::Running(running) => reached(running),
            State::Ended(_) => self.came_to(operation)?,
            State::Preparing | State::Prepared(_) | State::Waiting { .. } => {
                return Some(words.text("operations_page.nothing_yet"));
            }
            State::Interrupted | State::Compared(_) => return None,
        };
        let by_bytes =
            is_transfer(&operation.request) && total.map_or(done.bytes, |total| total.bytes) > 0;
        let write = |amount: Total| match by_bytes {
            true => bytes(words.strings, words.numbers, amount.bytes),
            false => words.count("file_operations.size_items", amount.items, &[]),
        };
        let Some(total) = total else {
            return Some(write(done));
        };
        let measure = match by_bytes {
            true => Measure {
                done: done.bytes,
                total: total.bytes,
            },
            false => Measure {
                done: done.items,
                total: total.items,
            },
        };
        let measure = match done.items < total.items {
            true => short_of(measure),
            false => measure,
        };
        let share = (words.strings).format(
            "operations_page.done_share",
            &[&write(done), &percent(words, measure), &write(total)],
        );
        let unknown = (self.tallies.get(&operation.id))
            .map(|left| left.unknown_sizes)
            .filter(|&count| count > 0 && by_bytes)
            .map(|count| words.count("operations_page.sizes_unknown", count, &[]));
        Some(commas(words, [share].into_iter().chain(unknown)))
    }

    /// Of the files that are selected, or of all that show: the operations
    /// that left them.
    fn file_facts(&self, words: &Words, now: &Now) -> Facts {
        let Some(footer) = self.footer.as_deref() else {
            return Default::default();
        };
        let these: Vec<&Operation> = (now.listed.iter())
            .filter(|one| footer.owners.contains(&one.id))
            .collect();
        let mut facts = Facts::default();
        let mut put = |place: Place, fact: Option<Fact>| facts[place as usize] = fact;
        let only = match these[..] {
            [] => return facts,
            [one] => one,
            _ => {
                let names: Vec<String> =
                    these.iter().map(|one| name(words, &one.request)).collect();
                let size = bytes(words.strings, words.numbers, footer.size);
                put(
                    Place::Operation,
                    Some(Fact {
                        label: words.text("operations_page.operations"),
                        value: Value::Fitted {
                            text: commas(words, names),
                            brief: words.count("file_operations.jobs", these.len() as u64, &[]),
                        },
                    }),
                );
                put(Place::Rule, fact(words, "operations_page.size", Some(size)));
                return facts;
            }
        };
        let ends = card_ends(words.strings, words.numbers, only);
        put(Place::Operation, Some(self.named(words, only)));
        let from = match is_delete(&only.request) {
            true => "operations_page.folder",
            false => "file_operations.from",
        };
        put(Place::From, fact(words, from, Some(ends.from)));
        put(Place::To, fact(words, "file_operations.to", ends.to));
        // The two files to choose from, whose values are empty until the
        // window read them.
        if let Some(file) = footer.one.as_ref().filter(|file| file.other.is_some()) {
            let both = match self.look(file) {
                Some(Look::Files(both)) => *both,
                _ => [None; 2],
            };
            let [this, other] = both.map(|one| one.map(|version| version.text(words)));
            let shown = |label: &str, value: Option<String>| {
                Some(Fact {
                    label: words.text(label),
                    value: Value::Text(value.unwrap_or_default()),
                })
            };
            put(Place::Rule, shown("operations_page.this_file", this));
            put(
                Place::Replaces,
                shown("operations_page.at_destination", other),
            );
        } else {
            put(
                Place::Rule,
                fact(words, "operations_page.existing", rule(words, only)),
            );
            let state = words.text(state_key(only));
            put(
                Place::Replaces,
                fact(words, "operations_page.status", Some(state)),
            );
        }
        facts
    }

    /// What helps with the files that are selected, or with all that show.
    fn advice(&self, words: &Words, now: &Now) -> Option<failed::Advice> {
        self.lists.as_ref()?;
        let footer = self.footer.as_deref()?;
        let mut these = (now.listed.iter()).filter(|one| footer.owners.contains(&one.id));
        let only = these.next().filter(|_| these.next().is_none());
        let to = only.and_then(|one| card_ends(words.strings, words.numbers, one).to);
        let link = match (footer.one.as_ref()).and_then(|file| self.look(file)) {
            Some(Look::Link(target)) => target.as_deref(),
            _ => None,
        };
        let help = failed::Help {
            drive: to.as_deref().map(drive),
            link,
            failed_again: self.all_tried().is_some_and(|tried| tried.failed > 0),
        };
        help.advice(words, footer)
    }

    /// Of several operations, what they have in common to decide on.
    fn together(&self, words: &Words, these: &[&Operation]) -> Facts {
        let jobs = words.count("file_operations.jobs", these.len() as u64, &[]);
        let listed: u64 = (these.iter())
            .filter_map(|one| self.tallies.get(&one.id))
            .map(|tally| tally.source.len() as u64)
            .sum();
        let mut rules: Vec<String> = these.iter().filter_map(|one| rule(words, one)).collect();
        rules.sort_unstable();
        rules.dedup();
        let rule = match rules.len() {
            0 | 1 => rules.pop(),
            _ => Some(words.text("operations_page.different")),
        };
        let left = left_text(words, these, |known| known).or_else(|| sizes_unknown(words, these));
        let files = words.count("operations_page.files", listed, &[]);
        Place::ALL.map(|place| match place {
            Place::Operation => Some(Fact {
                label: words.text("operations_page.operations"),
                value: Value::Text(jobs.clone()),
            }),
            Place::Last => (listed > 0).then(|| Fact {
                label: words.text("operations_page.not_done"),
                value: Value::Files {
                    text: files.clone(),
                    brief: files.clone(),
                    operations: these.iter().map(|one| one.id).collect(),
                },
            }),
            Place::Rule => fact(words, "operations_page.existing", rule.clone()),
            Place::Done => fact(words, "operations_page.left", left.clone()),
            _ => None,
        })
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

/// `parts` as "3 copies, 17.7 GB".
pub(super) fn commas(words: &Words, parts: impl IntoIterator<Item = String>) -> String {
    let add =
        |all: String, part: String| (words.strings).format("operations_page.comma", &[&all, &part]);
    parts.into_iter().reduce(add).unwrap_or_default()
}

/// Every word that [`state_key`] returns, which the page measures.
pub(crate) const STATES: [&str; 8] = [
    "operations_page.is_blocked",
    "file_operations.paused",
    "file_operations.waiting",
    "operations_page.is_running",
    "file_operations.interrupted",
    "file_operations.cancelled",
    "operations_page.finished",
    "file_operations.preparing",
];

/// The word for the state of `operation`, one of [`STATES`].
fn state_key(operation: &Operation) -> &'static str {
    match retries::state(operation) {
        _ if is_blocked(operation) => "operations_page.is_blocked",
        State::Running(running) => held(running).unwrap_or("operations_page.is_running"),
        State::Waiting { .. } => "file_operations.waiting",
        State::Interrupted => "file_operations.interrupted",
        State::Ended(outcome) if outcome.end == End::Cancelled => "file_operations.cancelled",
        State::Ended(_) => "operations_page.finished",
        _ => "file_operations.preparing",
    }
}

/// Whether `operation` runs and nobody knows how much it has to do.
fn lacks_total(operation: &Operation) -> bool {
    let State::Running(running) = &operation.state else {
        return false;
    };
    let is_step = matches!(
        *operation.request,
        Request::Rename { .. } | Request::NewFolder { .. }
    );
    running.is_active() && running.total.is_none() && !is_step
}

/// The rule for existing files, which a rename in place does not use.
fn rule(words: &Words, operation: &Operation) -> Option<String> {
    if renamed(&operation.request).is_some() {
        return None;
    }
    let policy = operation.request.policy()?;
    Some(without_access_key(policy_name(words.strings, policy)))
}

/// "156 not copied, 12 not moved", of the files that did not fail.
fn undone<'a>(
    words: &Words,
    these: impl IntoIterator<Item = (&'a Operation, &'a Tally)>,
) -> Vec<String> {
    let (mut uncopied, mut unmoved, mut kept) = (0, 0, 0);
    for (operation, tally) in these {
        match &*operation.request {
            Request::Move { .. } => unmoved += tally.left_alone(),
            Request::Delete { .. } => kept += tally.left_alone(),
            _ => uncopied += tally.left_alone(),
        }
    }
    [
        ("operations_page.uncopied", uncopied),
        ("operations_page.unmoved", unmoved),
        ("operations_page.kept", kept),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| words.count(key, count, &[]))
    .collect()
}

/// The counts of the files that did not fail. "Newer at destination" and
/// "Kept" say that the destination has the file, which is not so for an item
/// that it lacks ([`Tally::absent`]).
fn left_alone<'a>(
    words: &Words,
    these: impl IntoIterator<Item = (&'a Operation, &'a Tally)>,
) -> Vec<String> {
    let (mut newer, mut kept, mut uncopied, mut unmoved) = (0, 0, 0, 0);
    for (operation, tally) in these {
        if matches!(*operation.request, Request::Move { .. }) {
            unmoved += tally.left_alone();
        } else {
            newer += tally.newer();
            kept += tally.left_alone() - tally.absent - tally.newer();
            uncopied += tally.absent;
        }
    }
    [
        ("operations_page.newer_there", newer),
        ("operations_page.kept", kept),
        ("operations_page.uncopied", uncopied),
        ("operations_page.unmoved", unmoved),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| words.count(key, count, &[]))
    .collect()
}

/// The drives that `blocked` operations wait for, each once.
fn silent_drives<'a>(blocked: impl IntoIterator<Item = &'a Operation>) -> Vec<String> {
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
    drives
}

/// Why no file is shown. `tried` is what the last retries came to.
fn nothing(words: &Words, lists: &failed::Lists, tried: Option<Tried>) -> String {
    if lists.count() > 0 {
        String::new()
    } else if lists.has_groups() {
        words.text("operations_page.choose")
    } else if lists.is_filtered() {
        words.text("operations_page.no_matches")
    } else if let Some(tried) = tried {
        (words.strings).format("operations_page.none_left", &[&tried.text(words)])
    } else {
        words.text("operations_page.nothing_failed")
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
        let is_delete = is_delete(&operation.request);
        match command {
            Command::CancelAll => is_live(operation),
            Command::End => !matches!(state, State::Ended(_)),
            Command::Hold => {
                // Pause does not stop one that waits, but Resume goes on
                // with one that was paused before it started.
                is_on_hold(operation)
                    || (is_transfer || is_delete) && matches!(state, State::Running(_))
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
    /// nothing selected only Cancel all and Pause act, because a wrong Pause
    /// loses nothing.
    pub(crate) fn targets(
        &self,
        command: Command,
        selected: &HashSet<OperationId>,
    ) -> Vec<OperationId> {
        let acts = |one: &&Operation| match command {
            Command::CancelAll => true,
            // Its dialog changes one operation.
            Command::Edit if selected.len() > 1 => false,
            Command::Hold if selected.is_empty() => self.held.contains(&one.id),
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

    /// The drives that the operation `id` still uses, as the queue names them.
    pub(crate) fn drives(&self, id: OperationId) -> Vec<Disk> {
        let of = self.operations.iter().find(|one| one.id == id);
        let mut drives = Vec::new();
        for used in (of.filter(|one| is_live(one)).into_iter()).flat_map(|one| &one.devices) {
            if !drives.contains(&used.disk) {
                drives.push(used.disk.clone());
            }
        }
        drives
    }

    /// Those of `selected` that left files, which the page Failures lists.
    pub(crate) fn failures(&self, selected: &HashSet<OperationId>) -> Vec<OperationId> {
        (self.operations.iter())
            .map(|one| one.id)
            .filter(|id| selected.contains(id) && self.left.contains_key(id))
            .collect()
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

    /// What the page asks before `command` acts on `targets`. A cancelled
    /// operation stays in the list, where Continue goes on with it, so to
    /// cancel one asks nothing. What ended without a list of files leaves
    /// without a question too.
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
        let (ended, stops): (Vec<&Operation>, Vec<&Operation>) = (self.still(command, targets))
            .into_iter()
            .partition(|one| Self::clears(command, one));
        let files: u64 = (ended.iter())
            .map(|one| match &one.state {
                State::Ended(outcome) => {
                    (outcome.listed.len() as u64).saturating_sub(self.busy(one))
                }
                _ => 0,
            })
            .sum();
        let count = stops.len() as u64;
        if files > 0 {
            let mut body = words.count("operations_page.clear_list_goes", files, &[]);
            body.push('\n');
            body.push_str(&words.text("operations_page.clear_files_stay"));
            if count > 0 {
                body.push('\n');
                body.push_str(&words.count("operations_page.clear_cancels", count, &[]));
            }
            return Some(asked(
                words,
                words.text("operations_page.clear_list"),
                (words.strings).format("operations_page.clear_named", &[&named(words, &ended)]),
                body,
            ));
        }
        if count == 0 || (count == 1 && command != Command::CancelAll) {
            return None;
        }
        let (title, asks) = match command {
            Command::CancelAll => ("file_operations.cancel_all", "operations_page.cancel"),
            _ if dismisses(&stops) => ("file_operations.dismiss", "operations_page.dismiss"),
            _ => ("file_operations.cancel", "operations_page.cancel"),
        };
        Some(asked(
            words,
            words.text(title),
            words.count(asks, count, &[]),
            words.text("operations_page.cancel_body"),
        ))
    }

    /// The buttons while `selected` are selected.
    pub(crate) fn buttons(&self, words: &Words, selected: &HashSet<OperationId>) -> Vec<Button> {
        let held = self.still(Command::Hold, &self.targets(Command::Hold, selected));
        let all =
            |fits: fn(&Operation) -> bool| !held.is_empty() && held.iter().all(|one| fits(one));
        let (hold, hold_tip, play) = if all(is_continued) {
            (
                "file_operations.continue",
                "operations_page.continue_tip",
                Glyph::Play,
            )
        } else if all(is_on_hold) {
            (
                "file_operations.resume",
                "operations_page.resume_tip",
                Glyph::Play,
            )
        } else {
            (
                "file_operations.pause",
                "operations_page.pause_tip",
                Glyph::Pause,
            )
        };
        let hold_tip = (words.strings).format(hold_tip, &[&named(words, &held)]);
        let ends = self.still(Command::End, &self.targets(Command::End, selected));
        let (end, end_tip) = if dismisses(&ends) {
            ("file_operations.dismiss", "operations_page.dismiss_tip")
        } else if ends.iter().any(|one| has_started(one)) {
            // Continue goes on with neither a retry nor a rename.
            let ends_for_good = |one: &&Operation| {
                is_retrying(one) || matches!(*one.request, Request::Rename { .. })
            };
            (
                "file_operations.cancel",
                match ends.iter().any(ends_for_good) {
                    true => "operations_page.cancel_for_good_tip",
                    false => "operations_page.cancel_tip",
                },
            )
        } else {
            (
                "file_operations.cancel",
                "operations_page.cancel_waiting_tip",
            )
        };
        let left = (selected.iter())
            .filter_map(|id| self.left.get(id).map(|(tries, _)| *tries))
            .fold(Tries::default(), Tries::plus);
        // Why a button is off. Two never apply to a delete.
        let off = |command: Command| match command {
            Command::CancelAll => "operations_page.cancel_all_off",
            Command::Hold => "operations_page.pause_none_tip",
            Command::First if self.tab == Tab::Deletes => "operations_page.first_delete_tip",
            Command::First => "operations_page.run_first_off",
            Command::Edit if self.tab == Tab::Deletes => "operations_page.edit_delete_tip",
            Command::Edit => "operations_page.edit_off",
            Command::End => "operations_page.cancel_off",
            Command::Retry => "operations_page.retry_off",
            Command::Clear | Command::Delete => "operations_page.clear_off",
        };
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
                "operations_page.clear_list",
                "operations_page.clear_tip",
                Glyph::EraseTool,
            ),
        ]
        .map(|(command, caption, tip, glyph)| {
            let enabled = !self.targets(command, selected).is_empty()
                && (command != Command::First || self.front().is_some());
            Button {
                command,
                caption: words.text(caption),
                tip: match command {
                    Command::Retry if left.has_files() => left.tip(words, Retry::Again),
                    _ if !enabled => words.text(off(command)),
                    Command::Hold => hold_tip.clone(),
                    _ => words.text(tip),
                },
                icon: if command == Command::Retry {
                    left.icon(Retry::Again, glyph)
                } else {
                    ButtonIcon::Glyph(glyph)
                },
                enabled,
            }
        })
        .into()
    }
}

/// "Copy Music", or "3 operations".
fn named(words: &Words, these: &[&Operation]) -> String {
    match these {
        [one] => name(words, &one.request),
        _ => words.count("file_operations.jobs", these.len() as u64, &[]),
    }
}

fn dismisses(these: &[&Operation]) -> bool {
    !these.is_empty() && these.iter().all(|one| is_interrupted(one))
}

/// Those of `operations` that stand before the first that waits. A waiting
/// transfer can go before one that runs among them. One that lost its drive
/// shows as running too, at its place among those that wait.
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
    is_paused(operation) || is_continued(operation)
}

/// Whether Continue lets it go on: work that a crash or the person's Cancel
/// cut, or a synchronization whose comparison waits for the person, which the
/// Synchronize dialog then shows.
fn is_continued(operation: &Operation) -> bool {
    match retries::state(operation) {
        State::Interrupted | State::Compared(_) => true,
        State::Ended(_) => operation.can_continue,
        _ => false,
    }
}

/// The question before `files` leave the list.
pub(crate) fn clear_question(words: &Words, files: u64) -> Question {
    asked(
        words,
        words.text("operations_page.clear_list"),
        words.count("operations_page.clear", files, &[]),
        words.text("operations_page.clear_body"),
    )
}

/// `title` is the caption of the button that asks. Yes and No, because
/// "Cancel" under "Cancel 3 operations?" says two things.
pub(super) fn asked(words: &Words, title: String, instruction: String, body: String) -> Question {
    Question {
        title: without_access_key(&title),
        instruction,
        body: QuestionBody::Text(body),
        footer: None,
        confirm: BoxButton::new(words.strings, "button.yes"),
        cancel: BoxButton::new(words.strings, "button.no"),
        guard: Guard::Warning,
    }
}

#[cfg(test)]
mod tests;
