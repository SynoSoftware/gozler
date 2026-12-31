//! The life of each file operation as the window follows it: which reports
//! remain available, which operation the status bar shows, and when an ended
//! one leaves the queue. The engine owns the operations and their states;
//! the work owner moves the follower through each received snapshot;
//! `app` applies its ordered steps and immutable presentation.

use super::file_operations::retries::LocalDrives;
use super::file_operations::{
    self, Completion, LastEnded, Meter, Speed, StatusOperation, Taskbar, unseen::Failing,
};
use super::panel::PanelFollow;
use super::status_transfer::{Caption, Warning};
use super::text::{Numbers, Strings};
use super::unlock::Words;
use gozler_fileops::{Operation, OperationId, Outcome, Request, State};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

mod following;
pub(crate) use following::{FollowChange, Followed, Following, Keepers, Presentation, Release};

/// Where the files that a copy or a move acts on came from, which hears
/// what became of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// Paste; `cut` when the files were cut, so a move of them tells the
    /// clipboard that they moved.
    Paste { cut: bool },
    /// A drop, whose source keeps its files until the operation ends.
    Drop,
}

/// A call to the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueStep {
    /// The queue's answer comes back through `Model::operation_submitted`.
    Submit { id: OperationId },
    /// No list keeps the ended operation or retry, so its entries are not
    /// taken any more.
    Release(OperationId),
    /// Takes an ended operation out of the queue with everything that it
    /// lists, so it does not come back at the next start.
    Remove(OperationId),
}

/// What an operation's [`Source`] hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceStep {
    /// The pasted operation ended; `moved` only when all cut files moved.
    Pasted { id: OperationId, moved: bool },
    /// The operation ended; `succeeded` when it did all it was asked to.
    Ended { id: OperationId, succeeded: bool },
}

/// A dialog of an operation, which waits for `Message::Deferred` because
/// it runs its own message loop (DESIGN.md: window rule 13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OperationDialog {
    /// Why a new folder was not created.
    Report(OperationId),
}

/// What the window does after a snapshot of the queue
/// ([`super::model::Model::accept_followed`]), in the order of the
/// fields. The sources come last, because a drop's source is another
/// program, and COM can deliver messages while the window waits for it.
#[derive(Debug, PartialEq)]
pub(crate) struct OperationSteps {
    pub(crate) queue: Vec<QueueStep>,
    pub(crate) panels: Vec<PanelFollow>,
    pub(crate) dialogs: Vec<OperationDialog>,
    pub(crate) progress: OperationProgress,
    pub(crate) sources: Vec<SourceStep>,
}

/// What the status bar and the taskbar button show of the operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OperationProgress {
    /// The operation the status bar shows changed, or its counts did.
    pub(crate) status_changed: bool,
    pub(crate) taskbar: Taskbar,
    /// An operation runs, whose counts change without a wake, or one is
    /// still new to the page, which shows it by its age. So the window reads
    /// them twice a second.
    pub(crate) polls: bool,
}

/// What a snapshot changed ([`Operations::accept`]).
#[derive(Debug, PartialEq)]
pub(super) struct Seen {
    pub(super) queue: Vec<QueueStep>,
    pub(super) dialogs: Vec<OperationDialog>,
    pub(super) sources: Vec<SourceStep>,
    /// The operations that ended since the snapshot before, each with its
    /// request, which the lists compare with what they show.
    pub(super) ended: Vec<(OperationId, Arc<Request>)>,
    /// The ends that the person must learn of without a dialog.
    pub(super) failing: Vec<Failing>,
}

/// Where an operation is in its life, as the window follows it.
#[derive(Debug)]
enum Phase {
    /// Nothing waits for the window: the operation prepares, waits, runs or
    /// was interrupted.
    Live,
    Submitting,
    /// Ended, and a list keeps its taken entries.
    Kept,
    /// Ended, and no list keeps it.
    Released,
}

impl Phase {
    fn ended(&self) -> bool {
        matches!(self, Phase::Kept | Phase::Released)
    }
}

/// Every operation in the queue as the window follows it.
#[derive(Debug, Default)]
pub(crate) struct Operations {
    batch: file_operations::batch::Batch,
    /// Counts the deletes, which the page shows beside a delete at work.
    deletes: file_operations::batch::Batch,
    transfer: Option<StatusOperation>,
    phases: HashMap<OperationId, Phase>,
    sources: HashMap<OperationId, Source>,
    reports: HashMap<OperationId, Operation>,
    /// The cancelled operations that ended for the person with nothing to
    /// list. The threads of one can still end with a failure.
    cut_short: HashSet<OperationId>,
    reports_changed: bool,
    meters: HashMap<OperationId, Meter>,
    counts: Counts,
    /// The operation reported last, which the status bar shows after the
    /// queue let it go.
    last_ended: Option<LastEnded>,
    page: file_operations::page::Page,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    queued: u64,
    running: u64,
    interrupted: u64,
    /// The files that running operations could not do so far.
    failed: u64,
}

impl Operations {
    pub(super) fn record(&mut self, snapshot: &[Operation], now: Instant) -> bool {
        let prior_bar = (self.batch.bar(), self.batch.gap());
        let prior_speed = self.transfer.as_ref().and_then(|op| self.speed(op.id()));
        self.batch.record(snapshot);
        self.deletes.record_deletes(snapshot);
        self.page.clock(snapshot, now);
        let mut counts = Counts::default();
        let mut running = HashSet::new();
        for operation in snapshot {
            if let State::Running(progress) = &operation.state {
                running.insert(operation.id);
                counts.failed += progress.failures.len() as u64;
            }
            match &operation.state {
                State::Preparing
                | State::Prepared(_)
                | State::Compared(_)
                | State::Waiting { .. } => counts.queued += 1,
                State::Running(running) if running.is_active() => counts.running += 1,
                State::Interrupted => counts.interrupted += 1,
                _ => {}
            }
        }
        let reports_changed = std::mem::take(&mut self.reports_changed);
        let mut changed = counts != self.counts || reports_changed;
        self.counts = counts;
        self.meters.retain(|id, _| running.contains(id));
        for operation in snapshot {
            if let State::Running(running) = &operation.state {
                let meter = self.meters.entry(operation.id).or_default();
                if !running.is_active() {
                    meter.clear();
                } else {
                    meter.record(now, running);
                }
            }
        }
        let transfer = self.transfer_status(snapshot);
        let speed = transfer.as_ref().and_then(|op| self.speed(op.id()));
        changed |= transfer != self.transfer
            || speed != prior_speed
            || prior_bar != (self.batch.bar(), self.batch.gap());
        self.transfer = transfer;
        changed
    }

    pub(super) fn backlog(
        &self,
        strings: &Strings,
        numbers: &dyn Numbers,
        operation: &StatusOperation,
    ) -> String {
        use super::file_operations::Pending;
        let queued = self.counts.queued.saturating_sub(u64::from(matches!(
            operation,
            StatusOperation::Pending {
                phase: Pending::Preparing | Pending::Asking | Pending::Waiting | Pending::Review,
                ..
            }
        )));
        let active = self.counts.running.saturating_sub(u64::from(
            matches!(operation, StatusOperation::Running { running, .. } if running.is_active()),
        ));
        let counts = [
            ("file_operations.queued", queued),
            ("file_operations.active", active),
        ];
        strings.join_parts(
            (counts.into_iter())
                .filter(|(_, count)| *count > 0)
                .map(|(key, count)| strings.count(key, count, numbers, &[])),
        )
    }

    pub(super) fn speed(&self, id: OperationId) -> Option<Speed> {
        self.meters.get(&id).and_then(Meter::speed)
    }

    /// The queue prepares the operation `id`, whose files came from
    /// `source`.
    pub(super) fn started(&mut self, id: OperationId, source: Source) {
        self.sources.insert(id, source);
    }

    /// Follows `snapshot`, the queue's operations. A prepared operation is
    /// submitted, and an ended one reports what failed, or is reported at
    /// once; each only once. One that ended before the window started only
    /// shows its report.
    pub(super) fn accept(&mut self, snapshot: &[Operation]) -> Seen {
        let present: HashSet<OperationId> = (snapshot.iter())
            .flat_map(|one| {
                [one.id]
                    .into_iter()
                    .chain(one.retries.iter().map(|retry| retry.id))
            })
            .collect();
        self.phases.retain(|id, _| present.contains(id));
        self.cut_short.retain(|id| present.contains(id));
        // An operation that lists files stays in the queue until it is
        // cleared.
        let reports = self.reports.len();
        self.reports.retain(|id, _| present.contains(id));
        self.reports_changed |= self.reports.len() != reports;
        let mut seen = Seen {
            queue: Vec::new(),
            dialogs: Vec::new(),
            sources: Vec::new(),
            ended: Vec::new(),
            failing: Vec::new(),
        };
        for operation in snapshot {
            let id = operation.id;
            let request = &operation.request;
            let phase = self.phases.entry(id).or_insert(Phase::Live);
            // Continue goes on with a cancelled one.
            if phase.ended() && !matches!(operation.state, State::Ended(_)) {
                *phase = Phase::Live;
                self.cut_short.remove(&id);
                self.reports_changed |= self.reports.remove(&id).is_some();
            }
            match &operation.state {
                State::Prepared(_) if matches!(phase, Phase::Live) => {
                    *phase = Phase::Submitting;
                    seen.queue.push(QueueStep::Submit { id });
                }
                State::Ended(_) if operation.restored && !phase.ended() => {
                    *phase = Phase::Released;
                    self.reports.insert(id, operation.clone());
                    self.reports_changed = true;
                }
                State::Ended(outcome) if !phase.ended() => {
                    if outcome.end == gozler_fileops::End::Cancelled
                        && !file_operations::reports(outcome)
                    {
                        self.cut_short.insert(id);
                    }
                    let took = took(request, outcome);
                    *phase = if took { Phase::Kept } else { Phase::Released };
                    self.last_ended = Some((id, Completion::of(request, outcome)));
                    seen.ended.push((id, Arc::clone(request)));
                    if let Some(source) = self.sources.remove(&id) {
                        let succeeded = outcome.succeeded;
                        seen.sources.push(match source {
                            Source::Paste { cut } => SourceStep::Pasted {
                                id,
                                moved: cut && moves(request) && succeeded,
                            },
                            Source::Drop => SourceStep::Ended { id, succeeded },
                        });
                    }
                    if file_operations::reports(outcome) {
                        self.reports.insert(id, operation.clone());
                        self.reports_changed = true;
                        if matches!(**request, Request::NewFolder { .. }) {
                            seen.dialogs.push(OperationDialog::Report(id));
                        } else {
                            (seen.failing).extend(Failing::of(id, request, outcome));
                        }
                    }
                    if !took {
                        seen.queue.push(QueueStep::Release(id));
                    }
                }
                // Clear or a retry took files off the list.
                State::Ended(outcome) => match self.reports.get_mut(&id) {
                    Some(report) => {
                        if !matches!(&report.state,
                            State::Ended(known) if Arc::ptr_eq(known, outcome))
                        {
                            *report = operation.clone();
                            self.reports_changed = true;
                            if outcome.listed.is_empty() {
                                self.reports.remove(&id);
                                // Nothing shows it any more.
                                if !file_operations::stays(request) {
                                    seen.queue.push(QueueStep::Remove(id));
                                }
                            }
                        }
                    }
                    // A cancelled operation ends at the press. What failed in
                    // it arrives when its threads have ended.
                    None if file_operations::reports(outcome) && self.cut_short.remove(&id) => {
                        self.reports.insert(id, operation.clone());
                        self.reports_changed = true;
                        (seen.failing).extend(Failing::of(id, request, outcome));
                    }
                    // Nothing shows it, and no list keeps what it took.
                    None if matches!(phase, Phase::Released)
                        && !file_operations::stays(request)
                        && !self.cut_short.contains(&id) =>
                    {
                        seen.queue.push(QueueStep::Remove(id));
                    }
                    None => {}
                },
                _ => {}
            }
            self.accept_retries(operation, &mut seen);
        }
        seen
    }

    /// Follows the retries of `operation`. The queue keeps one that ended
    /// until it is released, which waits as after a move while a list still
    /// shows what it took.
    fn accept_retries(&mut self, operation: &Operation, seen: &mut Seen) {
        let request = &operation.request;
        for retry in &operation.retries {
            let phase = self.phases.entry(retry.id).or_insert(Phase::Live);
            let State::Ended(outcome) = &retry.state else {
                continue;
            };
            if phase.ended() {
                continue;
            }
            let took = took(request, outcome);
            *phase = if took { Phase::Kept } else { Phase::Released };
            self.last_ended = Some((retry.id, Completion::of(request, outcome)));
            seen.ended.push((retry.id, Arc::clone(request)));
            (seen.failing).extend(Failing::of(operation.id, request, outcome));
            if !took {
                seen.queue.push(QueueStep::Release(retry.id));
            }
        }
    }

    /// The queue answered the submit. It refuses one that Edit gave another
    /// request meanwhile, which is submitted again once it is prepared.
    pub(super) fn submitted(&mut self, id: OperationId) {
        if let Some(phase @ Phase::Submitting) = self.phases.get_mut(&id) {
            *phase = Phase::Live;
        }
    }

    /// The person cleared the report of the operation `id`, or closed its
    /// dialog.
    pub(super) fn reported(&mut self, id: OperationId) -> Option<QueueStep> {
        let shown = self.reports.remove(&id).is_some();
        self.reports_changed |= shown;
        shown.then_some(QueueStep::Remove(id))
    }

    pub(super) fn with_reports(&self, snapshot: &[Operation]) -> Vec<Operation> {
        let present: HashSet<_> = snapshot.iter().map(|operation| operation.id).collect();
        let mut shown: Vec<_> = snapshot
            .iter()
            .filter(|operation| {
                !matches!(operation.state, State::Ended(_))
                    || file_operations::stays(&operation.request) && !operation.removed
                    || self.reports.contains_key(&operation.id)
            })
            .cloned()
            .collect();
        let mut reports: Vec<_> = self
            .reports
            .values()
            .filter(|operation| !present.contains(&operation.id))
            .cloned()
            .collect();
        reports.sort_unstable_by_key(|operation| operation.id);
        shown.extend(reports);
        shown
    }

    /// The drives that the denied files of the next snapshot are on.
    pub(super) fn know_drives(&mut self, local: &Arc<LocalDrives>) {
        self.page.know_drives(local);
    }

    pub(super) fn change_page(
        &mut self,
        change: file_operations::page::Change,
        snapshot: &[Operation],
    ) {
        let listed = self.page_operations(snapshot);
        self.page.change(change, &listed);
    }

    /// What the page shows, while it is open.
    pub(super) fn sheet(
        &mut self,
        words: &Words,
        snapshot: &[Operation],
    ) -> Option<file_operations::page::Sheet> {
        if !self.page.is_open() {
            return None;
        }
        let now = file_operations::page::Now {
            snapshot,
            listed: self.page_operations(snapshot),
            meters: &self.meters,
            batch: &self.batch,
            deletes: &self.deletes,
        };
        Some(self.page.sheet(words, now))
    }

    /// The operations that the page lists: work, what ended until the person
    /// clears it, and whatever still lists files. The person waits for a new
    /// folder in the panel, so it is none of them.
    fn page_operations(&self, snapshot: &[Operation]) -> Vec<Operation> {
        let mut listed = self.with_reports(snapshot);
        listed.retain(|operation| !matches!(*operation.request, Request::NewFolder { .. }));
        listed
    }

    /// The reported operations that stay in the queue while a list keeps
    /// them.
    pub(super) fn kept(&self) -> impl Iterator<Item = OperationId> + '_ {
        (self.phases.iter())
            .filter(|(_, phase)| matches!(phase, Phase::Kept))
            .map(|(id, _)| *id)
    }

    /// Releases the kept operations `released`, which no list keeps any
    /// more.
    pub(super) fn release(&mut self, released: &[OperationId]) -> Vec<QueueStep> {
        let mut steps = Vec::new();
        for id in released {
            if let Some(phase) = self.phases.get_mut(id)
                && matches!(phase, Phase::Kept)
            {
                *phase = Phase::Released;
                steps.push(QueueStep::Release(*id));
            }
        }
        steps
    }

    pub(super) fn status(&self, snapshot: &[Operation]) -> Option<StatusOperation> {
        let independent: Vec<_> = snapshot
            .iter()
            .filter(|op| {
                !file_operations::is_transfer(&op.request)
                    && !matches!(op.state, State::Ended(_) | State::Interrupted)
            })
            .cloned()
            .collect();
        let shown = if independent.is_empty() {
            snapshot
        } else {
            &independent
        };
        StatusOperation::of(shown, self.last_ended.as_ref())
    }

    /// The status bar's transfer summary and its warnings (DESIGN.md: Status
    /// bar): what moves, else what ended transfers left alone.
    pub(super) fn captions(
        &mut self,
        words: &Words,
        snapshot: &[Operation],
    ) -> (Option<Caption>, Vec<Warning>) {
        let listed = self.page_operations(snapshot);
        self.page.count(&listed);
        let moves = self.transfer.as_ref().and_then(|operation| {
            let speed = self.speed(operation.id());
            let mut caption =
                file_operations::transfer_caption(words, operation, speed, &self.batch)?;
            let active =
                matches!(operation, StatusOperation::Running { running, .. } if running.is_active());
            // "and 2 more" goes on from a name, which only active work shows.
            if !active {
                return Some(caption);
            }
            let retried = file_operations::retries::caption(words, snapshot, operation.id());
            if let Some([activity, brief]) = retried {
                (caption.activity, caption.brief) = (activity, brief);
            }
            let others = (file_operations::retries::split(&listed).iter())
                .filter(|one| {
                    one.id != operation.id()
                        && file_operations::is_transfer(&one.request)
                        && !matches!(one.state, State::Ended(_) | State::Interrupted)
                })
                .count() as u64;
            if others > 0 {
                let and = "operations_page.and_more";
                caption.activity = words.count(and, others, &[&caption.activity]);
            }
            Some(caption)
        });
        let caption = moves.or_else(|| {
            let (newest, says) = self.page.kept(words, &listed)?;
            Some(file_operations::kept_caption(words, newest, says))
        });
        (caption, self.page.warnings(words, &listed))
    }

    fn transfer_status(&self, snapshot: &[Operation]) -> Option<StatusOperation> {
        let transfers: Vec<_> = snapshot
            .iter()
            .filter(|op| {
                file_operations::is_transfer(&op.request) && !matches!(op.state, State::Ended(_))
            })
            .cloned()
            .collect();
        StatusOperation::of(&transfers, None)
    }
}

/// Whether an operation for `request` that ended as `outcome` took entries
/// away, which the lists leave out until they are read again.
fn took(request: &Request, outcome: &Outcome) -> bool {
    outcome.items > 0
        && matches!(
            request,
            Request::Delete { .. }
                | Request::Move { .. }
                | Request::Rename { .. }
                | Request::Synchronize { .. }
        )
}

/// Whether `request` moves its entries, so a move of cut files tells the
/// clipboard that they moved.
fn moves(request: &Request) -> bool {
    matches!(request, Request::Move { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};
    use gozler_fileops::{
        Destination, End, Listed, Outcome, Prepared, Reason, Refusal, Running, Shortfalls,
        SourcesFolder, Wait,
    };
    use std::path::PathBuf;

    fn id(n: u64) -> OperationId {
        OperationId::for_tests(n)
    }

    fn op(n: u64, request: Request, state: State) -> Operation {
        Operation {
            id: id(n),
            request: Arc::new(request),
            folder: SourcesFolder::Pending,
            state,
            restored: false,
            asks: false,
            editable: false,
            can_continue: false,
            removed: false,
            devices: Vec::new(),
            retries: Vec::new(),
        }
    }

    fn copy() -> Request {
        Request::Copy {
            policy: gozler_fileops::Policy::default(),
            sources: vec![PathBuf::from(r"C:\f\a")],
            destination: Destination::Folder(PathBuf::from(r"D:\b")),
            left_out: Vec::new(),
        }
    }

    fn move_to() -> Request {
        Request::Move {
            policy: gozler_fileops::Policy::default(),
            sources: vec![PathBuf::from(r"C:\f\a")],
            destination: Destination::Folder(PathBuf::from(r"D:\b")),
            left_out: Vec::new(),
        }
    }

    fn delete() -> Request {
        Request::Delete {
            sources: vec![PathBuf::from(r"C:\f\a")],
        }
    }

    fn running() -> State {
        State::Running(Running {
            phase: gozler_fileops::RunningPhase::Executing,
            items: 0,
            bytes: 0,
            passed: 0,
            failures: Default::default(),
            total: None,
            renames: false,
            paused: false,
            yielded: false,
            waiting_for: None,
            current: None,
            calls: 0,
        })
    }

    fn waiting() -> State {
        State::Waiting {
            on: vec![id(99)],
            reason: Wait::Disk,
            total: None,
            short: None,
            silent: None,
        }
    }

    fn prepared() -> State {
        State::Prepared(Prepared {
            entries: 1,
            total: None,
        })
    }

    /// Ended as `end` after `items` items, with one failed entry when
    /// `failed`.
    fn ended(end: End, items: u64, failed: bool) -> State {
        let listed = Listed::new(PathBuf::from(r"C:\f\a"), Reason::Failed(5));
        State::Ended(Arc::new(Outcome {
            succeeded: end == End::Complete && !failed,
            end,
            items,
            completed: items.saturating_sub(u64::from(failed)),
            bytes: 0,
            listed: if failed { vec![listed] } else { Vec::new() },
            shortfalls: Shortfalls::default(),
            renamed: Vec::new(),
        }))
    }

    /// What the status bar says after `snapshot`: the transfer summary and
    /// the texts of the warnings.
    fn bar(operations: &mut Operations, snapshot: &[Operation]) -> (Option<Caption>, Vec<String>) {
        let words = Words {
            strings: &english(),
            numbers: &English,
            windows: &|code| code.to_string(),
        };
        let (caption, warnings) = operations.captions(&words, snapshot);
        (caption, warnings.into_iter().map(|one| one.text).collect())
    }

    /// A cancelled command replaces stale success even before its first item.
    #[test]
    fn cancellation_before_the_first_item_replaces_stale_success() {
        let mut operations = Operations::default();
        let ended_two = [
            op(1, copy(), ended(End::Complete, 1, true)),
            op(2, copy(), ended(End::Complete, 1, false)),
        ];
        operations.accept(&ended_two);
        let shown = |operations: &Operations, snapshot: &[Operation]| {
            operations.status(snapshot).map(|status| status.id())
        };
        assert_eq!(shown(&operations, &ended_two), Some(id(2)));
        let with_running = [
            op(1, copy(), ended(End::Complete, 1, true)),
            op(3, copy(), running()),
        ];
        assert_eq!(shown(&operations, &with_running), Some(id(3)));
        operations.reported(id(1));
        assert_eq!(shown(&operations, &[]), Some(id(2)));
        let cancelled = [op(4, copy(), ended(End::Cancelled, 0, false))];
        operations.accept(&cancelled);
        assert_eq!(shown(&operations, &cancelled), Some(id(4)));
        assert_eq!(shown(&operations, &[]), Some(id(4)));
    }

    /// A cleared file that stays in the list, or comes back with its
    /// operation, reads as a failure that Clear did not take.
    #[test]
    fn a_list_follows_what_clear_takes_off() {
        let mut operations = Operations::default();
        operations.accept(&[op(1, copy(), ended(End::Complete, 2, true))]);
        let State::Ended(outcome) = ended(End::Complete, 2, true) else {
            unreachable!("ended gives an ended state");
        };
        let mut fewer = (*outcome).clone();
        fewer.listed[0].path = PathBuf::from(r"C:\f\left");
        operations.accept(&[op(1, copy(), State::Ended(Arc::new(fewer)))]);
        let shown = operations.with_reports(&[]);
        let State::Ended(outcome) = &shown[0].state else {
            unreachable!("a report has ended");
        };
        assert_eq!(outcome.listed[0].path, PathBuf::from(r"C:\f\left"));
        operations.accept(&[]);
        assert!(operations.with_reports(&[]).is_empty());
    }

    /// The person who started many copies and walked away finds an empty page
    /// when one that ended well leaves the list. A rename that stays fills the
    /// list with what the panel already shows.
    #[test]
    fn a_copy_that_ended_well_stays_until_it_is_cleared_and_a_rename_leaves() {
        let mut operations = Operations::default();
        let rename = Request::Rename {
            entries: Vec::new(),
            in_use: gozler_fileops::InUse::Fail,
        };
        let done = [
            op(1, copy(), ended(End::Complete, 2, false)),
            op(2, rename, ended(End::Complete, 0, false)),
        ];
        operations.accept(&done);
        assert_eq!(operations.accept(&done).queue, [QueueStep::Remove(id(2))]);
        let shown = operations.with_reports(&done);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, id(1));
    }

    /// The queue keeps a delete that a search list still shows, and a waiting
    /// copy until it is released. A row that stays makes Clear look dead, and
    /// one that says Cancelled for a moment flashes.
    #[test]
    fn what_the_person_took_off_the_list_goes_at_once() {
        let mut operations = Operations::default();
        let mut cleared = op(1, copy(), ended(End::Complete, 2, false));
        operations.accept(std::slice::from_ref(&cleared));
        cleared.removed = true;
        assert!(operations.with_reports(&[cleared]).is_empty());
    }

    /// Continue runs a cancelled copy again under its own id. A window that
    /// still takes it for ended never tells the person that files failed.
    #[test]
    fn a_cancelled_copy_that_continues_tells_of_what_fails_then() {
        let mut operations = Operations::default();
        operations.accept(&[op(1, copy(), ended(End::Cancelled, 1, false))]);
        operations.accept(&[op(1, copy(), running())]);
        let seen = operations.accept(&[op(1, copy(), ended(End::Complete, 2, true))]);
        assert_eq!(seen.ended.len(), 1);
        assert_eq!(seen.failing.len(), 1);
    }

    /// Accepting a move does not prove it succeeded, so Cut survives until
    /// every source has moved and survives a later cancellation.
    #[test]
    fn a_cut_paste_is_consumed_only_after_successful_completion() {
        let mut operations = Operations::default();
        operations.started(id(1), Source::Paste { cut: true });
        let seen = operations.accept(&[op(1, move_to(), prepared())]);
        assert_eq!(seen.queue, [QueueStep::Submit { id: id(1) }]);
        assert!(seen.sources.is_empty());
        operations.submitted(id(1));
        let complete = [op(1, move_to(), ended(End::Complete, 1, false))];
        assert_eq!(
            operations.accept(&complete).sources,
            [SourceStep::Pasted {
                id: id(1),
                moved: true
            }]
        );
        operations.started(id(2), Source::Paste { cut: true });
        operations.accept(&[op(2, move_to(), prepared())]);
        let cancelled = [op(2, move_to(), ended(End::Cancelled, 0, false))];
        assert_eq!(
            operations.accept(&cancelled).sources,
            [SourceStep::Pasted {
                id: id(2),
                moved: false
            }]
        );

        operations.started(id(3), Source::Paste { cut: true });
        let recovery_failed = Outcome::new(
            End::Complete,
            1,
            0,
            vec![Listed::new(
                "operations.json".into(),
                Reason::RecoveryFailed(5),
            )],
            Shortfalls::default(),
        );
        let complete = [op(3, move_to(), State::Ended(Arc::new(recovery_failed)))];
        assert_eq!(
            operations.accept(&complete).sources,
            [SourceStep::Pasted {
                id: id(3),
                moved: true
            }]
        );
        assert_eq!(operations.with_reports(&[]).len(), 1);
    }

    /// A retry that is never released stays in the queue for good, one that a
    /// list still shows files of gives them back too soon, and one that is
    /// told twice opens the page again.
    #[test]
    fn a_retry_that_ended_is_released_and_told_once() {
        let mut operations = Operations::default();
        let retried = |request: Request, end: End| {
            let mut operation = op(1, request, ended(End::Complete, 2, true));
            operation.retries = vec![gozler_fileops::Retrying {
                id: id(2),
                how: gozler_fileops::Retry::Again,
                files: [Listed::new(PathBuf::from(r"C:\f\a"), Reason::Failed(5))].into(),
                state: ended(end, 1, true),
                retried: None,
                as_administrator: false,
            }];
            [operation]
        };
        operations.accept(&[op(1, copy(), ended(End::Complete, 2, true))]);
        let snapshot = retried(copy(), End::Complete);
        let seen = operations.accept(&snapshot);
        assert_eq!(seen.queue, [QueueStep::Release(id(2))]);
        assert_eq!(seen.failing.len(), 1);
        let seen = operations.accept(&snapshot);
        assert!(seen.queue.is_empty() && seen.failing.is_empty());

        let mut operations = Operations::default();
        operations.accept(&retried(move_to(), End::Cancelled));
        assert!(operations.kept().any(|kept| kept == id(2)));
    }

    /// A warning is the only sign of files that failed once the page is
    /// closed, so work that starts and a restart must not hide it, and what a
    /// rule left alone must not raise it.
    #[test]
    fn the_warning_stays_until_the_files_are_cleared() {
        let now = Instant::now();
        let mut operations = Operations::default();
        let kept = Outcome::new(
            End::Complete,
            2,
            0,
            vec![Listed::new(
                PathBuf::from(r"C:\f\b"),
                Reason::Skipped(gozler_fileops::Skipped::Newer),
            )],
            Shortfalls::default(),
        );
        let restored = Operation {
            restored: true,
            ..op(1, copy(), ended(End::Complete, 3, true))
        };
        let mut failing = running();
        let State::Running(progress) = &mut failing else {
            unreachable!("running returns running work");
        };
        let failed = |path: &str| Arc::new(Listed::new(PathBuf::from(path), Reason::Failed(5)));
        progress.failures = Arc::new(vec![failed(r"C:\f\c"), failed(r"C:\f\d")]);
        let mut snapshot = vec![
            restored,
            op(2, delete(), ended(End::Complete, 3, true)),
            op(3, move_to(), State::Interrupted),
            op(4, copy(), State::Ended(Arc::new(kept))),
            op(5, copy(), failing),
        ];
        // The delete alone has just ended with failures.
        assert_eq!(operations.accept(&snapshot).failing.len(), 1);
        assert!(operations.record(&snapshot, now));
        let (caption, warnings) = bar(&mut operations, &snapshot);
        assert_eq!(caption.unwrap().id, id(5));
        assert_eq!(
            warnings,
            ["2 items failed, 2 more so far", "1 operation interrupted"]
        );
        snapshot.truncate(4);
        operations.accept(&snapshot);
        operations.record(&snapshot, now);
        // The person cleared the copy and the delete.
        snapshot.drain(..2);
        operations.accept(&snapshot);
        let (caption, warnings) = bar(&mut operations, &snapshot);
        assert_eq!(caption.unwrap().activity, "Copy: 1 newer at destination");
        assert_eq!(warnings, ["1 operation interrupted"]);
    }

    /// A running operation's failures are not on a list yet, so Clear after
    /// the warning must neither count them nor name their operation.
    #[test]
    fn clear_after_the_warning_takes_only_what_ended_operations_list() {
        let now = Instant::now();
        let mut operations = Operations::default();
        let mut failing = running();
        let State::Running(progress) = &mut failing else {
            unreachable!("running returns running work");
        };
        let failed = |path: &str| Arc::new(Listed::new(PathBuf::from(path), Reason::Failed(5)));
        progress.failures = Arc::new(vec![failed(r"C:\f\c"), failed(r"C:\f\d")]);
        let snapshot = vec![
            op(1, copy(), ended(End::Complete, 3, true)),
            op(2, copy(), failing),
        ];
        operations.accept(&snapshot);
        operations.record(&snapshot, now);
        let words = Words {
            strings: &english(),
            numbers: &English,
            windows: &|code| code.to_string(),
        };
        let (_, warnings) = operations.captions(&words, &snapshot);
        let clear = warnings[0].clear.as_ref().expect("failed items have Clear");
        assert_eq!(
            (clear.operations.as_slice(), clear.items),
            (&[id(1)][..], 1)
        );
    }

    #[test]
    fn new_intake_is_visible_ahead_of_dormant_interrupted_work() {
        let operations = Operations::default();
        let snapshot = [
            op(1, copy(), State::Interrupted),
            op(2, copy(), State::Preparing),
        ];
        assert_eq!(
            operations.status(&snapshot).map(|status| status.id()),
            Some(id(2))
        );
    }

    /// A drop's source keeps its files until it hears the end, so an
    /// operation that never runs must still tell it once, and a second
    /// call would reach a source that already let them go.
    #[test]
    fn every_drop_hears_its_end_once() {
        let mut operations = Operations::default();
        for n in 1..=3 {
            operations.started(id(n), Source::Drop);
        }
        let started = [
            op(1, copy(), prepared()),
            op(2, copy(), State::Preparing),
            op(3, copy(), running()),
        ];
        operations.accept(&started);
        let refused = End::Refused(Refusal::DestinationMissing);
        let all_ended = [
            op(1, copy(), ended(End::Cancelled, 0, false)),
            op(2, copy(), ended(refused, 0, false)),
            op(3, copy(), ended(End::Complete, 2, false)),
        ];
        let ends = |n, succeeded| SourceStep::Ended {
            id: id(n),
            succeeded,
        };
        assert_eq!(
            operations.accept(&all_ended).sources,
            [ends(1, false), ends(2, false), ends(3, true)]
        );
        assert!(operations.accept(&all_ended).sources.is_empty());
    }

    /// Refreshing the lists does not take the files that a delete left off the
    /// File operations page.
    #[test]
    fn completion_releases_taken_entries_without_acknowledging_the_report() {
        let mut operations = Operations::default();
        let failed = [op(1, delete(), ended(End::Complete, 3, true))];
        let seen = operations.accept(&failed);
        assert_eq!(seen.failing.len(), 1);
        assert!(seen.queue.is_empty());
        assert_eq!(operations.kept().count(), 1);
        assert_eq!(operations.release(&[id(1)]), [QueueStep::Release(id(1))]);
        assert_eq!(operations.with_reports(&[]).len(), 1);
        assert_eq!(operations.reported(id(1)), Some(QueueStep::Remove(id(1))));
        assert!(operations.with_reports(&[]).is_empty());
        assert_eq!(
            operations.status(&[]).map(|status| status.id()),
            Some(id(1))
        );
    }

    /// Its end was reported before Gozler closed. Reporting it again at every
    /// start opens a dialog or the page, or tells the clipboard of a paste that is long
    /// over, but its files must show until the person clears them.
    #[test]
    fn an_operation_that_ended_before_the_start_only_shows_its_report() {
        let mut operations = Operations::default();
        let restored = [1, 2].map(|n| Operation {
            restored: true,
            ..op(
                n,
                if n == 1 { copy() } else { delete() },
                ended(End::Complete, 3, true),
            )
        });
        let seen = operations.accept(&restored);
        assert!(seen.queue.is_empty() && seen.dialogs.is_empty() && seen.failing.is_empty());
        assert!(seen.sources.is_empty() && seen.ended.is_empty());
        assert_eq!(operations.status(&restored), None);
        assert_eq!(operations.with_reports(&restored).len(), 2);
        assert_eq!(operations.reported(id(1)), Some(QueueStep::Remove(id(1))));
        assert_eq!(operations.with_reports(&restored[1..]).len(), 1);
    }

    fn measured(done: u64, total: u64, paused: bool, renames: bool) -> State {
        State::Running(Running {
            phase: gozler_fileops::RunningPhase::Executing,
            items: done,
            bytes: if renames { 0 } else { done },
            passed: 0,
            failures: Default::default(),
            total: Some(gozler_fileops::Total {
                items: total,
                bytes: total,
            }),
            renames,
            paused,
            yielded: false,
            waiting_for: None,
            current: None,
            calls: 0,
        })
    }

    /// The bar reads green, yellow, green, gray, and it keeps its places
    /// when the location answers again.
    #[test]
    fn a_skipped_copy_keeps_its_piece_of_the_bar_in_queue_order() {
        use file_operations::{Bar, Gap, Measure};
        let stuck = |done, total| {
            let State::Running(mut running) = measured(done, total, false, false) else {
                panic!("measured returns running work")
            };
            running.waiting_for = Some(PathBuf::from(r"\\nas\media"));
            running
        };
        let gap = |start, stuck, end, done| {
            Some(Gap {
                start,
                stuck,
                end,
                done,
            })
        };
        let next = |done| op(2, copy(), measured(done, 300, false, false));
        let mut batch = file_operations::batch::Batch::default();
        batch.record(&[op(1, copy(), State::Running(stuck(20, 100))), next(40)]);
        assert_eq!(batch.gap(), gap(50, 250, 250, 350));
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 60,
                total: 400
            })
        );
        batch.record(&[op(1, copy(), measured(20, 100, false, false)), next(40)]);
        assert_eq!(batch.gap(), gap(50, 50, 250, 350));

        // No other copy can run, so all that is left waits.
        let waiting = State::Waiting {
            on: vec![id(1)],
            reason: Wait::Disk,
            total: Some(gozler_fileops::Total {
                items: 300,
                bytes: 300,
            }),
            short: None,
            silent: None,
        };
        let mut batch = file_operations::batch::Batch::default();
        batch.record(&[
            op(1, copy(), State::Running(stuck(20, 100))),
            op(2, copy(), waiting),
        ]);
        assert_eq!(batch.gap(), gap(50, 1000, 1000, 1000));

        // A size that is not known gets a short piece, and the bar still
        // measures the other copy.
        let mut unknown = stuck(20, 100);
        unknown.total = None;
        let mut batch = file_operations::batch::Batch::default();
        batch.record(&[
            op(1, copy(), State::Running(unknown)),
            op(2, copy(), measured(190, 950, false, false)),
        ]);
        assert_eq!(batch.gap(), gap(0, 50, 50, 240));
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 190,
                total: 950
            })
        );
    }

    /// A move that waits must not hide how far the queue is, and bytes that a
    /// full disk refused must not count as done.
    #[test]
    fn queue_progress_counts_a_waiting_move_and_only_bytes_that_arrived() {
        use file_operations::{Bar, Measure};
        let waiting = || State::Waiting {
            on: vec![id(1)],
            reason: Wait::Disk,
            total: Some(gozler_fileops::Total {
                items: 1,
                bytes: 100,
            }),
            short: None,
            silent: None,
        };
        let measures = |done| Bar::Measured(Measure { done, total: 200 });
        let mut batch = file_operations::batch::Batch::default();
        batch.record(&[
            op(1, copy(), measured(40, 100, false, false)),
            op(2, move_to(), waiting()),
        ]);
        assert_eq!(batch.bar(), measures(40));
        let full = End::DiskFull(gozler_fileops::NoRoom {
            path: PathBuf::from(r"D:\b\a"),
            size: 40,
            free: Some(0),
        });
        let full = Outcome::new(full, 1, 60, Vec::new(), Shortfalls::default());
        batch.record(&[
            op(1, copy(), State::Ended(Arc::new(full))),
            op(2, move_to(), waiting()),
        ]);
        assert_eq!(batch.bar(), measures(60));
    }

    #[test]
    fn queue_progress_keeps_finished_work_and_resets_for_a_new_queue() {
        use file_operations::{Bar, Measure};
        let mut batch = file_operations::batch::Batch::default();
        let waiting = State::Waiting {
            on: vec![id(1)],
            reason: Wait::Disk,
            total: Some(gozler_fileops::Total {
                items: 100,
                bytes: 100,
            }),
            short: None,
            silent: None,
        };
        batch.record(&[
            op(1, copy(), measured(40, 100, false, false)),
            op(2, copy(), waiting),
        ]);
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 40,
                total: 200
            })
        );
        batch.record(&[
            op(1, copy(), ended(End::Complete, 100, false)),
            op(2, copy(), measured(20, 100, false, false)),
        ]);
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 120,
                total: 200
            })
        );
        batch.record(&[op(2, copy(), measured(30, 100, false, false))]);
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 130,
                total: 200
            })
        );
        let retained = op(2, copy(), ended(End::Complete, 100, true));
        batch.record(std::slice::from_ref(&retained));
        batch.record(&[retained, op(3, copy(), measured(10, 50, false, false))]);
        assert_eq!(
            batch.bar(),
            Bar::Measured(Measure {
                done: 10,
                total: 50
            })
        );
    }

    /// A paused or yielded copy named first hides the one that moves.
    #[test]
    fn the_status_bar_names_what_moves_before_what_waits() {
        use file_operations::{QueueAction, Taskbar};
        let now = Instant::now();
        let mut operations = Operations::default();
        let mut yielded = measured(20, 100, false, false);
        let State::Running(running) = &mut yielded else {
            panic!("measured returns running work")
        };
        running.yielded = true;
        let mut snapshot = [
            op(1, copy(), yielded),
            op(2, copy(), measured(10, 100, false, false)),
        ];
        operations.record(&snapshot, now);
        assert_eq!(bar(&mut operations, &snapshot).0.unwrap().id, id(2));
        operations.record(&snapshot[..1], now);
        let caption = bar(&mut operations, &snapshot[..1]).0.unwrap();
        assert_eq!(caption.activity, "Copy: Waiting");
        assert_eq!(caption.pause.unwrap(), QueueAction::Pause);
        assert!(caption.byte_rate.is_empty() && caption.left.is_empty());
        let State::Running(running) = &mut snapshot[0].state else {
            panic!("the first operation remains running")
        };
        (running.yielded, running.paused) = (false, true);
        snapshot[1].state = waiting();
        operations.record(&snapshot, now);
        let caption = bar(&mut operations, &snapshot).0.unwrap();
        assert_eq!(caption.id, id(1));
        assert_eq!(caption.activity, "Copy: Paused");
        assert_eq!(caption.pause.unwrap(), QueueAction::Resume);
        assert!(matches!(
            file_operations::taskbar(&snapshot),
            Taskbar::Paused(_)
        ));
    }

    /// An operation whose files are tried again is ended itself, so a count
    /// by its own state leaves its retry out.
    #[test]
    fn the_status_bar_counts_a_retry_beside_a_copy() {
        let mut operations = Operations::default();
        let mut retried = op(1, copy(), ended(End::Complete, 2, true));
        retried.retries = vec![gozler_fileops::Retrying {
            id: id(2),
            how: gozler_fileops::Retry::Again,
            files: [Listed::new(PathBuf::from(r"C:\f\a"), Reason::Failed(5))].into(),
            state: running(),
            retried: None,
            as_administrator: false,
        }];
        let snapshot = [op(3, copy(), measured(10, 100, false, false)), retried];
        operations.accept(&snapshot);
        let work = file_operations::retries::split(&snapshot);
        operations.record(&work, Instant::now());
        let caption = bar(&mut operations, &snapshot).0.unwrap();
        assert_eq!(caption.id, id(3));
        assert!(caption.activity.ends_with("and 1 more"));
    }

    /// Nothing moves until the share answers, which the taskbar button must
    /// say also for a delete, whose total is not known. A copy that is paused
    /// before its total is known looks ended without the color.
    #[test]
    fn work_that_waits_for_a_silent_drive_turns_the_taskbar_button_yellow() {
        use file_operations::Taskbar;
        let State::Running(mut stuck) = running() else {
            unreachable!("running returns running work");
        };
        stuck.waiting_for = Some(PathBuf::from(r"\\nas\media"));
        let stuck = op(1, delete(), State::Running(stuck));
        assert!(matches!(
            file_operations::taskbar(std::slice::from_ref(&stuck)),
            Taskbar::Paused(_)
        ));
        let both = [stuck, op(2, copy(), measured(10, 100, false, false))];
        assert!(matches!(
            file_operations::taskbar(&both),
            Taskbar::Measured(_)
        ));
        let State::Running(mut paused) = running() else {
            unreachable!("running returns running work");
        };
        paused.paused = true;
        assert!(matches!(
            file_operations::taskbar(&[op(3, copy(), State::Running(paused))]),
            Taskbar::Paused(_)
        ));
    }

    #[test]
    fn mixed_or_unknown_work_is_indeterminate_and_other_jobs_invalidate_status() {
        use file_operations::{Bar, Measure};
        let mut operations = Operations::default();
        let now = Instant::now();
        let mut snapshot = [
            op(1, copy(), measured(20, 100, true, false)),
            op(2, copy(), measured(10, 100, false, false)),
        ];
        operations.record(&snapshot, now);
        snapshot[1].state = measured(15, 100, false, false);
        assert!(operations.record(&snapshot, now));
        assert_eq!(operations.transfer.as_ref().unwrap().id(), id(2));
        assert_eq!(
            operations.batch.bar(),
            Bar::Measured(Measure {
                done: 35,
                total: 200
            })
        );
        let mut batch = file_operations::batch::Batch::default();
        batch.record(&[
            op(1, copy(), measured(20, 100, true, false)),
            op(3, move_to(), measured(15, 100, false, true)),
        ]);
        assert_eq!(batch.bar(), Bar::Moving);
        batch.record(&[
            op(1, copy(), ended(End::Complete, 100, false)),
            op(3, move_to(), ended(End::Complete, 100, false)),
        ]);
        assert_eq!(batch.bar(), Bar::Measured(Measure { done: 1, total: 1 }));
        batch.record(&[
            op(4, copy(), measured(20, 100, true, false)),
            op(5, move_to(), waiting()),
        ]);
        assert_eq!(batch.bar(), Bar::Moving);
        let mut restored = file_operations::batch::Batch::default();
        restored.record(&[op(3, copy(), State::Interrupted)]);
        restored.record(&[op(3, copy(), measured(10, 100, false, false))]);
        assert_eq!(
            restored.bar(),
            Bar::Measured(Measure {
                done: 10,
                total: 100
            })
        );
    }

    /// A failure that is told in a dialog and on the page, or again with the
    /// next snapshot, reads as a second failure.
    #[test]
    fn a_new_folder_reports_in_its_dialog_and_the_rest_on_the_page() {
        let mut operations = Operations::default();
        let new_folder = Request::NewFolder {
            path: PathBuf::from(r"C:\f\new"),
        };
        let snapshot = [
            op(1, new_folder, ended(End::Complete, 1, true)),
            op(2, delete(), ended(End::Complete, 1, true)),
            op(3, copy(), ended(End::Cancelled, 1, true)),
        ];
        let seen = operations.accept(&snapshot);
        assert_eq!(seen.dialogs, [OperationDialog::Report(id(1))]);
        let State::Ended(outcome) = &snapshot[1].state else {
            unreachable!("ended returns ended work");
        };
        let failing: Vec<_> = Failing::of(id(2), &snapshot[1].request, outcome)
            .into_iter()
            .collect();
        assert_eq!((failing.len(), &seen.failing), (1, &failing));
        let again = operations.accept(&snapshot);
        assert!(again.dialogs.is_empty() && again.failing.is_empty());
    }

    #[test]
    fn a_prepared_copy_submits_once_without_a_conflict_question() {
        let mut operations = Operations::default();
        let prepared = [op(1, copy(), prepared())];
        let first = operations.accept(&prepared);
        assert_eq!(first.queue, [QueueStep::Submit { id: id(1) }]);
        assert!(first.dialogs.is_empty());
        let next = operations.accept(&prepared);
        assert!(next.queue.is_empty() && next.dialogs.is_empty());
    }
}
