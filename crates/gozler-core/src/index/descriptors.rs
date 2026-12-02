//! Folder security descriptors, each distinct one kept once per index.
//!
//! A folder's descriptor decides which users may list it, and so who sees
//! the entries in it. Volumes have few distinct descriptors, because a folder
//! usually inherits its parent's permissions, so the entry table keeps a
//! 4-byte [`DescriptorId`] per folder and this table keeps the bytes. The
//! index compares descriptors only as bytes; it never parses one. Whether a
//! caller may list a folder is the caller's answer, which a request asks
//! once per descriptor ([`Listable`]).
//!
//! Within one index instance the table only gains descriptors, so an ID keeps
//! its bytes and a request's answers stay valid to its end; an ID past their
//! end is new and hidden. [`DescriptorTable::collect`] is the one exception.
//! It drops the descriptors no folder uses, because a user who may change a
//! folder's permissions could otherwise grow the table without bound by
//! changing them in a loop, and so the index takes a new instance. The cost
//! is that running searches and result snapshots on the volume start again;
//! a descriptor generation beside the instance would avoid that, but every
//! path that checks the instance would then check it too.
//!
//! A volume with explicit permissions on each of millions of folders would
//! make the table large, and every filtered request slow; collection cannot
//! help there. No such volume has been measured.

use core::num::NonZeroU32;

use super::store::{Alloc, Buf, ComponentBytes, Pages, hash_bytes, reserve_step};

/// One distinct descriptor of one index instance. IDs start at 1 and are
/// only ever added while the instance lives, so an ID names the same bytes
/// for the instance's whole life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DescriptorId(NonZeroU32);

// The descriptor column takes 4 bytes an entry, `None` included.
const _: () = assert!(size_of::<Option<DescriptorId>>() == 4);

impl DescriptorId {
    /// The ID's place in the table's and the answers' vectors.
    pub(crate) fn slot(self) -> usize {
        self.0.get() as usize - 1
    }
}

/// What one descriptor costs the table besides its bytes: its end and its
/// lookup bucket.
const PER_ID: u64 = (size_of::<u32>() + size_of::<DescriptorId>() + 1) as u64;

/// How many bytes the table may grow past twice what its last
/// [`DescriptorTable::collect`] kept before it asks for the next one.
const SLACK: u64 = 1 << 20;

/// Every distinct descriptor of one index, by [`DescriptorId`], in the
/// index's pages: every filtered request reads them under the index's read
/// lock ([`Self::listable`]).
#[derive(Debug)]
pub(crate) struct DescriptorTable {
    /// The bytes of every ID, one after another, in ID order.
    bytes: Buf<u8>,
    /// Where the bytes of each ID end in `bytes`, at [`DescriptorId::slot`].
    ends: Buf<u32>,
    /// The IDs, hashed by their bytes, so equal bytes always get the same ID.
    by_bytes: hashbrown::HashTable<DescriptorId, Alloc>,
    /// What every ID costs: its bytes plus [`PER_ID`].
    held: u64,
    /// `held` right after the last [`Self::collect`]: what the folders used
    /// then.
    kept: u64,
}

/// The bytes of the ID at `slot`, from a table's `bytes` and `ends`.
fn bytes_in<'a>(bytes: &'a [u8], ends: &[u32], slot: usize) -> &'a [u8] {
    let start = slot
        .checked_sub(1)
        .map_or(0, |before| ends[before] as usize);
    &bytes[start..ends[slot] as usize]
}

impl DescriptorTable {
    pub(crate) fn new(pages: Pages) -> Self {
        Self {
            bytes: pages.buf(),
            ends: pages.buf(),
            by_bytes: pages.table(),
            held: 0,
            kept: 0,
        }
    }

    /// The ID of `descriptor`, added when the table does not hold it yet;
    /// `None` when the table is full, with 4 GiB of distinct descriptors or
    /// 2^32 of them, which no measured volume nears.
    pub(crate) fn id_of(&mut self, descriptor: &[u8]) -> Option<DescriptorId> {
        let hash = hash_bytes(descriptor);
        if let Some(&id) = self.by_bytes.find(hash, |&id| self.bytes(id) == descriptor) {
            return Some(id);
        }
        let end = u32::try_from(self.bytes.len() + descriptor.len()).ok()?;
        let id = (u32::try_from(self.ends.len() + 1).ok())
            .and_then(NonZeroU32::new)
            .map(DescriptorId)?;
        reserve_step(&mut self.bytes, descriptor.len());
        self.bytes.extend_from_slice(descriptor);
        reserve_step(&mut self.ends, 1);
        self.ends.push(end);
        self.held += descriptor.len() as u64 + PER_ID;
        let Self {
            bytes,
            ends,
            by_bytes,
            ..
        } = self;
        by_bytes.insert_unique(hash, id, |&i| hash_bytes(bytes_in(bytes, ends, i.slot())));
        Some(id)
    }

    /// Whether the table has grown enough since the last [`Self::collect`]
    /// that the descriptors no folder uses any more may be worth dropping.
    /// The threshold doubles with what a collection keeps, so a volume that
    /// only gains descriptors pays for few collections.
    pub(crate) fn wants_collection(&self) -> bool {
        self.held > 2 * self.kept + SLACK
    }

    /// Keeps only the descriptors that `column` names, under new IDs in a
    /// new table in `pages`, and rewrites `column` to them. Every ID given
    /// out before changes meaning, so the caller must make sure that nothing
    /// keeps one. The kept descriptors fit, because they fitted before.
    pub(crate) fn collect<'a>(
        &mut self,
        column: impl Iterator<Item = &'a mut Option<DescriptorId>>,
        pages: Pages,
    ) {
        let mut kept = DescriptorTable::new(pages);
        let mut new_ids: Vec<Option<DescriptorId>> = vec![None; self.ends.len()];
        for id in column {
            let Some(old) = *id else { continue };
            let new = &mut new_ids[old.slot()];
            if new.is_none() {
                *new = kept.id_of(self.bytes(old));
            }
            *id = *new;
        }
        kept.kept = kept.held;
        *self = kept;
    }

    /// Asks `may_list` once for every descriptor of the table.
    pub(crate) fn listable(&self, may_list: &dyn Fn(&[u8]) -> bool) -> Listable {
        Listable(
            (0..self.ends.len())
                .map(|slot| may_list(bytes_in(&self.bytes, &self.ends, slot)))
                .collect(),
        )
    }

    /// The bytes of `id`, which this table gave out.
    pub(crate) fn bytes(&self, id: DescriptorId) -> &[u8] {
        bytes_in(&self.bytes, &self.ends, id.slot())
    }

    pub(crate) fn memory(&self) -> ComponentBytes {
        ComponentBytes::of_buf(&self.bytes)
            + ComponentBytes::of_buf(&self.ends)
            + ComponentBytes::of_hash_table::<DescriptorId>(
                self.by_bytes.len(),
                self.by_bytes.capacity(),
            )
    }
}

/// One request's answers for one volume: whether the caller may list a
/// folder with each descriptor, made by [`VolumeIndex::listable`]. They hold
/// for the index instance they were made on, because IDs keep their bytes
/// there; an ID added after them is hidden.
///
/// [`VolumeIndex::listable`]: super::VolumeIndex::listable
#[derive(Debug)]
pub struct Listable(Vec<bool>);

impl Listable {
    /// Whether the caller may list a folder with descriptor `id`.
    pub(crate) fn lists(&self, id: DescriptorId) -> bool {
        self.0.get(id.slot()).copied().unwrap_or(false)
    }
}

/// What one request sees of one volume's index.
#[derive(Debug)]
pub enum SeenBy {
    /// A user who sees every file: every entry.
    Everything,
    /// A filtered user: the entries in the folders these answers let them
    /// list.
    Filtered(Listable),
}
