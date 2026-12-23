//! What a process with administrator rights needs so that the person's other
//! programs, which can change the folders it works in, cannot lead it to other
//! files (SECURITY.md).

use core::ptr;
use std::os::windows::io::{AsRawHandle, BorrowedHandle};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_UNTRUSTED_MOUNT_POINT, ERROR_WRITE_PROTECT, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Security::{
    SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_OWNER, TOKEN_QUERY, TokenOwner,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy, WaitForSingleObject,
};

use crate::caller::token_user;
use crate::elevation::open_current_process_token;
use crate::error::{WinError, last_error};
use crate::file_id::FileHandle;
use crate::holders::program_path;
use crate::links::final_path;
use crate::pipe_client::random_u128;

/// `EnforceRedirectionTrust` of `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY`.
const ENFORCE: u32 = 1;

/// Makes every open of this process fail with `ERROR_UNTRUSTED_MOUNT_POINT`
/// that would go through a junction which a program without administrator
/// rights made. Windows trusts those that an administrator made, and those
/// that are older than this rule. It does not cover symbolic links.
///
/// # Errors
/// Fails before Windows 10 22H2.
pub fn refuse_new_links() -> Result<(), WinError> {
    // SAFETY: the policy is one DWORD of flags, whose size is passed.
    let set = unsafe {
        SetProcessMitigationPolicy(
            ProcessRedirectionTrustPolicy,
            ptr::from_ref(&ENFORCE).cast(),
            size_of::<u32>(),
        )
    };
    if set == 0 {
        return Err(last_error("SetProcessMitigationPolicy"));
    }
    Ok(())
}

/// Makes the user of this process the owner of what it creates. Windows
/// otherwise gives the files of a process with administrator rights to the
/// Administrators group, and the person could then not change their
/// permissions.
pub fn own_new_files() -> Result<(), WinError> {
    let token = open_current_process_token(TOKEN_QUERY | TOKEN_ADJUST_DEFAULT)?;
    let set = token_user(token).and_then(|user| {
        let owner = TOKEN_OWNER {
            Owner: user.as_bytes().as_ptr().cast_mut().cast(),
        };
        // SAFETY: `token` is live, and `owner` points at `user`, which lives
        // until the call has copied it.
        let set = unsafe {
            SetTokenInformation(
                token,
                TokenOwner,
                ptr::from_ref(&owner).cast(),
                size_of::<TOKEN_OWNER>() as u32,
            )
        };
        if set == 0 {
            return Err(last_error("SetTokenInformation"));
        }
        Ok(())
    });
    // SAFETY: `token` was opened above and is owned here; closed once.
    unsafe { CloseHandle(token) };
    set
}

/// Whether the process that made the pipe, whose client end is `pipe`, runs
/// the same program file as this one.
pub fn serves_this_program(pipe: BorrowedHandle<'_>) -> bool {
    let mut server = 0u32;
    // SAFETY: `pipe` is a live pipe handle, and `server` a live out param.
    let known = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } != 0;
    let own = program_path(std::process::id());
    known && own.is_some() && program_path(server) == own
}

/// Whether `process` has ended.
pub fn has_ended(process: BorrowedHandle<'_>) -> bool {
    // SAFETY: `process` is a live process handle.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

/// A folder that no other program can rename, delete or turn into a link
/// while this lives, and neither can it do so with a folder above it. Its path
/// therefore keeps leading to it.
#[derive(Debug)]
pub struct HeldFolder {
    /// Shares no delete, which a rename and a delete need. Windows renames no
    /// folder either while something below it is open.
    _folder: Held,
    /// Windows turns only an empty folder into a link, so this keeps it from
    /// being empty. `None` on a drive that nobody can write to.
    _file: Option<Held>,
}

struct Held(FileHandle);

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Held")
    }
}

// SAFETY: a file handle is a kernel object reference that any thread of the
// process may use, and this only closes it.
unsafe impl Send for Held {}
// SAFETY: as above; nothing reads the handle through a shared reference after
// `HeldFolder::new`.
unsafe impl Sync for Held {}

impl Held {
    fn open(path: &[u16], access: u32, disposition: u32, flags: u32) -> Result<Held, WinError> {
        let path: Vec<u16> = path.iter().copied().chain(Some(0)).collect();
        // SAFETY: `path` is NUL-terminated and outlives the call; no security
        // attributes and no template are supplied.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                disposition,
                flags | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateFileW (held folder)"));
        }
        Ok(Held(FileHandle(handle)))
    }

    /// Whether `path` leads to this entry without any link on the way.
    fn is_at(&self, path: &[u16]) -> Result<bool, WinError> {
        let mut real = final_path(self.0.as_handle(), VOLUME_NAME_DOS | FILE_NAME_NORMALIZED)?;
        real.pop(); // the NUL
        // SAFETY: both pointers are live for the lengths passed.
        let compared = unsafe {
            CompareStringOrdinal(
                real.as_ptr(),
                real.len() as i32,
                path.as_ptr(),
                path.len() as i32,
                1,
            )
        };
        Ok(compared == CSTR_EQUAL)
    }
}

impl HeldFolder {
    /// Holds the folder at `path`, a full path with the `\\?\` prefix and
    /// without a NUL.
    ///
    /// # Errors
    /// Fails with `ERROR_UNTRUSTED_MOUNT_POINT` when the path leads through a
    /// link or is not spelled as Windows spells it, such as with a short name.
    pub fn new(path: &[u16]) -> Result<HeldFolder, WinError> {
        let flags = FILE_FLAG_BACKUP_SEMANTICS;
        let folder = Held::open(path, FILE_READ_ATTRIBUTES, OPEN_EXISTING, flags)?;
        let mut name = path.to_vec();
        if name.last() != Some(&u16::from(b'\\')) {
            name.push(u16::from(b'\\'));
        }
        name.extend(format!("gozler-{:032x}.tmp", random_u128()?).encode_utf16());
        let flags = FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_HIDDEN;
        let file = match Held::open(&name, DELETE | FILE_READ_ATTRIBUTES, CREATE_NEW, flags) {
            Ok(file) => Some(file),
            Err(error) if error.code == ERROR_WRITE_PROTECT => None,
            Err(error) => return Err(error),
        };
        // Checked after both are open: from then on nothing can change.
        let is_there = match &file {
            Some(file) => file.is_at(&name)?,
            None => folder.is_at(path)?,
        };
        if !is_there {
            return Err(WinError {
                code: ERROR_UNTRUSTED_MOUNT_POINT,
                context: "hold a folder",
            });
        }
        Ok(HeldFolder {
            _folder: folder,
            _file: file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(path: &std::path::Path) -> Vec<u16> {
        format!(r"\\?\{}", path.display()).encode_utf16().collect()
    }

    /// A folder that a program swaps for a link while a process with
    /// administrator rights copies into it would give that program any folder
    /// of Windows. The temporary folder can itself be reached by a short name,
    /// so the test starts from its real path.
    #[test]
    fn a_held_folder_cannot_be_renamed_deleted_or_emptied() {
        let base = std::env::temp_dir().join(format!("gozler-order-{}", std::process::id()));
        std::fs::create_dir_all(base.join("above").join("held")).unwrap();
        let real = std::fs::canonicalize(&base).unwrap();
        let real = std::path::PathBuf::from(&real.to_str().unwrap()[4..]);
        let above = real.join("above");
        let folder = above.join("held");

        let held = HeldFolder::new(&wide(&folder)).unwrap();
        assert!(std::fs::rename(&folder, real.join("moved")).is_err());
        assert!(std::fs::rename(&above, real.join("moved")).is_err());
        assert!(std::fs::remove_dir(&folder).is_err());
        for file in std::fs::read_dir(&folder).unwrap() {
            assert!(std::fs::remove_file(file.unwrap().path()).is_err());
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        drop(held);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
