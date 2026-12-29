use super::{ListView, ReportList, icons_shown, send, send_pointer};
use crate::core::glyph::{Cell, Icon};
use crate::core::layout::{cell_text_inset, icon};
use crate::win::gdi::{colored_glyph_list, tone_color};
use crate::win::{Hwnd, present, wide};
use std::cell::RefCell;
use windows::Win32::UI::Controls::{
    I_IMAGENONE, I_INDENTCALLBACK, LVIF_IMAGE, LVIF_INDENT, LVIF_TEXT, LVITEMW, LVM_DELETEITEM,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVM_SETITEMW,
    LVS_EX_SUBITEMIMAGES, LVSIL_SMALL,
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
}

impl<const N: usize> CellList<N> {
    /// The list view `id` of a dialog, with the tooltips that the dialog's
    /// `DialogProc::info_tip` gives. Each of `columns` is its header, whether
    /// its cells are right-aligned, and its icons. The columns fit by
    /// themselves.
    pub(crate) fn of_dialog(
        dialog: Hwnd,
        id: u16,
        columns: [(&str, bool, &'static [Icon]); N],
    ) -> Option<CellList<N>> {
        let list = ReportList::of_dialog(dialog, id)?;
        list.insert_columns(&columns.map(|(header, right_aligned, _)| (header, right_aligned)));
        list.show_info_tips();
        send(
            list.0,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            LVS_EX_SUBITEMIMAGES as usize,
            LVS_EX_SUBITEMIMAGES as isize,
        );
        let list = CellList {
            list,
            icons: columns.map(|(_, _, icons)| icons),
            shown: RefCell::default(),
        };
        list.draw_icons();
        let with_icons = (1..N).filter(|&column| list.has_icons(column)).collect();
        ListView(list.hwnd()).auto_fit_with_icons(with_icons);
        Some(list)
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
        ListView(self.hwnd()).fit_columns();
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
        ListView(self.hwnd()).rows_changed();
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
}
