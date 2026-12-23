//! Commander mode's controls and handlers (DESIGN.md: Commander mode). `core::panel`
//! decides what each panel shows; these handlers read each list's [`Place`],
//! submit folder work through the work owner, and show what the model says.
//! The list owns the focus and the selection, as Search's list does (DESIGN.md:
//! The selection).

use super::super::dialogs::{NewFolder, SelectFiles, TransferMode, TransferStart};
use super::super::icons::Changed;
use super::super::work::{Load, Loaded, Save, Source};
use super::favorites::{self, FAVORITE_IDS};
use super::rename::{Renaming, cleared};
use super::selection::{Origin, Scroll};
use super::{MainWindow, MeasuredColumn, ModalStep, Selected, Timer, command_title, measure_fits};
use crate::core::captions::{self, DialogCaptions, PanelCaptions};
use crate::core::commands::{self, CommandId, Mark, MenuItem, MenuNode, PanelAction, PanelKey};
use crate::core::fetch::{List, Purpose};
use crate::core::ids::ControlId;
use crate::core::ids::DialogId;
use crate::core::layout::column_sizing::{ColumnFit, ColumnSizing, NewRows};
use crate::core::layout::{Body, PanelLayout, Px, Rect};
use crate::core::model::{Accepted, Areas, Effect, Navigation, TakenShown};
use crate::core::open::{Entries, EntryAction};
use crate::core::panel::{
    self, Entered, FolderChange, LookIn, Matcher, PanelColumn, PanelFollow, PanelUpdate,
    Panels as PanelState, Paths, Place, QuickAction, ReadAccepted, ReadAsk, ReadChange, ReadEvent,
    ReadFailure, Row, Side, TakenRows, UpdatedKind, View,
};
use crate::core::selection::{Change, Kinds, Matches, Rule, SELECTION_LIMIT};
use crate::core::settings::Mode;
use crate::core::work::Waiting;
use crate::win::controls::{
    Button, ComboBox, DropDownList, Edit, GlyphLabel, Label, ListColumn, ListView,
};
use crate::win::dialog::DialogEnd;
use crate::win::folder::{self, PanelEvent, Removal};
use crate::win::notify::{CustomDraw, DispInfo, DrawAnswer, DrawStage, ListNotify};
use crate::win::toolbar::Toolbar;
use crate::win::{self, Hwnd, shell};
use gozler_core::types::{SortDir, SortKey, SortSpec};
use gozler_core::winpath::parent_of;
use gozler_fileops::Request;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Foundation::LRESULT;

/// A panel asks gozlerd for its folder sizes and reads its free space this
/// long after the last change in its folder (DESIGN.md: Folder sizes).
const SETTLE_MS: u32 = 500;

/// A panel that goes to a folder keeps showing the folder it leaves until
/// the new listing replaces it in one update, so the list never shows empty
/// in between; a listing that takes longer than this shows the new folder
/// reading (DESIGN.md: A panel).
const READING_MS: u32 = crate::core::work::BUSY.as_millis() as u32;

/// gozlerd applies a change from the volume's journal after the disk has
/// it, so a panel asks for its sizes once more this long after an
/// operation in it ends.
const AGAIN_MS: u32 = 2_000;

/// A drive's item ID in the drive menu is this plus its letter's index, below
/// the favorites' IDs ([`FAVORITE_IDS`]).
const DRIVE_IDS: u16 = 0x900;

/// One panel's controls, created in Tab order. The message and its buttons come
/// before the list, so they lie above it (`ListView::create`). A search
/// panel shows its search box and Look in in the path box's place
/// (DESIGN.md: Search in a panel).
pub(super) struct PanelControls {
    pub(super) changed: Cell<ListChanged>,
    pub(super) typed: std::cell::RefCell<Option<String>>,
    pub(super) tabs: Toolbar,
    pub(super) drive: Button,
    /// The path box, whose list holds the folders the panel showed
    /// (DESIGN.md: Back and Forward).
    pub(super) visited: ComboBox,
    /// The text box of `visited`, which has the focus.
    pub(super) path: Edit,
    /// The folder picked from the list of `visited`, until it closes.
    pub(super) picked: RefCell<Option<String>>,
    pub(super) search: Edit,
    /// Right before its list, so its access key focuses the list.
    pub(super) look_in_label: Label,
    pub(super) look_in: DropDownList,
    pub(super) message: Label,
    pub(super) retry: Button,
    pub(super) choose_drive: Button,
    pub(super) list: ListView,
    pub(super) filter_icon: GlyphLabel,
    pub(super) filter: Edit,
    filter_count: Label,
    pub(super) counts: Label,
    /// The quick search box, in the status line's place while it is open.
    pub(super) quick: Edit,
    pub(super) free: Label,
    /// A search panel's focused result's folder, while it searches all
    /// drives.
    pub(super) folder: Label,
    /// Where the controls show the panel searching, `None` for a folder
    /// panel: which controls show, and the status line's parts
    /// ([`Panels::show_panel_kind`]).
    pub(super) kind: Cell<Option<LookIn>>,
    /// The columns the list shows, which the model's change of the
    /// panel's columns reaches only through [`Panels::show_panel_kind`].
    columns: RefCell<Vec<PanelColumn>>,
    /// When the list's columns fill. A panel's header menu only chooses
    /// columns, so Auto fit stays on.
    pub(super) column_sizing: std::cell::RefCell<ColumnSizing>,
}

impl PanelControls {
    pub(super) fn create(parent: Hwnd, side: Side) -> windows::core::Result<PanelControls> {
        use ControlId as C;
        let ids = match side {
            Side::Left => [
                C::LeftTabs,
                C::LeftDrive,
                C::LeftPath,
                C::LeftSearch,
                C::LeftLookInLabel,
                C::LeftLookIn,
                C::LeftMessage,
                C::LeftRetry,
                C::LeftChooseDrive,
                C::LeftPanel,
                C::LeftFilterIcon,
                C::LeftFilter,
                C::LeftFilterCount,
                C::LeftCounts,
                C::LeftQuick,
                C::LeftFree,
                C::LeftFolder,
            ],
            Side::Right => [
                C::RightTabs,
                C::RightDrive,
                C::RightPath,
                C::RightSearch,
                C::RightLookInLabel,
                C::RightLookIn,
                C::RightMessage,
                C::RightRetry,
                C::RightChooseDrive,
                C::RightPanel,
                C::RightFilterIcon,
                C::RightFilter,
                C::RightFilterCount,
                C::RightCounts,
                C::RightQuick,
                C::RightFree,
                C::RightFolder,
            ],
        };
        let [
            tabs,
            drive,
            path,
            search,
            look_in_label,
            look_in,
            message,
            retry,
            choose_drive,
            list,
            filter_icon,
            filter,
            filter_count,
            counts,
            quick,
            free,
            folder,
        ] = ids.map(ControlId::id);
        let tabs = Toolbar::create_tabs(parent, tabs)?;
        let drive = Button::create_drop_down(parent, drive)?;
        let (visited, path) = ComboBox::create(parent, path)?;
        let controls = PanelControls {
            changed: Cell::new(ListChanged::Nothing),
            typed: std::cell::RefCell::new(None),
            tabs,
            drive,
            visited,
            path,
            picked: RefCell::new(None),
            search: Edit::create(parent, search)?,
            look_in_label: Label::create(parent, look_in_label)?,
            look_in: DropDownList::create(parent, look_in)?,
            message: Label::create_centred(parent, message)?,
            retry: Button::create(parent, retry)?,
            choose_drive: Button::create(parent, choose_drive)?,
            list: ListView::create(parent, list)?,
            filter_icon: GlyphLabel::create(parent, filter_icon)?,
            filter: Edit::create(parent, filter)?,
            filter_count: Label::create_right_heading(parent, filter_count)?,
            counts: Label::create_heading(parent, counts)?,
            quick: Edit::create_echo(parent, quick)?,
            free: Label::create_right_heading(parent, free)?,
            folder: Label::create_right_path(parent, folder)?,
            kind: Cell::new(None),
            // `show_panel_kind` inserts the panel's columns before the panels
            // start.
            columns: RefCell::new(Vec::new()),
            column_sizing: std::cell::RefCell::new(ColumnSizing::new(true)),
        };
        controls.list.focus_on_click()?;
        controls.list.ask_before_selecting()?;
        controls.list.allow_name_edits()?;
        Ok(controls)
    }

    /// Every control, which the window shows only in Commander mode.
    pub(super) fn hwnds(&self) -> [Hwnd; 17] {
        [
            self.tabs.hwnd(),
            self.filter_icon.hwnd(),
            self.filter.hwnd(),
            self.filter_count.hwnd(),
            self.drive.hwnd(),
            self.visited.hwnd(),
            self.search.hwnd(),
            self.look_in_label.hwnd(),
            self.look_in.hwnd(),
            self.message.hwnd(),
            self.retry.hwnd(),
            self.choose_drive.hwnd(),
            self.list.hwnd(),
            self.counts.hwnd(),
            self.quick.hwnd(),
            self.free.hwnd(),
            self.folder.hwnd(),
        ]
    }

    /// Where each control goes, the quick search box over the whole status
    /// line, and the counts in its left half while the panel searches all
    /// drives. The message and its buttons go where their text needs
    /// ([`Panels::show_panel`]).
    pub(super) fn placed(&self, layout: &PanelLayout) -> Vec<(Hwnd, Rect)> {
        let line = Rect {
            width: layout.free.right() - layout.counts.x,
            ..layout.counts
        };
        let counts = match self.kind.get() {
            Some(LookIn::AllDrives) => layout.counts_half,
            Some(LookIn::ThisFolder) | None => layout.counts,
        };
        let mut placed = vec![
            (self.drive.hwnd(), layout.drive),
            (self.visited.hwnd(), with_open_list(layout.path)),
            (self.search.hwnd(), layout.search),
            (self.look_in_label.hwnd(), layout.look_in_label),
            (self.look_in.hwnd(), with_open_list(layout.look_in)),
            (self.list.hwnd(), layout.list),
            (self.counts.hwnd(), counts),
            (self.quick.hwnd(), line),
            (self.free.hwnd(), layout.free),
            (self.folder.hwnd(), layout.folder),
        ];
        placed.extend(layout.tabs.map(|tabs| (self.tabs.hwnd(), tabs)));
        if let Some(filter) = layout.filter {
            placed.extend([
                (self.filter_icon.hwnd(), filter.icon),
                (self.filter.hwnd(), filter.input),
                (self.filter_count.hwnd(), filter.count),
            ]);
        }
        placed
    }

    /// The columns the list shows.
    pub(super) fn columns(&self) -> Vec<PanelColumn> {
        self.columns.borrow().clone()
    }

    /// The column the list shows at `index`.
    pub(super) fn column(&self, index: usize) -> Option<PanelColumn> {
        self.columns.borrow().get(index).copied()
    }
}

/// What a panel's list changed since the panel last read it: a change of
/// the selection also reads the focus, so the later variant includes the
/// earlier ([`Panels::read_selection`]).
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ListChanged {
    #[default]
    Nothing,
    Focus,
    Selection,
}

/// A folder that `side` could not open, whose message box waits for the
/// other events of its wake ([`super::ModalStep::PanelRefused`]).
pub(super) struct Refused {
    side: Side,
    path: String,
    failure: ReadFailure,
    /// Windows' reason, such as "Access is denied."
    reason: String,
    /// The path the person typed, which the path box shows again.
    typed: Option<String>,
}

/// Where a control with a drop-down list goes, whose height includes its open
/// list: ten times the box's height fits Match's five modes, and longer lists
/// scroll.
pub(super) fn with_open_list(closed: Rect) -> Rect {
    Rect {
        height: Px(closed.height.0 * 10),
        ..closed
    }
}

/// Sets `control`'s text when it differs, so an update that changes
/// nothing does not repaint it.
fn show_text(control: Hwnd, text: &str) {
    if control.text() != text {
        control.set_text(text);
    }
}

/// The folder a panel that saved none shows the first time: Documents on
/// the left and Downloads on the right, the two folders a person copies
/// between most (DESIGN.md: A panel).
fn first_folder(side: Side) -> String {
    let folder = match side {
        Side::Left => shell::documents(),
        Side::Right => shell::downloads(),
    };
    folder.unwrap_or_else(|_| r"C:\".to_owned())
}

pub(super) struct Panels {
    pub(super) sides: [PanelControls; 2],
    /// Search stays visible until both panels have their initial listings.
    entering: RefCell<Option<Entering>>,
    pub(super) renaming: Renaming,
}

struct Entering {
    side: Side,
    origin: Navigation,
}

impl Panels {
    pub(super) fn panel(&self, side: Side) -> &PanelControls {
        &self.sides[side.index()]
    }

    pub(super) fn create(parent: Hwnd) -> windows::core::Result<Self> {
        Ok(Self {
            sides: [
                PanelControls::create(parent, Side::Left)?,
                PanelControls::create(parent, Side::Right)?,
            ],
            entering: RefCell::new(None),
            renaming: Renaming::default(),
        })
    }
}

impl MainWindow {
    pub(super) fn panel(&self, side: Side) -> &PanelControls {
        &self.controls().panels.sides[side.index()]
    }
}

impl Panels {
    pub(super) fn on_control(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        event: crate::win::notify::ControlEvent,
    ) -> bool {
        if self.tabs_clicked(window, event) {
            return true;
        }
        if self.name_box(event.sender()).is_some() {
            self.name_typed(window, hwnd, event.sender());
        } else if let Some(side) = self.panel_search(event.sender()) {
            let search = self.panel(side).search;
            if search.changed(event) {
                self.on_panel_search_text(window, hwnd, side);
            } else if search.focused(event) {
                self.activate_panel(window, side, false);
            }
        } else if let Some(side) = self.panel_filter(event.sender()) {
            let filter = self.panel(side).filter;
            if filter.changed(event) {
                let open = (window.model.borrow().panels().panel(side))
                    .filter_text()
                    .is_some();
                if open {
                    self.set_filter(window, hwnd, side, Some(&filter.text()));
                }
            } else if filter.focused(event) {
                self.activate_panel(window, side, false);
            }
        } else if let Some(side) = self.panel_look_in(event.sender()) {
            let look_in = self.panel(side).look_in;
            if look_in.selection_changed(event) {
                self.on_look_in(window, hwnd, side);
            }
        } else if let Some(side) = self.panel_path(event.sender()) {
            let c = self.panel(side);
            if c.visited.focused(event) {
                self.activate_panel(window, side, false);
            } else if c.visited.unfocused(event) {
                // A path left without Enter goes back.
                self.show_panel(window, side);
            } else if c.visited.opening(event) {
                self.list_visited(window, side);
            } else if c.visited.chosen(event) {
                c.picked.replace(c.visited.picked());
            } else if c.visited.closed(event) {
                self.visited_closed(window, side);
            }
        } else if let Some(side) = Side::BOTH
            .into_iter()
            .find(|side| self.panel(*side).retry.clicked(event))
        {
            self.activate_panel(window, side, true);
            self.panel_message_clicked(window, hwnd, side);
        } else if let Some(side) = Side::BOTH.into_iter().find(|side| {
            let panel = self.panel(*side);
            panel.drive.clicked(event) || panel.choose_drive.clicked(event)
        }) {
            self.drive_menu(window, hwnd, side);
        } else {
            return false;
        }
        true
    }
}

fn drive_id(letter: char) -> u16 {
    DRIVE_IDS + (u32::from(letter) - u32::from('A')) as u16
}

/// What a row's icon is looked up by.
enum RowIcon {
    /// `..`'s icon ([`Icons::up`](super::super::icons::Icons::up)).
    Up,
    /// An entry's or a result's name and whether it is a folder.
    Item(String, bool),
}

fn icon_of(row: Row) -> RowIcon {
    match row {
        Row::Up => RowIcon::Up,
        Row::Entry(entry) => RowIcon::Item(entry.display_name(), entry.is_folder()),
        Row::Result(item) => RowIcon::Item(panel::last_name(&item.path).to_owned(), item.is_dir),
    }
}

/// `side`'s row at `index` with its text, also when a delete or a move took
/// a search panel's result, which then shows struck through, as Search's
/// list shows it (DESIGN.md: Search in a panel).
fn shown_or_taken(panels: &PanelState, side: Side, index: u64) -> Option<Row<'_>> {
    match panels.search(side) {
        Some(search) => search.list.results().row(index).map(Row::Result),
        None => panels.row(side, index),
    }
}

impl Panels {
    /// The panel whose list is `control`.
    pub(super) fn panel_list(&self, control: Hwnd) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .find(|side| self.panel(*side).list.hwnd() == control)
    }

    /// The panel whose list's header shows at `point`, in screen
    /// coordinates.
    pub(super) fn header_at(&self, point: (i32, i32)) -> Option<Side> {
        Side::BOTH.into_iter().find(|side| {
            let list = self.panel(*side).list;
            list.hwnd().is_visible() && list.header().screen_rect().contains(point)
        })
    }

    /// The panel whose path box is `control`, or holds it.
    pub(super) fn panel_path(&self, control: Hwnd) -> Option<Side> {
        Side::BOTH.into_iter().find(|side| {
            let c = self.panel(*side);
            c.path.hwnd() == control || c.visited.hwnd() == control
        })
    }

    /// The panel whose search box is `control`.
    pub(super) fn panel_search(&self, control: Hwnd) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .find(|side| self.panel(*side).search.hwnd() == control)
    }

    /// The panel whose filter's box is `control`.
    pub(super) fn panel_filter(&self, control: Hwnd) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .find(|side| self.panel(*side).filter.hwnd() == control)
    }

    /// The panel whose Look in list is `control`.
    pub(super) fn panel_look_in(&self, control: Hwnd) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .find(|side| self.panel(*side).look_in.hwnd() == control)
    }

    /// `side`'s place in the window's layout, while Commander mode shows.
    pub(super) fn panel_layout(&self, window: &MainWindow, side: Side) -> Option<PanelLayout> {
        match &window.created().layout.borrow().as_ref()?.body {
            Body::Commander { panels, .. } => Some(panels[side.index()]),
            Body::Search(_) => None,
        }
    }

    /// The list's place, after the panel has read a selection the list
    /// changed, so the place and the panel agree.
    pub(super) fn place(&self, window: &MainWindow, side: Side) -> Place {
        self.read_selection(window, side, true);
        window.model.borrow().panels().place(side)
    }

    /// Shows the rows of `side` with `place`, where the list showed
    /// `shown`, scrolled as `scroll` says. A remap preserves an accepted
    /// selection command.
    fn show_place(
        &self,
        window: &MainWindow,
        side: Side,
        shown: &Place,
        place: &Place,
        scroll: Scroll,
        keep_action: bool,
    ) {
        let count = window.model.borrow().panels().panel(side).count();
        let paused = (shown != place || self.panel(side).list.count() != count)
            .then(|| self.pause_name_edit(side))
            .flatten();
        let unselected = paused.as_ref().map(|_| cleared(shown));
        window.show_native_place(
            List::Panel(side),
            unselected.as_ref().unwrap_or(shown),
            place,
            Origin::Remap {
                keep_action,
                scroll,
            },
        );
        self.show_panel_sort(window, side);
        if let Some(edit) = paused {
            self.resume_name_edit(window, side, edit);
        }
    }

    /// Shows everything of `side` but its rows: the drive button, the path
    /// box or the search row, the status line or the quick search box, and
    /// the list's message and Retry, placed for their text. A path box with
    /// the focus keeps what the person types.
    pub(super) fn show_panel(&self, window: &MainWindow, side: Side) {
        self.fit_rows(window);
        let placed = self.panel_layout(window, side);
        let mut moves = Vec::new();
        let mut shown = Vec::new();
        self.prepare_panel(window, side, placed.as_ref(), &mut moves, &mut shown);
        win::place_children(&moves, &shown);
        if side == window.model.borrow().panels().active() {
            window.update_status();
        }
    }

    /// Lays the window out again when the tab row or a filter's row came or
    /// went.
    fn fit_rows(&self, window: &MainWindow) {
        let panes = window.model.borrow().panes();
        let mut stale = false;
        for side in Side::BOTH {
            let c = self.panel(side);
            let filtering = panes.filtering[side.index()];
            if !filtering && Hwnd::focused() == Some(c.filter.hwnd()) {
                c.list.hwnd().focus();
            }
            stale |= self.panel_layout(window, side).is_some_and(|placed| {
                placed.tabs.is_some() != panes.tabs || placed.filter.is_some() != filtering
            });
        }
        if stale {
            window.layout(self.panel(Side::Left).list.hwnd().parent());
        }
    }

    pub(super) fn prepare_panel(
        &self,
        window: &MainWindow,
        side: Side,
        placed: Option<&PanelLayout>,
        moves: &mut Vec<(Hwnd, Rect)>,
        shown: &mut Vec<(Hwnd, bool)>,
    ) {
        window.retire_model();
        let panes = window.model.borrow().panes();
        if panes.inspector
            && panes.maximized
            && panes.content == crate::core::layout::InspectorContent::Transfers
        {
            shown.extend(self.panel(side).hwnds().map(|hwnd| (hwnd, false)));
            return;
        }
        self.show_panel_kind(window, side);
        let captions = PanelCaptions::new(&window.model.borrow(), side, &*window.numbers.borrow());
        let c = self.panel(side);
        let kind = c.kind.get();
        show_text(c.drive.hwnd(), &captions.drive);
        if Hwnd::focused() != Some(c.path.hwnd()) {
            show_text(c.path.hwnd(), &captions.path);
        }
        show_text(c.counts.hwnd(), &captions.counts);
        show_text(c.quick.hwnd(), &captions.counts);
        show_text(c.free.hwnd(), &captions.free);
        show_text(c.folder.hwnd(), &captions.folder);
        show_text(c.filter_count.hwnd(), &captions.filtered);
        self.show_tabs(window, side, placed.and_then(|placed| placed.tabs));
        if let Some(look_in) = kind {
            c.look_in
                .select(LookIn::ALL.iter().position(|l| *l == look_in).unwrap_or(0));
        }
        let visible = self.panel_visible(window);
        let all_drives = kind == Some(LookIn::AllDrives);
        shown.extend([
            (c.tabs.hwnd(), visible && panes.tabs),
            (c.drive.hwnd(), visible),
            (c.list.hwnd(), visible),
            (c.visited.hwnd(), visible && kind.is_none()),
            (c.quick.hwnd(), visible && captions.quick),
            (c.counts.hwnd(), visible && !captions.quick),
            (c.free.hwnd(), visible && !captions.quick && !all_drives),
            (c.folder.hwnd(), visible && !captions.quick && all_drives),
        ]);
        for control in [c.search.hwnd(), c.look_in_label.hwnd(), c.look_in.hwnd()] {
            shown.push((control, visible && kind.is_some()));
        }
        for control in [c.filter_icon.hwnd(), c.filter.hwnd(), c.filter_count.hwnd()] {
            shown.push((control, visible && panes.filtering[side.index()]));
        }
        if let Some(placed) = placed {
            moves.extend(c.placed(placed));
        }
        self.prepare_panel_message(window, side, placed, moves, shown);
        window.controls().key_bar.update_key_bar(window);
    }

    fn panel_visible(&self, window: &MainWindow) -> bool {
        let model = window.model.borrow();
        let panes = model.panes();
        model.mode() == Mode::Commander
            && !(panes.inspector
                && panes.maximized
                && panes.content == crate::core::layout::InspectorContent::Transfers)
    }

    pub(super) fn show_panel_message(&self, window: &MainWindow, side: Side) {
        let placed = self.panel_layout(window, side);
        let mut moves = Vec::new();
        let mut shown = Vec::new();
        self.prepare_panel_message(window, side, placed.as_ref(), &mut moves, &mut shown);
        win::place_children(&moves, &shown);
    }

    fn prepare_panel_message(
        &self,
        window: &MainWindow,
        side: Side,
        placed: Option<&PanelLayout>,
        moves: &mut Vec<(Hwnd, Rect)>,
        shown: &mut Vec<(Hwnd, bool)>,
    ) {
        let folder_slow = window
            .created()
            .work
            .borrow()
            .folders
            .waiting(side, Instant::now())
            == Some(Waiting::Slow);
        let slow_request = window.slow_list_work(List::Panel(side));
        let slow = folder_slow || slow_request.is_some();
        let (message, button, choose_drive, key, caption, choose_caption) = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            let (mut message, retry) = captions::panel_message(&model, side);
            if slow {
                let all_drives = panel
                    .search()
                    .is_some_and(|search| search.look_in == LookIn::AllDrives);
                let scoped = matches!(
                    slow_request,
                    Some(super::Awaited::Request(_) | super::Awaited::Selection(_))
                );
                let path = (folder_slow || scoped && !all_drives).then(|| panel.path_box());
                message = Some(crate::core::work::waiting(model.strings(), path));
            }
            let key = if slow { "button.cancel" } else { "panel.retry" };
            (
                message,
                slow || retry && panel.reading_generation().is_none(),
                !slow && matches!(panel.view(), View::NotReady { .. }),
                key,
                model.strings().text(key).to_owned(),
                model.strings().text("panel.choose_drive").to_owned(),
            )
        };
        let visible = self.panel_visible(window);
        let c = self.panel(side);
        let text = message.as_deref().unwrap_or_default();
        show_text(c.message.hwnd(), text);
        show_text(c.retry.hwnd(), &caption);
        show_text(c.choose_drive.hwnd(), &choose_caption);
        c.retry.set_glyph(captions::button_glyph(key));
        if visible
            && message.is_some()
            && let Some(placed) = placed
        {
            let header = c.list.header().screen_rect().height;
            let mut buttons = Vec::new();
            if button {
                buttons.push(c.retry.hwnd());
            }
            if choose_drive {
                buttons.push(c.choose_drive.hwnd());
            }
            moves.extend(window.message_moves(
                placed.list,
                header,
                c.message.hwnd(),
                text,
                &buttons,
                true,
            ));
        }
        shown.push((c.message.hwnd(), visible && message.is_some()));
        shown.push((c.retry.hwnd(), visible && button));
        shown.push((c.choose_drive.hwnd(), visible && choose_drive));
    }

    pub(super) fn panel_message_clicked(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let (slow, generation) = {
            let work = window.created().work.borrow();
            (
                work.folders.waiting(side, Instant::now()) == Some(Waiting::Slow),
                work.folders.generation(side),
            )
        };
        if slow {
            if let Some(generation) = generation {
                self.cancel_read(window, hwnd, side, generation);
            }
            return;
        }
        if let Some(awaited) = window.slow_list_work(List::Panel(side)) {
            window.cancel_list_work(hwnd, List::Panel(side), awaited);
            return;
        }
        let retry = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            panel.reading_generation().is_none()
                && matches!(panel.view(), View::Cancelled | View::NotReady { .. })
        };
        if retry {
            let ask = window.model.borrow_mut().panels_mut().read_again(side);
            self.read(window, side, ask);
        }
    }

    pub(super) fn cancel_read(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        generation: u64,
    ) -> bool {
        let (shown, place, cancelled, recovery) = {
            let mut model = window.model.borrow_mut();
            let panels = model.panels_mut();
            let shown = panels.place(side);
            if !panels.cancel_read(side, generation) {
                return false;
            }
            let cancelled = matches!(panels.panel(side).view(), View::Cancelled);
            let recovery = if panels.take_reread(side) {
                panels.read_again(side)
            } else {
                None
            };
            (shown, panels.place(side), cancelled, recovery)
        };
        window.created().work.borrow_mut().folders.cancel_read(side);
        self.panel(side).typed.borrow_mut().take();
        if cancelled {
            self.show_place(window, side, &shown, &place, Scroll::Keep, false);
        }
        self.read(window, side, recovery);
        window.retire_model();
        self.show_panel(window, side);
        window.update_status();
        window.note_saved_state(hwnd);
        true
    }

    /// Prepares the list's columns before a changed panel's rows refresh: a
    /// search panel's Folder column and the chosen columns. The columns
    /// after the first that changed are made again, in one update, so the
    /// list draws once ([`ListView::insert_column`]); [`Self::show_panel`]
    /// places and shows the panel's controls together.
    pub(super) fn show_panel_kind(&self, window: &MainWindow, side: Side) {
        let (kind, wanted) = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            (panel.search().map(|s| s.look_in), panel.columns())
        };
        let c = self.panel(side);
        c.kind.set(kind);
        let shown = c.columns.replace(wanted.clone());
        if shown == wanted {
            return;
        }
        let kept = (shown.iter().zip(&wanted))
            .take_while(|(shown, wanted)| shown == wanted)
            .count();
        for index in (kept..shown.len()).rev() {
            c.list.delete_column(index);
        }
        let headers = {
            let model = window.model.borrow();
            captions::panel_headers(model.strings(), &wanted[kept..])
        };
        for ((index, column), header) in (kept..).zip(&wanted[kept..]).zip(&headers) {
            c.list.insert_column(
                index,
                &ListColumn {
                    header: &header.full,
                    width: Px(0),
                    right_aligned: column.right_aligned(),
                },
            );
        }
        self.show_panel_sort(window, side);
        self.fill_panel_columns(window);
    }

    /// The sort arrow on `side`'s header.
    pub(super) fn show_panel_sort(&self, window: &MainWindow, side: Side) {
        let sort = window.model.borrow().panels().panel(side).sort();
        let columns = self.panel(side).columns();
        let column = columns.iter().position(|c| c.sort_key() == Some(sort.key));
        self.panel(side)
            .list
            .show_sort(columns.len(), column.map(|c| (c, sort.dir == SortDir::Asc)));
    }

    /// Gives each panel's list its column headers, Retry its caption, the
    /// search row its texts, and the key bar its captions and tooltips.
    pub(super) fn apply_panel_text(
        &self,
        window: &MainWindow,
        captions: &captions::WindowCaptions,
    ) {
        let controls = window.controls();
        for side in Side::BOTH {
            let c = self.panel(side);
            let headers = {
                let model = window.model.borrow();
                captions::panel_headers(model.strings(), &c.columns())
            };
            for (index, header) in headers.iter().enumerate() {
                c.list.set_header(index, c.list.fitting_text(index, header));
            }
            c.retry.hwnd().set_text(&captions.retry);
            c.look_in_label.hwnd().set_text(&captions.look_in_label);
            // `show_panel` selects the panel's choice.
            c.look_in.set_items(&captions.look_in, 0);
            self.show_panel(window, side);
            self.show_panel_sort(window, side);
        }
        controls.key_bar.set_captions(captions);
    }

    /// Fills each panel's list with its columns now, as when the panel's
    /// columns or the size unit change ([`ColumnSizing::fill`]).
    pub(super) fn fill_panel_columns(&self, window: &MainWindow) {
        for side in Side::BOTH {
            let c = self.panel(side);
            let widths = (c.column_sizing.borrow_mut())
                .fill(c.list.fill_width(), || self.panel_fits(window, side));
            if let Some(widths) = widths {
                c.list.set_column_widths(widths.into_iter().enumerate());
            }
        }
    }

    /// Fills each panel whose list's [`ListView::fill_width`] is now
    /// `available` ([`ColumnSizing::resized`]), so the rows reach the
    /// divider and a folder whose rows bring the vertical scroll bar
    /// brings no horizontal one.
    pub(super) fn fill_panel_columns_at(&self, window: &MainWindow, available: [Option<Px>; 2]) {
        for (side, available) in Side::BOTH.into_iter().zip(available) {
            let Some(available) = available else { continue };
            let c = self.panel(side);
            let widths =
                (c.column_sizing.borrow_mut()).resized(available, || self.panel_fits(window, side));
            if let Some(widths) = widths {
                c.list.set_column_widths(widths.into_iter().enumerate());
            }
        }
    }

    /// The fits of `side`'s columns: each fits its header and its cells in
    /// [`ListView::fit_rows`], within the limits of Search's column of the
    /// same kind, as Search's columns do.
    pub(super) fn panel_fits(&self, window: &MainWindow, side: Side) -> Vec<ColumnFit> {
        let c = self.panel(side);
        let (rows, label) = c.list.fit_rows();
        // The model is borrowed while the texts are formatted, and the
        // measuring follows.
        let measured = {
            let model = window.model.borrow();
            let numbers = window.numbers.borrow();
            let dates = window.dates.borrow();
            let strings = model.strings();
            let sizes = model.choices().size_format;
            let panels = model.panels();
            let panel = panels.panel(side);
            (c.columns().into_iter().enumerate())
                .map(|(index, column)| MeasuredColumn {
                    column: column.search_column(),
                    first: index == 0,
                    header: captions::panel_header(strings, column),
                    cells: (rows.clone())
                        .filter_map(|index| shown_or_taken(panels, side, index))
                        .map(|row| {
                            let cell = captions::panel_cell(
                                strings, &*numbers, sizes, &dates, panel, row, column,
                            );
                            (cell.full, Vec::new())
                        })
                        .collect(),
                })
                .collect::<Vec<_>>()
        };
        measure_fits(window, measured, label, c.list.column_line())
    }

    /// Starts reading both panels' folders, or a search panel's search,
    /// when Commander mode shows (DESIGN.md: Commander mode's window).
    pub(super) fn start_panels(&self, window: &MainWindow, hwnd: Hwnd) -> Accepted {
        let mut accepted = Accepted {
            touched: Areas::LEFT_PANEL | Areas::RIGHT_PANEL | Areas::STATUS | Areas::KEY_BAR,
            effects: vec![
                Effect::PreparePanel(Side::Left),
                Effect::PreparePanel(Side::Right),
            ],
        };
        for side in Side::BOTH {
            // Show in Commander's reading of this side runs already.
            if window.created().work.borrow().folders.watches(side) {
                continue;
            }
            let ask = window
                .model
                .borrow_mut()
                .panels_mut()
                .start_reading(side, || first_folder(side));
            match ask {
                Some(ask) => self.read(window, side, Some(ask)),
                None => {
                    let search = window.begin_search(hwnd, List::Panel(side));
                    accepted.touched |= search.touched;
                    accepted.effects.extend(search.effects);
                }
            }
        }
        window.created().work.borrow_mut().folders.read_labels();
        accepted
    }

    /// Stops the panels' threads and requests, when Search shows, because
    /// a watched folder on a USB drive blocks its removal and nobody sees
    /// the changes. A search panel lets go of its rows, its selection and
    /// its kept operations, but keeps its text and Look in, because it
    /// searches again when Commander mode shows.
    pub(super) fn stop_panels(&self, window: &MainWindow, hwnd: Hwnd) -> Accepted {
        let mut accepted = Accepted {
            touched: Areas::LEFT_PANEL | Areas::RIGHT_PANEL | Areas::STATUS | Areas::KEY_BAR,
            effects: Vec::new(),
        };
        self.entering.borrow_mut().take();
        window.created().work.borrow_mut().folders.stop_all();
        window.model.borrow_mut().panels_mut().stop_reading();
        for side in Side::BOTH {
            window.cancel_matching_selection(List::Panel(side));
            let dropped = {
                let mut model = window.model.borrow_mut();
                let search = model.panels_mut().search_mut(side);
                search.map(|search| search.list.drop_rows()).is_some()
            };
            window.retire_model();
            if dropped {
                let list = List::Panel(side);
                accepted.effects.extend([
                    Effect::ClearSelection(list),
                    Effect::SetCount { list, count: 0 },
                ]);
            }
            self.end_folder_work(window, hwnd, side);
            self.end_search_work(window, hwnd, side);
        }
        window.release_operations();
        accepted
    }

    /// Ends what `side` does as a folder panel besides its reading and
    /// watch: its folder sizes and their timers. The caller then releases
    /// the ended operations that its folder kept.
    pub(super) fn end_folder_work(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        window.cancel_request(Purpose::FolderSizes(side));
        hwnd.kill_timer(Timer::PanelSettle(side).id());
        hwnd.kill_timer(Timer::PanelAgain(side).id());
    }

    /// Ends what `side` does as a search panel: its search's and its
    /// selection's requests and their timers. The caller then releases the
    /// ended operations that its list kept.
    pub(super) fn end_search_work(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        window.cancel_request(Purpose::Results(List::Panel(side)));
        window.cancel_request(Purpose::Selection(List::Panel(side)));
        hwnd.kill_timer(Timer::Search(List::Panel(side)).id());
        hwnd.kill_timer(Timer::Selection(List::Panel(side)).id());
    }

    /// `side` left its search, whose box is empty for the next one.
    pub(super) fn left_search(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        self.end_search_work(window, hwnd, side);
        window.release_operations();
        self.panel(side).search.hwnd().set_text("");
    }

    pub(super) fn read(&self, window: &MainWindow, side: Side, ask: Option<ReadAsk>) {
        if let Some(ask) = ask {
            window.cancel_stale_reveal();
            window.cancel_matching_selection(List::Panel(side));
            window.created().work.borrow_mut().folders.read(side, ask);
            window.retire_model();
            self.show_panel(window, side);
            // A new sort is saved state; the folder changes when the
            // reading opens, in `on_panel_events`.
            window.note_saved_state(self.panel(side).list.hwnd().parent());
        }
    }

    /// Applies what the panels' threads found. The changes of one wake
    /// apply as one batch for each panel, before any later event of that
    /// panel, so a burst of changes costs the window one pass.
    pub(super) fn on_panel_events(&self, window: &MainWindow, hwnd: Hwnd) {
        let events = window.created().work.borrow_mut().folders.drain();
        let mut pending: [Vec<FolderChange>; 2] = Default::default();
        for event in events {
            match event {
                PanelEvent::Register {
                    side,
                    generation,
                    request,
                } => {
                    let current = window
                        .created()
                        .work
                        .borrow()
                        .folders
                        .is_reading(side, generation);
                    if current {
                        let retired = request.complete(hwnd);
                        window.created().work.borrow_mut().retire(retired);
                    }
                }
                PanelEvent::Read { side, event } => {
                    self.apply_panel_changes(
                        window,
                        hwnd,
                        side,
                        std::mem::take(&mut pending[side.index()]),
                    );
                    self.on_read(window, hwnd, side, event);
                }
                PanelEvent::Changes {
                    side,
                    reading,
                    changes,
                } => {
                    if window
                        .created()
                        .work
                        .borrow()
                        .folders
                        .is_reading(side, reading)
                    {
                        pending[side.index()].extend(changes);
                    }
                }
                PanelEvent::Lost { side, reading } => {
                    self.apply_panel_changes(
                        window,
                        hwnd,
                        side,
                        std::mem::take(&mut pending[side.index()]),
                    );
                    if window
                        .created()
                        .work
                        .borrow()
                        .folders
                        .is_reading(side, reading)
                    {
                        let ask = window.model.borrow_mut().panels_mut().read_again(side);
                        self.read(window, side, ask);
                    }
                }
                PanelEvent::Free { side, folder, free } => {
                    let shown = window
                        .model
                        .borrow_mut()
                        .panels_mut()
                        .set_free(side, &folder, free);
                    if shown {
                        self.show_panel(window, side);
                    }
                }
                PanelEvent::Label { letter, label } => {
                    window
                        .model
                        .borrow_mut()
                        .panels_mut()
                        .set_label(letter, label);
                }
            }
        }
        for side in Side::BOTH {
            self.apply_panel_changes(
                window,
                hwnd,
                side,
                std::mem::take(&mut pending[side.index()]),
            );
            let reread = window.model.borrow_mut().panels_mut().take_reread(side);
            if reread {
                let ask = window.model.borrow_mut().panels_mut().read_again(side);
                self.read(window, side, ask);
            }
        }
        window.start_list_passes();
        window.retire_model();
        // A reading that opened or ended changes the saved folder and its
        // history.
        window.note_saved_state(hwnd);
    }

    /// Applies one batch of `side`'s changes and shows the rows.
    pub(super) fn apply_panel_changes(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        changes: Vec<FolderChange>,
    ) {
        if changes.is_empty() {
            return;
        }
        let shown = self.place(window, side);
        let applied =
            window
                .model
                .borrow_mut()
                .panels_mut()
                .apply_changes(side, changes, shown.focused);
        let Some((place, again)) = applied else {
            return;
        };
        self.apply_panel_update(
            window,
            hwnd,
            side,
            PanelUpdate {
                before: shown,
                place,
                kind: UpdatedKind::Watch,
                read_again: again,
                sizes: false,
            },
        );
    }

    pub(super) fn apply_panel_update(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        update: PanelUpdate,
    ) {
        // Both panels take their initial rows while Search still shows.
        if window.model.borrow().mode() != Mode::Commander && self.entering.borrow().is_none() {
            return;
        }
        let shown = &update.before;
        // Another folder, or the same folder in the new order that
        // `sort_panel` announced, shows once the native selection shows its
        // rows.
        if matches!(update.kind, UpdatedKind::Listed { again: false }) {
            (self.panel(side).column_sizing.borrow_mut()).new_rows(NewRows::Different);
        }
        let listed = matches!(update.kind, UpdatedKind::Listed { .. });
        if listed {
            let list = List::Panel(side);
            if let Some(input) = window.model.borrow().mark_matches(list) {
                window.created().work.borrow_mut().lists.mark(list, input);
            }
        }
        // The listing shows without its folder sizes, in every sort, and
        // they fill in when gozlerd answers (DESIGN.md: Folder sizes).
        if listed || update.sizes {
            self.ask_panel_sizes(window, side);
        }
        let visible = self.panel(side).list.visible_rows();
        let scroll = match (update.kind, shown.focused) {
            (UpdatedKind::Listed { again: false }, _) => Scroll::ToFocus,
            (UpdatedKind::Sizes, Some(row)) if visible.contains(&row) => Scroll::FocusAt {
                offset: row - visible.start,
            },
            (_, Some(row)) if visible.contains(&row) => Scroll::ToFocus,
            _ => Scroll::Keep,
        };
        self.show_place(
            window,
            side,
            shown,
            &update.place,
            scroll,
            !matches!(update.kind, UpdatedKind::Listed { again: false }),
        );
        if matches!(
            update.kind,
            UpdatedKind::Listed { .. } | UpdatedKind::Watch | UpdatedKind::Await
        ) {
            self.show_awaited(window, side, &update.place);
        }
        if matches!(update.kind, UpdatedKind::Watch) {
            hwnd.set_timer(Timer::PanelSettle(side).id(), SETTLE_MS);
        }
        if update.read_again {
            let ask = window.model.borrow_mut().panels_mut().read_again(side);
            self.read(window, side, ask);
        }
        if listed {
            let folder = window
                .model
                .borrow()
                .panels()
                .panel(side)
                .folder()
                .to_owned();
            window
                .created()
                .work
                .borrow_mut()
                .folders
                .read_free(side, &folder);
        }
        self.show_panel(window, side);
        window.update_status();
        window.note_saved_state(hwnd);
        window.release_operations();
        // Every listing arrives here, also one calculated in the background.
        if listed {
            self.show_commander_after(window, hwnd);
        }
    }

    /// Applies `event` of `side`'s reading.
    pub(super) fn on_read(&self, window: &MainWindow, hwnd: Hwnd, side: Side, event: ReadEvent) {
        let shown = self.place(window, side);
        let accepted =
            window
                .model
                .borrow_mut()
                .panels_mut()
                .accept_read(side, event, shown.focused);
        self.show_read(window, hwnd, side, shown, accepted);
    }

    /// `READING_MS` after the folder of `side`'s Go opened: the folder shows
    /// reading, unless its listing came first.
    pub(super) fn on_panel_reading(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        hwnd.kill_timer(Timer::PanelReading(side).id());
        let shown = self.place(window, side);
        let accepted = window.model.borrow_mut().panels_mut().show_reading(side);
        self.show_read(window, hwnd, side, shown, accepted);
    }

    /// Shows what a reading of `side` changed in the panel, which showed
    /// `shown` before.
    fn show_read(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        shown: Place,
        accepted: ReadAccepted,
    ) {
        if accepted.search_ended {
            self.left_search(window, hwnd, side);
        }
        match accepted.change {
            ReadChange::Pending => {
                window.start_list_passes();
                self.show_panel(window, side);
                return;
            }
            ReadChange::Stale => return,
            ReadChange::Opened => {
                hwnd.set_timer(Timer::PanelReading(side).id(), READING_MS);
                return;
            }
            ReadChange::Cleared => {
                window.cancel_request(Purpose::FolderSizes(side));
                self.show_place(
                    window,
                    side,
                    &shown,
                    &Place::default(),
                    Scroll::ToFocus,
                    false,
                );
            }
            ReadChange::Listed {
                place,
                again,
                stale,
            } => {
                self.apply_panel_update(
                    window,
                    hwnd,
                    side,
                    PanelUpdate {
                        before: shown,
                        place,
                        kind: UpdatedKind::Listed { again },
                        read_again: stale,
                        sizes: false,
                    },
                );
                return;
            }
            ReadChange::Refused {
                path,
                failure,
                reason,
                typed,
            } => {
                if self.entering_side() == Some(side) {
                    // The person stays in Search, where a panel watches
                    // nothing; it reads its folder when Commander mode shows.
                    self.cancel_commander_reading(window);
                } else {
                    // Starting the refused reading ended the shown folder's
                    // watch, so the panel reads its folder again, which keeps
                    // the rows and watches it again.
                    let ask = window.model.borrow_mut().panels_mut().read_again(side);
                    self.read(window, side, ask);
                }
                self.show_panel(window, side);
                let typed = self.panel(side).typed.borrow_mut().take().filter(|_| typed);
                let refused = Refused {
                    side,
                    path,
                    failure,
                    reason,
                    typed,
                };
                window.defer(hwnd, super::ModalStep::PanelRefused(refused));
                return;
            }
        }
        self.show_panel(window, side);
        window.update_status();
        // A folder that opened is still read; a drive that is not ready ends
        // the reading, and the panel says so.
        if window
            .model
            .borrow()
            .panels()
            .panel(side)
            .reading_generation()
            .is_none()
        {
            self.show_commander_after(window, hwnd);
        }
    }

    pub(super) fn show_commander_after(&self, window: &MainWindow, hwnd: Hwnd) {
        if !self.entering_is_current(window) {
            window.cancel_reveal();
            return;
        }
        if let Some(side) = self.entering_side() {
            let ready = {
                let model = window.model.borrow();
                Side::BOTH.into_iter().all(|side| {
                    let panel = model.panels().panel(side);
                    !matches!(panel.view(), View::Reading) && !panel.rows_pending()
                })
            };
            if !ready {
                return;
            }
            self.entering.borrow_mut().take();
            let shown = window.model.borrow_mut().show_mode(Mode::Commander);
            window.apply(hwnd, shown);
            // The listing scrolled while the list was hidden and had no
            // height, so the entry comes into view now.
            let list = self.panel(side).list;
            if let Some(row) = list.focused() {
                list.ensure_visible(row);
            }
        }
    }

    /// The message box for a folder that could not be opened, or the offer
    /// to open a refused one as administrator, after which the path box
    /// takes back a typed path for the person to correct (DESIGN.md: A
    /// panel).
    pub(super) fn refuse(&self, window: &MainWindow, hwnd: Hwnd, refused: Refused) {
        let Refused {
            side,
            path,
            failure,
            reason,
            typed,
        } = refused;
        let entry = Selected {
            path: path.encode_utf16().collect(),
            is_folder: true,
        };
        if failure != ReadFailure::Denied || !window.offer_administrator(hwnd, &path, entry) {
            let (title, text) = {
                let model = window.model.borrow();
                let strings = model.strings();
                let text = match failure {
                    ReadFailure::Missing => strings.format("panel.missing", &[&path]),
                    ReadFailure::BrokenLink { target } => {
                        strings.format("panel.link_missing", &[&path, &target])
                    }
                    ReadFailure::NotReady => strings.format(
                        "panel.drive_not_ready",
                        &[&panel::drive_root(&path), &reason],
                    ),
                    ReadFailure::Denied | ReadFailure::Other => {
                        strings.format("panel.cannot_open", &[&path, &reason])
                    }
                };
                (strings.text("panel.open_title").to_owned(), text)
            };
            win::dialog::error_box(Some(hwnd), &text, &title);
        }
        let c = self.panel(side);
        match typed {
            Some(text) => {
                c.path.hwnd().focus();
                c.path.hwnd().set_text(&text);
                c.path.select_to_end();
            }
            None => c.list.hwnd().focus(),
        }
    }

    /// Focuses the name that this window's operation gave an entry of
    /// `side`, once its list, which shows `shown`, has a row for it.
    pub(super) fn show_awaited(&self, window: &MainWindow, side: Side, shown: &Place) {
        let place = window.model.borrow_mut().panels_mut().show_awaited(side);
        if let Some(place) = place {
            self.show_place(window, side, shown, &place, Scroll::ToFocus, false);
        }
    }

    /// Asks gozlerd for `side`'s folder sizes.
    pub(super) fn ask_panel_sizes(&self, window: &MainWindow, side: Side) {
        let fetch = window.model.borrow_mut().ask_sizes(side);
        match fetch {
            Some(fetch) => window.start(fetch),
            None => window.cancel_request(Purpose::FolderSizes(side)),
        }
    }

    /// The settle timer of `side` ran out: its sizes and free space are
    /// read again.
    pub(super) fn on_panel_settled(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        hwnd.kill_timer(Timer::PanelSettle(side).id());
        self.ask_panel_sizes(window, side);
        let folder = window
            .model
            .borrow()
            .panels()
            .panel(side)
            .folder()
            .to_owned();
        if !folder.is_empty() {
            window
                .created()
                .work
                .borrow_mut()
                .folders
                .read_free(side, &folder);
        }
    }

    /// gozlerd answered `side`'s folder sizes: a panel sorted by size gets
    /// them when a thread has sorted its folders by them.
    pub(super) fn show_panel_sizes(&self, window: &MainWindow, side: Side) {
        let update = window.model.borrow_mut().panels_mut().take_update(side);
        if let Some(update) = update {
            let hwnd = window.controls().search.row.input.hwnd().parent();
            self.apply_panel_update(window, hwnd, side, update);
        } else {
            window.rows_shown(List::Panel(side));
            self.show_panel(window, side);
        }
        window.start_list_passes();
    }

    /// Sorts `side` by `sort`. The header shows the new sort at once; the
    /// rows follow when the reading thread has listed them in that order,
    /// or when gozlerd has sorted a search panel's search again.
    pub(super) fn sort_panel(&self, window: &MainWindow, hwnd: Hwnd, side: Side, sort: SortSpec) {
        if sort != window.model.borrow().panels().panel(side).sort() {
            (self.panel(side).column_sizing.borrow_mut()).new_rows(NewRows::Order);
        }
        let ask = window.model.borrow_mut().panels_mut().sort(side, sort);
        let searches = window.model.borrow().panels().search(side).is_some();
        match ask {
            None if searches => window.search(hwnd, List::Panel(side)),
            ask => self.read(window, side, ask),
        }
        self.show_panel_sort(window, side);
        window.note_saved_state(hwnd);
    }

    /// View > Sort by uses the panel where the menu opened.
    pub(super) fn change_panel_sort(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        key: Option<SortKey>,
        dir: Option<SortDir>,
    ) {
        let shown = window.model.borrow().panels().panel(side).sort();
        let sort = match (key, dir) {
            (Some(key), _) if key == shown.key => shown,
            (Some(key), _) => SortSpec::default_for(key),
            (None, Some(dir)) => SortSpec { dir, ..shown },
            (None, None) => shown,
        };
        self.sort_panel(window, hwnd, side, sort);
    }

    /// Ctrl+R: the panel reads its folder again and asks for its
    /// folder sizes again, or a search panel searches again.
    pub(super) fn refresh_panel(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        if window.model.borrow().panels().search(side).is_some() {
            return window.search(hwnd, List::Panel(side));
        }
        let ask = window.model.borrow_mut().panels_mut().read_again(side);
        self.read(window, side, ask);
    }

    /// Find in Commander mode: the panel becomes a search panel of its
    /// folder, which ends its reading and its folder's requests, and its
    /// search box takes the focus with its text selected
    /// (DESIGN.md: Search in a panel).
    pub(super) fn find_in_panel(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        self.close_quick_search_of(window, side);
        let shown = self.place(window, side);
        let entered = window.model.borrow_mut().panels_mut().enter_search(side);
        if entered {
            window.created().work.borrow_mut().folders.cancel_read(side);
            self.end_folder_work(window, hwnd, side);
            window.release_operations();
            self.show_place(
                window,
                side,
                &shown,
                &Place::default(),
                Scroll::ToFocus,
                false,
            );
            window.search(hwnd, List::Panel(side));
            window.note_saved_state(hwnd);
        }
        let search = self.panel(side).search;
        search.hwnd().focus();
        search.select_all();
    }

    /// Filter: the box under `side`'s list takes the focus, with its text
    /// selected (DESIGN.md: Filter).
    pub(super) fn filter_folder(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let filter = self.panel(side).filter;
        let closed = (window.model.borrow().panels().panel(side))
            .filter_text()
            .is_none();
        if closed {
            // While the filter is closed, the box's change says nothing.
            filter.hwnd().set_text("");
            self.set_filter(window, hwnd, side, Some(""));
        }
        filter.hwnd().focus();
        filter.select_all();
    }

    /// Leaves only the entries that `text` matches, or with `None` closes the
    /// filter. A large folder shows them once a thread has filtered it.
    pub(super) fn set_filter(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        text: Option<&str>,
    ) {
        let shown = self.place(window, side);
        let update = {
            let mut model = window.model.borrow_mut();
            let panels = model.panels_mut();
            panels.set_focused(side, shown.focused);
            panels.set_filter(side, text)
        };
        match update {
            Some(update) => self.apply_panel_update(window, hwnd, side, update),
            None => {
                window.start_list_passes();
                self.show_panel(window, side);
                window.update_status();
            }
        }
    }

    /// The text of `side`'s search box changed; its search runs once the
    /// person pauses.
    pub(super) fn on_panel_search_text(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let text = self.panel(side).search.text();
        let accepted = (window.model.borrow_mut()).set_typed_search(List::Panel(side), text);
        window.apply(hwnd, accepted);
    }

    /// The person chose where `side` searches; it searches there at once.
    pub(super) fn on_look_in(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let Some(chosen) = (self.panel(side).look_in.selected()).and_then(|i| LookIn::ALL.get(i))
        else {
            return;
        };
        window.model.borrow_mut().set_look_in(side, *chosen);
        window.search(hwnd, List::Panel(side));
        self.show_panel(window, side);
    }

    /// Makes `side` the active panel, and with `focus` gives its list the
    /// focus.
    pub(super) fn activate_panel(&self, window: &MainWindow, side: Side, focus: bool) {
        let changed = window.model.borrow_mut().panels_mut().activate(side);
        // A click in the other panel closes this one's quick search box.
        self.close_quick_search_of(window, side.other());
        if focus {
            self.panel(side).list.hwnd().focus();
        }
        if changed {
            window.update_status();
            window.note_saved_state(self.panel(side).list.hwnd().parent());
        }
    }

    /// Closes the active panel's quick search box, before a command runs
    /// (DESIGN.md: Quick search).
    pub(super) fn close_quick_search(&self, window: &MainWindow) {
        let side = window.model.borrow().panels().active();
        self.close_quick_search_of(window, side);
    }

    pub(super) fn close_quick_search_of(&self, window: &MainWindow, side: Side) {
        if window.model.borrow_mut().panels_mut().close_quick(side) {
            self.show_panel(window, side);
        }
    }

    /// A key of a panel's list or path box (DESIGN.md: Moving around, Selecting
    /// entries, Quick search). Returns whether the window took it.
    pub(super) fn on_panel_key(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        target: Hwnd,
        key: PanelKey,
    ) -> bool {
        let Some(side) = (self.panel_list(target))
            .or(self.panel_path(target))
            .or(self.panel_search(target))
            .or(self.panel_filter(target))
            .or(self.panel_look_in(target))
            .or(self.name_box(target))
        else {
            return false;
        };
        // The list never sees the keys the window takes, so it does not
        // show its focus outline, which Windows hides until the keyboard
        // is used.
        hwnd.show_focus_cues();
        let c = self.panel(side);
        let action = (key == PanelKey::Back).then_some(QuickAction::Back);
        match self.quick_key(window, side, action) {
            Some(true) => return true,
            Some(false) if key == PanelKey::Escape => return true,
            _ => {}
        }
        match key {
            PanelKey::Enter => self.enter_row(window, side),
            PanelKey::Back => {
                let mut model = window.model.borrow_mut();
                let panels = model.panels_mut();
                let ask = match panels.search(side) {
                    Some(_) => panels.leave_search(side),
                    None => panels.go_up(side),
                };
                drop(model);
                self.read(window, side, ask);
            }
            PanelKey::OtherPanel => self.activate_panel(window, side.other(), true),
            PanelKey::ShowIn(to) => {
                let row = c.list.focused();
                let ask = window
                    .model
                    .borrow_mut()
                    .panels_mut()
                    .show_in(side, row, to);
                self.read(window, to, ask);
            }
            // The selection the list holds now decides, which the panel may
            // not have read yet.
            PanelKey::Escape => {
                let selected = c.list.selected_count() != 0;
                let filtering = (window.model.borrow().panels().panel(side))
                    .filter_text()
                    .is_some();
                if filtering && !selected {
                    self.set_filter(window, hwnd, side, None);
                    return true;
                }
                let ask = window
                    .model
                    .borrow_mut()
                    .panels_mut()
                    .leave_on_escape(side, selected);
                match ask {
                    Some(ask) => self.read(window, side, Some(ask)),
                    // A command that waits keeps the selection it was given
                    // on (DESIGN.md: window rule 10).
                    None if window.selection_command_pending(List::Panel(side)) => {}
                    None => c.list.deselect_all(),
                }
            }
            // The focus goes to the row the person left, and selects
            // nothing, as a panel's cursor keys do.
            PanelKey::ToList => {
                c.list.hwnd().focus();
                let count = window.model.borrow().panels().panel(side).count();
                if c.list.focused().is_none()
                    && count > 0
                    && !window.selection_command_pending(List::Panel(side))
                {
                    c.list.set_focused(Some(0));
                }
            }
            PanelKey::LeaveSearch => {
                let ask = window.model.borrow_mut().panels_mut().leave_search(side);
                c.list.hwnd().focus();
                self.read(window, side, ask);
            }
            PanelKey::CloseFilter => {
                c.list.hwnd().focus();
                self.set_filter(window, hwnd, side, None);
            }
            PanelKey::LookInEnter => c.search.hwnd().focus(),
            PanelKey::PathEnter => {
                let typed = c.path.text();
                let ask = window
                    .model
                    .borrow_mut()
                    .panels_mut()
                    .go_typed(side, &typed, |name| std::env::var(name).ok());
                *self.panel(side).typed.borrow_mut() = Some(typed);
                c.list.hwnd().focus();
                self.read(window, side, ask);
            }
            PanelKey::PathEscape => {
                c.list.hwnd().focus();
                self.show_panel(window, side);
            }
        }
        true
    }

    /// While `side`'s quick search box is open, runs `action` in it, or
    /// for another key (`None`) closes the box, so the key then does what
    /// it does without the box. Returns whether `action` ran, or `None`
    /// when the box was closed already.
    pub(super) fn quick_key(
        &self,
        window: &MainWindow,
        side: Side,
        action: Option<QuickAction>,
    ) -> Option<bool> {
        if !window.model.borrow().panels().quick_active(side) {
            return None;
        }
        if let Some(action) = action {
            window
                .model
                .borrow_mut()
                .panels_mut()
                .find_quick(side, action);
            window.start_list_passes();
            return Some(true);
        }
        window.model.borrow_mut().panels_mut().close_quick(side);
        self.show_panel(window, side);
        Some(false)
    }

    /// Focuses `row` of `side`, which quick search went to, as a cursor key
    /// would, and keeps the selection.
    pub(super) fn quick_go(&self, window: &MainWindow, side: Side, row: u64) {
        // A command that waits keeps the focused row it was given on.
        if window.selection_command_pending(List::Panel(side)) {
            return;
        }
        self.panel(side).list.set_focused(Some(row));
        self.read_selection(window, side, false);
    }

    /// `Enter` or a double-click on the focused row of `side`, which acts
    /// on that row alone, as in Total Commander ([`PanelState::enter`]).
    pub(super) fn enter_row(&self, window: &MainWindow, side: Side) {
        let Some(row) = self.panel(side).list.focused() else {
            return;
        };
        let entered = window.model.borrow_mut().panels_mut().enter(side, row);
        match entered {
            Entered::Read(ask) => self.read(window, side, Some(ask)),
            Entered::Open(entry) => window.open_entries(
                List::Panel(side),
                EntryAction::Open,
                Entries::Ready(vec![entry]),
            ),
            Entered::Nothing => {}
        }
    }

    /// Shows `folder` in `side`, as `Enter` on a folder row does.
    pub(super) fn show_folder(&self, window: &MainWindow, side: Side, folder: String) {
        let ask = window
            .model
            .borrow_mut()
            .panels_mut()
            .go(side, folder, None);
        self.read(window, side, Some(ask));
    }

    pub(super) fn entering_side(&self) -> Option<Side> {
        self.entering
            .borrow()
            .as_ref()
            .map(|entering| entering.side)
    }

    pub(super) fn entering_is_current(&self, window: &MainWindow) -> bool {
        self.entering.borrow().as_ref().is_none_or(|entering| {
            window
                .model
                .borrow()
                .navigation_is_current(&entering.origin)
        })
    }

    pub(super) fn cancel_commander_reading(&self, window: &MainWindow) {
        if self.entering.borrow_mut().take().is_some() {
            window.created().work.borrow_mut().folders.stop_all();
            window.model.borrow_mut().panels_mut().stop_reading();
            window.retire_model();
        }
    }

    pub(super) fn enter_commander(&self, window: &MainWindow, hwnd: Hwnd) {
        let accepted = self.start_panels(window, hwnd);
        let (side, origin) = {
            let model = window.model.borrow();
            (model.panels().active(), model.navigation())
        };
        self.entering.replace(Some(Entering { side, origin }));
        window.apply(hwnd, accepted);
        self.show_commander_after(window, hwnd);
    }

    pub(super) fn show_entry_in_commander(
        &self,
        window: &MainWindow,
        entry: Selected,
    ) -> (Side, u64) {
        self.cancel_commander_reading(window);
        let path = String::from_utf16_lossy(&entry.path);
        let (path, focus) = if entry.is_folder {
            (path, None)
        } else {
            let name = path
                .rsplit('\\')
                .next()
                .unwrap_or(&path)
                .encode_utf16()
                .collect();
            (parent_of(&path), Some(name))
        };
        let side = window.model.borrow().panels().active();
        let ask = window.model.borrow_mut().panels_mut().go(side, path, focus);
        let generation = ask.generation;
        self.read(window, side, Some(ask));
        if window.model.borrow().mode() == Mode::Search {
            self.enter_commander(window, self.panel(side).list.hwnd().parent());
        }
        (side, generation)
    }

    /// A character typed in a panel's list: quick search (DESIGN.md: Quick
    /// search). Returns whether the window took it.
    pub(super) fn on_panel_char(
        &self,
        window: &MainWindow,
        target: Hwnd,
        character: char,
        alt: bool,
    ) -> bool {
        let Some(side) = self.panel_list(target) else {
            return false;
        };
        // Control characters, such as Ctrl with a letter, are keys, and
        // Alt+Space opens the window menu.
        if character.is_control()
            || character == ' ' && (alt || !window.model.borrow().panels().quick_active(side))
        {
            return false;
        }
        if !matches!(
            window.model.borrow().panels().panel(side).view(),
            View::Folder | View::Search(_)
        ) {
            return false;
        }
        window
            .model
            .borrow_mut()
            .panels_mut()
            .find_quick(side, QuickAction::Character(character));
        window.start_list_passes();
        true
    }

    /// Commander mode's fixed keys that run no command.
    pub(super) fn run_panel_action(&self, window: &MainWindow, hwnd: Hwnd, action: PanelAction) {
        match action {
            // A search panel's search box stands in its path box's place
            // (DESIGN.md: Search in a panel).
            PanelAction::PathBox => {
                let side = window.model.borrow().panels().active();
                let c = self.panel(side);
                let path = match c.kind.get() {
                    Some(_) => c.search,
                    None => c.path,
                };
                path.hwnd().focus();
                path.select_all();
            }
            PanelAction::Visited => {
                let side = window.model.borrow().panels().active();
                let c = self.panel(side);
                // A search panel shows no path box.
                if c.kind.get().is_none() {
                    let open = !c.visited.is_open();
                    c.path.hwnd().focus();
                    c.visited.show_list(open);
                }
            }
            PanelAction::Favorites => self.favorites_menu(window, hwnd),
            PanelAction::Drives(side) => self.drive_menu(window, hwnd, side),
            PanelAction::MenuBar => win::window::open_menu_bar(hwnd),
            PanelAction::NextTab { backward } => {
                let side = window.model.borrow().panels().active();
                self.next_tab(window, side, backward);
            }
        }
    }

    /// The drive menu of `side`, under its drive button
    /// (DESIGN.md: The drive menu).
    pub(super) fn drive_menu(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        self.activate_panel(window, side, false);
        let c = self.panel(side);
        let drives = folder::drives();
        let (nodes, states, favorites) = {
            let model = window.model.borrow();
            let panels = model.panels();
            let panel = panels.panel(side);
            let own = panel.drive();
            let favorites = model.favorites().clone();
            let mut nodes: Vec<MenuNode> = drives
                .iter()
                .map(|letter| MenuNode::Item {
                    id: drive_id(*letter),
                    text: panels.drive_label(*letter),
                    mark: Mark::Radio,
                    glyph: None,
                })
                .collect();
            if !favorites.is_empty() {
                nodes.push(MenuNode::Separator);
                nodes.extend(favorites::items(&favorites));
            }
            let states: Vec<(u16, bool, bool)> = drives
                .iter()
                .map(|letter| (drive_id(*letter), true, format!("{letter}:") == own))
                .collect();
            (nodes, states, favorites)
        };
        // The menu opens on the panel's own drive, so the arrow keys start
        // from it (DESIGN.md: The drive menu).
        let own = states.iter().position(|(_, _, own)| *own).unwrap_or(0);
        let button = c.drive.hwnd().screen_rect();
        let chosen = win::menu::Menu::track_popup_highlighted(
            hwnd,
            &nodes,
            (button.x.0, button.bottom().0),
            &states,
            own,
        );
        c.list.hwnd().focus();
        let ask = match chosen {
            Some(id) if id >= FAVORITE_IDS => {
                return self.open_favorite(window, side, &favorites, id);
            }
            Some(id) => drives
                .iter()
                .find(|letter| drive_id(**letter) == id)
                .map(|letter| {
                    window
                        .model
                        .borrow_mut()
                        .panels_mut()
                        .go_drive(side, &format!(r"{letter}:\"))
                }),
            None => None,
        };
        self.read(window, side, ask);
    }

    /// A notification of `side`'s list.
    pub(super) fn on_panel_notify(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        notify: ListNotify,
    ) -> Option<LRESULT> {
        match notify {
            ListNotify::GetDispInfo(mut info) => {
                self.fill_panel_cell(window, side, &mut info);
                Some(LRESULT(0))
            }
            // A folder panel has every row; a search panel asks for those
            // it shows.
            ListNotify::CacheHint(_) => {
                window.fetch_visible(List::Panel(side));
                window.rows_drawn(List::Panel(side));
                Some(LRESULT(0))
            }
            // A command waits for the rows and the focused row it was given
            // on, which a new order would move, so the click does nothing.
            ListNotify::ColumnClick(_) if window.selection_command_pending(List::Panel(side)) => {
                Some(LRESULT(0))
            }
            ListNotify::ColumnClick(index) => {
                self.close_quick_search_of(window, side);
                let column = self.panel(side).column(index);
                if let Some(key) = column.and_then(PanelColumn::sort_key) {
                    let shown = window.model.borrow().panels().panel(side).sort();
                    self.sort_panel(window, hwnd, side, panel::header_sort(shown, key));
                }
                Some(LRESULT(0))
            }
            ListNotify::CustomDraw(mut draw) => {
                let answer = match draw.stage() {
                    DrawStage::Paint => DrawAnswer::EachRow,
                    DrawStage::Row { row } => self.draw_panel_row(window, side, &mut draw, row),
                    DrawStage::RowPainted => {
                        draw.restore_font(&window.created().fonts.borrow().ui);
                        DrawAnswer::Default
                    }
                    DrawStage::Cell { .. } | DrawStage::Other => DrawAnswer::Default,
                };
                Some(draw.answer(answer, false))
            }
            // Read later, because the list tells them while the window may
            // hold the model.
            ListNotify::SelectionChanged(change) => {
                if !window.selection_changed(List::Panel(side), change) {
                    return None;
                }
                self.list_changed(hwnd, side, ListChanged::Selection);
                None
            }
            // A command waits for the selection it was given on.
            ListNotify::SelectionChanging => Some(LRESULT(isize::from(
                window.selection_command_pending(List::Panel(side)),
            ))),
            ListNotify::FocusChanged => {
                if window.native_update_active(List::Panel(side)) {
                    return None;
                }
                self.list_changed(hwnd, side, ListChanged::Focus);
                None
            }
            // A click anywhere in the list, or the focus leaving it, closes
            // the quick search box (DESIGN.md: Quick search).
            ListNotify::Clicked | ListNotify::Unfocused => {
                self.close_quick_search_of(window, side);
                None
            }
            ListNotify::Activated => {
                self.enter_row(window, side);
                None
            }
            ListNotify::Focused => {
                self.activate_panel(window, side, false);
                None
            }
            ListNotify::ColumnWidthChanged(index) => {
                let c = self.panel(side);
                let header = {
                    let model = window.model.borrow();
                    c.column(index)
                        .map(|column| captions::panel_header(model.strings(), column))
                };
                if let Some(header) = header {
                    c.list
                        .set_header(index, c.list.fitting_text(index, &header));
                }
                None
            }
            ListNotify::NameEdited(typed) => {
                self.name_edited(window, hwnd, side, typed);
                // The row keeps its name until the rename has run.
                Some(LRESULT(0))
            }
            ListNotify::BeginDrag => {
                self.close_quick_search_of(window, side);
                window.drag_selected(hwnd, List::Panel(side));
                None
            }
            ListNotify::DividerDoubleClick(_) | ListNotify::ColumnDragEnded | ListNotify::Other => {
                None
            }
        }
    }

    /// Reads the panels' selections that their lists changed, once per
    /// person's action, as Search reads its list's (DESIGN.md: The
    /// selection).
    pub(super) fn read_panel_selection(&self, window: &MainWindow) -> bool {
        let mut ready = true;
        for side in Side::BOTH {
            ready &= self.read_selection(window, side, true);
        }
        ready
    }

    /// Notes that `side`'s list changed `change`, which the panel reads on
    /// the next `DEFERRED` ([`Hwnd::post_deferred`]), so the status line and
    /// the key bar change with the rows.
    pub(super) fn list_changed(&self, hwnd: Hwnd, side: Side, change: ListChanged) {
        let changed = &self.panel(side).changed;
        if changed.get() == ListChanged::Nothing {
            hwnd.post_deferred();
        }
        changed.set(changed.get().max(change));
    }

    /// Reads `side`'s selection and focused row when its list changed them;
    /// a change of the focus alone reads only the focused row, because
    /// `Insert` moves it and the selection can hold every row.
    /// `..` cannot be selected, and with `closes_quick` a change of the
    /// selection, such as a click, closes the quick search box. A search
    /// panel's list then reads the selected results, as Search's does.
    pub(super) fn read_selection(
        &self,
        window: &MainWindow,
        side: Side,
        closes_quick: bool,
    ) -> bool {
        if window.native_update_active(List::Panel(side))
            || window.native_deselection_pending(List::Panel(side))
        {
            return false;
        }
        let list = self.panel(side).list;
        let anchor = list.selection_mark();
        window
            .model
            .borrow_mut()
            .panels_mut()
            .set_anchor(side, anchor);
        match self.panel(side).changed.replace(ListChanged::Nothing) {
            ListChanged::Nothing => return true,
            ListChanged::Focus => {
                let focused = list.focused();
                let nothing_selected = list.selected_count() == 0;
                let accepted = {
                    let mut model = window.model.borrow_mut();
                    model.panels_mut().set_focused(side, focused);
                    let search = model.panels().search(side).is_some();
                    (search && nothing_selected)
                        .then(|| model.set_selection(List::Panel(side), Vec::new().into(), focused))
                };
                if let Some(accepted) = accepted {
                    window.apply(list.hwnd().parent(), accepted);
                }
                // The status line shows the focused result's folder.
                if self.panel(side).kind.get() == Some(LookIn::AllDrives) {
                    self.show_panel(window, side);
                }
                window.controls().key_bar.update_key_bar(window);
                return true;
            }
            ListChanged::Selection => {}
        }
        window
            .model
            .borrow_mut()
            .panels_mut()
            .native_selection_pending(side, true);
        let up = matches!(window.model.borrow().panels().row(side, 0), Some(Row::Up));
        if up && list.row_state(0).1 {
            list.select(0, false);
            self.panel(side).changed.set(ListChanged::Nothing);
        }
        let searching = window.model.borrow().panels().search(side).is_some();
        let count = list.selected_count();
        if searching && count > SELECTION_LIMIT {
            let accepted = (window.model.borrow_mut()).select_too_many(List::Panel(side), count);
            window.apply(list.hwnd().parent(), accepted);
            self.show_panel(window, side);
            window
                .model
                .borrow_mut()
                .panels_mut()
                .native_selection_pending(side, false);
            return true;
        }
        let Some(selected) = window.selected_rows(List::Panel(side)) else {
            self.panel(side).changed.set(ListChanged::Selection);
            return false;
        };
        let focused = list.focused();
        let search = {
            let mut model = window.model.borrow_mut();
            let panels = model.panels_mut();
            panels.native_selection_pending(side, false);
            let changed = panels.set_selected(side, selected.clone());
            if changed && closes_quick {
                panels.close_quick(side);
            }
            panels.set_focused(side, focused);
            changed && panels.search(side).is_some()
        };
        if search {
            let accepted =
                window
                    .model
                    .borrow_mut()
                    .set_selection(List::Panel(side), selected, focused);
            window.apply(list.hwnd().parent(), accepted);
        }
        window.start_list_passes();
        window.retire_model();
        self.show_panel(window, side);
        true
    }

    /// The context menu of `side`'s list (DESIGN.md: Menus in Commander mode): an
    /// entry's, at the row the person right-clicked or at the focused row for
    /// the Menu key, else the empty area's. The header shows none.
    pub(super) fn panel_menu(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        point: Option<(i32, i32)>,
    ) {
        let list = self.panel(side).list;
        if point.is_some_and(|point| list.header().screen_rect().contains(point)) {
            return;
        }
        self.activate_panel(window, side, false);
        if let Some(context) = window.await_panel_menu(hwnd, side, point) {
            self.panel_menu_ready(window, hwnd, side, point, context);
        }
    }

    pub(super) fn panel_menu_ready(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        point: Option<(i32, i32)>,
        context: super::selection::CommandContext,
    ) {
        let list = self.panel(side).list;
        let (point, row) = match point {
            Some(point) => (point, list.row_at(point)),
            None => match list.focused_row_point() {
                Some(point) => (point, list.focused()),
                None => {
                    let rect = list.hwnd().screen_rect();
                    ((rect.x.0, rect.y.0), None)
                }
            },
        };
        let folder = row.and_then(|row| {
            let model = window.model.borrow();
            match model.panels().row(side, row)? {
                Row::Up => None,
                Row::Entry(entry) => Some(entry.is_folder()),
                Row::Result(item) => Some(item.is_dir),
            }
        });
        let (groups, default) = match folder {
            Some(folder) => (
                commands::panel_row_menu(folder),
                Some(MenuItem::Run(CommandId::Open)),
            ),
            None => (commands::panel_menu(), None),
        };
        window.context_menu(hwnd, &groups, point, default, context);
    }

    /// `F5` and `F6`: the destination as text, then the operation
    /// (DESIGN.md: Copy and Move). Gozler's own rename in the panel's folder
    /// keeps the focus, and the selection, on the renamed entry, which a rename
    /// by another program does not.
    pub(super) fn transfer(&self, window: &MainWindow, _hwnd: Hwnd, moves: bool, side: Side) {
        let (place, selected, count) = {
            let model = window.model.borrow();
            let panels = model.panels();
            (
                panels.command_place(side),
                panels.panel(side).has_selection(),
                panels.chosen_count(side),
            )
        };
        let Some(start) = self.transfer_start(window, side, moves, count) else {
            return;
        };
        window.prepare_selected(
            List::Panel(side),
            super::PathAction::PanelTransfer {
                moves,
                place,
                selected,
                start: Box::new(start),
            },
        );
    }

    /// What the Copy and Move dialog opens with: the other panel's folder,
    /// with the entry's name for `F6` on one entry, selected without its
    /// extension (DESIGN.md: Copy and Move). A rename keeps a search panel's
    /// result in its own folder. `None` when no entry is chosen.
    pub(super) fn transfer_start(
        &self,
        window: &MainWindow,
        side: Side,
        moves: bool,
        count: usize,
    ) -> Option<TransferStart> {
        if count == 0 {
            return None;
        }
        let model = window.model.borrow();
        let strings = model.strings();
        let numbers = window.numbers.borrow();
        let panels = model.panels();
        let active = panels.panel(side);
        let other = panels.panel(side.other());
        let chosen = if count == 1 {
            panels.chosen_source(side).and_then(|source| source.one())
        } else {
            None
        };
        let one = match &chosen {
            Some(entry) => {
                let path = String::from_utf16_lossy(&entry.path);
                Some((panel::last_name(&path).to_owned(), entry.is_folder))
            }
            _ => None,
        };
        let (title, name_line, items_line) = match moves {
            false => (
                "file_operations.copy_to_title",
                "transfer.copy_name",
                "transfer.copy_items",
            ),
            true => (
                "file_operations.move_to_title",
                "transfer.move_name",
                "transfer.move_items",
            ),
        };
        let line = match &one {
            Some((name, _)) => strings.format(name_line, &[name]),
            None => strings.count(items_line, count as u64, &*numbers, &[]),
        };
        let other =
            (other.destination()).map_or_else(String::new, |folder| panel::join(folder, ""));
        let mut text = other.clone();
        let units = |text: &str| text.encode_utf16().count();
        let selected = match &one {
            Some((name, folder)) if moves && !text.is_empty() => {
                let start = units(&text);
                text.push_str(name);
                (start, start + units(panel::stem(name, *folder)))
            }
            _ => (0, units(&text)),
        };
        let folder = match (active.search(), &chosen) {
            (Some(_), Some(entry)) => parent_of(&String::from_utf16_lossy(&entry.path)),
            _ => active.folder().to_owned(),
        };
        Some(TransferStart {
            policy: model.choices().copy_policy,
            mode: if moves {
                TransferMode::Move
            } else {
                TransferMode::Copy {
                    single_folder: one.as_ref().is_some_and(|(_, folder)| *folder),
                }
            },
            title: strings.text(title).to_owned(),
            line,
            text,
            selected,
            folder,
            other,
            one: one.map(|(name, _)| name),
        })
    }

    /// `F7`: the new folder's name, then the operation, after which the
    /// focus goes to the folder (DESIGN.md: New folder).
    pub(super) fn new_folder(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let folder = window
            .model
            .borrow()
            .panels()
            .panel(side)
            .folder()
            .to_owned();
        let shown_name = |name: &str| window.model.borrow().panels().panel(side).shown_name(name);
        let dialog = NewFolder::new(window.model.borrow().strings(), &shown_name);
        if window.open_dialog(hwnd, DialogId::NewFolder, &dialog) != Some(DialogEnd::Ok) {
            return;
        }
        let Some(name) = dialog.chosen() else {
            return;
        };
        let path = PathBuf::from(panel::join(&folder, &name));
        if let Some(id) = window.start_operation(Request::NewFolder { path }, None) {
            window
                .model
                .borrow_mut()
                .panels_mut()
                .await_name(side, &name, None, false, id);
        }
    }

    /// A selection command of `side`'s list, `Num +` and `Num -` among
    /// them: a typed mask's dialog first, then the entries of `side`'s
    /// folder that its rule matches change (DESIGN.md: Selecting entries).
    pub(super) fn select_by_rule(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        command: CommandId,
    ) {
        let Some(rule) = command.selection_rule() else {
            return;
        };
        let masks = window.model.borrow().masks().to_vec();
        // The newest mask, which a box that has none shows as `*.*`.
        let newest = masks.first().map_or("*.*", String::as_str);
        let typed = match rule.matches {
            Matches::Mask => newest.to_owned(),
            Matches::MaskOfExtension => {
                let extension = window.model.borrow().panels().focused_extension(side);
                extension.map_or_else(|| newest.to_owned(), |e| format!("*.{e}"))
            }
            _ => {
                let matcher = window.model.borrow().panels().matcher(side, rule.matches);
                if let Some(matcher) = matcher {
                    self.start_rule(window, side, matcher, rule);
                }
                return;
            }
        };
        let dialog = SelectFiles::new(&typed, &masks);
        let id = match rule.change {
            Change::Clear => DialogId::UnselectFiles,
            Change::Select | Change::Invert | Change::Replace => DialogId::SelectFiles,
        };
        let captions = {
            let model = window.model.borrow();
            let strings = model.strings();
            let mut captions = DialogCaptions::new(id, strings);
            // The title names the command, such as Select only folders.
            captions.title = command_title(strings, command);
            captions
        };
        let ended = win::dialog::run_modal(hwnd, id, &captions, &dialog).ok();
        let chosen = dialog.chosen().filter(|_| ended == Some(DialogEnd::Ok));
        let typed = chosen.as_ref().map(|(text, _)| text.clone());
        let accepted = window.model.borrow_mut().save_masks(dialog.masks(), typed);
        window.apply(hwnd, accepted);
        if let Some((_, mask)) = chosen {
            self.start_rule(window, side, Matcher::Mask(mask), rule);
        }
    }

    fn start_rule(&self, window: &MainWindow, side: Side, matcher: Matcher, rule: Rule) {
        let folders = window.model.borrow().choices().select_folders;
        window.start_matching_selection(side, matcher, rule.change, rule.kinds.kinds(folders));
    }

    /// Save selection to file…: asks for the file, then writes to it the
    /// names of `side`'s chosen entries, or their full paths in a search
    /// panel (DESIGN.md: Selecting entries).
    pub(super) fn save_selection_to_file(&self, window: &MainWindow, hwnd: Hwnd, side: Side) {
        let Some(entries) = window.selected_source(List::Panel(side)) else {
            return;
        };
        let (title, text_files, file_name, folder) = {
            let model = window.model.borrow();
            let strings = model.strings();
            let panel = model.panels().panel(side);
            (
                command_title(strings, CommandId::SaveSelectionToFile),
                strings.text("select_files.text_files").to_owned(),
                strings.text("select_files.file_name").to_owned(),
                matches!(panel.view(), View::Folder).then(|| panel.folder().to_owned()),
            )
        };
        let types = [shell::FileType {
            name: &text_files,
            extension: "txt",
        }];
        let Some((file, _)) =
            shell::save_dialog(hwnd, &title, folder.as_deref(), &file_name, &types)
        else {
            return;
        };
        let save = Save {
            entries,
            file,
            names: folder.is_some(),
        };
        window.created().work.borrow_mut().panels.save(side, save);
    }

    /// Load selection from file… and from the clipboard: reads the names,
    /// then selects the entries of `side`'s folder that they name in place
    /// of its selection (DESIGN.md: Selecting entries).
    pub(super) fn load_selection(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        command: CommandId,
    ) {
        let source = if command == CommandId::LoadSelectionFromFile {
            let (title, text_files) = {
                let model = window.model.borrow();
                let strings = model.strings();
                (
                    command_title(strings, command),
                    strings.text("select_files.text_files").to_owned(),
                )
            };
            let Some(file) = shell::pick_file(hwnd, &title, &text_files, "*.txt") else {
                return;
            };
            Source::File(PathBuf::from(file))
        } else {
            Source::Clipboard
        };
        let folder = window
            .model
            .borrow()
            .panels()
            .panel(side)
            .folder()
            .to_owned();
        let load = Load { source, folder };
        window.created().work.borrow_mut().panels.load(side, load);
    }

    /// Selects the entries that a Load selection command read, or says why
    /// it read none.
    pub(super) fn select_loaded(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        loaded: Loaded,
    ) {
        match loaded.paths {
            Ok(paths) => window.start_matching_selection(
                side,
                Matcher::Paths(Paths::Loaded(paths, loaded.command)),
                Change::Replace,
                Kinds::Both,
            ),
            Err(failure) => {
                window.defer(hwnd, ModalStep::SelectionNotLoaded(loaded.command, failure));
            }
        }
    }

    /// Selects again the entries of `side`'s folder that the copy, move or
    /// delete it waits for did not finish, once it ended (DESIGN.md:
    /// Selecting entries). A rule of the person's that runs in the panel
    /// goes first; its answer asks again.
    pub(super) fn reselect_unfinished(&self, window: &MainWindow, side: Side) {
        let Some(id) = window.model.borrow().panels().reselect(side) else {
            return;
        };
        if window.matching_selection_pending(List::Panel(side)) {
            return;
        }
        let ended = window.file_operations.get().and_then(|operations| {
            let operation = operations.operation(id)?;
            match &operation.state {
                gozler_fileops::State::Ended(outcome) => {
                    Some((Arc::clone(&operation.request), Arc::clone(outcome)))
                }
                _ => None,
            }
        });
        let Some((request, outcome)) = ended else {
            return;
        };
        // A command that waits there when the operation ends is the
        // person's since it was submitted, so its entries are not selected
        // again, and the command keeps the selection it was given on.
        if outcome.succeeded || window.selection_command_pending(List::Panel(side)) {
            window.model.borrow_mut().panels_mut().forget_reselect(side);
            return;
        }
        window.start_matching_selection(
            side,
            Matcher::Paths(Paths::Unfinished(request, outcome)),
            Change::Select,
            Kinds::Both,
        );
    }

    pub(super) fn show_matching(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        id: crate::core::work::Id,
        answer: crate::core::panel::Selected,
    ) {
        if !window.matching_selection_current(side, id) {
            window.reject_matching_selection(side, id, answer);
            self.reselect_unfinished(window, side);
            return;
        }
        let reselects = answer.reselects();
        let named = answer.named();
        let command = answer.command();
        let shown = window.model.borrow().panels().place(side);
        let place = window
            .model
            .borrow_mut()
            .panels_mut()
            .accept_matching(side, answer);
        if let Some(place) = place {
            if reselects {
                window.model.borrow_mut().panels_mut().forget_reselect(side);
            }
            // A command given while the rule ran waits for its selection
            // and runs on it, in the order the person gave them.
            self.show_place(window, side, &shown, &place, Scroll::Keep, true);
            if let Some((named, found)) = named.filter(|(named, found)| found < named)
                && !reselects
            {
                let restored = ModalStep::Restored {
                    command,
                    named,
                    found,
                };
                window.defer(hwnd, restored);
            }
        } else {
            // The rows changed under the rule, so its selection never
            // exists, nor does the selection of a command that waits for it.
            window.abandon_matching_selection(List::Panel(side));
            self.reselect_unfinished(window, side);
        }
        window.retire_model();
    }

    /// After a delete is submitted, the selection is cleared and the first
    /// row after the deleted ones is focused (DESIGN.md: Delete). A search
    /// panel's rows stay in place, struck through, so its focus stays.
    pub(super) fn focus_after_chosen(&self, window: &MainWindow) {
        let side = window.model.borrow().panels().active();
        let row = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            panel
                .search()
                .map_or_else(|| panel.row_after_chosen(), |_| None)
        };
        let list = self.panel(side).list;
        list.deselect_all();
        if row.is_some() {
            list.set_focused(row);
        }
    }

    /// The cell's text and the row's icon of `side`'s list, which the list
    /// draws.
    pub(super) fn fill_panel_cell(&self, window: &MainWindow, side: Side, info: &mut DispInfo) {
        let (text, icon) = {
            let model = window.model.borrow();
            let numbers = window.numbers.borrow();
            let panels = model.panels();
            match (
                shown_or_taken(panels, side, info.row()),
                self.panel(side).column(info.column()),
            ) {
                (Some(row), Some(column)) => (
                    info.wants_text().then(|| {
                        let panel = panels.panel(side);
                        captions::panel_cell(
                            model.strings(),
                            &*numbers,
                            model.choices().size_format,
                            &window.dates.borrow(),
                            panel,
                            row,
                            column,
                        )
                    }),
                    Some(icon_of(row)),
                ),
                _ => (None, None),
            }
        };
        if info.wants_text() {
            let text = text.unwrap_or_default();
            info.set_text(self.panel(side).list.fitting_text(info.column(), &text));
        }
        if info.wants_image() {
            info.set_image(icon.and_then(|icon| match icon {
                RowIcon::Up => window.icons.up(),
                RowIcon::Item(name, is_folder) => window.item_icon(&name, is_folder),
            }));
        }
        if info.wants_state() {
            let is_link = {
                let model = window.model.borrow();
                match shown_or_taken(model.panels(), side, info.row()) {
                    Some(Row::Entry(entry)) => entry.is_link(),
                    Some(Row::Result(item)) => window.icons.is_link(item),
                    Some(Row::Up) | None => false,
                }
            };
            info.set_overlay(window.row_overlay(is_link));
            info.set_drop_target(window.is_drop_row(List::Panel(side), info.row()));
        }
    }

    /// Has `side`'s list draw again its visible rows whose icon `changed`
    /// holds.
    pub(super) fn redraw_icons(&self, window: &MainWindow, side: Side, changed: &Changed) {
        let list = self.panel(side).list;
        let visible = list.visible_rows();
        let rows: Vec<u64> = {
            let model = window.model.borrow();
            visible
                .filter(|&row| {
                    shown_or_taken(model.panels(), side, row).is_some_and(|row| {
                        match icon_of(row) {
                            RowIcon::Up => false,
                            RowIcon::Item(name, is_folder) => changed.shows(&name, is_folder),
                        }
                    })
                })
                .collect()
        };
        for row in rows {
            list.redraw_rows(row..row + 1);
        }
    }

    /// Has the list draw `row` of `side` in grey when it is a hidden or
    /// system entry, or struck through in grey when a delete or a move took
    /// it (DESIGN.md: Selecting entries); the list draws every other row as
    /// it is.
    pub(super) fn draw_panel_row(
        &self,
        window: &MainWindow,
        side: Side,
        draw: &mut CustomDraw,
        row: u64,
    ) -> DrawAnswer {
        let (taken, dimmed) = {
            let model = window.model.borrow();
            let taken = model.taken_rows(List::Panel(side), std::slice::from_ref(&(row..row + 1)));
            let shown = model.panels().row(side, row);
            (
                !taken.is_empty(),
                matches!(shown, Some(Row::Entry(entry)) if entry.is_dimmed()),
            )
        };
        if taken {
            draw.draw_row_struck(&window.created().fonts.borrow().struck);
            DrawAnswer::NewFont
        } else if dimmed {
            draw.draw_row_grey();
            DrawAnswer::NewColour
        } else {
            DrawAnswer::Default
        }
    }

    /// Windows asks to remove, or removed, the drive whose watch it names
    /// with `notification` (DESIGN.md: A panel).
    pub(super) fn on_device_removal(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        removal: Removal,
        notification: isize,
    ) -> bool {
        let (side, allowed) = window
            .created()
            .work
            .borrow_mut()
            .folders
            .removal(notification, removal);
        let Some(side) = side else {
            return allowed;
        };
        match removal {
            // The worker was signalled; resource cleanup never holds this callback.
            Removal::Query => {}
            // Another program kept the drive, so the reading that the query
            // stopped starts again, or the panel follows its folder again.
            Removal::Failed => {
                let ask = window.model.borrow_mut().panels_mut().restart_reading(side);
                self.read(window, side, ask);
            }
            Removal::Complete => {
                let shown = self.place(window, side);
                if window.model.borrow_mut().panels_mut().drive_removed(side) {
                    self.left_search(window, hwnd, side);
                }
                self.show_place(
                    window,
                    side,
                    &shown,
                    &Place::default(),
                    Scroll::ToFocus,
                    false,
                );
                self.show_panel(window, side);
                window.note_saved_state(hwnd);
            }
        }
        window.retire_model();
        allowed
    }

    /// Gives every list the taken entries `taken` and shows the panels
    /// after them (DESIGN.md: Taken entries). Returns what
    /// Search's list shows.
    pub(super) fn show_panels_taken(
        &self,
        window: &MainWindow,
        taken: std::sync::Arc<gozler_fileops::Taken>,
    ) -> TakenShown {
        let shown = Side::BOTH.map(|side| self.place(window, side));
        let taken = window
            .model
            .borrow_mut()
            .set_taken(taken, [shown[0].focused, shown[1].focused]);
        for (side, rows) in Side::BOTH.into_iter().zip(&taken.panels) {
            match rows {
                TakenRows::Pending => {}
                TakenRows::Folder(place) => {
                    self.show_place(
                        window,
                        side,
                        &shown[side.index()],
                        place,
                        Scroll::Keep,
                        true,
                    );
                }
                TakenRows::Search { deselect } => {
                    window.show_list_taken(List::Panel(side), *deselect);
                }
            }
            self.show_panel(window, side);
        }
        taken
    }

    /// The folder panels that operations ended in read their folders again,
    /// or ask for their sizes, as `follow` says.
    pub(super) fn follow_operations(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        follow: &[PanelFollow],
    ) {
        if window.model.borrow().mode() != Mode::Commander {
            return;
        }
        for follow in follow {
            let side = follow.side;
            if follow.read_again {
                let ask = window.model.borrow_mut().panels_mut().read_again(side);
                self.read(window, side, ask);
            }
            if follow.sizes {
                self.ask_panel_sizes(window, side);
                hwnd.set_timer(Timer::PanelAgain(side).id(), AGAIN_MS);
            }
        }
    }
}
