//! Compares selected entries with the folder they would be copied into, from
//! the index alone, so a copy can say what it will replace before it starts.
//!
//! [`compare`] walks the source folders and looks each name up in the
//! destination folder that the copy would merge its folder into. It works in
//! turns, because it never holds the locks of two volumes: two comparisons in
//! opposite directions, each waiting behind a journal tail, could otherwise
//! stop each other. Under a hold of the source volume it lists folders into a
//! [`Batch`]; under a hold of the destination volume it finds what has each
//! name there; without a hold it counts the files and notes the folders below
//! for the next turn. Between two holds it keeps file IDs and no entry index,
//! so a change to either index, or a rebuilt one, costs at most the entries
//! that changed.
//!
//! A source folder that has no counterpart is only counted, so a copy into an
//! empty folder looks up nothing and holds no name.

use super::engine::SCAN_TIME_LIMIT;
use super::rows::{IndexedVolume, Viewer};
use crate::fold::fold_name_into;
use crate::index::{SeenBy, VolumeIndex};
use crate::proto::{ClassTotals, CompareRequest, Compared, Destination, Standing};
use crate::types::{EntryIdx, Frn, NIL};
use crate::wtf8;
use core::cmp::Ordering;
use core::hash::{Hash, Hasher};
use core::ops::Range;
use hashbrown::HashTable;
use rustc_hash::FxHasher;
use std::sync::atomic::{self, AtomicBool};
use std::time::{Duration, Instant};

/// The entries after which one hold of the source volume lists no further
/// folder, so the journal tail and other requests wait for one turn and not
/// for the whole comparison, and a [`Batch`] stays small.
pub(super) const HOLD_ENTRIES: usize = 1 << 16;

/// A name of a [`CompareRequest`] that no entry can have, so the answer
/// "nothing has this name" would be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a name to compare is empty or holds a backslash")]
pub struct InvalidName;

/// Compares the entries of `request` with its destination folder, for
/// `viewer`, on the volumes of `volumes` that it names. The answers are in
/// the order of the entries, `None` for one that is not in the index or that
/// `viewer` may not see.
///
/// It ends at the request's time limit, or once `stop` is set, with what it
/// counted by then. One folder's list is not interrupted.
pub fn compare<V: IndexedVolume>(
    volumes: &[V],
    request: &CompareRequest,
    viewer: Viewer<'_>,
    stop: &AtomicBool,
) -> Result<Vec<Option<Compared>>, InvalidName> {
    const BACKSLASH: u16 = b'\\' as u16;
    if (request.entries.iter())
        .any(|entry| entry.name.is_empty() || entry.name.contains(&BACKSLASH))
    {
        return Err(InvalidName);
    }
    let Some(from) = volume_of(volumes, &request.volume) else {
        return Ok(vec![None; request.entries.len()]);
    };
    let into = match &request.into {
        Destination::New => None,
        Destination::Folder { volume, .. } => volume_of(volumes, volume),
    };
    let limit = Duration::from_millis(request.limit_ms.into()).min(SCAN_TIME_LIMIT);
    let mut comparison = Comparison {
        from: Side::new(from, viewer),
        into: into.map(|into| Side::new(into, viewer)),
        limit: Limit {
            deadline: Instant::now() + limit,
            stop,
        },
        current: true,
        tally: Tally::default(),
        batch: Batch::default(),
    };
    comparison.select(request);
    let selected = comparison.batch.wanted.len();
    let met = match &request.into {
        Destination::New => vec![Met::Nothing; selected],
        Destination::Folder { file_id, .. } if comparison.into.is_some() => {
            comparison.batch.look_in(*file_id, 0);
            comparison.look_up()
        }
        Destination::Folder { .. } => vec![Met::Unknown; selected],
    };
    for (wanted, met) in comparison.batch.wanted.iter().zip(&met) {
        comparison.tally.entry(wanted.entry).there = met.standing();
    }
    comparison.settle(met);
    while !comparison.tally.folders.is_empty() && !comparison.limit.is_over() {
        comparison.list();
        let met = comparison.look_up();
        comparison.settle(met);
    }
    Ok(comparison.finish())
}

/// The volume whose GUID path is `guid`, with or without its last backslash.
pub fn volume_of<'v, V: IndexedVolume>(volumes: &'v [V], guid: &str) -> Option<&'v V> {
    let guid = guid.trim_end_matches('\\');
    volumes.iter().find(|volume| {
        let held = volume.mounts().guid.trim_end_matches('\\');
        held.eq_ignore_ascii_case(guid)
    })
}

/// When a walk of the index ends early.
pub(super) struct Limit<'a> {
    pub(super) deadline: Instant,
    pub(super) stop: &'a AtomicBool,
}

impl Limit<'_> {
    pub(super) fn is_over(&self) -> bool {
        self.stop.load(atomic::Ordering::Relaxed) || Instant::now() >= self.deadline
    }
}

/// One volume that a walk reads under several holds, and what the viewer sees
/// of it.
pub(super) struct Side<'a, V> {
    pub(super) volume: &'a V,
    viewer: Viewer<'a>,
    /// The viewer's answers, with the index instance they hold for.
    seen_by: Option<(u64, SeenBy)>,
}

impl<'a, V> Side<'a, V> {
    pub(super) fn new(volume: &'a V, viewer: Viewer<'a>) -> Self {
        Side {
            volume,
            viewer,
            seen_by: None,
        }
    }

    /// What the viewer sees of `index`, this volume's index as it is held
    /// now. The viewer is asked again only when the index was replaced,
    /// because an answer can cost an access check for each descriptor.
    pub(super) fn seen_by(&mut self, index: &VolumeIndex) -> &SeenBy {
        let instance = index.instance();
        if (self.seen_by.as_ref()).is_none_or(|(asked, _)| *asked != instance) {
            self.seen_by = Some((instance, self.viewer.seen_by(index)));
        }
        let (_, seen_by) = self.seen_by.as_ref().expect("set just above");
        seen_by
    }
}

/// An entry as the comparison sees it, copied out of the index.
#[derive(Clone, Copy)]
enum Kind {
    File(Stat),
    Folder {
        frn: Frn,
        size: Option<u64>,
    },
    /// Copied as a link, and never entered or merged into.
    FolderLink,
}

/// A file's size and date, `None` when unknown.
#[derive(Clone, Copy)]
struct Stat {
    size: Option<u64>,
    mtime: Option<i64>,
}

impl Kind {
    fn of(index: &VolumeIndex, idx: EntryIdx) -> Kind {
        let entry = index.entry(idx);
        if !entry.is_dir() {
            Kind::File(Stat {
                size: entry.size(),
                mtime: entry.mtime(),
            })
        } else if index.is_folder_link(idx) {
            Kind::FolderLink
        } else {
            Kind::Folder {
                frn: entry.frn(),
                size: entry.size(),
            }
        }
    }
}

/// What a source entry meets at the destination.
#[derive(Clone, Copy)]
enum Met {
    Unknown,
    Nothing,
    /// The entry that has its name.
    Entry(Kind),
    /// A folder above it cannot be copied, because a file or a folder link
    /// has that folder's name.
    Blocked,
}

impl Met {
    fn standing(self) -> Standing {
        match self {
            Met::Nothing => Standing::Nothing,
            Met::Entry(Kind::File(file)) => Standing::File { size: file.size },
            Met::Entry(Kind::Folder { size, .. }) => Standing::Folder { size },
            Met::Entry(Kind::FolderLink) => Standing::FolderLink,
            Met::Unknown | Met::Blocked => Standing::Unknown,
        }
    }
}

/// A source folder still to list.
struct Folder {
    /// The selected entry it belongs to, by its place in the request.
    entry: u32,
    frn: Frn,
    /// What has its name at the destination, which its files meet too when
    /// it is no folder.
    met: Met,
}

/// The answers so far, and the folders still to list.
#[derive(Default)]
struct Tally {
    entries: Vec<Option<Compared>>,
    folders: Vec<Folder>,
}

impl Tally {
    fn entry(&mut self, entry: u32) -> &mut Compared {
        self.entries[entry as usize]
            .as_mut()
            .expect("only an entry that was found has names and folders")
    }

    /// Counts a file of selected entry `entry` in its class, or notes a
    /// folder to list.
    fn settle(&mut self, entry: u32, source: Kind, met: Met) {
        let file = match source {
            Kind::File(file) => file,
            Kind::Folder { frn, .. } => {
                let met = match met {
                    Met::Entry(Kind::File(_) | Kind::FolderLink) => Met::Blocked,
                    met => met,
                };
                self.folders.push(Folder { entry, frn, met });
                return;
            }
            Kind::FolderLink => return,
        };
        let compared = self.entry(entry);
        let mut sizes_known = file.size.is_some();
        let mut there_bytes = 0;
        let class = match met {
            Met::Nothing => &mut compared.missing,
            Met::Unknown => &mut compared.unknown,
            Met::Blocked | Met::Entry(Kind::Folder { .. } | Kind::FolderLink) => {
                &mut compared.blocked
            }
            Met::Entry(Kind::File(there)) => {
                sizes_known &= there.size.is_some();
                there_bytes = there.size.unwrap_or(0);
                class_of(compared, file, there)
            }
        };
        let bytes = file.size.unwrap_or(0);
        class.files += 1;
        // Saturating, because a corrupt size in the index can be near 2^64.
        class.bytes = class.bytes.saturating_add(bytes);
        class.there_bytes = class.there_bytes.saturating_add(there_bytes);
        class.largest = class.largest.max(bytes);
        compared.complete &= sizes_known;
    }
}

/// The class of `file` when the file `there` has its name. The dates and
/// sizes compare exactly, as the conflict rules of `gozler-fileops`
/// (`Policy::replaces`) compare them when a copy starts.
fn class_of(compared: &mut Compared, file: Stat, there: Stat) -> &mut ClassTotals {
    let (Some(date), Some(date_there)) = (file.mtime, there.mtime) else {
        return &mut compared.unknown;
    };
    match date_there.cmp(&date) {
        Ordering::Less => &mut compared.older,
        Ordering::Greater => &mut compared.newer,
        Ordering::Equal => match (file.size, there.size) {
            (Some(size), Some(size_there)) if size == size_there => &mut compared.same,
            (Some(_), Some(_)) => &mut compared.resized,
            _ => &mut compared.unknown,
        },
    }
}

/// The names of one turn, to look up in the destination.
#[derive(Default)]
struct Batch {
    /// The names, one after another, as [`fold_name_into`] writes them.
    names: Vec<u8>,
    wanted: Vec<Wanted>,
    lookups: Vec<Lookup>,
}

/// A source entry whose name is to be looked up.
struct Wanted {
    /// As [`Folder::entry`].
    entry: u32,
    /// Its place in [`Batch::names`].
    name: Range<usize>,
    source: Kind,
}

/// A destination folder, and the [`Batch::wanted`] to look up in it.
struct Lookup {
    folder: Frn,
    wanted: Range<usize>,
}

impl Batch {
    fn want(&mut self, entry: u32, name: &[u8], source: Kind) {
        let start = self.names.len();
        fold_name_into(name, &mut self.names);
        self.wanted.push(Wanted {
            entry,
            name: start..self.names.len(),
            source,
        });
    }

    /// Looks up in `folder` every name wanted since the one at `first`.
    fn look_in(&mut self, folder: Frn, first: usize) {
        if first < self.wanted.len() {
            self.lookups.push(Lookup {
                folder,
                wanted: first..self.wanted.len(),
            });
        }
    }

    fn name(&self, at: usize) -> &[u8] {
        &self.names[self.wanted[at].name.clone()]
    }

    /// Each wanted name's place in [`Self::wanted`], beside its hash.
    fn places(&self) -> HashTable<(u64, usize)> {
        let mut places = HashTable::with_capacity(self.wanted.len());
        for (number, lookup) in self.lookups.iter().enumerate() {
            for at in lookup.wanted.clone() {
                let hash = hash_of(number, self.name(at));
                places.insert_unique(hash, (hash, at), |&(hash, _)| hash);
            }
        }
        places
    }

    fn clear(&mut self) {
        self.names.clear();
        self.wanted.clear();
        self.lookups.clear();
    }
}

/// The hash of folded `name` in the batch's lookup `number`.
fn hash_of(number: usize, name: &[u8]) -> u64 {
    let mut hasher = FxHasher::default();
    number.hash(&mut hasher);
    name.hash(&mut hasher);
    hasher.finish()
}

struct Comparison<'a, V> {
    from: Side<'a, V>,
    /// `None` when the destination is new or not indexed.
    into: Option<Side<'a, V>>,
    limit: Limit<'a>,
    /// Every index read so far was complete, and the source's holds every
    /// entry of its volume.
    current: bool,
    tally: Tally,
    batch: Batch,
}

impl<V: IndexedVolume> Comparison<'_, V> {
    /// Finds the selected entries, and puts the name each would get in the
    /// batch.
    fn select(&mut self, request: &CompareRequest) {
        let volume = self.from.volume;
        let held = volume.read();
        let index: &VolumeIndex = &held.index;
        self.current &= index.include_rules().is_none() && held.complete;
        let seen_by = self.from.seen_by(index);
        let mut name = Vec::new();
        for (entry, number) in request.entries.iter().zip(0u32..) {
            let head = (index.head_of(entry.file_id)).filter(|&head| shows(index, head, seen_by));
            self.tally.entries.push(head.map(|_| Compared {
                complete: true,
                ..Compared::default()
            }));
            if let Some(head) = head {
                name.clear();
                wtf8::from_utf16(&entry.name, &mut name);
                self.batch.want(number, &name, Kind::of(index, head));
            }
        }
    }

    /// Lists source folders under one hold: a folder that merges into one
    /// puts its names in the batch, and the files of any other are counted
    /// at once.
    fn list(&mut self) {
        let volume = self.from.volume;
        let held = volume.read();
        let index: &VolumeIndex = &held.index;
        self.current &= index.include_rules().is_none() && held.complete;
        let seen_by = self.from.seen_by(index);
        let mut listed = 0;
        while listed < HOLD_ENTRIES
            && !self.limit.is_over()
            && let Some(Folder { entry, frn, met }) = self.tally.folders.pop()
        {
            // Deleted since the folder above it was listed.
            let Some(folder) = index.head_of(frn) else {
                continue;
            };
            if !index.sees_into(folder, seen_by) {
                self.tally.entry(entry).complete = false;
                continue;
            }
            listed += 1;
            let first = self.batch.wanted.len();
            for child in index.children(folder) {
                listed += 1;
                let source = Kind::of(index, child);
                if let Met::Entry(_) = met {
                    self.batch.want(entry, index.entry(child).name(), source);
                } else {
                    self.tally.settle(entry, source, met);
                }
            }
            if let Met::Entry(Kind::Folder { frn, .. }) = met {
                self.batch.look_in(frn, first);
            }
        }
    }

    /// What has each name of the batch at the destination, in the order of
    /// [`Batch::wanted`], read under one hold. Each destination folder is
    /// listed once, whatever the number of names looked up in it.
    fn look_up(&mut self) -> Vec<Met> {
        let Some(into) = self
            .into
            .as_mut()
            .filter(|_| !self.batch.lookups.is_empty())
        else {
            return Vec::new();
        };
        let places = self.batch.places();
        let volume = into.volume;
        let held = volume.read();
        let index: &VolumeIndex = &held.index;
        self.current &= held.complete;
        let absent = if index.include_rules().is_none() && held.complete {
            Met::Nothing
        } else {
            Met::Unknown
        };
        let mut met = vec![absent; self.batch.wanted.len()];
        let seen_by = into.seen_by(index);
        let mut name = Vec::new();
        for (number, lookup) in self.batch.lookups.iter().enumerate() {
            let folder = (index.head_of(lookup.folder))
                .filter(|&idx| index.entry(idx).is_dir() && index.sees_into(idx, seen_by));
            let Some(folder) = folder else {
                met[lookup.wanted.clone()].fill(Met::Unknown);
                continue;
            };
            for child in index.children(folder) {
                name.clear();
                fold_name_into(index.entry(child).name(), &mut name);
                for &(_, at) in places.iter_hash(hash_of(number, &name)) {
                    if lookup.wanted.contains(&at) && self.batch.name(at) == name.as_slice() {
                        met[at] = Met::Entry(Kind::of(index, child));
                    }
                }
            }
        }
        met
    }

    /// Counts the batch's files by what they met, `met` in the order of
    /// [`Batch::wanted`], and empties the batch.
    fn settle(&mut self, met: Vec<Met>) {
        for (wanted, met) in self.batch.wanted.iter().zip(met) {
            self.tally.settle(wanted.entry, wanted.source, met);
        }
        self.batch.clear();
    }

    fn finish(mut self) -> Vec<Option<Compared>> {
        for folder in std::mem::take(&mut self.tally.folders) {
            self.tally.entry(folder.entry).complete = false;
        }
        for compared in self.tally.entries.iter_mut().flatten() {
            compared.complete &= self.current;
        }
        self.tally.entries
    }
}

/// Whether `seen_by` sees the file or folder whose hard links start at
/// `head`, by any of them that has a full path. A folder with a full path is
/// in no loop of folders, so the walk below it ends.
fn shows(index: &VolumeIndex, head: EntryIdx, seen_by: &SeenBy) -> bool {
    let next = |&link: &EntryIdx| Some(index.entry(link).next_link()).filter(|&link| link != NIL);
    core::iter::successors(Some(head), next).any(|link| {
        index.is_seen(link, seen_by) && (link == index.root() || index.depth(link).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::include::IndexSettings;
    use crate::index::NTFS_ROOT_FRN;
    use crate::links::ReparseTarget;
    use crate::proto::CompareEntry;
    use crate::query::HeldVolume;
    use crate::scope::VolumeMounts;
    use crate::usn::record::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, ParsedUsnRecord,
        USN_REASON_FILE_CREATE,
    };
    use std::cell::Cell;
    use std::sync::Arc;

    const SOURCE: &str = r"\\?\Volume{a}\";
    const TARGET: &str = r"\\?\Volume{b}\";
    /// The folder `backup`, which every test copies into.
    const BACKUP: u64 = 100;

    fn frn(record: u64) -> Frn {
        Frn::ntfs(record, 1)
    }

    /// A volume that counts the holds alive on every volume of its test.
    struct Volume<'a> {
        index: VolumeIndex,
        guid: &'static str,
        complete: bool,
        holds: &'a Cell<u32>,
    }

    struct Hold<'a>(&'a Volume<'a>);

    impl core::ops::Deref for Hold<'_> {
        type Target = VolumeIndex;

        fn deref(&self) -> &VolumeIndex {
            &self.0.index
        }
    }

    impl Drop for Hold<'_> {
        fn drop(&mut self) {
            self.0.holds.set(self.0.holds.get() - 1);
        }
    }

    impl IndexedVolume for Volume<'_> {
        type Index<'h>
            = Hold<'h>
        where
            Self: 'h;

        fn read(&self) -> HeldVolume<Hold<'_>> {
            assert_eq!(self.holds.get(), 0, "a second lock is taken under a first");
            self.holds.set(1);
            HeldVolume {
                index: Hold(self),
                complete: self.complete,
                metadata_pending: false,
            }
        }

        fn mounts(&self) -> VolumeMounts<'_> {
            VolumeMounts {
                mounts: &[],
                guid: self.guid,
            }
        }
    }

    impl<'a> Volume<'a> {
        fn new(guid: &'static str, holds: &'a Cell<u32>) -> Self {
            Volume {
                index: VolumeIndex::new(NTFS_ROOT_FRN),
                guid,
                complete: true,
                holds,
            }
        }

        fn add(&mut self, record: u64, parent: Frn, name: &str, attributes: u32) {
            self.index.insert_enum(&ParsedUsnRecord {
                frn: frn(record),
                parent_frn: parent,
                reason: USN_REASON_FILE_CREATE,
                attributes,
                name: name.as_bytes().to_vec(),
                time: 0,
            });
        }

        fn folder(&mut self, record: u64, parent: Frn, name: &str) {
            self.add(record, parent, name, FILE_ATTRIBUTE_DIRECTORY);
        }

        fn link(&mut self, record: u64, parent: Frn, name: &str) {
            let attributes = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
            self.add(record, parent, name, attributes);
            let target = ReparseTarget::Absolute(r"C:\elsewhere".into());
            assert!(self.index.set_folder_link(frn(record), Some(target)));
        }

        /// A file of `size` bytes last written at `date`.
        fn file(&mut self, record: u64, parent: Frn, name: &str, (size, date): (u64, i64)) {
            self.add(record, parent, name, 0);
            self.index.set_stat(frn(record), size, date);
        }
    }

    /// A source volume with the folder `photos`, record 10, and a target
    /// volume with the folder `backup`.
    fn volumes(holds: &Cell<u32>) -> [Volume<'_>; 2] {
        let mut source = Volume::new(SOURCE, holds);
        source.folder(10, NTFS_ROOT_FRN, "photos");
        let mut target = Volume::new(TARGET, holds);
        target.folder(BACKUP, NTFS_ROOT_FRN, "backup");
        [source, target]
    }

    /// A request to copy `entries`, each a record and a name, into `backup`.
    fn request(entries: &[(u64, &str)]) -> CompareRequest {
        CompareRequest {
            volume: SOURCE.into(),
            entries: (entries.iter())
                .map(|&(record, name)| CompareEntry {
                    file_id: frn(record),
                    name: name.encode_utf16().collect(),
                })
                .collect(),
            into: Destination::Folder {
                volume: TARGET.into(),
                file_id: frn(BACKUP),
            },
            limit_ms: 10_000,
        }
    }

    fn run(volumes: &[Volume<'_>], request: &CompareRequest) -> Vec<Option<Compared>> {
        let never = AtomicBool::new(false);
        compare(volumes, request, Viewer::Everything, &never).expect("the names are valid")
    }

    fn class(files: u64, bytes: u64, there_bytes: u64, largest: u64) -> ClassTotals {
        ClassTotals {
            files,
            bytes,
            there_bytes,
            largest,
        }
    }

    /// Each file is in the class that its date and size give, with both
    /// sizes, and names match as Windows matches them. A wrong class or a
    /// missed name makes the dialog say a wrong number of files that would
    /// be overwritten, or a wrong amount of the drive.
    #[test]
    fn each_file_is_counted_in_its_class() {
        let holds = Cell::new(0);
        let [mut source, mut target] = volumes(&holds);
        target.folder(101, frn(BACKUP), "PHOTOS");
        let pairs = [
            ("new.jpg", (7, 50), None),
            ("Old É.JPG", (100, 50), Some(("old é.jpg", (90, 40)))),
            ("old too.jpg", (30, 50), Some(("old too.jpg", (41, 49)))),
            ("edited.jpg", (5, 50), Some(("edited.jpg", (6, 51)))),
            ("same.jpg", (8, 50), Some(("SAME.jpg", (8, 50)))),
            ("resized.jpg", (9, 50), Some(("resized.jpg", (10, 50)))),
            // Windows keeps these names apart: a composed and a decomposed
            // é, and ß and ss.
            ("caf\u{e9}.jpg", (1, 50), Some(("cafe\u{301}.jpg", (1, 40)))),
            ("stra\u{df}e.jpg", (2, 50), Some(("strasse.jpg", (2, 40)))),
        ];
        for ((name, stat, there), record) in pairs.into_iter().zip(200..) {
            source.file(record, frn(10), name, stat);
            if let Some((name, stat)) = there {
                target.file(record, frn(101), name, stat);
            }
        }
        // A folder that only the source has, and one below the source folder
        // whose name a file has.
        source.folder(20, frn(10), "raw");
        source.file(21, frn(20), "deep.raw", (1000, 50));
        source.folder(30, frn(10), "blocked");
        source.file(31, frn(30), "inside.jpg", (11, 50));
        target.file(300, frn(101), "blocked", (1, 1));
        // A folder link adds no file and is not entered.
        source.link(40, frn(10), "link");
        target.index.compute_folder_sizes();

        assert_eq!(
            run(&[source, target], &request(&[(10, "photos")])),
            [Some(Compared {
                there: Standing::Folder { size: Some(159) },
                missing: class(4, 1010, 0, 1000),
                older: class(2, 130, 131, 100),
                newer: class(1, 5, 6, 5),
                same: class(1, 8, 8, 8),
                resized: class(1, 9, 10, 9),
                blocked: class(1, 11, 0, 11),
                unknown: ClassTotals::default(),
                complete: true,
            })]
        );
    }

    /// A selected entry is compared under the name it would get, and one
    /// that cannot be compared hides none of the others. Looked up by its own
    /// name, a copy to a new name would warn of a file it does not touch.
    #[test]
    fn a_selected_entry_is_compared_under_its_new_name() {
        let holds = Cell::new(0);
        let [mut source, mut target] = volumes(&holds);
        source.file(11, NTFS_ROOT_FRN, "a.txt", (5, 50));
        target.file(201, frn(BACKUP), "a.txt", (4, 40));
        target.link(202, frn(BACKUP), "photos");
        source.file(12, frn(10), "in.jpg", (3, 50));

        let mut asked = request(&[(11, "b.txt"), (99, "a.txt"), (11, "A.TXT"), (10, "photos")]);
        let volumes = [source, target];
        let answers = run(&volumes, &asked);
        let complete = Compared {
            complete: true,
            ..Compared::default()
        };
        let renamed = Compared {
            there: Standing::Nothing,
            missing: class(1, 5, 0, 5),
            ..complete.clone()
        };
        assert_eq!(
            answers,
            [
                Some(renamed.clone()),
                None,
                Some(Compared {
                    there: Standing::File { size: Some(4) },
                    older: class(1, 5, 4, 5),
                    ..complete.clone()
                }),
                Some(Compared {
                    there: Standing::FolderLink,
                    blocked: class(1, 3, 0, 3),
                    ..complete
                }),
            ]
        );

        asked.into = Destination::New;
        assert_eq!(run(&volumes, &asked)[2], Some(renamed), "a new folder");
    }

    /// Past its limit the comparison gives what it counted and says that it
    /// is not all. Marked complete, the dialog would say "Nothing is
    /// replaced" of a folder that it never listed.
    #[test]
    fn a_comparison_out_of_time_gives_what_it_counted() {
        let holds = Cell::new(0);
        let [mut source, target] = volumes(&holds);
        source.file(11, NTFS_ROOT_FRN, "a.txt", (5, 50));
        source.file(12, frn(10), "in.jpg", (3, 50));
        let mut asked = request(&[(11, "a.txt"), (10, "photos")]);
        asked.limit_ms = 0;
        let nothing = Compared {
            there: Standing::Nothing,
            ..Compared::default()
        };
        assert_eq!(
            run(&[source, target], &asked),
            [
                Some(Compared {
                    missing: class(1, 5, 0, 5),
                    complete: true,
                    ..nothing.clone()
                }),
                Some(nothing),
            ]
        );
    }

    /// Where the index may lack a name, or the date is unknown, a file is
    /// `unknown`, not missing, so the dialog never promises that nothing is
    /// replaced; the source's numbers still hold.
    #[test]
    fn what_the_index_cannot_tell_is_unknown() {
        /// Checks that the one file is unknown, and returns whether the
        /// answer is complete.
        fn unknown(volumes: &[Volume<'_>], asked: &CompareRequest) -> bool {
            let answer = run(volumes, asked).remove(0);
            let answer = answer.expect("the index holds the entry");
            assert_eq!(answer.unknown, class(1, 3, 0, 3));
            assert_eq!(answer.missing, ClassTotals::default());
            answer.complete
        }
        let holds = Cell::new(0);
        let mut both = volumes(&holds);
        both[0].file(12, frn(10), "in.jpg", (3, 50));
        let asked = request(&[(10, "photos")]);

        let exclude = |names: &str| {
            let settings = IndexSettings {
                excluded_names: names.into(),
                ..IndexSettings::default()
            };
            Arc::new(settings.rules_for(TARGET))
        };
        both[1].index.apply_rules(exclude("*.tmp"));
        assert!(unknown(&both, &asked), "Include settings leave names out");
        both[1].index.apply_rules(exclude(""));
        both[1].complete = false;
        assert!(!unknown(&both, &asked), "the destination is rescanned");
        both[1].complete = true;
        assert!(
            unknown(&both[..1], &asked),
            "the destination is not indexed"
        );

        both[1].folder(101, frn(BACKUP), "photos");
        both[1].add(102, frn(101), "in.jpg", 0);
        assert!(!unknown(&both, &asked), "a date and a size are unknown");
    }

    /// A filtered user learns nothing of a folder they may not list, not
    /// even that a file ID exists there, and the answer says that files are
    /// not counted.
    #[test]
    fn a_filtered_user_counts_only_what_they_may_list() {
        let holds = Cell::new(0);
        let [mut source, mut target] = volumes(&holds);
        source.file(12, frn(10), "in.jpg", (3, 50));
        source.folder(20, frn(10), "private");
        source.file(21, frn(20), "secret.jpg", (1000, 50));
        target.folder(101, frn(BACKUP), "photos");
        target.file(102, frn(101), "in.jpg", (2, 40));
        for (folder, descriptor) in [
            (NTFS_ROOT_FRN, &b"open"[..]),
            (frn(10), b"open"),
            (frn(20), b"closed"),
        ] {
            source.index.set_folder_descriptor(folder, descriptor);
        }
        for (folder, descriptor) in [(frn(BACKUP), &b"open"[..]), (frn(101), b"closed")] {
            target.index.set_folder_descriptor(folder, descriptor);
        }
        let may_list = |descriptor: &[u8]| descriptor == b"open";
        let answers = compare(
            &[source, target],
            &request(&[(10, "photos"), (21, "secret.jpg")]),
            Viewer::Filtered(&may_list),
            &AtomicBool::new(false),
        )
        .expect("the names are valid");
        let photos = answers[0].as_ref().expect("the user sees photos");
        assert_eq!(photos.unknown, class(1, 3, 0, 3), "in.jpg, not older");
        assert_eq!(photos.older, ClassTotals::default());
        assert_eq!(photos.missing, ClassTotals::default());
        assert!(!photos.complete);
        assert_eq!(answers[1], None);
    }

    /// A name that no entry can have refuses the request, because "nothing
    /// has this name" would tell the person that the copy replaces nothing.
    #[test]
    fn a_name_that_no_entry_can_have_is_refused() {
        let holds = Cell::new(0);
        let both = volumes(&holds);
        for name in ["", r"photos\in.jpg"] {
            let answer = compare(
                &both,
                &request(&[(10, name)]),
                Viewer::Everything,
                &AtomicBool::new(false),
            );
            assert_eq!(answer, Err(InvalidName), "{name:?}");
        }
    }
}
