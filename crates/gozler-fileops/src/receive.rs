//! What an operation receives: the selected entries, each read from the
//! disk with its identity (D12), and the destination.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use gozler_winfs::{Access, AttributeTag, Entry, EntryStat, FileIdentity, Reparse, open_entry};

use crate::identity::{Identity, PathTrie, outermost};
use crate::listing::{BACKSLASH, LISTING_WORDS, file_size, list, read_names};
use crate::names::{Names, fold};
use crate::operation::{Left, Listed, Pause, Place, Reason, Refusal};
use crate::waits::STILL;
use crate::win32::{FILE_ATTRIBUTE_DIRECTORY, is_gone};

/// Windows' "The directory name is invalid", for a destination that is a
/// file.
const ERROR_DIRECTORY: u32 = 267;

/// From this many selected entries in one folder, they are read from one
/// listing of the folder instead of one open each, which takes about 0.2 ms:
/// 20 s for 100,000 files (#138).
const LISTED_FROM: usize = 16;

/// The listing stops after this many entries for each name it looks for, so
/// a few names in a large folder cost no more than their opens.
const LISTED_PER_NAME: usize = 32;

/// How often [`read_volumes`] looks for a cancel and for a silent volume.
const LOOK: Duration = Duration::from_millis(100);

/// What a selected entry fails with whose volume does not answer: Windows'
/// "The semaphore timeout period has expired", which a share gives then.
const ERROR_SEM_TIMEOUT: u32 = 121;

/// A selected entry that exists and whose identity was read.
#[derive(Debug)]
pub(crate) struct Selected {
    /// Its index in the sources that [`receive`] got.
    pub(crate) index: usize,
    /// The path as the window gave it, for the result.
    pub(crate) path: Vec<u16>,
    /// The path to open: with the `\\?\` or `\\?\UNC\` prefix.
    pub(crate) verbatim: Vec<u16>,
    pub(crate) identity: Identity,
    /// What it was when it was received, for prepare; the walks read what
    /// it is again when they reach it.
    pub(crate) tag: AttributeTag,
    pub(crate) stat: EntryStat,
}

impl Selected {
    pub(crate) fn folder(&self) -> bool {
        self.tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }

    pub(crate) fn size(&self) -> Option<u64> {
        file_size(self.tag.attributes, self.stat.size)
    }

    /// Whether it would go into its own folder under its own name, when it
    /// is to go into `folder` and `folded` is the name it is to get there,
    /// folded. Under a new name it is a copy or a rename beside itself.
    pub(crate) fn stays_in(&self, folder: &Identity, folded: &[u16]) -> bool {
        self.identity.parent().as_ref() == Some(folder) && folded == fold(self.identity.name())
    }
}

/// The folder a copy or a move writes into, opened following links: the
/// destination, or the nearest folder above it that exists, below which the
/// run creates the missing folders.
pub(crate) struct Destination {
    /// The folder that opened.
    pub(crate) verbatim: Vec<u16>,
    /// The destination's identity: the target's when the folder that opened
    /// is a link, with the missing folders' names.
    pub(crate) identity: Identity,
    /// The folder that opened, whose volume prepare checks.
    pub(crate) entry: Entry,
    /// The names of the folders that do not exist yet, the top one first.
    pub(crate) missing: Vec<Vec<u16>>,
}

impl Destination {
    /// Its names now; none while it does not exist. Each call lists it
    /// through a handle of its own, because a handle's listing goes on where
    /// its last read stopped, so a second listing of one handle would find
    /// the folder empty.
    pub(crate) fn names(&self, page: &mut [u64], stopped: impl Fn() -> bool) -> Result<Names, u32> {
        if !self.missing.is_empty() {
            return Ok(Names::default());
        }
        let folder = self
            .entry
            .reopen(Access::List)
            .map_err(|error| error.code)?;
        read_names(&folder, page, stopped)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Received {
    /// The outermost selected entries, in selection order.
    pub(crate) entries: Vec<Selected>,
    /// The indices of the sources that no longer exist, each on a volume that
    /// opens: on a drive that is unplugged nothing is known to be gone.
    pub(crate) missing: Vec<usize>,
    /// The indices of the sources whose identity cannot be read, with
    /// Windows' error. The operation does not touch them.
    pub(crate) failures: Vec<(usize, u32)>,
    /// Those of `failures` whose volume did not answer while the others were
    /// read. It can still answer later.
    pub(crate) silent: HashSet<usize>,
    /// The indices of the selected folders that hold the destination, or are
    /// it. The operation does not touch them.
    pub(crate) holders: Vec<usize>,
}

impl Received {
    /// Takes in what a thread `read` of the sources with these `indices`.
    fn take_in(&mut self, read: Received, indices: &[usize]) {
        let entries = read.entries.into_iter().map(|entry| Selected {
            index: indices[entry.index],
            ..entry
        });
        self.entries.extend(entries);
        (self.missing).extend(read.missing.into_iter().map(|at| indices[at]));
        let failures = read.failures.into_iter();
        (self.failures).extend(failures.map(|(at, error)| (indices[at], error)));
    }
}

/// Reads each selected entry and the destination. An entry below another
/// selected folder, or a second spelling of one, is dropped. A selected folder
/// that holds the destination is left out, and refuses the operation only when
/// nothing else is selected. Stops early, with what it has read, when `cancel`
/// is set.
pub(crate) fn receive(
    sources: &[impl AsRef<Path>],
    destination: Option<&Path>,
    cancel: &AtomicBool,
    pause: Option<&Pause>,
) -> Result<(Received, Option<Destination>), Refusal> {
    let paths: Vec<Vec<u16>> = (sources.iter())
        .map(|source| source.as_ref().as_os_str().encode_wide().collect())
        .collect();
    let mut received = read_volumes(paths, cancel, pause);
    let mut selected = std::mem::take(&mut received.entries);
    let destination = match destination {
        Some(destination) => Some(open_destination(destination, cancel, pause)?),
        None => None,
    };
    // Before the entries below a selected folder are dropped, because those of
    // one that is left out go on their own.
    if let Some(destination) = &destination {
        let holding = holding(destination, &selected);
        let is_all = holding.len() == selected.len()
            && received.missing.is_empty()
            && received.failures.is_empty();
        if is_all && !holding.is_empty() {
            return Err(Refusal::DestinationInsideSource);
        }
        let mut at = 0..;
        selected.retain(|entry| {
            let holds = at.next().is_some_and(|at| holding.contains(&at));
            if holds {
                received.holders.push(entry.index);
            }
            !holds
        });
    }
    let identities: Vec<Identity> = selected.iter().map(|s| s.identity.clone()).collect();
    let kept = outermost(&identities);
    let mut selected: Vec<Option<Selected>> = selected.into_iter().map(Some).collect();
    received.entries = kept
        .into_iter()
        .map(|i| selected[i].take().expect("each kept index is distinct"))
        .collect();
    Ok((received, destination))
}

/// The paths of one volume, which a thread reads.
struct Reading {
    /// Their indices in the sources.
    indices: Vec<usize>,
    /// It beats for each entry that the thread reads.
    pause: Arc<Pause>,
    beats: u64,
    since: Instant,
}

/// Reads the entries at `paths`, those of each volume on a thread of its own.
/// Once one volume is read, the entries of another that stands still are
/// [`Received::silent`]. The thread of that one stays behind in the call that
/// does not return, and owns all that it uses.
fn read_volumes(paths: Vec<Vec<u16>>, cancel: &AtomicBool, pause: Option<&Pause>) -> Received {
    let mut volumes: HashMap<Vec<u16>, Vec<usize>> = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        (volumes.entry(volume_root(&verbatim(path))).or_default()).push(index);
    }
    // One that can be paused runs already, on the volumes it was prepared for.
    if volumes.len() < 2 || pause.is_some() {
        return read(&paths, cancel, pause);
    }
    let over = Arc::new(AtomicBool::new(false));
    let (done, answers) = mpsc::channel();
    let mut reading: HashMap<usize, Reading> = HashMap::new();
    for (at, indices) in volumes.into_values().enumerate() {
        let paths: Vec<Vec<u16>> = indices.iter().map(|&index| paths[index].clone()).collect();
        let pause = Arc::<Pause>::default();
        let (done, over, beating) = (done.clone(), Arc::clone(&over), Arc::clone(&pause));
        gozler_winfs::threads::spawn(move || {
            let _ = done.send((at, read(&paths, &over, Some(&beating))));
        });
        let volume = Reading {
            indices,
            pause,
            beats: 0,
            since: Instant::now(),
        };
        reading.insert(at, volume);
    }
    let mut received = Received::default();
    let mut has_answer = false;
    while !reading.is_empty() && !cancel.load(Ordering::Relaxed) {
        match answers.recv_timeout(LOOK) {
            Ok((at, read)) => {
                if let Some(volume) = reading.remove(&at) {
                    received.take_in(read, &volume.indices);
                    has_answer = true;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => unreachable!("this function holds a sender"),
        }
        reading.retain(|_, volume| {
            let beats = volume.pause.beats();
            if beats != volume.beats {
                (volume.beats, volume.since) = (beats, Instant::now());
            }
            let is_silent = has_answer && volume.since.elapsed() >= STILL;
            if is_silent {
                let failed = volume.indices.iter().map(|&at| (at, ERROR_SEM_TIMEOUT));
                received.failures.extend(failed);
                received.silent.extend(&volume.indices);
            }
            !is_silent
        });
    }
    over.store(true, Ordering::Relaxed);
    received.entries.sort_unstable_by_key(|entry| entry.index);
    received.missing.sort_unstable();
    received.failures.sort_unstable();
    received
}

/// Reads the entries at `paths`, all of them, in their order.
fn read(paths: &[Vec<u16>], cancel: &AtomicBool, pause: Option<&Pause>) -> Received {
    let mut received = Received::default();
    let mut listed = read_listed(paths, cancel, pause);
    let mut roots: HashMap<Vec<u16>, bool> = HashMap::new();
    let mut is_there = |verbatim: &[u16]| {
        *(roots.entry(volume_root(verbatim)))
            .or_insert_with_key(|root| open_entry(root, Access::Inspect, Reparse::Follow).is_ok())
    };
    for (index, (path, from_listing)) in paths.iter().zip(&mut listed).enumerate() {
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(entry) = from_listing.take() {
            received.entries.push(entry);
            continue;
        }
        let verbatim = verbatim(path);
        let read = open_entry(&verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.final_path()?, entry.attribute_tag()?, entry.stat()?)));
        match read {
            Ok((identity, tag, stat)) => received.entries.push(Selected {
                index,
                path: path.clone(),
                verbatim,
                identity: Identity::new(identity),
                tag,
                stat,
            }),
            Err(error) if is_gone(error.code) && is_there(&verbatim) => {
                received.missing.push(index);
            }
            Err(error) => received.failures.push((index, error.code)),
        }
    }
    received
}

/// The entries of one folder that a listing of it looks for.
pub(crate) struct Wanted<'a> {
    names: RefCell<HashMap<&'a [u16], Vec<usize>>>,
    /// How many more entries the listing may read.
    budget: Cell<usize>,
    cancel: &'a AtomicBool,
    pause: Option<&'a Pause>,
}

impl Wanted<'_> {
    /// Whether the listing ends. A folder of a million entries takes seconds,
    /// so Pause holds it between pages.
    pub(crate) fn is_over(&self) -> bool {
        if let Some(pause) = self.pause {
            pause.wait(self.cancel);
        }
        self.cancel.load(Ordering::Relaxed)
            || self.names.borrow().is_empty()
            || self.budget.get() == 0
    }

    /// The indices of the paths that the listed entry `name` is.
    pub(crate) fn take(&self, name: &[u16]) -> Vec<usize> {
        self.budget.set(self.budget.get().saturating_sub(1));
        self.names.borrow_mut().remove(name).unwrap_or_default()
    }
}

/// Opens each folder that holds at least [`LISTED_FROM`] of `paths`, and gives
/// it to `read` with its final path and the names to look for. An entry that
/// the listing does not name exactly, such as one given by its short name, is
/// left for its own open, and so are those of a folder that does not open.
pub(crate) fn find_listed(
    paths: &[Vec<u16>],
    cancel: &AtomicBool,
    pause: Option<&Pause>,
    mut read: impl FnMut(&Entry, &Identity, &Wanted<'_>),
) {
    let mut folders: HashMap<&[u16], HashMap<&[u16], Vec<usize>>> = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if let Some(at) = path.iter().rposition(|&unit| unit == BACKSLASH)
            && at + 1 < path.len()
        {
            let names = folders.entry(&path[..at]).or_default();
            names.entry(&path[at + 1..]).or_default().push(index);
        }
    }
    for (folder, names) in folders {
        if names.values().map(Vec::len).sum::<usize>() < LISTED_FROM {
            continue;
        }
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut path = verbatim(folder);
        // A root opens as a folder only with its backslash.
        if is_volume_root(&path) {
            path.push(BACKSLASH);
        }
        let Ok(entry) = open_entry(&path, Access::List, Reparse::Follow) else {
            continue;
        };
        let Ok(identity) = entry.final_path().map(Identity::new) else {
            continue;
        };
        let wanted = Wanted {
            budget: Cell::new(names.len() * LISTED_PER_NAME),
            names: RefCell::new(names),
            cancel,
            pause,
        };
        read(&entry, &identity, &wanted);
    }
}

/// The selected entries that [`find_listed`] finds: the identity is the
/// folder's final path and the listed name, which is the entry's final path.
/// The others stay `None`.
pub(crate) fn read_listed(
    paths: &[Vec<u16>],
    cancel: &AtomicBool,
    pause: Option<&Pause>,
) -> Vec<Option<Selected>> {
    let mut read: Vec<Option<Selected>> = paths.iter().map(|_| None).collect();
    let mut page = vec![0u64; LISTING_WORDS];
    find_listed(paths, cancel, pause, |folder, identity, wanted| {
        // A folder that cannot be listed leaves its entries to their opens.
        let _ = list(
            folder,
            &mut page,
            || wanted.is_over(),
            |listed| {
                let Ok(listed) = listed else {
                    return;
                };
                for index in wanted.take(&listed.name) {
                    read[index] = Some(Selected {
                        index,
                        path: paths[index].clone(),
                        verbatim: verbatim(&paths[index]),
                        identity: identity.child(&listed.name),
                        tag: AttributeTag {
                            attributes: listed.attributes,
                            reparse_tag: listed.reparse_tag.unwrap_or(0),
                        },
                        stat: EntryStat {
                            size: listed.size,
                            created: listed.created,
                            last_write: listed.last_write,
                        },
                    });
                }
            },
        );
    });
    read
}

/// The destination is a folder the person chose, so it is opened following
/// links, and its identity is its target's. A folder that does not exist is
/// opened at the nearest folder above it that exists; any other error
/// refuses, and so does a file in its place.
pub(crate) fn open_destination(
    destination: &Path,
    cancel: &AtomicBool,
    pause: Option<&Pause>,
) -> Result<Destination, Refusal> {
    let path: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let mut verbatim = verbatim(&path);
    while verbatim.last() == Some(&BACKSLASH) && !is_volume_root(&verbatim) {
        verbatim.pop();
    }
    let mut missing = Vec::new();
    let entry = loop {
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(Refusal::SourceUnavailable);
        }
        match open_entry(&verbatim, Access::List, Reparse::Follow) {
            Ok(entry) => break entry,
            Err(error) if is_gone(error.code) => {
                let parent = (verbatim.iter().rposition(|&unit| unit == BACKSLASH))
                    .filter(|_| !is_volume_root(&verbatim));
                let Some(at) = parent else {
                    return Err(Refusal::DestinationMissing);
                };
                missing.push(verbatim.split_off(at)[1..].to_vec());
                // A root opens as a folder only with its backslash.
                if is_volume_root(&verbatim) {
                    verbatim.push(BACKSLASH);
                }
            }
            Err(error) => return Err(Refusal::DestinationUnreadable(error.code)),
        }
    };
    missing.reverse();
    let tag = entry
        .attribute_tag()
        .map_err(|error| Refusal::DestinationUnreadable(error.code))?;
    if tag.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(Refusal::DestinationUnreadable(ERROR_DIRECTORY));
    }
    let mut identity = Identity::new(
        (entry.final_path()).map_err(|error| Refusal::DestinationUnreadable(error.code))?,
    );
    for name in &missing {
        identity = identity.child(name);
    }
    Ok(Destination {
        verbatim,
        identity,
        entry,
        missing,
    })
}

/// The places in `selected` of the folders that hold the destination, or are it.
/// A copy into such a folder would copy what it wrote, without an end. Where the
/// paths do not show it ([`can_be_one`]), it asks the drives once for each
/// folder above the destination, and once for each folder that holds a selected
/// folder.
fn holding(destination: &Destination, selected: &[Selected]) -> HashSet<usize> {
    let to = &destination.identity;
    let mut found = HashSet::new();
    let mut shares = Vec::new();
    let mut holders: HashMap<Identity, Vec<(usize, Vec<u16>)>> = HashMap::new();
    for (at, folder) in (selected.iter().enumerate()).filter(|(_, entry)| entry.folder()) {
        let from = &folder.identity;
        let mut path = PathTrie::default();
        path.insert(from);
        if path.covers(to) {
            found.insert(at);
        } else if can_be_one(from, to) {
            match from.parent() {
                Some(holder) => {
                    let names = holders.entry(holder).or_default();
                    names.push((at, fold(from.name())));
                }
                None => shares.push((at, from)),
            }
        }
    }
    if shares.is_empty() && holders.is_empty() {
        return found;
    }
    let shares: Vec<_> = (shares.into_iter())
        .filter_map(|(at, share)| Some((at, file_identity(share)?)))
        .collect();
    let holders: Vec<_> = (holders.into_iter())
        .filter_map(|(holder, names)| Some((file_identity(&holder)?, names)))
        .collect();
    // A folder that does not exist yet has no identity.
    let exists = (destination.missing.iter()).try_fold(to.clone(), |folder, _| folder.parent());
    let mut below: Option<Vec<u16>> = None;
    for (folder, identity) in exists.iter().flat_map(upward) {
        let is_here = |other: &FileIdentity| identity.as_ref() == Some(other);
        found.extend(
            (shares.iter())
                .filter(|(_, share)| is_here(share))
                .map(|(at, _)| *at),
        );
        let names = (holders.iter())
            .filter(|(holder, _)| is_here(holder))
            .flat_map(|(_, names)| names);
        found.extend(
            names
                .filter(|(_, name)| below.as_ref() == Some(name))
                .map(|(at, _)| *at),
        );
        below = Some(fold(folder.name()));
    }
    found
}

/// Whether `from` and `to` can be one folder although their paths do not show
/// it: a share gives a folder a second name, as `\\PC\Data` for `D:\Data`. Two
/// local volumes are never one folder, and within one volume the paths decide.
/// So only a transfer with a share asks the drives ([`file_identity`]), and
/// the start of every other one waits for nothing.
pub(crate) fn can_be_one(from: &Identity, to: &Identity) -> bool {
    from.volume() != to.volume() && !(from.is_local() && to.is_local())
}

/// The identity of what `identity` names, which tells one entry that has two
/// names. `None` when Windows gives none.
pub(crate) fn file_identity(identity: &Identity) -> Option<FileIdentity> {
    let mut path = identity.units().to_vec();
    // A volume opens as its root folder only with a backslash at its end.
    if path.len() == identity.volume().len() {
        path.push(BACKSLASH);
    }
    let entry = open_entry(&path, Access::Inspect, Reparse::Follow).ok()?;
    entry.current_identity().ok()
}

/// `folder` and each folder above it, the nearest first, each with its
/// [`file_identity`].
pub(crate) fn upward(folder: &Identity) -> impl Iterator<Item = (Identity, Option<FileIdentity>)> {
    std::iter::successors(Some(folder.clone()), Identity::parent).map(|folder| {
        let identity = file_identity(&folder);
        (folder, identity)
    })
}

/// Whether the verbatim path is a volume's root, which has no folder above
/// it: `\\?\C:\`, `\\?\UNC\server\share`, or `\\?\Volume{…}\`.
fn is_volume_root(verbatim: &[u16]) -> bool {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let trimmed = verbatim.strip_suffix(&[BACKSLASH]).unwrap_or(verbatim);
    if let Some(share) = trimmed.strip_prefix(&units(r"\\?\UNC\")[..]) {
        return share.iter().filter(|&&unit| unit == BACKSLASH).count() <= 1;
    }
    let rest = trimmed.strip_prefix(&units(r"\\?\")[..]).unwrap_or(trimmed);
    !rest.contains(&BACKSLASH)
}

/// The root of the verbatim path's volume, with the backslash that opens it
/// as a folder.
pub(crate) fn volume_root(verbatim: &[u16]) -> Vec<u16> {
    let mut root = verbatim;
    while !is_volume_root(root)
        && let Some(at) = root.iter().rposition(|&unit| unit == BACKSLASH)
    {
        root = &root[..at];
    }
    let mut root = root.to_vec();
    if root.last() != Some(&BACKSLASH) {
        root.push(BACKSLASH);
    }
    root
}

/// `path` with the prefix that lets Windows take it longer than `MAX_PATH`.
/// The prefix also turns off Windows' rewriting of the path, so a name that
/// ends with a dot or a space reaches the file system as it is; a path that
/// is not a full path then fails to open, and the entry is a failure.
pub(crate) fn verbatim(path: &[u16]) -> Vec<u16> {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    if path.starts_with(&units(r"\\?\")) {
        path.to_vec()
    } else if let Some(share) = path.strip_prefix(&units(r"\\")[..]) {
        units(r"\\?\UNC\")
            .into_iter()
            .chain(share.iter().copied())
            .collect()
    } else {
        units(r"\\?\")
            .into_iter()
            .chain(path.iter().copied())
            .collect()
    }
}

/// A path that [`verbatim`] made, as the person writes it.
pub(crate) fn plain(path: &[u16]) -> PathBuf {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let plain = if let Some(share) = path.strip_prefix(&units(r"\\?\UNC\")[..]) {
        units(r"\\")
            .into_iter()
            .chain(share.iter().copied())
            .collect()
    } else {
        path.strip_prefix(&units(r"\\?\")[..])
            .unwrap_or(path)
            .to_vec()
    };
    PathBuf::from(OsString::from_wide(&plain))
}

/// The entry at `path`, as the window gave it, which was to go into
/// `folder` as `name`.
pub(crate) fn left(folder: &Arc<Path>, path: &[u16], name: &[u16], size: Option<u64>) -> Left {
    let path = PathBuf::from(OsString::from_wide(path));
    let to = Place::new(folder, &path, &OsString::from_wide(name));
    Left {
        path,
        size,
        to: Some(to),
        stayed: None,
    }
}

/// An entry that failed and was to go nowhere, as for a delete.
pub(crate) fn failure(path: &[u16], error: u32) -> Listed {
    let path = PathBuf::from(OsString::from_wide(path));
    Listed::new(path, Reason::Failed(error))
}
