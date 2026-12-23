//! Which programs hold a file or folder, and taking a handle away from one.
//!
//! Three questions together find them. [`open_handles`] reads the table of
//! every handle of every process once, so its cost does not grow with the
//! folder asked about, but Windows refuses the handles of a process this one
//! may not open. [`mapped_files`] finds the programs and libraries that run
//! from a file, which hold no handle to it. [`Entry::users`] is Windows' own
//! answer about one file, which covers every process and says no more than
//! its ids.
//!
//! Paths here are NT paths, such as `\Device\HarddiskVolume3\a.txt`, which
//! Windows gives for a handle, a mapped file and a process alike;
//! [`Entry::device_path`] gives the NT path to compare them with.

use core::ffi::c_void;
use core::mem::{size_of, zeroed};
use core::ptr;
use std::collections::{HashMap, HashSet};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Wdk::Storage::FileSystem::{
    FileFsDeviceInformation, FileProcessIdsUsingFileInformation, NtQueryInformationFile,
    NtQueryVolumeInformationFile,
};
use windows_sys::Wdk::System::SystemServices::{FILE_FS_DEVICE_INFORMATION, FILE_REMOTE_DEVICE};
use windows_sys::Win32::Foundation::{
    DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ACCESS_DENIED,
    ERROR_FILE_NOT_FOUND, HANDLE, RtlNtStatusToDosError, UNICODE_STRING, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_DEVICE_DISK, FILE_NAME_NORMALIZED, FILE_STANDARD_INFO, FileStandardInfo,
    GetFileInformationByHandleEx, VOLUME_NAME_NT,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcessModulesEx, K32GetMappedFileNameW, LIST_MODULES_ALL,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    WaitForSingleObject,
};

use crate::entry::{Access, Entry, Reparse, open_entry};
use crate::error::{WinError, last_error};
use crate::file_id::FileHandle;
use crate::links::final_path;
use crate::processes::{open_process, process_ids};

/// `SYSTEM_INFORMATION_CLASS::SystemExtendedHandleInformation`.
const SYSTEM_EXTENDED_HANDLE_INFORMATION: i32 = 64;

/// `SYSTEM_INFORMATION_CLASS::SystemProcessIdInformation`.
const SYSTEM_PROCESS_ID_INFORMATION: i32 = 88;

/// `STATUS_INFO_LENGTH_MISMATCH`: the buffer is too small.
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// The buffer the first call for the handle table tries, in bytes, which
/// holds some 400,000 handles.
const FIRST_TABLE: usize = 16 << 20;

/// The most bytes the handle table's buffer grows to: 6.7 million handles.
const MOST_TABLE: usize = 256 << 20;

/// The longest NT path, in UTF-16 units.
const MAX_PATH: usize = 32 * 1024;

/// The most processes that [`Entry::users`] reads for one file.
const MOST_USERS: usize = 8 * 1024;

/// The most libraries read of one process.
const MOST_MODULES: usize = 16 * 1024;

/// How long the name of one handle may take. Most come at once, but a busy
/// handle whose file does not open again ([`apart`]) can wait for ever, and a
/// server that is gone waits long.
const NAME_WAIT: Duration = Duration::from_millis(250);

/// The most threads that wait for a name at one time. A program can make its
/// handles wait on purpose, and each thread keeps some memory and its copy of
/// the handle.
const MOST_STUCK: usize = 32;

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: i32,
        information: *mut u64,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

/// `SYSTEM_HANDLE_TABLE_ENTRY_INFO_EX`: one handle of one process.
#[repr(C)]
#[derive(Clone, Copy)]
struct TableEntry {
    _object: usize,
    process: usize,
    handle: usize,
    access: u32,
    _back_trace: u16,
    object_type: u16,
    _attributes: u32,
    _reserved: u32,
}

const _: () = assert!(size_of::<TableEntry>() == 40);

/// `SYSTEM_PROCESS_ID_INFORMATION`.
#[repr(C)]
struct ProcessImage {
    _process: usize,
    name: UNICODE_STRING,
}

/// A handle that a process has to a file or folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenHandle {
    pub process: u32,
    /// Its value in that process.
    pub value: usize,
    /// The rights it was opened with.
    pub access: u32,
    pub is_folder: bool,
    pub path: Vec<u16>,
}

/// What [`open_handles`] found, and what it could not read.
#[derive(Debug, Default)]
pub struct OpenHandles {
    pub found: Vec<OpenHandle>,
    /// The processes that hold files and that Windows did not let it open.
    pub refused: HashSet<u32>,
    /// Whether the search stopped, or left out a handle whose name did not
    /// come in time.
    pub late: bool,
}

/// A file that a process runs code from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedFile {
    pub process: u32,
    /// Whether it is the process's own program, not a library it loaded.
    pub is_program: bool,
    pub path: Vec<u16>,
}

/// Answers whether a path is one the caller asks about.
pub type Wanted = Arc<dyn Fn(&[u16]) -> bool + Send + Sync>;

/// The NT paths that a search asks about, each with what lies below it.
pub struct Asked(HashMap<Vec<u16>, usize>);

impl Asked {
    /// `paths` have no backslash at their end.
    pub fn new(paths: impl IntoIterator<Item = Vec<u16>>) -> Asked {
        let mut asked = HashMap::new();
        for (index, path) in paths.into_iter().enumerate() {
            asked.entry(fold_path(&path)).or_insert(index);
        }
        Asked(asked)
    }

    /// The index of the asked path that is `path`, or of the closest one
    /// above it.
    #[must_use]
    pub fn above(&self, path: &[u16]) -> Option<usize> {
        let path = fold_path(path);
        let folders = (path.iter().enumerate().rev())
            .filter_map(|(end, unit)| (*unit == u16::from(b'\\')).then_some(end));
        std::iter::once(path.len())
            .chain(folders)
            .find_map(|end| self.0.get(&path[..end]))
            .copied()
    }
}

/// `path` with one case, because Windows gives the path of a program as the
/// program was started. It keeps the length, so a prefix stays a prefix.
#[must_use]
pub fn fold_path(path: &[u16]) -> Vec<u16> {
    (path.iter())
        .map(|&unit| {
            let mut lower = char::from_u32(u32::from(unit))
                .into_iter()
                .flat_map(char::to_lowercase);
            match (lower.next(), lower.next()) {
                (Some(lower), None) => u16::try_from(u32::from(lower)).unwrap_or(unit),
                _ => unit,
            }
        })
        .collect()
}

/// A handle whose name did not come in time, and the thread that waits for
/// it. Later searches leave the handle out while that thread waits, so a
/// service that searches often leaves one thread behind for each such
/// handle, not one for each search.
struct Stuck {
    process: usize,
    handle: usize,
    reader: JoinHandle<()>,
}

static STUCK: Mutex<Vec<Stuck>> = Mutex::new(Vec::new());

fn stuck() -> MutexGuard<'static, Vec<Stuck>> {
    STUCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes the handles out of `handles` that a thread still waits for; whether
/// there were any.
fn leave_out_stuck(handles: &mut Vec<TableEntry>) -> bool {
    let mut stuck = stuck();
    stuck.retain(|stuck| !stuck.reader.is_finished());
    let all = handles.len();
    handles.retain(|entry| {
        !(stuck.iter()).any(|stuck| (stuck.process, stuck.handle) == (entry.process, entry.handle))
    });
    handles.len() < all
}

/// What [`open_handles`] reads besides the handles of other processes to
/// files on local disks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Also {
    /// Files on network shares, whose names a server that is gone can keep
    /// waiting.
    pub shares: bool,
    /// The handles of this process.
    pub own: bool,
}

/// Every handle to a file or folder whose path is `wanted`. It ends early
/// once `stopped` answers `true`.
///
/// The names are read on a thread of their own: when one does not come
/// within 250 ms, that thread is left behind to wait for it, because Windows
/// offers no way to end the call, and a new thread goes on after that handle.
///
/// # Errors
///
/// The handle table could not be read.
pub fn open_handles(
    wanted: &Wanted,
    also: Also,
    stopped: &dyn Fn() -> bool,
) -> Result<OpenHandles, WinError> {
    let own = std::process::id() as usize;
    let mut handles = file_handles()?;
    handles.retain(|entry| also.own || entry.process != own);
    let mut open = OpenHandles {
        late: leave_out_stuck(&mut handles),
        ..OpenHandles::default()
    };
    let handles: Arc<[TableEntry]> = handles.into();
    let mut next = 0;
    while next < handles.len() {
        if stuck().len() >= MOST_STUCK {
            open.late = true;
            break;
        }
        let (sender, answers) = sync_channel(256);
        let (read, wanted) = (Arc::clone(&handles), Arc::clone(wanted));
        let reader =
            std::thread::spawn(move || read_handles(&read[next..], &wanted, also.shares, &sender));
        match collect(&answers, &mut next, &mut open, stopped) {
            End::Read => break,
            End::Stopped => {
                open.late = true;
                break;
            }
            End::Late => {
                open.late = true;
                if let Some(entry) = handles.get(next) {
                    stuck().push(Stuck {
                        process: entry.process,
                        handle: entry.handle,
                        reader,
                    });
                }
                next += 1;
                if stopped() {
                    break;
                }
            }
        }
    }
    Ok(open)
}

/// What the reading thread says about one handle.
enum Answer {
    /// Nothing asked about.
    Other,
    /// This process may not be opened.
    Refused(u32),
    Found(OpenHandle),
}

/// Why [`collect`] ended.
enum End {
    /// Every handle has its answer.
    Read,
    /// The answer for the handle `next` did not come in time.
    Late,
    Stopped,
}

/// Adds the answers for the handles from `next` on to `open`, and moves
/// `next` past each one that has its answer.
fn collect(
    answers: &Receiver<Answer>,
    next: &mut usize,
    open: &mut OpenHandles,
    stopped: &dyn Fn() -> bool,
) -> End {
    loop {
        match answers.recv_timeout(NAME_WAIT) {
            Ok(answer) => {
                *next += 1;
                match answer {
                    Answer::Other => {}
                    Answer::Refused(process) => {
                        open.refused.insert(process);
                    }
                    Answer::Found(handle) => open.found.push(handle),
                }
                if next.is_multiple_of(256) && stopped() {
                    return End::Stopped;
                }
            }
            Err(RecvTimeoutError::Timeout) => return End::Late,
            Err(RecvTimeoutError::Disconnected) => return End::Read,
        }
    }
}

/// Sends one answer for each of `handles`, until nobody receives them.
fn read_handles(
    handles: &[TableEntry],
    wanted: &Wanted,
    shares: bool,
    answers: &SyncSender<Answer>,
) {
    let mut processes: HashMap<u32, Option<OwnedHandle>> = HashMap::new();
    for entry in handles {
        let id = entry.process as u32;
        let process = processes
            .entry(id)
            .or_insert_with(|| open_process(id, PROCESS_DUP_HANDLE).ok());
        let answer = match process {
            None => Answer::Refused(id),
            Some(process) => copy_handle(process, entry.handle, DUPLICATE_SAME_ACCESS)
                .ok()
                .filter(|copy| is_on_disk(copy, shares))
                // A second open costs more than the question, so only a busy
                // handle gets one here.
                .map(|copy| {
                    if is_signaled(&copy) {
                        copy
                    } else {
                        copy.reopen(Access::Inspect).unwrap_or(copy)
                    }
                })
                .and_then(|file| Some((file.device_path().ok()?, file)))
                .filter(|(path, _)| wanted(path))
                .map_or(Answer::Other, |(path, file)| {
                    Answer::Found(OpenHandle {
                        process: id,
                        value: entry.handle,
                        access: entry.access,
                        is_folder: is_folder(&file),
                        path,
                    })
                }),
        };
        if answers.send(answer).is_err() {
            return;
        }
    }
}

/// The handles of `process` to the file at the NT path `path`, also those that
/// it opened by another hard link of the file, whose path is that link's.
///
/// # Errors
///
/// The handle table could not be read, or the process may not be opened.
pub fn handles_to(process: u32, path: &[u16]) -> Result<Vec<OpenHandle>, WinError> {
    let full: Vec<u16> = (r"\\?\GLOBALROOT".encode_utf16())
        .chain(path.iter().copied())
        .collect();
    let identity = (open_entry(&full, Access::Inspect, Reparse::Open).ok())
        .and_then(|file| file.identity().ok());
    let mut handles = file_handles()?;
    let id = process;
    handles.retain(|entry| entry.process == id as usize);
    let process = open_process(id, PROCESS_DUP_HANDLE)?;
    let found = (handles.iter())
        .filter_map(|entry| {
            let copy = copy_handle(&process, entry.handle, DUPLICATE_SAME_ACCESS).ok()?;
            if !is_on_disk(&copy, true) {
                return None;
            }
            let file = apart(copy).ok()?;
            let handle = OpenHandle {
                process: id,
                value: entry.handle,
                access: entry.access,
                is_folder: is_folder(&file),
                path: file.device_path().ok()?,
            };
            let is_same = handle.path == path
                || identity.is_some_and(|asked| file.identity().is_ok_and(|open| open == asked));
            is_same.then_some(handle)
        })
        .collect();
    Ok(found)
}

/// Whether the process still has the handle `value` to the file at `path`;
/// also `true` when Windows does not let this process look.
#[must_use]
pub fn still_open(process: u32, value: usize, path: &[u16]) -> bool {
    let process = match open_process(process, PROCESS_DUP_HANDLE) {
        Ok(process) => process,
        Err(error) => return error.code == ERROR_ACCESS_DENIED,
    };
    copy_handle(&process, value, DUPLICATE_SAME_ACCESS)
        .ok()
        .filter(|copy| is_on_disk(copy, true))
        .is_some_and(|copy| match apart(copy) {
            Ok(file) => file.device_path().is_ok_and(|open| open == path),
            // Busy, so it is open.
            Err(_) => true,
        })
}

/// Closes the handle `value` of `process`, which it has to the file at
/// `path`. The program keeps running and finds the handle closed when it
/// next uses it. A handle that names another file by now is left alone.
///
/// # Errors
///
/// `ERROR_FILE_NOT_FOUND` when the process has no such handle to `path` any
/// more, or the error of the refusal.
pub fn close_handle(process: u32, value: usize, path: &[u16]) -> Result<(), WinError> {
    let process = open_process(process, PROCESS_DUP_HANDLE)?;
    let copy = copy_handle(&process, value, DUPLICATE_SAME_ACCESS)?;
    if !is_on_disk(&copy, true) || apart(copy)?.device_path()? != path {
        return Err(WinError {
            code: ERROR_FILE_NOT_FOUND,
            context: "close_handle (the handle names another file)",
        });
    }
    copy_handle(
        &process,
        value,
        DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
    )
    .map(drop)
}

/// The programs that run from a `wanted` file and the libraries loaded from
/// one, until `stopped` answers `true`. A program shows for every process; a
/// library only for those this process may read.
///
/// # Errors
///
/// The list of process ids could not be read.
pub fn mapped_files(
    wanted: &Wanted,
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<MappedFile>, WinError> {
    let mut found = Vec::new();
    let mut path = vec![0u16; MAX_PATH];
    for process in process_ids()? {
        if stopped() {
            break;
        }
        let program = program_path(process);
        if let Some(program) = program.as_ref().filter(|program| wanted(program)) {
            found.push(MappedFile {
                process,
                is_program: true,
                path: program.clone(),
            });
        }
        let Ok(handle) = open_process(process, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ) else {
            continue;
        };
        for module in modules(&handle) {
            // SAFETY: `handle` is open with the rights the call asks for,
            // `path` holds the length passed, and the call only compares
            // the address `module` in the other process.
            let length = unsafe {
                K32GetMappedFileNameW(
                    handle.as_raw_handle(),
                    module as *const c_void,
                    path.as_mut_ptr(),
                    MAX_PATH as u32,
                )
            };
            let path = &path[..(length as usize).min(MAX_PATH)];
            if !path.is_empty() && Some(path) != program.as_deref() && wanted(path) {
                found.push(MappedFile {
                    process,
                    is_program: false,
                    path: path.to_vec(),
                });
            }
        }
    }
    Ok(found)
}

/// The base address of each library and program that `process` has loaded.
fn modules(process: &OwnedHandle) -> Vec<usize> {
    let mut modules = vec![0usize; 512];
    loop {
        let bytes = size_of_val(modules.as_slice()) as u32;
        let mut needed = 0u32;
        // SAFETY: `process` is open with the rights the call asks for, and
        // `modules` holds `bytes` bytes, each `HMODULE` one `usize`.
        let ok = unsafe {
            K32EnumProcessModulesEx(
                process.as_raw_handle(),
                modules.as_mut_ptr().cast(),
                bytes,
                &mut needed,
                LIST_MODULES_ALL,
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        let count = needed as usize / size_of::<usize>();
        if count <= modules.len() || modules.len() >= MOST_MODULES {
            modules.truncate(count);
            return modules;
        }
        modules.resize((count + 64).min(MOST_MODULES), 0);
    }
}

/// The NT path of the program that process `id` runs, also of a process
/// that this one may not open; `None` for a process without a program, such
/// as System, and for one that has ended.
#[must_use]
pub fn program_path(id: u32) -> Option<Vec<u16>> {
    let mut path = vec![0u16; MAX_PATH - 1];
    let mut image = ProcessImage {
        _process: id as usize,
        name: UNICODE_STRING {
            Length: 0,
            MaximumLength: (path.len() * 2) as u16,
            Buffer: path.as_mut_ptr(),
        },
    };
    // SAFETY: `image` has the layout of SYSTEM_PROCESS_ID_INFORMATION, and
    // its name's buffer holds the length it gives; both outlive the call,
    // which writes at most that length.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PROCESS_ID_INFORMATION,
            ptr::from_mut(&mut image).cast(),
            size_of::<ProcessImage>() as u32,
            ptr::null_mut(),
        )
    };
    path.truncate(usize::from(image.name.Length) / 2);
    (status >= 0 && !path.is_empty()).then_some(path)
}

impl Entry {
    /// The entry's NT path, as this module's functions give paths.
    pub fn device_path(&self) -> Result<Vec<u16>, WinError> {
        let mut path = final_path(self.0.as_handle(), VOLUME_NAME_NT | FILE_NAME_NORMALIZED)?;
        path.pop(); // the NUL
        Ok(path)
    }

    /// The ids of the processes that use the entry in any way: an open
    /// handle, the program they run, a library they loaded or the folder
    /// they work in. It asks about this entry alone, not about what a folder
    /// holds, takes some 40 ms, and needs no rights to those processes.
    pub fn users(&self) -> Result<Vec<u32>, WinError> {
        // The count, then one id for each process, all of a pointer's size.
        let mut answer = vec![0usize; 1 + MOST_USERS];
        let mut io = status_block();
        // SAFETY: the handle is open, and `answer` holds the length passed,
        // aligned for the structure that the class writes.
        let status = unsafe {
            NtQueryInformationFile(
                self.0.as_handle(),
                &mut io,
                answer.as_mut_ptr().cast(),
                size_of_val(answer.as_slice()) as u32,
                FileProcessIdsUsingFileInformation,
            )
        };
        if status < 0 {
            return Err(status_error(status, "NtQueryInformationFile (users)"));
        }
        // `NumberOfProcessIdsInList` is a u32, before its padding.
        let count = (answer[0] as u32 as usize).min(MOST_USERS);
        Ok(answer[1..=count].iter().map(|&id| id as u32).collect())
    }
}

/// The handles of files among all handles.
fn file_handles() -> Result<Vec<TableEntry>, WinError> {
    // An open file of this process shows which object type is a file's,
    // because its number differs between versions of Windows.
    let program: Vec<u16> = program_path(std::process::id())
        .map(|path| r"\\?\GLOBALROOT".encode_utf16().chain(path).collect())
        .unwrap_or_default();
    let sample = open_entry(&program, Access::Inspect, Reparse::Follow)?;
    let mut table = handle_table()?;
    let own = std::process::id() as usize;
    let sample = sample.0.as_handle() as usize;
    let file = table
        .iter()
        .find(|entry| entry.process == own && entry.handle == sample)
        .map(|entry| entry.object_type);
    table.retain(|entry| {
        Some(entry.object_type) == file && (entry.process, entry.handle) != (own, sample)
    });
    Ok(table)
}

fn handle_table() -> Result<Vec<TableEntry>, WinError> {
    const CONTEXT: &str = "NtQuerySystemInformation (handles)";
    // The count and a reserved value come before the entries.
    const HEADER: usize = 2;
    let mut bytes = FIRST_TABLE;
    loop {
        let mut buffer = vec![0u64; bytes / size_of::<u64>()];
        // SAFETY: `buffer` holds `bytes` bytes, aligned for the table, which
        // the call writes at most.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_EXTENDED_HANDLE_INFORMATION,
                buffer.as_mut_ptr(),
                u32::try_from(bytes).expect("MOST_TABLE fits in a u32"),
                ptr::null_mut(),
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && bytes < MOST_TABLE {
            bytes *= 2;
            continue;
        }
        if status < 0 {
            return Err(status_error(status, CONTEXT));
        }
        let room = (buffer.len() - HEADER) * size_of::<u64>() / size_of::<TableEntry>();
        let count = usize::try_from(buffer[0]).unwrap_or(room).min(room);
        // SAFETY: after the header the buffer holds room for `count` entries,
        // initialised and aligned as u64 is, and any bits are a valid
        // `TableEntry`.
        let entries = unsafe {
            core::slice::from_raw_parts(buffer[HEADER..].as_ptr().cast::<TableEntry>(), count)
        };
        return Ok(entries.to_vec());
    }
}

/// A copy in this process of the handle `value` of `process`, as `options`
/// say.
fn copy_handle(process: &OwnedHandle, value: usize, options: u32) -> Result<Entry, WinError> {
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: `process` is open with PROCESS_DUP_HANDLE; `value` is only
    // looked up in that process's table; `copy` is a live out param.
    let ok = unsafe {
        DuplicateHandle(
            process.as_raw_handle(),
            value as HANDLE,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            options,
        )
    };
    if ok == 0 {
        return Err(last_error("DuplicateHandle"));
    }
    Ok(Entry(FileHandle(copy)))
}

/// A second open of `copy`'s file, to ask about the file. Windows makes a
/// question about a handle wait for the call that its program runs on it,
/// which can take for ever, as with a program that waits for a folder to
/// change. A second open has no such call.
///
/// # Errors
///
/// The file does not open again, and `copy` can be in such a call.
fn apart(copy: Entry) -> Result<Entry, WinError> {
    match copy.reopen(Access::Inspect) {
        Ok(file) => Ok(file),
        Err(_) if is_signaled(&copy) => Ok(copy),
        Err(error) => Err(error),
    }
}

/// Whether `file` is surely in no call: Windows signals a file handle when a
/// call on it ends. One that never had a call can be unsignaled too.
fn is_signaled(file: &Entry) -> bool {
    // SAFETY: the handle is open, and a wait of 0 ms returns at once.
    unsafe { WaitForSingleObject(file.0.as_handle(), 0) == WAIT_OBJECT_0 }
}

/// Whether `file` is a file or folder on a disk, and with `shares` also on a
/// share. Unlike the name, this answer never waits, so it is asked first:
/// the name of a pipe that another program reads waits until the read ends.
fn is_on_disk(file: &Entry, shares: bool) -> bool {
    let mut device = FILE_FS_DEVICE_INFORMATION::default();
    let mut io = status_block();
    // SAFETY: the handle is open, and `device` is a live out param of the
    // length and the class passed.
    let status = unsafe {
        NtQueryVolumeInformationFile(
            file.0.as_handle(),
            &mut io,
            ptr::from_mut(&mut device).cast(),
            size_of::<FILE_FS_DEVICE_INFORMATION>() as u32,
            FileFsDeviceInformation,
        )
    };
    status >= 0
        && device.DeviceType == FILE_DEVICE_DISK
        && (shares || device.Characteristics & FILE_REMOTE_DEVICE == 0)
}

fn is_folder(file: &Entry) -> bool {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is open, and `info` is a live out param of the size
    // and the class passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.0.as_handle(),
            FileStandardInfo,
            ptr::from_mut(&mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    ok != 0 && info.Directory
}

fn status_block() -> IO_STATUS_BLOCK {
    // SAFETY: IO_STATUS_BLOCK is a status and a count, for which all zero
    // bytes are a valid value.
    unsafe { zeroed() }
}

fn status_error(status: i32, context: &'static str) -> WinError {
    WinError {
        // SAFETY: a pure status-code translation.
        code: unsafe { RtlNtStatusToDosError(status) },
        context,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, ReadDirectoryChangesW,
    };

    fn opened(path: &Path) -> Entry {
        let path: Vec<u16> = r"\\?\"
            .encode_utf16()
            .chain(path.as_os_str().encode_wide())
            .collect();
        open_entry(&path, Access::Inspect, Reparse::Open).expect("the entry opens")
    }

    /// Ends the program when the test ends, also when it fails.
    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Unlock closes the handle it found in another program. A wrong table
    /// layout, access right or path form would find nothing, and Gozler
    /// would say that no program uses the folder.
    #[test]
    fn a_folder_that_a_program_works_in_is_found_and_freed() {
        let folder = std::env::temp_dir().join(format!("gozler-held-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a scratch folder");
        let path = opened(&folder).device_path().expect("an NT path");
        let mut command = Command::new(r"C:\Windows\System32\ping.exe");
        command
            .args(["-n", "30", "127.0.0.1"])
            .current_dir(&folder)
            .stdout(Stdio::null());
        let program = Running(command.spawn().expect("ping starts"));
        let id = program.0.id();
        // Windows opens the folder while the program starts.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !opened(&folder).users().expect("the users").contains(&id) {
            assert!(std::time::Instant::now() < deadline, "ping never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        let asked = path.clone();
        let wanted: Wanted = Arc::new(move |path: &[u16]| path == asked);
        let open = open_handles(&wanted, Also::default(), &|| false).expect("the handle table");
        let held = (open.found.iter())
            .find(|held| held.process == id)
            .expect("ping's handle to its folder");
        assert!(held.is_folder);
        assert!(still_open(id, held.value, &path));

        close_handle(id, held.value, &path).expect("closed");
        assert!(!still_open(id, held.value, &path));
        std::fs::remove_dir(&folder).expect("nothing holds the folder");
    }

    /// Waits until something in `folder` changes.
    fn watch(folder: &Entry) {
        let (mut changes, mut length) = ([0u64; 128], 0);
        // SAFETY: the folder is open for listing, and the buffer and the
        // count outlive the call, which waits.
        unsafe {
            ReadDirectoryChangesW(
                folder.0.as_handle(),
                changes.as_mut_ptr().cast(),
                size_of_val(&changes) as u32,
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME,
                &mut length,
                ptr::null_mut(),
                None,
            );
        }
    }

    /// A question about a handle waits while a call on it runs, so without
    /// the second open Unlock leaves out the program that waits for a folder
    /// to change.
    #[test]
    fn a_folder_that_a_program_waits_on_is_found() {
        let folder = std::env::temp_dir().join(format!("gozler-watched-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a scratch folder");
        let watched = opened(&folder).reopen(Access::List).expect("the folder");
        // A call that ends signals the handle, so that it is not signaled
        // below shows the wait.
        let path = watched.device_path().expect("an NT path");
        let asked = path.clone();
        let wanted: Wanted = Arc::new(move |path: &[u16]| path == asked);
        let also = Also {
            own: true,
            ..Also::default()
        };
        // Checked after the scope, so a failure cannot leave the thread that
        // watches waiting.
        let open = std::thread::scope(|scope| {
            let watching = scope.spawn(|| watch(&watched));
            while is_signaled(&watched) && !watching.is_finished() {
                std::thread::yield_now();
            }
            let open = open_handles(&wanted, also, &|| false);
            while !watching.is_finished() {
                let _ = std::fs::write(folder.join("change"), "");
                let _ = std::fs::remove_file(folder.join("change"));
            }
            open
        });
        drop(watched);
        std::fs::remove_dir_all(&folder).expect("nothing holds the folder");
        let open = open.expect("the handle table");
        assert!(open.found.iter().any(|held| held.path == path));
    }
}
