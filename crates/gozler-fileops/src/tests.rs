//! Tests on real folders, which each test creates under the system's
//! temporary folder. None reads or writes any other folder, and none needs
//! a running gozlerd.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use gozler_core::proto::{
    ClassTotals, CompareRequest, Compared, TreeEntry, TreeFolder, TreeRequest,
};
use gozler_winfs::{
    Access, FileIdentity, Reparse, RingOpen, allocated_size, create_ring_destination, open_entry,
    path_attributes, set_path_attributes, system_time, verbatim,
};

use crate::again::{self, Rerun};
use crate::at_once::{Drives, Kept};
use crate::conflicts::{Before, Rule, Run, UNFINISHED};
use crate::copy::{Copied, Copying, Source, TargetVolume, copy};
use crate::delete::{Disposition, Stayed, walk::Deleting};
use crate::identity::{Identity, units};
use crate::io_threads::IoThreads;
use crate::listing::{FILES_PER_ITEM, LISTING_WORDS};
use crate::location::{Location, Reach};
use crate::names::Names;
use crate::operation::{Found, Pause, Progress};
use crate::place::{Below, Target, replace_with};
use crate::prepare::{Preparation, Work};
use crate::receive::{read_listed, receive};
use crate::ring_plan::{Layout, OVERLAPPED_FROM};
use crate::saved::{self, Saved};
use crate::totals::Index;
use crate::volumes::{CopyPlan, Local, VolumeClass};
use crate::win32::{
    ERROR_CANCELLED, ERROR_INVALID_DATA, ERROR_NOT_SAME_DEVICE, ERROR_REQUEST_ABORTED,
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_SYSTEM,
};
use crate::{
    Count, Destination, End, Engine, InUse, LargeFileLimit, LeftOut, Listed, NoFit, OperationId,
    Outcome, Place, Policy, Queue, Reason, Refusal, Rename, Renamed, Request, Retried, Retry,
    Retrying, RingBlock, RingBuffer, RingHardDisk, RingSsd, Shortfalls, Skipped, SourcesFolder,
    SpeedSettings, State, SyncAction, Taken, Total,
};

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_SHARING_VIOLATION: u32 = 32;
const ERROR_LOCK_VIOLATION: u32 = 33;
const ERROR_ALREADY_EXISTS: u32 = 183;

/// A folder of its own under the temporary folder, removed when dropped.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new(test: &str) -> Scratch {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gozler-fileops-{}-{n}-{test}", std::process::id()));
        fs::create_dir_all(&path).expect("create the test folder");
        Scratch(path)
    }

    pub(super) fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.0.join(relative)
    }

    pub(super) fn write(&self, relative: impl AsRef<Path>, contents: &[u8]) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().expect("a file has a folder")).expect("create folders");
        fs::write(&path, contents).expect("write a file");
        path
    }

    fn file(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.write(relative, b"gozler")
    }

    /// The saved file of this test's queues.
    pub(super) fn saved(&self) -> PathBuf {
        self.path("operations.json")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .raw_arg(format!(
            r#"/c mklink /J "{}" "{}" >nul"#,
            link.display(),
            target.display()
        ))
        .status()
        .expect("run mklink");
    assert!(status.success(), "mklink /J failed");
}

fn make_read_only(path: &Path) {
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).expect("make read-only");
}

/// gozlerd as the tests see it: it gives no total and names no large file,
/// so no prepare has a total, and no test depends on the gozlerd of the
/// machine.
pub(super) struct NoIndex;

impl Index for NoIndex {
    fn below(
        &self,
        folders: &[&Identity],
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
    ) -> Vec<Option<Total>> {
        vec![None; folders.len()]
    }
}

/// gozlerd answering one total for every folder.
struct Answers(Total);

impl Index for Answers {
    fn below(
        &self,
        folders: &[&Identity],
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
    ) -> Vec<Option<Total>> {
        vec![Some(self.0); folders.len()]
    }
}

/// gozlerd comparing every entry with one answer, and keeping what it was
/// asked.
struct Compares(Compared, Arc<Mutex<Vec<CompareRequest>>>);

impl Index for Compares {
    fn below(
        &self,
        folders: &[&Identity],
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
    ) -> Vec<Option<Total>> {
        vec![None; folders.len()]
    }

    fn compare(
        &self,
        request: CompareRequest,
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
    ) -> Option<Vec<Option<Compared>>> {
        let answers = vec![Some(self.0.clone()); request.entries.len()];
        self.1.lock().expect("no test thread panics").push(request);
        Some(answers)
    }
}

/// gozlerd giving the tree of each of these folders, in this order. Each holds
/// only files.
struct Gives(Mutex<mpsc::Receiver<PathBuf>>);

impl Index for Gives {
    fn below(
        &self,
        folders: &[&Identity],
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
    ) -> Vec<Option<Total>> {
        vec![None; folders.len()]
    }

    fn tree(
        &self,
        _: TreeRequest,
        _: &Arc<AtomicBool>,
        _: Option<Instant>,
        folder: &mut dyn FnMut(TreeFolder),
    ) -> bool {
        let folders = self.0.lock().expect("no test thread panics");
        let Ok(path) = folders.try_recv() else {
            return false;
        };
        let entries = (fs::read_dir(path).expect("list the folder"))
            .map(|entry| {
                let entry = entry.expect("read an entry");
                let stat = entry.metadata().expect("its metadata");
                TreeEntry {
                    name: entry.file_name().into_string().expect("a valid name"),
                    attributes: stat.file_attributes(),
                    size: stat.file_size(),
                    mtime: stat.last_write_time() as i64,
                }
            })
            .collect();
        folder(TreeFolder {
            path: String::new(),
            entries,
        });
        true
    }
}

/// gozlerd that answers only when the test drops the sender, or after 60 s:
/// longer than [`Watched::wait`] waits, so an operation that waits for it
/// fails the test, and short enough that the queue's threads still end.
struct Held(Mutex<mpsc::Receiver<()>>);

impl Index for Held {
    fn below(
        &self,
        folders: &[&Identity],
        _: &Arc<AtomicBool>,
        until: Option<Instant>,
    ) -> Vec<Option<Total>> {
        let held = self.0.lock().expect("no test thread panics");
        let wait = until.map_or(Duration::from_secs(60), |until| {
            until.saturating_duration_since(Instant::now())
        });
        let total = match held.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            _ => Some(Total { items: 1, bytes: 0 }),
        };
        vec![total; folders.len()]
    }
}

/// A queue whose wakes the test waits on.
struct Watched {
    queue: Queue,
    wakes: mpsc::Receiver<()>,
}

impl Watched {
    fn new(saved: &Path) -> Watched {
        Watched::with_index(saved, Box::new(NoIndex))
    }

    fn with_index(saved: &Path, index: Box<dyn Index>) -> Watched {
        let (woken, wakes) = mpsc::channel();
        let queue = Queue::with_index(saved, index, move || {
            let _ = woken.send(());
        });
        Watched { queue, wakes }
    }

    fn state(&self, id: OperationId) -> State {
        let operations = self.queue.operations();
        let operation = (operations.into_iter())
            .find(|operation| operation.id == id)
            .expect("the operation");
        operation.state
    }

    /// Waits until `id`'s state passes `until`, and returns it.
    fn wait(&self, id: OperationId, until: impl Fn(&State) -> bool) -> State {
        loop {
            let state = self.state(id);
            if until(&state) {
                return state;
            }
            self.wakes
                .recv_timeout(Duration::from_secs(30))
                .expect("the operation moves on within 30 s");
        }
    }

    fn prepared(&self, request: Request) -> (OperationId, crate::Prepared) {
        let id = self.queue.prepare(request, SpeedSettings::automatic());
        match self.wait(id, |state| !matches!(state, State::Preparing)) {
            State::Prepared(prepared) => (id, prepared),
            state => panic!("not prepared: {state:?}"),
        }
    }

    fn ended(&self, id: OperationId) -> Outcome {
        // A cancelled operation shows as ended before its threads have.
        let whole = |state: &State| matches!(state, State::Ended(_)) && self.queue.has_ended(id);
        match self.wait(id, whole) {
            State::Ended(outcome) => (*outcome).clone(),
            _ => unreachable!("waited for the end"),
        }
    }

    fn compared(
        &self,
        source: &Path,
        destination: &Path,
        mirror: bool,
    ) -> (OperationId, Arc<crate::Comparison>) {
        let (id, _) = self.prepared(Request::Synchronize {
            source: source.to_path_buf(),
            destination: destination.to_path_buf(),
            mirror,
        });
        self.queue.submit(id).expect("prepared comparison");
        match self.wait(id, |state| {
            matches!(state, State::Compared(_) | State::Ended(_))
        }) {
            State::Compared(comparison) => (
                id,
                comparison.upgrade().expect("the queue retains the preview"),
            ),
            state => panic!("not compared: {state:?}"),
        }
    }

    /// The taken entries once `done` says they followed the operations,
    /// which they do a moment after a change, with a wake of their own.
    fn taken_when(&self, done: impl Fn(&Taken) -> bool) -> Arc<Taken> {
        loop {
            let taken = self.queue.taken();
            if done(&taken) {
                return taken;
            }
            self.wakes
                .recv_timeout(Duration::from_secs(30))
                .expect("the taken entries follow within 30 s");
        }
    }

    /// Prepares and submits `request` with `choice`, and waits for its end.
    fn run(&self, request: Request, choice: Option<Policy>) -> Outcome {
        let (id, _) = self.prepared(with_policy(request, choice));
        self.queue.submit(id).expect("prepared");
        self.ended(id)
    }
}

#[test]
fn direct_mirror_uses_the_copy_target_and_preserves_its_siblings() {
    let scratch = Scratch::new("direct-mirror");
    let source = scratch
        .write(r"source\new.txt", b"new")
        .parent()
        .unwrap()
        .to_path_buf();
    let extra = scratch.write(r"destination\source\extra.txt", b"extra");
    let sibling = scratch.write(r"destination\sibling.txt", b"keep");
    let watched = Watched::new(&scratch.saved());
    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        source.clone(),
        Destination::Folder(scratch.path("destination")),
        true,
        SpeedSettings::automatic(),
    );
    assert!(matches!(
        watched.wait(id, |state| !matches!(state, State::Preparing)),
        State::Prepared(_)
    ));
    watched
        .queue
        .submit(id)
        .expect("prepared direct comparison");
    assert!(watched.ended(id).succeeded);
    assert_eq!(
        fs::read(scratch.path(r"destination\source\new.txt")).unwrap(),
        b"new"
    );
    assert!(!extra.exists());
    assert_eq!(fs::read(sibling).unwrap(), b"keep");

    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        source,
        Destination::Typed(scratch.path(r"missing\renamed")),
        false,
        SpeedSettings::automatic(),
    );
    assert!(matches!(
        watched.wait(id, |state| !matches!(state, State::Preparing)),
        State::Prepared(_)
    ));
    watched.queue.submit(id).expect("prepared new destination");
    assert!(watched.ended(id).succeeded);
    assert_eq!(
        fs::read(scratch.path(r"missing\renamed\new.txt")).unwrap(),
        b"new"
    );
}

/// A Mirror without an index compares what its copy listed at the destination,
/// and lists a folder that the copy wrote into itself. It must delete the
/// extras of both, `kept` and `deep`, and keep each file there that the source
/// has.
#[test]
fn a_direct_mirror_deletes_the_extras_that_its_copy_listed() {
    let scratch = Scratch::new("direct-mirror-listed");
    let source = scratch.write(r"source\deep\same.txt", b"same");
    scratch.write(r"source\deep\new.txt", b"new");
    scratch.write(r"source\added\file.txt", b"added");
    let extra = scratch.write(r"destination\source\deep\extra.txt", b"extra");
    let inside = scratch.write(r"destination\source\deep\gone\inside.txt", b"inside");
    let same = scratch.path(r"destination\source\deep\same.txt");
    fs::copy(source, &same).expect("a copy with the date of its source");
    let unchanged = scratch.write(r"source\kept\same.txt", b"same");
    let listed = scratch.write(r"destination\source\kept\extra.txt", b"extra");
    let same = scratch.path(r"destination\source\kept\same.txt");
    fs::copy(unchanged, &same).expect("a copy with the date of its source");
    let watched = Watched::new(&scratch.saved());
    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        scratch.path("source"),
        Destination::Folder(scratch.path("destination")),
        true,
        SpeedSettings::automatic(),
    );
    watched.wait(id, |state| matches!(state, State::Prepared(_)));
    watched.queue.submit(id).expect("prepared");
    assert!(watched.ended(id).succeeded);
    let read = |path: &str| fs::read(scratch.path(path)).expect("it is there");
    assert_eq!(read(r"destination\source\deep\same.txt"), b"same");
    assert_eq!(read(r"destination\source\deep\new.txt"), b"new");
    assert_eq!(read(r"destination\source\added\file.txt"), b"added");
    assert_eq!(read(r"destination\source\kept\same.txt"), b"same");
    assert!(!extra.exists());
    assert!(!listed.exists());
    assert!(!inside.parent().expect("its folder").exists());
}

/// A synchronization into the root of a drive copies its source folder without
/// a name, because a root stands in no folder under a name. The entries must
/// go into the destination folder itself, beside what it holds, and into no
/// folder that is named after the source.
#[test]
fn a_folder_without_a_name_fills_the_destination_itself() {
    let scratch = Scratch::new("unnamed");
    scratch.write(r"source\top.txt", b"top");
    scratch.write(r"source\deep\new.txt", b"new");
    let kept = scratch.write(r"out\deep\kept.txt", b"kept");
    let outcome = run(Request::Copy {
        sources: vec![scratch.path("source")],
        destination: Destination::Named {
            folder: scratch.path("out"),
            name: OsString::new(),
        },
        policy: Policy::UpdateChanged,
        left_out: Vec::new(),
    });
    assert!(outcome.succeeded, "{outcome:?}");
    let read = |path: &str| fs::read(scratch.path(path)).expect("it is there");
    assert_eq!(read(r"out\top.txt"), b"top");
    assert_eq!(read(r"out\deep\new.txt"), b"new");
    assert!(kept.exists());
    assert!(!scratch.path(r"out\source").exists());
}

/// When the index gives both trees, the thread that compared them also copies
/// and deletes. It must do the whole Mirror without a question to the person.
#[test]
fn a_direct_mirror_that_the_index_compares_copies_and_deletes() {
    let scratch = Scratch::new("direct-mirror-index");
    scratch.write(r"source\new.txt", b"new");
    let extra = scratch.write(r"destination\source\extra.txt", b"extra");
    let (give, folders) = mpsc::channel();
    for folder in ["source", r"destination\source"] {
        give.send(scratch.path(folder)).expect("the index waits");
    }
    let index = Box::new(Gives(Mutex::new(folders)));
    let watched = Watched::with_index(&scratch.saved(), index);
    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        scratch.path("source"),
        Destination::Folder(scratch.path("destination")),
        true,
        SpeedSettings::automatic(),
    );
    watched.wait(id, |state| matches!(state, State::Prepared(_)));
    watched.queue.submit(id).expect("prepared");
    assert!(watched.ended(id).succeeded);
    let new = scratch.path(r"destination\source\new.txt");
    assert_eq!(fs::read(new).expect("it is copied"), b"new");
    assert!(!extra.exists());
}

/// The folder where a drive was mounted is empty while the drive is away. A
/// Mirror started without a look at the comparison would then delete the whole
/// backup, so it waits until the person has seen the comparison.
#[test]
fn a_direct_mirror_of_an_empty_folder_waits_for_the_person() {
    let scratch = Scratch::new("direct-mirror-empty");
    fs::create_dir(scratch.path("source")).expect("an empty source");
    let kept = scratch.write(r"destination\source\kept.txt", b"keep");
    let watched = Watched::new(&scratch.saved());
    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        scratch.path("source"),
        Destination::Folder(scratch.path("destination")),
        true,
        SpeedSettings::automatic(),
    );
    watched.wait(id, |state| matches!(state, State::Prepared(_)));
    watched.queue.submit(id).expect("prepared");
    let state = watched.wait(id, |state| {
        matches!(state, State::Compared(_) | State::Ended(_))
    });
    assert!(matches!(state, State::Compared(_)), "{state:?}");
    assert!(kept.exists());
}

/// One name that a file has here and a folder there must not keep the other
/// files from being copied. Mirror must keep the extras then, and most of all
/// those in the folder that has the name.
#[test]
fn a_mirror_copies_all_but_a_conflict_and_keeps_the_extras() {
    for is_reviewed in [false, true] {
        let scratch = Scratch::new(&format!("mirror-conflict-{is_reviewed}"));
        let conflict = scratch.write(r"source\conflict", b"file");
        scratch.write(r"source\new.txt", b"new");
        let inside = scratch.write(r"destination\source\conflict\inside.txt", b"keep");
        let extra = scratch.write(r"destination\source\extra.txt", b"keep");
        let watched = Watched::new(&scratch.saved());
        let id = if is_reviewed {
            let request = Request::Synchronize {
                source: scratch.path("source"),
                destination: scratch.path(r"destination\source"),
                mirror: true,
            };
            (watched.queue).prepare(request, SpeedSettings::automatic())
        } else {
            let reserved = watched.queue.reserve_id();
            let id = reserved.id();
            watched.queue.synchronize_reserved(
                reserved,
                scratch.path("source"),
                Destination::Folder(scratch.path("destination")),
                true,
                SpeedSettings::automatic(),
            );
            id
        };
        watched.wait(id, |state| matches!(state, State::Prepared(_)));
        watched.queue.submit(id).expect("prepared");
        if is_reviewed {
            watched.wait(id, |state| matches!(state, State::Compared(_)));
            watched.queue.synchronize(id).expect("reviewed");
        }
        let outcome = watched.ended(id);
        assert_eq!(outcome.end, End::Complete);
        let listed: Vec<_> = (outcome.listed.iter())
            .map(|entry| (entry.path.clone(), entry.reason))
            .collect();
        assert_eq!(
            listed,
            [
                (conflict, Reason::Failed(ERROR_ALREADY_EXISTS)),
                (scratch.path(r"destination\source"), Reason::ExtrasKept),
            ]
        );
        let new = scratch.path(r"destination\source\new.txt");
        assert_eq!(fs::read(new).expect("it is copied"), b"new");
        for kept in [inside, extra] {
            assert_eq!(fs::read(kept).expect("it stays"), b"keep");
        }
    }
}

#[test]
fn synchronization_waits_for_commit_releases_devices_and_keeps_extras_by_default() {
    let scratch = Scratch::new("sync-commit");
    let source = scratch.path("source");
    let destination = scratch.path("destination");
    scratch.write(r"source\a.txt", b"updated");
    scratch.write(r"destination\a.txt", b"old");
    scratch.write(r"destination\extra.txt", b"keep");
    fs::create_dir(source.join("empty")).expect("empty source folder");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) = watched.compared(&source, &destination, false);
    assert_eq!(comparison.with_action(SyncAction::Replace).len(), 1);
    assert_eq!(comparison.with_action(SyncAction::Add).len(), 1);
    assert_eq!(
        fs::read(destination.join("a.txt")).expect("not committed"),
        b"old"
    );
    assert!(!destination.join("empty").exists());
    let other = scratch.write("other.txt", b"other");
    let ordinary = watched.run(
        Request::Copy {
            sources: vec![other],
            destination: Destination::Folder(scratch.path("other-out")),
            policy: Policy::UpdateChanged,
            left_out: Vec::new(),
        },
        None,
    );
    assert!(
        ordinary.succeeded,
        "the preview holds no grant: {ordinary:?}"
    );
    drop(comparison);
    watched.queue.synchronize(id).expect("reviewed");
    assert!(watched.ended(id).succeeded);
    assert_eq!(
        fs::read(destination.join("a.txt")).expect("updated"),
        b"updated"
    );
    assert!(destination.join("empty").is_dir());
    assert_eq!(
        fs::read(destination.join("extra.txt")).expect("kept by default"),
        b"keep"
    );
    let (id, comparison) = watched.compared(&source, &destination, false);
    assert_eq!(comparison.with_action(SyncAction::Unchanged).len(), 2);
    drop(comparison);
    watched
        .queue
        .synchronize(id)
        .expect("unchanged reviewed files");
    assert!(
        watched.ended(id).succeeded,
        "unchanged metadata is resolved work"
    );
}

#[test]
fn synchronization_deletes_only_unchanged_approved_extras_and_empty_folders() {
    let scratch = Scratch::new("sync-approved");
    fs::create_dir(scratch.path("source")).expect("source");
    let gone = scratch.write(r"destination\gone.txt", b"gone");
    let changed = scratch.write(r"destination\changed.txt", b"old");
    let returned = scratch.write(r"destination\returned.txt", b"destination");
    let child = scratch.write(r"destination\extra\old.txt", b"old");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), true);
    drop(comparison);
    fs::write(&changed, b"changed since preview").expect("change a candidate");
    scratch.write(r"source\returned.txt", b"arrived since preview");
    let arrived = scratch.write(r"destination\extra\new.txt", b"unapproved");
    watched.queue.synchronize(id).expect("reviewed");
    let outcome = watched.ended(id);
    assert_eq!(outcome.end, End::Complete);
    assert!(!gone.exists());
    assert!(!child.exists());
    assert_eq!(
        fs::read(&changed).expect("changed candidate kept"),
        b"changed since preview"
    );
    assert_eq!(
        fs::read(returned).expect("source arrived, candidate kept"),
        b"destination"
    );
    assert_eq!(
        fs::read(arrived).expect("unapproved child kept"),
        b"unapproved"
    );
    assert!(rows(&outcome.listed).contains(&(changed, Reason::SynchronizationChanged)));
}

/// An extra that a program has open must be the only row of the result. A row
/// for each folder above it, which stays because of it, hides the file that
/// the person has to close.
#[test]
fn a_mirror_lists_an_extra_that_is_open_and_not_the_folders_above_it() {
    let scratch = Scratch::new("sync-held-extra");
    scratch.write(r"source\a.txt", b"source");
    let held = scratch.write(r"destination\old\a\b\held.txt", b"held");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), true);
    drop(comparison);
    let program = fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ only
        .open(&held)
        .expect("hold the extra");
    watched.queue.synchronize(id).expect("reviewed");
    let outcome = watched.ended(id);
    drop(program);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&held, ERROR_SHARING_VIOLATION)]
    );
    assert!(held.exists());
}

/// A file that the person deletes while the comparison is open needs no copy.
/// A row that says it couldn't be copied sends the person to look for a
/// problem that is none.
#[test]
fn a_synchronization_does_not_list_a_file_that_is_gone_since_the_comparison() {
    let scratch = Scratch::new("sync-gone");
    let gone = scratch.write(r"source\gone.txt", b"gone");
    scratch.write(r"source\new.txt", b"new");
    fs::create_dir(scratch.path("destination")).expect("a destination");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), false);
    drop(comparison);
    fs::remove_file(gone).expect("delete it at the source");
    watched.queue.synchronize(id).expect("reviewed");
    let outcome = watched.ended(id);
    assert!(outcome.succeeded, "{outcome:?}");
    assert_eq!(rows(&outcome.listed), []);
    let there = [PathBuf::from("new.txt")];
    assert_eq!(files_below(&scratch.path("destination")), there);
}

#[test]
fn synchronization_keeps_extras_when_a_required_copy_fails() {
    let scratch = Scratch::new("sync-failed-copy");
    scratch.write(r"source\a.txt", b"source");
    let extra = scratch.write(r"destination\extra.txt", b"keep");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), true);
    drop(comparison);
    fs::create_dir(scratch.path(r"destination\a.txt")).expect("racing type mismatch");
    watched.queue.synchronize(id).expect("reviewed");
    let outcome = watched.ended(id);
    assert!(!outcome.succeeded);
    assert_eq!(fs::read(extra).expect("no deletion phase"), b"keep");
}

#[test]
fn synchronization_keeps_extras_when_its_source_folder_is_replaced() {
    let scratch = Scratch::new("sync-source-change");
    let source = scratch.path("source");
    scratch.write(r"source\a.txt", b"source");
    let extra = scratch.write(r"destination\extra.txt", b"keep");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) = watched.compared(&source, &scratch.path("destination"), true);
    drop(comparison);
    fs::rename(&source, scratch.path("old-source")).expect("rename retained root");
    fs::create_dir(&source).expect("replace the chosen root binding");
    watched.queue.synchronize(id).expect("reviewed");
    assert_eq!(
        watched.ended(id).end,
        End::Refused(Refusal::SynchronizationChanged)
    );
    assert_eq!(fs::read(extra).expect("no deletion phase"), b"keep");
}

/// A log that a program writes changes between the comparison and the end of
/// each run. A Mirror that refused for it would never delete an extra.
#[test]
fn a_file_that_changes_after_the_comparison_does_not_stop_a_mirror() {
    let scratch = Scratch::new("sync-log");
    let log = scratch.write(r"source\app.log", b"one line");
    let extra = scratch.write(r"destination\extra.txt", b"extra");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), true);
    drop(comparison);
    fs::write(&log, b"one line and another").expect("change the source");
    watched.queue.synchronize(id).expect("reviewed");
    assert_eq!(watched.ended(id).end, End::Complete);
    assert!(!extra.exists());
}

/// A file that the person renamed at the source stands at the destination
/// under its old name, as an extra. While its new name cannot be copied, the
/// extra is the only copy there. So is any extra while a folder cannot be read,
/// because the folder can hold it now. Windows' own folders hold none.
#[test]
fn a_mirror_keeps_what_an_unreadable_source_could_hold() {
    const EVERYONE: &str = "*S-1-1-0";
    let scratch = Scratch::new("sync-unreadable");
    let renamed = scratch.write(r"file\new name.txt", b"the data");
    let old_name = scratch.write(r"file-out\old name.txt", b"the data");
    scratch.write(r"folder\secret\inside.txt", b"hidden");
    let secret = scratch.path(r"folder\secret");
    let inside = scratch.write(r"folder-out\secret\inside.txt", b"hidden");
    let extra = scratch.write(r"folder-out\extra.txt", b"extra");
    scratch.write(r"drive\of Windows\inside.txt", b"hidden");
    let of_windows = scratch.path(r"drive\of Windows");
    set_path_attributes(
        &units(&of_windows),
        FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM,
    )
    .expect("make it a folder of Windows");
    let extra_of_drive = scratch.write(r"drive-out\extra.txt", b"extra");
    for path in [&renamed, &secret, &of_windows] {
        icacls(path, &["/deny", &format!("{EVERYONE}:(RD)")]);
    }
    let watched = Watched::new(&scratch.saved());
    let mirror = |from: &str, to: &str| {
        let (id, comparison) = watched.compared(&scratch.path(from), &scratch.path(to), true);
        drop(comparison);
        watched.queue.synchronize(id).expect("reviewed");
        watched.ended(id)
    };
    let (file, folder) = (mirror("file", "file-out"), mirror("folder", "folder-out"));
    let drive = mirror("drive", "drive-out");
    for path in [&renamed, &secret, &of_windows] {
        icacls(path, &["/remove:d", EVERYONE]);
    }

    assert_eq!(file.end, End::Complete);
    let kept = (scratch.path("file-out"), Reason::ExtrasKept);
    assert_eq!(
        rows(&file.listed),
        [failed(&renamed, ERROR_ACCESS_DENIED), kept]
    );
    assert!(old_name.exists());

    assert_eq!(folder.end, End::Complete);
    let kept = (scratch.path("folder-out"), Reason::ExtrasKept);
    assert_eq!(
        rows(&folder.listed),
        [failed(&secret, ERROR_ACCESS_DENIED), kept]
    );
    assert!(inside.exists());
    assert!(extra.exists());

    assert_eq!(drive.end, End::Complete);
    assert!(!extra_of_drive.exists());
}

/// Creates `folder` as Linux programs do, so that it can hold names that differ
/// only in capitals. Returns whether Windows let it.
fn tells_capitals(folder: &Path) -> bool {
    fs::create_dir_all(folder).expect("a folder");
    let status = Command::new("fsutil")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(folder)
        .arg("enable")
        .stdout(std::process::Stdio::null())
        .status();
    let tells = status.expect("run fsutil").success();
    if !tells {
        eprintln!("not checked: Windows refuses a folder that tells capitals apart");
    }
    tells
}

/// A folder that Linux programs made can hold names that differ only in
/// capitals, of which the destination takes one. Each synchronization must
/// leave the others out and list them: a number in their name made one more
/// file at every run, and a second folder merged into the first wrote over its
/// files. The name that the destination has keeps its place, or the backup of
/// one file would be replaced by another.
#[test]
fn a_synchronization_leaves_out_names_that_differ_only_in_capitals() {
    let scratch = Scratch::new("sync-capitals");
    let (source, out) = (scratch.path("source"), scratch.path("out"));
    if !tells_capitals(&source) || !tells_capitals(&source.join("sub")) {
        return;
    }
    let watched = Watched::new(&scratch.saved());
    let synchronized = || {
        let (id, comparison) = watched.compared(&source, &out, true);
        drop(comparison);
        watched.queue.synchronize(id).expect("reviewed");
        let outcome = watched.ended(id);
        assert_eq!(outcome.end, End::Complete);
        rows(&outcome.listed)
    };
    let read = |name: &str| fs::read(out.join(name)).expect("a copy");
    let readme = scratch.write(r"source\sub\Readme.txt", b"second");
    fs::create_dir(&out).expect("a destination");
    assert_eq!(synchronized(), []);
    // It can be an earlier copy of a name that is left out.
    let extra = scratch.write(r"out\extra.txt", b"extra");

    // Windows lists each of these before the one that is there.
    let new = scratch.write(r"source\sub\README.txt", b"another text");
    let sub = scratch.write(r"source\SUB\Readme.txt", b"a third text");
    let top = scratch.write(r"source\top.txt", b"top");
    let other_top = scratch.write(r"source\TOP.txt", b"other top");
    let left_out = [
        failed(sub.parent().expect("its folder"), ERROR_ALREADY_EXISTS),
        failed(&new, ERROR_ALREADY_EXISTS),
        failed(&top, ERROR_ALREADY_EXISTS),
        (out.clone(), Reason::ExtrasKept),
    ];
    for _ in 0..2 {
        assert_eq!(synchronized(), left_out);
        let there = ["TOP.txt", "extra.txt", r"sub\Readme.txt"].map(PathBuf::from);
        assert_eq!(files_below(&out), there);
        assert_eq!(read(r"sub\Readme.txt"), b"second");
        assert_eq!(read("TOP.txt"), b"other top");
    }
    for path in [&readme, &new, &sub, &top, &other_top, &extra] {
        assert!(path.exists(), "{}", path.display());
    }
}

#[test]
fn synchronization_cancel_all_rejects_a_later_preview_commit() {
    let scratch = Scratch::new("sync-cancel-preview");
    fs::create_dir(scratch.path("source")).expect("source");
    let extra = scratch.write(r"destination\extra.txt", b"keep");
    let watched = Watched::new(&scratch.saved());
    let (id, comparison) =
        watched.compared(&scratch.path("source"), &scratch.path("destination"), true);
    drop(comparison);
    watched.queue.cancel_all();
    assert_eq!(watched.ended(id).end, End::Cancelled);
    assert!(watched.queue.synchronize(id).is_err());
    assert_eq!(
        fs::read(extra).expect("cancelled preview changes nothing"),
        b"keep"
    );
}

#[test]
fn synchronization_refuses_overlapping_roots_and_enters_no_link() {
    let scratch = Scratch::new("sync-boundary");
    scratch.write(r"source\a.txt", b"source");
    let destination = scratch.path("destination");
    let alias = scratch.path("alias");
    junction(&alias, &scratch.path("source"));
    let watched = Watched::new(&scratch.saved());
    let id = watched.queue.prepare(
        Request::Synchronize {
            source: scratch.path("source"),
            destination: alias,
            mirror: true,
        },
        SpeedSettings::automatic(),
    );
    assert_eq!(
        watched.ended(id).end,
        End::Refused(Refusal::SynchronizationRootsOverlap)
    );
    let outside = scratch.write(r"outside\file.txt", b"outside");
    fs::create_dir(&destination).expect("destination folder");
    let (link, extra) = (destination.join("link"), destination.join("extra"));
    junction(&scratch.path(r"source\link"), &scratch.path("outside"));
    junction(&extra, &scratch.path("outside"));
    let (id, comparison) = watched.compared(&scratch.path("source"), &destination, true);
    assert_eq!(comparison.with_action(SyncAction::Delete).len(), 1);
    drop(comparison);
    watched.queue.synchronize(id).expect("reviewed");
    let outcome = watched.ended(id);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let is_link = |path: &Path| {
        let attributes = path_attributes(&units(path)).expect("attributes");
        attributes.is_some_and(|attributes| attributes & 0x400 != 0)
    };
    assert!(is_link(&link), "copied as a link");
    assert!(!is_link(&extra), "the link itself is deleted");
    assert_eq!(fs::read(outside).expect("no link is entered"), b"outside");
}

/// A copy of a link is a link, and a link never goes where a folder stands, so
/// a synchronization that hands its roots to the copy as they are copies
/// nothing from a folder that the person linked.
#[test]
fn synchronization_enters_roots_that_are_links() {
    let scratch = Scratch::new("sync-links");
    scratch.write(r"real\a.txt", b"new");
    let copied = scratch.write(r"store\a.txt", b"old one");
    fs::create_dir(scratch.path("destination")).expect("destination folder");
    let source = scratch.path("linked");
    junction(&source, &scratch.path("real"));
    junction(&scratch.path(r"destination\linked"), &scratch.path("store"));
    let watched = Watched::new(&scratch.saved());
    let reserved = watched.queue.reserve_id();
    let id = reserved.id();
    watched.queue.synchronize_reserved(
        reserved,
        source,
        Destination::Folder(scratch.path("destination")),
        true,
        SpeedSettings::automatic(),
    );
    watched.wait(id, |state| matches!(state, State::Prepared(_)));
    watched.queue.submit(id).expect("prepared");
    let outcome = watched.ended(id);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    assert_eq!(fs::read(copied).expect("the copy"), b"new");
}

#[test]
fn synchronization_continue_compares_again_without_replaying_deletions() {
    let scratch = Scratch::new("sync-continue");
    fs::create_dir(scratch.path("source")).expect("source");
    scratch.write(r"destination\old.txt", b"old");
    let request = Request::Synchronize {
        source: scratch.path("source"),
        destination: scratch.path("destination"),
        mirror: true,
    };
    let saved =
        Saved::new(&request, system_time(), &SpeedSettings::automatic()).expect("intent saved");
    saved::write(
        &scratch.saved(),
        std::iter::once(&saved),
        std::iter::empty(),
        std::iter::empty(),
    )
    .expect("persist interrupted intent");
    let arrived = scratch.write(r"destination\arrived.txt", b"after interruption");
    let watched = Watched::new(&scratch.saved());
    let operation = watched
        .queue
        .operations()
        .into_iter()
        .next()
        .expect("interrupted intent");
    assert!(matches!(operation.state, State::Interrupted));
    watched
        .queue
        .resume(operation.id)
        .expect("explicit Continue");
    let state = watched.wait(operation.id, |state| {
        matches!(state, State::Compared(_) | State::Ended(_))
    });
    let State::Compared(comparison) = state else {
        panic!("Continue must compare: {state:?}");
    };
    let comparison = comparison
        .upgrade()
        .expect("the queue retains the fresh preview");
    assert_eq!(comparison.with_action(SyncAction::Delete).len(), 2);
    assert_eq!(
        fs::read(&arrived).expect("fresh preview has not committed"),
        b"after interruption"
    );
    drop(comparison);
    watched.queue.cancel(operation.id);
    assert_eq!(watched.ended(operation.id).end, End::Cancelled);
    assert!(arrived.exists());
}

/// Continues a Mirror of `source` into `destination` that the person had
/// started before a crash, until it shows its comparison.
fn continued_mirror(scratch: &Scratch) -> (Watched, OperationId) {
    let request = Request::Synchronize {
        source: scratch.path("source"),
        destination: scratch.path("destination"),
        mirror: true,
    };
    let saved = Saved::new(&request, system_time(), &SpeedSettings::automatic())
        .expect("saved")
        .committed();
    saved::write(
        &scratch.saved(),
        std::iter::once(&saved),
        std::iter::empty(),
        std::iter::empty(),
    )
    .expect("written");
    let watched = Watched::new(&scratch.saved());
    let interrupted = &watched.queue.operations()[0];
    assert!(!interrupted.asks);
    let id = interrupted.id;
    watched.queue.resume(id).expect("interrupted");
    let state = watched.wait(id, |state| {
        matches!(state, State::Compared(_) | State::Ended(_))
    });
    assert!(matches!(state, State::Compared(_)), "{state:?}");
    (watched, id)
}

/// After a crash, a Mirror that the person had started copies on without a
/// question, and asks before it deletes, because the folder can hold other
/// entries by now.
#[test]
fn a_started_mirror_copies_on_after_a_crash_and_asks_before_it_deletes() {
    let scratch = Scratch::new("mirror-continue");
    scratch.write(r"source\new.txt", b"new");
    let extra = scratch.write(r"destination\extra.txt", b"extra");
    let (watched, id) = continued_mirror(&scratch);
    let copied = scratch.path(r"destination\new.txt");
    assert_eq!(fs::read(copied).expect("copied"), b"new");
    assert!(extra.exists());

    watched.queue.synchronize(id).expect("compared");
    assert!(watched.ended(id).succeeded);
    assert!(!extra.exists());
}

/// The person who cancels at that comparison must still learn which files the
/// copy before it could not read.
#[test]
fn a_cancel_at_the_comparison_lists_what_the_copy_could_not_read() {
    let scratch = Scratch::new("mirror-cancel");
    let held = scratch.write(r"source\held.txt", b"held");
    scratch.write(r"destination\extra.txt", b"extra");
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .expect("hold the source");
    let (watched, id) = continued_mirror(&scratch);
    watched.queue.cancel(id);
    let outcome = watched.ended(id);
    assert_eq!(outcome.end, End::Cancelled);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&held, ERROR_SHARING_VIOLATION)]
    );
    drop(holder);
}

fn with_policy(mut request: Request, chosen: Option<Policy>) -> Request {
    if let Some(chosen) = chosen {
        match &mut request {
            Request::Copy { policy, .. } | Request::Move { policy, .. } => *policy = chosen,
            Request::Delete { .. }
            | Request::NewFolder { .. }
            | Request::Synchronize { .. }
            | Request::Rename { .. } => {}
        }
    }
    request
}

fn run(request: Request) -> Outcome {
    let scratch = Scratch::new("queue");
    Watched::new(&scratch.saved()).run(request, None)
}

fn delete(sources: &[PathBuf]) -> Outcome {
    run(Request::Delete {
        sources: sources.to_vec(),
    })
}

/// The listed entries without their sizes and places, for the tests that are
/// about what is listed and why.
fn rows(listed: &[Listed]) -> Vec<(PathBuf, Reason)> {
    (listed.iter())
        .map(|entry| (entry.path.clone(), entry.reason))
        .collect()
}

fn failed(path: &Path, error: u32) -> (PathBuf, Reason) {
    (path.to_path_buf(), Reason::Failed(error))
}

fn skipped(path: &Path) -> (PathBuf, Reason) {
    (path.to_path_buf(), Reason::Skipped(Skipped::Exists))
}

/// Copies `sources` into `destination` with the walk itself, so a test
/// chooses the method, a move across volumes and Continue on one volume.
fn copy_directly(
    sources: &[PathBuf],
    destination: &Path,
    plan: CopyPlan,
    rule: Rule,
    moving: bool,
) -> Vec<Listed> {
    let fixture = Fixture::default();
    let copying = Copying {
        moving,
        ..fixture.copying(plan, rule)
    };
    copy_with(sources, destination, &copying).listed
}

/// Owns what a [`Copying`] borrows, so that a test can set and read it.
#[derive(Default)]
struct Fixture {
    cancel: Arc<AtomicBool>,
    closing: AtomicBool,
    pause: Pause,
    reach: Reach,
    progress: Progress,
    io: IoThreads,
    kept: Kept,
    drives: Drives,
}

impl Fixture {
    /// A copy, and not a move, within the temporary folder, which has room for
    /// it. A test replaces the fields that it needs otherwise.
    fn copying(&self, plan: CopyPlan, rule: Rule) -> Copying<'_> {
        Copying {
            plan,
            rule,
            moving: false,
            target: NTFS,
            cancel: &self.cancel,
            closing: &self.closing,
            pause: &self.pause,
            reach: &self.reach,
            progress: &self.progress,
            io: &self.io,
            index: &NoIndex,
            kept: &self.kept,
            drives: &self.drives,
            roomy: true,
            synchronizing: None,
            local: LOCAL,
        }
    }
}

/// The destination volume of these tests, the system's temporary folder,
/// as prepare reads it.
const NTFS: TargetVolume = TargetVolume {
    sparse_copy: false,
    sparse_files: true,
    fat: false,
    max_file: None,
    links: true,
    encrypts: true,
    streams: true,
    clone_cluster: None,
    hour_apart: false,
};

/// Both ends are in the temporary folder.
const LOCAL: Local = Local {
    source: true,
    destination: true,
};

fn copy_with(sources: &[PathBuf], destination: &Path, copying: &Copying<'_>) -> Copied {
    copy_listed(sources, destination, copying, true)
}

/// [`copy_directly`] with a first run's `rule`, as if the destination held
/// nothing when it was listed, so each file there took its name after the
/// listing.
fn copy_unlisted(
    sources: &[PathBuf],
    destination: &Path,
    plan: CopyPlan,
    rule: Rule,
) -> Vec<Listed> {
    let fixture = Fixture::default();
    copy_listed(sources, destination, &fixture.copying(plan, rule), false).listed
}

/// `listed`: the destination's names as it holds them now; otherwise none.
fn copy_listed(
    sources: &[PathBuf],
    destination: &Path,
    copying: &Copying<'_>,
    listed: bool,
) -> Copied {
    let cancel = AtomicBool::new(false);
    let (received, destination) =
        receive(sources, Some(destination), &cancel, None).expect("received");
    let destination = destination.expect("a destination");
    let mut page = vec![0u64; LISTING_WORDS];
    let names = if listed {
        destination
            .names(&mut page, || false)
            .expect("the destination's names")
    } else {
        Names::default()
    };
    let target = Arc::new(Target::new(destination.verbatim, names, false));
    let below = Arc::new(Below {
        folder: Arc::clone(target.folder()),
        names: Vec::new(),
    });
    let sources = (received.entries.into_iter())
        .map(|selected| Source {
            name: selected.identity.name().to_vec(),
            selected,
            below: Arc::clone(&below),
            own_folder: false,
            shared: false,
            before: None,
        })
        .collect();
    copy(sources, target, copying)
}

/// Files of one transfer can go to several folders below the destination.
/// Each must arrive in its own, and a junction in the place of one must not
/// lead a file out of the destination.
#[test]
fn a_file_goes_into_its_folder_below_the_destination_and_through_no_link() {
    let scratch = Scratch::new("below");
    let paths = [
        scratch.write(r"src\a.txt", b"first"),
        scratch.write(r"src\b.txt", b"second"),
        scratch.write(r"src\c.txt", b"third"),
    ];
    let out = scratch.path("out");
    fs::create_dir_all(out.join("Music")).expect("a folder that stands");
    fs::create_dir_all(scratch.path("outside")).expect("the junction's target");
    junction(&out.join("link"), &scratch.path("outside"));
    let fixture = Fixture::default();
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::OneDisk,
    );
    let copying = fixture.copying(plan, first_run(Some(Policy::Replace)));
    let (received, destination) =
        receive(&paths, Some(&out), copying.cancel, None).expect("received");
    let destination = destination.expect("a destination");
    let names = (destination.names(&mut vec![0u64; LISTING_WORDS], || false))
        .expect("the destination's names");
    let target = Arc::new(Target::new(destination.verbatim, names, false));
    let folders: [&[&str]; 3] = [&["Music", "new"], &["music", "NEW"], &["link"]];
    let sources = (received.entries.into_iter().zip(folders))
        .map(|(selected, folder)| Source {
            name: selected.identity.name().to_vec(),
            selected,
            below: Arc::new(Below {
                folder: out.join(folder.join(r"\")).into(),
                names: (folder.iter())
                    .map(|name| name.encode_utf16().collect())
                    .collect(),
            }),
            own_folder: false,
            shared: false,
            before: None,
        })
        .collect();

    let copied = copy(sources, target, &copying);

    let read = |path: &str| fs::read(out.join(path)).expect("it arrived");
    assert_eq!(read(r"Music\new\a.txt"), b"first");
    assert_eq!(read(r"Music\new\b.txt"), b"second");
    assert_eq!(
        rows(&copied.listed),
        [failed(&paths[2], ERROR_ALREADY_EXISTS)]
    );
    assert!(files_below(&scratch.path("outside")).is_empty());
}

fn first_run(choice: Option<Policy>) -> Rule {
    Rule {
        choice,
        run: Run::First { started: None },
    }
}

/// A link in a deleted tree is deleted itself; its target, outside the
/// selection, stays.
#[test]
fn delete_never_enters_a_link() {
    let scratch = Scratch::new("links");
    let outside = scratch.file(r"outside\keep.txt");
    let tree = scratch.path("tree");
    scratch.file(r"tree\a.txt");
    junction(&tree.join("junction"), &scratch.path("outside"));
    let symlink = std::os::windows::fs::symlink_file(&outside, tree.join("link.txt")).is_ok();
    if !symlink {
        eprintln!("skipped the file symbolic link: this account cannot create one");
    }

    let outcome = delete(std::slice::from_ref(&tree));
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(outcome.listed, []);
    assert!(!tree.exists());
    assert_eq!(
        fs::read(&outside).expect("the link's target stays"),
        b"gozler"
    );
}

/// A selected junction is taken for what it is, not for its target.
#[test]
fn a_selected_junction_is_deleted_not_entered() {
    let scratch = Scratch::new("junction");
    let kept = scratch.file(r"target\keep.txt");
    let link = scratch.path("link");
    junction(&link, &scratch.path("target"));

    let outcome = delete(std::slice::from_ref(&link));
    assert_eq!((outcome.end, outcome.items), (End::Complete, 1));
    assert!(fs::symlink_metadata(&link).is_err(), "the junction is gone");
    assert!(kept.exists());
}

/// The whole tree goes, whatever its shape, and no folder is tried before
/// its files are gone.
#[test]
fn delete_removes_a_whole_tree() {
    let scratch = Scratch::new("tree");
    let tree = scratch.path("tree");
    make_read_only(&scratch.file(r"tree\read-only.txt"));
    // Eight different names: one name repeated would look like a folder
    // copied into itself, which gozlerd's copy warning reports.
    let deep: PathBuf = (0..8)
        .map(|n| format!("a-folder-name-of-forty-characters-long-{n}"))
        .collect();
    let long = scratch.file(Path::new("tree").join(deep).join("file.txt"));
    assert!(long.as_os_str().len() > 260);
    fs::create_dir_all(tree.join(r"empty\empty\empty")).expect("empty folders");
    // One file more than a work item holds, so two workers delete in one
    // folder.
    let many = FILES_PER_ITEM + 1;
    for i in 0..many {
        scratch.file(format!(r"tree\many\{i}.txt"));
    }
    fs::create_dir(tree.join(r"many\empty")).expect("an empty subfolder");

    let outcome = delete(std::slice::from_ref(&tree));
    assert_eq!(outcome.listed, []);
    assert_eq!(outcome.end, End::Complete);
    assert!(!tree.exists());
    // The files, the 8 long folders, `empty` three times, `many` and its
    // subfolder, and the tree.
    assert_eq!(outcome.items, 2 + many as u64 + 8 + 3 + 2 + 1);
}

/// A delete starts at once and never waits for gozlerd's total (D5): it
/// deletes the whole tree while gozlerd has not answered.
#[test]
fn a_delete_does_not_wait_for_its_total() {
    let scratch = Scratch::new("held");
    let tree = scratch.path("tree");
    scratch.file(r"tree\folder\file.txt");
    let (release, held) = mpsc::channel();
    let watched = Watched::with_index(&scratch.saved(), Box::new(Held(Mutex::new(held))));

    let outcome = watched.run(
        Request::Delete {
            sources: vec![tree.clone()],
        },
        None,
    );
    assert_eq!(outcome.listed, []);
    assert_eq!(outcome.end, End::Complete);
    assert!(!tree.exists());
    drop(release);
}

/// A copy starts although gozlerd does not answer, as when it reads a large
/// index: the person never waits for a count (D5).
#[test]
fn a_copy_does_not_wait_for_its_total() {
    let scratch = Scratch::new("copy-held");
    scratch.file(r"tree\folder\file.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("destination");
    let (release, held) = mpsc::channel();
    let watched = Watched::with_index(&scratch.saved(), Box::new(Held(Mutex::new(held))));

    let sources = vec![scratch.path("tree")];
    let outcome = watched.run(copy_to(&out, Policy::default(), sources), None);
    assert_eq!(outcome.listed, []);
    assert!(out.join(r"tree\folder\file.txt").exists());
    drop(release);
}

/// A delete waits for no disk, and without its disk it would have no drive
/// card.
#[test]
fn a_delete_names_the_disk_that_it_works_on() {
    let scratch = Scratch::new("delete-disk");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Delete {
        sources: vec![scratch.file("gone.txt")],
    });
    let devices = (watched.queue.operation(id).expect("prepared")).devices;
    assert!(!devices.is_empty());
    assert!(
        devices
            .iter()
            .all(|device| device.access == crate::Access::None)
    );
}

/// An ended delete still takes its source from a list that keeps it, and
/// from no other list, until the window releases it.
#[test]
fn an_ended_delete_is_taken_only_where_kept() {
    let scratch = Scratch::new("taken");
    let file = scratch.file("gone.txt");
    let watched = Watched::new(&scratch.saved());

    let (id, _) = watched.prepared(Request::Delete {
        sources: vec![file.clone()],
    });
    watched.queue.submit(id).expect("prepared");
    watched.ended(id);
    let row = units(&file);
    let taken = watched.taken_when(|taken| !taken.contains(&row, |_| false));
    assert!(taken.contains(&row, |kept| kept == id));
    watched.queue.release(id);
    watched.taken_when(Taken::is_empty);
}

/// The files that an ended operation lists are the only record of what was
/// not copied, so they survive a restart, and a file that the person cleared
/// does not come back. Nothing is left of an operation that lists nothing.
#[test]
fn an_ended_operation_keeps_what_it_lists_until_it_is_cleared() {
    let scratch = Scratch::new("ended");
    let copy = |sources| Request::Copy {
        policy: Policy::default(),
        sources,
        destination: Destination::Folder(scratch.path("out")),
        left_out: Vec::new(),
    };
    let lists_nothing = copy(vec![scratch.file("a.txt")]);
    let failing = copy(vec![scratch.path("gone.txt"), scratch.path("lost.txt")]);
    let loaded = |watched: &Watched| -> Vec<(Request, Vec<Listed>)> {
        (watched.queue.operations().iter())
            .map(|operation| {
                assert!(operation.restored);
                let State::Ended(outcome) = &operation.state else {
                    panic!("not ended: {:?}", operation.state)
                };
                ((*operation.request).clone(), outcome.listed.clone())
            })
            .collect()
    };

    let watched = Watched::new(&scratch.saved());
    watched.run(lists_nothing, None);
    let listed = watched.run(failing.clone(), None).listed;
    assert_eq!(listed.len(), 2, "{listed:?}");
    drop(watched);

    let watched = Watched::new(&scratch.saved());
    assert_eq!(loaded(&watched), [(failing.clone(), listed.clone())]);
    let id = watched.queue.operations()[0].id;
    let cleared = HashSet::from([listed[0].clone()]);
    watched.queue.clear(id, &cleared);
    drop(watched);

    let watched = Watched::new(&scratch.saved());
    assert_eq!(loaded(&watched), [(failing, listed[1..].to_vec())]);
    let id = watched.queue.operations()[0].id;
    watched.queue.remove(id);
    drop(watched);
    assert_eq!(loaded(&Watched::new(&scratch.saved())), []);
    assert_eq!(reports(&scratch), Vec::<PathBuf>::new());
}

/// A row of a list: the entry at `path`, which was to go into the folder
/// `to`.
fn row(path: &Path, reason: Reason, to: &Path) -> Listed {
    Listed {
        path: path.to_path_buf(),
        reason,
        size: None,
        to: Some(Place {
            folder: to.into(),
            name: None,
            before: Before::default(),
        }),
        stayed: None,
    }
}

/// The row of a delete that could not delete the entry at `path`.
fn stayed(path: &Path) -> Listed {
    let entry = open_entry(&verbatim(&units(path)), Access::Inspect, Reparse::Open);
    let stayed = Stayed::of(&entry.expect("the entry that stays"), None);
    assert!(stayed.is_some(), "the temporary folder has file IDs");
    Listed {
        stayed,
        ..Listed::new(path.into(), Reason::Failed(ERROR_SHARING_VIOLATION))
    }
}

/// `request`, ended, as the saved file and its report keep it.
fn ended_with(request: &Request, listed: Vec<Listed>) -> saved::Ended {
    let shortfalls = Shortfalls::default();
    saved::Ended {
        report: saved::report_name(OperationId::for_tests(1), 1),
        request: Arc::new(request.clone()),
        settings: SpeedSettings::automatic(),
        outcome: Arc::new(Outcome::new(End::Complete, 0, 0, listed, shortfalls)),
    }
}

/// A queue that loaded `request`, ended with `listed`, and its id. A retry
/// `cut` was running on it since that time when a crash came.
fn loaded(
    scratch: &Scratch,
    (request, listed): (&Request, Vec<Listed>),
    index: Box<dyn Index>,
    cut: Option<i64>,
) -> (Watched, OperationId) {
    let ended = ended_with(request, listed.clone());
    let retry = cut.and_then(|started| {
        let files = (listed.clone(), Retry::Again);
        let retry = Rerun::new(OperationId::for_tests(1), files, request, &listed);
        let asked = again::request(request, &listed, Retry::Again).expect("it runs again");
        saved::SavedRetry::new(&ended.report, &retry, &asked, (started, &ended.settings))
    });
    let path = scratch.saved();
    saved::write_report(&path, &ended).expect("write the report");
    saved::write(
        &path,
        std::iter::empty(),
        std::iter::once(&ended),
        retry.iter(),
    )
    .expect("write the saved file");
    let watched = Watched::with_index(&path, index);
    let id = watched.queue.operations()[0].id;
    (watched, id)
}

/// What `id` lists once none of its retries is at work.
fn settled(watched: &Watched, id: OperationId) -> Vec<Listed> {
    loop {
        let operation = watched.queue.operation(id).expect("it keeps its retries");
        let ended = |retry: &Retrying| matches!(retry.state, State::Ended(_));
        if operation.retries.iter().all(ended) {
            let State::Ended(outcome) = operation.state else {
                panic!("not ended: {:?}", operation.state)
            };
            return outcome.listed.clone();
        }
        (watched.wakes.recv_timeout(Duration::from_secs(30))).expect("the retry moves on");
    }
}

/// Runs everything that `id` lists again, and returns what it lists then.
fn retried(watched: &Watched, id: OperationId, how: Retry) -> Vec<Listed> {
    let all = settled(watched, id).into_iter().collect();
    watched.queue.retry(id, &all, how).expect("a retry");
    settled(watched, id)
}

/// The files that Windows denied wait for the person's answer. The others need
/// no answer, so a person who is away must find them copied.
#[test]
fn a_retry_does_not_wait_for_the_question_of_another() {
    let scratch = Scratch::new("retry-asks");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("destination");
    let denied = scratch.write(r"src\denied.txt", b"denied");
    let busy = scratch.write(r"src\busy.txt", b"busy");
    let request = copy_to(&out, Policy::default(), vec![denied.clone(), busy.clone()]);
    let refused = row(&denied, Reason::Failed(ERROR_ACCESS_DENIED), &out);
    let held = row(&busy, Reason::Failed(ERROR_SHARING_VIOLATION), &out);
    let listed = vec![refused.clone(), held.clone()];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);
    let (answer, answered) = mpsc::channel::<()>();
    let answered = Mutex::new(answered);
    watched.queue.elevate_with(Box::new(move |_| {
        let answered = answered.lock().expect("no test thread panics");
        let _ = answered.recv_timeout(Duration::from_secs(60));
        Err(ERROR_CANCELLED)
    }));

    let all = HashSet::from([refused.clone(), held]);
    (watched.queue.retry_as_administrator(id, &all)).expect("one is denied");
    let other = watched
        .queue
        .retry(id, &all, Retry::Again)
        .expect("one is not");
    loop {
        let retries = watched.queue.operation(id).expect("it lists files").retries;
        let state = |retry| {
            retries
                .iter()
                .find(|other| other.id == retry)
                .map(|one| &one.state)
        };
        if matches!(state(other), Some(State::Ended(_))) {
            break;
        }
        (watched.wakes.recv_timeout(Duration::from_secs(30))).expect("the retry moves on");
    }
    assert_eq!(fs::read(out.join("busy.txt")).expect("copied"), b"busy");
    drop(answer);
    assert_eq!(settled(&watched, id), [refused]);
}

fn copy_to(out: &Path, policy: Policy, sources: Vec<PathBuf>) -> Request {
    Request::Copy {
        sources,
        destination: Destination::Folder(out.to_path_buf()),
        policy,
        left_out: Vec::new(),
    }
}

/// A retry that wrote a file into the destination itself, or under its old
/// name, would leave it where nobody looks for it, and take it off the list.
#[test]
fn a_retried_file_goes_into_its_folder_and_under_its_name() {
    let scratch = Scratch::new("retry-place");
    let out = scratch.path("out");
    let nested = scratch.write(r"src\Music\2026\a.txt", b"nested");
    let renamed = scratch.write(r"src\b.txt", b"renamed");
    let request = copy_to(
        &out,
        Policy::default(),
        vec![scratch.path(r"src\Music"), renamed.clone()],
    );
    let failed = Reason::Failed(ERROR_SHARING_VIOLATION);
    let mut new_name = row(&renamed, failed, &out);
    new_name.to.as_mut().expect("a place").name = Some("c.txt".into());
    let listed = vec![row(&nested, failed, &out.join(r"Music\2026")), new_name];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);

    let arrived = [r"Music\2026\a.txt", "c.txt"].map(PathBuf::from);
    assert_eq!(files_below(&out), arrived);
    let operation = watched.queue.operation(id).expect("not released");
    let both = Retried {
        done: 2,
        failed: 0,
        untried: 0,
    };
    assert_eq!(operation.retries[0].retried, Some(both));
}

/// A typed destination that was refused before it was decided must be
/// decided at the retry, or the entry could never be copied.
#[test]
fn a_retry_decides_a_typed_destination() {
    let scratch = Scratch::new("retry-typed");
    let source = scratch.write(r"src\a.txt", b"typed");
    let to = scratch.path("new.txt");
    let request = Request::Copy {
        sources: vec![source.clone()],
        destination: Destination::Typed(to.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    let refused = Reason::Refused(Refusal::DestinationMissing);
    let listed = vec![Listed::new(source, refused)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert_eq!(fs::read(&to).expect("the copy"), b"typed");
}

/// Retry follows the operation's rule, so it never writes over a file that
/// the person edited at the destination unless that rule or the button says
/// so. What the rule keeps stays on the list.
#[test]
fn only_replace_or_the_rule_writes_over_an_edited_file() {
    let failed = Reason::Failed(ERROR_SHARING_VIOLATION);
    let newer = Reason::Skipped(Skipped::Newer);
    let exists = Reason::Skipped(Skipped::Exists);
    for (policy, reason, how, replaced, numbered, left) in [
        (
            Policy::UpdateNewer,
            failed,
            Retry::Again,
            false,
            false,
            Some(newer),
        ),
        (
            Policy::Skip,
            failed,
            Retry::Again,
            false,
            false,
            Some(exists),
        ),
        (Policy::KeepBoth, failed, Retry::Again, false, true, None),
        (
            Policy::UpdateChanged,
            failed,
            Retry::Again,
            true,
            false,
            None,
        ),
        (
            Policy::UpdateNewer,
            newer,
            Retry::Replace,
            true,
            false,
            None,
        ),
        (
            Policy::UpdateNewer,
            newer,
            Retry::KeepBoth,
            false,
            true,
            None,
        ),
    ] {
        let scratch = Scratch::new("retry-edited");
        let source = scratch.write(r"src\a.txt", b"source");
        set_modified(&source, SystemTime::now() - Duration::from_secs(3600));
        let edited = scratch.write(r"out\a.txt", b"edited by the person");
        let out = scratch.path("out");
        let request = copy_to(&out, policy, vec![source.clone()]);
        let listed = vec![row(&source, reason, &out)];
        let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

        let listed = retried(&watched, id, how);

        let case = format!("{policy:?} {how:?}");
        let reasons: Vec<_> = listed.iter().map(|entry| entry.reason).collect();
        assert_eq!(reasons, Vec::from_iter(left), "{case}");
        let is_replaced = fs::read(&edited).expect("the file there") == b"source";
        assert_eq!(is_replaced, replaced, "{case}");
        assert_eq!(out.join("a (2).txt").exists(), numbered, "{case}");
    }
}

/// After a full disk Keep both must not copy what had arrived a second time
/// under a number.
#[test]
fn a_retry_after_a_full_disk_copies_only_the_rest() {
    let scratch = Scratch::new("retry-full");
    let out = scratch.path("out");
    let arrived = scratch.write(r"src\tree\a.txt", b"arrived");
    scratch.write(r"src\tree\b.txt", b"rest");
    fs::create_dir_all(out.join("tree")).expect("the folder that was made");
    fs::copy(&arrived, out.join(r"tree\a.txt")).expect("what had arrived");
    let tree = scratch.path(r"src\tree");
    let request = copy_to(&out, Policy::KeepBoth, vec![tree.clone()]);
    let listed = vec![row(&tree, Reason::NoSpace, &out)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);

    let whole = [r"tree\a.txt", r"tree\b.txt"].map(PathBuf::from);
    assert_eq!(files_below(&out), whole);
}

/// Of two selected files with one name the first arrived. A retry of the
/// second, which knows only its own file, must not replace it.
#[test]
fn a_retry_never_replaces_the_copy_of_another_selected_file() {
    let scratch = Scratch::new("retry-shared");
    let out = scratch.path("out");
    let first = scratch.path(r"src\one\r.txt");
    let second = scratch.write(r"src\two\r.txt", b"second");
    scratch.write(r"out\r.txt", b"the first");
    let request = copy_to(&out, Policy::UpdateChanged, vec![first, second.clone()]);
    let listed = vec![row(&second, Reason::Failed(ERROR_SHARING_VIOLATION), &out)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert_eq!(fs::read(out.join("r.txt")).expect("r.txt"), b"the first");
    assert_eq!(fs::read(out.join("r (2).txt")).expect("r (2)"), b"second");
}

/// A retried move takes its source along. A source that somebody deleted
/// since stays listed, also when a file of its name is at the destination:
/// "moved" would be a lie about a file that is lost.
#[test]
fn a_retried_move_does_not_take_a_missing_source_for_moved() {
    let scratch = Scratch::new("retry-move");
    let out = scratch.path("out");
    let source = scratch.write(r"src\a.txt", b"moved");
    let gone = scratch.path(r"src\gone.txt");
    scratch.write(r"out\gone.txt", b"another file");
    let request = Request::Move {
        sources: vec![source.clone(), gone.clone()],
        destination: Destination::Folder(out.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    let held = Reason::Failed(ERROR_SHARING_VIOLATION);
    let listed = vec![row(&source, held, &out), row(&gone, held, &out)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    let listed = retried(&watched, id, Retry::Again);

    assert_eq!(rows(&listed), [failed(&gone, ERROR_FILE_NOT_FOUND)]);
    assert!(!source.exists());
    assert_eq!(fs::read(out.join("a.txt")).expect("the file"), b"moved");
}

/// Windows denies the rename of a folder while a file in it is open. A
/// scanner holds one for a moment, and so does a NAS after a copy into the
/// folder, where 2 of 100 renames were refused and went at the second try.
/// The move listed such a folder as failed.
#[test]
fn a_move_renames_a_folder_in_which_a_file_is_open_for_a_moment() {
    let scratch = Scratch::new("move-held-folder");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("the destination");
    let file = scratch.write(r"src\folder\a.txt", b"moved");
    let open = fs::File::open(&file).expect("the file");
    let closes = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        drop(open);
    });

    let outcome = run(Request::Move {
        sources: vec![scratch.path(r"src\folder")],
        destination: Destination::Folder(out.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    });
    closes.join().expect("the thread does not panic");

    assert!(outcome.listed.is_empty(), "{:?}", outcome.listed);
    assert_eq!(
        fs::read(out.join(r"folder\a.txt")).expect("the file"),
        b"moved"
    );
}

/// A retry of a move that Gozler's end cut, and that the person dismissed,
/// can have moved its file already. The next retry then finds no source, and
/// its row would say "not found" for ever for a file that is at the
/// destination. A file that stood there before the cut retry is another one.
#[test]
fn a_retried_move_finds_what_a_cut_retry_moved() {
    let hour = 36_000_000_000;
    let now = system_time();
    let left = |name: &str, cut: (i64, i64)| {
        let scratch = Scratch::new(name);
        let out = scratch.path("out");
        scratch.write(r"src\other.txt", b"keeps the folder");
        let gone = scratch.path(r"src\gone.txt");
        scratch.write(r"out\gone.txt", b"moved");
        let request = Request::Move {
            sources: vec![gone.clone()],
            destination: Destination::Folder(out.clone()),
            policy: Policy::default(),
            left_out: Vec::new(),
        };
        let mut listed = row(&gone, Reason::Failed(ERROR_SHARING_VIOLATION), &out);
        listed.to.as_mut().expect("a place").before.unfinished = Some(cut);
        let (watched, id) = loaded(&scratch, (&request, vec![listed]), Box::new(NoIndex), None);
        let rows = rows(&retried(&watched, id, Retry::Again));
        (rows, gone)
    };
    let (rows, _) = left("retry-moved", (now - hour / 60, now + hour / 60));
    assert_eq!(rows, []);
    let (rows, gone) = left("retry-other", (now - 4 * hour, now - 3 * hour));
    assert_eq!(rows, [failed(&gone, ERROR_FILE_NOT_FOUND)]);
}

/// A retried delete deletes the file that failed and the folders that it
/// empties. A file that a program put into one of them since the delete is
/// nothing that the person chose, and must stay.
#[test]
fn a_retried_delete_leaves_what_came_later() {
    let scratch = Scratch::new("retry-delete");
    let watched = Watched::new(&scratch.saved());
    for later in [false, true] {
        let tree = scratch.path(format!("tree-{later}"));
        let file = scratch.file(tree.join(r"sub\held.txt"));
        scratch.file(tree.join("beside.txt"));
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ only
            .open(&file)
            .expect("hold the file");
        let sources = vec![tree.clone()];
        let (id, _) = watched.prepared(Request::Delete { sources });
        watched.queue.submit(id).expect("prepared");
        let listed = watched.ended(id).listed;
        assert_eq!(rows(&listed), [failed(&file, ERROR_SHARING_VIOLATION)]);
        drop(handle);
        let added = tree.join(r"sub\later.txt");
        if later {
            scratch.file(&added);
        }

        assert_eq!(retried(&watched, id, Retry::Again), []);

        assert!(!file.exists());
        assert_eq!((added.exists(), tree.exists()), (later, later));
    }
}

/// Nobody has seen what a folder holds that the delete could not read, so its
/// retry deletes what was there then and leaves what was created since. Of a
/// folder that the delete had emptied it deletes nothing but the folder. Both
/// stay on the list with what they hold.
#[test]
fn a_retried_folder_keeps_what_was_created_since() {
    let scratch = Scratch::new("retry-delete-folder");
    let [unread, emptied] = [r"tree\unread", r"tree\emptied"].map(|path| scratch.path(path));
    let old = scratch.file(r"tree\unread\deep\old.txt");
    let later = scratch.file(r"tree\unread\deep\later.txt");
    let created = SystemTime::now() + Duration::from_secs(3600);
    (fs::OpenOptions::new().write(true).open(&later))
        .and_then(|file| file.set_times(FileTimes::new().set_created(created)))
        .expect("set the creation time");
    let added = scratch.file(r"tree\emptied\added.txt");
    let mut listed = vec![stayed(&unread), stayed(&emptied)];
    listed[1].stayed.as_mut().expect("known").emptied = true;
    let request = Request::Delete {
        sources: vec![scratch.path("tree")],
    };
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    let mut left = rows(&retried(&watched, id, Retry::Again));
    left.sort_by(|(one, _), (other, _)| one.cmp(other));

    let not_empty = 145;
    let deep = unread.join("deep");
    let expected = [failed(&emptied, not_empty), failed(&deep, not_empty)];
    assert_eq!(left, expected);
    assert!(!old.exists());
    assert!(later.exists() && added.exists());
}

/// Since the delete a folder can have become a link to files that the person
/// did not choose, and another file can have the name of the one that failed.
/// A retry that went by the path would delete those.
#[test]
fn a_retried_delete_touches_neither_a_link_nor_another_file() {
    let scratch = Scratch::new("retry-delete-other");
    let linked = scratch.file(r"tree\sub\linked.txt");
    let reused = scratch.file(r"tree\reused.txt");
    let listed = vec![stayed(&linked), stayed(&reused)];
    fs::rename(scratch.path(r"tree\sub"), scratch.path("outside")).expect("move the folder");
    junction(&scratch.path(r"tree\sub"), &scratch.path("outside"));
    let another = scratch.write("another.txt", b"another");
    fs::rename(&another, &reused).expect("replace the file");
    let request = Request::Delete {
        sources: vec![scratch.path("tree")],
    };
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    let left = retried(&watched, id, Retry::Again);

    assert_eq!(rows(&left), [(reused.clone(), Reason::SourceChanged)]);
    assert_eq!(fs::read(&reused).expect("the other file"), b"another");
    assert!(scratch.path(r"outside\linked.txt").exists());
}

/// A drive that is away does not make its files deleted. They stay listed,
/// and the retry works once the drive is back.
#[test]
fn a_retried_delete_does_not_take_a_missing_drive_for_deleted() {
    let scratch = Scratch::new("retry-delete-away");
    let file = scratch.file(r"tree\a.txt");
    let mut away = stayed(&file);
    let known = away.stayed.as_mut().expect("known");
    known.volume ^= 1;
    fs::remove_file(&file).expect("another drive has no such file");
    let request = Request::Delete {
        sources: vec![scratch.path("tree")],
    };
    let (watched, id) = loaded(&scratch, (&request, vec![away]), Box::new(NoIndex), None);

    let left = retried(&watched, id, Retry::Again);

    assert_eq!(rows(&left), [failed(&file, ERROR_FILE_NOT_FOUND)]);
    assert!(request.can_retry(&left[0], Retry::Again));
    assert!(scratch.path("tree").exists());
}

/// A first run deletes the source folders that it empties. After a retry of
/// the last file they would stay behind empty, but one that holds another
/// file, and one that the person did not select, must stay.
#[test]
fn a_retried_move_deletes_only_the_folders_that_it_emptied() {
    let scratch = Scratch::new("retry-move-folders");
    let out = scratch.path("out");
    let moved = scratch.file(r"src\all\deep\a.txt");
    let beside = scratch.file(r"src\part\deep\b.txt");
    let kept = scratch.file(r"src\part\kept.txt");
    let request = Request::Move {
        sources: vec![scratch.path(r"src\all"), scratch.path(r"src\part")],
        destination: Destination::Folder(out.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    let held = Reason::Failed(ERROR_SHARING_VIOLATION);
    let listed = vec![
        row(&moved, held, &out.join(r"all\deep")),
        row(&beside, held, &out.join(r"part\deep")),
    ];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);

    let arrived = [r"all\deep\a.txt", r"part\deep\b.txt"].map(PathBuf::from);
    assert_eq!(files_below(&out), arrived);
    assert!(!scratch.path(r"src\all").exists());
    assert!(!scratch.path(r"src\part\deep").exists());
    assert!(kept.exists());

    // Not selected, so it stays although it is empty.
    let scratch = Scratch::new("retry-move-file");
    let source = scratch.file(r"src\a.txt");
    let out = scratch.path("out");
    let request = Request::Move {
        sources: vec![source.clone()],
        destination: Destination::Folder(out.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    let listed = vec![row(&source, held, &out)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);
    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert!(scratch.path("src").exists());
}

/// The retry of a file of a Mirror copies that file. It must not delete the
/// extras, which the person approved for the folders as they were.
#[test]
fn a_retried_mirror_copies_and_deletes_nothing() {
    let scratch = Scratch::new("retry-mirror");
    let (source, out) = (scratch.path("src"), scratch.path("out"));
    let file = scratch.write(r"src\sub\a.txt", b"new");
    let extra = scratch.file(r"out\sub\extra.txt");
    let request = Request::Synchronize {
        source,
        destination: out.clone(),
        mirror: true,
    };
    let held = Reason::Failed(ERROR_SHARING_VIOLATION);
    let listed = vec![row(&file, held, &out.join("sub"))];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);

    assert_eq!(retried(&watched, id, Retry::Again), []);

    assert_eq!(fs::read(out.join(r"sub\a.txt")).expect("the copy"), b"new");
    assert!(extra.exists());
}

/// The list is the only record of what was not copied. Clear and Cancel
/// while a retry prepares, and while a second one waits behind it, must
/// leave every file of them listed.
#[test]
fn clear_and_cancel_keep_the_files_that_a_retry_has() {
    let scratch = Scratch::new("retry-cancel");
    let out = scratch.path("out");
    scratch.file(r"src\tree\a.txt");
    let (tree, file) = (scratch.path(r"src\tree"), scratch.file(r"src\b.txt"));
    let request = copy_to(&out, Policy::default(), vec![tree.clone(), file.clone()]);
    let held = Reason::Failed(ERROR_SHARING_VIOLATION);
    let listed = vec![row(&tree, held, &out), row(&file, held, &out)];
    // The totals of the folder hold the first retry in its prepare.
    let (release, answer) = mpsc::channel();
    let index = Box::new(Held(Mutex::new(answer)));
    let (watched, id) = loaded(&scratch, (&request, listed.clone()), index, None);
    let press = |entry: &Listed| {
        let chosen = HashSet::from([entry.clone()]);
        watched.queue.retry(id, &chosen, Retry::Again)
    };
    let first = press(&listed[0]).expect("a retry");
    assert_eq!(press(&listed[0]), None, "the first one has it");
    press(&listed[1]).expect("a second retry");
    let operation = watched.queue.operation(id).expect("it is there");
    assert_eq!(operation.retries[0].id, first);
    assert!(
        matches!(&operation.retries[1].state, State::Waiting { on, .. } if on[..] == [id]),
        "{:?}",
        operation.retries
    );

    watched.queue.remove(id);
    watched.queue.cancel(id);
    drop(release);

    assert_eq!(settled(&watched, id), listed);
    assert!(!out.exists());
}

/// A crash leaves an unfinished file with a recent date. Continue finishes
/// it. After Dismiss the next Retry must do so too, instead of keeping it as
/// the person's newer file.
#[test]
fn a_retry_that_a_crash_cut_loses_neither_the_list_nor_the_file() {
    for dismissed in [false, true] {
        let scratch = Scratch::new("retry-crash");
        let out = scratch.path("out");
        let source = scratch.write(r"src\a.txt", b"the whole file");
        set_modified(&source, SystemTime::now() - Duration::from_secs(3600));
        let started = system_time();
        // Of the size of the source, and not yet written.
        let copy = scratch.write(r"out\a.txt", &[0; 14]);
        let request = copy_to(&out, Policy::default(), vec![source.clone()]);
        let listed = vec![row(&source, Reason::Failed(ERROR_SHARING_VIOLATION), &out)];
        let ended = (&request, listed.clone());
        let (watched, id) = loaded(&scratch, ended, Box::new(NoIndex), Some(started));
        let operation = watched.queue.operation(id).expect("it is loaded");
        assert!(matches!(operation.retries[0].state, State::Interrupted));

        if dismissed {
            watched.queue.dismiss(id).expect("interrupted");
            assert_eq!(rows(&settled(&watched, id)), rows(&listed));
            drop(watched);
            let watched = Watched::new(&scratch.saved());
            let id = watched.queue.operations()[0].id;
            assert_eq!(retried(&watched, id, Retry::Again), []);
        } else {
            watched.queue.resume(id).expect("interrupted");
            assert_eq!(settled(&watched, id), []);
        }
        let whole = fs::read(&copy).expect("the copy");
        assert_eq!(whole, b"the whole file", "dismissed: {dismissed}");
    }
}

/// Continue cannot open the source while a program holds it, and lists the
/// file. The next Retry must still finish the unfinished copy, which is
/// newer than its source, instead of keeping it as the person's newer file.
#[test]
fn a_retry_finishes_a_file_whose_source_continue_could_not_open() {
    let scratch = Scratch::new("continue-held");
    let source = scratch.write(r"src\a.txt", b"the whole file");
    set_modified(&source, SystemTime::now() - Duration::from_secs(3600));
    let started = system_time();
    let copy = scratch.write(r"out\a.txt", b"the wh");
    mark(&copy);
    let request = copy_to(
        &scratch.path("out"),
        Policy::UpdateNewer,
        vec![source.clone()],
    );
    save(&scratch, &request, Some(Policy::UpdateNewer), started);
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&source)
        .expect("hold the source");
    let outcome = resume(&scratch);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&source, ERROR_SHARING_VIOLATION)]
    );
    drop(holder);

    let watched = Watched::new(&scratch.saved());
    let id = watched.queue.operations()[0].id;
    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert_eq!(fs::read(&copy).expect("the copy"), b"the whole file");
}

/// Continue while the destination is away lists every file as refused. A retry
/// that then takes the file which the crash left for the person's newer one
/// keeps the damaged file.
#[test]
fn a_retry_finishes_a_file_after_a_continue_without_its_destination() {
    let scratch = Scratch::new("continue-refused");
    let text = b"the whole file";
    let source = scratch.write(r"src\a.txt", text);
    set_modified(&source, SystemTime::now() - Duration::from_secs(3600));
    let started = system_time();
    // The crash came before the file got its mark.
    let copy = scratch.write(r"out\a.txt", &[0; 14]);
    let out = scratch.path("out");
    let request = copy_to(&out, Policy::UpdateNewer, vec![source]);
    save(&scratch, &request, Some(Policy::UpdateNewer), started);
    fs::rename(&out, scratch.path("away")).expect("unplug");
    fs::write(&out, b"no folder").expect("what refuses the copy");
    let outcome = resume(&scratch);
    assert!(matches!(outcome.end, End::Refused(_)), "{:?}", outcome.end);
    fs::remove_file(&out).expect("no file");
    fs::rename(scratch.path("away"), &out).expect("plug in");

    let watched = Watched::new(&scratch.saved());
    let id = watched.queue.operations()[0].id;
    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert_eq!(fs::read(&copy).expect("the copy"), text);
}

/// A version that does not know retries must not find one among the
/// operations, because it would copy the files into the destination itself,
/// and a damaged one must cost only itself.
#[test]
fn a_damaged_retry_leaves_the_list_whole() {
    let scratch = Scratch::new("retry-damaged");
    let out = scratch.path("out");
    let source = scratch.file(r"src\a.txt");
    let request = copy_to(&out, Policy::default(), vec![source.clone()]);
    let listed = vec![row(&source, Reason::NoSpace, &out)];
    drop(loaded(
        &scratch,
        (&request, listed.clone()),
        Box::new(NoIndex),
        Some(1),
    ));
    let text = fs::read(scratch.saved()).expect("the saved file");
    let mut file: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
    assert_eq!(file["operations"], serde_json::json!([]));
    file["retries"][0]["files"]["folders"] = serde_json::json!([]);
    fs::write(scratch.saved(), file.to_string()).expect("damage the retry");

    let watched = Watched::new(&scratch.saved());
    let operations = watched.queue.operations();
    assert!(operations[0].retries.is_empty());
    assert_eq!(settled(&watched, operations[0].id), listed);
}

/// The report files of the scratch folder's queues.
fn reports(scratch: &Scratch) -> Vec<PathBuf> {
    (fs::read_dir(scratch.path("")).expect("the test folder"))
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.to_string_lossy().contains("operations-report-"))
        .collect()
}

/// A crash or an edit can damage the report. The window still starts, and
/// the operation lists the report, so it does not show as complete and the
/// person can clear it.
#[test]
fn a_damaged_report_is_what_its_operation_lists() {
    let scratch = Scratch::new("damaged-report");
    let copy = Request::Copy {
        policy: Policy::default(),
        sources: vec![scratch.path("gone.txt")],
        destination: Destination::Folder(scratch.path("out")),
        left_out: Vec::new(),
    };
    Watched::new(&scratch.saved()).run(copy, None);
    let [report] = &reports(&scratch)[..] else {
        panic!("one report");
    };
    fs::write(report, b"{").expect("damage the report");
    let operations = Watched::new(&scratch.saved()).queue.operations();
    let [operation] = &operations[..] else {
        panic!("one operation: {operations:?}");
    };
    assert!(matches!(&*operation.request, Request::Copy { sources, .. } if sources.is_empty()));
    let State::Ended(outcome) = &operation.state else {
        panic!("ended: {operation:?}");
    };
    assert_eq!(
        rows(&outcome.listed),
        [(report.clone(), Reason::RecoveryFailed(ERROR_INVALID_DATA))]
    );
}

/// A refused operation copied nothing, and only its list says what. A paste
/// whose files are gone has no entries, so it is listed itself. The typed
/// destination that prepare did not decide is still there after a restart.
#[test]
fn a_refused_operation_lists_its_entries_or_itself() {
    let scratch = Scratch::new("refused");
    let folder = scratch.path("folder");
    fs::create_dir(&folder).expect("a source");
    let copy = |sources, destination| Request::Copy {
        policy: Policy::default(),
        sources,
        destination,
        left_out: Vec::new(),
    };
    let typed = copy(
        vec![folder.clone()],
        Destination::Typed(folder.join("inside")),
    );
    let out = scratch.path("out");
    let paste = copy(Vec::new(), Destination::Folder(out.clone()));

    let watched = Watched::new(&scratch.saved());
    let refused = watched
        .queue
        .prepare(typed.clone(), SpeedSettings::automatic());
    let intake = watched
        .queue
        .accept(paste.clone(), SpeedSettings::automatic());
    watched.queue.fail_intake(intake);
    let inside = Reason::Refused(Refusal::DestinationInsideSource);
    let unavailable = Reason::Refused(Refusal::SourceUnavailable);
    let expected = [
        vec![Listed::new(folder, inside)],
        vec![Listed::new(out, unavailable)],
    ];
    for (id, expected) in [refused, intake].into_iter().zip(&expected) {
        assert_eq!(&watched.ended(id).listed, expected);
    }
    drop(watched);

    let operations = Watched::new(&scratch.saved()).queue.operations();
    let requests: Vec<&Request> = (operations.iter())
        .map(|operation| &*operation.request)
        .collect();
    assert_eq!(requests, [&typed, &paste]);
}

/// The window lists the files that failed while a copy runs, which can be for
/// hours. A file that the person's choice left alone is not one of them.
#[test]
fn a_run_tells_its_failures_before_it_ends() {
    let scratch = Scratch::new("failed-count");
    let sources = [scratch.file(r"src\kept.txt"), scratch.file(r"src\clash")];
    scratch.file(r"out\kept.txt");
    fs::create_dir(scratch.path(r"out\clash")).expect("a folder of the file's name");
    let fixture = Fixture::default();
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::OneDisk,
    );
    let copying = fixture.copying(plan, first_run(Some(Policy::Skip)));
    let listed = copy_with(&sources, &scratch.path("out"), &copying).listed;
    let failures = fixture.progress.failures();
    assert_eq!(listed.len(), 2);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].path, sources[1]);
}

/// A delete takes its source from the lists while it prepares and asks,
/// because prepare opens every source, one open per entry on a share, and a
/// deleted row must go at once; cancelled before its submit, it changed
/// nothing and takes nothing (#111).
#[test]
fn a_delete_takes_its_source_before_its_submit() {
    let scratch = Scratch::new("taken-early");
    let file = scratch.file("gone.txt");
    let watched = Watched::new(&scratch.saved());

    let (id, _) = watched.prepared(Request::Delete {
        sources: vec![file.clone()],
    });
    assert!(watched.queue.taken().contains(&units(&file), |_| false));
    watched.queue.cancel(id);
    watched.taken_when(Taken::is_empty);
}

/// A folder panel compares its entries' paths only where a taken path is
/// directly in its folder, so a drive's root, whose path ends in a
/// backslash, must find the taken entries in it.
#[test]
fn a_drive_root_holds_its_taken_entries() {
    let mut taken = Taken::default();
    taken.insert(
        OperationId::for_tests(1),
        Path::new(r"C:\Data\a.txt"),
        false,
    );
    taken.insert(OperationId::for_tests(2), Path::new(r"C:\b.txt"), false);
    assert!(taken.in_folder(&units(Path::new(r"c:\data"))).is_some());
    assert!(taken.in_folder(&units(Path::new(r"C:\"))).is_some());
    assert!(taken.in_folder(&units(Path::new(r"C:\Other"))).is_none());
}

/// FAT refuses POSIX semantics, so its read-only files take the classic
/// delete, which must clear the attribute itself.
#[test]
fn the_classic_delete_deletes_a_read_only_file() {
    let scratch = Scratch::new("classic");
    let file = scratch.file("read-only.txt");
    make_read_only(&file);

    let entry = open_entry(
        &verbatim(&units(&file)),
        Access::DeleteReadOnly,
        Reparse::Open,
    )
    .expect("open");
    entry.delete_classic().expect("the classic delete");
    drop(entry);
    assert!(!file.exists());
}

/// A file whose own permissions grant the person nothing, such as one
/// copied with its permissions from another machine, is deleted through its
/// folder's right to delete its children, as `del` deletes it.
#[test]
fn a_file_that_grants_nothing_is_deleted() {
    let scratch = Scratch::new("acl");
    let denied = scratch.file(r"tree\denied.txt");
    let status = Command::new("icacls")
        .arg(&denied)
        .arg("/inheritance:r")
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run icacls");
    assert!(status.success(), "icacls /inheritance:r failed");

    let outcome = delete(&[scratch.path("tree")]);
    assert_eq!(outcome.listed, []);
    // `exists` cannot see a file it may not read, so the folder's listing
    // is the proof.
    let left: Vec<_> = fs::read_dir(&scratch.0).expect("list").collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A file another program holds is listed with Windows' error; the rest
/// goes, and the folders that hold it stay.
#[test]
fn a_held_file_fails_alone() {
    let scratch = Scratch::new("held");
    let tree = scratch.path("tree");
    let held = scratch.file(r"tree\sub\held.txt");
    scratch.file(r"tree\sub\other.txt");
    scratch.file(r"tree\beside\other.txt");
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ only
        .open(&held)
        .expect("hold the file");

    let outcome = delete(std::slice::from_ref(&tree));
    drop(handle);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&held, ERROR_SHARING_VIOLATION)]
    );
    assert!(held.exists());
    assert!(!tree.join(r"sub\other.txt").exists());
    assert!(!tree.join("beside").exists());
}

/// Two spellings of one folder are one entry, and a destination reached
/// through a junction is where the junction leads.
#[test]
fn paths_compare_by_what_they_name() {
    let scratch = Scratch::new("identity");
    let folder = scratch.path("A Folder With A Long Name");
    fs::create_dir_all(folder.join("build")).expect("create folders");
    let upper = PathBuf::from(folder.to_str().expect("UTF-8").to_uppercase());
    let output = Command::new("cmd")
        .raw_arg(format!(
            r#"/c for %I in ("{}") do @echo %~sI"#,
            folder.display()
        ))
        .output()
        .expect("read the short name");
    let short = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let cancel = AtomicBool::new(false);

    let (received, _) =
        receive(&[folder.clone(), upper], None, &cancel, None).expect("no destination");
    assert_eq!(received.entries.len(), 1);
    if short == folder {
        eprintln!("skipped the short name: this volume makes none");
    } else {
        let (received, _) =
            receive(&[folder.clone(), short], None, &cancel, None).expect("no destination");
        assert_eq!(received.entries.len(), 1);
    }

    let out = scratch.path("out");
    junction(&out, &folder.join("build"));
    let refused = receive(std::slice::from_ref(&folder), Some(&out), &cancel, None);
    assert_eq!(refused.err(), Some(Refusal::DestinationInsideSource));
}

/// Many entries of one folder are read from one listing of it, and each
/// gets the identity its own open gives: a second spelling of one of them,
/// which is opened on its own, is still one entry, and a name that is gone
/// counts as missing (#138).
#[test]
fn many_entries_of_one_folder_are_read_from_its_listing() {
    let scratch = Scratch::new("listed");
    let mut sources: Vec<PathBuf> = (0..20)
        .map(|n| scratch.write(format!(r"many\file {n:02}.txt"), b"data"))
        .collect();
    sources.push(sources[0].with_file_name("FILE 00.TXT"));
    let gone = scratch.path(r"many\gone.txt");
    sources.push(gone);
    let cancel = AtomicBool::new(false);
    let paths: Vec<Vec<u16>> = (sources.iter()).map(|source| units(source)).collect();

    let listed = read_listed(&paths, &cancel, None);
    for (path, entry) in paths.iter().zip(&listed).take(20) {
        let entry = entry.as_ref().expect("read from the listing");
        let opened = open_entry(&verbatim(path), Access::Inspect, Reparse::Open).expect("opens");
        let final_path = opened.final_path().expect("a final path");
        assert_eq!(entry.identity, Identity::new(final_path));
        assert_eq!(entry.stat.size, 4);
    }
    // The other spelling and the name that is gone are left to their opens.
    assert!(listed[20].is_none() && listed[21].is_none());

    let (received, _) = receive(&sources, None, &cancel, None).expect("no destination");
    assert_eq!(received.entries.len(), 20);
    assert_eq!(received.missing, [21]);
}

/// Each method copies a whole tree: the plans of a share, a hard disk, USB
/// and an SSD, with a limit low enough that the large-file lane runs too,
/// and a junction is copied as a junction to the same target. One volume
/// runs every path, because the method is a value the walk takes.
#[test]
fn every_method_copies_a_whole_tree() {
    let scratch = Scratch::new("methods");
    let tree = scratch.path("tree");
    scratch.write(r"tree\large.bin", &vec![7u8; 64 * 1024]);
    for i in 0..300 {
        scratch.write(format!(r"tree\many\{i}.txt"), i.to_string().as_bytes());
    }
    fs::create_dir_all(tree.join(r"empty\empty")).expect("empty folders");
    make_read_only(&scratch.file(r"tree\sub\read-only.txt"));
    let outside = scratch.path("outside");
    fs::create_dir(&outside).expect("a folder outside");
    junction(&tree.join("link"), &outside);

    for class in [
        VolumeClass::Share,
        VolumeClass::Unknown,
        VolumeClass::HardDisk,
        VolumeClass::Usb,
        VolumeClass::Ssd,
    ] {
        let mut settings = SpeedSettings::automatic();
        settings.large_file_limit = crate::LargeFileLimit::from_mib(1).expect("in range");
        let mut plan = CopyPlan::new(class, &settings, Layout::TwoDisks);
        plan.large_from = 32 * 1024;
        plan.unbuffered_from = plan.unbuffered_from.map(|_| 32 * 1024);
        let out = scratch.path(format!("out-{class:?}"));
        fs::create_dir(&out).expect("a destination");
        let listed = copy_directly(
            std::slice::from_ref(&tree),
            &out,
            plan,
            first_run(None),
            false,
        );
        assert_eq!(listed, [], "{class:?}");
        let copied = out.join("tree");
        assert_eq!(
            fs::read(copied.join("large.bin")).expect("large"),
            vec![7u8; 64 * 1024]
        );
        for i in 0..300 {
            let file = fs::read(copied.join(format!(r"many\{i}.txt"))).expect("small");
            assert_eq!(file, i.to_string().as_bytes(), "{class:?}");
        }
        assert!(copied.join(r"empty\empty").is_dir());
        let read_only = fs::metadata(copied.join(r"sub\read-only.txt")).expect("copied");
        assert!(read_only.permissions().readonly());
        let link = fs::read_link(copied.join("link")).expect("a junction");
        assert!(link.ends_with("outside"), "{link:?}");
    }
}

/// A copy to a share gets the bytes, the last write time, a creation time of
/// its own and the archive mark that a backup goes by, whose source has none,
/// as from `CopyFile2`, also over an old file, and also when the
/// server refuses a last block that is no whole number of sectors, as NTFS
/// does here. Only the file that a program holds open for writing goes to
/// `CopyFile2`; refused, it would be missing at the share.
#[test]
fn a_large_file_to_a_share_is_copied_as_windows_copies_it() {
    let scratch = Scratch::new("to-share");
    let (new, long_ago) = (
        pattern(21, OVERLAPPED_FROM as usize + 100),
        SystemTime::now() - Duration::from_secs(24 * 3600),
    );
    let files = [
        ("new.bin", new),
        ("replaced.bin", pattern(22, 70_000)),
        ("open.bin", pattern(23, 70_000)),
    ];
    let sources: Vec<PathBuf> = (files.iter())
        .map(|(name, bytes)| {
            let source = scratch.write(Path::new("src").join(name), bytes);
            set_modified(&source, long_ago);
            set_created(&source, long_ago);
            set_path_attributes(&units(&source), FILE_ATTRIBUTE_NORMAL).expect("no archive mark");
            source
        })
        .collect();
    let old = scratch.write(r"out\replaced.bin", &files[1].1[..5_000]);
    set_modified(&old, long_ago - Duration::from_secs(3600));
    let _writer = (fs::OpenOptions::new().write(true))
        .open(&sources[2])
        .expect("open a source for writing");
    let mut plan = CopyPlan::between(
        [VolumeClass::Ssd, VolumeClass::Share],
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let ring = plan.ring.as_mut().expect("the ring");
    ring.from = Some(64 * 1024);
    let fixture = Fixture::default();
    let copying = fixture.copying(plan, first_run(Some(Policy::Replace)));
    let out = scratch.path("out");
    let copied = copy_with(&sources, &out, &copying);
    assert_eq!((copied.listed, copied.shortfalls.to_windows), (vec![], 1));
    for (name, bytes) in &files {
        let copy = out.join(name);
        assert!(fs::read(&copy).expect("the copy") == *bytes, "{name}");
        assert_eq!(modified(&copy), long_ago, "{name}");
        let metadata = fs::metadata(&copy).expect("the copy");
        let archive = metadata.file_attributes() & FILE_ATTRIBUTE_ARCHIVE;
        assert_eq!(archive, FILE_ATTRIBUTE_ARCHIVE, "{name}");
        let created = metadata.created();
        // Windows gives a file that takes a deleted one's name its creation
        // time, which here is new as well.
        assert!(created.expect("a time") > long_ago, "{name}");
    }
}

#[test]
fn early_large_files_and_subfolders_keep_their_own_output() {
    let scratch = Scratch::new("early-large-names");
    let tree = scratch.path("tree");
    scratch.write(r"tree\large.bin", &vec![7u8; 64 * 1024]);
    scratch.write(r"tree\large (2).bin\inside.txt", b"child");
    scratch.write(r"out\tree\large.bin", b"original");
    let out = scratch.path("out");
    let mut plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::OneDisk,
    );
    plan.large_from = 32 * 1024;
    assert_eq!(
        copy_directly(
            &[tree],
            &out,
            plan,
            first_run(Some(Policy::KeepBoth)),
            false
        ),
        [],
    );
    let copied = out.join("tree");
    assert_eq!(
        fs::read(copied.join("large.bin")).expect("original"),
        b"original"
    );
    let entries: Vec<_> = fs::read_dir(&copied)
        .expect("list the copied folder")
        .map(|entry| entry.expect("a copied entry").path())
        .collect();
    assert_eq!(entries.len(), 3);
    let large = entries
        .iter()
        .find(|path| {
            path.is_file() && path.file_name().expect("an entry has a name") != "large.bin"
        })
        .expect("the large file keeps a separate name");
    assert_eq!(
        fs::read(large).expect("copied large file"),
        vec![7u8; 64 * 1024]
    );
    let folder = entries
        .iter()
        .find(|path| path.is_dir())
        .expect("the subfolder keeps a separate name");
    assert_eq!(
        fs::read(folder.join("inside.txt")).expect("copied child"),
        b"child"
    );
}

/// Each choice onto a file at the destination, and a file onto a folder
/// of its name: Skip and Keep both never replace the person's file, and
/// Replace never takes a folder.
#[test]
fn each_choice_applies_to_its_conflicts() {
    for choice in [
        Policy::UpdateChanged,
        Policy::UpdateNewer,
        Policy::Replace,
        Policy::Skip,
        Policy::KeepBoth,
    ] {
        let scratch = Scratch::new("choices");
        let same = scratch.write(r"src\same.txt", b"new");
        set_modified(&same, SystemTime::now() + Duration::from_secs(60));
        let clash = scratch.write(r"src\clash", b"new");
        let out = scratch.path("out");
        scratch.write(r"out\same.txt", b"old");
        scratch.write(r"out\clash\inside.txt", b"old");
        let watched = Watched::new(&scratch.saved());
        let (id, _) = watched.prepared(Request::Copy {
            policy: choice,
            sources: vec![same.clone(), clash.clone()],
            destination: Destination::Folder(out.clone()),
            left_out: Vec::new(),
        });

        watched.queue.submit(id).expect("prepared");
        let outcome = watched.ended(id);

        let refused = failed(&clash, ERROR_ALREADY_EXISTS);
        let read = |name: &str| fs::read(out.join(name)).ok();
        assert_eq!(read(r"clash\inside.txt").as_deref(), Some(&b"old"[..]));
        match choice {
            Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer => {
                assert_eq!(rows(&outcome.listed), [refused]);
                assert_eq!(read("same.txt").as_deref(), Some(&b"new"[..]));
            }
            Policy::Skip => {
                assert_eq!(outcome.listed.len(), 2);
                assert!(rows(&outcome.listed).contains(&skipped(&same)));
                assert_eq!(read("same.txt").as_deref(), Some(&b"old"[..]));
            }
            Policy::KeepBoth => {
                assert_eq!(rows(&outcome.listed), [refused]);
                assert_eq!(read("same.txt").as_deref(), Some(&b"old"[..]));
                assert_eq!(read("same (2).txt").as_deref(), Some(&b"new"[..]));
            }
        }
    }
}

/// The accepted default also governs files that appear after preparation: a
/// newer one stays.
#[test]
fn a_conflict_after_prepare_uses_the_accepted_policy() {
    let scratch = Scratch::new("late");
    let source = scratch.write(r"src\a.txt", b"new");
    // Two files written in a row can get the same time.
    set_modified(&source, SystemTime::now() - Duration::from_secs(60));
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![source.clone()],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    });

    scratch.write(r"out\a.txt", b"someone's");
    watched.queue.submit(id).expect("prepared");
    let outcome = watched.ended(id);
    let newer = Reason::Skipped(Skipped::Newer);
    assert_eq!(rows(&outcome.listed), [(source, newer)]);
    assert_eq!(fs::read(out.join("a.txt")).expect("kept"), b"someone's");
}

#[test]
fn unchanged_files_complete_a_repeated_copy_and_keep_move_sources() {
    let scratch = Scratch::new("policy");
    let source = scratch.write(r"src\a.txt", b"source");
    let destination = scratch.path("out");
    fs::create_dir(&destination).unwrap();
    let watched = Watched::new(&scratch.saved());
    let request = || Request::Copy {
        sources: vec![source.clone()],
        destination: Destination::Folder(destination.clone()),
        policy: Policy::UpdateChanged,
        left_out: Vec::new(),
    };
    assert!(watched.run(request(), None).succeeded);
    // Same length with changed contents deliberately demonstrates metadata selection.
    fs::write(&source, b"edited").unwrap();
    let modified = fs::metadata(destination.join("a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    set_modified(&source, modified);
    let repeated = watched.run(request(), None);
    assert!(repeated.succeeded && repeated.listed.is_empty());
    assert_eq!(fs::read(destination.join("a.txt")).unwrap(), b"source");
    assert!(!destination.join("a (2).txt").exists());
    let moved = watched.run(
        Request::Move {
            sources: vec![source.clone()],
            destination: Destination::Folder(destination.clone()),
            policy: Policy::UpdateChanged,
            left_out: Vec::new(),
        },
        None,
    );
    assert_eq!(rows(&moved.listed), [(source.clone(), Reason::SourceKept)]);
    assert_eq!(fs::read(source).unwrap(), b"edited");
}

#[test]
fn a_replacement_that_became_a_folder_is_a_failure_even_when_its_date_would_skip() {
    let scratch = Scratch::new("policy-kind");
    let out = scratch.path("out");
    fs::create_dir_all(out.join("a.txt")).unwrap();
    let target = Target::new(verbatim(&units(&out)), Names::default(), false);
    let name: Vec<u16> = "a.txt".encode_utf16().collect();
    let placing = crate::place::Placing {
        base: &name,
        name: name.clone(),
        replace: true,
        is_folder: false,
        is_link: false,
        size: 1,
        last_write: 0,
        recovering: false,
        shared: false,
        hour_apart: false,
    };
    let placed: crate::place::Placed<()> =
        crate::place::place(&target, placing, Some(Policy::UpdateNewer), |_, _, _| {
            panic!("a folder must not be written")
        });
    assert_eq!(placed, crate::place::Placed::Failed(ERROR_ALREADY_EXISTS));
    assert!(out.join("a.txt").is_dir());
}

/// A link holds none of the data of the file it points to. One that replaced
/// a file would lose that data, and the file can be the very one that the link
/// points to.
#[test]
fn a_link_never_replaces_a_file() {
    let scratch = Scratch::new("link-over-file");
    let there = scratch.write(r"out\a.txt", b"the only copy");
    let target = Target::new(
        verbatim(&units(&scratch.path("out"))),
        Names::default(),
        false,
    );
    let name: Vec<u16> = "a.txt".encode_utf16().collect();
    for (policy, recovering) in [(Policy::UpdateNewer, false), (Policy::Replace, true)] {
        let placing = crate::place::Placing {
            base: &name,
            name: name.clone(),
            replace: true,
            is_folder: false,
            is_link: true,
            size: 0,
            last_write: i64::MAX,
            recovering,
            shared: false,
            hour_apart: false,
        };
        let placed: crate::place::Placed<()> =
            crate::place::place(&target, placing, Some(policy), |_, _, _| {
                panic!("the file must not be written over")
            });
        assert_eq!(placed, crate::place::Placed::Failed(ERROR_ALREADY_EXISTS));
    }
    assert_eq!(fs::read(&there).expect("the file"), b"the only copy");
}

/// Prepare's total is a selected folder with what gozlerd holds below it,
/// plus each selected file, and the free-space refusal reads those bytes,
/// so a copy too large for its destination still never starts.
#[test]
fn gozlerds_totals_count_and_refuse_too_little_space() {
    let scratch = Scratch::new("totals");
    let folder = scratch.path(r"src\folder");
    scratch.file(r"src\folder\a.txt");
    let file = scratch.write(r"src\b.txt", b"12345");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let copy = |sources: Vec<PathBuf>| Request::Copy {
        policy: crate::Policy::default(),
        sources,
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    {
        let below = Total {
            items: 3,
            bytes: 10,
        };
        let watched = Watched::with_index(&scratch.saved(), Box::new(Answers(below)));
        let (_, prepared) = watched.prepared(copy(vec![folder.clone(), file]));
        let expected = Total {
            items: 5,
            bytes: 15,
        };
        assert_eq!(prepared.total, Some(expected));
    }
    let huge = Total {
        items: 1,
        bytes: u64::MAX / 2,
    };
    let watched = Watched::with_index(&scratch.saved(), Box::new(Answers(huge)));
    match watched.run(copy(vec![folder]), None).end {
        End::Refused(Refusal::TooLittleSpace { .. }) => {}
        end => panic!("not refused: {end:?}"),
    }
}

/// One item that is too large must not stop the others, must not be missing
/// without a word, and must count as a failure only when no dialog told the
/// person about it.
#[test]
fn an_item_without_room_is_listed_and_the_others_are_copied() {
    let scratch = Scratch::new("no-room");
    let folder = scratch.path(r"src\folder");
    scratch.file(r"src\folder\a.txt");
    let small = scratch.write(r"src\small.txt", b"small");
    let out = scratch.path("out");
    let huge = Total {
        items: 1,
        bytes: u64::MAX / 2,
    };
    let unticked = LeftOut {
        path: scratch.path(r"src\unticked"),
        size: Some(7),
        cause: NoFit::NoSpace,
    };
    let watched = Watched::with_index(&scratch.saved(), Box::new(Answers(huge)));
    let outcome = watched.run(
        Request::Copy {
            sources: vec![folder.clone(), small],
            destination: Destination::Folder(out.clone()),
            policy: Policy::default(),
            left_out: vec![unticked.clone()],
        },
        None,
    );
    assert_eq!(outcome.end, End::Complete);
    assert!(!outcome.succeeded);
    assert_eq!(fs::read(out.join("small.txt")).expect("copied"), b"small");
    assert!(!out.join("folder").exists());
    let left_out = Reason::LeftOut(NoFit::NoSpace);
    assert_eq!(
        rows(&outcome.listed),
        [(unticked.path, left_out), (folder, Reason::NoSpace)]
    );
    assert!(Reason::NoSpace.is_failure() && !left_out.is_failure());
}

/// A folder that merges into one at the destination must not fill the disk
/// before anybody learns that it does not fit.
#[test]
fn a_merging_folder_without_room_is_refused() {
    let scratch = Scratch::new("merge-no-room");
    scratch.file(r"src\folder\a.txt");
    fs::create_dir_all(scratch.path(r"out\folder")).expect("a folder to merge into");
    let compared = Compared {
        missing: ClassTotals {
            files: 1,
            bytes: u64::MAX / 2,
            ..ClassTotals::default()
        },
        complete: true,
        ..Compared::default()
    };
    let index = Compares(compared, Arc::default());
    let watched = Watched::with_index(&scratch.saved(), Box::new(index));
    let request = Request::Copy {
        sources: vec![scratch.path(r"src\folder")],
        destination: Destination::Folder(scratch.path("out")),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    match watched.run(request, None).end {
        End::Refused(Refusal::TooLittleSpace { .. }) => {}
        end => panic!("not refused: {end:?}"),
    }
}

/// The dialog must say how many files each rule replaces and what the drive
/// loses, for the folder that a typed junction leads to; a wrong number here
/// is a file that the person did not know would be overwritten.
#[test]
fn the_facts_count_what_each_rule_replaces_and_uses() {
    let scratch = Scratch::new("facts");
    let file = scratch.write(r"src\a.txt", b"1234567");
    let folder = scratch.path(r"src\folder");
    scratch.file(r"src\folder\b.txt");
    let there = scratch.write(r"out\A.TXT", b"1234");
    let hour = Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&there)
        .and_then(|there| there.set_modified(SystemTime::now() - hour))
        .expect("make the file there older");
    fs::create_dir_all(scratch.path(r"out\folder")).expect("a folder to merge into");
    let link = scratch.path("link");
    junction(&link, &scratch.path("out"));
    let class = |files, bytes, there_bytes| ClassTotals {
        files,
        bytes,
        there_bytes,
        largest: bytes,
    };
    let compared = Compared {
        missing: class(1, 1000, 0),
        older: class(2, 100, 90),
        newer: class(3, 10, 30),
        complete: true,
        ..Compared::default()
    };
    let asked = Arc::new(Mutex::new(Vec::new()));
    let index = Compares(compared, Arc::clone(&asked));
    let watched = Watched::with_index(&scratch.saved(), Box::new(index));
    let request = Request::Copy {
        sources: vec![file, folder],
        destination: Destination::Folder(link),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    let facts = watched.queue.facts(&request, None, &Arc::default());
    let used = |policy| {
        let used: crate::Amount = facts.entries.iter().map(|entry| entry.uses(policy)).sum();
        used.exact()
    };
    let replaced = |policy| {
        let replaced: crate::Classes =
            (facts.entries.iter().map(|entry| entry.replaces(policy))).sum();
        [replaced.older.exact(), replaced.newer.exact()]
    };
    assert_eq!(replaced(Policy::UpdateNewer), [Some(3), Some(0)]);
    assert_eq!(replaced(Policy::UpdateChanged), [Some(3), Some(3)]);
    assert_eq!(used(Policy::UpdateNewer), Some(7 - 4 + 1000 + 100 - 90));
    assert_eq!(used(Policy::KeepBoth), Some(7 + 1000 + 100 + 10));
    assert_eq!(used(Policy::Skip), Some(1000));

    let out = open_entry(
        &verbatim(&units(&scratch.path("out"))),
        Access::Inspect,
        Reparse::Follow,
    );
    let out = out.and_then(|out| out.identity()).expect("the target");
    let asked = asked.lock().expect("no test thread panics");
    assert!(matches!(
        &asked[..],
        [CompareRequest { into: gozler_core::proto::Destination::Folder { file_id, .. }, .. }]
            if file_id.0 == out.file_id
    ));

    let unknown = Watched::with_index(&scratch.path("other.json"), Box::new(NoIndex));
    let facts = unknown.queue.facts(&request, None, &Arc::default());
    assert_eq!(facts.entries[1].uses(Policy::UpdateNewer).most, None);
    assert_eq!(facts.entries[0].uses(Policy::UpdateNewer).exact(), Some(3));
}

/// A hidden, read-only file can take the final name after listing. The accepted
/// policy must still decide it, clearing protection only for replacement.
#[test]
fn a_file_that_takes_the_final_name_gets_the_choice() {
    let windows = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let ring = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);
    for (engine, plan) in [("windows", windows), ("ring", ring)] {
        for choice in [
            Policy::UpdateChanged,
            Policy::Skip,
            Policy::KeepBoth,
            Policy::Replace,
        ] {
            let case = format!("{engine} {choice:?}");
            let scratch = Scratch::new("final");
            let source = scratch.write(r"src\a.txt", b"ours");
            let out = scratch.path("out");
            let theirs = scratch.write(r"out\a.txt", b"theirs");
            make_read_only(&theirs);
            let status = Command::new("attrib")
                .arg("+h")
                .arg(&theirs)
                .status()
                .expect("attrib");
            assert!(status.success());
            let listed = copy_unlisted(
                std::slice::from_ref(&source),
                &out,
                plan,
                first_run(Some(choice)),
            );
            let read = |name: &str| fs::read(out.join(name)).ok();
            match choice {
                Policy::Skip => {
                    assert_eq!(rows(&listed), [skipped(&source)], "{case}");
                    assert_eq!(read("a.txt").as_deref(), Some(&b"theirs"[..]), "{case}");
                }
                Policy::KeepBoth => {
                    assert_eq!(listed, [], "{case}");
                    assert_eq!(read("a.txt").as_deref(), Some(&b"theirs"[..]), "{case}");
                    assert_eq!(read("a (2).txt").as_deref(), Some(&b"ours"[..]), "{case}");
                }
                Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer => {
                    assert_eq!(listed, [], "{case}");
                    assert_eq!(read("a.txt").as_deref(), Some(&b"ours"[..]), "{case}");
                }
            }
        }
    }
}

/// A file symbolic link at the destination is never written through, also
/// when its target is outside the destination: each engine's Replace
/// replaces the link itself, and Continue never takes a link written since
/// the start for its unfinished copy. An accepted replacement removes the link.
#[test]
fn a_link_at_the_destination_is_never_written_through() {
    let windows = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let ring = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);
    let continued = Rule {
        choice: Some(Policy::UpdateChanged),
        run: Run::Continue {
            started: Some(system_time() - 10_000_000),
            ended: None,
        },
    };
    for (case, plan, rule) in [
        ("Continue", windows, continued),
        ("windows Replace", windows, first_run(Some(Policy::Replace))),
        ("ring Replace", ring, first_run(Some(Policy::Replace))),
    ] {
        let scratch = Scratch::new("through");
        let source = scratch.write(r"src\a.bin", &pattern(7, 2 * BLOCK + 10));
        let target = scratch.write(r"outside\target.bin", b"the link's target");
        let link = scratch.path(r"out\a.bin");
        fs::create_dir(scratch.path("out")).expect("a destination");
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            eprintln!("skipped: this account cannot create a file symbolic link");
            return;
        }
        let listed = copy_directly(
            std::slice::from_ref(&source),
            &scratch.path("out"),
            plan,
            rule,
            false,
        );
        assert_eq!(
            fs::read(&target).expect("the target stays"),
            b"the link's target",
            "{case}"
        );
        assert_eq!(listed, [], "{case}");
        assert!(!fs::symlink_metadata(&link).expect("a copy").is_symlink());
        assert!(fs::read(&link).expect("the copy") == fs::read(&source).expect("source"));
    }
}

/// The ring's Replace writes over a plain file in place. A file with an
/// alternate data stream is created again instead, because writing over it
/// would keep a stream the source lacks. Either copy ends equal to its source.
#[test]
fn the_rings_replace_writes_over_a_plain_file_in_place() {
    let ring = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);
    for stream in [false, true] {
        let scratch = Scratch::new("replace");
        let bytes = pattern(11, 2 * BLOCK + 10);
        let source = scratch.write(r"src\a.bin", &bytes);
        let mut old = bytes[..BLOCK].to_vec();
        old.extend(pattern(12, BLOCK));
        let copy = scratch.write(r"out\a.bin", &old);
        let extra = format!("{}:extra", copy.display());
        if stream {
            fs::write(&extra, b"not the source's").expect("write a stream");
        }
        let before = identity(&copy);
        let listed = copy_directly(
            std::slice::from_ref(&source),
            &scratch.path("out"),
            ring,
            first_run(Some(Policy::Replace)),
            false,
        );
        assert_eq!(listed, [], "{stream}");
        assert!(fs::read(&copy).expect("the copy") == bytes, "{stream}");
        assert_eq!(identity(&copy) == before, !stream, "{stream}");
        assert!(fs::metadata(&extra).is_err(), "{stream}");
    }
}

/// Two hard links are two names of one file, so a Replace that wrote over it
/// in place would also change the file at the other name, which nobody chose.
#[test]
fn the_rings_replace_leaves_the_other_hard_link_alone() {
    let ring = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);
    let scratch = Scratch::new("replace-link");
    let bytes = pattern(15, BLOCK + 10);
    let source = scratch.write(r"src\a.bin", &bytes);
    let copy = scratch.write(r"out\a.bin", b"old");
    let other = scratch.path("other.bin");
    fs::hard_link(&copy, &other).expect("a hard link");

    let listed = copy_directly(
        std::slice::from_ref(&source),
        &scratch.path("out"),
        ring,
        first_run(Some(Policy::Replace)),
        false,
    );

    assert_eq!(listed, []);
    assert!(fs::read(&copy).expect("the copy") == bytes);
    assert_eq!(fs::read(&other).expect("the other name"), b"old");
}

/// Under Update the Windows engine writes over a plain old file, which costs a
/// server one change and not two. It must not when that would give another hard
/// link the new bytes, and must still replace a file that a program lets be
/// deleted but not written. The new file never keeps the old one's streams.
#[test]
fn an_update_writes_over_a_file_only_when_that_changes_no_other() {
    const SHARE_READ_AND_DELETE: u32 = 5;
    let windows = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    for case in ["plain", "stream", "hard link", "held"] {
        let scratch = Scratch::new("overwrite");
        let source = scratch.write(r"src\a.bin", b"the new bytes");
        let copy = scratch.write(r"out\a.bin", b"old");
        let (other, extra) = (
            scratch.path("other.bin"),
            format!("{}:extra", copy.display()),
        );
        let mut held = None;
        match case {
            "stream" => fs::write(&extra, b"not the source's").expect("write a stream"),
            "hard link" => fs::hard_link(&copy, &other).expect("a hard link"),
            "held" => {
                let mut open = fs::OpenOptions::new();
                let opened = (open.read(true).share_mode(SHARE_READ_AND_DELETE)).open(&copy);
                held = Some(opened.expect("hold the old file"));
            }
            _ => {}
        }
        let before = identity(&copy);
        let listed = copy_directly(
            std::slice::from_ref(&source),
            &scratch.path("out"),
            windows,
            first_run(Some(Policy::UpdateChanged)),
            false,
        );
        drop(held);
        assert_eq!(listed, [], "{case}");
        assert_eq!(
            fs::read(&copy).expect("the copy"),
            b"the new bytes",
            "{case}"
        );
        let is_written_over = matches!(case, "plain" | "stream");
        assert_eq!(identity(&copy) == before, is_written_over, "{case}");
        assert!(fs::metadata(&extra).is_err(), "{case}");
        if case == "hard link" {
            assert_eq!(fs::read(&other).expect("the other name"), b"old");
        }
    }
}

/// A Replace clears read-only before it opens the old file. A cancel while the
/// ring still compares leaves that file, and it must be read-only again.
#[test]
fn a_replace_cancelled_before_it_writes_keeps_the_old_file_read_only() {
    let scratch = Scratch::new("replace-read-only");
    let source = scratch.write(r"src\a.txt", b"the same bytes");
    let old = scratch.write(r"out\a.txt", b"the same bytes");
    make_read_only(&old);
    let fixture = Fixture::default();
    let cancelling = Arc::clone(&fixture.cancel);
    *fixture.progress.at_first_report.lock().expect("no hook") =
        Some(Box::new(move || cancelling.store(true, Ordering::Relaxed)));
    let plan = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);

    copy_with(
        std::slice::from_ref(&source),
        &scratch.path("out"),
        &fixture.copying(plan, first_run(Some(Policy::Replace))),
    );

    assert!(fixture.cancel.load(Ordering::Relaxed), "no report");
    let kept = fs::metadata(&old).expect("the old file");
    assert!(kept.permissions().readonly());
}

/// The file at `path`, which a write in place keeps and a new file changes.
fn identity(path: &Path) -> FileIdentity {
    let entry = open_entry(&units(path), Access::Inspect, Reparse::Open).expect("open");
    entry.identity().expect("an identity")
}

/// A large file takes minutes to replace. The old one stays until the new one
/// is whole, so a cancel leaves it, and an edit that the person saves meanwhile
/// is not lost under Update. The files are sparse, so that they take almost
/// nothing of the disk.
#[test]
fn a_large_replace_keeps_the_old_file_until_the_copy_is_whole() {
    const SIZE: u64 = 33 << 20;
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    for edits in [false, true] {
        let scratch = Scratch::new("replace-large");
        let source = scratch.path(r"src\big.bin");
        fs::create_dir(scratch.path("src")).expect("a source folder");
        write_sparse(&source, SIZE, &[(0, pattern(16, 5000))]);
        let old = scratch.write(r"out\big.bin", b"old");
        set_modified(&old, SystemTime::now() - Duration::from_secs(3600));
        let fixture = Fixture::default();
        let (cancelling, edited) = (Arc::clone(&fixture.cancel), old.clone());
        *fixture.progress.at_first_report.lock().expect("no hook") = Some(Box::new(move || {
            if edits {
                fs::write(&edited, b"edited").expect("the old file is still there");
                set_modified(&edited, SystemTime::now() + Duration::from_secs(60));
            } else {
                cancelling.store(true, Ordering::Relaxed);
            }
        }));
        let copying = Copying {
            target: TargetVolume {
                sparse_copy: true,
                ..NTFS
            },
            ..fixture.copying(plan, first_run(Some(Policy::UpdateNewer)))
        };
        let out = scratch.path("out");
        let listed = copy_with(std::slice::from_ref(&source), &out, &copying).listed;
        let (expected, reason): (&[u8], _) = if edits {
            let newer = (source.clone(), Reason::Skipped(Skipped::Newer));
            (b"edited", vec![newer])
        } else {
            (b"old", Vec::new())
        };
        assert_eq!(rows(&listed), reason);
        assert_eq!(fs::read(&old).expect("the old file"), expected);
        assert_eq!(files_below(&out), [PathBuf::from("big.bin")]);
        assert_eq!(fixture.progress.bytes(), 0);
    }
}

/// A crash during a large Replace leaves the old file and a part of the new
/// one beside it. Continue finishes that part and puts it in the old file's
/// place, so that nothing is left beside it.
#[test]
fn continue_finishes_a_large_replace() {
    const SIZE: u64 = 33 << 20;
    let scratch = Scratch::new("replace-large-continue");
    let source = scratch.path(r"src\big.bin");
    fs::create_dir(scratch.path("src")).expect("a source folder");
    let end = (SIZE - 5000, pattern(18, 5000));
    write_sparse(&source, SIZE, &[(0, pattern(17, 5000)), end]);
    let old = scratch.write(r"out\big.bin", b"old");
    let part = scratch.path(r"out\big.bin.gozler-part");
    write_sparse(&part, SIZE, &[(0, pattern(17, 5000))]);
    mark(&part);
    let rule = Rule {
        choice: Some(Policy::Replace),
        run: Run::Continue {
            started: Some(system_time()),
            ended: None,
        },
    };
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let out = scratch.path("out");
    let listed = copy_directly(std::slice::from_ref(&source), &out, plan, rule, false);
    assert_eq!(listed, []);
    assert!(fs::read(&old).expect("the copy") == fs::read(&source).expect("the source"));
    assert_eq!(modified(&old), modified(&source));
    assert_eq!(files_below(&out), [PathBuf::from("big.bin")]);
}

/// Two selected folders with one name merge into the person's folder of
/// that name, and files with one name inside them never replace each other:
/// with Replace, the second to take the name gets a number, whether its
/// folder was listed before or after the first one's copy arrived. The
/// person's own file there still gets the choice.
#[test]
fn files_of_two_merged_folders_never_replace_each_other() {
    let scratch = Scratch::new("merge");
    scratch.write(r"one\a\x.bin", b"first");
    scratch.write(r"one\a\y.bin", b"ours");
    scratch.write(r"two\a\x.bin", b"second");
    let theirs = scratch.write(r"out\a\y.bin", b"theirs");
    set_created(&theirs, SystemTime::now() - Duration::from_secs(3600));
    let out = scratch.path("out");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Copy {
        policy: Policy::Replace,
        sources: vec![scratch.path(r"one\a"), scratch.path(r"two\a")],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    });
    watched.queue.submit(id).expect("prepared");
    let outcome = watched.ended(id);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let mut copies = ["x.bin", "x (2).bin"].map(|name| fs::read(out.join("a").join(name)).ok());
    copies.sort();
    assert_eq!(copies, [Some(b"first".to_vec()), Some(b"second".to_vec())]);
    assert_eq!(fs::read(&theirs).expect("replaced"), b"ours");
}

/// The size of a file that a copy can stop part way with the least disk
/// writes: `CopyFile2` finishes a file of 2 MiB although its first report asks
/// for a pause.
const STOPPABLE: usize = 4 * 1024 * 1024;

/// A plan for each engine, by which a file of [`STOPPABLE`] bytes is not
/// complete at the first report. The ring holds four of its 16 blocks at once.
fn stoppable_plans() -> [(&'static str, CopyPlan); 2] {
    let mut windows = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    windows.unbuffered_from = None;
    let mut settings = ring_settings();
    settings.ring_ssd.block = RingBlock::from_bytes(BLOCK as u32).expect("in range");
    let ring = CopyPlan::new(VolumeClass::Ssd, &settings, Layout::TwoDisks);
    [("windows", windows), ("ring", ring)]
}

/// A copy cancelled at its first progress report leaves nothing at the
/// final name (D13).
#[test]
fn a_cancelled_copy_leaves_no_partial_file() {
    let scratch = Scratch::new("cancel");
    let source = scratch.write(r"src\big.bin", &vec![1u8; STOPPABLE]);
    for (case, plan) in stoppable_plans() {
        let out = scratch.path(format!("out-{case}"));
        fs::create_dir(&out).expect("a destination");
        let fixture = Fixture::default();
        let cancelling = Arc::clone(&fixture.cancel);
        *fixture.progress.at_first_report.lock().expect("no hook") =
            Some(Box::new(move || cancelling.store(true, Ordering::Relaxed)));
        let copying = fixture.copying(plan, first_run(None));
        let copied = copy_with(std::slice::from_ref(&source), &out, &copying);
        assert!(fixture.cancel.load(Ordering::Relaxed), "{case}: no report");
        assert_eq!(copied.listed, [], "{case}");
        let left: Vec<_> = fs::read_dir(&out).expect("list").collect();
        assert!(left.is_empty(), "{case}: {left:?}");
    }
}

/// When a drive goes away and comes back, the next run goes on with the file
/// that the ring was copying. Were the file deleted, or left without its mark,
/// that run would copy it from its start, or list it as someone else's.
#[test]
fn a_ring_copy_whose_drive_goes_away_leaves_its_file_to_resume() {
    const ERROR_NOT_READY: u32 = 21;
    let scratch = Scratch::new("went-away");
    let source = scratch.path("big.bin");
    (fs::File::create(&source).and_then(|file| file.set_len(STOPPABLE as u64)))
        .expect("a source without a write of its bytes");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let [_, (_, ring)] = stoppable_plans();
    let gone = Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\a.txt");
    let reach = Arc::new(Reach::new(vec![Location::unread(gone)]));
    let fixture = Fixture::default();
    let losing = Arc::clone(&reach);
    *fixture.progress.at_first_report.lock().expect("no hook") = Some(Box::new(move || {
        losing.loses(ERROR_NOT_READY);
    }));
    let copying = Copying {
        reach: &reach,
        ..fixture.copying(ring, first_run(None))
    };
    let copied = copy_with(std::slice::from_ref(&source), &out, &copying);
    assert!(reach.is_lost(), "no report");
    assert_eq!(copied.listed, []);
    let left = fs::metadata(out.join("big.bin")).expect("the unfinished file");
    assert_eq!(left.last_write_time(), UNFINISHED as u64);
}

/// A small Replace deletes the old file first. When the person cancels it then,
/// the result has to name the file that is no longer there.
#[test]
fn a_cancelled_small_replace_lists_the_file_it_lost() {
    let scratch = Scratch::new("cancel-replace");
    let source = scratch.write(r"src\big.bin", &vec![1u8; STOPPABLE]);
    for (case, plan) in stoppable_plans() {
        let old = scratch.write(format!(r"out-{case}\big.bin"), b"old");
        let fixture = Fixture::default();
        let cancelling = Arc::clone(&fixture.cancel);
        *fixture.progress.at_first_report.lock().expect("no hook") =
            Some(Box::new(move || cancelling.store(true, Ordering::Relaxed)));
        let copying = fixture.copying(plan, first_run(Some(Policy::Replace)));
        let out = scratch.path(format!("out-{case}"));
        let copied = copy_with(std::slice::from_ref(&source), &out, &copying);
        let lost = if old.exists() {
            Vec::new()
        } else {
            vec![failed(&source, ERROR_REQUEST_ABORTED)]
        };
        assert_eq!(rows(&copied.listed), lost, "{case}");
        assert!(case != "windows" || !lost.is_empty(), "nothing was lost");
    }
}

/// A virus scanner opens the new file of a large Replace as soon as it is
/// written. Then it cannot take the old file's name, and the old file must not
/// be deleted for it.
#[test]
fn a_new_file_that_a_program_holds_does_not_cost_the_old_one() {
    const SHARE_READ_AND_WRITE: u32 = 3;
    let scratch = Scratch::new("replace-held");
    let (new, old) = (scratch.write("new", b"new"), scratch.write("old", b"old"));
    let held = (fs::OpenOptions::new().read(true))
        .share_mode(SHARE_READ_AND_WRITE)
        .open(&new)
        .expect("hold the new file");
    let replace = || {
        replace_with(
            &AtomicBool::new(false),
            &Disposition::default(),
            &units(&new),
            &units(&old),
        )
    };
    let unplaced = replace().expect_err("a program holds it");
    assert!(!unplaced.is_alone);
    assert_eq!(fs::read(&old).expect("the old file"), b"old");
    drop(held);
    assert_eq!(replace(), Ok(()));
    assert_eq!(fs::read(&old).expect("the new file"), b"new");
}

/// Runs `run` on its own thread with a pause that its first progress report
/// sets, and calls `parked` once an engine thread waits in the pause, so
/// `parked` reads what the paused engine has done and then resumes or
/// cancels it. Returns what each returned; the caller asserts on both, as a
/// panic in `parked` would leave the engine paused.
fn pause_at_first_report<T: Send, S>(
    progress: &Progress,
    run: impl FnOnce(&Pause) -> T + Send,
    parked: impl FnOnce(&Pause) -> S,
) -> (T, S) {
    let pause = Arc::new(Pause::default());
    let setting = Arc::clone(&pause);
    *progress.at_first_report.lock().expect("no hook") = Some(Box::new(move || setting.set(true)));
    let pause = &*pause;
    std::thread::scope(|scope| {
        let running = scope.spawn(move || run(pause));
        while pause.waiting.load(Ordering::Relaxed) == 0 {
            assert!(!running.is_finished(), "ended without waiting in the pause");
            std::thread::yield_now();
        }
        let read = parked(pause);
        (running.join().expect("no engine thread panics"), read)
    })
}

/// A paused copy holds between blocks or after the Windows API returns
/// its paused result. Resumed, it finishes the
/// file; cancelled while paused, it leaves nothing at the final name.
#[test]
fn a_paused_copy_waits_until_resumed_or_cancelled() {
    let scratch = Scratch::new("pause");
    let size = STOPPABLE;
    let source = scratch.write(r"src\big.bin", &vec![7u8; size]);
    for (case, plan) in stoppable_plans() {
        for cancelled in [false, true] {
            let out = scratch.path(format!("out-{case}-{cancelled}"));
            fs::create_dir(&out).expect("a destination");
            let fixture = Fixture::default();
            let progress = &fixture.progress;
            let (copied, (bytes, completed)) = pause_at_first_report(
                progress,
                |pause| {
                    let copying = Copying {
                        pause,
                        ..fixture.copying(plan, first_run(None))
                    };
                    copy_with(std::slice::from_ref(&source), &out, &copying)
                },
                |pause| {
                    let bytes = progress.bytes();
                    let completed = progress.items();
                    if cancelled {
                        fixture.cancel.store(true, Ordering::Relaxed);
                        pause.wake();
                    } else {
                        pause.set(false);
                    }
                    (bytes, completed)
                },
            );
            assert!(
                bytes > 0 && (bytes < size as u64 || completed == 1),
                "{case}: {bytes} at the pause"
            );
            assert_eq!(copied.shortfalls.to_windows, 0, "{case}");
            let copy = out.join("big.bin");
            if cancelled && completed == 0 {
                assert!(
                    !copy.exists(),
                    "{case}: remaining file {:?}; failures {:?}",
                    fs::metadata(&copy).map(|m| m.len()),
                    copied.listed
                );
            } else {
                assert_eq!(copied.listed, [], "{case}");
                assert_eq!(progress.bytes(), size as u64, "{case}: completed bytes");
                assert_eq!(fs::metadata(&copy).expect("the copy").len(), size as u64);
                assert!(fs::read(&copy).expect("the copy") == fs::read(&source).expect("source"));
            }
        }
    }

    // Another program can take the name during the pause. The cancel deletes
    // the copy where it is now, and not the file of that program.
    let [(_, windows), _] = stoppable_plans();
    let out = scratch.path("out-taken");
    fs::create_dir(&out).expect("a destination");
    let (copy, renamed) = (out.join("big.bin"), out.join("renamed.bin"));
    let fixture = Fixture::default();
    let (copied, taken) = pause_at_first_report(
        &fixture.progress,
        |pause| {
            let copying = Copying {
                pause,
                ..fixture.copying(windows, first_run(None))
            };
            copy_with(std::slice::from_ref(&source), &out, &copying)
        },
        |pause| {
            let taken = fs::rename(&copy, &renamed).and_then(|()| fs::write(&copy, b"theirs"));
            fixture.cancel.store(true, Ordering::Relaxed);
            pause.wake();
            taken
        },
    );
    taken.expect("another file takes the name");
    assert_eq!(copied.listed, []);
    assert!(!renamed.exists(), "the paused copy stays");
    assert_eq!(fs::read(&copy).expect("their file"), b"theirs");
}

/// A worker can take a file and wait in the pause before it copies it. After a
/// cancel there, the Replace must not delete the old file any more.
#[test]
fn a_file_that_a_paused_copy_only_took_keeps_the_old_one() {
    let scratch = Scratch::new("pause-taken");
    let source = scratch.write(r"src\held.bin", b"new");
    let other = scratch.write(r"src\other.bin", &vec![1u8; STOPPABLE]);
    let old = scratch.write(r"out\held.bin", b"the old one");
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&source)
        .expect("hold the source");
    let [(_, windows), _] = stoppable_plans();
    let plan = CopyPlan {
        workers: 2,
        searches: false,
        ..windows
    };
    let fixture = Fixture::default();
    let (copied, waiting) = pause_at_first_report(
        &fixture.progress,
        |pause| {
            let copying = Copying {
                pause,
                ..fixture.copying(plan, first_run(Some(Policy::Replace)))
            };
            copy_with(&[source, other], &scratch.path("out"), &copying)
        },
        |pause| {
            let until = Instant::now() + Duration::from_secs(10);
            while pause.waiting.load(Ordering::Relaxed) < 2 && Instant::now() < until {
                std::thread::yield_now();
            }
            let waiting = pause.waiting.load(Ordering::Relaxed);
            drop(holder);
            fixture.cancel.store(true, Ordering::Relaxed);
            pause.wake();
            waiting
        },
    );
    assert_eq!(waiting, 2, "the held file is not at the pause");
    assert_eq!(copied.listed, []);
    assert_eq!(fs::read(&old).expect("the old file"), b"the old one");
}

/// A paused delete holds between entries. Cancelled while paused, it leaves
/// every entry it had not deleted when it paused, also when each was selected
/// itself; resumed, it deletes them.
#[test]
fn a_paused_delete_waits_between_entries() {
    let scratch = Scratch::new("pause-delete");
    for (selected, count, cancelled) in [
        ("tree", 200, false),
        ("tree", 200, true),
        ("files", 3, true),
    ] {
        let tree = scratch.path(format!("{selected}-{cancelled}"));
        let files: Vec<PathBuf> = (0..count)
            .map(|i| scratch.file(tree.join(format!("{i}.txt"))))
            .collect();
        let sources = if selected == "tree" {
            vec![tree.clone()]
        } else {
            files
        };
        let (cancel, progress) = (AtomicBool::new(false), Progress::default());
        let (received, _) = receive(&sources, None, &cancel, None).expect("received");
        let (listed, (left, items)) = pause_at_first_report(
            &progress,
            |pause| {
                let deleting = Deleting {
                    workers: 1,
                    cancel: &cancel,
                    closing: &AtomicBool::new(false),
                    until: None,
                    pause,
                    progress: &progress,
                    io: &IoThreads::default(),
                };
                crate::delete::walk::delete(received.entries, Vec::new(), &deleting).0
            },
            |pause| {
                let read = (files_below(&tree).len(), progress.items());
                if cancelled {
                    cancel.store(true, Ordering::Relaxed);
                    pause.wake();
                } else {
                    pause.set(false);
                }
                read
            },
        );
        assert!(left > 0 && left < count, "{selected}: {left} at the pause");
        assert_eq!(items, (count - left) as u64);
        assert_eq!(listed, []);
        if cancelled {
            assert_eq!(files_below(&tree).len(), left, "{selected}");
            assert_eq!(progress.items(), (count - left) as u64);
        } else {
            assert!(!tree.exists());
        }
    }
}

/// Sets a file's last write time, so Continue's size-and-time rule sees a
/// complete copy.
fn set_modified(path: &Path, time: SystemTime) {
    let file = fs::OpenOptions::new().write(true).open(path).expect("open");
    file.set_modified(time).expect("set the time");
}

/// Gives a file the time by which a copy knows a file that an earlier one did
/// not finish.
fn mark(path: &Path) {
    let since_1970 = (UNFINISHED - 116_444_736_000_000_000) as u64;
    let time = SystemTime::UNIX_EPOCH + Duration::from_nanos(since_1970 * 100);
    set_modified(path, time);
}

/// Sets a file's creation time, so that it was there before the operation
/// started.
pub(super) fn set_created(path: &Path, time: SystemTime) {
    let file = fs::OpenOptions::new().write(true).open(path).expect("open");
    let times = FileTimes::new().set_created(time);
    file.set_times(times).expect("set the time");
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .expect("metadata")
        .modified()
        .expect("a time")
}

/// No write of the saved file waits for the disk, so a power cut just after
/// one can leave the file without its bytes, and a crash inside a write can
/// leave no file. Without the file from the write before, Continue would then
/// be offered for nothing.
#[test]
fn a_saved_file_without_its_bytes_gives_way_to_the_one_before() {
    let scratch = Scratch::new("saved-before");
    let request = Request::Synchronize {
        source: scratch.path("source"),
        destination: scratch.path("destination"),
        mirror: true,
    };
    let saved = Saved::new(&request, system_time(), &SpeedSettings::automatic()).expect("saved");
    let write = |operations: &[Saved]| {
        let (ended, retries) = (std::iter::empty(), std::iter::empty());
        saved::write(&scratch.saved(), operations.iter(), ended, retries).expect("written");
    };
    let interrupted = || saved::read(&scratch.saved()).interrupted.len();
    write(std::slice::from_ref(&saved));
    write(&[]);
    assert_eq!(interrupted(), 0);
    fs::write(scratch.saved(), [0u8; 64]).expect("the file without its bytes");
    assert_eq!(interrupted(), 1);
    fs::remove_file(scratch.saved()).expect("no file");
    assert_eq!(interrupted(), 1);
}

/// Writes `request` to the saved file as a crash leaves it, with the time
/// its first run started.
fn save(scratch: &Scratch, request: &Request, choice: Option<Policy>, started: i64) {
    let request = with_policy(request.clone(), choice);
    let saved = Saved::new(&request, started, &small_blocks()).expect("saved");
    let saved = if choice.is_none() {
        let mut legacy = serde_json::to_value(saved).unwrap();
        legacy.as_object_mut().unwrap().remove("choice");
        serde_json::from_value(legacy).unwrap()
    } else {
        saved
    };
    saved::write(
        &scratch.saved(),
        std::iter::once(&saved),
        std::iter::empty(),
        std::iter::empty(),
    )
    .expect("write the saved file");
}

/// Continues the one interrupted operation of the saved file.
fn resume(scratch: &Scratch) -> Outcome {
    let watched = Watched::new(&scratch.saved());
    let operation = (watched.queue.operations().into_iter())
        .next()
        .expect("the saved operation");
    let state = operation.state;
    assert!(matches!(state, State::Interrupted), "{state:?}");
    let id = operation.id;
    watched.queue.resume(id).expect("interrupted");
    watched.ended(id)
}

/// Continue resumes the file an earlier run left unfinished, and leaves a
/// complete copy, and Keep both's numbered copy, as they are.
#[test]
fn continue_copies_only_what_is_not_done() {
    let scratch = Scratch::new("continue");
    let started = system_time();
    let unfinished = scratch.write(r"src\a.txt", b"source a");
    let done = scratch.write(r"src\b.txt", b"source b");
    let kept = scratch.write(r"src\report.pdf", b"report");
    let out = scratch.path("out");
    mark(&scratch.write(r"out\a.txt", b"half"));
    // Same size and time as the source, other bytes: copying it again
    // would change them.
    let complete = scratch.write(r"out\b.txt", b"ZZZZZZZZ");
    set_modified(&complete, modified(&done));
    scratch.write(r"out\report.pdf", b"the person's");
    let numbered = scratch.write(r"out\report (2).pdf", b"REPORT");
    set_modified(&numbered, modified(&kept));
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![unfinished, done, kept],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    save(&scratch, &request, Some(Policy::KeepBoth), started);

    let outcome = resume(&scratch);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let read = |name: &str| fs::read(out.join(name)).ok();
    assert_eq!(read("a.txt").as_deref(), Some(&b"source a"[..]));
    assert_eq!(read("a (2).txt"), None);
    assert_eq!(read("b.txt").as_deref(), Some(&b"ZZZZZZZZ"[..]));
    assert_eq!(read("report (2).pdf").as_deref(), Some(&b"REPORT"[..]));
    assert_eq!(read("report (3).pdf"), None);
    assert!(!scratch.saved().exists() || saved::read(&scratch.saved()).interrupted.is_empty());
}

/// A folder copied into its own folder goes to a numbered one. Continue must
/// finish that one: a second copy under the next number would leave the first
/// one with a file cut in the middle, which looks whole by its name.
#[test]
fn continue_finishes_the_copy_of_a_folder_in_its_own_folder() {
    let scratch = Scratch::new("continue-own-folder");
    let done = scratch.write(r"photos\done.txt", b"done");
    scratch.write(r"photos\half.txt", b"whole now");
    let started = system_time();
    let copied = scratch.write(r"photos (2)\done.txt", b"done");
    set_modified(&copied, modified(&done));
    mark(&scratch.write(r"photos (2)\half.txt", b"whole"));
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![scratch.path("photos")],
        destination: Destination::Folder(scratch.0.clone()),
        left_out: Vec::new(),
    };
    save(&scratch, &request, Some(Policy::UpdateNewer), started);

    let outcome = resume(&scratch);

    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let half = fs::read(scratch.path(r"photos (2)\half.txt")).expect("the copy");
    assert_eq!(half, b"whole now");
    assert!(!scratch.path("photos (3)").exists());
}

/// Continue counts the bytes of a file it finds done apart from the bytes
/// it copies, so a continued copy's progress reaches gozlerd's total, which
/// holds every file of a merged folder, while its speed counts only the
/// copy.
#[test]
fn continue_counts_the_bytes_of_done_files() {
    let scratch = Scratch::new("passed");
    let done = scratch.write(r"src\docs\done.txt", b"done");
    scratch.write(r"src\docs\new.txt", b"new file");
    let earlier = scratch.write(r"out\docs\done.txt", b"done");
    set_modified(&earlier, modified(&done));
    let fixture = Fixture::default();
    let progress = &fixture.progress;
    let automatic = SpeedSettings::automatic();
    let plan = CopyPlan::new(VolumeClass::Ssd, &automatic, Layout::TwoDisks);
    let rule = Rule {
        choice: None,
        run: Run::Continue {
            started: Some(system_time()),
            ended: None,
        },
    };
    let copying = fixture.copying(plan, rule);
    let copied = copy_with(&[scratch.path(r"src\docs")], &scratch.path("out"), &copying);
    assert_eq!(copied.listed, []);
    // The folder and both files, of which only new.txt is copied.
    let counted = (progress.items(), progress.bytes(), progress.passed());
    assert_eq!(counted, (3, 8, 4));
}

/// The ring block of [`small_blocks`], which a resume between SSDs compares
/// in: the smallest block for which a file of two blocks is still read
/// overlapped, as a large file is, so the tests of a few blocks write as
/// little to the disk as they can.
const BLOCK: usize = OVERLAPPED_FROM as usize / 2;

/// Automatic's settings with the SSD ring block at [`BLOCK`].
fn small_blocks() -> SpeedSettings {
    let mut settings = SpeedSettings::automatic();
    settings.ring_ssd.block = RingBlock::from_bytes(BLOCK as u32).expect("in range");
    settings
}

/// Continue resumes each file an interrupted run left at its final name,
/// whatever the file holds now, and each ends byte for byte equal to its
/// source: a correct start followed by other bytes, or by the zeros that
/// the ring's preset end of file leaves, a block of zeros inside a correct
/// start, as writes that end out of order leave it, and a source that
/// changed inside the start, grew or shrank since the crash. Each source's
/// last write time is a day old, so no copy looks done. The settings are
/// [`small_blocks`], Automatic's, which give large files between SSDs to the
/// Windows engine, so the ring runs only for the resume.
#[test]
fn continue_resumes_every_unfinished_file() {
    let scratch = Scratch::new("resume");
    let size = 3 * BLOCK + 4097;
    let old = pattern(1, size);
    let mut changed = old.clone();
    changed[BLOCK + 5] ^= 0xFF;
    let mut grown = old.clone();
    grown.extend(pattern(2, BLOCK + 3));
    let mut prefix_and_other = old[..2 * BLOCK].to_vec();
    prefix_and_other.extend(pattern(3, size - 2 * BLOCK));
    let mut prefix_and_zeros = old[..2 * BLOCK].to_vec();
    prefix_and_zeros.resize(size.next_multiple_of(4096), 0);
    let mut hole = old.clone();
    hole[BLOCK..2 * BLOCK].fill(0);
    let cases: [(&str, &[u8], &[u8]); 6] = [
        ("other.bin", &old, &prefix_and_other),
        ("zeros.bin", &old, &prefix_and_zeros),
        ("hole.bin", &old, &hole),
        ("changed.bin", &changed, &old),
        ("grew.bin", &grown, &old),
        ("shrank.bin", &old[..2 * BLOCK + 100], &old),
    ];
    let day_ago = SystemTime::now() - Duration::from_secs(24 * 3600);
    let mut sources = Vec::new();
    for (name, source, _) in &cases {
        let source = scratch.write(Path::new("src").join(name), source);
        set_modified(&source, day_ago);
        sources.push(source);
    }
    let started = system_time();
    for (name, _, destination) in &cases {
        mark(&scratch.write(Path::new("out").join(name), destination));
    }
    let out = scratch.path("out");
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources,
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    save(&scratch, &request, None, started);

    let outcome = resume(&scratch);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    // The ring resumed each file itself: none was written over from its
    // start by the Windows engine.
    assert_eq!(outcome.shortfalls, Shortfalls::default());
    for (name, source, _) in &cases {
        let copy = fs::read(out.join(name)).expect("the copy");
        assert!(copy == *source, "{name}: {} bytes", copy.len());
    }
}

/// Two selected files with one name: the interrupted run gave one the
/// plain name and the other a number, in an order its workers chose. At
/// Continue neither takes a file at its names for its own unfinished copy,
/// because it may be the other's: the complete copy stays as it is, and the
/// interrupted one is copied again under a free number. Each source was
/// last written after the start, as a file saved just before a copy is.
#[test]
fn continue_never_writes_over_a_copy_of_another_source_of_its_name() {
    let scratch = Scratch::new("same-name");
    let started = system_time() - 10_000_000;
    let first = pattern(8, 2 * BLOCK + 10);
    let second = pattern(9, 3 * BLOCK);
    let first_source = scratch.write(r"one\x.bin", &first);
    let second_source = scratch.write(r"two\x.bin", &second);
    let complete = scratch.write(r"out\x.bin", &first);
    set_modified(&complete, modified(&first_source));
    scratch.write(r"out\x (2).bin", &second[..BLOCK]);
    let out = scratch.path("out");
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![first_source, second_source],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    save(&scratch, &request, Some(Policy::KeepBoth), started);

    let outcome = resume(&scratch);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let read = |name: &str| fs::read(out.join(name)).expect("a copy");
    assert!(read("x.bin") == first, "the complete copy stays");
    assert!(read("x (3).bin") == second);
}

/// A resumed file with an alternate data stream is created again and
/// copied from its start, because keeping its bytes would keep a stream the
/// source lacks.
#[test]
fn a_resumed_file_with_another_stream_is_copied_again() {
    let scratch = Scratch::new("resume-stream");
    let bytes = pattern(10, 2 * BLOCK + 10);
    let source = scratch.write(r"src\a.bin", &bytes);
    set_modified(&source, SystemTime::now() - Duration::from_secs(24 * 3600));
    let started = system_time();
    let copy = scratch.write(r"out\a.bin", &bytes[..BLOCK]);
    let extra = format!("{}:extra", copy.display());
    fs::write(&extra, b"not the source's").expect("write a stream");
    mark(&copy);
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![source],
        destination: Destination::Folder(scratch.path("out")),
        left_out: Vec::new(),
    };
    save(&scratch, &request, None, started);

    let outcome = resume(&scratch);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    assert_eq!(outcome.shortfalls, Shortfalls::default());
    assert!(fs::read(&copy).expect("the copy") == bytes);
    assert!(fs::metadata(&extra).is_err());
}

/// An unfinished file is resumed whatever the choice, because it is the
/// operation's own file: one that a long copy marked, and one that a crash
/// cut, which has its full size but not all its bytes. A finished copy that
/// the person edited during the interruption, here to a text of the same
/// length, gets the choice: Skip keeps it, and an entry saved without a choice
/// replaces it.
#[test]
fn an_unfinished_file_is_resumed_whatever_the_choice() {
    for choice in [None, Some(Policy::Skip)] {
        let scratch = Scratch::new("choice");
        let old = scratch.write(r"src\old.txt", b"old source");
        let new = scratch.write(r"src\new.txt", b"new source");
        let whole = pattern(5, 2 * 4096 + 10);
        let half = scratch.write(r"src\half.bin", &whole);
        set_modified(&half, SystemTime::now() - Duration::from_secs(3600));
        let started = system_time();
        let theirs = scratch.write(r"out\old.txt", b"their text");
        // Two files written in one tick of the clock would have one time, and
        // a file of the source's size and time counts as done.
        set_modified(&theirs, SystemTime::now() + Duration::from_secs(90));
        mark(&scratch.write(r"out\new.txt", b"new"));
        let mut cut = whole.clone();
        cut[4096..].fill(0);
        scratch.write(r"out\half.bin", &cut);
        let request = Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![old.clone(), new, half],
            destination: Destination::Folder(scratch.path("out")),
            left_out: Vec::new(),
        };
        save(&scratch, &request, choice, started);

        let outcome = resume(&scratch);
        let expected = if choice == Some(Policy::Skip) {
            vec![skipped(&old)]
        } else {
            vec![]
        };
        assert_eq!(rows(&outcome.listed), expected, "{choice:?}");
        let read = |name: &str| fs::read(scratch.path("out").join(name)).expect("a file");
        assert_eq!(read("new.txt"), b"new source", "{choice:?}");
        assert!(read("half.bin") == whole, "{choice:?}");
        let expected: &[u8] = if choice == Some(Policy::Skip) {
            b"their text"
        } else {
            b"old source"
        };
        assert_eq!(fs::read(&theirs).expect("destination"), expected);
    }
}

/// A continued move across volumes resumes an unfinished file and then
/// deletes its source; when the resumed copy fails after its compare, the
/// source stays.
#[test]
fn a_continued_move_resumes_then_deletes_its_source() {
    let plan = CopyPlan::new(VolumeClass::Ssd, &small_blocks(), Layout::TwoDisks);
    for locked in [false, true] {
        let scratch = Scratch::new("move-resume");
        let bytes = pattern(4, 2 * BLOCK + 10);
        let source = scratch.write(r"src\big.bin", &bytes);
        set_modified(&source, SystemTime::now() - Duration::from_secs(24 * 3600));
        let started = system_time();
        let copy = scratch.write(r"out\big.bin", &bytes[..BLOCK]);
        mark(&copy);
        // A lock on the source lets both engines open it and refuses their
        // reads, so the resumed copy fails at its compare, and the Windows
        // engine's copy from the start fails too.
        let holder = locked.then(|| {
            let holder = fs::File::open(&source).expect("open the source");
            holder.lock().expect("lock the source");
            holder
        });
        let rule = Rule {
            choice: None,
            run: Run::Continue {
                started: Some(started),
                ended: None,
            },
        };
        let listed = copy_directly(
            std::slice::from_ref(&source),
            &scratch.path("out"),
            plan,
            rule,
            true,
        );
        drop(holder);
        if locked {
            assert!(
                matches!(&listed[..], [Listed { path, reason: Reason::Failed(_), .. }] if *path == source),
                "{listed:?}"
            );
            assert!(fs::read(&source).expect("the source stays") == bytes);
        } else {
            assert_eq!(listed, []);
            assert!(!source.exists());
            assert!(fs::read(&copy).expect("the copy") == bytes);
        }
    }
}

/// A crash can come between a move's copy of a file and the delete of its
/// source. The continued move compares the two and deletes the source of a
/// whole copy, so that the file is not left at both places. It keeps and lists
/// a source whose copy has its size and time but other bytes. A power loss can
/// keep a copy's time and lose its bytes, and such a copy, or one that lacks a
/// stream, must be finished before its source goes.
#[test]
fn a_continued_move_deletes_the_source_of_a_whole_copy() {
    let scratch = Scratch::new("guess");
    let source = scratch.write(r"src\a.txt", b"source");
    let whole = scratch.write(r"src\b.txt", b"whole");
    let out = scratch.path("out");
    let copy = scratch.write(r"out\a.txt", b"SOURCE");
    set_modified(&copy, modified(&source));
    let copied = scratch.write(r"out\b.txt", b"whole");
    set_modified(&copied, modified(&whole));
    let bytes = pattern(6, 2 * 4096);
    let cut = scratch.write(r"src\c.bin", &bytes);
    let mut lost = bytes.clone();
    lost[4096..].fill(0);
    let half = scratch.write(r"out\c.bin", &lost);
    set_modified(&half, modified(&cut));
    let marked = scratch.write(r"src\d.txt", b"marked");
    fs::write(format!("{}:mark", marked.display()), b"mark").expect("write a stream");
    let bare = scratch.write(r"out\d.txt", b"marked");
    set_modified(&bare, modified(&marked));
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let rule = Rule {
        choice: None,
        run: Run::Continue {
            started: Some(system_time()),
            ended: None,
        },
    };
    let sources = [source.clone(), whole.clone(), cut.clone(), marked.clone()];
    let listed = copy_directly(&sources, &out, plan, rule, true);
    assert_eq!(rows(&listed), [(source.clone(), Reason::SourceKept)]);
    assert!(source.exists() && !whole.exists() && !cut.exists() && !marked.exists());
    assert_eq!(fs::read(&copied).expect("the copy"), b"whole");
    assert!(fs::read(&half).expect("the copy") == bytes);
    let stream = fs::read(format!("{}:mark", bare.display())).expect("the stream");
    assert_eq!(stream, b"mark");
}

/// Two selected files of one name, of which the interrupted run moved the
/// first: its source is gone, so to replace the file at the name with the
/// second one would delete the last copy. Their dates do not tell, because a
/// FAT drive keeps no date of the change and a server's clock can be behind.
#[test]
fn a_continued_move_keeps_the_first_of_two_files_of_one_name() {
    let scratch = Scratch::new("move-one-name");
    let out = scratch.path("out");
    let first = scratch.write(r"out\x.txt", b"first");
    fs::create_dir(scratch.path("one")).expect("the folder that held it");
    let second = scratch.write(r"two\x.txt", b"the second");
    let policy = Policy::UpdateChanged;
    let request = Request::Move {
        sources: vec![scratch.path(r"one\x.txt"), second],
        destination: Destination::Folder(out.clone()),
        policy,
        left_out: Vec::new(),
    };
    let two_hours = 2 * 3600 * 10_000_000;
    save(&scratch, &request, Some(policy), system_time() + two_hours);
    assert_eq!(resume(&scratch).listed, []);
    assert_eq!(fs::read(first).expect("the first"), b"first");
    let second = fs::read(out.join("x (2).txt")).expect("the second");
    assert_eq!(second, b"the second");
}

/// A folder that tells capitals apart held `README.txt` and `Readme.txt`, and
/// the interrupted run moved the first. Continue meets only the second, for
/// which the destination has the same name.
#[test]
fn a_continued_move_never_replaces_what_it_moved() {
    let scratch = Scratch::new("move-capitals");
    let started = system_time();
    let first = scratch.write(r"out\set\README.txt", b"first");
    let second = scratch.write(r"set\Readme.txt", b"the second");
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let rule = Rule {
        choice: Some(Policy::UpdateChanged),
        run: Run::Continue {
            started: Some(started),
            ended: None,
        },
    };
    let sources = [scratch.path("set")];
    let listed = copy_directly(&sources, &scratch.path("out"), plan, rule, true);
    assert_eq!(listed, []);
    assert!(!second.exists());
    assert_eq!(fs::read(first).expect("the first"), b"first");
    let second = fs::read(scratch.path(r"out\set\Readme (2).txt")).expect("the second");
    assert_eq!(second, b"the second");
}

/// The move gave the second of two names that differ only in capitals a number,
/// and could not move it. A retry knows only that file, so without the number
/// it would replace the first one, whose source is gone.
#[test]
fn a_retried_move_keeps_the_number_that_a_file_got() {
    let scratch = Scratch::new("retry-one-name");
    if !tells_capitals(&scratch.path(r"src\sub")) {
        return;
    }
    scratch.write(r"src\sub\README.txt", b"first");
    let second = scratch.write(r"src\sub\Readme.txt", b"the second");
    // The folder is there, so the move goes through its files.
    fs::create_dir_all(scratch.path(r"out\sub")).expect("a destination");
    let holder = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&second)
        .expect("hold the source");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Move {
        sources: vec![scratch.path(r"src\sub")],
        destination: Destination::Folder(scratch.path("out")),
        policy: Policy::UpdateChanged,
        left_out: Vec::new(),
    });
    watched.queue.submit(id).expect("prepared");
    let listed = watched.ended(id).listed;
    assert_eq!(rows(&listed), [failed(&second, ERROR_SHARING_VIOLATION)]);
    drop(holder);
    assert_eq!(retried(&watched, id, Retry::Again), []);
    let read = |name: &str| fs::read(scratch.path(r"out\sub").join(name)).expect("a file");
    assert_eq!(read("README.txt"), b"first");
    assert_eq!(read("Readme (2).txt"), b"the second");
}

/// A copy that replaced a file has that file's creation time, so it can look
/// older than the move. A move that runs again must still delete the source of
/// such a copy, or the file stays at both places. It must keep a source whose
/// copy lacks something, and one that the destination's path leads to as well,
/// which is the only one; under Skip it keeps them all.
#[test]
fn a_move_that_runs_again_deletes_the_source_of_a_copy_that_looks_older() {
    let day = Duration::from_secs(24 * 3600);
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    for choice in [Policy::UpdateChanged, Policy::Skip] {
        let scratch = Scratch::new("move-older");
        let out = scratch.path("out");
        let [whole, edited, stream] = ["whole.txt", "edited.txt", "stream.txt"].map(|name| {
            let source = scratch.write(Path::new("src").join(name), b"the text");
            let text: &[u8] = if name == "edited.txt" {
                b"THE TEXT"
            } else {
                b"the text"
            };
            let copy = scratch.write(Path::new("out").join(name), text);
            // The copy of one of the two lacks the stream.
            let marked: &[&PathBuf] = match name {
                "whole.txt" => &[&source, &copy],
                "stream.txt" => &[&source],
                _ => &[],
            };
            for file in marked {
                fs::write(format!("{}:mark", file.display()), b"mark").expect("write a stream");
            }
            set_modified(&copy, modified(&source));
            set_created(&copy, SystemTime::now() - day);
            source
        });
        let one = scratch.write(r"src\one.txt", b"the only one");
        set_created(&one, SystemTime::now() - day);
        fs::hard_link(&one, out.join("one.txt")).expect("a second path to it");
        let rule = Rule {
            choice: Some(choice),
            run: Run::Continue {
                started: Some(system_time()),
                ended: None,
            },
        };
        let sources = [whole.clone(), edited.clone(), stream.clone(), one.clone()];
        let listed = copy_directly(&sources, &out, plan, rule, true);

        let kept: HashSet<_> = rows(&listed).into_iter().collect();
        let mut expected =
            HashSet::from([edited, stream, one].map(|path| (path, Reason::SourceKept)));
        if choice == Policy::Skip {
            expected.insert((whole.clone(), Reason::SourceKept));
        }
        assert_eq!(kept, expected, "{choice:?}");
        assert_eq!(whole.exists(), choice == Policy::Skip);
        for (path, _) in &kept {
            assert!(path.exists(), "{}", path.display());
        }
        // The copy can be the person's own file, so it is only read.
        let created = fs::metadata(out.join("whole.txt")).and_then(|copy| copy.created());
        assert!(created.expect("a time") < SystemTime::now() - day / 2);
        assert_eq!(
            fs::read(out.join("whole.txt")).expect("the copy"),
            b"the text"
        );
    }

    let scratch = Scratch::new("move-older-retry");
    let out = scratch.path("out");
    let source = scratch.write(r"src\a.txt", b"the text");
    let copy = scratch.write(r"out\a.txt", b"the text");
    set_modified(&copy, modified(&source));
    let request = Request::Move {
        sources: vec![source.clone()],
        destination: Destination::Folder(out.clone()),
        policy: Policy::default(),
        left_out: Vec::new(),
    };
    // The row of a rename that a share refused, by which the retry copies.
    let listed = vec![row(&source, Reason::Failed(ERROR_NOT_SAME_DEVICE), &out)];
    let (watched, id) = loaded(&scratch, (&request, listed), Box::new(NoIndex), None);
    assert_eq!(retried(&watched, id, Retry::Again), []);
    assert!(!source.exists());
    assert_eq!(fs::read(&copy).expect("the copy"), b"the text");
}

/// A file that another program keeps from being deleted stays only at its
/// source, with both engines: a copy of it at the destination would make the
/// same move, run again once the file is free, keep the source.
#[test]
fn a_move_does_not_copy_a_file_it_cannot_delete() {
    for settings in [SpeedSettings::automatic(), ring_settings()] {
        let scratch = Scratch::new("move-held");
        let source = scratch.write(r"src\report.docx", b"report");
        let out = scratch.path("out");
        fs::create_dir(&out).expect("a destination");
        let holder = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ only
            .open(&source)
            .expect("held");
        let plan = CopyPlan::new(VolumeClass::HardDisk, &settings, Layout::TwoDisks);
        let sources = std::slice::from_ref(&source);
        let listed = copy_directly(sources, &out, plan, first_run(None), true);
        assert_eq!(rows(&listed), [failed(&source, ERROR_SHARING_VIOLATION)]);
        assert!(fs::read_dir(&out).expect("list").next().is_none());

        drop(holder);
        let listed = copy_directly(sources, &out, plan, first_run(None), true);
        assert_eq!(listed, []);
        assert!(!source.exists());
        assert_eq!(fs::read(out.join("report.docx")).expect("moved"), b"report");
    }
}

fn icacls(path: &Path, args: &[&str]) {
    let status = Command::new("icacls")
        .arg(path)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run icacls");
    assert!(status.success(), "icacls {args:?} failed");
}

/// Keeps `source` from being deleted, by its own permissions and by those of
/// its folder.
fn deny_delete(source: &Path) {
    icacls(source, &["/deny", "*S-1-1-0:(DE)"]);
    icacls(
        source.parent().expect("a folder"),
        &["/deny", "*S-1-1-0:(DC)"],
    );
}

/// A move that may not delete its source leaves the destination as it was,
/// with both engines: Replace would otherwise cost the person the file there.
#[test]
fn a_refused_move_keeps_the_file_it_would_replace() {
    for settings in [SpeedSettings::automatic(), ring_settings()] {
        let scratch = Scratch::new("move-denied");
        let source = scratch.write(r"src\tool.exe", b"new");
        let theirs = scratch.write(r"out\tool.exe", b"old one");
        deny_delete(&source);
        let plan = CopyPlan::new(VolumeClass::HardDisk, &settings, Layout::TwoDisks);
        let rule = first_run(Some(Policy::Replace));
        let sources = std::slice::from_ref(&source);
        let listed = copy_directly(sources, &scratch.path("out"), plan, rule, true);
        // Before the asserts, so the scratch folder can always be deleted.
        icacls(&scratch.path("src"), &["/reset", "/t"]);
        assert_eq!(rows(&listed), [failed(&source, ERROR_ACCESS_DENIED)]);
        assert_eq!(fs::read(&theirs).expect("theirs stays"), b"old one");
    }
}

/// A program can keep a file open and locked. With the old file deleted
/// first, a copy over it would then leave the person neither the old file nor
/// the new one.
#[test]
fn a_replace_whose_source_cannot_be_read_keeps_the_old_file() {
    for settings in [SpeedSettings::automatic(), ring_settings()] {
        let scratch = Scratch::new("replace-locked");
        let source = scratch.write(r"src\mail.pst", b"new");
        let old = scratch.write(r"out\mail.pst", b"old one");
        // Both engines open the source, and their reads fail.
        let holder = fs::File::open(&source).expect("open the source");
        holder.lock().expect("lock the source");
        let plan = CopyPlan::new(VolumeClass::HardDisk, &settings, Layout::TwoDisks);
        let rule = first_run(Some(Policy::Replace));
        let sources = std::slice::from_ref(&source);
        let listed = copy_directly(sources, &scratch.path("out"), plan, rule, false);
        assert_eq!(rows(&listed), [failed(&source, ERROR_LOCK_VIOLATION)]);
        assert_eq!(fs::read(&old).expect("the old file stays"), b"old one");
    }
}

/// Windows gives one error for a source and for a destination folder that
/// are gone. Taken for the source's, it makes the copy say that it is
/// complete while files are missing.
#[test]
fn a_copy_lists_the_files_whose_destination_folder_is_gone() {
    let scratch = Scratch::new("folder-gone");
    let file = scratch.file(r"src\tree\a.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let fixture = Fixture::default();
    let made = out.join("tree");
    // The copy first reports the folder that it made.
    *fixture.progress.at_first_report.lock().expect("no hook") = Some(Box::new(move || {
        fs::remove_dir(&made).expect("remove the folder");
    }));
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let copying = fixture.copying(plan, first_run(None));
    let listed = copy_with(&[scratch.path(r"src\tree")], &out, &copying).listed;
    assert_eq!(rows(&listed), [failed(&file, ERROR_PATH_NOT_FOUND)]);
}

/// A source whose delete Windows refuses only after the copy, as it does for
/// a running program, stays at its place alone, unless the copy replaced a
/// file: then the copy stays too, because nothing else is left there. The
/// permissions, which change during the copy, stand in for the program.
#[test]
fn a_move_takes_back_the_copy_of_a_source_it_cannot_delete() {
    for settings in [SpeedSettings::automatic(), ring_settings()] {
        for replaces in [false, true] {
            let scratch = Scratch::new("move-refused");
            let source = scratch.write(r"src\tool.exe", b"new");
            let out = scratch.path("out");
            let copy = out.join("tool.exe");
            fs::create_dir(&out).expect("a destination");
            if replaces {
                fs::write(&copy, b"old one").expect("a file to replace");
            }
            let fixture = Fixture::default();
            let denied = source.clone();
            *fixture.progress.at_first_report.lock().expect("no hook") =
                Some(Box::new(move || deny_delete(&denied)));
            let plan = CopyPlan::new(VolumeClass::HardDisk, &settings, Layout::TwoDisks);
            let copying = Copying {
                moving: true,
                // A held source keeps the right to be deleted.
                local: Local {
                    source: false,
                    ..LOCAL
                },
                ..fixture.copying(plan, first_run(Some(Policy::Replace)))
            };
            let listed = copy_with(std::slice::from_ref(&source), &out, &copying).listed;
            // Before the asserts, so the scratch folder can always be deleted.
            icacls(&scratch.path("src"), &["/reset", "/t"]);
            assert_eq!(rows(&listed), [failed(&source, ERROR_ACCESS_DENIED)]);
            assert_eq!(fs::read(&source).expect("the source stays"), b"new");
            assert_eq!(fs::read(&copy).ok(), replaces.then(|| b"new".to_vec()));
        }
    }
}

/// As above for a source that the move holds open: a program that runs from it
/// lets the move open it, and refuses only the delete.
#[test]
fn a_move_takes_back_the_copy_of_a_running_program() {
    let scratch = Scratch::new("move-running");
    let system = PathBuf::from(std::env::var_os("SystemRoot").expect("Windows sets it"));
    let source = scratch.path("sort.exe");
    fs::copy(system.join(r"System32\sort.exe"), &source).expect("copy a small program");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    // It waits for its input until that closes.
    let mut program = Command::new(&source)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("start the program");
    let fixture = Fixture::default();
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let copying = Copying {
        moving: true,
        ..fixture.copying(plan, first_run(None))
    };
    let listed = copy_with(std::slice::from_ref(&source), &out, &copying).listed;
    drop(program.stdin.take());
    program.wait().expect("the program ends");
    assert_eq!(rows(&listed), [failed(&source, ERROR_ACCESS_DENIED)]);
    assert!(source.exists() && !out.join("sort.exe").exists());
}

/// A move keeps small files open until their delete, so that nobody else can
/// open the copy or rename the source. A pause can last for hours, and must not
/// keep them so.
#[test]
fn a_paused_move_locks_no_file() {
    const DELETE: u32 = 0x0001_0000;
    let scratch = Scratch::new("move-paused");
    for number in 0..500 {
        scratch.write(format!(r"src\{number}.txt"), b"a");
    }
    let (source, out) = (scratch.path("src"), scratch.path("out"));
    fs::create_dir(&out).expect("a destination");
    let fixture = Fixture::default();
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let is_locked = |path: &Path, access| {
        let opened = fs::OpenOptions::new().access_mode(access).open(path);
        opened.is_err_and(|error| error.raw_os_error() == Some(32))
    };
    let locked = |folder: &Path, access| {
        (fs::read_dir(folder).into_iter().flatten().flatten())
            .filter(|entry| is_locked(&entry.path(), access))
            .count()
    };
    let (listed, (locked, is_unfinished)) = pause_at_first_report(
        &fixture.progress,
        |pause| {
            let copying = Copying {
                moving: true,
                pause,
                ..fixture.copying(plan, first_run(None))
            };
            copy_with(std::slice::from_ref(&source), &out, &copying).listed
        },
        |pause| {
            let count = || locked(&source, DELETE) + locked(&out.join("src"), 0x8000_0000);
            // The copies that were whole when the pause came are finished.
            let until = Instant::now() + Duration::from_secs(5);
            while count() > 0 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            let read = (
                count(),
                fs::read_dir(&source).is_ok_and(|mut left| left.next().is_some()),
            );
            pause.set(false);
            read
        },
    );
    assert!(is_unfinished, "the pause came after the last file");
    assert_eq!((rows(&listed), locked), (Vec::new(), 0));
    assert!(!source.exists());
}

/// A move across volumes keeps a source that changes while it is copied,
/// because the copy may not hold what the source holds now. The source
/// changes at the copy's first progress report, which the copy waits for.
#[test]
fn a_move_keeps_a_source_that_changes_during_its_copy() {
    let scratch = Scratch::new("changed");
    let source = scratch.write(r"src\a.txt", b"before");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let plan = CopyPlan::new(
        VolumeClass::Ssd,
        &SpeedSettings::automatic(),
        Layout::TwoDisks,
    );
    let fixture = Fixture::default();
    let progress = &fixture.progress;
    let changed = source.clone();
    *progress.at_first_report.lock().expect("no hook") = Some(Box::new(move || {
        // Sharing does not limit attribute access, so this opens while the
        // copy holds the source.
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        let writer = fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .open(&changed)
            .expect("open the source");
        writer
            .set_modified(SystemTime::now() + Duration::from_secs(60))
            .expect("change the source");
    }));
    let copying = Copying {
        moving: true,
        ..fixture.copying(plan, first_run(None))
    };
    let listed = copy_with(std::slice::from_ref(&source), &out, &copying).listed;
    let ran = progress.at_first_report.lock().expect("no hook").is_none();
    assert!(ran, "the copy reported no bytes");
    assert_eq!(rows(&listed), [(source.clone(), Reason::SourceChanged)]);
    assert!(source.exists() && out.join("a.txt").exists());
}

/// Continue counts a move's entries that already moved and a delete's
/// entries already deleted as done; a first-run move whose source went
/// while it waited lists it, even onto a file of that name.
#[test]
fn continue_counts_what_already_moved() {
    let scratch = Scratch::new("moved");
    let first = scratch.file(r"src\first.txt");
    let second = scratch.file(r"src\second.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    fs::rename(&first, out.join("first.txt")).expect("the half that moved");
    // The run was cut in this file, and its source went away since.
    let half = scratch.path(r"src\half.txt");
    mark(&scratch.write(r"out\half.txt", b"ha"));
    let request = Request::Move {
        policy: crate::Policy::default(),
        sources: vec![first, second.clone(), half.clone()],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    save(&scratch, &request, None, system_time());
    let outcome = resume(&scratch);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(rows(&outcome.listed), [failed(&half, ERROR_FILE_NOT_FOUND)]);
    assert!(out.join("second.txt").exists() && !second.exists());

    let gone = scratch.file(r"del\gone.txt");
    let left = scratch.file(r"del\left.txt");
    fs::remove_file(&gone).expect("the half that was deleted");
    save(
        &scratch,
        &Request::Delete {
            sources: vec![gone, left.clone()],
        },
        None,
        system_time(),
    );
    let outcome = resume(&scratch);
    assert_eq!((outcome.listed, outcome.items), (Vec::new(), 2));
    assert!(!left.exists());

    let lost = scratch.file(r"src\lost.txt");
    scratch.file(r"out\lost.txt");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Move {
        policy: crate::Policy::default(),
        sources: vec![lost.clone()],
        destination: Destination::Folder(out),
        left_out: Vec::new(),
    });
    fs::remove_file(&lost).expect("another program deletes it");
    watched.queue.submit(id).expect("prepared");
    assert_eq!(
        rows(&watched.ended(id).listed),
        [failed(&lost, ERROR_FILE_NOT_FOUND)]
    );
}

/// Windows says that a file on an unplugged drive does not exist, as it says
/// of a deleted one. Continue would count it as moved or deleted.
#[test]
fn a_file_on_a_drive_that_is_not_there_is_not_gone() {
    let away = PathBuf::from(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\a.txt");
    let cancel = AtomicBool::new(false);
    let (received, _) = receive(&[away], None, &cancel, None).expect("no destination");
    assert!(received.missing.is_empty());
    assert_eq!(received.failures.len(), 1);
}

/// Windows gives "not found" for a file on a drive that was unplugged during
/// the delete. The file is still there, so it does not count as deleted.
#[test]
fn a_selected_file_whose_drive_went_away_does_not_count_as_deleted() {
    let scratch = Scratch::new("delete-away");
    let cancel = AtomicBool::new(false);
    let (mut received, _) =
        receive(&[scratch.file("a.txt")], None, &cancel, None).expect("received");
    let away = Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\a.txt");
    received.entries[0].path = units(away);
    received.entries[0].verbatim = units(away);
    let deleting = Deleting {
        workers: 1,
        cancel: &cancel,
        closing: &AtomicBool::new(false),
        until: None,
        pause: &Pause::default(),
        progress: &Progress::default(),
        io: &IoThreads::default(),
    };
    let (listed, done) = crate::delete::walk::delete(received.entries, Vec::new(), &deleting);
    assert_eq!(done, Vec::<PathBuf>::new());
    let [entry] = &listed[..] else {
        panic!("one failure: {listed:?}");
    };
    assert_eq!(entry.path, away);
    assert!(matches!(entry.reason, Reason::Failed(_)));
}

/// A file that a program holds stays, and the count of the deleted ones leaves
/// out only that one.
#[test]
fn a_delete_counts_each_file_it_deleted_beside_a_failure() {
    let scratch = Scratch::new("delete-counts");
    let (held, free) = (scratch.file("held.txt"), scratch.file("free.txt"));
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .expect("hold the file");
    let outcome = delete(&[held.clone(), free]);
    drop(holder);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&held, ERROR_SHARING_VIOLATION)]
    );
    assert_eq!(outcome.completed, 1);
}

/// A move on one volume renames: the file keeps its file ID. A folder that
/// merges into one of its name moves its other files and keeps the one that
/// conflicts under the accepted Skip policy.
#[test]
fn a_move_on_one_volume_renames_and_merges() {
    let scratch = Scratch::new("rename");
    let file = scratch.write(r"src\a.txt", b"a");
    let identity = |path: &Path| {
        open_entry(&verbatim(&units(path)), Access::Inspect, Reparse::Open)
            .and_then(|entry| entry.identity())
            .expect("an identity")
    };
    let before = identity(&file);
    let folder = scratch.path(r"src\f");
    scratch.write(r"src\f\clash.txt", b"new");
    scratch.write(r"src\f\only.txt", b"only");
    let out = scratch.path("out");
    scratch.write(r"out\f\clash.txt", b"old");

    let watched = Watched::new(&scratch.saved());
    let outcome = watched.run(
        Request::Move {
            policy: Policy::Skip,
            sources: vec![file, folder.clone()],
            destination: Destination::Folder(out.clone()),
            left_out: Vec::new(),
        },
        None,
    );
    assert_eq!(identity(&out.join("a.txt")), before);
    assert_eq!(rows(&outcome.listed), [skipped(&folder.join("clash.txt"))]);
    assert_eq!(fs::read(out.join(r"f\clash.txt")).expect("kept"), b"old");
    assert_eq!(fs::read(out.join(r"f\only.txt")).expect("moved"), b"only");
    assert!(folder.join("clash.txt").exists() && !folder.join("only.txt").exists());
}

/// A rename that replaces a selected entry before its turn loses it, and the
/// result says that the move is complete.
#[test]
fn a_merging_move_replaces_no_selected_entry() {
    let scratch = Scratch::new("move-merges");
    fs::create_dir(scratch.path("two")).expect("the linked folder");
    junction(&scratch.path("link"), &scratch.path("two"));
    // Two files, the selected entries, the destination, the entry that stays,
    // and where the files are then.
    let cases = [
        (
            [r"one\app\app\x.txt", r"one\app\app\app\x.txt"],
            &[r"one\app\app"][..],
            "one",
            r"one\app\app\app",
            [r"one\app\x.txt", r"one\app\app\app\x.txt"],
        ),
        (
            [r"two\app\app\x.txt", r"two\app\app\app\x.txt"],
            &[r"two\app\app"][..],
            "link",
            r"two\app\app\app",
            [r"two\app\x.txt", r"two\app\app\app\x.txt"],
        ),
        (
            [r"three\a\b\a\x.txt", r"three\a\b\a\b\a\x.txt"],
            &[r"three\a\b\a"][..],
            "three",
            r"three\a\b\a\b\a",
            [r"three\a\x.txt", r"three\a\b\a\b\a\x.txt"],
        ),
        (
            [r"four\x\a.txt", r"four\out\x\a.txt"],
            &[r"four\x", r"four\out\x\a.txt"][..],
            r"four\out",
            r"four\x\a.txt",
            [r"four\x\a.txt", r"four\out\a.txt"],
        ),
    ];
    let watched = Watched::new(&scratch.saved());
    for (files, selected, destination, stays, places) in cases {
        for file in files {
            scratch.write(file, file.as_bytes());
        }
        let outcome = watched.run(
            Request::Move {
                policy: Policy::Replace,
                sources: selected.iter().map(|path| scratch.path(path)).collect(),
                destination: Destination::Folder(scratch.path(destination)),
                left_out: Vec::new(),
            },
            None,
        );
        assert_eq!(
            rows(&outcome.listed),
            [failed(&scratch.path(stays), ERROR_ALREADY_EXISTS)]
        );
        for (file, place) in files.iter().zip(places) {
            let text = fs::read(scratch.path(place)).expect(place);
            assert_eq!(text, file.as_bytes(), "{place}");
        }
    }
}

/// A crash leaves its operation in the saved file, and so does a queue
/// dropped while an operation runs, as at Exit: each is offered as
/// interrupted at the next start. An operation the person cancelled is
/// not, once it ended.
#[test]
fn an_unfinished_operation_is_offered_again() {
    let scratch = Scratch::new("interrupted");
    let request = Request::Delete {
        sources: vec![scratch.path("nothing")],
    };
    save(&scratch, &request, None, system_time());
    let watched = Watched::new(&scratch.saved());
    let operations = watched.queue.operations();
    assert!(matches!(
        &operations[..],
        [operation] if matches!(operation.state, State::Interrupted) && *operation.request == request
    ));
    let id = operations[0].id;
    watched.queue.dismiss(id).expect("interrupted");
    drop(watched);
    assert!(saved::read(&scratch.saved()).interrupted.is_empty());

    // A held source makes the copy retry for 200 ms, while it runs.
    let held = scratch.file(r"src\held.txt");
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .expect("hold the file");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let copy = Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![held],
        destination: Destination::Folder(out),
        left_out: Vec::new(),
    };
    for cancelled in [false, true] {
        let watched = Watched::new(&scratch.saved());
        let (id, _) = watched.prepared(copy.clone());
        watched.queue.submit(id).expect("prepared");
        watched.wait(id, |state| matches!(state, State::Running { .. }));
        if cancelled {
            watched.queue.cancel(id);
        }
        drop(watched);
        let offered = saved::read(&scratch.saved()).interrupted.len();
        assert_eq!(offered, usize::from(!cancelled), "cancelled: {cancelled}");
        let _ = fs::remove_file(scratch.saved());
    }
    drop(handle);
}

/// Delete and late source intake must not turn a cancelled command into
/// another copy, including when Exit immediately follows Cancel all.
#[test]
fn cancel_all_covers_intake_and_delete_cannot_revive_it() {
    let scratch = Scratch::new("cancel-intake");
    let source = scratch.file(r"src\a.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("destination");
    let watched = Watched::new(&scratch.saved());
    let request = Request::Copy {
        policy: crate::Policy::default(),
        sources: Vec::new(),
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    };
    let id = watched.queue.accept(request, SpeedSettings::automatic());
    watched.queue.cancel_all();
    let (deleted, _) = watched.prepared(Request::Delete {
        sources: vec![scratch.file("delete.txt")],
    });
    watched.queue.submit(deleted).expect("prepared delete");
    assert_eq!(watched.ended(deleted).end, End::Complete);
    assert!(!watched.queue.resolve(
        id,
        Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![source],
            destination: Destination::Folder(out.clone()),
            left_out: Vec::new(),
        }
    ));
    watched.queue.fail_intake(id);
    assert_eq!(watched.ended(id).end, End::Cancelled);
    drop(watched);
    assert!(saved::read(&scratch.saved()).interrupted.is_empty());
    assert!(!out.join("a.txt").exists());
}

#[test]
fn policy_is_captured_before_delayed_source_intake() {
    let scratch = Scratch::new("intake-policy");
    let source = scratch.write(r"src\a.txt", b"new source");
    let out = scratch.path("out");
    scratch.write(r"out\a.txt", b"keep this");
    let watched = Watched::new(&scratch.saved());
    let request = |sources, policy| Request::Copy {
        sources,
        destination: Destination::Folder(out.clone()),
        policy,
        left_out: Vec::new(),
    };
    let id = watched.queue.accept(
        request(Vec::new(), Policy::Skip),
        SpeedSettings::automatic(),
    );
    assert!(
        watched
            .queue
            .resolve(id, request(vec![source.clone()], Policy::UpdateChanged))
    );
    watched.wait(id, |state| matches!(state, State::Prepared(_)));
    watched.queue.submit(id).unwrap();
    assert_eq!(rows(&watched.ended(id).listed), [skipped(&source)]);
    assert_eq!(fs::read(out.join("a.txt")).unwrap(), b"keep this");
}

/// Without the saved file a copy still runs. Only a batch rename needs it, for
/// its temporary names.
#[test]
fn an_unwritable_recovery_file_stops_only_a_batch_rename() {
    let scratch = Scratch::new("recovery-write");
    let source = scratch.file(r"src\a.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("destination");
    let watched = Watched::new(&scratch.path(r"missing\operations.json"));
    let (id, _) = watched.prepared(Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![source.clone()],
        destination: Destination::Folder(out.clone()),
        left_out: Vec::new(),
    });
    watched.queue.submit(id).expect("prepared copy");
    assert_eq!(watched.ended(id).end, End::Complete);
    assert_eq!(fs::read(out.join("a.txt")).expect("copied"), b"gozler");

    let (id, _) = watched.prepared(Request::Rename {
        entries: vec![Rename::new(source.clone(), "b.txt".into())],
        in_use: InUse::Fail,
    });
    watched.queue.submit(id).expect("prepared rename");
    assert!(matches!(
        watched.ended(id).end,
        End::Refused(Refusal::RecoveryUnavailable(_))
    ));
    assert!(source.exists());
}

/// A copy into a folder that is itself selected must not keep the other
/// entries from being copied, and what is selected in that folder goes on its
/// own: without a copy or a row, nobody would learn that it is missing.
#[test]
fn a_selected_folder_that_holds_the_destination_is_left_out_alone() {
    let scratch = Scratch::new("holds-destination");
    let holder = scratch.path("holder");
    let inside = scratch.file(r"holder\inside.txt");
    let other = scratch.file("other.txt");
    let out = scratch.path(r"holder\out");
    fs::create_dir(&out).expect("destination");
    let watched = Watched::new(&scratch.saved());
    let outcome = watched.run(
        Request::Copy {
            policy: Policy::default(),
            sources: vec![holder.clone(), inside, other],
            destination: Destination::Folder(out.clone()),
            left_out: Vec::new(),
        },
        None,
    );
    let rows: Vec<_> = (outcome.listed.iter())
        .map(|entry| (entry.path.clone(), entry.reason))
        .collect();
    let refused = Reason::Refused(Refusal::DestinationInsideSource);
    assert_eq!(rows, [(holder, refused)]);
    let mut copied = Vec::new();
    for entry in fs::read_dir(&out).expect("list the destination") {
        copied.push(entry.expect("an entry").file_name());
    }
    copied.sort();
    assert_eq!(copied, ["inside.txt", "other.txt"]);
}

#[test]
fn a_missing_source_does_not_erase_a_successful_copys_count() {
    let scratch = Scratch::new("missing-count");
    let source = scratch.file(r"src\a.txt");
    let missing = scratch.path(r"src\gone.txt");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("destination");
    let watched = Watched::new(&scratch.saved());
    let outcome = watched.run(
        Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![missing.clone(), source],
            destination: Destination::Folder(out.clone()),
            left_out: Vec::new(),
        },
        None,
    );
    assert_eq!(fs::read(out.join("a.txt")).expect("copied"), b"gozler");
    assert_eq!(outcome.completed, 1);
    assert!(!outcome.succeeded);
    assert_eq!(
        rows(&outcome.listed),
        [failed(&missing, ERROR_FILE_NOT_FOUND)]
    );
}

/// Each operation's folder is worked out on a queue thread, by prepare for
/// a new one and when the queue opens for an interrupted one; without it,
/// the window names only how many entries the operation has.
#[test]
fn the_queue_works_out_each_operations_folder() {
    let scratch = Scratch::new("folder");
    let request = Request::Delete {
        sources: vec![scratch.file(r"src\a.txt"), scratch.file(r"src\b\c.txt")],
    };
    let folder = SourcesFolder::Shared(scratch.path("src").to_string_lossy().into_owned());
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(request.clone());
    let operations = watched.queue.operations();
    assert_eq!(operations[0].folder, folder, "prepared");
    watched.queue.cancel(id);
    drop(watched);

    save(&scratch, &request, None, system_time());
    let watched = Watched::new(&scratch.saved());
    loop {
        let operations = watched.queue.operations();
        if operations[0].folder != SourcesFolder::Pending {
            assert_eq!(operations[0].folder, folder, "interrupted");
            break;
        }
        watched
            .wakes
            .recv_timeout(Duration::from_secs(30))
            .expect("the folder is worked out within 30 s");
    }
}

/// Ring settings small enough that a test's files are larger than the
/// buffer and cross its end: blocks of 1 MiB, 4 in flight, and a 16 MiB
/// buffer; between SSDs, the ring from 1 MiB.
pub(super) fn ring_settings() -> SpeedSettings {
    let block = RingBlock::from_bytes(1024 * 1024).expect("in range");
    let in_flight = Count::new(4).expect("in range");
    SpeedSettings {
        large_file_limit: LargeFileLimit::from_mib(1).expect("in range"),
        large_between_ssds: Engine::Ring,
        hard_disk: Engine::Ring,
        ring_ssd: RingSsd { block, in_flight },
        ring_hard_disk: RingHardDisk {
            block,
            in_flight,
            buffer: RingBuffer::from_mib(16).expect("in range"),
        },
        ..SpeedSettings::automatic()
    }
}

fn copy_ring(sources: &[PathBuf], destination: &Path, plan: CopyPlan) -> Copied {
    let fixture = Fixture::default();
    copy_with(
        sources,
        destination,
        &fixture.copying(plan, first_run(None)),
    )
}

/// Bytes that differ at every offset and between files, so a block written
/// to the wrong place or from a reused buffer shows.
fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

/// Writes a sparse file of `size` bytes that holds `data` at each offset
/// and holes elsewhere.
pub(super) fn write_sparse(path: &Path, size: u64, data: &[(u64, Vec<u8>)]) {
    use std::io::{Seek, SeekFrom, Write};
    let open = RingOpen {
        unbuffered: false,
        overlapped: false,
    };
    let entry = create_ring_destination(&units(path), open).expect("create");
    entry.set_sparse(true).expect("mark it sparse");
    entry.set_end_of_file(size).expect("set its size");
    drop(entry);
    let mut file = fs::OpenOptions::new().write(true).open(path).expect("open");
    for (offset, bytes) in data {
        file.seek(SeekFrom::Start(*offset)).expect("seek");
        file.write_all(bytes).expect("write");
    }
}

fn zone(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}:Zone.Identifier", path.display()))
}

/// The files below `root`, relative to it.
fn files_below(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder)).expect("list") {
            let entry = entry.expect("an entry");
            let relative = folder.join(entry.file_name());
            if entry.file_type().expect("a type").is_dir() {
                folders.push(relative);
            } else {
                files.push(relative);
            }
        }
    }
    files.sort();
    files
}

/// The ring, in each profile and disk layout, copies a sparse file with
/// its holes, a file whose size is no whole number of sectors, a file
/// larger than the buffer, an empty file, a file with a `Zone.Identifier`
/// stream, a read-only file, and small files that cross the buffer's end and
/// are more than the ring opens at once, each byte for byte. A defect here
/// writes a wrong byte, reuses a buffer still being written, pads a file, or
/// loses a stream, a hole or an attribute. The test's buffer is four blocks,
/// smaller than the settings allow, which crosses the same end with less
/// disk. The small files go through the hard-disk profile only, because
/// between SSDs the Windows engine copies them.
#[test]
fn the_ring_copies_every_kind_of_file() {
    const MIB: usize = 1024 * 1024;
    const ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    let scratch = Scratch::new("ring");
    let tree = scratch.path("tree");
    let many = scratch.path("many");
    fs::create_dir_all(&tree).expect("a folder");
    let sparse = tree.join("sparse.bin");
    let data = [
        (MIB as u64, pattern(1, 65536)),
        (5 * MIB as u64, pattern(2, 70000)),
    ];
    write_sparse(&sparse, 8 * MIB as u64, &data);
    let allocated = allocated_size(&units(&sparse)).expect("its allocated size");
    assert!(
        allocated < 8 * MIB as u64,
        "the fixture is sparse: {allocated}"
    );
    let odd = scratch.write(r"tree\odd.bin", &pattern(3, MIB + 333));
    fs::write(zone(&odd), ZONE).expect("a stream");
    scratch.write(r"tree\big.bin", &pattern(4, 5 * BLOCK + 4097));
    scratch.write(r"tree\empty.bin", &[]);
    make_read_only(&scratch.write(r"tree\read-only.bin", &pattern(5, MIB)));
    for i in 0..300 {
        let size = 1 + i * 40;
        scratch.write(format!(r"many\{i}.bin"), &pattern(100 + i as u64, size));
    }

    let settings = ring_settings();
    for (class, layout) in [
        (VolumeClass::Ssd, Layout::TwoDisks),
        (VolumeClass::HardDisk, Layout::OneDisk),
        (VolumeClass::HardDisk, Layout::TwoDisks),
    ] {
        let case = format!("{class:?} {layout:?}");
        let mut plan = CopyPlan::new(class, &settings, layout);
        let ring = plan.ring.as_mut().expect("a local pair has a ring");
        ring.block = BLOCK;
        ring.buffer = 4 * BLOCK;
        let out = scratch.path(format!("out-{class:?}-{layout:?}"));
        fs::create_dir(&out).expect("a destination");
        let sources = match class {
            VolumeClass::HardDisk => vec![tree.clone(), many.clone()],
            _ => vec![tree.clone()],
        };
        let copied = copy_ring(&sources, &out, plan);
        assert_eq!(copied.listed, [], "{case}");
        assert_eq!(copied.shortfalls, Shortfalls::default(), "{case}");
        for source in &sources {
            let copy = out.join(source.file_name().expect("a name"));
            let files = files_below(source);
            assert_eq!(files_below(&copy), files, "{case}");
            for file in &files {
                let (from, to) = (fs::read(source.join(file)), fs::read(copy.join(file)));
                let same = from.expect("source") == to.expect("copy");
                assert!(same, "{case}: {file:?}");
            }
        }
        let copy = out.join("tree");
        let to = copy.join("sparse.bin");
        let attributes = fs::metadata(&to).expect("metadata").file_attributes();
        assert!(attributes & 0x200 != 0, "{case}: sparse");
        let kept = allocated_size(&units(&to)).expect("its allocated size");
        assert!(kept < 8 * MIB as u64, "{case}: holes kept, {kept}");
        let stream = fs::read(zone(&copy.join("odd.bin"))).expect("the stream");
        assert_eq!(stream, ZONE, "{case}");
        let read_only = fs::metadata(copy.join("read-only.bin")).expect("copied");
        assert!(read_only.permissions().readonly(), "{case}");
    }
}

/// The ring opens a source without sharing writes, so a file that another
/// program writes is listed with the sharing violation instead of being
/// copied as a mix of old and new bytes.
#[test]
fn the_ring_refuses_a_file_being_written() {
    let scratch = Scratch::new("ring-held");
    let log = scratch.write(r"src\log.txt", b"line");
    let writer = fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .expect("held");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let plan = CopyPlan::new(VolumeClass::HardDisk, &ring_settings(), Layout::TwoDisks);
    let copied = copy_ring(std::slice::from_ref(&log), &out, plan);
    assert_eq!(
        rows(&copied.listed),
        [failed(&log, ERROR_SHARING_VIOLATION)]
    );
    assert_eq!(copied.shortfalls, Shortfalls::default());
    assert!(fs::read_dir(&out).expect("list").next().is_none());
    drop(writer);
}

/// The Copy and Move table's rows that prepare decides (DESIGN.md: Copy and
/// Move): a typed path that is a folder takes the entry in; a missing folder is
/// created with its parents, for one entry or several; any other typed path is
/// the entry's new full path, where a file already there is a conflict and not
/// a folder to enter.
#[test]
fn a_typed_destination_is_a_folder_or_a_new_name() {
    let scratch = Scratch::new("typed");
    let a = scratch.write(r"src\a.txt", b"a");
    let b = scratch.write(r"src\b.txt", b"bb");
    let out = scratch.path("out");
    fs::create_dir(&out).expect("a destination");
    let copy = |sources: &[&PathBuf], destination| Request::Copy {
        policy: crate::Policy::default(),
        sources: sources.iter().map(|&source| source.clone()).collect(),
        destination,
        left_out: Vec::new(),
    };
    let watched = Watched::new(&scratch.saved());
    let outcome = watched.run(copy(&[&a], Destination::Typed(out.clone())), None);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(fs::read(out.join("a.txt")).expect("in the folder"), b"a");

    let deep = scratch.path(r"new\deep");
    let outcome = watched.run(copy(&[&a, &b], Destination::Folder(deep.clone())), None);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(
        fs::read(deep.join("b.txt")).expect("in the new folder"),
        b"bb"
    );

    let renamed = out.join("a-old.txt");
    let outcome = watched.run(copy(&[&a], Destination::Typed(renamed.clone())), None);
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(fs::read(&renamed).expect("under the new name"), b"a");
    let outcome = watched.run(
        copy(&[&b], Destination::Typed(renamed.clone())),
        Some(Policy::UpdateChanged),
    );
    assert_eq!(outcome.end, End::Complete);
    assert_eq!(fs::read(renamed).expect("updated named destination"), b"bb");
}

/// `F6` on the folder `Photos` with `photos` typed renames it in its
/// folder, because the folder that the typed path opens is the entry
/// itself.
#[test]
fn a_move_that_changes_only_the_case_renames() {
    let scratch = Scratch::new("case");
    let photos = scratch.path(r"src\Photos");
    scratch.file(r"src\Photos\a.jpg");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(Request::Move {
        policy: crate::Policy::default(),
        sources: vec![photos],
        destination: Destination::Typed(scratch.path(r"src\photos")),
        left_out: Vec::new(),
    });
    // The window words the queued move from its decided destination.
    let queued = (watched.queue.operations().into_iter())
        .find(|operation| operation.id == id)
        .expect("queued");
    assert!(matches!(
        &*queued.request,
        Request::Move { destination: Destination::Named { name, .. }, .. } if name == "photos"
    ));
    watched.queue.submit(id).expect("prepared");
    assert_eq!(watched.ended(id).end, End::Complete);
    let names: Vec<_> = (fs::read_dir(scratch.path("src")).expect("list"))
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["photos"]);
}

/// Two copies prepared into one missing folder both run: the second finds
/// the folder the first made and writes into it.
#[test]
fn two_copies_into_one_new_folder_both_run() {
    let scratch = Scratch::new("two-new");
    let a = scratch.write(r"src\a.txt", b"a");
    let b = scratch.write(r"src\b.txt", b"b");
    let new = scratch.path(r"out\new");
    let watched = Watched::new(&scratch.saved());
    let copy = |source: &PathBuf| Request::Copy {
        policy: crate::Policy::default(),
        sources: vec![source.clone()],
        destination: Destination::Folder(new.clone()),
        left_out: Vec::new(),
    };
    let (first, _) = watched.prepared(copy(&a));
    let (second, _) = watched.prepared(copy(&b));
    watched.queue.submit(first).expect("prepared");
    watched.queue.submit(second).expect("prepared");
    assert_eq!(watched.ended(first).end, End::Complete);
    assert_eq!(watched.ended(second).end, End::Complete);
    assert_eq!(fs::read(new.join("a.txt")).expect("copied"), b"a");
    assert_eq!(fs::read(new.join("b.txt")).expect("copied"), b"b");
}

/// A destination with no existing folder above it, as on a drive that is
/// gone, is refused before anything is written. A volume GUID that no
/// machine has stands for the drive, because a drive letter may be mapped.
#[test]
fn a_destination_without_a_folder_above_is_refused() {
    let scratch = Scratch::new("no-volume");
    let a = scratch.file(r"src\a.txt");
    let gone = PathBuf::from(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\Backup");
    let watched = Watched::new(&scratch.saved());
    let id = watched.queue.prepare(
        Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![a],
            destination: Destination::Folder(gone),
            left_out: Vec::new(),
        },
        SpeedSettings::automatic(),
    );
    assert_eq!(
        watched.ended(id).end,
        End::Refused(Refusal::DestinationMissing)
    );
}

/// A batch rename of `renames`, each a path in `scratch` and its new name.
fn renaming(scratch: &Scratch, renames: &[(&str, &str)], in_use: InUse) -> Request {
    Request::Rename {
        entries: (renames.iter())
            .map(|(path, name)| Rename::new(scratch.path(path), PathBuf::from(name)))
            .collect(),
        in_use,
    }
}

fn read_text(scratch: &Scratch, name: &str) -> Option<String> {
    fs::read_to_string(scratch.path(name)).ok()
}

fn holds_a_temporary_name(scratch: &Scratch) -> bool {
    (fs::read_dir(scratch.path("")).expect("list the test folder")).any(|entry| {
        entry
            .expect("an entry")
            .file_name()
            .to_string_lossy()
            .starts_with("~gozler")
    })
}

/// A swap and a shift of four rename in one batch without replacing an
/// entry, and leave no temporary name.
#[test]
fn a_batch_rename_swaps_and_shifts_without_replacing() {
    let scratch = Scratch::new("renames");
    for name in ["a", "b", "1", "2", "3", "4"] {
        scratch.write(name, name.as_bytes());
    }
    let renames = [
        ("a", "b"),
        ("b", "a"),
        ("1", "2"),
        ("2", "3"),
        ("3", "4"),
        ("4", "5"),
    ];
    let request = renaming(&scratch, &renames, InUse::Number);
    let outcome = Watched::new(&scratch.saved()).run(request, None);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    assert_eq!(outcome.renamed.len(), 6);
    let names = ["a", "b", "1", "2", "3", "4", "5"];
    let texts = names.map(|name| read_text(&scratch, name));
    let expected = [
        Some("b"),
        Some("a"),
        None,
        Some("1"),
        Some("2"),
        Some("3"),
        Some("4"),
    ];
    assert_eq!(texts, expected.map(|text| text.map(str::to_owned)));
    assert!(!holds_a_temporary_name(&scratch));
}

/// A file inside a folder of the batch is renamed before the folder, and
/// the result names both paths of each entry where the batch left them, so
/// renaming each back undoes the batch, and the entry of the request that
/// each rename belongs to. A new path's missing folders are created.
#[test]
fn a_batch_renames_inside_a_folder_it_renames() {
    let scratch = Scratch::new("renames-folder");
    scratch.write(r"d\x.txt", b"x");
    scratch.write("z.txt", b"z");
    let renames = [
        ("d", "e"),
        (r"d\x.txt", "y.txt"),
        ("z.txt", r"new\sub\z.txt"),
    ];
    let request = renaming(&scratch, &renames, InUse::Number);
    let outcome = Watched::new(&scratch.saved()).run(request, None);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let renamed = |entry: usize, from: &str, to: &str| Renamed {
        entry,
        from: scratch.path(from),
        to: scratch.path(to),
    };
    assert_eq!(
        outcome.renamed,
        [
            renamed(1, r"e\x.txt", r"e\y.txt"),
            renamed(2, "z.txt", r"new\sub\z.txt"),
            renamed(0, "d", "e"),
        ]
    );
    assert_eq!(read_text(&scratch, r"e\y.txt").as_deref(), Some("x"));
    assert_eq!(read_text(&scratch, r"new\sub\z.txt").as_deref(), Some("z"));
}

/// An entry leaves a folder that the same batch then moves. Undo moves the
/// folder back first, and must still put the entry back into it.
#[test]
fn an_undo_puts_an_entry_back_into_a_folder_that_moved_too() {
    let scratch = Scratch::new("renames-undo-folder");
    scratch.write(r"d\a\x", b"x");
    let watched = Watched::new(&scratch.saved());
    let renames = [(r"d\a", r"..\a"), (r"d\a\x", r"..\x")];
    let outcome = watched.run(renaming(&scratch, &renames, InUse::Number), None);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    let moved = |entry: usize, from: &str, to: &str| Renamed {
        entry,
        from: scratch.path(from),
        to: scratch.path(to),
    };
    assert_eq!(
        outcome.renamed,
        [moved(1, r"a\x", r"d\x"), moved(0, r"d\a", "a")]
    );

    let undo = [("a", r"d\a"), (r"d\x", r"..\a\x")];
    let outcome = watched.run(renaming(&scratch, &undo, InUse::Fail), None);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    assert_eq!(read_text(&scratch, r"d\a\x").as_deref(), Some("x"));
    assert!(!scratch.path("a").exists());
}

/// A name that another program takes after prepare is numbered and never
/// replaced; Undo's batch fails such an entry instead, which keeps its name.
#[test]
fn a_name_in_use_is_numbered_or_fails_undo() {
    let scratch = Scratch::new("renames-in-use");
    scratch.write("a", b"a");
    let watched = Watched::new(&scratch.saved());
    let (id, _) = watched.prepared(renaming(&scratch, &[("a", "b")], InUse::Number));
    scratch.write("b", b"theirs");
    watched.queue.submit(id).expect("prepared");
    let outcome = watched.ended(id);
    assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
    assert_eq!(read_text(&scratch, "b").as_deref(), Some("theirs"));
    assert_eq!(read_text(&scratch, "b (2)").as_deref(), Some("a"));

    let undo = renaming(&scratch, &[("b (2)", "b")], InUse::Fail);
    let outcome = watched.run(undo, None);
    let numbered = scratch.path("b (2)");
    assert_eq!(
        rows(&outcome.listed),
        [failed(&numbered, ERROR_ALREADY_EXISTS)]
    );
    assert_eq!(read_text(&scratch, "b (2)").as_deref(), Some("a"));
}

/// A cancel during a swap lets the swap finish, so no entry keeps a
/// temporary name, and takes effect before the next swap.
#[test]
fn a_cancel_inside_a_cycle_finishes_the_cycle() {
    let scratch = Scratch::new("renames-cancel");
    for name in ["a", "b", "c", "d"] {
        scratch.write(name, name.as_bytes());
    }
    let renames = [("a", "b"), ("b", "a"), ("c", "d"), ("d", "c")];
    let Request::Rename { entries, in_use } = renaming(&scratch, &renames, InUse::Number) else {
        unreachable!("a batch rename")
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let settings = SpeedSettings::automatic();
    let preparing = Preparation {
        settings: &settings,
        rule: first_run(None),
        index: &NoIndex,
        cancel: &cancel,
        pause: None,
        retry: None,
        lost: &[],
    };
    let mut ready = crate::renames::windows::prepare(&entries, in_use, &preparing).expect("ready");
    let Some((_, Work::Renames(batch))) = ready.work.pop() else {
        panic!("a batch rename's work")
    };
    // The first report comes after the first swap's second rename.
    let progress = Progress::default();
    let setting = Arc::clone(&cancel);
    *progress.at_first_report.lock().expect("no hook") =
        Some(Box::new(move || setting.store(true, Ordering::Relaxed)));
    let (listed, renamed) =
        crate::renames::windows::run(*batch, &cancel, &Pause::default(), &progress);
    assert_eq!((listed, renamed.len()), (Vec::new(), 2));
    let texts = ["a", "b", "c", "d"].map(|name| read_text(&scratch, name));
    let expected = [Some("b"), Some("a"), Some("c"), Some("d")];
    assert_eq!(texts, expected.map(|text| text.map(str::to_owned)));
    assert!(!holds_a_temporary_name(&scratch));
}

/// After a crash in a swap, with one entry at its temporary name, Continue
/// moves it on to its new name, and Dismiss gives it its old name back.
#[test]
fn continue_and_dismiss_end_a_swap_left_at_a_temporary_name() {
    for dismissing in [false, true] {
        let scratch = Scratch::new("renames-crash");
        let a = scratch.write("a", b"a");
        let b = scratch.write("b", b"b");
        let entry = |path: &Path, name: &str, temporary: Option<&str>| {
            let file = identity(path);
            Rename {
                path: path.to_path_buf(),
                name: PathBuf::from(name),
                found: Some(Found {
                    volume: file.volume_serial,
                    file: file.file_id,
                    temporary: temporary.map(OsString::from),
                }),
            }
        };
        let request = Request::Rename {
            entries: vec![entry(&a, "b", Some("~gozler-1")), entry(&b, "a", None)],
            in_use: InUse::Number,
        };
        fs::rename(&a, scratch.path("~gozler-1")).expect("the crash's temporary name");
        save(&scratch, &request, None, system_time());

        let expected = if dismissing {
            let watched = Watched::new(&scratch.saved());
            let id = watched.queue.operations()[0].id;
            watched.queue.dismiss(id).expect("interrupted");
            assert_eq!(watched.ended(id).listed, Vec::new());
            [Some("a"), Some("b")]
        } else {
            let outcome = resume(&scratch);
            assert_eq!((outcome.end, outcome.listed), (End::Complete, Vec::new()));
            [Some("b"), Some("a")]
        };
        let texts = ["a", "b"].map(|name| read_text(&scratch, name));
        assert_eq!(texts, expected.map(|text| text.map(str::to_owned)));
        assert!(!holds_a_temporary_name(&scratch));
    }
}
