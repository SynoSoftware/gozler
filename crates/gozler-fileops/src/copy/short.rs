//! Gozler's own copy of a small, ordinary file from or to a share. It asks
//! less than `CopyFile2` does, and a question to a server can be a round trip
//! (D17). `CopyFile2` copies every other file.

use gozler_winfs::{Access, BasicInfo, Reparse, RingOpen, create_ring_destination, open_entry};

use super::File;
use super::streams::{SETTABLE, set_basic};
use crate::win32::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_NORMAL,
};

/// One read and one write carry a file up to this size.
const LONGEST: u64 = 64 * 1024;

/// How a short copy ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Short {
    Whole,
    /// The file has more than its bytes, its date and its attributes, or it
    /// changed since it was listed. Nothing is at the destination.
    Special,
    /// A drive does not take one of the steps, or the folder refuses the file.
    /// `CopyFile2` tells which: when it can copy the file, the drive takes no
    /// other short copy either. Nothing is at the destination.
    Refused,
    /// It failed with `error`, and a part of the file stays at the destination,
    /// because its delete failed too, with `cleanup`.
    Partial {
        error: u32,
        cleanup: u32,
    },
}

/// Whether the listing shows nothing in `file` that a short copy would lose.
pub(super) fn suits(file: &File) -> bool {
    file.size <= LONGEST
        && file.reparse_tag == 0
        && file.ea_size == Some(0)
        && is_ordinary(file.attributes)
}

fn is_ordinary(attributes: u32) -> bool {
    attributes & !(SETTABLE | FILE_ATTRIBUTE_NORMAL) == 0
}

/// Copies the file `from`, of `size` bytes, to `to`, where nothing may be. A
/// copy to a share is written `unbuffered`, so that a full server refuses the
/// bytes before the copy counts as whole. A copy that fails deletes what it
/// made, or says that it could not ([`Short::Partial`]).
pub(super) fn copy(from: &[u16], to: &[u16], size: u64, unbuffered: bool) -> Result<Short, u32> {
    let source = open_entry(from, Access::Read, Reparse::Follow).map_err(|error| error.code)?;
    let basic = source.basic_info().map_err(|error| error.code)?;
    if !is_ordinary(basic.attributes) {
        return Ok(Short::Special);
    }
    // One byte more shows a file that has grown.
    let mut bytes = vec![0; size as usize + 1];
    let read = source.read_at(0, &mut bytes).map_err(|error| error.code)?;
    if read as u64 != size {
        return Ok(Short::Special);
    }
    match source.has_other_streams() {
        Ok(false) => {}
        Ok(true) => return Ok(Short::Special),
        Err(error) => return refused(error.code),
    }
    let open = RingOpen {
        unbuffered,
        overlapped: false,
    };
    let copy = match create_ring_destination(to, open) {
        Ok(copy) => copy,
        Err(error) => return refused(error.code),
    };
    // Last, so that the write does not change the date. The copy keeps its own
    // creation time and is marked for archiving, as `CopyFile2` leaves it.
    let basic = BasicInfo {
        attributes: basic.attributes | FILE_ATTRIBUTE_ARCHIVE,
        creation: 0,
        last_access: 0,
        ..basic
    };
    let written = (copy.write(&bytes[..read]).map_err(|error| error.code))
        .and_then(|()| set_basic(&copy, basic));
    let Err(error) = written else {
        return Ok(Short::Whole);
    };
    match copy.delete_classic() {
        Ok(()) => refused(error),
        // What stays there would make `CopyFile2` find the name taken.
        Err(cleanup) => Ok(Short::Partial {
            error,
            cleanup: cleanup.code,
        }),
    }
}

/// `error` of a step that `CopyFile2` takes in another way, or not at all.
/// A Windows server, for one, refuses an unbuffered write that is not a whole
/// number of its disk's sectors.
fn refused(error: u32) -> Result<Short, u32> {
    match error {
        ERROR_ACCESS_DENIED
        | ERROR_INVALID_FUNCTION
        | ERROR_INVALID_PARAMETER
        | ERROR_NOT_SUPPORTED => Ok(Short::Refused),
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::*;
    use crate::receive::verbatim;
    use crate::tests::Scratch;
    use crate::win32::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY};

    /// A later synchronization takes a copy without its source's date for a
    /// changed file, and a copy without a second stream loses data that no
    /// message names.
    #[test]
    fn a_short_copy_keeps_date_and_attributes_and_leaves_other_streams_to_windows() {
        let scratch = Scratch::new("short-copy");
        let units = |path: &Path| verbatim(&path.as_os_str().encode_wide().collect::<Vec<_>>());
        let from = units(&scratch.write("source.txt", b"gozler"));
        let to = units(&scratch.path("copy.txt"));
        let basic = BasicInfo {
            creation: 0,
            last_access: 0,
            last_write: 133_000_000_000_000_000,
            attributes: FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN,
        };
        let source = open_entry(&from, Access::SetAttributes, Reparse::Open).expect("it opens");
        set_basic(&source, basic).expect("the source takes them");
        drop(source);

        assert_eq!(copy(&from, &to, 6, false), Ok(Short::Whole));
        let bytes = std::fs::read(scratch.path("copy.txt")).expect("read the copy");
        assert_eq!(bytes, b"gozler");
        let made = open_entry(&to, Access::DeleteReadOnly, Reparse::Open).expect("it opens");
        let found = made.basic_info().expect("read its dates");
        assert_eq!(found.last_write, basic.last_write);
        assert_eq!(found.attributes, basic.attributes | FILE_ATTRIBUTE_ARCHIVE);
        // The folder of the test cannot delete a read-only file.
        made.delete_classic().expect("delete the copy");
        drop(made);
        let source = open_entry(&from, Access::DeleteReadOnly, Reparse::Open).expect("it opens");
        source.delete_classic().expect("delete the source");
        drop(source);

        let marked = units(&scratch.write("marked.txt", b"gozler"));
        scratch.write("marked.txt:Zone.Identifier", b"[ZoneTransfer]");
        assert_eq!(copy(&marked, &to, 6, false), Ok(Short::Special));
        assert!(!scratch.path("copy.txt").exists());
    }
}
