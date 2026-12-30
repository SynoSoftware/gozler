//! Looks up the folder that a Windows file dialog opens at. It can be on a
//! server that does not answer, so the lookup runs on a worker while the
//! window goes on.

use crate::core::work::BUSY;
use crate::win::Hwnd;
use crate::win::present;
use crate::win::shell::{Session, StartFolder};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_QS_PAINT,
    PM_QS_POSTMESSAGE, PM_QS_SENDMESSAGE, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_HOTKEY,
    QS_PAINT, QS_POSTMESSAGE, QS_SENDMESSAGE, QS_TIMER, WM_QUIT,
};

/// Whether a lookup runs. Only one does, so repeated presses do not each
/// leave a thread waiting for the same server.
static RUNS: AtomicBool = AtomicBool::new(false);

/// The folder `path`; `None` when it does not exist, when no answer came
/// within [`BUSY`], or while an earlier lookup still waits for its server.
///
/// It dispatches the thread's messages with `owner` disabled, as the dialog
/// that follows does, so the caller holds no borrow across it (DESIGN.md:
/// window rule 1). The person's input stays in the queue for that dialog, so
/// a second press opens no second one.
pub(in crate::win) fn find(owner: Hwnd, path: &str) -> Option<StartFolder> {
    if RUNS.swap(true, Ordering::AcqRel) {
        return None;
    }
    let path = path.to_owned();
    let lookup = super::spawn(move |worker| {
        let folder = StartFolder::find(&path, &Session::new(worker), worker);
        RUNS.store(false, Ordering::Release);
        folder
    });
    let ended = {
        let _modal = present::modal_loop();
        // Not `set_enabled`, which has the presenter draw the window again.
        // SAFETY: plain values; a window that closed meanwhile is no error.
        let was_disabled = unsafe { EnableWindow(owner.0, false) }.as_bool();
        let ended = dispatch_until(HANDLE(lookup.as_raw_handle()));
        if !was_disabled {
            // SAFETY: as above.
            let _ = unsafe { EnableWindow(owner.0, true) };
        }
        ended
    };
    if !ended {
        return None;
    }
    lookup.join().ok().flatten()
}

/// Dispatches every message but input until `thread` ends, and gives whether
/// it did within [`BUSY`]. A `WM_QUIT` ends it too, and is posted again for
/// the loop under it.
fn dispatch_until(thread: HANDLE) -> bool {
    let deadline = Instant::now() + BUSY;
    let mut message = MSG::default();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        // SAFETY: the caller keeps the thread's handle open; `message` is a
        // local that PeekMessageW fills in before it is read.
        unsafe {
            let wake = MsgWaitForMultipleObjectsEx(
                Some(&[thread]),
                left.as_millis().max(1) as u32,
                QS_POSTMESSAGE | QS_TIMER | QS_HOTKEY | QS_PAINT | QS_SENDMESSAGE,
                MWMO_INPUTAVAILABLE,
            );
            if wake == WAIT_OBJECT_0 {
                return true;
            }
            let taken = PM_REMOVE | PM_QS_POSTMESSAGE | PM_QS_PAINT | PM_QS_SENDMESSAGE;
            if PeekMessageW(&mut message, None, 0, 0, taken).as_bool() {
                if message.message == WM_QUIT {
                    PostQuitMessage(message.wParam.0 as i32);
                    return false;
                }
                DispatchMessageW(&message);
            }
        }
    }
}
