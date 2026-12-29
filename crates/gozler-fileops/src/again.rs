//! Files that an ended operation lists, run again: which of them can, what
//! the retry asks the engine for, and what the list says when it ends.
//!
//! The list is the only record of what was not done, so a file leaves it only
//! when the run names it as ended, and whatever else ends a retry keeps it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

use crate::conflicts::{Before, Policy};
use crate::fit::NoFit;
use crate::names::fold;
use crate::operation::{
    Destination, Left, Listed, OperationId, Outcome, Place, Reason, Refusal, Request, Retried,
};
use crate::taken::{folded, units};
use crate::win32::{ERROR_ACCESS_DENIED, ERROR_FILE_TOO_LARGE, ERROR_PRIVILEGE_NOT_HELD};

const BACKSLASH: u16 = b'\\' as u16;

/// The button that runs listed files again.
///
/// Its names are a saved format, as [`Reason`]'s are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Retry {
    /// Retry: with the operation's own rule.
    Again,
    /// Replace: over the file that the rule kept.
    Replace,
    /// Keep both: beside it, under a number.
    KeepBoth,
}

impl Request {
    /// Whether [`crate::Queue::retry`] can run `entry`, which this operation
    /// lists, again as `how`. A file too large for the drive's file system
    /// never fits, an entry about an unfinished file or a saved file is none
    /// that the person selected, and the operation's own rule would only keep
    /// again what it kept.
    pub fn can_retry(&self, entry: &Listed, how: Retry) -> bool {
        match self {
            Request::Copy {
                sources,
                destination,
                ..
            }
            | Request::Move {
                sources,
                destination,
                ..
            } => {
                // An operation without entries lists itself, by its
                // destination.
                let is_typed = matches!(destination, Destination::Typed(_)) && !sources.is_empty();
                if entry.to.is_none() && !is_typed {
                    return false;
                }
            }
            // It runs again as a copy, which deletes nothing. An extra has no
            // place, and the source stands for a synchronization that was
            // refused, which needs a new comparison.
            Request::Synchronize { source, .. } => {
                if entry.to.is_none() || entry.path == *source {
                    return false;
                }
            }
            Request::Delete { .. } => {
                return how == Retry::Again
                    && entry.stayed.is_some()
                    && matches!(entry.reason, Reason::Failed(_) | Reason::Refused(_));
            }
            // The window builds Undo from what the batch itself renamed.
            Request::Rename { .. } | Request::NewFolder { .. } => return false,
        }
        match entry.reason {
            Reason::CleanupFailed(_)
            | Reason::RecoveryFailed(_)
            | Reason::SynchronizationChanged
            | Reason::ExtrasKept
            | Reason::LinkUnsupported
            | Reason::LeftOut(NoFit::FileTooLarge)
            | Reason::Failed(ERROR_FILE_TOO_LARGE) => false,
            Reason::Skipped(_) | Reason::SourceKept => how != Retry::Again,
            Reason::Failed(_)
            | Reason::NoSpace
            | Reason::LeftOut(NoFit::NoSpace)
            | Reason::Refused(_)
            | Reason::SourceChanged => how == Retry::Again,
        }
    }

    /// Whether Windows denied `entry`, so that
    /// [`crate::Queue::retry_as_administrator`] can help it. Not for a path on
    /// a server, which decides by its own rules, and where a process with
    /// administrator rights can be signed in as somebody else.
    pub fn needs_administrator(&self, entry: &Listed) -> bool {
        let denied = matches!(
            entry.reason,
            Reason::Failed(ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD)
                | Reason::Refused(Refusal::DestinationUnreadable(ERROR_ACCESS_DENIED))
        );
        let is_placed = match &entry.to {
            Some(to) => is_local(&to.folder),
            None => matches!(self, Request::Delete { .. }),
        };
        denied && is_placed && is_local(&entry.path) && self.can_retry(entry, Retry::Again)
    }
}

/// Whether `path` is a full path from a drive letter that names nothing above
/// itself and no alternate stream. The letter can still be a mapped one.
pub(crate) fn is_local(path: &Path) -> bool {
    let mut parts = path.components();
    let drive = matches!(
        parts.next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    drive
        && parts.next() == Some(Component::RootDir)
        && parts.all(|part| {
            matches!(part, Component::Normal(name)
                if !units(Path::new(name)).iter().any(|&unit| unit == u16::from(b':') || unit == 0))
        })
}

/// What a retry runs, beside its request.
#[derive(Debug, Clone)]
pub(crate) struct Rerun {
    /// The operation that lists the files.
    pub(crate) parent: OperationId,
    /// As that operation listed them.
    pub(crate) files: Arc<[Listed]>,
    pub(crate) how: Retry,
    /// Every entry that the person selected for that operation, by which the
    /// retry knows the ones that it must not replace, and up to which folder
    /// it deletes what it emptied.
    pub(crate) selected: Vec<PathBuf>,
    /// A second process runs it, with administrator rights.
    pub(crate) as_administrator: bool,
}

/// Entries by the names that lead to them from a selected entry, so a walk
/// reaches each through its folders and through no link.
#[derive(Debug, Default)]
pub(crate) struct Branch {
    /// The index of the listed entry that is here.
    pub(crate) file: Option<usize>,
    pub(crate) below: BTreeMap<Vec<u16>, Branch>,
}

impl Branch {
    /// Gives `take` the index of each listed entry here and below.
    pub(crate) fn each(&self, take: &mut dyn FnMut(usize)) {
        if let Some(file) = self.file {
            take(file);
        }
        for branch in self.below.values() {
            branch.each(take);
        }
    }

    /// One of them; `None` when it leads to none.
    pub(crate) fn any(&self) -> Option<usize> {
        self.file
            .or_else(|| self.below.values().find_map(Branch::any))
    }
}

impl Rerun {
    /// `files` of the operation `parent`, which was for `request` and lists
    /// `listed`.
    pub(crate) fn new(
        parent: OperationId,
        (files, how): (Vec<Listed>, Retry),
        request: &Request,
        listed: &[Listed],
    ) -> Rerun {
        let mut selected = match request {
            Request::Copy { sources, .. }
            | Request::Move { sources, .. }
            | Request::Delete { sources } => sources.clone(),
            Request::Synchronize { .. } | Request::Rename { .. } | Request::NewFolder { .. } => {
                Vec::new()
            }
        };
        // An operation that was loaded names these only in its list.
        let left_out = (listed.iter()).filter(|entry| matches!(entry.reason, Reason::LeftOut(_)));
        selected.extend(left_out.map(|entry| entry.path.clone()));
        Rerun {
            parent,
            files: files.into(),
            how,
            selected,
            as_administrator: false,
        }
    }

    /// `paths` below the selected entries that hold them, each selected one
    /// with its path. One comes with the index of the file that is there, or
    /// without for a folder that only leads to files. A folder outside the
    /// selection is left out, because nobody chose it.
    pub(crate) fn branches<'a>(
        &self,
        paths: impl Iterator<Item = (&'a Path, Option<usize>)>,
    ) -> Vec<(Vec<u16>, Branch)> {
        let selected: HashMap<Vec<u16>, &Path> = (self.selected.iter())
            .map(|path| (key(path), path.as_path()))
            .collect();
        let mut roots: BTreeMap<Vec<u16>, (Vec<u16>, Branch)> = BTreeMap::new();
        for (path, file) in paths {
            let whole = key(path);
            // Of nested selected entries the outer one took the inner one.
            let top = above(&whole)
                .filter(|path| selected.contains_key(*path))
                .last();
            let (top, root) = match top {
                Some(top) => (top, selected[top]),
                None if file.is_some() => (&whole[..], path),
                None => continue,
            };
            let (_, branch) =
                (roots.entry(top.to_vec())).or_insert_with(|| (units(root), Branch::default()));
            // Folding keeps every unit in its place.
            let below = units(path);
            let names = (below[top.len().min(below.len())..])
                .split(|&unit| unit == BACKSLASH)
                .filter(|name| !name.is_empty());
            let end = names.fold(branch, |branch, name| {
                branch.below.entry(name.to_vec()).or_default()
            });
            end.file = end.file.or(file);
        }
        roots.into_values().collect()
    }

    /// Where the folder at `path`, which held files of this retry, was to go.
    pub(crate) fn place_of(&self, path: &Path) -> Option<Place> {
        self.files.iter().find_map(|file| {
            let below = file.path.strip_prefix(path).ok()?.components().count();
            let folder = (file.to.as_ref()?.folder.ancestors()).nth(below.checked_sub(1)?)?;
            Some(Place::new(
                &folder.parent()?.into(),
                path,
                folder.file_name()?,
            ))
        })
    }

    /// The same files with the places that prepare decided for them.
    pub(crate) fn placed(&self, places: Vec<Left>) -> Rerun {
        let files = (self.files.iter().zip(places))
            .map(|(file, place)| Listed {
                to: place.to,
                ..file.clone()
            })
            .collect();
        Rerun {
            files,
            ..self.clone()
        }
    }

    /// What the runs so far may have left of the file `index`.
    pub(crate) fn before(&self, index: usize) -> Before {
        before(&self.files[index])
    }

    pub(crate) fn selection(&self) -> Selection {
        let mut names: HashMap<_, Vec<_>> = HashMap::new();
        for path in &self.selected {
            if let Some(name) = path.file_name() {
                let name = fold(&units(Path::new(name)));
                names.entry(name).or_default().push(key(path));
            }
        }
        Selection { names }
    }

    /// Takes what the run did into the list `ended`, and gives the rows of
    /// the run what earlier runs may have left of their files.
    pub(crate) fn merge(&self, ended: &Outcome, ran: &mut Ran) -> (Outcome, Retried) {
        let handed: HashMap<Vec<u16>, (&Listed, Before)> = (self.files.iter())
            .map(|file| (key(&file.path), (file, before(file).cut(ran.cut))))
            .collect();
        let mut rows = HashSet::new();
        // The files of which the run still lists something.
        let mut unfinished = HashSet::new();
        for row in &mut ran.outcome.listed {
            let path = key(&row.path);
            let mut given = above(&path).filter(|path| handed.contains_key(*path));
            // Of a file that the rule kept, the run saw that it is another's.
            let kept = matches!(row.reason, Reason::Skipped(_) | Reason::SourceKept);
            if let Some(file) = given.next() {
                if let Some(to) = row.to.as_mut().filter(|_| !kept) {
                    to.before = handed[file].1;
                }
                unfinished.insert(file.to_vec());
            }
            unfinished.extend(given.map(<[u16]>::to_vec));
            rows.insert(path);
        }
        let reached = Paths::of(ran.reached.iter().map(PathBuf::as_path));
        // The rows whose names differ only in capitals from another row's.
        // They are two files on a volume that tells capitals apart.
        let mut spelled: HashMap<Vec<u16>, &Path> = HashMap::new();
        let mut twins = HashSet::new();
        for entry in &ended.listed {
            let path = key(&entry.path);
            let other = spelled.insert(path.clone(), &entry.path);
            if other.is_some_and(|other| other != entry.path) {
                twins.insert(path);
            }
        }
        let stays = |entry: &&Listed| match entry.reason {
            // The list is saved again now.
            Reason::RecoveryFailed(_) => false,
            // The path is not the source's.
            Reason::CleanupFailed(_) => !rows.contains(&key(&entry.path)),
            _ => {
                let path = key(&entry.path);
                if twins.contains(&path) {
                    // Only its own path, or a folder above it, takes it along.
                    let is_own = |other: &Path| other == entry.path;
                    !ran.outcome.listed.iter().any(|row| is_own(&row.path))
                        && !ran.reached.iter().any(|reached| is_own(reached))
                        && !above(&path)
                            .skip(1)
                            .any(|folder| reached.0.contains(folder))
                } else {
                    !rows.contains(&path) && !reached.covers(&path)
                }
            }
        };
        let mut listed: Vec<Listed> = (ended.listed.iter())
            .filter(stays)
            .map(|entry| {
                let mut entry = entry.clone();
                let own = handed.get(&key(&entry.path));
                if let Some((file, before)) = own.filter(|(file, _)| file.path == entry.path) {
                    entry.to = file.to.clone();
                    if let Some(to) = entry.to.as_mut().filter(|_| ran.cut.is_some()) {
                        to.before = *before;
                    }
                }
                entry
            })
            .collect();
        listed.extend(ran.outcome.listed.iter().cloned());

        let clean: Vec<_> = (handed.keys())
            .filter(|path| !unfinished.contains(*path))
            .collect();
        let done = clean.iter().filter(|path| reached.covers(path)).count();
        let untried = clean.len() - done;
        let failed = (ran.outcome.listed.iter())
            .filter(|entry| entry.reason.is_failure())
            .count();
        let completed = ended.completed + ran.outcome.completed;
        let failed_items = listed.iter().filter(|entry| entry.reason.is_item()).count();
        let outcome = Outcome {
            renamed: ended.renamed.clone(),
            ..Outcome::new(
                ended.end.after(&ran.outcome.end, &listed),
                completed + failed_items as u64,
                ended.bytes + ran.outcome.bytes,
                listed,
                ended.shortfalls,
            )
        };
        let retried = Retried {
            done: done as u64,
            failed: failed as u64,
            untried: untried as u64,
        };
        (outcome, retried)
    }

    /// The request of the operation, which was for `request`, after this
    /// retry of it ran as `ran`: with the destination that the retry decided,
    /// and with the files that the dialog had left out. `None` when it stays.
    pub(crate) fn amend(&self, request: &Request, ran: &Request) -> Option<Request> {
        let decided = ran.destination()?;
        let left_out: HashSet<&Path> = (self.files.iter())
            .filter(|file| matches!(file.reason, Reason::LeftOut(_)))
            .map(|file| file.path.as_path())
            .collect();
        if request.destination() == Some(decided) && left_out.is_empty() {
            return None;
        }
        let mut amended = request.clone();
        let (Request::Copy {
            sources,
            destination: asked,
            left_out: unticked,
            ..
        }
        | Request::Move {
            sources,
            destination: asked,
            left_out: unticked,
            ..
        }) = &mut amended
        else {
            return None;
        };
        *asked = decided.clone();
        unticked.retain(|entry| !left_out.contains(entry.path.as_path()));
        let known: HashSet<PathBuf> = sources.iter().cloned().collect();
        let added = left_out.into_iter().filter(|path| !known.contains(*path));
        sources.extend(added.map(Path::to_path_buf));
        Some(amended)
    }
}

/// What a run of a retry did.
pub(crate) struct Ran {
    pub(crate) outcome: Outcome,
    /// The files that ended, whatever became of them: what failed in them is
    /// listed.
    pub(crate) reached: Vec<PathBuf>,
    /// [`Before::unfinished`], of this retry.
    pub(crate) cut: Option<(i64, i64)>,
}

impl Before {
    fn cut(self, cut: Option<(i64, i64)>) -> Before {
        let unfinished = match (self.unfinished, cut) {
            (Some((from, to)), Some((start, end))) => Some((from.min(start), to.max(end))),
            (earlier, cut) => earlier.or(cut),
        };
        Before { unfinished, ..self }
    }
}

/// What the runs so far may have left of a listed file.
fn before(entry: &Listed) -> Before {
    let known = entry.to.as_ref().map(|to| to.before).unwrap_or_default();
    Before {
        arrived: known.arrived || entry.reason == Reason::NoSpace,
        kept: matches!(entry.reason, Reason::Skipped(_) | Reason::SourceKept),
        ..known
    }
}

/// The files of `listed` that a press of `how` hands over: those `chosen` that
/// `request` can run again and that no earlier retry of `held` has.
pub(crate) fn chosen(
    request: &Request,
    listed: &[Listed],
    (chosen, how): (&HashSet<Listed>, Retry),
    held: &[Arc<Rerun>],
) -> Vec<Listed> {
    let held = Held::of(held);
    (listed.iter())
        .filter(|entry| {
            chosen.contains(entry) && request.can_retry(entry, how) && !held.holds(&entry.path)
        })
        .cloned()
        .collect()
}

/// The request of a retry as `how` of `files`, which the operation for
/// `original` lists. `None` for an operation that runs nothing again. The
/// files of a synchronization are copied by its rule, so nothing that is only
/// at the destination is deleted.
pub(crate) fn request(original: &Request, files: &[Listed], how: Retry) -> Option<Request> {
    let sources = files.iter().map(|file| file.path.clone()).collect();
    let rule = |policy: Policy| match how {
        Retry::Again => policy,
        Retry::Replace => Policy::Replace,
        Retry::KeepBoth => Policy::KeepBoth,
    };
    Some(match original {
        Request::Copy {
            destination,
            policy,
            ..
        } => Request::Copy {
            sources,
            destination: destination.clone(),
            policy: rule(*policy),
            left_out: Vec::new(),
        },
        Request::Move {
            destination,
            policy,
            ..
        } => Request::Move {
            sources,
            destination: destination.clone(),
            policy: rule(*policy),
            left_out: Vec::new(),
        },
        Request::Synchronize { destination, .. } => Request::Copy {
            sources,
            destination: Destination::Folder(destination.clone()),
            policy: rule(original.policy()?),
            left_out: Vec::new(),
        },
        Request::Delete { .. } => Request::Delete { sources },
        Request::Rename { .. } | Request::NewFolder { .. } => return None,
    })
}

/// The names that the selected entries of an operation have, each with the
/// paths of the entries.
pub(crate) struct Selection {
    names: HashMap<Vec<u16>, Vec<Vec<u16>>>,
}

impl Selection {
    /// Whether another selected entry can have written where `path` goes,
    /// which is `name` in the folder that `below` leads to from the
    /// destination: whether it has the first of these names.
    pub(crate) fn shares(&self, path: &Path, below: &[Vec<u16>], name: &[u16]) -> bool {
        let top = below.first().map_or(name, Vec::as_slice);
        // Below the destination a file keeps the folders that it had below
        // its selected entry.
        let own = path.ancestors().nth(below.len()).map(key);
        (self.names.get(&fold(top)))
            .is_some_and(|others| others.iter().any(|other| Some(other) != own.as_ref()))
    }
}

/// The files that the unfinished retries of an operation have.
pub(crate) struct Held(Paths);

impl Held {
    pub(crate) fn of(retries: &[Arc<Rerun>]) -> Held {
        let files = retries.iter().flat_map(|retry| retry.files.iter());
        Held(Paths::of(files.map(|file| file.path.as_path())))
    }

    /// Whether one of them has `path`, or a folder that it is in.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.0.holds(path)
    }
}

/// Paths, compared as Windows compares names.
pub(crate) struct Paths(HashSet<Vec<u16>>);

impl Paths {
    pub(crate) fn of<'a>(paths: impl Iterator<Item = &'a Path>) -> Paths {
        Paths(paths.map(key).collect())
    }

    /// Whether `path` is one of them or lies below one.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        !self.0.is_empty() && self.covers(&key(path))
    }

    /// The folder that holds the outermost of them which `path` is or lies
    /// below; the folder that holds `path` when it is below none.
    pub(crate) fn holder<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let top = (path.ancestors())
            .filter(|above| self.0.contains(&key(above)))
            .last()
            .unwrap_or(path);
        top.parent()
    }

    /// [`Paths::holds`] for the [`key`] of a path.
    fn covers(&self, path: &[u16]) -> bool {
        above(path).any(|path| self.0.contains(path))
    }
}

fn key(path: &Path) -> Vec<u16> {
    folded(&units(path))
}

/// `path` and each folder above it, the lowest first.
fn above(path: &[u16]) -> impl Iterator<Item = &[u16]> {
    std::iter::successors(Some(path), |path| {
        let at = path.iter().rposition(|&unit| unit == BACKSLASH)?;
        Some(&path[..at])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delete::Stayed;
    use crate::operation::{End, Place, Refusal, Shortfalls, Skipped};

    fn row(path: &str, reason: Reason) -> Listed {
        Listed {
            path: PathBuf::from(path),
            reason,
            size: None,
            to: Some(Place {
                folder: Path::new(r"D:\out").into(),
                name: None,
                before: Before::default(),
            }),
            stayed: None,
        }
    }

    fn copy(sources: &[&str]) -> Request {
        Request::Copy {
            sources: sources.iter().map(PathBuf::from).collect(),
            destination: Destination::Folder(PathBuf::from(r"D:\out")),
            policy: Policy::default(),
            left_out: Vec::new(),
        }
    }

    fn outcome(end: End, listed: Vec<Listed>) -> Outcome {
        Outcome::new(end, 0, 0, listed, Shortfalls::default())
    }

    /// A retry of an unfinished file at the destination, or of Gozler's own
    /// saved file, would copy it as if the person had selected it. Replace on
    /// a file that failed could write over one that no rule kept, and Retry of
    /// all files would run each kept one again only to keep it.
    #[test]
    fn only_what_the_person_selected_runs_again() {
        let request = copy(&[r"C:\a.txt"]);
        let can = |reason, how| request.can_retry(&row(r"C:\a.txt", reason), how);
        for reason in [
            Reason::CleanupFailed(5),
            Reason::RecoveryFailed(5),
            Reason::Failed(ERROR_FILE_TOO_LARGE),
            Reason::LeftOut(NoFit::FileTooLarge),
            Reason::LinkUnsupported,
        ] {
            assert!(!can(reason, Retry::Again), "{reason:?}");
        }
        assert!(can(Reason::Failed(5), Retry::Again));
        assert!(!can(Reason::Failed(5), Retry::Replace));
        assert!(can(Reason::Skipped(Skipped::Newer), Retry::Replace));
        assert!(!can(Reason::Skipped(Skipped::Newer), Retry::Again));
        assert!(!can(Reason::SourceKept, Retry::Again));
        assert!(can(Reason::SourceKept, Retry::KeepBoth));
        let itself = Listed::new(
            PathBuf::from(r"D:\out"),
            Reason::Refused(Refusal::SourceUnavailable),
        );
        assert!(!copy(&[]).can_retry(&itself, Retry::Again));
    }

    /// A delete cannot be undone, so an entry runs again only when the retry
    /// can tell it from another one that has its name by now. Of a Mirror
    /// nothing is deleted again, because the person approved that for the
    /// folders as they were.
    #[test]
    fn a_retry_deletes_only_what_it_can_recognize() {
        let delete = Request::Delete {
            sources: vec![PathBuf::from(r"C:\tree")],
        };
        let unknown = Listed::new(PathBuf::from(r"C:\tree\a.txt"), Reason::Failed(32));
        assert!(!delete.can_retry(&unknown, Retry::Again));
        let known = Listed {
            stayed: Some(Stayed {
                volume: 1,
                file: 2,
                at: 3,
                emptied: false,
            }),
            ..unknown.clone()
        };
        assert!(delete.can_retry(&known, Retry::Again));
        let another = Listed {
            reason: Reason::SourceChanged,
            ..known
        };
        assert!(!delete.can_retry(&another, Retry::Again));

        let mirror = Request::Synchronize {
            source: PathBuf::from(r"C:\tree"),
            destination: PathBuf::from(r"D:\out"),
            mirror: true,
        };
        assert!(!mirror.can_retry(&unknown, Retry::Again), "an extra");
        let refused = Reason::Refused(Refusal::SynchronizationChanged);
        assert!(!mirror.can_retry(&row(r"C:\tree", refused), Retry::Again));
        let file = row(r"C:\tree\a.txt", Reason::Failed(32));
        assert!(mirror.can_retry(&file, Retry::Again));
        let again = request(&mirror, &[file], Retry::Again).expect("a copy");
        assert!(matches!(
            again,
            Request::Copy {
                policy: Policy::UpdateChanged,
                ..
            }
        ));
    }

    /// The folders that a retry empties are deleted up to the selected entry.
    /// One too many is a folder that nobody chose.
    #[test]
    fn no_branch_leads_above_a_selected_entry() {
        let sources = [r"C:\src\Tree", r"C:\src\tree\inner", r"C:\src\one.txt"];
        let retry = Rerun::new(
            OperationId(0),
            (Vec::new(), Retry::Again),
            &copy(&sources),
            &[],
        );
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let folder = |path| (Path::new(path), None);
        let branches = retry.branches(
            [
                folder(r"C:\src\tree\inner\deep"),
                folder(r"C:\src"),
                (Path::new(r"C:\src\one.txt"), Some(7)),
            ]
            .into_iter(),
        );
        let [(file, one), (tree, leads)] = &branches[..] else {
            panic!("not two selected entries: {branches:?}");
        };
        assert_eq!((file, one.file), (&wide(r"C:\src\one.txt"), Some(7)));
        assert_eq!(tree, &wide(r"C:\src\Tree"));
        let inner = &leads.below[&wide("inner")];
        assert_eq!(leads.below.len(), 1);
        assert!(inner.below[&wide("deep")].below.is_empty());
    }

    /// A file leaves the list only when the run names it as ended: of a run
    /// that stopped, every other file must still be there. A folder that
    /// ended takes the rows in it along, except what failed in it again.
    #[test]
    fn only_what_a_run_ended_leaves_the_list() {
        let held = Reason::Failed(32);
        let before = [
            row(r"C:\tree", held),
            row(r"C:\tree\old.txt", held),
            row(r"C:\untried.txt", held),
            row(r"C:\tree 2.txt", held),
        ];
        let request = copy(&[r"C:\tree", r"C:\untried.txt", r"C:\tree 2.txt"]);
        let files = vec![before[0].clone(), before[2].clone()];
        let retry = Rerun::new(OperationId(0), (files, Retry::Again), &request, &before);
        let ended = outcome(End::Complete, before.to_vec());

        let mut nothing = Ran {
            outcome: outcome(End::Cancelled, Vec::new()),
            reached: Vec::new(),
            cut: None,
        };
        let (kept, retried) = retry.merge(&ended, &mut nothing);
        assert_eq!(kept.listed, before);
        let untouched = Retried {
            done: 0,
            failed: 0,
            untried: 2,
        };
        assert_eq!(retried, untouched);

        let again = row(r"C:\Tree\new.txt", Reason::Failed(5));
        let mut partly = Ran {
            outcome: outcome(End::Cancelled, vec![again.clone()]),
            reached: vec![PathBuf::from(r"C:\tree")],
            cut: None,
        };
        let (kept, retried) = retry.merge(&ended, &mut partly);
        assert_eq!(kept.listed, [before[2].clone(), before[3].clone(), again]);
        let partly = Retried {
            done: 0,
            failed: 1,
            untried: 1,
        };
        assert_eq!(retried, partly);
    }

    /// `README.txt` and `Readme.txt` of one folder are two files on a volume
    /// that tells capitals apart. A retry that copies one must keep the row of
    /// the other, which it never tried.
    #[test]
    fn a_retry_keeps_the_row_of_a_name_that_differs_only_in_capitals() {
        let held = Reason::Failed(32);
        let before = [
            row(r"C:\in\README.txt", held),
            row(r"C:\in\Readme.txt", held),
        ];
        let request = copy(&[r"C:\in\README.txt"]);
        let files = vec![before[0].clone()];
        let retry = Rerun::new(OperationId(0), (files, Retry::Again), &request, &before);
        let ended = outcome(End::Complete, before.to_vec());
        let mut ran = Ran {
            outcome: outcome(End::Complete, Vec::new()),
            reached: vec![PathBuf::from(r"C:\in\README.txt")],
            cut: None,
        };
        let (kept, _) = retry.merge(&ended, &mut ran);
        assert_eq!(kept.listed, [before[1].clone()]);
    }
}
