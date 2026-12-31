//! What the dialog shows of a copy or a move before it starts, and how the
//! engine and the dialog read gozlerd's comparison ([`Compared`]) for a
//! conflict rule.
//!
//! The selected entries and the names in the destination folder come from the
//! disk, so what happens to a selected file is known without gozlerd. Only
//! what is below a selected folder comes from its index.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::ops::Add;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gozler_core::proto::{self, ClassTotals, CompareEntry, CompareRequest, Compared, Standing};
use gozler_core::types::Frn;
use gozler_winfs::{Access, Reparse, WinError, free_space, open_entry, volume_total_bytes};

use crate::conflicts::{Policy, time_there};
use crate::copy::TargetVolume;
use crate::fit::{Amount, Arrival, Need, NoFit, Space, fit, signed};
use crate::identity::{Identity, units};
use crate::listing::{LISTING_WORDS, kind};
use crate::location::Location;
use crate::names::{Holder, Kind, Names, fold};
use crate::operation::{
    self, Destination as Asked, Device, Hold, Operation, OperationId, Refusal, Request, State,
};
use crate::prepare::{OneFolder, copy_end, decide_typed, locations};
use crate::receive::{Destination, Selected, receive};
use crate::totals::{Index, entered};
use crate::volumes::read_volume;
use crate::waits::{CopyEnd, Paths, Plan};

/// How long gozlerd may count for the dialog, in milliseconds: as long as a
/// search, because the dialog cancels a comparison that it no longer needs.
const COMPARE_MS: u32 = 10_000;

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

/// What the drive loses to an entry under `policy` ([`Arrival::uses`]).
pub(crate) fn uses(compared: &Compared, policy: Policy, arrival: Arrival) -> Amount {
    arrival.uses(writes(compared, policy), replaced_bytes(compared, policy))
}

/// How [`compare`] asks gozlerd.
pub(crate) struct Asking<'a> {
    pub(crate) index: &'a dyn Index,
    pub(crate) cancel: &'a Arc<AtomicBool>,
    /// How long gozlerd may count for the folders of one volume.
    pub(crate) limit_ms: u32,
    /// When to stop waiting for its answer.
    pub(crate) until: Option<Instant>,
}

/// How each of `folders`, with the name it is to get, compares with `into`,
/// or with nothing when that is `None`. It opens each local folder for its
/// file ID. `None` for a folder that gozlerd does not answer for.
pub(crate) fn compare(
    folders: &[(&Selected, &[u16])],
    into: Option<&Destination>,
    asking: &Asking<'_>,
) -> Vec<Option<Compared>> {
    let mut compared = vec![None; folders.len()];
    if !(folders.iter()).any(|(selected, _)| selected.identity.is_local()) {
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
        if !selected.identity.is_local() {
            continue;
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
        let answers = asking.index.compare(request, asking.cancel, asking.until);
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
    /// `entries`, and the destination's. Each part of it, one for each volume
    /// that holds entries, names its own, so a disk can be there twice.
    pub devices: Vec<Device>,
    /// Why the operation would be refused before it looks at the space.
    pub refusal: Option<Refusal>,
    /// The operations that would go first because it and they use the same
    /// files.
    pub follows: Vec<OperationId>,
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
    /// the same, one whose drive does not answer cannot make room, and one
    /// that works beside the new one need not.
    pub yields: bool,
    /// It waits only because both use the same files. With Run first it does
    /// not.
    pub follows: bool,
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
    arrival: Arrival,
    /// The size of a file.
    file: Option<u64>,
    /// The bytes of a file are those that a copy of it takes at the
    /// destination ([`TargetVolume::bytes_of`]).
    compared: Compared,
}

impl EntryFacts {
    /// Whether it gets a number under every rule that writes it, because it
    /// is copied into its own folder or another selected entry has its name.
    pub fn numbered(&self) -> bool {
        self.shares_name || (self.home && self.arrival != Arrival::Renamed)
    }

    /// The bytes of the entry and everything below it.
    pub fn size(&self) -> Amount {
        if let Some(size) = self.file {
            return Amount::exactly(signed(size));
        }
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

    /// What the drive loses under `policy`: the bytes written less those of
    /// the files they replace, so it can be negative.
    pub fn uses(&self, policy: Policy) -> Amount {
        if self.shares_name && policy == Policy::Skip {
            Amount::exactly(0)
        } else {
            uses(&self.compared, policy, self.arrival)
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
                Need::new(entry.uses(policy), entry.file)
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
            let (mut works, mut holds, mut answers) = (false, false, true);
            for device in &operation.devices {
                for need in (self.devices.iter()).filter(|need| need.disk == device.disk) {
                    works |= matches!(device.hold, Hold::Held | Hold::Beside);
                    // This one waits for nobody there.
                    if need.hold == Hold::Beside {
                        continue;
                    }
                    holds |= device.hold == Hold::Held || device.blocks;
                    answers &= device.hold != Hold::Silent;
                    if device.blocks && !waits.contains(&need.name.as_path()) {
                        waits.push(&need.name);
                    }
                }
            }
            let follows = waits.is_empty() && self.follows.contains(&operation.id);
            if follows {
                waits = (self.devices.iter())
                    .filter(|need| (operation.devices.iter()).any(|one| one.disk == need.disk))
                    .map(|need| need.name.as_path())
                    .collect();
                waits.dedup();
            }
            if works || !waits.is_empty() {
                sharing.push(Sharing {
                    operation,
                    waits,
                    // Only its retries give an ended operation devices.
                    yields: holds && answers && !matches!(operation.state, State::Ended(_)),
                    follows,
                });
            }
        }
        sharing
    }
}

/// [`crate::Queue::facts`]. `ahead` gives the bytes that the queue will still
/// write to a volume, named by the volume part of an identity. Returns with
/// them the files that the operation would use, for [`Facts::follows`].
pub(crate) fn facts(
    request: &Request,
    index: &dyn Index,
    ahead: &dyn Fn(&[u16]) -> u64,
    cancel: &Arc<AtomicBool>,
) -> (Facts, Paths) {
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
        _ => return Default::default(),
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
    // As prepare sets it for its survey.
    if let (Some(into), Some(target)) = (&into, &mut meeting.target) {
        let there = into.identity.volume();
        let others: BTreeSet<&[u16]> = (received.entries.iter())
            .map(|entry| entry.identity.volume())
            .filter(|volume| *volume != there)
            .collect();
        target.hour_apart = !others.is_empty() && {
            let local_time = read_volume(there).local_time;
            (others.iter()).any(|volume| read_volume(volume).local_time != local_time)
        };
    }
    let mut entries: Vec<EntryFacts> = (received.entries.iter().zip(&names))
        .map(|(selected, name)| meeting.meet(selected, name))
        .collect();
    let asking = Asking {
        index,
        cancel,
        limit_ms: COMPARE_MS,
        until: None,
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
    let mut paths = Paths::default();
    if let Some(into) = &into {
        for ((selected, name), entry) in received.entries.iter().zip(&names).zip(&entries) {
            let name = (!entry.numbered()).then_some(*name);
            paths.transfer(&selected.identity, moving, &into.identity, name);
        }
    }
    let max_file = meeting.target.and_then(|target| target.max_file);
    let target = into.as_ref().map(|into| {
        let given = units(decided.folder());
        let volume = into.identity.volume();
        copy_end(&given, volume, read_volume(volume), operation::Access::None)
    });
    let plans = match (&into, &target) {
        (Some(into), Some(target)) => plans(into, target, &received.entries, moving),
        _ => {
            let sources = (received.entries.iter())
                .map(|entry| (entry.path.as_slice(), entry.identity.volume()));
            vec![Plan::of(locations(sources, operation::Access::Read))]
        }
    };
    let devices = |locations: &[Location], hold| -> Vec<Device> {
        (locations.iter())
            .flat_map(|location| location.devices(hold))
            .collect()
    };
    let facts = Facts {
        entries,
        drive: (into.as_ref().zip(target.as_ref()))
            .map(|(into, (location, _))| drive(into, location, max_file, ahead)),
        devices: (plans.iter())
            .flat_map(|plan| {
                [
                    devices(&plan.locations, Hold::Awaited),
                    devices(&plan.beside, Hold::Beside),
                ]
            })
            .flatten()
            .collect(),
        refusal,
        follows: Vec::new(),
    };
    (facts, paths)
}

/// How a copy of `entries` to `into`, or a move when it is `moving`, uses its
/// drives: a plan for each volume that holds some of them, as prepare makes
/// them.
fn plans(into: &Destination, target: &CopyEnd, entries: &[Selected], moving: bool) -> Vec<Plan> {
    let mut volumes: BTreeMap<&[u16], &Selected> = BTreeMap::new();
    for entry in entries {
        volumes.entry(entry.identity.volume()).or_insert(entry);
    }
    let here = volumes.remove(into.identity.volume());
    let mut plans: Vec<Plan> = (volumes.into_iter())
        .map(|(volume, entry)| {
            let source = copy_end(
                &entry.path,
                volume,
                read_volume(volume),
                operation::Access::Read,
            );
            Plan::copy(target.clone(), Some(source))
        })
        .collect();
    if here.is_some() && !moving {
        plans.push(Plan::copy(target.clone(), None));
    } else if plans.is_empty() {
        plans.push(Plan::beside(vec![target.0.clone()]));
    }
    plans
}

/// The destination while the selected entries meet its names, one after the
/// other, as the run lets them.
struct Meeting<'a> {
    into: Option<&'a Destination>,
    /// Finds the entries that stand in it already.
    one_folder: Option<OneFolder<'a>>,
    /// Its names, and those that earlier entries took; `None` when they
    /// cannot be read.
    held: Option<Names>,
    /// What the volume of `into` can do.
    target: Option<TargetVolume>,
    moving: bool,
}

impl<'a> Meeting<'a> {
    fn new(into: Option<&'a Destination>, moving: bool, cancel: &AtomicBool) -> Meeting<'a> {
        let stopped = || cancel.load(Ordering::Relaxed);
        Meeting {
            into,
            one_folder: into.map(OneFolder::new),
            held: into.and_then(|into| into.names(&mut vec![0u64; LISTING_WORDS], stopped).ok()),
            target: into.map(TargetVolume::of),
            moving,
        }
    }

    /// What `selected` meets under `name`, by the disk: complete for a file
    /// and a link, and still without its files for a folder.
    fn meet(&mut self, selected: &Selected, name: &[u16]) -> EntryFacts {
        let home = (self.one_folder.as_mut())
            .is_some_and(|one_folder| one_folder.is_home(selected, name, &fold(name)));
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
        let arrival = (self.target).map_or(Arrival::Copied, |target| {
            target.arrival(self.moving, one_volume)
        });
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
            arrival,
            file: selected.size(),
            compared: match own {
                Kind::File => {
                    let bytes = (self.target)
                        .map_or(selected.stat.size, |target| target.bytes_of(selected));
                    let holder = if home { Some(None) } else { holder };
                    let hour_apart = self.target.is_some_and(|target| target.hour_apart);
                    file_class(selected, bytes, holder, hour_apart)
                }
                Kind::Folder | Kind::FolderLink => Compared {
                    complete: true,
                    ..Compared::default()
                },
            },
        }
    }
}

/// The file `selected`, of which a copy takes `bytes`, in the class that what
/// holds its name gives it, as gozlerd classes the files below a folder.
/// `holder` is `None` when the names there are not known. `hour_apart` is
/// [`TargetVolume::hour_apart`].
fn file_class(
    selected: &Selected,
    bytes: u64,
    holder: Option<Option<Holder>>,
    hour_apart: bool,
) -> Compared {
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
            let source = (size, selected.stat.last_write);
            let last_write = time_there(source, (found.size, found.last_write), hour_apart);
            match last_write.cmp(&selected.stat.last_write) {
                Less => &mut compared.older,
                Greater => &mut compared.newer,
                Equal if found.size == size => &mut compared.same,
                Equal => &mut compared.resized,
            }
        }
    };
    *class = ClassTotals {
        files: 1,
        bytes,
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
    let identities: Vec<&Identity> = folders.iter().map(|folder| &folder.identity).collect();
    let totals = asking.index.below(&identities, asking.cancel, asking.until);
    (totals.into_iter())
        .map(|total| {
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

fn drive(
    into: &Destination,
    location: &Location,
    max_file: Option<u64>,
    ahead: &dyn Fn(&[u16]) -> u64,
) -> Drive {
    let volume = into.identity.volume();
    let free = free_space(&into.verbatim).ok();
    Drive {
        name: location.name.clone(),
        size: volume_total_bytes(&String::from_utf16_lossy(&location.root)).ok(),
        free,
        room: free.map(|free| free.saturating_sub(ahead(volume))),
        max_file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpeedSettings;
    use crate::conflicts::{Rule, Run};
    use crate::operation::Total;
    use crate::prepare::{Preparation, Work, prepare};
    use crate::tests::{NoIndex, Scratch, write_sparse};

    /// gozlerd that knows the total of the folders named `known` only.
    struct Partly;

    impl Index for Partly {
        fn below(
            &self,
            folders: &[&Identity],
            _: &Arc<AtomicBool>,
            _: Option<Instant>,
        ) -> Vec<Option<Total>> {
            let known: Vec<u16> = "known".encode_utf16().collect();
            let total = Total {
                items: 1,
                bytes: 10,
            };
            (folders.iter())
                .map(|folder| (folder.name() == known).then_some(total))
                .collect()
        }
    }

    fn copy(sources: Vec<PathBuf>, into: PathBuf) -> Request {
        Request::Copy {
            policy: Policy::default(),
            sources,
            destination: Asked::Folder(into),
            left_out: Vec::new(),
        }
    }

    /// `facts` of `request` for a drive with `room` bytes left.
    fn with_room(request: &Request, index: &dyn Index, room: u64) -> Facts {
        let (mut facts, _) = facts(request, index, &|_| 0, &Arc::default());
        facts.drive.as_mut().expect("a destination").room = Some(room);
        facts
    }

    /// The copy keeps the file sparse, so the dialog must not leave out one
    /// that fits only by the space it takes. It still shows its full size.
    #[test]
    fn a_sparse_file_needs_only_the_space_that_it_takes() {
        const MIB: u64 = 1024 * 1024;
        let scratch = Scratch::new("sparse-fits");
        let source = scratch.path("disk.img");
        write_sparse(&source, 64 * MIB, &[(0, vec![1; 1024])]);
        let request = copy(vec![source], scratch.path("out"));
        let facts = with_room(&request, &NoIndex, 32 * MIB);
        assert_eq!(facts.fit(Policy::default(), |_| true), [None]);
        assert_eq!(facts.entries[0].size().exact(), Some(64 * MIB as i64));
    }

    /// A folder of unknown size must not hide the size of another: neither
    /// the dialog nor the run would then see that the known one does not fit.
    #[test]
    fn an_unknown_folder_does_not_hide_the_size_of_a_known_one() {
        let scratch = Scratch::new("partly-known");
        let sources = ["unknown", "known"].map(|name| scratch.path(name));
        for folder in &sources {
            std::fs::create_dir(folder).expect("a folder");
        }
        let request = copy(sources.to_vec(), scratch.path("out"));
        let only_unknown = [None, Some(NoFit::NoSpace)];

        let facts = with_room(&request, &Partly, 5);
        let sizes = [0, 1].map(|at| facts.entries[at].size());
        assert_eq!(sizes, [Amount::default(), Amount::exactly(10)]);
        assert_eq!(facts.fit(Policy::default(), |_| true), only_unknown);

        let preparation = Preparation {
            settings: &SpeedSettings::automatic(),
            rule: Rule {
                choice: Some(Policy::default()),
                run: Run::First { started: None },
            },
            index: &Partly,
            cancel: &Arc::default(),
            pause: None,
            retry: None,
            lost: &[],
        };
        let ready = prepare(&request, &preparation).expect("prepared");
        assert_eq!(ready.prepared.total, None);
        let [(_, Work::Transfer(transfer))] = &ready.work[..] else {
            panic!("one copy")
        };
        let destination = &transfer.destination.received;
        let fits = transfer.room.admit(destination, None, &|_| u64::MAX);
        assert_eq!((fits.entries, fits.refusal), (only_unknown.to_vec(), None));
    }
}
