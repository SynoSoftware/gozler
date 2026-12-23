//! The arrows of the drive cards (DESIGN.md: File operations). The owner
//! allowed Gozler to draw them, because the thin arrows of the icon font lose
//! their colour.

use super::controls::GlyphLabel;
use super::gdi::{Bitmap, Icon, averaged, drive_color};
use crate::core::drives::{Flow, State};
use crate::core::layout::Px;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use windows::Win32::Foundation::{COLORREF, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, GdiFlush, GetStockObject, HGDIOBJ, NULL_PEN, Polygon,
    SelectObject, WHITE_BRUSH,
};

/// The outlines are on a square of this many units a side.
const UNITS: i32 = 32;
/// How many times larger an arrow is drawn before it is averaged down. Every
/// corner then lies on a pixel at each scale that Windows offers.
const OVERSAMPLE: i32 = 8;

/// Up, for data that is read from the drive.
const READ: &[(i32, i32)] = &[
    (16, 1),
    (29, 15),
    (21, 15),
    (21, 31),
    (11, 31),
    (11, 15),
    (3, 15),
];
const WRITE: &[(i32, i32)] = &[
    (16, 31),
    (3, 17),
    (11, 17),
    (11, 1),
    (21, 1),
    (21, 17),
    (29, 17),
];
const BOTH: &[(i32, i32)] = &[
    (16, 0),
    (27, 11),
    (21, 11),
    (21, 21),
    (27, 21),
    (16, 32),
    (5, 21),
    (11, 21),
    (11, 11),
    (5, 11),
];

/// The pictures of the arrows, each drawn once for its shape, size and colour.
/// A control shows a picture without owning it, so the owner calls
/// [`Arrows::clear`] before it drops them, unless the controls are gone.
#[derive(Default)]
pub(crate) struct Arrows(HashMap<(Flow, i32, u32), Icon>);

impl Arrows {
    /// Shows in `control` the arrow of `flow`, `side` pixels square, in the
    /// colour of `state`.
    pub(crate) fn show(&mut self, control: GlyphLabel, flow: Flow, side: Px, state: State) {
        let color = drive_color(state);
        let icon: &Icon = match self.0.entry((flow, side.0, color.0)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => match picture(flow, side, color) {
                Some(icon) => entry.insert(icon),
                None => return control.show_icon(None),
            },
        };
        control.show_icon(Some(icon));
    }

    /// Takes the pictures out of `controls` and destroys them, after the
    /// colours or the size changed.
    pub(crate) fn clear(&mut self, controls: impl Iterator<Item = GlyphLabel>) {
        for control in controls {
            control.show_icon(None);
        }
        self.0.clear();
    }
}

/// The arrow with smooth edges; `None` when GDI fails.
fn picture(flow: Flow, side: Px, color: COLORREF) -> Option<Icon> {
    let outline = match flow {
        Flow::Read => READ,
        Flow::Write => WRITE,
        Flow::Both => BOTH,
    };
    let large = Px(side.0 * OVERSAMPLE);
    let corners: Vec<POINT> = (outline.iter())
        .map(|&(x, y)| POINT {
            x: x * large.0 / UNITS,
            y: y * large.0 / UNITS,
        })
        .collect();
    let bitmap = Bitmap::new(large)?;
    // SAFETY: the memory DC holds the bitmap only inside this block and is
    // deleted at its end; no one frees a stock object, and the pixels are read
    // after GdiFlush.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let previous = SelectObject(dc, HGDIOBJ(bitmap.handle.0));
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(WHITE_BRUSH));
        let _ = Polygon(dc, &corners);
        let _ = GdiFlush();
        SelectObject(dc, previous);
        let _ = DeleteDC(dc);
    }
    Icon::colored(&averaged(&bitmap, side, OVERSAMPLE), side, color)
}
