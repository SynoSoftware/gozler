//! Dark mode (DESIGN.md: Look): the one owner of light and dark in the
//! thread's windows. `core::theme` decides whether the window is dark; this
//! module tests whether Windows can draw it, keeps "dark now" and the dark
//! palette, and gives each window and control its look. Windows draws the
//! dark controls through its `DarkMode_DarkTheme` and `DarkMode_Explorer`
//! visual styles, which `uxtheme.dll`'s undocumented dark mode functions
//! unlock. An older Windows lacks the first, and [`Styles::Partial`] says
//! what takes its place there. Light mode and high contrast keep Windows'
//! own look and the system colours.
//!
//! Each control is themed once, by one owner: `controls::child` for a
//! control made in code, the dialog's walk ([`descendants`]) for a
//! template's, and [`show`] for every window at a flip. A record on each window says what it was given, so a
//! second call costs one test instead of a `SetWindowTheme`, which sends
//! `WM_THEMECHANGED` and opens the theme data again.

mod button;

use super::Hwnd;
use super::controls::ListView;
use super::gdi::{draw_text, glyph_icon};
use super::menu::bar_icon_side;
use crate::core::glyph::Glyph;
use crate::core::layout::{Dpi, Px};
use crate::core::theme::SystemTheme;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_3DLIGHT, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT,
    COLOR_HIGHLIGHTTEXT, COLOR_MENUTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateSolidBrush,
    DT_CENTER, DT_HIDEPREFIX, DT_SINGLELINE, DT_VCENTER, FillRect, GetSysColor, GetWindowDC,
    HBRUSH, HDC, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, ReleaseDC,
    SYS_COLOR_INDEX, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Registry::RRF_RT_REG_DWORD;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::RichEdit::EM_SETBKGNDCOLOR;
use windows::Win32::UI::Controls::{
    BP_CHECKBOX, BP_PUSHBUTTON, CBS_UNCHECKEDNORMAL, CDDS_ITEMPREPAINT, CDDS_PREPAINT,
    CDRF_NOTIFYITEMDRAW, COMBOBOXINFO, CloseThemeData, DRAWITEMSTRUCT, EP_EDITTEXT, ETS_NORMAL,
    GetComboBoxInfo, GetThemeColor, GetThemePartSize, HDM_GETITEMRECT, LIF_ITEMINDEX, LIF_STATE,
    LIS_DEFAULTCOLORS, LISS_NORMAL, LITEM, LM_SETITEM, LV_VIEW_DETAILS, LVM_GETCOLUMNWIDTH,
    LVM_GETHEADER, LVM_GETVIEW, LVM_SETBKCOLOR, LVM_SETCOLUMNWIDTH, LVM_SETTEXTBKCOLOR,
    LVM_SETTEXTCOLOR, LVP_COLUMNDETAIL, LVP_LISTITEM, NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR,
    ODS_DISABLED, ODS_GRAYED, ODS_HOTLIGHT, ODS_INACTIVE, ODS_NOACCEL, ODS_SELECTED, ODT_MENU,
    OpenThemeData, PBM_GETSTATE, PBM_SETBARCOLOR, PBM_SETBKCOLOR, PBS_MARQUEE, PBS_NORMAL,
    PBST_PAUSED, SetWindowTheme, THEME_PROPERTY_SYMBOL_ID, TMT_FILLCOLOR, TMT_TEXTCOLOR, TS_TRUE,
    TVM_SETBKCOLOR, TVM_SETLINECOLOR, TVM_SETTEXTCOLOR,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DefWindowProcW, DrawIconEx, EnumThreadWindows, GCLP_HBRBACKGROUND, GCW_ATOM,
    GWL_EXSTYLE, GWL_STYLE, GetClassLongPtrW, GetClassNameW, GetMenu, GetMenuBarInfo,
    GetMenuItemInfoW, GetPropW, GetWindowLongPtrW, GetWindowRect, HMENU, MENUBARINFO,
    MENUITEMINFOW, MIIM_DATA, MIIM_STRING, OBJID_MENU, RegisterClassExW, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
    SetClassLongPtrW, SetPropW, SetWindowLongPtrW, SetWindowPos, WM_CTLCOLORBTN, WM_CTLCOLORDLG,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORMSGBOX, WM_CTLCOLORSCROLLBAR,
    WM_CTLCOLORSTATIC, WM_NCACTIVATE, WM_NCDESTROY, WM_NCPAINT, WM_NOTIFY, WM_SYSCOLORCHANGE,
    WNDCLASSEXW, WS_BORDER, WS_EX_CLIENTEDGE, WS_VSCROLL,
};
use windows::core::{BOOL, PCSTR, PCWSTR, w};

/// `uxtheme.dll`'s dark mode functions, which it exports only by ordinal.
struct Uxtheme {
    /// `AllowDarkModeForWindow`, ordinal 133.
    allow_for_window: unsafe extern "system" fn(HWND, BOOL) -> BOOL,
    /// `SetPreferredAppMode`, ordinal 135: 2 forces dark, 3 forces light.
    set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32,
    /// `FlushMenuThemes`, ordinal 136, which redraws the menus in the mode.
    flush_menu_themes: unsafe extern "system" fn(),
}

/// The functions, loaded once; `None` on a Windows without them, where the
/// window stays light.
fn uxtheme() -> Option<&'static Uxtheme> {
    static UXTHEME: OnceLock<Option<Uxtheme>> = OnceLock::new();
    UXTHEME.get_or_init(load_uxtheme).as_ref()
}

fn load_uxtheme() -> Option<Uxtheme> {
    /// Windows 10 1903, the first where ordinal 135 takes a mode; before
    /// it, 135 takes a BOOL, which cannot force light.
    const FIRST_BUILD: u32 = 18362;
    if gozler_winfs::windows_build() < FIRST_BUILD {
        return None;
    }
    // SAFETY: loads a system library from System32; it stays loaded while
    // the process runs, so the function pointers below stay valid.
    let module =
        unsafe { LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    let ordinal = |number: usize| {
        // SAFETY: a name whose high bits are zero is an ordinal, as
        // GetProcAddress documents.
        unsafe { GetProcAddress(module, PCSTR(number as *const u8)) }
    };
    let (allow, mode, flush) = (ordinal(133)?, ordinal(135)?, ordinal(136)?);
    // SAFETY: Windows 10 1903 and later, which the build test above asks
    // for, export these signatures at these ordinals.
    unsafe {
        Some(Uxtheme {
            allow_for_window: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(HWND, BOOL) -> BOOL,
            >(allow),
            set_preferred_app_mode: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(i32) -> i32,
            >(mode),
            flush_menu_themes: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(),
            >(flush),
        })
    }
}

/// What Windows says about dark mode now, with Windows' app mode
/// `apps_dark` as the caller read it.
pub(crate) fn system_theme(apps_dark: bool) -> SystemTheme {
    SystemTheme {
        dark_controls: styles().is_some(),
        high_contrast: super::gdi::high_contrast(),
        apps_dark,
    }
}

/// The dark visual styles that Windows has for its controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Styles {
    /// `DarkMode_DarkTheme`, which draws every control that Gozler uses
    /// except the ones DESIGN.md (Look) names.
    Complete,
    /// Windows before it, with only the styles that File Explorer's windows
    /// use. They have no status bar and no progress bar, and black text for
    /// check boxes, option buttons and group boxes, so Gozler paints the
    /// status bar ([`status_colours`]) and those texts ([`button`]), and
    /// Windows' plain progress bar takes colours.
    Partial,
}

/// The dark styles of Windows now, or `None` where it has none or the
/// functions are missing. The text colour tells, which is light only in a
/// dark style: a plain `OpenThemeData` test is not enough, because Windows
/// answers a family it lacks with the light class. High contrast has no
/// visual style, so the test fails there and runs again when the visual
/// style changes.
fn styles() -> Option<Styles> {
    uxtheme()?;
    let light_text = |class, part| theme_color(class, part, TMT_TEXTCOLOR).is_some_and(is_light);
    if light_text(
        w!("DarkMode_DarkTheme::Button"),
        (BP_CHECKBOX.0, CBS_UNCHECKEDNORMAL.0),
    ) {
        Some(Styles::Complete)
    } else if light_text(
        w!("DarkMode_Explorer::Button"),
        (BP_PUSHBUTTON.0, PBS_NORMAL.0),
    ) {
        Some(Styles::Partial)
    } else {
        None
    }
}

fn is_light(color: COLORREF) -> bool {
    let [red, green, blue, _] = color.0.to_le_bytes();
    u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 > 128_000
}

/// A colour of the visual style's class `class`, at its part and state.
fn theme_color(
    class: PCWSTR,
    (part, state): (i32, i32),
    property: THEME_PROPERTY_SYMBOL_ID,
) -> Option<COLORREF> {
    // SAFETY: a class list, without a window; a failure gives a null theme.
    let theme = unsafe { OpenThemeData(None, class) };
    if theme.0 == 0 {
        return None;
    }
    // SAFETY: the theme is open until CloseThemeData below.
    unsafe {
        let color = GetThemeColor(theme, part, state, property).ok();
        let _ = CloseThemeData(theme);
        color
    }
}

/// The width of the column line of a list's dark style, at the system DPI
/// at which a theme opened without a window draws; 2 pixels at 96 DPI, the
/// width where Windows was read, when the style holds none.
fn column_line() -> (Px, Dpi) {
    // SAFETY: plain call.
    let system = Dpi::new(unsafe { GetDpiForSystem() });
    // SAFETY: a class list, without a window; a failure gives a null theme.
    let theme = unsafe { OpenThemeData(None, w!("DarkMode_Explorer::ListView")) };
    let size = (theme.0 != 0).then(|| {
        // SAFETY: the theme is open until CloseThemeData below; no DC asks
        // for the size at the theme's DPI.
        unsafe {
            let size = GetThemePartSize(theme, None, LVP_COLUMNDETAIL.0, 0, None, TS_TRUE);
            let _ = CloseThemeData(theme);
            size.ok()
        }
    });
    match (size.flatten(), system) {
        (Some(size), Some(system)) => (Px(size.cx), system),
        _ => (Px(2), Dpi::new(96).expect("96 is not zero")),
    }
}

/// The line that `list`'s dark style draws inside each column's right edge,
/// which the cell's text ends before. Light mode's list style draws none,
/// but a list that was dark still ends its text that much early after a
/// flip to light, so every list keeps the room in both modes.
pub(crate) fn column_line_of(list: Hwnd) -> Px {
    static LINE: OnceLock<(Px, Dpi)> = OnceLock::new();
    let (width, at) = *LINE.get_or_init(column_line);
    width.rescale(at, list.dpi())
}

/// Whether Windows' app mode is dark, for a worker.
pub(crate) fn apps_dark(_worker: &super::work::OffThread) -> bool {
    read_apps_dark()
}

/// Whether Windows' app mode is dark, read on the window's thread before
/// any window exists, so that no window waits for the registry.
pub(crate) fn initial_apps_dark() -> bool {
    read_apps_dark()
}

/// `AppsUseLightTheme` is 0; a missing value is light, as Windows reads it.
fn read_apps_dark() -> bool {
    let mut value = [0u8; 4];
    super::shell::get_value(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        Some("AppsUseLightTheme"),
        RRF_RT_REG_DWORD,
        Some(&mut value),
    )
    .is_some()
        && u32::from_ne_bytes(value) == 0
}

/// The colours that dark mode gives in place of the system colours. The
/// grounds come from the visual style, so a ground that Gozler fills meets
/// the one Windows draws beside it without a seam; each constant is the
/// colour the visual style held where Windows was read, used when a read
/// fails or the style holds none.
#[derive(Clone, Copy)]
struct Palette {
    styles: Styles,
    /// `COLOR_WINDOW` and `COLOR_BTNFACE`: every window, dialog and page, and
    /// a list's ground. WinUI's dark dialogs have it too
    /// (`ContentDialogBackground`). The visual style's own dialog ground is
    /// lighter, and its text and combo boxes hardly show on it.
    window: COLORREF,
    /// Behind the status bar's labels. The visual style draws the bar from
    /// an image and holds no colour for it.
    status: COLORREF,
    edit: COLORREF,
    /// A list box's and a tree's ground.
    list: COLORREF,
    /// `COLOR_3DLIGHT`: the dividers.
    divider: COLORREF,
    /// `COLOR_BTNTEXT` and `COLOR_MENUTEXT`: the visual style's white.
    /// Windows draws check boxes' and buttons' text in it, whatever colour a
    /// window gives, so a label in it matches the check box beside it.
    text: COLORREF,
    /// `COLOR_WINDOWTEXT`: the text of lists, trees, edit boxes and the
    /// Viewer, softer than `text`, because white glares on the dark ground
    /// over a screen of rows.
    window_text: COLORREF,
    /// `COLOR_GRAYTEXT`.
    gray: COLORREF,
    /// `COLOR_HIGHLIGHT`, and the selected rows' in the list that has the
    /// focus. As in light mode, the selection is blue and the focused row
    /// gray, so the two never look alike.
    selection: COLORREF,
    rows: RowColours,
    menu_bar: MenuBar,
}

/// The colours of a list's rows that the window draws (`notify`'s custom
/// draw).
#[derive(Clone, Copy)]
pub(super) struct RowColours {
    /// A selected row's fill in the list that has the focus.
    pub(super) selected: COLORREF,
    /// The focused row's fill, when it is not selected, in that list.
    pub(super) focused: COLORREF,
    /// A selected row's fill in a list without the focus; `None` keeps
    /// Windows' own, which light mode does. Dark mode's own is darker than
    /// the ground and does not show.
    pub(super) unfocused: Option<COLORREF>,
    /// The focused row's outline in the list that has the focus; `None`
    /// keeps Windows' dotted focus rectangle, which light mode does. On the
    /// dark ground the dotted one hardly shows, and the gray fill alone has
    /// too little contrast to find the row.
    pub(super) outline: Option<COLORREF>,
}

/// The menu bar's colours, which Windows has no dark form of.
#[derive(Clone, Copy)]
struct MenuBar {
    ground: COLORREF,
    /// Under the pointer.
    hot: COLORREF,
    /// While its menu is open.
    open: COLORREF,
    text: COLORREF,
    /// An unavailable item's, and every item's while the window is
    /// inactive.
    gray: COLORREF,
}

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF(red as u32 | (green as u32) << 8 | (blue as u32) << 16)
}

/// Fluent's divider on the ground `ground`: white at 0x15 of 0xFF opacity
/// (`DividerStrokeColorDefault`), so it shows as faintly on each ground.
fn divider_on(ground: COLORREF) -> COLORREF {
    let [red, green, blue, _] = ground.0.to_le_bytes();
    let over = |channel: u8| channel + ((255 - u32::from(channel)) * 0x15 / 255) as u8;
    rgb(over(red), over(green), over(blue))
}

impl Palette {
    fn read(styles: Styles) -> Palette {
        // Without the complete family, Windows would answer with the light
        // class's colours.
        let read = |class, part, property, fallback| match styles {
            Styles::Complete => theme_color(class, part, property).unwrap_or(fallback),
            Styles::Partial => fallback,
        };
        // A normal list item, because the class itself holds black.
        let window = read(
            w!("DarkMode_DarkTheme::ListView"),
            (LVP_LISTITEM.0, LISS_NORMAL.0),
            TMT_FILLCOLOR,
            rgb(32, 32, 32),
        );
        let text = read(
            w!("DarkMode_DarkTheme::Button"),
            (BP_CHECKBOX.0, CBS_UNCHECKEDNORMAL.0),
            TMT_TEXTCOLOR,
            rgb(255, 255, 255),
        );
        let gray = rgb(150, 150, 150);
        // VS Code's dark list selection.
        let selection = rgb(4, 57, 94);
        Palette {
            styles,
            window,
            status: rgb(44, 44, 44),
            edit: read(
                w!("DarkMode_DarkTheme::Edit"),
                (EP_EDITTEXT.0, ETS_NORMAL.0),
                TMT_FILLCOLOR,
                rgb(45, 45, 45),
            ),
            list: read(
                w!("DarkMode_DarkTheme::Listbox"),
                (0, 0),
                TMT_FILLCOLOR,
                rgb(38, 38, 38),
            ),
            divider: divider_on(window),
            text,
            // Visual Studio's dark text.
            window_text: rgb(220, 220, 220),
            gray,
            selection,
            rows: RowColours {
                selected: selection,
                focused: rgb(64, 64, 64),
                // A dim form of the selection, darker than the focused row.
                unfocused: Some(rgb(45, 55, 66)),
                // At least 3 : 1 against the focused row's fill and the
                // ground, as WCAG asks of a control's state.
                outline: Some(rgb(140, 140, 140)),
            },
            menu_bar: MenuBar {
                ground: window,
                hot: rgb(61, 61, 61),
                open: rgb(77, 77, 77),
                text,
                gray,
            },
        }
    }
}

thread_local! {
    /// Whether the thread's windows are dark now, which every paint reads.
    static DARK: Cell<bool> = const { Cell::new(false) };
    /// Read at each flip to dark; meaningless while light.
    static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    /// A brush of each colour asked for. A class, a control or a paint can
    /// still hold one after the palette changes, so none is ever deleted;
    /// the palette has a few colours.
    static BRUSHES: RefCell<HashMap<u32, HBRUSH>> = RefCell::new(HashMap::new());
    /// The window classes that Gozler registered, by atom, and the system
    /// colour of each one's ground, whose brush [`keep_class_brush`] keeps.
    static CLASSES: RefCell<Vec<(u16, SYS_COLOR_INDEX)>> = const { RefCell::new(Vec::new()) };
    /// A flip to light left lists with system colours set by
    /// [`control`], which a high contrast change must set again.
    static SET_LIGHT: Cell<bool> = const { Cell::new(false) };
}

/// Whether the thread's windows are dark now.
pub(crate) fn is_dark() -> bool {
    DARK.get()
}

fn palette() -> Option<Palette> {
    PALETTE.get().filter(|_| is_dark())
}

/// The palette while Gozler draws what [`Styles::Partial`] lacks.
fn partial_palette() -> Option<Palette> {
    palette().filter(|palette| palette.styles == Styles::Partial)
}

/// The colours of a status bar that Gozler paints.
#[derive(Clone, Copy)]
pub(super) struct StatusColours {
    pub(super) ground: COLORREF,
    pub(super) text: COLORREF,
    pub(super) divider: COLORREF,
}

/// The status bar's colours while dark on a Windows that has no dark status
/// bar; `None` while Windows draws the bar.
pub(super) fn status_colours() -> Option<StatusColours> {
    partial_palette().map(|palette| StatusColours {
        ground: palette.status,
        text: palette.text,
        divider: divider_on(palette.status),
    })
}

/// Dark mode's colour for the system colour `index`, which
/// `gdi::system_color` gives in its place; `None` while light, and for an
/// index that dark mode keeps. The highlight is the selection's dark blue,
/// because Windows' accent blue is the brightest colour on the dark ground.
pub(super) fn color(index: SYS_COLOR_INDEX) -> Option<COLORREF> {
    let palette = palette()?;
    Some(match index {
        COLOR_WINDOW | COLOR_BTNFACE => palette.window,
        COLOR_3DLIGHT => palette.divider,
        COLOR_WINDOWTEXT | COLOR_HIGHLIGHTTEXT => palette.window_text,
        COLOR_BTNTEXT | COLOR_MENUTEXT => palette.text,
        COLOR_GRAYTEXT => palette.gray,
        COLOR_HIGHLIGHT => palette.selection,
        _ => return None,
    })
}

/// The colours of the rows that the window draws while dark.
pub(super) fn row_colours() -> Option<RowColours> {
    palette().map(|palette| palette.rows)
}

/// A solid brush of `color`, which lives as long as the thread.
pub(super) fn brush(color: COLORREF) -> HBRUSH {
    BRUSHES.with_borrow_mut(|brushes| {
        *brushes.entry(color.0).or_insert_with(|| {
            // SAFETY: plain values; the brush is never deleted (see BRUSHES).
            unsafe { CreateSolidBrush(color) }
        })
    })
}

/// The ground behind a control, which its colour answer fills with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ground {
    Window,
    /// The status bar's, for the labels in it.
    Status,
}

/// The answer to a `WM_CTLCOLOR*` message that the window's own code left
/// alone: the palette's text and the ground's colour and brush, a list
/// box's and an edit box's own ground and text. It sets colours and paints
/// nothing. `None` while light, so Windows' default stays.
pub(crate) fn answer(
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    ground: Ground,
) -> Option<LRESULT> {
    let palette = palette()?;
    let (fill, text) = match message {
        WM_CTLCOLORLISTBOX => (palette.list, palette.window_text),
        WM_CTLCOLOREDIT => (palette.edit, palette.window_text),
        WM_CTLCOLORDLG => (palette.window, palette.text),
        WM_CTLCOLORSTATIC if framed_edit(Hwnd(HWND(lparam.0 as *mut _))) => {
            (palette.edit, palette.text)
        }
        WM_CTLCOLORMSGBOX | WM_CTLCOLORBTN | WM_CTLCOLORSCROLLBAR | WM_CTLCOLORSTATIC => {
            let fill = match ground {
                Ground::Window => palette.window,
                Ground::Status => palette.status,
            };
            (fill, palette.text)
        }
        _ => return None,
    };
    let dc = HDC(wparam.0 as *mut _);
    // SAFETY: the message's DC, which a stale handle only makes fail.
    unsafe {
        SetTextColor(dc, text);
        SetBkColor(dc, fill);
    }
    Some(LRESULT(brush(fill).0 as isize))
}

/// Whether `control` is an edit box with a frame. A disabled or read-only
/// one asks for its colours as a label does, but its frame is drawn for an
/// edit box's ground. One without a frame is a label to select text in.
fn framed_edit(control: Hwnd) -> bool {
    let (style, extended) = control.styles();
    (style.contains(WS_BORDER) || extended.contains(WS_EX_CLIENTEDGE)) && control.is_class("Edit")
}

/// Registers `class` with the window colour as its ground, in the palette's
/// colour while dark, and records it, so a flip keeps the class brush right.
///
/// # Errors
/// When Windows refuses the class.
pub(crate) fn register_class(class: WNDCLASSEXW) -> windows::core::Result<()> {
    register_class_on(class, COLOR_WINDOW)
}

/// [`register_class`] with the system colour `ground` as its ground.
///
/// # Errors
/// When Windows refuses the class.
pub(super) fn register_class_on(
    mut class: WNDCLASSEXW,
    ground: SYS_COLOR_INDEX,
) -> windows::core::Result<()> {
    class.hbrBackground = class_brush(ground);
    // SAFETY: the caller's class is complete, and RegisterClassExW copies
    // its name.
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        return Err(windows::core::Error::from_thread());
    }
    CLASSES.with_borrow_mut(|classes| classes.push((atom, ground)));
    Ok(())
}

fn class_brush(ground: SYS_COLOR_INDEX) -> HBRUSH {
    match color(ground) {
        Some(color) => brush(color),
        // The documented way to name a system colour as a class brush.
        None => HBRUSH((ground.0 + 1) as isize as *mut _),
    }
}

/// The ground of the class of `window`; `None` when Gozler did not register
/// it.
fn ground_of(window: Hwnd) -> Option<SYS_COLOR_INDEX> {
    // SAFETY: plain values; a stale handle gives 0.
    let atom = unsafe { GetClassLongPtrW(window.0, GCW_ATOM) } as u16;
    CLASSES.with_borrow(|classes| {
        let class = classes.iter().find(|(known, _)| *known == atom)?;
        Some(class.1)
    })
}

/// Gives the class of `window`, if Gozler registered it, the brush of the
/// mode. Windows erases with it; Gozler paints nothing. A class with no
/// open window keeps the old brush until its next window is themed, before
/// that window shows.
fn keep_class_brush(window: Hwnd) {
    let Some(ground) = ground_of(window) else {
        return;
    };
    let wanted = class_brush(ground).0 as isize;
    // SAFETY: plain values; the brush lives as long as the thread, or names
    // a system colour.
    unsafe {
        if GetClassLongPtrW(window.0, GCLP_HBRBACKGROUND) as isize != wanted {
            SetClassLongPtrW(window.0, GCLP_HBRBACKGROUND, wanted);
        }
    }
}

/// The property on each window that holds what [`control`] and [`theme`]
/// gave it, in the bits below. Windows removes it with the window, and it
/// holds a number, so nothing leaks.
const RECORD: PCWSTR = w!("gozler.dark");
/// It has the dark look.
const DARK_LOOK: usize = 1;
/// It asked for the "Explorer" visual style, whose dark form it gets.
const EXPLORER: usize = 2;
/// Its sunken edge is a thin border while dark ([`edge`]).
const THIN_EDGE: usize = 4;
/// Its list colours are the system colours that [`control`] set.
const SYSTEM_COLOURS: usize = 8;
/// [`theme`] gave the top-level window its dark menus and title bar. It is
/// apart from [`DARK_LOOK`], because a combo box's list gets both
/// [`control`] and [`theme`].
const DARK_FRAME: usize = 16;

fn record(window: Hwnd) -> usize {
    // SAFETY: plain values; a window without the property gives 0.
    unsafe { GetPropW(window.0, RECORD) }.0 as usize
}

fn set_record(window: Hwnd, record: usize) {
    // SAFETY: plain values; the property holds a number, not a pointer.
    let _ = unsafe { SetPropW(window.0, RECORD, Some(HANDLE(record as *mut _))) };
}

/// Themes the control `control` for the mode, unless it has it: its
/// visual style, the colours that a list, a tree, a link and a rich text
/// box take by message, its class brush, and a combo box's list. A
/// control that never was dark has nothing to undo, so light costs one
/// test.
pub(crate) fn control(control: Hwnd) {
    let record = record(control);
    let dark = is_dark();
    if (record & DARK_LOOK != 0) == dark {
        return;
    }
    let class = class_name(control);
    let (family, classes) = if dark && class == "msctls_progress32" {
        progress_style(control)
    } else {
        let family = if dark {
            dark_family(control, &class, record)
        } else if record & EXPLORER != 0 {
            Some(w!("Explorer"))
        } else {
            None
        };
        (family.unwrap_or(PCWSTR::null()), PCWSTR::null())
    };
    // SAFETY: plain values; a missing visual style leaves the classic look,
    // and a null name gives the control its own style back.
    let _ = unsafe { SetWindowTheme(control.0, family, classes) };
    let mut record = record ^ DARK_LOOK;
    match class.as_str() {
        "syslistview32" => {
            record = edge(control, list_colours(control, record));
            if dark {
                header_text(control);
            }
            // A list made in code has a header that no walk reaches.
            if let Some(header) = header(control) {
                self::control(header);
            }
        }
        "systreeview32" => tree_colours(control),
        "msctls_progress32" => progress_colours(control),
        "button" if partial_palette().is_some() => button::paint_text(control),
        // `DarkMode_Explorer` draws a light edge around a text box.
        "edit" if scrolls(control) && (partial_palette().is_some() || record & THIN_EDGE != 0) => {
            record = edge(control, record);
        }
        "syslink" => link_colours(control),
        "richedit50w" => {
            let (system, color) = palette().map_or((1, 0), |palette| (0, palette.window.0));
            super::controls::send(control, EM_SETBKGNDCOLOR, system, color as isize);
        }
        "combobox" => {
            let mut info = COMBOBOXINFO {
                cbSize: size_of::<COMBOBOXINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` is a local with its size set, which the call
            // fills in.
            if unsafe { GetComboBoxInfo(control.0, &mut info) }.is_ok() {
                self::control(Hwnd(info.hwndList));
            }
        }
        _ => {}
    }
    keep_class_brush(control);
    set_record(control, record);
}

/// The dark visual style of `control`, of `class`, or `None` for a class
/// that has none and keeps its own look. A window of Gozler's own class
/// gets `DarkMode_Explorer` for its scroll bars. A list view gets it too,
/// because `DarkMode_DarkTheme` draws a light line inside each column's
/// right edge, which also cuts the cell's text short.
fn dark_family(control: Hwnd, class: &str, record: usize) -> Option<PCWSTR> {
    if record & EXPLORER != 0 || ground_of(control).is_some() {
        return Some(w!("DarkMode_Explorer"));
    }
    if partial_palette().is_some() {
        return match class {
            "combobox" => Some(w!("DarkMode_CFD")),
            // It draws the dark edge, but no dark scroll bar.
            "edit" if !scrolls(control) => Some(w!("DarkMode_CFD")),
            "sysheader32" => Some(w!("DarkMode_ItemsView")),
            "toolbarwindow32" => Some(w!("DarkMode")),
            "button" | "edit" | "listbox" | "combolbox" | "msctls_updown32"
            | "tooltips_class32" | "systreeview32" | "syslistview32" | "richedit50w" => {
                Some(w!("DarkMode_Explorer"))
            }
            _ => None,
        };
    }
    match class {
        "button" | "edit" | "combobox" | "listbox" | "static" | "msctls_statusbar32"
        | "toolbarwindow32" | "msctls_updown32" | "sysheader32" | "syslink"
        | "tooltips_class32" | "systabcontrol32" => Some(w!("DarkMode_DarkTheme")),
        "systreeview32" | "syslistview32" | "richedit50w" | "combolbox" => {
            Some(w!("DarkMode_Explorer"))
        }
        _ => None,
    }
}

/// Whether `control` has a vertical scroll bar by its style.
fn scrolls(control: Hwnd) -> bool {
    // SAFETY: plain values; a stale handle gives 0.
    let style = unsafe { GetWindowLongPtrW(control.0, GWL_STYLE) };
    style & WS_VSCROLL.0 as isize != 0
}

/// The dark visual style of the progress bar `bar` and the class to take
/// from it, because a bar asks the dark styles by names that they lack, and
/// then draws the classic look, which stays light. Windows keeps one style
/// for a bar that measures and another for a bar that only moves; with the
/// first, a moving bar looks full. Empty names turn the visual style off,
/// and only a bar without one takes [`progress_colours`].
fn progress_style(bar: Hwnd) -> (PCWSTR, PCWSTR) {
    if partial_palette().is_some() {
        return (w!(""), w!(""));
    }
    // SAFETY: plain values; a stale handle gives 0.
    let style = unsafe { GetWindowLongPtrW(bar.0, GWL_STYLE) };
    let family = if style & PBS_MARQUEE as isize != 0 {
        w!("DarkMode_DarkTheme_Indeterminate")
    } else {
        w!("DarkMode_DarkTheme")
    };
    (family, w!("Progress"))
}

/// A progress bar's fill, yellow while it is paused, and its track, where
/// Windows draws it without a visual style; elsewhere Windows ignores them,
/// and they go back to its own.
pub(super) fn progress_colours(bar: Hwnd) {
    let (fill, track) = match partial_palette() {
        Some(_) => {
            let paused = super::controls::send(bar, PBM_GETSTATE, 0, 0) == PBST_PAUSED as isize;
            let fill = if paused {
                super::gdi::severity_color(gozler_core::alarm::Severity::Elevated)
            } else {
                rgb(60, 129, 160)
            };
            (fill.0 as isize, rgb(61, 61, 61).0 as isize)
        }
        None => (CLR_DEFAULT, CLR_DEFAULT),
    };
    super::controls::send(bar, PBM_SETBARCOLOR, 0, fill);
    super::controls::send(bar, PBM_SETBKCOLOR, 0, track);
}

/// Themes `control` again after its owner changed a window style that its
/// dark look depends on. A light control follows its style by itself.
pub(crate) fn restyle(control: Hwnd) {
    let record = record(control);
    if record & DARK_LOOK != 0 {
        set_record(control, record & !DARK_LOOK);
        self::control(control);
    }
}

/// The class name of `window`, in lower case.
fn class_name(window: Hwnd) -> String {
    let mut name = [0u16; 64];
    // SAFETY: `name` is a local whose length the call is given.
    let length = unsafe { GetClassNameW(window.0, &mut name) };
    let length = usize::try_from(length).unwrap_or(0).min(name.len());
    String::from_utf16_lossy(&name[..length]).to_ascii_lowercase()
}

/// Gives `list`, a list view or a text box with a scroll bar, a thin border
/// for its sunken edge while dark, and the edge back while light. Windows draws the edge in light mode's
/// colour under the dark styles too, and the thin border in a darker grey.
/// A list's first column takes the change of the width inside, so columns
/// that fill the list still do. Returns the record with that noted.
fn edge(list: Hwnd, record: usize) -> usize {
    let dark = is_dark();
    let before = list.client_size().width;
    // SAFETY: plain values; a stale handle gives 0.
    let (style, extended) = unsafe {
        (
            GetWindowLongPtrW(list.0, GWL_STYLE),
            GetWindowLongPtrW(list.0, GWL_EXSTYLE),
        )
    };
    let (sunken, border) = (WS_EX_CLIENTEDGE.0 as isize, WS_BORDER.0 as isize);
    let (style, extended) = if dark && extended & sunken != 0 {
        (style | border, extended & !sunken)
    } else if !dark && record & THIN_EDGE != 0 {
        (style & !border, extended | sunken)
    } else {
        return record;
    };
    // SAFETY: plain values on a window of this thread; the frame is measured
    // again for the new styles.
    unsafe {
        SetWindowLongPtrW(list.0, GWL_STYLE, style);
        SetWindowLongPtrW(list.0, GWL_EXSTYLE, extended);
        let _ = SetWindowPos(
            list.0,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    // A list that has no column yet answers 0, and its owner fits it later;
    // a text box answers 0 too.
    let column = super::controls::send(list, LVM_GETCOLUMNWIDTH, 0, 0);
    let change = (list.client_size().width - before).0 as isize;
    if column > 0 && change != 0 && !ListView(list).border_changed() {
        super::controls::send(list, LVM_SETCOLUMNWIDTH, 0, column + change);
    }
    record ^ THIN_EDGE
}

/// A list view's ground, its text's ground and its text: the palette's
/// while dark, and the system colours while light, which a high contrast
/// change sets again ([`show`]). Returns the record with that noted.
fn list_colours(list: Hwnd, record: usize) -> usize {
    let (ground, text, record) = match palette() {
        Some(palette) => (
            palette.window,
            palette.window_text,
            record & !SYSTEM_COLOURS,
        ),
        None => {
            SET_LIGHT.set(true);
            let system = |index| {
                // SAFETY: plain values.
                COLORREF(unsafe { GetSysColor(index) })
            };
            (
                system(COLOR_WINDOW),
                system(COLOR_WINDOWTEXT),
                record | SYSTEM_COLOURS,
            )
        }
    };
    for (message, color) in [
        (LVM_SETBKCOLOR, ground),
        (LVM_SETTEXTBKCOLOR, ground),
        (LVM_SETTEXTCOLOR, text),
    ] {
        super::controls::send(list, message, 0, color.0 as isize);
    }
    record
}

/// Windows' own colour, for the controls that take a colour by message.
const CLR_DEFAULT: isize = 0xFF00_0000;

/// A tree's ground, text and lines: the palette's while dark; while light,
/// -1 and `CLR_DEFAULT` give the tree the system colours back, as
/// documented.
fn tree_colours(tree: Hwnd) {
    const SYSTEM: isize = -1;
    let (ground, text, lines) = palette().map_or((SYSTEM, SYSTEM, CLR_DEFAULT), |palette| {
        (
            palette.list.0 as isize,
            palette.window_text.0 as isize,
            palette.gray.0 as isize,
        )
    });
    for (message, color) in [
        (TVM_SETBKCOLOR, ground),
        (TVM_SETTEXTCOLOR, text),
        (TVM_SETLINECOLOR, lines),
    ] {
        super::controls::send(tree, message, 0, color);
    }
}

/// A link's text is dark blue in every visual style, so while dark each
/// link of the control draws in the label's text colour instead
/// (`LIS_DEFAULTCOLORS`), and while light in its own.
pub(super) fn link_colours(link: Hwnd) {
    let dark = is_dark();
    for index in 0.. {
        let item = LITEM {
            mask: LIF_ITEMINDEX | LIF_STATE,
            iLink: index,
            state: if dark {
                LIS_DEFAULTCOLORS
            } else {
                Default::default()
            },
            stateMask: LIS_DEFAULTCOLORS,
            ..Default::default()
        };
        // SAFETY: `item` outlives the call, which reads it; an index past
        // the last link fails.
        let set = unsafe { super::controls::send_pointer(link, LM_SETITEM, 0, &raw const item) };
        if set == 0 {
            break;
        }
    }
}

/// A list view's header, once the list has one.
fn header(list: Hwnd) -> Option<Hwnd> {
    let header = super::controls::send(list, LVM_GETHEADER, 0, 0);
    (header != 0).then_some(Hwnd(HWND(header as *mut _)))
}

/// Has a list view's header draw its text in the palette's colour while
/// dark: the header takes its ground from the visual style and its text
/// colour from the system colour, and asks its parent, the list view.
fn header_text(list: Hwnd) {
    // SAFETY: this thread owns the list; the stateless subclass removes
    // itself at WM_NCDESTROY, and setting it again only replaces it.
    let _ = unsafe { SetWindowSubclass(list.0, Some(header_procedure), 0, 0) };
}

unsafe extern "system" fn header_procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_NOTIFY
        && let Some(palette) = palette()
    {
        // SAFETY: plain values.
        let header = unsafe { SendMessageW(hwnd, LVM_GETHEADER, None, None) }.0;
        // SAFETY: a WM_NOTIFY's lparam points to an NMHDR, valid for the
        // message.
        let notify = unsafe { &*(lparam.0 as *const NMHDR) };
        if notify.code == NM_CUSTOMDRAW && notify.hwndFrom.0 as isize == header {
            // SAFETY: a header's custom draw carries an NMCUSTOMDRAW.
            let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
            if draw.dwDrawStage == CDDS_PREPAINT {
                return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
            }
            if draw.dwDrawStage == CDDS_ITEMPREPAINT {
                // SAFETY: the header's DC for this item.
                unsafe { SetTextColor(draw.hdc, palette.window_text) };
                // CDRF_DODEFAULT: the header draws the item itself.
                return LRESULT(0);
            }
        }
    }
    if message == WM_NCDESTROY {
        // SAFETY: the list gets no message after this one.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(header_procedure), 0) };
    }
    // SAFETY: the parameters are the ones Windows passed.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// Paints Fluent's divider over the column lines of a dark list whose custom
/// draw `lparam` starts: the visual style draws them much lighter and has no
/// colour to set. The list has drawn its ground and the lines by then, and no
/// row yet, so a row's fill still covers its part of the line.
///
/// # Safety
/// `lparam` is a `WM_NOTIFY`'s, whose structure is valid for the message.
pub(super) unsafe fn column_lines(lparam: LPARAM) {
    // SAFETY: the caller's promise.
    let code = unsafe { (*(lparam.0 as *const NMHDR)).code };
    if code != NM_CUSTOMDRAW {
        return;
    }
    // SAFETY: every control's custom draw starts with an NMCUSTOMDRAW.
    let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
    if draw.dwDrawStage != CDDS_PREPAINT {
        return;
    }
    let Some(palette) = palette() else {
        return;
    };
    let list = Hwnd(draw.hdr.hwndFrom);
    if !list.is_class("SysListView32")
        || super::controls::send(list, LVM_GETVIEW, 0, 0) != LV_VIEW_DETAILS as isize
    {
        return;
    }
    let Some(header) = header(list) else {
        return;
    };
    // The header moves left as the list scrolls sideways.
    let scrolled = header.rect_in(list).x.0;
    let width = column_line_of(list).0;
    let bottom = list.client_size().height.0;
    let (ground, divider) = (brush(palette.window), brush(palette.divider));
    for index in 0.. {
        let mut column = RECT::default();
        // SAFETY: `column` is a local that the header fills in.
        let found = unsafe {
            super::controls::send_pointer(header, HDM_GETITEMRECT, index, &raw mut column)
        };
        if found == 0 {
            break;
        }
        // In a column narrower than its line, Windows starts the line at the
        // column's left edge.
        let left = scrolled + column.left.max(column.right - width);
        let line = RECT {
            left,
            top: 0,
            right: left + width,
            bottom,
        };
        // SAFETY: the list's DC for the length of its paint.
        unsafe {
            FillRect(draw.hdc, &line, ground);
            // One pixel, under the header's own divider.
            FillRect(
                draw.hdc,
                &RECT {
                    left: line.right - 1,
                    ..line
                },
                divider,
            );
        }
    }
}

/// Gives a control the "Explorer" visual style, which a list or a tree
/// asks for, or its dark form while dark, and records the wish, so a flip
/// finds it.
pub(crate) fn explorer(control: Hwnd) {
    let record = record(control) | EXPLORER;
    set_record(control, record);
    let family = if record & DARK_LOOK != 0 {
        w!("DarkMode_Explorer")
    } else {
        w!("Explorer")
    };
    // SAFETY: plain values; a missing visual style leaves the classic look.
    let _ = unsafe { SetWindowTheme(control.0, family, PCWSTR::null()) };
    // A report list makes its header with its columns, after it was themed.
    if let Some(header) = header(control) {
        self::control(header);
    }
}

/// Themes every control inside `window`, such as a dialog's from its
/// template, before the window shows. While light, a new control has
/// nothing to undo, so the walk is skipped.
pub(crate) fn descendants(window: Hwnd) {
    if !is_dark() {
        return;
    }
    let mut controls = Vec::new();
    super::dialog::add_descendants(window, &mut controls);
    for control in controls {
        self::control(control);
    }
}

/// Gives the top-level window `window` what belongs to it, unless it has
/// it: dark mode for its menus and scroll bars, a dark title bar, and its
/// class brush. Then it themes the thread's tooltips, which are owned
/// popups that no walk of the window reaches, such as the ones a list, a
/// toolbar and a status bar make for themselves. A window calls it once its
/// controls exist, before it shows.
pub(crate) fn theme(window: Hwnd) {
    let record = record(window);
    let dark = is_dark();
    if (record & DARK_FRAME != 0) != dark {
        set_record(window, record ^ DARK_FRAME);
        /// The attribute's number before Windows 10 2004, which rejects
        /// today's.
        const DARK_TITLE_BEFORE_2004: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(19);
        let value = BOOL::from(dark);
        // SAFETY: plain values, and the attribute's value, which the call
        // reads; a Windows that does not know the attribute rejects it.
        unsafe {
            if let Some(uxtheme) = uxtheme() {
                let _ = (uxtheme.allow_for_window)(window.0, value);
            }
            let set_title = |attribute| {
                DwmSetWindowAttribute(
                    window.0,
                    attribute,
                    (&raw const value).cast(),
                    size_of::<BOOL>() as u32,
                )
            };
            let _ = set_title(DWMWA_USE_IMMERSIVE_DARK_MODE)
                .or_else(|_| set_title(DARK_TITLE_BEFORE_2004));
            // The title bar keeps its colour until the frame is drawn again,
            // which [`show`] leaves to the presenter's pass, so the frame
            // and the client switch together.
            if window.is_visible() {
                let _ = SetWindowPos(
                    window.0,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED
                        | SWP_NOREDRAW
                        | SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE,
                );
            }
        }
    }
    keep_class_brush(window);
    for tip in thread_windows()
        .into_iter()
        .filter(|tip| class_name(*tip) == "tooltips_class32")
    {
        control(tip);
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
    let mut windows = Vec::new();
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

/// Shows the thread's windows dark or light (DESIGN.md: Look). Every entry
/// point runs it after the model decided, and it stops when nothing
/// changed. A flip themes every window and control, then sends each
/// top-level window `WM_SYSCOLORCHANGE`, which means to Gozler's windows
/// that the colours behind `gdi::system_color` changed, and marks each for
/// the presenter's one paint pass when the update ends. Run at start, before
/// any window exists, it sets the mode that the first windows are created
/// in.
pub(crate) fn show(dark: bool) {
    if DARK.replace(dark) == dark {
        if !dark && SET_LIGHT.get() {
            // The system colours may have changed, as high contrast changes
            // them, and the lists hold the old ones.
            for window in thread_windows() {
                let mut controls = Vec::new();
                super::dialog::add_descendants(window, &mut controls);
                for list in controls
                    .into_iter()
                    .filter(|control| record(*control) & SYSTEM_COLOURS != 0)
                {
                    list_colours(list, record(list));
                }
            }
        }
        return;
    }
    if dark {
        // The model asks for dark only where `styles` found some. If they
        // went since, the constants of `Partial` still give a whole palette.
        let styles = styles().unwrap_or(Styles::Partial);
        PALETTE.set(Some(Palette::read(styles)));
    }
    if let Some(uxtheme) = uxtheme() {
        // SAFETY: plain values; 2 forces dark and 3 light, so the menus
        // follow Gozler, not Windows' app mode.
        unsafe {
            (uxtheme.set_preferred_app_mode)(if dark { 2 } else { 3 });
            (uxtheme.flush_menu_themes)();
        }
    }
    let windows: Vec<Hwnd> = thread_windows()
        .into_iter()
        .filter(|window| {
            !super::present::is_cover(*window) && class_name(*window) != "tooltips_class32"
        })
        .collect();
    // The main window's handlers of the messages below can paint before
    // the update ends, so the cover holds the old picture from the start.
    for &window in &windows {
        let size = window.client_size();
        super::present::cover_now(window, i64::from(size.width.0) * i64::from(size.height.0));
    }
    for &window in &windows {
        let mut controls = Vec::new();
        super::dialog::add_descendants(window, &mut controls);
        for control in controls {
            // A new visual style repaints the control at once; the
            // presenter paints them all in one pass instead.
            super::present::mark_after(control, || self::control(control));
        }
        theme(window);
    }
    for &window in &windows {
        // SAFETY: plain values; the windows are this thread's.
        unsafe { SendMessageW(window.0, WM_SYSCOLORCHANGE, None, None) };
    }
    for &window in &windows {
        // SAFETY: plain values; the presenter paints what is marked when
        // the update ends.
        let _ = unsafe {
            RedrawWindow(
                Some(window.0),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
            )
        };
    }
}

/// `WM_UAHDRAWMENU`: Windows asks a window to draw its menu bar's ground.
/// Undocumented; programs have used it since Windows Vista.
const WM_UAHDRAWMENU: u32 = 0x91;
/// `WM_UAHDRAWMENUITEM`: Windows asks a window to draw one menu bar item.
const WM_UAHDRAWMENUITEM: u32 = 0x92;

/// `UAHMENU`, as the public descriptions of the messages give it.
#[repr(C)]
struct UahMenu {
    menu: HMENU,
    dc: HDC,
    _flags: u32,
}

/// `UAHDRAWMENUITEM`: a `DRAWITEMSTRUCT`, the menu, and the item's position
/// and metrics, of which only the position is read.
#[repr(C)]
struct UahDrawMenuItem {
    draw: DRAWITEMSTRUCT,
    menu: UahMenu,
    position: i32,
}

/// Paints the colours of `window`'s menu bar while dark, because Windows
/// has no dark menu bar: the bar's ground, each item, and the line under
/// the bar that Windows draws light. The bar stays Windows': its items,
/// sizes, keyboard, menus and accessibility. `None` for every other
/// message, while light, and for a message whose structure does not match
/// the window's menu, so Windows draws the bar itself.
///
/// # Safety
/// `wparam` and `lparam` are the parameters Windows sent with `message` to
/// `window`.
pub(crate) unsafe fn menu_bar(
    window: Hwnd,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !matches!(
        message,
        WM_UAHDRAWMENU | WM_UAHDRAWMENUITEM | WM_NCPAINT | WM_NCACTIVATE
    ) {
        return None;
    }
    let colours = palette()?.menu_bar;
    // SAFETY: plain values; a window without a menu bar gives null.
    let menu = unsafe { GetMenu(window.0) };
    if menu.is_invalid() {
        return None;
    }
    match message {
        WM_UAHDRAWMENU => {
            // SAFETY: the message's lparam is a UAHMENU, valid for the
            // message; the menu check catches a structure that moved.
            let bar = unsafe { &*(lparam.0 as *const UahMenu) };
            if bar.menu != menu {
                return None;
            }
            draw_menu_bar(window, bar.dc, colours);
            Some(LRESULT(1))
        }
        WM_UAHDRAWMENUITEM => {
            // SAFETY: as above, a UAHDRAWMENUITEM, which the checks test.
            let item = unsafe { &*(lparam.0 as *const UahDrawMenuItem) };
            if item.draw.CtlType != ODT_MENU || item.menu.menu != menu {
                return None;
            }
            draw_menu_item(item, colours);
            Some(LRESULT(1))
        }
        WM_NCPAINT | WM_NCACTIVATE => {
            // SAFETY: the parameters are the ones Windows passed.
            let answer = unsafe { DefWindowProcW(window.0, message, wparam, lparam) };
            draw_bar_line(window, colours);
            Some(answer)
        }
        _ => None,
    }
}

/// The menu bar's rectangle in `window`'s coordinates, which its DCs use.
fn bar_rect(window: Hwnd) -> Option<RECT> {
    let mut info = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    let mut frame = RECT::default();
    // SAFETY: locals the calls fill in, `info` with its size set.
    unsafe {
        GetMenuBarInfo(window.0, OBJID_MENU, 0, &mut info).ok()?;
        GetWindowRect(window.0, &mut frame).ok()?;
    }
    let bar = info.rcBar;
    Some(RECT {
        left: bar.left - frame.left,
        top: bar.top - frame.top,
        right: bar.right - frame.left,
        bottom: bar.bottom - frame.top,
    })
}

fn draw_menu_bar(window: Hwnd, dc: HDC, colours: MenuBar) {
    if let Some(bar) = bar_rect(window) {
        // SAFETY: the message's DC, for the length of the message.
        unsafe { FillRect(dc, &bar, brush(colours.ground)) };
    }
}

fn draw_menu_item(item: &UahDrawMenuItem, colours: MenuBar) {
    let mut text = [0u16; 256];
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_STRING | MIIM_DATA,
        dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
        cch: text.len() as u32 - 1,
        ..Default::default()
    };
    let position = u32::try_from(item.position).unwrap_or(u32::MAX);
    // SAFETY: `info` points to `text`, which holds cch units and the NUL.
    let read = unsafe { GetMenuItemInfoW(item.menu.menu, position, true, &mut info) };
    let length = if read.is_ok() {
        (info.cch as usize).min(text.len() - 1)
    } else {
        0
    };
    let title = String::from_utf16_lossy(&text[..length]);
    let state = item.draw.itemState.0;
    let has = |flag: u32| state & flag != 0;
    let ground = if has(ODS_SELECTED.0) {
        colours.open
    } else if has(ODS_HOTLIGHT.0) {
        colours.hot
    } else {
        colours.ground
    };
    let foreground = if has(ODS_INACTIVE.0 | ODS_DISABLED.0 | ODS_GRAYED.0) {
        colours.gray
    } else {
        colours.text
    };
    let mut flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    if has(ODS_NOACCEL.0) {
        flags |= DT_HIDEPREFIX;
    }
    let dc = item.draw.hDC;
    let mut rect = item.draw.rcItem;
    // SAFETY: the message's DC, for the length of the message.
    unsafe {
        FillRect(dc, &rect, brush(ground));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, foreground);
    }
    draw_text(dc, &title, &mut rect, flags);
    // The item that shows only an icon, centred, in the colour its text
    // would have; a title has no glyph.
    let side = bar_icon_side(item.menu.menu);
    let icon =
        Glyph::from_data(info.dwItemData).and_then(|glyph| glyph_icon(glyph, side, foreground));
    if let Some(icon) = icon {
        let left = (rect.left + rect.right - side.0) / 2;
        let top = (rect.top + rect.bottom - side.0) / 2;
        // SAFETY: the message's DC, and an icon that lives as long as the
        // thread.
        let _ = unsafe { DrawIconEx(dc, left, top, icon, side.0, side.0, 0, None, DI_NORMAL) };
    }
}

/// Covers the light line that Windows draws under the menu bar, after it
/// drew the frame.
fn draw_bar_line(window: Hwnd, colours: MenuBar) {
    let Some(bar) = bar_rect(window) else {
        return;
    };
    let line = RECT {
        top: bar.bottom,
        bottom: bar.bottom + 1,
        ..bar
    };
    // SAFETY: the window's DC is released before this returns.
    unsafe {
        let dc = GetWindowDC(Some(window.0));
        if dc.is_invalid() {
            return;
        }
        FillRect(dc, &line, brush(colours.ground));
        ReleaseDC(Some(window.0), dc);
    }
}
