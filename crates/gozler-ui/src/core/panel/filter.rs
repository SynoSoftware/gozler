//! The text that leaves only the matching entries in a panel (DESIGN.md:
//! Filter).

use gozler_core::fold::{fold, fold_into};
use gozler_core::query::{MaskScratch, NameMask};
use gozler_core::wtf8;

#[derive(Debug)]
pub(crate) struct Filter {
    text: String,
    rule: Rule,
}

#[derive(Debug)]
enum Rule {
    /// No text yet.
    Every,
    /// Folded, anywhere in the name.
    Part(Vec<u8>),
    Mask(NameMask),
}

impl Filter {
    pub(super) fn new(text: &str) -> Filter {
        let part = || Rule::Part(fold(text.as_bytes()));
        let rule = if text.is_empty() {
            Rule::Every
        } else if text.contains(['*', '?']) {
            // A mask that is not complete yet, such as `*.jpg <(`, is a text.
            NameMask::parse(text).map_or_else(|_| part(), Rule::Mask)
        } else {
            part()
        };
        Filter {
            text: text.to_owned(),
            rule,
        }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn keeps_all(&self) -> bool {
        matches!(self.rule, Rule::Every)
    }

    pub(super) fn keeps(&self, name: &[u16], scratch: &mut Scratch) -> bool {
        scratch.name.clear();
        wtf8::from_utf16(name, &mut scratch.name);
        match &self.rule {
            Rule::Every => true,
            Rule::Part(part) => {
                scratch.folded.clear();
                fold_into(&scratch.name, &mut scratch.folded);
                (scratch.folded.windows(part.len())).any(|window| window == part.as_slice())
            }
            Rule::Mask(mask) => mask.matches(&scratch.name, &mut scratch.mask),
        }
    }
}

/// What [`Filter::keeps`] reuses from one name to the next.
#[derive(Default)]
pub(super) struct Scratch {
    name: Vec<u8>,
    folded: Vec<u8>,
    mask: MaskScratch,
}
