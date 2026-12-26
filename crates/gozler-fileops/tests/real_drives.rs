//! Synchronizes and mirrors two folders of small files on a real drive, such
//! as a share of a NAS, in turn with other programs, and shows the time of
//! each run. It fails when a run leaves an extra file or loses one.
//!
//! A drive of FakeDrive offers the files, so the disk of the PC gets none. The
//! real drive gets them, of 64 bytes each, in a folder of this test's own,
//! which is removed at the end. Set `FAKEDRIVE` to `fakedrive.exe` and
//! `REAL_DRIVE` to a folder on the drive, and run
//! `pwsh ./build.ps1 -Timing real_drives` once the cases of `fake_drives`
//! pass. Set `RSYNC` to the `rsync.exe` of MSYS2 to see that program too.
#![cfg(windows)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gozler_fileops::Request;

use common::{Saved, copy, files_below, msys, run};

/// Few for each folder: the folders set the time of a synchronization, and
/// the files only that of filling the drive.
const FILES: u64 = 1_600;
const FOLDERS: u64 = 400;
/// The files that a case removes from a destination, or adds to it, before
/// each run.
const CHANGED: usize = 200;
/// Gozler and robocopy run each case this many times, in turn.
const ROUNDS: usize = 5;

/// The fake drive that offers the files, which ends when dropped.
struct Fake {
    process: Child,
    root: PathBuf,
}

impl Fake {
    fn start(program: &str) -> Fake {
        let drive = ('G'..='X')
            .map(|letter| format!("{letter}:"))
            .find(|drive| !Path::new(&format!(r"{drive}\")).exists())
            .expect("a free drive letter");
        let mut process = Command::new(program)
            .args(["disk", "type=nvme", &drive, "size=64"])
            .args([format!("files={FILES}"), format!("folders={FOLDERS}")])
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
fn delete_alone(files: &[PathBuf], threads: usize) -> Duration {
    let began = Instant::now();
    std::thread::scope(|scope| {
        for share in files.chunks(files.len().div_ceil(threads)) {
            scope.spawn(move || {
                for file in share {
                    fs::remove_file(file).expect("delete a file");
                }
            });
        }
    });
    began.elapsed()
}

fn seconds(times: &[Duration]) -> String {
    let each: Vec<_> = (times.iter())
        .map(|time| format!("{:.2}", time.as_secs_f64()))
        .collect();
    each.join(", ")
}

#[test]
#[ignore = "needs FakeDrive and a folder on a real drive, and measures time"]
fn a_synchronization_leaves_the_right_files_on_real_drives() {
    let (Ok(program), Ok(drive)) = (std::env::var("FAKEDRIVE"), std::env::var("REAL_DRIVE")) else {
        panic!("set FAKEDRIVE to fakedrive.exe, and REAL_DRIVE to a folder on the drive");
    };
    let rsync = std::env::var("RSYNC").ok();
    let fake = Fake::start(&program);
    let name = format!("gozler-real-drives-{}", std::process::id());
    let scratch = Scratch::new(Path::new(&drive).join(&name));
    let saved = Saved::new("gozler-real-drives");
    let entries: Vec<PathBuf> = (fs::read_dir(&fake.root).expect("list the fake drive"))
        .map(|entry| entry.expect("read an entry").path())
        .collect();
    // The source and each tool's destination get the same files.
    let filled = |folder: &str| {
        let to = scratch.0.join(folder);
        fs::create_dir(&to).expect("a folder for the files");
        run(&saved.0, copy(entries.clone(), &to));
        assert_eq!(files_below(&to), FILES, "the copy that fills {folder}");
        to
    };
    let source = filled("source");
    let tools = [
        Some(("Gozler", Tool::Gozler, "gozler")),
        Some(("robocopy /mt:16", Tool::Robocopy, "robocopy")),
        rsync.is_some().then_some(("rsync", Tool::Rsync, "rsync")),
    ];
    let destinations: Vec<_> = (tools.into_iter().flatten())
        .map(|(label, tool, folder)| (label, tool, filled(folder)))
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
    let synchronize = |tool: Tool, to: &Path, mirror: bool| -> Duration {
        let began = Instant::now();
        match tool {
            Tool::Gozler => run(
                &saved.0,
                Request::Synchronize {
                    source: source.clone(),
                    destination: to.to_owned(),
                    mirror,
                },
            ),
            Tool::Robocopy => {
                let code = (Command::new("robocopy").args([source.as_path(), to]))
                    .args(["/e", "/mt:16", "/r:0", "/w:0"])
                    .args(["/nfl", "/ndl", "/njh", "/njs", "/np"])
                    .args(mirror.then_some("/purge"))
                    .stdout(Stdio::null())
                    .status()
                    .expect("start robocopy")
                    .code();
                // A code from 8 says that a file failed.
                assert!(code.is_some_and(|code| code < 8), "robocopy: {code:?}");
            }
            Tool::Rsync => {
                // The slash at its end makes rsync take what the source holds.
                let from = format!("{}/", msys(&source));
                let status = Command::new(rsync.as_deref().expect("its row needs RSYNC"))
                    .args(["-rt", "--whole-file"])
                    .args(mirror.then_some("--delete"))
                    .args([from, msys(to)])
                    .stdout(Stdio::null())
                    .status()
                    .expect("start rsync");
                assert!(status.success(), "rsync: {status}");
            }
        }
        began.elapsed()
    };

    let cases = [
        ("Synchronize, nothing changed", Case::Unchanged),
        ("Synchronize, 200 files to copy", Case::Missing),
        ("Mirror, 200 extra files", Case::Extras),
    ];
    for (title, case) in cases {
        let mirror = matches!(case, Case::Extras);
        let mut times = vec![Vec::new(); destinations.len()];
        for round in 0..ROUNDS {
            for ((_, tool, to), times) in destinations.iter().zip(&mut times) {
                // rsync takes many times as long, so one run shows it.
                if matches!(tool, Tool::Rsync) && round > 0 {
                    continue;
                }
                prepare(case, to);
                times.push(synchronize(*tool, to, mirror));
                assert_eq!(files_below(to), FILES, "{title}: the files of {to:?}");
            }
        }
        println!("\n{title:<32} Seconds, in turn");
        for ((label, ..), times) in destinations.iter().zip(&times) {
            println!("  {label:<30} {}", seconds(times));
        }
    }
    for threads in [1, 16] {
        let times: Vec<_> = (0..ROUNDS)
            .map(|_| delete_alone(&prepare(Case::Extras, &destinations[0].2), threads))
            .collect();
        let label = format!("delete alone, {threads} at once");
        println!("  {label:<30} {}", seconds(&times));
    }
}
