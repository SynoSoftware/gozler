//! gozlerd's allocator: mimalloc for small blocks, and whole pages from the
//! memory manager for every block of [`LARGE`] bytes or more.
//!
//! In mimalloc a large block keeps committed slack around it, and a medium
//! block that lives long, such as a tail's read buffer, keeps a whole
//! mimalloc segment committed after the short-lived blocks beside it are
//! freed; that slack counts in gozlerd's private bytes. A block from
//! `VirtualAlloc` commits only the pages it covers and returns all of them
//! when it is freed. Small blocks stay with mimalloc, whose thread caches
//! the query path needs (see the workspace Cargo.toml note). The indexes
//! take their memory from their own source ([`crate::run::INDEX_PAGES`]),
//! not from this allocator.
//!
//! Which side a block lives on follows from its layout alone ([`is_paged`]),
//! so `dealloc` and `realloc` find it from the layout the caller passes back,
//! with no bookkeeping. A block allocated and freed again and again at this
//! size pays a map, a zero-fill and an unmap each time, so a hot path reuses
//! its buffers instead, as the server's results pages do.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use gozler_winfs::{PAGE_BYTES, PAGES_ALIGN, decommit_tail, map_pages, unmap_pages};
use mimalloc::MiMalloc;

/// Blocks of this many bytes or more are whole pages of their own.
pub(crate) const LARGE: usize = 64 * 1024;

/// The global allocator: mimalloc or pages, by each block's size.
pub(crate) struct BySize;

/// The bytes the pages side holds committed now.
static PAGED: AtomicU64 = AtomicU64::new(0);

/// The bytes the blocks of [`LARGE`] bytes or more hold, which mimalloc's
/// statistics do not count.
pub(crate) fn paged_bytes() -> u64 {
    PAGED.load(Relaxed)
}

/// Whether a block of `size` bytes and `align` alignment is on the pages
/// side. Every call that takes a layout decides with this, so a block is
/// always freed by the side that allocated it.
#[inline]
fn is_paged(size: usize, align: usize) -> bool {
    size >= LARGE && align <= PAGES_ALIGN
}

/// The bytes a block of `size` bytes commits on the pages side.
#[inline]
fn committed(size: usize) -> u64 {
    size.next_multiple_of(PAGE_BYTES) as u64
}

/// Maps a block of `size` bytes and counts it. Null when Windows refuses.
fn map_counted(size: usize) -> *mut u8 {
    let ptr = map_pages(size);
    if !ptr.is_null() {
        PAGED.fetch_add(committed(size), Relaxed);
    }
    ptr
}

// SAFETY: every block comes from exactly one side, chosen by `is_paged` from
// its layout, and goes back to that side: mimalloc's blocks through mimalloc,
// the pages' through `unmap_pages`. `realloc` keeps that rule by moving a
// block whose new size changes its side.
unsafe impl GlobalAlloc for BySize {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_paged(layout.size(), layout.align()) {
            map_counted(layout.size())
        } else {
            // SAFETY: forwarded with the caller's layout.
            unsafe { MiMalloc.alloc(layout) }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if is_paged(layout.size(), layout.align()) {
            // New pages arrive zeroed.
            map_counted(layout.size())
        } else {
            // SAFETY: forwarded with the caller's layout.
            unsafe { MiMalloc.alloc_zeroed(layout) }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if is_paged(layout.size(), layout.align()) {
            // SAFETY: a block of this layout came from `map_pages`.
            unsafe { unmap_pages(ptr) };
            PAGED.fetch_sub(committed(layout.size()), Relaxed);
        } else {
            // SAFETY: a block of this layout came from mimalloc.
            unsafe { MiMalloc.dealloc(ptr, layout) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let align = layout.align();
        let was = is_paged(layout.size(), align);
        let will = is_paged(new_size, align);
        if !was && !will {
            // SAFETY: a mimalloc block that stays with mimalloc.
            return unsafe { MiMalloc.realloc(ptr, layout, new_size) };
        }
        if was && will && new_size <= layout.size() {
            // Shrinking pages: the tail goes back to Windows and the block
            // stays where it is; `dealloc` releases the whole reservation.
            // SAFETY: a live block from `map_pages` of `layout.size()` bytes,
            // of which the caller keeps the first `new_size`.
            unsafe { decommit_tail(ptr, new_size, layout.size()) };
            PAGED.fetch_sub(committed(layout.size()) - committed(new_size), Relaxed);
            return ptr;
        }
        // Growing pages, or crossing sides: move the block.
        // SAFETY: `realloc`'s contract makes `new_size` with `align` a valid
        // layout.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, align) };
        // SAFETY: `realloc`'s contract makes `new_size` nonzero.
        let new = unsafe { self.alloc(new_layout) };
        if !new.is_null() {
            // SAFETY: both blocks are live and distinct, and each holds at
            // least the bytes copied.
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(p: *mut u8, n: usize) {
        for i in (0..n).step_by(997) {
            // SAFETY: `i < n`, inside a live block of at least `n` bytes.
            unsafe { *p.add(i) = (i % 251) as u8 };
        }
    }

    fn check(p: *const u8, n: usize) {
        for i in (0..n).step_by(997) {
            // SAFETY: as in `fill`.
            assert_eq!(unsafe { *p.add(i) }, (i % 251) as u8, "byte {i}");
        }
    }

    /// A block keeps its bytes through every kind of move: growing and
    /// shrinking on each side, and crossing between the sides both ways. A
    /// block freed by the wrong side would corrupt the heap.
    #[test]
    fn realloc_keeps_the_bytes_on_every_path() {
        let a = BySize;
        let sizes = [
            1000,
            LARGE - 1,
            LARGE,
            3 * LARGE + 5,
            LARGE + 1,
            200,
            5 * LARGE,
            64,
        ];
        let mut layout = Layout::from_size_align(sizes[0], 8).unwrap();
        // SAFETY: a nonzero layout.
        let mut p = unsafe { a.alloc(layout) };
        fill(p, layout.size());
        for &next in &sizes[1..] {
            // SAFETY: `p` is live with `layout`; `next` is nonzero.
            p = unsafe { a.realloc(p, layout, next) };
            assert!(!p.is_null());
            check(p, layout.size().min(next));
            layout = Layout::from_size_align(next, 8).unwrap();
            fill(p, next);
        }
        // SAFETY: `p` is live with `layout`.
        unsafe { a.dealloc(p, layout) };
    }

    #[test]
    fn large_zeroed_blocks_are_zero_and_aligned() {
        let a = BySize;
        let layout = Layout::from_size_align(2 * LARGE + 3, 4096).unwrap();
        // SAFETY: a nonzero layout.
        let p = unsafe { a.alloc_zeroed(layout) };
        assert!(!p.is_null());
        assert_eq!(p as usize % 4096, 0);
        // SAFETY: `p` is a live block of `layout.size()` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(p, layout.size()) };
        assert!(bytes.iter().all(|&b| b == 0));
        // SAFETY: `p` is live with `layout`.
        unsafe { a.dealloc(p, layout) };
    }

    /// An alignment past what a reservation guarantees stays with mimalloc,
    /// on every call, so its free finds it there.
    #[test]
    fn over_aligned_large_blocks_stay_with_mimalloc() {
        assert!(!is_paged(4 * LARGE, 2 * PAGES_ALIGN));
        let a = BySize;
        let layout = Layout::from_size_align(4 * LARGE, 2 * PAGES_ALIGN).unwrap();
        // SAFETY: a nonzero layout.
        let p = unsafe { a.alloc(layout) };
        assert!(!p.is_null());
        assert_eq!(p as usize % layout.align(), 0);
        // SAFETY: `p` is live with `layout`.
        unsafe { a.dealloc(p, layout) };
    }
}
