//! Carries out Retry, Replace and Keep both of the File operations page
//! (DESIGN.md: What the queue and its failed files say). What is asked and
//! what runs again is decided in [`crate::core::file_operations::retries`].

use super::{Hwnd, MainWindow, ModalStep, Words, win};
use crate::app::work::unlock::{Asker, Search};
use crate::core::captions::Question;
use crate::core::file_operations::retries::{Chosen, Retrial};
use crate::core::unlock::{Asked, Purpose};
use crate::core::work::Retirement;
use gozler_fileops::Retry;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

impl MainWindow {
    /// A press of `how` on `files`. One that comes while the press before it
    /// is not in the queue yet does nothing, so a double-click asks once.
    pub(super) fn press_retry(&self, files: Chosen, how: Retry) {
        let Some(operations) = self.file_operations.get() else {
            return;
        };
        let local = operations.local_drives();
        let mut work = self.created().work.borrow_mut();
        if !work.retry.is_preparing() && !work.unlock.searches_for_retry() {
            work.retry.prepare((files, how, local));
        }
    }

    /// Goes on with the press whose files are known now.
    pub(super) fn take_retrial(&self, hwnd: Hwnd) {
        let retrial = self.created().work.borrow_mut().retry.take();
        let Some(retrial) = retrial else {
            return;
        };
        let question = {
            let (model, numbers) = (self.model.borrow(), self.numbers.borrow());
            retrial.question(&Words {
                strings: model.strings(),
                numbers: &*numbers,
                windows: &|code| win::error_text(&std::io::Error::from_raw_os_error(code as i32)),
            })
        };
        match question {
            Some(question) => self.defer(hwnd, ModalStep::Retry(retrial, question)),
            None => self.start_retry(retrial),
        }
    }

    pub(super) fn ask_retry(&self, hwnd: Hwnd, retrial: Arc<Retrial>, question: &Question) {
        if win::dialog::ask(hwnd, question) {
            return self.start_retry(retrial);
        }
        let files = usize::try_from(retrial.count()).unwrap_or(usize::MAX);
        let mut retired = Retirement::default();
        retired.push(retrial, files);
        self.created().work.borrow_mut().retire(retired);
    }

    /// Runs `retrial` again. When a program can hold some of its files, the
    /// search for those programs comes first, and [`MainWindow::unlock`] goes
    /// on from its answer.
    fn start_retry(&self, retrial: Arc<Retrial>) {
        if retrial.held().len() == 0 {
            return self.run_retry(retrial, HashSet::new());
        }
        self.created().work.borrow_mut().unlock.search(Search {
            asker: Asker::Retry,
            purpose: Purpose::Retry(Arc::clone(&retrial)),
            asked: Asked::Retry(retrial),
        });
    }

    /// Hands the files of `retrial` to the queue, except those at `kept`.
    pub(super) fn run_retry(&self, retrial: Arc<Retrial>, kept: HashSet<PathBuf>) {
        if let Some(operations) = self.file_operations.get() {
            operations.retry(retrial, kept);
        }
    }
}
