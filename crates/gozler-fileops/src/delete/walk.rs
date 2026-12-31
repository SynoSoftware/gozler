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
//!
//! Continue walks the selected entries again. It deletes only what was there
//! when the delete first ran ([`came_after`]).

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gozler_core::layout::FolderEntry;
use gozler_winfs::{Access, Reparse, WinError, open_entry, verbatim};

use super::{Disposition, Stayed, remove, remove_once};
use crate::again::Branch;
use crate::identity::{join, name_of, units};
use crate::io_threads::IoThreads;
use crate::listing::{FILES_PER_ITEM, LISTING_WORDS, file_size, is_folder, list};
use crate::names::fold;
use crate::operation::{Listed, Pause, Progress, Reason};
use crate::pool::{Lane, Pool};
use crate::receive::{Selected, failure, plain, receive, root_opens, volume_root};
use crate::retry::Held;
use crate::tree::Opened;
use crate::win32::{ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, is_gone};

type Folder = crate::tree::Folder<Scope>;

/// What the walk may delete of a folder.
struct Scope {
    role: Role,
    /// An entry created later is not the person's to delete.
    until: Option<i64>,
    /// It is an entry that the person selected, which the first run and
    /// Continue name once it is gone.
    selected: bool,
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
    /// For Continue, when the delete first ran.
    pub(crate) until: Option<i64>,
    /// It waits between entries while this holds it.
    pub(crate) pause: &'a Pause,
    /// Counts each item deleted, with its file's size, and each one that
    /// failed.
    pub(crate) progress: &'a Progress,
    pub(crate) io: &'a IoThreads,
}

/// Deletes `entries` and everything below them. Returns each entry that it
/// could not delete, in the order the failures happened, and the selected ones
/// that are gone, also after a cancel. The drives of `late` did not answer
/// yet, so each is read on a thread of its own first.
pub(crate) fn delete(
    entries: Vec<Selected>,
    late: Vec<PathBuf>,
    deleting: &Deleting<'_>,
) -> (Vec<Listed>, Vec<PathBuf>) {
    let mut silent: HashMap<Vec<u16>, Vec<PathBuf>> = HashMap::new();
    for path in late {
        let root = volume_root(&verbatim(&units(&path)));
        silent.entry(root).or_default().push(path);
    }
    gozler_winfs::threads::scope(|scope| {
        let later: Vec<_> = (silent.into_values())
            .map(|sources| scope.spawn(move || delete_late(&sources, deleting)))
            .collect();
        let (mut failures, mut done) = delete_read(entries, deleting);
        for volume in later {
            let (failed, ended) = volume.join().expect("no worker panics");
            failures.extend(failed);
            done.extend(ended);
        }
        (failures, done)
    })
}

/// Reads `sources`, which are on one volume, and deletes them.
fn delete_late(sources: &[PathBuf], deleting: &Deleting<'_>) -> (Vec<Listed>, Vec<PathBuf>) {
    let received = {
        let _entered = deleting.io.enter();
        let received = receive(sources, None, deleting.cancel, Some(deleting.pause));
        received.expect("only a destination refuses the entries").0
    };
    if deleting.cancel.load(Ordering::Relaxed) {
        return Default::default();
    }
    let counted = received.missing.len() + received.failures.len();
    deleting.progress.add_items(counted as u64);
    let mut failures = Vec::new();
    for (index, error) in received.failures {
        let failed = Listed::new(sources[index].clone(), Reason::Failed(error));
        deleting.progress.list(&mut failures, failed);
    }
    let (failed, mut done) = delete_read(received.entries, deleting);
    failures.extend(failed);
    done.extend((received.missing.into_iter()).map(|index| sources[index].clone()));
    (failures, done)
}

fn delete_read(entries: Vec<Selected>, deleting: &Deleting<'_>) -> (Vec<Listed>, Vec<PathBuf>) {
    let mut volumes: HashMap<Vec<u16>, (Arc<Disposition>, Vec<Work>)> = HashMap::new();
    for selected in entries {
        let volume = selected.identity.volume().to_vec();
        let (disposition, items) = volumes.entry(volume).or_default();
        items.push(Work::Selected(selected, Arc::clone(disposition), None));
    }
    let volumes = volumes.into_values().map(|(_, items)| items).collect();
    walk_each(volumes, &[], deleting)
}

/// Deletes what stayed of `files`, which `branches` lead to, and each folder
/// on the way that it empties. Returns what it could not delete, and the paths
/// of `files` that are done.
pub(crate) fn delete_again(
    files: &[Listed],
    branches: Vec<(Vec<u16>, Branch)>,
    deleting: &Deleting<'_>,
) -> (Vec<Listed>, Vec<PathBuf>) {
    let mut volumes: HashMap<Vec<u16>, Vec<Work>> = HashMap::new();
    for (path, branch) in branches {
        let volume = fold(&volume_root(&verbatim(&path)));
        (volumes.entry(volume).or_default()).push(Work::Root(path, branch, None));
    }
    walk_each(volumes.into_values().collect(), files, deleting)
}

/// Walks the items of each of `volumes` with workers of their own, so a drive
/// that does not answer holds up only what is on it.
fn walk_each(
    mut volumes: Vec<Vec<Work>>,
    files: &[Listed],
    deleting: &Deleting<'_>,
) -> (Vec<Listed>, Vec<PathBuf>) {
    let last = volumes.pop().unwrap_or_default();
    gozler_winfs::threads::scope(|scope| {
        let others: Vec<_> = (volumes.into_iter())
            .map(|items| scope.spawn(move || walk(items, files, deleting)))
            .collect();
        let (mut failures, mut done) = walk(last, files, deleting);
        for other in others {
            let (failed, ended) = other.join().expect("no worker panics");
            failures.extend(failed);
            done.extend(ended);
        }
        (failures, done)
    })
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
        until: deleting.until,
        pause: deleting.pause,
        progress: deleting.progress,
        files,
        failures: Mutex::default(),
        done: Mutex::default(),
        walked: Mutex::default(),
        pool: Pool::new(items, workers, &stopped),
    };
    gozler_winfs::threads::scope(|scope| {
        let mut started = 0;
        while walk.pool.wants_worker(started) {
            scope.spawn(|| {
                let _entered = deleting.io.enter();
                walk.work();
            });
            started += 1;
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

/// With [`Held`], what another program refused before.
enum Work {
    Selected(Selected, Arc<Disposition>, Option<Held>),
    List(Arc<Folder>),
    /// A folder as the listing of its parent gave it, to open and to list.
    Subfolder(Arc<Folder>, FolderEntry),
    Files(Arc<Folder>, Vec<FolderEntry>, Option<Held>),
    /// Of a retry: a selected entry, by its path.
    Root(Vec<u16>, Branch, Option<Held>),
    /// Of a retry: entries of a folder, by their names.
    Again(Arc<Folder>, Vec<(Vec<u16>, Branch)>, Option<Held>),
}

struct Walk<'a> {
    cancel: &'a AtomicBool,
    closing: &'a AtomicBool,
    /// [`Deleting::until`].
    until: Option<i64>,
    pause: &'a Pause,
    progress: &'a Progress,
    /// What a retry is for.
    files: &'a [Listed],
    failures: Mutex<Vec<Listed>>,
    /// The paths of `files` that are done, or without a retry the selected
    /// entries that are gone.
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
                // The others run after a cancel too, because each gives up its
                // count of a folder.
                Work::Selected(..) | Work::Root(..) if self.cancelled() => {}
                Work::Selected(selected, disposition, held) => {
                    self.selected(selected, disposition, held);
                }
                Work::List(folder) => self.list(folder, &mut page),
                Work::Subfolder(parent, listed) => {
                    if !self.cancelled() {
                        self.subfolder(&parent, listed, &mut page);
                    }
                    self.release(parent);
                }
                Work::Files(folder, names, held) => self.files(folder, names, held),
                Work::Root(path, branch, held) => self.again(&path, branch, None, held),
                Work::Again(folder, entries, held) => self.entries_again(folder, entries, held),
            }
            self.pool.finish(Lane::Workers);
        }
    }

    fn push(&self, work: Work) {
        self.pool.push(work);
    }

    fn put_back(&self, work: Work, held: Held) {
        self.pool.push_later(Lane::Workers, work, held);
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
        let until = parent.map_or(self.until, |parent| parent.walk.until);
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
        let stayed = Stayed::of(&folder.opened.entry, folder.walk.until);
        self.list_failure(Listed {
            stayed: stayed.map(|stayed| Stayed { emptied, ..stayed }),
            ..failure(&folder.path, error)
        });
    }

    fn list_failure(&self, failed: Listed) {
        self.progress.add_items(1);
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
    fn selected(&self, selected: Selected, disposition: Arc<Disposition>, held: Option<Held>) {
        let path = &selected.path;
        let opened = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => return self.lost(path, error.code, selected.size(), None),
        };
        let enters = is_folder(tag.attributes, tag.reparse_tag);
        let mut size = None;
        // Only Continue has a question about a folder, which has no size.
        if !enters || self.until.is_some() {
            match (self.until, entry.stat_changed()) {
                (Some(_), Err(error)) => return self.fail(path, error.code, None, None),
                (Some(until), Ok((stat, changed)))
                    if came_after(until, enters, [stat.created, stat.last_write, changed]) =>
                {
                    let path = PathBuf::from(OsString::from_wide(path));
                    return self.list_failure(Listed::new(path, Reason::SourceChanged));
                }
                // A link's own size, not its target's, as a listing gives it.
                (_, Ok((stat, _))) => size = file_size(tag.attributes, stat.size),
                (None, Err(_)) => {}
            }
        }
        if !enters {
            let access = Access::delete(tag.attributes);
            self.progress.start_file(path, None, 0);
            match remove_once(&disposition, || entry.reopen(access)) {
                Ok(()) => {
                    self.deleted(size.unwrap_or(0));
                    self.finish(PathBuf::from(OsString::from_wide(path)));
                }
                Err(error) => match Held::next(held, error) {
                    Some(held) => {
                        let work = Work::Selected(selected, disposition, Some(held));
                        self.put_back(work, held);
                    }
                    None => self.fail(path, error, size, None),
                },
            }
            return;
        }
        let follow = || open_entry(&selected.verbatim, Access::List, Reparse::Follow);
        let opened = (entry.reopen(Access::List))
            .map_err(|error| error.code)
            .and_then(|entry| Opened::new(entry, tag, follow));
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => return self.lost(path, error, None, None),
        };
        let scope = Scope {
            role: Role::Whole,
            until: self.until,
            selected: true,
        };
        let folder = Folder::top(opened, path.clone(), disposition, scope);
        self.push(Work::List(folder));
    }

    /// Lists `folder`, queues its files in items and each subfolder as an item
    /// of its own ([`Walk::subfolder`]), then gives up the listing's count.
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
                // A cancel can come in the middle of a page.
                if self.cancelled() {
                    return;
                }
                let listed = match listed {
                    Ok(listed) => listed,
                    Err(error) => return self.fail_folder(&folder, error, false),
                };
                let enters = is_folder(listed.attributes, listed.reparse_tag.unwrap_or(0));
                let is_later = match self.until {
                    Some(until) => {
                        let times = [listed.created, listed.last_write, listed.changed];
                        came_after(until, enters, times)
                    }
                    // Not by the change time: before a retry the person can
                    // have changed the permissions, which sets it.
                    None => (folder.walk.until).is_some_and(|until| listed.created > until),
                };
                if is_later {
                    holds_later = true;
                    return;
                }
                if enters {
                    // To open one is a round trip or two on a share, which
                    // the workers share.
                    folder.hold();
                    self.push(Work::Subfolder(Arc::clone(&folder), listed));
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
            // Continue deletes the rest or lists it, so a retry has nothing to
            // delete in the folder.
            self.fail_folder(&folder, ERROR_DIR_NOT_EMPTY, self.until.is_some());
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
        let work = Work::Files(Arc::clone(folder), names, None);
        if let Some(Work::Files(folder, names, held)) = self.pool.push_files(work) {
            self.files(folder, names, held);
        }
    }

    /// Opens a listed folder relative to its parent, reads what it is now, not
    /// at the listing, and lists it. A folder swapped for a link since is
    /// deleted as a link.
    fn subfolder(&self, parent: &Arc<Folder>, listed: FolderEntry, page: &mut [u64]) {
        let path = join(&parent.path, &listed.name);
        let opened = parent
            .children()
            .open_child(&listed.name, Access::List, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => return self.lost(&path, error.code, None, Some(parent)),
        };
        if !is_folder(tag.attributes, tag.reparse_tag) {
            let access = Access::delete(tag.attributes);
            self.progress.start_file(&path, None, 0);
            let size = file_size(tag.attributes, listed.size);
            match remove(self.cancel, &parent.disposition, || entry.reopen(access)) {
                Ok(()) => self.deleted(size.unwrap_or(0)),
                Err(error) => self.fail(&path, error, size, Some(parent)),
            }
            return;
        }
        let follow = || (parent.children()).open_child(&listed.name, Access::List, Reparse::Follow);
        let opened = match Opened::new(entry, tag, follow) {
            Ok(opened) => opened,
            Err(error) => return self.lost(&path, error, None, Some(parent)),
        };
        let scope = Scope {
            role: Role::Whole,
            until: parent.walk.until,
            selected: false,
        };
        self.list(Folder::new(opened, path, parent, scope), page);
    }

    /// Deletes files of `folder`, and puts back those that another program
    /// refuses.
    fn files(&self, folder: Arc<Folder>, names: Vec<FolderEntry>, held: Option<Held>) {
        let mut refused = Vec::new();
        let mut next = None;
        for listed in names {
            self.pause.wait(self.cancel);
            if self.cancelled() {
                break;
            }
            let path = join(&folder.path, &listed.name);
            self.progress.start_file(&path, None, 0);
            let access = Access::delete(listed.attributes);
            let open = || (folder.children()).open_child(&listed.name, access, Reparse::Open);
            match remove_once(&folder.disposition, open) {
                Ok(()) => self.deleted(listed.size),
                Err(error) => match Held::next(held, error) {
                    Some(held) => {
                        next = Some(held);
                        refused.push(listed);
                    }
                    None => {
                        let size = file_size(listed.attributes, listed.size);
                        self.fail(&path, error, size, Some(&folder));
                    }
                },
            }
        }
        match next {
            Some(held) => self.put_back(Work::Files(folder, refused, Some(held)), held),
            None => self.release(folder),
        }
    }

    /// Counts one item deleted, with `size`, its file's bytes.
    fn deleted(&self, size: u64) {
        // Items first: a report that stops the walk reads them.
        self.progress.add_items(1);
        self.progress.add_calls(1);
        self.progress.add_bytes(size);
    }

    /// An entry that failed to open: gone counts as deleted, anything else
    /// keeps it and its folders. A selected one is opened by its full path, so
    /// it is gone only when its volume is there ([`root_opens`]).
    fn lost(&self, path: &[u16], error: u32, size: Option<u64>, parent: Option<&Folder>) {
        let is_deleted =
            is_gone(error) && (parent.is_some() || root_opens(&volume_root(&verbatim(path))));
        if is_deleted {
            self.progress.add_items(1);
            if parent.is_none() {
                self.finish(PathBuf::from(OsString::from_wide(path)));
            }
        } else {
            self.fail(path, error, size, parent);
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
        let Opened {
            entry, attributes, ..
        } = &folder.opened;
        let reopen = || entry.reopen(Access::delete(*attributes));
        match remove(stop, &folder.disposition, reopen) {
            Ok(()) => {
                self.deleted(0);
                if role == Role::Emptied || folder.walk.selected {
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
            self.push(Work::Again(Arc::clone(&folder), item, None));
        }
        self.release(folder);
    }

    fn entries_again(
        &self,
        folder: Arc<Folder>,
        entries: Vec<(Vec<u16>, Branch)>,
        held: Option<Held>,
    ) {
        for (name, branch) in entries {
            self.pause.wait(self.cancel);
            if self.cancelled() {
                folder.keep();
                break;
            }
            self.again(&join(&folder.path, &name), branch, Some(&folder), held);
        }
        self.release(folder);
    }

    /// Deletes what a retry is for at `path`: the listed entry that stayed
    /// there, or what `branch` leads to below it.
    fn again(
        &self,
        path: &[u16],
        mut branch: Branch,
        parent: Option<&Arc<Folder>>,
        held: Option<Held>,
    ) {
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
            selected: false,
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
                        selected: false,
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
                    match remove_once(disposition, open) {
                        Ok(()) => {
                            self.deleted(size);
                            self.finish(self.files[file].path.clone());
                        }
                        Err(error) => match Held::next(held, error) {
                            Some(held) => {
                                let work = match parent {
                                    Some(parent) => {
                                        parent.hold();
                                        let entry = (name_of(path).to_vec(), branch);
                                        Work::Again(Arc::clone(parent), vec![entry], Some(held))
                                    }
                                    None => Work::Root(path.to_vec(), branch, Some(held)),
                                };
                                return self.put_back(work, held);
                            }
                            None => self.list_again(file, Reason::Failed(error), parent),
                        },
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
        let role = scope.role;
        let follow = || open(Access::List, Reparse::Follow);
        let opened = (entry.reopen(Access::List))
            .map_err(|error| error.code)
            .and_then(|entry| Opened::new(entry, tag, follow));
        // With the classic delete a name stays until its last handle closes.
        drop(entry);
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => return self.fail_again(&branch, error, parent),
        };
        let folder = match parent {
            Some(parent) => Folder::new(opened, path.to_vec(), parent, scope),
            None => Folder::top(opened, path.to_vec(), Arc::default(), scope),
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

/// Whether an entry came to its folder after `until`, by the times when it was
/// created, last written and last changed. A new file gets the creation time
/// of one of its name that was deleted less than 15 s before, and a moved
/// entry keeps its own, but both get a new change time. So does a folder that
/// gets or loses an entry, which dates its last write too.
fn came_after(until: i64, is_folder: bool, times: [i64; 3]) -> bool {
    let [created, last_write, changed] = times;
    created > until || (changed > until && (!is_folder || last_write <= until))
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
