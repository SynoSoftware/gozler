//! Every name a file has, read from the file itself.
//!
//! A USN `HARD_LINK_CHANGE` record names exactly one link and may name a DEAD
//! one, so the index can never learn a file's real link set from the journal
//! alone. This asks the filesystem instead, and the daemon feeds the answer to
//! `gozler_core::index::VolumeIndex::reconcile_links`.
//!
//! The question goes to the handle that opened the file by its ID. The names
//! that `FindFirstFileNameW` gives would each have to be opened by their path,
//! which Windows refuses for a file that only its own installer may read, and
//! which fails when a folder above it is renamed meanwhile.
//!
//! The caller runs it with the index write lock RELEASED: like `stat_file`,
//! this is a blocking file open and must never sit inside the lock every query
//! contends on. The answer is raw bytes; `gozler-core` parses them.

use core::mem::{size_of_val, zeroed};

use windows_sys::Wdk::Storage::FileSystem::{
    FileHardLinkFullIdInformation, FileHardLinkInformation, NtQueryInformationFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, HANDLE, STATUS_BUFFER_OVERFLOW, STATUS_INVALID_PARAMETER,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, GetFinalPathNameByHandleW};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::error::{WinError, last_error, status_error};
use crate::file_id::{is_being_deleted, open_by_id};
use crate::volume::VolumeHandle;

/// The first buffer for a file's names, in `u64`s, because the entries are
/// 8-byte aligned. It holds the names of almost every file.
const LINKS_WORDS: usize = 512;
/// The largest answer taken, in bytes. A file on NTFS has at most 1024 names
/// of 255 units.
const MOST_LINKS_BYTES: usize = 1 << 20;

/// Every current name of a file, as `gozler_core::layout::walk_links_buffer`
/// reads it.
pub struct Links {
    pub bytes: Vec<u8>,
    /// The folder IDs in `bytes` are 128 bits wide, as those of ReFS are.
    pub wide: bool,
}

/// Every current hard-link name of file `id`, each with its folder's file ID.
///
/// The folder comes as an ID, not a path, because the caller's index may not
/// yet know the folder's current name: while the journal replays a build, a
/// path can name a folder that a later record renames or swaps.
///
/// `Ok(None)` means the file is gone or being deleted. There is nothing to
/// reconcile, because the journal's delete record removes the file, and the
/// caller must NOT treat it as an empty link set.
///
/// # Errors
/// Returns [`WinError`] for every other failure, an answer that holds only a
/// part of the names included. The caller makes the index hold exactly the
/// links it gets, so a partial set would delete the others.
pub fn file_links(volume: &VolumeHandle, id: u128) -> Result<Option<Links>, WinError> {
    match open_by_id(volume, id, FILE_READ_ATTRIBUTES) {
        Ok(Some(file)) => links_of(file.as_handle()).map(Some),
        Ok(None) => Ok(None),
        Err(error) if is_being_deleted(volume, id, &error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn links_of(file: HANDLE) -> Result<Links, WinError> {
    // NTFS refuses the class with 128-bit IDs. The other one would cut an ID of
    // ReFS short, so it is asked only then.
    if let Some(bytes) = query_links(file, FileHardLinkFullIdInformation)? {
        return Ok(Links { bytes, wide: true });
    }
    match query_links(file, FileHardLinkInformation)? {
        Some(bytes) => Ok(Links { bytes, wide: false }),
        None => Err(status_error(STATUS_INVALID_PARAMETER, CONTEXT)),
    }
}

const CONTEXT: &str = "NtQueryInformationFile (hard links)";

/// The whole answer of `class`, or `None` when the filesystem does not know
/// it.
fn query_links(file: HANDLE, class: i32) -> Result<Option<Vec<u8>>, WinError> {
    let mut answer = vec![0u64; LINKS_WORDS];
    loop {
        let len = size_of_val(answer.as_slice());
        // SAFETY: `file` is live for this call, `io` is a live stack slot, and
        // `answer` holds the length passed, aligned for the entries.
        let status = unsafe {
            let mut io: IO_STATUS_BLOCK = zeroed();
            NtQueryInformationFile(file, &mut io, answer.as_mut_ptr().cast(), len as u32, class)
        };
        // `BytesNeeded` is the first field, and `answer` started as zeros.
        let needed = answer[0] as u32 as usize;
        match status {
            STATUS_INVALID_PARAMETER => return Ok(None),
            STATUS_BUFFER_OVERFLOW if (len + 1..=MOST_LINKS_BYTES).contains(&needed) => {
                answer = vec![0u64; needed.div_ceil(size_of::<u64>())];
            }
            0 => {
                return Ok(Some(
                    answer.iter().flat_map(|word| word.to_le_bytes()).collect(),
                ));
            }
            _ => return Err(status_error(status, CONTEXT)),
        }
    }
}

/// `GetFinalPathNameByHandleW` into an owned NUL-terminated UTF-16 buffer.
pub(crate) fn final_path(file: HANDLE, flags: u32) -> Result<Vec<u16>, WinError> {
    // Most paths fit, so most cost one call instead of two. A call for
    // `VOLUME_NAME_GUID` asks the mount manager for the volume's GUID path,
    // which takes most of its time, and an operation reads that path for
    // every selected entry.
    let mut fits = [0u16; 512];
    // SAFETY: `file` is live for this call, and `fits` holds the length
    // passed; the API writes at most that many units including the NUL.
    let written =
        unsafe { GetFinalPathNameByHandleW(file, fits.as_mut_ptr(), fits.len() as u32, flags) };
    if written == 0 {
        return Err(last_error("GetFinalPathNameByHandleW"));
    }
    if (written as usize) < fits.len() {
        return Ok(fits[..=written as usize].to_vec()); // keep the NUL for PCWSTR
    }
    // Too long: `written` is the length the path needs, the NUL included.
    let needed = written;
    let mut buf = vec![0u16; needed as usize];
    // SAFETY: `buf` holds `needed` units, which is the length the call above
    // asked for; the API writes at most that many including the NUL.
    let written = unsafe { GetFinalPathNameByHandleW(file, buf.as_mut_ptr(), needed, flags) };
    if written == 0 {
        return Err(last_error("GetFinalPathNameByHandleW"));
    }
    if written >= needed {
        // The path grew between the calls (a rename), and the API returned
        // the new required length instead of the path.
        return Err(WinError {
            code: ERROR_INSUFFICIENT_BUFFER,
            context: "GetFinalPathNameByHandleW",
        });
    }
    buf.truncate(written as usize + 1); // keep the NUL for PCWSTR
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{Access, Reparse, open_entry};
    use std::os::windows::ffi::OsStrExt;

    /// A file whose names take more than the first buffer holds. Taken as the
    /// whole set, the part that fits would delete the other names from the
    /// index.
    #[test]
    fn all_names_of_a_file_are_read_when_they_need_a_larger_buffer() {
        const NAMES: u32 = 48;
        let folder = std::env::temp_dir().join(format!("gozler-links-{}", std::process::id()));
        std::fs::create_dir(&folder).expect("the temporary folder takes a folder");
        let first = folder.join("first.txt");
        std::fs::write(&first, b"x").expect("the folder takes a file");
        for n in 1..NAMES {
            let name = format!("{n:0>100}");
            std::fs::hard_link(&first, folder.join(name)).expect("the file takes a hard link");
        }
        let path: Vec<u16> = (r"\\?\".encode_utf16())
            .chain(first.as_os_str().encode_wide())
            .collect();
        let entry = open_entry(&path, Access::Inspect, Reparse::Open).expect("the file opens");
        let links = links_of(entry.0.as_handle());
        drop(entry);
        std::fs::remove_dir_all(&folder).expect("the test's folder goes");
        let bytes = links.expect("the names are read").bytes;
        assert!(bytes.len() > LINKS_WORDS * size_of::<u64>());
        assert_eq!(bytes[4..8], NAMES.to_le_bytes());
    }
}
