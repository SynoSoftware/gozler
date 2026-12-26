use super::cell_list::CellList;
use super::{send, send_pointer};
use crate::core::glyph::Icon;
use crate::core::layout::Px;
use crate::core::unlock::Row;
use crate::win::{Hwnd, present};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Controls::{
    HIMAGELIST, ImageList_Destroy, LIST_VIEW_ITEM_STATE_FLAGS, LVIR_BOUNDS, LVIS_FOCUSED,
    LVIS_SELECTED, LVIS_STATEIMAGEMASK, LVITEMW, LVM_ENSUREVISIBLE, LVM_GETITEMRECT,
    LVM_GETITEMSTATE, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVM_SETITEMSTATE,
    LVS_EX_CHECKBOXES, LVSIL_STATE,
};

/// A [`CellList`] whose rows have check boxes, such as the programs of the
/// Unlock dialog. It shares its image lists, so [`CheckList::close`] frees
/// the images of the check boxes.
pub(crate) struct CheckList {
    cells: CellList<3>,
}

impl CheckList {
    /// The list view `id` of a dialog, as [`CellList::of_dialog`] makes it.
    pub(crate) fn of_dialog(
        dialog: Hwnd,
        id: u16,
        columns: &[(&str, i32, bool); 3],
        icons: [&'static [Icon]; 3],
    ) -> Option<CheckList> {
        let cells = CellList::of_dialog(dialog, id, columns, icons)?;
        // After the visual style, which the check boxes' images are made of.
        send(
            cells.hwnd(),
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            LVS_EX_CHECKBOXES as usize,
            LVS_EX_CHECKBOXES as isize,
        );
        Some(CheckList { cells })
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.cells.hwnd()
    }

    pub(crate) fn set_icons(&self) {
        self.cells.set_icons();
    }

    /// Changes the list to `rows`, as [`CellList::update`] does.
    pub(crate) fn update(&self, rows: Vec<Row>) {
        let checks: Vec<_> = rows.iter().map(|row| row.checked).collect();
        self.cells
            .update(rows.into_iter().map(|row| row.cells).collect());
        for (index, checked) in checks.into_iter().enumerate() {
            self.set_check(index, checked);
        }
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
        self.cells.selected()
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
