//! The Windows error codes that the engine's decisions read, here so that
//! the decisions build and are tested on every OS.

pub(crate) const ERROR_INVALID_FUNCTION: u32 = 1;
pub(crate) const ERROR_FILE_NOT_FOUND: u32 = 2;
pub(crate) const ERROR_PATH_NOT_FOUND: u32 = 3;
pub(crate) const ERROR_ACCESS_DENIED: u32 = 5;
pub(crate) const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
pub(crate) const ERROR_INVALID_DATA: u32 = 13;
pub(crate) const ERROR_NOT_SAME_DEVICE: u32 = 17;
pub(crate) const ERROR_WRITE_FAULT: u32 = 29;
pub(crate) const ERROR_SHARING_VIOLATION: u32 = 32;
pub(crate) const ERROR_LOCK_VIOLATION: u32 = 33;
pub(crate) const ERROR_HANDLE_EOF: u32 = 38;
pub(crate) const ERROR_HANDLE_DISK_FULL: u32 = 39;
pub(crate) const ERROR_NOT_SUPPORTED: u32 = 50;
pub(crate) const ERROR_FILE_EXISTS: u32 = 80;
pub(crate) const ERROR_INVALID_PARAMETER: u32 = 87;
pub(crate) const ERROR_DISK_FULL: u32 = 112;
pub(crate) const ERROR_INVALID_NAME: u32 = 123;
pub(crate) const ERROR_DIR_NOT_EMPTY: u32 = 145;
pub(crate) const ERROR_BROKEN_PIPE: u32 = 109;
pub(crate) const ERROR_ALREADY_EXISTS: u32 = 183;
pub(crate) const ERROR_FILE_TOO_LARGE: u32 = 223;
/// "The directory name is invalid", for a file where a folder must be.
pub(crate) const ERROR_DIRECTORY: u32 = 267;
pub(crate) const ERROR_OPERATION_ABORTED: u32 = 995;
pub(crate) const ERROR_PROCESS_ABORTED: u32 = 1067;
pub(crate) const ERROR_CANCELLED: u32 = 1223;
pub(crate) const ERROR_USER_MAPPED_FILE: u32 = 1224;
pub(crate) const ERROR_REQUEST_ABORTED: u32 = 1235;
pub(crate) const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
pub(crate) const ERROR_REPARSE_POINT_ENCOUNTERED: u32 = 4395;
pub(crate) const ERROR_ENCRYPTION_FAILED: u32 = 6000;

/// Whether a failed open or delete means that the entry is not there.
pub(crate) fn is_gone(code: u32) -> bool {
    matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

/// Whether a failed call can mean that the volume or the share went away, or
/// that the network to it did.
pub(crate) fn is_unreachable(code: u32) -> bool {
    matches!(
        code,
        15 // ERROR_INVALID_DRIVE
            | 21 // ERROR_NOT_READY
            | 53 // ERROR_BAD_NETPATH
            | 55 // ERROR_DEV_NOT_EXIST
            | 59 // ERROR_UNEXP_NET_ERR
            | 64 // ERROR_NETNAME_DELETED
            | 67 // ERROR_BAD_NET_NAME
            | 121 // ERROR_SEM_TIMEOUT
            | 433 // ERROR_NO_SUCH_DEVICE
            | 1006 // ERROR_FILE_INVALID
            | 1117 // ERROR_IO_DEVICE
            | 1167 // ERROR_DEVICE_NOT_CONNECTED
            | 1201 // ERROR_CONNECTION_UNAVAIL
            | 1203 // ERROR_NO_NET_OR_BAD_PATH
            | 1222 // ERROR_NO_NETWORK
            | 1231 // ERROR_NETWORK_UNREACHABLE
            | 1232 // ERROR_HOST_UNREACHABLE
            | 1236 // ERROR_CONNECTION_ABORTED
            | 1617 // ERROR_DEVICE_REMOVED
    )
}

/// The units of a path without the `\\?\` prefix, its NUL included, that
/// Windows takes.
pub(crate) const MAX_PATH: usize = 260;

pub(crate) const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
pub(crate) const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
pub(crate) const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
pub(crate) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub(crate) const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
pub(crate) const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
pub(crate) const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub(crate) const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;
pub(crate) const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;

pub(crate) const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

pub(crate) const FILE_SUPPORTS_SPARSE_FILES: u32 = 0x40;
pub(crate) const FILE_SUPPORTS_REPARSE_POINTS: u32 = 0x80;
pub(crate) const FILE_SUPPORTS_ENCRYPTION: u32 = 0x2_0000;
pub(crate) const FILE_NAMED_STREAMS: u32 = 0x4_0000;
pub(crate) const FILE_SUPPORTS_BLOCK_REFCOUNTING: u32 = 0x0800_0000;

/// The first Windows build whose `CopyFile2` takes
/// `COPY_FILE_ENABLE_SPARSE_COPY` and the version-2 extended parameters
/// that carry `ioDesiredSize`. Microsoft does not document what an older
/// Windows does with either, so neither is passed there.
pub(crate) const COPY_FILE_22H2_BUILD: u32 = 22621;

/// The first Windows build whose `CopyFile2` takes
/// `COPY_FILE_DISABLE_PRE_ALLOCATION`.
pub(crate) const COPY_FILE_2004_BUILD: u32 = 19041;

/// `IsReparseTagNameSurrogate`: the tag of a junction, a symbolic link or a
/// mount point, which name another entry. A cloud placeholder's tag is not
/// one.
pub(crate) fn is_name_surrogate(reparse_tag: u32) -> bool {
    reparse_tag & 0x2000_0000 != 0
}
