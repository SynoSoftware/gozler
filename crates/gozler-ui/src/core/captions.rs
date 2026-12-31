//! Every caption of the main window, built from the model's facts and its
//! strings when it is shown (DESIGN.md: window rule 12).
//! [`WindowCaptions::new`] calls every caption function: `app` sets its result
//! at creation and after a change to the regional format, and
//! `layout::CaptionWidths` measures the same value. A handler that updates one
//! caption calls the same function.
//!
//! A dialog's fixed captions come from its [`CaptionTable`], which
//! [`DialogCaptions::new`] reads in the language of the moment.
//!
//! A catalogue key is written whole, as a literal, so the test below finds
//! every key the code uses in `en.json`.

mod filters;
mod inspector;
mod panels;
mod search;
mod settings;
mod status;

pub(crate) use filters::{FilterCaptions, location_items};
pub(crate) use inspector::{Inspected, InspectorCaptions, MODIFIED_ROW, age};
pub(crate) use panels::{
    PanelCaptions, key_bar, look_in_item, panel_cell, panel_header, panel_headers, panel_message,
};
pub(crate) use search::{ListCaption, header, list_message};
pub(crate) use settings::{
    Answer, CONDITION_ICONS, SETTINGS_GROUPS, SETTINGS_NOTES, STATE_ICONS, ServiceCaptions,
    ServicePages, TableRow, VISIBILITY_ICONS, account_row, disk_rows, disks_empty_text,
    service_report, settings_job, settings_page_hits, settings_pages_matching,
    settings_status_view, settings_status_widest, visibility_cell, with_mounts,
};
pub(crate) use status::{
    IndexingCaption, JobCaption, JobProgress, MEMORY_FIGURES, MemoryCaptions, MemoryWidest,
    StatusCaptions, StatusWidest, shows_update,
};
#[cfg(test)]
pub(crate) use status::{export_status, index_status, results_status, selection_status};

use inspector::FIELD_LABELS;
use status::status_widest;

use super::commands::{
    self, BAR_DARK_MODE, CommandButton, CommandId, HIDE_DETAILS, INSPECTOR_BUTTONS,
    INSPECTOR_COPY_FOLDER, INSPECTOR_COPY_NAME, INSPECTOR_COPY_PATH, MenuItem, MenuNode,
    SHOW_DETAILS,
};
use super::fetch::{DaemonFailure, LocalService};
use super::fixer::SetupFix;
use super::glyph::Glyph;
use super::ids::{ControlId, DialogId};
use super::model::Model;
use super::panel::LookIn;
use super::query::MatchMode;
use super::results::{Fix, ListButton};
use super::selection::SELECTION_LIMIT;
use super::settings::Mode;
use super::text::{self, Numbers, Strings};
use super::unlock;
use gozler_client::NotRunning;

/// The main window's captions, in the language and regional format of the
/// moment they are built.
pub(crate) struct WindowCaptions {
    /// Whether icons show beside text (Settings > General), which makes
    /// the inspector's buttons and the Kind list's rows larger.
    pub(crate) icons: bool,
    pub(crate) title: String,
    pub(crate) menu_bar: Vec<MenuNode>,
    pub(crate) search_cue: String,
    pub(crate) clear_search: String,
    pub(crate) match_label: String,
    /// In [`MatchMode::ALL`]'s order.
    pub(crate) match_modes: [String; 5],
    pub(crate) match_case: String,
    pub(crate) match_path: String,
    pub(crate) filters: FilterCaptions,
    /// In [`Model::columns`]' order.
    pub(crate) headers: Vec<text::Text>,
    /// The inspector's buttons, in [`INSPECTOR_BUTTONS`]' order.
    pub(crate) inspector_buttons: [ButtonCaption; INSPECTOR_BUTTONS.len()],
    pub(crate) copy_path: ButtonCaption,
    pub(crate) copy_name: ButtonCaption,
    pub(crate) copy_folder: ButtonCaption,
    pub(crate) hide_details: ButtonCaption,
    pub(crate) show_details: ButtonCaption,
    /// Every caption a button below the list's message can show, with
    /// whether the administrator shield shows beside it.
    pub(crate) list_buttons: Vec<(String, bool)>,
    /// Every label an inspector field can have, which the layout sizes the
    /// label column for, so the values keep their place in every state.
    pub(crate) inspector_labels: [String; FIELD_LABELS.len()],
    pub(crate) inspector: InspectorCaptions,
    pub(crate) status: StatusCaptions,
    /// The status bar's Cancel, which stops the running job.
    pub(crate) status_cancel: String,
    pub(crate) status_widest: StatusWidest,
    /// `None` while Settings > General hides the memory group.
    pub(crate) memory_widest: Option<MemoryWidest>,
    pub(crate) message: Option<ListCaption>,
    /// A search panel's Look in label, and its list's items in
    /// [`LookIn::ALL`]'s order.
    pub(crate) look_in_label: String,
    pub(crate) look_in: Vec<String>,
    /// The key bar's buttons without Alt and with Alt held: each key, its
    /// word and its tooltip.
    pub(crate) key_bar: [[(String, String, Option<String>); 6]; 2],
    pub(crate) retry: String,
    pub(crate) choose_drive: String,
    /// The widest free space a status line shows, which the layout sizes
    /// the status line's right end for.
    pub(crate) free_widest: Vec<String>,
}

/// What a [`CommandButton`] says: its caption, which for an icon is the name
/// screen readers say, and its tooltip, empty for none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ButtonCaption {
    pub(crate) caption: String,
    pub(crate) tip: String,
}

impl ButtonCaption {
    fn new(strings: &Strings, button: CommandButton) -> ButtonCaption {
        let tip = button.tip.map(|key| strings.text(key).to_owned());
        match button.caption {
            Some(key) => ButtonCaption {
                caption: strings.text(key).to_owned(),
                tip: tip.unwrap_or_default(),
            },
            None => {
                let name = tip.unwrap_or_else(|| {
                    text::without_access_key(strings.text(button.command.row().label))
                });
                ButtonCaption {
                    caption: name.clone(),
                    tip: name,
                }
            }
        }
    }
}

/// The main window's menu bar as `model` says: the menus of its mode, and
/// Dark mode's icon after Language, at the bar's right end, greyed where
/// Windows rules dark mode out.
pub(crate) fn menu_bar(model: &Model) -> Vec<MenuNode> {
    let strings = model.strings();
    let mode = model.mode();
    let mut bar = commands::render(
        &commands::menu_bar(mode),
        strings,
        &model.choices().shortcuts,
        mode,
    );
    let name = MenuItem::Run(CommandId::DarkMode).label(strings);
    bar.push(MenuNode::BarIcon {
        id: BAR_DARK_MODE,
        name: text::without_access_key(&name),
        glyph: Glyph::QuietHours,
        enabled: model.system_theme().allows_dark(),
    });
    bar
}

/// A control of a dialog that a caption goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogItem {
    Ok,
    Cancel,
    Control(ControlId),
}

impl DialogItem {
    /// Its control ID. OK and Cancel are `IDOK` and `IDCANCEL`, which a
    /// dialog sends for `Enter` and `Esc`.
    pub(crate) const fn id(self) -> u16 {
        match self {
            DialogItem::Ok => 1,
            DialogItem::Cancel => 2,
            DialogItem::Control(control) => control.id(),
        }
    }
}

/// The icon of each push button's caption, by its catalogue key, so a
/// caption shows the same icon on every button that has it (DESIGN.md:
/// Look). A button that always asks for administrator permission shows the
/// administrator shield instead, so its caption has no icon here.
const BUTTON_GLYPHS: &[(&str, Glyph)] = &[
    ("button.ok", Glyph::Accept),
    ("button.cancel", Glyph::Cancel),
    ("button.close", Glyph::Cancel),
    ("button.yes", Glyph::Accept),
    ("button.no", Glyph::Cancel),
    ("button.clear", Glyph::EraseTool),
    ("settings.apply", Glyph::Save),
    ("settings.reset", Glyph::Undo),
    ("settings.reset_all", Glyph::Undo),
    ("button.browse", Glyph::FolderOpen),
    ("settings_index.modify", Glyph::Edit),
    ("settings_service.report", Glyph::Document),
    ("settings_keyboard.add", Glyph::Add),
    ("settings_keyboard.edit", Glyph::Edit),
    ("settings_keyboard.remove", Glyph::Remove),
    ("settings_visibility.add", Glyph::Add),
    ("settings_visibility.remove", Glyph::Remove),
    ("service_report.copy", Glyph::Copy),
    ("file_operations.copy", Glyph::CopyTo),
    ("file_operations.move", Glyph::MoveToFolder),
    ("file_operations.delete_button", Glyph::Delete),
    ("file_operations.exit_button", Glyph::Cancel),
    ("new_folder.create", Glyph::NewFolder),
    ("transfer.mirror", Glyph::Copy),
    ("transfer.sync", Glyph::Refresh),
    ("sync.compare", Glyph::View),
    ("sync.synchronize", Glyph::Refresh),
    ("viewer.find_title", Glyph::Search),
    ("wear.show", Glyph::FolderOpen),
    ("filter.clear", Glyph::EraseTool),
    ("filter.choose_folder", Glyph::FolderOpen),
    ("command.clear_filters", Glyph::EraseTool),
    ("favorites.rename", Glyph::Rename),
    ("favorites.remove", Glyph::Remove),
    ("favorites.up", Glyph::ChevronUp),
    ("favorites.down", Glyph::ChevronDown),
    ("list.search_everywhere", Glyph::Search),
    ("fix.download", Glyph::Download),
    ("fix.update", Glyph::Download),
    ("fix.downgrade", Glyph::Download),
    ("fix.open_services", Glyph::Processing),
    ("fixing.install", Glyph::Download),
    ("fixing.update", Glyph::Download),
    ("fixing.downgrade", Glyph::Download),
    ("panel.retry", Glyph::Refresh),
    ("panel.choose_drive", Glyph::HardDrive),
    ("compare.browse", Glyph::FolderOpen),
    ("compare.browse_right", Glyph::FolderOpen),
    ("compare.compare", Glyph::Refresh),
    ("compare.next", Glyph::ChevronDown),
    ("compare.previous", Glyph::ChevronUp),
    ("compare.find", Glyph::Search),
    ("compare.find_next", Glyph::Forward),
    ("compare.save_button", Glyph::Save),
    ("compare.save_left", Glyph::Save),
    ("compare.save_left_as", Glyph::Save),
    ("compare.save_right", Glyph::Save),
    ("compare.save_right_as", Glyph::Save),
    ("compare.save_both", Glyph::Save),
    ("compare.save_both_as", Glyph::Save),
    ("compare.dont_save", Glyph::Undo),
    ("multi_rename.start_button", Glyph::Rename),
    ("multi_rename.undo", Glyph::Undo),
    ("multi_rename.undo_button", Glyph::Undo),
    ("multi_rename.result_list", Glyph::Document),
    ("multi_rename.save_button", Glyph::Save),
    ("multi_rename.replace_button", Glyph::Switch),
    ("multi_rename.delete_button", Glyph::Delete),
    ("unlock.change", Glyph::Edit),
    ("unlock.title", Glyph::Unlock),
    ("unlock.end_button", Glyph::Error),
    ("unlock.restart_button", Glyph::Refresh),
];

/// The icon of a push button whose caption is the catalogue text `key`.
pub(crate) fn button_glyph(key: &str) -> Option<Glyph> {
    BUTTON_GLYPHS
        .iter()
        .find(|(caption, _)| *caption == key)
        .map(|(_, glyph)| *glyph)
}

/// What a push button shows before its caption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonIcon {
    /// Shown only while icons show (DESIGN.md: Look).
    Glyph(Glyph),
    /// The administrator shield, of a button that asks for administrator
    /// permission, also while icons are hidden.
    Shield,
}

impl ButtonIcon {
    /// The icon of a button captioned with the catalogue text `key`, which
    /// asks for administrator permission when `shield`.
    pub(crate) fn of(key: &str, shield: bool) -> Option<ButtonIcon> {
        if shield {
            Some(ButtonIcon::Shield)
        } else {
            button_glyph(key).map(ButtonIcon::Glyph)
        }
    }

    /// The same icon before a menu item.
    pub(crate) fn glyph(self) -> Glyph {
        match self {
            ButtonIcon::Glyph(glyph) => glyph,
            ButtonIcon::Shield => Glyph::Shield,
        }
    }
}

/// The catalogue keys of a dialog's title and fixed captions. A text that
/// depends on a fact, such as About's version, is the dialog's own.
pub(crate) struct CaptionTable {
    title: &'static str,
    /// Captions with an access key, which is unique in the dialog.
    keyed: &'static [(DialogItem, &'static str)],
    /// Captions that have no access key, or whose key another place checks.
    plain: &'static [(DialogItem, &'static str)],
}

impl CaptionTable {
    pub(crate) fn of(dialog: DialogId) -> CaptionTable {
        use ControlId as C;
        use DialogItem::{Cancel, Control, Ok};
        match dialog {
            DialogId::About => CaptionTable {
                title: "about.title",
                keyed: &[],
                plain: &[
                    (Control(C::AboutName), "window.title"),
                    (Control(C::AboutDescription), "about.description"),
                    (Control(C::AboutCopyright), "about.copyright"),
                    (Control(C::AboutClose), "button.close"),
                    (Control(C::AboutCredits), "about.credits"),
                    (Cancel, "button.ok"),
                ],
            },
            DialogId::SearchSyntax => CaptionTable {
                title: "search_syntax.title",
                keyed: &[],
                plain: &[(Cancel, "button.close")],
            },
            DialogId::CustomDate => CaptionTable {
                title: "custom_date.title",
                keyed: &[
                    (Control(C::CustomDateFromLabel), "custom_date.from"),
                    (Control(C::CustomDateToLabel), "custom_date.to"),
                ],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            DialogId::CustomSize => CaptionTable {
                title: "custom_size.title",
                keyed: &[
                    (Control(C::CustomSizeMinimumLabel), "custom_size.minimum"),
                    (Control(C::CustomSizeMaximumLabel), "custom_size.maximum"),
                    (Control(C::CustomSizeUnitLabel), "custom_size.unit"),
                ],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            // Move's own are in `DialogCaptions::transfer`.
            DialogId::Transfer => CaptionTable {
                title: "file_operations.copy_to_title",
                keyed: &[
                    (Control(C::TransferPathLabel), "transfer.to"),
                    (Control(C::TransferPolicyLabel), "transfer.existing"),
                    (Control(C::TransferRunFirst), "transfer.run_first"),
                    (Control(C::TransferBrowse), "compare.browse"),
                    (Control(C::TransferMirror), "transfer.mirror"),
                    (Control(C::TransferSync), "transfer.sync"),
                ],
                plain: &[
                    (Control(C::TransferItemsLabel), "transfer.copies"),
                    (Control(C::TransferReplacesLabel), "transfer.replaces"),
                    (Control(C::TransferStaysLabel), "transfer.stays"),
                    (Control(C::TransferUsesLabel), "transfer.uses"),
                    (Control(C::TransferWaitsLabel), "transfer.waits"),
                    (Ok, "file_operations.copy"),
                    (Cancel, "button.cancel"),
                ],
            },
            DialogId::NewFolder => CaptionTable {
                title: "file_operations.new_folder",
                keyed: &[(Control(C::NewFolderLabel), "new_folder.name")],
                plain: &[(Ok, "new_folder.create"), (Cancel, "button.cancel")],
            },
            DialogId::SelectFiles => CaptionTable {
                title: "select_files.select_title",
                keyed: &[(Control(C::SelectFilesLabel), "select_files.mask")],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            // The text and the label hold numbers and the word, so the
            // dialog sets them (`DeleteUnseen`).
            DialogId::DeleteUnseen => CaptionTable {
                title: "file_operations.delete",
                keyed: &[],
                plain: &[
                    (Ok, "file_operations.delete_button"),
                    (Cancel, "button.cancel"),
                ],
            },
            DialogId::ViewerFind => CaptionTable {
                title: "viewer.find_title",
                keyed: &[
                    (Control(C::ViewerFindLabel), "viewer.find_what"),
                    (Control(C::ViewerFindCase), "viewer.match_case"),
                    (Control(C::ViewerFindWords), "viewer.whole_words"),
                    (Control(C::ViewerFindHex), "viewer.hex_bytes"),
                ],
                plain: &[(Ok, "viewer.find_title"), (Cancel, "button.cancel")],
            },
            // Total Commander's captions and access keys; a check box's
            // symbol has its full name for screen readers
            // (`MultiRename::init`).
            DialogId::MultiRename => CaptionTable {
                title: "multi_rename.title",
                keyed: &[
                    (Control(C::MultiRenameNameGroup), "multi_rename.name_group"),
                    (
                        Control(C::MultiRenameInsertName),
                        "multi_rename.insert_name",
                    ),
                    (Control(C::MultiRenamePlus), "multi_rename.plus"),
                    (
                        Control(C::MultiRenameInsertDate),
                        "multi_rename.insert_date",
                    ),
                    (Control(C::MultiRenameNameRange), "multi_rename.name_range"),
                    (Control(C::MultiRenameRanges), "multi_rename.ranges"),
                    (
                        Control(C::MultiRenameInsertTime),
                        "multi_rename.insert_time",
                    ),
                    (
                        Control(C::MultiRenameNameCounter),
                        "multi_rename.name_counter",
                    ),
                    (
                        Control(C::MultiRenameExtensionGroup),
                        "multi_rename.extension_group",
                    ),
                    (
                        Control(C::MultiRenameInsertExtension),
                        "multi_rename.insert_extension",
                    ),
                    (
                        Control(C::MultiRenameExtensionRange),
                        "multi_rename.extension_range",
                    ),
                    (
                        Control(C::MultiRenameSearchGroup),
                        "multi_rename.search_group",
                    ),
                    (Control(C::MultiRenameSearchLabel), "multi_rename.search"),
                    (Control(C::MultiRenameReplaceLabel), "multi_rename.replace"),
                    (Control(C::MultiRenameMatchCase), "multi_rename.match_case"),
                    (Control(C::MultiRenameFirstOnly), "multi_rename.first_only"),
                    (Control(C::MultiRenameRegex), "multi_rename.regex"),
                    (Control(C::MultiRenameCaseGroup), "multi_rename.case_group"),
                    (Control(C::MultiRenameCounter), "multi_rename.counter_group"),
                    (Control(C::MultiRenameUndo), "multi_rename.undo"),
                    (
                        Control(C::MultiRenameResultList),
                        "multi_rename.result_list",
                    ),
                    (Ok, "multi_rename.start_button"),
                ],
                plain: &[
                    (
                        Control(C::MultiRenameExtensionCounter),
                        "multi_rename.extension_counter",
                    ),
                    (
                        Control(C::MultiRenameExtensionToo),
                        "multi_rename.extension_too",
                    ),
                    (Control(C::MultiRenameWholeName), "multi_rename.whole_name"),
                    (Control(C::MultiRenameRegexHelp), "multi_rename.regex_help"),
                    (Control(C::MultiRenameNames), "multi_rename.names"),
                    (Control(C::MultiRenameStartLabel), "multi_rename.start"),
                    (Control(C::MultiRenameStepLabel), "multi_rename.step"),
                    (Control(C::MultiRenameDigitsLabel), "multi_rename.digits"),
                    (Control(C::MultiRenameNextStep), "multi_rename.next_step"),
                    (Cancel, "button.close"),
                ],
            },
            DialogId::PickRange => CaptionTable {
                title: "multi_rename.range_title",
                keyed: &[
                    (
                        Control(C::PickRangeFirstFromEnd),
                        "multi_rename.first_from_end",
                    ),
                    (
                        Control(C::PickRangeLastFromEnd),
                        "multi_rename.last_from_end",
                    ),
                    (Control(C::PickRangeLength), "multi_rename.range_length"),
                ],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            // The dialog sets the text.
            DialogId::RegularExpressions => CaptionTable {
                title: "multi_rename.regex_title",
                keyed: &[],
                plain: &[(Cancel, "button.close")],
            },
            // The dialog sets the text.
            DialogId::ResultList => CaptionTable {
                title: "multi_rename.result_list_title",
                keyed: &[(Control(C::ResultListCopy), "service_report.copy")],
                plain: &[(Cancel, "button.close")],
            },
            DialogId::EditNames => CaptionTable {
                title: "multi_rename.edit_title",
                keyed: &[(Control(C::EditNamesLabel), "multi_rename.edit_label")],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            DialogId::SaveRename => CaptionTable {
                title: "multi_rename.save_title",
                keyed: &[(Control(C::SaveRenameLabel), "multi_rename.save_label")],
                plain: &[(Ok, "multi_rename.save_button"), (Cancel, "button.cancel")],
            },
            DialogId::Synchronize => CaptionTable {
                title: "sync.title",
                keyed: &[
                    (Control(C::SyncSourceLabel), "sync.source"),
                    (Control(C::SyncDestinationLabel), "sync.destination"),
                    (Control(C::SyncMirror), "sync.mirror"),
                    (Control(C::SyncCompare), "sync.compare"),
                    (Control(C::SyncSourceBrowse), "compare.browse"),
                    (Control(C::SyncDestinationBrowse), "compare.browse_right"),
                ],
                plain: &[
                    (Control(C::SyncDirection), "sync.direction"),
                    (Control(C::SyncHint), "sync.initial"),
                    (Ok, "sync.synchronize"),
                    (Cancel, "button.cancel"),
                ],
            },
            DialogId::Settings => CaptionTable {
                title: "settings.title",
                keyed: &[
                    (Control(C::SettingsResetAll), "settings.reset_all"),
                    (Control(C::SettingsApply), "settings.apply"),
                ],
                plain: &[
                    (Control(C::SettingsNoMatch), "settings.no_match"),
                    (Control(C::SettingsClearSearch), "button.clear"),
                    (Ok, "button.ok"),
                    (Cancel, "button.cancel"),
                ],
            },
            DialogId::SettingsGeneral => CaptionTable {
                title: "settings.general",
                keyed: &[
                    (
                        Control(C::GeneralLanguageLabel),
                        "settings_general.language",
                    ),
                    (Control(C::GeneralThemeLabel), "settings_general.theme"),
                    (Control(C::GeneralShowIcons), "settings_general.show_icons"),
                    (
                        Control(C::GeneralShowMemory),
                        "settings_general.show_memory",
                    ),
                    (
                        Control(C::GeneralShowKeyBar),
                        "settings_general.show_key_bar",
                    ),
                    (Control(C::GeneralSizesLabel), "settings_general.sizes"),
                    (Control(C::GeneralDatesLabel), "settings_general.dates"),
                    (Control(C::GeneralSignIn), "settings_general.sign_in"),
                    (Control(C::GeneralUpdates), "settings_general.updates"),
                    (Control(C::GeneralOneWindow), "settings_general.one_window"),
                    (
                        Control(C::GeneralKeepRunning),
                        "settings_general.keep_running",
                    ),
                    (Control(C::GeneralRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::GeneralHeading), "settings.general"),
                    (Control(C::GeneralDisplay), "settings_general.display"),
                    (Control(C::GeneralShow), "settings_general.show"),
                    (Control(C::GeneralFormats), "settings_general.formats"),
                    (Control(C::GeneralStarting), "settings_general.starting"),
                    (Control(C::GeneralClosing), "settings_general.closing"),
                ],
            },
            DialogId::SettingsSearch => CaptionTable {
                title: "settings.search",
                keyed: &[
                    (Control(C::SearchAsYouType), "settings_search.as_you_type"),
                    (Control(C::SearchShowAll), "settings_search.show_all"),
                    (
                        Control(C::SearchSelectOnClick),
                        "settings_search.select_on_click",
                    ),
                    (
                        Control(C::SearchSelectOnActivate),
                        "settings_search.select_on_activate",
                    ),
                    (
                        Control(C::SearchOpenFoldersLabel),
                        "settings_search.open_folders",
                    ),
                    (
                        Control(C::SearchOpenFilesLabel),
                        "settings_search.open_files",
                    ),
                    (
                        Control(C::SearchOpenLocationLabel),
                        "settings_search.open_file_location",
                    ),
                    (Control(C::SearchRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::SearchHeading), "settings.search"),
                    (Control(C::SearchBoxGroup), "settings_search.search_box"),
                    (Control(C::SearchSelectGroup), "settings_search.select_text"),
                    (Control(C::SearchOpenGroup), "settings_search.open_with"),
                    // One letter cannot name three buttons (DESIGN.md: The Search
                    // page).
                    (Control(C::SearchOpenFoldersBrowse), "button.browse"),
                    (Control(C::SearchOpenFilesBrowse), "button.browse"),
                    (Control(C::SearchOpenLocationBrowse), "button.browse"),
                    (
                        Control(C::SearchTotalCommander),
                        "settings_search.total_commander",
                    ),
                ],
            },
            // The page sets the note beside the drop-down list, which shows for one
            // of its choices.
            DialogId::SettingsFiles => CaptionTable {
                title: "settings.files",
                keyed: &[
                    (Control(C::FilesPolicyLabel), "transfer.existing"),
                    (Control(C::FilesViewerLabel), "settings_files.viewer"),
                    (Control(C::FilesEditorLabel), "settings_files.editor"),
                    (Control(C::FilesCompareLabel), "settings_files.compare_tool"),
                    (Control(C::FilesSelectFiles), "settings_files.select_files"),
                    (
                        Control(C::FilesSelectFolders),
                        "settings_files.select_folders",
                    ),
                    (Control(C::FilesRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::FilesHeading), "settings.files"),
                    (Control(C::FilesCopyGroup), "settings_files.copy_and_move"),
                    (
                        Control(C::FilesProgramsGroup),
                        "settings_files.other_programs",
                    ),
                    (Control(C::FilesViewerBrowse), "button.browse"),
                    (Control(C::FilesEditorBrowse), "button.browse"),
                    (Control(C::FilesCompareBrowse), "button.browse"),
                    (Control(C::FilesSelectGroup), "settings_files.num_keys"),
                ],
            },
            // The item group's title names the selected item, which the page sets.
            DialogId::SettingsContextMenu => CaptionTable {
                title: "settings.context_menu",
                keyed: &[
                    (Control(C::ContextMenuShow), "settings_context_menu.shown"),
                    (
                        Control(C::ContextMenuShowWithShift),
                        "settings_context_menu.with_shift",
                    ),
                    (Control(C::ContextMenuHide), "settings_context_menu.hidden"),
                    (Control(C::ContextMenuRestore), "settings.reset"),
                ],
                plain: &[(Control(C::ContextMenuHeading), "settings.context_menu")],
            },
            DialogId::SettingsKeyboard => CaptionTable {
                title: "settings.keyboard",
                keyed: &[
                    (
                        Control(C::KeyboardShortcutLabel),
                        "settings_keyboard.shortcut",
                    ),
                    (
                        Control(C::KeyboardCommanderLabel),
                        "settings_keyboard.commander_shortcut",
                    ),
                    (Control(C::KeyboardFilterLabel), "settings_keyboard.filter"),
                    (Control(C::KeyboardAdd), "settings_keyboard.add"),
                    (Control(C::KeyboardEdit), "settings_keyboard.edit"),
                    (Control(C::KeyboardRemove), "settings_keyboard.remove"),
                    (Control(C::KeyboardRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::KeyboardHeading), "settings.keyboard"),
                    (Control(C::KeyboardClear), "button.clear"),
                    (Control(C::KeyboardCommanderClear), "button.clear"),
                    (
                        Control(C::KeyboardShowGroup),
                        "settings_keyboard.global_shortcuts",
                    ),
                    (
                        Control(C::KeyboardCommandsGroup),
                        "settings_keyboard.commands",
                    ),
                    // It names the selected command once there is one.
                    (
                        Control(C::KeyboardKeysLabel),
                        "settings_keyboard.keys_column",
                    ),
                ],
            },
            DialogId::SettingsSsdWear => CaptionTable {
                title: "settings.ssd_wear",
                keyed: &[
                    (
                        Control(C::SsdWearFileWrites),
                        "settings_ssd_wear.file_writes",
                    ),
                    (
                        Control(C::SsdWearFileWritten),
                        "settings_ssd_wear.file_written",
                    ),
                    (
                        Control(C::SsdWearFolderWritten),
                        "settings_ssd_wear.folder_written",
                    ),
                    (
                        Control(C::SsdWearProgramWritten),
                        "settings_ssd_wear.program_written",
                    ),
                    (Control(C::SsdWearDiskDay), "settings_ssd_wear.disk_day"),
                    (Control(C::SsdWearDiskWeek), "settings_ssd_wear.disk_week"),
                    (Control(C::SsdWearWarn), "settings_ssd_wear.warn"),
                    (Control(C::SsdWearNtfs), "settings_ssd_wear.ntfs"),
                    (Control(C::SsdWearRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::SsdWearHeading), "settings.ssd_wear"),
                    (Control(C::SsdWearWarnGroup), "settings_ssd_wear.warn_me"),
                    (
                        Control(C::SsdWearFileWritesUnit),
                        "settings_ssd_wear.per_hour",
                    ),
                    (
                        Control(C::SsdWearFileWrittenUnit),
                        "settings_ssd_wear.gb_per_hour",
                    ),
                    (
                        Control(C::SsdWearFolderWrittenUnit),
                        "settings_ssd_wear.gb_per_hour",
                    ),
                    (
                        Control(C::SsdWearProgramWrittenUnit),
                        "settings_ssd_wear.gb_per_hour",
                    ),
                    (
                        Control(C::SsdWearDiskDayUnit),
                        "settings_ssd_wear.usual_days",
                    ),
                    (
                        Control(C::SsdWearDiskWeekUnit),
                        "settings_ssd_wear.typical_users",
                    ),
                    (Control(C::SsdWearDisksGroup), "settings_ssd_wear.disks"),
                ],
            },
            DialogId::SettingsIndex => CaptionTable {
                title: "settings.index",
                keyed: &[
                    (Control(C::IndexRebuild), "settings_index.rebuild"),
                    (Control(C::IndexModify), "settings_index.modify"),
                    (Control(C::IndexNewDrives), "settings_index.new_drives"),
                    (Control(C::IndexHidden), "settings_index.hidden"),
                    (Control(C::IndexSystem), "settings_index.system"),
                    (Control(C::IndexNamesLabel), "settings_index.names"),
                    (
                        Control(C::IndexDatesCreated),
                        "settings_index.dates_created",
                    ),
                    (Control(C::IndexRestore), "settings.reset"),
                ],
                plain: &[
                    (Control(C::IndexHeading), "settings.index"),
                    (Control(C::IndexAdminNote), "settings.admin_note"),
                    (Control(C::IndexDrivesGroup), "settings_index.drives"),
                    (Control(C::IndexLeaveOutGroup), "settings_index.leave_out"),
                    (Control(C::IndexAlsoGroup), "settings_index.also"),
                    (
                        Control(C::IndexDatesCreatedNote),
                        "settings_index.dates_created_note",
                    ),
                ],
            },
            DialogId::SettingsService => CaptionTable {
                title: "settings.service",
                keyed: &[(Control(C::ServiceReport), "settings_service.report")],
                plain: &[
                    (Control(C::ServiceHeading), "settings.service"),
                    (
                        Control(C::ServiceProgramsGroup),
                        "settings_service.programs",
                    ),
                ],
            },
            DialogId::SettingsVisibility => CaptionTable {
                title: "settings.visibility",
                keyed: &[
                    (
                        Control(C::VisibilityEveryone),
                        "settings_visibility.everyone",
                    ),
                    (Control(C::VisibilityAdd), "settings_visibility.add"),
                    (Control(C::VisibilityRemove), "settings_visibility.remove"),
                ],
                plain: &[
                    (Control(C::VisibilityHeading), "settings.visibility"),
                    (Control(C::VisibilityAdminNote), "settings.admin_note"),
                    (Control(C::VisibilityGroup), "settings_visibility.who"),
                ],
            },
            DialogId::IndexedFolders => CaptionTable {
                title: "indexed_folders.title",
                keyed: &[
                    (Control(C::FoldersTreeLabel), "indexed_folders.tree"),
                    (Control(C::FoldersSummaryLabel), "indexed_folders.summary"),
                ],
                plain: &[
                    (Control(C::FoldersHint), "indexed_folders.hint"),
                    (Ok, "button.ok"),
                    (Cancel, "button.cancel"),
                ],
            },
            DialogId::Favorites => CaptionTable {
                title: "favorites.title",
                keyed: &[
                    (Control(C::FavoritesRename), "favorites.rename"),
                    (Control(C::FavoritesRemove), "favorites.remove"),
                    (Control(C::FavoritesUp), "favorites.up"),
                    (Control(C::FavoritesDown), "favorites.down"),
                ],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            DialogId::Wear => CaptionTable {
                title: "wear.title",
                keyed: &[(Control(C::WearShow), "wear.show")],
                // The lead text follows the rows (`wear::Warnings::lead`).
                plain: &[(Cancel, "button.close")],
            },
            DialogId::ServiceReport => CaptionTable {
                title: "service_report.title",
                keyed: &[(Control(C::ServiceReportCopy), "service_report.copy")],
                plain: &[(Cancel, "button.close")],
            },
            // DialogCaptions::command_shortcut fills in the command and the
            // title of Edit….
            DialogId::CommandShortcut => CaptionTable {
                title: "command_shortcut.add_title",
                keyed: &[(
                    Control(C::CommandShortcutLabel),
                    "command_shortcut.shortcut_for",
                )],
                plain: &[(Ok, "button.ok"), (Cancel, "button.cancel")],
            },
            // DialogCaptions::unlock names a Retry.
            DialogId::Unlock => CaptionTable {
                title: "unlock.title",
                keyed: &[(Control(C::UnlockChange), "unlock.change")],
                plain: &[(Ok, "unlock.title"), (Cancel, "button.close")],
            },
            // Nothing reads this table: the caller of a message box gives
            // every text, its title too (`win::dialog::ask`).
            DialogId::Message => CaptionTable {
                title: "window.title",
                keyed: &[],
                plain: &[],
            },
        }
    }

    /// The dialog whose keyboard a page's controls share, because Windows
    /// looks for an access key in the whole dialog.
    #[cfg(test)]
    fn shares_keys_with(dialog: DialogId) -> Option<DialogId> {
        match dialog {
            DialogId::SettingsGeneral
            | DialogId::SettingsSearch
            | DialogId::SettingsFiles
            | DialogId::SettingsContextMenu
            | DialogId::SettingsKeyboard
            | DialogId::SettingsSsdWear
            | DialogId::SettingsIndex
            | DialogId::SettingsService
            | DialogId::SettingsVisibility => Some(DialogId::Settings),
            DialogId::About
            | DialogId::SearchSyntax
            | DialogId::CustomDate
            | DialogId::CustomSize
            | DialogId::Transfer
            | DialogId::Synchronize
            | DialogId::NewFolder
            | DialogId::SelectFiles
            | DialogId::DeleteUnseen
            | DialogId::ViewerFind
            | DialogId::MultiRename
            | DialogId::PickRange
            | DialogId::EditNames
            | DialogId::SaveRename
            | DialogId::RegularExpressions
            | DialogId::ResultList
            | DialogId::Settings
            | DialogId::IndexedFolders
            | DialogId::Favorites
            | DialogId::ServiceReport
            | DialogId::Wear
            | DialogId::CommandShortcut
            | DialogId::Unlock
            | DialogId::Message => None,
        }
    }
}

/// A button of the list's message or of Settings > Service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MessageButton {
    pub(crate) label: String,
    pub(crate) icon: Option<ButtonIcon>,
    pub(crate) enabled: bool,
    pub(crate) tooltip: Option<String>,
}

impl MessageButton {
    /// `strings` is the language of the window that shows the button: Settings
    /// keeps its own until it closes.
    fn new(model: &Model, strings: &Strings, button: &ListButton) -> MessageButton {
        let key = model.button_label(button);
        MessageButton {
            label: strings.text(key).to_owned(),
            icon: ButtonIcon::of(key, button.needs_administrator()),
            enabled: model.list_button_enabled(button),
            tooltip: match button {
                ListButton::Fix(fix) => fix_tooltip(strings, fix),
                ListButton::ClearFilters
                | ListButton::SearchEverywhere
                | ListButton::ChooseFolder => None,
            },
        }
    }
}

/// A dialog's title and fixed captions in the language of the moment,
/// which the dialog module sets when the dialog opens.
pub(crate) struct DialogCaptions {
    pub(crate) title: String,
    /// Each control's ID and caption.
    pub(crate) items: Vec<(u16, String)>,
    /// Each push button's ID and the icon before its caption.
    pub(crate) glyphs: Vec<(u16, Glyph)>,
}

impl DialogCaptions {
    pub(crate) fn new(dialog: DialogId, strings: &Strings) -> DialogCaptions {
        let table = CaptionTable::of(dialog);
        let captions = || table.keyed.iter().chain(table.plain);
        DialogCaptions {
            title: strings.text(table.title).to_owned(),
            items: captions()
                .map(|(item, key)| (item.id(), strings.text(key).to_owned()))
                .collect(),
            glyphs: captions()
                .filter_map(|(item, key)| Some((item.id(), button_glyph(key)?)))
                .collect(),
        }
    }

    /// The command shortcut dialog's: "Add shortcut" or, to change one of
    /// `command`'s shortcuts, "Edit shortcut", with `command` in the label.
    pub(crate) fn command_shortcut(strings: &Strings, command: &str, edit: bool) -> DialogCaptions {
        let mut captions = DialogCaptions::new(DialogId::CommandShortcut, strings);
        if edit {
            strings
                .text("command_shortcut.edit_title")
                .clone_into(&mut captions.title);
        }
        let label = ControlId::CommandShortcutLabel.id();
        for (id, text) in &mut captions.items {
            if *id == label {
                *text = strings.format("command_shortcut.shortcut_for", &[command]);
            }
        }
        captions
    }

    /// The Copy dialog's, or the Move dialog's.
    pub(crate) fn transfer(strings: &Strings, moves: bool) -> DialogCaptions {
        let mut captions = DialogCaptions::new(DialogId::Transfer, strings);
        if !moves {
            return captions;
        }
        strings
            .text("file_operations.move_to_title")
            .clone_into(&mut captions.title);
        for (id, text) in &mut captions.items {
            if *id == ControlId::TransferItemsLabel.id() {
                strings.text("transfer.moves").clone_into(text);
            }
        }
        captions.set_ok(strings, "file_operations.move");
        captions
    }

    /// The dialog of Edit, for a waiting copy or move.
    pub(crate) fn edit(strings: &Strings, moves: bool) -> DialogCaptions {
        let mut captions = DialogCaptions::transfer(strings, moves);
        let title = if moves {
            "transfer.edit_move"
        } else {
            "transfer.edit_copy"
        };
        strings.text(title).clone_into(&mut captions.title);
        captions.set_ok(strings, "multi_rename.save_button");
        captions
    }

    /// Gives OK the caption `key`, and its icon in place of the one it has.
    fn set_ok(&mut self, strings: &Strings, key: &str) {
        let ok = DialogItem::Ok.id();
        for (id, text) in &mut self.items {
            if *id == ok {
                strings.text(key).clone_into(text);
            }
        }
        self.glyphs.retain(|(id, _)| *id != ok);
        self.glyphs
            .extend(button_glyph(key).map(|glyph| (ok, glyph)));
    }

    /// The Unlock dialog's, for `purpose`: a Retry gives the title and the
    /// main button its name, and leaves with Cancel.
    pub(crate) fn unlock(strings: &Strings, purpose: &unlock::Purpose) -> DialogCaptions {
        let mut captions = DialogCaptions::new(DialogId::Unlock, strings);
        let command = strings.text(purpose.command());
        captions.title = text::without_access_key(command);
        for (id, text) in &mut captions.items {
            if *id == DialogItem::Ok.id() {
                command.clone_into(text);
            } else if *id == DialogItem::Cancel.id() {
                strings.text(purpose.dismiss()).clone_into(text);
            }
        }
        for (id, glyph) in &mut captions.glyphs {
            if *id == DialogItem::Ok.id() {
                *glyph = purpose.glyph();
            }
        }
        captions
    }
}

impl WindowCaptions {
    pub(crate) fn new(model: &Model, numbers: &dyn Numbers) -> WindowCaptions {
        let strings = model.strings();
        WindowCaptions {
            icons: model.choices().show_icons,
            title: title(model),
            menu_bar: menu_bar(model),
            search_cue: strings.text("search.cue").to_owned(),
            clear_search: strings.text("button.clear").to_owned(),
            match_label: strings.text("match.label").to_owned(),
            match_modes: MatchMode::ALL.map(|m| strings.text(m.label()).to_owned()),
            match_case: strings.text("match.case").to_owned(),
            match_path: strings.text("match.path").to_owned(),
            filters: FilterCaptions::new(model, numbers),
            headers: model
                .columns()
                .iter()
                .map(|c| header(strings, *c))
                .collect(),
            inspector_buttons: INSPECTOR_BUTTONS.map(|button| ButtonCaption::new(strings, button)),
            copy_path: ButtonCaption::new(strings, INSPECTOR_COPY_PATH),
            copy_name: ButtonCaption::new(strings, INSPECTOR_COPY_NAME),
            copy_folder: ButtonCaption::new(strings, INSPECTOR_COPY_FOLDER),
            hide_details: ButtonCaption::new(strings, HIDE_DETAILS),
            show_details: ButtonCaption::new(strings, SHOW_DETAILS),
            list_buttons: [
                ListButton::ClearFilters,
                ListButton::SearchEverywhere,
                ListButton::ChooseFolder,
            ]
            .iter()
            .map(|button| (button.label(), false))
            .chain(Fix::label_groups().into_iter().flatten())
            .map(|(key, shielded)| (strings.text(key).to_owned(), shielded))
            .collect(),
            inspector_labels: FIELD_LABELS.map(|key| strings.text(key).to_owned()),
            inspector: InspectorCaptions::new(model, numbers),
            status: StatusCaptions::new(model, numbers),
            status_cancel: strings.text("button.cancel").to_owned(),
            status_widest: status_widest(strings, numbers),
            memory_widest: model
                .choices()
                .show_memory
                .then(|| MemoryWidest::new(strings, numbers)),
            message: list_message(model),
            look_in_label: strings.text("panel.look_in").to_owned(),
            look_in: LookIn::ALL
                .map(|look_in| look_in_item(strings, look_in))
                .to_vec(),
            key_bar: [key_bar(strings, false), key_bar(strings, true)],
            retry: strings.text("panel.retry").to_owned(),
            choose_drive: strings.text("panel.choose_drive").to_owned(),
            free_widest: text::widest_sizes(2..=5)
                .map(|bytes| strings.format("panel.free", &[&text::bytes(strings, numbers, bytes)]))
                .collect(),
        }
    }
}

/// A part of a value, after its icon if it has one, such as a status bar
/// figure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValuePart {
    pub(crate) connector: Option<String>,
    pub(crate) glyph: Option<Glyph>,
    pub(crate) text: String,
    pub(crate) narrow: Option<Narrow>,
}

impl ValuePart {
    pub(crate) fn plain(text: String) -> ValuePart {
        ValuePart {
            connector: None,
            glyph: None,
            text,
            narrow: None,
        }
    }
}

/// What the status bar's files total shows where its `text` does not fit
/// (DESIGN.md: Status bar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Narrow {
    /// The files total without its size, so the number of files stays
    /// whole.
    pub(crate) text: String,
    /// Both totals whole, one on each line, for the tooltip that shows
    /// while a total is shortened or left out.
    pub(crate) tip: String,
}

/// The window's title: the typed search and the product's name, as Windows
/// titles a document window, or the name alone while the search is empty or
/// Commander mode shows, because a title that named one panel's folder would be
/// wrong for the other (DESIGN.md: Commander mode's window). A window that
/// runs as administrator says so after the name: "Gozler (Admin)".
pub(crate) fn title(model: &Model) -> String {
    let strings = model.strings();
    let text = model.search_list().text().trim();
    let title = if text.is_empty() || model.mode() == Mode::Commander {
        strings.text("window.title").to_owned()
    } else {
        strings.format("window.title_search", &[text])
    };
    if model.elevated() {
        strings.format("window.title_administrator", &[&title])
    } else {
        title
    }
}

/// The sum of the known sizes, `None` when no size is known, and how many
/// items have no known size: "3.4 GB", "3.4 GB, 12 unknown", or "12
/// unknown"; the noun beside it says what is counted. It never says only
/// "unknown" (**Owner ruling**: give the part that is known and say what
/// is missing).
fn size_with_unknown(
    strings: &Strings,
    numbers: &dyn Numbers,
    known: Option<u64>,
    without_size: u64,
) -> String {
    let unknown = || strings.count("status.sizes_unknown", without_size, numbers, &[]);
    match known {
        Some(bytes) if without_size == 0 => text::bytes(strings, numbers, bytes),
        Some(bytes) => strings.format(
            "status.size_with_unknown",
            &[&text::bytes(strings, numbers, bytes), &unknown()],
        ),
        None => unknown(),
    }
}

/// The status of a selection of `count` rows, more than a command acts on.
fn too_many(strings: &Strings, numbers: &dyn Numbers, count: u64) -> String {
    strings.format(
        "status.too_many",
        &[&numbers.integer(count), &numbers.integer(SELECTION_LIMIT)],
    )
}

/// A message box's question (DESIGN.md: Feedback).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    /// The dialog's title, which names the command, as Windows' own
    /// dialogs do.
    pub(crate) title: String,
    pub(crate) instruction: String,
    pub(crate) body: QuestionBody,
    /// A line below the buttons, beside an information icon.
    pub(crate) footer: Option<String>,
    pub(crate) confirm: BoxButton,
    pub(crate) cancel: BoxButton,
    pub(crate) guard: Guard,
}

/// A button of a message box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BoxButton {
    pub(crate) caption: String,
    pub(crate) icon: Option<ButtonIcon>,
}

impl BoxButton {
    /// The button captioned with the catalogue text `key`, with its icon.
    pub(crate) fn new(strings: &Strings, key: &str) -> BoxButton {
        BoxButton {
            caption: strings.text(key).to_owned(),
            icon: ButtonIcon::of(key, false),
        }
    }
}

/// How a question guards its confirm button against an `Enter` pressed
/// without reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Guard {
    /// The confirm button is the default.
    None,
    /// Cancel is the default, because the confirm button cannot be undone,
    /// such as a permanent delete. The words carry the weight, as Fluent 2
    /// asks, so the dialog shows no icon.
    CancelFirst,
    /// Cancel is the default and a warning icon shows, because the confirm
    /// button may be regretted, such as a downgrade.
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuestionBody {
    Text(String),
    /// Lines of a label and a value, whose values the dialog lines up.
    Lines(Vec<(String, String)>),
}

/// The question for the setup the fix asks about, while it asks.
pub(crate) fn setup_question(model: &Model, numbers: &dyn Numbers) -> Option<Question> {
    let strings = model.strings();
    let (fix, setup) = model.fix().confirming()?;
    let size = text::bytes(strings, numbers, setup.size);
    let cancel = BoxButton::new(strings, "button.cancel");
    if fix == SetupFix::Download {
        return Some(Question {
            title: strings.text("fixing.install").to_owned(),
            instruction: strings.format("fixing.install_question", &[&setup.version]),
            body: QuestionBody::Text(strings.format("fixing.install_details", &[&size])),
            footer: None,
            confirm: BoxButton::new(strings, "fixing.install"),
            cancel,
            guard: Guard::None,
        });
    }
    let [title, question, confirm] = if setup.older {
        [
            "fixing.downgrade_caption",
            "fixing.downgrade_question",
            "fixing.downgrade",
        ]
    } else {
        [
            "fixing.update_caption",
            "fixing.update_question",
            "fixing.update",
        ]
    };
    Some(Question {
        title: strings.text(title).to_owned(),
        instruction: strings.format(question, &[&setup.version]),
        body: QuestionBody::Lines(vec![label_and_value(
            strings,
            "fixing.installed_version",
            gozler_core::escompat::version(),
        )]),
        footer: Some(strings.format("fixing.download_size", &[&size])),
        confirm: BoxButton::new(strings, confirm),
        cancel,
        guard: if setup.older {
            Guard::Warning
        } else {
            Guard::None
        },
    })
}

/// The question before Use local switches the service to the gozlerd.exe
/// `local` beside the window (DESIGN.md: Service fixes).
pub(crate) fn use_local_question(strings: &Strings, local: &LocalService) -> Question {
    let folder = local.program.parent().unwrap_or(&local.program);
    let installed = local
        .installed
        .as_ref()
        .map(|installed| label_and_value(strings, "fixing.installed_version", installed));
    let compatible = label_and_value(strings, "fixing.compatible_version", &local.version);
    Question {
        title: strings.text("fixing.use_local_caption").to_owned(),
        instruction: strings.text("fixing.use_local_question").to_owned(),
        body: QuestionBody::Lines(installed.into_iter().chain([compatible]).collect()),
        footer: Some(strings.format("fixing.found_in", &[&folder.display().to_string()])),
        confirm: BoxButton {
            icon: Some(ButtonIcon::Shield),
            ..BoxButton::new(strings, "fixing.switch")
        },
        cancel: BoxButton::new(strings, "button.cancel"),
        guard: Guard::None,
    }
}

/// The question before Settings' Reset all deletes `ui.json` and opens the
/// window again (DESIGN.md: Settings dialog).
pub(crate) fn reset_all_question(strings: &Strings) -> Question {
    Question {
        title: text::without_access_key(strings.text("settings.reset_all")),
        instruction: strings.text("settings.reset_all_question").to_owned(),
        body: QuestionBody::Text(strings.text("settings.reset_all_body").to_owned()),
        footer: None,
        confirm: BoxButton {
            caption: text::without_access_key(strings.text("settings.reset")),
            ..BoxButton::new(strings, "settings.reset")
        },
        cancel: BoxButton::new(strings, "button.cancel"),
        guard: Guard::CancelFirst,
    }
}

/// The question when Apply turns on the copy warning while Gozler does not
/// start at sign-in (`sign_in` off) or does not keep running after its
/// window closes (`keep_running` off): it lists those check boxes, in their
/// own words.
pub(crate) fn keep_running_question(
    strings: &Strings,
    sign_in: bool,
    keep_running: bool,
) -> Question {
    let off: Vec<String> = [
        (sign_in, "settings_general.sign_in"),
        (keep_running, "settings_general.keep_running"),
    ]
    .into_iter()
    .filter(|(on, _)| !on)
    .map(|(_, key)| text::without_access_key(strings.text(key)))
    .collect();
    Question {
        title: text::without_access_key(strings.text("settings.apply")),
        instruction: strings.text("settings_ssd_wear.question").to_owned(),
        body: QuestionBody::Text(off.join("\n")),
        footer: None,
        confirm: BoxButton::new(strings, "button.yes"),
        cancel: BoxButton::new(strings, "button.no"),
        guard: Guard::None,
    }
}

/// The question after Windows refused `folder` to a window that can start
/// again as administrator (DESIGN.md: A panel).
pub(crate) fn administrator_question(strings: &Strings, folder: &str) -> Question {
    Question {
        title: strings.text("panel.open_title").to_owned(),
        instruction: strings.format("panel.denied_question", &[folder]),
        body: QuestionBody::Text(strings.text("panel.denied_details").to_owned()),
        footer: None,
        confirm: BoxButton {
            icon: Some(ButtonIcon::Shield),
            ..BoxButton::new(strings, "button.continue")
        },
        cancel: BoxButton::new(strings, "button.cancel"),
        guard: Guard::None,
    }
}

/// The label and the value of the line `key`, such as "Installed version:
/// {0}" with `value` in place of `{0}`, for a dialog that lines up its
/// values. The label leaves out the space before the value.
fn label_and_value(strings: &Strings, key: &str, value: &str) -> (String, String) {
    let line = strings.text(key);
    let (label, after) = line.split_once("{0}").unwrap_or((line, ""));
    (label.trim_end().to_owned(), format!("{value}{after}"))
}

/// The tooltip of `fix`'s button, if it has one: Use local's names the
/// version it puts in place and, on its own line, the program it copies.
fn fix_tooltip(strings: &Strings, fix: &Fix) -> Option<String> {
    match fix {
        Fix::UseLocal(local) => Some(format!(
            "{}\r\n{}",
            strings.format("fix.use_local_tooltip", &[&local.version]),
            local.program.display()
        )),
        Fix::Repair(_) | Fix::Update | Fix::OpenServices => None,
    }
}

/// What a failure of the service means for the person (DESIGN.md: Daemon
/// failures).
pub(crate) fn failure_text(strings: &Strings, failure: &DaemonFailure) -> String {
    match failure {
        DaemonFailure::NotRunning(why) => match why {
            NotRunning::Stopped => strings.text("failure.stopped").to_owned(),
            NotRunning::Disabled => strings.text("failure.disabled").to_owned(),
            NotRunning::NotInstalled { .. } => strings.text("failure.not_installed").to_owned(),
            NotRunning::Unknown(detail) => strings.format("failure.unknown", &[detail]),
        },
        DaemonFailure::NotReady => strings.text("failure.not_ready").to_owned(),
        DaemonFailure::NotGozler => strings.text("failure.not_gozler").to_owned(),
        DaemonFailure::TooOld => strings.text("failure.too_old").to_owned(),
        DaemonFailure::Refused { detail } => strings.format("failure.refused", &[detail]),
        DaemonFailure::Unreadable { part } => strings.format("failure.unreadable", &[part]),
        DaemonFailure::Lost => strings.text("failure.lost").to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::CaptionTable;
    use crate::core::commands::menu_bar;
    use crate::core::ids::DialogId;
    use crate::core::results::Fix;
    use crate::core::settings::Mode;
    use crate::core::text::{LANGUAGES, Strings, access_key, parse_catalogue};
    use std::collections::HashSet;
    use std::path::Path;

    /// The captions that show together and that no [`CaptionTable`] holds.
    /// Pause, Resume and Continue are one button, and so are Cancel and
    /// Dismiss, so a set has one of each. The menu bar's letters count on the
    /// File operations page.
    fn sets_outside_tables() -> Vec<Vec<&'static str>> {
        let menus: Vec<&str> = (menu_bar(Mode::Commander).iter())
            .map(|menu| menu.label)
            .collect();
        let with_menus = |captions: &[&'static str]| [menus.as_slice(), captions].concat();
        let mut sets = vec![
            vec![
                "compare.save_left",
                "compare.save_left_as",
                "compare.save_right",
                "compare.save_right_as",
                "compare.save_both",
                "compare.save_both_as",
                "compare.dont_save",
            ],
            vec![
                "file_operations.delete_unseen_type",
                "file_operations.delete_button",
            ],
            with_menus(&[
                "operations_page.replace",
                "operations_page.keep_both",
                "operations_page.retry",
                "operations_page.clear_list",
                "operations_page.by_reason",
                "operations_page.by_folder",
                "operations_page.by_operation",
            ]),
            // The menu of the files that were not done.
            vec![
                "command.show_in_commander",
                "command.copy_as_path",
                "operations_page.replace",
                "operations_page.keep_both",
                "operations_page.retry",
                "operations_page.clear_list",
            ],
            // The compare window.
            vec![
                "compare.browse",
                "compare.browse_right",
                "compare.compare",
                "compare.next",
                "compare.previous",
                "compare.find",
                "compare.find_next",
                "compare.binary",
                "compare.case_sensitive",
                "compare.ignore_spaces",
                "compare.ignore_frequent",
                "compare.edit_mode_box",
                "compare.only_differences",
                "compare.extra_lines",
                "compare.stacked",
                "compare.save_button",
            ],
        ];
        for hold in [
            "file_operations.pause",
            "file_operations.resume",
            "file_operations.continue",
        ] {
            for end in ["file_operations.cancel", "file_operations.dismiss"] {
                sets.push(with_menus(&[
                    "file_operations.cancel_all",
                    hold,
                    "operations_page.run_first",
                    "operations_page.edit",
                    end,
                    "operations_page.retry",
                    "operations_page.clear_list",
                ]));
                // The menu of an operation.
                sets.push(vec![
                    hold,
                    "operations_page.run_first",
                    "operations_page.edit",
                    end,
                    "operations_page.retry",
                    "operations_page.clear_list",
                    "operations_page.run_next",
                    "operations_page.show_failures",
                    "file_operations.menu_move_up",
                    "file_operations.menu_move_down",
                ]);
            }
        }
        sets
    }

    /// An access key that two controls of a dialog share focuses the first
    /// only, and a label without one leaves its control out of reach of the
    /// keyboard (DESIGN.md: Words). Every shipped language chooses its own
    /// letters.
    #[test]
    fn every_dialog_label_has_its_own_access_key() {
        let keyed = |dialog: DialogId| CaptionTable::of(dialog).keyed;
        for language in LANGUAGES {
            let strings = Strings::load(language);
            for shown in sets_outside_tables() {
                let mut keys = HashSet::new();
                for key in &shown {
                    let caption = strings.text(key);
                    assert!(
                        access_key(caption).is_some_and(|k| keys.insert(k)),
                        "{}: {caption} has no access key, or one that another of {shown:?} has",
                        language.tag
                    );
                }
            }
            for dialog in DialogId::ALL {
                let mut keys = HashSet::new();
                let shared = CaptionTable::shares_keys_with(dialog).map_or(&[][..], keyed);
                for (_, key) in shared.iter().chain(keyed(dialog)) {
                    let caption = strings.text(key);
                    assert!(
                        access_key(caption).is_some_and(|k| keys.insert(k)),
                        "{}: {caption} in {dialog:?} has no access key, or one the dialog \
                         already uses",
                        language.tag
                    );
                }
                // The Service page shows the fix buttons that show together.
                if dialog == DialogId::SettingsService {
                    for shown in Fix::label_groups() {
                        let mut keys = keys.clone();
                        for (key, _) in shown {
                            let caption = strings.text(key);
                            assert!(
                                access_key(caption).is_some_and(|k| keys.insert(k)),
                                "{}: {caption} on the Service page has no access key, or one \
                                 the dialog already uses",
                                language.tag
                            );
                        }
                    }
                }
            }
        }
    }

    /// A key that `en.json` lacks shows its dotted name on screen, and only
    /// the code that builds that caption shows it, so a typo in a rare
    /// message reaches a person before anyone sees it.
    #[test]
    fn every_catalogue_key_in_the_code_is_in_english() {
        let entries = parse_catalogue(LANGUAGES[0].catalogue).expect("en.json parses");
        let keys: HashSet<String> = entries
            .iter()
            .flat_map(|(key, _)| {
                let base = key
                    .strip_suffix("_one")
                    .or_else(|| key.strip_suffix("_other"));
                [Some(key.clone()), base.map(str::to_owned)]
            })
            .flatten()
            .collect();
        let groups: HashSet<&str> = keys
            .iter()
            .filter_map(|key| key.split_once('.').map(|(group, _)| group))
            .collect();
        let mut missing = Vec::new();
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).expect("src is readable") {
                let path = entry.expect("src is readable").path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let code = std::fs::read_to_string(&path).expect("the source is UTF-8");
                // Every second piece between quotes is a string literal, or
                // close enough: a key has no quote, space or backslash.
                for literal in code.split('"').skip(1).step_by(2) {
                    let Some((group, name)) = literal.split_once('.') else {
                        continue;
                    };
                    let is_key = |part: &str| {
                        !part.is_empty()
                            && (part.bytes())
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    };
                    if groups.contains(group)
                        && is_key(group)
                        && is_key(name)
                        && !keys.contains(literal)
                    {
                        missing.push(format!("{}: {literal}", path.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "en.json lacks: {missing:#?}");
    }
}
