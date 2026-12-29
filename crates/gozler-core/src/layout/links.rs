//! Parser for every name of one file: the answer of `NtQueryInformationFile`
//! for `FileHardLinkInformation`, whose folder IDs are 64 bits wide, or for
//! `FileHardLinkFullIdInformation`, whose folder IDs are 128 bits wide.
//!
//! <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_links_information>
//!
//! Both start with the bytes the whole answer needs and the number of names
//! in it. `NextEntryOffset` is relative to the entry that holds it.

use super::parse::{LayoutWalkError, follow_offset, read_name, read_struct};
use crate::index::IdWidth;
use crate::index::settle::FileLink;
use crate::types::Frn;
use crate::wtf8;
use zerocopy::little_endian::{U32, U64, U128};
use zerocopy::{FromBytes, Immutable, KnownLayout, Unaligned};

/// The fixed part of `FILE_LINKS_INFORMATION`; the first entry follows.
#[derive(FromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct RawLinks {
    #[allow(dead_code)]
    bytes_needed: U32,
    entries_returned: U32,
}

/// `FILE_LINK_ENTRY_INFORMATION` fixed part (20 bytes); `FileName`
/// (UTF-16LE) follows, its length given in units and not in bytes.
#[derive(FromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct RawLink {
    next_entry_offset: U32,
    #[allow(dead_code)]
    padding: U32,
    parent_file_id: U64,
    file_name_length: U32,
}

/// `FILE_LINK_ENTRY_FULL_ID_INFORMATION` fixed part (24 bytes); `FileName`
/// follows as in [`RawLink`].
#[derive(FromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct RawFullIdLink {
    next_entry_offset: U32,
    parent_file_id: U128,
    file_name_length: U32,
}

/// Parses the names of one file, each with its folder. `ids` is the width of
/// the folder IDs in `buf`.
///
/// # Errors
///
/// A malformed entry, or fewer entries than the answer says it holds. The
/// index takes the names as all the file has, so a part of them must not pass.
pub fn walk_links_buffer(buf: &[u8], ids: IdWidth) -> Result<Vec<FileLink>, LayoutWalkError> {
    const LENGTH: &str = "FILE_LINK_ENTRY_INFORMATION.FileNameLength";
    const NAME: &str = "FILE_LINK_ENTRY_INFORMATION.FileName";
    let header: RawLinks = read_struct(buf, 0, "FILE_LINKS_INFORMATION")?;
    let mut links = Vec::new();
    let mut at = size_of::<RawLinks>();
    for left in (0..header.entries_returned.get()).rev() {
        let (fixed, next, folder, units) = match ids {
            IdWidth::Narrow => {
                let raw: RawLink = read_struct(buf, at, "FILE_LINK_ENTRY_INFORMATION")?;
                let folder = Frn(raw.parent_file_id.get().into());
                let units = raw.file_name_length.get();
                (size_of::<RawLink>(), raw.next_entry_offset, folder, units)
            }
            IdWidth::Wide => {
                let raw: RawFullIdLink =
                    read_struct(buf, at, "FILE_LINK_ENTRY_FULL_ID_INFORMATION")?;
                let folder = Frn(raw.parent_file_id.get());
                let units = raw.file_name_length.get();
                (
                    size_of::<RawFullIdLink>(),
                    raw.next_entry_offset,
                    folder,
                    units,
                )
            }
        };
        let name = read_name(buf, at, fixed, units.saturating_mul(2), (LENGTH, NAME))?;
        links.push(FileLink {
            folder,
            name: wtf8::from_utf16le(name),
        });
        if left > 0 {
            at = follow_offset(
                buf,
                at,
                next.get(),
                fixed + name.len(),
                "FILE_LINK_ENTRY_INFORMATION.NextEntryOffset",
            )?;
        }
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The names as Windows lays them out, each on an 8-byte boundary.
    fn build(ids: IdWidth, links: &[(u128, &str)]) -> Vec<u8> {
        let mut buf = vec![0; 4];
        buf.extend_from_slice(&(links.len() as u32).to_le_bytes());
        for (at, (folder, name)) in links.iter().enumerate() {
            let start = buf.len();
            buf.extend_from_slice(&[0; 4]);
            match ids {
                IdWidth::Narrow => {
                    buf.extend_from_slice(&[0; 4]);
                    buf.extend_from_slice(&(*folder as u64).to_le_bytes());
                }
                IdWidth::Wide => buf.extend_from_slice(&folder.to_le_bytes()),
            }
            let units: Vec<u16> = name.encode_utf16().collect();
            buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
            buf.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            if at + 1 < links.len() {
                buf.resize(start + (buf.len() - start).next_multiple_of(8), 0);
                let next = (buf.len() - start) as u32;
                buf[start..start + 4].copy_from_slice(&next.to_le_bytes());
            }
        }
        buf
    }

    /// The index makes a file's names exactly these, so a name with the
    /// wrong folder, or a set cut short that passes as whole, moves or
    /// deletes entries that are on the disk.
    #[test]
    fn every_name_comes_with_its_folder_and_a_set_cut_short_is_an_error() {
        let links = [(0xe5_0000_0015_eff9, "a.txt"), (5, "längerer name.txt")];
        for ids in [IdWidth::Narrow, IdWidth::Wide] {
            let whole = build(ids, &links);
            let found = walk_links_buffer(&whole, ids).expect("valid names");
            let found: Vec<(u128, &[u8])> = (found.iter())
                .map(|link| (link.folder.0, link.name.as_slice()))
                .collect();
            assert_eq!(found, links.map(|(folder, name)| (folder, name.as_bytes())));

            let mut third_missing = whole.clone();
            third_missing[4..8].copy_from_slice(&3u32.to_le_bytes());
            assert!(walk_links_buffer(&third_missing, ids).is_err());
            assert!(walk_links_buffer(&whole[..whole.len() - 1], ids).is_err());
        }
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(
            buf in prop::collection::vec(any::<u8>(), 0..256),
            wide: bool,
        ) {
            let ids = if wide { IdWidth::Wide } else { IdWidth::Narrow };
            let _ = walk_links_buffer(&buf, ids);
        }
    }
}
