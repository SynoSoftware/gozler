//! Queue-wide work counters. Finished contributions stay until the next queue
//! starts; retained reports never enter a fresh denominator.

use super::{Bar, Gap, Measure, is_transfer, measure_of, moves_bytes};
use gozler_fileops::{End, Operation, OperationId, Request, State};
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
}

impl Batch {
    pub(crate) fn record(&mut self, snapshot: &[Operation]) {
        let transfers: Vec<_> = snapshot
            .iter()
            .filter(|op| is_transfer(&op.request))
            .collect();
        let new: HashSet<_> = transfers
            .iter()
            .filter(|op| !self.seen.contains(&op.id) && !matches!(op.state, State::Interrupted))
            .map(|op| op.id)
            .collect();
        if !self.active && !new.is_empty() {
            self.work.clear();
            self.skipped.clear();
        }
        self.active = transfers
            .iter()
            .any(|op| !matches!(op.state, State::Ended(_) | State::Interrupted));
        self.waits = None;
        let mut moves = false;
        for op in &transfers {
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
        for op in &transfers {
            if !self.work.contains_key(&op.id) && !new.contains(&op.id) {
                continue;
            }
            match &op.state {
                State::Interrupted => {}
                State::Ended(outcome) => {
                    let work = self.work.entry(op.id).or_insert(None);
                    if work.is_none() {
                        let bytes = outcome.bytes > 0
                            && !matches!(*op.request, Request::Synchronize { .. });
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
                    self.work.insert(
                        op.id,
                        measure_of(running).map(|measure| Contribution {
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
                        let bytes =
                            total.bytes > 0 && !matches!(*op.request, Request::Synchronize { .. });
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
        self.seen = transfers
            .iter()
            .filter(|op| !matches!(op.state, State::Interrupted))
            .map(|op| op.id)
            .collect();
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
