//! The grounds of the drive cards (DESIGN.md: The drive cards). The owner asked
//! for round corners, which a static control has no setting for, so it shows a
//! picture of them.

use super::Hwnd;
use super::controls::{child, send};
use super::gdi::{Bitmap, CORNER, coverage, system_color};
use crate::core::layout::{Px, Size};
use std::cell::RefCell;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{COLOR_3DLIGHT, COLOR_BTNFACE, COLOR_WINDOW, SYS_COLOR_INDEX};
use windows::Win32::UI::WindowsAndMessaging::{IMAGE_BITMAP, STM_SETIMAGE, WINDOW_EX_STYLE};
use windows::core::w;

/// The ground of one card, in the window's colour inside a thin frame.
pub(crate) struct Ground {
    control: Hwnd,
    /// What the control shows without owning it.
    picture: RefCell<Option<(Size, Bitmap)>>,
}

impl Ground {
    pub(crate) fn create(parent: Hwnd) -> windows::core::Result<Ground> {
        const SS_BITMAP: u32 = 0xE;
        // Without it the control takes the size of its picture.
        const SS_CENTERIMAGE: u32 = 0x200;
        let style = SS_BITMAP | SS_CENTERIMAGE;
        Ok(Ground {
            control: child(parent, w!("STATIC"), style, WINDOW_EX_STYLE(0), 0)?,
            picture: RefCell::default(),
        })
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.control
    }

    /// Draws the ground for a card of `size`, unless it shows it already.
    pub(crate) fn show(&self, size: Size) {
        let is_shown = |(known, _): &(Size, Bitmap)| *known == size;
        if !self.picture.borrow().as_ref().is_some_and(is_shown) {
            let corner = CORNER.to_px(self.control.dpi());
            self.set(picture(size, corner).map(|picture| (size, picture)));
        }
    }

    /// Lets go of the picture, after the colours or the DPI changed.
    pub(crate) fn clear(&self) {
        self.set(None);
    }

    /// The picture before goes once the control shows the new one.
    fn set(&self, picture: Option<(Size, Bitmap)>) {
        let handle = (picture.as_ref()).map_or(0, |(_, picture)| picture.handle.0 as isize);
        super::present::mark_after(self.control, || {
            send(self.control, STM_SETIMAGE, IMAGE_BITMAP.0 as usize, handle)
        });
        self.picture.replace(picture);
    }
}

/// `None` when GDI fails. The alpha of every pixel stays 0, because a static
/// control copies a picture that has any, and nothing would free the copy.
fn picture(size: Size, corner: Px) -> Option<Bitmap> {
    let [page, line, ground] = [COLOR_BTNFACE, COLOR_3DLIGHT, COLOR_WINDOW].map(channels);
    let mut picture = Bitmap::of_size(size)?;
    let width = usize::try_from(size.width.0)
        .ok()
        .filter(|&width| width > 0)?;
    // The card, and what lies inside its frame.
    let [card, inside] = [0, 1].map(|inset| RECT {
        left: inset,
        top: inset,
        right: size.width.0 - inset,
        bottom: size.height.0 - inset,
    });
    for (y, row) in (0..).zip(picture.pixels_mut().chunks_exact_mut(width)) {
        for (x, pixel) in (0..).zip(row) {
            let frame = coverage(card, corner.0, x, y);
            let fill = coverage(inside, corner.0 - 1, x, y);
            *pixel = (0..3).fold(0, |all, at| {
                let edge = page[at] + (line[at] - page[at]) * frame;
                let color = edge + (ground[at] - edge) * fill;
                (all << 8) | color.round() as u32
            });
        }
    }
    Some(picture)
}

/// The red, the green and the blue of a system colour.
fn channels(index: SYS_COLOR_INDEX) -> [f64; 3] {
    let color = system_color(index).0;
    [0, 8, 16].map(|shift| f64::from((color >> shift) & 0xff))
}
