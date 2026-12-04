//! Checks that gozlerd's memory saving still holds. They run with
//! `gozler_core`'s optimization checks, in an optimized build, only when the
//! owner asks for them: `pwsh ./build.ps1 -Timing optimizations`.

use super::{LinkTable, Serving, Snapshots, keep_page_buffer};
use crate::access::{Access, Visibility};
use crate::include::Include;
use crate::result_snapshots::ResultSnapshots;
use crate::run::{allocator_committed, return_freed_memory};
use crate::volume_state::{Indexed, VolumeSet, VolumeState};
use gozler_core::include::IndexSettings;
use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
use gozler_core::proto::{
    Request, Returns, Rows, SearchRequest, Want, decode_request, encode_request,
};
use gozler_core::query::{ParseOptions, parse_query_with};
use gozler_core::types::{Frn, SortKey, SortSpec, VolumePhase};
use gozler_core::usn::record::{FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_FILE_CREATE};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Instant;

/// What a search frees on its own thread returns to Windows when the server
/// collects, [`super::RETURN_MEMORY_AFTER`] after the request. If mimalloc
/// kept freed memory longer than that wait, an idle gozlerd would hold the
/// buffers of its last search until the next request.
#[test]
#[ignore = "optimization check: build.ps1 -Timing optimizations"]
fn a_search_returns_its_memory_after_the_request() {
    const SEARCH_BYTES: u64 = 256 << 20;
    // Small enough for mimalloc, which keeps freed blocks until a collect;
    // the large blocks' pages go back at once.
    const BUFFER_BYTES: usize = crate::alloc::LARGE / 4;
    let (freed, searched) = mpsc::channel();
    let (finish, finished) = mpsc::channel::<()>();
    // The search thread stays alive past the collect, as gozlerd's blocking
    // threads do.
    let search = std::thread::spawn(move || {
        let buffers: Vec<Vec<u8>> = (0..SEARCH_BYTES / BUFFER_BYTES as u64)
            .map(|_| vec![1u8; BUFFER_BYTES])
            .collect();
        let held = allocator_committed();
        drop(buffers);
        freed.send(held).expect("the test waits for it");
        finished.recv().ok();
    });
    let held = searched.recv().expect("the search thread sends it");
    std::thread::sleep(super::RETURN_MEMORY_AFTER);
    return_freed_memory();
    let idle = allocator_committed();
    finish.send(()).expect("the search thread waits for it");
    search.join().expect("the search thread ends");
    eprintln!("allocator: {held} bytes while searching, {idle} once collected");
    assert!(idle + SEARCH_BYTES / 2 <= held);
}

/// Folders, and files in each folder, of the volume [`broad_searches_cost_cycles`]
/// searches: about 2 million entries.
const FOLDERS: u64 = 2_000;
const FILES: u64 = 1_000;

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

/// A volume built in RAM as bootstrap leaves one, with scattered sizes and
/// dates so a size sort compares real keys. Every file name holds `report`.
fn broad_volume() -> VolumeSet {
    let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
    let mut next = 1_000;
    for folder in 0..FOLDERS {
        let dir = Frn::ntfs(next, 1);
        index.insert_enum(&record(
            next,
            NTFS_ROOT_FRN,
            &format!("folder_{folder:04}"),
            true,
        ));
        next += 1;
        for file in 0..FILES {
            let rec = record(
                next,
                dir,
                &format!("document_{next}_report_v{file}.txt"),
                false,
            );
            index.insert_enum(&rec);
            let mix = next.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            index.set_stat(rec.frn, mix % 10_000_000, (mix >> 24) as i64);
            next += 1;
        }
    }
    index.rank_names();
    let indexed = Indexed {
        index,
        metadata_pending: false,
        journal_max_bytes: None,
        built: true,
    };
    let volume = VolumeState::in_state(r"C:\", indexed, VolumePhase::Live);
    Arc::new(vec![Arc::new(volume)])
}

/// The request frame of a search for `report`, which every file matches.
fn broad_request(sort: SortKey, limit: Option<u32>) -> Vec<u8> {
    let request = Request::Search(SearchRequest {
        query: parse_query_with("report", ParseOptions::default()).expect("the query parses"),
        scope: None,
        more_scopes: Vec::new(),
        returns: Returns::Rows(Rows {
            sort: SortSpec::default_for(sort),
            offset: 0,
            limit,
            wants: vec![Want::Size, Want::DateModified, Want::Sums],
        }),
        my_permissions: false,
    });
    let mut frame = Vec::new();
    encode_request(&request, &mut frame);
    frame.split_off(4)
}

/// Answers `frame` as the server does on its blocking thread: `Serving`
/// encodes the pages, each page goes back to the page buffers as the pipe
/// writer does once it has written it, and the thread returns what it freed
/// when the request ends. Returns the bytes replied.
fn serve_once(
    volumes: &VolumeSet,
    include: &Include,
    snapshots: &Snapshots,
    frame: &[u8],
) -> usize {
    let mut replied = 0;
    Serving {
        volumes,
        include,
        snapshots,
        links: &LinkTable::default(),
        user: b"",
        stop: &AtomicBool::new(false),
        emit: &mut |reply: Vec<u8>| {
            replied += reply.len();
            keep_page_buffer(reply);
            true
        },
    }
    .serve(&Access::Sees(Visibility::Everything), decode_request(frame));
    return_freed_memory();
    replied
}

fn private_bytes() -> u64 {
    gozler_winfs::self_memory()
        .expect("a process reads its own counters")
        .private_bytes
}

/// What broad searches cost gozlerd's allocator, over a volume of about 2
/// million entries built in RAM, through `Serving::serve`, the code the
/// server runs for a request, with its result pages, page buffers and result
/// snapshots. Run it as committed, then with the `#[global_allocator]` in
/// `main.rs` switched to `mimalloc::MiMalloc`, and compare the lines it
/// prints. It asserts nothing: it answers whether the pages side costs more
/// processor than the memory it saves is worth.
///
/// Two workloads, each one warm-up search and then a repeated one, because
/// the cost shows where a block of 64 KB or more is allocated and freed
/// again and again:
/// - `window`: sorted by size, the rows of the window's first chunk with
///   sums, as the window asks for a search's first rows. Each search keeps
///   the sort records of the smallest matches in a vector it grows past
///   64 KB, and replies in several pages.
/// - `export`: every match by name, as `gozler` prints them: about 500 pages
///   of 4096 rows, which come from the page buffers when they are reused.
///
/// The figures are the cycles of every thread of the process, because the
/// server's work leaves the calling thread, and wall time. Run it alone
/// (`build.ps1 -Timing server::optimizations::broad_searches`): another
/// check's threads would add their cycles. Cycles move with the machine's
/// load by tens of percent, so accept a difference only when every run of
/// one allocator lies beyond every run of the other, as AGENTS.md says. The
/// search counts make each phase last seconds, so the one-time map of the
/// first search is a few percent at most. Memory is read at the end of each
/// phase: the allocator's committed bytes and the process's private bytes,
/// which include the index, so compare the figures between the two runs.
/// Nothing is written to disk.
#[test]
#[ignore = "optimization check: build.ps1 -Timing optimizations"]
fn broad_searches_cost_cycles() {
    const WINDOW_SEARCHES: u32 = 30;
    const EXPORT_SEARCHES: u32 = 4;
    // The rows of the window's first chunk (`CHUNK_ROWS` in gozler-ui).
    const WINDOW_CHUNK: u32 = 16_384;
    let volumes = broad_volume();
    let include = Include::new(IndexSettings::default(), None, Box::new(|| {}));
    let snapshots = ResultSnapshots::new();
    eprintln!(
        "index built: {} MB private, {} MB in the allocator",
        private_bytes() >> 20,
        allocator_committed() >> 20
    );
    let window = broad_request(SortKey::Size, Some(WINDOW_CHUNK));
    let export = broad_request(SortKey::Name, None);
    // One thread of its own does the searches, as a blocking thread of the
    // server does, and lives on after each request.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for (label, frame, searches) in [
                ("window", &window, WINDOW_SEARCHES),
                ("export", &export, EXPORT_SEARCHES),
            ] {
                serve_once(&volumes, &include, &snapshots, frame);
                let cycles = gozler_winfs::own_process_cycles();
                let started = Instant::now();
                let mut replied = 0;
                for _ in 0..searches {
                    replied += serve_once(&volumes, &include, &snapshots, frame);
                }
                let wall = started.elapsed();
                let cycles = gozler_winfs::own_process_cycles() - cycles;
                eprintln!(
                    "{label}: {searches} searches, {:.0} M cycles ({:.1} M per search), {:.2} s wall, {} MB replied; at the end {} MB in the allocator, {} MB private",
                    cycles as f64 / 1e6,
                    cycles as f64 / 1e6 / f64::from(searches),
                    wall.as_secs_f64(),
                    replied >> 20,
                    allocator_committed() >> 20,
                    private_bytes() >> 20,
                );
                // What an idle gozlerd holds: the server collects again once
                // mimalloc's purge delay has passed.
                std::thread::sleep(super::RETURN_MEMORY_AFTER);
                return_freed_memory();
                eprintln!(
                    "{label} idle: {} MB in the allocator, {} MB private",
                    allocator_committed() >> 20,
                    private_bytes() >> 20,
                );
            }
        });
    });
}
