//! Compact binary encoding for `Results` pages.
//!
//! JSON stays fine for the tiny control messages (Hello / Status / Error /
//! every request), but a large result set ships millions of names, and JSON
//! would escape, re-scan and allocate each one. A page is instead encoded as
//! length-prefixed raw name bytes and flag bytes.
//!
//! No item carries its full path. A reply sends each folder its items are in
//! once, as its parent and its name, before the first item that needs it,
//! and an item names its folder and carries only its own name. So the bytes
//! of a reply grow with the names, not with the folder depth: on a volume of
//! 2.15 million entries the pipe carries 73 MB instead of 251 MB of full
//! paths, and a tree 200 folders deep costs no more per item than a flat one.
//!
//! One frame payload is `[tag: u8][body]`. The tag lets the client dispatch a
//! frame without guessing: [`RESP_TAG_JSON`] bodies are JSON `Response`s (all
//! the control messages), [`RESP_TAG_RESULTS`] bodies are one results page:
//!
//! ```text
//! total:      u64 LE    match count less the rows left out so far; the last page's holds
//! generation: u64 LE
//! page_flags: u8        bit0 more, bit1 volumes_incomplete, bit2 metadata_pending,
//!                       bit3 has_sums, bit4 identities, bit5 writes_partial,
//!                       bit6 matches_changed
//! folder_count: u32 LE  folders this page adds to the reply's folders
//! folder_count folders, each:
//!   parent:   u32 LE    the reply's id of its parent folder; u32::MAX for a
//!                       volume's root
//!   name_len: u32 LE
//!   name:     name_len bytes   WTF-8; a root's name is its mount prefix
//!                              without the last separator
//!   volume_len: u32 LE  iff a root and identities
//!   volume:   volume_len bytes  the volume's GUID path, UTF-8
//! count:      u32 LE    items in this page
//! count items, each:
//!   folder:   u32 LE    the reply's id of the item's folder
//!   name_len: u32 LE
//!   name:     name_len bytes   WTF-8
//!   iflags:   u8        bit0 is_dir, bit1 has_size, bit2 has_mtime,
//!                       bit3 has_attributes, bit4 gone: a row of a result
//!                       snapshot whose file is gone, whose folder is
//!                       u32::MAX and whose name is empty, with no other bit;
//!                       bit5 has_created, bit6 has_counts, bit7 has_writes
//!   size:     u64 LE    iff has_size
//!   mtime:    i64 LE    iff has_mtime
//!   created:  i64 LE    iff has_created
//!   attributes: u32 LE  iff has_attributes: `FILE_ATTRIBUTE_*` bits
//!   files:    u32 LE    iff has_counts: the files below a folder
//!   folders:  u32 LE    iff has_counts: the folders below a folder
//!   writes:   u32 LE    iff has_writes: the writes of the last hour
//!   written:  u64 LE    iff has_writes: the bytes those writes are known to
//!                       have put on disk
//!   write_marks: u8     iff has_writes: `index::writes::Marks`
//!   file_id:  u128 LE   iff identities, and not a gone row
//! sums, iff has_sums, after the items:
//!   files:                u64 LE
//!   file_bytes:           u64 LE  the files whose size is known
//!   files_without_size:   u64 LE
//!   folders:              u64 LE
//!   folder_bytes:         u64 LE
//!   sums_flags:           u8      bit0 folder_bytes_at_least
//! ```
//!
//! A folder's id is its place among the folders the reply has sent, from 0,
//! across all its pages, so the id itself is not sent. The decoder refuses a
//! parent or an item folder that the reply has not sent yet, so a malformed
//! page is an error and can never make a loop of folders.
//!
//! Names travel as raw WTF-8, exactly the bytes the daemon stored. The decoder
//! joins them into the full path, lossy-decodes it to `ResultItem::path` and,
//! when it was not valid UTF-8, reconstructs the exact UTF-16 into `path_u16`
//! from the same bytes. A separator always sits between two names, so the
//! join never splits a surrogate pair.

use smallvec::SmallVec;

use super::frame::{begin_frame, end_frame};
use super::types::{
    FileIdentity, ItemWrites, MAX_SERVER_FRAME, PAGE_ROWS, QueryResults, ResultItem, Want,
};
use crate::attributes::Attributes;
use crate::index::Counts;
use crate::index::writes::Marks;
use crate::query::{
    FolderId, IndexedVolume, MatchSums, ResultNames, ResultRows, ResultSnapshotGone, RowView,
    SnapshotRow, SnapshotRows,
};
use crate::types::Frn;
use crate::wtf8;

/// Response frame tag: the body is a JSON [`super::Response`].
pub const RESP_TAG_JSON: u8 = 0;
/// Response frame tag: the body is a binary results page (this module).
pub const RESP_TAG_RESULTS: u8 = 1;
/// Response frame tag: the body is a binary tree page ([`super::tree`]). Only
/// a [`Request::Tree`](super::Request::Tree) is answered with one.
pub const RESP_TAG_TREE: u8 = 2;

const FLAG_MORE: u8 = 1;
const FLAG_VOLUMES_INCOMPLETE: u8 = 1 << 1;
const FLAG_METADATA_PENDING: u8 = 1 << 2;
const FLAG_SUMS: u8 = 1 << 3;
const FLAG_IDENTITIES: u8 = 1 << 4;
const FLAG_WRITES_PARTIAL: u8 = 1 << 5;
const FLAG_MATCHES_CHANGED: u8 = 1 << 6;

/// The sums' bytes after the items.
const SUMS_LEN: usize = 5 * 8 + 1;
const SUMS_FOLDER_BYTES_AT_LEAST: u8 = 1;

const IFLAG_IS_DIR: u8 = 1;
const IFLAG_HAS_SIZE: u8 = 1 << 1;
const IFLAG_HAS_MTIME: u8 = 1 << 2;
const IFLAG_HAS_ATTRIBUTES: u8 = 1 << 3;
const IFLAG_GONE: u8 = 1 << 4;
const IFLAG_HAS_CREATED: u8 = 1 << 5;
const IFLAG_HAS_COUNTS: u8 = 1 << 6;
const IFLAG_HAS_WRITES: u8 = 1 << 7;

/// A folder's parent field for a volume's root.
const NO_PARENT: u32 = u32::MAX;

/// The longest volume text the decoder takes. Each item gets its own copy,
/// so a frame of many items under one huge volume text would ask for
/// terabytes; a GUID path, `\\?\Volume{GUID}\`, is far shorter.
const MAX_VOLUME_LEN: usize = 64;

/// A truncated or malformed binary page.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("malformed binary page: {0}")]
pub struct BinError(&'static str);

/// The folders of a reply's [`ResultNames`] that its pages have sent, with
/// the id each was sent under, so each folder travels once per reply. The
/// table may grow between pages.
#[derive(Default)]
pub struct SentFolders {
    ids: Vec<Option<u32>>,
    next: u32,
}

/// What a page's header says that is known only once its items are read.
#[derive(Clone, Copy, Debug)]
pub struct PageEnd {
    /// The full match count, less the rows left out so far.
    pub total: u64,
    /// Another page of the same query follows.
    pub more: bool,
    pub volumes_incomplete: bool,
}

/// One item of a results page.
#[derive(Clone, Copy, Debug)]
pub struct PageItem<'a> {
    /// The folder that holds the item, in the reply's [`ResultNames`].
    pub folder: FolderId,
    /// The item's own name (WTF-8).
    pub name: &'a [u8],
    pub is_dir: bool,
    pub size: Option<u64>,
    pub mtime: Option<i64>,
    pub created: Option<i64>,
    pub attributes: Option<Attributes>,
    pub counts: Option<Counts>,
    pub writes: Option<ItemWrites>,
    /// Sent when the page carries identities.
    pub file_id: Frn,
}

/// One results page, built as a complete frame: the daemon
/// [`push`](Self::push)es items until the page refuses one, then
/// [`finish`](Self::finish)es it and writes it to the pipe.
pub struct ResultsPage {
    /// The frame up to and including the folders.
    frame: Vec<u8>,
    /// The items, which follow the folders and their count.
    items: Vec<u8>,
    /// Where the payload starts in `frame`, after the length prefix.
    payload_at: usize,
    /// Where the header's total, flags byte and folder count sit in `frame`;
    /// [`finish`](Self::finish) fills them in.
    total_at: usize,
    flags_at: usize,
    folder_count_at: usize,
    folder_count: u32,
    count: u32,
    /// Written after the items by [`finish`](Self::finish).
    sums: Option<MatchSums>,
    /// Each root sent names its volume, and each item its file ID.
    identities: bool,
}

impl ResultsPage {
    /// Starts a page whose header carries these fields; [`Self::finish`]
    /// writes the rest. `rows_left`, the rows still to send, sizes the buffer.
    pub fn new(metadata_pending: bool, rows_left: usize) -> Self {
        Self::in_buffer(Vec::new(), metadata_pending, rows_left)
    }

    /// [`Self::new`], building the page in `buffer`, whose bytes it drops.
    /// [`Self::finish`] returns the frame in that buffer, so a sender of many
    /// pages can build each page in the buffer of one already sent.
    pub fn in_buffer(mut buffer: Vec<u8>, metadata_pending: bool, rows_left: usize) -> Self {
        // ~48 bytes per item covers a typical name and its fields without a
        // regrow mid-page.
        let rows = rows_left.min(PAGE_ROWS as usize);
        buffer.clear();
        buffer.reserve(rows * 48);
        let mut frame = Vec::with_capacity(4096);
        // The buffer is empty, so the frame starts at 0, where `finish` ends it.
        begin_frame(&mut frame);
        let payload_at = frame.len();
        frame.push(RESP_TAG_RESULTS);
        let total_at = frame.len();
        frame.extend_from_slice(&0u64.to_le_bytes());
        // The generation, which is always 0 and keeps its place in the layout.
        frame.extend_from_slice(&0u64.to_le_bytes());
        let mut flags = 0u8;
        if metadata_pending {
            flags |= FLAG_METADATA_PENDING;
        }
        let flags_at = frame.len();
        frame.push(flags);
        let folder_count_at = frame.len();
        frame.extend_from_slice(&0u32.to_le_bytes());
        Self {
            frame,
            items: buffer,
            payload_at,
            total_at,
            flags_at,
            folder_count_at,
            folder_count: 0,
            count: 0,
            sums: None,
            identities: false,
        }
    }

    /// Sets the page's [`QueryResults::writes_partial`].
    pub fn with_writes_partial(mut self, writes_partial: bool) -> Self {
        if writes_partial {
            self.frame[self.flags_at] |= FLAG_WRITES_PARTIAL;
        }
        self
    }

    /// Sets the page's [`QueryResults::matches_changed`].
    pub fn with_matches_changed(mut self, matches_changed: bool) -> Self {
        if matches_changed {
            self.frame[self.flags_at] |= FLAG_MATCHES_CHANGED;
        }
        self
    }

    /// Makes the page carry `sums` after its items. Called before the first
    /// [`push`](Self::push), which keeps room for them.
    pub fn with_sums(mut self, sums: Option<MatchSums>) -> Self {
        if sums.is_some() {
            self.frame[self.flags_at] |= FLAG_SUMS;
        }
        self.sums = sums;
        self
    }

    /// Makes the page carry each item's [`FileIdentity`] when `identities`:
    /// its file ID, and its volume's GUID path with each root the page sends,
    /// which the reply's [`ResultNames`] must name. Every page of a reply
    /// says the same, because a later page's items name the roots of earlier
    /// pages. Called before the first [`push`](Self::push).
    pub fn with_identities(mut self, identities: bool) -> Self {
        if identities {
            self.frame[self.flags_at] |= FLAG_IDENTITIES;
        }
        self.identities = identities;
        self
    }

    /// Appends `item`, after each folder above it that `sent` says the reply
    /// has not sent yet, or returns `false` and leaves the page and `sent`
    /// unchanged when the page is full: it holds [`PAGE_ROWS`] items, or the
    /// item and its new folders would take the payload past
    /// [`MAX_SERVER_FRAME`], the cap a client decodes with. An empty page
    /// takes any item, so every page holds at least one; the hop limit keeps
    /// an item's folders far below the cap.
    pub fn push(
        &mut self,
        item: PageItem<'_>,
        names: &ResultNames,
        sent: &mut SentFolders,
    ) -> bool {
        if self.count == PAGE_ROWS {
            return false;
        }
        let (frame_before, items_before) = (self.frame.len(), self.items.len());
        let (folders_before, next_before) = (self.folder_count, sent.next);
        if sent.ids.len() < names.folder_count() {
            sent.ids.resize(names.folder_count(), None);
        }

        // The folders this item needs that the reply has not sent, nearest
        // first; they are sent from the root down.
        let mut unsent: SmallVec<[FolderId; 32]> = SmallVec::new();
        let mut cur = Some(item.folder);
        while let Some(folder) = cur
            && sent.ids[folder.index()].is_none()
        {
            unsent.push(folder);
            cur = names.parent(folder);
        }
        for &folder in unsent.iter().rev() {
            let parent = names.parent(folder).map_or(NO_PARENT, |parent| {
                sent.ids[parent.index()].expect("a folder's parent is sent before it")
            });
            push_named(&mut self.frame, parent, names.folder_name(folder));
            if self.identities && parent == NO_PARENT {
                let volume = names
                    .volume(folder)
                    .expect("the roots of a reply that sends identities name their volume");
                push_bytes(&mut self.frame, volume.as_bytes());
            }
            sent.ids[folder.index()] = Some(sent.next);
            sent.next += 1;
            self.folder_count += 1;
        }

        let folder = sent.ids[item.folder.index()].expect("the item's folder is sent");
        push_named(&mut self.items, folder, item.name);
        let mut iflags = 0u8;
        if item.is_dir {
            iflags |= IFLAG_IS_DIR;
        }
        if item.size.is_some() {
            iflags |= IFLAG_HAS_SIZE;
        }
        if item.mtime.is_some() {
            iflags |= IFLAG_HAS_MTIME;
        }
        if item.created.is_some() {
            iflags |= IFLAG_HAS_CREATED;
        }
        if item.attributes.is_some() {
            iflags |= IFLAG_HAS_ATTRIBUTES;
        }
        if item.counts.is_some() {
            iflags |= IFLAG_HAS_COUNTS;
        }
        if item.writes.is_some() {
            iflags |= IFLAG_HAS_WRITES;
        }
        self.items.push(iflags);
        if let Some(s) = item.size {
            self.items.extend_from_slice(&s.to_le_bytes());
        }
        if let Some(m) = item.mtime {
            self.items.extend_from_slice(&m.to_le_bytes());
        }
        if let Some(c) = item.created {
            self.items.extend_from_slice(&c.to_le_bytes());
        }
        if let Some(a) = item.attributes {
            self.items.extend_from_slice(&a.bits().to_le_bytes());
        }
        if let Some(c) = item.counts {
            self.items.extend_from_slice(&c.files.to_le_bytes());
            self.items.extend_from_slice(&c.folders.to_le_bytes());
        }
        if let Some(w) = item.writes {
            self.items.extend_from_slice(&w.writes.to_le_bytes());
            self.items.extend_from_slice(&w.written.to_le_bytes());
            self.items.push(w.marks.0);
        }
        if self.identities {
            self.items.extend_from_slice(&item.file_id.0.to_le_bytes());
        }

        let trailer = if self.sums.is_some() { SUMS_LEN } else { 0 };
        let payload = self.frame.len() - self.payload_at + 4 + self.items.len() + trailer;
        if self.count > 0 && payload > MAX_SERVER_FRAME as usize {
            self.frame.truncate(frame_before);
            self.items.truncate(items_before);
            self.folder_count = folders_before;
            for &folder in &unsent {
                sent.ids[folder.index()] = None;
            }
            sent.next = next_before;
            return false;
        }
        self.count += 1;
        true
    }

    /// Appends a row of a result snapshot whose file is gone, or returns
    /// `false` when the page is full.
    pub fn push_gone(&mut self) -> bool {
        if self.count == PAGE_ROWS {
            return false;
        }
        push_named(&mut self.items, NO_PARENT, b"");
        self.items.push(IFLAG_GONE);
        self.count += 1;
        true
    }

    /// Completes the frame with the header fields of `end`.
    pub fn finish(mut self, end: PageEnd) -> Vec<u8> {
        self.frame[self.total_at..self.total_at + size_of::<u64>()]
            .copy_from_slice(&end.total.to_le_bytes());
        if end.more {
            self.frame[self.flags_at] |= FLAG_MORE;
        }
        if end.volumes_incomplete {
            self.frame[self.flags_at] |= FLAG_VOLUMES_INCOMPLETE;
        }
        self.frame[self.folder_count_at..self.folder_count_at + size_of::<u32>()]
            .copy_from_slice(&self.folder_count.to_le_bytes());
        self.frame.extend_from_slice(&self.count.to_le_bytes());
        // The items are most of the page, so the frame is completed in their
        // buffer, the one `in_buffer` took: the header and the folders move
        // in before them.
        let mut frame = self.items;
        frame.splice(0..0, self.frame.iter().copied());
        if let Some(sums) = self.sums {
            for value in [
                sums.files,
                sums.file_bytes,
                sums.files_without_size,
                sums.folders,
                sums.folder_bytes,
            ] {
                frame.extend_from_slice(&value.to_le_bytes());
            }
            frame.push(if sums.folder_bytes_at_least {
                SUMS_FOLDER_BYTES_AT_LEAST
            } else {
                0
            });
        }
        end_frame(&mut frame, 0);
        frame
    }
}

/// Reads the next page of `rows` and encodes it as one results page frame,
/// each row with the values that `wants` asks for. `sent` holds the folders
/// the reply's earlier pages sent. Returns the frame, built in `buffer`
/// ([`ResultsPage::in_buffer`]), and whether rows are left.
pub fn encode_page<V: IndexedVolume>(
    rows: &mut ResultRows<V>,
    wants: &[Want],
    sent: &mut SentFolders,
    buffer: Vec<u8>,
) -> (Vec<u8>, bool) {
    let mut page = ResultsPage::in_buffer(buffer, rows.metadata_pending(), rows.rows_left())
        .with_writes_partial(rows.writes_partial())
        .with_sums(rows.sums())
        .with_identities(wants.contains(&Want::Identity));
    let values = Values::of(wants);
    let more = rows.page(PAGE_ROWS as usize, |row, names| {
        page.push(values.item(row), names, sent)
    });
    let end = PageEnd {
        total: rows.total(),
        more,
        volumes_incomplete: rows.volumes_incomplete(),
    };
    (page.finish(end), more)
}

/// Reads the next page of a result snapshot's `rows` and encodes it as one
/// results page frame, each row with the values that `wants` asks for, and
/// a gone row as such; the page carries the search's sums when `wants`
/// holds [`Want::Sums`], and whether [`SnapshotRows::check_matches`] found
/// that the matches changed. `sent` holds the folders the reply's earlier
/// pages sent. Returns the frame, built in `buffer`
/// ([`ResultsPage::in_buffer`]), and whether rows are left.
///
/// # Errors
///
/// [`ResultSnapshotGone`] when a volume's index was replaced since the
/// search.
pub fn encode_snapshot_page<V: IndexedVolume>(
    rows: &mut SnapshotRows<'_, V>,
    wants: &[Want],
    sent: &mut SentFolders,
    buffer: Vec<u8>,
) -> Result<(Vec<u8>, bool), ResultSnapshotGone> {
    let sums = rows.sums().filter(|_| wants.contains(&Want::Sums));
    let mut page = ResultsPage::in_buffer(buffer, rows.metadata_pending(), rows.rows_left())
        .with_writes_partial(rows.writes_partial())
        .with_matches_changed(rows.matches_changed())
        .with_sums(sums)
        .with_identities(wants.contains(&Want::Identity));
    let values = Values::of(wants);
    let more = rows.page(PAGE_ROWS as usize, |row, names| match row {
        SnapshotRow::Row(row) => page.push(values.item(row), names, sent),
        SnapshotRow::Gone => page.push_gone(),
    })?;
    let end = PageEnd {
        total: rows.total(),
        more,
        volumes_incomplete: rows.volumes_incomplete(),
    };
    Ok((page.finish(end), more))
}

/// Which of each row's values a request asks for, read from its wants once
/// per page instead of once per row.
#[derive(Clone, Copy)]
struct Values {
    size: bool,
    mtime: bool,
    created: bool,
    attributes: bool,
    counts: bool,
    writes: bool,
}

impl Values {
    fn of(wants: &[Want]) -> Self {
        Values {
            size: wants.contains(&Want::Size),
            mtime: wants.contains(&Want::DateModified),
            created: wants.contains(&Want::DateCreated),
            attributes: wants.contains(&Want::Attributes),
            counts: wants.contains(&Want::Counts),
            writes: wants.contains(&Want::Writes),
        }
    }

    /// The item of `row` with these values.
    fn item(self, row: RowView<'_>) -> PageItem<'_> {
        PageItem {
            folder: row.folder,
            name: row.name,
            is_dir: row.is_dir,
            size: self.size.then_some(row.size).flatten(),
            mtime: self.mtime.then_some(row.mtime).flatten(),
            created: self.created.then_some(row.created).flatten(),
            attributes: self.attributes.then_some(row.attributes),
            counts: self.counts.then_some(row.counts).flatten(),
            // Read only when asked: one lookup in the table for each row.
            writes: self
                .writes
                .then(|| row.writes())
                .flatten()
                .map(|values| ItemWrites {
                    writes: values.writes,
                    written: values.written,
                    marks: values.marks,
                }),
            file_id: row.file_id,
        }
    }
}

/// Appends a folder or an item as the page lays both out: an id, then a
/// length-prefixed name.
fn push_named(out: &mut Vec<u8>, id: u32, name: &[u8]) {
    out.extend_from_slice(&id.to_le_bytes());
    push_bytes(out, name);
}

/// Appends `bytes` after their length.
pub(super) fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Reads a page's fields in their order, each checked against its end.
pub(super) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }
    /// The bytes not read yet.
    pub(super) fn left(&self) -> usize {
        self.buf.len() - self.pos
    }
    pub(super) fn u8(&mut self) -> Result<u8, BinError> {
        let b = *self.buf.get(self.pos).ok_or(BinError("truncated"))?;
        self.pos += 1;
        Ok(b)
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N], BinError> {
        let end = self.pos.checked_add(N).ok_or(BinError("overflow"))?;
        let slice = self.buf.get(self.pos..end).ok_or(BinError("truncated"))?;
        self.pos = end;
        Ok(slice.try_into().expect("slice len N"))
    }
    pub(super) fn u32(&mut self) -> Result<u32, BinError> {
        Ok(u32::from_le_bytes(self.arr()?))
    }
    pub(super) fn u64(&mut self) -> Result<u64, BinError> {
        Ok(u64::from_le_bytes(self.arr()?))
    }
    pub(super) fn i64(&mut self) -> Result<i64, BinError> {
        Ok(i64::from_le_bytes(self.arr()?))
    }
    fn u128(&mut self) -> Result<u128, BinError> {
        Ok(u128::from_le_bytes(self.arr()?))
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], BinError> {
        let end = self.pos.checked_add(n).ok_or(BinError("overflow"))?;
        let slice = self.buf.get(self.pos..end).ok_or(BinError("truncated"))?;
        self.pos = end;
        Ok(slice)
    }
    fn name(&mut self) -> Result<&'a [u8], BinError> {
        let len = self.u32()? as usize;
        self.bytes(len)
    }
    pub(super) fn text(&mut self) -> Result<&'a str, BinError> {
        core::str::from_utf8(self.name()?).map_err(|_| BinError("a text is not UTF-8"))
    }
    fn volume(&mut self) -> Result<&'a str, BinError> {
        let volume = self.text()?;
        if volume.len() > MAX_VOLUME_LEN {
            return Err(BinError("a volume is too long"));
        }
        Ok(volume)
    }
}

/// Decodes a results-page frame payload (the bytes AFTER the tag byte) into a
/// [`QueryResults`], adding the page's folders to `names`, which holds the
/// folders of the reply's earlier pages: one `names` serves every page of a
/// reply, in order, and a new reply starts with an empty one. Bounds-checked
/// against truncation.
pub fn decode_results_payload(
    body: &[u8],
    names: &mut ResultNames,
) -> Result<QueryResults, BinError> {
    let mut r = Reader::new(body);
    let total = r.u64()?;
    let generation = r.u64()?;
    let flags = r.u8()?;
    let identities = flags & FLAG_IDENTITIES != 0;
    let folder_count = r.u32()?;
    for _ in 0..folder_count {
        let parent = match r.u32()? {
            NO_PARENT => None,
            parent => Some(
                names
                    .folder_at(parent)
                    .ok_or(BinError("a folder's parent was not sent before it"))?,
            ),
        };
        let name = r.name()?;
        // An id must stay below NO_PARENT, which names no folder.
        if names.folder_count() >= NO_PARENT as usize {
            return Err(BinError("too many folders"));
        }
        if parent.is_none() && identities {
            names.push_root(name, r.volume()?);
        } else {
            names.push_folder(parent, name);
        }
    }
    let count = r.u32()? as usize;
    let mut items = Vec::with_capacity(count.min(PAGE_ROWS as usize));
    let mut path = Vec::new();
    for _ in 0..count {
        let folder = r.u32()?;
        let name = r.name()?;
        let iflags = r.u8()?;
        if iflags & IFLAG_GONE != 0 {
            if iflags != IFLAG_GONE || folder != NO_PARENT || !name.is_empty() {
                return Err(BinError("a gone row carries a field"));
            }
            items.push(ResultItem::gone());
            continue;
        }
        let folder = names
            .folder_at(folder)
            .ok_or(BinError("an item's folder was not sent before it"))?;
        let size = (iflags & IFLAG_HAS_SIZE != 0)
            .then(|| r.u64())
            .transpose()?;
        let mtime = (iflags & IFLAG_HAS_MTIME != 0)
            .then(|| r.i64())
            .transpose()?;
        let created = (iflags & IFLAG_HAS_CREATED != 0)
            .then(|| r.i64())
            .transpose()?;
        let attributes = (iflags & IFLAG_HAS_ATTRIBUTES != 0)
            .then(|| {
                Attributes::try_from(r.u32()?).map_err(|_| BinError("unindexed attribute bits"))
            })
            .transpose()?;
        let counts = (iflags & IFLAG_HAS_COUNTS != 0)
            .then(|| -> Result<Counts, BinError> {
                Ok(Counts {
                    files: r.u32()?,
                    folders: r.u32()?,
                })
            })
            .transpose()?;
        let writes = (iflags & IFLAG_HAS_WRITES != 0)
            .then(|| -> Result<ItemWrites, BinError> {
                Ok(ItemWrites {
                    writes: r.u32()?,
                    written: r.u64()?,
                    marks: Marks(r.u8()?),
                })
            })
            .transpose()?;
        let identity = identities
            .then(|| -> Result<Box<FileIdentity>, BinError> {
                let file_id = Frn(r.u128()?);
                let volume = names
                    .volume(folder)
                    .ok_or(BinError("an item's volume was not sent"))?;
                Ok(Box::new(FileIdentity {
                    volume: volume.to_owned(),
                    file_id,
                }))
            })
            .transpose()?;
        names.full_path_into(folder, name, &mut path);
        let lossy = core::str::from_utf8(&path).is_err();
        items.push(ResultItem {
            path: wtf8::to_string_lossy(&path),
            path_u16: lossy.then(|| wtf8::to_utf16(&path)),
            size,
            mtime_ft: mtime,
            created_ft: created,
            is_dir: iflags & IFLAG_IS_DIR != 0,
            attributes,
            counts,
            writes,
            identity,
        });
    }
    let sums = (flags & FLAG_SUMS != 0)
        .then(|| -> Result<MatchSums, BinError> {
            Ok(MatchSums {
                files: r.u64()?,
                file_bytes: r.u64()?,
                files_without_size: r.u64()?,
                folders: r.u64()?,
                folder_bytes: r.u64()?,
                folder_bytes_at_least: r.u8()? & SUMS_FOLDER_BYTES_AT_LEAST != 0,
            })
        })
        .transpose()?;
    Ok(QueryResults {
        total,
        items,
        more: flags & FLAG_MORE != 0,
        volumes_incomplete: flags & FLAG_VOLUMES_INCOMPLETE != 0,
        metadata_pending: flags & FLAG_METADATA_PENDING != 0,
        writes_partial: flags & FLAG_WRITES_PARTIAL != 0,
        matches_changed: flags & FLAG_MATCHES_CHANGED != 0,
        generation,
        sums,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{FrameDecoder, Response, decode_response_frame};
    use proptest::prelude::*;

    fn hidden_archive() -> Attributes {
        Attributes::from_letters("ha").expect("H and A are attribute letters")
    }

    const C_VOLUME: &str = r"\\?\Volume{c}\";
    const D_VOLUME: &str = r"\\?\Volume{d}\";

    /// `C:\Windows\System32` and `D:\` as the names a daemon sends from.
    struct Tree {
        names: ResultNames,
        c: FolderId,
        system32: FolderId,
        d: FolderId,
    }

    fn tree() -> Tree {
        let mut names = ResultNames::default();
        let c = names.push_root(b"C:", C_VOLUME);
        let windows = names.push_folder(Some(c), b"Windows");
        let system32 = names.push_folder(Some(windows), b"System32");
        let d = names.push_root(b"D:", D_VOLUME);
        Tree {
            names,
            c,
            system32,
            d,
        }
    }

    fn item(folder: FolderId, name: &[u8]) -> PageItem<'_> {
        PageItem {
            folder,
            name,
            is_dir: false,
            size: None,
            mtime: None,
            created: None,
            attributes: None,
            counts: None,
            file_id: Frn::default(),
            writes: None,
        }
    }

    fn last_page(total: u64) -> PageEnd {
        PageEnd {
            total,
            more: false,
            volumes_incomplete: false,
        }
    }

    /// Decodes the pages of one reply as a client does: through the frame
    /// decoder, which checks the length prefix, and the tagged response
    /// decoder, with one table of folders for the whole reply.
    fn decode(frames: &[Vec<u8>]) -> Vec<QueryResults> {
        let mut names = ResultNames::default();
        frames
            .iter()
            .map(|frame| {
                let mut decoder = FrameDecoder::new(MAX_SERVER_FRAME);
                decoder.feed(frame);
                let payload = decoder
                    .next_frame()
                    .expect("under the cap")
                    .expect("one whole frame");
                assert_eq!(decoder.next_frame(), Ok(None), "nothing after the frame");
                match decode_response_frame(&payload, &mut names).expect("decodes") {
                    Response::Results(page) => page,
                    other => panic!("expected a results page, got {other:?}"),
                }
            })
            .collect()
    }

    fn paths(page: &QueryResults) -> Vec<&str> {
        page.items.iter().map(|item| item.path.as_str()).collect()
    }

    /// [`ResultsPage`] fills in the more flag, the counts and the frame
    /// length after the items; a slip there makes every client misread the
    /// page. Every item field and page flag must come back as pushed, with
    /// its full path and its identity: the volume its root names, and all
    /// 128 bits of a ReFS file ID.
    #[test]
    fn mixed_items_round_trip() {
        let t = tree();
        let mut sent = SentFolders::default();
        let writes = ItemWrites {
            writes: 7,
            written: 4096,
            marks: Marks::AT_LEAST,
        };
        let mut page = ResultsPage::new(true, 3)
            .with_writes_partial(true)
            .with_matches_changed(true)
            .with_identities(true);
        let refs_id = Frn(0x0123_4567_89ab_cdef_0011_2233_4455_6677);
        assert!(page.push(
            PageItem {
                size: Some(1234),
                mtime: Some(133_500_000_000_000_000),
                created: Some(133_400_000_000_000_000),
                attributes: Some(hidden_archive()),
                file_id: refs_id,
                ..item(t.system32, b"kernel32.dll")
            },
            &t.names,
            &mut sent,
        ));
        assert!(page.push(
            PageItem {
                is_dir: true,
                counts: Some(Counts {
                    files: 48_211,
                    folders: 3_120,
                }),
                file_id: Frn::ntfs(42, 5),
                ..item(t.d, b"folder")
            },
            &t.names,
            &mut sent,
        ));
        assert!(page.push(
            PageItem {
                size: Some(0),
                mtime: Some(-1),
                writes: Some(writes),
                file_id: Frn::ntfs(7, 1),
                ..item(t.c, "ünïcode 文件.txt".as_bytes())
            },
            &t.names,
            &mut sent,
        ));
        let identity = |volume: &str, file_id| {
            Some(Box::new(FileIdentity {
                volume: volume.into(),
                file_id,
            }))
        };
        assert_eq!(
            decode(&[page.finish(PageEnd {
                total: 987_654,
                more: true,
                volumes_incomplete: true,
            })]),
            [QueryResults {
                total: 987_654,
                items: vec![
                    ResultItem {
                        path: r"C:\Windows\System32\kernel32.dll".into(),
                        path_u16: None,
                        size: Some(1234),
                        mtime_ft: Some(133_500_000_000_000_000),
                        created_ft: Some(133_400_000_000_000_000),
                        is_dir: false,
                        attributes: Some(hidden_archive()),
                        counts: None,
                        identity: identity(C_VOLUME, refs_id),
                        writes: None,
                    },
                    ResultItem {
                        path: r"D:\folder".into(),
                        path_u16: None,
                        size: None,
                        mtime_ft: None,
                        created_ft: None,
                        is_dir: true,
                        attributes: None,
                        counts: Some(Counts {
                            files: 48_211,
                            folders: 3_120,
                        }),
                        identity: identity(D_VOLUME, Frn::ntfs(42, 5)),
                        writes: None,
                    },
                    ResultItem {
                        path: "C:\\ünïcode 文件.txt".into(),
                        path_u16: None,
                        size: Some(0),
                        mtime_ft: Some(-1),
                        created_ft: None,
                        is_dir: false,
                        attributes: None,
                        counts: None,
                        identity: identity(C_VOLUME, Frn::ntfs(7, 1)),
                        writes: Some(writes),
                    },
                ],
                more: true,
                volumes_incomplete: true,
                metadata_pending: true,
                writes_partial: true,
                matches_changed: true,
                generation: 0,
                sums: None,
            }]
        );
    }

    /// A folder travels once per reply: a later page names the folders an
    /// earlier page sent, and its items still decode to their full paths.
    /// Without the shared table a client would read every later page wrong.
    #[test]
    fn a_later_page_names_the_folders_an_earlier_page_sent() {
        let t = tree();
        let mut sent = SentFolders::default();
        let mut first = ResultsPage::new(false, 1);
        assert!(first.push(item(t.system32, b"a.dll"), &t.names, &mut sent));
        let mut second = ResultsPage::new(false, 1);
        assert!(second.push(item(t.system32, b"b.dll"), &t.names, &mut sent));
        let end = |more| PageEnd {
            total: 2,
            more,
            volumes_incomplete: false,
        };
        let (first, second) = (first.finish(end(true)), second.finish(end(false)));
        assert!(
            second.len() < first.len(),
            "the second page sends no folder"
        );
        let pages = decode(&[first, second]);
        assert_eq!(paths(&pages[0]), [r"C:\Windows\System32\a.dll"]);
        assert_eq!(paths(&pages[1]), [r"C:\Windows\System32\b.dll"]);
    }

    /// The bytes of a page with one root folder and one item, as a client
    /// reads them: a slip in the order of the fields misreads every page.
    #[test]
    fn a_page_lays_out_its_folders_then_its_items() {
        let mut names = ResultNames::default();
        let root = names.push_folder(None, b"C:");
        let mut sent = SentFolders::default();
        let mut page = ResultsPage::new(false, 1);
        assert!(page.push(
            PageItem {
                size: Some(2),
                mtime: Some(3),
                ..item(root, b"a")
            },
            &names,
            &mut sent,
        ));
        let frame = page.finish(last_page(1));
        #[rustfmt::skip]
        let payload: &[u8] = &[
            RESP_TAG_RESULTS,
            1, 0, 0, 0, 0, 0, 0, 0, // total
            0, 0, 0, 0, 0, 0, 0, 0, // generation
            0, // page flags
            1, 0, 0, 0, // folder count
            0xff, 0xff, 0xff, 0xff, 2, 0, 0, 0, b'C', b':', // the root
            1, 0, 0, 0, // item count
            0, 0, 0, 0, 1, 0, 0, 0, b'a', // folder 0, name
            0b110, // iflags: has_size, has_mtime
            2, 0, 0, 0, 0, 0, 0, 0, // size
            3, 0, 0, 0, 0, 0, 0, 0, // mtime
        ];
        assert_eq!(frame[4..], *payload);
    }

    /// A page whose item or folder names a folder the reply has not sent is
    /// an error: decoding it would read an unrelated path, or a parent that
    /// points forward could make a loop that never reaches a root.
    #[test]
    fn a_folder_the_reply_has_not_sent_is_an_error() {
        let header = |folder_count: u32| {
            let mut body = vec![0; 17]; // total, generation, flags
            body.extend_from_slice(&folder_count.to_le_bytes());
            body
        };
        // A folder whose parent is itself.
        let mut looped = header(1);
        looped.extend_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0, b'x']);
        looped.extend_from_slice(&0u32.to_le_bytes());
        // An item in folder 0 of a reply that sent none.
        let mut orphan = header(0);
        orphan.extend_from_slice(&1u32.to_le_bytes());
        orphan.extend_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0, b'x', 0]);
        for body in [looped, orphan] {
            assert!(decode_results_payload(&body, &mut ResultNames::default()).is_err());
        }
    }

    /// Each item gets its own copy of its root's volume text, so a page
    /// whose volume text passes the cap is refused: a 16 MiB frame of one
    /// huge volume text and many items would otherwise ask for terabytes and
    /// end the client.
    #[test]
    fn a_volume_text_past_the_cap_is_an_error() {
        let mut names = ResultNames::default();
        let root = names.push_root(b"C:", &"v".repeat(MAX_VOLUME_LEN + 1));
        let mut sent = SentFolders::default();
        let mut page = ResultsPage::new(false, 1).with_identities(true);
        assert!(page.push(item(root, b"a"), &names, &mut sent));
        let frame = page.finish(last_page(1));
        assert_eq!(
            decode_results_payload(&frame[5..], &mut ResultNames::default()),
            Err(BinError("a volume is too long"))
        );
    }

    #[test]
    fn lossy_path_round_trips_with_exact_units() {
        // A name with an unpaired high surrogate: the encoder ships the raw
        // WTF-8 bytes, the decoder flags it lossy and rebuilds the exact units.
        let units: Vec<u16> = vec![b'x' as u16, 0xD800];
        let mut name = Vec::new();
        wtf8::from_utf16(&units, &mut name);
        assert!(core::str::from_utf8(&name).is_err());
        let mut names = ResultNames::default();
        let root = names.push_folder(None, b"C:");
        let mut sent = SentFolders::default();
        let mut page = ResultsPage::new(false, 1);
        assert!(page.push(item(root, &name), &names, &mut sent));
        let mut full = b"C:\\".to_vec();
        full.extend_from_slice(&name);
        assert_eq!(
            decode(&[page.finish(last_page(1))])[0].items,
            [ResultItem {
                path: wtf8::to_string_lossy(&full),
                path_u16: Some([&[b'C' as u16, b':' as u16, b'\\' as u16][..], &units].concat()),
                size: None,
                mtime_ft: None,
                created_ft: None,
                is_dir: false,
                attributes: None,
                counts: None,
                identity: None,
                writes: None,
            }]
        );
    }

    proptest! {
        /// A results page arrives from the pipe, so any bytes can arrive, and
        /// a panic would end the client instead of reporting a bad page.
        #[test]
        fn corrupted_pages_error_instead_of_panicking(
            names in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..16), 0..4),
            patches in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
            cut in any::<prop::sample::Index>(),
        ) {
            let t = tree();
            let mut sent = SentFolders::default();
            let mut page = ResultsPage::new(false, names.len()).with_identities(true);
            for name in &names {
                let full = PageItem {
                    size: Some(3),
                    mtime: Some(4),
                    attributes: Some(hidden_archive()),
                    file_id: Frn(5),
                    ..item(t.system32, name)
                };
                prop_assert!(page.push(full, &t.names, &mut sent));
            }
            // The body follows the length prefix and the tag byte.
            let mut body = page
                .finish(PageEnd {
                    total: 1,
                    more: true,
                    volumes_incomplete: false,
                })
                .split_off(5);
            let len = body.len();
            for (at, byte) in &patches {
                body[at.index(len)] = *byte;
            }
            body.truncate(cut.index(len + 1));
            let _ = decode_results_payload(&body, &mut ResultNames::default());
        }
    }

    /// The sums follow the items, and a client reads them back, each field
    /// in its place.
    #[test]
    fn sums_follow_the_items() {
        let sums = MatchSums {
            files: 3,
            file_bytes: 7,
            files_without_size: 1,
            folders: 2,
            folder_bytes: 11,
            folder_bytes_at_least: true,
        };
        let t = tree();
        let page = |sums: Option<MatchSums>| {
            let mut sent = SentFolders::default();
            let mut page = ResultsPage::new(false, 1).with_sums(sums);
            assert!(page.push(item(t.c, b"a"), &t.names, &mut sent));
            page.finish(last_page(1))
        };
        let (plain, with) = (decode(&[page(None)]), decode(&[page(Some(sums))]));
        assert_eq!(with[0].sums, Some(sums));
        assert_eq!(with[0].items, plain[0].items);
    }

    /// A gone row of a result snapshot keeps its place between the rows
    /// around it, and a page whose gone row carries a field is refused, so
    /// no gone row reads as a file.
    #[test]
    fn a_gone_row_keeps_its_place_and_carries_nothing() {
        let t = tree();
        let mut sent = SentFolders::default();
        let mut page = ResultsPage::new(false, 3);
        assert!(page.push(item(t.c, b"a"), &t.names, &mut sent));
        assert!(page.push_gone());
        assert!(page.push(item(t.c, b"c"), &t.names, &mut sent));
        let frame = page.finish(last_page(3));
        let items = &decode(std::slice::from_ref(&frame))[0].items;
        let gone: Vec<bool> = items.iter().map(ResultItem::is_gone).collect();
        assert_eq!(gone, [false, true, false]);
        assert_eq!(items[2].path, r"C:\c");

        // The gone row's flags byte: the header is 4 + 1 + 8 + 8 + 1 bytes,
        // the folder table 4 + (4 + 4 + 2), the count 4, the first item
        // 4 + 4 + 1 + 1 and the gone row's folder and name 4 + 4.
        let at = 4 + 1 + 8 + 8 + 1 + 14 + 4 + 10 + 8;
        assert_eq!(frame[at], IFLAG_GONE);
        let mut forged = frame.clone();
        forged[at] = IFLAG_GONE | IFLAG_IS_DIR;
        let mut names = ResultNames::default();
        assert_eq!(
            decode_results_payload(&forged[5..], &mut names),
            Err(BinError("a gone row carries a field"))
        );
    }
}
