//! Comparison and Mirror validation use relative opens under retained roots.
//! Ordinary copy keeps its existing executor; Mirror separately verifies its
//! required output before it removes any preview-approved entry.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gozler_core::layout::FolderEntry;
use gozler_winfs::{Access, Entry, FileIdentity, Reparse, WinError, open_entry};

use super::{Comparison, ComparisonEntry, SyncAction};
use crate::conflicts::time_there;
use crate::delete::{Disposition, remove};
use crate::fit::{Claim, signed};
use crate::identity::{Identity, PathTrie};
use crate::io_threads::IoThreads;
use crate::listing::{self, BACKSLASH, LISTING_WORDS, join, name_of};
use crate::location::Location;
use crate::names::fold;
use crate::operation::{self, Destination, End, Listed, Pause, Reason, Refusal, Request, Total};
use crate::pool::{Lane, Pool};
use crate::prepare::copy_end;
use crate::receive::{can_be_one, plain, upward, verbatim};
use crate::ring_plan::Layout;
use crate::settings::SpeedSettings;
use crate::totals::Index;
use crate::tree::same_entry;
use crate::volumes::read_volume;
use crate::waits::{Paths, Plan};
use crate::win32::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_OPERATION_ABORTED,
    ERROR_REPARSE_POINT_ENCOUNTERED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_SYSTEM, is_gone, is_name_surrogate,
};

const ERROR_DIRECTORY: u32 = 267;
const ERROR_FILE_INVALID: u32 = 1006;

pub(crate) struct Roots {
    source: Root,
    destination: Root,
    /// Reading both at the same time would make it seek between them.
    on_one_hard_disk: bool,
    /// [`TargetVolume::hour_apart`](crate::copy::TargetVolume::hour_apart),
    /// so the comparison calls unchanged what the run leaves.
    hour_apart: bool,
    mirror: bool,
}

struct Root {
    path: Vec<u16>,
    resolved: Identity,
    identity: FileIdentity,
    entry: Entry,
    /// How many threads list its folders, and delete in it, at once.
    threads: usize,
}

/// What each thread of a comparison, and of Mirror's delete, enters and
/// obeys.
struct Threads<'a> {
    cancel: &'a AtomicBool,
    pause: &'a Pause,
    io: &'a IoThreads,
}

impl Threads<'_> {
    /// Runs `work` on the calling thread, which has entered `pause` and `io`,
    /// and on `count - 1` threads more.
    fn share(&self, count: usize, work: impl Fn() + Sync) {
        if count <= 1 {
            return work();
        }
        std::thread::scope(|scope| {
            let helpers: Vec<_> = (1..count)
                .map(|_| {
                    scope.spawn(|| {
                        let _entered = self.io.enter();
                        let _active = self.pause.enter(self.cancel);
                        work();
                    })
                })
                .collect();
            work();
            // A thread that waits here must not count as one that uses a
            // drive, or the operation could never give its drives up.
            self.pause.idle(self.cancel, || {
                for helper in helpers {
                    helper.join().expect("no helper panics");
                }
            });
        });
    }
}

pub(crate) struct Review {
    pub(crate) comparison: Arc<Comparison>,
    roots: Roots,
    source: Vec<Node>,
    /// [`Listing::unplaced`] of the source, by full path.
    unplaced: BTreeSet<Vec<u16>>,
    extras: Vec<Candidate>,
    total: Total,
    totals: HashMap<Identity, Total>,
    /// What the destination's drive loses: the bytes copied less those of the
    /// files they replace.
    net: i64,
}

struct Node {
    path: Vec<u16>,
    /// A folder, or a link to one.
    folder: bool,
    /// It is compared, copied and deleted as a link, and never entered.
    link: bool,
    contents: Contents,
    /// Zero for a folder and for a link to one.
    size: u64,
    last_write: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Contents {
    Compared,
    /// A folder that Windows could not list and that holds no files of the
    /// person: one of Windows' own, such as `System Volume Information`, which
    /// is hidden and a system folder.
    OfWindows,
    /// Files of the person can be in it that the comparison does not show: a
    /// folder that Windows could not list, or an entry whose name another one
    /// has in other case, which no path tells apart.
    HidesFiles,
}

/// By folded path.
type Tree = BTreeMap<Vec<u16>, Node>;

/// What stands below a root.
#[derive(Default)]
struct Listing {
    tree: Tree,
    /// The paths of the entries that are not in `tree`, because another entry
    /// of their folder has their name in other case.
    unplaced: BTreeSet<Vec<u16>>,
}

/// What the comparison of the two trees gives. The fields are those of
/// [`Review`].
struct Differences {
    entries: Vec<ComparisonEntry>,
    source: Vec<Node>,
    extras: Vec<Candidate>,
    net: i64,
}

struct Candidate {
    node: Node,
    identity: FileIdentity,
    attributes: u32,
}

impl Review {
    pub(crate) fn current(&self) -> Result<(), End> {
        self.roots
            .current()
            .map_err(|_| End::Refused(Refusal::SynchronizationChanged))
    }

    pub(crate) fn deletes(&self) -> bool {
        !self.extras.is_empty()
    }

    /// Whether Mirror would delete everything there because the source is
    /// empty, as the folder is where a drive was mounted.
    pub(crate) fn empties(&self) -> bool {
        self.source.is_empty() && self.deletes()
    }

    pub(crate) fn total(&self) -> Total {
        self.total
    }

    pub(crate) fn paths(&self) -> Paths {
        self.roots.paths()
    }

    /// The source entries that the copy leaves out. A number in their name
    /// would make another file of them at each synchronization, and two folders
    /// that merge would write over each other's files.
    pub(crate) fn unplaced(&self) -> &BTreeSet<Vec<u16>> {
        &self.unplaced
    }

    /// [`Review::unplaced`] for the result. Without a place, because a retry
    /// would write over the entry that has the name.
    pub(crate) fn unplaced_listed(&self) -> Vec<Listed> {
        (self.unplaced.iter())
            .map(|path| Listed::new(plain(path), Reason::Failed(ERROR_ALREADY_EXISTS)))
            .collect()
    }

    /// `None` when the drive loses nothing.
    pub(crate) fn claim(&self) -> Option<Claim> {
        let net = u64::try_from(self.net).ok().filter(|&net| net > 0)?;
        let Root { path, resolved, .. } = &self.roots.destination;
        let shown: Vec<u16> = plain(path).as_os_str().encode_wide().collect();
        Some(Claim {
            volume: resolved.volume().to_vec(),
            drive: Location::new(
                &shown,
                resolved.volume(),
                Vec::new(),
                operation::Access::Write,
            )
            .name,
            folder: path.clone(),
            net,
            gross: self.total.bytes,
        })
    }

    pub(crate) fn copy_request(&self, cancel: &AtomicBool, pause: &Pause) -> Result<Request, End> {
        let mut sources = Vec::new();
        for node in &self.source {
            stopped(cancel, pause).map_err(|_| End::Cancelled)?;
            if !node.path.contains(&BACKSLASH) {
                sources.push(plain(&join(&self.roots.source.path, &node.path)));
            }
        }
        Ok(Request::Copy {
            policy: crate::Policy::UpdateChanged,
            sources,
            destination: Destination::Folder(plain(&self.roots.destination.path)),
            left_out: Vec::new(),
        })
    }

    pub(crate) fn index<'a>(&'a self, pause: &'a Pause) -> impl Index + 'a {
        ComparedTotals {
            totals: &self.totals,
            pause,
        }
    }

    /// Whether the extras may go: every entry of the source stands at the
    /// destination. A file that is missing there can be an extra's data under
    /// a new name, and the extra is then its only copy there. One that
    /// changed since the comparison, or that could not be read, stands there
    /// as an older version, so it keeps no extra.
    pub(crate) fn verify_output(
        &self,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
    ) -> Result<bool, End> {
        let Roots {
            source,
            destination,
            ..
        } = &self.roots;
        let is_there = |node: &Node| match destination.lookup(&node.path, Access::Inspect)? {
            Some(entry) => node.check_kind(&entry).map(|()| true),
            // A temporary file that is gone at the source too is not missed.
            None => Ok(source.lookup(&node.path, Access::Inspect)?.is_none()),
        };
        let verify = || {
            self.roots.current()?;
            // One listing for each folder and not an open for each file, which
            // on a share is a round trip. What it does not show exactly as
            // expected is looked up.
            let threads = Threads { cancel, pause, io };
            let there = enumerate(destination, None, &|| stopped(cancel, pause), &threads)?.tree;
            for node in &self.source {
                stopped(cancel, pause)?;
                // The copy lists such a folder as failed, and no extra below
                // it goes.
                if !node.is_compared() {
                    continue;
                }
                let is_listed = there.get(&fold(&node.path)).is_some_and(|found| {
                    (&found.path, found.folder, found.link) == (&node.path, node.folder, node.link)
                });
                if is_listed {
                    continue;
                }
                match is_there(node) {
                    Ok(true) => {}
                    Err(
                        code @ (ERROR_FILE_INVALID
                        | ERROR_REPARSE_POINT_ENCOUNTERED
                        | ERROR_OPERATION_ABORTED),
                    ) => return Err(code),
                    Ok(false) | Err(_) => return self.roots.current().map(|()| false),
                }
            }
            self.roots.current().map(|()| true)
        };
        match verify() {
            Ok(is_whole) => Ok(is_whole),
            Err(_) if cancel.load(Ordering::Relaxed) => Err(End::Cancelled),
            Err(ERROR_FILE_INVALID | ERROR_REPARSE_POINT_ENCOUNTERED) => {
                Err(End::Refused(Refusal::SynchronizationChanged))
            }
            Err(code) => Err(End::Refused(Refusal::ComparisonFailed(code))),
        }
    }

    pub(crate) fn extras_kept(&self) -> Listed {
        Listed::new(plain(&self.roots.destination.path), Reason::ExtrasKept)
    }

    pub(crate) fn remove_extras(
        &mut self,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
        progress: &crate::operation::Progress,
    ) -> (Vec<Listed>, End) {
        let depth = |candidate: &Candidate| {
            (candidate.node.path.iter())
                .filter(|&&c| c == BACKSLASH)
                .count()
        };
        self.extras
            .sort_unstable_by_key(|candidate| std::cmp::Reverse(depth(candidate)));
        let review = &*self;
        let threads = Threads { cancel, pause, io };
        let disposition = Disposition::default();
        let root_changed = AtomicBool::new(false);
        let mut listed = Vec::new();
        // A folder goes after what stands in it, so the extras of one depth
        // go at once. Each one costs several round trips on a share.
        for level in (review.extras).chunk_by(|one, other| depth(one) == depth(other)) {
            let failed = Mutex::new(Vec::new());
            let next = AtomicUsize::new(0);
            // Each extra is looked up at the source too.
            let count = (review.roots.source.threads).min(review.roots.destination.threads);
            threads.share(count.min(level.len()), || {
                loop {
                    let Some(candidate) = level.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    if stopped(cancel, pause).is_err() || root_changed.load(Ordering::Relaxed) {
                        return;
                    }
                    let path = plain(&join(&review.roots.destination.path, &candidate.node.path));
                    let shown: Vec<u16> = path.as_os_str().encode_wide().collect();
                    progress.start_file(&shown, None, 0);
                    let found_change = Cell::new(false);
                    let result = remove(cancel, &disposition, || {
                        let checked = || {
                            stopped(cancel, pause)?;
                            if review.roots.current().is_err() {
                                // A cancel ends this open too.
                                if !cancel.load(Ordering::Relaxed) {
                                    found_change.set(true);
                                    root_changed.store(true, Ordering::Relaxed);
                                }
                                return Err(ERROR_FILE_INVALID);
                            }
                            if review
                                .roots
                                .source
                                .lookup(&candidate.node.path, Access::Inspect)?
                                .is_some()
                            {
                                return Err(ERROR_FILE_INVALID);
                            }
                            let entry = review
                                .roots
                                .destination
                                .lookup(&candidate.node.path, Access::delete(candidate.attributes))?
                                .ok_or(ERROR_FILE_NOT_FOUND)?;
                            if entry.current_identity().map_err(|e| e.code)? != candidate.identity {
                                return Err(ERROR_FILE_INVALID);
                            }
                            candidate.node.check(&entry)?;
                            Ok(entry)
                        };
                        checked().map_err(|code| WinError {
                            code,
                            context: "Mirror revalidation",
                        })
                    });
                    // The extra that found the change stays, and so does one
                    // whose check a cancel ended. Neither failed.
                    if found_change.get() || (result.is_err() && cancel.load(Ordering::Relaxed)) {
                        return;
                    }
                    progress.add_items(1);
                    if let Err(code) = result {
                        let reason = if code == ERROR_FILE_INVALID
                            || code == ERROR_REPARSE_POINT_ENCOUNTERED
                        {
                            Reason::SynchronizationChanged
                        } else {
                            Reason::Failed(code)
                        };
                        let size = (!candidate.node.folder).then_some(candidate.node.size);
                        let entry = Listed {
                            size,
                            ..Listed::new(path, reason)
                        };
                        progress.list(&mut failed.lock().expect("no helper panics"), entry);
                    }
                }
            });
            let mut failed = failed.into_inner().expect("no helper panics");
            // The threads list them in no order.
            failed.sort_unstable_by(|one, other| one.path.cmp(&other.path));
            listed.append(&mut failed);
            if cancel.load(Ordering::Relaxed) {
                return (listed, End::Cancelled);
            }
            if root_changed.load(Ordering::Relaxed) {
                return (listed, End::Refused(Refusal::SynchronizationChanged));
            }
        }
        (listed, End::Complete)
    }
}

impl Root {
    fn open(path: &Path) -> Result<Self, u32> {
        let path = verbatim(&path.as_os_str().encode_wide().collect::<Vec<_>>());
        let entry = open_entry(&path, Access::List, Reparse::Follow).map_err(|e| e.code)?;
        if entry.attribute_tag().map_err(|e| e.code)?.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(ERROR_DIRECTORY);
        }
        Ok(Self {
            path,
            resolved: Identity::new(entry.final_path().map_err(|e| e.code)?),
            identity: entry.current_identity().map_err(|e| e.code)?,
            entry,
            threads: 1,
        })
    }

    fn current(&self) -> Result<(), u32> {
        let entry = open_entry(&self.path, Access::Inspect, Reparse::Follow).map_err(|e| e.code)?;
        if entry.current_identity().map_err(|e| e.code)? != self.identity {
            return Err(ERROR_FILE_INVALID);
        }
        Ok(())
    }

    /// `None` when `path`, or a folder on the way to it, is not there.
    fn lookup(&self, path: &[u16], access: Access) -> Result<Option<Entry>, u32> {
        let mut folders = path.split(|&c| c == BACKSLASH);
        let name = folders.next_back().expect("a split has at least one part");
        let mut parent = None;
        for folder in folders {
            let Some(entry) = open_folder(parent.as_ref().unwrap_or(&self.entry), folder)? else {
                return Ok(None);
            };
            parent = Some(entry);
        }
        find_child(parent.as_ref().unwrap_or(&self.entry), name, access)
    }

    /// Whether an entry stands at `path` whose name has the same case.
    fn has_name(&self, path: &[u16]) -> bool {
        let entry = self.lookup(path, Access::Inspect).ok().flatten();
        (entry.and_then(|entry| entry.final_path().ok()))
            .is_some_and(|found| name_of(&found) == name_of(path))
    }

    fn listing(&self) -> Result<Entry, u32> {
        let entry = open_entry(&self.path, Access::List, Reparse::Follow).map_err(|e| e.code)?;
        if entry.current_identity().map_err(|e| e.code)? != self.identity {
            return Err(ERROR_FILE_INVALID);
        }
        Ok(entry)
    }
}

impl Roots {
    pub(crate) fn open(
        source_path: &Path,
        destination_path: &Path,
        mirror: bool,
        settings: &SpeedSettings,
    ) -> Result<(Plan, Self), Refusal> {
        let read = || {
            let source = Root::open(source_path)?;
            let destination = Root::open(destination_path)?;
            Ok::<_, u32>((source, destination))
        };
        let (mut source, mut destination) = read().map_err(Refusal::ComparisonFailed)?;
        let mut sources = PathTrie::default();
        sources.insert(&source.resolved);
        let mut destinations = PathTrie::default();
        destinations.insert(&destination.resolved);
        // A share gives a folder a second name, which the paths do not show.
        let is_in = |inner: &Root, outer: &Root| {
            upward(&inner.resolved).any(|(_, identity)| identity == Some(outer.identity))
        };
        if sources.covers(&destination.resolved)
            || destinations.covers(&source.resolved)
            || (can_be_one(&source.resolved, &destination.resolved)
                && (is_in(&destination, &source) || is_in(&source, &destination)))
        {
            return Err(Refusal::SynchronizationRootsOverlap);
        }
        let [from, to] = [&source, &destination].map(|root| read_volume(root.resolved.volume()));
        let on_one_hard_disk =
            from.layout(&to) == Layout::OneDisk && from.class.max(to.class).may_seek();
        let hour_apart = from.local_time != to.local_time;
        // A drive that seeks reads one folder at a time. On the others each
        // open is a wait that several threads share, as in a delete.
        let threads = |seeks| {
            if seeks {
                1
            } else {
                settings.delete_workers.get()
            }
        };
        source.threads = threads(from.class.may_seek());
        destination.threads = threads(to.class.may_seek());
        let end = |path: &Path, root: &Root, storage, access| {
            let path: Vec<u16> = path.as_os_str().encode_wide().collect();
            copy_end(&path, root.resolved.volume(), storage, access)
        };
        let target = end(destination_path, &destination, to, operation::Access::Write);
        let source_end = end(source_path, &source, from, operation::Access::Read);
        Ok((
            Plan::copy(target, Some(source_end)),
            Self {
                source,
                destination,
                on_one_hard_disk,
                hour_apart,
                mirror,
            },
        ))
    }

    /// The comparison uses them as the run does: one that reads a source
    /// which a copy still fills takes the missing files for extras.
    pub(crate) fn paths(&self) -> Paths {
        let mut paths = Paths::default();
        paths.read(&self.source.resolved);
        paths.change(&self.destination.resolved);
        paths
    }

    fn current(&self) -> Result<(), u32> {
        self.source.current()?;
        self.destination.current()
    }

    /// Reads the source's tree and the destination's. An error of one also
    /// ends the reading of the other.
    fn trees(
        &self,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
    ) -> Result<(Listing, Listing), u32> {
        let failure = OnceLock::<u32>::new();
        let proceed = || {
            stopped(cancel, pause)?;
            failure.get().map_or(Ok(()), |&code| Err(code))
        };
        let threads = Threads { cancel, pause, io };
        let read = |root: &Root, destination| {
            enumerate(root, destination, &proceed, &threads).inspect_err(|&code| {
                // The first error is the cause of the other's.
                let _ = failure.set(code);
            })
        };
        let read_source = || read(&self.source, Some(&self.destination));
        if self.on_one_hard_disk {
            return Ok((read_source()?, read(&self.destination, None)?));
        }
        std::thread::scope(|scope| {
            let destination = scope.spawn(|| {
                let _entered = io.enter();
                let _active = pause.enter(cancel);
                read(&self.destination, None)
            });
            let source = read_source();
            // A thread that waits here must not count as one that uses a
            // drive, or the operation could never give its drives up.
            let destination = pause
                .idle(cancel, || destination.join())
                .expect("no reader panics");
            Ok((source?, destination?))
        })
    }

    /// The identity and the attributes of the extra `node`, which must still
    /// be as it was listed.
    fn checked(&self, node: &Node) -> Result<(FileIdentity, u32), u32> {
        let entry =
            (self.destination.lookup(&node.path, Access::Inspect)?).ok_or(ERROR_FILE_NOT_FOUND)?;
        node.check(&entry)?;
        Ok((
            entry.current_identity().map_err(|e| e.code)?,
            entry.attribute_tag().map_err(|e| e.code)?.attributes,
        ))
    }

    /// The calling thread has entered `pause` and `io`.
    pub(crate) fn compare(
        self,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
    ) -> Result<Review, End> {
        let proceed = || stopped(cancel, pause);
        let compare = || {
            self.current()?;
            let (source, destination) = self.trees(cancel, pause, io)?;
            let unplaced: BTreeSet<_> = (source.unplaced.iter())
                .map(|path| join(&self.source.path, path))
                .collect();
            let threads = Threads { cancel, pause, io };
            let differences =
                self.differences([source.tree, destination.tree], &proceed, &threads)?;
            self.current()?;
            let totals = self.totals(&differences.source, &proceed)?;
            Ok::<_, u32>((unplaced, differences, totals))
        };
        let (unplaced, differences, totals) = compare().map_err(|code| {
            if cancel.load(Ordering::Relaxed) {
                End::Cancelled
            } else {
                End::Refused(Refusal::ComparisonFailed(code))
            }
        })?;
        let Differences {
            entries,
            source,
            extras,
            net,
        } = differences;
        let mut total: Total = totals.values().copied().sum();
        total.items += (unplaced.len() + extras.len()) as u64;
        Ok(Review {
            comparison: Arc::new(Comparison::new(entries)),
            roots: self,
            source,
            unplaced,
            extras,
            total,
            totals,
            net,
        })
    }

    fn differences(
        &self,
        [source, destination]: [Tree; 2],
        proceed: &(impl Fn() -> Result<(), u32> + Sync),
        threads: &Threads<'_>,
    ) -> Result<Differences, u32> {
        // An extra can be what such an entry now holds, under its old name,
        // and is then the only copy that can be read.
        let keeps_extras = (source.values()).any(|node| node.contents == Contents::HidesFiles);
        let mut entries = Vec::with_capacity(source.len() + destination.len());
        let mut required = Vec::with_capacity(source.len());
        // The extras that Mirror deletes, each with the place of its entry.
        let mut unchecked = Vec::new();
        let mut net = 0i64;
        // By folded path.
        let mut unreadable = HashSet::new();
        let mut source = source.into_iter().peekable();
        let mut destination = destination.into_iter().peekable();
        loop {
            proceed()?;
            // Both trees come in the order of their folded paths, so the
            // lower of two paths is in its own tree only.
            let order = match (source.peek(), destination.peek()) {
                (None, None) => break,
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some((wanted, _)), Some((present, _))) => wanted.cmp(present),
            };
            if let Some((key, node)) = source.next_if(|_| order.is_le()) {
                let there = (destination.next_if(|_| order.is_eq())).map(|(_, there)| there);
                if !node.is_compared() {
                    unreadable.insert(key);
                }
                let action = node.action(there.as_ref(), self.hour_apart);
                if matches!(action, SyncAction::Add | SyncAction::Replace) {
                    let replaced = there.map_or(0, |there| there.size);
                    net = (net.saturating_add(signed(node.size))).saturating_sub(signed(replaced));
                }
                let path = String::from_utf16_lossy(&node.path);
                entries.push(ComparisonEntry { path, action });
                required.push(node);
                continue;
            }
            let (key, node) = (destination.next())
                .expect("the lower path is the destination's when it is not the source's");
            // The source can hold the same name in a folder that cannot be
            // read.
            let is_hidden = !unreadable.is_empty()
                && (key.iter().enumerate())
                    .any(|(at, &unit)| unit == BACKSLASH && unreadable.contains(&key[..at]));
            let deletes = self.mirror && !keeps_extras && node.is_compared() && !is_hidden;
            let path = String::from_utf16_lossy(&node.path);
            if deletes {
                unchecked.push((entries.len(), node));
            }
            let action = SyncAction::Keep;
            entries.push(ComparisonEntry { path, action });
        }
        // Each extra is opened, which on a share is a round trip, so several
        // are opened at once.
        let checks: Vec<_> = unchecked.iter().map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let failure = OnceLock::<u32>::new();
        threads.share(self.destination.threads.min(unchecked.len()), || {
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let (Some((_, node)), Some(check)) = (unchecked.get(at), checks.get(at)) else {
                    return;
                };
                if failure.get().is_some() || proceed().is_err() {
                    return;
                }
                let checked = self.checked(node);
                // It changed since its folder was listed, unless the
                // destination is what went away.
                if checked.is_err()
                    && let Err(code) = self.current()
                {
                    let _ = failure.set(code);
                    return;
                }
                let _ = check.set(checked);
            }
        });
        if let Some(&code) = failure.get() {
            return Err(code);
        }
        let mut extras = Vec::with_capacity(unchecked.len());
        for ((at, node), check) in unchecked.into_iter().zip(checks) {
            match check.into_inner() {
                Some(Ok((identity, attributes))) => {
                    entries[at].action = SyncAction::Delete;
                    let candidate = Candidate {
                        node,
                        identity,
                        attributes,
                    };
                    extras.push(candidate);
                }
                Some(Err(_)) => {}
                // The comparison stopped before its turn.
                None => return Err(ERROR_OPERATION_ABORTED),
            }
        }
        Ok(Differences {
            entries,
            source: required,
            extras,
            net,
        })
    }

    /// What each entry directly in the source folder covers, by its identity.
    /// `nodes` are all entries of the source.
    fn totals(
        &self,
        nodes: &[Node],
        proceed: &impl Fn() -> Result<(), u32>,
    ) -> Result<HashMap<Identity, Total>, u32> {
        let mut totals = HashMap::<Identity, Total>::new();
        for node in nodes {
            proceed()?;
            let name = node
                .path
                .split(|&c| c == BACKSLASH)
                .next()
                .expect("a relative path has a name");
            let total = totals.entry(self.source.resolved.child(name)).or_default();
            total.items += 1;
            total.bytes += node.size;
        }
        Ok(totals)
    }
}

struct ComparedTotals<'a> {
    totals: &'a HashMap<Identity, Total>,
    pause: &'a Pause,
}

impl Index for ComparedTotals<'_> {
    fn below(&self, folders: &[&Identity], cancel: &Arc<AtomicBool>) -> Vec<Option<Total>> {
        folders
            .iter()
            .map(|folder| {
                self.pause.wait(cancel);
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let total = self.totals.get(folder)?;
                Some(Total {
                    items: total.items - 1,
                    bytes: total.bytes,
                })
            })
            .collect()
    }
}

impl Node {
    /// A folder that the comparison enters.
    fn is_tree(&self) -> bool {
        self.folder && !self.link
    }

    fn is_compared(&self) -> bool {
        self.contents == Contents::Compared
    }

    /// What the synchronization does with this source entry. `there` has its
    /// path at the destination.
    fn action(&self, there: Option<&Self>, hour_apart: bool) -> SyncAction {
        match there {
            Some(there) if self.conflicts(there) => SyncAction::Conflict,
            _ if !self.is_compared() || there.is_some_and(|there| !there.is_compared()) => {
                SyncAction::Unreadable
            }
            None => SyncAction::Add,
            Some(there) if self.matches(there, hour_apart) => SyncAction::Unchanged,
            Some(_) => SyncAction::Replace,
        }
    }

    /// Whether the copy refuses to put this entry in the place of `there`: a
    /// file and a folder never replace each other, and a link replaces only a
    /// link.
    fn conflicts(&self, there: &Self) -> bool {
        self.folder != there.folder
            || self.is_tree() != there.is_tree()
            || (self.link && !there.link)
    }

    fn matches(&self, there: &Self, hour_apart: bool) -> bool {
        let source = (self.size, self.last_write);
        let last_write = time_there(source, (there.size, there.last_write), hour_apart);
        self.is_tree()
            || (self.link == there.link && self.size == there.size && self.last_write == last_write)
    }

    fn check_kind(&self, entry: &Entry) -> Result<(), u32> {
        let tag = entry.attribute_tag().map_err(|e| e.code)?;
        if self.link != is_name_surrogate(tag.reparse_tag)
            || self.folder != (tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
        {
            return Err(ERROR_REPARSE_POINT_ENCOUNTERED);
        }
        Ok(())
    }

    fn check(&self, entry: &Entry) -> Result<(), u32> {
        self.check_kind(entry)?;
        if !self.is_tree() {
            let stat = entry.stat().map_err(|e| e.code)?;
            if stat.size != self.size || stat.last_write != self.last_write {
                return Err(ERROR_FILE_INVALID);
            }
        }
        Ok(())
    }
}

/// The entries of the folder `entry`. `proceed` waits while the operation is
/// paused, and its error ends the reading.
fn children(
    entry: &Entry,
    proceed: &(dyn Fn() -> Result<(), u32> + Sync),
    page: &mut [u64],
) -> Result<Vec<FolderEntry>, u32> {
    let mut children = Vec::new();
    let mut failure = None;
    listing::list(
        entry,
        page,
        || proceed().is_err(),
        |listed| match listed {
            Ok(child) => children.push(child),
            Err(code) => failure = Some(code),
        },
    )?;
    proceed()?;
    match failure {
        Some(code) => Err(code),
        None => Ok(children),
    }
}

/// Opens the entry `name` in `parent` as itself, not what it links to. `None`
/// when it is not there.
fn find_child(parent: &Entry, name: &[u16], access: Access) -> Result<Option<Entry>, u32> {
    match parent.open_child(name, access, Reparse::Open) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if is_gone(error.code) => Ok(None),
        Err(error) => Err(error.code),
    }
}

/// Opens the folder `name` in `parent` to list it, through its filter when it
/// has one. `None` when it is not there. A "not found" of a later step is an
/// error, because Mirror deletes an extra that the source does not have.
fn open_folder(parent: &Entry, name: &[u16]) -> Result<Option<Entry>, u32> {
    let Some(entry) = find_child(parent, name, Access::List)? else {
        return Ok(None);
    };
    let tag = entry.attribute_tag().map_err(|error| error.code)?;
    if tag.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || is_name_surrogate(tag.reparse_tag) {
        return Err(ERROR_REPARSE_POINT_ENCOUNTERED);
    }
    if tag.reparse_tag == 0 {
        return Ok(Some(entry));
    }
    let view = (parent.open_child(name, Access::List, Reparse::Follow)).map_err(|e| e.code)?;
    same_entry(&entry, &view)?;
    Ok(Some(view))
}

/// A folder that waits for a thread to list it.
struct Unlisted {
    /// The folder it stands in.
    parent: Arc<Entry>,
    /// Its folded path.
    key: Vec<u16>,
    node: Node,
    attributes: u32,
}

/// One reading of what stands below a root, which several threads share.
struct Reading<'a> {
    root: &'a Root,
    /// [`enumerate`].
    destination: Option<&'a Root>,
    proceed: &'a (dyn Fn() -> Result<(), u32> + Sync),
    unlisted: Pool<'a, Unlisted>,
}

impl Reading<'_> {
    /// Puts the entries `children` of `folder`, which stands at `path`, into
    /// `found`, and queues those that are folders. Of names that differ only
    /// in case, the first of the listing gets the place in the tree, unless
    /// the destination has another one of them.
    fn place(
        &self,
        folder: &Arc<Entry>,
        path: &[u16],
        children: Vec<FolderEntry>,
        found: &mut Listing,
    ) -> Result<(), u32> {
        let paths: Vec<Vec<u16>> = (children.iter())
            .map(|child| match path {
                [] => child.name.clone(),
                _ => join(path, &child.name),
            })
            .collect();
        let keys: Vec<Vec<u16>> = paths.iter().map(|path| fold(path)).collect();
        let mut holders = HashMap::<&[u16], usize>::with_capacity(keys.len());
        let mut shares_name = vec![false; keys.len()];
        let mut is_unplaced = vec![false; keys.len()];
        for (at, key) in keys.iter().enumerate() {
            let Some(holder) = holders.insert(key, at) else {
                continue;
            };
            // The question to the destination is a round trip.
            (self.proceed)()?;
            let is_there =
                |at: usize| (self.destination).is_some_and(|folder| folder.has_name(&paths[at]));
            let (kept, left_out) = if is_there(holder) || !is_there(at) {
                (holder, at)
            } else {
                (at, holder)
            };
            holders.insert(key, kept);
            shares_name[kept] = true;
            is_unplaced[left_out] = true;
        }
        drop(holders);
        let mut folders = Vec::new();
        for (at, ((child, path), key)) in (children.into_iter().zip(paths).zip(keys)).enumerate() {
            if is_unplaced[at] {
                found.unplaced.insert(path);
                continue;
            }
            let is_folder = child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
            let link = is_name_surrogate(child.reparse_tag.unwrap_or(0));
            let contents = if shares_name[at] {
                Contents::HidesFiles
            } else {
                Contents::Compared
            };
            let node = Node {
                path,
                folder: is_folder,
                link,
                contents,
                size: child.size,
                last_write: child.last_write,
            };
            if is_folder && !link {
                folders.push(Unlisted {
                    parent: Arc::clone(folder),
                    key,
                    node,
                    attributes: child.attributes,
                });
            } else {
                found.tree.insert(key, node);
            }
        }
        // The queue gives the latest first, and a drive that seeks reads the
        // folders fastest in the order of their listing.
        for unlisted in folders.into_iter().rev() {
            self.unlisted.push(unlisted);
        }
        Ok(())
    }

    /// Lists the folder `unlisted` and puts it, and what stands in it, into
    /// `found`.
    fn list(&self, unlisted: Unlisted, page: &mut [u64], found: &mut Listing) -> Result<(), u32> {
        (self.proceed)()?;
        let Unlisted {
            parent,
            key,
            mut node,
            attributes,
        } = unlisted;
        let listed = open_folder(&parent, name_of(&node.path))
            .and_then(|entry| entry.ok_or(ERROR_FILE_NOT_FOUND))
            .and_then(|entry| Ok((children(&entry, self.proceed, page)?, entry)));
        match listed {
            Ok((children, entry)) => self.place(&Arc::new(entry), &node.path, children, found)?,
            // One such folder must not keep all others from being
            // synchronized, unless the drive is what went away.
            Err(_) => {
                (self.proceed)()?;
                self.root.current()?;
                const OF_WINDOWS: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
                if node.contents == Contents::Compared {
                    node.contents = if attributes & OF_WINDOWS == OF_WINDOWS {
                        Contents::OfWindows
                    } else {
                        Contents::HidesFiles
                    };
                }
            }
        }
        found.tree.insert(key, node);
        Ok(())
    }
}

/// Reads what stands below `root`, the folders on as many threads as the
/// root takes. Of names that differ only in case, as a folder that Linux
/// programs made can hold them, one gets the place in the tree: the one that
/// `destination` already has, whose file there another one must not write
/// over, and otherwise the first. `proceed` waits while the operation is
/// paused, and its error ends the reading.
fn enumerate(
    root: &Root,
    destination: Option<&Root>,
    proceed: &(impl Fn() -> Result<(), u32> + Sync),
    threads: &Threads<'_>,
) -> Result<Listing, u32> {
    let failure = OnceLock::<u32>::new();
    let ended = || failure.get().is_some() || threads.cancel.load(Ordering::Relaxed);
    let reading = Reading {
        root,
        destination,
        proceed,
        unlisted: Pool::new(Vec::new(), root.threads, &ended),
    };
    let mut listing = Listing::default();
    let top = Arc::new(root.listing()?);
    let below = children(&top, proceed, &mut vec![0u64; LISTING_WORDS])?;
    reading.place(&top, &[], below, &mut listing)?;
    drop(top);
    let listing = Mutex::new(listing);
    threads.share(root.threads, || {
        let mut page = vec![0u64; LISTING_WORDS];
        let mut found = Listing::default();
        // A thread that waits for a folder uses no drive.
        let next = || (threads.pause).idle(threads.cancel, || reading.unlisted.next(Lane::Workers));
        while let Some(unlisted) = next() {
            if let Err(code) = reading.list(unlisted, &mut page, &mut found) {
                // The first error is the cause of the others.
                let _ = failure.set(code);
            }
            reading.unlisted.finish(Lane::Workers);
        }
        let mut listing = listing.lock().expect("no helper panics");
        listing.tree.append(&mut found.tree);
        listing.unplaced.append(&mut found.unplaced);
    });
    if let Some(&code) = failure.get() {
        return Err(code);
    }
    // A cancel ended the reading before its last folder.
    proceed()?;
    Ok(listing.into_inner().expect("no helper panics"))
}

fn stopped(cancel: &AtomicBool, pause: &Pause) -> Result<(), u32> {
    pause.wait(cancel);
    if cancel.load(Ordering::Relaxed) {
        Err(ERROR_OPERATION_ABORTED)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Scratch, junction};

    #[test]
    fn synchronization_rejects_redirected_output_even_when_both_roots_are_unchanged() {
        let scratch = Scratch::new("sync-redirected-output");
        let source = scratch.write(r"source\a\file.txt", b"source");
        std::fs::create_dir_all(scratch.path(r"destination\a")).expect("destination tree");
        std::fs::create_dir(scratch.path("outside")).expect("outside folder");
        std::fs::copy(source, scratch.path(r"outside\file.txt"))
            .expect("matching file outside the tree");
        let cancel = AtomicBool::new(false);
        let pause = Pause::default();
        let _active = pause.enter(&cancel);
        let settings = SpeedSettings::automatic();
        let [source, destination] = ["source", "destination"].map(|name| scratch.path(name));
        let (_, roots) =
            Roots::open(&source, &destination, true, &settings).expect("disjoint roots");
        let io = IoThreads::default();
        let review = (roots.compare(&cancel, &pause, &io)).expect("complete comparison");
        std::fs::remove_dir(scratch.path(r"destination\a"))
            .expect("replace an intermediate directory");
        junction(&scratch.path(r"destination\a"), &scratch.path("outside"));
        review
            .current()
            .expect("both root identities are unchanged");
        assert_eq!(
            review.verify_output(&cancel, &pause, &io),
            Err(End::Refused(Refusal::SynchronizationChanged))
        );
    }
}
