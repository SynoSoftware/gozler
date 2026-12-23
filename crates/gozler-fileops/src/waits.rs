//! Physical-device admission and explicit ordering. Ready work gets every
//! device together or none. Waiting work reserves nothing, except while a
//! retry goes first: a retry of a few files then costs no copy its turn.

use std::collections::HashMap;
use std::time::Duration;

use crate::location::Location;
use crate::operation::{OperationId, Wait};
use crate::settings::TransferLimit;
use crate::volumes::Disk;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) disks: Vec<Disk>,
    /// The volumes and shares that hold `disks`.
    pub(crate) locations: Vec<Location>,
    /// Those that it uses without waiting for them, as a delete does.
    pub(crate) beside: Vec<Location>,
}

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

    /// Every location that it uses.
    pub(crate) fn uses(&self) -> impl Iterator<Item = &Location> {
        self.locations.iter().chain(&self.beside)
    }

    /// What a transfer keeps that has stood `still` that long, when
    /// `opened` says of each location whether its root opened: the locations
    /// that do not answer, so that later work there waits instead of hanging
    /// too. `None` while it keeps its turn.
    pub(crate) fn kept(&self, still: Duration, opened: &[bool]) -> Option<Plan> {
        let silent: Vec<Location> = (self.locations.iter().zip(opened))
            .filter(|&(_, &opened)| !opened)
            .map(|(location, _)| location.clone())
            .collect();
        (!silent.is_empty() || still >= STUCK).then(|| Plan::of(silent))
    }
}

pub(crate) fn wait(later: &Plan, earlier: &Plan) -> Option<Wait> {
    later
        .disks
        .iter()
        .any(|disk| earlier.disks.contains(disk))
        .then_some(Wait::Disk)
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

/// The transfers on each disk.
#[derive(Default)]
struct Holders<'a>(HashMap<&'a Disk, Vec<TransferId>>);

impl<'a> Holders<'a> {
    fn add(&mut self, id: TransferId, plan: &'a Plan) {
        for disk in &plan.disks {
            self.0.entry(disk).or_default().push(id);
        }
    }

    fn on(&self, disk: &Disk) -> &[TransferId] {
        self.0.get(disk).map(Vec::as_slice).unwrap_or_default()
    }

    /// Those on the disks of `plan` that at least `many` are on, each once.
    fn sharing(&self, plan: &Plan, many: usize) -> Vec<TransferId> {
        let mut sharing = Vec::new();
        for disk in &plan.disks {
            let on = self.on(disk);
            if on.len() < many {
                continue;
            }
            for id in on {
                if !sharing.contains(id) {
                    sharing.push(*id);
                }
            }
        }
        sharing
    }
}

/// Who has which disk. It takes the transfers in this order: those that run,
/// the retries that wait, by the order of the presses, and then every other
/// one that waits, in the run order.
///
/// A retry goes first on its disks, as Run first does: no other transfer than
/// a retry shares a disk with it, also when the limit has room for one. One
/// that cannot start, because it waits for an earlier retry or for a disk
/// that does not answer, holds up nothing.
pub(crate) struct Grants<'a> {
    limit: usize,
    /// Those that run, and those that keep their disks while they wait.
    holders: Holders<'a>,
    /// Those of them that make no room for a retry.
    fixed: Holders<'a>,
    /// The retries that run, or that start as soon as the others made room.
    first: Holders<'a>,
}

impl<'a> Grants<'a> {
    pub(crate) fn new(limit: TransferLimit) -> Grants<'a> {
        Grants {
            limit: limit.get() as usize,
            holders: Holders::default(),
            fixed: Holders::default(),
            first: Holders::default(),
        }
    }

    /// `id` has the disks of `plan`.
    pub(crate) fn run(&mut self, id: TransferId, plan: &'a Plan, stand: Stand) {
        self.holders.add(id, plan);
        if stand != Stand::Yields {
            self.fixed.add(id, plan);
        }
        if stand == Stand::First {
            self.first.add(id, plan);
        }
    }

    /// What the retry `id` waits for; empty when it can run now.
    pub(crate) fn retry(&mut self, id: TransferId, plan: &'a Plan) -> Vec<TransferId> {
        let fixed = self.fixed.sharing(plan, self.limit);
        if !fixed.is_empty() {
            return fixed;
        }
        let on = self.holders.sharing(plan, self.limit);
        self.run(id, plan, Stand::First);
        on
    }

    /// What `id`, which is no retry, waits for; empty when it can run now.
    /// One that `returns` had its turn before the retry that it waits for
    /// came, and keeps all its disks from the ones after it until then.
    pub(crate) fn copy(
        &mut self,
        id: TransferId,
        plan: &'a Plan,
        returns: bool,
    ) -> Vec<TransferId> {
        let mut on = self.first.sharing(plan, 1);
        let keeps = returns && !on.is_empty();
        for holder in self.holders.sharing(plan, self.limit) {
            if !on.contains(&holder) {
                on.push(holder);
            }
        }
        if on.is_empty() || keeps {
            self.run(id, plan, Stand::Yields);
        }
        on
    }

    /// Whether a retry goes first on a disk of `plan`.
    pub(crate) fn displaces(&self, plan: &Plan) -> bool {
        !self.first.sharing(plan, 1).is_empty()
    }

    /// Whether a copy that needs `disk` and comes after all others waits for
    /// `operation`.
    pub(crate) fn blocks(&self, operation: OperationId, disk: &Disk) -> bool {
        let among = |ids: &[TransferId]| ids.iter().any(|id| id.operation == operation);
        let on = self.holders.on(disk);
        among(self.first.on(disk)) || (on.len() >= self.limit && among(on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::Access;

    /// What each of `waiting` waits for, in the run order.
    fn waits(
        running: &[(TransferId, &Plan)],
        waiting: &[(TransferId, &Plan)],
        limit: TransferLimit,
    ) -> Vec<Vec<TransferId>> {
        let mut grants = Grants::new(limit);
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

    /// A copy from a share that hangs must free the local disk, or every
    /// other copy there waits for the share, and must keep the share, or the
    /// next copy from it hangs as well. A stall while every root answers
    /// frees nothing until it lasts, or two copies to one USB stick take
    /// turns in the middle of their files.
    #[test]
    fn a_still_transfer_keeps_only_what_does_not_answer() {
        let location = |name: &str, disk| Location {
            root: Vec::new(),
            disks: vec![Disk::Number(disk)],
            name: name.into(),
            access: Access::Both,
        };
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
                TransferLimit::default(),
            ),
            vec![vec![id(1)], Vec::new()],
        );
    }

    /// A copy whose two disks are held by two operations waits for both, so
    /// naming one would make the person cancel or wait for it in vain.
    #[test]
    fn a_copy_that_needs_two_held_disks_waits_for_both_holders() {
        let (first, second) = (on(&[1]), on(&[2]));
        let both = on(&[1, 2]);
        assert_eq!(
            waits(
                &[(id(1), &first), (id(2), &second)],
                &[(id(3), &both)],
                TransferLimit::default(),
            ),
            vec![vec![id(1), id(2)]],
        );
    }

    #[test]
    fn admission_counts_each_device_once_and_grants_all_or_none() {
        let running = on(&[1, 1, 2]);
        let first = on(&[2, 3]);
        let second = on(&[2, 4]);
        let independent = on(&[4, 5]);
        assert_eq!(
            waits(
                &[(id(1), &running)],
                &[(id(2), &first), (id(3), &second), (id(4), &independent),],
                TransferLimit::try_from(2).unwrap(),
            ),
            vec![Vec::new(), vec![id(1), id(2)], Vec::new()],
        );
    }
}
