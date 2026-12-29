//! Wire protocol payload types.
//!
//! Plain serde data: JSON on the wire, no I/O anywhere. Both enums are
//! internally tagged (`"t"`) so a reader can dispatch on one field. A reply
//! tolerates unknown JSON fields, and so do `Hello` and `Status`; every other
//! request type refuses them, because an ignored field could change the
//! answer. `docs/DESIGN.md` ("Wire protocol") says which change is an
//! addition, which keeps [`PROTO_VERSION`], and which is a break, which
//! raises it.

use serde::{Deserialize, Serialize};

use super::tree::TreePage;
use crate::attributes::Attributes;
use crate::include::IndexSettings;
use crate::index::Counts;
use crate::index::writes::Marks;
use crate::links::Links;
use crate::query::{FoldersLeftOut, MatchSums, ParsedQuery, RowsSpec, SearchTotals};
use crate::scope::VolumeMounts;
use crate::types::{Frn, IndexProgress, SortSpec, VolumePhase};

/// Protocol version spoken by this build.
///
/// A daemon answers a [`Request::Hello`] whose range holds this version, and
/// refuses any other with [`ProtoError::Unsupported`], rather than agreeing on
/// a version one side cannot actually speak. The client asks for this version
/// alone, so a daemon of another build refuses it.
pub const PROTO_VERSION: u16 = 22;

/// The oldest protocol version a daemon of this build serves. **Owner
/// ruling:** gozler serves no older protocol, of gozler or of goz, because
/// `gozler` and `gozlerd` install together from one build, and an old layout
/// kept for an old client would bind every later change.
pub const OLDEST_PROTO_VERSION: u16 = PROTO_VERSION;

/// The daemon's named pipe.
pub const PIPE_NAME: &str = r"\\.\pipe\gozler-v1";

/// The Windows service that runs the daemon, which is also its registry key,
/// so it stays the same across versions.
pub const SERVICE_NAME: &str = "gozler";

/// Server-side decoder cap for client→server frames (1 MiB). A length prefix
/// is a DoS lever; oversize frames poison the connection.
pub const MAX_CLIENT_FRAME: u32 = 1 << 20;

/// Client-side decoder cap for server→client frames (16 MiB).
pub const MAX_SERVER_FRAME: u32 = 16 << 20;

/// Maximum [`ResultItem`]s per `Results` frame; larger result sets are split
/// into multiple frames with [`QueryResults::more`] set on all but the last.
pub const PAGE_ROWS: u32 = 4096;

/// A client→server message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Request {
    /// Version negotiation. The client sends it first, so a daemon that
    /// cannot serve its requests refuses here instead of misreading them.
    Hello {
        /// Lowest protocol version the client can speak.
        proto_min: u16,
        /// Highest protocol version the client can speak.
        proto_max: u16,
        /// Human-readable client identifier (name/version), for logs.
        client: String,
    },
    /// Ask for per-volume index status.
    Status {
        /// The [`Links::fingerprint`] of the folder links the client holds,
        /// so the reply carries the table only when it changed, or `None`
        /// for a client that does not use them.
        links_held: Option<u64>,
    },
    /// A search whose query the client parsed.
    Search(SearchRequest),
    /// An administrator saved the Include settings, so the
    /// daemon reads them again and applies them when they changed. It reads
    /// them from where only an administrator can write, so any client may
    /// send this.
    SettingsSaved,
    /// How many entries the index would keep under these
    /// Include settings. Changes nothing.
    CountIncluded(IndexSettings),
    /// Rows of a result snapshot that a [`Returns::ResultSnapshot`] search
    /// made, as [`Response::Results`] pages.
    ResultSnapshotRows(SnapshotRowsRequest),
    /// The rows of a result snapshot in another order, with no search: a
    /// new result snapshot of them, answered as a
    /// [`Returns::ResultSnapshot`] search is, which replaces the one named.
    SortResultSnapshot(SortSnapshotRequest),
    /// Waits until the service holds something to warn about that is newer
    /// than the request's `after`, and answers [`Response::Wear`] then.
    Wear(WearRequest),
    /// The lifetime health of each disk under a fixed volume, as the
    /// disk reports it ([`Response::DiskHealth`]).
    DiskHealth,
    /// Which programs use the files and folders asked about and what lies
    /// below them ([`Response::Holders`]).
    Holders(HoldersRequest),
    /// How the files of selected entries compare with the ones in the folder
    /// they would be copied into ([`Response::Compared`]).
    Compare(CompareRequest),
    /// What stands in a folder and in every folder below it, for a program
    /// that would otherwise list them on the disk, as [`Response::Tree`]
    /// pages.
    Tree(TreeRequest),
}

/// The folder a [`Request::Tree`] lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeRequest {
    /// The GUID path of its volume, as [`VolumeStatus::guid`], with or without
    /// its last backslash.
    pub volume: String,
    pub file_id: Frn,
}

/// What a [`Request::Holders`] asks about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldersRequest {
    /// NT paths in UTF-16, such as `\Device\HarddiskVolume3\a.txt`, without a
    /// backslash at the end.
    pub paths: Vec<Vec<u16>>,
}

/// What a [`Request::Compare`] compares: entries of one volume, and the
/// folder they would be copied into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareRequest {
    /// The GUID path of the entries' volume, as [`VolumeStatus::guid`], with
    /// or without its last backslash.
    pub volume: String,
    pub entries: Vec<CompareEntry>,
    pub into: Destination,
    /// How long the service may count, in milliseconds. It never counts
    /// longer than a search tests one volume.
    pub limit_ms: u32,
}

/// One selected entry of a [`CompareRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareEntry {
    pub file_id: Frn,
    /// The name it would get in the destination, in UTF-16. Always sent,
    /// because a file ID does not say which of a file's hard links is meant.
    pub name: Vec<u16>,
}

/// Where a [`CompareRequest`]'s entries would go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Destination {
    /// A folder that does not exist yet, so it holds no name.
    New,
    Folder {
        /// As [`CompareRequest::volume`].
        volume: String,
        file_id: Frn,
    },
}

/// What a [`Request::Wear`] waits for. A struct of its own, so an unknown
/// field refuses the request, as in every request but `Hello` and `Status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WearRequest {
    pub after: RepeatsAfter,
    /// The fewest copies of a folder copied into itself that warn, which
    /// travel with each request, because the service cannot read the
    /// window's settings.
    pub copies: u32,
    /// The wear alarm's limits that are on. Sent only when one is, so a
    /// request with none still reaches a service that predates them.
    #[serde(default, skip_serializing_if = "WearLimits::is_off")]
    pub limits: WearLimits,
}

/// The limits of the wear alarm, each `None` while it is off. "An hour" is
/// the last 12 steps of 5 minutes of the writes table (`docs/DESIGN.md`,
/// "Writes"), and the bytes of a file or folder are its known bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WearLimits {
    /// Writes to one file in an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_writes: Option<u32>,
    /// Bytes written to one file in an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_written: Option<u64>,
    /// Bytes written to the files directly in one folder in an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_written: Option<u64>,
    /// Bytes one program wrote in an hour, by its write counter, which also
    /// counts pipes and devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_written: Option<u64>,
    /// Bytes a disk wrote in the last 24 hours, as this many times its own
    /// usual day ([`alarm::day_allowance`](crate::alarm::day_allowance)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_day: Option<u32>,
    /// Bytes a disk wrote in a week, as this many times a typical user's
    /// week (`alarm::TYPICAL_DAY`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_week: Option<u32>,
    /// Whether to warn when the memory that `ntfs.sys` holds reaches a level
    /// of [`alarm::NTFS_MEMORY_LEVELS`](crate::alarm::NTFS_MEMORY_LEVELS).
    /// The service owns the levels, so the request carries no number.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ntfs_memory: bool,
}

impl WearLimits {
    /// The most writes an hour that [`Self::file_writes`] takes.
    pub const MOST_WRITES: u32 = 1_000_000;
    /// The most GB of 2^30 bytes an hour that a limit on bytes takes.
    pub const MOST_GB: u32 = 100_000;
    /// The most times that [`Self::disk_day`] and [`Self::disk_week`] take.
    pub const MOST_FACTOR: u32 = 1_000;

    pub fn is_off(&self) -> bool {
        *self == WearLimits::default()
    }

    /// Each limit that is on, raised to 1 and lowered to its most, as the
    /// service reads a request: the pipe can bring any number.
    pub fn bounded(self) -> WearLimits {
        let bytes =
            |limit: Option<u64>| limit.map(|limit| limit.clamp(1, u64::from(Self::MOST_GB) << 30));
        WearLimits {
            file_writes: self.file_writes.map(|l| l.clamp(1, Self::MOST_WRITES)),
            file_written: bytes(self.file_written),
            folder_written: bytes(self.folder_written),
            program_written: bytes(self.program_written),
            disk_day: self.disk_day.map(|l| l.clamp(1, Self::MOST_FACTOR)),
            disk_week: self.disk_week.map(|l| l.clamp(1, Self::MOST_FACTOR)),
            ntfs_memory: self.ntfs_memory,
        }
    }
}

/// What the client has seen of the service's events: the
/// `run` and `highest` of its last [`Response::Wear`], or a `run` of 0 for
/// its first request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatsAfter {
    pub run: u64,
    pub number: u64,
}

/// A folder tree copied into itself, as a [`Response::Wear`] sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepeatingFolder {
    /// The service's sequence number of the tree's last change.
    pub number: u64,
    /// The full path of the highest folder that the repeat reaches.
    pub top: String,
    /// The full path of the folder whose create last changed the tree;
    /// `None` when it is gone or the client may not see its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deepest: Option<String>,
    /// How many folder names the repeated group holds.
    pub period: u32,
    /// How many whole times the group repeats.
    pub copies: u32,
    /// When the service found the tree, as a FILETIME.
    pub time: i64,
}

/// What the service holds to warn about, newer than a [`Request::Wear`]'s
/// `after`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WearReply {
    /// The id of this run of the service: 64 random bits, never 0. A client
    /// that sees another id than before knows that the numbers started again.
    pub run: u64,
    /// The highest sequence number the service has given so far, which the
    /// client's next request names as [`RepeatsAfter::number`].
    pub highest: u64,
    /// The folders copied into themselves that the client has not seen and
    /// whose copies reach its limit.
    pub events: Vec<RepeatingFolder>,
    /// How many events the service's lists dropped.
    pub dropped: u64,
    /// The wear alarm's limits crossed that the client has not seen and
    /// that reach its own limits, numbered with `events`. A service that
    /// predates them answers only a request without limits, so an empty
    /// list is what it means.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alarms: Vec<Alarm>,
}

/// A limit of the wear alarm crossed, as a [`Response::Wear`] sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alarm {
    /// The service's sequence number of the crossing, from the counter that
    /// numbers [`RepeatingFolder::number`].
    pub number: u64,
    pub what: Alarmed,
    /// The writes or bytes when the limit was crossed.
    pub value: u64,
    /// `value` is a lower bound: some writes' bytes are unknown, or a step's
    /// count stopped at its highest value.
    pub at_least: bool,
    /// The request's own limit that `value` crossed, in the unit of
    /// `value`: for a disk, the bytes that the factor allows.
    pub limit: u64,
    /// When the service saw the crossing, as a FILETIME.
    pub time: i64,
}

/// Which limit an [`Alarm`] crossed, and what crossed it. A path is `None`
/// when the file or folder is gone, which only a client that sees every
/// file is told about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Alarmed {
    /// [`WearLimits::file_writes`].
    FileWrites { path: Option<String> },
    /// [`WearLimits::file_written`].
    FileWritten { path: Option<String> },
    /// [`WearLimits::folder_written`].
    FolderWritten { path: Option<String> },
    /// [`WearLimits::program_written`]: the program's full path, or only
    /// its file name for a client that does not see every file, because the
    /// service sees every user's programs. Redacted replies identify the
    /// program across crossings within this service run.
    ProgramWritten {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<u64>,
    },
    /// [`WearLimits::disk_week`]: the disk's model and mount points, and
    /// since when `value` counts, a FILETIME at most 7 days back.
    DiskWeek {
        model: Option<String>,
        mounts: Vec<String>,
        since: i64,
    },
    /// [`WearLimits::disk_day`]: the disk's model and mount points, the
    /// bytes it writes on its usual day, and what wrote most in the day.
    /// Only a request with the limit on can cause it.
    DiskDay {
        model: Option<String>,
        mounts: Vec<String>,
        usual: u64,
        writers: Writers,
    },
    /// [`WearLimits::ntfs_memory`]: the bytes `ntfs.sys` holds are in
    /// [`Alarm::value`], and the level reached in [`Alarm::limit`]. Only a
    /// request with the limit on can cause it.
    NtfsMemory,
}

/// The programs that wrote the most in the day of an [`Alarmed::DiskDay`],
/// the largest writer first. Their counters hold writes to every drive and
/// to pipes, so they explain the disk's bytes and do not add up to them. A
/// program that ran only between two samples is not counted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writers {
    /// When the counting began, a FILETIME: later than a day before the
    /// crossing, the programs' bytes are those since then.
    pub since: i64,
    pub programs: Vec<Writer>,
}

/// A program in [`Writers`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    /// As in [`Alarmed::ProgramWritten`], with `subject`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<u64>,
    pub written: u64,
}

/// Which programs use what a [`Request::Holders`] asked about, as far as the
/// client may see it. Files on a network share are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holders {
    /// Each file or folder in use, once, whatever the number of its users.
    pub files: Vec<UsedFile>,
    /// How many programs that have files open Windows lets no other program
    /// look into, not even the service.
    pub protected: u32,
    /// Whether Windows did not give the whole list in time.
    pub late: bool,
}

/// A file or folder in a [`Holders`] with the ids of the processes that use
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsedFile {
    /// Its NT path in UTF-16.
    pub path: Vec<u16>,
    pub is_folder: bool,
    pub open: Vec<OpenIn>,
    /// The processes that run this program.
    pub running: Vec<u32>,
    /// The processes that loaded this library.
    pub loaded: Vec<u32>,
}

/// A handle that a process has to a [`UsedFile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIn {
    pub process: u32,
    /// The handle's value in that process.
    pub handle: u64,
    /// The rights it was opened with, a Windows access mask.
    pub access: u32,
}

/// How one selected entry compares with what the destination holds. Each
/// file below the entry, or the entry itself when it is a file, is in one
/// class. A folder link is copied as a link, so it adds no file. The classes
/// say what each conflict rule does: "Replace older files" writes `missing`
/// and `older`, for example, and leaves the others.
///
/// The default is an entry that the service had no time to compare.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    /// What has the entry's name in the destination folder.
    pub there: Standing,
    /// No file or folder has the name.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub missing: ClassTotals,
    /// The destination's file was last written before the source.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub older: ClassTotals,
    /// The destination's file was last written after the source.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub newer: ClassTotals,
    /// The same date and size.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub same: ClassTotals,
    /// The same date and another size.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub resized: ClassTotals,
    /// Files that no rule copies: a folder or a folder link has the file's
    /// name, or a file or a folder link has the name of a folder above it.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub blocked: ClassTotals,
    /// Files for which the index cannot tell: the destination is not
    /// indexed, the client may not list the folder there, the index may lack
    /// the name, or a date or size that decides the class is unknown.
    #[serde(default, skip_serializing_if = "ClassTotals::is_empty")]
    pub unknown: ClassTotals,
    /// Whether every file below the entry is in its class with its size.
    /// `false` when the time ran out, when an index that was read is not
    /// complete, or when a folder or a size could not be read; every number
    /// is then "at least". Files in `unknown` alone leave it `true`.
    pub complete: bool,
}

/// What has a selected entry's name in the destination folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Standing {
    /// The index cannot tell ([`Compared::unknown`]).
    #[default]
    Unknown,
    Nothing,
    /// A file, with its size when the index knows it.
    File {
        size: Option<u64>,
    },
    /// A folder, with the summed size of the files below it when the index
    /// knows it.
    Folder {
        size: Option<u64>,
    },
    /// A junction or a symbolic link to a folder, into which nothing is
    /// copied.
    FolderLink,
}

/// The files of one class of a [`Compared`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassTotals {
    pub files: u64,
    /// The summed size of the source files.
    pub bytes: u64,
    /// The summed size of the files that have their names in the
    /// destination.
    pub there_bytes: u64,
    /// The size of the largest source file.
    pub largest: u64,
}

impl ClassTotals {
    pub fn is_empty(&self) -> bool {
        self.files == 0
    }
}

/// One physical disk in a [`Response::DiskHealth`]. Each value the disk
/// does not report is `None`, and `unread` says why, so a disk that reports
/// one value still shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// Windows' number of the disk, as in `\\.\PhysicalDrive0`.
    pub number: u32,
    /// The disk's product id, such as `Samsung SSD 990 PRO 2TB`.
    pub model: Option<String>,
    /// The mount points of the fixed volumes on the disk, such as `C:\`.
    pub mounts: Vec<String>,
    /// `STORAGE_BUS_TYPE`, such as 17 for NVMe, 11 for SATA and 7 for USB;
    /// `None` when the disk's descriptor could not be read.
    pub bus: Option<i32>,
    /// Percentage Used, the disk's own estimate of how much of its rated
    /// life it has used. It passes 100 on a disk used past its rating, and
    /// 255 means 255 or more.
    pub used: Option<u8>,
    /// The bytes the computer wrote to the disk over its life.
    pub written: Option<u64>,
    /// The bytes the disk writes on its usual day
    /// ([`DiskWrites::usual_day`](crate::alarm::DiskWrites::usual_day)).
    /// `None` until it is known, which `unread` does not explain, and from a
    /// service that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual: Option<u64>,
    /// Why `used` or `written` is `None`; `None` when both are known.
    pub unread: Option<Unread>,
}

/// Why the service could not read a disk's health.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unread {
    /// The service may not open the disk, as when it runs without
    /// administrator rights.
    NoRights,
    /// The disk or its driver does not report the value, or reports it in
    /// a form the service cannot read.
    NotReported,
    /// The service reads health only from NVMe disks, and this disk is on
    /// another bus ([`Disk::bus`]), such as SATA, USB or a virtual disk.
    UnsupportedBus,
    /// Windows failed the query with this error code.
    Failed { code: u32 },
}

/// The id of a result snapshot: 128 random bits, which only the client that
/// made it learns, over its own pipe. It travels as 32 hex digits, because
/// serde reads no `u128` inside an internally tagged enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct ResultSnapshotId(pub u128);

impl From<ResultSnapshotId> for String {
    fn from(id: ResultSnapshotId) -> String {
        format!("{:032x}", id.0)
    }
}

impl TryFrom<String> for ResultSnapshotId {
    type Error = std::num::ParseIntError;

    fn try_from(hex: String) -> Result<Self, Self::Error> {
        u128::from_str_radix(&hex, 16).map(ResultSnapshotId)
    }
}

/// Which rows of a result snapshot a [`Request::ResultSnapshotRows`] reads,
/// and with which values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRowsRequest {
    pub id: ResultSnapshotId,
    /// The place of the first row in the result order.
    pub offset: u32,
    /// The most rows to return; `None` = every row from `offset`.
    pub limit: Option<u32>,
    /// [`Want::Sums`] sends the search's sums on each page.
    pub wants: Vec<Want>,
}

/// Which result snapshot a [`Request::SortResultSnapshot`] sorts, and the
/// rows of it to send: `rows`' sort orders the new result snapshot, and its
/// offset and limit pick the rows sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortSnapshotRequest {
    pub id: ResultSnapshotId,
    pub rows: Rows,
}

/// One search.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub query: ParsedQuery,
    /// Optional scope folder (es `-path`): an absolute path with `.` and `..`
    /// already removed, as [`build_search`](crate::escompat::build_search)
    /// writes it.
    pub scope: Option<String>,
    /// More scope folders, of the same form as `scope`: the search finds
    /// the entries below any of them and `scope`. Sent only when set: an
    /// older daemon refuses a field it does not know, so it refuses such a
    /// search instead of answering it for `scope` alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_scopes: Vec<String>,
    pub returns: Returns,
    /// The search sees only the entries of the folders the caller's own
    /// token may list, also when the caller sees every file
    /// (`--my-permissions`).
    /// Sent only when set: an older daemon refuses a field it does not
    /// know, so it refuses such a search instead of answering it
    /// unfiltered, and still answers every other search.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub my_permissions: bool,
}

/// What a [`SearchRequest`] asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Returns {
    /// The matches, as [`Response::Results`] pages.
    Rows(Rows),
    /// Only how many entries match and the summed size of the matching files,
    /// as one [`Response::Totals`], so no row crosses the pipe.
    Totals,
    /// Every match, kept in the daemon as a result snapshot, which
    /// [`Request::ResultSnapshotRows`] reads later: one
    /// [`Response::ResultSnapshot`], then the [`Response::Results`] pages of
    /// the rows that `rows`' offset and limit ask for. `rows`' sort orders
    /// it. `replaces` names the client's earlier result snapshot, which the
    /// daemon drops.
    ResultSnapshot {
        rows: Rows,
        replaces: Option<ResultSnapshotId>,
        /// `replaces` holds this search's matches in `rows`' sort, so the
        /// daemon may make the new result snapshot by updating it with the
        /// files that changed since, instead of searching. An addition
        /// within protocol 22, sent only when set.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        update: bool,
    },
}

/// Which matches a [`Returns::Rows`] search returns, in what order, and with
/// which values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rows {
    pub sort: SortSpec,
    /// Number of leading matches to skip (pagination).
    pub offset: u32,
    /// Maximum matches to return; `None` = all.
    pub limit: Option<u32>,
    pub wants: Vec<Want>,
}

impl Rows {
    /// The rows the search returns. [`super::encode_page`] gives each row the
    /// values this asks for.
    pub fn spec(&self) -> RowsSpec {
        RowsSpec {
            sort: self.sort,
            offset: self.offset,
            limit: self.limit,
            sums: self.wants.contains(&Want::Sums),
        }
    }
}

/// A value that a request asks the results pages to carry beyond each row's
/// path and whether it is a folder. The daemon looks up only what is asked
/// for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Want {
    /// [`ResultItem::size`].
    Size,
    /// [`ResultItem::mtime_ft`].
    DateModified,
    /// [`ResultItem::created_ft`].
    DateCreated,
    /// [`ResultItem::attributes`].
    Attributes,
    /// [`ResultItem::identity`].
    Identity,
    /// [`QueryResults::sums`].
    Sums,
    /// [`ResultItem::counts`].
    Counts,
    /// [`ResultItem::writes`]. An addition within protocol 22.
    Writes,
    /// [`QueryResults::matches_changed`], for a read of a result snapshot.
    /// An addition within protocol 22.
    Changed,
}

/// A server→client message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Response {
    /// Reply to [`Request::Hello`].
    Hello {
        /// Negotiated protocol version.
        proto: u16,
        /// Human-readable server identifier (name/version), for logs.
        server: String,
        /// Whether the index is ready to serve queries.
        ready: bool,
    },
    /// One page of query results.
    Results(QueryResults),
    /// Reply to [`Request::Status`].
    Status(DaemonStatus),
    /// Reply to a [`Returns::Totals`] search.
    Totals(QueryTotals),
    /// Reply to [`Request::SettingsSaved`]: the daemon applies the saved
    /// settings.
    SettingsApplied,
    /// The result snapshot a [`Returns::ResultSnapshot`] search or a
    /// [`Request::SortResultSnapshot`] made; its rows' pages follow.
    ResultSnapshot {
        id: ResultSnapshotId,
        /// The rows it holds, a gone row counted.
        total: u64,
    },
    /// The parts of the request that the daemon could not read, so it
    /// answers without them; the answer follows. A skipped query term is
    /// named by its [`Test`](crate::query::Test) variant, and a skipped
    /// [`Want`] by its own name.
    Skipped { parts: Vec<String> },
    /// The scope folders of a search with [`SearchRequest::more_scopes`]
    /// that it left out, so it answered for the others; the answer follows.
    /// When every folder is on no indexed volume, the search is refused
    /// instead, as one such folder is.
    FoldersLeftOut(FoldersLeftOut),
    /// Reply to [`Request::CountIncluded`].
    IncludedCount {
        /// The entries every indexed volume would keep. A volume that the
        /// settings add is not indexed yet, so it adds none.
        entries: u64,
    },
    /// Reply to [`Request::Wear`].
    Wear(WearReply),
    /// Reply to [`Request::DiskHealth`], in the order of the disk numbers.
    DiskHealth { disks: Vec<Disk> },
    /// Reply to [`Request::Holders`].
    Holders(Holders),
    /// Reply to [`Request::Compare`]: one answer for each entry, in the
    /// request's order. `None` is an entry that is not in the index or that
    /// the client may not see, which the reply does not tell apart.
    Compared { entries: Vec<Option<Compared>> },
    /// Reply to [`Request::Tree`]: the folders that the index vouches for. It
    /// leaves out every folder of which it cannot be sure, and says nothing
    /// about it: the client lists a folder it did not get on the disk.
    Tree(TreePage),
    /// The request failed.
    Error {
        /// Machine-readable failure class.
        code: ProtoError,
        /// Human-readable detail for the user/log.
        message: String,
    },
}

/// One page of matches for a [`SearchRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueryResults {
    /// The match count less the rows the reply left out up to this page;
    /// the last page's total holds (es `totitems` semantics).
    pub total: u64,
    /// The matches in this page, at most [`PAGE_ROWS`].
    pub items: Vec<ResultItem>,
    /// `true` → another `Results` frame follows for the same query.
    pub more: bool,
    /// `true` → at least one volume is bootstrapping/rescanning/failed, or
    /// the search on it stopped at its time limit, so results may be
    /// incomplete. The honesty bit: never presented silently.
    pub volumes_incomplete: bool,
    /// `true` → the size and date pass failed or stopped on at least one
    /// volume in scope; requested size and date columns may be `None`.
    pub metadata_pending: bool,
    /// `true` → the writes of a volume in scope cover only part of the last
    /// hour, so a test of them can leave matches out. `false` from an older
    /// service.
    #[serde(default)]
    pub writes_partial: bool,
    /// `true` → the files that match the result snapshot's search changed
    /// since it ran, so a new search shows other rows. Only a read of a
    /// result snapshot that asks with [`Want::Changed`] sets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub matches_changed: bool,
    /// Always 0: gozlerd sends no index generation. The field stays because
    /// `--json` prints it and scripts may read it.
    pub generation: u64,
    /// Every match's files and folders and their sizes, when the request
    /// asked for them with [`Want::Sums`] and the daemon knows them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sums: Option<MatchSums>,
}

impl QueryResults {
    /// Folds `page`, the next page of the same result set, into this one, so
    /// every reader of a paged answer agrees on what the pages say together:
    /// the rows join, `total`, `generation` and `sums` are the latest page's,
    /// and a flag holds when any page sets it.
    pub fn add_page(&mut self, page: QueryResults) {
        self.total = page.total;
        self.items.extend(page.items);
        self.more = page.more;
        self.volumes_incomplete |= page.volumes_incomplete;
        self.metadata_pending |= page.metadata_pending;
        self.writes_partial |= page.writes_partial;
        self.matches_changed |= page.matches_changed;
        self.generation = page.generation;
        self.sums = page.sums;
    }
}

/// The totals of every match of a [`Returns::Totals`] search.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueryTotals {
    /// Every match, files and folders.
    pub count: u64,
    /// The matches that are files; `None` from a service that sends only
    /// `count`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub files: Option<u64>,
    /// The matches that are folders; `None` as for `files`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub folders: Option<u64>,
    /// The summed size of the matching files in bytes. A folder adds nothing,
    /// because its size is the sum of its files, and a file whose size is
    /// unknown adds nothing.
    pub size: u64,
    /// As [`QueryResults::volumes_incomplete`].
    pub volumes_incomplete: bool,
    /// As [`QueryResults::metadata_pending`]: some sizes may be unknown.
    pub metadata_pending: bool,
    /// As [`QueryResults::writes_partial`].
    #[serde(default)]
    pub writes_partial: bool,
}

impl From<SearchTotals> for QueryTotals {
    fn from(found: SearchTotals) -> Self {
        QueryTotals {
            count: found.totals.count(),
            files: Some(found.totals.files),
            folders: Some(found.totals.folders),
            size: found.totals.size,
            volumes_incomplete: found.volumes_incomplete,
            metadata_pending: found.metadata_pending,
            writes_partial: found.writes_partial,
        }
    }
}

/// One matched file or directory. A row of a result snapshot whose file is
/// gone has an empty path and no other field ([`Self::is_gone`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultItem {
    /// Full path, WTF-8 lossy-decoded to UTF-8 (lone surrogates → U+FFFD).
    pub path: String,
    /// Exact UTF-16 code units of the path, present ONLY when [`Self::path`]
    /// was lossy (the name contained unpaired surrogates). Clients that need
    /// exact fidelity reconstruct the `OsString` from this.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub path_u16: Option<Vec<u16>>,
    /// Size in bytes, a folder's being the size of the files below it; `None`
    /// = unknown or not requested.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub size: Option<u64>,
    /// Raw FILETIME modification stamp; `None` = unknown or not requested.
    /// The client formats it (locale/timezone stays client-side).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub mtime_ft: Option<i64>,
    /// Raw FILETIME creation stamp; `None` = unknown, not requested, or
    /// Dates created off.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub created_ft: Option<i64>,
    pub is_dir: bool,
    /// The attributes, as `FILE_ATTRIBUTE_*` bits; `None` = not requested.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub attributes: Option<Attributes>,
    /// For a folder, how many files and folders are below it, as `files`
    /// and `folders`; `None` = a file, unknown or not requested.
    #[serde(flatten)]
    pub counts: Option<Counts>,
    /// The writes of the last hour, as `writes` and `written`; `None` =
    /// unknown or not requested.
    #[serde(flatten)]
    pub writes: Option<ItemWrites>,
    /// `None` = not requested, or a gone row. Boxed, so the items of a
    /// search that does not ask for it stay small.
    #[serde(flatten)]
    pub identity: Option<Box<FileIdentity>>,
}

/// The writes of the last hour of a file's name or a folder's files
/// (`docs/DESIGN.md`, "Writes").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemWrites {
    pub writes: u32,
    /// The bytes those writes are known to have put on the disk, which
    /// [`Written::of`](crate::index::writes::Written::of) reads with
    /// `marks`. `--json` prints that Written instead (`output::results`).
    #[serde(skip)]
    pub written: u64,
    /// The kinds of write and whether some of their bytes are unknown.
    #[serde(skip)]
    pub marks: Marks,
}

/// Which file a result is: the same file on the same volume however it is
/// renamed or moved there. Every hard link of a file has its identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    /// The volume's GUID path, the text of [`VolumeStatus::guid`].
    pub volume: String,
    pub file_id: Frn,
}

impl ResultItem {
    /// A row of a result snapshot whose file was deleted, moved out of the
    /// search's folder, or has no full path now.
    pub fn gone() -> Self {
        ResultItem {
            path: String::new(),
            path_u16: None,
            size: None,
            mtime_ft: None,
            created_ft: None,
            is_dir: false,
            attributes: None,
            counts: None,
            writes: None,
            identity: None,
        }
    }

    /// Whether this is a [`Self::gone`] row: no file has an empty path.
    pub fn is_gone(&self) -> bool {
        self.path.is_empty()
    }
}

/// Daemon-wide index status.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Per-volume status, one entry per indexed volume.
    pub volumes: Vec<VolumeStatus>,
    /// `true` → at least one volume is not fully live.
    pub volumes_incomplete: bool,
    /// Daemon working-set bytes (what Task Manager's Memory column tracks),
    /// self-reported at the moment of the status request. 0 = unavailable.
    #[serde(default)]
    pub process_working_set: u64,
    /// Daemon commit charge (private bytes). This is the real footprint the
    /// process holds regardless of what is currently resident. 0 = unavailable.
    #[serde(default)]
    pub process_private_bytes: u64,
    /// The bytes the daemon's allocator holds from Windows, in use or freed
    /// and not yet returned: the part of [`Self::process_private_bytes`]
    /// inside the allocator. 0 = unavailable.
    pub allocator_committed: u64,
    /// The bytes the result snapshots the daemon keeps hold.
    pub result_snapshots_bytes: u64,
    /// The pages the indexes take their memory from, which are not in the
    /// allocator; `None` from a daemon whose indexes are in the allocator.
    #[serde(default)]
    pub index_pages: Option<IndexPages>,
    /// The Include settings the daemon applies; `None` from a daemon before
    /// protocol 8.
    #[serde(default)]
    pub include: Option<IndexSettings>,
    /// The fixed NTFS and ReFS volumes that the Include settings leave out,
    /// which [`Self::volumes`] does not list.
    #[serde(default)]
    pub left_out: Vec<LeftOutVolume>,
    /// What the client that asked sees in its searches.
    pub caller_sees: CallerSees,
    /// The folder links the client sees, when they differ from the ones it
    /// holds ([`Request::Status`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Links>,
    /// The bytes of nonpaged pool that `ntfs.sys` holds under
    /// [`alarm::NTFS_TAG`](crate::alarm::NTFS_TAG), as of the service's last
    /// sample. `None` before the first sample, after a read that failed, and
    /// from a service that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ntfs_memory: Option<u64>,
}

/// The bytes the daemon's indexes hold from Windows in pages of their own,
/// and the bytes of them locked in RAM; the difference is what Windows
/// refused to lock, which a search may wait for the disk to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexPages {
    pub held: u64,
    pub locked: u64,
}

/// What a client sees in its searches, which gozlerd decides from the
/// client's token for each request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallerSees {
    /// Every entry: the client runs as SYSTEM or holds an account on the
    /// list of users and groups who see every file.
    EveryFile,
    /// The entries in folders the client may list.
    Filtered,
    /// Nothing: gozlerd could not tell who the client is, so it refuses the
    /// client's searches.
    Unidentified,
}

/// A volume that the Include settings leave out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeftOutVolume {
    /// Stable volume GUID path identifier.
    pub guid: String,
    /// Mount points (drive letters / folder mounts) of the volume.
    pub mounts: Vec<String>,
}

impl LeftOutVolume {
    /// Where the volume is mounted.
    pub fn mounted(&self) -> VolumeMounts<'_> {
        VolumeMounts {
            mounts: &self.mounts,
            guid: &self.guid,
        }
    }
}

/// Heap bytes of one index component on the wire: live bytes and allocated
/// (capacity) bytes. See `IndexMemory` in gozler-core for what each component is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemPair {
    pub used: u64,
    pub alloc: u64,
}

/// Per-component memory breakdown of one volume's index, for `--status`.
/// All-zero when the daemon predates this field (serde default).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VolumeMemory {
    pub entries: MemPair,
    pub arena_raw: MemPair,
    pub arena_folded: MemPair,
    pub frn_map: MemPair,
    /// Per-unique-name tables (pairs, refcounts, chain heads, intern table).
    pub name_tables: MemPair,
    pub dir_children: MemPair,
    /// The folder security descriptors, each distinct one once.
    pub descriptors: MemPair,
    /// The table of writes of the last hour; `None` from an older service.
    #[serde(default)]
    pub writes: Option<MemPair>,
    /// The list of folders copied into themselves; `None` from an older
    /// service.
    #[serde(default)]
    pub repeats: Option<MemPair>,
    /// Which FRN-map backing is in use ("dense" / "sparse").
    pub frn_map_kind: String,
}

impl VolumeMemory {
    /// The sum of every component.
    pub fn total(&self) -> MemPair {
        let parts = [
            self.entries,
            self.arena_raw,
            self.arena_folded,
            self.frn_map,
            self.name_tables,
            self.dir_children,
            self.descriptors,
            self.writes.unwrap_or_default(),
            self.repeats.unwrap_or_default(),
        ];
        MemPair {
            used: parts.iter().map(|p| p.used).sum(),
            alloc: parts.iter().map(|p| p.alloc).sum(),
        }
    }
}

/// Status of one indexed volume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolumeStatus {
    /// Stable volume GUID path identifier.
    pub guid: String,
    /// Mount points (drive letters / folder mounts) of the volume.
    pub mounts: Vec<String>,
    pub phase: VolumePhase,
    pub progress: Option<IndexProgress>,
    /// Number of indexed entries on the volume.
    pub entries: u64,
    /// Index generation for the volume.
    pub generation: u64,
    /// `true` → the size and date pass failed or stopped for this volume, so
    /// some sizes and dates are unknown.
    pub metadata_pending: bool,
    /// Maximum size of the volume's USN journal in bytes; `None` for a volume
    /// without one (or from daemons predating the field). It bounds how long
    /// the daemon can be down and still replay changes instead of rescanning.
    #[serde(default)]
    pub journal_max_bytes: Option<u64>,
    /// Index drift counters. Non-zero values are not errors on their own (a
    /// missed delete or a slot reuse is normal on a busy volume), but they are
    /// the only outward sign that the index and the volume have diverged.
    ///
    /// `placeholders_created` counts every placeholder since the index was
    /// made, also the many a build makes and fills, so `orphans` tells what
    /// is still missing.
    #[serde(default)]
    pub placeholders_created: u64,
    /// Entries with no full path because a folder above them is not in the
    /// index or is in a loop ([`VolumeIndex::orphan_count`]); a search leaves
    /// them out.
    /// `None` from a service that does not report them.
    ///
    /// [`VolumeIndex::orphan_count`]: crate::index::VolumeIndex::orphan_count
    #[serde(default)]
    pub orphans: Option<u64>,
    #[serde(default)]
    pub delete_of_unknown: u64,
    #[serde(default)]
    pub stale_slots: u64,
    /// Files whose names could not be read and that the index no longer
    /// reads again (`IndexStats::link_reconciles_dropped`), so their names
    /// may be stale until the next rescan.
    #[serde(default)]
    pub link_reconciles_dropped: u64,
    /// Files whose names could not be read yet, which the service reads
    /// again ([`VolumeIndex::unread_link_count`]); until then their names
    /// may be stale. `None` from a service that does not report them.
    ///
    /// [`VolumeIndex::unread_link_count`]: crate::index::VolumeIndex::unread_link_count
    #[serde(default)]
    pub unread_links: Option<u64>,
    /// The folders whose descriptor is not read yet or whose read failed
    /// ([`VolumeIndex::unread_folder_count`]); 0 for a volume never indexed.
    /// Each such folder's entries are hidden from every user who does not
    /// see every file.
    ///
    /// [`VolumeIndex::unread_folder_count`]: crate::index::VolumeIndex::unread_folder_count
    pub unread_folders: u64,
    /// Per-component index memory breakdown. `None` from daemons predating it.
    #[serde(default)]
    pub memory: Option<VolumeMemory>,
    /// The volume's writes of the last hour; `None` for a volume without a
    /// journal, and from daemons predating the field.
    #[serde(default)]
    pub writes: Option<WritesStatus>,
}

/// What a client reads of a volume's table of writes
/// ([`Writes`](crate::index::writes::Writes)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WritesStatus {
    /// From when the values are complete, as a FILETIME: when the build that
    /// installed the table took its journal cursor, or when the clock was
    /// set back.
    pub counted_since: i64,
    /// The rows in use.
    pub rows: u32,
    /// The most rows the table holds.
    pub size: u32,
    /// "May be low by": every value on the volume may be up to this many
    /// writes and `low_bytes` bytes higher than the table says.
    pub low_writes: u64,
    pub low_bytes: u64,
}

impl VolumeStatus {
    /// Where the volume is mounted.
    pub fn mounted(&self) -> VolumeMounts<'_> {
        VolumeMounts {
            mounts: &self.mounts,
            guid: &self.guid,
        }
    }
}

/// Machine-readable failure class carried by [`Response::Error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProtoError {
    /// The query cannot run as sent: the query string failed to parse, or its
    /// scope is on no indexed volume.
    BadQuery,
    /// The client requested an unsupported protocol version or feature.
    Unsupported,
    /// The summed size of the matches does not fit in 64 bits, which only a
    /// corrupt size in the index can cause.
    Overflow,
    /// The result snapshot a [`Request::ResultSnapshotRows`] names was
    /// dropped, or a volume's index was replaced since the search; a new
    /// search answers instead.
    ResultSnapshotGone,
    /// A part of the request that only a newer daemon reads, such as a new
    /// kind of request, `Returns` or sort key, or a new field of a request
    /// type that refuses unknown fields. The message is the part's path in
    /// the request, such as `Search.returns.Rows.sort`.
    UnknownRequest,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wtf8;

    fn rt_request(req: &Request) {
        let json = serde_json::to_string(req).expect("serialize");
        let back: Request = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&back, req, "json: {json}");
    }

    fn rt_response(resp: &Response) {
        let json = serde_json::to_string(resp).expect("serialize");
        let back: Response = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&back, resp, "json: {json}");
    }

    /// A result snapshot's id takes all 128 bits, which serde cannot read as
    /// a number inside a tagged request or reply; the daemon would refuse
    /// every read and the window search again without end.
    #[test]
    fn a_result_snapshot_id_round_trips_in_its_request_and_reply() {
        let id = ResultSnapshotId(u128::MAX - 5);
        rt_response(&Response::ResultSnapshot { id, total: 3 });
        rt_request(&Request::ResultSnapshotRows(SnapshotRowsRequest {
            id,
            offset: 1,
            limit: None,
            wants: vec![Want::Size],
        }));
    }

    /// A run id takes all 64 bits. Read back wrong inside the tagged request
    /// or reply, every reply would look like a service that started again:
    /// every event, so the window would warn in a loop.
    #[test]
    fn a_run_id_round_trips_in_the_wear_request_and_reply() {
        let run = u64::MAX - 5;
        rt_request(&Request::Wear(WearRequest {
            after: RepeatsAfter {
                run,
                number: u64::MAX - 7,
            },
            copies: 4,
            limits: WearLimits::default(),
        }));
        rt_response(&Response::Wear(WearReply {
            run,
            highest: 12,
            events: vec![RepeatingFolder {
                number: 12,
                top: r"C:\build\out".into(),
                deepest: Some(r"C:\build\out\out\out\out".into()),
                period: 1,
                copies: 4,
                time: 133_500_000_000_000_000,
            }],
            dropped: 0,
            alarms: Vec::new(),
        }));
    }

    fn sample_items() -> Vec<ResultItem> {
        vec![
            ResultItem {
                path: r"C:\src\main.rs".into(),
                path_u16: None,
                size: Some(1234),
                mtime_ft: Some(133_500_000_000_000_000),
                created_ft: None,
                is_dir: false,
                attributes: None,
                counts: None,
                identity: None,
                writes: None,
            },
            ResultItem {
                path: r"C:\src".into(),
                path_u16: None,
                size: None,
                mtime_ft: None,
                created_ft: None,
                is_dir: true,
                attributes: None,
                counts: None,
                identity: None,
                writes: None,
            },
        ]
    }

    #[test]
    fn request_hello_round_trips() {
        rt_request(&Request::Hello {
            proto_min: 1,
            proto_max: 3,
            client: "gozler-cli 0.1.0".into(),
        });
    }

    #[test]
    fn request_status_round_trips() {
        rt_request(&Request::Status {
            links_held: Some(7),
        });
    }

    #[test]
    fn response_hello_round_trips() {
        rt_response(&Response::Hello {
            proto: PROTO_VERSION,
            server: "gozlerd 0.1.0".into(),
            ready: false,
        });
    }

    #[test]
    fn response_results_round_trips() {
        rt_response(&Response::Results(QueryResults {
            total: 987_654,
            items: sample_items(),
            more: true,
            volumes_incomplete: true,
            metadata_pending: true,
            writes_partial: false,
            matches_changed: false,
            generation: 42,
            sums: Some(MatchSums {
                files: 3,
                file_bytes: 7,
                files_without_size: 1,
                folders: 2,
                folder_bytes: 11,
                folder_bytes_at_least: true,
            }),
        }));
        // Empty page.
        rt_response(&Response::Results(QueryResults {
            total: 0,
            items: vec![],
            more: false,
            volumes_incomplete: false,
            metadata_pending: false,
            writes_partial: false,
            matches_changed: false,
            generation: 0,
            sums: None,
        }));
    }

    #[test]
    fn response_status_round_trips_every_phase() {
        let phases = [
            VolumePhase::Bootstrapping,
            VolumePhase::Live,
            VolumePhase::Rescanning,
            VolumePhase::Offline,
            VolumePhase::Failed {
                reason: "journal wrapped".into(),
            },
        ];
        let volumes: Vec<VolumeStatus> = phases
            .into_iter()
            .enumerate()
            .map(|(i, phase)| VolumeStatus {
                guid: format!(r"\\?\Volume{{0000000{i}-aaaa-bbbb-cccc-ddddeeeeffff}}\"),
                mounts: vec![format!(r"{}:\", char::from(b'C' + i as u8))],
                phase,
                progress: Some(IndexProgress::Scanning {
                    entries: 400,
                    percent: Some(62),
                }),
                entries: 1_000_000 + i as u64,
                generation: i as u64,
                metadata_pending: i % 2 == 0,
                journal_max_bytes: (i % 2 == 1).then_some(64 << 20),
                placeholders_created: i as u64,
                orphans: (i % 2 == 1).then_some(7 * i as u64),
                delete_of_unknown: 2 * i as u64,
                stale_slots: 3 * i as u64,
                link_reconciles_dropped: 4 * i as u64,
                unread_links: (i % 2 == 0).then_some(6 * i as u64),
                unread_folders: 5 * i as u64,
                memory: Some(VolumeMemory {
                    entries: MemPair {
                        used: 10 * i as u64,
                        alloc: 20 * i as u64,
                    },
                    frn_map_kind: "sparse".into(),
                    ..VolumeMemory::default()
                }),
                writes: (i % 2 == 0).then_some(WritesStatus {
                    counted_since: 133_800_000_000_000_000,
                    rows: 1204,
                    size: 65536,
                    low_writes: 3,
                    low_bytes: 40 << 20,
                }),
            })
            .collect();
        rt_response(&Response::Status(DaemonStatus {
            volumes,
            volumes_incomplete: true,
            process_working_set: 123_456_789,
            process_private_bytes: 987_654_321,
            allocator_committed: 876_543_210,
            result_snapshots_bytes: 32_000_000,
            index_pages: Some(IndexPages {
                held: 300_000_000,
                locked: 290_000_000,
            }),
            include: Some(crate::include::IndexSettings::default()),
            left_out: vec![LeftOutVolume {
                guid: r"\\?\Volume{d}\".into(),
                mounts: vec![r"D:\".into()],
            }],
            caller_sees: CallerSees::Filtered,
            links: Some(Links::new(vec![crate::links::FolderLink {
                link: r"C:\repo\artifacts".into(),
                target: r"V:\artifacts".into(),
            }])),
            ntfs_memory: Some(134 << 20),
        }));
    }

    #[test]
    fn response_error_round_trips_every_code() {
        for code in [
            ProtoError::BadQuery,
            ProtoError::Unsupported,
            ProtoError::Overflow,
            ProtoError::UnknownRequest,
        ] {
            rt_response(&Response::Error {
                code,
                message: format!("{code:?} happened"),
            });
        }
    }

    #[test]
    fn clean_result_item_omits_optional_fields() {
        let item = ResultItem {
            path: r"C:\clean.txt".into(),
            path_u16: None,
            size: None,
            mtime_ft: None,
            created_ft: None,
            is_dir: false,
            attributes: None,
            counts: None,
            identity: None,
            writes: None,
        };
        let json = serde_json::to_string(&item).expect("serialize");
        assert!(!json.contains("path_u16"), "json: {json}");
        assert!(!json.contains("size"), "json: {json}");
        assert!(!json.contains("mtime_ft"), "json: {json}");
    }

    #[test]
    fn absent_optional_fields_deserialize_to_none() {
        let item: ResultItem =
            serde_json::from_str(r#"{"path":"C:\\a.txt","is_dir":false}"#).expect("deserialize");
        assert_eq!(item.path_u16, None);
        assert_eq!(item.size, None);
        assert_eq!(item.mtime_ft, None);
    }

    #[test]
    fn lossy_path_carries_exact_code_units() {
        // A name with an unpaired high surrogate: WTF-8 flags it lossy, so
        // the item ships path_u16 with the exact original units.
        let units: Vec<u16> = vec![b'C' as u16, b':' as u16, b'\\' as u16, 0xD800, b'x' as u16];
        let mut wtf8_bytes = Vec::new();
        wtf8::from_utf16(&units, &mut wtf8_bytes);
        assert!(core::str::from_utf8(&wtf8_bytes).is_err());
        let item = ResultItem {
            path: wtf8::to_string_lossy(&wtf8_bytes),
            path_u16: Some(units.clone()),
            size: Some(7),
            mtime_ft: Some(-1),
            created_ft: None,
            is_dir: false,
            attributes: None,
            counts: None,
            identity: None,
            writes: None,
        };
        assert!(item.path.contains('\u{FFFD}'));
        let json = serde_json::to_string(&item).expect("serialize");
        assert!(json.contains("path_u16"), "json: {json}");
        let back: ResultItem = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, item);
        assert_eq!(back.path_u16.as_deref(), Some(units.as_slice()));
    }

    #[test]
    fn unknown_json_fields_are_ignored() {
        // Additive evolution: a newer peer may send fields we don't know.
        let resp: Response = serde_json::from_str(
            r#"{"t":"Hello","proto":1,"server":"gozlerd","ready":true,"new_field":[1,2,3]}"#,
        )
        .expect("top-level extra field");
        assert_eq!(
            resp,
            Response::Hello {
                proto: 1,
                server: "gozlerd".into(),
                ready: true
            }
        );
    }
}
