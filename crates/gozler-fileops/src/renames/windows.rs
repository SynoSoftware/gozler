//! A batch rename's disk work. Prepare reads each entry without following
//! links (D12), those of one folder from its listing, and lists each new
//! path's folder at most once, and `super::plan` decides the names and the
//! order; the run renames without replacement, so a name that another program
//! took since prepare is numbered, or fails Undo's entry, and is never
//! replaced.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_core::layout::walk_listing_buffer;
use gozler_core::types::Frn;
use gozler_core::wtf8::to_utf16;
use gozler_winfs::{
    Access, Existing, FileIdentity, Reparse, create_folder, open_entry, path_attributes, rename,
    verbatim,
};

use super::{Decision, Entry, Folder, InUse, Step, plan};
use crate::conflicts::Run;
use crate::copy::is_folder_path;
use crate::identity::{BACKSLASH, Identity, folder_of, join, name_of, units};
use crate::listing::LISTING_WORDS;
use crate::names::{Holder, Names, fold, numbered_name};
use crate::operation::{
    self, Found, Left, Listed, Pause, Place, Prepared, Progress, Reason, Refusal, Rename, Renamed,
    Request, Total,
};
use crate::prepare::{Aside, Preparation, Ready, Work, locations};
use crate::receive::{failure, find_listed, left, open_destination, plain};
use crate::waits::Plan;
use crate::win32::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_NAME, ERROR_NOT_SAME_DEVICE, ERROR_PATH_NOT_FOUND, FILE_ATTRIBUTE_DIRECTORY,
};

/// How many names the run tries for one entry whose names others keep
/// taking.
const NAME_TRIES: u32 = 1_000;

/// A prepared batch rename.
pub(crate) struct Batch {
    entries: Vec<Moving>,
    folders: Vec<Target>,
    steps: Vec<Step>,
    in_use: InUse,
    /// The entries that Continue found at their new paths.
    done: Vec<Moved>,
}

/// An entry the run renames.
struct Moving {
    /// Its index in the request.
    entry: usize,
    /// As the window gave it.
    path: Vec<u16>,
    /// Its path with `\\?\`, whose name it takes back when its rename
    /// fails at a temporary name.
    original: Vec<u16>,
    /// Where it is: its path, or its temporary name.
    at: Vec<u16>,
    at_temporary: bool,
    /// The path of its temporary name, when the plan moves it there.
    temporary: Option<Vec<u16>>,
    folder: usize,
    /// The name it asked for, which a name taken since prepare is numbered
    /// from, and the name the plan gave it.
    asked: Vec<u16>,
    name: Vec<u16>,
    is_folder: bool,
    failed: bool,
}

/// A folder that entries move into.
struct Target {
    /// The deepest folder of its path that exists, with `\\?\`.
    opened: Vec<u16>,
    /// The names of the folders below `opened` that do not exist yet, the
    /// top one first, which the run creates before the first entry moves in.
    missing: Vec<Vec<u16>>,
    /// The folder, with `\\?\`.
    path: Vec<u16>,
    /// The folder as the person writes it, which the listed entries share.
    shown: Arc<Path>,
    /// Its names, with the names the batch gives, for a number the run
    /// picks itself.
    names: Names,
}

/// A rename the run made, or that Continue found made, as `\\?\` paths.
struct Moved {
    entry: usize,
    from: Vec<u16>,
    to: Vec<u16>,
}

/// Where an entry of a continued batch is.
enum Located {
    At { path: Vec<u16>, temporary: bool },
    Done(Vec<u16>),
}

/// The folders of new paths as the person writes them, one for all the
/// entries that go there.
#[derive(Default)]
struct Shown(HashMap<Vec<u16>, Arc<Path>>);

impl Shown {
    fn folder(&mut self, path: &[u16]) -> Arc<Path> {
        if let Some(folder) = self.0.get(path) {
            return Arc::clone(folder);
        }
        let folder: Arc<Path> = PathBuf::from(OsString::from_wide(path)).into();
        self.0.insert(path.to_vec(), Arc::clone(&folder));
        folder
    }
}

/// The entries of a batch, each with the new path it asked for.
pub(crate) fn entries(asked: &[Rename]) -> Vec<Left> {
    let mut shown = Shown::default();
    (asked.iter())
        .map(|rename| {
            let path = units(&rename.path);
            let name = units(&rename.name);
            let to = new_path(&path, &name).map(|(folder, name)| {
                let folder = shown.folder(&folder);
                Place::new(&folder, &rename.path, &OsString::from_wide(&name))
            });
            Left {
                to,
                ..Left::new(rename.path.clone())
            }
        })
        .collect()
}

pub(crate) fn prepare(
    asked: &[Rename],
    in_use: InUse,
    preparing: &Preparation<'_>,
) -> Result<Ready, Refusal> {
    let continuing = matches!(preparing.rule.run, Run::Continue { .. });
    let mut failures = Vec::new();
    let mut done = Vec::new();
    let mut planned = Vec::new();
    let mut entries = Vec::new();
    // Those that Continue has already moved are looked for one by one.
    let mut listed = if continuing {
        asked.iter().map(|_| None).collect()
    } else {
        read_ids(asked, preparing)
    };
    // Parallel to `entries`: the asked rename and the entry's identity.
    let mut read = Vec::new();
    let mut targets = Vec::new();
    let mut folders = Vec::new();
    // Parallel to `targets`: each folder's volume, folded.
    let mut volumes: Vec<Vec<u16>> = Vec::new();
    // The names decide a number, or an order. A single entry without a number
    // needs neither, and listing its folder would only delay the rename.
    let lists_names = asked.len() > 1 || in_use == InUse::Number;
    let mut by_path: HashMap<Vec<u16>, Result<usize, u32>> = HashMap::new();
    let mut shown = Shown::default();
    let mut page = vec![0u64; LISTING_WORDS];
    // The entries that Continue found at a temporary name and gives no step.
    // They stay on record, so the name is known until each has its old one
    // back.
    let mut unplaced = Vec::new();
    // The asked entries by their folded paths, built for the first entry that
    // Continue does not find.
    let mut asked_at: Option<HashMap<Vec<u16>, usize>> = None;
    for (index, rename) in asked.iter().enumerate() {
        if let Some(pause) = preparing.pause {
            pause.wait(preparing.cancel);
        }
        if preparing.cancel.load(Ordering::Relaxed) {
            return Err(Refusal::SourceUnavailable);
        }
        let path = units(&rename.path);
        let name = units(&rename.name);
        let Some((folder_path, new_name)) = new_path(&path, &name) else {
            failures.push(failure(&path, ERROR_INVALID_NAME));
            continue;
        };
        let shown = shown.folder(&folder_path);
        let failed = |code| left(&shown, &path, &new_name, None).listed(Reason::Failed(code));
        let original = verbatim(&path);
        let (at, at_temporary) = match (&rename.found, continuing) {
            (Some(found), true) => {
                let target = join(&verbatim(&folder_path), &new_name);
                match locate(&original, found, &target) {
                    Some(Located::At {
                        path: at,
                        temporary,
                    }) => (at, temporary),
                    Some(Located::Done(to)) => {
                        done.push(Moved {
                            entry: index,
                            from: original,
                            to,
                        });
                        continue;
                    }
                    None => {
                        let asked_at = asked_at.get_or_insert_with(|| {
                            let folded = |rename: &Rename| fold(&verbatim(&units(&rename.path)));
                            (asked.iter().enumerate())
                                .map(|(index, rename)| (folded(rename), index))
                                .collect()
                        });
                        match moved_along(asked, asked_at, &target, found) {
                            Some(to) => done.push(Moved {
                                entry: index,
                                from: original,
                                to,
                            }),
                            None => failures.push(failed(ERROR_FILE_NOT_FOUND)),
                        }
                        continue;
                    }
                }
            }
            _ => (original.clone(), false),
        };
        let opened = match listed[index].take() {
            Some(listed) => Ok(listed),
            None => open_entry(&at, Access::Inspect, Reparse::Open).and_then(|entry| {
                Ok((
                    Identity::new(entry.final_path()?),
                    entry.current_identity()?,
                    entry.attribute_tag()?.attributes,
                ))
            }),
        };
        let (identity, file, attributes) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                failures.push(failed(error.code));
                unplaced.extend(at_temporary.then(|| rename.clone()));
                continue;
            }
        };
        let folder = *by_path.entry(fold(&folder_path)).or_insert_with(|| {
            let page = lists_names.then_some(page.as_mut_slice());
            let (target, folder, volume) = open_folder(&shown, page, preparing)?;
            targets.push(target);
            folders.push(folder);
            volumes.push(volume);
            Ok(targets.len() - 1)
        });
        let folder = match folder {
            Ok(folder) if fold(identity.volume()) == volumes[folder] => folder,
            Ok(_) => {
                failures.push(failed(ERROR_NOT_SAME_DEVICE));
                unplaced.extend(at_temporary.then(|| rename.clone()));
                continue;
            }
            Err(code) => {
                failures.push(failed(code));
                unplaced.extend(at_temporary.then(|| rename.clone()));
                continue;
            }
        };
        let is_folder = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        planned.push(Entry {
            from: fold(identity.units()),
            folder,
            name: new_name.clone(),
            is_folder,
        });
        entries.push(Moving {
            entry: index,
            path,
            original,
            at,
            at_temporary,
            temporary: None,
            folder,
            asked: new_name.clone(),
            name: new_name,
            is_folder,
            failed: false,
        });
        read.push((rename, file));
    }
    let plan = plan(&planned, &folders, in_use);
    for (target, folder) in targets.iter_mut().zip(folders) {
        target.names = folder.names;
    }
    let places =
        (entries.iter()).map(|entry| (entry.path.as_slice(), volumes[entry.folder].as_slice()));
    let devices = Plan::beside(locations(places, operation::Access::None));
    let mut resolved = Vec::new();
    let mut renaming = 0;
    for (index, decision) in plan.decisions.into_iter().enumerate() {
        let entry = &mut entries[index];
        match decision {
            Decision::Name(name) => {
                let (rename, file) = &read[index];
                let temporary = &plan.temporaries[index];
                entry.temporary = (temporary.as_ref()).map(|name| sibling(&entry.original, name));
                // An entry that Continue found at a temporary name keeps it
                // on record until it moves on.
                let kept = (rename.found.as_ref()).and_then(|found| found.temporary.clone());
                resolved.push(Rename {
                    path: rename.path.clone(),
                    name: renamed_to(&rename.name, &name),
                    found: Some(Found {
                        volume: file.volume_serial,
                        file: file.file_id,
                        temporary: (temporary.as_deref()).map(OsString::from_wide).or(kept),
                    }),
                });
                targets[entry.folder].names.insert(&name, Holder::Ours);
                entry.name = name;
                renaming += 1;
            }
            Decision::InUse => {
                entry.failed = true;
                let failed = entry.left(&targets[entry.folder]);
                failures.push(failed.listed(Reason::Failed(ERROR_ALREADY_EXISTS)));
            }
            Decision::Duplicate => entry.failed = true,
        }
        if entry.failed && entry.at_temporary {
            unplaced.push(read[index].0.clone());
        }
    }
    resolved.extend(unplaced);
    let items = (renaming + done.len() + failures.len()) as u64;
    Ok(Ready {
        prepared: Prepared {
            entries: renaming + done.len(),
            total: Some(Total { items, bytes: 0 }),
        },
        work: vec![(
            devices,
            Work::Renames(Box::new(Batch {
                entries,
                folders: targets,
                steps: plan.steps,
                in_use,
                done,
            })),
        )],
        failures,
        claim: None,
        counting: None,
        paths: None,
        resolved: Some(Request::Rename {
            entries: resolved,
            in_use,
        }),
        aside: Aside::default(),
    })
}

/// The final path, the file ID and the attributes of an entry.
type Known = (Identity, FileIdentity, u32);

/// What the listings of their folders say of the `asked` entries. `None` for
/// one that is to be opened itself.
fn read_ids(asked: &[Rename], preparing: &Preparation<'_>) -> Vec<Option<Known>> {
    let paths: Vec<Vec<u16>> = (asked.iter()).map(|rename| units(&rename.path)).collect();
    let mut read: Vec<Option<Known>> = asked.iter().map(|_| None).collect();
    let mut page = vec![0u64; LISTING_WORDS];
    find_listed(
        &paths,
        preparing.cancel,
        preparing.pause,
        |folder, identity, wanted| {
            // Without a file ID, as on FAT, no listing gives one either.
            let Ok(above) = folder.identity() else {
                return;
            };
            let mut found = Vec::new();
            while !wanted.is_over()
                && let Ok(Some(bytes)) = folder.read_id_listing(&mut page)
                && let Ok(files) = walk_listing_buffer(Frn(above.file_id), bytes)
            {
                for file in files {
                    let name = to_utf16(&file.names[0].name);
                    for index in wanted.take(&name) {
                        let id = FileIdentity {
                            volume_serial: above.volume_serial,
                            file_id: file.frn.0,
                        };
                        read[index] = Some((identity.child(&name), id, file.attributes));
                        found.push(index);
                    }
                }
            }
            // Continue finds the entries by the IDs that their handles give, and a
            // server can list others.
            let is_same = found.first().is_some_and(|&index| {
                let handle = open_entry(&verbatim(&paths[index]), Access::Inspect, Reparse::Open);
                let known = read[index].as_ref().map(|(_, id, _)| *id);
                handle.and_then(|entry| entry.current_identity()).ok() == known
            });
            if !is_same {
                for index in found {
                    read[index] = None;
                }
            }
        },
    );
    read
}

/// Opens the folder `shown` of new paths, following links as a copy's
/// destination does, and lists its names when it gets a `page` for them.
/// Returns it with its volume, folded.
fn open_folder(
    shown: &Arc<Path>,
    page: Option<&mut [u64]>,
    preparing: &Preparation<'_>,
) -> Result<(Target, Folder, Vec<u16>), u32> {
    let opened = open_destination(shown, preparing.cancel, preparing.pause);
    let destination = match opened {
        Ok(destination) => destination,
        Err(Refusal::DestinationUnreadable(code)) => return Err(code),
        Err(_) => return Err(ERROR_PATH_NOT_FOUND),
    };
    // The names of a folder that is not listed, or cannot be, are not known.
    // The run then numbers a new name that meets one of them, or refuses it.
    let stopped = || preparing.cancel.load(Ordering::Relaxed);
    let names = page
        .and_then(|page| destination.names(page, stopped).ok())
        .unwrap_or_default();
    let path = (destination.missing.iter())
        .fold(destination.verbatim.clone(), |path, name| join(&path, name));
    let volume = fold(destination.identity.volume());
    Ok((
        Target {
            opened: destination.verbatim,
            missing: destination.missing,
            path,
            shown: Arc::clone(shown),
            names: Names::default(),
        },
        Folder {
            key: fold(destination.identity.units()),
            names,
        },
        volume,
    ))
}

/// The folder and the name of `path`'s new path: `name` read from the
/// folder that holds `path`, `..` going up a folder. `None` for a name that
/// names no entry, or goes above the root.
fn new_path(path: &[u16], name: &[u16]) -> Option<(Vec<u16>, Vec<u16>)> {
    const DOT: u16 = b'.' as u16;
    let cut = path.iter().rposition(|&unit| unit == BACKSLASH)?;
    let mut folder = path[..cut].to_vec();
    let root = root_length(&folder);
    let parts: Vec<&[u16]> = name.split(|&unit| unit == BACKSLASH).collect();
    let (last, above) = parts.split_last()?;
    for part in above {
        match *part {
            [] => return None,
            [DOT, DOT] => {
                if folder.len() <= root {
                    return None;
                }
                let at = folder.iter().rposition(|&unit| unit == BACKSLASH)?;
                folder.truncate(at);
            }
            part => {
                folder.push(BACKSLASH);
                folder.extend_from_slice(part);
            }
        }
    }
    if matches!(*last, [] | [DOT] | [DOT, DOT]) {
        return None;
    }
    // A drive's root opens as a folder only with its backslash.
    if folder.len() == root && !folder.starts_with(&[BACKSLASH, BACKSLASH]) {
        folder.push(BACKSLASH);
    }
    Some((folder, last.to_vec()))
}

/// The length of a path's root: `C:`, or `\\server\share`.
fn root_length(path: &[u16]) -> usize {
    let separators = if path.starts_with(&[BACKSLASH, BACKSLASH]) {
        4
    } else {
        1
    };
    (path.iter().enumerate())
        .filter(|&(_, &unit)| unit == BACKSLASH)
        .nth(separators - 1)
        .map_or(path.len(), |(at, _)| at)
}

/// `name` in the folder that holds `path`.
fn sibling(path: &[u16], name: &[u16]) -> Vec<u16> {
    join(folder_of(path), name)
}

/// The asked relative name with its last name replaced by `name`.
fn renamed_to(asked: &Path, name: &[u16]) -> PathBuf {
    let name = OsString::from_wide(name);
    match asked
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Whether `path` names the entry that prepare read as `found`. FAT can give a
/// renamed file another index, so an interrupted batch may not find it there.
fn holds(path: &[u16], found: &Found) -> bool {
    open_entry(path, Access::Inspect, Reparse::Open)
        .and_then(|entry| entry.current_identity())
        .is_ok_and(|file| file.volume_serial == found.volume && file.file_id == found.file)
}

/// Where a continued entry is, by its identity: at its path, at its
/// temporary name, or at its new path `target`. `None` when it is at none
/// of them.
fn locate(original: &[u16], found: &Found, target: &[u16]) -> Option<Located> {
    if holds(original, found) {
        return Some(Located::At {
            path: original.to_vec(),
            temporary: false,
        });
    }
    if let Some(temporary) = &found.temporary {
        let path = sibling(original, &temporary.encode_wide().collect::<Vec<_>>());
        if holds(&path, found) {
            return Some(Located::At {
                path,
                temporary: true,
            });
        }
    }
    holds(target, found).then(|| Located::Done(target.to_vec()))
}

/// Where an entry that Continue does not find is when the batch renamed it to
/// `target` and then renamed a folder above it: below that folder's new name.
/// `asked` are the batch's entries, also by their folded paths. `None` when it
/// is not there either.
fn moved_along(
    asked: &[Rename],
    asked_at: &HashMap<Vec<u16>, usize>,
    target: &[u16],
    found: &Found,
) -> Option<Vec<u16>> {
    let mut above = target;
    while let Some(at) = above.iter().rposition(|&unit| unit == BACKSLASH) {
        above = &above[..at];
        let Some(folder) = asked_at.get(&fold(above)).map(|&index| &asked[index]) else {
            continue;
        };
        let (into, name) = new_path(&units(&folder.path), &units(&folder.name))?;
        let mut moved = join(&verbatim(&into), &name);
        moved.extend_from_slice(&target[above.len()..]);
        if holds(&moved, found) {
            return Some(moved);
        }
    }
    None
}

/// Renames the batch's entries in the planned order, and returns what it
/// lists and what it renamed, in the order they happened. A cancel takes
/// effect between two renames once no entry holds a temporary name.
pub(crate) fn run(
    batch: Batch,
    cancel: &AtomicBool,
    pause: &Pause,
    progress: &Progress,
) -> (Vec<Listed>, Vec<Renamed>) {
    let Batch {
        mut entries,
        mut folders,
        steps,
        in_use,
        done,
    } = batch;
    let _active = pause.enter(cancel);
    let mut record = Record::default();
    for moved in done {
        record.add(moved);
        progress.add_items(1);
    }
    let mut listed = Vec::new();
    // One that prepare could not place has no step, and the queue gives it
    // its old name back after the batch.
    let mut circling = (entries.iter())
        .filter(|entry| entry.at_temporary && !entry.failed)
        .count();
    for step in steps {
        pause.wait(cancel);
        if circling == 0 && cancel.load(Ordering::Relaxed) {
            break;
        }
        match step {
            Step::Temporary(index) => {
                let entry = &mut entries[index];
                let temporary = (entry.temporary.take())
                    .expect("the plan names a temporary for each temporary step");
                match rename(&entry.at, &temporary, Existing::Refuse) {
                    Ok(()) => {
                        if entry.is_folder {
                            folder_moved(&entry.at, &temporary, &mut record, &mut folders);
                        }
                        entry.at = temporary;
                        entry.at_temporary = true;
                        circling += 1;
                    }
                    Err(error) => {
                        entry.failed = true;
                        let failed = entry.left(&folders[entry.folder]);
                        progress.list(&mut listed, failed.listed(Reason::Failed(error.code)));
                        progress.add_items(1);
                    }
                }
            }
            Step::Final(index) => {
                let entry = &mut entries[index];
                if entry.failed {
                    continue;
                }
                let folder = &mut folders[entry.folder];
                let renamed = folder.create().and_then(|()| {
                    let names = &mut folder.names;
                    let next = || {
                        (in_use == InUse::Number)
                            .then(|| names.keep_both(&entry.asked, entry.is_folder))
                    };
                    rename_free(&entry.at, &folder.path, entry.name.clone(), next)
                });
                match renamed {
                    Ok(to) => {
                        if entry.is_folder {
                            folder_moved(&entry.at, &to, &mut record, &mut folders);
                        }
                        record.add(Moved {
                            entry: entry.entry,
                            from: entry.original.clone(),
                            to,
                        });
                    }
                    Err(code) => {
                        let mut failed = entry.left(folder).listed(Reason::Failed(code));
                        // No entry keeps a temporary name.
                        if entry.at_temporary {
                            match rename_back(&entry.at, &entry.original, entry.is_folder) {
                                Ok(back) => {
                                    if entry.is_folder {
                                        folder_moved(&entry.at, &back, &mut record, &mut folders);
                                    }
                                    if back != entry.original {
                                        record.add(Moved {
                                            entry: entry.entry,
                                            from: entry.original.clone(),
                                            to: back.clone(),
                                        });
                                    }
                                    entry.at = back;
                                }
                                Err(code) => {
                                    let at = plain(&entry.at);
                                    let asked = OsString::from_wide(&entry.asked);
                                    failed = Listed {
                                        reason: Reason::Failed(code),
                                        size: None,
                                        to: Some(Place::new(&folder.shown, &at, &asked)),
                                        path: at,
                                        stayed: None,
                                    }
                                }
                            }
                        }
                        progress.list(&mut listed, failed);
                    }
                }
                if entry.at_temporary {
                    entry.at_temporary = false;
                    circling -= 1;
                }
                progress.add_items(1);
            }
        }
    }
    (listed, record.renamed())
}

/// The batch renamed the folder at `from` to `to`. Every recorded path below it
/// moves with it, and so does each folder that entries are still to go into, or
/// they would look for it at the path that it had at prepare.
fn folder_moved(from: &[u16], to: &[u16], record: &mut Record, folders: &mut [Target]) {
    record.moved(from, to);
    for folder in folders {
        folder.follow(from, to);
    }
}

/// `path` once the folder at `from` stands at `to`. `None` when `path` is
/// neither that folder nor below it.
fn along(path: &[u16], from: &[u16], to: &[u16]) -> Option<Vec<u16>> {
    // Folding keeps each unit in place, so the folder part of the path is as
    // long as `from`.
    let (folder, below) = path.split_at_checked(from.len())?;
    let is_along = matches!(below.first(), None | Some(&BACKSLASH)) && fold(folder) == fold(from);
    is_along.then(|| [to, below].concat())
}

/// Renames the entry at `at` back to the name of `original`, or, when
/// another entry took that name, as a swap's does, to the first free
/// numbered one. Returns the path it got.
fn rename_back(at: &[u16], original: &[u16], is_folder: bool) -> Result<Vec<u16>, u32> {
    let (folder, name) = (folder_of(original), name_of(original));
    let mut number = 1;
    let next = || {
        number += 1;
        Some(numbered_name(name, is_folder, number))
    };
    rename_free(at, folder, name.to_vec(), next)
}

/// Renames `from` to `name` in `folder`, and, while the new path is taken,
/// to each name that `next` gives instead; `next` gives `None` to fail.
/// Returns the path it got.
fn rename_free(
    from: &[u16],
    folder: &[u16],
    mut name: Vec<u16>,
    mut next: impl FnMut() -> Option<Vec<u16>>,
) -> Result<Vec<u16>, u32> {
    for _ in 0..NAME_TRIES {
        let to = join(folder, &name);
        let code = match rename(from, &to, Existing::Refuse) {
            Ok(()) => return Ok(to),
            Err(error) => error.code,
        };
        // A hidden or read-only entry in the way refuses as access denied.
        let taken = matches!(code, ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
            || (code == ERROR_ACCESS_DENIED && matches!(path_attributes(&to), Ok(Some(_))));
        if !taken {
            return Err(code);
        }
        match next() {
            Some(next) => name = next,
            None => break,
        }
    }
    Err(ERROR_ALREADY_EXISTS)
}

impl Moving {
    /// The entry at its own path, which was to go into `folder`.
    fn left(&self, folder: &Target) -> Left {
        left(&folder.shown, &self.path, &self.asked, None)
    }
}

impl Target {
    /// Creates the folders of its path that do not exist yet.
    fn create(&mut self) -> Result<(), u32> {
        while let Some(name) = self.missing.first() {
            let path = join(&self.opened, name);
            match create_folder(&path, None) {
                Ok(()) => {}
                Err(error) if error.code == ERROR_ALREADY_EXISTS && is_folder_path(&path) => {}
                Err(error) => return Err(error.code),
            }
            self.opened = path;
            self.missing.remove(0);
        }
        Ok(())
    }

    /// The folder at `from` stands at `to` now. It was there at prepare, so it
    /// is none of the `missing` ones.
    fn follow(&mut self, from: &[u16], to: &[u16]) {
        if let Some(path) = along(&self.path, from, to) {
            self.shown = plain(&path).into();
            self.path = path;
        }
        if let Some(opened) = along(&self.opened, from, to) {
            self.opened = opened;
        }
    }
}

/// The renames of a run. A folder that moves moves each recorded path below
/// it, so the result names every path where the batch left it, and renaming
/// each `to` back to its `from` undoes the batch.
#[derive(Default)]
struct Record {
    moved: Vec<Moved>,
    /// Each recorded path, folded, with its rename's index and whether it is
    /// the `to`.
    by_path: BTreeSet<(Vec<u16>, usize, bool)>,
}

impl Record {
    fn add(&mut self, moved: Moved) {
        let index = self.moved.len();
        self.by_path.insert((fold(&moved.from), index, false));
        self.by_path.insert((fold(&moved.to), index, true));
        self.moved.push(moved);
    }

    /// A folder moved from `from` to `to`, and every recorded path below it
    /// with it.
    fn moved(&mut self, from: &[u16], to: &[u16]) {
        let mut prefix = fold(from);
        prefix.push(BACKSLASH);
        let below: Vec<_> = (self.by_path.range((prefix.clone(), 0, false)..))
            .take_while(|(path, ..)| path.starts_with(&prefix))
            .cloned()
            .collect();
        for key in below {
            self.by_path.remove(&key);
            let (_, index, is_to) = key;
            let moved = &mut self.moved[index];
            let path = if is_to {
                &mut moved.to
            } else {
                &mut moved.from
            };
            *path = along(path, from, to).expect("the range holds only paths below it");
            self.by_path.insert((fold(path), index, is_to));
        }
    }

    fn renamed(self) -> Vec<Renamed> {
        (self.moved.into_iter())
            .map(|moved| Renamed {
                entry: moved.entry,
                from: plain(&moved.from),
                to: plain(&moved.to),
            })
            .collect()
    }
}

/// Dismiss of an interrupted batch: each entry at its temporary name gets
/// its old name back, numbered when another entry took it, and nothing is
/// replaced. Returns what failed.
pub(crate) fn restore_temporaries(entries: &[Rename]) -> Vec<Listed> {
    let mut listed = Vec::new();
    for entry in entries {
        let Some(found) = &entry.found else {
            continue;
        };
        let Some(temporary) = &found.temporary else {
            continue;
        };
        let original = verbatim(&units(&entry.path));
        let at = sibling(&original, &temporary.encode_wide().collect::<Vec<_>>());
        if !holds(&at, found) {
            continue;
        }
        if let Err(code) = rename_back(&at, &original, is_folder_path(&at)) {
            listed.push(Listed::new(plain(&at), Reason::Failed(code)));
        }
    }
    listed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `..` goes up from the entry's folder but never above its root, and a
    /// drive's root keeps the backslash it opens with.
    #[test]
    fn a_new_path_is_read_from_the_entry_folder() {
        let new = |path: &str, name: &str| {
            let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
            new_path(&units(path), &units(name)).map(|(folder, name)| {
                (
                    String::from_utf16_lossy(&folder),
                    String::from_utf16_lossy(&name),
                )
            })
        };
        let pair = |folder: &str, name: &str| Some((folder.to_owned(), name.to_owned()));
        assert_eq!(new(r"C:\a\b.txt", r"x\c.txt"), pair(r"C:\a\x", "c.txt"));
        assert_eq!(new(r"C:\a\b.txt", r"..\c.txt"), pair(r"C:\", "c.txt"));
        assert_eq!(new(r"C:\b.txt", r"..\c.txt"), None);
        assert_eq!(new(r"\\s\share\a\b", r"..\c"), pair(r"\\s\share", "c"));
        assert_eq!(new(r"\\s\share\b", r"..\c"), None);
        assert_eq!(new(r"C:\a\b.txt", r"x\\c"), None);
    }
}
