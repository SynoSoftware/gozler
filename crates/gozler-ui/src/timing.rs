//! Timings of the window-thread work that
//! `git show 2c66b40:docs/plans/window-responsiveness.md` ranked and
//! numbered, on synthetic rows, without a window or a daemon. Only
//! [`timing_settings_save`] uses the disk. Each test is ignored, because only
//! an optimized build gives meaningful times:
//! `pwsh ./build.ps1 -Timing timing`. A time is the median of 15 runs after
//! one warm-up.

use crate::core::clipboard::{ClipboardData, ClipboardFormat, Files};
use crate::core::model::Column;
use crate::core::selection::{Sums, wide_path};
use crate::core::text::{SizeFormat, cell, tests::english};
use crate::win::locale::WindowsNumbers;
use gozler_core::proto::ResultItem;
use gozler_core::query::{MatchedParts, parse_query};
use gozler_fileops::{OperationId, Taken};
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The rows a maximized list shows at 100% on a 1080p screen.
const VISIBLE_ROWS: usize = 40;
/// The list's default columns.
const COLUMNS: usize = 6;
const FRAME: Duration = Duration::from_micros(16_667);

/// Prints the median time of `work` and its share of a 60 Hz frame.
fn time<R>(label: &str, mut work: impl FnMut() -> R) -> Duration {
    black_box(work());
    let mut samples: Vec<Duration> = (0..15)
        .map(|_| {
            let start = Instant::now();
            black_box(work());
            start.elapsed()
        })
        .collect();
    samples.sort();
    let median = samples[7];
    println!(
        "{label:<62} {:>10.3} ms {:>7.1}% of a frame",
        median.as_secs_f64() * 1e3,
        median.as_secs_f64() / FRAME.as_secs_f64() * 100.0
    );
    median
}

/// A path of `depth` folders named `folder`, ending in a file.
fn path(folder: &str, depth: usize) -> String {
    let mut path = String::from(r"C:\");
    for level in 0..depth {
        path.push_str(folder);
        path.push_str(&level.to_string());
        path.push('\\');
    }
    path.push_str("report 2026.txt");
    path
}

fn row(path: String) -> ResultItem {
    ResultItem {
        path,
        path_u16: None,
        size: Some(123_456_789),
        mtime_ft: Some(133_400_000_000_000_000),
        created_ft: None,
        is_dir: false,
        attributes: None,
        counts: None,
        identity: None,
        writes: None,
    }
}

/// The four kinds of path the plan compares: DESIGN's average of about 110
/// characters, and about 2,000 characters, each in ASCII and in Cyrillic.
fn paths() -> [(&'static str, String); 4] {
    [
        ("ascii 110", path("Projects", 9)),
        ("cyrillic 110", path("Документы", 9)),
        ("ascii 2000", path("Projects", 200)),
        ("cyrillic 2000", path("Документы", 200)),
    ]
}

/// Rank 1: every cell of a paint asks `shown_row`, which encodes the full
/// path before `Taken::contains` sees an empty set.
#[test]
#[ignore = "timing; run in release"]
fn timing_taken_check_per_paint() {
    let taken = Taken::default();
    for (kind, path) in paths() {
        let row = row(path);
        time(&format!("taken check, {kind}, 240 cells"), || {
            for _ in 0..VISIBLE_ROWS * COLUMNS {
                black_box(!taken.is_empty() && taken.contains(&wide_path(&row), |_| false));
            }
        });
    }
}

/// Ranks 1 and 6: the Name and the Path cell of each visible row ask for
/// the matched parts of the full path.
#[test]
#[ignore = "timing; run in release"]
fn timing_highlight_per_paint() {
    let queries = [
        ("name term", "report"),
        ("path term", r"\report"),
        ("cyrillic path term", r"\документы1"),
    ];
    for (query_kind, query) in queries {
        let parts =
            MatchedParts::new(&parse_query(query).expect("a valid query")).expect("compiles");
        for (kind, path) in paths() {
            time(
                &format!("highlight, {query_kind}, {kind}, 80 cells"),
                || {
                    for _ in 0..VISIBLE_ROWS * 2 {
                        black_box(parts.ranges(&path));
                    }
                },
            );
        }
    }
}

/// Rank 16: Size and Date modified format through the locale on every
/// `LVN_GETDISPINFO`.
#[test]
#[ignore = "timing; run in release"]
fn timing_locale_cells_per_paint() {
    let dates = crate::core::dates::Dates::new(
        crate::core::dates::DateFormat::Full,
        "2026-10-23T12:00:00Z[UTC]".parse().unwrap(),
    );
    let strings = english();
    let numbers = WindowsNumbers::new();
    let sizes = SizeFormat::Kb;
    let row = row(path("Projects", 9));
    time("size and date cells, 80 cells", || {
        for _ in 0..VISIBLE_ROWS {
            black_box(cell(&strings, &numbers, sizes, &dates, Column::Size, &row));
            black_box(cell(
                &strings,
                &numbers,
                sizes,
                &dates,
                Column::DateModified,
                &row,
            ));
        }
    });
    time("name and path cells, 80 cells", || {
        for _ in 0..VISIBLE_ROWS {
            black_box(cell(&strings, &numbers, sizes, &dates, Column::Name, &row));
            black_box(cell(&strings, &numbers, sizes, &dates, Column::Path, &row));
        }
    });
}

/// Measures selection calculations independently of their work-owner dispatch.
#[test]
#[ignore = "timing; run in release"]
fn timing_large_selection_per_reply() {
    let rows: Vec<ResultItem> = (0..100_000).map(|_| row(path("Projects", 9))).collect();
    time("inspector sums, 100,000 rows", || Sums::of(&rows));
    let taken = Taken::default();
    time("set_taken over the selection, 100,000 rows", || {
        rows.iter()
            .filter(|file| taken.is_empty() || !taken.contains(&wide_path(file), |_| false))
            .count()
    });
    let mut taken = Taken::default();
    taken.insert(
        OperationId::for_tests(1),
        &PathBuf::from(r"D:\other.txt"),
        false,
    );
    let kept = Arc::default();
    // The other path takes none of them, so each run checks them all.
    let files: Arc<[ResultItem]> = rows.into();
    let taken = Arc::new(taken);
    time("selection filtering and size, one other taken path", || {
        crate::core::selection::Filter {
            generation: crate::core::fetch::Generation(0),
            source: crate::core::selection::SelectionSource::Files(Arc::clone(&files)),
            taken: Arc::clone(&taken),
            kept: Arc::clone(&kept),
            count_bytes: true,
        }
        .run()
    });
}

/// Rank 4: Select all clones cached rows, and Copy sizes its data twice
/// before it writes it.
#[test]
#[ignore = "timing; run in release"]
fn timing_select_all_and_copy() {
    let rows: Vec<ResultItem> = (0..100_000).map(|_| row(path("Projects", 9))).collect();
    time("clone 32,768 cached rows", || rows[..32_768].to_vec());
    for format in [ClipboardFormat::Files, ClipboardFormat::Paths] {
        let data = ClipboardData::new(format, Files::Results(&rows));
        time(&format!("copy {format:?}, size once, 100,000 rows"), || {
            data.len()
        });
        time(&format!("copy {format:?}, size twice and write"), || {
            let mut block = vec![0u8; data.len()];
            data.write_into(&mut block);
            block
        });
    }
}

/// Rank 5: a new search, a change of sort included, compiles the matcher.
#[test]
#[ignore = "timing; run in release"]
fn timing_matcher_compile() {
    for (kind, query) in [
        ("two words", "annual report"),
        (
            "regex",
            r#"regex:"^(draft|final)[ _-]?\d{2,5}.*\.(txt|log|docx?)$""#,
        ),
    ] {
        let parsed = parse_query(query).expect("a valid query");
        time(&format!("compile matcher, {kind}"), || {
            MatchedParts::new(&parsed).expect("compiles")
        });
    }
}

/// Rank 14: Apply, a language change and Exit save the settings.
#[test]
#[ignore = "timing; run in release"]
fn timing_settings_save() {
    let folder = std::env::temp_dir().join("gozler-timing-settings");
    let file = folder.join("ui.json");
    let settings = crate::core::settings::Settings::default();
    // The second save reads the first file, as each save but a first does.
    crate::win::work::spawn(move |worker| {
        crate::app::work::write_settings(&file, settings.changes(&settings), worker)
            .expect("saves");
        time("save ui.json to the temporary folder", || {
            crate::app::work::write_settings(&file, settings.changes(&settings), worker)
                .expect("saves")
        });
    })
    .join()
    .expect("the timing worker finishes");
    let _ = std::fs::remove_dir_all(&folder);
}

/// A folder panel with every one of 100,000 entries selected: each status
/// reply and each step of a window edge drag shows the panel's status line,
/// which sums the selected entries, and a file command lists them.
#[test]
#[ignore = "timing; run in release"]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "a selection is a list of row ranges"
)]
fn timing_large_panel_selection() {
    use crate::core::panel::tests::{file, list};
    use crate::core::panel::{Panels, Side};
    let folder = path("Projects", 9);
    let folder = folder.trim_end_matches(r"\report 2026.txt");
    for count in [1_000, 100_000] {
        let entries = (0..count)
            .map(|i| file(&format!("report {i}.txt"), 1_000, 0))
            .collect();
        let mut panels = Panels::new(&Default::default());
        list(&mut panels, folder, entries);
        panels.set_selected(Side::Left, vec![1..count + 1].into());
        time(&format!("panel status counts, {count} selected"), || {
            panels.panel(Side::Left).counts()
        });
        time(&format!("panel chosen entries, {count} selected"), || {
            panels.chosen_source(Side::Left).unwrap().resolve()
        });
    }
}
