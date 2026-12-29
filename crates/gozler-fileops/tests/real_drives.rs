//! Copies, moves, synchronizes and mirrors folders on a real drive, such as a
//! share of a NAS, in turn with other programs, and shows the time of each run
//! and how busy the processors were. It fails when a run leaves an extra file,
//! loses one or copies one wrong.
//!
//! A drive of FakeDrive offers the files, so the disk of the PC gets none,
//! unless a folder that is named here is on it. The real drive gets them in a
//! folder of this test's own, which is removed at the end: files of 64 bytes
//! for a synchronization, and the files of `COPIES` for the copy test. That
//! test writes the 4 files of 64 MB (256 MB) and the 2,000 small files to the
//! drive once for each Gozler round, each robocopy round and the one rsync
//! turn, plus the source once, and for the move a fresh copy of the small files
//! before each of these turns: about 2.1 GB in all at most. Set `REAL_SOURCE`
//! to a folder on another real drive to have the source there instead, and the
//! folders that a move empties.
//!
//! Set `FAKEDRIVE` to `fakedrive.exe` and `REAL_DRIVE` to a folder on the
//! drive, and run the ignored tests of the `real_drives.exe` that
//! `check.ps1 -Programs` brings, once the cases of `fake_drives` pass. Set
//! `RSYNC` to the `rsync.exe` of MSYS2 to see that program too, and `CASE` to
//! parts of the titles of the cases to run, with `;` between them.
#![cfg(windows)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gozler_fileops::{Request, SyncAction};

use common::{Busy, Saved, compare, copy, files_below, move_to, msys, run};

/// Few for each folder: the folders set the time of a synchronization, and
/// the files only that of filling the drive.
const FILES: u64 = 800;
const FOLDERS: u64 = 400;
/// The files that a case removes from a destination, or adds to it, before
/// each run.
const CHANGED: usize = 200;
/// Gozler and robocopy run each case this many times, in turn. With 5 rounds
/// and twice the files the test took 16 minutes on a NAS.
const ROUNDS: usize = 3;

/// What a case of the copy test does with its files.
#[derive(Clone, Copy)]
enum Work {
    Copy,
    /// Moves a fresh copy of the source, which each turn gets untimed.
    Move,
}

/// The files of each copy or move: a title, the work, their number, their size
/// as FakeDrive takes it, and their folders. The drive gets each set once as
/// the source, `COPY_ROUNDS` times from Gozler and from robocopy and once from
/// rsync, and each write wears an SSD.
const COPIES: [(&str, Work, u64, &str, u64); 3] = [
    ("Copy 2,000 small files", Work::Copy, 2_000, "1K-4K", 20),
    ("Copy 4 files of 64 MB", Work::Copy, 4, "64M", 1),
    ("Move 2,000 small files", Work::Move, 2_000, "1K-4K", 20),
];
const COPY_ROUNDS: usize = 3;

/// The fake drive that offers the files, which ends when dropped.
struct Fake {
    process: Child,
    root: PathBuf,
}

impl Fake {
    fn start(program: &str, files: u64, size: &str, folders: u64) -> Fake {
        let drive = ('G'..='X')
            .map(|letter| format!("{letter}:"))
            .find(|drive| !Path::new(&format!(r"{drive}\")).exists())
            .expect("a free drive letter");
        let mut process = Command::new(program)
            .args(["disk", "type=nvme", &drive, &format!("size={size}")])
            .args([format!("files={files}"), format!("folders={folders}")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start FakeDrive");
        let mut lines = BufReader::new(process.stdout.take().expect("piped")).lines();
        let is_ready = lines
            .by_ref()
            .any(|line| line.is_ok_and(|line| line.starts_with("Ready")));
        // It waits when nothing reads the table that it prints.
        std::thread::spawn(move || lines.for_each(drop));
        let fake = Fake {
            process,
            root: PathBuf::from(format!(r"{drive}\")),
        };
        assert!(is_ready, "FakeDrive did not start");
        fake
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A folder that this test made, removed with all in it when dropped.
struct Scratch(PathBuf);

impl Scratch {
    /// Fails when `path` is there already, so that only a folder of this test
    /// is ever removed.
    fn new(path: PathBuf) -> Scratch {
        fs::create_dir(&path).expect("a new folder");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
enum Tool {
    Gozler,
    Robocopy,
    /// Of MSYS2, when `RSYNC` names it.
    Rsync,
}

#[derive(Clone, Copy)]
enum Case {
    Unchanged,
    /// The destination lacks `CHANGED` files.
    Missing,
    /// The destination holds `CHANGED` files more, which a Mirror deletes.
    Extras,
}

fn entries(folder: &Path) -> Vec<PathBuf> {
    (fs::read_dir(folder).expect("list a folder"))
        .map(|entry| entry.expect("read an entry").path())
        .collect()
}

fn robocopy(from: &Path, to: &Path, option: Option<&str>) {
    let code = (Command::new("robocopy").args([from, to]))
        .args(["/e", "/mt:16", "/r:0", "/w:0"])
        .args(["/nfl", "/ndl", "/njh", "/njs", "/np"])
        .args(option)
        .stdout(Stdio::null())
        .status()
        .expect("start robocopy")
        .code();
    // A code from 8 says that a file failed.
    assert!(code.is_some_and(|code| code < 8), "robocopy: {code:?}");
}

/// The rsync `program` of MSYS2 takes what `from` holds to `to`.
fn rsync(program: &str, from: &Path, to: &Path, option: Option<&str>) {
    // The slash at its end makes rsync take what the source holds.
    let from = format!("{}/", msys(from));
    let status = Command::new(program)
        .args(["-rt", "--whole-file"])
        .args(option)
        .args([from, msys(to)])
        .stdout(Stdio::null())
        .status()
        .expect("start rsync");
    assert!(status.success(), "rsync: {status}");
}

/// The paths of the files below `folder`, from `folder`.
fn files_in(folder: &Path, from: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("list a folder") {
        let entry = entry.expect("read an entry");
        if entry.file_type().expect("its kind").is_dir() {
            files_in(&entry.path(), from, files);
        } else {
            let path = entry.path();
            files.push(path.strip_prefix(from).expect("below it").to_owned());
        }
    }
}

/// Deletes `files` on `threads` threads with no check, which shows how fast
/// the drive deletes.
fn delete_alone(files: &[PathBuf], threads: usize) -> Timing {
    timed(|| {
        std::thread::scope(|scope| {
            for share in files.chunks(files.len().div_ceil(threads)) {
                scope.spawn(move || {
                    for file in share {
                        fs::remove_file(file).expect("delete a file");
                    }
                });
            }
        });
    })
}

/// The time of one run, and the share of the processor time that was busy
/// during it, in percent.
struct Timing {
    time: Duration,
    busy: u32,
}

fn timed(work: impl FnOnce()) -> Timing {
    let (load, began) = (Busy::start(), Instant::now());
    work();
    Timing {
        time: began.elapsed(),
        busy: load.percent(),
    }
}

/// Whether `CASE` names a part of `title`, or is not set.
fn is_wanted(title: &str) -> bool {
    let wanted = std::env::var("CASE").unwrap_or_default();
    wanted.split(';').any(|part| title.contains(part))
}

fn seconds(runs: &[Timing]) -> String {
    let each: Vec<_> = (runs.iter())
        .map(|run| format!("{:.2} ({}%)", run.time.as_secs_f64(), run.busy))
        .collect();
    each.join(", ")
}

#[test]
#[ignore = "needs FakeDrive and a folder on a real drive, and measures time"]
fn a_synchronization_leaves_the_right_files_on_real_drives() {
    let (Ok(program), Ok(drive)) = (std::env::var("FAKEDRIVE"), std::env::var("REAL_DRIVE")) else {
        panic!("set FAKEDRIVE to fakedrive.exe, and REAL_DRIVE to a folder on the drive");
    };
    let rsync_program = std::env::var("RSYNC").ok();
    let fake = Fake::start(&program, FILES, "64", FOLDERS);
    let name = format!("gozler-real-drives-{}", std::process::id());
    let scratch = Scratch::new(Path::new(&drive).join(&name));
    let saved = Saved::new("gozler-real-drives");
    // The source and each tool's destination get the same files.
    let filled = |folder: &str| {
        let to = scratch.0.join(folder);
        fs::create_dir(&to).expect("a folder for the files");
        run(&saved.0, copy(entries(&fake.root), &to));
        assert_eq!(files_below(&to), FILES, "the copy that fills {folder}");
        to
    };
    let source = filled("source");
    // The third says whether Gozler compares the folders before it copies, as
    // the Synchronize dialog does, and not while it copies.
    let tools = [
        Some(("Gozler", Tool::Gozler, false, "gozler")),
        Some(("Gozler, compares first", Tool::Gozler, true, "compared")),
        Some(("robocopy /mt:16", Tool::Robocopy, false, "robocopy")),
        (rsync_program.is_some()).then_some(("rsync", Tool::Rsync, false, "rsync")),
    ];
    let destinations: Vec<_> = (tools.into_iter().flatten())
        .map(|(label, tool, compares, folder)| (label, tool, compares, filled(folder)))
        .collect();
    // The files that a case removes, and beside which it adds its extras.
    let mut files = Vec::new();
    files_in(&source, &source, &mut files);
    files.sort();
    let step = files.len() / CHANGED;
    let chosen: Vec<&PathBuf> = files.iter().step_by(step).take(CHANGED).collect();

    // Puts `to` in the state of `case`, and returns the files that it added.
    let prepare = |case: Case, to: &Path| -> Vec<PathBuf> {
        match case {
            Case::Unchanged => Vec::new(),
            Case::Missing => {
                for file in &chosen {
                    fs::remove_file(to.join(file)).expect("delete a file");
                }
                Vec::new()
            }
            Case::Extras => (chosen.iter())
                .map(|file| {
                    let extra = to.join(file).with_extension("extra");
                    fs::write(&extra, b"extra").expect("write a file");
                    extra
                })
                .collect(),
        }
    };
    let synchronize = |tool: Tool, compares: bool, to: &Path, mirror: bool| -> Timing {
        timed(|| match tool {
            Tool::Gozler if compares => {
                let request = Request::Synchronize {
                    source: source.clone(),
                    destination: to.to_owned(),
                    mirror,
                };
                run(&saved.0, request);
            }
            Tool::Gozler => common::synchronize(&saved.0, &source, to, mirror),
            Tool::Robocopy => robocopy(&source, to, mirror.then_some("/purge")),
            Tool::Rsync => {
                let program = rsync_program.as_deref().expect("its row needs RSYNC");
                rsync(program, &source, to, mirror.then_some("--delete"));
            }
        })
    };

    let cases = [
        ("Synchronize, nothing changed", Case::Unchanged),
        ("Synchronize, 200 files to copy", Case::Missing),
        ("Mirror, 200 extra files", Case::Extras),
    ];
    for (title, case) in cases.into_iter().filter(|(title, _)| is_wanted(title)) {
        let mirror = matches!(case, Case::Extras);
        let mut times: Vec<Vec<Timing>> = destinations.iter().map(|_| Vec::new()).collect();
        for round in 0..ROUNDS {
            for ((_, tool, compares, to), times) in destinations.iter().zip(&mut times) {
                // rsync takes many times as long, so one run shows it.
                if matches!(tool, Tool::Rsync) && round > 0 {
                    continue;
                }
                prepare(case, to);
                times.push(synchronize(*tool, *compares, to, mirror));
                assert_eq!(files_below(to), FILES, "{title}: the files of {to:?}");
            }
        }
        println!("\n{title:<32} Seconds (processor busy), in turn");
        for ((label, ..), times) in destinations.iter().zip(&times) {
            println!("  {label:<30} {}", seconds(times));
        }
    }
    for threads in [1, 16] {
        let times: Vec<_> = (0..ROUNDS)
            .map(|_| delete_alone(&prepare(Case::Extras, &destinations[0].3), threads))
            .collect();
        let label = format!("delete alone, {threads} at once");
        println!("  {label:<30} {}", seconds(&times));
    }
}

#[test]
#[ignore = "needs FakeDrive and a folder on a real drive, and measures time"]
fn a_copy_on_a_real_drive_is_whole() {
    let (Ok(program), Ok(drive)) = (std::env::var("FAKEDRIVE"), std::env::var("REAL_DRIVE")) else {
        panic!("set FAKEDRIVE to fakedrive.exe, and REAL_DRIVE to a folder on the drive");
    };
    let real_source = std::env::var("REAL_SOURCE").ok();
    let rsync_program = std::env::var("RSYNC").ok();
    let saved = Saved::new("gozler-real-copies");
    for (title, work, files, size, folders) in COPIES {
        if !is_wanted(title) {
            continue;
        }
        let name = format!("gozler-real-copies-{}", std::process::id());
        let scratch = Scratch::new(Path::new(&drive).join(&name));
        let elsewhere =
            (real_source.as_ref()).map(|folder| Scratch::new(Path::new(folder).join(&name)));
        let origin = elsewhere.as_ref().unwrap_or(&scratch);
        let source = origin.0.join("source");
        fs::create_dir(&source).expect("a folder for the files");
        let fake = Fake::start(&program, files, size, folders);
        run(&saved.0, copy(entries(&fake.root), &source));
        drop(fake);
        let mut paths = Vec::new();
        files_in(&source, &source, &mut paths);
        assert_eq!(paths.len() as u64, files, "the copy that fills the source");

        let (mut gozler, mut robocopies, mut rsyncs) = (Vec::new(), Vec::new(), Vec::new());
        let rounds = [Tool::Gozler, Tool::Robocopy].into_iter().cycle();
        let last = rsync_program.is_some().then_some(Tool::Rsync);
        for (turn, tool) in rounds.take(2 * COPY_ROUNDS).chain(last).enumerate() {
            let to = Scratch::new(scratch.0.join(format!("copy-{turn}")));
            let from = match work {
                Work::Copy => source.clone(),
                Work::Move => {
                    let from = origin.0.join(format!("from-{turn}"));
                    fs::create_dir(&from).expect("a folder to move from");
                    run(&saved.0, copy(entries(&source), &from));
                    from
                }
            };
            let timing = timed(|| match tool {
                Tool::Gozler => {
                    let request = match work {
                        Work::Copy => copy(entries(&from), &to.0),
                        Work::Move => move_to(entries(&from), &to.0),
                    };
                    run(&saved.0, request);
                }
                Tool::Robocopy => {
                    let option = matches!(work, Work::Move).then_some("/move");
                    robocopy(&from, &to.0, option);
                }
                Tool::Rsync => {
                    let program = rsync_program.as_deref().expect("its turn needs RSYNC");
                    let option = matches!(work, Work::Move).then_some("--remove-source-files");
                    rsync(program, &from, &to.0, option);
                }
            });
            match tool {
                Tool::Gozler => gozler.push(timing),
                Tool::Robocopy => robocopies.push(timing),
                Tool::Rsync => rsyncs.push(timing),
            }
            assert_eq!(files_below(&to.0), files, "{title}");
            for path in &paths {
                let read = |folder: &Path| fs::read(folder.join(path)).expect("read a file");
                assert!(read(&source) == read(&to.0), "{title}: {path:?} differs");
            }
            if matches!(work, Work::Move) {
                // Robocopy removes the emptied folder itself too.
                let left = if from.exists() { files_below(&from) } else { 0 };
                assert_eq!(left, 0, "{title}: files stayed in {from:?}");
            }
        }
        println!(
            "\n{title:<32} from {} to {}   Seconds (processor busy), in turn",
            origin.0.display(),
            scratch.0.display()
        );
        println!("  {:<30} {}", "Gozler", seconds(&gozler));
        println!("  {:<30} {}", "robocopy /mt:16", seconds(&robocopies));
        if !rsyncs.is_empty() {
            println!("  {:<30} {}", "rsync", seconds(&rsyncs));
        }
    }
}

/// The paths of all entries below `folder`, from `from`.
fn entries_in(folder: &Path, from: &Path, paths: &mut BTreeSet<String>) {
    for entry in fs::read_dir(folder).expect("list a folder") {
        let entry = entry.expect("read an entry");
        let path = entry.path();
        let below = path.strip_prefix(from).expect("below it");
        paths.insert(below.to_string_lossy().into_owned());
        if entry.file_type().expect("its kind").is_dir() {
            entries_in(&path, from, paths);
        }
    }
}

/// Compares each of the folders `INDEXED`, separated by semicolons, on a drive
/// that the installed Gozler indexes, with an empty one, beside robocopy's list
/// of what it would copy. Mirror deletes what a source seems to lack, so an
/// entry that the index lost is a file lost. It only reads: neither program
/// copies anything.
///
/// Only the first program in a folder shows what a listing on the disk costs,
/// because Windows then has the folder in memory, so the two begin in turn.
/// Choose folders that no program has read since the PC started.
#[test]
#[ignore = "needs folders that Gozler indexes, and measures time"]
fn a_comparison_of_an_indexed_folder_shows_every_entry() {
    let sources = std::env::var("INDEXED").expect("set INDEXED to folders");
    let name = format!("gozler-indexed-{}", std::process::id());
    let empty = Scratch::new(std::env::temp_dir().join(name));
    let saved = Saved::new("gozler-indexed");
    let mut differing = Vec::new();
    for (at, source) in sources.split(';').map(Path::new).enumerate() {
        let (mut gozler, mut robocopy) = (Vec::new(), Vec::new());
        let mut previews = Vec::new();
        for turn in at..at + 2 * ROUNDS {
            if turn % 2 == 0 {
                let request = Request::Synchronize {
                    source: source.into(),
                    destination: empty.0.clone(),
                    mirror: true,
                };
                gozler.push(timed(|| previews.push(compare(&saved.0, request))));
            } else {
                robocopy.push(timed(|| {
                    let code = (Command::new("robocopy").args([source, &empty.0]))
                        .args(["/l", "/e", "/mt:16", "/r:0", "/w:0"])
                        .args(["/nfl", "/ndl", "/njh", "/njs", "/np"])
                        .stdout(Stdio::null())
                        .status()
                        .expect("start robocopy")
                        .code();
                    assert!(code.is_some_and(|code| code < 8), "robocopy: {code:?}");
                }));
            }
        }
        let mut on_disk = BTreeSet::new();
        entries_in(source, source, &mut on_disk);
        let first = if at % 2 == 0 { "Gozler" } else { "robocopy" };
        println!(
            "\n{}: {} entries, {first} first",
            source.display(),
            on_disk.len()
        );
        println!("  Gozler                         {}", seconds(&gozler));
        println!("  robocopy /l /mt:16             {}", seconds(&robocopy));
        for preview in previews {
            let added: BTreeSet<String> = (preview.with_action(SyncAction::Add).iter())
                .map(|&at| preview.entry(at).expect("its own index").path.clone())
                .collect();
            let differs = added.symmetric_difference(&on_disk);
            differing.extend(differs.map(|path| source.join(path)));
        }
    }
    assert!(
        differing.is_empty(),
        "{} only on the disk or only in a preview, such as {:?}",
        differing.len(),
        &differing[..differing.len().min(10)],
    );
}
