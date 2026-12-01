//! Low-level index storage: the interned name store, the struct-of-arrays
//! entry table, and the FRN → entry map. These carry no policy: [`super::volume`]
//! owns the apply/rename/link rules; this file just stores bytes and columns
//! compactly.
//!
//! Names are INTERNED: most names on a real Windows volume repeat
//! (node_modules alone contributes tens of thousands of copies of
//! `index.js`), so each distinct name is stored once and every entry carries a
//! 4-byte [`NameId`]. Entries sharing a name are linked through a doubly-linked
//! same-name chain (`next_same` / `prev_same` columns, head in the store), which
//! is how a query scan hit over the deduplicated haystack expands back into
//! entries. The chains are kept EXACT (eager O(1) unlink on tombstone), never
//! lazily repaired: a stale singly-linked chain can cycle through reused slots,
//! and an exact chain needs no per-candidate staleness guard at query time.

use super::descriptors::DescriptorId;
use crate::attributes::PackedAttributes;
use crate::types::{EntryIdx, Frn, NIL};
use core::num::NonZeroU32;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// Interned-name handle: an index into the name store's tables.
pub(crate) type NameId = u32;

/// A slice of a `NameStore` byte buffer: byte offset + byte length. Names are
/// capped at 64 KiB (an NTFS component is ≤ 255 UTF-16 units, so ≤ 765 WTF-8
/// bytes) and the arenas are assumed to stay under 2 GiB (bit 31 of `off` is
/// a buffer selector; nothing enforces the bound, `push` truncates if it ever
/// did not hold), so `u32`/`u16` are ample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct NameRef {
    /// Byte offset into the arena. Bit 31 (`RAW_IN_FOLDED`) on a RAW ref means
    /// the raw bytes live in the FOLDED arena (the name folds to itself, so
    /// one copy serves both).
    pub off: u32,
    /// Byte length of the name (excludes the NUL separator).
    pub len: u16,
}

/// Bit 31 of `NameRef::off` on a raw ref: the bytes live in the folded arena.
const RAW_IN_FOLDED: u32 = 1 << 31;

/// One interned name: a handle into the raw and folded buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct NamePair {
    /// Original-case bytes for display and path reconstruction. May carry
    /// [`RAW_IN_FOLDED`] in `off`.
    pub raw: NameRef,
    /// Case-folded bytes for the query scan, always in the folded arena.
    pub folded: NameRef,
}

// Per-entry SoA columns are multiplied by millions of files and per-name
// tables by millions of unique names: a silent layout regression (a widened
// column, `EntryFlags` past a `u8`) costs hundreds of MB on a 10M-file volume
// with no other signal. Pin the sizes.
const _: () = assert!(size_of::<NameRef>() == 8);
const _: () = assert!(size_of::<NamePair>() == 16);
const _: () = assert!(size_of::<EntryFlags>() == 1);
const _: () = assert!(size_of::<PackedAttributes>() == 2);
const _: () = assert!(size_of::<EntryIdx>() == 4);
const _: () = assert!(size_of::<NameId>() == 4);

/// Freshly compacted name storage, with its intern table and ranks, plus the
/// id remap for every kept name. Built by [`NameStore::plan_compact`], applied
/// with [`NameStore::install_compacted`].
pub(crate) struct CompactedNames {
    raw: Vec<u8>,
    folded: Vec<u8>,
    pairs: Vec<NamePair>,
    refcount: Vec<u32>,
    head: Vec<EntryIdx>,
    by_bytes: hashbrown::HashTable<NameId>,
    ranks: NameRanks,
    /// `remap[old_id]` = new id, or [`NIL`] for a dropped (refcount-0) name.
    remap: Vec<NameId>,
}

/// The place of each name's folded bytes among the folded bytes of every
/// name, so a sort compares numbers instead of names. Names whose folded
/// bytes are equal share a rank, because the result order compares folded
/// names.
#[derive(Debug, Default)]
pub(crate) struct NameRanks {
    /// The rank of each name id, from 1; `None` for a name added after the
    /// ranks were made, which [`NameStore::name_key`] places by a binary
    /// search.
    rank: Vec<Option<NonZeroU32>>,
    /// The ranked name ids in rank order. A ranked name that died stays here,
    /// with its bytes zero-filled, until the next merge or compaction.
    by_rank: Vec<NameId>,
    /// Live names without a rank. With `dead_ranked`, the cue to merge the
    /// ranks again ([`NameStore::ranks_stale`]).
    unranked: usize,
    /// Ranked names that died since the ranks were made.
    dead_ranked: usize,
}

/// The interned name store: every distinct name once, in two NUL-separated
/// byte buffers (original-case `raw`, case-folded `folded`), plus per-name
/// tables indexed by [`NameId`].
///
/// NUL cannot occur in an NTFS name, so the separators, and the zero-fill
/// written over a dead name's bytes when its last reference drops, mean a
/// substring search over the contiguous `folded` buffer can never match
/// across a boundary or inside a dead name. `pairs[id].folded.off` is
/// ascending in `id` (appends only grow the buffer and compaction preserves
/// order), which is what lets a scan map hit offsets back to ids with a
/// forward merge-walk instead of a per-hit binary search.
///
/// When a name case-folds to itself (most real-world names do), the raw bytes
/// are NOT stored: the raw ref points into the folded arena via
/// [`RAW_IN_FOLDED`].
#[derive(Debug, Default)]
pub(crate) struct NameStore {
    raw: Vec<u8>,
    folded: Vec<u8>,
    pairs: Vec<NamePair>,
    /// Live references per name; 0 = dead, awaiting compaction.
    refcount: Vec<u32>,
    /// Head of the same-name entry chain (see `EntryTable::next_same`).
    head: Vec<EntryIdx>,
    /// raw bytes → id. Stores only the id (4 bytes/name); key bytes live in
    /// the arenas and are compared through `raw_bytes`.
    by_bytes: hashbrown::HashTable<NameId>,
    /// Dead bytes in `raw` + `folded`, the compaction cue.
    garbage: usize,
    ranks: NameRanks,
}

pub(crate) fn hash_bytes(b: &[u8]) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    b.hash(&mut h);
    h.finish()
}

/// The capacity a column of `len` elements keeps: its length plus ~1.6%
/// headroom (see `NameStore::shrink_with_headroom` for why never to
/// exact-fit).
fn with_headroom(len: usize) -> usize {
    len + len / 64 + 64
}

/// Shrinks a Vec to [`with_headroom`] of its length, by moving it into a
/// fresh allocation. `Vec::shrink_to` reallocates in place, and mimalloc
/// keeps the whole block when the new size is at least half the old one
/// (`mi_realloc`), so a column with an eighth of slack would keep all of it
/// while its capacity, which `--status` reports, said less.
pub(crate) fn shrink_vec<T>(v: &mut Vec<T>) {
    let target = with_headroom(v.len());
    if v.capacity() > target {
        let mut fresh = Vec::with_capacity(target);
        fresh.append(v);
        *v = fresh;
    }
}

/// The capacity a buffer of `len` elements grows to when it lacks room for
/// `additional` more: an eighth more instead of `Vec`'s doubling, because
/// once live growth passes the headroom [`shrink_vec`] leaves, doubling would
/// pin up to twice the buffer's size for the daemon's lifetime. Growth stays
/// amortized O(1).
fn eighth_capacity(len: usize, additional: usize) -> usize {
    len + additional.max(len / 8 + 64)
}

/// Makes room for `additional` more elements in place, to
/// [`eighth_capacity`]. A journal batch normally finds the room made off the
/// write lock ([`grown_vec`]), so this growth under the lock is the fallback
/// for a batch that needs more than its [`super::volume::Room`] counted.
fn reserve_eighth<T>(v: &mut Vec<T>, additional: usize) {
    if v.capacity() - v.len() < additional {
        v.reserve_exact(eighth_capacity(v.len(), additional) - v.len());
    }
}

/// A copy of `v` with room for `additional` more elements, at the capacity
/// [`reserve_eighth`] would give it, made while searches keep reading.
/// `None` when `v` has the room, or when the allocation fails: the batch then
/// grows `v` in place, as it would without this copy.
fn grown_vec<T: Copy>(v: &Vec<T>, additional: usize) -> Option<Vec<T>> {
    if v.capacity() - v.len() >= additional {
        return None;
    }
    let mut grown = Vec::new();
    grown
        .try_reserve_exact(eighth_capacity(v.len(), additional))
        .ok()?;
    grown.extend_from_slice(v);
    Some(grown)
}

/// [`grown_vec`] for a hash map: a new map with room for `additional` more
/// keys, built at that size and filled from `m`, so the rehash that the map
/// would do on its next insert runs while searches keep reading.
pub(crate) fn grown_map<K, V>(m: &FxHashMap<K, V>, additional: usize) -> Option<FxHashMap<K, V>>
where
    K: Clone + Eq + core::hash::Hash,
    V: Clone,
{
    if m.capacity() - m.len() >= additional {
        return None;
    }
    let mut grown = FxHashMap::default();
    grown.try_reserve(m.len() + additional).ok()?;
    grown.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
    Some(grown)
}

/// Grows the buffers of one part of the index, `S`, one buffer at a time,
/// for `super::volume::make_room`. A trait, because each owner lists its
/// buffers of many element types, and a closure cannot be generic over them.
pub(crate) trait Grow<S> {
    /// `grown` reads `S` while searches keep reading and returns a larger
    /// copy of one buffer, or `None` when it has room; the copy then replaces
    /// the buffer that `get_mut` names, under the exclusive lock.
    fn buffer<B>(
        &self,
        grown: impl FnOnce(&S) -> Option<B>,
        get_mut: impl FnOnce(&mut S) -> &mut B,
    );
}

/// [`Vec::push`] that grows by [`reserve_eighth`].
fn push_eighth<T>(v: &mut Vec<T>, value: T) {
    reserve_eighth(v, 1);
    v.push(value);
}

/// Where an entry compaction's `remap` moved `idx`; [`NIL`] stays [`NIL`].
pub(crate) fn moved(remap: &[EntryIdx], idx: EntryIdx) -> EntryIdx {
    if idx == NIL { NIL } else { remap[idx as usize] }
}

/// Moves each live slot of `column` to its place in `remap`, through `map`,
/// and drops the rest. A slot only moves down, so one forward pass is safe.
fn compact_column<T: Copy>(
    column: &mut Vec<T>,
    remap: &[EntryIdx],
    live: usize,
    map: impl Fn(T) -> T,
) {
    for (old, &new) in remap.iter().enumerate() {
        if new != NIL {
            column[new as usize] = map(column[old]);
        }
    }
    column.truncate(live);
}

/// `NameStore::raw_bytes` over explicit tables: the intern table's rehash
/// closures need to hash names while `by_bytes` is mutably borrowed, so they
/// borrow the byte tables disjointly and go through this.
fn raw_bytes_in<'a>(
    pairs: &'a [NamePair],
    raw: &'a [u8],
    folded: &'a [u8],
    id: NameId,
) -> &'a [u8] {
    let r = pairs[id as usize].raw;
    let buf = if r.off & RAW_IN_FOLDED != 0 {
        folded
    } else {
        raw
    };
    let off = (r.off & !RAW_IN_FOLDED) as usize;
    &buf[off..off + r.len as usize]
}

impl NameStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Number of name ids ever allocated (live + dead-awaiting-compaction).
    #[cfg(test)]
    pub(crate) fn ids(&self) -> usize {
        self.pairs.len()
    }

    /// Interns `name`, bumping its refcount (creating it on first sight).
    /// Panics only if `name` exceeds 64 KiB, which no NTFS component can.
    pub(crate) fn intern(&mut self, name: &[u8]) -> NameId {
        let hash = hash_bytes(name);
        if let Some(&id) = self.by_bytes.find(hash, |&id| self.raw_bytes(id) == name) {
            self.refcount[id as usize] += 1;
            return id;
        }

        let folded_bytes = crate::fold::fold_accents(name);
        let folded = Self::push(&mut self.folded, &folded_bytes);
        let raw = if folded_bytes.as_slice() == name {
            NameRef {
                off: folded.off | RAW_IN_FOLDED,
                len: folded.len,
            }
        } else {
            Self::push(&mut self.raw, name)
        };

        let id = self.pairs.len() as NameId;
        push_eighth(&mut self.pairs, NamePair { raw, folded });
        push_eighth(&mut self.refcount, 1);
        push_eighth(&mut self.head, NIL);
        push_eighth(&mut self.ranks.rank, None);
        self.ranks.unranked += 1;
        let Self {
            by_bytes,
            pairs,
            raw: raw_buf,
            folded: folded_buf,
            ..
        } = self;
        by_bytes.insert_unique(hash, id, |&i| {
            hash_bytes(raw_bytes_in(pairs, raw_buf, folded_buf, i))
        });
        id
    }

    fn push(buf: &mut Vec<u8>, bytes: &[u8]) -> NameRef {
        let len = u16::try_from(bytes.len())
            .expect("every name source caps a name at 255 UTF-16 units, far below 64 KiB");
        let off = buf.len() as u32;
        reserve_eighth(buf, bytes.len() + 1);
        buf.extend_from_slice(bytes);
        buf.push(0);
        NameRef { off, len }
    }

    /// The raw (original-case) bytes of `id`.
    #[inline]
    pub(crate) fn raw_bytes(&self, id: NameId) -> &[u8] {
        raw_bytes_in(&self.pairs, &self.raw, &self.folded, id)
    }

    /// The folded bytes of `id`.
    #[inline]
    pub(crate) fn folded_bytes_of(&self, id: NameId) -> &[u8] {
        let r = self.pairs[id as usize].folded;
        &self.folded[r.off as usize..r.off as usize + r.len as usize]
    }

    /// The whole folded buffer, for a contiguous query scan.
    #[inline]
    pub(crate) fn folded_haystack(&self) -> &[u8] {
        &self.folded
    }

    /// All interned pairs, indexed by id; `folded.off` ascending. The scan's
    /// merge-walk indexes this directly.
    #[inline]
    pub(crate) fn pairs(&self) -> &[NamePair] {
        &self.pairs
    }

    #[inline]
    pub(crate) fn chain_head(&self, id: NameId) -> EntryIdx {
        self.head[id as usize]
    }

    /// How many live entries bear name `id`.
    #[inline]
    pub(crate) fn refcount(&self, id: NameId) -> u32 {
        self.refcount[id as usize]
    }

    #[inline]
    pub(crate) fn set_chain_head(&mut self, id: NameId, e: EntryIdx) {
        self.head[id as usize] = e;
    }

    /// Drops one reference to `id`. When the last reference goes, the name's
    /// bytes are zero-filled (so the scan can never match them), the intern
    /// entry is removed (so the id can never be returned again), and the
    /// bytes are accounted as garbage for the compaction trigger.
    pub(crate) fn release(&mut self, id: NameId) {
        let i = id as usize;
        debug_assert!(self.refcount[i] > 0, "release of a dead name");
        self.refcount[i] -= 1;
        if self.refcount[i] > 0 {
            return;
        }
        debug_assert!(
            self.head[i] == NIL,
            "a name died while entries still chain to it"
        );
        let pair = self.pairs[i];
        let hash = hash_bytes(self.raw_bytes(id));
        if let Ok(entry) = self.by_bytes.find_entry(hash, |&cand| cand == id) {
            entry.remove();
        }
        match self.ranks.rank[i] {
            None => self.ranks.unranked -= 1,
            Some(_) => self.ranks.dead_ranked += 1,
        }
        // Zero the folded bytes (the scan haystack) and, if separately
        // stored, the raw bytes. Garbage counts both plus separators.
        let f = pair.folded;
        for b in &mut self.folded[f.off as usize..f.off as usize + f.len as usize] {
            *b = 0;
        }
        self.garbage += f.len as usize + 1;
        if pair.raw.off & RAW_IN_FOLDED == 0 {
            let r = pair.raw;
            for b in &mut self.raw[r.off as usize..r.off as usize + r.len as usize] {
                *b = 0;
            }
            self.garbage += r.len as usize + 1;
        }
    }

    /// `true` once the buffers exceed 8 KiB and dead bytes exceed 25% of
    /// them, the compaction cue.
    pub(crate) fn should_compact(&self) -> bool {
        let total = self.raw.len() + self.folded.len();
        total > 8192 && self.garbage * 4 > total
    }

    /// Builds compacted storage keeping only live (refcount > 0) names, in id
    /// order, WITHOUT mutating `self`: the copy and the intern table are the
    /// whole cost of a compaction and must not run while queries are blocked.
    /// `ranks` are this store's ranks or a merge of them from
    /// [`Self::plan_ranks`]; the compaction moves them to the new ids and
    /// drops the dead names from their order. The caller applies the result
    /// with [`Self::install_compacted`].
    pub(crate) fn plan_compact(&self, ranks: &NameRanks) -> CompactedNames {
        let live = self.refcount.iter().filter(|&&c| c > 0).count();
        // With the headroom `shrink_vec` leaves, so the next new name does
        // not grow every table at once.
        let mut c = CompactedNames {
            raw: Vec::with_capacity(with_headroom(self.raw.len().saturating_sub(self.garbage))),
            folded: Vec::with_capacity(self.folded.len()),
            pairs: Vec::with_capacity(with_headroom(live)),
            refcount: Vec::with_capacity(with_headroom(live)),
            head: Vec::with_capacity(with_headroom(live)),
            by_bytes: hashbrown::HashTable::with_capacity(with_headroom(live)),
            ranks: NameRanks {
                rank: Vec::with_capacity(with_headroom(live)),
                by_rank: Vec::with_capacity(ranks.by_rank.len() - ranks.dead_ranked),
                unranked: 0,
                dead_ranked: 0,
            },
            remap: vec![NIL; self.pairs.len()],
        };
        for (i, &rc) in self.refcount.iter().enumerate() {
            if rc == 0 {
                continue;
            }
            let pair = self.pairs[i];
            let folded = Self::push(&mut c.folded, self.folded_bytes_of(i as NameId));
            let raw = if pair.raw.off & RAW_IN_FOLDED != 0 {
                NameRef {
                    off: folded.off | RAW_IN_FOLDED,
                    len: folded.len,
                }
            } else {
                Self::push(&mut c.raw, self.raw_bytes(i as NameId))
            };
            let id = c.pairs.len() as NameId;
            c.remap[i] = id;
            c.pairs.push(NamePair { raw, folded });
            c.refcount.push(rc);
            c.head.push(self.head[i]);
            c.ranks.rank.push(ranks.rank[i]);
            c.ranks.unranked += usize::from(ranks.rank[i].is_none());
            let hash = hash_bytes(self.raw_bytes(i as NameId));
            let (pairs, raw, folded) = (&c.pairs, &c.raw, &c.folded);
            c.by_bytes.insert_unique(hash, id, |&i| {
                hash_bytes(raw_bytes_in(pairs, raw, folded, i))
            });
        }
        c.ranks.by_rank.extend(
            ranks
                .by_rank
                .iter()
                .map(|&id| c.remap[id as usize])
                .filter(|&id| id != NIL),
        );
        c
    }

    /// Installs storage built by [`Self::plan_compact`], returning the id
    /// remap (`remap[old_id]` = new id or [`NIL`]). The caller must rewrite
    /// every entry's name id through it. Only buffer swaps: `c` is left
    /// holding the old storage, for the caller to free after the lock. The
    /// plan is valid only if the store has not changed since it was built
    /// (see [`super::volume::VolumeIndex::plan_compaction`]).
    pub(crate) fn install_compacted(&mut self, c: &mut CompactedNames) -> Vec<NameId> {
        std::mem::swap(&mut self.raw, &mut c.raw);
        std::mem::swap(&mut self.folded, &mut c.folded);
        std::mem::swap(&mut self.pairs, &mut c.pairs);
        std::mem::swap(&mut self.refcount, &mut c.refcount);
        std::mem::swap(&mut self.head, &mut c.head);
        std::mem::swap(&mut self.by_bytes, &mut c.by_bytes);
        std::mem::swap(&mut self.ranks, &mut c.ranks);
        self.garbage = 0;
        std::mem::take(&mut c.remap)
    }

    /// Whether names added since the ranks were made, or ranked names that
    /// died since, pass 0.1 % of the names. Each unranked name costs a search
    /// a binary search, which steps over each dead name it meets.
    pub(crate) fn ranks_stale(&self) -> bool {
        let NameRanks {
            by_rank,
            unranked,
            dead_ranked,
            ..
        } = &self.ranks;
        let names = by_rank.len() - dead_ranked + unranked;
        unranked.max(dead_ranked) * 1000 > names
    }

    /// Ranks every live name, WITHOUT mutating `self`, so searches keep
    /// reading while it runs: sorts only the unranked names, and merges them
    /// into the rank order without the dead names. The caller installs the
    /// result with [`Self::install_ranks`], or through
    /// [`Self::plan_compact`], while the store has not changed.
    pub(crate) fn plan_ranks(&self) -> NameRanks {
        use rayon::slice::ParallelSliceMut;
        let live = |id: NameId| self.refcount[id as usize] > 0;
        let folded = |id: NameId| self.folded_bytes_of(id);
        let mut added: Vec<NameId> = (0..self.pairs.len() as NameId)
            .filter(|&id| self.ranks.rank[id as usize].is_none() && live(id))
            .collect();
        added.par_sort_unstable_by(|&a, &b| folded(a).cmp(folded(b)));

        let live_ranked = self.ranks.by_rank.len() - self.ranks.dead_ranked;
        let mut by_rank = Vec::with_capacity(live_ranked + added.len());
        let mut ranked = self
            .ranks
            .by_rank
            .iter()
            .copied()
            .filter(|&id| live(id))
            .peekable();
        for id in added {
            while let Some(below) = ranked.next_if(|&r| folded(r) <= folded(id)) {
                by_rank.push(below);
            }
            by_rank.push(id);
        }
        by_rank.extend(ranked);

        // With the headroom `shrink_vec` leaves, so the next intern does not
        // copy the whole column under the write lock.
        let names = self.pairs.len();
        let mut rank = Vec::with_capacity(with_headroom(names));
        rank.resize(names, None);
        let mut current = 0u32;
        let mut previous: Option<&[u8]> = None;
        for &id in &by_rank {
            if previous != Some(folded(id)) {
                current += 1;
                previous = Some(folded(id));
            }
            rank[id as usize] = NonZeroU32::new(current);
        }
        NameRanks {
            rank,
            by_rank,
            ..NameRanks::default()
        }
    }

    /// Installs ranks built by [`Self::plan_ranks`] and returns the old
    /// ones, for the caller to free after the lock. The ranks are valid only
    /// if the store has not changed since they were built.
    pub(crate) fn install_ranks(&mut self, ranks: NameRanks) -> NameRanks {
        std::mem::replace(&mut self.ranks, ranks)
    }

    /// The ranks as they are, for a compaction that does not merge them.
    pub(crate) fn ranks(&self) -> &NameRanks {
        &self.ranks
    }

    /// Where the folded bytes of live name `id` sort among every name's, as
    /// one number: 2 × its rank for a ranked name. An unranked name takes
    /// 2 × r when its folded bytes equal those of the nearest live ranked name
    /// not greater than them, whose rank is r, and 2 × r + 1 when they are
    /// greater, with r = 0 when there is no such name. So a smaller key always
    /// means smaller folded bytes, and unranked names between the same two
    /// ranked names share a key.
    ///
    /// A key fits in a `u32`: every name takes at least its NUL in the folded
    /// arena, which stays under 2 GiB, so a rank stays under 2^31.
    pub(crate) fn name_key(&self, id: NameId) -> u32 {
        if let Some(rank) = self.ranks.rank[id as usize] {
            return 2 * rank.get();
        }
        let folded = self.folded_bytes_of(id);
        let order = &self.ranks.by_rank;
        let live = |at: usize| self.refcount[order[at] as usize] > 0;
        // Every live name before `lo` is not greater than `folded`, and every
        // live name from `hi` on is greater. A dead name's bytes are zero, so
        // the search steps over it to the next live name.
        let (mut lo, mut hi) = (0, order.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match (mid..hi).find(|&at| live(at)) {
                Some(at) if self.folded_bytes_of(order[at]) <= folded => lo = at + 1,
                _ => hi = mid,
            }
        }
        match (0..lo).rev().find(|&at| live(at)).map(|at| order[at]) {
            Some(below) => {
                let equal = self.folded_bytes_of(below) == folded;
                let rank =
                    self.ranks.rank[below as usize].expect("the rank order holds ranked names");
                2 * rank.get() + u32::from(!equal)
            }
            None => 1,
        }
    }

    /// Every live name and its [`Self::name_key`], in the order of the keys,
    /// or the reverse order when `descending`, so names whose keys are equal
    /// follow each other. The ranked names come in rank order. The unranked
    /// names are keyed and sorted first, a binary search each, so the walk
    /// is in order whatever their number.
    pub(crate) fn by_key(&self, descending: bool) -> NamesByKey<'_> {
        let mut unranked: Vec<(u32, NameId)> = Vec::new();
        if self.ranks.unranked > 0 {
            unranked.extend(
                (0..self.pairs.len() as NameId)
                    .filter(|&id| {
                        self.ranks.rank[id as usize].is_none() && self.refcount[id as usize] > 0
                    })
                    .map(|id| (self.name_key(id), id)),
            );
            unranked.sort_unstable();
        }
        NamesByKey {
            store: self,
            ranked: self.ranks.by_rank.iter(),
            unranked: unranked.into_iter(),
            descending,
            next_ranked: None,
            next_unranked: None,
        }
    }

    pub(crate) fn raw_mem(&self) -> ComponentBytes {
        ComponentBytes::of_vec(&self.raw)
    }

    pub(crate) fn folded_mem(&self) -> ComponentBytes {
        ComponentBytes::of_vec(&self.folded)
    }

    /// Per-name table bytes (pairs + refcounts + chain heads + ranks + intern
    /// table).
    pub(crate) fn tables_mem(&self) -> ComponentBytes {
        ComponentBytes::of_vec(&self.pairs)
            + ComponentBytes::of_vec(&self.refcount)
            + ComponentBytes::of_vec(&self.head)
            + ComponentBytes::of_vec(&self.ranks.rank)
            + ComponentBytes::of_vec(&self.ranks.by_rank)
            + ComponentBytes::of_hash_table::<NameId>(self.by_bytes.len(), self.by_bytes.capacity())
    }

    /// Rewrites every chain head through an entry compaction's `remap`
    /// ([`EntryTable::compact`]).
    pub(crate) fn remap_heads(&mut self, remap: &[EntryIdx]) {
        for head in &mut self.head {
            *head = moved(remap, *head);
        }
    }

    /// Returns growth slack to the OS, keeping ~1.6% headroom. Called once
    /// post-bootstrap: the buffers grew by [`reserve_eighth`], so up to a
    /// ninth of their allocation, and all of the intern table's power-of-two
    /// overshoot, can be slack. NOT an exact-fit shrink: a Vec shrunk to
    /// exactly its length reallocates, copying the whole buffer, on the very
    /// next journal append. The headroom absorbs live churn instead.
    pub(crate) fn shrink_with_headroom(&mut self) {
        shrink_vec(&mut self.raw);
        shrink_vec(&mut self.folded);
        shrink_vec(&mut self.pairs);
        shrink_vec(&mut self.refcount);
        shrink_vec(&mut self.head);
        shrink_vec(&mut self.ranks.rank);
        let Self {
            by_bytes,
            pairs,
            raw,
            folded,
            ..
        } = self;
        by_bytes.shrink_to_fit(|&id| hash_bytes(raw_bytes_in(pairs, raw, folded, id)));
    }

    /// Makes room through `grow` for `names` new names of `bytes` bytes in
    /// all, each buffer that lacks it in turn, as [`Self::intern`] would grow
    /// them.
    pub(crate) fn grow_buffers(grow: &impl Grow<Self>, names: usize, bytes: usize) {
        grow.buffer(|s| grown_vec(&s.raw, bytes), |s| &mut s.raw);
        grow.buffer(|s| grown_vec(&s.folded, bytes), |s| &mut s.folded);
        grow.buffer(|s| grown_vec(&s.pairs, names), |s| &mut s.pairs);
        grow.buffer(|s| grown_vec(&s.refcount, names), |s| &mut s.refcount);
        grow.buffer(|s| grown_vec(&s.head, names), |s| &mut s.head);
        grow.buffer(|s| grown_vec(&s.ranks.rank, names), |s| &mut s.ranks.rank);
        grow.buffer(|s| s.grown_intern_table(names), |s| &mut s.by_bytes);
    }

    /// A new intern table with room for `names` more, filled from
    /// `by_bytes`, or `None` when it has the room or the allocation fails.
    fn grown_intern_table(&self, names: usize) -> Option<hashbrown::HashTable<NameId>> {
        if self.by_bytes.capacity() - self.by_bytes.len() >= names {
            return None;
        }
        let hash = |&id: &NameId| hash_bytes(self.raw_bytes(id));
        let mut grown = hashbrown::HashTable::new();
        grown.try_reserve(self.by_bytes.len() + names, hash).ok()?;
        for &id in self.by_bytes.iter() {
            grown.insert_unique(hash(&id), id, hash);
        }
        Some(grown)
    }
}

/// The walk of [`NameStore::by_key`]: the live ranked names and the sorted
/// unranked ones, merged by their keys from the front or from the back.
pub(crate) struct NamesByKey<'a> {
    store: &'a NameStore,
    ranked: std::slice::Iter<'a, NameId>,
    unranked: std::vec::IntoIter<(u32, NameId)>,
    descending: bool,
    /// The next name of each part, already taken from it.
    next_ranked: Option<(u32, NameId)>,
    next_unranked: Option<(u32, NameId)>,
}

impl Iterator for NamesByKey<'_> {
    type Item = (u32, NameId);

    fn next(&mut self) -> Option<(u32, NameId)> {
        if self.next_ranked.is_none() {
            // A ranked name that died stays in the rank order.
            let store = self.store;
            let live = |id: &&NameId| store.refcount[**id as usize] > 0;
            let id = if self.descending {
                self.ranked.rfind(live)
            } else {
                self.ranked.find(live)
            };
            self.next_ranked = id.map(|&id| (store.name_key(id), id));
        }
        if self.next_unranked.is_none() {
            self.next_unranked = if self.descending {
                self.unranked.next_back()
            } else {
                self.unranked.next()
            };
        }
        let ranked_first = match (self.next_ranked, self.next_unranked) {
            (Some((ranked, _)), Some((unranked, _))) => {
                if self.descending {
                    ranked >= unranked
                } else {
                    ranked <= unranked
                }
            }
            (ranked, _) => ranked.is_some(),
        };
        if ranked_first {
            self.next_ranked.take()
        } else {
            self.next_unranked.take()
        }
    }
}

/// Heap bytes one index component holds. `used` is what the live data needs;
/// `allocated` is what the component actually reserved (capacity), so
/// `allocated - used` is reclaimable slack. Both count heap payload only, not
/// the struct headers (a few dozen bytes against hundreds of MB).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComponentBytes {
    pub used: u64,
    pub allocated: u64,
}

impl ComponentBytes {
    pub(crate) fn of_vec<T>(v: &Vec<T>) -> Self {
        let w = size_of::<T>() as u64;
        ComponentBytes {
            used: v.len() as u64 * w,
            allocated: v.capacity() as u64 * w,
        }
    }

    /// Estimates a hashbrown table of `len` buckets of `T` and the usable
    /// `capacity` it reports. hashbrown allocates power-of-two bucket arrays
    /// at 7/8 max load, and each bucket holds a `T`, padded, plus 1 control
    /// byte. An estimate, but within ~2x of truth is enough to rank the table
    /// against the other components.
    pub(crate) fn of_hash_table<T>(len: usize, capacity: usize) -> Self {
        let buckets = ((capacity as u64 * 8) / 7).next_power_of_two();
        let per_bucket = (size_of::<T>() + 1) as u64;
        ComponentBytes {
            used: len as u64 * per_bucket,
            allocated: buckets * per_bucket,
        }
    }
}

impl core::ops::Add for ComponentBytes {
    type Output = ComponentBytes;
    fn add(self, other: ComponentBytes) -> ComponentBytes {
        ComponentBytes {
            used: self.used + other.used,
            allocated: self.allocated + other.allocated,
        }
    }
}

/// Per-entry flag bits.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct EntryFlags(u8);

impl EntryFlags {
    pub(crate) const DIR: EntryFlags = EntryFlags(1 << 0);
    /// The slot is dead and on the free list.
    pub(crate) const TOMBSTONE: EntryFlags = EntryFlags(1 << 1);
    /// A parent stand-in created before its real record was seen; carries a
    /// synthetic name until the real record fills it in.
    pub(crate) const PLACEHOLDER: EntryFlags = EntryFlags(1 << 2);

    pub(crate) const EMPTY: EntryFlags = EntryFlags(0);

    #[inline]
    pub(crate) fn contains(self, other: EntryFlags) -> bool {
        self.0 & other.0 == other.0
    }

    #[inline]
    #[must_use]
    pub(crate) fn with(self, other: EntryFlags, on: bool) -> EntryFlags {
        if on {
            EntryFlags(self.0 | other.0)
        } else {
            EntryFlags(self.0 & !other.0)
        }
    }
}

impl core::fmt::Debug for EntryFlags {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut parts = Vec::new();
        for (bit, name) in [
            (Self::DIR, "DIR"),
            (Self::TOMBSTONE, "TOMBSTONE"),
            (Self::PLACEHOLDER, "PLACEHOLDER"),
        ] {
            if self.contains(bit) {
                parts.push(name);
            }
        }
        write!(f, "EntryFlags({})", parts.join("|"))
    }
}

/// Sentinel size meaning "unknown" (not yet enriched from FILE_LAYOUT / stat).
pub(crate) const SIZE_UNKNOWN: u64 = u64::MAX;
/// Sentinel mtime meaning "unknown".
pub(crate) const MTIME_UNKNOWN: i64 = i64::MIN;

/// The width of a volume's file IDs, which its filesystem decides: NTFS IDs
/// fit in 64 bits, keyed by their record number, and ReFS IDs take 128 bits,
/// whose low bytes repeat across folders, so they are keyed whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdWidth {
    Narrow,
    Wide,
}

/// The entries' file IDs: `u64`s for an index of [`IdWidth::Narrow`] IDs,
/// so an NTFS index never pays for the wider ID, and `u128`s for one of
/// [`IdWidth::Wide`] IDs. A narrow column that is given a wide ID, which
/// only corrupt data holds, widens rather than lose its high half.
#[derive(Debug)]
enum FrnColumn {
    Narrow(Vec<u64>),
    Wide(Vec<u128>),
}

impl Default for FrnColumn {
    fn default() -> Self {
        FrnColumn::Narrow(Vec::new())
    }
}

impl FrnColumn {
    fn len(&self) -> usize {
        match self {
            FrnColumn::Narrow(v) => v.len(),
            FrnColumn::Wide(v) => v.len(),
        }
    }

    #[inline]
    fn get(&self, i: usize) -> Frn {
        match self {
            FrnColumn::Narrow(v) => Frn(v[i].into()),
            FrnColumn::Wide(v) => Frn(v[i]),
        }
    }

    fn set(&mut self, i: usize, frn: Frn) {
        self.widen_for(frn);
        match self {
            FrnColumn::Narrow(v) => v[i] = narrow(frn),
            FrnColumn::Wide(v) => v[i] = frn.0,
        }
    }

    fn push(&mut self, frn: Frn) {
        self.widen_for(frn);
        match self {
            FrnColumn::Narrow(v) => push_eighth(v, narrow(frn)),
            FrnColumn::Wide(v) => push_eighth(v, frn.0),
        }
    }

    fn compact(&mut self, remap: &[EntryIdx], live: usize) {
        match self {
            FrnColumn::Narrow(v) => compact_column(v, remap, live, |id| id),
            FrnColumn::Wide(v) => compact_column(v, remap, live, |id| id),
        }
    }

    /// [`grown_vec`] of the column, of the same width.
    fn grown(&self, additional: usize) -> Option<FrnColumn> {
        match self {
            FrnColumn::Narrow(v) => grown_vec(v, additional).map(FrnColumn::Narrow),
            FrnColumn::Wide(v) => grown_vec(v, additional).map(FrnColumn::Wide),
        }
    }

    fn widen_for(&mut self, frn: Frn) {
        if let FrnColumn::Narrow(v) = self
            && frn.is_wide()
        {
            *self = FrnColumn::Wide(v.iter().map(|&id| id.into()).collect());
        }
    }

    fn memory(&self) -> ComponentBytes {
        match self {
            FrnColumn::Narrow(v) => ComponentBytes::of_vec(v),
            FrnColumn::Wide(v) => ComponentBytes::of_vec(v),
        }
    }

    fn shrink_with_headroom(&mut self) {
        match self {
            FrnColumn::Narrow(v) => shrink_vec(v),
            FrnColumn::Wide(v) => shrink_vec(v),
        }
    }
}

/// `frn` as a narrow column stores it.
fn narrow(frn: Frn) -> u64 {
    u64::try_from(frn.0).expect("widen_for widens the column before it stores a wide ID")
}

/// How many files and how many folders a folder holds below it, each name
/// of a hard-linked file counted. A volume holds fewer entries than
/// [`EntryIdx`] numbers, so each fits 32 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub files: u32,
    pub folders: u32,
}

/// The bytes that Dates created adds to the index for each entry: the size
/// of an element of the created column of `EntryTable`.
pub const CREATED_ENTRY_BYTES: u64 = size_of::<i64>() as u64;

/// Struct-of-arrays entry storage. Every column is indexed by [`EntryIdx`];
/// one entry exists per link name, so a hard-linked file has several entries
/// sharing an [`Frn`], chained through `next_link`. Entries sharing an
/// interned name are chained through `next_same`/`prev_same` (head in
/// [`NameStore`]); [`super::volume`] keeps those chains exact.
#[derive(Debug, Default)]
pub(crate) struct EntryTable {
    frn: FrnColumn,
    parent: Vec<EntryIdx>,
    name_id: Vec<NameId>,
    flags: Vec<EntryFlags>,
    size: Vec<u64>,
    /// How many files and folders a folder holds below it, kept beside its
    /// size sum (see `VolumeIndex::compute_folder_sizes`); none for a file.
    below: Vec<Counts>,
    mtime: Vec<i64>,
    /// Each entry's date created, [`MTIME_UNKNOWN`] while unknown, held
    /// only while Dates created is on, because it costs 8 bytes an entry.
    created: Option<Vec<i64>>,
    attributes: Vec<PackedAttributes>,
    next_link: Vec<EntryIdx>,
    next_same: Vec<EntryIdx>,
    prev_same: Vec<EntryIdx>,
    /// Head of this entry's CHILD chain (meaningful for directories; NIL for
    /// files). With `next_child`/`prev_child` this makes a scope subtree
    /// enumerable, which turns a folder-scoped query from an O(volume) scan
    /// with a per-candidate ancestry check into an O(subtree) walk.
    first_child: Vec<EntryIdx>,
    /// Doubly-linked sibling chain, kept exact like `next_same`.
    next_child: Vec<EntryIdx>,
    prev_child: Vec<EntryIdx>,
    /// Each folder's security descriptor; `None` for a file and for a folder
    /// whose descriptor is not read. A slot's value never outlives its
    /// entry, because it decides who sees the names in the folder.
    descriptor: Vec<Option<DescriptorId>>,
    free: Vec<EntryIdx>,
    live: usize,
    /// The slots [`Self::alloc`] gave to a new entry after another had died
    /// there, so a search that released the index can tell which of its
    /// matches' slots hold another entry since.
    reused: SlotNote,
    /// The slots whose entry changed in a way a search can see, so an open
    /// search can tell whether its matches changed ([`Self::note_change`]).
    changed: SlotNote,
    /// How many changes noted in `changed` also changed the full paths below
    /// the entry: a folder renamed or moved.
    path_changes: u64,
}

/// How many of the latest slots a [`SlotNote`] keeps. For the reused slots
/// they cover the time between a search's two holds of the lock, in which
/// the journal applies the changes queued during the first hold and those
/// that arrive during the sort. Past them, the search loses the volume's
/// answer, so the note keeps a burst of deletes and creates, such as `npm
/// install` over an old `node_modules`; DESIGN.md ("Rows on demand") gives
/// the figures. For the changed slots they cover the time between two reads
/// of an open search; past them, the search runs again.
pub(crate) const SLOTS_KEPT: usize = 65_536;

/// The latest [`SLOTS_KEPT`] slots that something happened to, the latest
/// last, and how many there were in all, which marks a moment.
#[derive(Debug, Default)]
struct SlotNote {
    count: u64,
    latest: std::collections::VecDeque<EntryIdx>,
}

impl SlotNote {
    fn push(&mut self, idx: EntryIdx) {
        if self.latest.len() == SLOTS_KEPT {
            self.latest.pop_front();
        }
        self.latest.push_back(idx);
        self.count += 1;
    }

    /// The slots noted since `mark`, a `count` of before, or `None` when they
    /// are too many to have been kept.
    fn since(&self, mark: u64) -> Option<impl Iterator<Item = EntryIdx> + '_> {
        let since = usize::try_from(self.count - mark).ok()?;
        (since <= self.latest.len()).then(|| self.latest.iter().rev().take(since).copied())
    }
}

/// The moment an open search found its matches, for
/// [`EntryTable::changed_since`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChangeMark {
    changes: u64,
    path_changes: u64,
}

impl EntryTable {
    pub(crate) fn new(ids: IdWidth) -> Self {
        Self {
            frn: match ids {
                IdWidth::Narrow => FrnColumn::Narrow(Vec::new()),
                IdWidth::Wide => FrnColumn::Wide(Vec::new()),
            },
            ..Self::default()
        }
    }

    /// Allocates a slot (reusing a freed one when available). The caller
    /// links the entry into its name's chain.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn alloc(
        &mut self,
        frn: Frn,
        parent: EntryIdx,
        name_id: NameId,
        flags: EntryFlags,
        size: u64,
        mtime: i64,
        attributes: PackedAttributes,
        next_link: EntryIdx,
    ) -> EntryIdx {
        self.live += 1;
        if let Some(idx) = self.free.pop() {
            self.reused.push(idx);
            let i = idx as usize;
            self.frn.set(i, frn);
            self.parent[i] = parent;
            self.name_id[i] = name_id;
            self.flags[i] = flags;
            self.size[i] = size;
            self.below[i] = Counts::default();
            self.mtime[i] = mtime;
            if let Some(created) = &mut self.created {
                created[i] = MTIME_UNKNOWN;
            }
            self.attributes[i] = attributes;
            self.next_link[i] = next_link;
            self.next_same[i] = NIL;
            self.prev_same[i] = NIL;
            self.first_child[i] = NIL;
            self.next_child[i] = NIL;
            self.prev_child[i] = NIL;
            self.descriptor[i] = None;
            idx
        } else {
            let idx = self.frn.len() as EntryIdx;
            self.frn.push(frn);
            push_eighth(&mut self.parent, parent);
            push_eighth(&mut self.name_id, name_id);
            push_eighth(&mut self.flags, flags);
            push_eighth(&mut self.size, size);
            push_eighth(&mut self.below, Counts::default());
            push_eighth(&mut self.mtime, mtime);
            if let Some(created) = &mut self.created {
                push_eighth(created, MTIME_UNKNOWN);
            }
            push_eighth(&mut self.attributes, attributes);
            push_eighth(&mut self.next_link, next_link);
            push_eighth(&mut self.next_same, NIL);
            push_eighth(&mut self.prev_same, NIL);
            push_eighth(&mut self.first_child, NIL);
            push_eighth(&mut self.next_child, NIL);
            push_eighth(&mut self.prev_child, NIL);
            push_eighth(&mut self.descriptor, None);
            idx
        }
    }

    /// Marks a slot dead and pushes it on the free list. The caller must have
    /// already unlinked the entry from its same-name chain and released its
    /// name.
    pub(crate) fn tombstone(&mut self, idx: EntryIdx) {
        let i = idx as usize;
        debug_assert!(!self.flags[i].contains(EntryFlags::TOMBSTONE));
        self.flags[i] = EntryFlags::TOMBSTONE;
        // A dead slot keeps no link into the tree or the name store: its old
        // parent may be dead too, and a compaction gives its old name id to
        // another name.
        self.parent[i] = NIL;
        self.name_id[i] = NIL;
        self.next_link[i] = NIL;
        self.next_same[i] = NIL;
        self.prev_same[i] = NIL;
        debug_assert!(
            self.first_child[i] == NIL,
            "tombstoning a directory that still has chained children"
        );
        self.first_child[i] = NIL;
        self.next_child[i] = NIL;
        self.prev_child[i] = NIL;
        self.below[i] = Counts::default();
        self.descriptor[i] = None;
        self.free.push(idx);
        self.live -= 1;
    }

    #[inline]
    pub(crate) fn is_tombstone(&self, idx: EntryIdx) -> bool {
        self.flags[idx as usize].contains(EntryFlags::TOMBSTONE)
    }

    /// Number of live (non-tombstoned) entries, including root and lost+found.
    pub(crate) fn live(&self) -> usize {
        self.live
    }

    /// Total allocated slots (live + tombstoned-awaiting-reuse).
    pub(crate) fn capacity(&self) -> usize {
        self.frn.len()
    }

    /// Whether some file ID is wider than 64 bits, as every ReFS ID is.
    pub(crate) fn has_wide_ids(&self) -> bool {
        matches!(self.frn, FrnColumn::Wide(_))
    }

    /// Marks the slots reused so far, for [`Self::reused_since`].
    pub(crate) fn reuse_mark(&self) -> u64 {
        self.reused.count
    }

    /// The slots reused since `mark`, or `None` when they are too many to
    /// have been kept.
    pub(crate) fn reused_since(&self, mark: u64) -> Option<impl Iterator<Item = EntryIdx> + '_> {
        self.reused.since(mark)
    }

    /// Notes that the entry at `idx` changed in a way a search can see: it
    /// came, went, or got another name, folder or value. `below` says that
    /// the full paths below it changed too.
    pub(crate) fn note_change(&mut self, idx: EntryIdx, below: bool) {
        self.changed.push(idx);
        if below {
            self.path_changes += 1;
        }
    }

    /// Marks the changes noted so far, for [`Self::changed_since`].
    pub(crate) fn change_mark(&self) -> ChangeMark {
        ChangeMark {
            changes: self.changed.count,
            path_changes: self.path_changes,
        }
    }

    /// How many folders were renamed or moved so far.
    pub(crate) fn path_changes(&self) -> u64 {
        self.path_changes
    }

    /// The slots noted as changed since `mark`, a slot once for each change,
    /// and whether some full paths below them changed too; `None` when they
    /// are too many to have been kept.
    pub(crate) fn changed_since(
        &self,
        mark: ChangeMark,
    ) -> Option<(impl Iterator<Item = EntryIdx> + '_, bool)> {
        let slots = self.changed.since(mark.changes)?;
        Some((slots, self.path_changes != mark.path_changes))
    }

    #[inline]
    pub(crate) fn frn(&self, idx: EntryIdx) -> Frn {
        self.frn.get(idx as usize)
    }
    #[inline]
    pub(crate) fn parent(&self, idx: EntryIdx) -> EntryIdx {
        self.parent[idx as usize]
    }
    #[inline]
    pub(crate) fn name_id(&self, idx: EntryIdx) -> NameId {
        self.name_id[idx as usize]
    }
    #[inline]
    pub(crate) fn flags(&self, idx: EntryIdx) -> EntryFlags {
        self.flags[idx as usize]
    }
    #[inline]
    pub(crate) fn size(&self, idx: EntryIdx) -> u64 {
        self.size[idx as usize]
    }
    #[inline]
    pub(crate) fn below(&self, idx: EntryIdx) -> Counts {
        self.below[idx as usize]
    }
    #[inline]
    pub(crate) fn mtime(&self, idx: EntryIdx) -> i64 {
        self.mtime[idx as usize]
    }
    /// The entry's date created, [`MTIME_UNKNOWN`] while unknown; `None`
    /// while the table holds no dates created.
    #[inline]
    pub(crate) fn created(&self, idx: EntryIdx) -> Option<i64> {
        self.created.as_ref().map(|created| created[idx as usize])
    }
    #[inline]
    pub(crate) fn attributes(&self, idx: EntryIdx) -> PackedAttributes {
        self.attributes[idx as usize]
    }
    #[inline]
    pub(crate) fn next_link(&self, idx: EntryIdx) -> EntryIdx {
        self.next_link[idx as usize]
    }
    #[inline]
    pub(crate) fn next_same(&self, idx: EntryIdx) -> EntryIdx {
        self.next_same[idx as usize]
    }
    #[inline]
    pub(crate) fn prev_same(&self, idx: EntryIdx) -> EntryIdx {
        self.prev_same[idx as usize]
    }
    #[inline]
    pub(crate) fn first_child(&self, idx: EntryIdx) -> EntryIdx {
        self.first_child[idx as usize]
    }
    #[inline]
    pub(crate) fn next_child(&self, idx: EntryIdx) -> EntryIdx {
        self.next_child[idx as usize]
    }
    #[inline]
    pub(crate) fn prev_child(&self, idx: EntryIdx) -> EntryIdx {
        self.prev_child[idx as usize]
    }

    #[inline]
    pub(crate) fn descriptor(&self, idx: EntryIdx) -> Option<DescriptorId> {
        self.descriptor[idx as usize]
    }

    #[inline]
    pub(crate) fn set_parent(&mut self, idx: EntryIdx, parent: EntryIdx) {
        self.parent[idx as usize] = parent;
    }
    #[inline]
    pub(crate) fn set_name_id(&mut self, idx: EntryIdx, id: NameId) {
        self.name_id[idx as usize] = id;
    }
    #[inline]
    pub(crate) fn set_flags(&mut self, idx: EntryIdx, flags: EntryFlags) {
        self.flags[idx as usize] = flags;
    }
    #[inline]
    pub(crate) fn set_size(&mut self, idx: EntryIdx, size: u64) {
        self.size[idx as usize] = size;
    }
    #[inline]
    pub(crate) fn set_below(&mut self, idx: EntryIdx, below: Counts) {
        self.below[idx as usize] = below;
    }
    #[inline]
    pub(crate) fn set_mtime(&mut self, idx: EntryIdx, mtime: i64) {
        self.mtime[idx as usize] = mtime;
    }
    /// Sets the entry's date created, when the table holds them.
    #[inline]
    pub(crate) fn set_created(&mut self, idx: EntryIdx, created: i64) {
        if let Some(column) = &mut self.created {
            column[idx as usize] = created;
        }
    }

    /// Whether the table holds each entry's date created.
    pub(crate) fn keeps_created(&self) -> bool {
        self.created.is_some()
    }

    /// Starts or stops holding each entry's date created. A column that
    /// starts holds every date as unknown.
    pub(crate) fn keep_created(&mut self, keep: bool) {
        match (keep, &self.created) {
            (true, None) => self.created = Some(vec![MTIME_UNKNOWN; self.capacity()]),
            (false, Some(_)) => self.created = None,
            _ => {}
        }
    }
    #[inline]
    pub(crate) fn set_attributes(&mut self, idx: EntryIdx, attributes: PackedAttributes) {
        self.attributes[idx as usize] = attributes;
    }
    #[inline]
    pub(crate) fn set_next_link(&mut self, idx: EntryIdx, next: EntryIdx) {
        self.next_link[idx as usize] = next;
    }
    #[inline]
    pub(crate) fn set_next_same(&mut self, idx: EntryIdx, next: EntryIdx) {
        self.next_same[idx as usize] = next;
    }
    #[inline]
    pub(crate) fn set_prev_same(&mut self, idx: EntryIdx, prev: EntryIdx) {
        self.prev_same[idx as usize] = prev;
    }
    #[inline]
    pub(crate) fn set_first_child(&mut self, idx: EntryIdx, child: EntryIdx) {
        self.first_child[idx as usize] = child;
    }
    #[inline]
    pub(crate) fn set_next_child(&mut self, idx: EntryIdx, next: EntryIdx) {
        self.next_child[idx as usize] = next;
    }
    #[inline]
    pub(crate) fn set_prev_child(&mut self, idx: EntryIdx, prev: EntryIdx) {
        self.prev_child[idx as usize] = prev;
    }
    #[inline]
    pub(crate) fn set_descriptor(&mut self, idx: EntryIdx, descriptor: Option<DescriptorId>) {
        self.descriptor[idx as usize] = descriptor;
    }
    /// Every slot's descriptor, for a rewrite of all of them at once.
    pub(crate) fn descriptors_mut(&mut self) -> &mut [Option<DescriptorId>] {
        &mut self.descriptor
    }

    /// Whether a removed entry left a slot that [`Self::compact`] would
    /// return.
    pub(crate) fn has_free_slots(&self) -> bool {
        !self.free.is_empty()
    }

    /// Moves every live entry down over the free slots, in order, and returns
    /// where each slot went: `remap[old]` is the new index, or [`NIL`] for a
    /// free slot. The columns that hold entry indexes are rewritten through
    /// it; the caller rewrites the indexes it holds elsewhere.
    pub(crate) fn compact(&mut self) -> Vec<EntryIdx> {
        let mut remap = vec![NIL; self.capacity()];
        let mut live = 0;
        for (old, new) in remap.iter_mut().enumerate() {
            if !self.is_tombstone(old as EntryIdx) {
                *new = live as EntryIdx;
                live += 1;
            }
        }
        let link = |idx| moved(&remap, idx);
        self.frn.compact(&remap, live);
        compact_column(&mut self.parent, &remap, live, link);
        compact_column(&mut self.name_id, &remap, live, |id| id);
        compact_column(&mut self.flags, &remap, live, |flags| flags);
        compact_column(&mut self.size, &remap, live, |size| size);
        compact_column(&mut self.below, &remap, live, |below| below);
        compact_column(&mut self.mtime, &remap, live, |mtime| mtime);
        if let Some(created) = &mut self.created {
            compact_column(created, &remap, live, |created| created);
        }
        compact_column(&mut self.attributes, &remap, live, |a| a);
        compact_column(&mut self.next_link, &remap, live, link);
        compact_column(&mut self.next_same, &remap, live, link);
        compact_column(&mut self.prev_same, &remap, live, link);
        compact_column(&mut self.first_child, &remap, live, link);
        compact_column(&mut self.next_child, &remap, live, link);
        compact_column(&mut self.prev_child, &remap, live, link);
        compact_column(&mut self.descriptor, &remap, live, |id| id);
        self.free.clear();
        // The kept slots name slots that moved; no mark from before outlives
        // the compaction, because it gives the index a new instance.
        self.reused.latest.clear();
        self.changed.latest.clear();
        remap
    }

    pub(crate) fn iter_live(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        (0..self.frn.len() as EntryIdx).filter(|&i| !self.is_tombstone(i))
    }

    pub(crate) fn memory(&self) -> ComponentBytes {
        self.frn.memory()
            + ComponentBytes::of_vec(&self.parent)
            + ComponentBytes::of_vec(&self.name_id)
            + ComponentBytes::of_vec(&self.flags)
            + ComponentBytes::of_vec(&self.size)
            + ComponentBytes::of_vec(&self.below)
            + ComponentBytes::of_vec(&self.mtime)
            + self
                .created
                .as_ref()
                .map_or(ComponentBytes::default(), ComponentBytes::of_vec)
            + ComponentBytes::of_vec(&self.attributes)
            + ComponentBytes::of_vec(&self.next_link)
            + ComponentBytes::of_vec(&self.next_same)
            + ComponentBytes::of_vec(&self.prev_same)
            + ComponentBytes::of_vec(&self.first_child)
            + ComponentBytes::of_vec(&self.next_child)
            + ComponentBytes::of_vec(&self.prev_child)
            + ComponentBytes::of_vec(&self.descriptor)
            + ComponentBytes::of_vec(&self.free)
    }

    /// Returns growth slack to the OS, keeping headroom so live churn does not
    /// reallocate every column at once (see `NameStore::shrink_with_headroom`).
    /// Called once post-bootstrap.
    pub(crate) fn shrink_with_headroom(&mut self) {
        self.frn.shrink_with_headroom();
        shrink_vec(&mut self.parent);
        shrink_vec(&mut self.name_id);
        shrink_vec(&mut self.flags);
        shrink_vec(&mut self.size);
        shrink_vec(&mut self.below);
        shrink_vec(&mut self.mtime);
        if let Some(created) = &mut self.created {
            shrink_vec(created);
        }
        shrink_vec(&mut self.attributes);
        shrink_vec(&mut self.next_link);
        shrink_vec(&mut self.next_same);
        shrink_vec(&mut self.prev_same);
        shrink_vec(&mut self.first_child);
        shrink_vec(&mut self.next_child);
        shrink_vec(&mut self.prev_child);
        shrink_vec(&mut self.descriptor);
        shrink_vec(&mut self.free);
    }

    /// Makes room through `grow` for `entries` new entries, each column that
    /// lacks it in turn, as [`Self::alloc`] would grow them. A new entry
    /// takes a free slot first, so only the entries past the free slots need
    /// room.
    pub(crate) fn grow_buffers(grow: &impl Grow<Self>, entries: usize) {
        let slots = |t: &Self| entries.saturating_sub(t.free.len());
        grow.buffer(|t| t.frn.grown(slots(t)), |t| &mut t.frn);
        grow.buffer(|t| grown_vec(&t.parent, slots(t)), |t| &mut t.parent);
        grow.buffer(|t| grown_vec(&t.name_id, slots(t)), |t| &mut t.name_id);
        grow.buffer(|t| grown_vec(&t.flags, slots(t)), |t| &mut t.flags);
        grow.buffer(|t| grown_vec(&t.size, slots(t)), |t| &mut t.size);
        grow.buffer(|t| grown_vec(&t.below, slots(t)), |t| &mut t.below);
        grow.buffer(|t| grown_vec(&t.mtime, slots(t)), |t| &mut t.mtime);
        grow.buffer(
            |t| grown_vec(t.created.as_ref()?, slots(t)).map(Some),
            |t| &mut t.created,
        );
        grow.buffer(
            |t| grown_vec(&t.attributes, slots(t)),
            |t| &mut t.attributes,
        );
        grow.buffer(|t| grown_vec(&t.next_link, slots(t)), |t| &mut t.next_link);
        grow.buffer(|t| grown_vec(&t.next_same, slots(t)), |t| &mut t.next_same);
        grow.buffer(|t| grown_vec(&t.prev_same, slots(t)), |t| &mut t.prev_same);
        grow.buffer(
            |t| grown_vec(&t.first_child, slots(t)),
            |t| &mut t.first_child,
        );
        grow.buffer(
            |t| grown_vec(&t.next_child, slots(t)),
            |t| &mut t.next_child,
        );
        grow.buffer(
            |t| grown_vec(&t.prev_child, slots(t)),
            |t| &mut t.prev_child,
        );
        grow.buffer(
            |t| grown_vec(&t.descriptor, slots(t)),
            |t| &mut t.descriptor,
        );
    }
}

/// How many records past twice its length a dense [`FrnMap`] still grows to
/// before [`FrnMap::set`] switches it to the sparse backing.
const DENSE_GROWTH_SLACK: u64 = 1 << 16;

/// Whether a dense [`FrnMap`] of `len` records grows to hold `record`, rather
/// than switch to the sparse backing.
fn dense_reaches(len: usize, record: u64) -> bool {
    record <= len as u64 * 2 + DENSE_GROWTH_SLACK
}

/// Maps a file ID to its chain-head [`EntryIdx`].
///
/// On NTFS the map is keyed by the 48-bit MFT record number, not the full
/// ID, so slot reuse is detectable: the caller re-checks the stored entry's
/// full ID and, on a sequence mismatch, treats the slot as free. Bootstrap
/// builds the `Sparse` variant (record numbers arrive before their density is
/// known); [`FrnMap::densify_if_smaller`] swaps to `Dense` at publish when the
/// record space is compact. A ReFS ID has no record number, so a ReFS
/// volume's map is `Wide`, keyed by the whole ID, and the re-check always
/// finds the same ID.
#[derive(Debug)]
pub(crate) enum FrnMap {
    /// `Vec` indexed by record number; [`NIL`] marks an empty slot.
    Dense(Vec<EntryIdx>),
    /// Fallback for sparse / arbitrary record-number spaces.
    Sparse(FxHashMap<u64, EntryIdx>),
    /// Keyed by the whole 128-bit ID.
    Wide(FxHashMap<u128, EntryIdx>),
}

impl FrnMap {
    /// An empty map for IDs `ids` wide: `Wide` for wide IDs, and otherwise a
    /// record-number map, which starts sparse because it is safe for any
    /// record-number space.
    pub(crate) fn new(ids: IdWidth) -> Self {
        match ids {
            IdWidth::Wide => FrnMap::Wide(FxHashMap::default()),
            IdWidth::Narrow => FrnMap::Sparse(FxHashMap::default()),
        }
    }

    #[inline]
    pub(crate) fn get(&self, frn: Frn) -> Option<EntryIdx> {
        match self {
            FrnMap::Dense(v) => v
                .get(frn.record_number() as usize)
                .copied()
                .filter(|&i| i != NIL),
            FrnMap::Sparse(m) => m.get(&frn.record_number()).copied(),
            FrnMap::Wide(m) => m.get(&frn.0).copied(),
        }
    }

    /// Maps `frn` to `idx`. A dense map switches to the sparse backing for
    /// a record number far past its end: a real MFT grows a little at a time,
    /// but a corrupt journal record can carry any 48-bit number, and growing
    /// the `Vec` to it would abort the daemon on a failed allocation.
    #[inline]
    pub(crate) fn set(&mut self, frn: Frn, idx: EntryIdx) {
        let record = frn.record_number();
        if let FrnMap::Dense(v) = self
            && !dense_reaches(v.len(), record)
        {
            let records = v.iter().enumerate().filter(|&(_, &i)| i != NIL);
            *self = FrnMap::Sparse(records.map(|(r, &i)| (r as u64, i)).collect());
        }
        match self {
            FrnMap::Dense(v) => {
                let r = record as usize;
                if r >= v.len() {
                    reserve_eighth(v, r + 1 - v.len());
                    v.resize(r + 1, NIL);
                }
                v[r] = idx;
            }
            FrnMap::Sparse(m) => {
                m.insert(record, idx);
            }
            FrnMap::Wide(m) => {
                m.insert(frn.0, idx);
            }
        }
    }

    /// A larger copy of the map, with room for `keys` new keys, the highest
    /// of record number `highest`, as [`Self::set`] would grow it; `None` when
    /// the map has the room or the allocation fails. A record number that
    /// [`Self::set`] would not store densely is left to it.
    pub(crate) fn grown(&self, keys: usize, highest: u64) -> Option<FrnMap> {
        match self {
            FrnMap::Dense(v) => {
                let record = usize::try_from(highest).ok()?;
                if record < v.len() || !dense_reaches(v.len(), highest) {
                    return None;
                }
                grown_vec(v, record + 1 - v.len()).map(FrnMap::Dense)
            }
            FrnMap::Sparse(m) => grown_map(m, keys).map(FrnMap::Sparse),
            FrnMap::Wide(m) => grown_map(m, keys).map(FrnMap::Wide),
        }
    }

    /// Whether `a` and `b` take one place in the map: the same record
    /// number in a record-number map, the same ID in a wide one.
    pub(crate) fn same_key(&self, a: Frn, b: Frn) -> bool {
        match self {
            FrnMap::Dense(_) | FrnMap::Sparse(_) => a.record_number() == b.record_number(),
            FrnMap::Wide(_) => a == b,
        }
    }

    #[inline]
    pub(crate) fn remove(&mut self, frn: Frn) {
        match self {
            FrnMap::Dense(v) => {
                if let Some(slot) = v.get_mut(frn.record_number() as usize) {
                    *slot = NIL;
                }
            }
            FrnMap::Sparse(m) => {
                m.remove(&frn.record_number());
            }
            FrnMap::Wide(m) => {
                m.remove(&frn.0);
            }
        }
    }

    /// Switches a sparse map to the dense backing when a `Vec` indexed by
    /// record number would cost less than the hash map's bucket array.
    ///
    /// MFT record numbers are dense by construction (record N sits at byte
    /// N x 1024 of the MFT, and NTFS reuses freed records before extending),
    /// so on a real volume the record space is barely larger than the live
    /// file count and the dense form wins: 4 bytes per record versus 17 per
    /// hash bucket at power-of-two capacity. The size check keeps a
    /// pathological space (sparse snapshots, non-NTFS IDs) on the hash map.
    ///
    /// Called once per volume when it goes live: bootstrap has seen every
    /// record by then, so `max key` is the true bound, and `set` still grows
    /// the Vec if the journal later mints a higher record number.
    pub(crate) fn densify_if_smaller(&mut self) {
        let FrnMap::Sparse(m) = self else { return };
        let Some(&max) = m.keys().max() else { return };
        let dense_bytes = (u128::from(max) + 1) * size_of::<EntryIdx>() as u128;
        if dense_bytes < u128::from(hash_map_memory(m).allocated) {
            let mut v = vec![NIL; max as usize + 1];
            for (&record, &idx) in m.iter() {
                v[record as usize] = idx;
            }
            *self = FrnMap::Dense(v);
        }
    }

    /// Rewrites every entry through an entry compaction's `remap`
    /// ([`EntryTable::compact`]).
    pub(crate) fn remap(&mut self, remap: &[EntryIdx]) {
        match self {
            FrnMap::Dense(v) => v.iter_mut().for_each(|idx| *idx = moved(remap, *idx)),
            FrnMap::Sparse(m) => m.values_mut().for_each(|idx| *idx = moved(remap, *idx)),
            FrnMap::Wide(m) => m.values_mut().for_each(|idx| *idx = moved(remap, *idx)),
        }
    }

    /// A short label for diagnostics ("dense" / "sparse" / "wide").
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            FrnMap::Dense(_) => "dense",
            FrnMap::Sparse(_) => "sparse",
            FrnMap::Wide(_) => "wide",
        }
    }

    pub(crate) fn memory(&self) -> ComponentBytes {
        match self {
            FrnMap::Dense(v) => ComponentBytes::of_vec(v),
            FrnMap::Sparse(m) => hash_map_memory(m),
            FrnMap::Wide(m) => hash_map_memory(m),
        }
    }
}

fn hash_map_memory<K>(m: &FxHashMap<K, EntryIdx>) -> ComponentBytes {
    ComponentBytes::of_hash_table::<(K, EntryIdx)>(m.len(), m.capacity())
}
