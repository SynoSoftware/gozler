//! What an operation receives: the selected entries, each read from the
//! disk with its identity (D12), and the destination.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_winfs::{Access, AttributeTag, Entry, EntryStat, FileIdentity, Reparse, open_entry};

use crate::identity::{Identity, PathTrie, outermost};
use crate::listing::{BACKSLASH, LISTING_WORDS, file_size, list, read_names};
use crate::names::{Names, fold};
use crate::operation::{Left, Listed, Pause, Place, Reason, Refusal};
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
}

/// Reads each selected entry and the destination. An entry below another
/// selected folder, or a second spelling of one, is dropped; a destination
/// inside a selected folder is refused, as File Explorer refuses it. Stops
/// early, with what it has read, when `cancel` is set.
pub(crate) fn receive(
    sources: &[impl AsRef<Path>],
    destination: Option<&Path>,
    cancel: &AtomicBool,
    pause: Option<&Pause>,
) -> Result<(Received, Option<Destination>), Refusal> {
    let mut received = Received::default();
    let paths: Vec<Vec<u16>> = (sources.iter())
        .map(|source| source.as_ref().as_os_str().encode_wide().collect())
        .collect();
    let mut listed = read_listed(&paths, cancel, pause);
    let mut selected = Vec::new();
    let mut roots: HashMap<Vec<u16>, bool> = HashMap::new();
    let mut is_there = |verbatim: &[u16]| {
        *(roots.entry(volume_root(verbatim)))
            .or_insert_with_key(|root| open_entry(root, Access::Inspect, Reparse::Follow).is_ok())
    };
    for (index, (path, from_listing)) in paths.into_iter().zip(&mut listed).enumerate() {
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(entry) = from_listing.take() {
            selected.push(entry);
            continue;
        }
        let verbatim = verbatim(&path);
        let read = open_entry(&verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.final_path()?, entry.attribute_tag()?, entry.stat()?)));
        match read {
            Ok((identity, tag, stat)) => selected.push(Selected {
                index,
                path,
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
    let identities: Vec<Identity> = selected.iter().map(|s| s.identity.clone()).collect();
    let (kept, trie) = outermost(&identities);
    let destination = match destination {
        Some(destination) => Some(open_destination(destination, &trie, cancel, pause)?),
        None => None,
    };
    let mut selected: Vec<Option<Selected>> = selected.into_iter().map(Some).collect();
    received.entries = kept
        .into_iter()
        .map(|i| selected[i].take().expect("each kept index is distinct"))
        .collect();
    Ok((received, destination))
}

/// The selected entries that a listing of their folder names exactly, read
/// from it, for each folder that holds at least [`LISTED_FROM`] of them:
/// the identity is the folder's final path and the listed name, which is
/// the entry's final path. An entry the listing does not name exactly, such
/// as one given by its short name, stays `None`, for its own open.
pub(crate) fn read_listed(
    paths: &[Vec<u16>],
    cancel: &AtomicBool,
    pause: Option<&Pause>,
) -> Vec<Option<Selected>> {
    let mut read: Vec<Option<Selected>> = paths.iter().map(|_| None).collect();
    let mut folders: HashMap<&[u16], HashMap<&[u16], Vec<usize>>> = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if let Some(at) = path.iter().rposition(|&unit| unit == BACKSLASH)
            && at + 1 < path.len()
        {
            let names = folders.entry(&path[..at]).or_default();
            names.entry(&path[at + 1..]).or_default().push(index);
        }
    }
    let mut page = vec![0u64; LISTING_WORDS];
    for (folder, mut names) in folders {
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
        let budget = names.len() * LISTED_PER_NAME;
        let (seen, left) = (Cell::new(0), Cell::new(names.len()));
        // A folder of a million entries takes seconds, so Pause holds it
        // between pages.
        let stopped = || {
            if let Some(pause) = pause {
                pause.wait(cancel);
            }
            cancel.load(Ordering::Relaxed) || left.get() == 0 || seen.get() > budget
        };
        // A folder that cannot be listed leaves its entries to their opens.
        let _ = list(&entry, &mut page, stopped, |listed| {
            seen.set(seen.get() + 1);
            let Ok(listed) = listed else {
                return;
            };
            let Some(indices) = names.remove(listed.name.as_slice()) else {
                return;
            };
            left.set(left.get() - 1);
            for index in indices {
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
        });
    }
    read
}

/// The destination is a folder the person chose, so it is opened following
/// links, and its identity is its target's. A folder that does not exist is
/// opened at the nearest folder above it that exists; any other error
/// refuses, and so does a file in its place.
pub(crate) fn open_destination(
    destination: &Path,
    sources: &PathTrie,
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
    if sources.covers(&identity) {
        return Err(Refusal::DestinationInsideSource);
    }
    Ok(Destination {
        verbatim,
        identity,
        entry,
        missing,
    })
}

/// Whether `from` and `to` can be one folder although their paths do not show
/// it: a share gives a folder a second name, as `\\PC\Data` for `D:\Data`. Two
/// local volumes are never one folder, and within one volume the paths decide.
/// So only a transfer with a share asks the drives ([`file_identity`]), and
/// the start of every other one waits for nothing.
pub(crate) fn can_be_one(from: &Identity, to: &Identity) -> bool {
    const LOCAL: &str = r"\\?\Volume{";
    let is_local = |identity: &Identity| {
        (identity.volume().iter().copied().take(LOCAL.len())).eq(LOCAL.encode_utf16())
    };
    from.volume() != to.volume() && !(is_local(from) && is_local(to))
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
fn volume_root(verbatim: &[u16]) -> Vec<u16> {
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
