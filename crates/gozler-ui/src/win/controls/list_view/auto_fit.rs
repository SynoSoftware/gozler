//! A list view whose columns fit by themselves, so its owner sets no width
//! and forwards no event (DESIGN.md: Results list). [`ColumnSizing`] decides
//! when the columns fill and how wide each gets; this reads the headers and
//! the cells back from the list, whose owner answers for a virtual list.
//! Search and the panels measure for themselves, because a list view cannot
//! tell their bold parts and short headers.

use super::ListView;
use crate::core::layout::column_sizing::{
    ColumnFit, ColumnSizing, FILL_DELAY_MS, Fill, FillColumn, NewRows,
};
use crate::core::layout::{Px, cell_text_inset, icon};
use crate::win::controls::{send, send_pointer};
use crate::win::gdi::{Font, TextMeter, icons_shown};
use crate::win::{Hwnd, present, window};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::{
    HDM_GETITEMCOUNT, LVCF_FMT, LVCF_TEXT, LVCFMT_JUSTIFYMASK, LVCFMT_RIGHT, LVCOLUMNW, LVITEMW,
    LVM_GETCOLUMNW, LVM_GETITEMTEXTW, LVS_OWNERDATA,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongPtrW, WM_NCDESTROY, WM_SETFONT, WM_SIZE, WM_TIMER,
};
use windows::core::PWSTR;

/// The timer of the wait. The list view's own timers have low numbers.
const WAIT: usize = 0x6f7a;

/// The longest text read back, in UTF-16 units; no window shows more.
const TEXT_UNITS: usize = 1024;

/// A column by its place in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    index: usize,
    /// Right-aligned, as numbers are. Part of a number is a wrong number, and
    /// room beside it helps nobody, so it gets exactly its fit.
    is_number: bool,
}

impl FillColumn for Place {
    fn can_shrink(self) -> bool {
        !self.is_number
    }

    fn can_grow(self) -> bool {
        !self.is_number
    }
}

struct State {
    sizing: RefCell<ColumnSizing<Place>>,
    /// The columns after the first whose cells keep the space of an icon
    /// before their text.
    icons: Vec<usize>,
    /// The widest that each column of numbers was, which it keeps, so a speed
    /// or a rest that changes does not move the columns back and forth.
    held: RefCell<Vec<Px>>,
    /// The list's outer width at its last size, which a scroll bar keeps.
    outer: Cell<Px>,
    /// The person drags the window's border.
    in_drag: Cell<bool>,
    is_measuring: Cell<bool>,
}

impl ListView {
    /// Fits the columns, which the list has already, now and from now on.
    pub(crate) fn auto_fit(self) {
        self.auto_fit_with_icons(Vec::new());
    }

    /// As [`ListView::auto_fit`]; the cells of the columns `icons`, besides
    /// the first, keep the space of an icon before their text.
    pub(in crate::win::controls) fn auto_fit_with_icons(self, icons: Vec<usize>) {
        let data = Box::into_raw(Box::new(State {
            sizing: RefCell::new(ColumnSizing::new(true)),
            icons,
            held: RefCell::default(),
            outer: Cell::new(self.0.screen_rect().width),
            in_drag: Cell::new(false),
            is_measuring: Cell::new(false),
        }));
        // SAFETY: this thread owns the list, and the subclass owns `data`
        // until WM_NCDESTROY.
        if !unsafe { SetWindowSubclass(self.0.0, Some(procedure), 0, data as usize) }.as_bool() {
            // SAFETY: the installation failed, so nothing else has `data`.
            drop(unsafe { Box::from_raw(data) });
            return;
        }
        self.fit_columns();
    }

    /// Fits the columns now, after they or their headers changed.
    pub(crate) fn fit_columns(self) {
        self.with_state(|state| {
            state.held.take();
            let Some(width) = self.room() else { return };
            let widths = (state.sizing.borrow_mut()).fill(width, || self.fits(state));
            self.take_widths(widths);
        });
    }

    /// Gives the list `count` rows of another list, such as the files of
    /// another group, whose columns fill once they have shown for
    /// [`FILL_DELAY_MS`].
    pub(crate) fn replace_rows(self, count: u64) {
        self.announce(NewRows::Different);
        self.set_count(count);
    }

    /// Says what the rows that show next replace.
    pub(super) fn announce(self, rows: NewRows) {
        self.with_state(|state| {
            state.held.take();
            state.sizing.borrow_mut().new_rows(rows);
        });
    }

    /// Rows arrived, left or changed their values.
    pub(in crate::win::controls) fn rows_changed(self) {
        self.with_state(|state| {
            let Some(width) = self.room() else { return };
            let fill = (state.sizing.borrow_mut()).rows_shown(width, || self.fits(state));
            match fill {
                Fill::Keep => {}
                Fill::Widths(widths) => self.take_widths(Some(widths)),
                Fill::Wait => self.0.set_timer(WAIT, FILL_DELAY_MS),
            }
            self.follow_inside(state);
        });
    }

    /// A virtual list asked for the rows it draws next (`LVN_ODCACHEHINT`),
    /// which can have scrolled into view.
    pub(crate) fn rows_drawn(self) {
        self.with_state(|state| {
            let top = self.visible_rows().start;
            if state.sizing.borrow_mut().drawn_from(top) {
                self.0.set_timer(WAIT, FILL_DELAY_MS);
            }
        });
    }

    /// Whether the list reads its cells to measure them. An owner that cuts a
    /// text to its column gives it whole then.
    pub(crate) fn is_measuring(self) -> bool {
        self.with_state(|state| state.is_measuring.get()) == Some(true)
    }

    /// The list's border changed the width inside. Fills it if the columns
    /// fit by themselves, and answers whether they do.
    pub(in crate::win) fn border_changed(self) -> bool {
        self.with_state(|state| self.follow_inside(state)).is_some()
    }

    fn with_state<T>(self, apply: impl FnOnce(&State) -> T) -> Option<T> {
        let mut data = 0;
        // SAFETY: the subclass owns the State until the list is destroyed,
        // which nothing that `apply` sends does.
        unsafe {
            GetWindowSubclass(self.0.0, Some(procedure), 0, Some(&mut data))
                .as_bool()
                .then(|| apply(&*(data as *const State)))
        }
    }

    /// The width that the columns fill; `None` while the list has no place.
    fn room(self) -> Option<Px> {
        (self.0.client_size().width > Px(0)).then(|| self.fill_width())
    }

    fn take_widths(self, widths: Option<Vec<Px>>) {
        if let Some(widths) = widths {
            self.set_column_widths(widths.into_iter().enumerate());
        }
    }

    /// Fills the width inside, which a scroll bar or a border changed.
    fn follow_inside(self, state: &State) {
        let Some(width) = self.room() else { return };
        let columns = self.places();
        let widths = (state.sizing.borrow_mut()).scroll_bar_changed(&columns, width);
        self.take_widths(widths);
    }

    fn resized(self, state: &State) {
        let Some(width) = self.room() else { return };
        let outer = self.0.screen_rect().width;
        if state.outer.replace(outer) == outer {
            self.follow_inside(state);
            return;
        }
        // Only the window that is dragged is told when the drag ends, so the
        // timer looks for the end.
        if !state.in_drag.get() && window::is_sizing() {
            state.in_drag.set(true);
            state.sizing.borrow_mut().drag_started();
            self.0.set_timer(WAIT, FILL_DELAY_MS);
        }
        let widths = (state.sizing.borrow_mut()).resized(width, || self.fits(state));
        self.take_widths(widths);
    }

    fn wait_ended(self, state: &State) {
        if state.in_drag.get() && window::is_sizing() {
            return;
        }
        self.0.kill_timer(WAIT);
        let was_dragged = state.in_drag.take();
        let Some(width) = self.room() else { return };
        let current: Vec<Px> = (self.places().iter())
            .map(|place| self.column_width(place.index))
            .collect();
        let mut sizing = state.sizing.borrow_mut();
        let ended = was_dragged
            .then(|| sizing.drag_ended(width, || self.fits(state)))
            .flatten();
        let widths = ended.or_else(|| sizing.waited(&current, width, || self.fits(state)));
        drop(sizing);
        self.take_widths(widths);
    }

    fn places(self) -> Vec<Place> {
        let count = usize::try_from(send(self.header(), HDM_GETITEMCOUNT, 0, 0)).unwrap_or(0);
        (0..count).map(|index| self.column(index).0).collect()
    }

    /// The column at `index` and its header.
    fn column(self, index: usize) -> (Place, String) {
        let mut buffer = [0u16; TEXT_UNITS];
        let mut column = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_FMT,
            pszText: PWSTR(buffer.as_mut_ptr()),
            cchTextMax: buffer.len() as i32,
            ..Default::default()
        };
        // SAFETY: `column` and the buffer that it points to outlive the call.
        unsafe { send_pointer(self.0, LVM_GETCOLUMNW, index, &raw mut column) };
        let end = (buffer.iter().position(|&unit| unit == 0)).unwrap_or(buffer.len());
        let place = Place {
            index,
            is_number: column.fmt.0 & LVCFMT_JUSTIFYMASK.0 == LVCFMT_RIGHT.0,
        };
        (place, String::from_utf16_lossy(&buffer[..end]))
    }

    pub(in crate::win::controls) fn cell_text(self, row: u64, column: usize) -> String {
        let mut buffer = [0u16; TEXT_UNITS];
        let mut item = LVITEMW {
            iSubItem: column as i32,
            pszText: PWSTR(buffer.as_mut_ptr()),
            cchTextMax: buffer.len() as i32,
            ..Default::default()
        };
        // SAFETY: `item` and the buffer that it points to outlive the call,
        // which writes at most `cchTextMax` units.
        let length = unsafe { send_pointer(self.0, LVM_GETITEMTEXTW, row as usize, &raw mut item) };
        let length = usize::try_from(length).unwrap_or(0).min(buffer.len());
        String::from_utf16_lossy(&buffer[..length])
    }

    /// The rows that a fit measures. A list that holds its rows says nothing
    /// when it scrolls, but it is a short one, so all of them count.
    fn measured_rows(self) -> Range<u64> {
        // SAFETY: plain values.
        let style = unsafe { GetWindowLongPtrW(self.0.0, GWL_STYLE) } as u32;
        if style & LVS_OWNERDATA != 0 {
            self.fit_rows().0
        } else {
            0..self.count()
        }
    }

    /// Each column's fit to its header and its cells.
    fn fits(self, state: &State) -> Vec<ColumnFit<Place>> {
        let Ok(font) = Font::of(self.0) else {
            return Vec::new();
        };
        let meter = TextMeter::new(&font);
        let dpi = self.0.dpi();
        let line = self.column_line();
        let rows = self.measured_rows();
        // Each row has its own, because a row of a tree is indented.
        let labels: Vec<Px> = (rows.clone())
            .map(|row| self.first_label_offset(row).unwrap_or_default())
            .collect();
        let icon = if icons_shown() {
            cell_text_inset(false, dpi) + icon::TEXT_HEIGHT.to_px(dpi) + icon::GAP.to_px(dpi)
        } else {
            Px(0)
        };
        let places = self.places();
        let mut held = state.held.borrow_mut();
        held.resize(places.len(), Px(0));
        state.is_measuring.set(true);
        let fits = (places.into_iter().zip(held.iter_mut()))
            .map(|(place, held)| {
                let first = place.index == 0;
                let texts = (rows.clone().zip(&labels)).filter_map(|(row, &label)| {
                    let text = self.cell_text(row, place.index);
                    let label = if first { label } else { Px(0) };
                    (!text.is_empty()).then(|| label + meter.plain_width(&text) + line)
                });
                let label = if state.icons.contains(&place.index) {
                    icon
                } else {
                    Px(0)
                };
                let header = meter.plain_width(&self.column(place.index).1);
                let mut fit = ColumnFit::of(place, header, texts, label, first, dpi);
                if place.is_number {
                    *held = fit.widest.max(*held);
                    (fit.widest, fit.least) = (*held, *held);
                }
                fit
            })
            .collect();
        state.is_measuring.set(false);
        fits
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let list = ListView(Hwnd(hwnd));
    if message == WM_NCDESTROY {
        // SAFETY: the list's last message, after which nothing has `data`.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(procedure), id);
            drop(Box::from_raw(data as *mut State));
            return DefSubclassProc(hwnd, message, wparam, lparam);
        }
    }
    // SAFETY: `auto_fit_with_icons` gave this pointer, which WM_NCDESTROY frees.
    let state = unsafe { &*(data as *const State) };
    if message == WM_TIMER && wparam.0 == WAIT {
        // The list's procedure is Windows' own, so nothing has opened the
        // update that draws several new widths in one step.
        // SAFETY: a timer's message carries no pointer to read.
        let _update = unsafe { present::enter(hwnd, message, lparam) };
        list.wait_ended(state);
        return LRESULT(0);
    }
    // SAFETY: the message as it came.
    let answer = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    match message {
        WM_SIZE => list.resized(state),
        WM_SETFONT => list.fit_columns(),
        _ => {}
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::layout::Rect;
    use crate::win::controls::ListColumn;
    use crate::win::notify::ListNotify;
    use crate::win::window::{self, Message, WindowProc};
    use std::rc::Rc;

    const CELLS: [&str; 2] = ["The request is not supported.", "888,888.88 GB"];

    struct Owner(Cell<Option<ListView>>);

    impl WindowProc for Owner {
        fn message(&self, _: Hwnd, message: Message<'_>) -> Option<LRESULT> {
            if let Message::Notify(notification) = message
                && let Some(ListNotify::GetDispInfo(mut info)) =
                    self.0.get()?.notification(notification)
            {
                let text = CELLS[info.column()];
                info.set_text(text);
            }
            None
        }
    }

    /// An owner that only gives the texts of its cells gets columns that show
    /// them whole and end at the list's edge, also after a resize. Should the
    /// list not read a virtual list's cells, every table would fit its headers
    /// alone and cut its values.
    #[test]
    fn a_virtual_list_fits_its_cells_and_fills_its_width() {
        crate::win::shell::initialize_com();
        crate::win::controls::initialize();
        let class = "gozler.test.auto-fit";
        window::register_class::<Owner>(class, 0).unwrap();
        let owner = Rc::new(Owner(Cell::new(None)));
        let hwnd = window::create_window(class, Rc::clone(&owner), None).unwrap();
        let list = ListView::create(hwnd, 1).unwrap();
        owner.0.set(Some(list));
        for (index, right_aligned) in [false, true].into_iter().enumerate() {
            let column = ListColumn {
                header: "",
                width: Px(0),
                right_aligned,
            };
            list.insert_column(index, &column);
        }
        list.auto_fit();
        let dpi = list.hwnd().dpi();
        let shown = [600, 450].map(|width| {
            list.hwnd().set_rect(Rect {
                x: Px(0),
                y: Px(0),
                width: crate::core::layout::Dip(width).to_px(dpi),
                height: crate::core::layout::Dip(200).to_px(dpi),
            });
            list.set_count(1);
            let whole = [0, 1].map(|index| list.text_fits(index, CELLS[index]));
            let widths = list.column_width(0) + list.column_width(1);
            (whole, widths == list.fill_width())
        });
        hwnd.destroy();
        assert_eq!(shown, [([true, true], true); 2]);
    }
}
