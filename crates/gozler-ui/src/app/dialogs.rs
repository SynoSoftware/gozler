//! The window's dialogs. Each copies the text it shows before it opens, so
//! no model borrow is held while its modal loop runs (DESIGN.md:
//! window rule 1). `MainWindow::open_dialog` runs each, and the dialog module
//! sets its fixed captions from `core::captions::CaptionTable`; a Viewer
//! runs its own Find.

use super::main_window::MainWindow;
use super::work::{ShellTarget, Transparency};
use crate::core::captions::DialogItem;
use crate::core::commands::{Key, Keystroke};
use crate::core::ids::ControlId;
use crate::core::query::{DateRange, DateRangeError, Day, SizeRange, SizeRangeError, SizeUnit};
use crate::core::text::{Numbers, Strings};
use crate::core::typed::{self, Refusal};
use crate::core::viewer::find::Query;
use crate::win::controls::{Balloon, CheckBox, ComboBox, DropDownList, Edit};
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::gdi::Font;
use crate::win::{self, Hwnd, window};
use gozler_core::query::NameMask;
use std::cell::{Cell, OnceCell, RefCell};

/// The About Gozler dialog (DESIGN.md: C23).
pub(super) struct About<'a> {
    main: &'a MainWindow,
    version: String,
    service: String,
    company: String,
    source: String,
    surface: OnceCell<win::about::Surface>,
    transparency: RefCell<Option<Transparency>>,
}

impl<'a> About<'a> {
    /// `service_version` is the version of the service the window is
    /// connected to, if any.
    pub(super) fn new(
        main: &'a MainWindow,
        strings: &Strings,
        service_version: Option<&str>,
    ) -> About<'a> {
        About {
            main,
            version: strings.format("about.version", &[gozler_core::escompat::version()]),
            service: match service_version {
                Some(version) => strings.format("about.service", &[version]),
                None => strings.text("about.service_unknown").to_owned(),
            },
            company: format!(
                "{}\n{}",
                strings.text("about.publisher"),
                ShellTarget::Company
                    .address()
                    .trim_start_matches("https://")
            ),
            source: format!(
                "{}\n{} · {}",
                strings.text("about.source"),
                strings.text("about.source_link"),
                strings.text("about.license")
            ),
            surface: OnceCell::new(),
            transparency: RefCell::new(None),
        }
    }
}

impl DialogProc for About<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        for (id, text) in [
            (ControlId::AboutVersion, &self.version),
            (ControlId::AboutService, &self.service),
            (ControlId::AboutCompany, &self.company),
            (ControlId::AboutLink, &self.source),
        ] {
            if let Some(control) = dialog::item(dialog, id.id()) {
                control.set_text(text);
            }
        }
        match win::about::Surface::attach(dialog) {
            Ok(surface) => {
                let _ = self.surface.set(surface);
                *self.transparency.borrow_mut() = Some(Transparency::new(
                    win::wake::OpenWaker::posting(dialog, dialog::REPLY),
                ));
            }
            Err(_) => dialog::end(dialog, DialogEnd::Cancel),
        }
        Opened {
            focus: DialogItem::Cancel.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Reply => {
                if let Some(enabled) = self
                    .transparency
                    .borrow_mut()
                    .as_mut()
                    .and_then(Transparency::take)
                    && let Some(surface) = self.surface.get()
                {
                    surface.set_transparency(enabled);
                }
                true
            }
            DialogMessage::Command { id, .. } => {
                let target = match id {
                    id if id == ControlId::AboutCompany.id() => ShellTarget::Company,
                    id if id == ControlId::AboutLink.id() => ShellTarget::Repository,
                    id if id == ControlId::AboutCredits.id() => ShellTarget::Credits,
                    id if id == ControlId::AboutClose.id() => {
                        dialog::end(dialog, DialogEnd::Cancel);
                        return true;
                    }
                    _ => return false,
                };
                self.main.settings.open_link(self.main, target);
                true
            }
            DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Edited { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }

    fn closed(&self, _dialog: Hwnd) {
        if let Some(transparency) = self.transparency.borrow_mut().as_mut() {
            transparency.close();
        }
    }
}

/// The Search syntax dialog (DESIGN.md: C22): `gozler`'s search syntax, which
/// is English in every language, as the syntax itself is.
pub(super) struct SearchSyntax;

impl DialogProc for SearchSyntax {
    fn init(&self, dialog: Hwnd) -> Opened {
        let mut fonts = Vec::new();
        if let Some(text) = dialog::item(dialog, ControlId::SearchSyntaxText.id()) {
            if let Ok(font) = Font::monospace_of(text) {
                text.set_font(&font);
                fonts.push(font);
            }
            // An edit control breaks lines only at "\r\n".
            text.set_text(&gozler_core::escompat::search_syntax().replace('\n', "\r\n"));
        }
        // Close starts with the focus, so the text is not selected and
        // Enter closes the dialog.
        Opened {
            focus: DialogItem::Cancel.id(),
            fonts,
        }
    }

    fn message(&self, _dialog: Hwnd, _message: DialogMessage) -> bool {
        false
    }
}

/// The service's report (DESIGN.md: The Drives and service page): the text
/// that `gozler --status` prints, in English, as `gozler` prints it, with
/// Copy and Close.
pub(super) struct ServiceReport<'a> {
    pub(super) text: String,
    /// The main window, whose clipboard worker publishes the copy, and its
    /// window, which times the worker's retries.
    pub(super) main: &'a MainWindow,
    pub(super) window: Hwnd,
}

impl DialogProc for ServiceReport<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        let mut fonts = Vec::new();
        if let Some(text) = dialog::item(dialog, ControlId::ServiceReportText.id()) {
            // The report aligns its values in a column.
            if let Ok(font) = Font::monospace_of(text) {
                text.set_font(&font);
                fonts.push(font);
            }
            // An edit control breaks lines only at "\r\n".
            text.set_text(&self.text.replace('\n', "\r\n"));
        }
        // Close starts with the focus, so the text is not selected and
        // Enter closes the dialog.
        Opened {
            focus: DialogItem::Cancel.id(),
            fonts,
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Command { id } if id == ControlId::ServiceReportCopy.id() => {
                // The whole report, as Windows' own Copy details buttons
                // copy, selected so the person sees what was copied.
                if let Some(text) = Edit::of_dialog(dialog, ControlId::ServiceReportText.id()) {
                    text.select_all();
                    self.main.copy_text(self.window, text.selected_text());
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::Edited { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}

/// The Custom date dialog: From and To, either of which may be left open
/// (DESIGN.md: Filter pane, Dialogs).
pub(super) struct CustomDate {
    /// The range the dialog opens with.
    shown: Option<DateRange>,
    /// Where a new range starts: a week before today, because a range from
    /// today alone is what the Today choice already gives.
    week_ago: jiff::civil::Date,
    cue: String,
    not_a_date: String,
    order: String,
    balloon: OnceCell<Balloon>,
    chosen: Cell<Option<DateRange>>,
}

impl CustomDate {
    pub(super) fn new(strings: &Strings, shown: Option<DateRange>) -> CustomDate {
        let week_ago = jiff::Timestamp::now()
            .to_zoned(gozler_winfs::local_time_zone())
            .date()
            .saturating_sub(jiff::Span::new().days(7));
        CustomDate {
            shown,
            week_ago,
            cue: strings.text("custom_date.cue").to_owned(),
            not_a_date: strings.format("custom_date.not_a_date", &[&week_ago.to_string()]),
            order: strings.text("custom_date.order").to_owned(),
            balloon: OnceCell::new(),
            chosen: Cell::new(None),
        }
    }

    /// The range OK chose.
    pub(super) fn chosen(&self) -> Option<DateRange> {
        self.chosen.get()
    }

    fn read(dialog: Hwnd) -> Result<DateRange, DateRangeError> {
        let text = |id: ControlId| {
            dialog::item(dialog, id.id())
                .map(Hwnd::text)
                .unwrap_or_default()
        };
        DateRange::parse(
            &text(ControlId::CustomDateFrom),
            &text(ControlId::CustomDateTo),
        )
    }

    /// OK stays disabled while both boxes are empty (DESIGN.md: Dialogs).
    fn update_ok(dialog: Hwnd) {
        dialog::set_ok_enabled(
            dialog,
            !matches!(Self::read(dialog), Err(DateRangeError::Neither)),
        );
    }

    /// Points the balloon `text` at the box `field` and focuses it.
    fn refuse(&self, dialog: Hwnd, field: ControlId, text: &str) {
        if let Some(field) = dialog::item(dialog, field.id()) {
            field.focus();
            if let Some(balloon) = self.balloon.get() {
                balloon.show(field, text);
            }
        }
    }
}

impl DialogProc for CustomDate {
    fn init(&self, dialog: Hwnd) -> Opened {
        let range = self.shown.unwrap_or(DateRange::From(Day(self.week_ago)));
        let (from, to) = range.fields();
        for (id, text) in [
            (ControlId::CustomDateFrom, from),
            (ControlId::CustomDateTo, to),
        ] {
            if let Some(field) = Edit::of_dialog(dialog, id.id()) {
                field.set_cue(&self.cue);
                field.hwnd().set_text(&text);
            }
        }
        if let Ok(balloon) = Balloon::create(dialog) {
            let _ = self.balloon.set(balloon);
        }
        Self::update_ok(dialog);
        Opened {
            focus: ControlId::CustomDateFrom.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { .. } => {
                if let Some(balloon) = self.balloon.get() {
                    balloon.hide();
                }
                Self::update_ok(dialog);
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                match Self::read(dialog) {
                    Ok(range) => {
                        self.chosen.set(Some(range));
                        dialog::end(dialog, DialogEnd::Ok);
                    }
                    Err(DateRangeError::FromNotADate) => {
                        self.refuse(dialog, ControlId::CustomDateFrom, &self.not_a_date);
                    }
                    Err(DateRangeError::ToNotADate) => {
                        self.refuse(dialog, ControlId::CustomDateTo, &self.not_a_date);
                    }
                    Err(DateRangeError::FromAfterTo) => {
                        self.refuse(dialog, ControlId::CustomDateTo, &self.order);
                    }
                    // OK is disabled then.
                    Err(DateRangeError::Neither) => {}
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}

/// The Custom size dialog: Minimum and Maximum, either of which may stay
/// empty, in one unit (DESIGN.md: Filter pane, Dialogs).
pub(super) struct CustomSize {
    /// The range the dialog opens with.
    shown: Option<SizeRange>,
    separator: String,
    /// In [`SizeUnit::ALL`]'s order.
    units: [String; 3],
    not_a_number: String,
    order: String,
    balloon: OnceCell<Balloon>,
    chosen: Cell<Option<SizeRange>>,
}

impl CustomSize {
    pub(super) fn new(strings: &Strings, separator: &str, shown: Option<SizeRange>) -> CustomSize {
        CustomSize {
            shown,
            separator: separator.to_owned(),
            units: SizeUnit::ALL.map(|unit| strings.text(unit.label()).to_owned()),
            not_a_number: strings.format("custom_size.not_a_number", &[&format!("1{separator}5")]),
            order: strings.text("custom_size.order").to_owned(),
            balloon: OnceCell::new(),
            chosen: Cell::new(None),
        }
    }

    /// The range OK chose.
    pub(super) fn chosen(&self) -> Option<SizeRange> {
        self.chosen.get()
    }

    fn read(&self, dialog: Hwnd) -> Result<SizeRange, SizeRangeError> {
        let text = |id: ControlId| {
            dialog::item(dialog, id.id())
                .map(Hwnd::text)
                .unwrap_or_default()
        };
        let unit = DropDownList::of_dialog(dialog, ControlId::CustomSizeUnit.id())
            .and_then(DropDownList::selected)
            .and_then(|index| SizeUnit::ALL.get(index).copied())
            .unwrap_or_default();
        SizeRange::parse(
            &text(ControlId::CustomSizeMinimum),
            &text(ControlId::CustomSizeMaximum),
            unit,
            &self.separator,
        )
    }

    /// OK stays disabled while both fields are empty, as Custom date's
    /// while neither check box is on.
    fn update_ok(&self, dialog: Hwnd) {
        dialog::set_ok_enabled(
            dialog,
            !matches!(self.read(dialog), Err(SizeRangeError::Neither)),
        );
    }

    /// Points the balloon `text` at the field `field` and focuses it.
    fn refuse(&self, dialog: Hwnd, field: ControlId, text: &str) {
        if let Some(field) = dialog::item(dialog, field.id()) {
            field.focus();
            if let Some(balloon) = self.balloon.get() {
                balloon.show(field, text);
            }
        }
    }
}

impl DialogProc for CustomSize {
    fn init(&self, dialog: Hwnd) -> Opened {
        let unit = self.shown.map(|range| range.unit).unwrap_or_default();
        if let Some(range) = &self.shown {
            let (minimum, maximum) = range.fields(&self.separator);
            for (id, text) in [
                (ControlId::CustomSizeMinimum, minimum),
                (ControlId::CustomSizeMaximum, maximum),
            ] {
                if let Some(field) = dialog::item(dialog, id.id()) {
                    field.set_text(&text);
                }
            }
        }
        if let Some(units) = DropDownList::of_dialog(dialog, ControlId::CustomSizeUnit.id()) {
            let index = SizeUnit::ALL
                .iter()
                .position(|u| *u == unit)
                .expect("ALL holds every unit");
            units.set_items(&self.units, index);
        }
        if let Ok(balloon) = Balloon::create(dialog) {
            let _ = self.balloon.set(balloon);
        }
        self.update_ok(dialog);
        Opened {
            focus: ControlId::CustomSizeMinimum.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { .. } => {
                if let Some(balloon) = self.balloon.get() {
                    balloon.hide();
                }
                self.update_ok(dialog);
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                match self.read(dialog) {
                    Ok(range) => {
                        self.chosen.set(Some(range));
                        dialog::end(dialog, DialogEnd::Ok);
                    }
                    Err(SizeRangeError::MinimumNotANumber) => {
                        self.refuse(dialog, ControlId::CustomSizeMinimum, &self.not_a_number);
                    }
                    Err(SizeRangeError::MaximumNotANumber) => {
                        self.refuse(dialog, ControlId::CustomSizeMaximum, &self.not_a_number);
                    }
                    Err(SizeRangeError::MinimumAboveMaximum) => {
                        self.refuse(dialog, ControlId::CustomSizeMinimum, &self.order);
                    }
                    // OK is disabled then.
                    Err(SizeRangeError::Neither) => {}
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}

/// What a message box says about a typed name that Windows refuses.
pub(super) fn refusal_text(refusal: &Refusal, characters: &str, reserved: &str) -> String {
    match refusal {
        Refusal::Characters => characters.to_owned(),
        Refusal::Reserved(name) => reserved.replace("{0}", name),
    }
}

/// Takes out of `name` the characters that no name holds, as they are typed;
/// whether it held one, which the caller's balloon then explains, as File
/// Explorer does.
pub(super) fn refuse_characters(name: Edit) -> bool {
    let text = name.text();
    if text.chars().all(typed::allowed_in_name) {
        return false;
    }
    // The caret stays after the characters before it that are kept.
    let caret = name.selection().1;
    let units: Vec<u16> = text.encode_utf16().collect();
    let refused_before = char::decode_utf16(units[..caret.min(units.len())].iter().copied())
        .filter(|c| c.as_ref().is_ok_and(|c| !typed::allowed_in_name(*c)))
        .count();
    let kept: String = text
        .chars()
        .filter(|c| typed::allowed_in_name(*c))
        .collect();
    name.hwnd().set_text(&kept);
    let caret = caret - refused_before;
    name.select(caret, caret);
    true
}

/// Commander mode's New folder…: the new folder's name (DESIGN.md: New folder).
pub(super) struct NewFolder<'a> {
    /// The name of the panel's row that shows a name, without regard to
    /// case.
    shown_name: &'a dyn Fn(&str) -> Option<String>,
    title: String,
    characters: String,
    reserved: String,
    exists: String,
    balloon: OnceCell<Balloon>,
    chosen: RefCell<Option<String>>,
}

impl<'a> NewFolder<'a> {
    pub(super) fn new(
        strings: &Strings,
        shown_name: &'a dyn Fn(&str) -> Option<String>,
    ) -> NewFolder<'a> {
        NewFolder {
            shown_name,
            title: strings.text("file_operations.new_folder").to_owned(),
            characters: strings.text("name.characters").to_owned(),
            reserved: strings.text("name.reserved").to_owned(),
            exists: strings.text("new_folder.exists").to_owned(),
            balloon: OnceCell::new(),
            chosen: RefCell::new(None),
        }
    }

    /// The name Create chose, trimmed as Windows trims it.
    pub(super) fn chosen(&self) -> Option<String> {
        self.chosen.take()
    }

    fn name(dialog: Hwnd) -> Option<Edit> {
        Edit::of_dialog(dialog, ControlId::NewFolderName.id())
    }

    /// Create stays disabled while the box holds no name.
    fn update_ok(dialog: Hwnd) {
        let empty =
            NewFolder::name(dialog).is_none_or(|name| typed::trimmed(&name.text()).is_empty());
        dialog::set_ok_enabled(dialog, !empty);
    }
}

impl DialogProc for NewFolder<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        if let Ok(balloon) = Balloon::create(dialog) {
            let _ = self.balloon.set(balloon);
        }
        NewFolder::update_ok(dialog);
        Opened {
            focus: ControlId::NewFolderName.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { .. } => {
                if let Some(name) = NewFolder::name(dialog)
                    && refuse_characters(name)
                    && let Some(balloon) = self.balloon.get()
                {
                    balloon.show(name.hwnd(), &self.characters);
                }
                NewFolder::update_ok(dialog);
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                let Some(name) = NewFolder::name(dialog) else {
                    return true;
                };
                // A pasted name reaches here with any character.
                let text = match typed::entry_name(&name.text()) {
                    Ok(chosen) => match (self.shown_name)(&chosen) {
                        Some(shown) => self.exists.replace("{0}", &shown),
                        None => {
                            self.chosen.replace(Some(chosen));
                            dialog::end(dialog, DialogEnd::Ok);
                            return true;
                        }
                    },
                    Err(refusal) => refusal_text(&refusal, &self.characters, &self.reserved),
                };
                dialog::error_box(Some(dialog), &text, &self.title);
                name.hwnd().focus();
                name.select_all();
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}

/// Search's Delete when its selection holds rows the list does not show:
/// Delete is enabled once the person types the word, because Select all
/// reaches files they never saw (DESIGN.md: Delete).
pub(super) struct DeleteUnseen {
    text: String,
    label: String,
    word: String,
}

impl DeleteUnseen {
    /// The dialog for a delete of `count` entries.
    pub(super) fn new(strings: &Strings, numbers: &dyn Numbers, count: u64) -> DeleteUnseen {
        let word = strings
            .text("file_operations.delete_unseen_word")
            .to_owned();
        DeleteUnseen {
            text: format!(
                "{}

{}",
                strings.count("file_operations.delete_items", count, numbers, &[]),
                strings.text("file_operations.delete_unseen_body"),
            ),
            label: strings.format("file_operations.delete_unseen_type", &[&word]),
            word,
        }
    }

    /// Whether the box holds the word, without regard to case.
    fn typed(&self, dialog: Hwnd) -> bool {
        Edit::of_dialog(dialog, ControlId::DeleteUnseenWord.id())
            .is_some_and(|word| word.text().trim().to_lowercase() == self.word.to_lowercase())
    }

    fn update_ok(&self, dialog: Hwnd) {
        dialog::set_ok_enabled(dialog, self.typed(dialog));
    }
}

impl DialogProc for DeleteUnseen {
    fn init(&self, dialog: Hwnd) -> Opened {
        for (id, text) in [
            (ControlId::DeleteUnseenText, &self.text),
            (ControlId::DeleteUnseenLabel, &self.label),
        ] {
            if let Some(item) = dialog::item(dialog, id.id()) {
                item.set_text(text);
            }
        }
        self.update_ok(dialog);
        Opened {
            focus: ControlId::DeleteUnseenWord.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { .. } => {
                self.update_ok(dialog);
                true
            }
            // Checked here too, so only the typed word deletes.
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                if self.typed(dialog) {
                    dialog::end(dialog, DialogEnd::Ok);
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}

/// Commander mode's Select files… and Unselect files…: the mask that names
/// the files, whose list holds the masks typed before (DESIGN.md: Selecting
/// entries).
pub(super) struct SelectFiles {
    /// The mask the box shows first.
    text: String,
    /// The masks typed before, newest first, without the ones that
    /// `Shift+Del` removed.
    masks: RefCell<Vec<String>>,
    chosen: RefCell<Option<(String, NameMask)>>,
}

impl SelectFiles {
    pub(super) fn new(text: &str, masks: &[String]) -> SelectFiles {
        SelectFiles {
            text: text.to_owned(),
            masks: RefCell::new(masks.to_vec()),
            chosen: RefCell::new(None),
        }
    }

    /// The mask OK chose, as typed and as parsed.
    pub(super) fn chosen(&self) -> Option<(String, NameMask)> {
        self.chosen.take()
    }

    /// The masks the list holds.
    pub(super) fn masks(&self) -> Vec<String> {
        self.masks.take()
    }

    fn mask(dialog: Hwnd) -> Option<ComboBox> {
        ComboBox::of_dialog(dialog, ControlId::SelectFilesMask.id())
    }

    /// OK stays disabled while the box holds no wildcard.
    fn update_ok(dialog: Hwnd, text: Option<String>) {
        let valid = text.is_some_and(|text| NameMask::parse(&text).is_ok());
        dialog::set_ok_enabled(dialog, valid);
    }
}

impl DialogProc for SelectFiles {
    fn init(&self, dialog: Hwnd) -> Opened {
        // `Shift+Del` reaches `message` before the box cuts its text.
        window::own_keys(dialog, true);
        let mask = SelectFiles::mask(dialog);
        if let Some(mask) = mask {
            mask.set_items(&self.masks.borrow());
            mask.set_text_selected(&self.text);
        }
        SelectFiles::update_ok(dialog, mask.map(|mask| mask.hwnd().text()));
        Opened {
            focus: ControlId::SelectFilesMask.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        let mask = SelectFiles::mask(dialog);
        match message {
            DialogMessage::Edited { .. } => {
                SelectFiles::update_ok(dialog, mask.map(|mask| mask.hwnd().text()));
                true
            }
            DialogMessage::Picked { id } if id == ControlId::SelectFilesMask.id() => {
                SelectFiles::update_ok(dialog, mask.and_then(ComboBox::picked));
                true
            }
            DialogMessage::Key {
                target,
                keystroke:
                    Keystroke {
                        key: Key::Delete,
                        ctrl: false,
                        alt: false,
                        shift: true,
                    },
            } => mask.is_some_and(|mask| mask.forget(target, &mut self.masks.borrow_mut())),
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                let text = mask.map(|mask| mask.hwnd().text());
                if let Some(text) = text
                    && let Ok(mask) = NameMask::parse(&text)
                {
                    self.chosen.replace(Some((text, mask)));
                    dialog::end(dialog, DialogEnd::Ok);
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }

    fn closed(&self, dialog: Hwnd) {
        window::own_keys(dialog, false);
    }
}

/// The Viewer's Find: the text, or the bytes in hex, to look for
/// (DESIGN.md: The Viewer).
pub(super) struct ViewerFind {
    /// What the dialog shows first, and what OK chose.
    query: RefCell<Query>,
    /// Hex bytes applies, as in the Viewer; the compare window looks for
    /// text only (DESIGN.md: Compare by content).
    hex_allowed: bool,
}

impl ViewerFind {
    pub(super) fn new(query: Query) -> ViewerFind {
        ViewerFind {
            query: RefCell::new(query),
            hex_allowed: true,
        }
    }

    /// The dialog with Hex bytes cleared and disabled.
    pub(super) fn without_hex(query: Query) -> ViewerFind {
        ViewerFind {
            query: RefCell::new(Query {
                hex: false,
                ..query
            }),
            hex_allowed: false,
        }
    }

    pub(super) fn chosen(self) -> Query {
        self.query.into_inner()
    }

    fn check_box(dialog: Hwnd, id: ControlId) -> Option<CheckBox> {
        CheckBox::of_dialog(dialog, id.id())
    }

    /// The query as the controls show it.
    fn read(dialog: Hwnd) -> Query {
        let checked = |id| ViewerFind::check_box(dialog, id).is_some_and(CheckBox::is_checked);
        Query {
            text: Edit::of_dialog(dialog, ControlId::ViewerFindText.id())
                .map(Edit::text)
                .unwrap_or_default(),
            match_case: checked(ControlId::ViewerFindCase),
            whole_words: checked(ControlId::ViewerFindWords),
            hex: checked(ControlId::ViewerFindHex),
        }
    }

    /// Case and whole words do not apply to hex bytes, and OK stays
    /// disabled until there is something to look for.
    fn update(dialog: Hwnd) {
        let query = ViewerFind::read(dialog);
        for id in [ControlId::ViewerFindCase, ControlId::ViewerFindWords] {
            if let Some(check_box) = ViewerFind::check_box(dialog, id) {
                check_box.hwnd().set_enabled(!query.hex);
            }
        }
        dialog::set_ok_enabled(dialog, query.is_valid());
    }
}

impl DialogProc for ViewerFind {
    fn init(&self, dialog: Hwnd) -> Opened {
        let query = self.query.borrow();
        if let Some(text) = Edit::of_dialog(dialog, ControlId::ViewerFindText.id()) {
            text.hwnd().set_text(&query.text);
            text.select_all();
        }
        for (id, checked) in [
            (ControlId::ViewerFindCase, query.match_case),
            (ControlId::ViewerFindWords, query.whole_words),
            (ControlId::ViewerFindHex, query.hex),
        ] {
            if let Some(check_box) = ViewerFind::check_box(dialog, id) {
                check_box.set_checked(checked);
            }
        }
        if let Some(hex) = ViewerFind::check_box(dialog, ControlId::ViewerFindHex) {
            hex.hwnd().set_enabled(self.hex_allowed);
        }
        ViewerFind::update(dialog);
        Opened {
            focus: ControlId::ViewerFindText.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { .. } => {
                ViewerFind::update(dialog);
                true
            }
            DialogMessage::Command { id } if id == ControlId::ViewerFindHex.id() => {
                ViewerFind::update(dialog);
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                let query = ViewerFind::read(dialog);
                if query.is_valid() {
                    self.query.replace(query);
                    dialog::end(dialog, DialogEnd::Ok);
                }
                true
            }
            DialogMessage::Command { .. }
            | DialogMessage::LinkActivated { .. }
            | DialogMessage::DoubleClicked { .. }
            | DialogMessage::Timer { .. }
            | DialogMessage::Reply
            | DialogMessage::Tree { .. }
            | DialogMessage::RowDragged { .. }
            | DialogMessage::RowChecked { .. }
            | DialogMessage::Focus { .. }
            | DialogMessage::KeysCaptured { .. }
            | DialogMessage::Key { .. }
            | DialogMessage::ColumnClicked { .. }
            | DialogMessage::ContextMenu { .. }
            | DialogMessage::Chosen { .. }
            | DialogMessage::Picked { .. }
            | DialogMessage::Updating { .. }
            | DialogMessage::Other => false,
        }
    }
}
