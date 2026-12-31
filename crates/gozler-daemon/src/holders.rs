//! The service's answer to [`Request::Holders`]: which programs use the files
//! and folders a client asks about. The service sees the programs that run as
//! administrator or as another user, which Windows does not let the window
//! read. It only looks: the window frees a file, with the person's own
//! permission (DESIGN.md: Unlock).
//!
//! It reads nothing until a client asks. A client gets only the files whose
//! folder it may list, by the rule a search follows. The paths it sends are
//! only compared. The service opens the folder of a file in use, whose path
//! Windows gave, to read its permissions, and only on a local disk.
//!
//! [`Request::Holders`]: gozler_core::proto::Request::Holders

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gozler_core::proto::{Holders, HoldersRequest, OpenIn, Response, UsedFile};
use gozler_core::query::Viewer;
use gozler_winfs::{Also, Asked, Wanted};
use parking_lot::Mutex;

/// How long an answer may take, the wait for other clients' included. It is
/// shorter than the wait of a stopped delete or move in the window.
const MOST_TIME: Duration = Duration::from_secs(8);

/// Taken for each answer, because each reads every handle of the PC, some
/// tens of MB.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The reply to [`Request::Holders`]. It takes about a second, so it runs on
/// the blocking pool, and it ends early once `stop` is set.
///
/// [`Request::Holders`]: gozler_core::proto::Request::Holders
pub(crate) fn answer(request: HoldersRequest, viewer: Viewer<'_>, stop: &AtomicBool) -> Response {
    let started = Instant::now();
    let Some(_turn) = ONE_AT_A_TIME.try_lock_for(MOST_TIME) else {
        return Response::Holders(Holders {
            files: Vec::new(),
            protected: 0,
            late: true,
        });
    };
    let stopped = || stop.load(Ordering::Relaxed) || started.elapsed() > MOST_TIME;
    let asked = Asked::new(request.paths);
    // Not a program that runs from a share: for a client who does not see
    // every file, `Seen::may_see` opens each file's folder, and as SYSTEM it
    // would sign in to a server that any user can choose.
    let wanted: Wanted = Arc::new(move |path: &[u16]| {
        asked.above(path).is_some() && !gozler_winfs::is_on_a_share(path)
    });
    let read = gozler_winfs::open_handles(&wanted, Also::default(), &stopped)
        .and_then(|open| Ok((open, gozler_winfs::mapped_files(&wanted, &stopped)?)));
    let (open, mapped) = match read {
        Ok(read) => read,
        Err(error) => {
            return crate::server::unsupported(&format!("could not read who uses files: {error}"));
        }
    };
    let mut seen = Seen {
        viewer,
        folders: HashMap::new(),
        files: HashMap::new(),
    };
    for handle in open.found {
        if let Some(file) = seen.file(handle.path, handle.is_folder) {
            file.open.push(OpenIn {
                process: handle.process,
                handle: handle.value as u64,
                access: handle.access,
            });
        }
    }
    for mapping in mapped {
        if let Some(file) = seen.file(mapping.path, false) {
            if mapping.is_program {
                file.running.push(mapping.process);
            } else {
                file.loaded.push(mapping.process);
            }
        }
    }
    Response::Holders(Holders {
        files: seen.files.into_values().collect(),
        protected: open.refused.len() as u32,
        late: open.late || stopped(),
    })
}

/// The files in use that the client may see.
struct Seen<'a> {
    viewer: Viewer<'a>,
    /// Whether the client may list each folder met so far.
    folders: HashMap<Vec<u16>, bool>,
    files: HashMap<Vec<u16>, UsedFile>,
}

impl Seen<'_> {
    /// The file at `path`, or `None` when the client may not see its name.
    fn file(&mut self, path: Vec<u16>, is_folder: bool) -> Option<&mut UsedFile> {
        if !self.may_see(&path) {
            return None;
        }
        Some(
            (self.files.entry(path)).or_insert_with_key(|path| UsedFile {
                path: path.clone(),
                is_folder,
                open: Vec::new(),
                running: Vec::new(),
                loaded: Vec::new(),
            }),
        )
    }

    fn may_see(&mut self, path: &[u16]) -> bool {
        let Viewer::Filtered(may_list) = self.viewer else {
            return true;
        };
        // With its backslash. The root folder of a volume, which ends with
        // one, stands for itself.
        let Some(end) = path.iter().rposition(|unit| *unit == u16::from(b'\\')) else {
            return false;
        };
        let folder = &path[..=end];
        if let Some(&may) = self.folders.get(folder) {
            return may;
        }
        let may =
            gozler_winfs::read_descriptor_at(folder).is_ok_and(|descriptor| may_list(&descriptor));
        self.folders.insert(folder.to_vec(), may);
        may
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gozler_winfs::{Access, Reparse, open_entry};
    use std::os::windows::ffi::OsStrExt;

    /// A person who does not see every file learns of a file in use only
    /// when they may list its folder. A folder whose permissions do not read
    /// hides its files, so a wrong form of its path would hide every file.
    #[test]
    fn a_file_in_use_shows_only_to_who_may_list_its_folder() {
        let program = std::env::current_exe().expect("this test's path");
        let path: Vec<u16> = (r"\\?\".encode_utf16())
            .chain(program.as_os_str().encode_wide())
            .collect();
        let path = open_entry(&path, Access::Inspect, Reparse::Open)
            .and_then(|entry| entry.device_path())
            .expect("an NT path");
        let shows = |may_list: &dyn Fn(&[u8]) -> bool| {
            let mut seen = Seen {
                viewer: Viewer::Filtered(may_list),
                folders: HashMap::new(),
                files: HashMap::new(),
            };
            seen.file(path.clone(), false).is_some()
        };
        assert!(shows(&|_| true));
        assert!(!shows(&|_| false));
    }
}
