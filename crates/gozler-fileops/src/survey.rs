//! Preparation obtains each entry's total from gozlerd's index and the bytes
//! it takes of the destination's drive. Prepare reads one folder, the
//! destination, and walks none (D5).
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

use gozler_winfs::{Access, Entry, Reparse, allocated_size, open_entry};

use crate::conflicts::{Clash, Policy, Rule, Run, Wanted, classify};
use crate::copy::Source;
use crate::facts::{Asking, compare, uses};
use crate::fit::{Need, signed};
use crate::listing::{LISTING_WORDS, is_folder, join, kind, list};
use crate::names::{Holder, Names};
use crate::operation::{Pause, Total};
use crate::receive::{Destination, Selected, verbatim};
use crate::totals::{Index, totals};
use crate::tree::same_entry;
use crate::win32::FILE_ATTRIBUTE_SPARSE_FILE;

/// How long the comparison of merging folders may count, in milliseconds.
/// gozlerd's totals, which the same prepare waits for, may take a search's
/// whole time.
const COMPARE_MS: u32 = 500;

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
    /// gozlerd does not compare it. A sparse file that stays sparse needs its
    /// allocated size, because one copied where it cannot stay sparse takes
    /// its full size.
    pub(crate) need: Need,
}

/// How prepare counts.
pub(crate) struct Surveying<'a> {
    pub(crate) rule: Rule,
    pub(crate) sparse_stays: bool,
    pub(crate) index: &'a dyn Index,
    pub(crate) cancel: &'a Arc<AtomicBool>,
    pub(crate) pause: Option<&'a Pause>,
}

/// Counts each of `sources`, in their order, against the names of
/// `destination`, or against none when it goes into a folder below it. Each
/// source says whether its bytes are copied, as for a copy or a move across
/// volumes; a move by rename moves only its entries.
pub(crate) fn survey(
    sources: &[(&Source, bool)],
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
        .filter(|(_, copies)| *copies)
        .map(|(source, _)| &source.selected)
        .collect();
    let mut copied_totals = totals(&copied, surveying.index, surveying.cancel).into_iter();
    let mut surveyed: Vec<Surveyed> = Vec::with_capacity(sources.len());
    let mut merging = Vec::new();
    for &(source, copies) in sources {
        if let Some(pause) = surveying.pause {
            pause.wait(surveying.cancel);
        }
        if surveying.cancel.load(Ordering::Relaxed) {
            break;
        }
        let selected = &source.selected;
        let is_file = copies && !selected.folder();
        let total = if copies {
            (copied_totals.next()).expect("one answer for each copied entry")
        } else {
            Some(Total { items: 1, bytes: 0 })
        };
        // Its bytes are not known without the names of its folder, and to list
        // the folders of 5,000 files takes minutes on a share.
        if !source.below.names.is_empty() {
            let need = Need {
                bytes: None,
                file: is_file.then_some(selected.stat.size),
            };
            surveyed.push(Surveyed { total, need });
            continue;
        }
        // What it needs when it is written under its name or a new one.
        let sparse = surveying.sparse_stays
            && is_file
            && selected.tag.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0;
        let written = || {
            let bytes = if sparse {
                Some(allocated_size(&selected.verbatim).unwrap_or(selected.stat.size))
            } else {
                total.map(|total| total.bytes)
            };
            bytes.map(signed)
        };
        let name = &source.name[..];
        let wanted = Wanted {
            kind: kind(selected.tag.attributes, selected.tag.reparse_tag),
            size: selected.stat.size,
            last_write: selected.stat.last_write,
            own_folder: source.own_folder,
            copied: copies,
            shared: source.shared,
            before: source.before,
        };
        let clash = classify(&names, name, wanted, surveying.rule);
        let bytes = match clash {
            Clash::Done { name } => {
                names.insert(&name, Holder::Ours);
                Some(0)
            }
            Clash::Skipped(_) => {
                names.insert(name, Holder::Ours);
                Some(0)
            }
            Clash::Mismatch => Some(0),
            // Its bytes at the destination already take their space.
            Clash::Unfinished { name, size } => {
                names.insert(&name, Holder::Ours);
                Some(signed(selected.stat.size.saturating_sub(size)))
            }
            Clash::Merge => {
                // The comparison would count what arrived of it once more.
                let arrived = source.before.is_some_and(|before| before.arrived);
                if copies && !arrived {
                    merging.push(surveyed.len());
                }
                (!copies).then_some(0)
            }
            // The name becomes the operation's, as the run takes it, so a
            // second selected entry of this name counts as one with the same
            // name.
            Clash::Free => {
                names.insert(name, Holder::Ours);
                written()
            }
            Clash::Conflict => {
                let replaced = replaced_size(&names, name, surveying.rule);
                names.insert(name, Holder::Ours);
                if surveying.rule.choice == Some(Policy::Skip) {
                    Some(0)
                } else {
                    written().map(|bytes| bytes.saturating_sub(signed(replaced)))
                }
            }
            Clash::SameName => {
                if surveying.rule.choice == Some(Policy::Skip) {
                    Some(0)
                } else {
                    written()
                }
            }
            Clash::OwnFolder => written(),
        };
        // One that is not written meets no limit for a file.
        let file = (is_file && bytes != Some(0)).then_some(selected.stat.size);
        surveyed.push(Surveyed {
            total,
            need: Need { bytes, file },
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
        };
        let compared = compare(&folders, Some(destination), &asking);
        for (at, compared) in merging.into_iter().zip(compared) {
            surveyed[at].need.bytes = compared.and_then(|compared| uses(&compared, policy).exact());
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
