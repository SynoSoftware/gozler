//! Paths compared by what they name on disk (D12), and the trie that tests
//! whether one path is inside another. Also the parts of a path as text, and
//! paths built from a folder and a name.

use std::collections::HashMap;
use std::path::Path;

pub(crate) const BACKSLASH: u16 = b'\\' as u16;

#[cfg(windows)]
pub(crate) fn units(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

#[cfg(not(windows))]
pub(crate) fn units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

/// The last name of `path`.
pub(crate) fn name_of(path: &[u16]) -> &[u16] {
    path.rsplit(|&unit| unit == BACKSLASH)
        .next()
        .unwrap_or(path)
}

/// The path of the folder that holds `path`, which is empty for a single
/// name.
pub(crate) fn folder_of(path: &[u16]) -> &[u16] {
    let name = name_of(path).len();
    &path[..path.len().saturating_sub(name + 1)]
}

pub(crate) fn join(folder: &[u16], name: &[u16]) -> Vec<u16> {
    let mut path = folder.to_vec();
    if path.last() != Some(&BACKSLASH) {
        path.push(BACKSLASH);
    }
    path.extend_from_slice(name);
    path
}

/// What a path names: its final path, which Windows gives once for every
/// spelling of one entry (`gozler_winfs::Entry::final_path`), so equal
/// identities are one entry. Compared exactly, because the final path
/// already carries the names as the disk stores them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Identity(Vec<u16>);

impl Identity {
    pub(crate) fn new(mut final_path: Vec<u16>) -> Self {
        // A volume root ends with a backslash; no other path does.
        if final_path.last() == Some(&BACKSLASH) {
            final_path.pop();
        }
        Identity(final_path)
    }

    pub(crate) fn components(&self) -> impl Iterator<Item = &[u16]> {
        self.0.split(|&unit| unit == BACKSLASH)
    }

    /// The folder that holds the entry; `None` for a volume root.
    pub(crate) fn parent(&self) -> Option<Identity> {
        let at = self.0.iter().rposition(|&unit| unit == BACKSLASH)?;
        let parent = Identity(self.0[..at].to_vec());
        (parent.0.len() >= self.volume().len()).then_some(parent)
    }

    /// The entry `name` in this folder.
    pub(crate) fn child(&self, name: &[u16]) -> Identity {
        let mut path = self.0.clone();
        path.push(BACKSLASH);
        path.extend_from_slice(name);
        Identity(path)
    }

    /// The entry's name, its last component.
    pub(crate) fn name(&self) -> &[u16] {
        self.components()
            .last()
            .expect("split gives at least one part")
    }

    /// The volume part: `\\?\Volume{...}`, `\\?\UNC\server\share` or
    /// `\\?\GLOBALROOT\Device\name`.
    pub(crate) fn volume(&self) -> &[u16] {
        let starts =
            |prefix: &str| (self.0.iter().copied().take(prefix.len())).eq(prefix.encode_utf16());
        let longer = starts(r"\\?\UNC\") || starts(r"\\?\GLOBALROOT\");
        let separators = if longer { 6 } else { 4 };
        let end = (self.0.iter().enumerate())
            .filter(|&(_, &unit)| unit == BACKSLASH)
            .nth(separators - 1)
            .map_or(self.0.len(), |(i, _)| i);
        &self.0[..end]
    }

    /// Whether it is on a volume that Windows names by a GUID, as each local
    /// drive and no share. gozlerd names its volumes so, and knows no other.
    pub(crate) fn is_local(&self) -> bool {
        const NAMED: &str = r"\\?\Volume{";
        (self.0.iter().copied().take(NAMED.len())).eq(NAMED.encode_utf16())
    }

    /// The path below `folder`, without a leading backslash. `None` for the
    /// folder itself and for an entry that is not below it.
    pub(crate) fn below(&self, folder: &Identity) -> Option<&[u16]> {
        (self.0.strip_prefix(folder.units())?).strip_prefix(&[BACKSLASH])
    }

    /// The path below the volume part, without a leading backslash; empty
    /// for a volume root.
    pub(crate) fn below_volume(&self) -> &[u16] {
        let rest = &self.0[self.volume().len()..];
        rest.strip_prefix(&[BACKSLASH]).unwrap_or(rest)
    }

    pub(crate) fn units(&self) -> &[u16] {
        &self.0
    }
}

/// A set of paths, by component, that answers whether a path equals or is
/// below one of them in one walk down the path.
#[derive(Debug, Default)]
pub(crate) struct PathTrie {
    children: HashMap<Vec<u16>, PathTrie>,
    /// A path of the set ends here.
    end: bool,
}

impl PathTrie {
    /// Adds `path`, unless it equals or is below a path of the set; `true`
    /// when it was added. Only a part that is new is copied, because 100,000
    /// files of one folder walk the same parts 100,000 times.
    pub(crate) fn insert(&mut self, path: &Identity) -> bool {
        let mut node = self;
        for part in path.components() {
            if node.end {
                return false;
            }
            if !node.children.contains_key(part) {
                node.children.insert(part.to_vec(), PathTrie::default());
            }
            node = node.children.get_mut(part).expect("the part is in the set");
        }
        !std::mem::replace(&mut node.end, true)
    }

    /// Whether `path` equals or is below a path of the set.
    pub(crate) fn covers(&self, path: &Identity) -> bool {
        let mut node = self;
        for part in path.components() {
            if node.end {
                return true;
            }
            match node.children.get(part) {
                Some(child) => node = child,
                None => return false,
            }
        }
        node.end
    }

    /// Whether a path of one set equals or is below a path of the other.
    pub(crate) fn meets(&self, other: &PathTrie) -> bool {
        if self.end || other.end {
            return true;
        }
        let (few, many) = if self.children.len() <= other.children.len() {
            (self, other)
        } else {
            (other, self)
        };
        (few.children.iter())
            .any(|(part, child)| (many.children.get(part)).is_some_and(|other| child.meets(other)))
    }
}

/// The selected entries to act on, as indices in selection order. An entry
/// below another selected folder is dropped, because it goes with that
/// folder, and so is a second spelling of one entry.
pub(crate) fn outermost(sources: &[Identity]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..sources.len()).collect();
    // An outer folder has fewer components than anything below it, so it is
    // in the trie before them.
    order.sort_by_cached_key(|&i| sources[i].components().count());
    let mut trie = PathTrie::default();
    let mut kept = vec![false; sources.len()];
    for i in order {
        kept[i] = trie.insert(&sources[i]);
    }
    (0..sources.len()).filter(|&i| kept[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(path: &str) -> Identity {
        Identity::new(path.encode_utf16().collect())
    }

    /// An entry inside a selected folder, and a second spelling of an
    /// entry, are acted on once; a name that only starts like a selected
    /// folder is not inside it.
    #[test]
    fn nested_and_repeated_entries_are_dropped() {
        let sources = [
            id(r"\\?\Volume{1}\proj\src\main.rs"),
            id(r"\\?\Volume{1}\proj"),
            id(r"\\?\Volume{1}\project"),
            id(r"\\?\Volume{1}\proj"),
            id(r"\\?\Volume{2}\proj\src"),
        ];
        assert_eq!(outermost(&sources), [1, 2, 4]);
        let mut trie = PathTrie::default();
        trie.insert(&sources[1]);
        assert!(trie.covers(&id(r"\\?\Volume{1}\proj\out")));
        assert!(trie.covers(&id(r"\\?\Volume{1}\proj")));
        assert!(!trie.covers(&id(r"\\?\Volume{1}")));
        assert!(!trie.covers(&id(r"\\?\Volume{1}\pro")));
    }

    /// Two drives without a volume GUID are two volumes. Taken as one, a move
    /// between them would be a rename, which fails, and not a copy.
    #[test]
    fn a_drive_without_a_guid_is_a_volume_of_its_own() {
        let file = id(r"\\?\GLOBALROOT\Device\Volume{1}\proj\main.rs");
        let volume: Vec<u16> = r"\\?\GLOBALROOT\Device\Volume{1}".encode_utf16().collect();
        assert_eq!(file.volume(), volume);
    }
}
