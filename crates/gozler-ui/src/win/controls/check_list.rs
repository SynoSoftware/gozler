use super::{ReportList, icons_shown, send, send_pointer};
use crate::core::layout::{self, Px};
use crate::core::unlock::{ICONS, Icon, Row};
use crate::win::gdi::{colored_glyph_list, severity_color};
use crate::win::{Hwnd, present, wide};
use std::cell::RefCell;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Controls::{
    HIMAGELIST, I_IMAGENONE, ImageList_Destroy, LIST_VIEW_ITEM_STATE_FLAGS, LVIF_IMAGE, LVIF_TEXT,
    LVIR_BOUNDS, LVIS_FOCUSED, LVIS_SELECTED, LVIS_STATEIMAGEMASK, LVITEMW, LVM_DELETEITEM,
    LVM_ENSUREVISIBLE, LVM_GETITEMRECT, LVM_GETITEMSTATE, LVM_INSERTITEMW,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVM_SETITEMSTATE, LVM_SETITEMW,
    LVS_EX_CHECKBOXES, LVS_EX_SUBITEMIMAGES, LVSIL_SMALL, LVSIL_STATE,
};
use windows::core::PWSTR;

/// A [`ReportList`] whose rows have check boxes and whose cells can show an
/// icon before their text, such as the programs of the Unlock dialog. Its
/// template gives it `LVS_SHAREIMAGELISTS`, because `win::gdi` keeps the
/// icons, so [`CheckList::close`] frees the images of the check boxes.
pub(crate) struct CheckList {
    list: ReportList,
    /// The rows that the list holds.
    shown: RefCell<Vec<Row>>,
}

impl CheckList {
    /// The list view `id` of a dialog, with `columns` as
    /// [`ReportList::set_columns`] takes them, and the tooltips that the
    /// dialog's `DialogProc::info_tip` gives.
    pub(crate) fn of_dialog(
        dialog: Hwnd,
        id: u16,
        columns: &[(&str, i32, bool)],
    ) -> Option<CheckList> {
        let list = ReportList::of_dialog(dialog, id)?;
        list.set_columns(columns);
        list.show_info_tips();
        // After the visual style, which the check boxes' images are made of.
        let extended = LVS_EX_CHECKBOXES | LVS_EX_SUBITEMIMAGES;
        send(
            list.0,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            extended as usize,
            extended as isize,
        );
        let list = CheckList {
            list,
            shown: RefCell::default(),
        };
        list.set_icons();
        Some(list)
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.list.0
    }

    /// Draws the icons at the list's DPI in the system colours of now, so
    /// the owner calls this again when those change.
    pub(crate) fn set_icons(&self) {
        let icons: Vec<_> = (ICONS.iter())
            .map(|&(glyph, severity)| (glyph, severity_color(severity)))
            .collect();
        let images = colored_glyph_list(&icons, layout::icon::TEXT_HEIGHT.to_px(self.hwnd().dpi()))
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
    pub(crate) fn update(&self, rows: Vec<Row>) {
        let shown = self.shown.take();
        for index in (rows.len()..shown.len()).rev() {
            send(self.hwnd(), LVM_DELETEITEM, index, 0);
        }
        for (index, row) in rows.iter().enumerate() {
            let old = shown.get(index);
            for (column, cell) in row.cells.iter().enumerate() {
                if old.is_none_or(|old| old.cells[column] != *cell) {
                    let message = if old.is_none() && column == 0 {
                        LVM_INSERTITEMW
                    } else {
                        LVM_SETITEMW
                    };
                    self.put(message, (index, column), cell);
                }
            }
            self.set_check(index, row.checked);
        }
        self.shown.replace(rows);
    }

    /// Sends `message`, which inserts an item or sets a cell, for the cell
    /// at the row and column `place`.
    fn put(&self, message: u32, place: (usize, usize), (icon, text): &(Option<Icon>, String)) {
        let mut text = wide(text);
        let image = icon.and_then(|icon| ICONS.iter().position(|each| *each == icon));
        let item = LVITEMW {
            mask: LVIF_TEXT | LVIF_IMAGE,
            iItem: place.0 as i32,
            iSubItem: place.1 as i32,
            pszText: PWSTR(text.as_mut_ptr()),
            iImage: image.map_or(I_IMAGENONE, |image| image as i32),
            ..Default::default()
        };
        // SAFETY: `item` and its text outlive the call, which copies them.
        unsafe { send_pointer(self.hwnd(), message, 0, &raw const item) };
    }

    /// Ticks or unticks the row `index`, or takes its check box away. It asks
    /// the list first, because a click ticks a row before anyone decides
    /// whether it may.
    fn set_check(&self, index: usize, checked: Option<bool>) {
        // The state images count from 1, and 0 is none.
        let image = checked.map_or(0, |checked| 1 + u32::from(checked)) << 12;
        let mask = LVIS_STATEIMAGEMASK.0;
        let now = send(self.hwnd(), LVM_GETITEMSTATE, index, mask as isize) as u32 & mask;
        if now != image {
            self.set_state(index, image, mask);
        }
    }

    fn set_state(&self, index: usize, state: u32, mask: u32) {
        let item = LVITEMW {
            stateMask: LIST_VIEW_ITEM_STATE_FLAGS(mask),
            state: LIST_VIEW_ITEM_STATE_FLAGS(state),
            ..Default::default()
        };
        // SAFETY: `item` outlives the call, which reads it.
        unsafe { send_pointer(self.hwnd(), LVM_SETITEMSTATE, index, &raw const item) };
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        self.list.selected()
    }

    pub(crate) fn select(&self, index: usize) {
        let both = LVIS_SELECTED.0 | LVIS_FOCUSED.0;
        self.set_state(index, both, both);
        present::scroll_now(self.hwnd(), || {
            send(self.hwnd(), LVM_ENSUREVISIBLE, index, 0)
        });
    }

    /// Selects nothing and shows the first row, as a list that opens does.
    pub(crate) fn start_over(&self) {
        // The index -1 stands for every row.
        self.set_state(usize::MAX, 0, LVIS_SELECTED.0);
        present::scroll_now(self.hwnd(), || send(self.hwnd(), LVM_ENSUREVISIBLE, 0, 0));
    }

    /// The height that shows `rows` rows; `None` while the list is empty.
    pub(crate) fn height(&self, rows: usize) -> Option<Px> {
        let mut first = RECT {
            left: LVIR_BOUNDS as i32,
            ..Default::default()
        };
        // SAFETY: `first` is a local the call reads and fills in.
        let known = unsafe { send_pointer(self.hwnd(), LVM_GETITEMRECT, 0, &raw mut first) };
        if known == 0 {
            return None;
        }
        let border = self.hwnd().screen_rect().height - self.hwnd().client_size().height;
        // The first row starts under the header.
        Some(border + Px(first.top + (first.bottom - first.top) * rows as i32))
    }

    /// Frees the images of the check boxes, before the list is destroyed.
    pub(crate) fn close(&self) {
        free_boxes(self.hwnd());
    }
}

/// Frees the images that `list`, which shares its image lists, made for its
/// check boxes.
pub(super) fn free_boxes(list: Hwnd) {
    let images = send(list, LVM_SETIMAGELIST, LVSIL_STATE as usize, 0);
    if images != 0 {
        // SAFETY: the list made these images for its check boxes and has just
        // let go of them.
        let _ = unsafe { ImageList_Destroy(Some(HIMAGELIST(images))) };
    }
}
