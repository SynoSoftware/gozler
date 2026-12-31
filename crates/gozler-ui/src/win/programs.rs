//! The windows of other programs, which Unlock asks to close (DESIGN.md:
//! Unlock).

use super::Hwnd;
use super::instance::process_id;
use std::collections::HashSet;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GetLastActivePopup, GetShellWindow,
    GetWindow, GetWindowLongPtrW, IsIconic, SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW,
    ShowWindowAsync, WM_CLOSE, WM_NULL, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, w};

/// The classes of the taskbars and the desktop, which belong to the same
/// process as File Explorer's folders and never close.
const SHELL: [&str; 4] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
];

const ANSWER_MS: u32 = 200;

/// The processes that have a window a person can close.
pub(crate) fn with_windows() -> HashSet<u32> {
    closable().into_iter().map(program_of).collect()
}

/// The windows of `process` that a person can close.
pub(crate) fn windows_of(process: u32) -> Vec<Hwnd> {
    let mut windows = closable();
    windows.retain(|window| program_of(*window) == process);
    windows
}

/// The process that draws the taskbar and the desktop.
pub(crate) fn shell() -> Option<u32> {
    // SAFETY: no arguments.
    let window = unsafe { GetShellWindow() };
    (!window.is_invalid()).then(|| process_id(Hwnd(window)))
}

/// The process whose program a person sees in `window`. Windows shows a Store
/// app inside a frame that belongs to a process of its own.
fn program_of(window: Hwnd) -> u32 {
    let app = (window.is_class("ApplicationFrameWindow")).then(|| {
        let class = w!("Windows.UI.Core.CoreWindow");
        // SAFETY: plain values and a literal; no title means any.
        unsafe { FindWindowExW(Some(window.0), None, class, PCWSTR::null()) }
    });
    process_id(app.and_then(Result::ok).map_or(window, Hwnd))
}

fn closable() -> Vec<Hwnd> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector that `closable` passed, alive while
        // EnumWindows runs.
        unsafe { (*(found.0 as *mut Vec<Hwnd>)).push(Hwnd(window)) };
        BOOL(1)
    }
    let mut found: Vec<Hwnd> = Vec::new();
    // SAFETY: the callback writes only to `found`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut found as isize)) };
    found.retain(|window| {
        window.is_visible() && is_on_its_own(*window) && !SHELL.iter().any(|c| window.is_class(c))
    });
    found
}

/// Whether `window` is a program's window, not a dialog or a tool window of
/// one.
fn is_on_its_own(window: Hwnd) -> bool {
    // SAFETY: plain values; a window without an owner is an error here.
    let (owner, style) = unsafe {
        (
            GetWindow(window.0, GW_OWNER),
            GetWindowLongPtrW(window.0, GWL_EXSTYLE),
        )
    };
    owner.is_err() && style as u32 & WS_EX_TOOLWINDOW.0 == 0
}

/// Asks `window` to close, as its Close button does; whether Windows let the
/// question through, which it refuses to a program with more rights.
pub(crate) fn ask_to_close(window: Hwnd) -> bool {
    window.post(WM_CLOSE)
}

/// Whether `window` handles messages now. It waits for that a moment, so it
/// runs off the window's thread.
pub(crate) fn answers(window: Hwnd) -> bool {
    // SAFETY: plain values; WM_NULL does nothing.
    let answered = unsafe {
        SendMessageTimeoutW(
            window.0,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            ANSWER_MS,
            None,
        )
    };
    answered.0 != 0
}

/// Brings `window` to the front, or the question it asks. A minimized window
/// is restored first, because it can ask inside itself, and restoring it also
/// shows the dialogs that it owns.
pub(crate) fn bring_forward(window: Hwnd) {
    // SAFETY: plain values; the call does not wait for the other program,
    // which can be busy.
    unsafe {
        if IsIconic(window.0).as_bool() {
            let _ = ShowWindowAsync(window.0, SW_RESTORE);
        }
    }
    // SAFETY: plain values; the window itself when it has no popup.
    Hwnd(unsafe { GetLastActivePopup(window.0) }).set_foreground();
}
