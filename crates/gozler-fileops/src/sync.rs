//! A synchronization that the person reviews compares complete trees before it
//! changes anything. The queue retains the reviewed intent; the window reads
//! individual preview rows. One that nobody reviews copies as it compares
//! (`prepare::Update`).

#[cfg(windows)]
pub(crate) mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncAction {
    Add,
    Replace,
    Conflict,
    Unchanged,
    Keep,
    Delete,
    /// A folder that Windows does not let the person list on one side, or a
    /// name that differs only in capitals from another one in its folder. What
    /// is in it is not compared, and Mirror deletes nothing in it.
    Unreadable,
}

impl SyncAction {
    pub const ALL: [SyncAction; 7] = [
        SyncAction::Add,
        SyncAction::Replace,
        SyncAction::Conflict,
        SyncAction::Unchanged,
        SyncAction::Keep,
        SyncAction::Delete,
        SyncAction::Unreadable,
    ];
}

#[derive(Debug)]
pub struct ComparisonEntry {
    pub path: String,
    pub action: SyncAction,
}

#[derive(Debug)]
pub struct Comparison {
    /// By path, without regard to case.
    entries: Vec<ComparisonEntry>,
    /// The indexes in `entries` of each action's entries, at the action's
    /// discriminant.
    by_action: [Vec<usize>; SyncAction::ALL.len()],
}

impl Comparison {
    /// `entries` in the order of their paths as [`crate::names::fold`] gives
    /// them. Run it on a worker: it groups every entry by action, so that
    /// the window only reads rows when the person sorts the list.
    pub fn new(entries: Vec<ComparisonEntry>) -> Comparison {
        let mut by_action = SyncAction::ALL.map(|_| Vec::new());
        for (index, entry) in entries.iter().enumerate() {
            by_action[entry.action as usize].push(index);
        }
        Comparison { entries, by_action }
    }

    /// The indexes of the entries with `action`, ascending.
    pub fn with_action(&self, action: SyncAction) -> &[usize] {
        &self.by_action[action as usize]
    }

    /// A synchronization leaves conflicts as they are, and Mirror then keeps the
    /// extras.
    pub fn has_conflicts(&self) -> bool {
        !self.with_action(SyncAction::Conflict).is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry(&self, index: usize) -> Option<&ComparisonEntry> {
        self.entries.get(index)
    }
}
