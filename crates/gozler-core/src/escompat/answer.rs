//! What a finished search tells its caller beyond the rows: the warnings
//! gozler writes to stderr and the code it exits with.

use super::{CLI_PROGRAM, Count, EsPlan, ExitCode};
use crate::output::ResultFormat;
use crate::output::table::grouped;
use crate::proto::{QueryResults, QueryTotals};
use crate::query::{FoldersLeftOut, ParsedQuery};
use crate::scope::leaves_matches_out;
use crate::types::{EsColumn, SortKey};
use std::fmt;

/// What the pages of one result set say beyond their rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The parts of the query that gozlerd could not read, so it searched
    /// without them ([`Response::Skipped`](crate::proto::Response::Skipped)).
    pub skipped: Vec<String>,
    /// The scope folders of several that do not exist, which gozlerd left
    /// out of the search.
    pub folders_missing: Vec<String>,
    /// The scope folders of several that gozlerd left out
    /// ([`Response::FoldersLeftOut`](crate::proto::Response::FoldersLeftOut)).
    pub folders_left_out: FoldersLeftOut,
    /// Every match, shown or not.
    pub total: u64,
    /// The rows the pages carried.
    pub shown: u64,
    /// A volume in scope is not ready (indexing, rescanning, offline or
    /// failed), or the search on it stopped at its time limit.
    pub volumes_incomplete: bool,
    /// The query tests the size or the date modified, or totals the size.
    pub reads_size_or_date: bool,
    /// The rows show sizes, in a Size column or JSON, or are sorted by size.
    pub shows_sizes: bool,
    /// The rows are sorted by size or date modified.
    pub sorts_by_size_or_date: bool,
    /// The size and date pass failed or stopped on a volume in scope, so
    /// some sizes and dates are unknown.
    pub metadata_pending: bool,
    /// The query tests the writes or the Written.
    pub tests_writes: bool,
    /// The writes of a volume in scope cover only part of the last hour.
    pub writes_partial: bool,
    /// The query holds two or more plain words, which must all match: when
    /// nothing does, a hint says that `|` matches any of them.
    pub several_words: bool,
}

impl Answer {
    /// The answer to `query`, parsed for `plan`, before any reply arrives.
    pub fn new(plan: &EsPlan, query: &ParsedQuery) -> Self {
        Answer {
            skipped: Vec::new(),
            folders_missing: Vec::new(),
            folders_left_out: FoldersLeftOut::default(),
            total: 0,
            shown: 0,
            volumes_incomplete: false,
            reads_size_or_date: query.tests_size_or_date() || plan.count == Some(Count::TotalSize),
            shows_sizes: plan.count.is_none()
                && (plan.columns.contains(&EsColumn::Size)
                    || plan.result_format() == ResultFormat::Json
                    || plan.sort.key == SortKey::Size),
            sorts_by_size_or_date: matches!(plan.sort.key, SortKey::Size | SortKey::DateModified),
            metadata_pending: false,
            tests_writes: query.tests_writes(),
            writes_partial: false,
            several_words: query.plain_words() >= 2,
        }
    }

    /// Counts one results page in.
    pub fn add_page(&mut self, page: &QueryResults) {
        self.total = page.total;
        self.shown += page.items.len() as u64;
        self.volumes_incomplete |= page.volumes_incomplete;
        self.metadata_pending |= page.metadata_pending;
        self.writes_partial |= page.writes_partial;
    }

    /// Counts in the totals of a counting search, whose output covers every
    /// match, so the limit leaves none out.
    pub fn add_totals(&mut self, totals: &QueryTotals) {
        self.total = totals.count;
        self.shown = totals.count;
        self.volumes_incomplete |= totals.volumes_incomplete;
        self.metadata_pending |= totals.metadata_pending;
        self.writes_partial |= totals.writes_partial;
    }

    /// The warnings to write after the rows, in order.
    pub fn warnings(&self) -> Vec<Warning> {
        let mut warnings = Vec::new();
        if !self.skipped.is_empty() {
            warnings.push(Warning::Skipped(self.skipped.join(", ")));
        }
        let left_out = &self.folders_left_out;
        // gozlerd leaves out a missing folder too, which is named once, as
        // missing.
        let unnamed = |folder: &&String| !self.folders_missing.contains(folder);
        let folders: Vec<String> = (self.folders_missing.iter())
            .map(|folder| format!("{folder} does not exist"))
            .chain(
                (left_out.not_indexed.iter().filter(unnamed))
                    .map(|folder| format!("{folder} is not on an indexed volume")),
            )
            .chain(
                (left_out.not_in_index.iter().filter(unnamed))
                    .map(|folder| format!("{folder} is not in the index")),
            )
            .collect();
        if !folders.is_empty() {
            warnings.push(Warning::FoldersSkipped(folders.join("; ")));
        }
        if self.volumes_incomplete {
            warnings.push(Warning::Incomplete);
        }
        // Unknown values sort last, so the rows of a cut list may be the
        // wrong ones.
        let reads =
            self.reads_size_or_date || (self.sorts_by_size_or_date && self.shown < self.total);
        if leaves_matches_out(self.metadata_pending, reads) {
            warnings.push(Warning::SizesOrDatesUnknown);
        } else if self.metadata_pending && self.shows_sizes {
            warnings.push(Warning::SizesShort);
        }
        if self.writes_partial && self.tests_writes {
            warnings.push(Warning::WritesPartial);
        }
        // The daemon counts in `total` only matches a page can carry, so more
        // matches than rows means the limit cut the list.
        if self.shown < self.total {
            warnings.push(Warning::Truncated {
                shown: self.shown,
                total: self.total,
            });
        }
        if self.total == 0 && self.several_words {
            warnings.push(Warning::NoMatchForAllWords);
        }
        warnings
    }

    /// The code the search exits with; `no_result_error` is
    /// `-no-result-error`. The first code that applies wins. 2 comes before
    /// 10 because 10 promises that the rows shown are correct, and before 9
    /// because the missing matches may exist.
    pub fn exit_code(&self, no_result_error: bool) -> ExitCode {
        let codes: Vec<ExitCode> = self
            .warnings()
            .into_iter()
            .map(Warning::exit_code)
            .collect();
        if codes.contains(&ExitCode::Incomplete) {
            ExitCode::Incomplete
        } else if codes.contains(&ExitCode::Truncated) {
            ExitCode::Truncated
        } else if no_result_error && self.total == 0 {
            ExitCode::NoMatches
        } else {
            ExitCode::Complete
        }
    }
}

/// A warning gozler writes to stderr after the rows, as
/// `gozler: warning: {warning}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Warning {
    /// gozlerd searched without these parts of the query, which only a newer
    /// gozlerd reads; carries them as typed, joined.
    Skipped(String),
    /// Some of several scope folders were not searched; carries each with
    /// why, joined.
    FoldersSkipped(String),
    /// A volume in scope is not ready (indexing, rescanning, offline or
    /// failed), or the search on it stopped at its time limit.
    Incomplete,
    /// The query tests or totals sizes or dates, or the limit cut a list
    /// sorted by one, and some of them on a volume in scope are unknown.
    SizesOrDatesUnknown,
    /// The rows show sizes, and some of them on a volume in scope are
    /// unknown, so a folder's size counts only the files whose size is
    /// known. The rows are all there, so the exit code stays 0.
    SizesShort,
    /// The query tests the writes, and those of a volume in scope cover only
    /// part of the last hour, so a write before that is missing.
    WritesPartial,
    /// The limit showed `shown` of `total` matches.
    Truncated { shown: u64, total: u64 },
    /// Nothing matched all of two or more plain words. A hint, so the exit
    /// code stays as the matches say.
    NoMatchForAllWords,
}

impl Warning {
    /// The code a search with this warning exits with.
    pub fn exit_code(self) -> ExitCode {
        match self {
            Warning::Skipped(_)
            | Warning::FoldersSkipped(_)
            | Warning::Incomplete
            | Warning::SizesOrDatesUnknown
            | Warning::WritesPartial => ExitCode::Incomplete,
            Warning::Truncated { .. } => ExitCode::Truncated,
            Warning::SizesShort | Warning::NoMatchForAllWords => ExitCode::Complete,
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Warning::Skipped(parts) => write!(
                f,
                "results may be incomplete: the running service skipped the parts of the \
                 query that only a newer service reads: {parts}"
            ),
            Warning::FoldersSkipped(folders) => write!(
                f,
                "results may be incomplete: some folders were not searched: {folders}"
            ),
            Warning::Incomplete => write!(
                f,
                "results may be incomplete: a volume in scope is not ready, or the search \
                 on it stopped at its time limit; {CLI_PROGRAM} --status shows a volume that \
                 is not ready"
            ),
            Warning::SizesOrDatesUnknown => f.write_str(
                "results may be incomplete: some sizes and dates on a volume in scope are \
                 unknown, so size and date tests and size totals leave those files out, and a \
                 cut list sorted by size or date may miss them",
            ),
            Warning::WritesPartial => f.write_str(
                "results may be incomplete: the writes of a volume in scope cover only part of \
                 the last hour, so write tests leave out files written before that",
            ),
            Warning::SizesShort => f.write_str(
                "some sizes are unknown: those files on a volume in scope show no size, and \
                 a folder's size counts only the files whose size is known",
            ),
            Warning::Truncated { shown, total } => write!(
                f,
                "showing {} of {} matches; narrow the query or pass -n all",
                grouped(*shown),
                grouped(*total)
            ),
            Warning::NoMatchForAllWords => {
                f.write_str("no match for all words together; use | to match any of them")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(total: u64, shown: u64, volumes_incomplete: bool) -> Answer {
        Answer {
            skipped: Vec::new(),
            folders_missing: Vec::new(),
            folders_left_out: FoldersLeftOut::default(),
            total,
            shown,
            volumes_incomplete,
            reads_size_or_date: false,
            shows_sizes: false,
            sorts_by_size_or_date: false,
            metadata_pending: false,
            tests_writes: false,
            writes_partial: false,
            several_words: false,
        }
    }

    /// No match for two or more plain words hints at `|` and keeps exit 0,
    /// or 9 with -no-result-error, because the answer is complete.
    #[test]
    fn no_match_for_several_words_hints_at_or() {
        let several = |total| Answer {
            several_words: true,
            ..answer(total, total, false)
        };
        assert_eq!(several(0).warnings(), [Warning::NoMatchForAllWords]);
        assert_eq!(several(0).exit_code(false), ExitCode::Complete);
        assert_eq!(several(0).exit_code(true), ExitCode::NoMatches);
        assert!(several(3).warnings().is_empty());
        assert!(answer(0, 0, false).warnings().is_empty());
    }

    /// Bug 4 and the default limit: a list the limit cut, `-n 0` included,
    /// exits 10 with the shown and total counts on stderr, and an incomplete
    /// volume outranks it.
    #[test]
    fn a_cut_list_warns_and_exits_10() {
        let cut = answer(1_234_567, 20, false);
        assert_eq!(
            cut.warnings()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["showing 20 of 1,234,567 matches; narrow the query or pass -n all"]
        );
        assert_eq!(cut.exit_code(false).code(), 10);
        assert_eq!(answer(3, 0, false).exit_code(false).code(), 10);
        assert_eq!(answer(3, 3, false).exit_code(false).code(), 0);
        assert_eq!(answer(300, 20, true).exit_code(false).code(), 2);
    }

    /// A `-path` folder that was left out may hold matches, so the answer
    /// names it once and exits 2, also for no matches (9) or a cut list (10).
    /// gozlerd also leaves out the folder that gozler found missing.
    #[test]
    fn a_folder_left_out_exits_2_and_is_named() {
        let left_out = |total, shown| Answer {
            folders_missing: vec![r"C:\gone".into()],
            folders_left_out: FoldersLeftOut {
                not_indexed: vec![r"E:\x".into()],
                not_in_index: vec![r"C:\gone".into(), r"C:\off".into()],
            },
            ..answer(total, shown, false)
        };
        assert_eq!(left_out(0, 0).exit_code(true).code(), 2);
        assert_eq!(left_out(300, 20).exit_code(false).code(), 2);
        assert_eq!(
            left_out(0, 0).warnings()[0].to_string(),
            r"results may be incomplete: some folders were not searched: C:\gone does not exist; E:\x is not on an indexed volume; C:\off is not in the index"
        );
    }

    /// A count asks for no rows, yet it covers every match, so it never warns
    /// that the limit cut the list or exits 10.
    #[test]
    fn a_count_is_never_cut() {
        let mut count = answer(0, 0, false);
        count.add_totals(&QueryTotals {
            count: 3,
            files: None,
            folders: None,
            size: 0,
            volumes_incomplete: false,
            metadata_pending: false,
            writes_partial: false,
        });
        assert!(count.warnings().is_empty());
        assert_eq!(count.exit_code(false).code(), 0);
    }

    /// `-no-result-error` exits 9 only when nothing matched: not when `-n 0`
    /// hid the matches, and not when an incomplete volume or a skipped part
    /// of the query may hold some.
    #[test]
    fn no_matches_exits_9_only_with_the_switch() {
        assert_eq!(answer(0, 0, false).exit_code(true).code(), 9);
        assert_eq!(answer(0, 0, false).exit_code(false).code(), 0);
        assert_eq!(answer(3, 0, false).exit_code(true).code(), 10);
        assert_eq!(answer(0, 0, true).exit_code(true).code(), 2);
        let skipped = Answer {
            skipped: vec!["Thumbnail".into()],
            ..answer(0, 0, false)
        };
        assert_eq!(skipped.exit_code(true).code(), 2);
    }
}
