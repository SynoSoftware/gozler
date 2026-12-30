//! The query executor: compile a [`ParsedQuery`] into a [`CompiledQuery`],
//! scan the index, apply scope and sort, and return the matches' rows or the
//! totals of every match.
//!
//! The scan matches each candidate against the index's precomputed folded name
//! (case-insensitive queries) and tests the cheapest clauses first: kind and
//! attributes, size and date, then name substrings and wildcards, then ext,
//! then regular expressions of the name, then (only for survivors) scope
//! ancestry, the path terms that one component of the path decides, and the
//! clauses that test the full path. The `paths` module answers both from a
//! cache of each folder built once per query: a component term reads its
//! folder's bits and its own name, with no path built, and any other path
//! term costs one copy of the full path per candidate. A match
//! holds no full path: it becomes a row, its entry and its file ID, which
//! [`super::ResultRows`] reads again when a page is built.

use super::dates::DateRange;
use super::need::Need;
use super::order::{
    KeyValue, OrderFields, SortRecord, compare, folder_ranks, known_value, packed_folder_rank,
    primary_key,
};
use super::parse::{
    Kind, LengthTarget, Malformed, Metadata, ParsedQuery, QueryError, SizeRange, TermMatch, Test,
    term_count,
};
use super::paths::{
    ComponentBits, DirPaths, FolderCopy, FolderFacts, NameForm, ResultNames, root_name,
};
use super::related::{Memo, NameTest as RelatedName, Related, Relation as RelatedTest};
use super::rows::VolumeRows;
use super::slots::Slots;
use super::through::{LinkPaths, Target as LinkTarget, Through};
use super::wildcard::{CodePointBuf, OneName, Wildcard};
use crate::attributes::PackedAttributes;
use crate::fold::fold_accents;
use crate::index::repeats::RepeatTest;
use crate::index::store::{ChangeMark, ChangeTime, NameId, NamePair};
use crate::index::volume::SubtreeWalk;
use crate::index::writes::{Low, Values, Written};
use crate::index::{EntryView, SeenBy, VolumeIndex};
use crate::links::{Links, Reached};
use crate::scope::{Scope, VolumeMounts};
use crate::types::{EntryIdx, Frn, SortDir, SortKey, SortSpec};
use memchr::memmem;
use regex::bytes::{Regex, RegexBuilder};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::borrow::Cow;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How many matches are files and how many are folders, and the space each
/// kind takes. The files' sum adds the sizes that are known and counts the
/// files whose size is not, so a search on a volume whose size pass stopped
/// still shows the space it found. A sum stops at `u64::MAX`, which only a
/// corrupt size makes it reach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchSums {
    pub files: u64,
    /// The summed size in bytes of the matching files whose size is known,
    /// each name of a hard-linked file counted.
    pub file_bytes: u64,
    /// The matching files whose size is unknown, which `file_bytes` leaves
    /// out.
    pub files_without_size: u64,
    pub folders: u64,
    /// The summed size in bytes of the matching folders, without a folder
    /// that another matching folder holds, so it is the space they take.
    pub folder_bytes: u64,
    /// `folder_bytes` is only a lower bound: the size pass stopped on a
    /// volume searched, so a folder's size counts only the files it read
    /// ([`VolumeIndex::folder_sizes_at_least`]), or a matching folder's size
    /// is unknown.
    pub folder_bytes_at_least: bool,
}

impl MatchSums {
    /// Adds `other`, the sums of another volume's matches.
    pub fn add(&mut self, other: MatchSums) {
        self.files += other.files;
        self.file_bytes = self.file_bytes.saturating_add(other.file_bytes);
        self.files_without_size += other.files_without_size;
        self.folders += other.folders;
        self.folder_bytes = self.folder_bytes.saturating_add(other.folder_bytes);
        self.folder_bytes_at_least |= other.folder_bytes_at_least;
    }
}

/// The [`MatchSums`] of the entries `matches`, whose folders
/// `matches_folder` tells. A folder inside another matching folder adds to
/// the count only, because its size is in that folder's.
pub(super) fn sums_of(
    index: &VolumeIndex,
    matches: impl Iterator<Item = EntryIdx>,
    matches_folder: impl Fn(EntryIdx) -> bool,
) -> MatchSums {
    // A loop in the parent links, which a move can make until the next
    // journal record breaks it, never reaches the root; the walk stops after
    // more folders than a Windows path can hold.
    const MAX_DEPTH: usize = 1 << 15;
    let held = |folder: EntryIdx| {
        let mut parent = index.entry(folder).parent();
        for _ in 0..MAX_DEPTH {
            if parent == crate::types::NIL || parent == index.root() {
                return false;
            }
            if matches_folder(parent) {
                return true;
            }
            parent = index.entry(parent).parent();
        }
        false
    };
    let mut sums = MatchSums {
        folder_bytes_at_least: index.folder_sizes_at_least(),
        ..MatchSums::default()
    };
    for idx in matches {
        let entry = index.entry(idx);
        if entry.is_dir() {
            sums.folders += 1;
            if !held(idx) {
                // Only an index whose size pass has not ended lacks a
                // folder's size, and the daemon searches none that holds a
                // folder.
                match entry.size() {
                    Some(size) => sums.folder_bytes = sums.folder_bytes.saturating_add(size),
                    None => sums.folder_bytes_at_least = true,
                }
            }
        } else {
            sums.files += 1;
            match entry.size() {
                Some(size) => sums.file_bytes = sums.file_bytes.saturating_add(size),
                None => sums.files_without_size += 1,
            }
        }
    }
    sums
}

/// How many matches are files and folders, and the summed size of the
/// matching files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: u64,
    pub folders: u64,
    /// Bytes. A file whose size is unknown adds nothing, and a folder adds
    /// nothing, because its size is the sum of its files.
    pub size: u64,
}

impl Totals {
    /// Every match, files and folders.
    pub fn count(&self) -> u64 {
        self.files + self.folders
    }

    /// Adds `other`, failing rather than wrapping when the size passes
    /// `u64::MAX`, which only a corrupt size in the index can make it do.
    pub fn add(&mut self, other: Totals) -> Result<(), SizeOverflow> {
        self.size = self.size.checked_add(other.size).ok_or(SizeOverflow)?;
        self.files += other.files;
        self.folders += other.folders;
        Ok(())
    }

    /// The totals of the entries `matches` of `index`.
    fn of(
        index: &VolumeIndex,
        matches: impl Iterator<Item = EntryIdx>,
    ) -> Result<Self, SizeOverflow> {
        let mut totals = Totals::default();
        for entry in matches.map(|idx| index.entry(idx)) {
            if entry.is_dir() {
                totals.folders += 1;
            } else {
                totals.files += 1;
                let size = entry.size().unwrap_or(0);
                totals.size = totals.size.checked_add(size).ok_or(SizeOverflow)?;
            }
        }
        Ok(totals)
    }
}

/// The summed size of the matching files does not fit in a `u64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the total size of the matches does not fit in 64 bits")]
pub struct SizeOverflow;

/// The most terms one query may hold, counting each `ext:` value, and a
/// clause without terms as one. The engine tests each candidate against every
/// term under the volume's index read lock, so the cost of a query grows with
/// its term count; without a cap, one query from any local user holds that
/// lock, and the journal tail waiting behind it, for minutes. Real queries use
/// a few terms, and 256 still fits a long `ext:` list.
pub(crate) const MAX_QUERY_TERMS: usize = 256;

/// The most regular expressions one query may hold. Each compiled regex keeps
/// up to [`REGEX_SIZE_LIMIT`] for each of its forward and reverse automata, up
/// to [`REGEX_CACHE_LIMIT`] of lazy DFA cache for each, and a one-pass DFA of
/// up to 1 MiB that the `regex` crate does not let a caller lower, so the cap
/// keeps a query from any local user to tens of megabytes. A name pass that
/// runs on helper threads ([`NamePass`]) gives each helper a lazy DFA cache of
/// its own, forward and reverse, up to [`REGEX_CACHE_LIMIT`] each, for each
/// regex, so the bound grows by at most [`MAX_HELPERS`] such caches for each
/// regex while the pass runs. One expression can hold any number of
/// alternatives.
pub(crate) const MAX_QUERY_REGEXES: usize = 8;

/// The most tests of related entries, such as `descendant:` or
/// `sibling-count:`, one query may hold. Each keeps a few numbers for each
/// folder it reads until its scan ends ([`super::related::Memo`]), so the
/// cap keeps a query from any local user to a bounded multiple of the
/// volume's folder count.
pub(crate) const MAX_QUERY_RELATED: usize = 8;

/// The largest compiled automaton of one regular expression, a tenth of the
/// `regex` crate's default: it still fits `\w{20}`, and a pattern past it is
/// refused as malformed.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// The lazy DFA cache of one regular expression; past it, the crate clears
/// the cache or falls back to a slower engine, never fails.
const REGEX_CACHE_LIMIT: usize = 1 << 20;

/// A [`ParsedQuery`] ready to test entries: its text folded unless it matches
/// case, its wildcards and regular expressions compiled and its needles built
/// into finders, once per query instead of once per candidate.
///
/// The daemon compiles the query, not the client, because the index's folded
/// names come from the daemon's fold, and a client from another release can
/// fold some text differently. Compiling also refuses a query from any local
/// user that holds too many terms ([`QueryError::TooManyTerms`]) or regular
/// expressions ([`QueryError::TooManyRegexes`]), or a regular expression that
/// is malformed or compiles past its size limit.
pub struct CompiledQuery {
    /// Whether the scan reads names and full paths as stored: the query's
    /// `case:`, or a term's own `case:` on a test that reads them.
    match_case: bool,
    /// The query's `case:`, which the scope folders follow.
    scope_case: bool,
    /// Every clause, cheapest first. The clauses from `component_clauses` on
    /// read the entry's [`ComponentBits`] and those from `path_clauses` on
    /// the full path, so both run after the scope check, and the path
    /// clauses last.
    clauses: Vec<CompiledClause>,
    component_clauses: usize,
    path_clauses: usize,
    /// An ordered filename proves every component and path clause; its
    /// parent still has to have a valid path.
    names_decide_path: bool,
    /// The matcher of each [`Check::Component`], by its bit.
    components: Vec<Matcher>,
    /// The bit and the needle of the [`Check::Component`] with the longest
    /// needle that is a clause on its own and not negated: every match has a
    /// path component that contains it. Drives the component walk of
    /// [`visit_candidates`] when no `prefilter` drives the arena scan.
    component_literal: Option<(u8, Vec<u8>)>,
    /// Literals one of which the folded name of every match holds where the
    /// literal says, from the clause whose every term is a positive name
    /// term, name wildcard (`.dll` of `*.dll`), `ext:` (`.ext` for each
    /// value) or name `regex:` (what its matches start with): one for
    /// `report`, two for `report|notes` or `ext:pdf;jpg`. Drives the
    /// folded-arena prefilter scan; empty when no clause offers them (then
    /// the query iterates every entry). [`CompiledClause::name_literals`]
    /// says which clause offers the fewest.
    ///
    /// No other clause supplies them: a negated term lets through names
    /// without the literal, the text of a path term can lie in any folder of
    /// the path, and the literal of `*\docs\*` is `\docs\`, which no name
    /// contains.
    prefilter: Vec<Literal>,
    /// The clause `file:`, which the name scan tests of each entry in place
    /// of an `ext:` clause that it decides once per name
    /// ([`CompiledClause::tests_only_extension`]).
    files: CompiledClause,
    /// The request's query has no clause, so it matches every entry; the
    /// clause [`Self::with_links`] adds for a scope does not count.
    every_entry: bool,
    /// The scope folders the query was compiled for ([`Self::with_links`]).
    scope: Option<LinkedScope>,
    link_targets: Vec<LinkTarget>,
}

/// The scope folders of a search, as [`CompiledQuery::with_links`]
/// resolved them.
#[derive(Clone)]
pub(super) struct LinkedScope {
    /// The folders as the request gave them.
    given: Vec<String>,
    /// The real folder of each of `given`, in its order: the folder with
    /// each link on its path followed. It decides the volume the folder is
    /// on.
    pub(super) real: Vec<String>,
    /// The folders a search below them reaches ([`Links::reached_from`]).
    pub(super) reached: Vec<Reached>,
    /// The search reads only the real folders; otherwise it reads every
    /// volume.
    pub(super) walks: bool,
}

impl LinkedScope {
    /// The folders `given`, each with the links on its path followed. A
    /// folder that a link below it leads out of makes the search read every
    /// volume, unless a lone `parent:` of it, one of `parents`, keeps the
    /// search to that folder: a link below it adds nothing directly in it.
    fn new(given: &[&str], links: &Links, parents: &[&str]) -> Self {
        let real: Vec<String> = given.iter().map(|folder| links.real_path(folder)).collect();
        let walks = real.iter().all(|real| {
            parents.contains(&real.trim_end_matches(['\\', '/'])) || !links.lead_out_of(real)
        });
        LinkedScope {
            given: given.iter().map(|&folder| folder.to_owned()).collect(),
            reached: links.reached_from(&real),
            walks,
            real,
        }
    }

    /// Whether the search has several folders, so that it names each one it
    /// leaves out and answers for the others.
    pub(super) fn is_several(&self) -> bool {
        self.given.len() > 1
    }

    /// The folder as the request gave it whose real folder is `real`; `None`
    /// for a folder that only a link reaches.
    pub(super) fn given_of(&self, real: &str) -> Option<&str> {
        let at = self.real.iter().position(|folder| folder == real)?;
        Some(&self.given[at])
    }
}

/// The starts of the full paths of rows below the real folder `real`: the
/// folder as its volume prints it ([`Scope::of`] routes it, and
/// [`VolumeMounts::display_prefix`] is how its rows start), and as typed,
/// which rows of a volume mounted below the folder start with. Each ends in a
/// separator, so a sibling whose name starts the same does not match.
fn printed_below(real: &str, mounts: &[VolumeMounts<'_>]) -> SmallVec<[String; 2]> {
    let below = |folder: &str| format!("{}\\", folder.trim_end_matches(['\\', '/']));
    let mut starts: SmallVec<[String; 2]> = SmallVec::new();
    if let Scope::Folder { volume, folder } = Scope::of(Some(real), mounts.iter().copied()) {
        let prefix = mounts[volume]
            .display_prefix()
            .trim_end_matches(['\\', '/']);
        starts.push(below(&format!("{prefix}\\{folder}")));
    }
    let typed = below(real);
    if !starts.contains(&typed) {
        starts.push(typed);
    }
    starts
}

/// Terms of which at least one must pass.
struct CompiledClause {
    terms: Vec<CompiledTerm>,
}

struct CompiledTerm {
    negated: bool,
    check: Check,
    through: Option<Through>,
}

/// A [`Test`] with its text folded unless the query matches case, its
/// wildcards compiled and its substrings built into finders.
// A query holds a handful of checks, and each tests every candidate, so
// boxing the large `Text` would buy no memory and cost a load per test.
#[allow(clippy::large_enum_variant)]
pub(super) enum Check {
    Kind(Kind),
    /// The entry has every packed attribute, and is a folder when `folder`
    /// is set: the test of D, which the folder flag answers.
    Attributes {
        packed: PackedAttributes,
        folder: bool,
    },
    Size(SizeRange),
    DateModified(DateRange),
    DateCreated(DateRange),
    /// The range starts almost a second before the query's, because the index
    /// keeps a time as the start of its second: a time matches when the
    /// query's range holds any part of its second.
    DateChanged(DateRange),
    Unknown(Metadata),
    Length {
        target: LengthTarget,
        range: SizeRange,
    },
    Child {
        matcher: Matcher,
        form: NameForm,
    },
    /// How many folders hold the entry, the root included.
    Depth(SizeRange),
    /// How many entries of `kind`, or of every kind, a folder holds directly;
    /// unknown for a folder the request may not list.
    ChildCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// How many times a folder's path ends in the same group of names. The
    /// test stops early on a folder whose name occurs fewer than `least`
    /// times on its path, the fewest copies the range accepts, or 2 when it
    /// accepts 1.
    Repeats {
        range: SizeRange,
        least: u32,
    },
    /// The writes of the last hour of a file's name or a folder's files
    /// ([`crate::index::writes::Writes::of_entry`]); unknown without a table,
    /// and for a folder the request may not list.
    Writes(SizeRange),
    /// The bytes those writes put on the disk, as for [`Check::Writes`].
    Written(SizeRange),
    /// Folded whatever the query's case, as es compares extensions.
    Extension(Vec<Vec<u8>>),
    /// The folder's full path, without a trailing separator, which the full
    /// path of the folder that holds the entry must equal.
    Parent(Vec<u8>),
    /// Each folder's full path, folded whatever the query's case because
    /// Windows compares folder names ignoring it, without a trailing
    /// separator, and whether it is left out. A map, so an entry costs one
    /// lookup per folder above it, however many folders the test names.
    /// `fold_path` is set when the query matches case, so the entry's full
    /// path arrives unfolded.
    Folders {
        folders: FxHashMap<Vec<u8>, bool>,
        fold_path: bool,
    },
    Text(Target, Matcher),
    /// A path text test that one component of the full path decides, read
    /// as this bit of the entry's [`ComponentBits`]; its matcher is in
    /// [`CompiledQuery::components`]. See [`Matcher::component_needle`] and
    /// [`Matcher::is_first_component_start`].
    Component(u8),
    /// A test of the entries related to the entry, which the scan's
    /// [`Scratch::related`] answers once for each folder. Boxed, because few
    /// queries hold one and it would widen every check.
    Related(Box<Related>),
    /// How many entries of `kind`, or of every kind, are below a folder, as
    /// [`VolumeIndex::contents`] counts them; unknown before the size and
    /// date pass ends.
    DescendantCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// The name without its extension, in the form the test compares.
    Stem {
        matcher: Matcher,
        form: NameForm,
    },
    /// The name folded for case only, keeping its accents, unless the query
    /// matches case (`fold` is then unset, and the name is read as stored).
    Diacritics {
        matcher: Matcher,
        fold: bool,
    },
    /// Whether a folder holds a visible entry of `kind`, or of every kind,
    /// whose size is in `range`.
    ChildSize {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// Whether a folder holds a visible entry of `kind`, or of every kind,
    /// whose date modified is in `range`.
    ChildDate {
        kind: Option<Kind>,
        range: DateRange,
    },
    /// The sum of the sizes of the visible files directly in a folder.
    TotalChildSize(SizeRange),
    /// A term's own `nocase:` in a scan that reads names as stored: the
    /// check reads the index's folded name, and the full path folded here
    /// when `path` says it reads it.
    Folded {
        check: Box<Check>,
        path: bool,
    },
}

/// The text a [`Check::Text`] reads, in the form the query compares: folded
/// unless it matches case.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Name,
    Path,
}

/// How a [`Check::Text`] compares its text.
pub(super) enum Matcher {
    Contains(memmem::Finder<'static>),
    WholeWord(memmem::Finder<'static>),
    WordStart(memmem::Finder<'static>),
    Start(Vec<u8>),
    /// Matches the whole text.
    Wildcard(Wildcard),
    /// Compiled case-insensitive unless the query matches case, when it
    /// tests the folded text like every other matcher. Only the pattern's
    /// non-ASCII runs are folded ([`folded_pattern`]), because folding its
    /// ASCII would turn `\D` into `\d`. A text that lacks the pattern's
    /// `need` is turned away before the pattern runs.
    Regex {
        regex: Regex,
        need: Option<Need>,
    },
    Ordered {
        terms: Vec<OrderedTerm>,
        /// The query's match mode, which `terms` read for each term.
        term_match: TermMatch,
    },
}

/// One term of [`Matcher::Ordered`] and where in the text it counts,
/// decided when the query compiles: a start of the name only for the first
/// term, and a word start only for a term that starts with a letter or
/// digit, because one that does not starts its own word.
pub(super) struct OrderedTerm {
    finder: memmem::Finder<'static>,
    term_match: TermMatch,
}

impl CompiledQuery {
    /// Compiles `parsed`, or refuses it with [`QueryError::TooManyTerms`].
    pub fn new(parsed: &ParsedQuery) -> Result<Self, QueryError> {
        let terms: usize = parsed
            .clauses
            .iter()
            .map(|clause| {
                let terms: usize = clause.terms.iter().map(term_count).sum();
                terms.max(1)
            })
            .sum();
        if terms > MAX_QUERY_TERMS {
            return Err(QueryError::TooManyTerms(terms));
        }
        let regexes = parsed
            .clauses
            .iter()
            .flat_map(|clause| &clause.terms)
            .filter(|term| matches!(term.test.uncased(), Test::NameRegex(_) | Test::PathRegex(_)))
            .count();
        if regexes > MAX_QUERY_REGEXES {
            return Err(QueryError::TooManyRegexes(regexes));
        }
        let related = parsed
            .clauses
            .iter()
            .flat_map(|clause| &clause.terms)
            .filter(|term| {
                matches!(
                    term.test.uncased(),
                    Test::Related { .. } | Test::AncestorName(_) | Test::SiblingCount { .. }
                )
            })
            .count();
        if related > MAX_QUERY_RELATED {
            return Err(QueryError::TooManyRelated(related));
        }

        let scope_case = parsed.match_case;
        let match_case = scope_case
            || (parsed.clauses.iter().flat_map(|clause| &clause.terms)).any(|term| {
                let (match_case, test) = term.test.cased(scope_case);
                match_case && reads_scan_form(test)
            });
        let mut clauses = parsed
            .clauses
            .iter()
            .map(|clause| {
                let terms = clause
                    .terms
                    .iter()
                    .map(|term| {
                        Ok(CompiledTerm {
                            negated: term.negated,
                            check: compile(&term.test, scope_case, match_case)?,
                            through: None,
                        })
                    })
                    .collect::<Result<_, QueryError>>()?;
                Ok(CompiledClause { terms })
            })
            .collect::<Result<Vec<_>, QueryError>>()?;
        let checks = clauses.iter_mut().flat_map(|clause| &mut clause.terms);
        for (slot, related) in (checks.filter_map(|term| match &mut term.check {
            Check::Related(related) => Some(related),
            _ => None,
        }))
        .enumerate()
        {
            related.slot = slot;
        }

        // A path wildcard that one name decides needs no full path: `*.dll`
        // tests the name, which the prefilter below then scans for, and
        // `*report*` is a path term that the components below decide.
        for term in clauses.iter_mut().flat_map(|clause| &mut clause.terms) {
            let Check::Text(target @ Target::Path, Matcher::Wildcard(wildcard)) = &mut term.check
            else {
                continue;
            };
            match wildcard.one_name() {
                Some(OneName::Last) => *target = Target::Name,
                Some(OneName::Inside(text)) => {
                    let finder = memmem::Finder::new(&text).into_owned();
                    term.check = Check::Text(Target::Path, Matcher::Contains(finder));
                }
                None => {}
            }
        }

        // Every match contains a literal of the prefilter, so scanning for
        // them yields a superset of the matches that the clauses then verify.
        // Fewer literals scan the names fewer times, and a longer shortest
        // literal finds fewer names; the first of equal clauses wins.
        let prefilter = clauses
            .iter()
            .filter_map(|clause| clause.name_literals(match_case))
            .min_by_key(|literals| {
                let shortest = literals.iter().map(|literal| literal.text.len()).min();
                (literals.len(), std::cmp::Reverse(shortest))
            })
            .unwrap_or_default();

        // A clause whose every term one component decides reads its bits
        // instead of the full path. A clause that mixes in another path test
        // builds the path anyway, so its terms keep their path tests.
        let mut components = Vec::new();
        for clause in &mut clauses {
            let decided = clause.terms.iter().all(|term| {
                matches!(&term.check, Check::Text(Target::Path, matcher)
                    if matcher.component_needle().is_some() || matcher.is_first_component_start())
            });
            if !decided || components.len() + clause.terms.len() > MAX_COMPONENT_TERMS {
                continue;
            }
            for term in &mut clause.terms {
                let bit = u8::try_from(components.len())
                    .expect("at most MAX_COMPONENT_TERMS component terms");
                let Check::Text(_, matcher) =
                    std::mem::replace(&mut term.check, Check::Component(bit))
                else {
                    unreachable!("every term of the clause is a path text term");
                };
                components.push(matcher);
            }
        }
        // Ordered path words imply these component checks. They are scan
        // prefilters, not extra terms in the request or its term budget.
        let mut prefilters = Vec::new();
        for clause in &clauses {
            let [
                CompiledTerm {
                    negated: false,
                    check: Check::Text(Target::Path, Matcher::Ordered { terms, .. }),
                    ..
                },
            ] = clause.terms.as_slice()
            else {
                continue;
            };
            for term in terms {
                if components.len() == MAX_COMPONENT_TERMS {
                    break;
                }
                let finder = term.finder.clone();
                let matcher = match term.term_match {
                    TermMatch::Anywhere => Matcher::Contains(finder),
                    TermMatch::WholeWords => Matcher::WholeWord(finder),
                    TermMatch::NameStart => Matcher::Start(finder.needle().to_vec()),
                    TermMatch::WordStart => Matcher::WordStart(finder),
                };
                if matcher.component_needle().is_none() && !matcher.is_first_component_start() {
                    continue;
                }
                let bit = u8::try_from(components.len())
                    .expect("at most MAX_COMPONENT_TERMS component terms");
                components.push(matcher);
                prefilters.push(CompiledClause {
                    terms: vec![CompiledTerm {
                        negated: false,
                        check: Check::Component(bit),
                        through: None,
                    }],
                });
            }
        }
        clauses.extend(prefilters);
        let mut component_literal: Option<(u8, &[u8])> = None;
        for clause in &clauses {
            if let [term] = clause.terms.as_slice()
                && !term.negated
                && let Check::Component(bit) = term.check
                && let Some(needle) = components[usize::from(bit)].component_needle()
                && needle.len() > component_literal.map_or(0, |(_, longest)| longest.len())
            {
                component_literal = Some((bit, needle));
            }
        }
        let component_literal = component_literal.map(|(bit, needle)| (bit, needle.to_vec()));

        // A stable sort keeps the query's order among clauses of one cost.
        clauses.sort_by_key(CompiledClause::cost);
        let reading = |reads| clauses.partition_point(|clause| clause.cost().0 < reads);
        let component_clauses = reading(Reads::Components);
        let path_clauses = reading(Reads::Path);
        let names_decide_path = !components.is_empty()
            && match &clauses[path_clauses..] {
                [ordered] => ordered.name_decides_components(
                    &clauses[component_clauses..path_clauses],
                    &components,
                ),
                _ => false,
            };
        Ok(Self {
            match_case,
            scope_case,
            clauses,
            component_clauses,
            path_clauses,
            names_decide_path,
            components,
            component_literal,
            prefilter,
            files: CompiledClause {
                terms: vec![CompiledTerm {
                    negated: false,
                    check: Check::Kind(Kind::File),
                    through: None,
                }],
            },
            every_entry: parsed.clauses.is_empty(),
            scope: None,
            link_targets: Vec::new(),
        })
    }

    /// [`Self::new`] for a search below any of `scopes` that goes through
    /// `links`, as gozlerd runs one: each scope and each `parent:` folder
    /// are their real folders, and literal and wildcard path tests with a
    /// separator also test the paths that reach an entry through the links.
    /// When a scope holds a link to a folder outside it, the search reads
    /// every volume, and the scopes become one clause of path tests of that
    /// kind, one for each scope (`LinkedScope::new`). Each tests the scope as
    /// its volume's rows print it, so a scope typed by the volume's GUID path
    /// or by another mount still finds them: `mounts` are the volumes, and
    /// without them a scope is tested as it was typed.
    pub fn with_links(
        parsed: &ParsedQuery,
        links: &Links,
        scopes: &[&str],
        mounts: &[VolumeMounts<'_>],
    ) -> Result<Self, QueryError> {
        let mut parsed = parsed.clone();
        for term in parsed.clauses.iter_mut().flat_map(|c| &mut c.terms) {
            let test = match &mut term.test {
                Test::Cased { test, .. } => test.as_mut(),
                test => test,
            };
            if let Test::Parent(folder) = test {
                *folder = links.real_path(folder);
            }
        }
        let mut query = Self::new(&parsed)?;
        if !scopes.is_empty() {
            let parents: Vec<&str> = (parsed.clauses.iter())
                .filter_map(|clause| match clause.terms.as_slice() {
                    [term] if !term.negated => match &term.test {
                        Test::Parent(parent) => Some(parent.trim_end_matches(['\\', '/'])),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            let scope = LinkedScope::new(scopes, links, &parents);
            if !scope.walks {
                // Internal scope enforcement does not use a user term's slot.
                let terms = (scope.real.iter())
                    .flat_map(|real| printed_below(real, mounts))
                    .map(|below| {
                        Ok(CompiledTerm {
                            negated: false,
                            check: compile(
                                &Test::PathStart(below),
                                query.scope_case,
                                query.match_case,
                            )?,
                            through: None,
                        })
                    })
                    .collect::<Result<_, QueryError>>()?;
                query.clauses.push(CompiledClause { terms });
                query.names_decide_path = false;
            }
            query.scope = Some(scope);
        }
        let mut terms = query.clauses.iter().flat_map(|c| &c.terms);
        if links.is_empty() || !terms.any(|term| term.check.link_matcher().is_some()) {
            return Ok(query);
        }
        let path_clauses = query.path_clauses;
        let paths = LinkPaths::new(links, query.match_case);
        // For the terms that fold the path ([`Check::Folded`]); it numbers
        // the targets alike.
        let mut folded_paths = None;
        for term in query.clauses[path_clauses..]
            .iter_mut()
            .flat_map(|c| &mut c.terms)
        {
            let Some((matcher, folded)) = term.check.link_matcher() else {
                continue;
            };
            let paths = if folded {
                &*folded_paths.get_or_insert_with(|| LinkPaths::new(links, false))
            } else {
                &paths
            };
            term.through = Some(paths.compile(matcher));
        }
        query.link_targets = paths.targets;
        Ok(query)
    }

    /// The scope folders `scopes` as a search with this query reads them:
    /// as [`Self::with_links`] resolved them when they are the scopes it was
    /// compiled for, and otherwise as they are, through no link. `None`
    /// without a scope.
    pub(super) fn linked(&self, scopes: &[&str]) -> Option<Cow<'_, LinkedScope>> {
        if scopes.is_empty() {
            return None;
        }
        Some(match &self.scope {
            Some(compiled) if compiled.given == scopes => Cow::Borrowed(compiled),
            _ => Cow::Owned(LinkedScope::new(scopes, &Links::default(), &[])),
        })
    }

    /// Whether the request's query has no clause, so a totals search below
    /// folders is the sums the index keeps for them
    /// ([`VolumeIndex::contents`]).
    pub(super) fn matches_every_entry(&self) -> bool {
        self.every_entry
    }

    /// Whether the query's `case:` matches case, which its scope folder
    /// follows too.
    pub(super) fn scope_case(&self) -> bool {
        self.scope_case
    }

    /// The bits of the [`Check::Component`] terms that `text`, one path
    /// component in the form the query compares, matches; a start only when
    /// the component is the path's `first`.
    fn component_bits(&self, text: &[u8], first: bool, code_points: &mut CodePointBuf) -> u64 {
        let mut bits = 0;
        for (bit, matcher) in self.components.iter().enumerate() {
            let decides = first || !matches!(matcher, Matcher::Start(_));
            if decides && matcher.matches(text, code_points) {
                bits |= 1 << bit;
            }
        }
        bits
    }

    fn has_empty_clause(&self) -> bool {
        self.clauses.iter().any(|clause| clause.terms.is_empty())
    }

    /// The deepest [`VolumeIndex::depth`] a match can have: the smallest
    /// upper end of a clause that is one positive `depth:` term. A negated
    /// term, or one beside another term in its clause, bounds nothing.
    fn deepest(&self) -> Option<u32> {
        self.clauses
            .iter()
            .filter_map(|clause| match clause.terms.as_slice() {
                [
                    CompiledTerm {
                        negated: false,
                        check: Check::Depth(range),
                        ..
                    },
                ] => u32::try_from(range.max).ok(),
                _ => None,
            })
            .min()
    }

    /// Whether `root`, the name of a volume's root in the form the query
    /// compares, fails a clause of one positive start that it alone decides,
    /// so that nothing on the volume matches. A root mounted nowhere has no
    /// name, and decides nothing.
    fn root_fails(&self, root: &[u8]) -> bool {
        !root.is_empty()
            && self
                .clauses
                .iter()
                .any(|clause| match clause.terms.as_slice() {
                    [
                        CompiledTerm {
                            negated: false,
                            check: Check::Component(bit),
                            ..
                        },
                    ] => matches!(&self.components[usize::from(*bit)],
                    Matcher::Start(start) if !root.starts_with(start)),
                    _ => false,
                })
    }

    /// What the query reads of the index besides each entry's own name and
    /// values.
    pub(super) fn reach(&self) -> Reach {
        let terms = self.clauses.iter().flat_map(|clause| &clause.terms);
        terms
            .map(|term| match term.check {
                Check::Child { .. }
                | Check::ChildCount { .. }
                | Check::Writes(_)
                | Check::Written(_)
                | Check::Related(_)
                | Check::DescendantCount { .. }
                | Check::ChildSize { .. }
                | Check::ChildDate { .. }
                | Check::TotalChildSize(_) => Reach::Elsewhere,
                // A folder's size changes with the files below it, and the
                // change note holds only those files.
                Check::Size(_) | Check::Unknown(Metadata::Size) => Reach::Elsewhere,
                Check::Text(Target::Path, _)
                | Check::Component(_)
                | Check::Parent(_)
                | Check::Folders { .. }
                | Check::Depth(_)
                | Check::Repeats { .. }
                | Check::Length {
                    target: LengthTarget::FullPath,
                    ..
                }
                | Check::Folded { path: true, .. } => Reach::Folders,
                _ if term.through.is_some() => Reach::Folders,
                _ => Reach::Entry,
            })
            .max()
            .unwrap_or(Reach::Entry)
    }
}

/// What a query reads of the index besides each entry's own name and values
/// ([`CompiledQuery::reach`]), which says what a change to other entries can
/// change of its matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    /// Nothing: an entry matches by itself.
    Entry,
    /// The folders above the entry: their names, as its full path, and how
    /// many there are.
    Folders,
    /// The entries below a folder, or the writes, which change without a
    /// change to the entry.
    Elsewhere,
}

/// The most terms of one query that [`ComponentBits`] decide, one bit each;
/// the terms past it test the full path.
const MAX_COMPONENT_TERMS: usize = u64::BITS as usize;

/// The most literals a prefilter scans the names for. Each is one pass over
/// the folded names, so past a few, testing every name costs less. A path
/// term's candidate walk takes the same limit, which no measurement has tuned
/// for it.
const MAX_PREFILTER_LITERALS: usize = 8;

/// A text that the name scan looks for in the folded names, and where in a
/// name it counts: [`TermMatch`] read for one text, so `NameStart` is the
/// start of the name.
struct Literal {
    text: Vec<u8>,
    term_match: TermMatch,
}

impl Literal {
    fn anywhere(text: Vec<u8>) -> Self {
        Literal {
            text,
            term_match: TermMatch::Anywhere,
        }
    }
}

/// What [`for_each_name_containing_any`] looks for: a text, and where in a
/// name it counts. A plain text, as a path walk looks for, counts anywhere.
trait Needle {
    fn text(&self) -> &[u8];

    fn term_match(&self) -> TermMatch {
        TermMatch::Anywhere
    }
}

impl Needle for &[u8] {
    fn text(&self) -> &[u8] {
        self
    }
}

impl Needle for Vec<u8> {
    fn text(&self) -> &[u8] {
        self
    }
}

impl Needle for Literal {
    fn text(&self) -> &[u8] {
        &self.text
    }

    fn term_match(&self) -> TermMatch {
        self.term_match
    }
}

/// `literals` without each one that holds another, because every name that
/// contains it contains the other; `None` when one is empty, which every name
/// contains, or when more than [`MAX_PREFILTER_LITERALS`] remain.
fn fewest_literals(mut literals: Vec<Vec<u8>>) -> Option<Vec<Vec<u8>>> {
    if literals.iter().any(Vec::is_empty) {
        return None;
    }
    literals.sort_unstable_by_key(Vec::len);
    let mut kept: Vec<Vec<u8>> = Vec::new();
    for literal in literals {
        if !kept
            .iter()
            .any(|short| memmem::find(&literal, short).is_some())
        {
            kept.push(literal);
        }
    }
    (!kept.is_empty() && kept.len() <= MAX_PREFILTER_LITERALS).then_some(kept)
}

/// What a clause reads of an entry, in the order the scan has it: the
/// entry's own columns, then its [`ComponentBits`], then its full path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reads {
    Entry,
    Components,
    Path,
}

impl CompiledClause {
    fn name_decides_components(&self, clauses: &[CompiledClause], components: &[Matcher]) -> bool {
        let [
            CompiledTerm {
                negated: false,
                check: Check::Text(Target::Path, Matcher::Ordered { terms, term_match }),
                ..
            },
        ] = self.terms.as_slice()
        else {
            return false;
        };
        if *term_match == TermMatch::NameStart {
            return false;
        }
        clauses.iter().all(|clause| {
            let [
                CompiledTerm {
                    negated: false,
                    check: Check::Component(bit),
                    ..
                },
            ] = clause.terms.as_slice()
            else {
                return false;
            };
            let finder = match (&components[usize::from(*bit)], term_match) {
                (Matcher::Contains(finder), _) => finder,
                (Matcher::WordStart(finder), TermMatch::WordStart | TermMatch::WholeWords) => {
                    finder
                }
                (Matcher::WholeWord(finder), TermMatch::WholeWords) => finder,
                _ => return false,
            };
            terms
                .iter()
                .any(|term| term.finder.needle() == finder.needle())
        })
    }

    fn passes_in_name(&self, name: &[u8], code_points: &mut CodePointBuf) -> bool {
        self.terms.iter().any(|term| {
            !term.negated
                && matches!(&term.check,
                Check::Text(Target::Path, matcher @ Matcher::Ordered { term_match, .. })
                if *term_match != TermMatch::NameStart && matcher.matches(name, code_points))
        })
    }

    /// Literals one of which every name that passes this clause contains,
    /// at most [`MAX_PREFILTER_LITERALS`], when each of its terms is a
    /// positive name term or name wildcard, which gives one, an `ext:` term,
    /// which gives `.ext` for each value, or a name `regex:`, which gives
    /// what its matches start with or hold ([`regex_literals`]). A literal that
    /// holds another is left out, because every name that contains it
    /// contains the other, and the literals that remain then count
    /// anywhere.
    ///
    /// When the query matches case, each literal must be ASCII and counts
    /// anywhere in its lowercase: a raw name that holds an ASCII text holds
    /// its lowercase in the folded name, but folding drops the accent after
    /// a letter, which can join two words.
    fn name_literals(&self, match_case: bool) -> Option<Vec<Literal>> {
        let mut literals = Vec::new();
        for term in &self.terms {
            if term.negated {
                return None;
            }
            match &term.check {
                Check::Text(Target::Name, Matcher::Regex { regex, need }) => {
                    let found = regex_literals(regex, need.as_ref())?;
                    literals.extend(found.into_iter().map(Literal::anywhere));
                }
                Check::Text(Target::Name, matcher) => literals.push(matcher.name_literal()?),
                // An empty value stands for names with no extension, which
                // hold no literal.
                Check::Extension(exts)
                    if !exts.is_empty() && exts.iter().all(|e| !e.is_empty()) =>
                {
                    literals.extend(
                        exts.iter()
                            .map(|ext| Literal::anywhere([b".", ext.as_slice()].concat())),
                    );
                }
                _ => return None,
            }
        }
        if match_case {
            for literal in &mut literals {
                if !literal.text.is_ascii() {
                    return None;
                }
                literal.text.make_ascii_lowercase();
                literal.term_match = TermMatch::Anywhere;
            }
        }
        let texts = fewest_literals(literals.iter().map(|l| l.text.clone()).collect())?;
        Some(if texts.len() == literals.len() {
            literals
        } else {
            texts.into_iter().map(Literal::anywhere).collect()
        })
    }

    /// What the clause reads, then the cost of its dearest term: the order
    /// the scan tests clauses in.
    fn cost(&self) -> (Reads, u8) {
        let reads = self.terms.iter().map(|term| {
            if term.check.reads_path() {
                Reads::Path
            } else if matches!(term.check, Check::Component(_)) {
                Reads::Components
            } else {
                Reads::Entry
            }
        });
        let cost = self.terms.iter().map(|term| term.check.cost()).max();
        (reads.max().unwrap_or(Reads::Entry), cost.unwrap_or(0))
    }

    /// Whether every term tests the name alone, so every entry that bears
    /// one name passes the clause or fails it alike.
    fn tests_only_name(&self) -> bool {
        self.terms
            .iter()
            .all(|term| matches!(term.check, Check::Text(Target::Name, _)))
    }

    /// Whether every term is a positive `ext:`, so the clause passes no
    /// folder, and passes a file exactly when its name passes
    /// [`Self::passes_as_file`].
    fn tests_only_extension(&self) -> bool {
        self.terms
            .iter()
            .all(|term| !term.negated && matches!(term.check, Check::Extension(_)))
    }

    /// [`Self::passes`] for a file named `name` as stored, of a clause that
    /// [`Self::tests_only_extension`].
    fn passes_as_file(&self, name: &[u8], folded: &mut Vec<u8>) -> bool {
        self.terms.iter().any(|term| match &term.check {
            Check::Extension(exts) => {
                extension(name, false).is_some_and(|ext| is_one_of(exts, ext, folded))
            }
            _ => unreachable!("a clause that tests only the extension holds only ext: terms"),
        })
    }

    /// Whether every folded name that holds one of `literals` where it
    /// counts passes the clause: each literal is exactly what one of its
    /// positive name terms tests ([`Matcher::exact_literal`]). A literal
    /// with a NUL proves nothing, because in the folded names it can match
    /// across the NUL between two.
    fn is_proven_by(&self, literals: &[Literal]) -> bool {
        !literals.is_empty()
            && literals.iter().all(|literal| {
                !literal.text.contains(&0)
                    && self.terms.iter().any(|term| {
                        !term.negated
                            && matches!(&term.check,
                        Check::Text(Target::Name, matcher)
                        if matcher.exact_literal() == Some((literal.text.as_slice(), literal.term_match)))
                    })
            })
    }

    /// [`Self::passes`] for a clause that [`Self::tests_only_name`], given
    /// the name in the form the query compares.
    fn passes_name(&self, name: &[u8], code_points: &mut CodePointBuf) -> bool {
        self.terms.iter().any(|term| match &term.check {
            Check::Text(Target::Name, matcher) => {
                matcher.matches(name, code_points) != term.negated
            }
            _ => unreachable!("a clause that tests only the name holds only name terms"),
        })
    }

    fn passes(
        &self,
        subject: &Subject,
        target: Option<(usize, usize)>,
        scratch: &mut Scratch,
    ) -> bool {
        self.terms.iter().any(|term| {
            let real = term.check.test(subject, scratch);
            let pass = match (&term.through, target) {
                (Some(through), Some((target, len))) => {
                    let rest = &subject.path.expect("path clauses have a path")[len..];
                    Some(real == Some(true) || term.passes_through(through, target, rest, scratch))
                }
                _ => real,
            };
            pass.is_some_and(|pass| pass != term.negated)
        })
    }
}

impl CompiledTerm {
    /// Whether a path that reaches the entry through a link passes, where
    /// `rest` is the end of its full path below the link's `target`.
    fn passes_through(
        &self,
        through: &Through,
        target: usize,
        rest: &[u8],
        scratch: &mut Scratch,
    ) -> bool {
        let (matcher, folded) =
            (self.check.link_matcher()).expect("only a link matcher is compiled for the links");
        let rest = if folded {
            scratch.cased_path.clear();
            crate::fold::fold_accents_into(rest, &mut scratch.cased_path);
            scratch.cased_path.as_slice()
        } else {
            rest
        };
        through.passes(target, matcher, rest, &mut scratch.code_points)
    }
}

/// What the full path of a folder decides of the path clauses for each
/// entry in the folder, when every term of them is a path literal with a
/// separator matched anywhere ([`Self::decides`]): one bit for each term, in
/// the clauses' order.
///
/// The part of such a literal after its last separator holds none. So the
/// full path of an entry, which is its folder's path, a separator and a name
/// without one, holds the literal exactly when the folder's path holds it,
/// or ends with the part before the last separator while the name starts
/// with the part after it: an occurrence that does not lie in the folder's
/// path has its last separator just before the name.
#[derive(Clone, Copy)]
struct PathFacts {
    /// The terms whose literal the folder's path holds.
    within: u64,
    /// The terms whose literal before its last separator the folder's path
    /// ends with.
    at_end: u64,
}

impl PathFacts {
    /// Whether facts decide every one of `clauses`.
    fn decides(clauses: &[CompiledClause]) -> bool {
        let mut terms = clauses.iter().flat_map(|clause| &clause.terms);
        terms.clone().count() <= u64::BITS as usize
            && terms.all(|term| Self::literal(term).is_some())
    }

    /// The finder of a term that facts decide, and where its last separator
    /// is; `None` for every other term.
    fn literal(term: &CompiledTerm) -> Option<(&memmem::Finder<'static>, usize)> {
        let Check::Text(Target::Path, Matcher::Contains(finder)) = &term.check else {
            return None;
        };
        Some((finder, memchr::memrchr(b'\\', finder.needle())?))
    }

    /// The facts of the folder whose full path is `path`, for `clauses`,
    /// which facts decide.
    fn of_folder(clauses: &[CompiledClause], path: &[u8]) -> Self {
        let mut facts = Self {
            within: 0,
            at_end: 0,
        };
        let terms = clauses.iter().flat_map(|clause| &clause.terms);
        for (bit, term) in terms.enumerate() {
            let (finder, separator) = Self::literal(term).expect("facts decide every term");
            if finder.find(path).is_some() {
                facts.within |= 1 << bit;
            }
            // The path of a root mounted nowhere is empty, and its entries'
            // paths start with their names, after no separator.
            if !path.is_empty() && path.ends_with(&finder.needle()[..separator]) {
                facts.at_end |= 1 << bit;
            }
        }
        facts
    }

    /// Whether the entry named `name`, which holds no separator, in the
    /// folder passes every one of `clauses`.
    #[inline]
    fn passes(self, clauses: &[CompiledClause], name: &[u8]) -> bool {
        let mut next = 0;
        clauses.iter().all(|clause| {
            let first = next;
            next += clause.terms.len();
            clause.terms.iter().zip(first..).any(|(term, bit)| {
                let found = self.within & (1 << bit) != 0
                    || self.at_end & (1 << bit) != 0 && {
                        let (finder, separator) =
                            Self::literal(term).expect("facts decide every term");
                        name.starts_with(&finder.needle()[separator + 1..])
                    };
                found != term.negated
            })
        })
    }
}

/// What the checks read of one entry.
struct Subject<'a> {
    index: &'a VolumeIndex,
    idx: EntryIdx,
    /// The form of the name the query compares: folded unless it matches
    /// case.
    form: NameForm,
    /// The entry's [`ComponentBits`]; set before the component clauses run.
    components: Option<u64>,
    /// The full path in the same form as `name`; set before the path
    /// clauses run.
    path: Option<&'a [u8]>,
    path_length: Option<usize>,
    /// [`VolumeIndex::folder_sizes_at_least`]: a folder's size is only a
    /// lower bound.
    folder_sizes_at_least: bool,
    /// What the request sees, which decides whether a folder has a size.
    seen_by: &'a SeenBy,
}

impl<'a> Subject<'a> {
    /// The entry, whose columns a check loads only when it reads them.
    fn entry(&self) -> EntryView<'a> {
        self.index.entry(self.idx)
    }

    /// The name as the query compares it, loaded only by a test that reads
    /// it, so an entry whose clauses the name scan decided loads none.
    fn name(&self) -> &'a [u8] {
        self.form.name_of(self.index, self.idx)
    }

    /// The entry's writes as the request may read them.
    fn writes(&self) -> Option<Values> {
        self.index
            .writes()
            .of_entry(self.index, self.idx, self.seen_by)
    }
}

/// Buffers the checks reuse from one entry to the next, and what they read
/// once per scan.
#[derive(Default)]
struct Scratch {
    code_points: CodePointBuf,
    extension: Vec<u8>,
    folded_path: Vec<u8>,
    /// Allocated at the first [`Check::Repeats`], so other scans pay nothing.
    repeats: Option<RepeatTest>,
    /// The answers of the scan's [`Check::Related`] tests; empty, with no
    /// allocation, for a scan without one.
    related: Memo,
    /// The name folded for case only, for [`Check::Diacritics`].
    accented: Vec<u8>,
    /// The full path, or the end of it below a link's target, folded for
    /// [`Check::Folded`].
    cased_path: Vec<u8>,
    /// How far the volume's writes may be low, which [`Scan::new`] reads.
    writes_low: Low,
}

/// Whether `test` reads the name or the full path that the scan hands it,
/// in the form the scan reads them, rather than names it loads itself.
fn reads_scan_form(test: &Test) -> bool {
    matches!(
        test,
        Test::Name(_)
            | Test::Path(_)
            | Test::NameWildcard(_)
            | Test::PathWildcard(_)
            | Test::NameWholeWord(_)
            | Test::PathWholeWord(_)
            | Test::NameWordStart(_)
            | Test::PathWordStart(_)
            | Test::NameStart(_)
            | Test::PathStart(_)
            | Test::NameRegex(_)
            | Test::PathRegex(_)
            | Test::Ordered { .. }
            | Test::Parent(_)
    )
}

/// Compiles a term's `test` for a scan that reads names and full paths as
/// stored when `form_case` is set, and folded otherwise. The test's own
/// `case:` or `nocase:` ([`Test::Cased`]) decides whether it matches case,
/// or else `match_case`, the query's. [`CompiledQuery::new`] reads them as
/// stored whenever a test that reads them matches case, so a test that
/// ignores case where the scan reads them as stored reads them folded
/// ([`Check::Folded`]).
fn compile(test: &Test, match_case: bool, form_case: bool) -> Result<Check, QueryError> {
    let (case, test) = test.cased(match_case);
    // `--leave-out` folds the full path itself when it arrives as stored.
    if matches!(test, Test::Folders(_)) {
        return Check::new(test, form_case);
    }
    if case == form_case || !reads_scan_form(test) {
        return Check::new(test, case);
    }
    debug_assert!(
        form_case,
        "a test that matches case makes the scan read names as stored"
    );
    let check = Check::new(test, false)?;
    let path = check.reads_path();
    Ok(Check::Folded {
        check: Box::new(check),
        path,
    })
}

impl Check {
    /// Compiles `test`, its text folded unless `match_case`, or refuses a
    /// malformed or oversized regular expression.
    pub(super) fn new(test: &Test, match_case: bool) -> Result<Self, QueryError> {
        let text = |s: &str| {
            if match_case {
                s.as_bytes().to_vec()
            } else {
                fold_accents(s.as_bytes())
            }
        };
        let finder = |s: &str| memmem::Finder::new(&text(s)).into_owned();
        // A term that starts with a character that is not a letter or digit,
        // such as `.dll`, starts its own word, so it matches wherever it is.
        let word_start = |s: &str| {
            if is_word(s.chars().next().map(u32::from)) {
                Matcher::WordStart(finder(s))
            } else {
                Matcher::Contains(finder(s))
            }
        };
        let wildcard = |s: &str| Wildcard::compile(&text(s));
        // The test of another entry's name or a part of one, as `child:`
        // reads it: the whole of it as a pattern, or a text it contains.
        let name_matcher = |s: &str| {
            if s.contains(['*', '?']) {
                Matcher::Wildcard(wildcard(s))
            } else {
                Matcher::Contains(finder(s))
            }
        };
        let form = if match_case {
            NameForm::Raw
        } else {
            NameForm::Folded
        };
        let regex = |pattern: &str| {
            let pattern = if match_case {
                std::borrow::Cow::Borrowed(pattern)
            } else {
                std::borrow::Cow::Owned(folded_pattern(pattern))
            };
            let regex = RegexBuilder::new(&pattern)
                .case_insensitive(!match_case)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_CACHE_LIMIT)
                .build()
                .map_err(|e| QueryError::Malformed(Malformed::Regex(e.to_string())))?;
            let need = Need::of(&regex, match_case);
            Ok::<_, QueryError>(Matcher::Regex { regex, need })
        };
        Ok(match test {
            Test::Name(s) => Check::Text(Target::Name, Matcher::Contains(finder(s))),
            Test::Path(s) => Check::Text(Target::Path, Matcher::Contains(finder(s))),
            Test::NameWholeWord(s) => Check::Text(Target::Name, Matcher::WholeWord(finder(s))),
            Test::PathWholeWord(s) => Check::Text(Target::Path, Matcher::WholeWord(finder(s))),
            Test::NameWordStart(s) => Check::Text(Target::Name, word_start(s)),
            Test::PathWordStart(s) => Check::Text(Target::Path, word_start(s)),
            Test::NameStart(s) => Check::Text(Target::Name, Matcher::Start(text(s))),
            Test::PathStart(s) => Check::Text(Target::Path, Matcher::Start(text(s))),
            Test::NameWildcard(s) => Check::Text(Target::Name, Matcher::Wildcard(wildcard(s))),
            Test::PathWildcard(s) => Check::Text(Target::Path, Matcher::Wildcard(wildcard(s))),
            Test::NameRegex(s) => Check::Text(Target::Name, regex(s)?),
            Test::PathRegex(s) => Check::Text(Target::Path, regex(s)?),
            Test::Ordered {
                terms,
                term_match,
                match_path,
            } => Check::Text(
                if *match_path {
                    Target::Path
                } else {
                    Target::Name
                },
                Matcher::Ordered {
                    terms: (terms.iter().enumerate())
                        .map(|(at, term)| {
                            let finder = finder(term);
                            let starts_word =
                                is_word(crate::wtf8::CodePoints::new(finder.needle()).next());
                            let term_match = match term_match {
                                TermMatch::NameStart if at == 0 => TermMatch::NameStart,
                                TermMatch::WordStart | TermMatch::NameStart if starts_word => {
                                    TermMatch::WordStart
                                }
                                TermMatch::WordStart | TermMatch::NameStart => TermMatch::Anywhere,
                                other => *other,
                            };
                            OrderedTerm { finder, term_match }
                        })
                        .collect(),
                    term_match: *term_match,
                },
            ),
            Test::Extension(exts) => Check::Extension(
                exts.iter()
                    .map(|ext| fold_accents(ext.as_bytes()))
                    .collect(),
            ),
            Test::Parent(s) => Check::Parent(text(s.trim_end_matches(['\\', '/']))),
            // Of two choices of one folder, the later wins, as the later of
            // two options does.
            Test::Folders(folders) => Check::Folders {
                folders: folders
                    .iter()
                    .map(|folder| {
                        // Full paths hold `\`; only the command line turns
                        // `/` into it, and a request can come from any client.
                        let path = folder.path.replace('/', "\\");
                        let path = path.trim_end_matches('\\');
                        (fold_accents(path.as_bytes()), folder.left_out)
                    })
                    .collect(),
                fold_path: match_case,
            },
            Test::Size(range) => Check::Size(*range),
            Test::Unknown(field) => Check::Unknown(*field),
            Test::Length { target, range } => Check::Length {
                target: *target,
                range: *range,
            },
            Test::Child(s) => Check::Child {
                matcher: name_matcher(s),
                form,
            },
            Test::Related {
                relation,
                kind,
                text,
            } => Check::related(RelatedTest::Named {
                relation: *relation,
                kind: *kind,
                name: RelatedName {
                    matcher: name_matcher(text),
                    form,
                },
            }),
            Test::AncestorName(text) => Check::related(RelatedTest::AncestorName(RelatedName {
                matcher: name_matcher(text),
                form,
            })),
            Test::SiblingCount { kind, range } => Check::related(RelatedTest::SiblingCount {
                kind: *kind,
                range: *range,
            }),
            Test::DescendantCount { kind, range } => Check::DescendantCount {
                kind: *kind,
                range: *range,
            },
            Test::Stem(s) => Check::Stem {
                matcher: name_matcher(s),
                form,
            },
            Test::Diacritics(s) => {
                let text = if match_case {
                    s.as_bytes().to_vec()
                } else {
                    crate::fold::fold(s.as_bytes())
                };
                Check::Diacritics {
                    matcher: if s.contains(['*', '?']) {
                        Matcher::Wildcard(Wildcard::compile(&text))
                    } else {
                        Matcher::Contains(memmem::Finder::new(&text).into_owned())
                    },
                    fold: !match_case,
                }
            }
            Test::ChildSize { kind, range } => Check::ChildSize {
                kind: *kind,
                range: *range,
            },
            Test::ChildDateModified { kind, range } => Check::ChildDate {
                kind: *kind,
                range: *range,
            },
            Test::TotalChildSize(range) => Check::TotalChildSize(*range),
            Test::Cased { .. } => {
                let (match_case, test) = test.cased(match_case);
                Check::new(test, match_case)?
            }
            Test::Depth(range) => Check::Depth(*range),
            Test::ChildCount { kind, range } => Check::ChildCount {
                kind: *kind,
                range: *range,
            },
            Test::Repeats { range } => Check::Repeats {
                range: *range,
                least: u32::try_from(range.min.max(2)).unwrap_or(u32::MAX),
            },
            Test::Writes { range } => Check::Writes(*range),
            Test::Written { range } => Check::Written(*range),
            Test::DateModified(range) => Check::DateModified(*range),
            Test::DateCreated(range) => Check::DateCreated(*range),
            Test::DateChanged(range) => Check::DateChanged(DateRange {
                min: range.min.saturating_sub(ChangeTime::TICKS - 1),
                max: range.max,
            }),
            Test::Kind(kind) => Check::Kind(*kind),
            Test::Attributes(attributes) => {
                let (packed, folder) = attributes.pack();
                Check::Attributes { packed, folder }
            }
        })
    }

    /// A [`Check::Related`] of `relation`, in slot 0 until
    /// [`CompiledQuery::new`] numbers the query's related checks.
    fn related(relation: RelatedTest) -> Self {
        Check::Related(Box::new(Related { relation, slot: 0 }))
    }

    /// Relative cost of testing one entry, cheapest first: the allocation-free
    /// checks reject most entries before the extension check folds anything.
    fn cost(&self) -> u8 {
        match self {
            Check::Kind(_) | Check::Attributes { .. } => 0,
            Check::Size(_)
            | Check::DateModified(_)
            | Check::DateCreated(_)
            | Check::DateChanged(_)
            | Check::Unknown(_)
            | Check::DescendantCount { .. } => 1,
            Check::Length { .. } | Check::Depth(_) | Check::Repeats { .. } | Check::Stem { .. } => {
                3
            }
            Check::Diacritics { .. } => 4,
            Check::Child { .. }
            | Check::ChildCount { .. }
            | Check::Writes(_)
            | Check::Written(_)
            | Check::ChildSize { .. }
            | Check::ChildDate { .. }
            | Check::TotalChildSize(_) => 6,
            // A folder's first answer walks what it holds or what is above
            // it.
            Check::Related(_) => 7,
            Check::Parent(_) | Check::Folders { .. } => 2,
            Check::Text(_, matcher) => match matcher {
                Matcher::Contains(_)
                | Matcher::WholeWord(_)
                | Matcher::WordStart(_)
                | Matcher::Start(_) => 2,
                Matcher::Wildcard(_) => 3,
                Matcher::Regex { .. } => 5,
                Matcher::Ordered { .. } => 4,
            },
            Check::Extension(_) => 4,
            Check::Component(_) => 0,
            // Folding the full path costs about what the check does.
            Check::Folded { check, path } => check.cost() + u8::from(*path) * 2,
        }
    }

    /// The matcher of a path text test that also tests the paths through
    /// folder links ([`Matcher::reads_links`]), and whether it reads the
    /// path folded ([`Check::Folded`]) rather than as the scan reads it.
    fn link_matcher(&self) -> Option<(&Matcher, bool)> {
        let (check, folded) = match self {
            Check::Folded { check, .. } => (check.as_ref(), true),
            check => (check, false),
        };
        match check {
            Check::Text(Target::Path, matcher) if matcher.reads_links() => Some((matcher, folded)),
            _ => None,
        }
    }

    /// Whether the check reads the full path, so it runs once the scan has
    /// built it.
    fn reads_path(&self) -> bool {
        matches!(
            self,
            Check::Text(Target::Path, _)
                | Check::Parent(_)
                | Check::Folders { .. }
                | Check::Length {
                    target: LengthTarget::FullPath,
                    ..
                }
                | Check::Folded { path: true, .. }
        )
    }

    /// Whether `subject` passes, or `None` when the value the check reads is
    /// unknown, which fails the term whether or not it is negated.
    fn test(&self, subject: &Subject, scratch: &mut Scratch) -> Option<bool> {
        let path = || {
            subject
                .path
                .expect("path clauses run after the path is set")
        };
        let entry = subject.entry();
        Some(match self {
            Check::Kind(Kind::File) => !entry.is_dir(),
            Check::Kind(Kind::Folder) => entry.is_dir(),
            Check::Attributes { packed, folder } => {
                entry.packed_attributes().contains(*packed) && (entry.is_dir() || !*folder)
            }
            // A folder's size is the sum of its files, and unknown until the
            // size and date pass ends.
            Check::Size(range) if entry.is_dir() && subject.folder_sizes_at_least => {
                return holds_between(*range, entry.size()?, u64::MAX);
            }
            Check::Size(range) => range.contains(entry.size()?),
            Check::DateModified(range) => range.contains(entry.mtime()?),
            Check::DateCreated(range) => range.contains(entry.created()?),
            Check::DateChanged(range) => range.contains(entry.change_time()?),
            Check::Unknown(field) => match field {
                Metadata::Size => {
                    entry.size().is_none() || entry.is_dir() && subject.folder_sizes_at_least
                }
                Metadata::DateModified => entry.mtime().is_none(),
                Metadata::DateCreated => entry.created().is_none(),
                Metadata::DateChanged => entry.change_time().is_none(),
            },
            Check::Extension(exts) => extension(entry.name(), entry.is_dir())
                .is_some_and(|ext| is_one_of(exts, ext, &mut scratch.extension)),
            Check::Parent(folder) => {
                // The path ends with the name in the same form, after the
                // folder's path and, unless that is empty, a separator.
                let parent = path()
                    .strip_suffix(subject.name())
                    .expect("a full path ends with its name");
                parent.strip_suffix(b"\\").unwrap_or(parent) == folder.as_slice()
            }
            Check::Text(target, matcher) => {
                let text = match target {
                    Target::Name => subject.name(),
                    Target::Path => path(),
                };
                matcher.matches(text, &mut scratch.code_points)
            }
            Check::Component(bit) => {
                let bits = subject
                    .components
                    .expect("component clauses run after the bits are set");
                bits & (1 << bit) != 0
            }
            Check::Length { .. }
            | Check::Child { .. }
            | Check::Depth(_)
            | Check::Repeats { .. }
            | Check::Writes(_)
            | Check::Written(_)
            | Check::ChildCount { .. }
            | Check::Folders { .. }
            | Check::Related(_)
            | Check::DescendantCount { .. }
            | Check::Stem { .. }
            | Check::Diacritics { .. }
            | Check::ChildSize { .. }
            | Check::ChildDate { .. }
            | Check::TotalChildSize(_)
            | Check::Folded { .. } => return self.test_rare(subject, scratch),
        })
    }

    /// [`Self::test`] for the checks few searches hold, out of line, so the
    /// checks of every search stay small enough to inline where they run.
    #[inline(never)]
    fn test_rare(&self, subject: &Subject, scratch: &mut Scratch) -> Option<bool> {
        let entry = subject.entry();
        Some(match self {
            Check::Length { target, range } => range.contains(match target {
                LengthTarget::Name => crate::wtf8::utf16_len(entry.name()),
                LengthTarget::FullPath => subject
                    .path_length
                    .expect("the scan counts path lengths for a length test"),
            } as u64),
            Check::Child { matcher, form } => {
                entry.is_dir()
                    && subject.index.children(subject.idx).any(|child| {
                        subject.index.is_seen(child, subject.seen_by)
                            && matcher.matches(
                                form.name_of(subject.index, child),
                                &mut scratch.code_points,
                            )
                    })
            }
            Check::Depth(range) => range.contains(subject.index.depth(subject.idx)?.into()),
            Check::Repeats { range, least } => {
                let test = scratch.repeats.get_or_insert_with(RepeatTest::allocate);
                entry.is_dir()
                    && range.contains(test.most_copies(subject.index, subject.idx, *least).into())
            }
            Check::Writes(range) => {
                let values = subject.writes()?;
                let most = scratch.writes_low.most_writes(&values);
                return holds_between(*range, values.writes.into(), most);
            }
            Check::Written(range) => {
                let values = subject.writes()?;
                let most = scratch.writes_low.most_written(&values);
                return holds_between(*range, values.written, most);
            }
            Check::ChildCount { kind, range } => {
                if !entry.is_dir() {
                    return Some(false);
                }
                if !subject.index.sees_into(subject.idx, subject.seen_by) {
                    return None;
                }
                let children = subject
                    .index
                    .children(subject.idx)
                    .filter(|&child| is_kind(subject.index, child, *kind))
                    .count();
                range.contains(children as u64)
            }
            Check::Related(related) => {
                return scratch
                    .related
                    .test(related, subject.index, subject.idx, subject.seen_by);
            }
            Check::DescendantCount { kind, range } => {
                if !entry.is_dir() {
                    return Some(false);
                }
                let counts = subject.index.contents(subject.idx)?.counts;
                range.contains(match kind {
                    None => u64::from(counts.files) + u64::from(counts.folders),
                    Some(Kind::File) => counts.files.into(),
                    Some(Kind::Folder) => counts.folders.into(),
                })
            }
            Check::Stem { matcher, form } => {
                let name = form.name_of(subject.index, subject.idx);
                let stem = match extension(name, entry.is_dir()) {
                    Some(extension) => &name[..name.len() - extension.len() - 1],
                    None => name,
                };
                matcher.matches(stem, &mut scratch.code_points)
            }
            Check::Diacritics { matcher, fold } => {
                let name = if *fold {
                    scratch.accented.clear();
                    crate::fold::fold_into(entry.name(), &mut scratch.accented);
                    scratch.accented.as_slice()
                } else {
                    entry.name()
                };
                matcher.matches(name, &mut scratch.code_points)
            }
            Check::ChildSize { kind, range } => {
                return any_child(subject, *kind, |child| {
                    let size = child.size()?;
                    if child.is_dir() && subject.folder_sizes_at_least {
                        holds_between(*range, size, u64::MAX)
                    } else {
                        Some(range.contains(size))
                    }
                });
            }
            Check::ChildDate { kind, range } => {
                return any_child(subject, *kind, |child| Some(range.contains(child.mtime()?)));
            }
            Check::TotalChildSize(range) => {
                if !entry.is_dir() {
                    return Some(false);
                }
                let index = subject.index;
                if !index.sees_into(subject.idx, subject.seen_by) {
                    return None;
                }
                // A file of unknown size makes the sum a lower bound.
                let (mut sum, mut known) = (0u64, true);
                for child in index.children(subject.idx) {
                    if index.entry(child).is_dir() {
                        continue;
                    }
                    match index.entry(child).size() {
                        Some(size) => sum = sum.saturating_add(size),
                        None => known = false,
                    }
                }
                return if known {
                    Some(range.contains(sum))
                } else {
                    holds_between(*range, sum, u64::MAX)
                };
            }
            Check::Folded { check, path } => {
                let mut folded = std::mem::take(&mut scratch.cased_path);
                folded.clear();
                if *path {
                    let raw = subject
                        .path
                        .expect("path clauses run after the path is set");
                    crate::fold::fold_accents_into(raw, &mut folded);
                }
                let passes = check.test(
                    &Subject {
                        index: subject.index,
                        idx: subject.idx,
                        form: NameForm::Folded,
                        components: subject.components,
                        path: path.then_some(folded.as_slice()),
                        path_length: subject.path_length,
                        folder_sizes_at_least: subject.folder_sizes_at_least,
                        seen_by: subject.seen_by,
                    },
                    scratch,
                );
                scratch.cased_path = folded;
                return passes;
            }
            Check::Folders { folders, fold_path } => {
                let mut path = subject
                    .path
                    .expect("path clauses run after the path is set");
                if *fold_path {
                    scratch.folded_path.clear();
                    crate::fold::fold_accents_into(path, &mut scratch.folded_path);
                    path = scratch.folded_path.as_slice();
                }
                // The entry's own path, then each folder above it, nearest
                // first; the root's is the mount prefix without its
                // separator, as `C:` is.
                let above = memchr::memrchr_iter(b'\\', path).map(|end| &path[..end]);
                std::iter::once(path)
                    .chain(above)
                    .find_map(|folder| folders.get(folder))
                    .is_none_or(|left_out| !left_out)
            }
            _ => unreachable!("Self::test tests every other check"),
        })
    }
}

/// Whether `entry` is of `kind`; every entry is of no kind.
pub(super) fn is_kind(index: &VolumeIndex, entry: EntryIdx, kind: Option<Kind>) -> bool {
    match kind {
        None => true,
        Some(Kind::File) => !index.entry(entry).is_dir(),
        Some(Kind::Folder) => index.entry(entry).is_dir(),
    }
}

/// Whether the folder `subject` holds an entry of `kind`, or of every kind,
/// that `passes`; unknown when none passes and the value of one is unknown,
/// so an unread value never decides the answer, and for a folder the request
/// may not list.
fn any_child(
    subject: &Subject,
    kind: Option<Kind>,
    passes: impl Fn(EntryView) -> Option<bool>,
) -> Option<bool> {
    if !subject.entry().is_dir() {
        return Some(false);
    }
    let index = subject.index;
    if !index.sees_into(subject.idx, subject.seen_by) {
        return None;
    }
    let mut unknown = false;
    for child in index.children(subject.idx) {
        if !is_kind(index, child, kind) {
            continue;
        }
        match passes(index.entry(child)) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(false)
}

/// Whether `ext`, an extension as stored, is one of the extensions `exts`,
/// which are folded. `folded` is a buffer for a fold of `ext`.
fn is_one_of(exts: &[Vec<u8>], ext: &[u8], folded: &mut Vec<u8>) -> bool {
    // An ASCII extension folds to its lowercase, and a folded value is
    // lowercase already.
    if ext.is_ascii() {
        return exts.iter().any(|e| e.eq_ignore_ascii_case(ext));
    }
    folded.clear();
    crate::fold::fold_accents_into(ext, folded);
    exts.contains(folded)
}

/// Whether `range` holds a value known to lie from `least` to `most`, such
/// as a folder's size after a size pass that stopped, which is at least its
/// sum, or a value of the writes table that may be low ([`Low`]):
/// `Some(true)` when it holds every such value, `Some(false)` when it holds
/// none, and unknown otherwise. So a value that could lie out of the range
/// never matches, negated or not, because a wrong row is worse than a
/// missing one.
fn holds_between(range: SizeRange, least: u64, most: u64) -> Option<bool> {
    // An empty range holds no value, whatever the value may be.
    if range.min > range.max {
        Some(false)
    } else if range.min <= least && most <= range.max {
        Some(true)
    } else if range.max < least || most < range.min {
        Some(false)
    } else {
        None
    }
}

/// Literals one of which every match of `regex`, whose [`Need`] is `need`,
/// holds: what its matches start with ([`prefix_literals`]) or the pieces
/// its need gives ([`Need::needles`]), whichever are fewer and then longer.
/// `regex:\d+_report` gives `_report`, which no match starts with, and
/// `regex:\.(jpg|png)$` gives `.jpg` and `.png`, longer than its pieces
/// `jpg` and `png`. `None` when neither gives a set without an empty one.
fn regex_literals(regex: &Regex, need: Option<&Need>) -> Option<Vec<Vec<u8>>> {
    [need.and_then(Need::needles), prefix_literals(regex)]
        .into_iter()
        .flatten()
        .filter(|literals| !literals.is_empty() && literals.iter().all(|l| !l.is_empty()))
        .min_by_key(|literals| {
            let shortest = literals.iter().map(Vec::len).min();
            (literals.len(), std::cmp::Reverse(shortest))
        })
}

/// The literals one of which every match of `regex` starts with, folded as
/// names are, from [`regex_syntax`]'s prefix extractor; `None` when it finds
/// no finite set, such as for `.*x`. The pattern is read case-insensitively,
/// and each case's spelling folds to the one the folded name holds. A
/// literal the extractor cut inside a character keeps only its whole
/// characters, so its folded form is still a prefix of the match.
fn prefix_literals(regex: &Regex) -> Option<Vec<Vec<u8>>> {
    use regex_syntax::hir::literal::{ExtractKind, Extractor};
    let hir = regex_syntax::ParserBuilder::new()
        .case_insensitive(true)
        .build()
        .parse(regex.as_str())
        .ok()?;
    let prefixes = Extractor::new().kind(ExtractKind::Prefix).extract(&hir);
    let mut literals = Vec::new();
    for literal in prefixes.literals()? {
        let bytes = literal.as_bytes();
        let whole = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).expect("valid up to here"),
        };
        literals.push(fold_accents(whole.as_bytes()));
    }
    literals.sort_unstable();
    literals.dedup();
    Some(literals)
}

/// `pattern` as a case-insensitive regular expression tests the folded text:
/// each run of non-ASCII characters folded as [`fold_accents`] folds names,
/// and escaped, so `regex:café` finds `Café` and `Cafe` as `café` does. The
/// ASCII keeps its meaning, because the pattern's syntax is ASCII and the
/// case-insensitive flag answers the case of its letters. A diacritical
/// mark after other text is dropped, as folding a name drops it.
fn folded_pattern(pattern: &str) -> String {
    fn push_run(run: &mut String, out: &mut String) {
        let text = if out.is_empty() {
            run.as_str()
        } else {
            run.trim_start_matches(crate::fold::is_diacritic)
        };
        let folded = fold_accents(text.as_bytes());
        out.push_str(&regex::escape(&String::from_utf8_lossy(&folded)));
        run.clear();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut run = String::new();
    for c in pattern.chars() {
        if c.is_ascii() {
            if !run.is_empty() {
                push_run(&mut run, &mut out);
            }
            out.push(c);
        } else {
            run.push(c);
        }
    }
    if !run.is_empty() {
        push_run(&mut run, &mut out);
    }
    out
}

impl Matcher {
    /// The literal every name this matcher passes holds, as a name term.
    fn name_literal(&self) -> Option<Literal> {
        if let Some((text, term_match)) = self.exact_literal() {
            return Some(Literal {
                text: text.to_vec(),
                term_match,
            });
        }
        match self {
            Matcher::Wildcard(wildcard) => Some(Literal::anywhere(wildcard.longest_literal()?)),
            // The longest term counts where it does in the name.
            Matcher::Ordered { terms, .. } => {
                let longest = terms.iter().max_by_key(|term| term.finder.needle().len())?;
                Some(Literal {
                    text: longest.finder.needle().to_vec(),
                    term_match: longest.term_match,
                })
            }
            _ => None,
        }
    }

    /// The text this matcher tests and where in the text it counts, when a
    /// text passes exactly if it holds that text there; `None` for a
    /// wildcard, a regular expression and ordered terms.
    fn exact_literal(&self) -> Option<(&[u8], TermMatch)> {
        match self {
            Matcher::Contains(finder) => Some((finder.needle(), TermMatch::Anywhere)),
            Matcher::WholeWord(finder) => Some((finder.needle(), TermMatch::WholeWords)),
            Matcher::WordStart(finder) => Some((finder.needle(), TermMatch::WordStart)),
            Matcher::Start(start) => Some((start.as_slice(), TermMatch::NameStart)),
            Matcher::Wildcard(_) | Matcher::Regex { .. } | Matcher::Ordered { .. } => None,
        }
    }

    pub(super) fn matches(&self, text: &[u8], code_points: &mut CodePointBuf) -> bool {
        match self {
            Matcher::Contains(finder) => finder.find(text).is_some(),
            Matcher::WholeWord(finder) => contains_whole_word(finder, text),
            Matcher::WordStart(finder) => contains_at_word_start(finder, text),
            Matcher::Start(start) => text.starts_with(start),
            Matcher::Wildcard(wildcard) => wildcard.matches_into(text, code_points),
            Matcher::Regex { regex, need } => {
                need.as_ref().is_none_or(|need| need.holds(text)) && regex.is_match(text)
            }
            Matcher::Ordered { terms, .. } => ordered_parts(terms, text, |_| {}),
        }
    }

    /// The needle of a matcher that one component of a full path decides:
    /// a text without a separator, matched anywhere, as a whole word or at
    /// a word start. Such a text cannot span a `\`, and a `\`, like the edge
    /// of a text, is no letter or digit, so the full path matches it exactly
    /// when one of its components does. `None` for every other matcher: a
    /// start or a wildcard matches where the whole path starts or ends, and
    /// a regular expression can span a separator.
    fn component_needle(&self) -> Option<&[u8]> {
        match self {
            Matcher::Contains(finder) | Matcher::WholeWord(finder) | Matcher::WordStart(finder) => {
                Some(finder.needle()).filter(|needle| !needle.contains(&b'\\'))
            }
            Matcher::Start(_)
            | Matcher::Wildcard(_)
            | Matcher::Regex { .. }
            | Matcher::Ordered { .. } => None,
        }
    }

    /// Whether this is a start without a separator, which the first
    /// component of a full path decides: the path starts with the text
    /// exactly when that component does, because the `\` after it is in no
    /// such text. So with Match path, the first word of Start of name, or a
    /// `startwith:` of the full path, needs no path.
    fn is_first_component_start(&self) -> bool {
        matches!(self, Matcher::Start(start) if !start.contains(&b'\\'))
    }

    /// Whether this path test also reads the paths that reach an entry
    /// through folder links: literal and wildcard terms with a separator.
    /// A word names no folder to open, and through Windows'
    /// compatibility junctions, such as `Local Settings`, a word that names
    /// a link would find every entry below its target.
    fn reads_links(&self) -> bool {
        match self {
            Matcher::Regex { .. } => false,
            Matcher::Wildcard(wildcard) => wildcard.has_separator(),
            _ => self.literal().is_some_and(|text| text.contains(&b'\\')),
        }
    }

    /// Texts without a separator, one of which the full path of every entry
    /// that passes this path matcher contains, so it lies inside one component
    /// of that path: the literal of a literal's or a wildcard's last component,
    /// or the longest part between separators of each literal that a regular
    /// expression's matches start with or hold ([`regex_literals`]). `None`
    /// when no such set exists, as for `.*x` or `^\\`.
    fn path_needles(&self) -> Option<Vec<Vec<u8>>> {
        let last_component = match self {
            Matcher::Regex { regex, need } => {
                let mut parts = Vec::new();
                for literal in regex_literals(regex, need.as_ref())? {
                    let longest = literal.split(|&b| b == b'\\').max_by_key(|p| p.len());
                    parts.push(longest.unwrap_or_default().to_vec());
                }
                return fewest_literals(parts);
            }
            Matcher::Wildcard(wildcard) => wildcard.last_component_literal(0),
            _ => self
                .literal()?
                .rsplit(|&b| b == b'\\')
                .find(|part| !part.is_empty())
                .map(<[u8]>::to_vec),
        };
        last_component.map(|needle| vec![needle])
    }

    /// The text of a matcher that compares a text, which
    /// [`super::through`] splits; `None` for a wildcard and a regular
    /// expression.
    pub(super) fn literal(&self) -> Option<&[u8]> {
        match self {
            Matcher::Contains(finder) | Matcher::WholeWord(finder) | Matcher::WordStart(finder) => {
                Some(finder.needle())
            }
            Matcher::Start(start) => Some(start),
            Matcher::Wildcard(_) | Matcher::Regex { .. } | Matcher::Ordered { .. } => None,
        }
    }

    /// Appends to `parts` each part of `text` that this matcher matches, as
    /// a byte range, with the occurrence rules of [`Check::test`], so the
    /// part a window shows bold is always one that made the entry match.
    /// A wildcard gives the parts its literal characters matched, and a
    /// regular expression each of its matches.
    pub(super) fn parts(
        &self,
        text: &[u8],
        code_points: &mut CodePointBuf,
        parts: &mut Vec<Range<usize>>,
    ) {
        let found = |finder: &memmem::Finder, accept: fn(&Occurrence<'_>) -> bool| {
            let len = finder.needle().len();
            occurrences(finder, text, 0)
                .filter(accept)
                .map(move |o| o.start..o.start + len)
                .collect::<Vec<_>>()
        };
        match self {
            Matcher::Contains(finder) => parts.extend(found(finder, |_| true)),
            Matcher::WholeWord(finder) => parts.extend(found(finder, |o| o.is_whole_word())),
            Matcher::WordStart(finder) => parts.extend(found(finder, |o| o.is_word_start())),
            Matcher::Start(start) => {
                if text.starts_with(start) {
                    parts.push(0..start.len());
                }
            }
            Matcher::Wildcard(wildcard) => wildcard.literal_parts(text, code_points, parts),
            Matcher::Regex { regex, .. } => parts.extend(regex.find_iter(text).map(|m| m.range())),
            Matcher::Ordered { terms, .. } => {
                let before = parts.len();
                if !ordered_parts(terms, text, |range| parts.push(range)) {
                    parts.truncate(before);
                }
            }
        }
    }
}

fn ordered_parts(
    terms: &[OrderedTerm],
    text: &[u8],
    mut matched: impl FnMut(Range<usize>),
) -> bool {
    let mut from = 0;
    for term in terms {
        let occurrence =
            occurrences(&term.finder, text, from).find(|occurrence| match term.term_match {
                TermMatch::Anywhere => true,
                TermMatch::WholeWords => occurrence.is_whole_word(),
                TermMatch::NameStart => occurrence.start == 0,
                TermMatch::WordStart => occurrence.is_word_start(),
            });
        let Some(occurrence) = occurrence else {
            return false;
        };
        let end = occurrence.start + term.finder.needle().len();
        matched(occurrence.start..end);
        from = end;
    }
    true
}

/// Whether `text` contains the finder's needle with no letter or digit right
/// before or after it. As in Everything, every other character, `_`
/// included, ends a word; letters and digits outside ASCII are word
/// characters too.
fn contains_whole_word(finder: &memmem::Finder, text: &[u8]) -> bool {
    occurrences(finder, text, 0).any(|o| o.is_whole_word())
}

/// Whether `text` contains the finder's needle where a word starts: at the
/// start of `text`, or after a character that is not a letter or digit, as
/// [`contains_whole_word`] reads a word.
fn contains_at_word_start(finder: &memmem::Finder, text: &[u8]) -> bool {
    occurrences(finder, text, 0).any(|o| o.is_word_start())
}

/// Whether a code point is a letter or a digit; `None`, the edge of the
/// text, is not.
pub(super) fn is_word(cp: Option<u32>) -> bool {
    cp.and_then(char::from_u32)
        .is_some_and(char::is_alphanumeric)
}

/// Where a needle occurs in a text. A test reads only the characters beside
/// it that it needs: a word start, the test of the window's default mode,
/// reads the one byte before it when that byte is ASCII.
struct Occurrence<'a> {
    text: &'a [u8],
    start: usize,
    len: usize,
}

impl<'a> Occurrence<'a> {
    /// The occurrence of a needle of `len` bytes at `start` in `text`.
    fn at(text: &'a [u8], start: usize, len: usize) -> Self {
        Occurrence { text, start, len }
    }

    fn is_whole_word(&self) -> bool {
        self.is_word_start()
            && !is_word(crate::wtf8::CodePoints::new(&self.text[self.start + self.len..]).next())
    }

    fn is_word_start(&self) -> bool {
        match self.start.checked_sub(1).map(|before| self.text[before]) {
            None => true,
            // An ASCII character is a letter or digit as `char` reads it
            // exactly when it is an ASCII one.
            Some(byte) if byte.is_ascii() => !byte.is_ascii_alphanumeric(),
            Some(_) => !is_word(last_code_point(&self.text[..self.start])),
        }
    }
}

/// The last code point of `bytes`; `None` when they are empty.
fn last_code_point(bytes: &[u8]) -> Option<u32> {
    // A code point is at most 4 bytes, and only its first is not 0b10xxxxxx.
    let tail = &bytes[bytes.len().saturating_sub(4)..];
    let lead = tail.iter().rposition(|b| b & 0xC0 != 0x80)?;
    crate::wtf8::CodePoints::new(&tail[lead..]).next()
}

/// Each occurrence of the finder's needle at or after `from` in `text`,
/// overlapping ones included, with boundaries read from the whole text.
fn occurrences<'a>(
    finder: &'a memmem::Finder,
    text: &'a [u8],
    mut from: usize,
) -> impl Iterator<Item = Occurrence<'a>> + 'a {
    std::iter::from_fn(move || {
        let start = from + finder.find(text.get(from..)?)?;
        // The next occurrence may overlap this one: `a-a` in `xa-a-a`.
        from = start + 1;
        Some(Occurrence::at(text, start, finder.needle().len()))
    })
}

/// The parts of an entry's full path that a query's text terms match, which
/// the window shows bold, so a person sees why a row matched.
///
/// It compiles each positive text term as [`CompiledQuery`] does and finds
/// its parts with the matcher that decides whether the entry matches, so the
/// bold parts and the matches cannot disagree. A negated term matched by
/// being absent, and a test of the size, the date, the kind, the extension,
/// the attributes or the parent folder matches no text, so neither gives a
/// part. Build it once per search: it compiles every term.
pub struct MatchedParts {
    terms: Vec<PartsTerm>,
    link_targets: FxHashMap<Vec<u8>, usize>,
}

/// A positive text term of [`MatchedParts`].
struct PartsTerm {
    target: Target,
    /// The query's case or the term's own, which says the form of the text
    /// the matcher reads.
    match_case: bool,
    matcher: Matcher,
    through: Option<Through>,
}

impl MatchedParts {
    /// The text terms of `query`, compiled.
    ///
    /// # Errors
    ///
    /// A regular expression that [`CompiledQuery::new`] refuses, as
    /// [`QueryError::Malformed`].
    pub fn new(query: &ParsedQuery) -> Result<Self, QueryError> {
        let mut terms = Vec::new();
        for term in query.clauses.iter().flat_map(|c| &c.terms) {
            if term.negated {
                continue;
            }
            let (match_case, test) = term.test.cased(query.match_case);
            if let Check::Text(target, matcher) = Check::new(test, match_case)? {
                terms.push(PartsTerm {
                    target,
                    match_case,
                    matcher,
                    through: None,
                });
            }
        }
        Ok(Self {
            terms,
            link_targets: FxHashMap::default(),
        })
    }

    /// [`Self::new`] for a search that went through `links`, as gozlerd
    /// ran it ([`CompiledQuery::with_links`]): a path term also gives the
    /// parts it matched through a link.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn with_links(query: &ParsedQuery, links: &Links) -> Result<Self, QueryError> {
        let mut parts = Self::new(query)?;
        if links.is_empty() {
            return Ok(parts);
        }
        for match_case in [false, true] {
            let mut terms = (parts.terms.iter_mut())
                .filter(|term| {
                    term.match_case == match_case
                        && term.target == Target::Path
                        && term.matcher.reads_links()
                })
                .peekable();
            if terms.peek().is_none() {
                continue;
            }
            let paths = LinkPaths::new(links, match_case);
            for term in terms {
                term.through = Some(paths.compile(&term.matcher));
            }
            // Both cases number the targets alike.
            parts.link_targets = paths
                .targets
                .iter()
                .enumerate()
                .map(|(number, target)| (fold_accents(target.raw.as_bytes()), number))
                .collect();
        }
        Ok(parts)
    }

    /// The byte ranges of `full_path` that the terms match, in order and
    /// without overlaps. A name term's parts lie in the name, after the last
    /// `\`; a path term's anywhere in the full path, and through a link in
    /// the part of the path below the link's target.
    pub fn ranges(&self, full_path: &str) -> Vec<Range<usize>> {
        let name_at = full_path.rfind('\\').map_or(0, |i| i + 1);
        let mut ranges = Vec::new();
        let mut code_points = CodePointBuf::new();
        let mut found = Vec::new();
        for (target, match_case) in [
            (Target::Name, false),
            (Target::Name, true),
            (Target::Path, false),
            (Target::Path, true),
        ] {
            let mut terms = (self.terms.iter())
                .filter(|term| term.target == target && term.match_case == match_case)
                .peekable();
            if terms.peek().is_none() {
                continue;
            }
            let offset = match target {
                Target::Name => name_at,
                Target::Path => 0,
            };
            let compared = Compared::new(&full_path[offset..], match_case);
            found.clear();
            for term in terms {
                term.matcher
                    .parts(&compared.text, &mut code_points, &mut found);
            }
            ranges.extend(found.iter().filter(|r| !r.is_empty()).map(|r| {
                let r = compared.raw_range(r.clone());
                r.start + offset..r.end + offset
            }));
        }
        if !self.link_targets.is_empty()
            && let Some((number, at)) =
                super::through::nearest(&self.link_targets, full_path.as_bytes(), true)
        {
            for match_case in [false, true] {
                let mut terms = (self.terms.iter())
                    .filter(|term| term.match_case == match_case)
                    .filter_map(|term| Some((term.through.as_ref()?, &term.matcher)))
                    .peekable();
                if terms.peek().is_none() {
                    continue;
                }
                let compared = Compared::new(&full_path[at..], match_case);
                for (through, matcher) in terms {
                    found.clear();
                    through.parts(
                        number,
                        matcher,
                        &compared.text,
                        &mut code_points,
                        &mut found,
                    );
                    ranges.extend(found.iter().filter(|r| !r.is_empty()).map(|r| {
                        let raw = compared.raw_range(r.clone());
                        raw.start + at..raw.end + at
                    }));
                }
            }
        }
        ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        merged
    }
}

/// A text in the form a query compares it, folded unless the query matches
/// case, with the way back from a range of that form to the text as stored.
struct Compared<'a> {
    raw: &'a str,
    text: std::borrow::Cow<'a, [u8]>,
    /// Each character boundary of the raw text, its end included; `None`
    /// when every byte keeps its place: a query that matches case, or ASCII
    /// text, which folds byte for byte.
    boundaries: Option<Vec<Boundary>>,
}

/// A character boundary of the raw text, placed by the folded length of the
/// whole text before it, because folding changes lengths and composes a
/// letter with the marks after it. That length can shrink as the text
/// grows, when a mark reorders and composes, so a boundary also holds the
/// running maximum up to it and the minimum from it on, which never shrink
/// and let a binary search find what a scan of every boundary finds.
struct Boundary {
    raw: usize,
    most_up_to_here: usize,
    least_from_here: usize,
}

impl<'a> Compared<'a> {
    fn new(raw: &'a str, match_case: bool) -> Self {
        if match_case {
            return Self {
                raw,
                text: raw.as_bytes().into(),
                boundaries: None,
            };
        }
        let boundaries = (!raw.is_ascii()).then(|| {
            let lengths = crate::fold::folded_lengths(raw);
            let mut least = usize::MAX;
            let mut least_from: Vec<usize> = (lengths.iter().rev())
                .map(|&(_, length)| {
                    least = least.min(length);
                    least
                })
                .collect();
            least_from.reverse();
            let mut most = 0;
            lengths
                .iter()
                .zip(least_from)
                .map(|(&(raw, length), least_from_here)| {
                    most = most.max(length);
                    Boundary {
                        raw,
                        most_up_to_here: most,
                        least_from_here,
                    }
                })
                .collect()
        });
        Self {
            raw,
            text: fold_accents(raw.as_bytes()).into(),
            boundaries,
        }
    }

    /// The range of the raw text that `range` of the compared text came
    /// from, widened to whole characters: from the last boundary whose
    /// folded length is at most `range.start` to the first whose folded
    /// length is at least `range.end`.
    fn raw_range(&self, range: Range<usize>) -> Range<usize> {
        let Some(boundaries) = &self.boundaries else {
            return range;
        };
        // Past the last boundary at most `range.start`, every one is above it.
        let start = boundaries.partition_point(|b| b.least_from_here <= range.start);
        // Before the first boundary at least `range.end`, every one is below.
        let end = boundaries.partition_point(|b| b.most_up_to_here < range.end);
        let start = start.checked_sub(1).map_or(0, |i| boundaries[i].raw);
        let end = boundaries.get(end).map_or(self.raw.len(), |b| b.raw);
        start..end.max(start)
    }
}

/// Finds the matches of a query over `index`, the volume mounted at
/// `mount_prefix` (`C:\`), with the keys they sort by. The caller holds the
/// index's read lock for this call, releases it for [`Matches::order`], and
/// holds it again for [`OrderedMatches::read_rows`], so the folder ranks of a
/// path sort and the sort of millions of matches never hold the journal back.
///
/// `scope`, when it holds folders, none in another, restricts results to
/// the descendants of any of them; [`super::ResultRows::search`] resolves
/// the `-path` folders via [`resolve_scope`] and runs these steps. The
/// matches are ordered per
/// `sort`, then the first `limit` become the rows; the rows' total counts
/// every match. There is no offset: the search applies a request's offset
/// after it merges the volumes, so an offset here would page each volume on
/// its own. With `sums`, the rows also carry every match's [`MatchSums`],
/// from the same scan. Only the entries `seen_by` sees match, and their keys
/// hold what it may read. Once `stop` is set, the scan ends and no match is
/// kept. A scan that passes [`SCAN_TIME_LIMIT`] ends and keeps the matches
/// it found ([`Matches::is_partial`]).
///
/// The common case, a case-insensitive query with a name literal, scans the
/// index's contiguous folded-name arena with a single prebuilt `memmem`
/// finder (SIMD over the whole buffer) and maps each hit back to its entry,
/// which keeps the hot path off per-query folding and off per-match path
/// building. The matches sort by numbers, from the index's name ranks, so the
/// sort compares no names but within the runs of matches whose keys are
/// equal. A limited search sorted by a key that the entry alone gives keeps
/// only the matches that can be among its rows ([`Kept`]).
///
/// A clause that a name decides is tested once for each distinct name, also
/// when the query has no literal to scan for, and a pass of 65,536 names or
/// more with a wildcard, an ordered term, a regex or `ext:` shares the names
/// between this thread and up to 3 helper threads that it starts for the pass
/// ([`NamePass`]); the answer is the same for any number of helpers. Only this
/// thread holds the index's read lock.
#[allow(clippy::too_many_arguments)]
pub(crate) fn find_matches(
    index: &VolumeIndex,
    mount_prefix: &str,
    query: &CompiledQuery,
    scope: &[EntryIdx],
    sort: SortSpec,
    limit: Option<u32>,
    sums: bool,
    seen_by: &SeenBy,
    stop: &AtomicBool,
) -> Matches {
    let mut scan = Scan::new(index, mount_prefix, query, seen_by, stop);
    scan.kept = Some(Kept::new(sort, limit, seen_by));
    scan.run(mount_prefix, scope, SUBTREE_WALK_MAX);
    let Scan {
        mut records,
        kept,
        folders,
        folder_names,
        scope,
        time_limit,
        ..
    } = scan;
    let mut matched = kept.expect("the scan above keeps its matches").matched;
    if stop.load(Ordering::Relaxed) {
        // No one reads a stopped search, so its matches are neither summed
        // nor ordered.
        records.clear();
        matched = Matched::Records;
    }
    let origin = Origin {
        instance: index.instance(),
        reuse_mark: index.reuse_mark(),
        changes: index.change_mark(),
        scope: scope.iter().map(|&s| (s, index.entry(s).frn())).collect(),
        sort,
        sums: sums.then(|| matched.sums(index, &records)),
        mount_prefix: mount_prefix.to_string(),
    };
    let end = limit.map_or(records.len(), |n| (n as usize).min(records.len()));
    let path_folders = (end > 0)
        .then(|| rank_records(index, &mut records, (folders, folder_names), sort))
        .flatten();
    Matches {
        records,
        matched,
        found_at: origin.changes,
        path_folders,
        end,
        partial: time_limit.reached,
        origin,
    }
}

/// Keys `records`, matches an earlier search found on `index`, as
/// [`find_matches`] keys its own but with no scan: how a result snapshot is
/// sorted again. `origin` is the search's, with the instance and the reuse
/// mark of this hold of the lock and the new sort, and `seen_by` what its
/// request sees.
pub(super) fn key_found(
    index: &VolumeIndex,
    mut records: Vec<SortRecord>,
    origin: Origin,
    seen_by: &SeenBy,
) -> Matches {
    let mut kept = Kept::new(origin.sort, None, seen_by);
    for record in &mut records {
        if let Some(keyed) = kept.found(index, record.idx(), None) {
            *record = keyed;
        }
    }
    let mut folder_names = ResultNames::default();
    let folders = FolderCopy::new(index, &origin.mount_prefix, None, &mut folder_names);
    let path_folders = rank_records(index, &mut records, (folders, folder_names), origin.sort);
    Matches {
        end: records.len(),
        records,
        matched: Matched::Records,
        found_at: index.change_mark(),
        path_folders,
        partial: false,
        origin,
    }
}

/// Which entries a search on one volume matched, besides those its records
/// name.
enum Matched {
    /// None: the records are every match.
    Records,
    /// The slot of every match.
    Slots(Slots),
    /// Every live entry but the root and lost+found, of an index of `slots`
    /// slots: an empty search over an index with no orphan
    /// ([`VolumeIndex::has_orphans`]), which holds no placeholder, because a
    /// placeholder is made below lost+found and leaves it only when its own
    /// record makes it a real entry, and no loop of folders.
    Every { slots: usize },
}

impl Matched {
    /// The [`MatchSums`] of the matches, whose records are `records`.
    fn sums(&self, index: &VolumeIndex, records: &[SortRecord]) -> MatchSums {
        match self {
            Matched::Records => {
                // Only a folder among them can hold another, and a search
                // seldom matches many folders.
                let matches = || records.iter().map(|record| record.idx());
                let folders: FxHashSet<EntryIdx> =
                    matches().filter(|&idx| index.entry(idx).is_dir()).collect();
                sums_of(index, matches(), |folder| folders.contains(&folder))
            }
            Matched::Slots(matched) => {
                sums_of(index, matched.iter(), |folder| matched.contains(folder))
            }
            // Every folder below the root matches, so only a folder in the
            // root adds its size.
            Matched::Every { .. } => sums_of(index, every_match(index), |_| true),
        }
    }

    /// The [`Totals`] of the matches, whose records are `records`.
    fn totals(&self, index: &VolumeIndex, records: &[SortRecord]) -> Result<Totals, SizeOverflow> {
        match self {
            Matched::Records => Totals::of(index, records.iter().map(|record| record.idx())),
            Matched::Slots(matched) => Totals::of(index, matched.iter()),
            Matched::Every { .. } => Totals::of(index, every_match(index)),
        }
    }
}

/// The matches of [`Matched::Every`].
fn every_match(index: &VolumeIndex) -> impl Iterator<Item = EntryIdx> + '_ {
    index.live_entries().filter(|&idx| !index.is_synthetic(idx))
}

/// The keyed matches of one search on one volume, after the first hold of
/// the volume's index read lock (see [`find_matches`]).
pub(crate) struct Matches {
    /// Every match, or for a limited search those that [`Kept`] kept.
    records: Vec<SortRecord>,
    matched: Matched,
    /// [`VolumeIndex::change_mark`] when the matches were found: for a
    /// result snapshot sorted again, at that sort, not at the search that
    /// [`Origin::changes`] marks.
    found_at: ChangeMark,
    /// For a path sort: the folders of the records, while each record's
    /// primary key holds its folder's place in this table.
    path_folders: Option<ResultNames>,
    /// How many records the rows take.
    end: usize,
    /// The scan passed [`SCAN_TIME_LIMIT`], so the records and the count
    /// hold only the matches it found by then.
    partial: bool,
    origin: Origin,
}

/// The matches of [`Matches::order`], for the second hold of the volume's
/// index read lock.
pub(crate) struct OrderedMatches {
    /// Sorted by their keys up to `end`. From `end` to `ties_end` lie the
    /// other records with the keys of the last row, unsorted, which
    /// [`Self::read_rows`] orders with the rows; the rest are in no order.
    records: Vec<SortRecord>,
    matched: Matched,
    found_at: ChangeMark,
    end: usize,
    ties_end: usize,
    origin: Origin,
}

/// The search a volume's matches come from, and the index it found them in
/// as the first hold of the lock read it: what the second hold checks the
/// index against, and what the rows keep.
pub(super) struct Origin {
    /// [`VolumeIndex::instance`] of the index the records name.
    pub(super) instance: u64,
    /// [`VolumeIndex::reuse_mark`] at the scan: a record whose slot a new
    /// entry took over after it names an entry that died.
    pub(super) reuse_mark: u64,
    /// [`VolumeIndex::change_mark`] at the scan, which a result snapshot
    /// keeps to tell whether its matches changed since.
    pub(super) changes: ChangeMark,
    pub(super) scope: Roots,
    pub(super) sort: SortSpec,
    pub(super) sums: Option<MatchSums>,
    pub(super) mount_prefix: String,
}

/// The folders a search of one volume found its matches below, each with
/// its file ID, so that a later read can tell whether it is still there;
/// empty for the whole volume. No folder lies in another.
pub(super) type Roots = SmallVec<[(EntryIdx, Frn); 1]>;

/// The index changed between [`find_matches`] and
/// [`OrderedMatches::read_rows`]: a rebuild replaced it, its entries got new
/// indexes, or more of its slots got new entries than it keeps a note of, so
/// the records no longer name its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the volume's index changed during the search")]
pub(crate) struct IndexChanged;

impl Matches {
    /// Whether the scan passed [`SCAN_TIME_LIMIT`] and found only some of
    /// the matches, so the answer must say it is incomplete.
    pub(crate) fn is_partial(&self) -> bool {
        self.partial
    }

    /// Puts the records of the rows in the order of their keys, without the
    /// index, after a path sort's folder ranks complete their keys. When the
    /// rows are a part of the matches, quickselect finds them in O(M) and only
    /// they are sorted; the records with the keys of the last row can then lie
    /// on both sides of the cut, so they are all gathered at the cut, to be
    /// ordered with the rows.
    pub(crate) fn order(self) -> OrderedMatches {
        use rayon::slice::ParallelSliceMut;
        // A broad query with no limit sorts millions of records, which is
        // done in parallel across cores; a small sort is not worth the rayon
        // fan-out. A limit of all but a handful of matches selects nearly
        // everything, so the selected part is not always small.
        const PARALLEL_SORT_MIN: usize = 100_000;
        let sort_by_keys = |records: &mut [SortRecord]| {
            if records.len() >= PARALLEL_SORT_MIN {
                records.par_sort_unstable();
            } else {
                records.sort_unstable();
            }
        };
        let Self {
            mut records,
            matched,
            found_at,
            path_folders,
            end,
            origin,
            ..
        } = self;
        if let Some(folders) = path_folders {
            let ranks = folder_ranks(&folders);
            for record in &mut records {
                let value = KeyValue::Path {
                    folder_rank: ranks[record.primary() as usize],
                    name_key: record.name_key(),
                };
                let primary = primary_key(origin.sort.dir, value);
                *record = SortRecord::keyed(primary, record.name_key(), record.idx());
            }
        }
        let mut ties_end = end;
        if end > 0 && end < records.len() {
            records.select_nth_unstable(end - 1);
            let last = records[end - 1].keys();
            for at in end..records.len() {
                if records[at].keys() == last {
                    records.swap(at, ties_end);
                    ties_end += 1;
                }
            }
            sort_by_keys(&mut records[..end]);
        } else if end > 0 {
            sort_by_keys(&mut records);
        }
        OrderedMatches {
            records,
            matched,
            found_at,
            end,
            ties_end,
            origin,
        }
    }
}

impl OrderedMatches {
    /// Orders the runs of equal keys and makes the rows, reading each one's
    /// file ID from `index`, the index of [`find_matches`], held under its
    /// read lock again. A match whose entry was removed since, and one
    /// whose slot another entry took over since, is left out and counted out
    /// of the total, so the rows can be fewer than the limit.
    ///
    /// # Errors
    ///
    /// [`IndexChanged`] when `index` is not the index the matches were found
    /// in, or its entries got new indexes since, or more of its slots got new
    /// entries since than it keeps a note of.
    pub(crate) fn read_rows(mut self, index: &VolumeIndex) -> Result<VolumeRows, IndexChanged> {
        let origin = self.origin;
        if index.instance() != origin.instance {
            return Err(IndexChanged);
        }
        let reused = index.reused_since(origin.reuse_mark).ok_or(IndexChanged)?;
        // The matches whose entry died since they were found: a new entry
        // took over the slot, or the entry was removed, which the index notes
        // as a change of the slot. So only the changed slots are tested, and
        // every match only when more changed than the index keeps a note of.
        // Without the slots of the matches, a died slot that no record names
        // is left in the set, and the count below passes over it.
        let died: FxHashSet<EntryIdx> = match index.changed_since(self.found_at) {
            Some((changed, _)) => reused
                .chain(changed.filter(|&idx| !index.is_live(idx)))
                .filter(|&idx| match &self.matched {
                    Matched::Slots(matched) => matched.contains(idx),
                    Matched::Records | Matched::Every { .. } => true,
                })
                .collect(),
            None => {
                let reused: FxHashSet<EntryIdx> = reused.collect();
                let dead = |idx: &EntryIdx| !index.is_live(*idx) || reused.contains(idx);
                match &self.matched {
                    Matched::Slots(matched) => matched.iter().filter(dead).collect(),
                    Matched::Records | Matched::Every { .. } => {
                        self.records.iter().map(|r| r.idx()).filter(dead).collect()
                    }
                }
            }
        };
        // The matches that still live.
        let matches = match &self.matched {
            Matched::Slots(matched) => matched.len() - died.len(),
            Matched::Records if died.is_empty() => self.records.len(),
            Matched::Records => (self.records.iter())
                .filter(|record| !died.contains(&record.idx()))
                .count(),
            // The entries live now, less the root, lost+found and each entry
            // made since: in a slot that a new entry took over, or in one
            // the index added. Each other live entry was a match.
            Matched::Every { slots } => {
                let reused = index.reused_since(origin.reuse_mark).ok_or(IndexChanged)?;
                let made_in_reused: FxHashSet<EntryIdx> = reused
                    .filter(|&idx| (idx as usize) < *slots && index.is_live(idx))
                    .collect();
                let made_in_added = (*slots..index.slot_count())
                    .filter(|&idx| index.is_live(idx as EntryIdx))
                    .count();
                index.len() - 2 - made_in_reused.len() - made_in_added
            }
        };
        self.records.truncate(self.ties_end);
        // A removed entry's slot names no name, which the tie runs read, and
        // a reused one names another file.
        if !died.is_empty() {
            self.records.retain(|r| !died.contains(&r.idx()));
        }
        order_ties(index, origin.sort, &mut self.records);
        self.records.truncate(self.end);
        // Otherwise a limited search's few rows would keep the room of every
        // match. Shrinking copies the rows, so it runs only where it frees
        // more room than it copies; an export's long list keeps its room
        // rather than be copied under the lock.
        if self.records.len() < self.records.capacity() / 2 {
            self.records.shrink_to_fit();
        }
        let past_cut = (matches - self.records.len()) as u64;
        Ok(VolumeRows::new(self.records, index, past_cut, origin))
    }
}

/// The [`Totals`] of every match of `query` over `index` that `seen_by`
/// sees, with `scope` as in [`find_matches`]. No path is built and nothing
/// is ordered: a search for no row keeps no record, only the slot of each
/// match. A scan that passes [`SCAN_TIME_LIMIT`] ends and counts the
/// matches it found.
pub(super) fn run_totals(
    index: &VolumeIndex,
    mount_prefix: &str,
    query: &CompiledQuery,
    scope: &[EntryIdx],
    seen_by: &SeenBy,
    stop: &AtomicBool,
) -> Result<VolumeTotals, SizeOverflow> {
    let mut scan = Scan::new(index, mount_prefix, query, seen_by, stop);
    scan.kept = Some(Kept::new(SortSpec::default(), Some(0), seen_by));
    scan.run(mount_prefix, scope, SUBTREE_WALK_MAX);
    let kept = scan.kept.expect("the scan above keeps its matches");
    Ok(VolumeTotals {
        totals: kept.matched.totals(index, &scan.records)?,
        partial: scan.time_limit.reached,
    })
}

/// What [`run_totals`] counts on one volume.
pub(super) struct VolumeTotals {
    pub(super) totals: Totals,
    /// The scan passed [`SCAN_TIME_LIMIT`], so `totals` counts only the
    /// matches it found by then, and the answer must say it is incomplete.
    pub(super) partial: bool,
}

/// A folder-scoped query walks the scope's subtree instead of scanning the
/// whole volume, which makes a Downloads-sized scope independent of disk
/// size: the scan makes every candidate on the volume pay an ancestry check,
/// while the walk touches only the folder. The walk goes on unconditionally
/// up to this many visited entries, and past it only while it has visited no
/// more entries than the scan would test ([`scan_cost`]): a rare term in a
/// big folder scans the names instead, while a broad term, or a filter with
/// no name to scan for, walks the folder. An entry walked and an entry
/// scanned are weighed alike; upstream goz measured the walk the cheaper on a
/// real volume even for a folder holding two thirds of it.
const SUBTREE_WALK_MAX: usize = 200_000;

/// How many entries the scan of `query` tests, for the scope walk to weigh
/// itself against ([`SUBTREE_WALK_MAX`]): the entries bearing a name that
/// contains a prefilter literal, whose ids go to `names` so the scan does not
/// search the names again; none for a query that walks the path components
/// first, whose cost shows only by walking, so the scope walk stops at its
/// floor; or else every entry.
fn scan_cost(index: &VolumeIndex, query: &CompiledQuery, names: &mut Option<Vec<NameId>>) -> usize {
    if !query.prefilter.is_empty() {
        let (ids, entries) = names_containing(index, &query.prefilter, usize::MAX);
        *names = Some(ids);
        return entries;
    }
    if !query.match_case && (query.component_literal.is_some() || path_candidate(query).is_some()) {
        return 0;
    }
    index.len()
}

/// The names that contain one of `needles`, as [`for_each_name_containing_any`]
/// finds them, and how many entries bear them, counted without walking
/// their chains. The search for them stops once the entries pass `most`.
fn names_containing(
    index: &VolumeIndex,
    needles: &[impl Needle],
    most: usize,
) -> (Vec<NameId>, usize) {
    let mut ids = Vec::new();
    let mut entries = 0usize;
    for_each_name_containing_any(index, needles, |id| {
        entries += index.name_refcount(id) as usize;
        ids.push(id);
        entries <= most
    });
    (ids, entries)
}

/// The positive path term, alone in its clause, whose shortest
/// [`Matcher::path_needles`] is the longest, and those needles, which
/// [`Scan::visit_path_candidates`] starts from.
fn path_candidate(query: &CompiledQuery) -> Option<(&CompiledTerm, Vec<Vec<u8>>)> {
    query
        .clauses
        .iter()
        .filter_map(|clause| {
            let [term] = clause.terms.as_slice() else {
                return None;
            };
            let Check::Text(Target::Path, matcher) = &term.check else {
                return None;
            };
            (!term.negated)
                .then(|| matcher.path_needles())
                .flatten()
                .map(|needles| (term, needles))
        })
        .max_by_key(|(_, needles)| needles.iter().map(Vec::len).min())
}

/// Finds every match of `query` over `index` that `seen_by` sees, as
/// unordered records whose keys are not set yet. Once `stop` is set, it
/// tests no more entries and returns the matches found so far; the caller
/// then sends them to no one.
#[cfg(test)]
fn scan<'q, 'i>(
    index: &'i VolumeIndex,
    mount_prefix: &str,
    query: &'q CompiledQuery,
    scope: Option<EntryIdx>,
    seen_by: &'i SeenBy,
    stop: &'i AtomicBool,
) -> Scan<'q, 'i> {
    scan_with(
        index,
        mount_prefix,
        query,
        scope,
        seen_by,
        stop,
        SUBTREE_WALK_MAX,
    )
}

/// [`scan`], with a scope walked unconditionally up to `walk_floor` entries
/// instead of [`SUBTREE_WALK_MAX`], so a test can make a small tree choose
/// between walking and scanning.
#[cfg(test)]
fn scan_with<'q, 'i>(
    index: &'i VolumeIndex,
    mount_prefix: &str,
    query: &'q CompiledQuery,
    scope: Option<EntryIdx>,
    seen_by: &'i SeenBy,
    stop: &'i AtomicBool,
    walk_floor: usize,
) -> Scan<'q, 'i> {
    let mut scan = Scan::new(index, mount_prefix, query, seen_by, stop);
    scan.run(mount_prefix, scope.as_slice(), walk_floor);
    scan
}

/// Visits the candidates of [`Scan::run`]. `READS_PATH` is set when the
/// query has component or path clauses, so every candidate that reaches
/// them runs them inline ([`Scan::visit`]).
fn visit_candidates<const READS_PATH: bool>(
    scan: &mut Scan<'_, '_>,
    mount_prefix: &str,
    scope: &[EntryIdx],
    walk_floor: usize,
) {
    let index = scan.index;
    let query = scan.query;
    // A clause with no terms passes no entry, so this saves visiting every
    // candidate to reject it. The daemon leaves such a clause when it skips
    // a term it cannot read (`proto::decode_request`).
    if query.has_empty_clause() {
        return;
    }
    // A start that the root's name fails matches nothing on this volume.
    let root = compared_root(query, mount_prefix);
    if query.root_fails(&root) {
        return;
    }
    // `parent:` of the scope folder matches only the folder's children, so
    // the walk visits those alone, also for the volume root.
    if let &[root] = scope
        && scan.finds_only_children_of(root)
    {
        scan.scope = (root != index.root()).then_some(root).into_iter().collect();
        for idx in index.children(root) {
            if !index.is_synthetic(idx) {
                scan.visit::<READS_PATH>(idx, &[]);
            }
        }
        return;
    }
    // The volume root (`-path C:\`) holds the whole volume, so it is no scope;
    // as one it would walk the capped subtree and then pay an ancestry walk
    // per match for nothing. No other folder lies beside it, because none
    // lies in another.
    let scope: &[EntryIdx] = if scope.contains(&index.root()) {
        &[]
    } else {
        scope
    };
    scan.scope = scope.into();

    // The empty search over an index with no orphan matches every entry but
    // the root and lost+found, so a page of it sorted by name is the
    // entries of the first names in the order of their keys, and no entry
    // is tested.
    if scope.is_empty()
        && query.clauses.is_empty()
        && matches!(scan.seen_by, SeenBy::Everything)
        && !index.has_orphans()
        && let Some(dir) = scan.limited_name_sort()
    {
        let matched = Matched::Every {
            slots: index.slot_count(),
        };
        scan.keep_ordered(index.names_by_key(dir == SortDir::Desc), matched);
        return;
    }

    // Folder scope: walk each scope folder's subtree via the child chains,
    // so cost tracks the folders, not the volume. Membership is by
    // construction, so the candidates are tested without the scope (its
    // ancestry walk is the expensive part this path exists to avoid); every
    // other predicate is identical to the scan paths below. Scope folders
    // that together grow costlier to walk than the scan abort to the scan
    // (see [`SUBTREE_WALK_MAX`]). No folder lies in another, so no entry is
    // walked twice.
    let mut prefilter_names: Option<Vec<NameId>> = None;
    if !scope.is_empty() {
        let mut cap = walk_floor;
        let mut priced = false;
        let mut walked_all = true;
        let mut visited = 0;
        'walk: for &root in scope {
            for idx in scan.below(root) {
                if visited >= cap && !priced {
                    priced = true;
                    cap = cap.max(scan_cost(index, query, &mut prefilter_names));
                }
                if visited >= cap {
                    walked_all = false;
                    break 'walk;
                }
                visited += 1;
                if !index.is_synthetic(idx) && !scan.visit::<READS_PATH>(idx, &[]) {
                    return;
                }
            }
        }
        if walked_all {
            return;
        }
        scan.records.clear();
    }

    // Fast path: a query with usable literals → scan the folded arena for
    // each prefilter literal and verify the rest per hit. Every hit's name
    // holds a literal where it counts, so a clause with a term that tests
    // exactly that holds for every hit and is not tested, and a clause that
    // tests only the name is tested once per name, not once per entry. A
    // search for names alone then tests no clause per entry. A hit proves
    // nothing of the raw name that a query that matches case tests. An
    // `ext:` clause is decided per name too, and leaves a test per entry
    // that it is a file.
    if !query.prefilter.is_empty() {
        let test = NameTest::take(scan);
        // A scope walk that priced this scan already found the names.
        let mut names = prefilter_names.unwrap_or_else(|| {
            let mut ids = Vec::new();
            for_each_name_containing_any(index, &query.prefilter, |id| {
                ids.push(id);
                !scan.stopped()
            });
            ids
        });
        // Each name tested counts toward the time limit as a candidate does.
        // Past it, the names not yet tested are dropped, and the entries of
        // those that passed are kept as [`Scan::visit_named`] says.
        if !test.is_empty() {
            let passed = scan.test_names(names.len(), test.is_costly(), |position, scratch| {
                test.passes(names[position], scratch)
            });
            let mut position = 0;
            names.retain(|_| {
                position += 1;
                passed.contains(position - 1)
            });
        }
        visit_found_names::<READS_PATH>(scan, &names, scope);
        return;
    }

    // Component walk: a case-insensitive path term that one component
    // decides, such as each term of a -p search, matches only in a name that
    // contains its needle or below a folder whose name does, unless the
    // root's name holds the needle, which every full path starts with.
    if !query.match_case
        && let Some((bit, needle)) = &query.component_literal
        && memmem::find(&root, needle).is_none()
    {
        if scan.visit_components(*bit, needle, scope) {
            return;
        }
        scan.records.clear();
    }

    if !query.match_case
        && let Some((term, needles)) = path_candidate(query)
        && needles
            .iter()
            .all(|needle| memmem::find(&root, needle).is_none())
    {
        if scan.visit_path_candidates(term, &needles, scope) {
            return;
        }
        scan.records.clear();
    }

    // No name literal, but the name alone decides the cheapest clause, such
    // as an all-wildcard pattern or a regex with no text to scan for: every
    // clause that tests the name alone is tested once for each distinct name
    // that an entry bears, not once for each entry. A cheaper clause that
    // reads a column goes first and keeps the pass over every entry below.
    if scan
        .entry_clauses
        .first()
        .is_some_and(|clause| clause.tests_only_name() || clause.tests_only_extension())
    {
        let test = NameTest::take(scan);
        // A name no entry bears is zero-filled in the arenas.
        let passed = scan.test_names(index.name_pairs().len(), test.is_costly(), |id, scratch| {
            let id = id as NameId;
            index.name_refcount(id) > 0 && test.passes(id, scratch)
        });
        let names: Vec<NameId> = passed.iter().collect();
        visit_found_names::<READS_PATH>(scan, &names, scope);
        return;
    }

    // Slow path: no name literal (only filters, path terms, or text outside
    // ASCII that matches case), or a case-sensitive
    // path term. Iterate every live entry. The empty search with no scope, as
    // a full export runs, matches every entry, so its records are reserved
    // once: a list that grows holds its old and new buffers together. Other
    // scans grow the list, so a selective one does not commit a record for
    // every entry, and neither does a limited one.
    if scope.is_empty() && query.clauses.is_empty() && scan.keeps_every_match() {
        scan.records.reserve_exact(index.len());
    }
    // A clause of one test of one column, such as `size:>1gb` or
    // `attrib:h`, reads that column of every slot first, so an entry it
    // fails costs no visit. A test of a size passes a folder whose size is
    // a lower bound too, which the visit then decides.
    if let Some(check) = column_check(query) {
        match *check {
            Check::Size(range) => visit_where::<READS_PATH>(scan, scope, |entry| {
                entry.size().is_some_and(|size| range.contains(size))
            }),
            Check::DateModified(range) => visit_where::<READS_PATH>(scan, scope, |entry| {
                entry.mtime().is_some_and(|date| range.contains(date))
            }),
            Check::DateCreated(range) => visit_where::<READS_PATH>(scan, scope, |entry| {
                entry.created().is_some_and(|date| range.contains(date))
            }),
            Check::DateChanged(range) => visit_where::<READS_PATH>(scan, scope, |entry| {
                entry.change_time().is_some_and(|date| range.contains(date))
            }),
            Check::Attributes { packed, folder } => {
                visit_where::<READS_PATH>(scan, scope, |entry| {
                    entry.packed_attributes().contains(packed) && (entry.is_dir() || !folder)
                })
            }
            Check::Kind(kind) => visit_where::<READS_PATH>(scan, scope, |entry| {
                entry.is_dir() == (kind == Kind::Folder)
            }),
            _ => unreachable!("column_check gives a test of one column"),
        }
        return;
    }
    for idx in index.live_entries() {
        if !index.is_synthetic(idx) && !scan.visit::<READS_PATH>(idx, scope) {
            break;
        }
    }
}

/// The clauses of a scan that a name decides, taken out of
/// [`Scan::entry_clauses`], so each is tested once for each distinct name and
/// not once for each entry that bears it.
struct NameTest<'q, 'i> {
    index: &'i VolumeIndex,
    match_case: bool,
    /// Clauses that test only the name.
    by_name: Vec<&'q CompiledClause>,
    /// Clauses that test only the extension, which a file passes by its name;
    /// [`CompiledQuery::files`] then stays to turn a folder away.
    by_extension: Vec<&'q CompiledClause>,
}

impl<'q, 'i> NameTest<'q, 'i> {
    /// Moves the clauses that a name decides out of `scan.entry_clauses`,
    /// leaving those that read the entry, and, beside an `ext:` clause, the
    /// test that the entry is a file. A clause that every name holding a
    /// literal of the prefilter passes is dropped.
    fn take(scan: &mut Scan<'q, 'i>) -> Self {
        let query = scan.query;
        let mut test = Self {
            index: scan.index,
            match_case: query.match_case,
            by_name: Vec::new(),
            by_extension: Vec::new(),
        };
        let mut by_entry = Vec::new();
        for clause in scan.entry_clauses.iter().copied() {
            if !query.match_case && clause.is_proven_by(&query.prefilter) {
                continue;
            }
            if clause.tests_only_name() {
                test.by_name.push(clause);
            } else if clause.tests_only_extension() {
                test.by_extension.push(clause);
            } else {
                by_entry.push(clause);
            }
        }
        if !test.by_extension.is_empty() {
            by_entry.insert(0, &query.files);
        }
        scan.entry_clauses = by_entry;
        test
    }

    fn is_empty(&self) -> bool {
        self.by_name.is_empty() && self.by_extension.is_empty()
    }

    /// Whether a clause tests with a matcher dear enough to share between
    /// threads: a wildcard, an ordered term, a regex or `ext:` (cost 3 or
    /// more), not a plain word.
    fn is_costly(&self) -> bool {
        (self.by_name.iter().chain(&self.by_extension)).any(|clause| clause.cost().1 >= 3)
    }

    /// Whether name `id` passes every clause.
    fn passes(&self, id: NameId, scratch: &mut Scratch) -> bool {
        let index = self.index;
        let name = if self.match_case {
            index.name_of(id)
        } else {
            index.folded_name_of(id)
        };
        (self.by_name.iter()).all(|clause| clause.passes_name(name, &mut scratch.code_points))
            && (self.by_extension.iter())
                .all(|clause| clause.passes_as_file(index.name_of(id), &mut scratch.extension))
    }
}

/// Visits the entries that bear one of `names`, which pass the clauses that a
/// name decides. With nothing left to test of an entry, each one is kept as
/// found, and a limited page sorted by name walks the names in key order.
fn visit_found_names<const READS_PATH: bool>(
    scan: &mut Scan<'_, '_>,
    names: &[NameId],
    scope: &[EntryIdx],
) {
    if !READS_PATH
        && scan.entry_clauses.is_empty()
        && scope.is_empty()
        && matches!(scan.seen_by, SeenBy::Everything)
        && !scan.index.has_orphans()
    {
        if let Some(dir) = scan.limited_name_sort()
            && scan.keep_named(names, dir)
        {
            return;
        }
        visit_named_entries::<false, false>(scan, names, scope);
    } else {
        visit_named_entries::<READS_PATH, true>(scan, names, scope);
    }
}

/// The check of a clause that is one positive test of one column of an
/// entry, which [`visit_where`] can read alone: a size, a date or the
/// attributes, or else the kind, which most entries pass.
fn column_check(query: &CompiledQuery) -> Option<&Check> {
    query
        .clauses
        .iter()
        .filter_map(|clause| match clause.terms.as_slice() {
            [
                CompiledTerm {
                    negated: false,
                    check,
                    through: None,
                },
            ] => Some(check),
            _ => None,
        })
        .filter(|check| {
            matches!(
                check,
                Check::Size(_)
                    | Check::DateModified(_)
                    | Check::DateCreated(_)
                    | Check::DateChanged(_)
                    | Check::Attributes { .. }
                    | Check::Kind(_)
            )
        })
        .min_by_key(|check| matches!(check, Check::Kind(_)))
}

/// Visits each live entry, in the order of the slots, for which `passes`,
/// a test of its columns, holds. A free slot keeps the values of the entry
/// it held, so `passes` runs first and the slot is tested only when it
/// holds.
fn visit_where<const READS_PATH: bool>(
    scan: &mut Scan<'_, '_>,
    scope: &[EntryIdx],
    passes: impl Fn(EntryView<'_>) -> bool,
) {
    let index = scan.index;
    for idx in 0..index.slot_count() as EntryIdx {
        if passes(index.entry(idx))
            && index.is_live(idx)
            && !index.is_synthetic(idx)
            && !scan.visit::<READS_PATH>(idx, scope)
        {
            return;
        }
    }
}

/// The share of a volume's entries, as one in this many, past which the
/// entries that bear the names of a search ([`slot_pass`]) are found by one
/// pass over every slot instead of by their same-name chains. A cache line
/// holds 16 name ids, so the pass reads one line for every 16 slots, in
/// order, which the processor fetches ahead; a chain reads at least one
/// line for each entry, at a slot it cannot predict. From one entry in 16
/// on, the pass reads no more lines, and cheaper ones. That is a bound, not
/// the measured break-even: the pass also works on every slot and reads
/// each match's name rank, so only matched bench runs can move it.
const SLOT_PASS_SHARE: usize = 16;

/// The share of a volume's names, as one in this many, from which
/// [`Scan::keep_named`] finds the first matched names in key order
/// by a walk of every name in that order ([`VolumeIndex::names_by_key`])
/// instead of a sort of the matched names' keys. The walk stops at the page,
/// after about the limit times this many names when the matched names lie
/// evenly in the order, while the sort keys every matched name. Upstream goz
/// chose 8 for the same choice; no bench of gozler has moved it.
const NAME_WALK_SHARE: usize = 8;

/// Visits the entries that bear one of `names`, each once: through each
/// name's same-name chain, or, when they are more than a
/// [`SLOT_PASS_SHARE`] of the volume, in one pass over every slot. With
/// `TESTS` unset, nothing is left to test of an entry, and each one is kept
/// as it is found.
fn visit_named_entries<const READS_PATH: bool, const TESTS: bool>(
    scan: &mut Scan<'_, '_>,
    names: &[NameId],
    scope: &[EntryIdx],
) {
    let index = scan.index;
    if let Some(named) = slot_pass(index, names) {
        for (idx, id) in named_slots(index, &named) {
            if !scan.visit_named::<READS_PATH, TESTS>(idx, id, scope) {
                return;
            }
        }
        return;
    }
    for &id in names {
        let synthetic = index.name_may_be_synthetic(id);
        for idx in index.name_chain(id) {
            if !(synthetic && index.is_synthetic(idx))
                && !scan.visit_named::<READS_PATH, TESTS>(idx, id, scope)
            {
                return;
            }
        }
    }
}

/// One bit for each name of the index, set for each of `names`, when the
/// entries that bear them are more than a [`SLOT_PASS_SHARE`] of the volume,
/// so one pass over every slot ([`named_slots`]) finds them for less than
/// their same-name chains; `None` when the chains cost less.
fn slot_pass(index: &VolumeIndex, names: &[NameId]) -> Option<Slots> {
    let entries: usize = names
        .iter()
        .map(|&id| index.name_refcount(id) as usize)
        .sum();
    if entries <= index.len() / SLOT_PASS_SHARE {
        return None;
    }
    let mut named = Slots::new(index.name_pairs().len());
    for &id in names {
        named.insert(id);
    }
    Some(named)
}

/// The live entries, but the synthetic ones, whose name has its bit in
/// `named` ([`slot_pass`]), with that name, in the order of their slots.
#[inline]
fn named_slots<'a>(
    index: &'a VolumeIndex,
    named: &'a Slots,
) -> impl Iterator<Item = (EntryIdx, NameId)> + 'a {
    (0..index.slot_count() as EntryIdx).filter_map(move |idx| {
        // A free slot bears no name, which no bit stands for.
        let id = index.name_id(idx);
        (named.contains(id) && !index.is_synthetic(idx)).then_some((idx, id))
    })
}

/// The name of the root of the volume mounted at `mount_prefix`, in the form
/// `query` compares.
fn compared_root(query: &CompiledQuery, mount_prefix: &str) -> Vec<u8> {
    let root = root_name(mount_prefix);
    if query.match_case {
        root.to_vec()
    } else {
        fold_accents(root)
    }
}

/// Calls `found` once with each name of the folded arena that holds one of
/// `needles` where it counts, until it returns `false`: by
/// [`for_each_name_containing`] for each needle, with a bit for each name so
/// a name that holds two is found once.
fn for_each_name_containing_any(
    index: &VolumeIndex,
    needles: &[impl Needle],
    mut found: impl FnMut(NameId) -> bool,
) {
    if let [needle] = needles {
        return for_each_name_containing(index, needle.text(), needle.term_match(), found);
    }
    let mut seen = Slots::new(index.name_pairs().len());
    let mut going = true;
    for needle in needles {
        for_each_name_containing(index, needle.text(), needle.term_match(), |id| {
            if seen.insert(id) {
                going = found(id);
            }
            going
        });
        if !going {
            return;
        }
    }
}

/// Calls `found` with each name of the folded arena that holds `needle`
/// where `term_match` says, as a [`Matcher`] of the folded name tests it,
/// once per name, in arena order, until it returns `false`.
///
/// The arena holds each distinct name once (names are interned), so the
/// scan's cost follows the unique-name bytes, and a name fans out to every
/// entry bearing it through its same-name chain. The chains are exact, so no
/// per-candidate staleness guard is needed.
fn for_each_name_containing(
    index: &VolumeIndex,
    needle: &[u8],
    term_match: TermMatch,
    mut found: impl FnMut(NameId) -> bool,
) {
    let pairs = index.name_pairs();
    if pairs.is_empty() {
        return;
    }
    let hay = index.folded_bytes();
    let finder = memmem::Finder::new(needle);
    // Both the hits and `pairs[id].folded` ascend, so each hit is looked
    // up from the name of the last one ([`name_at`]).
    let mut cursor = 0usize;
    let mut at = 0usize;
    while let Some(found_at) = hay.get(at..).and_then(|rest| finder.find(rest)) {
        let pos = at + found_at;
        cursor = name_at(pairs, cursor, pos as u32);
        // A name is a NUL-terminated region, so the search resumes at the
        // next name: a short needle like `e` occurs about three times in
        // each name it is in, and finding the rest only to drop them was
        // most of the pass. `max` moves past an empty needle, which matches
        // at every position.
        let start = pairs[cursor].folded as usize;
        // The next name starts right after this one's NUL, at the end of the
        // arena for the last name.
        let end = pairs
            .get(cursor + 1)
            .map_or(hay.len(), |next| next.folded as usize);
        let next_name = end.max(pos + 1);
        // The NUL around a name is no letter or digit, so it reads as the
        // edge of the name, as the edge of a text does in [`occurrences`].
        let counts = match term_match {
            TermMatch::Anywhere => true,
            TermMatch::NameStart => pos == start,
            TermMatch::WordStart => Occurrence::at(hay, pos, needle.len()).is_word_start(),
            TermMatch::WholeWords => Occurrence::at(hay, pos, needle.len()).is_whole_word(),
        };
        if counts {
            if !found(cursor as NameId) {
                return;
            }
            at = next_name;
        } else if term_match == TermMatch::NameStart {
            at = next_name;
        } else {
            // A later occurrence in the name, an overlapping one too, may
            // count.
            at = pos + 1;
        }
    }
}

/// The name whose folded bytes hold arena offset `pos`: the last of `pairs`
/// from `from` on that starts at or before it, where `pairs[from]` does.
///
/// It tries the next name and the one after, which hold the next hit of a
/// common needle, then gallops: strides that double, then a binary search
/// between the last two. So a rare needle skips the names between two hits
/// in a few probes, where a step through each name read the offsets of
/// every name beside the arena.
fn name_at(pairs: &[NamePair], from: usize, pos: u32) -> usize {
    let starts_by = |i: usize| i < pairs.len() && pairs[i].folded <= pos;
    if !starts_by(from + 1) {
        return from;
    }
    if !starts_by(from + 2) {
        return from + 1;
    }
    let mut lo = from + 2;
    let mut stride = 2;
    loop {
        let probe = lo + stride;
        if !starts_by(probe) {
            let end = probe.min(pairs.len());
            return lo + pairs[lo + 1..end].partition_point(|p| p.folded <= pos);
        }
        lo = probe;
        stride *= 2;
    }
}

/// The component walk of [`visit_candidates`] gives up past this share of a
/// volume's entries, as one in this many, and the scan visits every entry
/// instead.
/// So a walk that gives up adds at most a quarter of a full pass, while one
/// that finishes visits at most a quarter of the entries.
const COMPONENT_WALK_SHARE: usize = 4;

/// The state one scan shares across its candidates: memos and scratch
/// buffers, built once per query instead of once per candidate, and the
/// matches found so far.
struct Scan<'q, 'i> {
    index: &'i VolumeIndex,
    query: &'q CompiledQuery,
    /// The clauses that read an entry's own columns and name, cheapest
    /// first: every one of them, unless the walk decides some before it
    /// visits an entry, as the name scan of [`visit_candidates`] does.
    entry_clauses: Vec<&'q CompiledClause>,
    /// What the request sees: an entry it does not see never matches.
    seen_by: &'i SeenBy,
    /// The bits of the query's [`Check::Component`] terms, in the form the
    /// query compares; `None` when it has none.
    component_bits: Option<ComponentBits>,
    /// Full paths in the form the query compares, folded unless it matches
    /// case; `None` when no clause tests the path.
    query_paths: Option<DirPaths>,
    /// The [`PathFacts`] of each folder when they decide every path clause,
    /// so an entry in a folder builds no full path; `None` for a folder at or
    /// below a link target, whose paths through the link the clauses test
    /// too.
    folder_facts: Option<FolderFacts<Option<PathFacts>>>,
    path: Vec<u8>,
    /// The matches' folders, which a path sort copies.
    folders: FolderCopy,
    /// The table `folders` copies into.
    folder_names: ResultNames,
    /// The entries below lost+found, found at the first entry that
    /// [`Self::is_orphan`] asks about.
    orphans: Option<Slots>,
    scope_memo: FxHashMap<EntryIdx, bool>,
    scratch: Scratch,
    /// The matches, unkeyed, or as `kept` keeps them.
    records: Vec<SortRecord>,
    /// How [`find_matches`] keeps its matches, which it sets before the
    /// walk; `None` keeps every match unkeyed.
    kept: Option<Kept<'i>>,
    /// The folders the matches are below, set by [`visit_candidates`];
    /// empty for the whole volume.
    scope: SmallVec<[EntryIdx; 1]>,
    /// [`CompiledQuery::deepest`], which no walk below an entry passes.
    deepest: Option<u32>,
    /// Set when the request is stopped, because its client left.
    stop: &'i AtomicBool,
    time_limit: TimeLimit,
    /// The most helper threads the scan's name passes ([`NamePass`]) ask the
    /// budget for; a check sets it to 0 to run the same pass on one thread.
    helpers: usize,
}

/// How long one search may test the entries of one volume. It holds the
/// volume's index read lock while it tests them, and the journal tail and
/// every later search wait behind it, so a search that tests every entry
/// against costly terms, such as many wildcards with no text to scan for,
/// would hold them for minutes. Past it, the search tests no more entries
/// and answers with the matches it found, marked incomplete
/// ([`Matches::is_partial`]). Upstream goz chose 10 s for the same limit.
pub(super) const SCAN_TIME_LIMIT: Duration = Duration::from_secs(10);

/// How many candidates a scan tests between two reads of the clock, which
/// costs more than a candidate that a filter turns away. A scan passes
/// [`SCAN_TIME_LIMIT`] by at most this many tests of a candidate, which many
/// costly terms against a long full path can make slow. Upstream goz chose
/// 256 for the same count.
const CANDIDATES_PER_CLOCK_READ: u32 = 256;

/// The deadline of one scan of a volume ([`SCAN_TIME_LIMIT`]), read from
/// the clock once every [`CANDIDATES_PER_CLOCK_READ`] candidates.
struct TimeLimit {
    deadline: Instant,
    until_clock: u32,
    /// The scan passed `deadline`, so it tests no more entries.
    reached: bool,
}

impl TimeLimit {
    /// The limit of a scan that starts now.
    fn start() -> Self {
        Self {
            deadline: Instant::now() + SCAN_TIME_LIMIT,
            until_clock: CANDIDATES_PER_CLOCK_READ,
            reached: false,
        }
    }

    /// The limit of a helper thread of the same scan: the same deadline, and
    /// a clock read at its first candidate, so a helper that starts past the
    /// deadline tests nothing.
    fn for_helper(&self) -> Self {
        Self {
            deadline: self.deadline,
            until_clock: 1,
            reached: false,
        }
    }

    /// Takes in that a helper's copy of this limit passed the deadline, so
    /// the scan tests no more entries and the answer is marked incomplete.
    fn absorb(&mut self, helper_reached: bool) {
        if helper_reached {
            self.reached = true;
            self.until_clock = 1;
        }
    }

    /// Counts one candidate, and tells whether the scan passed its deadline.
    #[inline]
    fn passed(&mut self) -> bool {
        self.until_clock -= 1;
        self.until_clock == 0 && self.read_clock()
    }

    /// Out of the way of the scan, which comes here once in
    /// [`CANDIDATES_PER_CLOCK_READ`] candidates until the deadline, and at
    /// each one after it.
    #[cold]
    #[inline(never)]
    fn read_clock(&mut self) -> bool {
        self.reached = self.reached || Instant::now() >= self.deadline;
        self.until_clock = if self.reached {
            1
        } else {
            CANDIDATES_PER_CLOCK_READ
        };
        self.reached
    }
}

/// The most helper threads one name pass uses, and the most all name passes
/// use together at one time, which [`FREE_HELPERS`] also caps by the cores.
const MAX_HELPERS: usize = 3;

/// How few candidates a name pass tests on the calling thread alone: below
/// this, starting a thread costs about what it saves.
const PARALLEL_NAMES_MIN: usize = 1 << 16;

/// The words of 64 candidates that a helper takes at a time: 4,096
/// candidates, so one lock of the chunk list serves many name tests.
const CHUNK_WORDS: usize = 64;

/// The helper threads free for name passes, for all searches together. A
/// pass takes what is free ([`Lease`]), so a second slow search at the same
/// time gets none and runs on its own thread as before, and a busy machine
/// is not loaded with more threads than cores. Half the cores less the
/// calling thread's own, because the machine also runs other work.
static FREE_HELPERS: LazyLock<AtomicUsize> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    AtomicUsize::new((cores / 2).saturating_sub(1).min(MAX_HELPERS))
});

/// Helper threads taken from [`FREE_HELPERS`], given back when dropped.
struct Lease(usize);

impl Lease {
    /// Takes up to `most` of the free helpers.
    fn take(most: usize) -> Self {
        let mut free = FREE_HELPERS.load(Ordering::Relaxed);
        loop {
            let taken = free.min(most);
            match FREE_HELPERS.compare_exchange_weak(
                free,
                free - taken,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Self(taken),
                Err(now) => free = now,
            }
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        FREE_HELPERS.fetch_add(self.0, Ordering::Relaxed);
    }
}

/// One pass that tests the names of a scan, a candidate at a time, on the
/// calling thread and up to `helpers` threads that it starts for the pass.
///
/// The candidates split into chunks of whole 64-candidate words; each thread
/// takes the next chunk from a list under a lock and sets the bits of its own
/// words, so no thread waits for another's bits and the answer is the same for
/// any number of helpers. A helper never takes the index's read lock, because
/// the calling thread holds it and a reader waits behind a waiting writer.
struct NamePass<'a> {
    stop: &'a AtomicBool,
    helpers: usize,
    chunk_words: usize,
}

impl NamePass<'_> {
    /// Those of `count` candidates for which `passes(candidate, scratch)`
    /// holds. The calling thread counts the candidates it tests on
    /// `limit`; each helper has a limit of its own with the same deadline
    /// ([`TimeLimit::for_helper`]), and `limit` takes in that any passed it.
    /// A thread that is stopped or past its deadline tests no more
    /// candidates, so the set lacks them.
    fn run<F>(&self, count: usize, limit: &mut TimeLimit, passes: F) -> Slots
    where
        F: Fn(usize, &mut Scratch) -> bool + Sync,
    {
        let mut bits = vec![0u64; count.div_ceil(64)];
        {
            let chunks = Mutex::new(bits.chunks_mut(self.chunk_words).enumerate());
            let (chunks, passes) = (&chunks, &passes);
            std::thread::scope(|scope| {
                // A thread that does not start leaves its chunks to the rest.
                let started: Vec<_> = (0..self.helpers)
                    .filter_map(|_| {
                        let mut own = limit.for_helper();
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || self.test(chunks, count, &mut own, passes))
                            .ok()
                    })
                    .collect();
                let own = self.test(chunks, count, limit, passes);
                limit.absorb(own);
                for helper in started {
                    let reached = helper.join().expect("a name test does not panic");
                    limit.absorb(reached);
                }
            });
        }
        Slots::from_words(bits)
    }

    /// Tests the chunks that `chunks` still holds, and tells whether `limit`
    /// passed its deadline.
    fn test<F>(
        &self,
        chunks: &Mutex<std::iter::Enumerate<std::slice::ChunksMut<'_, u64>>>,
        count: usize,
        limit: &mut TimeLimit,
        passes: &F,
    ) -> bool
    where
        F: Fn(usize, &mut Scratch) -> bool + Sync,
    {
        let mut scratch = Scratch::default();
        loop {
            let next = chunks
                .lock()
                .expect("nothing panics while it holds the chunk list")
                .next();
            let Some((chunk, words)) = next else {
                return limit.reached;
            };
            let first = chunk * self.chunk_words * 64;
            for (n, word) in words.iter_mut().enumerate() {
                let start = first + n * 64;
                for candidate in start..(start + 64).min(count) {
                    if self.stop.load(Ordering::Relaxed) || limit.passed() {
                        return limit.reached;
                    }
                    if passes(candidate, &mut scratch) {
                        *word |= 1 << (candidate - start);
                    }
                }
            }
        }
    }
}

impl<'q, 'i> Scan<'q, 'i> {
    fn new(
        index: &'i VolumeIndex,
        mount_prefix: &str,
        query: &'q CompiledQuery,
        seen_by: &'i SeenBy,
        stop: &'i AtomicBool,
    ) -> Self {
        let mut folder_names = ResultNames::default();
        let form = if query.match_case {
            NameForm::Raw
        } else {
            NameForm::Folded
        };
        let mut scratch = Scratch {
            writes_low: index.writes().low(),
            ..Scratch::default()
        };
        let mut query_paths = (query.path_clauses < query.clauses.len())
            .then(|| DirPaths::new(index, form, mount_prefix));
        if let Some(paths) = &mut query_paths {
            let root = mount_prefix.trim_end_matches('\\');
            let targets = query
                .link_targets
                .iter()
                .enumerate()
                .filter_map(|(number, target)| {
                    let below = crate::links::below(&target.raw, root)?;
                    resolve_scope(index, below.as_bytes(), false).map(|folder| (folder, number))
                })
                .collect();
            paths.set_targets(targets);
            let mut terms = query.clauses.iter().flat_map(|clause| &clause.terms);
            if terms.any(|term| {
                matches!(
                    term.check,
                    Check::Length {
                        target: LengthTarget::FullPath,
                        ..
                    }
                )
            }) {
                paths.count_lengths(mount_prefix);
            }
        }
        let folder_facts = (query_paths.is_some()
            && PathFacts::decides(&query.clauses[query.path_clauses..]))
        .then(FolderFacts::new);
        Self {
            index,
            query,
            entry_clauses: query.clauses[..query.component_clauses].iter().collect(),
            seen_by,
            component_bits: (!query.components.is_empty()).then(|| {
                ComponentBits::new(index, form, mount_prefix, |text, first| {
                    query.component_bits(text, first, &mut scratch.code_points)
                })
            }),
            query_paths,
            folder_facts,
            path: Vec::new(),
            folders: FolderCopy::new(index, mount_prefix, None, &mut folder_names),
            folder_names,
            orphans: None,
            scope_memo: FxHashMap::default(),
            scratch,
            records: Vec::new(),
            kept: None,
            scope: SmallVec::new(),
            deepest: query.deepest(),
            stop,
            time_limit: TimeLimit::start(),
            helpers: MAX_HELPERS,
        }
    }

    /// Visits the candidates of the query below the folders of `scope`, or
    /// of the whole volume mounted at `mount_prefix` when it holds none,
    /// with the folders walked unconditionally
    /// up to `walk_floor` entries ([`SUBTREE_WALK_MAX`]). Once the request is
    /// stopped or the scan passes its time limit, it tests no more entries.
    fn run(&mut self, mount_prefix: &str, scope: &[EntryIdx], walk_floor: usize) {
        if self.component_bits.is_some() || self.query_paths.is_some() {
            visit_candidates::<true>(self, mount_prefix, scope, walk_floor);
        } else {
            visit_candidates::<false>(self, mount_prefix, scope, walk_floor);
        }
    }

    /// Whether every match becomes a record, as for a search without a
    /// limit.
    fn keeps_every_match(&self) -> bool {
        self.kept.as_ref().is_none_or(Kept::keeps_every_match)
    }

    /// Whether the request was stopped or the scan passed its time limit:
    /// a relaxed load and a count, cheap enough for every candidate.
    fn stopped(&mut self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.time_limit.passed()
    }

    /// Tests `count` candidate names with `passes` ([`NamePass`]) and gives
    /// those that pass. Helper threads join only a pass of
    /// [`PARALLEL_NAMES_MIN`] candidates or more, whose test is `costly`
    /// (some matcher costs 3 or more, [`Check::cost`]): a plain word's test
    /// costs less than the thread that would run it.
    fn test_names(
        &mut self,
        count: usize,
        costly: bool,
        passes: impl Fn(usize, &mut Scratch) -> bool + Sync,
    ) -> Slots {
        let lease = if costly && count >= PARALLEL_NAMES_MIN {
            Lease::take(self.helpers)
        } else {
            Lease(0)
        };
        let pass = NamePass {
            stop: self.stop,
            helpers: lease.0,
            chunk_words: CHUNK_WORDS,
        };
        pass.run(count, &mut self.time_limit, passes)
    }

    /// The entries below `root` that can match: every one, or those down to
    /// the depth the query allows.
    fn below(&self, root: EntryIdx) -> SubtreeWalk<'i> {
        match self.deepest {
            Some(deepest) => self.index.subtree_to_depth(root, deepest),
            None => self.index.subtree_entries(root),
        }
    }

    /// Whether a clause of the query is a lone `parent:` for `folder`, so
    /// every match is directly in it.
    fn finds_only_children_of(&mut self, folder: EntryIdx) -> bool {
        let Some(paths) = &mut self.query_paths else {
            return false;
        };
        if paths
            .folder_path_into(self.index, folder, &mut self.path)
            .is_none()
        {
            return false;
        }
        self.query.clauses.iter().any(|clause| {
            matches!(
                clause.terms.as_slice(),
                [CompiledTerm { negated: false, check: Check::Parent(parent), .. }]
                    if *parent == self.path
            )
        })
    }

    /// Keeps entry `idx` as a candidate if it passes every clause. Returns
    /// `false`, and tests nothing, once [`Self::stopped`], so a loop
    /// over entries ends without a stop check of its own. A walk for a query
    /// with component or path clauses sets `READS_PATH`, so the path tests
    /// are inlined into it; with it unset, a candidate calls them when the
    /// query has them, and the walk stays small for every other query.
    fn visit<const READS_PATH: bool>(&mut self, idx: EntryIdx, scope: &[EntryIdx]) -> bool {
        if self.stopped() {
            return false;
        }
        if self.evaluate::<READS_PATH>(idx, scope).is_some() {
            self.keep(idx, None);
        }
        true
    }

    /// [`Self::visit`] of entry `idx`, which bears name `id`, so a match
    /// does not load its name again. With `TESTS` unset, the caller knows
    /// that the entry matches, and it is kept untested, also past the time
    /// limit, which stops tests and not the matches they found.
    #[inline]
    fn visit_named<const READS_PATH: bool, const TESTS: bool>(
        &mut self,
        idx: EntryIdx,
        id: NameId,
        scope: &[EntryIdx],
    ) -> bool {
        let stopped = if TESTS {
            self.stopped()
        } else {
            self.stop.load(Ordering::Relaxed)
        };
        if stopped {
            return false;
        }
        if !TESTS || self.evaluate::<READS_PATH>(idx, scope).is_some() {
            self.keep(idx, Some(id));
        }
        true
    }

    /// Keeps match `idx`, which bears name `id` when the caller holds it.
    #[inline]
    fn keep(&mut self, idx: EntryIdx, id: Option<NameId>) {
        match &mut self.kept {
            Some(kept) => kept.add(self.index, idx, id, &mut self.records),
            None => self.records.push(SortRecord::new(idx)),
        }
    }

    /// The direction of the sort when [`find_matches`] keeps the matches for
    /// a limited page sorted by name, which a walk of the names in key order
    /// fills ([`Self::keep_ordered`]).
    fn limited_name_sort(&self) -> Option<SortDir> {
        self.kept
            .as_ref()
            .filter(|kept| kept.sort.key == SortKey::Name && !kept.keeps_every_match())
            .map(|kept| kept.sort.dir)
    }

    /// Keeps the records of a limited page sorted by name whose matches are
    /// every live entry, but the root and lost+found, that bears one of
    /// `names`, which come in the order of their keys: the entries of each
    /// name, until the records fill the limit and hold every entry whose
    /// keys equal the last one's. `matched` is every match. It tests no
    /// entry, so only a stopped request ends it, not the time limit.
    fn keep_ordered(&mut self, names: impl Iterator<Item = (u32, NameId)>, matched: Matched) {
        let index = self.index;
        let limit = (self.kept.as_ref())
            .expect("a sort by name keeps its matches")
            .limit;
        let mut last = None;
        for (key, id) in names {
            if (self.records.len() >= limit && last != Some(key))
                || self.stop.load(Ordering::Relaxed)
            {
                break;
            }
            let kept = self
                .kept
                .as_mut()
                .expect("a sort by name keeps its matches");
            let synthetic = index.name_may_be_synthetic(id);
            for idx in index.name_chain(id) {
                if !(synthetic && index.is_synthetic(idx)) {
                    let record = kept.found(index, idx, Some(id));
                    self.records
                        .push(record.expect("a sort by name keys each match"));
                }
            }
            last = Some(key);
        }
        self.kept
            .as_mut()
            .expect("a sort by name keeps its matches")
            .matched = matched;
    }

    /// Keeps the matches of a search, sorted by name for a limited page,
    /// that the names alone decide: every entry that bears one of `names`.
    /// One pass over every slot sets the bit of each match, which reads no
    /// key, and the records come from the first names in the order of their
    /// keys ([`Self::keep_ordered`]), so only the page's entries are
    /// keyed. Returns `false`, keeping nothing, when the names hold at most
    /// one entry in [`SLOT_PASS_SHARE`] of the volume: then a visit of each
    /// entry through its name's chain costs less than the pass.
    fn keep_named(&mut self, names: &[NameId], dir: SortDir) -> bool {
        let index = self.index;
        let Some(named) = slot_pass(index, names) else {
            return false;
        };
        let mut matched = Slots::new(index.slot_count());
        for (idx, _) in named_slots(index, &named) {
            matched.insert(idx);
        }
        let descending = dir == SortDir::Desc;
        let kept = self
            .kept
            .as_mut()
            .expect("a sort by name keeps its matches");
        if kept.limit == 0 {
            // A search for no row, as for the totals, orders no name.
            kept.matched = Matched::Slots(matched);
        } else if names.len() * NAME_WALK_SHARE >= index.name_pairs().len() {
            let in_order = index.names_by_key(descending);
            self.keep_ordered(
                in_order.filter(|&(_, id)| named.contains(id)),
                Matched::Slots(matched),
            );
        } else {
            let mut in_order: Vec<(u32, NameId)> = names
                .iter()
                .map(|&id| (index.name_key_of(id), id))
                .collect();
            in_order.sort_unstable();
            if descending {
                in_order.reverse();
            }
            self.keep_ordered(in_order.into_iter(), Matched::Slots(matched));
        }
        true
    }

    /// Visits, each once, the candidates of the [`Check::Component`] at
    /// `bit`: the entries whose name contains its `needle`, and every entry
    /// below one whose name passes it. Returns `false` when they pass a
    /// [`COMPONENT_WALK_SHARE`] of the volume, with some visited. A walk
    /// that stops ([`Self::stopped`]) ends there and returns `true`, so the
    /// scan keeps what it found.
    fn visit_components(&mut self, bit: u8, needle: &[u8], scope: &[EntryIdx]) -> bool {
        let index = self.index;
        let query = self.query;
        let most = index.len() / COMPONENT_WALK_SHARE;
        let (names, mut visited) = names_containing(index, &[needle], most);
        if visited > most {
            return false;
        }
        let term = &query.components[usize::from(bit)];
        for idx in names.iter().flat_map(|&id| index.name_chain(id)) {
            if index.is_synthetic(idx) {
                continue;
            }
            let bits = self
                .component_bits
                .as_mut()
                .expect("a component literal is a component term's");
            let code_points = &mut self.scratch.code_points;
            let above = bits.parent_bits(index, idx, |text, first| {
                query.component_bits(text, first, code_points)
            });
            // Without a path nothing matches, and the folder above that
            // passes the term is walked, which visits this entry. So each
            // entry is visited once, and no loop in the parent links, which
            // has no path, is walked.
            if above.is_none_or(|above| above & (1 << bit) != 0) {
                continue;
            }
            if !self.visit::<true>(idx, scope) {
                return true;
            }
            // An entry that the parent links make a parent is walked
            // through as a folder is, so this does not ask which it is.
            if term.matches(index.folded_name(idx), &mut self.scratch.code_points) {
                for below in self.below(idx) {
                    visited += 1;
                    if visited > most {
                        return false;
                    }
                    if !index.is_synthetic(below) && !self.visit::<true>(below, scope) {
                        return true;
                    }
                }
            }
        }
        true
    }

    /// Visits, each once, the entries whose full path can pass `term`: those
    /// whose name contains one of its `needles`, everything below them, and
    /// everything below a link target that a path through the link can pass
    /// it at without a needle in a real name. Returns `false` when they pass
    /// a [`COMPONENT_WALK_SHARE`] of the volume, with some visited. A walk
    /// that stops ([`Self::stopped`]) ends there and returns `true`, so the
    /// scan keeps what it found.
    fn visit_path_candidates(
        &mut self,
        term: &CompiledTerm,
        needles: &[Vec<u8>],
        scope: &[EntryIdx],
    ) -> bool {
        let index = self.index;
        let most = index.len() / COMPONENT_WALK_SHARE;
        let (names, named) = names_containing(index, needles, most);
        if named > most {
            return false;
        }
        let mut roots: Vec<EntryIdx> = names
            .iter()
            .flat_map(|&id| index.name_chain(id))
            .filter(|&idx| !index.is_synthetic(idx))
            .collect();
        if let (Some(through), Check::Text(_, matcher), Some(paths)) =
            (&term.through, &term.check, &self.query_paths)
        {
            roots.extend(paths.targets().filter_map(|(folder, target)| {
                needles
                    .iter()
                    .any(|needle| through.needs_target(target, matcher, needle))
                    .then_some(folder)
            }));
        }
        // Nested name matches and link targets can reach the same entry.
        // Deduplicate before evaluating it, with a bit for each slot, and
        // bound the speculative walk as the component walk does before
        // falling back to the full scan.
        let mut visited = Slots::new(index.slot_count());
        let mut walked = 0;
        for root in roots {
            if visited.contains(root) {
                continue;
            }
            if root != index.root()
                && self
                    .query_paths
                    .as_mut()
                    .expect("a path candidate reads paths")
                    .full_path_into(index, root, &mut self.path)
                    .is_none()
            {
                continue;
            }
            for idx in std::iter::once(root).chain(self.below(root)) {
                walked += 1;
                if walked > most {
                    return false;
                }
                if visited.insert(idx)
                    && !index.is_synthetic(idx)
                    && !self.visit::<true>(idx, scope)
                {
                    return true;
                }
            }
        }
        true
    }

    /// Whether entry `idx` passes every clause that is left to test of it,
    /// below a folder of `scope` when it holds any, and the request sees it.
    fn evaluate<const READS_PATH: bool>(
        &mut self,
        idx: EntryIdx,
        scope: &[EntryIdx],
    ) -> Option<()> {
        let index = self.index;
        let query = self.query;
        let mut subject = Subject {
            index,
            idx,
            // The precomputed folded name serves a case-insensitive query.
            form: if query.match_case {
                NameForm::Raw
            } else {
                NameForm::Folded
            },
            components: None,
            path: None,
            path_length: None,
            folder_sizes_at_least: index.folder_sizes_at_least(),
            seen_by: self.seen_by,
        };
        for clause in &self.entry_clauses {
            if !clause.passes(&subject, None, &mut self.scratch) {
                return None;
            }
        }

        if !scope.is_empty() && !in_scope(index, idx, scope, &mut self.scope_memo) {
            return None;
        }

        // After the name tests, which reject most candidates of a full scan
        // first, so most never cost the read of their folder's descriptor;
        // before the path tests, so no hidden entry pays for its path.
        if !index.is_seen(idx, self.seen_by) {
            return None;
        }

        // An entry below lost+found has no full path, and `Reply` leaves it
        // out. Reject it here so it never takes one of the limit's rows: a
        // left-out row in a volume whose limit cut off later matches ends
        // the reply short, so `gozler -n 10 report` could print nothing
        // while the same query without `-n` prints the real matches. A
        // query that reads the path skips this: `ComponentBits::entry_bits`
        // and `DirPaths::full_path_into` below refuse every entry with no
        // full path. An entry whose parents loop, or are more than
        // `MAX_PATH_HOPS`, is not below lost+found, and counts as on an
        // index with no orphan; its page leaves it out.
        if self.component_bits.is_none() && self.query_paths.is_none() && self.is_orphan(idx) {
            return None;
        }

        if self.component_bits.is_some() || self.query_paths.is_some() {
            if READS_PATH {
                self.path_tests(&mut subject)?;
            } else {
                self.run_path_tests(&mut subject)?;
            }
        }
        Some(())
    }

    /// Whether entry `idx` is an orphan: below lost+found, or in or below a
    /// loop of folders. The first entry asked about walks those entries once
    /// into a bit for each slot, so each later one costs a bit, and an
    /// index with no orphan costs one load.
    #[inline]
    fn is_orphan(&mut self, idx: EntryIdx) -> bool {
        let index = self.index;
        index.has_orphans()
            && self
                .orphans
                .get_or_insert_with(|| {
                    let mut orphans = Slots::new(index.slot_count());
                    for orphan in index.orphans() {
                        orphans.insert(orphan);
                    }
                    orphans
                })
                .contains(idx)
    }

    /// [`Self::path_tests`] out of line, so [`Self::visit`] without
    /// `READS_PATH` stays small.
    #[inline(never)]
    fn run_path_tests<'s>(&'s mut self, subject: &mut Subject<'s>) -> Option<()> {
        self.path_tests(subject)
    }

    /// The component and path clauses of [`Self::evaluate`] for `subject`:
    /// `None` when it fails one or has no path. Only a query with a path term
    /// runs them. `subject` lives as long as the borrow of `self`, so it can
    /// hold `self.path`.
    #[inline(always)]
    fn path_tests<'s>(&'s mut self, subject: &mut Subject<'s>) -> Option<()> {
        let index = self.index;
        let query = self.query;
        let idx = subject.idx;
        let later = &query.clauses[query.component_clauses..];
        let (component_clauses, path_clauses) =
            later.split_at(query.path_clauses - query.component_clauses);
        let in_name = query.names_decide_path
            && path_clauses[0].passes_in_name(subject.name(), &mut self.scratch.code_points);
        if let Some(bits) = &mut self.component_bits {
            let code_points = &mut self.scratch.code_points;
            // An entry without a path matches no path test.
            if in_name {
                bits.parent_bits(index, idx, |text, first| {
                    query.component_bits(text, first, code_points)
                })?;
            } else {
                let found = bits.entry_bits(index, idx, |text, first| {
                    query.component_bits(text, first, code_points)
                })?;
                subject.components = Some(found);
                for clause in component_clauses {
                    if !clause.passes(subject, None, &mut self.scratch) {
                        return None;
                    }
                }
            }
        }

        // An ordered sequence already in the filename also occurs in its
        // full path. Component checks above have validated its ancestry, so
        // that case needs no path construction.
        let in_name = in_name
            || !query.names_decide_path
                && subject.components.is_some()
                && path_clauses.iter().all(|clause| {
                    clause.passes_in_name(subject.name(), &mut self.scratch.code_points)
                });
        if let Some(paths) = self.query_paths.as_mut().filter(|_| !in_name) {
            if let Some(facts) = &mut self.folder_facts {
                let found = facts.parent_facts(index, paths, idx, |path, folder| {
                    folder
                        .target
                        .is_none()
                        .then(|| PathFacts::of_folder(path_clauses, path))
                })?;
                // The full path decides an entry whose name holds a
                // separator, as a program that writes to the disk past
                // Windows can store one, and a link target, whose path
                // through the link the clauses test too.
                if let Some(found) = found
                    && !paths.is_target(idx)
                    && memchr::memchr(b'\\', subject.name()).is_none()
                {
                    return found.passes(path_clauses, subject.name()).then_some(());
                }
            }
            let path = paths.full_path_into(index, idx, &mut self.path)?;
            subject.path = Some(&self.path);
            subject.path_length = path.utf16_len;
            for clause in path_clauses {
                if !clause.passes(subject, path.target, &mut self.scratch) {
                    return None;
                }
            }
        }
        Some(())
    }
}

/// Tests entries of a volume one at a time, as a search tests its
/// candidates: how a result snapshot tells whether the entries that changed
/// since its search match now. It walks nothing, so a search's own scan
/// pays nothing for it.
pub(super) struct EntryTest<'q, 'i> {
    scan: Scan<'q, 'i>,
    /// The query matches nothing on the volume, as [`visit_candidates`]
    /// decides before it visits a candidate.
    matches_none: bool,
}

/// The stop of an [`EntryTest`], which tests too few entries to stop.
static NEVER_STOPPED: AtomicBool = AtomicBool::new(false);

impl<'q, 'i> EntryTest<'q, 'i> {
    /// Tests for `query` on `index`, the volume mounted at `mount_prefix`,
    /// the entries `seen_by` sees.
    pub(super) fn new(
        index: &'i VolumeIndex,
        mount_prefix: &str,
        query: &'q CompiledQuery,
        seen_by: &'i SeenBy,
    ) -> Self {
        let matches_none =
            query.has_empty_clause() || query.root_fails(&compared_root(query, mount_prefix));
        Self {
            scan: Scan::new(index, mount_prefix, query, seen_by, &NEVER_STOPPED),
            matches_none,
        }
    }

    /// Whether slot `idx` holds an entry that matches below a folder of
    /// `scope`, or anywhere on the volume when it holds none.
    pub(super) fn matches(&mut self, idx: EntryIdx, scope: &[EntryIdx]) -> bool {
        let index = self.scan.index;
        !self.matches_none
            && index.is_live(idx)
            && !index.is_synthetic(idx)
            && self.scan.evaluate::<false>(idx, scope).is_some()
    }
}

/// The extension of an entry: what follows the last `.` of a file's name, or
/// `None` for a name without a dot and for every folder, as in Everything,
/// so `ext:d` does not find a folder named `conf.d`. `ext:` matches it, and
/// the Extension column prints it.
pub fn extension(name: &[u8], is_dir: bool) -> Option<&[u8]> {
    if is_dir {
        return None;
    }
    let dot = name.iter().rposition(|&b| b == b'.')?;
    Some(&name[dot + 1..])
}

/// Is `node` a descendant of one of `roots`, of which none lies in another?
/// Memoized parent walk; each step compares the folder with every root.
pub(super) fn in_scope(
    index: &VolumeIndex,
    node: EntryIdx,
    roots: &[EntryIdx],
    memo: &mut FxHashMap<EntryIdx, bool>,
) -> bool {
    // A scope excludes the folder itself (es: descendants only), and no
    // root lies below another.
    if roots.contains(&node) {
        return false;
    }
    // Mirrors `VolumeIndex::path_of`: directory depths under 32 stay on the
    // stack, so the per-candidate ancestry walk doesn't heap-allocate.
    let mut chain: SmallVec<[EntryIdx; 32]> = SmallVec::new();
    // The walk starts at the parent, so only folders are memoized: each entry
    // is asked about once, and memoizing it too would grow the memo by every
    // match.
    let mut cur = index.entry(node).parent();
    let verdict = loop {
        if roots.contains(&cur) {
            break true;
        }
        if cur == crate::types::NIL {
            break false;
        }
        if let Some(&v) = memo.get(&cur) {
            break v;
        }
        chain.push(cur);
        cur = index.entry(cur).parent();
        if chain.len() > 4096 {
            break false; // cycle guard
        }
    };
    for e in chain {
        memo.insert(e, verdict);
    }
    verdict
}

/// How [`find_matches`] keeps the matches its scan finds: the record of
/// each, keyed at once when the entry alone gives its keys. A limited search
/// keeps only the records that can be among its first `limit` rows, and from
/// its first dropped record on, the slot of each match. The slots count and
/// sum every match, so the other matches need no record, no sort and no test
/// that they still live.
struct Kept<'s> {
    /// What the request sees, which decides what a match's keys may read.
    seen_by: &'s SeenBy,
    /// [`Matched::Records`] while the records hold every match, so a search
    /// that keeps them all allocates no bit for each slot of the volume, and
    /// from the first dropped match on, the slot of every match. A walk that
    /// gives up clears the records, and the scan after it visits its matches
    /// again: as slots they set their bits again, and as records they are
    /// kept again, so each counts once.
    matched: Matched,
    sort: SortSpec,
    /// How many records the rows take, or `usize::MAX` for every one.
    limit: usize,
    /// One past the keys of the `limit`-th record kept so far: a match whose
    /// keys are not below it is not among the rows.
    cut: u128,
    /// How many records are kept before the cut is lowered again.
    room: usize,
    /// The last match's name and its name key: a walk of the same-name
    /// chains finds the entries of one name one after the other, so it
    /// reads each name's key once.
    name: Option<(NameId, u32)>,
}

impl<'s> Kept<'s> {
    /// Keeps the matches for the first `limit` rows in the order of `sort`,
    /// or for every row with no limit, as `seen_by` sees them.
    fn new(sort: SortSpec, limit: Option<u32>, seen_by: &'s SeenBy) -> Self {
        // A path's or an extension's keys rank each match among the others,
        // so [`rank_records`] sets them once every match is found, and every
        // match is kept.
        let limit = match sort.key {
            SortKey::Path | SortKey::Extension => None,
            _ => limit.map(|n| n as usize),
        };
        Self {
            seen_by,
            matched: Matched::Records,
            sort,
            limit: limit.unwrap_or(usize::MAX),
            cut: if limit == Some(0) { 0 } else { u128::MAX },
            room: limit.map_or(usize::MAX, |n| n.saturating_mul(2)),
            name: None,
        }
    }

    fn keeps_every_match(&self) -> bool {
        self.room == usize::MAX
    }

    /// Keeps match `idx`, which bears name `id` when the caller holds it, in
    /// `records` when it can be among the rows.
    #[inline]
    fn add(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        id: Option<NameId>,
        records: &mut Vec<SortRecord>,
    ) {
        // A search for no row, as for the totals, keys no match.
        if self.cut == 0 {
            self.matched(index, records).insert(idx);
            return;
        }
        let Some(record) = self.found(index, idx, id) else {
            records.push(SortRecord::new(idx));
            return;
        };
        if record.keys() < self.cut {
            if let Matched::Slots(matched) = &mut self.matched {
                matched.insert(idx);
            }
            records.push(record);
            if records.len() == self.room {
                self.lower_cut(index, records);
            }
        } else {
            self.matched(index, records).insert(idx);
        }
    }

    /// The slots of the matches, made from `records` before the first match
    /// is dropped, while they hold every match.
    fn matched(&mut self, index: &VolumeIndex, records: &[SortRecord]) -> &mut Slots {
        if let Matched::Records = self.matched {
            let mut slots = Slots::new(index.slot_count());
            for record in records {
                slots.insert(record.idx());
            }
            self.matched = Matched::Slots(slots);
        }
        let Matched::Slots(slots) = &mut self.matched else {
            unreachable!("only a walk in name order matches every entry, and it adds no match");
        };
        slots
    }

    /// The record of match `idx`, which bears name `id` when the caller
    /// holds it, keyed under the sort, as the request may read it, when the
    /// entry alone gives its keys; `None` for a path or an extension sort.
    #[inline]
    fn found(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        id: Option<NameId>,
    ) -> Option<SortRecord> {
        let entry = index.entry(idx);
        let seen_by = self.seen_by;
        let writes = || index.writes().of_entry(index, idx, seen_by);
        let value = match self.sort.key {
            SortKey::Path | SortKey::Extension => return None,
            SortKey::Name => KeyValue::Name(self.name_key(index, idx, id)),
            SortKey::Size => KeyValue::Size(entry.size()),
            SortKey::DateModified => KeyValue::DateModified(entry.mtime()),
            SortKey::DateCreated => KeyValue::DateCreated(entry.created()),
            SortKey::Files | SortKey::Folders => KeyValue::Count(
                entry
                    .counts()
                    .and_then(|counts| counts.for_sort(self.sort.key)),
            ),
            SortKey::Writes => KeyValue::Writes(writes().map(|values| values.writes.into())),
            SortKey::Written => KeyValue::Written(
                writes().and_then(|values| Written::of(values.written, values.marks).known()),
            ),
        };
        let name_key = self.name_key(index, idx, id);
        Some(SortRecord::keyed(
            primary_key(self.sort.dir, value),
            name_key,
            idx,
        ))
    }

    /// [`VolumeIndex::name_key`] of `idx`, which bears name `id` when the
    /// caller holds it.
    #[inline]
    fn name_key(&mut self, index: &VolumeIndex, idx: EntryIdx, id: Option<NameId>) -> u32 {
        let id = id.unwrap_or_else(|| index.name_id(idx));
        match self.name {
            Some((last, key)) if last == id => key,
            _ => {
                let key = index.name_key_of(id);
                self.name = Some((id, key));
                key
            }
        }
    }

    /// Lowers the cut to one past the keys of the `limit`-th record, and
    /// keeps the records below it: the first `limit`, and every other with
    /// the keys of the last, which only [`order_ties`] puts in order.
    fn lower_cut(&mut self, index: &VolumeIndex, records: &mut Vec<SortRecord>) {
        self.matched(index, records);
        let (_, last, _) = records.select_nth_unstable(self.limit - 1);
        let cut = last.keys() + 1;
        records.retain(|record| record.keys() < cut);
        self.cut = cut;
        // A run of equal keys stays whole however long it is; room for twice
        // the records kept keeps the work per match constant.
        self.room = self.room.max(2 * records.len());
    }
}

/// Sets the keys of `records` under a path or an extension sort, whose keys
/// rank each match among the others ([`primary_key`]); [`Kept`] keys every
/// other sort's records as they are found. Returns the folders of a path
/// sort's records, whose ranks [`Matches::order`] computes without the
/// index: until then, each record's primary key holds its folder's place in
/// that table. A path sort copies the folder of every record, because
/// [`folder_ranks`] ranks every copied folder at once.
fn rank_records(
    index: &VolumeIndex,
    records: &mut [SortRecord],
    (mut folders, mut names): (FolderCopy, ResultNames),
    sort: SortSpec,
) -> Option<ResultNames> {
    let extensions = match sort.key {
        SortKey::Path => FxHashMap::default(),
        SortKey::Extension => extension_ranks(index, records),
        _ => return None,
    };
    for record in records.iter_mut() {
        let idx = record.idx();
        let name_key = index.name_key(idx);
        if matches!(sort.key, SortKey::Path) {
            // A record without a path is left out of the page, so any rank
            // serves it: the first folder's.
            let folder = folders.entry_folder(index, idx, &mut names);
            let place = folder.map_or(0, |f| f.index() as u64);
            *record = SortRecord::keyed(place, name_key, idx);
        } else {
            let value = KeyValue::Extension(extensions[&folded_extension(index, idx)]);
            *record = SortRecord::keyed(primary_key(sort.dir, value), name_key, idx);
        }
    }
    matches!(sort.key, SortKey::Path).then_some(names)
}

/// The place of each distinct folded extension of `records`' entries in the
/// order [`compare`] gives them, `None` first.
fn extension_ranks<'i>(
    index: &'i VolumeIndex,
    records: &[SortRecord],
) -> FxHashMap<Option<&'i [u8]>, u32> {
    let mut ranks: FxHashMap<Option<&[u8]>, u32> = FxHashMap::default();
    for r in records {
        ranks.entry(folded_extension(index, r.idx())).or_insert(0);
    }
    let mut distinct: Vec<Option<&[u8]>> = ranks.keys().copied().collect();
    distinct.sort_unstable();
    for (rank, extension) in distinct.into_iter().enumerate() {
        ranks.insert(extension, rank as u32);
    }
    ranks
}

/// Folding keeps every `.` where it is, so the extension of the folded name
/// is the folded extension.
fn folded_extension(index: &VolumeIndex, idx: EntryIdx) -> Option<&[u8]> {
    extension(index.folded_name(idx), index.entry(idx).is_dir())
}

/// Orders each run of records with equal keys in `records`, which are sorted
/// by their keys, with [`compare`], which reads the names, the file IDs,
/// the parents and the sizes from the index.
fn order_ties(index: &VolumeIndex, sort: SortSpec, records: &mut [SortRecord]) {
    use rayon::iter::ParallelIterator;
    use rayon::slice::ParallelSliceMut;
    let ranked = |record| Ranked {
        index,
        sort,
        record,
    };
    records
        .par_chunk_by_mut(|a, b| a.keys() == b.keys())
        .for_each(|run| {
            if run.len() > 1 {
                run.sort_unstable_by(|&a, &b| compare(sort, &ranked(a), &ranked(b)));
            }
        });
}

/// A record as the result order reads it: straight from the index, so a
/// tie-break key is loaded only when a comparison reaches it.
struct Ranked<'a> {
    index: &'a VolumeIndex,
    sort: SortSpec,
    record: SortRecord,
}

impl Ranked<'_> {
    fn entry(&self) -> EntryView<'_> {
        self.index.entry(self.record.idx())
    }
}

impl OrderFields for Ranked<'_> {
    fn is_dir(&self) -> bool {
        self.entry().is_dir()
    }
    fn folder_rank(&self) -> u32 {
        packed_folder_rank(self.sort.dir, self.record.primary())
    }
    fn folded_name(&self) -> &[u8] {
        self.index.folded_name(self.record.idx())
    }
    fn size(&self) -> Option<u64> {
        self.entry().size()
    }
    fn mtime(&self) -> Option<i64> {
        self.entry().mtime()
    }
    fn created(&self) -> Option<i64> {
        self.entry().created()
    }
    fn count(&self, _: SortKey) -> Option<u32> {
        known_value(self.sort.dir, self.record.primary()).map(|count| count as u32)
    }
    // A record of a sort by writes holds the value its request may read in
    // its primary key, and the other sorts read neither.
    fn writes(&self) -> Option<u64> {
        known_value(self.sort.dir, self.record.primary())
    }
    fn written(&self) -> Option<u64> {
        known_value(self.sort.dir, self.record.primary())
    }
    fn volume(&self) -> &[u8] {
        b"" // one volume per query run
    }
    fn frn(&self) -> Frn {
        self.entry().frn()
    }
    fn parent_frn(&self) -> Frn {
        self.index.entry(self.entry().parent()).frn()
    }
    fn name(&self) -> &[u8] {
        self.index.entry(self.record.idx()).name()
    }
}

/// Resolves a scope folder path (WTF-8, no volume prefix) to its entry,
/// walking components from the volume root: case-insensitively via the folded
/// directory index, or case-sensitively against raw names when `match_case`. Returns `None`
/// if any component is missing.
pub fn resolve_scope(index: &VolumeIndex, path: &[u8], match_case: bool) -> Option<EntryIdx> {
    let components: Vec<&[u8]> = path
        .split(|&b| b == b'\\' || b == b'/')
        .filter(|c| !c.is_empty())
        .collect();
    if components.is_empty() {
        return Some(index.root());
    }

    // Common case: walk the persistent directory index, O(components). It is
    // keyed by folded name, so it serves case-insensitive scopes directly with
    // no per-query scan of the volume.
    if !match_case {
        let mut cur = index.root();
        for comp in components {
            cur = index.child_dir(cur, comp)?;
        }
        return Some(cur);
    }

    // Case-sensitive scopes are rare (the persistent index is folded), so we do
    // not build a whole-volume raw-name map (one key Vec per directory) per
    // query. Walk each component through its folder's child chain, comparing
    // raw names directly (no allocation), stopping at the first matching
    // sibling. Each folder on the path is read once, so a whole path costs at
    // most one pass over the volume, however many components it has. NOTE: do
    // not reuse the folded `child_dir` walk with a post-hoc raw-name check:
    // `dir_children` keeps a single entry per (parent, folded name), so it
    // cannot represent case-variant siblings and would miss a legitimately
    // case-matching sibling that folding collapsed.
    let mut cur = index.root();
    for comp in components {
        cur = index.children(cur).find(|&idx| {
            let e = index.entry(idx);
            !index.is_synthetic(idx) && e.is_dir() && e.name() == comp
        })?;
    }
    Some(cur)
}

#[cfg(all(test, windows))]
mod optimizations;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attributes::Attributes;
    use crate::index::settle::Batch;
    use crate::index::{NTFS_ROOT_FRN, VolumeIndex};
    use crate::query::parse::{
        Clause, FolderChoice, ParseOptions, Term, TermMatch, parse_query, parse_query_with,
    };
    use crate::query::rows::{QueryOutcome, Reply, VolumeRows, run_query};
    use crate::types::{Frn, SortDir};
    use crate::usn::record::{
        FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE,
        USN_REASON_RENAME_NEW_NAME,
    };

    fn compiled(query: &str) -> CompiledQuery {
        CompiledQuery::new(&parse_query(query).unwrap()).unwrap()
    }

    fn frn(rec: u64) -> Frn {
        Frn::ntfs(rec, 1)
    }

    fn enum_rec(f: Frn, parent: Frn, name: &str, is_dir: bool) -> ParsedUsnRecord {
        ParsedUsnRecord {
            frn: f,
            parent_frn: parent,
            reason: USN_REASON_FILE_CREATE,
            attributes: if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 },
            name: name.as_bytes().to_vec(),
            time: 0,
        }
    }

    /// Builds: docs/ (100), docs/sub/ (101), docs/sub/Report.PDF (102, 4KB),
    /// docs/notes.txt (103, 200B), photo.JPG (104, 2MB) at root.
    fn sample_index() -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let root = NTFS_ROOT_FRN;
        for r in [
            enum_rec(frn(100), root, "docs", true),
            enum_rec(frn(101), frn(100), "sub", true),
            enum_rec(frn(102), frn(101), "Report.PDF", false),
            enum_rec(frn(103), frn(100), "notes.txt", false),
            enum_rec(frn(104), root, "photo.JPG", false),
        ] {
            idx.insert_enum(&r);
        }
        // Enrich sizes via the layout path.
        set_size(&mut idx, frn(102), 4096);
        set_size(&mut idx, frn(103), 200);
        set_size(&mut idx, frn(104), 2 * 1024 * 1024);
        idx
    }

    /// The pass over the names finds each name that holds the needle once,
    /// however often it holds it, in id order, and still finds the name
    /// right after a match: what testing every name finds. Resuming one
    /// byte too far, or galloping past a name, hides it.
    #[test]
    fn the_name_pass_finds_each_matching_name_once() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let names = ["eee.txt", "x", "be", "ee", "zzz", "eabc", "the end", "e"];
        for (i, name) in names.iter().enumerate() {
            idx.insert_enum(&enum_rec(frn(100 + i as u64), NTFS_ROOT_FRN, name, false));
        }
        let pairs = idx.name_pairs();
        let folded = |id: usize| idx.folded_name_of(id as NameId);
        for needle in [&b"e"[..], b"ee", b"zz", b"the end", b"q"] {
            let mut found = Vec::new();
            for_each_name_containing(&idx, needle, TermMatch::Anywhere, |id| {
                found.push(id);
                true
            });
            let every: Vec<NameId> = (0..pairs.len())
                .filter(|&id| memmem::find(folded(id), needle).is_some())
                .map(|id| id as NameId)
                .collect();
            assert_eq!(found, every, "{}", String::from_utf8_lossy(needle));
        }
    }

    /// A clause of several name terms or `ext:` values scans the names for
    /// one literal of each, and finds what testing every entry finds. A
    /// literal left out wrongly, such as one dropped as holding another it
    /// does not hold, would hide matches without any error. A query with no
    /// literal, whose name clauses are tested once for each distinct name,
    /// finds the same: over a name that two entries bear and a name that no
    /// entry bears since its file was removed, an entry added or lost by that
    /// pass would show here.
    #[test]
    fn a_union_prefilter_finds_what_testing_every_entry_finds() {
        let mut idx = sample_index();
        for (i, name) in ["report2.txt", "kernel32.dll", "x.jpg", "readme", "a1b2.txt"]
            .iter()
            .enumerate()
        {
            idx.insert_enum(&enum_rec(frn(500 + i as u64), frn(100), name, false));
        }
        idx.insert_enum(&enum_rec(frn(600), frn(101), "notes.txt", false));
        idx.insert_enum(&enum_rec(frn(601), frn(100), "gone9.txt", false));
        idx.apply_batch(&Batch::of(&[delete(frn(601))]));
        for (text, literals) in [
            ("report|notes", 2),
            ("*.pdf|*.jpg", 2),
            ("ext:pdf;jpg", 2),
            ("report|report2", 1),
            ("ext:pdf;jpg|kernel", 3),
            ("report|notes size:>1", 2),
            ("!report", 0),
            ("report|file:", 0),
            ("?????", 0),
            (r"regex:\d", 0),
            ("!report !notes", 0),
        ] {
            let query = compiled(text);
            assert_eq!(query.prefilter.len(), literals, "{text}");
            let never = AtomicBool::new(false);
            let seen = SeenBy::Everything;
            let mut every = Scan::new(&idx, r"C:\", &query, &seen, &never);
            for entry in idx.live_entries().filter(|&e| !idx.is_synthetic(e)) {
                every.visit::<false>(entry, &[]);
            }
            let sorted = |scan: Scan<'_, '_>| {
                let mut entries: Vec<_> = scan.records.iter().map(|r| r.idx()).collect();
                entries.sort_unstable();
                entries
            };
            let found = sorted(scan(&idx, r"C:\", &query, None, &seen, &never));
            assert_eq!(found, sorted(every), "{text}");
            assert!(!found.is_empty() || literals == 0, "{text}");
        }
    }

    /// A search ignores accents in names, in the query, in a regular
    /// expression and in a `-path` folder, and of two folders that only accents tell apart, the one
    /// spelled as typed is the scope. One fold left keeping accents where
    /// the index drops them would find no accented name at all.
    #[test]
    fn a_search_ignores_accents_and_a_scope_prefers_the_typed_spelling() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "Café", true),
            enum_rec(frn(101), frn(100), "Résumé.pdf", false),
            enum_rec(frn(102), NTFS_ROOT_FRN, "Cafe", true),
            enum_rec(frn(103), frn(102), "resume.txt", false),
        ] {
            idx.insert_enum(&r);
        }
        for query in ["résume", r"regex:^r.sumé\."] {
            let mut found = paths_under(&idx, r"C:\", query, None);
            found.sort();
            assert_eq!(
                found,
                [r"C:\Cafe\resume.txt", r"C:\Café\Résumé.pdf"],
                "{query}"
            );
        }
        assert_eq!(
            paths_under(&idx, r"C:\", "resume", Some(r"C:\CAFÉ")),
            [r"C:\Café\Résumé.pdf"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", "resume", Some(r"C:\cafe")),
            [r"C:\Cafe\resume.txt"]
        );
    }

    proptest! {
        /// A name `regex:` scans the names for what its matches start with
        /// or hold, and finds what testing every entry finds: over letters
        /// with case and accent spellings, alternations, classes, optional
        /// and repeated parts and anchors. A literal folded or cut wrongly
        /// would hide matches without any error.
        #[test]
        fn a_regex_prefilter_finds_what_testing_every_entry_finds(
            names in prop::collection::vec("[aAbKkéÉßs.0-9]{1,6}", 1..12),
            pattern in prop::collection::vec(
                prop::sample::select(vec![
                    "a", "b", "k", "K", "é", "É", "e", "ß", "ss", "s", r"\.", ".", "^", "$",
                    "(a|b)", "(é|k)", "[ab]", "[éK]", "a?", "b*", "k+", "(?:ss|ß)", r"\d",
                    "kab", "(kab|ssa)",
                ]),
                1..5,
            ),
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, name) in names.iter().enumerate() {
                idx.insert_enum(&enum_rec(frn(100 + i as u64), NTFS_ROOT_FRN, name, false));
            }
            let Ok(parsed) = parse_query(&format!("regex:{}", pattern.concat())) else {
                return Ok(());
            };
            let Ok(query) = CompiledQuery::new(&parsed) else {
                return Ok(());
            };
            let never = AtomicBool::new(false);
            let seen = SeenBy::Everything;
            let mut every = Scan::new(&idx, r"C:\", &query, &seen, &never);
            for entry in idx.live_entries().filter(|&e| !idx.is_synthetic(e)) {
                every.visit::<false>(entry, &[]);
            }
            let sorted = |scan: Scan<'_, '_>| {
                let mut entries: Vec<_> = scan.records.iter().map(|r| r.idx()).collect();
                entries.sort_unstable();
                entries
            };
            let found = sorted(scan(&idx, r"C:\", &query, None, &seen, &never));
            prop_assert_eq!(found, sorted(every));
        }

        /// Every text a `regex:` matches holds its [`Need`], and its folded
        /// form holds one of the need's needles, so turning a text away
        /// before the pattern runs, or scanning the names for the needles,
        /// hides no match. Both sides of the test above test the need, so
        /// only this one sees a piece the text does not hold. The names
        /// hold letters whose case spellings fold to another letter (the
        /// Kelvin sign, the long s, sharp s, dotted and dotless i), a
        /// ligature, accents precomposed and not, modifier letters and
        /// Hangul.
        #[test]
        fn a_regex_matches_only_text_that_holds_its_need(
            name in "[aAbkKsSiIıİ\u{212A}\u{17F}ßẞéÉ\u{301}ﬁᴬª가각x_0-9]{0,10}",
            pattern in prop::collection::vec(
                prop::sample::select(vec![
                    "a", "k", "K", "s", "ss", "ß", "ẞ", "i", "ı", "İ", "é", "e\u{301}", "fi",
                    "ﬁ", "가", "\u{212A}", "\u{17F}", "x_", "abc", "kab", r"\d", "[0-9]+", "[ab]",
                    "[kK]", ".", "a?", "(ab|ks)", "(?:ss|ß)", "k+", "^", "$", r"\b", "(?-i)K",
                    "(?i)k",
                ]),
                1..6,
            ),
            match_case: bool,
        ) {
            let Ok(Check::Text(_, Matcher::Regex { regex, need })) =
                Check::new(&Test::NameRegex(pattern.concat()), match_case)
            else {
                return Ok(());
            };
            let folded = fold_accents(name.as_bytes());
            let text = if match_case { name.as_bytes() } else { folded.as_slice() };
            if let Some(need) = need.filter(|_| regex.is_match(text)) {
                prop_assert!(need.holds(text), "{:?} {:?}", pattern.concat(), name);
                if let Some(needles) = need.needles() {
                    prop_assert!(
                        needles.iter().any(|n| memmem::find(&folded, n).is_some()),
                        "{:?} {:?}",
                        pattern.concat(),
                        name
                    );
                }
            }
        }
    }

    /// A case-sensitive scope follows the exact names down the child chains:
    /// a sibling that differs only by case is another folder, which the
    /// folded folder index cannot tell apart, and a file is no folder.
    #[test]
    fn a_case_sensitive_scope_takes_the_exact_names() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "Docs", true),
            enum_rec(frn(101), NTFS_ROOT_FRN, "docs", true),
            enum_rec(frn(102), frn(100), "Sub", true),
            enum_rec(frn(103), frn(101), "sub", true),
            enum_rec(frn(104), frn(101), "file", false),
        ] {
            idx.insert_enum(&r);
        }
        let exact = |path: &[u8]| resolve_scope(&idx, path, true);
        assert_eq!(exact(b"Docs"), idx.head_of(frn(100)));
        assert_eq!(exact(br"docs/sub"), idx.head_of(frn(103)));
        assert_eq!(exact(br"Docs\sub"), None);
        assert_eq!(exact(br"docs\file"), None);
    }

    /// An orphan: a real file whose parent was never seen, so the parent is a
    /// placeholder under lost+found and the file has no presentable path.
    /// Reachable whenever a genuine gap exists (journal wrap, missed parent
    /// record, FRN sequence mismatch), and densest during bootstrap and rescan,
    /// which are exactly the windows the server still queries.
    fn index_with_orphans() -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let root = NTFS_ROOT_FRN;
        // Two presentable hits.
        idx.insert_enum(&enum_rec(frn(100), root, "real1.log", false));
        idx.insert_enum(&enum_rec(frn(101), root, "real2.log", false));
        // Three orphans: parent 999 is never inserted, so it is synthesized as a
        // placeholder under lost+found and path_of on it is not Ok.
        for (f, n) in [
            (200, "ghost1.log"),
            (201, "ghost2.log"),
            (202, "ghost3.log"),
        ] {
            idx.insert_enum(&enum_rec(frn(f), frn(999), n, false));
        }
        idx
    }

    /// `total` and the page must count the same things.
    ///
    /// A reply leaves out a row whose folder has no full path. Orphans that
    /// the scan kept would take the limit's rows, and the volume would then
    /// run out of rows while its limit cut off the real matches, which ends
    /// the reply short: a limited query would return NOTHING for files that
    /// exist, while the unlimited one returns the 2 real matches.
    #[test]
    fn orphans_are_excluded_from_total_and_never_eat_the_page() {
        let idx = index_with_orphans();
        let parsed = compiled("log");

        let all = run_query(
            &idx,
            "",
            &parsed,
            None,
            SortSpec::default_for(SortKey::Name),
            None,
        );
        assert_eq!(all.rows.len(), 2, "only the presentable files are rows");
        assert_eq!(
            all.total, 2,
            "total must count what the page can actually return, not orphans"
        );

        // The failing case: a limit small enough that orphans would have filled it.
        for key in [SortKey::Name, SortKey::Path] {
            let page = run_query(&idx, "", &parsed, None, SortSpec::default_for(key), Some(3));
            assert_eq!(
                page.rows.len(),
                2,
                "{key:?}: a limited query must still return the real hits"
            );
            assert_eq!(
                page.total, 2,
                "{key:?}: total must not count dropped orphans"
            );
        }
    }

    /// A folder that a record put under its own subfolder is cut off from
    /// the root, and nothing goes under lost+found. Its files used to count,
    /// and to take the rows of a limited page that could not list them:
    /// `-n 1 x` printed nothing while `xother.txt` matched.
    #[test]
    fn a_loop_of_folders_is_neither_counted_nor_listed() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for record in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "a", true),
            enum_rec(frn(101), frn(100), "b", true),
            enum_rec(frn(102), frn(101), "xfile.txt", false),
            enum_rec(frn(103), NTFS_ROOT_FRN, "xother.txt", false),
            enum_rec(frn(100), frn(101), "a", true),
        ] {
            idx.insert_enum(&record);
        }
        let parsed = compiled("x");
        for key in [SortKey::Name, SortKey::Path] {
            let page = run_query(&idx, "", &parsed, None, SortSpec::default_for(key), Some(1));
            assert_eq!(page.rows.len(), 1, "{key:?}: the one file with a path");
            assert_eq!(page.total, 1, "{key:?}: the loop's file is not counted");
        }
    }

    fn set_size(idx: &mut VolumeIndex, f: Frn, size: u64) {
        use crate::layout::{LayoutFile, LayoutName};
        // Reuse the existing name/parent by reading them back.
        let head = idx.head_of(f).unwrap();
        let e = idx.entry(head);
        let name = e.name().to_vec();
        let parent_frn = idx.entry(e.parent()).frn();
        idx.insert_layout(&LayoutFile {
            frn: f,
            attributes: 0x20,
            size: Some(size),
            mtime_ft: Some(1000),
            created_ft: None,
            changed_ft: None,
            security: None,
            names: vec![LayoutName {
                parent_frn,
                name,
                dos_only: false,
            }],
        });
    }

    fn run(idx: &VolumeIndex, query: &str) -> Vec<String> {
        let parsed = compiled(query);
        let out = run_query(idx, "", &parsed, None, SortSpec::default(), None);
        texts(&out)
    }

    #[test]
    fn grouped_filters_and_unknown_metadata_match_the_index() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(frn(105), NTFS_ROOT_FRN, "unread.txt", false));
        assert_eq!(
            run(&idx, "<ext:*.txt !size:unknown>|ext:pdf"),
            ["docs\\notes.txt", "docs\\sub\\Report.PDF"]
        );
        assert_eq!(run(&idx, "file: size:unknown dm:unknown"), ["unread.txt"]);
        assert_eq!(run(&idx, "file: !<ext:txt|ext:pdf>"), ["photo.JPG"]);
    }

    #[test]
    fn lengths_use_raw_utf16_including_the_mount_prefix() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        idx.insert_enum(&enum_rec(frn(100), NTFS_ROOT_FRN, "İ😀", true));
        idx.insert_enum(&enum_rec(frn(101), frn(100), "x", false));
        assert_eq!(run(&idx, "namelen:3"), ["İ😀"]);
        assert_eq!(run(&idx, "name-length:2"), [] as [&str; 0]);
        assert_eq!(
            paths_under(&idx, r"C:\", "fullpathlen:8", None),
            ["C:\\İ😀\\x"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", "full-path-length:8 case:", None),
            ["C:\\İ😀\\x"]
        );
    }

    /// `empty:`, the child counts and `depth:` read the child chains and the
    /// parents. A folder a filtered user may not list has no count, so it is
    /// neither empty nor not empty for them: counting its hidden contents as
    /// none would call a full folder empty.
    #[test]
    fn child_counts_and_depth_read_the_tree() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(frn(105), frn(100), "empty", true));
        assert_eq!(run(&idx, "empty:"), ["docs\\empty"]);
        assert_eq!(
            run(&idx, "child-file-count:1 child-folder-count:2"),
            ["docs"]
        );
        assert_eq!(run(&idx, "depth:3"), ["docs\\sub\\Report.PDF"]);
        assert_eq!(run(&idx, "parents:1 folder:"), ["docs"]);
        idx.set_folder_descriptor(NTFS_ROOT_FRN, b"open");
        idx.set_folder_descriptor(frn(100), b"open");
        idx.set_folder_descriptor(frn(101), b"hidden");
        idx.set_folder_descriptor(frn(105), b"hidden");
        let seen_by = SeenBy::Filtered(idx.listable(&|descriptor| descriptor == b"open"));
        let found = |query: &str| {
            let never = AtomicBool::new(false);
            scan(&idx, "", &compiled(query), None, &seen_by, &never)
                .records
                .len()
        };
        assert_eq!(found("empty:"), 0);
        assert_eq!(found("!empty: folder:"), 1, "only docs has a count");
    }

    /// A walk below an entry stops at the depth a clause of one positive
    /// `depth:` term allows, so it must still reach every match at that
    /// depth: the scope walk, the path candidates of a scope that a link
    /// leads out of, whose target has its own depth, and the component walk
    /// of Match path, and a walk from the volume root. A negated `depth:`, or
    /// one beside another term, bounds nothing. The totals count what the
    /// rows show.
    #[test]
    fn a_depth_bound_walks_down_to_every_match_at_it() {
        let mut idx = docs_index();
        for r in [
            enum_rec(frn(104), frn(103), "lib", true),
            enum_rec(frn(105), frn(104), "deep", true),
            enum_rec(frn(206), frn(105), "x.rs", false),
            enum_rec(frn(106), NTFS_ROOT_FRN, "other", true),
        ] {
            idx.insert_enum(&r);
        }
        // Enough other entries that the path candidate walk and the
        // component walk finish instead of giving up for a scan.
        for n in 0..40 {
            idx.insert_enum(&enum_rec(
                frn(300 + n),
                frn(106),
                &format!("f{n}.txt"),
                false,
            ));
        }
        let repo = resolve_scope(&idx, b"repo", false).expect("repo exists");
        let found = |query: &CompiledQuery, scope: Option<&str>| {
            let sort = SortSpec::default_for(SortKey::Path);
            let out = run_query(&idx, r"C:\", query, scope, sort, None);
            assert_eq!(out.total, out.rows.len() as u64);
            let mut found = texts(&out);
            found.sort();
            found
        };
        for (text, expected) in [
            (
                "depth:3",
                &[
                    r"C:\repo\docs\guide.MD",
                    r"C:\repo\docs\readme.md",
                    r"C:\repo\src\lib",
                    r"C:\repo\src\main.cs",
                    r"C:\repo\src\readme.md",
                ][..],
            ),
            (
                "!depth:<=3",
                &[r"C:\repo\src\lib\deep", r"C:\repo\src\lib\deep\x.rs"],
            ),
            (
                "depth:<=2|x.rs",
                &[
                    r"C:\repo\docs",
                    r"C:\repo\readme.md",
                    r"C:\repo\src",
                    r"C:\repo\src\lib\deep\x.rs",
                ],
            ),
        ] {
            let query = compiled(text);
            assert_eq!(found(&query, Some(r"C:\repo")), expected, "{text}");
            let never = AtomicBool::new(false);
            let totals = run_totals(&idx, r"C:\", &query, &[repo], &SeenBy::Everything, &never)
                .expect("no size is known")
                .totals;
            assert_eq!(totals.count(), expected.len() as u64, "{text}");
        }

        // A link can lead to a volume's root, which has no depth of its own.
        let mut top: Vec<&[u8]> = idx
            .subtree_to_depth(idx.root(), 1)
            .filter(|&entry| !idx.is_synthetic(entry))
            .map(|entry| idx.folded_name(entry))
            .collect();
        top.sort_unstable();
        assert_eq!(top, [&b"docs"[..], b"other", b"repo"], "below the root");

        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\repo\out".into(),
            target: r"C:\docs".into(),
        }]);
        let parsed = parse_query("depth:<=2").unwrap();
        let query = CompiledQuery::with_links(&parsed, &links, &[r"C:\repo"], &[]).unwrap();
        assert_eq!(
            found(&query, Some(r"C:\repo")),
            [
                r"C:\docs",
                r"C:\docs\readme.md",
                r"C:\repo\docs",
                r"C:\repo\readme.md",
                r"C:\repo\src"
            ],
            "through a link out of the scope"
        );

        let options = ParseOptions {
            match_path: true,
            ..ParseOptions::default()
        };
        let parsed = parse_query_with("repo depth:<=2", options).unwrap();
        let query = CompiledQuery::new(&parsed).unwrap();
        assert!(query.component_literal.is_some());
        assert_eq!(
            found(&query, None),
            [
                r"C:\repo",
                r"C:\repo\docs",
                r"C:\repo\readme.md",
                r"C:\repo\src"
            ],
            "Match path"
        );
    }

    #[test]
    fn child_matches_only_immediate_visible_names() {
        let mut idx = sample_index();
        assert_eq!(run(&idx, "child:report"), ["docs\\sub"]);
        assert_eq!(run(&idx, "child:*.txt"), ["docs"]);
        assert!(run(&idx, "child:REPORT case:").is_empty());
        idx.set_folder_descriptor(NTFS_ROOT_FRN, b"open");
        idx.set_folder_descriptor(frn(100), b"open");
        idx.set_folder_descriptor(frn(101), b"hidden");
        let seen_by = SeenBy::Filtered(idx.listable(&|descriptor| descriptor == b"open"));
        let report = compiled("child:report");
        assert!(
            scan(&idx, "", &report, None, &seen_by, &AtomicBool::new(false))
                .records
                .is_empty()
        );
        let notes = compiled("child:*.txt");
        assert_eq!(
            scan(&idx, "", &notes, None, &seen_by, &AtomicBool::new(false))
                .records
                .len(),
            1
        );
    }

    /// Each relation of Everything 1.5 reads the entries it names, as upstream
    /// goz's live answers do: a sibling is another entry, a parent's child may
    /// be the entry itself, and the root holds what `ancestor-child:` finds
    /// at the top. A relation that reads the wrong folder, or counts the
    /// entry as its own sibling, changes one of these rows.
    #[test]
    fn related_functions_read_the_entries_they_name() {
        let idx = sample_index();
        let sorted = |query: &str| {
            let mut found = run(&idx, query);
            found.sort();
            found
        };
        let (docs, notes, sub, report, photo) = (
            "docs",
            r"docs\notes.txt",
            r"docs\sub",
            r"docs\sub\Report.PDF",
            "photo.JPG",
        );
        for (query, expected) in [
            ("descendant:report", &[docs, sub][..]),
            ("descendant-folder:sub", &[docs]),
            ("descendant-file:sub", &[]),
            ("sibling:notes", &[sub]),
            ("parent-child:notes", &[notes, sub]),
            ("parent-sibling:photo", &[notes, sub]),
            ("ancestor-name:sub", &[report]),
            ("ancestor-child:photo", &[docs, notes, sub, report, photo]),
            ("ancestor-sibling:photo", &[notes, sub, report]),
            ("sibling-count:1", &[docs, notes, sub, photo]),
            ("sibling-file-count:0", &[notes, report, photo]),
            ("stem:report", &[report]),
            ("stem:pdf", &[]),
            ("endwith:.txt", &[notes]),
            ("child-file-size:4kb", &[sub]),
            ("total-child-size:200", &[docs]),
        ] {
            assert_eq!(sorted(query), expected, "{query}");
        }
    }

    /// A related check whose answer depends on a folder the user may not
    /// list is unknown, so neither it nor its negation lists the folder:
    /// counting the hidden entries as none would tell the user what is in
    /// the folder.
    #[test]
    fn a_related_check_through_a_hidden_folder_is_unknown() {
        let mut idx = sample_index();
        idx.set_folder_descriptor(NTFS_ROOT_FRN, b"open");
        idx.set_folder_descriptor(frn(100), b"open");
        idx.set_folder_descriptor(frn(101), b"hidden");
        let seen_by = SeenBy::Filtered(idx.listable(&|descriptor| descriptor == b"open"));
        let found = |query: &str| {
            let never = AtomicBool::new(false);
            scan(&idx, "", &compiled(query), None, &seen_by, &never)
                .records
                .len()
        };
        assert_eq!(found("descendant:report"), 0);
        assert_eq!(
            found("folder: !descendant:report"),
            0,
            "neither docs nor sub"
        );
        assert_eq!(
            found("folder: descendant-folder:sub"),
            1,
            "docs, which shows sub"
        );
    }

    /// `descendant-count:` reads the counts the index keeps beside each
    /// folder's size, so it has no answer before they are summed, and alone
    /// means any count but 0.
    #[test]
    fn descendant_counts_read_the_folder_sums() {
        let mut idx = sample_index();
        assert!(run(&idx, "descendant-count:").is_empty());
        idx.compute_folder_sizes();
        let mut found = run(&idx, "descendant-count:3");
        found.sort();
        assert_eq!(found, ["docs"]);
        assert_eq!(run(&idx, "descendant-folder-count:1"), ["docs"]);
        let mut found = run(&idx, "descendant-file-count:1");
        found.sort();
        assert_eq!(found, [r"docs\sub"]);
    }

    /// `diacritics:` tells accents apart and still ignores case; a plain
    /// term finds both names.
    #[test]
    fn diacritics_tells_accents_apart() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(frn(105), NTFS_ROOT_FRN, "CAFÉ.txt", false));
        idx.insert_enum(&enum_rec(frn(106), NTFS_ROOT_FRN, "cafe.txt", false));
        assert_eq!(run(&idx, "diacritics:café"), ["CAFÉ.txt"]);
        assert_eq!(run(&idx, "diacritics:cafe"), ["cafe.txt"]);
        assert_eq!(run(&idx, "cafe").len(), 2);
    }

    /// A term's own `nocase:` ignores case in a query that matches it, for
    /// a full path too, which the scan then reads as stored, and a term's
    /// own `case:` matches case in a query that ignores it.
    #[test]
    fn a_term_s_own_case_decides_how_it_matches() {
        let idx = sample_index();
        let report = [r"docs\sub\Report.PDF"];
        assert_eq!(run(&idx, "case: nocase:report"), report);
        assert_eq!(run(&idx, r"case: nocase:sub\report"), report);
        assert_eq!(run(&idx, "case:Report"), report);
        assert!(run(&idx, "case:report").is_empty());
    }

    /// More related checks than [`MAX_QUERY_RELATED`] refuse the query,
    /// because each keeps numbers for every folder it reads.
    #[test]
    fn too_many_related_checks_are_refused() {
        let query = ["sibling:x"; MAX_QUERY_RELATED + 1].join(" ");
        assert_eq!(
            CompiledQuery::new(&parse_query(&query).unwrap()).err(),
            Some(QueryError::TooManyRelated(MAX_QUERY_RELATED + 1))
        );
    }

    /// A scan past its time limit tests no more entries and keeps the
    /// matches it found, so the search answers with them, marked partial,
    /// rather than with nothing: a wildcard with no text to scan for tests
    /// every name, and its deadline has passed when it starts, so the names
    /// tested before the limit are the matches found. A name-only
    /// clause beside a prefilter literal tests names instead, and the limit
    /// passes after some passed: their entries are the matches found, as
    /// rows and in the total alike, also for a page sorted by name. Testing
    /// names until the limit and then keeping no entry answers nothing.
    #[test]
    fn a_scan_past_its_time_limit_keeps_the_matches_it_found() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for i in 0..1000 {
            let name = format!("f{i}");
            idx.insert_enum(&enum_rec(frn(100 + i), NTFS_ROOT_FRN, &name, false));
        }
        let query = compiled("?*");
        assert!(query.prefilter.is_empty(), "no literal drives the scan");
        let never = AtomicBool::new(false);
        let mut scan = Scan::new(&idx, r"C:\", &query, &SeenBy::Everything, &never);
        scan.time_limit.deadline = Instant::now();
        scan.run(r"C:\", &[], SUBTREE_WALK_MAX);
        assert!(scan.time_limit.reached);
        assert!(
            (1..1000).contains(&scan.records.len()),
            "{}",
            scan.records.len()
        );

        // Fewer names than candidates between two reads of the clock, so
        // the limit passes while the names are tested, not while they are
        // found.
        let names = u64::from(CANDIDATES_PER_CLOCK_READ / 2);
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for i in 0..names {
            let name = format!("f{i}");
            idx.insert_enum(&enum_rec(frn(100 + i), NTFS_ROOT_FRN, &name, false));
        }
        let query = compiled(r"f regex:f\d");
        assert!(!query.prefilter.is_empty(), "the scan tests the names");
        let sort = SortSpec {
            key: SortKey::Name,
            dir: SortDir::Asc,
        };
        for limit in [None, Some(10)] {
            let mut scan = Scan::new(&idx, r"C:\", &query, &SeenBy::Everything, &never);
            scan.kept = Some(Kept::new(sort, limit, scan.seen_by));
            scan.time_limit.deadline = Instant::now();
            scan.run(r"C:\", &[], SUBTREE_WALK_MAX);
            assert!(scan.time_limit.reached, "{limit:?}");
            let total = match &scan.kept.as_ref().expect("kept above").matched {
                Matched::Records => scan.records.len(),
                Matched::Slots(matched) => matched.len(),
                Matched::Every { .. } => unreachable!("a search with terms tests them"),
            };
            assert!((1..names as usize).contains(&total), "{limit:?}: {total}");
            // The records can hold more than the rows, which [`find_matches`]
            // cuts at the limit: here every name is unranked, so all share
            // one key, and each is kept as a tie of the last row.
            let rows = |found: usize| limit.map_or(found, |n| (n as usize).min(found));
            assert_eq!(rows(scan.records.len()), rows(total), "{limit:?}");
        }
    }

    /// A pass with helpers sets the bit of each candidate that passes, at the
    /// right offset, and keeps the last partial word: a chunk written at the
    /// wrong offset, or a last word lost, shows as another set of bits.
    #[test]
    fn a_name_pass_with_helpers_sets_exactly_the_bits_that_pass() {
        let never = AtomicBool::new(false);
        let pass = NamePass {
            stop: &never,
            helpers: 3,
            chunk_words: 1,
        };
        let passed = pass.run(1000, &mut TimeLimit::start(), |p, _| p % 3 == 0);
        let found: Vec<NameId> = passed.iter().collect();
        assert_eq!(found, (0..1000).step_by(3).collect::<Vec<_>>());
    }

    /// A pass whose deadline has passed reports it, with helpers started past
    /// the deadline as well as on the calling thread, and tests few names:
    /// an incomplete answer reported complete would hide the limit.
    #[test]
    fn a_name_pass_past_its_deadline_reports_it() {
        let never = AtomicBool::new(false);
        let pass = NamePass {
            stop: &never,
            helpers: 3,
            chunk_words: 1,
        };
        let mut limit = TimeLimit::start();
        limit.deadline = Instant::now();
        let tested = AtomicUsize::new(0);
        pass.run(100_000, &mut limit, |_, _| {
            tested.fetch_add(1, Ordering::Relaxed);
            true
        });
        assert!(limit.reached);
        assert!(tested.load(Ordering::Relaxed) < 4 * CANDIDATES_PER_CLOCK_READ as usize);
    }

    /// A stopped pass tests no name, on any thread: a cancelled search must
    /// not keep several cores busy until its time limit.
    #[test]
    fn a_stopped_name_pass_tests_no_name() {
        let stopped = AtomicBool::new(true);
        let pass = NamePass {
            stop: &stopped,
            helpers: 3,
            chunk_words: 1,
        };
        let tested = AtomicUsize::new(0);
        let passed = pass.run(10_000, &mut TimeLimit::start(), |_, _| {
            tested.fetch_add(1, Ordering::Relaxed);
            true
        });
        assert_eq!(tested.load(Ordering::Relaxed), 0);
        assert_eq!(passed.len(), 0);
    }

    #[test]
    fn ext_filter() {
        let idx = sample_index();
        assert_eq!(run(&idx, "ext:pdf"), vec!["docs\\sub\\Report.PDF"]);
        let mut jpg = run(&idx, "ext:jpg");
        jpg.sort();
        assert_eq!(jpg, vec!["photo.JPG"]);
    }

    /// `ext:` with no extension finds the files without one, as in es, where
    /// a folder has no extension; it matched every entry before (#21). `!`
    /// and `|` take it as one term.
    #[test]
    fn ext_alone_finds_files_without_an_extension() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "src", true),
            enum_rec(frn(101), NTFS_ROOT_FRN, "LICENSE", false),
            enum_rec(frn(102), NTFS_ROOT_FRN, "main.rs", false),
            enum_rec(frn(103), NTFS_ROOT_FRN, "conf.rs", true),
        ] {
            idx.insert_enum(&r);
        }
        assert_eq!(run(&idx, "ext:"), ["LICENSE"]);
        // A folder has no extension, whatever its name.
        assert_eq!(run(&idx, "ext:rs"), ["main.rs"]);
        assert_eq!(run(&idx, "!ext:"), ["conf.rs", "main.rs", "src"]);
        assert_eq!(run(&idx, "ext:|ext:rs"), ["LICENSE", "main.rs"]);
    }

    #[test]
    fn size_filter_excludes_unknown_and_out_of_range() {
        let idx = sample_index();
        // > 1MB → only the 2MB photo.
        assert_eq!(run(&idx, "size:>1mb"), vec!["photo.JPG"]);
        // tiny (≤10KB) → notes (200B) and report (4KB), not the 2MB photo.
        let mut tiny = run(&idx, "size:tiny");
        tiny.sort();
        assert_eq!(tiny, vec!["docs\\notes.txt", "docs\\sub\\Report.PDF"]);
    }

    /// Once the size and date pass ends, a folder has the size of the files
    /// below it: `docs` holds 4,096 + 200 bytes, more than any file in it.
    /// The totals still add only files, so a folder and its files count each
    /// file once.
    #[test]
    fn a_folder_is_as_large_as_the_files_below_it() {
        let mut idx = sample_index();
        idx.compute_folder_sizes();
        assert_eq!(run(&idx, "size:>4kb"), ["docs", "photo.JPG"]);

        let parsed = compiled("");
        let by_size = run_query(
            &idx,
            "",
            &parsed,
            None,
            SortSpec::default_for(SortKey::Size),
            None,
        );
        let order: Vec<String> = texts(&by_size);
        assert_eq!(
            order,
            [
                "photo.JPG",
                "docs",
                "docs\\sub\\Report.PDF",
                "docs\\sub",
                "docs\\notes.txt"
            ]
        );

        let docs = resolve_scope(&idx, b"docs", false).unwrap();
        let totals = run_totals(
            &idx,
            "",
            &parsed,
            &[docs],
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .unwrap()
        .totals;
        assert_eq!((totals.count(), totals.size), (3, 4096 + 200));
    }

    /// After a size pass that stopped, a folder's size counts only the files
    /// the pass read. A size test matches it only when every larger size
    /// passes too, because its unread files could take it past an upper
    /// bound: `size:<1mb` would otherwise list a folder that may hold
    /// gigabytes. `docs` holds at least 4,296 bytes and `docs\sub` at least
    /// 4,096.
    #[test]
    fn a_folder_size_after_a_stopped_pass_is_a_lower_bound() {
        let mut idx = sample_index();
        idx.compute_folder_sizes();
        idx.record_size_pass_stopped();
        assert_eq!(run(&idx, "folder: size:>4kb"), ["docs"]);
        assert!(run(&idx, "folder: size:<1mb").is_empty());
        // `docs\sub` may or may not pass, so its negation does not match it
        // either.
        assert!(run(&idx, "folder: !size:>4kb").is_empty());
    }

    #[test]
    fn kind_filters() {
        let idx = sample_index();
        let mut folders = run(&idx, "folder:");
        folders.sort();
        assert_eq!(folders, vec!["docs", "docs\\sub"]);
    }

    #[test]
    fn scope_restricts_to_descendants() {
        let idx = sample_index();
        let parsed = compiled("");
        let scope = Some(r"C:\docs\sub");
        let out = run_query(&idx, r"C:\", &parsed, scope, SortSpec::default(), None);
        let paths: Vec<String> = texts(&out);
        assert_eq!(paths, vec![r"C:\docs\sub\Report.PDF"]); // descendants only, not "docs\sub" itself
    }

    #[test]
    fn sort_path_orders_by_parent_then_name() {
        let idx = sample_index();
        let parsed = compiled("");
        let out = run_query(
            &idx,
            "",
            &parsed,
            None,
            SortSpec {
                key: SortKey::Path,
                dir: SortDir::Asc,
            },
            None,
        );
        let paths: Vec<String> = texts(&out);
        // Root-level entries (empty parent) sort first, then docs\, then docs\sub\.
        assert_eq!(
            paths,
            vec![
                "docs",
                "photo.JPG",
                "docs\\notes.txt",
                "docs\\sub",
                "docs\\sub\\Report.PDF",
            ]
        );
    }

    #[test]
    fn case_sensitive_query_respects_case() {
        let idx = sample_index();
        // Report.PDF has capital R; case: makes "report" not match.
        assert!(run(&idx, "report case:").is_empty());
        assert_eq!(run(&idx, "Report case:"), vec!["docs\\sub\\Report.PDF"]);
    }

    #[test]
    fn ext_filter_is_case_insensitive_even_under_case_directive() {
        // Report.PDF has an uppercase extension; ext: is case-insensitive
        // even when the query is otherwise case-sensitive.
        let idx = sample_index();
        assert_eq!(
            run(&idx, "Report ext:pdf case:"),
            vec!["docs\\sub\\Report.PDF"]
        );
        assert_eq!(
            run(&idx, "Report ext:PDF case:"),
            vec!["docs\\sub\\Report.PDF"]
        );
    }

    // -- path terms and path wildcards --------------------------------------

    /// `docs\` at the root and deeper, so a path wildcard is tested at both.
    /// `readme.md` repeats at every level, so a name term drives the arena
    /// scan to every one of them and the path wildcard must pick.
    fn docs_index() -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let root = NTFS_ROOT_FRN;
        for r in [
            enum_rec(frn(100), root, "docs", true),
            enum_rec(frn(101), root, "repo", true),
            enum_rec(frn(102), frn(101), "docs", true),
            enum_rec(frn(103), frn(101), "src", true),
            enum_rec(frn(200), frn(100), "readme.md", false),
            enum_rec(frn(201), frn(102), "readme.md", false),
            enum_rec(frn(202), frn(102), "guide.MD", false),
            enum_rec(frn(203), frn(103), "readme.md", false),
            enum_rec(frn(204), frn(103), "main.cs", false),
            enum_rec(frn(205), frn(101), "readme.md", false),
        ] {
            idx.insert_enum(&r);
        }
        idx
    }

    fn paths_under(
        idx: &VolumeIndex,
        prefix: &str,
        query: &str,
        scope: Option<&str>,
    ) -> Vec<String> {
        let parsed = compiled(query);
        let out = run_query(
            idx,
            prefix,
            &parsed,
            scope,
            SortSpec::default_for(SortKey::Path),
            None,
        );
        texts(&out)
    }

    /// A wildcard with a separator matches the whole full path, on every scan
    /// path: the path candidate walk, the folded-arena scan (a name term drives it), and
    /// the scoped subtree walk. The wildcard's literal `\docs\` is in no name,
    /// so feeding it to the arena prefilter would find nothing.
    #[test]
    fn a_wildcard_with_a_separator_matches_the_full_path() {
        let idx = docs_index();
        let docs = [
            r"C:\docs\readme.md",
            r"C:\repo\docs\guide.MD",
            r"C:\repo\docs\readme.md",
        ];

        // Path candidates: no name term drives the scan.
        assert_eq!(paths_under(&idx, r"C:\", r"*\docs\*.md", None), docs);
        // Folded-arena scan: `readme` drives it.
        assert_eq!(
            paths_under(&idx, r"C:\", r"*\docs\*.md readme", None),
            [r"C:\docs\readme.md", r"C:\repo\docs\readme.md"]
        );
        // Scoped walk.
        assert_eq!(
            paths_under(&idx, r"C:\", r"*\docs\*.md", Some(r"C:\repo")),
            [r"C:\repo\docs\guide.MD", r"C:\repo\docs\readme.md"]
        );
        // `path:` with a wildcard is a path wildcard too.
        assert_eq!(paths_under(&idx, r"C:\", r"path:*\docs\*.md", None), docs);
    }

    /// The full path starts at the mount prefix, so an anchored wildcard needs
    /// the drive, as in es: `C:\repo\*.cs` finds the `.cs` files under `repo`,
    /// and `repo\*.cs`, which no full path starts with, finds nothing.
    #[test]
    fn a_path_wildcard_is_anchored_to_the_whole_full_path() {
        let idx = docs_index();
        assert_eq!(
            paths_under(&idx, r"C:\", r"C:\repo\*.cs", None),
            [r"C:\repo\src\main.cs"]
        );
        assert!(paths_under(&idx, r"C:\", r"repo\*.cs", None).is_empty());
        // `?` stands for one character, a separator included.
        assert_eq!(
            paths_under(&idx, r"C:\", r"C:\repo?src\main.c?", None),
            [r"C:\repo\src\main.cs"]
        );
    }

    /// A case-sensitive path wildcard matches the raw full path.
    #[test]
    fn a_case_sensitive_path_wildcard_matches_the_raw_path() {
        let idx = docs_index();
        assert_eq!(
            paths_under(&idx, r"C:\", r"*\docs\*.MD case:", None),
            [r"C:\repo\docs\guide.MD"]
        );
    }

    /// Path terms see the same full path, mount prefix included.
    #[test]
    fn a_path_term_matches_anywhere_in_the_full_path() {
        let idx = docs_index();
        assert_eq!(
            paths_under(&idx, r"C:\", r"c:\docs", None),
            [r"C:\docs", r"C:\docs\readme.md"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"repo\src", None),
            [
                r"C:\repo\src",
                r"C:\repo\src\main.cs",
                r"C:\repo\src\readme.md"
            ]
        );
    }

    /// `parent:` finds the entries directly in a folder, on the full scan,
    /// the folded-arena scan, the walk of the scope's children and the
    /// scoped walk, in either case form. A trailing separator, a root's
    /// included, is ignored.
    #[test]
    fn parent_finds_the_entries_directly_in_a_folder() {
        let idx = docs_index();
        let repo = [r"C:\repo\docs", r"C:\repo\readme.md", r"C:\repo\src"];
        assert_eq!(paths_under(&idx, r"C:\", r"parent:C:\repo", None), repo);
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:c:\REPO\", Some(r"C:\repo")),
            repo
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:C:\", Some(r"C:\")),
            [r"C:\docs", r"C:\repo"]
        );
        // Only a lone positive `parent:` of the scope itself walks its
        // children alone.
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:C:\repo\docs", Some(r"C:\repo")),
            [r"C:\repo\docs\guide.MD", r"C:\repo\docs\readme.md"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"!parent:C:\repo", Some(r"C:\repo")),
            [
                r"C:\repo\docs\guide.MD",
                r"C:\repo\docs\readme.md",
                r"C:\repo\src\main.cs",
                r"C:\repo\src\readme.md"
            ]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:C:\repo readme", None),
            [r"C:\repo\readme.md"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:C:\", None),
            [r"C:\docs", r"C:\repo"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"parent:C:\repo case:", None),
            repo
        );
        assert!(paths_under(&idx, r"C:\", r"parent:C:\Repo case:", None).is_empty());
    }

    /// A scope that holds a link out of it reads every volume, but `parent:`
    /// of that scope reads only its folder, because the link adds nothing
    /// directly in it, and finds the same rows.
    #[test]
    fn parent_of_a_scope_with_a_link_out_reads_only_that_folder() {
        let idx = docs_index();
        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\docs\out".into(),
            target: r"C:\repo".into(),
        }]);
        let scope = Some(r"C:\docs");
        let compiled = |query: &str| {
            CompiledQuery::with_links(&parse_query(query).unwrap(), &links, scope.as_slice(), &[])
        };
        let walks = |query: &CompiledQuery| {
            (query.linked(scope.as_slice())).is_some_and(|linked| linked.walks)
        };
        assert!(!walks(&compiled("readme").unwrap()));
        let parent = compiled(r"parent:C:\docs").unwrap();
        assert!(walks(&parent));
        let sort = SortSpec::default_for(SortKey::Path);
        assert_eq!(
            texts(&run_query(&idx, r"C:\", &parent, scope, sort, None)),
            [r"C:\docs\readme.md"]
        );
    }

    /// A scope typed by its volume's GUID path still finds its rows when
    /// another scope holds a link out of it, which makes the search read
    /// every volume and test each scope against the rows' paths, which
    /// print with the volume's mount. Compiled with the spelling as typed,
    /// the scope typed by GUID matched no row. The link leads to a folder
    /// beside `repo\src`, so only that scope finds `C:\repo\src\readme.md`.
    #[test]
    fn a_scope_typed_by_guid_finds_its_rows_beside_a_link_out() {
        let idx = docs_index();
        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\docs\out".into(),
            target: r"C:\repo\docs".into(),
        }]);
        let mounts = [r"C:\".to_string()];
        let volume = VolumeMounts {
            mounts: &mounts,
            guid: r"\\?\Volume{0}\",
        };
        let query = CompiledQuery::with_links(
            &parse_query("readme").unwrap(),
            &links,
            &[r"\\?\Volume{0}\repo\src", r"C:\docs"],
            &[volume],
        )
        .unwrap();
        let sort = SortSpec::default_for(SortKey::Path);
        assert_eq!(
            texts(&run_query(&idx, r"C:\", &query, None, sort, None)),
            [
                r"C:\docs\readme.md",
                r"C:\repo\docs\readme.md",
                r"C:\repo\src\readme.md"
            ]
        );
    }

    /// The nearest choice decides, and a link does not reach a left-out
    /// folder: a caller that leaves out `C:\ProgramData`, whose junctions
    /// lead to `C:\Users\Public`, still finds the files there.
    #[test]
    fn a_left_out_folder_leaves_out_only_what_is_really_in_it() {
        let idx = docs_index();
        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\docs\out".into(),
            target: r"C:\repo".into(),
        }]);
        let found = |query: &str, folders: &[(&str, bool)]| {
            let mut parsed = parse_query(query).unwrap();
            let folders = folders
                .iter()
                .map(|&(path, left_out)| FolderChoice {
                    path: path.into(),
                    left_out,
                })
                .collect();
            parsed.clauses.push(Clause::single(Test::Folders(folders)));
            let query = CompiledQuery::with_links(&parsed, &links, &[], &[]).unwrap();
            let sort = SortSpec::default_for(SortKey::Path);
            let mut found = texts(&run_query(&idx, r"C:\", &query, None, sort, None));
            found.sort();
            found
        };
        assert_eq!(
            found("readme", &[(r"C:\repo", true), (r"C:\repo\docs", false)]),
            [r"C:\docs\readme.md", r"C:\repo\docs\readme.md"]
        );
        assert_eq!(
            found("readme", &[(r"C:\docs", true)]),
            [
                r"C:\repo\docs\readme.md",
                r"C:\repo\readme.md",
                r"C:\repo\src\readme.md"
            ],
            "the link in the left-out folder does not take its target"
        );
        assert_eq!(
            found("readme", &[(r"C:\", true), (r"c:\REPO\docs\", false)]),
            [r"C:\repo\docs\readme.md"],
            "a drive's root, and a folder in another case"
        );
        assert_eq!(
            found("readme case:", &[(r"c:\REPO", true)]),
            [r"C:\docs\readme.md"],
            "a folder in another case, when the query matches case"
        );
    }

    // -- whole words and regular expressions --------------------------------

    /// A whole word has no letter or digit right before or after it, so `_`
    /// and punctuation end a word, as in Everything, and a letter outside
    /// ASCII does not. An occurrence inside a longer word does not hide a
    /// later one that overlaps it. The name term drives the folded-arena
    /// scan, and the path term the full scan.
    #[test]
    fn a_whole_word_has_no_letter_or_digit_beside_it() {
        let idx = flat_index(&[
            "my_REPORT.txt".to_string(),
            "report-v2.txt".to_string(),
            "reports.txt".to_string(),
            "2report.txt".to_string(),
            "üreport.txt".to_string(),
            "xa-a-a".to_string(),
        ]);
        let found = |query: &str| paths_under(&idx, r"C:\", query, None);
        assert_eq!(
            found("ww:report"),
            [r"C:\my_REPORT.txt", r"C:\report-v2.txt"]
        );
        assert_eq!(found("ww:a-a"), [r"C:\xa-a-a"]);
        assert_eq!(found(r"ww:\report"), [r"C:\report-v2.txt"]);
        assert!(found(r"ww:\repor").is_empty());
    }

    /// A word starts at the start of the name or after a character that is
    /// not a letter or digit, a term that starts with such a character, as
    /// `.txt` does, starts its own word, and `startwith:` matches only at
    /// the start of the name; with `-p`, both read the full path, which
    /// starts with `C:`.
    /// The name terms drive the folded-arena scan, and `-case` the full scan.
    #[test]
    fn word_start_and_name_start_read_where_the_name_or_a_word_starts() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        idx.insert_enum(&enum_rec(frn(100), NTFS_ROOT_FRN, "docs", true));
        let names = [
            "Paracetamol 500mg.pdf",
            "IMG_1234.jpg",
            "comparator.txt",
            "my report.txt",
        ];
        for (i, name) in names.into_iter().enumerate() {
            idx.insert_enum(&enum_rec(frn(200 + i as u64), frn(100), name, false));
        }
        let found = |query: &str, match_case, match_path| {
            let options = ParseOptions {
                match_case,
                match_path,
                ..ParseOptions::default()
            };
            paths_of(&idx, parse_query_with(query, options).unwrap())
        };
        let in_names = |query: &str| found(query, false, false);
        let pills = [r"C:\docs\Paracetamol 500mg.pdf"];
        assert_eq!(in_names("wordstart:para wordstart:50"), pills);
        assert_eq!(in_names("wordstart:1234"), [r"C:\docs\IMG_1234.jpg"]);
        assert_eq!(in_names("wordstart:para"), pills);
        assert_eq!(in_names("wordstart:c"), [r"C:\docs\comparator.txt"]);
        assert_eq!(in_names("startwith:para"), pills);
        assert_eq!(in_names("wordstart:report"), [r"C:\docs\my report.txt"]);
        assert_eq!(
            in_names("wordstart:.txt"),
            [r"C:\docs\comparator.txt", r"C:\docs\my report.txt"]
        );
        assert!(in_names("startwith:report").is_empty());
        assert_eq!(in_names("wordstart:PARA"), pills);
        assert!(found("wordstart:PARA", true, false).is_empty());

        assert_eq!(in_names("wordstart:docs"), [r"C:\docs"]);
        assert_eq!(
            found("wordstart:docs", false, true),
            [
                r"C:\docs",
                r"C:\docs\comparator.txt",
                r"C:\docs\IMG_1234.jpg",
                r"C:\docs\my report.txt",
                r"C:\docs\Paracetamol 500mg.pdf",
            ]
        );
        assert!(found("wordstart:ocs", false, true).is_empty());
    }

    /// The window shows these parts bold as the reason a row matched, so a
    /// part must be where a term matched: a lost word-start check would
    /// bold `para` in `comparator.txt`, and a range of the folded text used
    /// as it is would cut the stored name where folding changed a length.
    #[test]
    fn matched_parts_are_where_the_terms_matched() {
        let parts = |query: &str, term_match, path: &'static str| -> Vec<&'static str> {
            let options = ParseOptions {
                term_match,
                ..ParseOptions::default()
            };
            let query = parse_query_with(query, options).unwrap();
            let ranges = MatchedParts::new(&query).unwrap().ranges(path);
            ranges.into_iter().map(|r| &path[r]).collect()
        };
        let pills = r"C:\docs\Paracetamol 500mg.pdf";
        assert_eq!(
            parts("para 50", TermMatch::WordStart, pills),
            ["Para", "50"]
        );
        assert!(parts("para", TermMatch::WordStart, r"C:\docs\comparator.txt").is_empty());
        // İ folds to the one byte of i.
        assert_eq!(
            parts("report", TermMatch::Anywhere, r"C:\İİ report.txt"),
            ["report"]
        );
        // A path term reaches into the folder, a wildcard gives its
        // literal characters, and the other tests give nothing.
        assert_eq!(
            parts(r"docs\para size:>1 !x", TermMatch::Anywhere, pills),
            [r"docs\Para"]
        );
        assert_eq!(parts("*.pdf", TermMatch::Anywhere, pills), [".pdf"]);
        assert_eq!(
            parts("case:Para 500MG", TermMatch::Anywhere, pills),
            ["Para", "500mg"]
        );
    }

    /// Each character boundary of `raw` with the folded length of the whole
    /// text before it, folded the slow way that assumes nothing about how
    /// folded lengths grow.
    fn every_boundary(raw: &str) -> Vec<(usize, usize)> {
        raw.char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(raw.len()))
            .map(|i| (i, crate::fold::fold_accents(&raw.as_bytes()[..i]).len()))
            .collect()
    }

    /// Maps a compared range back by a scan of `every_boundary`.
    fn raw_range_by_scan(
        raw: &str,
        boundaries: &[(usize, usize)],
        range: std::ops::Range<usize>,
    ) -> std::ops::Range<usize> {
        let start = boundaries
            .iter()
            .rev()
            .find(|&&(_, at)| at <= range.start)
            .map_or(0, |&(raw_at, _)| raw_at);
        let end = boundaries
            .iter()
            .find(|&&(_, at)| at >= range.end)
            .map_or(raw.len(), |&(raw_at, _)| raw_at);
        start..end.max(start)
    }

    /// Checks [`Compared::raw_range`] against the slow mapping for every
    /// start and every end a range of `raw`'s folded text can have; a range
    /// maps each end on its own.
    fn assert_raw_range_agrees(raw: &str) {
        let compared = Compared::new(raw, false);
        let boundaries = every_boundary(raw);
        let len = compared.text.len();
        for range in (0..=len).map(|at| at..len).chain((0..=len).map(|at| 0..at)) {
            assert_eq!(
                compared.raw_range(range.clone()),
                raw_range_by_scan(raw, &boundaries, range.clone()),
                "{raw:?} {range:?}"
            );
        }
    }

    /// The folded length of a prefix can shrink as the prefix grows: `o`
    /// with U+0304 and U+0323 folds to `ọ` and U+0304, and U+0328 after them
    /// reorders the marks and composes `ǭ`, which is shorter. A mapping that
    /// assumed otherwise bolded two marks before ` report`.
    #[test]
    fn raw_range_agrees_where_a_mark_reorders_and_composes() {
        for letter in ["o\u{0304}\u{0323}", "\u{014D}\u{0323}", "\u{1ECD}\u{0304}"] {
            assert_raw_range_agrees(&format!("M{letter}\u{0328} report.txt"));
        }
    }

    /// Letters that fold to another length, letters and marks that compose
    /// or reorder, `o` and its marks among them, Hangul jamo that compose
    /// into one syllable, and a backslash and ASCII between them.
    const FOLDED_CHARACTERS: &str = "aoE\\ éÉİßẞΣΩЙἀK\u{212A}\u{014D}\u{1ECD}\u{01ED}\u{0301}\
        \u{0304}\u{0306}\u{0308}\u{0323}\u{0328}\u{0345}\u{1100}\u{1161}\u{11A8}\u{AC00}\
        \u{0B47}\u{0B3E}\u{1D15E}😀";

    proptest! {
        /// A mapping that differs from folding every prefix bolds the wrong
        /// characters of a name.
        #[test]
        fn raw_range_agrees_with_mapping_every_boundary(
            characters in prop::collection::vec(
                prop::sample::select(FOLDED_CHARACTERS.chars().collect::<Vec<_>>()),
                1..40,
            ),
        ) {
            assert_raw_range_agrees(&characters.into_iter().collect::<String>());
        }
    }

    /// A regular expression matches anywhere in the name unless it anchors,
    /// in the query's case. With `\\` it matches the full path, whose
    /// separators are `\`.
    #[test]
    fn a_regex_matches_the_name_or_with_a_backslash_the_full_path() {
        let idx = docs_index();
        let readmes = [
            r"C:\docs\readme.md",
            r"C:\repo\readme.md",
            r"C:\repo\docs\readme.md",
            r"C:\repo\src\readme.md",
        ];
        assert_eq!(
            paths_under(&idx, r"C:\", r"regex:^read.e\.md$", None),
            readmes
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"regex:\.MD$ case:", None),
            [r"C:\repo\docs\guide.MD"]
        );
        assert_eq!(
            paths_under(&idx, r"C:\", r"regex:^c:\\repo\\docs\\", None),
            [r"C:\repo\docs\guide.MD", r"C:\repo\docs\readme.md"]
        );
    }

    // -- clauses ------------------------------------------------------------

    fn query_of(clauses: Vec<Vec<Term>>) -> ParsedQuery {
        ParsedQuery {
            clauses: clauses.into_iter().map(|terms| Clause { terms }).collect(),
            match_case: false,
        }
    }

    /// `repeats:4` means at least 4 copies, as the help says, not exactly 4
    /// as a plain number means in `depth:`, and `repeats:` alone at least 2.
    /// A range that holds 1 matches a folder whose name occurs once, which
    /// the test stops at early and answers as 1 copy. A file never matches.
    #[test]
    fn repeats_finds_folders_by_their_least_copies() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let mut parent = NTFS_ROOT_FRN;
        for n in 0..5 {
            idx.insert_enum(&enum_rec(frn(100 + n), parent, "a", true));
            parent = frn(100 + n);
        }
        idx.insert_enum(&enum_rec(frn(200), parent, "a", false));
        let found = |text: &str| paths_of(&idx, parse_query(text).unwrap());
        assert_eq!(found("repeats:4"), [r"C:\a\a\a\a", r"C:\a\a\a\a\a"]);
        assert_eq!(
            found("repeats:"),
            [r"C:\a\a", r"C:\a\a\a", r"C:\a\a\a\a", r"C:\a\a\a\a\a"]
        );
        assert_eq!(found("repeats:<2"), [r"C:\a"]);
    }

    fn term(negated: bool, test: Test) -> Term {
        Term { negated, test }
    }

    fn name(text: &str) -> Test {
        Test::Name(text.to_string())
    }

    fn paths_of(idx: &VolumeIndex, query: ParsedQuery) -> Vec<String> {
        let query = CompiledQuery::new(&query).unwrap();
        let out = run_query(
            idx,
            r"C:\",
            &query,
            None,
            SortSpec::default_for(SortKey::Path),
            None,
        );
        texts(&out)
    }

    /// `rc:` tests the date recently changed, not the date modified, in the
    /// scan that reads one column and beside another term, a range that
    /// starts inside the stored second still finds it, and only
    /// `rc:unknown` finds a file whose date recently changed is unknown.
    #[test]
    fn rc_tests_the_date_recently_changed() {
        use crate::layout::{LayoutFile, LayoutName};
        use crate::output::FILETIME_UNIX_EPOCH;
        let second = |s: i64| FILETIME_UNIX_EPOCH + s * 10_000_000;
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for (f, name, changed) in [
            (100, "changed.txt", Some(second(2_000))),
            (101, "unknown.txt", None),
        ] {
            idx.insert_layout(&LayoutFile {
                frn: frn(f),
                attributes: 0x20,
                size: Some(1),
                mtime_ft: Some(second(1_000)),
                created_ft: None,
                changed_ft: changed,
                security: None,
                names: vec![LayoutName {
                    parent_frn: NTFS_ROOT_FRN,
                    name: name.as_bytes().to_vec(),
                    dos_only: false,
                }],
            });
        }
        let changed = |at: i64| {
            let range = DateRange {
                min: second(at),
                max: second(at),
            };
            term(false, Test::DateChanged(range))
        };
        assert_eq!(
            paths_of(&idx, query_of(vec![vec![changed(2_000)]])),
            [r"C:\changed.txt"]
        );
        assert_eq!(
            paths_of(
                &idx,
                query_of(vec![vec![changed(2_000), term(false, name("none"))]])
            ),
            [r"C:\changed.txt"]
        );
        assert!(paths_of(&idx, query_of(vec![vec![changed(1_000)]])).is_empty());
        // The index keeps 2,000 s for a change at, say, 2,000.95 s, which a
        // range from 2,000.9 s holds.
        let late_in_the_second = Test::DateChanged(DateRange {
            min: second(2_000) + 9_000_000,
            max: i64::MAX,
        });
        assert_eq!(
            paths_of(&idx, query_of(vec![vec![term(false, late_in_the_second)]])),
            [r"C:\changed.txt"]
        );
        let unknown = term(false, Test::Unknown(Metadata::DateChanged));
        let file = term(false, Test::Kind(Kind::File));
        assert_eq!(
            paths_of(&idx, query_of(vec![vec![unknown], vec![file]])),
            [r"C:\unknown.txt"]
        );
    }

    #[test]
    fn ordered_terms_reject_reversed_and_overlapping_matches() {
        let mut idx = sample_index();
        for (i, name) in [
            "Paracetamol 500mg",
            "500mg paracetamol",
            "comparator 500mg paracetamol",
            "paracetamol",
            "para50",
        ]
        .into_iter()
        .enumerate()
        {
            idx.insert_enum(&enum_rec(frn(200 + i as u64), NTFS_ROOT_FRN, name, false));
        }
        idx.insert_enum(&enum_rec(frn(300), NTFS_ROOT_FRN, "Paracetamol", true));
        idx.insert_enum(&enum_rec(frn(301), frn(300), "500mg.txt", false));
        for match_path in [false, true] {
            let query = parse_query_with(
                "para 50",
                ParseOptions {
                    match_path,
                    ordered_terms: true,
                    term_match: TermMatch::WordStart,
                    ..ParseOptions::default()
                },
            )
            .unwrap();
            let mut found = paths_of(&idx, query);
            found.sort();
            let expected = if match_path {
                vec![r"C:\Paracetamol 500mg", r"C:\Paracetamol\500mg.txt"]
            } else {
                vec![r"C:\Paracetamol 500mg"]
            };
            assert_eq!(found, expected);
        }
        let query = parse_query_with(
            "paracetamol paracetamol",
            ParseOptions {
                ordered_terms: true,
                ..ParseOptions::default()
            },
        )
        .unwrap();
        assert!(paths_of(&idx, query).is_empty());
    }

    #[test]
    fn ordered_prefixes_allow_gaps_and_span_folders_names_and_extensions() {
        let mut index = sample_index();
        index.insert_enum(&enum_rec(frn(200), NTFS_ROOT_FRN, "Paracetamol", true));
        index.insert_enum(&enum_rec(frn(201), frn(200), "other words", true));
        index.insert_enum(&enum_rec(frn(202), frn(201), "500 tablets.mg", false));
        index.insert_enum(&enum_rec(
            frn(203),
            NTFS_ROOT_FRN,
            "Paracetamol extra 500 tablets.mg",
            false,
        ));
        index.insert_enum(&enum_rec(
            frn(204),
            NTFS_ROOT_FRN,
            "other Paracetamol 500 tablets.mg",
            false,
        ));
        for (term_match, match_path, text) in [
            (TermMatch::WordStart, true, "para 50 mg"),
            (TermMatch::NameStart, false, "para 50 mg"),
            (TermMatch::NameStart, true, "c: para 50 mg"),
        ] {
            let parsed = parse_query_with(
                text,
                ParseOptions {
                    term_match,
                    match_path,
                    ordered_terms: true,
                    ..ParseOptions::default()
                },
            )
            .unwrap();
            let mut found = paths_of(&index, parsed);
            found.sort();
            let expected = if match_path {
                vec![
                    r"C:\Paracetamol extra 500 tablets.mg",
                    r"C:\Paracetamol\other words\500 tablets.mg",
                    r"C:\other Paracetamol 500 tablets.mg",
                ]
            } else {
                vec![r"C:\Paracetamol extra 500 tablets.mg"]
            };
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn ordered_words_use_the_semantic_term_limit() {
        for match_path in [false, true] {
            for count in [256, 257] {
                let parsed = parse_query_with(
                    &vec!["a"; count].join(" "),
                    ParseOptions {
                        match_path,
                        ordered_terms: true,
                        ..ParseOptions::default()
                    },
                )
                .unwrap();
                let result = CompiledQuery::new(&parsed);
                if count == 256 {
                    assert!(result.is_ok());
                } else {
                    assert_eq!(result.err(), Some(QueryError::TooManyTerms(257)));
                }
            }
        }
    }

    #[test]
    fn ordered_names_do_not_bypass_other_path_constraints() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(
            frn(200),
            NTFS_ROOT_FRN,
            "Paracetamol 500mg",
            false,
        ));
        idx.insert_enum(&enum_rec(frn(201), frn(100), "Paracetamol 500mg", false));
        let ordered = |text| {
            parse_query_with(
                text,
                ParseOptions {
                    match_path: true,
                    ordered_terms: true,
                    term_match: TermMatch::WordStart,
                    ..ParseOptions::default()
                },
            )
            .unwrap()
        };
        assert_eq!(
            paths_of(&idx, ordered("para 50 !path:docs")),
            [r"C:\Paracetamol 500mg"]
        );
        assert!(paths_of(&idx, ordered("para 50 ww:para")).is_empty());
        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\docs\jump".into(),
            target: r"D:\target".into(),
        }]);
        let query =
            CompiledQuery::with_links(&ordered("para 50"), &links, &[r"C:\docs"], &[]).unwrap();
        let out = run_query(&idx, r"C:\", &query, None, SortSpec::default(), None);
        assert_eq!(texts(&out), [r"C:\docs\Paracetamol 500mg"]);
    }

    /// The owner's bug, at the scan: the index holds each entry once, at its
    /// real path, so without the links a path through a junction, and a
    /// scope that holds one, find nothing below its target.
    #[test]
    fn a_search_through_links_finds_what_is_below_their_targets() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(frn(105), NTFS_ROOT_FRN, "proj", true));
        idx.insert_enum(&enum_rec(frn(106), frn(105), "out", true));
        let links = Links::new(vec![
            crate::links::FolderLink {
                link: r"C:\proj\out".into(),
                target: r"C:\docs\sub".into(),
            },
            crate::links::FolderLink {
                link: r"C:\other\via".into(),
                target: r"C:\docs\sub".into(),
            },
        ]);
        let found = |query: &str, scope: Option<&str>| {
            let parsed = parse_query(query).unwrap();
            let query = CompiledQuery::with_links(&parsed, &links, scope.as_slice(), &[]).unwrap();
            let sort = SortSpec::default_for(SortKey::Path);
            texts(&run_query(&idx, r"C:\", &query, scope, sort, None))
        };
        let report = vec![r"C:\docs\sub\Report.PDF".to_string()];
        assert_eq!(found(r"proj\out\rep", None), report);
        let parsed = parse_query_with(
            r"proj\out\rep report",
            ParseOptions {
                match_path: true,
                ordered_terms: true,
                ..ParseOptions::default()
            },
        )
        .unwrap();
        let query = CompiledQuery::with_links(&parsed, &links, &[], &[]).unwrap();
        assert_eq!(
            texts(&run_query(
                &idx,
                r"C:\",
                &query,
                None,
                SortSpec::default(),
                None
            )),
            report
        );
        assert_eq!(found(r"proj\out\rep other\via\rep", None), report);
        assert!(found(r"proj\out\rep !other\via\rep", None).is_empty());
        assert!(found(r"proj\out\rep !C:\docs\", None).is_empty());
        assert!(found(r"report path:proj", None).is_empty());
        assert_eq!(found("report", Some(r"C:\proj\out")), report);
        assert_eq!(
            found("report", Some(r"C:\proj")),
            report,
            "the scope holds the junction"
        );
        // One term's own `case:` makes the scan read paths as stored, and
        // the scope and a plain path term still ignore case behind a link.
        assert_eq!(found("case:Report", Some(r"C:\proj")), report);
        assert_eq!(found(r"case:Report PROJ\out\rep", None), report);
        assert!(found("notes", Some(r"C:\proj")).is_empty());
    }

    #[test]
    fn path_candidates_preserve_matches_through_links_and_count_each_entry_once() {
        let mut index = sample_index();
        for n in 0..2048 {
            index.insert_enum(&enum_rec(
                frn(10_000 + n),
                NTFS_ROOT_FRN,
                &format!("unrelated_{n}"),
                false,
            ));
        }
        let links = Links::new(vec![
            crate::links::FolderLink {
                link: r"C:\proj\out".into(),
                target: r"C:\docs\sub".into(),
            },
            crate::links::FolderLink {
                link: r"C:\again\out".into(),
                target: r"C:\docs\sub".into(),
            },
        ]);
        for text in [
            r"proj\out\rep",
            r"proj\out\",
            r"*\out\*.pdf",
            r"C:\proj\out\Report.PDF",
            r"C:\proj\out\*.pdf",
            r"docs\sub\rep",
            r"*\docs\*.pdf",
            r"C:\*\sub\*",
            r"docs\sub\rep|proj\out\rep",
            r"proj\out\rep !missing",
            // A regular expression walks from a part of its literal between
            // separators, from each of its literals, folded, and not when
            // the root's name holds the part.
            r"regex:DOCS\\sub\\rep",
            r"regex:notes\.|report\.",
            r"regex:RÉPORT",
            r"regex:^c:\\",
        ] {
            let parsed = parse_query_with(
                text,
                ParseOptions {
                    match_path: true,
                    ..ParseOptions::default()
                },
            )
            .unwrap();
            let query = CompiledQuery::with_links(&parsed, &links, &[], &[]).unwrap();
            let seen = SeenBy::Everything;
            let never = AtomicBool::new(false);
            let actual = scan(&index, r"C:\", &query, None, &seen, &never);
            let mut full = Scan::new(&index, r"C:\", &query, &seen, &never);
            for entry in index
                .live_entries()
                .filter(|&entry| !index.is_synthetic(entry))
            {
                full.visit::<false>(entry, &[]);
            }
            let sorted = |scan: Scan<'_, '_>| {
                let mut entries: Vec<_> = scan.records.iter().map(|record| record.idx()).collect();
                entries.sort_unstable();
                entries
            };
            assert_eq!(sorted(actual), sorted(full), "{text}");
        }
    }

    /// The evaluator reads what the parser writes for `!` and `|`: a clause
    /// passes when any of its terms does, and a negated term
    /// when its test fails, except that a size test of an unknown size fails
    /// either way. Only a clause of one positive name term may drive the
    /// folded-arena scan: `guide|main` driven by `guide` would never reach
    /// `main.cs`, and `!readme` driven by `readme` would find nothing.
    #[test]
    fn clauses_are_ors_of_possibly_negated_terms() {
        let idx = docs_index();
        let guide = r"C:\repo\docs\guide.MD";
        let main = r"C:\repo\src\main.cs";
        let file = || term(false, Test::Kind(Kind::File));
        assert_eq!(
            paths_of(
                &idx,
                query_of(vec![vec![
                    term(false, name("guide")),
                    term(false, name("main"))
                ]])
            ),
            [guide, main]
        );
        assert_eq!(
            paths_of(
                &idx,
                query_of(vec![vec![term(true, name("readme"))], vec![file()]])
            ),
            [guide, main]
        );
        assert_eq!(
            paths_of(
                &idx,
                query_of(vec![
                    vec![term(true, Test::Extension(vec!["MD".to_string()]))],
                    vec![file()]
                ])
            ),
            [main]
        );

        // Every size and date in the fixture is unknown, so neither a date
        // test nor its negation matches.
        let any_date = Test::DateModified(DateRange {
            min: i64::MIN,
            max: i64::MAX,
        });
        assert!(paths_of(&idx, query_of(vec![vec![term(true, any_date)]])).is_empty());
        let big = || {
            Test::Size(SizeRange {
                min: 2,
                max: u64::MAX,
            })
        };
        assert!(paths_of(&idx, query_of(vec![vec![term(true, big())]])).is_empty());
        assert_eq!(
            paths_of(
                &idx,
                query_of(vec![vec![term(false, big()), term(false, name("guide"))]])
            ),
            [guide]
        );
    }

    /// Every term costs each candidate a test under the index read lock, so
    /// compiling refuses a query past the cap rather than holding the lock
    /// for minutes. It counts each `ext:` value, and a clause without terms
    /// as one, because a query from the pipe can hold any number of either.
    #[test]
    fn queries_through_links_keep_the_user_term_limit() {
        let text = |names: usize, exts: usize| {
            let exts: Vec<String> = (0..exts).map(|i| format!("e{i}")).collect();
            format!("{} ext:{}", vec!["a"; names].join(" "), exts.join(";"))
        };
        let compile = |query: &ParsedQuery| CompiledQuery::new(query).err();
        assert_eq!(compile(&parse_query(&text(200, 56)).unwrap()), None);
        let links = Links::new(vec![crate::links::FolderLink {
            link: r"C:\scope\alias".into(),
            target: r"D:\data".into(),
        }]);
        assert!(
            CompiledQuery::with_links(
                &parse_query(&text(200, 56)).unwrap(),
                &links,
                &[r"C:\scope"],
                &[]
            )
            .is_ok()
        );
        assert_eq!(
            CompiledQuery::with_links(
                &parse_query(&text(200, 57)).unwrap(),
                &links,
                &[r"C:\scope"],
                &[]
            )
            .err(),
            Some(QueryError::TooManyTerms(257))
        );
        assert_eq!(
            compile(&parse_query(&text(200, 57)).unwrap()),
            Some(QueryError::TooManyTerms(257))
        );
        assert_eq!(
            compile(&query_of(vec![Vec::new(); 257])),
            Some(QueryError::TooManyTerms(257))
        );
    }

    /// A regular expression arrives from any local user, so one that is
    /// malformed, compiles past the size limit, or comes with more than the
    /// cap allows is refused before the query runs. A pattern a person
    /// writes, with Unicode classes repeated, still fits.
    #[test]
    fn a_malformed_or_oversized_regex_is_refused() {
        let regexes = |patterns: &[&str]| {
            query_of(
                patterns
                    .iter()
                    .map(|p| vec![term(false, Test::NameRegex(p.to_string()))])
                    .collect(),
            )
        };
        let refusal = |patterns: &[&str]| CompiledQuery::new(&regexes(patterns)).err();
        for pattern in ["(", r"\w{1000}"] {
            assert!(
                matches!(
                    refusal(&[pattern]),
                    Some(QueryError::Malformed(Malformed::Regex(_)))
                ),
                "{pattern}"
            );
        }
        assert_eq!(refusal(&[r"\w{20}"]), None);
        assert_eq!(refusal(&["a"; MAX_QUERY_REGEXES]), None);
        assert_eq!(
            refusal(&["a"; MAX_QUERY_REGEXES + 1]),
            Some(QueryError::TooManyRegexes(MAX_QUERY_REGEXES + 1))
        );
    }

    /// The parser wraps a test in at most one [`Test::Cased`], and only one
    /// that reads case, but a request can wrap any test, more than once. A
    /// cap that misses what is inside would let it compile past the limits.
    #[test]
    fn a_wrapped_test_counts_toward_the_caps() {
        let cased = |match_case, test| Test::Cased {
            match_case,
            test: Box::new(test),
        };
        let regex = || cased(true, cased(false, Test::NameRegex("a".to_owned())));
        let regexes = (0..=MAX_QUERY_REGEXES)
            .map(|_| vec![term(false, regex())])
            .collect();
        assert_eq!(
            CompiledQuery::new(&query_of(regexes)).err(),
            Some(QueryError::TooManyRegexes(MAX_QUERY_REGEXES + 1))
        );
        let extensions = cased(false, Test::Extension(vec!["a".to_owned(); 257]));
        assert_eq!(
            CompiledQuery::new(&query_of(vec![vec![term(false, extensions)]])).err(),
            Some(QueryError::TooManyTerms(257))
        );
    }

    mod untrusted {
        use super::*;
        use crate::proto::{Decoded, Request, Returns, SearchRequest, decode_request};
        use proptest::prelude::*;

        fn arb_test() -> impl Strategy<Value = Test> {
            let text = || "[a-zA-Z.*?\\\\/ ]{0,6}";
            // Always valid: letters, `.` and escaped backslashes.
            let regex = || r"([a-c.]|\\\\){0,4}";
            let cases = prop_oneof![
                4 => Just(Vec::<bool>::new()),
                1 => prop::collection::vec(any::<bool>(), 1..3),
            ];
            let test = prop_oneof![
                text().prop_map(Test::Name),
                text().prop_map(Test::Path),
                text().prop_map(Test::NameWildcard),
                text().prop_map(Test::PathWildcard),
                text().prop_map(Test::Parent),
                text().prop_map(Test::NameWholeWord),
                text().prop_map(Test::PathWholeWord),
                text().prop_map(Test::NameWordStart),
                text().prop_map(Test::PathWordStart),
                text().prop_map(Test::NameStart),
                text().prop_map(Test::PathStart),
                (prop::collection::vec(text(), 0..3), any::<bool>()).prop_map(
                    |(terms, match_path)| Test::Ordered {
                        terms,
                        term_match: TermMatch::WordStart,
                        match_path,
                    }
                ),
                regex().prop_map(Test::NameRegex),
                regex().prop_map(Test::PathRegex),
                prop::collection::vec(text(), 0..3).prop_map(Test::Extension),
                (any::<u64>(), any::<u64>())
                    .prop_map(|(min, max)| Test::Size(SizeRange { min, max })),
                (0u64..5, 0u64..5).prop_map(|(min, max)| Test::Depth(SizeRange { min, max })),
                (any::<u64>(), any::<u64>()).prop_map(|(min, max)| Test::Repeats {
                    range: SizeRange { min, max }
                }),
                prop_oneof![Just(Kind::File), Just(Kind::Folder)].prop_map(Test::Kind),
                (any::<i64>(), any::<i64>())
                    .prop_map(|(min, max)| Test::DateModified(DateRange { min, max })),
                "[rhsdavxntlcoieupm]{0,3}".prop_map(|letters| Test::Attributes(
                    Attributes::from_letters(&letters).expect("every letter is an attribute")
                )),
                prop::collection::vec(
                    (text(), any::<bool>())
                        .prop_map(|(path, left_out)| FolderChoice { path, left_out }),
                    0..3,
                )
                .prop_map(Test::Folders),
            ];
            (test, cases).prop_map(|(test, cases)| {
                cases
                    .into_iter()
                    .fold(test, |test, match_case| Test::Cased {
                        match_case,
                        test: Box::new(test),
                    })
            })
        }

        /// Up to 5 clauses of up to 4 terms, so every query is under the cap.
        fn arb_query() -> impl Strategy<Value = ParsedQuery> {
            let term =
                (any::<bool>(), arb_test()).prop_map(|(negated, test)| Term { negated, test });
            let clause = prop::collection::vec(term, 0..4).prop_map(|terms| Clause { terms });
            (prop::collection::vec(clause, 0..5), any::<bool>()).prop_map(
                |(clauses, match_case)| ParsedQuery {
                    clauses,
                    match_case,
                },
            )
        }

        proptest! {
            /// A query arrives from any local user, so the daemon runs every
            /// combination of clauses, terms, negations and scope; a panic
            /// would end the query. The totals count what a page counts.
            #[test]
            fn any_query_runs_and_its_totals_count_its_matches(
                query in arb_query(),
                scoped in any::<bool>(),
            ) {
                let idx = docs_index();
                let query = match CompiledQuery::new(&query) {
                    Err(QueryError::TooManyRegexes(_)) => return Ok(()),
                    compiled => compiled.expect("under the term cap, with valid regexes"),
                };
                let page = run_query(&idx, r"C:\", &query, scoped.then_some(r"C:\repo"), SortSpec::default(), None);
                let scope = scoped.then(|| resolve_scope(&idx, b"repo", false).expect("repo exists"));
                let totals = run_totals(&idx, r"C:\", &query, scope.as_slice(), &SeenBy::Everything, &AtomicBool::new(false)).expect("no size is known").totals;
                prop_assert_eq!(totals.count(), page.total);
            }

            /// A scoped search finds the same entries however far its walk
            /// goes before it prices the scan: walked to the end, or given
            /// up for the names the pricing found, or for the scan that a
            /// path term or a filter falls back to. A walk that kept its
            /// records, or names reused from the pricing that missed some,
            /// would change the answer only for big folders. Each finds what
            /// testing every entry finds, so a depth bound that stops the
            /// walk too early is caught. Several folders share the walk's
            /// limit, so a walk that stops in the second folder, or a scan
            /// that tests only the first, is caught too.
            #[test]
            fn a_scope_finds_the_same_walked_or_scanned(query in arb_query()) {
                let idx = docs_index();
                let query = match CompiledQuery::new(&query) {
                    Err(QueryError::TooManyRegexes(_)) => return Ok(()),
                    compiled => compiled.expect("under the term cap, with valid regexes"),
                };
                let folder = |path: &[u8]| resolve_scope(&idx, path, false).expect("the folder exists");
                let never = AtomicBool::new(false);
                for scope in [vec![folder(b"repo")], vec![folder(b"docs"), folder(br"repo\src")]] {
                    let found = |floor| {
                        let mut scan = Scan::new(&idx, r"C:\", &query, &SeenBy::Everything, &never);
                        scan.run(r"C:\", &scope, floor);
                        let mut found: Vec<EntryIdx> = scan.records.iter().map(|r| r.idx()).collect();
                        found.sort_unstable();
                        found
                    };
                    let walked = found(usize::MAX);
                    for floor in [0, 1, 2, 5] {
                        prop_assert_eq!(&found(floor), &walked, "floor {} of {:?}", floor, scope);
                    }
                    let mut every = Scan::new(&idx, r"C:\", &query, &SeenBy::Everything, &never);
                    for entry in idx.live_entries() {
                        if !idx.is_synthetic(entry) {
                            every.visit::<false>(entry, &scope);
                        }
                    }
                    let mut tested: Vec<EntryIdx> = every.records.iter().map(|r| r.idx()).collect();
                    tested.sort_unstable();
                    prop_assert_eq!(&walked, &tested, "{:?}", scope);
                }
            }

            /// A search request arrives as JSON from the pipe, so any bytes
            /// can arrive; they must decode to a refusal or a query the
            /// daemon compiles and runs, never a panic.
            #[test]
            fn a_corrupted_search_request_errors_instead_of_panicking(
                query in arb_query(),
                patches in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
                cut in any::<prop::sample::Index>(),
            ) {
                let request = Request::Search(SearchRequest {
                    query,
                    scope: None,
                    more_scopes: Vec::new(),
                    returns: Returns::Totals,
                    my_permissions: false,
                });
                let mut json = serde_json::to_vec(&request).expect("serializes");
                let len = json.len();
                for (at, byte) in &patches {
                    json[at.index(len)] = *byte;
                }
                json.truncate(cut.index(len + 1));
                if let Ok(Decoded { request: Request::Search(search), .. }) = decode_request(&json)
                    && let Ok(query) = CompiledQuery::new(&search.query)
                {
                    let _ = run_totals(&docs_index(), r"C:\", &query, &[], &SeenBy::Everything, &AtomicBool::new(false));
                }
            }
        }
    }

    // -- result order -------------------------------------------------------

    fn add_file(
        idx: &mut VolumeIndex,
        f: Frn,
        links: &[(Frn, &str)],
        size: Option<u64>,
        mtime: Option<i64>,
    ) {
        use crate::layout::{LayoutFile, LayoutName};
        idx.insert_layout(&LayoutFile {
            frn: f,
            attributes: 0x20,
            size,
            mtime_ft: mtime,
            created_ft: None,
            changed_ft: None,
            security: None,
            names: links
                .iter()
                .map(|&(parent_frn, name)| LayoutName {
                    parent_frn,
                    name: name.as_bytes().to_vec(),
                    dos_only: false,
                })
                .collect(),
        });
    }

    /// Every way two hits can tie or nearly tie: es path order against a byte
    /// compare (`a~qx7zv` against `a\qx7zv`, `a` against `a b`), equal sizes and
    /// dates, an unknown size, names equal after folding, and one file with
    /// two links of the same name.
    fn order_index() -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        let root = NTFS_ROOT_FRN;
        for r in [
            enum_rec(frn(100), root, "P", true),
            enum_rec(frn(101), frn(100), "a", true),
            enum_rec(frn(102), frn(100), "a b", true),
            enum_rec(frn(103), frn(101), "x", true),
        ] {
            idx.insert_enum(&r);
        }
        add_file(
            &mut idx,
            frn(200),
            &[(frn(100), "a~qx7zv")],
            Some(10),
            Some(5),
        );
        add_file(
            &mut idx,
            frn(201),
            &[(frn(101), "qx7zv")],
            Some(10),
            Some(5),
        );
        add_file(
            &mut idx,
            frn(202),
            &[(frn(102), "QX7ZV")],
            Some(30),
            Some(7),
        );
        add_file(&mut idx, frn(203), &[(frn(103), "qx7zv")], None, None);
        add_file(
            &mut idx,
            frn(204),
            &[(frn(101), "link.qx7zv"), (frn(102), "link.qx7zv")],
            Some(10),
            Some(5),
        );
        add_file(
            &mut idx,
            frn(205),
            &[(frn(102), "b.qx7zv")],
            Some(10),
            Some(5),
        );
        idx
    }

    fn all_sorts() -> Vec<SortSpec> {
        let mut sorts = Vec::new();
        for key in [
            SortKey::Name,
            SortKey::Path,
            SortKey::Size,
            SortKey::DateModified,
            SortKey::Extension,
        ] {
            for dir in [SortDir::Asc, SortDir::Desc] {
                sorts.push(SortSpec { key, dir });
            }
        }
        sorts
    }

    /// The full path of every row of `out`, in its order.
    fn texts(out: &QueryOutcome) -> Vec<String> {
        out.rows
            .iter()
            .map(|row| crate::wtf8::to_string_lossy(&row.path))
            .collect()
    }

    /// The rows of `answers` on the volumes of `indexes`, read as pages of
    /// `page_rows`, with `between` run on the indexes before each page after
    /// the first, and the total the last page reports.
    fn read_pages(
        reply: &mut Reply,
        indexes: &mut [&mut VolumeIndex],
        page_rows: usize,
        mut between: impl FnMut(usize, &mut [&mut VolumeIndex]),
    ) -> (Vec<String>, u64) {
        let mut paths = Vec::new();
        for page in 0.. {
            if page > 0 {
                between(page, indexes);
            }
            let held: Vec<Option<&VolumeIndex>> = indexes
                .iter()
                .enumerate()
                .map(|(v, i)| reply.reads_volume(v).then_some(&**i))
                .collect();
            let mut taken = 0;
            let more = reply.fill(&held, usize::MAX, |row, names| {
                if taken == page_rows {
                    return false;
                }
                taken += 1;
                let mut path = Vec::new();
                names.full_path_into(row.folder, row.name, &mut path);
                paths.push(crate::wtf8::to_string_lossy(&path));
                true
            });
            if !more {
                break;
            }
        }
        (paths, reply.total())
    }

    /// The rows of one volume's `answer`, read as one page.
    fn read_all(answer: VolumeRows, index: &mut VolumeIndex) -> (Vec<String>, u64) {
        let mut reply = Reply::new(vec![(answer, SeenBy::Everything)], 0, None);
        read_pages(&mut reply, &mut [index], usize::MAX, |_, _| {})
    }

    fn delete(f: Frn) -> ParsedUsnRecord {
        ParsedUsnRecord {
            reason: USN_REASON_FILE_DELETE,
            ..enum_rec(f, frn(100), "", false)
        }
    }

    fn rename(f: Frn, parent: Frn, name: &str, is_dir: bool) -> ParsedUsnRecord {
        ParsedUsnRecord {
            reason: USN_REASON_RENAME_NEW_NAME,
            ..enum_rec(f, parent, name, is_dir)
        }
    }

    /// `-sort path` orders by parent folder, then name, as
    /// [`SortKey::Path`] documents. `P\a~qx7zv` sits in `P`, so it comes before
    /// everything in `P\a`, though `\` sorts before `~` in a byte compare of
    /// the whole path.
    #[test]
    fn path_order_is_parent_folder_then_name() {
        let idx = order_index();
        let parsed = compiled("qx7zv");
        let out = run_query(
            &idx,
            r"C:\",
            &parsed,
            None,
            SortSpec::default_for(SortKey::Path),
            None,
        );
        assert_eq!(
            texts(&out),
            [
                r"C:\P\a~qx7zv",
                r"C:\P\a\link.qx7zv",
                r"C:\P\a\qx7zv",
                r"C:\P\a b\b.qx7zv",
                r"C:\P\a b\link.qx7zv",
                r"C:\P\a b\QX7ZV",
                r"C:\P\a\x\qx7zv",
            ]
        );
    }

    /// An unknown size or date sorts last whichever way the key runs.
    #[test]
    fn unknown_sizes_and_dates_sort_last() {
        let idx = order_index();
        let parsed = compiled("qx7zv");
        for sort in all_sorts() {
            if matches!(sort.key, SortKey::Size | SortKey::DateModified) {
                let out = run_query(&idx, r"C:\", &parsed, None, sort, None);
                assert_eq!(texts(&out).last().unwrap(), r"C:\P\a\x\qx7zv", "{sort:?}");
            }
        }
    }

    /// A limited query is a prefix of the same query without a limit, under
    /// every sort, and the name ranks change no order: without them every
    /// name key is equal, so [`compare`] alone orders each run of equal
    /// primary keys.
    #[test]
    fn a_limited_query_is_a_prefix_of_the_unlimited_one() {
        let unranked = order_index();
        let mut ranked = order_index();
        ranked.rank_names();
        for query in ["qx7zv", ""] {
            let parsed = compiled(query);
            for sort in all_sorts() {
                let unlimited = texts(&run_query(&ranked, r"C:\", &parsed, None, sort, None));
                assert_eq!(
                    texts(&run_query(&unranked, r"C:\", &parsed, None, sort, None)),
                    unlimited,
                    "{query:?} {sort:?}: the ranks changed the order"
                );
                for k in 0..=unlimited.len() {
                    let page = run_query(&ranked, r"C:\", &parsed, None, sort, Some(k as u32));
                    assert_eq!(texts(&page), unlimited[..k], "{query:?} {sort:?} -n {k}");
                }
            }
        }
    }

    /// A limited list stays the start of the full one when a run of equal
    /// keys crosses its end: the files share one name, size and date, and
    /// their file IDs fall as their entries rise, so only [`compare`] puts
    /// them in order, and the quickselect leaves part of the run on each side
    /// of the cut.
    #[test]
    fn a_tie_run_across_the_limit_keeps_a_limited_list_the_start_of_the_full_one() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for (i, name) in ["d", "e", "f"].iter().enumerate() {
            idx.insert_enum(&enum_rec(frn(100 + i as u64), NTFS_ROOT_FRN, name, true));
        }
        for i in 0..24u64 {
            let file = frn(900 - i);
            let name = if i % 3 == 0 { "SAME.txt" } else { "same.txt" };
            idx.insert_enum(&enum_rec(file, frn(100 + i % 3), name, false));
            idx.set_stat(file, 7, 70);
        }
        idx.insert_enum(&enum_rec(frn(950), frn(100), "other.txt", false));
        idx.rank_names();
        let parsed = compiled("txt");
        for sort in all_sorts() {
            let unlimited = texts(&run_query(&idx, r"C:\", &parsed, None, sort, None));
            assert_eq!(unlimited.len(), 25);
            for k in 0..=unlimited.len() {
                let page = run_query(&idx, r"C:\", &parsed, None, sort, Some(k as u32));
                assert_eq!(texts(&page), unlimited[..k], "{sort:?} -n {k}");
            }
        }
    }

    /// A folder inside another matching folder adds to the count but not to
    /// the folders' bytes, because its size is already in its parent's; the
    /// status bar would otherwise show `docs` and `docs\sub` as 8,392
    /// bytes. A file with no size is counted apart, and after a size pass
    /// that stopped the folders' bytes are only a lower bound. A limit that
    /// keeps one record still sums every match.
    #[test]
    fn a_nested_folder_adds_its_count_but_not_its_size() {
        let mut idx = sample_index();
        idx.insert_enum(&enum_rec(frn(105), frn(101), "unread.bin", false));
        idx.compute_folder_sizes();
        let parsed = compiled("");
        let sums = |idx: &VolumeIndex, limit: Option<u32>| {
            find_matches(
                idx,
                "",
                &parsed,
                &[],
                SortSpec::default(),
                limit,
                true,
                &SeenBy::Everything,
                &AtomicBool::new(false),
            )
            .origin
            .sums
            .expect("the search asked for sums")
        };
        for limit in [None, Some(1)] {
            assert_eq!(
                sums(&idx, limit),
                MatchSums {
                    files: 4,
                    file_bytes: 4096 + 200 + 2 * 1024 * 1024,
                    files_without_size: 1,
                    folders: 2,
                    folder_bytes: 4096 + 200,
                    folder_bytes_at_least: false,
                },
                "-n {limit:?}"
            );
        }
        idx.record_size_pass_stopped();
        assert!(sums(&idx, None).folder_bytes_at_least);
    }

    /// Matches whose index got new entry indexes between the two locks, as
    /// `optimize_storage` gives them once a removed entry left a slot, make
    /// no rows, because their records would name other entries. An
    /// `optimize_storage` with no free slot moves no entry, so it keeps a
    /// search's matches.
    #[test]
    fn matches_from_an_index_that_changed_make_no_rows() {
        let mut idx = sample_index();
        let parsed = compiled("");
        let matches = |idx: &VolumeIndex| {
            find_matches(
                idx,
                "",
                &parsed,
                &[],
                SortSpec::default(),
                None,
                false,
                &SeenBy::Everything,
                &AtomicBool::new(false),
            )
            .order()
        };
        let kept = matches(&idx);
        idx.optimize_storage();
        assert!(kept.read_rows(&idx).is_ok(), "no entry moved");
        let ordered = matches(&idx);
        idx.apply_batch(&Batch::of(&[delete(frn(103))]));
        idx.optimize_storage();
        assert_eq!(ordered.read_rows(&idx).err(), Some(IndexChanged));
    }

    /// An entry removed between the two locks is left out, and out of the
    /// total, so `gozler` does not report the answer as cut short; the tie
    /// runs never read its slot, which names no name. The rows are then fewer
    /// than the limit. With a limit of one, the scan keeps no record of the
    /// removed entry, which still leaves the total.
    #[test]
    fn an_entry_removed_between_the_locks_is_left_out_of_the_rows_and_the_total() {
        let sort = SortSpec::default_for(SortKey::Size);
        let parsed = compiled("");
        for (limit, rows) in [
            (3, &["photo.JPG", "docs\\sub\\Report.PDF"][..]),
            (1, &["photo.JPG"][..]),
        ] {
            let mut idx = sample_index();
            let ordered = find_matches(
                &idx,
                "",
                &parsed,
                &[],
                sort,
                Some(limit),
                false,
                &SeenBy::Everything,
                &AtomicBool::new(false),
            )
            .order();
            idx.apply_batch(&Batch::of(&[delete(frn(103))]));
            let answer = ordered
                .read_rows(&idx)
                .expect("the index kept its entry indexes");
            let (paths, total) = read_all(answer, &mut idx);
            assert_eq!(paths, rows, "-n {limit}");
            assert_eq!(total, 4, "-n {limit}");
        }
    }

    /// A slot that a new file took over between the two locks names a match
    /// that died, so that row is left out and counted out of the total,
    /// instead of showing the new file, which the search never matched.
    #[test]
    fn a_slot_reused_between_the_locks_is_left_out() {
        let mut idx = sample_index();
        let parsed = compiled("");
        let sort = SortSpec::default();
        let ordered = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order();
        let notes = idx.head_of(frn(103));
        idx.apply_batch(&Batch::of(&[delete(frn(103))]));
        idx.apply_batch(&Batch::of(&[enum_rec(
            frn(300),
            NTFS_ROOT_FRN,
            "new.txt",
            false,
        )]));
        assert_eq!(idx.head_of(frn(300)), notes, "the new file took the slot");
        let answer = ordered.read_rows(&idx).expect("one reuse is kept");
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(
            paths,
            ["docs", "photo.JPG", "docs\\sub\\Report.PDF", "docs\\sub"]
        );
        assert_eq!(total, 4);
    }

    /// Past the reused slots the index keeps a note of, the second lock
    /// cannot tell which records name dead entries, so it makes no rows.
    #[test]
    fn more_reused_slots_than_the_index_keeps_make_no_rows() {
        let mut idx = sample_index();
        let parsed = compiled("");
        let ordered = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            SortSpec::default(),
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order();
        let mut last = frn(103);
        for i in 0..=crate::index::store::SLOTS_KEPT as u64 {
            let next = frn(1000 + i);
            idx.apply_batch(&Batch::of(&[delete(last)]));
            idx.apply_batch(&Batch::of(&[enum_rec(
                next,
                NTFS_ROOT_FRN,
                "churn.tmp",
                false,
            )]));
            last = next;
        }
        assert_eq!(ordered.read_rows(&idx).err(), Some(IndexChanged));
    }

    /// Past the changed slots the index keeps a note of, the second lock
    /// tests every match's slot, so an entry removed between the locks still
    /// leaves the total when the scan kept no record of it.
    #[test]
    fn an_entry_removed_past_the_note_of_changes_still_leaves_the_total() {
        let mut idx = sample_index();
        let parsed = compiled("");
        let ordered = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            SortSpec::default_for(SortKey::Size),
            Some(1),
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order();
        for i in 0..=crate::index::store::SLOTS_KEPT {
            let name = if i % 2 == 0 { "a.PDF" } else { "Report.PDF" };
            idx.apply_batch(&Batch::of(&[rename(frn(102), frn(101), name, false)]));
        }
        idx.apply_batch(&Batch::of(&[delete(frn(103))]));
        let answer = ordered.read_rows(&idx).expect("no slot was reused");
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(paths, ["photo.JPG"]);
        assert_eq!(total, 4);
    }

    /// `docs` with `a.txt`, `b.txt`, `c.txt` and `sub\d.txt`.
    fn docs_tree() -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "docs", true),
            enum_rec(frn(101), frn(100), "a.txt", false),
            enum_rec(frn(102), frn(100), "b.txt", false),
            enum_rec(frn(103), frn(100), "c.txt", false),
            enum_rec(frn(104), frn(100), "sub", true),
            enum_rec(frn(105), frn(104), "d.txt", false),
        ] {
            idx.insert_enum(&r);
        }
        idx
    }

    /// A row is the file when its page is read: a row deleted, or moved into
    /// a folder with no full path (one under lost+found, first copied when
    /// the page is read), after the rows were made is left out, and the total
    /// counts each out, so `gozler` does not report the answer as cut short.
    #[test]
    fn rows_deleted_or_without_a_path_at_their_page_are_left_out() {
        let mut idx = docs_tree();
        let parsed = compiled("");
        let sort = SortSpec::default();
        let answer = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        idx.apply_batch(&Batch::of(&[
            delete(frn(101)),
            // A folder whose parent the index does not know sits under
            // lost+found.
            enum_rec(frn(500), frn(999), "orphan", true),
            rename(frn(103), frn(500), "c.txt", false),
        ]));
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(
            paths,
            [r"docs\b.txt", r"docs\sub\d.txt", "docs", r"docs\sub"]
        );
        assert_eq!(total, 4);
    }

    /// A row moved out of the search's scope after the rows were made is left
    /// out, and the total counts it out.
    #[test]
    fn a_row_that_left_the_scope_before_its_page_is_left_out() {
        let mut idx = docs_tree();
        let parsed = compiled("");
        let sort = SortSpec::default();
        let docs = resolve_scope(&idx, b"docs", false).expect("docs exists");
        let answer = find_matches(
            &idx,
            "",
            &parsed,
            &[docs],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        idx.apply_batch(&Batch::of(&[rename(
            frn(102),
            NTFS_ROOT_FRN,
            "b.txt",
            false,
        )]));
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(
            paths,
            [r"docs\a.txt", r"docs\c.txt", r"docs\sub\d.txt", r"docs\sub"]
        );
        assert_eq!(total, 4);
    }

    /// A row shows the name its file has when the page is read, as
    /// Everything's list shows a renamed file.
    #[test]
    fn a_row_renamed_before_its_page_shows_its_new_name() {
        let mut idx = sample_index();
        let parsed = compiled("photo");
        let sort = SortSpec::default();
        let answer = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        idx.apply_batch(&Batch::of(&[rename(
            frn(104),
            NTFS_ROOT_FRN,
            "holiday.JPG",
            false,
        )]));
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(paths, ["holiday.JPG"]);
        assert_eq!(total, 1);
    }

    /// A folder whose slot another folder took over between two pages gives
    /// a row of the new folder its own path, not the path the first page
    /// copied for the slot.
    #[test]
    fn a_reused_folder_slot_gives_no_row_another_folders_path() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "A", true),
            enum_rec(frn(101), frn(100), "f1.txt", false),
            enum_rec(frn(102), frn(100), "f2.txt", false),
        ] {
            idx.insert_enum(&r);
        }
        let parsed = compiled("txt");
        let sort = SortSpec::default();
        let answer = find_matches(
            &idx,
            r"C:\",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        let a = idx.head_of(frn(100));
        let mut reply = Reply::new(vec![(answer, SeenBy::Everything)], 0, None);
        let (paths, total) = read_pages(&mut reply, &mut [&mut idx], 1, |_, indexes| {
            let idx = &mut *indexes[0];
            idx.apply_batch(&Batch::of(&[
                rename(frn(102), NTFS_ROOT_FRN, "f2.txt", false),
                delete(frn(101)),
                delete(frn(100)),
                enum_rec(frn(200), NTFS_ROOT_FRN, "B", true),
                rename(frn(102), frn(200), "f2.txt", false),
            ]));
            assert_eq!(idx.head_of(frn(200)), a, "B took A's slot");
        });
        assert_eq!(paths, [r"C:\A\f1.txt", r"C:\B\f2.txt"]);
        assert_eq!(total, 2);
    }

    /// A folder with no full path on one page sends its rows on a later page
    /// once it has one, as when the journal names the parent of a folder
    /// under lost+found: `sub` moves under a folder the index does not know
    /// before the first page, so `a1.txt` is left out, and that folder is
    /// created before the second page, so `d1.txt` is sent.
    #[test]
    fn a_folder_that_gets_a_path_again_sends_its_later_rows() {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for r in [
            enum_rec(frn(100), NTFS_ROOT_FRN, "sub", true),
            enum_rec(frn(101), frn(100), "a1.txt", false),
            enum_rec(frn(102), NTFS_ROOT_FRN, "b.txt", false),
            enum_rec(frn(103), NTFS_ROOT_FRN, "c.txt", false),
            enum_rec(frn(104), frn(100), "d1.txt", false),
        ] {
            idx.insert_enum(&r);
        }
        let parsed = compiled("txt");
        let sort = SortSpec::default();
        let answer = find_matches(
            &idx,
            r"C:\",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        idx.apply_batch(&Batch::of(&[rename(frn(100), frn(999), "sub", true)]));
        let mut reply = Reply::new(vec![(answer, SeenBy::Everything)], 0, None);
        let (paths, total) = read_pages(&mut reply, &mut [&mut idx], 1, |_, indexes| {
            indexes[0].apply_batch(&Batch::of(&[enum_rec(
                frn(999),
                NTFS_ROOT_FRN,
                "found",
                true,
            )]));
        });
        assert_eq!(paths, [r"C:\b.txt", r"C:\c.txt", r"C:\found\sub\d1.txt"]);
        assert_eq!(total, 3);
    }

    /// Rows whose index got new entry indexes after they were made are not
    /// sent, the total counts them out, and the reply says its index
    /// changed, which the daemon reports as an incomplete answer.
    #[test]
    fn rows_of_an_index_that_changed_after_they_were_made_are_not_sent() {
        let mut idx = sample_index();
        let parsed = compiled("");
        let sort = SortSpec::default();
        let answer = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            sort,
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        idx.apply_batch(&Batch::of(&[delete(frn(103))]));
        idx.optimize_storage();
        let mut reply = Reply::new(vec![(answer, SeenBy::Everything)], 0, None);
        let (paths, total) = read_pages(&mut reply, &mut [&mut idx], usize::MAX, |_, _| {});
        assert!(paths.is_empty());
        assert_eq!(total, 0);
        assert!(reply.index_changed());
    }

    /// The same holds across volumes. Each volume picks its own top `k`, and
    /// the reply merges them; the result equals the first `k` of every
    /// match merged. The two prefixes interleave in path order (`C:\mnt\P`
    /// sorts between `C:` and `C:\P`), and the identical fixtures make every
    /// name tie across volumes.
    #[test]
    fn a_limited_query_is_a_prefix_across_volumes() {
        let mut volumes = [(r"C:\", order_index()), (r"C:\mnt\", order_index())];
        let parsed = compiled("qx7zv");
        for sort in all_sorts() {
            let mut merged = |limit: Option<u32>| {
                let answers = volumes
                    .iter()
                    .map(|(prefix, idx)| {
                        let answer = find_matches(
                            idx,
                            prefix,
                            &parsed,
                            &[],
                            sort,
                            limit,
                            false,
                            &SeenBy::Everything,
                            &AtomicBool::new(false),
                        )
                        .order()
                        .read_rows(idx)
                        .expect("nothing changed");
                        (answer, SeenBy::Everything)
                    })
                    .collect();
                let mut reply = Reply::new(answers, 0, limit);
                let mut indexes: Vec<&mut VolumeIndex> =
                    volumes.iter_mut().map(|(_, idx)| idx).collect();
                read_pages(&mut reply, &mut indexes, usize::MAX, |_, _| {}).0
            };
            let unlimited = merged(None);
            assert_eq!(unlimited.len(), 14);
            for k in 0..=unlimited.len() {
                assert_eq!(merged(Some(k as u32)), unlimited[..k], "{sort:?} -n {k}");
            }
        }
    }

    /// A limited search over several volumes ends short, rather than send
    /// another volume's later row first, when a volume whose limit cut off
    /// matches runs out of rows because one was left out. With `-n 3`, `C:`
    /// keeps `a c d` of `a c d e`, and `c` is deleted before the first page:
    /// sending `D:\f.txt` next would skip `e`, and the window's next chunk
    /// would show `f` again. Both a merge by comparison and volumes that
    /// follow each other end there.
    #[test]
    fn a_volume_out_of_rows_before_its_limit_ends_the_reply() {
        let files = |names: &[&str]| {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, name) in names.iter().enumerate() {
                idx.insert_enum(&enum_rec(frn(100 + i as u64), NTFS_ROOT_FRN, name, false));
            }
            idx
        };
        let parsed = compiled("txt");
        for sort in [SortSpec::default(), SortSpec::default_for(SortKey::Path)] {
            let mut c = files(&["a.txt", "c.txt", "d.txt", "e.txt"]);
            let mut d = files(&["f.txt"]);
            let answers: Vec<(VolumeRows, SeenBy)> = [(&c, r"C:\"), (&d, r"D:\")]
                .into_iter()
                .map(|(idx, prefix)| {
                    let answer = find_matches(
                        idx,
                        prefix,
                        &parsed,
                        &[],
                        sort,
                        Some(3),
                        false,
                        &SeenBy::Everything,
                        &AtomicBool::new(false),
                    )
                    .order()
                    .read_rows(idx)
                    .expect("nothing changed");
                    (answer, SeenBy::Everything)
                })
                .collect();
            c.apply_batch(&Batch::of(&[delete(frn(101))]));
            let mut reply = Reply::new(answers, 0, Some(3));
            let (paths, total) =
                read_pages(&mut reply, &mut [&mut c, &mut d], usize::MAX, |_, _| {});
            assert_eq!(paths, [r"C:\a.txt", r"C:\d.txt"], "{sort:?}");
            assert_eq!(total, 4, "{sort:?}");
        }
    }

    /// A row skipped for the offset counts against a page's rows, so an
    /// offset far into the matches, such as a pipe client's `u32::MAX`, is
    /// skipped a page at a time instead of under one hold of the lock: each
    /// page skips at most its rows, and goes out empty with more to come.
    #[test]
    fn an_offset_is_skipped_a_page_of_rows_at_a_time() {
        let idx = docs_tree();
        let parsed = compiled("txt");
        let answer = find_matches(
            &idx,
            "",
            &parsed,
            &[],
            SortSpec::default(),
            None,
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order()
        .read_rows(&idx)
        .expect("nothing changed");
        let mut reply = Reply::new(vec![(answer, SeenBy::Everything)], 3, None);
        let mut pages: Vec<Vec<String>> = Vec::new();
        loop {
            let mut page = Vec::new();
            let more = reply.fill(&[Some(&idx)], 2, |row, _| {
                page.push(crate::wtf8::to_string_lossy(row.name));
                true
            });
            pages.push(page);
            if !more {
                break;
            }
        }
        assert_eq!(pages, [vec![], vec!["d.txt".to_string()]]);
    }

    /// A file of [`packed_keys_agree_with_the_result_order`]: its name, which
    /// of three folders holds it, its size and its date.
    type KeyFile = (String, u64, Option<u64>, Option<i64>);

    fn key_file() -> impl Strategy<Value = KeyFile> {
        (
            "[aAb.~ ]{1,3}",
            0u64..3,
            prop_oneof![
                Just(None),
                Just(Some(0)),
                Just(Some(u64::MAX - 1)),
                (0u64..3).prop_map(Some),
            ],
            prop_oneof![
                Just(None),
                Just(Some(i64::MIN + 1)),
                Just(Some(i64::MAX)),
                (-1i64..2).prop_map(Some),
            ],
        )
    }

    proptest! {
        /// When one match's packed keys are smaller than another's, the
        /// result order puts it first, under every sort and in both
        /// directions, or the sort prints rows out of that order. Names are
        /// ranked, then more are added, some of them new spellings of ranked
        /// names, and some are released; sizes and dates include 0, unknown
        /// and their extremes. Names with a `.` give extensions, and the
        /// folders give the path sort several folder ranks.
        #[test]
        fn packed_keys_agree_with_the_result_order(
            ranked in prop::collection::vec(key_file(), 1..16),
            added in prop::collection::vec(key_file(), 0..8),
            removed in prop::collection::vec(any::<prop::sample::Index>(), 0..4),
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, name) in ["d", "D e", "~"].iter().enumerate() {
                idx.insert_enum(&enum_rec(frn(100 + i as u64), NTFS_ROOT_FRN, name, true));
            }
            let mut files = Vec::new();
            let mut add = |idx: &mut VolumeIndex, batch: &[KeyFile]| {
                for (name, folder, size, mtime) in batch {
                    let file = frn(1000 + files.len() as u64);
                    idx.insert_enum(&enum_rec(file, frn(100 + folder), name, false));
                    idx.set_stat(file, size.unwrap_or(u64::MAX), mtime.unwrap_or(i64::MIN));
                    files.push(file);
                }
            };
            add(&mut idx, &ranked);
            idx.rank_names();
            add(&mut idx, &added);
            let deletes: Vec<ParsedUsnRecord> = removed
                .iter()
                .map(|at| ParsedUsnRecord {
                    reason: crate::usn::record::USN_REASON_FILE_DELETE,
                    ..enum_rec(files[at.index(files.len())], NTFS_ROOT_FRN, "", false)
                })
                .collect();
            idx.apply_batch(&Batch::of(&deletes));

            let parsed = compiled("");
            for sort in all_sorts() {
                let ordered = find_matches(&idx, r"C:\", &parsed, &[], sort, None, false, &SeenBy::Everything, &AtomicBool::new(false)).order();
                let ranked = |record| Ranked { index: &idx, sort, record };
                for &a in &ordered.records {
                    for &b in &ordered.records {
                        if a.keys() < b.keys() {
                            prop_assert_eq!(
                                compare(sort, &ranked(a), &ranked(b)),
                                core::cmp::Ordering::Less,
                                "{:?}: {:?} against {:?}",
                                sort,
                                idx.entry(a.idx()).name(),
                                idx.entry(b.idx()).name(),
                            );
                        }
                    }
                }
            }
        }
    }

    // -- oracle property test --------------------------------------------

    use proptest::prelude::*;

    /// A flat index of random-named files at the root.
    fn flat_index(names: &[String]) -> VolumeIndex {
        let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
        for (i, n) in names.iter().enumerate() {
            idx.insert_enum(&enum_rec(frn(1000 + i as u64), NTFS_ROOT_FRN, n, false));
        }
        idx
    }

    /// Naive oracle: a file matches iff its folded name contains every folded
    /// term as a substring.
    fn oracle(names: &[String], terms: &[String]) -> BTreeSet<String> {
        names
            .iter()
            .filter(|n| {
                let fn_ = crate::fold::fold_accents(n.as_bytes());
                terms.iter().all(|t| {
                    let ft = crate::fold::fold_accents(t.as_bytes());
                    fn_.windows(ft.len().max(1)).any(|w| w == ft.as_slice()) || ft.is_empty()
                })
            })
            .cloned()
            .collect()
    }

    use std::collections::BTreeSet;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        /// The engine's name-term matching agrees with the naive oracle over
        /// random corpora and needles (mixed case, unicode letters).
        #[test]
        fn matcher_agrees_with_oracle(
            names in prop::collection::vec("[a-zA-Zçğ0-9._]{1,10}", 1..30),
            terms in prop::collection::vec("[a-zA-Zçğ]{1,4}", 0..3),
        ) {
            // Names must be unique so a path set is a faithful comparison.
            let mut uniq: Vec<String> = Vec::new();
            for (i, n) in names.iter().enumerate() {
                uniq.push(format!("{n}_{i}"));
            }
            let idx = flat_index(&uniq);
            let query = terms.join(" ");
            let parsed = compiled(&query);
            let out = run_query(&idx, "", &parsed, None, SortSpec::default(), None);
            let engine: BTreeSet<String> = texts(&out).into_iter().collect();
            prop_assert_eq!(engine, oracle(&uniq, &terms));
        }

        /// Path terms with a separator, negated or not, of AND and OR
        /// clauses, find exactly the entries whose full path, built by
        /// walking to the root, passes them: over random trees that include
        /// orphans, which have no path, names that hold a separator, as only
        /// a program that writes past Windows can store them, and a root
        /// mounted nowhere, so a test that decides a path from its folder's
        /// path and the name misses none of them.
        #[test]
        fn path_terms_agree_with_a_naive_full_path_search(
            parents in prop::collection::vec(0usize..14, 1..40),
            names in prop::collection::vec("[a-cA-C\\\\]{1,3}", 40),
            query in "!?[a-cA-C]{0,2}\\\\[a-cA-C]{0,2}([ |]!?[a-cA-C]{0,2}\\\\[a-cA-C]{0,2}){0,2}",
            mount_prefix in prop::sample::select(&[r"C:\", ""][..]),
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, &p) in parents.iter().enumerate() {
                let parent = match p {
                    p if p < i => frn(1000 + p as u64),
                    12 => frn(999), // never inserted: an orphan's parent
                    _ => NTFS_ROOT_FRN,
                };
                idx.insert_enum(&enum_rec(frn(1000 + i as u64), parent, &names[i], i % 3 != 0));
            }
            let parsed = parse_query(&query).unwrap();
            let compiled = CompiledQuery::new(&parsed).unwrap();
            let out = run_query(&idx, mount_prefix, &compiled, None, SortSpec::default(), None);
            let engine: BTreeSet<String> = texts(&out).into_iter().collect();

            let mut code_points = CodePointBuf::new();
            let mut naive = BTreeSet::new();
            for e in idx.live_entries().filter(|&e| !idx.is_synthetic(e)) {
                let mut rel = Vec::new();
                if idx.path_of(e, &mut rel) != crate::index::PathStatus::Ok {
                    continue;
                }
                let full = [mount_prefix.as_bytes(), &rel].concat();
                let folded = crate::fold::fold_accents(&full);
                let passes = parsed.clauses.iter().all(|clause| {
                    clause.terms.iter().any(|term| {
                        let Ok(Check::Text(Target::Path, matcher)) = Check::new(&term.test, false)
                        else {
                            panic!("a term with a separator is a path text term");
                        };
                        matcher.matches(&folded, &mut code_points) != term.negated
                    })
                });
                if passes {
                    naive.insert(crate::wtf8::to_string_lossy(&full));
                }
            }
            prop_assert_eq!(engine, naive);
        }

        /// With -p, terms without a separator, negated or not, of AND and OR
        /// clauses, ordered or not, in each match mode, and wildcards, which
        /// one name decides only as `*a` or `*a*`, find exactly the entries
        /// whose full path, built by walking to the root, passes them. The
        /// root's name `C:` holds `c` and starts every path, a root mounted
        /// nowhere leaves the path to start with the name below it, folders
        /// hold the matches below them, and orphans have no path, so a
        /// component walk or test that misses any of them fails.
        #[test]
        fn match_path_terms_agree_with_a_test_of_the_full_path(
            parents in prop::collection::vec(0usize..14, 1..80),
            names in prop::collection::vec("[a-cA-C ]{1,3}", 80),
            query in "!?[a-cA-C*?]{1,3}([ |]!?[a-cA-C*?]{1,3}){0,2}",
            term_match in prop::sample::select(&[
                TermMatch::Anywhere,
                TermMatch::WholeWords,
                TermMatch::WordStart,
                TermMatch::NameStart,
            ][..]),
            match_case: bool,
            ordered_terms: bool,
            mount_prefix in prop::sample::select(&[r"C:\", ""][..]),
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, &p) in parents.iter().enumerate() {
                let parent = match p {
                    p if p < i => frn(1000 + p as u64),
                    12 => frn(999), // never inserted: an orphan's parent
                    _ => NTFS_ROOT_FRN,
                };
                idx.insert_enum(&enum_rec(frn(1000 + i as u64), parent, &names[i], i % 3 != 0));
            }
            let options = ParseOptions {
                match_case,
                match_path: true,
                term_match,
                ordered_terms,
                ..ParseOptions::default()
            };
            let parsed = parse_query_with(&query, options).unwrap();
            let compiled = CompiledQuery::new(&parsed).unwrap();
            let out = run_query(&idx, mount_prefix, &compiled, None, SortSpec::default(), None);
            let engine: BTreeSet<String> = texts(&out).into_iter().collect();

            let mut code_points = CodePointBuf::new();
            let mut naive = BTreeSet::new();
            for e in idx.live_entries().filter(|&e| !idx.is_synthetic(e)) {
                let mut rel = Vec::new();
                if idx.path_of(e, &mut rel) != crate::index::PathStatus::Ok {
                    continue;
                }
                let full = [mount_prefix.as_bytes(), &rel].concat();
                let text = if match_case { full.clone() } else { crate::fold::fold_accents(&full) };
                let passes = parsed.clauses.iter().all(|clause| {
                    clause.terms.iter().any(|term| {
                        let Ok(Check::Text(Target::Path, matcher)) = Check::new(&term.test, match_case)
                        else {
                            panic!("-p makes every term a path text term");
                        };
                        matcher.matches(&text, &mut code_points) != term.negated
                    })
                });
                if passes {
                    naive.insert(crate::wtf8::to_string_lossy(&full));
                }
            }
            prop_assert_eq!(engine, naive);
        }

        /// Name terms, negated or not, of AND and OR clauses, ordered or
        /// not, in each match mode and with Match case on or off, find
        /// exactly the entries whose name passes them. The name scan proves
        /// a word-start, whole-word or name-start term by where its hit
        /// lies, and with Match case it scans the folded names for the
        /// lowercase of the text, where folding drops an accent after a
        /// letter: a hit tested at the wrong edge, or a fold that hides a
        /// raw match, fails this.
        #[test]
        fn name_terms_agree_with_a_test_of_every_name(
            names in prop::collection::vec(
                "[a-cA-C _.]{0,2}(e\u{301}|é|É)?[a-cA-C]{1,2}[ _.]?",
                1..40,
            ),
            query in "!?[a-cA-Cé*?]{1,3}([ |]!?[a-cA-Cé*?]{1,3}){0,2}",
            term_match in prop::sample::select(&[
                TermMatch::Anywhere,
                TermMatch::WholeWords,
                TermMatch::WordStart,
                TermMatch::NameStart,
            ][..]),
            match_case: bool,
            ordered_terms: bool,
        ) {
            let idx = flat_index(&names);
            let options = ParseOptions {
                match_case,
                term_match,
                ordered_terms,
                ..ParseOptions::default()
            };
            let parsed = parse_query_with(&query, options).unwrap();
            let compiled = CompiledQuery::new(&parsed).unwrap();
            let out = run_query(&idx, "", &compiled, None, SortSpec::default(), None);
            let mut engine = texts(&out);
            engine.sort_unstable();

            let mut code_points = CodePointBuf::new();
            let mut naive: Vec<String> = names
                .iter()
                .filter(|name| {
                    let text = if match_case {
                        name.as_bytes().to_vec()
                    } else {
                        crate::fold::fold_accents(name.as_bytes())
                    };
                    parsed.clauses.iter().all(|clause| {
                        clause.terms.iter().any(|term| {
                            let Ok(Check::Text(Target::Name, matcher)) =
                                Check::new(&term.test, match_case)
                            else {
                                panic!("without -p every term tests the name");
                            };
                            matcher.matches(&text, &mut code_points) != term.negated
                        })
                    })
                })
                .cloned()
                .collect();
            naive.sort_unstable();
            prop_assert_eq!(engine, naive);
        }
    }

    /// The rows, the total and the sums of `text` over `index`, below no
    /// folder, sorted by `sort` and cut at `limit`.
    fn page_of(
        index: &mut VolumeIndex,
        text: &str,
        sort: SortSpec,
        limit: u32,
    ) -> (Vec<String>, u64, Option<MatchSums>) {
        let matches = find_matches(
            index,
            "",
            &compiled(text),
            &[],
            sort,
            Some(limit),
            true,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        );
        let sums = matches.origin.sums;
        let answer = matches.order().read_rows(index).expect("nothing changed");
        let (paths, total) = read_all(answer, index);
        (paths, total, sums)
    }

    /// The empty search sorted by name, which takes its rows from the names
    /// in the order of their keys and matches every entry, counts out of its
    /// total an entry removed between the two locks, and no entry made
    /// since: neither one in a slot the index added nor one in the slot
    /// that the removed entry left.
    #[test]
    fn the_empty_search_by_name_counts_only_its_matches_that_still_live() {
        let mut idx = sample_index();
        idx.rank_names();
        let ordered = find_matches(
            &idx,
            "",
            &compiled(""),
            &[],
            SortSpec::default(),
            Some(2),
            false,
            &SeenBy::Everything,
            &AtomicBool::new(false),
        )
        .order();
        idx.apply_batch(&Batch::of(&[enum_rec(
            frn(300),
            NTFS_ROOT_FRN,
            "added.txt",
            false,
        )]));
        let notes = idx.head_of(frn(103));
        idx.apply_batch(&Batch::of(&[delete(frn(103))]));
        idx.apply_batch(&Batch::of(&[enum_rec(
            frn(301),
            NTFS_ROOT_FRN,
            "reused.txt",
            false,
        )]));
        assert_eq!(idx.head_of(frn(301)), notes, "the new file took the slot");
        let answer = ordered.read_rows(&idx).expect("one reuse is kept");
        let (paths, total) = read_all(answer, &mut idx);
        assert_eq!(paths, ["docs"], "notes.txt, the second row, is gone");
        assert_eq!(total, 4);
    }

    proptest! {
        /// A search sorted by name that the names alone decide, the empty
        /// search or a name term, walks the names in the order of their keys
        /// instead of keying each entry, and gives the rows, the total and
        /// the sums of a search that tests each entry, in both directions and
        /// at each limit. Names are ranked, then more are added, some of them
        /// new spellings of ranked names, whose keys equal theirs, and some
        /// files are removed, so the walk meets unranked and dead names, and
        /// a limit that cuts a run of equal keys must keep the run whole.
        /// The terms match many names or few of many entries, so a walk of
        /// every name and a sort of the matched names both run.
        #[test]
        fn a_search_by_name_that_names_decide_finds_what_testing_every_entry_finds(
            term in prop::sample::select(vec!["", "a", "ab", "bb"]),
            ranked in prop::collection::vec(("[aAb]{1,2}", any::<bool>()), 1..12),
            added in prop::collection::vec(("[aAb]{1,2}", any::<bool>()), 0..6),
            removed in prop::collection::vec(any::<prop::sample::Index>(), 0..3),
            limit in 0u32..8,
            descending: bool,
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            let mut files = Vec::new();
            let mut next = 1000;
            let mut folder = NTFS_ROOT_FRN;
            let mut add = |idx: &mut VolumeIndex, batch: &[(String, bool)]| {
                for (name, is_dir) in batch {
                    let entry = frn(next);
                    idx.insert_enum(&enum_rec(entry, folder, name, *is_dir));
                    if *is_dir {
                        folder = entry;
                    } else {
                        idx.set_stat(entry, next, 0);
                        files.push(entry);
                    }
                    next += 1;
                }
            };
            add(&mut idx, &ranked);
            idx.rank_names();
            add(&mut idx, &added);
            if !files.is_empty() {
                let deletes: Vec<ParsedUsnRecord> =
                    removed.iter().map(|at| delete(files[at.index(files.len())])).collect();
                idx.apply_batch(&Batch::of(&deletes));
            }
            idx.compute_folder_sizes();
            prop_assert!(!idx.has_orphans(), "only files were removed");

            let dir = if descending { SortDir::Desc } else { SortDir::Asc };
            let sort = SortSpec { key: SortKey::Name, dir };
            let walked = page_of(&mut idx, term, sort, limit);
            let tested = page_of(&mut idx, &format!("{term} file:|folder:"), sort, limit);
            prop_assert_eq!(walked, tested);
        }

        /// A filter of one column, a size, a date or the kind, reads its
        /// column of every slot before it visits an entry, and finds what
        /// testing every entry finds: over folders, unknown sizes and dates,
        /// ranges that hold no value, and the free slots of removed entries,
        /// which keep their values.
        #[test]
        fn a_filter_of_one_column_finds_what_testing_every_entry_finds(
            entries in prop::collection::vec(
                (any::<bool>(), prop::option::of(0u64..4), prop::option::of(0i64..4)),
                1..20,
            ),
            removed in prop::collection::vec(any::<prop::sample::Index>(), 0..4),
            test in prop_oneof![
                (0u64..4, 0u64..4).prop_map(|(min, max)| Test::Size(SizeRange { min, max })),
                (0i64..4, 0i64..4)
                    .prop_map(|(min, max)| Test::DateModified(DateRange { min, max })),
                any::<bool>().prop_map(|folder| {
                    Test::Kind(if folder { Kind::Folder } else { Kind::File })
                }),
            ],
            negated: bool,
            files_too: bool,
            sizes_kept: bool,
        ) {
            let mut idx = VolumeIndex::new(NTFS_ROOT_FRN);
            for (i, (is_dir, size, mtime)) in entries.iter().enumerate() {
                let entry = frn(1000 + i as u64);
                idx.insert_enum(&enum_rec(entry, NTFS_ROOT_FRN, &format!("e{i}"), *is_dir));
                idx.set_stat(entry, size.unwrap_or(u64::MAX), mtime.unwrap_or(i64::MIN));
            }
            let deletes: Vec<ParsedUsnRecord> = removed
                .iter()
                .map(|at| delete(frn(1000 + at.index(entries.len()) as u64)))
                .collect();
            idx.apply_batch(&Batch::of(&deletes));
            if sizes_kept {
                idx.compute_folder_sizes();
            }
            let mut clauses = vec![vec![term(negated, test)]];
            if files_too {
                clauses.push(vec![term(false, Test::Kind(Kind::File))]);
            }
            let query = CompiledQuery::new(&query_of(clauses)).unwrap();
            let never = AtomicBool::new(false);
            let seen = SeenBy::Everything;
            let mut every = Scan::new(&idx, r"C:\", &query, &seen, &never);
            for entry in idx.live_entries().filter(|&e| !idx.is_synthetic(e)) {
                every.visit::<false>(entry, &[]);
            }
            let sorted = |scan: Scan<'_, '_>| {
                let mut entries: Vec<_> = scan.records.iter().map(|r| r.idx()).collect();
                entries.sort_unstable();
                entries
            };
            let found = sorted(scan(&idx, r"C:\", &query, None, &seen, &never));
            prop_assert_eq!(found, sorted(every));
        }
    }
}
