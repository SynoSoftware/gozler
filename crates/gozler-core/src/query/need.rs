//! The text every match of a `regex:` pattern holds ([`Need`]), so a text
//! that lacks it is turned away by a substring search before the pattern
//! runs, and a name pattern's pieces can drive the scan of the folded names.
//!
//! The `regex` crate's own literal search gives up on the many case
//! spellings of a long word in a case-insensitive pattern, as upstream goz
//! found, and then runs its automaton over every text it is given. And what
//! a pattern's matches start with ([`super::engine`]'s `regex_literals`)
//! gives the scan nothing to look for in a pattern such as `\d+_report`.

use crate::fold::fold_accents;
use memchr::memmem;
use regex::bytes::Regex;
use regex_syntax::hir::{Class, Hir, HirKind};

/// The pieces of text every match of a pattern holds, read from the pattern
/// as the `regex` crate parses it, so no answer changes.
///
/// The pattern runs on text in the query's form: the folded text when it
/// ignores case, the text as stored when it matches case. A position of the
/// pattern adds text to a piece when it can match one character only in
/// that text. A case-insensitive pattern's letter is a class of its case
/// spellings, `[Kk\u{212A}]` for `k`, and the folded text holds only the one
/// that folds to itself, `k`: a test over names with the Kelvin sign, the
/// long s, sharp s, dotted and dotless i, a ligature, accents and Hangul
/// holds that every character the fold makes folds to itself. Any other
/// position, such as `.` or `[a-z]`, an anchor or a word boundary, ends the
/// piece.
///
/// An optional part, or a repetition that may match nothing, adds nothing.
/// A repetition adds what one copy needs, and an alternation that each
/// branch needs something of adds one requirement of any of them.
#[derive(Debug)]
pub(super) struct Need {
    all: Req,
    /// The pattern runs on the folded text, as its pieces are.
    folded: bool,
}

/// A requirement of a [`Need`].
#[derive(Debug)]
enum Req {
    /// The text holds this piece.
    Piece(Box<memmem::Finder<'static>>),
    /// The text meets every one, the longest piece first.
    All(Vec<Req>),
    /// The text meets one of them.
    Any(Vec<Req>),
}

/// The shortest piece a [`Need`] keeps: one or two bytes are in most texts,
/// so searching for them costs more than it saves.
const PIECE_MIN: usize = 3;

/// The most branches an alternation's requirement keeps: past that, testing
/// each branch costs about what the pattern does.
const ANY_MAX: usize = 8;

/// The most characters a class may hold to be read as one position: the case
/// spellings of a letter are two or three.
const CLASS_MAX: u32 = 8;

impl Need {
    /// The need of `regex`, compiled from its pattern case-insensitively
    /// unless `match_case`, or `None` when a match need hold no piece.
    pub(super) fn of(regex: &Regex, match_case: bool) -> Option<Need> {
        // `utf8(false)` accepts what `regex::bytes` accepts, such as `(?-u)`
        // bytes that are no UTF-8.
        let hir = regex_syntax::ParserBuilder::new()
            .case_insensitive(!match_case)
            .utf8(false)
            .build()
            .parse(regex.as_str())
            .ok()?;
        Some(Need {
            all: Req::of(&hir, !match_case)?,
            folded: !match_case,
        })
    }

    /// Whether `text`, in the form the pattern runs on, meets every
    /// requirement: `false` means the pattern matches nowhere in it.
    #[inline]
    pub(super) fn holds(&self, text: &[u8]) -> bool {
        self.all.holds(text)
    }

    /// Pieces, in the folded names' form, one of which the folded name or
    /// path of every match holds, at most [`ANY_MAX`]: the longest piece
    /// every match holds, or one piece for each branch of an alternation.
    /// A piece of a pattern that matches case is the stored text's, whose
    /// fold holds its lowercase only when it is ASCII: folding a text that
    /// holds `é`, say, can join it with the letter before. `None` when no
    /// such set exists.
    pub(super) fn needles(&self) -> Option<Vec<Vec<u8>>> {
        self.all.needles(self.folded)
    }
}

impl Req {
    /// The requirement of `hir`, its text folded when `folded`, or `None`
    /// when it requires nothing.
    fn of(hir: &Hir, folded: bool) -> Option<Req> {
        let mut walk = Walk {
            folded,
            out: Vec::new(),
            run: Vec::new(),
        };
        walk.seq(hir);
        walk.flush();
        let mut items = walk.out;
        // The longest is usually the rarest, so it turns most texts away.
        items.sort_by_key(|item| std::cmp::Reverse(item.weight()));
        match items.len() {
            0 => None,
            1 => items.pop(),
            _ => Some(Req::All(items)),
        }
    }

    fn holds(&self, text: &[u8]) -> bool {
        match self {
            Req::Piece(finder) => finder.find(text).is_some(),
            Req::All(items) => items.iter().all(|item| item.holds(text)),
            Req::Any(items) => items.iter().any(|item| item.holds(text)),
        }
    }

    /// How telling the requirement is: the length of the piece a text must
    /// hold whichever branch matches.
    fn weight(&self) -> usize {
        match self {
            Req::Piece(finder) => finder.needle().len(),
            Req::All(items) => items.iter().map(Req::weight).max().unwrap_or(0),
            Req::Any(items) => items.iter().map(Req::weight).min().unwrap_or(0),
        }
    }

    fn needles(&self, folded: bool) -> Option<Vec<Vec<u8>>> {
        match self {
            Req::Piece(finder) if folded => Some(vec![finder.needle().to_vec()]),
            Req::Piece(finder) => {
                let piece = finder.needle();
                piece.is_ascii().then(|| vec![piece.to_ascii_lowercase()])
            }
            Req::All(items) => items.iter().find_map(|item| item.needles(folded)),
            Req::Any(items) => {
                let mut all = Vec::new();
                for item in items {
                    all.extend(item.needles(folded)?);
                }
                (all.len() <= ANY_MAX).then_some(all)
            }
        }
    }
}

/// The walk of a pattern that gathers its requirements: `run` is the piece
/// the positions read so far extend, until a position that adds no text.
struct Walk {
    folded: bool,
    out: Vec<Req>,
    run: Vec<u8>,
}

impl Walk {
    /// Ends the current piece, and keeps it when it is long enough.
    fn flush(&mut self) {
        let run = std::mem::take(&mut self.run);
        if run.len() >= PIECE_MIN {
            self.out
                .push(Req::Piece(Box::new(memmem::Finder::new(&run).into_owned())));
        }
    }

    /// Reads `hir` as the next part of a sequence.
    fn seq(&mut self, hir: &Hir) {
        match hir.kind() {
            HirKind::Empty => {}
            // The pattern compares a literal's bytes as they are, also when
            // it ignores case: a letter with case spellings is a class.
            HirKind::Literal(literal) => self.run.extend_from_slice(&literal.0),
            HirKind::Class(class) => match self.one_character(class) {
                Some(text) => self.run.extend_from_slice(&text),
                None => self.flush(),
            },
            HirKind::Look(_) => self.flush(),
            HirKind::Capture(capture) => self.seq(&capture.sub),
            HirKind::Concat(items) => items.iter().for_each(|item| self.seq(item)),
            HirKind::Repetition(rep) if rep.min == 1 && rep.max == Some(1) => self.seq(&rep.sub),
            HirKind::Repetition(rep) => {
                self.flush();
                if rep.min >= 1
                    && let Some(req) = Req::of(&rep.sub, self.folded)
                {
                    self.out.push(req);
                }
            }
            HirKind::Alternation(branches) => {
                self.flush();
                let reqs: Option<Vec<Req>> = (branches.iter())
                    .map(|branch| Req::of(branch, self.folded))
                    .collect();
                if let Some(reqs) = reqs.filter(|reqs| reqs.len() <= ANY_MAX) {
                    self.out.push(Req::Any(reqs));
                }
            }
        }
    }

    /// The bytes of the one character `class` can match in the text, or
    /// `None` when it can match several, or none.
    fn one_character(&self, class: &Class) -> Option<Vec<u8>> {
        let mut texts: Vec<Vec<u8>> = match class {
            Class::Unicode(class) => {
                let ranges = class.ranges();
                let size: u32 = (ranges.iter())
                    .map(|r| u32::from(r.end()) - u32::from(r.start()) + 1)
                    .sum();
                if size > CLASS_MAX {
                    return None;
                }
                let mut texts: Vec<Vec<u8>> = (ranges.iter())
                    .flat_map(|r| r.start()..=r.end())
                    .map(|c| c.encode_utf8(&mut [0; 4]).as_bytes().to_vec())
                    .collect();
                if self.folded {
                    texts.retain(|text| fold_accents(text) == *text);
                }
                texts
            }
            Class::Bytes(class) => {
                let ranges = class.ranges();
                let size: u32 = (ranges.iter())
                    .map(|r| u32::from(r.end()) - u32::from(r.start()) + 1)
                    .sum();
                if size > CLASS_MAX {
                    return None;
                }
                // The fold lowers each ASCII letter; a byte past ASCII is
                // part of a character, which the text holds as it is.
                (ranges.iter())
                    .flat_map(|r| r.start()..=r.end())
                    .filter(|b| !(self.folded && b.is_ascii_uppercase()))
                    .map(|b| vec![b])
                    .collect()
            }
        };
        (texts.len() == 1).then(|| texts.remove(0))
    }
}
