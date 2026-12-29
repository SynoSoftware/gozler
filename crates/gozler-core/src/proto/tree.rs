//! The binary form of a [`Request::Tree`](super::Request::Tree) reply: whole
//! folders, each with every entry directly in it. It is binary for the same
//! reason as a results page ([`super::binary`]).
//!
//! ```text
//! page_flags: u8        bit0 more
//! folders to the end of the frame, each:
//!   path_len: u32 LE
//!   path:     path_len bytes   UTF-8, relative to the folder asked for,
//!                              which has an empty path
//!   count:    u32 LE    entries directly in the folder
//!   count entries, each:
//!     name_len:   u32 LE
//!     name:       name_len bytes   UTF-8
//!     attributes: u32 LE    `FILE_ATTRIBUTE_*` bits
//!     size:       u64 LE    0 for a folder
//!     mtime:      i64 LE    a FILETIME
//! ```

use serde::{Deserialize, Serialize};

use super::binary::{BinError, RESP_TAG_TREE, Reader, push_bytes};
use super::frame::{begin_frame, end_frame};
use super::types::MAX_SERVER_FRAME;

const FLAG_MORE: u8 = 1;

/// The bytes of an entry besides its name.
const ENTRY_LEN: usize = 4 + 4 + 8 + 8;

/// Folders that the index vouches for, one page of a reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreePage {
    pub folders: Vec<TreeFolder>,
    /// Another page follows.
    pub more: bool,
}

/// A folder and every entry directly in it, as the disk held them at one
/// moment after the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeFolder {
    /// Relative to the folder asked for, which has an empty path.
    pub path: String,
    /// In no order. No reparse point is among them.
    pub entries: Vec<TreeEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub name: String,
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    /// 0 for a folder.
    pub size: u64,
    /// The last write as a FILETIME, which nobody compares for a folder.
    pub mtime: i64,
}

/// A page as the service builds it, one whole folder at a time.
pub(crate) struct TreeWriter {
    frame: Vec<u8>,
    /// Where the payload starts, after the length prefix.
    payload_at: usize,
}

impl TreeWriter {
    pub(crate) fn new() -> Self {
        let mut frame = Vec::new();
        begin_frame(&mut frame);
        let payload_at = frame.len();
        frame.extend_from_slice(&[RESP_TAG_TREE, 0]);
        Self { frame, payload_at }
    }

    /// How long the frame is by now.
    pub(crate) fn bytes(&self) -> usize {
        self.frame.len()
    }

    /// Adds the folder at `path` with what `push` adds to it. Leaves the
    /// folder out when `push` returns `None`, and when the page would pass the
    /// most a client takes in one frame.
    pub(crate) fn folder(
        &mut self,
        path: &str,
        push: impl FnOnce(&mut FolderWriter<'_>) -> Option<()>,
    ) {
        let start = self.frame.len();
        push_bytes(&mut self.frame, path.as_bytes());
        let count_at = self.frame.len();
        self.frame.extend_from_slice(&[0; 4]);
        let mut folder = FolderWriter {
            frame: &mut self.frame,
            count: 0,
        };
        let pushed = push(&mut folder);
        let count = folder.count;
        self.frame[count_at..count_at + 4].copy_from_slice(&count.to_le_bytes());
        if pushed.is_none() || self.frame.len() - self.payload_at > MAX_SERVER_FRAME as usize {
            self.frame.truncate(start);
        }
    }

    /// The whole frame.
    pub(crate) fn finish(mut self, more: bool) -> Vec<u8> {
        self.frame[self.payload_at + 1] = if more { FLAG_MORE } else { 0 };
        end_frame(&mut self.frame, 0);
        self.frame
    }
}

/// The folder that [`TreeWriter::folder`] adds.
pub(crate) struct FolderWriter<'a> {
    frame: &'a mut Vec<u8>,
    count: u32,
}

impl FolderWriter<'_> {
    pub(crate) fn push(&mut self, name: &str, attributes: u32, size: u64, mtime: i64) {
        push_bytes(self.frame, name.as_bytes());
        self.frame.extend_from_slice(&attributes.to_le_bytes());
        self.frame.extend_from_slice(&size.to_le_bytes());
        self.frame.extend_from_slice(&mtime.to_le_bytes());
        self.count += 1;
    }
}

/// Decodes a tree page's payload, the bytes after the tag byte.
///
/// # Errors
///
/// [`BinError`] for a page that is cut short or holds a name that is not
/// UTF-8.
pub fn decode_tree_payload(body: &[u8]) -> Result<TreePage, BinError> {
    let mut r = Reader::new(body);
    let more = r.u8()? & FLAG_MORE != 0;
    let mut folders = Vec::new();
    while r.left() > 0 {
        let path = r.text()?.to_owned();
        let count = r.u32()? as usize;
        // The count comes from the wire, so the bytes that are there cap it.
        let mut entries = Vec::with_capacity(count.min(r.left() / ENTRY_LEN));
        for _ in 0..count {
            entries.push(TreeEntry {
                name: r.text()?.to_owned(),
                attributes: r.u32()?,
                size: r.u64()?,
                mtime: r.i64()?,
            });
        }
        folders.push(TreeFolder { path, entries });
    }
    Ok(TreePage { folders, more })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A frame with one whole folder, one that `push` gave up on and an empty
    /// one.
    fn frame() -> Vec<u8> {
        let mut page = TreeWriter::new();
        page.folder("", |folder| {
            folder.push("größe.txt", 0x20, 7, -5);
            Some(())
        });
        page.folder("left out", |folder| {
            folder.push("a.txt", 0x20, 1, 1);
            None
        });
        page.folder(r"a\b", |_| Some(()));
        page.finish(true)
    }

    /// A folder given up on must leave nothing behind: a part of it would
    /// read as all of it, and Mirror deletes what a source folder lacks.
    #[test]
    fn a_page_holds_only_whole_folders() {
        let frame = frame();
        let page = decode_tree_payload(&frame[5..]).expect("a valid page");
        let entry = TreeEntry {
            name: "größe.txt".into(),
            attributes: 0x20,
            size: 7,
            mtime: -5,
        };
        let folder = |path: &str, entries| TreeFolder {
            path: path.into(),
            entries,
        };
        assert_eq!(
            page,
            TreePage {
                folders: vec![folder("", vec![entry]), folder(r"a\b", vec![])],
                more: true,
            }
        );
    }

    proptest! {
        /// Cut anywhere or with one byte changed, a page is an error or
        /// another page, and never a panic or a huge allocation.
        #[test]
        fn a_malformed_page_never_panics(cut in 0usize..80, at in 0usize..80, byte: u8) {
            let mut body = frame()[5..].to_vec();
            if let Some(changed) = body.get_mut(at) {
                *changed = byte;
            }
            body.truncate(cut);
            let _ = decode_tree_payload(&body);
        }
    }
}
