//! The command table: one row for each command of DESIGN.md's Commands table,
//! and the menu bar built from the rows (DESIGN.md: window rule 9). Every
//! surface reads a command's label, shortcut, enabled state and check mark from
//! here, so the menus, the keys and the controls cannot disagree.

use super::fetch::List;
use super::glyph::Glyph;
use super::ids::ControlId;
use super::model::{Column, Model};
use super::panel::{PanelColumn, Side, View, Way};
use super::query::{SORT_DIRECTIONS, SORT_KEYS, sort_direction_label, sort_key_label};
use super::selection::{Change, Kinds, KindsChoice, Matches, Movement, Rule};
use super::selection::{OPEN_LIMIT, Selection};
use super::settings::{ContextItem, ContextMenu, Mode};
use super::shortcuts::CommandShortcuts;
use super::text::{LANGUAGES, LanguageChoice, Strings, menu_label};
use gozler_core::types::{SortDir, SortKey};
use serde::{Deserialize, Serialize};

/// One command of DESIGN.md's Commands table. Its names are `ui.json`'s,
/// where the person's command shortcuts are saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandId {
    Open,
    OpenFileLocation,
    ShowInCommander,
    Explore,
    Properties,
    ExportResults,
    /// Stops the job that the status bar shows. Its shortcuts were saved as
    /// `cancel_export` while it stopped only an export.
    #[serde(alias = "cancel_export")]
    Cancel,
    Settings,
    Exit,
    Copy,
    CopyAsPath,
    CopyName,
    CopyFolder,
    SelectAll,
    SearchInThisFolder,
    Filters,
    Inspector,
    DarkMode,
    Columns,
    Language,
    Refresh,
    Find,
    Match,
    SortBy,
    ClearFilters,
    SearchSyntax,
    About,
    #[serde(alias = "show_window")]
    ShowSearch,
    ShowCommander,
    CopyToFolder,
    MoveToFolder,
    Delete,
    Cut,
    Paste,
    FileOperations,
    Commander,
    ClearSelection,
    View,
    Edit,
    NewFolder,
    Synchronize,
    SelectFiles,
    UnselectFiles,
    Update,
    /// Compare by content (DESIGN.md: Compare by content).
    Compare,
    MultiRename,
    /// Commander mode's Rename, in the row (DESIGN.md: Rename).
    Rename,
    /// Who uses the selection, and frees it (DESIGN.md: Unlock).
    Unlock,
    Back,
    Forward,
    /// Commander mode's filter of the panel's folder; [`Self::Filters`] is
    /// Search's filter pane.
    FilterFolder,
    /// Shows the chosen folder in a new tab.
    OpenTab,
    NewTab,
    CloseTab,
    // The selection commands of a panel (DESIGN.md: Selecting entries).
    RestoreSelection,
    InvertSelection,
    SelectSameExtension,
    UnselectSameExtension,
    SelectOnlyFiles,
    SelectOnlyFolders,
    SelectFilesAndFolders,
    UnselectOnlyFiles,
    UnselectOnlyFolders,
    SelectByExtension,
    UnselectByExtension,
    SelectAllFiles,
    SelectAllFolders,
    UnselectAllFiles,
    UnselectAllFolders,
    InvertOnlyFiles,
    InvertOnlyFolders,
    InvertFilesAndFolders,
    SelectSameName,
    UnselectSameName,
    SelectSameNameAndExtension,
    UnselectSameNameAndExtension,
    SelectSameFolder,
    UnselectSameFolder,
    SelectAndMoveDown,
    UnselectAndMoveDown,
    ToggleAndMoveDown,
    SaveSelection,
    SaveSelectionToFile,
    LoadSelectionFromFile,
    LoadSelectionFromClipboard,
}

impl CommandId {
    pub(crate) const ALL: [CommandId; 85] = [
        CommandId::Open,
        CommandId::OpenFileLocation,
        CommandId::ShowInCommander,
        CommandId::Explore,
        CommandId::Properties,
        CommandId::ExportResults,
        CommandId::Cancel,
        CommandId::Settings,
        CommandId::Exit,
        CommandId::Copy,
        CommandId::CopyAsPath,
        CommandId::CopyName,
        CommandId::CopyFolder,
        CommandId::SelectAll,
        CommandId::SearchInThisFolder,
        CommandId::Filters,
        CommandId::Inspector,
        CommandId::DarkMode,
        CommandId::Columns,
        CommandId::Language,
        CommandId::Refresh,
        CommandId::Find,
        CommandId::Match,
        CommandId::SortBy,
        CommandId::ClearFilters,
        CommandId::SearchSyntax,
        CommandId::About,
        CommandId::ShowSearch,
        CommandId::ShowCommander,
        CommandId::CopyToFolder,
        CommandId::MoveToFolder,
        CommandId::Delete,
        CommandId::Cut,
        CommandId::Paste,
        CommandId::FileOperations,
        CommandId::Commander,
        CommandId::ClearSelection,
        CommandId::View,
        CommandId::Edit,
        CommandId::NewFolder,
        CommandId::Synchronize,
        CommandId::SelectFiles,
        CommandId::UnselectFiles,
        CommandId::Update,
        CommandId::Compare,
        CommandId::MultiRename,
        CommandId::Rename,
        CommandId::Unlock,
        CommandId::Back,
        CommandId::Forward,
        CommandId::FilterFolder,
        CommandId::OpenTab,
        CommandId::NewTab,
        CommandId::CloseTab,
        CommandId::RestoreSelection,
        CommandId::InvertSelection,
        CommandId::SelectSameExtension,
        CommandId::UnselectSameExtension,
        CommandId::SelectOnlyFiles,
        CommandId::SelectOnlyFolders,
        CommandId::SelectFilesAndFolders,
        CommandId::UnselectOnlyFiles,
        CommandId::UnselectOnlyFolders,
        CommandId::SelectByExtension,
        CommandId::UnselectByExtension,
        CommandId::SelectAllFiles,
        CommandId::SelectAllFolders,
        CommandId::UnselectAllFiles,
        CommandId::UnselectAllFolders,
        CommandId::InvertOnlyFiles,
        CommandId::InvertOnlyFolders,
        CommandId::InvertFilesAndFolders,
        CommandId::SelectSameName,
        CommandId::UnselectSameName,
        CommandId::SelectSameNameAndExtension,
        CommandId::UnselectSameNameAndExtension,
        CommandId::SelectSameFolder,
        CommandId::UnselectSameFolder,
        CommandId::SelectAndMoveDown,
        CommandId::UnselectAndMoveDown,
        CommandId::ToggleAndMoveDown,
        CommandId::SaveSelection,
        CommandId::SaveSelectionToFile,
        CommandId::LoadSelectionFromFile,
        CommandId::LoadSelectionFromClipboard,
    ];

    /// The command's row; a `match`, so every command has one.
    pub(crate) fn row(self) -> Command {
        use CommandId as C;
        use Glyph as G;
        use Modes::Both;
        const SEARCH: Modes = Modes::Only(Mode::Search);
        const COMMANDER: Modes = Modes::Only(Mode::Commander);
        let (label, shortcuts, enabled, checked, glyph, modes): (
            _,
            &'static [Keystroke],
            Enabled,
            Checked,
            Option<Glyph>,
            Modes,
        ) = match self {
            C::Open => ("command.open", &[], open, None, Some(G::OpenFile), Both),
            C::ShowInCommander => (
                "command.show_in_commander",
                &[],
                one_file,
                None,
                Some(G::Folder),
                SEARCH,
            ),
            C::OpenFileLocation => (
                "command.open_file_location",
                const { &[Keystroke::ctrl(Key::Enter)] },
                open,
                None,
                Some(G::FolderOpen),
                SEARCH,
            ),
            C::Explore => (
                "command.explore",
                &[],
                open,
                None,
                Some(G::FileExplorer),
                Both,
            ),
            C::Properties => (
                "command.properties",
                const { &[Keystroke::alt(Key::Enter)] },
                one_file,
                None,
                Some(G::Info),
                Both,
            ),
            C::ExportResults => (
                "command.export_results",
                &[],
                |s| s.model.can_export(),
                None,
                Some(G::Export),
                SEARCH,
            ),
            C::Cancel => (
                "command.cancel",
                &[],
                |s| s.model.can_cancel_job(),
                None,
                None,
                Both,
            ),
            C::Settings => (
                "command.settings",
                const { &[Keystroke::ctrl(Key::Comma)] },
                always,
                None,
                Some(G::Settings),
                Both,
            ),
            C::Exit => (
                "command.exit",
                const { &[Keystroke::ctrl(Key::Letter(b'Q'))] },
                always,
                None,
                Some(G::Cancel),
                Both,
            ),
            C::Copy => (
                "command.copy",
                const { &[Keystroke::ctrl(Key::Letter(b'C'))] },
                copy,
                None,
                Some(G::Copy),
                Both,
            ),
            C::CopyAsPath => (
                "command.copy_as_path",
                &[],
                files,
                None,
                Some(G::Link),
                Both,
            ),
            C::CopyName => ("command.copy_name", &[], files, None, Some(G::Rename), Both),
            C::CopyFolder => (
                "command.copy_folder",
                &[],
                files,
                None,
                Some(G::Folder),
                SEARCH,
            ),
            C::SelectAll => (
                "command.select_all",
                const { &[Keystroke::ctrl(Key::Letter(b'A'))] },
                always,
                None,
                Some(G::SelectAll),
                Both,
            ),
            C::SearchInThisFolder => (
                "command.search_in_this_folder",
                &[],
                one_file,
                None,
                Some(G::Search),
                SEARCH,
            ),
            C::Filters => (
                "command.filters",
                &[],
                always,
                Some(|s| s.model.panes().filters),
                None,
                SEARCH,
            ),
            C::Inspector => (
                "command.inspector",
                &[],
                always,
                Some(|s| s.model.panes().inspector),
                None,
                SEARCH,
            ),
            C::DarkMode => (
                "command.dark_mode",
                &[],
                |s| s.model.system_theme().allows_dark(),
                Some(|s| s.model.is_dark()),
                None,
                Both,
            ),
            C::Columns => ("command.columns", &[], always, None, None, Both),
            C::Language => ("menu.language", &[], always, None, None, Both),
            C::Refresh => (
                "command.refresh",
                const { &[Keystroke::plain(Key::Function(5))] },
                searched,
                None,
                Some(G::Refresh),
                Both,
            ),
            C::Find => (
                "command.find",
                const {
                    &[
                        Keystroke::ctrl(Key::Letter(b'F')),
                        Keystroke::ctrl(Key::Letter(b'E')),
                    ]
                },
                always,
                None,
                Some(G::Search),
                Both,
            ),
            C::Match => ("match.label", &[], always, None, None, SEARCH),
            C::SortBy => ("command.sort_by", &[], always, None, None, Both),
            C::ClearFilters => (
                "command.clear_filters",
                &[],
                |s| s.model.filters().is_set(),
                None,
                None,
                SEARCH,
            ),
            C::SearchSyntax => (
                "command.search_syntax",
                const { &[Keystroke::plain(Key::Function(1))] },
                always,
                None,
                Some(G::Help),
                Both,
            ),
            C::About => ("command.about", &[], always, None, Some(G::Info), Both),
            C::Update => (
                "command.update",
                &[],
                |s| !s.model.fix().running(),
                None,
                Some(G::Refresh),
                Both,
            ),
            C::ShowSearch => (
                "command.show_search",
                &[],
                always,
                None,
                Some(G::BackToWindow),
                Both,
            ),
            C::ShowCommander => (
                "command.show_commander",
                &[],
                always,
                None,
                Some(G::BackToWindow),
                Both,
            ),
            // Delete, Cut and Paste are keys of the list (control_key).
            C::CopyToFolder => (
                "command.copy_to_folder",
                &[],
                transfer,
                None,
                Some(G::CopyTo),
                Both,
            ),
            C::MoveToFolder => (
                "command.move_to_folder",
                &[],
                transfer,
                None,
                Some(G::MoveToFolder),
                Both,
            ),
            C::MultiRename => (
                "command.multi_rename",
                const { &[Keystroke::ctrl(Key::Letter(b'M'))] },
                file_operation,
                None,
                Some(G::Rename),
                Both,
            ),
            C::Rename => (
                "command.rename",
                const { &[Keystroke::plain(Key::Function(2))] },
                rename,
                None,
                Some(G::Rename),
                COMMANDER,
            ),
            C::Unlock => (
                "command.unlock",
                const { &[Keystroke::ctrl_shift(Key::Letter(b'U'))] },
                file_operation,
                None,
                Some(G::Unlock),
                Both,
            ),
            C::Synchronize => (
                "command.synchronize",
                &[],
                operations_available,
                None,
                Some(G::Refresh),
                Both,
            ),
            C::Compare => (
                "command.compare",
                const { &[Keystroke::ctrl_shift(Key::Letter(b'C'))] },
                |s| match s.list {
                    List::Panel(_) => s.model.chosen_count(s.list) > 0,
                    // Search has no other panel, so two selected results are
                    // the two files.
                    List::Search => {
                        (s.model.search_list().selection().files()).is_some_and(|files| {
                            files.len() == 2 && files.iter().all(|file| !file.is_dir)
                        })
                    }
                },
                None,
                None,
                Both,
            ),
            C::Delete => (
                "command.delete",
                &[],
                file_operation,
                None,
                Some(G::Delete),
                Both,
            ),
            C::Cut => ("command.cut", &[], cut, None, Some(G::Cut), Both),
            C::Paste => ("command.paste", &[], paste, None, Some(G::Paste), Both),
            C::FileOperations => (
                "command.file_operations",
                const { &[Keystroke::ctrl(Key::Letter(b'J'))] },
                operations_available,
                None,
                None,
                Both,
            ),
            C::Commander => ("command.commander", &[], always, None, None, Both),
            // `Num +` and `Num -` in a panel's list (control_key).
            C::SelectFiles => (
                "command.select_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectFiles => (
                "command.unselect_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            // `Esc` in a panel's list and `Num -` in Search's (control_key).
            C::ClearSelection => (
                "command.clear_selection",
                &[],
                |s| match s.list {
                    List::Search => !matches!(s.model.search_list().selection(), Selection::None),
                    List::Panel(side) => s.model.panels().panel(side).has_selection(),
                },
                None,
                None,
                Both,
            ),
            // Commander mode keeps `F3` for View when the person's shortcut
            // moves elsewhere (COMMANDER_KEYS).
            C::View => (
                "command.view",
                const { &[Keystroke::plain(Key::Function(3))] },
                |s| s.model.file_to_view(s.list).is_some() || s.model.chosen_count(s.list) > 1,
                None,
                Some(G::View),
                Both,
            ),
            C::Edit => (
                "command.edit",
                &[],
                |s| s.model.file_to_view(s.list).is_some(),
                None,
                Some(G::Edit),
                COMMANDER,
            ),
            C::Back => (
                "command.back",
                &[],
                |s| can_go(s, Way::Back),
                None,
                Some(G::Back),
                COMMANDER,
            ),
            C::Forward => (
                "command.forward",
                &[],
                |s| can_go(s, Way::Forward),
                None,
                Some(G::Forward),
                COMMANDER,
            ),
            C::FilterFolder => (
                "command.filter_folder",
                &[],
                lists_folder,
                None,
                Some(G::Filter),
                COMMANDER,
            ),
            C::OpenTab => ("command.open_tab", &[], one_folder, None, None, COMMANDER),
            C::NewTab => (
                "command.new_tab",
                &[],
                |s| {
                    panel_of(s)
                        .is_some_and(|side| !s.model.panels().panel(side).folder().is_empty())
                },
                None,
                None,
                COMMANDER,
            ),
            C::CloseTab => (
                "command.close_tab",
                &[],
                |s| panel_of(s).is_some_and(|side| s.model.panels().panel(side).has_tabs()),
                None,
                None,
                COMMANDER,
            ),
            C::NewFolder => (
                "command.new_folder",
                &[],
                |s| {
                    operations_available(s)
                        && matches!(s.list, List::Panel(side) if matches!(s.model.panels().panel(side).view(), View::Folder))
                },
                None,
                Some(G::NewFolder),
                COMMANDER,
            ),
            // The keys of these are keys of a panel's list (PANEL_KEYS).
            C::RestoreSelection => (
                "command.restore_selection",
                &[],
                |s| {
                    lists_folder(s)
                        && panel_of(s).is_some_and(|side| s.model.panels().remembers(side))
                },
                None,
                None,
                COMMANDER,
            ),
            C::SaveSelection => (
                "command.save_selection",
                &[],
                |s| lists_folder(s) && chosen(s) > 0,
                None,
                None,
                COMMANDER,
            ),
            // A search panel's selection is saved as full paths.
            C::SaveSelectionToFile => (
                "command.save_selection_to_file",
                &[],
                |s| panel_of(s).is_some() && chosen(s) > 0,
                None,
                None,
                COMMANDER,
            ),
            C::LoadSelectionFromFile => (
                "command.load_selection_from_file",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::LoadSelectionFromClipboard => (
                "command.load_selection_from_clipboard",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::InvertSelection => (
                "command.invert_selection",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectSameExtension => (
                "command.select_same_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectSameExtension => (
                "command.unselect_same_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::SelectOnlyFiles => (
                "command.select_only_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectOnlyFolders => (
                "command.select_only_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectFilesAndFolders => (
                "command.select_files_and_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectOnlyFiles => (
                "command.unselect_only_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectOnlyFolders => (
                "command.unselect_only_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectByExtension => (
                "command.select_by_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectByExtension => (
                "command.unselect_by_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::SelectAllFiles => (
                "command.select_all_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectAllFolders => (
                "command.select_all_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectAllFiles => (
                "command.unselect_all_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectAllFolders => (
                "command.unselect_all_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::InvertOnlyFiles => (
                "command.invert_only_files",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::InvertOnlyFolders => (
                "command.invert_only_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::InvertFilesAndFolders => (
                "command.invert_files_and_folders",
                &[],
                lists_folder,
                None,
                None,
                COMMANDER,
            ),
            C::SelectSameName => (
                "command.select_same_name",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectSameName => (
                "command.unselect_same_name",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::SelectSameNameAndExtension => (
                "command.select_same_name_and_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectSameNameAndExtension => (
                "command.unselect_same_name_and_extension",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::SelectSameFolder => (
                "command.select_same_folder",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::UnselectSameFolder => (
                "command.unselect_same_folder",
                &[],
                focused_entry,
                None,
                None,
                COMMANDER,
            ),
            C::SelectAndMoveDown => (
                "command.select_and_move_down",
                &[],
                |s| panel_of(s).is_some(),
                None,
                None,
                COMMANDER,
            ),
            C::UnselectAndMoveDown => (
                "command.unselect_and_move_down",
                &[],
                |s| panel_of(s).is_some(),
                None,
                None,
                COMMANDER,
            ),
            C::ToggleAndMoveDown => (
                "command.toggle_and_move_down",
                &[],
                |s| panel_of(s).is_some(),
                None,
                None,
                COMMANDER,
            ),
        };
        Command {
            label,
            shortcuts,
            enabled,
            checked,
            glyph,
            modes,
        }
    }

    /// The rule of a panel's selection command, which runs as a mask does
    /// (DESIGN.md: Selecting entries); `None` for every other command. A
    /// command that clears changes folders too, whatever the setting says,
    /// so no folder stays selected for a later Delete.
    pub(crate) fn selection_rule(self) -> Option<Rule> {
        use Change::{Clear, Invert, Replace, Select};
        use CommandId as C;
        use Kinds::{Both, Files, Folders};
        use KindsChoice::{Fixed, Setting};
        use Matches as M;
        let (matches, change, kinds) = match self {
            C::SelectFiles => (M::Mask, Select, Setting),
            C::UnselectFiles => (M::Mask, Clear, Fixed(Both)),
            C::SelectOnlyFiles => (M::Mask, Select, Fixed(Files)),
            C::SelectOnlyFolders => (M::Mask, Select, Fixed(Folders)),
            C::SelectFilesAndFolders => (M::Mask, Select, Fixed(Both)),
            C::UnselectOnlyFiles => (M::Mask, Clear, Fixed(Files)),
            C::UnselectOnlyFolders => (M::Mask, Clear, Fixed(Folders)),
            C::SelectByExtension => (M::MaskOfExtension, Select, Setting),
            C::UnselectByExtension => (M::MaskOfExtension, Clear, Fixed(Both)),
            C::InvertSelection => (M::Every, Invert, Setting),
            C::InvertOnlyFiles => (M::Every, Invert, Fixed(Files)),
            C::InvertOnlyFolders => (M::Every, Invert, Fixed(Folders)),
            C::InvertFilesAndFolders => (M::Every, Invert, Fixed(Both)),
            C::SelectAllFiles => (M::Every, Select, Fixed(Files)),
            C::SelectAllFolders => (M::Every, Select, Fixed(Folders)),
            C::UnselectAllFiles => (M::Every, Clear, Fixed(Files)),
            C::UnselectAllFolders => (M::Every, Clear, Fixed(Folders)),
            C::SelectSameExtension => (M::Extension, Select, Setting),
            C::UnselectSameExtension => (M::Extension, Clear, Fixed(Both)),
            C::SelectSameName => (M::Stem, Select, Setting),
            C::UnselectSameName => (M::Stem, Clear, Fixed(Both)),
            C::SelectSameNameAndExtension => (M::Name, Select, Setting),
            C::UnselectSameNameAndExtension => (M::Name, Clear, Fixed(Both)),
            C::SelectSameFolder => (M::Folder, Select, Setting),
            C::UnselectSameFolder => (M::Folder, Clear, Fixed(Both)),
            C::RestoreSelection => (M::Remembered, Replace, Fixed(Both)),
            _ => return None,
        };
        Some(Rule {
            matches,
            change,
            kinds,
        })
    }
}

type Enabled = fn(&State) -> bool;
type Checked = Option<fn(&State) -> bool>;

/// One row of the command table.
#[derive(Clone, Copy)]
pub(crate) struct Command {
    /// The catalogue key of its menu label, with its access key.
    pub(crate) label: &'static str,
    /// The default shortcuts; the menus show the first.
    pub(crate) shortcuts: &'static [Keystroke],
    pub(crate) enabled: Enabled,
    /// `Some` for a command with a check mark.
    pub(crate) checked: Checked,
    /// The icon before its label in a menu (DESIGN.md: Look). A command
    /// with a check mark has none, because the mark takes the icon's place.
    pub(crate) glyph: Option<Glyph>,
    /// Only a command of the shown mode shows in the menu bar and takes its
    /// shortcuts (DESIGN.md: Keys).
    pub(crate) modes: Modes,
}

/// The modes that have a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modes {
    Both,
    Only(Mode),
}

impl Modes {
    pub(crate) fn contains(self, mode: Mode) -> bool {
        match self {
            Modes::Both => true,
            Modes::Only(only) => only == mode,
        }
    }
}

/// A command's source list and focus remain fixed while native capture or a
/// context menu yields, even if the person activates another panel.
pub(crate) struct State<'a> {
    pub(crate) model: &'a Model,
    pub(crate) operations_ready: bool,
    pub(crate) focus: Focus,
    pub(crate) list: List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Focus {
    SearchBox {
        text_selected: bool,
    },
    List,
    /// The Date modified or Size list, closed, whose `Enter` opens the
    /// custom range's dialog when Custom… is selected (DESIGN.md: Filter pane).
    RangeFilter,
    /// One of the inspector's read-only values, whose text Copy and Select
    /// all act on (DESIGN.md: Inspector pane).
    Value {
        text_selected: bool,
    },
    /// A panel's list (DESIGN.md: Keys).
    Panel,
    /// A panel's path box, whose `Enter`, `Esc` and `Tab` the window
    /// takes.
    PathBox {
        text_selected: bool,
    },
    /// A search panel's search box (DESIGN.md: Search in a panel).
    PanelSearch {
        text_selected: bool,
    },
    /// The box in a panel's row in which Rename edits the name, which takes
    /// every key but `Tab` itself (DESIGN.md: Rename).
    NameBox,
    /// The box of a panel's filter (DESIGN.md: Filter).
    PanelFilter {
        text_selected: bool,
    },
    /// A search panel's Look in list.
    LookIn,
    /// Find on the File operations page.
    PageFind {
        text_selected: bool,
    },
    Other,
}

fn always(_: &State) -> bool {
    true
}

fn panel_of(state: &State) -> Option<Side> {
    match state.list {
        List::Panel(side) => Some(side),
        List::Search => None,
    }
}

/// Select files…, Unselect files… and the other selection commands that
/// look at every entry's name or kind, which only a panel that lists a
/// folder holds (DESIGN.md: Selecting entries).
fn lists_folder(state: &State) -> bool {
    panel_of(state)
        .is_some_and(|side| matches!(state.model.panels().panel(side).view(), View::Folder))
}

/// The commands that select by the focused entry's extension, name or
/// folder, which `..` does not have.
fn focused_entry(state: &State) -> bool {
    lists_folder(state)
        && panel_of(state).is_some_and(|side| state.model.panels().focused_entry(side).is_some())
}

/// Refresh runs the shown search again (DESIGN.md: C17); in Commander mode it
/// reads the active panel's folder again.
fn searched(state: &State) -> bool {
    state.model.mode() == Mode::Commander || state.model.search_list().results().has_searched()
}

/// The selected entries, once the selection is read (DESIGN.md: The selection).
fn files(state: &State) -> bool {
    match state.list {
        List::Search => state.model.search_list().selection().files().is_some(),
        List::Panel(_) => chosen(state) > 0,
    }
}

fn can_go(state: &State, way: Way) -> bool {
    panel_of(state).is_some_and(|side| state.model.panels().panel(side).can_go(way))
}

fn chosen(state: &State) -> usize {
    state.model.chosen_count(state.list)
}

/// Open, Open file location and Explore (DESIGN.md: C1, C2, C26).
fn open(state: &State) -> bool {
    (1..=OPEN_LIMIT).contains(&chosen(state))
}

/// Properties shows one entry, and Search in this folder searches its
/// folder (DESIGN.md: C3, C12).
fn one_file(state: &State) -> bool {
    chosen(state) == 1
}

fn operations_available(state: &State) -> bool {
    state.operations_ready && state.model.offers_file_operations()
}

/// Copy to folder…, Move to folder…, Delete and Cut act on the chosen
/// entries, in the window that owns the file operations
/// (DESIGN.md: Commands, Commands in Commander mode).
fn file_operation(state: &State) -> bool {
    operations_available(state) && chosen(state) > 0
}

/// Copy to folder… and Move to folder…, which in Commander mode also need a
/// folder to go to, so not while both panels search
/// (DESIGN.md: Search in a panel).
fn transfer(state: &State) -> bool {
    let panels = state.model.panels();
    let both_search = Side::BOTH
        .into_iter()
        .all(|side| panels.search(side).is_some());
    file_operation(state) && !(state.model.mode() == Mode::Commander && both_search)
}

/// Rename edits the focused entry's name, whatever is selected
/// (DESIGN.md: Rename).
fn rename(state: &State) -> bool {
    operations_available(state)
        && panel_of(state).is_some_and(|side| state.model.panels().focused(side).is_some())
}

/// Cut acts on the chosen entries while a list has the focus, as Copy
/// does (DESIGN.md: C8); a text box cuts its own text.
fn cut(state: &State) -> bool {
    matches!(state.focus, Focus::List | Focus::Panel) && file_operation(state)
}

/// Paste copies or moves the clipboard's files while a list has the focus:
/// into Search's one selected folder, or into the folder that the panel
/// shows (DESIGN.md: Copy). A text box pastes text itself.
fn paste(state: &State) -> bool {
    match state.focus {
        Focus::List => paste_into(state),
        Focus::Panel => can_paste(state) && lists_folder(state),
        _ => false,
    }
}

/// Paste into the one chosen folder.
fn paste_into(state: &State) -> bool {
    can_paste(state) && one_folder(state)
}

fn one_folder(state: &State) -> bool {
    match state.list {
        List::Search => (state.model.search_list().selection().files())
            .is_some_and(|files| matches!(files, [folder] if folder.is_dir)),
        List::Panel(side) => (state.model.panels().chosen_source(side))
            .and_then(|entries| entries.one())
            .is_some_and(|entry| entry.is_folder),
    }
}

fn can_paste(state: &State) -> bool {
    operations_available(state) && state.model.clipboard_holds_files()
}

/// Copy acts on the focused control (DESIGN.md: C8).
fn copy(state: &State) -> bool {
    match state.focus {
        Focus::SearchBox { text_selected }
        | Focus::Value { text_selected }
        | Focus::PathBox { text_selected }
        | Focus::PanelSearch { text_selected }
        | Focus::PanelFilter { text_selected }
        | Focus::PageFind { text_selected } => text_selected,
        Focus::List | Focus::Panel => files(state),
        Focus::RangeFilter | Focus::NameBox | Focus::LookIn | Focus::Other => false,
    }
}

/// A pressed key combination: a command's shortcut, or a key the focused
/// control gives a meaning (DESIGN.md: window rule 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Keystroke {
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) key: Key,
}

/// A key that a shortcut or a control's key can be. A key that Windows names
/// differently on each keyboard layout, such as `;`, is none of them,
/// because its name would differ between a menu and the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    /// An ASCII capital letter, which is also its virtual-key code.
    Letter(u8),
    /// An ASCII digit, which is also its virtual-key code.
    Digit(u8),
    /// F1 to F24.
    Function(u8),
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Up,
    Right,
    Down,
    Comma,
    Period,
    /// The number pad's `+`, `-`, `/` and `*`, which are other keys than
    /// the main keyboard's, so they never type into quick search.
    NumPlus,
    NumMinus,
    NumSlash,
    NumStar,
    /// The main keyboard's `+` and `-`, which zoom with `Ctrl` as in
    /// Notepad.
    Plus,
    Minus,
}

impl Key {
    /// Every key without a number, for reading a key's name or code back.
    pub(crate) const NAMED: [Key; 23] = [
        Key::Enter,
        Key::Escape,
        Key::Tab,
        Key::Space,
        Key::Backspace,
        Key::Delete,
        Key::Insert,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::Left,
        Key::Up,
        Key::Right,
        Key::Down,
        Key::Comma,
        Key::Period,
        Key::NumPlus,
        Key::NumMinus,
        Key::NumSlash,
        Key::NumStar,
        Key::Plus,
        Key::Minus,
    ];

    /// Its name in `ui.json`, the same in every language, such as "PageUp".
    pub(crate) fn name(self) -> String {
        match self {
            Key::Letter(c) | Key::Digit(c) => char::from(c).to_string(),
            Key::Function(n) => format!("F{n}"),
            Key::Enter => "Enter".into(),
            Key::Escape => "Esc".into(),
            Key::Tab => "Tab".into(),
            Key::Space => "Space".into(),
            Key::Backspace => "Backspace".into(),
            Key::Delete => "Delete".into(),
            Key::Insert => "Insert".into(),
            Key::Home => "Home".into(),
            Key::End => "End".into(),
            Key::PageUp => "PageUp".into(),
            Key::PageDown => "PageDown".into(),
            Key::Left => "Left".into(),
            Key::Up => "Up".into(),
            Key::Right => "Right".into(),
            Key::Down => "Down".into(),
            Key::Comma => ",".into(),
            Key::Period => ".".into(),
            // Without `+`, which `Keystroke::from_name` splits at.
            Key::NumPlus => "NumPlus".into(),
            Key::NumMinus => "NumMinus".into(),
            Key::NumSlash => "NumSlash".into(),
            Key::NumStar => "NumStar".into(),
            Key::Plus => "Plus".into(),
            Key::Minus => "Minus".into(),
        }
    }

    /// The key whose [`Key::name`] is `name`.
    pub(crate) fn from_name(name: &str) -> Option<Key> {
        match name.as_bytes() {
            [c @ b'A'..=b'Z'] => Some(Key::Letter(*c)),
            [c @ b'0'..=b'9'] => Some(Key::Digit(*c)),
            [b'F', number @ ..] if !number.is_empty() => std::str::from_utf8(number)
                .ok()?
                .parse()
                .ok()
                .filter(|n| (1..=24).contains(n))
                .map(Key::Function),
            _ => Key::NAMED.into_iter().find(|key| key.name() == name),
        }
    }

    /// As a menu shows it, in the language of `strings`.
    pub(crate) fn text(self, strings: &Strings) -> String {
        let named = |key: &'static str| strings.text(key).to_owned();
        match self {
            Key::Letter(_)
            | Key::Digit(_)
            | Key::Function(_)
            | Key::Comma
            | Key::Period
            | Key::Plus
            | Key::Minus => self.name(),
            Key::NumPlus => "Num +".to_owned(),
            Key::NumMinus => "Num -".to_owned(),
            Key::NumSlash => "Num /".to_owned(),
            Key::NumStar => "Num *".to_owned(),
            Key::Enter => named("key.enter"),
            Key::Escape => named("key.escape"),
            Key::Tab => named("key.tab"),
            Key::Space => named("key.space"),
            Key::Backspace => named("key.backspace"),
            Key::Delete => named("key.delete"),
            Key::Insert => named("key.insert"),
            Key::Home => named("key.home"),
            Key::End => named("key.end"),
            Key::PageUp => named("key.page_up"),
            Key::PageDown => named("key.page_down"),
            Key::Left => named("key.left"),
            Key::Up => named("key.up"),
            Key::Right => named("key.right"),
            Key::Down => named("key.down"),
        }
    }
}

impl Keystroke {
    pub(crate) const fn plain(key: Key) -> Keystroke {
        Keystroke {
            ctrl: false,
            alt: false,
            shift: false,
            key,
        }
    }

    pub(crate) const fn ctrl(key: Key) -> Keystroke {
        Keystroke {
            ctrl: true,
            ..Keystroke::plain(key)
        }
    }

    pub(crate) const fn alt(key: Key) -> Keystroke {
        Keystroke {
            alt: true,
            ..Keystroke::plain(key)
        }
    }

    pub(crate) const fn ctrl_shift(key: Key) -> Keystroke {
        Keystroke {
            ctrl: true,
            shift: true,
            ..Keystroke::plain(key)
        }
    }

    /// As a menu shows it, such as "Ctrl+Shift+C", with the modifier names
    /// of the language, because German Windows writes "Strg".
    pub(crate) fn text(self, strings: &Strings) -> String {
        let mut parts: Vec<String> = self
            .modifiers()
            .into_iter()
            .map(|(_, key)| strings.text(key).to_owned())
            .collect();
        parts.push(self.key.text(strings));
        parts.join("+")
    }

    /// Its name in `ui.json`, such as "Ctrl+Shift+F12", the same in every
    /// language.
    pub(crate) fn name(self) -> String {
        let mut parts: Vec<String> = self
            .modifiers()
            .into_iter()
            .map(|(name, _)| name.to_owned())
            .collect();
        parts.push(self.key.name());
        parts.join("+")
    }

    /// The keystroke whose [`Keystroke::name`] is `name`.
    pub(crate) fn from_name(name: &str) -> Option<Keystroke> {
        // The key comes last; no key's name holds a `+`.
        let (modifiers, key) = name.rsplit_once('+').unwrap_or(("", name));
        let mut keystroke = Keystroke::plain(Key::from_name(key)?);
        for modifier in modifiers.split('+').filter(|m| !m.is_empty()) {
            let held = match modifier {
                "Ctrl" => &mut keystroke.ctrl,
                "Alt" => &mut keystroke.alt,
                "Shift" => &mut keystroke.shift,
                _ => return None,
            };
            if std::mem::replace(held, true) {
                return None;
            }
        }
        Some(keystroke)
    }

    /// The `ui.json` name and the catalogue key of each modifier it holds,
    /// in the order Windows writes them.
    fn modifiers(self) -> Vec<(&'static str, &'static str)> {
        [
            (self.ctrl, "Ctrl", "key.ctrl"),
            (self.alt, "Alt", "key.alt"),
            (self.shift, "Shift", "key.shift"),
        ]
        .into_iter()
        .filter_map(|(held, name, key)| held.then_some((name, key)))
        .collect()
    }
}

/// A control that `Tab` and `Shift+Tab` move the focus between. Every
/// other control has an access key, a menu command or a shortcut, so a
/// person who typed a search reaches the results with one `Tab`
/// (DESIGN.md: Dialogs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabStop {
    SearchBox,
    Results,
}

/// Where `Tab`, or `Shift+Tab` when `backward`, moves the focus from
/// `from`, which is `None` for a control outside the cycle: from there
/// `Tab` goes to the results and `Shift+Tab` to the search box.
pub(crate) fn tab_stop(from: Option<TabStop>, backward: bool) -> TabStop {
    match from {
        Some(TabStop::SearchBox) => TabStop::Results,
        Some(TabStop::Results) => TabStop::SearchBox,
        None if backward => TabStop::SearchBox,
        None => TabStop::Results,
    }
}

/// What a key does in the focused control (DESIGN.md: window rule 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyAction {
    Run(CommandId),
    /// A number pad key that runs one of two selection commands, as
    /// Settings > General > Selection says: `with_folders` while it
    /// includes folders, else `files_only` (DESIGN.md: Selecting entries).
    Choice {
        with_folders: CommandId,
        files_only: CommandId,
    },
    /// `Tab`, or `Shift+Tab` when `backward`, in any control: the focus
    /// moves as [`tab_stop`] says.
    MoveTab {
        backward: bool,
    },
    /// `Esc` in the results list: File > Cancel, unless the job is a file
    /// operation, which one stray key must not stop
    /// (DESIGN.md: Keys).
    CancelJob,
    /// `Down` in the search box: the list takes the focus, on the row the
    /// person left there (`ListView::focus_left_row`).
    FocusList,
    /// `Enter` in the search box: the search runs, or the result takes
    /// `Enter` ([`Model::enter_in_search_box`]).
    SearchBoxEnter,
    /// `Enter` in the results list, which runs Open (DESIGN.md: Searching,
    /// "where Open goes").
    ResultEnter,
    /// `Esc` in the search box: the box is emptied.
    ClearSearch,
    /// `Enter` in a closed Date modified or Size list.
    ChooseCustom,
    /// A key of a panel's list or path box (DESIGN.md: Moving around).
    Panel(PanelKey),
    /// A key that moves the focus or selects, the same in Search's list and
    /// a panel's (DESIGN.md: Selecting entries).
    Select(SelectKey),
    /// A key that views the focused file, the same in Search's list and a
    /// panel's (DESIGN.md: The Viewer).
    View(ViewKey),
}

/// How `Shift+F3` and `Alt+F3` view the file that View shows alone: a
/// panel's focused file, or Search's one selected file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewKey {
    /// `Shift+F3`: the Viewer shows only that file, also while other files
    /// are selected.
    Focused,
    /// `Alt+F3`: the External viewer of Settings > Context menu opens it,
    /// or Windows' default program when none is set.
    External,
}

impl KeyAction {
    /// The command whose menu item shows this key. `Esc` in a panel's
    /// list clears the selection when no quick search or search panel
    /// takes it first.
    fn command(self) -> Option<CommandId> {
        match self {
            KeyAction::Run(command) => Some(command),
            KeyAction::Panel(PanelKey::Escape) => Some(CommandId::ClearSelection),
            KeyAction::Select(SelectKey::Toggle { down: true }) => {
                Some(CommandId::ToggleAndMoveDown)
            }
            _ => None,
        }
    }
}

/// What a cursor key or a selection key does in a list, as in Total
/// Commander.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectKey {
    /// `Up`, `Down`, `PgUp`, `PgDn`, `Home` and `End` move the focus and
    /// keep the selection. In a panel, `Up` and `Down` go to the previous
    /// or the next match while the quick search box is open.
    Move(Movement),
    /// The same keys with `Shift` mark or unmark the rows the focus passes
    /// ([`passed`](super::selection::passed)).
    Mark(Movement),
    /// Space toggles the focused row and keeps the focus there; `Insert`
    /// toggles it and moves the focus `down`. In a panel, Space types into
    /// the open quick search box.
    Toggle { down: bool },
    /// Edit's Select and move down and Unselect and move down: the focused
    /// row gets that state, also when part of a range is already in it, and
    /// the focus moves down.
    Set { select: bool },
    /// `Num +` in Search's list selects again the rows that Clear
    /// selection cleared, while nothing else changed the selection since.
    Restore,
}

/// What a key does in a panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelKey {
    /// `Enter` in the list: the focused row's folder shows, or its file
    /// opens.
    Enter,
    /// `Backspace`: the parent folder.
    Back,
    /// `Tab`: the other panel becomes active.
    OtherPanel,
    /// `Ctrl+Left`, `Ctrl+Right`: the left or the right panel shows the
    /// focused row's folder ([`Panels::show_in`](super::panel::Panels::show_in)).
    ShowIn(Side),
    /// `Esc` in the list: the quick search box closes, else the selection
    /// is cleared, else the search or the filter closes.
    Escape,
    /// `Enter` in the path box: the panel goes to the typed path.
    PathEnter,
    /// `Esc` in the path box: the folder's path is back and the list has
    /// the focus.
    PathEscape,
    /// `Down` and `Enter` in a search panel's search box or in the filter's
    /// box: the list takes the focus, on the row the person left there, as in Search.
    ToList,
    /// `Esc` in a search panel's search box: the searched folder shows
    /// again.
    LeaveSearch,
    /// `Esc` in the filter's box: every entry shows again.
    CloseFilter,
    /// `Enter` in a search panel's closed Look in list: the search box
    /// takes the focus.
    LookInEnter,
}

/// The meaning `key` has in the focused control, which the window takes
/// before `IsDialogMessageW` turns `Enter` and `Esc` into `IDOK` and
/// `IDCANCEL`, and before the control itself sees the key. The message loop
/// translates a command's shortcut first, so no shortcut reaches this table.
pub(crate) fn control_key(focus: Focus, key: Keystroke) -> Option<KeyAction> {
    if key.key == Key::Tab && !key.ctrl && !key.alt {
        // In a panel, Tab switches panels (DESIGN.md: Keys).
        return Some(match focus {
            Focus::Panel
            | Focus::PathBox { .. }
            | Focus::PanelSearch { .. }
            | Focus::PanelFilter { .. }
            | Focus::NameBox
            | Focus::LookIn => KeyAction::Panel(PanelKey::OtherPanel),
            _ => KeyAction::MoveTab {
                backward: key.shift,
            },
        });
    }
    focus_keys(focus)
        .find(|(stroke, _)| *stroke == key)
        .map(|(_, action)| *action)
}

/// The keys the window takes while `focus` has the focus, besides Tab, in
/// the order [`control_key`] reads them.
fn focus_keys(focus: Focus) -> impl Iterator<Item = &'static (Keystroke, KeyAction)> {
    let table: &'static [(Keystroke, KeyAction)] = match focus {
        Focus::SearchBox { .. } => {
            const {
                &[
                    (Keystroke::plain(Key::Down), KeyAction::FocusList),
                    (Keystroke::plain(Key::Enter), KeyAction::SearchBoxEnter),
                    (Keystroke::plain(Key::Escape), KeyAction::ClearSearch),
                ]
            }
        }
        Focus::List => {
            const {
                &[
                    (Keystroke::plain(Key::Enter), KeyAction::ResultEnter),
                    // Gozler never uses the Recycle Bin, so Shift+Delete,
                    // File Explorer's permanent delete, deletes as Delete
                    // does.
                    (
                        Keystroke::plain(Key::Delete),
                        KeyAction::Run(CommandId::Delete),
                    ),
                    (
                        Keystroke {
                            shift: true,
                            ..Keystroke::plain(Key::Delete)
                        },
                        KeyAction::Run(CommandId::Delete),
                    ),
                    (
                        Keystroke::ctrl(Key::Letter(b'X')),
                        KeyAction::Run(CommandId::Cut),
                    ),
                    (
                        Keystroke::ctrl(Key::Letter(b'V')),
                        KeyAction::Run(CommandId::Paste),
                    ),
                    // Stops the status bar's job, as Esc in the search box
                    // empties the box.
                    (Keystroke::plain(Key::Escape), KeyAction::CancelJob),
                    (
                        Keystroke::plain(Key::NumMinus),
                        KeyAction::Run(CommandId::ClearSelection),
                    ),
                    (
                        Keystroke::plain(Key::NumPlus),
                        KeyAction::Select(SelectKey::Restore),
                    ),
                    (
                        Keystroke {
                            shift: true,
                            ..Keystroke::plain(Key::Function(3))
                        },
                        KeyAction::View(ViewKey::Focused),
                    ),
                    (
                        Keystroke::alt(Key::Function(3)),
                        KeyAction::View(ViewKey::External),
                    ),
                ]
            }
        }
        Focus::RangeFilter => const { &[(Keystroke::plain(Key::Enter), KeyAction::ChooseCustom)] },
        Focus::Panel => PANEL_KEYS,
        Focus::PathBox { .. } => {
            const {
                &[
                    (
                        Keystroke::plain(Key::Enter),
                        KeyAction::Panel(PanelKey::PathEnter),
                    ),
                    (
                        Keystroke::plain(Key::Escape),
                        KeyAction::Panel(PanelKey::PathEscape),
                    ),
                ]
            }
        }
        Focus::PanelSearch { .. } => {
            const {
                &[
                    (
                        Keystroke::plain(Key::Down),
                        KeyAction::Panel(PanelKey::ToList),
                    ),
                    (
                        Keystroke::plain(Key::Enter),
                        KeyAction::Panel(PanelKey::ToList),
                    ),
                    (
                        Keystroke::plain(Key::Escape),
                        KeyAction::Panel(PanelKey::LeaveSearch),
                    ),
                ]
            }
        }
        Focus::PanelFilter { .. } => {
            const {
                &[
                    (
                        Keystroke::plain(Key::Down),
                        KeyAction::Panel(PanelKey::ToList),
                    ),
                    (
                        Keystroke::plain(Key::Enter),
                        KeyAction::Panel(PanelKey::ToList),
                    ),
                    (
                        Keystroke::plain(Key::Escape),
                        KeyAction::Panel(PanelKey::CloseFilter),
                    ),
                ]
            }
        }
        Focus::LookIn => {
            const {
                &[(
                    Keystroke::plain(Key::Enter),
                    KeyAction::Panel(PanelKey::LookInEnter),
                )]
            }
        }
        // The page takes its own keys (`app::file_operations::page`).
        Focus::Value { .. } | Focus::NameBox | Focus::PageFind { .. } | Focus::Other => &[],
    };
    let select: &'static [(Keystroke, KeyAction)] = match focus {
        Focus::List | Focus::Panel => SELECT_KEYS,
        _ => &[],
    };
    table.iter().chain(select)
}

/// The keys of a panel's list besides [`SELECT_KEYS`].
const PANEL_KEYS: &[(Keystroke, KeyAction)] = {
    use KeyAction::Panel as P;
    const fn shift(key: Key) -> Keystroke {
        Keystroke {
            shift: true,
            ..Keystroke::plain(key)
        }
    }
    &[
        (Keystroke::plain(Key::Enter), P(PanelKey::Enter)),
        (
            Keystroke::ctrl(Key::Enter),
            KeyAction::Run(CommandId::OpenTab),
        ),
        (Keystroke::plain(Key::Backspace), P(PanelKey::Back)),
        (Keystroke::ctrl(Key::Left), P(PanelKey::ShowIn(Side::Left))),
        (
            Keystroke::ctrl(Key::Right),
            P(PanelKey::ShowIn(Side::Right)),
        ),
        (Keystroke::plain(Key::Escape), P(PanelKey::Escape)),
        // As in Search's list.
        (
            Keystroke::plain(Key::Delete),
            KeyAction::Run(CommandId::Delete),
        ),
        (shift(Key::Delete), KeyAction::Run(CommandId::Delete)),
        (
            Keystroke::ctrl(Key::Letter(b'X')),
            KeyAction::Run(CommandId::Cut),
        ),
        (
            Keystroke::ctrl(Key::Letter(b'V')),
            KeyAction::Run(CommandId::Paste),
        ),
        // Total Commander's rename in the row, beside File Explorer's `F2`.
        (shift(Key::Function(6)), KeyAction::Run(CommandId::Rename)),
        (
            Keystroke::plain(Key::NumPlus),
            KeyAction::Run(CommandId::SelectFiles),
        ),
        (
            Keystroke::plain(Key::NumMinus),
            KeyAction::Run(CommandId::UnselectFiles),
        ),
        (
            Keystroke::plain(Key::NumStar),
            KeyAction::Run(CommandId::InvertSelection),
        ),
        (
            Keystroke::plain(Key::NumSlash),
            KeyAction::Run(CommandId::RestoreSelection),
        ),
        (
            Keystroke::alt(Key::NumPlus),
            KeyAction::Run(CommandId::SelectSameExtension),
        ),
        (
            Keystroke::alt(Key::NumMinus),
            KeyAction::Run(CommandId::UnselectSameExtension),
        ),
        (
            shift(Key::NumMinus),
            KeyAction::Run(CommandId::UnselectOnlyFiles),
        ),
        (
            Keystroke::ctrl(Key::NumMinus),
            KeyAction::Run(CommandId::ClearSelection),
        ),
        (
            Keystroke::ctrl_shift(Key::NumMinus),
            KeyAction::Run(CommandId::UnselectAllFiles),
        ),
        // With `Shift`, the folder choice opposite to the setting's, as
        // Total Commander's keys do.
        (
            shift(Key::NumPlus),
            KeyAction::Choice {
                with_folders: CommandId::SelectOnlyFiles,
                files_only: CommandId::SelectFilesAndFolders,
            },
        ),
        (
            shift(Key::NumStar),
            KeyAction::Choice {
                with_folders: CommandId::InvertOnlyFiles,
                files_only: CommandId::InvertFilesAndFolders,
            },
        ),
        (
            Keystroke::ctrl(Key::NumPlus),
            KeyAction::Choice {
                with_folders: CommandId::SelectAll,
                files_only: CommandId::SelectAllFiles,
            },
        ),
        (
            Keystroke::ctrl_shift(Key::NumPlus),
            KeyAction::Choice {
                with_folders: CommandId::SelectAllFiles,
                files_only: CommandId::SelectAll,
            },
        ),
        (shift(Key::Function(3)), KeyAction::View(ViewKey::Focused)),
        (
            Keystroke::alt(Key::Function(3)),
            KeyAction::View(ViewKey::External),
        ),
    ]
};

/// The cursor and selection keys of Search's list and of a panel's, one
/// table for both. The arrow keys with `Ctrl` are the list's own.
const SELECT_KEYS: &[(Keystroke, KeyAction)] = {
    use KeyAction::Select as S;
    use SelectKey::{Mark, Move};
    const fn shift(key: Key) -> Keystroke {
        Keystroke {
            shift: true,
            ..Keystroke::plain(key)
        }
    }
    &[
        (Keystroke::plain(Key::Up), S(Move(Movement::Up))),
        (Keystroke::plain(Key::Down), S(Move(Movement::Down))),
        (Keystroke::plain(Key::PageUp), S(Move(Movement::PageUp))),
        (Keystroke::plain(Key::PageDown), S(Move(Movement::PageDown))),
        (Keystroke::plain(Key::Home), S(Move(Movement::Home))),
        (Keystroke::plain(Key::End), S(Move(Movement::End))),
        (shift(Key::Up), S(Mark(Movement::Up))),
        (shift(Key::Down), S(Mark(Movement::Down))),
        (shift(Key::PageUp), S(Mark(Movement::PageUp))),
        (shift(Key::PageDown), S(Mark(Movement::PageDown))),
        (shift(Key::Home), S(Mark(Movement::Home))),
        (shift(Key::End), S(Mark(Movement::End))),
        (
            Keystroke::plain(Key::Space),
            S(SelectKey::Toggle { down: false }),
        ),
        (
            Keystroke::plain(Key::Insert),
            S(SelectKey::Toggle { down: true }),
        ),
    ]
};

/// Commander mode's fixed keys that run no command (DESIGN.md: Keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelAction {
    /// `Ctrl+L`: the active panel's path box, or a search panel's search
    /// box, takes the focus.
    PathBox,
    /// `Alt+Down`: the active panel's list of visited folders.
    Visited,
    /// `Ctrl+D`: the favorites menu of the active panel.
    Favorites,
    /// `Alt+F1`, `Alt+F2`: a panel's drive menu.
    Drives(Side),
    /// `F9`: the menu bar, because `Alt` with a letter is quick search.
    MenuBar,
    /// `Ctrl+Tab`, and `Ctrl+Shift+Tab` when `backward`: the active
    /// panel's next tab.
    NextTab { backward: bool },
}

impl PanelAction {
    const ALL: [PanelAction; 8] = [
        PanelAction::PathBox,
        PanelAction::Visited,
        PanelAction::Favorites,
        PanelAction::Drives(Side::Left),
        PanelAction::Drives(Side::Right),
        PanelAction::MenuBar,
        PanelAction::NextTab { backward: false },
        PanelAction::NextTab { backward: true },
    ];
}

const MODE_KEYS: &[(Keystroke, MenuItem)] = &[
    (
        Keystroke::alt(Key::Function(7)),
        MenuItem::Mode(Mode::Search),
    ),
    (
        Keystroke::alt(Key::Function(12)),
        MenuItem::Mode(Mode::Commander),
    ),
];

pub(crate) fn mode_for_key(key: Keystroke) -> Option<Mode> {
    MODE_KEYS.iter().find_map(|(stroke, item)| match item {
        MenuItem::Mode(mode) if *stroke == key => Some(*mode),
        _ => None,
    })
}

/// Commander mode's fixed keys, which win over the person's shortcuts on the
/// same keys.
const COMMANDER_KEYS: &[(Keystroke, MenuItem)] = &[
    (Keystroke::alt(Key::Left), MenuItem::Run(CommandId::Back)),
    (
        Keystroke::alt(Key::Right),
        MenuItem::Run(CommandId::Forward),
    ),
    (
        Keystroke::alt(Key::Down),
        MenuItem::Panel(PanelAction::Visited),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'D')),
        MenuItem::Panel(PanelAction::Favorites),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'S')),
        MenuItem::Run(CommandId::FilterFolder),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'T')),
        MenuItem::Run(CommandId::NewTab),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'W')),
        MenuItem::Run(CommandId::CloseTab),
    ),
    (
        Keystroke::ctrl(Key::Tab),
        MenuItem::Panel(PanelAction::NextTab { backward: false }),
    ),
    (
        Keystroke::ctrl_shift(Key::Tab),
        MenuItem::Panel(PanelAction::NextTab { backward: true }),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'F')),
        MenuItem::Run(CommandId::Find),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'R')),
        MenuItem::Run(CommandId::Refresh),
    ),
    (
        Keystroke::ctrl(Key::Letter(b'L')),
        MenuItem::Panel(PanelAction::PathBox),
    ),
    (
        Keystroke::alt(Key::Function(1)),
        MenuItem::Panel(PanelAction::Drives(Side::Left)),
    ),
    (
        Keystroke::alt(Key::Function(2)),
        MenuItem::Panel(PanelAction::Drives(Side::Right)),
    ),
    (
        Keystroke::plain(Key::Function(9)),
        MenuItem::Panel(PanelAction::MenuBar),
    ),
    (
        Keystroke::plain(Key::Function(3)),
        MenuItem::Run(CommandId::View),
    ),
    (
        Keystroke::plain(Key::Function(4)),
        MenuItem::Run(CommandId::Edit),
    ),
    (
        Keystroke::plain(Key::Function(5)),
        MenuItem::Run(CommandId::CopyToFolder),
    ),
    (
        Keystroke::plain(Key::Function(6)),
        MenuItem::Run(CommandId::MoveToFolder),
    ),
    (
        Keystroke::plain(Key::Function(7)),
        MenuItem::Run(CommandId::NewFolder),
    ),
    (
        Keystroke::plain(Key::Function(8)),
        MenuItem::Run(CommandId::Delete),
    ),
];

/// The command of the key bar's button at `index` from the left, the one
/// its key runs: `F3` View first, or no command for an unassigned Alt key
/// (DESIGN.md: The key bar).
pub(crate) fn key_bar_item(index: usize, alt: bool) -> Option<MenuItem> {
    let key = Keystroke {
        alt,
        ..Keystroke::plain(Key::Function(3 + u8::try_from(index).ok()?))
    };
    MODE_KEYS
        .iter()
        .chain(COMMANDER_KEYS)
        .find(|(stroke, _)| *stroke == key)
        .map(|(_, item)| *item)
}

/// Whether Commander mode keeps `keystroke` from the person's shortcuts: its
/// fixed keys, `F3` to `F8` among them, which the key bar's commands take;
/// and `Alt` with a character, which is quick search.
pub(crate) fn kept_by_commander(keystroke: Keystroke) -> bool {
    let character = matches!(
        keystroke.key,
        Key::Letter(_) | Key::Digit(_) | Key::Comma | Key::Period
    );
    COMMANDER_KEYS.iter().any(|(fixed, _)| *fixed == keystroke)
        || keystroke.alt && !keystroke.ctrl && character
}

/// One clickable menu item: a command, or one choice of a command that has
/// choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuItem {
    Run(CommandId),
    Mode(Mode),
    Column(Column),
    /// Fits the column, of the header's menu (DESIGN.md: Results list).
    FitColumn(Column),
    /// Fits every shown column, of the header's menu.
    FitColumns,
    /// Switches whether the columns fill by themselves, of the header's
    /// menu.
    AutoFit,
    /// Paste of a panel's folder row, into that folder, where Paste itself
    /// pastes into the folder that the panel shows (DESIGN.md: Copy).
    PasteInto,
    SortKey(SortKey),
    SortDirection(SortDir),
    /// `None` is Windows default, else an index into [`LANGUAGES`].
    Language(Option<usize>),
    /// A fixed key of Commander mode, which no menu shows.
    Panel(PanelAction),
}

/// How a menu item shows that it is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    None,
    Check,
    Radio,
}

impl MenuItem {
    pub(crate) fn writes_selection(self, focus: Focus) -> bool {
        match self {
            Self::Run(command) if command.selection_rule().is_some() => true,
            Self::Run(CommandId::ClearSelection) => true,
            Self::Run(CommandId::SelectAll) => !matches!(
                focus,
                Focus::SearchBox { .. }
                    | Focus::Value { .. }
                    | Focus::PathBox { .. }
                    | Focus::PanelSearch { .. }
                    | Focus::PanelFilter { .. }
                    | Focus::PageFind { .. }
            ),
            _ => false,
        }
    }

    pub(crate) fn reads_selection(self, focus: Focus) -> bool {
        use CommandId as C;
        match self {
            Self::Run(C::Copy | C::Cut)
                if matches!(
                    focus,
                    Focus::SearchBox { .. }
                        | Focus::Value { .. }
                        | Focus::PathBox { .. }
                        | Focus::PanelSearch { .. }
                        | Focus::PanelFilter { .. }
                        | Focus::PageFind { .. }
                ) =>
            {
                false
            }
            Self::PasteInto => true,
            Self::Run(
                C::Open
                | C::ShowInCommander
                | C::OpenFileLocation
                | C::Explore
                | C::Properties
                | C::Copy
                | C::Cut
                | C::CopyAsPath
                | C::CopyName
                | C::CopyFolder
                | C::CopyToFolder
                | C::MoveToFolder
                | C::MultiRename
                | C::Rename
                | C::Unlock
                | C::Delete
                | C::Paste
                | C::SearchInThisFolder
                | C::View
                | C::Edit
                | C::OpenTab
                | C::SaveSelection
                | C::SaveSelectionToFile,
            ) => true,
            _ => false,
        }
    }

    /// The item's `WM_COMMAND` ID. Each kind has its own range, so no two
    /// items share an ID.
    pub(crate) fn id(self) -> u16 {
        let index = |found: Option<usize>| {
            u16::try_from(found.expect("the item is in its table")).expect("a table is short")
        };
        match self {
            MenuItem::Run(command) => {
                0x100 + index(CommandId::ALL.iter().position(|c| *c == command))
            }
            MenuItem::Column(column) => {
                0x200 + index(Column::ALL.iter().position(|c| *c == column))
            }
            MenuItem::SortKey(key) => 0x300 + index(SORT_KEYS.iter().position(|k| *k == key)),
            MenuItem::SortDirection(dir) => {
                0x400 + index(SORT_DIRECTIONS.iter().position(|d| *d == dir))
            }
            MenuItem::Language(None) => 0x500,
            MenuItem::Language(Some(language)) => 0x501 + index(Some(language)),
            MenuItem::FitColumn(column) => {
                0x600 + index(Column::ALL.iter().position(|c| *c == column))
            }
            MenuItem::FitColumns => 0x700,
            MenuItem::AutoFit => 0x701,
            MenuItem::PasteInto => 0x702,
            MenuItem::Mode(mode) => 0x900 + index(Mode::ALL.iter().position(|m| *m == mode)),
            MenuItem::Panel(action) => {
                0x800 + index(PanelAction::ALL.iter().position(|a| *a == action))
            }
        }
    }

    /// The item whose [`id`](Self::id) is `id`.
    pub(crate) fn from_id(id: u16) -> Option<MenuItem> {
        let n = usize::from(id & 0xff);
        match id & 0xff00 {
            0x100 => CommandId::ALL.get(n).copied().map(MenuItem::Run),
            0x200 => Column::ALL.get(n).copied().map(MenuItem::Column),
            0x300 => SORT_KEYS.get(n).copied().map(MenuItem::SortKey),
            0x400 => SORT_DIRECTIONS.get(n).copied().map(MenuItem::SortDirection),
            0x500 if n == 0 => Some(MenuItem::Language(None)),
            0x500 if n <= LANGUAGES.len() => Some(MenuItem::Language(Some(n - 1))),
            0x600 => Column::ALL.get(n).copied().map(MenuItem::FitColumn),
            0x700 if n == 0 => Some(MenuItem::FitColumns),
            0x700 if n == 1 => Some(MenuItem::AutoFit),
            0x700 if n == 2 => Some(MenuItem::PasteInto),
            0x800 => PanelAction::ALL.get(n).copied().map(MenuItem::Panel),
            0x900 => Mode::ALL.get(n).copied().map(MenuItem::Mode),
            BAR_DARK_MODE if n == 0 => Some(MenuItem::Run(CommandId::DarkMode)),
            _ => None,
        }
    }

    /// Its label, with its access key.
    pub(crate) fn label(self, strings: &Strings) -> String {
        let key = match self {
            MenuItem::Run(command) => command.row().label,
            MenuItem::Mode(Mode::Search) => "command.search",
            MenuItem::Mode(Mode::Commander) => "command.commander",
            MenuItem::Column(column) => column.row().menu_label,
            MenuItem::SortKey(key) => sort_key_label(key),
            MenuItem::SortDirection(dir) => sort_direction_label(dir),
            MenuItem::Language(None) => "command.windows_default",
            MenuItem::Language(Some(language)) => return LANGUAGES[language].label(strings),
            MenuItem::FitColumn(column) => {
                return strings.format("column.fit", &[strings.text(column.row().header)]);
            }
            MenuItem::FitColumns => "column.fit_columns",
            MenuItem::AutoFit => "column.auto_fit",
            MenuItem::PasteInto => CommandId::Paste.row().label,
            MenuItem::Panel(_) => return String::new(),
        };
        strings.text(key).to_owned()
    }

    /// The shortcut the menu shows after the label: the first key that
    /// runs it while `mode` shows, from the table its accelerators come
    /// from, or else from the keys of the mode's list, because the menus
    /// teach the keys (DESIGN.md: Menus in Commander mode).
    pub(crate) fn shortcut(self, shortcuts: &CommandShortcuts, mode: Mode) -> Option<Keystroke> {
        accelerators(shortcuts, mode)
            .into_iter()
            .find(|(_, item)| *item == self)
            .map(|(key, _)| key)
            .or_else(|| {
                let MenuItem::Run(command) = self else {
                    return None;
                };
                let list = match mode {
                    Mode::Search => Focus::List,
                    Mode::Commander => Focus::Panel,
                };
                focus_keys(list)
                    .find(|(_, action)| action.command() == Some(command))
                    .map(|(key, _)| *key)
            })
    }

    /// The command whose row decides whether this item is enabled.
    fn command(self) -> CommandId {
        match self {
            MenuItem::Run(command) => command,
            MenuItem::Mode(Mode::Search) => CommandId::ShowSearch,
            MenuItem::Mode(Mode::Commander) => CommandId::Commander,
            MenuItem::Column(_)
            | MenuItem::FitColumn(_)
            | MenuItem::FitColumns
            | MenuItem::AutoFit => CommandId::Columns,
            MenuItem::PasteInto => CommandId::Paste,
            MenuItem::SortKey(_) | MenuItem::SortDirection(_) => CommandId::SortBy,
            MenuItem::Language(_) => CommandId::Language,
            MenuItem::Panel(_) => CommandId::Commander,
        }
    }

    /// Whether the item shows while `mode` shows: in Commander mode, Sort
    /// by Path has no column, and the fits are Search's header menu's,
    /// because a panel's columns always fill its list.
    fn belongs_to(self, mode: Mode) -> bool {
        match self {
            MenuItem::Mode(destination) => destination != mode,
            MenuItem::SortKey(SortKey::Path)
            | MenuItem::FitColumn(_)
            | MenuItem::FitColumns
            | MenuItem::AutoFit => mode == Mode::Search,
            _ => self.command().row().modes.contains(mode),
        }
    }

    /// Whether the File operations page covers what the item acts on. Only the
    /// items named here work while the page shows, so a new command reaches no
    /// hidden list. Cancel stops the job of the status bar, which the page
    /// covers too.
    pub(crate) fn is_covered(self, model: &Model, focus: Focus) -> bool {
        use CommandId as C;
        if !model.page_shown() {
            return false;
        }
        match self {
            MenuItem::Mode(_)
            | MenuItem::Language(_)
            | MenuItem::Panel(PanelAction::MenuBar)
            | MenuItem::Run(
                C::Settings
                | C::Exit
                | C::DarkMode
                | C::Language
                | C::SearchSyntax
                | C::About
                | C::Update
                | C::ShowSearch
                | C::ShowCommander
                | C::Commander
                | C::FileOperations
                | C::Synchronize,
            ) => false,
            MenuItem::Run(C::Copy | C::SelectAll) => !matches!(focus, Focus::PageFind { .. }),
            MenuItem::Run(C::Find) => !model.page_finds(),
            _ => true,
        }
    }

    /// Whether the person can choose the item. In Commander mode, Path is
    /// disabled in a folder panel, which cannot show it.
    pub(crate) fn enabled(self, state: &State) -> bool {
        let model = state.model;
        if self.is_covered(model, state.focus) {
            return false;
        }
        let shown = match self {
            MenuItem::PasteInto => return paste_into(state),
            MenuItem::Column(column) => {
                column.row().can_hide
                    && (model.mode() == Mode::Search || {
                        let panels = model.panels();
                        (panels.panel(panels.active())).can_show(PanelColumn::of(column))
                    })
            }
            _ => true,
        };
        (self.command().row().enabled)(state) && shown
    }

    /// The icon before its label, which only a command without a mark has.
    pub(crate) fn glyph(self) -> Option<Glyph> {
        match self {
            MenuItem::Run(command) => command.row().glyph,
            MenuItem::Mode(Mode::Search) => Some(Glyph::Search),
            MenuItem::Mode(Mode::Commander) => Some(Glyph::TwoPage),
            MenuItem::PasteInto => CommandId::Paste.row().glyph,
            MenuItem::Column(_)
            | MenuItem::FitColumn(_)
            | MenuItem::FitColumns
            | MenuItem::AutoFit
            | MenuItem::SortKey(_)
            | MenuItem::SortDirection(_)
            | MenuItem::Language(_)
            | MenuItem::Panel(_) => None,
        }
    }

    pub(crate) fn mark(self) -> Mark {
        match self {
            MenuItem::Run(command) => match command.row().checked {
                Some(_) => Mark::Check,
                None => Mark::None,
            },
            MenuItem::Column(_) | MenuItem::AutoFit => Mark::Check,
            MenuItem::Mode(_)
            | MenuItem::FitColumn(_)
            | MenuItem::FitColumns
            | MenuItem::PasteInto
            | MenuItem::Panel(_) => Mark::None,
            MenuItem::SortKey(_) | MenuItem::SortDirection(_) | MenuItem::Language(_) => {
                Mark::Radio
            }
        }
    }

    pub(crate) fn checked(self, state: &State) -> bool {
        let model = state.model;
        match self {
            MenuItem::Run(command) => command.row().checked.is_some_and(|checked| checked(state)),
            MenuItem::Mode(_) => false,
            MenuItem::Column(column) => match model.mode() {
                Mode::Search => model.columns.contains(&column),
                Mode::Commander => {
                    let panels = model.panels();
                    (panels.panel(panels.active())).shows(PanelColumn::of(column))
                }
            },
            MenuItem::AutoFit => model.settings.window.auto_fit,
            MenuItem::FitColumn(_)
            | MenuItem::FitColumns
            | MenuItem::PasteInto
            | MenuItem::Panel(_) => false,
            MenuItem::SortKey(key) => model.shown_sort().key == key,
            MenuItem::SortDirection(dir) => model.shown_sort().dir == dir,
            MenuItem::Language(None) => model.settings.choices.language == LanguageChoice::Windows,
            MenuItem::Language(Some(language)) => {
                model.settings.choices.language.shipped() == Some(language)
            }
        }
    }
}

/// An entry of a menu: an item, or a submenu of choices.
pub(crate) enum Entry {
    Item(MenuItem),
    Submenu {
        label: &'static str,
        groups: Vec<Vec<MenuItem>>,
    },
}

impl Entry {
    /// The entry with only the items whose command belongs to `mode`, or
    /// `None` when none does.
    fn of_mode(self, mode: Mode) -> Option<Entry> {
        let belongs = |item: &MenuItem| item.belongs_to(mode);
        match self {
            Entry::Item(item) => belongs(&item).then_some(Entry::Item(item)),
            Entry::Submenu { label, groups } => {
                let groups: Vec<Vec<MenuItem>> = groups
                    .into_iter()
                    .map(|group| group.into_iter().filter(belongs).collect::<Vec<_>>())
                    .filter(|group| !group.is_empty())
                    .collect();
                (!groups.is_empty()).then_some(Entry::Submenu { label, groups })
            }
        }
    }
}

/// A menu of the menu bar; a separator divides its groups.
pub(crate) struct Menu {
    pub(crate) label: &'static str,
    pub(crate) groups: Vec<Vec<Entry>>,
    /// The Language menu sits at the right end of the menu bar.
    pub(crate) aligned_right: bool,
}

/// The menu bar of `mode`, in its order and groups (DESIGN.md: Menus): the
/// entries of the commands that belong to `mode`, without the groups and the
/// menus that are left empty.
pub(crate) fn menu_bar(mode: Mode) -> Vec<Menu> {
    every_menu()
        .into_iter()
        .filter_map(|menu| {
            let groups: Vec<Vec<Entry>> = menu
                .groups
                .into_iter()
                .map(|group| {
                    group
                        .into_iter()
                        .filter_map(|entry| entry.of_mode(mode))
                        .collect::<Vec<_>>()
                })
                .filter(|group| !group.is_empty())
                .collect();
            (!groups.is_empty()).then_some(Menu { groups, ..menu })
        })
        .collect()
}

/// The menus of both modes, each command in its place.
fn every_menu() -> Vec<Menu> {
    use CommandId as C;
    let run = |commands: &[CommandId]| -> Vec<Entry> {
        commands
            .iter()
            .map(|c| Entry::Item(MenuItem::Run(*c)))
            .collect()
    };
    let submenu = |label, groups: &[&[CommandId]]| Entry::Submenu {
        label,
        groups: (groups.iter())
            .map(|group| group.iter().map(|c| MenuItem::Run(*c)).collect())
            .collect(),
    };
    let menu = |label, groups| Menu {
        label,
        groups,
        aligned_right: false,
    };
    vec![
        menu(
            "menu.file",
            vec![
                run(&[
                    C::Open,
                    C::OpenFileLocation,
                    C::ShowInCommander,
                    C::View,
                    C::Edit,
                    C::Properties,
                ]),
                run(&[
                    C::CopyToFolder,
                    C::MoveToFolder,
                    C::Rename,
                    C::MultiRename,
                    C::NewFolder,
                    C::Delete,
                ]),
                run(&[C::Unlock]),
                run(&[C::Synchronize, C::Compare]),
                run(&[C::ExportResults, C::Cancel]),
                run(&[C::Settings]),
                run(&[C::Exit]),
            ],
        ),
        menu(
            "menu.edit",
            vec![
                run(&[
                    C::Cut,
                    C::Copy,
                    C::Paste,
                    C::CopyAsPath,
                    C::CopyName,
                    C::CopyFolder,
                ]),
                run(&[
                    C::SelectAll,
                    C::SelectFiles,
                    C::UnselectFiles,
                    C::InvertSelection,
                    C::SelectSameExtension,
                    C::UnselectSameExtension,
                    C::RestoreSelection,
                    C::SaveSelection,
                    C::ClearSelection,
                ])
                .into_iter()
                .chain([
                    submenu(
                        "menu.files_or_folders",
                        &[
                            &[
                                C::SelectOnlyFiles,
                                C::SelectOnlyFolders,
                                C::SelectFilesAndFolders,
                            ],
                            &[C::UnselectOnlyFiles, C::UnselectOnlyFolders],
                            &[C::SelectAllFiles, C::SelectAllFolders],
                            &[C::UnselectAllFiles, C::UnselectAllFolders],
                            &[
                                C::InvertOnlyFiles,
                                C::InvertOnlyFolders,
                                C::InvertFilesAndFolders,
                            ],
                        ],
                    ),
                    submenu(
                        "menu.focused_entry",
                        &[
                            &[C::SelectByExtension, C::UnselectByExtension],
                            &[
                                C::SelectSameName,
                                C::UnselectSameName,
                                C::SelectSameNameAndExtension,
                                C::UnselectSameNameAndExtension,
                                C::SelectSameFolder,
                                C::UnselectSameFolder,
                            ],
                            &[
                                C::SelectAndMoveDown,
                                C::UnselectAndMoveDown,
                                C::ToggleAndMoveDown,
                            ],
                        ],
                    ),
                    submenu(
                        "menu.selection_list",
                        &[&[
                            C::SaveSelectionToFile,
                            C::LoadSelectionFromFile,
                            C::LoadSelectionFromClipboard,
                        ]],
                    ),
                ])
                .collect(),
                run(&[C::Find]),
            ],
        ),
        menu(
            "menu.view",
            vec![
                Mode::ALL
                    .into_iter()
                    .map(|mode| Entry::Item(MenuItem::Mode(mode)))
                    .collect(),
                run(&[C::Back, C::Forward]),
                run(&[C::FilterFolder]),
                run(&[C::NewTab, C::CloseTab]),
                vec![
                    Entry::Item(MenuItem::Run(C::Filters)),
                    Entry::Item(MenuItem::Run(C::Inspector)),
                    Entry::Submenu {
                        label: C::Columns.row().label,
                        groups: vec![Column::ALL.into_iter().map(MenuItem::Column).collect()],
                    },
                ],
                run(&[C::DarkMode]),
                vec![Entry::Submenu {
                    label: C::SortBy.row().label,
                    groups: vec![
                        SORT_KEYS.into_iter().map(MenuItem::SortKey).collect(),
                        SORT_DIRECTIONS
                            .into_iter()
                            .map(MenuItem::SortDirection)
                            .collect(),
                    ],
                }],
                run(&[C::Refresh]),
                run(&[C::FileOperations]),
            ],
        ),
        menu(
            "menu.help",
            vec![run(&[C::SearchSyntax]), run(&[C::Update, C::About])],
        ),
        Menu {
            label: C::Language.row().label,
            groups: vec![
                vec![Entry::Item(MenuItem::Language(None))],
                (0..LANGUAGES.len())
                    .map(|i| Entry::Item(MenuItem::Language(Some(i))))
                    .collect(),
            ],
            aligned_right: true,
        },
    ]
}

/// A menu as Windows builds it: each item with its ID, its text with the
/// shortcut after a tab, and its mark, and a separator between groups.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MenuNode {
    Item {
        id: u16,
        text: String,
        mark: Mark,
        glyph: Option<Glyph>,
    },
    Separator,
    Submenu {
        text: String,
        children: Vec<MenuNode>,
        aligned_right: bool,
    },
    /// A command that stands at the right end of the menu bar as its icon
    /// alone, which therefore shows also with Show icons off. `name` is
    /// what screen readers say.
    BarIcon {
        id: u16,
        name: String,
        glyph: Glyph,
        enabled: bool,
    },
}

/// The ID of Dark mode's icon in the menu bar, apart from View > Dark
/// mode's, so that setting one item's state never reaches the other.
pub(crate) const BAR_DARK_MODE: u16 = 0xA00;

/// The header's context menu, opened on the header of `column` or on
/// none (DESIGN.md: Results list): Fit column for that column, then Auto
/// fit and Fit columns, then View > Columns' items (C15), as TableView's
/// header menu orders them.
pub(crate) fn header_menu(column: Option<Column>) -> Vec<Vec<MenuItem>> {
    let active: Vec<MenuItem> = column.map(MenuItem::FitColumn).into_iter().collect();
    [
        active,
        vec![MenuItem::AutoFit, MenuItem::FitColumns],
        Column::ALL.into_iter().map(MenuItem::Column).collect(),
    ]
    .into_iter()
    .filter(|group| !group.is_empty())
    .collect()
}

/// A panel's header menu: View > Columns' items, without Search's fits,
/// because a panel's columns always fill its list (DESIGN.md: A panel).
pub(crate) fn panel_header_menu() -> Vec<Vec<MenuItem>> {
    vec![Column::ALL.into_iter().map(MenuItem::Column).collect()]
}

/// A row's context menu (DESIGN.md: Menus). Its first item, Open, is the
/// default, which a double-click and `Enter` also run.
pub(crate) fn row_menu() -> Vec<Vec<MenuItem>> {
    use CommandId as C;
    let run = |commands: &[CommandId]| commands.iter().map(|c| MenuItem::Run(*c)).collect();
    vec![
        run(&[C::Open, C::OpenFileLocation, C::ShowInCommander, C::Explore]),
        run(&[
            C::Cut,
            C::Copy,
            C::Paste,
            C::CopyAsPath,
            C::CopyName,
            C::CopyFolder,
            C::CopyToFolder,
            C::MoveToFolder,
            C::Delete,
        ]),
        run(&[C::Unlock]),
        run(&[C::SearchInThisFolder]),
        run(&[C::Properties]),
    ]
}

/// The row menu with the items that `menu` shows for a row that is a
/// folder when `folder`, with Shift down when `shift`, and without the
/// groups that are left empty (DESIGN.md: The Context menu page). Paste
/// shows only on a folder, which it pastes into.
pub(crate) fn shown_row_menu(menu: ContextMenu, folder: bool, shift: bool) -> Vec<Vec<MenuItem>> {
    row_menu()
        .into_iter()
        .map(|group| {
            group
                .into_iter()
                .filter(|item| match item {
                    MenuItem::Run(CommandId::Paste) => folder,
                    MenuItem::Run(command) => ContextItem::of(*command, folder)
                        .is_none_or(|item| menu.visibility(item).shows(shift)),
                    _ => true,
                })
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty())
        .collect()
}

/// A panel row's context menu (DESIGN.md: Menus in Commander mode). Its first
/// item, Open, is the default, which does what a double-click does on one
/// entry and acts on every chosen entry. Paste shows only on a row that is a
/// `folder`, which it pastes into.
pub(crate) fn panel_row_menu(folder: bool) -> Vec<Vec<MenuItem>> {
    use CommandId as C;
    let run = |commands: &[CommandId]| -> Vec<MenuItem> {
        commands.iter().map(|c| MenuItem::Run(*c)).collect()
    };
    let mut open = run(&[C::Open]);
    open.extend(run(if folder {
        &[C::OpenTab, C::View]
    } else {
        &[C::View, C::Edit]
    }));
    let mut files = run(&[C::Cut, C::Copy, C::CopyAsPath, C::CopyName]);
    files.extend(folder.then_some(MenuItem::PasteInto));
    files.extend(run(&[
        C::CopyToFolder,
        C::MoveToFolder,
        C::Rename,
        C::Delete,
    ]));
    vec![
        open,
        files,
        run(&[C::Unlock]),
        run(&[C::Explore, C::Properties]),
    ]
}

/// The context menu on the empty area of a panel's list.
pub(crate) fn panel_menu() -> Vec<Vec<MenuItem>> {
    vec![
        vec![MenuItem::Run(CommandId::Paste)],
        vec![MenuItem::Run(CommandId::NewFolder)],
        vec![MenuItem::Run(CommandId::Refresh)],
    ]
}

/// A click on the tray icon runs its default command, Show Search.
pub(crate) fn tray_menu() -> Vec<Vec<MenuItem>> {
    vec![
        vec![
            MenuItem::Run(CommandId::ShowSearch),
            MenuItem::Run(CommandId::ShowCommander),
        ],
        vec![MenuItem::Run(CommandId::Exit)],
    ]
}

/// A button that runs a command: a text button, or an icon-only one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CommandButton {
    pub(crate) control: ControlId,
    pub(crate) command: CommandId,
    /// The key of a text button's caption, of one or two words whose access
    /// key the main window's other controls leave free; `None` for an icon.
    pub(crate) caption: Option<&'static str>,
    /// The key of its tooltip, where the caption alone cannot say what it
    /// does; an icon without one has its command's name.
    pub(crate) tip: Option<&'static str>,
}

/// The inspector's buttons from the left, at the right end of the last
/// field row, with Open, the one used most, at the right edge (DESIGN.md:
/// Inspector pane).
pub(crate) const INSPECTOR_BUTTONS: [CommandButton; 3] = [
    CommandButton {
        control: ControlId::InspectorExplore,
        command: CommandId::Explore,
        caption: Some("inspector.explore"),
        tip: Some("inspector.explore_tooltip"),
    },
    CommandButton {
        control: ControlId::InspectorOpenFileLocation,
        command: CommandId::OpenFileLocation,
        caption: Some("inspector.open_file_location"),
        tip: Some("inspector.open_file_location_tooltip"),
    },
    CommandButton {
        control: ControlId::InspectorOpen,
        command: CommandId::Open,
        caption: Some("inspector.open"),
        tip: None,
    },
];

/// The inspector's Copy path, at the right end of the field row above the
/// buttons, because the full path has no line of its own.
pub(crate) const INSPECTOR_COPY_PATH: CommandButton = CommandButton {
    control: ControlId::InspectorCopyAsPath,
    command: CommandId::CopyAsPath,
    caption: Some("inspector.copy_as_path"),
    tip: None,
};

/// The copy icon after one entry's name.
pub(crate) const INSPECTOR_COPY_NAME: CommandButton = CommandButton {
    control: ControlId::InspectorCopyName,
    command: CommandId::CopyName,
    caption: None,
    tip: None,
};

/// The copy icon after one entry's folder.
pub(crate) const INSPECTOR_COPY_FOLDER: CommandButton = CommandButton {
    control: ControlId::InspectorCopyFolder,
    command: CommandId::CopyFolder,
    caption: None,
    tip: None,
};

/// Hide inspector, the icon at the right end of the inspector's heading row.
pub(crate) const HIDE_DETAILS: CommandButton = CommandButton {
    control: ControlId::InspectorHide,
    command: CommandId::Inspector,
    caption: None,
    tip: Some("inspector.hide"),
};

/// Show inspector, the icon at the right end of the status bar while the
/// inspector is hidden, where the inspector comes up from.
pub(crate) const SHOW_DETAILS: CommandButton = CommandButton {
    control: ControlId::StatusShowDetails,
    command: CommandId::Inspector,
    caption: None,
    tip: Some("inspector.show"),
};

/// `groups` as a context menu in the language of `strings`. A context menu
/// shows no shortcuts, as File Explorer's does (DESIGN.md: Menus).
pub(crate) fn render_popup(groups: &[Vec<MenuItem>], strings: &Strings) -> Vec<MenuNode> {
    separated(groups, |item| MenuNode::Item {
        id: item.id(),
        text: item.label(strings),
        mark: item.mark(),
        glyph: item.glyph(),
    })
}

/// A menu bar item, with the first key that runs it in `mode` after its
/// label.
pub(crate) fn node(
    item: &MenuItem,
    strings: &Strings,
    shortcuts: &CommandShortcuts,
    mode: Mode,
) -> MenuNode {
    MenuNode::Item {
        id: item.id(),
        text: menu_label(
            &item.label(strings),
            item.shortcut(shortcuts, mode).map(|s| s.text(strings)),
        ),
        mark: item.mark(),
        glyph: item.glyph(),
    }
}

/// The menu bar `menus` of `mode` in the language of `strings`, with the
/// shortcuts of `shortcuts`.
pub(crate) fn render(
    menus: &[Menu],
    strings: &Strings,
    shortcuts: &CommandShortcuts,
    mode: Mode,
) -> Vec<MenuNode> {
    let item = |item: &MenuItem| node(item, strings, shortcuts, mode);
    menus
        .iter()
        .map(|menu| MenuNode::Submenu {
            text: strings.text(menu.label).to_owned(),
            children: separated(&menu.groups, |entry| match entry {
                Entry::Item(i) => item(i),
                Entry::Submenu { label, groups } => MenuNode::Submenu {
                    text: strings.text(label).to_owned(),
                    children: separated(groups, item),
                    aligned_right: false,
                },
            }),
            aligned_right: menu.aligned_right,
        })
        .collect()
}

fn separated<T>(groups: &[Vec<T>], node: impl Fn(&T) -> MenuNode) -> Vec<MenuNode> {
    let mut nodes = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        if i > 0 {
            nodes.push(MenuNode::Separator);
        }
        nodes.extend(group.iter().map(&node));
    }
    nodes
}

/// Every item of `menus`, submenus included, for setting their states.
pub(crate) fn items(menus: &[Menu]) -> Vec<MenuItem> {
    menus
        .iter()
        .flat_map(|menu| menu.groups.iter().flatten())
        .flat_map(|entry| match entry {
            Entry::Item(item) => vec![*item],
            Entry::Submenu { groups, .. } => groups.iter().flatten().copied().collect(),
        })
        .collect()
}

/// The accelerator table of `mode`: the mode keys, Commander mode's fixed
/// keys, then every command shortcut of `shortcuts` whose command belongs to
/// `mode` and whose key the mode leaves free, with the item it runs.
pub(crate) fn accelerators(shortcuts: &CommandShortcuts, mode: Mode) -> Vec<(Keystroke, MenuItem)> {
    let fixed = match mode {
        Mode::Search => &[],
        Mode::Commander => COMMANDER_KEYS,
    };
    let free = |key: &Keystroke| {
        mode_for_key(*key).is_none() && (mode == Mode::Search || !kept_by_commander(*key))
    };
    let shortcuts = CommandId::ALL
        .iter()
        .filter(|c| c.row().modes.contains(mode))
        .flat_map(|c| {
            shortcuts
                .of(*c)
                .iter()
                .filter(|key| free(key))
                .map(|s| (*s, MenuItem::Run(*c)))
        });
    MODE_KEYS
        .iter()
        .chain(fixed)
        .copied()
        .chain(shortcuts)
        .collect()
}

#[cfg(test)]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "a selection is a list of row ranges"
)]
mod tests {
    use super::*;
    use crate::core::fetch::List;
    use crate::core::model::tests::{rows, search, showing};
    use crate::core::model::{Effect, ExportFormat};
    use crate::core::results::{Fix, ListButton};
    use crate::core::text::{Strings, access_key};
    use std::collections::HashSet;

    /// `WM_COMMAND` carries only the ID, so two items with one ID, or an ID
    /// that decodes to another item, would run the wrong command.
    #[test]
    fn every_menu_item_id_names_its_item() {
        let mut seen = std::collections::HashMap::new();
        let all: Vec<MenuItem> = Mode::ALL
            .into_iter()
            .flat_map(|mode| {
                items(&menu_bar(mode)).into_iter().chain(
                    accelerators(&CommandShortcuts::default(), mode)
                        .into_iter()
                        .map(|(_, item)| item),
                )
            })
            .chain(CommandId::ALL.into_iter().map(MenuItem::Run))
            .collect();
        for item in all {
            assert_eq!(MenuItem::from_id(item.id()), Some(item));
            let earlier = seen.insert(item.id(), item);
            assert!(
                earlier.is_none_or(|earlier| earlier == item),
                "{item:?} has the ID of {earlier:?}"
            );
        }
    }

    /// The accelerator table runs the first command that has a key, so a
    /// second command with the same key would never run from it.
    #[test]
    fn no_two_commands_share_a_shortcut() {
        for mode in Mode::ALL {
            let mut seen = HashSet::new();
            for (shortcut, item) in accelerators(&CommandShortcuts::default(), mode) {
                assert!(
                    seen.insert((shortcut.ctrl, shortcut.alt, shortcut.shift, shortcut.key)),
                    "{item:?} repeats {shortcut:?} in {mode:?}"
                );
            }
        }
    }

    /// Commander mode hides Search's list, so a Search command that ran there,
    /// such as `F5` Refresh or `Ctrl+A` Select all, would act on results the
    /// person cannot see; `F5` there is Copy to folder… (DESIGN.md: Keys).
    #[test]
    fn each_mode_takes_only_its_own_commands_and_keys() {
        let shortcuts = CommandShortcuts::default();
        let takes = |mode, key| {
            accelerators(&shortcuts, mode)
                .into_iter()
                .find(|(stroke, _)| *stroke == key)
                .map(|(_, item)| item)
        };
        let refresh = Keystroke::plain(Key::Function(5));
        let settings = Keystroke::ctrl(Key::Comma);
        assert_eq!(
            takes(Mode::Search, refresh),
            Some(MenuItem::Run(CommandId::Refresh))
        );
        assert_eq!(
            takes(Mode::Commander, refresh),
            Some(MenuItem::Run(CommandId::CopyToFolder))
        );
        for mode in Mode::ALL {
            assert_eq!(
                takes(mode, settings),
                Some(MenuItem::Run(CommandId::Settings))
            );
        }
        let find = Some(MenuItem::Run(CommandId::Find));
        for mode in Mode::ALL {
            for (key, destination) in [(7, Mode::Search), (12, Mode::Commander)] {
                let key = Keystroke::alt(Key::Function(key));
                let item = MenuItem::Mode(destination);
                assert_eq!(takes(mode, key), Some(item));
                assert_eq!(item.shortcut(&shortcuts, mode), Some(key));
            }
        }
        let back = Keystroke::alt(Key::Left);
        assert_eq!(
            takes(Mode::Commander, back),
            Some(MenuItem::Run(CommandId::Back))
        );
        assert_eq!(takes(Mode::Search, back), None);
        assert_eq!(key_bar_item(4, true), Some(MenuItem::Mode(Mode::Search)));
        assert_eq!(
            key_bar_item(4, false),
            Some(MenuItem::Run(CommandId::NewFolder))
        );
        assert_eq!(key_bar_item(0, true), None);
        let ctrl_f = Keystroke::ctrl(Key::Letter(b'F'));
        for mode in Mode::ALL {
            assert_eq!(takes(mode, ctrl_f), find);
        }
        // Commander mode keeps `Ctrl+F` for Find when the person's shortcut
        // for Find moves elsewhere, as the Keyboard page says.
        let mut moved = shortcuts.clone();
        moved.remove(CommandId::Find, ctrl_f);
        let fixed = (ctrl_f, MenuItem::Run(CommandId::Find));
        assert!(accelerators(&moved, Mode::Commander).contains(&fixed));
        let shown = |mode, command| items(&menu_bar(mode)).contains(&MenuItem::Run(command));
        assert!(shown(Mode::Search, CommandId::Refresh));
        for mode in Mode::ALL {
            for choice in Mode::ALL {
                let item = MenuItem::Mode(choice);
                assert_eq!(items(&menu_bar(mode)).contains(&item), mode != choice);
                assert_eq!(item.mark(), Mark::None);
            }
        }
        assert!(!shown(Mode::Commander, CommandId::CopyFolder));
        assert!(shown(Mode::Search, CommandId::Find) && shown(Mode::Commander, CommandId::Find));
    }

    /// A command that clears changes folders too, whatever Settings >
    /// General > Selection says, because a folder that `Num -` left
    /// selected was deleted by the next Delete (DESIGN.md: Selecting
    /// entries).
    #[test]
    fn no_clearing_command_keeps_folders_by_the_setting() {
        for command in CommandId::ALL {
            if let Some(rule) = command.selection_rule()
                && rule.change == Change::Clear
            {
                assert_ne!(rule.kinds, KindsChoice::Setting, "{command:?}");
            }
        }
    }

    /// Tab in a panel's controls switches panels; otherwise Search's Tab
    /// rule would move the focus to Search's hidden search box or list
    /// (DESIGN.md: Keys).
    #[test]
    fn tab_in_a_panel_switches_panels() {
        let tab = Keystroke::plain(Key::Tab);
        let back = Keystroke { shift: true, ..tab };
        for focus in [
            Focus::Panel,
            Focus::PathBox {
                text_selected: false,
            },
            Focus::PanelSearch {
                text_selected: false,
            },
            Focus::NameBox,
            Focus::LookIn,
        ] {
            for key in [tab, back] {
                assert_eq!(
                    control_key(focus, key),
                    Some(KeyAction::Panel(PanelKey::OtherPanel))
                );
            }
        }
        assert_eq!(
            control_key(Focus::List, back),
            Some(KeyAction::MoveTab { backward: true })
        );
    }

    /// An access key that two items of one menu share opens the first only,
    /// and a main-window letter that a menu also uses never opens that menu
    /// (DESIGN.md: Words). Every shipped language chooses its own letters.
    #[test]
    fn access_keys_are_unique_in_every_menu_and_language() {
        fn assert_unique(
            tag: &str,
            labels: impl IntoIterator<Item = impl AsRef<str>>,
            keys: &mut HashSet<char>,
        ) {
            for label in labels {
                let label = label.as_ref();
                assert!(
                    access_key(label).is_some_and(|k| keys.insert(k)),
                    "{tag}: {label} has no access key, or one its menu already uses"
                );
            }
        }
        for language in LANGUAGES {
            let strings = Strings::load(language);
            let mut bar_keys = HashSet::new();
            let mut commander_keys = HashSet::new();
            assert_unique(
                language.tag,
                menu_bar(Mode::Commander)
                    .iter()
                    .map(|m| strings.text(m.label)),
                &mut commander_keys,
            );
            assert_unique(
                language.tag,
                [
                    strings.text("panel.retry"),
                    strings.text("panel.choose_drive"),
                ],
                &mut commander_keys,
            );
            let bar = menu_bar(Mode::Search);
            assert_unique(
                language.tag,
                bar.iter().map(|m| strings.text(m.label)),
                &mut bar_keys,
            );
            for menu in bar.iter().chain(&menu_bar(Mode::Commander)) {
                // A submenu's label shares its menu with the items beside it.
                let labels = menu.groups.iter().flatten().map(|entry| match entry {
                    Entry::Item(item) => item.label(&strings),
                    Entry::Submenu { label, .. } => strings.text(label).to_owned(),
                });
                assert_unique(language.tag, labels, &mut HashSet::new());
                for entry in menu.groups.iter().flatten() {
                    if let Entry::Submenu { groups, .. } = entry {
                        let labels = groups.iter().flatten().map(|item| item.label(&strings));
                        assert_unique(language.tag, labels, &mut HashSet::new());
                    }
                }
            }
            for menu in [
                row_menu(),
                tray_menu(),
                panel_row_menu(true),
                panel_row_menu(false),
                panel_menu(),
            ] {
                let labels = menu.into_iter().flatten().map(|item| item.label(&strings));
                assert_unique(language.tag, labels, &mut HashSet::new());
            }
            let window = [
                "match.label",
                "match.case",
                "match.path",
                "filter.clear",
                "filter.kind",
                "filter.location",
                "filter.choose_folder",
                "filter.only_directly",
                "filter.date",
                "filter.size",
                "filter.attributes",
            ]
            .into_iter()
            .chain(
                INSPECTOR_BUTTONS
                    .iter()
                    .chain([&INSPECTOR_COPY_PATH])
                    .filter_map(|button| button.caption),
            )
            .map(|key| strings.text(key));
            assert_unique(language.tag, window, &mut bar_keys);
            // The list's message offers Clear filters and Choose folder…
            // with the pane's access keys, which do what the pane's buttons
            // do.
            assert_unique(
                language.tag,
                [strings.text(ListButton::SearchEverywhere.label())],
                &mut bar_keys,
            );
            // The list shows one message with the fix buttons that show
            // together.
            for shown in Fix::label_groups() {
                let buttons = shown.iter().map(|(key, _)| strings.text(key));
                assert_unique(language.tag, buttons, &mut bar_keys.clone());
            }
        }
    }

    fn enabled(model: &Model, command: CommandId) -> bool {
        MenuItem::Run(command).enabled(&State {
            model,
            operations_ready: true,
            focus: Focus::List,
            list: model.active_list(),
        })
    }

    /// A command that reached a list behind the File operations page would
    /// select, copy or delete entries that the person can't see.
    #[test]
    fn no_command_reaches_a_list_behind_the_operations_page() {
        use crate::core::model::{Instance, tests::model_for};
        use crate::core::text::tests::English;
        use crate::core::theme::SystemTheme;
        let mut model = model_for(Instance::First);
        model.set_system_theme(SystemTheme {
            dark_controls: true,
            ..SystemTheme::default()
        });
        let fetch = search(&mut model, "report");
        model.accept(rows(&fetch, 10));
        model.set_selection(List::Search, vec![0..1].into(), None);
        assert!(enabled(&model, CommandId::Delete));
        model.open_page();
        let pass = model.take_following().expect("the page needs a sheet");
        model.accept_followed(pass.run(&English, &|_| String::new()));
        assert!(model.page_shown());
        let works: Vec<CommandId> = (CommandId::ALL.into_iter())
            .filter(|command| enabled(&model, *command))
            .collect();
        assert_eq!(
            works,
            [
                CommandId::Settings,
                CommandId::Exit,
                CommandId::DarkMode,
                CommandId::Language,
                CommandId::SearchSyntax,
                CommandId::About,
                CommandId::ShowSearch,
                CommandId::ShowCommander,
                CommandId::FileOperations,
                CommandId::Commander,
                CommandId::Synchronize,
                CommandId::Update,
            ]
        );
        let on_page = |item: MenuItem, focus| {
            item.enabled(&State {
                model: &model,
                operations_ready: true,
                focus,
                list: List::Search,
            })
        };
        for action in PanelAction::ALL {
            assert_eq!(
                on_page(MenuItem::Panel(action), Focus::Other),
                action == PanelAction::MenuBar,
                "{action:?}"
            );
        }
        let find = Focus::PageFind {
            text_selected: true,
        };
        for command in [CommandId::Copy, CommandId::SelectAll] {
            assert!(on_page(MenuItem::Run(command), find), "{command:?} in Find");
        }
    }

    /// A mode that shows behind the page looks as if its key did nothing.
    #[test]
    fn a_mode_command_closes_the_operations_page() {
        use crate::core::text::tests::English;
        for mode in Mode::ALL {
            let mut model = showing(10);
            model.open_page();
            let pass = model.take_following().expect("the page needs a sheet");
            model.accept_followed(pass.run(&English, &|_| String::new()));
            assert!(model.page_shown());
            let accepted = model.show_mode(mode);
            assert!(!model.page_is_open() && model.mode() == mode);
            assert!(accepted.effects.contains(&Effect::Layout));
        }
    }

    /// File Explorer asks before it opens more than 15 items, and a command
    /// that acts on rows not read yet would act on files nobody chose
    /// (DESIGN.md: C1, C2, C3, S12).
    #[test]
    fn the_selection_commands_follow_the_number_of_files_read() {
        let mut model = showing(50_000);
        for (selected, opens, shows_properties) in
            [(1, true, true), (15, true, false), (16, false, false)]
        {
            model.set_selection(List::Search, vec![0..selected].into(), None);
            assert_eq!(enabled(&model, CommandId::Open), opens, "{selected} rows");
            assert_eq!(enabled(&model, CommandId::OpenFileLocation), opens);
            assert_eq!(enabled(&model, CommandId::Properties), shows_properties);
            assert!(enabled(&model, CommandId::CopyAsPath));
        }
        model.set_selection(List::Search, vec![0..1, 40_000..40_001].into(), None);
        for command in [CommandId::Open, CommandId::Copy, CommandId::Properties] {
            assert!(
                !enabled(&model, command),
                "{command:?} while the selection is read"
            );
        }
    }

    /// The key bar and the menus offer a command only when it acts on
    /// something: Copy, Move and Delete on the selected entries, or the
    /// focused row but never `..`; New folder on a folder that shows; none
    /// of them in a second window, which owns no file operations
    /// (DESIGN.md: Commands in Commander mode).
    #[test]
    fn commander_file_commands_follow_the_chosen_entries() {
        use crate::core::model::{Instance, tests::model_for};
        use crate::core::panel::tests::{file, list};
        let mut model = model_for(Instance::First);
        model.show_mode(Mode::Commander);
        list(
            model.panels_mut(),
            r"C:\f",
            vec![file("a.txt", 1, 0), file("b.txt", 1, 0)],
        );
        let file_commands = [
            CommandId::CopyToFolder,
            CommandId::MoveToFolder,
            CommandId::Delete,
        ];
        let offered = |model: &Model| file_commands.map(|command| enabled(model, command));
        // `..` alone.
        model.panels_mut().set_focused(Side::Left, Some(0));
        assert_eq!(offered(&model), [false; 3]);
        model.panels_mut().set_focused(Side::Left, Some(1));
        assert_eq!(offered(&model), [true; 3]);
        model.panels_mut().set_focused(Side::Left, Some(0));
        model
            .panels_mut()
            .set_selected(Side::Left, vec![2..3].into());
        assert_eq!(offered(&model), [true; 3]);
        model.panels_mut().activate(Side::Right);
        assert!(!enabled(&model, CommandId::Delete));
        let source = State {
            model: &model,
            operations_ready: false,
            focus: Focus::Panel,
            list: List::Panel(Side::Left),
        };
        for command in [
            CommandId::Delete,
            CommandId::NewFolder,
            CommandId::FileOperations,
            CommandId::Synchronize,
        ] {
            assert!(!MenuItem::Run(command).enabled(&source));
        }
        let source = State {
            operations_ready: true,
            ..source
        };
        assert!(MenuItem::Run(CommandId::Delete).enabled(&source));
        model.panels_mut().activate(Side::Left);
        assert!(enabled(&model, CommandId::NewFolder));
        model.panels_mut().drive_removed(Side::Left);
        assert!(!enabled(&model, CommandId::NewFolder));

        let mut second = crate::core::model::tests::model();
        second.show_mode(Mode::Commander);
        list(second.panels_mut(), r"C:\f", vec![file("a.txt", 1, 0)]);
        second.panels_mut().set_focused(Side::Left, Some(1));
        assert_eq!(offered(&second), [false; 3]);
        assert!(!enabled(&second, CommandId::NewFolder));
    }

    /// A search panel keeps the folder it searched, so Paste there would put
    /// files in a folder that the person does not see; and `Ctrl+V` in a
    /// text box pastes text (DESIGN.md: Copy).
    #[test]
    fn paste_writes_only_into_a_folder_that_the_panel_shows() {
        use crate::core::model::{Instance, tests::model_for};
        use crate::core::panel::tests::{file, list};
        let mut model = model_for(Instance::First);
        model.show_mode(Mode::Commander);
        list(model.panels_mut(), r"C:\f", vec![file("a.txt", 1, 0)]);
        let pastes = |model: &Model, focus| {
            MenuItem::Run(CommandId::Paste).enabled(&State {
                model,
                operations_ready: true,
                focus,
                list: List::Panel(Side::Left),
            })
        };
        assert!(!pastes(&model, Focus::Panel), "no files on the clipboard");
        model.set_clipboard_holds_files(true);
        assert!(pastes(&model, Focus::Panel));
        let path_box = Focus::PathBox {
            text_selected: false,
        };
        assert!(!pastes(&model, path_box));
        assert!(model.panels_mut().enter_search(Side::Left));
        assert!(!pastes(&model, Focus::Panel));
    }

    #[test]
    fn clear_selection_follows_its_source_after_another_panel_is_activated() {
        use crate::core::model::{Instance, tests::model_for};
        use crate::core::panel::tests::{file, list};
        let mut model = model_for(Instance::First);
        model.show_mode(Mode::Commander);
        list(model.panels_mut(), r"C:\f", vec![file("a.txt", 1, 0)]);
        model
            .panels_mut()
            .set_selected(Side::Left, vec![1..2].into());
        let can_clear = |model: &Model, side| {
            MenuItem::Run(CommandId::ClearSelection).enabled(&State {
                model,
                operations_ready: true,
                focus: Focus::Panel,
                list: List::Panel(side),
            })
        };
        model.panels_mut().activate(Side::Right);
        assert!(can_clear(&model, Side::Left));
        model.panels_mut().activate(Side::Left);
        assert!(!can_clear(&model, Side::Right));
    }

    /// A second export would write the same file twice at once.
    #[test]
    fn export_results_is_disabled_while_an_export_runs() {
        let mut model = showing(10);
        assert!(enabled(&model, CommandId::ExportResults));
        let order = model.column_order();
        model.start_export(r"D:\results.csv".into(), ExportFormat::Csv, &order);
        assert!(!enabled(&model, CommandId::ExportResults));
        assert!(enabled(&model, CommandId::Cancel));
    }

    #[test]
    fn check_for_updates_needs_no_earlier_check_and_waits_for_the_running_installer() {
        let mut model = showing(10);
        assert!(enabled(&model, CommandId::Update));
        model.start_fix(&Fix::Update);
        assert!(!enabled(&model, CommandId::Update));
        model.cancel_fix();
        assert!(enabled(&model, CommandId::Update));
    }

    /// T11: a context menu stays open while new results arrive, and its
    /// command must not act on rows of the new search that nobody selected.
    #[test]
    fn t11_a_command_chosen_after_new_rows_cleared_the_selection_does_nothing() {
        let mut model = showing(10);
        model.set_selection(List::Search, vec![2..3].into(), None);
        assert!(
            enabled(&model, CommandId::Open),
            "the menu opens with it on"
        );
        let fetch = search(&mut model, "repo");
        model.accept(rows(&fetch, 3));
        assert!(!enabled(&model, CommandId::Open));
    }
}
