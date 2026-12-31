//! Native listing and watch execution; all resource release stays off UI.

use super::{
    PanelEvent, ReadAsk, ReadEvent, Reading, Register, Registration, Side, Stop, reason, verbatim,
};
use crate::core::panel::{Entry, FolderChange, ReadFailure, give_sizes, join, sort_listing};
use crate::win::os_error;
use crate::win::work::OffThread;
use gozler_client::CancelToken;
use gozler_core::layout::{NotifyAction, walk_full_listing_buffer, walk_notify_buffer};
use gozler_core::winpath::{is_root, parent_of};
use gozler_winfs::{
    Access, FileIdentity, FolderWatch, Reparse, Signal, WatchEvent, WinError, open_entry,
    watch_folder,
};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DEV_NOT_EXIST, ERROR_DEVICE_NOT_CONNECTED, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_DATA, ERROR_INVALID_DRIVE, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
    ERROR_NO_MEDIA_IN_DRIVE, ERROR_NOT_READY, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND,
    WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;

/// One listing page, and one watch's buffer: 64 KiB, the most a network
/// share's watch takes.
const PAGE_WORDS: usize = 64 * 1024 / 8;

/// The errors with which a first wait on a watch says that Windows cannot
/// watch the folder, as on some network shares: the panel then does not
/// read it again in a loop. Any other error, as when the folder is deleted,
/// loses the watch, and the panel reads the folder again. A time does not
/// tell them apart, because a share can refuse late and a delete can come
/// at once.
const UNWATCHABLE: [u32; 3] = [
    ERROR_INVALID_FUNCTION.0,
    ERROR_NOT_SUPPORTED.0,
    ERROR_INVALID_PARAMETER.0,
];

/// How often a quiet watch checks that its folder's path still names the
/// folder, because a rename of the folder itself shows only in its parent.
const MOVED_CHECK: Duration = Duration::from_secs(2);

pub(crate) fn read(reading: Reading, _worker: &OffThread, cancel: &CancelToken) -> Registration {
    let registration = Registration(Arc::clone(&reading.notification));
    let closed = Arc::clone(&reading.closed);
    closed.store(false, Ordering::Release);
    read_and_watch(reading, cancel);
    // All listing/watch handles have dropped before removal can be granted.
    closed.store(true, Ordering::Release);
    registration
}

fn read_and_watch(reading: Reading, cancel: &CancelToken) {
    let Reading {
        side,
        ask,
        stop,
        notification,
        closed: _,
        delivery,
        registering,
        waker,
    } = reading;
    if stop.stopped() || cancel.is_cancelled() {
        return;
    }
    let generation = ask.generation;
    let deliver = |event| delivery.send(event);
    let armed = |watch: &FolderWatch| {
        if stop.stopped() {
            return false;
        }
        let (request, acknowledgment) =
            Register::new(watch.handle_value(), Arc::clone(&notification));
        let mut request = Some(request);
        let mut sent = false;
        waker.deliver(|| {
            if stop.stopped() {
                return false;
            }
            sent = registering
                .try_send(request.take().expect("registration is sent once"))
                .is_ok();
            sent
        });
        sent && acknowledgment.recv().is_ok() && !stop.stopped()
    };
    let Some((folder, identity, mut watch)) = read_folder(
        &ask,
        &stop,
        &|event| deliver(PanelEvent::Read { side, event }),
        &armed,
    ) else {
        return;
    };
    drop(ask);
    let Some(signal) = &stop.signal else {
        return;
    };
    follow(
        &folder,
        identity,
        &mut watch,
        signal,
        &stop,
        &|event| match event {
            Followed::Changes(changes) => deliver(PanelEvent::Changes {
                side,
                reading: generation,
                changes,
            }),
            Followed::Lost => deliver(PanelEvent::Lost {
                side,
                reading: generation,
            }),
        },
    );
}

pub(crate) fn free(
    (side, folder): (Side, String),
    _worker: &OffThread,
    cancel: &CancelToken,
) -> Option<PanelEvent> {
    if cancel.is_cancelled() {
        return None;
    }
    let free = gozler_winfs::free_space(&folder.encode_utf16().collect::<Vec<u16>>()).ok();
    Some(PanelEvent::Free { side, folder, free })
}

pub(crate) fn label(letter: char, worker: &OffThread, cancel: &CancelToken) -> Option<PanelEvent> {
    if cancel.is_cancelled() {
        return None;
    }
    let label = crate::win::shell::volume_label(&format!(r"{letter}:\"), worker)?;
    Some(PanelEvent::Label { letter, label })
}

/// Why `path` could not be opened. Access to a folder elsewhere than on
/// this PC's drives is `Other`, because running as administrator does not
/// open it ([`super::on_this_pc`]).
fn failure_of(error: &WinError, path: &str) -> ReadFailure {
    match WIN32_ERROR(error.code) {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_DRIVE => ReadFailure::Missing,
        ERROR_NOT_READY
        | ERROR_DEV_NOT_EXIST
        | ERROR_NO_MEDIA_IN_DRIVE
        | ERROR_DEVICE_NOT_CONNECTED => ReadFailure::NotReady,
        ERROR_ACCESS_DENIED if super::on_this_pc(&path.encode_utf16().collect::<Vec<_>>()) => {
            ReadFailure::Denied
        }
        _ => ReadFailure::Other,
    }
}

/// Opens the folder of `ask`, or the folder of the file it names with the
/// file to focus, or the nearest folder above it that exists and opens
/// when `ask` says so, opens its watch and gives it to `armed`, then lists it, sorted
/// by the panel's sort. Returns the folder, its identity and its watch,
/// which then follows it; `None` when the reading failed or stopped, which
/// `armed` answers with `false`, or the folder cannot be watched.
fn read_folder(
    ask: &ReadAsk,
    stop: &Stop,
    deliver: &dyn Fn(ReadEvent) -> bool,
    armed: &dyn Fn(&FolderWatch) -> bool,
) -> Option<(String, Option<FileIdentity>, FolderWatch)> {
    let generation = ask.generation;
    let failed = |error: &WinError, path: &str| {
        let failure = match failure_of(error, path) {
            ReadFailure::Missing => {
                match super::link_target(&path.encode_utf16().collect::<Vec<_>>()) {
                    Some(target) => ReadFailure::BrokenLink { target },
                    None => ReadFailure::Missing,
                }
            }
            failure => failure,
        };
        deliver(ReadEvent::Failed {
            generation,
            path: path.to_owned(),
            failure,
            reason: reason(error),
        });
        None
    };
    let mut path = ask.path.clone();
    let mut focus: Option<Box<[u16]>> = None;
    let folder = loop {
        match open_entry(&verbatim(&path), Access::Inspect, Reparse::Follow)
            .and_then(|entry| entry.attribute_tag())
        {
            Ok(tag) if tag.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 => {
                match open_entry(&verbatim(&path), Access::List, Reparse::Follow) {
                    Ok(folder) => break folder,
                    // Such as a folder saved by a window that ran as
                    // administrator.
                    Err(error)
                        if ask.nearest
                            && failure_of(&error, &path) == ReadFailure::Denied
                            && !is_root(&path) =>
                    {
                        path = parent_of(&path);
                    }
                    Err(error) => return failed(&error, &path),
                }
            }
            Ok(_) if focus.is_none() && !is_root(&path) => {
                let name = path
                    .trim_end_matches('\\')
                    .rsplit('\\')
                    .next()
                    .unwrap_or("");
                focus = Some(name.encode_utf16().collect());
                path = parent_of(&path);
            }
            Ok(_) => {
                let error = WinError {
                    code: ERROR_PATH_NOT_FOUND.0,
                    context: "a file's folder",
                };
                return failed(&error, &path);
            }
            Err(error)
                if ask.nearest
                    && matches!(
                        failure_of(&error, &path),
                        ReadFailure::Missing | ReadFailure::Denied
                    )
                    && !is_root(&path) =>
            {
                path = parent_of(&path);
            }
            Err(error) => return failed(&error, &path),
        }
        if stop.stopped() {
            return None;
        }
    };
    // Before the listing, so a change while it runs is kept.
    let watch = watch_folder(&verbatim(&path), PAGE_WORDS).ok();
    if watch.as_ref().is_some_and(|watch| !armed(watch)) {
        return None;
    }
    if !deliver(ReadEvent::Opened {
        generation,
        folder: path.clone(),
    }) {
        return None;
    }
    let mut page = vec![0u64; PAGE_WORDS];
    let mut entries = Vec::new();
    loop {
        if stop.stopped() {
            return None;
        }
        match folder.read_listing(&mut page) {
            Ok(Some(bytes)) => match walk_full_listing_buffer(bytes) {
                Ok(listed) => entries.extend(
                    listed
                        .into_iter()
                        .filter(|e| e.name != [u16::from(b'.')] && e.name != [u16::from(b'.'); 2])
                        .map(|e| {
                            Entry::new(
                                e.name.into_boxed_slice(),
                                e.attributes,
                                e.size,
                                e.last_write,
                            )
                            .created(e.created)
                            .linked(e.reparse_tag.is_some_and(super::is_link_tag))
                        }),
                ),
                Err(_) => {
                    let error = WinError {
                        code: ERROR_INVALID_DATA.0,
                        context: "FILE_FULL_DIR_INFO",
                    };
                    return failed(&error, &path);
                }
            },
            Ok(None) => break,
            Err(error) => return failed(&error, &path),
        }
    }
    let identity = folder.identity().ok();
    drop(folder);
    if path == ask.path {
        give_sizes(&mut entries, &ask.sizes.values());
    }
    sort_listing(&mut entries, ask.sort);
    if !deliver(ReadEvent::Listed {
        generation,
        folder: path.clone(),
        entries,
        focus,
    }) {
        return None;
    }
    Some((path, identity, watch?))
}

/// What the name that a watch reported is now.
enum Found {
    Entry(Entry),
    Gone,
    /// Windows did not say.
    Unknown,
}

/// The entry `name` of `folder` as it is now. A file that Windows does not
/// open, because its own permissions grant nothing or because Windows itself
/// holds it, as it holds its page file, is still there.
fn stat(folder: &str, name: &[u16]) -> Found {
    let is_gone = |error: &io::Error| {
        [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
            .iter()
            .any(|gone| error.raw_os_error() == Some(gone.0 as i32))
    };
    let path = verbatim(&join(folder, &String::from_utf16_lossy(name)));
    let found = opened(&path, name).map_err(os_error).or_else(|error| {
        if is_gone(&error) {
            Err(error)
        } else {
            recorded(&path, name)
        }
    });
    match found {
        Ok(entry) => Found::Entry(entry),
        Err(error) if is_gone(&error) => Found::Gone,
        Err(_) => Found::Unknown,
    }
}

/// The entry `name` at `path` as its folder records it, which needs no
/// access to the entry: the standard library reads that record
/// (`FindFirstFileExW`) when Windows refuses the open.
fn recorded(path: &[u16], name: &[u16]) -> io::Result<Entry> {
    let found = std::fs::symlink_metadata(OsString::from_wide(path))?;
    let attributes = found.file_attributes();
    let is_folder = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let size = if is_folder { 0 } else { found.file_size() };
    let modified = found.last_write_time() as i64;
    Ok(Entry::new(name.into(), attributes, size, modified)
        .created(found.creation_time() as i64)
        .linked(found.file_type().is_symlink()))
}

/// The entry `name` at `path`, under its long name when a watch named it by
/// its short (8.3) one.
fn opened(path: &[u16], name: &[u16]) -> Result<Entry, WinError> {
    let entry = open_entry(path, Access::Inspect, Reparse::Open)?;
    let tag = entry.attribute_tag()?;
    let stat = entry.stat()?;
    // The long name when Windows gives the entry's path, else the name the
    // watch reported, so the entry never goes for want of its long name.
    let long = || {
        let full = entry.final_path().ok()?;
        let at = full.iter().rposition(|&unit| unit == u16::from(b'\\'))?;
        Some(full[at + 1..].into())
    };
    let name: Box<[u16]> = name
        .contains(&u16::from(b'~'))
        .then(long)
        .flatten()
        .unwrap_or_else(|| name.into());
    let is_folder = tag.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let size = if is_folder { 0 } else { stat.size };
    Ok(Entry::new(name, tag.attributes, size, stat.last_write)
        .created(stat.created)
        .linked(super::is_link_tag(tag.reparse_tag)))
}

/// The changes a watch's buffer holds, read again from the disk by name.
fn changes(folder: &str, bytes: &[u8]) -> Option<Vec<FolderChange>> {
    let mut changes = Vec::new();
    let mut renamed: Option<Box<[u16]>> = None;
    for notified in walk_notify_buffer(bytes).ok()? {
        let name: Box<[u16]> = notified.name.into_boxed_slice();
        let now = |present: fn(Entry) -> FolderChange| match stat(folder, &name) {
            Found::Entry(entry) => Some(present(entry)),
            Found::Gone => Some(FolderChange::Gone(name.clone())),
            // The row keeps what it shows.
            Found::Unknown => None,
        };
        match notified.action {
            NotifyAction::Removed => changes.push(FolderChange::Gone(name)),
            NotifyAction::RenamedFrom => {
                changes.extend(renamed.replace(name).map(FolderChange::Gone));
            }
            NotifyAction::RenamedTo => match (renamed.take(), stat(folder, &name)) {
                (Some(from), Found::Entry(to)) => {
                    changes.push(FolderChange::Renamed { from, to });
                }
                (Some(from), Found::Gone | Found::Unknown) => {
                    changes.push(FolderChange::Gone(from));
                }
                (None, _) => changes.extend(now(FolderChange::Added)),
            },
            NotifyAction::Added => changes.extend(now(FolderChange::Added)),
            NotifyAction::Modified => changes.extend(now(FolderChange::Modified)),
        }
    }
    changes.extend(renamed.map(FolderChange::Gone));
    Some(changes)
}

/// What a watch reports.
enum Followed {
    Changes(Vec<FolderChange>),
    Lost,
}

/// Reports each change of `folder` that `watch` reads, until `signal`
/// stops it, or until it loses changes or `folder` names another folder
/// than the one of `identity`, after which the panel reads the folder again
/// on its next admitted reading.
fn follow(
    folder: &str,
    identity: Option<FileIdentity>,
    watch: &mut FolderWatch,
    signal: &Signal,
    stop: &Stop,
    deliver: &dyn Fn(Followed) -> bool,
) {
    let mut watched = false;
    loop {
        let read = watch.next(signal, MOVED_CHECK);
        if stop.stopped() {
            return;
        }
        match read {
            Ok(WatchEvent::Stopped) => return,
            Err(error) if !watched && UNWATCHABLE.contains(&error.code) => return,
            Err(_) | Ok(WatchEvent::Changes([])) => {
                deliver(Followed::Lost);
                return;
            }
            Ok(WatchEvent::Changes(bytes)) => match changes(folder, bytes) {
                Some(changes) => {
                    if !deliver(Followed::Changes(changes)) {
                        return;
                    }
                }
                None => {
                    deliver(Followed::Lost);
                    return;
                }
            },
            Ok(WatchEvent::Quiet) => {}
        }
        if moved(folder, identity) {
            deliver(Followed::Lost);
            return;
        }
        watched = true;
    }
}

/// Whether `folder` no longer opens the folder of `identity`, as when
/// another program renamed it, so the panel's rows are another folder's.
fn moved(folder: &str, identity: Option<FileIdentity>) -> bool {
    let Some(identity) = identity else {
        return false;
    };
    open_entry(&verbatim(folder), Access::Inspect, Reparse::Follow)
        .and_then(|entry| entry.identity())
        .map_or(true, |now| now != identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A changed file that nobody may open must keep its row in the panel. A
    /// process with the backup privilege, as on GitHub, may open it anyway.
    #[test]
    fn a_file_that_grants_nothing_is_still_there() {
        let folder = std::env::temp_dir().join(format!("gozler-denied-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("denied.txt");
        std::fs::write(&file, b"12345").unwrap();
        let denied = Command::new("icacls")
            .arg(&file)
            .arg("/inheritance:r")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        let folder_path = folder.to_str().unwrap();
        let name: Vec<u16> = "denied.txt".encode_utf16().collect();
        let found = stat(folder_path, &name);
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&folder).unwrap();

        assert!(denied.success(), "the file still grants access");
        let Found::Entry(entry) = found else {
            panic!("a file that exists was not found");
        };
        assert_eq!((&*entry.name, entry.size), (&name[..], 5));
    }
}
