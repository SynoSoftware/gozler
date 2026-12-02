//! Whole pages straight from the memory manager, for gozlerd's large blocks.
//!
//! A block from `VirtualAlloc` commits exactly the pages it covers and
//! returns every one of them on release, where a general-purpose allocator
//! keeps slack around each large block. The caller tracks sizes; these calls
//! only map and unmap.

use core::ffi::c_void;

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

/// The page size every commit and decommit is rounded up to.
pub const PAGE_BYTES: usize = 4096;

/// The alignment every block from [`map_pages`] has: Windows places each
/// reservation on its allocation granularity, 64 KiB.
pub const PAGES_ALIGN: usize = 64 * 1024;

/// Reserves and commits `bytes`, rounded up to whole pages, of zeroed
/// read-write memory. Null when the memory manager refuses.
pub fn map_pages(bytes: usize) -> *mut u8 {
    // SAFETY: a new reservation at an address the system chooses; no
    // existing memory is touched.
    unsafe {
        VirtualAlloc(
            core::ptr::null(),
            bytes,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
        .cast()
    }
}

/// Releases a whole block from [`map_pages`].
///
/// # Safety
/// `ptr` must be a pointer that [`map_pages`] returned and that is not
/// released yet, and nothing may use the block afterwards.
pub unsafe fn unmap_pages(ptr: *mut u8) {
    // SAFETY: the caller passes the base of a live reservation; size 0 with
    // MEM_RELEASE frees all of it.
    unsafe { VirtualFree(ptr.cast::<c_void>(), 0, MEM_RELEASE) };
}

/// Returns to the system the pages of a block from [`map_pages`] that lie
/// past its first `keep` bytes, and keeps the block's address range. Does
/// nothing when no whole page lies past `keep`.
///
/// # Safety
/// `ptr` must be a live block from [`map_pages`] of at least `len` bytes,
/// and nothing may use its bytes past `keep` afterwards.
pub unsafe fn decommit_tail(ptr: *mut u8, keep: usize, len: usize) {
    let from = keep.next_multiple_of(PAGE_BYTES);
    let to = len.next_multiple_of(PAGE_BYTES);
    if from >= to {
        return;
    }
    // SAFETY: [from, to) lies inside the caller's live block, on page
    // boundaries.
    unsafe { VirtualFree(ptr.add(from).cast::<c_void>(), to - from, MEM_DECOMMIT) };
}
