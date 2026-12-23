//! Copy with the Windows engine, and a move across volumes, which is a copy
//! that deletes each source when its copy has its final name.
//!
//! The walk streams, as the delete's does and as AngelCOPY's `WalkStream`
//! does: the worker that lists a source folder creates its destination
//! folder, reads that folder's names once, decides each file's final name
//! under that folder's lock, and hands its files on, up to 256 under the
//! large-file limit as one item and each large file to the one-at-a-time
//! lane. Copying starts while the walk still runs. Each file is written
//! straight to its final name (D10); an interrupted run leaves its file
//! there, and Continue resumes it in the ring.

mod ring;
mod streams;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gozler_core::layout::FolderEntry;
use gozler_core::links::{ReparseTarget, parse_reparse_data};
use gozler_winfs::{
    Access, CopyAction, CopyOptions, CopySource, CopyState, Entry, EntryStat, Existing,
    FileIdentity, Reparse, WinError, copy_file, create_symlink, free_space, open_entry,
    path_attributes, windows_build,
};

use crate::conflicts::{Before, Decision, Rule, Run, Wanted, decide, interrupted_replace};
use crate::delete::{Disposition, remove};
use crate::identity::Identity;
use crate::io_threads::IoThreads;
use crate::listing::{
    BACKSLASH, FILES_PER_ITEM, LISTING_WORDS, file_size, is_folder, join, kind, list, name_of,
};
use crate::location::Reach;
use crate::names::{Kind, Names, fold_into};
use crate::operation::{End, Left, Listed, Lookup, NoRoom, Pause, Progress, Reason, Shortfalls};
use crate::place::{Below, Placed, Placing, Target, place, remove_replaced};
use crate::pool::{Lane, Pool};
use crate::receive::{Selected, left, plain};
use crate::retry::{retry, retry_also};
use crate::totals::Index;
use crate::volumes::CopyPlan;
use crate::win32::{
    COPY_FILE_22H2_BUILD, ERROR_ALREADY_EXISTS, ERROR_DISK_FULL, ERROR_FILE_TOO_LARGE,
    ERROR_HANDLE_DISK_FULL, ERROR_NOT_ENOUGH_MEMORY, ERROR_NOT_SUPPORTED, ERROR_OPERATION_ABORTED,
    ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
    IO_DESIRED_SIZE, IO_REPARSE_TAG_SYMLINK, MAX_PATH, is_gone, is_name_surrogate,
};
use ring::Ring;

/// How one copy runs.
pub(crate) struct Copying<'a> {
    pub(crate) plan: CopyPlan,
    pub(crate) rule: Rule,
    /// A move across volumes: each source is deleted when its copy has its
    /// final name, and each source folder when it is empty.
    pub(crate) moving: bool,
    pub(crate) target: TargetVolume,
    pub(crate) cancel: &'a AtomicBool,
    /// The queue closes, which also sets `cancel`: a file in progress then
    /// stays for Continue to resume, where the person's cancel deletes it
    /// (D13).
    pub(crate) closing: &'a AtomicBool,
    pub(crate) pause: &'a Pause,
    /// Stops the copy when a location went away. Its files then did not
    /// fail; the queue runs the copy again.
    pub(crate) reach: &'a Reach,
    pub(crate) progress: &'a Progress,
    pub(crate) io: &'a IoThreads,
    /// Where the copy asks for the largest files (see [`Walk::hint`]).
    pub(crate) index: &'a dyn Index,
}

/// How long gozlerd may take to name the largest files below one selected
/// folder, which is one search. Its index holds every size, so an answer
/// takes milliseconds; a longer wait is a defect, which the result reports
/// ([`Lookup::Slow`]).
const LOOKUP_LIMIT: Duration = Duration::from_millis(250);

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
    /// The volume's cluster size, within one volume that can clone blocks,
    /// where the ring clones (D20).
    pub(crate) clone_cluster: Option<u32>,
}

impl TargetVolume {
    /// The Windows error that the volume gives an entry it cannot hold, so
    /// the copy lists the entry at once instead of writing most of a file
    /// that then fails, or a folder that stays empty. `None` when it can.
    fn refuses(&self, size: u64, reparse_tag: u32) -> Option<u32> {
        if is_name_surrogate(reparse_tag) {
            (!self.links).then_some(ERROR_NOT_SUPPORTED)
        } else {
            (self.max_file.is_some_and(|limit| size > limit)).then_some(ERROR_FILE_TOO_LARGE)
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
    let stopped = || {
        copying.cancel.load(Ordering::Relaxed) || full.get().is_some() || copying.reach.is_lost()
    };
    // The buffer exists only while the copy runs, and only when the ring has
    // files to copy, so a first run that the settings give the Windows
    // engine allocates nothing.
    let resumes = !matches!(copying.rule.run, Run::First { .. })
        || (sources.iter().filter_map(|source| source.before))
            .any(|before| before.unfinished.is_some());
    let ring = (copying.plan.ring)
        .filter(|plan| plan.from.is_some() || resumes)
        .and_then(Ring::new);
    let (ring, io) = match ring {
        Some((ring, io)) => (Some(ring), Some(io)),
        None => (None, None),
    };
    let walk = Walk {
        copying,
        sources: &sources,
        reached: sources.iter().map(|_| AtomicBool::new(false)).collect(),
        numbered: Mutex::default(),
        full: &full,
        listed: Mutex::default(),
        pool: Pool::new(items, &stopped),
        destination: Disposition::default(),
        io_desired_size: (windows_build() >= COPY_FILE_22H2_BUILD).then_some(IO_DESIRED_SIZE),
        ring,
        to_windows: AtomicU64::new(0),
        clones_refused: AtomicU64::new(0),
        hints: OnceLock::new(),
        lookup: Mutex::new(None),
    };
    // Only a plan with a lane for large files has a use for hints.
    let hinting =
        (copying.plan.large_from).filter(|_| copying.plan.lane_beside && !roots.is_empty());
    let lookup_over = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let walking: Vec<_> = (0..copying.plan.workers.max(1))
            .map(|_| scope.spawn(|| walk.work(Lane::Workers)))
            .chain((copying.plan.lane_beside).then(|| scope.spawn(|| walk.work(Lane::Large))))
            .collect();
        if let Some(from) = hinting {
            let (walk, roots, over) = (&walk, &roots, &lookup_over);
            scope.spawn(move || walk.hint(roots, from, over));
        }
        if let (Some(ring), Some(io)) = (&walk.ring, io) {
            scope.spawn(|| ring.run(&walk, io));
            for _ in 0..ring.plan.openers {
                scope.spawn(|| ring.open_and_close(&walk));
            }
        }
        for walker in walking {
            walker.join().expect("no worker panics");
        }
        if let Some(ring) = &walk.ring {
            // The walk hands the ring nothing more.
            ring.close_input();
        }
        // The copy needs no more hints.
        lookup_over.store(true, Ordering::Relaxed);
    });
    let _active = copying.pause.enter(copying.cancel);
    let listed = walk.listed.into_inner().expect("no worker panics");
    let reached = (sources.iter().zip(&walk.reached))
        .filter(|(source, reached)| source.before.is_some() && reached.load(Ordering::Relaxed))
        .map(|(source, _)| source.left().path)
        .collect();
    let left = if full.get().is_some() || copying.reach.is_lost() {
        let known: HashSet<&Path> = listed.iter().map(|entry| entry.path.as_path()).collect();
        let numbered = walk.numbered.into_inner().expect("no worker panics");
        (sources.iter().zip(&walk.reached).enumerate())
            .filter(|(_, (_, reached))| !reached.load(Ordering::Relaxed))
            .map(|(index, (source, _))| match numbered.get(&index) {
                Some(name) => source.left_as(name),
                None => source.left(),
            })
            .filter(|entry| !known.contains(entry.path.as_path()))
            .collect()
    } else {
        Vec::new()
    };
    Copied {
        listed,
        left,
        reached,
        // Read when every file the copy gave up is deleted.
        end: full.get().map(|no_room| {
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
}

/// A source folder in flight, with the destination folder it copies into.
struct Walking {
    verbatim: Vec<u16>,
    target: Arc<Target>,
    /// The destination folder that holds `target`.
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
        (self.within).left(path, name_of(&self.target.verbatim), None)
    }
}

type Folder = crate::tree::Folder<Walking>;

enum Work {
    /// The selected entry of this index.
    Selected(usize, Arc<Target>, Arc<Disposition>),
    List(Arc<Folder>),
    Files(Arc<Folder>, Vec<File>),
    /// A large file, with its source folder; `None` for a selected file.
    Large(Option<Arc<Folder>>, File),
}

/// A file or a link whose final name is decided.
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
    /// [`Wanted::shared`].
    shared: bool,
    /// Its index when the person selected the file itself.
    selected: Option<usize>,
    /// How its source volume deletes, for a move.
    disposition: Arc<Disposition>,
}

/// What a copy finds at a file's final name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    /// Nothing: the copy creates the file.
    New,
    /// The person's file, which Replace writes over; `interrupted` when it
    /// is the interrupted run's Replace ([`interrupted_replace`]).
    Replace { interrupted: bool },
    /// The file an interrupted run was writing, which the copy resumes.
    Resume,
}

/// A copy that is whole.
struct Made {
    /// Its path at the destination, with the prefix.
    path: Vec<u16>,
    /// Whether a file of the person's can have stood there, which the copy,
    /// or the interrupted run that it resumes, wrote over.
    replaced: bool,
}

/// Opens `file`'s source as its delete does: below its source folder, which
/// can grant the delete when the file's own permissions do not.
fn open_source(file: &File, folder: Option<&Folder>, access: Access) -> Result<Entry, WinError> {
    match folder {
        Some(folder) => (folder.children()).open_child(&file.name, access, Reparse::Open),
        None => open_entry(&file.from, access, Reparse::Open),
    }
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
        (self.target.left(&self.path, &self.name, size)).listed(reason)
    }

    /// Its final name, written over the file there for Replace and Resume.
    fn placing(&self) -> Placing<'_> {
        Placing {
            base: &self.name,
            name: self.final_name.clone(),
            replace: self.write != Write::New,
            is_folder: self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            size: self.size,
            last_write: self.last_write,
            recovering: matches!(
                self.write,
                Write::Resume | Write::Replace { interrupted: true }
            ),
            shared: self.shared,
        }
    }
}

/// A file the walk handed to the ring, with its source folder, which it
/// holds until the file is done.
struct Handed {
    file: File,
    folder: Option<Arc<Folder>>,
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
    /// The file that found the destination disk full, which stops the walk.
    full: &'a OnceLock<NoRoom>,
    listed: Mutex<Vec<Listed>>,
    pool: Pool<'a, Work>,
    /// How the destination volume deletes, for the files the ring gives up.
    destination: Disposition,
    /// `ioDesiredSize` for an unbuffered `CopyFile2`; `None` before
    /// [`COPY_FILE_22H2_BUILD`].
    io_desired_size: Option<u32>,
    /// `None` without the ring, or when its buffer could not be allocated.
    ring: Option<Ring>,
    /// The result's [`Shortfalls`].
    to_windows: AtomicU64,
    clones_refused: AtomicU64,
    /// Set once, when gozlerd has named the largest files.
    hints: OnceLock<Hints>,
    /// How the lookup of the hints fell short, for the result.
    lookup: Mutex<Option<Lookup>>,
}

impl Walk<'_> {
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
            Work::Files(..) | Work::Large(..) => false,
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
                Work::Files(folder, files) => {
                    for file in files {
                        self.copying.pause.wait(self.copying.cancel);
                        if self.stopped() {
                            break;
                        }
                        self.copy_file(&file, Some(&folder));
                    }
                    self.release(folder);
                }
                Work::Large(folder, file) => {
                    self.copy_file(&file, folder.as_ref());
                    if let Some(folder) = folder {
                        self.release(folder);
                    }
                }
            }
            self.pool.finish();
        }
    }

    fn cancelled(&self) -> bool {
        self.copying.cancel.load(Ordering::Relaxed)
    }

    fn stopped(&self) -> bool {
        self.cancelled() || self.full.get().is_some() || self.copying.reach.is_lost()
    }

    /// Whether a call failed because its entry is not there, on a location
    /// that still is.
    fn is_gone(&self, error: u32) -> bool {
        is_gone(error) && !self.copying.reach.loses(error)
    }

    /// Stops the copy, because `file` found the destination disk full. The
    /// result names the first such file.
    fn disk_full(&self, file: &File) {
        let _ = self.full.set(NoRoom {
            path: PathBuf::from(OsString::from_wide(&file.path)),
            size: file.size,
            free: None,
        });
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
    /// ([`Progress::pass`]), and lists it. It keeps its source folder,
    /// because a move must not delete it.
    fn list_entry(&self, entry: Listed, folder: Option<&Folder>) {
        if let Some(folder) = folder {
            folder.keep();
        }
        if let Reason::Failed(error) = entry.reason
            && (self.stopped() || self.copying.reach.loses(error))
        {
            return;
        }
        self.copying.progress.pass(entry.size.unwrap_or(0));
        self.add(entry);
    }

    fn fail(&self, entry: Left, error: u32, folder: Option<&Folder>) {
        self.list_entry(entry.listed(Reason::Failed(error)), folder);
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
            own_folder,
            shared,
            before,
        } = source;
        let (own_folder, shared, before) = (*own_folder, *shared, *before);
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
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let stat = match entry.stat() {
                Ok(stat) => stat,
                Err(error) => return self.fail(source.left(), error.code, None),
            };
            drop(entry);
            let wanted = Wanted {
                kind: kind(tag.attributes, tag.reparse_tag),
                size: stat.size,
                last_write: stat.last_write,
                own_folder,
                copied: true,
                shared,
                before,
            };
            let entry = FolderEntry {
                name: name.clone(),
                attributes: tag.attributes,
                size: stat.size,
                created: stat.created,
                last_write: stat.last_write,
                reparse_tag: Some(tag.reparse_tag),
            };
            let from = &selected.verbatim;
            let decided = self.decide_file(
                target,
                entry,
                wanted,
                &selected.path,
                from,
                &disposition,
                None,
            );
            let Some(file) = decided else {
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
            if self.is_large(file.size) && self.copying.plan.lane_beside {
                let size = file.size;
                self.pool.push_large(Work::Large(None, file), size);
            } else {
                self.copy_file(&file, None);
            }
            return;
        }
        let wanted = Wanted {
            kind: Kind::Folder,
            size: 0,
            last_write: 0,
            own_folder,
            copied: true,
            shared,
            before,
        };
        let path = &selected.path;
        let into = self.folder_target(target, name, &selected.verbatim, wanted, path, None, page);
        let Some(into) = into else {
            return;
        };
        let made = Arc::clone(&into);
        let got = name_of(&made.verbatim);
        if got != &name[..] {
            let mut numbered = self.numbered.lock().expect("no worker panics");
            numbered.insert(index, got.to_vec());
        }
        let left = || target.left(path, got, None);
        let folder = entry.reopen(Access::List).and_then(|entry| {
            let view = if tag.reparse_tag == 0 {
                None
            } else {
                Some(open_entry(
                    &selected.verbatim,
                    Access::List,
                    Reparse::Follow,
                )?)
            };
            Ok((entry, view))
        });
        let (entry, view) = match folder {
            Ok(folder) => folder,
            Err(error) => return self.fail(left(), error.code, None),
        };
        let walking = Walking {
            verbatim: selected.verbatim.clone(),
            target: into,
            within: Arc::clone(target),
            selected: index,
            shared,
            before,
        };
        match Folder::new(
            entry,
            view,
            tag.attributes,
            path.clone(),
            None,
            disposition,
            walking,
        ) {
            Ok(folder) => self.queue_list(folder),
            Err(error) => self.fail(left(), error, None),
        }
    }

    /// Lists a source folder, creates or merges each subfolder at the
    /// destination and queues it, and hands its files on.
    fn list(&self, folder: Arc<Folder>, page: &mut [u64]) {
        let mut large = Vec::new();
        let mut files = Vec::new();
        let mut subfolders = Vec::new();
        let listed_all = list(
            folder.children(),
            page,
            || self.stopped(),
            |entry| match entry {
                Ok(entry) if is_folder(entry.attributes, entry.reparse_tag.unwrap_or(0)) => {
                    subfolders.push(entry);
                }
                Ok(entry) if self.copying.plan.lane_beside && self.is_large(entry.size) => {
                    large.push(entry);
                }
                Ok(entry) => files.push(entry),
                Err(error) => self.fail(folder.walk.left(&folder.path), error, Some(&folder)),
            },
        );
        if let Err(error) = listed_all {
            self.fail(folder.walk.left(&folder.path), error, Some(&folder));
        }
        // Feed the separate large-file lane while this worker opens and
        // creates the subfolders, rather than leaving that lane idle.
        self.dispatch_files(&folder, large);
        // A merged subfolder's names are read into the same page, so the
        // subfolders wait until this listing is read.
        for entry in subfolders {
            if self.stopped() {
                break;
            }
            self.subfolder(&folder, entry, page);
        }
        self.dispatch_files(&folder, files);
        self.release(folder);
    }

    fn dispatch_files(&self, folder: &Arc<Folder>, files: Vec<FolderEntry>) {
        let mut small = Vec::new();
        for entry in files {
            if self.stopped() {
                break;
            }
            let path = join(&folder.path, &entry.name);
            let from = join(&folder.walk.verbatim, &entry.name);
            let wanted = Wanted {
                kind: kind(entry.attributes, entry.reparse_tag.unwrap_or(0)),
                size: entry.size,
                last_write: entry.last_write,
                own_folder: false,
                copied: true,
                shared: folder.walk.shared,
                before: folder.walk.before,
            };
            let target = &folder.walk.target;
            let disposition = &folder.disposition;
            let decided = self.decide_file(
                target,
                entry,
                wanted,
                &path,
                &from,
                disposition,
                Some(folder),
            );
            let Some(file) = decided.and_then(|file| self.hand_to_ring(file, Some(folder))) else {
                continue;
            };
            if self.is_large(file.size) {
                folder.hold();
                let size = file.size;
                let work = Work::Large(Some(Arc::clone(folder)), file);
                if self.copying.plan.lane_beside {
                    self.pool.push_large(work, size);
                } else {
                    self.pool.push(work);
                }
            } else {
                small.push(file);
                if small.len() == FILES_PER_ITEM {
                    self.queue_files(folder, std::mem::take(&mut small));
                }
            }
        }
        if !small.is_empty() {
            self.queue_files(folder, small);
        }
    }

    fn queue_files(&self, folder: &Arc<Folder>, files: Vec<File>) {
        folder.hold();
        self.pool.push(Work::Files(Arc::clone(folder), files));
    }

    /// Opens a listed subfolder relative to its parent, reads what it is now,
    /// and queues it with its destination folder. A folder swapped for a link
    /// since the listing is copied as a link.
    fn subfolder(&self, parent: &Arc<Folder>, listed: FolderEntry, page: &mut [u64]) {
        let path = join(&parent.path, &listed.name);
        let from = join(&parent.walk.verbatim, &listed.name);
        let opened = parent
            .children()
            .open_child(&listed.name, Access::List, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let target = &parent.walk.target;
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) if self.is_gone(error.code) => return self.copying.progress.add_items(1),
            Err(error) => {
                let left = target.left(&path, &listed.name, None);
                return self.fail(left, error.code, Some(parent));
            }
        };
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let entry = FolderEntry {
                reparse_tag: Some(tag.reparse_tag),
                attributes: tag.attributes,
                ..listed
            };
            let wanted = Wanted {
                kind: kind(tag.attributes, tag.reparse_tag),
                size: entry.size,
                last_write: entry.last_write,
                own_folder: false,
                copied: true,
                shared: parent.walk.shared,
                before: parent.walk.before,
            };
            let disposition = &parent.disposition;
            let decided = self.decide_file(
                target,
                entry,
                wanted,
                &path,
                &from,
                disposition,
                Some(parent),
            );
            if let Some(file) = decided.and_then(|file| self.hand_to_ring(file, Some(parent))) {
                self.copy_file(&file, Some(parent));
            }
            return;
        }
        let wanted = Wanted {
            kind: Kind::Folder,
            size: 0,
            last_write: 0,
            own_folder: false,
            copied: true,
            shared: parent.walk.shared,
            before: parent.walk.before,
        };
        let into = self.folder_target(
            target,
            &listed.name,
            &from,
            wanted,
            &path,
            Some(parent),
            page,
        );
        let Some(into) = into else {
            return;
        };
        let made = Arc::clone(&into);
        let left = || target.left(&path, name_of(&made.verbatim), None);
        let view = if tag.reparse_tag == 0 {
            Ok(None)
        } else {
            (parent.children())
                .open_child(&listed.name, Access::List, Reparse::Follow)
                .map(Some)
        };
        let view = match view {
            Ok(view) => view,
            Err(error) => return self.fail(left(), error.code, Some(parent)),
        };
        let walking = Walking {
            verbatim: from,
            target: into,
            within: Arc::clone(target),
            selected: parent.walk.selected,
            shared: parent.walk.shared,
            before: parent.walk.before,
        };
        let above = Some(Arc::clone(parent));
        let disposition = Arc::clone(&parent.disposition);
        match Folder::new(
            entry,
            view,
            tag.attributes,
            path.clone(),
            above,
            disposition,
            walking,
        ) {
            Ok(folder) => self.queue_list(folder),
            Err(error) => self.fail(left(), error, Some(parent)),
        }
    }

    /// Decides a file's final name in `target`. `None` when it is not
    /// copied: done, skipped or refused, each counted and listed here.
    #[allow(clippy::too_many_arguments)]
    fn decide_file(
        &self,
        target: &Arc<Target>,
        entry: FolderEntry,
        wanted: Wanted,
        path: &[u16],
        from: &[u16],
        disposition: &Arc<Disposition>,
        folder: Option<&Folder>,
    ) -> Option<File> {
        let (decision, interrupted) = {
            let mut names = target.names.lock().expect("no worker panics");
            // Read before `decide` takes the name.
            let holder = names.get(&entry.name);
            let decision = decide(&mut names, &entry.name, wanted, self.copying.rule);
            (decision, interrupted_replace(holder, self.copying.rule))
        };
        let listed = |reason| {
            let size = file_size(entry.attributes, entry.size);
            target.left(path, &entry.name, size).listed(reason)
        };
        let (final_name, write) = match decision {
            Decision::Write {
                name,
                replace: false,
            } => (name, Write::New),
            Decision::Write {
                name,
                replace: true,
            } => (name, Write::Replace { interrupted }),
            Decision::Resume { name } => (name, Write::Resume),
            Decision::Done if self.copying.moving => {
                // Equal size and time are a guess, and no hash checks it, so
                // a move never deletes a source on it.
                self.list_entry(listed(Reason::SourceKept), folder);
                return None;
            }
            Decision::Done => {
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
            Decision::Mismatch | Decision::Merge => {
                self.list_entry(listed(Reason::Failed(ERROR_ALREADY_EXISTS)), folder);
                return None;
            }
        };
        // Only now, so an entry that the person's choice skips is not listed
        // as failed.
        if let Some(error) = self
            .copying
            .target
            .refuses(entry.size, entry.reparse_tag.unwrap_or(0))
        {
            self.list_entry(listed(Reason::Failed(error)), folder);
            return None;
        }
        Some(File {
            path: path.to_vec(),
            from: from.to_vec(),
            target: Arc::clone(target),
            final_name,
            write,
            size: entry.size,
            last_write: wanted.last_write,
            attributes: entry.attributes,
            reparse_tag: entry.reparse_tag.unwrap_or(0),
            shared: wanted.shared,
            selected: None,
            disposition: Arc::clone(disposition),
            name: entry.name,
        })
    }

    /// The destination folder for the source folder `name`: created with
    /// the source folder as its template, which keeps its attributes, or the
    /// folder of that name it merges into. `None` when the folder is not
    /// copied, which is counted and listed here.
    #[allow(clippy::too_many_arguments)]
    fn folder_target(
        &self,
        target: &Target,
        name: &[u16],
        from: &[u16],
        wanted: Wanted,
        path: &[u16],
        folder: Option<&Folder>,
        page: &mut [u64],
    ) -> Option<Arc<Target>> {
        let decision = {
            let mut names = target.names.lock().expect("no worker panics");
            decide(&mut names, name, wanted, self.copying.rule)
        };
        let left = || target.left(path, name, None);
        let (to, merge) = match decision {
            Decision::Write { name, .. } => (join(&target.verbatim, &name), false),
            Decision::Merge => (join(&target.verbatim, name), true),
            Decision::Skip(skipped) => {
                self.list_entry(left().listed(Reason::Skipped(skipped)), folder);
                return None;
            }
            Decision::Mismatch | Decision::Done => {
                self.fail(left(), ERROR_ALREADY_EXISTS, folder);
                return None;
            }
            Decision::Resume { .. } => unreachable!("only a file is unfinished"),
        };
        let into = target.child(
            &to,
            wanted.shared,
            self.copying.pause,
            self.copying.cancel,
            || {
                if !merge && target.create(&to, Some(from), self.copying.cancel)? {
                    Ok(Target::new(to.clone(), Names::default(), true))
                } else {
                    Target::existing(to.clone(), page, || self.stopped())
                }
            },
        );
        match into {
            Ok(into) => {
                self.copying.progress.add_items(1);
                if merge && wanted.before.is_some_and(|before| before.arrived) {
                    self.copying.progress.know();
                }
                Some(into)
            }
            Err(error) => {
                self.fail(left(), error, folder);
                None
            }
        }
    }

    fn is_large(&self, size: u64) -> bool {
        (self.copying.plan.large_from).is_some_and(|limit| size >= limit)
    }

    /// Hands a decided file to the ring when the ring copies it, and
    /// otherwise gives it back: a file at the ring's size, and every file
    /// that Continue resumes, the interrupted run's Replace included,
    /// because only the ring keeps the start that already equals the
    /// source. Any other Replace follows the size, so many small files
    /// still go to the Windows engine's workers. A link
    /// and an EFS file go to the Windows engine, because the ring reads a
    /// file's data unfiltered and could not keep it encrypted.
    fn hand_to_ring(&self, file: File, folder: Option<&Arc<Folder>>) -> Option<File> {
        let Some(plan) = self.copying.plan.ring else {
            return Some(file);
        };
        let resumes = matches!(
            file.write,
            Write::Resume | Write::Replace { interrupted: true }
        );
        let takes = (resumes || plan.from.is_some_and(|from| file.size >= from))
            && file.reparse_tag == 0
            && file.attributes & FILE_ATTRIBUTE_ENCRYPTED == 0;
        if !takes {
            return Some(file);
        }
        let Some(ring) = &self.ring else {
            // The ring's buffer could not be allocated.
            if file.target.is_held() {
                let failed = file.listed(Reason::Failed(ERROR_NOT_ENOUGH_MEMORY));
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
        });
        None
    }

    /// Copies one file with the Windows engine to its final name, then
    /// [`Walk::finish`]es it. A file Continue resumes is removed and copied
    /// again from its start. `folder` is its source folder; `None` for a
    /// selected file.
    fn copy_file(&self, file: &File, folder: Option<&Arc<Folder>>) {
        let folder_ref = folder.map(|folder| &**folder);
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
        if let Some(error) = self.held(file, folder_ref) {
            return self.list_entry(file.listed(Reason::Failed(error)), folder_ref);
        }
        let unbuffered = self.is_large(file.size);
        let progress = self.copying.progress;
        let mut reported = 0u64;
        // For a move, the source as the copy found it, read by the path the
        // copy reads.
        let mut before = None;
        let copy_to = |to: &[u16], existing| {
            if existing == Existing::Replace {
                remove_replaced(self.copying.cancel, &self.destination, to)?;
            }
            // Only where the name is free can a failed folder link leave a
            // plain folder that is this copy's own to remove.
            let name_was_free =
                folder_link && path_attributes(to).is_ok_and(|attributes| attributes.is_none());
            let mut options = CopyOptions {
                source,
                unbuffered,
                sparse: self.copying.target.sparse_copy
                    && file.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0,
                io_desired_size: self.io_desired_size.filter(|_| unbuffered),
                resume: false,
            };
            let current = progress.start_file(&file.path, Some(to.to_vec()), file.size);
            let mut attempts = 0;
            let copied = retry(self.copying.cancel, || {
                attempts += 1;
                if self.copying.moving && !options.resume {
                    let source = open_entry(&file.from, Access::Inspect, Reparse::Open);
                    before = Some(Snapshot::of(&source.map_err(|error| error.code)?)?);
                }
                if let CopySource::SymbolicLink { folder } = source
                    && let Some(made) = remake_symlink(&file.from, to, folder)
                {
                    if made.is_ok() {
                        progress.add_bytes(file.size.saturating_sub(reported));
                        reported = file.size;
                        current.set_done(file.size);
                    }
                    return made;
                }
                loop {
                    let mut on_chunk = |copied: u64| {
                        self.copying.pause.beat();
                        // The total also counts the alternate data streams.
                        let copied = copied.min(file.size);
                        progress.add_bytes(copied.saturating_sub(reported));
                        reported = reported.max(copied);
                        current.set_done(copied);
                        // A stopped `CopyFile2` deletes what it wrote, so at Exit
                        // the copy goes on until the process ends (`Queue::close`).
                        if self.cancelled() && !self.copying.closing.load(Ordering::Relaxed) {
                            CopyAction::Cancel
                        } else if self.copying.pause.is_paused()
                            && !self.copying.closing.load(Ordering::Relaxed)
                        {
                            CopyAction::Pause
                        } else {
                            CopyAction::Continue
                        }
                    };
                    match copy_file(&file.from, to, options, &mut on_chunk) {
                        Ok(CopyState::Paused(destination)) => {
                            self.copying.pause.wait(self.copying.cancel);
                            if self.cancelled() && !self.copying.closing.load(Ordering::Relaxed) {
                                let removed = destination
                                    .reopen(Access::delete(file.attributes))
                                    .map_err(|error| error.code)
                                    .and_then(|entry| self.destination.delete_entry(&entry));
                                if let Err(error) = removed {
                                    self.add(Listed::new(plain(to), Reason::CleanupFailed(error)));
                                }
                                return Err(ERROR_REQUEST_ABORTED);
                            }
                            // The resumed call owns the output again.
                            drop(destination);
                            options.resume = true;
                        }
                        Ok(CopyState::Complete) => {
                            progress.add_bytes(file.size.saturating_sub(reported));
                            reported = file.size;
                            current.set_done(file.size);
                            return Ok(());
                        }
                        Err(error) => return Err(error.code),
                    }
                }
            });
            // A name that exists at the first attempt was taken since the
            // check above, so what stands there is not this copy's.
            let taken = attempts == 1 && copied == Err(ERROR_ALREADY_EXISTS);
            if copied.is_err() && name_was_free && !taken {
                self.remove_residue(to);
            }
            copied.map(|()| Made {
                path: to.to_vec(),
                replaced: existing == Existing::Replace,
            })
        };
        let mut placing = file.placing();
        // A link put at a resumed file's name since the listing is not this
        // operation's file, so the choice applies to it.
        if file.write == Write::Resume
            && let Ok(Some(attributes)) =
                path_attributes(&join(&file.target.verbatim, &file.final_name))
            && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            placing.replace = false;
        }
        let error = match place(&file.target, placing, self.copying.rule.choice, copy_to) {
            Placed::Named(made) => return self.finish(file, folder, before, &made),
            Placed::Skipped(skipped) => {
                return self.list_entry(file.listed(Reason::Skipped(skipped)), folder_ref);
            }
            Placed::Failed(error) => error,
        };
        // Native cancellation or the paused copy's owned handle removes its
        // output; a cleanup failure is reported separately.
        progress.remove_bytes(reported);
        match error {
            ERROR_REQUEST_ABORTED if self.cancelled() => {}
            ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => {
                self.disk_full(file);
                if let Some(folder) = folder_ref {
                    folder.keep();
                }
            }
            // A file the walk listed that is gone since.
            error if folder.is_some() && self.is_gone(error) => progress.pass(file.size),
            error => self.list_entry(file.listed(Reason::Failed(error)), folder_ref),
        }
    }

    /// The error that keeps a move from deleting `file`'s source. Asked
    /// before the copy, so a file that stays is not copied in vain and
    /// Replace writes over nothing.
    ///
    /// A program that runs from the source opens for delete, and Windows
    /// refuses only the delete itself. Without a Replace [`Walk::take_back`]
    /// follows that refusal. A Replace has nothing to go back to, so it asks
    /// for a program too.
    fn held(&self, file: &File, folder: Option<&Folder>) -> Option<u32> {
        if !self.copying.moving {
            return None;
        }
        let access = Access::delete(file.attributes);
        let opened = retry(self.copying.cancel, || {
            open_source(file, folder, access).map_err(|error| error.code)
        });
        match opened.err() {
            // The copy finds out that the source is gone, or that the run
            // was cancelled.
            Some(error) if is_gone(error) || error == ERROR_OPERATION_ABORTED => None,
            None if matches!(file.write, Write::Replace { .. }) && is_running(file, folder) => {
                Some(ERROR_SHARING_VIOLATION)
            }
            refused => refused,
        }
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

    /// Counts a file whose copy `made` is whole and, for a move, deletes its
    /// source when `before` still describes it.
    fn finish(
        &self,
        file: &File,
        folder: Option<&Arc<Folder>>,
        before: Option<Snapshot>,
        made: &Made,
    ) {
        let folder_ref = folder.map(|folder| &**folder);
        if let Some(before) = before {
            // No cancel between the end of the copy and the source's delete,
            // so a cancel leaves each file in one place: the cancel's
            // `CancelSynchronousIo` may abort the delete once, so it is tried
            // again, and a failure is listed even after the cancel, because
            // the file can then be at both places.
            let never = AtomicBool::new(false);
            let access = Access::delete(file.attributes);
            let aborted = |code| code == ERROR_OPERATION_ABORTED;
            // The handle that deletes is the one compared, so the entry
            // deleted is the one found unchanged.
            let deleted = retry_also(&never, aborted, || {
                let source = open_source(file, folder_ref, access).map_err(|error| error.code)?;
                if Snapshot::of(&source)? != before {
                    return Ok(false);
                }
                file.disposition.delete_entry(&source).map(|()| true)
            });
            let reason = match deleted {
                Ok(true) => None,
                Err(error) if self.is_gone(error) => None,
                Ok(false) => Some(Reason::SourceChanged),
                // The copy stays, and the source too, until the move runs
                // again.
                Err(error) if self.copying.reach.loses(error) => return,
                Err(error) => {
                    // What Replace wrote over is gone, so its copy stays.
                    if !made.replaced {
                        self.take_back(file, &before, &made.path);
                    }
                    Some(Reason::Failed(error))
                }
            };
            if let Some(reason) = reason {
                if let Some(folder) = folder_ref {
                    folder.keep();
                }
                self.add(file.listed(reason));
            }
        }
        self.copying.progress.add_items(1);
        if let Some(index) = file.selected {
            self.reach(index);
        }
    }

    /// Deletes the copy at `to` of a source that a move could not delete. A
    /// file left at both places makes the same move, run again, keep the
    /// source or copy the file under a second name. The copy stays unless the
    /// source is seen to be there as `before` describes it, because it can
    /// then be the only one.
    fn take_back(&self, file: &File, before: &Snapshot, to: &[u16]) {
        let source = open_entry(&file.from, Access::Inspect, Reparse::Open);
        let is_there =
            source.is_ok_and(|source| Snapshot::of(&source).is_ok_and(|now| now == *before));
        if !is_there {
            return;
        }
        // As in `finish`, a cancel does not stop it.
        let never = AtomicBool::new(false);
        let aborted = |code| code == ERROR_OPERATION_ABORTED;
        let removed = retry_also(&never, aborted, || {
            let copy = open_entry(to, Access::delete(file.attributes), Reparse::Open)
                .map_err(|error| error.code)?;
            self.destination.delete_entry(&copy)
        });
        if let Err(error) = removed
            && !is_gone(error)
        {
            self.add(Listed::new(plain(to), Reason::CleanupFailed(error)));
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
                let never = AtomicBool::new(false);
                let reopen = || folder.entry.reopen(Access::delete(folder.attributes));
                match remove(&never, &folder.disposition, reopen) {
                    Ok(()) => true,
                    Err(error) => {
                        self.fail(folder.walk.left(&folder.path), error, None);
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
            identity: entry.identity().map_err(|error| error.code)?,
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
            clone_cluster: None,
        };
        let gib = 1024 * 1024 * 1024;
        assert_eq!(volume.refuses(5 * gib, 0), Some(ERROR_FILE_TOO_LARGE));
        assert_eq!(volume.refuses(u64::from(u32::MAX), 0), None);
        assert_eq!(
            volume.refuses(0, IO_REPARSE_TAG_SYMLINK),
            Some(ERROR_NOT_SUPPORTED)
        );
        // A cloud placeholder's tag is no link: its data is copied.
        assert_eq!(volume.refuses(1, 0x9000_001A), None);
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
