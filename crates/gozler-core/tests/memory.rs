//! Memory budgets, so a change that makes the index or a search take much
//! more memory fails the build: the bytes an index allocates for each entry,
//! and the most heap the window's first-chunk search holds at once. Each
//! budget is its measured figure plus 1%, the most the owner accepts for a
//! feature; a change that needs more raises it, and its commit says why
//! (docs/DESIGN.md, "Memory budget").

use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
use gozler_core::query::{
    CompiledQuery, HeldVolume, IndexedVolume, ParseOptions, ResultRows, RowsSpec, TermMatch,
    Viewer, parse_query_with,
};
use gozler_core::scope::VolumeMounts;
use gozler_core::types::{Frn, SortSpec};
use gozler_core::usn::record::{FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_FILE_CREATE};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The bytes the index allocates for each 100 entries: 10,686 measured.
/// Counted per 100, because a whole byte per entry is near 1%.
const INDEX_BYTES_PER_100_ENTRIES: u64 = 10_792;
/// The most heap the empty search's first chunk holds at once: 291,188
/// measured, most of it the 16,384 rows.
const EMPTY_SEARCH_PEAK: usize = 294_099;
/// The most heap the first chunk of `report`, a word in most names, holds:
/// 543,046 measured, most of it the 16,384 rows and a bit for each slot.
const BROAD_SEARCH_PEAK: usize = 548_476;

/// The system heap, counting the bytes it holds now and the most at once.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(bytes: usize) {
    let now = HELD.fetch_add(bytes, Relaxed) + bytes;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: each method forwards its arguments unchanged to `System`, so the
// caller's guarantees reach `System`; the counters only add and subtract
// the sizes of the blocks `System` gave or took back.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's guarantees for `layout`, passed on unchanged.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's guarantees for `layout`, passed on unchanged.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System` with `layout`, as the caller
        // guarantees, because every block of this allocator is one of its.
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc`, and the caller's guarantees for
        // `new_size`, passed on unchanged.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                HELD.fetch_sub(layout.size() - new_size, Relaxed);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The index searched as gozlerd searches a volume.
struct Volume<'a> {
    index: &'a VolumeIndex,
    mounts: [String; 1],
}

impl IndexedVolume for Volume<'_> {
    type Index<'h>
        = &'h VolumeIndex
    where
        Self: 'h;

    fn read(&self) -> HeldVolume<&VolumeIndex> {
        HeldVolume {
            index: self.index,
            complete: true,
            metadata_pending: false,
        }
    }

    fn mounts(&self) -> VolumeMounts<'_> {
        VolumeMounts {
            mounts: &self.mounts,
            guid: "",
        }
    }
}

fn record(frn: u64, parent: Frn, name: &str, is_dir: bool) -> ParsedUsnRecord {
    ParsedUsnRecord {
        frn: Frn::ntfs(frn, 1),
        parent_frn: parent,
        reason: USN_REASON_FILE_CREATE,
        attributes: if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 },
        name: name.as_bytes().to_vec(),
        time: 0,
    }
}

/// 100,000 files in 100 folders, as a real volume has them: about a third
/// of the names are unique, and the other files repeat the names of a pool
/// in unrelated folders.
fn volume_index() -> VolumeIndex {
    const WORDS: [&str; 6] = ["document", "report", "image", "config", "readme", "data"];
    let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
    let mut next = 1000;
    for folder in 0..100 {
        let id = next;
        next += 1;
        index.insert_enum(&record(
            id,
            NTFS_ROOT_FRN,
            &format!("folder_{folder:03}"),
            true,
        ));
        for _ in 0..1000 {
            let n = next * 2_654_435_761 % 1_000_003;
            let name_id = if n % 3 == 0 { next } else { n % 5000 };
            let name = format!("{}_{name_id}_report.txt", WORDS[(n % 6) as usize]);
            index.insert_enum(&record(next, Frn::ntfs(id, 1), &name, false));
            index.set_stat(Frn::ntfs(next, 1), n, n as i64);
            next += 1;
        }
    }
    index.rank_names();
    index
}

/// The most heap the window's first chunk of `text` holds at once over
/// `index`, beyond what was held before it.
fn first_chunk_peak(index: &VolumeIndex, text: &str) -> usize {
    let parsed = parse_query_with(
        text,
        ParseOptions {
            name_wildcards: true,
            ordered_terms: true,
            term_match: TermMatch::WordStart,
            ..ParseOptions::default()
        },
    )
    .expect("the query parses");
    let query = CompiledQuery::new(&parsed).expect("the query compiles");
    let volume = Volume {
        index,
        mounts: [r"C:\".to_string()],
    };
    let spec = RowsSpec {
        sort: SortSpec::default(),
        offset: 0,
        limit: Some(16_384),
        sums: true,
    };
    let before = HELD.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut rows = ResultRows::search(
        vec![volume],
        &query,
        &[],
        spec,
        Viewer::Everything,
        &AtomicBool::new(false),
    )
    .expect("no scope");
    while rows.page(4096, |_, _| true) {}
    drop(rows);
    PEAK.load(Relaxed) - before
}

#[test]
fn the_index_and_the_first_chunk_of_a_search_stay_within_their_budgets() {
    let index = volume_index();
    let per_100 = index.memory().total().allocated * 100 / index.len() as u64;
    let empty = first_chunk_peak(&index, "");
    let broad = first_chunk_peak(&index, "report");
    let past: Vec<String> = [
        (
            "the index, in bytes per 100 entries",
            per_100 as usize,
            INDEX_BYTES_PER_100_ENTRIES as usize,
        ),
        (
            "the empty search, in bytes at its peak",
            empty,
            EMPTY_SEARCH_PEAK,
        ),
        (
            "a search for report, in bytes at its peak",
            broad,
            BROAD_SEARCH_PEAK,
        ),
    ]
    .into_iter()
    .filter(|&(_, measured, budget)| measured > budget)
    .map(|(what, measured, budget)| format!("{what}: {measured}, past its budget of {budget}"))
    .collect();
    assert!(past.is_empty(), "{}", past.join("\n"));
}
