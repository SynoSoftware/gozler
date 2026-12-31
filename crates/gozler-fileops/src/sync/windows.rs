//! Comparison and Mirror validation use relative opens under retained roots.
//! Ordinary copy keeps its existing executor; Mirror separately verifies its
//! required output before it removes any preview-approved entry.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gozler_core::layout::FolderEntry;
use gozler_core::proto::{TreeFolder, TreeRequest};
use gozler_core::types::Frn;
use gozler_winfs::{
    Access, AttributeTag, Entry, FileIdentity, Reparse, WinError, open_entry, verbatim,
};

use super::{Comparison, ComparisonEntry, SyncAction};
use crate::conflicts::time_there;
use crate::delete::{Disposition, remove};
use crate::fit::{Claim, signed};
use crate::identity::{BACKSLASH, Identity, PathTrie, folder_of, join, name_of, units};
use crate::io_threads::IoThreads;
use crate::listing::{self, LISTING_WORDS, Listings};
use crate::location::Location;
use crate::names::fold;
use crate::operation::{self, Destination, End, Listed, Pause, Reason, Refusal, Request, Total};
use crate::pool::{Lane, Pool};
use crate::prepare::copy_end;
use crate::receive::{can_be_one, plain, upward};
use crate::ring_plan::Layout;
use crate::settings::SpeedSettings;
use crate::totals::{Index, PATIENCE};
use crate::tree::same_entry;
use crate::volumes::{VolumeClass, read_volume};
use crate::waits::{Paths, Plan};
use crate::win32::{
    ERROR_ALREADY_EXISTS, ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_OPERATION_ABORTED,
    ERROR_REPARSE_POINT_ENCOUNTERED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, is_gone, is_name_surrogate,
};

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
    /// For the comparison that follows at once.
    given: Option<Given>,
}

/// Folders that a comparison need not list.
#[derive(Default)]
struct Given {
    source: Known,
    destination: Known,
    /// They are both trees, from the index ([`Roots::ask`]), and not only the
    /// folders that a copy listed ([`Roots::give`]).
    is_whole: bool,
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
        gozler_winfs::threads::scope(|scope| {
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
    /// Whether the copy writes or lists each entry of `source`.
    works: Vec<bool>,
    /// [`Listing::unplaced`] of the source, by full path.
    unplaced: BTreeSet<Vec<u16>>,
    /// [`Review::omitted`].
    omitted: BTreeSet<Vec<u16>>,
    /// [`Review::passed`].
    passed: Total,
    /// In the order of [`deepest_first`], in which they are deleted.
    extras: Vec<Node>,
    /// Mirror would delete entries and leaves them all, because the source
    /// holds something that has no copy there. `extras` is then empty.
    pub(crate) keeps_extras: bool,
    total: Total,
    totals: HashMap<Identity, Total>,
    /// What the destination's drive loses: the bytes copied less those of the
    /// files they replace.
    net: i64,
    /// The bytes copied.
    writes: u64,
}

struct Node {
    path: Vec<u16>,
    /// A folder, or a link to one.
    folder: bool,
    /// It is compared, copied and deleted as a link, and never entered.
    link: bool,
    attributes: u32,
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

/// Each entry after its folded path, in the order of those paths once
/// [`enumerate`] has read them all. No path is there twice.
type Tree = Vec<(Vec<u16>, Node)>;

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
    works: Vec<bool>,
    extras: Vec<Node>,
    keeps_extras: bool,
    net: i64,
    writes: u64,
    /// [`idle`] of the source, by relative path.
    omitted: Vec<Vec<u16>>,
    passed: Total,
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

    /// The entries of the source that the copy never meets, because nothing
    /// in their folder is to copy ([`idle`]), and their bytes. A run passes
    /// them.
    pub(crate) fn passed(&self) -> Total {
        self.passed
    }

    pub(crate) fn paths(&self) -> Paths {
        self.roots.paths()
    }

    /// The source entries that the copy leaves out, by full path. Some have
    /// no place of their own: a number in their name would make another file
    /// of them at each synchronization, and two folders that merge would write
    /// over each other's files. The others hold nothing to copy ([`idle`]).
    pub(crate) fn omitted(&self) -> &BTreeSet<Vec<u16>> {
        &self.omitted
    }

    /// The entries that have no place of their own, for the result. It gives
    /// them no place, because a retry would write over the entry that has the
    /// name.
    pub(crate) fn unplaced_listed(&self) -> Vec<Listed> {
        (self.unplaced.iter())
            .map(|path| Listed::new(plain(path), Reason::Failed(ERROR_ALREADY_EXISTS)))
            .collect()
    }

    /// `None` when the drive loses nothing.
    pub(crate) fn claim(&self) -> Option<Claim> {
        let net = u64::try_from(self.net).ok().filter(|&net| net > 0)?;
        let Root { path, resolved, .. } = &self.roots.destination;
        let shown = units(&plain(path));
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
            writes: self.writes,
            gross: self.total.bytes,
        })
    }

    /// The copy of the entries directly in the source folder that hold
    /// something to copy; `None` when none does.
    pub(crate) fn copy_request(
        &self,
        cancel: &AtomicBool,
        pause: &Pause,
    ) -> Result<Option<Request>, End> {
        let mut sources = Vec::new();
        for node in &self.source {
            stopped(cancel, pause).map_err(|_| End::Cancelled)?;
            if node.path.contains(&BACKSLASH) {
                continue;
            }
            let path = join(&self.roots.source.path, &node.path);
            if !self.omitted.contains(&path) {
                sources.push(plain(&path));
            }
        }
        Ok((!sources.is_empty()).then(|| Request::Copy {
            policy: crate::Policy::UpdateChanged,
            sources,
            destination: Destination::Folder(plain(&self.roots.destination.path)),
            left_out: Vec::new(),
        }))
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
    /// as an older version, so it keeps no extra. The comparison itself saw
    /// the unchanged entries there, so only those that the copy had to write
    /// are looked for.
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
            Some(entry) => node.check_kind(&entry).map(|_| true),
            // A temporary file that is gone at the source too is not missed.
            None => Ok(source.lookup(&node.path, Access::Inspect)?.is_none()),
        };
        // The copy lists a folder that was not compared as failed, and no extra
        // below it goes.
        let written: Vec<&Node> = (self.source.iter().zip(&self.works))
            .filter(|(node, works)| **works && node.is_compared())
            .map(|(node, _)| node)
            .collect();
        if written.is_empty() {
            return Ok(true);
        }
        let verify = || {
            self.roots.current()?;
            let mut folders = HashSet::new();
            for node in &written {
                let mut folder = fold(folder_of(&node.path));
                while !folder.is_empty() && !folders.contains(&folder) {
                    let above = folder_of(&folder).to_vec();
                    folders.insert(std::mem::replace(&mut folder, above));
                }
            }
            // One listing for each folder and not an open for each file, which
            // on a share is a round trip. What it does not show exactly as
            // expected is looked up.
            let threads = Threads { cancel, pause, io };
            let proceed = || stopped(cancel, pause);
            // The index would show what it held some moments ago, and the
            // delete that follows needs what the disk holds.
            let wanted = Wanted {
                root: destination,
                destination: None,
                folders: Some(&folders),
                index: None,
            };
            let there = enumerate(wanted, Known::default(), &proceed, &threads)?.tree;
            for node in written {
                stopped(cancel, pause)?;
                let wanted = fold(&node.path);
                let found = there.binary_search_by(|(path, _)| path.cmp(&wanted));
                let is_listed = found.is_ok_and(|at| {
                    let found = &there[at].1;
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
        &self,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
        progress: &crate::operation::Progress,
    ) -> (Vec<Listed>, End) {
        let Roots {
            source,
            destination,
            ..
        } = &self.roots;
        let threads = Threads { cancel, pause, io };
        let disposition = Disposition::default();
        let ended = || stopped(cancel, pause).is_err();
        let mut listed = Vec::new();
        // The folders that hold an extra that stayed. They stay for it, and
        // the row of that extra says why.
        let holding = Mutex::new(HashSet::<&[u16]>::new());
        // A folder goes after what stands in it, so the extras of one depth
        // go at once. Each one costs several round trips on a share.
        let same_depth = |one: &Node, other: &Node| depth(&one.path) == depth(&other.path);
        for level in self.extras.chunk_by(same_depth) {
            // Once for a depth is enough: each delete goes through the
            // handle of the destination, wherever its path leads by then.
            if !ended() && self.roots.current().is_err() {
                // A cancel ends this open too.
                let end = if cancel.load(Ordering::Relaxed) {
                    End::Cancelled
                } else {
                    End::Refused(Refusal::SynchronizationChanged)
                };
                return (listed, end);
            }
            let failed = Mutex::new(Vec::new());
            let next = AtomicUsize::new(0);
            // The source answers one lookup for each extra, in a folder that
            // is open, so the drive of the destination decides.
            let count = destination.threads;
            let pieces = pieces(level, count);
            threads.share(count.min(pieces.len()), || {
                while let Some(piece) = pieces.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if ended() {
                        return;
                    }
                    let folder = folder_of(&piece[0].path);
                    let folders = (source.find_folder(folder))
                        .and_then(|from| Ok((from, destination.folder(folder)?)));
                    for extra in *piece {
                        if ended() {
                            return;
                        }
                        if extra.is_tree() {
                            let mut holding = holding.lock().expect("no helper panics");
                            if holding.contains(extra.path.as_slice()) {
                                holding.insert(folder);
                                continue;
                            }
                        }
                        let path = plain(&join(&destination.path, &extra.path));
                        let shown = units(&path);
                        progress.start_file(&shown, None, 0);
                        let result = match &folders {
                            Err(code) => Err(*code),
                            // It went with its folder.
                            Ok((_, None)) => Ok(()),
                            Ok((from, Some(to))) => remove(cancel, &disposition, || {
                                stopped(cancel, pause)
                                    .and_then(|()| extra.open_extra(from.as_ref(), to))
                                    .map_err(|code| WinError {
                                        code,
                                        context: "Mirror revalidation",
                                    })
                            })
                            .inspect(|()| progress.add_calls(1)),
                        };
                        // An extra whose check a cancel ended stays, and did
                        // not fail.
                        if result.is_err() && cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        progress.add_items(1);
                        if let Err(code) = result {
                            holding.lock().expect("no helper panics").insert(folder);
                            let reason = if code == ERROR_FILE_INVALID
                                || code == ERROR_REPARSE_POINT_ENCOUNTERED
                            {
                                Reason::SynchronizationChanged
                            } else {
                                Reason::Failed(code)
                            };
                            let size = (!extra.folder).then_some(extra.size);
                            let entry = Listed {
                                size,
                                ..Listed::new(path, reason)
                            };
                            progress.list(&mut failed.lock().expect("no helper panics"), entry);
                        }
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
        }
        (listed, End::Complete)
    }
}

impl Root {
    fn open(path: &Path) -> Result<Self, u32> {
        let path = verbatim(&units(path));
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
        let folder = folder_of(path);
        if folder.is_empty() {
            return find_child(&self.entry, path, access);
        }
        match self.folder(folder)? {
            Some(folder) => find_child(&folder, name_of(path), access),
            None => Ok(None),
        }
    }

    /// Opens the folder at `path` below the root, which is the root's own
    /// folder when `path` is empty. `None` when it, or a folder on the way to
    /// it, is not there.
    fn folder(&self, path: &[u16]) -> Result<Option<Entry>, u32> {
        if path.is_empty() {
            let root = self.entry.reopen(Access::List).map_err(|e| e.code)?;
            return Ok(Some(root));
        }
        let mut names = path.split(|&c| c == BACKSLASH);
        let first = names.next().expect("a split has at least one part");
        let Some(mut reached) = open_folder(&self.entry, first)? else {
            return Ok(None);
        };
        for name in names {
            let Some(entry) = open_folder(&reached, name)? else {
                return Ok(None);
            };
            reached = entry;
        }
        Ok(Some(reached))
    }

    /// Opens the folder at `path` below the root to look for names in it, with
    /// one request however deep it stands. It follows a link on the way, so
    /// nothing may be deleted in it. `None` when it is not there.
    fn find_folder(&self, path: &[u16]) -> Result<Option<Entry>, u32> {
        match (self.entry).open_child(path, Access::Inspect, Reparse::Follow) {
            Ok(entry) => Ok(Some(entry)),
            Err(error) if is_gone(error.code) => Ok(None),
            Err(error) => Err(error.code),
        }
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

    /// The path below this root of the folder at the full path `path`. `None`
    /// for the root itself and for a folder that is not below it.
    fn below<'p>(&self, path: &'p [u16]) -> Option<&'p [u16]> {
        let rest = path.strip_prefix(self.path.as_slice())?;
        // The root of a drive ends with the separator.
        let rest = match self.path.last() {
            Some(&BACKSLASH) => rest,
            _ => rest.strip_prefix(&[BACKSLASH])?,
        };
        (!rest.is_empty()).then_some(rest)
    }

    /// What asks gozlerd for the tree of this root. `None` on a share, which
    /// gozlerd does not index.
    fn tree_request(&self) -> Option<TreeRequest> {
        if !self.resolved.is_local() {
            return None;
        }
        Some(TreeRequest {
            volume: String::from_utf16(self.resolved.volume()).ok()?,
            file_id: Frn(self.identity.file_id),
        })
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
        // open is a wait that several threads share, as in a delete. On a
        // share that wait is a round trip, which needs no processor, so the
        // number is the share's files at once and not the processors.
        let threads = |class: VolumeClass| match class {
            VolumeClass::Share => settings.workers.share.get(),
            class if class.may_seek() => 1,
            _ => settings.delete_workers.get(),
        };
        source.threads = threads(from.class);
        destination.threads = threads(to.class);
        let end = |path: &Path, root: &Root, storage, access| {
            copy_end(&units(path), root.resolved.volume(), storage, access)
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
                given: None,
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

    pub(crate) fn mirrors(&self) -> bool {
        self.mirror
    }

    /// Asks the index for both trees, and returns whether it gives them whole
    /// and begins each within [`PATIENCE`]. The comparison then lists no
    /// folder on the disk but those that the index does not vouch for, and
    /// starts no other thread for the rest.
    pub(crate) fn ask(&mut self, index: &dyn Index) -> bool {
        let ask = |tree: TreeRequest| {
            let until = Some(Instant::now() + PATIENCE);
            let mut known = Known::default();
            let is_whole = index.tree(tree, &Arc::default(), until, &mut |folder| {
                keep(&mut known, folder);
            });
            (is_whole && !known.is_empty()).then_some(known)
        };
        // One tree alone is of no use here, and a large one takes seconds to
        // arrive.
        let trees = (self.source.tree_request()).zip(self.destination.tree_request());
        self.given = trees.and_then(|(source, destination)| {
            Some(Given {
                source: ask(source)?,
                destination: ask(destination)?,
                is_whole: true,
            })
        });
        self.given.is_some()
    }

    /// Takes the folders that the copy of this synchronization listed
    /// ([`Synchronizing::listings`](crate::copy::Synchronizing::listings)), for
    /// the comparison that follows it, which then lists only the others. An
    /// entry can have changed since the copy listed it, and the delete looks
    /// for each extra at the source and at the destination again.
    pub(crate) fn give(&mut self, listings: Listings) {
        let mut given = Given::default();
        for (path, entries) in listings {
            if let Some(below) = self.source.below(&path) {
                given.source.insert(below.to_vec(), entries);
            } else if let Some(below) = self.destination.below(&path) {
                given.destination.insert(below.to_vec(), entries);
            }
        }
        if !given.source.is_empty() || !given.destination.is_empty() {
            self.given = Some(given);
        }
    }

    /// Whether the source holds nothing, as the folder where a drive was
    /// mounted. `true` also when it cannot be read.
    pub(crate) fn has_empty_source(&self, cancel: &AtomicBool) -> bool {
        let proceed = || stopped(cancel, &Pause::default());
        let entries = (self.source.listing())
            .and_then(|top| children(&top, &proceed, &mut vec![0u64; LISTING_WORDS]));
        !matches!(entries, Ok(entries) if !entries.is_empty())
    }

    fn current(&self) -> Result<(), u32> {
        self.source.current()?;
        self.destination.current()
    }

    /// Reads the source's tree and the destination's, of which the index or
    /// the copy gave `given`. An error of one also ends the reading of the
    /// other.
    fn trees(
        &self,
        given: Given,
        index: &dyn Index,
        threads: &Threads<'_>,
    ) -> Result<(Listing, Listing), u32> {
        let Threads { cancel, pause, io } = *threads;
        let failure = OnceLock::<u32>::new();
        let proceed = || {
            stopped(cancel, pause)?;
            failure.get().map_or(Ok(()), |&code| Err(code))
        };
        let Given {
            source: known_source,
            destination: known_destination,
            is_whole,
        } = given;
        let read = |root: &Root, destination, known: Known| {
            let wanted = Wanted {
                root,
                destination,
                folders: None,
                // The folders that the index did not give before are read
                // from the disk, and the index is asked for them meanwhile.
                index: (!is_whole).then_some(index),
            };
            enumerate(wanted, known, &proceed, threads).inspect_err(|&code| {
                // The first error is the cause of the other's.
                let _ = failure.set(code);
            })
        };
        let read_source = || read(&self.source, Some(&self.destination), known_source);
        if self.on_one_hard_disk || is_whole {
            let source = read_source()?;
            return Ok((source, read(&self.destination, None, known_destination)?));
        }
        gozler_winfs::threads::scope(|scope| {
            let destination = scope.spawn(|| {
                let _entered = io.enter();
                let _active = pause.enter(cancel);
                read(&self.destination, None, known_destination)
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

    /// The calling thread has entered `pause` and `io`. `index` spares each
    /// root the listings of the folders that it vouches for.
    pub(crate) fn compare(
        mut self,
        index: &dyn Index,
        cancel: &AtomicBool,
        pause: &Pause,
        io: &IoThreads,
    ) -> Result<Review, End> {
        let proceed = || stopped(cancel, pause);
        if self.given.is_none() {
            self.ask(index);
        }
        let given = self.given.take().unwrap_or_default();
        let compare = || {
            self.current()?;
            let threads = Threads { cancel, pause, io };
            let (source, destination) = self.trees(given, index, &threads)?;
            let unplaced: BTreeSet<_> = (source.unplaced.iter())
                .map(|path| join(&self.source.path, path))
                .collect();
            let differences = self.differences([source.tree, destination.tree], &proceed)?;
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
            works,
            extras,
            keeps_extras,
            net,
            writes,
            omitted,
            passed,
        } = differences;
        let mut total: Total = totals.values().copied().sum();
        total.items += (unplaced.len() + extras.len()) as u64;
        let omitted = (omitted.iter().map(|path| join(&self.source.path, path)))
            .chain(unplaced.iter().cloned())
            .collect();
        Ok(Review {
            comparison: Arc::new(Comparison::new(entries)),
            roots: self,
            source,
            works,
            unplaced,
            omitted,
            passed,
            extras,
            keeps_extras,
            total,
            totals,
            net,
            writes,
        })
    }

    fn differences(
        &self,
        [source, destination]: [Tree; 2],
        proceed: &impl Fn() -> Result<(), u32>,
    ) -> Result<Differences, u32> {
        let hides_files = (source.iter()).any(|(_, node)| node.contents == Contents::HidesFiles);
        let mut entries = Vec::with_capacity(source.len() + destination.len());
        let mut required = Vec::with_capacity(source.len());
        // Whether the copy writes or lists each entry of `required`.
        let mut works = Vec::with_capacity(source.len());
        let mut extras = Vec::new();
        let mut net = 0i64;
        let mut writes = 0u64;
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
                    writes = writes.saturating_add(node.size);
                }
                let path = String::from_utf16_lossy(&node.path);
                entries.push(ComparisonEntry { path, action });
                required.push(node);
                works.push(!matches!(action, SyncAction::Unchanged));
                continue;
            }
            let (key, node) = (destination.next())
                .expect("the lower path is the destination's when it is not the source's");
            // The source can hold the same name in a folder that cannot be
            // read.
            let is_hidden = !unreadable.is_empty()
                && (key.iter().enumerate())
                    .any(|(at, &unit)| unit == BACKSLASH && unreadable.contains(&key[..at]));
            let deletes = self.mirror && node.is_compared() && !is_hidden;
            let path = String::from_utf16_lossy(&node.path);
            let action = if deletes {
                extras.push(node);
                SyncAction::Delete
            } else {
                SyncAction::Keep
            };
            entries.push(ComparisonEntry { path, action });
        }
        // An extra can be what an entry that hides files now holds, under its
        // old name, and is then the only copy that can be read. It can also be
        // the only copy there of what a conflict keeps from being copied, and
        // stand in the folder that conflicts.
        let is_conflict = |entry: &ComparisonEntry| entry.action == SyncAction::Conflict;
        let keeps_extras = !extras.is_empty() && (hides_files || entries.iter().any(is_conflict));
        if keeps_extras {
            extras.clear();
            for entry in &mut entries {
                if entry.action == SyncAction::Delete {
                    entry.action = SyncAction::Keep;
                }
            }
        }
        extras.sort_unstable_by(|one, other| deepest_first(&one.path, &other.path));
        let (omitted, passed) = idle(&required, &works);
        Ok(Differences {
            entries,
            source: required,
            works,
            extras,
            keeps_extras,
            net,
            writes,
            omitted,
            passed,
        })
    }

    /// What each entry directly in the source folder covers, by its identity.
    /// `nodes` are all entries of the source.
    fn totals(
        &self,
        nodes: &[Node],
        proceed: &impl Fn() -> Result<(), u32>,
    ) -> Result<HashMap<Identity, Total>, u32> {
        let mut totals = HashMap::<&[u16], Total>::new();
        for node in nodes {
            proceed()?;
            let name = node
                .path
                .split(|&c| c == BACKSLASH)
                .next()
                .expect("a relative path has a name");
            let total = totals.entry(name).or_default();
            total.items += 1;
            total.bytes += node.size;
        }
        Ok((totals.into_iter())
            .map(|(name, total)| (self.source.resolved.child(name), total))
            .collect())
    }
}

struct ComparedTotals<'a> {
    totals: &'a HashMap<Identity, Total>,
    pause: &'a Pause,
}

impl Index for ComparedTotals<'_> {
    fn below(
        &self,
        folders: &[&Identity],
        cancel: &Arc<AtomicBool>,
        _until: Option<Instant>,
    ) -> Vec<Option<Total>> {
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

    /// Whether an entry with this `tag` is of this node's kind.
    fn check_tag(&self, tag: AttributeTag) -> Result<(), u32> {
        if self.link != is_name_surrogate(tag.reparse_tag)
            || self.folder != (tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
        {
            return Err(ERROR_REPARSE_POINT_ENCOUNTERED);
        }
        Ok(())
    }

    /// `entry` must be of this node's kind.
    fn check_kind(&self, entry: &Entry) -> Result<(), u32> {
        self.check_tag(entry.attribute_tag().map_err(|e| e.code)?)
    }

    /// `entry` must be of this node's kind, and have its size and last write
    /// time. One request answers for all of them, and only a reparse point
    /// costs a second one, for its tag.
    fn check(&self, entry: &Entry) -> Result<(), u32> {
        let (stat, attributes) = entry.stat_attributes().map_err(|e| e.code)?;
        let reparse_tag = if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            0
        } else {
            entry.attribute_tag().map_err(|e| e.code)?.reparse_tag
        };
        self.check_tag(AttributeTag {
            attributes,
            reparse_tag,
        })?;
        if !self.is_tree() && (stat.size != self.size || stat.last_write != self.last_write) {
            return Err(ERROR_FILE_INVALID);
        }
        Ok(())
    }

    /// Opens this extra to delete it. Its folder is `destination`, and
    /// `source` is the folder of that path at the source, when it is there.
    /// The source must still have no entry of the extra's name, and the extra
    /// must still be as it was listed.
    fn open_extra(&self, source: Option<&Entry>, destination: &Entry) -> Result<Entry, u32> {
        let name = name_of(&self.path);
        if let Some(source) = source
            && find_child(source, name, Access::Inspect)?.is_some()
        {
            return Err(ERROR_FILE_INVALID);
        }
        let access = Access::delete(self.attributes);
        let entry = find_child(destination, name, access)?.ok_or(ERROR_FILE_NOT_FOUND)?;
        self.check(&entry)?;
        Ok(entry)
    }
}

/// What the copy need not read of `source`, where `works` says of each entry
/// whether the copy writes or lists it. The paths are those of each folder,
/// and of each entry directly in the source folder, that holds no such entry.
/// The total is that of the entries that the copy so never meets. A file that
/// changes there after the comparison is copied by the next synchronization.
fn idle(source: &[Node], works: &[bool]) -> (Vec<Vec<u16>>, Total) {
    // The entries with work, and every folder on the way to one.
    let mut busy = HashSet::<&[u16]>::new();
    for (node, _) in source.iter().zip(works).filter(|(_, works)| **works) {
        let mut path = node.path.as_slice();
        while !path.is_empty() && busy.insert(path) {
            path = folder_of(path);
        }
    }
    let mut omitted = Vec::new();
    let mut passed = Total::default();
    for node in source {
        if busy.contains(node.path.as_slice()) {
            continue;
        }
        let folder = folder_of(&node.path);
        let is_read = !folder.is_empty() && busy.contains(folder);
        // The copy lists a file of a folder that it reads, and passes it.
        if is_read && !node.is_tree() {
            continue;
        }
        passed.items += 1;
        passed.bytes += node.size;
        // The copy meets no entry below an omitted folder.
        if folder.is_empty() || is_read {
            omitted.push(node.path.clone());
        }
    }
    (omitted, passed)
}

/// How many folders stand between a root and the entry at `path`.
fn depth(path: &[u16]) -> usize {
    path.iter().filter(|&&unit| unit == BACKSLASH).count()
}

/// The order in which Mirror deletes: a folder after all that stands in it,
/// and the entries of one folder one after another.
fn deepest_first(one: &[u16], other: &[u16]) -> std::cmp::Ordering {
    (depth(other).cmp(&depth(one))).then_with(|| one.cmp(other))
}

/// Cuts `extras`, in which the entries of one folder follow each other, into
/// the pieces that one thread each takes. The entries of one folder stay
/// together, so a thread opens their folder once for all of them, which on a
/// share saves each entry the round trips to every folder on the way. When one
/// folder has more entries than the share of one of `threads` threads, they
/// are divided, so a single large folder still uses every thread.
fn pieces(extras: &[Node], threads: usize) -> Vec<&[Node]> {
    let share = extras.len().div_ceil(threads).max(1);
    extras
        .chunk_by(|one, other| folder_of(&one.path) == folder_of(&other.path))
        .flat_map(|folder| folder.chunks(share))
        .collect()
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

/// What [`enumerate`] reads.
#[derive(Clone, Copy)]
struct Wanted<'a> {
    root: &'a Root,
    /// Of names that differ only in case, as a folder that Linux programs made
    /// can hold them, one gets the place in the tree: the one that this root
    /// already has, whose file there another one must not write over, and
    /// otherwise the first.
    destination: Option<&'a Root>,
    /// The folded paths of the folders to enter; `None` enters all.
    folders: Option<&'a HashSet<Vec<u16>>>,
    /// Asked for folders that then need no listing on the disk.
    index: Option<&'a dyn Index>,
}

/// A folder that waits for a thread to list it.
struct Unlisted {
    /// The folder it stands in, when that one was opened to list it.
    parent: Option<Arc<Entry>>,
    /// Its folded path.
    key: Vec<u16>,
    node: Node,
}

/// The entries of folders that the index or the copy gave, by the exact path
/// of the folder below its root.
type Known = HashMap<Vec<u16>, Vec<FolderEntry>>;

/// Puts a folder that the index gave into `known`.
fn keep(known: &mut Known, folder: TreeFolder) {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let path = units(&folder.path);
    let entries = (folder.entries.iter())
        .map(|entry| FolderEntry {
            name: units(&entry.name),
            attributes: entry.attributes,
            size: entry.size,
            last_write: entry.mtime,
            // The comparison reads neither of these dates.
            created: 0,
            changed: 0,
            reparse_tag: None,
            ea_size: None,
        })
        .collect();
    known.insert(path, entries);
}

/// One reading of what stands below a root, which several threads share.
struct Reading<'a> {
    wanted: Wanted<'a>,
    proceed: &'a (dyn Fn() -> Result<(), u32> + Sync),
    unlisted: Pool<'a, Unlisted>,
    /// The folders that the index gave and no thread took yet.
    known: Mutex<Known>,
}

impl Reading<'_> {
    /// Keeps a folder that the index gave until a thread comes to it. One that
    /// was listed on the disk before it came stays here unused.
    fn know(&self, folder: TreeFolder) {
        keep(&mut self.known.lock().expect("no reader panics"), folder);
    }

    /// The entries of the folder at `path`, when the index gave them. `None`
    /// also when two of its names differ only in case, because the first of
    /// them in the listing of the disk gets the place in the tree, and the
    /// index gives them in no order.
    fn take_known(&self, path: &[u16]) -> Option<Vec<FolderEntry>> {
        let entries = (self.known.lock().expect("no reader panics")).remove(path)?;
        let mut names = HashSet::with_capacity(entries.len());
        let are_distinct = entries.iter().all(|entry| names.insert(fold(&entry.name)));
        are_distinct.then_some(entries)
    }

    /// Puts the entries `children` of the folder at `path` into `found`, and
    /// queues those that are folders. `folder` is that folder when it was
    /// opened. Of names that differ only in case, the first of the listing
    /// gets the place in the tree, unless the destination has another one of
    /// them.
    fn place(
        &self,
        folder: Option<&Arc<Entry>>,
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
            let destination = self.wanted.destination;
            let is_there =
                |at: usize| destination.is_some_and(|folder| folder.has_name(&paths[at]));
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
                attributes: child.attributes,
                contents,
                size: child.size,
                last_write: child.last_write,
            };
            let is_wanted = (self.wanted.folders).is_none_or(|folders| folders.contains(&key));
            if node.is_tree() && is_wanted {
                folders.push(Unlisted {
                    parent: folder.cloned(),
                    key,
                    node,
                });
            } else {
                found.tree.push((key, node));
            }
        }
        // The queue gives the latest first, and a drive that seeks reads the
        // folders fastest in the order of their listing.
        for unlisted in folders.into_iter().rev() {
            self.unlisted.push(unlisted);
        }
        Ok(())
    }

    /// Lists the folder `unlisted`, from the index when that gave it, and puts
    /// it, and what stands in it, into `found`. Returns whether it read the
    /// disk.
    fn list(&self, unlisted: Unlisted, page: &mut [u64], found: &mut Listing) -> Result<bool, u32> {
        (self.proceed)()?;
        let Unlisted {
            parent,
            key,
            mut node,
        } = unlisted;
        if let Some(children) = self.take_known(&node.path) {
            self.place(None, &node.path, children, found)?;
            found.tree.push((key, node));
            return Ok(false);
        }
        let opened = match parent {
            Some(parent) => open_folder(&parent, name_of(&node.path)),
            None => self.wanted.root.folder(&node.path),
        };
        let listed = opened
            .and_then(|entry| entry.ok_or(ERROR_FILE_NOT_FOUND))
            .and_then(|entry| Ok((children(&entry, self.proceed, page)?, entry)));
        match listed {
            Ok((children, entry)) => {
                self.place(Some(&Arc::new(entry)), &node.path, children, found)?;
            }
            // One such folder must not keep all others from being
            // synchronized, unless the drive is what went away.
            Err(_) => {
                (self.proceed)()?;
                self.wanted.root.current()?;
                const OF_WINDOWS: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
                if node.contents == Contents::Compared {
                    node.contents = if node.attributes & OF_WINDOWS == OF_WINDOWS {
                        Contents::OfWindows
                    } else {
                        Contents::HidesFiles
                    };
                }
            }
        }
        found.tree.push((key, node));
        Ok(true)
    }
}

/// How long a reading leaves the disk to one thread for the index. gozlerd
/// gives 50,000 entries in less, also on a busy PC.
const INDEX_LIMIT: Duration = Duration::from_millis(500);

/// Reads what stands below the root of `wanted`, on the calling thread and on
/// as many more as the root takes. `proceed` waits while the operation is
/// paused, and its error ends the reading. `known` holds the folders that the
/// index gave before.
///
/// The index is asked for the same folders meanwhile, and a thread that comes
/// to a folder lists it on the disk unless the index gave it by then. The other
/// threads start only for folders that the disk has to give once the index has
/// answered: on a busy PC a new thread waits for the processor longer than a
/// small tree takes, and the reading then waits for that thread to end.
fn enumerate(
    wanted: Wanted<'_>,
    known: Known,
    proceed: &(impl Fn() -> Result<(), u32> + Sync),
    threads: &Threads<'_>,
) -> Result<Listing, u32> {
    let root = wanted.root;
    let failure = OnceLock::<u32>::new();
    let ended = || failure.get().is_some() || threads.cancel.load(Ordering::Relaxed);
    let is_given = !known.is_empty();
    let reading = Reading {
        wanted,
        proceed,
        unlisted: Pool::new(Vec::new(), root.threads, &ended),
        known: Mutex::new(known),
    };
    let mut listing = Listing::default();
    let top = Arc::new(root.listing()?);
    let below = children(&top, proceed, &mut vec![0u64; LISTING_WORDS])?;
    let has_folders = below
        .iter()
        .any(|child| child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0);
    reading.place(Some(&top), &[], below, &mut listing)?;
    drop(top);
    let listing = Mutex::new(listing);
    // Calls `listed` after each folder with whether the disk gave it.
    let read_folders = |listed: &mut dyn FnMut(bool)| {
        let mut page = vec![0u64; LISTING_WORDS];
        let mut found = Listing::default();
        // A thread that waits for a folder uses no drive.
        let next = || (threads.pause).idle(threads.cancel, || reading.unlisted.next(Lane::Workers));
        while let Some(unlisted) = next() {
            match reading.list(unlisted, &mut page, &mut found) {
                Ok(from_disk) => listed(from_disk),
                // The first error is the cause of the others.
                Err(code) => _ = failure.set(code),
            }
            reading.unlisted.finish(Lane::Workers);
        }
        let mut listing = listing.lock().expect("no helper panics");
        listing.tree.append(&mut found.tree);
        listing.unplaced.append(&mut found.unplaced);
    };
    let help = || {
        let _entered = threads.io.enter();
        let _active = threads.pause.enter(threads.cancel);
        read_folders(&mut |_| ());
    };
    let began = Instant::now();
    let has_answered = AtomicBool::new(true);
    let is_read = Arc::new(AtomicBool::new(false));
    gozler_winfs::threads::scope(|scope| {
        if has_folders
            && let Some(index) = wanted.index
            && let Some(request) = root.tree_request()
        {
            has_answered.store(false, Ordering::Relaxed);
            let (reading, has_answered, is_read) = (&reading, &has_answered, &is_read);
            scope.spawn(move || {
                index.tree(request, is_read, None, &mut |folder| reading.know(folder));
                has_answered.store(true, Ordering::Relaxed);
            });
        }
        let mut helpers = Vec::new();
        let mut start_helpers = |from_disk: bool| {
            if from_disk && (has_answered.load(Ordering::Relaxed) || began.elapsed() > INDEX_LIMIT)
            {
                // This thread takes one of them itself.
                let others = reading.unlisted.waiting().saturating_sub(1);
                let wanted = others.min(root.threads - 1);
                while helpers.len() < wanted {
                    helpers.push(scope.spawn(help));
                }
            }
        };
        start_helpers(!is_given);
        read_folders(&mut start_helpers);
        is_read.store(true, Ordering::Relaxed);
        // A thread that waits here must not count as one that uses a drive, or
        // the operation could never give its drives up.
        threads.pause.idle(threads.cancel, || {
            for helper in helpers {
                helper.join().expect("no helper panics");
            }
        });
    });
    if let Some(&code) = failure.get() {
        return Err(code);
    }
    // A cancel ended the reading before its last folder.
    proceed()?;
    let mut listing = listing.into_inner().expect("no helper panics");
    // Once for all threads, because they wait for each other to add what they
    // found.
    (listing.tree).sort_by(|(one, _), (other, _)| one.cmp(other));
    Ok(listing)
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
    use crate::tests::{NoIndex, Scratch, junction};
    use gozler_core::proto::TreeEntry;

    /// The index gives some folders of a tree. A folder that it left out, here
    /// below one that it gave, must still be read, or Mirror would take its
    /// files for extras. And of two names that differ only in case, the
    /// listing of the disk says which one is first.
    #[test]
    fn a_folder_that_the_index_does_not_settle_is_listed_on_the_disk() {
        let scratch = Scratch::new("sync-index");
        scratch.write(r"given\left out\on-disk.txt", b"1");
        scratch.write(r"twice\on-disk.txt", b"1");
        let given = |path: &str, entries: &[(&str, u32)]| TreeFolder {
            path: path.into(),
            entries: (entries.iter())
                .map(|&(name, attributes)| TreeEntry {
                    name: name.into(),
                    attributes,
                    size: 1,
                    mtime: 1,
                })
                .collect(),
        };
        let root = Root::open(&scratch.path("")).expect("the root opens");
        let never = || false;
        let reading = Reading {
            wanted: Wanted {
                root: &root,
                destination: None,
                folders: None,
                index: None,
            },
            proceed: &|| Ok(()),
            unlisted: Pool::new(Vec::new(), 1, &never),
            known: Mutex::default(),
        };
        let below = [("left out", FILE_ATTRIBUTE_DIRECTORY), ("in-index.txt", 0)];
        reading.know(given("given", &below));
        reading.know(given("twice", &[("a.txt", 0), ("A.txt", 0)]));

        let mut page = vec![0u64; LISTING_WORDS];
        let mut found = Listing::default();
        let top = Arc::new(root.listing().expect("the root opens"));
        let entries = children(&top, reading.proceed, &mut page).expect("the root lists");
        (reading.place(Some(&top), &[], entries, &mut found)).expect("the root has its place");
        while let Some(unlisted) = reading.unlisted.next(Lane::Workers) {
            (reading.list(unlisted, &mut page, &mut found)).expect("the folder lists");
            reading.unlisted.finish(Lane::Workers);
        }

        let mut paths: Vec<String> = (found.tree.iter())
            .map(|(_, node)| String::from_utf16_lossy(&node.path))
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "given",
                r"given\in-index.txt",
                r"given\left out",
                r"given\left out\on-disk.txt",
                "twice",
                r"twice\on-disk.txt",
            ]
        );
    }

    #[test]
    fn synchronization_rejects_redirected_output_even_when_both_roots_are_unchanged() {
        let scratch = Scratch::new("sync-redirected-output");
        // The destination lacks the file, so the run has to write it.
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
        let review = (roots.compare(&NoIndex, &cancel, &pause, &io)).expect("complete comparison");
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
