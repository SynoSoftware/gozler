//! The window's Win32 layer: every `unsafe` block of `gozler-ui` is in this
//! module, each the smallest that needs it and behind a safe function
//! (DESIGN.md: Where the unsafe lives). It decides nothing:
//! `core` decides, and `app` turns messages into calls on both.
//!
//! A handle is a plain value here. A Win32 call on a stale handle fails or
//! does nothing, so a safe wrapper over one is sound.

pub(crate) mod about;
pub(crate) mod accounts;
pub(crate) mod clipboard;
pub(crate) mod compare;
pub(crate) mod controls;
pub(crate) mod dark;
pub(crate) mod dialog;
pub(crate) mod drive_arrow;
pub(crate) mod drive_ground;
pub(crate) mod drop_target;
pub(crate) mod file_operations;
pub(crate) mod folder;
pub(crate) mod gdi;
pub(crate) mod instance;
pub(crate) mod keys;
pub(crate) mod locale;
pub(crate) mod menu;
pub(crate) mod notify;
mod painting;
pub(crate) mod pairing;
pub(crate) mod pane;
pub(crate) mod present;
pub(crate) mod programs;
pub(crate) mod shell;
pub(crate) mod shortcut;
pub(crate) mod status_transfer;
pub(crate) mod tabs;
pub(crate) mod toolbar;
pub(crate) mod tray;
pub(crate) mod update;
pub(crate) mod viewer;
pub(crate) mod wake;
pub(crate) mod watchdog;
pub(crate) mod window;
pub(crate) mod work;

use crate::core::layout::{Px, Rect, Size};
use crate::core::settings::Placement;
use gozler_winfs::WinError;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, MapWindowPoints, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE,
    RedrawWindow,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, INPUT, INPUT_0, INPUT_MOUSE, IsWindowEnabled, MOUSEINPUT, SendInput, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, DeferWindowPos, DestroyWindow, EndDeferWindowPos, EnumThreadWindows,
    FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GWL_EXSTYLE, GWL_STYLE,
    GetClassNameW, GetClientRect, GetParent, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsChild, IsIconic, IsWindowVisible, PostMessageW,
    SET_WINDOW_POS_FLAGS, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWDEFAULT, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOMOVE,
    SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow,
    SetWindowPos, SetWindowTextW, ShowWindow, UIS_CLEAR, UISF_HIDEFOCUS, WINDOW_EX_STYLE,
    WINDOW_STYLE, WINDOWPLACEMENT, WM_CHANGEUISTATE, WPF_RESTORETOMAXIMIZED, WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING};

/// A window handle that does not own its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hwnd(HWND);

/// A NUL-terminated UTF-16 copy of `text`.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.x.0,
        top: rect.y.0,
        right: rect.right().0,
        bottom: rect.bottom().0,
    }
}

fn from_rect(rect: RECT) -> Rect {
    Rect {
        x: Px(rect.left),
        y: Px(rect.top),
        width: Px(rect.right - rect.left),
        height: Px(rect.bottom - rect.top),
    }
}

impl Hwnd {
    pub(crate) fn set_text(self, text: &str) {
        if self.text() == text {
            return;
        }
        present::mark_after(self, || {
            // SAFETY: the text is a NUL-terminated copy that outlives the call.
            let _ = unsafe { SetWindowTextW(self.0, &HSTRING::from(text)) };
        });
    }

    pub(crate) fn text(self) -> String {
        String::from_utf16_lossy(&self.text_units())
    }

    /// The text as UTF-16 units, which an edit control's positions count.
    pub(crate) fn text_units(self) -> Vec<u16> {
        // SAFETY: plain values.
        let length = usize::try_from(unsafe { GetWindowTextLengthW(self.0) }).unwrap_or(0);
        let mut buffer = vec![0u16; length + 1];
        // SAFETY: the call writes at most the buffer's length.
        let copied = unsafe { GetWindowTextW(self.0, &mut buffer) };
        // A SysLink also counts the NUL that ends its text. With the NUL the
        // text equals no text it is compared with, so each setter that
        // checks for a change would set it and paint it again.
        buffer.truncate(usize::try_from(copied).unwrap_or(0).min(length));
        buffer
    }

    pub(crate) fn client_size(self) -> Size {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a local the call fills in.
        let _ = unsafe { GetClientRect(self.0, &mut rect) };
        let rect = from_rect(rect);
        Size {
            width: rect.width,
            height: rect.height,
        }
    }

    /// Moves and sizes the window, in its parent's client coordinates for
    /// a control and in screen coordinates for a top-level window.
    pub(crate) fn set_rect(self, rect: Rect) {
        self.position(rect, SWP_NOZORDER | SWP_NOACTIVATE);
    }

    fn position(self, rect: Rect, flags: SET_WINDOW_POS_FLAGS) {
        // SAFETY: plain values; a stale handle only fails.
        let _ = unsafe {
            SetWindowPos(
                self.0,
                None,
                rect.x.0,
                rect.y.0,
                rect.width.0,
                rect.height.0,
                flags,
            )
        };
    }

    /// Shows or hides a control without activating it, as
    /// [`place_children`] does. A control already shown or hidden is left
    /// alone, because a show or hide takes the window manager's lock even
    /// when nothing changes, and layout calls this for every control on
    /// each resize.
    pub(crate) fn set_visible(self, visible: bool) {
        place_children(&[], &[(self, visible)]);
    }

    /// Whether the window's class is `class`, such as "#32770", a dialog's,
    /// which a page of a dialog has.
    fn is_class(self, class: &str) -> bool {
        let mut name = [0u16; 32];
        // SAFETY: `name` is a local whose length the call is given.
        let length = unsafe { GetClassNameW(self.0, &mut name) };
        usize::try_from(length)
            .is_ok_and(|n| String::from_utf16_lossy(&name[..n]).eq_ignore_ascii_case(class))
    }

    /// Whether the window already stands at `rect`, in its parent's client
    /// coordinates, for [`move_children`]. A drop-down list's height in
    /// `rect` includes its open list, which the themed combo box sizes
    /// from its items instead, so only its position and width count.
    fn is_placed_at(self, rect: Rect) -> bool {
        let placed = self.rect_in(self.parent());
        if self.is_class("ComboBox") {
            (placed.x, placed.y, placed.width) == (rect.x, rect.y, rect.width)
        } else {
            placed == rect
        }
    }

    /// The window's rectangle in screen coordinates.
    pub(crate) fn screen_rect(self) -> Rect {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a local the call fills in.
        let _ = unsafe { GetWindowRect(self.0, &mut rect) };
        from_rect(rect)
    }

    pub(crate) fn show_normal(self) {
        // SAFETY: plain values.
        let _ = unsafe { ShowWindow(self.0, SW_SHOWNORMAL) };
    }

    /// Shows a new window as the program's start asked, such as a shortcut
    /// set to start minimized.
    pub(crate) fn show_default(self) {
        // SAFETY: plain values.
        let _ = unsafe { ShowWindow(self.0, SW_SHOWDEFAULT) };
    }

    /// Restores a minimized window, which comes back maximized when it was,
    /// shows a hidden one and asks Windows to put it in front. Windows
    /// refuses when another process got the last input, as after a shortcut
    /// that the keyboard hook swallows; an input that moves nothing makes
    /// this process its source, so the request is repeated once. A second
    /// refusal leaves Windows' taskbar flash, which asks the person instead.
    pub(crate) fn bring_to_front(self) {
        let nothing = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT::default(),
            },
        };
        // SAFETY: plain values, and one complete mouse input, which the call
        // copies.
        unsafe {
            let command = if IsIconic(self.0).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(self.0, command);
            if !SetForegroundWindow(self.0).as_bool() {
                SendInput(&[nothing], size_of::<INPUT>() as i32);
                let _ = SetForegroundWindow(self.0);
            }
        }
    }

    /// Hides a top-level window, as closing it to the notification area
    /// does.
    pub(crate) fn hide(self) {
        // SAFETY: plain values.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Shows a new window minimized, without taking the focus from the
    /// program in front, as a program started at sign-in does.
    pub(crate) fn show_minimized(self) {
        // SAFETY: plain values.
        let _ = unsafe { ShowWindow(self.0, SW_SHOWMINNOACTIVE) };
    }

    /// Shows the hidden window without taking the focus from the program
    /// in front, and flashes its taskbar button until the person brings it
    /// to the front, as a window that asks for attention does. A window
    /// already shown, also one the person minimized, stays as it is.
    pub(crate) fn show_and_flash(self) {
        let flash = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: self.0,
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: plain values, and a complete structure the call reads.
        unsafe {
            if !IsWindowVisible(self.0).as_bool() {
                let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
            }
            let _ = FlashWindowEx(&flash);
        }
    }

    pub(crate) fn is_visible(self) -> bool {
        // Drawing off clears `WS_VISIBLE`, so a control that the presenter
        // holds would read as hidden.
        // SAFETY: plain values.
        present::is_held(self) || unsafe { IsWindowVisible(self.0) }.as_bool()
    }

    /// Whether the window is on screen: visible and not minimized.
    pub(crate) fn is_on_screen(self) -> bool {
        self.is_visible() && !self.is_minimized()
    }

    pub(crate) fn is_minimized(self) -> bool {
        // SAFETY: plain values.
        unsafe { IsIconic(self.0) }.as_bool()
    }

    /// Whether the window takes input, which a modal dialog it owns stops.
    pub(crate) fn is_enabled(self) -> bool {
        // SAFETY: plain values.
        unsafe { IsWindowEnabled(self.0) }.as_bool()
    }

    /// Asks Windows to put the window in front without showing it, as a
    /// tray icon's menu needs so that it closes on a click elsewhere.
    pub(crate) fn set_foreground(self) {
        // SAFETY: plain values.
        let _ = unsafe { SetForegroundWindow(self.0) };
    }

    /// The control's parent window.
    pub(crate) fn parent(self) -> Hwnd {
        // SAFETY: plain values.
        Hwnd(unsafe { GetParent(self.0) }.unwrap_or_default())
    }

    /// The window's rectangle in the client coordinates of `parent`.
    pub(crate) fn rect_in(self, parent: Hwnd) -> Rect {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a local the calls fill in and convert; it holds
        // the two points MapWindowPoints converts.
        unsafe {
            let _ = GetWindowRect(self.0, &mut rect);
            let points = std::slice::from_raw_parts_mut((&raw mut rect).cast::<POINT>(), 2);
            MapWindowPoints(None, Some(parent.0), points);
        }
        from_rect(rect)
    }

    /// Moves and sizes a child window to `rect`, in its parent's client
    /// coordinates, and puts it after `after` in the Tab order.
    pub(crate) fn place_after(self, after: Hwnd, rect: Rect) {
        // SAFETY: plain values; a stale handle only fails.
        let _ = unsafe {
            SetWindowPos(
                self.0,
                Some(after.0),
                rect.x.0,
                rect.y.0,
                rect.width.0,
                rect.height.0,
                SWP_NOACTIVATE,
            )
        };
    }

    pub(crate) fn destroy(self) {
        // SAFETY: the window procedure keeps its state alive while this
        // delivers WM_DESTROY and WM_NCDESTROY (DESIGN.md: window rule 2).
        let _ = unsafe { DestroyWindow(self.0) };
    }

    pub(crate) fn invalidate(self) {
        // SAFETY: plain values.
        let _ = unsafe { InvalidateRect(Some(self.0), None, true) };
    }

    /// Gives the window the keyboard focus. The control that loses it and
    /// the one that gets it paint their focus cue inside the message, so
    /// both are marked instead; a list view marks only its focused and
    /// selected rows itself.
    pub(crate) fn focus(self) {
        let losing = Hwnd::focused();
        let marks = |window: Hwnd| losing != Some(self) && !window.is_class("SysListView32");
        let take = || {
            // SAFETY: plain values.
            let _ = unsafe { SetFocus(Some(self.0)) };
        };
        let gain = || {
            if marks(self) {
                present::mark_after(self, take);
            } else {
                take();
            }
        };
        match losing.filter(|&losing| marks(losing)) {
            Some(losing) => present::mark_after(losing, gain),
            None => gain(),
        }
    }

    /// Shows the focus rectangles in this top-level window, as
    /// `IsDialogMessageW` does when the person presses `Tab`.
    pub(crate) fn show_focus_cues(self) {
        let action = (UISF_HIDEFOCUS << 16) | UIS_CLEAR;
        // SAFETY: plain values.
        unsafe {
            SendMessageW(
                self.0,
                WM_CHANGEUISTATE,
                Some(WPARAM(action as usize)),
                None,
            )
        };
    }

    /// Whether `window` is a child of this window, or a child of one.
    pub(crate) fn is_parent_of(self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        unsafe { IsChild(self.0, window.0) }.as_bool()
    }

    /// The control that has the keyboard focus on this thread, if any.
    pub(crate) fn focused() -> Option<Hwnd> {
        // SAFETY: no parameters.
        let hwnd = unsafe { GetFocus() };
        (!hwnd.is_invalid()).then_some(Hwnd(hwnd))
    }

    /// Posts `message` with no parameters; whether Windows took it.
    pub(crate) fn post(self, message: u32) -> bool {
        // SAFETY: the message carries no pointer.
        unsafe { PostMessageW(Some(self.0), message, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    /// Posts [`window::DEFERRED`], to act once after the messages of the
    /// current user action; whether Windows took it. The open update goes
    /// on until it arrives, so what the deferred work changes paints with
    /// the rest of the action.
    pub(crate) fn post_deferred(self) -> bool {
        let posted = self.post(window::DEFERRED);
        if posted {
            present::extend_to_deferred();
        }
        posted
    }

    /// The restored rectangle and whether the window is or returns
    /// maximized, as `GetWindowPlacement` gives them.
    pub(crate) fn placement(self) -> Option<Placement> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: `placement` is a local with its length set.
        unsafe { GetWindowPlacement(self.0, &mut placement) }.ok()?;
        let normal = placement.rcNormalPosition;
        let maximized = placement.showCmd
            == windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED.0 as u32
            || (placement.showCmd
                == windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINIMIZED.0 as u32
                && placement.flags.contains(WPF_RESTORETOMAXIMIZED));
        Some(Placement {
            left: normal.left,
            top: normal.top,
            right: normal.right,
            bottom: normal.bottom,
            maximized,
        })
    }

    fn styles(self) -> (WINDOW_STYLE, WINDOW_EX_STYLE) {
        // SAFETY: plain values.
        unsafe {
            (
                WINDOW_STYLE(GetWindowLongPtrW(self.0, GWL_STYLE) as u32),
                WINDOW_EX_STYLE(GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32),
            )
        }
    }
}

/// Moves and sizes child windows of one parent to their rectangles, in the
/// parent's client coordinates, as one batch that Windows applies in a
/// single pass. A child already at its rectangle is left alone. Each move
/// costs Windows far more than reading where a child is, up to a
/// millisecond while other programs hold the window manager's lock, so a
/// resize that moves every control one at a time falls far behind the
/// mouse.
pub(crate) fn move_children(moves: &[(Hwnd, Rect)]) {
    place_children(moves, &[]);
}

/// Places and shows children in one native batch. All children must have
/// the same parent; a child omitted from `moves` keeps its rectangle.
///
/// Nothing paints here: each child that moves, resizes or shows is marked,
/// with its frame and its own children, and so is the place in the parent
/// that a child leaves, and they paint when the update ends
/// ([`present`]). `SWP_NOREDRAW` leaves that marking to the caller.
pub(crate) fn place_children(moves: &[(Hwnd, Rect)], shown: &[(Hwnd, bool)]) {
    // A held control reads as hidden in its style, which decides below
    // whether it shows or hides.
    let placed = moves.iter().map(|&(child, _)| child);
    placed
        .chain(shown.iter().map(|&(child, _)| child))
        .for_each(present::release);
    let visibility = |child: Hwnd, visible| {
        if child.styles().0.contains(WS_VISIBLE) == visible {
            SET_WINDOW_POS_FLAGS(0)
        } else if visible {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        }
    };
    // The rectangle that a shown child leaves when `change` moves or hides
    // it.
    let leaves = |child: Hwnd, change: SET_WINDOW_POS_FLAGS| {
        let leaving = change.contains(SWP_HIDEWINDOW)
            || (!change.contains(SWP_NOMOVE) && child.styles().0.contains(WS_VISIBLE));
        leaving.then(|| child.rect_in(child.parent()))
    };
    let mut placements = Vec::new();
    for &(child, rect) in moves {
        let moved = !child.is_placed_at(rect);
        let show = shown
            .iter()
            .find(|(hwnd, _)| *hwnd == child)
            .map_or(SET_WINDOW_POS_FLAGS(0), |&(_, visible)| {
                visibility(child, visible)
            });
        if moved || show.0 != 0 {
            // Copied client pixels can contain a sibling's old drawing.
            let geometry = if moved {
                SWP_NOCOPYBITS
            } else {
                SWP_NOMOVE | SWP_NOSIZE
            };
            let change = geometry | show;
            placements.push((child, rect, change, leaves(child, change)));
        }
    }
    for &(child, visible) in shown {
        if moves.iter().any(|(hwnd, _)| *hwnd == child) {
            continue;
        }
        let show = visibility(child, visible);
        if show.0 != 0 {
            let change = SWP_NOMOVE | SWP_NOSIZE | show;
            placements.push((child, Rect::default(), change, leaves(child, change)));
        }
    }
    let Some(parent) = placements.first().map(|&(child, ..)| child.parent()) else {
        return;
    };
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW;
    // Inside EndDeferWindowPos a combo box that moves or shows calls
    // UpdateWindow on itself, so the cover goes up first.
    let area = placements
        .iter()
        .map(|(child, rect, change, _)| {
            let size = if change.contains(SWP_NOSIZE) {
                child.screen_rect()
            } else {
                *rect
            };
            i64::from(size.width.0) * i64::from(size.height.0)
        })
        .sum();
    present::cover_now(parent, area);
    // SAFETY: plain values. Each DeferWindowPos takes the batch handle and
    // returns the next one; EndDeferWindowPos, or a failed DeferWindowPos,
    // frees it.
    let applied = unsafe {
        let mut batch = BeginDeferWindowPos(placements.len() as i32).ok();
        for (child, rect, change, _) in &placements {
            batch = batch.and_then(|b| {
                DeferWindowPos(
                    b,
                    child.0,
                    None,
                    rect.x.0,
                    rect.y.0,
                    rect.width.0,
                    rect.height.0,
                    flags | *change,
                )
                .ok()
            });
        }
        batch.is_some_and(|b| EndDeferWindowPos(b).is_ok())
    };
    if !applied {
        for &(child, rect, change, _) in &placements {
            child.position(rect, flags | change);
        }
    }
    for (child, _, _, left) in placements {
        // SAFETY: plain values; `left` outlives the call that reads it.
        unsafe {
            if let Some(left) = left.filter(|_| !parent.0.is_invalid()) {
                let left = to_rect(left);
                let _ = RedrawWindow(
                    Some(parent.0),
                    Some(&raw const left),
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                );
            }
            if child.styles().0.contains(WS_VISIBLE) {
                let _ = RedrawWindow(
                    Some(child.0),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
                );
            }
        }
    }
}

/// Every top-level window of this thread, shown or hidden.
fn thread_windows() -> Vec<Hwnd> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector that `thread_windows` passed, alive
        // while EnumThreadWindows runs.
        unsafe { (*(found.0 as *mut Vec<Hwnd>)).push(Hwnd(window)) };
        BOOL(1)
    }
    let mut windows: Vec<Hwnd> = Vec::new();
    // SAFETY: the callback writes only to `windows`, which outlives the call.
    let _ = unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(add),
            LPARAM(std::ptr::from_mut(&mut windows) as isize),
        )
    };
    windows
}

/// Windows' own text for an operating-system error, in the Windows display
/// language, such as "Access is denied."
pub(crate) fn error_text(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => code_text(code as u32),
        None => error.to_string(),
    }
}

/// As [`error_text`], for a Windows error code.
pub(crate) fn code_text(code: u32) -> String {
    windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(code))
        .message()
        .trim()
        .to_owned()
}

fn os_error(error: WinError) -> std::io::Error {
    std::io::Error::from_raw_os_error(error.code as i32)
}
