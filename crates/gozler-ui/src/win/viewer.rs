//! The Viewer's native area. Its reader in [`work`] owns the file and its
//! notification lifetime, handing registration to the receiving window thread.

use super::Hwnd;
use super::clipboard::CopyFailure;
use super::gdi::{Font, muted_text, paint_buffered, system_brush, system_color};
pub(crate) use super::wake::{AREA_CLICKED, AREA_DOUBLE_CLICKED, AREA_FOCUSED, AREA_PAINT};
use super::window::offer_key;
use crate::core::layout::{Dpi, Px};
use crate::core::viewer::{Encoding, FILLER};
use crate::core::viewer_window::{Found, ScrollBar, ShownRow};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, ETO_CLIPPED, ETO_OPAQUE,
    ExtTextOutW, FillRect, HGDIOBJ, SelectObject, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{BufferedPaintInit, SetScrollInfo};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateCaret, CreateWindowExW, DLGC_WANTARROWS, DLGC_WANTCHARS, DefWindowProcW,
    DestroyCaret, GetParent, HMENU, IDC_ARROW, LoadCursorW, SB_VERT, SCROLLINFO,
    SIF_DISABLENOSCROLL, SIF_PAGE, SIF_POS, SIF_RANGE, SM_CYCAPTION, SPI_GETCARETWIDTH,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetCaretPos, ShowCaret,
    SystemParametersInfoW, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_PAINT, WM_SETFOCUS, WM_VSCROLL, WNDCLASSEXW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LEFT, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

pub(crate) mod work;

const AREA_CLASS: PCWSTR = w!("gozler.ui.viewer_area");

/// Starts buffered painting on the window's thread, which
/// [`paint_buffered`] uses; it ends with the process, as COM does. When it
/// fails, the windows draw without the buffer.
pub(crate) fn initialize_buffered_paint() {
    // SAFETY: called once, on the window's thread.
    let _ = unsafe { BufferedPaintInit() };
}

/// Registers the area's window class; once, before the first Viewer opens.
pub(crate) fn register_area() -> windows::core::Result<()> {
    // SAFETY: a null name asks for the executable's own module.
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }?;
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(area_procedure),
        hInstance: instance.into(),
        // SAFETY: IDC_ARROW is a predefined cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
        lpszClassName: AREA_CLASS,
        ..Default::default()
    };
    super::dark::register_class(class)
}

/// Creates the area in `parent`. `Tab` reaches it, and it keeps the arrow
/// keys, which `IsDialogMessageW` would otherwise take. It clips the
/// controls created before it, which lie above it, such as the message.
pub(crate) fn create_area(parent: Hwnd, id: u16) -> windows::core::Result<Hwnd> {
    // SAFETY: a child window with an ID in place of a menu, as Windows
    // documents it.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LEFT,
            AREA_CLASS,
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_TABSTOP | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(parent.0),
            Some(HMENU(usize::from(id) as *mut _)),
            None,
            None,
        )
    }?;
    // Its scroll bar.
    super::dark::control(Hwnd(hwnd));
    Ok(Hwnd(hwnd))
}

/// Has the Viewer paint the area, and passes the scroll bar's requests to
/// it with the area as their sender, as a scroll bar control sends them. A
/// click gives the area the focus, and tells the Viewer.
unsafe extern "system" fn area_procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: plain values; an area without a parent gives an error.
    let parent = || unsafe { GetParent(hwnd) }.ok();
    let to_parent = |msg: u32, wparam: WPARAM| -> Option<LRESULT> {
        let parent = parent()?;
        // SAFETY: the parameters are the ones Windows passed, or plain
        // values, with the area's own handle, which the Viewer decodes as
        // its own controls'.
        Some(unsafe { SendMessageW(parent, msg, Some(wparam), Some(LPARAM(hwnd.0 as isize))) })
    };
    match msg {
        WM_PAINT if to_parent(AREA_PAINT, WPARAM(0)).is_some_and(|painted| painted.0 != 0) => {
            LRESULT(0)
        }
        // The Viewer paints every pixel, so erasing first would flicker.
        WM_ERASEBKGND => LRESULT(1),
        WM_VSCROLL => to_parent(msg, wparam).unwrap_or_default(),
        // A key of one Viewer that opened a dialog holds the routing of
        // keys until the dialog closes, so another Viewer gets its keys here.
        WM_KEYDOWN if parent().is_some_and(|parent| offer_key(parent, hwnd, wparam, lparam)) => {
            LRESULT(0)
        }
        WM_GETDLGCODE => LRESULT((DLGC_WANTARROWS | DLGC_WANTCHARS) as isize),
        WM_LBUTTONDOWN => {
            // SAFETY: plain values.
            let _ = unsafe { SetFocus(Some(hwnd)) };
            to_parent(AREA_CLICKED, WPARAM(0));
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            // SAFETY: plain values.
            let _ = unsafe { SetFocus(Some(hwnd)) };
            to_parent(AREA_DOUBLE_CLICKED, WPARAM(0));
            LRESULT(0)
        }
        WM_SETFOCUS => {
            to_parent(AREA_FOCUSED, WPARAM(0));
            LRESULT(0)
        }
        // The caret belongs to the window that has the focus.
        WM_KILLFOCUS => {
            // SAFETY: plain values; the thread's caret is the area's own
            // while the area has the focus, which it is losing.
            let _ = unsafe { DestroyCaret() };
            LRESULT(0)
        }
        // SAFETY: the parameters are the ones Windows passed.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The rows the area shows, and how to draw them.
pub(crate) struct AreaText<'a> {
    pub(crate) font: &'a Font,
    /// Each row's text, with how many of its first characters show in the
    /// muted text colour and which show in the selection colours.
    pub(crate) rows: &'a [ShownRow<'a>],
    pub(crate) line_height: Px,
    pub(crate) char_width: Px,
    /// The space before the text and above its first row.
    pub(crate) inset: (Px, Px),
}

/// What a row draws for its character `column`: nothing for a wide
/// character's [`FILLER`], because that character takes both cells, and a
/// blank for one that a sideways scroll left first in the row.
fn drawn((column, c): (usize, char)) -> Option<char> {
    match c {
        FILLER if column == 0 => Some(' '),
        FILLER => None,
        c => Some(c),
    }
}

/// The pixels that each UTF-16 unit of `row`'s drawn text advances by, in
/// cells of `cell` pixels: two for a wide character, which a [`FILLER`]
/// follows.
fn advances(row: &str, cell: i32) -> Vec<i32> {
    let mut advances = Vec::new();
    let mut chars = row.chars().enumerate().peekable();
    while let Some(next) = chars.next() {
        let Some(c) = drawn(next) else {
            continue;
        };
        let wide = chars.peek().is_some_and(|&(_, after)| after == FILLER);
        advances.push(if wide { 2 * cell } else { cell });
        // The second unit of a surrogate pair.
        advances.extend(std::iter::repeat_n(0, c.len_utf16() - 1));
    }
    advances
}

/// Paints the area for its `WM_PAINT`: `text`'s rows from the top, and the
/// window colour around them.
pub(crate) fn paint_area(area: Hwnd, text: &AreaText) {
    let size = area.client_size();
    let (x, y) = (text.inset.0.0, text.inset.1.0);
    let height = text.line_height.0;
    // Buffered, so a scroll never shows the rows change one by one.
    //
    // SAFETY: the DC lives for the closure, and the font is selected back
    // out before it ends; each string outlives its call, and system brushes
    // are never freed.
    paint_buffered(area, |dc| unsafe {
        let previous = SelectObject(dc, HGDIOBJ(text.font.handle().0));
        let window = system_brush(COLOR_WINDOW);
        SetBkColor(dc, system_color(COLOR_WINDOW));
        let fill = |top: i32, bottom: i32| {
            if top < bottom {
                let rect = RECT {
                    left: 0,
                    top,
                    right: size.width.0,
                    bottom,
                };
                FillRect(dc, &rect, window);
            }
        };
        fill(0, y);
        let mut top = y;
        let cell = text.char_width.0;
        for ShownRow {
            text: row,
            muted,
            selected,
        } in text.rows
        {
            if top >= size.height.0 {
                break;
            }
            let line = RECT {
                left: 0,
                top,
                right: size.width.0,
                bottom: top + height,
            };
            let shown: String = row.chars().enumerate().filter_map(drawn).collect();
            let units: Vec<u16> = shown.encode_utf16().collect();
            // The UTF-16 units before a column of the row.
            let unit = |column| -> usize {
                let before = row.chars().enumerate().take(column);
                before.filter_map(drawn).map(char::len_utf16).sum()
            };
            // Only a row with wide characters says where each unit goes, so
            // that Windows still joins the letters of every other row.
            let advances = if row.contains(FILLER) {
                advances(row, cell)
            } else {
                Vec::new()
            };
            let spacing = |from: usize| {
                let rest = advances.get(from..).filter(|rest| !rest.is_empty());
                rest.map(<[i32]>::as_ptr)
            };
            let muted_units = unit(*muted);
            // The muted part, and the row's ground over the whole line.
            SetTextColor(dc, system_color(muted_text()));
            let _ = ExtTextOutW(
                dc,
                x,
                top,
                ETO_OPAQUE | ETO_CLIPPED,
                Some(&raw const line),
                PCWSTR(units.as_ptr()),
                muted_units as u32,
                spacing(0),
            );
            SetTextColor(dc, system_color(COLOR_WINDOWTEXT));
            let rest = &units[muted_units..];
            let _ = ExtTextOutW(
                dc,
                x + text.char_width.0 * *muted as i32,
                top,
                ETO_CLIPPED,
                Some(&raw const line),
                PCWSTR(rest.as_ptr()),
                rest.len() as u32,
                spacing(muted_units),
            );
            for selected in selected.iter().filter(|selected| !selected.is_empty()) {
                // The selected characters again, on the selection colour
                // over their cells, as an edit control shows a selection;
                // the opaque cell after the text shows the line end it holds.
                let first = unit(selected.start);
                let picked = &units[first..unit(selected.end)];
                let cells = RECT {
                    left: x + cell * selected.start as i32,
                    right: x + cell * selected.end as i32,
                    ..line
                };
                SetBkColor(dc, system_color(COLOR_HIGHLIGHT));
                SetTextColor(dc, system_color(COLOR_HIGHLIGHTTEXT));
                let _ = ExtTextOutW(
                    dc,
                    cells.left,
                    top,
                    ETO_OPAQUE | ETO_CLIPPED,
                    Some(&raw const cells),
                    PCWSTR(picked.as_ptr()),
                    picked.len() as u32,
                    spacing(first),
                );
                SetBkColor(dc, system_color(COLOR_WINDOW));
            }
            top += height;
        }
        fill(top, size.height.0);
        SelectObject(dc, previous);
    });
}

/// Shows Windows' caret in `area` with its top left corner at `at`, in the
/// area's client coordinates, `height` tall and as wide as Windows' caret
/// width setting at `dpi`, or hides it for `None`. Only while the area has
/// the focus, because a thread has one caret, which belongs to the focused
/// window, such as an edit box of the main window.
pub(crate) fn set_caret(area: Hwnd, at: Option<(Px, Px)>, height: Px, dpi: Dpi) {
    // SAFETY: plain values and a local the call writes; the caret is the
    // area's own while the area has the focus.
    unsafe {
        if GetFocus() != area.0 {
            return;
        }
        let _ = DestroyCaret();
        let Some((x, y)) = at else {
            return;
        };
        let mut width = 1u32;
        let _ = SystemParametersInfoW(
            SPI_GETCARETWIDTH,
            0,
            Some((&raw mut width).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let width = Px(i32::try_from(width).unwrap_or(1).max(1))
            .rescale(Dpi::new(96).expect("96 is not zero"), dpi);
        if CreateCaret(area.0, None, width.0.max(1), height.0).is_ok() {
            let _ = SetCaretPos(x.0, y.0);
            let _ = ShowCaret(Some(area.0));
        }
    }
}

/// The height of a window's caption at `dpi`, by which a Viewer opens
/// below and to the right of the one opened before it.
pub(crate) fn caption_height(dpi: Dpi) -> Px {
    // SAFETY: plain values.
    Px(unsafe { GetSystemMetricsForDpi(SM_CYCAPTION, dpi.get()) })
}

/// Sets the area's scroll bar to `bar`. Its page holds the whole range
/// while the whole file shows, which disables it, as Notepad's is, instead
/// of hiding it, so the text's width never changes with it.
pub(crate) fn set_area_scroll(area: Hwnd, bar: ScrollBar) {
    let info = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL,
        nMin: 0,
        nMax: bar.max,
        nPage: bar.page,
        nPos: bar.position,
        nTrackPos: 0,
    };
    let set = || {
        // SAFETY: `info` is complete and outlives the call.
        unsafe { SetScrollInfo(area.0, SB_VERT, &info, true) };
    };
    super::present::mark_after(area, set);
}

/// What the reading thread found.
pub(crate) enum ViewerEvent {
    /// The files among the entries that `F3` acts on, and which of them
    /// shows first.
    Files { paths: Vec<Vec<u16>>, first: usize },
    /// The file opened: its length, and its first block.
    Opened { len: u64, first: Vec<u8> },
    /// The block `index`, fewer bytes than asked when the file shrank.
    Block { index: u64, bytes: Vec<u8> },
    /// Copy put the file's text on the clipboard, or why it did not.
    Copied(Result<(), CopyFailure>),
    /// Find's match, or `None` when the text does not occur there.
    Found {
        /// The encoding the search read the file in.
        encoding: Encoding,
        /// What the search looked for, which "Couldn't find" names.
        looked_for: String,
        found: Option<Found>,
    },
    /// Copy, or Find when `find`, did nothing, because a program wrote the
    /// file since it opened (DESIGN.md: The Viewer).
    Changed { find: bool },
    /// Windows could not open the file, or, when `opened`, read it.
    Failed { opened: bool, reason: String },
}
