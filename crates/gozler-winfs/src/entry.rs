//! The entries that the copy, move and delete engine walks: opening one by
//! its path or relative to its folder's handle, reading what it is, listing
//! a folder and deleting an entry.
//!
//! A relative open (`NtOpenFile` with `RootDirectory`) is Rust's fix for
//! CVE-2022-21658: once a walk holds a folder's handle, a folder above it
//! swapped for a link cannot redirect what the walk opens below it. The name
//! is one component, so [`Reparse::Open`] alone keeps the open on the entry
//! itself. Every open shares read, write and delete, so the engine's own
//! handles never make a delete fail.
//!
//! The listing returns raw `FILE_FULL_DIR_INFO` bytes; `gozler-core` parses
//! them.

use core::mem::{size_of, zeroed};
use core::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_NETWORK_OPEN_INFORMATION, FILE_OPEN_FOR_BACKUP_INTENT,
    FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, FileNetworkOpenInformation, NtOpenFile,
    NtQueryInformationFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_FILENAME_EXCED_RANGE, ERROR_NO_MORE_FILES,
    ERROR_UNRECOGNIZED_VOLUME, HANDLE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE,
    STATUS_NOT_A_DIRECTORY, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
    FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
    FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FILE_STORAGE_INFO, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileAttributeTagInfo, FileBasicInfo,
    FileDispositionInfo, FileDispositionInfoEx, FileFullDirectoryInfo, FileIdExtdDirectoryInfo,
    FileIdInfo, FileStandardInfo, FileStorageInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW, OPEN_EXISTING, SYNCHRONIZE,
    SetFileInformationByHandle, VOLUME_NAME_DOS, VOLUME_NAME_GUID, VOLUME_NAME_NT,
};

use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::error::{WinError, last_error, status_error};
use crate::file_id::FileHandle;
use crate::links::final_path;
use crate::util::nul;

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// What an open of an [`Entry`] may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read its attributes, reparse tag, file ID and final path.
    Inspect,
    /// Also list it, when it is a folder.
    List,
    /// Also delete it. `DELETE` alone can come from the folder's
    /// `FILE_DELETE_CHILD`, so this deletes an entry whose own permissions
    /// grant the person nothing, as `del` does.
    Delete,
    /// Also delete it and clear its read-only attribute, which the classic
    /// delete of a read-only entry needs.
    DeleteReadOnly,
    /// Also set its attributes and times with [`Entry::set_basic_info`].
    SetAttributes,
    /// Also read its content with [`Entry::read_at`], as the window's Viewer
    /// does.
    Read,
    /// Also write its content.
    Write,
}

impl Access {
    /// The access that deletes an entry with these attributes: one without
    /// the read-only attribute is not asked for more than `DELETE`, because
    /// an open fails when it asks for a right the entry denies.
    pub fn delete(attributes: u32) -> Access {
        if attributes & FILE_ATTRIBUTE_READONLY == 0 {
            Access::Delete
        } else {
            Access::DeleteReadOnly
        }
    }

    /// The rights to ask for. Only a listing needs synchronous I/O, and so
    /// `SYNCHRONIZE`; the others leave it out, because a file whose own
    /// permissions grant nothing still grants `DELETE` and
    /// `FILE_READ_ATTRIBUTES` through its folder to an open relative to the
    /// folder, but not `SYNCHRONIZE`. An open by path, which `CreateFileW`
    /// makes, it refuses whatever the open asks for.
    fn rights(self) -> u32 {
        match self {
            Access::Inspect => FILE_READ_ATTRIBUTES,
            Access::List => FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY | SYNCHRONIZE,
            Access::Delete => FILE_READ_ATTRIBUTES | DELETE,
            Access::DeleteReadOnly => FILE_READ_ATTRIBUTES | DELETE | FILE_WRITE_ATTRIBUTES,
            Access::SetAttributes => FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            Access::Read => FILE_READ_ATTRIBUTES | FILE_READ_DATA,
            Access::Write => FILE_READ_ATTRIBUTES | FILE_WRITE_DATA,
        }
    }

    /// The `NtOpenFile` options. On a share, folders opened with
    /// `FILE_DIRECTORY_FILE` list about 10 % faster (docs/BENCHMARKS.md).
    fn options(self) -> u32 {
        match self {
            Access::List => FILE_SYNCHRONOUS_IO_NONALERT | FILE_DIRECTORY_FILE,
            _ => 0,
        }
    }
}

/// Whether an open of a link or junction opens the link or its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reparse {
    /// The link itself, so the engine never acts on a link's target by
    /// accident.
    Open,
    /// The target: for a destination the person chose, and for the filter's
    /// view of a folder whose reparse tag is not a name surrogate.
    Follow,
}

/// A file, folder or link's attributes and reparse tag
/// (`FILE_ATTRIBUTE_TAG_INFO`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributeTag {
    pub attributes: u32,
    /// 0 when the entry is not a reparse point.
    pub reparse_tag: u32,
}

/// What identifies a file within the machine (`FILE_ID_INFO`): a file ID is
/// unique only on its own volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub volume_serial: u64,
    pub file_id: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryStat {
    pub size: u64,
    /// As `FILETIME`s, in 100 ns units.
    pub created: i64,
    pub last_write: i64,
}

/// An open file, folder or link.
pub struct Entry(pub(crate) FileHandle);

// SAFETY: a file handle is a kernel object reference that any thread of the
// process may use, and no method of `Entry` is tied to the thread that
// opened it.
unsafe impl Send for Entry {}
// SAFETY: as above; concurrent calls on one handle are sound. The engine's
// walk lists a folder on one thread while others open its entries.
unsafe impl Sync for Entry {}

/// `path` with the prefix that lets Windows take it longer than `MAX_PATH`.
/// The prefix also turns off Windows' rewriting of the path, so a name that
/// ends with a dot or a space reaches the file system as it is; a path that
/// is not a full path then fails to open.
pub fn verbatim(path: &[u16]) -> Vec<u16> {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    if path.starts_with(&units(r"\\?\")) {
        path.to_vec()
    } else if let Some(share) = path.strip_prefix(&units(r"\\")[..]) {
        [&units(r"\\?\UNC\")[..], share].concat()
    } else {
        [&units(r"\\?\")[..], path].concat()
    }
}

/// Opens the entry at `path`, a full path with the `\\?\` or `\\?\UNC\`
/// prefix and without a NUL.
pub fn open_entry(path: &[u16], access: Access, reparse: Reparse) -> Result<Entry, WinError> {
    open(path, access, reparse, SHARE_ALL)
}

/// Opens the entry at `path` itself, as [`open_entry`] does, so that nobody can
/// rename, replace or delete it until the handle closes. It holds only with an
/// `access` that reads, writes or deletes: Windows does not check the sharing
/// of a handle opened with [`Access::Inspect`]. Fails with
/// `ERROR_SHARING_VIOLATION` when another handle already may.
pub fn hold_entry(path: &[u16], access: Access) -> Result<Entry, WinError> {
    open(
        path,
        access,
        Reparse::Open,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )
}

fn open(path: &[u16], access: Access, reparse: Reparse, share: u32) -> Result<Entry, WinError> {
    // `CreateFileW` has no flag for `FILE_DIRECTORY_FILE`. It opens a path with
    // the prefix `\\?\` as this one.
    const PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if access == Access::List && path.starts_with(&PREFIX) {
        let mut path = path.to_vec();
        path[1] = u16::from(b'?');
        return nt_open(&At::Path(&path), access, reparse, share);
    }
    let path = nul(path);
    // Backup semantics also open folders.
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if reparse == Reparse::Open {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    // SAFETY: `path` is NUL-terminated and outlives the call; no security
    // attributes and no template are supplied.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access.rights(),
            share,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateFileW (open_entry)"));
    }
    Ok(Entry(FileHandle(handle)))
}

/// What `NtOpenFile` opens.
enum At<'a> {
    /// A full path with the prefix `\??\`, opened as `CreateFileW` opens one.
    Path(&'a [u16]),
    /// A name in an open folder.
    Child(&'a FileHandle, &'a [u16]),
}

/// An entry that is no folder opens for [`Access::List`] too.
fn nt_open(at: &At<'_>, access: Access, reparse: Reparse, share: u32) -> Result<Entry, WinError> {
    let (root, name, flags, intent) = match *at {
        At::Path(path) => (
            ptr::null_mut(),
            path,
            OBJ_CASE_INSENSITIVE,
            FILE_OPEN_FOR_BACKUP_INTENT,
        ),
        At::Child(folder, name) => (folder.as_handle(), name, 0, 0),
    };
    let bytes = u16::try_from(2 * name.len()).map_err(|_| WinError {
        code: ERROR_FILENAME_EXCED_RANGE,
        context: "NtOpenFile",
    })?;
    let mut options = intent | access.options();
    if reparse == Reparse::Open {
        options |= FILE_OPEN_REPARSE_POINT;
    }
    loop {
        let mut handle = ptr::null_mut();
        // SAFETY: `object_name` points into `name` and `attributes` at
        // `object_name`; both outlive the call. `root` is null or the handle
        // that `at` borrows. The call writes the new handle and the status
        // block, both live stack slots.
        let status = unsafe {
            let object_name = UNICODE_STRING {
                Length: bytes,
                MaximumLength: bytes,
                Buffer: name.as_ptr().cast_mut(),
            };
            let attributes = OBJECT_ATTRIBUTES {
                Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
                RootDirectory: root,
                ObjectName: &object_name,
                Attributes: flags,
                ..Default::default()
            };
            let mut io: IO_STATUS_BLOCK = zeroed();
            NtOpenFile(
                &mut handle,
                access.rights(),
                &attributes,
                &mut io,
                share,
                options,
            )
        };
        if status == STATUS_NOT_A_DIRECTORY && options & FILE_DIRECTORY_FILE != 0 {
            options &= !FILE_DIRECTORY_FILE;
            continue;
        }
        if status < 0 {
            return Err(status_error(status, "NtOpenFile"));
        }
        return Ok(Entry(FileHandle(handle)));
    }
}

impl Entry {
    /// Opens `name` in this folder. A name of several components follows the
    /// links on the way to the last one, whatever `reparse` says.
    pub fn open_child(
        &self,
        name: &[u16],
        access: Access,
        reparse: Reparse,
    ) -> Result<Entry, WinError> {
        nt_open(&At::Child(&self.0, name), access, reparse, SHARE_ALL)
    }

    /// Opens this same entry again with `access`, so no swap of its name can
    /// put another file in its place. An open relative to this handle with
    /// an empty name does it; `ReOpenFile` refuses a folder with
    /// `ERROR_ACCESS_DENIED`.
    pub fn reopen(&self, access: Access) -> Result<Entry, WinError> {
        self.open_child(&[], access, Reparse::Open)
    }

    pub fn attribute_tag(&self) -> Result<AttributeTag, WinError> {
        let info: FILE_ATTRIBUTE_TAG_INFO = info(self.0.as_handle())?;
        Ok(AttributeTag {
            attributes: info.FileAttributes,
            reparse_tag: info.ReparseTag,
        })
    }

    /// The raw `REPARSE_DATA_BUFFER` of an entry opened with
    /// [`Reparse::Open`], which `gozler_core::links::parse_reparse_data`
    /// reads; `Ok(None)` when it is not a reparse point. Ask only a link: a
    /// cloud file's filter may run when its data is read.
    pub fn reparse_point(&self) -> Result<Option<Vec<u8>>, WinError> {
        crate::file_id::reparse_data(self.0.as_handle())
    }

    pub fn identity(&self) -> Result<FileIdentity, WinError> {
        let info: FILE_ID_INFO = info(self.0.as_handle())?;
        Ok(FileIdentity {
            volume_serial: info.VolumeSerialNumber,
            file_id: u128::from_le_bytes(info.FileId.Identifier),
        })
    }

    /// What tells the entry from another one while an operation runs. FAT,
    /// exFAT and the drives of some programs have no [`Entry::identity`], and
    /// there it is the 64-bit file index. A later file can get the same index,
    /// so a saved one is no ground to delete a file.
    pub fn current_identity(&self) -> Result<FileIdentity, WinError> {
        if let Ok(identity) = self.identity() {
            return Ok(identity);
        }
        // SAFETY: `info` is a plain struct the call fills, and the handle is
        // live.
        let info = unsafe {
            let mut info: BY_HANDLE_FILE_INFORMATION = zeroed();
            if GetFileInformationByHandle(self.0.as_handle(), &mut info) == 0 {
                return Err(last_error("GetFileInformationByHandle"));
            }
            info
        };
        Ok(FileIdentity {
            volume_serial: info.dwVolumeSerialNumber.into(),
            file_id: (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow),
        })
    }

    /// The entry's normalized full path, without a NUL: from the volume's
    /// GUID path on a local volume (`\\?\Volume{...}\a\b`), or as
    /// `\\?\UNC\server\share\a\b` on a share, which has no volume GUID path.
    /// A drive that a program such as rclone makes can have neither, and gives
    /// `\\?\GLOBALROOT\Device\name\a\b`, which opens like the others.
    /// Two spellings of one entry, by case, short names, mount points or
    /// junctions above it, give one path.
    pub fn final_path(&self) -> Result<Vec<u16>, WinError> {
        let handle = self.0.as_handle();
        let guid = final_path(handle, VOLUME_NAME_GUID | FILE_NAME_NORMALIZED);
        let mut path = match guid {
            Ok(path) => path,
            Err(error) if error.code == ERROR_UNRECOGNIZED_VOLUME => {
                let device = final_path(handle, VOLUME_NAME_NT | FILE_NAME_NORMALIZED)?;
                r"\\?\GLOBALROOT".encode_utf16().chain(device).collect()
            }
            Err(error) => {
                // Only a share answers without a GUID path; a local volume's
                // drive-letter path would compare unequal to its GUID path.
                let dos = final_path(handle, VOLUME_NAME_DOS | FILE_NAME_NORMALIZED)?;
                let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
                if !dos.starts_with(&unc) {
                    return Err(error);
                }
                dos
            }
        };
        path.pop(); // the NUL
        Ok(path)
    }

    /// The handle's value, which `RegisterDeviceNotificationW` names so
    /// Windows asks before it removes the entry's drive.
    pub fn handle_value(&self) -> isize {
        self.0.as_handle() as isize
    }

    /// The entry's size and last write time, as a listing gives them. Windows
    /// answers its two questions without a request to the drive when the
    /// entry was opened for synchronous use, as a copy opens its files.
    pub fn stat(&self) -> Result<EntryStat, WinError> {
        self.basic_standard().map(|(stat, _, _)| stat)
    }

    /// [`Entry::stat`] and [`Entry::link_count`], with the requests of the
    /// first alone.
    pub fn stat_links(&self) -> Result<(EntryStat, u32), WinError> {
        (self.basic_standard()).map(|(stat, _, links)| (stat, links))
    }

    /// [`Entry::stat`] and when the entry last changed in any way, as a
    /// `FILETIME`, with the requests of the first alone. The time is 0 on a
    /// file system that keeps none, such as FAT.
    pub fn stat_changed(&self) -> Result<(EntryStat, i64), WinError> {
        (self.basic_standard()).map(|(stat, basic, _)| (stat, basic.ChangeTime))
    }

    /// [`Entry::stat`] and the entry's attributes, in one request to the
    /// drive, which on a share is one round trip. For an entry that was not
    /// opened for synchronous use, where each question of [`Entry::stat`] is
    /// a request.
    pub fn stat_attributes(&self) -> Result<(EntryStat, u32), WinError> {
        // SAFETY: `info` is a plain struct that the call fills, its size is
        // passed, and `io` is a live stack slot.
        let (status, info) = unsafe {
            let mut info: FILE_NETWORK_OPEN_INFORMATION = zeroed();
            let mut io: IO_STATUS_BLOCK = zeroed();
            let status = NtQueryInformationFile(
                self.0.as_handle(),
                &mut io,
                ptr::from_mut(&mut info).cast(),
                size_of::<FILE_NETWORK_OPEN_INFORMATION>() as u32,
                FileNetworkOpenInformation,
            );
            (status, info)
        };
        if status >= 0 {
            let stat = EntryStat {
                size: info.EndOfFile.max(0).unsigned_abs(),
                created: info.CreationTime,
                last_write: info.LastWriteTime,
            };
            return Ok((stat, info.FileAttributes));
        }
        // The drive of a program can lack that class.
        (self.basic_standard()).map(|(stat, basic, _)| (stat, basic.FileAttributes))
    }

    /// With all that Windows' first answer holds, and how many names the entry
    /// has.
    fn basic_standard(&self) -> Result<(EntryStat, FILE_BASIC_INFO, u32), WinError> {
        let basic: FILE_BASIC_INFO = info(self.0.as_handle())?;
        let standard: FILE_STANDARD_INFO = info(self.0.as_handle())?;
        let stat = EntryStat {
            size: standard.EndOfFile.max(0).unsigned_abs(),
            created: basic.CreationTime,
            last_write: basic.LastWriteTime,
        };
        Ok((stat, basic, standard.NumberOfLinks))
    }

    /// How many names the file has: more than one with another hard link.
    pub fn link_count(&self) -> Result<u32, WinError> {
        let standard: FILE_STANDARD_INFO = info(self.0.as_handle())?;
        Ok(standard.NumberOfLinks)
    }

    /// The flags of the file system that holds the entry
    /// (`GetVolumeInformationByHandleW`), such as
    /// `FILE_SUPPORTS_BLOCK_REFCOUNTING` and `FILE_SUPPORTS_SPARSE_FILES`.
    pub fn volume_flags(&self) -> Result<u32, WinError> {
        let mut flags = 0u32;
        // SAFETY: the handle is live; `flags` is a live out-param, and the
        // unused buffers are null with zero sizes, which the API permits.
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                self.0.as_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut flags,
                ptr::null_mut(),
                0,
            )
        };
        if ok == 0 {
            return Err(last_error("GetVolumeInformationByHandleW"));
        }
        Ok(flags)
    }

    /// Reads the next page of this folder's listing into `buf`: a chain of
    /// `FILE_FULL_DIR_INFO` entries, as bytes. `Ok(None)` when the listing is
    /// done. The buffer is `u64`s because the entries are 8-byte aligned.
    pub fn read_listing<'b>(&self, buf: &'b mut [u64]) -> Result<Option<&'b [u8]>, WinError> {
        self.read_page(FileFullDirectoryInfo, buf)
    }

    /// [`Entry::read_listing`] as a chain of `FILE_ID_EXTD_DIR_INFO` entries,
    /// which hold each entry's file ID. Some file systems and servers refuse
    /// it.
    pub fn read_id_listing<'b>(&self, buf: &'b mut [u64]) -> Result<Option<&'b [u8]>, WinError> {
        self.read_page(FileIdExtdDirectoryInfo, buf)
    }

    fn read_page<'b>(
        &self,
        class: FILE_INFO_BY_HANDLE_CLASS,
        buf: &'b mut [u64],
    ) -> Result<Option<&'b [u8]>, WinError> {
        let len = size_of_val(buf);
        let bytes = buf.as_mut_ptr().cast::<u8>();
        // SAFETY: `bytes` is the start of `buf`, which is `len` writable bytes
        // that outlive the call.
        let ok = unsafe {
            GetFileInformationByHandleEx(self.0.as_handle(), class, bytes.cast(), len as u32)
        };
        if ok == 0 {
            let error = last_error("GetFileInformationByHandleEx (a folder listing)");
            // An empty root folder that lists no `.`, as on FAT32, answers its
            // first listing with `ERROR_FILE_NOT_FOUND`.
            return match error.code {
                ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND => Ok(None),
                _ => Err(error),
            };
        }
        // SAFETY: the same `len` bytes of `buf`, now borrowed for reading for
        // as long as `buf` is.
        Ok(Some(unsafe { core::slice::from_raw_parts(bytes, len) }))
    }

    /// Deletes the entry with POSIX semantics, read-only or not: its name
    /// leaves when this handle closes. Needs [`Access::delete`]'s access. A
    /// file system that refuses the flags answers `ERROR_INVALID_PARAMETER`,
    /// `ERROR_NOT_SUPPORTED` or `ERROR_INVALID_FUNCTION`.
    pub fn delete_posix(&self) -> Result<(), WinError> {
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        self.set_info(FileDispositionInfoEx, &info, "FileDispositionInfoEx")
    }

    /// Deletes the entry with classic semantics, after clearing its
    /// read-only attribute, which the classic delete refuses. Needs
    /// [`Access::delete`]'s access, which for a read-only entry includes
    /// clearing the attribute. The name leaves when the last handle to the
    /// entry closes. A delete that then fails leaves the attribute cleared.
    pub fn delete_classic(&self) -> Result<(), WinError> {
        let basic: FILE_BASIC_INFO = info(self.0.as_handle())?;
        if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            let attributes = basic.FileAttributes & !FILE_ATTRIBUTE_READONLY;
            // Zero times leave the times as they are, and zero attributes
            // would too, so a file with no other attribute gets NORMAL.
            let cleared = FILE_BASIC_INFO {
                FileAttributes: if attributes == 0 {
                    FILE_ATTRIBUTE_NORMAL
                } else {
                    attributes
                },
                ..Default::default()
            };
            self.set_info(FileBasicInfo, &cleared, "FileBasicInfo")?;
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        self.set_info(FileDispositionInfo, &info, "FileDispositionInfo")
    }

    pub(crate) fn set_info<T>(
        &self,
        class: i32,
        info: &T,
        context: &'static str,
    ) -> Result<(), WinError> {
        // SAFETY: `info` is the plain struct that `class` names, and its size
        // is passed.
        let ok = unsafe {
            SetFileInformationByHandle(
                self.0.as_handle(),
                class,
                ptr::from_ref(info).cast(),
                size_of::<T>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error(context));
        }
        Ok(())
    }
}

/// A structure that [`info`] reads.
///
/// # Safety
///
/// `CLASS` is the class for which `GetFileInformationByHandleEx` fills this
/// structure with a valid value.
pub(crate) unsafe trait FileInfo: Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
    /// Names the call in the error.
    const CONTEXT: &'static str;
}

// SAFETY: the structure that Microsoft documents for the class.
unsafe impl FileInfo for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
    const CONTEXT: &'static str = "GetFileInformationByHandleEx (FileAttributeTagInfo)";
}

// SAFETY: as above.
unsafe impl FileInfo for FILE_BASIC_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
    const CONTEXT: &'static str = "GetFileInformationByHandleEx (FileBasicInfo)";
}

// SAFETY: as above.
unsafe impl FileInfo for FILE_ID_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
    const CONTEXT: &'static str = "GetFileInformationByHandleEx (FileIdInfo)";
}

// SAFETY: as above.
unsafe impl FileInfo for FILE_STANDARD_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileStandardInfo;
    const CONTEXT: &'static str = "GetFileInformationByHandleEx (FileStandardInfo)";
}

// SAFETY: as above.
unsafe impl FileInfo for FILE_STORAGE_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileStorageInfo;
    const CONTEXT: &'static str = "GetFileInformationByHandleEx (FileStorageInfo)";
}

/// What Windows says about the open `file` in the class of `T`.
#[inline]
pub(crate) fn info<T: FileInfo>(file: HANDLE) -> Result<T, WinError> {
    let mut info = T::default();
    // SAFETY: `info` is live, its size is passed, and the class fills it with
    // a valid value, as `FileInfo` requires.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file,
            T::CLASS,
            ptr::from_mut(&mut info).cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_error(T::CONTEXT));
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A Viewer that did not share writing would refuse a log file that a
    /// program writes, and one that did not share deleting would make a
    /// delete of the shown file fail.
    #[test]
    fn a_file_that_a_program_writes_opens_to_read_and_can_still_be_deleted() {
        let path = std::env::temp_dir().join(format!("gozler-read-{}.log", std::process::id()));
        let mut writer = std::fs::File::create(&path).expect("the temporary folder takes a file");
        writer
            .write_all(b"line\r\n")
            .expect("the file takes a line");
        let verbatim: Vec<u16> = format!(r"\\?\{}", path.display()).encode_utf16().collect();
        let read = open_entry(&verbatim, Access::Read, Reparse::Follow)
            .expect("a file open for writing opens");
        let mut bytes = [0u8; 16];
        assert_eq!(read.read_at(0, &mut bytes).expect("the file reads"), 6);
        drop(writer);
        std::fs::remove_file(&path).expect("the read file can be deleted");
    }
}
