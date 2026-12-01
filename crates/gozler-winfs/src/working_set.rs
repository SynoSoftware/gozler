//! Pin the resident working set so the memory manager does not page out the
//! in-RAM filename index. The SIMD substring scan and O(1) directory rename
//! both require the index in memory; without a floor, a low-memory burst can
//! trim it to disk and make the next search pay hard page faults.

use core::mem::{size_of, zeroed};

use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::error::{WinError, last_error};

// SetProcessWorkingSetSizeEx flags (winnt.h).
const QUOTA_LIMITS_HARDWS_MIN_ENABLE: u32 = 0x0000_0001;
const QUOTA_LIMITS_HARDWS_MAX_DISABLE: u32 = 0x0000_0008;

/// The process's memory counters at one instant: working set (what Task
/// Manager shows), commit charge (private bytes, the true footprint) and the
/// page faults since the process started, the ones Windows served from RAM
/// as well as the ones it read from the disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct SelfMemory {
    pub working_set: u64,
    pub private_bytes: u64,
    pub page_faults: u64,
}

/// Reads the current process's own memory counters. Cheap (one syscall);
/// used by `Status` so a client can see the daemon's real footprint next to
/// the index's accounted bytes.
pub fn self_memory() -> Result<SelfMemory, WinError> {
    // SAFETY: plain Win32 FFI: current-process pseudo-handle and a stack
    // struct sized by its own `cb` field.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = zeroed();
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) == 0 {
            return Err(last_error("GetProcessMemoryInfo"));
        }
        Ok(SelfMemory {
            working_set: counters.WorkingSetSize as u64,
            // PagefileUsage is the commit charge, which for a process without
            // shared writable sections equals its private bytes.
            private_bytes: counters.PagefileUsage as u64,
            page_faults: u64::from(counters.PageFaultCount),
        })
    }
}

/// Sets `minimum` bytes as the process's hard working-set minimum, so Windows
/// will not trim the index out of RAM under memory pressure. Pages already
/// out of RAM come back at their next use and then stay. The maximum is
/// explicitly DISABLED: the index grows (the journal tail adds entries, and a
/// rescan builds a second index alongside the live one before swapping), so a
/// hard ceiling would force the memory manager to page out the very pages this
/// call exists to keep resident.
///
/// Privilege-free, and safe to call again with another minimum. A failure is
/// non-fatal: the index still works, it just becomes trimmable again. Setting
/// a large hard minimum can be refused (`ERROR_INVALID_PARAMETER`) when it
/// exceeds what the system can spare.
pub fn pin_working_set(minimum: u64) -> Result<(), WinError> {
    let floor = usize::try_from(minimum).unwrap_or(usize::MAX);
    // `dwMaximumWorkingSetSize` must still be greater than the minimum for
    // the call to be accepted (equal is rejected with
    // ERROR_INVALID_PARAMETER), but MAX_DISABLE means it is never enforced:
    // it is an argument the API requires, not a ceiling on the index.
    let ceiling = floor.saturating_mul(2);
    let flags = QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE;
    // SAFETY: plain Win32 FFI with the current-process pseudo-handle.
    if unsafe { SetProcessWorkingSetSizeEx(GetCurrentProcess(), floor, ceiling, flags) } == 0 {
        return Err(last_error("SetProcessWorkingSetSizeEx"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::GetProcessWorkingSetSizeEx;

    /// The flags are the whole point of this module, and the call succeeds with
    /// either spelling, so nothing but the flags themselves can catch a
    /// regression here. MAX_ENABLE would cap the working set at twice the
    /// minimum and force Windows to page out the index this module exists to
    /// pin.
    #[test]
    fn maximum_is_disabled_so_the_index_is_never_capped() {
        const MAX_ENABLE: u32 = 0x0000_0004;
        assert_eq!(
            QUOTA_LIMITS_HARDWS_MAX_DISABLE & MAX_ENABLE,
            0,
            "a hard maximum must never be enabled: it would evict the index"
        );

        let working_set = self_memory().expect("own counters").working_set;
        pin_working_set(working_set).expect("pinning the working set must succeed");

        let mut min = 0usize;
        let mut max = 0usize;
        let mut flags = 0u32;
        // SAFETY: plain Win32 FFI with the current-process pseudo-handle and
        // three live stack out-params.
        let ok = unsafe {
            GetProcessWorkingSetSizeEx(GetCurrentProcess(), &mut min, &mut max, &mut flags)
        };
        assert_ne!(ok, 0, "GetProcessWorkingSetSizeEx failed");
        assert_ne!(
            flags & QUOTA_LIMITS_HARDWS_MIN_ENABLE,
            0,
            "the hard minimum must be in force, or the index is trimmable"
        );
        assert_eq!(
            flags & MAX_ENABLE,
            0,
            "the OS reports a hard maximum in force; it will page the index out"
        );
    }
}
