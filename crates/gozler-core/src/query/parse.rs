//! Query tokenizer and grammar for gozler's search syntax.
//!
//! Supported: space-separated terms (implicit AND), `"quoted phrases"`,
//! `*`/`?` wildcards (anchored to the whole name), path terms (a term
//! containing `\` or `/`, quoted or not, or a `path:` value; a path term with
//! a wildcard is anchored to the whole full path), the functions in
//! `SEARCH_FUNCTIONS`, `!` before a term to exclude it, and `|` between terms
//! to match either. As in es, `|` binds tighter than the space, so `a|b c` is
//! `(a or b) and c`, and quotes make operators and spaces plain text, also in
//! a function's value: `path:"C:\Program Files"`. In a `regex:` value, `|`
//! and `!` belong to the expression without quotes.
//!
//! The parser writes every path the way the daemon compares it: `/` becomes
//! `\`, and a path term that starts with `.\` or `..\`, and a relative
//! `parent:` folder, are joined to the working directory
//! ([`ParseOptions::working_dir`]). A regular expression is never rewritten.
//!
//! A `dm:` value is resolved to UTC bounds here, from the query start
//! ([`ParseOptions::query_start`]), by the date resolver in `dates`.
//!
//! `<` and `>` group expressions. Nesting and Boolean distribution are bounded
//! before expanding clauses, so a short query cannot exhaust the parser.
//!
//! The parser turns the text into a [`ParsedQuery`], which the client sends to
//! the daemon as it is: AND-ed clauses, each an OR of terms. Apart from those
//! paths, terms keep the text as typed; the daemon folds them when it
//! compiles the query ([`super::CompiledQuery`]).

use super::dates::{DateField, DateRange, QueryStart, date_range};
use crate::attributes::Attributes;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Folder,
}

/// An inclusive byte-size range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeRange {
    pub min: u64,
    pub max: u64,
}

impl SizeRange {
    pub fn contains(self, n: u64) -> bool {
        self.min <= n && n <= self.max
    }
}

/// A word that `size:` takes in place of a number, and the range it names.
pub struct SizeWord {
    /// The word, matched case-insensitively.
    pub word: &'static str,
    pub range: SizeRange,
}

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;

/// The size words, smallest first, as Everything defines them: each starts
/// above the previous one's maximum, so a size on a boundary has one word.
pub const SIZE_WORDS: &[SizeWord] = &[
    SizeWord {
        word: "empty",
        range: SizeRange { min: 0, max: 0 },
    },
    SizeWord {
        word: "tiny",
        range: SizeRange {
            min: 1,
            max: 10 * KB,
        },
    },
    SizeWord {
        word: "small",
        range: SizeRange {
            min: 10 * KB + 1,
            max: 100 * KB,
        },
    },
    SizeWord {
        word: "medium",
        range: SizeRange {
            min: 100 * KB + 1,
            max: MB,
        },
    },
    SizeWord {
        word: "large",
        range: SizeRange {
            min: MB + 1,
            max: 16 * MB,
        },
    },
    SizeWord {
        word: "huge",
        range: SizeRange {
            min: 16 * MB + 1,
            max: 128 * MB,
        },
    },
    SizeWord {
        word: "gigantic",
        range: SizeRange {
            min: 128 * MB + 1,
            max: u64::MAX,
        },
    },
];

/// A parsed query: the entries that match every clause.
///
/// The client sends it to the daemon as part of a
/// [`SearchRequest`](crate::proto::SearchRequest), so it is a wire type. A
/// new [`Test`] variant is an addition: an older daemon skips a term it
/// cannot read and says so ([`decode_request`](crate::proto::decode_request)).
/// An unknown field here, in a [`Clause`] or in a [`Term`] refuses the
/// request, because the daemon cannot tell what it would change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParsedQuery {
    pub clauses: Vec<Clause>,
    /// Whether text terms match case-sensitively, after any `case:` directive.
    pub match_case: bool,
}

/// Terms of which at least one must match; a clause with no terms matches
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clause {
    pub terms: Vec<Term>,
}

impl Clause {
    /// A clause of one term that must match.
    pub(crate) fn single(test: Test) -> Self {
        Clause {
            terms: vec![Term {
                negated: false,
                test,
            }],
        }
    }
}

/// One test, or with `negated` its opposite. Size and date comparisons never
/// match unknown values, negated or not, so an unread file is not reported as
/// small. [`Test::Unknown`] tests missing metadata explicitly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub negated: bool,
    pub test: Test,
}

/// What a [`Term`] tests. Text is as typed, apart from paths, which hold `\`
/// separators and no relative form; the daemon folds it unless the query
/// matches case. A struct variant with a field the daemon does not know
/// fails to decode, so the daemon skips its term instead of ignoring the
/// field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Test {
    /// The name contains this text.
    Name(String),
    /// The full path contains this text.
    Path(String),
    /// The whole name matches this pattern of `*` and `?`.
    NameWildcard(String),
    /// The whole full path matches this pattern of `*` and `?`.
    PathWildcard(String),
    /// The entry is directly in this folder: its full path without its last
    /// separator and name equals this absolute path, a trailing separator
    /// ignored. From protocol 3.
    Parent(String),
    /// The name contains this text as a whole word: with no letter or digit
    /// right before or after it. From protocol 4.
    NameWholeWord(String),
    /// The full path contains this text as a whole word. From protocol 4.
    PathWholeWord(String),
    /// This regular expression, in the `regex` crate's syntax, matches
    /// somewhere in the name. From protocol 4.
    NameRegex(String),
    /// This regular expression matches somewhere in the full path. From
    /// protocol 4.
    PathRegex(String),
    /// The name contains this text where a word starts: at the start of the
    /// name, or after a character that is not a letter or digit. From
    /// protocol 7.
    NameWordStart(String),
    /// The full path contains this text where a word starts. From protocol 7.
    PathWordStart(String),
    /// The name starts with this text. From protocol 7.
    NameStart(String),
    /// The full path starts with this text. From protocol 7.
    PathStart(String),
    /// Positive bare literal terms in their typed order, without overlapping
    /// matches. [`TermMatch::NameStart`] anchors the first term and matches
    /// later terms at word starts; the other modes apply to every term.
    Ordered {
        terms: Vec<String>,
        term_match: TermMatch,
        match_path: bool,
    },
    /// The extension is one of these, without the dot, compared ignoring case
    /// whatever the query's case.
    Extension(Vec<String>),
    /// The file's size is in this range.
    Size(SizeRange),
    Kind(Kind),
    /// The date modified is in this range, resolved by the client from its
    /// clock and time zone. From protocol 5.
    DateModified(DateRange),
    /// The date created is in this range, resolved as for
    /// [`Test::DateModified`]. Only an index with Dates created on holds
    /// the dates. From protocol 13.
    DateCreated(DateRange),
    /// The date recently changed is in this range, resolved as for
    /// [`Test::DateModified`]: when Windows last changed the entry in any
    /// way, to the second. An addition within protocol 22, so an older
    /// gozlerd skips it.
    DateChanged(DateRange),
    /// The entry has every one of these attributes. From protocol 6.
    Attributes(Attributes),
    Unknown(Metadata),
    /// Length in UTF-16 code units, as Windows counts names and paths.
    Length {
        target: LengthTarget,
        range: SizeRange,
    },
    /// A folder with an immediate visible child whose name matches this text
    /// or whole-name wildcard pattern.
    Child(String),
    /// How many folders hold the entry, the root included, is in this range.
    /// From protocol 21.
    Depth(SizeRange),
    /// A folder whose count of entries directly in it, of `kind` or of every
    /// kind, is in this range. From protocol 21.
    ChildCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// A folder whose path ends in the same group of folder names, of any
    /// length, this many times in a row ([`RepeatTest`]). An addition within
    /// protocol 22, so an older gozlerd skips it.
    ///
    /// [`RepeatTest`]: crate::index::repeats::RepeatTest
    Repeats {
        range: SizeRange,
    },
    /// How many times the file's name in its folder, or the files directly
    /// in a folder, were written in the last hour (`docs/DESIGN.md`,
    /// "Writes"). An addition within protocol 22, so an older gozlerd skips
    /// it.
    Writes {
        range: SizeRange,
    },
    /// How many bytes those writes put on the disk, as for [`Test::Writes`].
    Written {
        range: SizeRange,
    },
    /// The nearest of these folders at or above the entry's real full path,
    /// if there is one, is not left out. A link does not reach a folder,
    /// because a caller that leaves a folder out means the files in it.
    /// From gozler 0.6.2, an addition within protocol 22, so the gozlerd of
    /// gozler 0.6.1 skips it.
    Folders(Vec<FolderChoice>),
    /// An entry with a visible relative of `kind`, or of every kind, whose
    /// name contains `text`, or matches it whole as a pattern of `*` and
    /// `?`. The variants from here on are additions within protocol 22,
    /// from gozler 0.6.3, so the gozlerd of gozler 0.6.2 skips them.
    Related {
        relation: Relation,
        kind: Option<Kind>,
        text: String,
    },
    /// An entry with a folder above it, the root left out, whose name
    /// contains this text or matches it whole as a pattern.
    AncestorName(String),
    /// A folder with this many files and folders of `kind`, or of every
    /// kind, at any depth below it, as the index counts them for `size:`.
    DescendantCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// An entry whose folder holds this many other visible entries of
    /// `kind`, or of every kind.
    SiblingCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// The name without its extension contains this text, or matches it
    /// whole as a pattern.
    Stem(String),
    /// The name contains this text with accents told apart, ignoring case
    /// unless the query matches case.
    Diacritics(String),
    /// A folder with a visible entry of `kind`, or of every kind, directly
    /// in it whose size is in this range.
    ChildSize {
        kind: Option<Kind>,
        range: SizeRange,
    },
    /// A folder with a visible entry of `kind`, or of every kind, directly
    /// in it whose date modified is in this range.
    ChildDateModified {
        kind: Option<Kind>,
        range: DateRange,
    },
    /// A folder whose visible files directly in it sum to a size in this
    /// range.
    TotalChildSize(SizeRange),
    /// The test, matching case or ignoring it as `match_case` says, whatever
    /// the query's `case:` says: a term's own `case:` or `nocase:`.
    Cased {
        match_case: bool,
        test: Box<Test>,
    },
}

/// Which relatives of an entry a [`Test::Related`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Relation {
    /// The entries at any depth below a folder.
    Descendant,
    /// The other entries of the entry's folder.
    Sibling,
    /// The entries of the entry's folder, the entry included.
    ParentChild,
    /// The entries of the folder above the entry's folder, that folder
    /// included.
    ParentSibling,
    /// The entries of any folder above the entry, the root included.
    AncestorChild,
    /// The entries of any folder above the entry's folder.
    AncestorSibling,
}

/// A folder of [`Test::Folders`]: an absolute path, and whether the search
/// leaves out what it holds or finds it again inside a left-out folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderChoice {
    pub path: String,
    pub left_out: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metadata {
    Size,
    DateModified,
    DateCreated,
    /// An addition within protocol 22, so an older gozlerd skips its term.
    DateChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LengthTarget {
    Name,
    FullPath,
}

impl Test {
    /// The test as a person types it, so a message can name it: the text of
    /// a text test, and a search function with its value where the value is
    /// text. A range shows only its function, such as `dm:`, because the
    /// client resolved what was typed, such as `today`, into numbers.
    pub fn typed(&self) -> String {
        let function = |function: Function| {
            let names = SEARCH_FUNCTIONS.iter().find(|f| f.function == function);
            format!("{}:", names.map_or("", |f| f.names[0]))
        };
        match self {
            Test::Name(text)
            | Test::Path(text)
            | Test::NameWildcard(text)
            | Test::PathWildcard(text)
            | Test::NameWholeWord(text)
            | Test::PathWholeWord(text)
            | Test::NameWordStart(text)
            | Test::PathWordStart(text)
            | Test::NameStart(text)
            | Test::PathStart(text) => text.clone(),
            Test::Parent(folder) => function(Function::Parent) + folder,
            Test::NameRegex(pattern) | Test::PathRegex(pattern) => {
                function(Function::Regex) + pattern
            }
            Test::Ordered { terms, .. } => terms.join(" "),
            Test::Extension(extensions) => function(Function::Ext) + &extensions.join(";"),
            Test::Size(_) => function(Function::Size),
            Test::Kind(kind) => function(Function::Kind(*kind)),
            Test::DateModified(_) => function(Function::Date(DateField::Modified)),
            Test::DateCreated(_) => function(Function::Date(DateField::Created)),
            Test::DateChanged(_) => function(Function::Date(DateField::Changed)),
            Test::Attributes(_) => function(Function::Attributes),
            Test::Unknown(metadata) => {
                let tested = match metadata {
                    Metadata::Size => Function::Size,
                    Metadata::DateModified => Function::Date(DateField::Modified),
                    Metadata::DateCreated => Function::Date(DateField::Created),
                    Metadata::DateChanged => Function::Date(DateField::Changed),
                };
                function(tested) + "unknown"
            }
            Test::Length { target, .. } => function(Function::Length(*target)),
            Test::Child(text) => function(Function::Child) + text,
            Test::Depth(_) => function(Function::Depth),
            Test::ChildCount { kind, .. } => function(Function::ChildCount(*kind)),
            Test::Repeats { .. } => function(Function::Repeats),
            Test::Writes { .. } => function(Function::Writes),
            Test::Written { .. } => function(Function::Written),
            // Only options make this test, and a list of folders is too long
            // for the message that names a skipped term.
            Test::Folders(_) => "--leave-out".to_owned(),
            Test::Related {
                relation,
                kind,
                text,
            } => function(Function::Related(*relation, *kind)) + text,
            Test::AncestorName(text) => function(Function::AncestorName) + text,
            Test::DescendantCount { kind, .. } => function(Function::DescendantCount(*kind)),
            Test::SiblingCount { kind, .. } => function(Function::SiblingCount(*kind)),
            Test::Stem(text) => function(Function::Stem) + text,
            Test::Diacritics(text) => function(Function::Diacritics) + text,
            Test::ChildSize { kind, .. } => function(Function::ChildSize(*kind)),
            Test::ChildDateModified { kind, .. } => function(Function::ChildDate(*kind)),
            Test::TotalChildSize(_) => function(Function::TotalChildSize),
            Test::Cased { match_case, test } => {
                let modifier = if *match_case { "case:" } else { "nocase:" };
                modifier.to_owned() + &test.typed()
            }
        }
    }

    /// Whether the test matches case, and the test itself: a term's own
    /// `case:` or `nocase:` decides, or else `query_case`, the query's. The
    /// parser writes at most one [`Test::Cased`] around a test, but a request
    /// can nest them; the outermost wins, as it does in a query's text. A
    /// test that names a folder never matches case, because Windows finds
    /// the folder however its name is typed.
    pub(crate) fn cased(&self, query_case: bool) -> (bool, &Test) {
        let mut own = None;
        let mut inner = self;
        while let Test::Cased { match_case, test } = inner {
            own = own.or(Some(*match_case));
            inner = test.as_ref();
        }
        let names_folder = matches!(inner, Test::Parent(_) | Test::Folders(_));
        (!names_folder && own.unwrap_or(query_case), inner)
    }

    /// The test without a term's own `case:` or `nocase:` around it.
    pub(crate) fn uncased(&self) -> &Test {
        self.cased(false).1
    }

    /// Whether the test compares text, so a term's own `case:` or `nocase:`
    /// changes what it matches.
    fn reads_case(&self) -> bool {
        matches!(
            self,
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
                | Test::Child(_)
                | Test::Related { .. }
                | Test::AncestorName(_)
                | Test::Stem(_)
                | Test::Diacritics(_)
        )
    }
}

impl ParsedQuery {
    /// Whether a term tests the writes or the Written, which a volume whose
    /// writes cover only part of the last hour can leave matches out of.
    pub fn tests_writes(&self) -> bool {
        self.clauses
            .iter()
            .flat_map(|c| &c.terms)
            .any(|t| matches!(t.test, Test::Writes { .. } | Test::Written { .. }))
    }

    /// How many plain words the query holds: text terms that stand alone, not
    /// negated and not one of an `|` alternative, so every one must match.
    pub fn plain_words(&self) -> usize {
        self.clauses
            .iter()
            .map(|clause| {
                let [
                    Term {
                        negated: false,
                        test,
                    },
                ] = clause.terms.as_slice()
                else {
                    return 0;
                };
                match test.uncased() {
                    Test::Ordered { terms, .. } => terms.len(),
                    Test::Name(_)
                    | Test::Path(_)
                    | Test::NameWildcard(_)
                    | Test::PathWildcard(_)
                    | Test::NameWholeWord(_)
                    | Test::PathWholeWord(_)
                    | Test::NameWordStart(_)
                    | Test::PathWordStart(_)
                    | Test::NameStart(_)
                    | Test::PathStart(_) => 1,
                    _ => 0,
                }
            })
            .sum()
    }

    /// Whether a term tests the date created, which only an index with
    /// Dates created on holds.
    pub fn tests_date_created(&self) -> bool {
        self.clauses.iter().flat_map(|c| &c.terms).any(|t| {
            matches!(
                t.test,
                Test::DateCreated(_) | Test::Unknown(Metadata::DateCreated)
            )
        })
    }

    /// `true` when no term tests text: the query matches everything its
    /// other tests let through.
    #[cfg(test)]
    pub(crate) fn is_text_empty(&self) -> bool {
        !self.clauses.iter().flat_map(|c| &c.terms).any(|t| {
            matches!(
                t.test,
                Test::Name(_)
                    | Test::Path(_)
                    | Test::NameWildcard(_)
                    | Test::PathWildcard(_)
                    | Test::NameWholeWord(_)
                    | Test::PathWholeWord(_)
                    | Test::NameRegex(_)
                    | Test::PathRegex(_)
                    | Test::NameWordStart(_)
                    | Test::PathWordStart(_)
                    | Test::NameStart(_)
                    | Test::PathStart(_)
                    | Test::Ordered { .. }
            )
        })
    }
}

/// A query that cannot be executed as written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    #[error("query: groups may nest at most {0} levels")]
    GroupDepth(usize),
    /// A `name:` term whose name is no search function; carries the name.
    #[error("unknown search function: {0}:")]
    UnknownFunction(String),
    /// A value or part of the query that does not parse.
    #[error("{0}")]
    Malformed(Malformed),
    /// A relative path, which only a working directory can resolve, in a
    /// query parsed without one; carries the path.
    #[error(
        "{0} is a relative path, and this query has no working directory to resolve it; give the full path"
    )]
    RelativePath(String),
    /// A `dm:` or `dc:` term in a query parsed without a query start to
    /// resolve it.
    #[error("{0} needs the time the search starts, and this query was parsed without one")]
    NoQueryStart(DateField),
    /// More terms than a query may hold; carries the query's count.
    #[error("the query has {0} terms; a query may have at most {max}", max = super::engine::MAX_QUERY_TERMS)]
    TooManyTerms(usize),
    /// More regular expressions than a query may hold; carries the query's
    /// count.
    #[error(
        "the query has {0} regular expressions; a query may have at most {max}",
        max = super::engine::MAX_QUERY_REGEXES
    )]
    TooManyRegexes(usize),
    /// More tests of related entries, such as `descendant:` or
    /// `sibling-count:`, than a query may hold; carries the query's count.
    #[error(
        "the query has {0} tests of related files and folders, such as descendant: or sibling:; a query may have at most {max}",
        max = super::engine::MAX_QUERY_RELATED
    )]
    TooManyRelated(usize),
}

/// What is wrong with a value or a part of the query that does not parse.
/// Each reason belongs to one search function or to the query, which its
/// message names first, ending in a colon, before what is wrong and how to
/// fix it. A `String` carries the text that is wrong, as typed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Malformed {
    /// A `<` or `>` without its pair, or a group with nothing in it; carries
    /// the column of the one at fault, counting characters from 1.
    #[error("query: use balanced < and > around a nonempty expression (column {column})")]
    Grouping { column: usize },
    #[error("length: {0} is not a character count; use a number, comparison or range")]
    Length(String),
    #[error("count: {0} is not a count; use a number, comparison or range")]
    Count(String),
    /// A `!` that does not start a term.
    #[error("query: ! must start a term; quote it to search for it")]
    MisplacedNot,
    /// A `!` with no term after it.
    #[error("query: ! needs a term after it")]
    NotWithoutTerm,
    /// A group in `<` and `>` as the value of a function that takes none;
    /// carries the function as typed, such as `ext:`.
    #[error("query: {0} takes no group; write it before each term, as in <{0}a|{0}b>")]
    GroupAsValue(String),
    /// A `|` without a term on each side.
    #[error("query: | needs a term on each side")]
    OrWithoutTerms,
    /// `!` or `|` applied to a term that tests nothing, such as `case:`.
    #[error("query: {0} tests nothing, so ! and | cannot apply to it")]
    OperatorOnNothing(String),
    #[error("size: {0} is not a size; write a number with kb, mb, gb or tb, such as 10mb")]
    Size(String),
    /// A date range whose lower value starts after its upper one.
    #[error("{0} {1} is a reversed range; write the earlier date first")]
    ReversedDates(DateField, String),
    /// A date before or after every date the resolver can hold.
    #[error("{0} {1} is out of range")]
    DateOutOfRange(DateField, String),
    /// `Ndays` without a number of days above 0.
    #[error("{0} {1} needs a number of days above 0")]
    Days(DateField, String),
    #[error("{0} {1} is not a date; use today, Ndays, lastweek, thismonth or YYYY-MM-DD")]
    Date(DateField, String),
    /// `parent:` without a folder.
    #[error("parent: needs a folder")]
    NoParentFolder,
    #[error(
        "attrib: {0} is not an attribute letter; the letters are {letters}",
        letters = Attributes::all_letters()
    )]
    AttributeLetter(char),
    /// A regular expression that does not compile, or compiles past its
    /// size limit; carries the `regex` crate's message, in English.
    #[error("regular expression: {0}")]
    Regex(String),
}

/// One search function: its names, what it does, and its line in the help.
pub(crate) struct SearchFunction {
    /// Names without the colon, matched case-insensitively. The first is the
    /// one the help lists first.
    pub(crate) names: &'static [&'static str],
    function: Function,
    /// The value the help shows after each name, such as `>1mb` for `size:`.
    pub(crate) example: &'static str,
    pub(crate) help: &'static str,
}

/// What a [`SearchFunction`] does to the query.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Function {
    Ext,
    Size,
    Length(LengthTarget),
    Child,
    Depth,
    ChildCount(Option<Kind>),
    Repeats,
    Writes,
    Written,
    Empty,
    Date(DateField),
    Path,
    Parent,
    NoPath,
    WholeWord,
    WordStart,
    NameStart,
    WholeName,
    Regex,
    Attributes,
    Kind(Kind),
    /// Handled by [`case_directive`] before the other functions; with a value
    /// it does not accept, `case:` is a modifier ([`modifiers`]).
    Case,
    /// A type macro: the files with one of these extensions, separated by
    /// `;`.
    Type(&'static str),
    Stem,
    EndWith,
    Diacritics,
    Ancestor,
    AncestorName,
    Related(Relation, Option<Kind>),
    DescendantCount(Option<Kind>),
    SiblingCount(Option<Kind>),
    ChildSize(Option<Kind>),
    ChildDate(Option<Kind>),
    TotalChildSize,
}

impl Function {
    /// Whether the function compares its value with a number or a date, as
    /// `size:<1mb` does: a `<` or `>` after its colon is part of the value,
    /// and the value may list several, as `size:1kb;2kb` and
    /// `size:<1kb|2kb>` do.
    fn compares(self) -> bool {
        matches!(
            self,
            Function::Size
                | Function::Date(_)
                | Function::Length(_)
                | Function::Depth
                | Function::ChildCount(_)
                | Function::Repeats
                | Function::Writes
                | Function::Written
                | Function::DescendantCount(_)
                | Function::SiblingCount(_)
                | Function::ChildSize(_)
                | Function::ChildDate(_)
                | Function::TotalChildSize
        )
    }
}

/// Every search function, in the order the help lists them. A `name:` token
/// that names none of them is refused ([`QueryError::UnknownFunction`]).
pub(crate) const SEARCH_FUNCTIONS: &[SearchFunction] = &[
    SearchFunction {
        names: &["ext"],
        function: Function::Ext,
        example: "cs;txt",
        help: "Extension is one in the list; `ext:*.cs` also works; `ext:` alone finds files without one",
    },
    SearchFunction {
        names: &["audio"],
        function: Function::Type(
            "aac;ac3;adt;adts;aif;aifc;aiff;amr;ape;au;cda;dts;ec3;fla;flac;lpcm;m1a;m2a;\
             m3u;m3u8;m4a;m4b;m4p;mid;midi;mka;mp2;mp3;mpa;mpc;oga;ogg;opus;ra;rmi;snd;\
             wav;wax;weba;wma",
        ),
        example: "",
        help: "Audio files, by Everything 1.5's list of 40 extensions such as mp3, flac and \
               wav; `audio:beatles` finds the ones that also match beatles, and \
               `audio:!live` the ones that do not match live",
    },
    SearchFunction {
        names: &["zip"],
        function: Function::Type(
            "7z;ace;arj;bz2;cab;gz;gzip;jar;r00;r01;r02;r03;r04;r05;r06;r07;r08;\
             r09;r10;r11;r12;r13;r14;r15;r16;r17;r18;r19;r20;r21;r22;r23;r24;r25;\
             r26;r27;r28;r29;rar;tar;tgz;z;zip;xz;zst;iso",
        ),
        example: "",
        help: "Archives, by Everything 1.5's list of extensions such as zip, 7z and rar, \
               and also xz, zst and iso; takes a value as `audio:` does",
    },
    SearchFunction {
        names: &["doc"],
        function: Function::Type(
            "asm;c;cc;chm;cpp;cs;css;csv;cxx;doc;docm;docx;dot;dotm;dotx;efu;epub;h;\
             hpp;htm;html;hxx;ini;java;js;json;lua;md;mht;mhtml;mobi;odp;ods;odt;ofd;\
             pdf;php;pl;potm;potx;ppam;pps;ppsm;ppsx;ppt;pptm;pptx;ps1xml;pssc;pub;py;\
             rtf;sldm;sldx;sql;tsv;txt;vb;vsd;wpd;wps;wri;xlam;xls;xlsb;xlsm;xlsx;\
             xltm;xltx;xml;xsl",
        ),
        example: "",
        help: "Documents, PDFs and text files, by Everything 1.5's list of extensions such \
               as docx, pdf and txt; takes a value as `audio:` does",
    },
    SearchFunction {
        names: &["exe"],
        function: Function::Type("bat;cmd;com;exe;msi;msp;msu;ps1;scr;vbs"),
        example: "",
        help: "Programs and installers: bat, cmd, com, exe, msi, msp, msu, ps1, scr and vbs; \
               takes a value as `audio:` does",
    },
    SearchFunction {
        names: &["image", "pic"],
        function: Function::Type(
            "ani;apng;avif;avifs;bmp;bpg;cur;dds;gif;heic;heics;heif;heifs;hif;ico;jfi;\
             jfif;jif;jpe;jpeg;jpg;jxl;jxr;pcx;png;psb;psd;svg;tga;tif;tiff;wdp;webp;wmf",
        ),
        example: "",
        help: "Photos and graphics, by Everything 1.5's list of extensions such as jpg, png \
               and svg; takes a value as `audio:` does",
    },
    SearchFunction {
        names: &["video"],
        function: Function::Type(
            "3g2;3gp;3gp2;3gpp;amv;asf;asx;avi;bdmv;bik;d2v;divx;drc;dsa;dsm;dss;dsv;evo;\
             f4v;flc;fli;flic;flv;hdmov;ifo;ivf;m1v;m2p;m2t;m2ts;m2v;m4v;mkv;mod;mov;mp2v;\
             mp4;mp4v;mpe;mpeg;mpg;mpls;mpv2;mpv4;mts;ogm;ogv;ogx;pss;pva;qt;ram;ratdvd;\
             rm;rmm;rmvb;roq;rpm;smil;smk;swf;tod;tp;tpr;ts;tts;uvu;vob;vp6;webm;wm;wmp;\
             wmv;wmx;wvx",
        ),
        example: "",
        help: "Movies and video clips, by Everything 1.5's list of extensions such as mp4, \
               mkv and avi; takes a value as `audio:` does",
    },
    SearchFunction {
        names: &["size"],
        function: Function::Size,
        example: ">1mb",
        help: "Size of a file, or of the files below a folder. Also accepts `<`, `<=`, `>=`, \
               `=`, ranges such as `1mb..10mb`, and `empty`, `tiny`, `small`, `medium`, \
               `large`, `huge` or `gigantic`; `empty` is 0 bytes. `unknown` finds files and \
               folders whose size is unknown",
    },
    SearchFunction {
        names: &["dm", "datemodified", "date-modified"],
        function: Function::Date(DateField::Modified),
        example: "today",
        help: "Date modified: `today`, `yesterday`, `YYYY-MM-DD`, `YYYY-MM`, `YYYY`, a month \
               or weekday name such as `may` or `wed`, the latest one, `mtd`, `qtd` or `ytd`, \
               `Nminutes`, `Nhours` or `Nh`, `Ndays` or `Nd`, `lastNdays`, `Nweeks` or `Nw`, \
               `Nmonths` or `Nyears`, or a calendar period such as `thisday`, `thisweek`, \
               `lastmonth`, `prev2weeks` or `next3days`. Also accepts `<`, `<=`, `>`, `>=`, \
               ranges such as `2026-01-01..2026-03-31` or `30days..7days`, which is 30 to 7 \
               days ago, and lists such as `2020;2024`; \
               `<7days` is newer than 7 days, `<2026` before 2026. `dm:!today` finds the known \
               dates that are not today, and `unknown` files and folders whose date is \
               unknown. `lastweek` is the previous calendar week; see `gozler --diff`",
    },
    SearchFunction {
        names: &["dc", "datecreated", "date-created"],
        function: Function::Date(DateField::Created),
        example: "today",
        help: "Date created, with the values of `dm:`; needs Dates created, on the window's \
               Settings > Index page",
    },
    SearchFunction {
        names: &["rc", "recentchange", "date-recently-changed"],
        function: Function::Date(DateField::Changed),
        example: "today",
        help: "Date recently changed: the last time Windows changed the file or folder in \
               any way, such as its contents, name, folder, attributes or permissions; takes \
               the values of `dm:`",
    },
    SearchFunction {
        names: &["path", "full-path"],
        function: Function::Path,
        example: "text",
        help: "Full path contains text; with `*` or `?`, the whole full path must match",
    },
    SearchFunction {
        names: &["parent"],
        function: Function::Parent,
        example: r"C:\repo",
        help: "Only the files and folders directly in this folder; a relative folder \
               starts from the current folder; with `*` or `?`, directly in every folder \
               whose whole full path matches, so `parent:*node_modules` finds what each \
               node_modules folder holds",
    },
    SearchFunction {
        names: &["ancestor"],
        function: Function::Ancestor,
        example: r"C:\repo",
        help: "The files and folders at any depth below this folder, which `;` separates \
               from more folders; a relative folder starts from the current folder; with \
               `*` or `?`, below every folder whose whole full path matches, so \
               `ancestor:*node_modules` finds everything in each node_modules folder",
    },
    SearchFunction {
        names: &["ancestor-name", "ancestorname"],
        function: Function::AncestorName,
        example: "src",
        help: "Files and folders with a folder above them whose name contains the text; \
               `*` and `?` match the whole name",
    },
    SearchFunction {
        names: &["nopath", "name"],
        function: Function::NoPath,
        example: "text",
        help: "Name contains text, also when other terms test the full path; \
               with `*` or `?`, the whole name must match",
    },
    SearchFunction {
        names: &["name-length", "namelen"],
        function: Function::Length(LengthTarget::Name),
        example: ">100",
        help: "Name length in UTF-16 characters; accepts comparisons and ranges such as `10..100`",
    },
    SearchFunction {
        names: &["full-path-length", "fullpathlen"],
        function: Function::Length(LengthTarget::FullPath),
        example: ">260",
        help: "Full path length in UTF-16 characters, including the drive or mount folder",
    },
    SearchFunction {
        names: &["child"],
        function: Function::Child,
        example: "Cargo.toml",
        help: "Folders that directly hold a file or folder whose name contains the text; `*` and `?` match the whole name",
    },
    SearchFunction {
        names: &["child-count", "childcount"],
        function: Function::ChildCount(None),
        example: ">100",
        help: "Folders with this many files and folders directly in them; accepts comparisons \
               and ranges; a folder you cannot open has no count",
    },
    SearchFunction {
        names: &["child-file-count", "childfilecount"],
        function: Function::ChildCount(Some(Kind::File)),
        example: "0",
        help: "Folders with this many files directly in them",
    },
    SearchFunction {
        names: &["child-folder-count", "childfoldercount"],
        function: Function::ChildCount(Some(Kind::Folder)),
        example: "0",
        help: "Folders with this many folders directly in them",
    },
    SearchFunction {
        names: &["descendant"],
        function: Function::Related(Relation::Descendant, None),
        example: "thumbs.db",
        help: "Folders with a file or folder at any depth below them whose name contains the \
               text; `*` and `?` match the whole name",
    },
    SearchFunction {
        names: &["descendant-file", "descendantfile"],
        function: Function::Related(Relation::Descendant, Some(Kind::File)),
        example: "*.sln",
        help: "Folders with a file at any depth below them whose name matches",
    },
    SearchFunction {
        names: &["descendant-folder", "descendantfolder"],
        function: Function::Related(Relation::Descendant, Some(Kind::Folder)),
        example: ".git",
        help: "Folders with a folder at any depth below them whose name matches",
    },
    SearchFunction {
        names: &["sibling"],
        function: Function::Related(Relation::Sibling, None),
        example: "Cargo.toml",
        help: "Files and folders that share their folder with another file or folder whose \
               name contains the text; `*` and `?` match the whole name",
    },
    SearchFunction {
        names: &["sibling-file", "siblingfile"],
        function: Function::Related(Relation::Sibling, Some(Kind::File)),
        example: "*.sln",
        help: "Files and folders that share their folder with another file whose name matches",
    },
    SearchFunction {
        names: &["sibling-folder", "siblingfolder"],
        function: Function::Related(Relation::Sibling, Some(Kind::Folder)),
        example: "src",
        help: "Files and folders that share their folder with another folder whose name \
               matches",
    },
    SearchFunction {
        names: &["parent-child", "parentchild", "child-name", "sibling-name"],
        function: Function::Related(Relation::ParentChild, None),
        example: "README.md",
        help: "Files and folders whose folder holds a file or folder whose name matches, \
               the file or folder itself included",
    },
    SearchFunction {
        names: &["parent-child-file", "parentchildfile"],
        function: Function::Related(Relation::ParentChild, Some(Kind::File)),
        example: "README.md",
        help: "Files and folders whose folder holds a file whose name matches",
    },
    SearchFunction {
        names: &["parent-child-folder", "parentchildfolder"],
        function: Function::Related(Relation::ParentChild, Some(Kind::Folder)),
        example: "src",
        help: "Files and folders whose folder holds a folder whose name matches",
    },
    SearchFunction {
        names: &["parent-sibling", "parentsibling"],
        function: Function::Related(Relation::ParentSibling, None),
        example: "docs",
        help: "Files and folders whose folder shares its own folder with a file or folder \
               whose name matches, their folder itself included",
    },
    SearchFunction {
        names: &["parent-sibling-file", "parentsiblingfile"],
        function: Function::Related(Relation::ParentSibling, Some(Kind::File)),
        example: "go.mod",
        help: "As `parent-sibling:`, for a file whose name matches",
    },
    SearchFunction {
        names: &["parent-sibling-folder", "parentsiblingfolder"],
        function: Function::Related(Relation::ParentSibling, Some(Kind::Folder)),
        example: "docs",
        help: "As `parent-sibling:`, for a folder whose name matches",
    },
    SearchFunction {
        names: &["ancestor-child", "ancestorchild"],
        function: Function::Related(Relation::AncestorChild, None),
        example: ".git",
        help: "Files and folders with a folder above them, the root included, that holds a \
               file or folder whose name matches",
    },
    SearchFunction {
        names: &["ancestor-child-file", "ancestorchildfile"],
        function: Function::Related(Relation::AncestorChild, Some(Kind::File)),
        example: "go.mod",
        help: "As `ancestor-child:`, for a file whose name matches",
    },
    SearchFunction {
        names: &["ancestor-child-folder", "ancestorchildfolder"],
        function: Function::Related(Relation::AncestorChild, Some(Kind::Folder)),
        example: ".git",
        help: "As `ancestor-child:`, for a folder whose name matches",
    },
    SearchFunction {
        names: &["ancestor-sibling", "ancestorsibling"],
        function: Function::Related(Relation::AncestorSibling, None),
        example: "Cargo.toml",
        help: "Files and folders with a folder above their folder that holds a file or \
               folder whose name matches",
    },
    SearchFunction {
        names: &["ancestor-sibling-file", "ancestorsiblingfile"],
        function: Function::Related(Relation::AncestorSibling, Some(Kind::File)),
        example: ".env",
        help: "As `ancestor-sibling:`, for a file whose name matches",
    },
    SearchFunction {
        names: &["ancestor-sibling-folder", "ancestorsiblingfolder"],
        function: Function::Related(Relation::AncestorSibling, Some(Kind::Folder)),
        example: "src",
        help: "As `ancestor-sibling:`, for a folder whose name matches",
    },
    SearchFunction {
        names: &["descendant-count", "descendantcount"],
        function: Function::DescendantCount(None),
        example: ">1000",
        help: "Folders with this many files and folders at any depth below them, as the \
               index counts them for `size:`; accepts comparisons and ranges, and alone \
               means any count but 0",
    },
    SearchFunction {
        names: &["descendant-file-count", "descendantfilecount"],
        function: Function::DescendantCount(Some(Kind::File)),
        example: "0",
        help: "Folders with this many files at any depth below them",
    },
    SearchFunction {
        names: &["descendant-folder-count", "descendantfoldercount"],
        function: Function::DescendantCount(Some(Kind::Folder)),
        example: "0",
        help: "Folders with this many folders at any depth below them",
    },
    SearchFunction {
        names: &["sibling-count", "siblingcount"],
        function: Function::SiblingCount(None),
        example: ">100",
        help: "Files and folders whose folder holds this many other files and folders; \
               accepts comparisons and ranges, and alone means any count but 0",
    },
    SearchFunction {
        names: &["sibling-file-count", "siblingfilecount"],
        function: Function::SiblingCount(Some(Kind::File)),
        example: "0",
        help: "Files and folders whose folder holds this many other files",
    },
    SearchFunction {
        names: &["sibling-folder-count", "siblingfoldercount"],
        function: Function::SiblingCount(Some(Kind::Folder)),
        example: "0",
        help: "Files and folders whose folder holds this many other folders",
    },
    SearchFunction {
        names: &["child-size", "childsize"],
        function: Function::ChildSize(None),
        example: ">1gb",
        help: "Folders with a file or folder directly in them whose size is in range; \
               takes the values of `size:`",
    },
    SearchFunction {
        names: &["child-file-size", "childfilesize"],
        function: Function::ChildSize(Some(Kind::File)),
        example: ">1gb",
        help: "Folders with a file directly in them whose size is in range",
    },
    SearchFunction {
        names: &["child-folder-size", "childfoldersize"],
        function: Function::ChildSize(Some(Kind::Folder)),
        example: ">1gb",
        help: "Folders with a folder directly in them whose size is in range",
    },
    SearchFunction {
        names: &["childdm", "child-date-modified", "childdatemodified"],
        function: Function::ChildDate(None),
        example: "today",
        help: "Folders with a file or folder directly in them modified in range; takes \
               the values of `dm:`",
    },
    SearchFunction {
        names: &[
            "childfiledm",
            "child-file-date-modified",
            "childfiledatemodified",
        ],
        function: Function::ChildDate(Some(Kind::File)),
        example: "today",
        help: "Folders with a file directly in them modified in range",
    },
    SearchFunction {
        names: &[
            "childfolderdm",
            "child-folder-date-modified",
            "childfolderdatemodified",
        ],
        function: Function::ChildDate(Some(Kind::Folder)),
        example: "today",
        help: "Folders with a folder directly in them modified in range",
    },
    SearchFunction {
        names: &["total-child-size", "totalchildsize"],
        function: Function::TotalChildSize,
        example: ">1gb",
        help: "Folders whose files directly in them add up to a size in range; takes the \
               values of `size:`",
    },
    SearchFunction {
        names: &["empty"],
        function: Function::Empty,
        example: "",
        help: "Folders with nothing directly in them; a folder you cannot open never counts as empty",
    },
    SearchFunction {
        names: &["depth", "parent-count", "parents"],
        function: Function::Depth,
        example: "2",
        help: "How many folders are above the file or folder, counting the drive's root, so C:\\Windows has 1; \
               accepts comparisons and ranges",
    },
    SearchFunction {
        names: &["repeats"],
        function: Function::Repeats,
        example: "4",
        help: "Folders whose path ends in the same group of folder names this many times in a \
               row, such as a\\b\\a\\b\\a\\b\\a\\b, which a step that copies a folder into itself \
               leaves; `repeats:4` means at least 4 times, `repeats:` alone at least twice, and \
               a range such as `repeats:2..3` an exact count",
    },
    SearchFunction {
        names: &["writes"],
        function: Function::Writes,
        example: ">100",
        help: "Files and folders written this many times in the last hour: a file's name in \
               its folder, a folder's files directly in it; accepts comparisons and ranges such \
               as `writes:10..50`; a value that may be counted low matches only when every \
               value it may be matches",
    },
    SearchFunction {
        names: &["written"],
        function: Function::Written,
        example: ">1gb",
        help: "Files and folders whose writes in the last hour put this many bytes on the \
               disk, counted as `writes:` counts; accepts the values of `size:`; matches \
               only what the known bytes prove: a value with unknown bytes, as from a cut or \
               a write inside a file, never matches `written:<1mb`, and matches `written:>1mb` only \
               when its known bytes pass 1 MB",
    },
    SearchFunction {
        names: &["ww"],
        function: Function::WholeWord,
        example: "word",
        help: "Name contains word, with no letter or digit right before or after it, \
               so `ww:log` finds app.log but not catalog; with `\\` or `/` in the value, \
               the full path must contain it",
    },
    SearchFunction {
        names: &["wordstart"],
        function: Function::WordStart,
        example: "ann",
        help: "A word in the name starts with ann, as in my_annual_report.pdf; \
               with `\\` or `/` in the value, it tests the full path",
    },
    SearchFunction {
        names: &["startwith"],
        function: Function::NameStart,
        example: "read",
        help: "Name starts with read; with `\\` or `/` in the value, it tests the full path",
    },
    SearchFunction {
        names: &["endwith", "end-with"],
        function: Function::EndWith,
        example: ".txt",
        help: "Name ends with .txt; with `\\` or `/` in the value, it tests the full path",
    },
    SearchFunction {
        names: &["stem"],
        function: Function::Stem,
        example: "report",
        help: "Name without its extension contains text; with `*` or `?`, the whole of it \
               must match; `stem:` alone finds the names that have one, which .gitignore \
               has not",
    },
    SearchFunction {
        names: &["diacritics"],
        function: Function::Diacritics,
        example: "café",
        help: "Name contains text with its accents, so `diacritics:café` does not find cafe; \
               every other term ignores accents",
    },
    SearchFunction {
        names: &["wfn", "wholefilename", "whole-filename", "whole", "entire"],
        function: Function::WholeName,
        example: "readme.txt",
        help: "Whole name matches, with `*` and `?` as wildcards; \
               `wfn:regex:pattern` matches the whole name as a regular expression",
    },
    SearchFunction {
        names: &["regex"],
        function: Function::Regex,
        example: r"^test\d+\.cs$",
        help: "Name matches a regular expression in Rust syntax; with `\\\\` in the \
               pattern, it tests the full path",
    },
    SearchFunction {
        names: &["attrib", "attributes", "attr"],
        function: Function::Attributes,
        example: "hs",
        help: "Has every attribute in the value, here hidden and system; letters in \
               either case; `!attrib:h` leaves out hidden files and folders",
    },
    SearchFunction {
        names: &["file"],
        function: Function::Kind(Kind::File),
        example: "",
        help: "Files only; `file:report` finds the files that also match report",
    },
    SearchFunction {
        names: &["folder", "dir"],
        function: Function::Kind(Kind::Folder),
        example: "",
        help: "Folders only; `folder:docs` finds the folders that also match docs, and \
               `folder:!docs` the folders that do not; see `gozler --diff`",
    },
    SearchFunction {
        names: &["case"],
        function: Function::Case,
        example: "",
        help: "Match case for the whole query; `case:1` also turns it on, and \
               `case:0` turns it off. Before a term, a modifier says how that term \
               matches: `case:Foo` and `nocase:Foo`, `prefix:` (starts a word), \
               `suffix:` (ends a word), `nopunc:` and `nows:` (skip punctuation or \
               spaces), `nowildcards:` (`*` and `?` are text) and `metric:` (a KB is \
               1000 bytes); the outermost of two wins, and `?nocase:` sets one for \
               every term after it",
    },
];

/// Recognizes the `case:` directive: `case:`/`case:1` enable case-sensitivity,
/// `case:0` disables it. Returns `None` for anything else (so it is not
/// mistaken for a search term). Case-insensitive on the function name itself.
fn case_directive(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "case:" | "case:1" => Some(true),
        "case:0" => Some(false),
        _ => None,
    }
}

/// How [`parse_query_with`] reads a query, beyond its text: what the command
/// line's switches and working directory say.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParseOptions<'a> {
    /// es `-case`: whether text terms match case unless a `case:` directive
    /// says otherwise.
    pub match_case: bool,
    /// es `-p`: whether text terms without a separator match the full path,
    /// as `path:` values do, instead of the name. `nopath:` still matches the
    /// name.
    pub match_path: bool,
    /// Wildcards without a separator test the name even with `match_path`.
    /// Explicit `path:` patterns keep testing the full path.
    pub name_wildcards: bool,
    /// Positive literal words without a separator match in typed order.
    /// Search functions, negated terms and alternatives keep their meanings.
    pub ordered_terms: bool,
    /// How text terms without a wildcard match: es `-ww` asks for whole
    /// words, as `ww:` values match, and the window passes its match mode.
    pub term_match: TermMatch,
    /// The absolute folder that a path term starting with `.\` or `..\`, and
    /// a relative `parent:` folder, are below. `None`, as from the window,
    /// refuses them with [`QueryError::RelativePath`].
    pub working_dir: Option<&'a str>,
    /// What `dm:` values resolve against. `None` refuses them with
    /// [`QueryError::NoQueryStart`].
    pub query_start: Option<&'a QueryStart>,
}

/// Where a text term's text must lie in the name, or in the full path for a
/// path term. A wildcard already matches the whole name or path, so it
/// ignores this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TermMatch {
    /// Anywhere, as a substring.
    #[default]
    Anywhere,
    /// As a whole word, as `ww:` matches.
    WholeWords,
    /// Where a word starts, as `wordstart:` matches.
    WordStart,
    /// At the start, as `startwith:` matches.
    NameStart,
}

impl TermMatch {
    /// How a path term, and the value of a search function other than
    /// `ww:`, `wordstart:` and `startwith:`, match when this is the default
    /// for text terms. Word start and name start reach name terms only, so
    /// a typed path still finds what is below it; whole words reach every
    /// text term, as `-ww` always has.
    fn beyond_name_terms(self) -> TermMatch {
        match self {
            TermMatch::WholeWords => TermMatch::WholeWords,
            TermMatch::Anywhere | TermMatch::WordStart | TermMatch::NameStart => {
                TermMatch::Anywhere
            }
        }
    }
}

/// Parses a case-insensitive query string, without a working directory or a
/// query start, into a [`ParsedQuery`]; a `case:` directive in the query makes
/// it case-sensitive.
pub fn parse_query(input: &str) -> Result<ParsedQuery, QueryError> {
    parse_query_with(input, ParseOptions::default())
}

/// Parses a query string into a [`ParsedQuery`], read as `options` say. A
/// `case:` directive in the query overrides [`ParseOptions::match_case`], so
/// [`ParsedQuery::match_case`] is the one value that matching follows.
///
/// Each group of terms joined by `|` is a clause, so the groups are AND-ed.
/// A later `ext:`, `size:`, `file:` or `folder:` that stands alone, without
/// `!` or `|`, replaces an earlier one.
pub fn parse_query_with(input: &str, options: ParseOptions) -> Result<ParsedQuery, QueryError> {
    let lexemes = with_global_modifiers(lex(input)?);

    // The last `case:` directive wins.
    let match_case = lexemes
        .iter()
        .filter_map(|lexeme| match lexeme {
            Lexeme::Word(word) if word.quote_at.is_none() => case_directive(&word.text),
            _ => None,
        })
        .next_back()
        .unwrap_or(options.match_case);
    let mut lexemes = lexemes.into_iter().peekable();
    let groups = parse_groups(&mut lexemes, 0, 0)?;
    let clauses = compile_groups(&groups, &options)?;
    Ok(ParsedQuery {
        clauses,
        match_case,
    })
}

fn compile_groups(groups: &[Vec<Item>], options: &ParseOptions) -> Result<Vec<Clause>, QueryError> {
    let mut clauses = Vec::new();
    let mut ordered = Vec::new();
    let mut kind = None;
    let mut size = None;
    let mut ext = None;
    for group in groups {
        if let [
            Item {
                negated: false,
                value: Atom::Word(word),
            },
        ] = group.as_slice()
        {
            match operand(word, options)? {
                Operand::Text(test) => {
                    if options.ordered_terms
                        && function_parts(word).is_none()
                        && modifiers(word).1 == 0
                        && word.global.is_empty()
                        && !word.text.contains(['\\', '/'])
                        && matches!(
                            test,
                            Test::Name(_)
                                | Test::Path(_)
                                | Test::NameWordStart(_)
                                | Test::PathWordStart(_)
                                | Test::NameWholeWord(_)
                                | Test::PathWholeWord(_)
                                | Test::NameStart(_)
                                | Test::PathStart(_)
                        )
                    {
                        ordered.push(word.text.clone());
                    } else {
                        clauses.push(Clause::single(test));
                    }
                }
                Operand::Kind(new_kind, text) => {
                    kind = Some(new_kind);
                    clauses.extend(text.map(|term| Clause { terms: vec![term] }));
                }
                Operand::Size(test) => size = Some(test),
                Operand::Extensions(extensions) => ext = Some(extensions),
                operand @ (Operand::Terms(_) | Operand::AnyOf(_)) => {
                    clauses.extend(operand.clauses());
                }
                Operand::Nothing => {}
            }
            continue;
        }
        let alternatives = group
            .iter()
            .map(|item| {
                let clauses = match &item.value {
                    Atom::Word(word) => operand(word, options)?.clauses(),
                    Atom::Group(groups) => compile_groups(groups, options)?,
                };
                if clauses.is_empty() {
                    let text = match &item.value {
                        Atom::Word(word) => word.text.clone(),
                        Atom::Group(_) => "< >".to_owned(),
                    };
                    return Err(QueryError::Malformed(Malformed::OperatorOnNothing(text)));
                }
                if item.negated {
                    // Negating AND-ed clauses OR-s their negations.
                    any_of(
                        clauses
                            .into_iter()
                            .map(|clause| {
                                clause
                                    .terms
                                    .into_iter()
                                    .map(|term| Clause {
                                        terms: vec![Term {
                                            negated: !term.negated,
                                            test: term.test,
                                        }],
                                    })
                                    .collect()
                            })
                            .collect(),
                    )
                } else {
                    Ok(clauses)
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        clauses.extend(any_of(alternatives)?);
    }

    if ordered.len() == 1 {
        clauses.extend(
            text_of(
                ordered.pop().expect("one ordered word remains"),
                options.match_path,
                Form::Text(options.term_match),
            )
            .map(Clause::single),
        );
    } else if !ordered.is_empty() {
        clauses.push(Clause::single(Test::Ordered {
            terms: ordered,
            term_match: options.term_match,
            match_path: options.match_path,
        }));
    }
    clauses.extend(kind.map(|kind| Clause::single(Test::Kind(kind))));
    clauses.extend(size.map(Clause::single));
    let ext_terms = ext.map(Extensions::terms).unwrap_or_default();
    clauses.extend(
        ext_terms
            .into_iter()
            .map(|term| Clause { terms: vec![term] }),
    );
    Ok(clauses)
}

pub(super) fn term_count(term: &Term) -> usize {
    match term.test.uncased() {
        Test::Extension(values) | Test::Ordered { terms: values, .. } => values.len().max(1),
        _ => 1,
    }
}

/// The clauses that pass when any of `alternatives` passes, where each
/// alternative is clauses that must all pass. By distribution, there is one
/// clause for each way to pick one clause of every alternative, and it holds
/// the picked terms: `a|file:b` becomes `(a or file:) and (a or b)`.
fn any_of(alternatives: Vec<Vec<Clause>>) -> Result<Vec<Clause>, QueryError> {
    // The clauses multiply, so a group past the term cap is refused before it
    // is built, which could otherwise take memory exponential in its length.
    // `CompiledQuery::new` refuses the whole query, which has at least these
    // terms, anyway.
    let count = alternatives
        .iter()
        .fold(1usize, |n, alternative| n.saturating_mul(alternative.len()));
    let terms = alternatives.iter().fold(0usize, |sum, alternative| {
        let picks = count / alternative.len().max(1);
        let terms: usize = alternative
            .iter()
            .flat_map(|clause| &clause.terms)
            .map(term_count)
            .sum();
        sum.saturating_add(terms.saturating_mul(picks))
    });
    if terms > super::engine::MAX_QUERY_TERMS {
        return Err(QueryError::TooManyTerms(terms));
    }

    let mut clauses = vec![Clause { terms: Vec::new() }];
    for alternative in &alternatives {
        clauses = clauses
            .iter()
            .flat_map(|picked| {
                alternative.iter().map(move |clause| Clause {
                    terms: [picked.terms.as_slice(), clause.terms.as_slice()].concat(),
                })
            })
            .collect();
    }
    Ok(clauses)
}

/// What one term of the query stands for.
enum Operand {
    /// A test that is a clause of its own: a name, path or attribute test.
    Text(Test),
    /// `file:` or `folder:`, and the text after it.
    Kind(Kind, Option<Term>),
    Size(Test),
    Extensions(Extensions),
    /// Terms that must all pass, such as a type macro's extensions and the
    /// text after it.
    Terms(Vec<Term>),
    /// Tests of which one must pass, such as the folders of an `ancestor:`
    /// list.
    AnyOf(Vec<Test>),
    /// A `case:` directive or an empty `path:`, `nopath:` or `attrib:`, which
    /// test nothing.
    Nothing,
}

impl Operand {
    /// The clauses that must all pass for the operand to match.
    fn clauses(self) -> Vec<Clause> {
        let single = |term| Clause { terms: vec![term] };
        match self {
            Operand::Text(test) | Operand::Size(test) => vec![Clause::single(test)],
            Operand::Kind(kind, text) => std::iter::once(Clause::single(Test::Kind(kind)))
                .chain(text.map(single))
                .collect(),
            Operand::Extensions(extensions) => extensions.terms().into_iter().map(single).collect(),
            Operand::Terms(terms) => terms.into_iter().map(single).collect(),
            Operand::AnyOf(tests) => vec![Clause {
                terms: tests
                    .into_iter()
                    .map(|test| Term {
                        negated: false,
                        test,
                    })
                    .collect(),
            }],
            Operand::Nothing => Vec::new(),
        }
    }

    /// The operand with each test that compares text matching case, or
    /// ignoring it, as a term's own `case:` or `nocase:` says.
    fn cased(self, match_case: bool) -> Operand {
        let cased = |test: Test| {
            if test.reads_case() {
                Test::Cased {
                    match_case,
                    test: Box::new(test),
                }
            } else {
                test
            }
        };
        let term = |term: Term| Term {
            negated: term.negated,
            test: cased(term.test),
        };
        match self {
            Operand::Text(test) => Operand::Text(cased(test)),
            Operand::Kind(kind, text) => Operand::Kind(kind, text.map(term)),
            Operand::Terms(terms) => Operand::Terms(terms.into_iter().map(&term).collect()),
            Operand::AnyOf(tests) => Operand::AnyOf(tests.into_iter().map(&cased).collect()),
            operand @ (Operand::Size(_) | Operand::Extensions(_) | Operand::Nothing) => operand,
        }
    }
}

/// A value's own `!`, which negates what the value tests, and the value
/// after it. `file:`, `folder:`, the type macros, `size:` and the date
/// functions read it: `file:!temp` is the files without temp in their names,
/// and `size:!1kb` the files whose known size is not 1 KB, as in Everything
/// 1.5. In the value of `stem:` and of the functions of related entries,
/// `!` is text, and the lexer refuses it after any other function.
fn own_not(value: &str) -> (bool, &str) {
    match value.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, value),
    }
}

/// [`own_not`] for a value that is text. A `!` with nothing after it is
/// refused: with no text to negate, the term would test only the kind or the
/// type.
fn negated_text(value: &str) -> Result<(bool, &str), QueryError> {
    match own_not(value) {
        (true, "") => Err(QueryError::Malformed(Malformed::NotWithoutTerm)),
        parts => Ok(parts),
    }
}

/// What an `ext:` term asks for.
enum Extensions {
    /// One of these, without the dot.
    OneOf(Vec<String>),
    /// No extension: `ext:` with none listed. As in es, where folders have
    /// no extension, only files match.
    Without,
}

impl Extensions {
    /// The terms that must all pass. `Without` is written with tests the
    /// protocol already carries, so a daemon of the same protocol version
    /// answers it: a file whose name `*.*` does not match has no dot.
    fn terms(self) -> Vec<Term> {
        match self {
            Extensions::OneOf(exts) => vec![Term {
                negated: false,
                test: Test::Extension(exts),
            }],
            Extensions::Without => vec![
                Term {
                    negated: false,
                    test: Test::Kind(Kind::File),
                },
                Term {
                    negated: true,
                    test: Test::NameWildcard("*.*".to_string()),
                },
            ],
        }
    }
}

/// What `word` stands for, under its modifiers and the `?mod:` words before
/// it, or why it cannot be searched.
fn operand(word: &Word, options: &ParseOptions) -> Result<Operand, QueryError> {
    if word.quote_at.is_none() && case_directive(&word.text).is_some() {
        return Ok(Operand::Nothing);
    }
    let (own, start) = modifiers(word);
    let mods = own.over(word.global);
    let rest = Word {
        text: word.text[start..].to_owned(),
        quote_at: word.quote_at.map(|at| at - start),
        global: Mods::default(),
    };
    // Modifiers with no text, as `nocase:` alone, test nothing.
    if start > 0 && rest.text.is_empty() && rest.quote_at.is_none() {
        return Ok(Operand::Nothing);
    }
    let operand = bare_operand(&rest, options, mods)?;
    Ok(match mods.case {
        Some(match_case) => operand.cased(match_case),
        None => operand,
    })
}

/// What `word`, which starts with no modifier, stands for under `mods`.
fn bare_operand(word: &Word, options: &ParseOptions, mods: Mods) -> Result<Operand, QueryError> {
    let text = word.text.as_str();
    let metric = mods.metric == Some(true);
    if let Some((name, value)) = function_parts(word) {
        if function_named(name).is_some_and(Function::compares)
            && let Some((negated, values)) = value_list(value)
        {
            return listed(negated, values, |value| {
                let word = Word {
                    text: format!("{name}:{value}"),
                    ..Word::default()
                };
                bare_operand(&word, options, mods)
            });
        }
        // A function value may hold `<` and `>`, as `size:<1mb` does, and its
        // quotes only delimit it, so `*` and `?` in it stay wildcards.
        let text_operand = |test: Option<Test>| test.map_or(Operand::Nothing, Operand::Text);
        // `ww:`, `wordstart:` and `startwith:` match their value as they
        // say, a path value included.
        let matched_as = |term_match| {
            let options = ParseOptions {
                term_match,
                ..*options
            };
            Ok(text_operand(text_test(value, false, &options, term_match)?))
        };
        // Every other function's value keeps its own meaning.
        let value_match = options.term_match.beyond_name_terms();
        let value_options = ParseOptions {
            term_match: value_match,
            ..*options
        };
        match function_named(name) {
            Some(Function::Ext) => return Ok(Operand::Extensions(extensions(value))),
            Some(Function::Size) => {
                let (negated, value) = own_not(value);
                let test = if value.eq_ignore_ascii_case("unknown") {
                    Test::Unknown(Metadata::Size)
                } else {
                    Test::Size(parse_size(value, metric)?)
                };
                // A negated size is a term of its own, which a later `size:`
                // does not replace.
                return Ok(if negated {
                    Operand::Terms(vec![Term { negated, test }])
                } else {
                    Operand::Size(test)
                });
            }
            Some(Function::Length(target)) => {
                let range = parse_range(value, |s| s.trim().parse().ok())
                    .ok_or_else(|| QueryError::Malformed(Malformed::Length(value.to_owned())))?;
                return Ok(Operand::Text(Test::Length { target, range }));
            }
            Some(Function::Child) => return Ok(Operand::Text(Test::Child(value.to_owned()))),
            Some(Function::Depth) => return Ok(Operand::Text(Test::Depth(count_range(value)?))),
            Some(Function::ChildCount(kind)) => {
                let range = count_range(value)?;
                return Ok(Operand::Text(Test::ChildCount { kind, range }));
            }
            Some(Function::Repeats) => {
                return Ok(Operand::Text(Test::Repeats {
                    range: repeats_range(value)?,
                }));
            }
            Some(Function::Writes) => {
                let range = count_range(value)?;
                return Ok(Operand::Text(Test::Writes { range }));
            }
            Some(Function::Written) => {
                let range = parse_size(value, metric)?;
                return Ok(Operand::Text(Test::Written { range }));
            }
            Some(Function::Empty) => {
                if !value.trim().is_empty() {
                    return Err(QueryError::Malformed(Malformed::Count(value.to_owned())));
                }
                let range = SizeRange { min: 0, max: 0 };
                return Ok(Operand::Text(Test::ChildCount { kind: None, range }));
            }
            Some(Function::Date(field)) => {
                let (negated, value) = own_not(value);
                let test = if value.eq_ignore_ascii_case("unknown") {
                    Test::Unknown(match field {
                        DateField::Modified => Metadata::DateModified,
                        DateField::Created => Metadata::DateCreated,
                        DateField::Changed => Metadata::DateChanged,
                    })
                } else {
                    let start = options.query_start.ok_or(QueryError::NoQueryStart(field))?;
                    let range = date_range(value, start, field)?;
                    match field {
                        DateField::Modified => Test::DateModified(range),
                        DateField::Created => Test::DateCreated(range),
                        DateField::Changed => Test::DateChanged(range),
                    }
                };
                return Ok(Operand::Terms(vec![Term { negated, test }]));
            }
            Some(Function::Path) => {
                let path = path_text(value, options.working_dir)?;
                let form = Form::of(has_wildcard(value), value_match);
                return Ok(text_operand(text_of(path, true, form)));
            }
            Some(Function::NoPath) => {
                let name = value.replace('/', r"\");
                let form = Form::of(has_wildcard(value), value_match);
                return Ok(text_operand(text_of(name, false, form)));
            }
            Some(Function::WholeWord) => return matched_as(TermMatch::WholeWords),
            Some(Function::WordStart) => return matched_as(TermMatch::WordStart),
            Some(Function::NameStart) => return matched_as(TermMatch::NameStart),
            Some(Function::WholeName) => return whole_name(value, options),
            Some(Function::Regex) => {
                return Ok(text_operand(regex_test(value, options.match_path)));
            }
            Some(Function::Parent) if has_wildcard(value) => {
                return Ok(Operand::Text(parent_pattern(value, options.working_dir)?));
            }
            Some(Function::Parent) => {
                return Ok(Operand::Text(Test::Parent(parent_folder(
                    value,
                    options.working_dir,
                )?)));
            }
            Some(Function::Attributes) => {
                let attributes = Attributes::from_letters(value)
                    .map_err(|c| QueryError::Malformed(Malformed::AttributeLetter(c)))?;
                return Ok(if attributes.is_empty() {
                    Operand::Nothing
                } else {
                    Operand::Text(Test::Attributes(attributes))
                });
            }
            Some(Function::Kind(kind)) => {
                let (negated, value) = negated_text(value)?;
                let test = text_test(value, false, &value_options, value_match)?;
                return Ok(Operand::Kind(kind, test.map(|test| Term { negated, test })));
            }
            Some(Function::Type(extensions)) => {
                let (negated, value) = negated_text(value)?;
                let extensions =
                    Test::Extension(extensions.split(';').map(str::to_owned).collect());
                let text = text_test(value, false, &value_options, value_match)?;
                return Ok(Operand::Terms(
                    std::iter::once(Term {
                        negated: false,
                        test: extensions,
                    })
                    .chain(text.map(|test| Term { negated, test }))
                    .collect(),
                ));
            }
            Some(Function::EndWith) => {
                if value.is_empty() {
                    return Ok(Operand::Nothing);
                }
                let full_path = value.contains(['\\', '/']);
                let text = if full_path {
                    path_text(value, options.working_dir)?
                } else {
                    value.to_owned()
                };
                return Ok(text_operand(text_of(
                    format!("*{text}"),
                    full_path,
                    Form::Wildcard,
                )));
            }
            Some(Function::Stem) => {
                // A stem of at least one character, when no text is given.
                let text = if value.is_empty() { "?*" } else { value };
                return Ok(Operand::Text(Test::Stem(text.to_owned())));
            }
            Some(Function::Diacritics) => {
                if value.is_empty() {
                    return Ok(Operand::Nothing);
                }
                let test = Test::Diacritics(value.to_owned());
                // Every name that holds the text with its accents holds it
                // without them, so a plain name term beside it lets the name
                // scan find the candidates. A pattern, or a text that starts
                // with an accent, which folding keeps only at a name's start,
                // gives none.
                let starts_with_mark = value.chars().next().is_some_and(crate::fold::is_diacritic);
                if has_wildcard(value) || starts_with_mark {
                    return Ok(Operand::Text(test));
                }
                return Ok(Operand::Terms(
                    [Test::Name(value.to_owned()), test]
                        .into_iter()
                        .map(|test| Term {
                            negated: false,
                            test,
                        })
                        .collect(),
                ));
            }
            Some(Function::Ancestor) => {
                // Below each folder: its path and a separator start the
                // full path of everything it holds, at any depth.
                let folders = value
                    .split(';')
                    .filter(|folder| !folder.is_empty())
                    .map(|folder| {
                        if has_wildcard(folder) {
                            let pattern = folder_pattern(folder, options.working_dir)?;
                            return Ok(Test::PathWildcard(format!(r"{pattern}\*")));
                        }
                        let folder = parent_folder(folder, options.working_dir)?;
                        // The start names a folder, which never matches case
                        // ([`Test::cased`]).
                        Ok(Test::Cased {
                            match_case: false,
                            test: Box::new(Test::PathStart(format!(
                                "{}\\",
                                folder.trim_end_matches('\\')
                            ))),
                        })
                    })
                    .collect::<Result<Vec<_>, QueryError>>()?;
                if folders.is_empty() {
                    return Err(QueryError::Malformed(Malformed::NoParentFolder));
                }
                return Ok(Operand::AnyOf(folders));
            }
            Some(Function::AncestorName) => {
                return Ok(Operand::Text(Test::AncestorName(value.to_owned())));
            }
            Some(Function::Related(relation, kind)) => {
                return Ok(Operand::Text(Test::Related {
                    relation,
                    kind,
                    text: value.to_owned(),
                }));
            }
            Some(Function::DescendantCount(kind)) => {
                let range = some_count_range(value)?;
                return Ok(Operand::Text(Test::DescendantCount { kind, range }));
            }
            Some(Function::SiblingCount(kind)) => {
                let range = some_count_range(value)?;
                return Ok(Operand::Text(Test::SiblingCount { kind, range }));
            }
            Some(Function::ChildSize(kind)) => {
                let range = parse_size(value, metric)?;
                return Ok(Operand::Text(Test::ChildSize { kind, range }));
            }
            Some(Function::ChildDate(kind)) => {
                let field = DateField::Modified;
                let start = options.query_start.ok_or(QueryError::NoQueryStart(field))?;
                let range = date_range(value, start, field)?;
                return Ok(Operand::Text(Test::ChildDateModified { kind, range }));
            }
            Some(Function::TotalChildSize) => {
                let range = parse_size(value, metric)?;
                return Ok(Operand::Text(Test::TotalChildSize(range)));
            }
            // `case:` is a modifier ([`modifiers`]), so its name and colon
            // never reach here.
            Some(Function::Case) => {}
            None => return Err(QueryError::UnknownFunction(name.to_string())),
        }
    }
    // Only `""` is an empty word; it searches for the empty phrase, which
    // every name contains.
    if mods.changes_text() {
        let test = modified_text(text, word.quote_at.is_some(), options, mods)?;
        return Ok(test.map_or(Operand::Nothing, Operand::Text));
    }
    let path_match = options.term_match.beyond_name_terms();
    let test = text_test(text, word.quote_at.is_some(), options, path_match)?;
    Ok(Operand::Text(test.unwrap_or(Test::Name(String::new()))))
}

/// The test of plain text under modifiers that change how it matches.
/// `nowildcards:` makes `*` and `?` text; a wildcard matches the whole name
/// or path, so the other modifiers leave it alone, as in Everything.
/// `prefix:` and `suffix:` together are whole words, and `prefix:` alone a
/// word start. `suffix:` alone, `nopunc:` and `nows:`, which no plain test
/// says, are a regular expression, which counts toward
/// [`QueryError::TooManyRegexes`]. A word there starts and ends where a
/// letter or digit meets another character.
fn modified_text(
    text: &str,
    quoted: bool,
    options: &ParseOptions,
    mods: Mods,
) -> Result<Option<Test>, QueryError> {
    let is_path = text.contains(['\\', '/']);
    if mods.wildcards != Some(false) && has_wildcard(text) && (is_path || !quoted) {
        let path_match = options.term_match.beyond_name_terms();
        return text_test(text, quoted, options, path_match);
    }
    let full_path = is_path || options.match_path;
    let text = if is_path {
        path_text(text, options.working_dir)?
    } else {
        text.to_owned()
    };
    let on = |modifier: Option<bool>| modifier == Some(true);
    let (start, end) = (on(mods.word_start), on(mods.word_end));
    let (punct, space) = (on(mods.skip_punct), on(mods.skip_space));
    let term_match = if mods.word_start.is_none() && mods.word_end.is_none() {
        if is_path {
            options.term_match.beyond_name_terms()
        } else {
            options.term_match
        }
    } else if start && end {
        TermMatch::WholeWords
    } else if start {
        TermMatch::WordStart
    } else {
        TermMatch::Anywhere
    };
    if !(punct || space || (end && !start)) {
        return Ok(text_of(text, full_path, Form::Text(term_match)));
    }
    // A separator is never skipped, so a path keeps its folders. It is
    // written `\x5C`, because `\\` makes a regular expression test the full
    // path ([`regex_test`]).
    let gap = match (punct, space) {
        (true, true) => r"[^\p{L}\p{N}\x5C]*",
        (true, false) => r"[^\p{L}\p{N}\s\x5C]*",
        (false, true) => r"\s*",
        (false, false) => "",
    };
    let skipped = |c: char| {
        (punct && !c.is_alphanumeric() && !c.is_whitespace() && c != '\\')
            || (space && c.is_whitespace())
    };
    let mut kept = text.chars().filter(|&c| !skipped(c)).peekable();
    let Some(&first) = kept.peek() else {
        return Ok(None);
    };
    let mut pattern = String::new();
    match term_match {
        TermMatch::NameStart => pattern.push_str(r"\A"),
        // In the query's own word-start mode, a text that starts with no
        // letter or digit starts its own word, as `Check::new` reads it.
        TermMatch::WordStart if !start && !first.is_alphanumeric() => {}
        TermMatch::WordStart | TermMatch::WholeWords => {
            pattern.push_str(r"(?:\A|[^\p{L}\p{N}])");
        }
        TermMatch::Anywhere => {}
    }
    for (at, c) in kept.enumerate() {
        if at > 0 {
            pattern.push_str(gap);
        }
        pattern.push_str(&regex::escape(c.encode_utf8(&mut [0; 4])));
    }
    if end || term_match == TermMatch::WholeWords {
        pattern.push_str(r"(?:\z|[^\p{L}\p{N}])");
    }
    Ok(regex_test(&pattern, full_path))
}

/// The values of a comparing function's list, `1kb;2kb` or `<1kb|2kb>`,
/// after the list's own `!`, or `None` for a single value.
fn value_list(value: &str) -> Option<(bool, Vec<&str>)> {
    let (negated, list) = own_not(value);
    let values: Vec<&str> = match list.strip_prefix('<').and_then(|l| l.strip_suffix('>')) {
        Some(group) if group.contains('|') => group.split('|').collect(),
        _ if list.contains(';') => list.split(';').collect(),
        _ => return None,
    };
    let values: Vec<&str> = values.into_iter().filter(|v| !v.is_empty()).collect();
    (!values.is_empty()).then_some((negated, values))
}

/// A comparing function's list of values, each read as the function reads a
/// single one: one of them passes, or with the list's own `!`, none does. A
/// value of its own with a `!` is refused, because the list's `!` says it.
fn listed(
    negated: bool,
    values: Vec<&str>,
    read: impl Fn(&str) -> Result<Operand, QueryError>,
) -> Result<Operand, QueryError> {
    let tests = values
        .into_iter()
        .map(|value| {
            let [Clause { terms }] = <[Clause; 1]>::try_from(read(value)?.clauses())
                .map_err(|_| QueryError::Malformed(Malformed::MisplacedNot))?;
            match <[Term; 1]>::try_from(terms) {
                Ok(
                    [
                        Term {
                            negated: false,
                            test,
                        },
                    ],
                ) => Ok(test),
                _ => Err(QueryError::Malformed(Malformed::MisplacedNot)),
            }
        })
        .collect::<Result<Vec<_>, QueryError>>()?;
    Ok(if negated {
        Operand::Terms(
            tests
                .into_iter()
                .map(|test| Term {
                    negated: true,
                    test,
                })
                .collect(),
        )
    } else {
        Operand::AnyOf(tests)
    })
}

/// The count range a `depth:` or child count value writes.
fn count_range(value: &str) -> Result<SizeRange, QueryError> {
    parse_range(value, |s| s.trim().parse().ok())
        .ok_or_else(|| QueryError::Malformed(Malformed::Count(value.to_owned())))
}

/// The count range of a `descendant-count:` or `sibling-count:` value, which
/// alone means any count but 0, as in Everything 1.5.
fn some_count_range(value: &str) -> Result<SizeRange, QueryError> {
    if value.trim().is_empty() {
        return Ok(SizeRange {
            min: 1,
            max: u64::MAX,
        });
    }
    count_range(value)
}

/// The copies a `repeats:` value accepts. A copy into itself is found by its
/// least number of copies, so a plain number is that many or more, and no
/// value is 2 or more; a comparison or a range counts as in `depth:`.
fn repeats_range(value: &str) -> Result<SizeRange, QueryError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(SizeRange {
            min: 2,
            max: u64::MAX,
        });
    }
    if let Ok(min) = value.parse() {
        return Ok(SizeRange { min, max: u64::MAX });
    }
    count_range(value)
}

fn whole_name(value: &str, options: &ParseOptions) -> Result<Operand, QueryError> {
    let test = if let Some((modifier, pattern)) = value
        .split_once(':')
        .filter(|(modifier, _)| modifier.len() > 1)
    {
        if function_named(modifier) != Some(Function::Regex) {
            return Err(QueryError::UnknownFunction(format!("wfn:{modifier}")));
        }
        if pattern.is_empty() {
            return Ok(Operand::Nothing);
        }
        let match_path = options.match_path || has_escaped_backslash(pattern);
        // Parse before anchoring so an extended-mode comment cannot swallow
        // the closing group and anchor.
        let expression = regex_syntax::ast::parse::Parser::new()
            .parse(pattern)
            .map_err(|error| QueryError::Malformed(Malformed::Regex(error.to_string())))?;
        regex_test(&format!(r"\A(?:{expression})\z"), match_path)
    } else {
        let full_path = options.match_path || value.contains(['\\', '/']);
        let text = if full_path {
            path_text(value, options.working_dir)?
        } else {
            value.to_owned()
        };
        text_of(text, full_path, Form::Wildcard)
    };
    Ok(test.map_or(Operand::Nothing, Operand::Text))
}

/// The name and the value of a function term, after the word's modifiers
/// ([`modifiers`]). The text before the next colon names a function when it
/// is unquoted and could be the name of one; a single letter is a drive, as
/// in `C:\repo`.
fn function_parts(word: &Word) -> Option<(&str, &str)> {
    let (_, start) = modifiers(word);
    let text = &word.text[start..];
    let colon = text.find(':')?;
    if word.quote_at.is_some_and(|at| at <= start + colon) {
        return None;
    }
    let name = &text[..colon];
    let could_be_function = name.len() > 1
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    could_be_function.then(|| (name, &text[colon + 1..]))
}

/// The search function `name` names, compared case-insensitively.
fn function_named(name: &str) -> Option<Function> {
    SEARCH_FUNCTIONS
        .iter()
        .find(|row| row.names.iter().any(|n| n.eq_ignore_ascii_case(name)))
        .map(|row| row.function)
}

/// The extensions of an `ext:` value: a list separated by `;`, each without
/// its leading dots.
fn extensions(value: &str) -> Extensions {
    let exts: Vec<String> = value
        .split(';')
        .map(|ext| {
            ext.strip_prefix("*.")
                .unwrap_or(ext)
                .trim_start_matches('.')
        })
        .filter(|ext| !ext.is_empty())
        .map(str::to_string)
        .collect();
    if exts.is_empty() {
        Extensions::Without
    } else {
        Extensions::OneOf(exts)
    }
}

/// The test of a text term, `None` for an empty one. A term with a separator
/// matches the full path, any other term the name, or with -p the full path
/// too, and a wildcard anchors either to the whole of what it matches. A
/// `quoted` term without a separator is a phrase, whose `*` and `?` are text;
/// with a separator it is a path term like any other, because a literal `*`
/// can never match a path. A term with a separator matches as `path_match`
/// says, every other term as [`ParseOptions::term_match`] says.
fn text_test(
    text: &str,
    quoted: bool,
    options: &ParseOptions,
    path_match: TermMatch,
) -> Result<Option<Test>, QueryError> {
    let is_path = text.contains(['\\', '/']);
    let wildcard = has_wildcard(text) && (is_path || !quoted);
    let text = if is_path {
        path_text(text, options.working_dir)?
    } else {
        text.to_string()
    };
    Ok(text_of(
        text,
        is_path || options.match_path && !(wildcard && options.name_wildcards),
        Form::of(
            wildcard,
            if is_path {
                path_match
            } else {
                options.term_match
            },
        ),
    ))
}

/// How a text term matches what it tests.
#[derive(Clone, Copy)]
enum Form {
    Text(TermMatch),
    /// A pattern of `*` and `?` that matches the whole of it.
    Wildcard,
}

impl Form {
    fn of(wildcard: bool, term_match: TermMatch) -> Self {
        if wildcard {
            Form::Wildcard
        } else {
            Form::Text(term_match)
        }
    }
}

/// A test of the full path, or else of the name, for `text`, matched as
/// `form` says; `None` when `text` is empty.
fn text_of(text: String, full_path: bool, form: Form) -> Option<Test> {
    if text.is_empty() {
        return None;
    }
    Some(match (form, full_path) {
        (Form::Text(TermMatch::Anywhere), true) => Test::Path(text),
        (Form::Text(TermMatch::Anywhere), false) => Test::Name(text),
        (Form::Text(TermMatch::WholeWords), true) => Test::PathWholeWord(text),
        (Form::Text(TermMatch::WholeWords), false) => Test::NameWholeWord(text),
        (Form::Text(TermMatch::WordStart), true) => Test::PathWordStart(text),
        (Form::Text(TermMatch::WordStart), false) => Test::NameWordStart(text),
        (Form::Text(TermMatch::NameStart), true) => Test::PathStart(text),
        (Form::Text(TermMatch::NameStart), false) => Test::NameStart(text),
        (Form::Wildcard, true) => Test::PathWildcard(text),
        (Form::Wildcard, false) => Test::NameWildcard(text),
    })
}

/// The test of a regular expression, from `regex:` or `-r`; `None` for an
/// empty one. As in es, it matches the name, and the full path with -p
/// (`match_path`) or when it holds an escaped backslash, `\\`, which can
/// only match a separator. The pattern is never rewritten: its `/` stays a
/// `/`, which no full path holds.
pub fn regex_test(pattern: &str, match_path: bool) -> Option<Test> {
    if pattern.is_empty() {
        return None;
    }
    let pattern = pattern.to_string();
    Some(if match_path || has_escaped_backslash(&pattern) {
        Test::PathRegex(pattern)
    } else {
        Test::NameRegex(pattern)
    })
}

/// Whether `pattern` holds `\\`. Each `\` escapes the character after it, so
/// the pair is read together and `\\d` is a backslash and a `d`.
fn has_escaped_backslash(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.next() == Some('\\') {
            return true;
        }
    }
    false
}

/// A path term's text as the daemon compares it: every `/` a `\`, and one
/// that starts with `.\` or `..\` joined to `working_dir`, keeping a trailing
/// separator, which limits a path term to what is below the folder.
fn path_text(text: &str, working_dir: Option<&str>) -> Result<String, QueryError> {
    let text = text.replace('/', r"\");
    if !(text.starts_with(r".\") || text.starts_with(r"..\")) {
        return Ok(text);
    }
    let working_dir = working_dir.ok_or_else(|| QueryError::RelativePath(text.clone()))?;
    let mut path = crate::winpath::absolute(&text, working_dir);
    if text.ends_with('\\') && !path.ends_with('\\') {
        path.push('\\');
    }
    Ok(path)
}

/// A `parent:` folder as the daemon compares it: absolute, joined to
/// `working_dir` when it is not, and every `/` a `\`.
fn parent_folder(value: &str, working_dir: Option<&str>) -> Result<String, QueryError> {
    let value = value.replace('/', r"\");
    if value.is_empty() {
        return Err(QueryError::Malformed(Malformed::NoParentFolder));
    }
    match working_dir {
        Some(working_dir) => Ok(crate::winpath::absolute(&value, working_dir)),
        None if crate::winpath::is_absolute(&value) => Ok(value),
        None => Err(QueryError::RelativePath(value)),
    }
}

/// The pattern of the full paths of folders that a `parent:` or `ancestor:`
/// value with `*` or `?` writes, without a trailing separator. A pattern that
/// does not start with a wildcard is a folder, so a relative one starts from
/// the working directory.
fn folder_pattern(value: &str, working_dir: Option<&str>) -> Result<String, QueryError> {
    let pattern = value.replace('/', r"\");
    let pattern = pattern.trim_end_matches('\\');
    if pattern.starts_with(['*', '?']) {
        Ok(pattern.to_owned())
    } else {
        parent_folder(pattern, working_dir)
    }
}

/// A `parent:` value with `*` or `?`: the files and folders directly in
/// each folder whose whole full path the pattern matches, by gozler's
/// wildcard rules, where `*` matches any run of characters, separators
/// included. As in the jyzgo fork of goz, a regular expression tests the
/// full path: no wildcard can say that the name after the folder holds no
/// separator.
fn parent_pattern(value: &str, working_dir: Option<&str>) -> Result<Test, QueryError> {
    let pattern = folder_pattern(value, working_dir)?;
    let mut expression = String::from(r"\A");
    for c in pattern.chars() {
        match c {
            '*' => expression.push_str(".*"),
            '?' => expression.push('.'),
            c => expression.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    expression.push_str(r"\\[^\\]+\z");
    Ok(Test::PathRegex(expression))
}

fn has_wildcard(text: &str) -> bool {
    text.contains('*') || text.contains('?')
}

/// One term of the query as typed, without its quotes.
#[derive(Default)]
struct Word {
    text: String,
    /// Where in `text` the first quoted part starts; `None` when nothing is
    /// quoted. A function's name and colon lie before it.
    quote_at: Option<usize>,
    /// The modifiers that the `?mod:` words before it set.
    global: Mods,
}

/// The search modifiers of Everything 1.5 that say how a term matches, each
/// switched on, off, or left to the query: what the modifiers before a term
/// say, as `nocase:prefix:rep` does, or a `?mod:` before it in the query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mods {
    /// `case:` and `nocase:`: the term matches case, or ignores it.
    case: Option<bool>,
    /// `prefix:`: the text starts a word.
    word_start: Option<bool>,
    /// `suffix:`: the text ends a word.
    word_end: Option<bool>,
    /// `nopunc:`: the name may hold punctuation between the characters of
    /// the text, and the text's own punctuation is left out.
    skip_punct: Option<bool>,
    /// `nows:`: the same for white space.
    skip_space: Option<bool>,
    /// `nowildcards:` switches it off, so `*` and `?` are text.
    wildcards: Option<bool>,
    /// `metric:`: a size's units are 1000 bytes, not 1024.
    metric: Option<bool>,
    /// `starall:`, which changes nothing, because gozler's `*` already
    /// matches across separators.
    star_all: Option<bool>,
}

#[derive(Clone, Copy)]
enum Mod {
    Case,
    WordStart,
    WordEnd,
    SkipPunct,
    SkipSpace,
    Wildcards,
    Metric,
    StarAll,
}

impl Mods {
    /// Switches `modifier` on or off, unless a modifier further out did:
    /// as in Everything, the outermost wins, so `case:nocase:Foo` matches
    /// case.
    fn set_outer(&mut self, modifier: Mod, on: bool) {
        let slot = match modifier {
            Mod::Case => &mut self.case,
            Mod::WordStart => &mut self.word_start,
            Mod::WordEnd => &mut self.word_end,
            Mod::SkipPunct => &mut self.skip_punct,
            Mod::SkipSpace => &mut self.skip_space,
            Mod::Wildcards => &mut self.wildcards,
            Mod::Metric => &mut self.metric,
            Mod::StarAll => &mut self.star_all,
        };
        if slot.is_none() {
            *slot = Some(on);
        }
    }

    /// These modifiers over `inner`: each one that these set wins.
    fn over(self, inner: Mods) -> Mods {
        Mods {
            case: self.case.or(inner.case),
            word_start: self.word_start.or(inner.word_start),
            word_end: self.word_end.or(inner.word_end),
            skip_punct: self.skip_punct.or(inner.skip_punct),
            skip_space: self.skip_space.or(inner.skip_space),
            wildcards: self.wildcards.or(inner.wildcards),
            metric: self.metric.or(inner.metric),
            star_all: self.star_all.or(inner.star_all),
        }
    }

    fn is_empty(&self) -> bool {
        *self == Mods::default()
    }

    /// Whether a modifier changes how plain text matches.
    fn changes_text(&self) -> bool {
        self.word_start.is_some()
            || self.word_end.is_some()
            || self.skip_punct == Some(true)
            || self.skip_space == Some(true)
            || self.wildcards == Some(false)
    }
}

/// The modifier `name` names, and whether it switches it on. As in
/// Everything 1.5, the name is compared without case or hyphens, so
/// `no-case:` is `nocase:`, and `no` in front switches the modifier off.
fn modifier_named(name: &str) -> Option<(Mod, bool)> {
    let name = name.replace('-', "").to_ascii_lowercase();
    let named = |name: &str| {
        Some(match name {
            "case" => (Mod::Case, true),
            "prefix" => (Mod::WordStart, true),
            "suffix" => (Mod::WordEnd, true),
            "ignorepunctuation" | "ignorepunc" => (Mod::SkipPunct, true),
            "punctuation" | "punc" => (Mod::SkipPunct, false),
            "ignorewhitespace" | "ignorews" => (Mod::SkipSpace, true),
            "whitespace" | "ws" => (Mod::SkipSpace, false),
            "filenamewildcards" | "filenamewildcard" => (Mod::Wildcards, true),
            "metric" => (Mod::Metric, true),
            "starall" => (Mod::StarAll, true),
            _ => return None,
        })
    };
    named(&name).or_else(|| match name.strip_prefix("no")? {
        // Everything's `wildcards:` turns on wildcards gozler does not have,
        // but `nowildcards:` turns off the ones it has.
        "wildcards" | "wildcard" => Some((Mod::Wildcards, false)),
        rest => named(rest).map(|(modifier, on)| (modifier, !on)),
    })
}

/// The modifiers at the start of `word`, and where the rest of it starts.
/// A `::` before a name names the same modifier or function, as it does in
/// Everything, where it passes over a macro of that name. The `?` of a
/// `?mod:` is read only before a modifier; any other `?` is a wildcard.
fn modifiers(word: &Word) -> (Mods, usize) {
    let mut mods = Mods::default();
    let global = word.quote_at != Some(0) && word.text.starts_with('?');
    let mut start = usize::from(global);
    loop {
        let rest = &word.text[start..];
        let skipped = if rest.starts_with("::") { 2 } else { 0 };
        let Some(colon) = rest[skipped..].find(':') else {
            break;
        };
        if word
            .quote_at
            .is_some_and(|at| at <= start + skipped + colon)
        {
            break;
        }
        let name = &rest[skipped..skipped + colon];
        match modifier_named(name) {
            Some((modifier, on)) => {
                mods.set_outer(modifier, on);
                start += skipped + colon + 1;
            }
            None => {
                if skipped > 0 && function_named(name).is_some() {
                    start += skipped;
                }
                break;
            }
        }
    }
    if global && mods.is_empty() {
        return (mods, 0);
    }
    (mods, start)
}

/// The words with each `?mod:` read: its modifiers hold for every term after
/// it that does not set them itself, and a later `?mod:` replaces one it
/// sets. Text after the modifiers, as in `?case:Foo`, is a term under them.
fn with_global_modifiers(lexemes: Vec<Lexeme>) -> Vec<Lexeme> {
    let mut global = Mods::default();
    lexemes
        .into_iter()
        .filter_map(|lexeme| {
            let mut word = match lexeme {
                Lexeme::Word(word) => word,
                other => return Some(other),
            };
            if word.text.starts_with('?') {
                let (mods, start) = modifiers(&word);
                global = mods.over(global);
                if start > 0 && start == word.text.len() && word.quote_at.is_none() {
                    return None;
                }
                // Cut off, so that they do not apply to this term twice.
                word.text.drain(..start);
                word.quote_at = word.quote_at.map(|at| at - start);
            }
            word.global = global;
            Some(Lexeme::Word(word))
        })
        .collect()
}

enum Lexeme {
    Word(Word),
    /// `!`
    Not,
    /// `|`
    Or,
    /// `<`, with its column in the query.
    Open(usize),
    /// `>`, with its column in the query.
    Close(usize),
}

/// What the word before a `<` makes of the group that starts there.
enum GroupValue {
    /// Nothing: the word is a term of its own.
    Apart,
    /// Its value: `file:<a|b>` is the files that match the group. `negated`
    /// is the value's own `!`.
    Taken { negated: bool },
    /// Its value, which the function cannot take.
    Refused,
}

impl Word {
    fn group_value(&self) -> GroupValue {
        let (mods, start) = modifiers(self);
        if self.quote_at.is_some() || case_directive(&self.text).is_some() {
            return GroupValue::Apart;
        }
        if start > 0 && self.text.len() == start {
            // A `?mod:` holds for every term after it, a group's included.
            return if self.text.starts_with('?') {
                GroupValue::Apart
            } else {
                GroupValue::Refused
            };
        }
        let Some((name, value @ ("" | "!"))) = function_parts(self) else {
            return GroupValue::Apart;
        };
        match function_named(name) {
            // A modifier in front would not reach the group, but a `?mod:`
            // does.
            Some(Function::Kind(_) | Function::Type(_))
                if mods.is_empty() || self.text.starts_with('?') =>
            {
                GroupValue::Taken {
                    negated: value == "!",
                }
            }
            // `empty:` takes no value, and an unknown function has an error
            // of its own.
            Some(Function::Empty) | None => GroupValue::Apart,
            Some(_) => GroupValue::Refused,
        }
    }

    /// Whether the word so far is a `regex:` term, whose `|` and `!` belong
    /// to the expression, as in es, where `|` is the regex alternation.
    fn is_regex(&self) -> bool {
        function_parts(self).is_some_and(|(name, value)| match function_named(name) {
            Some(Function::Regex) => true,
            Some(Function::WholeName) => value
                .split_once(':')
                .is_some_and(|(modifier, _)| function_named(modifier) == Some(Function::Regex)),
            _ => false,
        })
    }

    /// Whether the word so far is a comparing function's name and colon, with
    /// at most the value's own `!`, so a `<` or `>` here starts its value.
    fn starts_comparison(&self) -> bool {
        function_parts(self).is_some_and(|(name, value)| {
            matches!(value, "" | "!") && function_named(name).is_some_and(Function::compares)
        })
    }

    /// Whether a `<` or `>` here, with `rest` after it, starts a comparison:
    /// the value's first, or the next one of a `;` list, as in
    /// `size:<1kb;>1gb`. In `<size:1kb;>` nothing follows it, so it closes the
    /// group.
    fn takes_comparison(&self, rest: &str) -> bool {
        let is_followed =
            rest.starts_with(|c: char| !c.is_whitespace() && !matches!(c, '<' | '>' | '|'));
        self.starts_comparison()
            || is_followed
                && function_parts(self).is_some_and(|(name, value)| {
                    value.ends_with(';') && function_named(name).is_some_and(Function::compares)
                })
    }
}

/// The length of a value group after its `<`, through its closing `>`, such
/// as `1kb|2kb>` in `size:<1kb|2kb>`. The group lies in the unbroken text
/// that follows, `|` separates its values, and it ends at the first `>` that
/// does not start a value's comparison. `None` when that text holds no group
/// of two values or more, or the group holds a `:`, so that
/// `<size:<1kb|ext:pdf>` stays a group of terms.
fn value_group(rest: &str) -> Option<usize> {
    let run = &rest[..rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len())];
    let mut previous = '<';
    for (at, c) in run.char_indices() {
        if c == '>' && !matches!(previous, '<' | '|') {
            let values = &run[..at];
            return (values.contains('|') && !values.contains(':')).then_some(at + 1);
        }
        previous = c;
    }
    None
}

/// Splits the query into words and operators. Unquoted whitespace and `|`
/// end a word, and an unquoted `!` must start one, except in a `regex:`
/// value or a comparing function's value group; inside double quotes every
/// character is text.
fn lex(input: &str) -> Result<Vec<Lexeme>, QueryError> {
    let mut lexemes = Vec::new();
    let mut word: Option<Word> = None;
    let mut in_quotes = false;
    // The byte at which a value group's closing `>` lies.
    let mut group_end = None;
    // For each open group, whether it is a function's value, which is one
    // group together with the function, so `!` and `|` apply to both.
    let mut taken = Vec::new();
    for (column, (at, ch)) in (1..).zip(input.char_indices()) {
        if in_quotes {
            if ch == '"' {
                in_quotes = false;
            } else {
                word.get_or_insert_default().text.push(ch);
            }
            continue;
        }
        if ch == '<'
            && word.as_ref().is_some_and(Word::starts_comparison)
            && let Some(length) = value_group(&input[at + 1..])
        {
            group_end = Some(at + length);
        }
        if group_end.is_some_and(|end| at <= end) {
            word.get_or_insert_default().text.push(ch);
            continue;
        }
        if matches!(ch, '|' | '!' | '<' | '>')
            && let Some(regex) = word.as_mut().filter(|word| {
                word.is_regex() && (!matches!(ch, '<' | '>') || word.quote_at.is_none())
            })
        {
            regex.text.push(ch);
            continue;
        }
        match ch {
            '"' => {
                let word = word.get_or_insert_default();
                if word.quote_at.is_none() {
                    word.quote_at = Some(word.text.len());
                }
                in_quotes = true;
            }
            '|' => {
                lexemes.extend(word.take().map(Lexeme::Word));
                lexemes.push(Lexeme::Or);
            }
            '!' if word.is_none() => lexemes.push(Lexeme::Not),
            // A value's own `!`, right after the colon of a function that
            // reads it ([`own_not`]), or of one whose value is a name that
            // may start with `!`, as in Everything 1.5. After any other
            // function, a `!` that searched as text would find almost
            // nothing, so it is still refused.
            '!' if word.as_ref().is_some_and(|word| {
                function_parts(word).is_some_and(|(name, value)| {
                    value.is_empty()
                        && matches!(
                            function_named(name),
                            Some(
                                Function::Kind(_)
                                    | Function::Type(_)
                                    | Function::Size
                                    | Function::Date(_)
                                    | Function::Stem
                                    | Function::AncestorName
                                    | Function::Related(..)
                            )
                        )
                })
            }) =>
            {
                word.get_or_insert_default().text.push(ch);
            }
            '!' => {
                return Err(QueryError::Malformed(Malformed::MisplacedNot));
            }
            '<' if !(word.as_ref()).is_some_and(|word| word.takes_comparison(&input[at + 1..])) => {
                let value = word.as_ref().map_or(GroupValue::Apart, Word::group_value);
                let mut word = word.take();
                if let (GroupValue::Taken { negated: true } | GroupValue::Refused, Some(word)) =
                    (&value, &mut word)
                    && word.text.ends_with('!')
                {
                    word.text.pop();
                }
                match value {
                    GroupValue::Apart => lexemes.extend(word.map(Lexeme::Word)),
                    GroupValue::Taken { negated } => {
                        lexemes.push(Lexeme::Open(column));
                        lexemes.extend(word.map(Lexeme::Word));
                        lexemes.extend(negated.then_some(Lexeme::Not));
                    }
                    GroupValue::Refused => {
                        let function = word.unwrap_or_default().text;
                        return Err(QueryError::Malformed(Malformed::GroupAsValue(function)));
                    }
                }
                lexemes.push(Lexeme::Open(column));
                taken.push(matches!(value, GroupValue::Taken { .. }));
            }
            '>' if !(word.as_ref()).is_some_and(|word| word.takes_comparison(&input[at + 1..])) => {
                lexemes.extend(word.take().map(Lexeme::Word));
                lexemes.push(Lexeme::Close(column));
                if taken.pop() == Some(true) {
                    lexemes.push(Lexeme::Close(column));
                }
            }
            c if c.is_whitespace() => lexemes.extend(word.take().map(Lexeme::Word)),
            c => {
                let word = word.get_or_insert_default();
                word.text.push(c);
            }
        }
    }
    lexemes.extend(word.map(Lexeme::Word));
    Ok(lexemes)
}

/// A word after its `!` operators; an odd number of them negates it.
struct Item {
    negated: bool,
    value: Atom,
}

enum Atom {
    Word(Word),
    Group(Vec<Vec<Item>>),
}

const MAX_GROUP_DEPTH: usize = 32;

/// The lexemes as groups of items joined by `|`; the query AND-s the groups.
/// `opened_at` is the column of the `<` that opened this group, 0 for the
/// whole query.
fn parse_groups(
    lexemes: &mut std::iter::Peekable<std::vec::IntoIter<Lexeme>>,
    depth: usize,
    opened_at: usize,
) -> Result<Vec<Vec<Item>>, QueryError> {
    if depth > MAX_GROUP_DEPTH {
        return Err(QueryError::GroupDepth(MAX_GROUP_DEPTH));
    }
    let or_needs_terms = || QueryError::Malformed(Malformed::OrWithoutTerms);
    let mut groups: Vec<Vec<Item>> = Vec::new();
    let mut nots = 0usize;
    // After a `|`, the next word joins the last group.
    let mut joined = false;
    let mut closed = false;
    while let Some(lexeme) = lexemes.next() {
        match lexeme {
            Lexeme::Close(column) => {
                if depth == 0 {
                    return Err(QueryError::Malformed(Malformed::Grouping { column }));
                }
                closed = true;
                break;
            }
            Lexeme::Not => nots += 1,
            Lexeme::Or => {
                if groups.is_empty() || joined || nots > 0 {
                    return Err(or_needs_terms());
                }
                joined = true;
            }
            lexeme @ (Lexeme::Word(_) | Lexeme::Open(_)) => {
                let value = match lexeme {
                    Lexeme::Word(word) => Atom::Word(word),
                    Lexeme::Open(column) => Atom::Group(parse_groups(lexemes, depth + 1, column)?),
                    _ => unreachable!("only words and opening groups reach this arm"),
                };
                let value = match value {
                    // Redundant AND groups must not restart ordered name
                    // matching or turn a later filter into a separate rule.
                    Atom::Group(inner)
                        if nots.is_multiple_of(2)
                            && !joined
                            && !matches!(lexemes.peek(), Some(Lexeme::Or)) =>
                    {
                        groups.extend(inner);
                        nots = 0;
                        continue;
                    }
                    value => value,
                };
                let item = Item {
                    negated: nots % 2 == 1,
                    value,
                };
                match groups.last_mut() {
                    Some(group) if joined => group.push(item),
                    _ => groups.push(vec![item]),
                }
                nots = 0;
                joined = false;
            }
        }
    }
    if depth > 0 && (!closed || groups.is_empty()) {
        return Err(QueryError::Malformed(Malformed::Grouping {
            column: opened_at,
        }));
    }
    if joined {
        return Err(or_needs_terms());
    }
    if nots > 0 {
        return Err(QueryError::Malformed(Malformed::NotWithoutTerm));
    }
    Ok(groups)
}

/// Parses an es-style `size:` expression: a bare number, a comparison
/// (`>`, `>=`, `<`, `<=`, `=`), a range `a..b`, or a word of
/// [`SIZE_WORDS`]. Numbers accept `kb`/`mb`/`gb`/`tb` suffixes, of 1024
/// bytes each, or of 1000 under `metric:`.
fn parse_size(value: &str, metric: bool) -> Result<SizeRange, QueryError> {
    let v = value.trim();
    let malformed = |bad: &str| QueryError::Malformed(Malformed::Size(bad.to_string()));

    if let Some(word) = SIZE_WORDS.iter().find(|w| w.word.eq_ignore_ascii_case(v)) {
        return Ok(word.range);
    }

    let kilo = if metric { 1000 } else { KB };
    parse_range(v, |s| parse_bytes(s, kilo)).ok_or_else(|| malformed(v))
}

fn parse_range(value: &str, number: impl Fn(&str) -> Option<u64>) -> Option<SizeRange> {
    let v = value.trim();

    // Range a..b (either side optional).
    if let Some((lo, hi)) = v.split_once("..") {
        let min = if lo.trim().is_empty() { 0 } else { number(lo)? };
        let max = if hi.trim().is_empty() {
            u64::MAX
        } else {
            number(hi)?
        };
        // A reversed range would find nothing and look like a valid answer.
        return (min <= max).then_some(SizeRange { min, max });
    }

    // Comparison operators. Order matters: two-char ops before their one-char
    // prefixes so `>=` is not read as `>` plus a stray `=`.
    for op in [">=", "<=", ">", "<"] {
        if let Some(rest) = v.strip_prefix(op) {
            let n = number(rest)?;
            return Some(match (op, n) {
                (">=", n) => SizeRange {
                    min: n,
                    max: u64::MAX,
                },
                (">", u64::MAX) | ("<", 0) => SizeRange { min: 1, max: 0 },
                (">", n) => SizeRange {
                    min: n + 1,
                    max: u64::MAX,
                },
                ("<=", n) => SizeRange { min: 0, max: n },
                // The only remaining op.
                _ => SizeRange { min: 0, max: n - 1 },
            });
        }
    }

    // Bare number or `=N` → exact.
    let rest = v.strip_prefix('=').unwrap_or(v);
    let n = number(rest)?;
    Some(SizeRange { min: n, max: n })
}

/// Parses `"10mb"` / `"1024"` / `"2gb"` into a byte count, where a `kb` is
/// `kilo` bytes.
fn parse_bytes(s: &str, kilo: u64) -> Option<u64> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let (num, mult) = if let Some(n) = lower.strip_suffix("tb") {
        (n, kilo.pow(4))
    } else if let Some(n) = lower.strip_suffix("gb") {
        (n, kilo.pow(3))
    } else if let Some(n) = lower.strip_suffix("mb") {
        (n, kilo.pow(2))
    } else if let Some(n) = lower.strip_suffix("kb") {
        (n, kilo)
    } else if let Some(n) = lower.strip_suffix('b') {
        (n, 1)
    } else {
        (lower.as_str(), 1)
    };
    let num = num.trim();
    let value: u64 = num.parse().ok()?;
    value.checked_mul(mult)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> ParsedQuery {
        parse_query(s).unwrap()
    }

    /// The tests of a query whose clauses each hold one positive term.
    fn tests(s: &str) -> Vec<Test> {
        tests_with(s, ParseOptions::default())
    }

    /// [`tests`] of a query read as `options` say.
    fn tests_with(s: &str, options: ParseOptions) -> Vec<Test> {
        parse_query_with(s, options)
            .unwrap_or_else(|e| panic!("{s}: {e}"))
            .clauses
            .into_iter()
            .map(|clause| match <[Term; 1]>::try_from(clause.terms) {
                Ok(
                    [
                        Term {
                            negated: false,
                            test,
                        },
                    ],
                ) => test,
                Ok([term]) => panic!("{s}: a negated {term:?}"),
                Err(terms) => panic!("{s}: a clause of {terms:?}"),
            })
            .collect()
    }

    fn name(s: &str) -> Test {
        Test::Name(s.to_string())
    }

    #[test]
    fn space_separated_terms_are_anded_as_typed() {
        assert_eq!(tests("Report Invoice"), [name("Report"), name("Invoice")]);
        assert!(!q("Report Invoice").match_case);
    }

    #[test]
    fn quoted_phrase_keeps_spaces() {
        assert_eq!(tests("\"quarterly report\""), [name("quarterly report")]);
    }

    #[test]
    fn case_directive_variants_are_consumed_not_searched() {
        // `case:0` must be recognized (and disable case sensitivity), never
        // leak as a literal "case:0" search term.
        assert!(q("Report case:").match_case);
        assert!(!q("Report case:0").match_case);
        assert_eq!(tests("Report case:0"), [name("Report")]);
        assert!(q("Report case:1").match_case);
        // Last directive wins.
        assert!(!q("case:1 foo case:0").match_case);
        assert!(q("case:0 foo case:1").match_case);
    }

    #[test]
    fn path_term_detected_by_separator() {
        assert_eq!(
            tests("projects\\src"),
            [Test::Path("projects\\src".to_string())]
        );
    }

    /// A wildcard with a separator, and a `path:` value with a wildcard, match
    /// the full path; neither is a name wildcard, which no name with a
    /// separator could ever match.
    #[test]
    fn a_wildcard_with_a_separator_is_a_path_wildcard() {
        for query in [r"*\docs\*.md", "*/docs/*.md", "path:*.md"] {
            assert!(
                matches!(tests(query)[..], [Test::PathWildcard(_)]),
                "{query}"
            );
        }
        assert_eq!(
            tests(r"file:*\docs\*"),
            [
                Test::PathWildcard(r"*\docs\*".to_string()),
                Test::Kind(Kind::File)
            ]
        );
        assert_eq!(tests("path:docs"), [Test::Path("docs".to_string())]);
        assert_eq!(tests("*.rs"), [Test::NameWildcard("*.rs".to_string())]);
    }

    /// `-case` sets the default; a `case:` directive overrides it either way.
    #[test]
    fn the_case_switch_is_the_default_a_directive_overrides() {
        let case = |text, match_case| {
            let options = ParseOptions {
                match_case,
                ..ParseOptions::default()
            };
            parse_query_with(text, options).unwrap().match_case
        };
        assert!(case("Report", true));
        assert!(!case("Report case:0", true));
        assert!(case("Report case:", false));
        assert!(!case("Report", false));
    }

    #[test]
    fn ext_function_splits_and_drops_the_dot() {
        assert_eq!(
            tests("ext:JPG;png;.Gif"),
            [Test::Extension(vec![
                "JPG".to_string(),
                "png".to_string(),
                "Gif".to_string()
            ])]
        );
    }

    #[test]
    fn file_and_folder_kinds() {
        assert_eq!(tests("file:"), [Test::Kind(Kind::File)]);
        assert_eq!(tests("folder:"), [Test::Kind(Kind::Folder)]);
        assert_eq!(
            tests("file:report"),
            [name("report"), Test::Kind(Kind::File)]
        );
    }

    /// A later `ext:`, `size:` or kind replaces an earlier one; AND-ing them
    /// would make `ext:cs ext:txt` match nothing.
    #[test]
    fn a_later_filter_replaces_an_earlier_one() {
        assert_eq!(
            tests("ext:cs size:1 file: a ext:txt size:2 folder:"),
            [
                name("a"),
                Test::Kind(Kind::Folder),
                Test::Size(SizeRange { min: 2, max: 2 }),
                Test::Extension(vec!["txt".to_string()]),
            ]
        );
    }

    fn size(query: &str) -> SizeRange {
        match tests(query)[..] {
            [Test::Size(range)] => range,
            ref other => panic!("{query}: {other:?}"),
        }
    }

    #[test]
    fn size_operators_ranges_and_constants() {
        let range = |min, max| SizeRange { min, max };
        assert_eq!(size("size:>1mb"), range(MB + 1, u64::MAX));
        assert_eq!(size("size:>=1mb"), range(MB, u64::MAX));
        assert_eq!(size("size:1mb..10mb"), range(MB, 10 * MB));
        assert_eq!(size("size:1024"), range(1024, 1024));
        assert_eq!(size("size:..500"), range(0, 500));
    }

    /// As in Everything, a size constant starts above the previous one's
    /// maximum, so a file of exactly 10 KB is tiny and not small, and an
    /// empty file is not tiny (#20).
    #[test]
    fn a_size_on_a_boundary_matches_one_constant() {
        let range = |min, max| SizeRange { min, max };
        assert_eq!(size("size:tiny"), range(1, 10 * KB));
        assert_eq!(size("size:small"), range(10 * KB + 1, 100 * KB));
    }

    fn clauses(s: &str) -> Vec<Vec<Term>> {
        q(s).clauses
            .into_iter()
            .map(|clause| clause.terms)
            .collect()
    }

    fn term(negated: bool, test: Test) -> Term {
        Term { negated, test }
    }

    /// `|` binds tighter than the space, as in es, and `!` negates the term
    /// after it, a function included. `!file:report` excludes the files whose
    /// names contain report, so either test failing passes, and a negated
    /// filter leaves the filter that stands alone in place.
    #[test]
    fn operators_build_clauses_of_possibly_negated_terms() {
        assert_eq!(
            clauses("a|b !c"),
            [
                vec![term(false, name("a")), term(false, name("b"))],
                vec![term(true, name("c"))],
            ]
        );
        assert_eq!(clauses("a | b"), clauses("a|b"));
        assert_eq!(clauses("!!a"), clauses("a"));
        assert_eq!(
            clauses("!file:report"),
            [vec![
                term(true, Test::Kind(Kind::File)),
                term(true, name("report"))
            ]]
        );
        let x = || term(false, name("x"));
        assert_eq!(
            clauses("x|file:report"),
            [
                vec![x(), term(false, Test::Kind(Kind::File))],
                vec![x(), term(false, name("report"))],
            ]
        );
        let ext = |e: &str| Test::Extension(vec![e.to_string()]);
        assert_eq!(
            clauses("ext:cs !ext:txt"),
            [vec![term(true, ext("txt"))], vec![term(false, ext("cs"))]]
        );
        // Quoted, an operator is text.
        assert_eq!(tests("\"a|b\" \"!c\""), [name("a|b"), name("!c")]);
    }

    /// An operator without its term, or a `!` inside a term, has no meaning
    /// that a search could answer without guessing.
    #[test]
    fn an_operator_without_its_term_is_refused() {
        for query in [
            "a|", "|a", "a||b", "!", "a !", "!|a", "a!b", "!case:", "a|path:", "ext:!pdf",
            "file:!", "file:! a", "audio:!",
        ] {
            assert!(
                matches!(
                    parse_query(query),
                    Err(QueryError::Malformed(
                        Malformed::MisplacedNot
                            | Malformed::NotWithoutTerm
                            | Malformed::OrWithoutTerms
                            | Malformed::OperatorOnNothing(_)
                    ))
                ),
                "{query}"
            );
        }
    }

    /// A group after a function was a term of its own, so `ext:<pdf|doc>`
    /// found the files without an extension, and `file:!<a|b>` those with a
    /// or b (reported defect).
    #[test]
    fn a_group_after_a_function_is_its_value_or_is_refused() {
        for (query, same) in [
            ("file:<a|b>", "<file: a|b>"),
            ("file:!<a|b>", "<file: !a !b>"),
            ("x|file:<a|b>", "x|<file: a|b>"),
            ("file:<a|b>|x", "<file: a|b>|x"),
            ("!file:<a|b>", "!<file: a|b>"),
            ("<audio:<a|b> c>", "audio: a|b c"),
            ("?prefix:<a|b>", "<prefix:a|prefix:b>"),
            ("?prefix:file:<a|b>", "?prefix: <file: a|b>"),
            ("ext: <a|b>", "ext: a|b"),
            ("<a ext:>", "a ext:"),
        ] {
            assert_eq!(parse_query(query), parse_query(same), "{query}");
            assert!(parse_query(query).is_ok(), "{query}");
        }
        for (query, function) in [
            ("ext:<pdf|doc>", "ext:"),
            ("child:<a|b>", "child:"),
            ("stem:!<a|b>", "stem:"),
            ("prefix:<a|b>", "prefix:"),
            ("case:file:<a|b>", "case:file:"),
        ] {
            assert_eq!(
                parse_query(query),
                Err(QueryError::Malformed(Malformed::GroupAsValue(
                    function.to_owned()
                ))),
                "{query}"
            );
        }
        assert_eq!(
            parse_query("a file:<b"),
            Err(QueryError::Malformed(Malformed::Grouping { column: 8 }))
        );
    }

    #[test]
    fn groups_preserve_comparisons_and_reject_unbalanced_or_empty_expressions() {
        for query in ["a<b", "a>", "<>", "<a|>", "<a !>"] {
            assert!(parse_query(query).is_err(), "{query}");
        }
        // The error names the column of the `<` or `>` at fault.
        for (query, column) in [("a<b", 2), ("a>", 2), ("<>", 1), ("a <b <c>", 3)] {
            assert_eq!(
                parse_query(query),
                Err(QueryError::Malformed(Malformed::Grouping { column })),
                "{query}"
            );
        }
        assert_eq!(parse_query("<<a b>|c>"), parse_query("a|c b|c"));
        assert_eq!(parse_query("!<a b>"), parse_query("!a|!b"));
        assert_eq!(parse_query("!<a|b>"), parse_query("!a !b"));
        assert_eq!(parse_query("<size:<1kb>"), parse_query("size:<1kb"));
        assert_eq!(parse_query("<size:1kb;>"), parse_query("size:1kb;"));
        assert_eq!(parse_query(r#"<regex:"^a$">"#), parse_query("regex:^a$"));
        assert_eq!(parse_query("<regex:^a$ >"), parse_query("regex:^a$"));
        assert_eq!(
            size("size:<1kb"),
            SizeRange {
                min: 0,
                max: KB - 1
            }
        );
        assert_eq!(tests("\"a<b\""), [name("a<b")]);
    }

    #[test]
    fn groups_bound_nesting_and_boolean_expansion() {
        let nested = format!(
            "{}a{}",
            "<".repeat(MAX_GROUP_DEPTH + 1),
            ">".repeat(MAX_GROUP_DEPTH + 1)
        );
        assert_eq!(
            parse_query(&nested),
            Err(QueryError::GroupDepth(MAX_GROUP_DEPTH))
        );
        let expanded = std::iter::repeat_n("<a b>", 9)
            .collect::<Vec<_>>()
            .join("|");
        assert!(matches!(
            parse_query(&expanded),
            Err(QueryError::TooManyTerms(_))
        ));
    }

    #[test]
    fn redundant_groups_preserve_ordered_words_and_last_wins_filters() {
        let options = ParseOptions {
            ordered_terms: true,
            term_match: TermMatch::NameStart,
            ..ParseOptions::default()
        };
        for text in ["red <blue green>", "<red> blue <green>"] {
            assert_eq!(
                parse_query_with(text, options),
                parse_query_with("red blue green", options)
            );
        }
        assert_eq!(parse_query("size:1 <size:2>"), parse_query("size:2"));
    }

    #[test]
    fn explicit_index_filters_share_existing_semantics() {
        assert_eq!(parse_query("ext:*.rs;*.txt"), parse_query("ext:rs;txt"));
        assert_eq!(
            parse_query(r"name:report full-path:C:\repo"),
            parse_query(r"nopath:report path:C:\repo")
        );
        assert_eq!(
            tests("size:unknown size:1"),
            [Test::Size(SizeRange { min: 1, max: 1 })]
        );
        assert_eq!(
            tests("size:1 size:unknown dm:unknown"),
            [
                Test::Unknown(Metadata::DateModified),
                Test::Unknown(Metadata::Size)
            ]
        );
        assert!(parse_query("namelen:1kb").is_err());
        assert!(parse_query("<case:0 report> case:1").unwrap().match_case);
        assert!(!parse_range("<0", |s| s.parse().ok()).unwrap().contains(0));
        assert!(
            !parse_range(">18446744073709551615", |s| s.parse().ok())
                .unwrap()
                .contains(u64::MAX)
        );
    }

    /// Bug 2: an unknown function is refused, because searched as text it
    /// would match no name and the empty answer would look valid. A drive
    /// letter is not a function.
    #[test]
    fn an_unknown_function_is_refused() {
        assert_eq!(
            parse_query("x !DA:today"),
            Err(QueryError::UnknownFunction("DA".to_string()))
        );
        assert_eq!(tests(r"C:\repo"), [Test::Path(r"C:\repo".to_string())]);
    }

    /// Quotes delimit a function's value, as in es (bug 10); quoted before
    /// its colon, a term is a phrase.
    #[test]
    fn quotes_delimit_a_function_value() {
        assert_eq!(
            tests(r#"path:"C:\Program Files""#),
            [Test::Path(r"C:\Program Files".to_string())]
        );
        assert_eq!(tests(r#""path:x""#), [name("path:x")]);
    }

    fn path(s: &str) -> Test {
        Test::Path(s.to_string())
    }

    fn path_wildcard(s: &str) -> Test {
        Test::PathWildcard(s.to_string())
    }

    fn parent(s: &str) -> Test {
        Test::Parent(s.to_string())
    }

    /// Full paths hold `\`, so a `/` in a path term, a path wildcard or a
    /// `path:` or `parent:` value would never match (bug 9).
    #[test]
    fn a_slash_in_a_path_is_a_backslash() {
        assert_eq!(
            tests("docs/agents C:/repo/*.cs path:a/b parent:C:/repo"),
            [
                path(r"docs\agents"),
                path_wildcard(r"C:\repo\*.cs"),
                path(r"a\b"),
                parent(r"C:\repo"),
            ]
        );
    }

    /// A path term that starts with `.\` or `..\`, and a `parent:` folder
    /// that is not absolute, are below the working directory; a path term
    /// keeps its trailing separator, which limits it to what is below the
    /// folder. Without a working directory, as in the window, each is
    /// refused, never searched as text that matches nothing.
    #[test]
    fn a_relative_path_is_below_the_working_directory() {
        let in_src = ParseOptions {
            working_dir: Some(r"C:\repo\src"),
            ..ParseOptions::default()
        };
        assert_eq!(
            tests_with(r"./ ..\docs\*.md docs\.\x parent:.. parent:sub", in_src),
            [
                path(r"C:\repo\src\"),
                path_wildcard(r"C:\repo\docs\*.md"),
                path(r"docs\.\x"),
                parent(r"C:\repo"),
                parent(r"C:\repo\src\sub"),
            ]
        );
        assert_eq!(
            parse_query(r"x .\src"),
            Err(QueryError::RelativePath(r".\src".to_string()))
        );
        assert_eq!(
            parse_query("parent:src"),
            Err(QueryError::RelativePath("src".to_string()))
        );
        assert!(matches!(
            parse_query("parent:"),
            Err(QueryError::Malformed(Malformed::NoParentFolder))
        ));
    }

    /// A quoted term with a separator is a path term, wildcards included,
    /// because a literal `*` can never match a path; without one it is a
    /// phrase of the name, whose `*` is text (bug 10).
    #[test]
    fn a_quoted_term_with_a_separator_is_a_path_term() {
        assert_eq!(
            tests(r#""C:\Program Files (x86)\Microsoft" "C:\Program Files\*.cs" "a*b""#),
            [
                path(r"C:\Program Files (x86)\Microsoft"),
                path_wildcard(r"C:\Program Files\*.cs"),
                name("a*b"),
            ]
        );
    }

    /// `-p` makes every text term a path term, as es's Match Path does, and
    /// `nopath:` still matches the name.
    #[test]
    fn match_path_makes_text_terms_path_terms_except_nopath() {
        let match_path = ParseOptions {
            match_path: true,
            ..ParseOptions::default()
        };
        assert_eq!(
            tests_with(
                r#"report *.cs "two words" nopath:readme nopath:*.md"#,
                match_path
            ),
            [
                path("report"),
                path_wildcard("*.cs"),
                path("two words"),
                name("readme"),
                Test::NameWildcard("*.md".to_string()),
            ]
        );
    }

    /// `ww:` matches one term as whole words and `-ww` every text term; a
    /// wildcard, which already matches a whole name or path, stays a
    /// wildcard.
    #[test]
    fn whole_word_terms_keep_their_target() {
        let whole = |s: &str| Test::NameWholeWord(s.to_string());
        let whole_path = |s: &str| Test::PathWholeWord(s.to_string());
        assert_eq!(
            tests(r"ww:report ww:docs/agents ww:*.cs report"),
            [
                whole("report"),
                whole_path(r"docs\agents"),
                Test::NameWildcard("*.cs".to_string()),
                name("report"),
            ]
        );
        let whole_word = ParseOptions {
            term_match: TermMatch::WholeWords,
            ..ParseOptions::default()
        };
        assert_eq!(
            tests_with(r#"report "two words" path:docs nopath:x *.cs"#, whole_word),
            [
                whole("report"),
                whole("two words"),
                whole_path("docs"),
                whole("x"),
                Test::NameWildcard("*.cs".to_string()),
            ]
        );
    }

    /// `wordstart:` and `startwith:` match one term as `ww:` does, a value
    /// with a separator testing the full path. The window's match mode,
    /// passed as [`ParseOptions::term_match`], reaches name terms only: a
    /// path term, a `path:` or `nopath:` value and a `file:` value keep
    /// their plain meaning, so a typed folder still finds what is below it,
    /// and with -p the mode tests the full path.
    #[test]
    fn word_start_and_name_start_terms_keep_their_target() {
        let word_start = |s: &str| Test::NameWordStart(s.to_string());
        let start = |s: &str| Test::NameStart(s.to_string());
        assert_eq!(
            tests(r"wordstart:para startwith:read wordstart:docs/ag startwith:C:\repo *.cs"),
            [
                word_start("para"),
                start("read"),
                Test::PathWordStart(r"docs\ag".to_string()),
                Test::PathStart(r"C:\repo".to_string()),
                Test::NameWildcard("*.cs".to_string()),
            ]
        );
        let options = |term_match, match_path| ParseOptions {
            term_match,
            match_path,
            ..ParseOptions::default()
        };
        assert_eq!(
            tests_with(
                r"para docs\ag path:docs nopath:x ww:y file:z",
                options(TermMatch::WordStart, false)
            ),
            [
                word_start("para"),
                path(r"docs\ag"),
                path("docs"),
                name("x"),
                Test::NameWholeWord("y".to_string()),
                name("z"),
                Test::Kind(Kind::File),
            ]
        );
        assert_eq!(
            tests_with(r"para docs\ag", options(TermMatch::NameStart, true)),
            [Test::PathStart("para".to_string()), path(r"docs\ag")]
        );
    }

    #[test]
    fn ordered_words_leave_functions_and_explicit_paths_independent() {
        assert_eq!(
            tests_with(
                r"ww:para wordstart:50 startwith:par C:\docs para 50",
                ParseOptions {
                    match_path: true,
                    ordered_terms: true,
                    term_match: TermMatch::WordStart,
                    ..ParseOptions::default()
                },
            ),
            [
                Test::PathWholeWord("para".into()),
                Test::PathWordStart("50".into()),
                Test::PathStart("par".into()),
                path(r"C:\docs"),
                Test::Ordered {
                    terms: vec!["para".into(), "50".into()],
                    term_match: TermMatch::WordStart,
                    match_path: true,
                },
            ]
        );
    }

    /// A regular expression keeps its text: its `|` and `!` belong to it, as
    /// es's parser gives them to it, and its `/` is not a separator. It
    /// matches the name, or the full path with -p or when it holds `\\`.
    #[test]
    fn a_regex_keeps_its_text_and_matches_the_path_only_with_a_backslash() {
        let regex = |s: &str| Test::NameRegex(s.to_string());
        let path_regex = |s: &str| Test::PathRegex(s.to_string());
        assert_eq!(
            tests(r#"regex:^a|b!$ regex:a/b regex:\d+ regex:C:\\repo\\ regex:[\\/]x REGEX:"a b""#),
            [
                regex("^a|b!$"),
                regex("a/b"),
                regex(r"\d+"),
                path_regex(r"C:\\repo\\"),
                path_regex(r"[\\/]x"),
                regex("a b"),
            ]
        );
        assert_eq!(
            clauses("x|regex:a|b !regex:c|d"),
            [
                vec![term(false, name("x")), term(false, regex("a|b"))],
                vec![term(true, regex("c|d"))],
            ]
        );
        let match_path = ParseOptions {
            match_path: true,
            ..ParseOptions::default()
        };
        assert_eq!(tests_with(r"regex:^C:", match_path), [path_regex("^C:")]);
    }

    /// A type macro is an `ext:` list that does not replace a typed `ext:`,
    /// its value a text the files must also match, or with its own `!` must
    /// not match. Six macros pass the term limit, as a long `ext:` does.
    #[test]
    fn type_macros_are_extension_lists_with_a_text() {
        let audio = clauses("audio:x");
        assert!(
            matches!(&audio[0][..], [Term { negated: false, test: Test::Extension(exts) }] if exts.len() == 40)
        );
        assert_eq!(audio[1], [term(false, name("x"))]);
        let doc = clauses("doc:!a");
        assert_eq!(doc[1], [term(true, name("a"))]);
        assert_eq!(clauses("exe: ext:txt").len(), 2, "both lists must pass");
        let all = parse_query("audio: zip: doc: exe: image: video:").unwrap();
        assert!(matches!(
            crate::query::CompiledQuery::new(&all),
            Err(QueryError::TooManyTerms(_))
        ));
    }

    /// A value's own `!` negates what `file:`, `folder:`, `size:` and `dm:`
    /// test, as in Everything 1.5; in the value of `stem:` and of the
    /// functions of related entries it is text, and after any other function
    /// or inside a term it is refused.
    #[test]
    fn a_value_s_own_not_negates_its_test() {
        assert_eq!(
            clauses("file:!dot"),
            [
                vec![term(true, name("dot"))],
                vec![term(false, Test::Kind(Kind::File))]
            ]
        );
        assert_eq!(
            clauses("size:!1kb"),
            [vec![term(
                true,
                Test::Size(SizeRange {
                    min: 1024,
                    max: 1024
                })
            )]]
        );
        assert_eq!(
            tests("descendant:!x"),
            [Test::Related {
                relation: Relation::Descendant,
                kind: None,
                text: "!x".to_owned()
            }]
        );
        assert!(matches!(
            parse_query("a!b"),
            Err(QueryError::Malformed(Malformed::MisplacedNot))
        ));
    }

    /// The functions that map onto tests gozler already has: `endwith:` is a
    /// wildcard, `ancestor:` a start of the full path for each folder, one
    /// of which must pass whatever its case, and `diacritics:` adds a plain
    /// name term that the name scan can find. A count function alone means
    /// any count but 0, and its `<` is a comparison, not a group.
    #[test]
    fn new_functions_map_onto_their_tests() {
        assert_eq!(tests("endwith:.txt"), [Test::NameWildcard("*.txt".into())]);
        let below = |folder: &str| {
            term(
                false,
                Test::Cased {
                    match_case: false,
                    test: Box::new(Test::PathStart(folder.into())),
                },
            )
        };
        let either = [vec![below(r"C:\w\"), below(r"C:\x\")]];
        assert_eq!(clauses(r"ancestor:C:\w;C:\x\"), either);
        assert_eq!(clauses(r"case:ancestor:C:\w;C:\x\"), either);
        assert_eq!(tests("stem:"), [Test::Stem("?*".into())]);
        assert_eq!(
            tests("diacritics:café"),
            [name("café"), Test::Diacritics("café".into())]
        );
        assert_eq!(
            tests("descendant-count: sibling-folder-count:<3"),
            [
                Test::DescendantCount {
                    kind: None,
                    range: SizeRange {
                        min: 1,
                        max: u64::MAX
                    }
                },
                Test::SiblingCount {
                    kind: Some(Kind::Folder),
                    range: SizeRange { min: 0, max: 2 }
                }
            ]
        );
        assert_eq!(
            tests("ancestor-sibling-file:x"),
            [Test::Related {
                relation: Relation::AncestorSibling,
                kind: Some(Kind::File),
                text: "x".to_owned()
            }]
        );
    }

    /// A `parent:` pattern matches the whole full path of the folder, `*`
    /// across separators, and only what is directly in it; a relative one
    /// starts from the working directory, as a relative `parent:` folder
    /// does. A literal `.` must stay a dot, or `a.b` would find `axb`.
    #[test]
    fn a_parent_pattern_matches_the_folder_s_full_path() {
        assert_eq!(
            tests("parent:*@babel*"),
            [Test::PathRegex(r"\A.*@babel.*\\[^\\]+\z".to_owned())]
        );
        let options = ParseOptions {
            working_dir: Some(r"C:\w"),
            ..ParseOptions::default()
        };
        assert_eq!(
            tests_with("parent:a.b/?x/", options),
            [Test::PathRegex(r"\AC:\\w\\a\.b\\.x\\[^\\]+\z".to_owned())]
        );
        assert!(matches!(
            parse_query("parent:node*"),
            Err(QueryError::RelativePath(_))
        ));
    }

    /// A comparing function's `;` list or `<a|b>` group passes when one of
    /// its values does, or with the list's own `!`, when none does. A group
    /// that holds a function stays a group of terms, as it was before
    /// value groups.
    #[test]
    fn a_list_of_values_passes_when_one_does() {
        let kb = |n| Test::Size(SizeRange { min: n, max: n });
        let both = vec![term(false, kb(1024)), term(false, kb(2048))];
        assert_eq!(clauses("size:1kb;2kb"), std::slice::from_ref(&both));
        assert_eq!(clauses("size:<1kb|2kb>"), [both]);
        assert_eq!(
            clauses("size:!1kb;2kb"),
            [vec![term(true, kb(1024))], vec![term(true, kb(2048))]]
        );
        assert_eq!(clauses("size:<1kb;>1gb"), clauses("size:<<1kb|>1gb>"));
        assert_eq!(
            clauses("<size:<1kb|ext:pdf>"),
            [vec![
                term(false, Test::Size(SizeRange { min: 0, max: 1023 })),
                term(false, Test::Extension(vec!["pdf".into()]))
            ]]
        );
    }

    /// Modifiers stack before a term, the outermost winning, and `?mod:`
    /// holds for the terms after it that do not set the modifier
    /// themselves. A modifier before a function reaches its value, so
    /// `metric:size:<2kb` is still a comparison.
    #[test]
    fn modifiers_change_how_a_term_matches() {
        let cased = |match_case, test| Test::Cased {
            match_case,
            test: Box::new(test),
        };
        assert_eq!(tests("nocase:Foo"), [cased(false, name("Foo"))]);
        assert_eq!(tests("case:nocase:Foo"), [cased(true, name("Foo"))]);
        assert_eq!(
            tests("?case: a no-case:B"),
            [cased(true, name("a")), cased(false, name("B"))]
        );
        assert_eq!(tests("prefix:ann"), [Test::NameWordStart("ann".into())]);
        assert_eq!(
            tests("prefix:suffix:log"),
            [Test::NameWholeWord("log".into())]
        );
        assert_eq!(
            tests("suffix:log"),
            [Test::NameRegex(r"log(?:\z|[^\p{L}\p{N}])".into())]
        );
        assert_eq!(
            tests("nopunc:a.b"),
            [Test::NameRegex(r"a[^\p{L}\p{N}\s\x5C]*b".into())]
        );
        // The gap holds no separator, so `a\b\c` does not match.
        assert_eq!(
            tests(r"nopunc:nows:ab\c"),
            [Test::PathRegex(
                r"a[^\p{L}\p{N}\x5C]*b[^\p{L}\p{N}\x5C]*\\[^\p{L}\p{N}\x5C]*c".into()
            )]
        );
        assert_eq!(tests("nowildcards:a*b"), [name("a*b")]);
        assert_eq!(
            tests("metric:size:<2kb"),
            [Test::Size(SizeRange { min: 0, max: 1999 })]
        );
        assert_eq!(tests("?metric:size:<1mb"), tests("metric:size:<1mb"));
        assert_eq!(tests("?nocase:regex:a|b"), tests("nocase:regex:a|b"));
        assert_eq!(tests("::size:1kb"), tests("size:1kb"));
    }

    #[test]
    fn malformed_size_is_reported() {
        assert!(matches!(
            parse_query("size:abc"),
            Err(QueryError::Malformed(Malformed::Size(_)))
        ));
    }

    #[test]
    fn an_empty_query_matches_every_entry() {
        assert!(q("").clauses.is_empty());
        assert!(q("   ").clauses.is_empty());
    }

    mod arbitrary {
        use super::*;
        use proptest::prelude::*;

        /// Query text built from the parser's own syntax and arbitrary
        /// characters, so that functions, ranges and wildcards are reached.
        fn arb_query() -> impl Strategy<Value = String> {
            let fragment = prop_oneof![
                prop::sample::select(vec![
                    "size:",
                    "ext:",
                    "path:",
                    "parent:",
                    "nopath:",
                    "ww:",
                    "wordstart:",
                    "startwith:",
                    "wfn:",
                    "wfn:regex:",
                    "regex:",
                    "file:",
                    "folder:",
                    "case:",
                    "case:0",
                    "dm:",
                    "child:",
                    "unknown",
                    "namelen:",
                    "..",
                    ">=",
                    "<",
                    ">",
                    "=",
                    "*",
                    "?",
                    ";",
                    ".",
                    "\"",
                    " ",
                    "\\",
                    "/",
                    "!",
                    "|",
                    "kb",
                    "gb",
                    "tiny",
                    "today",
                    "thisweek",
                    "lastmonth",
                    "nextyear",
                    "last999999999days",
                    "days",
                    "-",
                ])
                .prop_map(str::to_string),
                "[0-9]{1,24}",
                "\\PC{0,4}",
            ];
            prop::collection::vec(fragment, 0..12).prop_map(|parts| parts.concat())
        }

        proptest! {
            /// A person can type any text in the window and on the command
            /// line, and a panic would end the program instead of naming the
            /// mistake. The query start is the earliest and the latest one
            /// jiff holds, so date arithmetic leaves its range.
            #[test]
            fn arbitrary_text_errors_instead_of_panicking(
                input in arb_query(),
                match_case in any::<bool>(),
                latest in any::<bool>(),
            ) {
                let start = QueryStart {
                    week_start: jiff::civil::Weekday::Monday,
                    now: if latest { jiff::Timestamp::MAX } else { jiff::Timestamp::MIN },
                    time_zone: jiff::tz::TimeZone::UTC,
                };
                let options = ParseOptions {
                    match_case,
                    query_start: Some(&start),
                    ..ParseOptions::default()
                };
                let _ = parse_query_with(&input, options);
            }
        }
    }
}
