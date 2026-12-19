//! How a click on a header sorts a list whose rows the window holds whole.
//! gozlerd and the folder readers sort the results and the panels.

/// The column a list is sorted by, and its direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeaderSort {
    pub(crate) column: usize,
    pub(crate) descending: bool,
}

impl HeaderSort {
    /// The sort after a click on the header of `column`, while the list
    /// shows `shown`: a second click on one header reverses the order.
    pub(crate) fn clicked(shown: Option<HeaderSort>, column: usize) -> HeaderSort {
        HeaderSort {
            column,
            descending: shown.is_some_and(|sort| sort.column == column && !sort.descending),
        }
    }

    /// Where row `at` of `count` stands in the column's ascending order,
    /// and equally the row that shows place `at` of that order, because
    /// descending reads the order from its end.
    pub(crate) fn place(self, at: usize, count: usize) -> Option<usize> {
        let from_end = count.checked_sub(at)?.checked_sub(1)?;
        Some(if self.descending { from_end } else { at })
    }
}
