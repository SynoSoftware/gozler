//! What a running program is called, where it lies and who runs it, and
//! ending it.

use core::ffi::c_void;
use core::ptr;
use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::TOKEN_QUERY;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NAME_NORMALIZED, GetFileVersionInfoSizeW, GetFileVersionInfoW, VOLUME_NAME_DOS,
    VerQueryValueW,
};
use windows_sys::Win32::System::Threading::{
    IsProcessCritical, OpenProcessToken, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

use crate::caller::{Sid, account_name, token_user};
use crate::elevation::open_current_process_token;
use crate::entry::{Access, Reparse, open_entry};
use crate::error::{WinError, last_error};
use crate::holders::program_path;
use crate::links::final_path;
use crate::processes::open_process;
use crate::util::{from_wide_nul, to_wide_nul};

/// The largest version resource read of a program, in bytes.
const MOST_VERSION: u32 = 1 << 20;

/// What Windows says about a running program. Each fact it refuses is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramFacts {
    /// Its full path, such as `C:\Windows\explorer.exe`.
    pub path: Option<String>,
    /// The name its file gives itself, such as `Windows Explorer`.
    pub description: Option<String>,
    /// The account it runs as, when that is not this process's own.
    pub user: Option<String>,
    /// Whether this process may close its handles and end it.
    pub may_change: bool,
    /// Whether Windows stops when it ends; `None` when Windows does not say,
    /// as for a process of another account.
    pub is_critical: Option<bool>,
}

/// The facts of `process`, which runs `image`, as [`program_path`] gives it.
#[must_use]
pub fn program_facts(process: u32, image: &[u16]) -> ProgramFacts {
    let path = dos_path(image);
    ProgramFacts {
        description: path.as_deref().and_then(description),
        path,
        user: other_user(process),
        may_change: open_process(process, PROCESS_DUP_HANDLE | PROCESS_TERMINATE).is_ok(),
        is_critical: is_critical(process),
    }
}

/// [`ProgramFacts::is_critical`].
fn is_critical(process: u32) -> Option<bool> {
    let process = open_process(process, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut critical = 0;
    // SAFETY: `process` is open with the right the call asks for, and
    // `critical` is a live out param.
    let ok = unsafe { IsProcessCritical(process.as_raw_handle(), &mut critical) };
    (ok != 0).then_some(critical != 0)
}

fn dos_path(image: &[u16]) -> Option<String> {
    let image: Vec<u16> = r"\\?\GLOBALROOT"
        .encode_utf16()
        .chain(image.iter().copied())
        .collect();
    let file = open_entry(&image, Access::Inspect, Reparse::Open).ok()?;
    let path = final_path(file.0.as_handle(), VOLUME_NAME_DOS | FILE_NAME_NORMALIZED).ok()?;
    let path = from_wide_nul(&path);
    Some(match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned(),
    })
}

/// `FileDescription` of the program at `path`, in the first language that
/// its version resource names.
fn description(path: &str) -> Option<String> {
    let path = to_wide_nul(path);
    // SAFETY: `path` is NUL-terminated; a null handle param is allowed.
    let bytes = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
    if bytes == 0 || bytes > MOST_VERSION {
        return None;
    }
    let mut version = vec![0u64; (bytes as usize).div_ceil(8)];
    // SAFETY: `path` is NUL-terminated, and `version` holds `bytes` bytes.
    let ok = unsafe { GetFileVersionInfoW(path.as_ptr(), 0, bytes, version.as_mut_ptr().cast()) };
    if ok == 0 {
        return None;
    }
    let language = version_value(&version, r"\VarFileInfo\Translation")?;
    let &[language, code_page, ..] = language.as_slice() else {
        return None;
    };
    let query = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription");
    let text = from_wide_nul(&version_value(&version, &query)?);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The value `query` of a version resource, in 16-bit units. The resource
/// comes from any program's file, so a value that does not lie inside
/// `version` is refused.
fn version_value(version: &[u64], query: &str) -> Option<Vec<u16>> {
    let is_text = query.starts_with(r"\StringFileInfo");
    let query = to_wide_nul(query);
    let mut value: *mut c_void = ptr::null_mut();
    let mut length = 0u32;
    // SAFETY: `version` is a resource that GetFileVersionInfoW wrote, `query`
    // is NUL-terminated, and both out params are live.
    let ok = unsafe {
        VerQueryValueW(
            version.as_ptr().cast(),
            query.as_ptr(),
            &mut value,
            &mut length,
        )
    };
    if ok == 0 || value.is_null() {
        return None;
    }
    // The length counts characters for a text and bytes for other values.
    let units = length as usize / if is_text { 1 } else { 2 };
    let start = (value as usize).checked_sub(version.as_ptr() as usize)?;
    if start.checked_add(units.checked_mul(2)?)? > size_of_val(version) {
        return None;
    }
    let bytes = version.as_ptr().cast::<u8>();
    Some(
        (0..units)
            // SAFETY: the check above keeps every unit inside `version`, and
            // an unaligned read has no alignment to meet.
            .map(|unit| unsafe { bytes.add(start + unit * 2).cast::<u16>().read_unaligned() })
            .collect(),
    )
}

/// The account that `process` runs as, unless it is this process's own.
fn other_user(process: u32) -> Option<String> {
    let process = open_process(process, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `process` is open, and `token` is a live out param.
    if unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let user = close_after(token)?;
    let own = close_after(open_current_process_token(TOKEN_QUERY).ok()?)?;
    (user != own).then(|| account_name(&user)).flatten()
}

/// The user of `token`, which it closes.
fn close_after(token: HANDLE) -> Option<Sid> {
    let user = token_user(token).ok();
    // SAFETY: the caller hands over a token handle that it opened, and it is
    // closed exactly once, here.
    unsafe { CloseHandle(token) };
    user
}

/// The exit code of a program that [`end_program`] ends. After File Explorer
/// ends with 1, the usual code, Windows does not start the taskbar and the
/// desktop again.
const ENDED: u32 = u32::MAX;

/// Ends `process` at once, without letting it save, and waits until it has
/// ended, `wait` at most. It ends only a process that runs `image`, so an id
/// that Windows gave to another program since is left alone; a process that
/// has ended already is a success. One that Windows may need to run is
/// refused, because Windows would stop with it.
///
/// # Errors
///
/// `WAIT_TIMEOUT` when it does not end in time, or the error of the refusal.
pub fn end_program(process: u32, image: &[u16], wait: Duration) -> Result<(), WinError> {
    let handle = match open_process(process, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) {
        Ok(handle) => handle,
        Err(_) if program_path(process).as_deref() != Some(image) => return Ok(()),
        Err(error) => return Err(error),
    };
    // The open handle keeps Windows from giving the id away after this.
    if program_path(process).as_deref() != Some(image) {
        return Ok(());
    }
    if is_critical(process) != Some(false) {
        return Err(WinError {
            code: ERROR_ACCESS_DENIED,
            context: "end_program (Windows may need it)",
        });
    }
    // SAFETY: `handle` is open with PROCESS_TERMINATE.
    let ok = unsafe { TerminateProcess(handle.as_raw_handle(), ENDED) };
    let refused = (ok == 0).then(|| last_error("TerminateProcess"));
    let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `handle` is open with PROCESS_SYNCHRONIZE.
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), wait) } {
        WAIT_OBJECT_0 => Ok(()),
        _ => Err(refused.unwrap_or(WinError {
            code: WAIT_TIMEOUT,
            context: "end_program",
        })),
    }
}
