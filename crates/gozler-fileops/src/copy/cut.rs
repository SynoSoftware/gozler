//! Which file at a destination is one that a copy began and did not finish.
//!
//! A copy gives its destination the last write time
//! [`UNFINISHED`](crate::conflicts::UNFINISHED), as robocopy does, until the
//! source's time replaces it at the end. The Windows engine does so once the
//! copy takes longer than [`MARK_AFTER`]. A shorter one gets no mark, because
//! each call per file slows a copy of many small files. What a crash cuts of it
//! is known by its bytes ([`is_cut`]), which only Continue and a retry read, as
//! they read those of a copy that a move did not get to delete the source of
//! ([`is_whole`]). The ring marks each file at once, because it gives the file
//! its size rounded up to whole sectors, and [`is_cut`] knows only one of the
//! source's size.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gozler_winfs::{Access, Entry, Reparse, open_entry};

use super::Copying;
use super::streams::has_same_streams;
use crate::retry::retry;
use crate::win32::ERROR_REQUEST_ABORTED;

/// How long a copy of the Windows engine runs before its destination gets the
/// mark.
pub(super) const MARK_AFTER: Duration = Duration::from_secs(1);

/// The size from which a Replace writes the new file beside the old one. The
/// second name then costs about 1 % of the copy or less; for small files it
/// would be a third of it on a share.
pub(super) const BESIDE_FROM: u64 = 32 << 20;

/// What the name of the file that a Replace writes beside the old one ends in.
const BESIDE: &str = ".gozler-part";

/// The most UTF-16 units of a name in a folder.
const MAX_NAME: usize = 255;

/// The name beside `name` that a Replace writes the new file to, so that the
/// old one stays until the new one is whole; `None` when it is too long. No
/// other program makes a file of this name, so one that is there is what an
/// interrupted copy left.
pub(super) fn beside(name: &[u16]) -> Option<Vec<u16>> {
    let beside: Vec<u16> = name.iter().copied().chain(BESIDE.encode_utf16()).collect();
    (beside.len() <= MAX_NAME).then_some(beside)
}

const PAGE: usize = 4096;
const READ: usize = 256 * PAGE;

/// Whether the file at `to` holds what a cut copy of `from` leaves: a file of
/// the source's size, of which each page equals the source's or was never
/// written and reads as zeros. A copy that the person edited since holds other
/// bytes. Fails when one of them cannot be read, and with
/// [`ERROR_REQUEST_ABORTED`] once the copy is cancelled.
pub(super) fn is_cut(copying: &Copying, from: &[u16], to: &[u16]) -> Result<bool, u32> {
    let Some((source, copy)) = open_both(copying.cancel, from, to)? else {
        return Ok(false);
    };
    all_pages(copying, &source, &copy, |expected, found| {
        found == expected || found.iter().all(|&byte| byte == 0)
    })
}

/// Whether the file at `to` is a cut copy of `from` that still lacks bytes.
/// [`is_cut`] cannot tell: a whole copy holds what a cut one leaves too.
pub(super) fn is_partial(copying: &Copying, from: &[u16], to: &[u16]) -> Result<bool, u32> {
    let Some((source, copy)) = open_both(copying.cancel, from, to)? else {
        return Ok(false);
    };
    let lacks = Cell::new(false);
    let is_cut = all_pages(copying, &source, &copy, |expected, found| {
        found == expected || {
            lacks.set(true);
            found.iter().all(|&byte| byte == 0)
        }
    })?;
    Ok(is_cut && lacks.get())
}

/// Whether the file at `to` is a whole copy of `from`, so that a move may
/// delete `from`: it has the same bytes, and the same alternate data streams
/// and extended attributes where the volume keeps them. Without that test of
/// the volume, no copy on a server that keeps none would ever be whole, and
/// Continue would copy each such file again. Fails as [`is_cut`] does.
pub(super) fn is_whole(copying: &Copying, from: &[u16], to: &[u16]) -> Result<bool, u32> {
    let Some((source, copy)) = open_both(copying.cancel, from, to)? else {
        return Ok(false);
    };
    let size = |file: &Entry| (file.stat().map(|stat| stat.size)).map_err(|error| error.code);
    let tag = copy.attribute_tag().map_err(|error| error.code)?;
    Ok(tag.reparse_tag == 0
        && size(&source)? == size(&copy)?
        && all_pages(copying, &source, &copy, |expected, found| found == expected)?
        && (!copying.target.streams || has_same_streams(&source, &copy)?))
}

/// Opens a source and its copy to read them. `None` when both paths lead to
/// one file, as two shares of one folder do: it equals itself, and a move that
/// took it for a copy would delete the only one.
fn open_both(cancel: &AtomicBool, from: &[u16], to: &[u16]) -> Result<Option<(Entry, Entry)>, u32> {
    let open = |path: &[u16], reparse| {
        retry(cancel, || {
            open_entry(path, Access::Read, reparse).map_err(|error| error.code)
        })
    };
    let source = open(from, Reparse::Follow)?;
    let copy = open(to, Reparse::Open)?;
    let identity = |file: &Entry| file.current_identity().map_err(|error| error.code);
    let is_one = identity(&source)? == identity(&copy)?;
    Ok((!is_one).then_some((source, copy)))
}

/// Whether `accepts` takes each page of `copy`, up to its end, beside the
/// source's page.
fn all_pages(
    copying: &Copying,
    source: &Entry,
    copy: &Entry,
    accepts: impl Fn(&[u8], &[u8]) -> bool,
) -> Result<bool, u32> {
    let cancel = copying.cancel;
    let mut expected = vec![0; READ];
    let mut found = vec![0; READ];
    let mut offset = 0;
    loop {
        copying.pause.wait(cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(ERROR_REQUEST_ABORTED);
        }
        let read = read_full(copy, offset, &mut found)?;
        if read == 0 {
            return Ok(true);
        }
        if read_full(source, offset, &mut expected[..read])? < read {
            return Ok(false);
        }
        copying.progress.add_calls(2);
        let mut pages = expected[..read]
            .chunks(PAGE)
            .zip(found[..read].chunks(PAGE));
        if !pages.all(|(expected, found)| accepts(expected, found)) {
            return Ok(false);
        }
        offset += read as u64;
    }
}

/// Reads until `buffer` is full or the file ends, and returns the bytes read.
fn read_full(file: &Entry, offset: u64, buffer: &mut [u8]) -> Result<usize, u32> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = (file.read_at(offset + filled as u64, &mut buffer[filled..]))
            .map_err(|error| error.code)?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}
