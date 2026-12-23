//! Which share a network drive's letter is mapped to.

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NOT_CONNECTED, NO_ERROR};
use windows_sys::Win32::NetworkManagement::WNet::WNetGetConnectionW;

use crate::error::WinError;
use crate::util::{from_wide_nul, to_wide_nul};

/// The share that drive `letter` is mapped to, such as `\\nas\media`; `None`
/// for a letter that is no network drive. Windows answers from its list of
/// connections and does not ask the server.
///
/// # Errors
///
/// Windows could not say, as for a remembered drive that is not connected.
pub fn mapped_share(letter: char) -> Result<Option<String>, WinError> {
    let drive = to_wide_nul(&format!("{letter}:"));
    let mut share = vec![0u16; 260];
    loop {
        let mut length = share.len() as u32;
        // SAFETY: `drive` is NUL-terminated, and `share` is writable for the
        // `length` units that the call is told.
        let code = unsafe { WNetGetConnectionW(drive.as_ptr(), share.as_mut_ptr(), &mut length) };
        match code {
            NO_ERROR => return Ok(Some(from_wide_nul(&share))),
            ERROR_NOT_CONNECTED => return Ok(None),
            ERROR_MORE_DATA if length as usize > share.len() => {
                share = vec![0u16; length as usize];
            }
            code => {
                return Err(WinError {
                    code,
                    context: "WNetGetConnectionW",
                });
            }
        }
    }
}
