//! The comparison dialog retains only the queue id and its immutable preview.

use super::header_sort::HeaderSort;
use super::text::{Numbers, Strings};
use gozler_fileops::{Comparison, OperationId, SyncAction};
use std::sync::Arc;

/// The list's Path column, after Action.
const PATH: usize = 1;

/// Which entry of a comparison each row of the list shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Listing {
    pub(crate) sort: HeaderSort,
    /// By their names in the window's language, as a sort by Action lists
    /// them.
    actions: [SyncAction; SyncAction::ALL.len()],
}

impl Listing {
    /// By path, the order in which the comparison holds its entries.
    pub(crate) fn new(strings: &Strings) -> Listing {
        let mut actions = SyncAction::ALL;
        actions.sort_by_key(|&each| action(strings, each).to_lowercase());
        Listing {
            sort: HeaderSort {
                column: PATH,
                descending: false,
            },
            actions,
        }
    }

    pub(crate) fn clicked(self, column: usize) -> Listing {
        Listing {
            sort: HeaderSort::clicked(Some(self.sort), column),
            ..self
        }
    }

    /// The index of the entry that `row` shows.
    pub(crate) fn entry(self, comparison: &Comparison, row: usize) -> Option<usize> {
        let mut place = self.sort.place(row, comparison.len())?;
        if self.sort.column == PATH {
            return Some(place);
        }
        for action in self.actions {
            let entries = comparison.with_action(action);
            match entries.get(place) {
                Some(&entry) => return Some(entry),
                None => place -= entries.len(),
            }
        }
        None
    }

    /// The row that shows the entry at the index `entry`.
    pub(crate) fn row(self, comparison: &Comparison, entry: usize) -> Option<usize> {
        let action = comparison.entry(entry)?.action;
        let place = if self.sort.column == PATH {
            entry
        } else {
            let before: usize = (self.actions.iter())
                .take_while(|&&each| each != action)
                .map(|&each| comparison.with_action(each).len())
                .sum();
            before + comparison.with_action(action).binary_search(&entry).ok()?
        };
        self.sort.place(place, comparison.len())
    }
}

#[derive(Default)]
pub(crate) enum Preview {
    #[default]
    Empty,
    /// A comparison runs. `shown` is the one before it, whose rows the list
    /// keeps until the new rows arrive, so Compare again never empties it.
    Comparing {
        id: OperationId,
        shown: Option<Arc<Comparison>>,
    },
    Committing {
        id: OperationId,
        comparison: Arc<Comparison>,
        /// The source and the destination it commits, which the path boxes
        /// show until it ends.
        roots: [String; 2],
    },
    Ready {
        id: OperationId,
        comparison: Arc<Comparison>,
    },
    Failed(OperationId),
}

impl Preview {
    pub(crate) fn id(&self) -> Option<OperationId> {
        match self {
            Self::Empty => None,
            Self::Failed(id)
            | Self::Comparing { id, .. }
            | Self::Ready { id, .. }
            | Self::Committing { id, .. } => Some(*id),
        }
    }

    /// The comparison whose rows the list shows.
    pub(crate) fn comparison(&self) -> Option<&Comparison> {
        match self {
            Self::Ready { comparison, .. }
            | Self::Committing { comparison, .. }
            | Self::Comparing {
                shown: Some(comparison),
                ..
            } => Some(comparison),
            _ => None,
        }
    }

    pub(crate) fn can_commit(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

pub(crate) fn action(strings: &Strings, action: SyncAction) -> String {
    strings
        .text(match action {
            SyncAction::Add => "sync.add",
            SyncAction::Replace => "sync.replace",
            SyncAction::Conflict => "sync.conflict",
            SyncAction::Unchanged => "sync.unchanged",
            SyncAction::Keep => "sync.keep",
            SyncAction::Delete => "file_operations.delete",
            SyncAction::Unreadable => "sync.unreadable",
        })
        .to_owned()
}

pub(crate) fn summary(strings: &Strings, numbers: &dyn Numbers, comparison: &Comparison) -> String {
    let count = |action| comparison.with_action(action).len() as u64;
    let counts = [
        count(SyncAction::Add),
        count(SyncAction::Replace),
        count(SyncAction::Unchanged),
        // Extra covers every entry that only the destination has.
        count(SyncAction::Keep) + count(SyncAction::Delete),
        count(SyncAction::Conflict),
    ]
    .map(|count| numbers.integer(count));
    let summary = strings.format(
        "sync.summary",
        &counts.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let unreadable = count(SyncAction::Unreadable);
    let unreadable = (unreadable > 0).then(|| {
        let label = action(strings, SyncAction::Unreadable);
        format!("{label} {}", numbers.integer(unreadable))
    });
    strings.join_parts([summary].into_iter().chain(unreadable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};
    use gozler_fileops::ComparisonEntry;

    fn entry(path: &str, action: SyncAction) -> ComparisonEntry {
        ComparisonEntry {
            path: path.to_owned(),
            action,
        }
    }

    /// A count of the kept extras alone would say 0 to the person whose Mirror
    /// deletes them all.
    #[test]
    fn the_summary_counts_the_extras_that_mirror_deletes() {
        let comparison = Comparison::new(vec![
            entry("a", SyncAction::Delete),
            entry("b", SyncAction::Keep),
            entry("c", SyncAction::Delete),
        ]);
        assert_eq!(
            summary(&english(), &English, &comparison),
            "Add 0 · Replace 0 · Unchanged 0 · Extra 3 · Conflicts 0"
        );
    }

    /// Without the count, the person could start and not know that a part
    /// was never compared.
    #[test]
    fn the_summary_counts_what_could_not_be_read() {
        let comparison = Comparison::new(vec![
            entry("a", SyncAction::Add),
            entry("b", SyncAction::Unreadable),
        ]);
        assert_eq!(
            summary(&english(), &English, &comparison),
            "Add 1 · Replace 0 · Unchanged 0 · Extra 0 · Conflicts 0 · No access 1"
        );
    }

    /// A row that shows another entry's action, or a Delete that no row
    /// shows, would hide a permanent deletion from the person who reviews
    /// the list before Synchronize.
    #[test]
    fn a_sort_by_action_shows_every_entry_once_by_action_then_path() {
        let comparison = Comparison::new(vec![
            entry("a", SyncAction::Delete),
            entry("b", SyncAction::Unchanged),
            entry("C", SyncAction::Add),
            entry("D", SyncAction::Delete),
            entry("e", SyncAction::Unchanged),
        ]);
        let paths = |listing: Listing| -> Vec<&str> {
            (0..comparison.len())
                .map(|row| {
                    let entry = listing.entry(&comparison, row).expect("a shown row");
                    assert_eq!(listing.row(&comparison, entry), Some(row));
                    comparison.entry(entry).expect("an entry").path.as_str()
                })
                .collect()
        };
        let by_path = Listing::new(&english());
        assert_eq!(paths(by_path), ["a", "b", "C", "D", "e"]);
        let by_action = by_path.clicked(0);
        assert_eq!(paths(by_action), ["C", "a", "D", "b", "e"]);
        assert_eq!(paths(by_action.clicked(0)), ["e", "b", "D", "a", "C"]);
        assert_eq!(by_action.entry(&comparison, 5), None);
    }
}
