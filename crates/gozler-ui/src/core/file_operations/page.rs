//! What the File operations page says and decides (DESIGN.md: What the queue
//! and its failed files say): the head, the progress of what works now, the
//! rows of the queue and of the deletes, the facts of one operation, and what
//! each button does.
//! The Failures tab is in [`super::failed`]. The window places controls and
//! copies these texts and states into them.

use super::batch::{Batch, Ended, Kind as Did};
use super::cost::Cost;
use super::devices;
use super::failed::{self, Cause, Key, Source};
use super::retries::{self, Busy, Chosen, Hold, LocalDrives, Tried, Tries};
use super::*;
use crate::core::captions::ButtonIcon;
use crate::core::drives::Use;
use crate::core::status_transfer::{self, Warning};
use crate::core::work::{BUSY, SLOW};
use gozler_fileops::{Disk, Retry, Retrying};

const QUEUE: [&str; 7] = [
    "operations_page.operation",
    "file_operations.from",
    "file_operations.to",
    "operations_page.status",
    "operations_page.left",
    "operations_page.speed",
    "operations_page.time_left",
];

/// A delete has one folder and moves no bytes, so it counts its items.
const DELETES: [&str; 6] = [
    "operations_page.operation",
    "operations_page.folder",
    "operations_page.status",
    "operations_page.items",
    "operations_page.speed",
    "operations_page.time_left",
];

/// How many columns at the end of each list of operations hold numbers.
pub(crate) const NUMBERS: usize = 3;

/// The columns of the list of operations on `tab`. Failures shows no such
/// list, and keeps the queue's behind its own.
pub(crate) fn columns(tab: Tab) -> &'static [&'static str] {
    match tab {
        Tab::Deletes => &DELETES,
        Tab::Queue | Tab::Failures => &QUEUE,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    /// Copies, moves and whatever else is not a delete.
    #[default]
    Queue,
    /// A delete starts at once and waits for no drive, so it is not in the
    /// queue's order.
    Deletes,
    /// The files that were not done, in place of a list of operations.
    Failures,
}

impl Tab {
    pub(crate) const ALL: [Tab; 3] = [Tab::Queue, Tab::Deletes, Tab::Failures];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Tab::Queue => "operations_page.transfers",
            Tab::Deletes => "operations_page.deletes",
            Tab::Failures => "operations_page.failures",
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

    /// Whether its list has `operation`. Failures has the files of every
    /// operation.
    fn lists(self, operation: &Operation) -> bool {
        self == Tab::Failures || self == Tab::of(operation)
    }
}

/// A tab as the row of tabs shows it.
#[derive(Debug, PartialEq)]
pub(crate) struct TabLabel {
    pub(crate) tab: Tab,
    /// "Deletes 39%", "Deletes (2)" or "Failures (12)".
    pub(crate) caption: String,
    /// What the number in the caption counts; empty without one.
    pub(crate) tip: String,
}

/// What the person did on the page.
#[derive(Debug)]
pub(crate) enum Change {
    /// Opens the page, on the tab that it chooses. With a tab, an unfinished
    /// operation of that tab's list goes before the others: the status bar's
    /// entry of the transfers opens the queue, and its entry of a delete opens
    /// the deletes.
    Open(Option<Tab>),
    /// Opens the page on the files that these operations left, or on their own
    /// tab when none of them left any. A page that is open turns to them.
    Attend(Vec<OperationId>),
    Close,
    /// Selects these rows of the queue or of the deletes.
    Select(Vec<OperationId>),
    /// Goes to another tab.
    Turn(Tab),
    /// Groups the files by folder, or by reason.
    Regroup {
        by_folder: bool,
    },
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
    /// What the page lists: work, and what ended and still lists files.
    pub(crate) listed: Vec<Operation>,
    pub(crate) meters: &'a HashMap<OperationId, Meter>,
    /// Counts the transfers.
    pub(crate) batch: &'a Batch,
    pub(crate) deletes: &'a Batch,
}

impl<'a> Now<'a> {
    /// The counter of everything of the kind of `operation`.
    fn whole(&self, operation: &Operation) -> &'a Batch {
        if is_delete(&operation.request) {
            self.deletes
        } else {
            self.batch
        }
    }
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

/// How many files an operation lists for each cause, counted once for each
/// list and each change of its retries, because a list can hold 100,000 files.
#[derive(Debug)]
struct Tally {
    source: Source,
    causes: Vec<(Cause, u64)>,
    failed: u64,
    /// The items that the dialog showed as not fitting on the drive.
    left_out: u64,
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
        let (mut failed, mut left_out) = (0, 0);
        let (mut bytes, mut unknown_sizes) = (0u64, 0);
        let mut tries = Tries::default();
        for (index, entry) in source.entries().enumerate() {
            let hold = match source.runs() {
                true => Hold::Running,
                false => busy.hold(index),
            };
            tries.add(request, entry, hold, local);
            failed += u64::from(entry.reason.is_failure());
            left_out += u64::from(matches!(entry.reason, Reason::LeftOut(_)));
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
            left_out,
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

/// What the page keeps between two snapshots.
#[derive(Debug, Default)]
pub(crate) struct Page {
    open: bool,
    tab: Tab,
    /// The tabs that show. One that comes while the page is open stands last,
    /// and each stays until the page closes, so none moves under the mouse.
    tabs: Vec<Tab>,
    /// The operations whose rows show: each that did not end, and each that
    /// ended on the open page and left files.
    rows: HashSet<OperationId>,
    /// The operations and retries that were there as the page opened. The page
    /// shows them at once, and others once they last.
    early: HashSet<OperationId>,
    /// The head and the progress as the page last showed them, which stay while
    /// the only work is too new to show.
    said: Option<(Head, Vec<Line>)>,
    /// The most rows that the progress needed since the page opened.
    lines: usize,
    selected: HashSet<OperationId>,
    /// The one selected operation, while it had not ended.
    watched: Option<OperationId>,
    /// The operation that worked last, as the queue last had it.
    latest: Option<Operation>,
    stood: Option<Stood>,
    /// The last operation ended while the page was open.
    finished: bool,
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

/// How fast the work of the kind of `like` goes that is measured in bytes, or
/// in items when not `is_bytes`: every operation of it together.
fn total_speed(now: &Now, like: &Operation, is_bytes: bool) -> f64 {
    (now.listed.iter())
        .filter(|one| Tab::of(one) == Tab::of(like))
        .filter_map(|one| match retries::state(one) {
            State::Running(running) if running.is_active() && moves_bytes(running) == is_bytes => {
                now.meters.get(&retries::id(one))?.speed()
            }
            _ => None,
        })
        .map(|speed| if is_bytes { speed.bytes } else { speed.items })
        .sum()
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

/// How much of an ended copy or move arrived, when it left `left` bytes.
fn arrived(operation: &Operation, left: Option<u64>) -> Option<Measure> {
    let State::Ended(outcome) = &operation.state else {
        return None;
    };
    let left = left.filter(|&left| left > 0 && is_transfer(&operation.request))?;
    Some(Measure {
        done: outcome.bytes,
        total: outcome.bytes.saturating_add(left),
    })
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

/// The line at the top of the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Head {
    /// The page's title: what the work came to, "Finished with 1 failure", or
    /// does, "2 running · 18 waiting".
    pub(crate) outcome: String,
    /// Something failed or was interrupted.
    pub(crate) warns: bool,
    /// "3 copies, 17.7 GB".
    pub(crate) rest: String,
}

/// A row of the progress: a bar with its texts. The first row is the answer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    /// "All copies and moves", "Copying Music", or the name of the current file.
    pub(crate) name: String,
    /// "to D:\Backup", after the name.
    pub(crate) target: String,
    /// Whether it is the current file, which steps back.
    pub(crate) is_file: bool,
    /// `None` for a file that moves no data.
    pub(crate) bar: Option<Bar>,
    /// The yellow piece that waits for a drive that does not answer.
    pub(crate) gap: Option<Gap>,
    pub(crate) paused: bool,
    /// "38%", or empty without a total.
    pub(crate) share: String,
    /// "18.8 GB of 88.3 GB", or the items when no bytes move.
    pub(crate) amount: String,
    /// "143 MB/s".
    pub(crate) speed: String,
    /// "9 min left".
    pub(crate) time: String,
    /// What takes the room of the speed and the time together, such as
    /// "7 min without \\nas" or "1 failed".
    pub(crate) note: String,
    pub(crate) tip: String,
}

impl Line {
    fn new(words: &Words, name: String, bar: Option<Bar>, amount: String) -> Line {
        Line {
            name,
            target: String::new(),
            is_file: false,
            bar,
            gap: None,
            paused: false,
            share: match bar {
                Some(Bar::Measured(measure)) => percent(words, measure),
                Some(Bar::Moving) | None => String::new(),
            },
            amount,
            speed: String::new(),
            time: String::new(),
            note: String::new(),
            tip: String::new(),
        }
    }
}

fn percent(words: &Words, measure: Measure) -> String {
    (words.strings).format("file_operations.percent", &[&measure.percent().to_string()])
}

/// What the head says of the drives that do not answer.
#[derive(Debug, PartialEq)]
pub(crate) struct Silent {
    /// "\\nas isn't answering. The copy continues when it does."
    pub(crate) warning: String,
    /// "\\nas isn't answering", where the head has less room.
    pub(crate) brief: String,
    /// The link, "32.9 GB blocked, 1 size unknown".
    pub(crate) amount: String,
    /// What a click on the link selects in the queue.
    pub(crate) operations: Vec<OperationId>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    /// The name of an operation, and what follows it: ", 128,369 items".
    Named([String; 2]),
    /// A size, its share, and what it is a share of, which stand in columns
    /// of their own.
    Parts([String; 3]),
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
    /// For a small window, where the name leaves no room for them.
    Items,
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
    pub(crate) const ALL: [Place; 9] = [
        Place::Operation,
        Place::Items,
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
    pub(crate) head: Head,
    pub(crate) silent: Option<Silent>,
    /// What the drive cards follow.
    pub(crate) uses: Vec<Use>,
    /// At most three: the whole while several operations count, one
    /// operation, and its current file. Empty when the page opened on a queue
    /// where nothing works.
    pub(crate) progress: Vec<Line>,
    /// How many rows the progress has room for.
    pub(crate) lines: usize,
    pub(crate) tab: Tab,
    /// The tabs, in their order. None when nothing runs and nothing is listed.
    pub(crate) tabs: Vec<TabLabel>,
    /// The operations in the list of `tab`, with the texts of its
    /// [`columns`].
    pub(crate) rows: Rows,
    pub(crate) facts: Facts,
    /// What the person does with the files of `lists`.
    pub(crate) advice: Option<failed::Advice>,
    /// Cancel all, which stands at the left, then the others in their order.
    pub(crate) buttons: Vec<Button>,
    /// The two lists of the Failures tab while it is in front.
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
    /// The operation whose facts show.
    shown: Option<OperationId>,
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
            Change::Open(list) => self.show(listed, list),
            Change::Attend(ids) => self.attend(ids, listed),
            Change::Close => {
                self.open = false;
                self.lists = None;
                self.mark(None);
            }
            Change::Select(ids) => self.select(ids),
            Change::Turn(tab) => {
                if self.can_show(tab, listed) {
                    self.mark(None);
                    self.turn(tab, listed);
                }
            }
            Change::Regroup { by_folder } => {
                if self.choice.by_folder != by_folder {
                    self.mark(None);
                    self.choice.regroup(by_folder);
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

    /// Opens on the tab of what runs or waits, else on the files that were not
    /// done. Work in the list of `list` goes before other work, then what was
    /// started last. Nothing is selected, so that no single press ends work
    /// that the person did not pick.
    fn show(&mut self, listed: &[Operation], list: Option<Tab>) {
        self.open = true;
        self.choice = self.choice.anew();
        self.select([]);
        self.tabs.clear();
        self.rows.clear();
        self.said = None;
        self.read = None;
        self.lines = 0;
        self.early = (listed.iter())
            .flat_map(|one| std::iter::once(one.id).chain(one.retries.iter().map(|retry| retry.id)))
            .collect();
        // The result of retries that ended would read as that of a later copy.
        // Those of one press count together, so it stays while one still works.
        if !listed.iter().any(is_retrying) {
            self.tried.clear();
            self.footer = None;
        }
        let live = (listed.iter()).filter(|operation| is_live(operation));
        if let Some(newest) = live.max_by_key(|one| (Some(Tab::of(one)) == list, one.id)) {
            self.tab = Tab::of(newest);
            return;
        }
        // The progress of work that ended before is over.
        (self.latest, self.stood, self.finished) = (None, None, false);
        let is_interrupted = |one: &Operation| matches!(retries::state(one), State::Interrupted);
        self.tab = if failed::sources(listed).any(|(one, _)| !is_interrupted(one)) {
            self.show_files(listed, |_| true);
            let files: usize = failed::sources(listed)
                .map(|(_, source)| source.len())
                .sum();
            self.choice.is_lone = files == 1 && !listed.iter().any(is_interrupted);
            Tab::Failures
        } else {
            let interrupted = listed.iter().find(|one| is_interrupted(one));
            (interrupted.or(listed.first())).map_or(Tab::Queue, Tab::of)
        };
    }

    fn attend(&mut self, ids: Vec<OperationId>, listed: &[Operation]) {
        if !self.open {
            self.show(listed, None);
        }
        self.mark(None);
        // Of files that a retry has, the queue says more, and an interrupted
        // retry is continued or dismissed there.
        let left: HashSet<OperationId> = failed::sources(listed)
            .filter(|(one, source)| {
                let is_free = |tally: &Tally| tally.tries.free() > 0;
                ids.contains(&one.id)
                    && !matches!(retries::state(one), State::Interrupted)
                    && (source.runs() || self.tallies.get(&one.id).is_none_or(is_free))
            })
            .map(|(one, _)| one.id)
            .collect();
        if !left.is_empty() {
            self.tab = Tab::Failures;
            return self.show_files(listed, |id| left.contains(&id));
        }
        // A copy and a delete together show on the queue first.
        let mut these = (listed.iter())
            .filter(|one| ids.contains(&one.id))
            .peekable();
        let deletes = these.peek().is_some() && these.all(|one| Tab::of(one) == Tab::Deletes);
        let tab = if deletes { Tab::Deletes } else { Tab::Queue };
        if self.can_show(tab, listed) {
            self.turn(tab, listed);
        }
    }

    /// Whether `tab` shows, or has work to show. An answer of the status bar
    /// can name an operation that has ended since.
    fn can_show(&self, tab: Tab, listed: &[Operation]) -> bool {
        self.tabs.contains(&tab)
            || match tab {
                Tab::Failures => failed::sources(listed).next().is_some(),
                Tab::Queue | Tab::Deletes => (listed.iter()).any(|one| {
                    Tab::of(one) == tab && !matches!(retries::state(one), State::Ended(_))
                }),
            }
    }

    /// Whether the work of `operation` is no longer too new to show, because
    /// what shows for a moment flashes. One that a crash cut does not end by
    /// itself.
    fn lasts(&self, operation: &Operation) -> bool {
        let id = retries::id(operation);
        matches!(retries::state(operation), State::Interrupted)
            || self.busy.contains(&id)
            || self.early.contains(&id)
    }

    /// Decides which rows and which tabs show.
    fn follow_tabs(&mut self, listed: &[Operation]) {
        let shows = |one: &&Operation| {
            if self.rows.contains(&one.id) {
                return true;
            }
            let id = retries::id(one);
            match retries::state(one) {
                State::Ended(_) => false,
                // A short retry shows only in the files that it takes.
                State::Interrupted => true,
                _ => id == one.id || self.slow.contains(&id) || self.early.contains(&id),
            }
        };
        self.rows = listed.iter().filter(shows).map(|one| one.id).collect();
        for tab in Tab::ALL {
            let comes = match tab {
                Tab::Failures => !self.tallies.is_empty(),
                Tab::Queue | Tab::Deletes => (listed.iter()).any(|one| {
                    Tab::of(one) == tab && self.rows.contains(&one.id) && self.lasts(one)
                }),
            };
            if comes && !self.tabs.contains(&tab) {
                self.tabs.push(tab);
            }
        }
        if let Some(&first) = self.tabs.first()
            && !self.tabs.contains(&self.tab)
        {
            self.turn(first, listed);
        }
    }

    /// Queue and Deletes show two parts of one selection, so a turn between
    /// them changes nothing. Failures shows the files of the operations that
    /// are selected.
    fn turn(&mut self, tab: Tab, listed: &[Operation]) {
        // Without any the page decides them all, in their usual order.
        if !self.tabs.is_empty() && !self.tabs.contains(&tab) {
            self.tabs.push(tab);
        }
        let was = std::mem::replace(&mut self.tab, tab);
        if was != tab && tab == Tab::Failures {
            let selected = self.selected.clone();
            self.show_files(listed, |id| selected.contains(&id));
        }
    }

    /// Shows the files of the operations that `fits` names, or all of them
    /// when it names none.
    fn show_files(&mut self, listed: &[Operation], fits: impl Fn(OperationId) -> bool) {
        let all: Vec<OperationId> = failed::sources(listed).map(|(one, _)| one.id).collect();
        let these: Vec<Key> = (all.iter().copied())
            .filter(|&id| fits(id))
            .map(Key::Operation)
            .collect();
        let is_all = these.len() == all.len();
        self.choice.show(if is_all { Vec::new() } else { these });
    }

    /// Follows the queue and says what the page shows of it.
    pub(crate) fn sheet(&mut self, words: &Words, now: Now) -> Sheet {
        self.follow(&now);
        self.follow_tabs(&now.listed);
        let lists = (self.tab == Tab::Failures).then(|| {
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
            let footer = lists.footer(words, self.marked.as_deref(), &self.local, self.came_to());
            self.footer = Some(Arc::new(footer));
        }
        let tabs = (self.tabs.iter())
            .map(|&tab| match tab {
                Tab::Failures => self.failures(words, &now),
                Tab::Queue | Tab::Deletes => self.label(words, tab, &now),
            })
            .collect();
        let in_turn = in_turn(&now.listed).len();
        // Failures keeps the queue's rows behind its own lists.
        let list = match self.tab {
            Tab::Deletes => Tab::Deletes,
            Tab::Queue | Tab::Failures => Tab::Queue,
        };
        let rows: Vec<Row> = (now.listed.iter().enumerate())
            .filter(|(_, one)| list.lists(one) && self.rows.contains(&one.id))
            .map(|(at, operation)| self.row(words, operation, &now, at < in_turn))
            .collect();
        let nothing = match lists.as_deref() {
            // The head says it.
            _ if self.tabs.is_empty() => String::new(),
            Some(lists) => nothing(words, lists, self.came_to()),
            None if !rows.is_empty() => String::new(),
            None if list == Tab::Deletes => words.text("operations_page.no_deletes"),
            None => words.text("file_operations.queue_empty"),
        };
        let picked: HashSet<OperationId> = (now.listed.iter())
            .filter(|one| self.is_picked(one))
            .map(|one| one.id)
            .collect();
        let shown = self.shown(&now.listed);
        let live = || now.listed.iter().filter(|one| is_live(one));
        let is_new = live().next().is_some() && !live().any(|one| self.lasts(one));
        let (head, progress) = match self.said.take().filter(|_| is_new) {
            Some(said) => said,
            None => (self.head(words, &now), self.progress(words, &now)),
        };
        self.said = Some((head.clone(), progress.clone()));
        if !progress.is_empty() {
            // A copy names its current file in a row of its own.
            let copies = live().any(|one| is_transfer(&one.request) && self.lasts(one));
            let needed = usize::from(has_whole(&now)) + 1 + usize::from(copies);
            self.lines = self.lines.max(progress.len()).max(needed);
        }
        let uses = now.listed.iter().filter(|one| self.lasts(one));
        let one = self.footer.as_ref().and_then(|footer| footer.one.clone());
        let mut sheet = Sheet {
            head,
            silent: silent(words, &now.listed),
            uses: devices::uses(words, uses, now.meters),
            progress,
            lines: self.lines,
            tab: self.tab,
            tabs,
            rows: rows.into(),
            facts: self.facts(words, &now),
            advice: self.advice(words, &now),
            buttons: Vec::new(),
            nothing,
            lists,
            marked: self.marked.clone(),
            footer: self.footer.clone(),
            find: self.choice.text().to_owned(),
            selected: self.selected.clone(),
            shown: shown.map(|operation| operation.id),
            unpriced: shown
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

    /// The name of the list tab `tab` with how far its work is: the percent
    /// of its whole, or how many of its operations are not finished while no
    /// percent is known.
    fn label(&self, words: &Words, tab: Tab, now: &Now) -> TabLabel {
        let (batch, share_tip, count_tip) = match tab {
            Tab::Deletes => (
                now.deletes,
                "operations_page.deletes_share_tip",
                "operations_page.deletes_unfinished",
            ),
            _ => (
                now.batch,
                "operations_page.queue_share_tip",
                "operations_page.queue_unfinished",
            ),
        };
        let name = words.text(tab.name());
        let unfinished: Vec<&Operation> = (now.listed.iter())
            .filter(|one| tab.lists(one) && !matches!(retries::state(one), State::Ended(_)))
            .collect();
        // A short operation shows no number, as it shows no entry in the
        // status bar. One that a crash cut does not end by itself.
        let lasts = |one: &&Operation| {
            matches!(retries::state(one), State::Interrupted)
                || self.busy.contains(&retries::id(one))
        };
        if !unfinished.iter().any(lasts) {
            return TabLabel {
                tab,
                caption: name,
                tip: String::new(),
            };
        }
        let strings = words.strings;
        match batch.share() {
            Some(measure) => {
                let share = percent(words, measure);
                TabLabel {
                    tab,
                    caption: strings.format("operations_page.tab_share", &[&name, &share]),
                    tip: strings.format(share_tip, &[&share]),
                }
            }
            None => {
                let count = unfinished.len() as u64;
                let number = words.numbers.integer(count);
                TabLabel {
                    tab,
                    caption: strings.format("operations_page.tab_count", &[&name, &number]),
                    tip: words.count(count_tip, count, &[]),
                }
            }
        }
    }

    /// The name of the Failures tab with how many files failed and are not
    /// done yet, so the number falls while a retry runs.
    fn failures(&self, words: &Words, now: &Now) -> TabLabel {
        let undone: u64 = (now.listed.iter())
            .filter_map(|one| {
                let failed = self.tallies.get(&one.id)?.failed;
                Some(failed.saturating_sub(retries::recovered(one)))
            })
            .sum();
        let listed: u64 = (self.tallies.values())
            .map(|tally| tally.source.len() as u64)
            .sum();
        let (key, count) = match undone {
            0 if listed > 0 && self.tallies.values().all(|tally| tally.failed == 0) => {
                ("operations_page.not_done", listed)
            }
            _ => (Tab::Failures.name(), undone),
        };
        let name = words.text(key);
        TabLabel {
            tab: Tab::Failures,
            caption: match count {
                0 => name,
                _ => (words.strings).format(
                    "operations_page.tab_count",
                    &[&name, &words.numbers.integer(count)],
                ),
            },
            tip: words.text("operations_page.failures_tip"),
        }
    }

    /// The operation that works now: the selected one when it runs, else the
    /// first that does, else the first that something holds up. Those in the
    /// list of the open tab go before the others.
    fn at_work<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let among = |in_front: bool| {
            let first = |fits: fn(&Operation) -> bool| {
                (operations.iter())
                    .filter(|one| self.lasts(one))
                    .find(|one| self.tab.lists(one) == in_front && fits(one))
            };
            first(runs)
                .or_else(|| first(is_blocked))
                .or_else(|| first(has_started))
                .or_else(|| {
                    first(|one| {
                        matches!(retries::state(one), State::Preparing | State::Prepared(_))
                    })
                })
        };
        self.only(operations)
            .filter(|one| runs(one))
            .or_else(|| among(true))
            .or_else(|| among(false))
    }

    /// The operation whose facts show; `None` also for several. With none
    /// selected it is the one in the list of the open tab that matters most:
    /// that works, else that waits, else that was interrupted, else that ended
    /// last.
    fn shown<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        if operations.iter().any(|one| self.is_picked(one)) {
            return self.only(operations);
        }
        let mine = || operations.iter().filter(|one| self.is_listed(one));
        self.at_work(operations)
            .filter(|one| self.is_listed(one))
            .or_else(|| mine().find(|one| is_live(one)))
            .or_else(|| mine().find(|one| matches!(retries::state(one), State::Interrupted)))
            .or_else(|| mine().max_by_key(|one| one.id))
    }

    /// The one operation that is selected in the list of the open tab.
    fn only<'a>(&self, operations: &'a [Operation]) -> Option<&'a Operation> {
        let mut picked = operations.iter().filter(|one| self.is_picked(one));
        picked.next().filter(|_| picked.next().is_none())
    }

    /// Whether `operation` is selected in the list of the open tab, where the
    /// buttons act on it. The selection can also hold rows of the other list.
    fn is_picked(&self, operation: &Operation) -> bool {
        self.selected.contains(&operation.id) && self.is_listed(operation)
    }

    /// Whether the open tab has a row of `operation`, or can have its files.
    fn is_listed(&self, operation: &Operation) -> bool {
        self.tab == Tab::Failures || self.tab.lists(operation) && self.rows.contains(&operation.id)
    }

    /// What the retries since the last pause between them came to together.
    fn came_to(&self) -> Option<Tried> {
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
        let mut live = now.listed.iter().filter(|one| is_live(one)).peekable();
        if let Some(working) = self.at_work(&now.listed) {
            self.finished = false;
            let working = working.clone();
            let before = (self.stood.take()).filter(|stood| stood.id == working.id);
            self.stood = Some(Stood {
                id: working.id,
                running: match retries::state(&working) {
                    State::Running(running) => Some(running.clone()),
                    _ => before.and_then(|stood| stood.running),
                },
                whole: now.whole(&working).amount(),
            });
            self.latest = Some(working);
        } else if live.peek().is_some() {
            // What the work before came to stays until this one lasts.
            if live.any(|one| self.lasts(one)) {
                (self.latest, self.finished) = (None, false);
            }
        } else if let Some(latest) = &mut self.latest {
            if let Some(newest) = now.snapshot.iter().find(|one| one.id == latest.id) {
                *latest = newest.clone();
            }
            self.finished = true;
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

    /// How much of each state the work is in, or what it came to once nothing
    /// goes on.
    fn head(&self, words: &Words, now: &Now) -> Head {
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
            return Head {
                outcome: words.strings.join_parts(parts),
                ..Head::default()
            };
        }
        let interrupted = count("operations_page.interrupted", &interrupted);
        match (self.result(words, now), interrupted) {
            (Some(head), None) => head,
            (Some(head), Some(interrupted)) => Head {
                warns: true,
                rest: words.strings.join_parts([head.rest, interrupted]),
                ..head
            },
            (None, interrupted) => Head {
                warns: interrupted.is_some(),
                outcome: interrupted.unwrap_or_else(|| words.text("operations_page.nothing")),
                rest: String::new(),
            },
        }
    }

    /// "Finished with 1 failure", and "3 copies, 17.7 GB" after it. `None` when
    /// nothing ended.
    fn result(&self, words: &Words, now: &Now) -> Option<Head> {
        let ended = || now.batch.ended().chain(now.deletes.ended());
        let done = |did: Did| {
            let these = |one: &Ended| one.kind == did && !one.cancelled;
            ended().filter(these).count() as u64
        };
        let cancelled = (ended())
            .filter(|one| one.kind != Did::Retry && one.cancelled)
            .count() as u64;
        let counted: Vec<String> = [
            ("operations_page.copies", done(Did::Copy)),
            ("operations_page.moves", done(Did::Move)),
            ("operations_page.deleted", done(Did::Delete)),
            ("file_operations.jobs", done(Did::Other)),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(key, count)| words.count(key, count, &[]))
        .collect();
        // A retry that cleared an old report counts as nothing here, but it
        // ended.
        if ended().next().is_none() && self.tallies.is_empty() {
            return None;
        }
        let moved: u64 = (ended())
            .filter(|one| matches!(one.kind, Did::Copy | Did::Move))
            .map(|one| one.bytes)
            .sum();
        let has_done = !counted.is_empty();
        let is_cancelled = !has_done && cancelled > 0;
        // Files that an earlier queue left stay listed, and are no failures
        // of the operations that these counts name.
        let is_told = |one: &&Operation| {
            !has_done && !is_cancelled
                || now.batch.has_ended(one.id)
                || now.deletes.has_ended(one.id)
        };
        let all = || {
            (now.listed.iter().filter(is_told))
                .filter_map(|one| Some((one, self.tallies.get(&one.id)?)))
        };
        let failed: u64 = all().map(|(_, tally)| tally.failed).sum();
        let mut left = left_alone(words, all());
        let none = has_done && cancelled == 0 && !ended().any(|one| one.has_listed);
        let outcome = match (is_cancelled, failed) {
            (true, 0) => words.text("file_operations.cancelled"),
            (true, _) => words.count("operations_page.cancelled_failed", failed, &[]),
            // The person who reads only the first words must not take these
            // files for copied.
            (false, 0) => {
                left.clear();
                commas(
                    words,
                    [words.text("operations_page.finished")]
                        .into_iter()
                        .chain(undone(words, all())),
                )
            }
            (false, _) => words.count("operations_page.finished_failed", failed, &[]),
        };
        let moved = (moved > 0).then(|| bytes(words.strings, words.numbers, moved));
        let moved = moved.map(|moved| match is_cancelled {
            true => (words.strings).format("operations_page.after", &[&moved]),
            false => moved,
        });
        let rest = (counted.into_iter())
            .chain(moved)
            .chain(
                (has_done && cancelled > 0)
                    .then(|| words.count("operations_page.cancelled", cancelled, &[])),
            )
            .chain(left)
            .chain(none.then(|| words.text("operations_page.none_failed")));
        Some(Head {
            outcome,
            warns: failed > 0,
            rest: commas(words, rest),
        })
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
        match retries::state(operation) {
            State::Running(running) => running.failures.len() as u64,
            State::Ended(_) | State::Interrupted => match self.tallies.get(&operation.id) {
                Some(tally) => tally.failed,
                None => Source::of(operation).map_or(0, |source| {
                    (source.entries().filter(|entry| entry.reason.is_failure())).count() as u64
                }),
            },
            _ => 0,
        }
    }

    /// The rows of the progress, of the kind of work that `latest` is.
    fn progress(&self, words: &Words, now: &Now) -> Vec<Line> {
        let Some(shown) = self.latest.as_ref() else {
            return Vec::new();
        };
        let operation = &*retries::work(shown);
        let (strings, numbers) = (words.strings, words.numbers);
        // The bars of one that stopped short stay where they were.
        let short = self.stopped_short();
        let stood = (self.stood.as_ref()).filter(|stood| short && stood.id == operation.id);
        let tried = self.tried.get(&operation.id);
        let mut card = match stood.and_then(|stood| stood.running.as_ref()) {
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
        let failed = self.failed(shown);
        if let (true, Bar::Measured(measure)) = (self.finished && failed > 0, card.total_bar) {
            let arrived = arrived(operation, self.left(operation));
            // Beside "1 done" the bytes are those of the retry.
            if let Some(arrived) = arrived.filter(|_| !short && tried.is_none()) {
                card.bytes = done_of_all(words, arrived);
            }
            card.total_bar = Bar::Measured(short_of(arrived.unwrap_or(measure)));
        }
        let lacks_total = lacks_total(operation);
        if let State::Running(running) = &operation.state
            && lacks_total
            && moves_data(operation)
        {
            card.bytes = bytes(strings, numbers, running.bytes + running.passed);
            card.items = words.count("file_operations.size_items", running.items, &[]);
        }
        if let State::Ended(outcome) = &operation.state
            && !self.was_cancelled()
        {
            let done = tried.map_or(outcome.completed, |tried| tried.done);
            card.items = words.count("file_operations.size_items", done, &[]);
        }
        let has_bytes = !card.bytes.is_empty();
        let blocked = is_blocked(operation);
        let bar = self.bar_of(card.total_bar);
        let line = |name: String, bar: Option<Bar>, amount: String| Line {
            gap: (bar.filter(|_| blocked)).map(Gap::rest),
            paused: card.paused,
            ..Line::new(words, name, bar, amount)
        };
        let [name, target] = self.headline(words, operation);
        let [speed, left] = pace(words, operation, now);
        let row = Line {
            tip: strings.join_parts([name.clone(), target.clone()]),
            target,
            speed,
            time: match left.is_empty() {
                true if lacks_total && self.has_run(shown) => {
                    words.text("file_operations.total_unknown")
                }
                true => left,
                false => strings.format("operations_page.time", &[&left]),
            },
            note: match self.finished && failed > 0 {
                true => words.count("operations_page.failed", failed, &[]),
                false => String::new(),
            },
            ..line(
                name,
                bar,
                if has_bytes {
                    card.bytes.clone()
                } else {
                    card.items.clone()
                },
            )
        };
        let mut rows = Vec::new();
        if has_whole(now) {
            rows.push(self.whole(words, now, operation));
        }
        rows.push(row);
        if !self.finished && has_bytes {
            let bar = card.file_bar.filter(|_| !card.file.is_empty());
            rows.push(Line {
                is_file: true,
                note: card.items.clone(),
                tip: card.file_tip.clone(),
                ..line(name_of(&card.file).to_owned(), bar, card.file_bytes.clone())
            });
        }
        rows
    }

    /// `bar`, or none once nothing works any more and the total never became
    /// known, because a bar that moves says that something still works.
    fn bar_of(&self, bar: Bar) -> Option<Bar> {
        Some(bar).filter(|bar| !(self.finished && matches!(bar, Bar::Moving)))
    }

    /// Whether the work of `operation` has run long enough to say what is not
    /// known of it, which a copy that has just started finds out in a moment.
    fn has_run(&self, operation: &Operation) -> bool {
        self.busy.contains(&retries::id(operation))
    }

    /// The row of everything of the kind of `like`: all copies and moves, or
    /// all deletes.
    fn whole(&self, words: &Words, now: &Now, like: &Operation) -> Line {
        let (batch, deletes) = (now.whole(like), is_delete(&like.request));
        let counted = |one: &&Operation| {
            batch.has(one.id) || one.retries.iter().any(|retry| batch.has(retry.id))
        };
        let failed: u64 = (now.listed.iter().filter(counted))
            .map(|one| self.failed(one))
            .sum();
        let missing = self.finished && failed > 0;
        let mut amount = match &self.stood {
            Some(stood) if self.was_cancelled() => stood.whole,
            _ => batch.amount(),
        };
        if missing && let Some((all, true)) = &mut amount {
            // A copy that ended counts as done, also for the files it left.
            let left = (now.listed.iter().filter(counted)).filter_map(|one| self.left(one));
            all.done = all.done.min(all.total.saturating_sub(left.sum()));
        }
        let bar = match amount.map_or_else(|| batch.bar(), |(measure, _)| Bar::Measured(measure)) {
            Bar::Measured(measure) if missing => Bar::Measured(short_of(measure)),
            bar => bar,
        };
        let size = |n| bytes(words.strings, words.numbers, n);
        let integer = |n| words.numbers.integer(n);
        // Without the whole, what is known, and what is missing in it.
        let (done, unknown) = batch.known();
        let says = match amount {
            Some((all, true)) if missing => done_of_all(words, all),
            Some((all, true)) => (words.strings).format(
                "file_operations.bytes_of",
                &[&size(all.done), &size(all.total)],
            ),
            Some((all, false)) if deletes => {
                words.count("file_operations.items_of", all.total, &[&integer(all.done)])
            }
            None if deletes && done.items > 0 => {
                words.count("file_operations.size_items", done.items, &[])
            }
            None if done.bytes > 0 => size(done.bytes),
            _ => String::new(),
        };
        let name = if deletes {
            "operations_page.all_deletes"
        } else {
            "operations_page.whole"
        };
        let unknown = (amount.is_none() && unknown > 0 && self.has_run(like))
            .then(|| words.count("operations_page.totals_unknown", unknown, &[]));
        Line {
            gap: batch.gap(),
            note: match missing {
                true => words.count("operations_page.failed", failed, &[]),
                false => (self.whole_time(words, now, like).or(unknown)).unwrap_or_default(),
            },
            ..Line::new(words, words.text(name), self.bar_of(bar), says)
        }
    }

    /// "6 min left", or "7 min without \\nas" while what waits for a location
    /// is left out of it. `None` when it can't be told.
    fn whole_time(&self, words: &Words, now: &Now, like: &Operation) -> Option<String> {
        let (left, is_bytes) = now.whole(like).left().filter(|_| !self.finished)?;
        let speed = total_speed(now, like, is_bytes);
        let time = (speed > 0.0 && left > 0)
            .then(|| Duration::try_from_secs_f64(left as f64 / speed).ok())
            .flatten()?;
        let time = time_text(words, time);
        let blocked =
            (now.listed.iter()).filter(|one| Tab::of(one) == Tab::of(like) && is_blocked(one));
        Some(match silent_drives(blocked) {
            drives if drives.is_empty() => words.strings.format("operations_page.time", &[&time]),
            drives => (words.strings).format(
                "operations_page.time_without",
                &[&time, &list(words, &drives)],
            ),
        })
    }

    /// What `operation` does or how it ended, and after it where it writes.
    fn headline(&self, words: &Words, operation: &Operation) -> [String; 2] {
        let (strings, numbers) = (words.strings, words.numbers);
        let request = &*operation.request;
        let target = match request {
            Request::Copy { .. } | Request::Move { .. } => target_of(request),
            _ => None,
        };
        let to = target.map(|path| strings.format("operations_page.to_folder", &[&path]));
        let to = to.unwrap_or_default();
        let state = |key: &str| strings.join_parts([words.text(key), name(words, request)]);
        let subject = match retries::shown(operation) {
            Some(retry) => retries::subject(words, retry),
            None => subject(words, request),
        };
        let what = |key: &str| strings.format(key, &[&subject]);
        if matches!(retries::state(operation), State::Ended(_))
            && let Some(tried) = self.tried.get(&operation.id)
        {
            let says = strings.join_parts([name(words, request), tried.text(words)]);
            return [says, String::new()];
        }
        let does = match retries::state(operation) {
            _ if is_blocked(operation) => state("operations_page.is_blocked"),
            State::Running(running) => match held(running) {
                Some(key) => state(key),
                None if running.phase == gozler_fileops::RunningPhase::Comparing => {
                    words.text("sync.comparing")
                }
                None => match retries::shown(operation).map(|retry| retry.how) {
                    Some(Retry::Again) => what("operations_page.now_retrying"),
                    Some(_) => strings.format(
                        "file_operations.running_label",
                        &[strings.text(doing_key(operation, running)), &subject],
                    ),
                    None => doing_line(strings, numbers, request),
                },
            },
            State::Ended(outcome) => match (&outcome.end, request) {
                (End::Cancelled, _) => state("file_operations.cancelled"),
                (End::DiskFull(_) | End::Refused(_), _) => state("operations_page.unfinished"),
                (End::Complete, Request::Copy { .. }) => what("operations_page.has_copied"),
                (End::Complete, Request::Move { .. }) => what("operations_page.has_moved"),
                (End::Complete, Request::Delete { .. }) => what("operations_page.has_deleted"),
                (End::Complete, _) => {
                    let mut completion = Completion::of(request, outcome);
                    // The page counts what failed apart. One rename has no
                    // count: it says that it failed.
                    if !matches!(completion.kind, Completed::Rename { .. }) {
                        completion.failed = 0;
                    }
                    completion_line(strings, numbers, &completion)
                }
            },
            _ => state(retries::preparing(operation)),
        };
        [does, to]
    }

    /// The row of `operation`, which is one of [`in_turn`] or not.
    fn row(&self, words: &Words, operation: &Operation, now: &Now, in_turn: bool) -> Row {
        let (strings, numbers) = (words.strings, words.numbers);
        let [speed, left] = pace(words, operation, now);
        let name = name(words, &operation.request);
        let status = self.status(words, operation, now);
        let cells = if is_delete(&operation.request) {
            let folder = card_ends(strings, numbers, operation).from;
            vec![
                name,
                folder,
                status,
                item_counts(words, operation),
                speed,
                left,
            ]
        } else {
            vec![
                name,
                source_drive(words, operation),
                target_of(&operation.request).unwrap_or_default(),
                status,
                match self.left(operation) {
                    Some(left) => bytes(strings, numbers, left),
                    None if has_unknown_size(operation)
                        && is_live(operation)
                        && self.has_run(operation) =>
                    {
                        words.text("operations_page.unknown")
                    }
                    None => String::new(),
                },
                speed,
                left,
            ]
        };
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
            stuck: match retries::state(operation) {
                State::Running(running) => stuck(strings, &operation.request, running),
                _ => None,
            },
            cells,
        }
    }

    /// The bytes that `operation` still has to move, or that it left.
    fn left(&self, operation: &Operation) -> Option<u64> {
        match retries::state(operation) {
            State::Ended(_) => {
                Some(self.tallies.get(&operation.id)?.bytes).filter(|&left| left > 0)
            }
            _ => bytes_left(operation),
        }
    }

    /// What `operation` does while it runs, else its state: it waits, or it
    /// needs the person.
    fn glyph(&self, operation: &Operation) -> Glyph {
        match retries::state(operation) {
            State::Interrupted => Glyph::Warning,
            State::Running(running) if running.paused => Glyph::Pause,
            State::Running(running) if running.yielded => Glyph::Recent,
            State::Running(_) if is_blocked(operation) => Glyph::Warning,
            State::Waiting { reason, .. } if *reason == Wait::Paused => Glyph::Pause,
            State::Waiting { .. } | State::Preparing | State::Prepared(_) => Glyph::Recent,
            State::Ended(_) if self.failed(operation) > 0 => Glyph::Warning,
            State::Running(_) | State::Ended(_) | State::Compared(_) => {
                glyph_of(&operation.request)
            }
        }
    }

    /// The few words of the Status column.
    fn status(&self, words: &Words, operation: &Operation, now: &Now) -> String {
        let strings = words.strings;
        let state = match retries::state(operation) {
            State::Running(running) => {
                let share = measure_of(running).map(|measure| percent(words, measure));
                // The list of deletes has the count in its Items column.
                let done = || {
                    if is_delete(&operation.request) {
                        return String::new();
                    }
                    items_done(strings, words.numbers, &operation.request, running.items)
                };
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
                            None => strings.join_parts([doing.to_owned(), done()]),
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
                return strings.join_parts(says.chain(left_alone(words, known)));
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
                    strings.join_parts(says)
                };
            }
        };
        let failed = self.failed(operation);
        let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
        strings.join_parts([state].into_iter().chain(failed))
    }

    fn facts(&self, words: &Words, now: &Now) -> Facts {
        if self.tab == Tab::Failures {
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
        let (strings, numbers) = (words.strings, words.numbers);
        let label = match self.is_picked(operation) {
            true => "operations_page.selected",
            false => state_key(operation),
        };
        let ends = card_ends(strings, numbers, operation);
        let items = match &operation.state {
            State::Running(running) => done_of(running).map(|(_, total)| total.items),
            State::Waiting { total, .. } => total.map(|total| total.items),
            // Done has the items of one that ended.
            _ => None,
        };
        let counted = items.map_or_else(String::new, |items| {
            let items = words.count("file_operations.size_items", items, &[]);
            strings.format("operations_page.comma", &["", &items])
        });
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
        let cost = self.costs.get(&operation.id);
        let moves = matches!(*operation.request, Request::Move { .. });
        Place::ALL.map(|place| match place {
            Place::Operation => Some(Fact {
                label: words.text(label),
                value: Value::Named([name(words, &operation.request), counted.clone()]),
            }),
            Place::Items => fact(
                words,
                "operations_page.items",
                items.map(|items| numbers.integer(items)),
            ),
            Place::From => fact(words, "file_operations.from", Some(ends.from.clone())),
            Place::To => fact(words, "file_operations.to", ends.to.clone()),
            Place::Last => last.clone(),
            Place::Rule => fact(words, "operations_page.existing", rule(words, operation)),
            Place::Replaces => cost.and_then(|cost| {
                let replaces = cost.replaces(words, moves).text;
                fact(words, "operations_page.replaces", Some(replaces))
            }),
            Place::Uses => cost.map(|cost| Fact {
                label: words.text("operations_page.uses"),
                value: cost.uses_value(words),
            }),
            Place::Done => self.done(words, operation),
        })
    }

    fn done(&self, words: &Words, operation: &Operation) -> Option<Fact> {
        done_fact(words, operation, self.tallies.get(&operation.id))
    }

    /// Of the files that are selected, or of all that show: the operation that
    /// left them.
    fn file_facts(&self, words: &Words, now: &Now) -> Facts {
        let Some(footer) = self.footer.as_deref() else {
            return Default::default();
        };
        let these: Vec<&Operation> = (now.listed.iter())
            .filter(|one| footer.owners.contains(&one.id))
            .collect();
        let only = match these[..] {
            [] => return Default::default(),
            [one] => Some(one),
            _ => None,
        };
        let names: Vec<String> = these.iter().map(|one| name(words, &one.request)).collect();
        let ends = only.map(|one| card_ends(words.strings, words.numbers, one));
        let to = ends.as_ref().and_then(|ends| ends.to.clone());
        let look = footer.one.as_ref().and_then(|file| self.look(file));
        // The two files to choose from, whose values are empty until the
        // window read them.
        let has_both = (footer.one.as_ref()).is_some_and(|file| file.other.is_some());
        let both = match look {
            Some(Look::Files(both)) => *both,
            _ => [None; 2],
        };
        let [this, other] = both.map(|one| {
            let text = one.map(|version| version.text(words));
            has_both.then(|| text.unwrap_or_default())
        });
        let shown = |label: &str, value: String| {
            Some(Fact {
                label: words.text(label),
                value: Value::Text(value),
            })
        };
        Place::ALL.map(|place| match place {
            Place::Operation => Some(Fact {
                label: words.text(only.map_or("operations_page.selected", state_key)),
                value: Value::Named([list(words, &names), String::new()]),
            }),
            Place::From => {
                let label = match only.is_some_and(|one| is_delete(&one.request)) {
                    true => "operations_page.folder",
                    false => "file_operations.from",
                };
                fact(words, label, ends.as_ref().map(|ends| ends.from.clone()))
            }
            Place::To => fact(words, "file_operations.to", to.clone()),
            Place::Rule => match &this {
                Some(this) => shown("operations_page.this_file", this.clone()),
                None => fact(
                    words,
                    "operations_page.existing",
                    only.and_then(|one| rule(words, one)),
                ),
            },
            Place::Done => match &other {
                Some(other) => shown("operations_page.at_destination", other.clone()),
                None => only
                    .and_then(|one| self.done(words, one))
                    .map(|fact| fact.in_words(words)),
            },
            Place::Items | Place::Last | Place::Replaces | Place::Uses => None,
        })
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
            failed_again: self.came_to().is_some_and(|tried| tried.failed > 0),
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
        let files = (listed > 0).then(|| words.count("operations_page.files", listed, &[]));
        Place::ALL.map(|place| match place {
            Place::Operation => Some(Fact {
                label: words.text("operations_page.selected"),
                value: Value::Named([jobs.clone(), String::new()]),
            }),
            Place::Last => fact(words, "operations_page.not_done", files.clone()),
            Place::Rule => fact(words, "operations_page.existing", rule.clone()),
            Place::Done => fact(words, "operations_page.left", left.clone()),
            _ => None,
        })
    }
}

/// The Items column of a delete: what is done of its total, or of the files
/// that its retry has; once it ended, what is done of what it was asked to do.
fn item_counts(words: &Words, operation: &Operation) -> String {
    let integer = |n| words.numbers.integer(n);
    let of = |done: u64, all: u64| {
        (words.strings).format("file_operations.bytes_of", &[&integer(done), &integer(all)])
    };
    match retries::state(operation) {
        State::Running(running) => match done_of(running) {
            Some((done, total)) => of(done.items, total.items),
            None => integer(running.items),
        },
        State::Ended(outcome) => match outcome.listed.len() as u64 {
            0 => integer(outcome.completed),
            left => of(outcome.completed, outcome.completed + left),
        },
        _ => String::new(),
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

/// Whether the progress has a row of everything: for both kinds once one of
/// them counts several, so the rows keep their place when the tab changes.
fn has_whole(now: &Now) -> bool {
    now.batch.count() > 1 || now.deletes.count() > 1 || now.listed.iter().any(is_blocked)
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

/// "13.6 GB of 13.9 GB" of work that left something, or "All but 463 bytes"
/// where both sizes read the same.
fn done_of_all(words: &Words, measure: Measure) -> String {
    let size = |n| bytes(words.strings, words.numbers, n);
    let (done, total) = (size(measure.done), size(measure.total));
    if done == total && measure.done < measure.total {
        let missing = size(measure.total - measure.done);
        (words.strings).format("operations_page.all_but", &[&missing])
    } else {
        (words.strings).format("file_operations.bytes_of", &[&done, &total])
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

/// Whether the bytes of `operation` are what a person follows.
fn moves_data(operation: &Operation) -> bool {
    matches!(
        *operation.request,
        Request::Copy { .. } | Request::Move { .. }
    ) && matches!(&operation.state, State::Running(running) if !running.renames)
}

/// What `operation` did of its bytes. `left` counts the files that it lists.
fn done_fact(words: &Words, operation: &Operation, left: Option<&Tally>) -> Option<Fact> {
    let size = |n| bytes(words.strings, words.numbers, n);
    let unknown = left
        .map(|left| left.unknown_sizes)
        .filter(|&count| count > 0)
        .map(|count| words.count("operations_page.sizes_unknown", count, &[]));
    let with_unknown = |known: String| commas(words, std::iter::once(known).chain(unknown.clone()));
    let share = |measure: Measure| {
        let of = size(measure.total);
        Value::Parts([
            size(measure.done),
            percent(words, measure),
            with_unknown(words.strings.format("operations_page.share_of", &[&of])),
        ])
    };
    let value = match &operation.state {
        State::Running(running) if moves_bytes(running) => {
            let (done, total) = done_of(running)?;
            share(Measure {
                done: done.bytes,
                total: total.bytes,
            })
        }
        State::Running(running) if moves_data(operation) && running.bytes > 0 => {
            Value::Text(size(running.bytes + running.passed))
        }
        State::Ended(outcome) if outcome.bytes > 0 => {
            match arrived(operation, left.map(|left| left.bytes)) {
                Some(measure) if size(measure.done) == size(measure.total) => {
                    Value::Text(with_unknown(done_of_all(words, measure)))
                }
                Some(measure) => share(measure),
                // An ended operation keeps no total.
                None => {
                    let items = words.count("file_operations.size_items", outcome.completed, &[]);
                    Value::Text(commas(words, [size(outcome.bytes), items]))
                }
            }
        }
        _ => return None,
    };
    Some(Fact {
        label: words.text("operations_page.done"),
        value,
    })
}

impl Fact {
    /// The fact with its value on one line, "13.6 GB of 13.9 GB, 98%".
    fn in_words(self, words: &Words) -> Fact {
        let value = match self.value {
            Value::Parts([size, share, of]) => {
                Value::Text(commas(words, [format!("{size} {of}"), share]))
            }
            value => value,
        };
        Fact { value, ..self }
    }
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
    let failed: u64 = these.iter().map(|(_, tally)| tally.failed).sum();
    let failed = (failed > 0).then(|| words.count("operations_page.failed", failed, &[]));
    failed.into_iter().chain(left_alone(words, these)).collect()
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
/// that the dialog left out.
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
            kept += tally.left_alone() - tally.left_out - tally.newer();
            uncopied += tally.left_out;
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

fn silent(words: &Words, listed: &[Operation]) -> Option<Silent> {
    let blocked: Vec<&Operation> = listed.iter().filter(|one| is_blocked(one)).collect();
    let drives = silent_drives(blocked.iter().copied());
    let named = list(words, &drives);
    let brief = match drives.len() as u64 {
        0 => return None,
        count => words.count("operations_page.silent", count, &[&named]),
    };
    let copies = (blocked.iter()).all(|one| matches!(*one.request, Request::Copy { .. }));
    let warning = match (drives.len(), copies) {
        (1, true) => words
            .strings
            .format("file_operations.copy_waits", &[&named]),
        (1, false) => (words.strings).format("file_operations.transfer_waits", &[&named]),
        _ => brief.clone(),
    };
    let left = left_text(words, &blocked, |known| {
        (words.strings).format("operations_page.blocked_amount", &[&known])
    });
    Some(Silent {
        warning,
        brief,
        amount: left
            .unwrap_or_else(|| words.count("operations_page.blocked", blocked.len() as u64, &[])),
        operations: blocked.iter().map(|one| one.id).collect(),
    })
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
        words.text("operations_page.no_files")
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
    /// nothing selected Pause, Retry and Clear act on the operation whose
    /// facts show. What stops work needs a selected row.
    pub(crate) fn targets(
        &self,
        command: Command,
        selected: &HashSet<OperationId>,
    ) -> Vec<OperationId> {
        let acts = |one: &&Operation| match command {
            Command::CancelAll => true,
            // Its dialog changes one operation.
            Command::Edit if selected.len() > 1 => false,
            Command::Hold | Command::Retry | Command::Clear if selected.is_empty() => {
                self.shown == Some(one.id)
            }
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
        let named = |these: &[&Operation]| match these {
            [one] => name(words, &one.request),
            _ => words.count("file_operations.jobs", these.len() as u64, &[]),
        };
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
        let hold_tip = (words.strings).format(hold_tip, &[&named(&held)]);
        let ends = self.still(Command::End, &self.targets(Command::End, selected));
        let (end, end_tip) = if self.dismisses(&ends) {
            ("file_operations.dismiss", "operations_page.dismiss_tip")
        } else {
            ("file_operations.cancel", "operations_page.cancel_tip")
        };
        let chosen: Vec<&OperationId> = match selected.is_empty() {
            true => self.shown.iter().collect(),
            false => selected.iter().collect(),
        };
        let left = (chosen.into_iter())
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
pub(crate) fn clear_question(words: &Words, files: u64, stops: u64) -> Question {
    let mut body = words.text("operations_page.clear_body");
    if stops > 0 {
        body.push('\n');
        body.push_str(&words.count("operations_page.clear_cancels", stops, &[]));
    }
    asked(
        words,
        words.text("operations_page.clear_list"),
        words.count("operations_page.clear", files, &[]),
        body,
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
