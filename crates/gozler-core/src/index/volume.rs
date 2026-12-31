//! The per-volume index and the rules that mutate it.
//!
//! [`VolumeIndex`] owns the entry table, name arena, and FRN map, and applies
//! USN ops and FILE_LAYOUT enrichment to them. The invariants it upholds:
//!
//! - Paths are never stored. They are rebuilt on demand by walking parent
//!   links, which makes a directory rename O(1): renaming a directory touches
//!   exactly its own entry, and every descendant's path is correct on the next
//!   reconstruction.
//! - Every op is idempotent. USN reason bits accumulate per open-close window,
//!   so the same logical change reappears; applying a batch twice equals
//!   applying it once.
//! - Orphans are never dropped. An unknown parent becomes a placeholder under
//!   lost+found, filled in when the parent's real record arrives.
//! - Slot reuse can never alias. On NTFS the FRN map is keyed by record
//!   number and every hit is re-checked against the full FRN (sequence
//!   included); on ReFS it is keyed by the whole file ID.
//! - Folder sizes stay exact. From [`VolumeIndex::compute_folder_sizes`] on,
//!   a folder's size slot holds the sum of the known sizes of the files below
//!   it, and its `below` slot how many files and folders are below it, and
//!   every change adds its difference to each folder above it, so neither
//!   costs a walk of the folder's contents.
//! - A folder's descriptor is its own. A slot that a new entry reuses, or
//!   that compaction moves, never carries another folder's descriptor, and a
//!   folder whose permissions changed has none until it is read again, so no
//!   user sees its entries by another folder's rights.

use super::alarms::FileAlarms;
use super::descriptors::{DescriptorTable, Listable, SeenBy};
use super::repeats::RepeatEvents;
use super::settle::{Batch, SharedIndex};
use super::store::{
    Alloc, ChangeMark, ChangeTime, CompactedNames, ComponentBytes, Counts, EntryFlags, EntryTable,
    FrnMap, IdWidth, LinkTargets, MTIME_UNKNOWN, NameId, NamePair, NameRanks, NameStore, Pages,
    SIZE_UNKNOWN, TargetRef, moved, shrink_vec,
};
use super::writes::{PendingWrite, Writes};
use crate::alarm::Watched;
use crate::attributes::{Attributes, PackedAttributes};
use crate::fold::{fold, fold_accents};
use crate::include::VolumeRules;
use crate::layout::LayoutFile;
use crate::links::{FolderLink, ReparseTarget};
use crate::types::{EntryIdx, Frn, NIL};
use crate::usn::record::{
    FILE_ATTRIBUTE_REPARSE_POINT, USN_REASON_CLOSE, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE,
    USN_REASON_RENAME_NEW_NAME,
};
use crate::usn::{ParsedUsnRecord, UsnOp, moves_folder_date, ops_for};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

mod include;
use include::Screen;

/// NTFS reserves MFT record 5 for the volume root directory. The daemon reads
/// each volume's root ID from the volume, and gives this one only to the
/// empty index of a volume not built yet; tests and benches build
/// NTFS-shaped indexes with it.
pub const NTFS_ROOT_FRN: Frn = Frn::ntfs(5, 5);

/// Synthetic name for the lost+found root (never collides: `$` names are NTFS
/// metafiles, and this FRN is unreachable).
const LOST_FOUND_NAME: &[u8] = b"$LostFound";
/// Synthetic name a placeholder carries until its real record fills it in.
const PLACEHOLDER_NAME: &[u8] = b"$Placeholder";
/// FRN for the synthetic lost+found root (record number above any real MFT
/// record; never appears in a USN record).
const LOST_FOUND_FRN: Frn = Frn(u64::MAX as u128);

/// The instance the next index takes ([`VolumeIndex::instance`]).
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);

fn next_instance() -> u64 {
    NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed)
}

/// Maximum parent hops before [`VolumeIndex::path_of`] declares a cycle. Deep
/// but bounded; real NTFS trees are far shallower.
pub(crate) const MAX_PATH_HOPS: usize = 4096;

/// At most this many files wait for [`VolumeIndex::links_to_read`], so a
/// storm of failed reads cannot grow the index.
const MOST_UNREAD_LINKS: usize = 4096;

/// A file whose names keep failing to read waits twice as long after each
/// failure, this many times at most.
const LINK_WAIT_DOUBLINGS: u32 = 6;

/// At most this many files are read again in one round, because the tail
/// reads no journal while it reads them.
const MOST_LINK_READS: usize = 256;

/// A compaction built off the exclusive lock, ready to install.
///
/// Opaque: only [`VolumeIndex::plan_compaction`] makes one and only
/// [`VolumeIndex::apply_compaction`] consumes it, so a plan can never be applied
/// to an index it was not built from.
pub struct CompactPlan(Compaction);

/// A volume's folders and folder links at one moment
/// ([`VolumeIndex::folder_mark`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderMark {
    instance: u64,
    folder_changes: u64,
    path_changes: u64,
}

/// The name storage that [`VolumeIndex::apply_compaction`] replaced. The
/// caller drops it after it releases the lock, so the old buffers are freed
/// while searches keep reading.
pub struct Replaced(#[allow(dead_code)] Compaction);

enum Compaction {
    /// New name arenas, which carry the ranks, merged when they were stale.
    Arenas(Box<CompactedNames>),
    /// Merged ranks over the current arenas.
    Ranks(NameRanks),
}

/// One resolved hard link: the containing directory's entry plus the link
/// name. Passed to [`VolumeIndex::reconcile_links`] by the daemon after it
/// asked the file for its names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    pub parent: EntryIdx,
    /// The link name in WTF-8.
    pub name: Vec<u8>,
}

/// Result of walking parent links to build a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStatus {
    /// A normal path rooted at the volume root.
    Ok,
    /// The chain terminates in lost+found (an unresolved orphan).
    InLostFound,
    /// The hop cap was hit: a loop in the parent links, which a journal replay
    /// can close until its later records open it again, or a real folder tree
    /// deeper than the cap, which a rescan rebuilds the same way. The entry has
    /// no trustworthy path.
    CycleDetected,
    /// The entry was removed from the index. Only an entry index held across
    /// index changes can name one.
    Removed,
}

/// A non-fatal irregularity observed during apply, counted for diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Anomaly {
    /// A delete arrived for an FRN not in the index.
    DeleteOfUnknown { frn: Frn },
}

/// Running counters for observability, surfaced per volume in `Status`.
///
/// These are the only outward sign that the index and the volume have drifted:
/// individually they are normal on a busy volume, but a number that climbs
/// steadily is the signal that something is wrong.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexStats {
    /// Placeholders made since the index was made. A build makes one for
    /// each entry it reads before that entry's folder, and the folder's
    /// record fills it, so this counts far more than drift;
    /// [`VolumeIndex::orphan_count`] tells what is still missing.
    pub placeholders_created: u64,
    pub delete_of_unknown: u64,
    pub stale_slots: u64,
    /// Files whose names could not be read while the most files already
    /// waited to be read again ([`VolumeIndex::note_unread_links`]), so the
    /// index never reads them again and their names may be stale until the
    /// next rescan.
    pub link_reconciles_dropped: u64,
}

/// Where one volume index's heap bytes live, component by component.
/// `used` is live data; `allocated` includes capacity slack. The breakdown
/// lets a memory change be judged against one component instead of a single
/// opaque process number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexMemory {
    /// Struct-of-arrays entry columns (frn/parent/name/flags/size/below/
    /// mtime/attributes/links).
    pub entries: ComponentBytes,
    /// Original-case name bytes.
    pub arena_raw: ComponentBytes,
    /// Case-folded name bytes (the query haystack).
    pub arena_folded: ComponentBytes,
    /// FRN → entry map.
    pub frn_map: ComponentBytes,
    /// Per-unique-name tables (pairs, refcounts, chain heads, intern table).
    pub name_tables: ComponentBytes,
    /// The `(parent, folded name) → dir` scope index (bucket estimate + exact
    /// key-heap bytes).
    pub dir_children: ComponentBytes,
    /// Each distinct folder descriptor's bytes and their lookup table.
    pub descriptors: ComponentBytes,
    /// The table of writes of the last hour, allocated at its full size.
    pub writes: ComponentBytes,
    /// The list of folders copied into themselves and its test's buffers.
    pub repeats: ComponentBytes,
    /// "dense" / "sparse" / "wide" (which `FrnMap` backing is in use).
    pub frn_map_kind: &'static str,
}

impl IndexMemory {
    pub fn total(&self) -> ComponentBytes {
        self.entries
            + self.arena_raw
            + self.arena_folded
            + self.frn_map
            + self.name_tables
            + self.dir_children
            + self.descriptors
            + self.writes
            + self.repeats
    }
}

/// Side effects a batch produced that the daemon must service out of band.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// FRNs whose size/mtime changed and need an external stat, which
    /// [`settle_batch`](crate::index::settle::settle_batch) reads.
    pub needs_stat: Vec<Frn>,
    /// FRNs whose hard links changed and need an external link-set walk, each
    /// once.
    ///
    /// [`settle_batch`](crate::index::settle::settle_batch) reads each FRN's
    /// real link set from the volume and applies it through
    /// [`VolumeIndex::reconcile_links`]. A walk that cannot complete is
    /// read again later ([`VolumeIndex::note_unread_links`]).
    pub needs_link_reconcile: Vec<Frn>,
    /// Folders whose contents the index may lack, each once: one that it did
    /// not hold until a rename brought it in, and one that a rename took away
    /// from the check boxes saved below it, so that the Include rules now
    /// keep what they left out there.
    ///
    /// A folder walk lists one folder at a time, so a folder moved during the
    /// walk from a part not yet listed into one already listed is never
    /// listed, and the journal records no change to its contents.
    /// [`settle_batch`](crate::index::settle::settle_batch) walks each of
    /// these folders and inserts what it lists with
    /// [`VolumeIndex::insert_listed`].
    pub needs_walk: Vec<Frn>,
    /// Folders whose descriptor must be read, each once: a folder whose
    /// permissions changed, and one that has no descriptor yet, such as a new
    /// folder or one whose last read failed.
    /// [`settle_batch`](crate::index::settle::settle_batch) reads each and
    /// applies it with [`VolumeIndex::set_folder_descriptor`].
    pub needs_descriptor: Vec<Frn>,
    /// Irregularities worth logging.
    pub anomalies: Vec<Anomaly>,
    /// The name arenas are dirty enough to be worth compacting, or the name
    /// ranks stale enough to merge. The caller should
    /// [`VolumeIndex::plan_compaction`] off the write lock and then
    /// [`VolumeIndex::apply_compaction`].
    pub wants_compact: bool,
    /// The writes of the batch whose bytes the size step adds
    /// (`Writes::add_sizes`), in the order of their records.
    pub writes: Vec<PendingWrite>,
}

/// What a journal batch or a folder walk can add to the index, counted from
/// its records before any lock is taken, for [`make_room`].
#[derive(Debug, Default)]
pub struct Room {
    /// Each record that creates or renames can add its entry and a
    /// placeholder for its folder.
    entries: usize,
    names: usize,
    folders: usize,
}

impl Room {
    /// The room `records` can need. A record that neither creates nor
    /// renames adds no entry and no name, and a delete removes one.
    pub fn of(records: &[ParsedUsnRecord]) -> Room {
        let mut room = Room::default();
        for rec in records {
            let adds = rec.reason & (USN_REASON_FILE_CREATE | USN_REASON_RENAME_NEW_NAME) != 0;
            if adds && rec.reason & USN_REASON_FILE_DELETE == 0 {
                room.add(rec.is_dir());
            }
        }
        room
    }

    /// The room that inserting the listed `files` can need
    /// ([`VolumeIndex::insert_listed`]).
    pub fn of_listed<'a>(files: impl IntoIterator<Item = &'a LayoutFile>) -> Room {
        let mut room = Room::default();
        for file in files {
            if !file.names.is_empty() {
                room.add(file.is_dir());
            }
        }
        room
    }

    /// Counts one name, of a folder when `is_dir`.
    fn add(&mut self, is_dir: bool) {
        if self.entries == 0 {
            // The one name every placeholder shares.
            self.names += 1;
        }
        self.entries += 2;
        self.names += 1;
        self.folders += usize::from(is_dir);
    }
}

/// Grows each hash table of `index` that lacks the room `room` counts, one
/// at a time through [`SharedIndex::replace`]: a hash table grows by a rehash
/// into a new table, which is built while searches keep reading, and only
/// its swap holds the exclusive lock. The batch applied next then finds the
/// room. What `room` did not count, and every column, the batch grows under
/// the lock, where a column of gozlerd's [`Pages`] grows in place.
pub fn make_room(index: &impl SharedIndex, room: &Room) {
    if room.entries == 0 {
        return;
    }
    index.replace(
        |i| i.names.grown_intern_table(room.names),
        |i, grown| i.names.install_intern_table(grown),
    );
    index.replace(
        |i| i.by_frn.grown(room.entries, &i.entries),
        |i, grown| std::mem::replace(&mut i.by_frn, grown),
    );
    index.replace(
        |i| i.grown_scope_index(room.folders),
        |i, grown| std::mem::replace(&mut i.dir_children, grown),
    );
}

/// The chain-head entry for `frn` in `entries`, if present and not stale;
/// a function of the two fields, so a caller can read them while it changes
/// another field of the index.
fn head_in(by_frn: &FrnMap, entries: &EntryTable, frn: Frn) -> Option<EntryIdx> {
    let head = by_frn.get(frn, entries)?;
    (entries.frn(head) == frn).then_some(head)
}

/// The hash the scope index ([`VolumeIndex::child_dir`]) files a folder
/// under: of its parent and its folded name.
fn dir_hash(parent: EntryIdx, folded: &[u8]) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    parent.hash(&mut h);
    folded.hash(&mut h);
    h.finish()
}

/// [`dir_hash`] of folder `idx` as `entries` and `names` hold it now; a
/// function of the two fields, so the scope index can rehash while it is
/// changed.
fn dir_hash_of(entries: &EntryTable, names: &NameStore, idx: EntryIdx) -> u64 {
    dir_hash(
        entries.parent(idx),
        names.folded_bytes_of(entries.name_id(idx)),
    )
}

/// An index with its list of folders copied into themselves taken out, so a
/// check reads the index while it changes the list. Dropping it puts the
/// list back, also when a check panics, so the placeholder, which keeps no
/// event, never stays in the index.
struct RepeatsOut<'a> {
    index: &'a mut VolumeIndex,
    repeats: RepeatEvents,
}

impl<'a> RepeatsOut<'a> {
    /// Takes the list out of `index`; the placeholder allocates nothing
    /// under the write lock.
    fn take(index: &'a mut VolumeIndex) -> Self {
        let repeats = std::mem::replace(&mut index.repeats, RepeatEvents::PLACEHOLDER);
        RepeatsOut { index, repeats }
    }
}

impl Drop for RepeatsOut<'_> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.index.repeats, &mut self.repeats);
    }
}

/// Whether the index keeps a size for each folder yet, and whether that
/// size can be short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FolderSizes {
    /// The size and date pass has not ended, so every folder's size is
    /// unknown, as its files' sizes are.
    Unknown,
    /// Each folder's size slot holds the sum of the known sizes of the files
    /// below it, and its `below` slot how many files and folders are below
    /// it, and every change keeps both exact.
    Kept,
    /// As `Kept`, but the pass stopped before it read every file's size, so
    /// a folder's size is at least the sum it holds.
    AtLeast,
}

/// What an entry, or a folder's contents, adds to each folder above it: the
/// known sizes of files, and files and folders. The sums wrap instead of
/// failing, so each change reverses exactly and never panics; only a corrupt
/// size can bring a size near 2^64.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Contents {
    pub(crate) size: u64,
    pub(crate) counts: Counts,
}

impl Contents {
    fn plus(self, other: Contents) -> Contents {
        Contents {
            size: self.size.wrapping_add(other.size),
            counts: Counts {
                files: self.counts.files.wrapping_add(other.counts.files),
                folders: self.counts.folders.wrapping_add(other.counts.folders),
            },
        }
    }

    /// What takes `self` away again when added.
    fn negated(self) -> Contents {
        Contents {
            size: self.size.wrapping_neg(),
            counts: Counts {
                files: self.counts.files.wrapping_neg(),
                folders: self.counts.folders.wrapping_neg(),
            },
        }
    }
}

enum UpsertResult {
    Ok,
    /// The FRN has multiple links; a rename cannot be localized from the NEW
    /// record alone, so the daemon must reconcile the file's links.
    NeedsReconcile,
}

/// One indexed volume.
pub struct VolumeIndex {
    /// Where every buffer below takes its memory, but the small tables from
    /// `include` on.
    pages: Pages,
    entries: EntryTable,
    names: NameStore,
    by_frn: FrnMap,
    root: EntryIdx,
    lost_found: EntryIdx,
    /// Which index this is, among every index of the process; see
    /// [`Self::instance`].
    instance: u64,
    generation: u64,
    stats: IndexStats,
    /// Set by [`Self::compute_folder_sizes`].
    folder_sizes: FolderSizes,
    /// Entries structurally mutated since the last [`Self::take_write_count`].
    #[cfg(test)]
    dirty: u64,
    /// Persistent `(parent entry, folded name) → entry` index over real
    /// DIRECTORIES only, maintained on every mutation. Turns `-path` scope
    /// resolution into an O(depth) walk instead of an O(all-entries) scan.
    /// It stores only each folder's entry, filed under [`dir_hash`] of the
    /// folder's parent and folded name, which it reads from the columns, as
    /// `NameStore::by_bytes` stores only name ids: insert, remove and every
    /// rehash read the same fields, so an entry's fields change only while
    /// it is out of the table. Lookups verify the candidate's parent and
    /// folded name, so a hash collision can never resolve a scope to the
    /// wrong directory. Placeholders and root/lost+found are excluded (they
    /// are never a scope component).
    dir_children: hashbrown::HashTable<EntryIdx, Alloc>,
    /// The entries whose move closed a loop of parent links, until
    /// [`Self::prune_cycle_closers`] finds the loop gone. Empty on a healthy
    /// index.
    cycle_closers: Vec<EntryIdx>,
    /// The Include rules the index was cut down to, which every journal
    /// batch is checked against; `None` while they keep every entry.
    include: Option<Arc<VolumeRules>>,
    /// The file IDs of the folders the rules left out, so a journal record
    /// inside one is dropped.
    left_out: FxHashSet<Frn>,
    /// The bytes behind every folder's [`DescriptorId`](super::DescriptorId).
    descriptors: DescriptorTable,
    /// Where each folder link on the volume leads, by its file ID, as gozlerd
    /// read it from the disk ([`crate::links`]).
    folder_links: LinkTargets,
    /// The files whose names could not be read, each with how many reads
    /// failed, so [`Self::links_to_read`] reads them again less often. A
    /// rebuild reads every name, so it starts without them.
    unread_links: FxHashMap<Frn, u8>,
    /// How many times a folder came or went, or a folder link was set or
    /// removed. With the folder renames and moves that the entries count, it
    /// makes [`Self::folder_mark`].
    folder_changes: u64,
    /// The folder trees copied into themselves that journal batches found.
    /// A rebuild moves them into the new index.
    repeats: RepeatEvents,
    /// The writes of the last hour, which journal batches count. A rebuild
    /// moves them into the new index.
    writes: Writes,
    /// The wear alarm's limits that files and folders crossed, which the
    /// checks of journal batches find in [`Self::writes`]. A rebuild moves
    /// them into the new index.
    alarms: FileAlarms,
}

impl VolumeIndex {
    /// [`Self::with_ids`] with the width of `root`, on the heap, for a caller
    /// with no filesystem to go by, such as a test or a bench.
    pub fn new(root: Frn) -> Self {
        let ids = if root.is_wide() {
            IdWidth::Wide
        } else {
            IdWidth::Narrow
        };
        Self::with_ids(root, ids, Pages::HEAP)
    }

    /// Builds an empty index of a volume whose file IDs are `ids` wide, with
    /// the volume's root folder, whose file ID is `root`, and a lost+found
    /// root, in `pages`. Narrow IDs take 8 bytes each and an FRN map keyed
    /// by record number, which starts sparse and which
    /// [`Self::reserve_records`] or [`Self::optimize_storage`] makes dense;
    /// wide IDs take 16 bytes and a map keyed by the whole ID.
    pub fn with_ids(root: Frn, ids: IdWidth, pages: Pages) -> Self {
        let mut entries = EntryTable::new(ids, pages);
        let mut names = NameStore::new(pages);
        let mut by_frn = FrnMap::new(ids, pages);

        let root_name = names.intern(b"");
        let root_idx = entries.alloc(
            root,
            NIL,
            root_name,
            EntryFlags::DIR,
            SIZE_UNKNOWN,
            MTIME_UNKNOWN,
            PackedAttributes::default(),
            NIL,
        );
        by_frn.set(root, root_idx, &entries);

        // Lost+found: synthetic, not in the FRN map (never a USN target).
        let lf_name = names.intern(LOST_FOUND_NAME);
        let lost_found = entries.alloc(
            LOST_FOUND_FRN,
            NIL,
            lf_name,
            EntryFlags::DIR,
            SIZE_UNKNOWN,
            MTIME_UNKNOWN,
            PackedAttributes::default(),
            NIL,
        );

        let mut this = Self {
            pages,
            entries,
            names,
            by_frn,
            root: root_idx,
            lost_found,
            instance: next_instance(),
            generation: 0,
            stats: IndexStats::default(),
            folder_sizes: FolderSizes::Unknown,
            #[cfg(test)]
            dirty: 0,
            dir_children: pages.table(),
            cycle_closers: Vec::new(),
            include: None,
            left_out: FxHashSet::default(),
            descriptors: DescriptorTable::new(pages),
            folder_links: LinkTargets::new(pages),
            unread_links: FxHashMap::default(),
            folder_changes: 0,
            repeats: RepeatEvents::allocate(),
            writes: Writes::none(),
            alarms: FileAlarms::allocate(),
        };
        this.link_same_name(root_idx, root_name);
        this.link_same_name(lost_found, lf_name);
        this
    }

    /// Whether an entry could have no full path because no walk up from it
    /// reaches the root: something sits under lost+found (a placeholder for
    /// a parent whose record has not arrived, or a child of a removed
    /// folder), or a move closed a loop of folders that no record has broken
    /// yet.
    ///
    /// False means every entry's walk ends at the root, but an entry whose
    /// walk is longer than `MAX_PATH_HOPS` still has no full path. On such
    /// an index the query engine skips its test of whether an entry is an
    /// orphan, and a search with nothing to test of each entry keeps the
    /// entries without visiting them; so such an entry counts in a search's
    /// total and is left out only when its page is read.
    pub fn has_orphans(&self) -> bool {
        self.entries.first_child(self.lost_found) != NIL || !self.cycle_closers.is_empty()
    }

    /// How many entries have no full path because a folder above them is
    /// not in the index or is in a loop: the entries below lost+found, less
    /// the placeholders that stand in for those folders, and the entries in
    /// or below a loop of folders. A search leaves them out.
    pub fn orphan_count(&self) -> usize {
        if !self.has_orphans() {
            return 0;
        }
        self.orphans()
            .filter(|&idx| !self.is_synthetic(idx))
            .count()
    }

    pub fn root(&self) -> EntryIdx {
        self.root
    }

    /// A number that no other index of the process has had, and that changes
    /// when the entries get new indexes or the descriptors get new IDs. While
    /// it stays the same, an entry index names the same slot, though the slot
    /// may have died or been reused since, and a [`DescriptorId`] names the
    /// same bytes.
    ///
    /// [`DescriptorId`]: super::DescriptorId
    pub fn instance(&self) -> u64 {
        self.instance
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn stats(&self) -> &IndexStats {
        &self.stats
    }

    /// Live entry count (includes root + lost+found).
    pub fn len(&self) -> usize {
        self.entries.live()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many slots the entries take, live and free: every entry index is
    /// below it.
    pub(crate) fn slot_count(&self) -> usize {
        self.entries.capacity()
    }

    /// Entries structurally mutated since the previous call. The
    /// directory-rename test asserts this is exactly 1.
    #[cfg(test)]
    pub fn take_write_count(&mut self) -> u64 {
        core::mem::take(&mut self.dirty)
    }

    // -- bootstrap ingestion ---------------------------------------------

    /// Ingests one `FSCTL_ENUM_USN_DATA` record (bootstrap): the file exists
    /// with this name/parent and these attributes. Idempotent.
    pub fn insert_enum(&mut self, rec: &ParsedUsnRecord) {
        self.upsert_link(rec.frn, rec.parent_frn, &rec.name, rec.is_dir());
        self.set_attributes(rec.frn, rec.attributes);
    }

    /// Applies FILE_LAYOUT enrichment to an entry the index holds: sets
    /// size/mtime and attributes and adds the hard-link names it lacks
    /// (dropping 8.3 DOS-only aliases). A file that gave no usable name has
    /// no entry and is left out.
    fn enrich(&mut self, file: &LayoutFile) {
        if self.head_of(file.frn).is_none() {
            return;
        }
        // Enrichment is ADD-ONLY: it never tombstones or replaces an existing
        // entry. This is critical: the entry may be a directory that already
        // has children pointing at its EntryIdx, and tombstone + realloc here
        // would orphan those children under a reused slot.
        //
        // Add hard-link names ENUM did not report (files only: a directory
        // has exactly one link and its name is authoritative from ENUM/the
        // journal, so we never touch it here).
        if !file.is_dir() {
            for n in file.names.iter().filter(|n| !n.dos_only) {
                let parent_idx = self.resolve_or_placeholder_parent(n.parent_frn);
                if !self.chain_has_link(file.frn, parent_idx, &n.name) {
                    self.add_link(file.frn, parent_idx, &n.name);
                }
            }
        }

        if let Some(head) = self.head_of(file.frn) {
            self.set_chain_stat(head, file.size, file.mtime_ft, file.created_ft);
            if let Some(changed) = file.changed_ft {
                self.set_chain_change_time(head, changed, false);
            }
        }
        self.set_attributes(file.frn, file.attributes);
    }

    /// Ingests one FILE_LAYOUT record, the bootstrap's first and usually only
    /// pass: its first name stands in for the ENUM record, which also fills a
    /// folder that an earlier child left as a placeholder, then
    /// `enrich` adds the other hard-link names, the size and the date.
    /// An ENUM record ingested later for the same file rewrites a single-name
    /// entry in place and leaves a hard-link chain as it is. The root folder's
    /// own record names itself as its parent, unlike any ENUM record; it only
    /// enriches the root that [`Self::new`] made, because taking its name and
    /// parent would make the root its own parent and leave no entry a path.
    pub fn insert_layout(&mut self, file: &LayoutFile) {
        let is_dir = file.is_dir();
        let first_name = file.names.iter().find(|n| !n.dos_only);
        if let Some(name) = first_name.filter(|n| n.parent_frn != file.frn) {
            self.upsert_link(file.frn, name.parent_frn, &name.name, is_dir);
        }
        self.enrich(file);
    }

    /// Ingests one name a folder walk listed: `file` has that single name.
    ///
    /// A walk is not a snapshot, so it can meet an entry again. A file met in
    /// a second folder is a hard link or moved during the walk, so its name
    /// is added beside the others, and the link reconcile of its replayed
    /// rename record leaves only its real names (see
    /// [`Batch::replaying_walk`](crate::index::settle::Batch::replaying_walk)).
    /// A folder met again moved during the walk, and its replayed rename
    /// record moves it. So a known entry is only enriched, never renamed. An entry the index holds as a
    /// placeholder takes the listed name and folder, because its own record
    /// never reached the index.
    pub fn insert_listed(&mut self, file: &LayoutFile) {
        if self.lacks(file.frn)
            && let Some(name) = file.names.first()
        {
            self.upsert_link(file.frn, name.parent_frn, &name.name, file.is_dir());
        }
        self.enrich(file);
    }

    // -- live apply -------------------------------------------------------

    /// Applies a batch of journal records, returning the side effects the
    /// daemon must service. Bumps the generation once and reports through
    /// [`ApplyOutcome::wants_compact`] whether the arenas need compacting or
    /// the name ranks need a merge. Unless the batch replays a build, each
    /// folder it creates is checked for a copy into itself
    /// ([`Self::repeats`]). Each record that the Include rules keep is
    /// counted in [`Self::writes`], and [`ApplyOutcome::writes`] holds what
    /// the size step adds to it.
    pub fn apply_batch(&mut self, batch: &Batch<'_>) -> ApplyOutcome {
        let mut outcome = ApplyOutcome::default();
        if self.writes.is_kept() {
            // Most records of a batch count a write, so it never grows.
            outcome.writes.reserve(batch.records.len());
        }
        let mut screening = self.include.clone().map(include::Screening::new);
        self.writes.begin_batch();
        for (at, rec) in batch.records.iter().enumerate() {
            let frn = rec.frn;
            let mut ops = ops_for(rec);
            let mut security_changed = false;
            // Reason bits accumulate while a handle stays open, so every later
            // record of a created file carries FILE_CREATE too. A folder takes
            // a record's time only when the record really adds, removes or
            // moves a name in it, which the file's names before and after the
            // record tell.
            let names = moves_folder_date(rec);
            let before = if names {
                self.places(self.head_of(frn))
            } else {
                SmallVec::new()
            };
            // Also for a name the Include rules leave out: its folder's date
            // moved all the same.
            if names {
                outcome.needs_stat.push(rec.parent_frn);
            }
            let screen = match &mut screening {
                Some(screening) => self.screen(screening, rec),
                None => Screen::Apply,
            };
            match screen {
                Screen::Apply => {}
                Screen::Drop => {
                    if names {
                        self.touch_folders(&before, self.head_of(frn), rec.time);
                    }
                    continue;
                }
                Screen::Relink => {
                    // The link reconcile judges each name by the stored
                    // attributes, so they must be the record's.
                    if let Some(head) = self.head_of(frn) {
                        self.set_chain_attributes(head, rec.attributes);
                        self.set_chain_change_time(head, rec.time, false);
                    }
                    outcome.needs_link_reconcile.push(frn);
                    continue;
                }
                Screen::Missed => ops.insert(0, UsnOp::Upsert),
            }
            self.writes
                .count(rec, batch.name_keys[at], &mut outcome.writes);
            let mark = self.entries.change_mark();
            let stats = ops.contains(&UsnOp::StatDirty);
            for op in ops {
                match op {
                    UsnOp::Upsert => {
                        // A rename of an entry the index lacks: the build
                        // missed it, so its size, its date and, for a folder,
                        // its contents are missing too. Reason bits
                        // accumulate while a handle stays open, so the rename
                        // of an entry created before the build can carry
                        // FILE_CREATE too; only the rename bit tells. An
                        // entry the Include rules left out is missed in the
                        // same way when it comes back.
                        let missed = (rec.reason & USN_REASON_RENAME_NEW_NAME != 0
                            || screen == Screen::Missed)
                            && self.lacks(frn);
                        let choices = match &mut screening {
                            Some(screening) if rec.is_dir() => self.choices_below(screening, frn),
                            _ => None,
                        };
                        if let UpsertResult::NeedsReconcile =
                            self.upsert_link(frn, rec.parent_frn, &rec.name, rec.is_dir())
                        {
                            outcome.needs_link_reconcile.push(frn);
                        }
                        if missed {
                            outcome.needs_stat.push(frn);
                            if rec.is_dir() {
                                outcome.needs_walk.push(frn);
                            }
                        } else if rec.is_dir()
                            && let Some(screening) = &mut screening
                        {
                            // A folder that moved brings what is below it to
                            // a place the rules may decide differently.
                            self.recheck_below(screening, frn);
                            // The check boxes saved below the old place no
                            // longer apply, so the rules can keep what they
                            // left out there, which only a listing finds.
                            if choices.is_some() && self.choices_below(screening, frn) != choices {
                                outcome.needs_walk.push(frn);
                            }
                        }
                        // Only the open that created the folder has
                        // FILE_CREATE, and it writes one CLOSE record, so
                        // this counts each create once, whatever bits the
                        // tool added on the same handle.
                        let created = USN_REASON_FILE_CREATE | USN_REASON_CLOSE;
                        if batch.detects_repeats
                            && rec.is_dir()
                            && rec.reason & created == created
                            && let Some(folder) = self.head_of(frn)
                        {
                            let mut out = RepeatsOut::take(self);
                            out.repeats.check(out.index, folder, rec.time);
                        }
                    }
                    UsnOp::Delete => {
                        if !self.delete_frn(frn) {
                            self.stats.delete_of_unknown += 1;
                            outcome.anomalies.push(Anomaly::DeleteOfUnknown { frn });
                        }
                    }
                    UsnOp::LinkDirty => outcome.needs_link_reconcile.push(frn),
                    UsnOp::StatDirty => outcome.needs_stat.push(frn),
                    UsnOp::SecurityDirty => security_changed = true,
                }
            }
            // Every record carries the file's attributes as of the record, so
            // the last record of a batch leaves the current ones, whatever its
            // reason bits: an attribute change, a compression or encryption
            // change and a reparse point change each write one. They are set
            // before the descriptor test, which reads them: a ReFS junction
            // whose reparse point is removed becomes a folder to read.
            let head = self.head_of(frn);
            if names {
                self.touch_folders(&before, head, rec.time);
            }
            if let Some(head) = head {
                self.set_chain_attributes(head, rec.attributes);
                // A kept search learns of the change from the note the record
                // already made, or from the one the stat it asks for makes,
                // also when no value moved (`settle::settle_batch`). Only a
                // change with neither, such as new permissions, needs a note
                // of its own.
                let note = !stats && self.entries.change_mark() == mark;
                self.set_chain_change_time(head, rec.time, note);
            }
            if let Some(head) = head
                && (security_changed || self.entries.descriptor(head).is_none())
            {
                // Until the new descriptor is read, the folder's entries are
                // hidden; the old one would show a user who lost the right
                // to list it the names added after the change. A folder whose
                // descriptor is not read keeps none, so it stays hidden.
                self.entries.set_descriptor(head, None);
                if self.reads_descriptor(head) {
                    outcome.needs_descriptor.push(frn);
                }
            }
        }
        self.writes.add_writes(&outcome.writes);
        // Once a batch, before its checks: the size step only adds bytes,
        // so nothing it checks falls under a limit.
        self.alarms.rearm(&self.writes, &batch.limits);
        if !batch.limits.file_writes.is_off() {
            let limits = &batch.limits.file_writes;
            (self.alarms).check_writes(&self.writes, &outcome.writes, limits, batch.time());
        }
        // Reason bits accumulate, so one change reaches a batch in several
        // records, and each FRN reported costs the daemon a link walk.
        outcome.needs_link_reconcile.sort_unstable();
        outcome.needs_link_reconcile.dedup();
        outcome.needs_walk.sort_unstable();
        outcome.needs_walk.dedup();
        outcome.needs_descriptor.sort_unstable();
        outcome.needs_descriptor.dedup();
        // A stat of an entry the batch removed is a blocking open for
        // nothing, and deleting a tree would ask for one per folder in it.
        outcome
            .needs_stat
            .retain(|&frn| self.head_of(frn).is_some());
        self.prune_cycle_closers();
        self.generation += 1;
        // Compaction is NOT performed here: it is reported so the caller can do
        // the expensive part off the write lock, where it would block queries.
        outcome.wants_compact = self.names.should_compact() || self.names.ranks_stale();
        outcome
    }

    /// The folder trees copied into themselves that journal batches found.
    pub fn repeats(&self) -> &RepeatEvents {
        &self.repeats
    }

    /// The list of [`Self::repeats`], to give it the service's counter, or
    /// to move it into a rebuilt index.
    pub fn repeats_mut(&mut self) -> &mut RepeatEvents {
        &mut self.repeats
    }

    /// The writes of the last hour that journal batches counted.
    pub fn writes(&self) -> &Writes {
        &self.writes
    }

    /// The table of [`Self::writes`], to install it when a build ends and
    /// to mark a batch's writes "at least".
    pub fn writes_mut(&mut self) -> &mut Writes {
        &mut self.writes
    }

    /// Moves the hour of [`Self::writes`] to end in the step of `time`, a
    /// FILETIME, while the journal is quiet, and lets each file and folder
    /// that the move took under the limits of `limits` it crossed warn
    /// again.
    pub fn move_hour(&mut self, time: i64, limits: &Watched) {
        self.writes.move_to(time);
        self.alarms.rearm(&self.writes, limits);
    }

    /// The wear alarm's limits that files and folders crossed.
    pub fn alarms(&self) -> &FileAlarms {
        &self.alarms
    }

    /// The list of [`Self::alarms`], to give it the service's counter, or
    /// to move it into a rebuilt index.
    pub fn alarms_mut(&mut self) -> &mut FileAlarms {
        &mut self.alarms
    }

    /// Adds the bytes of `writes` to [`Self::writes`], from the size each
    /// file has in the index, before the caller stores the size it
    /// `read`. A file in `walked`, sorted, has no size before: a walk of its
    /// folder stored the size it has now, so its bytes are unknown.
    /// [`Self::check_written`] then checks the rows against the limits.
    pub fn add_write_sizes(
        &mut self,
        writes: &[PendingWrite],
        walked: &[Frn],
        read: impl Fn(Frn) -> Option<u64>,
    ) {
        let (by_frn, entries) = (&self.by_frn, &self.entries);
        self.writes.add_sizes(writes, |frn| {
            let before = head_in(by_frn, entries, frn)
                .filter(|_| walked.binary_search(&frn).is_err())
                .map(|head| entries.size(head))
                .filter(|&size| size != SIZE_UNKNOWN);
            (before, read(frn))
        });
    }

    /// Checks the rows that [`Self::add_write_sizes`] added the bytes of
    /// `writes` to against `limits`, at `time`, a FILETIME.
    pub fn check_written(&mut self, writes: &[PendingWrite], limits: &Watched, time: i64) {
        self.alarms
            .check_written(&self.writes, writes, limits, time);
    }

    /// Notes that the names of `files` could not be read, so
    /// [`Self::links_to_read`] returns them until a read succeeds
    /// ([`Self::reconcile_links`]) or finds the file gone
    /// ([`Self::forget_unread_links`]). Once `MOST_UNREAD_LINKS` files wait,
    /// the files already at the longest wait give up their places, so files
    /// that never read cannot keep out those a retry would fix. A file given
    /// up, or turned away while no file is at the longest wait, is counted in
    /// `IndexStats::link_reconciles_dropped`.
    pub fn note_unread_links(&mut self, files: &[Frn]) {
        // One pass at most for each call, so a storm of failures while the
        // list is full costs one pass, not one for each file.
        let mut made_room = false;
        for &frn in files {
            if let Some(failures) = self.unread_links.get_mut(&frn) {
                *failures = failures.saturating_add(1);
                continue;
            }
            if self.unread_links.len() >= MOST_UNREAD_LINKS && !made_room {
                made_room = true;
                let before = self.unread_links.len();
                self.unread_links
                    .retain(|_, &mut failures| u32::from(failures) <= LINK_WAIT_DOUBLINGS);
                self.stats.link_reconciles_dropped += (before - self.unread_links.len()) as u64;
            }
            if self.unread_links.len() < MOST_UNREAD_LINKS {
                self.unread_links.insert(frn, 1);
            } else {
                self.stats.link_reconciles_dropped += 1;
            }
        }
    }

    /// The files of [`Self::note_unread_links`] to read again in `round`,
    /// which the caller raises by one each time, at most
    /// `MOST_LINK_READS` of them. A file whose read failed n times is read
    /// every 2^(n-1)th round, doubling at most `LINK_WAIT_DOUBLINGS` times,
    /// so a file that stays unreadable costs little. Each file's rounds are
    /// offset by its file ID, so the files with the longest wait do not all
    /// come due in one round.
    pub fn links_to_read(&self, round: u32) -> Vec<Frn> {
        self.unread_links
            .iter()
            .filter(|&(&frn, &failures)| {
                let wait = 1u32 << u32::from(failures - 1).min(LINK_WAIT_DOUBLINGS);
                round.wrapping_add(frn.0 as u32).is_multiple_of(wait)
            })
            .map(|(&frn, _)| frn)
            .take(MOST_LINK_READS)
            .collect()
    }

    /// Stops reading the names of `files` again: they are gone, and the
    /// journal's delete record removes them.
    pub fn forget_unread_links(&mut self, files: &[Frn]) {
        for frn in files {
            self.unread_links.remove(frn);
        }
    }

    /// How many files [`Self::links_to_read`] reads again: their names may
    /// be stale until it reads them.
    pub fn unread_link_count(&self) -> usize {
        self.unread_links.len()
    }

    /// The files of [`Self::note_unread_links`], of every round.
    pub(crate) fn unread_links(&self) -> impl Iterator<Item = Frn> + '_ {
        self.unread_links.keys().copied()
    }

    /// Sets the security descriptor of folder `frn`. This is the one way a
    /// folder gets a descriptor; a journal record only takes one away until
    /// it is read again. A `frn` that is not a folder, or not in the index,
    /// is ignored. When the table has grown, it also collects it, which gives
    /// the index a new instance, so running searches and result snapshots on
    /// the volume start again. When the table is full, the folder has no
    /// descriptor, as one whose permissions could not be read: its entries
    /// stay hidden from users who do not see every file, `--status` counts
    /// it, and every other folder keeps its own.
    pub fn set_folder_descriptor(&mut self, frn: Frn, descriptor: &[u8]) {
        let Some(head) = self.head_of(frn) else {
            return;
        };
        if self.entries.flags(head).contains(EntryFlags::DIR) {
            let id = self.descriptors.id_of(descriptor);
            if self.entries.descriptor(head) != id {
                // The descriptor decides who sees the folder's entries.
                let mut child = self.entries.first_child(head);
                while child != NIL {
                    self.entries.note_change(child, false);
                    child = self.entries.next_child(child);
                }
            }
            self.entries.set_descriptor(head, id);
            if self.descriptors.wants_collection() {
                self.collect_descriptors();
            }
        }
    }

    /// Drops the descriptors that no folder uses any more. Each permission
    /// change can add one, so without this a user who may change a folder's
    /// permissions could grow the daemon's memory without bound by changing
    /// them in a loop. The kept descriptors get new IDs, so the index takes
    /// a new instance, which tells a request that what it learned of the old
    /// IDs no longer holds.
    fn collect_descriptors(&mut self) {
        self.descriptors
            .collect(self.entries.descriptors_mut(), self.pages);
        self.instance = next_instance();
    }

    /// Asks `may_list` once for every descriptor of the index, for one
    /// request that reads it. A request asks before it scans, so the cost of
    /// the access checks does not depend on which names match; the scan
    /// still tests hidden names (DESIGN.md: Visibility).
    pub fn listable(&self, may_list: &dyn Fn(&[u8]) -> bool) -> Listable {
        self.descriptors.listable(may_list)
    }

    /// Whether `seen_by` sees entry `idx`: the one test of every row a
    /// request reads. A filtered user sees the root, which no folder holds,
    /// and the entries of a folder whose descriptor they may list; a folder
    /// whose descriptor is not read hides its entries.
    pub(crate) fn is_seen(&self, idx: EntryIdx, seen_by: &SeenBy) -> bool {
        match seen_by {
            // Reads no parent, because a search asks this of every match.
            SeenBy::Everything => true,
            SeenBy::Filtered(_) => {
                let parent = self.entries.parent(idx);
                idx == self.root || (parent != NIL && self.sees_into(parent, seen_by))
            }
        }
    }

    /// What a request sees from `may_list`, a filtered user's answer for a
    /// folder's descriptor; `None` sees every entry.
    pub(crate) fn seen_by(&self, may_list: Option<&(impl Fn(&[u8]) -> bool + ?Sized)>) -> SeenBy {
        match may_list {
            None => SeenBy::Everything,
            Some(may_list) => SeenBy::Filtered(self.listable(&|descriptor| may_list(descriptor))),
        }
    }

    /// The full path under `mount_prefix` that the file or folder `frn` has
    /// now, built in `buf`; `None` when it is gone, has no full path, or is
    /// in a folder that `seen_by` may not list. The root's path is
    /// `mount_prefix` with one backslash at its end, given when `seen_by`
    /// may list the root.
    pub(crate) fn seen_path(
        &self,
        frn: Frn,
        mount_prefix: &str,
        seen_by: &SeenBy,
        buf: &mut Vec<u8>,
    ) -> Option<String> {
        let head = self.head_of(frn)?;
        let root = mount_prefix.trim_end_matches('\\');
        if head == self.root {
            return self.sees_into(head, seen_by).then(|| format!("{root}\\"));
        }
        let parent = self.entry(head).parent();
        if parent == NIL || !self.sees_into(parent, seen_by) {
            return None;
        }
        buf.clear();
        (self.path_of(head, buf) == PathStatus::Ok)
            .then(|| format!("{root}\\{}", crate::wtf8::to_string_lossy(buf)))
    }

    /// Whether `seen_by` sees the entries of folder `folder`: it may list the
    /// folder's descriptor, which is read.
    pub(crate) fn sees_into(&self, folder: EntryIdx, seen_by: &SeenBy) -> bool {
        match seen_by {
            SeenBy::Everything => true,
            SeenBy::Filtered(listable) => self
                .entries
                .descriptor(folder)
                .is_some_and(|id| listable.lists(id)),
        }
    }

    /// How many folders hold entry `idx`, the root included, so an entry in
    /// the root has 1; `None` for the root, and for an entry with no full
    /// path, which lost+found holds or whose walk passes [`MAX_PATH_HOPS`].
    pub(crate) fn depth(&self, idx: EntryIdx) -> Option<u32> {
        let mut depth = 0;
        let mut cur = self.entries.parent(idx);
        while cur != NIL && cur != self.lost_found && (depth as usize) < MAX_PATH_HOPS {
            depth += 1;
            if cur == self.root {
                return Some(depth);
            }
            cur = self.entries.parent(cur);
        }
        None
    }

    /// Whether entry `idx` has a full path: every entry with a
    /// [`Self::depth`], and the root, which has none.
    pub(crate) fn has_full_path(&self, idx: EntryIdx) -> bool {
        idx == self.root || self.depth(idx).is_some()
    }

    /// Whether the descriptor of `frn` is to be read: `frn` is a folder in
    /// the index, other than lost+found, NTFS's metadata folders and a
    /// reparse folder on ReFS.
    pub fn wants_descriptor(&self, frn: Frn) -> bool {
        self.head_of(frn)
            .is_some_and(|head| self.reads_descriptor(head))
    }

    /// Every folder whose descriptor is to be read and that has none.
    pub fn unread_folders(&self) -> Vec<Frn> {
        self.unread().map(|e| self.entries.frn(e)).collect()
    }

    /// How many folders [`Self::unread_folders`] returns: those whose read
    /// failed, and those whose read is still to come, such as a folder whose
    /// permissions changed in the batch being settled. It is counted from
    /// the descriptors the index holds, so a folder whose read fails again
    /// counts once, and one that a later read or a delete settled counts
    /// nothing. It reads every entry.
    pub fn unread_folder_count(&self) -> usize {
        self.unread().count()
    }

    fn unread(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        self.entries
            .iter_live()
            .filter(|&e| self.entries.descriptor(e).is_none() && self.reads_descriptor(e))
    }

    /// Whether entry `idx` is a folder whose descriptor is read: not
    /// lost+found, which no volume holds, and not one of NTFS's metadata
    /// folders. Windows refuses some of those to gozlerd's backup privilege,
    /// and they hold only NTFS's own files, so without this rule every PC
    /// would show their failed reads in `--status`. Nor a reparse point,
    /// such as a junction, on a volume whose IDs are wide: the walk that
    /// indexes such a volume lists it but never enters it, so it holds no
    /// entry and would count as unread for good. On NTFS a reparse folder
    /// can hold entries, as OneDrive's folders do, so it is read there.
    fn reads_descriptor(&self, idx: EntryIdx) -> bool {
        idx != self.lost_found
            && self.entries.flags(idx).contains(EntryFlags::DIR)
            && !self.is_metadata_folder(idx)
            && !(self.has_wide_ids()
                && (self.entries.attributes(idx))
                    .contains(PackedAttributes::from_record(FILE_ATTRIBUTE_REPARSE_POINT)))
    }

    /// Whether folder `idx` is `$Extend`, the root's child in MFT record 11,
    /// or a folder below it, on a volume whose IDs are not wide, as NTFS's
    /// are. The daemon sets the width from the filesystem, so the test does
    /// not depend on the value of a root ID.
    fn is_metadata_folder(&self, idx: EntryIdx) -> bool {
        const EXTEND_RECORD: u64 = 11;
        !self.has_wide_ids()
            && self.chain_up(idx).iter().any(|&e| {
                self.entries.parent(e) == self.root
                    && self.entries.frn(e).record_number() == EXTEND_RECORD
            })
    }

    /// The descriptor bytes of folder `frn`, or `None` when it has none.
    pub fn folder_descriptor(&self, frn: Frn) -> Option<&[u8]> {
        let id = self.entries.descriptor(self.head_of(frn)?)?;
        Some(self.descriptors.bytes(id))
    }

    /// Every folder that is a reparse point, whose reparse data says
    /// whether it is a folder link: after a build, gozlerd reads each one.
    pub fn reparse_folders(&self) -> Vec<Frn> {
        let reparse = PackedAttributes::from_record(FILE_ATTRIBUTE_REPARSE_POINT);
        self.entries
            .iter_live()
            .filter(|&e| {
                self.entries.flags(e).contains(EntryFlags::DIR)
                    && self.entries.attributes(e).contains(reparse)
            })
            .map(|e| self.entries.frn(e))
            .collect()
    }

    /// Records where folder `frn` leads, or with `None` that it is no folder
    /// link any more. Returns false when the index has no room left for the
    /// target, 4 GiB of targets: the folder is then no folder link to a
    /// search, as one whose reparse data could not be read, and every other
    /// link still works.
    pub fn set_folder_link(&mut self, frn: Frn, target: Option<ReparseTarget>) -> bool {
        if self.folder_links.get(frn) == target {
            return true;
        }
        let stored = match target {
            Some(target) => self.folder_links.set(frn, &target),
            None => {
                self.folder_links.remove(frn);
                true
            }
        };
        self.folder_changes += 1;
        stored
    }

    /// Whether folder `idx` is a folder link, a junction or a symbolic link.
    pub(crate) fn is_folder_link(&self, idx: EntryIdx) -> bool {
        let reparse = PackedAttributes::from_record(FILE_ATTRIBUTE_REPARSE_POINT);
        self.entries.attributes(idx).contains(reparse)
            && self.folder_links.get(self.entries.frn(idx)).is_some()
    }

    /// The volume's folder links, mounted at `mount_prefix` (`C:\`), with
    /// their full paths as they are now: a link that has none, such as one
    /// below lost+found, is left out, and a relative symbolic link leads
    /// below the folder that holds it. With `may_list`, a filtered user's
    /// answer for a folder's descriptor, only the links in folders the user
    /// may list are given, as a search shows their names; `None` gives every
    /// link, for a user who sees every file.
    pub fn folder_links(
        &self,
        mount_prefix: &str,
        may_list: Option<&(impl Fn(&[u8]) -> bool + ?Sized)>,
    ) -> Vec<FolderLink> {
        let root = mount_prefix.trim_end_matches('\\');
        let mut path = Vec::new();
        self.folder_links
            .iter()
            .filter_map(|(frn, target)| {
                path.clear();
                let head = self.head_of(frn)?;
                if let Some(may_list) = may_list {
                    let parent = self.entries.parent(head);
                    let listed = parent != NIL
                        && (self.entries.descriptor(parent))
                            .is_some_and(|id| may_list(self.descriptors.bytes(id)));
                    if !listed {
                        return None;
                    }
                }
                if self.path_of(head, &mut path) != PathStatus::Ok {
                    return None;
                }
                let link = format!("{root}\\{}", crate::wtf8::to_string_lossy(&path));
                let target = match target {
                    TargetRef::Absolute(target) => target.to_owned(),
                    TargetRef::Relative(relative) => {
                        crate::winpath::absolute(relative, &crate::winpath::parent_of(&link))
                    }
                };
                Some(FolderLink { link, target })
            })
            .collect()
    }

    /// Marks the folders and the folder links as they are now. A later mark
    /// differs from this one when a folder came, went, was renamed or moved,
    /// a folder link was set or removed, or the index is another one, so a
    /// caller that keeps what [`Self::folder_links`] and a folder's lookup by
    /// its path answered can tell when they may answer differently. It does
    /// not cover the folders' descriptors, which decide what `may_list` lets
    /// a filtered user see.
    pub fn folder_mark(&self) -> FolderMark {
        FolderMark {
            instance: self.instance,
            folder_changes: self.folder_changes,
            path_changes: self.entries.path_changes(),
        }
    }

    /// Reconciles the hard-link set of `frn` to exactly `actual`, the names
    /// that the file itself gave. An empty `actual` deletes the file.
    pub fn reconcile_links(&mut self, frn: Frn, actual: &[LinkTarget]) {
        self.unread_links.remove(&frn);
        let named = actual;
        let kept;
        let actual = match self.include.clone() {
            Some(rules) => {
                kept = self.kept_links(&rules, frn, actual);
                &kept[..]
            }
            None => actual,
        };
        if actual.is_empty() {
            self.touch_left_folders(frn, named);
            self.delete_frn(frn);
            return;
        }
        let is_dir = self
            .head_of(frn)
            .map(|h| self.entries.flags(h).contains(EntryFlags::DIR))
            .unwrap_or(false);
        self.set_chain_links(frn, is_dir, actual);
    }

    /// Live enricher: sets a file's fresh `size`/`mtime` on every entry in its
    /// hard-link chain (a query may return any of its names). USN records carry
    /// neither, so the daemon stats the FRN after a create/data/basic-info
    /// change and applies it here. A folder takes only the date, because its
    /// size is the sum of its files. A no-op if the FRN is unknown (e.g.
    /// deleted between apply and stat).
    pub fn set_stat(&mut self, frn: Frn, size: u64, mtime: i64) {
        let Some(head) = self.head_of(frn) else {
            return;
        };
        self.set_chain_stat(head, Some(size), Some(mtime), None);
    }

    /// Makes the date of `frn` unknown, because it changed and its size and
    /// date could not be read. With its old date it would pass for a file that
    /// did not change.
    pub fn forget_date(&mut self, frn: Frn) {
        if let Some(head) = self.head_of(frn) {
            self.set_chain_stat(head, None, Some(MTIME_UNKNOWN), None);
        }
    }

    /// Sets a file's date created on every entry in its hard-link chain,
    /// when the index holds dates created ([`Self::keeps_created`]), as
    /// [`Self::set_stat`] sets its date modified.
    pub fn set_created(&mut self, frn: Frn, created: i64) {
        let Some(head) = self.head_of(frn) else {
            return;
        };
        self.set_chain_stat(head, None, None, Some(created));
    }

    /// Notes every name of the file `frn` as changed, for a kept search
    /// ([`Self::changed_since`]); nothing for a file the index does not
    /// hold.
    pub(crate) fn note_file(&mut self, frn: Frn) {
        let mut cur = self.head_of(frn).unwrap_or(NIL);
        while cur != NIL {
            self.entries.note_change(cur, false);
            cur = self.entries.next_link(cur);
        }
    }

    /// Whether the index holds each entry's date created, which Dates
    /// created turns on ([`VolumeRules::dates_created`]).
    pub fn keeps_created(&self) -> bool {
        self.entries.keeps_created()
    }

    /// Starts or stops holding each entry's date created. A build starts it
    /// before it reads the volume, because only that read brings the dates.
    pub fn keep_created(&mut self, keep: bool) {
        self.entries.keep_created(keep);
    }

    /// Ends the size and date pass: gives every folder the sum of the known
    /// sizes of the files below it, each name of a hard-linked file counted,
    /// and how many files and folders are below it, and from then on every
    /// change keeps both exact. Until it runs, every folder's size is
    /// unknown. The daemon calls it when a build's pass ends, also after a
    /// pass that stopped, whose sums then leave out the files it did not read
    /// ([`Self::record_size_pass_stopped`]). The index calls it again for the
    /// two changes that move more than one entry's size: a move that opens or
    /// closes a loop in the parent links, and a file that becomes a folder.
    ///
    /// A folder counts each entry whose parent links pass through it once,
    /// so inside a loop every folder of the loop holds the whole loop's
    /// entries, but not itself.
    pub fn compute_folder_sizes(&mut self) {
        if self.folder_sizes == FolderSizes::Unknown {
            self.folder_sizes = FolderSizes::Kept;
        }
        let slots = 0..self.entries.capacity() as EntryIdx;
        for idx in slots.clone() {
            if !self.entries.is_tombstone(idx) && self.entries.flags(idx).contains(EntryFlags::DIR)
            {
                self.entries.set_size(idx, 0);
                self.entries.set_below(idx, Counts::default());
            }
        }
        for idx in slots {
            if !self.entries.is_tombstone(idx) {
                let mut chain = self.chain_up(self.entries.parent(idx));
                if self.entries.flags(idx).contains(EntryFlags::DIR) {
                    // A folder inside a loop in the parent links is above
                    // itself.
                    chain.retain(|e| *e != idx);
                }
                self.add_to_folders(&chain, self.counted(idx));
            }
        }
    }

    /// What the index holds below `folder`: how many files and folders, and
    /// the summed known sizes of the files, each hard link counted.
    /// `None` while folder sizes are not kept, before the size and date pass
    /// ends, and for a file. After a pass that stopped, the size is a lower
    /// bound ([`Self::folder_sizes_at_least`]).
    pub(crate) fn contents(&self, folder: EntryIdx) -> Option<Contents> {
        (self.folder_sizes != FolderSizes::Unknown
            && self.entries.flags(folder).contains(EntryFlags::DIR))
        .then(|| Contents {
            size: self.entries.size(folder),
            counts: self.entries.below(folder),
        })
    }

    /// Records that the build could not read all of the volume, because the
    /// size and date pass stopped or a folder could not be listed, after
    /// [`Self::compute_folder_sizes`] summed what it read: some names are
    /// missing, and each folder's size is at least the sum it holds, which
    /// [`Self::folder_sizes_at_least`] tells the search.
    pub fn record_size_pass_stopped(&mut self) {
        self.folder_sizes = FolderSizes::AtLeast;
    }

    /// Whether a folder's size is only a lower bound, because the build could
    /// not read all of the volume.
    pub fn folder_sizes_at_least(&self) -> bool {
        self.folder_sizes == FolderSizes::AtLeast
    }

    /// Whether a file can have a name that the index does not hold: the
    /// Include rules left it out, or the build could not read all of the
    /// volume. A rename record then can take the file's one held name for the
    /// renamed one.
    pub(crate) fn may_lack_names(&self) -> bool {
        self.include.is_some() || self.folder_sizes_at_least()
    }

    /// Sets the attributes of a record's `FILE_ATTRIBUTE_*` bits on every link
    /// of `frn`, which all name one file. A no-op if the FRN is unknown.
    fn set_attributes(&mut self, frn: Frn, bits: u32) {
        if let Some(head) = self.head_of(frn) {
            self.set_chain_attributes(head, bits);
        }
    }

    /// [`Self::set_attributes`] for the file whose chain starts at `head`.
    fn set_chain_attributes(&mut self, head: EntryIdx, bits: u32) {
        let attributes = PackedAttributes::from_record(bits);
        let mut cur = head;
        while cur != NIL {
            // Every journal record carries the attributes, which seldom
            // change, so a note of each record would fill the change note.
            if self.entries.attributes(cur) != attributes {
                self.entries.set_attributes(cur, attributes);
                self.entries.note_change(cur, false);
            }
            cur = self.entries.next_link(cur);
        }
    }

    /// Sets `time`, a FILETIME, as the date recently changed of every link of
    /// the file whose chain starts at `head`: the time Windows reports at a
    /// build, and each journal record's time after it. With `note`, each
    /// link whose whole second changed is noted as changed.
    fn set_chain_change_time(&mut self, head: EntryIdx, time: i64, note: bool) {
        let time = ChangeTime::from_filetime(time);
        let mut cur = head;
        while cur != NIL {
            if self.entries.change_time(cur) != time {
                self.entries.set_change_time(cur, time);
                if note {
                    self.entries.note_change(cur, false);
                }
            }
            cur = self.entries.next_link(cur);
        }
    }

    /// The folder and name of each link of the file whose chain starts at
    /// `head`.
    fn places(&self, head: Option<EntryIdx>) -> SmallVec<[(EntryIdx, NameId); 2]> {
        let mut places = SmallVec::new();
        let mut cur = head.unwrap_or(NIL);
        while cur != NIL {
            places.push((self.entries.parent(cur), self.entries.name_id(cur)));
            cur = self.entries.next_link(cur);
        }
        places
    }

    /// Gives `time`, a record's FILETIME, to each folder that gained or lost
    /// a name of the file between `before`, its [`Self::places`] before the
    /// record, and its chain at `head` now. A name keeps its id while the
    /// record applies, because the name store gives new names new ids.
    fn touch_folders(&mut self, before: &[(EntryIdx, NameId)], head: Option<EntryIdx>, time: i64) {
        let after = self.places(head);
        let time = ChangeTime::from_filetime(time);
        let gone = before.iter().filter(|place| !after.contains(place));
        let added = after.iter().filter(|place| !before.contains(place));
        for &(folder, _) in gone.chain(added) {
            self.touch_folder(folder, time);
        }
    }

    /// Gives the file's date recently changed to each folder that holds a
    /// name of `frn` in the index that is not in `named`, the file's names in
    /// the folders the index holds: the file left that folder. A folder whose
    /// name the Include rules only leave out keeps its date.
    fn touch_left_folders(&mut self, frn: Frn, named: &[LinkTarget]) {
        let Some(head) = self.head_of(frn) else {
            return;
        };
        let time = self.entries.change_time(head);
        for (folder, name) in self.places(Some(head)) {
            let name = self.names.raw_bytes(name);
            if !named.iter().any(|n| n.parent == folder && n.name == name) {
                self.touch_folder(folder, time);
            }
        }
    }

    /// Gives `time` to `folder` when it is later than the folder's own. No
    /// note: the record or link change that names the folder also asks for
    /// its stat, which notes it.
    fn touch_folder(&mut self, folder: EntryIdx, time: ChangeTime) {
        if folder != NIL
            && !self.entries.is_tombstone(folder)
            && time > self.entries.change_time(folder)
        {
            self.entries.set_change_time(folder, time);
        }
    }

    /// Sets `size`, `mtime` and `created` on EVERY link of the file whose
    /// chain starts at `head`, not just the head: a query may return any of
    /// a hard-linked file's names, and they all describe the same bytes.
    /// `size` reaches files only, because a folder's size slot holds its
    /// sum; `None` leaves that value as it was.
    fn set_chain_stat(
        &mut self,
        head: EntryIdx,
        size: Option<u64>,
        mtime: Option<i64>,
        created: Option<i64>,
    ) {
        let mut cur = head;
        while cur != NIL {
            let mut changed = false;
            if let Some(size) = size
                && !self.entries.flags(cur).contains(EntryFlags::DIR)
                && self.entries.size(cur) != size
            {
                let before = self.counted(cur).size;
                self.entries.set_size(cur, size);
                let change = Contents {
                    size: self.counted(cur).size.wrapping_sub(before),
                    counts: Counts::default(),
                };
                self.add_to_folders_from(self.entries.parent(cur), change);
                changed = true;
            }
            if let Some(mtime) = mtime
                && self.entries.mtime(cur) != mtime
            {
                self.entries.set_mtime(cur, mtime);
                changed = true;
            }
            if let Some(created) = created
                && self
                    .entries
                    .created(cur)
                    .is_some_and(|known| known != created)
            {
                self.entries.set_created(cur, created);
                changed = true;
            }
            if changed {
                self.entries.note_change(cur, false);
            }
            cur = self.entries.next_link(cur);
        }
    }

    // -- path reconstruction ---------------------------------------------

    /// Appends `dir\dir\name` (no volume/mount prefix) for `idx` into `out` as
    /// WTF-8, returning how the walk terminated.
    pub fn path_of(&self, idx: EntryIdx, out: &mut Vec<u8>) -> PathStatus {
        // A live entry's parent is always live, so only the start can be dead.
        if self.entries.is_tombstone(idx) {
            return PathStatus::Removed;
        }
        let mut chain: SmallVec<[EntryIdx; 32]> = SmallVec::new();
        let mut cur = idx;
        for _ in 0..MAX_PATH_HOPS {
            chain.push(cur);
            let p = self.entries.parent(cur);
            if p == NIL {
                break;
            }
            cur = p;
        }
        // The loop above pushes `cur` on its first iteration (MAX_PATH_HOPS > 0),
        // so `chain` always holds at least the starting entry.
        let top = *chain
            .last()
            .expect("path_of chain always contains the starting entry");
        if self.entries.parent(top) != NIL {
            return PathStatus::CycleDetected;
        }
        let in_lost_found = top == self.lost_found;

        // Emit from the top down, skipping the volume root (its name is empty
        // and the mount prefix is added by the daemon).
        for &e in chain.iter().rev() {
            if e == self.root {
                continue;
            }
            if !out.is_empty() {
                out.push(b'\\');
            }
            out.extend_from_slice(self.names.raw_bytes(self.entries.name_id(e)));
        }

        if in_lost_found {
            PathStatus::InLostFound
        } else {
            PathStatus::Ok
        }
    }

    /// The chain-head entry for `frn`, if present and not stale.
    pub fn head_of(&self, frn: Frn) -> Option<EntryIdx> {
        head_in(&self.by_frn, &self.entries, frn)
    }

    /// Looks up the child directory `name` of `parent` via the persistent
    /// scope index (`child_dirs`), ignoring case and accents as search does;
    /// the query engine's `resolve_scope` walks it component by component. Of
    /// folders that only case or accents tell apart, such as `Docs` and
    /// `docs`, or `Café` and `Cafe`, the one named exactly `name` wins, and
    /// else the one whose name equals `name` apart from case.
    pub fn child_dir(&self, parent: EntryIdx, name: &[u8]) -> Option<EntryIdx> {
        let folded_name = fold_accents(name);
        let found: SmallVec<[EntryIdx; 2]> = self.child_dirs(parent, &folded_name).collect();
        let &first = found.first()?;
        if found.len() == 1 {
            return Some(first);
        }
        let spelled = fold(name);
        (found.iter().copied())
            .find(|&d| self.entry(d).name() == name)
            .or_else(|| (found.iter().copied()).find(|&d| fold(self.entry(d).name()) == spelled))
            .or(Some(first))
    }

    /// The child directories of `parent` whose names are `folded_name` in
    /// [`fold_accents`] form, from the persistent scope index: O(1), no scan.
    /// Every candidate under the hash is verified against the folded name, so
    /// a collision costs one extra compare, never a wrong directory.
    pub(crate) fn child_dirs(
        &self,
        parent: EntryIdx,
        folded_name: &[u8],
    ) -> impl Iterator<Item = EntryIdx> {
        (self.dir_children)
            .iter_hash(dir_hash(parent, folded_name))
            .copied()
            .filter(move |&d| {
                self.entries.parent(d) == parent && self.folded_name(d) == folded_name
            })
    }

    /// Whether slot `idx` holds an entry.
    pub(crate) fn is_live(&self, idx: EntryIdx) -> bool {
        !self.entries.is_tombstone(idx)
    }

    /// Whether slot `idx` holds the entry of file `frn`.
    pub(crate) fn holds(&self, idx: EntryIdx, frn: Frn) -> bool {
        self.is_live(idx) && self.entries.frn(idx) == frn
    }

    /// Whether some file ID is wider than 64 bits, as every ReFS ID is.
    pub(crate) fn has_wide_ids(&self) -> bool {
        self.entries.has_wide_ids()
    }

    /// Marks the slots that new entries took over so far, for
    /// [`Self::reused_since`].
    pub(crate) fn reuse_mark(&self) -> u64 {
        self.entries.reuse_mark()
    }

    /// The slots that new entries took over since `mark`, from
    /// [`Self::reuse_mark`] on this instance, or `None` when they are too
    /// many to have been kept. An entry that was live at the mark and whose
    /// slot is listed has died since, whatever the slot holds now.
    pub(crate) fn reused_since(&self, mark: u64) -> Option<impl Iterator<Item = EntryIdx> + '_> {
        self.entries.reused_since(mark)
    }

    /// Marks the changes to the entries so far, for [`Self::changed_since`].
    pub(crate) fn change_mark(&self) -> ChangeMark {
        self.entries.change_mark()
    }

    /// The slots whose entry came, went, or got another name, folder, value
    /// or visibility since `mark`, from [`Self::change_mark`] on this
    /// instance, and whether a folder was renamed or moved since, which
    /// changes the full paths below it; `None` when more changed than the
    /// index keeps a note of.
    pub(crate) fn changed_since(
        &self,
        mark: ChangeMark,
    ) -> Option<(impl Iterator<Item = EntryIdx> + '_, bool)> {
        self.entries.changed_since(mark)
    }

    /// Read access to a live entry's fields (for the query engine / tests).
    pub fn entry(&self, idx: EntryIdx) -> EntryView<'_> {
        EntryView { index: self, idx }
    }

    /// Every live entry index (includes root, lost+found, placeholders).
    pub fn live_entries(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        self.entries.iter_live()
    }

    /// `true` for the root, lost+found, and any placeholder/orphan entry: the
    /// entries that do not correspond to a real, fully-resolved filesystem
    /// object.
    pub fn is_synthetic(&self, idx: EntryIdx) -> bool {
        idx == self.root
            || idx == self.lost_found
            || self.entries.flags(idx).contains(EntryFlags::PLACEHOLDER)
    }

    /// Whether an entry bearing name `id` can be synthetic
    /// ([`Self::is_synthetic`]): only one bearing the root's name,
    /// lost+found's name or [`PLACEHOLDER_NAME`], the only name a
    /// placeholder bears, can. A real file can bear one of them too.
    pub(crate) fn name_may_be_synthetic(&self, id: NameId) -> bool {
        id == self.entries.name_id(self.root)
            || id == self.entries.name_id(self.lost_found)
            || self.names.raw_bytes(id) == PLACEHOLDER_NAME
    }

    /// Whether the index holds no real entry of `frn`: none at all, or only a
    /// placeholder that a child's record left.
    fn lacks(&self, frn: Frn) -> bool {
        self.head_of(frn).is_none_or(|h| self.is_synthetic(h))
    }

    /// Forces an entry's parent link. Test-only: the public API never
    /// produces a cycle, so this exists solely to exercise the defensive
    /// cycle guard in [`Self::path_of`].
    #[cfg(test)]
    pub fn force_parent(&mut self, idx: EntryIdx, parent: EntryIdx) {
        self.entries.set_parent(idx, parent);
    }

    pub(crate) fn name_id(&self, idx: EntryIdx) -> NameId {
        self.entries.name_id(idx)
    }

    /// The invariant every mutation must preserve: the incrementally-maintained
    /// directory index equals one rebuilt from a full scan of the live entries.
    /// The model-op-tape proptest asserts this after every applied op.
    #[cfg(test)]
    pub fn dir_index_matches_rebuild(&self) -> bool {
        // Each real folder once, under the hash of its fields now: with the
        // count equal, the table holds nothing else.
        let mut folders = 0;
        for idx in self.entries.iter_live() {
            let flags = self.entries.flags(idx);
            if !flags.contains(EntryFlags::DIR)
                || flags.contains(EntryFlags::PLACEHOLDER)
                || idx == self.root
                || idx == self.lost_found
            {
                continue;
            }
            folders += 1;
            let hash = dir_hash_of(&self.entries, &self.names, idx);
            if self.dir_children.find(hash, |&d| d == idx).is_none() {
                return false;
            }
        }
        folders == self.dir_children.len()
    }

    /// Collects the reconstructed path of every real entry as a lossy `String`
    /// (a test/diagnostic convenience; orphans in lost+found are excluded).
    pub fn collect_real_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        let mut buf = Vec::new();
        for idx in self.live_entries() {
            if self.is_synthetic(idx) {
                continue;
            }
            buf.clear();
            if let PathStatus::Ok = self.path_of(idx, &mut buf) {
                paths.push(crate::wtf8::to_string_lossy(&buf));
            }
        }
        paths
    }

    // -- internals --------------------------------------------------------

    /// Pushes `idx` onto the front of `id`'s same-name chain. Every entry
    /// allocation must pair with exactly one of these, and every tombstone
    /// with one [`Self::unlink_same_name`]: the chains are EXACT (a scan hit
    /// expands to precisely the live entries bearing the name), which is what
    /// spares the query path any staleness guard.
    fn link_same_name(&mut self, idx: EntryIdx, id: NameId) {
        let old_head = self.names.chain_head(id);
        self.entries.set_next_same(idx, old_head);
        self.entries.set_prev_same(idx, NIL);
        if old_head != NIL {
            self.entries.set_prev_same(old_head, idx);
        }
        self.names.set_chain_head(id, idx);
    }

    /// Pushes `idx` onto the front of its parent's child chain. Every entry
    /// allocation (and every parent change) must pair with exactly one of
    /// these.
    fn link_child(&mut self, idx: EntryIdx) {
        let parent = self.entries.parent(idx);
        if parent == NIL {
            return; // the root and lost+found have no parent chain
        }
        let old_head = self.entries.first_child(parent);
        self.entries.set_next_child(idx, old_head);
        self.entries.set_prev_child(idx, NIL);
        if old_head != NIL {
            self.entries.set_prev_child(old_head, idx);
        }
        self.entries.set_first_child(parent, idx);
    }

    /// O(1) removal from the parent's child chain. Must run BEFORE the
    /// entry's parent is overwritten or its slot tombstoned, for the same
    /// reason as [`Self::unlink_same_name`].
    fn unlink_child(&mut self, idx: EntryIdx) {
        let parent = self.entries.parent(idx);
        if parent == NIL {
            return;
        }
        let prev = self.entries.prev_child(idx);
        let next = self.entries.next_child(idx);
        if prev == NIL {
            self.entries.set_first_child(parent, next);
        } else {
            self.entries.set_next_child(prev, next);
        }
        if next != NIL {
            self.entries.set_prev_child(next, prev);
        }
        self.entries.set_next_child(idx, NIL);
        self.entries.set_prev_child(idx, NIL);
    }

    /// Moves every child of a directory that is being removed to lost+found.
    /// A removed directory still has children only after a missed delete: of
    /// the directory itself, whose record NTFS then gives to a new file, or of
    /// a child. Moving them keeps every live entry's parent live, so no path
    /// runs through a freed slot or the unrelated entry that reuses it. The
    /// children have no full path until their own records re-parent them.
    fn orphan_children(&mut self, dir: EntryIdx) {
        let mut cur = self.entries.first_child(dir);
        while cur != NIL {
            let next = self.entries.next_child(cur);
            self.dir_index_remove(cur);
            self.move_entry(cur, self.lost_found);
            self.dir_index_insert(cur);
            cur = next;
        }
    }

    /// Drops the closers that no loop runs through any more: their parents
    /// lead out again, to the root or to lost+found (which
    /// [`Self::has_orphans`] covers on its own), or the entry was removed
    /// and has no parent. Every loop holds a closer, because only
    /// [`Self::move_entry`] closes one and notes the entry that did.
    fn prune_cycle_closers(&mut self) {
        if self.cycle_closers.is_empty() {
            return;
        }
        let mut closers = core::mem::take(&mut self.cycle_closers);
        closers.retain(|&idx| self.is_at_or_below(self.entries.parent(idx), idx));
        self.cycle_closers = closers;
    }

    /// Whether `node` is `ancestor` or below it by parent links, giving up
    /// after [`MAX_PATH_HOPS`] as [`Self::path_of`] does.
    fn is_at_or_below(&self, mut node: EntryIdx, ancestor: EntryIdx) -> bool {
        for _ in 0..MAX_PATH_HOPS {
            if node == ancestor {
                return true;
            }
            if node == NIL || node == self.root || node == self.lost_found {
                return false;
            }
            node = self.entries.parent(node);
        }
        false
    }

    /// Makes `new_parent` the parent of `idx`, and moves what `idx` and
    /// everything below it add to the folders above the old parent to the
    /// folders above `new_parent`.
    fn move_entry(&mut self, idx: EntryIdx, new_parent: EntryIdx) {
        let old_parent = self.entries.parent(idx);
        // A parent at or below the entry closes a loop cut off from the root,
        // which only a stale link gives: a build read while folders moved, a
        // missed record, corrupt data. The link stays as the record says,
        // because the moves still to come may belong to other entries and
        // heal the loop only that way; the entry is noted, so searches treat
        // what is in the loop as orphans until then.
        if old_parent != new_parent
            && self.is_at_or_below(new_parent, idx)
            && !self.cycle_closers.contains(&idx)
        {
            self.cycle_closers.push(idx);
        }
        let folders = (self.folder_sizes != FolderSizes::Unknown && old_parent != new_parent)
            .then(|| (self.chain_up(old_parent), self.chain_up(new_parent)));
        self.unlink_child(idx);
        self.entries.set_parent(idx, new_parent);
        self.link_child(idx);
        if old_parent != new_parent {
            let is_dir = self.entries.flags(idx).contains(EntryFlags::DIR);
            self.entries.note_change(idx, is_dir);
        }
        let Some((old_folders, new_folders)) = folders else {
            return;
        };
        if old_folders.contains(&idx) || new_folders.contains(&idx) {
            // The move opens or closes a loop in the parent links, which
            // changes each folder of the loop by more than what moved.
            self.compute_folder_sizes();
            return;
        }
        let moved = self.with_contents(idx);
        self.add_to_folders(&old_folders, moved.negated());
        self.add_to_folders(&new_folders, moved);
    }

    /// What `idx` adds by itself to each folder above it: one folder, or one
    /// file and its size when it is known.
    fn counted(&self, idx: EntryIdx) -> Contents {
        if self.entries.flags(idx).contains(EntryFlags::DIR) {
            return Contents {
                size: 0,
                counts: Counts {
                    files: 0,
                    folders: 1,
                },
            };
        }
        let size = self.entries.size(idx);
        Contents {
            size: if size == SIZE_UNKNOWN { 0 } else { size },
            counts: Counts {
                files: 1,
                folders: 0,
            },
        }
    }

    /// What `idx` and everything below it add to each folder above it, while
    /// folder sizes are kept. No loop in the parent links may pass through
    /// `idx`.
    fn with_contents(&self, idx: EntryIdx) -> Contents {
        if self.entries.flags(idx).contains(EntryFlags::DIR) {
            let below = Contents {
                size: self.entries.size(idx),
                counts: self.entries.below(idx),
            };
            return below.plus(self.counted(idx));
        }
        // A file holds entries only after a journal record named it as a
        // folder, which only corrupt data does.
        self.subtree_entries(idx)
            .fold(self.counted(idx), |sum, e| sum.plus(self.counted(e)))
    }

    /// `start` and every entry above it, each once: up to the top, or once
    /// around a loop in the parent links, which a journal replay can close
    /// for a while ([`PathStatus::CycleDetected`]).
    fn chain_up(&self, start: EntryIdx) -> SmallVec<[EntryIdx; 32]> {
        // Deeper than almost every real folder tree, and few enough that an
        // entry below a loop costs little more than its own depth, which
        // matters when a recompute walks up from every entry under the lock.
        const HOPS_BEFORE_LOOP_CHECK: usize = 64;
        let mut chain = SmallVec::new();
        let mut cur = start;
        while cur != NIL && chain.len() < HOPS_BEFORE_LOOP_CHECK {
            chain.push(cur);
            cur = self.entries.parent(cur);
        }
        if cur != NIL {
            // A loop, or a deep tree: walk again, and stop at the first entry
            // met twice.
            chain.clear();
            let mut seen = FxHashSet::default();
            cur = start;
            while cur != NIL && seen.insert(cur) {
                chain.push(cur);
                cur = self.entries.parent(cur);
            }
        }
        chain
    }

    /// Adds `delta` to `start` and to each folder above it, while folder
    /// sizes are kept.
    fn add_to_folders_from(&mut self, start: EntryIdx, delta: Contents) {
        if self.folder_sizes != FolderSizes::Unknown && delta != Contents::default() {
            let chain = self.chain_up(start);
            self.add_to_folders(&chain, delta);
        }
    }

    /// Adds `delta` to each folder of `chain`.
    fn add_to_folders(&mut self, chain: &[EntryIdx], delta: Contents) {
        for &e in chain {
            if self.entries.flags(e).contains(EntryFlags::DIR) {
                let held = Contents {
                    size: self.entries.size(e),
                    counts: self.entries.below(e),
                }
                .plus(delta);
                self.entries.set_size(e, held.size);
                self.entries.set_below(e, held.counts);
            }
        }
    }

    /// Adds one entry: interns its name and links it into its same-name chain,
    /// its parent's child chain and the scope index, and adds the entry and a
    /// file's known `size` to the folders above it. A folder ignores `size`:
    /// it holds nothing yet. The caller links the entry into its file's
    /// hard-link chain and the FRN map.
    #[allow(clippy::too_many_arguments)]
    fn alloc_entry(
        &mut self,
        frn: Frn,
        parent: EntryIdx,
        name: &[u8],
        flags: EntryFlags,
        size: u64,
        mtime: i64,
        attributes: PackedAttributes,
    ) -> EntryIdx {
        let size = match (flags.contains(EntryFlags::DIR), self.folder_sizes) {
            (false, _) => size,
            (true, FolderSizes::Unknown) => SIZE_UNKNOWN,
            (true, FolderSizes::Kept | FolderSizes::AtLeast) => 0,
        };
        let id = self.names.intern(name);
        let idx = self
            .entries
            .alloc(frn, parent, id, flags, size, mtime, attributes, NIL);
        self.link_same_name(idx, id);
        self.link_child(idx);
        self.dir_index_insert(idx);
        self.add_to_folders_from(parent, self.counted(idx));
        self.entries.note_change(idx, false);
        if flags.contains(EntryFlags::DIR) {
            self.folder_changes += 1;
        }
        #[cfg(test)]
        {
            self.dirty += 1;
        }
        idx
    }

    /// Removes one entry: takes it out of every chain and the scope index,
    /// moves its children to lost+found, takes it and its size from the
    /// folders above it, releases its name and frees its slot.
    fn remove_entry(&mut self, idx: EntryIdx) {
        let was_link = self.folder_links.remove(self.entries.frn(idx));
        if was_link || self.entries.flags(idx).contains(EntryFlags::DIR) {
            self.folder_changes += 1;
        }
        self.dir_index_remove(idx); // while the name/parent are still readable
        self.unlink_same_name(idx);
        self.unlink_child(idx);
        self.orphan_children(idx);
        // It holds nothing now, so only the entry itself leaves those folders.
        let parent = self.entries.parent(idx);
        self.add_to_folders_from(parent, self.counted(idx).negated());
        self.names.release(self.entries.name_id(idx));
        self.entries.tombstone(idx);
        self.entries.note_change(idx, false);
        #[cfg(test)]
        {
            self.dirty += 1;
        }
    }

    /// O(1) removal from the doubly-linked same-name chain. Must run BEFORE
    /// the entry's name id is overwritten or its slot tombstoned: a stale
    /// chain pointer surviving into a reused slot can cross-link chains.
    fn unlink_same_name(&mut self, idx: EntryIdx) {
        let id = self.entries.name_id(idx);
        let prev = self.entries.prev_same(idx);
        let next = self.entries.next_same(idx);
        if prev == NIL {
            self.names.set_chain_head(id, next);
        } else {
            self.entries.set_next_same(prev, next);
        }
        if next != NIL {
            self.entries.set_prev_same(next, prev);
        }
        self.entries.set_next_same(idx, NIL);
        self.entries.set_prev_same(idx, NIL);
    }

    /// Records a real directory's current `(parent, folded name) → idx` in the
    /// persistent scope index. No-op for files, placeholders, and
    /// root/lost+found (none are ever a `-path` component). Reads the entry's
    /// CURRENT fields, so call it AFTER the entry's parent/name/flags are set.
    fn dir_index_insert(&mut self, idx: EntryIdx) {
        let flags = self.entries.flags(idx);
        if !flags.contains(EntryFlags::DIR)
            || flags.contains(EntryFlags::PLACEHOLDER)
            || idx == self.root
            || idx == self.lost_found
        {
            return;
        }
        let Self {
            dir_children,
            entries,
            names,
            ..
        } = self;
        let hash = dir_hash_of(entries, names, idx);
        if dir_children.find(hash, |&d| d == idx).is_none() {
            dir_children.insert_unique(hash, idx, |&d| dir_hash_of(entries, names, d));
        }
    }

    /// Removes a directory's current `(parent, folded name)` key. Call BEFORE a
    /// rename/tombstone overwrites its parent/name (it reads them). Guarded to
    /// only remove a key that still points at THIS entry, so it never disturbs a
    /// sibling that legitimately owns the same key.
    fn dir_index_remove(&mut self, idx: EntryIdx) {
        if !self.entries.flags(idx).contains(EntryFlags::DIR) {
            return;
        }
        let hash = dir_hash_of(&self.entries, &self.names, idx);
        if let Ok(held) = self.dir_children.find_entry(hash, |&d| d == idx) {
            held.remove();
        }
    }

    fn upsert_link(
        &mut self,
        frn: Frn,
        parent_frn: Frn,
        name: &[u8],
        is_dir: bool,
    ) -> UpsertResult {
        // Record number reused by a different FRN: reclaim the stale chain
        // first, so the parent resolved below is never a slot it frees.
        if let Some(head) = self.by_frn.get(frn, &self.entries)
            && self.entries.frn(head) != frn
        {
            self.reclaim_stale_slot(head);
        }
        // A parent with the entry's own record number is that record's
        // previous tenant, which only corrupt data names: its placeholder
        // would take the entry's own place in the map, so the entry goes
        // under lost+found, with no full path.
        let parent_idx = if parent_frn != frn && self.by_frn.same_key(parent_frn, frn) {
            self.lost_found
        } else {
            self.resolve_or_placeholder_parent(parent_frn)
        };

        if let Some(head) = self.by_frn.get(frn, &self.entries) {
            if self.entries.next_link(head) == NIL {
                self.rewrite_entry(head, parent_idx, name, is_dir);
                return UpsertResult::Ok;
            }
            return UpsertResult::NeedsReconcile;
        }

        let idx = self.alloc_entry(
            frn,
            parent_idx,
            name,
            EntryFlags::EMPTY.with(EntryFlags::DIR, is_dir),
            SIZE_UNKNOWN,
            MTIME_UNKNOWN,
            PackedAttributes::default(),
        );
        self.by_frn.set(frn, idx, &self.entries);
        UpsertResult::Ok
    }

    fn rewrite_entry(&mut self, idx: EntryIdx, parent_idx: EntryIdx, name: &[u8], is_dir: bool) {
        // Drop the OLD (parent, name) dir key before the fields are overwritten;
        // re-index under the NEW ones afterward. This covers rename, a
        // placeholder being filled in, and dir↔file transitions uniformly.
        self.dir_index_remove(idx);
        self.unlink_same_name(idx);
        // Interned before the old name is released, so an entry that keeps
        // its name keeps its name id, and with it its rank.
        let old = self.entries.name_id(idx);
        let id = self.names.intern(name);
        self.names.release(old);
        self.entries.set_name_id(idx, id);
        self.link_same_name(idx, id);
        self.move_entry(idx, parent_idx);
        let before = self.counted(idx);
        let was_dir = self.entries.flags(idx).contains(EntryFlags::DIR);
        let flags = self
            .entries
            .flags(idx)
            .with(EntryFlags::DIR, is_dir)
            .with(EntryFlags::PLACEHOLDER, false);
        // A move is noted by `move_entry`.
        if id != old || flags != self.entries.flags(idx) {
            self.entries.note_change(idx, was_dir || is_dir);
        }
        self.entries.set_flags(idx, flags);
        if was_dir != is_dir {
            // A folder's size slot holds its sum and a file's its own size,
            // so neither carries over. A folder that becomes a file of
            // unknown size leaves the sums above it as they are, and counts
            // as a file there; a file that becomes a folder takes its size
            // from them and needs its own sum.
            self.entries.set_size(idx, SIZE_UNKNOWN);
            self.entries.set_below(idx, Counts::default());
            // A file has no descriptor, and a new folder's is read.
            self.entries.set_descriptor(idx, None);
            if is_dir && self.folder_sizes != FolderSizes::Unknown {
                self.compute_folder_sizes();
            } else {
                let change = self.counted(idx).plus(before.negated());
                self.add_to_folders_from(self.entries.parent(idx), change);
            }
        }
        self.dir_index_insert(idx);
        #[cfg(test)]
        {
            self.dirty += 1;
        }
    }

    /// Reclaims a record number NTFS has re-tenanted: tombstones the stale chain
    /// and drops the map entry, so the dead names stop matching and the slots
    /// return to the free list.
    ///
    /// Every site that finds a live `by_frn` entry whose FRN does not match must
    /// call this before overwriting the map. Skipping it leaves the stale chain
    /// live in the entry table but unreachable from `by_frn`, so its names keep
    /// matching queries and its slots never return to the free list.
    ///
    /// Reported through `IndexStats::stale_slots` rather than an `Anomaly`: the
    /// callers are deep helpers with no access to the batch's
    /// `ApplyOutcome`, and buffering per-event anomalies on the index would grow
    /// unbounded across a multi-million-entry bootstrap. The counter reaches
    /// `Status` either way.
    fn reclaim_stale_slot(&mut self, head: EntryIdx) {
        let stale = self.entries.frn(head);
        self.tombstone_chain(head);
        self.by_frn.remove(stale, &self.entries);
        self.stats.stale_slots += 1;
    }

    /// Resolves a parent FRN to its entry, synthesizing a placeholder under
    /// lost+found if the parent has not been seen yet.
    fn resolve_or_placeholder_parent(&mut self, parent_frn: Frn) -> EntryIdx {
        if let Some(idx) = self.by_frn.get(parent_frn, &self.entries) {
            if self.entries.frn(idx) == parent_frn {
                return idx;
            }
            // NTFS handed this record number to a different file.
            self.reclaim_stale_slot(idx);
        }
        let idx = self.alloc_entry(
            parent_frn,
            self.lost_found,
            PLACEHOLDER_NAME,
            EntryFlags::DIR.with(EntryFlags::PLACEHOLDER, true),
            SIZE_UNKNOWN,
            MTIME_UNKNOWN,
            PackedAttributes::default(),
        );
        self.by_frn.set(parent_frn, idx, &self.entries);
        self.stats.placeholders_created += 1;
        idx
    }

    fn delete_frn(&mut self, frn: Frn) -> bool {
        let Some(head) = self.by_frn.get(frn, &self.entries) else {
            return false;
        };
        if self.entries.frn(head) != frn {
            return false;
        }
        self.tombstone_chain(head);
        self.by_frn.remove(frn, &self.entries);
        true
    }

    fn tombstone_chain(&mut self, head: EntryIdx) {
        let mut cur = head;
        while cur != NIL {
            let next = self.entries.next_link(cur);
            self.remove_entry(cur);
            cur = next;
        }
    }

    /// Is a link with this `(parent, name)` already in `frn`'s chain?
    fn chain_has_link(&self, frn: Frn, parent_idx: EntryIdx, name: &[u8]) -> bool {
        let Some(head) = self.head_of(frn) else {
            return false;
        };
        let mut cur = head;
        while cur != NIL {
            if self.entries.parent(cur) == parent_idx
                && self.names.raw_bytes(self.entries.name_id(cur)) == name
            {
                return true;
            }
            cur = self.entries.next_link(cur);
        }
        false
    }

    /// Appends a new link (a file's additional hard-link name) to the tail of
    /// `frn`'s chain, leaving the existing head, and its identity, untouched.
    fn add_link(&mut self, frn: Frn, parent_idx: EntryIdx, name: &[u8]) {
        let idx = self.alloc_entry(
            frn,
            parent_idx,
            name,
            EntryFlags::EMPTY,
            SIZE_UNKNOWN,
            MTIME_UNKNOWN,
            PackedAttributes::default(),
        );
        if let Some(head) = self.by_frn.get(frn, &self.entries) {
            let mut tail = head;
            while self.entries.next_link(tail) != NIL {
                tail = self.entries.next_link(tail);
            }
            self.entries.set_next_link(tail, idx);
        } else {
            self.by_frn.set(frn, idx, &self.entries);
        }
    }

    /// Makes the hard-link chain for `frn` exactly `desired`, preserving
    /// entries that already match by (parent, name) so their EntryIdx, and
    /// thus any children pointing at them, survive. Only used by
    /// [`Self::reconcile_links`] (live `HARD_LINK_CHANGE`, always a file, which
    /// has no children).
    fn set_chain_links(&mut self, frn: Frn, is_dir: bool, desired: &[LinkTarget]) {
        // Collect the current chain if it is really this FRN's; a chain of the
        // record's previous tenant is reclaimed before the map is overwritten.
        let mut current: SmallVec<[EntryIdx; 4]> = SmallVec::new();
        if let Some(head) = self.by_frn.get(frn, &self.entries) {
            if self.entries.frn(head) == frn {
                let mut cur = head;
                while cur != NIL {
                    current.push(cur);
                    cur = self.entries.next_link(cur);
                }
            } else {
                self.reclaim_stale_slot(head);
            }
        }

        // Every link names the same file record, so a new link starts with the
        // size, date and attributes the chain already knows. Nothing stats a
        // link that reconciliation adds, so without this a new hard link, or
        // the new name of a renamed link, has no size, date or attributes.
        let (size, mtime, created, change_time, attributes) = current.first().map_or(
            (
                SIZE_UNKNOWN,
                MTIME_UNKNOWN,
                MTIME_UNKNOWN,
                ChangeTime::UNKNOWN,
                PackedAttributes::default(),
            ),
            |&e| {
                (
                    self.entries.size(e),
                    self.entries.mtime(e),
                    self.entries.created(e).unwrap_or(MTIME_UNKNOWN),
                    self.entries.change_time(e),
                    self.entries.attributes(e),
                )
            },
        );

        let mut kept: SmallVec<[EntryIdx; 4]> = SmallVec::new();
        let mut used: SmallVec<[bool; 4]> = SmallVec::from_elem(false, current.len());
        for target in desired {
            let existing = current.iter().enumerate().position(|(i, &e)| {
                !used[i]
                    && self.entries.parent(e) == target.parent
                    && self.names.raw_bytes(self.entries.name_id(e)) == target.name.as_slice()
            });
            if let Some(pos) = existing {
                used[pos] = true;
                kept.push(current[pos]);
            } else {
                let idx = self.alloc_entry(
                    frn,
                    target.parent,
                    &target.name,
                    EntryFlags::EMPTY.with(EntryFlags::DIR, is_dir),
                    size,
                    mtime,
                    attributes,
                );
                self.entries.set_created(idx, created);
                self.entries.set_change_time(idx, change_time);
                // A folder that gains or loses a name takes the file's date
                // recently changed, which the record of that change set.
                self.touch_folder(target.parent, change_time);
                kept.push(idx);
            }
        }

        for (i, &e) in current.iter().enumerate() {
            if !used[i] {
                let folder = self.entries.parent(e);
                self.remove_entry(e);
                self.touch_folder(folder, change_time);
            }
        }

        for w in 0..kept.len() {
            let next = if w + 1 < kept.len() { kept[w + 1] } else { NIL };
            self.entries.set_next_link(kept[w], next);
        }
        self.by_frn.set(frn, kept[0], &self.entries);
    }

    /// Builds a compaction WITHOUT mutating the index, or `None` if neither
    /// the arenas are dirty enough nor the name ranks stale enough to be
    /// worth it.
    ///
    /// Takes `&self` on purpose. This is the expensive half (it copies every
    /// live name into fresh arenas), so callers plan here, off the exclusive
    /// lock, where queries keep reading, then [`Self::apply_compaction`] the
    /// result.
    ///
    /// The plan is only valid while the index has not changed, so hold an
    /// upgradable read across both calls: it keeps every writer out until it
    /// upgrades, so the plan cannot go stale whoever else writes.
    ///
    /// The plan also merges the name ranks when they are stale, sorting only
    /// the names added since the ranks were made ([`Self::rank_names`]).
    pub fn plan_compaction(&self) -> Option<CompactPlan> {
        let ranks = self.names.ranks_stale().then(|| self.names.plan_ranks());
        if self.names.should_compact() {
            let ranks = ranks.as_ref().unwrap_or(self.names.ranks());
            return Some(CompactPlan(Compaction::Arenas(Box::new(
                self.names.plan_compact(ranks),
            ))));
        }
        ranks.map(|ranks| CompactPlan(Compaction::Ranks(ranks)))
    }

    /// Installs a [`CompactPlan`]: swaps in the compacted name storage and
    /// rewrites every live entry's name id through the remap, or swaps in the
    /// merged ranks. Dead ids cannot be referenced by construction (an id only
    /// dies when its refcount hits zero, and each live entry holds a
    /// reference), so the remap lookup always yields a live new id.
    ///
    /// This is the half that must hold the exclusive lock: buffer swaps and
    /// column writes, no copying or hashing of names. Returns the storage it
    /// replaced, for the caller to free after the lock.
    pub fn apply_compaction(&mut self, plan: CompactPlan) -> Replaced {
        let mut compacted = match plan.0 {
            Compaction::Arenas(compacted) => compacted,
            Compaction::Ranks(ranks) => {
                return Replaced(Compaction::Ranks(self.names.install_ranks(ranks)));
            }
        };
        let remap = self.names.install_compacted(&mut compacted);
        for idx in 0..self.entries.capacity() as EntryIdx {
            if self.entries.is_tombstone(idx) {
                continue;
            }
            let new_id = remap[self.entries.name_id(idx) as usize];
            debug_assert_ne!(new_id, NIL, "live entry referenced a dead name id");
            self.entries.set_name_id(idx, new_id);
        }
        Replaced(Compaction::Arenas(compacted))
    }

    /// Per-component heap accounting for this index: O(1) reads of
    /// len/capacity. Called on `Status`, not on any hot path.
    pub fn memory(&self) -> IndexMemory {
        let dir_children = ComponentBytes::of_hash_table::<EntryIdx>(
            self.dir_children.len(),
            self.dir_children.capacity(),
        );
        IndexMemory {
            entries: self.entries.memory(),
            arena_raw: self.names.raw_mem(),
            arena_folded: self.names.folded_mem(),
            frn_map: self.by_frn.memory(),
            name_tables: self.names.tables_mem(),
            dir_children,
            descriptors: self.descriptors.memory(),
            writes: self.writes.memory(),
            repeats: self.repeats.memory(),
            frn_map_kind: self.by_frn.kind(),
        }
    }

    /// What each hash table that [`make_room`] grows can hold: a table that
    /// rehashes changes its figure.
    #[cfg(test)]
    pub(crate) fn table_capacities(&self) -> [u64; 3] {
        let memory = self.memory();
        [
            self.names.intern_capacity() as u64,
            memory.frn_map.allocated,
            memory.dir_children.allocated,
        ]
    }

    /// Returns growth slack (column growth, hash-map overshoot) to the
    /// allocator, keeping headroom so post-publish journal churn does not
    /// immediately reallocate every column. Called once when a volume
    /// goes live: the hash maps grow by doubling, so up to half their
    /// allocation at that moment is slack that would otherwise be pinned for
    /// the daemon's lifetime.
    pub fn shrink_to_fit(&mut self) {
        self.entries.shrink_with_headroom();
        self.names.shrink_with_headroom();
        let Self {
            dir_children,
            entries,
            names,
            ..
        } = self;
        dir_children.shrink_to_fit(|&d| dir_hash_of(entries, names, d));
        if let FrnMap::Dense(v) = &mut self.by_frn {
            // The dense map grows only when the journal brings a record number
            // past its end, which the MFT does rarely, and then by a 64th.
            shrink_vec(v);
        }
    }

    /// One-shot storage optimization for a freshly bootstrapped volume:
    /// swap the FRN map to its cheaper dense backing when the record space
    /// allows it, then return all growth slack. Runs under the write lock; call
    /// it once per volume, not per batch. It can give the entries new indexes,
    /// and then the index takes a new instance (`compact_entries`).
    pub fn optimize_storage(&mut self) {
        self.prune_cycle_closers();
        self.compact_entries();
        self.by_frn.densify_if_smaller(self.pages);
        self.shrink_to_fit();
    }

    /// Sizes the file-ID map of an empty NTFS index for a volume whose MFT
    /// holds `records` records, before a build: the map is dense from the
    /// start, so the build holds no hash map of every record. A ReFS index,
    /// whose map is keyed by the whole ID, is left as it is.
    pub fn reserve_records(&mut self, records: u64) {
        self.by_frn.reserve_records(records, self.pages);
    }

    /// A new scope index with room for `folders` more, filled from this one,
    /// or `None` when it has the room or the allocation fails.
    fn grown_scope_index(&self, folders: usize) -> Option<hashbrown::HashTable<EntryIdx, Alloc>> {
        let table = &self.dir_children;
        if table.capacity() - table.len() >= folders {
            return None;
        }
        let hash = |&d: &EntryIdx| dir_hash_of(&self.entries, &self.names, d);
        let mut grown = hashbrown::HashTable::new_in(*table.allocator());
        grown.try_reserve(table.len() + folders, hash).ok()?;
        for &d in table.iter() {
            grown.insert_unique(hash(&d), d, hash);
        }
        Some(grown)
    }

    /// Ranks every name by its folded bytes, so a search sorts its matches by
    /// numbers. A build calls it once, before it shares the index, because it
    /// sorts every distinct name. A name added later stays unranked, which a
    /// search places by a binary search, until [`Self::plan_compaction`]
    /// merges it in.
    pub fn rank_names(&mut self) {
        let ranks = self.names.plan_ranks();
        self.names.install_ranks(ranks);
    }

    /// Moves the live entries over the slots that removed entries left, so
    /// their memory returns: after the Include rules removed many entries,
    /// the free slots would otherwise hold it until new entries reuse them.
    /// The entries get new indexes, so the index takes a new instance, which
    /// tells a search that its matches no longer name these entries.
    fn compact_entries(&mut self) {
        if !self.entries.has_free_slots() {
            return;
        }
        let remap = self.entries.compact();
        self.instance = next_instance();
        self.root = moved(&remap, self.root);
        self.lost_found = moved(&remap, self.lost_found);
        for closer in &mut self.cycle_closers {
            *closer = moved(&remap, *closer);
        }
        self.names.remap_heads(&remap);
        self.by_frn.remap(&remap);
        // A folder's hash holds its parent's index, which moved, so each
        // folder is filed again.
        let folders: Vec<EntryIdx> = (self.dir_children.drain())
            .map(|d| moved(&remap, d))
            .collect();
        let Self {
            dir_children,
            entries,
            names,
            ..
        } = self;
        for d in folders {
            let hash = dir_hash_of(entries, names, d);
            dir_children.insert_unique(hash, d, |&x| dir_hash_of(entries, names, x));
        }
    }

    // -- folded-arena query support --------------------------------------

    /// The contiguous folded UNIQUE-name buffer to `memmem`-scan. Each
    /// distinct name appears once; a hit expands to entries through the
    /// same-name chain (`name_chain`, crate-internal).
    #[inline]
    pub fn folded_bytes(&self) -> &[u8] {
        self.names.folded_haystack()
    }

    /// This entry's folded name (precomputed, shared with every entry bearing
    /// the same name).
    #[inline]
    pub fn folded_name(&self, idx: EntryIdx) -> &[u8] {
        self.names.folded_bytes_of(self.entries.name_id(idx))
    }

    /// The folded name `id`, which [`Self::folded_name`] gives for each entry
    /// bearing it.
    #[inline]
    pub(crate) fn folded_name_of(&self, id: NameId) -> &[u8] {
        self.names.folded_bytes_of(id)
    }

    /// The name `id` as stored, which [`EntryView::name`] gives for each
    /// entry bearing it.
    #[inline]
    pub(crate) fn name_of(&self, id: NameId) -> &[u8] {
        self.names.raw_bytes(id)
    }

    /// Where this entry's folded name sorts among every name of the index
    /// ([`NameStore::name_key`]).
    #[inline]
    pub(crate) fn name_key(&self, idx: EntryIdx) -> u32 {
        self.names.name_key(self.entries.name_id(idx))
    }

    /// The name key of every entry bearing name `id` ([`Self::name_key`]).
    #[inline]
    pub(crate) fn name_key_of(&self, id: NameId) -> u32 {
        self.names.name_key(id)
    }

    /// The interned pairs, indexed by [`NameId`], `folded` ascending: the
    /// scan's merge-walk maps ascending hit offsets to ids with a forward
    /// cursor over this.
    #[inline]
    pub(crate) fn name_pairs(&self) -> &[NamePair] {
        self.names.pairs()
    }

    /// How many live entries bear name `id`: the length of its
    /// [`Self::name_chain`], without walking it.
    #[inline]
    pub(crate) fn name_refcount(&self, id: NameId) -> u32 {
        self.names.refcount(id)
    }

    /// Iterates the live entries bearing name `id` (exact: no staleness
    /// filtering required).
    #[inline]
    pub(crate) fn name_chain(&self, id: NameId) -> NameChain<'_> {
        NameChain {
            entries: &self.entries,
            cur: self.names.chain_head(id),
            left: self.names.refcount(id),
        }
    }

    /// Every live name and its [`Self::name_key_of`], in the order of the
    /// keys, or the reverse order when `descending`
    /// ([`NameStore::by_key`]).
    pub(crate) fn names_by_key(
        &self,
        descending: bool,
    ) -> impl Iterator<Item = (u32, NameId)> + '_ {
        self.names.by_key(descending)
    }

    /// Every entry with no full path that [`Self::has_orphans`] tells of:
    /// those below lost+found, then those in or below a loop of folders,
    /// each at most once.
    pub(crate) fn orphans(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        self.subtree_entries(self.lost_found)
            .chain(self.below_cycles())
    }

    /// The entries in or below a loop of folders that a move closed: a walk
    /// down from each closer, which visits an entry once because the loop
    /// would otherwise take it round forever.
    fn below_cycles(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        let mut stack: Vec<EntryIdx> = self
            .cycle_closers
            .iter()
            .copied()
            .filter(|&idx| self.is_at_or_below(self.entries.parent(idx), idx))
            .collect();
        let mut seen = FxHashSet::default();
        std::iter::from_fn(move || {
            while let Some(idx) = stack.pop() {
                if seen.insert(idx) {
                    stack.extend(self.children(idx));
                    return Some(idx);
                }
            }
            None
        })
    }

    /// Depth-first walk of every live entry strictly under `root` (the scope
    /// directory itself is not yielded, matching `in_scope` semantics). Cost
    /// is proportional to the SUBTREE, not the volume: this is what makes a
    /// folder-scoped query independent of disk size.
    pub(crate) fn subtree_entries(&self, root: EntryIdx) -> SubtreeWalk<'_> {
        self.walk_levels(root, u32::MAX)
    }

    /// [`Self::subtree_entries`] down to the entries whose [`Self::depth`]
    /// is `deepest`: the walk descends no further. An entry with no depth
    /// holds none that has one, so the walk below it is empty.
    pub(crate) fn subtree_to_depth(&self, root: EntryIdx, deepest: u32) -> SubtreeWalk<'_> {
        let depth = if root == self.root {
            Some(0)
        } else {
            self.depth(root)
        };
        let levels = depth.map_or(0, |depth| deepest.saturating_sub(depth));
        self.walk_levels(root, levels)
    }

    /// The walk below `root` down to `levels` folders below it: its children
    /// are the first level.
    fn walk_levels(&self, root: EntryIdx, levels: u32) -> SubtreeWalk<'_> {
        SubtreeWalk {
            entries: &self.entries,
            root,
            cur: if levels == 0 {
                NIL
            } else {
                self.entries.first_child(root)
            },
            level: 1,
            levels,
        }
    }

    pub(crate) fn children(&self, parent: EntryIdx) -> impl Iterator<Item = EntryIdx> + '_ {
        std::iter::successors(
            (self.entries.first_child(parent) != NIL).then(|| self.entries.first_child(parent)),
            |&child| {
                let next = self.entries.next_child(child);
                (next != NIL).then_some(next)
            },
        )
    }

    /// The invariant the child chains must uphold: every live entry with a
    /// parent appears exactly once in that parent's child chain, and chains
    /// contain nothing else. The model-op-tape proptest asserts this after
    /// every applied op.
    #[cfg(test)]
    pub fn child_chains_match_rebuild(&self) -> bool {
        let mut want: FxHashMap<EntryIdx, FxHashSet<EntryIdx>> = FxHashMap::default();
        for idx in self.entries.iter_live() {
            let p = self.entries.parent(idx);
            if p != NIL {
                want.entry(p).or_default().insert(idx);
            }
        }
        for parent in self.entries.iter_live() {
            let mut seen: FxHashSet<EntryIdx> = FxHashSet::default();
            let mut cur = self.entries.first_child(parent);
            while cur != NIL {
                if self.entries.parent(cur) != parent || !seen.insert(cur) {
                    return false; // foreign member or revisit = corrupt chain
                }
                cur = self.entries.next_child(cur);
            }
            if seen != want.remove(&parent).unwrap_or_default() {
                return false;
            }
        }
        want.is_empty()
    }

    /// The invariant [`Self::compute_folder_sizes`] sets up and every later
    /// change keeps: before it runs every folder's size is unknown, and after
    /// it each folder's size is the sum of the known sizes of the files the
    /// child chains reach below it, each once, and its counts how many of
    /// those entries are files and folders. The folder-size proptest asserts
    /// this after every change.
    #[cfg(test)]
    pub fn folder_sizes_match_rebuild(&self) -> bool {
        let rebuilt = |dir: EntryIdx| {
            let mut seen: FxHashSet<EntryIdx> = FxHashSet::from_iter([dir]);
            let mut heads = vec![self.entries.first_child(dir)];
            let mut held = Contents::default();
            while let Some(mut cur) = heads.pop() {
                while cur != NIL {
                    if seen.insert(cur) {
                        let entry = self.entry(cur);
                        if entry.is_dir() {
                            held.counts.folders += 1;
                        } else {
                            held.counts.files += 1;
                            held.size = held.size.wrapping_add(entry.size().unwrap_or(0));
                        }
                        heads.push(self.entries.first_child(cur));
                    }
                    cur = self.entries.next_child(cur);
                }
            }
            held
        };
        self.entries
            .iter_live()
            .filter(|&e| self.entry(e).is_dir())
            .all(|dir| {
                let want = (self.folder_sizes != FolderSizes::Unknown).then(|| rebuilt(dir));
                self.entry(dir).size() == want.map(|want| want.size) && self.contents(dir) == want
            })
    }

    /// The invariant the same-name chains must uphold: walking every name's
    /// chain visits exactly the live entries bearing that name, each once,
    /// as many as the name's refcount, which [`NameChain`] stops at.
    /// The model-op-tape proptest asserts this after every applied op.
    #[cfg(test)]
    pub fn name_chains_match_rebuild(&self) -> bool {
        let mut want: FxHashMap<NameId, FxHashSet<EntryIdx>> = FxHashMap::default();
        for idx in self.entries.iter_live() {
            want.entry(self.entries.name_id(idx))
                .or_default()
                .insert(idx);
        }
        for id in 0..self.names.ids() as NameId {
            let mut seen: FxHashSet<EntryIdx> = FxHashSet::default();
            let mut e = self.names.chain_head(id);
            while e != NIL {
                if !seen.insert(e) {
                    return false; // revisit = corrupt chain
                }
                e = self.entries.next_same(e);
            }
            if seen.len() != self.names.refcount(id) as usize {
                return false;
            }
            if seen != want.remove(&id).unwrap_or_default() {
                return false;
            }
        }
        want.is_empty()
    }
}

/// Depth-first iterator over a directory's live descendants, driven purely
/// by the child chains (no allocation at all: the walk backtracks through
/// parent pointers, so there is no explicit stack).
pub(crate) struct SubtreeWalk<'a> {
    entries: &'a EntryTable,
    root: EntryIdx,
    cur: EntryIdx,
    /// How many folders below `root` `cur` is: 1 for its children.
    level: u32,
    /// The deepest `level` the walk descends to.
    levels: u32,
}

impl Iterator for SubtreeWalk<'_> {
    type Item = EntryIdx;
    fn next(&mut self) -> Option<EntryIdx> {
        if self.cur == NIL {
            return None;
        }
        let yielded = self.cur;
        // Advance: descend first, unless at the deepest level, else next
        // sibling, else climb until a sibling exists or the root is reached.
        let down = if self.level < self.levels {
            self.entries.first_child(yielded)
        } else {
            NIL
        };
        if down != NIL {
            self.cur = down;
            self.level += 1;
        } else {
            let mut at = yielded;
            loop {
                let sib = self.entries.next_child(at);
                if sib != NIL {
                    self.cur = sib;
                    break;
                }
                // A consistent tree climbs back to `root` in as many steps
                // as the walk went down. Needing more means a parent link
                // and a child chain disagree, which only corrupt links give,
                // and climbing on would loop here forever under the index's
                // read lock, which also holds off the journal writer.
                if self.level <= 1 {
                    self.cur = NIL;
                    break;
                }
                at = self.entries.parent(at);
                self.level -= 1;
                if at == self.root || at == NIL {
                    self.cur = NIL;
                    break;
                }
            }
        }
        Some(yielded)
    }
}

/// Iterator over one interned name's live entries (see
/// [`VolumeIndex::name_chain`]).
pub(crate) struct NameChain<'a> {
    entries: &'a EntryTable,
    cur: EntryIdx,
    /// The entries not yet given: the name's refcount ends the chain, so
    /// the walk reads no link of its last entry, which on a real volume
    /// lies in a slot of its own.
    left: u32,
}

impl Iterator for NameChain<'_> {
    type Item = EntryIdx;
    #[inline]
    fn next(&mut self) -> Option<EntryIdx> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let e = self.cur;
        if self.left > 0 {
            self.cur = self.entries.next_same(e);
        }
        Some(e)
    }
}

/// A borrowed view of one entry's fields.
pub struct EntryView<'a> {
    index: &'a VolumeIndex,
    idx: EntryIdx,
}

impl<'a> EntryView<'a> {
    pub fn frn(&self) -> Frn {
        self.index.entries.frn(self.idx)
    }
    pub fn name(&self) -> &'a [u8] {
        self.index
            .names
            .raw_bytes(self.index.entries.name_id(self.idx))
    }
    pub fn folded_name(&self) -> &[u8] {
        self.index.folded_name(self.idx)
    }
    pub fn is_dir(&self) -> bool {
        self.index.entries.flags(self.idx).contains(EntryFlags::DIR)
    }
    /// A file's size, or a folder's [`VolumeIndex::compute_folder_sizes`]
    /// sum. **Owner decision:** every reader gets a folder's sum, a filtered
    /// one too, although it counts files they may not see, because a sum of
    /// only the visible files would cost a walk (DESIGN.md: Visibility).
    pub fn size(&self) -> Option<u64> {
        let s = self.index.entries.size(self.idx);
        (s != SIZE_UNKNOWN).then_some(s)
    }
    /// How many files and folders a folder holds below it, `None` for a file
    /// and while folder sizes are not kept, as its size is unknown then.
    pub fn counts(&self) -> Option<Counts> {
        self.index
            .contents(self.idx)
            .map(|contents| contents.counts)
    }
    pub fn mtime(&self) -> Option<i64> {
        let m = self.index.entries.mtime(self.idx);
        (m != MTIME_UNKNOWN).then_some(m)
    }
    /// The date created, `None` while unknown or while the index holds no
    /// dates created.
    pub fn created(&self) -> Option<i64> {
        let c = self.index.entries.created(self.idx)?;
        (c != MTIME_UNKNOWN).then_some(c)
    }
    /// The date recently changed, a FILETIME of a whole second, `None` while
    /// unknown.
    pub fn change_time(&self) -> Option<i64> {
        self.index.entries.change_time(self.idx).filetime()
    }
    pub fn attributes(&self) -> Attributes {
        self.packed_attributes().unpack(self.is_dir())
    }
    /// The attributes but D, as the query engine tests them.
    pub(crate) fn packed_attributes(&self) -> PackedAttributes {
        self.index.entries.attributes(self.idx)
    }
    pub fn parent(&self) -> EntryIdx {
        self.index.entries.parent(self.idx)
    }
    /// The next entry in this file's hard-link chain, or [`NIL`].
    pub fn next_link(&self) -> EntryIdx {
        self.index.entries.next_link(self.idx)
    }
}
