//! A panel's folder tabs (DESIGN.md: Tabs). The panel holds the shown tab's
//! folder, sort and trail itself, so only the others are kept here.

use super::trail::Trail;
use super::{SavedPanel, SavedTab};
use gozler_core::types::SortSpec;

/// A tab, which keeps its ID while others open and close around it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TabId(u32);

/// A tab that is not shown.
#[derive(Debug)]
pub(super) struct Tab {
    pub(super) id: TabId,
    pub(super) sort: SortSpec,
    pub(super) trail: Trail,
}

impl Tab {
    pub(super) fn folder(&self) -> &str {
        self.trail.current().map_or("", |stop| &stop.folder)
    }

    fn saved(&self) -> SavedTab {
        SavedTab {
            folder: self.folder().to_owned(),
            sort: self.sort,
        }
    }

    fn saved_as(&self, saved: &SavedTab) -> bool {
        self.folder() == saved.folder && self.sort == saved.sort
    }
}

#[derive(Debug)]
pub(super) struct Tabs {
    pub(super) shown: TabId,
    /// The tabs left and right of the shown one, in the strip's order.
    pub(super) before: Vec<Tab>,
    pub(super) after: Vec<Tab>,
    last: TabId,
}

impl Tabs {
    pub(super) fn new(saved: &SavedPanel) -> Tabs {
        let mut tabs = Tabs {
            shown: TabId::default(),
            before: Vec::new(),
            after: Vec::new(),
            last: TabId::default(),
        };
        let mut restored = |saved: &[SavedTab]| -> Vec<Tab> {
            (saved.iter())
                .map(|saved| Tab {
                    id: tabs.last.next(),
                    sort: saved.sort,
                    trail: Trail::new(saved.folder.clone()),
                })
                .collect()
        };
        tabs.before = restored(&saved.tabs_before);
        tabs.after = restored(&saved.tabs_after);
        tabs
    }

    pub(super) fn saved(&self) -> [Vec<SavedTab>; 2] {
        [&self.before, &self.after].map(|tabs| tabs.iter().map(Tab::saved).collect())
    }

    pub(super) fn saved_as(&self, saved: &SavedPanel) -> bool {
        let same = |tabs: &[Tab], saved: &[SavedTab]| {
            tabs.len() == saved.len()
                && (tabs.iter().zip(saved)).all(|(tab, saved)| tab.saved_as(saved))
        };
        same(&self.before, &saved.tabs_before) && same(&self.after, &saved.tabs_after)
    }

    pub(super) fn find(&self, id: TabId) -> Option<&Tab> {
        self.others().find(|tab| tab.id == id)
    }

    pub(super) fn others(&self) -> impl Iterator<Item = &Tab> {
        self.before.iter().chain(&self.after)
    }

    pub(super) fn is_single(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    /// Shows `id` in place of the shown tab, which stays in its place as
    /// `left`; `Err` gives `left` back when `id` is gone.
    pub(super) fn show(&mut self, id: TabId, left: Tab) -> Result<Tab, Tab> {
        let is = |tab: &Tab| tab.id == id;
        let next = if let Some(at) = self.before.iter().position(is) {
            let mut between = self.before.split_off(at);
            let next = between.remove(0);
            between.push(left);
            between.append(&mut self.after);
            self.after = between;
            next
        } else if let Some(at) = self.after.iter().position(is) {
            let next = self.after.remove(at);
            self.before.push(left);
            self.before.extend(self.after.drain(..at));
            next
        } else {
            return Err(left);
        };
        self.shown = next.id;
        Ok(next)
    }

    /// Opens a tab right of the shown one, which stays as `left`, and shows
    /// it.
    pub(super) fn open(&mut self, left: Tab) {
        self.before.push(left);
        self.shown = self.last.next();
    }

    pub(super) fn retain(&mut self, keep: impl Fn(TabId) -> bool) {
        self.before.retain(|tab| keep(tab.id));
        self.after.retain(|tab| keep(tab.id));
    }

    /// The tab that shows once the shown one closes, as in a browser: the
    /// one right of it, else the one left of it.
    pub(super) fn neighbour(&self) -> Option<TabId> {
        (self.after.first().or(self.before.last())).map(|tab| tab.id)
    }
}

impl TabId {
    fn next(&mut self) -> TabId {
        self.0 += 1;
        *self
    }
}
