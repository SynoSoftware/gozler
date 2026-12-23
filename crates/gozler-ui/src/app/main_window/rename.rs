//! Commander mode's Rename (DESIGN.md: Rename): the list's own box edits the
//! focused entry's name in its row. Opening the box selects that row alone, so
//! while it is open the panel ignores the list's selection, and closing it
//! gives the list the panel's selection back.

use super::super::dialogs::{refusal_text, refuse_characters};
use super::panels::Panels;
use super::selection::{Origin, Scroll};
use super::{MainWindow, ModalStep, Selected};
use crate::core::fetch::List;
use crate::core::multi_rename::LONGEST_NAME;
use crate::core::panel::{self, Place, Side};
use crate::core::typed;
use crate::win::controls::{Balloon, Edit};
use crate::win::{self, Hwnd};
use gozler_fileops::{InUse, Rename, Request};
use std::cell::{OnceCell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Renaming {
    open: RefCell<Option<NameBox>>,
    balloon: OnceCell<Balloon>,
}

struct NameBox {
    side: Side,
    entry: Selected,
    /// `None` while the list opens the box.
    edit: Option<Edit>,
}

/// What the box holds when it opens again.
pub(super) struct Typed {
    text: String,
    selected: (usize, usize),
}

impl Typed {
    /// `name` selected without its extension.
    fn of(name: &str, is_folder: bool) -> Typed {
        Typed {
            text: name.to_owned(),
            selected: (0, panel::stem(name, is_folder).encode_utf16().count()),
        }
    }
}

/// A typed name that the entry can't have, whose message box waits until the
/// list has closed its box ([`ModalStep::NameRefused`]).
pub(super) struct NameRefused {
    side: Side,
    entry: Selected,
    typed: String,
    /// Why, for the message box.
    text: String,
}

impl Panels {
    /// The panel in whose list `control` edits a name.
    pub(super) fn name_box(&self, control: Hwnd) -> Option<Side> {
        (self.renaming.open.borrow().as_ref())
            .filter(|open| open.edit.is_some_and(|edit| edit.hwnd() == control))
            .map(|open| open.side)
    }

    pub(super) fn edits_name(&self, side: Side) -> bool {
        (self.renaming.open.borrow().as_ref()).is_some_and(|open| open.side == side)
    }

    pub(super) fn rename(&self, window: &MainWindow, side: Side) {
        let entry = window.model.borrow().panels().focused(side);
        if let Some(entry) = entry {
            self.edit_name(window, side, entry, None);
        }
    }

    /// Opens the box on `entry`'s row with `typed`, or with its name. Nothing
    /// opens when no row shows the entry any more.
    fn edit_name(&self, window: &MainWindow, side: Side, entry: Selected, typed: Option<Typed>) {
        if !self.read_selection(window, side, true) {
            return;
        }
        let row = window
            .model
            .borrow()
            .panels()
            .row_showing(side, &entry.path);
        let Some(row) = row else { return };
        let list = self.panel(side).list;
        list.hwnd().focus();
        list.set_focused(Some(row));
        (window.model.borrow_mut().panels_mut()).set_focused(side, Some(row));
        let is_typed = typed.is_some();
        let shown = typed.unwrap_or_else(|| {
            let path = String::from_utf16_lossy(&entry.path);
            Typed::of(panel::last_name(&path), entry.is_folder)
        });
        self.renaming.open.replace(Some(NameBox {
            side,
            entry,
            edit: None,
        }));
        let Some(edit) = list.edit_name(row) else {
            self.close_name_box(window, side);
            return;
        };
        if let Some(open) = self.renaming.open.borrow_mut().as_mut() {
            open.edit = Some(edit);
        }
        edit.limit_length(LONGEST_NAME);
        edit.hwnd().set_text(&shown.text);
        edit.select(shown.selected.0, shown.selected.1);
        if is_typed {
            edit.mark_typed();
        }
    }

    /// The box's text changed: characters that no name holds go, as in New
    /// folder.
    pub(super) fn name_typed(&self, window: &MainWindow, hwnd: Hwnd, control: Hwnd) {
        let edit = (self.renaming.open.borrow().as_ref())
            .and_then(|open| open.edit)
            .filter(|edit| edit.hwnd() == control);
        let Some(edit) = edit else { return };
        if refuse_characters(edit) {
            if self.renaming.balloon.get().is_none()
                && let Ok(balloon) = Balloon::create(hwnd)
            {
                let _ = self.renaming.balloon.set(balloon);
            }
            if let Some(balloon) = self.renaming.balloon.get() {
                let text = (window.model.borrow().strings())
                    .text("name.characters")
                    .to_owned();
                balloon.show(control, &text);
            }
        } else {
            self.hide_balloon();
        }
    }

    fn hide_balloon(&self) {
        if let Some(balloon) = self.renaming.balloon.get() {
            balloon.hide();
        }
    }

    /// The list closes its box, with `typed` in it unless the person left the
    /// name as it was.
    pub(super) fn name_edited(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        side: Side,
        typed: Option<String>,
    ) {
        // A box that an update of the list closed holds a half-typed name.
        let typed = typed
            .filter(|_| window.update_live() && !window.native_update_active(List::Panel(side)));
        let Some(entry) = self.close_name_box(window, side) else {
            return;
        };
        let Some(typed) = typed else { return };
        let path = String::from_utf16_lossy(&entry.path);
        let from = panel::last_name(&path);
        let chosen = {
            let model = window.model.borrow();
            let strings = model.strings();
            match typed::entry_name(&typed) {
                Ok(name) if name.is_empty() || name == from => return,
                // A name that differs only in case is the entry's own row's.
                Ok(name) => match model.panels().panel(side).shown_name(&name) {
                    Some(shown) if shown != from => {
                        Err(strings.format("new_folder.exists", &[&shown]))
                    }
                    _ => Ok(name),
                },
                Err(refusal) => Err(refusal_text(
                    &refusal,
                    strings.text("name.characters"),
                    strings.text("name.reserved"),
                )),
            }
        };
        match chosen {
            Ok(name) => self.give_name(window, side, &entry, &name),
            Err(text) => window.defer(
                hwnd,
                ModalStep::NameRefused(NameRefused {
                    side,
                    entry,
                    typed,
                    text,
                }),
            ),
        }
    }

    /// Says why the name was refused and edits it again.
    pub(super) fn show_name_refused(&self, window: &MainWindow, hwnd: Hwnd, refused: NameRefused) {
        window.error_box(hwnd, &refused.text, "file_operations.rename");
        let typed = Typed::of(&refused.typed, refused.entry.is_folder);
        self.edit_name(window, refused.side, refused.entry, Some(typed));
    }

    fn give_name(&self, window: &MainWindow, side: Side, entry: &Selected, name: &str) {
        // Never replaces an entry that took the name meanwhile.
        let request = Request::Rename {
            entries: vec![Rename::new(
                PathBuf::from(OsString::from_wide(&entry.path)),
                PathBuf::from(name),
            )],
            in_use: InUse::Fail,
        };
        let Some(id) = window.start_operation(request, None) else {
            return;
        };
        // A click that closed the box moves the focus to its own row.
        if win::window::click_held() {
            return;
        }
        let path = String::from_utf16_lossy(&entry.path);
        let mut model = window.model.borrow_mut();
        let panels = model.panels_mut();
        let selected = (panels.row_showing(side, &entry.path)).is_some_and(|row| {
            (panels.place(side).selected.iter()).any(|rows| rows.contains(&row))
        });
        panels.await_name(side, name, Some(panel::last_name(&path)), selected, id);
    }

    /// Forgets the box and gives `side`'s list its selection back. `None`
    /// when no box of `side` was open.
    fn close_name_box(&self, window: &MainWindow, side: Side) -> Option<Selected> {
        let entry = self.forget_name_box(side)?;
        let place = window.model.borrow().panels().place(side);
        if !place.selected.is_empty() {
            window.show_native_place(
                List::Panel(side),
                &cleared(&place),
                &place,
                Origin::Remap {
                    keep_action: true,
                    scroll: Scroll::Keep,
                },
            );
        }
        Some(entry)
    }

    /// Forgets the box and leaves nothing selected in `side`'s list.
    fn forget_name_box(&self, side: Side) -> Option<Selected> {
        if !self.edits_name(side) {
            return None;
        }
        // While the box is still known, so the panel ignores it.
        self.panel(side).list.deselect_all();
        self.hide_balloon();
        self.renaming.open.take().map(|open| open.entry)
    }

    /// Closes the box before `side`'s list takes rows in which the entry
    /// moves, and gives what [`Panels::resume_name_edit`] opens it with.
    pub(super) fn pause_name_edit(&self, side: Side) -> Option<(Selected, Typed)> {
        let edit = (self.renaming.open.borrow().as_ref())
            .filter(|open| open.side == side)
            .and_then(|open| open.edit)?;
        let typed = Typed {
            text: edit.text(),
            selected: edit.selection(),
        };
        let entry = self.forget_name_box(side)?;
        self.panel(side).list.cancel_name_edit();
        Some((entry, typed))
    }

    pub(super) fn resume_name_edit(
        &self,
        window: &MainWindow,
        side: Side,
        (entry, typed): (Selected, Typed),
    ) {
        self.edit_name(window, side, entry, Some(typed));
    }

    /// Renames as a click elsewhere does, before a menu's command runs.
    pub(super) fn finish_name_edit(&self) {
        let side = (self.renaming.open.borrow().as_ref()).map(|open| open.side);
        if let Some(side) = side {
            self.panel(side).list.hwnd().focus();
        }
    }
}

/// `place` with nothing selected.
pub(super) fn cleared(place: &Place) -> Place {
    Place {
        focused: place.focused,
        selected: Arc::default(),
    }
}
