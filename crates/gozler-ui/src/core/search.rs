use super::search_list::SearchList;

pub(super) struct SearchArea {
    pub(super) list: SearchList,
    /// The typed text has not been searched, so the rows on screen can be of
    /// another text.
    pub(super) due: bool,
    /// Enter in the search box gives the first row Enter once it arrives.
    pub(super) enter_on_answer: bool,
}

impl SearchArea {
    pub(super) fn new() -> Self {
        Self {
            list: SearchList::new(),
            due: false,
            enter_on_answer: false,
        }
    }
}
