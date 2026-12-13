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
use crate::links::ReparseTarget;
use crate::output::FILETIME_UNIX_EPOCH;
use crate::types::{EntryIdx, Frn, NIL, SortKey};
use allocator_api2::alloc::{Allocator, Global};
use core::num::NonZeroU32;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// The allocator an index's buffers take their memory from.
pub type Alloc = &'static (dyn Allocator + Sync);

/// One buffer of an index, in the index's [`Pages`].
pub(crate) type Buf<T> = allocator_api2::vec::Vec<T, Alloc>;

/// Where an index takes the memory of its buffers: its entry columns, the
/// folder table, the name arenas and tables, and its lookup tables. gozlerd
/// gives memory that stays in RAM (`gozler_winfs::LockedPages`), so neither
/// a search under the index's lock waits for the pagefile nor a file name
/// reaches it; tests and benches give the heap.
#[derive(Clone, Copy)]
pub struct Pages {
    alloc: Alloc,
    /// A buffer grows in place, with no copy, so [`super::volume::make_room`]
    /// makes no copy of it ahead of a batch.
    in_place: bool,
}

impl Pages {
    /// The heap, where a buffer grows by a copy.
    pub const HEAP: Pages = Pages {
        alloc: &Global,
        in_place: false,
    };

    /// Memory from `alloc`, whose buffers grow in place.
    pub const fn growing_in_place(alloc: Alloc) -> Pages {
        Pages {
            alloc,
            in_place: true,
        }
    }

    pub(crate) fn grows_in_place(self) -> bool {
        self.in_place
    }

    pub(crate) fn buf<T>(self) -> Buf<T> {
        Buf::new_in(self.alloc)
    }

    pub(crate) fn buf_with<T>(self, capacity: usize) -> Buf<T> {
        Buf::with_capacity_in(capacity, self.alloc)
    }

    pub(crate) fn table<T>(self) -> hashbrown::HashTable<T, Alloc> {
        hashbrown::HashTable::new_in(self.alloc)
    }
}

impl core::fmt::Debug for Pages {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Pages")
            .field("in_place", &self.in_place)
            .finish()
    }
}

/// The allocator `buf` takes its memory from, for a buffer made beside it,
/// such as its grown copy.
fn alloc_of<T>(buf: &Buf<T>) -> Alloc {
    *buf.allocator()
}

/// Interned-name handle: an index into the name store's tables.
pub(crate) type NameId = u32;

/// Bit 31 of [`NamePair::raw`]: the name folds to itself, so one copy in
/// the folded arena serves as both its folded and its original-case bytes.
const RAW_IN_FOLDED: u32 = 1 << 31;

/// How many bytes before a separately stored original-case name hold its
/// length, little-endian.
const RAW_LEN_BYTES: usize = 2;

/// One interned name: where its bytes start in the two arenas. The arenas
/// are assumed to stay under 2 GiB, because bit 31 of `raw` is
/// [`RAW_IN_FOLDED`].
///
/// A name's folded bytes end, before their NUL, where the next name's
/// start, because each name appends its folded bytes once, in id order. A
/// separately stored original-case name starts with its length
/// ([`RAW_LEN_BYTES`]), because only the names that do not fold to
/// themselves have one, so no next offset bounds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct NamePair {
    /// Where the original-case name's length starts in the raw arena, or
    /// [`RAW_IN_FOLDED`].
    pub raw: u32,
    /// Where the folded bytes start in the folded arena.
    pub folded: u32,
}

// Per-entry SoA columns are multiplied by millions of files and per-name
// tables by millions of unique names: a silent layout regression (a widened
// column, `EntryFlags` past a `u8`) costs hundreds of MB on a 10M-file volume
// with no other signal. Pin the sizes.
const _: () = assert!(size_of::<NamePair>() == 8);
const _: () = assert!(size_of::<EntryFlags>() == 1);
const _: () = assert!(size_of::<PackedAttributes>() == 2);
const _: () = assert!(size_of::<EntryIdx>() == 4);
const _: () = assert!(size_of::<NameId>() == 4);

/// Freshly compacted name storage, with its intern table and ranks, plus the
/// id remap for every kept name. Built by [`NameStore::plan_compact`], applied
/// with [`NameStore::install_compacted`].
pub(crate) struct CompactedNames {
    raw: Buf<u8>,
    folded: Buf<u8>,
    pairs: Buf<NamePair>,
    refcount: Buf<u32>,
    head: Buf<EntryIdx>,
    by_bytes: hashbrown::HashTable<NameId, Alloc>,
    ranks: NameRanks,
    /// `remap[old_id]` = new id, or [`NIL`] for a dropped (refcount-0) name.
    remap: Vec<NameId>,
}

/// The place of each name's folded bytes among the folded bytes of every
/// name, so a sort compares numbers instead of names. Names whose folded
/// bytes are equal share a rank, because the result order compares folded
/// names.
#[derive(Debug)]
pub(crate) struct NameRanks {
    /// The rank of each name id, from 1; `None` for a name added after the
    /// ranks were made, which [`NameStore::name_key`] places by a binary
    /// search.
    rank: Buf<Option<NonZeroU32>>,
    /// The ranked name ids in rank order. A ranked name that died stays here,
    /// with its bytes zero-filled, until the next merge or compaction.
    by_rank: Buf<NameId>,
    /// Live names without a rank. With `dead_ranked`, the cue to merge the
    /// ranks again ([`NameStore::ranks_stale`]).
    unranked: usize,
    /// Ranked names that died since the ranks were made.
    dead_ranked: usize,
}

impl NameRanks {
    fn new(pages: Pages) -> Self {
        NameRanks {
            rank: pages.buf(),
            by_rank: pages.buf(),
            unranked: 0,
            dead_ranked: 0,
        }
    }
}

/// The interned name store: every distinct name once, in two byte buffers
/// (original-case `raw`, case-folded `folded`), plus per-name tables indexed
/// by [`NameId`].
///
/// NUL cannot occur in an NTFS name, so the NUL after each folded name, and
/// the zero-fill written over a dead name's bytes when its last reference
/// drops, mean a substring search over the contiguous `folded` buffer can
/// never match across a boundary or inside a dead name. `pairs[id].folded`
/// is ascending in `id` (appends only grow the buffer and compaction
/// preserves order), which is what lets a scan map hit offsets back to ids
/// with a forward merge-walk instead of a per-hit binary search.
///
/// When a name case-folds to itself (most real-world names do), the raw bytes
/// are NOT stored: the raw ref points into the folded arena via
/// [`RAW_IN_FOLDED`].
#[derive(Debug)]
pub(crate) struct NameStore {
    raw: Buf<u8>,
    folded: Buf<u8>,
    pairs: Buf<NamePair>,
    /// Live references per name; 0 = dead, awaiting compaction.
    refcount: Buf<u32>,
    /// Head of the same-name entry chain (see `EntryTable::next_same`).
    head: Buf<EntryIdx>,
    /// raw bytes → id. Stores only the id (4 bytes/name); key bytes live in
    /// the arenas and are compared through `raw_bytes`.
    by_bytes: hashbrown::HashTable<NameId, Alloc>,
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

/// Shrinks a buffer to [`with_headroom`] of its length, by moving it into a
/// fresh allocation. A shrink in place reallocates on the heap, and mimalloc
/// keeps the whole block when the new size is at least half the old one
/// (`mi_realloc`), so a column with slack would keep all of it while its
/// capacity, which `--status` reports, said less.
pub(crate) fn shrink_vec<T>(v: &mut Buf<T>) {
    let target = with_headroom(v.len());
    if v.capacity() > target {
        let mut fresh = Buf::with_capacity_in(target, alloc_of(v));
        fresh.append(v);
        *v = fresh;
    }
}

/// The capacity a buffer of `len` elements grows to when it lacks room for
/// `additional` more: the [`with_headroom`] step, a 64th more, instead of
/// `Vec`'s doubling. gozlerd's buffers grow in place, so a larger step saves
/// no copy, and its slack would be committed, locked RAM that nothing reads,
/// committed and locked under the write lock. Growth stays amortized O(1);
/// a heap buffer, in tests and benches, copies more often.
fn grown_capacity(len: usize, additional: usize) -> usize {
    len + additional.max(len / 64 + 64)
}

/// Makes room for `additional` more elements in place, to
/// [`grown_capacity`]. A journal batch normally finds the room made off the
/// write lock ([`grown_vec`]), so this growth under the lock is the fallback
/// for a batch that needs more than its [`super::volume::Room`] counted.
pub(crate) fn reserve_step<T>(v: &mut Buf<T>, additional: usize) {
    if v.capacity() - v.len() < additional {
        v.reserve_exact(grown_capacity(v.len(), additional) - v.len());
    }
}

/// A copy of `v` with room for `additional` more elements, at the capacity
/// [`reserve_step`] would give it, made while searches keep reading.
/// `None` when `v` has the room, or when the allocation fails: the batch then
/// grows `v` in place, as it would without this copy.
fn grown_vec<T: Copy>(v: &Buf<T>, additional: usize) -> Option<Buf<T>> {
    if v.capacity() - v.len() >= additional {
        return None;
    }
    let mut grown = Buf::new_in(alloc_of(v));
    grown
        .try_reserve_exact(grown_capacity(v.len(), additional))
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

/// `push` that grows by [`reserve_step`].
fn push_step<T>(v: &mut Buf<T>, value: T) {
    reserve_step(v, 1);
    v.push(value);
}

/// Where an entry compaction's `remap` moved `idx`; [`NIL`] stays [`NIL`].
pub(crate) fn moved(remap: &[EntryIdx], idx: EntryIdx) -> EntryIdx {
    if idx == NIL { NIL } else { remap[idx as usize] }
}

/// Moves each live slot of `column` to its place in `remap`, through `map`,
/// and drops the rest. A slot only moves down, so one forward pass is safe.
fn compact_column<T: Copy>(
    column: &mut Buf<T>,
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

/// `NameStore::folded_bytes_of` over explicit tables, for the closures
/// below. `id` is the last name in `pairs` while it is interned, so its
/// bytes end at the arena's end.
#[inline]
fn folded_in<'a>(pairs: &[NamePair], folded: &'a [u8], id: NameId) -> &'a [u8] {
    let at = id as usize;
    let end = pairs
        .get(at + 1)
        .map_or(folded.len(), |next| next.folded as usize);
    &folded[pairs[at].folded as usize..end - 1]
}

/// `NameStore::raw_bytes` over explicit tables: the intern table's rehash
/// closures need to hash names while `by_bytes` is mutably borrowed, so they
/// borrow the byte tables disjointly and go through this.
#[inline]
fn raw_bytes_in<'a>(pairs: &[NamePair], raw: &'a [u8], folded: &'a [u8], id: NameId) -> &'a [u8] {
    let r = pairs[id as usize].raw;
    if r & RAW_IN_FOLDED != 0 {
        return folded_in(pairs, folded, id);
    }
    let at = r as usize;
    let len = usize::from(u16::from_le_bytes([raw[at], raw[at + 1]]));
    &raw[at + RAW_LEN_BYTES..at + RAW_LEN_BYTES + len]
}

/// Whether name `id` keeps its original-case bytes apart from its folded
/// ones.
fn raw_apart(pairs: &[NamePair], id: NameId) -> bool {
    pairs[id as usize].raw & RAW_IN_FOLDED == 0
}

impl NameStore {
    pub(crate) fn new(pages: Pages) -> Self {
        Self {
            raw: pages.buf(),
            folded: pages.buf(),
            pairs: pages.buf(),
            refcount: pages.buf(),
            head: pages.buf(),
            by_bytes: pages.table(),
            garbage: 0,
            ranks: NameRanks::new(pages),
        }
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
            RAW_IN_FOLDED
        } else {
            Self::push_raw(&mut self.raw, name)
        };

        let id = self.pairs.len() as NameId;
        push_step(&mut self.pairs, NamePair { raw, folded });
        push_step(&mut self.refcount, 1);
        push_step(&mut self.head, NIL);
        push_step(&mut self.ranks.rank, None);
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

    /// Appends folded `bytes` and their NUL to the folded arena `buf`, and
    /// returns where they start.
    fn push(buf: &mut Buf<u8>, bytes: &[u8]) -> u32 {
        let off = buf.len() as u32;
        reserve_step(buf, bytes.len() + 1);
        buf.extend_from_slice(bytes);
        buf.push(0);
        off
    }

    /// Appends the length of original-case `bytes` and the bytes to the raw
    /// arena `buf`, and returns where they start.
    fn push_raw(buf: &mut Buf<u8>, bytes: &[u8]) -> u32 {
        let len = u16::try_from(bytes.len())
            .expect("every name source caps a name at 255 UTF-16 units, far below 64 KiB");
        let off = buf.len() as u32;
        reserve_step(buf, RAW_LEN_BYTES + bytes.len());
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(bytes);
        off
    }

    /// The raw (original-case) bytes of `id`.
    #[inline]
    pub(crate) fn raw_bytes(&self, id: NameId) -> &[u8] {
        raw_bytes_in(&self.pairs, &self.raw, &self.folded, id)
    }

    /// The folded bytes of `id`.
    #[inline]
    pub(crate) fn folded_bytes_of(&self, id: NameId) -> &[u8] {
        folded_in(&self.pairs, &self.folded, id)
    }

    /// The whole folded buffer, for a contiguous query scan.
    #[inline]
    pub(crate) fn folded_haystack(&self) -> &[u8] {
        &self.folded
    }

    /// All interned pairs, indexed by id; `folded` ascending. The scan's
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
        let hash = hash_bytes(self.raw_bytes(id));
        if let Ok(entry) = self.by_bytes.find_entry(hash, |&cand| cand == id) {
            entry.remove();
        }
        match self.ranks.rank[i] {
            None => self.ranks.unranked -= 1,
            Some(_) => self.ranks.dead_ranked += 1,
        }
        // Zero the folded bytes (the scan haystack) and, if separately
        // stored, the raw bytes; their lengths stay readable, the folded one
        // from the offsets and the raw one before its bytes. Garbage counts
        // both, with the NUL and the length.
        let folded_len = self.folded_bytes_of(id).len();
        let at = self.pairs[i].folded as usize;
        self.folded[at..at + folded_len].fill(0);
        self.garbage += folded_len + 1;
        if raw_apart(&self.pairs, id) {
            let raw_len = self.raw_bytes(id).len();
            let at = self.pairs[i].raw as usize + RAW_LEN_BYTES;
            self.raw[at..at + raw_len].fill(0);
            self.garbage += RAW_LEN_BYTES + raw_len;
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
        // The live names and their bytes, each with its NUL or its length,
        // so the arenas are sized from what they will hold: `garbage` counts
        // the dead bytes of both arenas together, so neither can be sized
        // from it.
        let (mut live, mut folded_bytes, mut raw_bytes) = (0, 0, 0);
        for (id, _) in (self.refcount.iter().enumerate()).filter(|(_, rc)| **rc > 0) {
            live += 1;
            folded_bytes += self.folded_bytes_of(id as NameId).len() + 1;
            if raw_apart(&self.pairs, id as NameId) {
                raw_bytes += RAW_LEN_BYTES + self.raw_bytes(id as NameId).len();
            }
        }
        // With the headroom `shrink_vec` leaves, so the next new name does
        // not grow every table at once.
        let alloc = alloc_of(&self.pairs);
        let mut c = CompactedNames {
            raw: Buf::with_capacity_in(with_headroom(raw_bytes), alloc),
            folded: Buf::with_capacity_in(with_headroom(folded_bytes), alloc),
            pairs: Buf::with_capacity_in(with_headroom(live), alloc),
            refcount: Buf::with_capacity_in(with_headroom(live), alloc),
            head: Buf::with_capacity_in(with_headroom(live), alloc),
            by_bytes: hashbrown::HashTable::with_capacity_in(with_headroom(live), alloc),
            ranks: NameRanks {
                rank: Buf::with_capacity_in(with_headroom(live), alloc),
                by_rank: Buf::with_capacity_in(ranks.by_rank.len() - ranks.dead_ranked, alloc),
                unranked: 0,
                dead_ranked: 0,
            },
            remap: vec![NIL; self.pairs.len()],
        };
        for (i, &rc) in self.refcount.iter().enumerate() {
            if rc == 0 {
                continue;
            }
            let folded = Self::push(&mut c.folded, self.folded_bytes_of(i as NameId));
            let raw = if raw_apart(&self.pairs, i as NameId) {
                Self::push_raw(&mut c.raw, self.raw_bytes(i as NameId))
            } else {
                RAW_IN_FOLDED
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
    /// holding the old storage and the remap, for the caller to free after
    /// the lock. The plan is valid only if the store has not changed since
    /// it was built (see [`super::volume::VolumeIndex::plan_compaction`]).
    pub(crate) fn install_compacted<'c>(&mut self, c: &'c mut CompactedNames) -> &'c [NameId] {
        std::mem::swap(&mut self.raw, &mut c.raw);
        std::mem::swap(&mut self.folded, &mut c.folded);
        std::mem::swap(&mut self.pairs, &mut c.pairs);
        std::mem::swap(&mut self.refcount, &mut c.refcount);
        std::mem::swap(&mut self.head, &mut c.head);
        std::mem::swap(&mut self.by_bytes, &mut c.by_bytes);
        std::mem::swap(&mut self.ranks, &mut c.ranks);
        self.garbage = 0;
        &c.remap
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

        let alloc = alloc_of(&self.pairs);
        let live_ranked = self.ranks.by_rank.len() - self.ranks.dead_ranked;
        let mut by_rank = Buf::with_capacity_in(live_ranked + added.len(), alloc);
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
        let mut rank = Buf::with_capacity_in(with_headroom(names), alloc);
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
            unranked: 0,
            dead_ranked: 0,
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
        ComponentBytes::of_buf(&self.raw)
    }

    pub(crate) fn folded_mem(&self) -> ComponentBytes {
        ComponentBytes::of_buf(&self.folded)
    }

    /// Per-name table bytes (pairs + refcounts + chain heads + ranks + intern
    /// table).
    pub(crate) fn tables_mem(&self) -> ComponentBytes {
        ComponentBytes::of_buf(&self.pairs)
            + ComponentBytes::of_buf(&self.refcount)
            + ComponentBytes::of_buf(&self.head)
            + ComponentBytes::of_buf(&self.ranks.rank)
            + ComponentBytes::of_buf(&self.ranks.by_rank)
            + ComponentBytes::of_hash_table::<NameId>(self.by_bytes.len(), self.by_bytes.capacity())
    }

    /// Rewrites every chain head through an entry compaction's `remap`
    /// ([`EntryTable::compact`]).
    pub(crate) fn remap_heads(&mut self, remap: &[EntryIdx]) {
        for head in self.head.iter_mut() {
            *head = moved(remap, *head);
        }
    }

    /// Returns growth slack to the OS, keeping ~1.6% headroom. Called once
    /// post-bootstrap: the buffers grew by [`reserve_step`], so up to a
    /// 65th of their allocation, and all of the intern table's power-of-two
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
    /// them: each name with its length in the raw arena and its NUL in the
    /// folded one. The intern table is [`Self::grow_intern_table`]'s.
    pub(crate) fn grow_buffers(grow: &impl Grow<Self>, names: usize, bytes: usize) {
        let raw = bytes + names * RAW_LEN_BYTES;
        grow.buffer(|s| grown_vec(&s.raw, raw), |s| &mut s.raw);
        grow.buffer(|s| grown_vec(&s.folded, bytes + names), |s| &mut s.folded);
        grow.buffer(|s| grown_vec(&s.pairs, names), |s| &mut s.pairs);
        grow.buffer(|s| grown_vec(&s.refcount, names), |s| &mut s.refcount);
        grow.buffer(|s| grown_vec(&s.head, names), |s| &mut s.head);
        grow.buffer(|s| grown_vec(&s.ranks.rank, names), |s| &mut s.ranks.rank);
    }

    /// Makes room through `grow` for `names` new names in the intern table.
    pub(crate) fn grow_intern_table(grow: &impl Grow<Self>, names: usize) {
        grow.buffer(|s| s.grown_intern_table(names), |s| &mut s.by_bytes);
    }

    /// A new intern table with room for `names` more, filled from
    /// `by_bytes`, or `None` when it has the room or the allocation fails.
    fn grown_intern_table(&self, names: usize) -> Option<hashbrown::HashTable<NameId, Alloc>> {
        if self.by_bytes.capacity() - self.by_bytes.len() >= names {
            return None;
        }
        let hash = |&id: &NameId| hash_bytes(self.raw_bytes(id));
        let mut grown = hashbrown::HashTable::new_in(*self.by_bytes.allocator());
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
        Self::of_items::<T>(v.len(), v.capacity())
    }

    pub(crate) fn of_buf<T>(v: &Buf<T>) -> Self {
        Self::of_items::<T>(v.len(), v.capacity())
    }

    fn of_items<T>(len: usize, capacity: usize) -> Self {
        let w = size_of::<T>() as u64;
        ComponentBytes {
            used: len as u64 * w,
            allocated: capacity as u64 * w,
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

/// When Windows last changed a file or folder in any way: its data, name,
/// folder, attributes, permissions or links. The index holds it in whole
/// seconds since 1970-01-01 UTC, so it fits an entry's 4-byte `folder` value
/// ([`FolderOrTime`]); 0 is unknown, which orders before every known time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ChangeTime(u32);

impl ChangeTime {
    pub(crate) const UNKNOWN: ChangeTime = ChangeTime(0);
    /// The FILETIME ticks in one step of a time: a second.
    pub(crate) const TICKS: i64 = 10_000_000;
    /// The latest time a `folder` value holds, in 2097.
    const LATEST: u32 = u32::MAX - ROWS;

    /// `filetime` in whole seconds. A time before 1970 is unknown, and a time
    /// after [`Self::LATEST`] becomes that time.
    pub(crate) fn from_filetime(filetime: i64) -> ChangeTime {
        let seconds = filetime.saturating_sub(FILETIME_UNIX_EPOCH) / Self::TICKS;
        ChangeTime(seconds.clamp(0, i64::from(Self::LATEST)) as u32)
    }

    /// The time as the FILETIME its second starts at, `None` while unknown.
    pub(crate) fn filetime(self) -> Option<i64> {
        (self != Self::UNKNOWN).then(|| i64::from(self.0) * Self::TICKS + FILETIME_UNIX_EPOCH)
    }
}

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
    Narrow(Buf<u64>),
    Wide(Buf<u128>),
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
            FrnColumn::Narrow(v) => push_step(v, narrow(frn)),
            FrnColumn::Wide(v) => push_step(v, frn.0),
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
            let mut wide = Buf::with_capacity_in(v.capacity(), alloc_of(v));
            wide.extend(v.iter().map(|&id| u128::from(id)));
            *self = FrnColumn::Wide(wide);
        }
    }

    fn memory(&self) -> ComponentBytes {
        match self {
            FrnColumn::Narrow(v) => ComponentBytes::of_buf(v),
            FrnColumn::Wide(v) => ComponentBytes::of_buf(v),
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

impl Counts {
    #[inline]
    pub fn for_sort(self, key: SortKey) -> Option<u32> {
        match key {
            SortKey::Files => Some(self.files),
            SortKey::Folders => Some(self.folders),
            _ => None,
        }
    }
}

/// The bytes that Dates created adds to the index for each entry: the size
/// of an element of the created column of `EntryTable`.
pub const CREATED_ENTRY_BYTES: u64 = size_of::<i64>() as u64;

/// The values only a folder has, in a row of the folder table that its
/// entry's `folder` column names. Most entries are files, so these values
/// take 4 bytes an entry and 20 a folder, not 20 an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Folder {
    /// Head of the folder's CHILD chain. With `next_child`/`prev_child` this
    /// makes a scope subtree enumerable, which turns a folder-scoped query
    /// from an O(volume) scan with a per-candidate ancestry check into an
    /// O(subtree) walk.
    first_child: EntryIdx,
    /// The folder's security descriptor; `None` for a folder whose
    /// descriptor is not read. A row's value never outlives its entry,
    /// because it decides who sees the names in the folder.
    descriptor: Option<DescriptorId>,
    /// How many files and folders the folder holds below it, kept beside its
    /// size sum (see `VolumeIndex::compute_folder_sizes`).
    below: Counts,
    /// The date recently changed of the row's entry, which an entry without
    /// a row keeps in its `folder` value instead.
    change_time: ChangeTime,
}

const _: () = assert!(size_of::<Folder>() == 20);

impl Folder {
    /// What an entry without a row reads: no child, no descriptor, nothing
    /// below.
    const EMPTY: Folder = Folder {
        first_child: NIL,
        descriptor: None,
        below: Counts {
            files: 0,
            folders: 0,
        },
        change_time: ChangeTime::UNKNOWN,
    };
}

/// How many rows the folder table can hold: an entry's `folder` value below
/// it names a row, and one from it up holds a [`ChangeTime`].
const ROWS: u32 = 1 << 28;

/// An entry's value in the `folder` column: its row in the folder table, or,
/// while it has none, its [`ChangeTime`]. Most entries are files without a
/// row, so their date recently changed takes no byte of its own; an entry
/// with a row keeps it in the row. Rows take the low values, so finding an
/// entry's row costs one comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FolderOrTime(u32);

/// What a [`FolderOrTime`] holds.
enum Held {
    Row(u32),
    Time(ChangeTime),
}

impl FolderOrTime {
    /// The value of an entry without a row whose time is unknown.
    const UNKNOWN: FolderOrTime = FolderOrTime(ROWS);

    /// # Panics
    ///
    /// When `row` is not below [`ROWS`], which only a volume with that many
    /// folders reaches.
    fn row(row: u32) -> FolderOrTime {
        assert!(row < ROWS, "a volume holds fewer folders than ROWS");
        FolderOrTime(row)
    }

    fn time(time: ChangeTime) -> FolderOrTime {
        FolderOrTime(ROWS + time.0)
    }

    #[inline]
    fn held(self) -> Held {
        if self.0 < ROWS {
            Held::Row(self.0)
        } else {
            Held::Time(ChangeTime(self.0 - ROWS))
        }
    }
}

/// Struct-of-arrays entry storage. Every column is indexed by [`EntryIdx`];
/// one entry exists per link name, so a hard-linked file has several entries
/// sharing an [`Frn`], chained through `next_link`. Entries sharing an
/// interned name are chained through `next_same`/`prev_same` (head in
/// [`NameStore`]); [`super::volume`] keeps those chains exact.
///
/// The values only a folder has live in the folder table ([`Folder`]). An
/// entry gets a row when it first gets a child, a count below it or a
/// descriptor, and keeps it until it is removed, so a file that corrupt data
/// names as a folder still keeps its children.
#[derive(Debug)]
pub(crate) struct EntryTable {
    frn: FrnColumn,
    parent: Buf<EntryIdx>,
    name_id: Buf<NameId>,
    flags: Buf<EntryFlags>,
    size: Buf<u64>,
    mtime: Buf<i64>,
    /// Each entry's date created, [`MTIME_UNKNOWN`] while unknown, held
    /// only while Dates created is on, because it costs 8 bytes an entry.
    created: Option<Buf<i64>>,
    attributes: Buf<PackedAttributes>,
    next_link: Buf<EntryIdx>,
    next_same: Buf<EntryIdx>,
    prev_same: Buf<EntryIdx>,
    /// Doubly-linked sibling chain, kept exact like `next_same`; its head is
    /// [`Folder::first_child`].
    next_child: Buf<EntryIdx>,
    prev_child: Buf<EntryIdx>,
    folder: Buf<FolderOrTime>,
    folders: Buf<Folder>,
    /// The rows of `folders` that no entry holds.
    free_folders: Buf<u32>,
    free: Buf<EntryIdx>,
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
/// [`EntryTable::changed_since`]. Two equal marks have no change noted
/// between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChangeMark {
    changes: u64,
    path_changes: u64,
}

impl EntryTable {
    pub(crate) fn new(ids: IdWidth, pages: Pages) -> Self {
        Self {
            frn: match ids {
                IdWidth::Narrow => FrnColumn::Narrow(pages.buf()),
                IdWidth::Wide => FrnColumn::Wide(pages.buf()),
            },
            parent: pages.buf(),
            name_id: pages.buf(),
            flags: pages.buf(),
            size: pages.buf(),
            mtime: pages.buf(),
            created: None,
            attributes: pages.buf(),
            next_link: pages.buf(),
            next_same: pages.buf(),
            prev_same: pages.buf(),
            next_child: pages.buf(),
            prev_child: pages.buf(),
            folder: pages.buf(),
            folders: pages.buf(),
            free_folders: pages.buf(),
            free: pages.buf(),
            live: 0,
            reused: SlotNote::default(),
            changed: SlotNote::default(),
            path_changes: 0,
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
            self.mtime[i] = mtime;
            if let Some(created) = &mut self.created {
                created[i] = MTIME_UNKNOWN;
            }
            self.attributes[i] = attributes;
            self.next_link[i] = next_link;
            self.next_same[i] = NIL;
            self.prev_same[i] = NIL;
            self.next_child[i] = NIL;
            self.prev_child[i] = NIL;
            // `tombstone` freed the slot's folder row and forgot its time.
            debug_assert_eq!(self.folder[i], FolderOrTime::UNKNOWN);
            idx
        } else {
            let idx = self.frn.len() as EntryIdx;
            self.frn.push(frn);
            push_step(&mut self.parent, parent);
            push_step(&mut self.name_id, name_id);
            push_step(&mut self.flags, flags);
            push_step(&mut self.size, size);
            push_step(&mut self.mtime, mtime);
            if let Some(created) = &mut self.created {
                push_step(created, MTIME_UNKNOWN);
            }
            push_step(&mut self.attributes, attributes);
            push_step(&mut self.next_link, next_link);
            push_step(&mut self.next_same, NIL);
            push_step(&mut self.prev_same, NIL);
            push_step(&mut self.next_child, NIL);
            push_step(&mut self.prev_child, NIL);
            push_step(&mut self.folder, FolderOrTime::UNKNOWN);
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
            self.first_child(idx) == NIL,
            "tombstoning a directory that still has chained children"
        );
        self.next_child[i] = NIL;
        self.prev_child[i] = NIL;
        // The row goes back empty, so the next entry that takes it gets no
        // other folder's descriptor or counts.
        let held = std::mem::replace(&mut self.folder[i], FolderOrTime::UNKNOWN);
        if let Held::Row(row) = held.held() {
            self.folders[row as usize] = Folder::EMPTY;
            push_step(&mut self.free_folders, row);
        }
        push_step(&mut self.free, idx);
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
    /// The folder values of `idx`: its row, or [`Folder::EMPTY`] when it
    /// has none.
    #[inline]
    fn folder_of(&self, idx: EntryIdx) -> &Folder {
        match self.folder[idx as usize].held() {
            Held::Row(row) => &self.folders[row as usize],
            Held::Time(_) => &Folder::EMPTY,
        }
    }
    /// The row of `idx` to change, made when it has none. A new row takes
    /// over the time its entry's `folder` value held.
    fn folder_mut(&mut self, idx: EntryIdx) -> &mut Folder {
        let i = idx as usize;
        let row = match self.folder[i].held() {
            Held::Row(row) => row,
            Held::Time(time) => {
                let row = match self.free_folders.pop() {
                    Some(row) => row,
                    None => {
                        push_step(&mut self.folders, Folder::EMPTY);
                        (self.folders.len() - 1) as u32
                    }
                };
                self.folders[row as usize].change_time = time;
                self.folder[i] = FolderOrTime::row(row);
                row
            }
        };
        &mut self.folders[row as usize]
    }
    /// Whether `idx` has no row: then a value equal to [`Folder::EMPTY`]'s
    /// needs none.
    fn lacks_folder(&self, idx: EntryIdx) -> bool {
        matches!(self.folder[idx as usize].held(), Held::Time(_))
    }
    /// The entry's date recently changed.
    #[inline]
    pub(crate) fn change_time(&self, idx: EntryIdx) -> ChangeTime {
        match self.folder[idx as usize].held() {
            Held::Row(row) => self.folders[row as usize].change_time,
            Held::Time(time) => time,
        }
    }
    #[inline]
    pub(crate) fn set_change_time(&mut self, idx: EntryIdx, time: ChangeTime) {
        let i = idx as usize;
        match self.folder[i].held() {
            Held::Row(row) => self.folders[row as usize].change_time = time,
            Held::Time(_) => self.folder[i] = FolderOrTime::time(time),
        }
    }
    #[inline]
    pub(crate) fn below(&self, idx: EntryIdx) -> Counts {
        self.folder_of(idx).below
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
        self.folder_of(idx).first_child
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
        self.folder_of(idx).descriptor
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
        if below != Folder::EMPTY.below || !self.lacks_folder(idx) {
            self.folder_mut(idx).below = below;
        }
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
            (true, None) => {
                let mut created = Buf::with_capacity_in(self.capacity(), alloc_of(&self.mtime));
                created.resize(self.capacity(), MTIME_UNKNOWN);
                self.created = Some(created);
            }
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
        if child != NIL || !self.lacks_folder(idx) {
            self.folder_mut(idx).first_child = child;
        }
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
        if descriptor.is_some() || !self.lacks_folder(idx) {
            self.folder_mut(idx).descriptor = descriptor;
        }
    }
    /// Every folder's descriptor, for a rewrite of all of them at once. A
    /// free row holds none.
    pub(crate) fn descriptors_mut(&mut self) -> impl Iterator<Item = &mut Option<DescriptorId>> {
        self.folders.iter_mut().map(|folder| &mut folder.descriptor)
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
        compact_column(&mut self.mtime, &remap, live, |mtime| mtime);
        if let Some(created) = &mut self.created {
            compact_column(created, &remap, live, |created| created);
        }
        compact_column(&mut self.attributes, &remap, live, |a| a);
        compact_column(&mut self.next_link, &remap, live, link);
        compact_column(&mut self.next_same, &remap, live, link);
        compact_column(&mut self.prev_same, &remap, live, link);
        compact_column(&mut self.next_child, &remap, live, link);
        compact_column(&mut self.prev_child, &remap, live, link);
        // The rows that entries hold, in the entries' order, without the
        // free ones; a dead slot holds no row.
        let held = self.folders.len() - self.free_folders.len();
        let mut folders = Buf::with_capacity_in(with_headroom(held), alloc_of(&self.folders));
        for value in self.folder.iter_mut() {
            if let Held::Row(row) = value.held() {
                let mut folder = self.folders[row as usize];
                folder.first_child = moved(&remap, folder.first_child);
                *value = FolderOrTime::row(folders.len() as u32);
                folders.push(folder);
            }
        }
        self.folders = folders;
        self.free_folders.clear();
        compact_column(&mut self.folder, &remap, live, |row| row);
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
            + ComponentBytes::of_buf(&self.parent)
            + ComponentBytes::of_buf(&self.name_id)
            + ComponentBytes::of_buf(&self.flags)
            + ComponentBytes::of_buf(&self.size)
            + ComponentBytes::of_buf(&self.mtime)
            + self
                .created
                .as_ref()
                .map_or(ComponentBytes::default(), ComponentBytes::of_buf)
            + ComponentBytes::of_buf(&self.attributes)
            + ComponentBytes::of_buf(&self.next_link)
            + ComponentBytes::of_buf(&self.next_same)
            + ComponentBytes::of_buf(&self.prev_same)
            + ComponentBytes::of_buf(&self.next_child)
            + ComponentBytes::of_buf(&self.prev_child)
            + ComponentBytes::of_buf(&self.folder)
            + ComponentBytes::of_buf(&self.folders)
            + ComponentBytes::of_buf(&self.free_folders)
            + ComponentBytes::of_buf(&self.free)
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
        shrink_vec(&mut self.mtime);
        if let Some(created) = &mut self.created {
            shrink_vec(created);
        }
        shrink_vec(&mut self.attributes);
        shrink_vec(&mut self.next_link);
        shrink_vec(&mut self.next_same);
        shrink_vec(&mut self.prev_same);
        shrink_vec(&mut self.next_child);
        shrink_vec(&mut self.prev_child);
        shrink_vec(&mut self.folder);
        shrink_vec(&mut self.folders);
        shrink_vec(&mut self.free_folders);
        shrink_vec(&mut self.free);
    }

    /// Makes room through `grow` for `entries` new entries, `folders` of
    /// them folders, each column that lacks it in turn, as [`Self::alloc`]
    /// would grow them. A new entry takes a free slot first, and a new
    /// folder a free row, so only the entries and folders past those need
    /// room.
    pub(crate) fn grow_buffers(grow: &impl Grow<Self>, entries: usize, folders: usize) {
        let slots = |t: &Self| entries.saturating_sub(t.free.len());
        let rows = |t: &Self| folders.saturating_sub(t.free_folders.len());
        grow.buffer(|t| t.frn.grown(slots(t)), |t| &mut t.frn);
        grow.buffer(|t| grown_vec(&t.parent, slots(t)), |t| &mut t.parent);
        grow.buffer(|t| grown_vec(&t.name_id, slots(t)), |t| &mut t.name_id);
        grow.buffer(|t| grown_vec(&t.flags, slots(t)), |t| &mut t.flags);
        grow.buffer(|t| grown_vec(&t.size, slots(t)), |t| &mut t.size);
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
            |t| grown_vec(&t.next_child, slots(t)),
            |t| &mut t.next_child,
        );
        grow.buffer(
            |t| grown_vec(&t.prev_child, slots(t)),
            |t| &mut t.prev_child,
        );
        grow.buffer(|t| grown_vec(&t.folder, slots(t)), |t| &mut t.folder);
        grow.buffer(|t| grown_vec(&t.folders, rows(t)), |t| &mut t.folders);
    }
}

/// How many records past twice its length a dense [`FrnMap`] still grows to
/// before [`FrnMap::set`] switches it to the sparse backing.
const DENSE_GROWTH_SLACK: u64 = 1 << 16;

/// Whether dense map `v` grows to hold `record`, rather than switch to the
/// sparse backing: a record it was sized for ([`FrnMap::reserve_records`]),
/// or one not far past its end.
fn dense_reaches(v: &Buf<EntryIdx>, record: u64) -> bool {
    record < v.capacity() as u64 || record <= v.len() as u64 * 2 + DENSE_GROWTH_SLACK
}

/// The hash a wide [`FrnMap`] files the entry of `frn` under, and
/// [`LinkTargets`] the row of `frn`.
fn hash_id(frn: Frn) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    frn.0.hash(&mut h);
    h.finish()
}

/// Maps a file ID to its chain-head [`EntryIdx`].
///
/// On NTFS the map is keyed by the 48-bit MFT record number, not the full
/// ID, so slot reuse is detectable: the caller re-checks the stored entry's
/// full ID and, on a sequence mismatch, treats the slot as free. A build
/// that knows the MFT's record count starts it `Dense`
/// ([`FrnMap::reserve_records`]); otherwise it builds the `Sparse` variant
/// (record numbers arrive before their density is known), and
/// [`FrnMap::densify_if_smaller`] swaps to `Dense` at publish when the
/// record space is compact. A ReFS ID has no record number, so a ReFS
/// volume's map is `Wide`, keyed by the whole ID, and the re-check always
/// finds the same ID.
///
/// The `Wide` map reads the IDs from the entries' `frn` column, which each
/// lookup and change is given.
#[derive(Debug)]
pub(crate) enum FrnMap {
    /// Indexed by record number; [`NIL`] marks an empty slot.
    Dense(Buf<EntryIdx>),
    /// Fallback for sparse / arbitrary record-number spaces.
    Sparse(FxHashMap<u64, EntryIdx>),
    /// Each file's entry, under the hash of its whole 128-bit ID, which the
    /// `frn` column holds, so the map stores no ID of its own.
    Wide(hashbrown::HashTable<EntryIdx, Alloc>),
}

impl FrnMap {
    /// An empty map for IDs `ids` wide: `Wide` for wide IDs, and otherwise a
    /// record-number map, which starts sparse because it is safe for any
    /// record-number space.
    pub(crate) fn new(ids: IdWidth, pages: Pages) -> Self {
        match ids {
            IdWidth::Wide => FrnMap::Wide(pages.table()),
            IdWidth::Narrow => FrnMap::Sparse(FxHashMap::default()),
        }
    }

    #[inline]
    pub(crate) fn get(&self, frn: Frn, entries: &EntryTable) -> Option<EntryIdx> {
        match self {
            FrnMap::Dense(v) => v
                .get(frn.record_number() as usize)
                .copied()
                .filter(|&i| i != NIL),
            FrnMap::Sparse(m) => m.get(&frn.record_number()).copied(),
            FrnMap::Wide(m) => m.find(hash_id(frn), |&i| entries.frn(i) == frn).copied(),
        }
    }

    /// Maps `frn` to `idx`, an entry of `frn`. A dense map switches to the
    /// sparse backing for a record number far past its end: a real MFT grows
    /// a little at a time, but a corrupt journal record can carry any 48-bit
    /// number, and growing the buffer to it would abort the daemon on a
    /// failed allocation.
    #[inline]
    pub(crate) fn set(&mut self, frn: Frn, idx: EntryIdx, entries: &EntryTable) {
        let record = frn.record_number();
        if let FrnMap::Dense(v) = self
            && !dense_reaches(v, record)
        {
            let records = v.iter().enumerate().filter(|&(_, &i)| i != NIL);
            *self = FrnMap::Sparse(records.map(|(r, &i)| (r as u64, i)).collect());
        }
        match self {
            FrnMap::Dense(v) => {
                let r = record as usize;
                if r >= v.len() {
                    reserve_step(v, r + 1 - v.len());
                    v.resize(r + 1, NIL);
                }
                v[r] = idx;
            }
            FrnMap::Sparse(m) => {
                m.insert(record, idx);
            }
            FrnMap::Wide(m) => {
                let hash = hash_id(frn);
                match m.find_mut(hash, |&i| entries.frn(i) == frn) {
                    Some(held) => *held = idx,
                    None => {
                        m.insert_unique(hash, idx, |&i| hash_id(entries.frn(i)));
                    }
                }
            }
        }
    }

    /// A larger copy of the map, with room for `keys` new keys, the highest
    /// of record number `highest`, as [`Self::set`] would grow it; `None` when
    /// the map has the room or the allocation fails. A record number that
    /// [`Self::set`] would not store densely is left to it.
    pub(crate) fn grown(&self, keys: usize, highest: u64, entries: &EntryTable) -> Option<FrnMap> {
        match self {
            FrnMap::Dense(v) => {
                let record = usize::try_from(highest).ok()?;
                if record < v.len() || !dense_reaches(v, highest) {
                    return None;
                }
                grown_vec(v, record + 1 - v.len()).map(FrnMap::Dense)
            }
            FrnMap::Sparse(m) => grown_map(m, keys).map(FrnMap::Sparse),
            FrnMap::Wide(m) => {
                if m.capacity() - m.len() >= keys {
                    return None;
                }
                let hash = |&i: &EntryIdx| hash_id(entries.frn(i));
                let mut grown = hashbrown::HashTable::new_in(*m.allocator());
                grown.try_reserve(m.len() + keys, hash).ok()?;
                for &i in m.iter() {
                    grown.insert_unique(hash(&i), i, hash);
                }
                Some(FrnMap::Wide(grown))
            }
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
    pub(crate) fn remove(&mut self, frn: Frn, entries: &EntryTable) {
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
                if let Ok(held) = m.find_entry(hash_id(frn), |&i| entries.frn(i) == frn) {
                    held.remove();
                }
            }
        }
    }

    /// Makes a record-number map that holds no more than the root dense, in
    /// `pages`, with room for a volume of `records` MFT records, so a build
    /// holds no hash map of every record and does not grow the map. A count
    /// whose room Windows cannot give is ignored; the build then sizes the
    /// map as it goes.
    pub(crate) fn reserve_records(&mut self, records: u64, pages: Pages) {
        let FrnMap::Sparse(m) = self else { return };
        let Ok(records) = usize::try_from(records) else {
            return;
        };
        let mut v = pages.buf();
        if m.len() > 1 || v.try_reserve_exact(records).is_err() {
            return;
        }
        for (&record, &idx) in m.iter() {
            let r = record as usize;
            if r >= v.len() {
                v.resize(r + 1, NIL);
            }
            v[r] = idx;
        }
        *self = FrnMap::Dense(v);
    }

    /// Switches a sparse map to the dense backing, in `pages`, when a buffer
    /// indexed by record number would cost less than the hash map's bucket
    /// array.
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
    /// the buffer if the journal later mints a higher record number.
    pub(crate) fn densify_if_smaller(&mut self, pages: Pages) {
        let FrnMap::Sparse(m) = self else { return };
        let Some(&max) = m.keys().max() else { return };
        let dense_bytes = (u128::from(max) + 1) * size_of::<EntryIdx>() as u128;
        if dense_bytes < u128::from(hash_map_memory(m).allocated) {
            let mut v = pages.buf_with(max as usize + 1);
            v.resize(max as usize + 1, NIL);
            for (&record, &idx) in m.iter() {
                v[record as usize] = idx;
            }
            *self = FrnMap::Dense(v);
        }
    }

    /// Rewrites every entry through an entry compaction's `remap`
    /// ([`EntryTable::compact`]). A wide map's hashes stay, because they
    /// hash the IDs, which move with their entries.
    pub(crate) fn remap(&mut self, remap: &[EntryIdx]) {
        match self {
            FrnMap::Dense(v) => v.iter_mut().for_each(|idx| *idx = moved(remap, *idx)),
            FrnMap::Sparse(m) => m.values_mut().for_each(|idx| *idx = moved(remap, *idx)),
            FrnMap::Wide(m) => m.iter_mut().for_each(|idx| *idx = moved(remap, *idx)),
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
            FrnMap::Dense(v) => ComponentBytes::of_buf(v),
            FrnMap::Sparse(m) => hash_map_memory(m),
            FrnMap::Wide(m) => ComponentBytes::of_hash_table::<EntryIdx>(m.len(), m.capacity()),
        }
    }
}

fn hash_map_memory<K>(m: &FxHashMap<K, EntryIdx>) -> ComponentBytes {
    ComponentBytes::of_hash_table::<(K, EntryIdx)>(m.len(), m.capacity())
}

/// Where each folder link of an index leads, by the link's file ID, in the
/// index's pages, because a target is a path: a path in pageable memory
/// could reach the pagefile.
#[derive(Debug)]
pub(crate) struct LinkTargets {
    /// Each link's row, filed by [`hash_id`] of its file ID.
    rows: hashbrown::HashTable<LinkRow, Alloc>,
    /// The text of every target, one after another, at its row's `start`.
    text: Buf<u8>,
    /// The bytes of `text` that no row names any more.
    garbage: usize,
}

/// One folder link of [`LinkTargets`].
#[derive(Clone, Copy, Debug)]
struct LinkRow {
    frn: Frn,
    start: u32,
    len: u32,
    /// The target is a relative symbolic link's path
    /// ([`ReparseTarget::Relative`]).
    relative: bool,
}

impl LinkTargets {
    pub(crate) fn new(pages: Pages) -> Self {
        Self {
            rows: pages.table(),
            text: pages.buf(),
            garbage: 0,
        }
    }

    /// Where folder link `frn` leads, or `None` when it is no folder link.
    pub(crate) fn get(&self, frn: Frn) -> Option<ReparseTarget> {
        let row = self.rows.find(hash_id(frn), |r| r.frn == frn)?;
        Some(self.target(row).to_target())
    }

    /// Every folder link and where it leads, borrowed, so a caller copies
    /// only the targets it keeps.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (Frn, TargetRef<'_>)> {
        self.rows.iter().map(|row| (row.frn, self.target(row)))
    }

    /// Records that folder link `frn` leads to `target`, or with false that
    /// it is no folder link, because the targets already take 4 GiB, which
    /// only a volume of tens of thousands of links with paths of thousands
    /// of characters reaches.
    pub(crate) fn set(&mut self, frn: Frn, target: &ReparseTarget) -> bool {
        self.remove(frn);
        let (path, relative) = match target {
            ReparseTarget::Absolute(path) => (path, false),
            ReparseTarget::Relative(path) => (path, true),
        };
        if u32::try_from(self.text.len() + path.len()).is_err() {
            return false;
        }
        let (start, len) = (self.text.len() as u32, path.len() as u32);
        reserve_step(&mut self.text, path.len());
        self.text.extend_from_slice(path.as_bytes());
        let row = LinkRow {
            frn,
            start,
            len,
            relative,
        };
        self.rows
            .insert_unique(hash_id(frn), row, |r| hash_id(r.frn));
        true
    }

    /// Forgets folder link `frn`; false when it was none. Once more than
    /// half of the text is no target's, the text is written again.
    pub(crate) fn remove(&mut self, frn: Frn) -> bool {
        let Ok(found) = self.rows.find_entry(hash_id(frn), |r| r.frn == frn) else {
            return false;
        };
        let (row, _) = found.remove();
        self.garbage += row.len as usize;
        if self.garbage > 4096 && self.garbage * 2 > self.text.len() {
            let mut text =
                Buf::with_capacity_in(self.text.len() - self.garbage, alloc_of(&self.text));
            for row in self.rows.iter_mut() {
                let at = row.start as usize;
                row.start = text.len() as u32;
                text.extend_from_slice(&self.text[at..at + row.len as usize]);
            }
            self.text = text;
            self.garbage = 0;
        }
        true
    }

    fn target(&self, row: &LinkRow) -> TargetRef<'_> {
        let at = row.start as usize;
        let path = core::str::from_utf8(&self.text[at..at + row.len as usize])
            .expect("set stores the bytes of a String");
        if row.relative {
            TargetRef::Relative(path)
        } else {
            TargetRef::Absolute(path)
        }
    }
}

/// A [`ReparseTarget`] that [`LinkTargets`] holds, borrowed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TargetRef<'a> {
    Absolute(&'a str),
    Relative(&'a str),
}

impl TargetRef<'_> {
    pub(crate) fn to_target(self) -> ReparseTarget {
        match self {
            TargetRef::Absolute(path) => ReparseTarget::Absolute(path.to_owned()),
            TargetRef::Relative(path) => ReparseTarget::Relative(path.to_owned()),
        }
    }
}
