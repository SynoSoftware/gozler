//! The volumes and shares a transfer reads and writes, and what happens to it
//! when one of them does not answer or goes away.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::operation::{Access, Device, Hold};
use crate::volumes::Disk;

/// A volume or share that a transfer needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Location {
    /// Its root folder, with the `\\?\` prefix and a trailing backslash.
    pub(crate) root: Vec<u16>,
    pub(crate) disks: Vec<Disk>,
    /// As the person knows it, such as `E:` or `\\nas\media`.
    pub(crate) name: PathBuf,
    /// What the transfer does there.
    pub(crate) access: Access,
}

impl Location {
    /// `path` is one of the paths there, as the window gave it, and `volume`
    /// the volume part of its identity.
    #[cfg(windows)]
    pub(crate) fn new(path: &[u16], volume: &[u16], disks: Vec<Disk>, access: Access) -> Location {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use std::path::{Component, Path};

        let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        let name = match volume.strip_prefix(&unc[..]) {
            // Its share, also when `path` reaches it through a drive letter
            // or a junction, because the share is what does not answer.
            Some(share) => {
                let mut name: Vec<u16> = r"\\".encode_utf16().collect();
                name.extend_from_slice(share);
                PathBuf::from(OsString::from_wide(&name))
            }
            None => {
                let path = PathBuf::from(OsString::from_wide(path));
                match path.components().next() {
                    Some(Component::Prefix(prefix)) => Path::new(prefix.as_os_str()).to_path_buf(),
                    _ => PathBuf::from(OsString::from_wide(volume)),
                }
            }
        };
        let mut root = volume.to_vec();
        root.push(u16::from(b'\\'));
        Location {
            root,
            disks,
            name,
            access,
        }
    }

    /// Of a selected entry whose drive or share does not answer, so nothing is
    /// known of it but the path.
    #[cfg(windows)]
    pub(crate) fn unread(path: &std::path::Path) -> Location {
        use std::os::windows::ffi::OsStrExt;

        let path: Vec<u16> = path.as_os_str().encode_wide().collect();
        let mut volume = crate::receive::volume_root(&crate::receive::verbatim(&path));
        // [`Location::new`] adds the backslash.
        volume.pop();
        Location::new(&path, &volume, Vec::new(), Access::Read)
    }

    /// Its disks as the window reads them, each blocking nothing yet.
    pub(crate) fn devices(&self, hold: Hold) -> impl Iterator<Item = Device> {
        self.disks.iter().map(move |disk| Device {
            disk: disk.clone(),
            name: self.name.clone(),
            access: self.access,
            hold,
            blocks: false,
        })
    }

    /// Whether its root opens. This waits as long as Windows does.
    #[cfg(windows)]
    pub(crate) fn opens(&self) -> bool {
        gozler_winfs::open_entry(
            &self.root,
            gozler_winfs::Access::Inspect,
            gozler_winfs::Reparse::Follow,
        )
        .is_ok()
    }
}

/// The locations of a running transfer, and which of them went away.
#[derive(Debug, Default)]
pub(crate) struct Reach {
    locations: Vec<Location>,
    /// Those that did not open after a call failed.
    lost: OnceLock<Vec<Location>>,
}

impl Reach {
    pub(crate) fn new(locations: Vec<Location>) -> Reach {
        Reach {
            locations,
            lost: OnceLock::new(),
        }
    }

    /// A location went away, so the transfer hands out no more work.
    pub(crate) fn is_lost(&self) -> bool {
        self.lost.get().is_some()
    }

    /// The locations that went away; empty while none did.
    pub(crate) fn into_lost(self) -> Vec<Location> {
        self.lost.into_inner().unwrap_or_default()
    }

    /// Whether a call failed with `error` because a location went away. The
    /// entry then did not fail: the transfer meets it again when the location
    /// is back. The roots decide, because Windows gives the same errors for
    /// one broken or deleted file, which must be listed and not retried.
    #[cfg(windows)]
    pub(crate) fn loses(&self, error: u32) -> bool {
        use crate::win32::{is_gone, is_unreachable};

        if self.is_lost() {
            return true;
        }
        if !(is_gone(error) || is_unreachable(error)) {
            return false;
        }
        let closed: Vec<Location> = (self.locations.iter())
            .filter(|location| !location.opens())
            .cloned()
            .collect();
        if closed.is_empty() {
            return false;
        }
        // Another worker can have found it first, which is as good.
        let _ = self.lost.set(closed);
        true
    }
}
