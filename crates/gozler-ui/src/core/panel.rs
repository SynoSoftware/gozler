//! The panels of Commander mode (DESIGN.md: A panel): what each panel's list shows,
//! and every decision about it that needs no window.
//!
//! A panel lists the disk itself, because gozlerd does not index USB,
//! network and FAT drives; gozlerd gives only the folder sizes. The reading
//! thread (`win::folder`) lists a folder and the watching thread follows
//! it; both answer with plain values that [`Panels`] applies, so the list
//! never waits for the disk and every rule here is tested without one.
//!
//! - **The rows** are the folder's entries, folders first and each group
//!   sorted by the panel's sort, less the entries that a delete or a move
//!   takes. The first row is `..` except at a drive's or a share's root.
//! - **The list owns the selection and the focus** (DESIGN.md: The
//!   selection). A change that moves rows takes the list's [`Place`] by row
//!   and gives it back by row, kept on the same names, so the person never
//!   loses their place.
//! - **Taken entries** (DESIGN.md: Taken entries): a panel
//!   keeps an ended delete or move whose end makes it read its folder
//!   again, until the first complete listing that it started after the end,
//!   because the change notifications and the end arrive in no fixed order.
//!   A moment counter orders the ends and the starts of the readings.

use super::fetch::{Ask, ChunkAsk, FromSnapshot, Generation, Needs, Outcome};
use super::model::Column;
use super::query::{self, Filters, Matching};
use super::search_list::{Deselect, SearchList};
use super::selection::{Change, DragEntry, Kinds, Matches, RowSelection, wide_path};
use super::settings::{or_default, readable};
use super::typed::unquoted;
use super::work::{self, Pass, Retirement};
use gozler_core::fold::{fold, fold_name_into};
use gozler_core::proto::ResultItem;
use gozler_core::query::QueryStart;
use gozler_core::types::{SortDir, SortKey, SortSpec};
use gozler_core::winpath::{absolute, is_root, parent_of};
use gozler_fileops::{OperationId, Rename, Request, Taken};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod calculation;
mod counting;
mod filter;
mod quick;
mod rows;
mod selecting;
mod tabs;
mod trail;
pub(crate) use calculation::{Calculated, Calculation, PanelUpdate, UpdatedKind};
use calculation::{Change as RowChange, End, Input, Interaction};
pub(crate) use counting::{Counted, Counting};
use filter::Filter;
use quick::Quick;
pub(crate) use quick::{Finding, Found, QuickAction};
use rows::{FolderRows, Name, name_hash, name_key};
pub(crate) use rows::{Given, give_sizes, sort_listing};
pub(crate) use selecting::{
    Matcher, Paths, Selected, Selecting, listed_paths, listing, names_text,
};
pub(crate) use tabs::TabId;
use tabs::{Tab, Tabs};
use trail::Trail;
pub(crate) use trail::Way;

const PENDING_ROWS: usize = 32;

/// How many folders a panel remembers after Gozler closes, besides the shown
/// one (DESIGN.md: Back and Forward).
const HISTORY: usize = 10;

/// The most subfolders whose sizes one request asks gozlerd for.
const SIZE_ROWS: u64 = 100_000;

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// The most entries on screen whose values one live refresh asks for by
/// name, below the service's limit of 256 terms in a query.
const VISIBLE_NAMES: usize = 200;

/// The request for the entries of `folder` that `text` names, with the
/// values `needs` names: its subfolders, and with the writes each file
/// written in the last hour, because a file's writes come in the same
/// request (DESIGN.md: Folder sizes); or the entries on screen, by name.
fn size_query(folder: &str, text: &str, needs: Needs) -> Option<ChunkAsk> {
    let filters = Filters {
        location: Some(folder.to_owned()),
        only_directly: true,
        ..Filters::default()
    };
    let search = query::search(
        text,
        Matching::default(),
        &filters,
        &QueryStart {
            week_start: jiff::civil::Weekday::Monday,
            now: jiff::Timestamp::UNIX_EPOCH,
            time_zone: jiff::tz::TimeZone::UTC,
        },
    )
    .ok()?;
    Some(ChunkAsk {
        search,
        sort: SortSpec::default(),
        start: 0,
        len: SIZE_ROWS,
        snapshot: FromSnapshot::No,
        needs,
    })
}

/// One of the two panels. Its names are `ui.json`'s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Side {
    #[default]
    Left,
    Right,
}

impl Side {
    pub(crate) const BOTH: [Side; 2] = [Side::Left, Side::Right];

    pub(crate) fn index(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }

    pub(crate) fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// One entry of a panel's folder, as a listing or a change read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The name as raw UTF-16, which may hold unpaired surrogates, because
    /// a file operation names the entry by it.
    pub(crate) name: Box<[u16]>,
    pub(crate) attributes: u32,
    /// A file's size in bytes; a folder's size from gozlerd while `sized`,
    /// else 0 ([`Entry::folder_size`]).
    pub(crate) size: u64,
    /// The last write time as a `FILETIME` value.
    pub(crate) modified: i64,
    /// The creation time as a `FILETIME` value.
    pub(crate) created: i64,
    /// What gozlerd gives the entry besides a folder's size, boxed, because
    /// only a column or the sort that the person chose reads it.
    indexed: Option<Box<Indexed>>,
    /// The hash of the name's folded form, made once by the thread that read
    /// the entry. The window finds a name by it and folds a name only when
    /// the hash matches, because a stored folded name would take more than
    /// the 100 bytes an entry may (DESIGN.md: Memory budget).
    hash: u64,
    /// Whether `size` holds a folder's size from gozlerd: a flag, because an
    /// `Option` would add 8 bytes to each entry.
    sized: bool,
    /// Whether the entry is a junction or a symbolic link, which its reparse
    /// tag says and its attributes do not.
    link: bool,
}

impl Entry {
    pub(crate) fn new(name: Box<[u16]>, attributes: u32, size: u64, modified: i64) -> Entry {
        Entry {
            hash: name_hash(&name_key(&name)),
            name,
            attributes,
            size,
            modified,
            created: 0,
            indexed: None,
            sized: false,
            link: false,
        }
    }

    /// This entry, a junction or a symbolic link when `link` says so.
    pub(crate) fn linked(self, link: bool) -> Entry {
        Entry { link, ..self }
    }

    /// This entry, created at `created`, a `FILETIME` value.
    pub(crate) fn created(self, created: i64) -> Entry {
        Entry { created, ..self }
    }

    /// A folder's counts from gozlerd, while a column or the sort needs them.
    pub(crate) fn counts(&self) -> Option<gozler_core::index::Counts> {
        self.indexed.as_ref()?.counts
    }

    /// The writes of the last hour from gozlerd, while a column or the sort
    /// asks for them.
    pub(crate) fn writes(&self) -> Option<gozler_core::proto::ItemWrites> {
        self.indexed.as_ref()?.writes
    }

    /// Whether the list shows Windows' link arrow on the entry's icon.
    pub(crate) fn is_link(&self) -> bool {
        self.link
    }

    /// A folder's size from gozlerd; `None` for a file, or while gozlerd has
    /// not given it.
    pub(crate) fn folder_size(&self) -> Option<u64> {
        (self.is_folder() && self.sized).then_some(self.size)
    }

    fn set_folder_size(&mut self, size: Option<u64>) {
        if self.is_folder() {
            self.sized = size.is_some();
            self.size = size.unwrap_or(0);
        }
    }

    pub(crate) fn is_folder(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }

    /// A hidden or system entry, which the list shows in the gray text
    /// color, as File Explorer does.
    pub(crate) fn is_dimmed(&self) -> bool {
        self.attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
    }

    pub(crate) fn display_name(&self) -> String {
        String::from_utf16_lossy(&self.name)
    }

    /// The extension without its dot, as Search's Extension column has it;
    /// empty for a folder.
    pub(crate) fn extension(&self) -> String {
        let name = self.display_name();
        gozler_core::query::extension(name.as_bytes(), self.is_folder())
            .map(|ext| String::from_utf8_lossy(ext).into_owned())
            .unwrap_or_default()
    }

    /// The size the status line adds: a file's, or a folder's from gozlerd.
    fn counted_size(&self) -> Option<u64> {
        if self.is_folder() {
            self.folder_size()
        } else {
            Some(self.size)
        }
    }

    /// Its name, to find it again after the rows change.
    fn name(&self) -> Name {
        Name {
            hash: self.hash,
            raw: self.name.clone(),
        }
    }
}

/// What gozlerd gives a panel's entry besides a folder's size
/// (DESIGN.md: Folder sizes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Indexed {
    /// A folder's files and folders below it.
    pub(crate) counts: Option<gozler_core::index::Counts>,
    pub(crate) writes: Option<gozler_core::proto::ItemWrites>,
}

impl Indexed {
    fn of(row: &ResultItem) -> Option<Indexed> {
        (row.counts.is_some() || row.writes.is_some()).then_some(Indexed {
            counts: row.counts,
            writes: row.writes,
        })
    }
}

/// A row of a panel's list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Row<'a> {
    /// `..`, which no command acts on.
    Up,
    Entry(&'a Entry),
    /// A search panel's fetched row that no operation has taken.
    Result(&'a ResultItem),
}

/// A change of the shown folder that the watching thread read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderChange {
    /// An added entry, under its name as stored on the disk.
    Added(Entry),
    /// A changed entry, under the name the program that wrote it opened it
    /// by, which may differ in case from the stored name.
    Modified(Entry),
    Gone(Box<[u16]>),
    /// `to` is under its name as stored on the disk.
    Renamed {
        from: Box<[u16]>,
        to: Entry,
    },
}

/// The list's focused row and selected rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) focused: Option<u64>,
    /// Sorted ranges that do not touch, as the list gives them.
    pub(crate) selected: Arc<Vec<Range<u64>>>,
}

/// What a panel's list area shows (DESIGN.md: A panel).
#[derive(Debug)]
pub(crate) enum View {
    /// The folder is open and its listing has not completed.
    Reading,
    Cancelled,
    Folder,
    /// The shown drive was removed or stopped answering; Retry reads the
    /// folder again.
    NotReady {
        drive: String,
    },
    /// The panel shows the results of a search (DESIGN.md: Search in a panel).
    /// Leaving the search drops it with its rows, its selection and its kept
    /// operations, so a reply that arrives later finds no list.
    Search(Box<PanelSearch>),
}

/// A search panel's search.
#[derive(Debug)]
pub(crate) struct PanelSearch {
    pub(crate) list: SearchList,
    pub(crate) look_in: LookIn,
    /// The results' direction by Folder; `None` while they follow the
    /// panel's sort. The search holds it, because a folder has no Folder
    /// column to sort by once the search ends.
    by_folder: Option<SortDir>,
    /// The name of the row that was focused before the search, which
    /// `Esc` and `Backspace` focus again.
    back: Option<Box<[u16]>>,
}

/// Where a search panel searches (DESIGN.md: Search in a panel).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LookIn {
    /// The panel's folder and its subfolders.
    #[default]
    ThisFolder,
    AllDrives,
}

impl LookIn {
    /// In the Look in list's order.
    pub(crate) const ALL: [LookIn; 2] = [LookIn::ThisFolder, LookIn::AllDrives];
}

pub(crate) use super::open::Selected as ChosenEntry;

/// What `Enter` on a panel row does ([`Panels::enter`]).
pub(crate) enum Entered {
    /// `..` or a folder, which the panel reads.
    Read(ReadAsk),
    /// A file, which the window opens as Windows does, so an `.exe` runs.
    Open(ChosenEntry),
    /// A blank row, or `..` of a drive's root.
    Nothing,
}

#[derive(Clone, Copy)]
pub(crate) struct CommandPlace {
    pub(crate) side: Side,
    navigation: u64,
    interaction: u64,
}

pub(crate) struct PanelEntries {
    rows: Arc<FolderRows>,
    selected: Arc<Vec<Range<u64>>>,
    focused: Option<u64>,
    folder: String,
    up: u64,
}

impl PanelEntries {
    pub(crate) fn items(&self) -> usize {
        self.rows.items().saturating_add(self.selected.len())
    }

    pub(crate) fn resolve(self) -> Vec<ChosenEntry> {
        self.map(|path, entry| ChosenEntry {
            path,
            is_folder: entry.is_folder(),
        })
    }

    /// The folder, and the name of each entry it lists.
    pub(crate) fn listing(&self) -> (&str, impl Iterator<Item = &[u16]>) {
        let names = self.rows.entries().iter().map(|entry| &*entry.name);
        (&self.folder, names)
    }

    pub(crate) fn dragged(self) -> Vec<DragEntry> {
        self.map(|path, entry| DragEntry {
            path,
            is_folder: entry.is_folder(),
            attributes: Some(entry.attributes),
            size: Some(entry.size),
            modified: Some(entry.modified),
        })
    }

    /// `make` of each chosen entry's full path and entry, in row order.
    fn map<T>(self, make: impl Fn(Vec<u16>, &Entry) -> T) -> Vec<T> {
        let base = wide_folder(&self.folder);
        let entry = |row| {
            let entry = self.rows.entry(row, self.up)?;
            let mut path = Vec::with_capacity(base.len() + entry.name.len());
            path.extend_from_slice(&base);
            path.extend_from_slice(&entry.name);
            Some(make(path, entry))
        };
        if self.selected.is_empty() {
            self.focused.and_then(entry).into_iter().collect()
        } else {
            self.selected
                .iter()
                .flat_map(Clone::clone)
                .filter_map(entry)
                .collect()
        }
    }

    pub(crate) fn one(&self) -> Option<ChosenEntry> {
        let row = match self.selected.as_slice() {
            [] => self.focused?,
            [range] if range.end == range.start + 1 => range.start,
            _ => return None,
        };
        let entry = self.rows.entry(row, self.up)?;
        let mut path = wide_folder(&self.folder);
        path.extend_from_slice(&entry.name);
        Some(ChosenEntry {
            path,
            is_folder: entry.is_folder(),
        })
    }
}

/// What a folder panel does after operations ended
/// ([`Panels::accept_operations`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PanelFollow {
    pub(crate) side: Side,
    /// It reads its folder again ([`ends_in`]).
    pub(crate) read_again: bool,
    /// It asks for its folder sizes again ([`changes_sizes`]).
    pub(crate) sizes: bool,
}

/// What new taken entries change in a panel's list ([`Panels::set_taken`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TakenRows {
    Pending,
    /// A folder panel's rows moved; the list shows this place.
    Folder(Place),
    /// A search panel's taken rows show blank in place, and its list
    /// unhighlights the rows `deselect` says.
    Search {
        deselect: Deselect,
    },
}

/// A column of a panel's list (DESIGN.md: A panel, Search in a panel). Its
/// names are `ui.json`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PanelColumn {
    Name,
    Ext,
    /// A search panel's: where each result is.
    Folder,
    Size,
    DateModified,
    DateCreated,
    Attributes,
    Writes,
    Written,
    Files,
    Folders,
}

impl PanelColumn {
    /// Every column, in the list's order (DESIGN.md: A panel).
    pub(crate) const ALL: [PanelColumn; 11] = [
        PanelColumn::Name,
        PanelColumn::Ext,
        PanelColumn::Folder,
        PanelColumn::Size,
        PanelColumn::DateModified,
        PanelColumn::DateCreated,
        PanelColumn::Attributes,
        PanelColumn::Writes,
        PanelColumn::Written,
        PanelColumn::Files,
        PanelColumn::Folders,
    ];
    /// The columns a panel shows only while the person chooses them. It
    /// shows the others until the person hides them, and Name always.
    pub(crate) const CHOSEN: [PanelColumn; 6] = [
        PanelColumn::DateCreated,
        PanelColumn::Attributes,
        PanelColumn::Writes,
        PanelColumn::Written,
        PanelColumn::Files,
        PanelColumn::Folders,
    ];

    /// The column that shows Search's `column`.
    pub(crate) fn of(column: Column) -> PanelColumn {
        (PanelColumn::ALL.into_iter())
            .find(|panel| panel.search_column() == column)
            .expect("every Search column has a panel column")
    }

    /// Whether a panel shows it until the person hides it: a column the
    /// person can hide that is not one of [`PanelColumn::CHOSEN`].
    fn shown_until_hidden(self) -> bool {
        self.search_column().row().can_hide && !PanelColumn::CHOSEN.contains(&self)
    }

    /// What a click on its header sorts by: Search's column's key.
    pub(crate) fn sort_key(self) -> Option<SortKey> {
        self.search_column().row().sort_key
    }

    pub(crate) fn right_aligned(self) -> bool {
        self.search_column().row().right_aligned
    }

    /// The Search column whose default width it takes, and whose text a
    /// result shows in it; Folder's is Path's.
    pub(crate) fn search_column(self) -> Column {
        match self {
            PanelColumn::Name => Column::Name,
            PanelColumn::Ext => Column::Extension,
            PanelColumn::Folder => Column::Path,
            PanelColumn::Size => Column::Size,
            PanelColumn::DateModified => Column::DateModified,
            PanelColumn::DateCreated => Column::DateCreated,
            PanelColumn::Attributes => Column::Attributes,
            PanelColumn::Writes => Column::Writes,
            PanelColumn::Written => Column::Written,
            PanelColumn::Files => Column::Files,
            PanelColumn::Folders => Column::Folders,
        }
    }
}

/// The columns of [`PanelColumn::CHOSEN`] that `ui.json` names.
fn chosen_columns<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<PanelColumn>, D::Error> {
    named_columns(deserializer, |column| PanelColumn::CHOSEN.contains(&column))
}

/// The columns shown until hidden that `ui.json` names.
fn hidden_columns<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<PanelColumn>, D::Error> {
    named_columns(deserializer, PanelColumn::shown_until_hidden)
}

/// The columns that `ui.json` names and `kind` accepts, in the list's
/// order.
fn named_columns<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    kind: fn(PanelColumn) -> bool,
) -> Result<Vec<PanelColumn>, D::Error> {
    let named: Vec<PanelColumn> = readable(deserializer)?;
    Ok((PanelColumn::ALL.into_iter())
        .filter(|column| kind(*column) && named.contains(column))
        .collect())
}

/// A listing the panel asks its reading thread for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadAsk {
    pub(crate) generation: u64,
    pub(crate) path: String,
    /// A folder that does not exist, or that Windows does not let this
    /// window open, is replaced by the nearest folder above it that opens,
    /// as for the shown folder and the saved one.
    pub(crate) nearest: bool,
    /// The panel's sort, which the reading thread sorts the listing by, so
    /// a large folder is never sorted on the window's thread.
    pub(crate) sort: SortSpec,
    /// The folder sizes the panel knows, when it reads its shown folder
    /// again: the reading thread gives them to the listing before it sorts,
    /// so a panel sorted by size keeps its order and its sizes.
    pub(crate) sizes: ReadSizes,
}

#[derive(Clone, Debug)]
pub(crate) struct ReadSizes(Option<Arc<FolderRows>>);

impl PartialEq for ReadSizes {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for ReadSizes {}

impl ReadSizes {
    pub(crate) fn values(&self) -> Vec<Given> {
        self.0
            .as_ref()
            .into_iter()
            .flat_map(|rows| rows.entries())
            .filter(|entry| entry.folder_size().is_some() || entry.indexed.is_some())
            .map(Given::of)
            .collect()
    }
}

/// Why the reading thread could not list a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadFailure {
    /// The path names nothing.
    Missing,
    /// The path is a junction or a symbolic link to `target`, which is gone.
    BrokenLink {
        target: String,
    },
    /// The drive is not ready or is gone.
    NotReady,
    /// Windows does not let this window open a folder on this PC's drives,
    /// which a window that runs as administrator may open.
    Denied,
    Other,
}

/// What the reading thread answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadEvent {
    /// The folder opened, so its listing follows.
    Opened { generation: u64, folder: String },
    /// The complete listing of `folder`. `focus` names the file that a
    /// typed path named, whose folder the panel shows.
    Listed {
        generation: u64,
        folder: String,
        entries: Vec<Entry>,
        focus: Option<Box<[u16]>>,
    },
    Failed {
        generation: u64,
        path: String,
        failure: ReadFailure,
        /// Windows' reason, such as "Access is denied."
        reason: String,
    },
}

/// What a reading's answer means for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadChange {
    Pending,
    /// An older reading, which changes nothing.
    Stale,
    /// A Go's folder opened. The panel still shows the folder it leaves,
    /// until the listing replaces it at once, or the window shows the new
    /// folder reading ([`Panels::show_reading`]).
    Opened,
    /// The rows went: the folder a Go opened is read, and the list says
    /// "Reading…", or the shown drive is not ready.
    Cleared,
    /// The listing replaced the rows; the list shows `place`. `again` when
    /// it was the shown folder read again in the same order, whose rows
    /// stay where the person sees them. `stale` when an operation that
    /// ended while it was read still hides rows, so the panel reads its
    /// folder once more.
    Listed {
        place: Place,
        again: bool,
        stale: bool,
    },
    /// The folder could not be opened, so the panel stays where it was.
    /// The window says why in a message box; `typed` keeps the typed text
    /// in the path box.
    Refused {
        path: String,
        failure: ReadFailure,
        reason: String,
        typed: bool,
    },
}

/// What a reading's answer did ([`Panels::accept_read`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadAccepted {
    pub(crate) change: ReadChange,
    /// The panel searched until this answer, which replaced its search, so
    /// the window ends the search's requests and timers.
    pub(crate) search_ended: bool,
}

/// How a reading started, which decides what its answer does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReadKind {
    /// Another folder, whose rows replace the shown ones once it opens;
    /// `focus` names the row to focus, such as the folder the panel came
    /// from.
    Go {
        focus: Option<Box<[u16]>>,
        typed: bool,
        route: Route,
    },
    /// The shown folder again, whose rows stay until the listing applies
    /// by name.
    Again,
}

/// What a Go changes in the panel's trail and tabs, once its folder shows:
/// a folder that does not open leaves both as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// A folder after the shown one.
    On,
    /// A place in the trail, by Back or Forward.
    Stop(usize),
    Tab(TabId),
    NewTab,
    /// `next` shows, and the tab `closed` closes then.
    Close {
        next: TabId,
        closed: TabId,
    },
    /// The folder that the trail names already.
    Stay,
}

#[derive(Clone, Debug)]
struct Read {
    generation: u64,
    kind: ReadKind,
    path: String,
    /// Whether a missing folder gives way to the nearest one above it.
    nearest: bool,
    /// The sort its listing comes in.
    sort: SortSpec,
    reached: Reached,
    /// The watch lost changes after a Go's listing, so the panel reads the
    /// folder again once the listing shows. Starting again at once would
    /// drop it, and a busy folder would never show ([`Panels::lost`]).
    lost: bool,
}

/// How far a Go got. The panel keeps showing the folder it leaves until the
/// listing's rows replace it, or until [`Panels::show_reading`] shows the
/// opened folder reading.
#[derive(Clone, Debug)]
enum Reached {
    Asked,
    /// The folder opened, and its listing has not come.
    Opened(String),
    /// The listing came, and its rows are being worked out. Showing the
    /// folder reading now would drop them.
    Listed(String),
}

/// What the panel's status line counts (DESIGN.md: A panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counts {
    /// The entries, without `..`.
    pub(crate) items: u64,
    /// The selected entries, when any is.
    pub(crate) selected: Option<u64>,
    /// The counted entries' sizes; `None` in an empty folder.
    pub(crate) size: Option<Totals>,
}

/// A sum of entries' sizes. A panel keeps the one of all its entries as
/// entries come and go, so the status line never adds up a large folder
/// again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    /// The sum of the known sizes.
    pub(crate) bytes: u64,
    /// The folders whose size is unknown.
    pub(crate) unknown: u64,
}

impl Totals {
    fn of<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Totals {
        let mut totals = Totals::default();
        for entry in entries {
            totals.add(entry);
        }
        totals
    }

    fn add(&mut self, entry: &Entry) {
        match entry.counted_size() {
            Some(bytes) => self.bytes += bytes,
            None => self.unknown += 1,
        }
    }

    fn remove(&mut self, entry: &Entry) {
        match entry.counted_size() {
            Some(bytes) => self.bytes -= bytes,
            None => self.unknown -= 1,
        }
    }
}

/// A tab that a panel does not show, as `ui.json` saves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedTab {
    pub(crate) folder: String,
    #[serde(default, deserialize_with = "or_default")]
    pub(crate) sort: SortSpec,
}

/// What a panel saves in `ui.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedPanel {
    /// `None` until the panel first shows a folder.
    #[serde(
        default,
        deserialize_with = "or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) folder: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub(crate) sort: SortSpec,
    /// The folders the panel showed last, newest first.
    #[serde(
        default,
        deserialize_with = "or_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) history: Vec<String>,
    /// The columns of [`PanelColumn::CHOSEN`] that the person chose.
    #[serde(
        default,
        deserialize_with = "chosen_columns",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) columns: Vec<PanelColumn>,
    /// The columns shown until hidden that the person hid. A file from
    /// before they could be hidden has none, so the panel shows them.
    #[serde(
        default,
        deserialize_with = "hidden_columns",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) hidden: Vec<PanelColumn>,
    /// The tabs left and right of the shown one.
    #[serde(
        default,
        deserialize_with = "readable",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) tabs_before: Vec<SavedTab>,
    #[serde(
        default,
        deserialize_with = "readable",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) tabs_after: Vec<SavedTab>,
}

/// One panel.
#[derive(Debug)]
pub(crate) struct Panel {
    /// The shown folder; empty before the first listing.
    folder: String,
    view: View,
    rows: Arc<FolderRows>,
    /// The sort the person chose, which the header shows.
    sort: SortSpec,
    /// The columns of [`PanelColumn::CHOSEN`] that the person chose, and
    /// the columns shown until hidden that the person hid, each in the
    /// list's order.
    chosen: Vec<PanelColumn>,
    hidden: Vec<PanelColumn>,
    history: Vec<String>,
    trail: Trail,
    tabs: Tabs,
    /// What leaves only the matching entries, while its box is open.
    filter: Option<Arc<Filter>>,
    /// The folder the panel last showed on each drive in this session, by
    /// the drive's folded root.
    drive_folders: HashMap<Vec<u8>, String>,
    read: Option<Read>,
    sizes_asked: Option<SizesAsked>,
    /// gozlerd answered a sizes request since the panel opened the folder,
    /// so a folder without a size is unknown, not yet asked.
    sized: bool,
    free: Option<u64>,
    /// The quick search box's text while it is open.
    quick: Quick,
    /// The list's selected rows as it last told them, which the status
    /// line counts and Clear selection follows.
    selected: Arc<Vec<Range<u64>>>,
    counted: CountState,
    selected_count: u64,
    /// The saved folder, which the first reading shows.
    saved: Option<String>,
    /// The focused name that a change took away, while the focus shows on
    /// a neighbouring row ([`Panels::apply_changes`]).
    gone_focus: Option<GoneFocus>,
    /// The list's focused row as it last told it, which the commands act
    /// on when no entry is selected.
    focused: Option<u64>,
    anchor: Option<u64>,
    /// The name that Gozler's own New folder or rename gives an entry in
    /// the shown folder, which the focus goes to when a row shows it.
    awaited: Option<Awaited>,
    awaited_place: Option<(Place, RowSelection)>,
    /// What Restore selection selects again (DESIGN.md: Selecting entries).
    remembered: Option<Paths>,
    /// The copy, move or delete whose sources take the place of `remembered`
    /// once the queue shows it.
    remembering: Option<OperationId>,
    /// The copy, move or delete whose unfinished entries are selected
    /// again when it ends, while nothing was selected since and the panel
    /// still shows the folder of the `navigation` it started in.
    reselect: Option<(OperationId, u64)>,
    interaction_revision: u64,
    /// The latest Go's generation; completing or refreshing its rows keeps it.
    navigation: u64,
    epoch: u64,
    calculation: CalculationState,
    pending: std::collections::VecDeque<RowChange>,
    ends: Vec<End>,
    end_revision: u64,
    observing: bool,
    native_pending: bool,
    reread: bool,
    omitted_end: Option<u64>,
    ready_update: Option<PanelUpdate>,
    retired: Retirement,
}

/// The sizes request whose answer a panel waits for.
#[derive(Debug)]
struct SizesAsked {
    generation: Generation,
    /// The names it asked for, so its answer changes only their values;
    /// `None` for the whole folder ([`Panels::ask_visible`]).
    names: Option<Arc<HashSet<Box<[u16]>>>>,
}

#[derive(Debug)]
enum CalculationState {
    Idle,
    Pending(Box<Calculation>),
    Running,
    AwaitingSelection(Box<Calculated>),
}

/// The panel's counts. Until a large selection is counted, those of the
/// selection before it, so the status line never loses the size meanwhile.
#[derive(Debug)]
enum CountState {
    Needed(Counts),
    Running(Counts),
    Ready(Counts),
}

impl CountState {
    fn counts(&self) -> Counts {
        match *self {
            CountState::Needed(counts)
            | CountState::Running(counts)
            | CountState::Ready(counts) => counts,
        }
    }
}

/// The names that an operation of this window creates in the shown folder
/// ([`Panels::await_name`], [`Panels::await_names`]). The list shows them
/// once every name shows, or once a listing started after the operation's
/// end shows some of them.
#[derive(Clone, Debug)]
struct Awaited {
    /// Shared, because each calculation gets a copy of the wait.
    names: Arc<[Name]>,
    /// The name the focus goes to; without one, the focus stays.
    focus: Option<Name>,
    /// The renamed entries were selected, so their new names are too.
    select: bool,
    /// The name of the entry it renames: while a row shows it, the rename
    /// has not happened, as when it waits for the answer to a conflict.
    from: Option<Name>,
    operation: OperationId,
    /// The moment the operation's end was seen: a listing started after it
    /// that lacks the name means the operation did not create it.
    ended: Option<u64>,
    /// Whether the name existed is decided from the command's original rows.
    origin: Option<(Arc<FolderRows>, u64)>,
}

impl Awaited {
    fn items(&self) -> usize {
        let origin = self.origin.as_ref().map_or(0, |(rows, _)| rows.items());
        origin.saturating_add(self.names.len())
    }
}

/// A focused name that a change took away, to which the focus returns when
/// a later change brings it back, as an editor's save through a temporary
/// name does: the focus and the selection stay on the same names.
#[derive(Clone, Debug)]
struct GoneFocus {
    name: Name,
    /// The row the focus was put on; a list focused on another row means
    /// the person moved the focus, which forgets the name.
    row: Option<u64>,
}

impl Panel {
    fn set_awaited(&mut self, awaited: Option<Awaited>) {
        if let Some(old) = std::mem::replace(&mut self.awaited, awaited) {
            let items = old.items();
            self.retired.push(old, items);
        }
    }

    fn new(saved: &SavedPanel) -> Panel {
        Panel {
            folder: String::new(),
            view: View::Reading,
            rows: Arc::new(FolderRows::empty(saved.sort)),
            sort: saved.sort,
            chosen: saved.columns.clone(),
            hidden: saved.hidden.clone(),
            history: saved.history.clone(),
            trail: Trail::default(),
            tabs: Tabs::new(saved),
            filter: None,
            drive_folders: HashMap::new(),
            read: None,
            sizes_asked: None,
            sized: false,
            free: None,
            quick: Quick::default(),
            selected: Arc::default(),
            counted: CountState::Ready(Counts {
                items: 0,
                selected: None,
                size: None,
            }),
            selected_count: 0,
            saved: saved.folder.clone(),
            gone_focus: None,
            focused: None,
            anchor: None,
            awaited: None,
            awaited_place: None,
            remembered: None,
            remembering: None,
            reselect: None,
            interaction_revision: 0,
            navigation: 0,
            epoch: 0,
            calculation: CalculationState::Idle,
            pending: Default::default(),
            ends: Vec::new(),
            end_revision: 0,
            observing: false,
            native_pending: false,
            reread: false,
            omitted_end: None,
            ready_update: None,
            retired: Retirement::default(),
        }
    }

    fn set_view(&mut self, view: View) {
        let mut old = std::mem::replace(&mut self.view, view);
        let items = match &mut old {
            View::Search(search) => {
                self.retired.append(search.list.take_retired());
                search.list.items()
            }
            _ => 0,
        };
        self.retired.push(old, items);
    }

    pub(crate) fn folder(&self) -> &str {
        &self.folder
    }

    pub(crate) fn view(&self) -> &View {
        &self.view
    }

    pub(crate) fn reading_generation(&self) -> Option<u64> {
        self.read.as_ref().map(|read| read.generation)
    }

    /// The folder a Go reads, while it reads: the one it opened, or else the
    /// path it asked for.
    fn going_to(&self) -> Option<&str> {
        let read = (self.read.as_ref()).filter(|read| matches!(read.kind, ReadKind::Go { .. }))?;
        Some(match &read.reached {
            Reached::Asked => &read.path,
            Reached::Opened(folder) | Reached::Listed(folder) => folder,
        })
    }

    /// Whether the rows are those of the folder that the path box names, so
    /// a command can write into it: not while a Go reads.
    pub(crate) fn lists_folder(&self) -> bool {
        matches!(self.view, View::Folder) && self.going_to().is_none()
    }

    /// Whether a Go's listing came and its rows are being worked out, so a
    /// change on the disk is in that folder and applies after them.
    fn is_arriving(&self) -> bool {
        (self.read.as_ref()).is_some_and(|read| matches!(read.reached, Reached::Listed(_)))
    }

    fn awaits_sizes(&self, generation: Generation) -> bool {
        (self.sizes_asked.as_ref()).is_some_and(|asked| asked.generation == generation)
    }

    /// The folder that `F5` and `F6` offer to copy or move to when this is
    /// the other panel: the open folder, also while it is still read; none
    /// for a search, a drive that is not ready or a folder not yet open.
    pub(crate) fn destination(&self) -> Option<&str> {
        if let Some(Read {
            reached: Reached::Opened(folder) | Reached::Listed(folder),
            ..
        }) = &self.read
        {
            return Some(folder);
        }
        match self.view {
            View::Reading | View::Folder if !self.folder.is_empty() => Some(&self.folder),
            _ => None,
        }
    }

    /// The sort the list shows: a search's order by Folder, or the panel's
    /// own.
    pub(crate) fn sort(&self) -> SortSpec {
        let by_folder = self.search().and_then(|search| search.by_folder);
        by_folder.map_or(self.sort, |dir| SortSpec {
            key: SortKey::Path,
            dir,
        })
    }

    /// The list's columns, in their order.
    pub(crate) fn columns(&self) -> Vec<PanelColumn> {
        (PanelColumn::ALL.into_iter())
            .filter(|column| self.shows(*column))
            .collect()
    }

    /// Whether the list shows `column`.
    pub(crate) fn shows(&self, column: PanelColumn) -> bool {
        if !self.can_show(column) {
            false
        } else if PanelColumn::CHOSEN.contains(&column) {
            self.chosen.contains(&column)
        } else {
            !self.hidden.contains(&column)
        }
    }

    /// Whether the list can show `column`: Folder only in a search panel,
    /// because every row of a folder panel is in the same folder.
    pub(crate) fn can_show(&self, column: PanelColumn) -> bool {
        column != PanelColumn::Folder || matches!(self.view, View::Search(_))
    }

    /// The values the rows carry besides their sizes: those a chosen column
    /// shows, and the index values a folder panel sorts by itself
    /// ([`sort_listing`]), which a search panel leaves to gozlerd.
    pub(crate) fn needs(&self) -> Needs {
        let mut needs = Needs::of(self.chosen.iter().map(|c| c.search_column()));
        if !matches!(self.view, View::Search(_)) {
            needs.writes |= matches!(self.sort.key, SortKey::Writes | SortKey::Written);
            needs.counts |= matches!(self.sort.key, SortKey::Files | SortKey::Folders);
        }
        needs
    }

    /// The path box's text: the folder a reading goes to, from the moment
    /// it starts, or the shown folder.
    pub(crate) fn path_box(&self) -> &str {
        match &self.read {
            Some(Read {
                kind: ReadKind::Go { .. },
                path,
                ..
            }) => path,
            _ => &self.folder,
        }
    }

    /// The drive button's text: the drive letter, such as `C:`, or `\\` for
    /// a share.
    pub(crate) fn drive(&self) -> String {
        drive_of(self.path_box())
    }

    pub(crate) fn free(&self) -> Option<u64> {
        self.free
    }

    /// The root of the shown folder's drive or share, such as `E:\`.
    pub(crate) fn root(&self) -> String {
        drive_root(&self.folder)
    }

    pub(crate) fn quick_text(&self) -> Option<&str> {
        self.quick.text.as_deref()
    }

    /// The text of the filter's box, while it is open.
    pub(crate) fn filter_text(&self) -> Option<&str> {
        self.filter.as_deref().map(Filter::text)
    }

    /// How many entries the folder has, while the filter leaves some out.
    pub(crate) fn filtered_from(&self) -> Option<u64> {
        self.rows.filtered_from()
    }

    /// The place in the trail that the panel shows, or that Back or Forward
    /// is going to, so pressing a key twice goes two folders.
    fn trail_at(&self) -> usize {
        match self.route() {
            Some(Route::Stop(at)) => at,
            _ => self.trail.at(),
        }
    }

    /// The folders that the shown tab showed, each once, the latest first,
    /// then those the panel remembers from before.
    pub(crate) fn visited(&self) -> Vec<&str> {
        let mut folders = self.trail.folders();
        for folder in &self.history {
            if !folders.iter().any(|kept| same_folder(kept, folder)) {
                folders.push(folder);
            }
        }
        folders
    }

    pub(crate) fn can_go(&self, way: Way) -> bool {
        way == Way::Back && self.search().is_some()
            || self.trail.next(self.trail_at(), way).is_some()
    }

    /// The tabs from the left, each with its folder.
    pub(crate) fn tabs(&self) -> Vec<(TabId, &str)> {
        let shown = match self.route() {
            Some(Route::Tab(_) | Route::NewTab | Route::Close { .. }) => self.folder.as_str(),
            _ => self.path_box(),
        };
        (self.tabs.before.iter().map(|tab| (tab.id, tab.folder())))
            .chain([(self.tabs.shown, shown)])
            .chain(self.tabs.after.iter().map(|tab| (tab.id, tab.folder())))
            .collect()
    }

    /// The shown tab, or the one whose folder is being read.
    pub(crate) fn shown_tab(&self) -> TabId {
        match self.route() {
            Some(Route::Tab(id) | Route::Close { next: id, .. }) => id,
            _ => self.tabs.shown,
        }
    }

    pub(crate) fn has_tabs(&self) -> bool {
        !self.tabs.is_single()
    }

    /// The route of the Go that reads.
    fn route(&self) -> Option<Route> {
        match self.read.as_ref()?.kind {
            ReadKind::Go { route, .. } => Some(route),
            ReadKind::Again => None,
        }
    }

    /// The name that Back focuses when it returns to the shown folder.
    fn left_name(&self) -> Option<Box<[u16]>> {
        match self.search() {
            Some(search) => search.back.clone(),
            None => Some(self.entry(self.focused?)?.name.clone()),
        }
    }

    /// The shown tab, which the panel leaves for one with `trail`.
    fn leave_tab(&mut self, trail: Trail) -> Tab {
        let left = std::mem::replace(&mut self.trail, trail);
        Tab {
            id: self.tabs.shown,
            sort: self.sort,
            // A tab left before its first folder opened keeps that folder.
            trail: match left.current() {
                Some(_) => left,
                None => Trail::new(self.saved_folder().unwrap_or_default().to_owned()),
            },
        }
    }

    /// The panel shows `folder`, which it reached by `route`. Its rows are
    /// still those of the folder it leaves.
    fn arrive(&mut self, route: Route, folder: &str) {
        if route != Route::Stay {
            let left = self.left_name();
            self.trail.leave(left);
        }
        match route {
            Route::On => self.trail.arrive(folder),
            Route::Stop(at) => self.trail.go(at, folder),
            Route::NewTab => {
                let left = self.leave_tab(Trail::new(folder.to_owned()));
                self.tabs.open(left);
            }
            Route::Tab(id) | Route::Close { next: id, .. } => {
                let left = self.leave_tab(Trail::default());
                let shown = match self.tabs.show(id, left) {
                    Ok(tab) => {
                        if let Route::Close { closed, .. } = route {
                            self.tabs.retain(|id| id != closed);
                        }
                        tab
                    }
                    Err(left) => left,
                };
                self.sort = shown.sort;
                self.trail = shown.trail;
                self.trail.settle(folder);
            }
            Route::Stay => self.trail.settle(folder),
        }
    }

    /// Makes `folder`, which the panel's Go opened, the shown one before its
    /// listing comes. The caller then empties the list.
    fn enter_opened(&mut self, folder: String) {
        if let Some(Read {
            kind: ReadKind::Go { route, .. },
            ..
        }) = &mut self.read
        {
            let route = std::mem::replace(route, Route::Stay);
            self.arrive(route, &folder);
        }
        self.folder = folder;
        self.free = None;
    }

    /// The panel's search, while it is a search panel.
    pub(crate) fn search(&self) -> Option<&PanelSearch> {
        match &self.view {
            View::Search(search) => Some(search),
            View::Reading | View::Cancelled | View::Folder | View::NotReady { .. } => None,
        }
    }

    fn search_mut(&mut self) -> Option<&mut PanelSearch> {
        match &mut self.view {
            View::Search(search) => Some(search),
            View::Reading | View::Cancelled | View::Folder | View::NotReady { .. } => None,
        }
    }

    /// Whether the list shows `..` first: a folder panel's folder that is
    /// not a drive's or a share's root; a search panel has none.
    fn has_up(&self) -> bool {
        matches!(self.view, View::Folder) && !self.folder.is_empty() && !is_root(&self.folder)
    }

    fn up_rows(&self) -> u64 {
        u64::from(self.has_up())
    }

    fn shown_len(&self) -> usize {
        self.rows.shown_len()
    }

    /// The number of rows the list shows.
    pub(crate) fn count(&self) -> u64 {
        match &self.view {
            View::Folder => self.up_rows() + self.shown_len() as u64,
            View::Search(search) => search.list.results().total(),
            View::Reading | View::Cancelled | View::NotReady { .. } => 0,
        }
    }

    fn row(&self, index: u64) -> Option<Row<'_>> {
        if !matches!(self.view, View::Folder) {
            return None;
        }
        self.rows.row(index, self.up_rows())
    }

    fn entry(&self, index: u64) -> Option<&Entry> {
        match self.row(index)? {
            Row::Entry(entry) => Some(entry),
            Row::Up | Row::Result(_) => None,
        }
    }

    /// The list's focused row as it last told it.
    pub(crate) fn focused(&self) -> Option<u64> {
        self.focused
    }

    /// The full path of `entry` in the shown folder.
    pub(crate) fn path_of(&self, name: &[u16]) -> String {
        join(&self.folder, &String::from_utf16_lossy(name))
    }

    /// The full path of the entry `name` in the shown folder as raw
    /// UTF-16, which a file operation opens, unlike [`Panel::path_of`]'s
    /// text.
    pub(crate) fn wide_path_of(&self, name: &[u16]) -> Vec<u16> {
        let mut path = wide_folder(&self.folder);
        path.extend_from_slice(name);
        path
    }

    fn row_of(&self, name: &Name) -> Option<u64> {
        if !matches!(self.view, View::Folder) {
            return None;
        }
        self.rows.row_of(name, self.up_rows())
    }

    /// Whether an entry is selected.
    pub(crate) fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    /// How many rows the list selects, as it last told them.
    pub(crate) fn selected_rows(&self) -> u64 {
        self.selected_count
    }

    /// The folder entry at `row` as an entry a command acts on.
    fn chosen_entry(&self, row: u64) -> Option<ChosenEntry> {
        let entry = self.entry(row)?;
        Some(ChosenEntry {
            path: self.wide_path_of(&entry.name),
            is_folder: entry.is_folder(),
        })
    }

    /// The first row after the chosen entries, which the focus moves to
    /// when a delete takes them; `None` when they are the last rows.
    pub(crate) fn row_after_chosen(&self) -> Option<u64> {
        let last = match self.selected.last() {
            Some(range) => range.end - 1,
            None => self.focused.filter(|row| self.entry(*row).is_some())?,
        };
        (last + 1 < self.count()).then_some(last + 1)
    }

    /// The name of the row that shows `name`, without regard to case, as
    /// New folder checks it (DESIGN.md: New folder). A row that a delete or a
    /// move takes does not show.
    pub(crate) fn shown_name(&self, name: &str) -> Option<String> {
        let name = Name::of(name.encode_utf16().collect());
        if !matches!(self.view, View::Folder) {
            return None;
        }
        let row = self.row_of(&name)?;
        self.entry(row).map(Entry::display_name)
    }

    /// What the status line counts: from the kept totals while every entry
    /// shows and none is selected, so it costs nothing in a large folder.
    /// While a large selection is counted, the last count shows. Until
    /// gozlerd first answers the sizes asked for the folder, a sum that
    /// lacks some has none, because it would call each folder unknown for
    /// the moment the reply takes.
    pub(crate) fn counts(&self) -> Counts {
        let mut counts = self.counted.counts();
        let waits = self.sizes_asked.is_some() && !self.sized;
        counts.size = counts.size.filter(|size| size.unknown == 0 || !waits);
        counts
    }

    fn select(&mut self, selected: Vec<Range<u64>>) {
        self.select_shared(selected.into());
    }

    /// Another selection, which ends what waits for the one before.
    fn select_shared(&mut self, selection: RowSelection) {
        self.interaction_revision += 1;
        self.replace_selected(selection);
        let input = Counting::new(self);
        self.counted = match work::pass(input.cost(), input, Counting::run) {
            Pass::Ready(answer) => CountState::Ready(answer.counts),
            Pass::Deferred(_) => CountState::Needed(self.counted.counts()),
        };
    }

    /// The rows that are selected now: another selection, or the same
    /// entries at their new rows.
    fn replace_selected(&mut self, selection: RowSelection) {
        self.selected_count = selection.count;
        let old = std::mem::replace(&mut self.selected, selection.positions);
        let items = old.len();
        self.retired.push(old, items);
        if let Some(old) = self.awaited_place.take() {
            let items = old.0.selected.len();
            self.retired.push(old, items);
        }
        if let Some(update) = self.ready_update.take() {
            let items = update.place.selected.len();
            self.retired.push(update, items);
        }
    }

    /// Empties the list, while it reads, its drive is not ready or it
    /// starts a search.
    fn clear(&mut self) {
        self.native_pending = false;
        self.invalidate();
        let old = std::mem::replace(&mut self.rows, Arc::new(FolderRows::empty(self.sort)));
        let items = old.items();
        self.retired.push(old, items);
        self.select(Vec::new());
        self.quick.close(&mut self.retired);
        self.filter = None;
        self.gone_focus = None;
        let ends = std::mem::take(&mut self.ends);
        self.retired.push(ends, work::INLINE_ITEMS + 1);
        self.omitted_end = None;
        self.reread = false;
        self.sized = false;
        self.anchor = None;
    }

    /// The folder `ui.json` saves: the shown one, or the saved one while
    /// the first reading has not opened.
    fn saved_folder(&self) -> Option<&str> {
        match self.folder.is_empty() {
            true => self.saved.as_deref(),
            false => Some(&self.folder),
        }
    }

    /// Records the shown folder in the panel's history and as its
    /// drive's last folder.
    fn note_folder(&mut self) {
        let key = folder_key(&self.folder);
        self.history.retain(|folder| folder_key(folder) != key);
        self.history.insert(0, self.folder.clone());
        self.history.truncate(HISTORY + 1);
        self.drive_folders
            .insert(folder_key(&drive_root(&self.folder)), self.folder.clone());
    }

    #[cfg(test)]
    pub(crate) fn keeps(&self, id: OperationId) -> bool {
        self.observing || self.rows.keeps(id)
    }

    /// Whether the rows may still change before a command can act on them:
    /// they are being worked out, or a Go reads, whose listing replaces the
    /// rows the panel still shows. Nothing acts on them then.
    pub(crate) fn rows_pending(&self) -> bool {
        self.going_to().is_some() || self.is_calculating()
    }

    pub(crate) fn is_calculating(&self) -> bool {
        !matches!(self.calculation, CalculationState::Idle)
            || self.observing
            || self.native_pending
            || !self.pending.is_empty()
            || !self.ends.is_empty()
            || self.omitted_end.is_some()
    }

    fn interaction(&self) -> Interaction {
        Interaction {
            revision: self.interaction_revision,
            selected: Arc::clone(&self.selected),
            focused: self.focused,
            anchor: self.anchor,
            gone: self.gone_focus.clone(),
            awaited: self.awaited.clone(),
        }
    }

    fn invalidate(&mut self) {
        if self.observing && self.search().is_none()
            || !matches!(self.calculation, CalculationState::Idle)
            || !self.pending.is_empty()
        {
            self.omitted_end = Some(self.omitted_end.unwrap_or(0).max(self.end_revision));
        }
        self.epoch += 1;
        match std::mem::replace(&mut self.calculation, CalculationState::Idle) {
            CalculationState::Pending(input) => {
                let items = input.items();
                self.retired.push(input, items);
            }
            CalculationState::AwaitingSelection(answer) => {
                let items = answer.items();
                self.retired.push(answer, items);
            }
            CalculationState::Idle | CalculationState::Running => {}
        }
        let pending = std::mem::take(&mut self.pending);
        self.retired.push(pending, work::INLINE_ITEMS + 1);
        if let Some(old) = self.awaited_place.take() {
            let items = old.0.selected.len();
            self.retired.push(old, items);
        }
    }

    fn input(&mut self, change: RowChange, taken: &Arc<Taken>) -> Calculation {
        let folder = match &change {
            RowChange::Listed { folder, .. } => folder.clone(),
            _ => self.folder.clone(),
        };
        self.prepare(folder, taken, Input::Change(change))
    }

    /// The calculation of `folder`'s rows from `input` and what the panel
    /// shows now. It takes the ends that wait.
    fn prepare(&mut self, folder: String, taken: &Arc<Taken>, input: Input) -> Calculation {
        Calculation {
            epoch: self.epoch,
            folder,
            before: Arc::clone(&self.rows),
            before_up: self.up_rows(),
            interaction: self.interaction(),
            taken: Arc::clone(taken),
            filter: self.filter.clone(),
            ends: std::mem::take(&mut self.ends),
            end_revision: self.end_revision,
            input,
        }
    }

    fn submit(&mut self, change: RowChange, taken: &Arc<Taken>) -> Option<PanelUpdate> {
        if self.omitted_end.is_some() && !matches!(change, RowChange::Listed { .. }) {
            let items = change.items();
            self.retired.push(change, items);
            return None;
        }
        // Batches that wait join, so a busy folder does not fill the queue
        // while its listing is worked out.
        let change = match (change, self.pending.back_mut()) {
            (RowChange::Watch(changes), Some(RowChange::Watch(last)))
                if last.len() < work::INLINE_ITEMS =>
            {
                last.extend(changes);
                return None;
            }
            (change, _) => change,
        };
        if self.native_pending
            || self.observing
            || !matches!(self.calculation, CalculationState::Idle)
            || !self.pending.is_empty()
        {
            if self.pending.len() == PENDING_ROWS {
                self.invalidate();
                self.omitted_end = Some(self.end_revision);
                self.reread = true;
                let items = change.items();
                self.retired.push(change, items);
                return None;
            }
            self.pending.push_back(change);
            return None;
        }
        let input = self.input(change, taken);
        match work::pass(input.items(), input, Calculation::run) {
            Pass::Ready(answer) => self.accept_calculated(answer, taken),
            Pass::Deferred(input) => {
                self.calculation = CalculationState::Pending(Box::new(input));
                None
            }
        }
    }

    fn accept_calculated(
        &mut self,
        mut answer: Calculated,
        taken: &Arc<Taken>,
    ) -> Option<PanelUpdate> {
        if answer.epoch != self.epoch || !Arc::ptr_eq(&answer.before, &self.rows) {
            let items = answer.items();
            self.retired.push(answer, items);
            return None;
        }
        if self.native_pending {
            self.calculation = CalculationState::AwaitingSelection(Box::new(answer));
            return None;
        }
        if self
            .omitted_end
            .is_some_and(|moment| answer.started().is_none_or(|started| started <= moment))
        {
            self.invalidate();
            let items = answer.items();
            self.retired.push(answer, items);
            self.reread = true;
            return None;
        }
        self.calculation = CalculationState::Idle;
        if self.observing
            || answer.interaction.revision != self.interaction_revision
            || answer.end_revision != self.end_revision
            || !Arc::ptr_eq(&answer.taken, taken)
            || !same_filter(answer.filter.as_ref(), self.filter.as_ref())
        {
            let input = self.prepare(answer.folder.clone(), taken, Input::Remap(Box::new(answer)));
            if self.observing {
                self.calculation = CalculationState::Pending(Box::new(input));
                return None;
            }
            match work::pass(input.items(), input, Calculation::run) {
                Pass::Ready(answer) => return self.accept_calculated(answer, taken),
                Pass::Deferred(input) => {
                    self.calculation = CalculationState::Pending(Box::new(input))
                }
            }
            return None;
        }
        let rows = answer
            .rows
            .take()
            .expect("a current answer owns its candidate");
        let before = Place {
            focused: self.focused,
            selected: Arc::clone(&self.selected),
        };
        if let Some(route) = answer.route() {
            self.arrive(route, &answer.folder);
        }
        if answer.is_other() {
            self.filter = None;
            self.sized = false;
        }
        let old = std::mem::replace(&mut self.rows, Arc::new(rows));
        let items = old.items();
        self.retired.push(old, items);
        let mut update = answer.update(before);
        if matches!(update.kind, UpdatedKind::Listed { .. }) {
            self.folder.clone_from(&answer.folder);
            self.set_view(View::Folder);
            update.read_again |= self.read.take().is_some_and(|read| read.lost);
            self.saved = None;
            self.omitted_end = None;
            self.note_folder();
        }
        self.replace_selected(answer.selected.clone());
        self.counted = CountState::Ready(answer.counts);
        self.focused = update.place.focused;
        self.anchor = answer.anchor;
        self.gone_focus = answer.interaction.gone.take();
        self.set_awaited(answer.interaction.awaited.take());
        self.awaited_place = answer.awaited_place.take();
        let items = answer.items();
        self.retired.push(answer, items);
        Some(update)
    }
}

/// The sort a click on the header of `key` asks for: the other direction of
/// the shown key, else the key's first direction, which puts the largest or
/// the newest first.
pub(crate) fn header_sort(shown: SortSpec, key: SortKey) -> SortSpec {
    if shown.key == key {
        SortSpec {
            key,
            dir: match shown.dir {
                SortDir::Asc => SortDir::Desc,
                SortDir::Desc => SortDir::Asc,
            },
        }
    } else {
        SortSpec::default_for(key)
    }
}

/// A folder's path as Windows compares names, without a trailing `\`, so two
/// spellings of one folder compare equal.
pub(super) fn folder_key(folder: &str) -> Vec<u8> {
    let mut key = Vec::new();
    fold_name_into(folder.trim_end_matches('\\').as_bytes(), &mut key);
    key
}

fn same_filter(a: Option<&Arc<Filter>>, b: Option<&Arc<Filter>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Whether `a` and `b` name the same folder, as Windows compares names.
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a) == folder_key(b)
}

/// Where a panel shows a search result: the folder that holds it, with the
/// result's name to focus, or a folder result's own folder (DESIGN.md:
/// Search in a panel).
pub(crate) fn result_place(item: &ResultItem) -> (String, Option<Box<[u16]>>) {
    if item.is_dir {
        (item.path.clone(), None)
    } else {
        (parent_of(&item.path), Some(result_name(item)))
    }
}

/// A search result's name, after the last `\` of its full path.
fn result_name(item: &ResultItem) -> Box<[u16]> {
    let wide = wide_path(item);
    let start = (wide.iter().rposition(|&unit| unit == u16::from(b'\\')))
        .map_or(0, |separator| separator + 1);
    wide[start..].into()
}

/// Whether `path` is `folder` or below it.
fn is_within(path: &str, folder: &str) -> bool {
    let path = folder_key(path);
    let folder = folder_key(folder);
    path.starts_with(&folder) && (path.len() == folder.len() || path[folder.len()] == b'\\')
}

/// The folder of `path`, a result of a search scoped to `searched`, below
/// that folder: `Projects\Accounts` for `C:\Users\me\Projects\Accounts\a.txt`
/// searched in `C:\Users\me`, and empty for a result directly in it. It
/// skips as many components as `searched` has without comparing them,
/// because gozlerd answers a scoped search only with paths below the scope;
/// a parent with fewer components, which a correct reply never gives, comes
/// back whole.
pub(crate) fn relative_folder<'p>(searched: &str, path: &'p str) -> &'p str {
    let Some(end) = path.rfind('\\') else {
        return "";
    };
    let parent = &path[..end];
    let components = |path: &str| path.split('\\').filter(|c| !c.is_empty()).count();
    let skip = components(searched);
    if components(parent) < skip {
        return parent;
    }
    let mut rest = parent;
    for _ in 0..skip {
        let trimmed = rest.trim_start_matches('\\');
        rest = trimmed.find('\\').map_or("", |at| &trimmed[at..]);
    }
    rest.trim_start_matches('\\')
}

pub(crate) fn drive_root(folder: &str) -> String {
    let mut root = folder.to_owned();
    loop {
        let parent = parent_of(&root);
        if folder_key(&parent) == folder_key(&root) {
            return parent;
        }
        root = parent;
    }
}

/// The drive button's text for `path`.
fn drive_of(path: &str) -> String {
    match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => {
            format!("{}:", char::from(letter.to_ascii_uppercase()))
        }
        [b'\\', b'\\', ..] => r"\\".to_owned(),
        _ => String::new(),
    }
}

pub(crate) fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('\\') {
        format!("{folder}{name}")
    } else {
        format!(r"{folder}\{name}")
    }
}

/// `folder` as raw UTF-16 with a `\` at its end, so an entry's raw name
/// makes the entry's path.
pub(super) fn wide_folder(folder: &str) -> Vec<u16> {
    let mut path: Vec<u16> = folder.encode_utf16().collect();
    if path.last() != Some(&u16::from(b'\\')) {
        path.push(u16::from(b'\\'));
    }
    path
}

/// `name` without its extension, which only a file has, as Keep both's
/// numbering splits it; a name that starts with its only dot has none.
pub(crate) fn stem(name: &str, is_folder: bool) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 && !is_folder => &name[..dot],
        _ => name,
    }
}

/// The name at the end of `path`.
pub(crate) fn last_name(path: &str) -> &str {
    path.trim_end_matches('\\')
        .rsplit_once('\\')
        .map_or(path, |(_, name)| name)
}

/// What the person typed in the path box, as a full path: the quotes around
/// it dropped ([`unquoted`]), environment variables expanded
/// ([`expand`]), and a relative path joined to `folder`
/// (DESIGN.md: A panel). `None` for an empty text.
pub(crate) fn typed_path(
    typed: &str,
    folder: &str,
    var: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let typed = unquoted(typed.trim());
    if typed.is_empty() {
        return None;
    }
    Some(absolute(&expand(typed, var), folder))
}

/// `typed` with each `%NAME%` that `var` knows replaced by its value, as
/// File Explorer expands environment variables.
pub(crate) fn expand(typed: &str, var: impl Fn(&str) -> Option<String>) -> String {
    let mut expanded = String::new();
    let mut rest = typed;
    while let Some(open) = rest.find('%') {
        let after = &rest[open + 1..];
        match after
            .find('%')
            .and_then(|close| var(&after[..close]).map(|value| (close, value)))
        {
            Some((close, value)) => {
                expanded.push_str(&rest[..open]);
                expanded.push_str(&value);
                rest = &after[close + 1..];
            }
            None => {
                expanded.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    expanded.push_str(rest);
    expanded
}

/// Whether `request`'s end makes a panel that shows `folder` read it again:
/// its destination is the folder or a path in it, such as a new name or a
/// created folder, also one created below a folder it created, or a source
/// is in the folder, is it or holds it (DESIGN.md: The person never waits for
/// the disk).
pub(crate) fn ends_in(request: &Request, folder: &str) -> bool {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let lands = |path: &Path| {
        let path = text(path);
        folder_key(&parent_of(&path)) == folder_key(folder) || is_within(&path, folder)
    };
    let takes = |path: &Path| {
        let path = text(path);
        folder_key(&parent_of(&path)) == folder_key(folder) || is_within(folder, &path)
    };
    match request {
        Request::Copy {
            sources,
            destination,
            ..
        }
        | Request::Move {
            sources,
            destination,
            ..
        } => {
            lands(&destination.path())
                || matches!(request, Request::Move { .. }) && sources.iter().any(|s| takes(s))
        }
        Request::Delete { sources } => sources.iter().any(|s| takes(s)),
        // A `..` left in a new path still leaves it within its real folder.
        Request::Rename { entries, .. } => entries
            .iter()
            .any(|entry| takes(&entry.path) || lands(&renamed_path(entry))),
        Request::NewFolder { path } => lands(path),
        Request::Synchronize { destination, .. } => lands(destination),
    }
}

/// The new full path of a batch rename's entry, as text: its name read from
/// the entry's folder, with any `..` left in it.
fn renamed_path(entry: &Rename) -> PathBuf {
    entry.path.parent().unwrap_or(&entry.path).join(&entry.name)
}

/// Whether `request`'s end changes a folder size that a panel showing
/// `folder` shows: a source or the destination is in or below it
/// (DESIGN.md: Folder sizes).
pub(crate) fn changes_sizes(request: &Request, folder: &str) -> bool {
    let below = |path: &Path| is_within(&path.to_string_lossy(), folder);
    match request {
        Request::Copy {
            sources,
            destination,
            ..
        }
        | Request::Move {
            sources,
            destination,
            ..
        } => below(&destination.path()) || sources.iter().any(|s| below(s)),
        Request::Delete { sources } => sources.iter().any(|s| below(s)),
        Request::Rename { entries, .. } => entries
            .iter()
            .any(|entry| below(&entry.path) || below(&renamed_path(entry))),
        Request::NewFolder { path } => below(path),
        Request::Synchronize { destination, .. } => below(destination),
    }
}

/// Both panels and what they share.
#[derive(Debug)]
pub(crate) struct Panels {
    panels: [Panel; 2],
    active: Side,
    /// Orders the ends of operations and the starts of readings, and
    /// names each reading.
    moment: u64,
    /// The entries that deletes and moves have taken, which the folder
    /// panels leave out, the search lists show struck through, and the
    /// selections leave out (DESIGN.md: The person never waits for the disk);
    /// one for all lists, Search's too, which each decide with their own kept
    /// operations.
    taken: Arc<Taken>,
    /// The drives' labels as the labels thread last read them, by letter.
    labels: HashMap<char, String>,
}

pub(crate) struct EndReceipt {
    moment: u64,
    awaited: [Option<OperationId>; 2],
}

pub(crate) struct PanelKeeps([Arc<FolderRows>; 2]);

impl PanelKeeps {
    pub(crate) fn contains(&self, id: OperationId) -> bool {
        self.0.iter().any(|rows| rows.keeps(id))
    }

    pub(crate) fn items(&self) -> usize {
        self.0.iter().map(|rows| rows.items()).sum()
    }

    pub(crate) fn matches(&self, panels: &Panels) -> bool {
        Side::BOTH
            .into_iter()
            .all(|side| Arc::ptr_eq(&self.0[side.index()], &panels.panel(side).rows))
    }
}

impl Panels {
    pub(crate) fn new(saved: &SavedPanels) -> Panels {
        Panels {
            panels: [Panel::new(&saved.left), Panel::new(&saved.right)],
            active: saved.active,
            moment: 0,
            taken: Arc::default(),
            labels: HashMap::new(),
        }
    }

    pub(crate) fn panel(&self, side: Side) -> &Panel {
        &self.panels[side.index()]
    }

    pub(crate) fn take_retired(&mut self) -> Retirement {
        let mut retired = Retirement::default();
        for panel in &mut self.panels {
            retired.append(std::mem::take(&mut panel.retired));
            if let Some(search) = panel.search_mut() {
                retired.append(search.list.take_retired());
            }
        }
        retired
    }

    pub(crate) fn take_calculation(&mut self, side: Side) -> Option<Calculation> {
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        if panel.observing || panel.native_pending {
            return None;
        }
        if matches!(panel.calculation, CalculationState::Idle)
            && let Some(change) = panel.pending.pop_front()
        {
            panel.calculation = CalculationState::Pending(Box::new(panel.input(change, &taken)));
        }
        match std::mem::replace(&mut panel.calculation, CalculationState::Running) {
            CalculationState::Pending(input) => Some(*input),
            CalculationState::AwaitingSelection(answer) => {
                Some(panel.prepare(answer.folder.clone(), &taken, Input::Remap(answer)))
            }
            other => {
                panel.calculation = other;
                None
            }
        }
    }

    pub(crate) fn accept_calculation(
        &mut self,
        side: Side,
        answer: Calculated,
    ) -> Option<PanelUpdate> {
        let taken = Arc::clone(&self.taken);
        self.panel_mut(side).accept_calculated(answer, &taken)
    }

    pub(crate) fn take_count(&mut self, side: Side) -> Option<Counting> {
        let panel = self.panel_mut(side);
        if matches!(panel.view, View::Folder)
            && !panel.rows_pending()
            && let CountState::Needed(shown) = panel.counted
        {
            panel.counted = CountState::Running(shown);
            Some(Counting::new(panel))
        } else {
            None
        }
    }

    pub(crate) fn accept_count(&mut self, side: Side, answer: Counted) -> bool {
        answer.accept(self.panel_mut(side))
    }

    pub(crate) fn take_reread(&mut self, side: Side) -> bool {
        std::mem::take(&mut self.panel_mut(side).reread)
    }

    pub(crate) fn take_update(&mut self, side: Side) -> Option<PanelUpdate> {
        self.panel_mut(side).ready_update.take()
    }

    fn panel_mut(&mut self, side: Side) -> &mut Panel {
        &mut self.panels[side.index()]
    }

    pub(crate) fn active(&self) -> Side {
        self.active
    }

    /// Makes `side` the active panel; whether it was not.
    pub(crate) fn activate(&mut self, side: Side) -> bool {
        std::mem::replace(&mut self.active, side) != side
    }

    /// Shows `column` in `side`'s list, or hides it, unless it is Name;
    /// whether the rows now lack values that it needs.
    pub(crate) fn toggle_column(&mut self, side: Side, column: PanelColumn) -> bool {
        let panel = self.panel_mut(side);
        let before = panel.needs();
        let toggled = |listed: &[PanelColumn]| -> Vec<PanelColumn> {
            (PanelColumn::ALL.into_iter())
                .filter(|c| listed.contains(c) != (*c == column))
                .collect()
        };
        if PanelColumn::CHOSEN.contains(&column) {
            panel.chosen = toggled(&panel.chosen);
        } else if column.shown_until_hidden() {
            panel.hidden = toggled(&panel.hidden);
        }
        panel.needs().exceed(before)
    }

    /// What `ui.json` saves.
    pub(crate) fn saved(&self) -> SavedPanels {
        let saved = |panel: &Panel| {
            let [tabs_before, tabs_after] = panel.tabs.saved();
            SavedPanel {
                folder: panel.saved_folder().map(str::to_owned),
                sort: panel.sort,
                history: panel.history.clone(),
                columns: panel.chosen.clone(),
                hidden: panel.hidden.clone(),
                tabs_before,
                tabs_after,
            }
        };
        SavedPanels {
            left: saved(&self.panels[0]),
            right: saved(&self.panels[1]),
            active: self.active,
        }
    }

    /// Whether [`Panels::saved`] would give `saved`, compared in place.
    pub(crate) fn saved_as(&self, saved: &SavedPanels) -> bool {
        let same = |panel: &Panel, saved: &SavedPanel| {
            panel.saved_folder() == saved.folder.as_deref()
                && panel.sort == saved.sort
                && panel.history == saved.history
                && panel.chosen == saved.columns
                && panel.hidden == saved.hidden
                && panel.tabs.saved_as(saved)
        };
        self.active == saved.active
            && same(&self.panels[0], &saved.left)
            && same(&self.panels[1], &saved.right)
    }

    fn start(&mut self, side: Side, path: String, kind: ReadKind, nearest: bool) -> ReadAsk {
        let goes = matches!(kind, ReadKind::Go { .. });
        let ask = self.start_read(side, path, kind, nearest);
        // Another folder closes the quick search box and forgets the
        // awaited name; the shown one read again keeps them, so a change
        // does not end the person's typing.
        if goes {
            let panel = self.panel_mut(side);
            panel.navigation = ask.generation;
            panel.quick.close(&mut panel.retired);
            panel.set_awaited(None);
        }
        ask
    }

    fn start_read(&mut self, side: Side, path: String, kind: ReadKind, nearest: bool) -> ReadAsk {
        self.moment += 1;
        let generation = self.moment;
        let panel = self.panel_mut(side);
        let sort = match kind {
            ReadKind::Go {
                route: Route::Tab(id) | Route::Close { next: id, .. },
                ..
            } => panel.tabs.find(id).map_or(panel.sort, |tab| tab.sort),
            _ => panel.sort,
        };
        let sizes = if folder_key(&path) == folder_key(&panel.folder) {
            ReadSizes(Some(Arc::clone(&panel.rows)))
        } else {
            ReadSizes(None)
        };
        panel.invalidate();
        panel.read = Some(Read {
            generation,
            kind,
            path: path.clone(),
            nearest,
            sort,
            reached: Reached::Asked,
            lost: false,
        });
        ReadAsk {
            generation,
            path,
            nearest,
            sort,
            sizes,
        }
    }

    /// Forgets the readings that run, whose threads the window stopped, as
    /// when Search shows.
    pub(crate) fn stop_reading(&mut self) {
        for panel in &mut self.panels {
            panel.read = None;
        }
    }

    pub(crate) fn cancel_read(&mut self, side: Side, generation: u64) -> bool {
        let panel = self.panel_mut(side);
        if panel.reading_generation() != Some(generation) {
            return false;
        }
        let read = panel.read.take().expect("the matching reading is present");
        panel.invalidate();
        let retained = matches!(panel.view, View::Folder);
        // Navigation ended the accepted folder's watch; a fresh listing restores
        // it and clears omitted end evidence. A dirty same-folder read needs Retry.
        panel.reread = retained
            && matches!(read.kind, ReadKind::Go { .. })
            && !same_folder(&read.path, &panel.folder);
        if matches!(panel.view, View::Reading)
            || retained && panel.omitted_end.is_some() && !panel.reread
        {
            if panel.folder.is_empty() {
                panel.folder = read.path;
            }
            panel.set_view(View::Cancelled);
            panel.select(Vec::new());
            panel.focused = None;
            panel.quick.close(&mut panel.retired);
            panel.filter = None;
        }
        true
    }

    /// The reading of `side` when Commander mode shows: its folder again, or
    /// the first time its saved folder, or the nearest folder above it that
    /// exists; `first` is the folder of a panel that saved none, Documents
    /// or Downloads. `None` for a search panel, whose search runs again
    /// instead.
    pub(crate) fn start_reading(
        &mut self,
        side: Side,
        first: impl FnOnce() -> String,
    ) -> Option<ReadAsk> {
        if self.panel(side).search().is_some() {
            return None;
        }
        if let Some(ask) = self.read_again(side) {
            return Some(ask);
        }
        let path = self.panel(side).saved.clone().unwrap_or_else(first);
        let kind = ReadKind::Go {
            focus: None,
            typed: false,
            route: Route::Stay,
        };
        Some(self.start(side, path, kind, true))
    }

    /// Reads the shown folder again, keeping its rows until the listing
    /// applies by name; a shown folder that was deleted gives way to the
    /// nearest folder above it. Nothing while the panel goes to another
    /// folder, whose listing is newer than any reading of this one, and
    /// nothing for a search panel.
    pub(crate) fn read_again(&mut self, side: Side) -> Option<ReadAsk> {
        let panel = self.panel(side);
        let folder = panel.folder.clone();
        if folder.is_empty() || panel.going_to().is_some() {
            return None;
        }
        let kind = match self.panel(side).view {
            View::Folder => ReadKind::Again,
            View::Reading | View::Cancelled | View::NotReady { .. } => ReadKind::Go {
                focus: None,
                typed: false,
                route: Route::Stay,
            },
            View::Search(_) => return None,
        };
        Some(self.start(side, folder, kind, true))
    }

    /// Starts again the reading of `side` that runs, with a new generation
    /// and the panel's sort, as when a drive's removal stopped it, the
    /// person sorted again or its listing was dropped; with none, reads the
    /// shown folder again. A Go stays the same navigation, so what waits
    /// for its folder still does.
    pub(crate) fn restart_reading(&mut self, side: Side) -> Option<ReadAsk> {
        match self.panel(side).read.clone() {
            Some(read) => Some(self.start_read(side, read.path, read.kind, read.nearest)),
            None => self.read_again(side),
        }
    }

    /// The watch of `side`'s reading lost changes and ended: reads the folder
    /// again, for a Go once its listing shows ([`Read::lost`]).
    pub(crate) fn lost(&mut self, side: Side) -> Option<ReadAsk> {
        if let Some(read) = &mut self.panel_mut(side).read
            && matches!(read.kind, ReadKind::Go { .. })
        {
            read.lost = true;
            return None;
        }
        self.read_again(side)
    }

    /// Sorts `side` by `sort`: the reading thread lists the folder again in
    /// that order, as it lists every folder, so a large folder is never
    /// sorted on the window's thread. The rows keep their order until the
    /// listing comes. `None` while the panel shows no folder, also for a
    /// search panel, whose search the window runs again in the new sort. A
    /// sort by path orders only a search ([`PanelSearch::by_folder`]).
    pub(crate) fn sort(&mut self, side: Side, sort: SortSpec) -> Option<ReadAsk> {
        let panel = self.panel_mut(side);
        let by_folder = (sort.key == SortKey::Path).then_some(sort.dir);
        if let Some(search) = panel.search_mut() {
            search.by_folder = by_folder;
        }
        if by_folder.is_none() {
            panel.sort = sort;
        }
        if panel.read.is_none() && !matches!(panel.view, View::Folder) {
            return None;
        }
        self.restart_reading(side)
    }

    /// Shows `path` in `side`, focusing the entry `focus` when the listing
    /// has it.
    pub(crate) fn go(&mut self, side: Side, path: String, focus: Option<Box<[u16]>>) -> ReadAsk {
        let kind = ReadKind::Go {
            focus,
            typed: false,
            route: Route::On,
        };
        self.start(side, path, kind, false)
    }

    /// Back or Forward of `side`; `None` with nowhere to go. Back leaves a
    /// search first, as in File Explorer.
    pub(crate) fn go_way(&mut self, side: Side, way: Way) -> Option<ReadAsk> {
        let panel = self.panel(side);
        if way == Way::Back && panel.search().is_some() && panel.going_to().is_none() {
            return self.leave_search(side);
        }
        let at = panel.trail.next(panel.trail_at(), way)?;
        self.go_stop(side, at)
    }

    /// Goes to `folder`, one of `side`'s visited folders; `None` when the
    /// panel shows it.
    pub(crate) fn go_visited(&mut self, side: Side, folder: &str) -> Option<ReadAsk> {
        let panel = self.panel(side);
        let current = panel.trail.stop(panel.trail_at());
        if current.is_some_and(|stop| same_folder(&stop.folder, folder)) {
            return None;
        }
        match panel.trail.find(folder) {
            Some(at) => self.go_stop(side, at),
            None => Some(self.go(side, folder.to_owned(), None)),
        }
    }

    /// Shows the folder at the place `at` of `side`'s trail, with the entry
    /// focused that was focused when the panel left it.
    fn go_stop(&mut self, side: Side, at: usize) -> Option<ReadAsk> {
        let stop = self.panel(side).trail.stop(at)?.clone();
        let kind = ReadKind::Go {
            focus: stop.focus,
            typed: false,
            route: Route::Stop(at),
        };
        Some(self.start(side, stop.folder, kind, false))
    }

    /// Opens a tab of `side` right of the shown one: with `folder`, or with
    /// the shown folder and its rows, which needs no reading, so the tab
    /// is there when this returns `None`.
    pub(crate) fn new_tab(&mut self, side: Side, folder: Option<String>) -> Option<ReadAsk> {
        let panel = self.panel_mut(side);
        let folder = match folder {
            None if panel.folder.is_empty() => return None,
            None if panel.search().is_none() => {
                let folder = panel.folder.clone();
                panel.arrive(Route::NewTab, &folder);
                // The place that Back or Forward goes to is in the trail of
                // the tab that was left.
                if let Some(Read {
                    kind: ReadKind::Go { route, .. },
                    ..
                }) = &mut panel.read
                    && matches!(route, Route::Stop(_))
                {
                    *route = Route::On;
                }
                return None;
            }
            None => panel.folder.clone(),
            Some(folder) => folder,
        };
        let kind = ReadKind::Go {
            focus: None,
            typed: false,
            route: Route::NewTab,
        };
        Some(self.start(side, folder, kind, false))
    }

    pub(crate) fn show_tab(&mut self, side: Side, id: TabId) -> Option<ReadAsk> {
        (id != self.panel(side).shown_tab()).then_some(())?;
        self.go_tab(side, id, Route::Tab(id))
    }

    /// Shows the tab right of `side`'s shown one, or left of it with
    /// `backward`; after the last tab comes the first.
    pub(crate) fn next_tab(&mut self, side: Side, backward: bool) -> Option<ReadAsk> {
        let panel = self.panel(side);
        let tabs = panel.tabs();
        let shown = panel.shown_tab();
        let at = tabs.iter().position(|(id, _)| *id == shown)?;
        let step = if backward { tabs.len() - 1 } else { 1 };
        let next = tabs[(at + step) % tabs.len()].0;
        self.show_tab(side, next)
    }

    /// Closes the tab `id` of `side`, which keeps its last one. The shown
    /// tab closes once the tab that takes its place shows; every other one
    /// is gone when this returns.
    pub(crate) fn close_tab(&mut self, side: Side, id: TabId) -> Option<ReadAsk> {
        let panel = self.panel_mut(side);
        if id == panel.tabs.shown {
            let read = Some(panel.shown_tab()).filter(|tab| *tab != id);
            let next = read.or_else(|| panel.tabs.neighbour())?;
            return self.go_tab(side, next, Route::Close { next, closed: id });
        }
        // The tab being read is about to be the shown one.
        if id != panel.shown_tab() {
            panel.tabs.retain(|tab| tab != id);
        }
        None
    }

    /// Closes every tab of `side` but `id`.
    pub(crate) fn close_others(&mut self, side: Side, id: TabId) -> Option<ReadAsk> {
        let panel = self.panel_mut(side);
        let (shown, going) = (panel.tabs.shown, panel.shown_tab());
        // A tab that is being read takes the shown one's place.
        panel
            .tabs
            .retain(|tab| tab == id || id == shown && tab == going);
        (id != shown).then_some(())?;
        let route = Route::Close {
            next: id,
            closed: shown,
        };
        self.go_tab(side, id, route)
    }

    fn go_tab(&mut self, side: Side, id: TabId, route: Route) -> Option<ReadAsk> {
        let stop = self.panel(side).tabs.find(id)?.trail.current()?.clone();
        let kind = ReadKind::Go {
            focus: stop.focus,
            typed: false,
            route,
        };
        Some(self.start(side, stop.folder, kind, true))
    }

    /// Leaves only the entries of `side`'s folder that `text` matches, or
    /// with `None` closes the filter.
    pub(crate) fn set_filter(&mut self, side: Side, text: Option<&str>) -> Option<PanelUpdate> {
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        if !matches!(panel.view, View::Folder) || panel.filter_text() == text {
            return None;
        }
        panel.quick.close(&mut panel.retired);
        panel.filter = text.map(|text| Arc::new(Filter::new(text)));
        // What runs or waits applies the filter that is set when it ends.
        if !matches!(panel.calculation, CalculationState::Idle) || !panel.pending.is_empty() {
            return None;
        }
        panel.submit(RowChange::Filter, &taken)
    }

    /// The path the person typed in `side`'s path box; `None` for an empty
    /// text.
    pub(crate) fn go_typed(
        &mut self,
        side: Side,
        typed: &str,
        var: impl Fn(&str) -> Option<String>,
    ) -> Option<ReadAsk> {
        let path = typed_path(typed, &self.panel(side).folder, var)?;
        let kind = ReadKind::Go {
            focus: None,
            typed: true,
            route: Route::On,
        };
        Some(self.start(side, path, kind, false))
    }

    /// The parent folder of `side`, with the folder it came from focused.
    pub(crate) fn go_up(&mut self, side: Side) -> Option<ReadAsk> {
        // While a Go reads, the panel still shows the folder it leaves, and
        // `Backspace` goes up from the one the person goes to.
        let panel = self.panel(side);
        let folder = panel.going_to().unwrap_or(&panel.folder).to_owned();
        if folder.is_empty() || is_root(&folder) {
            return None;
        }
        let name: Box<[u16]> = last_name(&folder).encode_utf16().collect();
        Some(self.go(side, parent_of(&folder), Some(name)))
    }

    /// `Enter` or a double-click on `row` of `side`, as in Total Commander:
    /// `..` shows the parent folder with the folder the panel came from
    /// focused, and a folder, also a search panel's, shows that folder.
    /// Settings > Search's open commands do not apply (DESIGN.md:
    /// Searching, "where Open goes").
    pub(crate) fn enter(&mut self, side: Side, row: u64) -> Entered {
        enum Target {
            Up,
            Folder(String),
            File(ChosenEntry),
        }
        let panel = self.panel(side);
        // The rows still shown while a Go reads belong to the folder it
        // leaves.
        if panel.going_to().is_some() {
            return Entered::Nothing;
        }
        let target = match self.row(side, row) {
            None => return Entered::Nothing,
            Some(Row::Up) => Target::Up,
            Some(Row::Entry(entry)) if entry.is_folder() => {
                Target::Folder(panel.path_of(&entry.name))
            }
            Some(Row::Entry(entry)) => Target::File(ChosenEntry {
                path: panel.wide_path_of(&entry.name),
                is_folder: false,
            }),
            Some(Row::Result(item)) if item.is_dir => Target::Folder(item.path.clone()),
            Some(Row::Result(item)) => Target::File(ChosenEntry::of_result(item)),
        };
        match target {
            Target::Up => self.go_up(side).map_or(Entered::Nothing, Entered::Read),
            Target::Folder(path) => Entered::Read(self.go(side, path, None)),
            Target::File(entry) => Entered::Open(entry),
        }
    }

    /// `Ctrl+Left` or `Ctrl+Right` on `row` of `side`, as in Total
    /// Commander: the panel `to` shows the row's folder, the parent folder
    /// for `..`, with the folder it came from focused, or for a file the
    /// folder that holds it, with the file focused; with no row, `side`'s
    /// folder. `None` while `side` goes to another folder, and when `to`
    /// already shows that folder or goes to it, so a file in the same panel
    /// keeps its selection.
    pub(crate) fn show_in(&mut self, side: Side, row: Option<u64>, to: Side) -> Option<ReadAsk> {
        let panel = self.panel(side);
        // The rows still shown while a Go reads belong to the folder it
        // leaves.
        if panel.going_to().is_some() {
            return None;
        }
        let (path, focus) = match row.and_then(|row| self.row(side, row)) {
            None => (panel.folder.clone(), None),
            Some(Row::Up) => (
                parent_of(&panel.folder),
                Some(last_name(&panel.folder).encode_utf16().collect()),
            ),
            Some(Row::Entry(entry)) if entry.is_folder() => (panel.path_of(&entry.name), None),
            Some(Row::Entry(entry)) => (panel.folder.clone(), Some(entry.name.clone())),
            Some(Row::Result(item)) => result_place(item),
        };
        let target = self.panel(to);
        let shown = target.going_to().unwrap_or(&target.folder);
        if path.is_empty() || target.search().is_none() && same_folder(&path, shown) {
            return None;
        }
        Some(self.go(to, path, focus))
    }

    /// The row at `index` of `side`'s list: a search panel's fetched row
    /// that no operation has taken, or a folder panel's row. `None` for a
    /// blank row.
    pub(crate) fn row(&self, side: Side, index: u64) -> Option<Row<'_>> {
        let panel = self.panel(side);
        match panel.search() {
            Some(search) => (search.list).shown_row(index, &self.taken).map(Row::Result),
            None => panel.row(index),
        }
    }

    /// The folder that files dropped on `row` of `side` go into, with the
    /// row when it is that folder's: `..` and a folder row take them, and any
    /// other place in a folder panel's list means the folder it shows.
    pub(crate) fn drop_folder(
        &self,
        side: Side,
        row: Option<u64>,
    ) -> Option<(Option<u64>, Vec<u16>)> {
        let panel = self.panel(side);
        if panel.rows_pending() {
            return None;
        }
        match row.and_then(|row| self.row(side, row)) {
            Some(Row::Up) => Some((row, parent_of(&panel.folder).encode_utf16().collect())),
            Some(Row::Entry(entry)) if entry.is_folder() => {
                Some((row, panel.wide_path_of(&entry.name)))
            }
            Some(Row::Result(item)) if item.is_dir => Some((row, wide_path(item))),
            _ if matches!(panel.view, View::Folder) => {
                Some((None, panel.folder.encode_utf16().collect()))
            }
            _ => None,
        }
    }

    pub(crate) fn search(&self, side: Side) -> Option<&PanelSearch> {
        self.panel(side).search()
    }

    pub(crate) fn search_mut(&mut self, side: Side) -> Option<&mut PanelSearch> {
        self.panel_mut(side).search_mut()
    }

    /// Makes `side` a search panel of its folder, or of the one that its Go
    /// opened, with no text yet (DESIGN.md: Search in a panel); a folder that
    /// the Go only asked for may not exist. The folder's rows, its kept
    /// operations and its reading go; the focused name stays for the way
    /// back. Returns whether it was not a search panel.
    pub(crate) fn enter_search(&mut self, side: Side) -> bool {
        if self.panel(side).search().is_some() {
            return false;
        }
        self.moment += 1;
        let generation = self.moment;
        let panel = self.panel_mut(side);
        panel.navigation = generation;
        let opened = match &panel.read {
            Some(Read {
                kind: ReadKind::Go { .. },
                reached: Reached::Opened(folder) | Reached::Listed(folder),
                ..
            }) => Some(folder.clone()),
            _ => None,
        };
        let back = match opened {
            Some(folder) => {
                panel.enter_opened(folder);
                // The focused name is of the folder that the panel left.
                None
            }
            None => (panel.focused)
                .and_then(|row| panel.entry(row))
                .map(|entry| entry.name.clone()),
        };
        if panel.folder.is_empty() {
            // Before the first listing: the folder being read.
            if let Some(path) =
                (panel.read.as_ref().map(|read| read.path.clone())).or_else(|| panel.saved.clone())
            {
                panel.folder = path;
            }
        }
        panel.clear();
        panel.read = None;
        panel.sizes_asked = None;
        panel.set_awaited(None);
        panel.focused = None;
        panel.set_view(View::Search(Box::new(PanelSearch {
            list: SearchList::new(),
            look_in: LookIn::ThisFolder,
            by_folder: None,
            back,
        })));
        true
    }

    /// Leaves `side`'s search: the searched folder opens again, with the
    /// row focused that was focused before the search, or the nearest
    /// folder above it that exists. The results show until it opens.
    /// `None` when the panel does not search.
    pub(crate) fn leave_search(&mut self, side: Side) -> Option<ReadAsk> {
        let panel = self.panel(side);
        let search = panel.search()?;
        let kind = ReadKind::Go {
            focus: search.back.clone(),
            typed: false,
            route: Route::Stay,
        };
        let folder = panel.folder.clone();
        Some(self.start(side, folder, kind, true))
    }

    /// `Esc` in `side`'s list, after the quick search box was closed: it
    /// clears a selection first, and only with nothing selected leaves the
    /// search (DESIGN.md: Search in a panel).
    pub(crate) fn leave_on_escape(&mut self, side: Side, selected: bool) -> Option<ReadAsk> {
        if selected {
            return None;
        }
        self.leave_search(side)
    }

    /// The drive menu's choice of `root`, such as `D:\`: the folder the
    /// panel last showed on that drive in this session, or its root; the
    /// drive the panel already shows goes to its root.
    pub(crate) fn go_drive(&mut self, side: Side, root: &str) -> ReadAsk {
        let panel = self.panel(side);
        let key = folder_key(root);
        let path = if folder_key(&drive_root(&panel.folder)) == key {
            root.to_owned()
        } else {
            panel
                .drive_folders
                .get(&key)
                .cloned()
                .unwrap_or_else(|| root.to_owned())
        };
        self.go(side, path, None)
    }

    /// Applies the reading thread's `event` for `side`, whose list has the
    /// focus on `focused`.
    pub(crate) fn accept_read(
        &mut self,
        side: Side,
        event: ReadEvent,
        focused: Option<u64>,
    ) -> ReadAccepted {
        self.accepted(side, |panels| panels.apply_read(side, event, focused))
    }

    /// The listing of the folder that `side`'s Go opened has not come soon
    /// after it opened: the panel shows that folder, reading, without rows
    /// (DESIGN.md: A panel).
    pub(crate) fn show_reading(&mut self, side: Side) -> ReadAccepted {
        self.accepted(side, |panels| {
            let panel = panels.panel_mut(side);
            let Some(Read {
                reached: Reached::Opened(folder),
                ..
            }) = panel.read.clone()
            else {
                return ReadChange::Stale;
            };
            panel.enter_opened(folder);
            panel.set_view(View::Reading);
            panel.clear();
            ReadChange::Cleared
        })
    }

    /// The change `apply` makes to `side`, and whether it ended the panel's
    /// search.
    fn accepted(
        &mut self,
        side: Side,
        apply: impl FnOnce(&mut Self) -> ReadChange,
    ) -> ReadAccepted {
        let searched = self.search(side).is_some();
        let change = apply(self);
        ReadAccepted {
            change,
            search_ended: searched && self.search(side).is_none(),
        }
    }

    fn apply_read(&mut self, side: Side, event: ReadEvent, focused: Option<u64>) -> ReadChange {
        let generation = match &event {
            ReadEvent::Opened { generation, .. }
            | ReadEvent::Listed { generation, .. }
            | ReadEvent::Failed { generation, .. } => *generation,
        };
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        let Some(read) = panel.read.clone().filter(|r| r.generation == generation) else {
            let items = match &event {
                ReadEvent::Listed { entries, .. } => entries.len(),
                _ => 0,
            };
            panel.retired.push(event, items);
            return ReadChange::Stale;
        };
        match event {
            ReadEvent::Opened { folder, .. } => match read.kind {
                ReadKind::Go { .. } => {
                    if let Some(read) = &mut panel.read {
                        read.reached = Reached::Opened(folder);
                    }
                    ReadChange::Opened
                }
                ReadKind::Again => ReadChange::Stale,
            },
            ReadEvent::Listed {
                folder,
                entries,
                focus,
                ..
            } => {
                if panel
                    .omitted_end
                    .is_some_and(|moment| read.generation <= moment)
                {
                    let items = entries.len();
                    panel.retired.push(entries, items);
                    panel.reread = true;
                    return ReadChange::Pending;
                }
                // This listing has what was dropped before it, so the
                // changes after it count again.
                panel.omitted_end = None;
                if let Some(read) = &mut panel.read
                    && matches!(read.kind, ReadKind::Go { .. })
                {
                    read.reached = Reached::Listed(folder.clone());
                }
                let same = matches!((&read.kind, &panel.view), (ReadKind::Again, View::Folder))
                    && folder_key(&folder) == folder_key(&panel.folder);
                let focus = match &read.kind {
                    ReadKind::Go { focus: wanted, .. } => focus.or_else(|| wanted.clone()),
                    ReadKind::Again => focus,
                };
                panel.focused = focused;
                let change = RowChange::Listed {
                    folder,
                    entries,
                    read,
                    same,
                    focus,
                };
                match panel.submit(change, &taken) {
                    Some(update) => ReadChange::Listed {
                        place: update.place,
                        again: matches!(update.kind, UpdatedKind::Listed { again: true }),
                        stale: update.read_again,
                    },
                    None => ReadChange::Pending,
                }
            }
            ReadEvent::Failed {
                path,
                failure,
                reason,
                ..
            } => {
                panel.read = None;
                // A folder that cannot be opened is no state of the panel
                // (DESIGN.md: A panel): it stays where it was, with its rows,
                // its search, or another folder that reads or is not ready,
                // which the window reads again. Only the shown folder itself,
                // or the first one, is not ready.
                let elsewhere = matches!(panel.view, View::Folder | View::Search(_))
                    || !panel.folder.is_empty() && read.path != panel.folder;
                match read.kind {
                    ReadKind::Go { typed, .. } if elsewhere => ReadChange::Refused {
                        path,
                        failure,
                        reason,
                        typed,
                    },
                    _ => {
                        panel.set_view(View::NotReady {
                            drive: drive_root(&read.path),
                        });
                        if panel.folder.is_empty() {
                            panel.folder = read.path;
                        }
                        panel.clear();
                        ReadChange::Cleared
                    }
                }
            }
        }
    }

    /// The shown drive of `side` is gone, as Windows said when it removed
    /// it. A panel that was going to another folder shows that folder's
    /// drive, whose watch Windows named, and Retry reads that folder.
    /// Returns whether the panel searched until now, which ends its search,
    /// as [`ReadAccepted::search_ended`] says.
    pub(crate) fn drive_removed(&mut self, side: Side) -> bool {
        let panel = self.panel_mut(side);
        let searched = panel.search().is_some();
        if let Some(Read {
            kind: ReadKind::Go { route, .. },
            path,
            ..
        }) = panel.read.take()
        {
            panel.arrive(route, &path);
            panel.folder = path;
        }
        panel.set_view(View::NotReady {
            drive: drive_root(&panel.folder),
        });
        panel.clear();
        searched
    }

    /// Captures the folder and selection that a selection rule acts on; a
    /// later interaction invalidates its answer.
    pub(crate) fn select_matching(
        &self,
        side: Side,
        matcher: Matcher,
        change: Change,
        kinds: Kinds,
    ) -> Option<Selecting> {
        let panel = self.panel(side);
        if !matches!(panel.view, View::Folder) || panel.rows_pending() {
            return None;
        }
        Some(Selecting::new(panel, matcher, change, kinds))
    }

    /// What `matches` names in `side`'s folder: the focused entry's
    /// extension, name or folder, or what Restore selection selects again.
    /// `None` without them, and for a typed mask, which the dialog gives.
    pub(crate) fn matcher(&self, side: Side, matches: Matches) -> Option<Matcher> {
        let panel = self.panel(side);
        let focused = || {
            let entry = panel.entry(panel.focused?)?;
            let mut name = Vec::new();
            gozler_core::wtf8::from_utf16(&entry.name, &mut name);
            Some((name, entry.is_folder()))
        };
        Some(match matches {
            Matches::Mask | Matches::MaskOfExtension => return None,
            // A folder panel's entries are all in its folder.
            Matches::Every | Matches::Folder => Matcher::Every,
            Matches::Extension => {
                let (name, folder) = focused()?;
                Matcher::Extension(gozler_core::query::extension(&name, folder).map(fold))
            }
            Matches::Stem => {
                let (name, folder) = focused()?;
                Matcher::Stem(fold(selecting::stem_of(&name, folder)))
            }
            Matches::Name => Matcher::Name(fold(&focused()?.0)),
            Matches::Remembered => Matcher::Paths(panel.remembered.clone()?),
        })
    }

    /// The focused entry's extension, which Select by extension… types in
    /// its box; `None` for a name without one.
    pub(crate) fn focused_extension(&self, side: Side) -> Option<String> {
        Some(self.focused_entry(side)?.extension()).filter(|extension| !extension.is_empty())
    }

    /// The focused row's entry in a panel that lists a folder; `None` on
    /// `..` and in a search panel.
    pub(crate) fn focused_entry(&self, side: Side) -> Option<&Entry> {
        let panel = self.panel(side);
        panel.entry(panel.focused?)
    }

    /// Restore selection selects `paths` again in `side` from now on.
    pub(crate) fn remember(&mut self, side: Side, paths: Paths) {
        let panel = self.panel_mut(side);
        let old = panel.remembered.replace(paths);
        panel.retired.push(old, work::INLINE_ITEMS + 1);
        panel.remembering = None;
    }

    /// Restore selection selects the sources of `operation`, which was just
    /// submitted, in `side` as soon as the queue shows it
    /// ([`Panels::accept_sources`]).
    pub(crate) fn remember_sources(&mut self, side: Side, operation: OperationId) {
        self.panel_mut(side).remembering = Some(operation);
    }

    /// Remembers the sources that a panel waits for, once `request_of` has
    /// the request of their operation. The queue holds the only copy, because
    /// it can have 100,000 paths.
    pub(crate) fn accept_sources(
        &mut self,
        request_of: impl Fn(OperationId) -> Option<Arc<Request>>,
    ) {
        for side in Side::BOTH {
            let request = self.panel(side).remembering.and_then(&request_of);
            if let Some(request) = request {
                self.remember(side, Paths::Sources(request));
            }
        }
    }

    pub(crate) fn remembers(&self, side: Side) -> bool {
        self.panel(side).remembered.is_some()
    }

    /// `operation`, a copy, move or delete of `side`'s entries, was just
    /// submitted, and the selection cleared: its unfinished entries are
    /// selected again when it ends ([`Panels::reselect`]).
    pub(crate) fn reselect_after(&mut self, side: Side, operation: OperationId) {
        let panel = self.panel_mut(side);
        panel.reselect = Some((operation, panel.navigation));
    }

    /// The operation whose unfinished entries `side` selects again when it
    /// ends, while the panel still shows the folder it started in and
    /// nothing was selected there since (DESIGN.md: Selecting entries).
    pub(crate) fn reselect(&self, side: Side) -> Option<OperationId> {
        let panel = self.panel(side);
        let (operation, navigation) = panel.reselect?;
        (navigation == panel.navigation
            && matches!(panel.view, View::Folder)
            && panel.selected.is_empty())
        .then_some(operation)
    }

    /// `side` selects no ended operation's entries again.
    pub(crate) fn forget_reselect(&mut self, side: Side) {
        self.panel_mut(side).reselect = None;
    }

    pub(crate) fn accept_matching(&mut self, side: Side, answer: Selected) -> Option<Place> {
        answer
            .accept(self.panel_mut(side))
            .then(|| self.place(side))
    }

    /// The list's selected rows, as it tells them; whether they changed.
    pub(crate) fn set_selected(&mut self, side: Side, selected: RowSelection) -> bool {
        let panel = self.panel_mut(side);
        if selected.count > 0 {
            // The person selected something since the operation started.
            panel.reselect = None;
        }
        let changed = panel.selected_count != selected.count
            || selected.positions.len() > work::INLINE_ITEMS
            || panel.selected.as_ref() != selected.positions.as_ref();
        if changed {
            panel.select_shared(selected);
            panel.quick.invalidate();
        }
        changed
    }

    pub(crate) fn native_selection_pending(&mut self, side: Side, pending: bool) {
        self.panel_mut(side).native_pending = pending;
    }

    pub(crate) fn selected_count(&self, side: Side) -> u64 {
        self.panel(side).selected_count
    }

    pub(crate) fn place(&self, side: Side) -> Place {
        let panel = self.panel(side);
        Place {
            focused: panel.focused,
            selected: Arc::clone(&panel.selected),
        }
    }

    /// The list's focused row, as it tells it.
    pub(crate) fn set_focused(&mut self, side: Side, focused: Option<u64>) {
        let panel = self.panel_mut(side);
        if panel.focused != focused {
            panel.focused = focused;
            panel.interaction_revision += 1;
            panel.quick.invalidate();
            if let Some(old) = panel.awaited_place.take() {
                let items = old.0.selected.len();
                panel.retired.push(old, items);
            }
        }
    }

    pub(crate) fn anchor(&self, side: Side) -> Option<u64> {
        self.panel(side).anchor
    }

    pub(crate) fn set_anchor(&mut self, side: Side, anchor: Option<u64>) {
        let panel = self.panel_mut(side);
        if panel.anchor != anchor {
            panel.anchor = anchor;
            panel.interaction_revision += 1;
        }
    }

    /// How many entries `side`'s file commands act on
    /// ([`Panels::chosen_source`]), without a pass over them: none while a search
    /// panel's selection is read.
    pub(crate) fn chosen_count(&self, side: Side) -> usize {
        let panel = self.panel(side);
        if panel.rows_pending() {
            return 0;
        }
        match (panel.search(), panel.selected.as_slice()) {
            (None, []) => usize::from(self.focused(side).is_some()),
            (None, _) => panel.selected_count as usize,
            (Some(search), _) => search.list.selection().files().map_or(0, <[_]>::len),
        }
    }

    /// The entries a file command of `side` acts on: the selected ones,
    /// else the focused one; never `..` (DESIGN.md: Selecting entries). A
    /// search panel's selected results once they are read, and none while they
    /// are.
    pub(crate) fn chosen_source(&self, side: Side) -> Option<super::open::Entries> {
        let panel = self.panel(side);
        if panel.rows_pending() {
            return None;
        }
        match panel.search() {
            None => Some(super::open::Entries::Panel(PanelEntries {
                rows: Arc::clone(&panel.rows),
                selected: Arc::clone(&panel.selected),
                focused: panel.focused,
                folder: panel.folder.clone(),
                up: panel.up_rows(),
            })),
            Some(search) => {
                (search.list.selection().shared_files()).map(super::open::Entries::Results)
            }
        }
    }

    pub(crate) fn command_place(&self, side: Side) -> CommandPlace {
        let panel = self.panel(side);
        CommandPlace {
            side,
            navigation: panel.navigation,
            interaction: panel.interaction_revision,
        }
    }

    pub(crate) fn navigation(&self, side: Side) -> u64 {
        self.panel(side).navigation
    }

    /// Whether the panel of `place` still shows its folder with the
    /// selection and the focus that the person left there. A change of the
    /// rows, which keeps both on their entries, leaves it current.
    pub(crate) fn place_is_current(&self, place: CommandPlace) -> bool {
        let panel = self.panel(place.side);
        place.navigation == panel.navigation && place.interaction == panel.interaction_revision
    }

    /// The focused entry of `side`, which View opens; never `..` or a blank
    /// row.
    pub(crate) fn focused(&self, side: Side) -> Option<ChosenEntry> {
        let panel = self.panel(side);
        if panel.rows_pending() {
            return None;
        }
        let row = panel.focused?;
        match self.row(side, row)? {
            Row::Up => None,
            Row::Entry(_) => panel.chosen_entry(row),
            Row::Result(item) => Some(ChosenEntry::of_result(item)),
        }
    }

    /// The row of `side` that shows the entry `path`: any row of a folder
    /// panel, but only the focused one of a search panel, whose rows have no
    /// index by name.
    pub(crate) fn row_showing(&self, side: Side, path: &[u16]) -> Option<u64> {
        let panel = self.panel(side);
        if self.focused(side).is_some_and(|entry| entry.path == path) {
            return panel.focused;
        }
        let name = path.strip_prefix(panel.wide_path_of(&[]).as_slice())?;
        panel.row_of(&Name::of(name.iter().copied().collect()))
    }

    /// Whether `row` of `side` can be selected: a folder panel's entry,
    /// not `..`; any search panel row that no delete or move took. A row
    /// whose chunk has not arrived is selectable, because the selection is
    /// its position.
    pub(crate) fn selectable(&self, side: Side, row: u64) -> bool {
        let panel = self.panel(side);
        match panel.search() {
            None => panel.entry(row).is_some(),
            Some(search) => row < panel.count() && !search.list.row_taken(row, &self.taken),
        }
    }

    /// The operation `operation` gives an entry of `side`'s folder the name
    /// `name`, renaming the entry `from` if it is a rename: the focus goes
    /// to it when a row shows it and none shows `from`, and with `select` it
    /// is selected, because Gozler's own rename keeps the selection on the
    /// renamed entry, which a rename by another program does not. Another
    /// folder, or a listing after the operation's end without the name or
    /// still with `from`, forgets it. A name that a row shows exactly now
    /// is awaited only for a rename that may replace it: otherwise the
    /// operation does not create it, as when a move goes into a folder of
    /// that name.
    pub(crate) fn await_name(
        &mut self,
        side: Side,
        name: &str,
        from: Option<&str>,
        select: bool,
        operation: OperationId,
    ) {
        // A search panel shows no folder in which the name could show.
        if self.panel(side).search().is_some() {
            return;
        }
        let name = Name::of(name.encode_utf16().collect());
        let from = from.map(|from| Name::of(from.encode_utf16().collect()));
        let panel = self.panel(side);
        let origin = Some((Arc::clone(&panel.rows), panel.up_rows()));
        self.wait_for(
            side,
            Awaited {
                names: Arc::from([name.clone()]),
                focus: Some(name),
                select,
                from,
                operation,
                ended: None,
                origin,
            },
        );
    }

    /// Selects `names`, the new names of a batch rename's entries in
    /// `side`'s folder, and focuses `focus` among them, once rows show them
    /// (DESIGN.md: Multi-Rename). It keeps the rows selected now, so the
    /// caller clears them first. `ended` says that the batch has
    /// ended, so a listing started from now on that lacks a name means the
    /// batch did not give it. The rows usually show the names already, so
    /// the caller shows the update this returns, as for any calculation.
    #[must_use = "the update selects the names that the rows show already"]
    pub(crate) fn await_names(
        &mut self,
        side: Side,
        names: &[String],
        focus: Option<&str>,
        operation: OperationId,
        ended: bool,
    ) -> Option<PanelUpdate> {
        if self.panel(side).search().is_some() || names.is_empty() {
            return None;
        }
        let name = |name: &str| Name::of(name.encode_utf16().collect());
        let ended = ended.then_some(self.moment);
        self.wait_for(
            side,
            Awaited {
                names: names.iter().map(|each| name(each)).collect(),
                focus: focus.map(name),
                select: true,
                from: None,
                operation,
                ended,
                // A new name that a row shows now belongs to an entry the
                // batch renames away, as in a swap.
                origin: None,
            },
        )
    }

    fn wait_for(&mut self, side: Side, awaited: Awaited) -> Option<PanelUpdate> {
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        panel.set_awaited(Some(awaited));
        panel.interaction_revision += 1;
        panel.quick.invalidate();
        panel.submit(RowChange::Await, &taken)
    }

    /// The place that shows `side`'s awaited name, once a row shows it,
    /// after its list showed a change or a listing; it is then forgotten.
    /// `None` while no row shows it.
    pub(crate) fn show_awaited(&mut self, side: Side) -> Option<Place> {
        let panel = self.panel_mut(side);
        if panel.rows_pending() {
            return None;
        }
        let (place, selected) = panel.awaited_place.take()?;
        panel.set_awaited(None);
        panel.gone_focus = None;
        panel.select_shared(selected);
        panel.focused = place.focused;
        panel.quick.invalidate();
        Some(place)
    }

    /// Applies the watching thread's `changes` to `side`, whose list has
    /// the focus on `focused`, by name: the focus and the selection stay on
    /// their names, and when the focused entry goes, also by a rename, the
    /// focus moves to the next row. The panel remembers the name that went
    /// until the person moves the focus or the panel reads a folder, and the
    /// focus returns to it when a change brings it back. Returns the new
    /// place, and whether the panel must read its folder again, because a
    /// change named an entry by a short name that no row has. `None` while
    /// they wait for other rows to be worked out, and while the panel shows
    /// no folder.
    pub(crate) fn apply_changes(
        &mut self,
        side: Side,
        changes: Vec<FolderChange>,
        focused: Option<u64>,
    ) -> Option<(Place, bool)> {
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        if matches!(panel.view, View::Folder) {
            panel.focused = focused;
        } else if !panel.is_arriving() {
            let items = changes.len();
            panel.retired.push(changes, items);
            return None;
        }
        panel
            .submit(RowChange::Watch(changes), &taken)
            .map(|update| (update.place, update.read_again))
    }

    /// The ended operations `ended`, each with its request, which each
    /// folder panel keeps when its end makes it read its folder again; a
    /// search panel's list decides for itself ([`SearchList::accept_end`]).
    /// Returns what each panel that they changed does.
    #[cfg(test)]
    pub(crate) fn operations_ended(
        &mut self,
        ended: Arc<super::search_list::Ended>,
        has_ended: impl Fn(OperationId) -> bool,
    ) -> Vec<PanelFollow> {
        let receipt = self.observe_operations();
        self.accept_operations(receipt, Some(ended), has_ended)
    }

    pub(crate) fn kept_rows(&self) -> PanelKeeps {
        PanelKeeps(std::array::from_fn(|at| Arc::clone(&self.panels[at].rows)))
    }

    pub(crate) fn observe_operations(&mut self) -> EndReceipt {
        self.moment += 1;
        let moment = self.moment;
        let awaited = std::array::from_fn(|at| {
            self.panels[at]
                .awaited
                .as_ref()
                .map(|awaited| awaited.operation)
        });
        for panel in &mut self.panels {
            panel.observing = true;
            panel.end_revision = moment;
        }
        EndReceipt { moment, awaited }
    }

    pub(crate) fn accept_operations(
        &mut self,
        receipt: EndReceipt,
        ended: Option<Arc<super::search_list::Ended>>,
        has_ended: impl Fn(OperationId) -> bool,
    ) -> Vec<PanelFollow> {
        let moment = receipt.moment;
        let taken = Arc::clone(&self.taken);
        let mut out = Vec::new();
        for side in Side::BOTH {
            let panel = self.panel_mut(side);
            panel.observing = false;
            let Some(ended) = &ended else {
                continue;
            };
            // Command intent must keep its acknowledgment when a row candidate is discarded.
            if let Some(awaited) = &mut panel.awaited
                && awaited.ended.is_none()
                && receipt.awaited[side.index()] == Some(awaited.operation)
                && has_ended(awaited.operation)
            {
                awaited.ended = Some(moment);
                panel.interaction_revision += 1;
            }
            if panel.folder.is_empty() || panel.search().is_some() {
                continue;
            }
            panel.end_revision = moment;
            let cancelled = matches!(panel.view, View::Cancelled) && panel.read.is_none();
            if panel.omitted_end.is_some() || cancelled {
                panel.omitted_end = Some(moment);
                panel.reread = !cancelled;
                continue;
            }
            if panel.ends.len() == PENDING_ROWS {
                panel.invalidate();
                let ends = std::mem::take(&mut panel.ends);
                panel.retired.push(ends, work::INLINE_ITEMS + 1);
                panel.omitted_end = Some(moment);
                panel.reread = true;
                continue;
            }
            panel.ends.push(End {
                moment,
                evidence: Arc::clone(ended),
            });
            if !matches!(panel.calculation, CalculationState::Idle) || !panel.pending.is_empty() {
                continue;
            }
            if let Some(update) = panel.submit(RowChange::Ended, &taken)
                && (update.read_again || update.sizes)
            {
                out.push(PanelFollow {
                    side,
                    read_again: update.read_again,
                    sizes: update.sizes,
                });
            }
        }
        out
    }

    /// The entries that deletes and moves have taken, for every list.
    pub(crate) fn taken(&self) -> &Arc<Taken> {
        &self.taken
    }

    /// Whether either panel keeps the ended operation `id`.
    #[cfg(test)]
    pub(crate) fn keep(&self, id: OperationId) -> bool {
        self.panels.iter().any(|panel| panel.keeps(id))
    }

    /// The taken entries changed: each folder panel's rows show without
    /// them, and each search panel's selection loses them. `focused` are
    /// the lists' focused rows, by side.
    pub(super) fn set_taken(
        &mut self,
        taken: Arc<Taken>,
        focused: [Option<u64>; 2],
    ) -> [TakenRows; 2] {
        self.taken = taken;
        let taken = Arc::clone(&self.taken);
        Side::BOTH.map(|side| {
            let panel = self.panel_mut(side);
            if let Some(search) = panel.search_mut() {
                return TakenRows::Search {
                    deselect: search.list.deselect(),
                };
            }
            if !matches!(panel.view, View::Folder) {
                return TakenRows::Folder(Place::default());
            }
            panel.focused = focused[side.index()];
            if !matches!(panel.calculation, CalculationState::Idle) || !panel.pending.is_empty() {
                return TakenRows::Pending;
            }
            match panel.submit(RowChange::Filter, &taken) {
                Some(update) => TakenRows::Folder(update.place),
                None => TakenRows::Pending,
            }
        })
    }

    /// The request for `side`'s folder sizes: every direct subfolder of
    /// its folder, from gozlerd (DESIGN.md: Folder sizes).
    pub(crate) fn ask_sizes(&mut self, side: Side, generation: Generation) -> Option<Ask> {
        let panel = self.panel_mut(side);
        let needs = panel.needs();
        // Folders come first, so the first entry says whether any is one.
        let first = panel.rows.entries().first();
        if !matches!(panel.view, View::Folder)
            || !first.is_some_and(|entry| entry.is_folder() || needs.writes)
        {
            panel.sizes_asked = None;
            return None;
        }
        let text = if needs.writes {
            "folder: | writes:>0"
        } else {
            "folder:"
        };
        let ask = size_query(&panel.folder, text, needs)?;
        panel.sizes_asked = Some(SizesAsked {
            generation,
            names: None,
        });
        Some(Ask::FolderSizes(side, ask))
    }

    /// The live refresh's request for `side`'s rows `visible` (DESIGN.md:
    /// Folder sizes): gozlerd's values of the entries on screen again, each
    /// asked by its name, so the request reads only the folder's own entries
    /// and its answer carries no row the screen does not show. A file is
    /// asked only while a column or the sort shows its writes, because its
    /// size and dates come from the disk. `None` while the panel shows no
    /// folder, a sizes request waits, or no entry on screen has a value
    /// from gozlerd.
    pub(crate) fn ask_visible(
        &mut self,
        side: Side,
        visible: Range<u64>,
        generation: Generation,
    ) -> Option<Ask> {
        let panel = self.panel_mut(side);
        if !matches!(panel.view, View::Folder) || panel.sizes_asked.is_some() {
            return None;
        }
        let needs = panel.needs();
        let names: HashSet<Box<[u16]>> = visible
            .filter_map(|row| panel.entry(row))
            .filter(|entry| entry.is_folder() || needs.writes)
            .take(VISIBLE_NAMES)
            .map(|entry| entry.name.clone())
            .collect();
        if names.is_empty() {
            return None;
        }
        // A Windows name holds no `"` and no `|`, so quotes keep it whole.
        let text = (names.iter())
            .map(|name| format!("wfn:\"{}\"", String::from_utf16_lossy(name)))
            .collect::<Vec<_>>()
            .join(" | ");
        let ask = size_query(&panel.folder, &text, needs)?;
        panel.sizes_asked = Some(SizesAsked {
            generation,
            names: Some(Arc::new(names)),
        });
        Some(Ask::FolderSizes(side, ask))
    }

    /// gozlerd's answer to `side`'s folder sizes: each subfolder's size,
    /// matched to the rows by name, exactly first, then without regard to
    /// case, as NTFS compares names. Sizes and their resulting order publish
    /// together, so a later change inserts by the new order. An answer for
    /// the entries on screen that changes no value publishes nothing,
    /// because new rows cost a pass over the whole folder and end a
    /// selection rule that runs, and a live refresh often finds nothing new.
    /// Whether it was the answer the panel waits for.
    pub(crate) fn accept_sizes(
        &mut self,
        side: Side,
        generation: Generation,
        outcome: Outcome,
    ) -> bool {
        let taken = Arc::clone(&self.taken);
        let panel = self.panel_mut(side);
        // Once another folder's listing came, the answer would apply to its
        // rows. The request stays the one the panel waits for, so the line
        // calls no size unknown before the listing shows and asks again.
        if !panel.awaits_sizes(generation)
            || panel.is_arriving()
            || !matches!(panel.view, View::Folder)
        {
            let items = outcome.items();
            panel.retired.push(outcome, items);
            return false;
        }
        let names = panel.sizes_asked.take().and_then(|asked| asked.names);
        // Only an answer for the whole folder tells which folders gozlerd
        // has no size for.
        panel.sized |= names.is_none();
        // A failure says nothing about the sizes, so the shown ones stay.
        let rows = match outcome {
            Outcome::Rows(chunk) => chunk.rows,
            failed => {
                let items = failed.items();
                panel.retired.push(failed, items);
                return true;
            }
        };
        // While rows are worked out, the shown ones are not the newest.
        let unchanged = names
            .as_deref()
            .is_some_and(|names| !panel.is_calculating() && !panel.rows.sizes_change(&rows, names));
        if unchanged {
            let items = rows.len();
            panel.retired.push(rows, items);
            return true;
        }
        let sizes = RowChange::Sizes { rows, names };
        if let Some(update) = panel.submit(sizes, &taken) {
            panel.ready_update = Some(update);
        }
        true
    }

    pub(crate) fn expire_sizes(&mut self, side: Side, generation: Generation) -> bool {
        let panel = self.panel_mut(side);
        if !panel.awaits_sizes(generation) {
            return false;
        }
        panel.sizes_asked = None;
        true
    }

    pub(crate) fn set_free(&mut self, side: Side, folder: &str, free: Option<u64>) -> bool {
        let panel = self.panel_mut(side);
        if folder_key(folder) != folder_key(&panel.folder) {
            return false;
        }
        panel.free = free;
        true
    }

    pub(crate) fn set_label(&mut self, letter: char, label: String) {
        self.labels.insert(letter, label);
    }

    /// The drive menu's drive item for `letter`: "&C:  Windows", or "&C:"
    /// while its label is unknown or empty.
    pub(crate) fn drive_label(&self, letter: char) -> String {
        match self.labels.get(&letter).filter(|label| !label.is_empty()) {
            Some(label) => format!("&{letter}:  {label}"),
            None => format!("&{letter}:"),
        }
    }

    /// Closes the quick search box; whether it was open.
    pub(crate) fn close_quick(&mut self, side: Side) -> bool {
        let panel = self.panel_mut(side);
        panel.quick.close(&mut panel.retired)
    }
}

/// What `ui.json` saves of the panels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedPanels {
    #[serde(default, deserialize_with = "or_default")]
    pub(crate) left: SavedPanel,
    #[serde(default, deserialize_with = "or_default")]
    pub(crate) right: SavedPanel,
    #[serde(default, deserialize_with = "or_default")]
    pub(crate) active: Side,
}

#[cfg(test)]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "a selection is a list of row ranges"
)]
pub(crate) mod tests {
    use super::*;
    use crate::core::selection::KindsChoice;
    use gozler_core::query::NameMask;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn wide(name: &str) -> Box<[u16]> {
        name.encode_utf16().collect()
    }

    pub(crate) fn file(name: &str, size: u64, modified: i64) -> Entry {
        Entry::new(wide(name), 0x20, size, modified)
    }

    fn folder(name: &str) -> Entry {
        Entry::new(wide(name), FILE_ATTRIBUTE_DIRECTORY, 0, 0)
    }

    #[test]
    fn masks_include_folders_by_default_and_files_only_preserves_them() {
        let mut panels = showing(
            r"C:\d",
            vec![
                folder("Docs.txt"),
                folder("Other"),
                file("a.TXT", 5, 0),
                file("b.bin", 9, 0),
            ],
        );
        let folders = crate::core::settings::Choices::default().select_folders;
        let setting = KindsChoice::Setting.kinds(folders);
        let mask = || Matcher::Mask(NameMask::parse("*.txt").unwrap());
        let mut run = |matcher, change, kinds| {
            let input = panels
                .select_matching(Side::Left, matcher, change, kinds)
                .unwrap();
            panels.accept_matching(Side::Left, input.run()).unwrap()
        };
        let place = run(mask(), Change::Select, setting);
        assert_eq!(place.selected.as_ref(), &[1..2, 3..4]);

        let place = run(mask(), Change::Clear, Kinds::Files);
        assert_eq!(place.selected.as_ref(), &[1..2]);

        let place = run(mask(), Change::Clear, Kinds::Both);
        assert!(place.selected.is_empty());

        let all = Matcher::Mask(NameMask::parse("*.*").unwrap());
        let place = run(all, Change::Select, setting);
        assert_eq!(place.selected.as_ref(), &[1..5]);
    }

    /// Restore selection selects by full path: an entry with a remembered
    /// name in another folder stays as it is, and is counted as missing
    /// (DESIGN.md: Selecting entries).
    #[test]
    fn restore_selection_selects_only_the_remembered_folder_s_entries() {
        let mut panels = showing(r"C:\d", vec![file("a.txt", 1, 0), file("b.txt", 1, 0)]);
        let saved: Arc<[std::path::PathBuf]> = [r"C:\d\A.TXT", r"C:\d\gone.txt", r"C:\e\b.txt"]
            .map(std::path::PathBuf::from)
            .into();
        panels.remember(Side::Left, Paths::Saved(saved));
        let matcher = panels.matcher(Side::Left, Matches::Remembered).unwrap();
        let answer = panels
            .select_matching(Side::Left, matcher, Change::Replace, Kinds::Both)
            .unwrap()
            .run();
        assert_eq!(answer.named(), Some((3, 1)));
        let place = panels.accept_matching(Side::Left, answer).unwrap();
        assert_eq!(place.selected.as_ref(), &[1..2]);
    }

    /// The queue shows an operation only some time after the press, so asking
    /// it once at the press would leave Restore selection with nothing.
    #[test]
    fn restore_selection_waits_until_the_queue_shows_the_operation() {
        let mut panels = showing(r"C:\d", vec![file("a.txt", 1, 0)]);
        panels.remember_sources(Side::Left, OperationId::for_tests(1));
        panels.accept_sources(|_| None);
        assert!(!panels.remembers(Side::Left));
        let request = Arc::new(Request::Delete {
            sources: vec![PathBuf::from(r"C:\d\a.txt")],
        });
        panels.accept_sources(|_| Some(Arc::clone(&request)));
        assert!(panels.remembers(Side::Left));
    }

    /// The entries a copy did not finish are the sources at or above a
    /// listed failure, and all of them after a cancel, because a cancelled
    /// copy does not say which ones it finished.
    #[test]
    fn unfinished_entries_are_the_sources_with_a_failure_below_them() {
        use gozler_fileops::{Destination, End, Listed, Outcome, Policy, Reason, Shortfalls};
        let entries = vec![folder("Photos"), file("a.txt", 1, 0), file("b.txt", 1, 0)];
        let mut panels = showing(r"C:\d", entries);
        let sources = [r"C:\d\Photos", r"C:\d\a.txt", r"C:\d\b.txt"].map(std::path::PathBuf::from);
        let request = Arc::new(Request::Copy {
            sources: sources.to_vec(),
            destination: Destination::Folder(r"D:\x".into()),
            policy: Policy::Skip,
            left_out: Vec::new(),
        });
        let failed = |path: &str| Listed::new(path.into(), Reason::Failed(5));
        let mut unfinished = |end| {
            let listed = vec![failed(r"C:\d\Photos\2024\x.jpg"), failed(r"C:\d\b.txt")];
            let outcome = Arc::new(Outcome::new(end, 3, 0, listed, Shortfalls::default()));
            let matcher = Matcher::Paths(Paths::Unfinished(Arc::clone(&request), outcome));
            let answer = panels
                .select_matching(Side::Left, matcher, Change::Select, Kinds::Both)
                .unwrap()
                .run();
            let place = panels.accept_matching(Side::Left, answer).unwrap();
            panels.set_selected(Side::Left, RowSelection::from(Vec::new()));
            place.selected
        };
        assert_eq!(unfinished(End::Complete).as_ref(), &[1..2, 3..4]);
        assert_eq!(unfinished(End::Cancelled).as_ref(), &[1..4]);
    }

    /// A saved selection is the file that Total Commander reads, and loads
    /// back; a list that Total Commander's Unicode save, Notepad's UTF-16
    /// BE or Copy as path wrote loads too.
    #[test]
    fn a_saved_selection_loads_back_and_other_programs_lists_load() {
        let (folder, elsewhere) = if cfg!(windows) {
            (r"C:\d", r"D:\x.txt")
        } else {
            ("/d", "/x.txt")
        };
        let paths = [
            PathBuf::from(folder).join("a.jpg"),
            PathBuf::from(folder).join("b c.jpg"),
        ];
        let saved = listing(&paths, true);
        assert_eq!(saved, b"\xEF\xBB\xBFa.jpg\r\nb c.jpg\r\n");
        assert_eq!(listed_paths(&names_text(&saved), folder), paths);
        let list = format!("\"{elsewhere}\"  \r\n\r\nd.txt");
        // The mark is U+FEFF in the file's byte order.
        let units: Vec<u16> = format!("\u{FEFF}{list}").encode_utf16().collect();
        let files: [Vec<u8>; 2] = [
            units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
            units.iter().flat_map(|unit| unit.to_be_bytes()).collect(),
        ];
        for unicode in files {
            assert_eq!(
                listed_paths(&names_text(&unicode), folder),
                [
                    PathBuf::from(elsewhere),
                    PathBuf::from(folder).join("d.txt")
                ]
            );
        }
    }

    #[test]
    fn a_mask_answer_cannot_replace_a_newer_selection_or_folder() {
        let mut panels = showing(r"C:\d", vec![file("a", 5, 0), file("b", 9, 0)]);
        let input = || Matcher::Mask(NameMask::parse("*.*").unwrap());
        let answer = panels
            .select_matching(Side::Left, input(), Change::Select, Kinds::Both)
            .unwrap()
            .run();
        panels.set_selected(Side::Left, vec![2..3].into());
        assert!(panels.accept_matching(Side::Left, answer).is_none());
        assert_eq!(panels.place(Side::Left).selected.as_ref(), &[2..3]);

        let answer = panels
            .select_matching(Side::Left, input(), Change::Select, Kinds::Both)
            .unwrap()
            .run();
        list(&mut panels, r"C:\other", vec![file("c", 1, 0)]);
        assert!(panels.accept_matching(Side::Left, answer).is_none());
        assert!(panels.place(Side::Left).selected.is_empty());
    }

    pub(super) fn names(panels: &Panels, side: Side) -> Vec<String> {
        let panel = panels.panel(side);
        (0..panel.count())
            .map(|row| match panel.row(row).expect("a row") {
                Row::Up => "..".to_owned(),
                Row::Entry(entry) => entry.display_name(),
                Row::Result(item) => item.path.clone(),
            })
            .collect()
    }

    /// Panels whose left panel shows `folder` with `entries`.
    pub(super) fn showing(folder: &str, entries: Vec<Entry>) -> Panels {
        let mut panels = Panels::new(&SavedPanels::default());
        list(&mut panels, folder, entries);
        panels
    }

    /// Reads `folder` again in the left panel and lists `entries`, as the
    /// reading thread answers; returns the list's new place.
    pub(crate) fn list(panels: &mut Panels, folder: &str, entries: Vec<Entry>) -> Place {
        let ask = panels.go(Side::Left, folder.to_owned(), None);
        complete(panels, &ask, folder, entries)
    }

    /// Answers `ask` with the listing of `folder`, with the sizes and in
    /// the sort the reading thread gives it.
    fn complete(
        panels: &mut Panels,
        ask: &ReadAsk,
        folder: &str,
        mut entries: Vec<Entry>,
    ) -> Place {
        if folder == ask.path {
            super::give_sizes(&mut entries, &ask.sizes.values());
        }
        sort_listing(&mut entries, ask.sort);
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: folder.to_owned(),
            entries,
            focus: None,
        };
        match panels.accept_read(Side::Left, event, None).change {
            ReadChange::Listed { place, .. } => place,
            ReadChange::Pending => loop {
                let input = panels
                    .take_calculation(Side::Left)
                    .expect("a fixture has pending work");
                if let Some(update) = panels.accept_calculation(Side::Left, input.run()) {
                    break update.place;
                }
            },
            other => panic!("not listed: {other:?}"),
        }
    }

    fn delete(sources: &[&str]) -> Arc<Request> {
        Arc::new(Request::Delete {
            sources: sources.iter().map(PathBuf::from).collect(),
        })
    }

    #[test]
    fn a_large_row_answer_remaps_current_selection_and_taken_without_replaying_the_change() {
        let entries = (0..1_100)
            .map(|i| file(&format!("item {i:04}"), 1, 0))
            .collect();
        let mut panels = showing(r"C:\f", entries);
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.set_focused(Side::Left, Some(1));
        assert!(
            panels
                .apply_changes(
                    Side::Left,
                    vec![FolderChange::Added(file("000-new", 7, 0))],
                    Some(1)
                )
                .is_none()
        );
        assert_eq!(panels.panel(Side::Left).count(), 1_101);
        assert_eq!(panels.chosen_count(Side::Left), 0);
        let input = panels
            .take_calculation(Side::Left)
            .expect("large changes defer");
        let answer = input.run();
        let candidate = answer
            .rows
            .as_ref()
            .expect("an answer owns rows")
            .entries()
            .as_ptr();

        panels.native_selection_pending(Side::Left, true);
        assert!(panels.accept_calculation(Side::Left, answer).is_none());
        assert!(panels.take_calculation(Side::Left).is_none());
        assert_eq!(panels.panel(Side::Left).selected.as_ref(), &[1..2]);
        assert_eq!(panels.panel(Side::Left).count(), 1_101);

        panels.set_selected(Side::Left, vec![2..4].into());
        panels.set_focused(Side::Left, Some(2));
        let mut taken = Taken::default();
        taken.insert(
            OperationId::for_tests(51),
            Path::new(r"C:\f\item 0001"),
            false,
        );
        assert!(matches!(
            panels.set_taken(Arc::new(taken), [Some(2), None])[0],
            TakenRows::Pending
        ));
        panels.native_selection_pending(Side::Left, false);
        assert_eq!(panels.panel(Side::Left).selected.as_ref(), &[2..4]);
        assert_eq!(panels.panel(Side::Left).count(), 1_101);

        let remap = panels
            .take_calculation(Side::Left)
            .expect("new interaction requires a remap");
        let answer = remap.run();
        let selected = Arc::clone(&answer.selected.positions);
        let update = panels
            .accept_calculation(Side::Left, answer)
            .expect("the remap is current");
        assert_eq!(update.place.selected.as_slice(), [3..4]);
        assert!(Arc::ptr_eq(&panels.panel(Side::Left).selected, &selected));
        assert_eq!(panels.panel(Side::Left).rows.entries().as_ptr(), candidate);
        assert_eq!(
            panels.panel(Side::Left).shown_name("000-new").as_deref(),
            Some("000-new")
        );
        assert_eq!(panels.panel(Side::Left).shown_name("item 0001"), None);
    }

    #[test]
    fn an_overflow_keeps_the_end_barrier_and_awaited_acknowledgment_until_a_new_listing() {
        let entries = || {
            (0..1_100)
                .map(|i| file(&format!("item {i:04}"), 1, 0))
                .collect()
        };
        let mut panels = showing(r"C:\f", entries());
        let older = panels.read_again(Side::Left).expect("a folder shows");
        let id = OperationId::for_tests(52);
        panels.await_name(Side::Left, "created", None, false, id);
        let input = panels
            .take_calculation(Side::Left)
            .expect("a large awaited lookup defers");
        let request = Arc::new(Request::NewFolder {
            path: PathBuf::from(r"C:\f\created"),
        });
        end(&mut panels, &[(id, request)]);
        let moment = panels
            .panel(Side::Left)
            .awaited
            .as_ref()
            .expect("the command awaits its name")
            .ended;
        assert!(moment.is_some());
        // Smaller batches would join in the queue.
        let batch = vec![FolderChange::Modified(file("item 0000", 2, 0)); work::INLINE_ITEMS];
        for _ in 0..=PENDING_ROWS {
            panels.apply_changes(Side::Left, batch.clone(), None);
        }
        assert!(panels.panel(Side::Left).is_calculating());
        let event = ReadEvent::Listed {
            generation: older.generation,
            folder: r"C:\f".to_owned(),
            entries: entries(),
            focus: None,
        };
        assert_eq!(
            panels.accept_read(Side::Left, event, None).change,
            ReadChange::Pending
        );
        assert!(panels.take_reread(Side::Left));
        assert!(panels.accept_calculation(Side::Left, input.run()).is_none());
        assert_eq!(
            panels
                .panel(Side::Left)
                .awaited
                .as_ref()
                .expect("invalidation keeps command intent")
                .ended,
            moment
        );

        let newer = panels
            .read_again(Side::Left)
            .expect("overflow requests a fresh listing");
        complete(&mut panels, &newer, r"C:\f", entries());
        assert!(!panels.panel(Side::Left).is_calculating());
        assert!(panels.panel(Side::Left).awaited.is_none());
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(folder("created"))],
            None,
        );
        let input = panels
            .take_calculation(Side::Left)
            .expect("the folder change defers");
        panels
            .accept_calculation(Side::Left, input.run())
            .expect("the change is current");
        assert_eq!(panels.show_awaited(Side::Left), None);
    }

    /// A listing dropped during a Go is read again as the same navigation:
    /// reading the shown folder again waits for the Go, which would never
    /// end, and another navigation ends the Show that waits for the folder.
    #[test]
    fn a_go_whose_listing_was_dropped_starts_again_and_stays_the_same_navigation() {
        let entries = (0..1_100)
            .map(|i| file(&format!("item {i:04}"), 1, 0))
            .collect();
        let mut panels = showing(r"C:\f", entries);
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Gone(wide("item 0001"))],
            None,
        );
        panels
            .take_calculation(Side::Left)
            .expect("the large folder's change defers");
        panels.go(Side::Left, r"C:\g".to_owned(), None);
        let navigation = panels.navigation(Side::Left);
        end(
            &mut panels,
            &[(OperationId::for_tests(54), delete(&[r"C:\g\old.txt"]))],
        );
        assert!(panels.take_reread(Side::Left));
        let ask = panels
            .restart_reading(Side::Left)
            .expect("the Go starts again");
        assert_eq!(ask.path, r"C:\g");
        assert_eq!(panels.navigation(Side::Left), navigation);
        complete(&mut panels, &ask, r"C:\g", vec![file("new.txt", 1, 0)]);
        assert_eq!(names(&panels, Side::Left), ["..", "new.txt"]);
    }

    /// The watch reports each change once, so one that comes while a large
    /// listing is worked out would leave a deleted file in the list.
    #[test]
    fn a_change_during_a_large_first_listing_applies_after_it() {
        let mut panels = showing(r"C:\f", vec![]);
        let ask = panels.go(Side::Left, r"C:\g".to_owned(), None);
        let opened = ReadEvent::Opened {
            generation: ask.generation,
            folder: r"C:\g".to_owned(),
        };
        panels.accept_read(Side::Left, opened, None);
        panels.show_reading(Side::Left);
        let listed = ReadEvent::Listed {
            generation: ask.generation,
            folder: r"C:\g".to_owned(),
            entries: (0..1_100)
                .map(|i| file(&format!("item {i:04}"), 1, 0))
                .collect(),
            focus: None,
        };
        assert_eq!(
            panels.accept_read(Side::Left, listed, None).change,
            ReadChange::Pending
        );
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Gone(wide("item 0001"))],
            None,
        );
        while let Some(input) = panels.take_calculation(Side::Left) {
            panels.accept_calculation(Side::Left, input.run());
        }
        let panel = panels.panel(Side::Left);
        assert_eq!(panel.shown_name("item 0001"), None);
        assert!(panel.shown_name("item 0002").is_some());
    }

    /// Copy and Delete clear the selection they were given only while their
    /// place is current, so a change of the folder behind the dialog must
    /// not leave files selected for the next command.
    #[test]
    fn a_command_s_place_lasts_until_the_person_changes_the_selection() {
        let mut panels = showing(r"C:\f", vec![file("a.txt", 1, 0), file("b.txt", 1, 0)]);
        panels.set_selected(Side::Left, vec![2..3].into());
        let place = panels.command_place(Side::Left);
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(file("aa.txt", 1, 0))],
            None,
        );
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        let entries = ["a.txt", "aa.txt", "b.txt"].map(|name| file(name, 1, 0));
        complete(&mut panels, &ask, r"C:\f", entries.into());
        assert_eq!(panels.panel(Side::Left).selected.as_slice(), [3..4]);
        assert!(panels.place_is_current(place));
        panels.set_selected(Side::Left, vec![1..2].into());
        assert!(!panels.place_is_current(place));
    }

    /// `Ctrl+Right` shows the focused folder in the right panel, and for
    /// `..` or a file the folder above or around it, as Total Commander
    /// does. `Ctrl+Left` on a file of the left panel reads nothing, because
    /// showing its own folder again would drop the panel's selection.
    #[test]
    fn ctrl_arrow_shows_the_focused_folder_in_that_panel() {
        let mut panels = showing(r"C:\f", vec![folder("sub"), file("a.txt", 1, 0)]);
        assert_eq!(names(&panels, Side::Left), ["..", "sub", "a.txt"]);
        let path = |ask: Option<ReadAsk>| ask.map(|ask| ask.path);
        let mut right = |row| path(panels.show_in(Side::Left, Some(row), Side::Right));
        assert_eq!(right(0).as_deref(), Some(r"C:\"));
        assert_eq!(right(1).as_deref(), Some(r"C:\f\sub"));
        assert_eq!(right(2).as_deref(), Some(r"C:\f"));
        assert_eq!(panels.show_in(Side::Left, Some(2), Side::Left), None);
    }

    /// The path box of a panel that goes to `E:\slow` names that folder, so
    /// `Ctrl+Right` on the folder it still shows must bring it back.
    #[test]
    fn ctrl_arrow_reaches_a_folder_that_the_panel_is_leaving() {
        let mut panels = showing(r"C:\f", vec![folder("sub")]);
        let ask = panels
            .show_in(Side::Left, Some(1), Side::Right)
            .expect("the right panel shows no folder yet");
        let listed = ReadEvent::Listed {
            generation: ask.generation,
            folder: ask.path,
            entries: Vec::new(),
            focus: None,
        };
        panels.accept_read(Side::Right, listed, None);
        assert_eq!(panels.show_in(Side::Left, Some(1), Side::Right), None);
        panels.go(Side::Right, r"E:\slow".to_owned(), None);
        let ask = panels.show_in(Side::Left, Some(1), Side::Right);
        assert_eq!(ask.map(|ask| ask.path).as_deref(), Some(r"C:\f\sub"));
    }

    /// An ended delete hides its rows until a listing that started after
    /// its end arrives, whichever of the change and the end comes first; a
    /// listing that started before the end releases nothing. Then the
    /// entry that the delete could not remove shows again, because the
    /// panel would otherwise hide a file that is still on the disk.
    #[test]
    fn an_ended_delete_hides_its_rows_until_a_listing_after_its_end() {
        for change_first in [true, false] {
            let id = OperationId::for_tests(1);
            let mut panels = showing(
                r"C:\f",
                vec![
                    file("a.txt", 1, 0),
                    file("b.txt", 1, 0),
                    file("c.txt", 1, 0),
                ],
            );
            let running = |ended| {
                let mut taken = Taken::default();
                taken.insert(id, Path::new(r"C:\f\a.txt"), ended);
                taken.insert(id, Path::new(r"C:\f\b.txt"), ended);
                Arc::new(taken)
            };
            panels.set_taken(running(false), [None; 2]);
            assert_eq!(names(&panels, Side::Left), ["..", "c.txt"]);
            // A reading that started while the delete ran.
            let before = panels.read_again(Side::Left).expect("a folder shows");
            // b.txt went; a.txt was held by another program.
            let gone = || vec![FolderChange::Gone(wide("b.txt"))];
            if change_first {
                panels.apply_changes(Side::Left, gone(), None);
            }
            let again = end(
                &mut panels,
                &[(id, delete(&[r"C:\f\a.txt", r"C:\f\b.txt"]))],
            );
            assert_eq!(
                again,
                [PanelFollow {
                    side: Side::Left,
                    read_again: true,
                    sizes: true
                }]
            );
            panels.set_taken(running(true), [None; 2]);
            if !change_first {
                panels.apply_changes(Side::Left, gone(), None);
            }
            assert_eq!(
                names(&panels, Side::Left),
                ["..", "c.txt"],
                "change first: {change_first}"
            );
            complete(
                &mut panels,
                &before,
                r"C:\f",
                vec![file("a.txt", 1, 0), file("c.txt", 1, 0)],
            );
            assert!(panels.keep(id));
            assert_eq!(names(&panels, Side::Left), ["..", "c.txt"]);
            let after = panels.read_again(Side::Left).expect("a folder shows");
            complete(
                &mut panels,
                &after,
                r"C:\f",
                vec![file("a.txt", 1, 0), file("c.txt", 1, 0)],
            );
            assert!(!panels.keep(id));
            assert_eq!(names(&panels, Side::Left), ["..", "a.txt", "c.txt"]);
        }
    }

    /// Folders come first, each group in the sort's order, so a sort by
    /// size never mixes a large file among the folders.
    #[test]
    fn folders_sort_first() {
        let entries = || {
            vec![
                file("b.txt", 5, 2),
                folder("Zeta"),
                file("A.txt", 9, 1),
                folder("alpha"),
            ]
        };
        let mut panels = showing(r"C:\", entries());
        assert_eq!(
            names(&panels, Side::Left),
            ["alpha", "Zeta", "A.txt", "b.txt"]
        );
        let sort = header_sort(SortSpec::default(), SortKey::Size);
        let ask = panels.sort(Side::Left, sort).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\", entries());
        assert_eq!(
            names(&panels, Side::Left),
            ["alpha", "Zeta", "A.txt", "b.txt"]
        );
        let sort = header_sort(sort, SortKey::Size);
        let ask = panels.sort(Side::Left, sort).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\", entries());
        assert_eq!(
            names(&panels, Side::Left),
            ["alpha", "Zeta", "b.txt", "A.txt"]
        );
    }

    /// A header click sorts through a new listing, so the rows keep their
    /// order until it comes, and then the list scrolls to the focus,
    /// because the rows moved.
    #[test]
    fn a_new_sort_comes_with_a_listing() {
        let entries = || vec![file("a", 1, 0), file("b", 9, 0)];
        let mut panels = showing(r"C:\f", entries());
        let sort = SortSpec {
            key: SortKey::Size,
            dir: SortDir::Desc,
        };
        let ask = panels.sort(Side::Left, sort).expect("a folder shows");
        assert_eq!(ask.sort, sort);
        assert_eq!(panels.panel(Side::Left).sort(), sort);
        assert_eq!(names(&panels, Side::Left), ["..", "a", "b"]);
        let mut listed = entries();
        sort_listing(&mut listed, ask.sort);
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: r"C:\f".to_owned(),
            entries: listed,
            focus: None,
        };
        let change = panels.accept_read(Side::Left, event, Some(1)).change;
        assert!(matches!(change, ReadChange::Listed { again: false, .. }));
        assert_eq!(names(&panels, Side::Left), ["..", "b", "a"]);
    }

    /// When Safely Remove is refused during a move to another folder, that
    /// reading starts again; and when the drive goes instead, the panel
    /// names the folder it was going to, whose drive went.
    #[test]
    fn a_stopped_reading_starts_again() {
        let mut panels = showing(r"C:\a", vec![]);
        let first = panels.go(Side::Left, r"E:\x".to_owned(), None);
        let again = panels.restart_reading(Side::Left).expect("a reading runs");
        assert_eq!(again.path, r"E:\x");
        assert!(again.generation > first.generation);
        let stale = ReadEvent::Opened {
            generation: first.generation,
            folder: r"E:\x".to_owned(),
        };
        assert_eq!(
            panels.accept_read(Side::Left, stale, None).change,
            ReadChange::Stale
        );
        panels.drive_removed(Side::Left);
        assert!(matches!(
            panels.panel(Side::Left).view(),
            View::NotReady { drive } if drive == r"E:\"
        ));
        assert_eq!(
            panels.read_again(Side::Left).expect("a folder").path,
            r"E:\x"
        );
    }

    /// An operation that ended while another folder was read keeps its
    /// rows hidden, so that listing asks for one more.
    #[test]
    fn a_listing_older_than_an_end_asks_for_another() {
        let mut panels = showing(r"C:\f", vec![file("a.txt", 1, 0)]);
        let ask = panels.go(Side::Left, r"C:\f".to_owned(), None);
        let id = OperationId::for_tests(1);
        end(&mut panels, &[(id, delete(&[r"C:\f\a.txt"]))]);
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: r"C:\f".to_owned(),
            entries: vec![],
            focus: None,
        };
        let change = panels.accept_read(Side::Left, event, None).change;
        assert!(matches!(change, ReadChange::Listed { stale: true, .. }));
    }

    /// A case-sensitive folder, as WSL makes one, can hold `Makefile` and
    /// `makefile`. A name that is there now is the name on the disk, so an
    /// added `makefile` leaves `Makefile`, reading the folder again keeps
    /// the selection on the one selected, and a removed `makefile` leaves
    /// `Makefile`; a name that went and that no entry has exactly still
    /// takes its one case-twin.
    #[test]
    fn a_change_keeps_a_name_that_differs_only_in_case() {
        let mut panels = showing(r"C:\src", vec![file("Makefile", 1, 0)]);
        let changes = vec![FolderChange::Added(file("makefile", 2, 0))];
        panels.apply_changes(Side::Left, changes, None);
        assert_eq!(names(&panels, Side::Left), ["..", "Makefile", "makefile"]);
        panels.set_selected(Side::Left, vec![1..2].into());
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        let listed = vec![file("Makefile", 1, 0), file("makefile", 2, 0)];
        assert_eq!(
            complete(&mut panels, &ask, r"C:\src", listed)
                .selected
                .as_slice(),
            [1..2]
        );
        let changes = vec![FolderChange::Gone(wide("makefile"))];
        panels.apply_changes(Side::Left, changes, None);
        assert_eq!(names(&panels, Side::Left), ["..", "Makefile"]);
        let changes = vec![FolderChange::Gone(wide("MAKEFILE"))];
        panels.apply_changes(Side::Left, changes, None);
        assert_eq!(names(&panels, Side::Left), [".."]);
    }

    /// An entry that a delete hides loses its selection: when the delete
    /// fails and it shows again, the next change must not select it beside
    /// the row the person selected since. Also when the delete takes the
    /// whole folder.
    #[test]
    fn a_hidden_entry_comes_back_unselected() {
        for taken_path in [r"C:\f\a.txt", r"C:\f"] {
            let mut panels = showing(r"C:\f", vec![file("a.txt", 1, 0), file("b.txt", 1, 0)]);
            // `..`, a.txt, b.txt: a.txt selected.
            panels.set_selected(Side::Left, vec![1..2].into());
            let mut taken = Taken::default();
            taken.insert(OperationId::for_tests(1), Path::new(taken_path), false);
            panels.set_taken(Arc::new(taken), [None; 2]);
            panels.set_taken(Arc::default(), [None; 2]);
            assert_eq!(names(&panels, Side::Left), ["..", "a.txt", "b.txt"]);
            panels.set_selected(Side::Left, vec![2..3].into());
            let changes = vec![FolderChange::Modified(file("b.txt", 2, 0))];
            let (place, _) = panels
                .apply_changes(Side::Left, changes, None)
                .expect("a folder shows");
            assert_eq!(place.selected.as_slice(), [2..3], "taken: {taken_path}");
        }
    }

    #[test]
    fn late_quick_search_does_not_reopen_after_escape_or_steal_newer_interaction() {
        for (escape, select) in [(false, false), (false, true), (true, false)] {
            let mut panels = showing(
                r"C:\docs",
                vec![file("report.pdf", 1, 0), file("tax.pdf", 1, 0)],
            );
            panels.find_quick(Side::Left, QuickAction::Character('r'));
            let pending = panels.take_quick(Side::Left).unwrap();
            if escape {
                assert!(panels.close_quick(Side::Left));
                panels.find_quick(Side::Left, QuickAction::Character('t'));
            } else if select {
                panels.set_selected(Side::Left, vec![2..3].into());
            } else {
                panels.set_focused(Side::Left, Some(2));
            }
            assert_eq!(panels.accept_quick(Side::Left, pending.run()), None);
            assert_eq!(panels.panel(Side::Left).quick_text(), None);
            if escape {
                let current = panels.take_quick(Side::Left).unwrap();
                assert_eq!(panels.accept_quick(Side::Left, current.run()), Some(2));
                assert_eq!(panels.panel(Side::Left).quick_text(), Some("t"));
            }
        }
    }

    #[test]
    fn a_watch_update_retries_pending_quick_search_instead_of_losing_the_character() {
        let mut panels = showing(
            r"C:\docs",
            vec![file("report.pdf", 1, 0), file("tax.pdf", 1, 0)],
        );
        panels.find_quick(Side::Left, QuickAction::Character('r'));
        let pending = panels.take_quick(Side::Left).unwrap();
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(file("aaa.txt", 1, 0))],
            None,
        );
        assert_eq!(panels.accept_quick(Side::Left, pending.run()), None);
        let current = panels
            .take_quick(Side::Left)
            .expect("a row change retries the pending character");
        assert_eq!(panels.accept_quick(Side::Left, current.run()), Some(2));
        assert_eq!(panels.panel(Side::Left).quick_text(), Some("r"));
    }

    #[test]
    fn quick_search_goes_to_the_first_match() {
        fn quick(panels: &mut Panels, action: QuickAction) -> Option<u64> {
            panels.find_quick(Side::Left, action);
            let input = panels.take_quick(Side::Left).unwrap();
            let row = panels.accept_quick(Side::Left, input.run());
            if row.is_some() {
                panels.set_focused(Side::Left, row);
            }
            row
        }
        let mut panels = showing(
            r"C:\docs",
            vec![
                file("notes.txt", 1, 0),
                file("report.pdf", 1, 0),
                file("Report-draft.pdf", 1, 0),
                file("tax.pdf", 1, 0),
            ],
        );
        // A first character that matches nothing opens no box.
        assert_eq!(quick(&mut panels, QuickAction::Character('z')), None);
        assert_eq!(panels.panel(Side::Left).quick_text(), None);
        // `..`, notes, Report-draft, report, tax.
        assert_eq!(quick(&mut panels, QuickAction::Character('r')), Some(2));
        assert_eq!(quick(&mut panels, QuickAction::Character('E')), Some(2));
        assert_eq!(quick(&mut panels, QuickAction::Character('x')), None);
        assert_eq!(panels.panel(Side::Left).quick_text(), Some("rE"));
        assert_eq!(
            quick(&mut panels, QuickAction::Step { down: true }),
            Some(3)
        );
        assert_eq!(quick(&mut panels, QuickAction::Step { down: true }), None);
        assert_eq!(
            quick(&mut panels, QuickAction::Step { down: false }),
            Some(2)
        );
        assert_eq!(quick(&mut panels, QuickAction::Back), Some(2));
        assert_eq!(quick(&mut panels, QuickAction::Character('.')), None);
        assert!(panels.close_quick(Side::Left));
    }

    /// A change applies by name: a new file takes its sorted place, the
    /// selection stays on its names, and when the focused entry goes, the
    /// focus moves to the row after it.
    #[test]
    fn a_change_applies_by_name() {
        let mut panels = showing(
            r"C:\f",
            vec![file("a", 1, 0), file("c", 1, 0), file("d", 1, 0)],
        );
        // `..`, a, c, d: c focused, a and d selected.
        panels.set_selected(Side::Left, vec![1..2, 3..4].into());
        let (place, again) = panels
            .apply_changes(
                Side::Left,
                vec![
                    FolderChange::Added(file("b", 1, 0)),
                    FolderChange::Gone(wide("c")),
                ],
                Some(2),
            )
            .expect("a folder shows");
        assert!(!again);
        assert_eq!(names(&panels, Side::Left), ["..", "a", "b", "d"]);
        assert_eq!(
            place,
            Place {
                focused: Some(3),
                selected: Arc::new(vec![1..2, 3..4]),
            }
        );
    }

    /// Word saves `doc.docx` by renaming it to a `~WRL` name, renaming its
    /// temporary file to `doc.docx`, and deleting the `~WRL` file, in one
    /// batch or several. The focus shows on a neighbouring row while
    /// `doc.docx` is away and returns to it, so the next command acts on
    /// the file the person focused.
    #[test]
    fn the_focus_returns_to_a_name_that_comes_back() {
        let mut panels = showing(
            r"C:\f",
            vec![
                file("doc.docx", 1, 0),
                file("x.txt", 1, 0),
                file("~WRD0001.tmp", 2, 0),
            ],
        );
        // `..`, doc.docx, x.txt, ~WRD0001.tmp: doc.docx focused.
        let batches = [
            FolderChange::Renamed {
                from: wide("doc.docx"),
                to: file("~WRL0001.tmp", 1, 0),
            },
            FolderChange::Renamed {
                from: wide("~WRD0001.tmp"),
                to: file("doc.docx", 2, 0),
            },
            FolderChange::Gone(wide("~WRL0001.tmp")),
        ];
        let mut focused = Some(1);
        for change in batches {
            let (place, _) = panels
                .apply_changes(Side::Left, vec![change], focused)
                .expect("a folder shows");
            focused = place.focused;
        }
        assert_eq!(names(&panels, Side::Left), ["..", "doc.docx", "x.txt"]);
        assert_eq!(focused, Some(1));

        // A save by delete and create, when the file is the folder's only
        // entry: the focus shows on `..`, or at a root on no row, meanwhile.
        for (folder, first) in [(r"C:\g", 1), (r"C:\", 0)] {
            let mut panels = showing(folder, vec![file("doc.docx", 1, 0)]);
            let mut focused = Some(first);
            for change in [
                FolderChange::Gone(wide("doc.docx")),
                FolderChange::Added(file("doc.docx", 2, 0)),
            ] {
                let (place, _) = panels
                    .apply_changes(Side::Left, vec![change], focused)
                    .expect("a folder shows");
                focused = place.focused;
            }
            assert_eq!(focused, Some(first), "{folder}");
        }
    }

    /// A batch of changes keeps a replaced folder's size until gozlerd
    /// gives it again, and the selection on its names, because the merge
    /// takes the entries out and puts them back. The status line's sum,
    /// which the panel keeps as entries come and go, follows. A renamed
    /// folder keeps its size, which the rename does not change.
    #[test]
    fn a_batch_keeps_sizes_and_the_selection() {
        let mut panels = showing(r"C:\d", vec![folder("Photos"), file("a", 5, 0)]);
        give_sizes(&mut panels, &[(r"C:\d\Photos", 40)]);
        // `..`, Photos, a: both selected.
        panels.set_selected(Side::Left, vec![1..3].into());
        let (place, _) = panels
            .apply_changes(
                Side::Left,
                vec![
                    FolderChange::Modified(folder("Photos")),
                    FolderChange::Renamed {
                        from: wide("a"),
                        to: file("b", 5, 0),
                    },
                    FolderChange::Added(file("c", 1, 0)),
                ],
                Some(1),
            )
            .expect("a folder shows");
        assert_eq!(names(&panels, Side::Left), ["..", "Photos", "b", "c"]);
        assert_eq!(
            panels
                .panel(Side::Left)
                .entry(1)
                .expect("Photos")
                .folder_size(),
            Some(40)
        );
        assert_eq!(
            place,
            Place {
                focused: Some(1),
                selected: Arc::new(vec![1..2]),
            }
        );
        panels.set_selected(Side::Left, Vec::new().into());
        let size = panels.panel(Side::Left).counts().size;
        assert_eq!(size.map(|size| size.bytes), Some(46));

        let renamed = FolderChange::Renamed {
            from: wide("Photos"),
            to: folder("Pictures"),
        };
        panels.apply_changes(Side::Left, vec![renamed], None);
        assert_eq!(names(&panels, Side::Left), ["..", "Pictures", "b", "c"]);
        assert_eq!(folder_sizes(&panels), [Some(40), None, None]);
    }

    /// A delete that takes rows above the focus while a change is worked out
    /// moves the rows by more than the change does, and the focus still goes
    /// to the entry after the one that went.
    #[test]
    fn the_focus_goes_to_the_next_entry_when_a_delete_joins_a_change() {
        let entries = (0..1_100)
            .map(|i| file(&format!("item {i:04}"), 1, 0))
            .collect();
        let mut panels = showing(r"C:\f", entries);
        // `item 0009`.
        let focused = Some(10);
        panels.set_focused(Side::Left, focused);
        let change = FolderChange::Added(file("new", 1, 0));
        assert!(
            panels
                .apply_changes(Side::Left, vec![change], focused)
                .is_none()
        );
        let mut taken = Taken::default();
        for i in 5..10 {
            let path = format!(r"C:\f\item {i:04}");
            taken.insert(OperationId::for_tests(1), Path::new(&path), false);
        }
        panels.set_taken(Arc::new(taken), [focused, None]);
        let update = loop {
            let input = panels
                .take_calculation(Side::Left)
                .expect("a large change defers");
            if let Some(update) = panels.accept_calculation(Side::Left, input.run()) {
                break update;
            }
        };
        let row = update.place.focused.expect("the focus shows");
        assert_eq!(names(&panels, Side::Left)[row as usize], "item 0010");
    }

    /// An editor that saves through a temporary name and keeps a backup
    /// renames the selected file away and another file to its name: the
    /// selection stays on the name, so the backup is not selected, and a
    /// Delete takes only the one file the person selected.
    #[test]
    fn a_save_with_a_backup_keeps_one_selected() {
        let mut panels = showing(r"C:\f", vec![file("doc.txt", 1, 0)]);
        // `..`, doc.txt: doc.txt selected.
        panels.set_selected(Side::Left, vec![1..2].into());
        let changes = vec![
            FolderChange::Added(file("doc.tmp", 2, 0)),
            FolderChange::Renamed {
                from: wide("doc.txt"),
                to: file("doc.bak", 1, 0),
            },
            FolderChange::Renamed {
                from: wide("doc.tmp"),
                to: file("doc.txt", 2, 0),
            },
        ];
        let (place, _) = panels
            .apply_changes(Side::Left, changes, None)
            .expect("a folder shows");
        assert_eq!(names(&panels, Side::Left), ["..", "doc.bak", "doc.txt"]);
        assert_eq!(place.selected.as_slice(), [2..3]);
    }

    /// A program can write a file under another spelling of its name, and
    /// the watch reports the change under that spelling: the change applies
    /// to the entry, which keeps the name stored on the disk.
    #[test]
    fn a_change_keeps_the_stored_spelling() {
        let mut panels = showing(r"C:\f", vec![file("Readme.txt", 1, 0)]);
        let changes = vec![FolderChange::Modified(file("README.TXT", 2, 0))];
        panels.apply_changes(Side::Left, changes, None);
        assert_eq!(names(&panels, Side::Left), ["..", "Readme.txt"]);
    }

    /// A rename by another program carries neither the focus nor the
    /// selection, so Gozler's own `F6` rename brings both to the new name
    /// itself. A listing after an end that did not create the name forgets
    /// it, so a later file of that name does not take the focus. A name
    /// that a row shows already, such as a folder that `F6` moves the entry
    /// into, is not awaited, so that row never takes the focus.
    #[test]
    fn gozler_s_own_rename_keeps_the_focus_and_the_selection() {
        let mut panels = showing(r"C:\f", vec![file("a.txt", 1, 0), file("b.txt", 1, 0)]);
        // `..`, a.txt, b.txt: a.txt selected and focused.
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.await_name(
            Side::Left,
            "c.txt",
            Some("a.txt"),
            true,
            OperationId::for_tests(1),
        );
        let renamed = FolderChange::Renamed {
            from: wide("a.txt"),
            to: file("c.txt", 1, 0),
        };
        let (place, _) = panels
            .apply_changes(Side::Left, vec![renamed], Some(1))
            .expect("a folder shows");
        assert!(place.selected.is_empty());
        let place = panels.show_awaited(Side::Left).expect("c.txt shows");
        assert_eq!(names(&panels, Side::Left), ["..", "b.txt", "c.txt"]);
        assert_eq!(
            (place.focused, place.selected),
            (Some(2), Arc::new(vec![2..3]))
        );
        assert_eq!(panels.show_awaited(Side::Left), None, "it is shown once");

        let id = OperationId::for_tests(2);
        panels.await_name(Side::Left, "d.txt", None, false, id);
        end(&mut panels, &[(id, delete(&[r"C:\other\x"]))]);
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\f", vec![file("b.txt", 1, 0)]);
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\f", vec![file("d.txt", 1, 0)]);
        assert_eq!(panels.show_awaited(Side::Left), None);

        panels.await_name(Side::Left, "d.txt", None, true, OperationId::for_tests(3));
        assert_eq!(panels.show_awaited(Side::Left), None);
    }

    /// A watch can name an entry by its short name, which no row shows, so
    /// a rename from one must read the folder again, or the row under its
    /// long name would stay (#111).
    #[test]
    fn a_rename_from_a_short_name_reads_the_folder_again() {
        let mut panels = showing(r"C:\f", vec![file("Long report.txt", 1, 0)]);
        let renamed = FolderChange::Renamed {
            from: wide("LONGRE~1.TXT"),
            to: file("new.txt", 1, 0),
        };
        let (_, again) =
            (panels.apply_changes(Side::Left, vec![renamed], None)).expect("a folder shows");
        assert!(again);
    }

    /// `F6` to a name a row shows and Replace brings the focus to that row
    /// once the renamed entry is gone (#111); Skip, which keeps the entry,
    /// forgets the name at the listing after the end, so the row never
    /// takes the focus.
    #[test]
    fn a_rename_that_replaces_takes_the_focus_once_done() {
        let entries = vec![file("a.txt", 1, 0), file("b.txt", 1, 0)];
        let mut panels = showing(r"C:\f", entries.clone());
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.await_name(
            Side::Left,
            "b.txt",
            Some("a.txt"),
            true,
            OperationId::for_tests(1),
        );
        assert_eq!(panels.show_awaited(Side::Left), None, "the rename waits");
        let renamed = FolderChange::Renamed {
            from: wide("a.txt"),
            to: file("b.txt", 1, 0),
        };
        panels.apply_changes(Side::Left, vec![renamed], Some(1));
        let place = panels.show_awaited(Side::Left).expect("b.txt replaced");
        assert_eq!(
            (place.focused, place.selected),
            (Some(1), Arc::new(vec![1..2]))
        );

        let mut panels = showing(r"C:\f", entries.clone());
        let id = OperationId::for_tests(2);
        panels.await_name(Side::Left, "b.txt", Some("a.txt"), false, id);
        end(&mut panels, &[(id, delete(&[r"C:\other\x"]))]);
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\f", entries);
        panels.apply_changes(Side::Left, vec![FolderChange::Gone(wide("a.txt"))], None);
        assert_eq!(panels.show_awaited(Side::Left), None);
    }

    /// New folder refuses a name that a row shows in any case, and names
    /// the row's own spelling, but not one that only a row taken by a
    /// delete shows, because the person does not see that row
    /// (DESIGN.md: New folder).
    #[test]
    fn new_folder_checks_the_names_the_rows_show() {
        let mut panels = showing(
            r"C:\f",
            vec![folder("photos"), file("Photos", 1, 0), file("x.txt", 1, 0)],
        );
        let shown = |panels: &Panels, name| panels.panel(Side::Left).shown_name(name);
        assert_eq!(shown(&panels, "Photos").as_deref(), Some("Photos"));
        assert_eq!(shown(&panels, "PHOTOS").as_deref(), Some("photos"));
        let mut taken = Taken::default();
        taken.insert(OperationId::for_tests(1), Path::new(r"C:\f\x.txt"), false);
        panels.set_taken(Arc::new(taken), [None; 2]);
        assert_eq!(shown(&panels, "x.txt"), None);
        assert_eq!(shown(&panels, "Photos").as_deref(), Some("Photos"));

        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Renamed {
                from: wide("Photos"),
                to: file("Images", 1, 0),
            }],
            None,
        );
        assert_eq!(shown(&panels, "Photos").as_deref(), Some("photos"));
        assert_eq!(shown(&panels, "IMAGES").as_deref(), Some("Images"));
        panels.set_taken(Arc::new(Taken::default()), [None; 2]);
        assert_eq!(shown(&panels, "x.txt").as_deref(), Some("x.txt"));

        list(&mut panels, r"C:\f", vec![folder("Photos")]);
        assert_eq!(shown(&panels, "PHOTOS").as_deref(), Some("Photos"));
        assert_eq!(shown(&panels, "Images"), None);
    }

    #[test]
    fn cancelling_navigation_preserves_the_retained_view_and_recovers_its_watch() {
        let mut panels = showing(r"C:\old", vec![file("keep.txt", 1, 0)]);
        let navigate = panels.go(Side::Left, r"E:\blocked".to_owned(), None);
        assert!(panels.cancel_read(Side::Left, navigate.generation));
        assert!(panels.take_reread(Side::Left));
        let recovery = panels
            .read_again(Side::Left)
            .expect("the retained folder needs its watch restored");
        assert_eq!(recovery.path, r"C:\old");
        complete(
            &mut panels,
            &recovery,
            r"C:\old",
            vec![file("keep.txt", 1, 0)],
        );
        assert!(panels.enter_search(Side::Left));
        let receipt = panels.observe_operations();
        let navigate = panels.go(Side::Left, r"E:\blocked".to_owned(), None);
        assert!(panels.cancel_read(Side::Left, navigate.generation));
        assert!(
            panels
                .accept_operations(receipt, None, |_| false)
                .is_empty()
        );
        assert!(panels.panel(Side::Left).search().is_some());
        assert!(!panels.panel(Side::Left).is_calculating());
        assert!(!panels.take_reread(Side::Left));

        let entries = || {
            (0..work::INLINE_ITEMS + 1)
                .map(|i| file(&format!("item {i:04}"), 1, 0))
                .collect()
        };
        let mut panels = showing(r"C:\old", entries());
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.set_focused(Side::Left, Some(1));
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(file("discarded", 2, 0))],
            Some(1),
        );
        let candidate = panels
            .take_calculation(Side::Left)
            .expect("a large change defers");
        end(
            &mut panels,
            &[(OperationId::for_tests(91), delete(&[r"C:\old\item 0001"]))],
        );
        let navigate = panels.go(Side::Left, r"E:\blocked".to_owned(), None);
        assert!(panels.cancel_read(Side::Left, navigate.generation));
        assert!(panels.panel(Side::Left).omitted_end.is_some());
        assert!(panels.take_reread(Side::Left));
        let recovery = panels
            .read_again(Side::Left)
            .expect("the retained folder needs a fresh listing");
        assert_eq!(recovery.path, r"C:\old");
        assert!(
            panels
                .accept_calculation(Side::Left, candidate.run())
                .is_none()
        );
        assert!(panels.panel(Side::Left).is_calculating());
        assert_eq!(panels.chosen_count(Side::Left), 0);
        complete(&mut panels, &recovery, r"C:\old", entries());
        assert!(!panels.panel(Side::Left).is_calculating());
        assert_eq!(panels.chosen_count(Side::Left), 1);
        assert!(panels.chosen_source(Side::Left).is_some());
        assert!(panels.panel(Side::Left).shown_name("discarded").is_none());
    }

    #[test]
    fn cancelling_same_folder_recovery_waits_for_explicit_retry() {
        let entries = || {
            (0..work::INLINE_ITEMS + 1)
                .map(|i| file(&format!("item {i:04}"), 1, 0))
                .collect()
        };
        let mut panels = showing(r"C:\old", entries());
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(file("discarded", 2, 0))],
            Some(1),
        );
        let candidate = panels
            .take_calculation(Side::Left)
            .expect("a large change defers");
        let recovery = panels.read_again(Side::Left).expect("a folder shows");
        assert!(panels.cancel_read(Side::Left, recovery.generation));
        assert!(panels.panel(Side::Left).omitted_end.is_some());
        assert!(!panels.take_reread(Side::Left));
        assert!(matches!(panels.panel(Side::Left).view(), View::Cancelled));
        assert_eq!(panels.panel(Side::Left).count(), 0);
        assert_eq!(panels.selected_count(Side::Left), 0);
        assert!(
            panels
                .accept_calculation(Side::Left, candidate.run())
                .is_none()
        );
        let follow = end(
            &mut panels,
            &[(OperationId::for_tests(92), delete(&[r"C:\old\item 0001"]))],
        );
        assert!(!follow.iter().any(|follow| follow.side == Side::Left));
        assert!(!panels.take_reread(Side::Left));
        assert!(panels.panel(Side::Left).omitted_end.is_some());
        assert!(matches!(panels.panel(Side::Left).view(), View::Cancelled));
        let retry = panels
            .read_again(Side::Left)
            .expect("Retry starts a new listing explicitly");
        complete(&mut panels, &retry, r"C:\old", entries());
        assert!(!panels.panel(Side::Left).is_calculating());
        assert!(matches!(panels.panel(Side::Left).view(), View::Folder));
    }

    #[test]
    fn a_cancelled_read_keeps_accepted_rows_and_rejects_its_late_candidate() {
        let mut panels = showing(r"C:\old", vec![file("keep.txt", 1, 0)]);
        let other = panels.go(Side::Right, r"D:\other".to_owned(), None);
        let ask = panels.go(Side::Left, r"E:\blocked".to_owned(), None);
        assert!(!panels.cancel_read(Side::Left, ask.generation + 1));
        assert!(panels.cancel_read(Side::Left, ask.generation));
        assert_eq!(names(&panels, Side::Left), ["..", "keep.txt"]);
        assert_eq!(panels.panel(Side::Left).path_box(), r"C:\old");
        assert_eq!(
            panels
                .accept_read(
                    Side::Left,
                    ReadEvent::Opened {
                        generation: ask.generation,
                        folder: ask.path,
                    },
                    None
                )
                .change,
            ReadChange::Stale
        );

        let ask = panels.go(Side::Left, r"E:\large".to_owned(), None);
        panels.accept_read(
            Side::Left,
            ReadEvent::Opened {
                generation: ask.generation,
                folder: ask.path.clone(),
            },
            None,
        );
        let listed = ReadEvent::Listed {
            generation: ask.generation,
            folder: ask.path.clone(),
            entries: (0..work::INLINE_ITEMS + 1)
                .map(|i| file(&format!("file {i}"), 1, 0))
                .collect(),
            focus: None,
        };
        assert_eq!(
            panels.accept_read(Side::Left, listed, None).change,
            ReadChange::Pending
        );
        let calculating = panels
            .take_calculation(Side::Left)
            .expect("a large listing is deferred");
        assert!(panels.cancel_read(Side::Left, ask.generation));
        assert!(
            panels
                .accept_calculation(Side::Left, calculating.run())
                .is_none()
        );
        // The folder opened but its listing never applied, so the panel
        // still shows the folder it was leaving.
        assert!(matches!(panels.panel(Side::Left).view(), View::Folder));
        assert_eq!(panels.panel(Side::Left).path_box(), r"C:\old");
        assert_eq!(names(&panels, Side::Left), ["..", "keep.txt"]);
        assert_eq!(
            panels.panel(Side::Right).reading_generation(),
            Some(other.generation)
        );
        let retry = panels
            .read_again(Side::Left)
            .expect("a cancelled reading can be retried");
        assert!(!panels.cancel_read(Side::Left, ask.generation));
        assert_eq!(
            panels.panel(Side::Left).reading_generation(),
            Some(retry.generation)
        );
    }

    /// A folder that cannot be opened while the panel reads another folder,
    /// or shows a drive that is not ready, is refused: the panel stays as it
    /// was instead of showing the failed folder's drive as not ready.
    #[test]
    fn a_failed_move_from_reading_or_not_ready_is_refused() {
        let fail = |panels: &mut Panels, path: &str| {
            let ask = panels.go(Side::Left, path.to_owned(), None);
            let event = ReadEvent::Failed {
                generation: ask.generation,
                path: path.to_owned(),
                failure: ReadFailure::NotReady,
                reason: String::new(),
            };
            panels.accept_read(Side::Left, event, None).change
        };
        let mut panels = Panels::new(&SavedPanels::default());
        assert_eq!(fail(&mut panels, r"D:\"), ReadChange::Cleared);
        assert!(matches!(
            fail(&mut panels, r"E:\x"),
            ReadChange::Refused { .. }
        ));
        assert!(matches!(
            panels.panel(Side::Left).view(),
            View::NotReady { drive } if drive == r"D:\"
        ));

        let mut panels = Panels::new(&SavedPanels::default());
        let ask = panels.go(Side::Left, r"C:\a".to_owned(), None);
        let opened = ReadEvent::Opened {
            generation: ask.generation,
            folder: r"C:\a".to_owned(),
        };
        panels.accept_read(Side::Left, opened, None);
        panels.show_reading(Side::Left);
        assert!(matches!(
            fail(&mut panels, r"E:\x"),
            ReadChange::Refused { .. }
        ));
        assert!(matches!(panels.panel(Side::Left).view(), View::Reading));
    }

    fn refuse(panels: &mut Panels, ask: &ReadAsk) {
        let event = ReadEvent::Failed {
            generation: ask.generation,
            path: ask.path.clone(),
            failure: ReadFailure::Missing,
            reason: String::new(),
        };
        panels.accept_read(Side::Left, event, None);
    }

    /// A trail that moved before the folder opened would go on from a folder
    /// that the panel never showed.
    #[test]
    fn back_returns_to_the_entry_left_and_a_refused_folder_keeps_the_trail() {
        let entries = || vec![file("a", 1, 0), file("b", 1, 0)];
        let mut panels = showing(r"C:\f", entries());
        let ask = panels.go(Side::Left, r"C:\g".to_owned(), None);
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: ask.path,
            entries: vec![],
            focus: None,
        };
        // `..`, a, b: the list has b focused when the listing comes.
        panels.accept_read(Side::Left, event, Some(2));

        let ask = panels.go_way(Side::Left, Way::Back).expect("a folder left");
        assert_eq!(ask.path, r"C:\f");
        refuse(&mut panels, &ask);
        assert!(!panels.panel(Side::Left).can_go(Way::Forward));

        let ask = panels.go_way(Side::Left, Way::Back).expect("still there");
        let place = complete(&mut panels, &ask, r"C:\f", entries());
        assert_eq!(place.focused, Some(2));
        assert!(!panels.panel(Side::Left).can_go(Way::Back));
        let ask = panels.go_way(Side::Left, Way::Forward).expect("left it");
        assert_eq!(ask.path, r"C:\g");
    }

    /// A folder shown twice would list twice, and choosing the shown folder
    /// would read it again and move the trail.
    #[test]
    fn a_visited_folder_lists_once_and_choosing_the_shown_one_goes_nowhere() {
        let mut panels = showing(r"C:\f", vec![]);
        list(&mut panels, r"C:\g", vec![]);
        list(&mut panels, r"C:\f", vec![]);
        assert_eq!(panels.panel(Side::Left).visited(), [r"C:\f", r"C:\g"]);
        assert!(panels.go_visited(Side::Left, r"C:\f").is_none());

        let ask = panels.go_visited(Side::Left, r"C:\g").expect("left it");
        complete(&mut panels, &ask, r"C:\g", vec![]);
        assert_eq!(panels.panel(Side::Left).visited(), [r"C:\f", r"C:\g"]);
        assert!(panels.panel(Side::Left).can_go(Way::Forward));
    }

    #[test]
    fn the_visited_folders_of_the_last_session_can_be_chosen() {
        let mut panels = Panels::new(&SavedPanels {
            left: SavedPanel {
                folder: Some(r"C:\f".into()),
                history: vec![r"C:\f".into(), r"C:\g".into()],
                ..SavedPanel::default()
            },
            ..SavedPanels::default()
        });
        list(&mut panels, r"C:\f", vec![]);
        assert_eq!(panels.panel(Side::Left).visited(), [r"C:\f", r"C:\g"]);
        let ask = panels.go_visited(Side::Left, r"C:\g");
        assert_eq!(ask.expect("another folder").path, r"C:\g");
    }

    #[test]
    fn a_tab_keeps_its_folder_and_sort_and_stays_hidden_when_refused() {
        let mut panels = showing(r"C:\f", vec![]);
        let first = panels.panel(Side::Left).shown_tab();
        let ask = panels.new_tab(Side::Left, Some(r"C:\g".to_owned()));
        complete(
            &mut panels,
            &ask.expect("a folder to read"),
            r"C:\g",
            vec![],
        );
        let by_size = SortSpec {
            key: SortKey::Size,
            dir: SortDir::Desc,
        };
        let ask = panels.sort(Side::Left, by_size).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\g", vec![]);
        let second = panels.panel(Side::Left).shown_tab();

        let ask = panels.show_tab(Side::Left, first).expect("another tab");
        refuse(&mut panels, &ask);
        let panel = panels.panel(Side::Left);
        assert_eq!((panel.shown_tab(), panel.folder()), (second, r"C:\g"));
        assert_eq!(panel.sort(), by_size);

        let ask = panels.close_tab(Side::Left, second).expect("another tab");
        complete(&mut panels, &ask, r"C:\f", vec![]);
        let panel = panels.panel(Side::Left);
        assert_eq!((panel.shown_tab(), panel.folder()), (first, r"C:\f"));
        assert_eq!(panel.sort(), SortSpec::default());
        assert!(!panel.has_tabs());
    }

    /// Delete acts on the selection, so an entry that the person cannot see
    /// must not stay in it.
    #[test]
    fn an_entry_that_the_filter_hides_is_not_selected() {
        let mut panels = showing(r"C:\f", vec![file("a.pdf", 1, 0), file("b.txt", 1, 0)]);
        // `..`, a.pdf, b.txt: both selected.
        panels.set_selected(Side::Left, vec![1..3].into());
        let update = panels.set_filter(Side::Left, Some("*.PDF"));
        let place = update.expect("a small folder").place;
        assert_eq!(names(&panels, Side::Left), ["..", "a.pdf"]);
        assert_eq!(place.selected.as_slice(), [1..2]);
        assert_eq!(panels.panel(Side::Left).filtered_from(), Some(2));

        list(&mut panels, r"C:\g", vec![file("b.txt", 1, 0)]);
        assert_eq!(panels.panel(Side::Left).filter_text(), None);
        assert_eq!(names(&panels, Side::Left), ["..", "b.txt"]);
    }

    /// A Go keeps the folder it leaves on screen until the listing replaces
    /// it, so the list never shows empty in between, and commands wait for
    /// the new rows (DESIGN.md: A panel).
    #[test]
    fn a_go_shows_the_old_rows_until_its_listing() {
        let mut panels = showing(r"C:\old", vec![file("keep.txt", 1, 0)]);
        let ask = panels.go(Side::Left, r"C:\new".to_owned(), None);
        let opened = ReadEvent::Opened {
            generation: ask.generation,
            folder: ask.path.clone(),
        };
        assert_eq!(
            panels.accept_read(Side::Left, opened, None).change,
            ReadChange::Opened
        );
        assert_eq!(names(&panels, Side::Left), ["..", "keep.txt"]);
        assert_eq!(panels.chosen_count(Side::Left), 0);
        complete(&mut panels, &ask, r"C:\new", vec![file("new.txt", 1, 0)]);
        assert_eq!(names(&panels, Side::Left), ["..", "new.txt"]);
    }

    /// `F5` and `F6` offer the other panel's folder as soon as it opens,
    /// not only once its listing, which takes long on a large folder or a
    /// share, has completed (#111).
    #[test]
    fn a_folder_still_read_is_the_destination() {
        let mut panels = Panels::new(&SavedPanels::default());
        let ask = panels.go(Side::Left, r"C:\a".to_owned(), None);
        assert_eq!(panels.panel(Side::Left).destination(), None);
        let opened = ReadEvent::Opened {
            generation: ask.generation,
            folder: r"C:\a".to_owned(),
        };
        panels.accept_read(Side::Left, opened, None);
        assert_eq!(panels.panel(Side::Left).destination(), Some(r"C:\a"));
    }

    /// A panel holds about 116 bytes for each entry (DESIGN.md: Memory
    /// budget): the entry itself, its row's index, and its name on the heap.
    /// A field that grows the entry would pass every other test.
    #[test]
    fn an_entry_fits_the_memory_budget() {
        assert!(size_of::<Entry>() <= 64, "{} bytes", size_of::<Entry>());
    }

    /// A change notification during a move to another folder reads
    /// nothing, because reading the old folder again would cancel the move.
    #[test]
    fn reading_again_waits_for_a_move_to_another_folder() {
        let mut panels = showing(r"C:\a", vec![]);
        let ask = panels.go(Side::Left, r"C:\b".to_owned(), None);
        assert_eq!(panels.read_again(Side::Left), None);
        complete(&mut panels, &ask, r"C:\b", vec![]);
        assert!(panels.read_again(Side::Left).is_some());
    }

    /// A panel closed before its first listing keeps its saved folder, so
    /// the next start shows it again.
    #[test]
    fn the_saved_folder_lasts_until_the_first_listing() {
        let saved = SavedPanels {
            left: SavedPanel {
                folder: Some(r"D:\x".to_owned()),
                ..SavedPanel::default()
            },
            ..SavedPanels::default()
        };
        let mut panels = Panels::new(&saved);
        let ask = panels.start_reading(Side::Left, || unreachable!("a saved folder"));
        assert_eq!(ask.expect("a folder panel reads").path, r"D:\x");
        assert_eq!(panels.saved().left.folder.as_deref(), Some(r"D:\x"));
    }

    /// A file from a newer version that names a column this one does not
    /// know keeps the panel's folder and its columns; Name is never hidden.
    #[test]
    fn an_unknown_column_name_keeps_the_panel_s_other_settings() {
        let saved: SavedPanel = serde_json::from_str(
            r#"{"folder": "D:\\x", "columns": ["owner", "writes", "name"],
                "hidden": ["owner", "size", "name", "writes"]}"#,
        )
        .expect("the panel loads");
        assert_eq!(saved.folder.as_deref(), Some(r"D:\x"));
        assert_eq!(saved.columns, [PanelColumn::Writes]);
        assert_eq!(saved.hidden, [PanelColumn::Size]);
    }

    /// A file from before a panel could hide columns names only the chosen
    /// ones, and the panel shows them after the columns it always showed.
    #[test]
    fn an_older_file_s_chosen_columns_follow_the_usual_ones() {
        let saved: SavedPanel =
            serde_json::from_str(r#"{"columns": ["writes"]}"#).expect("the panel loads");
        let panel = Panel::new(&saved);
        assert_eq!(
            panel.columns(),
            [
                PanelColumn::Name,
                PanelColumn::Ext,
                PanelColumn::Size,
                PanelColumn::DateModified,
                PanelColumn::Writes
            ]
        );
    }

    /// The path box expands environment variables, joins a relative path to
    /// the panel's folder, leaves a `%` that names nothing as typed, and
    /// takes what Copy path wrote.
    #[test]
    fn a_typed_path_is_a_full_path() {
        let var = |name: &str| {
            (name.eq_ignore_ascii_case("USERPROFILE")).then(|| r"C:\Users\me".to_owned())
        };
        assert_eq!(
            typed_path(r"%USERPROFILE%\Documents", r"D:\x", var).as_deref(),
            Some(r"C:\Users\me\Documents")
        );
        assert_eq!(
            typed_path(r"..\Other", r"D:\x\y", var).as_deref(),
            Some(r"D:\x\Other")
        );
        assert_eq!(
            typed_path(r"100%\a", r"D:\", var).as_deref(),
            Some(r"D:\100%\a")
        );
        assert_eq!(
            typed_path(r#" "D:\My photos" "#, r"D:\x", var).as_deref(),
            Some(r"D:\My photos")
        );
        assert_eq!(typed_path("  ", r"D:\", var), None);
    }

    /// A typed path that names a file shows its folder with the file
    /// focused.
    #[test]
    fn a_file_path_focuses_the_file() {
        let mut panels = showing(r"C:\", vec![]);
        let ask = panels
            .go_typed(Side::Left, r"D:\x\b.txt", |_| None)
            .expect("a path");
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: r"D:\x".to_owned(),
            entries: vec![file("a.txt", 1, 0), file("b.txt", 1, 0)],
            focus: Some(wide("b.txt")),
        };
        let change = panels.accept_read(Side::Left, event, None).change;
        assert_eq!(
            change,
            ReadChange::Listed {
                place: Place {
                    focused: Some(2),
                    selected: Arc::default(),
                },
                again: false,
                stale: false,
            }
        );
    }

    fn end(panels: &mut Panels, operations: &[(OperationId, Arc<Request>)]) -> Vec<PanelFollow> {
        panels.operations_ended(
            Arc::new(super::super::search_list::Ended {
                operations: operations.to_vec(),
                in_queue: HashSet::new(),
                taken: Arc::clone(panels.taken()),
            }),
            |id| operations.iter().any(|(ended, _)| *ended == id),
        )
    }

    #[test]
    fn a_listing_after_a_received_end_cannot_revive_an_awaited_name() {
        let mut panels = showing(r"C:\f", vec![file("a.txt", 1, 0)]);
        let id = OperationId::for_tests(53);
        panels.await_name(Side::Left, "created", None, false, id);
        let receipt = panels.observe_operations();
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        let event = ReadEvent::Listed {
            generation: ask.generation,
            folder: r"C:\f".to_owned(),
            entries: vec![file("a.txt", 1, 0)],
            focus: None,
        };
        assert_eq!(
            panels.accept_read(Side::Left, event, None).change,
            ReadChange::Pending
        );
        assert!(panels.take_calculation(Side::Left).is_none());
        let ended = Arc::new(super::super::search_list::Ended {
            operations: vec![(
                id,
                Arc::new(Request::NewFolder {
                    path: PathBuf::from(r"C:\f\created"),
                }),
            )],
            in_queue: HashSet::new(),
            taken: Arc::clone(panels.taken()),
        });
        panels.accept_operations(receipt, Some(ended), |ended| ended == id);
        let input = panels
            .take_calculation(Side::Left)
            .expect("the listing waits for the end evidence");
        panels
            .accept_calculation(Side::Left, input.run())
            .expect("the post-end listing is current");
        assert!(!panels.panel(Side::Left).is_calculating());
        assert!(panels.panel(Side::Left).awaited.is_none());
        panels.apply_changes(
            Side::Left,
            vec![FolderChange::Added(folder("created"))],
            None,
        );
        assert_eq!(panels.show_awaited(Side::Left), None);
    }

    /// gozlerd's sizes match the rows by name without regard to case; a
    /// folder it does not name stays unknown.
    #[test]
    fn folder_sizes_match_rows_by_name() {
        let mut panels = showing(
            r"C:\d",
            vec![folder("Photos"), folder("Old"), file("a", 5, 0)],
        );
        give_sizes(&mut panels, &[(r"C:\d\PHOTOS", 40)]);
        let panel = panels.panel(Side::Left);
        let sizes: Vec<Option<u64>> = (1..panel.count())
            .map(|row| panel.entry(row).expect("an entry").folder_size())
            .collect();
        // Old, Photos, a.
        assert_eq!(sizes, [None, Some(40), None]);
    }

    /// The folder sizes of the left panel, by row.
    fn folder_sizes(panels: &Panels) -> Vec<Option<u64>> {
        let panel = panels.panel(Side::Left);
        (1..panel.count())
            .map(|row| panel.entry(row).expect("an entry").folder_size())
            .collect()
    }

    #[test]
    fn sizes_by_size_come_with_their_order() {
        let entries = || vec![folder("a"), folder("b"), file("f", 1, 0)];
        let mut panels = showing(r"C:\d", entries());
        let sort = SortSpec {
            key: SortKey::Size,
            dir: SortDir::Desc,
        };
        let ask = panels.sort(Side::Left, sort).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\d", entries());
        panels.set_focused(Side::Left, Some(1));
        panels.set_anchor(Side::Left, Some(2));
        give_sizes(&mut panels, &[(r"C:\d\a", 10), (r"C:\d\b", 90)]);
        let update = panels
            .take_update(Side::Left)
            .expect("sizes and order publish together");
        assert_eq!(update.place.focused, Some(2));
        assert_eq!(panels.anchor(Side::Left), Some(1));
        assert_eq!(names(&panels, Side::Left), ["..", "b", "a", "f"]);
        assert_eq!(folder_sizes(&panels), [Some(90), Some(10), None]);

        panels.apply_changes(Side::Left, vec![FolderChange::Added(folder("c"))], None);
        assert_eq!(names(&panels, Side::Left), ["..", "b", "a", "c", "f"]);
    }

    #[test]
    fn sorting_by_hidden_counts_requests_them_and_reorders_on_reply() {
        let entries = || vec![folder("a"), folder("b"), folder("c"), file("f", 1, 0)];
        for (column, expected) in [
            (PanelColumn::Files, ["..", "c", "b", "a", "f"]),
            (PanelColumn::Folders, ["..", "b", "c", "a", "f"]),
        ] {
            let mut panels = showing(r"C:\d", entries());
            assert!(!panels.panel(Side::Left).shows(column));
            let key = column.sort_key().expect("the header sorts by its count");
            let sort = SortSpec::default_for(key);
            let ask = panels.sort(Side::Left, sort).unwrap();
            complete(&mut panels, &ask, r"C:\d", entries());
            let generation = Generation(7);
            let ask = panels.ask_sizes(Side::Left, generation);
            assert!(matches!(ask, Some(Ask::FolderSizes(Side::Left, ask)) if ask.needs.counts));

            let mut answer = crate::core::results::tests::chunk(0, 2, 2);
            let rows = Arc::make_mut(&mut answer.rows);
            for (row, (path, files, folders)) in
                rows.iter_mut().zip([(r"C:\d\b", 0, 3), (r"C:\d\c", 2, 0)])
            {
                row.path = path.into();
                row.is_dir = true;
                row.counts = Some(gozler_core::index::Counts { files, folders });
            }
            assert!(panels.accept_sizes(Side::Left, generation, Outcome::Rows(answer)));
            assert_eq!(names(&panels, Side::Left), expected);
        }
    }

    /// Going up in a panel sorted by Size shows the listing before gozlerd
    /// gives its sizes (DESIGN.md: A panel, owner ruling): the folders by
    /// name, the folder it came from focused, and no sum while the sizes are
    /// asked. The sizes then sort the folders again, and the focus and the
    /// selection stay on their entries.
    #[test]
    fn going_up_sorted_by_size_shows_the_listing_before_its_sizes() {
        let mut panels = showing(r"C:\d\b", vec![file("x", 1, 0)]);
        let sort = SortSpec {
            key: SortKey::Size,
            dir: SortDir::Desc,
        };
        let ask = panels.sort(Side::Left, sort).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\d\b", vec![file("x", 1, 0)]);
        let ask = panels.go_up(Side::Left).expect("the folder has a parent");
        let entries = vec![folder("a"), folder("b"), folder("c")];
        let place = complete(&mut panels, &ask, r"C:\d", entries);
        assert_eq!(names(&panels, Side::Left), ["..", "a", "b", "c"]);
        assert_eq!(place.focused, Some(2));
        panels.set_selected(Side::Left, vec![1..2].into());
        panels.ask_sizes(Side::Left, Generation(6));
        assert_eq!(panels.panel(Side::Left).counts().size, None);

        give_sizes(
            &mut panels,
            &[(r"C:\d\a", 10), (r"C:\d\b", 5), (r"C:\d\c", 90)],
        );
        let update = panels
            .take_update(Side::Left)
            .expect("sizes and order publish together");
        assert_eq!(names(&panels, Side::Left), ["..", "c", "a", "b"]);
        assert_eq!(update.place.focused, Some(3));
        assert_eq!(update.place.selected.as_ref(), &[2..3]);
    }

    /// Reading the shown folder again keeps the folder sizes the panel
    /// knows, which the reading thread gives the listing before it sorts;
    /// another folder gets none.
    #[test]
    fn reading_again_keeps_the_folder_sizes() {
        let entries = || vec![folder("Photos"), folder("Old")];
        let mut panels = showing(r"C:\d", entries());
        give_sizes(&mut panels, &[(r"C:\d\Photos", 40)]);
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        complete(&mut panels, &ask, r"C:\d", entries());
        // Old, Photos.
        assert_eq!(folder_sizes(&panels), [None, Some(40)]);
        let ask = panels.go(Side::Left, r"C:\e".to_owned(), None);
        assert!(ask.sizes.values().is_empty());
    }

    /// Asks for the left panel's folder sizes, and answers with gozlerd's
    /// `rows`, each a folder's path and size.
    fn give_sizes(panels: &mut Panels, rows: &[(&str, u64)]) {
        let ask = panels.ask_sizes(Side::Left, Generation(7));
        assert!(matches!(ask, Some(Ask::FolderSizes(Side::Left, _))));
        let rows = rows
            .iter()
            .map(|(path, size)| gozler_core::proto::ResultItem {
                path: (*path).to_owned(),
                path_u16: None,
                size: Some(*size),
                mtime_ft: None,
                created_ft: None,
                is_dir: true,
                attributes: None,
                counts: None,
                identity: None,
                writes: None,
            })
            .collect();
        let chunk = super::super::fetch::Chunk {
            start: 0,
            rows,
            total: 1,
            volumes_incomplete: false,
            metadata_pending: false,
            writes_partial: false,
            sums: None,
            skipped: Vec::new(),
            rest_follows: false,
            made: None,
        };
        assert!(panels.accept_sizes(Side::Left, Generation(7), Outcome::Rows(chunk)));
    }

    /// An empty folder's status line says "0 items" without a sum.
    #[test]
    fn an_empty_folder_counts_no_bytes() {
        let panels = showing(r"C:\e", vec![]);
        assert_eq!(
            panels.panel(Side::Left).counts(),
            Counts {
                items: 0,
                selected: None,
                size: None,
            }
        );
    }

    /// Until a folder's first sizes arrive, its status line shows no sum,
    /// which would flash "(5 bytes, 1 unknown)" on each move into a folder
    /// with a subfolder (#114); once they did, a later ask, as after a
    /// change or a new listing of the folder, keeps the sum.
    #[test]
    fn the_first_size_wait_ends_only_on_its_reply_or_its_own_expiry() {
        let mut panels = showing(r"C:\d", vec![folder("Photos"), file("a", 5, 0)]);
        panels.ask_sizes(Side::Left, Generation(6));
        assert_eq!(panels.panel(Side::Left).counts().size, None);
        assert!(!panels.expire_sizes(Side::Left, Generation(5)));
        assert_eq!(panels.panel(Side::Left).counts().size, None);
        assert!(panels.expire_sizes(Side::Left, Generation(6)));
        assert_eq!(
            panels
                .panel(Side::Left)
                .counts()
                .size
                .map(|size| size.unknown),
            Some(1)
        );
        give_sizes(&mut panels, &[]);
        panels.ask_sizes(Side::Left, Generation(8));
        let size = panels.panel(Side::Left).counts().size;
        assert_eq!(size.map(|size| size.unknown), Some(1));
        let ask = panels.read_again(Side::Left).expect("a folder shows");
        let entries = vec![folder("Photos"), file("a", 5, 0)];
        complete(&mut panels, &ask, r"C:\d", entries);
        panels.ask_sizes(Side::Left, Generation(9));
        let size = panels.panel(Side::Left).counts().size;
        assert_eq!(size.map(|size| size.unknown), Some(1));
    }

    /// While the service restarts, as during an update, each request for the
    /// sizes fails, which says nothing about the sizes that show.
    #[test]
    fn a_failed_request_keeps_the_known_sizes() {
        let mut panels = showing(r"C:\d", vec![folder("Photos")]);
        give_sizes(&mut panels, &[(r"C:\d\Photos", 40)]);
        panels.ask_sizes(Side::Left, Generation(8));
        let failed = Outcome::Failed(crate::core::fetch::DaemonFailure::NotReady);
        assert!(panels.accept_sizes(Side::Left, Generation(8), failed));
        assert_eq!(folder_sizes(&panels), [Some(40)]);
    }

    /// A large selection is counted on a thread; without a size until then,
    /// the status line would blink with each row that the person adds.
    #[test]
    fn the_last_count_shows_until_a_large_selection_is_counted() {
        let entries = (0..1_100)
            .map(|i| file(&format!("item {i:04}"), 1, 0))
            .collect();
        let mut panels = showing(r"C:\d", entries);
        let shown = |panels: &Panels| {
            let counts = panels.panel(Side::Left).counts();
            (counts.selected, counts.size.map(|size| size.bytes))
        };
        let count = |panels: &mut Panels| {
            let input = panels.take_count(Side::Left).expect("a large count defers");
            assert!(panels.accept_count(Side::Left, input.run()));
        };
        panels.set_selected(Side::Left, vec![1..1_051].into());
        count(&mut panels);
        assert_eq!(shown(&panels), (Some(1_050), Some(1_050)));
        panels.set_selected(Side::Left, vec![1..1_052].into());
        assert_eq!(shown(&panels), (Some(1_050), Some(1_050)));
        count(&mut panels);
        assert_eq!(shown(&panels), (Some(1_051), Some(1_051)));
    }

    /// The status line sums the known sizes of the counted entries, and
    /// counts the folders whose size is unknown beside the sum.
    #[test]
    fn the_sum_counts_an_unknown_folder() {
        let mut panels = showing(
            r"C:\d",
            vec![folder("Photos"), folder("Old"), file("a", 5, 0)],
        );
        give_sizes(&mut panels, &[(r"C:\d\Photos", 100)]);
        // `..`, Old, Photos, a.
        assert_eq!(
            panels.panel(Side::Left).counts(),
            Counts {
                items: 3,
                selected: None,
                size: Some(Totals {
                    bytes: 105,
                    unknown: 1,
                }),
            }
        );
        panels.set_selected(Side::Left, vec![2..4].into());
        assert_eq!(
            panels.panel(Side::Left).counts(),
            Counts {
                items: 3,
                selected: Some(2),
                size: Some(Totals {
                    bytes: 105,
                    unknown: 0,
                }),
            }
        );
    }

    /// `Esc` and `Backspace` in a search panel must show the searched folder
    /// again with the row that was focused (DESIGN.md: Search in a panel).
    #[test]
    fn leaving_a_search_shows_the_folder_with_its_row_focused() {
        let mut panels = Panels::new(&SavedPanels::default());
        let entries = || vec![file("a.txt", 1, 0), file("b.txt", 1, 0)];
        list(&mut panels, r"C:\a", entries());
        // `..` is row 0.
        panels.set_focused(Side::Left, Some(2));
        assert!(panels.enter_search(Side::Left));
        let ask = panels.leave_search(Side::Left).expect("the panel searches");
        assert_eq!(ask.path, r"C:\a");
        let opened = ReadEvent::Opened {
            generation: ask.generation,
            folder: ask.path.clone(),
        };
        panels.accept_read(Side::Left, opened, None);
        let place = complete(&mut panels, &ask, r"C:\a", entries());
        assert!(matches!(panels.panel(Side::Left).view(), View::Folder));
        assert_eq!(place.focused, Some(2));
    }

    /// A search sorted by Folder must not leave the folder, or `ui.json`,
    /// with an order that no header of a folder panel shows.
    #[test]
    fn a_sort_by_folder_ends_with_the_search() {
        let mut panels = Panels::new(&SavedPanels::default());
        list(&mut panels, r"C:\a", Vec::new());
        let by_size = SortSpec::default_for(SortKey::Size);
        panels.sort(Side::Left, by_size);
        panels.enter_search(Side::Left);
        let by_folder = SortSpec::default_for(SortKey::Path);
        assert_eq!(panels.sort(Side::Left, by_folder), None);
        assert_eq!(panels.panel(Side::Left).sort(), by_folder);
        assert_eq!(panels.saved().left.sort, by_size);
        let ask = panels.leave_search(Side::Left).expect("the panel searches");
        assert_eq!(ask.sort, by_size);
    }

    /// T3: the first `Esc` must never drop a search whose results are
    /// selected.
    #[test]
    fn the_first_esc_clears_the_selection_and_keeps_the_search() {
        let mut panels = Panels::new(&SavedPanels::default());
        list(&mut panels, r"C:\a", Vec::new());
        panels.enter_search(Side::Left);
        assert_eq!(panels.leave_on_escape(Side::Left, true), None);
        assert!(panels.leave_on_escape(Side::Left, false).is_some());
    }

    /// T7: a drive's root ends in a separator, which shifts the count of
    /// components by one, and a malformed reply must not slice past the end.
    #[test]
    fn the_folder_cell_is_the_path_below_the_searched_folder() {
        let searched = r"C:\Users\me";
        assert_eq!(
            relative_folder(searched, r"C:\Users\me\Projects\Accounts\a.txt"),
            r"Projects\Accounts"
        );
        assert_eq!(relative_folder(searched, r"C:\Users\me\a.txt"), "");
        assert_eq!(relative_folder(r"C:\", r"C:\a\b.txt"), "a");
        assert_eq!(relative_folder(searched, r"C:\x.txt"), "C:");
    }
}
