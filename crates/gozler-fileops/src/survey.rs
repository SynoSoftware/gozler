//! Preparation obtains each entry's total from gozlerd's index and the bytes
//! it takes of the destination's drive. Prepare reads one folder, the
//! destination, and walks none (D5). It waits for gozlerd at most
//! [`PATIENCE`]; the run then counts beside its work ([`Counting`]).
//!
//! [`Counting`]: crate::totals::Counting
//!
//! Measure, which counts a folder outside the queue, is the one walk that
//! counts.
//!
//! The conflicts come from the same rules the run applies ([`classify`]),
//! and a file that Continue finds done needs no space: otherwise a 100 GB
//! copy that crashed at 90 GB on a drive with 120 GB free could not
//! continue.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gozler_winfs::{Access, Entry, Reparse, open_entry};

use crate::conflicts::{Clash, Policy, Rule, Run, Wanted, classify};
use crate::copy::{Source, TargetVolume};
use crate::facts::{Asking, compare, uses};
use crate::fit::{Amount, Arrival, Need, signed};
use crate::listing::{LISTING_WORDS, is_folder, join, kind, list};
use crate::names::{Holder, Names};
use crate::operation::{Pause, Total};
use crate::receive::{Destination, Selected, verbatim};
use crate::totals::{Index, PATIENCE, totals};
use crate::tree::same_entry;

/// How long the comparison of merging folders may count, in milliseconds: less
/// than [`PATIENCE`], so that the answer arrives within it.
const COMPARE_MS: u32 = 30;

/// The most merging folders that prepare compares, because it opens each for
/// its file ID, which takes about 0.2 ms.
const COMPARED_FOLDERS: usize = 256;

/// What prepare counts of one selected entry.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Surveyed {
    /// `None` when gozlerd cannot tell, and for an entry that a cancel left.
    pub(crate) total: Option<Total>,
    /// What it takes of the destination's drive. The bytes are not known
    /// without a total, and when a selected folder merges into one with which
    /// gozlerd does not compare it.
    pub(crate) need: Need,
}

/// How prepare counts.
pub(crate) struct Surveying<'a> {
    pub(crate) rule: Rule,
    /// [`Wanted::moving`].
    pub(crate) moving: bool,
    pub(crate) target: &'a TargetVolume,
    pub(crate) index: &'a dyn Index,
    pub(crate) cancel: &'a Arc<AtomicBool>,
    pub(crate) pause: Option<&'a Pause>,
}

/// Counts each of `sources`, in their order, against the names of
/// `destination`, or against none when it goes into a folder below it. A move
/// by rename moves only its entries.
pub(crate) fn survey(
    sources: &[(&Source, Arrival)],
    destination: &Destination,
    surveying: &Surveying<'_>,
) -> Result<Vec<Surveyed>, u32> {
    let mut names = destination.names(&mut vec![0u64; LISTING_WORDS], || {
        if let Some(pause) = surveying.pause {
            pause.wait(surveying.cancel);
        }
        surveying.cancel.load(Ordering::Relaxed)
    })?;
    let copied: Vec<&Selected> = (sources.iter())
        .filter(|(_, arrival)| *arrival != Arrival::Renamed)
        .map(|(source, _)| &source.selected)
        .collect();
    let until = Instant::now() + PATIENCE;
    let mut copied_totals = totals(&copied, surveying.index, surveying.cancel, until).into_iter();
    let mut surveyed: Vec<Surveyed> = Vec::with_capacity(sources.len());
    let mut merging = Vec::new();
    for &(source, arrival) in sources {
        if let Some(pause) = surveying.pause {
            pause.wait(surveying.cancel);
        }
        if surveying.cancel.load(Ordering::Relaxed) {
            break;
        }
        let selected = &source.selected;
        let copies = arrival != Arrival::Renamed;
        let file = selected.size();
        let total = if copies {
            (copied_totals.next()).expect("one answer for each copied entry")
        } else {
            Some(Total { items: 1, bytes: 0 })
        };
        // Its bytes are not known without the names of its folder, and to list
        // the folders of 5,000 files takes minutes on a share. Nor are those of
        // a folder without a name, which meets no name of the destination.
        if !source.below.names.is_empty() || source.is_unnamed() {
            let need = Need::new(arrival.uses(Amount::default(), 0), file);
            surveyed.push(Surveyed { total, need });
            continue;
        }
        let nothing = Amount::exactly(0);
        // What it needs when it is written under its name or a new one, in
        // place of `replaced` bytes.
        let written = |replaced: u64| {
            let bytes = if file.is_some() {
                Some(surveying.target.bytes_of(selected))
            } else {
                total.map(|total| total.bytes)
            };
            let bytes = bytes.map_or_else(Amount::default, |bytes| Amount::exactly(signed(bytes)));
            arrival.uses(bytes, signed(replaced))
        };
        let name = &source.name[..];
        let wanted = Wanted {
            kind: kind(selected.tag.attributes, selected.tag.reparse_tag),
            size: selected.stat.size,
            last_write: selected.stat.last_write,
            own_folder: source.own_folder,
            copied: copies,
            moving: surveying.moving,
            hour_apart: surveying.target.hour_apart,
            shared: source.shared,
            before: source.before,
        };
        let clash = classify(&names, name, wanted, surveying.rule);
        let bytes = match clash {
            Clash::Done { name } => {
                names.insert(&name, Holder::Ours);
                nothing
            }
            Clash::Skipped(_) => {
                names.insert(name, Holder::Ours);
                nothing
            }
            Clash::Mismatch => nothing,
            // Its bytes at the destination already take their space.
            Clash::Unfinished { name, size, .. } => {
                names.insert(&name, Holder::Ours);
                let left = selected.stat.size.saturating_sub(size);
                arrival.uses(Amount::exactly(signed(left)), 0)
            }
            Clash::Merge { .. } => {
                // The comparison would count what arrived of it once more.
                let arrived = source.before.is_some_and(|before| before.arrived);
                if copies && !arrived {
                    merging.push(surveyed.len());
                }
                arrival.uses(Amount::default(), 0)
            }
            // The name becomes the operation's, as the run takes it, so a
            // second selected entry of this name counts as one with the same
            // name.
            Clash::Free => {
                names.insert(name, Holder::Ours);
                written(0)
            }
            Clash::Conflict => {
                let replaced = replaced_size(&names, name, surveying.rule);
                names.insert(name, Holder::Ours);
                if surveying.rule.choice == Some(Policy::Skip) {
                    nothing
                } else {
                    written(replaced)
                }
            }
            Clash::SameName => {
                if surveying.rule.choice == Some(Policy::Skip) {
                    nothing
                } else {
                    written(0)
                }
            }
            Clash::OwnFolder => written(0),
        };
        surveyed.push(Surveyed {
            total,
            need: Need::new(bytes, file),
        });
    }
    // What a cancel left out is not used.
    surveyed.resize(sources.len(), Surveyed::default());
    // The comparison knows no file that an interrupted run wrote, so Continue
    // does not ask for it.
    if let (Run::First { .. }, Some(policy)) = (surveying.rule.run, surveying.rule.choice)
        && merging.len() <= COMPARED_FOLDERS
    {
        let folders: Vec<(&Selected, &[u16])> = (merging.iter())
            .map(|&at| (&sources[at].0.selected, &sources[at].0.name[..]))
            .collect();
        let asking = Asking {
            index: surveying.index,
            cancel: surveying.cancel,
            limit_ms: COMPARE_MS,
            until: Some(until),
        };
        let compared = compare(&folders, Some(destination), &asking);
        for (at, compared) in merging.into_iter().zip(compared) {
            if let Some(compared) = compared {
                surveyed[at].need.bytes = uses(&compared, policy, sources[at].1);
            }
        }
    }
    Ok(surveyed)
}

/// The bytes of the file `name` that `rule` replaces; none when it gets
/// another name.
fn replaced_size(names: &Names, name: &[u16], rule: Rule) -> u64 {
    match names.get(name) {
        Some(Holder::Found(found)) if rule.choice != Some(Policy::KeepBoth) => found.size,
        _ => 0,
    }
}

/// What Measure counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Measured {
    /// Files and folders below the folder.
    pub items: u64,
    pub bytes: u64,
}

/// Counts the items and bytes below the folder `path`, without following
/// links, as Space does on a folder in a volume that gozlerd does not
/// index. Stops early with what it counted when `cancel` is set. Fails
/// when the folder cannot be opened.
pub fn measure(path: &Path, cancel: &AtomicBool) -> Result<Measured, u32> {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let path = verbatim(&path);
    let mut walk = Walk {
        cancel,
        page: vec![0u64; LISTING_WORDS],
        measured: Measured::default(),
    };
    let entry = open_entry(&path, Access::Inspect, Reparse::Follow).map_err(|error| error.code)?;
    let tag = entry.attribute_tag().map_err(|error| error.code)?;
    walk.count_folder(&entry, &path, tag.reparse_tag);
    Ok(walk.measured)
}

struct Walk<'a> {
    cancel: &'a AtomicBool,
    page: Vec<u64>,
    measured: Measured,
}

impl Walk<'_> {
    /// Counts everything below a folder.
    fn count_folder(&mut self, entry: &Entry, verbatim: &[u16], reparse_tag: u32) {
        // A subfolder opens when it is taken from the stack, so only the
        // folders above it stay open, through their children's handles.
        let mut stack = self
            .children(entry, verbatim, reparse_tag)
            .unwrap_or_default();
        while let Some((child, verbatim)) = stack.pop() {
            if self.cancel.load(Ordering::Relaxed) {
                return;
            }
            self.measured.items += 1;
            let tag = child.listed.reparse_tag.unwrap_or(0);
            if !is_folder(child.listed.attributes, tag) {
                self.measured.bytes += child.listed.size;
                continue;
            }
            let children =
                (child.entry().ok()).and_then(|folder| self.children(&folder, &verbatim, tag));
            stack.extend(children.into_iter().flatten());
        }
    }

    /// The children of a folder, each with its path. A folder whose reparse
    /// tag is not a name surrogate, such as a OneDrive folder, is listed
    /// through its filter, as the run lists it. `None` when it cannot be
    /// listed.
    fn children(
        &mut self,
        folder: &Entry,
        verbatim: &[u16],
        reparse_tag: u32,
    ) -> Option<Vec<(Child, Vec<u16>)>> {
        let source = folder.reopen(Access::List).ok()?;
        let view = if reparse_tag == 0 {
            None
        } else {
            let view = open_entry(verbatim, Access::List, Reparse::Follow).ok()?;
            same_entry(&source, &view).ok()?;
            Some(view)
        };
        let parent = Arc::new(view.unwrap_or(source));
        let mut children = Vec::new();
        let cancel = self.cancel;
        let listed = list(
            &parent,
            &mut self.page,
            || cancel.load(Ordering::Relaxed),
            |child| {
                if let Ok(child) = child {
                    let path = join(verbatim, &child.name);
                    children.push((
                        Child {
                            listed: child,
                            parent: Arc::clone(&parent),
                        },
                        path,
                    ));
                }
            },
        );
        listed.ok()?;
        Some(children)
    }
}

/// A listed child, which opens relative to its folder's handle.
struct Child {
    listed: gozler_core::layout::FolderEntry,
    parent: Arc<Entry>,
}

impl Child {
    fn entry(&self) -> Result<Entry, gozler_winfs::WinError> {
        (self.parent).open_child(&self.listed.name, Access::Inspect, Reparse::Open)
    }
}
