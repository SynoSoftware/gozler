//! The favorites (DESIGN.md: Favorites): the menu that `Ctrl+D` opens, their
//! items in the drive menu, and the dialog that edits their list.

use super::MainWindow;
use super::panels::Panels;
use crate::core::captions::DialogItem;
use crate::core::commands::{Mark, MenuNode};
use crate::core::favorites::Favorites;
use crate::core::ids::{ControlId, DialogId};
use crate::core::panel::Side;
use crate::core::text::Strings;
use crate::win::Hwnd;
use crate::win::controls::ReportList;
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::menu::Menu;
use std::cell::{Cell, RefCell};

const TOGGLE: u16 = 1;
const EDIT: u16 = 2;
/// A favorite's item ID is this plus its place in the list.
pub(super) const FAVORITE_IDS: u16 = 0x940;

/// The menu items of `favorites`; `1` to `9` and `0` choose the first ten.
pub(super) fn items(favorites: &Favorites) -> Vec<MenuNode> {
    (favorites.as_slice().iter().zip(FAVORITE_IDS..))
        .map(|(favorite, id)| {
            let name = favorite.name.replace('&', "&&");
            let place = id - FAVORITE_IDS + 1;
            MenuNode::Item {
                id,
                text: match place {
                    1..=10 => format!("&{}  {name}", place % 10),
                    _ => name,
                },
                mark: Mark::None,
                glyph: None,
            }
        })
        .collect()
}

impl Panels {
    /// The active panel's favorites menu, under its path box or search box.
    pub(super) fn favorites_menu(&self, window: &MainWindow, hwnd: Hwnd) {
        let side = window.model.borrow().panels().active();
        let c = self.panel(side);
        let (nodes, states, mut favorites, folder) = {
            let model = window.model.borrow();
            let strings = model.strings();
            let panel = model.panels().panel(side);
            let folder = panel.folder().to_owned();
            let favorites = model.favorites().clone();
            let toggle = if favorites.contains(&folder) {
                "favorites.remove_folder"
            } else {
                "favorites.add_folder"
            };
            let mut nodes = items(&favorites);
            if !nodes.is_empty() {
                nodes.push(MenuNode::Separator);
            }
            nodes.extend(
                [(TOGGLE, toggle), (EDIT, "favorites.edit")].map(|(id, key)| MenuNode::Item {
                    id,
                    text: strings.text(key).to_owned(),
                    mark: Mark::None,
                    glyph: None,
                }),
            );
            let shows_folder = panel.search().is_none() && !folder.is_empty();
            let states = [
                (TOGGLE, shows_folder, false),
                (EDIT, !favorites.is_empty(), false),
            ];
            (nodes, states, favorites, folder)
        };
        let above = match c.kind.get() {
            Some(_) => c.search.hwnd(),
            None => c.visited.hwnd(),
        };
        let above = above.screen_rect();
        let point = (above.x.0, above.bottom().0);
        let chosen = Menu::track_popup(hwnd, &nodes, point, &states, None);
        c.list.hwnd().focus();
        match chosen {
            Some(TOGGLE) => {
                favorites.toggle(&folder);
                window.save_favorites(hwnd, favorites);
            }
            Some(EDIT) => window.edit_favorites(hwnd, favorites),
            Some(id) => self.open_favorite(window, side, &favorites, id),
            None => {}
        }
    }

    /// Opens in `side` the favorite whose menu item is `id`.
    pub(super) fn open_favorite(
        &self,
        window: &MainWindow,
        side: Side,
        favorites: &Favorites,
        id: u16,
    ) {
        let favorite = (id.checked_sub(FAVORITE_IDS))
            .and_then(|place| favorites.as_slice().get(usize::from(place)));
        let ask = favorite.map(|favorite| {
            (window.model.borrow_mut().panels_mut()).go(side, favorite.folder.clone(), None)
        });
        self.read(window, side, ask);
    }
}

impl MainWindow {
    fn save_favorites(&self, hwnd: Hwnd, favorites: Favorites) {
        let accepted = self.model.borrow_mut().save_favorites(favorites);
        self.apply(hwnd, accepted);
    }

    fn edit_favorites(&self, hwnd: Hwnd, favorites: Favorites) {
        let state = EditFavorites {
            strings: self.model.borrow().strings().clone(),
            favorites: RefCell::new(favorites),
            filling: Cell::new(false),
        };
        if self.open_dialog(hwnd, DialogId::Favorites, &state) == Some(DialogEnd::Ok) {
            self.save_favorites(hwnd, state.favorites.into_inner());
        }
    }
}

/// The Favorites dialog, which edits its own copy of the list.
struct EditFavorites {
    strings: Strings,
    favorites: RefCell<Favorites>,
    /// Whether the dialog is setting the rows, whose notifications then
    /// change nothing.
    filling: Cell<bool>,
}

impl EditFavorites {
    fn list(dialog: Hwnd) -> Option<ReportList> {
        ReportList::of_dialog(dialog, ControlId::FavoritesList.id())
    }

    fn fill(&self, dialog: Hwnd, selected: usize) {
        let rows: Vec<[String; 2]> = (self.favorites.borrow().as_slice().iter())
            .map(|favorite| [favorite.name.clone(), favorite.folder.clone()])
            .collect();
        if let Some(list) = Self::list(dialog) {
            self.filling.set(true);
            list.set_rows(&rows, Some(selected));
            self.filling.set(false);
        }
        self.update_buttons(dialog);
    }

    fn update_buttons(&self, dialog: Hwnd) {
        let Some(list) = Self::list(dialog) else {
            return;
        };
        let selected = list.selected();
        let count = self.favorites.borrow().as_slice().len();
        for (button, enabled) in [
            (ControlId::FavoritesRename, selected.is_some()),
            (ControlId::FavoritesRemove, selected.is_some()),
            (ControlId::FavoritesUp, selected.is_some_and(|row| row > 0)),
            (
                ControlId::FavoritesDown,
                selected.is_some_and(|row| row + 1 < count),
            ),
        ] {
            if let Some(button) = dialog::item(dialog, button.id()) {
                // A disabled button keeps the focus but takes no key.
                if !enabled && Hwnd::focused() == Some(button) {
                    list.focus();
                }
                button.set_enabled(enabled);
            }
        }
    }

    /// Runs the button `id` on the selected row; `false` for OK and Cancel.
    fn run(&self, dialog: Hwnd, id: u16) -> bool {
        let is = |control: ControlId| id == control.id();
        let up = is(ControlId::FavoritesUp);
        let moves = up || is(ControlId::FavoritesDown);
        let removes = is(ControlId::FavoritesRemove);
        if !(moves || removes || is(ControlId::FavoritesRename)) {
            return false;
        }
        let Some(list) = Self::list(dialog) else {
            return true;
        };
        let Some(row) = list.selected() else {
            return true;
        };
        if moves {
            let to = if up { row.saturating_sub(1) } else { row + 1 };
            self.favorites.borrow_mut().swap(row, to);
            self.fill(dialog, to);
        } else if removes {
            self.favorites.borrow_mut().remove(row);
            let last = self.favorites.borrow().as_slice().len().saturating_sub(1);
            self.fill(dialog, row.min(last));
        } else {
            list.edit_name(row);
        }
        true
    }
}

impl DialogProc for EditFavorites {
    fn init(&self, dialog: Hwnd) -> Opened {
        if let Some(list) = Self::list(dialog) {
            list.set_columns(&[
                (self.strings.text("favorites.name"), 35, false),
                (self.strings.text("favorites.folder"), 65, false),
            ]);
            list.allow_name_edits();
        }
        self.fill(dialog, 0);
        Opened {
            focus: ControlId::FavoritesList.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            // `Enter` and `Esc` in the box that edits a name end the edit,
            // not the dialog.
            DialogMessage::Command { id }
                if (id == DialogItem::Ok.id() || id == DialogItem::Cancel.id())
                    && Self::list(dialog).is_some_and(ReportList::edits_name) =>
            {
                if let Some(list) = Self::list(dialog) {
                    list.end_name_edit(id == DialogItem::Ok.id());
                }
                true
            }
            DialogMessage::Command { id } => self.run(dialog, id),
            DialogMessage::Edited { id } if id == ControlId::FavoritesList.id() => {
                if !self.filling.get() {
                    self.update_buttons(dialog);
                }
                true
            }
            _ => false,
        }
    }

    fn name_edited(&self, _id: u16, row: usize, name: String) -> bool {
        self.favorites.borrow_mut().rename(row, name)
    }
}
