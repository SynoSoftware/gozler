//! Process-token queries and privilege adjustment. Everything-class volume and
//! journal access needs `SeBackupPrivilege` + `SeManageVolumePrivilege` on an
//! elevated token, so the daemon calls these at startup and reports failure.

use core::ffi::c_void;
use core::ptr;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::error::{WinError, last_error};
use crate::util::to_wide_nul;

/// True if the current process token is elevated (`TokenElevation`). Any
/// failure to open the token or query it is reported as "not elevated" rather
/// than an error. Callers only ever branch on the boolean.
pub fn is_elevated() -> bool {
    let token = match open_current_process_token(TOKEN_QUERY) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len: u32 = 0;
    // SAFETY: `token` is a valid token handle; `elevation` is a live
    // TOKEN_ELEVATION sized correctly; `ret_len` is a live out param.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            ptr::from_mut(&mut elevation).cast::<c_void>(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

/// Enables `SeBackupPrivilege` and `SeManageVolumePrivilege` on the current
/// process token. Returns `Ok(())` only if both were enabled; a privilege
/// the token does not hold surfaces as `ERROR_NOT_ALL_ASSIGNED`.
pub fn enable_volume_privileges() -> Result<(), WinError> {
    enable(&["SeBackupPrivilege", "SeManageVolumePrivilege"])
}

/// Enables the privileges an elevated Setup helper needs to open another
/// account's desktop token and start a process with it; fails if either is absent.
pub fn enable_desktop_privileges() -> Result<(), WinError> {
    enable(&["SeDebugPrivilege", "SeImpersonatePrivilege"])
}

/// Enables the privilege with which an administrator opens the processes of
/// other accounts, Local System's included, whose own permissions refuse it.
/// Fails without administrator rights.
pub fn enable_debug_privilege() -> Result<(), WinError> {
    enable(&["SeDebugPrivilege"])
}

/// Enables the privileges `names` for this process, up to the first that its
/// token does not hold.
fn enable(names: &[&str]) -> Result<(), WinError> {
    let token = open_current_process_token(TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES)?;
    (names.iter()).try_for_each(|name| enable_privilege(&token, name))
}

pub(crate) fn open_current_process_token(access: u32) -> Result<OwnedHandle, WinError> {
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // is never closed.
    let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
    open_process_token(process, access)
}

/// Opens the token of `process`, whose handle needs
/// `PROCESS_QUERY_LIMITED_INFORMATION`, with `access`.
pub(crate) fn open_process_token(
    process: BorrowedHandle<'_>,
    access: u32,
) -> Result<OwnedHandle, WinError> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `process` is open for the call; `token` is a live out param
    // written on success.
    if unsafe { OpenProcessToken(process.as_raw_handle(), access, &mut token) } == 0 {
        return Err(last_error("OpenProcessToken"));
    }
    // SAFETY: the call succeeded, so `token` is a new handle that nothing
    // else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

pub(crate) fn enable_privilege(token: &OwnedHandle, name: &str) -> Result<(), WinError> {
    let wide = to_wide_nul(name);
    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: system name is null (local machine); `wide` is a NUL-terminated
    // privilege name; `luid` is a live out param.
    let ok = unsafe { LookupPrivilegeValueW(ptr::null(), wide.as_ptr(), &mut luid) };
    if ok == 0 {
        return Err(last_error("LookupPrivilegeValueW"));
    }

    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` is valid; `privileges` is a live TOKEN_PRIVILEGES holding
    // exactly one entry; no previous-state buffer is requested.
    let ok = unsafe {
        AdjustTokenPrivileges(
            token.as_raw_handle(),
            0,
            ptr::from_ref(&privileges),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(last_error("AdjustTokenPrivileges"));
    }

    // AdjustTokenPrivileges returns TRUE even when it could not enable a
    // privilege (e.g. the token does not hold it); that case is signalled only
    // via GetLastError == ERROR_NOT_ALL_ASSIGNED.
    // SAFETY: GetLastError has no preconditions.
    let gle = unsafe { GetLastError() };
    if gle == ERROR_NOT_ALL_ASSIGNED {
        return Err(WinError {
            code: gle,
            context: "AdjustTokenPrivileges: privilege not held",
        });
    }
    Ok(())
}
