//! A panel's Back and Forward (DESIGN.md: Back and Forward). `core::panel`
//! keeps the folders; these handlers show them and ask it to go.

use super::MainWindow;
use super::panels::Panels;
use crate::core::panel::{self, Side, Way};
use crate::core::settings::Mode;
use crate::win::Hwnd;

impl Panels {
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
    /// keyboard. Returns whether Commander mode shows, which takes it.
    pub(super) fn navigate(&self, window: &MainWindow, from: Hwnd, way: Way) -> bool {
        if window.model.borrow().mode() != Mode::Commander {
            return false;
        }
        let side = (Side::BOTH.into_iter())
            .find(|side| self.panel(*side).hwnds().contains(&from))
            .or_else(|| self.panel_path(from))
            .unwrap_or_else(|| window.model.borrow().panels().active());
        self.go_way(window, side, way);
        true
    }
}
