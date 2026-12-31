//! How a volume's index is brought up to date after each journal batch, and
//! the folder walk that this and a ReFS build share. The volume's reads are
//! behind [`VolumeReads`] and the index's lock behind [`SharedIndex`], so all
//! of it runs without a volume.
//!
//! A USN record carries a structural change (create, rename, delete), which
//! [`settle_batch`] applies at once, but no size or date. A `HARD_LINK_CHANGE`
//! record names one link and may name a dead one, so the index cannot learn a
//! file's real link set from the journal either. A folder walk lists one
//! folder at a time, so it is not a snapshot: a folder moved during the walk
//! from a part not yet listed into one already listed is never listed, and the
//! journal records no change to what it holds. After applying the batch,
//! `settle_batch` asks the volume for what the records leave out, in this
//! order:
//!
//! 1. the descriptor of each folder that has none or whose permissions
//!    changed ([`ApplyOutcome::needs_descriptor`]);
//! 2. the folders whose contents the index missed
//!    ([`ApplyOutcome::needs_walk`]), and
//!    everything under them, with each one's descriptor, which step 1 then
//!    leaves out; a listing that fails fails the settle, and the tail answers
//!    with a rescan;
//! 3. the size and date of each changed file, and from the sizes the bytes
//!    of the batch's writes (`Writes::add_sizes`);
//! 4. the link set of each file whose links changed, and of each renamed file
//!    while the index may lack one of its names.
//!
//! A file that a program holds open writes no record until it closes, so
//! [`OpenFiles`] keeps such files, and the tail reads their sizes again
//! every few seconds. On the same beat it reads again the link sets that
//! step 4 could not read ([`read_unread_links`]), because a file's names
//! can change while they are read.
//!
//! Such a folder's entries are hidden until its descriptor is read, and the
//! later steps can take seconds, so the descriptors come first. The link step
//! finds each link's folder by its file ID, and that folder may be one the
//! missed-folder walk adds, so the walk comes before it.
//!
//! Every read of the volume happens with the index unlocked, because one read
//! can block on a slow disk, and a lock held across it would stall every
//! search on the volume. Each step applies what it read in one short
//! [`SharedIndex::write`]. Before the batch and the walk's names are applied,
//! [`make_room`] grows the hash tables they need while searches keep reading,
//! so that write does not rehash one.

use std::collections::{HashSet, VecDeque};

use crate::alarm::Watched;
use crate::index::volume::{Room, make_room};
use crate::index::writes;
use crate::index::{Anomaly, ApplyOutcome, LinkTarget, VolumeIndex};
use crate::layout::LayoutFile;
use crate::types::Frn;
use crate::usn::record::{
    FILE_ATTRIBUTE_REPARSE_POINT, ParsedUsnRecord, USN_REASON_CLOSE, USN_REASON_FILE_CREATE,
    USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
    USN_REASON_REPARSE_POINT_CHANGE,
};
use rustc_hash::FxHashMap;

/// What the walk and the settle read from the volume.
pub trait VolumeReads {
    /// Why a read failed, for a log line and a rescan's reason.
    type Error: std::fmt::Display;

    /// Lists `folder`: hands `listed` the folder's descriptor once, then each
    /// page of its names. `Ok(false)` means the folder is gone or being
    /// deleted, so it holds nothing to list. A descriptor read that fails
    /// does not fail the listing.
    fn list_folder(
        &mut self,
        folder: Frn,
        listed: &mut dyn FnMut(Listed),
    ) -> Result<bool, Self::Error>;

    /// The security descriptor of folder `frn`; `Ok(None)` when the folder
    /// is gone or being deleted.
    fn folder_descriptor(&mut self, frn: Frn) -> Result<Option<Vec<u8>>, Self::Error>;

    /// The size and date of `frn`; `Ok(None)` when it is gone or being
    /// deleted.
    fn stat(&mut self, frn: Frn) -> Result<Option<FileStat>, Self::Error>;

    /// Every current name of `frn`, each with its folder; `Ok(None)` when the
    /// file is gone.
    fn links(&mut self, frn: Frn) -> Result<Option<Vec<FileLink>>, Self::Error>;
}

/// What a folder listing hands its caller, in the order the walk reads it.
pub enum Listed {
    /// Once per folder the walk opens, before its first page. The folder
    /// comes from the walk, not from a listing, because an empty folder
    /// lists no page. `descriptor` is `None` when its read failed, which the
    /// reader logs.
    Folder {
        frn: Frn,
        descriptor: Option<Vec<u8>>,
    },
    /// Each page of that folder's listing.
    Page(Vec<LayoutFile>),
}

impl Listed {
    /// Applies one event of a walk: a folder's descriptor, or a page's names.
    /// A descriptor read that failed changes nothing, so the folder stays
    /// without one.
    ///
    /// A subfolder's entry comes from its parent's page, which a walk gives
    /// before the subfolder's own `Folder`, so events must be applied in walk
    /// order: [`VolumeIndex::set_folder_descriptor`] ignores a folder not yet
    /// in the index.
    pub fn apply(&self, index: &mut VolumeIndex) {
        match self {
            Listed::Folder {
                frn,
                descriptor: Some(descriptor),
            } => index.set_folder_descriptor(*frn, descriptor),
            Listed::Folder {
                descriptor: None, ..
            } => {}
            Listed::Page(files) => {
                for file in files {
                    index.insert_listed(file);
                }
            }
        }
    }
}

/// A file's size and last-write time, as [`VolumeIndex::set_stat`] takes them.
pub struct FileStat {
    pub size: u64,
    pub mtime: i64,
    pub created: i64,
}

/// One hard-link name of a file.
pub struct FileLink {
    /// The file ID of the folder that holds the name.
    pub folder: Frn,
    /// The name in WTF-8.
    pub name: Vec<u8>,
}

/// A volume's index behind its lock. Each call is one lock window.
pub trait SharedIndex {
    fn read<R>(&self, f: impl FnOnce(&VolumeIndex) -> R) -> R;
    fn write<R>(&self, f: impl FnOnce(&mut VolumeIndex) -> R) -> R;

    /// Replaces part of the index, holding the exclusive lock only for the
    /// swap. `plan` builds the replacement while searches keep reading and
    /// no writer can change the index, so it stays valid; `install` swaps it
    /// in under the exclusive lock and returns what it replaced, which is
    /// dropped after the lock is released. Returns whether `plan` built one.
    fn replace<P, O>(
        &self,
        plan: impl FnOnce(&VolumeIndex) -> Option<P>,
        install: impl FnOnce(&mut VolumeIndex, P) -> O,
    ) -> bool;
}

#[cfg(test)]
impl SharedIndex for std::cell::RefCell<VolumeIndex> {
    fn read<R>(&self, f: impl FnOnce(&VolumeIndex) -> R) -> R {
        f(&self.borrow())
    }

    fn write<R>(&self, f: impl FnOnce(&mut VolumeIndex) -> R) -> R {
        f(&mut self.borrow_mut())
    }

    fn replace<P, O>(
        &self,
        plan: impl FnOnce(&VolumeIndex) -> Option<P>,
        install: impl FnOnce(&mut VolumeIndex, P) -> O,
    ) -> bool {
        let Some(new) = plan(&self.borrow()) else {
            return false;
        };
        install(&mut self.borrow_mut(), new);
        true
    }
}

/// One batch of journal records for [`settle_batch`].
pub struct Batch<'a> {
    pub records: &'a [ParsedUsnRecord],
    /// The reads are still replaying the changes made while a folder walk
    /// listed the volume: a ReFS build's walk, or the walk of folders the
    /// index missed.
    pub replaying_walk: bool,
    /// The reads have passed every change made during the volume's last
    /// build, so a folder this batch creates is created now, and the batch
    /// checks it for a copy into itself.
    pub detects_repeats: bool,
    /// The key of each record's name in the table of writes, made here
    /// rather than in the write lock's hold, because folding the names is
    /// most of what counting costs.
    pub name_keys: Vec<u64>,
    /// The wear alarm's limits that a window watches, which the batch's
    /// writes are checked against ([`VolumeIndex::alarms`]).
    pub limits: Watched,
}

impl<'a> Batch<'a> {
    /// A batch of `records` that replays no build and no walk, as most
    /// batches do, and checks no limit.
    pub fn of(records: &'a [ParsedUsnRecord]) -> Self {
        Batch {
            records,
            replaying_walk: false,
            detects_repeats: true,
            name_keys: writes::name_keys(records),
            limits: Watched::default(),
        }
    }

    /// When the batch's last change was made, a FILETIME; 0 for a batch of
    /// no records.
    pub fn time(&self) -> i64 {
        self.records.last().map_or(0, |rec| rec.time)
    }
}

/// What a settled batch leaves for the caller to log and do.
pub struct Settled {
    pub anomalies: Vec<Anomaly>,
    /// The folders the index missed, which the settle listed, and the names it
    /// listed in them.
    pub missed_folders: usize,
    pub missed_entries: usize,
    /// The folders whose reparse data the caller reads for
    /// [`VolumeIndex::set_folder_link`]: those whose reparse point changed,
    /// and the reparse points among the folders the index missed and the
    /// folders listed in them.
    pub link_folders: Vec<Frn>,
    /// As [`ApplyOutcome::wants_compact`].
    pub wants_compact: bool,
}

/// A folder could not be listed, so the index cannot tell which names it
/// missed.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("listing folder {folder:?}: {error}")]
pub struct WalkFailed<E> {
    pub folder: Frn,
    pub error: E,
}

/// How a [`walk_folders`] ended.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Walk<E> {
    /// Every folder was listed, except these.
    Complete(Vec<WalkFailed<E>>),
    /// `cancelled` stopped the walk before it listed every folder.
    Cancelled,
}

/// Lists every folder in `tops` and every folder under them, and hands each
/// folder's descriptor and each page of listed names to `insert`, in walk
/// order. `cancelled` is asked before each folder.
///
/// A folder that is gone when the walk lists it is skipped: the journal's
/// delete record removes it. A folder whose listing fails in any other way
/// is tried once more after all the others, because a busy disk, or a read
/// that the supervisor cancelled, can succeed then; [`Walk::Complete`] names
/// each folder that failed twice. A folder reparse point, such as a junction,
/// is listed but not entered, so the walk cannot loop or leave the volume.
///
/// Each folder is listed once. A folder that moved during the walk can be met
/// again, and the journal records every change after its first listing; a
/// listing that names a folder inside itself, which only corrupt data can
/// do, would otherwise make the walk endless.
pub fn walk_folders<R: VolumeReads>(
    reads: &mut R,
    tops: &[Frn],
    mut cancelled: impl FnMut() -> bool,
    mut insert: impl FnMut(Listed),
) -> Walk<R::Error> {
    let mut folders: VecDeque<Frn> = tops.iter().copied().collect();
    let mut listed: HashSet<Frn> = HashSet::new();
    let mut failed_once = Vec::new();
    let mut failed = Vec::new();
    loop {
        let (folder, is_retry) = match folders.pop_front() {
            Some(folder) if listed.insert(folder) => (folder, false),
            Some(_) => continue,
            None => match failed_once.pop() {
                Some(folder) => (folder, true),
                None => return Walk::Complete(failed),
            },
        };
        if cancelled() {
            return Walk::Cancelled;
        }
        let list = reads.list_folder(folder, &mut |event| {
            if let Listed::Page(files) = &event {
                folders.extend(
                    files
                        .iter()
                        .filter(|f| f.is_dir() && f.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
                        .map(|f| f.frn),
                );
            }
            insert(event);
        });
        match list {
            Ok(_) => {}
            Err(error) if is_retry => failed.push(WalkFailed { folder, error }),
            Err(_) => failed_once.push(folder),
        }
    }
}

/// Applies `batch` to `index`, then reads from `reads` what its records leave
/// out and applies that too, in the order the module doc gives.
///
/// `cancelled` is asked before each folder and each file. Once it says stop,
/// the settle returns at once and applies nothing more, compaction included,
/// because the daemon is exiting and would never serve the result.
///
/// A descriptor read that fails leaves its folder with none, which hides the
/// folder's entries, and [`VolumeIndex::unread_folder_count`] counts it.
/// A size or date read that fails leaves the file without a date
/// ([`VolumeIndex::forget_date`]). A link read that fails, or a link in a
/// folder the index does not hold yet, keeps the file's names until
/// [`read_unread_links`] reads them.
///
/// # Errors
///
/// [`WalkFailed`] when a missed folder could not be listed. The batch is
/// applied, but the folder's contents stay missing until a rescan.
pub fn settle_batch<R: VolumeReads>(
    index: &impl SharedIndex,
    reads: &mut R,
    batch: Batch<'_>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Settled, WalkFailed<R::Error>> {
    make_room(index, &Room::of(batch.records));
    let ApplyOutcome {
        needs_stat,
        needs_link_reconcile: mut relink,
        needs_walk,
        needs_descriptor,
        anomalies,
        wants_compact,
        mut writes,
    } = index.write(|i| i.apply_batch(&batch));
    // Stable, so each file's writes keep the order of their records.
    writes.sort_by_key(|w| w.frn);
    let mut settled = Settled {
        anomalies,
        missed_folders: 0,
        missed_entries: 0,
        link_folders: (batch.records.iter())
            .filter(|rec| {
                rec.is_dir()
                    && (rec.reason & USN_REASON_REPARSE_POINT_CHANGE != 0
                        || rec.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                            && needs_walk.binary_search(&rec.frn).is_ok())
            })
            .map(|rec| rec.frn)
            .collect(),
        wants_compact: false,
    };

    index.read(|i| {
        // A rename record replaces the one name the index holds, but the
        // renamed name can be another one that the index lacks: one that a
        // walk never listed, because it was renamed during the walk from a
        // folder not yet listed into one already listed, or one of
        // `VolumeIndex::may_lack_names`. The link step restores the file's
        // real names.
        if batch.replaying_walk || i.may_lack_names() {
            relink.extend(
                batch
                    .records
                    .iter()
                    .filter(|r| r.reason & USN_REASON_RENAME_NEW_NAME != 0 && !r.is_dir())
                    .map(|r| r.frn)
                    // Not one in a left-out folder.
                    .filter(|&frn| i.head_of(frn).is_some()),
            );
            relink.sort_unstable();
            relink.dedup();
        }
    });

    // The missed-folder walk reads the descriptor of each folder it lists.
    let needs_descriptor: Vec<Frn> = needs_descriptor
        .into_iter()
        .filter(|frn| needs_walk.binary_search(frn).is_err())
        .collect();
    if !needs_descriptor.is_empty() {
        let mut descriptors = Vec::with_capacity(needs_descriptor.len());
        for frn in needs_descriptor {
            if cancelled() {
                return Ok(settled);
            }
            // A folder that is gone needs none: the journal's delete record
            // removes it.
            if let Ok(Some(descriptor)) = reads.folder_descriptor(frn) {
                descriptors.push((frn, descriptor));
            }
        }
        index.write(|i| {
            for (frn, descriptor) in &descriptors {
                i.set_folder_descriptor(*frn, descriptor);
            }
        });
    }

    // The files the walk lists, whose sizes it stores before the size step.
    let mut walked = Vec::new();
    if !needs_walk.is_empty() {
        let mut events = Vec::new();
        let walk = walk_folders(reads, &needs_walk, &mut cancelled, |listed| {
            events.push(listed);
        });
        let Walk::Complete(failed) = walk else {
            return Ok(settled);
        };
        if let Some(failed) = failed.into_iter().next() {
            // The rebuild that follows keeps the table, and the size step
            // that would add these writes' bytes never runs.
            if !writes.is_empty() {
                index.write(|i| i.writes_mut().mark_at_least(&writes));
            }
            return Err(failed);
        }
        let entries = events
            .iter()
            .map(|e| match e {
                Listed::Page(files) => files.len(),
                Listed::Folder { .. } => 0,
            })
            .sum();
        let listed = events.iter().flat_map(|e| match e {
            Listed::Page(files) => files.as_slice(),
            Listed::Folder { .. } => &[],
        });
        if !writes.is_empty() {
            walked = listed.clone().map(|file| file.frn).collect();
            walked.sort_unstable();
        }
        let mut link_folders: Vec<Frn> = (listed.clone())
            .filter(|f| f.is_dir() && f.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            .map(|f| f.frn)
            .collect();
        make_room(index, &Room::of_listed(listed));
        index.write(|i| {
            for event in &events {
                event.apply(i);
            }
            i.recheck_listed(&needs_walk);
            // Without those the Include rules leave out.
            link_folders.retain(|&frn| i.head_of(frn).is_some());
        });
        settled.link_folders.append(&mut link_folders);
        settled.missed_folders = needs_walk.len();
        settled.missed_entries = entries;
    }

    // A file created or changed after the build has no size or date in its
    // record; without this it stays unknown, which the CSV output renders as
    // a folder. A file whose links changed is read too; that does not refresh
    // its names.
    let mut dirty: Vec<Frn> = needs_stat.iter().chain(&relink).copied().collect();
    dirty.sort_unstable();
    dirty.dedup();
    let mut stats = Vec::with_capacity(dirty.len());
    let mut unread = Vec::new();
    for frn in dirty {
        if cancelled() {
            return Ok(settled);
        }
        match reads.stat(frn) {
            Ok(Some(stat)) => stats.push((frn, stat)),
            Ok(None) => {}
            Err(_) => unread.push(frn),
        }
    }
    if !stats.is_empty() || !unread.is_empty() || !writes.is_empty() {
        index.write(|i| {
            // Before `set_stat`, which replaces the sizes before.
            if !writes.is_empty() {
                i.add_write_sizes(&writes, &walked, |frn| {
                    stats
                        .binary_search_by_key(&frn, |(frn, _)| *frn)
                        .ok()
                        .map(|at| stats[at].1.size)
                });
                i.check_written(&writes, &batch.limits, batch.time());
            }
            for (frn, stat) in &stats {
                let mark = i.change_mark();
                i.set_stat(*frn, stat.size, stat.mtime);
                i.set_created(*frn, stat.created);
                // The record that asked for the stat left the note to it
                // (`VolumeIndex::apply_batch`): the record changed the file,
                // if only its date recently changed, also when the stat
                // finds every value as it was.
                if i.change_mark() == mark {
                    i.note_file(*frn);
                }
            }
            for &frn in &unread {
                i.forget_date(frn);
            }
        });
    }

    if !read_links(index, reads, relink, &mut cancelled) {
        return Ok(settled);
    }

    settled.link_folders.sort_unstable();
    settled.link_folders.dedup();
    settled.wants_compact = wants_compact;
    Ok(settled)
}

/// Reads again, with the index unlocked, the names that earlier reads could
/// not: the files [`VolumeIndex::links_to_read`] gives for `round`.
/// `cancelled` is asked before each file.
pub fn read_unread_links<R: VolumeReads>(
    index: &impl SharedIndex,
    reads: &mut R,
    round: u32,
    cancelled: impl FnMut() -> bool,
) {
    let files = index.read(|i| i.links_to_read(round));
    if !files.is_empty() {
        read_links(index, reads, files, cancelled);
    }
}

/// At most this many files are asked about for one [`prove_names`], because
/// the tail reads no journal meanwhile.
const MOST_DOUBTS: usize = 256;

/// The index's instance ([`VolumeIndex::instance`]) when the index holds
/// every name on its volume, `None` when it may lack one. The caller has
/// settled every change up to now. Two things can still hide a name: a file
/// whose names could not be read, which this reads again, and a folder that
/// the index lacks. An entry below such a folder has no full path, and only a
/// file that is gone may stay without one.
pub fn prove_names<R: VolumeReads>(
    index: &impl SharedIndex,
    reads: &mut R,
    mut cancelled: impl FnMut() -> bool,
) -> Option<u64> {
    let (never_read, unread, pathless) = index.read(|i| {
        let pathless = i.orphans().map(|idx| i.entry(idx).frn());
        (
            i.stats().link_reconciles_dropped > 0,
            i.unread_links().collect::<Vec<Frn>>(),
            pathless.take(MOST_DOUBTS + 1).collect::<Vec<Frn>>(),
        )
    });
    if never_read || unread.len() + pathless.len() > MOST_DOUBTS {
        return None;
    }
    for frn in pathless {
        if cancelled() || !matches!(reads.stat(frn), Ok(None)) {
            return None;
        }
    }
    if !unread.is_empty() && !read_links(index, reads, unread, &mut cancelled) {
        return None;
    }
    index.read(|i| (i.unread_link_count() == 0).then(|| i.instance()))
}

/// Reads every name of each of `files` and reconciles the index to them in
/// one write. A file whose names could not all be read, or that has a name
/// in a folder the index does not hold yet, keeps its names and is read
/// again later ([`VolumeIndex::note_unread_links`]), because a partial set
/// would delete the names left out. Returns `false` when `cancelled`
/// stopped it, and then applies nothing.
fn read_links<R: VolumeReads>(
    index: &impl SharedIndex,
    reads: &mut R,
    files: Vec<Frn>,
    mut cancelled: impl FnMut() -> bool,
) -> bool {
    let mut resolved: Vec<(Frn, Vec<LinkTarget>)> = Vec::new();
    let mut unread = Vec::new();
    let mut gone = Vec::new();
    for frn in files {
        if cancelled() {
            return false;
        }
        let links = match reads.links(frn) {
            Ok(Some(links)) if !links.is_empty() => links,
            // Gone: leave the entry alone, the journal's delete record removes
            // it. Never reconcile to an empty set, which deletes the file.
            Ok(_) => {
                gone.push(frn);
                continue;
            }
            Err(_) => {
                unread.push(frn);
                continue;
            }
        };
        // By the folder's file ID: its path would do only if the index were
        // current, and during the replay of a build it is not, because a path
        // can name a folder that a later record renames or swaps.
        let targets = index.read(|i| {
            links
                .into_iter()
                // A name in a folder the Include rules left out is no name
                // the index keeps.
                .filter(|link| !i.is_left_out(link.folder))
                .map(|link| {
                    let parent = i.head_of(link.folder)?;
                    Some(LinkTarget {
                        parent,
                        name: link.name,
                    })
                })
                .collect::<Option<Vec<_>>>()
        });
        match targets {
            Some(targets) => resolved.push((frn, targets)),
            None => unread.push(frn),
        }
    }
    if !resolved.is_empty() || !unread.is_empty() || !gone.is_empty() {
        index.write(|i| {
            i.note_unread_links(&unread);
            i.forget_unread_links(&gone);
            for (frn, targets) in &resolved {
                i.reconcile_links(*frn, targets);
            }
        });
    }
    true
}

/// At most this many files of a volume are re-read while a program holds
/// them open ([`OpenFiles`]).
const MOST_OPEN: usize = 256;

/// The files of a volume that a program holds open for writing: the latest
/// record of each has a data bit and no `CLOSE`. NTFS writes a record only
/// when an open adds a reason bit and when the last handle closes, so a
/// program that keeps a file open and writes it on writes no record, and
/// the size step never reads its new size. [`Self::read`] reads it.
///
/// The list keeps at most `MOST_OPEN` files. When it is full, a new file
/// waits, because the files held open longest are the ones it is for. A
/// record with `CLOSE`, a delete or a rename takes a file off it.
#[derive(Default)]
pub struct OpenFiles {
    /// Each file's open: the kinds of write and whether it created the file.
    /// [`Self::read`] fills in the rows from the index.
    files: FxHashMap<Frn, writes::PendingWrite>,
}

impl OpenFiles {
    /// Notes the files that `batch` leaves open for writing, and those it
    /// closes, deletes or renames. Call it for every batch, in order.
    pub fn note(&mut self, batch: &Batch<'_>) {
        let ends = USN_REASON_CLOSE
            | USN_REASON_FILE_DELETE
            | USN_REASON_RENAME_NEW_NAME
            | USN_REASON_RENAME_OLD_NAME;
        for rec in batch.records {
            if rec.is_dir() {
                continue;
            }
            if rec.reason & ends != 0 {
                self.files.remove(&rec.frn);
            } else if rec.reason & writes::DATA != 0
                && (self.files.len() < MOST_OPEN || self.files.contains_key(&rec.frn))
            {
                let open = writes::PendingWrite {
                    frn: rec.frn,
                    folder: rec.parent_frn,
                    name: 0,
                    step: 0,
                    marks: writes::Marks::of(rec.reason),
                    created: rec.reason & USN_REASON_FILE_CREATE != 0,
                    closed: false,
                    renamed: false,
                };
                self.files.insert(rec.frn, open);
            }
        }
    }

    /// Reads the size and date of each listed file with the index unlocked,
    /// and answers those that differ from the index. `cancelled` is asked
    /// before each file. A file that is gone, that the index no longer
    /// holds, or whose record names a folder the Include rules leave out
    /// leaves the list; the others take their rows from the name the index
    /// holds now.
    pub fn read<R: VolumeReads>(
        &mut self,
        index: &impl SharedIndex,
        reads: &mut R,
        mut cancelled: impl FnMut() -> bool,
    ) -> OpenSizes {
        if self.files.is_empty() {
            return OpenSizes(Vec::new());
        }
        index.read(|i| {
            self.files.retain(|&frn, open| {
                let Some(head) = i.head_of(frn).filter(|_| !i.is_left_out(open.folder)) else {
                    return false;
                };
                open.folder = i.entry(i.entry(head).parent()).frn();
                open.name = writes::key_of(i, head);
                true
            });
        });
        let mut read = Vec::new();
        let mut gone = Vec::new();
        for open in self.files.values() {
            if cancelled() {
                break;
            }
            match reads.stat(open.frn) {
                Ok(Some(stat)) => read.push((*open, stat)),
                Ok(None) => gone.push(open.frn),
                Err(_) => {}
            }
        }
        for frn in gone {
            self.files.remove(&frn);
        }
        let mut changed: Vec<(writes::PendingWrite, FileStat)> = index.read(|i| {
            read.into_iter()
                .filter(|(open, stat)| {
                    i.head_of(open.frn).is_some_and(|head| {
                        let entry = i.entry(head);
                        entry.size() != Some(stat.size) || entry.mtime() != Some(stat.mtime)
                    })
                })
                .collect()
        });
        // `add_sizes` takes each file's writes together.
        changed.sort_by_key(|(open, _)| open.frn);
        OpenSizes(changed)
    }
}

/// The sizes and dates of open files that [`OpenFiles::read`] found to
/// differ from the index, sorted by file ID.
pub struct OpenSizes(Vec<(writes::PendingWrite, FileStat)>);

impl OpenSizes {
    /// Stores the sizes and dates in one short write, adds the bytes the
    /// files grew by to the table of writes, and checks them against `limits`
    /// at `time`, a FILETIME. It counts no write: the journal counts them.
    pub fn add(self, index: &impl SharedIndex, limits: &Watched, time: i64) {
        if self.0.is_empty() {
            return;
        }
        let grown = self.pending(time);
        index.write(|i| {
            i.move_hour(time, limits);
            i.writes_mut().begin_batch();
            // Before `set_stat`, which replaces the sizes before.
            i.add_write_sizes(&grown, &[], |frn| self.size(frn));
            i.check_written(&grown, limits, time);
            self.store_in(i);
        });
    }

    /// Stores the sizes and dates right after a rebuild, and marks each
    /// file's rows "at least": the build read sizes from the MFT, which can
    /// be older or newer than the last read, so the growth between them is
    /// unknown. `limits` and `time` move the hour, as [`Self::add`] does.
    pub fn store(self, index: &impl SharedIndex, limits: &Watched, time: i64) {
        if self.0.is_empty() {
            return;
        }
        let changed = self.pending(time);
        index.write(|i| {
            i.move_hour(time, limits);
            i.writes_mut().mark_at_least(&changed);
            self.store_in(i);
        });
    }

    /// Each file's writes, in the step of `time`.
    fn pending(&self, time: i64) -> Vec<writes::PendingWrite> {
        let step = time.div_euclid(writes::STEP_TICKS);
        let at = |open: &writes::PendingWrite| writes::PendingWrite { step, ..*open };
        self.0.iter().map(|(open, _)| at(open)).collect()
    }

    fn size(&self, frn: Frn) -> Option<u64> {
        let at = self.0.binary_search_by_key(&frn, |(open, _)| open.frn);
        at.ok().map(|at| self.0[at].1.size)
    }

    fn store_in(&self, index: &mut VolumeIndex) {
        for (open, stat) in &self.0 {
            index.set_stat(open.frn, stat.size, stat.mtime);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Batch, FileLink, FileStat, Listed, OpenFiles, VolumeReads, Walk, WalkFailed, prove_names,
        read_unread_links, settle_batch, walk_folders,
    };
    use crate::alarm::Watched;
    use crate::index::volume::{Room, make_room};
    use crate::index::writes::{Writes, Written};
    use crate::index::{IdWidth, NTFS_ROOT_FRN, Pages, VolumeIndex};
    use crate::layout::{LayoutFile, LayoutName};
    use crate::types::Frn;
    use crate::usn::record::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, ParsedUsnRecord, USN_REASON_CLOSE,
        USN_REASON_DATA_EXTEND, USN_REASON_FILE_CREATE, USN_REASON_HARD_LINK_CHANGE,
        USN_REASON_RENAME_NEW_NAME,
    };
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};

    const ROOT: Frn = NTFS_ROOT_FRN;

    fn id(n: u64) -> Frn {
        Frn::ntfs(n, 1)
    }

    fn attributes(is_dir: bool) -> u32 {
        if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            0x20
        }
    }

    fn record(frn: Frn, parent: Frn, name: &str, is_dir: bool, reason: u32) -> ParsedUsnRecord {
        ParsedUsnRecord {
            frn,
            parent_frn: parent,
            reason,
            attributes: attributes(is_dir),
            name: name.as_bytes().to_vec(),
            time: 0,
        }
    }

    fn listed(frn: Frn, folder: Frn, name: &str, is_dir: bool) -> LayoutFile {
        LayoutFile {
            frn,
            attributes: attributes(is_dir),
            size: (!is_dir).then_some(0),
            mtime_ft: Some(0),
            created_ft: None,
            changed_ft: None,
            security: None,
            names: vec![LayoutName {
                parent_frn: folder,
                name: name.as_bytes().to_vec(),
                dos_only: false,
            }],
        }
    }

    fn link(folder: Frn, name: &str) -> FileLink {
        FileLink {
            folder,
            name: name.as_bytes().to_vec(),
        }
    }

    /// An index built from `creates`, each a name under its folder.
    fn index_of(creates: &[(Frn, Frn, &str, bool)]) -> RefCell<VolumeIndex> {
        let mut index = VolumeIndex::new(ROOT);
        for &(frn, parent, name, is_dir) in creates {
            index.insert_enum(&record(frn, parent, name, is_dir, USN_REASON_FILE_CREATE));
        }
        RefCell::new(index)
    }

    /// Applies the Include rules of a drive whose folder `folder` is
    /// unchecked, with the name patterns `names`.
    fn leave_out(index: &RefCell<VolumeIndex>, folder: &str, names: &str) {
        let settings = crate::include::IndexSettings {
            excluded_names: names.into(),
            drives: vec![crate::include::DriveChoice {
                volume: "V".into(),
                name: String::new(),
                indexed: true,
                folders: vec![crate::include::FolderChoice {
                    path: folder.into(),
                    indexed: false,
                }],
            }],
            ..crate::include::IndexSettings::default()
        };
        index
            .borrow_mut()
            .apply_rules(std::sync::Arc::new(settings.rules_for("V")));
    }

    fn paths(index: &RefCell<VolumeIndex>) -> BTreeSet<String> {
        index.borrow().collect_real_paths().into_iter().collect()
    }

    /// A volume whose folders and files answer from maps; anything not in a
    /// map is gone. A folder's descriptor is its file ID's bytes unless
    /// `descriptors` says otherwise.
    #[derive(Default)]
    struct Fake {
        listings: HashMap<Frn, Result<Vec<LayoutFile>, &'static str>>,
        /// A folder whose first listing fails.
        busy: Option<Frn>,
        links: HashMap<Frn, Result<Vec<FileLink>, &'static str>>,
        descriptors: HashMap<Frn, Result<Option<Vec<u8>>, &'static str>>,
        sizes: HashMap<Frn, u64>,
        /// The files that are there and whose size and date cannot be read.
        unreadable: Vec<Frn>,
    }

    fn descriptor(frn: Frn) -> Vec<u8> {
        frn.0.to_le_bytes().to_vec()
    }

    impl VolumeReads for Fake {
        type Error = &'static str;

        fn list_folder(
            &mut self,
            folder: Frn,
            listed: &mut dyn FnMut(Listed),
        ) -> Result<bool, Self::Error> {
            if self.busy.take_if(|busy| *busy == folder).is_some() {
                return Err("the disk is busy");
            }
            match self.listings.get(&folder) {
                None => Ok(false),
                Some(Ok(files)) => {
                    let descriptor = match self.descriptors.get(&folder) {
                        Some(Err(_)) => None,
                        _ => Some(descriptor(folder)),
                    };
                    listed(Listed::Folder {
                        frn: folder,
                        descriptor,
                    });
                    listed(Listed::Page(files.clone()));
                    Ok(true)
                }
                Some(Err(e)) => Err(*e),
            }
        }

        fn folder_descriptor(&mut self, frn: Frn) -> Result<Option<Vec<u8>>, Self::Error> {
            self.descriptors
                .get(&frn)
                .cloned()
                .unwrap_or_else(|| Ok(Some(descriptor(frn))))
        }

        fn stat(&mut self, frn: Frn) -> Result<Option<FileStat>, Self::Error> {
            if self.unreadable.contains(&frn) {
                return Err("the disk does not answer");
            }
            Ok(self.sizes.get(&frn).map(|&size| FileStat {
                size,
                mtime: 0,
                created: 0,
            }))
        }

        fn links(&mut self, frn: Frn) -> Result<Option<Vec<FileLink>>, Self::Error> {
            match self.links.remove(&frn) {
                None => Ok(None),
                Some(links) => links.map(Some),
            }
        }
    }

    fn settle(
        index: &RefCell<VolumeIndex>,
        reads: &mut Fake,
        records: &[ParsedUsnRecord],
        replaying_walk: bool,
    ) -> Result<(), WalkFailed<&'static str>> {
        let batch = Batch {
            replaying_walk,
            ..Batch::of(records)
        };
        settle_batch(index, reads, batch, || false).map(|_| ())
    }

    fn set(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    /// A junction can point outside the volume or at a folder above it, so
    /// entering it would index another volume's files or never end.
    #[test]
    fn a_walk_lists_a_junction_but_does_not_enter_it() {
        let (junction, inside) = (id(100), id(101));
        let mut reads = Fake::default();
        let mut entry = listed(junction, ROOT, "link", true);
        entry.attributes |= FILE_ATTRIBUTE_REPARSE_POINT;
        reads.listings.insert(ROOT, Ok(vec![entry]));
        reads
            .listings
            .insert(junction, Ok(vec![listed(inside, junction, "a.txt", false)]));

        let mut names = Vec::new();
        let walk = walk_folders(
            &mut reads,
            &[ROOT],
            || false,
            |listed| {
                if let Listed::Page(files) = listed {
                    names.extend(files.into_iter().map(|f| f.frn));
                }
            },
        );

        assert_eq!(walk, Walk::Complete(vec![]));
        assert_eq!(names, [junction]);
    }

    /// One folder that cannot be read keeps back only its own names, and a
    /// folder that fails once and then answers is listed. Ending the walk at
    /// the first failure would keep a whole ReFS volume out of the index.
    #[test]
    fn a_walk_goes_on_past_a_folder_that_cannot_be_listed() {
        let (damaged, busy, below, file) = (id(100), id(101), id(102), id(200));
        let mut reads = Fake {
            busy: Some(busy),
            ..Fake::default()
        };
        reads.listings.insert(
            ROOT,
            Ok(vec![
                listed(damaged, ROOT, "damaged", true),
                listed(busy, ROOT, "busy", true),
            ]),
        );
        reads.listings.insert(damaged, Err("the disk is damaged"));
        reads
            .listings
            .insert(busy, Ok(vec![listed(below, busy, "below", true)]));
        reads
            .listings
            .insert(below, Ok(vec![listed(file, below, "a.txt", false)]));

        let mut names = BTreeSet::new();
        let walk = walk_folders(
            &mut reads,
            &[ROOT],
            || false,
            |listed| {
                if let Listed::Page(files) = listed {
                    names.extend(files.into_iter().map(|f| f.frn));
                }
            },
        );

        let failed = WalkFailed {
            folder: damaged,
            error: "the disk is damaged",
        };
        assert_eq!(walk, Walk::Complete(vec![failed]));
        assert_eq!(names, BTreeSet::from([damaged, busy, below, file]));
    }

    /// On ReFS a walk lists `a` and then, before it lists `c`, the file's name
    /// in `c` is renamed to `a\two.txt`. The walk met the file once, as
    /// `a\one.txt`, and the replayed rename moves that one name. Without the
    /// replaying-walk rule `a\one.txt` vanishes until a rescan.
    #[test]
    fn a_link_renamed_during_a_walk_keeps_the_files_other_names() {
        let (a, file) = (id(100), id(200));
        let index = index_of(&[(a, ROOT, "a", true), (file, a, "one.txt", false)]);
        let mut reads = Fake::default();
        reads
            .links
            .insert(file, Ok(vec![link(a, "one.txt"), link(a, "two.txt")]));
        let rename = record(file, a, "two.txt", false, USN_REASON_RENAME_NEW_NAME);

        settle(&index, &mut reads, &[rename], true).expect("settles");

        assert_eq!(paths(&index), set(&["a", r"a\one.txt", r"a\two.txt"]));
    }

    /// A folder renamed in from outside the index holds `s`, and a file whose
    /// links changed now lives in `s`. The link step finds `s` only after the
    /// missed-folder walk has listed it; the other order drops the reconcile
    /// and leaves the file's old name.
    #[test]
    fn a_missed_folder_is_listed_before_its_links_resolve() {
        let (m, s, file) = (id(100), id(101), id(200));
        let index = index_of(&[(file, ROOT, "f.txt", false)]);
        let mut reads = Fake::default();
        reads.listings.insert(m, Ok(vec![listed(s, m, "s", true)]));
        reads
            .listings
            .insert(s, Ok(vec![listed(file, s, "f.txt", false)]));
        reads.links.insert(file, Ok(vec![link(s, "f.txt")]));
        let records = [
            record(m, ROOT, "m", true, USN_REASON_RENAME_NEW_NAME),
            record(file, ROOT, "f.txt", false, USN_REASON_HARD_LINK_CHANGE),
        ];

        settle(&index, &mut reads, &records, false).expect("settles");

        assert_eq!(paths(&index), set(&["m", r"m\s", r"m\s\f.txt"]));
        assert_eq!(index.borrow().unread_link_count(), 0);
    }

    /// A write whose stat finds the size and dates the index holds still
    /// moved the file's date recently changed, and its record left the note
    /// to the stat, so the stat notes the file. Without it, an open `rc:`
    /// search never hears of the change.
    #[test]
    fn a_stat_that_moves_no_value_still_notes_the_file() {
        let file = id(200);
        let index = index_of(&[(file, ROOT, "a.txt", false)]);
        index.borrow_mut().set_stat(file, 5, 0);
        let mut reads = Fake::default();
        reads.sizes.insert(file, 5);
        let mark = index.borrow().change_mark();
        let mut write = record(file, ROOT, "a.txt", false, USN_REASON_DATA_EXTEND);
        // 2022, as a FILETIME.
        write.time = 133_000_000_000_000_000;

        settle(&index, &mut reads, &[write], false).expect("settles");

        let index = index.borrow();
        let (changed, _) = index.changed_since(mark).expect("one change is kept");
        let head = index.head_of(file).expect("the file stays");
        assert_eq!(changed.collect::<Vec<_>>(), [head]);
    }

    /// A folder that moves out of a folder the Include rules left out is
    /// listed, and the walk's names that the rules leave out stay out. A
    /// descriptor read that fails leaves its folder without a descriptor,
    /// also a new subfolder that the settle and the walk both read, and a
    /// folder the rules removed is not counted, so `--status` counts each
    /// hidden folder once and none that the index does not hold.
    #[test]
    fn a_folder_moved_out_of_a_left_out_folder_is_listed_by_the_rules() {
        let (windows, users, old, file, modules, js, new) = (
            id(100),
            id(101),
            id(102),
            id(200),
            id(103),
            id(201),
            id(104),
        );
        let index = index_of(&[
            (windows, ROOT, "Windows", true),
            (users, ROOT, "Users", true),
            (old, windows, "Old", true),
            (file, old, "a.txt", false),
            (modules, old, "node_modules", true),
            (js, modules, "m.js", false),
        ]);
        leave_out(&index, "Windows", "node_modules");
        for folder in [ROOT, users] {
            index
                .borrow_mut()
                .set_folder_descriptor(folder, &descriptor(folder));
        }
        let mut reads = Fake::default();
        reads.listings.insert(
            old,
            Ok(vec![
                listed(file, old, "a.txt", false),
                listed(modules, old, "node_modules", true),
                listed(new, old, "New", true),
            ]),
        );
        reads
            .listings
            .insert(modules, Ok(vec![listed(js, modules, "m.js", false)]));
        reads.listings.insert(new, Ok(vec![]));
        for folder in [old, modules, new] {
            reads.descriptors.insert(folder, Err("access denied"));
        }
        let records = [
            record(old, users, "Old", true, USN_REASON_RENAME_NEW_NAME),
            record(new, old, "New", true, USN_REASON_FILE_CREATE),
        ];

        settle(&index, &mut reads, &records, false).expect("settles");

        assert_eq!(
            paths(&index),
            set(&["Users", r"Users\Old", r"Users\Old\a.txt", r"Users\Old\New"])
        );
        let index = index.borrow();
        assert_eq!(index.stats().placeholders_created, 0);
        assert_eq!(index.unread_folder_count(), 2, "Old and New, once each");
    }

    /// `Data\Old` is unchecked, and no check box names `Data2\Old`, so a
    /// rename of `Data` brings `Old` into the index, as a rebuild would.
    /// Without the walk, its files stay out while the volume reads as whole.
    #[test]
    fn a_folder_renamed_above_an_unchecked_folder_is_listed() {
        let (data, old, file) = (id(100), id(101), id(200));
        let index = index_of(&[
            (data, ROOT, "Data", true),
            (old, data, "Old", true),
            (file, old, "a.txt", false),
        ]);
        leave_out(&index, r"Data\Old", "");
        assert_eq!(paths(&index), set(&["Data"]));
        let mut reads = Fake::default();
        reads
            .listings
            .insert(data, Ok(vec![listed(old, data, "Old", true)]));
        reads
            .listings
            .insert(old, Ok(vec![listed(file, old, "a.txt", false)]));
        let rename = record(data, ROOT, "Data2", true, USN_REASON_RENAME_NEW_NAME);

        settle(&index, &mut reads, &[rename], false).expect("settles");

        assert_eq!(
            paths(&index),
            set(&["Data2", r"Data2\Old", r"Data2\Old\a.txt"])
        );
    }

    /// `keep\a` has a second name in the unchecked folder `out`, which the
    /// index does not hold. A record of that name, renamed inside `out`, is
    /// not about `keep\a`, and taken for it, it removes a file that the rules
    /// keep.
    #[test]
    fn a_left_out_name_renamed_in_a_left_out_place_leaves_the_kept_name() {
        let (keep, out, file) = (id(100), id(101), id(200));
        let index = index_of(&[
            (keep, ROOT, "keep", true),
            (out, ROOT, "out", true),
            (file, keep, "a", false),
        ]);
        leave_out(&index, "out", "");
        let mut reads = Fake::default();
        reads
            .links
            .insert(file, Ok(vec![link(keep, "a"), link(out, "c")]));
        let rename = record(file, out, "c", false, USN_REASON_RENAME_NEW_NAME);

        settle(&index, &mut reads, &[rename], false).expect("settles");

        assert_eq!(paths(&index), set(&["keep", r"keep\a"]));
    }

    /// The left-out name of `keep\a` is renamed to `keep\c`, so the file has
    /// two names that the rules keep. The index holds one name, and the
    /// rename record alone would replace it.
    #[test]
    fn a_left_out_name_renamed_to_a_kept_place_joins_the_kept_name() {
        let (keep, out, file) = (id(100), id(101), id(200));
        let index = index_of(&[
            (keep, ROOT, "keep", true),
            (out, ROOT, "out", true),
            (file, keep, "a", false),
        ]);
        leave_out(&index, "out", "");
        let mut reads = Fake::default();
        reads
            .links
            .insert(file, Ok(vec![link(keep, "a"), link(keep, "c")]));
        let rename = record(file, keep, "c", false, USN_REASON_RENAME_NEW_NAME);

        settle(&index, &mut reads, &[rename], false).expect("settles");

        assert_eq!(paths(&index), set(&["keep", r"keep\a", r"keep\c"]));
    }

    /// A junction that comes into the index with a folder it missed, or as
    /// that folder, writes no reparse change, so its target is read only when
    /// the settle names it. Without it, a path through the junction finds
    /// nothing until the next rebuild.
    #[test]
    fn a_junction_the_index_missed_has_its_target_read() {
        let (folder, below, moved) = (id(100), id(101), id(102));
        let index = index_of(&[]);
        let mut reads = Fake::default();
        let mut entry = listed(below, folder, "link", true);
        entry.attributes |= FILE_ATTRIBUTE_REPARSE_POINT;
        reads.listings.insert(folder, Ok(vec![entry]));
        reads.listings.insert(moved, Ok(vec![]));
        let mut junction = record(moved, ROOT, "moved", true, USN_REASON_RENAME_NEW_NAME);
        junction.attributes |= FILE_ATTRIBUTE_REPARSE_POINT;
        let records = [
            record(folder, ROOT, "folder", true, USN_REASON_RENAME_NEW_NAME),
            junction,
        ];

        let settled =
            settle_batch(&index, &mut reads, Batch::of(&records), || false).expect("settles");

        assert_eq!(settled.link_folders, [below, moved]);
    }

    /// A missed folder that cannot be listed fails the settle, so the tail
    /// rescans. Treated like a gone folder, its contents would be lost for
    /// good, because the journal records no change to them.
    #[test]
    fn a_folder_that_cannot_be_listed_fails_the_settle() {
        let m = id(100);
        let index = index_of(&[]);
        let mut reads = Fake::default();
        reads.listings.insert(m, Err("access denied"));
        let rename = record(m, ROOT, "m", true, USN_REASON_RENAME_NEW_NAME);

        let failed = settle(&index, &mut reads, &[rename], false);

        assert!(matches!(failed, Err(WalkFailed { folder, .. }) if folder == m));
    }

    /// A link read that fails leaves the file's names as they are, and the
    /// next read that succeeds applies the names the file has then. Mapped
    /// to an empty link set, the failure would erase a live file; forgotten,
    /// it would leave the old name until a rescan.
    #[test]
    fn a_link_read_that_fails_keeps_the_names_until_a_later_read() {
        let file = id(200);
        let index = index_of(&[(file, ROOT, "a.txt", false)]);
        let mut reads = Fake::default();
        reads.links.insert(file, Err("sharing violation"));
        let change = record(file, ROOT, "a.txt", false, USN_REASON_HARD_LINK_CHANGE);

        settle(&index, &mut reads, &[change], false).expect("settles");

        assert_eq!(paths(&index), set(&["a.txt"]));
        assert_eq!(index.borrow().unread_link_count(), 1);

        reads.links.insert(file, Ok(vec![link(ROOT, "b.txt")]));
        read_unread_links(&index, &mut reads, 0, || false);

        assert_eq!(paths(&index), set(&["b.txt"]));
        assert_eq!(index.borrow().unread_link_count(), 0);
    }

    /// A file that changed and could not be read must not keep its old date: a
    /// synchronization would take it for unchanged and never copy it.
    #[test]
    fn a_changed_file_that_cannot_be_read_has_no_date() {
        let (locked, gone) = (id(200), id(201));
        let index = index_of(&[(locked, ROOT, "a.txt", false), (gone, ROOT, "b.txt", false)]);
        for file in [locked, gone] {
            index.borrow_mut().set_stat(file, 5, 50);
        }
        let mut reads = Fake {
            unreadable: vec![locked],
            ..Fake::default()
        };
        let written = USN_REASON_DATA_EXTEND | USN_REASON_CLOSE;
        let changes = [
            record(locked, ROOT, "a.txt", false, written),
            record(gone, ROOT, "b.txt", false, written),
        ];

        settle(&index, &mut reads, &changes, false).expect("settles");

        let index = index.borrow();
        let date = |file| {
            let head = index.head_of(file).expect("the file is in the index");
            index.entry(head).mtime()
        };
        assert_eq!((date(locked), date(gone)), (None, Some(50)));
    }

    /// Each doubt about a name withholds the proof while the disk may hold a
    /// name that the index lacks, and no longer: a synchronization that took
    /// such an index as whole would leave files out without a word, and one
    /// that never got a proof would list every drive from the disk.
    #[test]
    fn an_index_proves_its_names_only_when_the_disk_settles_each_doubt() {
        let (folder, file, lacking) = (id(100), id(200), id(300));
        let prove = |index: &RefCell<VolumeIndex>, reads: &mut Fake| {
            prove_names(index, reads, || false).is_some()
        };
        let whole = [(folder, ROOT, "a", true), (file, folder, "a.txt", false)];
        assert!(prove(&index_of(&whole), &mut Fake::default()));

        // The names of a file could not be read, and then can.
        let index = index_of(&whole);
        index.borrow_mut().note_unread_links(&[file]);
        let mut reads = Fake::default();
        reads.links.insert(file, Err("the disk does not answer"));
        assert!(!prove(&index, &mut reads));
        reads.links.insert(file, Ok(vec![link(ROOT, "b.txt")]));
        assert!(prove(&index, &mut reads));
        assert_eq!(paths(&index), set(&["a", "b.txt"]));

        // A file stands in a folder that the index lacks, and then is gone.
        let index = index_of(&[(file, lacking, "a.txt", false)]);
        let mut reads = Fake::default();
        reads.sizes.insert(file, 5);
        assert!(!prove(&index, &mut reads));
        reads.sizes.clear();
        assert!(prove(&index, &mut reads));
    }

    /// The size step adds a write's growth from the size the index held
    /// before it stores the size it read. Added after the store, the growth
    /// of every append would be 0.
    #[test]
    fn a_write_adds_its_growth_from_the_size_the_index_held() {
        let index = index_of(&[(id(10), ROOT, "log.txt", false)]);
        {
            let mut i = index.borrow_mut();
            i.set_stat(id(10), 10 << 20, 0);
            let mut table = Writes::for_entries(0);
            table.keep(i.writes_mut(), 0);
            *i.writes_mut() = table;
        }
        let mut reads = Fake::default();
        reads.sizes.insert(id(10), 12 << 20);
        let append = USN_REASON_DATA_EXTEND | USN_REASON_CLOSE;
        let write = record(id(10), ROOT, "log.txt", false, append);

        settle(&index, &mut reads, &[write], false).expect("nothing to walk");

        let index = index.borrow();
        let values = index
            .writes()
            .of_name(ROOT, b"log.txt")
            .expect("the write counted");
        assert_eq!((values.writes, values.written), (1, 2 << 20));
    }

    /// An index whose `log.txt` held 10 MB and has a table of writes, after
    /// an append to 11 MB with no `CLOSE`, and the list that holds it open.
    fn held_open(reads: &mut Fake) -> (RefCell<VolumeIndex>, OpenFiles) {
        let index = index_of(&[(id(10), ROOT, "log.txt", false)]);
        {
            let mut i = index.borrow_mut();
            i.set_stat(id(10), 10 << 20, 0);
            let mut table = Writes::for_entries(0);
            table.keep(i.writes_mut(), 0);
            *i.writes_mut() = table;
        }
        let mut open = OpenFiles::default();
        let extend = USN_REASON_DATA_EXTEND;
        let append = [record(id(10), ROOT, "log.txt", false, extend)];
        open.note(&Batch::of(&append));
        reads.sizes.insert(id(10), 11 << 20);
        settle(&index, reads, &append, false).expect("nothing to walk");
        (index, open)
    }

    /// Closes `log.txt` at the size `reads` holds, and answers its writes
    /// and its Written.
    fn close(
        index: &RefCell<VolumeIndex>,
        reads: &mut Fake,
        open: &mut OpenFiles,
    ) -> (u32, Written) {
        let closed = USN_REASON_DATA_EXTEND | USN_REASON_CLOSE;
        let records = [record(id(10), ROOT, "log.txt", false, closed)];
        open.note(&Batch::of(&records));
        settle(index, reads, &records, false).expect("nothing to walk");
        let index = index.borrow();
        let values = index
            .writes()
            .of_name(ROOT, b"log.txt")
            .expect("the write counted");
        (values.writes, Written::of(values.written, values.marks))
    }

    /// A program that holds a file open and appends to it writes no record,
    /// and the refresh counts the growth. The file's `CLOSE` record then
    /// finds the size the refresh stored, so the growth counts once; read
    /// from the size before the refresh, it would count twice. The close
    /// takes the file off the list.
    #[test]
    fn a_file_held_open_counts_its_growth_once() {
        let mut reads = Fake::default();
        let (index, mut open) = held_open(&mut reads);

        reads.sizes.insert(id(10), 15 << 20);
        let sizes = open.read(&index, &mut reads, || false);
        sizes.add(&index, &Watched::default(), 0);

        let counted = close(&index, &mut reads, &mut open);
        assert_eq!(counted, (1, Written::Exact(5 << 20)));
        assert!(open.files.is_empty());
    }

    /// A rebuild stores a size from the MFT, here older than the last read.
    /// The read right after it stores the size and marks the file "at
    /// least", so the growth since the last read is neither counted again,
    /// from the older size, nor dropped as if exact.
    #[test]
    fn a_rebuild_neither_counts_again_nor_drops_a_held_files_growth() {
        let mut reads = Fake::default();
        let (index, mut open) = held_open(&mut reads);
        reads.sizes.insert(id(10), 15 << 20);
        let sizes = open.read(&index, &mut reads, || false);
        sizes.add(&index, &Watched::default(), 0);

        index.borrow_mut().set_stat(id(10), 12 << 20, 0);
        reads.sizes.insert(id(10), 16 << 20);
        let sizes = open.read(&index, &mut reads, || false);
        sizes.store(&index, &Watched::default(), 0);

        let counted = close(&index, &mut reads, &mut open);
        assert_eq!(counted, (1, Written::AtLeast(5 << 20)));
    }

    /// After `make_room`, the batch rehashes no hash table under the write
    /// lock. A table that `make_room` leaves out, or a `Room` that counts too
    /// little, would grow it here, and every search would wait for the
    /// rehash. The batch crosses the capacity of each table: 1,700 entries
    /// nearly fill 2,048 buckets, and their 170 folders 256. It holds new
    /// folders and a parent the index lacks (a placeholder). Narrow IDs give
    /// the sparse file-ID map and wide ones the wide map.
    #[test]
    fn a_batch_after_make_room_grows_no_hash_table() {
        for ids in [IdWidth::Narrow, IdWidth::Wide] {
            let mut built = VolumeIndex::with_ids(ROOT, ids, Pages::HEAP);
            for n in 100..1_800 {
                let name = format!("old_{n}");
                let folder = n % 10 == 0;
                built.insert_enum(&record(id(n), ROOT, &name, folder, USN_REASON_FILE_CREATE));
            }
            let index = RefCell::new(built);
            let mut batch: Vec<_> = (2_000..2_400)
                .map(|n| {
                    let name = format!("new_{n}");
                    record(id(n), id(100), &name, n % 4 == 0, USN_REASON_FILE_CREATE)
                })
                .collect();
            let orphan = record(
                id(9_000),
                id(8_000),
                "orphan",
                false,
                USN_REASON_FILE_CREATE,
            );
            batch.push(orphan);
            let capacities = || index.borrow().table_capacities();
            let before = capacities();

            make_room(&index, &Room::of(&batch));
            let made = capacities();
            index.borrow_mut().apply_batch(&Batch::of(&batch));

            assert!(
                made.iter().zip(&before).all(|(made, before)| made > before),
                "{ids:?}: the batch needs room in every table: {before:?} -> {made:?}"
            );
            assert_eq!(capacities(), made, "{ids:?}: a table grew under the lock");
            let i = index.borrow();
            assert!(i.name_chains_match_rebuild());
            assert!(i.child_chains_match_rebuild());
            assert!(i.dir_index_matches_rebuild());
            drop(i);
            assert!(paths(&index).contains(r"old_100\new_2399"));
        }
    }
}
