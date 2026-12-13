//! A result snapshot: the rows of one search, kept after its reply, so a
//! client reads any of them later without searching again (DESIGN.md:
//! Result snapshots).
//!
//! [`ResultRows::into_snapshot`] keeps each volume's rows, which never
//! change after the search, and for a search over several volumes the
//! merged order: one byte for each row naming the volume of the next row,
//! and every [`CHECKPOINT_ROWS`] rows each volume's position. The merge
//! compares the values the indexes hold, so it is made once, a page at a
//! time under the read locks of the volumes the page reads, as a reply's
//! pages are, and a row that could not be sent then is dropped, because a
//! dead slot has no value to compare.
//!
//! [`ResultSnapshot::sort_again`] sorts its rows by another order with no
//! scan, for a new result snapshot, as a search's matches are sorted.
//!
//! [`ResultSnapshot::read`] reads the rows at an offset: it starts at the
//! checkpoint below the offset and replays at most `CHECKPOINT_ROWS - 1`
//! bytes, without reading an index. Each row is checked under its volume's
//! read lock as a page checks it ([`row_folder`]); a row that a page would
//! leave out is [`SnapshotRow::Gone`] and keeps its place, because a client
//! holds rows by their place. An index replaced since the search makes the
//! whole result snapshot gone.
//!
//! [`SnapshotRows::check_matches`] tells an open search whether the files
//! that match it changed since it ran. It tests only the entries the index
//! noted as changed since then, and finds them among the rows by the
//! snapshot's slots, so a check costs what changed, and a check
//! while nothing changed reads no entry.
//!
//! [`ResultSnapshot::update`] makes a new result snapshot of the same search
//! from one whose matches changed, with no scan and no sort: each changed
//! entry leaves its row and, when it matches now, takes its place among the
//! rows by binary search; in the merged order of several volumes it comes
//! after every row, of every volume, that comes before it.
//!
//! A result snapshot keeps no answers about who may see what. Each sort and
//! each read asks its own [`Viewer`] under its first hold of each volume,
//! because a later request can come from another token of the user, or
//! after the folders' permissions changed.

use super::{
    Coverage, IndexedVolume, Live, Reply, ResultRows, RowList, RowView, Viewer, VolumeRows,
    compared_path, insert_sorted, row_folder,
};
use crate::index::store::ChangeMark;
use crate::index::{SeenBy, VolumeIndex};
use crate::query::CompiledQuery;
use crate::query::engine::{IndexChanged, MatchSums, key_found, resolve_scope, sums_of};
use crate::query::order::{OrderFields, SortRecord, compare, compare_paths};
use crate::query::paths::{FolderCopy, ResultNames};
use crate::query::slots::Slots;
use crate::scope::Scope;
use crate::types::{EntryIdx, Frn, SortKey, SortSpec};
use core::cmp::Ordering;
use core::ops::Range;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use std::sync::atomic::{self, AtomicBool};

/// Rows of the merged order between two checkpoints.
const CHECKPOINT_ROWS: usize = 4096;

/// Rows the merge reads under one hold of the locks, as a reply's page.
const MERGE_PAGE_ROWS: usize = 4096;

/// The volumes of the merged order are named by one byte.
const MAX_VOLUMES: usize = u8::MAX as usize + 1;

/// The rows of one search, which a client reads at any offset until the
/// result snapshot is dropped. It never changes after it is made, so its
/// readers share it.
pub struct ResultSnapshot {
    /// Each volume's rows in the result order, the volumes in the order the
    /// search was given them.
    answers: Vec<VolumeRows>,
    /// Which slots each volume's rows name, in the order of `answers`.
    slots: Vec<Slots>,
    /// For a search over several volumes, which volume each row is on.
    order: Option<MergedOrder>,
    total: u64,
    volumes_incomplete: bool,
    metadata_pending: bool,
    writes_partial: bool,
    sums: Option<MatchSums>,
    /// The search's scope folders that their volume's index did not hold,
    /// real folders ([`Self::missing_found`]).
    missing: Vec<String>,
}

/// The merged order of a search over several volumes.
struct MergedOrder {
    /// The volume of each row, in the result order.
    tags: Vec<u8>,
    /// At every [`CHECKPOINT_ROWS`]th row, each volume's next row.
    checkpoints: Vec<Box<[u32]>>,
}

impl MergedOrder {
    /// The merged order whose rows are on the volumes `tags` name, of
    /// `volumes` volumes.
    fn new(tags: Vec<u8>, volumes: usize) -> Self {
        let mut placed = vec![0u32; volumes];
        let mut checkpoints = Vec::with_capacity(tags.len().div_ceil(CHECKPOINT_ROWS));
        for (at, &v) in tags.iter().enumerate() {
            if at % CHECKPOINT_ROWS == 0 {
                checkpoints.push(placed.clone().into_boxed_slice());
            }
            placed[usize::from(v)] += 1;
        }
        Self { tags, checkpoints }
    }
}

/// The slots that `rows` name, up to the last of them, so a changed entry is
/// found among the rows with no pass over them, and the rows are visited in
/// the index's order.
fn row_slots(rows: &RowList) -> Slots {
    let entries = (0..rows.len()).map(|at| rows.get(at).0);
    let count = entries.clone().max().map_or(0, |last| last as usize + 1);
    let mut slots = Slots::new(count);
    for idx in entries {
        slots.insert(idx);
    }
    slots
}

/// The slots of `changed` that are among `rows`, the slots of a volume's
/// rows, so a pass over the rows tests a bit for each, not a hash; `None`
/// when no changed entry is a row.
fn rows_among(rows: &Slots, changed: &FxHashSet<EntryIdx>) -> Option<Slots> {
    let found: Vec<EntryIdx> = (changed.iter().copied())
        .filter(|&idx| rows.contains(idx))
        .collect();
    let last = *found.iter().max()?;
    let mut slots = Slots::new(last as usize + 1);
    for idx in found {
        slots.insert(idx);
    }
    Some(slots)
}

/// A search over more volumes than the merged order can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a result snapshot reaches at most {MAX_VOLUMES} volumes")]
pub struct TooManyVolumes;

/// The result snapshot no longer answers: a volume's index was replaced, or
/// the volume is gone, since the search. A new search answers instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the result snapshot is gone; search again")]
pub struct ResultSnapshotGone;

/// The work ended because `stop` was set: the caller sets it when no one
/// waits for the answer, so nothing is left to keep or send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("stopped: no one waits for the answer")]
pub struct Stopped;

/// Why [`ResultRows::into_snapshot`] kept nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IntoSnapshotError {
    #[error(transparent)]
    TooManyVolumes(#[from] TooManyVolumes),
    #[error(transparent)]
    Stopped(#[from] Stopped),
}

/// Why [`ResultSnapshot::sort_again`] sorted nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SortAgainError {
    #[error(transparent)]
    Gone(#[from] ResultSnapshotGone),
    #[error(transparent)]
    Stopped(#[from] Stopped),
}

/// A row of a result snapshot as a read finds it.
#[derive(Clone, Copy)]
pub enum SnapshotRow<'a> {
    /// The row's file now.
    Row(RowView<'a>),
    /// The file was deleted, moved out of the search's folder, or its
    /// folder has no full path now.
    Gone,
}

impl<V: IndexedVolume> ResultRows<V> {
    /// Keeps every row of this answer as a result snapshot, with the
    /// volumes it reads, in its order. The search asked for every row: no
    /// offset and no limit.
    ///
    /// # Errors
    ///
    /// [`IntoSnapshotError::TooManyVolumes`] for a search over more volumes
    /// than the merged order names, and [`IntoSnapshotError::Stopped`] when
    /// `stop` was set before the merge ended.
    pub fn into_snapshot(
        mut self,
        stop: &AtomicBool,
    ) -> Result<(ResultSnapshot, Vec<V>), IntoSnapshotError> {
        let volumes = self.reply.volumes.len();
        if volumes > MAX_VOLUMES {
            return Err(TooManyVolumes.into());
        }
        let order = (volumes > 1).then(|| self.merge(stop));
        if stop.load(atomic::Ordering::Relaxed) {
            return Err(Stopped.into());
        }
        let total = match &order {
            Some(order) => order.tags.len() as u64,
            None => self.reply.total(),
        };
        let volumes_incomplete = self.volumes_incomplete();
        let metadata_pending = self.metadata_pending();
        let writes_partial = self.writes_partial();
        let answers: Vec<VolumeRows> = self.reply.volumes.into_iter().map(|v| v.answer).collect();
        let snapshot = ResultSnapshot {
            total,
            order,
            volumes_incomplete,
            metadata_pending,
            writes_partial,
            sums: self.sums,
            missing: self.missing,
            slots: answers
                .iter()
                .map(|answer| row_slots(&answer.rows))
                .collect(),
            answers,
        };
        Ok((snapshot, self.volumes))
    }

    /// Walks the merged order once and keeps it, then drops from each
    /// volume's rows those the walk could not send.
    fn merge(&mut self, stop: &AtomicBool) -> MergedOrder {
        let mut kept: Vec<Vec<bool>> = (self.reply.volumes.iter())
            .map(|v| vec![false; v.answer.rows.len()])
            .collect();
        let mut tags = Vec::with_capacity(self.reply.rows_left());
        while !stop.load(atomic::Ordering::Relaxed)
            && self.page_placed(MERGE_PAGE_ROWS, |v, at, _, _| {
                tags.push(u8::try_from(v).expect("into_snapshot checked the volume count"));
                kept[v][at] = true;
                true
            })
        {}
        for (volume, kept) in self.reply.volumes.iter_mut().zip(&kept) {
            volume.answer.rows.retain_kept(kept);
        }
        MergedOrder::new(tags, kept.len())
    }
}

impl ResultSnapshot {
    /// The rows it holds, a gone row counted.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// The bytes its rows and their merged order hold, which `--status`
    /// reports for every result snapshot gozlerd keeps.
    pub fn bytes(&self) -> u64 {
        let rows: u64 = self.answers.iter().map(VolumeRows::bytes).sum();
        let slots: u64 = self.slots.iter().map(Slots::bytes).sum();
        let order = self.order.as_ref().map_or(0, |order| {
            order.tags.capacity()
                + order
                    .checkpoints
                    .iter()
                    .map(|c| size_of_val(&**c))
                    .sum::<usize>()
        });
        rows + slots + order as u64
    }

    /// The order of its rows; `None` when it holds no volume's.
    pub fn sort(&self) -> Option<SortSpec> {
        self.answers.first().map(|answer| answer.sort)
    }

    /// Whether a volume searched was not complete, as
    /// [`ResultRows::volumes_incomplete`] said when it was made.
    pub fn volumes_incomplete(&self) -> bool {
        self.volumes_incomplete
    }

    /// Whether some sizes and dates were unknown when it was made.
    pub fn metadata_pending(&self) -> bool {
        self.metadata_pending
    }

    /// Whether the writes covered only part of the last hour when it was
    /// made.
    pub fn writes_partial(&self) -> bool {
        self.writes_partial
    }

    /// Every match's sums, when the search asked for them.
    pub fn sums(&self) -> Option<MatchSums> {
        self.sums
    }

    /// Whether the index of one of `volumes`, every volume the search was
    /// given, in its order, now holds a scope folder that it did not hold
    /// when the search ran, found as `query`, the search's, finds its
    /// folders: a new search would then find rows below it, which these
    /// rows and their updates never hold. Each such folder costs one lookup
    /// under its volume's read lock.
    pub fn missing_found<V: IndexedVolume>(&self, volumes: &[V], query: &CompiledQuery) -> bool {
        self.missing.iter().any(|real| {
            let mounts = volumes.iter().map(IndexedVolume::mounts);
            let Scope::Folder { volume, folder } = Scope::of(Some(real.as_str()), mounts) else {
                return false;
            };
            let held = volumes[volume].read();
            resolve_scope(&held.index, folder.as_bytes(), query.scope_case()).is_some()
        })
    }

    /// Sorts its rows again by `sort` with no search, from `volumes`: the
    /// volumes [`ResultRows::into_snapshot`] returned, in that order. Each
    /// volume's rows are keyed under one hold of its read lock, sorted
    /// without it, and become rows under a second hold, as a search's
    /// matches do, so [`ResultRows::into_snapshot`] keeps them as a new
    /// result snapshot. The rows are this one's that `viewer` sees: a file
    /// made since the search is missing, and a file deleted since is left
    /// out, because its slot has no value to sort by.
    ///
    /// # Errors
    ///
    /// [`SortAgainError::Gone`] when a volume's index was replaced since the
    /// search, or its entries got new indexes, and
    /// [`SortAgainError::Stopped`] when `stop` was set.
    ///
    /// # Panics
    ///
    /// When `volumes` holds another number of volumes.
    pub fn sort_again<V: IndexedVolume>(
        &self,
        volumes: Vec<V>,
        sort: SortSpec,
        viewer: Viewer<'_>,
        stop: &AtomicBool,
    ) -> Result<ResultRows<V>, SortAgainError> {
        assert_eq!(
            volumes.len(),
            self.answers.len(),
            "a sort gives the volumes of the search"
        );
        let mut answers = Vec::with_capacity(self.answers.len());
        for (volume, answer) in volumes.iter().zip(&self.answers) {
            if stop.load(atomic::Ordering::Relaxed) {
                return Err(Stopped.into());
            }
            // The hold reads every row, so they are in RAM first, as a page's
            // rows are (`SnapshotRows::page`); a copy would double the memory
            // of a broad search's rows.
            answer.rows.touch();
            let (matches, seen_by) = {
                let held = volume.read();
                let index: &VolumeIndex = &held.index;
                if index.instance() != answer.instance {
                    return Err(ResultSnapshotGone.into());
                }
                let seen_by = viewer.seen_by(index);
                let mut records = Vec::with_capacity(answer.rows.len());
                records.extend(
                    (0..answer.rows.len())
                        .map(|at| answer.rows.get(at))
                        .filter(|&(idx, frn)| index.holds(idx, frn) && index.is_seen(idx, &seen_by))
                        .map(|(idx, _)| SortRecord::new(idx)),
                );
                let matches = key_found(index, records, answer.origin(index, sort), &seen_by);
                (matches, seen_by)
            };
            // Without a hold, so the journal does not wait for the sort.
            let ordered = matches.order();
            let rows = ordered.read_rows(&volume.read().index);
            answers.push((rows.map_err(|IndexChanged| ResultSnapshotGone)?, seen_by));
        }
        Ok(ResultRows {
            volumes,
            reply: Reply::new(answers, 0, None),
            sums: self.sums,
            coverage: Coverage {
                volumes_incomplete: self.volumes_incomplete,
                metadata_pending: self.metadata_pending,
                writes_partial: self.writes_partial,
            },
            folders_left_out: super::FoldersLeftOut::default(),
            missing: self.missing.clone(),
        })
    }

    /// A new result snapshot of the same search, `query`, as `viewer` sees
    /// it, with no scan and no sort: these rows updated with the files that
    /// changed since the search, from `volumes`, as [`Self::read`] takes
    /// them. Each changed entry leaves its row, and when it matches now it
    /// takes its place by the result order, so the rows are those a new
    /// search finds, in its order. A match with no full path now is left
    /// out, as the merge of several volumes leaves out a row it cannot send.
    /// The sums and whether the writes cover the hour are read again.
    ///
    /// Each volume's changed entries are tested, and the sums counted from
    /// the slots of its new rows, under one hold of its read lock; its rows
    /// without the changed entries are copied without a hold; a second hold
    /// finds by binary search how many of them come before each match; the
    /// new rows and their merged order are made without a hold. So beside
    /// the changes it costs one copy of the rows and one pass over the slots
    /// they name.
    ///
    /// `None` when only a new search can tell: the search lacked a volume's
    /// entries, sizes or dates, or does now; the rows are sorted by writes,
    /// which change with no note, or by size or counts and hold a folder,
    /// whose totals change with the entries below it; the changed entries
    /// cannot tell, as for [`SnapshotRows::check_matches`]; a folder was
    /// renamed or moved under a path sort; or a volume's index was replaced.
    ///
    /// # Errors
    ///
    /// [`Stopped`] when `stop` was set.
    ///
    /// # Panics
    ///
    /// When `volumes` holds another number of volumes.
    pub fn update<V: IndexedVolume>(
        &self,
        volumes: &[V],
        query: &CompiledQuery,
        viewer: Viewer<'_>,
        stop: &AtomicBool,
    ) -> Result<Option<ResultSnapshot>, Stopped> {
        assert_eq!(
            volumes.len(),
            self.answers.len(),
            "an update gives the volumes of the search"
        );
        let Some(sort) = self.sort() else {
            return Ok(None);
        };
        if self.volumes_incomplete
            || self.metadata_pending
            || matches!(sort.key, SortKey::Writes | SortKey::Written)
        {
            return Ok(None);
        }
        // Under a first hold of each volume: its changed entries, those of
        // them that match now, and the slots of its new rows and their sums.
        let mut firsts: Vec<FirstRead> = Vec::with_capacity(volumes.len());
        let mut placed: Vec<Placed<'_>> = Vec::new();
        let mut writes_partial = false;
        for (v, (volume, answer)) in volumes.iter().zip(&self.answers).enumerate() {
            if stop.load(atomic::Ordering::Relaxed) {
                return Err(Stopped);
            }
            // Copied before the hold, as a page's rows are (`SnapshotRows::page`).
            let mut slots = self.slots[v].clone();
            let held = volume.read();
            let index: &VolumeIndex = &held.index;
            if !held.complete
                || held.metadata_pending
                || (index.has_wide_ids() && !answer.rows.is_wide())
            {
                return Ok(None);
            }
            let Some((entries, paths)) = answer.changed_since(index, query) else {
                return Ok(None);
            };
            // A path sort orders the rows by the folders above them.
            if paths && sort.key == SortKey::Path {
                return Ok(None);
            }
            writes_partial |= index.writes().is_part_of_hour();
            let seen_by = viewer.seen_by(index);
            slots.grow(index.slot_count());
            {
                let mut matches = answer.matches_now(index, query, &seen_by);
                let mut folders = FolderPaths::new(index, &answer.mount_prefix);
                for &idx in &entries {
                    slots.remove(idx);
                    if !matches(idx) {
                        continue;
                    }
                    let Some(folder) = folders.of(index, idx) else {
                        continue;
                    };
                    slots.insert(idx);
                    let volume = answer.mount_prefix.as_bytes();
                    let key = Copied::of(index, idx, volume, folder);
                    placed.push(Placed {
                        volume: v,
                        idx,
                        key,
                    });
                }
            }
            let sums = match answer.sums {
                Some(sums) if entries.is_empty() => sums,
                _ => sums_of(index, slots.iter(), |folder| slots.contains(folder)),
            };
            // The change note can name a descendant without naming the folder
            // whose total it changes.
            if matches!(sort.key, SortKey::Size | SortKey::Files | SortKey::Folders)
                && sums.folders > 0
            {
                return Ok(None);
            }
            firsts.push(FirstRead {
                sums,
                entries,
                slots,
                seen_by,
                changes: index.change_mark(),
                reuse_mark: index.reuse_mark(),
            });
        }

        // Without a hold: the matches in the result order, and each volume's
        // rows without the changed entries'.
        placed.sort_by(|a, b| a.key.order(sort, &b.key, &b.key.folder));
        let gone: Vec<Option<Slots>> = (self.slots.iter().zip(&firsts))
            .map(|(rows, first)| rows_among(rows, &first.entries))
            .collect();
        let kept: Vec<RowList> = (self.answers.iter().zip(&gone).enumerate())
            .map(|(v, (answer, gone))| {
                let more = placed.iter().filter(|entry| entry.volume == v).count();
                answer.rows.without(gone.as_ref(), more)
            })
            .collect();

        // Under a second hold of each volume: how many of its rows come
        // before each match, which places the match among the rows of its
        // own volume, and their sum in the merged order. The matches compare
        // by their values at the first hold, so a row that changed since,
        // whose value is newer than its place, is passed over.
        let mut before: Vec<Vec<usize>> = Vec::with_capacity(volumes.len());
        for ((volume, answer), (rows, first)) in
            (volumes.iter().zip(&self.answers)).zip(kept.iter().zip(&firsts))
        {
            if stop.load(atomic::Ordering::Relaxed) {
                return Err(Stopped);
            }
            let held = volume.read();
            let index: &VolumeIndex = &held.index;
            if index.instance() != answer.instance {
                return Ok(None);
            }
            let Some((since, paths)) = index.changed_since(first.changes) else {
                return Ok(None);
            };
            if paths && sort.key == SortKey::Path {
                return Ok(None);
            }
            let since: FxHashSet<EntryIdx> = since.collect();
            let mut folders =
                (sort.key == SortKey::Path).then(|| FolderPaths::new(index, &answer.mount_prefix));
            let mut from = 0;
            let counts = placed.iter().map(|entry| {
                from = rows_before(from..rows.len(), |at| {
                    let (idx, _) = rows.get(at);
                    if since.contains(&idx) {
                        return None;
                    }
                    let folder = match &mut folders {
                        Some(folders) => folders.of(index, idx)?,
                        None => Vec::new(),
                    };
                    let row = Live {
                        index,
                        idx,
                        volume: answer.mount_prefix.as_bytes(),
                        seen_by: &first.seen_by,
                    };
                    Some(entry.key.order(sort, &row, &folder).is_gt())
                });
                from
            });
            before.push(counts.collect());
        }

        // Without a hold: the new rows, and their merged order, in which a
        // match comes after every row of every volume that comes before it.
        let order = self.order.as_ref().map(|order| {
            let mut next = vec![0; self.answers.len()];
            let mut tags = Vec::with_capacity(order.tags.len() + placed.len());
            for &tag in &order.tags {
                let v = usize::from(tag);
                let (idx, _) = self.answers[v].rows.get(next[v]);
                next[v] += 1;
                if gone[v].as_ref().is_none_or(|gone| !gone.contains(idx)) {
                    tags.push(tag);
                }
            }
            let at: Vec<(usize, u8)> = (placed.iter().enumerate())
                .map(|(i, entry)| {
                    let rows_before: usize = before.iter().map(|counts| counts[i]).sum();
                    let tag =
                        u8::try_from(entry.volume).expect("the merged order names each volume");
                    (rows_before, tag)
                })
                .collect();
            insert_sorted(&mut tags, &at);
            MergedOrder::new(tags, self.answers.len())
        });
        let mut answers = Vec::with_capacity(self.answers.len());
        let mut slots = Vec::with_capacity(self.answers.len());
        let mut sums = MatchSums::default();
        let parts = self.answers.iter().zip(kept.into_iter().zip(firsts));
        for (v, (answer, (mut rows, first))) in parts.enumerate() {
            let at: Vec<(usize, EntryIdx, Frn)> = (placed.iter().zip(&before[v]))
                .filter(|(entry, _)| entry.volume == v)
                .map(|(entry, &at)| (at, entry.idx, entry.key.frn))
                .collect();
            rows.place(&at);
            sums.add(first.sums);
            answers.push(VolumeRows {
                rows,
                instance: answer.instance,
                changes: first.changes,
                reuse_mark: first.reuse_mark,
                scope: answer.scope.clone(),
                past_cut: 0,
                sort,
                sums: Some(first.sums),
                mount_prefix: answer.mount_prefix.clone(),
            });
            slots.push(first.slots);
        }
        Ok(Some(ResultSnapshot {
            total: match &order {
                Some(order) => order.tags.len() as u64,
                None => answers.iter().map(|answer| answer.rows.len() as u64).sum(),
            },
            answers,
            slots,
            order,
            volumes_incomplete: false,
            metadata_pending: false,
            writes_partial,
            sums: Some(sums),
            missing: self.missing.clone(),
        }))
    }

    /// Reads the rows from `offset`, at most `limit` of them, from
    /// `volumes`: the volumes [`ResultRows::into_snapshot`] returned, in
    /// that order. A row `viewer` does not see is [`SnapshotRow::Gone`].
    ///
    /// # Panics
    ///
    /// When `volumes` holds another number of volumes.
    pub fn read<'s, V: IndexedVolume>(
        &'s self,
        volumes: Vec<V>,
        offset: u32,
        limit: Option<u32>,
        viewer: Viewer<'s>,
    ) -> SnapshotRows<'s, V> {
        assert_eq!(
            volumes.len(),
            self.answers.len(),
            "a read gives the volumes of the search"
        );
        let next = u64::from(offset).min(self.total);
        let end = limit.map_or(self.total, |limit| {
            (next + u64::from(limit)).min(self.total)
        });
        let starts: Vec<usize> = match &self.order {
            None => vec![next as usize; self.answers.len()],
            Some(order) => {
                let checkpoint = next as usize / CHECKPOINT_ROWS;
                match order.checkpoints.get(checkpoint) {
                    Some(start) => {
                        let mut starts: Vec<usize> = start.iter().map(|&p| p as usize).collect();
                        for &v in &order.tags[checkpoint * CHECKPOINT_ROWS..next as usize] {
                            starts[usize::from(v)] += 1;
                        }
                        starts
                    }
                    // Past the last row: nothing is read.
                    None => vec![0; self.answers.len()],
                }
            }
        };
        SnapshotRows {
            snapshot: self,
            volumes,
            viewer,
            readers: starts
                .into_iter()
                .map(|next| PlaceReader {
                    next,
                    view: None,
                    scope_memo: FxHashMap::default(),
                    scope: Some(SmallVec::new()),
                })
                .collect(),
            names: ResultNames::default(),
            next,
            end,
            matches_changed: false,
        }
    }

    /// The volume of the row at `at` in the result order.
    fn volume_of(&self, at: u64) -> usize {
        self.order
            .as_ref()
            .map_or(0, |order| usize::from(order.tags[at as usize]))
    }
}

/// One read of a [`ResultSnapshot`], a page at a time with [`Self::page`].
pub struct SnapshotRows<'s, V> {
    snapshot: &'s ResultSnapshot,
    volumes: Vec<V>,
    /// Who the rows are read for.
    viewer: Viewer<'s>,
    readers: Vec<PlaceReader>,
    /// The folders of every row read so far, of every volume.
    names: ResultNames,
    /// The place of the next row in the result order.
    next: u64,
    /// The place after the last row the read sends.
    end: u64,
    /// [`Self::check_matches`] found that the matches changed, or
    /// [`Self::mark_matches_changed`] said so.
    matches_changed: bool,
}

/// One volume's rows as a read reads them.
struct PlaceReader {
    /// The next row of the volume.
    next: usize,
    /// What the read sees of the volume, and the folders of the rows read so
    /// far, both made at the first page that reads the volume. What it sees
    /// is kept, because every page checks that the index keeps its
    /// instance.
    view: Option<(SeenBy, FolderCopy)>,
    /// The page's memo of folders inside or outside the scope.
    scope_memo: FxHashMap<EntryIdx, bool>,
    /// The search's folders that the page's index still holds; `None` when
    /// every one is gone, so every row of the volume is
    /// ([`VolumeRows::live_scope`]).
    scope: Option<SmallVec<[EntryIdx; 1]>>,
}

impl<V: IndexedVolume> SnapshotRows<'_, V> {
    /// The rows the result snapshot holds: the total each page reports.
    pub fn total(&self) -> u64 {
        self.snapshot.total
    }

    /// The rows this read has still to send: what sizes a page.
    pub fn rows_left(&self) -> usize {
        usize::try_from(self.end - self.next).unwrap_or(usize::MAX)
    }

    pub fn volumes_incomplete(&self) -> bool {
        self.snapshot.volumes_incomplete
    }

    pub fn metadata_pending(&self) -> bool {
        self.snapshot.metadata_pending
    }

    pub fn writes_partial(&self) -> bool {
        self.snapshot.writes_partial
    }

    /// Every match's sums, when the search asked for them.
    pub fn sums(&self) -> Option<MatchSums> {
        self.snapshot.sums
    }

    /// Whether [`Self::check_matches`] found that the matches changed, or
    /// [`Self::mark_matches_changed`] said so.
    pub fn matches_changed(&self) -> bool {
        self.matches_changed
    }

    /// Says that the matches changed with no test of the entries, as the
    /// caller finds when a new search would reach other folders than the
    /// result snapshot's search did.
    pub fn mark_matches_changed(&mut self) {
        self.matches_changed = true;
    }

    /// Checks whether the files that match `query`, the query of the search
    /// that made the result snapshot, changed since that search: a file
    /// matches that is no row, or a row no longer matches or names another
    /// file now. Under each volume's read lock it tests only the entries
    /// that changed since the search; with the lock released, it finds them
    /// among the rows by their slots, because the rows' slots are ordinary
    /// memory that Windows may have paged out. A change that the changed
    /// entries cannot tell, such as a renamed folder under a search of full
    /// paths, counts as a change.
    pub fn check_matches(&mut self, query: &CompiledQuery) {
        let snapshot = self.snapshot;
        for (v, volume) in self.volumes.iter().enumerate() {
            let answer = &snapshot.answers[v];
            // Each changed entry and whether it matches now, and those of
            // the matching ones whose slot a new entry took.
            let (now, reused) = {
                let held = volume.read();
                let index: &VolumeIndex = &held.index;
                let Some((entries, _)) = answer.changed_since(index, query) else {
                    self.matches_changed = true;
                    return;
                };
                if entries.is_empty() {
                    continue;
                }
                // The pages that follow reuse what the viewer sees.
                let reader = &mut self.readers[v];
                let guid = volume.mounts().guid;
                reader.begin_page(index, answer, guid, self.viewer, &mut self.names);
                let (seen_by, _) = (reader.view.as_ref()).expect("begin_page asked the viewer");
                let mut matches = answer.matches_now(index, query, seen_by);
                let now: Vec<(EntryIdx, bool)> =
                    entries.into_iter().map(|idx| (idx, matches(idx))).collect();
                let matching: Vec<EntryIdx> = (now.iter())
                    .filter(|(_, m)| *m)
                    .map(|&(idx, _)| idx)
                    .collect();
                (now, answer.reused_among(index, &matching))
            };
            let slots = &snapshot.slots[v];
            for (idx, matches) in now {
                let changed = match (slots.contains(idx), matches) {
                    // A row that still matches, unless a new entry took its
                    // slot since its file ID was read.
                    (true, true) => reused.as_ref().is_none_or(|r| r.contains(&idx)),
                    (false, false) => false,
                    (true, false) | (false, true) => true,
                };
                if changed {
                    self.matches_changed = true;
                    return;
                }
            }
        }
    }

    /// Reads the next page under the read lock of each volume it reads, in
    /// the order the volumes were given, and hands each row to `push` with
    /// the folders it names, until `push` refuses one, the read has no row
    /// left, or it read `page_rows` rows. Returns whether rows are left: a
    /// row `push` refused is read again for the next page.
    ///
    /// # Errors
    ///
    /// [`ResultSnapshotGone`] when a volume's index was replaced since the
    /// search.
    pub fn page(
        &mut self,
        page_rows: usize,
        mut push: impl FnMut(SnapshotRow<'_>, &ResultNames) -> bool,
    ) -> Result<bool, ResultSnapshotGone> {
        let snapshot = self.snapshot;
        let page_end = self.end.min(self.next.saturating_add(page_rows as u64));
        let mut reads = vec![false; self.volumes.len()];
        // The page's rows and the volume of each, copied before any lock is
        // taken: a snapshot is ordinary memory, which Windows may have paged
        // out, and a read of it under a lock makes the journal tail and every
        // other request wait for the disk (DESIGN.md: Answering under load).
        let mut taken = vec![0; self.volumes.len()];
        let tags: Vec<u8> = (self.next..page_end)
            .map(|at| {
                let v = snapshot.volume_of(at);
                reads[v] = true;
                taken[v] += 1;
                u8::try_from(v).expect("into_snapshot checked the volume count")
            })
            .collect();
        let copies: Vec<RowList> = (snapshot.answers.iter().zip(&self.readers).zip(&taken))
            .map(|((answer, reader), &rows)| {
                let mut copy = RowList::Narrow(Vec::new());
                (answer.rows).copy_range(reader.next..reader.next + rows, &mut copy);
                copy
            })
            .collect();
        let mut copied = vec![0; self.volumes.len()];
        let held: Vec<Option<V::Index<'_>>> = self
            .volumes
            .iter()
            .zip(&reads)
            .map(|(volume, &reads)| reads.then(|| volume.read().index))
            .collect();
        let readers = self.readers.iter_mut().zip(&snapshot.answers);
        for (((reader, answer), index), volume) in readers.zip(&held).zip(&self.volumes) {
            let Some(index) = index.as_deref() else {
                continue;
            };
            if index.instance() != answer.instance {
                return Err(ResultSnapshotGone);
            }
            let guid = volume.mounts().guid;
            reader.begin_page(index, answer, guid, self.viewer, &mut self.names);
        }
        for &tag in &tags {
            let v = usize::from(tag);
            let row = copies[v].get(copied[v]);
            copied[v] += 1;
            let reader = &mut self.readers[v];
            let index: &VolumeIndex = held[v].as_deref().expect("the page holds the row's volume");
            let (seen_by, folders) =
                (reader.view.as_mut()).expect("begin_page asked the viewer and made the copy");
            let folder = match &reader.scope {
                None => None,
                Some(scope) => row_folder(
                    index,
                    seen_by,
                    row,
                    scope,
                    &mut reader.scope_memo,
                    folders,
                    &mut self.names,
                ),
            };
            let found = match folder {
                Some(folder) => {
                    let (idx, file_id) = row;
                    let entry = index.entry(idx);
                    SnapshotRow::Row(RowView {
                        folder,
                        name: entry.name(),
                        is_dir: entry.is_dir(),
                        size: entry.size(),
                        mtime: entry.mtime(),
                        created: entry.created(),
                        attributes: entry.attributes(),
                        counts: entry.counts(),
                        file_id,
                        index,
                        idx,
                        seen_by,
                    })
                }
                None => SnapshotRow::Gone,
            };
            if !push(found, &self.names) {
                return Ok(true);
            }
            reader.next += 1;
            self.next += 1;
        }
        Ok(self.next < self.end)
    }
}

/// What the first hold of [`ResultSnapshot::update`] read of one volume.
struct FirstRead {
    /// The entries changed since the search, which leave their rows.
    entries: FxHashSet<EntryIdx>,
    /// The slots of the new rows.
    slots: Slots,
    sums: MatchSums,
    seen_by: SeenBy,
    changes: ChangeMark,
    reuse_mark: u64,
}

/// A changed entry that matches now, which [`ResultSnapshot::update`] places
/// among the rows.
struct Placed<'s> {
    volume: usize,
    idx: EntryIdx,
    key: Copied<'s>,
}

/// What the result order reads of an entry, copied out of its index under
/// one hold of the lock, to compare with the rows of every volume under
/// later holds.
struct Copied<'s> {
    is_dir: bool,
    folded_name: Box<[u8]>,
    name: Box<[u8]>,
    size: Option<u64>,
    mtime: Option<i64>,
    created: Option<i64>,
    frn: Frn,
    parent_frn: Frn,
    volume: &'s [u8],
    /// The folded full path of its folder, which a path sort compares.
    folder: Vec<u8>,
}

impl<'s> Copied<'s> {
    /// Entry `idx` of `index`, on the volume `volume` names, whose folder's
    /// folded full path is `folder`.
    fn of(index: &VolumeIndex, idx: EntryIdx, volume: &'s [u8], folder: Vec<u8>) -> Self {
        let entry = index.entry(idx);
        Copied {
            is_dir: entry.is_dir(),
            folded_name: index.folded_name(idx).into(),
            name: entry.name().into(),
            size: entry.size(),
            mtime: entry.mtime(),
            created: entry.created(),
            frn: entry.frn(),
            parent_frn: index.entry(entry.parent()).frn(),
            volume,
            folder,
        }
    }

    /// Where this entry comes against `other`, whose folder's folded full
    /// path is `other_folder`, in the result order `sort`. A path sort
    /// compares the folders' paths, as the merge of several volumes does,
    /// which within one volume orders them as their ranks do.
    fn order(&self, sort: SortSpec, other: &impl OrderFields, other_folder: &[u8]) -> Ordering {
        match sort.key {
            SortKey::Path => compare_paths(sort.dir, self, &self.folder, other, other_folder),
            _ => compare(sort, self, other),
        }
    }
}

impl OrderFields for Copied<'_> {
    fn is_dir(&self) -> bool {
        self.is_dir
    }
    fn folder_rank(&self) -> u32 {
        unreachable!("an update orders a path sort by compare_paths")
    }
    fn folded_name(&self) -> &[u8] {
        &self.folded_name
    }
    fn size(&self) -> Option<u64> {
        self.size
    }
    fn mtime(&self) -> Option<i64> {
        self.mtime
    }
    fn created(&self) -> Option<i64> {
        self.created
    }
    fn count(&self, _: SortKey) -> Option<u32> {
        None
    }
    fn writes(&self) -> Option<u64> {
        unreachable!("an update refuses a sort by writes")
    }
    fn written(&self) -> Option<u64> {
        unreachable!("an update refuses a sort by writes")
    }
    fn volume(&self) -> &[u8] {
        self.volume
    }
    fn frn(&self) -> Frn {
        self.frn
    }
    fn parent_frn(&self) -> Frn {
        self.parent_frn
    }
    fn name(&self) -> &[u8] {
        &self.name
    }
}

/// The folded full paths of the folders of a volume's entries, read under
/// one hold of its lock, as a path sort compares them.
struct FolderPaths {
    copy: FolderCopy,
    names: ResultNames,
}

impl FolderPaths {
    fn new(index: &VolumeIndex, mount_prefix: &str) -> Self {
        let mut names = ResultNames::default();
        let copy = FolderCopy::new(index, mount_prefix, None, &mut names);
        Self { copy, names }
    }

    /// The folded full path of the folder of `idx`; `None` when it has none.
    fn of(&mut self, index: &VolumeIndex, idx: EntryIdx) -> Option<Vec<u8>> {
        let folder = self.copy.entry_folder(index, idx, &mut self.names)?;
        Some(compared_path(&self.names, folder))
    }
}

/// How many rows of `rows`, places in the result order, come before an
/// entry, counted from the start of the volume's rows: those before
/// `rows.start` do. `comes_before` tells for the row at a place, or gives
/// `None` for a row it cannot compare, such as one that changed since the
/// entry's values were read, which the search passes over. The rows are in
/// the result order, so the search halves them.
fn rows_before(rows: Range<usize>, mut comes_before: impl FnMut(usize) -> Option<bool>) -> usize {
    let (mut low, mut high) = (rows.start, rows.end);
    while low < high {
        let mid = low + (high - low) / 2;
        match (mid..high).find_map(|at| Some((at, comes_before(at)?))) {
            Some((at, true)) => low = at + 1,
            Some((_, false)) | None => high = mid,
        }
    }
    low
}

impl PlaceReader {
    /// Starts a page under `index`'s read lock, which holds the instance of
    /// the search, of the volume whose GUID path is `guid`.
    fn begin_page(
        &mut self,
        index: &VolumeIndex,
        answer: &VolumeRows,
        guid: &str,
        viewer: Viewer<'_>,
        names: &mut ResultNames,
    ) {
        let (_, folders) = self.view.get_or_insert_with(|| {
            (
                viewer.seen_by(index),
                FolderCopy::new(index, &answer.mount_prefix, Some(guid), names),
            )
        });
        folders.forget_missing_paths();
        self.scope_memo.clear();
        self.scope = answer.live_scope(index);
    }
}
