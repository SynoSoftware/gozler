//! A panel's folder tabs, Back and Forward (DESIGN.md: Tabs, Back and
//! Forward). `core::panel` keeps the tabs and each one's folders; these
//! handlers show them and ask it to go.

use super::MainWindow;
use super::panels::Panels;
use crate::core::commands::{Mark, MenuNode};
use crate::core::layout::{Dip, Px, Rect};
use crate::core::panel::{self, Side, TabId, Way};
use crate::core::settings::Mode;
use crate::win::notify::{ControlEvent, Notification};
use crate::win::{self, Hwnd};

/// A tab is as wide as this while its row has the room, as a browser's.
const TAB_WIDTH: Dip = Dip(160);

const NEW: u16 = 1;
const CLOSE: u16 = 2;
const CLOSE_OTHERS: u16 = 3;

impl Panels {
    /// Shows `side`'s tabs in `row`, the shown one pressed in.
    pub(super) fn show_tabs(&self, window: &MainWindow, side: Side, row: Option<Rect>) {
        let Some(row) = row else {
            return;
        };
        let c = self.panel(side);
        let (texts, shown) = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            let tabs = panel.tabs();
            let shown = panel.shown_tab();
            (
                (tabs.iter())
                    .map(|(_, folder)| panel::last_name(folder).to_owned())
                    .collect::<Vec<_>>(),
                tabs.iter().position(|(id, _)| *id == shown).unwrap_or(0),
            )
        };
        let share = Px(row.width.0 / texts.len() as i32);
        let width = TAB_WIDTH.to_px(c.list.hwnd().dpi()).min(share);
        c.tabs.set_tabs(&texts, shown, width);
    }

    /// A click on a tab.
    pub(super) fn tabs_clicked(&self, window: &MainWindow, event: ControlEvent) -> bool {
        for side in Side::BOTH {
            let c = self.panel(side);
            if let Some(id) = c.tabs.clicked(event) {
                self.activate_panel(window, side, true);
                if let Some(tab) = self.tab_at(window, side, id) {
                    self.show_tab(window, side, tab);
                }
                return true;
            }
        }
        false
    }

    /// The tab whose button has the ID `id`.
    fn tab_at(&self, window: &MainWindow, side: Side, id: u16) -> Option<TabId> {
        let model = window.model.borrow();
        let tabs = model.panels().panel(side).tabs();
        tabs.get(usize::from(id).checked_sub(1)?).map(|tab| tab.0)
    }

    /// The tooltip of a tab, its folder's full path, when `notification` asks
    /// for one.
    pub(super) fn show_tab_tip(&self, window: &MainWindow, notification: &Notification) -> bool {
        for side in Side::BOTH {
            let Some(request) = self.panel(side).tabs.tip_request(notification) else {
                continue;
            };
            let folder = request.id().and_then(|id| {
                let model = window.model.borrow();
                let tabs = model.panels().panel(side).tabs();
                let (_, folder) = tabs.get(usize::from(id).checked_sub(1)?)?;
                Some((*folder).to_owned())
            });
            if let Some(folder) = folder {
                request.set(&folder);
            }
            return true;
        }
        false
    }

    /// A right click on a tab, which shows its menu.
    pub(super) fn tabs_menu(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        notification: &Notification,
    ) -> bool {
        for side in Side::BOTH {
            let c = self.panel(side);
            if let Some(id) = c.tabs.right_clicked(notification) {
                if let Some(tab) = self.tab_at(window, side, id) {
                    self.tab_menu(window, hwnd, side, tab);
                }
                return true;
            }
        }
        false
    }

    fn tab_menu(&self, window: &MainWindow, hwnd: Hwnd, side: Side, tab: TabId) {
        let Some(point) = win::window::cursor_screen() else {
            return;
        };
        let (nodes, several) = {
            let model = window.model.borrow();
            let strings = model.strings();
            let item = |id, key| MenuNode::Item {
                id,
                text: strings.text(key).to_owned(),
                mark: Mark::None,
                glyph: None,
            };
            (
                [
                    item(NEW, "command.new_tab"),
                    MenuNode::Separator,
                    item(CLOSE, "command.close_tab"),
                    item(CLOSE_OTHERS, "panel.close_others"),
                ],
                model.panels().panel(side).has_tabs(),
            )
        };
        let states = [(CLOSE, several, false), (CLOSE_OTHERS, several, false)];
        let chosen = win::menu::Menu::track_popup(hwnd, &nodes, point, &states, None);
        match chosen {
            Some(NEW) => {
                self.activate_panel(window, side, true);
                self.new_tab(window, side, None);
            }
            Some(CLOSE) => self.close_tab(window, side, Some(tab)),
            Some(CLOSE_OTHERS) => {
                let ask = (window.model.borrow_mut().panels_mut()).close_others(side, tab);
                self.tabs_changed(window, side, ask);
            }
            _ => {}
        }
    }

    /// Fills the list of `side`'s path box, which is opening, with the
    /// folders the panel showed, the shown one marked.
    pub(super) fn list_visited(&self, window: &MainWindow, side: Side) {
        let c = self.panel(side);
        let (folders, shown) = {
            let model = window.model.borrow();
            let panel = model.panels().panel(side);
            let folders: Vec<String> = (panel.visited().into_iter()).map(str::to_owned).collect();
            let shown =
                (folders.iter()).position(|folder| panel::same_folder(folder, panel.folder()));
            (folders, shown)
        };
        c.visited.show_items(&folders, shown);
    }

    /// The list of `side`'s path box closed: goes to the folder that the
    /// person picked, or puts the shown folder's path back, which the arrow
    /// keys changed.
    pub(super) fn visited_closed(&self, window: &MainWindow, side: Side) {
        let c = self.panel(side);
        let picked = c.picked.take();
        // Another control that took the focus keeps it.
        if Hwnd::focused() == Some(c.path.hwnd()) {
            c.list.hwnd().focus();
        }
        let ask = picked
            .and_then(|folder| (window.model.borrow_mut().panels_mut()).go_visited(side, &folder));
        self.read(window, side, ask);
        self.show_panel(window, side);
    }

    pub(super) fn go_way(&self, window: &MainWindow, side: Side, way: Way) {
        let ask = window.model.borrow_mut().panels_mut().go_way(side, way);
        self.read(window, side, ask);
    }

    /// A side button of the mouse over the control `from`, or a key of the
    /// keyboard. Returns whether the panels show, which take it.
    pub(super) fn navigate(&self, window: &MainWindow, from: Hwnd, way: Way) -> bool {
        let shows_panels = {
            let model = window.model.borrow();
            model.mode() == Mode::Commander && !model.page_shown()
        };
        if !shows_panels {
            return false;
        }
        let side = (Side::BOTH.into_iter())
            .find(|side| self.panel(*side).hwnds().contains(&from))
            .or_else(|| self.panel_path(from))
            .unwrap_or_else(|| window.model.borrow().panels().active());
        self.go_way(window, side, way);
        true
    }

    /// A middle click at `point` in the window's client area closes the tab
    /// there.
    pub(super) fn middle_clicked(&self, window: &MainWindow, point: (i32, i32)) {
        for side in Side::BOTH {
            let id = self.panel(side).tabs.button_at(point);
            if let Some(tab) = id.and_then(|id| self.tab_at(window, side, id)) {
                return self.close_tab(window, side, Some(tab));
            }
        }
    }

    pub(super) fn new_tab(&self, window: &MainWindow, side: Side, folder: Option<String>) {
        let ask = (window.model.borrow_mut().panels_mut()).new_tab(side, folder);
        self.tabs_changed(window, side, ask);
    }

    /// Opens the chosen folder in a new tab.
    pub(super) fn open_tab(&self, window: &MainWindow, side: Side) {
        let folder = (window.model.borrow().panels().chosen_source(side))
            .and_then(|entries| entries.one())
            .filter(|entry| entry.is_folder);
        if let Some(folder) = folder {
            self.new_tab(window, side, Some(String::from_utf16_lossy(&folder.path)));
        }
    }

    /// Closes `tab` of `side`, or the shown one.
    pub(super) fn close_tab(&self, window: &MainWindow, side: Side, tab: Option<TabId>) {
        let ask = {
            let mut model = window.model.borrow_mut();
            let panels = model.panels_mut();
            let tab = tab.unwrap_or_else(|| panels.panel(side).shown_tab());
            panels.close_tab(side, tab)
        };
        self.tabs_changed(window, side, ask);
    }

    fn show_tab(&self, window: &MainWindow, side: Side, tab: TabId) {
        let ask = window.model.borrow_mut().panels_mut().show_tab(side, tab);
        self.tabs_changed(window, side, ask);
    }

    pub(super) fn next_tab(&self, window: &MainWindow, side: Side, backward: bool) {
        let ask = (window.model.borrow_mut().panels_mut()).next_tab(side, backward);
        self.tabs_changed(window, side, ask);
    }

    fn tabs_changed(&self, window: &MainWindow, side: Side, ask: Option<panel::ReadAsk>) {
        match ask {
            Some(ask) => self.read(window, side, Some(ask)),
            None => {
                self.show_panel(window, side);
                window.note_saved_state(self.panel(side).list.hwnd().parent());
            }
        }
    }
}
