//! Finding who uses files and folders, watching whether they still do, and
//! freeing them (DESIGN.md: Unlock). `core::unlock` decides what to free.

mod find;
mod free;

pub(in crate::app) use free::free_as_administrator;

use crate::core::unlock::{Asked, Found, Lock, Order, Process, Purpose, Refusal};
use crate::core::work::{Replacement, Retirement, Waiting};
use crate::win::wake::OpenWaker;
use crate::win::work::Task;
use gozler_fileops::{OperationId, Request};
use std::collections::VecDeque;
use std::time::Instant;

/// Who asks for a search. Each has a slot of its own, so the person's
/// question never replaces the search that a stopped delete waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Asker {
    /// The Unlock command.
    Command,
    /// A delete or move that stopped.
    Operation(OperationId),
    /// The open dialog, after a press.
    Dialog,
}

impl Asker {
    fn slot(self) -> usize {
        match self {
            Asker::Command => 0,
            Asker::Operation(_) => 1,
            Asker::Dialog => 2,
        }
    }
}

pub(in crate::app) struct Search {
    pub(in crate::app) asker: Asker,
    pub(in crate::app) purpose: Purpose,
    pub(in crate::app) asked: Asked,
}

pub(in crate::app) struct Answer {
    pub(in crate::app) asker: Asker,
    pub(in crate::app) purpose: Purpose,
    pub(in crate::app) asked: Asked,
    pub(in crate::app) found: Found,
    /// The stopped delete or move again, for what it left.
    pub(in crate::app) again: Option<Request>,
}

pub(in crate::app) enum Job {
    Here(Order),
    /// In a copy of the window that runs as administrator, which Windows asks
    /// the person about once for all of them.
    AsAdministrator(Vec<Order>),
}

pub(in crate::app) struct Work {
    searches: [Task<Search, Answer>; 3],
    /// The stopped deletes and moves that wait for the search of an earlier
    /// one, because the report of each waits for its own.
    stopped: VecDeque<Search>,
    watching: Task<Vec<(Process, Lock)>, Vec<bool>>,
    freeing: Task<Job, Result<(), Refusal>>,
}

impl Work {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            searches: std::array::from_fn(|_| {
                Task::new(waker.clone(), Replacement::Cancel, find::find)
                    .with_size(|search: &Search| search.asked.size())
            }),
            stopped: VecDeque::new(),
            watching: Task::new(
                waker.clone(),
                Replacement::Cancel,
                |watched: Vec<(Process, Lock)>, _, cancel| find::still_used(&watched, cancel),
            )
            .held(),
            freeing: Task::shell(
                waker,
                Replacement::Finish,
                |job, session, _worker, cancel| free::free(session, job, cancel),
            ),
        }
    }

    pub(in crate::app) fn search(&mut self, search: Search) {
        let task = &mut self.searches[search.asker.slot()];
        if matches!(search.asker, Asker::Operation(_)) && task.is_running() {
            self.stopped.push_back(search);
        } else {
            task.replace(search);
        }
    }

    /// The answers to the command and to a stopped operation, which open the
    /// dialog.
    pub(in crate::app) fn take_answers(&mut self) -> Vec<Answer> {
        let answers = (self.searches[..2].iter_mut())
            .filter_map(|search| search.take().map(|(_, answer)| answer))
            .collect();
        if !self.searches[1].is_running()
            && let Some(next) = self.stopped.pop_front()
        {
            self.searches[1].replace(next);
        }
        answers
    }

    /// The answer to the open dialog.
    pub(in crate::app) fn take_again(&mut self) -> Option<Answer> {
        self.searches[2].take().map(|(_, answer)| answer)
    }

    /// How the Unlock command waits for its answer.
    pub(super) fn waiting(&self, now: Instant) -> Option<Waiting> {
        self.searches[0].waiting(now)
    }

    pub(super) fn cancel_command(&mut self) {
        self.searches[0].cancel();
    }

    /// Asks which of `watched` are still used, unless the last question has
    /// no answer yet.
    pub(in crate::app) fn watch(&mut self, watched: Vec<(Process, Lock)>) {
        if !self.watching.is_running() {
            self.watching.replace(watched);
        }
    }

    pub(in crate::app) fn take_watched(&mut self) -> Option<Vec<bool>> {
        self.watching.take().map(|(_, still)| still)
    }

    pub(in crate::app) fn free(&mut self, job: Job) {
        self.freeing.replace(job);
    }

    pub(in crate::app) fn take_freed(&mut self) -> Option<Result<(), Refusal>> {
        // The step of a dialog that closed ends in its own time, and its
        // answer says nothing about this dialog's.
        let (id, freed) = self.freeing.take()?;
        self.freeing.is_current(id).then_some(freed)
    }

    /// A press changes what is watched, so an answer about it no longer fits.
    pub(in crate::app) fn stop_watching(&mut self) {
        self.watching.cancel();
    }

    /// The dialog closes: what still runs for it ends as soon as it can, and
    /// its answer no longer counts.
    pub(in crate::app) fn stop_dialog(&mut self) {
        self.searches[2].cancel();
        self.watching.cancel();
        self.freeing.cancel();
    }

    pub(super) fn tick(&mut self, now: Instant) -> bool {
        let mut active = self.freeing.tick(now).is_some();
        active |= self.watching.tick(now).is_some();
        for search in &mut self.searches {
            active |= search.tick(now).is_some();
        }
        active
    }

    pub(super) fn take_retired(&mut self) -> Retirement {
        let mut retired = self.freeing.take_retired();
        retired.append(self.watching.take_retired());
        for search in &mut self.searches {
            retired.append(search.take_retired());
        }
        retired
    }

    pub(super) fn close(&mut self) -> Retirement {
        self.stop_dialog();
        self.stopped.clear();
        let mut retired = self.freeing.close_delivery();
        retired.append(self.watching.close_delivery());
        for search in &mut self.searches {
            search.cancel();
            retired.append(search.close_delivery());
        }
        retired
    }
}
