//! Shared identifier types used across the core.
//!
//! Small enums that cross module boundaries (query engine ↔ protocol ↔
//! es-compat argv ↔ CSV output) live here so no module depends on another
//! for a two-variant type.

use core::fmt;
use serde::{Deserialize, Serialize};

/// A file ID: the `FILE_ID_128` that names a file on its volume, read as a
/// little-endian `u128`.
///
/// On NTFS it is the 64-bit file reference number, zero-extended: a 48-bit
/// MFT record index plus a 16-bit sequence number. The sequence number
/// increments when an MFT slot is reused, so a map keyed on the full ID can
/// never confuse a dead file with its slot's next tenant. On ReFS all 128 bits
/// carry the ID, and [`Self::record_number`] and [`Self::sequence`] mean
/// nothing.
///
/// As text it is the ID as 32 hex digits, also on NTFS, so equal IDs are
/// equal text; serde reads no `u128` inside an internally tagged enum.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Frn(pub u128);

impl From<Frn> for String {
    fn from(frn: Frn) -> String {
        format!("{:032x}", frn.0)
    }
}

impl TryFrom<String> for Frn {
    type Error = std::num::ParseIntError;

    fn try_from(hex: String) -> Result<Self, Self::Error> {
        u128::from_str_radix(&hex, 16).map(Frn)
    }
}

impl Frn {
    /// The 48-bit MFT record number. Dense and reused by NTFS.
    #[inline]
    pub fn record_number(self) -> u64 {
        self.0 as u64 & 0x0000_FFFF_FFFF_FFFF
    }

    /// The 16-bit sequence number, bumped each time the MFT slot is reused.
    #[inline]
    pub fn sequence(self) -> u16 {
        (self.0 as u64 >> 48) as u16
    }

    /// The NTFS file ID of MFT record `record` at `sequence`.
    #[inline]
    pub const fn ntfs(record: u64, sequence: u16) -> Self {
        debug_assert!(
            record <= 0x0000_FFFF_FFFF_FFFF,
            "a record number has 48 bits"
        );
        Frn(((sequence as u128) << 48) | record as u128)
    }

    /// Whether the ID needs more than 64 bits, as a ReFS ID does.
    #[inline]
    pub fn is_wide(self) -> bool {
        self.0 > u128::from(u64::MAX)
    }
}

impl fmt::Debug for Frn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_wide() {
            write!(f, "Frn({:#x})", self.0)
        } else {
            write!(f, "Frn({}#{})", self.record_number(), self.sequence())
        }
    }
}

/// The most bytes an NTFS name can take in UTF-16: 255 code units. The
/// journal and layout parsers reject a longer name as a corrupt record, which
/// also keeps every stored name far below the index's 64 KiB name limit.
pub(crate) const MAX_NAME_UTF16_BYTES: usize = 510;

/// Dense index into the `EntryTable` columns.
pub type EntryIdx = u32;

/// Sentinel `EntryIdx`: "no entry".
pub const NIL: EntryIdx = u32::MAX;

/// Result sort key. `Path` is es's `-sort-path`: case-insensitive
/// `(parent_path, name)`, NOT a naive full-path compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortKey {
    Name,
    Path,
    Size,
    DateModified,
    /// The extension, case-insensitive; an entry without one, a folder
    /// included, sorts before every extension. From protocol 5.
    Extension,
    /// Unknown, also while Dates created is off, sorts last, as an unknown
    /// date modified does. From protocol 13.
    DateCreated,
    /// The writes of the last hour; unknown sorts last, as an unknown size
    /// does. An addition within protocol 22, so an older gozlerd refuses it.
    Writes,
    /// The bytes those writes put on the disk, as for [`SortKey::Writes`].
    Written,
    Files,
    Folders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDir {
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortSpec {
    pub key: SortKey,
    pub dir: SortDir,
}

impl SortSpec {
    /// es.exe's default direction per sort key: name, path and extension
    /// ascending, size and date descending.
    pub fn default_for(key: SortKey) -> Self {
        let dir = match key {
            SortKey::Name | SortKey::Path | SortKey::Extension => SortDir::Asc,
            SortKey::Size
            | SortKey::DateModified
            | SortKey::DateCreated
            | SortKey::Writes
            | SortKey::Written
            | SortKey::Files
            | SortKey::Folders => SortDir::Desc,
        };
        Self { key, dir }
    }
}

impl Default for SortSpec {
    /// es.exe with no `-sort` flag sorts by name ascending.
    fn default() -> Self {
        Self::default_for(SortKey::Name)
    }
}

/// An output column, which a column switch such as `-size` adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EsColumn {
    /// The entry's name, without its folder.
    Name,
    /// The full path of the folder that holds the entry.
    Path,
    /// The full path, which es calls Filename.
    FullPath,
    Extension,
    Size,
    DateModified,
    /// Known only on an index with Dates created on.
    DateCreated,
    Attributes,
    /// For a folder, how many files are below it.
    Files,
    /// For a folder, how many folders are below it.
    Folders,
    /// The writes of the last hour of a file's name or a folder's files.
    Writes,
    /// The bytes those writes put on the disk.
    Written,
}

/// Progress of a volume's private build, separate from its published index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IndexProgress {
    Scanning {
        entries: u64,
        /// Estimated MFT position, not a percentage of files or elapsed time.
        percent: Option<u8>,
    },
    Preparing {
        entries: u64,
    },
}

/// Lifecycle phase of one indexed volume, reported over IPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase")]
pub enum VolumePhase {
    Bootstrapping,
    Live,
    Rescanning,
    /// Fully indexed from the MFT, but the volume has no USN journal and cannot
    /// be given one (`FSCTL_CREATE_USN_JOURNAL` failed), so the index is a
    /// bootstrap snapshot that will never see a change. Rare in practice: even
    /// recovery partitions accept a journal.
    ///
    /// Distinct from [`VolumePhase::Offline`] because nothing is wrong and
    /// nothing will change. See [`VolumePhase::is_complete`].
    Snapshot,
    /// Indexed, but live updates have stopped when they should be working: the
    /// tail thread could not start, or journal reads keep failing. Transient or
    /// broken, and worth telling the user about.
    Offline,
    Failed {
        reason: String,
    },
}

impl VolumePhase {
    /// Whether a result set drawn from this volume is as complete as gozler can
    /// ever make it, i.e. it must NOT be flagged incomplete to the user.
    ///
    /// `Snapshot` counts, and that is the whole point of the variant. Such a
    /// volume has no journal and never will, so its index cannot improve and
    /// waiting cannot help. Flagging it would print "results may be incomplete"
    /// on every single query for the life of the machine, and a warning that is
    /// always on is a warning nobody reads: the one that matters, a volume
    /// genuinely mid-rescan, would scroll past unnoticed. The limitation is
    /// reported once, in `Status`, where it is actionable.
    ///
    /// The rule lives here, not at each call site, so the query path, `Status`,
    /// and `Hello.ready` cannot drift apart about what "complete" means.
    pub fn is_complete(&self) -> bool {
        matches!(self, VolumePhase::Live | VolumePhase::Snapshot)
    }
}

impl std::fmt::Display for VolumePhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VolumePhase::Bootstrapping => write!(f, "bootstrapping"),
            VolumePhase::Live => write!(f, "live"),
            VolumePhase::Rescanning => write!(f, "rescanning"),
            VolumePhase::Snapshot => write!(f, "snapshot (no journal; cannot track changes)"),
            VolumePhase::Offline => write!(f, "offline"),
            VolumePhase::Failed { reason } => write!(f, "failed ({reason})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frn_splits_record_and_sequence() {
        let frn = Frn(0x0005_0000_0000_002A);
        assert_eq!(frn.record_number(), 0x2A);
        assert_eq!(frn.sequence(), 5);
    }

    #[test]
    fn frn_slot_reuse_yields_distinct_values() {
        let dead = Frn::ntfs(42, 3);
        let next_tenant = Frn::ntfs(42, 4);
        assert_eq!(dead.record_number(), next_tenant.record_number());
        assert_ne!(dead, next_tenant);
    }
}
