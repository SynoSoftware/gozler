//! What the dialog shows of a copy or a move before it starts, and how the
//! engine and the dialog read gozlerd's comparison ([`Compared`]) for a
//! conflict rule.
//!
//! The selected entries and the names in the destination folder come from the
//! disk, so what happens to a selected file is known without gozlerd. Only
//! what is below a selected folder comes from its index.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::ops::Add;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_core::proto::{self, ClassTotals, CompareEntry, CompareRequest, Compared, Standing};
use gozler_core::types::Frn;
use gozler_winfs::{Access, Reparse, WinError, free_space, open_entry, volume_total_bytes};

use crate::conflicts::Policy;
use crate::fit::{Need, NoFit, Space, fit, signed};
use crate::identity::Identity;
use crate::listing::{LISTING_WORDS, kind};
use crate::location::Location;
use crate::names::{Holder, Kind, Names, fold};
use crate::operation::{
    self, Destination as Asked, Device, Hold, Operation, Refusal, Request, State, Total,
};
use crate::prepare::{decide_typed, locations};
use crate::receive::{Destination, Selected, receive};
use crate::totals::{Index, entered};
use crate::volumes::{max_file_size, read_volume};
use crate::win32::FILE_SUPPORTS_BLOCK_REFCOUNTING;

/// How long gozlerd may count for the dialog, in milliseconds: as long as a
/// search, because the dialog cancels a comparison that it no longer needs.
const COMPARE_MS: u32 = 10_000;

/// A number of files or bytes, by what is known of it. Amounts add up, so
/// the sum of several entries says the same of their sum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Amount {
    pub least: i64,
    /// `None` when nothing bounds it.
    pub most: Option<i64>,
}

impl Amount {
    fn exactly(number: i64) -> Amount {
        Amount {
            least: number,
            most: Some(number),
        }
    }

    /// The number, when it is known exactly.
    pub fn exact(self) -> Option<i64> {
        self.most.filter(|&most| most == self.least)
    }
}

impl Add for Amount {
    type Output = Amount;

    fn add(self, other: Amount) -> Amount {
        Amount {
            least: self.least.saturating_add(other.least),
            most: (self.most.zip(other.most)).map(|(a, b)| a.saturating_add(b)),
        }
    }
}

impl std::iter::Sum for Amount {
    fn sum<I: Iterator<Item = Amount>>(amounts: I) -> Amount {
        amounts.fold(Amount::exactly(0), Add::add)
    }
}

/// Numbers of files whose names the destination holds, by how the file there
/// compares with the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classes {
    /// The file there was last written before the source.
    pub older: Amount,
    /// The file there was last written after the source.
    pub newer: Amount,
    /// The same date and size.
    pub same: Amount,
    /// The same date and another size.
    pub resized: Amount,
}

impl Add for Classes {
    type Output = Classes;

    fn add(self, other: Classes) -> Classes {
        Classes {
            older: self.older + other.older,
            newer: self.newer + other.newer,
            same: self.same + other.same,
            resized: self.resized + other.resized,
        }
    }
}

impl std::iter::Sum for Classes {
    fn sum<I: Iterator<Item = Classes>>(classes: I) -> Classes {
        let none = Classes {
            older: Amount::exactly(0),
            newer: Amount::exactly(0),
            same: Amount::exactly(0),
            resized: Amount::exactly(0),
        };
        classes.fold(none, Add::add)
    }
}

/// The classes in the order older, newer, same and resized, each with
/// whether `policy` replaces the file there. A pair of a size and a date that
/// falls in the class asks the rule itself.
fn by_class(compared: &Compared, policy: Policy) -> [(bool, ClassTotals); 4] {
    [
        (policy.replaces(1, 1, 1, 0), compared.older),
        (policy.replaces(1, 0, 1, 1), compared.newer),
        (policy.replaces(1, 0, 1, 0), compared.same),
        (policy.replaces(1, 0, 2, 0), compared.resized),
    ]
}

/// `known` bytes, and at most the files besides that the index cannot tell
/// about.
fn bounded(compared: &Compared, known: i64) -> Amount {
    let unknown = signed(compared.unknown.bytes);
    Amount {
        least: known,
        most: (compared.complete).then(|| known.saturating_add(unknown)),
    }
}

/// The bytes that a copy under `policy` writes.
fn writes(compared: &Compared, policy: Policy) -> Amount {
    let written = (by_class(compared, policy).into_iter())
        .filter(|&(replaced, _)| replaced || policy == Policy::KeepBoth)
        .map(|(_, class)| signed(class.bytes))
        .fold(signed(compared.missing.bytes), i64::saturating_add);
    bounded(compared, written)
}

/// The bytes there that a copy or a move under `policy` replaces.
fn replaced_bytes(compared: &Compared, policy: Policy) -> i64 {
    (by_class(compared, policy).into_iter())
        .filter(|&(replaced, _)| replaced)
        .map(|(_, class)| signed(class.there_bytes))
        .fold(0, i64::saturating_add)
}

/// What the drive loses to a copy under `policy`: the bytes written less
/// those of the files they replace.
pub(crate) fn uses(compared: &Compared, policy: Policy) -> Amount {
    writes(compared, policy) + Amount::exactly(-replaced_bytes(compared, policy))
}

/// How [`compare`] asks gozlerd.
pub(crate) struct Asking<'a> {
    pub(crate) index: &'a dyn Index,
    pub(crate) cancel: &'a Arc<AtomicBool>,
    /// How long gozlerd may count for the folders of one volume.
    pub(crate) limit_ms: u32,
}

/// How each of `folders`, with the name it is to get, compares with `into`,
/// or with nothing when that is `None`. It opens each folder for its file ID.
/// `None` for a folder that gozlerd does not answer for.
pub(crate) fn compare(
    folders: &[(&Selected, &[u16])],
    into: Option<&Destination>,
    asking: &Asking<'_>,
) -> Vec<Option<Compared>> {
    let mut compared = vec![None; folders.len()];
    if folders.is_empty() {
        return compared;
    }
    let into = match into.map(meets).transpose() {
        Ok(into) => into.unwrap_or(proto::Destination::New),
        Err(_) => return compared,
    };
    let mut volumes: BTreeMap<&[u16], (Vec<usize>, Vec<CompareEntry>)> = BTreeMap::new();
    for (at, &(selected, name)) in folders.iter().enumerate() {
        if asking.cancel.load(Ordering::Relaxed) {
            return compared;
        }
        let identity = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| entry.identity());
        // One that does not open has no answer; the copy lists why.
        if let Ok(identity) = identity {
            let asked = volumes.entry(selected.identity.volume()).or_default();
            asked.0.push(at);
            asked.1.push(CompareEntry {
                file_id: Frn(identity.file_id),
                name: name.to_vec(),
            });
        }
    }
    for (volume, (places, entries)) in volumes {
        let request = CompareRequest {
            volume: String::from_utf16_lossy(volume),
            entries,
            into: into.clone(),
            limit_ms: asking.limit_ms,
        };
        let answers = asking.index.compare(request, asking.cancel);
        for (at, answer) in places.into_iter().zip(answers.into_iter().flatten()) {
            compared[at] = answer;
        }
    }
    compared
}

/// `destination` as gozlerd finds it: by its file ID, so a folder that is
/// reached through a junction is the junction's target.
fn meets(destination: &Destination) -> Result<proto::Destination, WinError> {
    if !destination.missing.is_empty() {
        return Ok(proto::Destination::New);
    }
    Ok(proto::Destination::Folder {
        volume: String::from_utf16_lossy(destination.identity.volume()),
        file_id: Frn(destination.entry.identity()?.file_id),
    })
}

/// What the dialog shows of a copy or a move, for every rule at once
/// ([`crate::Queue::facts`]).
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The selected entries that the operation would act on, in the order of
    /// its sources. One that is gone, that cannot be read or that lies below
    /// another selected folder is not among them.
    pub entries: Vec<EntryFacts>,
    /// The drive or share that holds the destination; `None` when the
    /// destination cannot be used.
    pub drive: Option<Drive>,
    /// The disks and servers that the operation would use: those that hold
    /// `entries`, and the destination's.
    pub devices: Vec<Device>,
    /// Why the operation would be refused before it looks at the space.
    pub refusal: Option<Refusal>,
}

/// The drive that a copy writes to. Each part that Windows does not tell is
/// `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// As the person knows it, such as `F:` or `\\nas\media`.
    pub name: PathBuf,
    pub size: Option<u64>,
    /// What the person may still write there.
    pub free: Option<u64>,
    /// The free space less what the operations in the queue will still write
    /// there.
    pub room: Option<u64>,
    /// The most bytes of one file there; `None` also without a limit.
    pub max_file: Option<u64>,
}

/// An operation on a disk that a new copy or move needs
/// ([`Facts::sharing`]).
#[derive(Debug, Clone)]
pub struct Sharing<'a> {
    pub operation: &'a Operation,
    /// The new one's drives for which it waits for this operation, by their
    /// names in [`Facts::devices`]. Empty when there is room beside it.
    pub waits: Vec<&'a Path>,
    /// Run first makes this operation wait instead. A retry goes first all
    /// the same, and one whose drive does not answer cannot make room.
    pub yields: bool,
}

/// What the dialog shows of one selected entry.
#[derive(Debug, Clone)]
pub struct EntryFacts {
    /// As the window gave it.
    pub path: PathBuf,
    /// What has its name at the destination. For an entry that goes into its
    /// own folder that is the entry itself.
    pub there: Standing,
    /// It goes into its own folder under its own name.
    home: bool,
    /// Another selected entry has the name and takes it first.
    shares_name: bool,
    transfer: Transfer,
    /// The size of a file, for the drive's limit.
    file: Option<u64>,
    compared: Compared,
}

/// How an entry gets to the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Copied,
    /// Within one volume that can share the blocks of a file, so it takes no
    /// more than its size, and mostly nothing.
    Cloned,
    /// A move within one volume.
    Renamed,
}

impl EntryFacts {
    /// Whether it gets a number under every rule that writes it, because it
    /// is copied into its own folder or another selected entry has its name.
    pub fn numbered(&self) -> bool {
        self.shares_name || (self.home && self.transfer != Transfer::Renamed)
    }

    /// The bytes of the entry and everything below it.
    pub fn size(&self) -> Amount {
        let compared = &self.compared;
        let known = [
            compared.missing,
            compared.older,
            compared.newer,
            compared.same,
            compared.resized,
            compared.blocked,
        ];
        let known = (known.iter())
            .map(|class| signed(class.bytes))
            .fold(0, i64::saturating_add);
        let unknown = signed(compared.unknown.bytes);
        let known = known.saturating_add(unknown);
        Amount {
            least: known,
            most: compared.complete.then_some(known),
        }
    }

    /// The files at the destination that `policy` replaces.
    pub fn replaces(&self, policy: Policy) -> Classes {
        self.classes(policy, true)
    }

    /// The files at the destination that `policy` leaves as they are.
    pub fn stays(&self, policy: Policy) -> Classes {
        self.classes(policy, false)
    }

    fn classes(&self, policy: Policy, wanted: bool) -> Classes {
        let compared = &self.compared;
        let [older, newer, same, resized] = by_class(compared, policy).map(|(replaced, class)| {
            if replaced != wanted {
                return Amount::exactly(0);
            }
            let files = signed(class.files);
            let unknown = signed(compared.unknown.files);
            Amount {
                least: files,
                most: (compared.complete).then(|| files.saturating_add(unknown)),
            }
        });
        Classes {
            older,
            newer,
            same,
            resized,
        }
    }

    /// The bytes that are copied under `policy`.
    pub fn writes(&self, policy: Policy) -> Amount {
        let skipped = self.shares_name && policy == Policy::Skip;
        if skipped || self.transfer == Transfer::Renamed {
            Amount::exactly(0)
        } else {
            writes(&self.compared, policy)
        }
    }

    /// What the drive loses under `policy`: the bytes written less those of
    /// the files they replace, so it can be negative.
    pub fn uses(&self, policy: Policy) -> Amount {
        let mut written = self.writes(policy);
        if self.transfer == Transfer::Cloned {
            written.least = 0;
        }
        written + Amount::exactly(-replaced_bytes(&self.compared, policy))
    }

    fn need(&self, policy: Policy) -> Need {
        let written = self.writes(policy) != Amount::exactly(0);
        Need {
            bytes: self.uses(policy).exact(),
            file: self.file.filter(|_| written),
        }
    }
}

impl Facts {
    /// Decides for each entry whether it goes under `policy`, as the engine
    /// decides before the first write: `None` when it does. `chosen` says
    /// which entries, by their index, the person wants to copy; the others
    /// take no room and have no reason here.
    pub fn fit(&self, policy: Policy, chosen: impl Fn(usize) -> bool) -> Vec<Option<NoFit>> {
        let needs = (self.entries.iter().enumerate()).map(|(at, entry)| {
            if chosen(at) {
                entry.need(policy)
            } else {
                Need::default()
            }
        });
        let drive = self.drive.as_ref();
        let space = Space {
            room: drive.and_then(|drive| drive.room),
            max_file: drive.and_then(|drive| drive.max_file),
        };
        fit(needs, space)
    }

    /// Those of `operations` that work on a disk that this one needs, or that
    /// it would wait for. The queue decided who waits
    /// ([`Device::blocks`]), so this holds for the moment of the snapshot. It
    /// takes no time that grows with the entries.
    pub fn sharing<'a>(&'a self, operations: &'a [Operation]) -> Vec<Sharing<'a>> {
        let mut sharing = Vec::new();
        for operation in operations {
            // These wait for no disk, and nothing waits for them.
            if let Request::Delete { .. } | Request::Rename { .. } = &*operation.request {
                continue;
            }
            let mut waits: Vec<&Path> = Vec::new();
            let (mut works, mut answers) = (false, true);
            for device in &operation.devices {
                for need in (self.devices.iter()).filter(|need| need.disk == device.disk) {
                    works |= device.hold == Hold::Held;
                    answers &= device.hold != Hold::Silent;
                    if device.blocks && !waits.contains(&need.name.as_path()) {
                        waits.push(&need.name);
                    }
                }
            }
            if works || !waits.is_empty() {
                sharing.push(Sharing {
                    operation,
                    waits,
                    // Only its retries give an ended operation devices.
                    yields: answers && !matches!(operation.state, State::Ended(_)),
                });
            }
        }
        sharing
    }
}

/// [`crate::Queue::facts`]. `ahead` gives the bytes that the queue will still
/// write to a volume, named by the volume part of an identity.
pub(crate) fn facts(
    request: &Request,
    index: &dyn Index,
    ahead: &dyn Fn(&[u16]) -> u64,
    cancel: &Arc<AtomicBool>,
) -> Facts {
    let (sources, destination, moving) = match request {
        Request::Copy {
            sources,
            destination,
            ..
        } => (sources, destination, false),
        Request::Move {
            sources,
            destination,
            ..
        } => (sources, destination, true),
        _ => return Facts::default(),
    };
    let decided = match destination {
        Asked::Typed(path) => decide_typed(sources, path),
        destination => destination.clone(),
    };
    let (received, into, refusal) = match receive(sources, Some(decided.folder()), cancel, None) {
        Ok((received, into)) => (received, into, None),
        Err(refusal) => {
            let (received, _) = receive(sources, None, cancel, None)
                .expect("only a destination refuses the entries");
            (received, None, Some(refusal))
        }
    };
    let new_name: Option<Vec<u16>> = match &decided {
        Asked::Named { name, .. } => Some(name.encode_wide().collect()),
        Asked::Folder(_) | Asked::Typed(_) => None,
    };
    let names: Vec<&[u16]> = (received.entries.iter())
        .map(|selected| new_name.as_deref().unwrap_or(selected.identity.name()))
        .collect();
    let mut meeting = Meeting::new(into.as_ref(), moving, cancel);
    let mut entries: Vec<EntryFacts> = (received.entries.iter().zip(&names))
        .map(|(selected, name)| meeting.meet(selected, name))
        .collect();
    let asking = Asking {
        index,
        cancel,
        limit_ms: COMPARE_MS,
    };
    let folders: Vec<usize> = (0..entries.len())
        .filter(|&at| entered(&received.entries[at]))
        .collect();
    let (merging, others): (Vec<usize>, Vec<usize>) = (folders.into_iter()).partition(|&at| {
        let entry = &entries[at];
        !entry.home && !entry.shares_name && matches!(entry.there, Standing::Folder { .. })
    });
    for (places, into) in [(merging, into.as_ref()), (others, None)] {
        let selected: Vec<(&Selected, &[u16])> = (places.iter())
            .map(|&at| (&received.entries[at], names[at]))
            .collect();
        let answers = compare(&selected, into, &asking);
        let without: Vec<&Selected> = (selected.iter().zip(&answers))
            .filter(|(_, answer)| answer.is_none())
            .map(|((selected, _), _)| *selected)
            .collect();
        let mut below = below(&without, &asking).into_iter();
        for (at, answer) in places.into_iter().zip(answers) {
            let answer = answer.or_else(|| {
                let mut total = below.next().flatten()?;
                if into.is_some() {
                    total.unknown = std::mem::take(&mut total.missing);
                }
                Some(total)
            });
            entries[at].take(answer.unwrap_or_default(), into.is_some());
        }
    }
    let target = (into.as_ref()).map(|into| target(into, &decided, &received.entries, moving));
    let at_target = into.as_ref().map(|into| into.identity.volume());
    let elsewhere = (received.entries.iter())
        .map(|entry| (entry.path.as_slice(), entry.identity.volume()))
        .filter(|&(_, volume)| Some(volume) != at_target);
    let sources = locations(elsewhere, operation::Access::Read);
    let devices = (sources.iter().chain(&target))
        .flat_map(|location| location.devices(Hold::Awaited))
        .collect();
    Facts {
        entries,
        drive: (into.as_ref().zip(target.as_ref()))
            .map(|(into, target)| drive(into, target, ahead)),
        devices,
        refusal,
    }
}

/// The volume of the destination `into`, with what a copy of `entries`, or a
/// move when it is `moving`, does there.
fn target(into: &Destination, asked: &Asked, entries: &[Selected], moving: bool) -> Location {
    let given: Vec<u16> = asked.folder().as_os_str().encode_wide().collect();
    let volume = into.identity.volume();
    let within = |entry: &Selected| entry.identity.volume() == volume;
    let access = match (entries.iter().any(within), moving) {
        (true, true) if entries.iter().all(within) => operation::Access::None,
        (true, false) => operation::Access::Both,
        _ => operation::Access::Write,
    };
    Location::new(&given, volume, read_volume(volume).disks, access)
}

/// The destination while the selected entries meet its names, one after the
/// other, as the run lets them.
struct Meeting<'a> {
    into: Option<&'a Destination>,
    /// Its names, and those that earlier entries took; `None` when they
    /// cannot be read.
    held: Option<Names>,
    clones: bool,
    moving: bool,
}

impl<'a> Meeting<'a> {
    fn new(into: Option<&'a Destination>, moving: bool, cancel: &AtomicBool) -> Meeting<'a> {
        let stopped = || cancel.load(Ordering::Relaxed);
        let flags = into.and_then(|into| into.entry.volume_flags().ok());
        Meeting {
            into,
            held: into.and_then(|into| into.names(&mut vec![0u64; LISTING_WORDS], stopped).ok()),
            clones: flags.is_some_and(|flags| flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0),
            moving,
        }
    }

    /// What `selected` meets under `name`, by the disk: complete for a file
    /// and a link, and still without its files for a folder.
    fn meet(&mut self, selected: &Selected, name: &[u16]) -> EntryFacts {
        let home = (self.into).is_some_and(|into| selected.stays_in(&into.identity, &fold(name)));
        let one_volume =
            (self.into).is_some_and(|into| selected.identity.volume() == into.identity.volume());
        let holder = self.held.as_ref().map(|names| names.get(name));
        let there = match holder {
            None => Standing::Unknown,
            Some(None | Some(Holder::Ours)) => Standing::Nothing,
            Some(Some(Holder::Found(found))) => match found.kind {
                Kind::File => Standing::File {
                    size: Some(found.size),
                },
                Kind::Folder => Standing::Folder { size: None },
                Kind::FolderLink => Standing::FolderLink,
            },
        };
        let own = kind(selected.tag.attributes, selected.tag.reparse_tag);
        // A folder merges, and leaves its name to the folder there.
        if let Some(held) = &mut self.held
            && !matches!((own, there), (Kind::Folder, Standing::Folder { .. }))
        {
            held.insert(name, Holder::Ours);
        }
        EntryFacts {
            path: PathBuf::from(OsString::from_wide(&selected.path)),
            there,
            home,
            shares_name: holder == Some(Some(Holder::Ours)),
            transfer: match (self.moving, one_volume) {
                (true, true) => Transfer::Renamed,
                (false, true) if self.clones => Transfer::Cloned,
                _ => Transfer::Copied,
            },
            file: selected.size(),
            compared: match own {
                Kind::File => file_class(selected, if home { Some(None) } else { holder }),
                Kind::Folder | Kind::FolderLink => Compared {
                    complete: true,
                    ..Compared::default()
                },
            },
        }
    }
}

/// The file `selected` in the class that what holds its name gives it, as
/// gozlerd classes the files below a folder. `holder` is `None` when the
/// names there are not known.
fn file_class(selected: &Selected, holder: Option<Option<Holder>>) -> Compared {
    use std::cmp::Ordering::{Equal, Greater, Less};

    let mut compared = Compared {
        complete: true,
        ..Compared::default()
    };
    let size = selected.stat.size;
    let mut there_bytes = 0;
    let class = match holder {
        None => &mut compared.unknown,
        Some(None | Some(Holder::Ours)) => &mut compared.missing,
        Some(Some(Holder::Found(found))) if found.kind != Kind::File => &mut compared.blocked,
        Some(Some(Holder::Found(found))) => {
            there_bytes = found.size;
            match found.last_write.cmp(&selected.stat.last_write) {
                Less => &mut compared.older,
                Greater => &mut compared.newer,
                Equal if found.size == size => &mut compared.same,
                Equal => &mut compared.resized,
            }
        }
    };
    *class = ClassTotals {
        files: 1,
        bytes: size,
        there_bytes,
        largest: size,
    };
    compared
}

impl EntryFacts {
    /// Takes what is known of the files of a folder. One that was not
    /// `merged` was compared with nothing, so what has its name decides what
    /// its files meet.
    fn take(&mut self, mut compared: Compared, merged: bool) {
        if merged {
            if let Standing::Folder { .. } = compared.there {
                self.there = compared.there;
            }
        } else if !self.home && !self.shares_name {
            let files = std::mem::take(&mut compared.missing);
            match self.there {
                Standing::Unknown => compared.unknown = files,
                Standing::File { .. } | Standing::FolderLink => compared.blocked = files,
                Standing::Nothing | Standing::Folder { .. } => compared.missing = files,
            }
        }
        self.compared = compared;
    }
}

/// The files below each of `folders` by gozlerd's totals, for a gozlerd that
/// does not compare. `None` where it has none.
fn below(folders: &[&Selected], asking: &Asking<'_>) -> Vec<Option<Compared>> {
    let mut volumes: BTreeMap<&[u16], Vec<usize>> = BTreeMap::new();
    for (at, folder) in folders.iter().enumerate() {
        (volumes.entry(folder.identity.volume()).or_default()).push(at);
    }
    let mut found = vec![None; folders.len()];
    for places in volumes.into_values() {
        let identities: Vec<&Identity> = (places.iter()).map(|&at| &folders[at].identity).collect();
        let totals = asking.index.below(&identities, asking.cancel);
        for (at, total) in places.into_iter().zip(totals.into_iter().flatten()) {
            found[at] = Some(total);
        }
    }
    (found.into_iter())
        .map(|total: Option<Total>| {
            total.map(|total| Compared {
                missing: ClassTotals {
                    files: total.items,
                    bytes: total.bytes,
                    ..ClassTotals::default()
                },
                complete: true,
                ..Compared::default()
            })
        })
        .collect()
}

fn drive(into: &Destination, location: &Location, ahead: &dyn Fn(&[u16]) -> u64) -> Drive {
    let volume = into.identity.volume();
    let free = free_space(&into.verbatim).ok();
    Drive {
        name: location.name.clone(),
        size: volume_total_bytes(&String::from_utf16_lossy(&location.root)).ok(),
        free,
        room: free.map(|free| free.saturating_sub(ahead(volume))),
        max_file: (into.entry.file_system_name().ok()).and_then(|name| max_file_size(&name)),
    }
}
