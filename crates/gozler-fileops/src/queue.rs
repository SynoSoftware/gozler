//! The engine's queue owns operation lifetimes, volume-pair device admission,
//! recovery and every engine thread. A waiting transfer holds no device grant,
//! except while a retry goes first ([`Grants`]).

mod administrator;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gozler_winfs::threads::JoinHandle;
use gozler_winfs::{
    Access, Existing, Reparse, create_folder, free_space, open_entry, rename, system_time,
};

use crate::again::{self, Held, Ran, Rerun, Retry};
use crate::at_once::{AtOnce, Kept, KnownDrives};
use crate::conflicts::{Policy, Rule, Run};
use crate::copy::{Copied, Copying, Source, Synchronizing, copy, is_folder_path};
use crate::delete::walk::{self, Deleting};
use crate::facts::{Facts, facts};
use crate::fit::{Claim, NoFit};
use crate::identity::{BACKSLASH, join};
use crate::io_threads::IoThreads;
use crate::listing::{LISTING_WORDS, read_names};
use crate::location::{Location, Reach};
use crate::moves::{Moving, move_by_rename};
use crate::names::{Holder, Kind, Names};
use crate::operation::{
    Current, CurrentFile, Device, End, Hold, Left, Listed, Operation, OperationId, OrderRefused,
    Outcome, Pause, Place, Progress, Reason, Refusal, Renamed, Request, Retried, Retrying, Running,
    Shortfalls, SourcesFolder, State, Total, Wait,
};
use crate::place::Target;
use crate::prepare::{
    Aside, Gone, Preparation, Ready, Transfer, Update, Work, aimed, asked, entries, left_out,
    prepare, without_room,
};
use crate::receive::{failure, plain};
use crate::saved::{self, Ended, Restored, Saved, SavedRetry};
use crate::settings::{Count, SpeedSettings};
use crate::taken::Taken;
use crate::totals::{Counting, Gozlerd, Index};
use crate::volumes::Disk;
use crate::waits::{Grants, Paths, Plan, STILL, STUCK, Stand, TransferId};
use crate::win32::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INVALID_NAME, ERROR_WRITE_FAULT,
};

pub(crate) use administrator::Session;
pub use administrator::{Elevate, run_as_administrator};

/// How often the queue looks for transfers that stand still.
const TICK: Duration = Duration::from_secs(1);

/// How often the queue reads the free space for a waiting copy.
const MEASURE: Duration = Duration::from_secs(5);

/// The longest time between two tries of a location that went away.
const RETRY: Duration = Duration::from_secs(30);

/// The waits between the first tries of a location that went away. A short
/// break of the network is over within them.
const SOON: [Duration; 2] = [Duration::from_millis(250), Duration::from_millis(500)];

/// The queue the window talks to. Dropping it cancels every operation and
/// joins every thread, so no engine thread outlives it.
pub struct Queue {
    shared: Arc<Shared>,
}

struct Shared {
    next_id: AtomicU64,
    /// When the saved operations were loaded, so after every run that was cut.
    loaded: i64,
    /// Held while the list of an ended operation changes, or is read to hand
    /// files over: the lists are worked out outside the queue's lock, so
    /// without it Clear and the end of a retry would undo each other. Taken
    /// before `operations`, and never by a call that only reads the states.
    listing: Mutex<()>,
    operations: Mutex<Operations>,
    /// Called after each change of an operation's state, never under the
    /// queue's lock, so it may read the states at once.
    wake: Box<dyn Fn() + Send + Sync>,
    /// Where prepare reads the totals.
    index: Box<dyn Index>,
    kept: Kept,
    /// [`Queue::elevate_with`].
    elevate: OnceLock<Box<Elevate>>,
    saved_path: PathBuf,
    /// The operations of the saved file. A write holds its lock only to
    /// copy them, so a change on the window's call never waits for a write.
    saved: Mutex<SavedOperations>,
    /// Held while the saved file is written, which orders the writes, so
    /// an older copy is never written after a newer one.
    writing: Mutex<()>,
    /// Set when the queue closes or is dropped: it starts nothing more.
    closing: AtomicBool,
    /// Ends the clock's sleep when the queue closes ([`Shared::tick`]).
    closed: Condvar,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// The operations of the saved file.
#[derive(Default)]
struct SavedOperations {
    by_id: BTreeMap<OperationId, Arc<Recovery>>,
    /// The report files that no operation of `by_id` names any more, which
    /// the next write deletes.
    dropped: Vec<String>,
    /// Whether the files differ from this. A change on the window's call is
    /// written on a queue thread, because the files list every source of
    /// every saved operation.
    changed: bool,
}

impl SavedOperations {
    /// Takes the operation `id` out, with its report. The caller frees what
    /// it returns outside the lock.
    fn remove(&mut self, id: OperationId) -> Option<Arc<Recovery>> {
        let removed = self.by_id.remove(&id)?;
        if let Recovery::Ended { ended, .. } = &*removed {
            self.dropped.push(ended.report.clone());
        }
        self.changed = true;
        Some(removed)
    }

    /// The report of the ended operation `id`.
    fn report(&self, id: OperationId) -> Option<&str> {
        Some(self.by_id.get(&id)?.ended()?.report.as_str())
    }
}

enum Recovery {
    Saved(Saved),
    Request {
        request: Arc<Request>,
        started: i64,
        settings: SpeedSettings,
        /// [`Restored::committed`].
        committed: bool,
        saved: OnceLock<Option<Saved>>,
    },
    Retry {
        /// Of the operation that lists its files.
        report: String,
        retry: Arc<Rerun>,
        request: Arc<Request>,
        started: i64,
        settings: SpeedSettings,
        saved: OnceLock<Option<SavedRetry>>,
    },
    /// It ended and still lists entries.
    Ended {
        ended: Ended,
        /// Its report file holds it.
        written: AtomicBool,
    },
}

impl Recovery {
    /// The entry of an operation that did not end.
    fn saved(&self) -> Option<&Saved> {
        match self {
            Self::Saved(saved) => Some(saved),
            Self::Request {
                request,
                started,
                settings,
                committed,
                saved,
            } => saved
                .get_or_init(|| {
                    let saved = Saved::new(request, *started, settings)?;
                    Some(if *committed { saved.committed() } else { saved })
                })
                .as_ref(),
            Self::Ended { .. } | Self::Retry { .. } => None,
        }
    }

    /// The entry of a retry that did not end.
    fn retry(&self) -> Option<&SavedRetry> {
        let Self::Retry {
            report,
            retry,
            request,
            started,
            settings,
            saved,
        } = self
        else {
            return None;
        };
        saved
            .get_or_init(|| SavedRetry::new(report, retry, request, (*started, settings)))
            .as_ref()
    }

    fn ended(&self) -> Option<&Ended> {
        match self {
            Self::Ended { ended, .. } => Some(ended),
            Self::Saved(_) | Self::Request { .. } | Self::Retry { .. } => None,
        }
    }
}

/// What a write of the saved operations came to.
struct Written {
    /// Of the saved file, without which no batch rename may start.
    operations: std::io::Result<()>,
    /// The first of the reports that failed.
    reports: std::io::Result<()>,
}

impl Written {
    fn all(self) -> std::io::Result<()> {
        self.operations.and(self.reports)
    }
}

/// Windows' code of a failed write of the saved files.
fn write_error(error: &std::io::Error) -> u32 {
    error.raw_os_error().unwrap_or(ERROR_WRITE_FAULT as i32) as u32
}

#[derive(Default)]
struct Operations {
    next_order: u64,
    next_start: u64,
    by_id: BTreeMap<OperationId, Tracked>,
    taken: Arc<Taken>,
    /// Counts the reads of the operations that rebuild `taken`
    /// ([`Shared::retake`]).
    taken_reads: u64,
    /// The read that `taken` was built from, so an older rebuild that ends
    /// last does not replace a newer one.
    taken_from: u64,
    priorities: Vec<Priority>,
    /// The clock's thread runs ([`Shared::tick`]).
    ticking: bool,
}

struct Priority {
    id: OperationId,
    displaced: Vec<TransferId>,
    /// [`Operations::put_back`] put it here. [`Operations::displace`] adds what
    /// stands behind it once its transfers are in the queue.
    returns: bool,
}

/// When waiting work gets its turn, the first one first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// A retry, by the order of the presses.
    Retry(OperationId),
    /// Put first by the person, the last one pressed first.
    First(usize),
    /// Displaced by a retry, by its place in the run order.
    Displaced(u64),
    /// By its place in the run order.
    Queued(u64),
}

struct Tracked {
    request: Arc<Request>,
    folder: SourcesFolder,
    settings: SpeedSettings,
    phase: Phase,
    /// Stops it, for the person or for Exit.
    cancel: Arc<AtomicBool>,
    /// Exit stopped it and the person had not cancelled it. It then stays
    /// saved, so it is offered as interrupted at the next start, and keeps
    /// the files it was writing for Continue to resume.
    closing: Arc<AtomicBool>,
    paused: bool,
    /// The dialog is open on it, so it does not start and no prepare of it
    /// runs ([`Queue::edit`]).
    editing: bool,
    /// Its place in the run order while it prepares again after Edit, waits for
    /// a location that went away, or can continue after a cancel.
    place: Option<u64>,
    /// Until the next run starts, which lists again what fails again. A cancel
    /// before that ends the operation with it.
    earlier: Option<Earlier>,
    progress: Arc<Progress>,
    io: Arc<IoThreads>,
    /// Continue's prepare: it submits with the interrupted run's choice and
    /// start as soon as it is prepared.
    continuing: Option<Rule>,
    /// Explicit Sync/Mirror consent from the destination dialog; recovery
    /// requires a fresh preview instead of retaining this consent.
    synchronize: Option<Started>,
    /// Its sources are taken, from submit until the window releases it, and
    /// not only while it prepares.
    takes: bool,
    /// Its end is being saved, so a cancel comes too late.
    ending: bool,
    /// [`Operation::restored`].
    restored: bool,
    /// Set for a retry of files that another operation lists.
    retry: Option<Arc<Rerun>>,
    /// [`Retrying::retried`].
    retried: Option<Retried>,
    /// Prepare's total, from submit on.
    total: Option<Total>,
    /// [`Running::renames`], from submit on.
    renames: bool,
    /// What it takes of the destination's drive, from submit on.
    claim: Option<Claim>,
    /// From submit until its first part starts.
    counting: Option<Counting>,
    measured: Measured,
    /// The person cancelled it: the end that the window shows from the press
    /// on, until its threads have ended and `phase` holds its whole end.
    cancelled: Option<Arc<Outcome>>,
    /// What Continue needs, of one that the person cancelled after it started.
    rest: Option<Rest>,
    /// The selected entries that each cancelled run of a delete deleted. A new
    /// entry can have one of their paths.
    deleted: Vec<Arc<HashSet<PathBuf>>>,
    /// The window released it while its threads still end. It gives its
    /// entries back when they have.
    released: bool,
    /// Its row goes once it lists nothing: the person removed it, or it was
    /// cancelled before it started.
    removed: bool,
}

/// What is left of an operation that the person cancelled.
struct Rest {
    /// When the operation first ran ([`Run::Continue`]).
    started: Option<i64>,
    /// When the threads of the cancelled run had ended; `None` until then.
    ended: Option<i64>,
    /// The person pressed Continue before that, and it goes on then.
    wanted: bool,
}

/// A synchronization that the person started, so that it does not wait for them
/// at its comparison.
#[derive(Clone)]
enum Started {
    /// Prepare decides the folder from this choice.
    At(crate::Destination),
    /// Prepare decided the folder, which the request names.
    Again,
}

/// What a retry does when its turn comes.
enum Step {
    Ask,
    Prepare(Option<Box<administrator::Session>>),
}

/// Whether a waiting operation still fits on its drive, by the last reading
/// of the free space.
#[derive(Default)]
struct Measured {
    short: bool,
    at: Option<Instant>,
    /// A thread reads the free space now, which hangs while the drive does
    /// not answer.
    reading: bool,
}

enum Phase {
    Receiving,
    /// A retry that waits behind an earlier one of the same operation. Two at
    /// once could write one file, each with names of its own. One as
    /// administrator has the process for it once the person allowed that.
    Behind(Option<Box<administrator::Session>>),
    /// Windows asks the person whether a retry may run as administrator. It
    /// changes nothing meanwhile, so the other retries go on.
    Asking,
    Cancelling,
    Preparing,
    Prepared(Box<Ready>),
    Compared {
        review: Box<crate::sync::windows::Review>,
        plan: Plan,
    },
    Queued(Scheduled),
    /// A location went away. The operation runs again, as Continue does,
    /// when the location is back.
    Away(Box<Away>),
    /// An ended operation holds no plan, so it makes nothing wait.
    Ended(Arc<Outcome>),
    Interrupted(Restored),
}

/// What a run did, of an operation that runs again.
struct Earlier {
    outcome: Arc<Outcome>,
    /// [`Finished::reached`].
    reached: Vec<PathBuf>,
}

struct Away {
    /// Of the run that the location stopped, which the window shows while the
    /// operation waits.
    phase: crate::RunningPhase,
    progress: Arc<Progress>,
    missed: Vec<Missed>,
    /// When the operation first ran ([`Run::Continue`]).
    started: Option<i64>,
    since: Instant,
    /// When the last try started.
    tried: Instant,
    /// The window names the locations. It does not at once, because a short
    /// break is over before the person could read them.
    named: bool,
}

/// A location that went away.
struct Missed {
    location: Location,
    /// A thread opens its root now, which can hang while the others are back.
    trying: bool,
}

/// A try of a location that went away, on a thread of its own.
struct Try {
    id: OperationId,
    io: Arc<IoThreads>,
    location: Location,
    /// [`Away::since`], which tells whether the operation still waits for the
    /// same break.
    since: Instant,
}

impl Away {
    /// Whether to try its locations again. The time between two tries is an
    /// eighth of the time away, between [`TICK`] and [`RETRY`], so the wait
    /// after the locations are back is short against the break.
    fn is_due(&self, now: Instant) -> bool {
        let gap = (self.tried.saturating_duration_since(self.since) / 8).clamp(TICK, RETRY);
        now.saturating_duration_since(self.tried) >= gap
    }
}

struct Scheduled {
    phase: crate::RunningPhase,
    parts: Vec<Part>,
    order: u64,
    started: Option<u64>,
    rule: Rule,
    completion: Arc<Mutex<Completion>>,
}

struct Part {
    plan: Plan,
    /// The files that it uses. They can be 100,000, so a phase that holds
    /// them is freed outside the queue's lock.
    paths: Option<Arc<Paths>>,
    /// The parts of other queued operations whose files meet `paths`, whichever
    /// goes first. One that left the queue can still be in it
    /// ([`Operations::meet`]).
    meets: Vec<TransferId>,
    pause: Arc<Pause>,
    state: PartState,
    /// The operations that it waits for, each once.
    on: Vec<OperationId>,
    watch: Watch,
    /// It ran when a retry came that needs one of its disks. It goes on
    /// before the other waiting work.
    displaced: bool,
    /// It stood still, so the window named its location, and it has not moved
    /// since.
    named: bool,
}

/// Since when a transfer stands still.
struct Watch {
    beats: u64,
    since: Instant,
    /// Whether the root of each location that its plan [uses](Plan::uses)
    /// opened, in that order; empty until the queue opens them.
    opened: Vec<Arc<AtomicBool>>,
}

impl Watch {
    fn new(pause: &Pause, now: Instant) -> Watch {
        Watch {
            beats: pause.beats(),
            since: now,
            opened: Vec::new(),
        }
    }
}

/// What the clock found to do, outside the queue's lock.
#[derive(Default)]
struct Look {
    /// What a still transfer keeps changed, or a waiting operation now names
    /// its locations.
    changed: bool,
    roots: Vec<(Arc<IoThreads>, Location, Arc<AtomicBool>)>,
    away: Vec<Try>,
    /// Waiting operations, each with the folder to read the free space of.
    waiting: Vec<(OperationId, Arc<IoThreads>, Vec<u16>)>,
}

enum PartState {
    Ready(Box<Start>),
    Admitted,
    /// It stands still and keeps only this plan. When its calls return, it
    /// stops at its gate and is [`PartState::Waiting`].
    Still(Plan),
    Waiting,
    /// Cancelled before it started, or while it had no devices: it only
    /// cleans up, for which it needs none.
    Settling,
    /// The last part, which is done and gave its devices back while the end
    /// of the operation is saved. The operation shows as running until then.
    Ending,
    Ended,
}

struct Completion {
    remaining: usize,
    /// The locations that went away while a part ran, which stopped it.
    lost: Vec<Location>,
    /// What the parts that they stopped did not complete. It is listed only
    /// when another part ends the operation, which then does not wait for
    /// them.
    left: Vec<Left>,
    reached: Vec<PathBuf>,
    listed: Vec<Listed>,
    end: End,
    shortfalls: Shortfalls,
    renamed: Vec<Renamed>,
    /// [`Done::cut`].
    cut: bool,
    /// A part stood still until it ended, so the window named its location.
    named: bool,
}

/// What the queue decided under its lock, for [`Shared::start`] to do outside
/// it.
#[derive(Default)]
struct Turn {
    starts: Vec<Admitted>,
    /// Transfers with a closed gate that still have their devices.
    stops: Vec<(TransferId, Arc<Pause>)>,
}

struct Admitted {
    id: TransferId,
    start: Box<Start>,
    pause: Arc<Pause>,
    completion: Arc<Mutex<Completion>>,
}

/// What a part did.
struct Done {
    outcome: Outcome,
    /// The selected entries that it did not complete and does not list.
    left: Vec<Left>,
    /// [`Copied::reached`].
    reached: Vec<PathBuf>,
    /// The locations that went away while it ran.
    lost: Vec<Location>,
    /// The second process ended before it said what it did, so an unfinished
    /// file can be left of it.
    cut: bool,
    /// What Mirror would delete, for the person to look at.
    review: Option<Box<crate::sync::windows::Review>>,
}

impl Done {
    /// It ended before it did anything.
    fn ended(end: End) -> Done {
        Done {
            outcome: Outcome::ended(end),
            left: Vec::new(),
            reached: Vec::new(),
            lost: Vec::new(),
            cut: false,
            review: None,
        }
    }
}

/// An operation that ended, before its end is saved and shown.
struct Finished {
    id: OperationId,
    outcome: Outcome,
    /// [`Copied::reached`].
    reached: Vec<PathBuf>,
    /// When the run started that something cut and that did not go on, so an
    /// unfinished file can be left of it.
    cut: Option<i64>,
}

impl Finished {
    fn new(id: OperationId, outcome: Outcome) -> Finished {
        Finished {
            id,
            outcome,
            reached: Vec::new(),
            cut: None,
        }
    }
}

/// What a run takes to its thread.
struct Start {
    work: Work,
    failures: Vec<Listed>,
    choice: Option<Policy>,
    run: Run,
}

/// A submit for an operation that is not prepared: it does not exist, or
/// it is still preparing, already running or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the operation is not prepared")]
pub struct NotPrepared;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the comparison is not ready to synchronize")]
pub struct NotCompared;

/// Edit for an operation that is not a copy or a move, or that has started or
/// ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the operation cannot be edited")]
pub struct NotEditable;

/// Continue for an operation that cannot ([`Operation::can_continue`]), or
/// Dismiss for one that is not interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the operation was not cut, or nothing is left of it")]
pub struct NotInterrupted;

/// An allocated operation id, consumed once when its command reaches the queue.
pub struct ReservedId(OperationId);

impl ReservedId {
    pub fn id(&self) -> OperationId {
        self.0
    }
}

impl Queue {
    /// `saved` is the file where operations are saved; each operation saved
    /// there becomes an interrupted one. `wake` is called on an engine
    /// thread after each change of an operation's state. Prepare reads its
    /// totals from the installed gozlerd.
    pub fn new(saved: impl Into<PathBuf>, wake: impl Fn() + Send + Sync + 'static) -> Queue {
        Queue::with_index(saved, Box::new(Gozlerd), wake)
    }

    /// A queue whose prepare reads its totals from `index`.
    pub(crate) fn with_index(
        saved: impl Into<PathBuf>,
        index: Box<dyn Index>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Queue {
        let saved_path = saved.into();
        let mut operations = Operations::default();
        let mut saved_operations = SavedOperations::default();
        let mut requests = Vec::new();
        let mut load = |operation: Tracked, recovery| {
            let id = OperationId(operations.by_id.len() as u64);
            requests.push((id, Arc::clone(&operation.request)));
            operations.by_id.insert(id, operation);
            saved_operations.by_id.insert(id, Arc::new(recovery));
            id
        };
        let loaded = saved::read(&saved_path);
        for (saved, restored) in loaded.interrupted {
            let request = Arc::new(restored.request.clone());
            let operation = Tracked::new(request, restored.settings, Phase::Interrupted(restored));
            load(operation, Recovery::Saved(saved));
        }
        let mut reports = HashMap::new();
        for ended in loaded.ended {
            let phase = Phase::Ended(Arc::clone(&ended.outcome));
            let mut operation = Tracked::new(Arc::clone(&ended.request), ended.settings, phase);
            operation.restored = true;
            let report = ended.report.clone();
            let lists = (Arc::clone(&ended.request), Arc::clone(&ended.outcome));
            let written = AtomicBool::new(true);
            let id = load(operation, Recovery::Ended { ended, written });
            reports.insert(report, (id, lists));
        }
        for saved in loaded.retries {
            // Without the operation there is no list that needs the retry.
            let Some((parent, (request, outcome))) = reports.get(&saved.report) else {
                continue;
            };
            let files = (saved.files, saved.how);
            let retry = Arc::new(Rerun {
                as_administrator: saved.as_administrator,
                ..Rerun::new(*parent, files, request, &outcome.listed)
            });
            let request = Arc::new(saved.restored.request.clone());
            let settings = saved.restored.settings;
            let phase = Phase::Interrupted(saved.restored);
            let mut operation = Tracked::new(Arc::clone(&request), settings, phase);
            operation.retry = Some(Arc::clone(&retry));
            let recovery = Recovery::Retry {
                report: saved.report,
                retry,
                request,
                started: saved.started,
                settings,
                saved: OnceLock::new(),
            };
            load(operation, recovery);
        }
        let next_id = AtomicU64::new(operations.by_id.len() as u64);
        let queue = Queue {
            shared: Arc::new(Shared {
                next_id,
                loaded: system_time(),
                listing: Mutex::default(),
                operations: Mutex::new(operations),
                wake: Box::new(wake),
                index,
                kept: Kept::default(),
                elevate: OnceLock::new(),
                saved_path,
                saved: Mutex::new(saved_operations),
                writing: Mutex::new(()),
                closing: AtomicBool::new(false),
                closed: Condvar::new(),
                threads: Mutex::default(),
            }),
        };
        if !requests.is_empty() {
            let thread = Arc::clone(&queue.shared);
            queue.shared.spawn(move || {
                for (id, request) in requests {
                    thread.set_folder(id, &request);
                }
            });
        }
        queue
    }

    /// Starts preparing `request` on a queue thread and returns its id at
    /// once.
    pub fn prepare(&self, request: Request, settings: SpeedSettings) -> OperationId {
        let reserved = self.reserve_id();
        let id = reserved.id();
        self.prepare_reserved(reserved, request, settings);
        id
    }

    /// Accepts a command before asynchronous source intake. [`Queue::resolve`]
    /// completes that same operation; cancellation also covers this interval.
    pub fn accept(&self, request: Request, settings: SpeedSettings) -> OperationId {
        let reserved = self.reserve_id();
        let id = reserved.id();
        self.accept_reserved(reserved, request, settings);
        id
    }

    /// Allocates an id without taking the queue lock. The returned token must
    /// reach this queue through [`Queue::accept_reserved`] or
    /// [`Queue::prepare_reserved`], in the command's original order.
    pub fn reserve_id(&self) -> ReservedId {
        #[allow(deprecated, reason = "try_update requires Rust 1.95; MSRV is 1.94")]
        let id = self
            .shared
            .next_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .expect("operation ids cannot wrap");
        ReservedId(OperationId(id))
    }

    pub fn prepare_reserved(
        &self,
        reserved: ReservedId,
        request: Request,
        settings: SpeedSettings,
    ) {
        let id = reserved.id();
        self.accept_reserved(reserved, request, settings);
        Shared::prepare(&self.shared, id);
    }

    /// Starts an explicitly chosen Sync or Mirror without a preview. The
    /// destination follows Copy's folder/new-name rules. All Mirror safeguards
    /// still run.
    pub fn synchronize_reserved(
        &self,
        reserved: ReservedId,
        source: PathBuf,
        destination: crate::Destination,
        mirror: bool,
        settings: SpeedSettings,
    ) {
        let id = reserved.id();
        let request = Request::Synchronize {
            source,
            destination: destination.path(),
            mirror,
        };
        self.accept_reserved(reserved, request, settings);
        if let Some(operation) = self.shared.lock().by_id.get_mut(&id) {
            operation.synchronize = Some(Started::At(destination));
        }
        Shared::prepare(&self.shared, id);
    }

    pub fn accept_reserved(&self, reserved: ReservedId, request: Request, settings: SpeedSettings) {
        let id = reserved.id();
        {
            let mut operations = self.shared.lock();
            let operation = Tracked::new(Arc::new(request), settings, Phase::Receiving);
            let old = operations.by_id.insert(id, operation);
            assert!(
                old.is_none(),
                "a reserved id is inserted once into its queue"
            );
        }
        (self.shared.wake)();
    }

    /// Edit: holds an operation that has not started, until
    /// [`Queue::resolve`] saves its new request or [`Queue::end_edit`] keeps
    /// the old one. The hold is apart from the person's Pause. The operation
    /// keeps its place but no device, so what stands behind it goes on, and so
    /// does a transfer that it displaced.
    pub fn edit(&self, id: OperationId) -> Result<(), NotEditable> {
        let mut blocked = None;
        let turn = {
            let mut operations = self.shared.lock();
            let operation = operations.by_id.get_mut(&id).ok_or(NotEditable)?;
            if !operation.is_editable() {
                return Err(NotEditable);
            }
            operation.editing = true;
            if matches!(operation.phase, Phase::Preparing) {
                // The stopped prepare keeps the old flag and changes nothing.
                std::mem::take(&mut operation.cancel).store(true, Ordering::Relaxed);
                blocked = Some(std::mem::take(&mut operation.io));
            }
            operations.priorities.retain(|priority| priority.id != id);
            self.shared.schedule(&mut operations)
        };
        // As in a cancel, the lock and the caller do not wait for a drive
        // whose driver cannot cancel a call.
        if let Some(threads) = blocked {
            self.shared.spawn(move || threads.cancel());
        }
        self.shared.start(turn);
        (self.shared.wake)();
        Ok(())
    }

    /// Cancel in the Edit dialog: ends the hold of [`Queue::edit`], and the
    /// operation is as it was before.
    pub fn end_edit(&self, id: OperationId) {
        let (turn, prepares) = {
            let mut operations = self.shared.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            if !std::mem::take(&mut operation.editing) {
                return;
            }
            let prepares = matches!(operation.phase, Phase::Preparing);
            (self.shared.schedule(&mut operations), prepares)
        };
        if prepares {
            Shared::prepare(&self.shared, id);
        }
        self.shared.start(turn);
        (self.shared.wake)();
    }

    /// Gives an accepted operation its request and prepares it. For one in
    /// intake that is what it was accepted for, with the policy it was
    /// accepted with. For one under [`Queue::edit`] it is Save: the request
    /// replaces the old one whole, the operation keeps its place and its
    /// Pause, and once it was submitted it needs no other submit. Returns
    /// whether the operation still wanted it.
    pub fn resolve(&self, id: OperationId, mut request: Request) -> bool {
        let replaced = {
            let mut operations = self.shared.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return false;
            };
            let edited = operation.editing;
            let wanted = if edited {
                operation.is_editable()
                    && std::mem::discriminant(&*operation.request)
                        == std::mem::discriminant(&request)
            } else {
                matches!(operation.phase, Phase::Receiving)
            };
            if !wanted {
                return false;
            }
            if let Some(accepted) = operation.request.policy() {
                match &mut request {
                    Request::Copy { policy, .. } | Request::Move { policy, .. } => {
                        if !edited {
                            *policy = accepted;
                        }
                    }
                    Request::Delete { .. }
                    | Request::NewFolder { .. }
                    | Request::Synchronize { .. }
                    | Request::Rename { .. } => return false,
                }
            }
            operation.place = operation.order();
            operation.editing = false;
            operation.takes = false;
            (
                std::mem::replace(&mut operation.request, Arc::new(request)),
                std::mem::replace(&mut operation.phase, Phase::Preparing),
            )
        };
        Shared::prepare(&self.shared, id);
        // The replaced request and its work can hold 100,000 entries.
        self.shared.spawn(move || drop(replaced));
        true
    }

    /// Ends unavailable source intake without changing an already cancelled command.
    pub fn fail_intake(&self, id: OperationId) {
        {
            let mut operations = self.shared.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            if !matches!(operation.phase, Phase::Receiving) {
                return;
            }
            let end = End::Refused(Refusal::SourceUnavailable);
            let mut outcome = Outcome::ended(end);
            outcome.listed = outcome.end.list(entries(&operation.request));
            let outcome = Arc::new(outcome);
            self.shared.record(id, operation, &outcome);
            operation.phase = Phase::Ended(outcome);
        }
        self.shared.write_later();
        (self.shared.wake)();
    }

    /// Submits the prepared operation with its accepted policy.
    pub fn submit(&self, id: OperationId) -> Result<(), NotPrepared> {
        let turn = {
            let mut operations = self.shared.lock();
            let operation = operations.by_id.get_mut(&id).ok_or(NotPrepared)?;
            let Phase::Prepared(_) = operation.phase else {
                return Err(NotPrepared);
            };
            let Phase::Prepared(ready) = std::mem::replace(&mut operation.phase, Phase::Preparing)
            else {
                unreachable!("the phase was just matched");
            };
            self.shared.enqueue(&mut operations, id, *ready)
        };
        self.shared.start(turn);
        (self.shared.wake)();
        Ok(())
    }

    /// Commits the comparison retained on this id and reacquires its devices.
    pub fn synchronize(&self, id: OperationId) -> Result<(), NotCompared> {
        let turn = {
            let mut operations = self.shared.lock();
            self.shared.commit_comparison(&mut operations, id)?
        };
        self.shared.start(turn);
        (self.shared.wake)();
        Ok(())
    }

    /// Releases a potentially large preview on the queue's worker, including
    /// when cancellation already released the engine's reference.
    pub fn release_comparison(&self, comparison: Arc<crate::Comparison>) {
        self.shared.spawn(move || drop(comparison));
    }

    /// Cancels an operation. The window sees it ended from this call on:
    /// [`State::Ended`] with [`End::Cancelled`] and what it did until then.
    /// One that has not started ends at once; a running one stops within one
    /// `CopyFile2` chunk, or one delete and its retries, also while it is
    /// paused, and when its drive answers while it waits for one. Its whole
    /// end, with what failed, then takes the place of the first. Until then
    /// it keeps its files taken, and stays saved, because it can have an
    /// unfinished file. A file that a retry did not finish stays on the list
    /// of its operation. [`Queue::resume`] goes on with one that had started.
    pub fn cancel(&self, id: OperationId) {
        self.cancel_matching(|other, operation| {
            (other == id || operation.is_retry_of(id))
                && !matches!(operation.phase, Phase::Interrupted(_))
        });
    }

    /// [`Queue::cancel`] for a command that only takes waiting work out of the
    /// queue: it cancels `id` while it has not started. One that runs keeps
    /// running, because it can have started since the window last showed it
    /// waiting.
    pub fn withdraw(&self, id: OperationId) {
        self.cancel_matching(|other, operation| {
            (other == id || operation.is_retry_of(id)) && !operation.has_started()
        });
    }

    /// Cancels all accepted transfers in one transition, before any
    /// completion can admit another one. Independent deletes keep running.
    pub fn cancel_all(&self) {
        self.cancel_matching(|_, operation| {
            operation.request.is_transfer() && !matches!(operation.phase, Phase::Interrupted(_))
        });
    }

    fn cancel_matching(&self, matches: impl Fn(OperationId, &Tracked) -> bool) {
        let (turn, left, cancelled, blocked, renames) = {
            let mut operations = self.shared.lock();
            let mut left = Vec::new();
            let mut blocked = Vec::new();
            let mut cancelled = Vec::new();
            // The continued batch renames, which can have entries at
            // temporary names.
            let mut renames = HashMap::new();
            for (&id, operation) in &mut operations.by_id {
                if !matches(id, operation) {
                    continue;
                }
                if let Some(rest) = operation.rest.as_mut().filter(|rest| rest.wanted) {
                    rest.wanted = false;
                    continue;
                }
                if operation.ending
                    || operation.cancelled.is_some()
                    || matches!(operation.phase, Phase::Ended(_))
                {
                    continue;
                }
                operation.rest = operation.left();
                if operation.rest.is_some() {
                    operation.place = operation.order();
                    // It is that of the comparison, and nothing of it is done.
                    if matches!(operation.phase, Phase::Compared { .. }) {
                        operation.total = None;
                    }
                }
                operation.removed =
                    !operation.has_started() || matches!(operation.phase, Phase::Interrupted(_));
                operation.cancel.store(true, Ordering::Relaxed);
                if operation.continuing.is_some()
                    && matches!(*operation.request, Request::Rename { .. })
                {
                    renames.insert(id, Arc::clone(&operation.request));
                }
                operation.cancelled = Some(Arc::new(operation.cut_short()));
                blocked.push(Arc::clone(&operation.io));
                // Before its next run starts it ends as a whole, with what the
                // run before did.
                if let Phase::Queued(run) = &mut operation.phase
                    && (run.started.is_some() || operation.earlier.is_none())
                {
                    for (index, part) in run.parts.iter_mut().enumerate() {
                        part.pause.wake();
                        if !matches!(part.state, PartState::Ready(_) | PartState::Waiting) {
                            continue;
                        }
                        let state = std::mem::replace(&mut part.state, PartState::Settling);
                        // The thread of a waiting part cleans up and ends it.
                        if let PartState::Ready(start) = state {
                            cancelled.push(Admitted {
                                id: TransferId {
                                    operation: id,
                                    index,
                                },
                                start,
                                pause: Arc::clone(&part.pause),
                                completion: Arc::clone(&run.completion),
                            });
                        }
                    }
                } else {
                    left.push((
                        id,
                        std::mem::replace(&mut operation.phase, Phase::Cancelling),
                        operation.earlier.take(),
                    ));
                }
            }
            let turn = self.shared.schedule(&mut operations);
            (turn, left, cancelled, blocked, renames)
        };
        // Some drivers cannot cancel a call, and Windows then returns only when
        // the drive answers. The lock, the caller and the other operations do
        // not wait for that. Each operation is cancelled once: a second time
        // would end the calls that clean up after the first.
        for threads in blocked {
            self.shared.spawn(move || threads.cancel());
        }
        let shared = Arc::clone(&self.shared);
        self.shared.spawn(move || {
            // A dismissed batch rename gives its entries at temporary names
            // their old names back before its saved entry goes. So does one
            // that is cancelled after Continue, before its batch ran.
            let restore = |id: OperationId| match renames.get(&id).map(|request| &**request) {
                Some(Request::Rename { entries, .. }) => {
                    crate::renames::windows::restore_temporaries(entries)
                }
                _ => Vec::new(),
            };
            let mut outcomes = Vec::new();
            for (id, phase, earlier) in left {
                let mut finished = Finished::new(id, Outcome::ended(End::Cancelled));
                match phase {
                    Phase::Interrupted(Restored {
                        request: Request::Rename { entries, .. },
                        ..
                    }) => {
                        finished.outcome.listed =
                            crate::renames::windows::restore_temporaries(&entries);
                    }
                    Phase::Interrupted(restored) => finished.cut = restored.started,
                    Phase::Away(away) => finished.cut = away.started,
                    _ => finished.outcome.listed = restore(id),
                }
                if let Some(Earlier { outcome, reached }) = earlier {
                    let mut outcome = Arc::unwrap_or_clone(outcome);
                    outcome.listed.append(&mut finished.outcome.listed);
                    finished.outcome = Outcome {
                        end: End::Cancelled,
                        succeeded: false,
                        ..outcome
                    };
                    finished.reached = reached;
                }
                outcomes.push(finished);
            }
            shared.end(outcomes);
            for part in cancelled {
                drop(part.start);
                let mut done = Done::ended(End::Cancelled);
                done.outcome.listed = restore(part.id.operation);
                shared.finish_part(part.id, done, part.completion);
            }
            shared.retake();
            (shared.wake)();
        });
        self.shared.start(turn);
        (self.shared.wake)();
    }

    /// Gives the taken entries of an ended operation back, once no list of
    /// the window keeps it. The operation stays until [`Queue::remove`], or
    /// until [`Queue::clear`] takes the last entry off its list. One that was
    /// cancelled before it started, a new folder and an ended retry
    /// ([`Retrying::id`]), whose operation lists what failed in it, leave the
    /// queue at once.
    pub fn release(&self, id: OperationId) {
        let removed = self.shared.lock().release(id);
        Shared::retake_later(&self.shared, removed);
    }

    /// Whether the threads of the operation `id` have ended. A cancelled
    /// one shows as ended before.
    #[cfg(test)]
    pub(crate) fn has_ended(&self, id: OperationId) -> bool {
        (self.shared.lock().by_id.get(&id))
            .is_none_or(|operation| matches!(operation.phase, Phase::Ended(_)))
    }

    /// Runs the entries of `entries` again that the ended operation `id`
    /// lists and [`Request::can_retry`] accepts, each into the folder and
    /// under the name where it was to go. One that an unfinished retry has
    /// already is left out. They stay listed until the retry ends and did
    /// them. The retry shows in [`Operation::retries`], goes before every copy
    /// that uses its disks, and waits while an earlier one of this operation
    /// runs. Returns its id, or `None` when nothing can run. As
    /// [`Queue::clear`] does, it reads the whole list, so it is not for the
    /// window's thread.
    pub fn retry(
        &self,
        id: OperationId,
        entries: &HashSet<Listed>,
        how: Retry,
    ) -> Option<OperationId> {
        self.start_retry(id, entries, (how, false))
    }

    /// [`Queue::retry`] as [`Retry::Again`] of the entries of `entries` that
    /// Windows denied ([`Request::needs_administrator`]), in a second process
    /// for which Windows asks the person once. When the person refuses, they
    /// stay listed as they were. The caller presses this before an ordinary
    /// retry of the same entries, which then leaves these out.
    pub fn retry_as_administrator(
        &self,
        id: OperationId,
        entries: &HashSet<Listed>,
    ) -> Option<OperationId> {
        self.start_retry(id, entries, (Retry::Again, true))
    }

    /// How the queue starts this program as administrator. Without it no
    /// retry runs so.
    pub fn elevate_with(&self, elevate: Box<Elevate>) {
        let _ = self.shared.elevate.set(elevate);
    }

    fn start_retry(
        &self,
        id: OperationId,
        entries: &HashSet<Listed>,
        (how, as_administrator): (Retry, bool),
    ) -> Option<OperationId> {
        let (retry, next) = {
            let _listing = self.shared.listing();
            let (outcome, request, settings, held) = {
                let operations = self.shared.lock();
                let operation = operations.by_id.get(&id)?;
                let Phase::Ended(outcome) = &operation.phase else {
                    return None;
                };
                if operation.retry.is_some() {
                    return None;
                }
                (
                    Arc::clone(outcome),
                    Arc::clone(&operation.request),
                    operation.settings,
                    operations.held(id),
                )
            };
            let mut files = again::chosen(&request, &outcome.listed, (entries, how), &held);
            if as_administrator {
                administrator::keep_denied(&request, &mut files);
            }
            if files.is_empty() {
                return None;
            }
            let asked = again::request(&request, &files, how)?;
            let rerun = Rerun {
                as_administrator,
                ..Rerun::new(id, (files, how), &request, &outcome.listed)
            };
            let mut operation = Tracked::new(Arc::new(asked), settings, Phase::Behind(None));
            operation.retry = Some(Arc::new(rerun));
            let ReservedId(retry) = self.reserve_id();
            let mut operations = self.shared.lock();
            // Continue can have come since, and does these files itself.
            if !matches!(operations.by_id.get(&id)?.phase, Phase::Ended(_)) {
                return None;
            }
            operations.by_id.insert(retry, operation);
            (retry, operations.advance(id))
        };
        Shared::go_on(&self.shared, next);
        (self.shared.wake)();
        Some(retry)
    }

    /// Takes `entries` off the list of an ended operation, for good: its
    /// report is written again without them. One that an unfinished retry
    /// has stays, because the retry decides about it. The operation stays too,
    /// until [`Self::remove`].
    pub fn clear(&self, id: OperationId, entries: &HashSet<Listed>) {
        self.keep_listed(id, |entry| !entries.contains(entry));
    }

    /// Takes an ended operation out of the queue with its whole list, once the
    /// window has released it. One whose threads still end after a cancel goes
    /// too, and comes back if they list something.
    pub fn remove(&self, id: OperationId) {
        {
            let mut operations = self.shared.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            let is_ended = matches!(operation.phase, Phase::Ended(_))
                || (operation.cancelled.is_some() && !operation.is_wanted());
            if !is_ended || operation.retry.is_some() {
                return;
            }
            operation.removed = true;
        }
        self.keep_listed(id, |_| false);
    }

    fn keep_listed(&self, id: OperationId, keep: impl Fn(&Listed) -> bool) {
        let relisted = self.shared.relist(id, |ended, held| {
            ended.keeping(|entry| keep(entry) || held.holds(&entry.path))
        });
        if relisted {
            let removed = self.shared.lock().remove_done(id);
            drop(removed);
            self.shared.write_later();
        }
        (self.shared.wake)();
    }

    /// Continue: prepares and submits an operation again that was interrupted
    /// or that the person cancelled after it started, with the settings and
    /// the choice it ran with. While the threads of a cancelled one still end,
    /// it waits for them. A transfer that kept its place goes on before what
    /// stands behind it ([`Queue::set_paused`]). A file already at its final
    /// name, or for Keep both at one of its numbered names, with the
    /// source's size and last write time is done; one there that has the
    /// mark of an unfinished copy, or the source's size or none and a last
    /// write time since the operation first ran, is the copy that did not
    /// end (`conflicts::classify`). A delete leaves what came since it first
    /// ran. Of an ended operation it continues the interrupted retries.
    pub fn resume(&self, id: OperationId) -> Result<(), NotInterrupted> {
        let mut next = Vec::new();
        {
            let mut operations = self.shared.lock();
            let interrupted = operations.interrupted(id);
            if interrupted.is_empty() {
                if !operations.can_continue(id) {
                    return Err(NotInterrupted);
                }
                let operation = operations.by_id.get_mut(&id).ok_or(NotInterrupted)?;
                operation.paused = false;
                if matches!(operation.phase, Phase::Ended(_)) {
                    operation.go_again();
                    next.push((id, Step::Prepare(None)));
                } else if let Some(rest) = &mut operation.rest {
                    rest.wanted = true;
                    operation.removed = false;
                }
                operations.put_back(id);
            }
            for id in interrupted {
                let Some(operation) = operations.by_id.get_mut(&id) else {
                    continue;
                };
                let Phase::Interrupted(restored) = &operation.phase else {
                    continue;
                };
                let ended = Some(self.shared.loaded);
                operation.continuing = Some(run_again(&restored.request, restored.started, ended));
                operation.synchronize = restored.committed.then_some(Started::Again);
                match operation.retry.as_ref().map(|retry| retry.parent) {
                    Some(parent) => {
                        operation.phase = Phase::Behind(None);
                        next.extend(operations.advance(parent));
                    }
                    None => {
                        operation.phase = Phase::Preparing;
                        next.push((id, Step::Prepare(None)));
                    }
                }
            }
        }
        Shared::go_on(&self.shared, next);
        (self.shared.wake)();
        Ok(())
    }

    /// Dismiss: removes an interrupted operation and its saved entry. The
    /// files of an interrupted retry stay on the list of its operation.
    pub fn dismiss(&self, id: OperationId) -> Result<(), NotInterrupted> {
        let interrupted = self.shared.lock().interrupted(id);
        if interrupted.is_empty() {
            return Err(NotInterrupted);
        }
        self.cancel_matching(|other, operation| {
            interrupted.contains(&other) && matches!(operation.phase, Phase::Interrupted(_))
        });
        Ok(())
    }

    /// Every operation: running priority work first, then other running
    /// work in start order, waiting work in run order, and prepared work. An
    /// ended operation stands where its first unfinished retry does, which
    /// waits before all other work.
    pub fn operations(&self) -> Vec<Operation> {
        let mut listed = rows(&self.shared.lock());
        listed.sort_unstable_by_key(|&(place, _)| place);
        listed.into_iter().map(|(_, operation)| operation).collect()
    }

    /// The operation `id`; `None` for a retry, which its operation shows.
    pub fn operation(&self, id: OperationId) -> Option<Operation> {
        let mut rows = rows(&self.shared.lock()).into_iter();
        rows.find_map(|(_, operation)| (operation.id == id).then_some(operation))
    }

    /// Pause releases each transfer's grant only after its backend is quiet.
    /// Resume requests admission before any worker can change files again. One
    /// that had started gets its disks back: the transfers that stand behind it
    /// in the run order and run now make room, and go on after it.
    pub fn set_paused(&self, id: OperationId, paused: bool) {
        let turn = {
            let mut operations = self.shared.lock();
            let mut resumed = Vec::new();
            for (&other, operation) in &mut operations.by_id {
                if other != id && !operation.is_retry_of(id) {
                    continue;
                }
                match &operation.phase {
                    Phase::Away(_) | Phase::Behind(_) | Phase::Asking | Phase::Queued(_) => {}
                    Phase::Preparing
                        if operation.place.is_some()
                            || operation.retry.is_some()
                            || operation.continuing.is_some() => {}
                    _ => continue,
                }
                if operation.paused && !paused && !operation.is_cancelled() {
                    resumed.push(other);
                }
                operation.paused = paused;
            }
            for id in resumed {
                operations.put_back(id);
            }
            self.shared.schedule(&mut operations)
        };
        self.shared.start(turn);
        (self.shared.wake)();
    }

    /// Takes what an earlier session knew of the drives. Call it before the
    /// first copy runs.
    pub fn know_drives(&self, known: KnownDrives) {
        self.shared.kept.set(known);
    }

    /// What is known of the drives, for the next session.
    pub fn known_drives(&self) -> KnownDrives {
        self.shared.kept.known()
    }

    /// How many files that are not large `disk` copies at once; `None` when no
    /// copy has used it since the queue was made.
    pub fn at_once(&self, disk: &Disk) -> Option<AtOnce> {
        self.shared.kept.of(disk)
    }

    /// Sets how many files that are not large `disk` copies at once, also in
    /// the copies that run.
    pub fn set_at_once(&self, disk: &Disk, files: Count) {
        self.shared.kept.choose(disk, files);
        (self.shared.wake)();
    }

    /// Lets the copy that runs on `disk`, or the next one, find the fastest
    /// number of files at once.
    pub fn detect_at_once(&self, disk: &Disk) {
        self.shared.kept.detect(disk);
        (self.shared.wake)();
    }

    /// What the dialog shows of the copy or move `request` before it is
    /// prepared, with an unticked entry among its sources like any other. It
    /// reads the selected entries and the destination from the disk and waits
    /// for gozlerd, so it never runs on the window's thread; it holds no lock
    /// of the queue meanwhile. `edited` is the operation under
    /// [`Queue::edit`], which has the room at its place in the queue. Once
    /// `cancel` is set it returns early, and what it returns is of no use.
    pub fn facts(
        &self,
        request: &Request,
        edited: Option<OperationId>,
        cancel: &Arc<AtomicBool>,
    ) -> Facts {
        let ahead = |volume: &[u16]| self.shared.lock().ahead(volume, edited);
        let (mut facts, paths) = facts(request, &*self.shared.index, &ahead, cancel);
        let operations = self.shared.lock();
        let rank = operations.place_of(edited);
        facts.follows = operations.preceding(edited, Some(rank), |_, part| {
            (part.paths.as_ref()).is_some_and(|earlier| earlier.meet(&paths))
        });
        facts
    }

    /// Moves waiting work in priority order. Passing executing work yields
    /// only transfers that share its devices; unrelated work continues.
    pub fn move_waiting(
        &self,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Result<(), OrderRefused> {
        let turn = {
            let mut operations = self.shared.lock();
            operations.move_waiting(id, before)?;
            self.shared.schedule(&mut operations)
        };
        self.shared.start(turn);
        (self.shared.wake)();
        Ok(())
    }

    /// Whether [`Queue::move_waiting`] would move `id`, without moving it.
    pub fn check_move(
        &self,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Result<(), OrderRefused> {
        let operations = self.shared.lock();
        if operations.priority(id, before)?.is_some() {
            Ok(())
        } else {
            operations.reordered(id, before).map(drop)
        }
    }

    /// The taken entries, which the window leaves out of its lists. Take
    /// it once per wake. It follows a change of the operations a moment
    /// later, with a wake of its own, so an operation can show as ended or
    /// be gone while its sources are still taken as before. An ended
    /// operation stays in it until [`Queue::release`].
    pub fn taken(&self) -> Arc<Taken> {
        Arc::clone(&self.shared.lock().taken)
    }

    /// Exit: stops every operation, a paused one too, so that Continue can
    /// finish it at the next start, and returns without waiting for them to
    /// stop; the window then ends the process without dropping the queue.
    /// `CopyFile2` deletes what it wrote when it is stopped, so a file the
    /// Windows engine is copying goes on until the process ends, which
    /// leaves it at its final name. An operation that the person cancelled
    /// before goes on with its cleanup, and stays saved until it ended.
    /// The caller keeps the process alive until the returned receiver reports
    /// that recovery state was written.
    pub fn close(&self) -> Receiver<std::io::Result<()>> {
        self.shared.closing.store(true, Ordering::Relaxed);
        for operation in self.shared.lock().by_id.values() {
            if !operation.is_cancelled() {
                // Before the cancel, which an engine would otherwise take for
                // the person's and delete its file.
                operation.closing.store(true, Ordering::Relaxed);
                operation.cancel.store(true, Ordering::Relaxed);
            }
            if let Phase::Queued(run) = &operation.phase {
                for part in &run.parts {
                    part.pause.yield_to_priority(false);
                    part.pause.wake();
                }
            }
        }
        self.shared.closed.notify_all();
        let shared = Arc::clone(&self.shared);
        let (done, finished) = mpsc::channel();
        self.shared.spawn(move || {
            let _ = done.send(shared.write_saved().all());
        });
        finished
    }
}

/// Stops every operation as [`Queue::close`] does, cancels the Windows calls
/// its threads wait in, and waits for each to end. A file the Windows engine
/// is copying is then finished, or lost where that cancel stops it.
impl Drop for Queue {
    fn drop(&mut self) {
        let _ = self.close();
        for operation in self.shared.lock().by_id.values() {
            operation.io.cancel();
        }
        loop {
            let thread = self
                .shared
                .threads
                .lock()
                .expect("no queue thread panics")
                .pop();
            match thread {
                Some(thread) => {
                    let _ = thread.join();
                }
                None => break,
            }
        }
    }
}

impl Scheduled {
    fn unfinished(&self) -> bool {
        self.parts.iter().any(|part| !part.is_done())
    }

    fn waiting(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part.state, PartState::Ready(_) | PartState::Waiting))
    }
}

impl Operations {
    /// [`Queue::release`]: the operations that leave. A cancelled one whose
    /// threads have not ended is released when they have.
    fn release(&mut self, id: OperationId) -> Vec<Tracked> {
        let Some(operation) = self.by_id.get_mut(&id) else {
            return Vec::new();
        };
        if !matches!(operation.phase, Phase::Ended(_)) {
            operation.released = operation.cancelled.is_some() && !operation.is_wanted();
            return Vec::new();
        }
        operation.takes = false;
        let parent = operation.retry.as_ref().map(|retry| retry.parent);
        [Some(id), parent]
            .into_iter()
            .flatten()
            .filter_map(|id| self.remove_done(id))
            .collect()
    }

    /// Removes the operation `id` when it ended, nothing keeps it
    /// ([`Tracked::leaves`]), it lists nothing, takes nothing and has no retry,
    /// which only its row shows.
    fn remove_done(&mut self, id: OperationId) -> Option<Tracked> {
        let operation = self.by_id.get(&id)?;
        let Phase::Ended(outcome) = &operation.phase else {
            return None;
        };
        if operation.takes
            || !operation.leaves()
            || operation.reports(outcome)
            || self.by_id.values().any(|other| other.is_retry_of(id))
        {
            return None;
        }
        self.by_id.remove(&id)
    }

    /// [`Operation::can_continue`]. Not while a retry of it is unfinished,
    /// because both would write the same files.
    fn can_continue(&self, id: OperationId) -> bool {
        self.by_id.get(&id).is_some_and(|operation| {
            matches!(operation.phase, Phase::Interrupted(_))
                || (operation.has_rest()
                    && !(self.by_id.values()).any(|other| {
                        other.is_retry_of(id) && !matches!(other.phase, Phase::Ended(_))
                    }))
        })
    }

    /// The unfinished retries of `parent`.
    fn held(&self, parent: OperationId) -> Vec<Arc<Rerun>> {
        (self.by_id.values())
            .filter(|operation| !matches!(operation.phase, Phase::Ended(_)))
            .filter_map(|operation| operation.retry.as_ref())
            .filter(|retry| retry.parent == parent)
            .cloned()
            .collect()
    }

    /// Lets the first retry of `parent` that waits behind another one go,
    /// unless one is at work, and the first that has to ask the person, unless
    /// one asks. The caller takes their steps ([`Shared::go_on`]).
    fn advance(&mut self, parent: OperationId) -> Vec<(OperationId, Step)> {
        let (mut works, mut asks) = (false, false);
        for operation in (self.by_id.values()).filter(|operation| operation.is_retry_of(parent)) {
            match operation.phase {
                Phase::Behind(_) | Phase::Interrupted(_) | Phase::Ended(_) => {}
                Phase::Asking => asks = true,
                _ => works = true,
            }
        }
        let mut next = Vec::new();
        for (&id, operation) in &mut self.by_id {
            let Some(retry) = operation
                .retry
                .as_ref()
                .filter(|retry| retry.parent == parent)
            else {
                continue;
            };
            let Phase::Behind(session) = &mut operation.phase else {
                continue;
            };
            if retry.as_administrator && session.is_none() {
                if !std::mem::replace(&mut asks, true) {
                    operation.phase = Phase::Asking;
                    next.push((id, Step::Ask));
                }
            } else if !std::mem::replace(&mut works, true) {
                let session = session.take();
                operation.phase = Phase::Preparing;
                next.push((id, Step::Prepare(session)));
            }
        }
        next
    }

    /// The operation `id` or its retries, those of them that are
    /// interrupted.
    fn interrupted(&self, id: OperationId) -> Vec<OperationId> {
        (self.by_id.iter())
            .filter(|&(&other, operation)| {
                (other == id || operation.is_retry_of(id))
                    && matches!(operation.phase, Phase::Interrupted(_))
            })
            .map(|(&other, _)| other)
            .collect()
    }

    /// The operation whose row shows `id`.
    fn shown_by(&self, id: OperationId) -> OperationId {
        let retry = self.by_id.get(&id).and_then(|found| found.retry.as_ref());
        retry.map_or(id, |retry| retry.parent)
    }

    /// Whether the clock has something to look at.
    fn watches(&self) -> bool {
        self.by_id.values().any(|operation| match &operation.phase {
            Phase::Away(_) => true,
            Phase::Queued(run) => run.parts.iter().any(Part::is_watched),
            _ => false,
        })
    }

    /// Finds the transfers that stand still at `now`, takes the devices from
    /// them that others can use, and finds the locations to try again.
    fn look(&mut self, now: Instant) -> Look {
        let mut look = Look::default();
        for (&id, operation) in &mut self.by_id {
            match &mut operation.phase {
                Phase::Queued(run) => {
                    let cancelled = operation.cancelled.is_some();
                    for part in &mut run.parts {
                        part.look(&operation.io, now, &mut look, cancelled);
                    }
                    let measured = &mut operation.measured;
                    if let Some(claim) = &operation.claim
                        && run.started.is_none()
                        && !measured.reading
                        && (measured.at)
                            .is_none_or(|at| now.saturating_duration_since(at) >= MEASURE)
                    {
                        measured.reading = true;
                        let io = Arc::clone(&operation.io);
                        look.waiting.push((id, io, claim.folder.clone()));
                    }
                }
                Phase::Away(away) => {
                    // A first try that does not return must not hide them.
                    if !away.named && now.saturating_duration_since(away.since) >= STILL {
                        away.named = true;
                        look.changed = true;
                    }
                    if !operation.paused && away.is_due(now) {
                        away.tried = now;
                        for missed in away.missed.iter_mut().filter(|missed| !missed.trying) {
                            missed.trying = true;
                            look.away.push(Try {
                                id,
                                io: Arc::clone(&operation.io),
                                location: missed.location.clone(),
                                since: away.since,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        look
    }

    /// Every transfer of the operations that are queued or run.
    fn transfers(&self) -> impl Iterator<Item = (TransferId, &Tracked, &Part)> {
        (self.by_id.iter())
            .filter_map(|(&operation, tracked)| match &tracked.phase {
                Phase::Queued(run) => Some((operation, tracked, run)),
                _ => None,
            })
            .flat_map(|(operation, tracked, run)| {
                (run.parts.iter().enumerate())
                    .map(move |(index, part)| (TransferId { operation, index }, tracked, part))
            })
    }

    /// The rank of the waiting transfer `part` of `operation`, which is `id`.
    fn rank(&self, id: OperationId, operation: &Tracked, part: &Part) -> Option<Rank> {
        let rank = operation.rank(id)?;
        let Rank::Queued(order) = rank else {
            return Some(rank);
        };
        let first = (self.priorities.iter().rev()).position(|first| first.id == id);
        Some(match first {
            Some(place) => Rank::First(place),
            None if part.displaced => Rank::Displaced(order),
            None => rank,
        })
    }

    /// Who has which disk, and the operations that each transfer that may run
    /// waits for, each once; none when it can start now.
    fn admission(&self) -> (Grants<'_>, Vec<(TransferId, Vec<OperationId>)>) {
        let mut grants = Grants::default();
        let mut waiting = Vec::new();
        for (id, operation, part) in self.transfers() {
            // Cancelled work cleans up also while it is paused, and waits for
            // no device.
            let stopped = operation.paused && !operation.is_cancelled();
            match &part.state {
                PartState::Admitted => {
                    let stand = match (&operation.retry, stopped) {
                        (None, _) => Stand::Yields,
                        (Some(_), false) => Stand::First,
                        (Some(_), true) => Stand::Stays,
                    };
                    grants.run(id, &part.plan, stand);
                }
                PartState::Still(kept) => grants.run(id, kept, Stand::Stays),
                PartState::Ready(_) | PartState::Waiting => {
                    if !(stopped || operation.editing) {
                        let rank = self.rank(id.operation, operation, part);
                        waiting.push((rank, id, operation, part));
                    }
                }
                PartState::Settling | PartState::Ending | PartState::Ended => {}
            }
        }
        waiting.sort_unstable_by_key(|&(rank, id, ..)| (rank, id));
        let yielding = self.yielding();
        let mut decided = Vec::new();
        for (rank, id, operation, part) in waiting {
            if operation.retry.is_some() {
                decided.push((id, grants.retry(id, &part.plan)));
                continue;
            }
            let returns = matches!(rank, Some(Rank::First(_) | Rank::Displaced(_)));
            // One that had its turn keeps its disks while a retry has them.
            // One that the person put first keeps them too while those that
            // have them make room for it: a later copy that fits beside one
            // of them would start in its place.
            let is_first = matches!(rank, Some(Rank::First(_)));
            let waits_for_retry = returns && grants.displaces(&part.plan);
            let keeps = waits_for_retry || (is_first && grants.yields(&part.plan));
            // What Run first displaced asks for nothing until the operation
            // that is first ends. It is here only to keep its disks while a
            // retry has stopped it too.
            let mut first: Vec<OperationId> = (yielding.iter())
                .filter(|&&(other, _)| other == id)
                .map(|&(_, operation)| operation)
                .collect();
            // Most operations meet no other, and `preceding` ranks every
            // operation of the queue before it asks.
            if !part.has_started() && !part.meets.is_empty() {
                let meets = |other, _: &Part| part.meets.contains(&other);
                for other in self.preceding(Some(id.operation), rank, meets) {
                    if !first.contains(&other) {
                        first.push(other);
                    }
                }
            }
            if first.is_empty() || waits_for_retry {
                decided.push((id, grants.copy(id, &part.plan, keeps)));
            } else {
                decided.push((id, first));
            }
        }
        (grants, decided)
    }

    /// Puts `id` first: the transfers `displaced` make room for it until it
    /// ends. The last press wins, so `id` makes room for none of the earlier
    /// ones any more: two that made room for each other would both wait for
    /// ever.
    fn put_first(&mut self, id: OperationId, displaced: Vec<TransferId>) {
        self.priorities.retain(|priority| priority.id != id);
        for priority in &mut self.priorities {
            (priority.displaced).retain(|transfer| transfer.operation != id);
        }
        self.priorities.push(Priority {
            id,
            displaced,
            returns: false,
        });
    }

    /// Resume or Continue of the transfer `id`: if it had started, it goes on
    /// before what stands behind it.
    fn put_back(&mut self, id: OperationId) {
        let returns = (self.by_id.get(&id)).is_some_and(|operation| {
            operation.request.is_transfer() && operation.retry.is_none() && operation.has_started()
        });
        if !returns {
            return;
        }
        let known = self.priorities.iter().position(|first| first.id == id);
        let displaced = known
            .map(|at| self.priorities.remove(at).displaced)
            .unwrap_or_default();
        self.priorities.push(Priority {
            id,
            displaced,
            returns,
        });
        self.displace(id);
    }

    /// Has the transfers make room for `id` that run on its disks and stand
    /// behind it in the run order, once after [`Operations::put_back`]. While
    /// it still prepares, `enqueue` does this, and what the person put first
    /// meanwhile stays before it. Without any, `id` keeps its place.
    fn displace(&mut self, id: OperationId) {
        let is_open = |first: &Priority| first.id == id && first.returns;
        let Some(at) = self.priorities.iter().position(is_open) else {
            return;
        };
        let operation = (self.by_id.get(&id)).filter(|operation| !operation.is_cancelled());
        let Some(Phase::Queued(run)) = operation.map(|operation| &operation.phase) else {
            return;
        };
        let (order, later) = (run.order, &self.priorities[at + 1..]);
        let behind: Vec<TransferId> = (self.transfers())
            .filter(|(transfer, operation, part)| {
                matches!(part.state, PartState::Admitted)
                    && operation.order() > Some(order)
                    && operation.request.is_transfer()
                    && operation.retry.is_none()
                    && !operation.is_cancelled()
                    && later.iter().all(|first| first.id != transfer.operation)
                    && (run.parts.iter())
                        .any(|own| !own.is_done() && own.plan.shares_disk(&part.plan))
            })
            .map(|(transfer, ..)| transfer)
            .collect();
        let mut own = self.priorities.remove(at);
        own.returns = false;
        (own.displaced).retain(|transfer| !behind.contains(transfer));
        own.displaced.extend(behind);
        if own.displaced.is_empty() {
            return;
        }
        // It makes room for none of those pressed before it, as in
        // `put_first`.
        for first in &mut self.priorities[..at] {
            (first.displaced).retain(|transfer| transfer.operation != id);
        }
        // Several that go on again keep their order, but it goes before all
        // that make room for it, or both would wait.
        let makes_room = |first: &Priority| {
            (own.displaced.iter()).any(|transfer| transfer.operation == first.id)
        };
        let stands_before = |first: &Priority| {
            (self.by_id.get(&first.id))
                .and_then(Tracked::order)
                .is_some_and(|other| other < order)
        };
        let earlier = &self.priorities[..at];
        let from = (earlier.iter().rposition(makes_room)).map_or(0, |last| last + 1);
        let at = (earlier[from..].iter().position(stands_before)).map_or(at, |found| from + found);
        self.priorities.insert(at, own);
    }

    /// The transfers that make room now for an operation that the person put
    /// first, each with that operation. One that is paused or being edited,
    /// or that waits for a disk that does not answer or for a transfer that
    /// makes no room for it, holds up nobody until it can go on.
    fn yielding(&self) -> Vec<(TransferId, OperationId)> {
        let goes_on = |first: &Priority| {
            self.transfers().any(|(transfer, operation, part)| {
                transfer.operation == first.id
                    && self.goes_on(operation, part)
                    && !self.is_held_up(first, part)
            })
        };
        (self.priorities.iter())
            .filter(|priority| goes_on(priority))
            .flat_map(|priority| {
                (priority.displaced.iter()).map(|&transfer| (transfer, priority.id))
            })
            .collect()
    }

    /// Whether the transfer `part` of the operation that is `first` waits for
    /// one that runs and makes no room for it, as one does that stands before
    /// it in the run order. A retry is over soon, so it does not count.
    fn is_held_up(&self, first: &Priority, part: &Part) -> bool {
        !matches!(part.state, PartState::Admitted)
            && self.transfers().any(|(id, operation, other)| {
                matches!(other.state, PartState::Admitted)
                    && id.operation != first.id
                    && operation.retry.is_none()
                    && !operation.is_cancelled()
                    && !first.displaced.contains(&id)
                    && part.plan.shares_disk(&other.plan)
            })
    }

    /// Whether the transfer `part` of `operation` runs, or can when its turn
    /// comes.
    fn goes_on(&self, operation: &Tracked, part: &Part) -> bool {
        let is_silent = || {
            self.transfers().any(|(_, _, other)| {
                matches!(&other.state, PartState::Still(kept) if part.plan.shares_disk(kept))
            })
        };
        !(operation.paused || operation.editing)
            && match &part.state {
                PartState::Admitted => true,
                PartState::Ready(_) | PartState::Waiting => !is_silent(),
                _ => false,
            }
    }

    /// Those of the queued operations with a part that goes before a part of
    /// the operation `id` of `rank`, which has not started, because its files
    /// `meet` those of that part ([`Paths::meet`]). A part that started goes
    /// before it whatever its rank, except when the person put `id` first: it
    /// can be making room for it. One that cannot go on holds it up no more
    /// than on a disk.
    fn preceding(
        &self,
        id: Option<OperationId>,
        rank: Option<Rank>,
        meet: impl Fn(TransferId, &Part) -> bool,
    ) -> Vec<OperationId> {
        let is_first = matches!(rank, Some(Rank::First(_)));
        let precedes = |other: OperationId, operation: &Tracked| {
            let Phase::Queued(run) = &operation.phase else {
                return false;
            };
            Some(other) != id
                && run.parts.iter().enumerate().any(|(index, part)| {
                    let started = part.has_started() && !is_first;
                    let transfer = TransferId {
                        operation: other,
                        index,
                    };
                    (started || self.rank(other, operation, part) < rank)
                        && meet(transfer, part)
                        && self.goes_on(operation, part)
                })
        };
        (self.by_id.iter())
            .filter(|&(&other, operation)| precedes(other, operation))
            .map(|(&other, _)| other)
            .collect()
    }

    /// Compares `paths`, the files of each part of `id`, which enters the queue,
    /// with those of every queued part, and returns the parts that each meets.
    /// Those note the part of `id` too, because a retry, a new order or an edit
    /// can put either of the two first. What they noted of `id` when it was in
    /// the queue before is dropped, because its files can be others now.
    fn meet(&mut self, id: OperationId, paths: &[Option<Arc<Paths>>]) -> Vec<Vec<TransferId>> {
        let mut meets = vec![Vec::new(); paths.len()];
        for (&other, operation) in &mut self.by_id {
            let Phase::Queued(run) = &mut operation.phase else {
                continue;
            };
            for (at, theirs) in run.parts.iter_mut().enumerate() {
                theirs.meets.retain(|met| met.operation != id);
                for (index, own) in paths.iter().enumerate() {
                    if let (Some(their_paths), Some(own)) = (&theirs.paths, own)
                        && their_paths.meet(own)
                    {
                        theirs.meets.push(TransferId {
                            operation: id,
                            index,
                        });
                        meets[index].push(TransferId {
                            operation: other,
                            index: at,
                        });
                    }
                }
            }
        }
        meets
    }

    /// The files that the unfinished parts of the operations in the queue use,
    /// other than `id`.
    fn used(&self, id: OperationId) -> Vec<(OperationId, Arc<Paths>)> {
        (self.transfers())
            .filter(|(transfer, _, part)| transfer.operation != id && !part.is_done())
            .filter_map(|(transfer, _, part)| {
                Some((transfer.operation, Arc::clone(part.paths.as_ref()?)))
            })
            .collect()
    }

    /// Closes the gate of each transfer that has to stop: those of
    /// `displaced`, which make room for a retry, those that make room for the
    /// operation that is first, and paused ones. It opens the others, and
    /// those of cancelled operations, whose cleanup only deletes. It returns
    /// those that stop and still have their devices.
    fn set_gates(&mut self, displaced: &[TransferId]) -> Vec<(TransferId, Arc<Pause>)> {
        let yielding = self.yielding();
        let mut closing = Vec::new();
        for (&operation, tracked) in &mut self.by_id {
            let (paused, cancelled) = (tracked.paused, tracked.is_cancelled());
            let Phase::Queued(run) = &mut tracked.phase else {
                continue;
            };
            for (index, part) in run.parts.iter_mut().enumerate() {
                let id = TransferId { operation, index };
                let makes_room = displaced.contains(&id);
                if matches!(part.state, PartState::Admitted) {
                    part.displaced = makes_room;
                }
                let stops = paused
                    || makes_room
                    || yielding.iter().any(|&(other, _)| other == id)
                    || matches!(part.state, PartState::Waiting | PartState::Still(_));
                let closed = stops && !cancelled;
                part.pause.set(paused);
                part.pause.yield_to_priority(closed);
                if closed && matches!(part.state, PartState::Admitted | PartState::Still(_)) {
                    closing.push((id, Arc::clone(&part.pause)));
                }
            }
        }
        closing
    }

    /// The rank of the operation `id`, or that of a new one, which comes last.
    fn place_of(&self, id: Option<OperationId>) -> Rank {
        id.and_then(|id| self.by_id.get(&id)?.rank(id))
            .unwrap_or(Rank::Queued(u64::MAX))
    }

    /// The bytes that the operations before `id` will still write to
    /// `volume`. Before one that started are those that started earlier, so
    /// two that start together are not both refused for each other's room.
    /// Before one that waits are all that started, and those that go before
    /// it. Without an `id` in the queue, those of the whole queue.
    fn ahead(&self, volume: &[u16], id: Option<OperationId>) -> u64 {
        let own = id.and_then(|id| self.by_id.get(&id));
        let rank = self.place_of(id);
        let started = own.and_then(|operation| match &operation.phase {
            Phase::Queued(run) => run.started,
            _ => None,
        });
        (self.by_id.iter())
            .filter(|&(&other, operation)| {
                Some(other) != id
                    && !operation.is_cancelled()
                    && match &operation.phase {
                        Phase::Queued(run) => match (started, run.started) {
                            (Some(own), other) => other.is_some_and(|other| other < own),
                            (None, Some(_)) => true,
                            (None, None) => operation.rank(other) < Some(rank),
                        },
                        Phase::Away(_) => true,
                        _ => false,
                    }
            })
            .filter_map(|(_, operation)| {
                let claim = (operation.claim.as_ref()).filter(|claim| claim.volume == volume)?;
                Some(claim.still(operation.progress.gone()))
            })
            .fold(0, u64::saturating_add)
    }

    fn priority(
        &self,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Result<Option<Vec<TransferId>>, OrderRefused> {
        let Some(before) = before.and_then(|before| self.by_id.get(&before)) else {
            return Ok(None);
        };
        if !matches!(&before.phase, Phase::Queued(run) if run.started.is_some()) {
            return Ok(None);
        }
        let transfer = |operation: &Tracked| operation.request.is_transfer();
        let operation = self.by_id.get(&id).ok_or(OrderRefused::NotWaiting)?;
        let Phase::Queued(chosen) = &operation.phase else {
            return Err(OrderRefused::NotWaiting);
        };
        // A retry goes first without this. Under Edit an operation would stop
        // a transfer without starting itself.
        if !chosen.waiting()
            || operation.retry.is_some()
            || operation.editing
            || !transfer(operation)
            || !transfer(before)
        {
            return Err(OrderRefused::NotWaiting);
        }
        let mut displaced = Vec::new();
        for (&other, operation) in &self.by_id {
            if other == id || operation.retry.is_some() || !transfer(operation) {
                continue;
            }
            if let Phase::Queued(run) = &operation.phase {
                for (index, part) in run.parts.iter().enumerate() {
                    if matches!(part.state, PartState::Admitted | PartState::Waiting)
                        && chosen
                            .parts
                            .iter()
                            .any(|chosen| !chosen.is_done() && chosen.plan.shares_disk(&part.plan))
                    {
                        displaced.push(TransferId {
                            operation: other,
                            index,
                        });
                    }
                }
            }
        }
        Ok(Some(displaced))
    }

    /// [`Queue::move_waiting`] without the schedule. The waiting operations
    /// exchange the places that they have, because a running one keeps its
    /// own for when it has to wait, and must then still go before those that
    /// came after it.
    fn move_waiting(
        &mut self,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Result<(), OrderRefused> {
        let displaced = self.priority(id, before)?;
        let waiting = self.waiting();
        let before = if displaced.is_some() {
            waiting.first().copied()
        } else {
            before
        };
        let reordered = self.reordered(id, before)?;
        let places: Vec<u64> = (waiting.iter())
            .filter_map(|id| self.by_id[id].order())
            .collect();
        for (id, place) in reordered.into_iter().zip(places) {
            let operation = self.by_id.get_mut(&id).expect("listed as waiting");
            match &mut operation.phase {
                Phase::Queued(run) => run.order = place,
                _ => operation.place = Some(place),
            }
        }
        if let Some(displaced) = displaced {
            self.put_first(id, displaced);
        }
        Ok(())
    }

    /// The operations that wait, in the run order. A retry has no place in
    /// it.
    fn waiting(&self) -> Vec<OperationId> {
        let mut waiting: Vec<_> = self
            .by_id
            .iter()
            .filter_map(|(&id, operation)| match &operation.phase {
                Phase::Queued(run) if !run.waiting() => None,
                _ if operation.retry.is_some() => None,
                _ => Some((operation.order()?, id)),
            })
            .collect();
        waiting.sort_unstable();
        waiting.into_iter().map(|(_, id)| id).collect()
    }

    fn reordered(
        &self,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Result<Vec<OperationId>, OrderRefused> {
        let mut order = self.waiting();
        let from = order
            .iter()
            .position(|&other| other == id)
            .ok_or(OrderRefused::NotWaiting)?;
        if before == Some(id) {
            return Ok(order);
        }
        order.remove(from);
        let to = match before {
            Some(before) => order
                .iter()
                .position(|&id| id == before)
                .ok_or(OrderRefused::NotWaiting)?,
            None => order.len(),
        };
        order.insert(to, id);
        Ok(order)
    }
}

impl Part {
    /// Whether it ran, and so can have changed files.
    fn has_started(&self) -> bool {
        !matches!(self.state, PartState::Ready(_))
    }

    /// Whether it needs its devices no more.
    fn is_done(&self) -> bool {
        matches!(self.state, PartState::Ending | PartState::Ended)
    }

    /// Which plan it uses or waits for now; `None` when it is done.
    fn uses(&self, cancelled: bool) -> Option<(&Plan, Hold)> {
        match &self.state {
            PartState::Ready(_) | PartState::Waiting => Some((&self.plan, Hold::Awaited)),
            PartState::Admitted => {
                let stops = self.pause.is_paused() && !cancelled;
                Some((&self.plan, if stops { Hold::Awaited } else { Hold::Held }))
            }
            PartState::Still(kept) => Some((kept, Hold::Silent)),
            PartState::Settling | PartState::Ending | PartState::Ended => None,
        }
    }

    fn is_watched(&self) -> bool {
        !self.plan.locations.is_empty()
            && matches!(self.state, PartState::Admitted | PartState::Still(_))
    }

    /// `cancelled`: the person cancelled its operation.
    fn look(&mut self, io: &Arc<IoThreads>, now: Instant, look: &mut Look, cancelled: bool) {
        if !self.is_watched() {
            return;
        }
        if self.pause.beats() != self.watch.beats {
            self.watch = Watch::new(&self.pause, now);
            self.named = false;
            return;
        }
        let still = now.saturating_duration_since(self.watch.since);
        // A cancelled part only cleans up, and nobody waits for it. So it
        // keeps its turn on no disk that answers.
        let still = if cancelled { STUCK } else { still };
        if still < STILL {
            return;
        }
        if self.watch.opened.is_empty() {
            for location in self.plan.uses() {
                let opened = Arc::<AtomicBool>::default();
                self.watch.opened.push(Arc::clone(&opened));
                look.roots.push((Arc::clone(io), location.clone(), opened));
            }
            return;
        }
        let opened: Vec<bool> = (self.watch.opened.iter())
            .map(|opened| opened.load(Ordering::Relaxed))
            .collect();
        let Some(kept) = self.plan.kept(still, &opened) else {
            return;
        };
        if matches!(&self.state, PartState::Still(plan) if *plan == kept) {
            return;
        }
        self.named = !kept.locations.is_empty();
        self.state = PartState::Still(kept);
        look.changed = true;
    }
}

/// How an operation that `started` then runs again after it was cut before
/// `ended` ([`Run::Continue`]). A
/// synchronization finds what is left to copy as its first run does.
fn run_again(request: &Request, started: Option<i64>, ended: Option<i64>) -> Rule {
    Rule {
        choice: request.policy(),
        run: if matches!(request, Request::Synchronize { .. }) {
            Run::First { started: None }
        } else {
            Run::Continue { started, ended }
        },
    }
}

impl Tracked {
    fn new(request: Arc<Request>, settings: SpeedSettings, phase: Phase) -> Tracked {
        Tracked {
            request,
            folder: SourcesFolder::Pending,
            settings,
            phase,
            cancel: Arc::default(),
            closing: Arc::default(),
            paused: false,
            editing: false,
            place: None,
            earlier: None,
            progress: Arc::default(),
            io: Arc::default(),
            continuing: None,
            synchronize: None,
            takes: false,
            ending: false,
            restored: false,
            retry: None,
            retried: None,
            total: None,
            renames: false,
            claim: None,
            counting: None,
            measured: Measured::default(),
            cancelled: None,
            rest: None,
            deleted: Vec::new(),
            released: false,
            removed: false,
        }
    }

    /// What Continue needs once the person cancels it now; `None` when it
    /// cannot go on: it has not started, or it is a retry, a new folder or a
    /// rename.
    fn left(&self) -> Option<Rest> {
        let goes_on = match &*self.request {
            Request::Copy { .. } | Request::Delete { .. } | Request::Synchronize { .. } => true,
            Request::Move { destination, .. } => {
                !(self.renames && matches!(destination, crate::Destination::Named { .. }))
            }
            Request::Rename { .. } | Request::NewFolder { .. } => false,
        };
        let is_dismissed = matches!(self.phase, Phase::Interrupted(_));
        if !goes_on || is_dismissed || self.retry.is_some() || !self.has_started() {
            return None;
        }
        let started = match &self.phase {
            Phase::Queued(run) => run.rule.run.started(),
            Phase::Away(away) => away.started,
            _ => self.continuing.and_then(|rule| rule.run.started()),
        };
        Some(Rest {
            started,
            ended: None,
            wanted: false,
        })
    }

    /// Whether Continue can do something for it. Without a total, or with
    /// one that is too large, it finds everything done.
    fn has_rest(&self) -> bool {
        let is_done = self.total.is_some_and(|total| {
            self.progress.items() >= total.items
                && self.progress.bytes() + self.progress.passed() >= total.bytes
        });
        !is_done && self.rest.as_ref().is_some_and(|rest| !rest.wanted)
    }

    /// Whether the person pressed Continue while the threads of its cancelled
    /// run still end.
    fn is_wanted(&self) -> bool {
        self.rest.as_ref().is_some_and(|rest| rest.wanted)
    }

    /// Continue, once its cancelled run has ended: it prepares again. What that
    /// run listed is listed until the next run starts.
    fn go_again(&mut self) {
        let Some(rest) = self.rest.take() else {
            return;
        };
        let Phase::Ended(outcome) = std::mem::replace(&mut self.phase, Phase::Preparing) else {
            unreachable!("the caller found it ended");
        };
        self.earlier = Some(Earlier {
            outcome,
            reached: Vec::new(),
        });
        self.continuing = Some(run_again(&self.request, rest.started, rest.ended));
        if self.synchronize.is_some() {
            self.synchronize = Some(Started::Again);
        }
        // The threads of the cancelled run keep the old ones, so nothing that
        // is late there reaches the new run.
        self.cancel = Arc::default();
        self.io = Arc::default();
        self.progress = Arc::default();
        self.total = None;
        self.cancelled = None;
        self.ending = false;
        self.restored = false;
        self.released = false;
        self.removed = false;
    }

    /// Whether its row goes once it ended, lists nothing and is released. That
    /// of any other operation stays until the person removes it.
    fn leaves(&self) -> bool {
        self.removed || self.retry.is_some() || matches!(*self.request, Request::NewFolder { .. })
    }

    /// Whether its row left while its threads still end.
    fn is_hidden(&self) -> bool {
        self.released && (self.removed || (self.leaves() && self.progress.listed() == 0))
    }

    /// The volume or share that its threads still wait for, when one does
    /// not answer.
    fn silent(&self) -> Option<PathBuf> {
        let Phase::Queued(run) = &self.phase else {
            return None;
        };
        (run.parts.iter())
            .find_map(|part| match &part.state {
                PartState::Still(kept) => kept.locations.first(),
                _ => None,
            })
            .map(|location| location.name.clone())
    }

    /// Whether the window released it while its threads still ended, which
    /// have ended now. The window no longer follows a row that left, so one
    /// that stays for what it lists shows as an operation that ended before.
    fn is_released(&mut self) -> bool {
        self.restored |= self.is_hidden();
        std::mem::take(&mut self.released)
    }

    /// Its end as the person sees it from the press of Cancel: what it did
    /// until then. What failed is listed when its threads have ended.
    fn cut_short(&self) -> Outcome {
        if let Some(Earlier { outcome, .. }) = &self.earlier {
            return Outcome {
                end: End::Cancelled,
                succeeded: false,
                listed: Vec::new(),
                renamed: Vec::new(),
                ..**outcome
            };
        }
        let progress = &self.progress;
        let mut outcome = Outcome::new(
            End::Cancelled,
            progress.items(),
            progress.bytes(),
            Vec::new(),
            Shortfalls::default(),
        );
        outcome.completed = (outcome.completed)
            .saturating_sub(progress.undone())
            .saturating_sub(progress.known());
        outcome
    }

    /// Whether it stays, once it ended with `outcome`, for what it lists. A
    /// new folder does not: the person waits for it, and is told at once.
    /// Neither does a retry, whose operation lists it.
    fn reports(&self, outcome: &Outcome) -> bool {
        !outcome.listed.is_empty()
            && self.retry.is_none()
            && !matches!(*self.request, Request::NewFolder { .. })
    }

    fn is_retry_of(&self, id: OperationId) -> bool {
        self.retry.as_ref().is_some_and(|retry| retry.parent == id)
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// When it gets its turn, as `id`, once it was submitted.
    fn rank(&self, id: OperationId) -> Option<Rank> {
        if self.retry.is_some() {
            return Some(Rank::Retry(id));
        }
        self.order().map(Rank::Queued)
    }

    /// Its place in the run order, once it was submitted.
    fn order(&self) -> Option<u64> {
        match &self.phase {
            Phase::Queued(run) => Some(run.order),
            Phase::Preparing | Phase::Away(_) => self.place,
            _ => None,
        }
    }

    /// Where its row, as `id`, stands while it waits or prepares: at its place
    /// among those that wait, also while its drive is away and while it
    /// prepares again. A retry goes before all others that wait.
    fn waiting_row(&self, id: OperationId) -> (u8, u64) {
        match (self.order(), &self.retry) {
            (None, _) => (2, id.0),
            (Some(_), Some(_)) => (0, u64::MAX),
            (Some(order), None) => (1, order),
        }
    }

    /// Whether it has run, and so can have changed files.
    fn has_started(&self) -> bool {
        // A Mirror can have copied before it shows what it would delete.
        let has_done = |earlier: &Earlier| earlier.outcome.items > 0;
        self.continuing.is_some()
            || self.earlier.as_ref().is_some_and(has_done)
            || match &self.phase {
                Phase::Queued(run) => run.started.is_some(),
                Phase::Away(_) | Phase::Interrupted(_) | Phase::Cancelling | Phase::Ended(_) => {
                    true
                }
                Phase::Receiving
                | Phase::Behind(_)
                | Phase::Asking
                | Phase::Preparing
                | Phase::Prepared(_)
                | Phase::Compared { .. } => false,
            }
    }

    /// [`Operation::editable`]. One that runs again after an interruption or
    /// a lost location has changed files already.
    fn is_editable(&self) -> bool {
        matches!(*self.request, Request::Copy { .. } | Request::Move { .. })
            && self.retry.is_none()
            && self.continuing.is_none()
            && !self.ending
            && !self.is_cancelled()
            && match &self.phase {
                Phase::Preparing | Phase::Prepared(_) => true,
                Phase::Queued(run) => run.started.is_none(),
                _ => false,
            }
    }
}

impl Shared {
    /// Takes the devices of each of `stops` once its workers are quiet.
    fn quiesce(self: &Arc<Self>, stops: Vec<(TransferId, Arc<Pause>)>) {
        for (id, pause) in stops {
            let shared = Arc::downgrade(self);
            let observed = Arc::downgrade(&pause);
            pause.on_quiet(move || {
                let (Some(shared), Some(pause)) = (shared.upgrade(), observed.upgrade()) else {
                    return;
                };
                let turn = {
                    let mut operations = shared.lock();
                    if pause.is_quiet()
                        && let Some(operation) = operations.by_id.get_mut(&id.operation)
                        && let Phase::Queued(run) = &mut operation.phase
                        && matches!(
                            run.parts[id.index].state,
                            PartState::Admitted | PartState::Still(_)
                        )
                    {
                        run.parts[id.index].state = PartState::Waiting;
                    }
                    shared.schedule(&mut operations)
                };
                shared.start(turn);
                (shared.wake)();
            });
        }
    }

    /// Starts the clock unless it runs or has nothing to look at. It ends by
    /// itself when no transfer is left to look at.
    fn tick(self: &Arc<Self>) {
        {
            let mut operations = self.lock();
            if operations.ticking || !operations.watches() {
                return;
            }
            operations.ticking = true;
        }
        let shared = Arc::clone(self);
        self.spawn(move || {
            loop {
                let (look, turn) = {
                    let operations = shared.lock();
                    let is_open = |_: &mut Operations| !shared.closing.load(Ordering::Relaxed);
                    let (mut operations, _) = (shared.closed)
                        .wait_timeout_while(operations, TICK, is_open)
                        .expect("no queue thread panics");
                    if shared.closing.load(Ordering::Relaxed) || !operations.watches() {
                        operations.ticking = false;
                        return;
                    }
                    let look = operations.look(Instant::now());
                    let turn = if look.changed {
                        shared.schedule(&mut operations)
                    } else {
                        Turn::default()
                    };
                    (look, turn)
                };
                shared.follow(look, turn);
            }
        });
    }

    /// Does what the clock found. Each root opens on a thread of its own,
    /// because the open hangs while the location does not answer.
    fn follow(self: &Arc<Self>, look: Look, turn: Turn) {
        for (io, location, opened) in look.roots {
            self.spawn(move || {
                let _entered = io.enter();
                opened.store(location.opens(), Ordering::Relaxed);
            });
        }
        for again in look.away {
            self.try_location(again, &[]);
        }
        for (id, io, folder) in look.waiting {
            let shared = Arc::clone(self);
            self.spawn(move || {
                let entered = io.enter();
                let free = free_space(&folder).ok();
                drop(entered);
                shared.measured(id, &folder, free);
            });
        }
        self.start(turn);
        if look.changed {
            (self.wake)();
        }
    }

    /// Notes whether the waiting operation `id` still fits on its drive, whose
    /// `folder` has `free` bytes, and wakes the window when that changed.
    fn measured(&self, id: OperationId, folder: &[u16], free: Option<u64>) {
        {
            let mut operations = self.lock();
            let claim = operations
                .by_id
                .get(&id)
                .and_then(|operation| operation.claim.as_ref())
                .filter(|claim| claim.folder == folder);
            // Edit gave it another destination meanwhile.
            let Some(claim) = claim else {
                return;
            };
            let short = free.is_some_and(|free| {
                claim.net > free.saturating_sub(operations.ahead(&claim.volume, Some(id)))
            });
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            let before = std::mem::replace(
                &mut operation.measured,
                Measured {
                    short,
                    at: Some(Instant::now()),
                    reading: false,
                },
            );
            if before.short == short {
                return;
            }
        }
        (self.wake)();
    }

    /// Opens the root of a location that an operation waits for, on a thread of
    /// its own, and again after each of `waits` while it stays closed.
    fn try_location(self: &Arc<Self>, again: Try, waits: &'static [Duration]) {
        let shared = Arc::clone(self);
        self.spawn(move || {
            let opens = || {
                let _entered = again.io.enter();
                again.location.opens()
            };
            let mut back = opens();
            for &wait in waits {
                if back || !shared.rests(wait) {
                    break;
                }
                back = opens();
            }
            shared.tried(&again, back);
        });
    }

    /// Waits `time`, or until the queue closes. Whether it is still open.
    fn rests(&self, time: Duration) -> bool {
        let is_open = |_: &mut Operations| !self.closing.load(Ordering::Relaxed);
        drop(
            (self.closed)
                .wait_timeout_while(self.lock(), time, is_open)
                .expect("no queue thread panics"),
        );
        !self.closing.load(Ordering::Relaxed)
    }

    /// Runs the operation again when the location of `again` is `back`. Prepare
    /// leaves out what is on another one that is not.
    fn tried(self: &Arc<Self>, again: &Try, back: bool) {
        let id = again.id;
        let away = {
            let mut operations = self.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            let Phase::Away(away) = &mut operation.phase else {
                return;
            };
            if away.since != again.since {
                return;
            }
            for missed in &mut away.missed {
                missed.trying &= missed.location.root != again.location.root;
            }
            if !back || operation.paused {
                let named = std::mem::replace(&mut away.named, true);
                drop(operations);
                if !named {
                    (self.wake)();
                }
                return;
            }
            operation.continuing = Some(run_again(&operation.request, away.started, None));
            if operation.synchronize.is_some() {
                operation.synchronize = Some(Started::Again);
            }
            operation.progress = Arc::default();
            let Phase::Away(away) = std::mem::replace(&mut operation.phase, Phase::Preparing)
            else {
                unreachable!("the phase was just matched");
            };
            away
        };
        Shared::prepare_after(self, id, Some(away), None);
        (self.wake)();
    }

    /// Lets the operation of `finished` wait for the locations `lost` while it
    /// ran, and tries them at once. Gives it back when the operation was
    /// cancelled. `named` says that the window names a location already.
    fn wait_for_location(
        self: &Arc<Self>,
        finished: Finished,
        lost: Vec<Location>,
        named: bool,
    ) -> Option<Finished> {
        let id = finished.id;
        let (io, since) = {
            let mut operations = self.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return Some(finished);
            };
            let Phase::Queued(run) = &operation.phase else {
                return Some(finished);
            };
            if operation.is_cancelled() {
                return Some(finished);
            }
            let started = run.rule.run.started();
            let now = Instant::now();
            let io = Arc::clone(&operation.io);
            // It goes on where it stood.
            operation.place = Some(run.order);
            operation.earlier = Some(Earlier {
                outcome: Arc::new(finished.outcome),
                reached: finished.reached,
            });
            let away = Phase::Away(Box::new(Away {
                phase: run.phase,
                progress: Arc::clone(&operation.progress),
                missed: (lost.iter().cloned())
                    .map(|location| Missed {
                        location,
                        trying: true,
                    })
                    .collect(),
                started,
                since: now,
                tried: now,
                named,
            }));
            let replaced = std::mem::replace(&mut operation.phase, away);
            drop(operations);
            // Outside the lock, because its files can be many.
            drop(replaced);
            (io, now)
        };
        for location in lost {
            let first = Try {
                id,
                io: Arc::clone(&io),
                location,
                since,
            };
            self.try_location(first, &SOON);
        }
        self.tick();
        (self.wake)();
        None
    }

    /// The order between the changes of what ended operations list.
    fn listing(&self) -> MutexGuard<'_, ()> {
        self.listing.lock().expect("no queue thread panics")
    }

    /// Replaces what the ended operation `id` lists by what `change` makes of
    /// it, which also gets the files that its unfinished retries have.
    /// Returns whether there is such an operation. The caller writes it.
    fn relist(&self, id: OperationId, change: impl FnOnce(&Outcome, &Held) -> Outcome) -> bool {
        let _listing = self.listing();
        let (ended, held) = {
            let operations = self.lock();
            match operations.by_id.get(&id) {
                Some(Tracked {
                    phase: Phase::Ended(outcome),
                    retry: None,
                    ..
                }) => (Arc::clone(outcome), operations.held(id)),
                _ => return false,
            }
        };
        // A list can hold 100,000 entries, and the window takes the lock to
        // read the operations, so it is changed outside the lock.
        let outcome = Arc::new(change(&ended, &Held::of(&held)));
        let mut operations = self.lock();
        // Continue can have come since, and the next run makes a new list.
        let Some(operation) = (operations.by_id.get_mut(&id))
            .filter(|operation| matches!(operation.phase, Phase::Ended(_)))
        else {
            return false;
        };
        self.record(id, operation, &outcome);
        operation.phase = Phase::Ended(outcome);
        // `ended` outlives the lock, so the old list is not freed under it.
        drop(operations);
        true
    }

    fn lock(&self) -> MutexGuard<'_, Operations> {
        self.operations.lock().expect("no queue thread panics")
    }

    fn spawn(&self, thread: impl FnOnce() + Send + 'static) {
        let mut threads = self.threads.lock().expect("no queue thread panics");
        threads.retain(|thread| !thread.is_finished());
        threads.push(gozler_winfs::threads::spawn(thread));
    }

    /// Works out the folder of the sources of `id`, sets it while its request
    /// is still `request`, and wakes the window.
    fn set_folder(&self, id: OperationId, request: &Arc<Request>) {
        let folder = SourcesFolder::of(request);
        if let Some(operation) = self.lock().by_id.get_mut(&id)
            && Arc::ptr_eq(&operation.request, request)
        {
            operation.folder = folder;
        }
        (self.wake)();
    }

    /// Prepares the operation `id`, which is preparing, on its own thread.
    fn prepare(shared: &Arc<Shared>, id: OperationId) {
        Shared::prepare_after(shared, id, None, None);
    }

    /// Takes the steps that [`Operations::advance`] gave.
    fn go_on(shared: &Arc<Shared>, next: Vec<(OperationId, Step)>) {
        for (id, step) in next {
            match step {
                Step::Ask => Shared::ask(shared, id),
                Step::Prepare(session) => Shared::prepare_after(shared, id, None, session),
            }
        }
    }

    /// Has Windows ask the person whether the retry `id` may run as
    /// administrator, on a thread that waits for the answer. The retry then
    /// waits for its turn, or ends.
    fn ask(shared: &Arc<Shared>, id: OperationId) {
        let cancel = match shared.lock().by_id.get(&id) {
            Some(operation) => Arc::clone(&operation.cancel),
            None => return,
        };
        let thread = Arc::clone(shared);
        shared.spawn(move || {
            let elevate = thread.elevate.get().map(|elevate| &**elevate);
            let Ok(session) = administrator::ask(elevate, &cancel) else {
                return thread.end_unasked(id, &cancel);
            };
            let next = {
                let mut operations = thread.lock();
                let Some(operation) = operations.by_id.get_mut(&id) else {
                    return;
                };
                let (Phase::Asking, Some(retry)) = (&operation.phase, &operation.retry) else {
                    return;
                };
                let parent = retry.parent;
                operation.phase = Phase::Behind(Some(Box::new(session)));
                operations.advance(parent)
            };
            Shared::go_on(&thread, next);
            (thread.wake)();
        });
    }

    /// [`Shared::prepare`] for an operation that waited: `away` for a drive, for
    /// which it waits again when that is gone once more, or for the process
    /// `session` that runs it as administrator.
    fn prepare_after(
        shared: &Arc<Shared>,
        id: OperationId,
        away: Option<Box<Away>>,
        session: Option<Box<administrator::Session>>,
    ) {
        let (request, retry, settings, continuing, synchronize, deleted, cancel, io) = {
            let mut operations = shared.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            if !matches!(operation.phase, Phase::Receiving | Phase::Preparing) {
                return;
            }
            operation.phase = Phase::Preparing;
            (
                Arc::clone(&operation.request),
                operation.retry.clone(),
                operation.settings,
                operation.continuing,
                operation.synchronize.clone(),
                operation.deleted.clone(),
                Arc::clone(&operation.cancel),
                Arc::clone(&operation.io),
            )
        };
        let thread = Arc::clone(shared);
        shared.spawn(move || {
            // Its sources are taken while prepare opens each of them, one
            // open per entry on a share, so a deleted row goes at once. The
            // rebuild runs here, not on the window's thread.
            if matches!(*request, Request::Delete { .. } | Request::Move { .. }) {
                thread.retake();
                (thread.wake)();
            }
            thread.set_folder(id, &request);
            let lost: Vec<Location> = (away.iter())
                .flat_map(|away| &away.missed)
                .map(|missed| missed.location.clone())
                .collect();
            let entered = io.enter();
            let first = Rule {
                choice: request.policy(),
                run: Run::First { started: None },
            };
            let rule = continuing.unwrap_or(first);
            let preparing = Preparation {
                settings: &settings,
                rule,
                index: &*thread.index,
                cancel: &cancel,
                pause: None,
                retry: retry.as_deref(),
                lost: &lost,
            };
            let prepared = match (&synchronize, session, retry.as_deref()) {
                (_, Some(session), Some(retry)) => {
                    Ok(administrator::ready(&request, retry, *session))
                }
                (Some(Started::At(destination)), ..) => {
                    crate::prepare::synchronize(&request, Some(destination), &preparing, &io)
                }
                (Some(Started::Again), ..) => {
                    crate::prepare::synchronize(&request, None, &preparing, &io)
                }
                (None, ..) => prepare(&request, &preparing),
            };
            drop(entered);
            // Outside the lock, because the entries can be many. An operation
            // that enters the queue after this is met by whole parts. A retry
            // waits for no files.
            let prepared = prepared.map(|ready| {
                if retry.is_some() {
                    return ready;
                }
                let others = thread.lock().used(id);
                ready.without(&deleted).apart(&others)
            });
            let turn = {
                let mut operations = thread.lock();
                let Some(operation) = operations.by_id.get_mut(&id) else {
                    return;
                };
                // Edit stops a prepare with its own flag, and another one of
                // the same operation can run by now.
                if !matches!(operation.phase, Phase::Preparing) || cancel.load(Ordering::Relaxed) {
                    return;
                }
                match prepared {
                    Err(refusal) => {
                        drop(operations);
                        if let Some(mut away) = away
                            && !lost.iter().all(Location::opens)
                        {
                            // A try that ended meanwhile found no operation
                            // that waits.
                            for missed in &mut away.missed {
                                missed.trying = false;
                            }
                            {
                                let mut operations = thread.lock();
                                if let Some(operation) = operations.by_id.get_mut(&id)
                                    && matches!(operation.phase, Phase::Preparing)
                                {
                                    operation.phase = Phase::Away(away);
                                }
                            }
                            thread.tick();
                            return (thread.wake)();
                        }
                        {
                            let mut operations = thread.lock();
                            let Some(operation) = operations.by_id.get_mut(&id) else {
                                return;
                            };
                            // Exit stops a prepare as a refusal. The
                            // operation then did not end, and a continued one
                            // stays saved.
                            if !matches!(operation.phase, Phase::Preparing)
                                || cancel.load(Ordering::Relaxed)
                            {
                                return;
                            }
                            operation.ending = true;
                        }
                        // Until prepare decides it, the destination of a
                        // chosen synchronization is the one in `synchronize`.
                        let entries = match (&*request, &synchronize) {
                            (
                                Request::Synchronize { source, .. },
                                Some(Started::At(destination)),
                            ) => aimed(std::slice::from_ref(source), destination),
                            _ => asked(&request, retry.as_deref()),
                        };
                        let mut outcome = Outcome::ended(End::Refused(refusal));
                        outcome.listed = outcome.end.list(entries);
                        outcome.listed.extend(left_out(&request));
                        thread.end(vec![Finished::new(id, outcome)]);
                        thread.retake();
                        (thread.wake)();
                        return;
                    }
                    Ok(mut ready) => {
                        for (_, work) in &ready.work {
                            match work {
                                Work::Transfer(transfer) => thread.kept.meet(&transfer.drives),
                                Work::Update(update) => {
                                    thread.kept.meet(&update.transfer.drives);
                                }
                                _ => {}
                            }
                        }
                        // The decided destination stands for the asked one
                        // from here on, in the window's texts and the saved
                        // file.
                        if let Some(resolved) = ready.resolved.take() {
                            // Its one file was listed without a place.
                            operation.retry = retry.map(|retry| {
                                Arc::new(retry.placed(asked(&resolved, Some(&retry))))
                            });
                            operation.request = Arc::new(resolved);
                        }
                        // One with a place was submitted before Edit, and a
                        // retry needs no submit.
                        if continuing.is_some()
                            || operation.place.is_some()
                            || operation.retry.is_some()
                        {
                            thread.enqueue(&mut operations, id, ready)
                        } else {
                            operation.phase = Phase::Prepared(Box::new(ready));
                            Turn::default()
                        }
                    }
                }
            };
            thread.start(turn);
            (thread.wake)();
        });
    }

    /// Ends the retry `id`, which did not get administrator rights, before it
    /// tried any file.
    fn end_unasked(self: &Arc<Self>, id: OperationId, cancel: &AtomicBool) {
        {
            let mut operations = self.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            if !matches!(operation.phase, Phase::Asking) || cancel.load(Ordering::Relaxed) {
                return;
            }
            operation.ending = true;
        }
        self.end(vec![Finished::new(id, Outcome::ended(End::Cancelled))]);
        self.retake();
        (self.wake)();
    }

    fn enqueue(&self, operations: &mut Operations, id: OperationId, ready: Ready) -> Turn {
        let paths: Vec<_> = (ready.work.iter())
            .map(|(_, work)| match work {
                Work::Transfer(transfer) => Some(Arc::clone(&transfer.paths)),
                _ => ready.paths.clone(),
            })
            .collect();
        let meets = operations.meet(id, &paths);
        let operation = operations.by_id.get_mut(&id).expect("the caller found it");
        let order = operation.place.take().unwrap_or_else(|| {
            let last = operations.next_order;
            operations.next_order += 1;
            last
        });
        let choice = operation.request.policy();
        operation.takes = true;
        operation.total = ready.prepared.total;
        operation.claim = ready.claim;
        operation.counting = ready.counting;
        operation.measured = Measured::default();
        operation.renames = ready.work.iter().all(|(_, work)| match work {
            Work::Transfer(transfer) => transfer.moving && transfer.copied.is_empty(),
            Work::Rename { .. } | Work::Renames(_) => true,
            Work::Delete { .. }
            | Work::DeleteAgain { .. }
            | Work::Administrator(_)
            | Work::NewFolder { .. }
            | Work::Compare(_)
            | Work::Synchronize(_)
            | Work::Update(_) => false,
        });
        let rule = Rule {
            choice,
            run: operation
                .continuing
                .map_or(Run::First { started: None }, |rule| rule.run),
        };
        let completion = Arc::new(Mutex::new(Completion {
            remaining: ready.work.len(),
            lost: ready.aside.locations,
            left: ready.aside.entries,
            reached: Vec::new(),
            listed: Vec::new(),
            end: End::Complete,
            shortfalls: Shortfalls::default(),
            renamed: Vec::new(),
            cut: false,
            named: false,
        }));
        let phase = if ready
            .work
            .iter()
            .any(|(_, work)| matches!(work, Work::Compare(_)))
        {
            crate::RunningPhase::Comparing
        } else if ready
            .work
            .iter()
            .any(|(_, work)| matches!(work, Work::Synchronize(_) | Work::Update(_)))
        {
            crate::RunningPhase::Synchronizing
        } else {
            crate::RunningPhase::Executing
        };
        let mut failures = ready.failures;
        let parts = ready
            .work
            .into_iter()
            .zip(paths.into_iter().zip(meets))
            .map(|((plan, work), (paths, meets))| Part {
                plan,
                paths,
                meets,
                pause: Arc::default(),
                watch: Watch::new(&Pause::default(), Instant::now()),
                state: PartState::Ready(Box::new(Start {
                    work,
                    failures: std::mem::take(&mut failures),
                    choice,
                    run: rule.run,
                })),
                on: Vec::new(),
                displaced: false,
                named: false,
            })
            .collect();
        operation.phase = Phase::Queued(Scheduled {
            phase,
            parts,
            order,
            started: None,
            rule,
            completion,
        });
        operations.displace(id);
        self.schedule(operations)
    }

    fn schedule(&self, operations: &mut Operations) -> Turn {
        if self.closing.load(Ordering::Relaxed) {
            return Turn::default();
        }
        // One whose drive went away for a moment is first again once it is
        // back, after it prepared again. So is one that continues.
        operations.priorities.retain(|priority| {
            (operations.by_id.get(&priority.id)).is_some_and(|operation| {
                operation.is_wanted()
                    || matches!(
                        operation.phase,
                        Phase::Queued(_) | Phase::Away(_) | Phase::Preparing
                    )
            })
        });
        let (displaced, decided) = {
            let (grants, decided) = operations.admission();
            let displaced: Vec<TransferId> = (operations.transfers())
                .filter(|(_, operation, part)| {
                    matches!(part.state, PartState::Admitted)
                        && operation.retry.is_none()
                        && !operation.is_cancelled()
                        && grants.displaces(&part.plan)
                })
                .map(|(id, ..)| id)
                .collect();
            (displaced, decided)
        };
        let stops = operations.set_gates(&displaced);
        let mut starts = Vec::new();
        for (id, on) in decided {
            let operation = operations
                .by_id
                .get_mut(&id.operation)
                .expect("listed as waiting");
            let Phase::Queued(run) = &mut operation.phase else {
                unreachable!("listed as waiting");
            };
            let part = &mut run.parts[id.index];
            part.on = on;
            if !part.on.is_empty() {
                continue;
            }
            part.watch = Watch::new(&part.pause, Instant::now());
            match std::mem::replace(&mut part.state, PartState::Admitted) {
                PartState::Waiting => part.pause.yield_to_priority(false),
                PartState::Ready(mut start) => {
                    if run.started.is_none() {
                        run.started = Some(operations.next_start);
                        operations.next_start += 1;
                        if matches!(run.rule.run, Run::First { .. }) {
                            run.rule.run = Run::First {
                                started: Some(system_time()),
                            };
                        }
                        if !matches!(*operation.request, Request::NewFolder { .. }) {
                            let timestamp = match run.rule.run {
                                Run::First { started } | Run::Continue { started, .. } => {
                                    started.unwrap_or_else(system_time)
                                }
                            };
                            // Dropped after the lock.
                            let _replaced;
                            let mut saved = self.saved.lock().expect("no queue thread panics");
                            let report = (operation.retry.as_ref())
                                .and_then(|retry| saved.report(retry.parent))
                                .unwrap_or_default()
                                .to_owned();
                            // A continued batch rename plans its temporary
                            // names again, so its saved entry names those.
                            // So does a synchronization that the person started
                            // after its comparison was saved, and one that
                            // continues after its end was saved with a list.
                            _replaced = (operation.synchronize.is_some()
                                || saved.report(id.operation).is_some()
                                || (operation.continuing.is_some()
                                    && matches!(*operation.request, Request::Rename { .. })))
                            .then(|| saved.remove(id.operation));
                            saved.by_id.entry(id.operation).or_insert_with(|| {
                                Arc::new(match &operation.retry {
                                    Some(retry) => Recovery::Retry {
                                        report,
                                        retry: Arc::clone(retry),
                                        request: Arc::clone(&operation.request),
                                        started: timestamp,
                                        settings: operation.settings,
                                        saved: OnceLock::new(),
                                    },
                                    None => Recovery::Request {
                                        request: Arc::clone(&operation.request),
                                        started: timestamp,
                                        settings: operation.settings,
                                        committed: operation.synchronize.is_some(),
                                        saved: OnceLock::new(),
                                    },
                                })
                            });
                            saved.changed = true;
                        }
                    }
                    start.run = run.rule.run;
                    starts.push(Admitted {
                        id,
                        start,
                        pause: Arc::clone(&part.pause),
                        completion: Arc::clone(&run.completion),
                    });
                }
                _ => unreachable!("only ready or waiting transfers request admission"),
            }
        }
        Turn { starts, stops }
    }

    fn start(self: &Arc<Self>, Turn { starts, stops }: Turn) {
        self.tick();
        for admitted in starts {
            self.spawn(self.worker(admitted));
        }
        self.quiesce(stops);
    }

    /// What a thread does to run the part `admitted`.
    fn worker(self: &Arc<Self>, admitted: Admitted) -> Box<dyn FnOnce() + Send> {
        let Admitted {
            id,
            start,
            pause,
            completion,
        } = admitted;
        let (request, retry, reach, settings, cancel, closing, progress, io) = {
            let operations = self.lock();
            let operation = &operations.by_id[&id.operation];
            let reach = match &operation.phase {
                Phase::Queued(run) => run.parts[id.index].plan.reach(),
                _ => Reach::default(),
            };
            (
                Arc::clone(&operation.request),
                operation.retry.clone(),
                reach,
                operation.settings,
                Arc::clone(&operation.cancel),
                Arc::clone(&operation.closing),
                Arc::clone(&operation.progress),
                Arc::clone(&operation.io),
            )
        };
        let (counting, earlier) = (self.lock().by_id.get_mut(&id.operation))
            .map(|operation| (operation.counting.take(), operation.earlier.take()))
            .unwrap_or_default();
        if let Some(counting) = counting {
            self.count(id.operation, counting, Arc::clone(&cancel));
        }
        let shared = Arc::clone(self);
        Box::new(move || {
            // Here, because its rows can be many.
            drop(earlier);
            // Without the record, the person cannot continue the operation
            // after a crash, and loses no file. Only a batch rename needs
            // it, to give the entries at temporary names theirs back.
            let saved = match shared.write_saved().operations {
                Err(error) if matches!(start.work, Work::Renames(_)) => Err(End::Refused(
                    Refusal::RecoveryUnavailable(write_error(&error)),
                )),
                _ => Ok(()),
            };
            let _entered = io.enter();
            let names_entries = matches!(
                start.work,
                Work::Transfer(_) | Work::Update(_) | Work::Administrator(_)
            );
            let mut done = match *start {
                Start {
                    work: Work::Compare(roots),
                    ..
                } => {
                    let compared = if cancel.load(Ordering::Relaxed) {
                        Err(End::Cancelled)
                    } else {
                        let _active = pause.enter(&cancel);
                        roots.compare(&*shared.index, &cancel, &pause, &io)
                    };
                    match compared {
                        Ok(review) => {
                            let done = Done::ended(End::Complete);
                            match shared.finish_comparison(id, review, done) {
                                None => return,
                                Some(done) => done,
                            }
                        }
                        Err(end) => Done::ended(end),
                    }
                }
                start => match saved {
                    Ok(()) => run(
                        start,
                        &Execution {
                            settings: &settings,
                            request: &request,
                            retry: retry.as_deref(),
                            cancel: &cancel,
                            closing: &closing,
                            pause: &pause,
                            reach: &reach,
                            progress: &progress,
                            io: &io,
                            index: &*shared.index,
                            kept: &shared.kept,
                            ahead: &|volume: &[u16]| {
                                shared.lock().ahead(volume, Some(id.operation))
                            },
                            count: &|total| {
                                let mut operations = shared.lock();
                                if let Some(operation) = operations.by_id.get_mut(&id.operation) {
                                    operation.total = Some(total);
                                }
                            },
                            held: None,
                        },
                    ),
                    Err(end) => Done::ended(end),
                },
            };
            if let Some(review) = done.review.take() {
                match shared.finish_comparison(id, *review, done) {
                    None => return,
                    Some(cancelled) => done = cancelled,
                }
            }
            // Any other work is the whole operation in one part.
            if !names_entries && matches!(done.outcome.end, End::DiskFull(_) | End::Refused(_)) {
                done.left = asked(&request, retry.as_deref());
            }
            done.lost = reach.into_lost();
            shared.finish_part(id, done, completion);
        })
    }

    /// Ends a run in `review`, after which the operation goes on, or waits for
    /// the person. `done` is what the run did. Gives it back when the
    /// operation was cancelled.
    fn finish_comparison(
        self: &Arc<Self>,
        id: TransferId,
        review: crate::sync::windows::Review,
        mut done: Done,
    ) -> Option<Done> {
        let turn = {
            let mut operations = self.lock();
            let operation = operations
                .by_id
                .get_mut(&id.operation)
                .expect("a live worker owns its operation");
            if operation.is_cancelled() {
                done.outcome.end = End::Cancelled;
                done.outcome.succeeded = false;
                return Some(done);
            }
            operation.earlier = Some(Earlier {
                outcome: Arc::new(done.outcome),
                reached: done.reached,
            });
            // The person looks at the comparison first when nothing would be
            // left there, and before the deletes of one that runs again.
            let synchronize = operation.synchronize.is_some()
                && !review.empties()
                && !(operation.continuing.is_some() && review.deletes());
            let Phase::Queued(run) = &operation.phase else {
                unreachable!("comparison retains its admitted part");
            };
            let plan = run.parts[id.index].plan.clone();
            if synchronize {
                // It goes on where its comparison stood.
                operation.place = Some(run.order);
            }
            operation.total = Some(review.total());
            operation.phase = Phase::Compared {
                review: Box::new(review),
                plan,
            };
            if synchronize {
                self.commit_comparison(&mut operations, id.operation)
                    .expect("a comparison was just retained")
            } else {
                self.schedule(&mut operations)
            }
        };
        let (own, starts): (Vec<_>, Vec<_>) =
            (turn.starts.into_iter()).partition(|part| part.id.operation == id.operation);
        self.start(Turn { starts, ..turn });
        (self.wake)();
        // This thread goes on with the synchronization, because on a busy PC a
        // new one waits long for its first turn.
        for part in own {
            self.worker(part)();
        }
        None
    }

    fn commit_comparison(
        &self,
        operations: &mut Operations,
        id: OperationId,
    ) -> Result<Turn, NotCompared> {
        let operation = operations.by_id.get_mut(&id).ok_or(NotCompared)?;
        match &operation.phase {
            Phase::Compared { .. } => {}
            _ => return Err(NotCompared),
        }
        let Phase::Compared { review, plan } =
            std::mem::replace(&mut operation.phase, Phase::Preparing)
        else {
            unreachable!("the phase was just matched");
        };
        operation.progress = Arc::default();
        operation.continuing = None;
        operation.synchronize = Some(Started::Again);
        let ready = Ready {
            prepared: crate::Prepared {
                entries: 1,
                total: Some(review.total()),
            },
            claim: review.claim(),
            counting: None,
            paths: Some(Arc::new(review.paths())),
            work: vec![(plan, Work::Synchronize(review))],
            failures: Vec::new(),
            resolved: None,
            aside: Aside::default(),
        };
        Ok(self.enqueue(operations, id, ready))
    }

    fn finish_part(
        self: &Arc<Self>,
        id: TransferId,
        done: Done,
        completion: Arc<Mutex<Completion>>,
    ) {
        let Done {
            outcome,
            left,
            reached,
            lost,
            cut,
            // The worker has given it to `finish_comparison`.
            review: _,
        } = done;
        let (turn, progress, started, stood_still) = {
            let mut operations = self.lock();
            let operation = operations
                .by_id
                .get_mut(&id.operation)
                .expect("a live worker owns its operation");
            let Phase::Queued(run) = &mut operation.phase else {
                unreachable!("an unsettled part keeps its operation queued");
            };
            assert!(!run.parts[id.index].is_done(), "a part ends once");
            // By now its calls have returned and it is no longer still.
            let stood_still = run.parts[id.index].named;
            run.parts[id.index].state = PartState::Ended;
            if !run.unfinished() {
                run.parts[id.index].state = PartState::Ending;
            }
            let started = run.rule.run.started();
            let progress = Arc::clone(&operation.progress);
            (
                self.schedule(&mut operations),
                progress,
                started,
                stood_still,
            )
        };
        self.start(turn);
        (self.wake)();
        let final_outcome = {
            let mut completion = completion.lock().expect("no engine worker panics");
            completion.listed.extend(outcome.listed);
            if outcome.end == End::Complete {
                completion.left.extend(left);
            } else {
                completion.listed.extend(outcome.end.list(left));
            }
            completion.reached.extend(reached);
            completion.renamed.extend(outcome.renamed);
            completion.shortfalls.add(outcome.shortfalls);
            completion.end.merge(outcome.end);
            completion.remaining -= 1;
            completion.lost.extend(lost);
            completion.cut |= cut;
            completion.named |= stood_still;
            (completion.remaining == 0).then(|| {
                let mut listed = std::mem::take(&mut completion.listed);
                let left = std::mem::take(&mut completion.left);
                listed.extend(completion.end.list(left));
                let mut outcome = Outcome::new(
                    completion.end.clone(),
                    progress.items(),
                    progress.bytes(),
                    listed,
                    completion.shortfalls,
                );
                outcome.completed = outcome.completed.saturating_sub(progress.known());
                outcome.renamed = std::mem::take(&mut completion.renamed);
                let finished = Finished {
                    id: id.operation,
                    outcome,
                    reached: std::mem::take(&mut completion.reached),
                    cut: started.filter(|_| completion.cut || !completion.lost.is_empty()),
                };
                (
                    finished,
                    std::mem::take(&mut completion.lost),
                    completion.named,
                )
            })
        };
        let Some((mut finished, lost, named)) = final_outcome else {
            return;
        };
        if !lost.is_empty() && finished.outcome.end == End::Complete {
            let Some(cancelled) = self.wait_for_location(finished, lost, named) else {
                return;
            };
            finished = cancelled;
            finished.outcome.end = End::Cancelled;
            finished.outcome.succeeded = false;
        }
        self.end(vec![finished]);
        let turn = self.schedule(&mut self.lock());
        self.retake();
        self.start(turn);
        (self.wake)();
    }

    /// Ends each operation of `ended` with its outcome, on a queue thread:
    /// saves what it still lists, and then shows its end, which also says
    /// when that could not be saved.
    fn end(self: &Arc<Self>, ended: Vec<Finished>) {
        let (retries, mut ended): (Vec<_>, Vec<_>) = {
            let operations = self.lock();
            let is_retry = |finished: &Finished| {
                (operations.by_id.get(&finished.id))
                    .is_some_and(|operation| operation.retry.is_some())
            };
            ended.into_iter().partition(is_retry)
        };
        for finished in retries {
            self.end_retry(finished);
        }
        for finished in &mut ended {
            let run = (self.lock().by_id.get(&finished.id))
                .and_then(|operation| operation.continuing)
                .map(|rule| rule.run);
            // The file that the interrupted run left unfinished can still be
            // there, and without its time a retry would take it for the
            // person's newer file.
            if let Some(Run::Continue {
                started: Some(started),
                ended,
            }) = run
            {
                let cut = (started, ended.unwrap_or_else(system_time));
                for row in &mut finished.outcome.listed {
                    let kept = matches!(row.reason, Reason::Skipped(_) | Reason::SourceKept);
                    if let Some(to) = row.to.as_mut().filter(|_| !kept) {
                        to.before.unfinished.get_or_insert(cut);
                    }
                }
            }
        }
        // What Continue of a delete must know of the entries that are gone.
        let mut deleted = HashMap::new();
        for finished in &mut ended {
            let is_cut_delete = (self.lock().by_id.get(&finished.id)).is_some_and(|operation| {
                operation.rest.is_some() && matches!(*operation.request, Request::Delete { .. })
            });
            let reached = std::mem::take(&mut finished.reached);
            if is_cut_delete && !reached.is_empty() {
                let reached: HashSet<PathBuf> = reached.into_iter().collect();
                deleted.insert(finished.id, Arc::new(reached));
            }
        }
        let mut ended: Vec<(OperationId, Arc<Outcome>)> = (ended.into_iter())
            .map(|finished| (finished.id, Arc::new(finished.outcome)))
            .collect();
        {
            let mut operations = self.lock();
            for (id, outcome) in &ended {
                if let Some(operation) = operations.by_id.get_mut(id) {
                    operation.ending = true;
                    self.record(*id, operation, outcome);
                }
            }
        }
        if let Err(error) = self.write_saved().all() {
            for (_, outcome) in &mut ended {
                let failed = Reason::RecoveryFailed(write_error(&error));
                let row = Listed::new(self.saved_path.clone(), failed);
                Arc::make_mut(outcome).listed.push(row);
            }
        }
        let mut replaced = Vec::with_capacity(ended.len());
        let mut removed = Vec::new();
        let mut continued = Vec::new();
        let mut operations = self.lock();
        for (id, outcome) in ended {
            let Some(operation) = operations.by_id.get_mut(&id) else {
                continue;
            };
            operation.deleted.extend(deleted.remove(&id));
            if outcome.end != End::Cancelled {
                operation.rest = None;
            }
            if let Some(rest) = &mut operation.rest {
                rest.ended = Some(system_time());
                // Nothing starts after Exit.
                rest.wanted &= !self.closing.load(Ordering::Relaxed);
            }
            let phase = std::mem::replace(&mut operation.phase, Phase::Ended(outcome));
            replaced.push((phase, operation.earlier.take()));
            if operation.is_wanted() {
                operation.go_again();
                continued.push(id);
            } else if operation.is_released() {
                removed.extend(operations.release(id));
            }
        }
        drop(operations);
        // Outside the lock, because their files can be many.
        drop(replaced);
        drop(removed);
        for id in continued {
            Shared::prepare(self, id);
        }
    }

    /// Ends a retry: takes what it did into the list of its operation, saves
    /// that list, and then shows the end of the retry and lets the next one
    /// go. The list is saved before the retry leaves the saved file, so a
    /// crash in between offers the retry again, which finds its files done.
    fn end_retry(self: &Arc<Self>, finished: Finished) {
        let Finished {
            id,
            outcome,
            reached,
            cut,
        } = finished;
        let (retry, request, started) = {
            let mut operations = self.lock();
            let Some(operation) = operations.by_id.get_mut(&id) else {
                return;
            };
            let Some(retry) = operation.retry.clone() else {
                return;
            };
            operation.ending = true;
            let started = operation.continuing.and_then(|rule| rule.run.started());
            (retry, Arc::clone(&operation.request), started)
        };
        let mut ran = Ran {
            outcome,
            reached,
            cut: cut.or(started).map(|started| (started, system_time())),
        };
        let retried = self.take_in(id, (&retry, &request), &mut ran);
        if retried.is_some()
            && let Err(error) = self.write_saved().all()
        {
            let failed = Reason::RecoveryFailed(write_error(&error));
            let row = Listed::new(self.saved_path.clone(), failed);
            self.relist(retry.parent, |ended, _| {
                let mut ended = ended.clone();
                ended.listed.push(row);
                ended
            });
        }
        let phase = Phase::Ended(Arc::new(ran.outcome));
        let (next, replaced) = {
            let mut operations = self.lock();
            let mut replaced = None;
            let mut removed = Vec::new();
            if let Some(operation) = operations.by_id.get_mut(&id) {
                operation.retried = retried;
                let phase = std::mem::replace(&mut operation.phase, phase);
                replaced = Some((phase, operation.earlier.take()));
                if operation.is_released() {
                    removed = operations.release(id);
                }
            }
            (operations.advance(retry.parent), (replaced, removed))
        };
        // Outside the lock, because its files can be many.
        drop(replaced);
        Shared::go_on(self, next);
    }

    /// Takes what the retry `id` did, which ran `retry` as `request`, into
    /// the list of its operation. `None` when Exit stopped it, which leaves
    /// both as they are saved, so it can be continued.
    fn take_in(
        &self,
        id: OperationId,
        (retry, request): (&Rerun, &Request),
        ran: &mut Ran,
    ) -> Option<Retried> {
        let _listing = self.listing();
        let (ended, asked) = {
            let operations = self.lock();
            let parent = operations.by_id.get(&retry.parent)?;
            let Phase::Ended(outcome) = &parent.phase else {
                return None;
            };
            (Arc::clone(outcome), Arc::clone(&parent.request))
        };
        let (outcome, retried) = retry.merge(&ended, ran);
        let outcome = Arc::new(outcome);
        let amended = retry.amend(&asked, request).map(Arc::new);
        let removed = {
            let mut operations = self.lock();
            if operations.by_id.get(&id)?.closing.load(Ordering::Relaxed) {
                let saved = self.saved.lock().expect("no queue thread panics");
                if saved.by_id.contains_key(&id) {
                    return None;
                }
            }
            let parent = operations.by_id.get_mut(&retry.parent)?;
            if let Some(amended) = amended {
                parent.request = amended;
            }
            self.record(retry.parent, parent, &outcome);
            parent.phase = Phase::Ended(outcome);
            let mut saved = self.saved.lock().expect("no queue thread panics");
            saved.remove(id)
        };
        // `ended` and `asked` outlive the lock too, so no list is freed
        // under it.
        drop(removed);
        Some(retried)
    }

    /// Puts the ended `operation` among the saved ones with what `outcome`
    /// still lists, or takes it out when it lists nothing. The caller writes
    /// them.
    fn record(&self, id: OperationId, operation: &Tracked, outcome: &Arc<Outcome>) {
        let mut saved = self.saved.lock().expect("no queue thread panics");
        let report = match saved.by_id.get(&id).map(|recovery| &**recovery) {
            Some(Recovery::Ended { ended, .. }) => ended.report.clone(),
            // Exit stopped it, so it is to be continued.
            Some(_) if operation.closing.load(Ordering::Relaxed) => return,
            _ => saved::report_name(id, system_time()),
        };
        let replaced = if operation.reports(outcome) {
            let ended = Ended {
                report,
                request: Arc::clone(&operation.request),
                settings: operation.settings,
                outcome: Arc::clone(outcome),
            };
            let written = AtomicBool::new(false);
            saved.changed = true;
            (saved.by_id).insert(id, Arc::new(Recovery::Ended { ended, written }))
        } else {
            saved.remove(id)
        };
        drop(saved);
        drop(replaced);
    }

    /// Builds the taken entries again from the operations as they are now,
    /// and installs them unless a rebuild from a later read already has.
    /// The build runs outside the queue's lock, because it folds and hashes
    /// every source, which takes a large delete or move long enough that
    /// the window, which takes that lock, would stop answering. Each change
    /// of which sources are taken calls it after it releases the lock.
    fn retake(&self) {
        let (read, takers) = {
            let mut operations = self.lock();
            operations.taken_reads += 1;
            (operations.taken_reads, takers(&operations))
        };
        let mut taken = Taken::default();
        for (id, request, ended) in takers {
            match &*request {
                Request::Delete { sources } | Request::Move { sources, .. } => {
                    for source in sources {
                        taken.insert(id, source, ended);
                    }
                }
                Request::Rename { entries, .. } => {
                    for entry in entries {
                        taken.insert(id, &entry.path, ended);
                    }
                }
                Request::Copy { .. } | Request::NewFolder { .. } | Request::Synchronize { .. } => {}
            }
        }
        let mut taken = Arc::new(taken);
        {
            let mut operations = self.lock();
            if read > operations.taken_from {
                operations.taken_from = read;
                std::mem::swap(&mut operations.taken, &mut taken);
            }
        }
        // The replaced entries, or these when a later read's are installed,
        // are freed here, outside the lock.
        drop(taken);
    }

    /// [`Shared::retake`] for a change on the window's call, on a queue
    /// thread of its own, which first frees `left`, what the change took
    /// out of the queue, and then wakes the window.
    fn retake_later(shared: &Arc<Shared>, left: impl Send + 'static) {
        let thread = Arc::clone(shared);
        shared.spawn(move || {
            drop(left);
            thread.retake();
            (thread.wake)();
        });
    }

    /// Asks gozlerd for a running operation's total on a thread of its own, and
    /// shows it when gozlerd answers before the operation ends. A Mirror that
    /// has compared since has the better one.
    fn count(self: &Arc<Self>, id: OperationId, counting: Counting, cancel: Arc<AtomicBool>) {
        let shared = Arc::clone(self);
        self.spawn(move || {
            let Some(total) = counting.total(&*shared.index, &cancel) else {
                return;
            };
            {
                let mut operations = shared.lock();
                match operations.by_id.get_mut(&id) {
                    Some(operation) if matches!(&operation.phase, Phase::Queued(run) if run.started.is_some()) => {
                        operation.total.get_or_insert(total);
                    }
                    _ => return,
                }
            }
            (shared.wake)();
        });
    }

    /// Writes the saved operations, unless the files hold them already. A
    /// change made while it writes marks them changed again, and its own
    /// write follows this one. Each report is written before the saved file
    /// that names it, and deleted after the saved file that does not, so a
    /// crash in between loses no list.
    fn write_saved(&self) -> Written {
        let _writing = self.writing.lock().expect("no queue thread panics");
        let (saved, mut dropped) = {
            let mut operations = self.saved.lock().expect("no queue thread panics");
            if !operations.changed {
                return Written {
                    operations: Ok(()),
                    reports: Ok(()),
                };
            }
            operations.changed = false;
            let saved: Vec<Arc<Recovery>> = operations.by_id.values().cloned().collect();
            (saved, std::mem::take(&mut operations.dropped))
        };
        let mut reports = Ok(());
        for recovery in &saved {
            let Recovery::Ended { ended, written } = &**recovery else {
                continue;
            };
            if written.load(Ordering::Relaxed) {
                continue;
            }
            match saved::write_report(&self.saved_path, ended) {
                Ok(()) => written.store(true, Ordering::Relaxed),
                Err(error) => reports = reports.and(Err(error)),
            }
        }
        let operations = saved::write(
            &self.saved_path,
            saved.iter().filter_map(|recovery| recovery.saved()),
            saved.iter().filter_map(|recovery| recovery.ended()),
            saved.iter().filter_map(|recovery| recovery.retry()),
        );
        if operations.is_ok() {
            for report in dropped.drain(..) {
                saved::remove_report(&self.saved_path, &report);
            }
        }
        if operations.is_err() || reports.is_err() {
            let mut saved = self.saved.lock().expect("no queue thread panics");
            saved.changed = true;
            saved.dropped.append(&mut dropped);
        }
        Written {
            operations,
            reports,
        }
    }

    /// [`Shared::write_saved`] for a change on the window's call, on a queue
    /// thread of its own. The next write tries again what fails here, and
    /// the last one, at Exit, tells the window.
    fn write_later(self: &Arc<Self>) {
        let shared = Arc::clone(self);
        self.spawn(move || {
            shared.write_saved();
        });
    }
}

/// Every operation with its place in the window's order, and each retry in
/// the operation that lists its files.
fn rows(operations: &Operations) -> Vec<((u8, u64), Operation)> {
    let (grants, _) = operations.admission();
    let mut retries = Vec::new();
    let mut rows = Vec::new();
    let rows_of = (operations.by_id.iter()).filter(|(_, one)| !one.is_hidden());
    for (&id, operation) in rows_of {
        let (place, shown) = snapshot(id, operation, operations, &grants);
        let Some(retry) = &operation.retry else {
            rows.push((place, shown));
            continue;
        };
        let retrying = Retrying {
            id,
            how: retry.how,
            files: Arc::clone(&retry.files),
            state: shown.state,
            retried: operation.retried,
            as_administrator: retry.as_administrator,
        };
        retries.push((retry.parent, place, retrying, shown.devices));
    }
    let row_of: HashMap<OperationId, usize> = (rows.iter().enumerate())
        .map(|(row, (_, operation))| (operation.id, row))
        .collect();
    for (parent, of_retry, retry, devices) in retries {
        let Some(&row) = row_of.get(&parent) else {
            continue;
        };
        let (place, operation) = &mut rows[row];
        if !matches!(retry.state, State::Ended(_) | State::Interrupted) {
            *place = of_retry.min(*place);
        }
        operation.retries.push(retry);
        operation.devices.extend(devices);
    }
    rows
}

fn snapshot(
    id: OperationId,
    operation: &Tracked,
    operations: &Operations,
    grants: &Grants<'_>,
) -> ((u8, u64), Operation) {
    let (place, state) = match &operation.phase {
        _ if operation.is_wanted() => (operation.waiting_row(id), State::Preparing),
        Phase::Receiving | Phase::Asking | Phase::Preparing => {
            (operation.waiting_row(id), State::Preparing)
        }
        Phase::Behind(_) => (
            (1, u64::MAX),
            State::Waiting {
                on: vec![operations.shown_by(id)],
                reason: if operation.paused {
                    Wait::Paused
                } else {
                    Wait::Disk
                },
                total: None,
                short: None,
                silent: None,
            },
        ),
        Phase::Cancelling => {
            let end = (operation.cancelled.as_ref()).expect("a cancel gives the first end");
            ((2, id.0), State::Ended(Arc::clone(end)))
        }
        Phase::Prepared(ready) => ((2, id.0), State::Prepared(ready.prepared)),
        Phase::Compared { review, .. } => (
            (2, id.0),
            State::Compared(Arc::downgrade(&review.comparison)),
        ),
        Phase::Queued(run) => {
            let place = operations
                .priorities
                .iter()
                .rev()
                .position(|priority| priority.id == id)
                .map_or(
                    operations.priorities.len() as u64 + run.started.unwrap_or(run.order),
                    |rank| rank as u64,
                );
            if let Some(end) = &operation.cancelled {
                // Its threads end by themselves, which the window does not show.
                ((2, id.0), State::Ended(Arc::clone(end)))
            } else if run.started.is_none() {
                let mut on: Vec<OperationId> = Vec::new();
                let mut silent = None;
                let reason = if operation.editing {
                    Wait::Edit
                } else if operation.paused {
                    Wait::Paused
                } else {
                    for &other in run.parts.iter().flat_map(|part| &part.on) {
                        let shown = operations.shown_by(other);
                        // The window shows a cancelled operation as ended, so
                        // the wait names the drive that it still ends on.
                        match (operations.by_id.get(&other))
                            .filter(|holder| holder.cancelled.is_some())
                        {
                            Some(holder) => silent = silent.or_else(|| holder.silent()),
                            None if !on.contains(&shown) => on.push(shown),
                            None => {}
                        }
                    }
                    Wait::Disk
                };
                (
                    operation.waiting_row(id),
                    State::Waiting {
                        on,
                        reason,
                        total: operation.total,
                        short: (operation.claim.as_ref())
                            .filter(|_| operation.measured.short)
                            .map(|claim| claim.drive.clone()),
                        silent,
                    },
                )
            } else {
                let progress = &operation.progress;
                let yielded = run
                    .parts
                    .iter()
                    .filter(|part| !matches!(part.state, PartState::Ended))
                    .all(|part| match part.state {
                        PartState::Admitted => part.pause.snapshot().1,
                        PartState::Still(_) | PartState::Ending => false,
                        _ => true,
                    });
                // While another part of the operation moves, the operation
                // does not wait.
                let moves = (run.parts.iter())
                    .any(|part| matches!(part.state, PartState::Admitted | PartState::Ending));
                let waiting_for = (run.parts.iter())
                    .filter(|_| !moves)
                    .find_map(|part| match &part.state {
                        PartState::Still(kept) => kept.locations.first(),
                        _ => None,
                    })
                    .map(|location| location.name.clone());
                let running = Running {
                    phase: run.phase,
                    items: progress.items(),
                    bytes: progress.bytes(),
                    calls: progress.calls(),
                    passed: progress.passed(),
                    failures: progress.failures(),
                    total: operation.total,
                    renames: operation.renames,
                    paused: operation.paused,
                    yielded,
                    waiting_for,
                    current: progress.current().map(|file| current(&file)),
                };
                ((0, place), State::Running(running))
            }
        }
        Phase::Away(away) => (
            operation.waiting_row(id),
            State::Running(Running {
                phase: away.phase,
                items: away.progress.items(),
                bytes: away.progress.bytes(),
                calls: away.progress.calls(),
                passed: away.progress.passed(),
                failures: away.progress.failures(),
                total: operation.total,
                renames: operation.renames,
                paused: operation.paused,
                yielded: false,
                waiting_for: (away.missed.first().filter(|_| away.named))
                    .map(|missed| missed.location.name.clone()),
                current: None,
            }),
        ),
        Phase::Ended(outcome) => ((2, id.0), State::Ended(Arc::clone(outcome))),
        Phase::Interrupted(_) => ((2, id.0), State::Interrupted),
    };
    let request = Arc::clone(&operation.request);
    let folder = operation.folder.clone();
    (
        place,
        Operation {
            id,
            request,
            folder,
            state,
            restored: operation.restored,
            asks: match &operation.phase {
                Phase::Compared { .. } => true,
                Phase::Interrupted(restored) => {
                    matches!(*operation.request, Request::Synchronize { .. }) && !restored.committed
                }
                _ => {
                    matches!(*operation.request, Request::Synchronize { .. })
                        && operation.rest.is_some()
                        && operation.synchronize.is_none()
                }
            },
            can_continue: operations.can_continue(id),
            removed: operation.removed,
            editable: operation.is_editable(),
            devices: devices(id, operation, grants),
            retries: Vec::new(),
        },
    )
}

/// The disks of the operation `id` as its transfers stand to them now. Of a
/// transfer that does not answer it leaves out those that others can use.
fn devices(id: OperationId, operation: &Tracked, grants: &Grants<'_>) -> Vec<Device> {
    if operation.cancelled.is_some() {
        return Vec::new();
    }
    let cancelled = operation.is_cancelled();
    let mut compares = false;
    let used: Vec<(&Location, Hold)> = match &operation.phase {
        Phase::Prepared(ready) => (ready.work.iter())
            .flat_map(|(plan, _)| plan.uses())
            .map(|location| (location, Hold::Awaited))
            .collect(),
        Phase::Queued(run) => {
            compares = run.phase == crate::RunningPhase::Comparing;
            (run.parts.iter())
                .filter_map(|part| part.uses(cancelled))
                .flat_map(|(plan, hold)| {
                    let beside = if hold == Hold::Held {
                        Hold::Beside
                    } else {
                        hold
                    };
                    (plan.locations.iter().map(move |location| (location, hold)))
                        .chain(plan.beside.iter().map(move |location| (location, beside)))
                })
                .collect()
        }
        Phase::Away(away) => (away.missed.iter())
            .filter(|_| away.named)
            .map(|missed| (&missed.location, Hold::Silent))
            .collect(),
        Phase::Receiving
        | Phase::Behind(_)
        | Phase::Asking
        | Phase::Cancelling
        | Phase::Preparing
        | Phase::Compared { .. }
        | Phase::Ended(_)
        | Phase::Interrupted(_) => Vec::new(),
    };
    let paused = operation.paused && !cancelled;
    (used.into_iter())
        .flat_map(|(location, hold)| location.devices(if paused { Hold::Awaited } else { hold }))
        .map(|device| Device {
            access: if compares {
                crate::Access::Read
            } else {
                device.access
            },
            blocks: grants.blocks(id, &device.disk),
            ..device
        })
        .collect()
}

fn current(file: &CurrentFile) -> Current {
    Current {
        source: PathBuf::from(OsString::from_wide(&file.source)),
        destination: file.destination.as_deref().map(plain),
        done: file.done(),
        size: file.size,
    }
}

/// The operations that take their sources if they delete, move or rename
/// them, each with whether it has ended: every one that prepares or was
/// submitted and has not been released. One that ended before it was
/// submitted, refused or cancelled, changed nothing and takes nothing. A
/// rename takes its old names only once it has ended, because until then each
/// row stays until it has its new name.
fn takers(operations: &Operations) -> Vec<(OperationId, Arc<Request>, bool)> {
    let takes = |operation: &Tracked| {
        operation.takes || matches!(operation.phase, Phase::Preparing | Phase::Prepared(_))
    };
    (operations.by_id.iter())
        .filter(|(_, operation)| takes(operation))
        .map(|(&id, operation)| {
            let ended = matches!(operation.phase, Phase::Ended(_));
            (id, Arc::clone(&operation.request), ended)
        })
        .filter(|(_, request, ended)| *ended || !matches!(**request, Request::Rename { .. }))
        .collect()
}

struct Execution<'a> {
    settings: &'a SpeedSettings,
    /// For the second process that runs a retry, and for a batch rename, which
    /// looks for its entries at temporary names.
    request: &'a Request,
    retry: Option<&'a Rerun>,
    cancel: &'a Arc<AtomicBool>,
    closing: &'a AtomicBool,
    pause: &'a Pause,
    reach: &'a Reach,
    progress: &'a Progress,
    io: &'a IoThreads,
    index: &'a dyn Index,
    kept: &'a Kept,
    /// The bytes that the operations before this one will still write to the
    /// volume that the volume part of an identity names.
    ahead: &'a dyn Fn(&[u16]) -> u64,
    /// Takes the total of an operation that learns it while it runs.
    count: &'a dyn Fn(Total),
    /// Set in the second process, which runs with administrator rights.
    held: Option<&'a administrator::Sources>,
}

/// Lists the entries that prepare left out of the work. One that it could not
/// read counts as an item done that failed.
fn not_in_work(failures: Vec<Listed>, progress: &Progress) -> Vec<Listed> {
    let items = failures.iter().filter(|failure| failure.reason.is_item());
    progress.add_items(items.count() as u64);
    let mut listed = Vec::with_capacity(failures.len());
    for failure in failures {
        progress.list(&mut listed, failure);
    }
    listed
}

/// Runs a part of an operation on its own thread, with its workers.
fn run(start: Start, execution: &Execution<'_>) -> Done {
    let Execution {
        settings,
        retry,
        cancel,
        closing,
        pause,
        reach,
        progress,
        io,
        ..
    } = *execution;
    let deleting = Deleting {
        workers: settings.delete_workers.get(),
        cancel,
        closing,
        until: None,
        pause,
        progress,
        io,
    };
    let Start {
        work,
        failures,
        choice,
        run,
    } = start;
    if cancel.load(Ordering::Relaxed) {
        return Done::ended(End::Cancelled);
    }
    let mut listed = not_in_work(failures, progress);
    let rule = Rule { choice, run };
    let mut left = Vec::new();
    let mut reached = Vec::new();
    let mut end = None;
    let mut shortfalls = Shortfalls::default();
    let mut renamed = Vec::new();
    match work {
        Work::Compare(_) => unreachable!("the queue handles comparison before execution"),
        Work::Synchronize(review) => {
            return Done {
                outcome: run_synchronization(*review, rule, execution),
                left,
                reached,
                lost: Vec::new(),
                cut: false,
                review: None,
            };
        }
        Work::Update(updating) => return update(*updating, rule, execution),
        Work::Administrator(session) => return administrator::follow(*session, rule, execution),
        Work::Delete {
            entries,
            missing,
            late,
        } => {
            // A selected entry that no longer exists counts as deleted.
            progress.add_items(missing);
            let until = match run {
                Run::First { .. } => None,
                Run::Continue { started, .. } => started,
            };
            let (failed, done) = walk::delete(entries, late, &Deleting { until, ..deleting });
            listed.extend(failed);
            reached = done;
        }
        Work::DeleteAgain { files, branches } => {
            let (failed, done) = walk::delete_again(&files, branches, &deleting);
            listed.extend(failed);
            reached = done;
        }
        Work::Transfer(transfer) => {
            let moving = transfer.moving;
            let copied = run_transfer(*transfer, rule, execution, None);
            listed.extend(copied.listed);
            left = copied.left;
            reached = copied.reached;
            end = copied.end;
            shortfalls = copied.shortfalls;
            if let Some(retry) = retry
                && moving
                && !reach.is_lost()
            {
                if let Some(held) = execution.held {
                    held.release(&reached);
                }
                for failed in delete_emptied(retry, &reached, execution) {
                    progress.add_items(1);
                    progress.list(&mut listed, failed);
                }
            }
        }
        Work::Rename {
            path,
            from,
            to,
            name,
        } => {
            let _active = pause.enter(cancel);
            if cancel.load(Ordering::Relaxed) {
                return Done::ended(End::Cancelled);
            }
            // A name with a separator would move the entry instead of renaming
            // it.
            let one_name =
                !name.is_empty() && !name.contains(&BACKSLASH) && !name.contains(&u16::from(b'/'));
            let renamed = if one_name && !to.is_empty() {
                rename(&from, &to, Existing::Refuse).map_err(|error| error.code)
            } else {
                Err(ERROR_INVALID_NAME)
            };
            match renamed {
                Ok(()) => {
                    progress.add_items(1);
                    reached.push(PathBuf::from(OsString::from_wide(&path)));
                }
                Err(error) => {
                    let failed = failure(&path, error);
                    let place = plain(&to).parent().map(|folder| {
                        let name = OsString::from_wide(&name);
                        Place::new(&folder.into(), &failed.path, &name)
                    });
                    let failed = Listed {
                        to: place,
                        ..failed
                    };
                    progress.list(&mut listed, failed);
                }
            }
        }
        Work::Renames(batch) => {
            let (failed, done) = crate::renames::windows::run(*batch, cancel, pause, progress);
            listed.extend(failed);
            renamed = done;
            // An entry that Continue found at a temporary name and could not
            // place gets its old name back: no entry keeps a temporary name.
            if let (Run::Continue { .. }, Request::Rename { entries, .. }) =
                (run, execution.request)
            {
                listed.extend(crate::renames::windows::restore_temporaries(entries));
            }
        }
        Work::NewFolder { path, verbatim } => match create_folder(&verbatim, None) {
            Ok(()) => progress.add_items(1),
            Err(error) => progress.list(&mut listed, failure(&path, error.code)),
        },
    }
    let end = end.unwrap_or_else(|| {
        if cancel.load(Ordering::Relaxed) {
            End::Cancelled
        } else {
            End::Complete
        }
    });
    let mut outcome = Outcome::new(end, progress.items(), progress.bytes(), listed, shortfalls);
    outcome.renamed = renamed;
    Done {
        outcome,
        left,
        reached,
        lost: Vec::new(),
        cut: false,
        review: None,
    }
}

/// Deletes the source folders that a retried move emptied when it moved the
/// files `reached`, up to the selected entries, as the first run does for the
/// folders it moved. Returns those that it could not delete. It runs after a
/// cancel too, because nothing lists such a folder, and not after Exit,
/// because Continue does it.
fn delete_emptied(retry: &Rerun, reached: &[PathBuf], execution: &Execution<'_>) -> Vec<Listed> {
    let folders = (reached.iter()).filter_map(|path| Some((path.parent()?, None)));
    let branches = retry.branches(folders);
    if branches.is_empty() {
        return Vec::new();
    }
    let _active = execution.pause.enter(execution.cancel);
    let progress = Progress::default();
    let deleting = Deleting {
        workers: 1,
        cancel: execution.closing,
        closing: execution.closing,
        until: None,
        // Held as one step of the move, whose items do not count folders.
        pause: &Pause::default(),
        progress: &progress,
        io: execution.io,
    };
    let (failed, _) = walk::delete_again(&[], branches, &deleting);
    execution.progress.add_calls(progress.calls());
    (failed.into_iter())
        .map(|failed| Listed {
            to: retry.place_of(&failed.path),
            stayed: None,
            ..failed
        })
        .collect()
}

fn run_synchronization(
    review: crate::sync::windows::Review,
    rule: Rule,
    execution: &Execution<'_>,
) -> Outcome {
    let Execution {
        settings,
        cancel,
        pause,
        reach,
        progress,
        kept,
        ..
    } = *execution;
    let mut listed = Vec::new();
    let mut shortfalls = Shortfalls::default();
    let copied = || {
        let _active = pause.enter(cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(End::Cancelled);
        }
        review.current()?;
        // The copy reads only the folders in which the comparison found
        // something to copy. A copy of the others would read both trees
        // again only to pass every entry.
        let Total { items, bytes } = review.passed();
        progress.add_items(items);
        progress.leave(bytes);
        let Some(request) = review.copy_request(cancel, pause)? else {
            return Ok(None);
        };
        let index = review.index(pause);
        prepare(
            &request,
            &Preparation {
                settings,
                rule,
                index: &index,
                cancel,
                pause: Some(pause),
                retry: None,
                lost: &[],
            },
        )
        .map(Some)
        .map_err(|refusal| {
            if cancel.load(Ordering::Relaxed) {
                End::Cancelled
            } else {
                End::Refused(refusal)
            }
        })
    };
    let ready = match copied() {
        Ok(ready) => ready,
        Err(end) => {
            return Outcome::new(end, progress.items(), progress.bytes(), listed, shortfalls);
        }
    };
    let (failures, work) = ready
        .map(|ready| (ready.failures, ready.work))
        .unwrap_or_default();
    listed.extend(not_in_work(failures, progress));
    listed.extend(not_in_work(review.unplaced_listed(), progress));
    for (_, work) in work {
        if cancel.load(Ordering::Relaxed) || reach.is_lost() {
            break;
        }
        let Work::Transfer(mut transfer) = work else {
            unreachable!("a copy prepares only transfer work");
        };
        // An entry that is gone since the comparison needs no copy, as one
        // deeper in the source, which the copy does not meet.
        let gone = std::mem::take(&mut transfer.missing);
        progress.add_items(gone.len() as u64);
        kept.meet(&transfer.drives);
        let synchronizing = Synchronizing {
            omitted: review.omitted(),
            listings: None,
        };
        let copied = run_transfer(*transfer, rule, execution, Some(synchronizing));
        listed.extend(copied.listed.into_iter().filter(is_of_synchronization));
        shortfalls.add(copied.shortfalls);
        if let Some(end) = copied.end {
            return Outcome::new(end, progress.items(), progress.bytes(), listed, shortfalls);
        }
    }
    let end = if cancel.load(Ordering::Relaxed) {
        End::Cancelled
    } else if !reach.is_lost() {
        delete_extras(&review, execution, &mut listed)
    } else {
        End::Complete
    };
    Outcome::new(end, progress.items(), progress.bytes(), listed, shortfalls)
}

/// Whether a synchronization lists `entry`, which its copy lists. What it
/// skips stands at the destination as the source has it.
fn is_of_synchronization(entry: &Listed) -> bool {
    !matches!(entry.reason, Reason::Skipped(_))
}

/// Deletes the extras of `review` once all else stands at the destination.
fn delete_extras(
    review: &crate::sync::windows::Review,
    execution: &Execution<'_>,
    listed: &mut Vec<Listed>,
) -> End {
    let Execution {
        cancel,
        pause,
        progress,
        io,
        ..
    } = *execution;
    if !review.deletes() {
        if review.keeps_extras {
            progress.list(listed, review.extras_kept());
        }
        return End::Complete;
    }
    let _active = pause.enter(cancel);
    match review.verify_output(cancel, pause, io) {
        Err(end) => end,
        Ok(false) => {
            progress.list(listed, review.extras_kept());
            End::Complete
        }
        Ok(true) => {
            let (removed, end) = review.remove_extras(cancel, pause, io, progress);
            listed.extend(removed);
            end
        }
    }
}

/// Runs an [`Update`]. After a copy, Mirror compares the folders, and only when
/// the copy met an extra. It takes from the copy the folders that the copy
/// listed on both sides, so it lists none of them a second time, and the delete
/// checks each extra again.
fn update(mut updating: Update, rule: Rule, execution: &Execution<'_>) -> Done {
    let Execution {
        cancel,
        pause,
        reach,
        progress,
        io,
        index,
        ..
    } = *execution;
    let compare = |roots: Box<crate::sync::windows::Roots>| {
        let _active = pause.enter(cancel);
        (roots.compare(index, cancel, pause, io)).map_err(|end| match end {
            // It goes on when the drive is back.
            End::Refused(Refusal::ComparisonFailed(error)) if reach.loses(error) => End::Complete,
            end => end,
        })
    };
    // The index gives both trees in less time than one listing takes. One that
    // runs again copies first, because the person may have to look at what is
    // to be deleted, and the copy does not need the answer.
    if !updating.asks
        && let Some(roots) = updating.roots.take_if(|roots| roots.ask(index))
    {
        return match compare(roots) {
            Ok(review) => Done {
                review: Some(Box::new(review)),
                ..Done::ended(End::Complete)
            },
            Err(end) => Done {
                left: updating.transfer.left(),
                ..Done::ended(end)
            },
        };
    }
    let mirrored = updating.roots.filter(|roots| roots.mirrors());
    // The person who looks at the comparison must see the folders as they are
    // after the copy, and not what the copy still had to do.
    let listings = (mirrored.is_some() && !updating.asks).then(Mutex::default);
    let synchronizing = Synchronizing {
        omitted: &BTreeSet::new(),
        listings: listings.as_ref(),
    };
    let copied = run_transfer(updating.transfer, rule, execution, Some(synchronizing));
    let mut listed: Vec<Listed> = (copied.listed.into_iter())
        .filter(is_of_synchronization)
        .collect();
    let mut end = copied.end.unwrap_or(End::Complete);
    let mut reviewed = None;
    if end == End::Complete
        && copied.met_extras
        && !cancel.load(Ordering::Relaxed)
        && !reach.is_lost()
        && let Some(mut roots) = mirrored
    {
        if let Some(listings) = listings {
            roots.give(listings.into_inner().expect("no worker panics"));
        }
        end = match compare(roots) {
            // The source had entries when the person chose Mirror.
            Ok(review) if review.empties() => End::Refused(Refusal::SynchronizationChanged),
            Ok(review) if updating.asks && review.deletes() => {
                reviewed = Some(Box::new(review));
                End::Complete
            }
            Ok(review) => {
                (execution.count)(review.total());
                delete_extras(&review, execution, &mut listed)
            }
            Err(end) => end,
        };
    }
    if cancel.load(Ordering::Relaxed) {
        end = End::Cancelled;
        reviewed = None;
    }
    Done {
        outcome: Outcome::new(
            end,
            progress.items(),
            progress.bytes(),
            listed,
            copied.shortfalls,
        ),
        left: copied.left,
        reached: copied.reached,
        lost: Vec::new(),
        cut: false,
        review: reviewed,
    }
}

/// Whether an interrupted move took `gone` to its folder below `destination`:
/// an entry of the name that it was to get stands there, and is no file that
/// the run left half-written.
fn has_arrived(
    gone: &Gone,
    destination: &Arc<Target>,
    rule: Rule,
    execution: &Execution<'_>,
) -> bool {
    let Execution { pause, cancel, .. } = *execution;
    let mut page = Vec::new();
    if !gone.below.names.is_empty() {
        let folder = (gone.below.names.iter())
            .fold(destination.verbatim.clone(), |path, name| join(&path, name));
        // A folder that is missing is not created only to look into it.
        if !is_folder_path(&folder) {
            return false;
        }
        page = vec![0u64; LISTING_WORDS];
    }
    let Ok(target) = destination.below(&gone.below.names, pause, cancel, &mut page) else {
        return false;
    };
    let names = target.names.lock().expect("no worker panics");
    // A retry that was cut and not continued can have moved the entry. What
    // stood there before that retry is another entry of its name.
    let cut = match rule.run {
        Run::First { .. } => gone.before.and_then(|before| before.unfinished),
        Run::Continue { .. } => None,
    };
    let is_whole = |holder: Holder| match holder {
        Holder::Found(found) => {
            (found.kind != Kind::File || !found.has_mark())
                && cut.is_none_or(|cut| found.is_from(cut))
        }
        _ => true,
    };
    let numbered =
        |is_folder| (names.numbered(&gone.name, is_folder)).any(|(_, holder)| is_whole(holder));
    let keeps_both = rule.choice == Some(Policy::KeepBoth);
    // What a retry with Keep both finds at the plain name is the file to
    // keep.
    let plain = !keeps_both || gone.before.is_none_or(|before| before.arrived);
    (plain && names.get(&gone.name).is_some_and(is_whole))
        || (keeps_both && (numbered(false) || numbered(true)))
}

/// Runs a copy or a move, or the copy of a synchronization, which is
/// `synchronizing`.
fn run_transfer(
    transfer: Transfer,
    rule: Rule,
    execution: &Execution<'_>,
    synchronizing: Option<Synchronizing<'_>>,
) -> Copied {
    let Execution {
        cancel,
        closing,
        pause,
        reach,
        progress,
        io,
        index,
        kept,
        ahead,
        ..
    } = *execution;
    let active = pause.enter(cancel);
    let mut done = Copied {
        listed: Vec::new(),
        left: Vec::new(),
        reached: Vec::new(),
        end: None,
        shortfalls: Shortfalls::default(),
        met_extras: false,
    };
    let destination = Arc::clone(&transfer.destination);
    let room = Arc::clone(&transfer.room);
    let fits = room.fits.get_or_init(pause, cancel, || {
        Arc::new(room.admit(&destination.received, transfer.target.max_file, ahead))
    });
    if let Some(refusal) =
        (fits.refusal).filter(|_| transfer.is_alone && !cancel.load(Ordering::Relaxed))
    {
        done.left = transfer.left();
        done.end = Some(End::Refused(refusal));
        return done;
    }
    let mut page = vec![0u64; LISTING_WORDS];
    let mut is_known = true;
    let target = destination.target.get_or_init(pause, cancel, || {
        is_known = false;
        if cancel.load(Ordering::Relaxed) {
            return Err(End::Cancelled);
        }
        let received = &destination.received;
        let unreadable = |error| End::Refused(Refusal::DestinationUnreadable(error));
        let mut made = false;
        let mut verbatim = received.verbatim.clone();
        for name in &received.missing {
            if cancel.load(Ordering::Relaxed) {
                return Err(End::Cancelled);
            }
            verbatim = join(&verbatim, name);
            made = match create_folder(&verbatim, None) {
                Ok(()) => true,
                Err(error) if error.code == ERROR_ALREADY_EXISTS && is_folder_path(&verbatim) => {
                    false
                }
                Err(error) => return Err(unreadable(error.code)),
            };
        }
        let names = if made {
            Names::default()
        } else if received.missing.is_empty() {
            received
                .names(&mut page, || cancel.load(Ordering::Relaxed))
                .map_err(unreadable)?
        } else {
            open_entry(&verbatim, Access::List, Reparse::Open)
                .map_err(|error| error.code)
                .and_then(|folder| {
                    read_names(&folder, &mut page, || cancel.load(Ordering::Relaxed))
                })
                .map_err(unreadable)?
        };
        let mut target = Target::new(verbatim, names, made);
        if execution.held.is_some() {
            target = target.hold().map_err(unreadable)?;
        }
        Ok(Arc::new(target))
    });
    // A cancel stops the listing of the destination as an error does.
    if cancel.load(Ordering::Relaxed) {
        done.end = Some(End::Cancelled);
        return done;
    }
    let target = match target {
        Ok(target) => target,
        Err(end) => {
            done.left = transfer.left();
            done.end = match end {
                End::Refused(Refusal::DestinationUnreadable(error)) if reach.loses(error) => None,
                end => Some(end),
            };
            return done;
        }
    };
    if is_known {
        target.renew(&mut page, || {
            pause.wait(cancel);
            cancel.load(Ordering::Relaxed)
        });
    }
    let Transfer {
        missing,
        renamed,
        copied,
        places,
        moving,
        plan,
        local,
        drives,
        target: target_volume,
        ..
    } = transfer;
    let mut fitting = Vec::with_capacity(copied.len());
    for (source, place) in copied.into_iter().zip(places) {
        if fits.entries[place] == Some(NoFit::NoSpace) {
            let entry = &room.entries[place];
            progress.leave(entry.total.map_or(0, |total| total.bytes));
            let failed = without_room(&source, entry);
            progress.list(&mut done.listed, failed);
        } else {
            fitting.push(source);
        }
    }
    let copied = fitting;
    // After a crash Continue meets exactly the entries that already moved; on
    // a first run the engine knows it moved nothing, so a source gone
    // meanwhile is never reported as moved.
    let continued = moving && !matches!(rule.run, Run::First { .. });
    // The folder that held an entry must be there too, because another drive
    // can have the letter of the one that held it. Many entries share it, and
    // on a share each look at it asks the server.
    let mut folders = HashMap::new();
    let mut is_there =
        |folder: &Path| *(folders.entry(folder.to_path_buf())).or_insert_with(|| folder.is_dir());
    // A retried move deletes the folders that it empties, up to the selected
    // entry. So the folder to look at is the one that holds that entry.
    let selected = (execution.retry)
        .map(|retry| again::Paths::of(retry.selected.iter().map(PathBuf::as_path)));
    // Whether a location went away, asked once, for the first entry that did
    // not arrive: nothing is then known to be gone.
    let mut lost = None;
    for gone in missing {
        let left = gone.left();
        let holder = match &selected {
            Some(selected) => selected.holder(&left.path),
            None => left.path.parent(),
        };
        // A retry that was cut and not continued can have moved it too.
        let was_cut = (gone.before).is_some_and(|before| before.unfinished.is_some());
        let asked = continued || (moving && was_cut);
        let arrived = asked
            && !cancel.load(Ordering::Relaxed)
            && holder.is_some_and(&mut is_there)
            && has_arrived(&gone, &target, rule, execution);
        // A cancel stops the look at the destination, so an entry that it did
        // not find there can have arrived. So can one whose drive went away:
        // the transfer meets it again when the drive is back. A first run
        // looks at nothing, and knows that the entry is gone.
        if asked
            && !arrived
            && (cancel.load(Ordering::Relaxed)
                || *lost.get_or_insert_with(|| reach.loses(ERROR_FILE_NOT_FOUND)))
        {
            done.left.push(left);
            continue;
        }
        progress.add_items(1);
        if !arrived {
            let failed = left.listed(Reason::Failed(ERROR_FILE_NOT_FOUND));
            progress.list(&mut done.listed, failed);
        } else if gone.before.is_some() {
            done.reached.push(left.path);
        }
    }
    drop(active);
    if !renamed.is_empty() {
        let moves = Moving {
            rule,
            cancel,
            pause,
            reach,
            progress,
        };
        let identity = &destination.received.identity;
        let moved = move_by_rename(renamed, &target, identity, &moves);
        done.listed.extend(moved.listed);
        done.left.extend(moved.left);
        done.reached.extend(moved.reached);
    }
    if cancel.load(Ordering::Relaxed) || reach.is_lost() {
        let entries = copied.iter().map(Source::left);
        done.left.extend(entries);
    } else if !copied.is_empty() {
        let copying = Copying {
            plan,
            rule,
            moving,
            target: target_volume,
            cancel,
            closing,
            pause,
            reach,
            progress,
            io,
            index,
            kept,
            drives: &drives,
            roomy: fits.roomy,
            synchronizing,
            local,
        };
        let copied = copy(copied, target, &copying);
        done.listed.extend(copied.listed);
        done.left.extend(copied.left);
        done.reached.extend(copied.reached);
        done.end = copied.end;
        done.shortfalls = copied.shortfalls;
        done.met_extras = copied.met_extras;
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_plan::Layout;
    use crate::volumes::{CopyPlan, VolumeClass};

    fn shared() -> Shared {
        Shared {
            next_id: AtomicU64::new(0),
            loaded: 0,
            listing: Mutex::default(),
            operations: Mutex::default(),
            wake: Box::new(|| {}),
            index: Box::new(Gozlerd),
            kept: Kept::default(),
            elevate: OnceLock::new(),
            saved_path: PathBuf::new(),
            saved: Mutex::default(),
            writing: Mutex::default(),
            closing: AtomicBool::new(false),
            closed: Condvar::new(),
            threads: Mutex::default(),
        }
    }

    #[test]
    fn operation_ids_can_be_reserved_while_engine_state_is_locked() {
        let queue = Arc::new(Queue {
            shared: Arc::new(shared()),
        });
        let locked = queue.shared.lock();
        let other = Arc::clone(&queue);
        let (sender, reserved) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = sender.send((other.reserve_id(), other.reserve_id()));
        });
        let answer = reserved.recv_timeout(std::time::Duration::from_secs(5));
        drop(locked);
        thread.join().unwrap();
        let (first, second) = answer.expect("reservation never waits for engine state");
        assert_eq!(first.id(), OperationId(0));
        assert_eq!(second.id(), OperationId(1));
        for (reserved, path) in [(first, "first"), (second, "second")] {
            queue.accept_reserved(
                reserved,
                Request::NewFolder {
                    path: PathBuf::from(path),
                },
                SpeedSettings::automatic(),
            );
        }
        assert_eq!(
            queue.operation(OperationId(0)).unwrap().request.as_ref(),
            &Request::NewFolder {
                path: PathBuf::from("first")
            }
        );
        assert_eq!(
            queue.operation(OperationId(1)).unwrap().request.as_ref(),
            &Request::NewFolder {
                path: PathBuf::from("second")
            }
        );
    }

    fn key(operation: u64, index: usize) -> TransferId {
        TransferId {
            operation: OperationId(operation),
            index,
        }
    }

    fn part(disks: &[u32], running: bool) -> Part {
        Part {
            paths: None,
            meets: Vec::new(),
            plan: Plan::new(
                disks
                    .iter()
                    .copied()
                    .map(crate::volumes::Disk::Number)
                    .collect(),
            ),
            pause: Arc::default(),
            watch: Watch::new(&Pause::default(), Instant::now()),
            state: if running {
                PartState::Admitted
            } else {
                PartState::Ready(Box::new(Start {
                    work: Work::NewFolder {
                        path: Vec::new(),
                        verbatim: Vec::new(),
                    },
                    failures: Vec::new(),
                    choice: None,
                    run: Run::First { started: None },
                }))
            },
            on: vec![OperationId(1)],
            displaced: false,
            named: false,
        }
    }

    fn tracked(id: u64, running: bool) -> Tracked {
        Tracked::new(
            Arc::new(Request::Copy {
                policy: crate::Policy::default(),
                sources: Vec::new(),
                destination: crate::Destination::Folder(PathBuf::new()),
                left_out: Vec::new(),
            }),
            SpeedSettings::automatic(),
            Phase::Queued(Scheduled {
                phase: crate::RunningPhase::Executing,
                parts: vec![part(&[1], running)],
                order: id,
                started: running.then_some(id),
                rule: Rule {
                    choice: None,
                    run: Run::First { started: None },
                },
                completion: Arc::new(Mutex::new(Completion {
                    remaining: 1,
                    lost: Vec::new(),
                    left: Vec::new(),
                    reached: Vec::new(),
                    listed: Vec::new(),
                    end: End::Complete,
                    shortfalls: Shortfalls::default(),
                    renamed: Vec::new(),
                    cut: false,
                    named: false,
                })),
            }),
        )
    }

    /// [`tracked`], with one transfer on `disks`.
    fn on(id: u64, disks: &[u32], running: bool) -> Tracked {
        let mut operation = tracked(id, running);
        scheduled(&mut operation).parts = vec![part(disks, running)];
        operation
    }

    /// A retry of files of the operation 0 that needs `disks`.
    fn retrying(id: u64, disks: &[u32]) -> Tracked {
        let mut operation = on(id, disks, false);
        let files = (Vec::new(), Retry::Again);
        let retry = Rerun::new(OperationId(0), files, &operation.request, &[]);
        operation.retry = Some(Arc::new(retry));
        operation
    }

    fn queued<const N: usize>(listed: [(u64, Tracked); N]) -> Operations {
        Operations {
            by_id: (listed.into_iter())
                .map(|(id, operation)| (OperationId(id), operation))
                .collect(),
            ..Operations::default()
        }
    }

    /// Puts `operation` in the queue as the end of its prepare does, at its
    /// place and on the disks it has. It reads and changes these files.
    fn enter(
        operations: &mut Operations,
        (id, mut operation): (u64, Tracked),
        [read, changed]: [&str; 2],
    ) {
        let path = |path: &str| crate::identity::Identity::new(path.encode_utf16().collect());
        let mut paths = Paths::default();
        paths.read(&path(read));
        paths.change(&path(changed));
        let work = Work::NewFolder {
            path: Vec::new(),
            verbatim: Vec::new(),
        };
        let ready = Ready {
            prepared: crate::Prepared {
                entries: 1,
                total: None,
            },
            work: vec![(first(&operation).plan.clone(), work)],
            failures: Vec::new(),
            claim: None,
            counting: None,
            paths: Some(Arc::new(paths)),
            resolved: None,
            aside: Aside::default(),
        };
        operation.place = operation.order();
        operation.phase = Phase::Preparing;
        operations.by_id.insert(OperationId(id), operation);
        shared().enqueue(operations, OperationId(id), ready);
    }

    /// The operations that the first transfer of `id` waits for.
    fn waits(operations: &Operations, id: u64) -> Vec<u64> {
        let on = &first(&operations.by_id[&OperationId(id)]).on;
        on.iter().map(|other| other.0).collect()
    }

    /// Schedules, and returns the transfers that start.
    fn admitted(shared: &Shared, operations: &mut Operations) -> Vec<TransferId> {
        let turn = shared.schedule(operations);
        turn.starts.iter().map(|start| start.id).collect()
    }

    /// The first transfer of `id`, which has to stop, is quiet.
    fn stop(operations: &mut Operations, id: u64) {
        let operation = operations.by_id.get_mut(&OperationId(id)).unwrap();
        let part = &mut scheduled(operation).parts[0];
        assert!(matches!(part.state, PartState::Admitted));
        assert!(part.pause.is_paused());
        part.state = PartState::Waiting;
    }

    fn end(operations: &mut Operations, id: u64) {
        operations.by_id.get_mut(&OperationId(id)).unwrap().phase =
            Phase::Ended(Arc::new(Outcome::ended(End::Complete)));
    }

    fn runs(operations: &Operations, id: u64) -> bool {
        let part = first(&operations.by_id[&OperationId(id)]);
        matches!(part.state, PartState::Admitted) && !part.pause.is_paused()
    }

    fn scheduled(operation: &mut Tracked) -> &mut Scheduled {
        let Phase::Queued(run) = &mut operation.phase else {
            panic!("queued")
        };
        run
    }

    fn first(operation: &Tracked) -> &Part {
        let Phase::Queued(run) = &operation.phase else {
            panic!("queued")
        };
        &run.parts[0]
    }

    /// The write of a long report takes a while, and an operation that shows as
    /// waiting or paused meanwhile turns the taskbar button yellow just before
    /// it ends.
    #[test]
    fn an_operation_shows_as_running_until_its_end_is_saved() {
        let mut operations = Operations::default();
        let mut operation = tracked(0, true);
        scheduled(&mut operation).parts[0].state = PartState::Ending;
        operations.by_id.insert(OperationId(0), operation);
        let operation = &operations.by_id[&OperationId(0)];
        let (grants, _) = operations.admission();
        let (_, shown) = snapshot(OperationId(0), operation, &operations, &grants);
        let State::Running(running) = shown.state else {
            panic!("running")
        };
        assert!(running.is_active());
    }

    /// The next copy must not be promised room that the queue will use, and
    /// a copy must not count its own bytes, those of a later one or those of
    /// another drive. A retry goes first, so what waits behind it takes none
    /// of its room.
    #[test]
    fn the_room_of_a_copy_lacks_what_earlier_ones_will_still_write() {
        let volume = |n: u16| vec![n];
        let mut operations = Operations::default();
        for (id, running, on, net) in [
            (0, true, 1, 100),
            (1, false, 1, 20),
            (2, false, 1, 3),
            (3, false, 2, 7000),
            (4, false, 1, 500),
        ] {
            let mut operation = match id {
                4 => retrying(id, &[1]),
                _ => tracked(id, running),
            };
            operation.claim = Some(Claim {
                volume: volume(on),
                drive: PathBuf::new(),
                folder: Vec::new(),
                net,
                writes: net,
                gross: net,
            });
            operations.by_id.insert(OperationId(id), operation);
        }
        operations.by_id[&OperationId(0)]
            .progress
            .start_file(&[], None, 60);
        let ahead = |id: Option<u64>| operations.ahead(&volume(1), id.map(OperationId));
        assert_eq!(
            [Some(4), Some(1), Some(2), None].map(ahead),
            [40, 540, 560, 563]
        );
    }

    /// The operations share no disk that they hold, so only their files make
    /// one wait. A copy of a folder that an earlier one still fills would end
    /// complete with files missing, and one that waits for a paused operation
    /// would stand still for a reason that nobody sees.
    #[test]
    fn a_copy_waits_for_an_earlier_one_that_writes_what_it_reads() {
        let shared = shared();
        let mut operations = Operations::default();
        for (id, files) in [
            (0, [r"D:\photos", r"S:\photos"]),
            (1, [r"S:\Photos\2026", r"U:\2026"]),
            (2, [r"D:\photos", r"V:\photos"]),
        ] {
            enter(&mut operations, (id, on(id, &[id as u32], false)), files);
        }
        assert!(runs(&operations, 0) && runs(&operations, 2));
        assert_eq!(waits(&operations, 1), [0]);
        // The person changed the order of what waits, which numbers it again
        // from 0.
        scheduled(operations.by_id.get_mut(&OperationId(0)).unwrap()).order = 5;
        shared.schedule(&mut operations);
        assert_eq!(waits(&operations, 1), [0]);
        operations.by_id.get_mut(&OperationId(0)).unwrap().paused = true;
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
    }

    /// The entries that no other operation uses start at once, and those that an
    /// earlier copy still fills must wait also once the others started, or they
    /// end complete with files missing.
    #[test]
    fn a_part_waits_for_the_files_that_it_uses_itself() {
        let shared = shared();
        let mut operations = Operations::default();
        let fills = [r"D:\photos", r"S:\photos"];
        enter(&mut operations, (0, on(0, &[1], false)), fills);
        let reads = [r"S:\photos", r"U:\photos"];
        enter(&mut operations, (1, on(1, &[2], false)), reads);
        let second = operations.by_id.get_mut(&OperationId(1)).unwrap();
        scheduled(second).parts.push(part(&[3], false));
        assert_eq!(admitted(&shared, &mut operations), [key(1, 1)]);
        assert!(admitted(&shared, &mut operations).is_empty());
        assert_eq!(waits(&operations, 1), [0]);
        end(&mut operations, 0);
        assert_eq!(admitted(&shared, &mut operations), [key(1, 0)]);
    }

    /// An operation can get before a waiting copy after both are in the queue,
    /// or with other files than it had. A copy that then misses it ends
    /// complete with files missing, and one that waits for the files of
    /// before the edit stands still for nothing.
    #[test]
    fn a_copy_waits_for_one_that_gets_before_it_later() {
        const FILLS: [&str; 2] = [r"D:\photos", r"S:\photos"];
        const READS: [&str; 2] = [r"S:\photos", r"U:\photos"];
        const OTHER: [&str; 2] = [r"D:\music", r"V:\music"];

        let shared = shared();
        // The operation 0 has the disks 1 and 2 until it ends.
        let busy = || queued([(0, on(0, &[1, 2], true))]);
        let free = |operations: &mut Operations| {
            end(operations, 0);
            shared.schedule(operations);
        };

        let mut operations = busy();
        enter(&mut operations, (1, on(1, &[1], false)), READS);
        enter(&mut operations, (2, retrying(2, &[3])), FILLS);
        free(&mut operations);
        assert!(runs(&operations, 2), "a retry");
        assert_eq!(waits(&operations, 1), [2], "a retry");

        let mut operations = busy();
        enter(&mut operations, (1, on(1, &[1], false)), READS);
        enter(&mut operations, (2, on(2, &[2], false)), FILLS);
        scheduled(operations.by_id.get_mut(&OperationId(1)).unwrap()).order = 3;
        free(&mut operations);
        assert!(runs(&operations, 2), "a new order");
        assert_eq!(waits(&operations, 1), [2], "a new order");

        for (before, after, expected) in [(OTHER, FILLS, vec![1]), (FILLS, OTHER, vec![])] {
            let mut operations = busy();
            enter(&mut operations, (1, on(1, &[1], false)), before);
            enter(&mut operations, (2, on(2, &[2], false)), READS);
            let edited = operations.by_id.remove(&OperationId(1)).unwrap();
            enter(&mut operations, (1, edited), after);
            free(&mut operations);
            assert!(runs(&operations, 1), "an edit to {after:?}");
            assert_eq!(waits(&operations, 2), expected, "an edit to {after:?}");
        }
    }

    /// Two copies to one SSD can start together. When each leaves out the room
    /// of the other, a drive with room for one refuses both.
    #[test]
    fn of_two_copies_that_started_only_the_later_leaves_room_for_the_other() {
        let mut operations = queued([(0, tracked(0, true)), (1, tracked(1, true))]);
        for operation in operations.by_id.values_mut() {
            operation.claim = Some(Claim {
                volume: vec![1],
                drive: PathBuf::new(),
                folder: Vec::new(),
                net: 100,
                writes: 100,
                gross: 100,
            });
        }
        assert_eq!(
            [0, 1].map(|id| operations.ahead(&[1], Some(OperationId(id)))),
            [0, 100]
        );
    }

    #[test]
    fn snapshots_keep_manual_pause_separate_from_priority_yield() {
        let queue = Queue {
            shared: Arc::new(shared()),
        };
        let operation = tracked(1, true);
        first(&operation).pause.yield_to_priority(true);
        queue.shared.lock().by_id.insert(OperationId(1), operation);
        let flags = || {
            let snapshot = queue.operations();
            let State::Running(running) = &snapshot[0].state else {
                panic!("running")
            };
            (running.paused, running.yielded)
        };
        assert_eq!(flags(), (false, true));
        queue.set_paused(OperationId(1), true);
        assert_eq!(flags(), (true, true));
        queue.set_paused(OperationId(1), false);
        assert_eq!(flags(), (false, false));
    }

    #[test]
    fn priority_keeps_progress_and_returns_without_resuming_manual_pause() {
        let shared = shared();
        for manual in [false, true] {
            let mut operations = Operations::default();
            operations.by_id.insert(OperationId(1), tracked(1, true));
            operations.by_id.insert(OperationId(2), tracked(2, false));
            let mut unrelated = tracked(3, true);
            scheduled(&mut unrelated).parts[0].plan =
                Plan::new(vec![crate::volumes::Disk::Number(2)]);
            operations.by_id.insert(OperationId(3), unrelated);
            let original = operations.by_id.get_mut(&OperationId(1)).unwrap();
            original.progress.add_bytes(512);
            original.paused = manual;
            let displaced = operations
                .priority(OperationId(2), Some(OperationId(1)))
                .unwrap()
                .unwrap();
            assert_eq!(displaced, [key(1, 0)]);
            operations.put_first(OperationId(2), displaced);
            assert!(admitted(&shared, &mut operations).is_empty());
            assert!(!first(&operations.by_id[&OperationId(3)]).pause.is_paused());
            scheduled(operations.by_id.get_mut(&OperationId(1)).unwrap()).parts[0].state =
                PartState::Waiting;
            assert_eq!(admitted(&shared, &mut operations), [key(2, 0)]);
            operations.by_id.get_mut(&OperationId(2)).unwrap().phase =
                Phase::Ended(Arc::new(Outcome::ended(End::Complete)));
            assert!(admitted(&shared, &mut operations).is_empty());
            let original = &operations.by_id[&OperationId(1)];
            assert_eq!(original.progress.bytes(), 512);
            assert_eq!(first(original).pause.is_paused(), manual);
            assert_eq!(matches!(first(original).state, PartState::Waiting), manual);
        }
    }

    #[test]
    fn nested_priority_keeps_the_outer_yield_until_the_inner_job_ends() {
        let shared = shared();
        let mut operations = Operations::default();
        for id in 1..=3 {
            operations.by_id.insert(OperationId(id), tracked(id, true));
        }
        operations.put_first(OperationId(2), vec![key(1, 0)]);
        operations.put_first(OperationId(3), vec![key(1, 0), key(2, 0)]);
        shared.schedule(&mut operations);
        operations.by_id.get_mut(&OperationId(2)).unwrap().phase =
            Phase::Ended(Arc::new(Outcome::ended(End::Cancelled)));
        shared.schedule(&mut operations);
        assert!(first(&operations.by_id[&OperationId(1)]).pause.is_paused());
        operations.by_id.get_mut(&OperationId(3)).unwrap().phase =
            Phase::Ended(Arc::new(Outcome::ended(End::Complete)));
        shared.schedule(&mut operations);
        assert!(!first(&operations.by_id[&OperationId(1)]).pause.is_paused());
    }

    /// Cleanup only deletes. A cancelled copy that waited for its disks to do
    /// it would show Cancelling until the copies there end, and would leave
    /// its unfinished file when Exit comes first.
    #[test]
    fn a_cancelled_copy_cleans_up_while_others_have_its_disks() {
        let queue = Queue {
            shared: Arc::new(shared()),
        };
        {
            let mut operations = queue.shared.lock();
            *operations = queued([
                (1, on(1, &[1, 2], true)),
                (2, on(2, &[1], true)),
                (3, on(3, &[2], true)),
            ]);
            operations.put_first(OperationId(2), vec![key(1, 0)]);
            queue.shared.schedule(&mut operations);
            stop(&mut operations, 1);
        }
        queue.cancel(OperationId(1));
        let operations = queue.shared.lock();
        assert!(!first(&operations.by_id[&OperationId(1)]).pause.is_paused());
        assert!(runs(&operations, 2) && runs(&operations, 3));
    }

    /// Run first on the copy that Run first stopped must not leave both
    /// waiting for each other for ever.
    #[test]
    fn the_last_run_first_wins_and_the_other_copy_returns() {
        let shared = shared();
        let mut operations = queued([(1, on(1, &[1], true)), (2, on(2, &[1], false))]);
        let press = |operations: &mut Operations, id, before| {
            let displaced = operations.priority(OperationId(id), Some(OperationId(before)));
            operations.put_first(OperationId(id), displaced.unwrap().unwrap());
            shared.schedule(operations);
        };
        press(&mut operations, 2, 1);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(2, 0)]);
        press(&mut operations, 1, 2);
        stop(&mut operations, 2);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1) && !runs(&operations, 2));
        end(&mut operations, 1);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2));
    }

    /// A copy that is first but paused, or whose drive does not answer, must
    /// not keep the one that it stopped waiting beside a free disk.
    #[test]
    fn a_first_copy_that_cannot_go_on_holds_up_no_other() {
        let shared = shared();
        let mut operations = queued([(1, on(1, &[1], true)), (2, on(2, &[1, 9], true))]);
        operations.put_first(OperationId(2), vec![key(1, 0)]);
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        let pause = |operations: &mut Operations, paused| {
            operations.by_id.get_mut(&OperationId(2)).unwrap().paused = paused;
            shared.schedule(operations);
        };
        pause(&mut operations, true);
        stop(&mut operations, 2);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
        pause(&mut operations, false);
        stop(&mut operations, 1);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2) && !runs(&operations, 1));

        scheduled(operations.by_id.get_mut(&OperationId(2)).unwrap()).parts[0].state =
            PartState::Still(Plan::new(vec![crate::volumes::Disk::Number(9)]));
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));

        // Its drive goes away for a moment, and it prepares again.
        let back = operations.by_id.get_mut(&OperationId(2)).unwrap();
        back.place = back.order();
        back.phase = Phase::Preparing;
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
        let files = [r"S:\a", r"D:\a"];
        enter(&mut operations, (2, on(2, &[1, 9], false)), files);
        stop(&mut operations, 1);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2) && !runs(&operations, 1));
    }

    /// Were the waiting copies numbered anew, each would go before the copy
    /// that Run first stopped, which would then stand half done for all of
    /// them.
    #[test]
    fn a_copy_that_run_first_stopped_goes_on_before_those_that_wait() {
        let shared = shared();
        let mut operations = queued([
            (2, on(2, &[1], true)),
            (3, on(3, &[1], false)),
            (4, on(4, &[1], false)),
        ]);
        let [chosen, waiting] = [4, 3].map(OperationId);
        operations.move_waiting(chosen, Some(waiting)).unwrap();
        assert_eq!(operations.waiting(), [chosen, waiting]);

        let running = Some(OperationId(2));
        operations.move_waiting(chosen, running).unwrap();
        shared.schedule(&mut operations);
        stop(&mut operations, 2);
        assert_eq!(admitted(&shared, &mut operations), [key(4, 0)]);
        end(&mut operations, 4);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2) && !runs(&operations, 3));
    }

    /// [`on`], which the person paused while it ran.
    fn paused(id: u64, disks: &[u32]) -> Tracked {
        let mut operation = on(id, disks, true);
        operation.paused = true;
        scheduled(&mut operation).parts[0].state = PartState::Waiting;
        operation
    }

    /// A copy of hours that the person paused for a moment would otherwise
    /// wait until the one that took its disk meanwhile ends.
    #[test]
    fn a_resumed_copy_gets_its_disk_back_and_the_other_goes_on_after_it() {
        let queue = Queue {
            shared: Arc::new(shared()),
        };
        *queue.shared.lock() = queued([(1, paused(1, &[1])), (2, on(2, &[1], true))]);
        // No thread works on the other one, so it is quiet at once.
        queue.set_paused(OperationId(1), false);
        let mut operations = queue.shared.lock();
        assert!(runs(&operations, 1) && !runs(&operations, 2));
        end(&mut operations, 1);
        queue.shared.schedule(&mut operations);
        assert!(runs(&operations, 2));
    }

    /// Resume and Run first each stop the copy that the other one started. If
    /// both presses stayed valid, the two copies would wait for each other.
    #[test]
    fn the_last_press_wins_between_resume_and_run_first() {
        let shared = shared();
        let mut operations = queued([(1, on(1, &[1], true)), (2, on(2, &[1], false))]);
        let [resumed, chosen] = [1, 2].map(OperationId);
        let displaced = operations.priority(chosen, Some(resumed)).unwrap();
        operations.put_first(chosen, displaced.unwrap());
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(2, 0)]);

        operations.put_back(resumed);
        shared.schedule(&mut operations);
        stop(&mut operations, 2);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1) && !runs(&operations, 2));

        let displaced = operations.priority(chosen, Some(resumed)).unwrap();
        operations.put_first(chosen, displaced.unwrap());
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2) && !runs(&operations, 1));
        end(&mut operations, 2);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
    }

    /// The resumed copy needs a disk that an earlier copy has. A later copy
    /// that stopped at once for it would stand still beside its free disk.
    #[test]
    fn a_resumed_copy_stops_no_other_while_it_waits_itself() {
        let shared = shared();
        let mut operations = queued([
            (1, on(1, &[1], true)),
            (2, paused(2, &[1, 2])),
            (3, on(3, &[2], true)),
        ]);
        let resumed = OperationId(2);
        operations.by_id.get_mut(&resumed).unwrap().paused = false;
        operations.put_back(resumed);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1) && runs(&operations, 3));
        end(&mut operations, 1);
        shared.schedule(&mut operations);
        stop(&mut operations, 3);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 2) && !runs(&operations, 3));
    }

    /// The status bar keeps the end that shows at the press of Cancel, so a
    /// wrong count in it stays.
    #[test]
    fn a_cancelled_copy_counts_no_skipped_file_as_copied() {
        let operation = tracked(0, true);
        let progress = &operation.progress;
        progress.add_items(3);
        let mut listed = Vec::new();
        for name in ["a.txt", "b.txt"] {
            let skipped = Reason::Skipped(crate::Skipped::Exists);
            progress.list(&mut listed, Listed::new(PathBuf::from(name), skipped));
        }
        assert_eq!(operation.cut_short().completed, 1);
    }

    /// A copy of hours that a retry of one file stopped would end up behind
    /// another one that took its second disk meanwhile.
    #[test]
    fn a_displaced_copy_goes_on_before_a_third_one_that_waits_for_its_other_disk() {
        let shared = shared();
        let mut operations = queued([
            (1, on(1, &[1, 2], true)),
            (2, on(2, &[2], false)),
            (3, retrying(3, &[1])),
        ]);
        let turn = shared.schedule(&mut operations);
        assert!(turn.starts.is_empty());
        let stops: Vec<_> = turn.stops.iter().map(|&(id, _)| id).collect();
        assert_eq!(stops, [key(1, 0)]);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        end(&mut operations, 3);
        assert!(admitted(&shared, &mut operations).is_empty());
        assert!(runs(&operations, 1));
    }

    /// A paused retry that kept its disks would stop every copy there until
    /// the person thinks of it.
    #[test]
    fn a_paused_retry_lets_the_copies_run_until_it_goes_on() {
        let shared = shared();
        let mut operations = queued([(1, on(1, &[1], true)), (3, retrying(3, &[1]))]);
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        let pause = |operations: &mut Operations, paused| {
            operations.by_id.get_mut(&OperationId(3)).unwrap().paused = paused;
            shared.schedule(operations);
        };
        pause(&mut operations, true);
        stop(&mut operations, 3);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
        end(&mut operations, 1);
        operations.by_id.insert(OperationId(4), on(4, &[1], false));
        assert_eq!(admitted(&shared, &mut operations), [key(4, 0)]);
        pause(&mut operations, false);
        stop(&mut operations, 4);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 3) && !runs(&operations, 4));
    }

    /// A retry from a share that does not answer can wait for days, and must
    /// not hold up the copies on its other disk, whether it hangs itself or
    /// waits for an operation that does.
    #[test]
    fn a_retry_that_waits_for_a_silent_disk_holds_up_no_copy() {
        let shared = shared();
        let silent = || PartState::Still(Plan::new(vec![crate::volumes::Disk::Number(9)]));
        let mut operations = queued([
            (1, on(1, &[1, 2], true)),
            (2, on(2, &[9], true)),
            (3, retrying(3, &[1, 9])),
        ]);
        scheduled(operations.by_id.get_mut(&OperationId(2)).unwrap()).parts[0].state = silent();
        assert!(admitted(&shared, &mut operations).is_empty());
        assert!(runs(&operations, 1));
        assert_eq!(waits(&operations, 3), [2]);

        end(&mut operations, 2);
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        scheduled(operations.by_id.get_mut(&OperationId(3)).unwrap()).parts[0].state = silent();
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
    }

    /// The second press must not overtake the first, and no copy may start for
    /// a moment between them.
    #[test]
    fn retries_run_in_the_order_of_the_presses_and_no_copy_beside_them() {
        let shared = shared();
        let mut operations = queued([
            (1, on(1, &[1], true)),
            (3, retrying(3, &[1])),
            (4, retrying(4, &[1])),
        ]);
        // The files of the first press took longer to prepare.
        scheduled(operations.by_id.get_mut(&OperationId(3)).unwrap()).order = 9;
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        end(&mut operations, 3);
        assert_eq!(admitted(&shared, &mut operations), [key(4, 0)]);
        assert!(!runs(&operations, 1));
        end(&mut operations, 4);
        shared.schedule(&mut operations);
        assert!(runs(&operations, 1));
    }

    /// Run first during a retry must stop neither the retry nor lose the other
    /// disk of the chosen copy to one behind it.
    #[test]
    fn run_first_during_a_retry_keeps_the_disks_of_the_chosen_copy() {
        let shared = shared();
        let mut operations = queued([
            (1, on(1, &[1], true)),
            (2, on(2, &[1, 2], false)),
            (3, retrying(3, &[1])),
        ]);
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        shared.schedule(&mut operations);
        let displaced = operations.priority(OperationId(2), Some(OperationId(3)));
        let displaced = displaced.unwrap().unwrap();
        assert_eq!(displaced, [key(1, 0)]);
        operations.put_first(OperationId(2), displaced);
        operations.by_id.insert(OperationId(4), on(4, &[2], false));
        assert!(admitted(&shared, &mut operations).is_empty());
        assert!(runs(&operations, 3));
        end(&mut operations, 3);
        assert_eq!(admitted(&shared, &mut operations), [key(2, 0)]);
        assert!(!runs(&operations, 1));
    }

    /// Run first on a copy that needs two disks must keep both while the
    /// copies on them stop one after the other. A later copy that needs only
    /// the disk that is free first would otherwise start in its place.
    #[test]
    fn run_first_keeps_both_disks_while_the_copies_on_them_stop() {
        let shared = shared();
        let mut operations = queued([
            (1, on(1, &[1], true)),
            (2, on(2, &[2], true)),
            (3, on(3, &[1, 2], false)),
            (4, on(4, &[1], false)),
        ]);
        let displaced = operations.priority(OperationId(3), Some(OperationId(1)));
        operations.put_first(OperationId(3), displaced.unwrap().unwrap());
        shared.schedule(&mut operations);
        stop(&mut operations, 1);
        assert!(admitted(&shared, &mut operations).is_empty());
        stop(&mut operations, 2);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        assert!(!runs(&operations, 4));
    }

    fn at(disk: u32, name: &str, access: crate::Access) -> Location {
        Location {
            root: Vec::new(),
            disks: vec![crate::volumes::Disk::Number(disk)],
            name: PathBuf::from(name),
            access,
        }
    }

    /// The card of a share that hangs must say so while the rest of the copy
    /// goes on, and a delete and a retry must have cards too.
    #[test]
    fn a_row_shows_how_each_transfer_stands_to_its_disks() {
        use crate::Access::{self, Read, Write};

        let share = || at(3, r"\\nas\media", Read);
        let mut copy = on(1, &[], true);
        let mut hangs = part(&[], true);
        scheduled(&mut copy).parts[0].plan = Plan::of(vec![at(2, "D:", Write), at(1, "C:", Read)]);
        hangs.plan = Plan::of(vec![at(2, "D:", Write), share()]);
        hangs.state = PartState::Still(Plan::of(vec![share()]));
        scheduled(&mut copy).parts.push(hangs);
        let mut delete = on(2, &[], true);
        scheduled(&mut delete).parts[0].plan = Plan::beside(vec![at(1, "C:", Access::None)]);
        let mut retry = retrying(3, &[]);
        scheduled(&mut retry).parts[0].plan = Plan::of(vec![share()]);
        let mut operations = queued([(0, tracked(0, true)), (1, copy), (2, delete), (3, retry)]);
        end(&mut operations, 0);
        shared().schedule(&mut operations);
        let rows = rows(&operations);
        let shown: Vec<Vec<_>> = (rows.iter())
            .map(|(_, operation)| {
                (operation.devices.iter())
                    .map(|device| (device.name.to_str().unwrap(), device.hold))
                    .collect()
            })
            .collect();
        let nas = r"\\nas\media";
        assert_eq!(
            shown,
            [
                vec![(nas, Hold::Awaited)],
                vec![("D:", Hold::Held), ("C:", Hold::Held), (nas, Hold::Silent)],
                vec![("C:", Hold::Beside)],
            ]
        );
    }

    /// The person decides by this line whether to press Run first. Another
    /// partition of one disk is the same disk, and Run first does not move a
    /// retry.
    #[test]
    fn the_dialog_knows_whom_a_new_copy_waits_for() {
        for is_retry in [false, true] {
            let mut holder = if is_retry {
                retrying(1, &[])
            } else {
                tracked(1, false)
            };
            scheduled(&mut holder).parts[0].plan = Plan::of(vec![at(1, "E:", crate::Access::Read)]);
            let mut operations = queued([(0, tracked(0, true)), (1, holder)]);
            end(&mut operations, 0);
            assert_eq!(admitted(&shared(), &mut operations), [key(1, 0)]);
            let shown: Vec<Operation> = (rows(&operations).into_iter())
                .map(|(_, operation)| operation)
                .collect();

            let needs = at(1, "F:", crate::Access::Write);
            let facts = Facts {
                devices: needs.devices(Hold::Awaited).collect(),
                ..Facts::default()
            };
            let sharing = facts.sharing(&shown);
            let [one] = &sharing[..] else {
                panic!("{sharing:?}")
            };
            assert_eq!(one.operation.id, OperationId(u64::from(!is_retry)));
            assert!(one.waits.iter().map(|drive| drive.as_os_str()).eq(["F:"]));
            assert_eq!(one.yields, !is_retry);
        }
    }

    #[test]
    fn delete_bypasses_devices_without_resuming_a_yielded_copy() {
        let shared = shared();
        let mut operations = Operations::default();
        let mut original = tracked(1, true);
        scheduled(&mut original).parts[0].state = PartState::Waiting;
        let mut deleting = tracked(3, false);
        deleting.request = Arc::new(Request::Delete {
            sources: Vec::new(),
        });
        scheduled(&mut deleting).parts[0].plan = Plan::default();
        operations.by_id.insert(OperationId(1), original);
        operations.by_id.insert(OperationId(2), tracked(2, true));
        operations.by_id.insert(OperationId(3), deleting);
        operations.put_first(OperationId(2), vec![key(1, 0)]);
        assert_eq!(admitted(&shared, &mut operations), [key(3, 0)]);
        assert!(first(&operations.by_id[&OperationId(1)]).pause.is_paused());
    }

    #[test]
    fn a_busy_pair_does_not_hold_an_independent_pair_in_the_same_operation() {
        let shared = shared();
        let mut operations = Operations::default();
        operations.by_id.insert(OperationId(1), tracked(1, true));
        let mut operation = tracked(2, false);
        scheduled(&mut operation).parts.push(part(&[2, 3], false));
        scheduled(&mut operation)
            .completion
            .lock()
            .unwrap()
            .remaining = 2;
        operations.by_id.insert(OperationId(2), operation);
        assert_eq!(admitted(&shared, &mut operations), [key(2, 1)]);
        assert!(matches!(
            first(&operations.by_id[&OperationId(2)]).state,
            PartState::Ready(_)
        ));
    }

    #[test]
    fn priority_yields_only_conflicting_pairs_including_synchronization() {
        for sync in [None, Some(1), Some(2)] {
            let mut operations = Operations::default();
            let mut original = tracked(1, true);
            scheduled(&mut original).parts.push(part(&[2, 3], true));
            operations.by_id.insert(OperationId(1), original);
            operations.by_id.insert(OperationId(2), tracked(2, false));
            if let Some(id) = sync {
                operations.by_id.get_mut(&OperationId(id)).unwrap().request =
                    Arc::new(Request::Synchronize {
                        source: PathBuf::from(r"C:\source"),
                        destination: PathBuf::from(r"D:\destination"),
                        mirror: false,
                    });
            }
            assert_eq!(
                operations
                    .priority(OperationId(2), Some(OperationId(1)))
                    .unwrap(),
                Some(vec![key(1, 0)]),
            );
        }
    }

    #[test]
    fn first_admission_records_recovery_before_starting_any_worker() {
        let shared = shared();
        let mut operations = Operations::default();
        operations.by_id.insert(OperationId(1), tracked(1, false));
        assert_eq!(admitted(&shared, &mut operations), [key(1, 0)]);
        let saved = shared.saved.lock().unwrap();
        let Recovery::Request { request, saved, .. } = &*saved.by_id[&OperationId(1)] else {
            panic!("first admission records the accepted request")
        };
        assert!(Arc::ptr_eq(
            request,
            &operations.by_id[&OperationId(1)].request
        ));
        assert!(saved.get().is_none());
    }

    fn wait_for(
        queue: &Queue,
        wakes: &Receiver<()>,
        id: OperationId,
        until: impl Fn(&State) -> bool,
    ) -> State {
        loop {
            let state = queue
                .operations()
                .into_iter()
                .find(|operation| operation.id == id)
                .unwrap()
                .state;
            if until(&state) {
                return state;
            }
            wakes
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("the operation moves on");
        }
    }

    /// Makes a transfer of its own of each of the two sources of `id`, on the
    /// disks that `on` gives it.
    fn split_prepared(queue: &Queue, id: OperationId, on: [[u32; 2]; 2]) {
        let mut operations = queue.shared.lock();
        let Phase::Prepared(ready) = &mut operations.by_id.get_mut(&id).unwrap().phase else {
            panic!("prepared")
        };
        let (_, Work::Transfer(mut transfer)) = ready.work.pop().unwrap() else {
            panic!("copy")
        };
        let second = Transfer {
            destination: Arc::clone(&transfer.destination),
            room: Arc::clone(&transfer.room),
            is_alone: true,
            paths: Arc::clone(&transfer.paths),
            missing: Vec::new(),
            renamed: Vec::new(),
            copied: vec![transfer.copied.pop().unwrap()],
            places: vec![transfer.places.pop().unwrap()],
            moving: false,
            plan: transfer.plan,
            local: transfer.local,
            drives: transfer.drives.clone(),
            target: transfer.target,
        };
        let [first_on, second_on] =
            on.map(|disks| Plan::new(disks.map(crate::volumes::Disk::Number).to_vec()));
        ready.work = vec![
            (first_on, Work::Transfer(transfer)),
            (second_on, Work::Transfer(Box::new(second))),
        ];
    }

    #[test]
    fn concurrent_pairs_share_nested_destination_names() {
        let scratch = crate::tests::Scratch::new("pair-names");
        let first = scratch.write(r"one\a\inner\x.bin", b"first");
        let second = scratch.write(r"two\a\inner\x.bin", b"second");
        let existing = scratch.write(r"out\a\inner\x.bin", b"original");
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for path in [&first, &second, &existing] {
            crate::tests::set_created(path, older);
        }
        let (wake, wakes) = mpsc::channel();
        let queue = Queue::with_index(
            scratch.saved(),
            Box::new(crate::tests::NoIndex),
            move || {
                let _ = wake.send(());
            },
        );
        let id = queue.prepare(
            Request::Copy {
                policy: Policy::Replace,
                sources: vec![scratch.path(r"one\a"), scratch.path(r"two\a")],
                destination: crate::Destination::Folder(scratch.path("out")),
                left_out: Vec::new(),
            },
            SpeedSettings::automatic(),
        );
        wait_for(&queue, &wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        split_prepared(&queue, id, [[1, 3], [2, 4]]);
        queue.submit(id).unwrap();
        let State::Ended(outcome) =
            wait_for(&queue, &wakes, id, |state| matches!(state, State::Ended(_)))
        else {
            panic!("ended")
        };
        assert_eq!(outcome.end, End::Complete);
        assert!(outcome.listed.is_empty(), "{:?}", outcome.listed);
        let mut contents = [r"out\a\inner\x.bin", r"out\a\inner\x (2).bin"]
            .map(|path| std::fs::read(scratch.path(path)).unwrap());
        contents.sort();
        assert_eq!(contents, [b"first".to_vec(), b"second".to_vec()]);
    }

    #[test]
    fn pause_handoff_requires_readmission_and_cancellation_skips_ready_work() {
        for cancelled in [false, true] {
            let scratch = crate::tests::Scratch::new("pair-handoff");
            let first = scratch.write(r"one\first.bin", &vec![1; 256 * 1024]);
            let second = scratch.write(r"one\second.bin", b"second");
            let other = scratch.write(r"two\other.bin", b"other");
            std::fs::create_dir_all(scratch.path("out")).unwrap();
            std::fs::create_dir_all(scratch.path("other")).unwrap();
            let (wake, wakes) = mpsc::channel();
            let queue = Arc::new(Queue::with_index(
                scratch.saved(),
                Box::new(crate::tests::NoIndex),
                move || {
                    let _ = wake.send(());
                },
            ));
            let id = queue.prepare(
                Request::Copy {
                    policy: crate::Policy::default(),
                    sources: vec![first, second],
                    destination: crate::Destination::Folder(scratch.path("out")),
                    left_out: Vec::new(),
                },
                SpeedSettings::automatic(),
            );
            wait_for(&queue, &wakes, id, |state| {
                matches!(state, State::Prepared(_))
            });
            split_prepared(&queue, id, [[1, 3], [2, 3]]);
            let other = queue.prepare(
                Request::Copy {
                    policy: crate::Policy::default(),
                    sources: vec![other],
                    destination: crate::Destination::Folder(scratch.path("other")),
                    left_out: Vec::new(),
                },
                SpeedSettings::automatic(),
            );
            wait_for(&queue, &wakes, other, |state| {
                matches!(state, State::Prepared(_))
            });
            let (paused, notice) = mpsc::channel();
            let weak = Arc::downgrade(&queue);
            let (busy, holding) = mpsc::channel();
            let (release, released) = mpsc::channel();
            {
                let mut operations = queue.shared.lock();
                *operations.by_id[&id]
                    .progress
                    .at_first_report
                    .lock()
                    .unwrap() = Some(Box::new(move || {
                    weak.upgrade().unwrap().set_paused(id, true);
                    paused.send(()).unwrap();
                }));
                let operation = operations.by_id.get_mut(&other).unwrap();
                let Phase::Prepared(ready) = &mut operation.phase else {
                    panic!("prepared")
                };
                ready.work[0].0 = Plan::new(vec![crate::volumes::Disk::Number(3)]);
                *operation.progress.at_first_report.lock().unwrap() = Some(Box::new(move || {
                    busy.send(()).unwrap();
                    released
                        .recv_timeout(std::time::Duration::from_secs(30))
                        .unwrap();
                }));
            }
            queue.submit(id).unwrap();
            notice
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap();
            queue.submit(other).unwrap();
            holding
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap();
            if cancelled {
                queue.cancel(id);
                // Also while `other` still has the disk.
                wait_for(&queue, &wakes, id, |state| matches!(state, State::Ended(_)));
            } else {
                queue.set_paused(id, false);
                let State::Running(running) = wait_for(&queue, &wakes, id, |state| {
                    matches!(state, State::Running(_))
                }) else {
                    panic!("running")
                };
                assert!(!running.paused);
                assert!(running.yielded);
            }
            assert!(!scratch.path(r"out\second.bin").exists());
            release.send(()).unwrap();
            wait_for(&queue, &wakes, other, |state| {
                matches!(state, State::Ended(_))
            });
            let State::Ended(outcome) =
                wait_for(&queue, &wakes, id, |state| matches!(state, State::Ended(_)))
            else {
                panic!("ended")
            };
            if cancelled {
                assert_eq!(outcome.end, End::Cancelled);
                assert!(!scratch.path(r"out\second.bin").exists());
            } else {
                assert_eq!(outcome.end, End::Complete);
                assert_eq!(outcome.items, 2);
                assert_eq!(
                    std::fs::read(scratch.path(r"out\second.bin")).unwrap(),
                    b"second"
                );
            }
        }
    }

    /// The location of `folder`, which stands for a volume.
    fn location(folder: PathBuf, disk: u32) -> Location {
        let mut root = gozler_winfs::verbatim(&crate::identity::units(&folder));
        root.push(BACKSLASH);
        Location {
            root,
            disks: vec![crate::volumes::Disk::Number(disk)],
            name: folder,
            access: crate::Access::Both,
        }
    }

    fn woken(scratch: &crate::tests::Scratch) -> (Queue, Receiver<()>) {
        let (wake, wakes) = mpsc::channel();
        let index = Box::new(crate::tests::NoIndex);
        let queue = Queue::with_index(scratch.saved(), index, move || {
            let _ = wake.send(());
        });
        (queue, wakes)
    }

    /// A copy of `source` into the folder `to`.
    fn copying([source, to]: [PathBuf; 2]) -> Request {
        Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![source],
            destination: crate::Destination::Folder(to),
            left_out: Vec::new(),
        }
    }

    fn prepared(queue: &Queue, wakes: &Receiver<()>, paths: [PathBuf; 2]) -> OperationId {
        let id = queue.prepare(copying(paths), SpeedSettings::automatic());
        wait_for(queue, wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        id
    }

    /// [`prepared`], with the plan `plan`.
    fn planned(
        queue: &Queue,
        wakes: &Receiver<()>,
        paths: [PathBuf; 2],
        plan: Plan,
    ) -> OperationId {
        let id = prepared(queue, wakes, paths);
        let mut operations = queue.shared.lock();
        let Phase::Prepared(ready) = &mut operations.by_id.get_mut(&id).unwrap().phase else {
            panic!("prepared")
        };
        ready.work[0].0 = plan;
        id
    }

    fn waits_for(state: &State) -> Option<&PathBuf> {
        match state {
            State::Running(running) => running.waiting_for.as_ref(),
            _ => None,
        }
    }

    /// A call that hangs on a share must not hold the local disk: the next
    /// copy there would wait for the share, as in Total Commander. The
    /// stopped copy finishes when its call returns.
    #[test]
    fn a_copy_that_hangs_frees_the_disk_of_its_other_end() {
        let scratch = crate::tests::Scratch::new("hangs");
        let first = scratch.write(r"src\first.bin", b"first");
        let second = scratch.write(r"src\second.bin", b"second");
        let (queue, wakes) = woken(&scratch);
        let share = scratch.path("no-answer");
        let both = Plan::of(vec![
            location(share.clone(), 1),
            location(scratch.path("src"), 2),
        ]);
        let stuck = planned(&queue, &wakes, [first, scratch.path("one")], both);
        let local = Plan::new(vec![crate::volumes::Disk::Number(2)]);
        let next = planned(&queue, &wakes, [second, scratch.path("two")], local);
        let (busy, holding) = mpsc::channel();
        let (release, released) = mpsc::channel();
        *queue.shared.lock().by_id[&stuck]
            .progress
            .at_first_report
            .lock()
            .unwrap() = Some(Box::new(move || {
            busy.send(()).unwrap();
            let _ = released.recv_timeout(Duration::from_secs(60));
        }));
        queue.submit(stuck).unwrap();
        holding.recv_timeout(Duration::from_secs(30)).unwrap();
        queue.submit(next).unwrap();
        wait_for(&queue, &wakes, next, |state| {
            matches!(state, State::Ended(_))
        });
        let state = queue.operation(stuck).unwrap().state;
        assert_eq!(waits_for(&state), Some(&share), "{state:?}");
        release.send(()).unwrap();
        let ended = |state: &State| matches!(state, State::Ended(_));
        let State::Ended(outcome) = wait_for(&queue, &wakes, stuck, ended) else {
            panic!("ended")
        };
        assert_eq!(outcome.end, End::Complete);
        assert!(scratch.path(r"one\first.bin").exists());
    }

    /// A small file, and beside it the folder `src\tree` with a file that no
    /// disk has room for. The large one is sparse and holds no data, so nothing
    /// here fills a disk.
    fn too_large(scratch: &crate::tests::Scratch) -> [PathBuf; 2] {
        let tree = scratch.path(r"src\tree");
        std::fs::create_dir_all(&tree).unwrap();
        crate::tests::write_sparse(&tree.join("big.bin"), 8 << 40, &[]);
        [scratch.write(r"src\small.txt", b"small"), tree]
    }

    /// Copies `sources`, the last one first, to the folder `out`, whose disk
    /// they fill.
    fn fill(
        queue: &Queue,
        wakes: &Receiver<()>,
        sources: [PathBuf; 2],
        out: PathBuf,
    ) -> Arc<Outcome> {
        let settings = crate::tests::ring_settings();
        let request = Request::Copy {
            policy: Policy::default(),
            sources: sources.into(),
            destination: crate::Destination::Folder(out),
            left_out: Vec::new(),
        };
        let id = queue.prepare(request, settings);
        wait_for(queue, wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        {
            let mut operations = queue.shared.lock();
            let Phase::Prepared(ready) = &mut operations.by_id.get_mut(&id).unwrap().phase else {
                panic!("prepared")
            };
            let (_, Work::Transfer(transfer)) = &mut ready.work[0] else {
                panic!("copy")
            };
            // One worker takes the last source first, so the small file comes
            // after the large one.
            transfer.plan = CopyPlan {
                workers: 1,
                ..CopyPlan::new(VolumeClass::Ssd, &settings, Layout::OneDisk)
            };
            // The copy is not sparse, so it asks the disk for all 8 TB.
            transfer.target.sparse_files = false;
            transfer.target.clone_cluster = None;
        }
        queue.submit(id).unwrap();
        let ended = |state: &State| matches!(state, State::Ended(_));
        let State::Ended(outcome) = wait_for(queue, wakes, id, ended) else {
            panic!("ended")
        };
        assert!(matches!(outcome.end, End::DiskFull(_)), "{:?}", outcome.end);
        outcome
    }

    /// The rest of a folder that got a number must not be shown, or tried
    /// again, as going into the folder it was copied from.
    #[test]
    fn a_full_disk_lists_a_numbered_folder_by_the_name_it_got() {
        let scratch = crate::tests::Scratch::new("disk-full-numbered");
        let sources = too_large(&scratch);
        let (queue, wakes) = woken(&scratch);
        let outcome = fill(&queue, &wakes, sources, scratch.path("src"));
        let [left] = &outcome.listed[..] else {
            panic!("{:?}", outcome.listed)
        };
        let name = left.to.as_ref().and_then(|to| to.name.as_deref());
        assert_eq!(name, Some("tree (2)".as_ref()));
    }

    /// A file without room must not keep a smaller one from being copied. The
    /// result must say what was not copied, also after a restart: each
    /// selected entry that is not complete, by the entry itself and not by
    /// the file in it that met the full disk, and not one that is complete.
    #[test]
    fn a_full_disk_lists_the_entries_that_are_not_complete() {
        let scratch = crate::tests::Scratch::new("disk-full");
        let sources = too_large(&scratch);
        let tree = sources[1].clone();
        let out = scratch.path("out");
        let (queue, wakes) = woken(&scratch);
        let outcome = fill(&queue, &wakes, sources, out.clone());
        let left = Listed {
            path: tree,
            reason: Reason::NoSpace,
            size: None,
            to: Some(Place {
                folder: out.as_path().into(),
                name: None,
                before: crate::conflicts::Before::default(),
            }),
            stayed: None,
        };
        assert_eq!(outcome.listed, [left]);
        assert_eq!(std::fs::read(out.join("small.txt")).unwrap(), b"small");
        drop(queue);

        let (queue, _wakes) = woken(&scratch);
        let operations = queue.operations();
        let State::Ended(loaded) = &operations[0].state else {
            panic!("ended")
        };
        assert_eq!(
            (&loaded.end, &loaded.listed),
            (&outcome.end, &outcome.listed)
        );
    }

    /// An unplugged drive must not list its files as failed or as copied:
    /// the copy waits and goes on when the drive is back. An SSD that the copy
    /// does not hold must be noticed too, or the copy says that it is complete
    /// while its files are missing.
    #[test]
    fn a_copy_whose_drive_went_away_finishes_when_it_is_back() {
        for holds_it in [true, false] {
            let scratch = crate::tests::Scratch::new("went-away");
            let source = scratch.write(r"drive\a.bin", b"a");
            let (queue, wakes) = woken(&scratch);
            let (drive, out) = (scratch.path("drive"), scratch.path("out"));
            std::fs::create_dir(&out).unwrap();
            let went_away = vec![location(drive.clone(), 1)];
            let plan = if holds_it {
                Plan::of(went_away)
            } else {
                Plan {
                    beside: went_away,
                    ..Plan::of(vec![location(out.clone(), 2)])
                }
            };
            let id = planned(&queue, &wakes, [source, out.clone()], plan);
            std::fs::rename(&drive, scratch.path("unplugged")).unwrap();
            queue.submit(id).unwrap();
            let state = wait_for(&queue, &wakes, id, |state| {
                waits_for(state).is_some() || matches!(state, State::Ended(_))
            });
            assert_eq!(waits_for(&state), Some(&drive));
            std::fs::rename(scratch.path("unplugged"), &drive).unwrap();
            if let Phase::Away(away) = &mut queue.shared.lock().by_id.get_mut(&id).unwrap().phase {
                away.tried -= RETRY;
            }
            let ended = |state: &State| matches!(state, State::Ended(_));
            let State::Ended(outcome) = wait_for(&queue, &wakes, id, ended) else {
                panic!("ended")
            };
            assert_eq!((&outcome.end, outcome.items), (&End::Complete, 1));
            assert!(outcome.listed.is_empty(), "{:?}", outcome.listed);
            assert_eq!(std::fs::read(out.join("a.bin")).unwrap(), b"a");
        }
    }

    /// Two drives can go away at once, as with two shares of one server. The
    /// files of the one that is back must not wait for the other, and those of
    /// the other must not be listed as gone.
    #[test]
    fn a_copy_goes_on_with_the_drive_that_is_back_first() {
        let scratch = crate::tests::Scratch::new("one-back");
        let sources = [r"one\a.bin", r"two\b.bin"].map(|name| scratch.write(name, b"a"));
        let [one, two] = ["one", "two"].map(|name| scratch.path(name));
        let out = scratch.path("out");
        std::fs::create_dir(&out).unwrap();
        let (queue, wakes) = woken(&scratch);
        let request = Request::Copy {
            policy: crate::Policy::default(),
            sources: sources.to_vec(),
            destination: crate::Destination::Folder(out.clone()),
            left_out: Vec::new(),
        };
        let id = queue.prepare(request, SpeedSettings::automatic());
        wait_for(&queue, &wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        if let Phase::Prepared(ready) = &mut queue.shared.lock().by_id.get_mut(&id).unwrap().phase {
            ready.work[0].0 = Plan::of(vec![location(one.clone(), 1), location(two.clone(), 2)]);
        }
        let unplugged = ["first", "second"].map(|name| scratch.path(name));
        std::fs::rename(&one, &unplugged[0]).unwrap();
        std::fs::rename(&two, &unplugged[1]).unwrap();
        queue.submit(id).unwrap();
        wait_for(&queue, &wakes, id, |state| waits_for(state).is_some());

        let plug = |from: &PathBuf, to: &PathBuf| {
            std::fs::rename(from, to).unwrap();
            if let Phase::Away(away) = &mut queue.shared.lock().by_id.get_mut(&id).unwrap().phase {
                away.tried -= RETRY;
            }
        };
        plug(&unplugged[0], &one);
        wait_for(&queue, &wakes, id, |state| waits_for(state) == Some(&two));
        assert_eq!(std::fs::read(out.join("a.bin")).unwrap(), b"a");
        plug(&unplugged[1], &two);
        let ended = |state: &State| matches!(state, State::Ended(_));
        let State::Ended(outcome) = wait_for(&queue, &wakes, id, ended) else {
            panic!("ended")
        };
        assert_eq!(outcome.end, End::Complete);
        assert!(outcome.listed.is_empty(), "{:?}", outcome.listed);
        assert_eq!(std::fs::read(out.join("b.bin")).unwrap(), b"a");
    }

    /// After a short break of the network a copy must not go behind the ones
    /// that came after it, and a cancel before it runs again must list what
    /// failed before the break.
    #[test]
    fn a_copy_whose_drive_went_away_keeps_its_place_and_its_failures() {
        let scratch = crate::tests::Scratch::new("away-place");
        let source = scratch.write(r"drive\a.bin", b"a");
        let [b, c] = ["b", "c"].map(|name| scratch.write(format!(r"src\{name}.bin"), b"data"));
        let (queue, wakes) = woken(&scratch);
        let (drive, out) = (scratch.path("drive"), scratch.path("out"));
        std::fs::create_dir(&out).unwrap();
        let went_away = Plan::of(vec![location(drive.clone(), 1)]);
        let id = planned(&queue, &wakes, [source, out], went_away);
        std::fs::rename(&drive, scratch.path("unplugged")).unwrap();
        queue.submit(id).unwrap();
        wait_for(&queue, &wakes, id, |state| waits_for(state).is_some());
        let (busy, release) = holding(&queue, &wakes, [b, scratch.path("busy")]);
        let behind = prepared(&queue, &wakes, [c, scratch.path("behind")]);
        queue.submit(behind).unwrap();

        let failed = Listed::new(PathBuf::from("failed.bin"), Reason::Failed(5));
        {
            let mut operations = queue.shared.lock();
            let operation = operations.by_id.get_mut(&id).unwrap();
            let earlier = operation.earlier.as_mut().unwrap();
            Arc::make_mut(&mut earlier.outcome)
                .listed
                .push(failed.clone());
        }
        std::fs::rename(scratch.path("unplugged"), &drive).unwrap();
        if let Phase::Away(away) = &mut queue.shared.lock().by_id.get_mut(&id).unwrap().phase {
            away.tried -= RETRY;
        }
        wait_for(&queue, &wakes, id, |state| {
            matches!(state, State::Waiting { .. })
        });
        let order: Vec<_> = (queue.operations().iter())
            .map(|operation| operation.id)
            .collect();
        assert_eq!(order, [busy, id, behind]);

        queue.cancel(id);
        let whole = |state: &State| matches!(state, State::Ended(_)) && queue.has_ended(id);
        let State::Ended(outcome) = wait_for(&queue, &wakes, id, whole) else {
            panic!("ended")
        };
        assert_eq!(outcome.end, End::Cancelled);
        assert_eq!(outcome.listed, [failed]);
        drop(release);
    }

    /// Submits a copy that keeps its disk until the returned sender goes.
    fn holding(
        queue: &Queue,
        wakes: &Receiver<()>,
        paths: [PathBuf; 2],
    ) -> (OperationId, mpsc::Sender<()>) {
        let id = prepared(queue, wakes, paths);
        (id, held(queue, id))
    }

    /// Submits `id`, which stops at its first report until the returned sender
    /// goes.
    fn held(queue: &Queue, id: OperationId) -> mpsc::Sender<()> {
        let (busy, holds) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        *queue.shared.lock().by_id[&id]
            .progress
            .at_first_report
            .lock()
            .unwrap() = Some(Box::new(move || {
            busy.send(()).unwrap();
            let _ = released.recv_timeout(Duration::from_secs(60));
        }));
        queue.submit(id).unwrap();
        holds.recv_timeout(Duration::from_secs(30)).unwrap();
        release
    }

    /// Opens `path` so that no copy can read it and no delete can remove it.
    fn locked(path: &std::path::Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).share_mode(0).open(path).unwrap()
    }

    /// The end of `id`, once its threads have ended too.
    fn whole_end(queue: &Queue, wakes: &Receiver<()>, id: OperationId) -> Arc<Outcome> {
        let whole = |state: &State| matches!(state, State::Ended(_)) && queue.has_ended(id);
        let State::Ended(outcome) = wait_for(queue, wakes, id, whole) else {
            panic!("ended")
        };
        outcome
    }

    /// Continue after Cancel has to copy what is left, also when the person
    /// presses it while the cancelled run still ends. A file that failed in
    /// both runs must not stand on the list twice.
    #[test]
    fn a_cancelled_copy_continues_and_lists_a_failure_once() {
        for has_ended in [false, true] {
            let scratch = crate::tests::Scratch::new("continue-copy");
            scratch.write(r"src\a.bin", b"data");
            let refused = scratch.write(r"src\refused.bin", b"data");
            let _handle = locked(&refused);
            let (queue, wakes) = woken(&scratch);
            let paths = [scratch.path("src"), scratch.path("out")];
            let (id, release) = holding(&queue, &wakes, paths);
            queue.cancel(id);
            if has_ended {
                drop(release);
                assert_eq!(whole_end(&queue, &wakes, id).end, End::Cancelled);
                queue.release(id);
                assert!(queue.operation(id).unwrap().can_continue);
                queue.resume(id).unwrap();
            } else {
                queue.resume(id).unwrap();
                let shown = queue.operation(id).unwrap();
                assert!(matches!(shown.state, State::Preparing));
                assert!(!shown.can_continue);
                drop(release);
            }
            let outcome = whole_end(&queue, &wakes, id);
            assert_eq!(outcome.end, End::Complete);
            let listed: Vec<_> = outcome.listed.iter().map(|row| &row.path).collect();
            assert_eq!(listed, [&refused]);
            let copied = std::fs::read(scratch.path(r"out\src\a.bin")).unwrap();
            assert_eq!(copied, b"data");
            assert_eq!(queue.resume(id), Err(NotInterrupted));
        }
    }

    /// Between Cancel and Continue the person can save new files where the
    /// delete had been. They never chose those, and a delete has no undo.
    #[test]
    fn a_continued_delete_leaves_what_came_after_it_started() {
        let scratch = crate::tests::Scratch::new("continue-delete");
        let file = scratch.write("a.txt", b"old");
        let tree = scratch.path("tree");
        let left = scratch.write(r"tree\left.txt", b"old");
        let handle = locked(&left);
        let (queue, wakes) = woken(&scratch);
        let request = Request::Delete {
            sources: vec![file.clone(), tree.clone()],
        };
        let id = queue.prepare(request, SpeedSettings::automatic());
        wait_for(&queue, &wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        let release = held(&queue, id);
        queue.cancel(id);
        drop(release);
        assert_eq!(whole_end(&queue, &wakes, id).end, End::Cancelled);
        assert!(!file.exists());

        drop(handle);
        scratch.write("a.txt", b"new");
        let added = scratch.write(r"tree\added.txt", b"new");
        queue.resume(id).unwrap();
        let outcome = whole_end(&queue, &wakes, id);
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read(&added).unwrap(), b"new");
        assert!(!left.exists());
        let listed: Vec<_> = (outcome.listed.iter())
            .map(|row| (&row.path, &row.reason))
            .collect();
        let not_empty = Reason::Failed(crate::win32::ERROR_DIR_NOT_EMPTY);
        assert_eq!(listed, [(&tree, &not_empty)]);
    }

    /// The row of an ended operation goes only when the person removes it. One
    /// that never started did nothing to show.
    #[test]
    fn an_ended_copy_without_files_stays_until_it_is_removed() {
        let scratch = crate::tests::Scratch::new("ended-stays");
        let source = scratch.write(r"src\a.bin", b"data");
        let (queue, wakes) = woken(&scratch);
        let paths = || [source.clone(), scratch.path("out")];
        let id = prepared(&queue, &wakes, paths());
        queue.submit(id).unwrap();
        assert!(whole_end(&queue, &wakes, id).listed.is_empty());
        queue.release(id);
        assert!(queue.operation(id).is_some());
        assert!(saved::read(&scratch.saved()).ended.is_empty());
        queue.remove(id);
        assert!(queue.operation(id).is_none());

        let unstarted = prepared(&queue, &wakes, paths());
        queue.cancel(unstarted);
        whole_end(&queue, &wakes, unstarted);
        queue.release(unstarted);
        assert!(queue.operation(unstarted).is_none());
    }

    /// Exit does not wait for the cleanup of a cancelled copy. Without a saved
    /// entry nothing would say at the next start that its unfinished file is
    /// still there. Exit does not drop the queue, so neither does the check.
    #[test]
    fn a_cancelled_copy_stays_saved_until_it_ended() {
        let scratch = crate::tests::Scratch::new("cancel-exit");
        let source = scratch.write(r"src\a.bin", b"data");
        let (queue, wakes) = woken(&scratch);
        let (id, release) = holding(&queue, &wakes, [source, scratch.path("out")]);
        queue.set_paused(id, true);
        queue.cancel(id);
        let written = queue.close().recv_timeout(Duration::from_secs(30));
        written.unwrap().unwrap();
        let interrupted = || saved::read(&scratch.saved()).interrupted.len();
        assert_eq!(interrupted(), 1);

        drop(release);
        // A cancelled operation shows as ended before its threads have.
        let whole = |state: &State| matches!(state, State::Ended(_)) && queue.has_ended(id);
        wait_for(&queue, &wakes, id, whole);
        assert_eq!(interrupted(), 0);
    }

    /// A copy that starts while the person corrects its folder writes to the
    /// wrong one, and a dialog that stands open for hours must not hold up
    /// the copies behind it.
    #[test]
    fn a_copy_under_edit_starts_only_after_save_and_holds_up_no_other() {
        let scratch = crate::tests::Scratch::new("edit-waits");
        let [a, b, c] =
            ["a", "b", "c"].map(|name| scratch.write(format!(r"src\{name}.bin"), b"data"));
        let (queue, wakes) = woken(&scratch);
        let (_, release) = holding(&queue, &wakes, [a, scratch.path("first")]);
        let edited = prepared(&queue, &wakes, [b.clone(), scratch.path("wrong")]);
        queue.submit(edited).unwrap();
        let behind = prepared(&queue, &wakes, [c, scratch.path("behind")]);
        queue.submit(behind).unwrap();
        queue.edit(edited).unwrap();
        drop(release);
        let ended = |state: &State| matches!(state, State::Ended(_));
        wait_for(&queue, &wakes, behind, ended);
        let state = queue.operation(edited).unwrap().state;
        assert!(
            matches!(
                state,
                State::Waiting {
                    reason: Wait::Edit,
                    ..
                }
            ),
            "{state:?}"
        );
        assert!(queue.resolve(edited, copying([b, scratch.path("right")])));
        let State::Ended(outcome) = wait_for(&queue, &wakes, edited, ended) else {
            panic!("ended")
        };
        assert_eq!(outcome.end, End::Complete);
        assert!(scratch.path(r"right\b.bin").exists());
        assert!(!scratch.path("wrong").exists());
        assert_eq!(queue.edit(edited), Err(NotEditable));
    }

    /// A corrected copy that goes to the end of the queue, or that starts
    /// although the person paused it, undoes what the person decided.
    #[test]
    fn save_keeps_the_place_and_the_pause() {
        let scratch = crate::tests::Scratch::new("edit-place");
        let [a, b, c] =
            ["a", "b", "c"].map(|name| scratch.write(format!(r"src\{name}.bin"), b"data"));
        let (queue, wakes) = woken(&scratch);
        let (first, release) = holding(&queue, &wakes, [a, scratch.path("first")]);
        let edited = prepared(&queue, &wakes, [b.clone(), scratch.path("wrong")]);
        queue.submit(edited).unwrap();
        let behind = prepared(&queue, &wakes, [c, scratch.path("behind")]);
        queue.submit(behind).unwrap();
        queue.set_paused(edited, true);
        queue.edit(edited).unwrap();
        assert!(queue.resolve(edited, copying([b, scratch.path("right")])));
        let state = wait_for(&queue, &wakes, edited, |state| {
            !matches!(state, State::Preparing)
        });
        assert!(
            matches!(
                state,
                State::Waiting {
                    reason: Wait::Paused,
                    ..
                }
            ),
            "{state:?}"
        );
        let order: Vec<_> = (queue.operations().iter())
            .map(|operation| operation.id)
            .collect();
        assert_eq!(order, [first, edited, behind]);
        drop(release);
        let ended = |state: &State| matches!(state, State::Ended(_));
        wait_for(&queue, &wakes, behind, ended);
        assert!(!scratch.path("right").exists());
        queue.set_paused(edited, false);
        wait_for(&queue, &wakes, edited, ended);
        assert!(scratch.path(r"right\b.bin").exists());
    }

    /// Run first stops the copy that runs. When the dialog then opens on the
    /// operation that was to go first, that copy would stand still until the
    /// dialog closes, with nothing in its place.
    #[test]
    fn edit_lets_the_displaced_copy_go_on() {
        let queue = Queue {
            shared: Arc::new(shared()),
        };
        {
            let mut operations = queue.shared.lock();
            operations.by_id.insert(OperationId(1), tracked(1, true));
            operations.by_id.insert(OperationId(2), tracked(2, false));
            operations.put_first(OperationId(2), vec![key(1, 0)]);
            assert!(admitted(&queue.shared, &mut operations).is_empty());
            assert!(first(&operations.by_id[&OperationId(1)]).pause.is_paused());
        }
        queue.edit(OperationId(2)).unwrap();
        assert!(
            !first(&queue.shared.lock().by_id[&OperationId(1)])
                .pause
                .is_paused()
        );
        let first = Some(OperationId(1));
        assert!(queue.check_move(OperationId(2), first).is_err());
    }

    /// gozlerd whose answers each wait for the test, the last gate first.
    struct Gates {
        asked: Mutex<mpsc::Sender<()>>,
        gates: Mutex<Vec<Receiver<()>>>,
    }

    impl Index for Gates {
        fn below(
            &self,
            folders: &[&crate::identity::Identity],
            _: &Arc<AtomicBool>,
            _: Option<Instant>,
        ) -> Vec<Option<Total>> {
            let gate = self.gates.lock().unwrap().pop();
            if let Some(gate) = gate {
                self.asked.lock().unwrap().send(()).unwrap();
                let _ = gate.recv_timeout(Duration::from_secs(60));
            }
            vec![None; folders.len()]
        }
    }

    /// The prepare that Edit stopped can still end after Save, and its work
    /// writes to the folder that the person corrected.
    #[test]
    fn a_prepare_that_edit_stopped_changes_nothing() {
        let scratch = crate::tests::Scratch::new("edit-prepares");
        scratch.write(r"src\tree\a.bin", b"data");
        let tree = scratch.path(r"src\tree");
        let (asked, asks) = mpsc::channel();
        let (old, old_gate) = mpsc::channel();
        let (new, new_gate) = mpsc::channel();
        let index = Gates {
            asked: Mutex::new(asked),
            gates: Mutex::new(vec![new_gate, old_gate]),
        };
        let (wake, wakes) = mpsc::channel();
        let queue = Queue::with_index(scratch.saved(), Box::new(index), move || {
            let _ = wake.send(());
        });
        let request = copying([tree.clone(), scratch.path("wrong")]);
        let id = queue.prepare(request, SpeedSettings::automatic());
        asks.recv_timeout(Duration::from_secs(30)).unwrap();
        queue.edit(id).unwrap();
        assert!(queue.resolve(id, copying([tree, scratch.path("right")])));
        asks.recv_timeout(Duration::from_secs(30)).unwrap();
        drop(old);
        let stopped = queue.shared.threads.lock().unwrap().remove(0);
        stopped.join().unwrap();
        assert!(matches!(
            queue.operation(id).unwrap().state,
            State::Preparing
        ));
        drop(new);
        wait_for(&queue, &wakes, id, |state| {
            matches!(state, State::Prepared(_))
        });
        queue.submit(id).unwrap();
        wait_for(&queue, &wakes, id, |state| matches!(state, State::Ended(_)));
        assert!(scratch.path(r"right\tree\a.bin").exists());
        assert!(!scratch.path("wrong").exists());
    }
}
