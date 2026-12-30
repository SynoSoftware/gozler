//! Giving an entry its name in a destination folder: the copy that writes
//! its file at the final name (Copy, steps 5 to 7) and the move's rename. A
//! name that another program took after the folder was listed is someone
//! else's entry, never replaced without the person's choice and never
//! deleted (D13).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gozler_core::layout::FolderEntry;
use gozler_winfs::{
    Access, EntryStat, Existing, HeldFolder, Reparse, create_folder, open_entry, path_attributes,
    rename, set_path_attributes,
};

use crate::conflicts::{Policy, time_there};
use crate::copy::is_folder_path;
use crate::delete::{Disposition, remove};
use crate::identity::join;
use crate::listing::{is_folder, read_names, read_names_with};
use crate::names::{Found, Holder, Kind, Names, fold};
use crate::operation::{Initialization, Left, Pause, Skipped};
use crate::receive::{left, plain};
use crate::retry::{retry, retry_also};
use crate::win32::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_OPERATION_ABORTED,
    ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, FILE_ATTRIBUTE_ARCHIVE,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
    is_name_surrogate,
};

/// The attributes that make Windows refuse to write over a file.
const PROTECTION: u32 = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;

/// The folder of the destination tree that an entry goes into, shared by the
/// entries that go there.
#[derive(Debug)]
pub(crate) struct Below {
    /// As the person writes it, which the listed entries share.
    pub(crate) folder: Arc<Path>,
    /// The folders from the destination down to it; empty for the
    /// destination itself.
    pub(crate) names: Vec<Vec<u16>>,
}

/// A destination folder.
#[derive(Debug)]
pub(crate) struct Target {
    /// With the `\\?\` or `\\?\UNC\` prefix.
    pub(crate) verbatim: Vec<u16>,
    /// Its names when it was listed, and the names this operation gave.
    pub(crate) names: Mutex<Names>,
    /// This operation created it.
    pub(crate) made: bool,
    children: Mutex<HashMap<Vec<u16>, Arc<Child>>>,
    /// Its path as the person writes it, which the listed entries share;
    /// set when the first of them needs it.
    folder: OnceLock<Arc<Path>>,
    /// Set in a process with administrator rights, for this folder and all
    /// below it.
    held: Option<HeldFolder>,
}

type Child = Initialization<Result<Arc<Target>, u32>>;

impl Target {
    pub(crate) fn new(verbatim: Vec<u16>, names: Names, made: bool) -> Self {
        Self {
            verbatim,
            names: Mutex::new(names),
            made,
            children: Mutex::default(),
            folder: OnceLock::new(),
            held: None,
        }
    }

    /// Keeps other programs from leading what is written here elsewhere.
    pub(crate) fn hold(mut self) -> Result<Self, u32> {
        let held = HeldFolder::new(&self.verbatim).map_err(|error| error.code)?;
        self.held = Some(held);
        Ok(self)
    }

    /// Whether other programs must not lead what is written here elsewhere.
    pub(crate) fn is_held(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn folder(&self) -> &Arc<Path> {
        (self.folder).get_or_init(|| plain(&self.verbatim).into())
    }

    /// [`left`] with this folder.
    pub(crate) fn left(&self, path: &[u16], name: &[u16], size: Option<u64>) -> Left {
        left(self.folder(), path, name, size)
    }

    /// The folder at `verbatim`, which exists, with its names. Refuses a link
    /// that took the name since, because writing through it would write
    /// outside the destination.
    pub(crate) fn existing(
        verbatim: Vec<u16>,
        page: &mut [u64],
        stopped: impl Fn() -> bool,
    ) -> Result<Self, u32> {
        Self::existing_with(verbatim, page, stopped, |_| ())
    }

    /// [`Target::existing`], which also gives `met` each entry of the folder
    /// as its listing gives it.
    pub(crate) fn existing_with(
        verbatim: Vec<u16>,
        page: &mut [u64],
        stopped: impl Fn() -> bool,
        met: impl FnMut(&Result<FolderEntry, u32>),
    ) -> Result<Self, u32> {
        let opened = open_entry(&verbatim, Access::List, Reparse::Open)
            .and_then(|folder| Ok((folder.attribute_tag()?, folder)));
        let (tag, folder) = opened.map_err(|error| error.code)?;
        if !is_folder(tag.attributes, tag.reparse_tag) {
            return Err(ERROR_ALREADY_EXISTS);
        }
        let names = read_names_with(&folder, page, stopped, met)?;
        Ok(Self::new(verbatim, names, false))
    }

    /// Reads its names again for a part that starts later than the one that read
    /// them, because another operation can have written here since. When it
    /// cannot, a name taken meanwhile is met at the write.
    pub(crate) fn renew(&self, page: &mut [u64], stopped: impl Fn() -> bool) {
        let names = open_entry(&self.verbatim, Access::List, Reparse::Open)
            .map_err(|error| error.code)
            .and_then(|folder| read_names(&folder, page, stopped));
        if let Ok(names) = names {
            self.names.lock().expect("no worker panics").renew(names);
        }
    }

    /// Creates the folder at `to` in this one, with the attributes of the
    /// folder `template`. Returns whether it did: `false` when another program
    /// made it after the listing, so the caller merges into it, as the listing
    /// would have.
    pub(crate) fn create(
        &self,
        to: &[u16],
        template: Option<&[u16]>,
        cancel: &AtomicBool,
    ) -> Result<bool, u32> {
        // A folder this operation made can briefly answer that it does not
        // exist below it, as folders on a file server did for AngelCOPY,
        // whose subtrees were then lost.
        let created = retry_also(
            cancel,
            |code| self.made && code == ERROR_PATH_NOT_FOUND,
            || create_folder(to, template).map_err(|error| error.code),
        );
        match created {
            Ok(()) => Ok(true),
            Err(ERROR_ALREADY_EXISTS) if is_folder_path(to) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The folder that `names` lead to from this one, for an entry that goes
    /// there without a walk of the folders above it. It is the same
    /// [`Target`] that a walk of a shared folder gets. A missing folder is
    /// created, and a file or a link in the place of one is refused, as a
    /// walk refuses it.
    pub(crate) fn below(
        self: &Arc<Self>,
        names: &[Vec<u16>],
        pause: &Pause,
        cancel: &AtomicBool,
        page: &mut [u64],
    ) -> Result<Arc<Target>, u32> {
        let mut folder = Arc::clone(self);
        for name in names {
            let to = join(&folder.verbatim, name);
            let child = folder.child(&to, true, pause, cancel, || {
                let holder = folder.names.lock().expect("no worker panics").get(name);
                let made = match holder {
                    Some(Holder::Found(found)) if found.kind == Kind::Folder => false,
                    Some(Holder::Found(_)) => return Err(ERROR_ALREADY_EXISTS),
                    // A walk that took the name may not have made the folder
                    // yet.
                    Some(Holder::Ours) | None => folder.create(&to, None, cancel)?,
                };
                if holder.is_none() {
                    // A selected folder of this name merges into it.
                    let standing = Holder::Found(Found {
                        kind: Kind::Folder,
                        size: 0,
                        created: 0,
                        last_write: 0,
                        changed: 0,
                        reparse_point: false,
                    });
                    let mut names = folder.names.lock().expect("no worker panics");
                    names.insert(name, standing);
                }
                if made {
                    Ok(Target::new(to.clone(), Names::default(), true))
                } else {
                    Target::existing(to.clone(), page, || cancel.load(Ordering::Relaxed))
                }
            })?;
            folder = child;
        }
        Ok(folder)
    }

    /// One name authority for every source merged into this child folder.
    pub(crate) fn child(
        &self,
        name: &[u16],
        shared: bool,
        pause: &Pause,
        cancel: &AtomicBool,
        initialize: impl FnOnce() -> Result<Target, u32>,
    ) -> Result<Arc<Target>, u32> {
        let initialize = || match initialize() {
            Ok(child) if self.held.is_some() => child.hold(),
            child => child,
        };
        if !shared {
            return initialize().map(Arc::new);
        }
        let child = self
            .children
            .lock()
            .expect("no worker panics")
            .entry(fold(name))
            .or_default()
            .clone();
        child.get_or_init(pause, cancel, || initialize().map(Arc::new))
    }
}

/// How an entry ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Placed<T> {
    /// It has its name, possibly numbered after the listing.
    Named {
        /// What the write returned.
        written: T,
        /// The attributes of the replaced file, when [`clear_protection`]
        /// cleared some of them.
        cleared: Option<u32>,
    },
    /// The accepted policy keeps the destination. Nothing was written.
    Skipped(Skipped),
    /// With Windows' error.
    Failed(u32),
}

/// What to place.
pub(crate) struct Placing<'a> {
    /// The name it would have in the source folder, from which Keep both
    /// numbers.
    pub(crate) base: &'a [u16],
    /// The name the conflict rules gave it.
    pub(crate) name: Vec<u16>,
    /// Write over the file found at `name`.
    pub(crate) replace: bool,
    pub(crate) is_folder: bool,
    /// A link, which replaces only another link: the file at the name can be
    /// the one it points to, and a link holds none of a file's data.
    pub(crate) is_link: bool,
    pub(crate) size: u64,
    pub(crate) last_write: i64,
    /// Recovery may finish its own partial file regardless of the policy.
    pub(crate) recovering: bool,
    /// [`Wanted::shared`](crate::conflicts::Wanted::shared): a file that
    /// takes the name after the listing may be the other entry's copy, so
    /// Replace gives this entry a number instead, as two selected entries
    /// with one name get.
    pub(crate) shared: bool,
    /// [`TargetVolume::hour_apart`](crate::copy::TargetVolume::hour_apart).
    pub(crate) hour_apart: bool,
}

/// Writes an entry at its name in `target` with `write`, which receives the
/// path, whether it may write over a file there, and whether that file
/// [`is_plain`], which is known only under a rule that looks at it. Without
/// Replace it is a copy, a create or a rename that refuses an existing name;
/// with Replace, a rename over the file, or a copy that writes over it in place
/// or after [`remove_replaced`]. A file that took the name after the listing then
/// makes the write fail instead of being replaced, and the run's choice
/// applies to it, except that a shared entry never replaces it.
pub(crate) fn place<T>(
    target: &Target,
    placing: Placing<'_>,
    choice: Option<Policy>,
    mut write: impl FnMut(&[u16], Existing, bool) -> Result<T, u32>,
) -> Placed<T> {
    let Placing {
        base,
        mut name,
        mut replace,
        is_folder,
        is_link,
        size,
        last_write,
        recovering,
        shared,
        hour_apart,
    } = placing;
    let policy = choice.unwrap_or_default();
    loop {
        let to = join(&target.verbatim, &name);
        let updates = !recovering && matches!(policy, Policy::UpdateChanged | Policy::UpdateNewer);
        let mut known = None;
        let mut found_plain = false;
        if replace && (updates || is_link) {
            let inspected = open_entry(&to, Access::Inspect, Reparse::Open)
                .and_then(|entry| Ok((entry.attribute_tag()?, entry.stat_links()?)))
                .map(|(tag, (found, links))| {
                    let there = (found.size, found.last_write);
                    let last_write = time_there((size, last_write), there, hour_apart);
                    (
                        tag,
                        EntryStat {
                            last_write,
                            ..found
                        },
                        links,
                    )
                });
            match inspected {
                Ok((tag, ..))
                    if (tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != is_folder
                        || (is_link && !is_name_surrogate(tag.reparse_tag)) =>
                {
                    return Placed::Failed(ERROR_ALREADY_EXISTS);
                }
                Ok((_, found, _))
                    if updates
                        && !policy.replaces(size, last_write, found.size, found.last_write) =>
                {
                    return Placed::Skipped(policy.leaves(last_write, found.last_write));
                }
                Ok((tag, _, links)) => {
                    known = Some(tag.attributes);
                    found_plain = is_plain(tag.attributes, links);
                }
                Err(error) if crate::win32::is_gone(error.code) => {}
                Err(error) => return Placed::Failed(error.code),
            }
        }
        let cleared = match replace.then(|| clear_protection(&to, known)).transpose() {
            Ok(cleared) => cleared.flatten(),
            Err(error) => return Placed::Failed(error),
        };
        let existing = if replace {
            Existing::Replace
        } else {
            Existing::Refuse
        };
        let error = match write(&to, existing, found_plain) {
            Ok(written) => return Placed::Named { written, cleared },
            Err(error) => error,
        };
        if let Some(attributes) = cleared {
            // The old file may still be there, and is then as it was.
            let _ = set_path_attributes(&to, attributes);
        }
        // Access denied comes both for a hidden or read-only file at the
        // name and for a folder whose permissions refuse the write, so only
        // the name's existence tells them apart.
        let attributes = match error {
            ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS | ERROR_ACCESS_DENIED => {
                match path_attributes(&to) {
                    Ok(attributes) => attributes,
                    Err(_) => return Placed::Failed(error),
                }
            }
            _ => None,
        };
        let Some(attributes) = attributes else {
            return Placed::Failed(error);
        };
        // A file and a folder with one name are refused whatever the choice.
        if (attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != is_folder {
            return Placed::Failed(ERROR_ALREADY_EXISTS);
        }
        if replace {
            return Placed::Failed(error);
        }
        match policy {
            Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer
                if !is_folder && !shared =>
            {
                replace = true
            }
            Policy::KeepBoth | Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer => {
                let mut names = target.names.lock().expect("no worker panics");
                name = names.keep_both(base, is_folder);
            }
            Policy::Skip => return Placed::Skipped(Skipped::Exists),
        }
    }
}

/// Whether writing over a file changes nothing but that file: it has no other
/// hard link, whose name would show the new bytes, it is no link, and it is not
/// encrypted, compressed or sparse, which it would stay.
fn is_plain(attributes: u32, links: u32) -> bool {
    const USUAL: u32 = PROTECTION
        | FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_NORMAL
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    attributes & !USUAL == 0 && links <= 1
}

/// A copy's Replace: deletes the entry at `path` itself, a link included,
/// never what a link points to (D13 lets Replace delete the file it
/// replaces). The copy then creates its file with a create that refuses an
/// existing name, so an entry put at the name meanwhile fails the copy
/// instead of being written through.
pub(crate) fn remove_replaced(
    cancel: &AtomicBool,
    disposition: &Disposition,
    path: &[u16],
) -> Result<(), u32> {
    remove(cancel, disposition, || {
        open_entry(path, Access::Delete, Reparse::Open)
    })
}

/// Why [`replace_with`] did not give the new file its name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unplaced {
    pub(crate) error: u32,
    /// The old file is gone, so the new one is the only one left.
    pub(crate) is_alone: bool,
}

/// Gives the file at `new` the name `old`, in place of the file there. Windows
/// does not rename over a file that a program has open, but deletes it. The old
/// file stays when a program has the new one open, as a virus scanner does,
/// because the new one could then not take its name.
pub(crate) fn replace_with(
    cancel: &AtomicBool,
    disposition: &Disposition,
    new: &[u16],
    old: &[u16],
) -> Result<(), Unplaced> {
    let rename = |existing| rename(new, old, existing).map_err(|error| error.code);
    let kept = |error| Unplaced {
        error,
        is_alone: false,
    };
    match retry(cancel, || rename(Existing::Replace)) {
        Err(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION) => {}
        renamed => return renamed.map_err(kept),
    }
    let is_free = open_entry(new, Access::Delete, Reparse::Open);
    drop(is_free.map_err(|error| kept(error.code))?);
    remove_replaced(cancel, disposition, old).map_err(kept)?;
    // A deleted name can stay until the last program closes the file, and a
    // cancel must not end the rename now.
    let passes = |error| {
        matches!(
            error,
            ERROR_ACCESS_DENIED | ERROR_ALREADY_EXISTS | ERROR_OPERATION_ABORTED
        )
    };
    retry_also(&AtomicBool::new(false), passes, || rename(Existing::Refuse)).map_err(|error| {
        Unplaced {
            error,
            is_alone: true,
        }
    })
}

/// Replace clears the read-only, hidden and system attributes of the file
/// it writes over: the rename refuses a read-only file. Returns the file's
/// attributes when it cleared some. `known` are those that the caller has just
/// read, so that they are not read twice.
pub(crate) fn clear_protection(path: &[u16], known: Option<u32>) -> Result<Option<u32>, u32> {
    match known.map_or_else(|| path_attributes(path), |known| Ok(Some(known))) {
        Ok(Some(attributes)) if attributes & PROTECTION != 0 => {
            let cleared = match attributes & !PROTECTION {
                0 => FILE_ATTRIBUTE_NORMAL,
                other => other,
            };
            set_path_attributes(path, cleared).map_err(|error| error.code)?;
            Ok(Some(attributes))
        }
        Ok(_) => Ok(None),
        Err(error) => Err(error.code),
    }
}
