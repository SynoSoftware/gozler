//! Memory that stays in RAM, for gozlerd's index: a search that reads the
//! index under its lock never waits for the pagefile, and no file name in
//! the index is written to the pagefile.
//!
//! [`LockedPages`] gives each block its own address range, reserved larger
//! than the block, so the block grows in place: its pages are committed and
//! locked with `VirtualLock` as it grows, and the range is released when it
//! is freed. A block that outgrows its range moves to a new one, and so does
//! a block that shrinks, as `Allocator`'s default `shrink` does.
//!
//! Windows lets a process lock about as much as its working-set minimum, so
//! the minimum follows the locked bytes plus a margin. When Windows refuses
//! a lock, the block works unlocked, [`LockedPages::held`] shows it, and
//! [`LockedPages::lock_rest`] tries again.

use core::alloc::Layout;
use core::ffi::c_void;
use core::ptr::NonNull;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use allocator_api2::alloc::{AllocError, Allocator};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualAlloc,
    VirtualFree, VirtualLock, VirtualQuery, VirtualUnlock,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::error::{WinError, last_error};
use crate::working_set::pin_working_set;

const PAGE: usize = 4096;

/// Windows places each reservation on its allocation granularity.
const GRANULARITY: usize = 64 * 1024;

/// The least address range a block reserves, so a small buffer that grows
/// moves seldom. Reserved addresses cost no memory.
const LEAST_RESERVED: usize = 16 << 20;

/// What the working-set minimum keeps above the locked bytes: Windows takes
/// a few pages of the minimum for itself, and the threads' stacks and the
/// recently used heap fit in the rest.
const MARGIN: u64 = 8 << 20;

/// The unlocked room the minimum also keeps while the program's image is not
/// locked, for the program's code and its libraries.
const PROGRAM_ROOM: u64 = 32 << 20;

/// How far past what a lock needs the minimum is raised, so that not every
/// commit sets it again.
const STEP: u64 = 16 << 20;

/// The most bytes [`LockedPages::lock_rest`] locks in one hold of the state.
/// A lock reads back from the pagefile each page Windows trimmed, and every
/// allocation waits for the state meanwhile, also the growth that a journal
/// batch makes under an index's write lock.
const LOCK_SLICE: usize = 1 << 20;

/// gozlerd's index pages: blocks that stay in RAM, as the module doc
/// describes.
#[derive(Clone, Copy, Debug, Default)]
pub struct LockedPages;

/// What [`LockedPages`] holds: the bytes its blocks commit, and the bytes of
/// them locked in RAM. The difference is what Windows refused to lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub committed: u64,
    pub locked: u64,
}

/// One block's address range, from its base: `reserved` bytes of address,
/// the first `committed` of them committed and the first `locked` of those
/// locked.
struct Block {
    reserved: usize,
    committed: usize,
    locked: usize,
}

struct State {
    /// Every live block, by the address of its base.
    blocks: BTreeMap<usize, Block>,
    /// The bytes the blocks commit.
    committed: u64,
    /// The bytes locked: the blocks' and the program image's.
    locked: u64,
    /// The program image's part of `locked`.
    program: u64,
    /// The working-set minimum set last; 0 before the first.
    minimum: u64,
    /// What the minimum keeps above `locked`.
    room: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    blocks: BTreeMap::new(),
    committed: 0,
    locked: 0,
    program: 0,
    minimum: 0,
    room: MARGIN + PROGRAM_ROOM,
});

fn state() -> MutexGuard<'static, State> {
    // The state is changed only by calls that cannot panic midway.
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LockedPages {
    /// What the blocks hold now.
    pub fn held() -> Held {
        let state = state();
        Held {
            committed: state.committed,
            locked: state.locked - state.program,
        }
    }

    /// Locks the pages Windows refused to lock so far, and those their
    /// blocks committed since, as far as it allows now.
    pub fn lock_rest() {
        let refused: Vec<usize> = (state().blocks.iter())
            .filter(|(_, block)| block.locked < block.committed)
            .map(|(&base, _)| base)
            .collect();
        for base in refused {
            while state().lock_block(base, LOCK_SLICE) {}
        }
    }
}

/// Locks the program's image in RAM, so that a request after a long idle
/// time does not wait for the disk to read the code back, and returns the
/// bytes locked. Until it succeeds, the working-set minimum keeps
/// `PROGRAM_ROOM` of unlocked room for the image instead.
///
/// # Errors
/// Fails when the image cannot be found, or when Windows refuses the
/// minimum or the lock.
pub fn lock_program() -> Result<u64, WinError> {
    let (base, bytes) = program_image()?;
    let mut state = state();
    if state.program > 0 {
        return Ok(state.program);
    }
    state.allow(bytes as u64)?;
    // SAFETY: the range is the image of the running program, mapped for as
    // long as the process lives; locking reads and writes no memory.
    if unsafe { VirtualLock(base, bytes) } == 0 {
        return Err(last_error("VirtualLock"));
    }
    state.locked += bytes as u64;
    state.program = bytes as u64;
    state.room = MARGIN;
    state.settle_minimum();
    Ok(bytes as u64)
}

/// The base and the size of the program's image: the module that holds this
/// function's code, which is `gozlerd.exe`, because this crate is linked
/// into it.
fn program_image() -> Result<(*const c_void, usize), WinError> {
    let code: fn() -> Result<(*const c_void, usize), WinError> = program_image;
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: queries the region that holds this function's code into a
    // stack struct of the size passed.
    let filled = unsafe {
        VirtualQuery(
            code as *const c_void,
            &mut region,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if filled == 0 {
        return Err(last_error("VirtualQuery"));
    }
    let mut module = MODULEINFO::default();
    // SAFETY: the allocation base of loaded code is its module's handle, and
    // the module stays loaded, because this code runs from it.
    let ok = unsafe {
        K32GetModuleInformation(
            GetCurrentProcess(),
            region.AllocationBase,
            &mut module,
            size_of::<MODULEINFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_error("GetModuleInformation"));
    }
    Ok((module.lpBaseOfDll.cast_const(), module.SizeOfImage as usize))
}

impl State {
    /// Raises the working-set minimum so that `more` bytes more can be
    /// locked.
    fn allow(&mut self, more: u64) -> Result<(), WinError> {
        let needed = self.locked + more + self.room;
        if needed <= self.minimum {
            return Ok(());
        }
        pin_working_set(needed + STEP)?;
        self.minimum = needed + STEP;
        Ok(())
    }

    /// Lowers the minimum once the locked bytes fell well below it, so a
    /// freed index does not keep its RAM from other programs.
    fn settle_minimum(&mut self) {
        let wanted = self.locked + self.room + STEP;
        if self.minimum > wanted + STEP && pin_working_set(wanted).is_ok() {
            self.minimum = wanted;
        }
    }

    /// Commits block `base` up to `size` bytes, in whole pages, and locks
    /// the new pages. False when Windows refuses the commit. In a block
    /// whose earlier pages Windows refused to lock, the new pages wait with
    /// them for [`LockedPages::lock_rest`], so a growth under an index's write
    /// lock never reads refused pages back from the pagefile.
    fn commit(&mut self, base: usize, size: usize) -> bool {
        let block = (self.blocks.get_mut(&base)).expect("a live block is in the map");
        let refused = block.locked < block.committed;
        let to = size.next_multiple_of(PAGE);
        if to > block.committed {
            // SAFETY: the pages lie inside the block's reserved range.
            let done = unsafe {
                VirtualAlloc(
                    (base + block.committed) as *const c_void,
                    to - block.committed,
                    MEM_COMMIT,
                    PAGE_READWRITE,
                )
            };
            if done.is_null() {
                return false;
            }
            self.committed += (to - block.committed) as u64;
            block.committed = to;
        }
        if !refused {
            self.lock_block(base, usize::MAX);
        }
        true
    }

    /// Locks at most `most` bytes of the committed pages of block `base`
    /// past its locked part, when Windows allows, and returns whether it
    /// locked any. A refusal leaves them unlocked, to try again later.
    fn lock_block(&mut self, base: usize, most: usize) -> bool {
        let Some(block) = self.blocks.get(&base) else {
            return false;
        };
        let from = block.locked;
        let to = block.committed.min(from.saturating_add(most));
        if from == to || self.allow((to - from) as u64).is_err() {
            return false;
        }
        // SAFETY: the pages are committed pages of a live block; locking
        // reads and writes no memory.
        if unsafe { VirtualLock((base + from) as *const c_void, to - from) } == 0 {
            return false;
        }
        self.locked += (to - from) as u64;
        (self.blocks.get_mut(&base))
            .expect("looked up above")
            .locked = to;
        true
    }

    /// Unlocks and releases block `base`.
    fn release(&mut self, base: usize) {
        if let Some(block) = self.blocks.remove(&base) {
            if block.locked > 0 {
                // SAFETY: the pages are locked pages of the block.
                unsafe { VirtualUnlock(base as *const c_void, block.locked) };
                self.locked -= block.locked as u64;
            }
            self.committed -= block.committed as u64;
        }
        // SAFETY: `base` is the base of a reservation that its owner no
        // longer uses; size 0 with MEM_RELEASE frees all of it.
        unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) };
        self.settle_minimum();
    }
}

/// Reserves an address range for a block of `size` bytes: four times its
/// size, so it can grow in place, or exactly its size when the address space
/// has no room for that. Returns its base and its length.
fn reserve(size: usize) -> Option<(NonNull<u8>, usize)> {
    let roomy = (size.saturating_mul(4).max(LEAST_RESERVED))
        .checked_next_multiple_of(GRANULARITY)
        .unwrap_or(usize::MAX);
    let exact = size.next_multiple_of(GRANULARITY);
    [roomy, exact].into_iter().find_map(|bytes| {
        // SAFETY: a new reservation at an address the system chooses; no
        // existing memory is touched.
        let base = unsafe { VirtualAlloc(core::ptr::null(), bytes, MEM_RESERVE, PAGE_READWRITE) };
        NonNull::new(base.cast::<u8>()).map(|base| (base, bytes))
    })
}

/// The block that `layout` takes no memory for.
fn dangling(layout: Layout) -> NonNull<[u8]> {
    let ptr = NonNull::new(core::ptr::without_provenance_mut::<u8>(layout.align()))
        .expect("an alignment is never zero");
    NonNull::slice_from_raw_parts(ptr, 0)
}

// SAFETY: a block is a range of committed pages that no other block
// overlaps; it stays valid and keeps its bytes until it is released, and it
// moves only in `grow`, which copies it first, and in the default `shrink`,
// which does the same. `STATE` serialises every
// change of the bookkeeping.
unsafe impl Allocator for LockedPages {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        if layout.size() == 0 {
            return Ok(dangling(layout));
        }
        if layout.align() > GRANULARITY {
            return Err(AllocError);
        }
        let (base, reserved) = reserve(layout.size()).ok_or(AllocError)?;
        let addr = base.as_ptr() as usize;
        let mut state = state();
        state.blocks.insert(
            addr,
            Block {
                reserved,
                committed: 0,
                locked: 0,
            },
        );
        if !state.commit(addr, layout.size()) {
            state.release(addr);
            return Err(AllocError);
        }
        Ok(NonNull::slice_from_raw_parts(base, layout.size()))
    }

    fn allocate_zeroed(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        // A new range's pages come zeroed.
        self.allocate(layout)
    }

    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        if layout.size() > 0 {
            state().release(ptr.as_ptr() as usize);
        }
    }

    unsafe fn grow(
        &self,
        ptr: NonNull<u8>,
        old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        if old_layout.size() == 0 {
            return self.allocate(new_layout);
        }
        if new_layout.align() > GRANULARITY {
            return Err(AllocError);
        }
        let addr = ptr.as_ptr() as usize;
        {
            let mut state = state();
            let reserved = (state.blocks.get(&addr))
                .expect("a live block is in the map")
                .reserved;
            if new_layout.size() <= reserved {
                if !state.commit(addr, new_layout.size()) {
                    return Err(AllocError);
                }
                return Ok(NonNull::slice_from_raw_parts(ptr, new_layout.size()));
            }
        }
        let moved = self.allocate(new_layout)?;
        // SAFETY: both blocks are live and distinct, and the old one holds
        // `old_layout.size()` bytes, which the new one has room for; the old
        // block is not used again.
        unsafe {
            core::ptr::copy_nonoverlapping(
                ptr.as_ptr(),
                moved.cast::<u8>().as_ptr(),
                old_layout.size(),
            );
            self.deallocate(ptr, old_layout);
        }
        Ok(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::ProcessStatus::{
        K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
    };

    /// Whether the page at `addr` is locked in RAM, as Windows reports it.
    fn is_locked(addr: usize) -> bool {
        // Bit 22 of the working-set block: the page is locked.
        const LOCKED: usize = 1 << 22;
        let mut info = PSAPI_WORKING_SET_EX_INFORMATION {
            VirtualAddress: addr as *mut c_void,
            ..Default::default()
        };
        // SAFETY: one stack struct of the size passed, for this process.
        let ok = unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                (&raw mut info).cast(),
                size_of::<PSAPI_WORKING_SET_EX_INFORMATION>() as u32,
            )
        };
        assert_ne!(ok, 0, "QueryWorkingSetEx failed");
        // SAFETY: every bit pattern of the union is a valid `usize`.
        unsafe { info.VirtualAttributes.Flags & LOCKED != 0 }
    }

    /// A buffer of locked pages grows in place and its new pages are
    /// locked. Both fail silently: a wrong flag or a missed lock still
    /// gives working memory, and a buffer that moves on each growth copies
    /// the whole index under the write lock.
    #[test]
    fn a_buffer_grows_in_place_and_stays_locked() {
        let mut buffer: allocator_api2::vec::Vec<u8, LockedPages> =
            allocator_api2::vec::Vec::with_capacity_in(1 << 20, LockedPages);
        buffer.resize(1 << 20, 1);
        let base = buffer.as_ptr() as usize;
        buffer.resize(2 << 20, 2);
        assert_eq!(buffer.as_ptr() as usize, base, "the buffer moved");
        assert!(is_locked(base), "the first page is not locked");
        assert!(
            is_locked(base + (2 << 20) - PAGE),
            "a grown page is not locked"
        );
        assert!(LockedPages::held().locked >= 2 << 20);
    }

    /// A growth of a block whose pages Windows refused to lock leaves them
    /// and the new pages to `lock_rest`, which locks them all. Both fail
    /// silently: a growth that locks them reads trimmed pages back from the
    /// pagefile under an index's write lock, and a `lock_rest` that stops
    /// after one slice leaves the rest unlocked.
    #[test]
    fn refused_pages_wait_for_lock_rest() {
        let mut buffer: allocator_api2::vec::Vec<u8, LockedPages> =
            allocator_api2::vec::Vec::with_capacity_in(1 << 20, LockedPages);
        buffer.resize(1 << 20, 1);
        let base = buffer.as_ptr() as usize;
        {
            // What a refused lock leaves: the block's pages unlocked.
            let mut state = state();
            let block = state.blocks.get_mut(&base).expect("the buffer's block");
            let locked = core::mem::take(&mut block.locked);
            // SAFETY: the pages are locked pages of the live block.
            let unlocked = unsafe { VirtualUnlock(base as *const c_void, locked) };
            assert_ne!(unlocked, 0, "VirtualUnlock failed");
            state.locked -= locked as u64;
        }
        buffer.resize(3 << 20, 2);
        assert_eq!(buffer.as_ptr() as usize, base, "the buffer moved");
        assert!(!is_locked(base), "the growth locked a refused page");
        assert!(
            !is_locked(base + (3 << 20) - PAGE),
            "the growth locked a new page of a refused block"
        );
        LockedPages::lock_rest();
        assert!(is_locked(base), "lock_rest left the first page unlocked");
        assert!(
            is_locked(base + (3 << 20) - PAGE),
            "lock_rest left the last slice unlocked"
        );
    }
}
