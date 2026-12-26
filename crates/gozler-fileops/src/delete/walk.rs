//! The delete's walk: workers that list folders and delete their entries
//! while the walk goes on elsewhere, and delete each folder when its last
//! entry is gone.
//!
//! The streaming walk in items of up to 256 files of one folder is
//! AngelCOPY's (`Delete.cpp`): memory holds only the folders in flight. The
//! count that deletes a folder when its last entry goes is in
//! [`crate::tree`].
//!
//! A retry goes from the selected entries by name to each entry that stayed,
//! through no link, and deletes one only when it is the very entry that
//! stayed. The folders on the way, and a folder that a run had emptied, go
//! only while they hold nothing. A folder that no run had read is walked as
//! the first time, without what was created in it since.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gozler_core::layout::FolderEntry;
use gozler_winfs::{Access, Entry, Reparse, WinError, open_entry};

use super::{Disposition, Stayed, remove};
use crate::again::Branch;
use crate::io_threads::IoThreads;
use crate::listing::{FILES_PER_ITEM, LISTING_WORDS, file_size, is_folder, join, list, name_of};
use crate::operation::{Listed, Pause, Progress, Reason};
use crate::pool::{Lane, Pool};
use crate::receive::{Selected, failure, plain, verbatim};
use crate::taken::units;
use crate::win32::{ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, is_gone};

type Folder = crate::tree::Folder<Scope>;

/// What the walk may delete of a folder.
struct Scope {
    role: Role,
    /// An entry created later is not the person's to delete.
    until: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The folder with what it holds.
    Whole,
    /// A folder that a run had emptied: only while it holds nothing.
    Emptied,
    /// A folder above listed entries: only while it holds nothing, and that
    /// it holds something is no failure.
    Above,
}

/// How a delete runs.
#[derive(Clone, Copy)]
pub(crate) struct Deleting<'a> {
    pub(crate) workers: usize,
    /// Set, it stops and leaves what it has not deleted.
    pub(crate) cancel: &'a AtomicBool,
    /// Exit. Until then a retry deletes a folder that it emptied also after a
    /// cancel, because nothing lists that folder.
    pub(crate) closing: &'a AtomicBool,
    /// It waits between entries while this holds it.
    pub(crate) pause: &'a Pause,
    /// Counts each item deleted, with its file's size.
    pub(crate) progress: &'a Progress,
    pub(crate) io: &'a IoThreads,
}

/// Deletes `entries` and everything below them, and returns each entry it
/// could not delete, in the order the failures happened.
pub(crate) fn delete(entries: Vec<Selected>, deleting: &Deleting<'_>) -> Vec<Listed> {
    let mut volumes: HashMap<Vec<u16>, Arc<Disposition>> = HashMap::new();
    let items = entries
        .into_iter()
        .map(|selected| {
            let disposition = volumes
                .entry(selected.identity.volume().to_vec())
                .or_default()
                .clone();
            Work::Selected(selected, disposition)
        })
        .collect();
    walk(items, &[], deleting).0
}

/// Deletes what stayed of `files`, which `branches` lead to, and each folder
/// on the way that it empties. Returns what it could not delete, and the paths
/// of `files` that are done.
pub(crate) fn delete_again(
    files: &[Listed],
    branches: Vec<(Vec<u16>, Branch)>,
    deleting: &Deleting<'_>,
) -> (Vec<Listed>, Vec<PathBuf>) {
    let items = (branches.into_iter())
        .map(|(path, branch)| Work::Root(path, branch))
        .collect();
    walk(items, files, deleting)
}

fn walk(
    items: Vec<Work>,
    files: &[Listed],
    deleting: &Deleting<'_>,
) -> (Vec<Listed>, Vec<PathBuf>) {
    let cancel = deleting.cancel;
    let workers = deleting.workers.max(1);
    let stopped = || cancel.load(Ordering::Relaxed);
    let walk = Walk {
        cancel,
        closing: deleting.closing,
        pause: deleting.pause,
        progress: deleting.progress,
        files,
        failures: Mutex::default(),
        done: Mutex::default(),
        walked: Mutex::default(),
        pool: Pool::new(items, workers, &stopped),
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let _entered = deleting.io.enter();
                walk.work();
            });
        }
    });
    let taken = |paths: Mutex<Vec<PathBuf>>| paths.into_inner().expect("no worker panics");
    let mut done = taken(walk.done);
    if !cancel.load(Ordering::Relaxed) {
        // What stayed in them is listed on its own.
        done.extend(taken(walk.walked));
    }
    let failures = walk.failures.into_inner().expect("no worker panics");
    (failures, done)
}

enum Work {
    Selected(Selected, Arc<Disposition>),
    List(Arc<Folder>),
    Files(Arc<Folder>, Vec<FolderEntry>),
    /// Of a retry: a selected entry, by its path.
    Root(Vec<u16>, Branch),
    /// Of a retry: entries of a folder, by their names.
    Again(Arc<Folder>, Vec<(Vec<u16>, Branch)>),
}

struct Walk<'a> {
    cancel: &'a AtomicBool,
    closing: &'a AtomicBool,
    pause: &'a Pause,
    progress: &'a Progress,
    /// What a retry is for.
    files: &'a [Listed],
    failures: Mutex<Vec<Listed>>,
    /// The paths of `files` that are done.
    done: Mutex<Vec<PathBuf>>,
    /// The folders of `files` that a retry walks, which are done when the
    /// walk ends.
    walked: Mutex<Vec<PathBuf>>,
    pool: Pool<'a, Work>,
}

impl Walk<'_> {
    fn work(&self) {
        let mut page = vec![0u64; LISTING_WORDS];
        while let Some(work) = self.pool.next(Lane::Workers) {
            self.pause.wait(self.cancel);
            match work {
                Work::Selected(selected, disposition) => self.selected(selected, disposition),
                Work::List(folder) => self.list(folder, &mut page),
                Work::Files(folder, names) => self.files(folder, names),
                Work::Root(path, branch) => self.again(&path, branch, None),
                Work::Again(folder, entries) => self.entries_again(folder, entries),
            }
            self.pool.finish(Lane::Workers);
        }
    }

    fn push(&self, work: Work) {
        self.pool.push(work);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Records a failure; the entry stays, and so does `parent`.
    /// `size` is a file's bytes when they are known.
    fn fail(&self, path: &[u16], error: u32, size: Option<u64>, parent: Option<&Folder>) {
        if let Some(parent) = parent {
            parent.keep();
        }
        if self.cancelled() {
            return;
        }
        let (access, reparse) = (Access::Inspect, Reparse::Open);
        let entry = match parent {
            Some(parent) => (parent.children()).open_child(name_of(path), access, reparse),
            None => open_entry(&verbatim(path), access, reparse),
        };
        let until = parent.and_then(|parent| parent.walk.until);
        self.list_failure(Listed {
            size,
            stayed: entry.ok().and_then(|entry| Stayed::of(&entry, until)),
            ..failure(path, error)
        });
    }

    /// Records that `folder` stays because of `error`. `emptied`: everything
    /// in it that the person chose is gone.
    fn fail_folder(&self, folder: &Folder, error: u32, emptied: bool) {
        folder.keep();
        if self.stop(folder).load(Ordering::Relaxed) {
            return;
        }
        let stayed = Stayed::of(&folder.entry, folder.walk.until);
        self.list_failure(Listed {
            stayed: stayed.map(|stayed| Stayed { emptied, ..stayed }),
            ..failure(&folder.path, error)
        });
    }

    fn list_failure(&self, failed: Listed) {
        let mut failures = self.failures.lock().expect("no worker panics");
        self.progress.list(&mut failures, failed);
    }

    /// What keeps `folder` from its delete once it is empty.
    fn stop(&self, folder: &Folder) -> &AtomicBool {
        match folder.walk.role {
            Role::Whole => self.cancel,
            Role::Emptied | Role::Above => self.closing,
        }
    }

    /// Reads what a selected entry is on its own handle, because a Search
    /// selection holds no reparse tag and a junction taken for a folder
    /// would be entered.
    fn selected(&self, selected: Selected, disposition: Arc<Disposition>) {
        let path = &selected.path;
        let opened = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => return self.lost(path, &error, selected.size(), None),
        };
        if !is_folder(tag.attributes, tag.reparse_tag) {
            // A link's own size, not its target's, as a listing gives it.
            let size = (entry.stat().ok()).and_then(|stat| file_size(tag.attributes, stat.size));
            let access = Access::delete(tag.attributes);
            self.delete_entry(path, size, &disposition, None, || entry.reopen(access));
            return;
        }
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
            Err(error) => return self.lost(path, &error, None, None),
        };
        match Folder::new(
            entry,
            view,
            tag.attributes,
            path.clone(),
            None,
            disposition,
            Scope {
                role: Role::Whole,
                until: None,
            },
        ) {
            Ok(folder) => self.push(Work::List(folder)),
            Err(error) => self.fail(path, error, None, None),
        }
    }

    /// Lists `folder`, queues its files in items and its subfolders as their
    /// own items, then gives up the listing's count.
    fn list(&self, folder: Arc<Folder>, page: &mut [u64]) {
        let mut names = Vec::new();
        let mut holds_later = false;
        let listed = list(
            folder.children(),
            page,
            || {
                self.pause.wait(self.cancel);
                self.cancelled()
            },
            |listed| {
                let listed = match listed {
                    Ok(listed) => listed,
                    Err(error) => return self.fail_folder(&folder, error, false),
                };
                if (folder.walk.until).is_some_and(|until| listed.created > until) {
                    holds_later = true;
                    return;
                }
                if is_folder(listed.attributes, listed.reparse_tag.unwrap_or(0)) {
                    self.subfolder(&folder, listed);
                } else {
                    names.push(listed);
                    if names.len() == FILES_PER_ITEM {
                        self.queue_files(&folder, std::mem::take(&mut names));
                    }
                }
            },
        );
        if let Err(error) = listed {
            self.fail_folder(&folder, error, false);
        } else if holds_later {
            self.fail_folder(&folder, ERROR_DIR_NOT_EMPTY, false);
        }
        if !names.is_empty() {
            self.queue_files(&folder, names);
        }
        self.release(folder);
    }

    /// Queues files of `folder`, or deletes them now when enough wait
    /// ([`Pool::push_files`]).
    fn queue_files(&self, folder: &Arc<Folder>, names: Vec<FolderEntry>) {
        folder.hold();
        let work = Work::Files(Arc::clone(folder), names);
        if let Some(Work::Files(folder, names)) = self.pool.push_files(work) {
            self.files(folder, names);
        }
    }

    /// Opens a listed folder relative to its parent and reads what it is now,
    /// not at the listing: a folder swapped for a link since is deleted as a
    /// link.
    fn subfolder(&self, parent: &Arc<Folder>, listed: FolderEntry) {
        let path = join(&parent.path, &listed.name);
        let opened = parent
            .children()
            .open_child(&listed.name, Access::List, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => return self.lost(&path, &error, None, Some(parent)),
        };
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let access = Access::delete(tag.attributes);
            self.delete_entry(
                &path,
                file_size(tag.attributes, listed.size),
                &parent.disposition,
                Some(parent),
                || entry.reopen(access),
            );
            return;
        }
        let view = if tag.reparse_tag == 0 {
            Ok(None)
        } else {
            (parent.children())
                .open_child(&listed.name, Access::List, Reparse::Follow)
                .map(Some)
        };
        let view = match view {
            Ok(view) => view,
            Err(error) => return self.lost(&path, &error, None, Some(parent)),
        };
        let disposition = Arc::clone(&parent.disposition);
        let above = Some(Arc::clone(parent));
        match Folder::new(
            entry,
            view,
            tag.attributes,
            path.clone(),
            above,
            disposition,
            Scope {
                role: Role::Whole,
                until: parent.walk.until,
            },
        ) {
            Ok(folder) => self.push(Work::List(folder)),
            Err(error) => self.fail(&path, error, None, Some(parent)),
        }
    }

    fn files(&self, folder: Arc<Folder>, names: Vec<FolderEntry>) {
        for listed in names {
            self.pause.wait(self.cancel);
            if self.cancelled() {
                break;
            }
            let path = join(&folder.path, &listed.name);
            self.progress.start_file(&path, None, 0);
            let access = Access::delete(listed.attributes);
            let open = || (folder.children()).open_child(&listed.name, access, Reparse::Open);
            match remove(self.cancel, &folder.disposition, open) {
                Ok(()) => self.deleted(listed.size),
                Err(error) => {
                    let size = file_size(listed.attributes, listed.size);
                    self.fail(&path, error, size, Some(&folder));
                }
            }
        }
        self.release(folder);
    }

    /// Counts one item deleted, with `size`, its file's bytes.
    fn deleted(&self, size: u64) {
        // Items first: a report that stops the walk reads them.
        self.progress.add_items(1);
        self.progress.add_bytes(size);
    }

    /// Deletes one file or link, or keeps it with its failure. `size` is a
    /// file's bytes.
    fn delete_entry(
        &self,
        path: &[u16],
        size: Option<u64>,
        disposition: &Disposition,
        parent: Option<&Folder>,
        open: impl Fn() -> Result<Entry, WinError>,
    ) {
        self.progress.start_file(path, None, 0);
        match remove(self.cancel, disposition, open) {
            Ok(()) => self.deleted(size.unwrap_or(0)),
            Err(error) => self.fail(path, error, size, parent),
        }
    }

    /// An entry that failed to open: gone counts as deleted, anything else
    /// keeps it and its folders.
    fn lost(&self, path: &[u16], error: &WinError, size: Option<u64>, parent: Option<&Folder>) {
        if is_gone(error.code) {
            self.progress.add_items(1);
        } else {
            self.fail(path, error.code, size, parent);
        }
    }

    /// Gives up one count of `folder`, and deletes each folder that it
    /// empties.
    fn release(&self, folder: Arc<Folder>) {
        Folder::release(folder, || false, |folder| self.delete_folder(folder));
    }

    /// Deletes `folder`, of which nothing is left to do, and returns whether
    /// it went.
    fn delete_folder(&self, folder: &Folder) -> bool {
        let (role, stop) = (folder.walk.role, self.stop(folder));
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        // Asked first, because a delete tries a folder that is not empty for
        // a while.
        if role != Role::Whole && holds_any(folder) {
            if role == Role::Emptied {
                self.fail_folder(folder, ERROR_DIR_NOT_EMPTY, true);
            }
            return false;
        }
        self.progress.start_file(&folder.path, None, 0);
        let reopen = || folder.entry.reopen(Access::delete(folder.attributes));
        match remove(stop, &folder.disposition, reopen) {
            Ok(()) => {
                self.deleted(0);
                if role == Role::Emptied {
                    self.finish(PathBuf::from(OsString::from_wide(&folder.path)));
                }
                true
            }
            Err(ERROR_DIR_NOT_EMPTY) if role == Role::Above => false,
            Err(error) => {
                self.fail_folder(folder, error, true);
                false
            }
        }
    }

    /// Goes on with a retry in `folder`: queues its `entries` in items, then
    /// gives up the count that the open of the folder holds.
    fn enter_again(&self, folder: Arc<Folder>, entries: BTreeMap<Vec<u16>, Branch>) {
        let mut entries = entries.into_iter();
        loop {
            let item: Vec<_> = entries.by_ref().take(FILES_PER_ITEM).collect();
            if item.is_empty() {
                break;
            }
            folder.hold();
            self.push(Work::Again(Arc::clone(&folder), item));
        }
        self.release(folder);
    }

    fn entries_again(&self, folder: Arc<Folder>, entries: Vec<(Vec<u16>, Branch)>) {
        for (name, branch) in entries {
            self.pause.wait(self.cancel);
            if self.cancelled() {
                folder.keep();
                break;
            }
            self.again(&join(&folder.path, &name), branch, Some(&folder));
        }
        self.release(folder);
    }

    /// Deletes what a retry is for at `path`: the listed entry that stayed
    /// there, or what `branch` leads to below it.
    fn again(&self, path: &[u16], mut branch: Branch, parent: Option<&Arc<Folder>>) {
        let full = verbatim(path);
        let open = |access, reparse| match parent {
            Some(parent) => (parent.children()).open_child(name_of(path), access, reparse),
            None => open_entry(&full, access, reparse),
        };
        let opened = open(Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) if is_gone(error.code) && self.is_absent(path, &branch, parent) => {
                return self.gone(&branch);
            }
            Err(error) => return self.fail_again(&branch, error.code, parent),
        };
        let enters = is_folder(tag.attributes, tag.reparse_tag);
        // Something else than the folder that held the entries: it stays.
        let mut another = false;
        let mut scope = Scope {
            role: Role::Above,
            until: None,
        };
        if let Some(file) = branch.file {
            let stayed = self.files[file].stayed;
            match stayed.map_or(Ok(false), |stayed| stayed.is(&entry)) {
                Err(error) => return self.fail_again(&branch, error, parent),
                Ok(false) => {
                    self.list_again(file, Reason::SourceChanged, parent);
                    branch.file = None;
                    another = true;
                }
                Ok(true) if enters => {
                    let emptied = stayed.is_some_and(|stayed| stayed.emptied);
                    scope = Scope {
                        role: if emptied { Role::Emptied } else { Role::Whole },
                        until: stayed.map(|stayed| stayed.at),
                    };
                }
                Ok(true) => {
                    let size = (entry.stat().ok())
                        .and_then(|stat| file_size(tag.attributes, stat.size))
                        .unwrap_or(0);
                    self.progress.start_file(path, None, 0);
                    // By its name, because an entry that denies its own
                    // delete can still be deleted through its folder.
                    let access = Access::delete(tag.attributes);
                    let open = || {
                        let entry = open(access, Reparse::Open)?;
                        match stayed.map_or(Ok(false), |stayed| stayed.is(&entry)) {
                            Ok(true) => Ok(entry),
                            Ok(false) => Err(ERROR_FILE_NOT_FOUND),
                            Err(error) => Err(error),
                        }
                        .map_err(|code| WinError {
                            code,
                            context: "the entry that stayed",
                        })
                    };
                    let disposition = Disposition::default();
                    let disposition = parent.map_or(&disposition, |parent| &*parent.disposition);
                    match remove(self.cancel, disposition, open) {
                        Ok(()) => {
                            self.deleted(size);
                            self.finish(self.files[file].path.clone());
                        }
                        Err(error) => self.list_again(file, Reason::Failed(error), parent),
                    }
                    branch.file = None;
                    return self.gone(&branch);
                }
            }
        } else if let Some(stayed) = branch.any().and_then(|file| self.files[file].stayed) {
            // Only its volume counts: the folder itself was not listed.
            if let Err(error) = stayed.is(&entry) {
                return self.fail_again(&branch, error, parent);
            }
            another = entry.stat().is_ok_and(|stat| stat.created > stayed.at);
        }
        if !enters {
            // A link leads to other entries than the ones that stayed.
            if let Some(parent) = parent {
                parent.keep();
            }
            return self.gone(&branch);
        }
        let view = if tag.reparse_tag == 0 {
            Ok(None)
        } else {
            open(Access::List, Reparse::Follow).map(Some)
        };
        let role = scope.role;
        let folder = view
            .and_then(|view| Ok((entry.reopen(Access::List)?, view)))
            .map_err(|error| error.code)
            .and_then(|(entry, view)| {
                Folder::new(
                    entry,
                    view,
                    tag.attributes,
                    path.to_vec(),
                    parent.map(Arc::clone),
                    parent.map_or_else(Arc::default, |parent| Arc::clone(&parent.disposition)),
                    scope,
                )
            });
        // With the classic delete a name stays until its last handle closes.
        drop(entry);
        let folder = match folder {
            Ok(folder) => folder,
            Err(error) => return self.fail_again(&branch, error, parent),
        };
        if another {
            folder.keep();
        }
        match branch.file {
            Some(file) if role == Role::Whole => {
                let path = self.files[file].path.clone();
                self.walked.lock().expect("no worker panics").push(path);
                self.push(Work::List(folder));
            }
            _ => self.enter_again(folder, branch.below),
        }
    }

    /// Whether the entry at `path`, which Windows does not find, is gone, and
    /// not the volume that held it.
    fn is_absent(&self, path: &[u16], branch: &Branch, parent: Option<&Arc<Folder>>) -> bool {
        let (None, Some(file)) = (parent, branch.any()) else {
            return true;
        };
        let Some(stayed) = self.files[file].stayed else {
            return false;
        };
        for folder in plain(path).ancestors().skip(1) {
            let folder = verbatim(&units(folder));
            match open_entry(&folder, Access::Inspect, Reparse::Follow) {
                Ok(folder) => return stayed.is(&folder).is_ok(),
                Err(error) if is_gone(error.code) => {}
                Err(_) => return false,
            }
        }
        false
    }

    /// The listed entries of `branch` are no longer there, so they are done.
    fn gone(&self, branch: &Branch) {
        branch.each(&mut |file| {
            self.progress.add_items(1);
            self.finish(self.files[file].path.clone());
        });
    }

    fn finish(&self, path: PathBuf) {
        self.done.lock().expect("no worker panics").push(path);
    }

    /// Lists every entry of `branch` again, because the walk could not get to
    /// them.
    fn fail_again(&self, branch: &Branch, error: u32, parent: Option<&Arc<Folder>>) {
        if let Some(parent) = parent {
            parent.keep();
        }
        branch.each(&mut |file| self.list_again(file, Reason::Failed(error), parent));
    }

    /// Lists an entry again as it was, so that a later retry still knows it.
    fn list_again(&self, file: usize, reason: Reason, parent: Option<&Arc<Folder>>) {
        if let Some(parent) = parent {
            parent.keep();
        }
        if !self.cancelled() {
            self.list_failure(Listed {
                reason,
                ..self.files[file].clone()
            });
        }
    }
}

/// Whether `folder`, which this walk has not listed, holds an entry.
fn holds_any(folder: &Folder) -> bool {
    let found = Cell::new(false);
    // What cannot be listed shows in its delete.
    let _ = list(
        folder.children(),
        &mut [0u64; 512],
        || found.get(),
        |_| found.set(true),
    );
    found.get()
}
