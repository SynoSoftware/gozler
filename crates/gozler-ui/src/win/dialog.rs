//! Modal dialogs from the .rc templates, their pages, and message boxes.
//! Windows runs a template dialog's modal loop, its Tab order, `Enter` and
//! `Esc`, and scales it to its monitor's DPI. [`run_modal`] sets the
//! dialog's title and captions, gives its push buttons one width, focuses
//! the control that its [`DialogProc`] names, keeps the fonts the dialog's
//! controls use until it ends, and ends it on an OK or Cancel that its
//! procedure leaves alone. A page, such as Settings > General, is a child
//! dialog of its own template inside the dialog ([`create_page`]), whose
//! controls the dialog's procedure handles. [`ask`], [`choose`],
//! [`error_box`] and [`info_box`] show gozler's one message box, a dialog
//! of this kind too.

mod message;
mod resizing;

pub(crate) use message::{ask, choose, error_box, info_box};
pub(crate) use resizing::{Anchor, Resizing};

use super::controls::{Balloon, Button, ListView, TreeItem, has_image, send};
use super::gdi::{Font, StaticColors, TextMeter, icons_shown};
use super::notify::{DispInfo, InfoTip};
pub(crate) use super::wake::REPLY;
use super::{Hwnd, wide};
use crate::core::captions::{ButtonIcon, DialogCaptions, DialogItem, SETTINGS_NOTES};
use crate::core::commands::Keystroke;
use crate::core::glyph::Glyph;
use crate::core::ids::{ControlId, DialogId};
use crate::core::layout::{self, Px, Rect, Size};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    BCN_DROPDOWN, BS_SPLITBUTTON, EMF_CENTERED, LVIF_STATE, LVIS_STATEIMAGEMASK, LVN_BEGINDRAG,
    LVN_COLUMNCLICK, LVN_ENDLABELEDITW, LVN_GETDISPINFOW, LVN_GETEMPTYMARKUP, LVN_GETINFOTIPW,
    LVN_ITEMCHANGED, LVN_ODCACHEHINT, NM_CLICK, NM_DBLCLK, NM_RETURN, NMHDR, NMLISTVIEW,
    NMLVDISPINFOW, NMLVEMPTYMARKUP, NMLVGETINFOTIPW, NMTREEVIEWW, NMTVITEMCHANGE, TVE_EXPAND,
    TVIS_STATEIMAGEMASK, TVN_ITEMCHANGEDW, TVN_ITEMEXPANDINGW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, BS_TYPEMASK, CBN_EDITCHANGE, CBN_SELCHANGE,
    CBN_SELENDOK, CBS_DROPDOWN, CreateDialogParamW, DM_GETDEFID, DM_SETDEFID, DialogBoxParamW,
    EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS, EN_UPDATE, EndDialog, EnumChildWindows, GWL_STYLE,
    GetDlgCtrlID, GetDlgItem, GetParent, GetWindowLongPtrW, IDOK, MINMAXINFO, MapDialogRect,
    SendMessageW, SetWindowLongPtrW, WA_INACTIVE, WINDOW_LONG_PTR_INDEX, WM_ACTIVATE, WM_COMMAND,
    WM_CONTEXTMENU, WM_CTLCOLORMSGBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_ENABLE,
    WM_GETMINMAXINFO, WM_INITDIALOG, WM_MOVE, WM_NCDESTROY, WM_NOTIFY, WM_SIZE, WM_SYSCOLORCHANGE,
    WM_TIMER,
};
use windows::core::{BOOL, PCWSTR};

/// `DWLP_USER`: the dialog's pointer-sized slot after its result and its
/// procedure.
const DWLP_USER: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(2 * size_of::<isize>() as i32);

/// `DWLP_MSGRESULT`: the dialog's answer to the message it handled.
const DWLP_MSGRESULT: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(0);

/// A dialog message decoded for its handler.
pub(crate) enum DialogMessage {
    /// A click on the button or check box `id`, or on the drop-down button
    /// `id`, which asks for its menu; or OK and Cancel, which are 1 and 2,
    /// from `Enter` and `Esc`.
    Command {
        id: u16,
    },
    /// The control `id` holds another value: an edit control's or a combo
    /// box's text, a list's selection, or a date picker's date or check box.
    Edited {
        id: u16,
    },
    /// The edit control `id` is about to draw a change of its text
    /// (`EN_UPDATE`): a handler that refuses the change puts the text back
    /// here, before it shows, which `Edited` comes too late for.
    Updating {
        id: u16,
    },
    /// The person chose the selected item of the drop-down list `id`
    /// (`CBN_SELENDOK`).
    Chosen {
        id: u16,
    },
    /// A key pressed in the control `target` of a dialog that
    /// [`super::window::own_keys`] names, before the dialog's own keys; a
    /// handler that takes it keeps it from the control.
    Key {
        target: Hwnd,
        keystroke: Keystroke,
    },
    /// As [`DialogMessage::Key`], for a key that types a character but that
    /// no [`Keystroke`] names, such as `;`.
    UnnamedKey {
        target: Hwnd,
    },
    /// A click on the header of column `column` of the list view `id`.
    ColumnClicked {
        id: u16,
        column: usize,
    },
    /// The context menu of `target`, at a screen point, or `None` for the
    /// keyboard's.
    ContextMenu {
        target: Hwnd,
        at: Option<(i32, i32)>,
    },
    /// The person picked an item from the list of the combo box `id` that
    /// they also type in, whose text the box shows only after this message;
    /// [`super::controls::ComboBox::picked`] reads it.
    Picked {
        id: u16,
    },
    /// The edit control `id` got the focus, or lost it.
    Focus {
        id: u16,
        focused: bool,
    },
    /// A [`super::shortcut::Capture`] caught keys: whether the Windows key
    /// was held, and the others, or `None` when no shortcut can be them.
    KeysCaptured {
        capture: usize,
        windows: bool,
        keystroke: Option<Keystroke>,
    },
    /// A click or `Enter` on the SysLink control `id`.
    LinkActivated {
        id: u16,
    },
    /// A double-click on the list view or tree view `id`.
    DoubleClicked {
        id: u16,
    },
    /// The dialog's timer `id`.
    Timer {
        id: usize,
    },
    /// [`post_reply`] said that a reply waits for the dialog.
    Reply,
    /// The dialog takes input again, because a dialog or a message box over
    /// it ended.
    Enabled,
    /// The item `item` of a tree view changed as `change` says.
    Tree {
        item: TreeItem,
        change: TreeChange,
    },
    /// The person started to drag row `row` of the list view `id`.
    RowDragged {
        id: u16,
        row: u64,
    },
    /// The check box of row `row` of the list view `id` changed, by a click,
    /// the space bar or the dialog itself.
    RowChecked {
        id: u16,
        row: usize,
        checked: bool,
    },
    Other,
}

/// What happened to a tree view's item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeChange {
    /// It is about to open and show its children.
    Expanding,
    /// Its check box changed, by a click, the space bar or the dialog
    /// itself.
    Checked,
}

/// What a dialog sets up when it opens, besides its captions.
pub(crate) struct Opened {
    /// The control the focus starts on.
    pub(crate) focus: u16,
    /// The fonts the dialog gave its controls. They live until the dialog
    /// ends, because `WM_SETFONT` does not take ownership.
    pub(crate) fonts: Vec<Font>,
}

/// One dialog's message handling.
pub(crate) trait DialogProc {
    /// Sets what the captions do not, such as a text built from a fact, a
    /// list's items or a font. Runs after the captions are set.
    fn init(&self, dialog: Hwnd) -> Opened;
    /// Answers `true` for a message it handled. An OK or Cancel that it
    /// leaves ends the dialog with that result.
    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool;
    /// The dialog's balloon, which hides when the dialog moves or another
    /// window becomes the active one.
    fn balloon(&self) -> Option<&Balloon> {
        None
    }
    fn list_cell(&self, _id: u16, _row: u64, _column: usize) -> Option<String> {
        None
    }
    /// The check box of row `row` of the virtual list view `id`, whose list
    /// shows boxes (`ListView::show_boxes`); `None` for a row without one.
    /// [`DialogMessage::RowChecked`] tells a press.
    fn row_box(&self, _id: u16, _row: usize) -> Option<bool> {
        None
    }
    /// The icon of row `row` of the virtual list view `id`, an index in the
    /// list's image list; `None` for none.
    fn row_icon(&self, _id: u16, _row: usize) -> Option<i32> {
        None
    }
    fn resized(&self, _dialog: Hwnd) {}
    /// Releases delivery endpoints during WM_DESTROY, before HWND reuse is
    /// possible; a modal state can outlive its native dialog.
    fn closed(&self, _dialog: Hwnd) {}
    fn minimum_size(&self) -> Option<Size> {
        None
    }
    /// What the empty list view `id` says in its empty area, as File
    /// Explorer says that a folder is empty; `None` for nothing.
    fn empty_text(&self, _id: u16) -> Option<String> {
        None
    }
    /// The tooltip of row `row` of the list view `id`, for a list that
    /// shows info tips (`ListView::show_info_tips`); `None` for none.
    fn info_tip(&self, _id: u16, _row: usize) -> Option<String> {
        None
    }
    /// The person typed `name` for row `row` of the list view `id`. Whether
    /// the row takes it.
    fn name_edited(&self, _id: u16, _row: usize, _name: String) -> bool {
        false
    }
    /// The captions a push button can show after the dialog opens, also
    /// those of a page made later, each with whether an icon or the
    /// administrator shield shows beside it, so the buttons are wide enough
    /// for them from the start.
    fn later_captions(&self) -> Vec<(String, bool)> {
        Vec::new()
    }
    /// Places what follows the push buttons' one width `width`, such as
    /// Settings' status bar Cancel. Runs after [`DialogProc::init`], and
    /// again when the dialog itself sizes its buttons anew.
    fn buttons_sized(&self, _dialog: Hwnd, _width: Px) {}
    /// The icon of the push button `id` if it is a Clear button, which
    /// shows only that icon, in its middle, while icons show, and its
    /// caption while they are hidden (DESIGN.md: Look); `None` for any
    /// other button.
    fn clear_glyph(&self, _id: u16) -> Option<Glyph> {
        None
    }
    /// Whether the push button `id` keeps the width and the place its
    /// template gives it, such as a button of Multi-Rename's grid of
    /// placeholders, which copies Total Commander's.
    fn keeps_width(&self, _id: u16) -> bool {
        false
    }
    /// Draws again the icons that the dialog set itself, in the text colour
    /// and at the DPI of now, after the system colours, light and dark or the
    /// dialog's DPI changed. The captions' button icons and the Clear icons
    /// are drawn again already.
    fn icons_outdated(&self, _dialog: Hwnd) {}
}

/// How a dialog ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogEnd {
    Ok,
    Cancel,
}

/// What the dialog procedure reads through `DWLP_USER` while the dialog
/// runs.
struct Running<'a, D> {
    state: &'a D,
    captions: &'a DialogCaptions,
    fonts: RefCell<Vec<Font>>,
}

/// Runs the dialog `dialog` owned by `owner`, until it ends. `state` is
/// borrowed for the dialog's whole life, because this returns only after
/// the dialog closes. Fails when Windows cannot create the dialog, such as
/// when it runs out of resources.
pub(crate) fn run_modal<D: DialogProc>(
    owner: Hwnd,
    dialog: DialogId,
    captions: &DialogCaptions,
    state: &D,
) -> windows::core::Result<DialogEnd> {
    let running = Running {
        state,
        captions,
        fonts: RefCell::new(Vec::new()),
    };
    let _modal = super::present::modal_loop();
    // SAFETY: WM_INITDIALOG stores the pointer to `running`, which outlives
    // the modal loop that this call runs, and its fonts outlive the
    // dialog's controls.
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(PCWSTR::null()).ok().map(Into::into),
            PCWSTR(usize::from(dialog.id()) as *const u16),
            Some(owner.0),
            Some(procedure::<D>),
            LPARAM(std::ptr::from_ref(&running) as isize),
        )
    };
    if super::window::quit_ended_modal(owner) {
        return Ok(DialogEnd::Cancel);
    }
    match result {
        // 0 is an owner that is not a window, -1 any other failure.
        0 | -1 => Err(windows::core::Error::from_thread()),
        result if result == IDOK.0 as isize => Ok(DialogEnd::Ok),
        _ => Ok(DialogEnd::Cancel),
    }
}

/// A modeless dialog's [`Running`], with the state and captions it borrows,
/// which the dialog holds until `WM_NCDESTROY`. `running` comes first, so a
/// pointer to this is a pointer to it, which [`procedure`] reads.
#[repr(C)]
struct Modeless<D: 'static> {
    running: Running<'static, D>,
    _state: Rc<D>,
    _captions: Rc<DialogCaptions>,
}

/// Creates the dialog `dialog` as a hidden top-level window that no window
/// owns and that runs in the thread's message loop, such as SSD wear. Its
/// [`DialogProc`] handles OK and Cancel itself, ending it with
/// [`Hwnd::destroy`], because `EndDialog` ends only a modal dialog. The
/// caller names it in [`super::window::own_keys`], so `Tab`, `Enter` and
/// `Esc` reach it, and shows it.
pub(crate) fn create_modeless<D: DialogProc + 'static>(
    dialog: DialogId,
    captions: DialogCaptions,
    state: Rc<D>,
) -> windows::core::Result<Hwnd> {
    let captions = Rc::new(captions);
    // SAFETY: both point into heap allocations that the same `Modeless`
    // keeps alive and never moves, and `running` is dropped with them.
    let (state_ref, captions_ref) = unsafe { (&*Rc::as_ptr(&state), &*Rc::as_ptr(&captions)) };
    let modeless = Rc::into_raw(Rc::new(Modeless {
        running: Running {
            state: state_ref,
            captions: captions_ref,
            fonts: RefCell::new(Vec::new()),
        },
        _state: state,
        _captions: captions,
    }));
    // SAFETY: WM_INITDIALOG stores the pointer, and WM_NCDESTROY drops the
    // dialog's reference after the last message that reads it. A creation
    // that fails before WM_INITDIALOG leaks this one value.
    let hwnd = unsafe {
        CreateDialogParamW(
            GetModuleHandleW(PCWSTR::null()).ok().map(Into::into),
            PCWSTR(usize::from(dialog.id()) as *const u16),
            None,
            Some(modeless_procedure::<D>),
            LPARAM(modeless as isize),
        )
    }?;
    Ok(Hwnd(hwnd))
}

unsafe extern "system" fn modeless_procedure<D: DialogProc + 'static>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // Each message holds the dialog's state until it returns, so a handler
    // that destroys the dialog, such as Close's, still runs on live state
    // after WM_NCDESTROY drops the dialog's own reference (DESIGN.md:
    // window rule 2).
    // SAFETY: DWLP_USER holds the pointer of create_modeless's
    // `Rc::into_raw` from WM_INITDIALOG until WM_NCDESTROY clears it.
    let _held = unsafe {
        let modeless = GetWindowLongPtrW(hwnd, DWLP_USER) as *const Modeless<D>;
        (!modeless.is_null()).then(|| {
            Rc::increment_strong_count(modeless);
            Rc::from_raw(modeless)
        })
    };
    // SAFETY: the original parameters of this native message.
    let answer = unsafe { procedure::<D>(hwnd, msg, wparam, lparam) };
    if msg == WM_NCDESTROY {
        // SAFETY: as above; no message reads the pointer after this one.
        unsafe {
            let modeless = SetWindowLongPtrW(hwnd, DWLP_USER, 0) as *const Modeless<D>;
            if !modeless.is_null() {
                drop(Rc::from_raw(modeless));
            }
        }
    }
    answer
}

unsafe extern "system" fn procedure<D: DialogProc>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // SAFETY: these are the original parameters of this native message.
    let _context = unsafe { super::watchdog::enter(msg, wparam, lparam) };
    // SAFETY: as above.
    let _update = unsafe { super::present::enter(hwnd, msg, lparam) };
    if msg == WM_INITDIALOG {
        // SAFETY: lparam is the pointer to the `Running` that run_modal
        // passed.
        unsafe { SetWindowLongPtrW(hwnd, DWLP_USER, lparam.0) };
    }
    // SAFETY: DWLP_USER holds the pointer from WM_INITDIALOG, or 0 for the
    // few messages before it.
    let running = unsafe { GetWindowLongPtrW(hwnd, DWLP_USER) } as *const Running<D>;
    if running.is_null() {
        return 0;
    }
    // SAFETY: run_modal's local keeps the `Running` alive while the dialog
    // runs.
    let running = unsafe { &*running };
    let dialog = Hwnd(hwnd);
    let key = super::window::offered_key(msg, wparam, lparam)
        .map(|(target, keystroke)| DialogMessage::Key { target, keystroke })
        .or_else(|| {
            super::window::offered_unnamed_key(msg, wparam, lparam)
                .map(|target| DialogMessage::UnnamedKey { target })
        });
    if let Some(key) = key {
        let taken = running.state.message(dialog, key);
        // SAFETY: plain values; the offer's sender reads the answer.
        unsafe { SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, isize::from(taken)) };
        return isize::from(taken);
    }
    let message = match msg {
        WM_INITDIALOG => {
            // The template's controls first; `open` themes the ones the
            // dialog then makes in code as it makes them.
            super::dark::descendants(dialog);
            thin_dividers(dialog);
            open(dialog, running);
            super::dark::theme(dialog);
            // False: `open` has set the focus.
            return 0;
        }
        WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC => {
            // A dialog procedure answers these with the brush itself.
            return control_colors(msg, wparam, lparam);
        }
        WM_DPICHANGED => {
            // The answer 0 leaves the message to the dialog manager, which
            // then scales the dialog, its controls and their fonts. The icons
            // are drawn again after that.
            dialog.post_deferred();
            return 0;
        }
        WM_SYSCOLORCHANGE | super::window::DEFERRED => {
            // The button icons are in the text colour and at the DPI of when
            // they were set.
            show_glyphs(dialog, running.captions);
            for control in descendants(dialog) {
                show_clear_glyph(control, running.state);
            }
            running.state.icons_outdated(dialog);
            return 0;
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as u16;
            let control = Hwnd(HWND(lparam.0 as *mut _));
            match ((wparam.0 >> 16) & 0xffff) as u32 {
                BN_CLICKED => DialogMessage::Command { id },
                CBN_SELCHANGE if is_editable_combo(control) => DialogMessage::Picked { id },
                // A list box's LBN_SELCHANGE is a combo box's CBN_SELCHANGE.
                EN_CHANGE | CBN_SELCHANGE => DialogMessage::Edited { id },
                EN_UPDATE if control.is_class("Edit") => DialogMessage::Updating { id },
                CBN_SELENDOK => DialogMessage::Chosen { id },
                // A button's BN_DOUBLECLICKED has CBN_EDITCHANGE's code.
                CBN_EDITCHANGE if control.is_class("ComboBox") => DialogMessage::Edited { id },
                EN_SETFOCUS => DialogMessage::Focus { id, focused: true },
                EN_KILLFOCUS => DialogMessage::Focus { id, focused: false },
                _ => DialogMessage::Other,
            }
        }
        WM_NOTIFY => {
            // SAFETY: WM_NOTIFY's lparam points to an NMHDR.
            let typed_row = unsafe { super::notify::typed_row_answer(lparam) };
            if let Some(answer) = typed_row {
                // SAFETY: plain values.
                unsafe { SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, answer) };
                return 1;
            }
            // SAFETY: as above.
            unsafe { super::dark::column_lines(lparam) };
            // SAFETY: WM_NOTIFY's lparam points to an NMHDR.
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            let id = header.idFrom as u16;
            // SAFETY: as above.
            let pressed = unsafe { ListView::pressed_box(lparam.0 as *const NMHDR) }
                .and_then(|row| Some((row, running.state.row_box(id, row)?)));
            let told = match header.code {
                LVN_GETDISPINFOW => {
                    // SAFETY: LVN_GETDISPINFOW supplies this mutable structure
                    // for the duration of the notification.
                    let mut cell = DispInfo(unsafe { &mut *(lparam.0 as *mut NMLVDISPINFOW) });
                    if cell.wants_text()
                        && let Some(text) = running.state.list_cell(id, cell.row(), cell.column())
                    {
                        cell.set_text(&text);
                    }
                    let row = usize::try_from(cell.row()).unwrap_or(usize::MAX);
                    // Only for the row: with an answer for another cell,
                    // even none, the list keeps an icon's space there.
                    if cell.wants_image() && cell.column() == 0 {
                        cell.set_image(running.state.row_icon(id, row));
                    }
                    cell.close_icon_space();
                    if cell.wants_box() {
                        cell.set_box(running.state.row_box(id, row));
                    }
                    return 0;
                }
                LVN_ODCACHEHINT => {
                    ListView(Hwnd(header.hwndFrom)).rows_drawn();
                    return 0;
                }
                LVN_GETEMPTYMARKUP => {
                    let Some(text) = running.state.empty_text(id) else {
                        return 0;
                    };
                    // SAFETY: LVN_GETEMPTYMARKUP's lparam points to an
                    // NMLVEMPTYMARKUP that the list reads once this returns.
                    let markup = unsafe { &mut *(lparam.0 as *mut NMLVEMPTYMARKUP) };
                    markup.dwFlags = EMF_CENTERED;
                    // The list reads the text as markup, in which only a
                    // link's tags mean something, and no caption has one.
                    let text = wide(&text);
                    let length = text.len().min(markup.szMarkup.len());
                    markup.szMarkup[..length].copy_from_slice(&text[..length]);
                    markup.szMarkup[length - 1] = 0;
                    // SAFETY: plain values; true shows the text.
                    unsafe { SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, 1) };
                    return 1;
                }
                LVN_GETINFOTIPW => {
                    // SAFETY: LVN_GETINFOTIPW's lparam points to an
                    // NMLVGETINFOTIPW whose pszText holds cchTextMax
                    // characters, which the list reads once this returns.
                    let tip = InfoTip(unsafe { &mut *(lparam.0 as *mut NMLVGETINFOTIPW) });
                    if let Some(row) = tip.row()
                        && let Some(text) = running.state.info_tip(id, row)
                    {
                        tip.set(&text);
                    }
                    return 0;
                }
                LVN_ENDLABELEDITW => {
                    // SAFETY: LVN_ENDLABELEDITW's lparam points to an
                    // NMLVDISPINFOW.
                    let edited = unsafe { &(*(lparam.0 as *const NMLVDISPINFOW)).item };
                    let taken = match usize::try_from(edited.iItem) {
                        Ok(row) if !edited.pszText.is_null() => {
                            // SAFETY: a text that is not null ends with a zero.
                            let name =
                                String::from_utf16_lossy(unsafe { edited.pszText.as_wide() });
                            running.state.name_edited(id, row, name)
                        }
                        _ => false,
                    };
                    // SAFETY: plain values; true keeps the typed name.
                    unsafe { SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, isize::from(taken)) };
                    return 1;
                }
                LVN_COLUMNCLICK => {
                    // SAFETY: LVN_COLUMNCLICK's lparam points to an
                    // NMLISTVIEW.
                    let notice = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
                    match usize::try_from(notice.iSubItem) {
                        Ok(column) => DialogMessage::ColumnClicked { id, column },
                        Err(_) => DialogMessage::Other,
                    }
                }
                LVN_BEGINDRAG => {
                    // SAFETY: LVN_BEGINDRAG's lparam points to an
                    // NMLISTVIEW.
                    let notice = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
                    match u64::try_from(notice.iItem) {
                        Ok(row) => DialogMessage::RowDragged { id, row },
                        Err(_) => DialogMessage::Other,
                    }
                }
                NM_CLICK | NM_RETURN => DialogMessage::LinkActivated { id },
                NM_DBLCLK => DialogMessage::DoubleClicked { id },
                BCN_DROPDOWN => DialogMessage::Command { id },
                LVN_ITEMCHANGED => {
                    // SAFETY: LVN_ITEMCHANGED's lparam points to an
                    // NMLISTVIEW.
                    let notice = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
                    let boxes = (notice.uNewState ^ notice.uOldState) & LVIS_STATEIMAGEMASK.0;
                    match usize::try_from(notice.iItem) {
                        // A virtual list's boxes change only by a press.
                        Ok(row)
                            if notice.uChanged.contains(LVIF_STATE)
                                && boxes != 0
                                && running.state.row_box(id, row).is_none() =>
                        {
                            DialogMessage::RowChecked {
                                id,
                                row,
                                // The second state image is the ticked box.
                                checked: notice.uNewState & LVIS_STATEIMAGEMASK.0 == 2 << 12,
                            }
                        }
                        _ => DialogMessage::Edited { id },
                    }
                }
                TVN_ITEMEXPANDINGW => {
                    // SAFETY: TVN_ITEMEXPANDINGW's lparam points to an
                    // NMTREEVIEWW.
                    let notice = unsafe { &*(lparam.0 as *const NMTREEVIEWW) };
                    if notice.action == TVE_EXPAND {
                        DialogMessage::Tree {
                            item: TreeItem(notice.itemNew.hItem),
                            change: TreeChange::Expanding,
                        }
                    } else {
                        DialogMessage::Other
                    }
                }
                TVN_ITEMCHANGEDW => {
                    // SAFETY: TVN_ITEMCHANGEDW's lparam points to an
                    // NMTVITEMCHANGE.
                    let notice = unsafe { &*(lparam.0 as *const NMTVITEMCHANGE) };
                    if (notice.uStateNew ^ notice.uStateOld) & TVIS_STATEIMAGEMASK.0 != 0 {
                        DialogMessage::Tree {
                            item: TreeItem(notice.hItem),
                            change: TreeChange::Checked,
                        }
                    } else {
                        DialogMessage::Other
                    }
                }
                _ => DialogMessage::Other,
            };
            match pressed {
                Some((row, ticked)) => DialogMessage::RowChecked {
                    id,
                    row,
                    checked: !ticked,
                },
                None => told,
            }
        }
        WM_TIMER => DialogMessage::Timer { id: wparam.0 },
        WM_CONTEXTMENU => DialogMessage::ContextMenu {
            target: Hwnd(HWND(wparam.0 as *mut _)),
            at: super::window::context_point(lparam),
        },
        WM_DESTROY => {
            running.state.closed(dialog);
            return 0;
        }
        WM_SIZE => {
            running.state.resized(dialog);
            return 0;
        }
        // The balloon stays in its place on the screen, above every program,
        // until it is hidden.
        WM_MOVE => {
            hide_balloon(running.state);
            return 0;
        }
        WM_ACTIVATE => {
            if wparam.0 & 0xffff == WA_INACTIVE as usize {
                hide_balloon(running.state);
            }
            return 0;
        }
        WM_GETMINMAXINFO => {
            if let Some(size) = running.state.minimum_size() {
                // SAFETY: WM_GETMINMAXINFO supplies a mutable MINMAXINFO.
                let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                limits.ptMinTrackSize.x = size.width.0;
                limits.ptMinTrackSize.y = size.height.0;
                return 1;
            }
            return 0;
        }
        REPLY => DialogMessage::Reply,
        WM_ENABLE if wparam.0 != 0 => DialogMessage::Enabled,
        super::wake::CAPTURED => {
            let (capture, windows, keystroke) = super::shortcut::captured(wparam, lparam);
            DialogMessage::KeysCaptured {
                capture,
                windows,
                keystroke,
            }
        }
        _ => DialogMessage::Other,
    };
    let command = if let DialogMessage::Command { id } = message {
        Some(id)
    } else {
        None
    };
    if running.state.message(dialog, message) {
        return 1;
    }
    match command {
        Some(1) => end(dialog, DialogEnd::Ok),
        Some(2) => end(dialog, DialogEnd::Cancel),
        _ => return 0,
    }
    1
}

fn hide_balloon(state: &impl DialogProc) {
    if let Some(balloon) = state.balloon() {
        balloon.hide();
    }
}

/// Sets the captions, lets the dialog set up the rest, and focuses the
/// control it names.
fn open<D: DialogProc>(dialog: Hwnd, running: &Running<D>) {
    dialog.set_text(&running.captions.title);
    for (id, text) in &running.captions.items {
        if let Some(control) = item(dialog, *id) {
            control.set_text(text);
        }
    }
    show_glyphs(dialog, running.captions);
    let opened = running.state.init(dialog);
    let width = size_buttons(dialog, running.state);
    running.state.buttons_sized(dialog, width);
    running.fonts.replace(opened.fonts);
    // A combo box that `init` gave the focus keeps what it selected there.
    if let Some(control) = item(dialog, opened.focus)
        && Hwnd::focused().is_none_or(|focused| focused.parent() != control)
    {
        control.focus();
    }
}

/// Creates the hidden page `page` inside `dialog`, with its captions set.
/// The dialog's procedure receives the page's `WM_COMMAND` and `WM_NOTIFY`,
/// so one [`DialogProc`] handles every page; the pages' control IDs differ
/// from each other's and from the dialog's. The page lives until its
/// dialog ends.
pub(crate) fn create_page(
    dialog: Hwnd,
    page: DialogId,
    captions: &DialogCaptions,
) -> windows::core::Result<Hwnd> {
    // SAFETY: the template is a resource of this module, a child dialog
    // whose procedure reads no state.
    let hwnd = unsafe {
        CreateDialogParamW(
            GetModuleHandleW(PCWSTR::null()).ok().map(Into::into),
            PCWSTR(usize::from(page.id()) as *const u16),
            Some(dialog.0),
            Some(page_procedure),
            LPARAM(0),
        )
    }?;
    let page = Hwnd(hwnd);
    for (id, text) in &captions.items {
        if let Some(control) = item(page, *id) {
            control.set_text(text);
        }
    }
    // After the captions, because a link's text makes its links anew, with
    // their colours as light mode has them.
    super::dark::descendants(page);
    thin_dividers(page);
    show_glyphs(page, captions);
    Ok(page)
}

/// Gives each divider in `window` the one pixel of height that the main
/// window's dividers have, in place of its template's one dialog unit,
/// which is two pixels or more.
fn thin_dividers(window: Hwnd) {
    let moves: Vec<(Hwnd, Rect)> = descendants(window)
        .into_iter()
        .filter(|control| control_id(*control) == ControlId::Divider.id())
        .map(|divider| {
            let rect = divider.rect_in(divider.parent());
            (
                divider,
                Rect {
                    height: Px(1),
                    ..rect
                },
            )
        })
        .collect();
    super::move_children(&moves);
}

/// Gives the push buttons of `dialog`, a dialog or a page, the icons of
/// their captions, again when icons are shown or hidden.
pub(crate) fn show_glyphs(dialog: Hwnd, captions: &DialogCaptions) {
    for (id, glyph) in &captions.glyphs {
        if let Some(button) = Button::of_dialog(dialog, *id) {
            button.set_icon(Some(ButtonIcon::Glyph(*glyph)));
        }
    }
}

unsafe extern "system" fn page_procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // SAFETY: these are the original parameters of this native page message.
    let _context = unsafe { super::watchdog::enter(msg, wparam, lparam) };
    // SAFETY: as above.
    let _update = unsafe { super::present::enter(hwnd, msg, lparam) };
    match msg {
        // False: the hidden page takes no focus when it is created.
        WM_INITDIALOG => 0,
        WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC => control_colors(msg, wparam, lparam),
        WM_COMMAND | WM_NOTIFY => {
            // SAFETY: the dialog receives the message as the page did, with
            // its pointer valid while this call runs.
            unsafe {
                let Ok(dialog) = GetParent(hwnd) else {
                    return 0;
                };
                let answer = SendMessageW(dialog, msg, Some(wparam), Some(lparam)).0;
                // The control reads its answer from the page, so the page
                // gives it the dialog's.
                if msg == WM_NOTIFY {
                    SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, answer);
                }
                answer
            }
        }
        _ => 0,
    }
}

/// Whether `control` is a combo box that the person also types in.
fn is_editable_combo(control: Hwnd) -> bool {
    // SAFETY: plain values.
    let style = unsafe { GetWindowLongPtrW(control.0, GWL_STYLE) };
    control.is_class("ComboBox") && style as u32 & 3 == CBS_DROPDOWN as u32
}

/// Tells `dialog` that the main window holds a reply for it, such as Use
/// Total Commander's, which the dialog then reads.
pub(crate) fn post_reply(dialog: Hwnd) {
    dialog.post(REPLY);
}

/// Ends the dialog; [`run_modal`] returns `end`.
pub(crate) fn end(dialog: Hwnd, end: DialogEnd) {
    let result = match end {
        DialogEnd::Ok => 1,
        DialogEnd::Cancel => 2,
    };
    // SAFETY: plain values.
    let _ = unsafe { EndDialog(dialog.0, result) };
}

/// Enables or disables `dialog`'s OK button, or the button that stands in
/// its place, such as Delete.
pub(crate) fn set_ok_enabled(dialog: Hwnd, enabled: bool) {
    if let Some(ok) = item(dialog, DialogItem::Ok.id()) {
        ok.set_enabled(enabled);
    }
}

/// Enables or disables `control`. A disabled control would keep the focus
/// but take no key, so `next` gets it.
pub(crate) fn set_enabled(control: Hwnd, enabled: bool, next: Hwnd) {
    if !enabled && Hwnd::focused() == Some(control) {
        next.focus();
    }
    control.set_enabled(enabled);
}

/// Makes `id` the button that `Enter` presses in `dialog`.
pub(crate) fn set_default_button(dialog: Hwnd, id: u16) {
    // The answer's low word is the ID that Enter presses now.
    if send(dialog, DM_GETDEFID, 0, 0) as u16 != id {
        send(dialog, DM_SETDEFID, usize::from(id), 0);
    }
}

/// The dialog's control `id`.
pub(crate) fn item(dialog: Hwnd, id: u16) -> Option<Hwnd> {
    // SAFETY: plain values.
    unsafe { GetDlgItem(Some(dialog.0), i32::from(id)) }
        .ok()
        .map(Hwnd)
}

/// Makes `dialog` `extra` wider at `at`, an x of its client area: each
/// control from `at` on moves right, and each that reaches `at`, such as a
/// search box above a list, grows. Call it before the dialog adds controls
/// of its own, such as its pages, which it places itself.
pub(crate) fn widen(dialog: Hwnd, at: Px, extra: Px) {
    for control in descendants(dialog)
        .into_iter()
        .filter(|control| control.parent() == dialog)
    {
        let rect = control.rect_in(dialog);
        if rect.x >= at {
            control.set_rect(Rect {
                x: rect.x + extra,
                ..rect
            });
        } else if rect.right() >= at {
            control.set_rect(Rect {
                width: rect.width + extra,
                ..rect
            });
        }
    }
    // It stays centred where Windows centred it.
    let outer = dialog.screen_rect();
    dialog.set_rect(Rect {
        x: outer.x - Px(extra.0 / 2),
        width: outer.width + extra,
        ..outer
    });
}

/// Makes `dialog` `extra` taller at `at`, a y of its client area, as
/// [`widen`] makes it wider.
pub(crate) fn heighten(dialog: Hwnd, at: Px, extra: Px) {
    let moves: Vec<(Hwnd, Rect)> = (descendants(dialog).into_iter())
        .filter(|control| control.parent() == dialog)
        .map(|control| (control, control.rect_in(dialog)))
        .filter_map(|(control, rect)| {
            let rect = if rect.y >= at {
                Rect {
                    y: rect.y + extra,
                    ..rect
                }
            } else if rect.bottom() >= at {
                Rect {
                    height: rect.height + extra,
                    ..rect
                }
            } else {
                return None;
            };
            Some((control, rect))
        })
        .collect();
    super::move_children(&moves);
    let outer = dialog.screen_rect();
    dialog.set_rect(Rect {
        y: outer.y - Px(extra.0 / 2),
        height: outer.height + extra,
        ..outer
    });
}

/// Gives every push button of `dialog` and of its pages one width
/// (DESIGN.md: Look): 50 DLU, as the templates give them, or the widest
/// of their captions and `state`'s later captions in the current language,
/// placed as [`layout::sized_buttons`] says, and returns that width. Each
/// Clear that `state` names gets its own width ([`layout::clear_width`]),
/// placed the same way, and only its icon while icons show. A button inside
/// another control, such as the status bar's Cancel, keeps its own place,
/// because the control that holds it places it.
pub(crate) fn size_buttons<D: DialogProc>(dialog: Hwnd, state: &D) -> Px {
    let minimum = horizontal_units(dialog, 50);
    let Ok(font) = Font::of(dialog) else {
        return minimum;
    };
    let meter = TextMeter::new(&font);
    let dpi = dialog.dpi();
    let room = |caption: &str, shielded: bool| {
        layout::button_room(
            layout::button_content(meter.width(caption), shielded, dpi),
            dpi,
        )
    };
    let children = descendants(dialog);
    let parents: Vec<Hwnd> = std::iter::once(dialog)
        .chain(
            children
                .iter()
                .copied()
                .filter(|child| child.parent() == dialog && child.is_class("#32770")),
        )
        .collect();
    let children = Children::of(children, &parents, state);
    let width = children
        .buttons
        .iter()
        .map(|&button| {
            let arrow = if button_type(button) == BS_SPLITBUTTON {
                layout::drop_down_arrow(dpi)
            } else {
                Px(0)
            };
            room(&button.text(), has_image(button)) + arrow
        })
        .chain(
            state
                .later_captions()
                .iter()
                .map(|(caption, shielded)| room(caption, *shielded)),
        )
        .fold(minimum, Px::max);
    children.place(dialog, &parents, state, width, &meter);
    width
}

/// Gives the Clear button `clear` only its icon while icons show, and its
/// caption while they are hidden; any other button stays as it is.
fn show_clear_glyph<D: DialogProc>(clear: Hwnd, state: &D) {
    let id = control_id(clear);
    if let Some(glyph) = state.clear_glyph(id)
        && let Some(button) = Button::of_dialog(clear.parent(), id)
    {
        button.set_lone_icon(icons_shown().then_some(glyph));
    }
}

/// Gives the push buttons of `page`, which its dialog made after
/// [`size_buttons`] ran, the `width` that it returned, placed as it placed
/// the other pages' buttons. The dialog's [`DialogProc::later_captions`]
/// names this page's captions, so the width already fits them.
pub(crate) fn size_page_buttons<D: DialogProc>(page: Hwnd, state: &D, width: Px) {
    let Ok(font) = Font::of(page) else {
        return;
    };
    let meter = TextMeter::new(&font);
    Children::of(descendants(page), &[page], state).place(page, &[page], state, width, &meter);
}

/// The controls of a dialog and its pages that [`size_buttons`] places.
struct Children {
    /// The push buttons, which share one width.
    buttons: Vec<Hwnd>,
    /// The Clear buttons, each as wide as its own caption or icon.
    clears: Vec<Hwnd>,
    /// Every other control, which a button's row may shrink.
    others: Vec<Hwnd>,
}

impl Children {
    /// Sorts the `children` whose parent is one of `parents`.
    fn of<D: DialogProc>(children: Vec<Hwnd>, parents: &[Hwnd], state: &D) -> Children {
        let (buttons, others): (Vec<Hwnd>, Vec<Hwnd>) = children
            .into_iter()
            .filter(|child| parents.contains(&child.parent()))
            .filter(|child| !state.keeps_width(control_id(*child)))
            .partition(|child| is_push_button(*child));
        let (clears, buttons): (Vec<Hwnd>, Vec<Hwnd>) = buttons
            .into_iter()
            .partition(|button| state.clear_glyph(control_id(*button)).is_some());
        Children {
            buttons,
            clears,
            others,
        }
    }

    /// Gives the buttons of each of `parents` the width `width`, and each
    /// Clear its own; `units` converts the margin from dialog units.
    fn place<D: DialogProc>(
        self,
        units: Hwnd,
        parents: &[Hwnd],
        state: &D,
        width: Px,
        meter: &TextMeter,
    ) {
        let Children {
            buttons,
            clears,
            others,
        } = self;
        let dpi = units.dpi();
        let margin = horizontal_units(units, 7);
        for &parent in parents {
            let of_parent = |controls: &[Hwnd]| -> (Vec<Hwnd>, Vec<Rect>) {
                controls
                    .iter()
                    .filter(|control| control.parent() == parent)
                    .map(|&control| (control, control.rect_in(parent)))
                    .unzip()
            };
            let (parent_buttons, button_rects) = of_parent(&buttons);
            let (parent_others, other_rects) = of_parent(&others);
            let (placed, shrunk) =
                layout::sized_buttons(&button_rects, &other_rects, width, margin);
            let moves: Vec<(Hwnd, Rect)> = parent_buttons
                .into_iter()
                .zip(placed)
                .chain(
                    shrunk
                        .into_iter()
                        .map(|(index, rect)| (parent_others[index], rect)),
                )
                .collect();
            super::move_children(&moves);
        }
        // After the rows have moved, so the control beside a Clear, such as
        // its box, ends its gap before it.
        for clear in clears {
            let parent = clear.parent();
            show_clear_glyph(clear, state);
            let beside: Vec<Hwnd> = others
                .iter()
                .copied()
                .filter(|control| control.parent() == parent)
                .collect();
            let rects: Vec<Rect> = beside
                .iter()
                .map(|control| control.rect_in(parent))
                .collect();
            let rect = clear.rect_in(parent);
            let caption = meter.width(&clear.text());
            let width = layout::clear_width(caption, icons_shown(), rect.height, dpi);
            let (placed, shrunk) = layout::sized_buttons(&[rect], &rects, width, margin);
            let moves: Vec<(Hwnd, Rect)> = std::iter::once((clear, placed[0]))
                .chain(
                    shrunk
                        .into_iter()
                        .map(|(index, rect)| (beside[index], rect)),
                )
                .collect();
            super::move_children(&moves);
        }
    }
}

/// A dialog's or a page's answer to a `WM_CTLCOLOR*` message: a divider's
/// brush, which fills it, a note's muted text, and otherwise dark mode's
/// colours.
fn control_colors(message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    let id = control_id(Hwnd(HWND(lparam.0 as *mut _)));
    if id == ControlId::Divider.id() {
        return StaticColors::from_wparam(wparam).divider().0;
    }
    if SETTINGS_NOTES.iter().any(|note| note.id() == id) {
        return StaticColors::from_wparam(wparam).note().0;
    }
    super::dark::answer(message, wparam, lparam, super::dark::Ground::Window)
        .map_or(0, |answer| answer.0)
}

/// The control ID of `control`, a dialog's or a page's.
fn control_id(control: Hwnd) -> u16 {
    // SAFETY: plain values; a window without an ID gives 0.
    unsafe { GetDlgCtrlID(control.0) as u16 }
}

/// Every window inside `dialog`, at any depth.
fn descendants(dialog: Hwnd) -> Vec<Hwnd> {
    let mut found = Vec::new();
    add_descendants(dialog, &mut found);
    found
}

/// Adds every window inside `window`, at any depth, to `found`.
pub(super) fn add_descendants(window: Hwnd, found: &mut Vec<Hwnd>) {
    unsafe extern "system" fn add(child: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector that `add_descendants` passed, alive
        // while EnumChildWindows runs.
        unsafe { (*(found.0 as *mut Vec<Hwnd>)).push(Hwnd(child)) };
        BOOL(1)
    }
    let found: *mut Vec<Hwnd> = found;
    // SAFETY: the callback writes only to `found`, which outlives the call.
    let _ = unsafe { EnumChildWindows(Some(window.0), Some(add), LPARAM(found as isize)) };
}

/// Whether `control` is a push button, rather than a check box, an option
/// button or a group box, which are buttons too.
fn is_push_button(control: Hwnd) -> bool {
    control.is_class("Button")
        && matches!(
            button_type(control),
            BS_PUSHBUTTON | BS_DEFPUSHBUTTON | BS_SPLITBUTTON
        )
}

/// Which kind of button `button` is, such as `BS_PUSHBUTTON`.
fn button_type(button: Hwnd) -> i32 {
    // SAFETY: plain values.
    unsafe { GetWindowLongPtrW(button.0, GWL_STYLE) as i32 & BS_TYPEMASK }
}

/// `units` horizontal dialog units of `dialog`, in pixels.
fn horizontal_units(dialog: Hwnd, units: i32) -> Px {
    let mut rect = RECT {
        right: units,
        ..RECT::default()
    };
    // SAFETY: `rect` is a local the call converts in place.
    let _ = unsafe { MapDialogRect(dialog.0, &mut rect) };
    Px(rect.right)
}

/// `units` vertical dialog units of `dialog`, in pixels.
fn vertical_units(dialog: Hwnd, units: i32) -> Px {
    let mut rect = RECT {
        bottom: units,
        ..RECT::default()
    };
    // SAFETY: `rect` is a local the call converts in place.
    let _ = unsafe { MapDialogRect(dialog.0, &mut rect) };
    Px(rect.bottom)
}
