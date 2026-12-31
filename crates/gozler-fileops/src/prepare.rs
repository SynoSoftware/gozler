//! Preparation applies "What an operation receives", takes copy/move totals
//! from gozlerd without walking to count (D5), and splits transfers by source
//! and destination volume with their physical devices. The run decides what
//! fits on the drive. Copy and move keep no file list: the run walks the disk.
//! Synchronization opens its roots here and compares after admission.

use std::cell::{LazyCell, OnceCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_winfs::{
    Access, Entry, Reparse, allocated_size, cluster_size, free_space, open_entry, verbatim,
    windows_build,
};

use crate::again::{Branch, Rerun};
use crate::at_once::Drives;
use crate::conflicts::{Before, Policy, Rule};
use crate::copy::{Source, TargetVolume};
use crate::fit::{Arrival, Claim, NoFit, Space, fit};
use crate::identity::{BACKSLASH, Identity, join, name_of, units};
use crate::io_threads::IoThreads;
use crate::location::Location;
use crate::names::fold;
use crate::operation::{
    self, Destination as Asked, End, Initialization, Left, Listed, OperationId, Pause, Place,
    Prepared, Reason, Refusal, Request, Total,
};
use crate::place::{Below, Target};
use crate::queue::Session;
use crate::receive::{Destination, Selected, can_be_one, file_identity, left, plain, receive};
use crate::settings::SpeedSettings;
use crate::survey::{Surveyed, Surveying, survey};
use crate::totals::{Counting, Index};
use crate::volumes::{CopyPlan, Local, Volume, drives, max_file_size, read_volume};
use crate::waits::{CopyEnd, Paths, Plan};
use crate::win32::{
    COPY_FILE_22H2_BUILD, ERROR_INVALID_NAME, ERROR_NOT_SAME_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_SPARSE_FILE, FILE_NAMED_STREAMS, FILE_SUPPORTS_BLOCK_REFCOUNTING,
    FILE_SUPPORTS_ENCRYPTION, FILE_SUPPORTS_REPARSE_POINTS, FILE_SUPPORTS_SPARSE_FILES,
};

/// A prepared operation.
pub(crate) struct Ready {
    pub(crate) prepared: Prepared,
    pub(crate) work: Vec<(Plan, Work)>,
    /// The entries that the work leaves out, which the run lists: selected
    /// ones that cannot be read, and those that the dialog left out.
    pub(crate) failures: Vec<Listed>,
    /// What it takes of the destination's drive; `None` when it writes to
    /// none, or when that is not known.
    pub(crate) claim: Option<Claim>,
    /// For the total that `prepared` lacks, which the run asks for.
    pub(crate) counting: Option<Counting>,
    /// The files that a synchronization uses. A [`Transfer`] has its own.
    pub(crate) paths: Option<Arc<Paths>>,
    /// The request with prepare's decisions, which the queue keeps and saves
    /// instead of the asked one, so Continue after a crash writes where the
    /// run wrote: the destination of a [`Asked::Typed`] one, or a batch
    /// rename's names, identities and temporary names.
    pub(crate) resolved: Option<Request>,
    pub(crate) aside: Aside,
}

/// The entries of a copy or a move whose drive does not answer now, and those
/// drives. The operation does the others first, and then waits for these as it
/// does for a drive that goes away while it runs.
#[derive(Default)]
pub(crate) struct Aside {
    pub(crate) entries: Vec<Left>,
    pub(crate) locations: Vec<Location>,
}

impl Ready {
    /// Puts the entries of a copy or a move that use files of the operations
    /// `others` in parts of their own ([`Transfer::split`]).
    pub(crate) fn apart(self, others: &[(OperationId, Arc<Paths>)]) -> Ready {
        let mut work = Vec::with_capacity(self.work.len());
        for (plan, part) in self.work {
            match part {
                Work::Transfer(transfer) => {
                    let parts = transfer.split(others).into_iter();
                    work.extend(parts.map(|part| (plan.clone(), Work::Transfer(Box::new(part)))));
                }
                part => work.push((plan, part)),
            }
        }
        Ready { work, ..self }
    }

    /// Leaves out of a delete the selected entries that it has deleted before,
    /// in the runs of `deleted`. What has one of their paths now is another
    /// entry.
    pub(crate) fn without(mut self, deleted: &[Arc<HashSet<PathBuf>>]) -> Ready {
        if deleted.is_empty() {
            return self;
        }
        let is_deleted = |path: &PathBuf| deleted.iter().any(|run| run.contains(path));
        for (_, part) in &mut self.work {
            if let Work::Delete {
                entries,
                missing,
                late,
            } = part
            {
                let count = entries.len() + self.failures.len() + late.len();
                entries
                    .retain(|entry| !is_deleted(&PathBuf::from(OsString::from_wide(&entry.path))));
                self.failures.retain(|failure| !is_deleted(&failure.path));
                late.retain(|path| !is_deleted(path));
                let kept = entries.len() + self.failures.len() + late.len();
                *missing += (count - kept) as u64;
            }
        }
        self
    }
}

pub(crate) enum Work {
    Compare(Box<crate::sync::windows::Roots>),
    Synchronize(Box<crate::sync::windows::Review>),
    /// A synchronization that nobody reviews.
    Update(Box<Update>),
    Delete {
        entries: Vec<Selected>,
        /// Selected entries that no longer exist, which count as deleted.
        missing: u64,
        /// The selected entries of a drive that did not answer yet, which the
        /// walk reads itself.
        late: Vec<PathBuf>,
    },
    /// A retry of what a delete left, below the selected entries of
    /// `branches`.
    DeleteAgain {
        files: Arc<[Listed]>,
        branches: Vec<(Vec<u16>, Branch)>,
    },
    /// A retry that the second process does.
    Administrator(Box<Session>),
    Transfer(Box<Transfer>),
    Rename {
        /// As the window gave it, for the result.
        path: Vec<u16>,
        from: Vec<u16>,
        to: Vec<u16>,
        name: Vec<u16>,
    },
    Renames(Box<crate::renames::windows::Batch>),
    NewFolder {
        path: Vec<u16>,
        verbatim: Vec<u16>,
    },
}

/// A synchronization that nobody reviews. When the index gives both trees at
/// once, it compares them. Otherwise it copies, and compares each folder as it
/// comes to it, so it lists every folder once.
pub(crate) struct Update {
    pub(crate) transfer: Transfer,
    /// Both folders, which Mirror also compares after a copy that met an
    /// extra.
    pub(crate) roots: Option<Box<crate::sync::windows::Roots>>,
    /// Whether the person looks at what Mirror would delete, because they
    /// approved that for the folders as they were before a drive went away or
    /// a crash.
    pub(crate) asks: bool,
}

/// A copy or a move, or the part of one that starts and waits by itself.
pub(crate) struct Transfer {
    pub(crate) destination: Arc<TransferDestination>,
    /// Of `copied`; empty for renames.
    pub(crate) room: Arc<Room>,
    /// No other part of the operation has work that needs no room, so without
    /// room for any entry the operation is refused.
    pub(crate) is_alone: bool,
    /// The files that it uses.
    pub(crate) paths: Arc<Paths>,
    /// Its entries that no longer exist.
    pub(crate) missing: Vec<Gone>,
    /// A move's entries on the destination's volume, which are renamed.
    pub(crate) renamed: Vec<Source>,
    /// The entries copied; for a move, each is deleted after its copy.
    pub(crate) copied: Vec<Source>,
    /// The index of each of `copied` in [`Room::entries`].
    pub(crate) places: Vec<usize>,
    pub(crate) moving: bool,
    pub(crate) plan: CopyPlan,
    pub(crate) local: Local,
    pub(crate) drives: Drives,
    pub(crate) target: TargetVolume,
}

impl Transfer {
    /// Its selected entries, each with where it is to go.
    pub(crate) fn left(&self) -> Vec<Left> {
        (self.renamed.iter().chain(&self.copied))
            .map(Source::left)
            .chain(self.missing.iter().map(Gone::left))
            .collect()
    }

    /// The entries that use files of `others`, in one transfer for each set of
    /// operations that they meet, and before them one of all the rest. An entry
    /// then waits only for the operations that it meets itself, and the rest
    /// for none. The transfers that wait decide their room when they start,
    /// because those operations change it.
    fn split(mut self, others: &[(OperationId, Arc<Paths>)]) -> Vec<Transfer> {
        let met: Vec<_> = (others.iter())
            .filter(|(_, paths)| paths.meet(&self.paths))
            .collect();
        if met.is_empty() {
            return vec![self];
        }
        let into = self.destination.received.identity.clone();
        let mut groups: BTreeMap<Vec<OperationId>, Pair> = BTreeMap::new();
        let group = |source: &Source| {
            let mut paths = Paths::default();
            source.uses(self.moving, &into, &mut paths);
            let mut waits: Vec<OperationId> = (met.iter())
                .filter(|(_, theirs)| theirs.meet(&paths))
                .map(|(id, _)| *id)
                .collect();
            waits.dedup();
            waits
        };
        for source in std::mem::take(&mut self.renamed) {
            let pair = groups.entry(group(&source)).or_default();
            source.uses(self.moving, &into, &mut pair.paths);
            pair.renamed.push(source);
        }
        let places = std::mem::take(&mut self.places);
        for (source, place) in std::mem::take(&mut self.copied).into_iter().zip(places) {
            let pair = groups.entry(group(&source)).or_default();
            source.uses(self.moving, &into, &mut pair.paths);
            pair.copied.push(source);
            pair.places.push(place);
        }
        // Every entry waits for the same operations.
        let is_whole = groups.len() < 2;
        let mut missing = std::mem::take(&mut self.missing);
        (groups.into_iter())
            .map(|(waits, pair)| {
                let (room, places) = if waits.is_empty() || is_whole {
                    (Arc::clone(&self.room), pair.places)
                } else {
                    let entries = pair.places.iter().map(|&place| self.room.entries[place]);
                    let places = (0..pair.places.len()).collect();
                    (Arc::new(Room::new(entries.collect())), places)
                };
                Transfer {
                    destination: Arc::clone(&self.destination),
                    room,
                    is_alone: self.is_alone && is_whole,
                    paths: Arc::new(pair.paths),
                    missing: std::mem::take(&mut missing),
                    renamed: pair.renamed,
                    copied: pair.copied,
                    places,
                    drives: self.drives.clone(),
                    ..self
                }
            })
            .collect()
    }
}

/// An entry that no longer exists, with where it was to go.
pub(crate) struct Gone {
    /// As the window gave it.
    path: Vec<u16>,
    pub(crate) name: Vec<u16>,
    pub(crate) below: Arc<Below>,
    /// [`crate::conflicts::Wanted::before`].
    pub(crate) before: Option<Before>,
}

impl Gone {
    pub(crate) fn left(&self) -> Left {
        left(&self.below.folder, &self.path, &self.name, None)
    }
}

/// What [`Room::admit`] decided.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fits {
    /// What keeps each entry from going.
    pub(crate) entries: Vec<Option<NoFit>>,
    /// Set when none can go for want of room.
    pub(crate) refusal: Option<Refusal>,
    /// [`crate::copy::Copying::roomy`].
    pub(crate) roomy: bool,
}

pub(crate) struct TransferDestination {
    pub(crate) received: Destination,
    /// The destination as the run writes to it, made once for every transfer
    /// before the first write.
    pub(crate) target: Initialization<Result<Arc<Target>, End>>,
}

/// The room of copies that can start together. One of them decides it for all,
/// so that no two get the same room.
pub(crate) struct Room {
    /// Their entries, in the order in which they get their room.
    pub(crate) entries: Vec<Surveyed>,
    /// Which of `entries` go, decided before the first write.
    pub(crate) fits: Initialization<Arc<Fits>>,
}

impl Room {
    fn new(entries: Vec<Surveyed>) -> Room {
        Room {
            entries,
            fits: Initialization::default(),
        }
    }

    /// Decides which of its entries go to `destination`, by [`fit`], as the
    /// drive is now. `ahead` gives the bytes that the operations before this
    /// one will still write to a volume. A disk that fills all the same stops
    /// only what no longer fits.
    pub(crate) fn admit(
        &self,
        destination: &Destination,
        max_file: Option<u64>,
        ahead: &dyn Fn(&[u16]) -> u64,
    ) -> Fits {
        let free = free_space(&destination.verbatim).ok();
        let room = free.map(|free| free.saturating_sub(ahead(destination.identity.volume())));
        let needs = self.entries.iter().map(|entry| entry.need);
        let fits = fit(needs, Space { room, max_file });
        let is_full = !fits.is_empty() && fits.iter().all(|fit| *fit == Some(NoFit::NoSpace));
        let refusal = room.filter(|_| is_full).map(|free| {
            let needed = (self.entries.iter())
                .filter_map(|entry| u64::try_from(entry.need.known()).ok())
                .fold(0, u64::saturating_add);
            let at_least = (self.entries.iter()).any(|entry| entry.need.bytes.exact().is_none());
            Refusal::TooLittleSpace {
                needed,
                free,
                at_least,
            }
        });
        let whole = (self.entries.iter()).try_fold(0u64, |sum, entry| {
            Some(sum.saturating_add(entry.total?.bytes))
        });
        Fits {
            entries: fits,
            refusal,
            // Without a total it tries: a disk that fills makes that copy start
            // again without the old file.
            roomy: room.is_some_and(|room| whole.is_none_or(|whole| whole <= room)),
        }
    }
}

/// The serial number of the volume that holds `entry`, which tells apart the
/// volumes of one share.
fn volume_serial(entry: &Entry) -> Option<u64> {
    Some(entry.current_identity().ok()?.volume_serial)
}

/// Finds the selected entries that stand in the destination already, also
/// when their paths do not show it: a share gives a folder a second name, as
/// `\\PC\Data` for `D:\Data`. Such an entry goes into its own folder
/// ([`Source::own_folder`]), where a Replace would delete the source itself.
pub(crate) struct OneFolder<'a> {
    destination: &'a Destination,
    /// The destination's identity, read for the first entry that needs it.
    target: OnceCell<Option<gozler_winfs::FileIdentity>>,
    /// Whether each folder that holds a source is the destination, so each is
    /// opened once.
    holders: HashMap<Identity, bool>,
}

impl<'a> OneFolder<'a> {
    pub(crate) fn new(destination: &'a Destination) -> OneFolder<'a> {
        OneFolder {
            destination,
            target: OnceCell::new(),
            holders: HashMap::new(),
        }
    }

    /// Whether `selected` stands in the destination under `name`, whose
    /// folded form is `folded`, the name it is to get there.
    pub(crate) fn is_home(&mut self, selected: &Selected, name: &[u16], folded: &[u16]) -> bool {
        selected.stays_in(&self.destination.identity, folded) || self.holds(selected, name, folded)
    }

    /// [`OneFolder::is_home`] for an entry whose path does not show it.
    fn holds(&mut self, selected: &Selected, name: &[u16], folded: &[u16]) -> bool {
        let destination = self.destination;
        let (from, to) = (&selected.identity, &destination.identity);
        if !can_be_one(from, to)
            || !destination.missing.is_empty()
            || folded != fold(from.name()).as_slice()
        {
            return false;
        }
        let Some(folder) = from.parent() else {
            // A selected share: the folder of its name in the destination
            // can be the share itself.
            let there = file_identity(&to.child(name));
            return there.is_some() && there == file_identity(from);
        };
        let target = *(self.target).get_or_init(|| destination.entry.current_identity().ok());
        target.is_some()
            && *(self.holders.entry(folder))
                .or_insert_with_key(|folder| file_identity(folder) == target)
    }
}

/// Whether `selected` is on another volume than the one with the serial number
/// `destination`. Not when Windows does not say.
fn is_elsewhere(selected: &Selected, destination: Option<u64>) -> bool {
    let source = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open).ok();
    (source.as_ref().and_then(volume_serial))
        .zip(destination)
        .is_some_and(|(source, destination)| source != destination)
}

/// `source`, of which prepare counted `entry`, as an entry that finds no room.
pub(crate) fn without_room(source: &Source, entry: &Surveyed) -> Listed {
    let left = source.left();
    let size = left.size.or(entry.total.map(|total| total.bytes));
    Left { size, ..left }.listed(Reason::NoSpace)
}

pub(crate) struct Preparation<'a> {
    pub(crate) settings: &'a SpeedSettings,
    pub(crate) rule: Rule,
    pub(crate) index: &'a dyn Index,
    pub(crate) cancel: &'a Arc<AtomicBool>,
    pub(crate) pause: Option<&'a Pause>,
    /// Set for a retry, whose files stand for the sources of its request.
    pub(crate) retry: Option<&'a Rerun>,
    /// The drives that went away in an earlier run, of which one can be back
    /// before the others.
    pub(crate) lost: &'a [Location],
}

/// What `request` is for, which a refusal lists: the files of `retry`, or
/// else its selected entries.
pub(crate) fn asked(request: &Request, retry: Option<&Rerun>) -> Vec<Left> {
    match (retry, request.destination()) {
        (Some(retry), Some(destination)) => aimed_again(retry, destination),
        (Some(retry), None) => (retry.files.iter())
            .map(|file| Left {
                size: file.size,
                stayed: file.stayed,
                ..Left::new(file.path.clone())
            })
            .collect(),
        (None, _) => entries(request),
    }
}

/// The files of `retry`, each with the place that it was listed with. One
/// listed before its typed destination was decided has none, and gets its
/// place in `destination`.
fn aimed_again(retry: &Rerun, destination: &Asked) -> Vec<Left> {
    let decided = |file: &Listed| {
        let entry = aimed(std::slice::from_ref(&file.path), destination).pop();
        entry.and_then(|entry| entry.to)
    };
    (retry.files.iter())
        .map(|file| Left {
            path: file.path.clone(),
            size: file.size,
            to: file.to.clone().or_else(|| decided(file)),
            stayed: file.stayed,
        })
        .collect()
}

/// The selected entries of `request`, which a refusal lists. An operation
/// without entries is listed itself, by its destination.
pub(crate) fn entries(request: &Request) -> Vec<Left> {
    match request {
        Request::Copy {
            sources,
            destination,
            ..
        }
        | Request::Move {
            sources,
            destination,
            ..
        } => {
            if sources.is_empty() {
                vec![Left::new(destination.path())]
            } else {
                aimed(sources, destination)
            }
        }
        Request::Delete { sources } => sources.iter().cloned().map(Left::new).collect(),
        Request::NewFolder { path } => vec![Left::new(path.clone())],
        Request::Synchronize {
            source,
            destination,
            ..
        } => {
            let to = (destination.parent().zip(destination.file_name()))
                .map(|(folder, name)| Place::new(&folder.into(), source, name));
            vec![Left {
                to,
                ..Left::new(source.clone())
            }]
        }
        Request::Rename { entries, .. } => crate::renames::windows::entries(entries),
    }
}

/// What the dialog left out of `request`, as the entries that its end lists.
pub(crate) fn left_out(request: &Request) -> Vec<Listed> {
    let (Request::Copy {
        destination,
        left_out,
        ..
    }
    | Request::Move {
        destination,
        left_out,
        ..
    }) = request
    else {
        return Vec::new();
    };
    // The dialog leaves out nothing of a single entry, the only one that gets
    // a new name.
    let folder: Arc<Path> = destination.folder().into();
    (left_out.iter())
        .map(|entry| Listed {
            path: entry.path.clone(),
            reason: Reason::LeftOut(entry.cause),
            size: entry.size,
            to: Some(Place {
                folder: Arc::clone(&folder),
                name: None,
                before: Before::default(),
            }),
            stayed: None,
        })
        .collect()
}

/// Each of `sources` with its place in `destination`.
pub(crate) fn aimed(sources: &[PathBuf], destination: &Asked) -> Vec<Left> {
    let folder: Arc<Path> = destination.folder().into();
    let to = |source: &Path| match destination {
        Asked::Folder(_) => Some(Place {
            folder: Arc::clone(&folder),
            name: None,
            before: Before::default(),
        }),
        Asked::Named { name, .. } => Some(Place::new(&folder, source, name)),
        Asked::Typed(_) => None,
    };
    (sources.iter())
        .map(|source| Left {
            to: to(source),
            ..Left::new(source.clone())
        })
        .collect()
}

pub(crate) fn prepare(request: &Request, preparing: &Preparation<'_>) -> Result<Ready, Refusal> {
    let Preparation { cancel, pause, .. } = *preparing;
    match request {
        Request::Synchronize {
            source,
            destination,
            mirror,
        } => {
            let (plan, roots) = crate::sync::windows::Roots::open(
                source,
                destination,
                *mirror,
                preparing.settings,
            )?;
            Ok(Ready {
                paths: Some(Arc::new(roots.paths())),
                ..one(plan, Work::Compare(Box::new(roots)))
            })
        }
        Request::Delete { sources } => {
            if let Some(retry) = preparing.retry {
                return Ok(delete_again(retry));
            }
            let (received, _) = receive(sources, None, cancel, pause)?;
            let entries = (received.entries.iter())
                .map(|entry| (entry.path.as_slice(), entry.identity.volume()));
            let mut drives = locations(entries, operation::Access::None);
            let missing = received.missing.len() as u64;
            let mut late = Vec::new();
            for &index in &received.silent {
                let location = Location::unread(&sources[index]);
                if drives.iter().all(|known| known.name != location.name) {
                    drives.push(location);
                }
                late.push(sources[index].clone());
            }
            Ok(Ready {
                prepared: Prepared {
                    entries: received.entries.len(),
                    total: None,
                },
                failures: (received.failures.iter())
                    .filter(|(index, _)| !received.silent.contains(index))
                    .map(|&(index, error)| {
                        Listed::new(sources[index].clone(), Reason::Failed(error))
                    })
                    .collect(),
                claim: None,
                counting: (late.is_empty())
                    .then(|| Counting::of_delete(&received.entries, missing)),
                work: vec![(
                    Plan::beside(drives),
                    Work::Delete {
                        entries: received.entries,
                        missing,
                        late,
                    },
                )],
                paths: None,
                resolved: None,
                aside: Aside::default(),
            })
        }
        Request::Copy {
            sources,
            destination,
            policy,
            left_out: unticked,
        }
        | Request::Move {
            sources,
            destination,
            policy,
            left_out: unticked,
        } => {
            let moving = matches!(request, Request::Move { .. });
            let decided = match destination {
                Asked::Typed(path) => Some(decide_typed(sources, path)),
                Asked::Folder(_) | Asked::Named { .. } => None,
            };
            let destination = decided.as_ref().unwrap_or(destination);
            let renamed = moving.then(|| rename_in_place(sources, destination));
            let mut ready = match renamed.flatten() {
                Some(rename) => rename?,
                None => {
                    let entries = match preparing.retry {
                        Some(retry) => aimed_again(retry, destination),
                        None => aimed(sources, destination),
                    };
                    transfer(&entries, destination.folder(), moving, preparing)?
                }
            };
            ready.failures.extend(left_out(request));
            ready.resolved = decided.map(|destination| {
                let sources = sources.clone();
                let left_out = unticked.clone();
                if moving {
                    Request::Move {
                        policy: *policy,
                        sources,
                        destination,
                        left_out,
                    }
                } else {
                    Request::Copy {
                        policy: *policy,
                        sources,
                        destination,
                        left_out,
                    }
                }
            });
            Ok(ready)
        }
        Request::NewFolder { path } => {
            let path = units(path);
            let verbatim = verbatim(&path);
            Ok(one(Plan::default(), Work::NewFolder { path, verbatim }))
        }
        Request::Rename { entries, in_use } => {
            crate::renames::windows::prepare(entries, *in_use, preparing)
        }
    }
}

/// The delete of the files of `retry`, which the walk finds through their
/// folders, so nothing of them is read here.
fn delete_again(retry: &Rerun) -> Ready {
    let files = &retry.files;
    let branches = retry.branches(
        (files.iter().enumerate()).map(|(index, file)| (file.path.as_path(), Some(index))),
    );
    // One path of each drive or share tells its volume, which the window shows.
    let mut drives = HashSet::new();
    let shown: Vec<(&[u16], Identity)> = (branches.iter())
        .filter(|(path, _)| drives.insert(plain(path).components().next().map(prefix)))
        .filter_map(|(path, _)| {
            let entry = open_entry(&verbatim(path), Access::Inspect, Reparse::Open).ok()?;
            Some((path.as_slice(), Identity::new(entry.final_path().ok()?)))
        })
        .collect();
    let entries = (shown.iter()).map(|(path, identity)| (*path, identity.volume()));
    let plan = Plan::beside(locations(entries, operation::Access::None));
    Ready {
        prepared: Prepared {
            entries: files.len(),
            // What a folder holds that no run has read is not known.
            total: None,
        },
        work: vec![(
            plan,
            Work::DeleteAgain {
                files: Arc::clone(files),
                branches,
            },
        )],
        failures: Vec::new(),
        claim: None,
        counting: None,
        paths: None,
        resolved: None,
        aside: Aside::default(),
    }
}

fn prefix(component: Component<'_>) -> OsString {
    component.as_os_str().to_ascii_uppercase()
}

/// The synchronization `request`, which the person started: with the
/// destination `chosen`, or again, after a drive went away or a crash, with the
/// one that was decided then. The calling thread has entered `io`.
pub(crate) fn synchronize(
    request: &Request,
    chosen: Option<&Asked>,
    preparing: &Preparation<'_>,
    io: &IoThreads,
) -> Result<Ready, Refusal> {
    let Request::Synchronize {
        source,
        destination,
        mirror,
    } = request
    else {
        unreachable!("only a synchronization is started so");
    };
    let sources = std::slice::from_ref(source);
    let decided = chosen.map(|chosen| match chosen {
        Asked::Typed(path) => decide_typed(sources, path),
        chosen => chosen.clone(),
    });
    let target = match decided {
        None => destination.clone(),
        Some(Asked::Folder(folder)) => {
            folder.join(source.file_name().ok_or(Refusal::SourceUnavailable)?)
        }
        Some(Asked::Named { folder, name }) => folder.join(name),
        Some(Asked::Typed(_)) => unreachable!("typed destinations were decided above"),
    };
    let check = || {
        let (received, _) = receive(sources, Some(&target), preparing.cancel, preparing.pause)?;
        if received.entries.len() != 1 || !received.entries[0].folder() {
            return Err(Refusal::SourceUnavailable);
        }
        Ok(())
    };
    // Checked before a missing destination is created, so an overlapping root
    // cannot create folders inside its source. For one that is there, what
    // follows reads the same and refuses the same, and on a share each read is
    // a round trip.
    let is_there = target.is_dir();
    if !is_there {
        check()?;
        std::fs::create_dir_all(&target).map_err(|error| {
            Refusal::DestinationUnreadable(error.raw_os_error().unwrap_or(5) as u32)
        })?;
    }
    let resolved = Request::Synchronize {
        source: source.clone(),
        destination: target.clone(),
        mirror: *mirror,
    };
    // Both only read, so on a share neither waits for the other's round trips.
    let (compared, copy) = gozler_winfs::threads::scope(|scope| {
        let copy = scope.spawn(|| {
            let _entered = io.enter();
            let copy = copy_into(&behind_link(source), &behind_link(&target));
            prepare(&copy, preparing)
        });
        let compared = prepare(&resolved, preparing);
        (compared, copy.join().expect("no preparation panics"))
    });
    let compares = |(_, work): &(Plan, Work)| match work {
        // A person looks first before Mirror empties the destination.
        Work::Compare(roots) => *mirror && roots.has_empty_source(preparing.cancel),
        _ => true,
    };
    let ready = compared.and_then(|compared| {
        if compared.work.iter().all(compares) {
            Ok(compared)
        } else {
            Ok(update(compared, copy?, chosen.is_none()))
        }
    });
    if is_there && ready.is_err() {
        // It tells the person more exactly what is wrong.
        check()?;
    }
    Ok(Ready {
        resolved: Some(resolved),
        ..ready?
    })
}

/// The folder that the root `path` of a synchronization leads to when it is a
/// link. The comparison enters such a root, and a copy takes a link that it is
/// given as the entry itself.
fn behind_link(path: &Path) -> PathBuf {
    let folder = (path.is_symlink().then(|| std::fs::canonicalize(path))).and_then(Result::ok);
    match folder {
        Some(folder) => plain(&units(&folder)),
        None => path.to_owned(),
    }
}

/// The copy that synchronizes `source` with `destination`, which is there. A
/// destination that is the root of a drive or a share stands in no folder
/// under a name, so the source folder gets no name there
/// ([`Source::is_unnamed`]).
fn copy_into(source: &Path, destination: &Path) -> Request {
    let (folder, name) = match (destination.parent(), destination.file_name()) {
        (Some(folder), Some(name)) => (folder.to_owned(), name.to_owned()),
        _ => (destination.to_owned(), OsString::new()),
    };
    Request::Copy {
        sources: vec![source.to_owned()],
        destination: Asked::Named { folder, name },
        policy: Policy::UpdateChanged,
        left_out: Vec::new(),
    }
}

/// The synchronization that `compared` would begin with a comparison, as an
/// [`Update`] by its `copy` ([`copy_into`]). `asks` as in [`Update`].
fn update(compared: Ready, copy: Ready, asks: bool) -> Ready {
    let mut roots = (compared.work.into_iter()).filter_map(|(_, work)| match work {
        Work::Compare(roots) => Some(roots),
        _ => None,
    });
    let work = (copy.work.into_iter())
        .map(|(plan, work)| match work {
            Work::Transfer(transfer) => {
                let update = Update {
                    transfer: *transfer,
                    roots: roots.next(),
                    asks,
                };
                (plan, Work::Update(Box::new(update)))
            }
            work => (plan, work),
        })
        .collect();
    Ready {
        work,
        paths: compared.paths,
        ..copy
    }
}

/// The volumes that hold `entries`, each once. An entry is its path as the
/// window gave it and the volume part of its identity.
pub(crate) fn locations<'a>(
    entries: impl Iterator<Item = (&'a [u16], &'a [u16])>,
    access: operation::Access,
) -> Vec<Location> {
    let mut seen = BTreeSet::new();
    entries
        .filter(|&(_, volume)| seen.insert(volume))
        .map(|(path, volume)| copy_end(path, volume, read_volume(volume), access).0)
        .collect()
}

/// The volume `volume`, which holds `path`, with how fast it is, as `storage`
/// says.
pub(crate) fn copy_end(
    path: &[u16],
    volume: &[u16],
    storage: Volume,
    access: operation::Access,
) -> CopyEnd {
    (
        Location::new(path, volume, storage.disks, access),
        storage.class,
    )
}

fn one(plan: Plan, work: Work) -> Ready {
    Ready {
        prepared: Prepared {
            entries: 1,
            total: None,
        },
        work: vec![(plan, work)],
        failures: Vec::new(),
        claim: None,
        counting: None,
        paths: None,
        resolved: None,
        aside: Aside::default(),
    }
}

/// Renames the entry `path`, as the window gave it, to `name` in its
/// folder.
fn rename(path: Vec<u16>, name: Vec<u16>) -> Result<Ready, Refusal> {
    let from = verbatim(&path);
    let folder = from.iter().rposition(|&unit| unit == BACKSLASH);
    let to = folder.map_or_else(Vec::new, |at| {
        let mut to = from[..=at].to_vec();
        to.extend_from_slice(&name);
        to
    });
    let identity = open_entry(&from, Access::Inspect, Reparse::Open)
        .and_then(|entry| entry.final_path())
        .map(Identity::new)
        .map_err(|_| Refusal::SourceUnavailable)?;
    let volume = identity.volume();
    let disks = read_volume(volume).disks;
    let location = Location::new(&path, volume, disks, operation::Access::None);
    Ok(one(
        Plan::beside(vec![location]),
        Work::Rename {
            path,
            from,
            to,
            name,
        },
    ))
}

/// Decides a typed destination for the one entry `sources` holds: the
/// folder `path` when it is a folder and not the entry itself, otherwise
/// the entry's new full path. The attribute decides, because a folder's
/// open also opens a file.
pub(crate) fn decide_typed(sources: &[PathBuf], path: &Path) -> Asked {
    let identity = |path: &Path, reparse| {
        open_entry(&verbatim(&units(path)), Access::Inspect, reparse)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry.final_path()?)))
    };
    let entry = sources
        .first()
        .and_then(|source| identity(source, Reparse::Open).ok());
    if let Ok((tag, typed)) = identity(path, Reparse::Follow)
        && tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        && entry.is_none_or(|(_, entry)| Identity::new(entry) != Identity::new(typed))
    {
        return Asked::Folder(path.to_path_buf());
    }
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => Asked::Named {
            folder: folder.to_path_buf(),
            name: name.to_owned(),
        },
        // A root has no name to write the entry under.
        _ => Asked::Folder(path.to_path_buf()),
    }
}

/// A move of one entry to a new name in its own folder that differs from
/// its name only in case, which is a rename: as a move, the new name would
/// meet the entry itself in its folder's names.
fn rename_in_place(sources: &[PathBuf], destination: &Asked) -> Option<Result<Ready, Refusal>> {
    let (Asked::Named { folder, name }, [source]) = (destination, sources) else {
        return None;
    };
    let own = source.file_name()?;
    let name: Vec<u16> = name.encode_wide().collect();
    let own: Vec<u16> = own.encode_wide().collect();
    if name == own || fold(&name) != fold(&own) {
        return None;
    }
    let same_folder = |path: &Path| {
        open_entry(&verbatim(&units(path)), Access::Inspect, Reparse::Follow)
            .and_then(|entry| entry.final_path())
            .map(Identity::new)
    };
    let parent = same_folder(source.parent()?).ok()?;
    if same_folder(folder).ok()? != parent {
        return None;
    }
    Some(rename(units(source), name))
}

/// Which folder of the destination tree each entry goes into, by the path of
/// its [`Place`].
struct Aiming {
    /// The destination, as the listed entries show it.
    root: Arc<Below>,
    /// The folders asked for so far; `None` for one that is not below the
    /// destination.
    folders: HashMap<Arc<Path>, Option<Arc<Below>>>,
}

impl Aiming {
    fn new(destination: &Destination) -> Aiming {
        let folder = (destination.missing.iter())
            .fold(destination.verbatim.clone(), |path, name| join(&path, name));
        Aiming {
            root: Arc::new(Below {
                folder: plain(&folder).into(),
                names: Vec::new(),
            }),
            folders: HashMap::new(),
        }
    }

    /// The folder that `to` names. An entry without a place goes into the
    /// destination itself.
    fn below(&mut self, to: Option<&Place>) -> Option<Arc<Below>> {
        let Some(Place { folder, .. }) = to else {
            return Some(Arc::clone(&self.root));
        };
        if let Some(known) = self.folders.get(folder) {
            return known.clone();
        }
        let below = names_below(&self.root.folder, folder).map(|names| {
            if names.is_empty() {
                return Arc::clone(&self.root);
            }
            Arc::new(Below {
                folder: Arc::clone(folder),
                names,
            })
        });
        self.folders.insert(Arc::clone(folder), below.clone());
        below
    }
}

/// The names that lead from `root` down to `folder`; `None` when `folder` is
/// not `root` or below it.
fn names_below(root: &Path, folder: &Path) -> Option<Vec<Vec<u16>>> {
    // The window can give the destination with the prefix, which a listed
    // place does not have.
    let folder = plain(&verbatim(&units(folder)));
    (folder.strip_prefix(root).ok()?.components())
        .map(|part| match part {
            Component::Normal(name) => Some(name.encode_wide().collect()),
            _ => None,
        })
        .collect()
}

/// The name that an entry gets: the one of its place, or else `own`.
fn name_at(entry: &Left, own: &[u16]) -> Vec<u16> {
    let given = entry.to.as_ref().and_then(|to| to.name.as_ref());
    given.map_or_else(|| own.to_vec(), |name| name.encode_wide().collect())
}

/// `name` in the folder `below` of the destination, folded.
fn folded_path(name: &[u16], below: &Below) -> Vec<u16> {
    (below.names.iter().rev()).fold(fold(name), |path, folder| join(&fold(folder), &path))
}

/// The copy or the move of `asked`, each to its [`Place`] in the tree of the
/// folder `root`.
fn transfer(
    asked: &[Left],
    root: &Path,
    moving: bool,
    preparing: &Preparation<'_>,
) -> Result<Ready, Refusal> {
    let Preparation {
        settings,
        rule,
        index,
        cancel,
        pause,
        retry,
        lost,
    } = *preparing;
    let paths: Vec<&Path> = asked.iter().map(|entry| entry.path.as_path()).collect();
    let (mut received, destination) = receive(&paths, Some(root), cancel, pause)?;
    let destination = destination.expect("a destination was given");
    let mut aiming = Aiming::new(&destination);
    let mut aside = Aside::default();
    let mut closed: HashMap<&Path, bool> = HashMap::new();
    let mut is_aside = |index: usize| {
        let path = &asked[index].path;
        let location = if received.silent.contains(&index) {
            Some(Location::unread(path))
        } else {
            (lost.iter())
                .filter(|location| path.starts_with(&location.name))
                .find(|location| {
                    *(closed.entry(&location.name)).or_insert_with(|| !location.opens())
                })
                .cloned()
        };
        let Some(location) = location else {
            return false;
        };
        if (aside.locations.iter()).all(|known| known.name != location.name) {
            aside.locations.push(location);
        }
        aside.entries.push(asked[index].clone());
        true
    };
    received.missing.retain(|&index| !is_aside(index));
    received.failures.retain(|&(index, _)| !is_aside(index));
    let mut failures: Vec<Listed> = (received.failures.iter())
        .map(|&(index, error)| asked[index].clone().listed(Reason::Failed(error)))
        .collect();
    failures.extend((received.holders.iter()).map(|&index| {
        let refused = Reason::Refused(Refusal::DestinationInsideSource);
        asked[index].clone().listed(refused)
    }));
    let mut missing = Vec::with_capacity(received.missing.len());
    for index in received.missing {
        let entry = &asked[index];
        let Some(below) = aiming.below(entry.to.as_ref()) else {
            failures.push(entry.clone().listed(Reason::Failed(ERROR_INVALID_NAME)));
            continue;
        };
        let path = units(&entry.path);
        let name = name_at(entry, name_of(&path));
        missing.push(Gone {
            path,
            name,
            below,
            before: retry.map(|retry| retry.before(index)),
        });
    }
    let selection = retry.map(Rerun::selection);
    let mut aimed = Vec::with_capacity(received.entries.len());
    for selected in received.entries {
        let entry = &asked[selected.index];
        if let Some(below) = aiming.below(entry.to.as_ref()) {
            let name = name_at(entry, selected.identity.name());
            aimed.push((selected, name, below));
        } else {
            failures.push(entry.clone().listed(Reason::Failed(ERROR_INVALID_NAME)));
        }
    }
    let mut renamed = Vec::new();
    let mut copied = Vec::new();
    // Each name is folded once, because a selection can hold 100,000 (#138).
    // An entry's name stands below the names of the folders it goes into.
    let folded: Vec<Vec<u16>> = (aimed.iter())
        .map(|(_, name, below)| folded_path(name, below))
        .collect();
    // Continue meets the names of the entries that already moved as well.
    let moved: Vec<Vec<u16>> = (missing.iter())
        .map(|gone| folded_path(&gone.name, &gone.below))
        .collect();
    // Those whose drive does not answer yet get a name of their own as well.
    let later: Vec<Vec<u16>> = (aside.entries.iter())
        .filter_map(|entry| {
            let below = aiming.below(entry.to.as_ref())?;
            let path = units(&entry.path);
            Some(folded_path(&name_at(entry, name_of(&path)), &below))
        })
        .collect();
    let mut named: HashMap<&[u16], usize> = HashMap::new();
    for path in folded.iter().chain(&moved).chain(&later) {
        *named.entry(path.as_slice()).or_default() += 1;
    }
    // On a share the read is a round trip, so only a retried move makes it, once.
    let target_serial = LazyCell::new(|| volume_serial(&destination.entry));
    let mut one_folder = OneFolder::new(&destination);
    for ((selected, name, below), folded) in aimed.into_iter().zip(&folded) {
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // A folder without a name is the destination, not an entry in it.
        let own_folder = if name.is_empty() {
            false
        } else if below.names.is_empty() {
            one_folder.is_home(&selected, &name, folded)
        } else {
            let folder = (below.names.iter()).fold(destination.identity.clone(), |folder, name| {
                folder.child(name)
            });
            selected.stays_in(&folder, name_of(folded))
        };
        // A share can hold folders of more than one volume, and Windows then
        // refuses the rename between them. The first run learns that from the
        // refusal. A later one asks, because the entry can have failed for
        // another reason since.
        let mut renames = moving && selected.identity.volume() == destination.identity.volume();
        if renames && let Some(retry) = retry {
            let refused = Reason::Failed(ERROR_NOT_SAME_DEVICE);
            renames = retry.files[selected.index].reason != refused
                && !is_elsewhere(&selected, *target_serial);
        }
        let shares = selection.as_ref().is_some_and(|selection| {
            selection.shares(&asked[selected.index].path, &below.names, &name)
        });
        // Only a folder is there in part: what a full disk stopped of a file
        // was deleted.
        let before = retry.map(|retry| {
            let before = retry.before(selected.index);
            Before {
                arrived: before.arrived && selected.folder(),
                ..before
            }
        });
        let source = Source {
            shared: shares || named[folded.as_slice()] > 1,
            selected,
            name,
            below,
            own_folder,
            before,
        };
        // A move of an entry into its own folder has nothing to copy.
        if renames || (moving && own_folder) {
            renamed.push(source);
        } else {
            copied.push(source);
        }
    }

    let mut volumes = BTreeMap::new();
    for volume in copied
        .iter()
        .chain(&renamed)
        .map(|source| source.selected.identity.volume())
        .chain(Some(destination.identity.volume()))
    {
        if !volumes.contains_key(volume) {
            volumes.insert(volume.to_vec(), read_volume(volume));
        }
    }
    let target_volume = destination.identity.volume();
    let target_storage = &volumes[target_volume];
    // The survey takes the selection for one source; each transfer below
    // has its own.
    let target = TargetVolume {
        hour_apart: (volumes.values()).any(|volume| volume.local_time != target_storage.local_time),
        ..TargetVolume::of(&destination)
    };

    let surveying = Surveying {
        rule,
        moving,
        target: &target,
        index,
        cancel,
        pause,
    };
    let renames = (renamed.iter()).map(|source| (source, Arrival::Renamed));
    let copies = copied.iter().map(|source| {
        let same_volume = source.selected.identity.volume() == target_volume;
        (source, target.arrival(false, same_volume))
    });
    let sources: Vec<(&Source, Arrival)> = renames.chain(copies).collect();
    let entries =
        survey(&sources, &destination, &surveying).map_err(Refusal::DestinationUnreadable)?;

    let others = (renamed.len() + missing.len()) as u64;
    let selected = copied.iter().map(|source| &source.selected);
    let counting = Counting::of_transfer(selected, others);

    // What a move only renames needs no room and no turn on a drive, so it does
    // not wait for the copies.
    let is_alone = renamed.is_empty();
    let copies_from = renamed.len();
    let mut pairs: Vec<(Vec<u16>, Pair)> = Vec::new();
    if !renamed.is_empty() || copied.is_empty() {
        let mut pair = Pair::default();
        for source in &renamed {
            source.uses(moving, &destination.identity, &mut pair.paths);
        }
        pair.renamed = renamed;
        pairs.push((target_volume.to_vec(), pair));
    }
    let mut copies: BTreeMap<Vec<u16>, Pair> = BTreeMap::new();
    for (place, source) in copied.into_iter().enumerate() {
        let volume = source.selected.identity.volume();
        if !copies.contains_key(volume) {
            copies.insert(volume.to_vec(), Pair::default());
        }
        let pair = copies.get_mut(volume).expect("the volume was added");
        source.uses(moving, &destination.identity, &mut pair.paths);
        pair.copied.push(source);
        pair.places.push(place);
    }
    pairs.extend(copies);
    let missing_count = missing.len() as u64;
    let given = units(root);
    let target_location = Location::new(
        &given,
        target_volume,
        target_storage.disks.clone(),
        operation::Access::None,
    );
    let writable: Vec<Surveyed> = (entries.iter().copied())
        .filter(|entry| {
            (entry.need.file.zip(target.max_file)).is_none_or(|(size, most)| size <= most)
        })
        .collect();
    let claim = claim(&writable, &destination, &target_location);
    let prepared = Prepared {
        entries: entries.len(),
        // The run counts each selected entry that no longer exists as an item
        // done.
        total: (entries.iter().map(|entry| entry.total))
            .sum::<Option<Total>>()
            .map(|total| Total {
                items: total.items + missing_count,
                ..total
            }),
    };
    // The renames start before the copies, so they must not decide their room.
    let no_room = Arc::new(Room::new(Vec::new()));
    let room = Arc::new(Room::new(entries[copies_from..].to_vec()));
    let destination = Arc::new(TransferDestination {
        received: destination,
        target: Initialization::default(),
    });
    let target_volume = destination.received.identity.volume();
    let work = pairs
        .into_iter()
        .map(|(volume, pair)| {
            let source_storage = &volumes[&volume];
            let devices = if let Some(source) = pair.copied.first() {
                let elsewhere = (volume != target_volume).then(|| {
                    let disks = source_storage.disks.clone();
                    let path = &source.selected.path;
                    let location = Location::new(path, &volume, disks, operation::Access::Read);
                    (location, source_storage.class)
                });
                Plan::copy((target_location.clone(), target_storage.class), elsewhere)
            } else {
                Plan::beside(vec![target_location.clone()])
            };
            let mut target = target;
            if volume != target_volume {
                target.clone_cluster = None;
            }
            target.hour_apart = source_storage.local_time != target_storage.local_time;
            let transfer = Transfer {
                destination: Arc::clone(&destination),
                room: Arc::clone(if pair.copied.is_empty() {
                    &no_room
                } else {
                    &room
                }),
                is_alone,
                paths: Arc::new(pair.paths),
                // The first pair lists them for the whole transfer.
                missing: std::mem::take(&mut missing),
                renamed: pair.renamed,
                copied: pair.copied,
                places: pair.places,
                moving,
                plan: CopyPlan::between(
                    [source_storage.class, target_storage.class],
                    settings,
                    source_storage.layout(target_storage),
                ),
                local: Local {
                    source: source_storage.is_local(),
                    destination: target_storage.is_local(),
                },
                drives: Drives::of(
                    drives(&volume, source_storage, &settings.workers),
                    drives(target_volume, target_storage, &settings.workers),
                ),
                target,
            };
            (devices, Work::Transfer(Box::new(transfer)))
        })
        .collect();
    Ok(Ready {
        counting: prepared.total.is_none().then_some(counting),
        prepared,
        failures,
        claim,
        paths: None,
        resolved: None,
        aside,
        work,
    })
}

/// The entries of one [`Transfer`].
#[derive(Default)]
struct Pair {
    renamed: Vec<Source>,
    copied: Vec<Source>,
    /// [`Transfer::places`].
    places: Vec<usize>,
    paths: Paths,
}

/// Whether `file_system` is FAT, FAT32 or exFAT.
pub(crate) fn is_fat(file_system: &str) -> bool {
    file_system.to_ascii_uppercase().contains("FAT")
}

impl TargetVolume {
    /// What the volume of `destination` can do.
    pub(crate) fn of(destination: &Destination) -> TargetVolume {
        let flags = destination.entry.volume_flags().ok();
        let supports = |flag| flags.is_some_and(|flags| flags & flag != 0);
        let sparse_files = supports(FILE_SUPPORTS_SPARSE_FILES);
        let file_system = destination.entry.file_system_name().unwrap_or_default();
        let cluster = || {
            let mut root = destination.identity.volume().to_vec();
            root.push(BACKSLASH);
            cluster_size(&root).ok()
        };
        TargetVolume {
            sparse_copy: sparse_files && windows_build() >= COPY_FILE_22H2_BUILD,
            sparse_files,
            fat: is_fat(&file_system),
            max_file: max_file_size(&file_system),
            // Flags that cannot be read refuse nothing.
            links: flags.is_none() || supports(FILE_SUPPORTS_REPARSE_POINTS),
            encrypts: flags.is_none() || supports(FILE_SUPPORTS_ENCRYPTION),
            streams: flags.is_none() || supports(FILE_NAMED_STREAMS),
            // A cluster size that cannot be read leaves the ring's copy.
            clone_cluster: (supports(FILE_SUPPORTS_BLOCK_REFCOUNTING).then(cluster)).flatten(),
            hour_apart: false,
        }
    }

    /// How an entry gets there, which is on the `same_volume` or not.
    pub(crate) fn arrival(&self, moving: bool, same_volume: bool) -> Arrival {
        match (moving, same_volume) {
            (true, true) => Arrival::Renamed,
            (false, true) if self.clone_cluster.is_some() => Arrival::Cloned,
            _ => Arrival::Copied,
        }
    }

    /// The bytes that a copy of `file` takes there: its allocated size when a
    /// sparse file stays sparse, and otherwise its full size.
    pub(crate) fn bytes_of(&self, file: &Selected) -> u64 {
        let size = file.stat.size;
        if self.sparse_copy && file.tag.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
            allocated_size(&file.verbatim).unwrap_or(size)
        } else {
            size
        }
    }
}

/// What `entries` take of the drive that holds `destination`, which is at
/// `location`, as far as it is [known](crate::fit::Need::known).
fn claim(entries: &[Surveyed], destination: &Destination, location: &Location) -> Option<Claim> {
    let (net, gross) = (entries.iter()).fold((0i64, 0u64), |(net, gross), entry| {
        let known = entry.need.known();
        // What is known of an entry without a total stands for its total.
        let total = (entry.total).map_or(u64::try_from(known).unwrap_or(0), |total| total.bytes);
        (net.saturating_add(known), gross.saturating_add(total))
    });
    let net = u64::try_from(net).ok().filter(|&net| net > 0)?;
    Some(Claim {
        volume: destination.identity.volume().to_vec(),
        drive: location.name.clone(),
        folder: destination.verbatim.clone(),
        net,
        // What a merge will skip is not known here.
        writes: gross,
        gross,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conflicts::Run;
    use crate::tests::{NoIndex, Scratch};

    /// One file in use must not hold the others. A part that took the room of
    /// another entry would list a file that fits as one without room.
    #[test]
    fn only_an_entry_in_use_waits() {
        let scratch = Scratch::new("in-use");
        let sources = vec![scratch.write("a.bin", b"a"), scratch.write("b.bin", b"b")];
        let request = Request::Copy {
            policy: Policy::default(),
            sources,
            destination: Asked::Folder(scratch.path("out")),
            left_out: Vec::new(),
        };
        let preparing = Preparation {
            settings: &SpeedSettings::automatic(),
            rule: Rule {
                choice: Some(Policy::default()),
                run: Run::First { started: None },
            },
            index: &NoIndex,
            cancel: &Arc::default(),
            pause: None,
            retry: None,
            lost: &[],
        };
        let ready = prepare(&request, &preparing).expect("prepared");
        let [(_, Work::Transfer(whole))] = &ready.work[..] else {
            panic!("one copy")
        };
        let mut used = Paths::default();
        used.change(&whole.copied[0].selected.identity);
        let parts: Vec<_> = (ready.apart(&[(OperationId(7), Arc::new(used))]).work.iter())
            .map(|(_, work)| {
                let Work::Transfer(part) = work else {
                    panic!("a copy")
                };
                let name = String::from_utf16_lossy(&part.copied[0].name);
                (name, part.places.clone(), part.room.entries.len())
            })
            .collect();
        let expected = [("b.bin", vec![1], 2), ("a.bin", vec![0], 1)];
        assert_eq!(
            parts,
            expected.map(|(name, places, room)| (name.to_owned(), places, room))
        );
    }

    /// The place of a listed entry comes from a report file, so a damaged one
    /// must not lead a copy out of the destination.
    #[test]
    fn a_place_outside_the_destination_names_no_folder() {
        let names = |folder: &str| names_below(Path::new(r"D:\out"), Path::new(folder));
        let wide = |name: &str| name.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(
            names(r"D:\out\Music\2026"),
            Some(vec![wide("Music"), wide("2026")])
        );
        assert_eq!(names(r"D:\out"), Some(Vec::new()));
        assert_eq!(names(r"D:\out\..\other"), None);
        assert_eq!(names(r"D:\other"), None);
    }
}
