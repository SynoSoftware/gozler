//! Accepted service-setting and rebuild writes run to completion without owning a UI HWND.

use crate::app::include::{Elevated, NotSaved};
use crate::core::startup::{REBUILD_ARGUMENT, RETRY_ARGUMENT, SAVE_ARGUMENT};
use crate::core::work::{Replacement, Retirement, Waiting};
use crate::win;
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task};
use gozler_client::CancelToken;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::time::Instant;

/// Windows' `ERROR_GEN_FAILURE`, for an error without a code of its own.
const ERROR_GEN_FAILURE: u32 = 31;

/// How long the wait for a copy goes on before it looks for a cancel again.
const CANCEL_MS: u32 = 100;

pub(in crate::app) struct Saves {
    task: Option<Task<Elevated, Result<(), NotSaved>>>,
}

impl Saves {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            task: Some(Task::shell(
                waker,
                Replacement::Finish,
                |job, session, _worker, _cancel: &CancelToken| run(session, &job),
            )),
        }
    }

    pub(in crate::app) fn start(&mut self, job: Elevated) -> bool {
        let Some(task) = &mut self.task else {
            return false;
        };
        if task.is_running() {
            return false;
        }
        task.replace(job);
        true
    }

    pub(in crate::app) fn take(&mut self) -> Option<Result<(), NotSaved>> {
        self.task.as_mut()?.take().map(|(_, answer)| answer)
    }

    pub(in crate::app) fn waiting(&self, now: Instant) -> Option<Waiting> {
        self.task.as_ref()?.waiting(now)
    }

    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.task
            .as_mut()
            .is_some_and(|task| task.tick(now).is_some())
    }

    pub(in crate::app) fn take_retired(&mut self) -> Retirement {
        self.task
            .as_mut()
            .map(Task::take_retired)
            .unwrap_or_default()
    }

    pub(super) fn close(&mut self) -> impl FnOnce(&OffThread) + Send + 'static {
        let task = self.task.take();
        move |worker| {
            if let Some(task) = task {
                task.finish_current(worker);
            }
        }
    }
}

/// Runs `job` in a copy of the window that runs as administrator, and waits
/// for it.
fn run(session: &crate::win::shell::Session, job: &Elevated) -> Result<(), NotSaved> {
    let failed = |error: &io::Error| NotSaved::Failed(win::error_text(error));
    let ran = match job {
        Elevated::Save(changes) => {
            let text = serde_json::to_string(changes).expect("the settings are plain data");
            // An accepted save runs to its end.
            run_copy(session, SAVE_ARGUMENT, &text, &CancelToken::default())
        }
        Elevated::Rebuild => run_and_wait(session, REBUILD_ARGUMENT),
    };
    match ran {
        Ok(0) => Ok(()),
        Ok(code) => Err(failed(&io::Error::from_raw_os_error(code as i32))),
        Err(error) if win::shell::refused(&error) => Err(NotSaved::Declined),
        Err(error) => Err(failed(&error)),
    }
}

/// Runs a copy of the window as administrator with `argument` and a file that
/// holds `text`, waits for it and gives its exit code. The file lives until
/// the copy ends or `cancel` is set, so a copy that can wait for a person
/// looks whether it is still there.
pub(super) fn run_copy(
    session: &crate::win::shell::Session,
    argument: &str,
    text: &str,
    cancel: &CancelToken,
) -> io::Result<u32> {
    let file = std::env::temp_dir().join(format!(
        "gozler-{}-{}.json",
        argument.trim_start_matches('-'),
        std::process::id()
    ));
    let ran = std::fs::write(&file, text)
        .and_then(|()| std::env::current_exe())
        .and_then(|program| {
            let arguments = format!("{argument} \"{}\"", file.display());
            let copy =
                session.start_as_administrator(&program.display().to_string(), &arguments)?;
            loop {
                if let Some(code) = copy.wait(CANCEL_MS)? {
                    return Ok(code);
                }
                if cancel.is_cancelled() {
                    let _ = std::fs::remove_file(&file);
                }
            }
        });
    let _ = std::fs::remove_file(&file);
    ran
}

/// Starts the process that runs the files of a retry as administrator, once
/// the person allowed it, and gives it `key`. The queue calls this on a thread
/// of its own, and Windows' question needs a shell session, so another thread
/// asks it.
pub(super) fn start_retry(key: &str) -> Result<OwnedHandle, u32> {
    let arguments = format!("{RETRY_ARGUMENT} {key}");
    let started = win::work::spawn(move |worker| {
        let program = std::env::current_exe()?;
        win::shell::Session::new(worker)
            .start_as_administrator(&program.display().to_string(), &arguments)
    })
    .join()
    .unwrap_or_else(|_| Err(io::Error::other("the thread that asks Windows ended")));
    started.map(OwnedHandle::from).map_err(|error| {
        let code = error.raw_os_error().map(|code| code as u32);
        code.unwrap_or(ERROR_GEN_FAILURE)
    })
}

fn run_and_wait(session: &crate::win::shell::Session, arguments: &str) -> io::Result<u32> {
    let program = std::env::current_exe()?;
    session.run_as_administrator_and_wait(&program.display().to_string(), arguments)
}
