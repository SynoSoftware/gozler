//! Case folding for case-insensitive matching, in three forms: [`fold`],
//! which keeps accents, for telling names apart as Windows does,
//! [`fold_accents`], which also drops them, for search, and
//! [`fold_name_into`], for whether a file replaces the one of its name.
//!
//! Two tiers: an ASCII fast path (`A..=Z` → `+0x20`) and, for non-ASCII,
//! canonical decomposition, a simple 1:1 Unicode lowercase of each scalar (the
//! first scalar of `char::to_lowercase`), then canonical RECOMPOSITION. NFD
//! makes the same text fold identically whether it arrived precomposed (NFC,
//! `é` = U+00E9) or decomposed (NFD, `e` + U+0301): a filename copied from
//! macOS matches a query typed on Windows. Combining marks are KEPT, so
//! unifying the normalization form never merges genuinely distinct letters
//! (Cyrillic `й` stays distinct from `и`); accent-insensitivity is deliberately
//! NOT done here. The result is close to, but not identical to, NTFS's own
//! `$UpCase` comparison: `$UpCase` is a per-code-unit table and does not
//! normalize, so gozler additionally treats NFC and NFD spellings of the same
//! text as equal (any precomposed letter with a canonical decomposition).
//! Matching never affects index integrity. Both the needle and each candidate
//! name are folded with the same function, so comparisons stay consistent.
//!
//! [`fold_accents`] compares as Everything does with Match Diacritics off, so
//! `cafe` finds `Café`, `strasse` `Straße` and `kirmizi` `kırmızı`: it takes
//! the compatibility decomposition (`ﬁ` is `fi`), drops the combining
//! diacritical marks (U+0300 to U+036F), and spells the letters that carry
//! their accent inside them as Everything does (`ß` is `ss`, `ø` is `o`). A
//! mark with no letter before it in its name is kept, so no name folds to
//! nothing, also behind a folder in a full path. A
//! non-ASCII character whose compatibility decomposition holds `\`, `/`, `:`
//! or `.` keeps its own form, because a folded name would read as a
//! separator, a drive or an extension that it never held (full-width `＼` and
//! `：`, the dot leaders `․` `…`). The
//! index keeps names in this form only, because a second folded copy of every
//! name would cost memory on every volume; a name that only accents tell
//! apart from another is told apart by [`fold`] of its stored name.
//!
//! Input and output are WTF-8. Unpaired surrogates (code points `U+D800..=
//! U+DFFF`, which a real text needle can never contain) pass through
//! unchanged.

use crate::wtf8::{CodePoints, encode_code_point};
use smallvec::SmallVec;
use unicode_normalization::char::{
    canonical_combining_class, decompose_canonical, decompose_compatible,
};
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

mod upper;

pub use upper::upper;

/// Appends `name` (WTF-8) to `out` as Windows compares names in a folder:
/// each UTF-16 unit through [`upper()`], with no normalization. [`fold`] would
/// take a file for one whose name only its normalization form tells apart,
/// which a folder can hold beside it.
pub fn fold_name_into(name: &[u8], out: &mut Vec<u8>) {
    if name.is_ascii() {
        out.extend(name.iter().map(u8::to_ascii_uppercase));
        return;
    }
    for cp in CodePoints::new(name) {
        let cp = u16::try_from(cp).map_or(cp, |unit| u32::from(upper(unit)));
        encode_code_point(cp, out);
    }
}

/// Folds `bytes` (WTF-8) into `out` (WTF-8), case-insensitively.
pub fn fold_into(bytes: &[u8], out: &mut Vec<u8>) {
    // ASCII fast path: no canonical decomposition or combining marks are
    // possible below U+0080, so fold byte-wise with no decode.
    if bytes.is_ascii() {
        out.reserve(bytes.len());
        for &b in bytes {
            out.push(b.to_ascii_lowercase());
        }
        return;
    }
    fold_non_ascii(bytes, out);
}

/// The non-ASCII path, deliberately OUT of line.
///
/// It needs a `SmallVec<[char; 256]>` scratch, which is a 1 KiB stack frame, and
/// Rust reserves a function's whole frame on entry. Inlined into `fold_into`
/// that 1 KiB was paid by the ASCII fast path too, on every call, including the
/// per-candidate extension folding on the query hot path. Splitting it out keeps
/// `fold_into` small enough to inline and leaves the big frame to the rare path
/// that actually needs it.
#[inline(never)]
fn fold_non_ascii(bytes: &[u8], out: &mut Vec<u8>) {
    // Decompose (unify normalization form), simple-lowercase each scalar, then
    // RECOMPOSE. The round trip is what makes NFC and NFD spellings equal
    // without also making `é` equal to `e`: emitting the decomposed form would
    // leave "café" as "cafe" + U+0301, which a substring search for "cafe"
    // matches on the prefix, and which counts as five code points so `????`
    // stops matching a four-character name.
    //
    // Composition spans code points (an NFD name arrives as `e` then U+0301 as
    // two separate ones), so this buffers a run rather than working per input
    // scalar. The run is stack-sized for any NTFS name; only the non-ASCII path
    // pays for it at all.
    let mut run: SmallVec<[char; 256]> = SmallVec::new();
    for cp in CodePoints::new(bytes) {
        match char::from_u32(cp) {
            Some(c) => decompose_canonical(c, |d| run.push(lower_char(d))),
            // Surrogate / non-scalar (WTF-8): it can take part in no
            // composition, so flush the run and pass it through unchanged.
            None => {
                compose_into(&mut run, out);
                encode_code_point(cp, out);
            }
        }
    }
    compose_into(&mut run, out);
}

/// Canonically composes `run` into `out` as WTF-8 and clears it.
fn compose_into(run: &mut SmallVec<[char; 256]>, out: &mut Vec<u8>) {
    if run.is_empty() {
        return;
    }
    for c in run.iter().copied().nfc() {
        encode_code_point(c as u32, out);
    }
    run.clear();
}

pub fn fold(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    fold_into(bytes, &mut out);
    out
}

/// Folds `bytes` (WTF-8) into `out` (WTF-8), ignoring case and accents: the
/// form search compares.
pub fn fold_accents_into(bytes: &[u8], out: &mut Vec<u8>) {
    // ASCII carries no accent and decomposes to itself.
    if bytes.is_ascii() {
        return fold_into(bytes, out);
    }
    fold_accents_non_ascii(bytes, out);
}

/// [`fold_accents_into`] into a new buffer.
pub fn fold_accents(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    fold_accents_into(bytes, &mut out);
    out
}

/// The non-ASCII path of [`fold_accents_into`], out of line for the reason
/// [`fold_non_ascii`] is.
#[inline(never)]
fn fold_accents_non_ascii(bytes: &[u8], out: &mut Vec<u8>) {
    let mut run: SmallVec<[char; 256]> = SmallVec::new();
    for cp in CodePoints::new(bytes) {
        match char::from_u32(cp) {
            // A lowercase letter can decompose again, so its marks are
            // dropped too.
            Some(c) => decompose_for_search(c, |d| {
                decompose_for_search(lower_char(d), |e| push_without_accent(&mut run, e));
            }),
            None => {
                compose_into(&mut run, out);
                encode_code_point(cp, out);
            }
        }
    }
    compose_into(&mut run, out);
}

/// Gives `f` the compatibility decomposition of `c`, except for a non-ASCII
/// character whose decomposition holds `\`, `/`, `:` or `.` (full-width `＼`,
/// the dot leaders, ...): its canonical decomposition, which is itself, so
/// that folding never makes a path separator, a drive's colon or an
/// extension's dot of text that is none. `parent:C:\a＼b` then names one
/// folder, and `a\b` does not match `a＼b`.
fn decompose_for_search(c: char, f: impl FnMut(char)) {
    if !c.is_ascii() {
        let mut syntax = false;
        decompose_compatible(c, |d| syntax |= matches!(d, '\\' | '/' | ':' | '.'));
        if syntax {
            return decompose_canonical(c, f);
        }
    }
    decompose_compatible(c, f);
}

/// Appends decomposed lowercase `c` to `run` without its accent: a
/// diacritical mark after a letter is dropped, and a letter that carries its
/// accent inside it is spelled without it. Only a starter counts as the
/// letter: composition reorders the marks before the first starter, so a
/// mark kept there could follow another mark in the folded text, and
/// folding that text again would drop it. The letter counts only within the
/// mark's own path component, because the index folds each name alone, and a
/// folded full path must end with its folded name.
fn push_without_accent(run: &mut SmallVec<[char; 256]>, c: char) {
    let follows_letter = || {
        (run.iter().rev())
            .take_while(|&&r| r != '\\')
            .any(|&r| canonical_combining_class(r) == 0)
    };
    if is_diacritic(c) && follows_letter() {
        return;
    }
    match without_accent(c) {
        Some(spelled) => run.extend(spelled.chars()),
        None => run.push(c),
    }
}

/// Whether `c` is a combining diacritical mark, the marks Everything ignores.
pub(crate) fn is_diacritic(c: char) -> bool {
    ('\u{0300}'..='\u{036F}').contains(&c)
}

/// How Everything spells a lowercase letter whose accent no decomposition
/// takes off.
fn without_accent(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'ł' => "l",
        'đ' => "d",
        'þ' => "th",
        'ħ' => "h",
        'ŧ' => "t",
        'ŋ' => "n",
        'ı' => "i",
        'ς' => "σ",
        _ => return None,
    })
}

/// Each character boundary of `text`, its end included, with the length of
/// [`fold_accents`] of the text before it, which search compares.
///
/// Composition and the reordering of marks make that length differ from the
/// sum of each character's folded length, and it can even shrink as the text
/// grows. It is additive across a character that starts a segment, see
/// [`starts_segment`], so each prefix is folded only from its segment's
/// start, which keeps the work linear in the text for any real name.
pub(crate) fn folded_lengths(text: &str) -> Vec<(usize, usize)> {
    let mut scratch = Vec::new();
    let mut folded = |part: &str| {
        scratch.clear();
        fold_accents_into(part.as_bytes(), &mut scratch);
        scratch.len()
    };
    let mut lengths = Vec::with_capacity(text.len() + 1);
    // Where the current segment starts, and the folded length before it.
    let (mut segment, mut before) = (0, 0);
    for (at, c) in text.char_indices() {
        if at > segment && starts_segment(c) {
            before += folded(&text[segment..at]);
            segment = at;
        }
        lengths.push((at, before + folded(&text[segment..at])));
    }
    lengths.push((text.len(), before + folded(&text[segment..])));
    lengths
}

/// Whether `c` folds apart from the text before it in [`fold_accents`]: its
/// decomposition, lowercased and spelled without its accent, starts with a
/// starter that composes with nothing before it (combining class 0 and NFC
/// quick check Yes). Neither composition nor the reordering of marks crosses
/// such a starter, and a diacritical mark, which is no starter, is dropped
/// only after one.
fn starts_segment(c: char) -> bool {
    let first = |c: char| {
        let mut first = None;
        decompose_for_search(c, |d| {
            first.get_or_insert(d);
        });
        first.unwrap_or(c)
    };
    // The lowercase can decompose again, as `fold_accents` decomposes it.
    let lower = first(lower_char(first(c)));
    let starter = without_accent(lower)
        .and_then(|spelled| spelled.chars().next())
        .unwrap_or(lower);
    canonical_combining_class(starter) == 0
        && is_nfc_quick(std::iter::once(starter)) == IsNormalized::Yes
}

/// Simple 1:1 lowercase of one scalar: the first scalar of the full lowercase
/// mapping. 1:1 and stable, unlike full folding (ß→ss) which is not
/// length-preserving and diverges from filesystem semantics.
fn lower_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_folds_case() {
        assert_eq!(fold(b"Report.PDF"), b"report.pdf");
        assert_eq!(fold(b"already lower"), b"already lower");
        assert_eq!(fold(b"MiXeD123"), b"mixed123");
    }

    #[test]
    fn needle_and_haystack_fold_consistently() {
        // A folded needle is found in a folded haystack regardless of the
        // original case of either.
        let hay = fold("MyÇAĞAÇFile".as_bytes());
        let needle = fold("çağaç".as_bytes());
        assert!(
            hay.windows(needle.len()).any(|w| w == needle.as_slice()),
            "case-insensitive substring should match across cases"
        );
    }

    #[test]
    fn non_ascii_lowercases() {
        // Case-insensitive Cyrillic: upper and lower fold to the same thing.
        assert_eq!(fold("ФАЙЛ".as_bytes()), fold("файл".as_bytes()));
    }

    #[test]
    fn nfc_and_nfd_fold_identically() {
        // "café": precomposed (NFC, é = U+00E9) vs decomposed (NFD, e + U+0301)
        // must fold to the same bytes so a query matches regardless of the
        // normalization form the filename was stored in.
        let nfc = "caf\u{00E9}"; // café, precomposed
        let nfd = "cafe\u{0301}"; // café, e + combining acute
        assert_ne!(nfc.as_bytes(), nfd.as_bytes(), "inputs differ byte-wise");
        assert_eq!(fold(nfc.as_bytes()), fold(nfd.as_bytes()));
        // Combining marks are kept (not accent-stripped): "cafe" ≠ "café".
        // `folding_is_not_accent_insensitive` checks the stronger invariant.
        assert_ne!(fold("cafe".as_bytes()), fold(nfc.as_bytes()));
    }

    /// Unifying the normalization form must not smuggle in accent-insensitivity.
    ///
    /// Byte inequality is too weak a check: a decomposed result "cafe" +
    /// U+0301 is unequal to "cafe" while still CONTAINING it, so every
    /// substring query for "cafe" would match it. The invariant that matters is
    /// that the folded needle does not OCCUR in the folded haystack.
    #[test]
    fn folding_is_not_accent_insensitive() {
        let needle = fold("cafe".as_bytes());
        for spelling in ["caf\u{00E9}", "cafe\u{0301}"] {
            let hay = fold(spelling.as_bytes());
            assert!(
                !hay.windows(needle.len()).any(|w| w == needle.as_slice()),
                "{spelling:?}: a search for cafe must not match an accented name"
            );
        }
        // The same rule from the other side: a genuinely distinct letter stays
        // distinct through the decompose/recompose round trip. Cyrillic U+0439
        // decomposes to U+0438 + U+0306.
        assert_ne!(fold("\u{0439}".as_bytes()), fold("\u{0438}".as_bytes()));
    }

    /// A precomposed character folds to ONE code point, so `?` (which matches
    /// exactly one) keeps counting visible characters.
    #[test]
    fn folding_preserves_code_point_arity() {
        for spelling in ["caf\u{00E9}", "cafe\u{0301}"] {
            let folded = fold(spelling.as_bytes());
            assert_eq!(
                crate::wtf8::to_utf16(&folded).len(),
                4,
                "{spelling:?} must fold to 4 code points, not a decomposed 5"
            );
        }
    }

    #[test]
    fn surrogates_pass_through() {
        // Lone high surrogate embedded in WTF-8 survives folding.
        let mut bytes = Vec::new();
        crate::wtf8::from_utf16(&[0x0041, 0xD800, 0x0042], &mut bytes);
        let folded = fold(&bytes);
        // 'A' → 'a', 'B' → 'b', surrogate unchanged.
        assert_eq!(crate::wtf8::to_utf16(&folded), vec![0x0061, 0xD800, 0x0062]);
    }

    /// Search ignores accents as Everything does: the marks, the letters
    /// that hold theirs, and the compatibility forms, in either normalization
    /// form; a lone mark is kept, so no name folds to nothing.
    #[test]
    fn search_folds_away_accents() {
        for (name, query) in [
            ("Caf\u{00E9}", "cafe"),
            ("Cafe\u{0301}", "cafe"),
            ("Stra\u{00DF}e", "strasse"),
            ("k\u{0131}rm\u{0131}z\u{0131}", "kirmizi"),
            ("\u{FB01}le", "file"),
            ("\u{00C6}SIR", "aesir"),
            ("\u{00D8}resund", "oresund"),
            ("\u{0141}\u{00F3}d\u{017A}", "lodz"),
        ] {
            assert_eq!(fold_accents(name.as_bytes()), query.as_bytes(), "{name}");
        }
        assert_eq!(fold_accents("\u{0301}".as_bytes()), "\u{0301}".as_bytes());
        // Accents still tell names apart where Windows does.
        assert_ne!(fold("caf\u{00E9}".as_bytes()), fold(b"cafe"));
    }

    use proptest::prelude::*;

    proptest! {
        /// `fold_accents` is total and idempotent, as `fold` is: the index
        /// keeps names in this form and every needle is folded the same way,
        /// so a folded name folded again must not change.
        #[test]
        fn fold_accents_is_total_and_idempotent(units in proptest::collection::vec(any::<u16>(), 0..64)) {
            let mut bytes = Vec::new();
            crate::wtf8::from_utf16(&units, &mut bytes);
            let once = fold_accents(&bytes);
            let twice = fold_accents(&once);
            prop_assert_eq!(once, twice);
        }

        /// A full path folds to its folder's folded path, a `\` and its
        /// name's folded form, which the index keeps. A test that folds the
        /// path as stored strips that name off, so a difference would panic.
        #[test]
        fn a_path_folds_as_its_parts(
            folder in "[a-zÉ\u{0301}\u{0338}\u{3099}\\\\]{0,6}",
            name in "[a-zÉ\u{0301}\u{0338}\u{3099}]{0,6}",
        ) {
            let parts = [
                fold_accents(folder.as_bytes()),
                b"\\".to_vec(),
                fold_accents(name.as_bytes()),
            ];
            let path = format!("{folder}\\{name}");
            prop_assert_eq!(fold_accents(path.as_bytes()), parts.concat());
        }

        /// `fold` is total (never panics) and idempotent over arbitrary UTF-16
        /// (unpaired surrogates included): it is the case-fold basis of every
        /// query match, so folding a folded name must be a fixpoint.
        #[test]
        fn fold_is_total_and_idempotent(units in proptest::collection::vec(any::<u16>(), 0..64)) {
            let mut bytes = Vec::new();
            crate::wtf8::from_utf16(&units, &mut bytes);
            let once = fold(&bytes);
            let twice = fold(&once);
            prop_assert_eq!(once, twice);
        }

        /// The decoder path inside `fold` is total on arbitrary bytes.
        #[test]
        fn fold_never_panics_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..128)) {
            let _ = fold(&bytes);
        }
    }
    /// Folding makes no path syntax of a character that is none: full-width
    /// `＼` and `：` and the dot leaders keep their form, while other
    /// full-width letters still fold. Otherwise `a＼b` would match the path
    /// term `a\b`.
    #[test]
    fn folding_makes_no_path_syntax() {
        for kept in ["\u{FF3C}", "\u{FF1A}", "\u{2024}", "\u{2026}"] {
            assert_eq!(fold_accents(kept.as_bytes()), kept.as_bytes(), "{kept:?}");
        }
        assert_eq!(fold_accents(r"C:\a＼B".as_bytes()), r"c:\a＼b".as_bytes());
        assert_eq!(fold_accents("ｆｕｌｌ".as_bytes()), b"full");
    }
}
