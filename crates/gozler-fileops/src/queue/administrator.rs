//! A retry of the files that Windows denied, which a second process of this
//! program does with administrator rights.
//!
//! The window makes a pipe, starts the process with its name, and hands over
//! the files once the retry has its turn. Both ends check each other
//! (SECURITY.md). The process prepares and runs the files with this engine and
//! says what became of each; the window's queue takes that in as it does for
//! any retry. When either end closes the pipe, the other stops.

use std::collections::{BTreeMap, HashMap};
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gozler_winfs::{
    ClientPipe, HeldFolder, Listener, Reparse, WinError, has_ended, mapped_share, open_entry,
    own_new_files, random_u128, refuse_new_links, serves_this_program, system_time,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{Done, Execution, Start, not_in_work, run};
use crate::again::{self, Paths, Rerun, Retry};
use crate::at_once::Kept;
use crate::conflicts::{Rule, Run};
use crate::identity::Identity;
use crate::io_threads::IoThreads;
use crate::operation::{
    self, End, Listed, Outcome, Pause, Prepared, Progress, Reason, Request, Shortfalls,
};
use crate::prepare::{Aside, Preparation, Ready, Work, asked, locations, prepare};
use crate::receive::verbatim;
use crate::saved::orders::{Ordered, Orders, Report, ToAdministrator, ToWindow};
use crate::taken::units;
use crate::totals::Gozlerd;
use crate::waits::Plan;
use crate::win32::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_CANCELLED, ERROR_INVALID_DATA,
    ERROR_INVALID_PARAMETER, ERROR_OPERATION_ABORTED, ERROR_PATH_NOT_FOUND, ERROR_PROCESS_ABORTED,
    is_gone,
};

/// Starts this program as administrator, so that it calls
/// [`run_as_administrator`] with the key it is given, and returns the process.
/// It waits while Windows asks the person. An error is Windows' code.
pub type Elevate = dyn Fn(&str) -> Result<OwnedHandle, u32> + Send + Sync;

/// The most bytes of one message, far above one of 100,000 files, so a
/// damaged length cannot take the memory of either process.
const MOST: usize = 256 * 1024 * 1024;

const BUFFER: usize = 64 * 1024;

/// How often each end looks up from the pipe.
const LOOK: Duration = Duration::from_millis(100);

/// How often the process says how far it is.
const TELL: Duration = Duration::from_millis(500);

/// Only the key is on the command line, so nothing there can name a pipe of
/// another PC.
fn pipe_name(key: &str) -> String {
    format!(r"\\.\pipe\gozler-administrator-{key}")
}

/// Whole messages over a pipe, each after its length.
struct Channel {
    pipe: ClientPipe,
    received: Vec<u8>,
}

impl Channel {
    fn new(pipe: ClientPipe) -> Channel {
        Channel {
            pipe,
            received: Vec::new(),
        }
    }

    fn send(&self, message: &impl Serialize) -> Result<(), u32> {
        let mut bytes = vec![0; size_of::<u32>()];
        serde_json::to_writer(&mut bytes, message).map_err(|_| ERROR_INVALID_DATA)?;
        let length = bytes.len() - size_of::<u32>();
        if length > MOST {
            return Err(ERROR_INVALID_DATA);
        }
        bytes[..size_of::<u32>()].copy_from_slice(&(length as u32).to_le_bytes());
        self.pipe.write_all(&bytes).map_err(code)
    }

    /// The next message; `None` when none is whole within `wait` of the last
    /// bytes.
    fn receive<T: DeserializeOwned>(&mut self, wait: Duration) -> Result<Option<T>, u32> {
        loop {
            if let Some(message) = take_message(&mut self.received)? {
                return Ok(Some(message));
            }
            match self.pipe.read(wait).map_err(code)? {
                None => return Ok(None),
                Some([]) => return Err(ERROR_BROKEN_PIPE),
                Some(bytes) => self.received.extend_from_slice(bytes),
            }
        }
    }
}

/// Takes the first message out of `received`; `None` until it is whole.
fn take_message<T: DeserializeOwned>(received: &mut Vec<u8>) -> Result<Option<T>, u32> {
    let Some((length, rest)) = received.split_first_chunk() else {
        return Ok(None);
    };
    let length = u32::from_le_bytes(*length) as usize;
    if length > MOST {
        return Err(ERROR_INVALID_DATA);
    }
    let Some(message) = rest.get(..length) else {
        return Ok(None);
    };
    let message = serde_json::from_slice(message).map_err(|_| ERROR_INVALID_DATA)?;
    received.drain(..size_of::<u32>() + length);
    Ok(Some(message))
}

fn code(error: WinError) -> u32 {
    error.code
}

/// Leaves those of `files` that a process with administrator rights can help.
/// A drive letter that stands for a share does not exist for that process.
pub(super) fn keep_denied(request: &Request, files: &mut Vec<Listed>) {
    let mut shares: HashMap<char, bool> = HashMap::new();
    let mut is_share = |path: &Path| {
        let letter = path.to_string_lossy().chars().next().unwrap_or_default();
        *(shares.entry(letter)).or_insert_with(|| !matches!(mapped_share(letter), Ok(None)))
    };
    files.retain(|file| {
        request.needs_administrator(file)
            && !is_share(&file.path)
            && !(file.to.as_ref()).is_some_and(|to| is_share(&to.folder))
    });
}

/// The started process, which waits for its orders. It ends when this is
/// dropped.
pub(crate) struct Session {
    channel: Channel,
}

/// Has Windows ask the person, and waits until the process is there.
pub(super) fn ask(elevate: Option<&Elevate>, cancel: &AtomicBool) -> Result<Session, u32> {
    let elevate = elevate.ok_or(ERROR_ACCESS_DENIED)?;
    let key = format!("{:032x}", random_u128().map_err(code)?);
    let mut listener = Listener::new(&pipe_name(&key), BUFFER).map_err(code)?;
    let process = elevate(&key)?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ERROR_CANCELLED);
        }
        if let Some(pipe) = (listener.accept(process.as_handle(), LOOK)).map_err(code)? {
            return Ok(Session {
                channel: Channel::new(pipe),
            });
        }
        if has_ended(process.as_handle()) {
            return Err(ERROR_PROCESS_ABORTED);
        }
    }
}

/// The work of `retry`, which runs as `request`, for `session`. Its plan names
/// the drives of the files by their letters, because the window cannot open
/// the files themselves.
pub(super) fn ready(request: &Request, retry: &Rerun, session: Session) -> Ready {
    let moves_data = request.destination().is_some();
    let mut uses: BTreeMap<PathBuf, operation::Access> = BTreeMap::new();
    for file in retry.files.iter() {
        let from = file.path.ancestors().last().unwrap_or(&file.path);
        let to = (file.to.as_ref()).and_then(|to| to.folder.ancestors().last());
        let read = if to == Some(from) {
            operation::Access::Both
        } else {
            operation::Access::Read
        };
        for (drive, access) in [(Some(from), read), (to, operation::Access::Write)] {
            let Some(drive) = drive else {
                continue;
            };
            (uses.entry(drive.to_path_buf()))
                .and_modify(|known| {
                    if *known != access {
                        *known = operation::Access::Both;
                    }
                })
                .or_insert(access);
        }
    }
    let locations = (uses.iter())
        .filter_map(|(drive, &access)| {
            let path = units(drive);
            let root = open_entry(
                &verbatim(&path),
                gozler_winfs::Access::Inspect,
                Reparse::Follow,
            )
            .ok()?;
            let identity = Identity::new(root.final_path().ok()?);
            let access = if moves_data {
                access
            } else {
                operation::Access::None
            };
            locations(std::iter::once((&path[..], identity.volume())), access).pop()
        })
        .collect();
    let plan = if moves_data {
        Plan::of(locations)
    } else {
        Plan::beside(locations)
    };
    Ready {
        prepared: Prepared {
            entries: retry.files.len(),
            total: None,
        },
        work: vec![(plan, Work::Administrator(Box::new(session)))],
        failures: Vec::new(),
        claim: None,
        counting: None,
        paths: None,
        resolved: None,
        aside: Aside::default(),
    }
}

/// Hands the files of the retry to the process and waits for it. When it ends
/// without a report, nothing counts as done, so every file stays listed.
pub(super) fn follow(session: Session, rule: Rule, execution: &Execution<'_>) -> Done {
    let retry = execution.retry.expect("only a retry has a second process");
    let mut channel = session.channel;
    let ran = hand_over(&mut channel, (retry, rule), execution).and_then(|report| {
        let progress = execution.progress;
        let (items, bytes, lost) = (report.items, report.bytes, report.lost);
        let (end, rows, reached) = report.restore().ok_or(ERROR_INVALID_DATA)?;
        let mut listed = Vec::with_capacity(rows.len());
        for row in rows {
            progress.list(&mut listed, row);
        }
        Ok(Done {
            outcome: Outcome::new(end, items, bytes, listed, Shortfalls::default()),
            left: Vec::new(),
            reached,
            lost: Vec::new(),
            cut: lost,
            review: None,
        })
    });
    ran.unwrap_or_else(|_| Done {
        cut: true,
        ..Done::ended(End::Cancelled)
    })
}

fn hand_over(
    channel: &mut Channel,
    (retry, rule): (&Rerun, Rule),
    execution: &Execution<'_>,
) -> Result<Report, u32> {
    let Execution {
        cancel,
        closing,
        pause,
        progress,
        ..
    } = *execution;
    let request = execution.request.ok_or(ERROR_INVALID_DATA)?;
    let started = rule.run.started().unwrap_or_else(system_time);
    let orders = Orders::new(retry, request, (rule.run, started), execution.settings)
        .ok_or(ERROR_INVALID_DATA)?;
    let mut active = Some(pause.enter(cancel));
    channel.send(&ToAdministrator::Orders(Box::new(orders)))?;
    let mut told_cancel = false;
    let mut told_pause = false;
    // The error of a message that the process did not take. It can have ended
    // by then, and its report then waits in the pipe.
    let mut untaken = None;
    loop {
        // Exit leaves the retry saved, and the process stops when the pipe
        // closes.
        if closing.load(Ordering::Relaxed) {
            return Err(ERROR_OPERATION_ABORTED);
        }
        if cancel.load(Ordering::Relaxed) && !told_cancel {
            untaken = untaken.or(channel.send(&ToAdministrator::Cancel).err());
            told_cancel = true;
        }
        if pause.is_paused() && !told_pause && !told_cancel {
            untaken = untaken.or(channel.send(&ToAdministrator::Pause).err());
            told_pause = true;
        }
        match channel.receive(LOOK)? {
            None => {
                if let Some(error) = untaken {
                    return Err(error);
                }
            }
            Some(ToWindow::Progress { items, bytes }) => {
                pause.beat();
                count(progress, items, bytes);
            }
            Some(ToWindow::Quiet) => {
                // This gives the drives back until Resume.
                drop(active.take());
                active = Some(pause.enter(cancel));
                untaken = untaken.or(channel.send(&ToAdministrator::Resume).err());
                told_pause = false;
            }
            Some(ToWindow::Ended(report)) => {
                count(progress, report.items, report.bytes);
                return Ok(*report);
            }
        }
    }
}

/// Makes `progress` say what the process did so far.
fn count(progress: &Progress, items: u64, bytes: u64) {
    progress.add_items(items.saturating_sub(progress.items()));
    let known = progress.bytes();
    // A file that failed takes its bytes back.
    progress.remove_bytes(known.saturating_sub(bytes));
    progress.add_bytes(bytes.saturating_sub(known));
}

/// What this program does when the window started it as administrator with
/// `key`: the files that the window hands over, and nothing else. Returns the
/// exit code, 0 or Windows' error code.
pub fn run_as_administrator(key: &str) -> i32 {
    match serve(key) {
        Ok(()) => 0,
        Err(code) => code as i32,
    }
}

fn serve(key: &str) -> Result<(), u32> {
    if key.len() != 32 || !key.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    refuse_new_links().map_err(code)?;
    own_new_files().map_err(code)?;
    let pipe = ClientPipe::open(&pipe_name(key), BUFFER).map_err(code)?;
    if !serves_this_program(pipe.as_handle()) {
        return Err(ERROR_ACCESS_DENIED);
    }
    let mut channel = Channel::new(pipe);
    // The window can wait for a drive before it hands them over.
    let ordered = loop {
        match channel.receive(LOOK)? {
            Some(ToAdministrator::Orders(orders)) => {
                break orders.restore().ok_or(ERROR_INVALID_DATA)?;
            }
            Some(ToAdministrator::Cancel) => return Err(ERROR_CANCELLED),
            Some(ToAdministrator::Pause | ToAdministrator::Resume) | None => {}
        }
    };
    let controls = Controls::default();
    gozler_winfs::threads::scope(|scope| {
        let work = scope.spawn(|| carry_out(&ordered, &controls));
        let answered = answer(&mut channel, &controls, || work.is_finished());
        if answered.is_err() {
            controls.stop();
        }
        let report = work.join().expect("the engine does not panic");
        answered.and_then(|()| channel.send(&ToWindow::Ended(Box::new(report))))
    })
}

/// What the window can do to the run.
#[derive(Default)]
struct Controls {
    cancel: Arc<AtomicBool>,
    pause: Pause,
    progress: Progress,
    io: Arc<IoThreads>,
}

impl Controls {
    fn stop(&self) {
        if self.cancel.swap(true, Ordering::Relaxed) {
            return;
        }
        self.pause.yield_to_priority(false);
        // Some drivers cannot cancel a call, and Windows then returns only
        // when the drive answers. The answers to the window do not wait for
        // that. Once only: a second time would end the calls that clean up.
        let io = Arc::clone(&self.io);
        gozler_winfs::threads::spawn(move || io.cancel());
    }
}

/// Does what the window asks, and tells it how far the run is, until
/// `is_finished`.
fn answer(
    channel: &mut Channel,
    controls: &Controls,
    is_finished: impl Fn() -> bool,
) -> Result<(), u32> {
    let Controls {
        pause, progress, ..
    } = controls;
    let mut told = (Instant::now(), pause.beats());
    let mut owes_quiet = false;
    while !is_finished() {
        match channel.receive(LOOK)? {
            Some(ToAdministrator::Cancel) => {
                owes_quiet = false;
                controls.stop();
            }
            Some(ToAdministrator::Pause) => {
                owes_quiet = true;
                pause.yield_to_priority(true);
            }
            Some(ToAdministrator::Resume) => pause.yield_to_priority(false),
            Some(ToAdministrator::Orders(_)) => return Err(ERROR_INVALID_DATA),
            None => {}
        }
        if owes_quiet && pause.is_quiet() {
            owes_quiet = false;
            channel.send(&ToWindow::Quiet)?;
        }
        // Without a beat every call hangs, which the window's queue sees by
        // the silence.
        let beats = pause.beats();
        if told.0.elapsed() >= TELL && beats != told.1 {
            told = (Instant::now(), beats);
            channel.send(&ToWindow::Progress {
                items: progress.items().saturating_sub(progress.known()),
                bytes: progress.bytes(),
            })?;
        }
    }
    Ok(())
}

/// The folders that hold the source files, which stay where they are while
/// the run reads the files by their paths.
pub(super) struct Sources(Mutex<HashMap<PathBuf, HeldFolder>>);

impl Sources {
    /// Lets go of the folders of the files `reached`, so that a move can
    /// delete those that it emptied.
    pub(super) fn release(&self, reached: &[PathBuf]) {
        let mut held = self.0.lock().expect("no engine worker panics");
        for folder in reached.iter().filter_map(|path| path.parent()) {
            held.remove(folder);
        }
    }

    /// Holds the folder above each file, or above the selected entry that a
    /// delete goes down from. Returns the files whose folder cannot be held,
    /// by index, with Windows' error. A run that `continues` can have deleted
    /// a folder that it emptied, and prepare then finds its files done.
    fn hold(request: &Request, retry: &Rerun, continues: bool) -> (Sources, HashMap<usize, u32>) {
        let mut anchors: Vec<(PathBuf, usize)> = Vec::new();
        let files = (retry.files.iter().enumerate()).map(|(index, file)| (&*file.path, index));
        if matches!(request, Request::Delete { .. }) {
            let below = files.map(|(path, index)| (path, Some(index)));
            for (root, branch) in retry.branches(below) {
                let root = crate::receive::plain(&root);
                branch.each(&mut |index| anchors.push((root.clone(), index)));
            }
        } else {
            anchors.extend(files.map(|(path, index)| (path.to_path_buf(), index)));
        }
        let whole = Paths::of(anchors.iter().map(|(path, _)| path.as_path()));
        let mut held = HashMap::new();
        let mut refused = HashMap::new();
        let mut failed: HashMap<PathBuf, u32> = HashMap::new();
        for (path, index) in anchors {
            let Some(folder) = path.parent() else {
                refused.insert(index, ERROR_PATH_NOT_FOUND);
                continue;
            };
            // Another file of the retry is this folder or one above it, and
            // its run would take the file that holds the folder along.
            if held.contains_key(folder) || whole.holds(folder) {
                continue;
            }
            if let Some(&error) = failed.get(folder) {
                refused.insert(index, error);
                continue;
            }
            match HeldFolder::new(&verbatim(&units(folder))) {
                Ok(holding) => {
                    held.insert(folder.to_path_buf(), holding);
                }
                Err(error) if continues && is_gone(error.code) => {}
                Err(error) => {
                    failed.insert(folder.to_path_buf(), error.code);
                    refused.insert(index, error.code);
                }
            }
        }
        (Sources(Mutex::new(held)), refused)
    }
}

/// Runs the files with this engine, in the process that has the rights.
fn carry_out(ordered: &Ordered, controls: &Controls) -> Report {
    let Ordered {
        request,
        settings,
        rule,
        retry,
    } = ordered;
    let Controls {
        cancel,
        pause,
        progress,
        io,
    } = controls;
    let mut end = End::Complete;
    let mut listed = Vec::new();
    let mut reached = Vec::new();
    let mut lost = false;

    let continues = matches!(rule.run, Run::Continue { .. });
    let (held, refused) = Sources::hold(request, retry, continues);
    let mut files = Vec::new();
    for (index, file) in retry.files.iter().enumerate() {
        match refused.get(&index) {
            Some(&error) => {
                progress.add_items(1);
                let failed = Listed {
                    reason: Reason::Failed(error),
                    ..file.clone()
                };
                progress.list(&mut listed, failed);
            }
            None => files.push(file.clone()),
        }
    }
    let request = again::request(request, &files, Retry::Again);
    let retry = Rerun {
        files: files.into(),
        ..retry.clone()
    };
    if let Some(request) = request.filter(|_| !retry.files.is_empty()) {
        let preparing = Preparation {
            settings,
            rule: *rule,
            index: &Gozlerd,
            cancel,
            pause: None,
            retry: Some(&retry),
            lost: &[],
        };
        match prepare(&request, &preparing) {
            Err(_) if cancel.load(Ordering::Relaxed) => end = End::Cancelled,
            Err(refusal) => {
                end = End::Refused(refusal);
                listed.extend(end.list(asked(&request, Some(&retry))));
            }
            Ok(ready) => {
                lost |= !ready.aside.locations.is_empty();
                let mut left = ready.aside.entries;
                let mut failures = ready.failures;
                for (plan, mut work) in ready.work {
                    if let Work::Transfer(transfer) = &mut work
                        && let Some(ring) = &mut transfer.plan.ring
                    {
                        // `CopyFile2` follows a link that takes the name of
                        // a new file; the ring does not.
                        ring.from = Some(0);
                    }
                    let start = Start {
                        work,
                        failures: std::mem::take(&mut failures),
                        choice: rule.choice,
                        run: rule.run,
                    };
                    let reach = plan.reach();
                    let done = run(
                        start,
                        &Execution {
                            settings,
                            request: Some(&request),
                            retry: Some(&retry),
                            cancel,
                            closing: &AtomicBool::new(false),
                            pause,
                            reach: &reach,
                            progress,
                            io,
                            index: &Gozlerd,
                            kept: &Kept::default(),
                            ahead: &|_: &[u16]| 0,
                            count: &|_| (),
                            held: Some(&held),
                        },
                    );
                    lost |= reach.is_lost();
                    listed.extend(done.outcome.listed);
                    left.extend(done.left);
                    reached.extend(done.reached);
                    if matches!(end, End::Complete | End::Cancelled)
                        && done.outcome.end != End::Complete
                    {
                        end = done.outcome.end;
                    }
                }
                listed.extend(not_in_work(failures, progress));
                listed.extend(end.list(left));
            }
        }
    }
    let items = progress.items().saturating_sub(progress.known());
    Report::new(&end, (&listed, lost), &reached, (items, progress.bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{Destination, OperationId, Place};
    use crate::{Policy, SpeedSettings};

    fn row(path: &str, folder: &str) -> Listed {
        Listed {
            to: Some(Place {
                folder: Path::new(folder).into(),
                name: None,
                before: Default::default(),
            }),
            ..Listed::new(path.into(), Reason::Failed(ERROR_ACCESS_DENIED))
        }
    }

    /// Orders for `file` of a copy of `C:\src`, as the process reads them.
    fn ordered(file: Listed) -> Option<Ordered> {
        let request = Request::Copy {
            sources: vec![r"C:\src".into()],
            destination: Destination::Folder(r"D:\out".into()),
            policy: Policy::UpdateNewer,
            left_out: Vec::new(),
        };
        let files = vec![file];
        let asked = again::request(&request, &files, Retry::Again).expect("a copy");
        let retry = Rerun::new(OperationId(1), (files, Retry::Again), &request, &[]);
        let run = Run::First { started: None };
        let settings = SpeedSettings::automatic();
        let orders = Orders::new(&retry, &asked, (run, 7), &settings).expect("orders");
        let text = serde_json::to_vec(&orders).expect("serialize");
        let orders: Orders = serde_json::from_slice(&text).expect("parse");
        orders.restore()
    }

    /// The process has rights that the person's programs lack, so a file that
    /// nobody chose, a way up out of a folder and a server are refused.
    #[test]
    fn orders_outside_the_selection_are_refused() {
        let good = ordered(row(r"C:\SRC\a\b.txt", r"D:\out\src\a")).expect("a denied file");
        assert_eq!(good.retry.files.len(), 1);
        assert_eq!(good.rule.run.started(), Some(7));
        for (path, folder) in [
            (r"C:\other\b.txt", r"D:\out"),
            (r"C:\src2\b.txt", r"D:\out"),
            (r"C:\src\..\other\b.txt", r"D:\out"),
            (r"C:\src\b.txt:stream", r"D:\out"),
            (r"C:\src\b.txt", r"D:\out\..\Windows"),
            (r"C:\src\b.txt", r"\\nas\out"),
        ] {
            assert!(ordered(row(path, folder)).is_none(), "{path} to {folder}");
        }
        let in_use = Listed {
            reason: Reason::Failed(32),
            ..row(r"C:\src\b.txt", r"D:\out")
        };
        assert!(ordered(in_use).is_none(), "Windows did not deny it");
    }

    /// A length that the other end invents must neither allocate nor panic,
    /// and half a message must wait for its rest.
    #[test]
    fn a_damaged_message_is_an_error() {
        let take = |length: u32, text: &[u8]| {
            let mut bytes = length.to_le_bytes().to_vec();
            bytes.extend_from_slice(text);
            take_message::<ToAdministrator>(&mut bytes).map(|message| message.is_some())
        };
        assert_eq!(take(8, br#""Cancel""#), Ok(true));
        assert_eq!(take(8, br#""Canc"#), Ok(false));
        assert_eq!(take(u32::MAX, b""), Err(ERROR_INVALID_DATA));
        assert_eq!(take(3, b"abc"), Err(ERROR_INVALID_DATA));
        assert_eq!(take(13, br#"{"Orders":{}}"#), Err(ERROR_INVALID_DATA));
    }

    /// Nothing on the command line may name a pipe of another PC.
    #[test]
    fn a_key_that_is_no_key_starts_nothing() {
        for key in ["", r"x\..\..\nas\pipe\gozler", "0123"] {
            assert_eq!(serve(key), Err(ERROR_INVALID_PARAMETER));
        }
    }
}
