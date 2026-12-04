//! The search functions that test entries related to the one they find:
//! `descendant:`, `sibling:`, `parent-child:`, `parent-sibling:`,
//! `ancestor-child:`, `ancestor-sibling:`, `ancestor-name:` and
//! `sibling-count:`, with their `-file` and `-folder` forms.
//! `descendant-count:` is not here: it reads the counts the index keeps for
//! each folder.
//!
//! Each answer is a folder's: what is below it, what it holds, or what is
//! above it. So a scan works out each folder's answer once and keeps it in a
//! [`Memo`], and a scan of every entry costs one pass over the child links of
//! the folders it reaches. A walk for each candidate would instead cost a
//! pass over a folder for each entry in it. The memo holds at most a few
//! numbers for each folder of the volume for each related check, and the
//! scan drops it when it ends.
//!
//! A related entry counts only when the request sees it, as for `child:`,
//! so a folder never tells a filtered user of a name that user may not
//! list. A synthetic entry, such as the root or lost+found, is no relative,
//! and the entries below one are not descendants of the folders above it.

use super::engine::{Matcher, is_kind};
use super::parse::{Kind, Relation as Typed, SizeRange};
use super::paths::NameForm;
use super::wildcard::CodePointBuf;
use crate::index::volume::MAX_PATH_HOPS;
use crate::index::{SeenBy, VolumeIndex};
use crate::types::{EntryIdx, NIL};
use rustc_hash::FxHashMap;

/// A compiled related check, and the slot of its answers in a [`Memo`].
pub(super) struct Related {
    pub(super) relation: Relation,
    /// Numbers the related checks of one query from 0.
    pub(super) slot: usize,
}

/// Which entries a [`Related`] check reads, and what it tests of them.
pub(super) enum Relation {
    /// The test of an entry's relatives of `kind`, or of every kind, by
    /// their names.
    Named {
        relation: Typed,
        kind: Option<Kind>,
        name: NameTest,
    },
    /// A folder above the entry whose name passes.
    AncestorName(NameTest),
    /// The entry's folder holds this many other entries of `kind`.
    SiblingCount {
        kind: Option<Kind>,
        range: SizeRange,
    },
}

/// The test of a related entry's name, in the form the query compares.
pub(super) struct NameTest {
    pub(super) matcher: Matcher,
    pub(super) form: NameForm,
}

impl NameTest {
    fn passes(&self, index: &VolumeIndex, entry: EntryIdx, code_points: &mut CodePointBuf) -> bool {
        self.matcher
            .matches(self.form.name_of(index, entry), code_points)
    }
}

/// Each folder's answers to each related check of a query, for one scan of
/// one volume: the answers hold only while that index stays read-locked.
#[derive(Default)]
pub(super) struct Memo {
    /// The folders' answers, by the check's [`Related::slot`].
    slots: Vec<Answers>,
    code_points: CodePointBuf,
}

/// A check's answers for the folders it read.
#[derive(Default)]
struct Answers {
    /// What each folder holds: directly in it for most checks, at any
    /// depth for `descendant:`.
    held: FxHashMap<EntryIdx, Tally>,
    /// Whether the folder or a folder above it holds or is a relative that
    /// passes, for the checks that look up.
    above: FxHashMap<EntryIdx, Tally>,
}

/// How many related entries pass, and whether that count is complete. It is
/// not complete when the request cannot list a folder whose entries it
/// counts, so the true count may be higher.
#[derive(Clone, Copy)]
struct Tally {
    count: u64,
    complete: bool,
}

impl Tally {
    const NONE: Tally = Tally {
        count: 0,
        complete: true,
    };
}

impl Memo {
    /// Whether entry `idx` passes `related`, or `None` when the answer
    /// depends on entries in a folder the request cannot list.
    pub(super) fn test(
        &mut self,
        related: &Related,
        index: &VolumeIndex,
        idx: EntryIdx,
        seen_by: &SeenBy,
    ) -> Option<bool> {
        if self.slots.len() <= related.slot {
            self.slots.resize_with(related.slot + 1, Answers::default);
        }
        let Answers { held, above } = &mut self.slots[related.slot];
        let code_points = &mut self.code_points;
        let volume = Volume { index, seen_by };
        let parent = index.entry(idx).parent();
        let grandparent = if parent == NIL {
            NIL
        } else {
            index.entry(parent).parent()
        };
        match &related.relation {
            Relation::Named {
                relation,
                kind,
                name,
            } => {
                let mut passes = |entry| {
                    volume.counts(entry)
                        && is_kind(index, entry, *kind)
                        && name.passes(index, entry, code_points)
                };
                match relation {
                    Typed::Descendant => {
                        if !index.entry(idx).is_dir() {
                            return Some(false);
                        }
                        any(volume.below(idx, held, &mut |entry| u64::from(passes(entry))))
                    }
                    // Another entry: the entry is not its own sibling.
                    Typed::Sibling => {
                        let itself = u64::from(passes(idx));
                        let tally = volume.within(parent, held, &mut |e| u64::from(passes(e)));
                        any(Tally {
                            count: tally.count.saturating_sub(itself),
                            complete: tally.complete,
                        })
                    }
                    Typed::ParentChild => {
                        any(volume.within(parent, held, &mut |e| u64::from(passes(e))))
                    }
                    Typed::ParentSibling => {
                        any(volume.within(grandparent, held, &mut |e| u64::from(passes(e))))
                    }
                    Typed::AncestorChild | Typed::AncestorSibling => {
                        let from = if *relation == Typed::AncestorChild {
                            parent
                        } else {
                            grandparent
                        };
                        any(volume.up(from, above, &mut |folder| {
                            volume.within(folder, held, &mut |e| u64::from(passes(e)))
                        }))
                    }
                }
            }
            Relation::SiblingCount { kind, range } => {
                if parent == NIL {
                    return Some(false);
                }
                if !index.sees_into(parent, seen_by) {
                    return None;
                }
                let counted = |entry| volume.counts(entry) && is_kind(index, entry, *kind);
                let itself = u64::from(counted(idx));
                let tally = volume.within(parent, held, &mut |entry| u64::from(counted(entry)));
                Some(range.contains(tally.count.saturating_sub(itself)))
            }
            Relation::AncestorName(name) => any(volume.up(parent, above, &mut |folder| Tally {
                count: u64::from(
                    !index.is_synthetic(folder) && name.passes(index, folder, code_points),
                ),
                complete: true,
            })),
        }
    }
}

/// Whether a tally of the entries that pass holds one: yes when it counts
/// one, and unknown when it counts none but is not complete.
fn any(tally: Tally) -> Option<bool> {
    if tally.count > 0 {
        Some(true)
    } else {
        tally.complete.then_some(false)
    }
}

/// The volume as one request sees it.
struct Volume<'a> {
    index: &'a VolumeIndex,
    seen_by: &'a SeenBy,
}

impl Volume<'_> {
    /// Whether `entry` counts as a relative: the request sees it, and it is
    /// not synthetic.
    fn counts(&self, entry: EntryIdx) -> bool {
        self.index.is_seen(entry, self.seen_by) && !self.index.is_synthetic(entry)
    }

    /// The tally of the entries directly in `folder`, each adding what
    /// `add` gives for it, from `held` or counted and kept there. No folder,
    /// above the root, holds nothing.
    fn within(
        &self,
        folder: EntryIdx,
        held: &mut FxHashMap<EntryIdx, Tally>,
        add: &mut dyn FnMut(EntryIdx) -> u64,
    ) -> Tally {
        if folder == NIL {
            return Tally::NONE;
        }
        *held.entry(folder).or_insert_with(|| Tally {
            count: self.index.children(folder).map(&mut *add).sum(),
            complete: self.index.sees_into(folder, self.seen_by),
        })
    }

    /// The tally of the relatives at any depth below `folder`, each adding
    /// what `add` gives for it, from `held` or counted and kept there for
    /// `folder` and each folder below it. A walk with a stack, because a
    /// path may be [`MAX_PATH_HOPS`] folders deep.
    fn below(
        &self,
        folder: EntryIdx,
        held: &mut FxHashMap<EntryIdx, Tally>,
        add: &mut dyn FnMut(EntryIdx) -> u64,
    ) -> Tally {
        if let Some(&tally) = held.get(&folder) {
            return tally;
        }
        let open = |folder| Tally {
            count: 0,
            complete: self.index.sees_into(folder, self.seen_by),
        };
        // A folder on the stack is kept as an incomplete tally of nothing,
        // so a loop in the child links, which the index never holds, ends.
        let pending = Tally {
            count: 0,
            complete: false,
        };
        held.insert(folder, pending);
        let mut stack = vec![(folder, self.index.children(folder), open(folder))];
        while let Some((_, children, _)) = stack.last_mut() {
            let Some(child) = children.next() else {
                let (done, _, tally) = stack.pop().expect("the loop read the last folder");
                held.insert(done, tally);
                if let Some((_, _, above)) = stack.last_mut() {
                    above.count += tally.count;
                    above.complete &= tally.complete;
                }
                continue;
            };
            if !self.counts(child) {
                continue;
            }
            let added = add(child);
            let (_, _, tally) = stack.last_mut().expect("the loop read the last folder");
            tally.count += added;
            if !self.index.entry(child).is_dir() {
                continue;
            }
            if let Some(&kept) = held.get(&child) {
                tally.count += kept.count;
                tally.complete &= kept.complete;
                continue;
            }
            held.insert(child, pending);
            stack.push((child, self.index.children(child), open(child)));
        }
        held[&folder]
    }

    /// Whether `folder` or a folder above it, up to the root, passes, by
    /// what `test` gives for each, from `above` or tested and kept there for
    /// each folder on the way up. A folder passes when its tally counts one;
    /// the answer is complete when it passes or every tally on the way is.
    fn up(
        &self,
        folder: EntryIdx,
        above: &mut FxHashMap<EntryIdx, Tally>,
        test: &mut dyn FnMut(EntryIdx) -> Tally,
    ) -> Tally {
        // The folders up to the nearest kept one, nearest first.
        let mut unkept = Vec::new();
        let mut at = folder;
        let mut found = Tally::NONE;
        while at != NIL && unkept.len() < MAX_PATH_HOPS {
            if let Some(&kept) = above.get(&at) {
                found = kept;
                break;
            }
            unkept.push(at);
            at = self.index.entry(at).parent();
        }
        for &folder in unkept.iter().rev() {
            if found.count == 0 {
                let tally = test(folder);
                found = Tally {
                    count: u64::from(tally.count > 0),
                    complete: (found.complete && tally.complete) || tally.count > 0,
                };
            }
            above.insert(folder, found);
        }
        found
    }
}
