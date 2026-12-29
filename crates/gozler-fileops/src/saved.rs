//! Saved operations (D19): before a running copy, move or delete changes
//! its first file, the queue writes it to the saved file, and it removes it
//! when the operation ends. At the next start each saved operation is
//! offered as interrupted, for Continue or Dismiss.
//! Synchronization saves only its roots and Mirror intent; Continue requires
//! a fresh comparison and explicit commitment, never stale deletion approval.
//!
//! An operation that ended and still lists entries stays saved under a key of
//! its own, `ended`, so a version without reports ignores it instead of
//! offering it as interrupted. Its sources and its list are in a [`report`]
//! file of its own beside the saved file, because the saved file is written
//! whole each time any operation starts or ends, and 100,000 failed files in
//! it would delay every later copy.
//!
//! A retry of listed entries has the key `retries`, for the same reason: an
//! older version would copy its files into the destination itself. It names
//! its operation by the report, and its files are a second copy, so a damaged
//! retry never costs the operation its list.
//!
//! The keys are a saved format: an older entry that lacks a key keeps its
//! old meaning, as `AGENTS.md` asks of the wire, so a new key gets
//! `#[serde(default)]` with that meaning.

#[cfg(windows)]
pub(crate) mod orders;
mod report;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::again::{self, Rerun, Retry};
use crate::conflicts::Policy;
use crate::fit::NoFit;
use crate::operation::{
    Destination, End, Found, LeftOut, Listed, NoRoom, Outcome, Refusal, Rename, Request, Shortfalls,
};
use crate::renames::InUse;
use crate::settings::{
    CopyWorkers, Count, DeleteWorkers, Engine, LargeFileLimit, RingBlock, RingBuffer, RingHardDisk,
    RingSsd, SettingError, SpeedSettings,
};

#[cfg(windows)]
pub(crate) use report::name as report_name;

/// One saved operation, as the file holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    kind: Kind,
    sources: Vec<SavedPath>,
    /// The folder a copy or move keeps the entries' names in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination: Option<SavedPath>,
    /// The one entry's folder and new name, instead of `destination`, so
    /// v0.4.0, which reads no `named` and needs `destination`, leaves the
    /// operation out instead of continuing it under the entry's old name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    named: Option<SavedNamed>,
    /// The destination as the person typed it, instead of the two above, of
    /// an operation that was refused before prepare decided it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typed: Option<SavedPath>,
    /// An entry saved before the choice was recorded has none; see
    /// [`Self::policy`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    choice: Option<SavedChoice>,
    /// What the dialog left out of a copy or a move.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    left_out: Vec<SavedLeftOut>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mirror: Option<bool>,
    /// The person started this synchronization, so Continue goes on without a
    /// look at its comparison. No key: it was only being compared, or was saved
    /// before this was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    committed: Option<bool>,
    /// When the operation first ran, as a `FILETIME`, kept across Continue.
    /// No key: saved before it was recorded, so Continue finds no file
    /// unfinished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started: Option<i64>,
    /// A batch rename's entries; its `sources` are empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    renames: Vec<SavedRename>,
    /// Only for a batch rename: `fail` for Undo's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_use: Option<SavedInUse>,
    settings: SavedSettings,
}

/// An entry of a batch rename, with the name prepare decided and what finds
/// it whatever name it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SavedRename {
    path: SavedPath,
    name: SavedPath,
    volume: u64,
    /// The file ID in hexadecimal, because JSON numbers cannot hold 128 bits
    /// exactly.
    file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temporary: Option<SavedPath>,
}

/// [`LeftOut`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SavedLeftOut {
    path: SavedPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    cause: NoFit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SavedInUse {
    Number,
    Fail,
}

/// What a saved operation restores to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Restored {
    pub(crate) request: Request,
    pub(crate) started: Option<i64>,
    pub(crate) committed: bool,
    pub(crate) settings: SpeedSettings,
}

impl Saved {
    /// `None` for a new folder, which is one call, so nothing of it is left
    /// to continue. A rename is a move to a named destination, and is saved.
    pub(crate) fn new(request: &Request, started: i64, settings: &SpeedSettings) -> Option<Saved> {
        let mut saved = Saved::without_entries(request, settings)?;
        saved.started = Some(started);
        match request {
            Request::Copy {
                sources, left_out, ..
            }
            | Request::Move {
                sources, left_out, ..
            } => {
                saved.sources = saved_paths(sources);
                saved.left_out = (left_out.iter())
                    .map(|entry| SavedLeftOut {
                        path: SavedPath::new(&entry.path),
                        size: entry.size,
                        cause: entry.cause,
                    })
                    .collect();
            }
            Request::Delete { sources } => saved.sources = saved_paths(sources),
            Request::Rename { entries, .. } => {
                saved.renames = (entries.iter())
                    .filter_map(|entry| {
                        let found = entry.found.as_ref()?;
                        Some(SavedRename {
                            path: SavedPath::new(&entry.path),
                            name: SavedPath::new(&entry.name),
                            volume: found.volume,
                            file: format!("{:032x}", found.file),
                            temporary: (found.temporary.as_ref())
                                .map(|name| SavedPath::new(Path::new(name))),
                        })
                    })
                    .collect();
            }
            Request::Synchronize { .. } | Request::NewFolder { .. } => {}
        }
        Some(saved)
    }

    /// This synchronization, which the person started.
    pub(crate) fn committed(self) -> Saved {
        Saved {
            committed: Some(true),
            ..self
        }
    }

    /// What an operation is without its start and its selected entries, left
    /// out or not, of which it can have 100,000; only a synchronization,
    /// which has one, has it here. `None` for a new folder.
    fn without_entries(request: &Request, settings: &SpeedSettings) -> Option<Saved> {
        let kind = match request {
            Request::Copy { .. } => Kind::Copy,
            Request::Move { .. } => Kind::Move,
            Request::Delete { .. } => Kind::Delete,
            Request::Synchronize { .. } => Kind::Synchronize,
            Request::Rename { .. } => Kind::Rename,
            Request::NewFolder { .. } => return None,
        };
        let mut saved = Saved {
            kind,
            sources: Vec::new(),
            destination: None,
            named: None,
            typed: None,
            choice: None,
            left_out: Vec::new(),
            mirror: None,
            committed: None,
            started: None,
            renames: Vec::new(),
            in_use: None,
            settings: SavedSettings::from(settings),
        };
        match request {
            Request::Copy {
                destination,
                policy,
                ..
            }
            | Request::Move {
                destination,
                policy,
                ..
            } => {
                saved.choice = Some(SavedChoice::from(*policy));
                match destination {
                    Destination::Folder(folder) => {
                        saved.destination = Some(SavedPath::new(folder));
                    }
                    Destination::Named { folder, name } => {
                        saved.named = Some(SavedNamed {
                            folder: SavedPath::new(folder),
                            name: SavedPath::new(Path::new(name)),
                        });
                    }
                    Destination::Typed(path) => saved.typed = Some(SavedPath::new(path)),
                }
            }
            Request::Synchronize {
                source,
                destination,
                mirror,
            } => {
                saved.sources = vec![SavedPath::new(source)];
                saved.destination = Some(SavedPath::new(destination));
                saved.mirror = Some(*mirror);
            }
            Request::Rename { in_use, .. } => {
                saved.in_use = Some(match in_use {
                    InUse::Number => SavedInUse::Number,
                    InUse::Fail => SavedInUse::Fail,
                });
            }
            Request::Delete { .. } | Request::NewFolder { .. } => {}
        }
        Some(saved)
    }

    /// The rule that Continue uses. An entry without one gets Update changed
    /// files, whatever the default is now, so a later default never leaves
    /// out files that the operation was to replace.
    fn policy(&self) -> Policy {
        self.choice.map_or(Policy::UpdateChanged, Policy::from)
    }

    /// `None` when the settings are out of their ranges, as a hand-edited
    /// file can make them, a copy or move has no destination or more than
    /// one, or a new name is for several copied or moved entries.
    pub(crate) fn restore(&self) -> Option<Restored> {
        let settings = SpeedSettings::try_from(&self.settings).ok()?;
        let sources: Vec<PathBuf> = self.sources.iter().map(SavedPath::path).collect();
        let destination = match (&self.destination, &self.named, &self.typed) {
            (Some(folder), None, None) => Some(Destination::Folder(folder.path())),
            (None, Some(named), None) if sources.len() <= 1 => Some(Destination::Named {
                folder: named.folder.path(),
                name: named.name.path().into_os_string(),
            }),
            (None, None, Some(path)) => Some(Destination::Typed(path.path())),
            (None, None, None) => None,
            _ => return None,
        };
        let left_out = || {
            (self.left_out.iter())
                .map(|entry| LeftOut {
                    path: entry.path.path(),
                    size: entry.size,
                    cause: entry.cause,
                })
                .collect()
        };
        let request = match (self.kind, destination) {
            (Kind::Synchronize, Some(Destination::Folder(destination))) if sources.len() == 1 => {
                Request::Synchronize {
                    source: sources.into_iter().next()?,
                    destination,
                    mirror: self.mirror.unwrap_or_default(),
                }
            }
            (Kind::Synchronize, _) => return None,
            (Kind::Rename, None) if sources.is_empty() => Request::Rename {
                entries: (self.renames.iter())
                    .map(|saved| {
                        Some(Rename {
                            path: saved.path.path(),
                            name: saved.name.path(),
                            found: Some(Found {
                                volume: saved.volume,
                                file: u128::from_str_radix(&saved.file, 16).ok()?,
                                temporary: (saved.temporary.as_ref())
                                    .map(|name| name.path().into_os_string()),
                            }),
                        })
                    })
                    .collect::<Option<_>>()?,
                in_use: match self.in_use? {
                    SavedInUse::Number => InUse::Number,
                    SavedInUse::Fail => InUse::Fail,
                },
            },
            (Kind::Rename, _) => return None,
            (Kind::Copy, Some(destination)) => Request::Copy {
                policy: self.policy(),
                sources,
                destination,
                left_out: left_out(),
            },
            (Kind::Move, Some(destination)) => Request::Move {
                policy: self.policy(),
                sources,
                destination,
                left_out: left_out(),
            },
            (Kind::Delete, Some(Destination::Named { .. } | Destination::Typed(_))) => return None,
            (Kind::Delete, _) => Request::Delete { sources },
            (Kind::Copy | Kind::Move, None) => return None,
        };
        Some(Restored {
            request,
            started: self.started,
            committed: self.committed.unwrap_or_default(),
            settings,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Synchronize,
    Copy,
    Move,
    Delete,
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SavedChoice {
    UpdateChanged,
    UpdateNewer,
    Replace,
    Skip,
    KeepBoth,
}

impl From<Policy> for SavedChoice {
    fn from(choice: Policy) -> Self {
        match choice {
            Policy::UpdateChanged => SavedChoice::UpdateChanged,
            Policy::UpdateNewer => SavedChoice::UpdateNewer,
            Policy::Replace => SavedChoice::Replace,
            Policy::Skip => SavedChoice::Skip,
            Policy::KeepBoth => SavedChoice::KeepBoth,
        }
    }
}

impl From<SavedChoice> for Policy {
    fn from(choice: SavedChoice) -> Self {
        match choice {
            SavedChoice::UpdateChanged => Policy::UpdateChanged,
            SavedChoice::UpdateNewer => Policy::UpdateNewer,
            SavedChoice::Replace => Policy::Replace,
            SavedChoice::Skip => Policy::Skip,
            SavedChoice::KeepBoth => Policy::KeepBoth,
        }
    }
}

/// A copy or move of one entry to a new name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SavedNamed {
    folder: SavedPath,
    name: SavedPath,
}

/// A path as text, or as its UTF-16 units when it holds an unpaired
/// surrogate, which a Windows name may and JSON text cannot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum SavedPath {
    Text(String),
    Units { utf16: Vec<u16> },
}

fn saved_paths(paths: &[PathBuf]) -> Vec<SavedPath> {
    paths.iter().map(|path| SavedPath::new(path)).collect()
}

impl SavedPath {
    fn new(path: &Path) -> SavedPath {
        match path.to_str() {
            Some(text) => SavedPath::Text(text.to_owned()),
            None => SavedPath::Units { utf16: units(path) },
        }
    }

    fn path(&self) -> PathBuf {
        match self {
            SavedPath::Text(text) => PathBuf::from(text),
            SavedPath::Units { utf16 } => from_units(utf16),
        }
    }
}

#[cfg(windows)]
fn units(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

#[cfg(windows)]
fn from_units(units: &[u16]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_wide(units))
}

#[cfg(not(windows))]
fn units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

#[cfg(not(windows))]
fn from_units(units: &[u16]) -> PathBuf {
    PathBuf::from(String::from_utf16_lossy(units))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SavedEngine {
    Windows,
    Ring,
}

/// The speed settings as plain numbers, checked by their constructors when
/// they are read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct SavedSettings {
    large_file_limit_mib: u32,
    large_between_ssds: SavedEngine,
    hard_disk: SavedEngine,
    workers_ssd: u32,
    workers_usb: u32,
    workers_hard_disk: u32,
    workers_share: u32,
    ring_ssd_block: u32,
    ring_ssd_in_flight: u32,
    ring_hard_disk_block: u32,
    ring_hard_disk_in_flight: u32,
    ring_hard_disk_buffer_mib: u32,
    /// No key: one per logical processor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delete_workers: Option<u32>,
}

const MIB: u64 = 1024 * 1024;

impl From<&SpeedSettings> for SavedSettings {
    fn from(settings: &SpeedSettings) -> Self {
        let engine = |engine| match engine {
            Engine::Windows => SavedEngine::Windows,
            Engine::Ring => SavedEngine::Ring,
        };
        let count = |count: Count| count.get() as u32;
        let mib = |bytes: u64| (bytes / MIB) as u32;
        SavedSettings {
            large_file_limit_mib: mib(settings.large_file_limit.bytes()),
            large_between_ssds: engine(settings.large_between_ssds),
            hard_disk: engine(settings.hard_disk),
            workers_ssd: count(settings.workers.ssd),
            workers_usb: count(settings.workers.usb),
            workers_hard_disk: count(settings.workers.hard_disk),
            workers_share: count(settings.workers.share),
            ring_ssd_block: settings.ring_ssd.block.bytes(),
            ring_ssd_in_flight: count(settings.ring_ssd.in_flight),
            ring_hard_disk_block: settings.ring_hard_disk.block.bytes(),
            ring_hard_disk_in_flight: count(settings.ring_hard_disk.in_flight),
            ring_hard_disk_buffer_mib: mib(settings.ring_hard_disk.buffer.bytes()),
            delete_workers: match settings.delete_workers {
                DeleteWorkers::PerProcessor => None,
                DeleteWorkers::Fixed(count) => Some(count.get() as u32),
            },
        }
    }
}

impl TryFrom<&SavedSettings> for SpeedSettings {
    type Error = SettingError;

    fn try_from(saved: &SavedSettings) -> Result<Self, SettingError> {
        let engine = |engine| match engine {
            SavedEngine::Windows => Engine::Windows,
            SavedEngine::Ring => Engine::Ring,
        };
        Ok(SpeedSettings {
            large_file_limit: LargeFileLimit::from_mib(saved.large_file_limit_mib)?,
            large_between_ssds: engine(saved.large_between_ssds),
            hard_disk: engine(saved.hard_disk),
            workers: CopyWorkers {
                ssd: Count::new(saved.workers_ssd)?,
                usb: Count::new(saved.workers_usb)?,
                hard_disk: Count::new(saved.workers_hard_disk)?,
                share: Count::new(saved.workers_share)?,
            },
            ring_ssd: RingSsd {
                block: RingBlock::from_bytes(saved.ring_ssd_block)?,
                in_flight: Count::new(saved.ring_ssd_in_flight)?,
            },
            ring_hard_disk: RingHardDisk {
                block: RingBlock::from_bytes(saved.ring_hard_disk_block)?,
                in_flight: Count::new(saved.ring_hard_disk_in_flight)?,
                buffer: RingBuffer::from_mib(saved.ring_hard_disk_buffer_mib)?,
            },
            delete_workers: match saved.delete_workers {
                None => DeleteWorkers::PerProcessor,
                Some(count) => DeleteWorkers::Fixed(Count::new(count)?),
            },
        })
    }
}

/// An operation that ended and still lists entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ended {
    /// The name of its report file.
    pub(crate) report: String,
    pub(crate) request: Arc<Request>,
    pub(crate) settings: SpeedSettings,
    pub(crate) outcome: Arc<Outcome>,
}

/// The part of [`Ended`] that the saved file holds, whose size does not
/// depend on the operation's.
#[derive(Serialize, Deserialize)]
struct SavedEnded {
    operation: Saved,
    end: SavedEnd,
    items: u64,
    completed: u64,
    bytes: u64,
    /// The name of the [`report`] file, in the folder of the saved file.
    report: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SavedEnd {
    Complete,
    Cancelled,
    DiskFull {
        path: SavedPath,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        free: Option<u64>,
    },
    Refused(Refusal),
}

impl From<&End> for SavedEnd {
    fn from(end: &End) -> Self {
        match end {
            End::Complete => SavedEnd::Complete,
            End::Cancelled => SavedEnd::Cancelled,
            End::DiskFull(NoRoom { path, size, free }) => SavedEnd::DiskFull {
                path: SavedPath::new(path),
                size: *size,
                free: *free,
            },
            End::Refused(refusal) => SavedEnd::Refused(*refusal),
        }
    }
}

impl From<SavedEnd> for End {
    fn from(end: SavedEnd) -> Self {
        match end {
            SavedEnd::Complete => End::Complete,
            SavedEnd::Cancelled => End::Cancelled,
            SavedEnd::DiskFull { path, size, free } => End::DiskFull(NoRoom {
                path: path.path(),
                size,
                free,
            }),
            SavedEnd::Refused(refusal) => End::Refused(refusal),
        }
    }
}

impl SavedEnded {
    /// `None` for a new folder.
    fn new(ended: &Ended) -> Option<SavedEnded> {
        let outcome = &ended.outcome;
        Some(SavedEnded {
            operation: Saved::without_entries(&ended.request, &ended.settings)?,
            end: SavedEnd::from(&outcome.end),
            items: outcome.items,
            completed: outcome.completed,
            bytes: outcome.bytes,
            report: ended.report.clone(),
        })
    }

    /// Reads its report from `folder`. Without one that can be read, the
    /// operation has no entries and lists nothing. `None` when the operation
    /// does not restore, or when `report` is not the name of a report.
    fn restore(self, folder: &Path) -> Option<Ended> {
        if !report::is_name(&self.report) {
            return None;
        }
        let Restored {
            mut request,
            settings,
            ..
        } = self.operation.restore()?;
        let report = report::read(&folder.join(&self.report), report::LIMIT).unwrap_or_default();
        let listed = report.restore(&mut request);
        Some(Ended {
            report: self.report,
            request: Arc::new(request),
            settings,
            outcome: Arc::new(Outcome {
                end: self.end.into(),
                items: self.items,
                completed: self.completed,
                succeeded: false,
                bytes: self.bytes,
                listed,
                shortfalls: Shortfalls::default(),
                renamed: Vec::new(),
            }),
        })
    }
}

/// A retry that did not end.
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedRetry {
    /// The report of the operation that lists its files.
    report: String,
    how: Retry,
    /// [`Rerun::as_administrator`]. A version that does not know it runs the
    /// files without administrator rights, and Windows denies them again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    as_administrator: bool,
    /// Without its entries.
    operation: Saved,
    files: report::SavedList,
}

/// What a [`SavedRetry`] restores to.
pub(crate) struct RestoredRetry {
    pub(crate) report: String,
    pub(crate) how: Retry,
    pub(crate) as_administrator: bool,
    pub(crate) files: Vec<Listed>,
    pub(crate) started: i64,
    pub(crate) restored: Restored,
}

impl SavedRetry {
    /// `retry`, whose files `report` lists and which runs as `request`.
    pub(crate) fn new(
        report: &str,
        retry: &Rerun,
        request: &Request,
        (started, settings): (i64, &SpeedSettings),
    ) -> Option<SavedRetry> {
        let mut operation = Saved::without_entries(request, settings)?;
        operation.started = Some(started);
        Some(SavedRetry {
            report: report.to_owned(),
            how: retry.how,
            as_administrator: retry.as_administrator,
            operation,
            files: report::SavedList::new(&retry.files),
        })
    }

    fn restore(self) -> Option<RestoredRetry> {
        let restored = self.operation.restore()?;
        let files = self.files.restore()?;
        Some(RestoredRetry {
            report: self.report,
            how: self.how,
            as_administrator: self.as_administrator,
            started: restored.started?,
            restored: Restored {
                request: again::request(&restored.request, &files, self.how)?,
                ..restored
            },
            files,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct SavedFile<T, E, R> {
    #[serde(default)]
    operations: Vec<T>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ended: Vec<E>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retries: Vec<R>,
}

/// What the saved file holds, each in the order it was written.
#[derive(Default)]
pub(crate) struct Loaded {
    pub(crate) interrupted: Vec<(Saved, Restored)>,
    pub(crate) ended: Vec<Ended>,
    pub(crate) retries: Vec<RestoredRetry>,
}

/// Reads the saved file and the reports it names. A missing file holds
/// nothing, and an entry that does not parse or restore is left out, so one
/// damaged entry does not lose the others. A file that is no JSON at all
/// gives way to the one before it ([`previous`]).
pub(crate) fn read(path: &Path) -> Loaded {
    let Ok(text) = std::fs::read(path) else {
        return Loaded::default();
    };
    type Values = SavedFile<serde_json::Value, serde_json::Value, serde_json::Value>;
    let parse = |text: &[u8]| serde_json::from_slice::<Values>(text).ok();
    let before = || parse(&std::fs::read(previous(path)).ok()?);
    let Some(file) = parse(&text).or_else(before) else {
        return Loaded::default();
    };
    let folder = folder(path);
    Loaded {
        interrupted: (file.operations.into_iter())
            .filter_map(|value| serde_json::from_value::<Saved>(value).ok())
            .filter_map(|saved| {
                let restored = saved.restore()?;
                Some((saved, restored))
            })
            .collect(),
        ended: (file.ended.into_iter())
            .filter_map(|value| serde_json::from_value::<SavedEnded>(value).ok())
            .filter_map(|ended| ended.restore(folder))
            .collect(),
        retries: (file.retries.into_iter())
            .filter_map(|value| serde_json::from_value::<SavedRetry>(value).ok())
            .filter_map(SavedRetry::restore)
            .collect(),
    }
}

/// The folder of the saved file, which also holds the reports.
fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new(""))
}

pub(crate) fn write<'a>(
    path: &Path,
    operations: impl Iterator<Item = &'a Saved>,
    ended: impl Iterator<Item = &'a Ended>,
    retries: impl Iterator<Item = &'a SavedRetry>,
) -> io::Result<()> {
    let file = SavedFile {
        operations: operations.collect(),
        ended: ended.filter_map(SavedEnded::new).collect(),
        retries: retries.collect(),
    };
    let text = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
    replace(path, &text, Some(&previous(path)))
}

/// Where the saved file at `path` stays when the next write replaces it. No
/// write waits for the disk, because that would hold up the start and the
/// end of every operation, so a power cut just after a write can leave the
/// new file without its bytes. [`read`] then takes this one, which Windows
/// has stored long since.
fn previous(path: &Path) -> PathBuf {
    let mut previous = path.as_os_str().to_owned();
    previous.push(".bak");
    previous.into()
}

/// Writes the report of `ended`, beside the saved file at `path`.
pub(crate) fn write_report(path: &Path, ended: &Ended) -> io::Result<()> {
    let text = report::text(&ended.request, &ended.outcome.listed)?;
    replace(&folder(path).join(&ended.report), &text, None)
}

/// Deletes the report file `report`, beside the saved file at `path`. One
/// that cannot be deleted stays without a use, because no saved operation
/// names it.
pub(crate) fn remove_report(path: &Path, report: &str) {
    let _ = std::fs::remove_file(folder(path).join(report));
}

/// Writes `text` to a temporary file, then renames it over `path`, so a
/// crash leaves the old file or the new one, never a part. The file at
/// `path` becomes `kept` first, when that is given.
fn replace(path: &Path, text: &[u8], kept: Option<&Path>) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    std::fs::write(&temporary, text)?;
    if let Some(kept) = kept {
        // The first write has no file to keep, and a write counts without it.
        let _ = std::fs::rename(path, kept);
    }
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved operation reads back with the settings and the start it ran
    /// with, so Continue runs with the same ones, and with what the dialog
    /// left out, which nothing else names; a value out of range is refused,
    /// and an entry saved before the start and the left out entries were
    /// recorded still loads.
    #[test]
    fn a_saved_operation_keeps_its_settings() {
        let mut settings = SpeedSettings::automatic();
        settings.large_file_limit = LargeFileLimit::from_mib(256).expect("in range");
        settings.workers.usb = Count::new(5).expect("in range");
        settings.ring_hard_disk.buffer = RingBuffer::from_mib(512).expect("in range");
        settings.delete_workers = DeleteWorkers::Fixed(Count::new(8).expect("in range"));
        let request = Request::Move {
            policy: Policy::KeepBoth,
            sources: vec![PathBuf::from(r"C:\a"), PathBuf::from(r"C:\b c")],
            destination: Destination::Folder(PathBuf::from(r"D:\out")),
            left_out: vec![LeftOut {
                path: PathBuf::from(r"C:\d"),
                size: Some(9),
                cause: NoFit::NoSpace,
            }],
        };
        const STARTED: i64 = 134_000_000_000_000_000;
        let saved = Saved::new(&request, STARTED, &settings).expect("saved");
        let text = serde_json::to_string(&saved).expect("serialize");
        let read: Saved = serde_json::from_str(&text).expect("parse");
        let restored = read.restore().expect("restore");
        assert_eq!(restored.settings, settings);
        assert_eq!(restored.request, request);
        assert_eq!(restored.request.policy(), Some(Policy::KeepBoth));
        assert_eq!(restored.started, Some(STARTED));

        let mut damaged = read.clone();
        damaged.settings.workers_ssd = 0;
        assert_eq!(damaged.restore(), None);

        let mut older = serde_json::to_value(&saved).expect("serialize");
        let keys = older.as_object_mut().expect("an entry is an object");
        for newer in ["started", "left_out"] {
            assert!(keys.remove(newer).is_some(), "{newer}");
        }
        let older: Saved = serde_json::from_value(older).expect("parse the older entry");
        let older = older.restore().expect("restore");
        assert_eq!(older.started, None);
        assert!(matches!(older.request, Request::Move { left_out, .. } if left_out.is_empty()));
    }

    #[test]
    fn legacy_policies_keep_their_recovery_meaning() {
        let settings = SpeedSettings::automatic();
        let request = Request::Copy {
            sources: vec![PathBuf::from(r"C:\a.txt")],
            destination: Destination::Folder(PathBuf::from(r"D:\out")),
            policy: Policy::UpdateChanged,
            left_out: Vec::new(),
        };
        let saved = Saved::new(&request, 1, &settings).unwrap();
        let value = serde_json::to_value(saved).unwrap();
        for (legacy, expected) in [
            (None, Policy::UpdateChanged),
            (Some("replace"), Policy::Replace),
            (Some("skip"), Policy::Skip),
            (Some("keep-both"), Policy::KeepBoth),
        ] {
            let mut value = value.clone();
            let fields = value.as_object_mut().unwrap();
            fields.remove("choice");
            if let Some(legacy) = legacy {
                fields.insert("choice".into(), legacy.into());
            }
            let saved: Saved = serde_json::from_value(value).unwrap();
            assert_eq!(saved.restore().unwrap().request.policy(), Some(expected));
        }
    }

    /// One entry's new name reads back, so Continue writes the file it
    /// wrote; a new name for two entries, as a hand-edited file can hold,
    /// is refused. It has no `destination`, so v0.4.0, which ignores the new
    /// name, leaves it out instead of writing the entry's old name (#111).
    #[test]
    fn a_new_name_is_saved() {
        let settings = SpeedSettings::automatic();
        let request = Request::Copy {
            policy: crate::Policy::default(),
            sources: vec![PathBuf::from(r"C:\report.pdf")],
            destination: Destination::Named {
                folder: PathBuf::from(r"D:\out"),
                name: "report-old.pdf".into(),
            },
            left_out: Vec::new(),
        };
        let saved = Saved::new(&request, 1, &settings).expect("saved");
        let text = serde_json::to_string(&saved).expect("serialize");
        assert!(!text.contains(r#""destination""#), "{text}");
        let read: Saved = serde_json::from_str(&text).expect("parse");
        assert_eq!(read.restore().expect("restore").request, request);

        let two = text.replace(r#""C:\\report.pdf""#, r#""C:\\a","C:\\b""#);
        assert_ne!(two, text);
        let two: Saved = serde_json::from_str(&two).expect("parse");
        assert_eq!(two.restore(), None);
    }
}
