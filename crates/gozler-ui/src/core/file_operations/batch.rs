//! Work counters over every operation of one kind: one [`Batch`] counts the
//! queue's transfers, another the deletes. Finished contributions stay until
//! the next queue starts; retained reports never enter a fresh denominator.

use super::{Bar, Gap, Measure, is_delete, is_transfer, measure_of, moves_bytes};
use gozler_fileops::{End, Operation, OperationId, Request, State, Total};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Bytes,
    Items,
}

#[derive(Clone, Copy, Debug)]
struct Contribution {
    unit: Unit,
    measure: Measure,
}

#[derive(Debug, Default)]
pub(crate) struct Batch {
    work: HashMap<OperationId, Option<Contribution>>,
    seen: HashSet<OperationId>,
    active: bool,
    /// Each operation that the queue skipped because its location did not
    /// answer, and whether it still waits. One that goes on keeps its place
    /// in the bar, so the bar does not jump.
    skipped: BTreeMap<OperationId, bool>,
    /// The first operation that waits, and the location it waits for.
    waits: Option<(Arc<Request>, PathBuf)>,
    /// An operation waits for its location, and no other can run.
    stalled: bool,
    /// What running operations without a total have done.
    loose: Total,
    ended: BTreeMap<OperationId, Ended>,
}

/// What one operation of the batch came to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ended {
    pub(crate) kind: Kind,
    pub(crate) bytes: u64,
    pub(crate) cancelled: bool,
    /// It listed files once. Clear takes them off its list, so an empty list
    /// does not say that nothing failed.
    pub(crate) has_listed: bool,
}

/// What the head of the page counts apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Copy,
    Move,
    Delete,
    Other,
    /// It ran again what an operation left, and is none of its own.
    Retry,
}

impl Kind {
    fn of(operation: &Operation) -> Kind {
        match &*operation.request {
            _ if !operation.retries.is_empty() => Kind::Retry,
            Request::Copy { .. } => Kind::Copy,
            Request::Move { .. } => Kind::Move,
            Request::Delete { .. } => Kind::Delete,
            Request::Rename { .. } | Request::Synchronize { .. } | Request::NewFolder { .. } => {
                Kind::Other
            }
        }
    }
}

/// Whether the bytes of an operation for `request` measure it. A
/// synchronization and a delete are measured by their items.
fn counts_bytes(request: &Request) -> bool {
    !matches!(
        request,
        Request::Synchronize { .. } | Request::Delete { .. }
    )
}

impl Batch {
    /// Counts the transfers of `snapshot`.
    pub(crate) fn record(&mut self, snapshot: &[Operation]) {
        let transfers = snapshot.iter().filter(|op| is_transfer(&op.request));
        self.follow(transfers.collect());
    }

    /// Counts the deletes of `snapshot`, in the batch that counts only them.
    pub(crate) fn record_deletes(&mut self, snapshot: &[Operation]) {
        let deletes = snapshot.iter().filter(|op| is_delete(&op.request));
        self.follow(deletes.collect());
    }

    fn follow(&mut self, mut counted: Vec<&Operation>) {
        // What an earlier queue left did not end in this one. A retry of it
        // did, and one that was seen here can become `restored` later.
        counted.retain(|op| {
            !op.restored
                || !op.retries.is_empty()
                || !matches!(op.state, State::Ended(_))
                || self.seen.contains(&op.id)
        });
        self.loose = Total::default();
        let new: HashSet<_> = counted
            .iter()
            .filter(|op| !self.seen.contains(&op.id) && !matches!(op.state, State::Interrupted))
            .map(|op| op.id)
            .collect();
        if !self.active && !new.is_empty() {
            self.work.clear();
            self.skipped.clear();
            // A retry finishes what the last queue left, so its result goes on.
            let mut started = counted.iter().filter(|op| new.contains(&op.id));
            if !started.all(|op| Kind::of(op) == Kind::Retry) {
                self.ended.clear();
            }
        }
        self.active = counted
            .iter()
            .any(|op| !matches!(op.state, State::Ended(_) | State::Interrupted));
        self.waits = None;
        let mut moves = false;
        for op in &counted {
            let waiting_for = match &op.state {
                State::Running(running) => running.waiting_for.as_ref(),
                _ => None,
            };
            if let Some(location) = waiting_for {
                self.skipped.insert(op.id, true);
                if self.waits.is_none() {
                    self.waits = Some((Arc::clone(&op.request), location.clone()));
                }
            } else if let Some(waits) = self.skipped.get_mut(&op.id) {
                *waits = false;
            }
            moves |= match &op.state {
                State::Running(running) => running.is_active(),
                State::Preparing | State::Prepared(_) => true,
                _ => false,
            };
        }
        self.stalled = self.waits.is_some() && !moves;
        for op in &counted {
            if let (State::Ended(outcome), Some(ended)) = (&op.state, self.ended.get_mut(&op.id)) {
                ended.bytes = outcome.bytes;
            }
            if !self.work.contains_key(&op.id) && !new.contains(&op.id) {
                continue;
            }
            match &op.state {
                State::Interrupted => {}
                State::Ended(outcome) => {
                    let has_listed = !outcome.listed.is_empty()
                        || (self.ended.get(&op.id)).is_some_and(|before| before.has_listed);
                    self.ended.insert(
                        op.id,
                        Ended {
                            kind: Kind::of(op),
                            bytes: outcome.bytes,
                            cancelled: outcome.end == End::Cancelled,
                            has_listed,
                        },
                    );
                    let work = self.work.entry(op.id).or_insert(None);
                    if work.is_none() {
                        let bytes = outcome.bytes > 0 && counts_bytes(&op.request);
                        let done = if bytes { outcome.bytes } else { outcome.items };
                        *work = Some(Contribution {
                            unit: if bytes { Unit::Bytes } else { Unit::Items },
                            measure: Measure { done, total: done },
                        });
                    }
                    if let Some(Contribution { unit, measure }) = work {
                        match outcome.end {
                            End::Complete => measure.done = measure.total,
                            End::Cancelled => measure.total = measure.done,
                            // What it left is not done, and Retry can still
                            // do it, so it stays in the total.
                            End::DiskFull(_) | End::Refused(_) => {
                                let reached = match unit {
                                    Unit::Bytes => outcome.bytes,
                                    Unit::Items => outcome.items,
                                };
                                measure.done = measure.done.max(reached).min(measure.total);
                            }
                        }
                    }
                }
                State::Running(running) => {
                    let measure = measure_of(running);
                    if measure.is_none() {
                        self.loose.items += running.items;
                        self.loose.bytes += running.bytes + running.passed;
                    }
                    self.work.insert(
                        op.id,
                        measure.map(|measure| Contribution {
                            unit: if moves_bytes(running) {
                                Unit::Bytes
                            } else {
                                Unit::Items
                            },
                            measure,
                        }),
                    );
                }
                State::Preparing
                | State::Prepared(_)
                | State::Compared(_)
                | State::Waiting { .. } => {
                    let total = match &op.state {
                        State::Prepared(p) => p.total,
                        State::Waiting { total, .. } => *total,
                        _ => None,
                    };
                    let contribution = self.work.entry(op.id).or_insert(None);
                    if let Some(total) = total {
                        // An entry that a move only renames has no bytes in
                        // the total, so these units are those of the run.
                        let bytes = total.bytes > 0 && counts_bytes(&op.request);
                        contribution.get_or_insert(Contribution {
                            unit: if bytes { Unit::Bytes } else { Unit::Items },
                            measure: Measure {
                                done: 0,
                                total: if bytes { total.bytes } else { total.items },
                            },
                        });
                    }
                }
            }
        }
        self.seen = counted
            .iter()
            .filter(|op| !matches!(op.state, State::Interrupted))
            .map(|op| op.id)
            .collect();
    }

    /// What the operations that ended came to, until the next queue starts.
    /// `record` has each retry as an operation of its own.
    pub(crate) fn ended(&self) -> impl Iterator<Item = Ended> + '_ {
        self.ended.values().copied()
    }

    /// Whether [`Self::ended`] has the operation `id`.
    pub(crate) fn has_ended(&self, id: OperationId) -> bool {
        self.ended.contains_key(&id)
    }

    /// What is left to do and whether that is bytes, without the operations
    /// that wait for a location; `None` as for [`Self::amount`].
    pub(crate) fn left(&self) -> Option<(u64, bool)> {
        let (all, is_bytes) = self.amount()?;
        let left = |measure: Measure| measure.total.saturating_sub(measure.done);
        let waits: u64 = (self.work.iter())
            .filter(|(id, _)| self.skipped.get(id) == Some(&true))
            .filter_map(|(_, work)| Some(left(work.as_ref()?.measure)))
            .sum();
        Some((left(all).saturating_sub(waits), is_bytes))
    }

    /// Whether the bar counts the operation or the retry `id`.
    pub(crate) fn has(&self, id: OperationId) -> bool {
        self.work.contains_key(&id)
    }

    /// How many operations the bar counts.
    pub(crate) fn count(&self) -> usize {
        self.work.len()
    }

    /// What is done of everything that the bar counts, and whether that is
    /// bytes; `None` while a part of it is unknown or nothing is counted.
    pub(crate) fn amount(&self) -> Option<(Measure, bool)> {
        let (measure, unit) = self.sum()?;
        (measure.total > 0).then_some((measure, unit == Some(Unit::Bytes)))
    }

    /// What is done of the work, while some of it still goes on and all of
    /// it is known.
    pub(crate) fn share(&self) -> Option<Measure> {
        let (measure, _) = self.amount().filter(|_| self.active)?;
        Some(measure)
    }

    /// The items and the bytes done so far, also by operations without a total,
    /// and how many totals are not known. Each operation with a total counts in
    /// the one unit that measures it.
    pub(crate) fn known(&self) -> (Total, u64) {
        let of = |unit: Unit| -> u64 {
            (self.work.values().flatten())
                .filter(|work| work.unit == unit)
                .map(|work| work.measure.done)
                .sum()
        };
        let unknown = self.work.values().filter(|work| work.is_none()).count();
        let done = Total {
            items: self.loose.items + of(Unit::Items),
            bytes: self.loose.bytes + of(Unit::Bytes),
        };
        (done, unknown as u64)
    }

    pub(crate) fn bar(&self) -> Bar {
        if !self.active && !self.work.is_empty() {
            return Bar::Measured(Measure { done: 1, total: 1 });
        }
        match self.sum() {
            None => Bar::Moving,
            Some((all, _)) if all.total > 0 => Bar::Measured(all),
            Some(_) if self.active => Bar::Moving,
            Some(_) => Bar::Measured(Measure { done: 1, total: 1 }),
        }
    }

    /// `None` when a size is unknown or the units differ.
    fn sum(&self) -> Option<(Measure, Option<Unit>)> {
        let mut result = Measure { done: 0, total: 0 };
        let mut unit = None;
        for (id, contribution) in &self.work {
            let Some(contribution) = contribution else {
                // The bar still measures the others while this one waits.
                if self.skipped.get(id) == Some(&true) {
                    continue;
                }
                return None;
            };
            if contribution.measure.total == 0 {
                continue;
            }
            if unit.is_some_and(|unit| unit != contribution.unit) {
                return None;
            }
            unit = Some(contribution.unit);
            result.done = result.done.saturating_add(contribution.measure.done);
            result.total = result.total.saturating_add(contribution.measure.total);
        }
        Some((result, unit))
    }

    /// The operation that waits for a location, and the location.
    pub(crate) fn waits(&self) -> Option<(&Request, &Path)> {
        let (request, location) = self.waits.as_ref()?;
        Some((&**request, location.as_path()))
    }

    /// The skipped operations' piece of the bar, which follows the queue:
    /// what was done up to them, what they still have to do, then what the
    /// operations after them did.
    pub(crate) fn gap(&self) -> Option<Gap> {
        /// The least length of the piece that waits, so it stays visible,
        /// and its length while the size is unknown, because no folder is
        /// read to find it.
        const SHORT: u64 = 50;
        if !self.active {
            return None;
        }
        let bar = self.bar();
        if self.stalled {
            return Some(Gap::rest(bar));
        }
        let first = *self.skipped.keys().next()?;
        let Bar::Measured(all) = bar else {
            return self.waits.is_some().then_some(Gap {
                start: 0,
                stuck: SHORT,
                end: SHORT,
                done: SHORT,
            });
        };
        let (mut before, mut waits, mut resumed) = (0, 0, 0);
        for (id, contribution) in &self.work {
            let Some(Contribution { measure, .. }) = contribution else {
                continue;
            };
            let skipped = self.skipped.get(id);
            if *id < first || skipped.is_some() {
                before += measure.done;
            }
            let left = measure.total.saturating_sub(measure.done);
            match skipped {
                Some(true) => waits += left,
                Some(false) => resumed += left,
                None => {}
            }
        }
        let others = all.total.saturating_sub(waits);
        if self.waits.is_some() {
            waits = waits.max(others.saturating_mul(SHORT) / (Gap::WHOLE - SHORT));
        }
        let whole = others.saturating_add(waits);
        let at = |place| {
            Measure {
                done: place,
                total: whole,
            }
            .share()
        };
        Some(Gap {
            start: at(before),
            stuck: at(before + waits),
            end: at(before + waits + resumed),
            done: at(waits + resumed + all.done),
        })
        .filter(|gap| gap.end > gap.start)
    }
}
