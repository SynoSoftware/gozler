//! Work counters over every operation of one kind: one [`Batch`] counts the
//! queue's transfers, another the deletes. Finished contributions stay until
//! the next queue starts; what ended before it never enters a fresh
//! denominator.

use super::{Bar, Gap, Measure, is_delete, is_transfer, most, moves_bytes, reached};
use gozler_fileops::{End, Operation, OperationId, Request, State, Total};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Bytes,
    Items,
}

impl Unit {
    /// The unit that measures work of `total` for `request`. A synchronization
    /// and a delete are measured by their items.
    fn of(request: &Request, total: Total) -> Unit {
        match request {
            Request::Synchronize { .. } | Request::Delete { .. } => Unit::Items,
            _ if total.bytes == 0 => Unit::Items,
            _ => Unit::Bytes,
        }
    }
}

/// What one operation is of the whole.
#[derive(Clone, Copy, Debug)]
struct Contribution {
    unit: Unit,
    done: Total,
    total: Total,
    ended: bool,
}

impl Contribution {
    fn measure(&self) -> Measure {
        let [done, total] = [self.done, self.total].map(|all| match self.unit {
            Unit::Bytes => all.bytes,
            Unit::Items => all.items,
        });
        Measure { done, total }
    }
}

/// What is known of all the work together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Known {
    /// Also by operations without a total.
    pub(crate) done: Total,
    /// `None` while some of it is not known.
    pub(crate) total: Option<Total>,
    /// How many operations have no total.
    pub(crate) unknown: u64,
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
    /// What each operation without a total has done. After Continue it counts
    /// from nothing again, so the most that it reached stays.
    loose: HashMap<OperationId, Total>,
}

/// Whether the queue still has work with `operation`.
fn is_live(operation: &Operation) -> bool {
    !matches!(operation.state, State::Ended(_) | State::Interrupted)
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
        let new: HashSet<_> = counted
            .iter()
            .filter(|op| !self.seen.contains(&op.id) && !matches!(op.state, State::Interrupted))
            .map(|op| op.id)
            .collect();
        if !self.active && !new.is_empty() {
            self.work.clear();
            self.loose.clear();
            self.skipped.clear();
        }
        self.active = counted.iter().any(|op| is_live(op));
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
            // Continue goes on with a cancelled one that was counted before.
            if !self.work.contains_key(&op.id) && !new.contains(&op.id) && !is_live(op) {
                continue;
            }
            match &op.state {
                State::Interrupted => {}
                State::Ended(outcome) => {
                    let came_to = Total {
                        items: outcome.items,
                        bytes: outcome.bytes,
                    };
                    // The outcome leaves out the bytes of what it passed.
                    let reached =
                        (self.loose.remove(&op.id)).map_or(came_to, |loose| most(came_to, loose));
                    let work = self.work.entry(op.id).or_insert(None);
                    let Contribution {
                        done, total, ended, ..
                    } = work.get_or_insert(Contribution {
                        unit: Unit::of(&op.request, reached),
                        done: reached,
                        total: reached,
                        ended: false,
                    });
                    *ended = true;
                    match outcome.end {
                        End::Complete => *done = *total,
                        End::Cancelled => *total = *done,
                        // What it left is not done, and Retry can still do
                        // it, so it stays in the total.
                        End::DiskFull(_) | End::Refused(_) => {
                            done.items = done.items.max(reached.items).min(total.items);
                            done.bytes = done.bytes.max(reached.bytes).min(total.bytes);
                        }
                    }
                }
                State::Running(running) => {
                    let (done, total) = reached(running);
                    if total.is_none() {
                        let loose = self.loose.entry(op.id).or_default();
                        *loose = most(*loose, done);
                    }
                    self.work.insert(
                        op.id,
                        total.map(|total| Contribution {
                            unit: if moves_bytes(running) {
                                Unit::Bytes
                            } else {
                                Unit::Items
                            },
                            done,
                            total,
                            ended: false,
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
                    // What Cancel closed says nothing of the whole that Continue
                    // goes on with.
                    if let Some(ended) = contribution.take_if(|one| one.ended) {
                        self.loose.insert(op.id, ended.done);
                    }
                    if let Some(total) = total {
                        // An entry that a move only renames has no bytes in
                        // the total, so this unit is that of the run.
                        contribution.get_or_insert(Contribution {
                            unit: Unit::of(&op.request, total),
                            done: Total::default(),
                            total,
                            ended: false,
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

    /// What is left to do and whether that is bytes, without the operations
    /// that wait for a location; `None` as for [`Self::amount`].
    pub(crate) fn left(&self) -> Option<(u64, bool)> {
        let (all, is_bytes) = self.amount()?;
        let left = |measure: Measure| measure.total.saturating_sub(measure.done);
        let waits: u64 = (self.work.iter())
            .filter(|(id, _)| self.skipped.get(id) == Some(&true))
            .filter_map(|(_, work)| Some(left(work.as_ref()?.measure())))
            .sum();
        Some((left(all).saturating_sub(waits), is_bytes))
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

    pub(crate) fn has(&self, id: OperationId) -> bool {
        self.work.contains_key(&id)
    }

    pub(crate) fn known(&self) -> Known {
        let add = |all: Total, more: Total| Total {
            items: all.items.saturating_add(more.items),
            bytes: all.bytes.saturating_add(more.bytes),
        };
        let (mut done, mut total) = (Total::default(), Total::default());
        for (id, work) in &self.work {
            if let Some(work) = work {
                done = add(done, work.done);
                total = add(total, work.total);
            } else if let Some(&loose) = self.loose.get(id) {
                done = add(done, loose);
            }
        }
        let unknown = self.work.values().filter(|work| work.is_none()).count();
        Known {
            done,
            total: (unknown == 0).then_some(total),
            unknown: unknown as u64,
        }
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
            let measure = contribution.measure();
            if measure.total == 0 {
                continue;
            }
            if unit.is_some_and(|unit| unit != contribution.unit) {
                return None;
            }
            unit = Some(contribution.unit);
            result.done = result.done.saturating_add(measure.done);
            result.total = result.total.saturating_add(measure.total);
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
            let Some(measure) = contribution.as_ref().map(Contribution::measure) else {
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
