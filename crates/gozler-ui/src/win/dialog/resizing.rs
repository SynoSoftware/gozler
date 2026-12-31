//! The controls of a dialog that the person can resize: each keeps its
//! distance to the dialog's edges that its [`Anchor`] names, at every size
//! and DPI.

use super::item;
use crate::core::layout::{Dpi, Px, Rect, Size};
use crate::win::{Hwnd, move_children};
use std::cell::Cell;

/// How a control follows the dialog's right and bottom edges. The default
/// keeps its place and its size.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Anchor {
    /// It moves with the right edge.
    pub(crate) right: bool,
    /// Its width grows with the dialog's.
    pub(crate) wider: bool,
    /// It moves with the bottom edge.
    pub(crate) down: bool,
    /// Its height grows with the dialog's.
    pub(crate) taller: bool,
}

/// The places of a dialog's controls as it opened, from which each resize
/// computes them.
pub(crate) struct Resizing {
    opened: Dpi,
    client: Size,
    minimum: Size,
    controls: Vec<(Hwnd, Rect, Anchor)>,
    /// The DPI that the dialog has now.
    dpi: Cell<Dpi>,
}

impl Resizing {
    /// Reads the places of `controls`, given by their IDs, in `dialog`,
    /// which the person can make no smaller than `minimum`, its whole size
    /// in pixels at its present DPI.
    pub(crate) fn new(dialog: Hwnd, minimum: Size, controls: &[(u16, Anchor)]) -> Resizing {
        let dpi = dialog.dpi();
        Resizing {
            opened: dpi,
            client: dialog.client_size(),
            minimum,
            controls: (controls.iter())
                .filter_map(|&(id, anchor)| {
                    item(dialog, id).map(|control| (control, control.rect_in(dialog), anchor))
                })
                .collect(),
            dpi: Cell::new(dpi),
        }
    }

    pub(crate) fn minimum_size(&self) -> Size {
        let scale = |px: Px| px.rescale(self.opened, self.dpi.get());
        Size {
            width: scale(self.minimum.width),
            height: scale(self.minimum.height),
        }
    }

    /// Places the controls for the size and the DPI that `dialog` has now.
    pub(crate) fn resized(&self, dialog: Hwnd) {
        let dpi = dialog.dpi();
        self.dpi.set(dpi);
        let scale = |px: Px| px.rescale(self.opened, dpi);
        let size = dialog.client_size();
        let dx = size.width - scale(self.client.width);
        let dy = size.height - scale(self.client.height);
        let by = |follows: bool, change: Px| if follows { change } else { Px(0) };
        let moves: Vec<(Hwnd, Rect)> = (self.controls.iter())
            .map(|&(control, rect, anchor)| {
                let rect = Rect {
                    x: scale(rect.x) + by(anchor.right, dx),
                    y: scale(rect.y) + by(anchor.down, dy),
                    width: scale(rect.width) + by(anchor.wider, dx),
                    height: scale(rect.height) + by(anchor.taller, dy),
                };
                (control, rect)
            })
            .collect();
        move_children(&moves);
    }
}
