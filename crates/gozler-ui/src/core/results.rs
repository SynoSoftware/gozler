//! What the results list shows, and the chunk of rows asked for
//! (DESIGN.md: Rows on demand). The list keeps the shown rows
//! until the new search's first chunk arrives, so it does not empty on every
//! keystroke, and every chunk is asked for with the shown search, so it
//! names the rows the person sees even while the typed text has already
//! changed.

use super::fetch::{
    CachedRows, Chunk, ChunkAsk, DaemonFailure, FromSnapshot, Generation, Local, LocalService,
    Needs, Programs, SelectionAsk, ValuesAsk,
};
use super::selection::{CaptureKey, Sums, push_rows};
use super::work::{INLINE_ITEMS, Retirement};
use gozler_client::Repair;
use gozler_core::links::Links;
use gozler_core::proto::{ResultItem, ResultSnapshotId, Want, typed_parts};
use gozler_core::query::{MatchSums, MatchedParts, ParsedQuery, QueryError};
use gozler_core::search::Search;
use gozler_core::types::{SortKey, SortSpec};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) struct Mark {
    search: Option<MarkSearch>,
    folder: Option<String>,
    links: Arc<Links>,
}

struct MarkSearch {
    generation: Generation,
    query: Option<ParsedQuery>,
    scope: Option<String>,
}

pub(crate) struct Marked {
    pub(crate) search: Option<MarkedSearch>,
    pub(crate) links: u64,
    pub(crate) folder: Option<(String, String)>,
}

pub(crate) struct MarkedSearch {
    pub(crate) generation: Generation,
    scope: Option<String>,
    matched: Option<MatchedParts>,
}

impl Mark {
    pub(crate) fn folder(links: Arc<Links>, folder: String) -> Self {
        Self {
            search: None,
            folder: Some(folder),
            links,
        }
    }

    pub(crate) fn with_folder(mut self, folder: String) -> Self {
        self.folder = Some(folder);
        self
    }

    pub(crate) fn run(self) -> Marked {
        Marked {
            search: self.search.map(|search| MarkedSearch {
                generation: search.generation,
                scope: self.links.search_scope(search.scope.as_deref()),
                matched: search
                    .query
                    .and_then(|query| MatchedParts::with_links(&query, &self.links).ok()),
            }),
            links: self.links.fingerprint(),
            folder: self.folder.map(|folder| {
                let real = self.links.real_path(&folder);
                (folder, real)
            }),
        }
    }
}

/// The rows of one request. Every request scans every match before it
/// sorts, so a larger chunk costs the daemon little more and halves the
/// waits on a long scroll. The first chunk comes from the search, and every
/// other from the list's result snapshot (DESIGN.md: Rows on demand).
pub(crate) const CHUNK_ROWS: u64 = 16_384;

/// The most rows the cache keeps, in whole chunks, so memory stays the same
/// for any number of matches (DESIGN.md: Memory budget).
const CACHE_ROWS: u64 = 32_768;

/// What the list area shows. Rows and a message never show together.
// A list holds one, so boxing the large rows would save no memory.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum Shown {
    /// Before the first reply.
    Nothing,
    /// The rows of a search; none when nothing matches.
    Rows(ShownRows),
    Message(ListMessage),
}

/// Why the list shows a message instead of rows; each has its own text and
/// buttons (DESIGN.md: States).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ListMessage {
    Parse(QueryError),
    /// The Location folder does not exist, so the window does not search,
    /// as `gozler` refuses the same search (DESIGN.md: S8).
    MissingFolder(String),
    Failure(DaemonFailure),
    /// The search is empty, and Settings says to show nothing then (DESIGN.md:
    /// S6); a search panel shows it for every empty search.
    TypeToSearch,
    /// A search panel's folder, on the drive `root`, is on no indexed
    /// volume, so gozlerd cannot search it (DESIGN.md: Search in a panel).
    NotIndexed {
        root: String,
    },
}

/// The button a message offers for its fix (DESIGN.md: Daemon failures).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fix {
    Repair(Repair),
    /// Points the service at the gozlerd.exe beside the window.
    UseLocal(LocalService),
    /// Downloads the latest release's setup over a service older than the
    /// window. A newer release's status text runs it too.
    Update,
    /// Opens Services, where the person sees why the service is not
    /// running when Windows did not tell gozler.
    OpenServices,
}

/// A button below the list's message (DESIGN.md: S5, S8, S9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListButton {
    Fix(Fix),
    ClearFilters,
    SearchEverywhere,
    ChooseFolder,
}

impl ListButton {
    /// The button's catalogue key; Clear filters and Choose folder… are
    /// the filter pane's buttons, with their captions.
    pub(crate) fn label(&self) -> &'static str {
        match self {
            ListButton::Fix(fix) => fix.label(),
            ListButton::ClearFilters => "command.clear_filters",
            ListButton::SearchEverywhere => "list.search_everywhere",
            ListButton::ChooseFolder => "filter.choose_folder",
        }
    }

    /// Whether the button runs its fix as administrator
    /// ([`Fix::needs_administrator`]).
    pub(crate) fn needs_administrator(&self) -> bool {
        matches!(self, ListButton::Fix(fix) if fix.needs_administrator())
    }
}

impl ListMessage {
    /// The message's fixes, in the order their buttons show.
    pub(crate) fn fixes(&self, programs: &Programs) -> Vec<Fix> {
        match self {
            ListMessage::Parse(_)
            | ListMessage::MissingFolder(_)
            | ListMessage::TypeToSearch
            | ListMessage::NotIndexed { .. } => Vec::new(),
            ListMessage::Failure(failure) => {
                [Fix::use_local(Some(failure), programs), Fix::of(failure)]
                    .into_iter()
                    .flatten()
                    .collect()
            }
        }
    }
}

impl Fix {
    /// The fix of `failure`, if the window has one.
    pub(crate) fn of(failure: &DaemonFailure) -> Option<Fix> {
        match failure {
            DaemonFailure::NotRunning(why) => {
                Some(why.repair().map_or(Fix::OpenServices, Fix::Repair))
            }
            DaemonFailure::TooOld => Some(Fix::Update),
            // The owner check is a security check, whose fix is not the
            // window's; the others end by themselves or by a new search.
            DaemonFailure::NotReady
            | DaemonFailure::NotGozler
            | DaemonFailure::Refused { .. }
            | DaemonFailure::Unreadable { .. }
            | DaemonFailure::Lost => None,
        }
    }

    /// The Use local fix, which shows before the other fix of `failure`: for
    /// a service that is older than the window, or that has no failure, with
    /// a gozlerd.exe beside the window that serves the window's protocol.
    pub(crate) fn use_local(failure: Option<&DaemonFailure>, programs: &Programs) -> Option<Fix> {
        match (failure, &programs.local) {
            (None | Some(DaemonFailure::TooOld), Local::Offered(local)) => {
                Some(Fix::UseLocal(local.clone()))
            }
            _ => None,
        }
    }

    /// Whether the fix runs commands as administrator, so its button shows
    /// the administrator shield, as Windows' buttons that ask for
    /// permission do. The setup asks for permission itself.
    pub(crate) fn needs_administrator(&self) -> bool {
        match self {
            Fix::Repair(repair) => repair.commands().is_some(),
            Fix::UseLocal(_) => true,
            Fix::Update | Fix::OpenServices => false,
        }
    }

    /// The catalogue key of Update's caption while GitHub's latest release
    /// is older than the window.
    pub(crate) const DOWNGRADE_LABEL: &'static str = "fix.downgrade";

    /// The fix buttons that show together, each as its catalogue key and
    /// whether it shows the administrator shield: Use local beside each
    /// other fix. Settings > Service shows Use local, disabled when it has
    /// nothing to offer, beside every fix, and the list's message shows
    /// each fix alone or beside Use local, so each group's access keys
    /// differ, and the buttons are as wide as the widest of them from the
    /// start.
    pub(crate) fn label_groups() -> Vec<Vec<(&'static str, bool)>> {
        let label = |fix: &Fix| (fix.label(), fix.needs_administrator());
        let use_local = label(&Fix::UseLocal(LocalService {
            program: PathBuf::new(),
            version: String::new(),
            installed: None,
        }));
        [
            Fix::Repair(Repair::StartService),
            Fix::Repair(Repair::TurnOnService),
            Fix::Repair(Repair::InstallService {
                folder: PathBuf::new(),
            }),
            Fix::Repair(Repair::Download),
            Fix::OpenServices,
            Fix::Update,
        ]
        .iter()
        .map(label)
        .chain([(Fix::DOWNGRADE_LABEL, false)])
        .map(|fix| vec![use_local, fix])
        .collect()
    }

    /// The button's catalogue key.
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Fix::Repair(repair) => match repair {
                Repair::StartService => "fix.start_service",
                Repair::TurnOnService => "fix.turn_on_service",
                Repair::InstallService { .. } => "fix.install_service",
                Repair::Download => "fix.download",
            },
            Fix::UseLocal(_) => "fix.use_local",
            Fix::Update => "fix.update",
            Fix::OpenServices => "fix.open_services",
        }
    }
}

/// Whether the shown search's replies left matches out, and why, as the
/// first status that could tell said (`Model::explain_incomplete`;
/// DESIGN.md: Status bar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Incomplete {
    /// No reply said that it left matches out.
    #[default]
    No,
    /// A reply said so, and no status has told why yet.
    Unexplained,
    /// The status named a volume in scope that was not ready, which the
    /// status bar shows.
    NotReady,
    /// A status that arrived after the reply named every volume in scope
    /// ready: the search stopped at its time limit, or a volume's index
    /// changed during it.
    Stopped,
}

impl Incomplete {
    /// After a reply that says whether it left matches out; a cause already
    /// found stays.
    fn after(self, volumes_incomplete: bool) -> Incomplete {
        match self {
            Incomplete::No if volumes_incomplete => Incomplete::Unexplained,
            kept => kept,
        }
    }
}

pub(crate) struct ShownRows {
    generation: Generation,
    /// The ask of the first chunk; a later chunk changes its start.
    ask: ChunkAsk,
    total: u64,
    /// As the latest chunk says, with `total`.
    sums: Option<MatchSums>,
    /// The parts of the search that the service could not read, from every
    /// reply of it, as the person typed them, such as `child:readme`. A read
    /// of its result snapshot names none, because the
    /// request that made the snapshot named them.
    skipped: Vec<String>,
    /// The writes of a volume searched cover only part of the last hour, as
    /// a reply of the search said.
    writes_partial: bool,
    incomplete: Incomplete,
    chunks: Vec<CachedChunk>,
    /// Only Search compiles bold ranges. `None` until its worker answers,
    /// and when terms do not compile, which the daemon refuses before rows.
    matched: Option<MatchedParts>,
    coverage_scope: Option<(u64, Option<String>)>,
    /// The order of use, for dropping the chunk used least recently.
    clock: u64,
    /// The result snapshot the rows are read from, from when a request made
    /// it until a refresh's request replaces it.
    snapshot: Option<ResultSnapshotId>,
    /// A values read said that the files that match the search changed
    /// since the result snapshot was made, so the next live refresh asks for
    /// the first chunk of the search as it is now ([`Results::start_refresh`]).
    outdated: bool,
}

struct CachedChunk {
    start: u64,
    rows: Arc<[ResultItem]>,
    used: u64,
    /// The chunk was asked for again after it came back short, so it is not
    /// asked for a third time: a reply can stay short, as when a row has no
    /// full path, and the window asks for the visible rows after each reply.
    asked_again: bool,
    /// Only its first page has arrived. The rest replaces it, unless the
    /// request was replaced, and then it is asked for as a short chunk is.
    first_page: bool,
}

/// The request whose reply the results wait for; a reply of another
/// generation is stale.
#[derive(Debug)]
enum InFlight {
    /// A new search, whose first chunk's ask its rows will be shown with,
    /// and whether it has run long enough to be named
    /// ([`Results::search_named`]).
    Search(Generation, ChunkAsk, bool),
    /// The shown search run again for a live refresh ([`Results::start_refresh`]).
    Refresh(Generation, ChunkAsk, Held),
    /// The rows on screen read again for their values, from the cached
    /// chunks that the request copies ([`Results::start_values`]), and the
    /// rows it reads.
    Values(Generation, Vec<CachedRows>, Range<u64>),
    /// The chunk that starts at the position.
    Chunk(Generation, u64),
}

/// The list's place when a live refresh started: its new rows show only
/// with the selection and the focus on the same files, and only while the
/// person has changed neither (DESIGN.md: Results list).
#[derive(Debug)]
pub(crate) struct Held {
    /// The native selection's key, which a person's change moves on.
    pub(crate) key: CaptureKey,
    /// The rows the list selects, which the person has not changed while
    /// the key holds.
    pub(crate) positions: Arc<Vec<Range<u64>>>,
    pub(crate) focused: Option<u64>,
    focused_path: Option<String>,
    /// The selected files; none when the focused row alone is the
    /// selection, which selects no row.
    selected: Arc<[ResultItem]>,
}

impl Held {
    pub(crate) fn new(
        key: CaptureKey,
        positions: Arc<Vec<Range<u64>>>,
        focused: Option<(u64, String)>,
        selected: Arc<[ResultItem]>,
    ) -> Held {
        let (focused, focused_path) = focused.unzip();
        Held {
            key,
            positions,
            focused,
            focused_path,
            selected,
        }
    }
}

/// A refresh's whole first chunk, held until [`Remap`] finds the place on it.
#[derive(Debug)]
struct Refreshed {
    generation: Generation,
    ask: ChunkAsk,
    chunk: Chunk,
}

/// Finds the held selection and focus among a refresh's rows, by path, on a
/// work thread, because the chunk holds up to [`CHUNK_ROWS`] rows.
#[derive(Debug)]
pub(crate) struct Remap {
    generation: Generation,
    rows: Arc<[ResultItem]>,
    held: Held,
}

/// Where the held files are among the refresh's rows. A file that left the
/// first chunk leaves the selection; a focused file that left it leaves the
/// focus on the same row, or on the last.
#[derive(Debug)]
pub(crate) struct Remapped {
    generation: Generation,
    pub(crate) held: Held,
    pub(crate) focused: Option<u64>,
    pub(crate) selected: Arc<Vec<Range<u64>>>,
    /// The selected files, in row order, as the refresh's rows have them.
    pub(crate) files: Arc<[ResultItem]>,
    pub(crate) sums: Sums,
}

impl Remap {
    pub(crate) fn items(&self) -> usize {
        self.rows.len().saturating_add(self.held.selected.len())
    }

    pub(crate) fn run(self) -> Remapped {
        let selected: std::collections::HashSet<&str> = (self.held.selected.iter())
            .map(|file| file.path.as_str())
            .collect();
        let mut positions = Vec::new();
        let mut files = Vec::new();
        let mut focused = None;
        for (at, row) in (0u64..).zip(self.rows.iter()) {
            if selected.contains(row.path.as_str()) {
                push_rows(&mut positions, at..at + 1);
                files.push(row.clone());
            }
            if self.held.focused_path.as_deref() == Some(row.path.as_str()) {
                focused = Some(at);
            }
        }
        let last = (self.rows.len() as u64).checked_sub(1);
        let focused = focused.or_else(|| Some(self.held.focused?.min(last?)));
        Remapped {
            generation: self.generation,
            held: self.held,
            focused,
            selected: Arc::new(positions),
            sums: Sums::of(&files),
            files: files.into(),
        }
    }
}

/// How a live refresh reads a list's rows on screen ([`Results::refresh_kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefreshKind {
    /// Their values again, from the list's result snapshot, in place.
    Values,
    /// The first chunk of the search as it is now, which holds the list's
    /// place ([`Remap`]).
    Search,
}

/// What accepting a chunk changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowsChange {
    Stale,
    /// A new search's first rows replace the old ones; `count` is the
    /// list's new row count.
    NewSearch {
        count: u64,
    },
    /// A live refresh's rows arrived; they show once [`Remap`] has run.
    Refreshed,
    /// Rows of the shown search arrived; the count changed when the total
    /// did.
    Rows {
        rows: Range<u64>,
        count: u64,
    },
}

#[derive(Debug)]
pub(crate) struct Results {
    shown: Shown,
    in_flight: Option<InFlight>,
    /// The latest result snapshot the list made, which the next one it
    /// makes replaces, so the service drops it at once.
    last_snapshot: Option<ResultSnapshotId>,
    refreshed: Option<Refreshed>,
    retired: Retirement,
}

/// Forgets a refresh's rows that wait for their place, retiring them. The
/// result snapshot the refresh made is already the list's last one
/// ([`Results::accept`]).
fn retire_refresh(refreshed: &mut Option<Refreshed>, retired: &mut Retirement) {
    if let Some(refreshed) = refreshed.take() {
        let items = refreshed.chunk.rows.len();
        retired.push(refreshed, items);
    }
}

impl Results {
    pub(crate) fn new() -> Results {
        Results {
            shown: Shown::Nothing,
            in_flight: None,
            last_snapshot: None,
            refreshed: None,
            retired: Retirement::default(),
        }
    }

    pub(crate) fn take_retired(&mut self) -> Retirement {
        std::mem::take(&mut self.retired)
    }

    pub(crate) fn items(&self) -> usize {
        match &self.shown {
            Shown::Rows(rows) => rows
                .chunks
                .iter()
                .map(|chunk| chunk.rows.len())
                .sum::<usize>()
                .saturating_add(if rows.matched.is_some() {
                    INLINE_ITEMS + 1
                } else {
                    0
                }),
            Shown::Nothing | Shown::Message(_) => 0,
        }
    }

    /// Shows `shown`, which a refresh's rows held for the shown rows no
    /// longer replace.
    fn set_shown(&mut self, shown: Shown) {
        let items = self.items();
        let previous = std::mem::replace(&mut self.shown, shown);
        self.retired.push(previous, items);
        self.drop_refresh();
    }

    pub(crate) fn clear(&mut self) {
        self.set_shown(Shown::Nothing);
        self.in_flight = None;
        self.last_snapshot = None;
    }

    pub(crate) fn shown(&self) -> &Shown {
        &self.shown
    }

    pub(crate) fn generation(&self) -> Option<Generation> {
        match &self.shown {
            Shown::Rows(rows) => Some(rows.generation),
            Shown::Nothing | Shown::Message(_) => None,
        }
    }

    pub(crate) fn cached(&self) -> Vec<CachedRows> {
        match &self.shown {
            Shown::Rows(rows) => rows
                .chunks
                .iter()
                .map(|chunk| CachedRows {
                    range: chunk.start..chunk.start + chunk.rows.len() as u64,
                    rows: Arc::clone(&chunk.rows),
                })
                .collect(),
            Shown::Nothing | Shown::Message(_) => Vec::new(),
        }
    }

    /// Whether a search has started, so Refresh has one to run again.
    pub(crate) fn has_searched(&self) -> bool {
        !matches!(self.shown, Shown::Nothing) || self.in_flight.is_some()
    }

    /// Whether a new search waits for its first rows.
    pub(crate) fn searching(&self) -> bool {
        matches!(self.in_flight, Some(InFlight::Search(..)))
    }

    /// Whether the status bar names the search in flight as running, which
    /// it does only after [`Self::name_search`], so a search that answers
    /// at once changes the counts once (DESIGN.md: Searching).
    pub(crate) fn search_named(&self) -> bool {
        matches!(self.in_flight, Some(InFlight::Search(_, _, true)))
    }

    /// Names the search in flight, which has run long enough; returns
    /// whether one was in flight and not yet named.
    pub(crate) fn name_search(&mut self) -> bool {
        match &mut self.in_flight {
            Some(InFlight::Search(_, _, named)) if !*named => {
                *named = true;
                true
            }
            _ => false,
        }
    }

    /// Every match of the shown search, which are the rows the list has.
    pub(crate) fn total(&self) -> u64 {
        match &self.shown {
            Shown::Rows(rows) => rows.total,
            Shown::Nothing | Shown::Message(_) => 0,
        }
    }

    /// Every match's files and folders and their sizes, when the service
    /// sent them.
    pub(crate) fn sums(&self) -> Option<MatchSums> {
        match &self.shown {
            Shown::Rows(rows) => rows.sums,
            Shown::Nothing | Shown::Message(_) => None,
        }
    }

    /// The parts of the shown search that the service could not read.
    pub(crate) fn skipped(&self) -> &[String] {
        match &self.shown {
            Shown::Rows(rows) => &rows.skipped,
            Shown::Nothing | Shown::Message(_) => &[],
        }
    }

    /// Whether the writes of a volume the shown search read cover only part
    /// of the last hour.
    pub(crate) fn writes_partial(&self) -> bool {
        match &self.shown {
            Shown::Rows(rows) => rows.writes_partial,
            Shown::Nothing | Shown::Message(_) => false,
        }
    }

    pub(crate) fn incomplete(&self) -> Incomplete {
        match &self.shown {
            Shown::Rows(rows) => rows.incomplete,
            Shown::Nothing | Shown::Message(_) => Incomplete::No,
        }
    }

    /// Settles why the shown rows left matches out, once a status names the
    /// volumes in scope: `stopped` when it names none that is not ready.
    pub(crate) fn explain_incomplete(&mut self, stopped: bool) {
        if let Shown::Rows(rows) = &mut self.shown
            && rows.incomplete == Incomplete::Unexplained
        {
            rows.incomplete = if stopped {
                Incomplete::Stopped
            } else {
                Incomplete::NotReady
            };
        }
    }

    /// The row at `index`, or `None` while its chunk has not arrived.
    pub(crate) fn row(&self, index: u64) -> Option<&ResultItem> {
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        let chunk = shown
            .chunks
            .iter()
            .find(|c| (c.start..c.start + c.rows.len() as u64).contains(&index))?;
        chunk.rows.get(usize::try_from(index - chunk.start).ok()?)
    }

    /// The byte ranges of the row's full path that the shown search's text
    /// terms matched.
    pub(crate) fn matched_parts(&self, row: &ResultItem) -> Vec<Range<usize>> {
        match &self.shown {
            Shown::Rows(ShownRows {
                matched: Some(matched),
                ..
            }) => matched.ranges(&row.path),
            _ => Vec::new(),
        }
    }

    /// The shown search, for the index state its scope decides.
    pub(crate) fn shown_search(&self) -> Option<&Search> {
        self.shown_ask().map(|ask| &ask.search)
    }

    /// The shown search and its sort, which every request about the shown
    /// rows starts from.
    pub(crate) fn shown_ask(&self) -> Option<&ChunkAsk> {
        match &self.shown {
            Shown::Rows(rows) => Some(&rows.ask),
            Shown::Nothing | Shown::Message(_) => None,
        }
    }

    /// The request for the rows at `positions`, from the first to the last,
    /// widened to the cached chunks that it overlaps, so the reply replaces
    /// them whole (DESIGN.md: The selection). `None` while no rows are shown,
    /// or while the request would make a result snapshot and a live refresh
    /// still makes one ([`Self::snapshot_pending`]). A request that makes
    /// one drops a refresh's rows that wait for their place, because they
    /// would read the result snapshot it replaces.
    pub(crate) fn selection_ask(
        &mut self,
        positions: Arc<Vec<Range<u64>>>,
    ) -> Option<SelectionAsk> {
        let pending = self.snapshot_pending();
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        let mut start = positions.first()?.start;
        let mut end = positions.last()?.end;
        // The rest of a first page's chunk replaces it, so the selection's
        // rows would not stay there.
        let overlapped: Vec<Range<u64>> = shown
            .chunks
            .iter()
            .filter(|c| !c.first_page)
            .map(|c| c.start..c.start + c.rows.len() as u64)
            .filter(|chunk| chunk.start < end && start < chunk.end)
            .collect();
        for chunk in &overlapped {
            start = start.min(chunk.start);
            end = end.max(chunk.end);
        }
        let mut cached = overlapped;
        cached.sort_by_key(|chunk| chunk.start);
        let snapshot = shown.source_of(self.last_snapshot, end);
        let makes = matches!(snapshot, FromSnapshot::Make { .. });
        if makes && pending {
            return None;
        }
        let ask = SelectionAsk {
            span: ChunkAsk {
                start,
                len: end - start,
                snapshot,
                ..shown.ask.clone()
            },
            positions,
            cached,
        };
        if makes && let Some(generation) = self.refreshed.as_ref().map(|r| r.generation) {
            self.end_refresh(Some(generation));
        }
        Some(ask)
    }

    /// Shows the chunks `cached` that a selection reply read again with its
    /// files, from the result snapshot `made` when the request made one, and
    /// returns the positions to draw again: every row when the list now
    /// reads from a new result snapshot ([`Self::adopt_snapshot`]).
    pub(crate) fn accept_reading(
        &mut self,
        made: Option<ResultSnapshotId>,
        cached: Vec<CachedRows>,
    ) -> Range<u64> {
        let adopted = made.is_some_and(|id| self.adopt_snapshot(id, &cached));
        let replaced = self.replace_cached(cached);
        if adopted { 0..self.total() } else { replaced }
    }

    /// Gives each chunk of `cached` that the cache still holds the rows of
    /// `rows` inside it, which a reply read at one moment, and returns the
    /// positions it replaced. `cached` and `rows` are in position order.
    fn replace_cached(&mut self, cached: Vec<CachedRows>) -> Range<u64> {
        let Shown::Rows(shown) = &mut self.shown else {
            let items = cached.iter().map(|chunk| chunk.rows.len()).sum();
            self.retired.push(cached, items);
            return 0..0;
        };
        let mut replaced: Option<Range<u64>> = None;
        for CachedRows { range, rows } in cached {
            let Some(chunk) = shown.chunks.iter_mut().find(|c| c.start == range.start) else {
                let items = rows.len();
                self.retired.push(rows, items);
                continue;
            };
            let old = std::mem::replace(&mut chunk.rows, rows);
            let items = old.len();
            self.retired.push(old, items);
            let all = replaced.get_or_insert(range.clone());
            *all = all.start.min(range.start)..all.end.max(range.end);
        }
        replaced.unwrap_or(0..0)
    }

    /// A new search in the order `sort`, whose first chunk `generation`
    /// asks for with the returned ask; the shown rows stay until it arrives.
    /// When only the sort changed and the list reads a result snapshot, the
    /// ask sorts that one again instead of searching, so the rows are of
    /// the search's moment until `F5` (DESIGN.md: Result snapshots). `needs`
    /// says which optional values the rows carry ([`ChunkAsk::needs`]).
    pub(crate) fn start_search(
        &mut self,
        generation: Generation,
        search: Search,
        sort: SortSpec,
        needs: Needs,
    ) -> ChunkAsk {
        let snapshot = match &self.shown {
            Shown::Rows(shown) if shown.ask.search == search && shown.ask.sort != sort => {
                shown.snapshot.map_or(FromSnapshot::No, FromSnapshot::Sort)
            }
            _ => FromSnapshot::No,
        };
        let ask = ChunkAsk {
            search,
            sort,
            start: 0,
            len: CHUNK_ROWS,
            snapshot,
            needs,
        };
        self.in_flight = Some(InFlight::Search(generation, ask.clone(), false));
        self.drop_refresh();
        ask
    }

    /// How a live refresh reads the rows on screen (DESIGN.md: Results
    /// list): `None` while the list shows no search; the values of the rows
    /// alone, from the list's result snapshot, while it has one and the
    /// files that match the search are the snapshot's; otherwise the search
    /// again. A sort by Writes or Written always searches again (**Owner
    /// decision**), because the order is what that sort shows: a new writer
    /// rises only in a new search.
    pub(crate) fn refresh_kind(&self) -> Option<RefreshKind> {
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        let writes = matches!(shown.ask.sort.key, SortKey::Writes | SortKey::Written);
        Some(match shown.snapshot {
            Some(_) if !writes && !shown.outdated => RefreshKind::Values,
            _ => RefreshKind::Search,
        })
    }

    /// Runs the shown search again for its first chunk as it is now, which
    /// `generation` asks for with the returned ask, while the shown rows
    /// stay. A sort by Writes or Written asks for the first chunk alone,
    /// which the service selects without sorting every match, because it
    /// searches again at each refresh; any other sort makes the result
    /// snapshot whose rows the next refreshes read ([`Results::start_values`]),
    /// by updating the list's one with the files changed since, so a broad
    /// search is not run again for each new file. `None` while another
    /// request is in flight, whose rows or search are the person's, or the
    /// list shows no rows.
    pub(crate) fn start_refresh(&mut self, generation: Generation, held: Held) -> Option<ChunkAsk> {
        let Shown::Rows(shown) = &mut self.shown else {
            return None;
        };
        if self.in_flight.is_some() || self.refreshed.is_some() {
            return None;
        }
        let snapshot = match (shown.ask.sort.key, shown.snapshot) {
            (SortKey::Writes | SortKey::Written, _) => FromSnapshot::No,
            // The service drops the list's result snapshot once it keeps the
            // updated one, which may be before the reply arrives, so no
            // request reads it from now on.
            (_, Some(id)) if self.last_snapshot == Some(id) => {
                shown.snapshot = None;
                FromSnapshot::Update(id)
            }
            // While the list reads none, as before its first one or after a
            // refresh whose rows did not show; the new one replaces the last
            // one the list made, so the service does not keep that one.
            _ => FromSnapshot::Make {
                replaces: self.last_snapshot,
            },
        };
        let ask = ChunkAsk {
            start: 0,
            len: CHUNK_ROWS,
            snapshot,
            ..shown.ask.clone()
        };
        self.in_flight = Some(InFlight::Refresh(generation, ask.clone(), held));
        Some(ask)
    }

    /// Reads the values of the rows `visible` again from the list's result
    /// snapshot, which `generation` asks for with the returned ask; the
    /// order and the rows stay. Only the rows of cached chunks are read,
    /// because a row the cache lacks is asked for as scrolling asks. The
    /// read also asks whether the files that match the search changed,
    /// until a read says they did; with no row on screen cached, as in an
    /// empty list, it asks only that. `None` while another request is in
    /// flight, the list has no result snapshot, or the read would ask for
    /// nothing.
    pub(crate) fn start_values(
        &mut self,
        generation: Generation,
        visible: Range<u64>,
    ) -> Option<ValuesAsk> {
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        let id = shown.snapshot?;
        if self.in_flight.is_some() || self.refreshed.is_some() {
            return None;
        }
        let visible = visible.start..visible.end.min(shown.total);
        let mut cached: Vec<CachedRows> = (shown.chunks.iter())
            .filter(|chunk| !chunk.first_page)
            .map(|chunk| CachedRows {
                range: chunk.start..chunk.start + chunk.rows.len() as u64,
                rows: Arc::clone(&chunk.rows),
            })
            .filter(|chunk| chunk.range.start < visible.end && visible.start < chunk.range.end)
            .collect();
        cached.sort_by_key(|chunk| chunk.range.start);
        let (start, end) = match (cached.first(), cached.last()) {
            (Some(first), Some(last)) => (
                visible.start.max(first.range.start),
                visible.end.min(last.range.end),
            ),
            _ => (visible.start, visible.start),
        };
        if shown.outdated && start == end {
            return None;
        }
        let ask = ValuesAsk {
            rows: ChunkAsk {
                start,
                len: end - start,
                snapshot: FromSnapshot::Read(id),
                ..shown.ask.clone()
            },
            cached,
            check_matches: !shown.outdated,
        };
        self.in_flight = Some(InFlight::Values(generation, ask.cached.clone(), start..end));
        Some(ask)
    }

    /// Gives each cached chunk that a values read copied its copy with the
    /// rows read again, and returns the positions it replaced and the rows
    /// it read; `None` when the list no longer waits for `generation`, or
    /// the read replaced no row. A chunk that scrolling or a selection reply
    /// replaced meanwhile keeps its newer rows. When `matches_changed`, the
    /// next live refresh asks for the search as it is now
    /// ([`Self::refresh_kind`]).
    pub(crate) fn accept_values(
        &mut self,
        generation: Generation,
        copies: Vec<CachedRows>,
        matches_changed: bool,
    ) -> Option<(Range<u64>, Range<u64>)> {
        let Some(InFlight::Values(_, bases, read)) = self
            .in_flight
            .take_if(|in_flight| matches!(in_flight, InFlight::Values(g, ..) if *g == generation))
        else {
            let items = copies.iter().map(|chunk| chunk.rows.len()).sum();
            self.retired.push(copies, items);
            return None;
        };
        if let Shown::Rows(shown) = &mut self.shown {
            shown.outdated |= matches_changed;
        }
        let (current, stale): (Vec<CachedRows>, Vec<CachedRows>) =
            copies.into_iter().partition(|copy| {
                let Shown::Rows(shown) = &self.shown else {
                    return false;
                };
                let base = bases.iter().find(|base| base.range == copy.range);
                shown.chunks.iter().any(|chunk| {
                    chunk.start == copy.range.start
                        && base.is_some_and(|base| Arc::ptr_eq(&chunk.rows, &base.rows))
                })
            });
        let items = (stale.iter().chain(&bases))
            .map(|chunk| chunk.rows.len())
            .sum();
        self.retired.push((stale, bases), items);
        let replaced = self.replace_cached(current);
        (!replaced.is_empty()).then_some((replaced, read))
    }

    /// The pass that finds the held place among the refresh's rows, once
    /// they have all arrived.
    pub(crate) fn take_remap(&mut self) -> Option<Remap> {
        let refreshed = self.refreshed.as_ref()?;
        match self.in_flight.take() {
            Some(InFlight::Refresh(generation, _, held)) if generation == refreshed.generation => {
                Some(Remap {
                    generation,
                    rows: Arc::clone(&refreshed.chunk.rows),
                    held,
                })
            }
            other => {
                self.in_flight = other;
                None
            }
        }
    }

    /// Shows the refresh's rows in place of the shown ones, which `answer`
    /// found the held place on. The search's bold parts carry over, because
    /// the search is the same. Returns the new count; `None` when a newer
    /// search or refresh replaced it.
    pub(crate) fn install_refresh(&mut self, answer: &Remapped) -> Option<u64> {
        let refreshed = self.refreshed.take()?;
        let Shown::Rows(old) = &mut self.shown else {
            let items = refreshed.chunk.rows.len();
            self.retired.push(refreshed, items);
            return None;
        };
        if refreshed.generation != answer.generation {
            let items = refreshed.chunk.rows.len();
            self.retired.push(refreshed, items);
            return None;
        }
        let Refreshed {
            generation,
            ask,
            chunk,
        } = refreshed;
        let mut shown = ShownRows {
            generation,
            ask,
            total: chunk.total,
            sums: chunk.sums,
            skipped: Vec::new(),
            writes_partial: chunk.writes_partial,
            incomplete: Incomplete::No.after(chunk.volumes_incomplete),
            chunks: Vec::new(),
            matched: old.matched.take(),
            coverage_scope: old.coverage_scope.take(),
            clock: 0,
            snapshot: chunk.made,
            outdated: false,
        };
        shown.add_skipped(chunk.skipped);
        shown.insert(chunk.start, chunk.rows, false, &mut self.retired);
        self.set_shown(Shown::Rows(shown));
        Some(self.total())
    }

    /// Forgets a refresh's rows that wait for their place.
    pub(crate) fn drop_refresh(&mut self) {
        retire_refresh(&mut self.refreshed, &mut self.retired);
    }

    /// Takes the result snapshot `made` of a refresh whose reply came too
    /// late to be read as the one the next snapshot replaces, as a reply in
    /// time is ([`Self::accept`]). A list that reads a snapshot of its own
    /// keeps that one as the one to replace.
    pub(crate) fn keep_made(&mut self, made: Option<ResultSnapshotId>) {
        let reads_own = matches!(&self.shown, Shown::Rows(shown) if shown.snapshot.is_some());
        if made.is_some() && !reads_own {
            self.last_snapshot = made;
        }
    }

    /// Ends the live refresh `generation`, or any for `None`: its request
    /// failed or ran too long, or rows the person scrolled to or selected
    /// win over its rows.
    pub(crate) fn end_refresh(&mut self, generation: Option<Generation>) {
        let ends = |refresh: Generation| generation.is_none_or(|ended| ended == refresh);
        if matches!(
            &self.in_flight,
            Some(InFlight::Refresh(g, ..) | InFlight::Values(g, ..)) if ends(*g)
        ) {
            self.in_flight = None;
        }
        if self.refreshed.as_ref().is_some_and(|r| ends(r.generation)) {
            self.drop_refresh();
        }
    }

    /// Replaces whatever the list shows with `message`, and drops the
    /// request in flight, whose reply would show rows again.
    pub(crate) fn show_message(&mut self, message: ListMessage) {
        self.set_shown(Shown::Message(message));
        self.in_flight = None;
    }

    /// Whether `generation` is the request the results wait for.
    pub(crate) fn awaits(&self, generation: Generation) -> bool {
        matches!(
            &self.in_flight,
            Some(
                InFlight::Search(g, ..)
                    | InFlight::Refresh(g, ..)
                    | InFlight::Values(g, ..)
                    | InFlight::Chunk(g, _)
            ) if *g == generation
        )
    }

    /// Whether a live refresh that makes the list's next result snapshot
    /// still waits for its reply. No other request may make one meanwhile:
    /// the list would lose one of the two, which the service then keeps
    /// with nobody to read it.
    fn snapshot_pending(&self) -> bool {
        let makes = matches!(
            &self.in_flight,
            Some(InFlight::Refresh(_, ask, _)) if ask.snapshot != FromSnapshot::No
        );
        makes && self.refreshed.is_none()
    }

    pub(crate) fn cancel(&mut self) {
        self.in_flight = None;
    }

    /// The ask for the first chunk that the rows `visible` need and the
    /// cache lacks, which `generation` then asks for, and marks the cached
    /// chunks they show as used. One chunk is in flight at a time, so fast
    /// scrolling never queues a request for every chunk it passes: `None`
    /// while a search is, while a live refresh makes the list's next result
    /// snapshot ([`Self::snapshot_pending`]), or while the chunk in flight
    /// is still in view. A chunk that left the view is replaced, so a
    /// scrollbar jump never waits for the rows it jumped away from, unless
    /// its request makes the list's result snapshot: a replacement would
    /// sort every match again, so a drag of the thumb would start one sort
    /// for each step, and the rows where it stopped would wait for all of
    /// them.
    pub(crate) fn next_chunk(
        &mut self,
        visible: Range<u64>,
        generation: Generation,
    ) -> Option<ChunkAsk> {
        let count = self.total();
        let visible = visible.start..visible.end.min(count);
        let pending = self.snapshot_pending();
        // A refresh's rows are only the first chunk, so showing them would
        // empty the rows the person scrolled to past it. A values read keeps
        // every row's place, so it goes on, and so does a refresh that makes
        // the list's next result snapshot, which every chunk waits for: the
        // list asks for its rows again when the refresh answers, which ends
        // its rows here.
        if visible.end > CHUNK_ROWS
            && !pending
            && !matches!(self.in_flight, Some(InFlight::Values(..)))
        {
            self.end_refresh(None);
        }
        let Shown::Rows(shown) = &mut self.shown else {
            return None;
        };
        shown.clock += 1;
        let mut missing = None;
        let mut start = visible.start - visible.start % CHUNK_ROWS;
        while start < visible.end {
            let shown_end = visible.end.min(start + CHUNK_ROWS);
            match shown.chunks.iter_mut().find(|c| c.start == start) {
                // A chunk that came back short, or that a selection reply
                // shortened, lacks rows the count still holds, so a visible
                // position past its rows asks for it again, once.
                Some(chunk)
                    if chunk.asked_again || chunk.start + chunk.rows.len() as u64 >= shown_end =>
                {
                    chunk.used = shown.clock;
                }
                _ => {
                    missing.get_or_insert(start);
                }
            }
            start += CHUNK_ROWS;
        }
        let start = missing?;
        // Rows the person scrolls to win over a live refresh, whose rows
        // would replace the cache and the chunk with it. The fields are
        // named apart, because `shown` still borrows the list's rows.
        retire_refresh(&mut self.refreshed, &mut self.retired);
        match self.in_flight {
            Some(InFlight::Search(..)) => return None,
            Some(InFlight::Refresh(..)) if pending => return None,
            Some(InFlight::Chunk(_, asked))
                if asked < visible.end && visible.start < asked + CHUNK_ROWS =>
            {
                return None;
            }
            Some(InFlight::Chunk(_, asked))
                if matches!(
                    shown.source_of(self.last_snapshot, asked + CHUNK_ROWS),
                    FromSnapshot::Make { .. }
                ) =>
            {
                return None;
            }
            Some(InFlight::Chunk(..) | InFlight::Refresh(..) | InFlight::Values(..)) | None => {}
        }
        self.in_flight = Some(InFlight::Chunk(generation, start));
        Some(ChunkAsk {
            start,
            len: CHUNK_ROWS,
            snapshot: shown.source_of(self.last_snapshot, start + CHUNK_ROWS),
            ..shown.ask.clone()
        })
    }

    /// Reads the shown rows from the result snapshot `id` from now on, which
    /// a request made. The chunks cached before are dropped, because they
    /// are from an earlier moment than the result snapshot's rows (window
    /// rule 10), except those that `read_again` holds, whose rows the caller
    /// then replaces with it. Returns whether it was new to the list.
    pub(crate) fn adopt_snapshot(
        &mut self,
        id: ResultSnapshotId,
        read_again: &[CachedRows],
    ) -> bool {
        let Shown::Rows(shown) = &mut self.shown else {
            return false;
        };
        if shown.snapshot == Some(id) {
            return false;
        }
        shown.snapshot = Some(id);
        shown.outdated = false;
        let (kept, dropped): (Vec<CachedChunk>, Vec<CachedChunk>) =
            std::mem::take(&mut shown.chunks)
                .into_iter()
                .partition(|chunk| {
                    read_again
                        .iter()
                        .any(|read| read.range.start == chunk.start)
                });
        shown.chunks = kept;
        let items = dropped.iter().map(|chunk| chunk.rows.len()).sum();
        self.retired.push(dropped, items);
        self.last_snapshot = Some(id);
        true
    }

    /// The service no longer keeps the list's result snapshot, so no request
    /// reads from it again; the list searches again.
    pub(crate) fn forget_snapshot(&mut self) {
        if let Shown::Rows(shown) = &mut self.shown {
            shown.snapshot = None;
        }
        self.last_snapshot = None;
    }

    pub(crate) fn mark(&self, links: Arc<Links>, bold: bool) -> Option<Mark> {
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        Some(Mark {
            search: Some(MarkSearch {
                generation: shown.generation,
                query: bold.then(|| shown.ask.search.query.clone()),
                scope: shown.ask.search.scope.clone(),
            }),
            folder: None,
            links,
        })
    }

    pub(crate) fn accept_mark(&mut self, links: u64, answer: MarkedSearch) {
        if let Shown::Rows(shown) = &mut self.shown {
            shown.coverage_scope = Some((links, answer.scope));
            let previous = std::mem::replace(&mut shown.matched, answer.matched);
            self.retired.push(previous, INLINE_ITEMS + 1);
        }
    }

    /// Until resolution finishes, covering every volume keeps an indexing
    /// target visible to polling rather than claiming the answer complete.
    pub(crate) fn coverage_scope(&self, links: u64) -> Option<&str> {
        let Shown::Rows(shown) = &self.shown else {
            return None;
        };
        shown
            .coverage_scope
            .as_ref()
            .filter(|(held, _)| *held == links)
            .and_then(|(_, scope)| scope.as_deref())
    }

    /// Whether the volumes the shown search reaches through the folder
    /// links `links` are known: always without a scope, and with one once
    /// the mark resolved it ([`ShownRows::coverage_scope`]).
    pub(crate) fn scope_resolved(&self, links: u64) -> bool {
        let Shown::Rows(shown) = &self.shown else {
            return false;
        };
        shown.ask.search.scope.is_none()
            || (shown.coverage_scope.as_ref()).is_some_and(|(held, _)| *held == links)
    }

    /// Accepts the rows of the request `generation` asked for. A chunk's
    /// first page leaves the request in flight for the rest.
    pub(crate) fn accept(&mut self, generation: Generation, chunk: Chunk) -> RowsChange {
        if !self.awaits(generation) {
            let items = chunk.rows.len();
            self.retired.push(chunk, items);
            return RowsChange::Stale;
        }
        if let Some(InFlight::Refresh(_, ask, _)) = &self.in_flight {
            let ask = ask.clone();
            self.drop_refresh();
            // The service dropped the one it replaces, whether these rows
            // show or not, so the next one the list makes replaces this one.
            if chunk.made.is_some() {
                self.last_snapshot = chunk.made;
            }
            self.refreshed = Some(Refreshed {
                generation,
                ask,
                chunk,
            });
            return RowsChange::Refreshed;
        }
        let first_page = chunk.rest_follows;
        let in_flight = self.in_flight.take();
        if first_page {
            self.in_flight = Some(InFlight::Chunk(generation, chunk.start));
        }
        match in_flight {
            Some(InFlight::Search(_, ask, _)) => {
                // A sorted result snapshot holds the matches the shown sums
                // count, and holds no sums when scrolling made it. The parts
                // the search skipped, and why it left matches out, still
                // apply to those matches.
                let (sums, skipped, incomplete) = match (&self.shown, ask.snapshot) {
                    (Shown::Rows(shown), FromSnapshot::Sort(_)) => (
                        chunk.sums.or(shown.sums),
                        shown.skipped.clone(),
                        shown.incomplete,
                    ),
                    _ => (chunk.sums, Vec::new(), Incomplete::No),
                };
                if chunk.made.is_some() {
                    self.last_snapshot = chunk.made;
                }
                // What the mark found for the shown rows holds for the same
                // scope and the same search, so the status bar and the bold
                // parts do not change and change back while it runs again.
                let (mut matched, mut coverage_scope) = (None, None);
                if let Shown::Rows(old) = &mut self.shown {
                    if old.ask.search.scope == ask.search.scope {
                        coverage_scope = old.coverage_scope.take();
                    }
                    if old.ask.search == ask.search {
                        matched = old.matched.take();
                    }
                }
                let mut shown = ShownRows {
                    generation,
                    ask,
                    total: chunk.total,
                    sums,
                    skipped,
                    writes_partial: chunk.writes_partial,
                    incomplete: incomplete.after(chunk.volumes_incomplete),
                    chunks: Vec::new(),
                    matched,
                    coverage_scope,
                    clock: 0,
                    snapshot: chunk.made,
                    outdated: false,
                };
                shown.add_skipped(chunk.skipped);
                shown.insert(chunk.start, chunk.rows, first_page, &mut self.retired);
                self.set_shown(Shown::Rows(shown));
                RowsChange::NewSearch {
                    count: self.total(),
                }
            }
            Some(InFlight::Chunk(..)) => {
                let adopted = (chunk.made).is_some_and(|id| self.adopt_snapshot(id, &[]));
                let Shown::Rows(shown) = &mut self.shown else {
                    return RowsChange::Stale;
                };
                let rows = if adopted {
                    // Every other row is gone from the cache.
                    0..chunk.total
                } else {
                    chunk.start..chunk.start + chunk.rows.len() as u64
                };
                shown.total = chunk.total;
                shown.sums = chunk.sums.or(shown.sums);
                shown.writes_partial |= chunk.writes_partial;
                shown.incomplete = shown.incomplete.after(chunk.volumes_incomplete);
                shown.add_skipped(chunk.skipped);
                shown.insert(chunk.start, chunk.rows, first_page, &mut self.retired);
                RowsChange::Rows {
                    rows,
                    count: self.total(),
                }
            }
            Some(InFlight::Refresh(..) | InFlight::Values(..)) | None => RowsChange::Stale,
        }
    }
}

/// By hand, because the compiled terms of `matched` have no `Debug`, and
/// the cached rows would fill a test's failure message.
impl std::fmt::Debug for ShownRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShownRows")
            .field("ask", &self.ask)
            .field("total", &self.total)
            .field("chunks", &self.chunks.len())
            .finish_non_exhaustive()
    }
}

impl ShownRows {
    /// Adds the parts that a reply of the search skipped and that no
    /// earlier reply named, as the person typed them. A skipped want, which
    /// an older service does not read, is no part of the search: it leaves
    /// no match out, so the status does not report it.
    fn add_skipped(&mut self, parts: Vec<String>) {
        if parts.is_empty() {
            return;
        }
        for part in typed_parts(&self.ask.search.query, &parts) {
            let is_want =
                serde_json::from_value::<Want>(serde_json::Value::String(part.clone())).is_ok();
            if !is_want && !self.skipped.contains(&part) {
                self.skipped.push(part);
            }
        }
    }

    /// Where the rows up to `end` come from: the list's result snapshot
    /// once it has one, a new one that replaces `last` when they reach past
    /// the first chunk, which the search answered, and otherwise the
    /// search. A result snapshot sorts every match, so a search makes none
    /// until the person needs rows past its first chunk (DESIGN.md: Rows on
    /// demand).
    fn source_of(&self, last: Option<ResultSnapshotId>, end: u64) -> FromSnapshot {
        match self.snapshot {
            Some(id) => FromSnapshot::Read(id),
            None if end > CHUNK_ROWS => FromSnapshot::Make { replaces: last },
            None => FromSnapshot::No,
        }
    }

    /// Caches a chunk, or its `first_page`, and drops the chunk used least
    /// recently when the cache holds more than [`CACHE_ROWS`]. A chunk is
    /// asked for only when the cache lacks it or holds it short, so one that
    /// replaces a cached chunk was asked for again, unless what it replaces
    /// is its own first page. An empty chunk is cached too, so an empty
    /// reply is not asked for again without end.
    fn insert(
        &mut self,
        start: u64,
        rows: Arc<[ResultItem]>,
        first_page: bool,
        retired: &mut Retirement,
    ) {
        self.clock += 1;
        let asked_again = (self.chunks.iter())
            .find(|c| c.start == start)
            .is_some_and(|c| !c.first_page || c.asked_again);
        if let Some(at) = self.chunks.iter().position(|chunk| chunk.start == start) {
            let old = self.chunks.swap_remove(at);
            let items = old.rows.len();
            retired.push(old, items);
        }
        self.chunks.push(CachedChunk {
            start,
            rows,
            used: self.clock,
            asked_again,
            first_page,
        });
        while self.chunks.len() as u64 * CHUNK_ROWS > CACHE_ROWS {
            let oldest = self
                .chunks
                .iter()
                .enumerate()
                .min_by_key(|(_, c)| c.used)
                .map(|(i, _)| i)
                .expect("the cache holds the chunk just inserted");
            let old = self.chunks.swap_remove(oldest);
            let items = old.rows.len();
            retired.push(old, items);
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "a selection is a list of row ranges"
)]
pub(crate) mod tests {
    use super::*;
    use gozler_core::query::parse_query;
    use gozler_core::types::SortKey;

    fn search() -> Search {
        Search {
            query: parse_query("").expect("the empty query parses"),
            scope: None,
        }
    }

    /// A chunk of `len` rows from `start`, of a search with `total` matches.
    pub(crate) fn chunk(start: u64, len: u64, total: u64) -> Chunk {
        Chunk {
            start,
            rows: (start..start + len)
                .map(|i| ResultItem {
                    path: format!(r"C:\row{i}"),
                    path_u16: None,
                    size: None,
                    mtime_ft: None,
                    created_ft: None,
                    is_dir: false,
                    attributes: None,
                    counts: None,
                    identity: None,
                    writes: None,
                })
                .collect(),
            total,
            volumes_incomplete: false,
            metadata_pending: false,
            writes_partial: false,
            sums: None,
            skipped: Vec::new(),
            rest_follows: false,
            made: None,
        }
    }

    /// Results that show the first chunk of a search with `total` matches.
    fn showing(total: u64) -> Results {
        let mut results = Results::new();
        results.start_search(
            Generation(1),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        let first = chunk(0, CHUNK_ROWS.min(total), total);
        results.accept(Generation(1), first);
        results
    }

    #[test]
    fn refreshing_across_a_chunk_boundary_updates_only_the_rows_read() {
        let total = 2 * CHUNK_ROWS;
        let mut results = showing(total);
        let visible = CHUNK_ROWS - 1..CHUNK_ROWS + 1;
        let ask = results
            .next_chunk(visible.clone(), Generation(2))
            .expect("the second chunk is outside the cache");
        results.accept(
            Generation(2),
            Chunk {
                made: Some(ResultSnapshotId(7)),
                ..chunk(ask.start, CHUNK_ROWS, total)
            },
        );
        let ask = results
            .next_chunk(visible.clone(), Generation(3))
            .expect("making a snapshot displaced the first chunk");
        results.accept(Generation(3), chunk(ask.start, CHUNK_ROWS, total));

        let ask = results
            .start_values(Generation(4), visible.clone())
            .expect("both chunks are cached from the snapshot");
        let mut reply = chunk(visible.start, 2, total);
        let rows = Arc::make_mut(&mut reply.rows);
        rows[0].size = Some(12);
        rows[1].size = Some(34);
        results
            .accept_values(Generation(4), ask.merge(reply.rows), false)
            .expect("the list still shows the refreshed chunks");

        let size = |row| results.row(row).expect("the row is cached").size;
        assert_eq!(size(CHUNK_ROWS - 2), None);
        assert_eq!(size(CHUNK_ROWS - 1), Some(12));
        assert_eq!(size(CHUNK_ROWS), Some(34));
        assert_eq!(size(CHUNK_ROWS + 1), None);
    }

    #[test]
    fn replaced_and_stale_large_rows_wait_for_the_work_owner_to_release_them() {
        let count = super::super::work::INLINE_ITEMS as u64 + 1;
        let first = chunk(0, count, count);
        let replaced = Arc::clone(&first.rows);
        let mut results = Results::new();
        results.start_search(
            Generation(1),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        results.accept(Generation(1), first);
        results.show_message(ListMessage::TypeToSearch);
        assert_eq!(Arc::strong_count(&replaced), 2);

        let old = chunk(0, count, count);
        let stale = Arc::clone(&old.rows);
        assert_eq!(results.accept(Generation(0), old), RowsChange::Stale);
        assert_eq!(Arc::strong_count(&stale), 2);
        drop(results.take_retired());
        assert_eq!(Arc::strong_count(&replaced), 1);
        assert_eq!(Arc::strong_count(&stale), 1);
    }

    /// Fast scrolling would queue a request for every chunk it passes, a
    /// scrollbar jump would wait for the rows it jumped away from, and a
    /// chunk asked for during a new search would name the old search's rows.
    #[test]
    fn one_chunk_is_in_flight_and_follows_the_view_but_none_while_a_search_is() {
        let mut results = showing(50_000);
        results.adopt_snapshot(ResultSnapshotId(7), &[]);
        let far = 2 * CHUNK_ROWS + 5;
        let asked = results.next_chunk(far..far + 40, Generation(2));
        assert_eq!(asked.map(|a| a.start), Some(2 * CHUNK_ROWS));
        let across = 3 * CHUNK_ROWS - 20..3 * CHUNK_ROWS + 20;
        assert_eq!(
            results.next_chunk(across, Generation(3)),
            None,
            "the chunk in flight is still in view"
        );
        let near = CHUNK_ROWS..CHUNK_ROWS + 40;
        let asked = results.next_chunk(near, Generation(4));
        assert_eq!(asked.map(|a| a.start), Some(CHUNK_ROWS));
        let replaced = chunk(2 * CHUNK_ROWS, CHUNK_ROWS, 50_000);
        assert_eq!(results.accept(Generation(2), replaced), RowsChange::Stale);

        let mut results = showing(50_000);
        results.start_search(
            Generation(2),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        assert_eq!(results.next_chunk(far..far + 40, Generation(3)), None);
    }

    /// A search makes no result snapshot, which sorts every match, until
    /// the list needs rows past its first chunk. The result snapshot's rows
    /// are of a later moment than the search's, so the chunks cached before
    /// are dropped and every row is read from it from then on, and the
    /// list's next one replaces it, so the service drops it at once.
    #[test]
    fn rows_past_the_first_chunk_come_from_a_result_snapshot() {
        let mut results = showing(200_000);
        let id = ResultSnapshotId(7);
        let asked = results.next_chunk(150_000..150_040, Generation(2));
        let asked = asked.expect("the rows are not cached");
        assert_eq!(asked.snapshot, FromSnapshot::Make { replaces: None });
        let made = Chunk {
            made: Some(id),
            ..chunk(asked.start, CHUNK_ROWS, 200_000)
        };
        assert_eq!(
            results.accept(Generation(2), made),
            RowsChange::Rows {
                rows: 0..200_000,
                count: 200_000
            }
        );
        assert!(results.row(0).is_none(), "the search's chunk is dropped");
        let asked = results.next_chunk(0..40, Generation(3));
        assert_eq!(asked.map(|a| a.snapshot), Some(FromSnapshot::Read(id)));

        results.start_search(
            Generation(4),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        results.accept(Generation(4), chunk(0, CHUNK_ROWS, 200_000));
        let asked = results.next_chunk(150_000..150_040, Generation(5));
        assert_eq!(
            asked.map(|a| a.snapshot),
            Some(FromSnapshot::Make { replaces: Some(id) })
        );
    }

    /// A drag of the scroll bar thumb before the list has a result snapshot
    /// keeps the request that makes it in flight. Were each step to replace
    /// it, the service would sort every match once for each step, and the
    /// rows where the thumb stopped would wait for all of those sorts. Once
    /// its first page names the result snapshot, the rows in view are read
    /// from it.
    #[test]
    fn the_request_that_makes_the_result_snapshot_stays_in_flight() {
        let total = 2_000_000;
        let mut results = showing(total);
        let asked = results.next_chunk(100_000..100_040, Generation(2));
        let asked = asked.expect("the rows are not cached");
        assert_eq!(asked.snapshot, FromSnapshot::Make { replaces: None });
        let end = total - 40..total;
        assert_eq!(results.next_chunk(end.clone(), Generation(3)), None);

        let id = ResultSnapshotId(7);
        let first_page = Chunk {
            made: Some(id),
            rest_follows: true,
            ..chunk(asked.start, 4_096, total)
        };
        results.accept(Generation(2), first_page);
        let asked = results.next_chunk(end, Generation(4));
        assert_eq!(
            asked.map(|a| (a.start, a.snapshot)),
            Some((total / CHUNK_ROWS * CHUNK_ROWS, FromSnapshot::Read(id)))
        );
    }

    /// The service drops the list's result snapshot when a refresh updates
    /// it, so a chunk past the first that read it would find it gone, and
    /// the list would search again as `F5` does. The chunk waits for the
    /// refresh, whose rows do not show past the first chunk, and then makes
    /// a result snapshot in place of the refresh's one.
    #[test]
    fn no_chunk_reads_the_result_snapshot_that_a_refresh_replaces() {
        let total = 3 * CHUNK_ROWS;
        let mut results = showing(total);
        let read = ResultSnapshotId(7);
        results.adopt_snapshot(read, &[]);
        results.start_values(Generation(2), 0..40);
        results.accept_values(Generation(2), Vec::new(), true);
        let key = crate::core::selection::Capturing::default().key(total);
        let held = Held::new(key, Arc::new(Vec::new()), None, Arc::from(Vec::new()));
        let refresh = results.start_refresh(Generation(3), held);
        assert_eq!(
            refresh.expect("nothing else is in flight").snapshot,
            FromSnapshot::Update(read)
        );

        let far = 2 * CHUNK_ROWS..2 * CHUNK_ROWS + 40;
        assert_eq!(results.next_chunk(far.clone(), Generation(4)), None);
        let updated = ResultSnapshotId(8);
        let refreshed = Chunk {
            made: Some(updated),
            ..chunk(0, CHUNK_ROWS, total)
        };
        assert_eq!(
            results.accept(Generation(3), refreshed),
            RowsChange::Refreshed
        );
        let asked = results.next_chunk(far, Generation(5));
        assert_eq!(
            asked.map(|a| a.snapshot),
            Some(FromSnapshot::Make {
                replaces: Some(updated)
            })
        );
        assert!(results.take_remap().is_none(), "its rows do not show");
    }

    /// A sort change sorts the list's result snapshot again instead of
    /// searching, keeps the sums that only the search counted, and reads
    /// the sorted one from then on, so scrolling after it searches neither.
    /// `F5`, which asks for the same sort, searches, because it shows the
    /// disk as it is now.
    #[test]
    fn a_sort_change_sorts_the_result_snapshot_again() {
        let mut results = Results::new();
        results.start_search(
            Generation(1),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        let sums = MatchSums {
            files: 200_000,
            ..MatchSums::default()
        };
        let first = Chunk {
            sums: Some(sums),
            ..chunk(0, CHUNK_ROWS, 200_000)
        };
        results.accept(Generation(1), first);
        let id = ResultSnapshotId(7);
        let asked = results.next_chunk(150_000..150_040, Generation(2));
        let made = Chunk {
            made: Some(id),
            ..chunk(asked.expect("not cached").start, CHUNK_ROWS, 200_000)
        };
        results.accept(Generation(2), made);

        let by_size = SortSpec::default_for(SortKey::Size);
        let asked = results.start_search(Generation(3), search(), by_size, Needs::default());
        assert_eq!(asked.snapshot, FromSnapshot::Sort(id));
        let sorted = ResultSnapshotId(8);
        let made = Chunk {
            made: Some(sorted),
            ..chunk(0, CHUNK_ROWS, 199_999)
        };
        results.accept(Generation(3), made);
        assert_eq!(results.sums(), Some(sums));
        let asked = results.next_chunk(150_000..150_040, Generation(4));
        assert_eq!(asked.map(|a| a.snapshot), Some(FromSnapshot::Read(sorted)));

        let again = results.start_search(Generation(5), search(), by_size, Needs::default());
        assert_eq!(again.snapshot, FromSnapshot::No, "F5");
    }

    /// A chunk that comes back short, because the service left out a row
    /// while its total still counts the rest, is asked for again once the
    /// list shows a position past its rows; otherwise that cell stays empty
    /// until the cache drops the chunk. It is asked for again once: a reply
    /// can stay short, as when a row has no full path, and the window asks
    /// for the visible rows after every reply, so a second short reply would
    /// otherwise be asked for without end. An empty reply holds the same.
    #[test]
    fn a_short_chunk_is_asked_for_again_once_when_its_missing_rows_show() {
        let mut results = showing(3 * CHUNK_ROWS);
        let asked = results.next_chunk(CHUNK_ROWS..CHUNK_ROWS + 40, Generation(2));
        assert_eq!(asked.map(|a| a.start), Some(CHUNK_ROWS));
        let short = || chunk(CHUNK_ROWS, CHUNK_ROWS - 1, 3 * CHUNK_ROWS);
        results.accept(Generation(2), short());
        let within = CHUNK_ROWS..CHUNK_ROWS + 40;
        assert_eq!(
            results.next_chunk(within, Generation(3)),
            None,
            "its rows are cached"
        );
        let last = 2 * CHUNK_ROWS;
        let asked = results.next_chunk(last - 40..last, Generation(3));
        assert_eq!(asked.map(|a| a.start), Some(CHUNK_ROWS));
        results.accept(Generation(3), short());
        assert_eq!(
            results.next_chunk(last - 40..last, Generation(4)),
            None,
            "a second short reply is not asked for again"
        );

        let mut results = showing(3 * CHUNK_ROWS);
        let far = 2 * CHUNK_ROWS..2 * CHUNK_ROWS + 40;
        for generation in [2, 3] {
            let asked = results.next_chunk(far.clone(), Generation(generation));
            assert_eq!(asked.map(|a| a.start), Some(2 * CHUNK_ROWS));
            results.accept(
                Generation(generation),
                chunk(2 * CHUNK_ROWS, 0, 3 * CHUNK_ROWS),
            );
        }
        assert_eq!(results.next_chunk(far, Generation(4)), None);
    }

    /// A chunk's first page shows while its other pages arrive, as the same
    /// request; were it not, the rest would be dropped as stale. The rest
    /// replacing it is not the chunk asked for again, so a short reply is
    /// still asked for again once.
    #[test]
    fn a_first_page_shows_while_its_chunk_arrives() {
        let total = 3 * CHUNK_ROWS;
        let mut results = Results::new();
        results.start_search(
            Generation(1),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        let first = Chunk {
            rest_follows: true,
            ..chunk(0, 4_096, total)
        };
        let accepted = results.accept(Generation(1), first);
        assert_eq!(accepted, RowsChange::NewSearch { count: total });
        assert_eq!(results.next_chunk(0..40, Generation(2)), None);
        let short = chunk(0, CHUNK_ROWS - 1, total);
        assert_eq!(
            results.accept(Generation(1), short),
            RowsChange::Rows {
                rows: 0..CHUNK_ROWS - 1,
                count: total
            }
        );
        let asked = results.next_chunk(CHUNK_ROWS - 40..CHUNK_ROWS, Generation(3));
        assert_eq!(asked.map(|a| a.start), Some(0));
    }

    /// A selection read leaves out a chunk that holds only its first page,
    /// because the rest of that chunk replaces it whole, and the rows the
    /// selection read into it would go with it.
    #[test]
    fn a_selection_read_leaves_out_a_first_page() {
        let total = 3 * CHUNK_ROWS;
        let mut results = Results::new();
        results.start_search(
            Generation(1),
            search(),
            SortSpec::default(),
            Needs::default(),
        );
        let first = Chunk {
            rest_follows: true,
            ..chunk(0, 4_096, total)
        };
        results.accept(Generation(1), first);
        let ask = results
            .selection_ask(Arc::new(vec![10..20]))
            .expect("rows show");
        assert!(ask.cached.is_empty());
        assert_eq!((ask.span.start, ask.span.len), (10, 10));
    }

    /// Without the eviction the cache grows with every chunk scrolled to,
    /// and memory with it; dropping the chunk in view would empty the rows
    /// the person looks at.
    #[test]
    fn the_cache_drops_the_chunk_used_least_recently() {
        let mut results = showing(100_000);
        let cached = CACHE_ROWS / CHUNK_ROWS;
        for n in 1..=cached {
            let start = n * CHUNK_ROWS;
            // The first chunk stays in view while the others arrive.
            results.next_chunk(0..10, Generation(0));
            let asked = results.next_chunk(start..start + 10, Generation(n + 1));
            assert_eq!(asked.map(|a| a.start), Some(start));
            results.accept(Generation(n + 1), chunk(start, CHUNK_ROWS, 100_000));
        }
        assert!(results.row(0).is_some(), "the chunk in view stays");
        assert!(
            results.row(CHUNK_ROWS).is_none(),
            "the chunk used least recently is dropped"
        );
        assert!(results.row(cached * CHUNK_ROWS).is_some());
    }
}
