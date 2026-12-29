//! Works out what a press of Retry, Replace or Keep both runs again
//! (DESIGN.md: What the queue and its failed files say), because a list can
//! hold 100,000 files.

use crate::core::file_operations::retries::{Chosen, LocalDrives, Press};
use crate::core::work::{Replacement, Retirement, Waiting};
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task};
use gozler_client::CancelToken;
use gozler_fileops::Retry;
use std::sync::Arc;
use std::time::Instant;

type Pressed = (Chosen, Retry, Arc<LocalDrives>);

pub(in crate::app) struct Work {
    task: Task<Pressed, Press>,
}

impl Work {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            task: Task::new(waker, Replacement::Finish, prepare)
                .with_size(|(chosen, ..)| chosen.count()),
        }
    }

    pub(in crate::app) fn prepare(&mut self, pressed: Pressed) {
        self.task.replace(pressed);
    }

    /// Whether the files of the last press are not known yet.
    pub(in crate::app) fn is_preparing(&self) -> bool {
        self.task.is_running()
    }

    pub(in crate::app) fn take(&mut self) -> Option<Press> {
        self.task.take().map(|(_, press)| press)
    }

    pub(super) fn take_retired(&mut self) -> Retirement {
        self.task.take_retired()
    }

    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.task
            .tick(now)
            .is_some_and(|waiting| waiting != Waiting::Expired)
    }

    pub(super) fn close(&mut self) -> Retirement {
        self.task.cancel();
        self.task.close_delivery()
    }
}

fn prepare((chosen, how, local): Pressed, _worker: &OffThread, _cancel: &CancelToken) -> Press {
    Press::of(&chosen, how, &local)
}
