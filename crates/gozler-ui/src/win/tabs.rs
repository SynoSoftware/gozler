//! Windows' tab control (`SysTabControl32`) of the File operations page. Its
//! owner places its own controls over the control's page, so it makes the
//! tabs last: they then lie below, and the keyboard reaches them after what
//! they show, as in a property sheet.

use super::controls::{Tooltip, child, send, send_pointer, set_tab_stop};
use super::gdi::Font;
use super::notify::Notification;
use super::{Hwnd, from_rect, present, wide};
use crate::core::file_operations::page::TabLabel;
use crate::core::layout::{Px, Rect};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, EqualRgn, GetWindowRgn, HGDIOBJ, RGN_ERROR, RGN_OR,
    SetWindowRgn,
};
use windows::Win32::UI::Controls::{
    TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_GETITEMCOUNT, TCM_GETITEMRECT, TCM_INSERTITEMW,
    TCM_SETCURSEL, TCM_SETITEMSIZE, TCM_SETITEMW, TCN_SELCHANGE, TCS_FIXEDWIDTH, WC_TABCONTROLW,
};
use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
use windows::core::PWSTR;

/// How many tabs the page has.
const MOST: usize = 2;

/// A width and a height that no tab has.
const PASSING_SIZE: isize = 1 | (1 << 16);

#[derive(Clone, Copy)]
pub(crate) struct Tabs {
    control: Hwnd,
    /// Over each tab.
    tips: Tooltip,
}

impl Tabs {
    pub(crate) fn create(parent: Hwnd, id: u16) -> windows::core::Result<Tabs> {
        let control = child(
            parent,
            WC_TABCONTROLW,
            TCS_FIXEDWIDTH,
            WINDOW_EX_STYLE(0),
            id,
        )?;
        set_tab_stop(control, true);
        Ok(Tabs {
            control,
            tips: Tooltip::create_areas(control, MOST)?,
        })
    }

    pub(crate) fn hwnd(self) -> Hwnd {
        self.control
    }

    /// Makes every tab `width` wide and `height` tall, in `font`.
    pub(crate) fn set_look(self, font: &Font, width: Px, height: Px) {
        self.control.set_font(font);
        let size = (width.0 & 0xffff) | ((height.0 & 0xffff) << 16);
        present::mark_after(self.control, || {
            send(self.control, TCM_SETITEMSIZE, 0, size as isize);
        });
    }

    /// Names the tabs `labels`, in their order.
    pub(crate) fn set_labels(self, labels: &[TabLabel; MOST]) {
        let count = usize::try_from(send(self.control, TCM_GETITEMCOUNT, 0, 0)).unwrap_or(0);
        present::mark_after(self.control, || {
            for (index, label) in labels.iter().enumerate() {
                let mut text = wide(&label.caption);
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                let message = if index < count {
                    TCM_SETITEMW
                } else {
                    TCM_INSERTITEMW
                };
                // SAFETY: `item` and the text it points to outlive the call,
                // which copies them.
                unsafe { send_pointer(self.control, message, index, &raw const item) };
            }
            // A tab whose text changes keeps the old text's place. Only
            // another size makes the control centre it again.
            let size = send(self.control, TCM_SETITEMSIZE, 0, PASSING_SIZE);
            send(self.control, TCM_SETITEMSIZE, 0, size);
        });
        for (area, label) in labels.iter().enumerate() {
            self.tips.set_area(area, &label.tip);
        }
    }

    /// Puts the tab at `index` in front, which sends no notification.
    pub(crate) fn select(self, index: usize) {
        if self.selected() != Some(index) {
            present::mark_after(self.control, || {
                send(self.control, TCM_SETCURSEL, index, 0);
            });
        }
    }

    fn selected(self) -> Option<usize> {
        usize::try_from(send(self.control, TCM_GETCURSEL, 0, 0)).ok()
    }

    /// The tab that the person turned to, when `notification` says so. The
    /// control's shape follows that tab.
    pub(crate) fn turned(self, notification: &Notification) -> Option<usize> {
        let header = notification.header();
        let has_turned = header.hwndFrom == self.control.0 && header.code == TCN_SELCHANGE;
        if has_turned {
            self.cut();
        }
        has_turned.then(|| self.selected()).flatten()
    }

    /// The place of the tab at `index`; `None` when there is no such tab.
    fn place(self, index: usize) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a local that the call fills in.
        let found =
            unsafe { send_pointer(self.control, TCM_GETITEMRECT, index, &raw mut rect) } != 0;
        found.then(|| from_rect(rect))
    }

    /// Gives the tips and the control's shape the places of the tabs. The
    /// owner calls it once the control has its size: while the page opens it
    /// has none, and the control then scrolls the tab in front to its left
    /// edge.
    pub(crate) fn follow_places(self) {
        for area in 0..MOST {
            // An empty place shows no tip.
            (self.tips).place_area(area, self.place(area).unwrap_or_default());
        }
        self.cut();
    }

    /// Cuts the ground beside the tabs out of the control, so the window
    /// behind shows there. The control fills it with the light system colour,
    /// also in its dark visual style, and has no setting for it.
    fn cut(self) {
        let places: Vec<Rect> = (0..MOST).map_while(|index| self.place(index)).collect();
        let Some(first) = places.first() else {
            return;
        };
        // Windows draws the tab in front larger than its place, by the space
        // that it leaves before the first tab, and each other one short of
        // its right end by the same.
        let edge = first.x;
        let front = self.selected();
        let tabs = places.iter().enumerate().map(|(index, tab)| {
            if front == Some(index) {
                let (left, top) = (tab.x - edge, tab.y - edge);
                (left, top, tab.right() + edge, tab.bottom())
            } else {
                (tab.x, tab.y, tab.right() - edge, tab.bottom())
            }
        });
        // No window is larger, so the shape stays right at every size.
        let most = Px(i32::from(i16::MAX));
        let page = (Px(0), first.bottom(), most, most);
        // SAFETY: plain values; each region is checked before use. Windows
        // owns the shape that it takes, and every other region is deleted
        // here.
        unsafe {
            let region = |(left, top, right, bottom): (Px, Px, Px, Px)| {
                CreateRectRgn(left.0, top.0, right.0, bottom.0)
            };
            let shape = region(page);
            if shape.is_invalid() {
                return;
            }
            for tab in tabs.map(region).filter(|tab| !tab.is_invalid()) {
                CombineRgn(Some(shape), Some(shape), Some(tab), RGN_OR);
                let _ = DeleteObject(HGDIOBJ(tab.0));
            }
            // The same shape set again draws the control again for nothing.
            let known = CreateRectRgn(0, 0, 0, 0);
            let is_cut = !known.is_invalid()
                && GetWindowRgn(self.control.0, known) != RGN_ERROR
                && EqualRgn(known, shape).as_bool();
            let _ = DeleteObject(HGDIOBJ(known.0));
            if is_cut || SetWindowRgn(self.control.0, Some(shape), true) == 0 {
                let _ = DeleteObject(HGDIOBJ(shape.0));
            }
        }
    }
}
