//! Small helpers for the Win32 boundary: UTF-16 <-> Rust strings, times, and
//! the event of an overlapped call.
//!
//! NTFS names are handled as bytes by `gozler-core`, so lossy decoding here
//! only touches short, well-formed system strings (volume GUID paths,
//! filesystem names, mount points).

use core::ptr;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE};

use crate::error::{WinError, last_error};

/// `wait` as a timeout for a Win32 wait, which never reads as `INFINITE`.
pub(crate) fn milliseconds(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis()).map_or(INFINITE - 1, |wait| wait.min(INFINITE - 1))
}

/// `time` as one number of 100 ns units.
pub(crate) fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// A new manual-reset event, not set, for an overlapped call or a signal.
pub(crate) fn event() -> Result<OwnedHandle, WinError> {
    // SAFETY: a manual-reset event with no name or security attributes.
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if event.is_null() {
        return Err(last_error("CreateEventW"));
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

/// Encodes `s` as a NUL-terminated UTF-16 buffer for a `PCWSTR`.
pub(crate) fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// `path`, which has no NUL, with the NUL that a `PCWSTR` ends with.
pub(crate) fn nul(path: &[u16]) -> Vec<u16> {
    path.iter().copied().chain(Some(0)).collect()
}

/// Decodes a wide buffer up to its first NUL into a `String` (lossy).
pub(crate) fn from_wide_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// The text at `text`.
///
/// # Safety
///
/// `text` points to UTF-16 units that end in NUL and stay live and unchanged
/// during the call.
pub(crate) unsafe fn text_at(text: *const u16) -> String {
    // SAFETY: the caller promises a NUL, and no unit after it is read.
    let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    // SAFETY: the `length` units before that NUL are live.
    String::from_utf16_lossy(unsafe { core::slice::from_raw_parts(text, length) })
}
