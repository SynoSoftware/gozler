//! A synchronization compares complete trees before committing changes. The
//! queue retains the reviewed intent; the window reads individual preview rows.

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
}

impl SyncAction {
    pub const ALL: [SyncAction; 6] = [
        SyncAction::Add,
        SyncAction::Replace,
        SyncAction::Conflict,
        SyncAction::Unchanged,
        SyncAction::Keep,
        SyncAction::Delete,
    ];
}

#[derive(Debug)]
pub struct ComparisonEntry {
    pub path: String,
    pub action: SyncAction,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComparisonSummary {
    pub additions: u64,
    pub replacements: u64,
    pub conflicts: u64,
    pub unchanged: u64,
    pub extras: u64,
    pub deletions: u64,
}

#[derive(Debug)]
pub struct Comparison {
    /// By path, without regard to case.
    entries: Vec<ComparisonEntry>,
    /// The indexes in `entries` of each action's entries, at the action's
    /// discriminant.
    by_action: [Vec<usize>; SyncAction::ALL.len()],
    summary: ComparisonSummary,
}

impl Comparison {
    /// `entries` in the order of their paths as [`crate::names::fold`] gives
    /// them. Run it on a worker: it groups every entry by action, so that
    /// the window only reads rows when the person sorts the list.
    pub fn new(entries: Vec<ComparisonEntry>, summary: ComparisonSummary) -> Comparison {
        let mut by_action = SyncAction::ALL.map(|_| Vec::new());
        for (index, entry) in entries.iter().enumerate() {
            by_action[entry.action as usize].push(index);
        }
        Comparison {
            entries,
            by_action,
            summary,
        }
    }

    /// The indexes of the entries with `action`, ascending.
    pub fn with_action(&self, action: SyncAction) -> &[usize] {
        &self.by_action[action as usize]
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

    pub fn summary(&self) -> ComparisonSummary {
        self.summary
    }
}
