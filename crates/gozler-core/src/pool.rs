//! What the kernel's table of pool tags says about one tag, read from the raw
//! buffer that `gozler-winfs` returns for `SystemPoolTagInformation`: how
//! many bytes of nonpaged pool the tag's allocations hold now.
//!
//! The buffer is a `SYSTEM_POOLTAG_INFORMATION` as 64-bit Windows fills it,
//! little-endian: a `ULONG` count, padded to 8 bytes by the alignment of the
//! rows' 64-bit fields, then that many `SYSTEM_POOLTAG` rows. The layout is
//! undocumented by Microsoft and stable in practice; Windows' own tools and
//! the Windows Driver Kit's `poolmon` read the same rows.
//!
//! The kernel fills the buffer, so the count in it can be anything: it is
//! checked against the buffer's length, and a count that does not fit is
//! [`Malformed`].

use thiserror::Error;
use zerocopy::little_endian::{U32, U64};
use zerocopy::{FromBytes, Immutable, KnownLayout, Unaligned};

/// Where the rows start: the count, padded to the alignment of a row's
/// 64-bit fields.
const ROWS_AT: usize = 8;

/// The bytes of one `SYSTEM_POOLTAG`.
const ROW_BYTES: usize = 40;

/// The table does not fit its own count; the text says which part.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("malformed pool tag table: {0}")]
pub struct Malformed(&'static str);

/// One `SYSTEM_POOLTAG`: its tag, the counters this module skips, and the
/// bytes its nonpaged allocations hold now.
#[derive(FromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct RawRow {
    tag: [u8; 4],
    /// `PagedAllocs`, `PagedFrees`, the padding before `PagedUsed`,
    /// `PagedUsed`, `NonPagedAllocs` and `NonPagedFrees`. The two counts are
    /// 32-bit counters that wrap, so the bytes are what this module reads.
    #[allow(dead_code)]
    counters: [u8; 28],
    nonpaged_used: U64,
}

const _: () = assert!(size_of::<RawRow>() == ROW_BYTES);

/// The bytes of nonpaged pool that the allocations of `tag` hold now, from
/// `bytes`, what `SystemPoolTagInformation` returned. A tag that the table
/// does not list holds none, so it is 0.
///
/// # Errors
///
/// `bytes` is too short to hold the count, or the count says more rows than
/// `bytes` holds.
pub fn nonpaged_bytes(bytes: &[u8], tag: [u8; 4]) -> Result<u64, Malformed> {
    let (count, _) = U32::read_from_prefix(bytes)
        .map_err(|_| Malformed("the table is shorter than its count"))?;
    let rows = usize::try_from(count.get())
        .ok()
        .and_then(|count| count.checked_mul(ROW_BYTES))
        .and_then(|length| bytes.get(ROWS_AT..)?.get(..length))
        .ok_or(Malformed("the count is larger than the table"))?;
    let (whole_rows, _) = rows.as_chunks::<ROW_BYTES>();
    let held = whole_rows
        .iter()
        .map(|row| {
            RawRow::read_from_prefix(row)
                .expect("a chunk holds one whole row")
                .0
        })
        .find(|row| row.tag == tag)
        .map_or(0, |row| row.nonpaged_used.get());
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A table of `rows`, each `(tag, allocations, frees, bytes)` as its
    /// nonpaged counters, with the bytes that padding and the paged counters
    /// would hold set to 0xEE, so a parser that reads them as values shows.
    fn table(rows: &[([u8; 4], u32, u32, u64)]) -> Vec<u8> {
        let mut bytes = vec![0xEE; ROWS_AT];
        bytes[0..4].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        for &(tag, allocs, frees, used) in rows {
            let mut row = [0xEE; ROW_BYTES];
            row[0..4].copy_from_slice(&tag);
            row[24..28].copy_from_slice(&allocs.to_le_bytes());
            row[28..32].copy_from_slice(&frees.to_le_bytes());
            row[32..40].copy_from_slice(&used.to_le_bytes());
            bytes.extend_from_slice(&row);
        }
        bytes
    }

    /// Rows start 8 bytes in and the bytes are 32 bytes into a row; a parser
    /// that started rows at 4, or read the allocation count as bytes, would
    /// show another tag's figure or a count as gigabytes.
    #[test]
    fn a_tag_gives_the_nonpaged_bytes_of_its_row() {
        let rows = [
            (*b"Ntff", 5, 1, 111),
            (*b"NtFC", 23_717_195, 7, 8_335_000_000),
            (*b"smNp", 9, 2, 222),
        ];
        assert_eq!(nonpaged_bytes(&table(&rows), *b"NtFC"), Ok(8_335_000_000));
    }

    /// A tag with no row holds nothing, which is a true answer, not a
    /// failure: a healthy PC lists the tag too, but a small table may not.
    #[test]
    fn a_tag_the_table_does_not_list_holds_nothing() {
        let rows = [(*b"Ntff", 5, 1, 111)];
        assert_eq!(nonpaged_bytes(&table(&rows), *b"NtFC"), Ok(0));
        assert_eq!(nonpaged_bytes(&table(&[]), *b"NtFC"), Ok(0));
    }

    #[test]
    fn a_count_past_the_table_is_malformed() {
        let mut bytes = table(&[(*b"NtFC", 1, 0, 1)]);
        bytes[0..4].copy_from_slice(&2u32.to_le_bytes());
        assert!(nonpaged_bytes(&bytes, *b"NtFC").is_err());
        assert!(nonpaged_bytes(&[1, 0, 0], *b"NtFC").is_err());
    }

    proptest! {
        /// The kernel's buffer can hold anything; reading it returns a value
        /// or an error and never panics. A count of up to `u32::MAX` reaches
        /// the length check, which random bytes alone rarely pass.
        #[test]
        fn any_bytes_read_without_a_panic(
            mut bytes in proptest::collection::vec(any::<u8>(), 0..400),
            count in any::<u32>(),
        ) {
            let _ = nonpaged_bytes(&bytes, *b"NtFC");
            if bytes.len() >= 4 {
                bytes[0..4].copy_from_slice(&count.to_le_bytes());
                // A table shorter than its header holds no rows, not even
                // none.
                let rows_fit = (count as usize)
                    .checked_mul(ROW_BYTES)
                    .is_some_and(|length| {
                        bytes.len() >= ROWS_AT && length <= bytes.len() - ROWS_AT
                    });
                prop_assert_eq!(nonpaged_bytes(&bytes, *b"NtFC").is_ok(), rows_fit);
            }
        }
    }
}
