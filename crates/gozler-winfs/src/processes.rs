//! Each running process's write counter, for the wear alarm's limit on what
//! one program writes, and the count of I/O calls of this process or of
//! another program, for the tests that limit or show them.

use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION,
    JobObjectBasicAndIoAccountingInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcesses;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use crate::error::{WinError, last_error};
use crate::util::ticks;

/// The most process ids one listing reads: 256 KiB of ids.
const MOST_PROCESSES: usize = 1 << 16;

/// The longest full path of a program, in UTF-16 units.
const MAX_IMAGE: usize = 32 * 1024;

/// One running process and its write counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessWrites {
    pub id: u32,
    /// When the process started, a FILETIME.
    pub created: i64,
    /// The full path of its program.
    pub image: String,
    /// The bytes it asked to write since it started, through write calls to
    /// any handle: files, pipes and devices (`WriteTransferCount`).
    pub written: u64,
}

/// The write counter of each process that the caller may query. A process
/// that exits during the listing, or that the caller may not open, is left
/// out; the service, as SYSTEM, opens all but a few.
///
/// # Errors
///
/// The list of process ids could not be read.
pub fn process_writes() -> Result<Vec<ProcessWrites>, WinError> {
    let mut image = vec![0u16; MAX_IMAGE];
    Ok(process_ids()?
        .into_iter()
        .filter_map(|id| read(id, &mut image))
        .collect())
}

pub(crate) fn process_ids() -> Result<Vec<u32>, WinError> {
    let mut ids = vec![0u32; 1024];
    loop {
        let bytes = u32::try_from(size_of_val(ids.as_slice()))
            .expect("MOST_PROCESSES ids fit in a u32 of bytes");
        let mut returned = 0u32;
        // SAFETY: `ids` holds `bytes` bytes, and the call writes at most that
        // many into it and the count into `returned`.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut returned) } == 0 {
            return Err(last_error("K32EnumProcesses"));
        }
        // A full buffer may have cut the list short.
        if returned < bytes || ids.len() >= MOST_PROCESSES {
            ids.truncate(returned as usize / size_of::<u32>());
            return Ok(ids);
        }
        ids.resize(ids.len() * 2, 0);
    }
}

/// Opens process `id` with `access`.
pub(crate) fn open_process(id: u32, access: u32) -> Result<OwnedHandle, WinError> {
    // SAFETY: plain FFI; a null return is checked before the handle is used.
    let raw = unsafe { OpenProcess(access, 0, id) };
    if raw.is_null() {
        return Err(last_error("OpenProcess"));
    }
    // SAFETY: `raw` is a process handle that this call opened and owns; the
    // `OwnedHandle` closes it once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

/// How many I/O calls this process has made since it started: reads, writes
/// and all others, such as opens and renames, on any handle and also inside
/// Windows' own copy function. Windows leaves out the size, dates and
/// attributes read from a file that is already open.
pub fn own_process_calls() -> u64 {
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // is never closed.
    let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
    let counters = io_counters(process).expect("this process can always be queried");
    calls(&counters)
}

fn calls(counters: &IO_COUNTERS) -> u64 {
    counters.ReadOperationCount + counters.WriteOperationCount + counters.OtherOperationCount
}

/// A Windows job that counts the I/O calls of a process and of the programs
/// that it starts, also once they have ended.
pub struct Job(OwnedHandle);

impl Job {
    /// Puts `process`, which must still run, in a new job.
    ///
    /// # Errors
    ///
    /// Windows made no job, or did not let the process into it.
    pub fn of(process: BorrowedHandle<'_>) -> Result<Job, WinError> {
        // SAFETY: the job gets no name and the default security, for which
        // both pointers are null; a null return is checked below.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(last_error("CreateJobObjectW"));
        }
        // SAFETY: `raw` is a job handle that this call opened and owns; the
        // `OwnedHandle` closes it once.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: both handles are open for the call.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
            return Err(last_error("AssignProcessToJobObject"));
        }
        Ok(Job(job))
    }

    /// The calls so far, counted as [`own_process_calls`] counts them.
    ///
    /// # Errors
    ///
    /// The job's counters could not be read.
    pub fn calls(&self) -> Result<u64, WinError> {
        let mut counters = JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION::default();
        // SAFETY: the job's handle is open, and `counters` is a live local of
        // the given size with the layout of this information class.
        let read = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAndIoAccountingInformation,
                (&raw mut counters).cast(),
                size_of_val(&counters) as u32,
                ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(last_error("QueryInformationJobObject"));
        }
        Ok(calls(&counters.IoInfo))
    }
}

/// The I/O counters of `process`, whose handle needs
/// `PROCESS_QUERY_LIMITED_INFORMATION`; `None` when they cannot be read.
fn io_counters(process: BorrowedHandle<'_>) -> Option<IO_COUNTERS> {
    let mut counters = IO_COUNTERS::default();
    // SAFETY: `process` is open for the call, and `counters` is a live local.
    let read = unsafe { GetProcessIoCounters(process.as_raw_handle(), &mut counters) };
    (read != 0).then_some(counters)
}

/// The counter of process `id`, with its path read into `image`; `None`
/// when the process cannot be opened or one of its values read.
fn read(id: u32, image: &mut [u16]) -> Option<ProcessWrites> {
    let process = open_process(id, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let counters = io_counters(process.as_handle())?;
    // Both calls below accept a handle open with
    // PROCESS_QUERY_LIMITED_INFORMATION.
    let handle = process.as_raw_handle();
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    // SAFETY: `handle` is open, and the four times are live locals.
    if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let mut length = u32::try_from(image.len()).expect("MAX_IMAGE fits in a u32");
    // SAFETY: `handle` is open, and `image` holds `length` units, which the
    // call writes at most, with the count it wrote back in `length`.
    let read = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, image.as_mut_ptr(), &mut length)
    };
    if read == 0 {
        return None;
    }
    Some(ProcessWrites {
        id,
        created: ticks(created) as i64,
        image: String::from_utf16_lossy(&image[..length as usize]),
        written: counters.WriteTransferCount,
    })
}
