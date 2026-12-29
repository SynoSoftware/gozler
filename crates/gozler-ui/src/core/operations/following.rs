//! The canonical follower moves through one pass; its immutable presentation
//! stays available while the next snapshot is being processed.

use super::*;
use crate::core::panel::PanelKeeps;
use crate::core::search_list::Ended;
use crate::core::work::INLINE_ITEMS;
use gozler_fileops::Taken;
use std::collections::LinkedList;

pub(crate) enum FollowChange {
    Started(OperationId, Source),
    Submitted(OperationId),
    Reported(OperationId),
    Page(file_operations::page::Change),
}

pub(crate) struct Presentation {
    pub(crate) status: Option<StatusOperation>,
    pub(crate) speed: Option<Speed>,
    pub(crate) progress: OperationProgress,
    pub(crate) caption: Option<Caption>,
    pub(crate) warnings: Vec<Warning>,
    /// Work goes on by itself, so more files can fail.
    pub(crate) runs: bool,
    pub(crate) backlog: String,
    /// The File operations page, while it is open.
    pub(crate) page: Option<file_operations::page::Sheet>,
    reports: HashMap<OperationId, Operation>,
    ended: HashSet<OperationId>,
}

impl Presentation {
    pub(crate) fn report(&self, id: OperationId) -> Option<&Operation> {
        self.reports.get(&id)
    }

    pub(crate) fn outcome(&self, id: OperationId) -> Option<Arc<Outcome>> {
        let State::Ended(outcome) = &self.report(id)?.state else {
            return None;
        };
        Some(Arc::clone(outcome))
    }

    pub(crate) fn has_ended(&self, id: OperationId) -> bool {
        self.ended.contains(&id)
    }
}

pub(crate) struct Following {
    pub(crate) operations: Operations,
    pub(crate) snapshot: Arc<[Operation]>,
    pub(crate) taken: Arc<Taken>,
    pub(crate) local: Arc<LocalDrives>,
    pub(crate) received: bool,
    pub(crate) changes: LinkedList<FollowChange>,
    pub(crate) prior: Option<StatusOperation>,
    pub(crate) now: Instant,
    pub(crate) strings: Strings,
    pub(crate) keepers: Option<Keepers>,
    pub(crate) version: u64,
    pub(crate) job_moment: u64,
}

pub(crate) struct Followed {
    pub(crate) operations: Operations,
    pub(crate) presentation: Arc<Presentation>,
    pub(crate) ended: Option<Arc<Ended>>,
    pub(in crate::core) seen: Seen,
    pub(crate) release: Option<Release>,
    pub(crate) version: u64,
    pub(crate) job_moment: u64,
}

pub(crate) struct Reporting {
    pub(crate) operation: Operation,
    pub(crate) strings: Strings,
}

pub(crate) struct PreparedFailure {
    pub(crate) id: OperationId,
    pub(crate) outcome: Arc<Outcome>,
    pub(crate) strings: Strings,
    pub(crate) failure: Option<Failure>,
}

impl Reporting {
    pub(crate) fn items(&self) -> usize {
        1 + operation_items(&self.operation)
    }

    pub(crate) fn run(
        self,
        numbers: &dyn Numbers,
        windows_text: &dyn Fn(u32) -> String,
    ) -> PreparedFailure {
        let State::Ended(outcome) = self.operation.state else {
            unreachable!("a retained report belongs to an ended operation");
        };
        let failure = file_operations::failure(
            &self.strings,
            numbers,
            &self.operation.request,
            &outcome,
            windows_text,
        );
        PreparedFailure {
            id: self.operation.id,
            outcome,
            strings: self.strings,
            failure,
        }
    }
}

pub(crate) struct Keepers {
    pub(crate) searches: [Option<Arc<HashSet<OperationId>>>; 3],
    pub(crate) panels: PanelKeeps,
}

impl Keepers {
    fn contains(&self, id: OperationId) -> bool {
        self.searches
            .iter()
            .flatten()
            .any(|kept| kept.contains(&id))
            || self.panels.contains(id)
    }

    fn items(&self) -> usize {
        self.searches
            .iter()
            .flatten()
            .map(|kept| kept.len())
            .sum::<usize>()
            + self.panels.items()
    }
}

pub(crate) struct Release {
    pub(crate) keepers: Keepers,
    pub(crate) ids: Vec<OperationId>,
    pub(crate) next: usize,
}

fn operation_items(operation: &Operation) -> usize {
    let sources = match &*operation.request {
        Request::Copy { sources, .. }
        | Request::Move { sources, .. }
        | Request::Delete { sources } => sources.len(),
        Request::Rename { entries, .. } => entries.len(),
        Request::NewFolder { .. } | Request::Synchronize { .. } => 1,
    };
    sources
        + match &operation.state {
            State::Ended(outcome) => outcome.listed.len(),
            State::Running(running) => running.failures.len(),
            _ => 0,
        }
}

impl Operations {
    pub(super) fn items(&self) -> usize {
        let mut items =
            self.phases.len() + self.sources.len() + self.reports.len() + self.meters.len();
        if items <= INLINE_ITEMS {
            for operation in self.reports.values() {
                items = items.saturating_add(operation_items(operation));
                if items > INLINE_ITEMS {
                    break;
                }
            }
        }
        items
    }
}

impl Following {
    pub(crate) fn items(&self) -> usize {
        let mut items = self.operations.items()
            + self.snapshot.len()
            + self.changes.len()
            + self.taken.len()
            + self.keepers.as_ref().map_or(0, Keepers::items);
        if items <= INLINE_ITEMS {
            for operation in &*self.snapshot {
                items = items.saturating_add(operation_items(operation));
                if items > INLINE_ITEMS {
                    break;
                }
            }
        }
        items
    }

    pub(crate) fn run(
        mut self,
        numbers: &dyn Numbers,
        windows_text: &dyn Fn(u32) -> String,
    ) -> Followed {
        let prior_speed = self
            .prior
            .as_ref()
            .and_then(|operation| self.operations.speed(operation.id()));
        self.operations.know_drives(&self.local);
        let mut queue = Vec::new();
        for change in self.changes {
            match change {
                FollowChange::Started(id, source) => self.operations.started(id, source),
                FollowChange::Submitted(id) => self.operations.submitted(id),
                FollowChange::Reported(id) => {
                    queue.extend(self.operations.reported(id));
                }
                FollowChange::Page(change) => {
                    self.operations.change_page(change, &self.snapshot);
                }
            }
        }
        let release = self.keepers.map(|keepers| {
            let ids = self
                .operations
                .kept()
                .filter(|id| !keepers.contains(*id))
                .collect();
            Release {
                keepers,
                ids,
                next: 0,
            }
        });
        let mut seen = if self.received {
            self.operations.accept(&self.snapshot, self.now)
        } else {
            Seen {
                queue: Vec::new(),
                dialogs: Vec::new(),
                sources: Vec::new(),
                ended: Vec::new(),
                failing: Vec::new(),
            }
        };
        queue.append(&mut seen.queue);
        seen.queue = queue;
        let work = file_operations::retries::split(&self.snapshot);
        let ended = (!seen.ended.is_empty()).then(|| {
            Arc::new(Ended {
                operations: std::mem::take(&mut seen.ended),
                in_queue: work.iter().map(|operation| operation.id).collect(),
                taken: Arc::clone(&self.taken),
            })
        });
        let counts_changed = self.received && self.operations.record(&work, self.now);
        let status = self.operations.status(&work);
        let speed = status
            .as_ref()
            .and_then(|operation| self.operations.speed(operation.id()));
        let progress = OperationProgress {
            status_changed: status != self.prior || counts_changed || speed != prior_speed,
            taskbar: file_operations::taskbar(&self.snapshot),
            polls: work
                .iter()
                .any(|operation| matches!(operation.state, State::Running(_)))
                || self.operations.page.has_new(&work),
        };
        let backlog = status.as_ref().map_or_else(String::new, |operation| {
            self.operations.backlog(&self.strings, numbers, operation)
        });
        let words = Words {
            strings: &self.strings,
            numbers,
            windows: windows_text,
        };
        let (caption, warnings) = self.operations.captions(&words, &self.snapshot);
        let page = self.operations.sheet(&words, &self.snapshot);
        let presentation = Arc::new(Presentation {
            status,
            speed,
            progress,
            caption,
            warnings,
            runs: file_operations::unseen::runs(&self.snapshot),
            backlog,
            page,
            reports: self.operations.reports.clone(),
            ended: self
                .operations
                .phases
                .iter()
                .filter(|(_, phase)| phase.ended())
                .map(|(&id, _)| id)
                .collect(),
        });
        Followed {
            operations: self.operations,
            presentation,
            ended,
            seen,
            release,
            version: self.version,
            job_moment: self.job_moment,
        }
    }
}
