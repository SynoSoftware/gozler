//! A move on one volume: each selected entry is renamed, a whole folder in
//! one call, so 100 GB moves in milliseconds (D16). No walk runs, except
//! into folders that merge: a folder of that name at the destination makes
//! the move rename each child into it, merge child folders the same way,
//! and delete each emptied source folder.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gozler_winfs::{Access, Entry, Reparse, open_entry, rename};

use crate::conflicts::{Before, Decision, Rule, Wanted, decide, listed_name};
use crate::copy::Source;
use crate::delete::{Disposition, remove};
use crate::identity::{Identity, join};
use crate::listing::{LISTING_WORDS, file_size, kind, list};
use crate::location::Reach;
use crate::names::fold;
use crate::operation::{Left, Listed, Pause, Progress, Reason};
use crate::place::{Placed, Placing, Target, place};
use crate::retry::retry_also;
use crate::tree::same_entry;
use crate::win32::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, FILE_ATTRIBUTE_DIRECTORY, is_gone, is_name_surrogate,
};

pub(crate) struct Moving<'a> {
    pub(crate) rule: Rule,
    pub(crate) cancel: &'a AtomicBool,
    pub(crate) pause: &'a Pause,
    /// Stops the move when a location went away.
    pub(crate) reach: &'a Reach,
    pub(crate) progress: &'a Progress,
}

/// What a move by renaming did.
pub(crate) struct Renamed {
    /// In the order it happened.
    pub(crate) listed: Vec<Listed>,
    /// The sources that it did not complete because a location went away or
    /// it was cancelled.
    pub(crate) left: Vec<Left>,
    /// [`crate::copy::Copied::reached`].
    pub(crate) reached: Vec<PathBuf>,
}

/// Moves `sources` into `destination`, which `identity` names, by renaming
/// them. `Source::own_folder` marks an entry already in the destination, which
/// is left alone.
pub(crate) fn move_by_rename(
    sources: Vec<Source>,
    destination: &Arc<Target>,
    identity: &Identity,
    moving: &Moving<'_>,
) -> Renamed {
    let _active = moving.pause.enter(moving.cancel);
    let stands_at = |source: &Source| {
        let below = (source.selected.identity.below(identity)).filter(|_| !source.own_folder)?;
        Some(fold(&join(&destination.verbatim, below)))
    };
    let mut run = Run {
        moving,
        unmoved: sources.iter().filter_map(stands_at).collect(),
        listed: Vec::new(),
        page: vec![0u64; LISTING_WORDS],
        disposition: Disposition::default(),
        refused: false,
    };
    let mut left = Vec::new();
    let mut reached = Vec::new();
    for source in sources {
        moving.pause.wait(moving.cancel);
        let moved = !run.stopped() && run.selected(&source, destination);
        if moved && let Some(path) = stands_at(&source) {
            run.unmoved.remove(&path);
        }
        // An entry that the stop met half done, or failed on, is not
        // complete either.
        if !moved && run.stopped() {
            left.push(source.left());
        } else if source.before.is_some() {
            reached.push(source.left().path);
        }
    }
    Renamed {
        listed: run.listed,
        left,
        reached,
    }
}

/// An entry to move, opened without following links.
struct Moved<'a> {
    name: &'a [u16],
    /// As the window gave it, for the result.
    path: &'a [u16],
    /// With the `\\?\` or `\\?\UNC\` prefix.
    from: &'a [u16],
    entry: &'a Entry,
    attributes: u32,
    reparse_tag: u32,
    /// [`Wanted::shared`].
    shared: bool,
    before: Option<Before>,
}

struct Run<'a> {
    moving: &'a Moving<'a>,
    /// The selected entries that stand below the destination and have not
    /// moved, by their folded paths as [`Target::verbatim`] spells them.
    unmoved: HashSet<Vec<u16>>,
    listed: Vec<Listed>,
    page: Vec<u64>,
    disposition: Disposition,
    /// The rename of a folder stayed refused through its retries, so a
    /// permission refuses it, and the folders after it are tried once.
    refused: bool,
}

impl Run<'_> {
    fn stopped(&self) -> bool {
        self.moving.cancel.load(Ordering::Relaxed) || self.moving.reach.is_lost()
    }

    /// Whether the entry `name` of `target` is a selected one that has not moved
    /// yet.
    fn is_unmoved(&self, target: &Target, name: &[u16]) -> bool {
        !self.unmoved.is_empty() && self.unmoved.contains(&fold(&join(&target.verbatim, name)))
    }

    fn list_entry(&mut self, entry: Left, reason: Reason) {
        self.moving.progress.add_items(1);
        (self.moving.progress).list(&mut self.listed, entry.listed(reason));
    }

    fn fail(&mut self, entry: Left, error: u32) {
        if self.moving.reach.loses(error) {
            return;
        }
        self.list_entry(entry, Reason::Failed(error));
    }

    /// Moves a selected entry. Returns whether nothing is left of it to
    /// move.
    fn selected(&mut self, source: &Source, destination: &Arc<Target>) -> bool {
        let selected = &source.selected;
        if source.own_folder {
            self.moving.progress.add_items(1);
            return true;
        }
        let opened = open_entry(&selected.verbatim, Access::Inspect, Reparse::Open)
            .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
        let (tag, entry) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                self.fail(source.left(), error.code);
                return false;
            }
        };
        let Moving { pause, cancel, .. } = *self.moving;
        let below = destination.below(&source.below.names, pause, cancel, &mut self.page);
        let target = match below {
            Ok(target) => target,
            Err(error) => {
                self.fail(source.left(), error);
                return false;
            }
        };
        // A stop leaves the names of the folder read in part.
        if self.stopped() {
            return false;
        }
        let moved = Moved {
            name: &source.name,
            path: &selected.path,
            from: &selected.verbatim,
            entry: &entry,
            attributes: tag.attributes,
            reparse_tag: tag.reparse_tag,
            shared: source.shared,
            before: source.before,
        };
        self.place_entry(&target, &moved)
    }

    /// Renames one entry into `target`, or merges a folder into the folder
    /// of its name. Returns whether the entry left its source.
    fn place_entry(&mut self, target: &Target, moved: &Moved<'_>) -> bool {
        let stat = match moved.entry.stat() {
            Ok(stat) => stat,
            Err(error) => {
                self.fail(target.left(moved.path, moved.name, None), error.code);
                return false;
            }
        };
        let size = file_size(moved.attributes, stat.size);
        let left = || target.left(moved.path, moved.name, size);
        let wanted = Wanted {
            kind: kind(moved.attributes, moved.reparse_tag),
            size: stat.size,
            last_write: stat.last_write,
            own_folder: false,
            copied: false,
            moving: true,
            // A rename stays on its volume.
            hour_apart: false,
            shared: moved.shared,
            before: moved.before,
        };
        let decision = {
            let mut names = target.names.lock().expect("one thread");
            decide(&mut names, moved.name, wanted, self.moving.rule)
        };
        match decision {
            // Of two selected entries neither replaces the other. A folder that
            // merged into one that has not moved would meet the entries that
            // are still in that one, so it stays too.
            Decision::Merge { .. } | Decision::Write { replace: true, .. }
                if self.is_unmoved(target, moved.name) =>
            {
                self.fail(left(), ERROR_ALREADY_EXISTS);
                false
            }
            Decision::Write { name, replace } => {
                let choice = self.moving.rule.choice;
                let given = name.clone();
                let left = || {
                    let name = listed_name(choice, moved.name, &given);
                    target.left(moved.path, name, size)
                };
                let placing = Placing {
                    base: moved.name,
                    name,
                    replace,
                    is_folder: moved.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
                    is_link: is_name_surrogate(moved.reparse_tag),
                    size: stat.size,
                    last_write: stat.last_write,
                    recovering: false,
                    shared: moved.shared,
                    hour_apart: false,
                };
                // A folder is not renamed while a file in it is open: Windows
                // and a server then deny access. A scanner holds a file for a
                // moment, and a NAS still holds the files that a copy wrote
                // there, so the rename of a folder is tried again as a delete
                // is.
                let waits = placing.is_folder && !self.refused;
                let cancel = self.moving.cancel;
                let mut stayed = false;
                let renamed = |to: &[u16], existing, _| {
                    let once = || rename(moved.from, to, existing).map_err(|error| error.code);
                    if !waits {
                        return once();
                    }
                    let result = retry_also(cancel, |code| code == ERROR_ACCESS_DENIED, once);
                    stayed = matches!(result, Err(ERROR_ACCESS_DENIED));
                    result
                };
                let placed = place(target, placing, choice, renamed);
                self.refused |= stayed;
                match placed {
                    Placed::Named { .. } => {
                        self.moving.progress.add_items(1);
                        true
                    }
                    Placed::Skipped(skipped) => {
                        self.list_entry(left(), Reason::Skipped(skipped));
                        false
                    }
                    Placed::Failed(error) => {
                        self.fail(left(), error);
                        false
                    }
                }
            }
            Decision::Merge { .. } => self.merge(target, moved),
            Decision::Mismatch => {
                self.fail(left(), ERROR_ALREADY_EXISTS);
                false
            }
            Decision::Resume { .. } => unreachable!("only a copied entry is unfinished"),
            Decision::Done { .. } => {
                // Equal size and time are a guess, and no hash checks it, so
                // a move never deletes a source on it.
                self.list_entry(left(), Reason::SourceKept);
                false
            }
            Decision::Skip(skipped) => {
                self.list_entry(left(), Reason::Skipped(skipped));
                false
            }
        }
    }

    /// Moves the children of the source folder into the destination folder
    /// of its name in `target`, then deletes the source folder when it is
    /// empty. Returns whether it went.
    fn merge(&mut self, target: &Target, moved: &Moved<'_>) -> bool {
        let left = || target.left(moved.path, moved.name, None);
        let into = join(&target.verbatim, moved.name);
        let into = target.child(
            &into,
            moved.shared,
            self.moving.pause,
            self.moving.cancel,
            || {
                Target::existing(into.clone(), &mut self.page, || {
                    // `Initialization` says why a shared one does not wait.
                    if !moved.shared {
                        self.moving.pause.wait(self.moving.cancel);
                    }
                    self.moving.cancel.load(Ordering::Relaxed)
                })
            },
        );
        let into = match into {
            Ok(into) => into,
            Err(error) => {
                self.fail(left(), error);
                return false;
            }
        };
        // A folder whose reparse tag is not a name surrogate, such as a
        // OneDrive folder, is listed through its filter, as the delete does.
        let source = moved.entry.reopen(Access::List).and_then(|source| {
            if moved.reparse_tag == 0 {
                return Ok((source, None));
            }
            let view = open_entry(moved.from, Access::List, Reparse::Follow)?;
            Ok((source, Some(view)))
        });
        let (source, view) = match source {
            Ok(source) => source,
            Err(error) => {
                self.fail(left(), error.code);
                return false;
            }
        };
        if let Some(view) = &view
            && let Err(error) = same_entry(&source, view)
        {
            self.fail(left(), error);
            return false;
        }
        let children_of = view.as_ref().unwrap_or(&source);
        let mut children = Vec::new();
        let mut page = std::mem::take(&mut self.page);
        let listed_all = list(
            children_of,
            &mut page,
            || {
                self.moving.pause.wait(self.moving.cancel);
                self.stopped()
            },
            |child| children.push(child),
        );
        self.page = page;
        // `children` can then be only a part of the folder.
        if self.stopped() {
            return false;
        }
        let mut emptied = true;
        if let Err(error) = listed_all {
            self.fail(left(), error);
            emptied = false;
        }
        for child in children {
            self.moving.pause.wait(self.moving.cancel);
            if self.stopped() {
                return false;
            }
            let child = match child {
                Ok(child) => child,
                Err(error) => {
                    self.fail(left(), error);
                    emptied = false;
                    continue;
                }
            };
            let path = join(moved.path, &child.name);
            let opened = children_of
                .open_child(&child.name, Access::Inspect, Reparse::Open)
                .and_then(|entry| Ok((entry.attribute_tag()?, entry)));
            let (tag, entry) = match opened {
                Ok(opened) => opened,
                Err(error) if is_gone(error.code) && !self.moving.reach.loses(error.code) => {
                    continue;
                }
                Err(error) => {
                    let size = file_size(child.attributes, child.size);
                    self.fail(into.left(&path, &child.name, size), error.code);
                    emptied = false;
                    continue;
                }
            };
            let child = Moved {
                name: &child.name,
                path: &path,
                from: &join(moved.from, &child.name),
                entry: &entry,
                attributes: tag.attributes,
                reparse_tag: tag.reparse_tag,
                shared: moved.shared,
                before: moved.before,
            };
            emptied &= self.place_entry(&into, &child);
        }
        if !emptied {
            return false;
        }
        drop(view);
        let reopen = || source.reopen(Access::delete(moved.attributes));
        match remove(self.moving.cancel, &self.disposition, reopen) {
            Ok(()) => {
                self.moving.progress.add_items(1);
                true
            }
            Err(error) => {
                self.fail(left(), error);
                false
            }
        }
    }
}
