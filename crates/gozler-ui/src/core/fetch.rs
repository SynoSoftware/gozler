//! The requests the model asks for and the replies it accepts, in the core's
//! terms, so the model's handling of replies and failures is tested without
//! a daemon (DESIGN.md: Requests). `app::work::requests` runs bounded
//! purposes and answers each [`Fetch`] with a [`Fetched`].

use super::model::Column;
use super::panel::Side;
use super::selection::row_count;
use super::work::Interest;
use gozler_client::NotRunning;
use gozler_core::include::IndexSettings;
use gozler_core::output::ResultFormat;
use gozler_core::proto::{
    DaemonStatus, PROTO_VERSION, QueryTotals, Request, ResultItem, ResultSnapshotId, Returns, Rows,
    SearchRequest, SnapshotRowsRequest, SortSnapshotRequest, Want,
};
use gozler_core::query::MatchSums;
use gozler_core::search::Search;
use gozler_core::types::SortSpec;
use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// A list that shows gozlerd's results: Search's results list, or a
/// search panel's list (DESIGN.md: Search in a panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum List {
    Search,
    Panel(Side),
}

impl List {
    pub(crate) const ALL: [List; 3] = [
        List::Search,
        List::Panel(Side::Left),
        List::Panel(Side::Right),
    ];
}

/// What a request is for. At most one request of each purpose is current;
/// starting one replaces interest in that purpose and no other (DESIGN.md:
/// window rule 4). Each list has its own `Results` and `Selection`, so a
/// search in one list never cancels another list's request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// The list's rows: a new search's first chunk, or a chunk of the shown
    /// search.
    Results(List),
    /// The selected rows that the cache lacks, or the contents of the one
    /// selected folder.
    Selection(List),
    Status,
    Export,
    /// Settings' search for a program, which the Use Total Commander link
    /// sends.
    Program,
    /// Settings > Include's preview count.
    IncludeCount,
    /// Telling the service that the Include settings are saved; apart from
    /// the count, so a new count never cancels it.
    SettingsSaved,
    /// A panel's folder sizes, one purpose for each panel, so one panel's
    /// request never cancels the other's (DESIGN.md: Folder sizes).
    FolderSizes(Side),
    /// Search's live refresh, apart from `Results`, because it runs in the
    /// background: it shows no wait and offers no Cancel (DESIGN.md:
    /// Results list).
    Refresh,
}

impl Purpose {
    pub(crate) const ALL: [Purpose; 14] = [
        Purpose::Results(List::Search),
        Purpose::Results(List::Panel(Side::Left)),
        Purpose::Results(List::Panel(Side::Right)),
        Purpose::Selection(List::Search),
        Purpose::Selection(List::Panel(Side::Left)),
        Purpose::Selection(List::Panel(Side::Right)),
        Purpose::Status,
        Purpose::Export,
        Purpose::Program,
        Purpose::IncludeCount,
        Purpose::SettingsSaved,
        Purpose::FolderSizes(Side::Left),
        Purpose::FolderSizes(Side::Right),
        Purpose::Refresh,
    ];

    pub(crate) fn interest(self) -> Interest {
        match self {
            Self::Status | Self::FolderSizes(_) | Self::Refresh => Interest::Background,
            _ => Interest::Awaited,
        }
    }
}

/// Which request a reply answers; a newer request has a larger number, and
/// the model drops a reply that is not the newest of its purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Generation(pub(crate) u64);

/// A request the model wants sent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fetch {
    pub(crate) generation: Generation,
    pub(crate) ask: Ask,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ask {
    /// One chunk of a list's rows, gathered from all its pages.
    Rows(List, ChunkAsk),
    Selection(List, SelectionAsk),
    /// The entries below the one selected folder of Search's list and the
    /// summed size of its files: the totals of an empty search scoped to
    /// it, as `gozler -get-folder-size` asks. Only Search's inspector shows
    /// them.
    FolderSize(Search),
    Export(ExportAsk),
    /// The service's state, with the folder links when their
    /// [`gozler_core::links::Links::fingerprint`] is not `links_held`.
    Status {
        links_held: u64,
    },
    /// The rows of a search for a program, answered with
    /// [`Outcome::Rows`].
    Program(ChunkAsk),
    /// How many entries the index would keep under the settings.
    CountIncluded(IndexSettings),
    /// The Include settings are saved, so the service applies them.
    SettingsSaved,
    /// The direct subfolders of a panel's folder, whose sizes the panel
    /// shows, answered with [`Outcome::Rows`].
    FolderSizes(Side, ChunkAsk),
    /// Search's first chunk again for a live refresh, answered whole with
    /// [`Outcome::Rows`].
    Refresh(ChunkAsk),
    /// The values of Search's rows on screen again, from its result
    /// snapshot, answered with [`Outcome::Values`].
    Values(ValuesAsk),
}

/// The rows on screen read again from a list's result snapshot, for their
/// values, with the cached chunks that hold them, which the request's
/// thread copies with the new rows in place, so the window's thread copies
/// no chunk (DESIGN.md: Results list).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ValuesAsk {
    pub(crate) rows: ChunkAsk,
    /// Sorted by their start.
    pub(crate) cached: Vec<CachedRows>,
    /// The read also asks whether the files that match the search changed
    /// since its result snapshot was made; not once a read said so, because
    /// the service tests every file changed since for it.
    pub(crate) check_matches: bool,
}

impl ValuesAsk {
    /// The request that reads the rows again, and asks whether the files
    /// that match the search changed, when `check_matches`.
    pub(crate) fn request(&self) -> Request {
        let mut request = self.rows.request();
        if let Request::ResultSnapshotRows(read) = &mut request
            && self.check_matches
        {
            read.wants.push(Want::Changed);
        }
        request
    }

    /// The cached chunks with `read`, the rows from `self.rows.start` on, in
    /// place of the rows they held. A row past a chunk's rows changes
    /// nothing.
    pub(crate) fn merge(self, read: Arc<[ResultItem]>) -> Vec<CachedRows> {
        let start = self.rows.start;
        (self.cached.into_iter())
            .map(|CachedRows { range, rows }| {
                let mut merged = rows.to_vec();
                for (position, row) in (start..).zip(read.iter()) {
                    let at =
                        (position.checked_sub(range.start)).and_then(|at| usize::try_from(at).ok());
                    if let Some(slot) = at.and_then(|at| merged.get_mut(at)) {
                        slot.clone_from(row);
                    }
                }
                CachedRows {
                    range,
                    rows: merged.into(),
                }
            })
            .collect()
    }
}

/// The rows of `search` in the order `sort` from the position `start`, at
/// most `len` of them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChunkAsk {
    pub(crate) search: Search,
    pub(crate) sort: SortSpec,
    pub(crate) start: u64,
    pub(crate) len: u64,
    pub(crate) snapshot: FromSnapshot,
    /// The optional values the rows carry.
    pub(crate) needs: Needs,
}

/// The values of a row that only some views show, so a request asks for them
/// only while one does: an older service does not read their wants, and they
/// cost bytes a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    /// The writes, which a Writes or Written column or the inspector shows.
    pub(crate) writes: bool,
    /// A folder's counts of files and folders, which a Files or Folders
    /// column shows.
    pub(crate) counts: bool,
}

impl Needs {
    /// The values that `columns` show.
    pub(crate) fn of(columns: impl IntoIterator<Item = Column>) -> Needs {
        columns
            .into_iter()
            .fold(Needs::default(), |needs, column| Needs {
                writes: needs.writes || matches!(column, Column::Writes | Column::Written),
                counts: needs.counts || matches!(column, Column::Files | Column::Folders),
            })
    }

    /// Whether `self` needs a value that `before` did not, so the rows shown
    /// lack it.
    pub(crate) fn exceed(self, before: Needs) -> bool {
        (self.writes && !before.writes) || (self.counts && !before.counts)
    }
}

/// Whether a chunk comes from a result snapshot (DESIGN.md: Result
/// snapshots).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FromSnapshot {
    /// From a search, as a new search's first chunk.
    #[default]
    No,
    /// From a result snapshot that the request makes of the search, which
    /// drops the list's earlier one.
    Make { replaces: Option<ResultSnapshotId> },
    /// From the list's result snapshot.
    Read(ResultSnapshotId),
    /// From a result snapshot that the request makes by sorting the list's
    /// one again in the ask's sort, with no search, which replaces it.
    Sort(ResultSnapshotId),
    /// From a result snapshot that the request makes by updating the list's
    /// one, of the ask's search and sort, with the files changed since,
    /// which replaces it; the service searches again when only a search can
    /// tell.
    Update(ResultSnapshotId),
}

impl ChunkAsk {
    /// The request that asks the service for the chunk.
    pub(crate) fn request(&self) -> Request {
        // A list holds fewer than 2^32 rows, because an index does.
        let offset = u32::try_from(self.start).unwrap_or(u32::MAX);
        let limit = Some(u32::try_from(self.len).unwrap_or(u32::MAX));
        // Only an index with Dates created on sends them, eight bytes a row,
        // and attributes four, so showing one of their columns needs no
        // second request.
        let mut wants = vec![
            Want::Size,
            Want::DateModified,
            Want::DateCreated,
            Want::Attributes,
        ];
        // The writes are thirteen bytes a row and the counts eight, so only a
        // list that shows them asks.
        if self.needs.writes {
            wants.push(Want::Writes);
        }
        if self.needs.counts {
            wants.push(Want::Counts);
        }
        // The status bar shows them beside the total. The service sums every
        // match for them, so only the first chunk asks, and the later chunks
        // keep its sums.
        if self.start == 0 {
            wants.push(Want::Sums);
        }
        let rows = Rows {
            sort: self.sort,
            offset,
            limit,
            wants,
        };
        match self.snapshot {
            FromSnapshot::No => Request::Search(self.search.clone().request(Returns::Rows(rows))),
            FromSnapshot::Make { replaces } => {
                Request::Search((self.search.clone()).request(Returns::ResultSnapshot {
                    rows,
                    replaces,
                    update: false,
                }))
            }
            FromSnapshot::Update(id) => {
                Request::Search((self.search.clone()).request(Returns::ResultSnapshot {
                    rows,
                    replaces: Some(id),
                    update: true,
                }))
            }
            FromSnapshot::Read(id) => Request::ResultSnapshotRows(SnapshotRowsRequest {
                id,
                offset,
                limit,
                wants: rows.wants,
            }),
            FromSnapshot::Sort(id) => Request::SortResultSnapshot(SortSnapshotRequest { id, rows }),
        }
    }
}

/// The selected rows: one request for `span`, from the first selected
/// position to the last, widened to the cached chunks it overlaps. The
/// thread keeps only the rows at `positions` and inside `cached`, so a
/// Ctrl+click on row 0 and on row 99,999 carries two files and at most the
/// cache, not 100,000 rows (DESIGN.md: The selection).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectionAsk {
    pub(crate) span: ChunkAsk,
    /// Sorted and apart, as the list gives them.
    pub(crate) positions: Arc<Vec<Range<u64>>>,
    /// The cached chunks inside `span`, sorted.
    pub(crate) cached: Vec<Range<u64>>,
}

impl SelectionAsk {
    /// Whether the row at `position` is one the reply carries.
    pub(crate) fn keeps(&self, position: u64) -> bool {
        inside(&self.positions, position) || inside(&self.cached, position)
    }
}

/// Whether `position` is in one of `ranges`, which are sorted and apart.
pub(crate) fn inside(ranges: &[Range<u64>], position: u64) -> bool {
    let after = ranges.partition_point(|r| r.end <= position);
    ranges.get(after).is_some_and(|r| r.contains(&position))
}

/// Every match of `search` in the order `sort`, written to `path` as
/// `format` says, page by page as `gozler -export-csv` writes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExportAsk {
    pub(crate) search: Search,
    pub(crate) sort: SortSpec,
    pub(crate) path: PathBuf,
    pub(crate) format: ResultFormat,
    /// Whether the file has an Attributes column, as `gozler` asks only
    /// then.
    pub(crate) want_attributes: bool,
    /// Whether the file has a Date created column, likewise.
    pub(crate) want_created: bool,
    /// Whether the file has a Writes or a Written column, likewise.
    pub(crate) want_writes: bool,
    /// Whether the file has a Files or a Folders column, likewise.
    pub(crate) want_counts: bool,
}

impl ExportAsk {
    pub(crate) fn request(&self) -> SearchRequest {
        let mut wants = vec![Want::Size, Want::DateModified];
        if self.want_created {
            wants.push(Want::DateCreated);
        }
        if self.want_attributes {
            wants.push(Want::Attributes);
        }
        if self.want_writes {
            wants.push(Want::Writes);
        }
        if self.want_counts {
            wants.push(Want::Counts);
        }
        self.search.clone().request(Returns::Rows(Rows {
            sort: self.sort,
            offset: 0,
            limit: None,
            wants,
        }))
    }
}

impl Fetch {
    pub(crate) fn purpose(&self) -> Purpose {
        match self.ask {
            Ask::Rows(list, _) => Purpose::Results(list),
            Ask::Selection(list, _) => Purpose::Selection(list),
            Ask::FolderSize(_) => Purpose::Selection(List::Search),
            Ask::Export(_) => Purpose::Export,
            Ask::Status { .. } => Purpose::Status,
            Ask::Program(_) => Purpose::Program,
            Ask::CountIncluded(_) => Purpose::IncludeCount,
            Ask::SettingsSaved => Purpose::SettingsSaved,
            Ask::FolderSizes(side, _) => Purpose::FolderSizes(side),
            Ask::Refresh(_) | Ask::Values(_) => Purpose::Refresh,
        }
    }
}

/// A reply to a [`Fetch`]. An export sends several: its progress, then its
/// end.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fetched {
    pub(crate) purpose: Purpose,
    pub(crate) generation: Generation,
    pub(crate) outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    Rows(Chunk),
    /// The reply to [`Ask::Values`]: its cached chunks with the rows read
    /// again in place, and whether the files that match the search changed
    /// since its result snapshot was made.
    Values {
        cached: Vec<CachedRows>,
        matches_changed: bool,
    },
    Selection(SelectionRows),
    /// The reply to [`Ask::FolderSize`].
    Totals(QueryTotals),
    /// The reply to [`Ask::CountIncluded`].
    IncludedCount(u64),
    /// The reply to [`Ask::SettingsSaved`].
    SettingsApplied,
    /// The service's status, its version, and the gozlerd.exe files around
    /// it.
    Status(DaemonStatus, String, Box<Programs>),
    /// The rows an export has written so far.
    ExportProgress {
        rows: u64,
    },
    Exported {
        rows: u64,
    },
    /// Creating or writing the export's file failed; the partial file is
    /// deleted.
    ExportFailed(WriteFailure),
    /// The result snapshot a chunk or a selection was read from is gone, so
    /// the list searches again.
    ResultSnapshotGone,
    Failed(DaemonFailure),
}

impl Outcome {
    pub(crate) fn items(&self) -> usize {
        match self {
            Self::Rows(chunk) => chunk.rows.len(),
            Self::Values { cached, .. } => cached.iter().map(|chunk| chunk.rows.len()).sum(),
            Self::Selection(rows) => rows
                .files
                .len()
                .saturating_add(rows.cached.iter().map(|chunk| chunk.rows.len()).sum()),
            _ => 0,
        }
    }
}

/// The rows a [`SelectionAsk`] keeps, read at one moment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectionRows {
    pub(crate) files: Arc<[ResultItem]>,
    pub(crate) cached: Vec<CachedRows>,
    /// The result snapshot the request made, whose rows these are.
    pub(crate) made: Option<ResultSnapshotId>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CachedRows {
    /// The original cached span, also when its replacement is shorter.
    pub(crate) range: Range<u64>,
    pub(crate) rows: Arc<[ResultItem]>,
}

impl SelectionRows {
    /// Partitions on the producer thread; only rows held by both the selection
    /// and cache are copied, preserving the one-moment selection rule.
    pub(crate) fn new(
        positions: &[Range<u64>],
        rows: Vec<(u64, ResultItem)>,
        cached: Vec<Range<u64>>,
        made: Option<ResultSnapshotId>,
    ) -> Self {
        let selected = row_count(positions);
        let cache_size = row_count(&cached);
        let mut files = Vec::with_capacity(usize::try_from(selected).unwrap_or(0));
        let mut cache = Vec::with_capacity(usize::try_from(cache_size).unwrap_or(0));
        for (position, row) in rows {
            match (inside(positions, position), inside(&cached, position)) {
                (true, true) => {
                    files.push(row.clone());
                    cache.push((position, row));
                }
                (true, false) => files.push(row),
                (false, _) => cache.push((position, row)),
            }
        }
        let mut cache = cache.into_iter().peekable();
        let cached = cached
            .into_iter()
            .map(|range| {
                let rows = std::iter::from_fn(|| cache.next_if(|(at, _)| *at < range.end))
                    .filter(|(at, _)| *at >= range.start)
                    .map(|(_, row)| row)
                    .collect();
                CachedRows { range, rows }
            })
            .collect();
        Self {
            files: files.into(),
            cached,
            made,
        }
    }
}

/// Why a file could not be written, as Windows said it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WriteFailure {
    pub(crate) kind: io::ErrorKind,
    /// The Windows error code, when Windows gave one.
    pub(crate) os_code: Option<i32>,
}

impl From<&io::Error> for WriteFailure {
    fn from(error: &io::Error) -> WriteFailure {
        WriteFailure {
            kind: error.kind(),
            os_code: error.raw_os_error(),
        }
    }
}

/// The rows of one chunk, from the position `start`, and what every page of
/// it said.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Chunk {
    pub(crate) start: u64,
    pub(crate) rows: Arc<[ResultItem]>,
    /// Every match of the search, not only the rows of the chunk.
    pub(crate) total: u64,
    /// A volume in scope is not complete, as a page says.
    pub(crate) volumes_incomplete: bool,
    /// Some sizes and dates in scope are unknown, as a page says.
    pub(crate) metadata_pending: bool,
    /// The writes of a volume in scope cover only part of the last hour, as
    /// a page says.
    pub(crate) writes_partial: bool,
    /// Every match's files and folders and their sizes; `None` from a
    /// service that does not send them.
    pub(crate) sums: Option<MatchSums>,
    /// The parts of the request that the service could not read, so it
    /// answered without them.
    pub(crate) skipped: Vec<String>,
    /// More rows of the chunk follow in another reply: these are its first
    /// page's, which the list shows while the rest arrives.
    pub(crate) rest_follows: bool,
    /// The result snapshot the request made, whose rows these are.
    pub(crate) made: Option<ResultSnapshotId>,
}

/// The failures the window shows differently (DESIGN.md: Daemon failures);
/// `app::work::requests` maps the client's error to them. A pipe that cannot be
/// opened or read shows as [`DaemonFailure::Lost`], because both mean the
/// pipe failed after the service was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DaemonFailure {
    NotRunning(NotRunning),
    /// The service runs but its pipe is not open yet.
    NotReady,
    /// The pipe's server is not the elevated gozler service.
    NotGozler,
    /// The service is older than the window.
    TooOld {
        programs: Programs,
    },
    /// The service refused the request; `detail` is its English text.
    Refused {
        detail: String,
    },
    /// The service cannot read `part` of the request, which only a newer
    /// service reads, such as a new kind of request or sort key; `part` is
    /// its path in the request.
    Unreadable {
        part: String,
    },
    Lost,
}

/// The program the service's configuration names and the gozlerd.exe
/// beside the window, which Settings > Index shows, and what Use local makes
/// of them (DESIGN.md: The Drives and service page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Programs {
    pub(crate) local: Local,
    /// `None` when the service's configuration or its program cannot be
    /// read.
    pub(crate) service: Option<ProgramFile>,
    pub(crate) beside: Beside,
}

impl Programs {
    /// While the files' check runs, or when neither file can be read.
    pub(crate) const UNKNOWN: Programs = Programs {
        local: Local::NotOffered,
        service: None,
        beside: Beside::Unknown,
    };
}

/// The gozlerd.exe beside the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Beside {
    /// There is none that can be read, or the check has not answered.
    Unknown,
    /// It holds the bytes of the service's program, so it is that build.
    SameAsService(PathBuf),
    Other(ProgramFile),
}

/// A gozlerd.exe file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProgramFile {
    pub(crate) path: PathBuf,
    /// As the program prints it for `--version`, such as `0.3.0`; `None`
    /// when it was not run or did not answer.
    pub(crate) version: Option<String>,
    /// Its last write time, as a FILETIME. It tells two builds apart, which
    /// the version does not, because `--version` prints the Cargo version
    /// alone.
    pub(crate) modified: i64,
}

/// What Use local finds in the gozlerd.exe beside the window (DESIGN.md:
/// Service fixes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Local {
    /// Nothing to offer: there is none, it is the service's own program, it
    /// does not serve the window's protocol, or its check has not ended.
    NotOffered,
    Offered(LocalService),
    /// Not the gozlerd.exe that the setup's build paired with this window,
    /// so Use local stays off.
    Mismatched,
}

/// A gozlerd.exe that serves this window's protocol and is a different build
/// from the service's, which Use local points the service at (DESIGN.md:
/// Service fixes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalService {
    pub(crate) program: PathBuf,
    /// Its version, as gozlerd's `protocol` command prints it.
    pub(crate) version: String,
    /// The version of the program the service runs, such as `0.3.0`, when
    /// it could be read.
    pub(crate) installed: Option<String>,
}

impl LocalService {
    /// The gozlerd.exe at `program`, from what its hidden `protocol`
    /// command printed: the oldest and newest protocol versions it serves,
    /// and its version. `None` when it does not serve this window's
    /// protocol, or printed something else.
    pub(crate) fn from_protocol(
        program: PathBuf,
        printed: &str,
        installed: Option<String>,
    ) -> Option<LocalService> {
        // The version may hold a space, before a local build's time.
        let mut words = printed.trim().splitn(3, ' ');
        let oldest: u16 = words.next()?.parse().ok()?;
        let newest: u16 = words.next()?.parse().ok()?;
        let version = words.next()?.to_owned();
        (oldest..=newest)
            .contains(&PROTO_VERSION)
            .then_some(LocalService {
                program,
                version,
                installed,
            })
    }
}

impl DaemonFailure {
    /// Whether the failure ends by itself, so the window asks for status
    /// until the service answers. An older service ends when the setup
    /// replaces it; a refused or unreadable request and a failed owner check
    /// fail the same way again, so a poll would send the same request each
    /// time.
    pub(crate) fn recovers(&self) -> bool {
        match self {
            DaemonFailure::NotRunning(_)
            | DaemonFailure::NotReady
            | DaemonFailure::TooOld { .. }
            | DaemonFailure::Lost => true,
            DaemonFailure::NotGozler
            | DaemonFailure::Refused { .. }
            | DaemonFailure::Unreadable { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Use local over a service that refuses the window again would stop
    /// searching for nothing, so only a gozlerd.exe whose range holds the
    /// window's protocol is offered.
    #[test]
    fn only_a_gozlerd_that_serves_the_window_is_local() {
        let local = |printed: &str| {
            LocalService::from_protocol(PathBuf::from("gozlerd.exe"), printed, None)
        };
        assert_eq!(
            local(&format!("1 {PROTO_VERSION} 0.5.0\r\n")),
            Some(LocalService {
                program: PathBuf::from("gozlerd.exe"),
                version: "0.5.0".into(),
                installed: None,
            })
        );
        assert_eq!(local(&format!("1 {} 0.4.0", PROTO_VERSION - 1)), None);
        assert_eq!(local(&format!("{} 99 0.9.0", PROTO_VERSION + 1)), None);
    }
}
