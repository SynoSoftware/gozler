//! Full paths for one query.
//!
//! The index stores no paths, so a full path is the mount prefix plus the
//! names on the walk up to the root. Walking to the root for every candidate
//! would hold the index read lock for seconds on a large volume, so
//! [`DirPaths`] builds each folder's path once per query, from its parent's,
//! and an entry's path is its folder's path, a separator and its name. Its
//! cache is bounded, because the folders a local user creates decide how large
//! it would grow. A path term that one component decides needs no path:
//! [`ComponentBits`] passes which terms each folder matches down to its
//! children in the same way, and [`FolderFacts`] keeps what other path terms
//! learn from each folder's path.
//!
//! A query's results hold no full paths at all: each row names its folder in
//! a [`ResultNames`] table, which holds each folder once, as its parent and its
//! name. So the results grow with the names, not with the folder depth, and
//! the pipe sends each folder once in the same way.

use crate::index::VolumeIndex;
use crate::index::volume::MAX_PATH_HOPS;
use crate::types::{EntryIdx, Frn, NIL};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

/// Which spelling of each name a path is built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameForm {
    /// As stored: what gozler prints and what a case-sensitive query matches.
    Raw,
    /// Case-folded: what a case-insensitive query matches and the path sort
    /// compares.
    Folded,
}

impl NameForm {
    pub(super) fn name_of(self, index: &VolumeIndex, idx: EntryIdx) -> &[u8] {
        match self {
            NameForm::Raw => index.entry(idx).name(),
            NameForm::Folded => index.folded_name(idx),
        }
    }

    fn root_name_of(self, mount_prefix: &str) -> Vec<u8> {
        let root = root_name(mount_prefix);
        match self {
            NameForm::Raw => root.to_vec(),
            NameForm::Folded => crate::fold::fold_accents(root),
        }
    }
}

/// A cached folder: its path's place in [`DirPaths`]' arena, and how many
/// entries its walk to the root visits, itself and the root included.
#[derive(Clone, Copy, Debug)]
struct Folder {
    start: usize,
    end: usize,
    ancestry: Ancestry,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ancestry {
    depth: usize,
    /// The raw spelling's length, even when the cached path is folded;
    /// `None` unless the paths count it ([`DirPaths::count_lengths`]).
    pub(crate) utf16_len: Option<usize>,
    pub(crate) target: Option<(usize, usize)>,
}

/// Folder paths longer than this are rebuilt from their nearest cached
/// ancestor on each use instead of cached. Caching every folder of a deep
/// chain stores each ancestor's path again inside every descendant's, which
/// grows with the square of the depth: a 4096-folder chain whose full path is
/// near the 32,767-character limit would cache about 200 MB. Real folder
/// paths are far shorter, so they all stay cached.
const CACHED_PATH_MAX: usize = 1024;

/// Arena size past which [`DirPaths`] starts its cache over. A real volume's
/// folder paths fit (about 40 MB for every folder of a two-million-entry
/// system volume), but a local user can create enough folders to add up to
/// gigabytes, and the cache must not hold that under the index read lock.
/// The arena's allocation stops doubling here too, so it never holds up to
/// twice this.
const CACHE_LIMIT: usize = 64 << 20;

/// Builds the full paths of entries, caching each folder's path the first
/// time a query needs it.
///
/// An entry has a full path exactly when
/// [`crate::index::VolumeIndex::path_of`] gives one: not when its ancestry
/// ends in lost+found (an orphan whose parent has not arrived yet), and not
/// when its walk to the root visits more than [`MAX_PATH_HOPS`] entries
/// (corrupt parent links, or a cycle).
pub(crate) struct DirPaths {
    form: NameForm,
    /// Every cached folder path, back to back, after the root's.
    arena: Vec<u8>,
    /// The arena size past which the cache starts over: [`CACHE_LIMIT`].
    limit: usize,
    root: (EntryIdx, Folder),
    /// Cached folders, and `None` for folders known to have no path. A folder
    /// missing here is not built yet, or has a path too long to cache.
    memo: FxHashMap<EntryIdx, Option<Folder>>,
    /// The cached folder read last, which the next entry, often its
    /// sibling, reads again without a lookup in `memo`.
    last: Option<(EntryIdx, Folder)>,
    targets: FxHashMap<EntryIdx, usize>,
}

impl DirPaths {
    /// Paths of `index`'s entries under `mount_prefix` (`C:\`; empty for a
    /// path within the volume).
    pub(crate) fn new(index: &VolumeIndex, form: NameForm, mount_prefix: &str) -> Self {
        let arena = form.root_name_of(mount_prefix);
        let root = Folder {
            start: 0,
            end: arena.len(),
            ancestry: Ancestry {
                depth: 1,
                utf16_len: None,
                target: None,
            },
        };
        let mut memo = FxHashMap::default();
        memo.insert(index.root(), Some(root));
        Self {
            form,
            arena,
            limit: CACHE_LIMIT,
            root: (index.root(), root),
            memo,
            last: None,
            targets: FxHashMap::default(),
        }
    }

    /// Set before paths are read, so cached folders inherit their nearest
    /// target in the same walk that builds their path.
    pub(crate) fn set_targets(&mut self, targets: FxHashMap<EntryIdx, usize>) {
        self.targets = targets;
        if let Some(&number) = self.targets.get(&self.root.0) {
            self.root.1.ancestry.target = Some((number, self.root.1.end));
            self.memo.insert(self.root.0, Some(self.root.1));
        }
    }

    /// Set before paths are read, so every path counts its length in UTF-16
    /// units. Only a query that tests that length asks, because counting
    /// reads each entry's raw name again.
    pub(crate) fn count_lengths(&mut self, mount_prefix: &str) {
        self.root.1.ancestry.utf16_len = Some(crate::wtf8::utf16_len(root_name(mount_prefix)));
        self.memo.insert(self.root.0, Some(self.root.1));
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = (EntryIdx, usize)> + '_ {
        self.targets
            .iter()
            .map(|(&folder, &number)| (folder, number))
    }

    /// Whether entry `idx` is a link target.
    pub(crate) fn is_target(&self, idx: EntryIdx) -> bool {
        self.targets.contains_key(&idx)
    }

    /// Writes the full path of entry `idx` into `out` (cleared first).
    /// Returns `None`, leaving `out` empty, when the entry has no path.
    pub(crate) fn full_path_into(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        out: &mut Vec<u8>,
    ) -> Option<Ancestry> {
        match self.folder_path_into(index, index.entry(idx).parent(), out) {
            // The entry's own walk is one entry longer than its folder's.
            Some(mut folder) if folder.depth < MAX_PATH_HOPS => {
                folder.depth += 1;
                self.push_name(index, idx, out, &mut folder);
                if let Some(&number) = self.targets.get(&idx) {
                    folder.target = Some((number, out.len()));
                }
                Some(folder)
            }
            _ => {
                out.clear();
                None
            }
        }
    }

    /// Writes the full path of folder `dir` into `out` (cleared first) and
    /// returns its cached ancestry, or `None` when it has no path.
    pub(crate) fn folder_path_into(
        &mut self,
        index: &VolumeIndex,
        dir: EntryIdx,
        out: &mut Vec<u8>,
    ) -> Option<Ancestry> {
        out.clear();
        if self.arena.len() > self.limit {
            let (root_idx, root) = self.root;
            self.arena.truncate(root.end);
            self.memo.clear();
            self.memo.insert(root_idx, Some(root));
            self.last = None;
        }
        if let Some((last, folder)) = self.last
            && last == dir
        {
            out.extend_from_slice(&self.arena[folder.start..folder.end]);
            return Some(folder.ancestry);
        }
        // Climb to the nearest cached folder (at worst the root), then build
        // each folder on the way back down from its parent's path.
        let mut chain: SmallVec<[EntryIdx; 32]> = SmallVec::new();
        let mut cur = dir;
        let base = loop {
            if let Some(&known) = self.memo.get(&cur) {
                break known;
            }
            let parent = index.entry(cur).parent();
            if parent == NIL {
                break None; // lost+found
            }
            if chain.len() == MAX_PATH_HOPS {
                // Longer than any walk that has a path, or a cycle. Nothing
                // is cached: the depths on this chain are unknown.
                return None;
            }
            chain.push(cur);
            cur = parent;
        };
        let Some(base) = base else {
            for &folder in &chain {
                self.memo.insert(folder, None);
            }
            return None;
        };
        if chain.is_empty() {
            self.last = Some((dir, base));
        }
        out.extend_from_slice(&self.arena[base.start..base.end]);
        let mut ancestry = base.ancestry;
        for (i, &folder) in chain.iter().rev().enumerate() {
            ancestry.depth += 1;
            if ancestry.depth > MAX_PATH_HOPS {
                // This folder and every one below it walk too far.
                for &deeper in chain.iter().rev().skip(i) {
                    self.memo.insert(deeper, None);
                }
                out.clear();
                return None;
            }
            self.push_name(index, folder, out, &mut ancestry);
            if let Some(&number) = self.targets.get(&folder) {
                ancestry.target = Some((number, out.len()));
            }
            if out.len() <= CACHED_PATH_MAX {
                let start = self.arena.len();
                let needed = start + out.len();
                if needed > self.arena.capacity() {
                    // Double as a Vec would, but never past the limit: left
                    // alone, doubling ends anywhere up to twice it.
                    let target = (self.arena.capacity() * 2).min(self.limit).max(needed);
                    self.arena.reserve_exact(target - start);
                }
                self.arena.extend_from_slice(out);
                let end = self.arena.len();
                self.memo.insert(
                    folder,
                    Some(Folder {
                        start,
                        end,
                        ancestry,
                    }),
                );
            }
        }
        Some(ancestry)
    }

    /// Appends entry `idx`'s name to the path in `out`, after a separator
    /// unless the path is empty, and counts it in `ancestry`'s length when
    /// the paths count lengths. Inline, because every candidate of a path
    /// query appends its name, and the compiler otherwise makes it a call.
    #[inline(always)]
    fn push_name(
        &self,
        index: &VolumeIndex,
        idx: EntryIdx,
        out: &mut Vec<u8>,
        ancestry: &mut Ancestry,
    ) {
        let separator = !out.is_empty();
        if separator {
            out.push(b'\\');
        }
        out.extend_from_slice(self.form.name_of(index, idx));
        if let Some(length) = &mut ancestry.utf16_len {
            *length += usize::from(separator) + crate::wtf8::utf16_len(index.entry(idx).name());
        }
    }
}

/// Which of a query's component terms the full path of each entry matches,
/// as bits, found without building any path.
///
/// A component term's text holds no separator, so it lies inside one
/// component of a full path: the path matches the term exactly when the
/// root's name, the name of a folder above the entry or the entry's own
/// name does. So each folder's bits are its parent's and its own name's,
/// built once per query from its parent's as [`DirPaths`] builds paths, and
/// an entry's bits are its folder's and its name's. An entry has bits
/// exactly when it has a full path, by the walk of
/// [`DirPaths::folder_path_into`]. Each folder's bits take the same space
/// whatever its depth, so the cache needs no limit beyond the folders of the
/// index.
///
/// The bits of a component tell whether it is the path's first, where a
/// term that matches only at the start of the path is decided: the root's
/// name, or for a root mounted nowhere, which has none, the name below it.
pub(crate) struct ComponentBits {
    form: NameForm,
    /// The root has no name, so the names directly below it are the first
    /// components of their paths.
    unnamed_root: bool,
    /// Each folder's bits and its depth, counted as [`DirPaths`] counts it,
    /// and `None` for a folder known to have no path.
    memo: FxHashMap<EntryIdx, Option<(u64, usize)>>,
    /// The folder read last and what [`Self::folder_bits`] gave for it,
    /// which the next entry, often its sibling, reads again without a lookup
    /// in `memo`.
    last: Option<(EntryIdx, Option<(u64, usize)>)>,
}

impl ComponentBits {
    /// The bits of `index`'s entries under `mount_prefix` (`C:\`; empty for a
    /// path within the volume). `bits` gives the bits of one name in `form`,
    /// and of the root's name: the mount prefix without its last separator;
    /// its flag says whether the name is the first component of the path.
    pub(crate) fn new(
        index: &VolumeIndex,
        form: NameForm,
        mount_prefix: &str,
        mut bits: impl FnMut(&[u8], bool) -> u64,
    ) -> Self {
        let root = form.root_name_of(mount_prefix);
        let unnamed_root = root.is_empty();
        let mut memo = FxHashMap::default();
        memo.insert(index.root(), Some((bits(&root, !unnamed_root), 1)));
        Self {
            form,
            unnamed_root,
            memo,
            last: None,
        }
    }

    /// Whether `idx`'s name is the first component of its path.
    fn is_first(&self, index: &VolumeIndex, idx: EntryIdx) -> bool {
        self.unnamed_root && index.entry(idx).parent() == index.root()
    }

    /// The bits of entry `idx`, or `None` when the entry has no path.
    pub(crate) fn entry_bits(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        mut bits: impl FnMut(&[u8], bool) -> u64,
    ) -> Option<u64> {
        let folder = self.parent_bits(index, idx, &mut bits)?;
        let first = self.is_first(index, idx);
        Some(folder | bits(self.form.name_of(index, idx), first))
    }

    /// The bits of the folder that holds entry `idx`, or `None` when the
    /// entry has no path.
    pub(crate) fn parent_bits(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        mut bits: impl FnMut(&[u8], bool) -> u64,
    ) -> Option<u64> {
        let dir = index.entry(idx).parent();
        let folder = match self.last {
            Some((last, folder)) if last == dir => folder,
            _ => {
                let folder = self.folder_bits(index, dir, &mut bits);
                self.last = Some((dir, folder));
                folder
            }
        };
        match folder {
            // The entry's own walk is one entry longer than its folder's.
            Some((folder, depth)) if depth < MAX_PATH_HOPS => Some(folder),
            _ => None,
        }
    }

    /// The bits of folder `dir` and its depth, or `None` when it has no
    /// path.
    fn folder_bits(
        &mut self,
        index: &VolumeIndex,
        dir: EntryIdx,
        bits: &mut impl FnMut(&[u8], bool) -> u64,
    ) -> Option<(u64, usize)> {
        let mut chain: SmallVec<[EntryIdx; 32]> = SmallVec::new();
        let mut cur = dir;
        let base = loop {
            if let Some(&known) = self.memo.get(&cur) {
                break known;
            }
            let parent = index.entry(cur).parent();
            if parent == NIL {
                break None; // lost+found
            }
            if chain.len() == MAX_PATH_HOPS {
                // Longer than any walk that has a path, or a cycle.
                return None;
            }
            chain.push(cur);
            cur = parent;
        };
        let Some((mut found, mut depth)) = base else {
            for &folder in &chain {
                self.memo.insert(folder, None);
            }
            return None;
        };
        for (i, &folder) in chain.iter().rev().enumerate() {
            depth += 1;
            if depth > MAX_PATH_HOPS {
                for &deeper in chain.iter().rev().skip(i) {
                    self.memo.insert(deeper, None);
                }
                return None;
            }
            found |= bits(
                self.form.name_of(index, folder),
                self.is_first(index, folder),
            );
            self.memo.insert(folder, Some((found, depth)));
        }
        Some((found, depth))
    }
}

/// What a query's path tests learn from the full path of each folder, found
/// once per folder and query, so an entry's tests read its folder's facts
/// and its own name instead of its full path. An entry has facts exactly
/// when it has a full path, by the rule of [`DirPaths::full_path_into`].
pub(crate) struct FolderFacts<T> {
    /// Each folder's facts, and `None` for a folder whose entries have no
    /// path.
    memo: FxHashMap<EntryIdx, Option<T>>,
    /// The folder read last and its facts, which the next entry, often its
    /// sibling, reads again without a lookup in `memo`.
    last: Option<(EntryIdx, Option<T>)>,
    /// The full path of the folder whose facts are found.
    path: Vec<u8>,
}

impl<T: Copy> FolderFacts<T> {
    pub(crate) fn new() -> Self {
        Self {
            memo: FxHashMap::default(),
            last: None,
            path: Vec::new(),
        }
    }

    /// The facts of the folder that holds entry `idx`, or `None` when the
    /// entry has no path. The first time, `facts` finds them from the
    /// folder's full path, which `paths` builds, and its ancestry.
    #[inline]
    pub(crate) fn parent_facts(
        &mut self,
        index: &VolumeIndex,
        paths: &mut DirPaths,
        idx: EntryIdx,
        facts: impl FnOnce(&[u8], Ancestry) -> T,
    ) -> Option<T> {
        let dir = index.entry(idx).parent();
        if let Some((last, found)) = self.last
            && last == dir
        {
            return found;
        }
        let found = match self.memo.get(&dir) {
            Some(&found) => found,
            None => {
                let found = paths
                    .folder_path_into(index, dir, &mut self.path)
                    // The entry's own walk is one entry longer than its
                    // folder's.
                    .filter(|folder| folder.depth < MAX_PATH_HOPS)
                    .map(|folder| facts(&self.path, folder));
                self.memo.insert(dir, found);
                found
            }
        };
        self.last = Some((dir, found));
        found
    }
}

/// A folder in a [`ResultNames`] table: its place in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FolderId(u32);

impl FolderId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// A folder's name in a [`ResultNames`] table: where its bytes lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NameRef {
    start: usize,
    end: usize,
}

/// The folders of a set of results, so that no result holds its full path:
/// each folder the results are in, held once with every folder above it as
/// its parent and its name. The names share one buffer, so a folder costs no
/// allocation of its own.
///
/// A volume's root has no parent, and its name is the mount prefix without
/// the last separator. A folder always comes after its parent, so every walk
/// up the table ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResultNames {
    folders: Vec<TableFolder>,
    bytes: Vec<u8>,
    /// The GUID path of each root's volume, for the roots of a table whose
    /// results carry their [`FileIdentity`](crate::proto::FileIdentity), in
    /// the order of the roots.
    volumes: Vec<(FolderId, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TableFolder {
    parent: Option<FolderId>,
    name: NameRef,
}

impl ResultNames {
    /// How many folders the table holds.
    pub fn folder_count(&self) -> usize {
        self.folders.len()
    }

    /// The folder at `position`, when the table holds one there.
    pub(crate) fn folder_at(&self, position: u32) -> Option<FolderId> {
        ((position as usize) < self.folders.len()).then_some(FolderId(position))
    }

    /// The folder that holds `folder`; `None` for a volume's root.
    pub fn parent(&self, folder: FolderId) -> Option<FolderId> {
        self.folders[folder.index()].parent
    }

    /// The folder's own name (WTF-8); for a volume's root, its mount prefix
    /// without the last separator.
    pub fn folder_name(&self, folder: FolderId) -> &[u8] {
        let name = self.folders[folder.index()].name;
        &self.bytes[name.start..name.end]
    }

    /// The GUID path of the volume that holds `folder`, when the table names
    /// the volume of its root.
    pub fn volume(&self, folder: FolderId) -> Option<&str> {
        let mut root = folder;
        while let Some(parent) = self.parent(root) {
            root = parent;
        }
        let at = self
            .volumes
            .binary_search_by_key(&root, |&(id, _)| id)
            .ok()?;
        Some(&self.volumes[at].1)
    }

    /// Writes the full path of `folder` into `out` (cleared first).
    pub fn folder_path_into(&self, folder: FolderId, out: &mut Vec<u8>) {
        out.clear();
        let mut chain: SmallVec<[FolderId; 32]> = SmallVec::new();
        let mut cur = Some(folder);
        while let Some(f) = cur {
            chain.push(f);
            cur = self.parent(f);
        }
        for &f in chain.iter().rev() {
            join_name(out, self.folder_name(f));
        }
    }

    /// Writes the full path of the entry `name` in `folder` into `out`
    /// (cleared first).
    pub fn full_path_into(&self, folder: FolderId, name: &[u8], out: &mut Vec<u8>) {
        self.folder_path_into(folder, out);
        join_name(out, name);
    }

    /// Adds a folder in `parent`, which must already be in the table.
    pub(crate) fn push_folder(&mut self, parent: Option<FolderId>, name: &[u8]) -> FolderId {
        assert!(
            parent.is_none_or(|p| p.index() < self.folders.len()),
            "a folder's parent comes before it"
        );
        let start = self.bytes.len();
        self.bytes.extend_from_slice(name);
        let name = NameRef {
            start,
            end: self.bytes.len(),
        };
        self.folders.push(TableFolder { parent, name });
        FolderId(
            u32::try_from(self.folders.len() - 1)
                .expect("fewer folders than entries, and an EntryIdx is a u32"),
        )
    }

    /// Adds the root of the volume whose GUID path is `volume`.
    pub(crate) fn push_root(&mut self, name: &[u8], volume: &str) -> FolderId {
        let root = self.push_folder(None, name);
        self.volumes.push((root, volume.to_owned()));
        root
    }
}

/// The name of the root folder of the volume mounted at `mount_prefix`: the
/// prefix without its last separator, as `C:` for `C:\`.
pub(crate) fn root_name(mount_prefix: &str) -> &[u8] {
    mount_prefix.trim_end_matches(['\\', '/']).as_bytes()
}

/// Appends `name` to the path in `out`, after a separator unless the path is
/// still empty: the root of a volume mounted nowhere has an empty name.
fn join_name(out: &mut Vec<u8>, name: &[u8]) {
    if !out.is_empty() {
        out.push(b'\\');
    }
    out.extend_from_slice(name);
}

/// Copies the folders that a query's rows are in out of the index, into a
/// [`ResultNames`] table, each once. It decides which entries have a full path
/// by the rule that [`DirPaths`] applies, so a row it keeps is a row that
/// has one.
///
/// A copy can outlive one hold of the index's lock, as the page builder's
/// copy does across a reply's pages. So it keys each copied folder by its
/// slot and checks the slot's file ID on every use: a folder whose slot holds
/// another folder now is copied again, and never gives a row the other
/// folder's path. A folder that moved keeps the path it was copied with.
pub(crate) struct FolderCopy {
    /// Each copied folder's file ID, with its place in the table and its
    /// depth, counted as [`DirPaths`] counts it.
    copied: FxHashMap<EntryIdx, (Frn, FolderId, usize)>,
    /// The folders found to have no path under this hold of the lock.
    missing: FxHashSet<EntryIdx>,
}

impl FolderCopy {
    /// A copy of the folders of `index`, the volume mounted at `mount_prefix`
    /// (`C:\`; empty for a path within the volume), into `names`, which it
    /// adds the volume's root to. The root names `volume`, the volume's GUID
    /// path, when given: a reply's pages send it, and a table only ranked by
    /// a sort needs none.
    pub(crate) fn new(
        index: &VolumeIndex,
        mount_prefix: &str,
        volume: Option<&str>,
        names: &mut ResultNames,
    ) -> Self {
        let root = match volume {
            Some(volume) => names.push_root(root_name(mount_prefix), volume),
            None => names.push_folder(None, root_name(mount_prefix)),
        };
        let mut copied = FxHashMap::default();
        let root_frn = index.entry(index.root()).frn();
        copied.insert(index.root(), (root_frn, root, 1));
        Self {
            copied,
            missing: FxHashSet::default(),
        }
    }

    /// Forgets which folders have no path, for a copy used again under a new
    /// hold of the lock: a folder under lost+found gets its path when the
    /// journal names its parent, as a rebuild's replay does.
    pub(crate) fn forget_missing_paths(&mut self) {
        self.missing.clear();
    }

    /// The folder of entry `idx`, copied into `names` with every folder above
    /// it, or `None` when the entry has no full path. `names` is the table
    /// the copy was made with.
    pub(crate) fn entry_folder(
        &mut self,
        index: &VolumeIndex,
        idx: EntryIdx,
        names: &mut ResultNames,
    ) -> Option<FolderId> {
        match self.folder(index, index.entry(idx).parent(), names) {
            // The entry's own walk is one entry longer than its folder's.
            Some((folder, depth)) if depth < MAX_PATH_HOPS => Some(folder),
            _ => None,
        }
    }

    /// Copies folder `dir` and returns it with its depth, or `None` when it
    /// has no path. The walk is [`DirPaths::folder_path_into`]'s.
    fn folder(
        &mut self,
        index: &VolumeIndex,
        dir: EntryIdx,
        names: &mut ResultNames,
    ) -> Option<(FolderId, usize)> {
        let mut chain: SmallVec<[EntryIdx; 32]> = SmallVec::new();
        let mut cur = dir;
        let base = loop {
            if let Some(&(frn, folder, depth)) = self.copied.get(&cur)
                && frn == index.entry(cur).frn()
            {
                break Some((folder, depth));
            }
            if self.missing.contains(&cur) {
                break None;
            }
            let parent = index.entry(cur).parent();
            if parent == NIL {
                break None; // lost+found
            }
            if chain.len() == MAX_PATH_HOPS {
                // Longer than any walk that has a path, or a cycle. Nothing
                // is copied: the depths on this chain are unknown.
                return None;
            }
            chain.push(cur);
            cur = parent;
        };
        let Some((mut folder, mut depth)) = base else {
            self.missing.extend(&chain);
            return None;
        };
        for (i, &dir) in chain.iter().rev().enumerate() {
            depth += 1;
            if depth > MAX_PATH_HOPS {
                // This folder and every one below it walk too far.
                self.missing.extend(&chain[..chain.len() - i]);
                return None;
            }
            folder = names.push_folder(Some(folder), index.entry(dir).name());
            self.copied
                .insert(dir, (index.entry(dir).frn(), folder, depth));
        }
        Some((folder, depth))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{NTFS_ROOT_FRN, PathStatus};
    use crate::types::Frn;
    use crate::usn::record::{FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_FILE_CREATE};

    /// One chain of folders, deeper than [`MAX_PATH_HOPS`], with a file at
    /// every level.
    fn deep_index() -> (VolumeIndex, Vec<EntryIdx>) {
        let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
        let mut parent = NTFS_ROOT_FRN;
        let mut entries = Vec::new();
        let rec = |frn: u64, parent: Frn, name: String, dir: bool| ParsedUsnRecord {
            frn: Frn::ntfs(frn, 1),
            parent_frn: parent,
            reason: USN_REASON_FILE_CREATE,
            attributes: if dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 },
            name: name.into_bytes(),
            time: 0,
        };
        for level in 0..(MAX_PATH_HOPS as u64 + 4) {
            let dir = rec(100 + 2 * level, parent, format!("folder{level:06}"), true);
            let file = rec(101 + 2 * level, dir.frn, format!("file{level:08}"), false);
            index.insert_enum(&dir);
            index.insert_enum(&file);
            parent = dir.frn;
            entries.push(index.head_of(dir.frn).unwrap());
            entries.push(index.head_of(file.frn).unwrap());
        }
        (index, entries)
    }

    /// An entry has a full path exactly when `path_of` gives one, both as a
    /// query builds it, finds its component bits and as its results' copied
    /// folders spell it, whatever
    /// order the query visits entries in, and a deep chain does not fill the
    /// cache.
    #[test]
    fn full_paths_match_path_of_in_any_order() {
        let (index, entries) = deep_index();
        // The top of the chain and its last levels, around the depth limit.
        let entries: Vec<EntryIdx> = entries[..8]
            .iter()
            .chain(&entries[entries.len() - 24..])
            .copied()
            .collect();
        let expected = |idx| {
            let mut path = b"C:".to_vec(); // path_of adds the separator
            (index.path_of(idx, &mut path) == PathStatus::Ok).then_some(path)
        };
        let mut out = Vec::new();
        let mut built_dirs = Vec::new();
        for order in [entries.clone(), entries.iter().rev().copied().collect()] {
            let mut dirs = DirPaths::new(&index, NameForm::Raw, r"C:\");
            let mut names = ResultNames::default();
            let mut copy = FolderCopy::new(&index, r"C:\", None, &mut names);
            let mut bits = ComponentBits::new(&index, NameForm::Raw, r"C:\", |_, _| 0);
            for idx in order {
                assert_eq!(
                    bits.entry_bits(&index, idx, |_, _| 0).is_some(),
                    expected(idx).is_some(),
                    "bits of entry {idx}"
                );
                let built = dirs
                    .full_path_into(&index, idx, &mut out)
                    .is_some()
                    .then(|| out.clone());
                assert_eq!(built, expected(idx), "entry {idx}");
                let copied = copy.entry_folder(&index, idx, &mut names).map(|folder| {
                    names.full_path_into(folder, index.entry(idx).name(), &mut out);
                    out.clone()
                });
                assert_eq!(copied, expected(idx), "copied entry {idx}");
            }
            built_dirs.push(dirs);
        }
        // Caching every folder of the chain would hold about 100 MB.
        for dirs in built_dirs {
            assert!(
                dirs.arena.len() < 1 << 20,
                "{} bytes cached",
                dirs.arena.len()
            );
        }
    }

    /// The arena's allocation, not only its length, stays within its limit:
    /// the paths of 11 nested folders add up to under 1000 bytes, but
    /// doubling from the root's few bytes passes 1000.
    #[test]
    fn the_arena_allocates_no_more_than_its_limit() {
        let (index, entries) = deep_index();
        let mut dirs = DirPaths::new(&index, NameForm::Raw, r"C:\");
        dirs.limit = 1000;
        let mut out = Vec::new();
        for &dir in entries.iter().step_by(2).take(11) {
            assert!(dirs.folder_path_into(&index, dir, &mut out).is_some());
            assert!(
                dirs.arena.capacity() <= dirs.limit,
                "capacity {}",
                dirs.arena.capacity()
            );
        }
    }
}
