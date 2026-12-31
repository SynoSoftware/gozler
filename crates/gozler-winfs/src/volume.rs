//! Volume discovery and owned volume handles.
//!
//! `enumerate_volumes` classifies every volume on the machine; the daemon
//! indexes the fixed NTFS and ReFS ones. `open_volume` turns a volume GUID path
//! into a `\\.\`-style device handle usable with the journal/MFT FSCTLs.

use core::ptr;
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_DATA, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, GENERIC_READ, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE, FindFirstVolumeW,
    FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW,
    GetVolumePathNamesForVolumeNameW, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};

use crate::error::{WinError, last_error};
use crate::file_id::FileHandle;
use crate::ioctl::ioctl_out;
use crate::util::{from_wide_nul, to_wide_nul};

pub use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

/// `GetDriveType` return value for a fixed disk (winbase.h `DRIVE_FIXED`).
const DRIVE_FIXED: u32 = 3;

/// The MFT's current record capacity, including unused records, for scan progress.
pub fn mft_records(volume: &VolumeHandle) -> Result<u64, WinError> {
    let mut data = NTFS_VOLUME_DATA_BUFFER::default();
    let bytes =
        ioctl_out(volume.as_handle(), FSCTL_GET_NTFS_VOLUME_DATA, &mut data).map_err(|code| {
            WinError {
                code,
                context: "FSCTL_GET_NTFS_VOLUME_DATA",
            }
        })?;
    if bytes < size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32
        || data.BytesPerFileRecordSegment == 0
        || data.MftValidDataLength <= 0
    {
        return Err(WinError {
            code: ERROR_INVALID_DATA,
            context: "invalid NTFS volume data",
        });
    }
    Ok(data.MftValidDataLength as u64 / u64::from(data.BytesPerFileRecordSegment))
}

/// One classified volume.
#[derive(Debug, Clone)]
pub struct VolumeInfo {
    /// `\\?\Volume{GUID}\` with the trailing backslash, exactly as returned.
    pub guid_path: String,
    /// Mount points, e.g. `["C:\\"]`; empty for a volume that has none, and
    /// `None` when `GetVolumePathNamesForVolumeNameW` failed or the disk did
    /// not answer.
    pub mounts: Option<Vec<String>>,
    /// `GetDriveType == DRIVE_FIXED`, or the disk did not answer.
    pub is_fixed: bool,
    /// The filesystem name, such as `"NTFS"`; `None` when
    /// `GetVolumeInformationW` failed, as it does on a locked BitLocker
    /// volume, or the disk did not answer.
    pub filesystem: Option<String>,
    /// `false` when the disk did not answer in time. The other fields then
    /// hold what Windows said until then.
    pub answered: bool,
}

/// How long [`enumerate_volumes`] waits for the disks to answer. A disk that
/// sleeps can take some 15 s to spin up.
const ANSWER_TIME: Duration = Duration::from_secs(20);

/// The volumes whose answer a thread still waits for, as far as Windows
/// described them.
static LATE: Mutex<Vec<(VolumeInfo, JoinHandle<()>)>> = Mutex::new(Vec::new());

/// Enumerates every volume via `FindFirstVolumeW`/`FindNextVolumeW`,
/// classifying each. Ordering is not guaranteed by the OS.
///
/// A volume whose disk does not answer within 20 s is listed as not
/// [`VolumeInfo::answered`], and so is one whose answer an earlier call still
/// waits for, at once.
pub fn enumerate_volumes() -> Result<Vec<VolumeInfo>, WinError> {
    Ok(ask_each(volume_paths()?, ANSWER_TIME, classify_volume))
}

/// What `classify` says about each volume of `guid_paths`, each asked on its
/// own thread, because a sick disk can hold the question for minutes.
/// `classify` gives its second argument what it knows before each step that
/// asks the disk.
fn ask_each(
    guid_paths: Vec<String>,
    limit: Duration,
    classify: impl Fn(&str, &dyn Fn(&VolumeInfo)) -> VolumeInfo + Clone + Send + 'static,
) -> Vec<VolumeInfo> {
    let deadline = Instant::now() + limit;
    let late: Vec<Option<VolumeInfo>> = {
        let mut late = LATE.lock().unwrap_or_else(PoisonError::into_inner);
        late.retain(|(_, thread)| !thread.is_finished());
        guid_paths
            .iter()
            .map(|guid_path| {
                (late
                    .iter()
                    .find(|(volume, _)| volume.guid_path == *guid_path))
                .map(|(volume, _)| volume.clone())
            })
            .collect()
    };
    let (sender, receiver) = mpsc::channel();
    let mut asked: Vec<Option<JoinHandle<()>>> = Vec::new();
    for (index, guid_path) in guid_paths.iter().enumerate() {
        asked.push(late[index].is_none().then(|| {
            let (guid_path, sender, classify) =
                (guid_path.clone(), sender.clone(), classify.clone());
            std::thread::spawn(move || {
                // Nobody listens any more once the time is up.
                let send = |volume| drop(sender.send((index, volume)));
                let volume = classify(&guid_path, &|known| send(known.clone()));
                send(volume);
            })
        }));
    }
    // The loop below ends early once every thread has answered.
    drop(sender);
    let mut volumes: Vec<VolumeInfo> = (guid_paths.into_iter().zip(late))
        .map(|(guid_path, late)| late.unwrap_or_else(|| VolumeInfo::unknown(guid_path)))
        .collect();
    while let Ok((index, answer)) =
        receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        volumes[index] = answer;
    }
    let mut late = LATE.lock().unwrap_or_else(PoisonError::into_inner);
    for (volume, thread) in volumes.iter().zip(asked) {
        if !volume.answered {
            late.extend(thread.map(|thread| (volume.clone(), thread)));
        }
    }
    volumes
}

impl VolumeInfo {
    /// The volume at `guid_path` before Windows said anything about it.
    fn unknown(guid_path: String) -> VolumeInfo {
        VolumeInfo {
            guid_path,
            mounts: None,
            is_fixed: true,
            filesystem: None,
            answered: false,
        }
    }
}

/// The GUID path of every volume, which the mount manager answers without
/// asking a disk.
fn volume_paths() -> Result<Vec<String>, WinError> {
    let mut buf = [0u16; 260];
    // SAFETY: `buf` provides 260 wide slots; we pass that as the capacity.
    let find = unsafe { FindFirstVolumeW(buf.as_mut_ptr(), buf.len() as u32) };
    if find == INVALID_HANDLE_VALUE {
        return Err(last_error("FindFirstVolumeW"));
    }

    let mut paths = Vec::new();
    let mut error: Option<WinError> = None;
    loop {
        paths.push(from_wide_nul(&buf));

        // SAFETY: `find` is a live volume-search handle; `buf` is writable for
        // its capacity.
        if unsafe { FindNextVolumeW(find, buf.as_mut_ptr(), buf.len() as u32) } == 0 {
            let last = last_error("FindNextVolumeW");
            if last.code != ERROR_NO_MORE_FILES {
                error = Some(last);
            }
            break;
        }
    }

    // SAFETY: `find` is a live search handle owned here; closed exactly once.
    unsafe { FindVolumeClose(find) };

    match error {
        Some(e) => Err(e),
        None => Ok(paths),
    }
}

/// Classifies the volume at `guid_path`. All probing calls are best-effort:
/// a failed one leaves its field empty. The mount manager knows the mounts, so
/// they come first, and `known` gets them before the calls that a sick disk
/// can hold.
fn classify_volume(guid_path: &str, known: &dyn Fn(&VolumeInfo)) -> VolumeInfo {
    let guid_wide = to_wide_nul(guid_path);
    let guid_ptr = guid_wide.as_ptr();
    let mut volume = VolumeInfo::unknown(guid_path.to_owned());
    volume.mounts = query_mount_points(guid_ptr);
    known(&volume);

    // SAFETY: `guid_ptr` points to the NUL-terminated volume GUID path.
    let drive_type = unsafe { GetDriveTypeW(guid_ptr) };
    volume.is_fixed = drive_type == DRIVE_FIXED;
    known(&volume);

    let mut fs_name = [0u16; 16];
    // SAFETY: `guid_ptr` is NUL-terminated; the filesystem-name buffer holds
    // `fs_name.len()` wide chars; the other out params are null (not wanted).
    let ok = unsafe {
        GetVolumeInformationW(
            guid_ptr,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    volume.filesystem = (ok != 0).then(|| from_wide_nul(&fs_name));
    volume.answered = true;
    volume
}

/// Resolves a volume's mount points (drive letters + mounted folders). The API
/// returns a double-NUL-terminated `MULTI_SZ`; `None` when it fails.
fn query_mount_points(guid_ptr: *const u16) -> Option<Vec<String>> {
    let mut buf = vec![0u16; 260];
    let mut needed: u32 = 0;
    // SAFETY: `guid_ptr` is NUL-terminated; `buf` is writable for its length;
    // `needed` is a live out param.
    let ok = unsafe {
        GetVolumePathNamesForVolumeNameW(guid_ptr, buf.as_mut_ptr(), buf.len() as u32, &mut needed)
    };
    if ok == 0 {
        // SAFETY: GetLastError has no preconditions.
        if unsafe { GetLastError() } != ERROR_MORE_DATA {
            return None;
        }
        buf = vec![0u16; needed as usize];
        // SAFETY: as above, with the buffer grown to the required size.
        let ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                guid_ptr,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
    }
    Some(split_multi_sz(&buf))
}

/// Splits a `MULTI_SZ` (NUL-separated strings, terminated by an empty string).
fn split_multi_sz(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, &c) in buf.iter().enumerate() {
        if c == 0 {
            if i == start {
                break; // empty string terminates the list
            }
            out.push(String::from_utf16_lossy(&buf[start..i]));
            start = i + 1;
        }
    }
    out
}

/// An owned volume handle; `CloseHandle` on drop.
pub struct VolumeHandle(pub(crate) FileHandle);

impl VolumeHandle {
    /// The raw `HANDLE`, for this crate's own FSCTL calls.
    pub(crate) fn as_handle(&self) -> HANDLE {
        self.0.as_handle()
    }
}

// SAFETY: a Win32 HANDLE is a process-wide value with no thread affinity, so a
// VolumeHandle can be moved to another thread (e.g. the daemon's journal-tail
// thread). It is intentionally not `Sync`: concurrent synchronous
// DeviceIoControl on one handle is not supported.
unsafe impl Send for VolumeHandle {}

/// Opens a volume for FSCTL use from its GUID path (as returned by
/// [`enumerate_volumes`]). The trailing backslash is stripped first: opening
/// `\\?\Volume{GUID}\` yields the root directory, not the volume device.
///
/// A process that is not elevated fails with [`ERROR_ACCESS_DENIED`].
pub fn open_volume(guid_path: &str) -> Result<VolumeHandle, WinError> {
    let trimmed = guid_path.strip_suffix('\\').unwrap_or(guid_path);
    let wide = to_wide_nul(trimmed);
    // SAFETY: `wide` is a NUL-terminated path; no security attributes and no
    // template handle are supplied.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateFileW (open_volume)"));
    }
    Ok(VolumeHandle(FileHandle(handle)))
}

/// Total size of the volume in bytes (`GetDiskFreeSpaceExW` on its GUID path,
/// which works for letterless volumes too). Used to size the USN journal in
/// proportion to the volume.
pub fn volume_total_bytes(guid_path: &str) -> Result<u64, WinError> {
    let wide = to_wide_nul(guid_path);
    let mut total: u64 = 0;
    // SAFETY: `wide` is a NUL-terminated root path; the two unused out-params
    // are null, which the API permits, and `total` outlives the call.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), ptr::null_mut(), &mut total, ptr::null_mut()) };
    if ok == 0 {
        return Err(last_error("GetDiskFreeSpaceExW"));
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::{VolumeInfo, ask_each, split_multi_sz};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// A disk that does not answer would otherwise keep the service from
    /// starting, and every healthy drive with it.
    #[test]
    fn a_volume_that_never_answers_leaves_the_others_listed() {
        let hang = Arc::new(Mutex::new(()));
        let held = hang.lock().expect("no other holder");
        let classify = {
            let hang = Arc::clone(&hang);
            move |guid_path: &str, known: &dyn Fn(&VolumeInfo)| {
                let mut volume = VolumeInfo::unknown(guid_path.to_owned());
                volume.mounts = Some(vec![r"D:\".to_owned()]);
                known(&volume);
                if guid_path == "hangs" {
                    let _turn = hang.lock();
                }
                volume.filesystem = Some("NTFS".to_owned());
                volume.answered = true;
                volume
            }
        };
        let paths = ["hangs", "answers"].map(str::to_owned).to_vec();
        let listed = ask_each(paths, Duration::from_secs(1), classify);
        drop(held);
        let filesystems: Vec<_> = (listed.iter())
            .map(|volume| (volume.guid_path.as_str(), volume.filesystem.as_deref()))
            .collect();
        assert_eq!(filesystems, [("hangs", None), ("answers", Some("NTFS"))]);
        assert!(!listed[0].answered);
        assert_eq!(listed[0].mounts, Some(vec![r"D:\".to_owned()]));
    }

    #[test]
    fn split_multi_sz_parses_double_null_list() {
        // "C:\\\0X:\\\0\0"
        let wide: Vec<u16> = "C:\\\u{0}X:\\\u{0}\u{0}".encode_utf16().collect();
        assert_eq!(
            split_multi_sz(&wide),
            vec!["C:\\".to_string(), "X:\\".to_string()]
        );
    }
}
