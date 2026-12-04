//! The kernel's table of pool tags, as the raw bytes that
//! `SystemPoolTagInformation` returns. `gozler_core::pool` reads them.

use crate::error::WinError;

/// `SYSTEM_INFORMATION_CLASS::SystemPoolTagInformation`.
const SYSTEM_POOL_TAG_INFORMATION: i32 = 22;

/// `STATUS_INFO_LENGTH_MISMATCH`: the buffer is too small, and `returned`
/// says how large the table is now.
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// The buffer the first call tries, in bytes; the table is a few hundred
/// kilobytes on a PC.
const FIRST_BYTES: usize = 256 << 10;

/// Room the buffer keeps beyond the size the kernel reported, because a tag
/// can appear between two calls.
const SLACK_BYTES: usize = 64 << 10;

/// The most bytes the buffer grows to; the kernel's table is never near it.
const MOST_BYTES: usize = 16 << 20;

// The rows' layout, which `gozler_core::pool` reads, is the 64-bit one.
const _: () = assert!(size_of::<usize>() == 8);

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: i32,
        information: *mut u64,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

/// The table of pool tags, its bytes as the kernel wrote them. It needs an
/// elevated token.
///
/// # Errors
///
/// The call failed, or the table is larger than the buffer's cap.
pub fn pool_tags() -> Result<Vec<u8>, WinError> {
    let mut bytes = FIRST_BYTES;
    loop {
        // Eight-byte units, so that the kernel's rows are aligned as it
        // expects, which a `Vec<u8>` does not promise.
        let mut buffer = vec![0u64; bytes / size_of::<u64>()];
        let mut returned = 0u32;
        // SAFETY: `buffer` holds `bytes` bytes, which the call writes at most
        // and reports the length of the table in `returned`; both outlive
        // the call.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_POOL_TAG_INFORMATION,
                buffer.as_mut_ptr(),
                u32::try_from(bytes).expect("MOST_BYTES fits in a u32"),
                &mut returned,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            let wanted = (returned as usize).saturating_add(SLACK_BYTES);
            bytes = wanted.max(bytes * 2);
            if bytes > MOST_BYTES {
                return Err(WinError {
                    code: status as u32,
                    context: "NtQuerySystemInformation (pool tags) wants more than its cap",
                });
            }
            continue;
        }
        if status < 0 {
            return Err(WinError {
                code: status as u32,
                context: "NtQuerySystemInformation (pool tags)",
            });
        }
        let length = (returned as usize).min(bytes);
        // SAFETY: the buffer holds `bytes` initialised bytes, and `length`
        // is at most that.
        let table = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), length) };
        return Ok(table.to_vec());
    }
}
