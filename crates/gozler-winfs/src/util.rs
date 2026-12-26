//! Small UTF-16 <-> Rust string helpers for the Win32 boundary.
//!
//! NTFS names are handled as bytes by `gozler-core`, so lossy decoding here
//! only touches short, well-formed system strings (volume GUID paths,
//! filesystem names, mount points).

/// Encodes `s` as a NUL-terminated UTF-16 buffer for a `PCWSTR`.
pub(crate) fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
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
