//! Preparation applies "What an operation receives", takes copy/move totals
//! from gozlerd without walking to count (D5), and splits transfers by source
//! and destination volume with their physical devices. The run decides what
//! fits on the drive. Copy and move keep no file list: the run walks the disk.
//! Synchronization opens its roots here and compares after admission.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_winfs::{Access, Reparse, cluster_size, free_space, open_entry, windows_build};

use crate::again::{Branch, Rerun};
use crate::conflicts::{Before, Rule};
use crate::copy::{Source, TargetVolume};
use crate::fit::{Claim, NoFit, Space, fit};
use crate::identity::Identity;
use crate::listing::{BACKSLASH, join, name_of};
use crate::location::Location;
use crate::names::fold;
use crate::operation::{
    self, Destination as Asked, End, Initialization, Left, Listed, Pause, Place, Prepared, Reason,
    Refusal, Request, Total,
};
use crate::place::{Below, Target};
use crate::queue::Session;
use crate::receive::{Destination, Selected, left, plain, receive, verbatim};
use crate::ring_plan::Layout;
use crate::settings::SpeedSettings;
use crate::survey::{Surveyed, Surveying, survey};
use crate::totals::Index;
use crate::volumes::{CopyPlan, max_file_size, read_volume};
use crate::waits::Plan;
use crate::win32::{
    COPY_FILE_22H2_BUILD, ERROR_INVALID_NAME, FILE_ATTRIBUTE_DIRECTORY,
    FILE_SUPPORTS_BLOCK_REFCOUNTING, FILE_SUPPORTS_REPARSE_POINTS, FILE_SUPPORTS_SPARSE_FILES,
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
    /// The request with prepare's decisions, which the queue keeps and saves
    /// instead of the asked one, so Continue after a crash writes where the
    /// run wrote: the destination of a [`Asked::Typed`] one, or a batch
    /// rename's names, identities and temporary names.
    pub(crate) resolved: Option<Request>,
}

pub(crate) enum Work {
    Compare(Box<crate::sync::windows::Roots>),
    Synchronize(Box<crate::sync::windows::Review>),
    Delete {
        entries: Vec<Selected>,
        /// Selected entries that no longer exist, which count as deleted.
        missing: u64,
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

/// A copy or a move.
pub(crate) struct Transfer {
    pub(crate) destination: Arc<TransferDestination>,
    /// Its entries that no longer exist.
    pub(crate) missing: Vec<Gone>,
    /// A move's entries on the destination's volume, which are renamed.
    pub(crate) renamed: Vec<Source>,
    /// The entries copied; for a move, each is deleted after its copy.
    pub(crate) copied: Vec<Source>,
    /// The index of each of `copied` in [`TransferDestination::entries`].
    pub(crate) places: Vec<usize>,
    pub(crate) moving: bool,
    pub(crate) plan: CopyPlan,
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

/// The destination as the run writes to it, and what keeps each entry of
/// [`TransferDestination::entries`] from going there.
type Fitted = (Arc<Target>, Arc<[Option<NoFit>]>);

pub(crate) struct TransferDestination {
    pub(crate) received: Destination,
    /// The entries of every transfer to it, those of one drive first renamed
    /// and then copied, in the order in which they get their room.
    pub(crate) entries: Vec<Surveyed>,
    /// The destination, and which of `entries` go, decided once for every
    /// transfer before the first write.
    pub(crate) ready: Initialization<Result<Fitted, End>>,
}

impl TransferDestination {
    /// Decides which of its entries go, by [`fit`], as the drive is now.
    /// `ahead` gives the bytes that the operations before this one will still
    /// write to a volume. Refuses only when none can go for want of room; a
    /// disk that fills all the same stops the copy.
    pub(crate) fn admit(
        &self,
        max_file: Option<u64>,
        ahead: &dyn Fn(&[u16]) -> u64,
    ) -> Result<Vec<Option<NoFit>>, Refusal> {
        let free = free_space(&self.received.verbatim).ok();
        let room = free.map(|free| free.saturating_sub(ahead(self.received.identity.volume())));
        let needs = self.entries.iter().map(|entry| entry.need);
        let fits = fit(needs, Space { room, max_file });
        if let Some(free) = room
            && !fits.is_empty()
            && fits.iter().all(|fit| *fit == Some(NoFit::NoSpace))
        {
            let needed = (self.entries.iter())
                .filter_map(|entry| u64::try_from(entry.need.bytes?).ok())
                .fold(0, u64::saturating_add);
            return Err(Refusal::TooLittleSpace { needed, free });
        }
        Ok(fits)
    }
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
            let (plan, roots) = crate::sync::windows::Roots::open(source, destination, *mirror)?;
            Ok(one(plan, Work::Compare(Box::new(roots))))
        }
        Request::Delete { sources } => {
            if let Some(retry) = preparing.retry {
                return Ok(delete_again(retry));
            }
            let (received, _) = receive(sources, None, cancel, pause)?;
            let entries = (received.entries.iter())
                .map(|entry| (entry.path.as_slice(), entry.identity.volume()));
            let plan = Plan::beside(locations(entries, operation::Access::None));
            Ok(Ready {
                prepared: Prepared {
                    entries: received.entries.len(),
                    // The queue asks gozlerd once the delete runs (`Counting`).
                    total: None,
                },
                failures: (received.failures.iter())
                    .map(|&(index, error)| {
                        Listed::new(sources[index].clone(), Reason::Failed(error))
                    })
                    .collect(),
                work: vec![(
                    plan,
                    Work::Delete {
                        entries: received.entries,
                        missing: received.missing.len() as u64,
                    },
                )],
                claim: None,
                resolved: None,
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
            let path: Vec<u16> = path.as_os_str().encode_wide().collect();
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
        resolved: None,
    }
}

fn prefix(component: Component<'_>) -> OsString {
    component.as_os_str().to_ascii_uppercase()
}

pub(crate) fn synchronize(
    request: &Request,
    destination: &Asked,
    preparing: &Preparation<'_>,
) -> Result<Ready, Refusal> {
    let Request::Synchronize { source, mirror, .. } = request else {
        unreachable!("only explicit synchronization carries a destination choice");
    };
    let sources = std::slice::from_ref(source);
    let decided = match destination {
        Asked::Typed(path) => decide_typed(sources, path),
        destination => destination.clone(),
    };
    let target = match decided {
        Asked::Folder(folder) => folder.join(source.file_name().ok_or(Refusal::SourceUnavailable)?),
        Asked::Named { folder, name } => folder.join(name),
        Asked::Typed(_) => unreachable!("typed destinations were decided above"),
    };
    // Validate identities before creating a missing destination, so an
    // overlapping root cannot create folders inside its source.
    let (received, _) = receive(sources, Some(&target), preparing.cancel, preparing.pause)?;
    if received.entries.len() != 1 || !received.entries[0].folder() {
        return Err(Refusal::SourceUnavailable);
    }
    std::fs::create_dir_all(&target).map_err(|error| {
        Refusal::DestinationUnreadable(error.raw_os_error().unwrap_or(5) as u32)
    })?;
    let resolved = Request::Synchronize {
        source: source.clone(),
        destination: target,
        mirror: *mirror,
    };
    let mut ready = prepare(&resolved, preparing)?;
    ready.resolved = Some(resolved);
    Ok(ready)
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
        .map(|(path, volume)| Location::new(path, volume, read_volume(volume).disks, access))
        .collect()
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
        resolved: None,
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
        Plan::of(vec![location]),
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
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        open_entry(&verbatim(&units), Access::Inspect, reparse)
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
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        open_entry(&verbatim(&units), Access::Inspect, Reparse::Follow)
            .and_then(|entry| entry.final_path())
            .map(Identity::new)
    };
    let parent = same_folder(source.parent()?).ok()?;
    if same_folder(folder).ok()? != parent {
        return None;
    }
    let path: Vec<u16> = source.as_os_str().encode_wide().collect();
    Some(rename(path, name))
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
    let folder: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let folder = plain(&verbatim(&folder));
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
    } = *preparing;
    let paths: Vec<&Path> = asked.iter().map(|entry| entry.path.as_path()).collect();
    let (received, destination) = receive(&paths, Some(root), cancel, pause)?;
    let destination = destination.expect("a destination was given");
    let mut aiming = Aiming::new(&destination);
    let mut failures: Vec<Listed> = (received.failures.iter())
        .map(|&(index, error)| asked[index].clone().listed(Reason::Failed(error)))
        .collect();
    let mut missing = Vec::with_capacity(received.missing.len());
    for index in received.missing {
        let entry = &asked[index];
        let Some(below) = aiming.below(entry.to.as_ref()) else {
            failures.push(entry.clone().listed(Reason::Failed(ERROR_INVALID_NAME)));
            continue;
        };
        let path: Vec<u16> = entry.path.as_os_str().encode_wide().collect();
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
        .map(|(_, name, below)| {
            (below.names.iter().rev()).fold(fold(name), |path, folder| join(&fold(folder), &path))
        })
        .collect();
    let mut named: HashMap<&[u16], usize> = HashMap::new();
    for path in &folded {
        *named.entry(path.as_slice()).or_default() += 1;
    }
    for ((selected, name, below), folded) in aimed.into_iter().zip(&folded) {
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let own_folder = if below.names.is_empty() {
            selected.stays_in(&destination.identity, folded)
        } else {
            let folder = (below.names.iter()).fold(destination.identity.clone(), |folder, name| {
                folder.child(name)
            });
            selected.stays_in(&folder, name_of(folded))
        };
        let same_volume = selected.identity.volume() == destination.identity.volume();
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
        if moving && same_volume {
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
    let volume_flags = destination.entry.volume_flags().ok();
    let flags = volume_flags.unwrap_or(0);
    let clones = flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0;
    let sparse_files = flags & FILE_SUPPORTS_SPARSE_FILES != 0;
    let sparse = sparse_files && windows_build() >= COPY_FILE_22H2_BUILD;
    let file_system = destination.entry.file_system_name().unwrap_or_default();
    let volume_root: Vec<u16> = target_volume
        .iter()
        .copied()
        .chain(Some(BACKSLASH))
        .collect();
    let target = TargetVolume {
        sparse_copy: sparse,
        sparse_files,
        fat: file_system.to_ascii_uppercase().contains("FAT"),
        max_file: max_file_size(&file_system),
        // Flags that cannot be read refuse no link.
        links: volume_flags.is_none_or(|flags| flags & FILE_SUPPORTS_REPARSE_POINTS != 0),
        // A cluster size that cannot be read leaves the ring's copy.
        clone_cluster: clones.then(|| cluster_size(&volume_root).ok()).flatten(),
    };

    let surveying = Surveying {
        rule,
        sparse_stays: sparse,
        index,
        cancel,
        pause,
    };
    let sources: Vec<(&Source, bool)> = (renamed.iter().map(|source| (source, false)))
        .chain(copied.iter().map(|source| (source, true)))
        .collect();
    let mut surveyed =
        survey(&sources, &destination, &surveying).map_err(Refusal::DestinationUnreadable)?;
    if clones {
        // A clone takes almost nothing, and a refused one takes the size.
        for (&(source, copies), entry) in sources.iter().zip(&mut surveyed) {
            if copies && source.selected.identity.volume() == target_volume {
                entry.need.bytes = None;
            }
        }
    }

    let mut entries = Vec::with_capacity(surveyed.len());
    let mut pairs: BTreeMap<Vec<u16>, Pair> = BTreeMap::new();
    for ((source, copies), entry) in (renamed.into_iter().map(|source| (source, false)))
        .chain(copied.into_iter().map(|source| (source, true)))
        .zip(surveyed)
    {
        let volume = source.selected.identity.volume();
        if !pairs.contains_key(volume) {
            pairs.insert(volume.to_vec(), Pair::default());
        }
        let pair = pairs.get_mut(volume).expect("the volume was added");
        if copies {
            pair.copied.push(source);
            pair.places.push(entries.len());
        } else {
            pair.renamed.push(source);
        }
        entries.push(entry);
    }
    if pairs.is_empty() {
        pairs.insert(target_volume.to_vec(), Pair::default());
    }
    let missing_count = missing.len() as u64;
    let given: Vec<u16> = root.as_os_str().encode_wide().collect();
    let target_location = Location::new(
        &given,
        target_volume,
        target_storage.disks.clone(),
        operation::Access::Write,
    );
    let writable: Vec<Surveyed> = (entries.iter().copied())
        .filter(|entry| {
            (entry.need.file.zip(target.max_file)).is_none_or(|(size, most)| size <= most)
        })
        .collect();
    let claim = claim(&writable, &destination, &target_location);
    let work = pairs
        .into_iter()
        .map(|(volume, pair)| {
            let source_storage = &volumes[&volume];
            let layout = if source_storage
                .disks
                .iter()
                .any(|disk| target_storage.disks.contains(disk))
            {
                Layout::OneDisk
            } else {
                Layout::TwoDisks
            };
            let access = match (volume == target_volume, pair.copied.is_empty()) {
                (false, _) => operation::Access::Write,
                (true, false) => operation::Access::Both,
                (true, true) => operation::Access::None,
            };
            let mut locations = vec![Location {
                access,
                ..target_location.clone()
            }];
            if let Some(source) = pair.renamed.iter().chain(&pair.copied).next()
                && volume != target_volume
            {
                let disks = source_storage.disks.clone();
                let path = &source.selected.path;
                locations.push(Location::new(path, &volume, disks, operation::Access::Read));
            }
            let devices = Plan::of(locations);
            let mut target = target;
            if volume != target_volume {
                target.clone_cluster = None;
            }
            (
                devices,
                pair,
                CopyPlan::new(
                    source_storage.class.max(target_storage.class),
                    settings,
                    layout,
                ),
                target,
                std::mem::take(&mut missing),
            )
        })
        .collect::<Vec<_>>();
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
    let destination = Arc::new(TransferDestination {
        received: destination,
        entries,
        ready: Initialization::default(),
    });
    let work = work
        .into_iter()
        .map(|(devices, pair, plan, target, missing)| {
            (
                devices,
                Work::Transfer(Box::new(Transfer {
                    destination: Arc::clone(&destination),
                    missing,
                    renamed: pair.renamed,
                    copied: pair.copied,
                    places: pair.places,
                    moving,
                    plan,
                    target,
                })),
            )
        })
        .collect();
    Ok(Ready {
        prepared,
        failures,
        claim,
        resolved: None,
        work,
    })
}

/// The entries of a transfer that come from one volume.
#[derive(Default)]
struct Pair {
    renamed: Vec<Source>,
    copied: Vec<Source>,
    /// [`Transfer::places`].
    places: Vec<usize>,
}

/// What `entries` take of the drive that holds `destination`, which is at
/// `location`. An entry of which the bytes are not known claims nothing.
fn claim(entries: &[Surveyed], destination: &Destination, location: &Location) -> Option<Claim> {
    let known = (entries.iter()).filter_map(|entry| Some((entry.need.bytes?, entry.total?.bytes)));
    let (net, gross) = known.fold((0i64, 0u64), |(net, gross), (bytes, total)| {
        (net.saturating_add(bytes), gross.saturating_add(total))
    });
    let net = u64::try_from(net).ok().filter(|&net| net > 0)?;
    Some(Claim {
        volume: destination.identity.volume().to_vec(),
        drive: location.name.clone(),
        folder: destination.verbatim.clone(),
        net,
        gross,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
