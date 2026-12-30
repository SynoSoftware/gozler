//! What the daemon learns of a pipe client and the ids it hands out: the
//! user the client runs as, by which the daemon caps the memory each user's
//! result snapshots take, and random ids that another user cannot guess.

use core::ptr;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle};

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::TOKEN_QUERY;
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;

use crate::caller::token_user;
use crate::elevation::open_process_token;
use crate::error::{WinError, last_error, status_error};
use crate::processes::open_process;

/// The bytes of the user SID of the process at the other end of the pipe
/// `handle`, a server end.
///
/// # Errors
///
/// [`WinError`] when the client's process or token cannot be read, as for a
/// client that has already exited.
pub fn pipe_client_user(handle: BorrowedHandle<'_>) -> Result<Vec<u8>, WinError> {
    let mut pid = 0u32;
    // SAFETY: `handle` is a live, borrowed pipe handle; `pid` is a live out
    // param written on success.
    if unsafe { GetNamedPipeClientProcessId(handle.as_raw_handle(), &mut pid) } == 0 {
        return Err(last_error("GetNamedPipeClientProcessId"));
    }
    let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let token = open_process_token(process.as_handle(), TOKEN_QUERY)?;
    Ok(token_user(token.as_raw_handle())?.as_bytes().to_vec())
}

/// 128 bits from the system's preferred random number generator.
///
/// # Errors
///
/// [`WinError`] when the generator fails.
pub fn random_u128() -> Result<u128, WinError> {
    let mut bytes = [0u8; 16];
    // SAFETY: no algorithm handle is passed, as BCRYPT_USE_SYSTEM_PREFERRED_RNG
    // requires; `bytes` is a live buffer of the length passed.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(status_error(status, "BCryptGenRandom"));
    }
    Ok(u128::from_le_bytes(bytes))
}
