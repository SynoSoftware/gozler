use super::Job;
use super::find::is_running;
use crate::app::work::elevated::run_copy;
use crate::app::work::shell::read_capped;
use crate::core::startup::UNLOCK_ARGUMENT;
use crate::core::unlock::{ACCESS_DENIED, FILE_NOT_FOUND, Order, Refusal, SHARING_VIOLATION, Way};
use crate::win::shell::{Session, refused};
use crate::win::{Hwnd, programs};
use gozler_client::CancelToken;
use gozler_winfs::WinError;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(100);

/// How long a program that asked nothing may take to let go of its files
/// before it comes to the front, because its question can be inside its own
/// window, where Windows does not see it.
const QUIET: Duration = Duration::from_secs(1);

/// How long after its question a program that still answers may stay open
/// before that means Cancel. Until then it can be saving.
const KEPT_OPEN: Duration = Duration::from_secs(3);

/// How long the files of a program may stay in use after its windows closed.
const AFTER_WINDOWS: Duration = Duration::from_secs(5);

const END_WAIT: Duration = Duration::from_secs(5);
const STOP_WAIT: Duration = Duration::from_secs(30);

const INVALID_HANDLE: u32 = 6;
const INVALID_DATA: u32 = 13;
/// `ERROR_CANCELLED`, with which the administrator copy says that the person
/// kept a program open.
const CANCELLED: u32 = 1223;

/// The largest file of orders that the administrator copy reads.
const MOST_ORDERS: u64 = 64 << 20;

pub(super) fn free(session: &Session, job: Job, cancel: &CancelToken) -> Result<(), Refusal> {
    let orders = match job {
        Job::Here(order) => return carry_out(&order, &|| cancel.is_cancelled()),
        Job::AsAdministrator(orders) => orders,
    };
    let text = serde_json::to_string(&orders).expect("orders are plain data");
    match run_copy(session, UNLOCK_ARGUMENT, &text, cancel) {
        Ok(0) => Ok(()),
        Ok(CANCELLED) => Err(Refusal::Cancelled),
        Ok(code) => Err(Refusal::Failed(code)),
        Err(error) if refused(&error) => Err(Refusal::Declined),
        Err(error) => Err(Refusal::Failed(
            error
                .raw_os_error()
                .map_or(INVALID_DATA, |code| code as u32),
        )),
    }
}

/// The administrator copy: carries out the orders in `file`, and gives the
/// exit code, 0 or the Windows error code of the first refusal. A program
/// that the person keeps open stops the rest, and so does the window, which
/// deletes `file` when the person cancels.
pub(in crate::app) fn free_as_administrator(file: &Path) -> i32 {
    let orders = read_capped(file, MOST_ORDERS).and_then(|text| {
        serde_json::from_slice::<Vec<Order>>(&text)
            .map_err(|_| io::Error::from_raw_os_error(INVALID_DATA as i32))
    });
    let orders = match orders {
        Ok(orders) => orders,
        Err(error) => return error.raw_os_error().unwrap_or(INVALID_DATA as i32),
    };
    let stopped = || !file.exists();
    let mut result = 0;
    for order in orders {
        if stopped() {
            return CANCELLED as i32;
        }
        match carry_out(&order, &stopped) {
            Ok(()) => {}
            Err(Refusal::Cancelled | Refusal::Declined) => return CANCELLED as i32,
            Err(Refusal::Failed(code)) if result == 0 => result = code as i32,
            Err(Refusal::Failed(_)) => {}
        }
    }
    result
}

fn carry_out(order: &Order, stopped: &dyn Fn() -> bool) -> Result<(), Refusal> {
    if !is_running(&order.process) {
        return Ok(());
    }
    // It fails without administrator rights, and the person's own programs
    // need none.
    let _ = gozler_winfs::enable_debug_privilege();
    let failed = |error: WinError| Refusal::Failed(error.code);
    match order.way {
        Way::Close => close(order, stopped),
        Way::Unlock => unlock(order).map_err(failed),
        Way::Stop => (order.services.iter())
            .try_for_each(|name| gozler_winfs::stop_service(name, STOP_WAIT))
            .map_err(failed),
        Way::End => gozler_winfs::end_program(order.process.id, &order.process.image, END_WAIT)
            .map_err(failed),
    }
}

/// Whether the program still has one of the files, as far as its handles
/// tell; a program that runs from one has it until it ends.
fn holds_any(order: &Order) -> bool {
    is_running(&order.process)
        && order.files.iter().any(|file| {
            file.handles.is_empty()
                || (file.handles.iter())
                    .any(|&value| gozler_winfs::still_open(order.process.id, value, &file.path))
        })
}

/// Asks the program's windows to close and waits, without a limit, for the
/// person to answer what the program asks. A window that stays open after its
/// question means that the person cancelled.
fn close(order: &Order, stopped: &dyn Fn() -> bool) -> Result<(), Refusal> {
    let asked = programs::windows_of(order.process.id);
    if asked.is_empty() {
        return Err(Refusal::Failed(SHARING_VIOLATION));
    }
    for window in &asked {
        if !programs::ask_to_close(*window) {
            return Err(Refusal::Failed(ACCESS_DENIED));
        }
    }
    let started = Instant::now();
    let mut brought_forward = false;
    let mut questioned = false;
    // Since when a window is open and answers without a question, and since
    // when none is open.
    let mut answered: Option<Instant> = None;
    let mut closed: Option<Instant> = None;
    while holds_any(order) {
        if stopped() {
            return Err(Refusal::Cancelled);
        }
        let open: Vec<Hwnd> = (programs::windows_of(order.process.id).into_iter())
            .filter(|window| asked.contains(window))
            .collect();
        let question = open.iter().find(|window| !window.is_enabled());
        if let Some(window) = question {
            questioned = true;
            answered = None;
            if !brought_forward {
                brought_forward = true;
                programs::bring_forward(*window);
            }
        } else if let Some(window) = open.first() {
            // A program that saves on the thread of its window answers
            // nothing meanwhile.
            if !programs::answers(*window) {
                answered = None;
            } else if questioned && answered.get_or_insert_with(Instant::now).elapsed() >= KEPT_OPEN
            {
                return Err(Refusal::Cancelled);
            }
            if !brought_forward && started.elapsed() >= QUIET {
                brought_forward = true;
                programs::bring_forward(*window);
            }
        } else if closed.get_or_insert_with(Instant::now).elapsed() >= AFTER_WINDOWS {
            return Err(Refusal::Failed(SHARING_VIOLATION));
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

/// Closes the program's handles to the files. Those that are not known, it
/// finds first.
fn unlock(order: &Order) -> Result<(), WinError> {
    let id = order.process.id;
    let mut handles: BTreeMap<usize, Vec<u16>> = BTreeMap::new();
    let mut result = Ok(());
    for file in &order.files {
        if !file.handles.is_empty() {
            handles.extend((file.handles.iter()).map(|&value| (value, file.path.clone())));
            continue;
        }
        match gozler_winfs::handles_to(id, &file.path) {
            // It holds the file in a way that has no handle, such as a loaded
            // library, which only its end frees.
            Ok(found) if found.is_empty() => {
                result = result.and(Err(WinError {
                    code: SHARING_VIOLATION,
                    context: "unlock (no handle)",
                }));
            }
            Ok(found) => {
                handles.extend((found.into_iter()).map(|handle| (handle.value, handle.path)));
            }
            Err(error) => result = result.and(Err(error)),
        }
    }
    for (value, path) in handles {
        match gozler_winfs::close_handle(id, value, &path) {
            Ok(()) => {}
            // The program closed it itself in the meantime.
            Err(error) if matches!(error.code, FILE_NOT_FOUND | INVALID_HANDLE) => {}
            Err(error) => result = result.and(Err(error)),
        }
    }
    if is_running(&order.process) {
        result
    } else {
        Ok(())
    }
}
