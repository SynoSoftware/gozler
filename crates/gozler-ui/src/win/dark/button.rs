//! Check boxes, option buttons and group boxes while dark under
//! [`Styles::Partial`](super::Styles::Partial), whose visual style holds no
//! light text for them: the visual style draws the box, the circle and the
//! outline, and this module the text. The button stays Windows': its state,
//! its keyboard and its accessibility.

use super::{Palette, brush, partial_palette};
use crate::core::layout::{Dpi, Px};
use crate::win::Hwnd;
use crate::win::gdi::{Font, draw_text, paint_buffered};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DT_CALCRECT, DT_HIDEPREFIX, DT_SINGLELINE, DT_VCENTER, DrawFocusRect, EndPaint,
    ExcludeClipRect, FillRect, HBRUSH, HDC, HGDIOBJ, InvalidateRect, PAINTSTRUCT, RestoreDC,
    SaveDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::{
    BP_CHECKBOX, BP_GROUPBOX, BP_RADIOBUTTON, BST_CHECKED, BST_HOT, BUTTONPARTS,
    CBS_UNCHECKEDNORMAL, CloseThemeData, DrawThemeBackground, GBS_DISABLED, GBS_NORMAL,
    GetThemePartSize, HTHEME, OpenThemeData, TS_DRAW,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETSTATE, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON, BS_CHECKBOX, BS_GROUPBOX, BS_RADIOBUTTON,
    BS_TYPEMASK, BST_FOCUS, BST_PUSHED, GWL_STYLE, GetWindowLongPtrW, SendMessageW, UISF_HIDEACCEL,
    UISF_HIDEFOCUS, WM_CTLCOLORSTATIC, WM_ENABLE, WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT,
    WM_QUERYUISTATE, WM_UPDATEUISTATE,
};
use windows::core::w;

/// The part of the visual style that `button` is, or `None` for a push
/// button, whose text Windows draws light.
fn part(button: Hwnd) -> Option<BUTTONPARTS> {
    // SAFETY: plain values; a stale handle gives 0.
    let style = unsafe { GetWindowLongPtrW(button.0, GWL_STYLE) } as i32;
    match style & BS_TYPEMASK {
        BS_CHECKBOX | BS_AUTOCHECKBOX => Some(BP_CHECKBOX),
        BS_RADIOBUTTON | BS_AUTORADIOBUTTON => Some(BP_RADIOBUTTON),
        BS_GROUPBOX => Some(BP_GROUPBOX),
        _ => None,
    }
}

/// Has `button` draw its text light while dark, if Windows would draw it
/// black.
pub(super) fn paint_text(button: Hwnd) {
    if part(button).is_some() {
        // SAFETY: this thread owns the button; the stateless subclass
        // removes itself at WM_NCDESTROY, and setting it again only
        // replaces it.
        let _ = unsafe { SetWindowSubclass(button.0, Some(procedure), 0, 0) };
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let button = Hwnd(hwnd);
    if let (Some(palette), Some(part)) = (partial_palette(), part(button)) {
        match message {
            WM_PAINT if paint(button, part, palette) => return LRESULT(0),
            // The paint fills a check box's ground itself. A group box lies
            // behind other controls and keeps Windows' answer.
            WM_ERASEBKGND if part != BP_GROUPBOX => return LRESULT(1),
            WM_ENABLE | WM_UPDATEUISTATE => {
                // SAFETY: the parameters are the ones Windows passed; the
                // rest are plain values.
                return unsafe {
                    let answer = DefSubclassProc(hwnd, message, wparam, lparam);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    answer
                };
            }
            _ => {}
        }
    }
    if message == WM_NCDESTROY {
        // SAFETY: the button gets no message after this one.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(procedure), 0) };
    }
    // SAFETY: the parameters are the ones Windows passed.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// Answers `button`'s `WM_PAINT`; false when there is no visual style to
/// draw its box with, so Windows paints it all.
fn paint(button: Hwnd, part: BUTTONPARTS, palette: Palette) -> bool {
    // SAFETY: plain values; the button's own dark style answers for the
    // class, at the button's DPI.
    let theme = unsafe { OpenThemeData(Some(button.0), w!("Button")) };
    if theme.0 == 0 {
        return false;
    }
    let painter = Painter {
        button,
        theme,
        palette,
    };
    if part == BP_GROUPBOX {
        // Without a buffer, which would cover the controls inside the box.
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: BeginPaint and EndPaint pair on one window and structure.
        unsafe {
            let dc = BeginPaint(button.0, &mut paint);
            painter.group(dc);
            let _ = EndPaint(button.0, &paint);
        }
    } else {
        paint_buffered(button, |dc| painter.choice(dc, part));
    }
    // SAFETY: opened above, and nothing uses it after.
    let _ = unsafe { CloseThemeData(theme) };
    true
}

struct Painter {
    button: Hwnd,
    theme: HTHEME,
    palette: Palette,
}

impl Painter {
    /// A check box or an option button: the ground, the box, the text
    /// beside it and the focus rectangle around the text.
    fn choice(&self, dc: HDC, part: BUTTONPARTS) {
        let size = self.button.client_size();
        let client = RECT {
            left: 0,
            top: 0,
            right: size.width.0,
            bottom: size.height.0,
        };
        let state = self.ask(BM_GETSTATE);
        // Both parts number their states so: four looks unchecked, then
        // the same four checked.
        let look = if !self.button.is_enabled() {
            3
        } else if state & BST_PUSHED != 0 {
            2
        } else {
            i32::from(state & BST_HOT != 0)
        };
        let checked = if state & BST_CHECKED.0 != 0 { 4 } else { 0 };
        let look = CBS_UNCHECKEDNORMAL.0 + look + checked;
        // SAFETY: the caller's DC for the paint, the open theme, and locals
        // that outlive each call.
        let glyph = unsafe {
            FillRect(dc, &client, self.ground(dc));
            let glyph = GetThemePartSize(self.theme, Some(dc), part.0, look, None, TS_DRAW)
                .unwrap_or_default();
            let top = (client.bottom - glyph.cy) / 2;
            let place = RECT {
                left: 0,
                top,
                right: glyph.cx,
                bottom: top + glyph.cy,
            };
            let _ = DrawThemeBackground(self.theme, dc, part.0, look, &place, None);
            glyph
        };
        let mut text = RECT {
            left: glyph.cx + self.scaled(3),
            ..client
        };
        let hidden = self.ask(WM_QUERYUISTATE);
        self.with_text(dc, |caption| {
            let mut measured = text;
            draw_text(dc, caption, &mut measured, DT_SINGLELINE | DT_CALCRECT);
            let mut flags = DT_SINGLELINE | DT_VCENTER;
            if hidden & UISF_HIDEACCEL != 0 {
                flags |= DT_HIDEPREFIX;
            }
            draw_text(dc, caption, &mut text, flags);
            if state & BST_FOCUS != 0 && hidden & UISF_HIDEFOCUS == 0 {
                let height = measured.bottom - measured.top;
                let top = (client.bottom - height) / 2;
                let around = RECT {
                    left: text.left - 1,
                    top: top.max(0),
                    right: (measured.right + 1).min(client.right),
                    bottom: (top + height).min(client.bottom),
                };
                // SAFETY: the caller's DC and a local.
                let _ = unsafe { DrawFocusRect(dc, &around) };
            }
        });
    }

    /// A group box: Windows' outline, broken by the title as Windows breaks
    /// it. It fills only the title's ground, because other controls lie
    /// inside the outline.
    fn group(&self, dc: HDC) {
        let size = self.button.client_size();
        let hidden = self.ask(WM_QUERYUISTATE);
        self.with_text(dc, |caption| {
            let left = self.scaled(9);
            let mut title = RECT {
                left,
                right: left,
                ..Default::default()
            };
            draw_text(dc, caption, &mut title, DT_SINGLELINE | DT_CALCRECT);
            let gap = if caption.is_empty() {
                0
            } else {
                self.scaled(2)
            };
            let cleared = RECT {
                left: title.left - gap,
                right: title.right + gap,
                ..title
            };
            let outline = RECT {
                left: 0,
                top: title.bottom / 2,
                right: size.width.0,
                bottom: size.height.0,
            };
            let state = if self.button.is_enabled() {
                GBS_NORMAL
            } else {
                GBS_DISABLED
            };
            // SAFETY: the caller's DC, whose clip RestoreDC gives back, the
            // open theme, and locals that outlive each call.
            unsafe {
                let saved = SaveDC(dc);
                ExcludeClipRect(dc, cleared.left, cleared.top, cleared.right, cleared.bottom);
                let _ = DrawThemeBackground(self.theme, dc, BP_GROUPBOX.0, state.0, &outline, None);
                let _ = RestoreDC(dc, saved);
                FillRect(dc, &cleared, self.ground(dc));
            }
            self.set_text_colour(dc);
            let mut flags = DT_SINGLELINE;
            if hidden & UISF_HIDEACCEL != 0 {
                flags |= DT_HIDEPREFIX;
            }
            draw_text(dc, caption, &mut title, flags);
        });
    }

    /// Runs `draw` with the button's caption, while `dc` holds its font and
    /// the text's colour.
    fn with_text(&self, dc: HDC, draw: impl FnOnce(&str)) {
        let font = Font::of(self.button).ok();
        // SAFETY: the font is selected back out before it is dropped.
        let previous = font
            .as_ref()
            .map(|font| unsafe { SelectObject(dc, HGDIOBJ(font.handle().0)) });
        self.set_text_colour(dc);
        draw(&self.button.text());
        if let Some(previous) = previous {
            // SAFETY: as above.
            unsafe { SelectObject(dc, previous) };
        }
    }

    /// The text's colour, which [`Self::ground`] replaces with the parent's.
    fn set_text_colour(&self, dc: HDC) {
        let colour = if self.button.is_enabled() {
            self.palette.text
        } else {
            self.palette.gray
        };
        // SAFETY: plain values on the caller's DC.
        unsafe {
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, colour);
        }
    }

    /// The ground that the button's parent gives it, as Windows asks for it.
    fn ground(&self, dc: HDC) -> HBRUSH {
        // SAFETY: the message's documented parameters; the parent answers
        // with a brush that it keeps.
        let answer = unsafe {
            SendMessageW(
                self.button.parent().0,
                WM_CTLCOLORSTATIC,
                Some(WPARAM(dc.0 as usize)),
                Some(LPARAM(self.button.0.0 as isize)),
            )
        };
        if answer.0 == 0 {
            brush(self.palette.window)
        } else {
            HBRUSH(answer.0 as *mut _)
        }
    }

    /// The button's answer to `message`, which has no parameters and
    /// answers with flags.
    fn ask(&self, message: u32) -> u32 {
        crate::win::controls::send(self.button, message, 0, 0) as u32
    }

    /// `pixels` at 96 DPI, at the button's DPI.
    fn scaled(&self, pixels: i32) -> i32 {
        Px(pixels)
            .rescale(Dpi::new(96).expect("96 is not zero"), self.button.dpi())
            .0
    }
}
