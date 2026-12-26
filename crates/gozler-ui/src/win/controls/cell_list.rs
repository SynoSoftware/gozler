use super::{ListView, ReportList, icons_shown, send, send_pointer};
use crate::core::glyph::{Cell, Icon};
use crate::core::layout::column_sizing::cell_width;
use crate::core::layout::{Dpi, Px, cell_text_inset, icon};
use crate::win::gdi::{Font, TextMeter, colored_glyph_list, tone_color};
use crate::win::{Hwnd, present, wide};
use std::cell::{Cell as StdCell, RefCell};
use windows::Win32::UI::Controls::{
    I_IMAGENONE, I_INDENTCALLBACK, LVIF_IMAGE, LVIF_INDENT, LVIF_TEXT, LVITEMW, LVM_DELETEITEM,
    LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST,
    LVM_SETITEMW, LVS_EX_SUBITEMIMAGES, LVSIL_SMALL,
};
use windows::core::PWSTR;

/// A [`ReportList`] of `N` columns whose cells can show an icon before their
/// text, such as a drive's state. Each
/// column's icons, or else its texts, start under its header, and the texts
/// of a column all start at the same place, also where a cell has no icon.
/// Its template gives it `LVS_SHAREIMAGELISTS`, because `win::gdi` keeps the
/// icons.
pub(crate) struct CellList<const N: usize> {
    list: ReportList,
    /// Every icon that a cell of each column shows; none for a column of
    /// texts alone.
    icons: [&'static [Icon]; N],
    /// The rows that the list holds.
    shown: RefCell<Vec<[Cell; N]>>,
    /// `None` for columns that keep their shares of the list's width.
    fit: Option<Fit<N>>,
}

/// Makes each column but `rest` as wide as its widest text, at most two fifths
/// of the list, and gives `rest` what they leave. A column only grows while
/// the DPI stays, so a changing number does not move the columns.
struct Fit<const N: usize> {
    headers: [String; N],
    rest: usize,
    /// The width that each column got last, and the DPI it is for.
    last: StdCell<(Dpi, [Px; N])>,
}

impl<const N: usize> CellList<N> {
    /// The list view `id` of a dialog, with `columns` as
    /// [`ReportList::set_columns`] takes them, and the tooltips that the
    /// dialog's `DialogProc::info_tip` gives.
    pub(crate) fn of_dialog(
        dialog: Hwnd,
        id: u16,
        columns: &[(&str, i32, bool); N],
        icons: [&'static [Icon]; N],
    ) -> Option<CellList<N>> {
        let list = ReportList::of_dialog(dialog, id)?;
        list.set_columns(columns);
        Some(CellList::new(list, icons, None))
    }

    /// As [`CellList::of_dialog`], but each column fits its widest text, and
    /// the column `rest` takes the width that is left. Each of `columns` is
    /// its header, whether its cells are right-aligned, and its icons.
    pub(crate) fn fitted(
        dialog: Hwnd,
        id: u16,
        columns: [(&str, bool, &'static [Icon]); N],
        rest: usize,
    ) -> Option<CellList<N>> {
        let list = ReportList::of_dialog(dialog, id)?;
        // A share of 0, because the fit gives every column its width.
        let shares = columns.map(|(header, right_aligned, _)| (header, 0, right_aligned));
        list.set_columns(&shares);
        let fit = Fit {
            headers: columns.map(|(header, _, _)| header.to_owned()),
            rest,
            last: StdCell::new((dialog.dpi(), [Px(0); N])),
        };
        let icons = columns.map(|(_, _, icons)| icons);
        Some(CellList::new(list, icons, Some(fit)))
    }

    /// `list` has its columns already.
    fn new(list: ReportList, icons: [&'static [Icon]; N], fit: Option<Fit<N>>) -> CellList<N> {
        list.show_info_tips();
        send(
            list.0,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            LVS_EX_SUBITEMIMAGES as usize,
            LVS_EX_SUBITEMIMAGES as isize,
        );
        let list = CellList {
            list,
            icons,
            shown: RefCell::default(),
            fit,
        };
        list.set_icons();
        list
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.list.0
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        self.list.selected()
    }

    /// Selects `row` alone and shows it, or selects nothing.
    pub(crate) fn select(&self, row: Option<usize>) {
        if self.selected() == row {
            return;
        }
        let list = ListView(self.hwnd());
        let row = row.map(|row| row as u64);
        list.select_only(row);
        if let Some(row) = row {
            list.ensure_visible(row);
        }
    }

    /// Draws the icons at the list's DPI in the system colours of now, so
    /// the owner calls this again when those change.
    pub(crate) fn set_icons(&self) {
        self.draw_icons();
        self.fit_columns();
    }

    fn draw_icons(&self) {
        let icons: Vec<_> = (self.icons.concat().into_iter())
            .map(|(glyph, tone)| (glyph, tone_color(tone)))
            .collect();
        let dpi = self.hwnd().dpi();
        // The list draws an image at the column's edge, left of the header's
        // text.
        let lead = cell_text_inset(false, dpi);
        let images = colored_glyph_list(&icons, icon::TEXT_HEIGHT.to_px(dpi), lead)
            .filter(|_| icons_shown())
            .unwrap_or_default();
        // The list does not repaint its items for a new image list.
        present::mark_after(self.hwnd(), || {
            send(
                self.hwnd(),
                LVM_SETIMAGELIST,
                LVSIL_SMALL as usize,
                images.0,
            )
        });
    }

    /// Changes the list to `rows`. It sets only what differs, so a row that
    /// stays keeps its place, its selection and its picture.
    pub(crate) fn update(&self, rows: Vec<[Cell; N]>) {
        let shown = self.shown.take();
        for index in (rows.len()..shown.len()).rev() {
            send(self.hwnd(), LVM_DELETEITEM, index, 0);
        }
        for (index, row) in rows.iter().enumerate() {
            let old = shown.get(index);
            for (column, cell) in row.iter().enumerate() {
                if old.is_none_or(|old| old[column] != *cell) {
                    self.put((index, column), old.is_none(), cell);
                }
            }
        }
        self.shown.replace(rows);
        self.fit_columns();
    }

    /// Puts `cell` at the row and column `place`; the first cell of a row that
    /// is `new` adds it.
    fn put(&self, place: (usize, usize), new: bool, (icon, text): &Cell) {
        let mut text = wide(text);
        let icons = self.icons.concat();
        let image = icon.and_then(|icon| icons.iter().position(|each| *each == icon));
        // I_IMAGENONE leaves the space of an icon, which a cell without
        // LVIF_IMAGE does not. The first column always has that space, and
        // where it shows no icons `DispInfo::close_icon_space` takes it back.
        let mask = if self.has_icons(place.1) {
            LVIF_TEXT | LVIF_IMAGE
        } else if place.1 == 0 {
            LVIF_TEXT | LVIF_IMAGE | LVIF_INDENT
        } else {
            LVIF_TEXT
        };
        let message = if new && place.1 == 0 {
            LVM_INSERTITEMW
        } else {
            LVM_SETITEMW
        };
        let item = LVITEMW {
            mask,
            iItem: place.0 as i32,
            iSubItem: place.1 as i32,
            pszText: PWSTR(text.as_mut_ptr()),
            iImage: image.map_or(I_IMAGENONE, |image| image as i32),
            iIndent: I_INDENTCALLBACK,
            ..Default::default()
        };
        // SAFETY: `item` and its text outlive the call, which copies them.
        unsafe { send_pointer(self.hwnd(), message, 0, &raw const item) };
    }

    fn has_icons(&self, column: usize) -> bool {
        !self.icons[column].is_empty()
    }

    /// Applies the list's [`Fit`], if it has one.
    fn fit_columns(&self) {
        let Some(fit) = &self.fit else {
            return;
        };
        let list = self.hwnd();
        let Ok(font) = Font::of(list) else {
            return;
        };
        let meter = TextMeter::new(&font);
        let dpi = list.dpi();
        let icon = if icons_shown() {
            cell_text_inset(false, dpi) + icon::TEXT_HEIGHT.to_px(dpi) + icon::GAP.to_px(dpi)
        } else {
            Px(0)
        };
        let line = ListView(list).column_line();
        let whole = self.list.columns_width();
        let most = Px(whole.0 * 2 / 5);
        let mut fitted = match fit.last.get() {
            (at, widths) if at == dpi => widths,
            _ => [Px(0); N],
        };
        let mut left = whole;
        for (column, header) in fit.headers.iter().enumerate() {
            if column == fit.rest {
                continue;
            }
            let label = if self.has_icons(column) { icon } else { Px(0) };
            let widest = (self.shown.borrow().iter())
                .map(|row| cell_width(meter.plain_width(&row[column].1), label, false, dpi) + line)
                .fold(cell_width(meter.width(header), Px(0), false, dpi), Px::max);
            fitted[column] = fitted[column].max(widest.min(most));
            left = left - fitted[column];
        }
        fitted[fit.rest] = left.max(Px(0));
        if fit.last.replace((dpi, fitted)) != (dpi, fitted) {
            for (column, width) in fitted.into_iter().enumerate() {
                send(list, LVM_SETCOLUMNWIDTH, column, width.0 as isize);
            }
        }
    }
}
