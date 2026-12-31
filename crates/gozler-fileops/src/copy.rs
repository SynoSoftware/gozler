//! Copy with the Windows engine, and a move across volumes, which is a copy
//! that deletes each source when its copy has its final name.
//!
//! The walk streams, as the delete's does and as AngelCOPY's `WalkStream`
//! does: the worker that lists a source folder creates its destination
//! folder, reads that folder's names once, decides each file's final name
//! under that folder's lock, and hands its files on while it still reads the
//! source folder: a [`Package`] of small files as one item and each large
//! file to the lane for large files. Each file is written straight to its final
//! name (D10); an interrupted run leaves its file there, and Continue resumes
//! it in the ring.

mod cut;
mod ring;
mod short;
mod streams;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gozler_core::fold::upper;
use gozler_core::layout::FolderEntry;
use gozler_core::links::{ReparseTarget, parse_reparse_data};
use gozler_winfs::{
    Access, CopyAction, CopyOptions, CopySource, CopyState, Entry, EntryStat, Existing,
    FileIdentity, Reparse, RingOpen, WinError, copy_file, create_symlink, free_space, hold_entry,
    open_entry, open_ring_source, path_attributes, rename, windows_build,
};

use crate::at_once::{Drives, Kept, Pace};
use crate::conflicts::{
    Before, Decision, Policy, Rule, Run, Trace, UNFINISHED, Wanted, decide, listed_name,
};
use crate::delete::{Disposition, remove_once};
use crate::identity::{BACKSLASH, Identity, join, name_of};
use crate::io_threads::IoThreads;
use crate::listing::{FILES_PER_ITEM, LISTING_WORDS, Listings, file_size, is_folder, kind, list};
use crate::location::Reach;
use crate::names::{Holder, Kind, Names, fold, fold_into};
use crate::operation::{End, Left, Listed, Lookup, NoRoom, Pause, Progress, Reason, Shortfalls};
use crate::place::{
    Below, Placed, Placing, Target, clear_protection, place, remove_replaced, replace_with,
};
use crate::pool::{Lane, Pool};
use crate::receive::{Selected, left, plain};
use crate::retry::{Held, is_brief, retry, retry_to_end};
use crate::ring_plan::RingPlan;
use crate::totals::Index;
use crate::tree::Opened;
use crate::volumes::{CopyPlan, Local, SHOWS_SEEKS_FROM, even_piece, seeks};
use crate::waits::Paths;
use crate::win32::{
    COPY_FILE_22H2_BUILD, COPY_FILE_2004_BUILD, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_DISK_FULL, ERROR_ENCRYPTION_FAILED, ERROR_FILE_EXISTS, ERROR_FILE_TOO_LARGE,
    ERROR_HANDLE_DISK_FULL, ERROR_NOT_ENOUGH_MEMORY, ERROR_OPERATION_ABORTED,
    ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SPARSE_FILE, IO_REPARSE_TAG_SYMLINK, MAX_PATH, is_gone, is_name_surrogate,
};
use cut::{BESIDE_FROM, MARK_AFTER, beside, is_cut, is_partial, is_whole};
use ring::Ring;
use short::Short;

/// How one copy runs.
pub(crate) struct Copying<'a> {
    pub(crate) plan: CopyPlan,
    pub(crate) rule: Rule,
    /// A move across volumes: each source is deleted when its copy has its
    /// final name, and each source folder when it is empty.
    pub(crate) moving: bool,
    pub(crate) target: TargetVolume,
    pub(crate) cancel: &'a AtomicBool,
    /// Exit stopped the copy, which also sets `cancel`: a file in progress
    /// then stays for Continue to resume, where the person's cancel deletes
    /// it (D13), also when Exit follows that cancel.
    pub(crate) closing: &'a AtomicBool,
    pub(crate) pause: &'a Pause,
    /// Stops the copy when a location went away. Its files then did not
    /// fail; the queue runs the copy again.
    pub(crate) reach: &'a Reach,
    pub(crate) progress: &'a Progress,
    pub(crate) io: &'a IoThreads,
    /// Where the copy asks for the largest files (see [`Walk::hint`]).
    pub(crate) index: &'a dyn Index,
    /// What is known of `drives`, which the copy adds to.
    pub(crate) kept: &'a Kept,
    pub(crate) drives: &'a Drives,
    /// The destination has room for every file of the operation without the
    /// room of those that they replace, so a Replace can keep the old file
    /// until the new one is whole.
    pub(crate) roomy: bool,
    /// `None` in every copy that is not a synchronization. A synchronization
    /// gives no entry a number, which would make another file of it each time.
    pub(crate) synchronizing: Option<Synchronizing<'a>>,
    pub(crate) local: Local,
}

/// What a synchronization asks of its copy.
#[derive(Clone, Copy)]
pub(crate) struct Synchronizing<'a> {
    /// The source entries, by the path that the walk reads them with, that
    /// the copy leaves out: those that the synchronization lists itself,
    /// because the destination has no name for them, and the folders in which
    /// its comparison found nothing to copy.
    pub(crate) omitted: &'a BTreeSet<Vec<u16>>,
    /// Takes the entries of each source folder that merges into one that was
    /// there, and of each destination folder that the copy merges into and
    /// writes no entry into, by its full path. A Mirror that copies first finds
    /// its extras in them, so it lists none of these folders a second time.
    pub(crate) listings: Option<&'a Mutex<Listings>>,
}

/// How long gozlerd may take to name the largest files below one selected
/// folder, which is one search. Its index holds every size, so an answer
/// takes milliseconds; a longer wait is a defect, which the result reports
/// ([`Lookup::Slow`]).
const LOOKUP_LIMIT: Duration = Duration::from_millis(250);

/// From this size Windows reserves a file's space before it writes the file. A
/// smaller one is faster without that step. On a share every file keeps it,
/// because a full server could otherwise refuse the bytes after the copy has
/// ended well.
const RESERVED_FROM: u64 = 1024 * 1024;

/// What the destination volume can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TargetVolume {
    /// `CopyFile2` keeps sparse files sparse: Windows build 22621 or later,
    /// and a destination that supports sparse files.
    pub(crate) sparse_copy: bool,
    /// The destination supports sparse files, which the ring keeps sparse
    /// on any Windows.
    pub(crate) sparse_files: bool,
    /// A FAT or exFAT file system.
    pub(crate) fat: bool,
    /// The most bytes a file holds there ([`crate::volumes::max_file_size`]).
    pub(crate) max_file: Option<u64>,
    /// The volume holds reparse points, so a copied link can exist there.
    pub(crate) links: bool,
    /// The volume can encrypt a file, which `CopyFile2` does to the copy of
    /// an encrypted one, or fails.
    pub(crate) encrypts: bool,
    /// The volume keeps alternate data streams. Where it keeps none, Windows
    /// copies a file without them, and a whole copy has only the file's
    /// bytes.
    pub(crate) streams: bool,
    /// The volume's cluster size, within one volume that can clone blocks,
    /// where the ring clones (D20).
    pub(crate) clone_cluster: Option<u32>,
    /// Only one of this volume and the source's keeps local time
    /// ([`crate::volumes::Volume::local_time`]), so a clock change puts their
    /// times an hour apart, and the rules take such a time for the same
    /// time. Prepare sets it for each source volume.
    pub(crate) hour_apart: bool,
}

impl TargetVolume {
    /// Why the volume cannot hold an entry, so the copy lists the entry at
    /// once instead of writing most of a file that then fails, or a folder
    /// that stays empty. `None` when it can.
    fn refuses(&self, size: u64, attributes: u32, reparse_tag: u32) -> Option<Reason> {
        if is_name_surrogate(reparse_tag) {
            (!self.links).then_some(Reason::LinkUnsupported)
        } else if attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 && !self.encrypts {
            Some(Reason::Failed(ERROR_ENCRYPTION_FAILED))
        } else {
            (self.max_file.is_some_and(|limit| size > limit))
                .then_some(Reason::Failed(ERROR_FILE_TOO_LARGE))
        }
    }
}

pub(crate) struct Copied {
    /// In the order they happened.
    pub(crate) listed: Vec<Listed>,
    /// The selected entries that it did not complete and does not list,
    /// because `end` or a location that went away stopped it. One that ended
    /// as the copy stopped can be among them; a later copy finds it done.
    pub(crate) left: Vec<Left>,
    /// The files of a retry that ended, whatever became of them: what failed
    /// in them is listed. A file that failed before its copy began can be
    /// only listed.
    pub(crate) reached: Vec<PathBuf>,
    /// How the copy ended, unless it did all it could or a cancel or a lost
    /// location stopped it, which the caller sees.
    pub(crate) end: Option<End>,
    pub(crate) shortfalls: Shortfalls,
    /// A folder that it merged into can hold an entry that the source folder
    /// lacks. A folder that it could not read does not count.
    pub(crate) met_extras: bool,
}

/// A selected entry, where it goes in the destination, and whether it is
/// copied into its own folder under its own name.
pub(crate) struct Source {
    pub(crate) selected: Selected,
    /// Its own name, or the one of its [`crate::Place`].
    pub(crate) name: Vec<u16>,
    pub(crate) below: Arc<Below>,
    pub(crate) own_folder: bool,
    /// Another selected entry has its name ([`Wanted::shared`]).
    pub(crate) shared: bool,
    /// [`Wanted::before`].
    pub(crate) before: Option<Before>,
}

impl Source {
    pub(crate) fn left(&self) -> Left {
        self.left_as(&self.name)
    }

    /// [`Source::left`] for an entry that got `name`.
    fn left_as(&self, name: &[u16]) -> Left {
        let selected = &self.selected;
        left(&self.below.folder, &selected.path, name, selected.size())
    }

    /// Whether it is a folder that gets no name: its entries go into the
    /// destination folder itself. A synchronization into the root of a drive
    /// or a share is copied so, because a root stands in no folder under a
    /// name.
    pub(crate) fn is_unnamed(&self) -> bool {
        self.name.is_empty()
    }

    /// Adds the files that its copy into `destination` uses to `paths`, or its
    /// move when it is `moving`.
    pub(crate) fn uses(&self, moving: bool, destination: &Identity, paths: &mut Paths) {
        let into =
            (self.below.names.iter()).fold(destination.clone(), |into, name| into.child(name));
        let numbered = self.shared || (self.own_folder && !moving);
        // Without a name it writes into all of the folder, as with a number.
        let name = (!numbered && !self.is_unnamed()).then_some(&self.name[..]);
        paths.transfer(&self.selected.identity, moving, &into, name);
    }
}

/// Copies `sources` into `destination`, whose names it holds.
pub(crate) fn copy(
    sources: Vec<Source>,
    destination: Arc<Target>,
    copying: &Copying<'_>,
) -> Copied {
    let roots: Vec<Root> = (sources.iter())
        .filter(|source| {
            is_folder(
                source.selected.tag.attributes,
                source.selected.tag.reparse_tag,
            )
        })
        .map(|source| Root {
            identity: source.selected.identity.clone(),
            verbatim: source.selected.verbatim.clone(),
        })
        .collect();
    let mut volumes: HashMap<Vec<u16>, Arc<Disposition>> = HashMap::new();
    let items = (sources.iter().enumerate())
        .map(|(index, source)| {
            let disposition = volumes
                .entry(source.selected.identity.volume().to_vec())
                .or_default()
                .clone();
            Work::Selected(index, Arc::clone(&destination), disposition)
        })
        .collect();
    let full = OnceLock::new();
    let stopped = || copying.cancel.load(Ordering::Relaxed) || copying.reach.is_lost();
    // The buffer exists only while the copy runs, and only when the ring has
    // files to copy, so a first run that the settings give the Windows
    // engine allocates nothing.
    let resumes = !matches!(copying.rule.run, Run::First { .. })
        || (sources.iter().filter_map(|source| source.before))
            .any(|before| before.unfinished.is_some());
    let ring_plan = (copying.plan.ring).filter(|plan| plan.from.is_some() || resumes);
    let ring = ring_plan.and_then(Ring::new);
    let (ring, io) = match ring {
        Some((ring, io)) => (Some(ring), Some(io)),
        None => (None, None),
    };
    let pace = Pace::new(copying.kept, copying.drives, copying.plan);
    let walk = Walk {
        copying,
        sources: &sources,
        reached: sources.iter().map(|_| AtomicBool::new(false)).collect(),
        short: sources.iter().map(|_| AtomicBool::new(false)).collect(),
        numbered: Mutex::default(),
        full: &full,
        too_large: AtomicU64::new(u64::MAX),
        listed: Mutex::default(),
        pool: Pool::new(items, pace.first(Lane::Workers), &stopped)
            .with_large_alone(copying.plan.large_alone),
        pace: &pace,
        destination: Disposition::default(),
        io_desired_size: (copying.plan.piece).filter(|_| windows_build() >= COPY_FILE_22H2_BUILD),
        ring_plan,
        ring,
        to_windows: AtomicU64::new(0),
        clones_refused: AtomicU64::new(0),
        hints: OnceLock::new(),
        lookup: Mutex::new(None),
        met_extras: AtomicBool::new(false),
        tested: OnceLock::new(),
        refuses_short: AtomicBool::new(false),
    };
    walk.pool.set_at_once(Lane::Large, pace.first(Lane::Large));
    // So the large lane has work from the start, and does not end the copy
    // alone with a file that waited behind the selected folders.
    walk.pool.promote(|work| {
        matches!(work, Work::Selected(index, ..)
            if sources[*index].selected.size().is_some_and(|size| walk.is_large(size)))
    });
    // Hints find large files early to run beside the small ones.
    let hinting = !copying.plan.large_alone && !roots.is_empty();
    let lookup_over = Arc::new(AtomicBool::new(false));
    // A plan that the copy tests can give the large lane more files later.
    let plan = copying.plan;
    let tested = plan.untested.map(|untested| plan.tested(untested));
    let large_threads = tested.map_or(plan.large_lane, |tested| {
        tested.large_lane.max(plan.large_lane)
    });
    gozler_winfs::threads::scope(|scope| {
        let mut walking: Vec<_> = (0..large_threads)
            .map(|_| scope.spawn(|| walk.work(Lane::Large)))
            .collect();
        if hinting {
            scope.spawn(|| walk.hint(&roots, copying.plan.large_from, &lookup_over));
        }
        let mut ringing = Vec::new();
        if let (Some(ring), Some(io)) = (&walk.ring, io) {
            ringing.push(scope.spawn(|| ring.run(&walk, io)));
            for _ in 0..ring.plan.openers {
                ringing.push(scope.spawn(|| ring.open_and_close(&walk)));
            }
        }
        // Their number can rise while the copy runs.
        let mut workers = 0;
        while walk.pool.wants_worker(workers) {
            walking.push(scope.spawn(|| walk.work(Lane::Workers)));
            workers += 1;
        }
        for walker in walking {
            walker.join().expect("no worker panics");
        }
        if let Some(ring) = &walk.ring {
            // The walk hands the ring nothing more.
            ring.close_input();
        }
        for thread in ringing {
            thread.join().expect("no worker panics");
        }
        // The copy needs no more hints.
        lookup_over.store(true, Ordering::Relaxed);
    });
    let _active = copying.pause.enter(copying.cancel);
    let mut listed = walk.listed.into_inner().expect("no worker panics");
    let ended: Vec<bool> = (walk.reached.iter().zip(&walk.short))
        .map(|(reached, short)| reached.load(Ordering::Relaxed) && !short.load(Ordering::Relaxed))
        .collect();
    let reached = (sources.iter().zip(&ended))
        .filter(|(source, ended)| source.before.is_some() && **ended)
        .map(|(source, _)| source.left().path)
        .collect();
    // After a cancel only the entries that had no room are told: the person
    // chose the rest.
    let cancelled = copying.cancel.load(Ordering::Relaxed);
    let mut left = if full.get().is_some() || copying.reach.is_lost() {
        let known: HashSet<&Path> = listed.iter().map(|entry| entry.path.as_path()).collect();
        let numbered = walk.numbered.into_inner().expect("no worker panics");
        (sources.iter().zip(&ended).enumerate())
            .filter(|(index, (_, ended))| {
                !**ended && (!cancelled || walk.short[*index].load(Ordering::Relaxed))
            })
            .map(|(index, (source, _))| match numbered.get(&index) {
                Some(name) => source.left_as(name),
                None => source.left(),
            })
            .filter(|entry| !known.contains(entry.path.as_path()))
            .collect()
    } else {
        Vec::new()
    };
    if cancelled {
        for entry in left.drain(..) {
            let failed = entry.listed(Reason::NoSpace);
            copying.progress.list(&mut listed, failed);
        }
    }
    Copied {
        listed,
        left,
        reached,
        // Read when every file the copy gave up is deleted.
        end: full.get().filter(|_| !cancelled).map(|no_room| {
            End::DiskFull(NoRoom {
                free: free_space(&destination.verbatim).ok(),
                ..no_room.clone()
            })
        }),
        shortfalls: Shortfalls {
            to_windows: walk.to_windows.into_inner(),
            clones_refused: walk.clones_refused.into_inner(),
            lookup: walk.lookup.into_inner().expect("no worker panics"),
        },
        met_extras: walk.met_extras.into_inner(),
    }
}

/// A selected folder, which gozlerd is asked about.
struct Root {
    identity: Identity,
    /// With the `\\?\` or `\\?\UNC\` prefix, as its walk opens it.
    verbatim: Vec<u16>,
}

/// The source folders on the way to the largest files, by the paths that the
/// walk opens them with. The walk lists them before its other folders, so
/// the large lane has a file to copy whenever one is left.
struct Hints(HashSet<Vec<u16>>);

impl Hints {
    /// `largest` holds, for each of `roots`, the paths below it of its
    /// largest files ([`Index::largest`]).
    fn of(roots: &[Root], largest: &[Vec<Vec<u16>>]) -> Hints {
        let mut folders = HashSet::new();
        for (root, files) in roots.iter().zip(largest) {
            for file in files {
                let mut folder = root.verbatim.clone();
                folders.insert(Hints::key(&folder));
                let mut parts = file.split(|&unit| unit == BACKSLASH).peekable();
                // The last part is the file's own name.
                while let Some(part) = parts.next() {
                    if parts.peek().is_none() {
                        break;
                    }
                    folder = join(&folder, part);
                    folders.insert(Hints::key(&folder));
                }
            }
        }
        Hints(folders)
    }

    fn key(verbatim: &[u16]) -> Vec<u16> {
        let mut key = Vec::new();
        Hints::key_into(verbatim, &mut key);
        key
    }

    /// [`Hints::key`] into `key`, a buffer that the caller reuses for many
    /// folders.
    fn key_into(verbatim: &[u16], key: &mut Vec<u16>) {
        let end = verbatim.iter().rposition(|&unit| unit != BACKSLASH);
        fold_into(&verbatim[..end.map_or(0, |last| last + 1)], key);
    }

    fn contains(&self, verbatim: &[u16], key: &mut Vec<u16>) -> bool {
        Hints::key_into(verbatim, key);
        self.0.contains(key.as_slice())
    }

    /// [`Hints::contains`] for the folder `name` of the folder `verbatim`,
    /// with no path made for it.
    fn contains_below(&self, verbatim: &[u16], name: &[u16], key: &mut Vec<u16>) -> bool {
        Hints::key_into(verbatim, key);
        key.push(BACKSLASH);
        key.extend(name.iter().map(|&unit| upper(unit)));
        self.0.contains(key.as_slice())
    }
}

/// A source folder in flight, with the destination folder it copies into.
struct Walking {
    verbatim: Vec<u16>,
    target: Arc<Target>,
    /// The destination folder that holds `target`, or `target` itself for a
    /// selected folder that got no name ([`Source::is_unnamed`]).
    within: Arc<Target>,
    /// The index of the selected folder that it is, or is in.
    selected: usize,
    /// The selected folder it is in shares its name ([`Wanted::shared`]).
    shared: bool,
    /// [`Wanted::before`], of the selected folder.
    before: Option<Before>,
}

impl Walking {
    /// The source folder at `path`, as the window gave it, with the place it
    /// got.
    fn left(&self, path: &[u16]) -> Left {
        let name: &[u16] = if Arc::ptr_eq(&self.within, &self.target) {
            &[]
        } else {
            name_of(&self.target.verbatim)
        };
        (self.within).left(path, name, None)
    }
}

type Folder = crate::tree::Folder<Walking>;

/// A source entry that wants a name in the destination folder `target`.
struct Incoming<'a> {
    target: &'a Arc<Target>,
    /// As the window gave it, for the result.
    path: Vec<u16>,
    /// With the `\\?\` or `\\?\UNC\` prefix.
    from: Vec<u16>,
    /// Its source folder; `None` for a selected entry.
    folder: Option<&'a Folder>,
    /// How its source volume deletes, for a move.
    disposition: &'a Arc<Disposition>,
    /// [`Wanted::own_folder`].
    own_folder: bool,
    /// [`Wanted::shared`].
    shared: bool,
    /// [`Wanted::before`].
    before: Option<Before>,
}

impl<'a> Incoming<'a> {
    fn selected(
        source: &Source,
        target: &'a Arc<Target>,
        disposition: &'a Arc<Disposition>,
    ) -> Incoming<'a> {
        Incoming {
            target,
            path: source.selected.path.clone(),
            from: source.selected.verbatim.clone(),
            folder: None,
            disposition,
            own_folder: source.own_folder,
            shared: source.shared,
            before: source.before,
        }
    }

    /// The entry `name` of the source folder `folder`.
    fn below(folder: &'a Folder, name: &[u16]) -> Incoming<'a> {
        Incoming {
            target: &folder.walk.target,
            path: join(&folder.path, name),
            from: join(&folder.walk.verbatim, name),
            folder: Some(folder),
            disposition: &folder.disposition,
            own_folder: false,
            shared: folder.walk.shared,
            before: folder.walk.before,
        }
    }
}

enum Work {
    /// The selected entry of this index.
    Selected(usize, Arc<Target>, Arc<Disposition>),
    List(Arc<Folder>),
    /// A folder as the listing of its parent gave it, to open, to create or
    /// merge at the destination, and to list.
    Subfolder(Arc<Folder>, FolderEntry),
    Files(Arc<Folder>, Vec<File>),
    /// A file for the lane beside the workers, with its source folder; `None`
    /// for a selected file.
    Large(Option<Arc<Folder>>, File),
    /// A file of either lane that another program refused.
    Held(Option<Arc<Folder>>, File, Held),
}

/// How [`Walk::copy_file`] ended.
enum Ended {
    Copied,
    /// Without a copy: listed, or nothing was to copy.
    Passed,
    /// Another program refused it before anything at the destination changed,
    /// so the whole file is to be tried again.
    Held(Held),
}

/// A package of files is full at this many bytes, so the files of a folder of
/// photos go to all workers and not to one.
const BYTES_PER_ITEM: u64 = 8 * 1024 * 1024;

/// The files of one folder that one worker copies, one after the other.
struct Package<T> {
    files: Vec<T>,
    bytes: u64,
}

impl<T> Package<T> {
    fn new() -> Self {
        Package {
            files: Vec::new(),
            bytes: 0,
        }
    }

    /// Adds a file of `size` bytes. Returns the package's files when it is
    /// full, and starts the next package.
    fn add(&mut self, file: T, size: u64) -> Option<Vec<T>> {
        self.files.push(file);
        self.bytes = self.bytes.saturating_add(size);
        let full = self.files.len() == FILES_PER_ITEM || self.bytes >= BYTES_PER_ITEM;
        full.then(|| std::mem::replace(self, Package::new()).files)
    }
}

/// A file or a link whose final name is decided.
#[derive(Clone)]
struct File {
    /// Its name in its source folder.
    name: Vec<u16>,
    /// As the window gave it, for the result.
    path: Vec<u16>,
    /// With the `\\?\` or `\\?\UNC\` prefix.
    from: Vec<u16>,
    target: Arc<Target>,
    final_name: Vec<u16>,
    write: Write,
    size: u64,
    last_write: i64,
    attributes: u32,
    reparse_tag: u32,
    /// [`FolderEntry::ea_size`].
    ea_size: Option<u32>,
    /// [`Wanted::shared`].
    shared: bool,
    /// [`Rule::choice`], for the name in its row.
    choice: Option<Policy>,
    /// Its index when the person selected the file itself.
    selected: Option<usize>,
    /// How its source volume deletes, for a move.
    disposition: Arc<Disposition>,
}

/// What a copy finds at a file's final name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    /// Nothing: the copy creates the file.
    New,
    /// The person's file, which the copy writes over or deletes first
    /// ([`Attempt::copy_to`]).
    Replace,
    /// The person's file, which stays until the copy at `name`, [`beside`] it,
    /// is whole; `begun` when an interrupted run left that copy.
    ReplaceBeside { name: Vec<u16>, begun: bool },
    /// The file an interrupted run was writing, which the copy resumes.
    Resume,
    /// A file with the source's size and time, which a move that runs again
    /// only reads ([`Walk::finish_arrived`]). `is_own` when the interrupted run
    /// can have written it ([`Trace::Whole`]), so that it is resumed when it
    /// is not whole ([`Walk::finish_own`]).
    Arrived { is_own: bool },
}

/// A copy that is whole.
struct Made {
    /// Its path at the destination, with the prefix.
    path: Vec<u16>,
    /// Whether a file of the person's can have stood there, which the copy,
    /// or the interrupted run that it resumes, wrote over.
    replaced: bool,
    /// The bytes that the progress counts for it, which the source can have
    /// had more or fewer of when its folder was listed.
    size: u64,
    /// Whether [`Progress::start_file`] counted `size` too. The ring starts no
    /// file that holds no data.
    started: bool,
}

impl Made {
    /// The copy at `path` that an earlier run made, of which this one counts
    /// no bytes.
    fn earlier(path: Vec<u16>) -> Made {
        Made {
            path,
            replaced: true,
            size: 0,
            started: false,
        }
    }
}

/// Opens `file`'s source as its delete does: below its source folder, which
/// can grant the delete when the file's own permissions do not.
fn open_source(file: &File, folder: Option<&Folder>, access: Access) -> Result<Entry, WinError> {
    match folder {
        Some(folder) => (folder.children()).open_child(&file.name, access, Reparse::Open),
        None => open_entry(&file.from, access, Reparse::Open),
    }
}

/// Opens the source of a move to delete it: by its path, where Windows answers
/// for its size and dates without a call to the drive, or below its folder,
/// which can grant what the file's own permissions do not.
fn open_moved(file: &File, folder: Option<&Folder>) -> Result<Entry, u32> {
    let access = Access::delete(file.attributes);
    match open_entry(&file.from, access, Reparse::Open) {
        Err(error) if error.code == ERROR_ACCESS_DENIED && folder.is_some() => {
            open_source(file, folder, access)
        }
        opened => opened,
    }
    .map_err(|error| error.code)
}

/// Whether a program runs from `file`'s source, or has it loaded. Windows
/// then does not open it for writing. A file that a program only keeps
/// others from writing gives the same refusal, although it can be deleted,
/// so the first bytes tell whether it is a program at all.
fn is_running(file: &File, folder: Option<&Folder>) -> bool {
    let refused = open_source(file, folder, Access::Write)
        .is_err_and(|error| error.code == ERROR_SHARING_VIOLATION);
    let mut start = [0; 2];
    refused
        && open_source(file, folder, Access::Read)
            .is_ok_and(|source| source.read_at(0, &mut start).is_ok())
        && start == *b"MZ"
}

impl File {
    fn listed(&self, reason: Reason) -> Listed {
        let size = file_size(self.attributes, self.size);
        let name = listed_name(self.choice, &self.name, &self.final_name);
        (self.target.left(&self.path, name, size)).listed(reason)
    }

    /// The file listed with the error that kept it from being copied.
    fn failed(&self, error: u32) -> Listed {
        self.listed(Reason::Failed(error))
    }

    /// Where the copy is written first when it is not at its final name.
    fn beside(&self) -> Option<Vec<u16>> {
        let Write::ReplaceBeside { name, .. } = &self.write else {
            return None;
        };
        Some(join(&self.target.verbatim, name))
    }

    /// Its final name, written over the file there for Replace and Resume.
    fn placing(&self, volume: &TargetVolume) -> Placing<'_> {
        Placing {
            base: &self.name,
            name: self.final_name.clone(),
            replace: self.write != Write::New,
            is_folder: self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            is_link: is_name_surrogate(self.reparse_tag),
            size: self.size,
            last_write: self.last_write,
            recovering: self.write == Write::Resume,
            shared: self.shared,
            hour_apart: volume.hour_apart,
        }
    }
}

/// A file the walk handed to the ring, with its source folder, which it
/// holds until the file is done.
struct Handed {
    file: File,
    folder: Option<Arc<Folder>>,
    held: Option<Held>,
}

struct Walk<'a> {
    copying: &'a Copying<'a>,
    sources: &'a [Source],
    /// For each of `sources`, whether the walk ended it before the copy
    /// stopped, whatever became of it.
    reached: Vec<AtomicBool>,
    /// The number that a selected folder got in its name, by its index in
    /// `sources`. What the folder still lacks belongs in the folder of that
    /// name.
    numbered: Mutex<HashMap<usize, Vec<u16>>>,
    /// For each of `sources`, whether a file of it had no room.
    short: Vec<AtomicBool>,
    /// The first file that found the destination disk full.
    full: &'a OnceLock<NoRoom>,
    /// The size of the smallest file that did.
    too_large: AtomicU64,
    listed: Mutex<Vec<Listed>>,
    pool: Pool<'a, Work>,
    pace: &'a Pace<'a>,
    /// How the destination volume deletes, for the files the ring gives up.
    destination: Disposition,
    /// [`CopyPlan::piece`]; `None` before [`COPY_FILE_22H2_BUILD`].
    io_desired_size: Option<u32>,
    /// [`CopyPlan::ring`], when this run has files for it.
    ring_plan: Option<RingPlan>,
    /// `None` without the ring, or when its buffer could not be allocated.
    ring: Option<Ring>,
    /// The result's [`Shortfalls`].
    to_windows: AtomicU64,
    clones_refused: AtomicU64,
    /// Set once, when gozlerd has named the largest files.
    hints: OnceLock<Hints>,
    /// How the lookup of the hints fell short, for the result.
    lookup: Mutex<Option<Lookup>>,
    /// [`Copied::met_extras`].
    met_extras: AtomicBool,
    /// Set once, by [`Walk::test_seeks`]: the plan from there on when no end
    /// of unknown kind seeks, and `None` when one does.
    tested: OnceLock<Option<CopyPlan>>,
    /// A drive refused a step of the short copy ([`Short::Refused`]) of a file
    /// that `CopyFile2` then copied, so `CopyFile2` copies the others too.
    refuses_short: AtomicBool,
}

impl Walk<'_> {
    fn plan(&self) -> &CopyPlan {
        let tested = self.tested.get().and_then(Option::as_ref);
        tested.unwrap_or(&self.copying.plan)
    }

    /// Tests once whether the plan's ends of unknown kind seek, with the first
    /// `file` that shows it and its `copy`, and goes on as between SSDs when
    /// none does. The file was copied unbuffered, so its data is on both
    /// drives, and alone, so no other file of this copy moves them.
    fn test_seeks(&self, file: &File, copy: &[u16]) {
        let plan = self.copying.plan;
        let Some(untested) = plan.untested else {
            return;
        };
        let shows = file.size >= SHOWS_SEEKS_FROM
            && (plan.unbuffered_from).is_some_and(|from| file.size >= from);
        if !shows || self.tested.get().is_some() {
            return;
        }
        // One end that seeks decides, and the other is then not read.
        let one_seeks = (untested.destination && seeks(copy, file.size))
            || (untested.source && seeks(&file.from, file.size));
        let tested = (!one_seeks).then(|| plan.tested(untested));
        if self.tested.set(tested).is_ok()
            && let Some(tested) = tested
        {
            self.pace.replan(tested);
            self.pool.mix_large();
            (self.pool).set_at_once(Lane::Large, self.pace.first(Lane::Large));
        }
    }

    /// Asks gozlerd for the largest files below the selected folders, and
    /// queues the folders on the way to them before all other folders, so
    /// the large lane finds a file to copy early and not after every small
    /// file above it. It runs beside the copy, which never waits for it, and
    /// gozlerd's paths only order the walk: a path that is out of date or
    /// missing costs order, never a file. `over` is set when the copy ends.
    fn hint(&self, roots: &[Root], from: u64, over: &Arc<AtomicBool>) {
        let started = Instant::now();
        let identities: Vec<&Identity> = roots.iter().map(|root| &root.identity).collect();
        let largest = self.copying.index.largest(&identities, from, over);
        let waited = started.elapsed();
        let limit = LOOKUP_LIMIT.saturating_mul(u32::try_from(roots.len()).unwrap_or(u32::MAX));
        let fell_short = if waited > limit {
            Some(Lookup::Slow(waited))
        } else if largest.failed && !over.load(Ordering::Relaxed) {
            Some(Lookup::Failed)
        } else {
            None
        };
        *self.lookup.lock().expect("no worker panics") = fell_short;
        let _ = self.hints.set(Hints::of(roots, &largest.paths));
        // The pool is locked for the scan, which one buffer keeps free of
        // an allocation for each queued folder.
        let mut key = Vec::new();
        self.pool.promote(|work| self.hinted(work, &mut key));
    }

    /// Whether `work` lists a folder on the way to one of the largest files.
    /// `key` is a buffer for the folder's name.
    fn hinted(&self, work: &Work, key: &mut Vec<u16>) -> bool {
        let Some(hints) = self.hints.get() else {
            return false;
        };
        match work {
            Work::Selected(index, ..) => {
                hints.contains(&self.sources[*index].selected.verbatim, key)
            }
            Work::List(folder) => hints.contains(&folder.walk.verbatim, key),
            Work::Subfolder(parent, listed) => {
                hints.contains_below(&parent.walk.verbatim, &listed.name, key)
            }
            Work::Files(..) | Work::Large(..) | Work::Held(..) => false,
        }
    }

    fn queue_list(&self, folder: Arc<Folder>) {
        let work = Work::List(folder);
        if self.hinted(&work, &mut Vec::new()) {
            self.pool.push_first(work);
        } else {
            self.pool.push(work);
        }
    }

    fn work(&self, lane: Lane) {
        let _entered = self.copying.io.enter();
        let mut page = vec![0u64; LISTING_WORDS];
        while let Some(work) = self.pool.next(lane) {
            let _active = self.copying.pause.enter(self.copying.cancel);
            self.copying.pause.wait(self.copying.cancel);
            match work {
                Work::Selected(index, target, disposition) => {
                    self.selected(index, &target, disposition, &mut page);
                }
                Work::List(folder) => self.list(folder, &mut page),
                Work::Subfolder(parent, listed) => {
                    if !self.stopped() {
                        self.subfolder(&parent, listed, &mut page);
                    }
                    self.release(parent);
                }
                Work::Files(folder, files) => self.copy_package(folder, files),
                Work::Large(folder, file) => {
                    self.copy_on(Lane::Large, &file, folder.as_ref(), None);
                    if let Some(folder) = folder {
                        self.release(folder);
                    }
                }
                Work::Held(folder, file, held) => {
                    self.copy_on(lane, &file, folder.as_ref(), Some(held));
                    if let Some(folder) = folder {
                        self.release(folder);
                    }
                }
            }
            self.pool.finish(lane);
        }
    }

    fn cancelled(&self) -> bool {
        self.copying.cancel.load(Ordering::Relaxed)
    }

    fn stopped(&self) -> bool {
        self.cancelled() || self.copying.reach.is_lost()
    }

    /// Whether a call failed because its entry is not there, on a location
    /// that still is.
    fn is_gone(&self, error: u32) -> bool {
        is_gone(error) && !self.copying.reach.loses(error)
    }

    /// Notes that `file` found the destination disk full. The copy goes on with
    /// the files that can still fit ([`Walk::has_no_room`]).
    fn disk_full(&self, file: &File, folder: Option<&Folder>) {
        let _ = self.full.set(NoRoom {
            path: PathBuf::from(OsString::from_wide(&file.path)),
            size: file.size,
            free: None,
        });
        self.too_large.fetch_min(file.size, Ordering::Relaxed);
        self.fall_short(file.selected, folder);
    }

    /// Whether `file` is not tried, because the disk is full: one as large as a
    /// file that had no room, and one that would first write over or delete the
    /// person's own.
    fn has_no_room(&self, file: &File) -> bool {
        self.full.get().is_some()
            && match file.write {
                Write::Arrived { .. } => false,
                Write::New => file.size >= self.too_large.load(Ordering::Relaxed),
                Write::Replace | Write::ReplaceBeside { .. } | Write::Resume => true,
            }
    }

    /// Leaves `file`, which [`Walk::has_no_room`].
    fn leave(&self, file: &File, folder: Option<&Folder>) {
        self.copying.progress.leave(file.size);
        self.fall_short(file.selected, folder);
    }

    /// Notes that the selected entry `selected`, or the one that `folder` is
    /// below, lacks an entry that had no room. The result lists the selected
    /// entry for it, and a move keeps the source folder.
    fn fall_short(&self, selected: Option<usize>, folder: Option<&Folder>) {
        if let Some(folder) = folder {
            folder.keep();
        }
        if let Some(index) = folder.map(|folder| folder.walk.selected).or(selected) {
            self.short[index].store(true, Ordering::Relaxed);
        }
    }

    /// Marks the selected entry `index` as ended.
    fn reach(&self, index: usize) {
        self.reached[index].store(true, Ordering::Relaxed);
    }

    fn add(&self, entry: Listed) {
        let mut entries = self.listed.lock().expect("no worker panics");
        self.copying.progress.list(&mut entries, entry);
    }

    /// Counts an entry that is not copied, with the bytes of its file
    /// ([`Progress::pass`]), and lists it.
    fn list_entry(&self, entry: Listed, folder: Option<&Folder>) {
        let size = entry.size.unwrap_or(0);
        if self.list_uncounted(entry, folder) {
            self.copying.progress.pass(size);
        }
    }

    /// Lists an entry, which keeps its source folder, because a move must not
    /// delete that. Returns whether it did: a failure after the copy stopped,
    /// or because a location went away, is not the entry's own.
    fn list_uncounted(&self, entry: Listed, folder: Option<&Folder>) -> bool {
        if let Some(folder) = folder {
            folder.keep();
        }
        if let Reason::Failed(error) = entry.reason
            && (self.stopped() || self.copying.reach.loses(error))
        {
            return false;
        }
        if let Reason::Failed(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) = entry.reason
            && self.full.get().is_some()
            && folder.is_some()
        {
            self.fall_short(None, folder);
            return false;
        }
        self.add(entry);
        true
    }

    /// Lists `file`, whose old version a Replace deleted before the person
    /// cancelled it. [`Walk::list_entry`] lists no failure after a cancel, but
    /// the person has to learn of this one.
    fn list_lost(&self, file: &File, folder: Option<&Folder>) {
        if let Some(folder) = folder {
            folder.keep();
        }
        self.add(file.failed(ERROR_REQUEST_ABORTED));
        self.copying.progress.pass(file.size);
    }

    fn fail(&self, entry: Left, error: u32, folder: Option<&Folder>) {
        self.list_entry(entry.listed(Reason::Failed(error)), folder);
    }

    /// [`Walk::fail`] for a folder whose destination folder is there, which
    /// [`Walk::folder_target`] counted.
    fn fail_folder(&self, entry: Left, error: u32, folder: Option<&Folder>) {
        self.list_uncounted(entry.listed(Reason::Failed(error)), folder);
    }

    /// Reads what a selected entry is on its own handle, as the delete does,
    /// then copies it into the destination.
    fn selected(
        &self,
        index: usize,
        destination: &Arc<Target>,
        disposition: Arc<Disposition>,
        page: &mut [u64],
    ) {
        let source = &self.sources[index];
        let Source {
            selected,
            name,
            below,
            ..
        } = source;
        let opened = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => return self.fail(source.left(), error.code, None),
        };
        let (pause, cancel) = (self.copying.pause, self.copying.cancel);
        let target = match destination.below(&below.names, pause, cancel, page) {
            Ok(target) => target,
            Err(error) => return self.fail(source.left(), error, None),
        };
        let target = &target;
        // A stop leaves the names of the folder read in part.
        if self.stopped() {
            return;
        }
        let incoming = Incoming::selected(source, target, &disposition);
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let stat = match entry.stat() {
                Ok(stat) => stat,
                Err(error) => return self.fail(source.left(), error.code, None),
            };
            drop(entry);
            let entry = FolderEntry {
                name: name.clone(),
                attributes: tag.attributes,
                size: stat.size,
                created: stat.created,
                last_write: stat.last_write,
                // Only a listing gives it, and only the destination's is read.
                changed: 0,
                reparse_tag: Some(tag.reparse_tag),
                ea_size: None,
            };
            let Some(file) = self.decide_file(incoming, entry) else {
                if !self.stopped() {
                    self.reach(index);
                }
                return;
            };
            let file = File {
                selected: Some(index),
                ..file
            };
            let Some(file) = self.hand_to_ring(file, None) else {
                return;
            };
            if self.is_large(file.size) {
                let size = file.size;
                self.pool.push_large(Work::Large(None, file), size);
            } else {
                self.copy_on(Lane::Workers, &file, None, None);
            }
            return;
        }
        let into = if source.is_unnamed() {
            // The folder counts as an item, as one that `folder_target` merges.
            self.copying.progress.add_items(1);
            Arc::clone(target)
        } else {
            let Some(into) = self.folder_target(&incoming, name, page) else {
                return;
            };
            into
        };
        let path = &selected.path;
        let made = Arc::clone(&into);
        let got = if source.is_unnamed() {
            &name[..]
        } else {
            name_of(&made.verbatim)
        };
        if got != &name[..] {
            let mut numbered = self.numbered.lock().expect("no worker panics");
            numbered.insert(index, got.to_vec());
        }
        let left = || target.left(path, got, None);
        let follow = || open_entry(&selected.verbatim, Access::List, Reparse::Follow);
        let opened = (entry.reopen(Access::List))
            .map_err(|error| error.code)
            .and_then(|entry| Opened::new(entry, tag, follow));
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => return self.fail_folder(left(), error, None),
        };
        let walking = Walking {
            verbatim: selected.verbatim.clone(),
            target: into,
            within: Arc::clone(target),
            selected: index,
            shared: source.shared,
            before: source.before,
        };
        self.queue_list(Folder::top(opened, path.clone(), disposition, walking));
    }

    /// Lists a source folder and hands its files on as it reads them, then
    /// queues each subfolder for a worker ([`Walk::subfolder`]).
    fn list(&self, folder: Arc<Folder>, page: &mut [u64]) {
        let mut package = Package::new();
        let mut subfolders = Vec::new();
        // A folder that the copy made holds no extra, so a first Mirror of a
        // large tree keeps none of it in memory.
        let listings = self.listings().filter(|_| !folder.walk.target.made);
        let mut entries = Vec::new();
        let mut is_whole = listings.is_some();
        let listed_all = list(
            folder.children(),
            page,
            || {
                self.copying.pause.wait(self.copying.cancel);
                self.stopped()
            },
            |entry| {
                // The copy can stop in the middle of a page.
                if self.stopped() {
                    return;
                }
                match &entry {
                    Ok(entry) if is_whole => entries.push(entry.clone()),
                    Ok(_) => {}
                    // Mirror keeps every extra for such a name, so the
                    // comparison must meet it itself.
                    Err(_) => is_whole = false,
                }
                match entry {
                    Ok(entry) if self.is_omitted(&folder, &entry.name) => {}
                    Ok(entry) if is_folder(entry.attributes, entry.reparse_tag.unwrap_or(0)) => {
                        subfolders.push(entry);
                    }
                    Ok(entry) => self.hand_on(&folder, entry, &mut package),
                    // The entry's name is unusable, so its folder is listed
                    // for it, but the entry counts.
                    Err(error) => self.fail(folder.walk.left(&folder.path), error, Some(&folder)),
                }
            },
        );
        if let Err(error) = listed_all {
            self.fail_folder(folder.walk.left(&folder.path), error, Some(&folder));
        } else if let Some(listings) = listings
            && is_whole
            && !self.stopped()
        {
            let mut listings = listings.lock().expect("no worker panics");
            listings.insert(folder.walk.verbatim.clone(), entries);
        }
        if !package.files.is_empty() {
            self.queue_files(&folder, package.files);
        }
        self.meet_extras(&folder.walk.target, &subfolders);
        // To open a subfolder and to create or merge its destination folder is
        // several round trips on a share, so the workers share the subfolders
        // and this thread waits for none of them.
        for listed in subfolders {
            if self.stopped() {
                break;
            }
            folder.hold();
            let work = Work::Subfolder(Arc::clone(&folder), listed);
            if self.hinted(&work, &mut Vec::new()) {
                self.pool.push_first(work);
            } else {
                self.pool.push(work);
            }
        }
        self.release(folder);
    }

    /// Whether the entry `name` of `folder` is one of
    /// [`Synchronizing::omitted`].
    fn is_omitted(&self, folder: &Folder, name: &[u16]) -> bool {
        (self.copying.synchronizing)
            .map(|synchronizing| synchronizing.omitted)
            .filter(|omitted| !omitted.is_empty())
            .is_some_and(|omitted| omitted.contains(&join(&folder.walk.verbatim, name)))
    }

    /// Looks whether `target` holds an entry that its source folder lacks, once
    /// each file of that folder is decided. The `subfolders` are not yet.
    fn meet_extras(&self, target: &Target, subfolders: &[FolderEntry]) {
        if self.copying.synchronizing.is_none()
            || target.made
            || self.met_extras.load(Ordering::Relaxed)
        {
            return;
        }
        let known = subfolders.iter().map(|entry| fold(&entry.name)).collect();
        let names = target.names.lock().expect("no worker panics");
        if names.has_found_beside(&known) {
            self.met_extras.store(true, Ordering::Relaxed);
        }
    }

    /// Lists an entry to which a synchronization would have to give a number,
    /// because another one of its folder has its name in other case. It gets no
    /// place, because a retry would write over that other one's file.
    fn is_unplaced(&self, incoming: &Incoming<'_>, name: &[u16], given: &[u16]) -> bool {
        let is_unplaced = self.copying.synchronizing.is_some() && name != given;
        if is_unplaced {
            let listed = Listed::new(plain(&incoming.path), Reason::Failed(ERROR_ALREADY_EXISTS));
            self.list_entry(listed, incoming.folder);
        }
        is_unplaced
    }

    /// Decides a listed file and hands it to the ring, to the large lane, or
    /// in `package` to the workers.
    fn hand_on(&self, folder: &Arc<Folder>, entry: FolderEntry, package: &mut Package<File>) {
        let decided = self.decide_file(Incoming::below(folder, &entry.name), entry);
        let Some(file) = decided.and_then(|file| self.hand_to_ring(file, Some(folder))) else {
            return;
        };
        let size = file.size;
        if self.is_large(size) {
            folder.hold();
            let work = Work::Large(Some(Arc::clone(folder)), file);
            self.pool.push_large(work, size);
        } else if let Some(files) = package.add(file, size) {
            self.queue_files(folder, files);
        }
    }

    /// Queues a package of files of `folder`, or copies it now when enough
    /// wait ([`Pool::push_files`]).
    fn queue_files(&self, folder: &Arc<Folder>, files: Vec<File>) {
        folder.hold();
        let work = Work::Files(Arc::clone(folder), files);
        if let Some(Work::Files(folder, files)) = self.pool.push_files(work) {
            self.copy_files(folder, files);
        }
    }

    /// Copies a queued package, or leaves the rest of it to another worker once
    /// fewer files are to be copied at once.
    fn copy_package(&self, folder: Arc<Folder>, files: Vec<File>) {
        let mut files = files.into_iter();
        while let Some(file) = files.next() {
            if !self.copy_next(&folder, &file) {
                break;
            }
            if files.len() > 0 && self.pool.has_too_many() {
                let rest = Work::Files(folder, files.collect());
                return self.pool.push_first(rest);
            }
        }
        self.release(folder);
    }

    /// Copies a package of files and gives up its count of `folder`. The worker
    /// that lists the folder copies all of it, because a rest that it queued
    /// for each package would grow the memory with the folder.
    fn copy_files(&self, folder: Arc<Folder>, files: Vec<File>) {
        for file in files {
            if !self.copy_next(&folder, &file) {
                break;
            }
        }
        self.release(folder);
    }

    /// Copies the next file of a package. Returns whether it did: not once the
    /// copy stopped.
    fn copy_next(&self, folder: &Arc<Folder>, file: &File) -> bool {
        self.copying.pause.wait(self.copying.cancel);
        if self.stopped() {
            return false;
        }
        self.copy_on(Lane::Workers, file, Some(folder), None);
        true
    }

    /// Copies a file as [`Walk::copy_file`] does, or puts it back, and then sets
    /// how many files `lane` copies at once from here on.
    fn copy_on(&self, lane: Lane, file: &File, folder: Option<&Arc<Folder>>, held: Option<Held>) {
        let ended = self.copy_file(file, folder, held);
        if let Ended::Held(held) = ended {
            if let Some(folder) = folder {
                folder.hold();
            }
            let work = Work::Held(folder.cloned(), file.clone(), held);
            self.pool.push_later(lane, work, held);
        }
        if lane == Lane::Workers {
            let is_ringing = self.ring.as_ref().is_some_and(Ring::is_busy);
            (self.pace).beside_large(is_ringing || self.pool.is_busy(Lane::Large));
        }
        let at_once = if matches!(ended, Ended::Copied) {
            self.pace.ended(lane, file.size, Instant::now())
        } else {
            self.pace.passed(lane)
        };
        self.pool.set_at_once(lane, at_once);
    }

    /// Opens a listed subfolder relative to its parent, reads what it is now,
    /// and lists it into its destination folder. A folder swapped for a link
    /// since the listing is copied as a link.
    fn subfolder(&self, parent: &Arc<Folder>, listed: FolderEntry, page: &mut [u64]) {
        let incoming = Incoming::below(parent, &listed.name);
        let opened = parent
            .children()
            .open_child(&listed.name, Access::List, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let target = &parent.walk.target;
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) if self.is_gone(error.code) => return self.copying.progress.add_items(1),
            Err(error) => {
                let left = target.left(&incoming.path, &listed.name, None);
                return self.fail(left, error.code, Some(parent));
            }
        };
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let entry = FolderEntry {
                reparse_tag: Some(tag.reparse_tag),
                attributes: tag.attributes,
                ea_size: None,
                ..listed
            };
            let decided = self.decide_file(incoming, entry);
            if let Some(file) = decided.and_then(|file| self.hand_to_ring(file, Some(parent))) {
                self.copy_now(&file, Some(parent));
            }
            return;
        }
        let Some(into) = self.folder_target(&incoming, &listed.name, page) else {
            return;
        };
        let Incoming { path, from, .. } = incoming;
        let made = Arc::clone(&into);
        let left = || target.left(&path, name_of(&made.verbatim), None);
        let follow = || (parent.children()).open_child(&listed.name, Access::List, Reparse::Follow);
        let opened = match Opened::new(entry, tag, follow) {
            Ok(opened) => opened,
            Err(error) => return self.fail_folder(left(), error, Some(parent)),
        };
        let walking = Walking {
            verbatim: from,
            target: into,
            within: Arc::clone(target),
            selected: parent.walk.selected,
            shared: parent.walk.shared,
            before: parent.walk.before,
        };
        self.list(Folder::new(opened, path, parent, walking), page);
    }

    /// Decides the final name of the file `entry`. `None` when it is not
    /// copied: done, skipped or refused, each counted and listed here.
    fn decide_file(&self, incoming: Incoming<'_>, entry: FolderEntry) -> Option<File> {
        let folder = incoming.folder;
        let listed = |reason| {
            let size = file_size(entry.attributes, entry.size);
            let left = (incoming.target).left(&incoming.path, &entry.name, size);
            left.listed(reason)
        };
        let reparse_tag = entry.reparse_tag.unwrap_or(0);
        let wanted = Wanted {
            size: entry.size,
            last_write: entry.last_write,
            ..self.wanted(&incoming, kind(entry.attributes, reparse_tag))
        };
        let is_file = !is_name_surrogate(reparse_tag);
        let (decision, replace) = match self.decision(&incoming, &entry, wanted) {
            Ok(decided) => decided,
            Err(_) if self.cancelled() => return None,
            Err(error) => {
                self.list_entry(listed(Reason::Failed(error)), folder);
                return None;
            }
        };
        let (final_name, write) = match decision {
            Decision::Write { name, .. } if self.is_unplaced(&incoming, &entry.name, &name) => {
                return None;
            }
            Decision::Write {
                name,
                replace: false,
            } => (name, Write::New),
            Decision::Write {
                name,
                replace: true,
            } => (name, replace),
            Decision::Resume {
                name,
                trace: Trace::Whole,
            } => (name, Write::Arrived { is_own: true }),
            Decision::Resume { name, .. } => (name, Write::Resume),
            Decision::Done { name } if is_file && self.may_have_arrived(wanted) => {
                (name, Write::Arrived { is_own: false })
            }
            Decision::Done { .. } if self.copying.moving => {
                // Equal size and time are a guess, so a move never deletes a
                // source on them alone.
                self.list_entry(listed(Reason::SourceKept), folder);
                return None;
            }
            Decision::Done { .. } => {
                self.copying.progress.pass(entry.size);
                if wanted.before.is_some_and(|before| before.arrived) {
                    self.copying.progress.know();
                }
                return None;
            }
            Decision::Skip(skipped) => {
                self.list_entry(listed(Reason::Skipped(skipped)), folder);
                return None;
            }
            // Only a folder merges.
            Decision::Mismatch | Decision::Merge { .. } => {
                self.list_entry(listed(Reason::Failed(ERROR_ALREADY_EXISTS)), folder);
                return None;
            }
        };
        // Only now, so an entry that the person's choice skips is not listed
        // as failed.
        let volume = self.copying.target;
        if let Some(reason) = volume.refuses(entry.size, entry.attributes, reparse_tag) {
            self.list_entry(listed(reason), folder);
            return None;
        }
        Some(File {
            path: incoming.path,
            from: incoming.from,
            target: Arc::clone(incoming.target),
            final_name,
            write,
            size: entry.size,
            last_write: entry.last_write,
            attributes: entry.attributes,
            reparse_tag,
            ea_size: entry.ea_size,
            shared: incoming.shared,
            choice: self.copying.rule.choice,
            selected: None,
            disposition: Arc::clone(incoming.disposition),
            name: entry.name,
        })
    }

    /// `incoming` as the rules see it. A file adds its size and time.
    fn wanted(&self, incoming: &Incoming<'_>, kind: Kind) -> Wanted {
        Wanted {
            kind,
            size: 0,
            last_write: 0,
            own_folder: incoming.own_folder,
            copied: true,
            moving: self.copying.moving,
            hour_apart: self.copying.target.hour_apart,
            shared: incoming.shared,
            before: incoming.before,
        }
    }

    /// What the rule does with the file `entry`, and how the copy writes over
    /// the person's file when it replaces one. A file that can be a cut copy is
    /// compared here, which fails when it cannot be read, or on a cancel. One
    /// that stays [`Trace::Whole`] is left to [`Walk::finish_own`].
    fn decision(
        &self,
        incoming: &Incoming<'_>,
        entry: &FolderEntry,
        wanted: Wanted,
    ) -> Result<(Decision, Write), u32> {
        let (target, rule) = (incoming.target, self.copying.rule);
        let is_file = !is_name_surrogate(entry.reparse_tag.unwrap_or(0));
        let mut names = target.names.lock().expect("no worker panics");
        let mut decision = decide(&mut names, &entry.name, wanted, rule);
        match &mut decision {
            Decision::Resume {
                name,
                trace: Trace::Whole,
            } if is_file && self.tells_files_apart() => names.insert(name, Holder::Ours),
            Decision::Resume {
                name,
                trace: trace @ (Trace::Cut | Trace::Whole),
            } => {
                // It reads two whole files, for which the other files of this
                // folder must not wait. No other entry has this name.
                drop(names);
                let there = join(&target.verbatim, name);
                // A whole copy holds what a cut one leaves too. Nothing here
                // proves that it is not the source itself, so only one that
                // lacks bytes is resumed, and the source of a whole one stays.
                let is_cut = match *trace {
                    Trace::Whole => is_partial(self.copying, &incoming.from, &there)?,
                    _ => is_cut(self.copying, &incoming.from, &there)?,
                };
                names = target.names.lock().expect("no worker panics");
                if is_cut {
                    names.insert(name, Holder::Ours);
                    *trace = Trace::Cut;
                } else {
                    let theirs = Wanted {
                        copied: false,
                        ..wanted
                    };
                    decision = decide(&mut names, &entry.name, theirs, rule);
                }
            }
            _ => {}
        }
        let replace = match &decision {
            Decision::Write {
                name,
                replace: true,
            } if is_file && entry.size >= BESIDE_FROM && !target.is_held() => {
                self.replace(&mut names, name)
            }
            _ => Write::Replace,
        };
        drop(names);
        if matches!(decision, Decision::Write { .. } | Decision::Resume { .. }) {
            self.outdate(target);
        }
        Ok((decision, replace))
    }

    fn listings(&self) -> Option<&Mutex<Listings>> {
        (self.copying.synchronizing).and_then(|synchronizing| synchronizing.listings)
    }

    /// The copy writes an entry into `target`, so the comparison must list
    /// that folder itself. With the listing from before the write it would
    /// take each entry that the copy wrote there for one that is still to
    /// copy, and look for each of them at the destination.
    fn outdate(&self, target: &Target) {
        if let Some(listings) = self.listings() {
            let mut listings = listings.lock().expect("no worker panics");
            listings.remove(&target.verbatim);
        }
    }

    /// Whether the file that a move finds done can be the copy that an earlier
    /// run of it made without getting to delete the source. Its creation time
    /// does not tell: a Replace gets the old file's from Windows. Under Skip
    /// the person wants the source of a file that was there before to stay,
    /// and beside another entry of the name the file can be that one's copy.
    fn may_have_arrived(&self, wanted: Wanted) -> bool {
        let runs_again =
            matches!(self.copying.rule.run, Run::Continue { .. }) || wanted.before.is_some();
        self.copying.moving
            && runs_again
            && !wanted.shared
            && self.copying.rule.choice != Some(Policy::Skip)
            && self.tells_files_apart()
    }

    /// Whether a source and a copy that look like two files are two. One folder
    /// of a server, reached in two ways, can look like two: the "copy" would be
    /// the source itself.
    fn tells_files_apart(&self) -> bool {
        self.copying.local.source || self.copying.local.destination
    }

    /// The destination folder for the source folder `name`: created with
    /// the source folder as its template, which keeps its attributes, or the
    /// folder of that name it merges into. `None` when the folder is not
    /// copied, which is counted and listed here.
    fn folder_target(
        &self,
        incoming: &Incoming<'_>,
        name: &[u16],
        page: &mut [u64],
    ) -> Option<Arc<Target>> {
        let (target, path, folder) = (incoming.target, &incoming.path, incoming.folder);
        let decision = {
            let wanted = self.wanted(incoming, Kind::Folder);
            let mut names = target.names.lock().expect("no worker panics");
            decide(&mut names, name, wanted, self.copying.rule)
        };
        let left = || target.left(path, name, None);
        let (to, merge) = match decision {
            Decision::Write { name: given, .. } if self.is_unplaced(incoming, name, &given) => {
                return None;
            }
            Decision::Write { name, .. } => (join(&target.verbatim, &name), false),
            Decision::Merge { name } => (join(&target.verbatim, &name), true),
            Decision::Skip(skipped) => {
                self.list_entry(left().listed(Reason::Skipped(skipped)), folder);
                return None;
            }
            Decision::Mismatch | Decision::Done { .. } => {
                self.fail(left(), ERROR_ALREADY_EXISTS, folder);
                return None;
            }
            Decision::Resume { .. } => unreachable!("only a file is unfinished"),
        };
        if !merge {
            self.outdate(target);
        }
        let listings = self.listings();
        let into = target.child(
            &to,
            incoming.shared,
            self.copying.pause,
            self.copying.cancel,
            || {
                if !merge && target.create(&to, Some(&incoming.from), self.copying.cancel)? {
                    return Ok(Target::new(to.clone(), Names::default(), true));
                }
                let mut entries = Vec::new();
                let mut is_whole = listings.is_some();
                let stopped = || self.stopped();
                let existing =
                    Target::existing_with(to.clone(), page, stopped, |entry| match entry {
                        Ok(entry) if is_whole => entries.push(entry.clone()),
                        Ok(_) => {}
                        // The comparison keeps the extras of a folder with
                        // such a name, so it must list it itself.
                        Err(_) => is_whole = false,
                    })?;
                // A copy that stopped can have read only a part of the folder.
                if let Some(listings) = listings
                    && is_whole
                    && !self.stopped()
                {
                    let mut listings = listings.lock().expect("no worker panics");
                    listings.insert(to.clone(), entries);
                }
                Ok(existing)
            },
        );
        match into {
            Ok(into) => {
                self.copying.progress.add_items(1);
                if merge && incoming.before.is_some_and(|before| before.arrived) {
                    self.copying.progress.know();
                }
                Some(into)
            }
            Err(error) => {
                let name = listed_name(self.copying.rule.choice, name, name_of(&to));
                self.fail(target.left(path, name, None), error, folder);
                None
            }
        }
    }

    /// How a large file replaces the one at `name`. Takes the name beside it,
    /// which a source entry can have too.
    fn replace(&self, names: &mut Names, name: &[u16]) -> Write {
        let Some(beside) = beside(name) else {
            return Write::Replace;
        };
        let begun = match names.get(&beside) {
            None if self.copying.roomy => false,
            Some(Holder::Found(found)) if found.kind == Kind::File => true,
            _ => return Write::Replace,
        };
        names.insert(&beside, Holder::Ours);
        Write::ReplaceBeside {
            name: beside,
            begun,
        }
    }

    fn is_large(&self, size: u64) -> bool {
        size >= self.plan().large_from
    }

    /// Whether a move keeps `file` open until the delete, which saves an open:
    /// only a file whose copy is soon over, because other programs wait for
    /// it.
    fn is_brief(&self, file: &File) -> bool {
        !self.is_large(file.size) && !matches!(file.write, Write::ReplaceBeside { .. })
    }

    /// Hands a decided file to the ring when the ring copies it, and
    /// otherwise gives it back: a file at the ring's size, and every file
    /// that Continue resumes, also beside the file that it replaces,
    /// because only the ring keeps the start that already equals the
    /// source. Any other Replace follows the size, so many small files
    /// still go to the Windows engine's workers. A link
    /// and an EFS file go to the Windows engine, because the ring reads a
    /// file's data unfiltered and could not keep it encrypted.
    ///
    /// To a share the ring gets only files that it copies from the start,
    /// because the compare would read the start back over the network. A
    /// sparse file goes to the Windows engine, because a NAS lost its mark when
    /// the ring set the attributes. So does every file in a process with
    /// administrator rights, where the ring gives none that it fails to copy
    /// to the Windows engine.
    fn hand_to_ring(&self, file: File, folder: Option<&Arc<Folder>>) -> Option<File> {
        let Some(plan) = self.ring_plan else {
            return Some(file);
        };
        let is_sized = plan.from.is_some_and(|from| file.size >= from);
        let suits = match file.write {
            Write::Resume => !plan.to_share,
            Write::ReplaceBeside { begun: true, .. } => !plan.to_share,
            Write::ReplaceBeside { begun: false, .. } => plan.to_share && is_sized,
            Write::Arrived { .. } => false,
            Write::New | Write::Replace => is_sized,
        };
        let is_kept_out = plan.to_share
            && (file.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0 || file.target.is_held());
        let takes = suits
            && !is_kept_out
            && file.reparse_tag == 0
            && file.attributes & FILE_ATTRIBUTE_ENCRYPTED == 0;
        if !takes {
            return Some(file);
        }
        let Some(ring) = &self.ring else {
            // The ring's buffer could not be allocated.
            if file.target.is_held() {
                let failed = file.failed(ERROR_NOT_ENOUGH_MEMORY);
                self.list_entry(failed, folder.map(|folder| &**folder));
                return None;
            }
            self.to_windows.fetch_add(1, Ordering::Relaxed);
            return Some(file);
        };
        if let Some(folder) = folder {
            folder.hold();
        }
        ring.hand(Handed {
            file,
            folder: folder.cloned(),
            held: None,
        });
        None
    }

    /// What becomes of `file`, which `error` refused before anything at the
    /// destination changed. `held` is the try that it refused.
    fn refused(
        &self,
        file: &File,
        folder: Option<&Folder>,
        held: Option<Held>,
        error: u32,
    ) -> Ended {
        match Held::next(held, error) {
            Some(held) if !self.cancelled() => Ended::Held(held),
            _ => {
                self.list_entry(file.failed(error), folder);
                Ended::Passed
            }
        }
    }

    /// [`Walk::copy_file`] for a file that cannot go back in the queue: the
    /// thread waits for the program that holds it. Returns whether it made a
    /// copy.
    fn copy_now(&self, file: &File, folder: Option<&Arc<Folder>>) -> bool {
        let mut held = None;
        loop {
            match self.copy_file(file, folder, held) {
                Ended::Copied => return true,
                Ended::Passed => return false,
                Ended::Held(next) => {
                    next.wait();
                    held = Some(next);
                }
            }
        }
    }

    /// Copies one file with the Windows engine to its final name, then
    /// [`Walk::finish`]es it. A file Continue resumes is removed and copied
    /// again from its start. `folder` is its source folder; `None` for a
    /// selected file. `held` is this try when another program refused an
    /// earlier one.
    fn copy_file(&self, file: &File, folder: Option<&Arc<Folder>>, held: Option<Held>) -> Ended {
        let folder_ref = folder.map(|folder| &**folder);
        if self.has_no_room(file) {
            self.leave(file, folder_ref);
            return Ended::Passed;
        }
        let folder_link = file.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let source = if !is_name_surrogate(file.reparse_tag) {
            CopySource::File
        } else if file.reparse_tag == IO_REPARSE_TAG_SYMLINK {
            CopySource::SymbolicLink {
                folder: folder_link,
            }
        } else {
            CopySource::ReparsePoint {
                folder: folder_link,
            }
        };
        let original = match self.original(file, folder_ref) {
            Ok(original) => original,
            Err(error) => return self.refused(file, folder_ref, held, error),
        };
        match file.write {
            Write::Arrived { is_own: true } if self.finish_own(file, folder) => {
                return Ended::Copied;
            }
            Write::Arrived { is_own: true } => return Ended::Passed,
            Write::Arrived { is_own: false } => {
                self.finish_arrived(file, folder, original);
                return Ended::Passed;
            }
            _ => {}
        }
        let progress = self.copying.progress;
        let begun = Cell::new(false);
        let mut attempt = Attempt {
            walk: self,
            file,
            source,
            shown: join(&file.target.verbatim, &file.final_name),
            is_fresh: original.is_some(),
            original,
            reported: 0,
            removed: false,
            begun: &begun,
        };
        let mut placing = file.placing(&self.copying.target);
        // A link put at a resumed file's name since the listing is not this
        // operation's file, so the choice applies to it.
        if file.write == Write::Resume
            && let Ok(Some(attributes)) =
                path_attributes(&join(&file.target.verbatim, &file.final_name))
            && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            placing.replace = false;
        }
        let mut placed = None;
        if let Some(beside) = file.beside() {
            let mut copied = attempt.copy_to(&beside, Existing::Refuse, false);
            let is_taken = match copied {
                Err(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => true,
                // Windows says so of a read-only or hidden file at the name.
                Err(ERROR_ACCESS_DENIED) => {
                    path_attributes(&beside).is_ok_and(|attributes| attributes.is_some())
                }
                _ => false,
            };
            if is_taken {
                copied = retry(self.copying.cancel, || self.remove_part(&beside))
                    .and_then(|()| attempt.copy_to(&beside, Existing::Refuse, false));
            }
            placed = match copied {
                Ok(made) => {
                    let placed = self.swap(file, &made);
                    if !matches!(placed, Placed::Named { .. }) {
                        progress.unstart(file.size);
                    }
                    Some(placed)
                }
                Err(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) if self.fits_alone(file) => {
                    progress.remove_bytes(std::mem::take(&mut attempt.reported));
                    None
                }
                Err(error) => Some(Placed::Failed(error)),
            };
        }
        let placed = placed.unwrap_or_else(|| {
            let choice = self.copying.rule.choice;
            place(&file.target, placing, choice, |to, existing, is_plain| {
                attempt.copy_to(to, existing, is_plain)
            })
        });
        let error = match placed {
            Placed::Named { written, .. } => {
                self.test_seeks(file, &written.path);
                self.finish(file, folder, attempt.original, written);
                return Ended::Copied;
            }
            Placed::Skipped(skipped) => {
                progress.remove_bytes(attempt.reported);
                self.list_entry(file.listed(Reason::Skipped(skipped)), folder_ref);
                return Ended::Passed;
            }
            Placed::Failed(error) => error,
        };
        // Native cancellation or the paused copy's owned handle removes its
        // output; a cleanup failure is reported separately.
        progress.remove_bytes(attempt.reported);
        match error {
            _ if self.cancelled() && attempt.removed => self.list_lost(file, folder_ref),
            ERROR_REQUEST_ABORTED if self.cancelled() => {}
            ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => self.disk_full(file, folder_ref),
            // A file the walk listed that is gone since. The same error comes
            // when the destination's folder is what is gone.
            error
                if folder.is_some()
                    && self.is_gone(error)
                    && open_source(file, folder_ref, Access::Inspect)
                        .is_err_and(|error| self.is_gone(error.code)) =>
            {
                progress.pass(file.size);
            }
            error if !begun.get() => return self.refused(file, folder_ref, held, error),
            error => self.list_entry(file.failed(error), folder_ref),
        }
        Ended::Passed
    }

    /// Gives `copy`, which is whole and beside the file that it replaces, the
    /// name of that file. The rule applies to that file again, because the
    /// person can have changed it while the copy ran. A copy that does not get
    /// the name is deleted, except at Exit, for Continue, and once the old file
    /// is gone, because it is then the only one there.
    fn swap(&self, file: &File, copy: &Made) -> Placed<Made> {
        let beside = &copy.path;
        let is_alone = Cell::new(false);
        let take = |to: &[u16], existing, _| {
            let renamed = if existing == Existing::Replace {
                replace_with(self.copying.cancel, &self.destination, beside, to).map_err(
                    |unplaced| {
                        is_alone.set(unplaced.is_alone);
                        unplaced.error
                    },
                )
            } else {
                retry(self.copying.cancel, || {
                    rename(beside, to, existing).map_err(|error| error.code)
                })
            };
            renamed.map(|()| Made {
                path: to.to_vec(),
                replaced: existing == Existing::Replace,
                size: copy.size,
                started: copy.started,
            })
        };
        let choice = self.copying.rule.choice;
        let placing = file.placing(&self.copying.target);
        let placed = place(&file.target, placing, choice, take);
        let kept = match placed {
            Placed::Named { .. } => None,
            Placed::Failed(error) if is_alone.get() => Some(error),
            _ if self.copying.closing.load(Ordering::Relaxed) => None,
            _ => (retry_to_end(|_| false, || self.remove_part(beside)).err())
                .filter(|error| !self.copying.reach.loses(*error)),
        };
        if let Some(error) = kept {
            self.add(Listed::new(plain(beside), Reason::CleanupFailed(error)));
        }
        placed
    }

    /// Tries once to delete the file at `beside`, which can already have its
    /// source's read-only attribute.
    fn remove_part(&self, beside: &[u16]) -> Result<(), u32> {
        clear_protection(beside, None)?;
        remove_once(&self.destination, || {
            open_entry(beside, Access::Delete, Reparse::Open)
        })
    }

    /// Whether `file` finds room once the file that it replaces is gone. Asked
    /// only when the disk is full.
    fn fits_alone(&self, file: &File) -> bool {
        let old = open_entry(
            &join(&file.target.verbatim, &file.final_name),
            Access::Inspect,
            Reparse::Open,
        )
        .and_then(|old| old.stat());
        match (free_space(&file.target.verbatim), old) {
            (Ok(free), Ok(old)) => free.saturating_add(old.size) >= file.size,
            _ => false,
        }
    }

    /// Opens `file`'s source and reads its start, before Replace deletes the
    /// old file: a source that is locked, denied or gone then costs the
    /// person nothing. The handle shares delete, by which a move deletes the
    /// source.
    fn readable(&self, file: &File) -> Result<Entry, u32> {
        let mut start = [0; 4096];
        open_entry(&file.from, Access::Read, Reparse::Follow)
            .and_then(|source| source.read_at(0, &mut start).map(|_| source))
            .map_err(|error| error.code)
    }

    /// The source of a move, or the error that keeps the move from deleting
    /// it. Asked before the copy, so a file that stays is not copied in vain
    /// and Replace writes over nothing. `None` leaves the copy to look at the
    /// source itself.
    ///
    /// A program that runs from the source opens for delete, and Windows
    /// refuses only the delete itself. Without a Replace [`Walk::take_back`]
    /// follows that refusal. A Replace has nothing to go back to, so it asks
    /// for a program too.
    fn original(&self, file: &File, folder: Option<&Folder>) -> Result<Option<Original>, u32> {
        if !self.copying.moving {
            return Ok(None);
        }
        let access = Access::delete(file.attributes);
        // Only this PC's own disks surely refuse everyone else: behind a
        // server's or a program's back, another file can take the name.
        let holds = self.copying.local.source
            && !matches!(file.write, Write::Arrived { .. })
            && !is_name_surrogate(file.reparse_tag)
            && self.is_brief(file);
        let held = holds
            .then(|| hold_entry(&file.from, access).ok())
            .flatten()
            .and_then(|entry| Original::hold(entry).ok());
        // By its path, as the copy reads it, so that one open serves both.
        let opened = match held {
            Some(held) => Ok(held),
            None => open_entry(&file.from, access, Reparse::Open)
                .map_err(|error| error.code)
                .and_then(|source| Snapshot::of(&source).map(Original::Seen)),
        };
        let found = match opened {
            Ok(found) => Some(found),
            // Its folder can still let the person delete it.
            Err(ERROR_ACCESS_DENIED) if folder.is_some() => {
                open_source(file, folder, access).map_err(|error| error.code)?;
                None
            }
            // The copy finds out that the source is gone, or that the run
            // was cancelled.
            Err(error) if is_gone(error) || error == ERROR_OPERATION_ABORTED => return Ok(None),
            Err(error) => return Err(error),
        };
        let replaces = matches!(file.write, Write::Replace | Write::ReplaceBeside { .. });
        if replaces && is_running(file, folder) {
            return Err(ERROR_SHARING_VIOLATION);
        }
        Ok(found)
    }

    /// A copy of a folder link that failed can leave the plain folder that
    /// `CopyFile2` made first, which a later run refuses as a folder at a
    /// link's name. Removes it; the caller calls this only where the name
    /// was free before the copy.
    fn remove_residue(&self, to: &[u16]) {
        let is_plain = path_attributes(to).is_ok_and(|attributes| {
            attributes.is_some_and(|attributes| {
                attributes & FILE_ATTRIBUTE_DIRECTORY != 0
                    && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        });
        if is_plain && let Err(error) = remove_replaced(self.copying.cancel, &self.destination, to)
        {
            self.add(Listed::new(plain(to), Reason::CleanupFailed(error)));
        }
    }

    /// Deletes what a copy that was paused and then failed left at `to`, through
    /// `output`, its handle from the pause, so that a file which another program
    /// put at the name since stays.
    fn remove_paused(&self, output: Entry, access: Access, to: &[u16]) {
        let removed = output
            .reopen(access)
            .map_err(|error| error.code)
            .and_then(|entry| self.destination.delete_entry(&entry));
        // A resumed `CopyFile2` that fails can have deleted it already, and the
        // name then leaves with this last handle.
        drop(output);
        if let Err(error) = removed
            && path_attributes(to).is_ok_and(|attributes| attributes.is_some())
            && !self.copying.reach.loses(error)
        {
            self.add(Listed::new(plain(to), Reason::CleanupFailed(error)));
        }
    }

    /// Deletes the source of a file that a move found done, once the bytes of
    /// the copy show that it is whole; otherwise lists the source as kept, or
    /// the error that stopped the read. `original` is the source as
    /// [`Walk::original`] saw it.
    fn finish_arrived(
        &self,
        file: &File,
        folder: Option<&Arc<Folder>>,
        original: Option<Original>,
    ) {
        let folder_ref = folder.map(|folder| &**folder);
        let original = original.or_else(|| {
            let source = open_source(file, folder_ref, Access::Inspect).ok()?;
            Snapshot::of(&source).ok().map(Original::Seen)
        });
        let path = join(&file.target.verbatim, &file.final_name);
        match is_whole(self.copying, &file.from, &path) {
            Ok(true) if original.is_some() => {
                self.copying.progress.leave(file.size);
                self.finish(file, folder, original, Made::earlier(path));
            }
            Err(_) if self.cancelled() => {}
            Err(error) => self.list_entry(file.failed(error), folder_ref),
            Ok(_) => self.list_entry(file.listed(Reason::SourceKept), folder_ref),
        }
    }

    /// [`Walk::finish_arrived`] for a file that the interrupted run of this move
    /// wrote. When its bytes do not show that it is whole, it is resumed like
    /// any other that a crash cut. Returns whether it made a copy.
    fn finish_own(&self, file: &File, folder: Option<&Arc<Folder>>) -> bool {
        let path = join(&file.target.verbatim, &file.final_name);
        if let Some(original) = self.prove_whole(file, &path) {
            self.copying.progress.leave(file.size);
            self.finish(file, folder, Some(original), Made::earlier(path));
            return false;
        }
        let kept = match is_cut(self.copying, &file.from, &path) {
            Ok(true) => {
                let file = File {
                    write: Write::Resume,
                    ..file.clone()
                };
                return (self.hand_to_ring(file, folder))
                    .is_some_and(|file| self.copy_now(&file, folder));
            }
            Ok(false) => file.listed(Reason::SourceKept),
            Err(_) if self.cancelled() => return false,
            Err(error) => file.failed(error),
        };
        self.list_entry(kept, folder.map(|folder| &**folder));
        false
    }

    /// The source of `file`, when its copy at `path` is whole. It asks what
    /// the ring asks before a move deletes the source of a resumed file: that
    /// no program writes to the source from before the compare to its end.
    /// `None` when anything stands in the way of that.
    fn prove_whole(&self, file: &File, path: &[u16]) -> Option<Original> {
        let open = RingOpen {
            unbuffered: false,
            overlapped: false,
        };
        let source = open_ring_source(&file.from, open).ok()?;
        let original = Original::Seen(Snapshot::of(&source).ok()?);
        let whole = is_whole(self.copying, &file.from, path);
        whole.is_ok_and(|whole| whole).then_some(original)
    }

    /// Counts a file whose copy `made` is whole. For a move, which has the
    /// source as `original`, it deletes the source first, on this thread. As
    /// `robocopy /move`, it does not wait until the disk has the copy, so a
    /// power loss in the seconds after it can lose the file.
    fn finish(
        &self,
        file: &File,
        folder: Option<&Arc<Folder>>,
        original: Option<Original>,
        made: Made,
    ) {
        let Some(original) = original else {
            return self.count(file);
        };
        // No cancel between the end of the copy and the source's delete,
        // so a cancel leaves each file in one place. A failure is listed even
        // after the cancel, because the file can then be at both places.
        let folder = folder.map(|folder| &**folder);
        // The handle that deletes is the one compared, so the entry
        // deleted is the one found unchanged.
        let delete = || {
            let found;
            let source = match &original {
                Original::Held { entry, .. } => entry,
                Original::Seen(_) => {
                    found = open_moved(file, folder)?;
                    &found
                }
            };
            if !original.is_still(source)? {
                return Ok(false);
            }
            file.disposition.delete_entry(source).map(|()| true)
        };
        let mut taken_back = false;
        let reason = match retry_to_end(|_| false, delete) {
            Ok(true) => {
                self.copying.progress.add_calls(1);
                None
            }
            Err(error) if self.is_gone(error) => None,
            Ok(false) => Some(Reason::SourceChanged),
            // The copy stays, and the source too, until the move runs
            // again.
            Err(error) if self.copying.reach.loses(error) => return,
            Err(error) => {
                // What Replace wrote over is gone, so its copy stays.
                taken_back = !made.replaced && self.take_back(file, &original, &made.path);
                Some(Reason::Failed(error))
            }
        };
        if let Some(reason) = reason {
            if let Some(folder) = folder {
                folder.keep();
            }
            self.add(file.listed(reason));
        }
        if taken_back {
            let progress = self.copying.progress;
            progress.remove_bytes(made.size);
            if made.started {
                progress.unstart(made.size);
            }
            progress.leave(file.size);
        }
        self.count(file);
    }

    fn count(&self, file: &File) {
        self.copying.progress.add_items(1);
        if let Some(index) = file.selected {
            self.reach(index);
        }
    }

    /// Deletes the copy at `to` of a source that a move could not delete, and
    /// returns whether it is gone. A file left at both places makes the same
    /// move, run again, keep the source or copy the file under a second name.
    /// The copy stays unless the source is seen to be there as `original`
    /// describes it, because it can then be the only one.
    fn take_back(&self, file: &File, original: &Original, to: &[u16]) -> bool {
        let source = open_entry(&file.from, Access::Inspect, Reparse::Open);
        let is_there =
            source.is_ok_and(|source| original.is_still(&source).is_ok_and(|still| still));
        if !is_there {
            return false;
        }
        let delete = || {
            let copy = open_entry(to, Access::delete(file.attributes), Reparse::Open)
                .map_err(|error| error.code)?;
            self.destination.delete_entry(&copy)
        };
        match retry_to_end(|_| false, delete) {
            Err(error) if !is_gone(error) => {
                self.add(Listed::new(plain(to), Reason::CleanupFailed(error)));
                false
            }
            _ => true,
        }
    }

    /// Gives up one count of `folder`; for a move, each source folder that
    /// it empties is deleted. The last count below a selected folder ends
    /// that entry, unless the copy stopped, which can leave a part of it.
    fn release(&self, folder: Arc<Folder>) {
        let index = folder.walk.selected;
        let ended = Folder::release(
            folder,
            || !self.copying.moving || self.stopped(),
            |folder| {
                let Opened {
                    entry, attributes, ..
                } = &folder.opened;
                let reopen = || entry.reopen(Access::delete(*attributes));
                match retry_to_end(|_| false, || remove_once(&folder.disposition, reopen)) {
                    Ok(()) => {
                        self.copying.progress.add_calls(1);
                        true
                    }
                    Err(error) => {
                        self.fail_folder(folder.walk.left(&folder.path), error, None);
                        false
                    }
                }
            },
        );
        if ended && !self.stopped() {
            self.reach(index);
        }
    }
}

/// The copy of one file with the Windows engine, whatever paths it is tried
/// at.
struct Attempt<'w, 'a> {
    walk: &'w Walk<'a>,
    file: &'w File,
    source: CopySource,
    /// Its final path, which the progress shows also while the copy is written
    /// beside it.
    shown: Vec<u16>,
    /// A move's source as the last try to copy found it.
    original: Option<Original>,
    /// `original` was read for the next try, which then does not read it again.
    is_fresh: bool,
    /// The bytes that the progress counts.
    reported: u64,
    /// The old file is gone, and the new one is not whole.
    removed: bool,
    /// The copy changed something at the destination, so from then on it waits
    /// here for a program that refuses it, and the file does not go back in
    /// the queue.
    begun: &'w Cell<bool>,
}

impl Attempt<'_, '_> {
    /// Copies the file to `to`. For [`Existing::Replace`] it writes over the
    /// file there when that `is_plain` ([`place`]), and otherwise deletes it
    /// first. The copy that ends whole stays counted.
    fn copy_to(&mut self, to: &[u16], existing: Existing, is_plain: bool) -> Result<Made, u32> {
        let (walk, file, source, begun) = (self.walk, self.file, self.source, self.begun);
        let copying = walk.copying;
        let closing = || copying.closing.load(Ordering::Relaxed);
        let replaces = existing == Existing::Replace;
        // The stop can have come after the walk took the file, as during a
        // pause, and what follows changes the destination before the copy
        // asks again.
        if walk.stopped() {
            // The ring can have deleted the old file before it gave this one
            // up.
            self.removed |= replaces
                && file.write != Write::Resume
                && walk.cancelled()
                && !closing()
                && path_attributes(to).is_ok_and(|attributes| attributes.is_none());
            return Err(ERROR_REQUEST_ABORTED);
        }
        // Open until the copy ends, so nothing locks the source between
        // the delete of the old file and the copy.
        let _readable = (replaces && source == CopySource::File)
            .then(|| walk.readable(file))
            .transpose()?;
        // A delete and a create are two changes, which a server makes one after
        // another for all files, and this is one. The file keeps its creation
        // time, by which a move that runs again knows its own copy, and two
        // entries of one name the copy of the other one.
        let overwrite = is_plain
            && source == CopySource::File
            && file.reparse_tag == 0
            && !copying.moving
            && !file.shared
            && !file.target.is_held();
        if replaces && !overwrite {
            remove_replaced(copying.cancel, &walk.destination, to)?;
            self.removed = file.write != Write::Resume;
            begun.set(true);
        }
        // Only where the name is free can a failed folder link leave a
        // plain folder that is this copy's own to remove.
        let name_was_free = file.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
            && path_attributes(to).is_ok_and(|attributes| attributes.is_none());
        let plan = walk.plan();
        let unbuffered = (plan.unbuffered_from).is_some_and(|limit| file.size >= limit);
        let mut options = CopyOptions {
            source,
            unbuffered,
            sparse: copying.target.sparse_copy && file.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0,
            unreserved: file.size < RESERVED_FROM
                && !plan.has_share
                && windows_build() >= COPY_FILE_2004_BUILD,
            io_desired_size: (walk.io_desired_size)
                .filter(|_| unbuffered && plan.piece.is_some())
                .map(|most| even_piece(file.size, most)),
            overwrite,
            resume: false,
            mark: UNFINISHED,
        };
        let is_short = plan.has_share && !overwrite && short::suits(file);
        let shown = Some(self.shown.clone());
        let current = copying.progress.start_file(&file.path, shown, file.size);
        let began = Instant::now();
        let mut marked = false;
        let mut attempts = 0;
        // The output of a paused call. The resumed one opens it beside this
        // handle, which only reads attributes.
        let mut paused = None;
        let mut copy = || {
            attempts += 1;
            if copying.moving && !options.resume && !std::mem::take(&mut self.is_fresh) {
                self.look_again()?;
            }
            if let CopySource::SymbolicLink { folder } = source
                && let Some(made) = remake_symlink(&file.from, to, folder)
            {
                if made.is_ok() {
                    self.report(file.size);
                    current.set_done(file.size);
                }
                return made;
            }
            let mut refused_short = false;
            if is_short && !options.resume && !walk.refuses_short.load(Ordering::Relaxed) {
                let unbuffered = !copying.local.destination;
                match short::copy(&file.from, to, file.size, unbuffered) {
                    Ok(Short::Whole) => {
                        copying.pause.beat();
                        copying.progress.add_calls(2);
                        begun.set(true);
                        self.report(file.size);
                        current.set_done(file.size);
                        return Ok(());
                    }
                    Ok(Short::Special) => {}
                    Ok(Short::Refused) => refused_short = true,
                    Ok(Short::Partial { error, cleanup }) => {
                        if !copying.reach.loses(error) && !copying.reach.loses(cleanup) {
                            walk.add(Listed::new(plain(to), Reason::CleanupFailed(cleanup)));
                        }
                        return Err(if walk.cancelled() {
                            ERROR_REQUEST_ABORTED
                        } else {
                            error
                        });
                    }
                    Err(_) if walk.cancelled() => return Err(ERROR_REQUEST_ABORTED),
                    Err(error) => return Err(error),
                }
            }
            loop {
                let mut on_chunk = |copied: u64| {
                    copying.pause.beat();
                    // One block, read and written.
                    copying.progress.add_calls(2);
                    begun.set(true);
                    self.removed |= options.overwrite;
                    // The total also counts the alternate data streams.
                    let copied = copied.min(file.size);
                    self.report(copied);
                    current.set_done(copied);
                    // A stopped `CopyFile2` deletes what it wrote, so at Exit
                    // the copy goes on until the process ends (`Queue::close`).
                    if walk.cancelled() && !closing() {
                        CopyAction::Cancel
                    } else if copying.pause.is_paused() && !closing() {
                        CopyAction::Pause
                    } else if !marked && (closing() || began.elapsed() >= MARK_AFTER) {
                        marked = true;
                        CopyAction::Mark
                    } else {
                        CopyAction::Continue
                    }
                };
                match copy_file(&file.from, to, options, &mut on_chunk) {
                    Ok(CopyState::Paused(destination)) => {
                        self.original = self.original.take().map(Original::let_go);
                        paused = Some(destination);
                        copying.pause.wait(copying.cancel);
                        if walk.cancelled() && !closing() {
                            return Err(ERROR_REQUEST_ABORTED);
                        }
                        options.resume = true;
                        options.overwrite = false;
                    }
                    Ok(CopyState::Complete) => {
                        if refused_short {
                            walk.refuses_short.store(true, Ordering::Relaxed);
                        }
                        begun.set(true);
                        self.report(file.size);
                        current.set_done(file.size);
                        return Ok(());
                    }
                    // A program that has the old file open, or its permissions,
                    // can still allow the delete.
                    Err(error)
                        if options.overwrite
                            && matches!(
                                error.code,
                                ERROR_ACCESS_DENIED
                                    | ERROR_SHARING_VIOLATION
                                    | ERROR_USER_MAPPED_FILE
                            ) =>
                    {
                        options.overwrite = false;
                        remove_replaced(copying.cancel, &walk.destination, to)?;
                        self.removed = true;
                        begun.set(true);
                    }
                    Err(error) => {
                        // Windows empties the old file as it opens it, before
                        // it reports a chunk, and a cancel can end the call
                        // between the two.
                        self.removed |= options.overwrite && walk.cancelled();
                        return Err(error.code);
                    }
                }
            }
        };
        let mut copied = copy();
        if begun.get() && copied.as_ref().is_err_and(|error| is_brief(*error)) {
            copied = retry(copying.cancel, copy);
        }
        // A name that exists at the first attempt was taken since the
        // check above, so what stands there is not this copy's.
        let taken = attempts == 1 && matches!(copied, Err(ERROR_ALREADY_EXISTS));
        if let Err(error) = copied {
            copying.progress.unstart(file.size);
            if name_was_free && !taken {
                walk.remove_residue(to);
            }
            if let Some(output) = paused {
                // At Exit, and when a location went away, the next run resumes
                // it.
                let stays = closing() || (copying.reach.loses(error) && !walk.cancelled());
                if !stays {
                    walk.remove_paused(output, Access::delete(file.attributes), to);
                }
            }
        }
        copied.map(|()| Made {
            path: to.to_vec(),
            replaced: replaces,
            size: file.size,
            started: true,
        })
    }

    /// Reads the source of a move anew, because the delete compares it with what
    /// the try that made the copy found.
    fn look_again(&mut self) -> Result<(), u32> {
        self.original = Some(match self.original.take() {
            Some(Original::Held { entry, .. }) => Original::hold(entry)?,
            _ => {
                let source = open_entry(&self.file.from, Access::Inspect, Reparse::Open);
                Original::Seen(Snapshot::of(&source.map_err(|error| error.code)?)?)
            }
        });
        Ok(())
    }

    /// Counts the first `copied` bytes of the file, of which an earlier try can
    /// have counted some.
    fn report(&mut self, copied: u64) {
        let new = copied.saturating_sub(self.reported);
        self.walk.copying.progress.add_bytes(new);
        self.reported += new;
    }
}

/// The source of a move, from before its copy until its delete.
enum Original {
    /// Open all that time, so that no other file can take its name, and the
    /// delete needs neither another open nor its identity.
    Held { entry: Entry, stat: EntryStat },
    /// Found again by its name for the delete.
    Seen(Snapshot),
}

impl Original {
    fn hold(entry: Entry) -> Result<Original, u32> {
        let stat = entry.stat().map_err(|error| error.code)?;
        Ok(Original::Held { entry, stat })
    }

    /// Closes the source, for a pause, which can last for hours.
    fn let_go(self) -> Original {
        match self {
            Original::Held { entry, stat } => match entry.current_identity() {
                Ok(identity) => Original::Seen(Snapshot { identity, stat }),
                Err(_) => Original::Held { entry, stat },
            },
            seen @ Original::Seen(_) => seen,
        }
    }

    /// Whether `source`, opened by the name or held, is what the copy found.
    fn is_still(&self, source: &Entry) -> Result<bool, u32> {
        Ok(match self {
            Original::Held { stat, .. } => source.stat().map_err(|error| error.code)? == *stat,
            Original::Seen(before) => Snapshot::of(source)? == *before,
        })
    }
}

/// What a moved source is. Its source is deleted only while this is
/// unchanged from before its copy: the Windows engine copies a file that
/// another program writes to, and a program can rename a new file over it.
#[derive(PartialEq, Eq)]
struct Snapshot {
    identity: FileIdentity,
    stat: EntryStat,
}

impl Snapshot {
    fn of(entry: &Entry) -> Result<Snapshot, u32> {
        Ok(Snapshot {
            identity: entry.current_identity().map_err(|error| error.code)?,
            stat: entry.stat().map_err(|error| error.code)?,
        })
    }
}

/// Makes the symbolic link at `to` from the target of the one at `from`.
/// `CopyFile2` always asks for the right to create symbolic links, which
/// Developer Mode makes needless for [`create_symlink`]. `None` when the
/// link is not remade from its reparse data, as with a share's target or one
/// of [`MAX_PATH`] units and more, which [`create_symlink`] refuses, so the
/// caller falls back to `CopyFile2`. The target is the one that
/// [`parse_reparse_data`] resolves, so its spelling can differ from the
/// source's (a trailing backslash, a slash in a relative target), and it
/// leads to the same place. The new link gets the source link's attributes
/// and times, by which a later copy tells that it has not changed.
fn remake_symlink(from: &[u16], to: &[u16], folder: bool) -> Option<Result<(), u32>> {
    let (data, basic) = match open_entry(from, Access::Inspect, Reparse::Open)
        .and_then(|entry| Ok((entry.reparse_point()?, entry.basic_info()?)))
    {
        Ok((Some(data), basic)) => (data, basic),
        Ok((None, _)) => return None,
        Err(error) => return Some(Err(error.code)),
    };
    let Ok(Some(ReparseTarget::Relative(target) | ReparseTarget::Absolute(target))) =
        parse_reparse_data(&data)
    else {
        return None;
    };
    let verbatim = target.starts_with(r"\\?\");
    let target: Vec<u16> = target.encode_utf16().collect();
    if !verbatim && target.len() >= MAX_PATH {
        return None;
    }
    if let Err(error) = create_symlink(to, &target, folder) {
        return Some(Err(error.code));
    }
    // The link is whole without them, and a failure here would make the
    // caller try again at a name that now exists.
    let _ = open_entry(to, Access::SetAttributes, Reparse::Open)
        .map_err(|error| error.code)
        .and_then(|link| streams::set_basic(&link, basic));
    Some(Ok(()))
}

pub(crate) fn is_folder_path(path: &[u16]) -> bool {
    path_attributes(path).is_ok_and(|attributes| {
        attributes.is_some_and(|attributes| attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A volume that cannot hold an entry refuses it before the copy writes
    /// anything: a 5 GB file would otherwise write 4 GB to a FAT32 drive and
    /// fail at the end, and a link would leave an empty folder.
    #[test]
    fn a_volume_refuses_what_it_cannot_hold_before_the_copy_starts() {
        let volume = TargetVolume {
            sparse_copy: false,
            sparse_files: false,
            fat: true,
            max_file: Some(u64::from(u32::MAX)),
            links: false,
            encrypts: false,
            streams: false,
            clone_cluster: None,
            hour_apart: false,
        };
        let gib = 1024 * 1024 * 1024;
        assert_eq!(
            volume.refuses(5 * gib, 0, 0),
            Some(Reason::Failed(ERROR_FILE_TOO_LARGE))
        );
        assert_eq!(volume.refuses(u64::from(u32::MAX), 0, 0), None);
        assert_eq!(
            volume.refuses(0, 0, IO_REPARSE_TAG_SYMLINK),
            Some(Reason::LinkUnsupported)
        );
        // Replace would delete the old file, and the copy then fail.
        assert_eq!(
            volume.refuses(1, FILE_ATTRIBUTE_ENCRYPTED, 0),
            Some(Reason::Failed(ERROR_ENCRYPTION_FAILED))
        );
        // A cloud placeholder's tag is no link: its data is copied.
        assert_eq!(volume.refuses(1, 0, 0x9000_001A), None);
    }

    /// A package that closed by its count alone would hold all the photos of
    /// a folder, and one worker would copy them while the others wait. One
    /// that closed at each file would make many workers create tiny files in
    /// one folder at the same time.
    #[test]
    fn a_package_closes_at_8_mib_or_at_256_files() {
        let packages = |count: usize, size: u64| -> Vec<usize> {
            let mut package = Package::new();
            (0..count)
                .filter_map(|file| package.add(file, size))
                .map(|files| files.len())
                .collect()
        };
        let mib = 1024 * 1024;
        assert_eq!(packages(3, 16 * mib), [1, 1, 1]);
        assert_eq!(packages(4, 5 * mib), [2, 2]);
        assert_eq!(packages(600, 1024), [256, 256]);
    }

    /// A hint names each folder on the way to a large file by the path that
    /// the walk opens it with, whatever the case and a trailing separator, so
    /// the walk lists those folders first. A spelling that missed would leave
    /// the large lane idle with no error, and nothing else would show it.
    #[test]
    fn hints_name_the_folders_on_the_way_to_a_large_file() {
        let root = Root {
            identity: Identity::new(wide(r"\\?\Volume{c}\src")),
            verbatim: wide(r"\\?\C:\src\"),
        };
        let hints = Hints::of(&[root], &[vec![wide(r"a\B\big.iso"), wide("top.iso")]]);
        let mut key = Vec::new();
        for on_the_way in [r"\\?\C:\SRC", r"\\?\C:\src\a", r"\\?\C:\src\A\b\"] {
            assert!(hints.contains(&wide(on_the_way), &mut key), "{on_the_way}");
        }
        for beside in [r"\\?\C:\src\c", r"\\?\C:\src\a\b\big.iso", r"\\?\C:\other"] {
            assert!(!hints.contains(&wide(beside), &mut key), "{beside}");
        }
    }
}
