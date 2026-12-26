//! Physical-device admission and explicit ordering. Ready work gets every
//! device together or none. Waiting work reserves nothing, except while a
//! retry goes first: a retry of a few files then costs no copy its turn.

use std::collections::HashMap;
use std::time::Duration;

use crate::identity::{Identity, PathTrie};
use crate::location::{Location, Reach};
use crate::names::fold;
use crate::operation::{Access, OperationId};
use crate::volumes::{Disk, VolumeClass};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) disks: Vec<Disk>,
    /// The volumes and shares that hold `disks`.
    pub(crate) locations: Vec<Location>,
    /// Those that it uses without waiting for them, as a delete does, and
    /// without keeping others waiting.
    pub(crate) beside: Vec<Location>,
}

/// A volume that a copy reads or writes, and how fast it is.
pub(crate) type CopyEnd = (Location, VolumeClass);

/// A transfer without a beat for this long stands still, the window's limit
/// for slow work, and the roots of its locations are opened.
pub(crate) const STILL: Duration = Duration::from_secs(3);

/// A transfer that stands still this long keeps no device that answers, also
/// when every root opened: a bad sector, or a root that Windows answers from
/// its cache, can hide which location hangs. Until then a transfer whose
/// roots all opened keeps its turn, because a USB stick that writes its cache
/// stalls for seconds and a second copy to it would only slow both.
pub(crate) const STUCK: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TransferId {
    pub(crate) operation: OperationId,
    pub(crate) index: usize,
}

impl Plan {
    pub(crate) fn new(mut disks: Vec<Disk>) -> Self {
        disks.sort_unstable();
        disks.dedup();
        Self {
            disks,
            ..Self::default()
        }
    }

    pub(crate) fn of(locations: Vec<Location>) -> Self {
        let disks = locations
            .iter()
            .flat_map(|location| location.disks.iter().cloned())
            .collect();
        Self {
            locations,
            ..Self::new(disks)
        }
    }

    pub(crate) fn beside(locations: Vec<Location>) -> Self {
        Self {
            beside: locations,
            ..Self::default()
        }
    }

    /// The plan of a copy to `target` from the volume `source`, or within
    /// `target` without one. An SSD that copies with a slower drive is not
    /// held: the slower one sets the speed, so the SSD has room for others.
    pub(crate) fn copy(target: CopyEnd, source: Option<CopyEnd>) -> Self {
        let Some(source) = source else {
            let access = Access::Both;
            return Self::of(vec![Location { access, ..target.0 }]);
        };
        let slower = target.1.max(source.1);
        let (mut held, mut beside) = (Vec::new(), Vec::new());
        for ((location, class), access) in [(source, Access::Read), (target, Access::Write)] {
            let list = if class == VolumeClass::Ssd && slower > class {
                &mut beside
            } else {
                &mut held
            };
            list.push(Location { access, ..location });
        }
        Self {
            beside,
            ..Self::of(held)
        }
    }

    /// Every location that it uses.
    pub(crate) fn uses(&self) -> impl Iterator<Item = &Location> {
        self.locations.iter().chain(&self.beside)
    }

    /// Notices when any location that it uses goes away. One that is not held
    /// counts too, because a source that is gone looks like deleted files.
    pub(crate) fn reach(&self) -> Reach {
        Reach::new(self.uses().cloned().collect())
    }

    /// What a transfer keeps that has stood `still` that long, when `opened`
    /// says of each location that it [uses](Plan::uses) whether its root
    /// opened: the locations that do not answer, so that later work there
    /// waits instead of hanging too. `None` while it keeps its turn.
    pub(crate) fn kept(&self, still: Duration, opened: &[bool]) -> Option<Plan> {
        let silent: Vec<Location> = (self.uses().zip(opened))
            .filter(|&(_, &opened)| !opened)
            .map(|(location, _)| location.clone())
            .collect();
        (!silent.is_empty() || still >= STUCK).then(|| Plan::of(silent))
    }

    /// Whether both hold one disk, so that only one of them can run.
    pub(crate) fn shares_disk(&self, other: &Plan) -> bool {
        self.disks.iter().any(|disk| other.disks.contains(disk))
    }
}

/// The files that an operation uses, with everything below them. Folded,
/// because the operation can write a name in another case than the disk has.
#[derive(Debug, Default)]
pub(crate) struct Paths {
    read: PathTrie,
    changed: PathTrie,
}

impl Paths {
    pub(crate) fn read(&mut self, path: &Identity) {
        self.read.insert(&Identity::new(fold(path.units())));
    }

    pub(crate) fn change(&mut self, path: &Identity) {
        self.changed.insert(&Identity::new(fold(path.units())));
    }

    /// What a copy, or a move when it is `moving`, of the entry `from` uses.
    /// It writes `name` in the folder `into`. Without a `name` the entry gets
    /// a number that only the run decides, so all of the folder counts.
    pub(crate) fn transfer(
        &mut self,
        from: &Identity,
        moving: bool,
        into: &Identity,
        name: Option<&[u16]>,
    ) {
        if moving {
            self.change(from);
        } else {
            self.read(from);
        }
        match name {
            Some(name) => self.change(&into.child(name)),
            None => self.change(into),
        }
    }

    /// Whether one of the two changes files that the other uses. The later
    /// one then waits: a copy that reads a folder which another still fills
    /// or empties would end complete with files missing.
    pub(crate) fn meet(&self, other: &Paths) -> bool {
        self.changed.meets(&other.changed)
            || self.changed.meets(&other.read)
            || self.read.meets(&other.changed)
    }
}

/// What a transfer that has its devices is to a retry that needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    /// It makes room.
    Yields,
    /// It goes first too, because it is a retry that works.
    First,
    /// The retry waits for it: it does not answer, or it is a retry that the
    /// person paused and that is not quiet yet.
    Stays,
}

/// Who has which disk, where one transfer runs at a time. It takes the
/// transfers in this order: those that run, the retries that wait, by the
/// order of the presses, and then every other one that waits, in the run
/// order.
///
/// A retry goes first on its disks, as Run first does. One that cannot start,
/// because it waits for an earlier retry or for a disk that does not answer,
/// holds up nothing.
#[derive(Default)]
pub(crate) struct Grants<'a> {
    /// On each disk those that run, those that keep it while they wait, and
    /// the retries that start as soon as the others made room.
    holders: HashMap<&'a Disk, Vec<(TransferId, Stand)>>,
}

impl<'a> Grants<'a> {
    /// `id` has the disks of `plan`.
    pub(crate) fn run(&mut self, id: TransferId, plan: &'a Plan, stand: Stand) {
        for disk in &plan.disks {
            self.holders.entry(disk).or_default().push((id, stand));
        }
    }

    fn on(&self, disk: &Disk) -> &[(TransferId, Stand)] {
        self.holders
            .get(disk)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The operations with a transfer on the disks of `plan` whose stand
    /// `counts`, each once.
    fn sharing(&self, plan: &Plan, counts: impl Fn(Stand) -> bool) -> Vec<OperationId> {
        let mut sharing = Vec::new();
        for disk in &plan.disks {
            for &(id, stand) in self.on(disk) {
                if counts(stand) && !sharing.contains(&id.operation) {
                    sharing.push(id.operation);
                }
            }
        }
        sharing
    }

    /// What the retry `id` waits for; empty when it can run now.
    pub(crate) fn retry(&mut self, id: TransferId, plan: &'a Plan) -> Vec<OperationId> {
        let fixed = self.sharing(plan, |stand| stand != Stand::Yields);
        if !fixed.is_empty() {
            return fixed;
        }
        let on = self.sharing(plan, |_| true);
        self.run(id, plan, Stand::First);
        on
    }

    /// What `id`, which is no retry, waits for; empty when it can run now.
    /// One that `keeps` its disks has all of them from the ones after it
    /// while it waits.
    pub(crate) fn copy(&mut self, id: TransferId, plan: &'a Plan, keeps: bool) -> Vec<OperationId> {
        let on = self.sharing(plan, |_| true);
        if on.is_empty() || keeps {
            self.run(id, plan, Stand::Yields);
        }
        on
    }

    /// Whether every transfer on the disks of `plan` makes room when asked.
    pub(crate) fn yields(&self, plan: &Plan) -> bool {
        (self.sharing(plan, |stand| stand != Stand::Yields)).is_empty()
    }

    /// Whether a retry goes first on a disk of `plan`.
    pub(crate) fn displaces(&self, plan: &Plan) -> bool {
        !(self.sharing(plan, |stand| stand == Stand::First)).is_empty()
    }

    /// Whether a copy that needs `disk` and comes after all others waits for
    /// `operation`.
    pub(crate) fn blocks(&self, operation: OperationId, disk: &Disk) -> bool {
        (self.on(disk).iter()).any(|(id, _)| id.operation == operation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each of `waiting` waits for, in the run order.
    fn waits(
        running: &[(TransferId, &Plan)],
        waiting: &[(TransferId, &Plan)],
    ) -> Vec<Vec<OperationId>> {
        let mut grants = Grants::default();
        for &(id, plan) in running {
            grants.run(id, plan, Stand::Yields);
        }
        (waiting.iter())
            .map(|&(id, plan)| grants.copy(id, plan, false))
            .collect()
    }

    fn id(operation: u64) -> TransferId {
        TransferId {
            operation: OperationId(operation),
            index: 0,
        }
    }

    fn on(disks: &[u32]) -> Plan {
        Plan::new(disks.iter().copied().map(Disk::Number).collect())
    }

    fn location(name: &str, disk: u32) -> Location {
        Location {
            root: Vec::new(),
            disks: vec![Disk::Number(disk)],
            name: name.into(),
            access: Access::Both,
        }
    }

    /// Which drives a copy holds, for each pair of drive kinds. When it holds
    /// the SSD beside a slower drive, a copy to a USB stick blocks the SSD for
    /// hours, and when it does not hold the slower one, two copies share a
    /// hard disk and seek between their files.
    #[test]
    fn a_copy_holds_the_slower_drive_and_an_ssd_only_beside_an_ssd() {
        use crate::volumes::VolumeClass::{HardDisk, Share, Ssd, Unknown, Usb};

        let held = |source, target| {
            let plan = Plan::copy(
                (location("T:", 1), target),
                Some((location("S:", 2), source)),
            );
            assert_eq!(plan.uses().count(), 2);
            [2, 1].map(|disk| plan.disks.contains(&Disk::Number(disk)))
        };
        for (source, target, expected) in [
            (Ssd, Ssd, [true, true]),
            (Ssd, Usb, [false, true]),
            (Ssd, HardDisk, [false, true]),
            (Ssd, Unknown, [false, true]),
            (Ssd, Share, [false, true]),
            (Usb, Usb, [true, true]),
            (Usb, HardDisk, [true, true]),
            (Usb, Share, [true, true]),
            (HardDisk, HardDisk, [true, true]),
            (HardDisk, Share, [true, true]),
            (Share, Share, [true, true]),
        ] {
            assert_eq!(held(source, target), expected, "{source:?} to {target:?}");
            let [read, written] = expected;
            assert_eq!(
                held(target, source),
                [written, read],
                "{target:?} to {source:?}"
            );
        }
        let within = Plan::copy((location("C:", 1), Ssd), None);
        assert_eq!(within.disks, [Disk::Number(1)]);
    }

    /// A copy from a share that hangs must free the local disk, or every
    /// other copy there waits for the share, and must keep the share, or the
    /// next copy from it hangs as well. A stall while every root answers
    /// frees nothing until it lasts, or two copies to one USB stick take
    /// turns in the middle of their files.
    #[test]
    fn a_still_transfer_keeps_only_what_does_not_answer() {
        let plan = Plan::of(vec![location(r"\\nas\media", 1), location("C:", 2)]);
        let kept = |still, opened: [bool; 2]| plan.kept(still, &opened).map(|kept| kept.disks);
        assert_eq!(kept(STILL, [false, true]), Some(vec![Disk::Number(1)]));
        assert_eq!(kept(STILL, [true, true]), None);
        assert_eq!(kept(STUCK, [true, true]), Some(Vec::new()));
    }

    #[test]
    fn waiting_copies_do_not_reserve_their_devices() {
        let running = on(&[1, 2]);
        let blocked = on(&[1, 3]);
        let independent = on(&[3, 4]);
        assert_eq!(
            waits(
                &[(id(1), &running)],
                &[(id(2), &blocked), (id(3), &independent)],
            ),
            vec![vec![OperationId(1)], Vec::new()],
        );
    }

    /// A copy whose two disks are held by two operations waits for both, so
    /// naming one would make the person cancel or wait for it in vain.
    #[test]
    fn a_copy_that_needs_two_held_disks_waits_for_both_holders() {
        let (first, second) = (on(&[1]), on(&[2]));
        let both = on(&[1, 2]);
        assert_eq!(
            waits(&[(id(1), &first), (id(2), &second)], &[(id(3), &both)],),
            vec![vec![OperationId(1), OperationId(2)]],
        );
    }
}
