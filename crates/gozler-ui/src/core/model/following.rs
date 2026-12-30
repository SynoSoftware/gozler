//! Serializes lifecycle decisions with received-row evidence. UI readers keep
//! the last immutable presentation while the canonical follower is on a worker.

use super::*;
use crate::core::drives::{Answer, Card, Wanted};
use crate::core::file_operations::page::{Change, Tab};
use crate::core::file_operations::retries::LocalDrives;
use crate::core::file_operations::unseen::{Moment, Tell, Unseen};
use crate::core::operations::{
    FollowChange, Followed, Following, Keepers, Operations, Presentation, Release,
};
use crate::core::panel::EndReceipt;
use crate::core::search_list::EndEvidence;
use crate::core::unlock::Words;
use crate::core::work::INLINE_ITEMS;
use gozler_fileops::{End, Request, State};
use std::collections::LinkedList;

struct Receipt {
    searches: [Option<EndEvidence>; 3],
    panels: EndReceipt,
    now: Instant,
    keepers: Option<Keepers>,
    job_moment: u64,
}

pub(super) struct OperationFollow {
    state: Option<Operations>,
    snapshot: Arc<[Operation]>,
    taken: Arc<Taken>,
    local: Arc<LocalDrives>,
    changes: LinkedList<FollowChange>,
    receipt: Option<Receipt>,
    presentation: Option<Arc<Presentation>>,
    presentation_version: u64,
    /// The File operations page is open since the change of this version. A
    /// presentation from before it can still hold the page of the last time.
    page: Option<u64>,
    /// What the status bar's transfer summary shows of the presentation.
    transfer: crate::core::status_bar::TransferNotice,
    unseen: Unseen,
    dirty: bool,
    release_requested: bool,
    release: Option<Release>,
    version: u64,
    reported: std::collections::HashSet<OperationId>,
    /// Operations of the Copy and Move dialog whose folder is not listed yet,
    /// because the engine decides whether a typed path is a folder.
    headed: Vec<OperationId>,
}

impl OperationFollow {
    pub(super) fn new() -> Self {
        Self {
            state: Some(Operations::default()),
            snapshot: Arc::from([]),
            taken: Arc::default(),
            local: Arc::default(),
            changes: LinkedList::new(),
            receipt: None,
            presentation: None,
            presentation_version: 0,
            page: None,
            transfer: Default::default(),
            unseen: Unseen::default(),
            dirty: false,
            release_requested: false,
            release: None,
            version: 0,
            reported: Default::default(),
            headed: Vec::new(),
        }
    }

    fn change(&mut self, change: FollowChange) {
        self.changes.push_back(change);
        self.dirty = true;
        self.version += 1;
    }
}

/// The folder that the prepared `operation` goes into; `None` when it was
/// refused, because a mistyped folder is not worth listing.
fn decided_folder(operation: &Operation) -> Option<&Path> {
    if let State::Ended(outcome) = &operation.state
        && matches!(outcome.end, End::Refused(_))
    {
        return None;
    }
    match &*operation.request {
        Request::Copy { destination, .. } | Request::Move { destination, .. } => {
            Some(destination.folder())
        }
        // Its destination is the folder that it makes the same.
        Request::Synchronize { destination, .. } => destination.parent(),
        _ => None,
    }
}

impl Model {
    /// Lists the folder of `id` in the Copy and Move dialog, once
    /// [`Self::note_destinations`] finds it decided.
    pub(crate) fn expect_destination(&mut self, id: OperationId) {
        self.following.headed.push(id);
    }

    /// Lists the folders that the engine decided since. `None` when that
    /// changed nothing.
    pub(crate) fn note_destinations(&mut self) -> Option<Accepted> {
        let snapshot = Arc::clone(&self.following.snapshot);
        let mut decided = Vec::new();
        self.following.headed.retain(|id| {
            let found = snapshot.iter().find(|operation| operation.id == *id);
            let Some(operation) =
                found.filter(|operation| !matches!(operation.state, State::Preparing))
            else {
                return true;
            };
            decided.extend(decided_folder(operation));
            false
        });
        let mut changed = false;
        for folder in decided {
            changed |= self.list_destination(folder);
        }
        changed.then(Accepted::default)
    }

    pub(crate) fn can_receive_operations(&self) -> bool {
        self.following.state.is_some() && self.following.receipt.is_none()
    }

    fn capture_operation_receipt(&mut self, now: Instant) -> Receipt {
        let keepers = self.retention_ready().then(|| self.keepers());
        let searches = std::array::from_fn(|at| {
            self.list_mut(List::ALL[at])
                .and_then(SearchList::observe_end)
        });
        let panels = self.panels.observe_operations();
        Receipt {
            searches,
            panels,
            now,
            keepers,
            job_moment: self.next_job_moment(),
        }
    }

    /// The drives that the denied files of the snapshot are on, which comes
    /// with [`Self::observe_operations`].
    pub(crate) fn set_local_drives(&mut self, local: Arc<LocalDrives>) {
        self.following.local = local;
    }

    pub(crate) fn observe_operations(
        &mut self,
        snapshot: Arc<[Operation]>,
        taken: Arc<Taken>,
        now: Instant,
    ) {
        assert!(
            self.can_receive_operations(),
            "the previous follower answer is accepted before the next receipt"
        );
        if Arc::ptr_eq(&self.following.snapshot, &snapshot) {
            return;
        }
        let receipt = self.capture_operation_receipt(now);
        self.following.receipt = Some(receipt);
        let old = std::mem::replace(&mut self.following.snapshot, snapshot);
        self.retired.push(old, INLINE_ITEMS + 1);
        let old = std::mem::replace(&mut self.following.taken, taken);
        self.retired.push(old, INLINE_ITEMS + 1);
        self.following.dirty = true;
    }

    fn retention_ready(&self) -> bool {
        self.following.receipt.is_none()
            && List::ALL
                .into_iter()
                .all(|list| self.list(list).is_none_or(|shown| !shown.is_keeping()))
            && Side::BOTH
                .into_iter()
                .all(|side| !self.panels.panel(side).is_calculating())
    }

    fn keepers(&self) -> Keepers {
        Keepers {
            searches: std::array::from_fn(|at| {
                self.list(List::ALL[at])
                    .map(|shown| Arc::clone(&shown.kept))
            }),
            panels: self.panels.kept_rows(),
        }
    }

    fn keepers_current(&self, keepers: &Keepers) -> bool {
        self.retention_ready()
            && keepers.panels.matches(&self.panels)
            && List::ALL.into_iter().enumerate().all(|(at, list)| {
                match (&keepers.searches[at], self.list(list)) {
                    (Some(kept), Some(shown)) => Arc::ptr_eq(kept, &shown.kept),
                    (None, None) => true,
                    _ => false,
                }
            })
    }

    pub(crate) fn take_following(&mut self) -> Option<Following> {
        let release = self.following.release_requested && self.retention_ready();
        if self.following.state.is_none() || !(self.following.dirty || release) {
            return None;
        }
        let keepers = self
            .following
            .receipt
            .as_mut()
            .and_then(|receipt| receipt.keepers.take())
            .or_else(|| release.then(|| self.keepers()));
        let calculating_release = keepers.is_some();
        if let Some(old) = self.following.release.take() {
            self.retired.push(old, INLINE_ITEMS + 1);
            self.following.release_requested = true;
        }
        if calculating_release {
            self.following.release_requested = false;
        }
        self.following.dirty = false;
        let job_moment = match &self.following.receipt {
            Some(receipt) => receipt.job_moment,
            None => self.next_job_moment(),
        };
        Some(Following {
            operations: self.following.state.take().expect("the follower is ready"),
            snapshot: Arc::clone(&self.following.snapshot),
            taken: Arc::clone(&self.following.taken),
            local: Arc::clone(&self.following.local),
            received: self.following.receipt.is_some(),
            changes: std::mem::take(&mut self.following.changes),
            prior: self.operation.clone(),
            now: self
                .following
                .receipt
                .as_ref()
                .map_or_else(Instant::now, |receipt| receipt.now),
            strings: self.strings.clone(),
            keepers,
            version: self.following.version,
            job_moment,
        })
    }

    fn accept_operation_ends(
        &mut self,
        receipt: Receipt,
        ended: Option<Arc<Ended>>,
        has_ended: impl Fn(OperationId) -> bool,
    ) -> Vec<PanelFollow> {
        for (list, evidence) in List::ALL.into_iter().zip(receipt.searches) {
            if let Some(evidence) = evidence {
                if let Some(shown) = self.list_mut(list) {
                    shown.accept_end(evidence, ended.as_ref().map(Arc::clone));
                    // A filtering selection shows no details, so progress alone
                    // must not start one.
                    if ended.is_some() {
                        self.refilter_selection(list);
                    }
                } else {
                    let items = evidence.items();
                    self.retired.push(evidence, items);
                }
            }
        }
        let panels = self.panels.accept_operations(
            receipt.panels,
            ended.as_ref().map(Arc::clone),
            has_ended,
        );
        if let Some(ended) = ended {
            let items = ended.items();
            self.retired.push(ended, items);
        }
        panels
    }

    pub(crate) fn accept_followed(&mut self, answer: Followed) -> OperationSteps {
        assert!(
            self.following.state.is_none(),
            "one pass owns the canonical follower"
        );
        let Followed {
            operations,
            presentation,
            ended,
            seen,
            release,
            version,
            job_moment,
        } = answer;
        self.following.state = Some(operations);
        self.set_operation_at(presentation.status.clone(), job_moment);
        let panels = match self.following.receipt.take() {
            Some(receipt) => {
                self.following.release_requested |= ended.is_some() || release.is_none();
                self.accept_operation_ends(receipt, ended, |id| presentation.has_ended(id))
            }
            None => Vec::new(),
        };
        let progress = presentation.progress;
        if version == self.following.version {
            let reported = std::mem::take(&mut self.following.reported);
            self.retired.push(reported, INLINE_ITEMS + 1);
        }
        if let Some(old) = self.following.presentation.replace(presentation) {
            self.retired.push(old, INLINE_ITEMS + 1);
        }
        self.following.presentation_version = version;
        self.following.unseen.add(seen.failing);
        let shown = &self.following.presentation;
        (self.following.unseen).keep(|id| shown.as_ref().is_some_and(|p| p.report(id).is_some()));
        if let Some(old) = std::mem::replace(&mut self.following.release, release) {
            self.retired.push(old, INLINE_ITEMS + 1);
        }
        let mut queue = seen.queue;
        queue.extend(self.next_operation_release());
        OperationSteps {
            queue,
            panels,
            dialogs: seen.dialogs,
            progress,
            sources: seen.sources,
        }
    }

    pub(crate) fn next_operation_release(&mut self) -> Vec<QueueStep> {
        if self.following.state.is_none() || self.following.dirty {
            return Vec::new();
        }
        let Some(mut release) = self.following.release.take() else {
            return Vec::new();
        };
        if !self.keepers_current(&release.keepers) {
            self.retired.push(release, INLINE_ITEMS + 1);
            self.following.release_requested = true;
            return Vec::new();
        }
        let end = release
            .next
            .saturating_add(INLINE_ITEMS)
            .min(release.ids.len());
        let operations = self
            .following
            .state
            .as_mut()
            .expect("release runs only while the follower is ready");
        let steps = operations.release(&release.ids[release.next..end]);
        release.next = end;
        if end < release.ids.len() {
            self.following.release = Some(release);
        } else {
            self.retired.push(release, INLINE_ITEMS + 1);
        }
        steps
    }

    pub(crate) fn can_release_operations(&self) -> bool {
        self.following.state.is_some() && !self.following.dirty && self.following.release.is_some()
    }

    pub(crate) fn release_operations(&mut self) -> Vec<QueueStep> {
        if self.following.release.is_some() {
            self.next_operation_release()
        } else {
            self.following.release_requested = true;
            Vec::new()
        }
    }

    pub(crate) fn operation_text_changed(&mut self) {
        self.following.version += 1;
        self.following.dirty = true;
    }

    pub(crate) fn file_operation_started(&mut self, id: OperationId, source: Option<Source>) {
        if let Some(source) = source {
            self.following.change(FollowChange::Started(id, source));
        }
    }

    pub(crate) fn operation_submitted(&mut self, id: OperationId) {
        self.following.change(FollowChange::Submitted(id));
    }
    pub(crate) fn operation_reported(&mut self, id: OperationId) {
        self.following.reported.insert(id);
        self.following.change(FollowChange::Reported(id));
        self.following.release_requested = true;
    }

    pub(crate) fn operation_report(&self, id: OperationId) -> Option<Operation> {
        if self.following.reported.contains(&id) {
            return None;
        }
        self.following.presentation.as_ref()?.report(id).cloned()
    }
    pub(crate) fn operation_outcome(
        &self,
        id: OperationId,
    ) -> Option<Arc<gozler_fileops::Outcome>> {
        if self.following.reported.contains(&id) {
            return None;
        }
        self.following.presentation.as_ref()?.outcome(id)
    }
    /// Opens the File operations page, which shows once the follower has
    /// prepared it. With `list`, an unfinished operation of that tab goes
    /// before the others ([`Change::Open`]).
    pub(crate) fn open_page(&mut self, list: Option<Tab>) {
        self.change_page(Change::Open(list));
        self.following.page = Some(self.following.version);
    }

    /// Opens the page, or turns the open one, to what `operations` left
    /// ([`Change::Attend`]).
    pub(crate) fn attend_page(&mut self, operations: Vec<OperationId>) {
        self.change_page(Change::Attend(operations));
        // An open page keeps showing what it has until it turns.
        self.following.page.get_or_insert(self.following.version);
    }

    /// What the window does now to tell the person of failed files. `moment`
    /// takes its last two facts from here.
    pub(crate) fn tell_failures(&mut self, moment: Moment) -> Tell {
        let runs = (self.following.presentation.as_ref()).is_some_and(|shown| shown.runs);
        let in_sight = self.page_finds();
        self.following.unseen.tell(Moment {
            runs,
            in_sight,
            ..moment
        })
    }

    /// The operations that the notification stands for, which a click on it
    /// opens.
    pub(crate) fn take_notified(&mut self) -> Option<Vec<OperationId>> {
        let unseen = &mut self.following.unseen;
        unseen.is_notified().then(|| unseen.take())
    }

    pub(crate) fn failure_notification(&self, words: &Words) -> [String; 2] {
        self.following.unseen.notification(words)
    }

    pub(crate) fn close_page(&mut self) {
        self.following.page = None;
        self.change_page(Change::Close);
    }

    pub(crate) fn change_page(&mut self, change: Change) {
        self.following.change(FollowChange::Page(change));
    }

    pub(crate) fn page_is_open(&self) -> bool {
        self.following.page.is_some()
    }

    /// Whether the page is open and has something to show.
    pub(crate) fn page_shown(&self) -> bool {
        self.page().is_some()
    }

    /// What the page shows, and whether it follows everything the person did.
    pub(crate) fn page(&self) -> Option<(Arc<Presentation>, bool)> {
        let following = &self.following;
        let shown = following.presentation.as_ref()?;
        let is_new = following.presentation_version >= following.page?;
        (is_new && shown.page.is_some()).then(|| {
            let current = following.presentation_version == following.version;
            (Arc::clone(shown), current)
        })
    }

    /// Follows the drives that the page's operations use, and says what to
    /// read of them now. Without the page there are no cards.
    pub(crate) fn follow_drives(&mut self, now: Instant) -> Wanted {
        let page = self.page();
        match page.as_ref().and_then(|(shown, _)| shown.page.as_ref()) {
            Some(sheet) => {
                let peaks = &mut self.settings.window.drive_peaks;
                self.drives.follow(&sheet.uses, peaks, now);
            }
            None => self.drives.clear(),
        }
        self.drives.wanted()
    }

    /// Takes in what was read of the drives, and says what to read now.
    pub(crate) fn accept_drives(&mut self, answers: Vec<Answer>) -> Wanted {
        for answer in answers {
            let peaks = &mut self.settings.window.drive_peaks;
            self.drives.accept(answer, peaks);
        }
        self.drives.wanted()
    }

    pub(crate) fn drive_cards(&self) -> Vec<Card> {
        self.drives.cards(&self.settings.window.drive_peaks)
    }

    /// Whether the page shows the Failures tab, which has the Find box.
    pub(crate) fn page_finds(&self) -> bool {
        self.page().is_some_and(|(shown, _)| {
            (shown.page.as_ref()).is_some_and(|sheet| sheet.tab == Tab::Failures)
        })
    }

    pub(crate) fn transfer_caption(&self) -> Option<super::super::status_transfer::Caption> {
        let mut caption = self.following.presentation.as_ref()?.caption.clone()?;
        let show = self.strings.text("file_operations.show_tip");
        let lines = [caption.activity.as_str(), &caption.summary_tip, show];
        caption.summary_tip = (lines.into_iter())
            .filter(|line| !line.is_empty())
            .collect::<Vec<&str>>()
            .join("\r\n");
        self.following.transfer.shown(caption)
    }

    /// The status bar's warnings, which starting work does not hide.
    pub(crate) fn transfer_warnings(&self) -> &[crate::core::status_transfer::Warning] {
        (self.following.presentation.as_ref()).map_or(&[], |shown| &shown.warnings)
    }

    /// Follows the transfer summary as [`Model::refresh_job_notice`] follows
    /// the jobs; returns when it shows more.
    pub(super) fn refresh_transfer_notice(&mut self, now: Instant) -> Option<std::time::Duration> {
        let following = &mut self.following;
        let caption = (following.presentation.as_ref()).and_then(|shown| shown.caption.as_ref());
        following.transfer.update(caption, now);
        following.transfer.remaining(now)
    }

    /// What the taskbar button shows of the operations: their progress once
    /// the status bar shows one running, so a fast operation never shows it, and
    /// red while the notification stands for failed files.
    pub(crate) fn taskbar(&self) -> file_operations::Taskbar {
        if self.following.unseen.is_notified() {
            return file_operations::Taskbar::Failed;
        }
        let shown = self.following.transfer.shows_running()
            || (self.job_runs(Job::Operation) && self.job_notice_visible(Job::Operation));
        match &self.following.presentation {
            Some(presentation) if shown => presentation.progress.taskbar,
            _ => file_operations::Taskbar::None,
        }
    }

    pub(crate) fn operation_speed(&self) -> Option<file_operations::Speed> {
        let shown = self.following.presentation.as_ref()?;
        if shown.status.as_ref()?.id() != self.operation()?.id() {
            return None;
        }
        shown.speed
    }

    pub(crate) fn operation_backlog(&self) -> &str {
        self.following
            .presentation
            .as_ref()
            .map_or("", |shown| shown.backlog.as_str())
    }
    pub(crate) fn retire_following(&mut self) {
        let old = std::mem::replace(&mut self.following, OperationFollow::new());
        self.retired.push(old, INLINE_ITEMS + 1);
        let status = self.operation.take();
        self.retired.push(status, INLINE_ITEMS + 1);
    }

    #[cfg(test)]
    pub(super) fn operations_ended(&mut self, ended: Arc<Ended>) -> Vec<PanelFollow> {
        let receipt = self.capture_operation_receipt(Instant::now());
        let ids: std::collections::HashSet<_> =
            ended.operations.iter().map(|(id, _)| *id).collect();
        self.accept_operation_ends(receipt, Some(ended), |id| ids.contains(&id))
    }
}
