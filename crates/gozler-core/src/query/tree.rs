//! What stands in a folder and in every folder below it, from the index alone,
//! for a synchronization that would otherwise list each of them on the disk.
//!
//! Mirror deletes what a source folder lacks, so [`TreePages`] sends only
//! folders that it can vouch for: whole ones, in which it knows each entry as
//! a listing on the disk would show it. It leaves out any other folder, which
//! the client then lists on the disk.

use super::compare::{HOLD_ENTRIES, Limit, Side};
use super::engine::SCAN_TIME_LIMIT;
use super::rows::{IndexedVolume, Viewer};
use crate::index::volume::MAX_PATH_HOPS;
use crate::index::{NTFS_ROOT_FRN, SeenBy, VolumeIndex};
use crate::proto::tree::{FolderWriter, TreeWriter};
use crate::types::{EntryIdx, Frn, NIL};
use crate::usn::record::FILE_ATTRIBUTE_REPARSE_POINT;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// The length after which a page takes no further folder. It leaves a large
/// folder most of [`MAX_SERVER_FRAME`](crate::proto::MAX_SERVER_FRAME).
const PAGE_BYTES: usize = 2 << 20;

/// NTFS keeps its own files in the MFT records below this one. The index holds
/// those of the root, such as `$MFT`, and Windows lists none of them.
const FIRST_LISTED_RECORD: u64 = 24;

/// The folders of one tree, read from the index page by page. Each page is one
/// hold of the volume's lock, and tells what the index held then.
pub struct TreePages<'a, V> {
    side: Side<'a, V>,
    top: Frn,
    /// The instance of the index that held every name of its volume.
    proven: u64,
    deadline: Instant,
    /// The folders still to read. A folder that moves meanwhile is read at the
    /// place it has by then.
    folders: Vec<Frn>,
    is_over: bool,
}

impl<'a, V: IndexedVolume> TreePages<'a, V> {
    /// The tree of the folder `top` as `viewer` sees it, on a volume whose
    /// index held every name when its instance
    /// ([`VolumeIndex::instance`]) was `proven`.
    pub fn new(volume: &'a V, proven: u64, top: Frn, viewer: Viewer<'a>) -> Self {
        TreePages {
            side: Side::new(volume, viewer),
            top,
            proven,
            deadline: Instant::now() + SCAN_TIME_LIMIT,
            folders: vec![top],
            is_over: false,
        }
    }

    /// The next page as a whole response frame, `None` after the last one. The
    /// tree ends early when the search time limit passes, when `stop` is set,
    /// and when the index was replaced.
    pub fn next_page(&mut self, stop: &AtomicBool) -> Option<Vec<u8>> {
        if self.is_over {
            return None;
        }
        let limit = Limit {
            deadline: self.deadline,
            stop,
        };
        let mut page = TreeWriter::new();
        let volume = self.side.volume;
        let held = volume.read();
        let index: &VolumeIndex = &held.index;
        let holds_every_entry = held.complete
            && !held.metadata_pending
            && index.include_rules().is_none()
            && index.instance() == self.proven;
        let top =
            (index.head_of(self.top)).filter(|&top| holds_every_entry && has_full_path(index, top));
        if let Some(top) = top {
            let seen_by = self.side.seen_by(index);
            let mut listed = 0;
            while listed < HOLD_ENTRIES
                && page.bytes() < PAGE_BYTES
                && !limit.is_over()
                && let Some(folder) = self.folders.pop()
            {
                listed += 1;
                // It was deleted, or moved out of the tree.
                let Some(folder) = index.head_of(folder) else {
                    continue;
                };
                let Some(path) = path_below(index, top, folder) else {
                    continue;
                };
                if !is_listed(index, folder, seen_by) {
                    continue;
                }
                page.folder(&path, |entries| push_all(index, folder, entries));
                for child in children(index, folder) {
                    listed += 1;
                    if index.entry(child).is_dir() {
                        self.folders.push(index.entry(child).frn());
                    }
                }
            }
        } else {
            self.folders.clear();
        }
        drop(held);
        self.is_over = self.folders.is_empty() || limit.is_over();
        Some(page.finish(!self.is_over))
    }
}

fn has_full_path(index: &VolumeIndex, idx: EntryIdx) -> bool {
    idx == index.root() || index.depth(idx).is_some()
}

/// Whether the viewer may list `folder`, and a listing of it on the disk shows
/// what the index holds. A reparse point shows what its filter driver gives.
fn is_listed(index: &VolumeIndex, folder: EntryIdx, seen_by: &SeenBy) -> bool {
    let entry = index.entry(folder);
    entry.is_dir() && !is_reparse_point(index, folder) && index.sees_into(folder, seen_by)
}

fn is_reparse_point(index: &VolumeIndex, idx: EntryIdx) -> bool {
    index.entry(idx).attributes().bits() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// The name of an entry, `None` for one that a path cannot hold: it is no valid
/// text, or it has a backslash, which only a program that writes to the disk
/// past Windows can give it.
fn name(index: &VolumeIndex, idx: EntryIdx) -> Option<&str> {
    let name = core::str::from_utf8(index.entry(idx).name()).ok()?;
    (!name.is_empty() && !name.contains('\\')).then_some(name)
}

/// The entries in `folder` that Windows lists there.
fn children(index: &VolumeIndex, folder: EntryIdx) -> impl Iterator<Item = EntryIdx> + '_ {
    let is_ntfs_root = folder == index.root() && index.entry(folder).frn() == NTFS_ROOT_FRN;
    (index.children(folder)).filter(move |&child| {
        !is_ntfs_root || index.entry(child).frn().record_number() >= FIRST_LISTED_RECORD
    })
}

/// Adds every entry of `folder`, or gives up with `None` at the first one that
/// the index does not know as the disk shows it: a reparse point, whose tag the
/// index lacks, a file without a size or a date, an entry without a [`name`],
/// or a stand-in for a folder that the index lacks.
fn push_all(index: &VolumeIndex, folder: EntryIdx, entries: &mut FolderWriter<'_>) -> Option<()> {
    for child in children(index, folder) {
        if index.is_synthetic(child) || is_reparse_point(index, child) {
            return None;
        }
        let entry = index.entry(child);
        let (size, mtime) = if entry.is_dir() {
            (0, 0)
        } else {
            (entry.size()?, entry.mtime()?)
        };
        let name = name(index, child)?;
        entries.push(name, entry.attributes().bits(), size, mtime);
    }
    Some(())
}

/// The path of `folder` relative to `top`, empty for `top` itself. `None` when
/// it does not stand below `top`, or a folder on the way has no [`name`].
fn path_below(index: &VolumeIndex, top: EntryIdx, folder: EntryIdx) -> Option<String> {
    let mut names = Vec::new();
    let mut at = folder;
    while at != top {
        names.push(name(index, at)?);
        at = index.entry(at).parent();
        if at == NIL || names.len() == MAX_PATH_HOPS {
            return None;
        }
    }
    names.reverse();
    Some(names.join("\\"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::settle::Batch;
    use crate::proto::{TreeFolder, decode_tree_payload};
    use crate::query::HeldVolume;
    use crate::scope::VolumeMounts;
    use crate::usn::record::{
        FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_FILE_CREATE,
        USN_REASON_RENAME_NEW_NAME,
    };
    use std::cell::{Ref, RefCell};
    use std::collections::BTreeMap;

    const DIR: u32 = FILE_ATTRIBUTE_DIRECTORY;
    const ROOT: u64 = 5;
    /// The folder that each test asks for.
    const TOP: u64 = 100;

    fn frn(record: u64) -> Frn {
        if record == ROOT {
            NTFS_ROOT_FRN
        } else {
            Frn::ntfs(record, 1)
        }
    }

    struct Volume(RefCell<VolumeIndex>);

    impl IndexedVolume for Volume {
        type Index<'h> = Ref<'h, VolumeIndex>;

        fn read(&self) -> HeldVolume<Ref<'_, VolumeIndex>> {
            HeldVolume {
                index: self.0.borrow(),
                complete: true,
                metadata_pending: false,
            }
        }

        fn mounts(&self) -> VolumeMounts<'_> {
            VolumeMounts {
                mounts: &[],
                guid: r"\\?\Volume{a}\",
            }
        }
    }

    /// Its record, its folder's record, its name and its attributes.
    type Entry<'a> = (u64, u64, &'a str, u32);

    fn record((record, parent, name, attributes): Entry<'_>, reason: u32) -> ParsedUsnRecord {
        ParsedUsnRecord {
            frn: frn(record),
            parent_frn: frn(parent),
            reason,
            attributes,
            name: name.as_bytes().to_vec(),
            time: 0,
        }
    }

    /// Adds `entry`, a file with 5 bytes and a date.
    fn add(index: &mut VolumeIndex, entry: Entry<'_>) {
        index.insert_enum(&record(entry, USN_REASON_FILE_CREATE));
        if entry.3 & DIR == 0 {
            index.set_stat(frn(entry.0), 5, 50);
        }
    }

    impl Volume {
        /// The folder `top` and `entries` below it.
        fn new(entries: &[Entry<'_>]) -> Self {
            let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
            add(&mut index, (TOP, ROOT, "top", DIR));
            for &entry in entries {
                add(&mut index, entry);
            }
            Volume(RefCell::new(index))
        }

        fn tree<'a>(&'a self, top: u64, viewer: Viewer<'a>) -> TreePages<'a, Self> {
            let proven = self.0.borrow().instance();
            TreePages::new(self, proven, frn(top), viewer)
        }
    }

    /// The names in each folder of the next page.
    fn next_page(tree: &mut TreePages<'_, Volume>) -> Option<BTreeMap<String, Vec<String>>> {
        let frame = tree.next_page(&AtomicBool::new(false))?;
        let page = decode_tree_payload(&frame[5..]).expect("a valid page");
        let names = |folder: TreeFolder| {
            let mut names: Vec<String> = folder.entries.into_iter().map(|e| e.name).collect();
            names.sort();
            (folder.path, names)
        };
        Some(page.folders.into_iter().map(names).collect())
    }

    fn expect(folders: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        (folders.iter())
            .map(|(path, names)| {
                let names = names.iter().map(|name| name.to_string()).collect();
                (path.to_string(), names)
            })
            .collect()
    }

    /// Each folder `doubt*` holds one entry that the index does not know as
    /// the disk shows it. Sent without that entry, Mirror would delete the
    /// entry at the destination; and the folders beside and below it still
    /// come from the index.
    #[test]
    fn a_folder_with_an_entry_in_doubt_is_left_out_and_the_others_are_not() {
        let volume = Volume::new(&[
            (101, TOP, "doubt1", DIR),
            (102, TOP, "doubt2", DIR),
            (103, TOP, "doubt3", DIR),
            (104, TOP, "whole", DIR),
            (110, 101, "link", DIR | FILE_ATTRIBUTE_REPARSE_POINT),
            (111, 110, "behind.txt", 0),
            (120, 102, "undated.txt", 0),
            (121, 102, "below", DIR),
            (122, 121, "a.txt", 0),
            (130, 103, "cloud.txt", FILE_ATTRIBUTE_REPARSE_POINT),
            (140, 104, "b.txt", 0),
        ]);
        volume.0.borrow_mut().forget_date(frn(120));

        assert_eq!(
            next_page(&mut volume.tree(TOP, Viewer::Everything)),
            Some(expect(&[
                ("", &["doubt1", "doubt2", "doubt3", "whole"]),
                (r"doubt2\below", &["a.txt"]),
                ("whole", &["b.txt"]),
            ]))
        );
    }

    /// A folder that the caller may not list is left out with all below it, as
    /// on the disk. Its names would otherwise reach a user who may not see
    /// them.
    #[test]
    fn a_folder_that_the_caller_may_not_list_is_left_out_with_all_below_it() {
        let volume = Volume::new(&[
            (101, TOP, "private", DIR),
            (102, 101, "below", DIR),
            (103, TOP, "public", DIR),
        ]);
        for (record, descriptor) in [(TOP, "open"), (101, "hidden"), (102, "open"), (103, "open")] {
            (volume.0.borrow_mut()).set_folder_descriptor(frn(record), descriptor.as_bytes());
        }
        let may_list = |descriptor: &[u8]| descriptor == b"open";

        assert_eq!(
            next_page(&mut volume.tree(TOP, Viewer::Filtered(&may_list))),
            Some(expect(&[("", &["private", "public"]), ("public", &[])]))
        );
    }

    /// The index holds the files that NTFS keeps for itself in the root, and
    /// Windows never lists them. Taken for files of the person, they would
    /// show as files to copy from every root.
    #[test]
    fn the_root_of_an_ntfs_volume_lists_no_file_of_ntfs() {
        let volume = Volume::new(&[
            (0, ROOT, "$MFT", 0),
            (11, ROOT, "$Extend", DIR),
            (24, ROOT, "a.txt", 0),
        ]);

        assert_eq!(
            next_page(&mut volume.tree(ROOT, Viewer::Everything)),
            Some(expect(&[("", &["a.txt", "top"]), ("top", &[])]))
        );
    }

    /// Between two pages other programs change the volume. A folder that moved
    /// out of the tree must not be sent under its old path, where another
    /// folder can stand by then, and an index that was replaced proves
    /// nothing.
    #[test]
    fn a_later_page_reads_the_tree_as_it_is_then() {
        let second_page = |change: &dyn Fn(&mut VolumeIndex)| {
            let volume = Volume::new(&[(101, TOP, "a", DIR)]);
            // So many long names in one folder end the first page.
            let long = "x".repeat(200);
            for file in 1000..1000 + (PAGE_BYTES / long.len()) as u64 {
                let name = format!("{file}{long}");
                add(&mut volume.0.borrow_mut(), (file, TOP, &name, 0));
            }
            let mut tree = volume.tree(TOP, Viewer::Everything);
            next_page(&mut tree).expect("the first page");
            change(&mut volume.0.borrow_mut());
            let page = next_page(&mut tree).expect("the second page");
            assert_eq!(next_page(&mut tree), None);
            page
        };

        assert_eq!(second_page(&|_| {}), expect(&[("a", &[])]));
        let moves = |index: &mut VolumeIndex| {
            let to_root = record((101, ROOT, "a", DIR), USN_REASON_RENAME_NEW_NAME);
            index.apply_batch(&Batch::of(&[to_root]));
        };
        assert_eq!(second_page(&moves), expect(&[]));
        let is_replaced = |index: &mut VolumeIndex| {
            *index = Volume::new(&[(101, TOP, "a", DIR)]).0.into_inner();
        };
        assert_eq!(second_page(&is_replaced), expect(&[]));
    }
}
