//! The report file of an ended operation: the entries it was for and the
//! entries it lists, which can be 100,000 each. Its folders stand in a table
//! that the listed entries name by index, so they share them again when they
//! are read.
//!
//! Its keys are a saved format, as those of the saved file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{SavedPath, saved_paths};
use crate::conflicts::Before;
use crate::delete::Stayed;
use crate::operation::{Listed, OperationId, Place, Reason, Rename, Request};
use crate::win32::ERROR_INVALID_DATA;

/// The most bytes that are read of a report, far above one of 100,000
/// entries, so a damaged file cannot take the memory of the window.
pub(super) const LIMIT: u64 = 256 * 1024 * 1024;

const PREFIX: &str = "operations-report-";
const SUFFIX: &str = ".json";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Report {
    sources: Vec<PathBuf>,
    renames: Vec<Rename>,
    listed: Vec<Listed>,
}

impl Report {
    /// Puts the operation's entries back in `request`, and returns what it
    /// lists.
    pub(super) fn restore(self, request: &mut Request) -> Vec<Listed> {
        match request {
            Request::Copy { sources, .. }
            | Request::Move { sources, .. }
            | Request::Delete { sources } => *sources = self.sources,
            Request::Rename { entries, .. } => *entries = self.renames,
            Request::Synchronize { .. } | Request::NewFolder { .. } => {}
        }
        self.listed
    }
}

#[derive(Serialize, Deserialize)]
struct SavedReport {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<SavedPath>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    renames: Vec<SavedRename>,
    folders: Vec<SavedPath>,
    listed: Vec<SavedListed>,
}

/// Listed entries, with the folders that they name by index.
#[derive(Serialize, Deserialize)]
pub(super) struct SavedList {
    folders: Vec<SavedPath>,
    listed: Vec<SavedListed>,
}

/// An entry of a batch rename that ended, which never runs again, so it
/// needs nothing to find the entry by.
#[derive(Serialize, Deserialize)]
struct SavedRename {
    path: SavedPath,
    name: SavedPath,
}

#[derive(Serialize, Deserialize)]
struct SavedListed {
    path: SavedPath,
    reason: Reason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    /// [`Place::folder`], as its index in `folders`; no key without a place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<usize>,
    /// [`Place::name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<SavedPath>,
    /// [`Before::arrived`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    arrived: bool,
    /// [`Before::unfinished`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unfinished: Option<(i64, i64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stayed: Option<SavedStayed>,
}

/// [`Stayed`].
#[derive(Serialize, Deserialize)]
struct SavedStayed {
    volume: u64,
    /// The file ID in hexadecimal, because JSON numbers cannot hold 128 bits
    /// exactly.
    file: String,
    at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    emptied: bool,
}

impl From<Stayed> for SavedStayed {
    fn from(stayed: Stayed) -> Self {
        SavedStayed {
            volume: stayed.volume,
            file: format!("{:032x}", stayed.file),
            at: stayed.at,
            emptied: stayed.emptied,
        }
    }
}

impl SavedStayed {
    /// `None` when the ID is damaged, so the entry is listed and never deleted
    /// by a retry.
    fn restore(self) -> Option<Stayed> {
        Some(Stayed {
            volume: self.volume,
            file: u128::from_str_radix(&self.file, 16).ok()?,
            at: self.at,
            emptied: self.emptied,
        })
    }
}

impl SavedList {
    pub(super) fn new(listed: &[Listed]) -> SavedList {
        let mut folders = Vec::new();
        let mut indices: HashMap<&Path, usize> = HashMap::new();
        let listed = (listed.iter())
            .map(|entry| {
                let to = entry.to.as_ref();
                let before = to.map(|to| to.before).unwrap_or_default();
                SavedListed {
                    path: SavedPath::new(&entry.path),
                    reason: entry.reason,
                    size: entry.size,
                    folder: to.map(|to| {
                        *indices.entry(&*to.folder).or_insert_with(|| {
                            folders.push(SavedPath::new(&to.folder));
                            folders.len() - 1
                        })
                    }),
                    name: to
                        .and_then(|to| to.name.as_ref())
                        .map(|name| SavedPath::new(Path::new(name))),
                    arrived: before.arrived,
                    unfinished: before.unfinished,
                    stayed: entry.stayed.map(SavedStayed::from),
                }
            })
            .collect();
        SavedList { folders, listed }
    }

    /// `None` when an entry names a folder that is not there.
    pub(super) fn restore(self) -> Option<Vec<Listed>> {
        let folders: Vec<Arc<Path>> = (self.folders.iter())
            .map(|folder| folder.path().into())
            .collect();
        (self.listed.into_iter())
            .map(|entry| {
                let to = match entry.folder {
                    Some(folder) => Some(Place {
                        folder: Arc::clone(folders.get(folder)?),
                        name: entry.name.map(|name| name.path().into_os_string()),
                        before: Before {
                            arrived: entry.arrived,
                            unfinished: entry.unfinished,
                            ..Before::default()
                        },
                    }),
                    None => None,
                };
                Some(Listed {
                    path: entry.path.path(),
                    reason: entry.reason,
                    size: entry.size,
                    to,
                    stayed: entry.stayed.and_then(SavedStayed::restore),
                })
            })
            .collect()
    }
}

/// The report of an operation that was for `request` and lists `listed`, as
/// the file holds it.
pub(super) fn text(request: &Request, listed: &[Listed]) -> io::Result<Vec<u8>> {
    let SavedList { folders, listed } = SavedList::new(listed);
    let (sources, renames) = match request {
        Request::Copy { sources, .. }
        | Request::Move { sources, .. }
        | Request::Delete { sources } => (saved_paths(sources), Vec::new()),
        Request::Rename { entries, .. } => {
            let renames = (entries.iter())
                .map(|entry| SavedRename {
                    path: SavedPath::new(&entry.path),
                    name: SavedPath::new(&entry.name),
                })
                .collect();
            (Vec::new(), renames)
        }
        Request::Synchronize { .. } | Request::NewFolder { .. } => (Vec::new(), Vec::new()),
    };
    let report = SavedReport {
        sources,
        renames,
        folders,
        listed,
    };
    serde_json::to_vec(&report).map_err(io::Error::other)
}

/// Reads the report file at `path`.
///
/// # Errors
///
/// Windows' code of the open or the read that failed, or
/// [`ERROR_INVALID_DATA`] when the report is malformed or longer than `limit`.
pub(super) fn read(path: &Path, limit: u64) -> Result<Report, u32> {
    let code =
        |error: io::Error| (error.raw_os_error()).map_or(ERROR_INVALID_DATA, |code| code as u32);
    let mut text = Vec::new();
    let file = File::open(path).map_err(code)?;
    (file.take(limit + 1).read_to_end(&mut text)).map_err(code)?;
    if text.len() as u64 > limit {
        return Err(ERROR_INVALID_DATA);
    }
    parse(&text).ok_or(ERROR_INVALID_DATA)
}

fn parse(text: &[u8]) -> Option<Report> {
    let saved: SavedReport = serde_json::from_slice(text).ok()?;
    let list = SavedList {
        folders: saved.folders,
        listed: saved.listed,
    };
    let listed = list.restore()?;
    Some(Report {
        sources: saved.sources.iter().map(SavedPath::path).collect(),
        renames: (saved.renames.iter())
            .map(|entry| Rename::new(entry.path.path(), entry.name.path()))
            .collect(),
        listed,
    })
}

/// The name of the report of the operation `id`, which ended at `time`, a
/// `FILETIME`. Ids start again with each queue while the reports stay, so the
/// time tells them apart.
pub(crate) fn name(id: OperationId, time: i64) -> String {
    format!("{PREFIX}{time:x}-{}{SUFFIX}", id.0)
}

/// Whether `name` is a name that [`name`] gives. The queue deletes the file
/// that a saved operation names, and a hand-edited file could name another.
pub(super) fn is_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
        .is_some_and(|key| {
            !key.is_empty()
                && (key.bytes()).all(|unit| unit.is_ascii_alphanumeric() || unit == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{Destination, Skipped};
    use crate::win32::ERROR_FILE_NOT_FOUND;
    use crate::{Policy, Refusal};

    fn copy(sources: Vec<PathBuf>) -> Request {
        Request::Copy {
            sources,
            destination: Destination::Folder(PathBuf::from("out")),
            policy: Policy::default(),
            left_out: Vec::new(),
        }
    }

    /// The only record of what was not copied must come back whole, or a
    /// retry after a restart writes a file to the wrong folder or under the
    /// wrong name. The folder comes back as one, because 100,000 copies of
    /// it are the memory that sharing saves.
    #[test]
    fn a_report_reads_back_with_its_places() {
        let folder: Arc<Path> = Path::new("out").into();
        let to = |name: Option<&str>| {
            Some(Place {
                folder: Arc::clone(&folder),
                name: name.map(Into::into),
                before: Before {
                    arrived: true,
                    unfinished: Some((3, 4)),
                    ..Before::default()
                },
            })
        };
        let listed = vec![
            Listed {
                path: PathBuf::from("a.txt"),
                reason: Reason::Failed(32),
                size: Some(7),
                to: to(None),
                stayed: Some(Stayed {
                    volume: 5,
                    file: u128::MAX - 1,
                    at: 6,
                    emptied: true,
                }),
            },
            Listed {
                path: PathBuf::from("b.txt"),
                reason: Reason::Skipped(Skipped::Newer),
                size: Some(0),
                to: to(Some("c.txt")),
                stayed: None,
            },
            Listed::new(
                PathBuf::from("d.txt"),
                Reason::Refused(Refusal::TooLittleSpace {
                    needed: 2,
                    free: 1,
                    at_least: true,
                }),
            ),
        ];
        let request = copy(vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")]);
        let text = text(&request, &listed).expect("serialize");
        let mut restored = copy(Vec::new());
        let read = parse(&text).expect("parse").restore(&mut restored);
        assert_eq!((&restored, &read), (&request, &listed));
        let folders: Vec<_> = (read.iter())
            .filter_map(|entry| entry.to.as_ref())
            .map(|to| &to.folder)
            .collect();
        assert!(Arc::ptr_eq(folders[0], folders[1]));
    }

    /// The file can hold anything after a crash or an edit, and the window
    /// must still start.
    #[test]
    fn a_malformed_report_is_refused() {
        let folder_out_of_range =
            br#"{"folders":["out"],"listed":[{"path":"a","reason":"no-space","folder":1}]}"#;
        let cut = br#"{"folders":["out"],"listed":[{"path":"a","#;
        for text in [&folder_out_of_range[..], cut, b"", b"[]", &[0xff; 16]] {
            assert_eq!(parse(text), None, "{}", String::from_utf8_lossy(text));
        }
    }

    /// A report that something else wrote over must not take the memory of
    /// the window at the start; the one at the limit still loads.
    #[test]
    fn a_missing_or_oversized_report_is_refused() {
        let name = format!("gozler-fileops-report-{}.json", std::process::id());
        let path = std::env::temp_dir().join(name);
        let text = text(&copy(Vec::new()), &[]).expect("serialize");
        std::fs::write(&path, &text).expect("write the report");
        let size = text.len() as u64;
        let read_with = [size, size - 1].map(|limit| read(&path, limit).err());
        std::fs::remove_file(&path).expect("delete the report");
        assert_eq!(read_with, [None, Some(ERROR_INVALID_DATA)]);
        assert_eq!(read(&path, size), Err(ERROR_FILE_NOT_FOUND));
    }

    /// The queue deletes the report that a saved operation names, so a name
    /// that leads out of the folder would delete a file of the person's.
    #[test]
    fn only_a_report_name_is_a_report() {
        assert!(is_name(&name(OperationId(7), 134_000_000_000_000_000)));
        for other in [
            "ui.json",
            "operations-report-.json",
            r"operations-report-..\ui.json",
            "operations-report-/../ui.json",
        ] {
            assert!(!is_name(other), "{other}");
        }
    }
}
