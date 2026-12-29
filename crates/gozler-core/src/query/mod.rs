//! The query engine: case folding, the query grammar, and the executor that
//! scans a [`crate::index::VolumeIndex`] and returns its matches' rows.
//!
//! [`crate::fold`] provides case folding; [`parse`] turns a query string into a
//! [`parse::ParsedQuery`] of AND-ed clauses (refusing what it cannot search,
//! such as an unknown function), with `dates` resolving each `dm:` value;
//! [`engine`] compiles it and runs it against the index with
//! scope, sort, and a limit; [`order`] owns the result order the engine and
//! the page builder both sort by; `rows` runs a search over one or more
//! volumes, through [`IndexedVolume`], and reads its rows a page at a time;
//! [`compare()`] compares selected entries with a destination folder;
//! [`TreePages`] lists the folders of a tree that the index vouches for.

mod compare;
mod dates;
pub mod engine;
pub mod mask;
mod need;
pub mod order;
pub mod parse;
mod paths;
mod related;
mod rows;
mod slots;
mod through;
mod tree;
pub(crate) mod wildcard;

pub use compare::{InvalidName, compare, volume_of};
pub use dates::{DateField, DateRange, QueryStart};
pub use engine::{CompiledQuery, MatchSums, MatchedParts, SizeOverflow, Totals, extension};
pub use mask::{MaskError, MaskScratch, NameMask};
pub use parse::{
    Clause, FolderChoice, Kind, LengthTarget, Malformed, Metadata, ParseOptions, ParsedQuery,
    QueryError, Relation, SIZE_WORDS, SizeRange, SizeWord, Term, TermMatch, Test, parse_query,
    parse_query_with, regex_test,
};
pub use paths::{FolderId, ResultNames};
pub use rows::{
    FoldersLeftOut, HeldVolume, IndexedVolume, IntoSnapshotError, NotIndexed, PathRow,
    QueryOutcome, ResultRows, ResultSnapshot, ResultSnapshotGone, RowView, RowsSpec, SearchTotals,
    SnapshotRow, SnapshotRows, SortAgainError, Stopped, TooManyVolumes, TotalsError, Viewer,
    run_query, search_totals,
};
pub use tree::TreePages;
