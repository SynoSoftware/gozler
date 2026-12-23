//! Physical-device admission and explicit ordering. Ready work gets every
//! device together or none; waiting work reserves nothing.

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
            locations: Vec::new(),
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

pub(crate) fn waits<'a>(
    running: &[(TransferId, &'a Plan)],
    waiting: &[(TransferId, &'a Plan)],
    limit: TransferLimit,
) -> Vec<Option<(TransferId, Wait)>> {
    let mut use_of: HashMap<&'a Disk, (u32, TransferId)> = HashMap::new();
    for &(id, plan) in running {
        reserve(&mut use_of, id, plan);
    }
    waiting
        .iter()
        .map(|&(id, plan)| {
            let blocker = plan.disks.iter().find_map(|disk| {
                use_of.get(disk).and_then(|&(count, owner)| {
                    (count >= limit.get()).then_some((owner, Wait::Disk))
                })
            });
            if blocker.is_none() {
                reserve(&mut use_of, id, plan);
            }
            blocker
        })
        .collect()
}

fn reserve<'a>(use_of: &mut HashMap<&'a Disk, (u32, TransferId)>, id: TransferId, plan: &'a Plan) {
    for disk in &plan.disks {
        let (count, _) = use_of.entry(disk).or_insert((0, id));
        *count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            vec![Some((id(1), Wait::Disk)), None],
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
            vec![None, Some((id(1), Wait::Disk)), None],
        );
    }
}
