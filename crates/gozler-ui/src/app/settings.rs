//! The Settings dialog and its command shortcut dialog (DESIGN.md:
//! Settings dialog). The dialog edits its own copy of the
//! settings, a [`SettingsDraft`], and OK or Apply gives it to the main
//! window, so no model borrow is held while its modal loop runs (DESIGN.md:
//! window rule 1). Each page is a child dialog of its own template, whose
//! controls this dialog's procedure handles.

use super::dialogs::{ServiceReport, point_at};
use super::include::{Elevated, NotSaved};
use super::indexed_folders::IndexedFolders;
use super::main_window::{MainWindow, PreparedShortcuts, ShortcutFailure};
use super::status_bar::{Entry as StatusEntry, Slot as StatusSlot, StatusBar};
use crate::core::captions::{
    self, Answer, ButtonIcon, CONDITION_ICONS, DialogCaptions, DialogItem, JobCaption, JobProgress,
    SETTINGS_GROUPS, STATE_ICONS, ServiceCaptions, TableRow, VISIBILITY_ICONS, failure_text,
};
use crate::core::commands::{CommandId, Key, Keystroke, kept_by_commander};
use crate::core::dates::DateFormat;
use crate::core::fetch::Purpose;
use crate::core::file_operations::policy_names;
use crate::core::glyph::Glyph;
use crate::core::header_sort::HeaderSort;
use crate::core::ids::{ControlId, DialogId};
use crate::core::include::{AfterOk, connected_drives};
use crate::core::layout::{Dpi, Px, Rect, StatusLayout, StatusWidths, icon};
use crate::core::model::{IncludeCount, Model};
use crate::core::open::{browse_command, browse_compare_command};
use crate::core::results::Fix;
use crate::core::settings::{
    Choices, ContextItem, ContextMenu, ItemVisibility, Mode, ServiceChanges, SettingsDraft,
    SettingsPage, SettingsValues, WearAlarm, WearLine,
};
use crate::core::shortcuts::{
    CommandRow, CommandShortcuts, ShowShortcut, command_place, command_rows, sort_rows,
};
use crate::core::text::{LANGUAGES, LanguageChoice, SizeFormat, Strings, without_access_key};
use crate::core::theme::Theme;
use crate::core::work::{self, Id, Interest, Waiting};
use crate::win::controls::{
    Balloon, Button, CellList, CheckBox, DropDownList, Edit, GlyphLabel, IconList, ListBox,
    ReportList, Tooltip, set_accessible_name,
};
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::gdi::{Font, TextMeter, tone_color};
use crate::win::shortcut::{self, Capture};
use crate::win::{self, Hwnd};
use gozler_core::alarm::{DAY_FLOOR, LEAST_DAYS, NTFS_MEMORY_LEVELS, TYPICAL_DAY, week_allowance};
use gozler_core::include::IndexSettings;
use gozler_core::index::repeats::EVENT_COPIES;
use gozler_fileops::Policy;
use std::cell::{Cell, OnceCell, RefCell};
use std::time::Instant;

/// Shows the service's latest state while a page about it shows.
const SERVICE_TIMER: usize = 1;
const SERVICE_REFRESH_MS: u32 = 2_000;
/// Asks for the count of the entries that the edited Include settings keep,
/// once the person stops changing them for a moment.
const COUNT_TIMER: usize = 2;
const COUNT_DELAY_MS: u32 = 300;
const WAIT_TIMER: usize = 3;
const WAIT_POLL_MS: u32 = 250;
/// The SSD wear page's timer, which shows the disk list with "Waiting…"
/// once the service's answer takes [`work::BUSY`].
const DISKS_TIMER: usize = 4;

/// What the dialog does once its accepted changes are saved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterSave {
    /// Apply was pressed: the dialog stays open.
    Stay,
    /// OK was pressed: the dialog applies anything changed since, and
    /// closes.
    Close,
}

/// The save that runs.
struct Saving {
    /// When it began. A step that follows another keeps it, and so does the
    /// save of what changed since OK, because the dialog waits for them as
    /// one: with a new start, buttons disabled for a slow save would be
    /// enabled and disabled again.
    since: Instant,
    step: Awaited,
}

enum Awaited {
    /// Registers the shortcuts, before the rest is applied.
    Shortcut {
        registration: PreparedShortcuts,
        applying: Box<Applying>,
        accepted: Instant,
    },
    SignIn {
        id: Id,
        on: bool,
        service: Option<ServiceChanges>,
        after: AfterSave,
    },
    /// Saves these service settings, after Apply or OK.
    Service(ServiceChanges, AfterSave),
    /// Asks the service to rebuild the index, after Rebuild.
    Rebuild,
}

/// The values that OK or Apply captured, which later edits do not change.
struct Applying {
    edited: SettingsValues,
    last: SettingsValues,
    after: AfterSave,
}

/// The page's heading, which shows its name.
fn heading(page: SettingsPage) -> ControlId {
    match page {
        SettingsPage::General => ControlId::GeneralHeading,
        SettingsPage::Search => ControlId::SearchHeading,
        SettingsPage::Files => ControlId::FilesHeading,
        SettingsPage::ContextMenu => ControlId::ContextMenuHeading,
        SettingsPage::Keyboard => ControlId::KeyboardHeading,
        SettingsPage::SsdWear => ControlId::SsdWearHeading,
        SettingsPage::Index => ControlId::IndexHeading,
        SettingsPage::Service => ControlId::ServiceHeading,
        SettingsPage::Visibility => ControlId::VisibilityHeading,
    }
}

/// The answer that each page about the service starts with: its icon, its
/// title and its note.
const ANSWERS: [(SettingsPage, [ControlId; 3]); 3] = [
    (
        SettingsPage::Index,
        [
            ControlId::IndexAnswerIcon,
            ControlId::IndexAnswer,
            ControlId::IndexAnswerNote,
        ],
    ),
    (
        SettingsPage::Service,
        [
            ControlId::ServiceAnswerIcon,
            ControlId::ServiceAnswer,
            ControlId::ServiceAnswerNote,
        ],
    ),
    (
        SettingsPage::Visibility,
        [
            ControlId::VisibilityAnswerIcon,
            ControlId::VisibilityAnswer,
            ControlId::VisibilityAnswerNote,
        ],
    ),
];

/// The shield before the note that a page's changes need an administrator.
const ADMIN_ICONS: [(SettingsPage, ControlId); 2] = [
    (SettingsPage::Index, ControlId::IndexAdminIcon),
    (SettingsPage::Visibility, ControlId::VisibilityAdminIcon),
];

/// The controls that need the title before them to be understood: a check box
/// or option button whose caption goes on from it, and a list. A screen reader
/// reads the title as part of their name.
const TITLED: [(SettingsPage, ControlId, &[ControlId]); 10] = [
    (
        SettingsPage::General,
        ControlId::GeneralShow,
        &[
            ControlId::GeneralShowIcons,
            ControlId::GeneralShowMemory,
            ControlId::GeneralShowKeyBar,
        ],
    ),
    (
        SettingsPage::Search,
        ControlId::SearchSelectGroup,
        &[
            ControlId::SearchSelectOnClick,
            ControlId::SearchSelectOnActivate,
        ],
    ),
    (
        SettingsPage::Files,
        ControlId::FilesSelectGroup,
        &[ControlId::FilesSelectFiles, ControlId::FilesSelectFolders],
    ),
    (
        SettingsPage::ContextMenu,
        ControlId::ContextMenuHeading,
        &[ControlId::ContextMenuItems],
    ),
    (
        SettingsPage::ContextMenu,
        ControlId::ContextMenuItemGroup,
        &[
            ControlId::ContextMenuShow,
            ControlId::ContextMenuShowWithShift,
            ControlId::ContextMenuHide,
        ],
    ),
    (
        SettingsPage::Keyboard,
        ControlId::KeyboardCommandsGroup,
        &[ControlId::KeyboardCommands],
    ),
    (
        SettingsPage::Index,
        ControlId::IndexHeading,
        &[ControlId::IndexFolders],
    ),
    (
        SettingsPage::Index,
        ControlId::IndexLeaveOutGroup,
        &[ControlId::IndexHidden, ControlId::IndexSystem],
    ),
    (
        SettingsPage::Index,
        ControlId::IndexAlsoGroup,
        &[ControlId::IndexDatesCreated],
    ),
    (
        SettingsPage::Visibility,
        ControlId::VisibilityGroup,
        &[ControlId::VisibilityEveryone, ControlId::VisibilityList],
    ),
];

/// The value of [`SettingsValues`] that a control shows.
type Field<T> = fn(&mut SettingsValues) -> &mut T;

/// Each check box, its page, and the value it shows.
const CHECK_BOXES: [(SettingsPage, ControlId, Field<bool>); 13] = [
    (SettingsPage::General, ControlId::GeneralSignIn, |v| {
        &mut v.start_at_sign_in
    }),
    (SettingsPage::General, ControlId::GeneralUpdates, |v| {
        &mut v.choices.check_for_updates
    }),
    (SettingsPage::General, ControlId::GeneralKeepRunning, |v| {
        &mut v.choices.keep_running
    }),
    (SettingsPage::General, ControlId::GeneralOneWindow, |v| {
        &mut v.choices.one_window
    }),
    (SettingsPage::SsdWear, ControlId::SsdWearWarn, |v| {
        &mut v.choices.warn_repeats
    }),
    (SettingsPage::SsdWear, ControlId::SsdWearNtfs, |v| {
        &mut v.choices.wear_alarm.ntfs_memory
    }),
    (SettingsPage::General, ControlId::GeneralShowIcons, |v| {
        &mut v.choices.show_icons
    }),
    (SettingsPage::General, ControlId::GeneralShowMemory, |v| {
        &mut v.choices.show_memory
    }),
    (SettingsPage::General, ControlId::GeneralShowKeyBar, |v| {
        &mut v.choices.show_key_bar
    }),
    (SettingsPage::Search, ControlId::SearchAsYouType, |v| {
        &mut v.choices.search_as_you_type
    }),
    (SettingsPage::Search, ControlId::SearchShowAll, |v| {
        &mut v.choices.show_all_when_empty
    }),
    (SettingsPage::Search, ControlId::SearchSelectOnClick, |v| {
        &mut v.choices.select_on_click
    }),
    (
        SettingsPage::Search,
        ControlId::SearchSelectOnActivate,
        |v| &mut v.choices.select_on_activate,
    ),
];

/// A drop-down list of a page and the setting it shows.
#[derive(Clone, Copy)]
struct DropDown {
    page: SettingsPage,
    control: ControlId,
    names: fn(&Strings) -> Vec<String>,
    /// The item that shows the setting.
    place: fn(&Choices) -> usize,
    /// Sets the setting to the item at an index, which outside the list
    /// changes nothing.
    choose: fn(&mut Choices, usize),
}

const DROP_DOWNS: [DropDown; 5] = [
    DropDown {
        page: SettingsPage::General,
        control: ControlId::GeneralLanguage,
        // Windows default, then the shipped languages as the Language menu
        // lists them (DESIGN.md: Language).
        names: |strings| {
            let shipped = LANGUAGES
                .iter()
                .map(|language| without_access_key(&language.label(strings)));
            std::iter::once(strings.text("settings_general.windows_default").to_owned())
                .chain(shipped)
                .collect()
        },
        // A saved tag that no longer ships shows as Windows default; it
        // stays saved unless the person chooses.
        place: |choices| choices.language.shipped().map_or(0, |index| index + 1),
        choose: |choices, place| {
            if place <= LANGUAGES.len() {
                choices.language = LanguageChoice::at(place.checked_sub(1));
            }
        },
    },
    DropDown {
        page: SettingsPage::General,
        control: ControlId::GeneralTheme,
        names: |strings| texts(strings, Theme::ALL.map(Theme::label)),
        place: |choices| place_in(&Theme::ALL, choices.theme),
        choose: |choices, place| choose_from(&Theme::ALL, place, &mut choices.theme),
    },
    DropDown {
        page: SettingsPage::General,
        control: ControlId::GeneralSizes,
        names: |strings| texts(strings, SizeFormat::ALL.map(SizeFormat::label)),
        place: |choices| place_in(&SizeFormat::ALL, choices.size_format),
        choose: |choices, place| choose_from(&SizeFormat::ALL, place, &mut choices.size_format),
    },
    DropDown {
        page: SettingsPage::General,
        control: ControlId::GeneralDates,
        names: |strings| texts(strings, DateFormat::ALL.map(DateFormat::label)),
        place: |choices| place_in(&DateFormat::ALL, choices.date_format),
        choose: |choices, place| choose_from(&DateFormat::ALL, place, &mut choices.date_format),
    },
    DropDown {
        page: SettingsPage::Files,
        control: ControlId::FilesPolicy,
        names: |strings| policy_names(strings).map(str::to_owned).to_vec(),
        place: |choices| place_in(&Policy::ALL, choices.copy_policy),
        choose: |choices, place| choose_from(&Policy::ALL, place, &mut choices.copy_policy),
    },
];

fn texts(strings: &Strings, keys: [&'static str; 3]) -> Vec<String> {
    keys.map(|key| strings.text(key).to_owned()).to_vec()
}

/// The index of `value` in `all`, or 0 for a value that the list does not
/// offer.
fn place_in<T: PartialEq>(all: &[T], value: T) -> usize {
    all.iter().position(|each| *each == value).unwrap_or(0)
}

fn choose_from<T: Copy>(all: &[T], place: usize, value: &mut T) {
    if let Some(chosen) = all.get(place) {
        *value = *chosen;
    }
}

/// Each program box, its page, its Browse… button, its cue and the command
/// it shows.
const PROGRAMS: [(SettingsPage, ControlId, ControlId, &str, Field<String>); 6] = [
    (
        SettingsPage::Search,
        ControlId::SearchOpenFolders,
        ControlId::SearchOpenFoldersBrowse,
        "settings_search.cue_commander",
        |v| &mut v.choices.open_folders,
    ),
    (
        SettingsPage::Search,
        ControlId::SearchOpenFiles,
        ControlId::SearchOpenFilesBrowse,
        "settings_search.cue_commander",
        |v| &mut v.choices.open_files,
    ),
    (
        SettingsPage::Search,
        ControlId::SearchOpenLocation,
        ControlId::SearchOpenLocationBrowse,
        "settings_search.cue_explorer",
        |v| &mut v.choices.open_file_location,
    ),
    (
        SettingsPage::Files,
        ControlId::FilesViewer,
        ControlId::FilesViewerBrowse,
        "settings_files.cue_default",
        |v| &mut v.choices.external_viewer,
    ),
    (
        SettingsPage::Files,
        ControlId::FilesEditor,
        ControlId::FilesEditorBrowse,
        "settings_files.cue_editor",
        |v| &mut v.choices.editor,
    ),
    (
        SettingsPage::Files,
        ControlId::FilesCompare,
        ControlId::FilesCompareBrowse,
        "settings_files.cue_compare",
        |v| &mut v.choices.compare_tool,
    ),
];

/// The Context menu page's option buttons and the visibility each sets.
const VISIBILITY_BUTTONS: [(ControlId, ItemVisibility); 3] = [
    (ControlId::ContextMenuShow, ItemVisibility::Shown),
    (
        ControlId::ContextMenuShowWithShift,
        ItemVisibility::WithShift,
    ),
    (ControlId::ContextMenuHide, ItemVisibility::Hidden),
];

const SHOW_SHORTCUTS: [(Mode, ControlId, ControlId); 2] = [
    (
        Mode::Search,
        ControlId::KeyboardShortcut,
        ControlId::KeyboardClear,
    ),
    (
        Mode::Commander,
        ControlId::KeyboardCommanderShortcut,
        ControlId::KeyboardCommanderClear,
    ),
];

fn shortcut_control(mode: Mode) -> ControlId {
    match mode {
        Mode::Search => ControlId::KeyboardShortcut,
        Mode::Commander => ControlId::KeyboardCommanderShortcut,
    }
}

/// The Include setting that a check box shows.
type IncludeField = fn(&mut IndexSettings) -> &mut bool;

/// Each check box of the Index page and the setting it shows.
const INCLUDE_CHECK_BOXES: [(ControlId, IncludeField); 4] = [
    (ControlId::IndexNewDrives, |i| &mut i.include_new_drives),
    (ControlId::IndexHidden, |i| &mut i.exclude_hidden),
    (ControlId::IndexSystem, |i| &mut i.exclude_system),
    (ControlId::IndexDatesCreated, |i| &mut i.dates_created),
];

/// The Index page's controls that change the settings, which are disabled
/// while the service gives none.
const INCLUDE_CONTROLS: [ControlId; 8] = [
    ControlId::IndexFolders,
    ControlId::IndexModify,
    ControlId::IndexNewDrives,
    ControlId::IndexHidden,
    ControlId::IndexSystem,
    ControlId::IndexNames,
    ControlId::IndexDatesCreated,
    ControlId::IndexRestore,
];

/// Each line of the SSD wear page's alarm: its check box, its number box
/// and the catalogue key of the tooltip that both show.
const WEAR_LINES: [(WearLine, ControlId, ControlId, &str); 6] = [
    (
        WearLine::FileWrites,
        ControlId::SsdWearFileWrites,
        ControlId::SsdWearFileWritesNumber,
        "settings_ssd_wear.file_writes_tip",
    ),
    (
        WearLine::FileWritten,
        ControlId::SsdWearFileWritten,
        ControlId::SsdWearFileWrittenNumber,
        "settings_ssd_wear.file_written_tip",
    ),
    (
        WearLine::FolderWritten,
        ControlId::SsdWearFolderWritten,
        ControlId::SsdWearFolderWrittenNumber,
        "settings_ssd_wear.folder_written_tip",
    ),
    (
        WearLine::ProgramWritten,
        ControlId::SsdWearProgramWritten,
        ControlId::SsdWearProgramWrittenNumber,
        "settings_ssd_wear.program_written_tip",
    ),
    (
        WearLine::DiskDay,
        ControlId::SsdWearDiskDay,
        ControlId::SsdWearDiskDayNumber,
        "settings_ssd_wear.disk_day_tip",
    ),
    (
        WearLine::DiskWeek,
        ControlId::SsdWearDiskWeek,
        ControlId::SsdWearDiskWeekNumber,
        "settings_ssd_wear.disk_week_tip",
    ),
];

/// Each page's Reset.
const RESTORE: [(SettingsPage, ControlId); 7] = [
    (SettingsPage::General, ControlId::GeneralRestore),
    (SettingsPage::Search, ControlId::SearchRestore),
    (SettingsPage::Files, ControlId::FilesRestore),
    (SettingsPage::ContextMenu, ControlId::ContextMenuRestore),
    (SettingsPage::Keyboard, ControlId::KeyboardRestore),
    (SettingsPage::SsdWear, ControlId::SsdWearRestore),
    (SettingsPage::Index, ControlId::IndexRestore),
];

fn is(id: u16, control: ControlId) -> bool {
    id == control.id()
}

/// Moves the focus to the page list when `control` has it and is, or is
/// about to be, hidden or disabled, because such a control keeps the focus
/// but takes no key.
fn focus_off(dialog: Hwnd, control: Hwnd) {
    if Hwnd::focused() == Some(control)
        && let Some(pages) = dialog::item(dialog, ControlId::SettingsPages.id())
    {
        pages.focus();
    }
}

/// A page's table: its list, and the tooltip of each of its rows.
struct Table<const N: usize> {
    list: CellList<N>,
    tips: RefCell<Vec<String>>,
}

impl<const N: usize> Table<N> {
    fn new(list: CellList<N>) -> Table<N> {
        Table {
            list,
            tips: RefCell::default(),
        }
    }

    fn update(&self, rows: Vec<TableRow<N>>) {
        let (cells, tips) = rows.into_iter().map(|row| (row.cells, row.tip)).unzip();
        self.tips.replace(tips);
        self.list.update(cells);
    }

    /// Draws its icons again, when icons are shown or hidden or the system
    /// colours or the DPI change.
    fn redraw_icons(&self) {
        self.list.set_icons();
    }

    fn tip(&self, row: usize) -> Option<String> {
        self.tips
            .borrow()
            .get(row)
            .filter(|tip| !tip.is_empty())
            .cloned()
    }
}

/// A page that showed at least once.
struct Page {
    hwnd: Hwnd,
    /// Its tooltip, when it has one; those of the answer and the fix buttons
    /// follow the service.
    tips: OnceCell<Tooltip>,
}

/// The Settings dialog (DESIGN.md: Settings dialog).
pub(super) struct SettingsDialog<'a> {
    main: &'a MainWindow,
    /// The main window, which applies the settings.
    window: Hwnd,
    strings: Strings,
    draft: RefCell<SettingsDraft>,
    /// The pages in [`SettingsPage::ALL`]'s order, each once it first
    /// showed. A page is made then, not when the dialog opens, so the
    /// dialog shows without waiting for every page's controls; the draft
    /// holds the values of a page not made yet.
    pages: [OnceCell<Page>; SettingsPage::ALL.len()],
    /// The fonts of the pages' titles and of the status bar, and the ones
    /// that a new DPI replaced. They live until the dialog ends, because
    /// `WM_SETFONT` does not take ownership.
    fonts: RefCell<Vec<Font>>,
    /// The one width of the push buttons, which a page made later gets.
    button_width: Cell<Option<Px>>,
    /// The pages the page list shows, which the search box keeps; the
    /// shown page is one of them, or none when the list is empty.
    listed: RefCell<Vec<SettingsPage>>,
    shown: Cell<Option<SettingsPage>>,
    /// The commands the Keyboard page lists, after its filter.
    commands: RefCell<Vec<CommandRow>>,
    /// `None` while the commands show in the menus' order.
    command_sort: Cell<Option<HeaderSort>>,
    /// The Context menu page's items, once the page is made, as the tables
    /// below.
    items: OnceCell<Table<2>>,
    /// The item that the Context menu page's option buttons set, an index in
    /// [`ContextItem::all`]: the one selected last, because a click below the
    /// rows leaves none selected.
    item: Cell<usize>,
    /// The Index page's drives and folders.
    folders: OnceCell<Table<4>>,
    /// The Service page's programs.
    programs: OnceCell<Table<5>>,
    /// The accounts that the Visibility page lists.
    accounts: OnceCell<Table<2>>,
    /// Whether the dialog is setting its controls, whose notifications then
    /// change nothing.
    filling: Cell<bool>,
    balloon: Balloon,
    /// The balloon a change asked for, beside its control, which shows once
    /// the message that made the change is handled, in place of the previous
    /// one.
    note: RefCell<Option<(Hwnd, String)>>,
    /// The keys pressed while the shortcut box has the focus, which reach
    /// the dialog instead of the box (DESIGN.md: The Keyboard page).
    capture: Cell<Option<(Mode, Capture)>>,
    /// Whether the person confirmed Reset all, which the main window carries
    /// out once the dialog has closed.
    resets: Cell<bool>,
    /// Accepted settings work keeps its captured edits and continuation while
    /// the dialog remains usable; its command buttons wait for acknowledgment.
    saving: RefCell<Option<Saving>>,
    /// The pages' font and its bold form, for the captions that the search
    /// finds; they outlive the dialog's controls.
    highlight: RefCell<Option<(Font, Font)>>,
    /// The status bar at the dialog's bottom (DESIGN.md: Status bar).
    status: OnceCell<StatusBar>,
    /// The status bar's group widths and its font's height, which place it
    /// once the dialog's buttons have their width.
    status_widths: Cell<Option<(StatusWidths, Px)>>,
    /// The DPI at which `measure_again` or `init` measured the dialog.
    measured: Cell<Option<Dpi>>,
    status_layout: Cell<Option<StatusLayout>>,
    apply_shield: Cell<Option<bool>>,
}

impl<'a> SettingsDialog<'a> {
    pub(super) fn new(
        main: &'a MainWindow,
        window: Hwnd,
        strings: Strings,
        values: SettingsValues,
    ) -> SettingsDialog<'a> {
        SettingsDialog {
            main,
            window,
            strings,
            draft: RefCell::new(SettingsDraft::new(values)),
            pages: Default::default(),
            fonts: RefCell::new(Vec::new()),
            button_width: Cell::new(None),
            listed: RefCell::new(SettingsPage::ALL.to_vec()),
            shown: Cell::new(None),
            commands: RefCell::new(Vec::new()),
            command_sort: Cell::new(None),
            items: OnceCell::new(),
            item: Cell::new(0),
            folders: OnceCell::new(),
            programs: OnceCell::new(),
            accounts: OnceCell::new(),
            filling: Cell::new(false),
            balloon: Balloon::default(),
            note: RefCell::new(None),
            capture: Cell::new(None),
            resets: Cell::new(false),
            saving: RefCell::new(None),
            highlight: RefCell::new(None),
            status: OnceCell::new(),
            status_widths: Cell::new(None),
            measured: Cell::new(None),
            status_layout: Cell::new(None),
            apply_shield: Cell::new(None),
        }
    }

    /// Whether the person confirmed Reset all before the dialog closed.
    pub(super) fn resets(&self) -> bool {
        self.resets.get()
    }

    /// Adds the status bar below OK, Cancel and Apply and makes the dialog
    /// that much taller; `buttons_sized` places its groups and controls.
    fn add_status_bar(&self, dialog: Hwnd) {
        let Ok(status) = StatusBar::for_dialog(dialog) else {
            return;
        };
        let (_, cancel) = self.main.settings.settings_status_texts(self.main);
        status.set_cancel_caption(&cancel);
        let _ = self.status.set(status);
        self.measure_status(dialog);
        let (Some(status), Some((_, font_height))) = (self.status.get(), self.status_widths.get())
        else {
            return;
        };
        let height = status.fit(StatusLayout::min_height(dialog.dpi(), font_height));
        let outer = dialog.screen_rect();
        dialog.set_rect(Rect {
            height: outer.height + height,
            ..outer
        });
    }

    /// Gives the status bar the dialog's font, and measures its texts in it.
    fn measure_status(&self, dialog: Hwnd) {
        let (Some(status), Ok(font)) = (self.status.get(), Font::of(dialog)) else {
            return;
        };
        for control in status.text_controls() {
            control.set_font(&font);
        }
        let (widest, _) = self.main.settings.settings_status_texts(self.main);
        let (widths, font_height) = {
            let meter = TextMeter::new(&font);
            let widths = StatusWidths::measure(&widest, &|text| meter.width(text));
            (widths, meter.height())
        };
        self.status_widths.set(Some((widths, font_height)));
        self.fonts.borrow_mut().push(font);
    }

    /// Makes the fonts of the captions that the search finds or leaves, from
    /// the dialog's font, which its pages have too.
    fn make_highlight_fonts(&self, dialog: Hwnd) {
        if let Ok(normal) = Font::of(dialog)
            && let Ok(bold) = normal.bold()
            && let Some((normal, bold)) = self.highlight.replace(Some((normal, bold)))
        {
            // Captions keep these until `highlight` gives them the new ones.
            self.fonts.borrow_mut().extend([normal, bold]);
        }
    }

    /// Measures again, at the dialog's new DPI, what the dialog manager does
    /// not scale: the fonts Settings made, the push buttons' width and the
    /// status bar.
    fn measure_again(&self, dialog: Hwnd) {
        self.measure_status(dialog);
        self.make_highlight_fonts(dialog);
        for page in SettingsPage::ALL {
            if let Some(hwnd) = self.page(page) {
                self.set_title_fonts(dialog, page, hwnd);
            }
        }
        let search = dialog::item(dialog, ControlId::SettingsSearch.id())
            .map(Hwnd::text)
            .unwrap_or_default();
        if !search.is_empty() {
            self.highlight(&search);
        }
        let width = dialog::size_buttons(dialog, self);
        self.buttons_sized(dialog, width);
    }

    /// Widens the page list to show its longest page name in the dialog's
    /// language whole, after its icon, and the dialog with it, so the pages
    /// keep their width; while the list holds every page, before the pages
    /// are made.
    fn fit_page_list(&self, dialog: Hwnd) {
        let Some(list) = self.page_list(dialog) else {
            return;
        };
        let rect = list.hwnd().rect_in(dialog);
        let frame = rect.width - list.hwnd().client_size().width;
        let extra = list.row_size().width + frame - rect.width;
        if extra > Px(0) {
            dialog::widen(dialog, rect.right(), extra);
        }
        list.fill_column();
    }

    fn page_list(&self, dialog: Hwnd) -> Option<IconList> {
        IconList::of_dialog(dialog, ControlId::SettingsPages.id())
    }

    /// The place in `pages` of `page`.
    fn slot(&self, page: SettingsPage) -> &OnceCell<Page> {
        let index = (SettingsPage::ALL.iter())
            .position(|each| *each == page)
            .expect("ALL holds every page");
        &self.pages[index]
    }

    /// The window of `page`, once it was made.
    fn page(&self, page: SettingsPage) -> Option<Hwnd> {
        self.slot(page).get().map(|page| page.hwnd)
    }

    /// The tooltip of `page`.
    fn tips(&self, page: SettingsPage) -> Option<Tooltip> {
        self.slot(page).get()?.tips.get().copied()
    }

    fn control(&self, page: SettingsPage, control: ControlId) -> Option<Hwnd> {
        dialog::item(self.page(page)?, control.id())
    }

    fn check_box(&self, page: SettingsPage, control: ControlId) -> Option<CheckBox> {
        CheckBox::of_dialog(self.page(page)?, control.id())
    }

    fn shortcut_box(&self, mode: Mode) -> Option<Edit> {
        Edit::of_dialog(
            self.page(SettingsPage::Keyboard)?,
            shortcut_control(mode).id(),
        )
    }

    fn drop_down(&self, page: SettingsPage, control: ControlId) -> Option<DropDownList> {
        DropDownList::of_dialog(self.page(page)?, control.id())
    }

    fn command_list(&self) -> Option<ReportList> {
        ReportList::of_dialog(
            self.page(SettingsPage::Keyboard)?,
            ControlId::KeyboardCommands.id(),
        )
    }

    fn key_list(&self) -> Option<ListBox> {
        ListBox::of_dialog(
            self.page(SettingsPage::Keyboard)?,
            ControlId::KeyboardKeys.id(),
        )
    }

    /// Runs `fill`, whose control changes then change no setting.
    fn filling(&self, fill: impl FnOnce()) {
        let was = self.filling.replace(true);
        fill();
        self.filling.set(was);
    }

    /// Sets every control of `page` from the edited values; a page not made
    /// yet is set when it is made.
    fn fill(&self, page: SettingsPage) {
        if self.page(page).is_none() {
            return;
        }
        let mut values = self.draft.borrow().edited.clone();
        self.filling(|| match page {
            SettingsPage::General
            | SettingsPage::Search
            | SettingsPage::Files
            | SettingsPage::SsdWear => {
                for (on, control, value) in CHECK_BOXES {
                    if on == page
                        && let Some(check_box) = self.check_box(page, control)
                    {
                        check_box.set_checked(*value(&mut values));
                    }
                }
                for (on, control, _, _, command) in PROGRAMS {
                    if on == page
                        && let Some(edit) = self.control(page, control)
                    {
                        edit.set_text(command(&mut values));
                    }
                }
                for each in DROP_DOWNS {
                    if each.page == page
                        && let Some(list) = self.drop_down(page, each.control)
                    {
                        list.select((each.place)(&values.choices));
                    }
                }
                if page == SettingsPage::Files {
                    for (control, checked) in [
                        (ControlId::FilesSelectFiles, !values.choices.select_folders),
                        (ControlId::FilesSelectFolders, values.choices.select_folders),
                    ] {
                        if let Some(button) = self.check_box(page, control) {
                            button.set_checked(checked);
                        }
                    }
                    self.show_policy_note(values.choices.copy_policy);
                }
                if page == SettingsPage::SsdWear {
                    self.fill_wear(&values.choices.wear_alarm);
                    self.show_wear_note();
                }
            }
            SettingsPage::ContextMenu => self.fill_context_menu(&values.choices.context_menu),
            SettingsPage::Keyboard => {
                self.show_shortcut();
                self.fill_commands(self.selected_command());
            }
            SettingsPage::Index => self.fill_include(values.include.as_mut()),
            // It holds no setting: `refresh_service` shows all of it.
            SettingsPage::Service => {}
            SettingsPage::Visibility => self.fill_visibility(None),
        });
    }

    /// Sets the SSD wear page's alarm lines from `alarm`: each check box, and
    /// its number box, which is disabled while the check box is off.
    fn fill_wear(&self, alarm: &WearAlarm) {
        self.draft.borrow_mut().wear_shown();
        let page = SettingsPage::SsdWear;
        for (line, check, number, _) in WEAR_LINES {
            let limit = alarm.line(line);
            if let Some(check_box) = self.check_box(page, check) {
                check_box.set_checked(limit.on);
            }
            if let Some(edit) = self.control(page, number) {
                edit.set_text(&limit.value.to_string());
                edit.set_enabled(limit.on);
            }
        }
    }

    /// The note beside the policy, which only Update changed files needs,
    /// because its name does not say that it replaces newer files.
    fn show_policy_note(&self, policy: Policy) {
        if let Some(note) = self.control(SettingsPage::Files, ControlId::FilesPolicyNote) {
            note.set_text(match policy {
                Policy::UpdateChanged => self.strings.text("settings_files.newer_note"),
                _ => "",
            });
        }
    }

    /// The first number box whose text its range refuses, with its page and
    /// the message that says the range; such a box is refused when OK or
    /// Apply is pressed (DESIGN.md: Dialogs).
    fn read_numbers(&self) -> Result<(), (SettingsPage, ControlId, String)> {
        let Some(line) = self.draft.borrow().refused() else {
            return Ok(());
        };
        let control = (WEAR_LINES.into_iter())
            .find_map(|(each, _, control, _)| (each == line).then_some(control))
            .expect("every wear line has its box");
        let range = line.range();
        let message = self.strings.format(
            "settings_ssd_wear.out_of_range",
            &[&range.start().to_string(), &range.end().to_string()],
        );
        Err((SettingsPage::SsdWear, control, message))
    }

    /// Sets the Context menu page's list and the option buttons of its item
    /// from `menu`.
    fn fill_context_menu(&self, menu: &ContextMenu) {
        let (Some(table), Some(page)) = (self.items.get(), self.page(SettingsPage::ContextMenu))
        else {
            return;
        };
        let items = ContextItem::all();
        let name = |item: ContextItem| without_access_key(self.strings.text(item.label()));
        let rows = (items.iter())
            .map(|&item| TableRow {
                cells: [
                    (None, name(item)),
                    captions::visibility_cell(&self.strings, menu.visibility(item)),
                ],
                tip: String::new(),
            })
            .collect();
        table.update(rows);
        if table.list.selected().is_none() {
            table.list.select(Some(self.item.get()));
        }
        let item = items[self.item.get()];
        if let Some(group) = dialog::item(page, ControlId::ContextMenuItemGroup.id()) {
            group.set_text(&format!("{}:", name(item)));
        }
        self.name_controls(SettingsPage::ContextMenu);
        for (control, shown) in VISIBILITY_BUTTONS {
            if let Some(button) = CheckBox::of_dialog(page, control.id()) {
                button.set_checked(shown == menu.visibility(item));
            }
        }
    }

    /// Sets the Index page's controls from `include`; without it, the service
    /// gave no settings, so they are disabled.
    fn fill_include(&self, include: Option<&mut IndexSettings>) {
        for control in INCLUDE_CONTROLS {
            if let Some(control) = self.control(SettingsPage::Index, control) {
                control.set_enabled(include.is_some());
            }
        }
        let Some(include) = include else {
            return;
        };
        for (control, value) in INCLUDE_CHECK_BOXES {
            if let Some(check_box) = self.check_box(SettingsPage::Index, control) {
                check_box.set_checked(*value(include));
            }
        }
        if let Some(edit) = self.control(SettingsPage::Index, ControlId::IndexNames) {
            edit.set_text(&include.excluded_names);
        }
    }

    /// Shows the service's latest state on the shown page, when it is about
    /// the service; `show_page` calls this before a hidden one shows. The
    /// controls take only what changed, because the memory and the entry
    /// counts change at nearly every refresh.
    fn refresh_service(&self, dialog: Hwnd) {
        self.adopt_include();
        match self.shown.get() {
            Some(SettingsPage::Index) => {
                let after = self.after_ok();
                let (answer, note) =
                    (self.main.settings).service_pages(self.main, &self.strings, |pages| {
                        (pages.index_answer(after), pages.dates_created_note())
                    });
                self.show_answer(SettingsPage::Index, &answer);
                if let Some(control) =
                    self.control(SettingsPage::Index, ControlId::IndexDatesCreatedNote)
                {
                    control.set_text(&note);
                }
                self.show_folders();
                self.update_rebuild(dialog);
            }
            Some(SettingsPage::Service) => self.show_service(dialog),
            Some(SettingsPage::Visibility) => {
                let answer =
                    (self.main.settings)
                        .service_pages(self.main, &self.strings, |pages| pages.visibility_answer());
                self.show_answer(SettingsPage::Visibility, &answer);
            }
            _ => {}
        }
    }

    /// Takes the Include settings once the service gives them, when the
    /// dialog opened without them.
    fn adopt_include(&self) {
        let missing = self.draft.borrow().edited.include.is_none();
        if !missing {
            return;
        }
        if let Some(applied) = self.main.settings.applied_include(self.main) {
            self.draft.borrow_mut().include_arrived(applied);
            self.fill(SettingsPage::Index);
        }
    }

    /// What the index holds once the edited settings apply: the service's
    /// count of them (DESIGN.md: The Index page).
    fn after_ok(&self) -> AfterOk {
        let (edited, applied) = {
            let draft = self.draft.borrow();
            (
                draft.edited.include.clone(),
                draft.last_applied().include.clone(),
            )
        };
        let (Some(edited), Some(applied)) = (edited, applied) else {
            return AfterOk::Unchanged;
        };
        if edited == applied {
            return AfterOk::Unchanged;
        }
        if !self.counts_included() {
            return AfterOk::NotCounted;
        }
        match self.main.settings.included_count(self.main) {
            IncludeCount::Waiting | IncludeCount::Asked(_) => AfterOk::Counting,
            IncludeCount::Cancelled => AfterOk::Cancelled,
            IncludeCount::Arrived(Ok(entries)) => {
                let volumes = self.main.settings.connected_volumes(self.main);
                let volumes: Vec<&str> = volumes.iter().map(String::as_str).collect();
                AfterOk::Counted {
                    entries,
                    adds: edited.adds_to(&applied, &volumes),
                }
            }
            IncludeCount::Arrived(Err(failure)) => AfterOk::Failed(failure),
        }
    }

    /// Shows `answer` on `page`, its icon in the system colours of now. The
    /// icon shows also while icons are hidden, because it says something that
    /// the text beside it does not.
    fn show_answer(&self, page: SettingsPage, answer: &Answer) {
        let Some(hwnd) = self.page(page) else {
            return;
        };
        let Some((_, [icon, title, note])) = ANSWERS.into_iter().find(|(each, _)| *each == page)
        else {
            return;
        };
        for (control, text) in [(title, &answer.title), (note, &answer.note)] {
            if let Some(control) = dialog::item(hwnd, control.id()) {
                control.set_text(text);
                if let Some(tips) = self.tips(page) {
                    tips.set(control, &answer.tip);
                }
            }
        }
        if let Some(label) = GlyphLabel::of_dialog(hwnd, icon.id()) {
            let (glyph, tone) = answer.icon;
            label.show_colored(glyph, icon::LARGE.to_px(hwnd.dpi()), tone_color(tone));
        }
    }

    /// Draws `page`'s administrator shield as [`Self::show_answer`] draws the
    /// answer's icon.
    fn show_admin_icon(&self, page: SettingsPage) {
        let Some(hwnd) = self.page(page) else {
            return;
        };
        for (each, shield) in ADMIN_ICONS {
            if each == page
                && let Some(label) = GlyphLabel::of_dialog(hwnd, shield.id())
            {
                label.show_glyph(Glyph::Shield, icon::TEXT_HEIGHT.to_px(hwnd.dpi()));
            }
        }
    }

    /// Lists the drives with their state, and what the edited settings leave
    /// out of each.
    fn show_folders(&self) {
        let include = self.draft.borrow().edited.include.clone();
        let (Some(table), Some(include)) = (self.folders.get(), include) else {
            return;
        };
        let drives = self.main.settings.include_drives(self.main, &include);
        let rows = (self.main.settings).service_pages(self.main, &self.strings, |pages| {
            pages.folders(&drives, &include)
        });
        self.filling(|| table.update(rows));
    }

    /// The Include settings changed: shows them, and asks the service for a
    /// new count once the person stops changing them for a moment.
    fn include_changed(&self, dialog: Hwnd) {
        self.main
            .settings
            .forget_included_count(self.main, self.window);
        self.refresh_service(dialog);
        dialog.set_timer(COUNT_TIMER, COUNT_DELAY_MS);
    }

    /// Whether the service counts edited Include settings for this person.
    fn counts_included(&self) -> bool {
        (self.main.settings)
            .service_pages(self.main, &self.strings, |pages| pages.counts_included())
    }

    /// Asks the service to count the edited Include settings, unless they
    /// are the applied ones, whose count is the index's.
    fn count_included(&self, dialog: Hwnd) {
        dialog.kill_timer(COUNT_TIMER);
        let (edited, applied) = {
            let draft = self.draft.borrow();
            (
                draft.edited.include.clone(),
                draft.last_applied().include.clone(),
            )
        };
        if let Some(edited) = edited
            && Some(&edited) != applied.as_ref()
            && self.counts_included()
        {
            self.main.settings.count_included(self.main, edited);
        }
    }

    /// Modify… opens Indexed folders, whose OK puts its choices on the page.
    fn modify_folders(&self, dialog: Hwnd) {
        let Some(include) = self.draft.borrow().edited.include.clone() else {
            return;
        };
        let drives = self.main.settings.include_drives(self.main, &include);
        let state = IndexedFolders::new(self.main, &self.strings, &drives, include);
        let captions = DialogCaptions::new(DialogId::IndexedFolders, &self.strings);
        let ended = dialog::run_modal(dialog, DialogId::IndexedFolders, &captions, &state);
        if matches!(ended, Ok(DialogEnd::Ok)) {
            self.draft.borrow_mut().edited.include = Some(state.into_settings());
            self.fill(SettingsPage::Index);
            self.include_changed(dialog);
        }
    }

    /// Makes `step` the one whose answer the dialog awaits. It belongs to the
    /// save that began at `since`, or begins one.
    fn await_step(&self, step: Awaited, since: Option<Instant>) {
        let since = since.unwrap_or_else(Instant::now);
        self.saving.replace(Some(Saving { since, step }));
    }

    /// Saves the captured service settings, as a step of the save that began
    /// at `since`, if one did; later edits remain in the draft.
    fn save_service(
        &self,
        service: Option<ServiceChanges>,
        after: AfterSave,
        since: Option<Instant>,
    ) -> bool {
        let Some(mut service) = service else {
            return false;
        };
        // The dialog can open before Windows gave the drives' labels, so the
        // saved names take them now. A drive that appeared since gets no
        // choice here, because the draft would then differ from what is saved.
        service.include = service.include.map(|include| {
            let shown = self.main.settings.include_drives(self.main, &include);
            let mut drives = connected_drives(&shown);
            drives.retain(|(volume, _)| include.drive(volume).is_some());
            include.with_drives(&drives)
        });
        self.await_step(Awaited::Service(service.clone(), after), since);
        self.main
            .settings
            .run_as_administrator(self.main, Elevated::Save(service));
        true
    }

    /// The row of the account that the Visibility page's list selects.
    fn selected_account(&self) -> Option<usize> {
        self.accounts.get()?.list.selected()
    }

    /// Sets the Visibility page's controls from the edited list, with the
    /// row at `selected` selected. While the list could not be read, they
    /// are disabled and the list says why.
    fn fill_visibility(&self, selected: Option<usize>) {
        let (sids, everyone) = match &self.draft.borrow().edited.see_every_file {
            Ok(list) => (Some(list.lines().to_vec()), list.everyone()),
            Err(_) => (None, false),
        };
        for control in [
            ControlId::VisibilityEveryone,
            ControlId::VisibilityList,
            ControlId::VisibilityAdd,
        ] {
            if let Some(control) = self.control(SettingsPage::Visibility, control) {
                control.set_enabled(sids.is_some());
            }
        }
        if let Some(check) = self.check_box(SettingsPage::Visibility, ControlId::VisibilityEveryone)
        {
            self.filling(|| check.set_checked(everyone));
        }
        let readable = sids.is_some();
        let sids = sids.unwrap_or_default();
        let rows = (self.main.settings).account_rows(self.main, &self.strings, &sids);
        if let Some(table) = self.accounts.get() {
            self.filling(|| {
                table.update(rows);
                table.list.select(selected);
            });
        }
        if let Some(note) = self.control(SettingsPage::Visibility, ControlId::VisibilityNote) {
            note.set_text(if readable && !everyone {
                self.strings.text("settings_visibility.note")
            } else {
                ""
            });
        }
        self.update_visibility_buttons();
    }

    /// Remove needs a selected row of a list that was read.
    fn update_visibility_buttons(&self) {
        let selected = self.selected_account().is_some();
        let readable = self.draft.borrow().edited.see_every_file.is_ok();
        if let Some(remove) = self.control(SettingsPage::Visibility, ControlId::VisibilityRemove) {
            let enabled = selected && readable;
            // A disabled button keeps the focus but takes no key. Add… is
            // what the person does next once the last entry is removed.
            if !enabled
                && Hwnd::focused() == Some(remove)
                && let Some(add) = self.control(SettingsPage::Visibility, ControlId::VisibilityAdd)
            {
                add.focus();
            }
            remove.set_enabled(enabled);
        }
    }

    fn disk_list(&self) -> Option<ReportList> {
        ReportList::of_dialog(
            self.page(SettingsPage::SsdWear)?,
            ControlId::SsdWearDisks.id(),
        )
    }

    /// Shows the SSD wear page's disk list (DESIGN.md: The SSD wear page):
    /// the rows once the service answered, or the list's empty text. The list
    /// is hidden until the answer or [`DISKS_TIMER`], so a quick answer shows
    /// only itself.
    fn show_disks(&self, dialog: Hwnd) {
        dialog.kill_timer(DISKS_TIMER);
        let (Some(list), Some(control)) = (
            self.disk_list(),
            self.control(SettingsPage::SsdWear, ControlId::SsdWearDisks),
        ) else {
            return;
        };
        let rows = self.main.settings.disk_rows(self.main, &self.strings);
        // Replacing the rows makes the list ask for its empty text again.
        list.set_rows(&rows, None);
        control.set_visible(true);
    }

    /// Shows in the warnings' title that they need a newer service while the
    /// service refuses the watch, which stops them all.
    fn show_wear_note(&self) {
        if let Some(title) = self.control(SettingsPage::SsdWear, ControlId::SsdWearWarnGroup) {
            let key = if self.main.wear.refused() {
                "settings_ssd_wear.warnings_need_newer"
            } else {
                "settings_ssd_wear.warn_me"
            };
            title.set_text(self.strings.text(key));
        }
    }

    /// Add… opens Windows' Select Users or Groups dialog, and adds those
    /// the person chose that the list does not hold.
    fn add_accounts(&self, dialog: Hwnd) {
        let chosen = match win::accounts::pick_accounts(dialog) {
            Ok(chosen) => chosen,
            Err(error) => {
                let text = self.strings.format(
                    "settings_visibility.picker_failed",
                    &[&win::error_text(&error)],
                );
                win::dialog::error_box(Some(dialog), &text, self.strings.text("settings.title"));
                return;
            }
        };
        let Some(first) = chosen.first() else {
            return;
        };
        let selected = {
            let mut draft = self.draft.borrow_mut();
            let Ok(list) = &mut draft.edited.see_every_file else {
                return;
            };
            for sid in &chosen {
                list.add(sid.clone());
            }
            (list.lines().iter()).position(|sid| sid.eq_ignore_ascii_case(first))
        };
        self.fill_visibility(selected);
    }

    /// Remove takes the selected row off the list and selects the row that
    /// takes its place.
    fn remove_account(&self) {
        let Some(index) = self.selected_account() else {
            return;
        };
        let left = {
            let mut draft = self.draft.borrow_mut();
            let Ok(list) = &mut draft.edited.see_every_file else {
                return;
            };
            list.remove(index);
            list.lines().len()
        };
        self.fill_visibility((left > 0).then(|| index.min(left - 1)));
    }

    /// Asks the service to rebuild the index, as administrator (DESIGN.md:
    /// The Index page).
    fn rebuild(&self, dialog: Hwnd) {
        if self.saving.borrow().is_some() {
            return;
        }
        self.await_step(Awaited::Rebuild, None);
        self.main
            .settings
            .run_as_administrator(self.main, Elevated::Rebuild);
        self.update_apply(dialog);
    }

    /// The answer of the copy that runs as administrator, which the main
    /// window holds: saved settings become applied, and after OK the dialog
    /// closes; refused ones stay edited, and a failure says why. The
    /// service shows a rebuild in its drives' state.
    fn save_answered(&self, dialog: Hwnd) {
        if matches!(
            self.saving.borrow().as_ref().map(|saving| &saving.step),
            Some(Awaited::Shortcut { .. })
        ) {
            self.shortcut_answered(dialog);
            return;
        }
        if matches!(
            self.saving.borrow().as_ref().map(|saving| &saving.step),
            Some(Awaited::SignIn { .. })
        ) {
            self.sign_in_answered(dialog);
            return;
        }
        let Some(answer) = self.main.settings.take_elevated_answer() else {
            return;
        };
        let Some(Saving { since, step }) = self.saving.take() else {
            return;
        };
        match (step, answer) {
            (Awaited::Service(service, after), Ok(())) => {
                self.draft.borrow_mut().service_saved(service);
                if after == AfterSave::Close && self.apply(dialog, AfterSave::Close, Some(since)) {
                    dialog::end(dialog, DialogEnd::Ok);
                    return;
                }
            }
            (Awaited::Rebuild, Ok(())) | (_, Err(NotSaved::Declined)) => {}
            (Awaited::SignIn { .. } | Awaited::Shortcut { .. }, Ok(())) => {
                unreachable!("shortcut and registry replies are handled separately")
            }
            (step, Err(NotSaved::Failed(reason))) => {
                let key = match step {
                    Awaited::Service(..) => "settings.not_saved",
                    Awaited::Rebuild => "settings_index.not_rebuilt",
                    Awaited::SignIn { .. } | Awaited::Shortcut { .. } => {
                        unreachable!("shortcut and registry replies are handled separately")
                    }
                };
                let text = self.strings.format(key, &[&reason]);
                win::dialog::error_box(Some(dialog), &text, self.strings.text("settings.title"));
            }
        }
        self.refresh_service(dialog);
        self.update_apply(dialog);
    }

    fn shortcut_answered(&self, dialog: Hwnd) {
        let answer = {
            let mut saving = self.saving.borrow_mut();
            let Some(Saving {
                step: Awaited::Shortcut { registration, .. },
                ..
            }) = saving.as_mut()
            else {
                return;
            };
            registration.poll()
        };
        let Some(answer) = answer else { return };
        let Some(Saving { since, step }) = self.saving.take() else {
            return;
        };
        let Awaited::Shortcut {
            registration,
            applying,
            ..
        } = step
        else {
            return;
        };
        let after = applying.after;
        match answer {
            Ok(()) => {
                if self.apply_ready(dialog, *applying, Some(registration), Some(since))
                    && after == AfterSave::Close
                    && self.apply(dialog, AfterSave::Close, Some(since))
                {
                    dialog::end(dialog, DialogEnd::Ok);
                }
            }
            Err(error) => {
                self.refuse_shortcut(dialog, &error);
                self.update_apply(dialog);
            }
        }
    }

    fn sign_in_answered(&self, dialog: Hwnd) {
        let (id, on, answer) = {
            let saving = self.saving.borrow();
            let Some(Saving {
                step: Awaited::SignIn { id, on, .. },
                ..
            }) = saving.as_ref()
            else {
                return;
            };
            (*id, *on, self.main.settings.take_sign_in_saved(*id))
        };
        let Some(answer) = answer else { return };
        let changed = {
            let mut draft = self.draft.borrow_mut();
            let in_effect = if answer.is_ok() {
                on
            } else {
                draft.last_applied().start_at_sign_in
            };
            draft.sign_in_saved(on, in_effect)
        };
        if changed
            && let Some(check) = self.check_box(SettingsPage::General, ControlId::GeneralSignIn)
        {
            let on = self.draft.borrow().edited.start_at_sign_in;
            self.filling(|| check.set_checked(on));
        }
        if let Err(error) = answer {
            let text = self.strings.format(
                "message.registry_failed",
                &[
                    &without_access_key(self.strings.text("settings_general.sign_in")),
                    &win::error_text(&error),
                ],
            );
            win::dialog::error_box(Some(dialog), &text, self.strings.text("settings.title"));
        }
        if !self.main.settings.sign_in_is_current(self.main, id) || win::window::quit_pending() {
            return;
        }
        let Some(Saving {
            since,
            step: Awaited::SignIn { service, after, .. },
        }) = self.saving.take()
        else {
            return;
        };
        let saving = self.save_service(service, after, Some(since));
        if !saving && after == AfterSave::Close && self.apply(dialog, AfterSave::Close, Some(since))
        {
            dialog::end(dialog, DialogEnd::Ok);
            return;
        }
        self.refresh_service(dialog);
        self.update_apply(dialog);
    }

    /// Lists the commands that the filter keeps, with `selected` selected,
    /// or the first.
    fn fill_commands(&self, selected: Option<CommandId>) {
        let filter = self
            .control(SettingsPage::Keyboard, ControlId::KeyboardFilter)
            .map(Hwnd::text)
            .unwrap_or_default();
        let mut rows = {
            let draft = self.draft.borrow();
            command_rows(
                &self.strings,
                &draft.edited.choices.shortcuts,
                Mode::ALL.map(|mode| self.main.shortcuts.registered(mode)),
                &filter,
            )
        };
        if let Some(sort) = self.command_sort.get() {
            sort_rows(&mut rows, sort);
        }
        let index = selected
            .and_then(|command| rows.iter().position(|row| row.command == command))
            .or((!rows.is_empty()).then_some(0));
        let cells_of = |rows: &[CommandRow]| -> Vec<[String; 2]> {
            rows.iter()
                .map(|row| [row.place.clone(), row.keys.clone()])
                .collect()
        };
        let cells = cells_of(rows.as_slice());
        // The same commands, as after a shortcut changed, keep the list's
        // scroll and selection: only the cells that changed are written.
        let shown = {
            let shown = self.commands.borrow();
            (shown.len() == rows.len()
                && shown
                    .iter()
                    .zip(&rows)
                    .all(|(old, new)| old.command == new.command))
            .then(|| cells_of(shown.as_slice()))
        };
        self.commands.replace(rows);
        if let Some(list) = self.command_list() {
            match shown {
                Some(shown) => self.filling(|| list.change_rows(&shown, &cells)),
                None => self.filling(|| list.set_rows(&cells, index)),
            }
        }
        self.fill_keys(0);
    }

    fn sort_commands(&self, column: usize) {
        let sort = HeaderSort::clicked(self.command_sort.get(), column);
        self.command_sort.set(Some(sort));
        if let Some(list) = self.command_list() {
            list.show_sort(2, sort);
        }
        self.fill_commands(self.selected_command());
    }

    /// Lists the selected command's shortcuts, with the one at `selected`
    /// selected.
    fn fill_keys(&self, selected: usize) {
        let keys: Vec<String> = match self.selected_command() {
            Some(command @ (CommandId::ShowSearch | CommandId::ShowCommander)) => self
                .main
                .shortcuts
                .registered(if command == CommandId::ShowSearch {
                    Mode::Search
                } else {
                    Mode::Commander
                })
                .map(|show| show.text(&self.strings))
                .into_iter()
                .collect(),
            Some(command) => {
                let draft = self.draft.borrow();
                draft
                    .edited
                    .choices
                    .shortcuts
                    .of(command)
                    .iter()
                    .map(|key| key.text(&self.strings))
                    .collect()
            }
            None => Vec::new(),
        };
        let title = match self.selected_command() {
            Some(command) => self.strings.format(
                "settings_keyboard.keys",
                &[&command_place(&self.strings, command)],
            ),
            None => self
                .strings
                .text("settings_keyboard.keys_column")
                .to_owned(),
        };
        if let Some(label) = self.control(SettingsPage::Keyboard, ControlId::KeyboardKeysLabel) {
            label.set_text(&title);
        }
        if let Some(list) = self.key_list() {
            self.filling(|| list.set_items(&keys, selected.min(keys.len().saturating_sub(1))));
        }
        self.update_key_buttons();
    }

    fn selected_command(&self) -> Option<CommandId> {
        let index = self.command_list()?.selected()?;
        self.commands.borrow().get(index).map(|row| row.command)
    }

    fn selected_key(&self) -> Option<Keystroke> {
        let command = self.selected_command()?;
        let index = self.key_list()?.selected()?;
        let draft = self.draft.borrow();
        draft
            .edited
            .choices
            .shortcuts
            .of(command)
            .get(index)
            .copied()
    }

    /// Add… needs a command; Edit… and Remove need one of its shortcuts.
    /// Global shortcuts are set in their boxes above the list.
    fn update_key_buttons(&self) {
        let command = self.selected_command().is_some_and(|command| {
            !matches!(command, CommandId::ShowSearch | CommandId::ShowCommander)
        });
        let key = self.selected_key().is_some();
        for (control, enabled) in [
            (ControlId::KeyboardAdd, command),
            (ControlId::KeyboardEdit, key),
            (ControlId::KeyboardRemove, key),
        ] {
            if let Some(button) = self.control(SettingsPage::Keyboard, control) {
                // Remove takes a command's last shortcut away; Add… is what
                // the person does next.
                if !enabled && Hwnd::focused() == Some(button) {
                    match self.control(SettingsPage::Keyboard, ControlId::KeyboardAdd) {
                        Some(add) if command => add.focus(),
                        _ => focus_off(button.parent().parent(), button),
                    }
                }
                button.set_enabled(enabled);
            }
        }
    }

    /// Only captured keystrokes set these boxes; pasted text is discarded.
    fn show_shortcut(&self) {
        for (mode, _, clear) in SHOW_SHORTCUTS {
            let shortcut = self.draft.borrow().edited.choices.show_shortcut(mode);
            if let Some(shortcut_box) = self.shortcut_box(mode) {
                let text =
                    shortcut.map_or_else(String::new, |shortcut| shortcut.text(&self.strings));
                self.filling(|| shortcut_box.set_text_caret_at_end(&text));
            }
            if let Some(clear) = self.control(SettingsPage::Keyboard, clear) {
                clear.set_enabled(shortcut.is_some());
            }
        }
        self.show_shortcut_hint();
    }

    /// The two lines under the shortcut boxes, which say what taking a
    /// Windows key over does for the shortcut being edited and are empty
    /// otherwise. Their height is fixed, so the page never moves while the
    /// person types.
    fn show_shortcut_hint(&self) {
        let capture = self.capture.take();
        let mode = capture.as_ref().map_or(Mode::Search, |(mode, _)| *mode);
        self.capture.set(capture);
        let shortcut = self.draft.borrow().edited.choices.show_shortcut(mode);
        if let Some(hint) = self.control(SettingsPage::Keyboard, ControlId::KeyboardShortcutHint) {
            let text = if let Some(shortcut) = shortcut.filter(|shortcut| shortcut.windows()) {
                let keys = shortcut.text(&self.strings);
                // Explorer gives up a key at the next sign-in, unless a
                // shortcut in use took it already.
                let later = shortcut.explorer_key().is_some_and(|key| {
                    !(Mode::ALL.into_iter())
                        .filter_map(|mode| self.main.shortcuts.registered(mode))
                        .any(|registered| registered.explorer_key() == Some(key))
                });
                let warning = match shortcut.windows_action() {
                    Some(action) => self.strings.format(
                        if later {
                            "settings_keyboard.windows_use_later"
                        } else {
                            "settings_keyboard.windows_use"
                        },
                        &[&keys, self.strings.text(action)],
                    ),
                    None => self.strings.format(
                        if later {
                            "settings_keyboard.windows_unknown_later"
                        } else {
                            "settings_keyboard.windows_unknown"
                        },
                        &[&keys],
                    ),
                };
                let detail = match shortcut.explorer_key() {
                    Some(key) => self.strings.format(
                        "settings_keyboard.windows_registry_hint",
                        &[&char::from(key).to_string()],
                    ),
                    None => self
                        .strings
                        .text("settings_keyboard.windows_hook_hint")
                        .to_owned(),
                };
                format!("{warning}\n{detail}")
            } else {
                String::new()
            };
            hint.set_text(&text);
        }
    }

    fn set_shortcut(&self, mode: Mode, shortcut: Option<ShowShortcut>) {
        let mut draft = self.draft.borrow_mut();
        match mode {
            Mode::Search => draft.edited.choices.show_shortcut = shortcut,
            Mode::Commander => draft.edited.choices.commander_shortcut = shortcut,
        }
        drop(draft);
        self.show_shortcut();
    }

    /// Takes the keys pressed in the shortcut box: `Backspace` alone
    /// removes the shortcut, and keys that cannot show Gozler, `Win+L`,
    /// leave it as it is. Keys that the other box holds move here, because
    /// one shortcut cannot show both modes, and a balloon on the other box
    /// says where they went.
    fn keys_captured(&self, mode: Mode, windows: bool, keystroke: Keystroke) {
        if !windows && keystroke == Keystroke::plain(Key::Backspace) {
            self.set_shortcut(mode, None);
        } else if let Some(shortcut) = ShowShortcut::pressed(windows, keystroke) {
            let (other, command) = match mode {
                Mode::Search => (Mode::Commander, "command.show_search"),
                Mode::Commander => (Mode::Search, "command.show_commander"),
            };
            let moved = self.draft.borrow().edited.choices.show_shortcut(other) == Some(shortcut);
            if moved {
                self.set_shortcut(other, None);
            }
            self.set_shortcut(mode, Some(shortcut));
            if moved && let Some(cleared) = self.shortcut_box(other) {
                let text = self.strings.format(
                    "settings_keyboard.shortcut_moved",
                    &[
                        &shortcut.text(&self.strings),
                        &without_access_key(self.strings.text(command)),
                    ],
                );
                self.note.replace(Some((cleared.hwnd(), text)));
            }
        }
    }

    /// Apply is enabled while a value differs from what was applied
    /// (DESIGN.md: Dialogs), a refused number included. OK and Apply show
    /// the administrator shield while a service setting differs, because
    /// saving it asks Windows for permission. Rebuild is enabled while the
    /// service answers.
    fn update_apply(&self, dialog: Hwnd) {
        let (changed, service_changed) = {
            let draft = self.draft.borrow();
            (draft.can_apply(), draft.shielded())
        };
        let slow = self.save_slow();
        if let Some(apply) = dialog::item(dialog, ControlId::SettingsApply.id()) {
            let enabled = changed && !slow;
            if !enabled {
                focus_off(dialog, apply);
            }
            apply.set_enabled(enabled);
        }
        for button in [
            DialogItem::Ok.id(),
            DialogItem::Cancel.id(),
            ControlId::SettingsResetAll.id(),
        ] {
            if let Some(button) = dialog::item(dialog, button) {
                if slow {
                    focus_off(dialog, button);
                }
                button.set_enabled(!slow);
            }
        }
        if self.apply_shield.replace(Some(service_changed)) != Some(service_changed) {
            for (button, key) in [
                (DialogItem::Ok.id(), "button.ok"),
                (ControlId::SettingsApply.id(), "settings.apply"),
            ] {
                if let Some(button) = Button::of_dialog(dialog, button) {
                    button.set_icon(ButtonIcon::of(key, service_changed));
                }
            }
        }
        self.update_rebuild(dialog);
        self.show_status(dialog);
    }

    fn service_runs(&self) -> bool {
        (self.main.settings).service_pages(self.main, &self.strings, |pages| pages.runs())
    }

    fn update_rebuild(&self, dialog: Hwnd) {
        if let Some(rebuild) = self.control(SettingsPage::Index, ControlId::IndexRebuild) {
            let enabled = self.service_runs() && !self.save_slow();
            if !enabled {
                focus_off(dialog, rebuild);
            }
            rebuild.set_enabled(enabled);
        }
    }

    /// How long the save that runs has run. Its status shows from
    /// [`work::BUSY`] and OK, Cancel, Apply, Reset all and Rebuild are
    /// disabled from [`work::SLOW`], so a quick save flashes nothing;
    /// `message` and `rebuild` refuse them meanwhile.
    fn saving_for(&self, now: Instant) -> Option<std::time::Duration> {
        let saving = self.saving.borrow();
        (saving.as_ref()).map(|saving| now.saturating_duration_since(saving.since))
    }

    fn save_slow(&self) -> bool {
        self.saving_for(Instant::now())
            .is_some_and(|ran| ran >= work::SLOW)
    }

    fn show_status(&self, dialog: Hwnd) {
        let Some(status) = self.status.get() else {
            return;
        };
        let now = Instant::now();
        let request = self.request_waiting(now);
        let fixing = self.main.fix_waiting(now);
        let saving_for = self.saving_for(now);
        let (job, observed) = {
            let saving = self.saving.borrow();
            let shown = saving_for.is_some_and(|ran| ran >= work::BUSY);
            match saving.as_ref().filter(|_| shown) {
                Some(Saving { step, .. }) => {
                    let waiting = match step {
                        Awaited::Shortcut { accepted, .. } => {
                            Interest::Awaited.after(now.saturating_duration_since(*accepted))
                        }
                        Awaited::SignIn { id, .. } => self.main.sign_in_waiting(*id, now),
                        Awaited::Service(..) | Awaited::Rebuild => self.main.elevated_waiting(now),
                    };
                    let key = match step {
                        Awaited::Shortcut { .. }
                        | Awaited::SignIn { .. }
                        | Awaited::Service(..) => "settings.saving",
                        Awaited::Rebuild => "settings.rebuilding",
                    };
                    (
                        JobCaption {
                            text: if waiting == Some(Waiting::Slow) {
                                work::waiting(&self.strings, None)
                            } else {
                                self.strings.text(key).to_owned()
                            },
                            progress: JobProgress::Unmeasured,
                            ..JobCaption::default()
                        },
                        true,
                    )
                }
                None => {
                    let mut job = self.main.settings.settings_job(self.main, &self.strings);
                    if self.status_request(now).is_some() {
                        job = JobCaption {
                            text: work::waiting(&self.strings, None),
                            progress: JobProgress::Unmeasured,
                            cancel: true,
                        };
                    }
                    (
                        job,
                        fixing.is_some()
                            || request.is_some()
                            || saving_for.is_some()
                            || self.main.settings.settings_waiting(self.main, now),
                    )
                }
            }
        };
        if observed {
            dialog.set_timer(WAIT_TIMER, WAIT_POLL_MS);
        } else {
            dialog.kill_timer(WAIT_TIMER);
        }
        let changed = self.draft.borrow().can_apply();
        if status.render(
            &[
                (
                    StatusSlot::Left,
                    StatusEntry::Text(captions::settings_status_view(&self.strings, changed)),
                ),
                (
                    StatusSlot::Center,
                    StatusEntry::Work(super::status_bar::WorkId::Waiting, &job),
                ),
            ],
            self.status_layout.get().as_ref(),
        ) && let Some(pages) = dialog::item(dialog, ControlId::SettingsPages.id())
        {
            pages.focus();
        }
    }

    fn request_waiting(&self, now: Instant) -> Option<(Purpose, Waiting)> {
        let purpose = match self.shown.get()? {
            SettingsPage::Search => Purpose::Program,
            SettingsPage::Index => Purpose::IncludeCount,
            _ => return None,
        };
        self.main
            .request_waiting(purpose, now)
            .map(|waiting| (purpose, waiting))
    }

    fn cancel_status(&self, dialog: Hwnd) {
        if self.saving.borrow().is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(purpose) = self.status_request(now) {
            self.main.cancel_settings_request(self.window, purpose);
        } else if self.main.fix_waiting(now).is_some() {
            if self
                .main
                .settings
                .settings_job(self.main, &self.strings)
                .cancel
            {
                self.main.cancel_settings_fix(self.window);
            }
        } else {
            self.main.settings.cancel_settings_waiting(self.main);
        }
        self.show_status(dialog);
    }

    fn status_request(&self, now: Instant) -> Option<Purpose> {
        if self.main.fix_waiting(now).is_some() {
            return None;
        }
        self.request_waiting(now)
            .and_then(|(purpose, waiting)| (waiting == Waiting::Slow).then_some(purpose))
    }

    /// Makes `page`, unless it was made: its controls, their lists and
    /// tooltips, and their values from the draft.
    fn make_page(&self, dialog: Hwnd, page: SettingsPage) {
        if self.page(page).is_some() {
            return;
        }
        let id = page.dialog();
        let Ok(hwnd) = dialog::create_page(dialog, id, &DialogCaptions::new(id, &self.strings))
        else {
            dialog::end(dialog, DialogEnd::Cancel);
            return;
        };
        // After the page list in the Tab order, before OK.
        if let (Some(area), Some(list)) = (
            dialog::item(dialog, ControlId::SettingsPageArea.id()),
            dialog::item(dialog, ControlId::SettingsPages.id()),
        ) {
            hwnd.place_after(list, area.rect_in(dialog));
        }
        // Before the steps below, which find the page's controls through it.
        let _ = self.slot(page).set(Page {
            hwnd,
            tips: OnceCell::new(),
        });
        self.set_title_fonts(dialog, page, hwnd);
        self.show_admin_icon(page);
        self.name_controls(page);
        // The first page is made before the dialog sizes its buttons.
        if let Some(width) = self.button_width.get() {
            dialog::size_page_buttons(hwnd, self, width);
        }
        self.set_up_lists(page);
        self.add_tooltips(page, hwnd);
        if page == SettingsPage::Index
            && let Some(rebuild) = Button::of_dialog(hwnd, ControlId::IndexRebuild.id())
        {
            rebuild.set_icon(Some(ButtonIcon::Shield));
        }
        if page == SettingsPage::SsdWear {
            self.main.settings.read_disks(self.main);
            dialog.set_timer(DISKS_TIMER, work::BUSY.as_millis() as u32);
        }
        self.fill(page);
        let search = dialog::item(dialog, ControlId::SettingsSearch.id())
            .map(Hwnd::text)
            .unwrap_or_default();
        if !search.is_empty() {
            self.highlight_page(page, &search);
        }
    }

    /// Shows the page's heading and its answer in the heading font, and its
    /// groups' titles in semibold, made from the font of `dialog`, which
    /// Windows scales to a new DPI.
    fn set_title_fonts(&self, dialog: Hwnd, page: SettingsPage, hwnd: Hwnd) {
        let Ok(normal) = Font::of(dialog) else {
            return;
        };
        let answers = ANSWERS
            .into_iter()
            .filter(|(each, _)| *each == page)
            .map(|(_, [_, title, _])| title);
        let headings: Vec<ControlId> = answers.chain([heading(page)]).collect();
        for (font, titles) in [
            (normal.heading(), headings.as_slice()),
            (normal.semibold(), SETTINGS_GROUPS),
        ] {
            let Ok(font) = font else {
                continue;
            };
            for title in titles {
                if let Some(title) = dialog::item(hwnd, title.id()) {
                    title.set_font(&font);
                }
            }
            self.fonts.borrow_mut().push(font);
        }
    }

    /// Gives the controls of `page` in [`TITLED`] their name for a screen
    /// reader.
    fn name_controls(&self, page: SettingsPage) {
        for (_, title, controls) in TITLED.into_iter().filter(|(each, ..)| *each == page) {
            let Some(title) = self.control(page, title).map(Hwnd::text) else {
                continue;
            };
            for &control in controls {
                if let Some(control) = self.control(page, control) {
                    let caption = without_access_key(&control.text());
                    let name = if caption.is_empty() {
                        title.trim_end_matches(':').to_owned()
                    } else {
                        format!("{title} {caption}")
                    };
                    set_accessible_name(control, Some(&name));
                }
            }
        }
    }

    /// Gives the lists of `page` their items or columns, and the boxes
    /// their cues.
    fn set_up_lists(&self, page: SettingsPage) {
        let text = |key: &'static str| self.strings.text(key);
        let Some(hwnd) = self.page(page) else {
            return;
        };
        for (on, control, _, cue, _) in PROGRAMS {
            if on == page
                && let Some(edit) = Edit::of_dialog(hwnd, control.id())
            {
                edit.set_cue(text(cue));
            }
        }
        for each in DROP_DOWNS {
            if each.page == page
                && let Some(list) = self.drop_down(page, each.control)
            {
                list.set_items(&(each.names)(&self.strings), 0);
            }
        }
        match page {
            SettingsPage::General | SettingsPage::Search | SettingsPage::Files => {}
            SettingsPage::SsdWear => {
                if let Some(list) = self.disk_list() {
                    list.set_columns(&[
                        (text("settings_ssd_wear.disk_column"), false),
                        (text("settings_ssd_wear.used_column"), true),
                        (text("settings_ssd_wear.written_column"), true),
                        (text("settings_ssd_wear.usual_column"), true),
                    ]);
                }
            }
            SettingsPage::ContextMenu => {
                if let Some(list) = CellList::of_dialog(
                    hwnd,
                    ControlId::ContextMenuItems.id(),
                    [
                        (text("settings_context_menu.item_column"), false, &[]),
                        (
                            text("settings_context_menu.menu_column"),
                            false,
                            VISIBILITY_ICONS,
                        ),
                    ],
                ) {
                    let _ = self.items.set(Table::new(list));
                }
            }
            SettingsPage::Keyboard => {
                for control in [
                    ControlId::KeyboardShortcut,
                    ControlId::KeyboardCommanderShortcut,
                ] {
                    if let Some(edit) = Edit::of_dialog(hwnd, control.id()) {
                        edit.set_cue(text("settings_keyboard.shortcut_hint"));
                    }
                }
                if let Some(list) = self.command_list() {
                    list.set_columns(&[
                        (text("settings_keyboard.command_column"), false),
                        (text("settings_keyboard.keys_column"), false),
                    ]);
                }
            }
            SettingsPage::Index => {
                if let Some(list) = CellList::of_dialog(
                    hwnd,
                    ControlId::IndexFolders.id(),
                    [
                        (text("settings_index.folder_column"), false, &[]),
                        (text("settings_index.state_column"), false, STATE_ICONS),
                        (text("settings_index.entries_column"), true, &[]),
                        (text("settings_index.left_out_column"), false, &[]),
                    ],
                ) {
                    let _ = self.folders.set(Table::new(list));
                }
            }
            SettingsPage::Service => {
                if let Some(list) = CellList::of_dialog(
                    hwnd,
                    ControlId::ServicePrograms.id(),
                    [
                        (text("settings_service.program_column"), false, &[]),
                        (text("settings_service.state_column"), false, STATE_ICONS),
                        (text("settings_service.version_column"), false, &[]),
                        (text("settings_service.modified_column"), false, &[]),
                        (text("settings_service.folder_column"), false, &[]),
                    ],
                ) {
                    let _ = self.programs.set(Table::new(list));
                }
            }
            SettingsPage::Visibility => {
                if let Some(list) = CellList::of_dialog(
                    hwnd,
                    ControlId::VisibilityList.id(),
                    [
                        (text("settings_visibility.account_column"), false, &[]),
                        (
                            text("settings_visibility.condition_column"),
                            false,
                            CONDITION_ICONS,
                        ),
                    ],
                ) {
                    let _ = self.accounts.set(Table::new(list));
                }
            }
        }
    }

    /// Gives the controls of `page`, whose window is `hwnd`, their tooltips.
    /// Clear's says its name, because the button can show only its icon.
    fn add_tooltips(&self, page: SettingsPage, hwnd: Hwnd) {
        let text = |key: &'static str| self.strings.text(key);
        let clear = without_access_key(text("button.clear"));
        let reset = RESTORE
            .into_iter()
            .find(|(restored, _)| *restored == page)
            .map(|(_, reset)| (reset, text("settings.reset_tooltip")));
        let warn_tip = self
            .strings
            .format("settings_ssd_wear.tooltip", &[&EVENT_COPIES.to_string()]);
        // The figures the service compares with: a typical user's day and
        // week, the least bytes of a day that warns, and the days that make
        // a usual day.
        let gb = |bytes: u64| (bytes >> 30).to_string();
        let figures = [
            gb(TYPICAL_DAY),
            gb(week_allowance(1)),
            gb(DAY_FLOOR),
            LEAST_DAYS.to_string(),
        ];
        let figures = figures.each_ref().map(String::as_str);
        let mut wear_tips: Vec<(ControlId, String)> = Vec::new();
        if page == SettingsPage::SsdWear {
            for (_, check, number, key) in WEAR_LINES {
                let tip = self.strings.format(key, &figures);
                wear_tips.push((check, tip.clone()));
                wear_tips.push((number, tip));
            }
            wear_tips.push((ControlId::SsdWearWarn, warn_tip));
            // The first level, in MB of 2^20 bytes, as the window shows sizes.
            let first = (NTFS_MEMORY_LEVELS[0] >> 20).to_string();
            let ntfs_tip = self.strings.format("settings_ssd_wear.ntfs_tip", &[&first]);
            wear_tips.push((ControlId::SsdWearNtfs, ntfs_tip));
        }
        let wear: Vec<(ControlId, &str)> = (wear_tips.iter())
            .map(|(control, tip)| (*control, tip.as_str()))
            .collect();
        let others: &[(ControlId, &str)] = match page {
            SettingsPage::SsdWear => &wear,
            SettingsPage::Search => &[
                (
                    ControlId::SearchOpenFolders,
                    text("settings_search.command_tip"),
                ),
                (
                    ControlId::SearchOpenFiles,
                    text("settings_search.command_tip"),
                ),
                (
                    ControlId::SearchOpenLocation,
                    text("settings_search.location_tip"),
                ),
                (
                    ControlId::SearchTotalCommander,
                    text("settings_search.total_commander_tooltip"),
                ),
            ],
            SettingsPage::Files => &[
                (ControlId::FilesViewer, text("settings_files.viewer_tip")),
                (ControlId::FilesEditor, text("settings_files.editor_tip")),
                (ControlId::FilesCompare, text("settings_files.compare_tip")),
            ],
            SettingsPage::Keyboard => &[
                (ControlId::KeyboardClear, clear.as_str()),
                (ControlId::KeyboardCommanderClear, clear.as_str()),
                (
                    ControlId::KeyboardShortcut,
                    text("settings_keyboard.shortcut_tip"),
                ),
                (
                    ControlId::KeyboardCommanderShortcut,
                    text("settings_keyboard.shortcut_tip"),
                ),
            ],
            // `refresh_service` gives the empty ones their tips.
            SettingsPage::Index => &[
                (ControlId::IndexAnswer, ""),
                (ControlId::IndexAnswerNote, ""),
                (
                    ControlId::IndexRebuild,
                    text("settings_index.rebuild_tooltip"),
                ),
                (ControlId::IndexNames, text("settings_index.names_tip")),
                (
                    ControlId::IndexDatesCreated,
                    text("settings_index.dates_created_tip"),
                ),
            ],
            SettingsPage::Service => &[
                (ControlId::ServiceAnswer, ""),
                (ControlId::ServiceAnswerNote, ""),
                (ControlId::ServiceUseLocal, ""),
                (ControlId::ServiceFix, ""),
            ],
            SettingsPage::Visibility => &[
                (ControlId::VisibilityAnswer, ""),
                (ControlId::VisibilityAnswerNote, ""),
            ],
            _ => &[],
        };
        let tipped: Vec<(Hwnd, &str)> = reset
            .iter()
            .chain(others)
            .filter_map(|&(control, tip)| Some((dialog::item(hwnd, control.id())?, tip)))
            .collect();
        if tipped.is_empty() {
            return;
        }
        let controls: Vec<Hwnd> = tipped.iter().map(|&(control, _)| control).collect();
        let Ok(tips) = Tooltip::create(hwnd, &controls) else {
            return;
        };
        for (control, tip) in tipped {
            tips.set(control, tip);
        }
        tips.wrap();
        if let Some(made) = self.slot(page).get() {
            let _ = made.tips.set(tips);
        }
    }

    /// Shows `page`, or no page, and has the main window follow the service
    /// while a page about it shows (DESIGN.md: Settings dialog).
    fn show_page(&self, dialog: Hwnd, page: Option<SettingsPage>) {
        if let Some(page) = page {
            self.make_page(dialog, page);
        }
        let previous = self.shown.replace(page);
        self.fill_page_list(dialog);
        self.show_status(dialog);
        if previous == page {
            return;
        }
        let follows = page.is_some_and(SettingsPage::shows_service);
        if follows {
            self.refresh_service(dialog);
        }
        for each in SettingsPage::ALL {
            if let Some(hwnd) = self.page(each) {
                hwnd.set_visible(Some(each) == page);
            }
        }
        self.main
            .settings
            .show_settings_page(self.main, self.window, page);
        if follows {
            dialog.set_timer(SERVICE_TIMER, SERVICE_REFRESH_MS);
        } else {
            dialog.kill_timer(SERVICE_TIMER);
        }
    }

    /// Lists the pages that the search keeps, with the shown one selected.
    fn fill_page_list(&self, dialog: Hwnd) {
        let Some(list) = self.page_list(dialog) else {
            return;
        };
        let (items, index) = {
            let listed = self.listed.borrow();
            let shown = self.shown.get();
            // Each page shows its icon, at its place in `SettingsPage::ALL`.
            let items: Vec<(&str, usize)> = listed
                .iter()
                .filter_map(|page| {
                    let icon = SettingsPage::ALL.iter().position(|p| p == page)?;
                    Some((self.strings.text(page.label()), icon))
                })
                .collect();
            (items, listed.iter().position(|page| Some(*page) == shown))
        };
        self.filling(|| list.set_items(&items, index.unwrap_or(0)));
    }

    /// Gives the page list its pages' icons, again when icons are shown or
    /// hidden.
    fn show_page_icons(&self, dialog: Hwnd) {
        if let Some(list) = self.page_list(dialog) {
            list.set_icons(&SettingsPage::ALL.map(SettingsPage::glyph));
        }
    }

    /// Draws every icon of the dialog again, when icons are shown or hidden or
    /// the system colours or the DPI change. The answers' and the fix buttons'
    /// follow the service, so its refresh draws them, with the text of the
    /// same state beside them.
    fn redraw_icons(&self, dialog: Hwnd) {
        self.show_page_icons(dialog);
        if let Some(table) = self.items.get() {
            table.redraw_icons();
        }
        if let Some(table) = self.folders.get() {
            table.redraw_icons();
        }
        if let Some(table) = self.programs.get() {
            table.redraw_icons();
        }
        if let Some(table) = self.accounts.get() {
            table.redraw_icons();
        }
        for page in SettingsPage::ALL {
            self.show_admin_icon(page);
        }
        self.show_button_glyphs(dialog);
        self.refresh_service(dialog);
    }

    /// Keeps the pages that the search box's words find. The shown page
    /// stays while it is one of them; otherwise the first one shows, or
    /// none, with a line that says so.
    fn search_changed(&self, dialog: Hwnd) {
        let search = dialog::item(dialog, ControlId::SettingsSearch.id())
            .map(Hwnd::text)
            .unwrap_or_default();
        let listed = captions::settings_pages_matching(&self.strings, &search);
        let page = self
            .shown
            .get()
            .filter(|shown| listed.contains(shown))
            .or(listed.first().copied());
        self.listed.replace(listed);
        if let Some(clear) = dialog::item(dialog, ControlId::SettingsClearSearch.id()) {
            clear.set_enabled(!search.is_empty());
        }
        if let Some(no_match) = dialog::item(dialog, ControlId::SettingsNoMatch.id()) {
            no_match.set_visible(page.is_none());
        }
        self.show_page(dialog, page);
        self.highlight(&search);
    }

    /// Shows in bold each caption that holds a word of `search`; a page's
    /// heading and its groups' titles keep their own font.
    fn highlight(&self, search: &str) {
        for page in SettingsPage::ALL {
            self.highlight_page(page, search);
        }
    }

    fn highlight_page(&self, page: SettingsPage, search: &str) {
        if self.page(page).is_none() {
            return;
        }
        let Some((normal, bold)) = self.highlight.take() else {
            return;
        };
        for (control, hit) in captions::settings_page_hits(&self.strings, page, search) {
            if control != heading(page)
                && !SETTINGS_GROUPS.contains(&control)
                && let Some(control) = self.control(page, control)
            {
                control.set_font(if hit { &bold } else { &normal });
            }
        }
        self.highlight.replace(Some((normal, bold)));
    }

    /// Shows the Service page's answer, its programs and its failure's fix.
    fn show_service(&self, dialog: Hwnd) {
        let page = SettingsPage::Service;
        let ServiceCaptions {
            answer,
            programs,
            use_local,
            fix,
        } = (self.main.settings).service_pages(self.main, &self.strings, |pages| pages.service());
        if let Some(report) = self.control(page, ControlId::ServiceReport) {
            let runs = self.service_runs();
            if !runs {
                focus_off(dialog, report);
            }
            report.set_enabled(runs);
        }
        if let Some(table) = self.programs.get() {
            self.filling(|| table.update(programs));
        }
        self.show_answer(page, &answer);
        // A button with nothing to offer stays in its place, disabled, with
        // the caption paired with it here (DESIGN.md: The Service page).
        let fixes = [
            (ControlId::ServiceUseLocal, use_local, "fix.use_local"),
            (ControlId::ServiceFix, fix, "fix.start_service"),
        ];
        for (control, fix, idle) in fixes {
            let Some(button) = self
                .page(page)
                .and_then(|page| Button::of_dialog(page, control.id()))
            else {
                continue;
            };
            let hwnd = button.hwnd();
            let (label, icon, enabled, tooltip) = match &fix {
                Some(fix) => (
                    fix.label.as_str(),
                    fix.icon,
                    fix.enabled,
                    fix.tooltip.as_deref().unwrap_or_default(),
                ),
                None => (self.strings.text(idle), None, false, ""),
            };
            if !enabled {
                focus_off(dialog, hwnd);
            }
            hwnd.set_text(label);
            button.set_icon(icon);
            hwnd.set_enabled(enabled);
            if let Some(tips) = self.tips(page) {
                tips.set(hwnd, tooltip);
            }
        }
    }

    /// Opens the service's report, as it was when the button was clicked.
    fn show_report(&self, dialog: Hwnd) {
        let Some(text) = self.main.service_report() else {
            return;
        };
        let report = ServiceReport {
            text,
            main: self.main,
            window: self.window,
        };
        (self.main).open_dialog(dialog, DialogId::ServiceReport, &report);
        // The service may have stopped while the report was open, which
        // disabled Report, and Windows gives the focus back to it.
        if let Some(report) = self.control(SettingsPage::Service, ControlId::ServiceReport)
            && !report.is_enabled()
        {
            focus_off(dialog, report);
        }
    }

    /// Points the balloon `text` at `control` on `page`, which shows, and
    /// focuses it.
    fn refuse(&self, dialog: Hwnd, page: SettingsPage, control: ControlId, text: &str) {
        // The search may have left the page out of the list.
        let listed = self.listed.borrow().contains(&page);
        if !listed && let Some(search) = dialog::item(dialog, ControlId::SettingsSearch.id()) {
            self.filling(|| search.set_text(""));
            self.search_changed(dialog);
        }
        self.show_page(dialog, Some(page));
        if let Some(control) = self.control(page, control) {
            point_at(&self.balloon, control, text);
        }
    }

    /// Says at its box why a Show shortcut was refused.
    fn refuse_shortcut(&self, dialog: Hwnd, error: &ShortcutFailure) {
        self.refuse(
            dialog,
            SettingsPage::Keyboard,
            shortcut_control(error.mode()),
            &error.message(&self.strings, false),
        );
    }

    /// Gives the edited values to the main window, and answers whether they
    /// were applied; a number that its range refuses, or a shortcut that another
    /// program holds, keeps the dialog open (DESIGN.md: Dialogs). Changed
    /// service settings are applied once they are saved, and `after` says
    /// what the dialog does then. `since` is when the save that this one
    /// follows began.
    fn apply(&self, dialog: Hwnd, after: AfterSave, since: Option<Instant>) -> bool {
        if let Err((page, control, message)) = self.read_numbers() {
            self.refuse(dialog, page, control, &message);
            return false;
        }
        // The warnings come only while Gozler runs, so turning one on asks
        // to turn on what keeps Gozler running.
        let asked = {
            let draft = self.draft.borrow();
            let (edited, last) = (&draft.edited, draft.last_applied());
            let (sign_in, keep_running) = (edited.start_at_sign_in, edited.choices.keep_running);
            (edited.choices.turns_on_wear(&last.choices) && !(sign_in && keep_running))
                .then_some((sign_in, keep_running))
        };
        if let Some((sign_in, keep_running)) = asked
            && dialog::ask(
                dialog,
                &captions::keep_running_question(&self.strings, sign_in, keep_running),
            )
        {
            {
                let mut draft = self.draft.borrow_mut();
                draft.edited.start_at_sign_in = true;
                draft.edited.choices.keep_running = true;
            }
            self.fill(SettingsPage::General);
        }
        // The time the person took to answer is not part of the save.
        let since = since.filter(|_| asked.is_none());
        // Read together, and after the question: while it is open, the
        // service's Include settings can arrive in both.
        let (edited, last) = {
            let draft = self.draft.borrow();
            (draft.edited.clone(), draft.last_applied().clone())
        };
        if edited == last {
            return true;
        }
        let registration = match self.main.shortcuts.prepare(
            self.main,
            self.window,
            &edited.choices,
            &last.choices,
        ) {
            Err(error) => {
                self.refuse_shortcut(dialog, &error);
                return false;
            }
            Ok(registration) => registration,
        };
        let applying = Applying {
            edited,
            last,
            after,
        };
        let registration = if let Some(mut prepared) = registration {
            match prepared.poll() {
                None => {
                    let step = Awaited::Shortcut {
                        registration: prepared,
                        applying: Box::new(applying),
                        accepted: Instant::now(),
                    };
                    self.await_step(step, since);
                    self.update_apply(dialog);
                    return false;
                }
                Some(Err(error)) => {
                    self.refuse_shortcut(dialog, &error);
                    return false;
                }
                Some(Ok(())) => {}
            }
            Some(prepared)
        } else {
            None
        };
        self.apply_ready(dialog, applying, registration, since)
    }

    /// Applies the captured values once their shortcuts are registered, and
    /// answers whether nothing waits to be saved; `since` as [`Self::apply`]
    /// takes it.
    fn apply_ready(
        &self,
        dialog: Hwnd,
        applying: Applying,
        registration: Option<PreparedShortcuts>,
        since: Option<Instant>,
    ) -> bool {
        let Applying {
            edited,
            last,
            after,
        } = applying;
        self.main.settings.apply_choices(
            self.main,
            self.window,
            &edited.choices,
            &last.choices,
            registration,
        );
        self.draft
            .borrow_mut()
            .choices_applied(edited.choices.clone());
        let service = edited.service_changes(&last);
        let saving = if edited.start_at_sign_in != last.start_at_sign_in {
            let id = self
                .main
                .settings
                .set_sign_in(self.main, edited.start_at_sign_in);
            let step = Awaited::SignIn {
                id,
                on: edited.start_at_sign_in,
                service,
                after,
            };
            self.await_step(step, since);
            true
        } else {
            self.save_service(service, after, since)
        };
        if Mode::ALL
            .into_iter()
            .any(|mode| edited.choices.show_shortcut(mode) != last.choices.show_shortcut(mode))
        {
            // These rows show what Windows registered.
            self.fill_commands(self.selected_command());
        }
        let icons_changed = edited.choices.show_icons != last.choices.show_icons;
        if icons_changed {
            // The page list's rows, the tables and the buttons follow.
            self.redraw_icons(dialog);
        } else {
            self.refresh_service(dialog);
        }
        self.update_apply(dialog);
        if icons_changed {
            let width = dialog::size_buttons(dialog, self);
            self.buttons_sized(dialog, width);
        }
        !saving
    }

    /// Gives the push buttons of the dialog and its pages their icons, as
    /// they show while icons show or are hidden; `show_service` gives the fix
    /// buttons theirs.
    fn show_button_glyphs(&self, dialog: Hwnd) {
        self.apply_shield.set(None);
        dialog::show_glyphs(
            dialog,
            &DialogCaptions::new(DialogId::Settings, &self.strings),
        );
        for page in SettingsPage::ALL {
            if let Some(hwnd) = self.page(page) {
                dialog::show_glyphs(hwnd, &DialogCaptions::new(page.dialog(), &self.strings));
            }
        }
        if let Some(index) = self.page(SettingsPage::Index)
            && let Some(rebuild) = Button::of_dialog(index, ControlId::IndexRebuild.id())
        {
            rebuild.set_icon(Some(ButtonIcon::Shield));
        }
    }

    /// Writes the program that the person chooses into the program box `edit`
    /// of `page`, as `"<program>" "%1"`, or for the Comparison tool as
    /// `"<program>" "%1" "%2"`.
    fn browse(&self, dialog: Hwnd, page: SettingsPage, edit: ControlId) {
        let title = self.strings.text("settings.browse_title");
        let programs = self.strings.text("settings.programs");
        if let Some(program) = win::shell::pick_program(dialog, title, programs)
            && let Some(control) = self.control(page, edit)
        {
            // EN_CHANGE then puts it in the draft.
            control.set_text(&if edit == ControlId::FilesCompare {
                browse_compare_command(&program)
            } else {
                browse_command(&program)
            });
        }
    }

    /// The Use Total Commander link's answer, which the main window holds.
    /// The balloon says when both boxes already hold the command, because
    /// the link changes nothing then.
    fn total_commander_found(&self, dialog: Hwnd) {
        let Some(found) = self.main.settings.take_total_commander() else {
            return;
        };
        let link = self.control(SettingsPage::Search, ControlId::SearchTotalCommander);
        let note = match found {
            Ok(Some(path)) => {
                let changed = self.draft.borrow_mut().use_total_commander(&path);
                if changed {
                    self.fill(SettingsPage::Search);
                    self.update_apply(dialog);
                    return;
                }
                self.strings
                    .text("settings_search.total_commander_set")
                    .to_owned()
            }
            Ok(None) => self
                .strings
                .text("settings_search.no_total_commander")
                .to_owned(),
            Err(failure) => failure_text(&self.strings, &failure),
        };
        if let Some(link) = link {
            self.balloon.show(link, &note);
        }
    }

    /// Opens the command shortcut dialog for the selected command, to add a
    /// shortcut, or to change the selected one when `edit`.
    fn edit_shortcut(&self, dialog: Hwnd, edit: bool) {
        let Some(command) = self.selected_command() else {
            return;
        };
        let replaced = if edit {
            let Some(key) = self.selected_key() else {
                return;
            };
            Some(key)
        } else {
            None
        };
        let state = CommandShortcut::new(&self.strings, replaced);
        let captions = DialogCaptions::command_shortcut(
            &self.strings,
            &command_place(&self.strings, command),
            edit,
        );
        let ended = dialog::run_modal(dialog, DialogId::CommandShortcut, &captions, &state);
        let Some(keystroke) = state
            .chosen()
            .filter(|_| matches!(ended, Ok(DialogEnd::Ok)))
        else {
            return;
        };
        let added = self
            .draft
            .borrow_mut()
            .edited
            .choices
            .shortcuts
            .add(command, keystroke, replaced);
        if let Ok(moved) = added {
            self.fill_changed(command);
            if let (Some(from), Some(keys)) = (moved, self.key_list()) {
                let text = self.strings.format(
                    "settings_keyboard.shortcut_moved_from",
                    &[
                        &keystroke.text(&self.strings),
                        &command_place(&self.strings, from),
                    ],
                );
                self.note.replace(Some((keys.hwnd(), text)));
            }
            let position = {
                let draft = self.draft.borrow();
                draft
                    .edited
                    .choices
                    .shortcuts
                    .of(command)
                    .iter()
                    .position(|k| *k == keystroke)
            };
            self.fill_keys(position.unwrap_or(0));
        }
    }

    fn remove_shortcut(&self) {
        let (Some(command), Some(key)) = (self.selected_command(), self.selected_key()) else {
            return;
        };
        self.draft
            .borrow_mut()
            .edited
            .choices
            .shortcuts
            .remove(command, key);
        self.fill_changed(command);
    }

    /// Lists the commands after the shortcuts of `command` changed, with it
    /// selected; empties Find when the change took it out of Find's result.
    fn fill_changed(&self, command: CommandId) {
        self.fill_commands(Some(command));
        if self.selected_command() != Some(command)
            && let Some(find) = self.control(SettingsPage::Keyboard, ControlId::KeyboardFilter)
        {
            self.filling(|| find.set_text(""));
            self.fill_commands(Some(command));
        }
    }

    /// A control of a page holds another value.
    fn edited(&self, dialog: Hwnd, id: u16) {
        if is(id, ControlId::SettingsPages) {
            // A list view also tells of the item that lost the selection,
            // while none is selected.
            let selected = self
                .page_list(dialog)
                .and_then(IconList::selected)
                .and_then(|index| self.listed.borrow().get(index).copied());
            if selected.is_some() {
                self.show_page(dialog, selected);
            }
        } else if is(id, ControlId::SettingsSearch) {
            self.search_changed(dialog);
        } else if is(id, ControlId::ContextMenuItems) {
            // A list view also tells of the item that lost the selection.
            let selected = self.items.get().and_then(|items| items.list.selected());
            if let Some(item) = selected {
                self.item.set(item);
                self.fill(SettingsPage::ContextMenu);
            }
        } else if let Some((page, control, _, _, command)) = PROGRAMS
            .into_iter()
            .find(|(_, control, ..)| is(id, *control))
        {
            let text = self
                .control(page, control)
                .map(Hwnd::text)
                .unwrap_or_default();
            *command(&mut self.draft.borrow_mut().edited) = text;
        } else if let Some(each) = DROP_DOWNS.into_iter().find(|each| is(id, each.control)) {
            let selected = self
                .drop_down(each.page, each.control)
                .and_then(DropDownList::selected);
            if let Some(place) = selected {
                let policy = {
                    let mut draft = self.draft.borrow_mut();
                    (each.choose)(&mut draft.edited.choices, place);
                    draft.edited.choices.copy_policy
                };
                if is(id, ControlId::FilesPolicy) {
                    self.show_policy_note(policy);
                }
            }
        } else if SHOW_SHORTCUTS
            .into_iter()
            .any(|(_, control, _)| is(id, control))
        {
            // Undoes a paste from the box's context menu: the keys pressed
            // in it arrive as DialogMessage::KeysCaptured.
            self.show_shortcut();
        } else if is(id, ControlId::KeyboardFilter) {
            self.fill_commands(self.selected_command());
        } else if is(id, ControlId::KeyboardCommands) {
            self.fill_keys(0);
        } else if is(id, ControlId::KeyboardKeys) {
            self.update_key_buttons();
        } else if let Some((line, _, control, _)) =
            WEAR_LINES.into_iter().find(|(_, _, c, _)| is(id, *c))
        {
            let text = self
                .control(SettingsPage::SsdWear, control)
                .map(Hwnd::text)
                .unwrap_or_default();
            // A number out of its range is refused when OK or Apply is
            // pressed.
            self.draft.borrow_mut().type_limit(line, &text);
        } else if is(id, ControlId::VisibilityList) {
            self.update_visibility_buttons();
        } else if is(id, ControlId::IndexNames) {
            let text = self
                .control(SettingsPage::Index, ControlId::IndexNames)
                .map(Hwnd::text)
                .unwrap_or_default();
            if let Some(include) = &mut self.draft.borrow_mut().edited.include {
                include.excluded_names = text;
            }
            self.include_changed(dialog);
        }
    }

    /// A click on a button or a check box of a page; answers whether it was
    /// one of the pages'.
    fn clicked(&self, dialog: Hwnd, id: u16) -> bool {
        if is(id, ControlId::FilesSelectFiles) || is(id, ControlId::FilesSelectFolders) {
            self.draft.borrow_mut().edited.choices.select_folders =
                is(id, ControlId::FilesSelectFolders);
        } else if let Some((page, control, value)) =
            CHECK_BOXES.into_iter().find(|(_, c, _)| is(id, *c))
        {
            let checked = self
                .check_box(page, control)
                .is_some_and(CheckBox::is_checked);
            *value(&mut self.draft.borrow_mut().edited) = checked;
        } else if let Some((line, check, number, _)) =
            WEAR_LINES.into_iter().find(|(_, c, ..)| is(id, *c))
        {
            let page = SettingsPage::SsdWear;
            let checked = self
                .check_box(page, check)
                .is_some_and(CheckBox::is_checked);
            self.draft
                .borrow_mut()
                .edited
                .choices
                .wear_alarm
                .line_mut(line)
                .on = checked;
            if let Some(edit) = self.control(page, number) {
                edit.set_enabled(checked);
            }
        } else if let Some((_, shown)) = VISIBILITY_BUTTONS.into_iter().find(|(c, _)| is(id, *c)) {
            let item = ContextItem::all()[self.item.get()];
            *self
                .draft
                .borrow_mut()
                .edited
                .choices
                .context_menu
                .visibility_mut(item) = shown;
            self.fill(SettingsPage::ContextMenu);
        } else if let Some((page, edit, ..)) = PROGRAMS.into_iter().find(|(_, _, b, ..)| is(id, *b))
        {
            self.browse(dialog, page, edit);
        } else if let Some((control, value)) =
            INCLUDE_CHECK_BOXES.into_iter().find(|(c, _)| is(id, *c))
        {
            let checked = self
                .check_box(SettingsPage::Index, control)
                .is_some_and(CheckBox::is_checked);
            if let Some(include) = &mut self.draft.borrow_mut().edited.include {
                *value(include) = checked;
            }
            self.include_changed(dialog);
        } else if let Some((page, _)) = RESTORE.into_iter().find(|(_, c)| is(id, *c)) {
            self.draft.borrow_mut().edited.restore_defaults(page);
            self.fill(page);
            if page == SettingsPage::Index {
                self.include_changed(dialog);
            }
        } else if is(id, ControlId::IndexModify) {
            self.modify_folders(dialog);
        } else if is(id, ControlId::VisibilityEveryone) {
            let checked = self
                .check_box(SettingsPage::Visibility, ControlId::VisibilityEveryone)
                .is_some_and(CheckBox::is_checked);
            let selected = self.selected_account();
            let selected = match &mut self.draft.borrow_mut().edited.see_every_file {
                // Everyone may sit above the selected row, so the selection
                // follows its account, not its row, or Remove would act on
                // another account.
                Ok(list) => {
                    let line = selected.and_then(|row| list.lines().get(row).cloned());
                    list.set_everyone(checked);
                    line.and_then(|line| list.lines().iter().position(|each| *each == line))
                }
                Err(_) => selected,
            };
            self.fill_visibility(selected);
        } else if is(id, ControlId::VisibilityAdd) {
            self.add_accounts(dialog);
        } else if is(id, ControlId::VisibilityRemove) {
            self.remove_account();
        } else if let Some((mode, _, _)) = SHOW_SHORTCUTS
            .into_iter()
            .find(|(_, _, clear)| is(id, *clear))
        {
            // As Backspace in the box does.
            self.set_shortcut(mode, None);
            if let Some(shortcut_box) = self.shortcut_box(mode) {
                shortcut_box.hwnd().focus();
            }
        } else if is(id, ControlId::KeyboardAdd) {
            self.edit_shortcut(dialog, false);
        } else if is(id, ControlId::KeyboardEdit) {
            self.edit_shortcut(dialog, true);
        } else if is(id, ControlId::KeyboardRemove) {
            self.remove_shortcut();
        } else {
            return false;
        }
        true
    }
}

impl DialogProc for SettingsDialog<'_> {
    fn icons_outdated(&self, dialog: Hwnd) {
        let dpi = dialog.dpi();
        if self.measured.replace(Some(dpi)) != Some(dpi) {
            self.measure_again(dialog);
        }
        self.redraw_icons(dialog);
        self.update_apply(dialog);
    }

    fn closed(&self, dialog: Hwnd) {
        dialog.kill_timer(WAIT_TIMER);
        for (page, _, controls) in TITLED {
            for &control in controls {
                if let Some(control) = self.control(page, control) {
                    set_accessible_name(control, None);
                }
            }
        }
        self.capture.take();
        self.saving.take();
        self.main.settings.settings_closed(dialog);
    }

    fn init(&self, dialog: Hwnd) -> Opened {
        self.measured.set(Some(dialog.dpi()));
        if let Some(list) = self.page_list(dialog) {
            list.set_up();
        }
        self.show_page_icons(dialog);
        self.fill_page_list(dialog);
        self.fit_page_list(dialog);
        // Reset all says which settings it restores, and Clear says its
        // name, because it can show only its icon. Each page has a tooltip
        // of its own, and Windows destroys the tooltips with the dialog.
        let clear = without_access_key(self.strings.text("button.clear"));
        let tipped: Vec<(Hwnd, &str)> = [
            (
                ControlId::SettingsResetAll,
                self.strings.text("settings.reset_all_tooltip"),
            ),
            (ControlId::SettingsClearSearch, clear.as_str()),
        ]
        .into_iter()
        .filter_map(|(control, tip)| Some((dialog::item(dialog, control.id())?, tip)))
        .collect();
        let controls: Vec<Hwnd> = tipped.iter().map(|&(control, _)| control).collect();
        if let Ok(tips) = Tooltip::create(dialog, &controls) {
            for (control, tip) in tipped {
                tips.set(control, tip);
            }
        }
        if let Some(search) = Edit::of_dialog(dialog, ControlId::SettingsSearch.id()) {
            search.set_cue(self.strings.text("settings.search_cue"));
        }
        self.add_status_bar(dialog);
        self.main.settings.settings_opened(self.main, dialog);
        self.show_page(dialog, Some(SettingsPage::General));
        self.make_highlight_fonts(dialog);
        self.update_apply(dialog);
        Opened {
            focus: ControlId::SettingsPages.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        if self.saving.borrow().is_some()
            && let DialogMessage::Command { id } = message
            && [
                DialogItem::Ok.id(),
                DialogItem::Cancel.id(),
                ControlId::SettingsApply.id(),
                ControlId::SettingsResetAll.id(),
            ]
            .contains(&id)
        {
            // Esc and the close button also preserve an accepted write.
            return true;
        }
        let handled = match message {
            DialogMessage::Edited { .. } if self.filling.get() => return true,
            DialogMessage::Edited { id } => {
                self.edited(dialog, id);
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                if self.apply(dialog, AfterSave::Close, None) {
                    dialog::end(dialog, DialogEnd::Ok);
                }
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::SettingsResetAll) => {
                if win::dialog::ask(dialog, &captions::reset_all_question(&self.strings)) {
                    self.resets.set(true);
                    dialog::end(dialog, DialogEnd::Cancel);
                }
                true
            }
            DialogMessage::Command { id } if is(id, ControlId::SettingsApply) => {
                self.apply(dialog, AfterSave::Stay, None);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::StatusCancel) => {
                self.cancel_status(dialog);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::ServiceUseLocal) => {
                self.main.run_shown_fix(self.window, Model::use_local_fix);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::ServiceFix) => {
                self.main.run_shown_fix(self.window, Model::service_fix);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::ServiceReport) => {
                self.show_report(dialog);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::IndexRebuild) => {
                self.rebuild(dialog);
                return true;
            }
            DialogMessage::Command { id } if is(id, ControlId::SettingsClearSearch) => {
                // The box's change shows every page again.
                if let Some(search) = dialog::item(dialog, ControlId::SettingsSearch.id()) {
                    search.set_text("");
                    search.focus();
                }
                return true;
            }
            DialogMessage::Command { id } => self.clicked(dialog, id),
            DialogMessage::Focus { id, focused }
                if SHOW_SHORTCUTS
                    .into_iter()
                    .any(|(_, control, _)| is(id, control)) =>
            {
                self.capture.take();
                if focused {
                    let mode = SHOW_SHORTCUTS
                        .into_iter()
                        .find(|(_, control, _)| is(id, *control))
                        .expect("the focused control is a shortcut box")
                        .0;
                    self.capture.set(
                        shortcut::capture(dialog)
                            .ok()
                            .map(|capture| (mode, capture)),
                    );
                    self.show_shortcut();
                }
                return true;
            }
            DialogMessage::KeysCaptured {
                capture: token,
                windows,
                keystroke,
            } => {
                let capture = self.capture.take();
                let mode = capture
                    .as_ref()
                    .filter(|(_, capture)| capture.accepts(token))
                    .map(|(mode, _)| *mode);
                self.capture.set(capture);
                match (mode, keystroke) {
                    (Some(mode), Some(keystroke)) => self.keys_captured(mode, windows, keystroke),
                    (Some(mode), None) => {
                        if let Some(shortcut_box) = self.shortcut_box(mode) {
                            let text = self.strings.text("settings_keyboard.unsupported");
                            self.note
                                .replace(Some((shortcut_box.hwnd(), text.to_owned())));
                        }
                    }
                    (None, _) => {}
                }
                true
            }
            // A row's folders are the ones Indexed folders lists in full.
            DialogMessage::DoubleClicked { id } if is(id, ControlId::IndexFolders) => {
                let on_row = (self.folders.get())
                    .and_then(|folders| folders.list.selected())
                    .is_some();
                if on_row {
                    self.modify_folders(dialog);
                }
                on_row
            }
            DialogMessage::ColumnClicked { id, column } if is(id, ControlId::KeyboardCommands) => {
                self.sort_commands(column);
                true
            }
            DialogMessage::Timer { id: SERVICE_TIMER } => {
                if self.shown.get() == Some(SettingsPage::Index) {
                    self.main.settings.refresh_volume_labels(self.main);
                }
                self.refresh_service(dialog);
                self.show_status(dialog);
                return true;
            }
            DialogMessage::Timer { id: COUNT_TIMER } => {
                self.count_included(dialog);
                self.show_status(dialog);
                return true;
            }
            // A save that turns slow disables the buttons, which
            // `update_apply` decides; it shows the status too.
            DialogMessage::Timer { id: WAIT_TIMER } => {
                self.update_apply(dialog);
                return true;
            }
            DialogMessage::Timer { id: DISKS_TIMER } => {
                self.show_disks(dialog);
                return true;
            }
            DialogMessage::Reply => {
                self.main.settings.reply_arrived();
                self.total_commander_found(dialog);
                if self.main.settings.take_account_names_changed()
                    && self.page(SettingsPage::Visibility).is_some()
                {
                    self.fill_visibility(self.selected_account());
                }
                self.show_wear_note();
                if self.main.settings.take_disks_changed() {
                    self.show_disks(dialog);
                }
                self.save_answered(dialog);
                // A fix moved on, which the fix button follows.
                self.refresh_service(dialog);
                self.show_status(dialog);
                return true;
            }
            // The steps that waited for the dialog over this one run now.
            DialogMessage::Enabled => {
                self.window.post_deferred();
                return false;
            }
            DialogMessage::LinkActivated { id } if is(id, ControlId::SearchTotalCommander) => {
                self.main.settings.find_total_commander(self.main);
                true
            }
            _ => return false,
        };
        if handled {
            match self.note.take() {
                Some((control, text)) => self.balloon.show(control, &text),
                None => self.balloon.hide(),
            }
            self.update_apply(dialog);
        }
        handled
    }

    fn balloon(&self) -> Option<&Balloon> {
        Some(&self.balloon)
    }

    /// Places the status bar, whose Cancel is as wide as OK and Apply.
    fn buttons_sized(&self, dialog: Hwnd, width: Px) {
        self.button_width.set(Some(width));
        let (Some(status), Some((widths, font_height))) =
            (self.status.get(), self.status_widths.get())
        else {
            return;
        };
        let dpi = dialog.dpi();
        let height = status.fit(StatusLayout::min_height(dpi, font_height));
        let layout = StatusLayout::for_dialog(
            &widths,
            width,
            dpi,
            font_height,
            height,
            dialog.client_size().width,
        );
        self.status_layout.set(Some(layout));
        status.place(&layout);
        self.show_status(dialog);
    }

    /// Every caption the Service page's fix buttons can show, OK and Apply
    /// with the shield, which they show while a service setting differs,
    /// Rebuild with its shield, and every page's push buttons but Clear,
    /// because a page is made when it first shows. Each of them shows an
    /// icon also without the shield while icons show.
    fn later_captions(&self) -> Vec<(String, bool)> {
        let icons = self.draft.borrow().last_applied().choices.show_icons;
        let mut captions: Vec<(String, bool)> = Fix::label_groups()
            .into_iter()
            .flatten()
            .chain([
                ("button.ok", true),
                ("settings.apply", true),
                ("settings_index.rebuild", true),
            ])
            .map(|(key, shielded)| (self.strings.text(key).to_owned(), shielded || icons))
            .collect();
        for page in SettingsPage::ALL {
            // A page's push buttons are its captions with an icon, but for
            // the fix buttons above.
            let page = DialogCaptions::new(page.dialog(), &self.strings);
            for (id, _) in &page.glyphs {
                if self.clear_glyph(*id).is_none()
                    && let Some((_, caption)) = page.items.iter().find(|(item, _)| item == id)
                {
                    captions.push((caption.clone(), icons));
                }
            }
        }
        captions
    }

    fn clear_glyph(&self, id: u16) -> Option<Glyph> {
        (is(id, ControlId::SettingsClearSearch)
            || SHOW_SHORTCUTS
                .into_iter()
                .any(|(_, _, clear)| is(id, clear)))
        .then(|| captions::button_glyph("button.clear"))
        .flatten()
    }

    fn empty_text(&self, id: u16) -> Option<String> {
        if is(id, ControlId::SsdWearDisks) {
            return Some(self.main.settings.disks_empty_text(&self.strings));
        }
        if is(id, ControlId::VisibilityList) {
            return Some(match &self.draft.borrow().edited.see_every_file {
                Ok(_) => self.strings.text("settings_visibility.empty").to_owned(),
                Err(reason) => self
                    .strings
                    .format("settings_visibility.unreadable", &[reason.as_str()]),
            });
        }
        None
    }

    fn info_tip(&self, id: u16, row: usize) -> Option<String> {
        if is(id, ControlId::IndexFolders) {
            self.folders.get()?.tip(row)
        } else if is(id, ControlId::ServicePrograms) {
            self.programs.get()?.tip(row)
        } else if is(id, ControlId::VisibilityList) {
            self.accounts.get()?.tip(row)
        } else {
            None
        }
    }
}

/// The command shortcut dialog: one shortcut of one command, which
/// Settings > Keyboard's Add… and Edit… open (DESIGN.md: The Keyboard page).
struct CommandShortcut<'a> {
    strings: &'a Strings,
    /// The keys the box shows: the shortcut Edit… changes, then the ones
    /// pressed.
    shown: Cell<Option<Keystroke>>,
    balloon: Balloon,
}

impl<'a> CommandShortcut<'a> {
    fn new(strings: &'a Strings, replaced: Option<Keystroke>) -> CommandShortcut<'a> {
        CommandShortcut {
            strings,
            shown: Cell::new(replaced),
            balloon: Balloon::default(),
        }
    }

    /// The shortcut in the box, which OK chose when it closed the dialog.
    fn chosen(&self) -> Option<Keystroke> {
        self.shown.get()
    }

    fn key_box(dialog: Hwnd) -> Option<Edit> {
        Edit::of_dialog(dialog, ControlId::CommandShortcutKey.id())
    }

    fn text(&self) -> String {
        (self.shown.get()).map_or_else(String::new, |keystroke| keystroke.text(self.strings))
    }

    /// Shows the keys pressed; OK stays disabled while there are none.
    fn show(&self, dialog: Hwnd, keystroke: Option<Keystroke>) {
        self.shown.set(keystroke);
        if let Some(key_box) = Self::key_box(dialog) {
            key_box.set_text_caret_at_end(&self.text());
        }
        dialog::set_ok_enabled(dialog, keystroke.is_some());
    }

    /// Takes keys pressed in the box: `Backspace` alone empties it, as in
    /// the page's own boxes.
    fn pressed(&self, dialog: Hwnd, keystroke: Keystroke) {
        let empties = keystroke == Keystroke::plain(Key::Backspace);
        self.show(dialog, (!empties).then_some(keystroke));
        // A key that Commander mode keeps is allowed, and the balloon says so
        // only when the person picks one.
        let kept = !empties && kept_by_commander(keystroke);
        self.say(dialog, kept.then_some("settings_keyboard.commander_keeps"));
    }

    /// Says the text `key` in the balloon at the box, or hides the balloon.
    fn say(&self, dialog: Hwnd, key: Option<&str>) {
        self.say_text(dialog, key.map(|key| self.strings.text(key)));
    }

    /// Says `text` in the balloon at the box, or hides the balloon.
    fn say_text(&self, dialog: Hwnd, text: Option<&str>) {
        let Some(key_box) = Self::key_box(dialog) else {
            return;
        };
        match text {
            Some(text) => point_at(&self.balloon, key_box.hwnd(), text),
            None => self.balloon.hide(),
        }
    }
}

/// Whether `keystroke` works the shortcut dialog instead of going into its
/// box: `Tab` moves the focus, `Esc` cancels and `Enter` alone is OK.
fn works_the_dialog(keystroke: Keystroke) -> bool {
    matches!(keystroke.key, Key::Tab | Key::Escape) || keystroke == Keystroke::plain(Key::Enter)
}

impl DialogProc for CommandShortcut<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        // The keys reach `message` before the box types them or the dialog
        // takes them as access keys.
        win::window::own_keys(dialog, true);
        if let Some(key_box) = Self::key_box(dialog) {
            key_box.set_cue(self.strings.text("settings_keyboard.shortcut_hint"));
        }
        self.show(dialog, self.shown.get());
        Opened {
            focus: ControlId::CommandShortcutKey.id(),
            fonts: Vec::new(),
        }
    }

    fn balloon(&self) -> Option<&Balloon> {
        Some(&self.balloon)
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        let key_box = Self::key_box(dialog);
        match message {
            DialogMessage::Key { target, keystroke }
                if key_box.is_some_and(|key_box| key_box.hwnd() == target)
                    && !works_the_dialog(keystroke) =>
            {
                self.pressed(dialog, keystroke);
                true
            }
            DialogMessage::UnnamedKey { target }
                if key_box.is_some_and(|key_box| key_box.hwnd() == target) =>
            {
                self.say(dialog, Some("settings_keyboard.unsupported"));
                true
            }
            // Text that did not come from a key, such as a paste. The text put
            // back comes here again, and is the box's own.
            DialogMessage::Updating { .. } => {
                let shown = self.text();
                if let Some(key_box) = key_box
                    && key_box.text() != shown
                {
                    key_box.set_text_caret_at_end(&shown);
                    self.say(dialog, Some("settings_keyboard.unsupported"));
                }
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                // OK is disabled while the box is empty.
                if let Some(keystroke) = self.shown.get() {
                    match CommandShortcuts::check(keystroke) {
                        Ok(()) => dialog::end(dialog, DialogEnd::Ok),
                        Err(refusal) => {
                            self.say_text(dialog, Some(&refusal.message(self.strings, keystroke)));
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn closed(&self, dialog: Hwnd) {
        win::window::own_keys(dialog, false);
    }
}
