//! Copies and moves 10,000 small files, and a few large ones, between fake
//! drives, copies fewer of both to a fake hard disk, and synchronizes two
//! drives that hold the same files, and shows for
//! each the file system calls in total, the calls per second and the files per
//! second, beside those of other programs. It fails when a case needs more
//! calls, or when Gozler is slower than robocopy. The calls per second
//! alone would not show more calls: a drive at its limit does the same number
//! each second, and the copy takes longer.
//!
//! FakeDrive holds no data and has a speed that the test sets, so nothing is
//! written to a disk and the disk of the PC does not count. Set `FAKEDRIVE` to
//! its `fakedrive.exe` and run the ignored test of the `fake_drives.exe` that
//! `check.ps1 -Programs` brings. Set `RSYNC` to the `rsync.exe` of MSYS2 to see
//! that program beside robocopy, and `CASE` to parts of the names of the cases
//! to run, with `;` between them.
#![cfg(windows)]

mod common;

use std::ffi::c_void;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr;
use std::time::{Duration, Instant};

use gozler_fileops::{Engine, Request, SpeedSettings};
use gozler_winfs::{own_process_calls, own_process_cycles, process_cycles};

use common::{Busy, Saved, copy, files_below, move_to, msys, run_with, synchronize};

const SMALL: u64 = 10_000;
const LARGE: u64 = 20;
/// Gozler and robocopy run each case this many times, in turn, because one
/// run of less than a second says little.
const ROUNDS: usize = 3;

/// How many times robocopy's time, measured in the same run, Gozler may take.
/// The engine before took 5 times as long to copy the small files to a server.
const SLOWEST: f64 = 1.5;

/// What a case does with the files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Copy,
    Move,
    /// Brings a destination in step that holds every file already.
    Synchronize,
    /// Brings a destination in step that lacks 1 file in 100 and holds an
    /// older version of 1 in 100.
    Update,
    /// As `Synchronize`, and deletes this many files that only the destination
    /// holds.
    Mirror(u64),
}

struct Case {
    name: &'static str,
    files: u64,
    size: &'static str,
    /// The disk that gets them, as FakeDrive takes it.
    disk: &'static str,
    /// It is a share of a server.
    share: bool,
    work: Work,
    /// Gozler runs it with its own ring too.
    ring: bool,
    /// The calls and the time of all files together with the engine of commit
    /// a734751, from before the search for the best number of files at the same
    /// time, measured on the owner's PC. That engine took a fake drive for a hard
    /// disk, and was told here that it is an SSD, as Windows tells of a real one.
    /// `None` for a case that was not measured then.
    before: Option<(u64, Duration)>,
    /// The most calls that are allowed: hardly more than the engine makes now.
    /// Large files are copied in more and smaller pieces than before, which is
    /// faster. A fake drive is a program's, whose files a move does not hold open,
    /// so a move makes 6 more for each file here than from a real disk.
    most: u64,
}

const CASES: [Case; 10] = [
    Case {
        name: "Copy small files to an SSD",
        files: SMALL,
        size: "1K-4K",
        disk: "ssd",
        share: false,
        work: Work::Copy,
        ring: false,
        before: Some((242_033, Duration::from_millis(3_440))),
        most: 242_150,
    },
    Case {
        name: "Copy small files to a server",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        work: Work::Copy,
        ring: false,
        before: Some((241_729, Duration::from_millis(25_510))),
        most: 241_850,
    },
    Case {
        name: "Move small files to an SSD",
        files: SMALL,
        size: "1K-4K",
        disk: "ssd",
        share: false,
        work: Work::Move,
        ring: false,
        before: Some((392_338, Duration::from_millis(4_870))),
        most: 362_450,
    },
    Case {
        name: "Move small files to a server",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        work: Work::Move,
        ring: false,
        before: Some((392_035, Duration::from_millis(29_290))),
        most: 362_150,
    },
    Case {
        name: "Copy large files to an SSD",
        files: LARGE,
        size: "64M",
        disk: "ssd",
        share: false,
        work: Work::Copy,
        ring: true,
        before: Some((696, Duration::from_millis(5_500))),
        most: 2_100,
    },
    // A fake hard disk does 100 operations a second, so it gets few files.
    Case {
        name: "Copy small files to a hard disk",
        files: 300,
        size: "1K-64K",
        disk: "hdd",
        share: false,
        work: Work::Copy,
        ring: false,
        before: None,
        most: 7_550,
    },
    Case {
        name: "Copy large files to a hard disk",
        files: 6,
        size: "64M",
        disk: "hdd",
        share: false,
        work: Work::Copy,
        ring: true,
        before: None,
        most: 800,
    },
    Case {
        name: "Synchronize with a server, nothing changed",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        work: Work::Synchronize,
        ring: false,
        before: None,
        most: 1_400,
    },
    Case {
        name: "Synchronize with a server, 200 files to copy",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        work: Work::Update,
        ring: false,
        before: None,
        most: 8_800,
    },
    Case {
        name: "Mirror to a server, 200 extra files",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        work: Work::Mirror(200),
        ring: false,
        before: None,
        most: 2_950,
    },
];

/// The fake drives of one case, which end with it.
struct Fakes {
    process: Child,
    from: PathBuf,
    to: PathBuf,
}

impl Fakes {
    fn start(program: &str, case: &Case) -> Fakes {
        let mut free = ('G'..='X').map(|letter| format!("{letter}:"));
        let mut letter = || {
            free.find(|drive| !PathBuf::from(format!(r"{drive}\")).exists())
                .expect("a free drive letter")
        };
        let from = letter();
        let to = if case.share {
            r"\\gozler-test\in".to_owned()
        } else {
            letter()
        };
        let mut command = Command::new(program);
        (command.args(["disk", "type=nvme", &from]))
            .arg(format!("files={}", case.files))
            .arg(format!("size={}", case.size))
            .arg(format!("folders={}", case.files.div_ceil(100)))
            .args(["disk", &format!("type={}", case.disk), &to]);
        match case.work {
            Work::Copy | Work::Move => {}
            Work::Synchronize => _ = command.arg(format!("like={from}")),
            Work::Update => {
                _ = command.args([&format!("like={from}"), "missing=1%", "outdated=1%"]);
            }
            Work::Mirror(extras) => {
                _ = command.args([format!("like={from}"), format!("files={extras}")]);
            }
        }
        let mut process = command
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
        let fakes = Fakes {
            process,
            from: PathBuf::from(format!(r"{from}\")),
            to: PathBuf::from(format!(r"{to}\")),
        };
        assert!(is_ready, "FakeDrive did not start");
        fakes
    }

    /// Whether every file arrived whole.
    fn are_right(mut self) -> bool {
        let mut input = self.process.stdin.take().expect("piped");
        writeln!(input, "quit").expect("FakeDrive still runs");
        self.process.wait().expect("it ends").success()
    }
}

impl Drop for Fakes {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Counts the calls of a program and of the programs that it starts, as rsync
/// starts itself.
struct Job(OwnedHandle);

impl Job {
    fn of(child: &Child) -> Job {
        unsafe extern "system" {
            fn CreateJobObjectW(security: *const c_void, name: *const u16) -> RawHandle;
            fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        }
        // SAFETY: without a name and security attributes both are null; the
        // new handle is owned here alone, and the child's is live.
        let (job, assigned) = unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            assert!(!job.is_null(), "create a job");
            let assigned = AssignProcessToJobObject(job, child.as_raw_handle());
            (Job(OwnedHandle::from_raw_handle(job)), assigned)
        };
        assert_ne!(assigned, 0, "the program still runs");
        job
    }

    fn calls(&self) -> u64 {
        /// `JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION`.
        #[repr(C)]
        #[derive(Default)]
        struct Accounting {
            times: [i64; 4],
            counts: [u32; 4],
            reads: u64,
            writes: u64,
            others: u64,
            bytes: [u64; 3],
        }
        const BASIC_AND_IO: i32 = 8;
        unsafe extern "system" {
            fn QueryInformationJobObject(
                job: RawHandle,
                class: i32,
                information: *mut Accounting,
                size: u32,
                written: *mut u32,
            ) -> i32;
        }
        let mut accounting = Accounting::default();
        let size = size_of::<Accounting>() as u32;
        // SAFETY: the handle is live, and `accounting` is a live local of
        // `size` bytes with the layout of this class.
        let read = unsafe {
            let job = self.0.as_raw_handle();
            QueryInformationJobObject(job, BASIC_AND_IO, &mut accounting, size, ptr::null_mut())
        };
        assert_ne!(read, 0, "Windows counts for a job");
        accounting.reads + accounting.writes + accounting.others
    }
}

/// What copies or moves the files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Gozler(SpeedSettings),
    /// Gozler's Sync or Mirror as the Copy dialog starts it: at once, without
    /// the comparison that `Gozler` shows the person first.
    AtOnce,
    Robocopy,
    /// Of MSYS2, whose name for the drive `G:` is `/g/`.
    Rsync,
}

impl Tool {
    /// Starts another program on `case`; `None` for Gozler, which runs here.
    fn command(self, case: &Case, fakes: &Fakes) -> Option<Command> {
        let mut command;
        match self {
            Tool::Gozler(_) | Tool::AtOnce => return None,
            Tool::Robocopy => {
                command = Command::new("robocopy");
                (command.args([&fakes.from, &fakes.to]))
                    .args(["/e", "/mt:16", "/r:0", "/w:0"])
                    .args(["/nfl", "/ndl", "/njh", "/njs", "/np"])
                    .args(match case.work {
                        Work::Copy | Work::Synchronize | Work::Update => None,
                        Work::Move => Some("/move"),
                        Work::Mirror(_) => Some("/purge"),
                    });
            }
            Tool::Rsync => {
                command = Command::new(std::env::var("RSYNC").unwrap_or_default());
                (command.args(["-rt", "--whole-file"]))
                    .args(match case.work {
                        Work::Copy | Work::Synchronize | Work::Update => None,
                        Work::Move => Some("--remove-source-files"),
                        Work::Mirror(_) => Some("--delete"),
                    })
                    .args([msys(&fakes.from), msys(&fakes.to)]);
            }
        }
        command.stdout(Stdio::null());
        Some(command)
    }
}

/// What one run of a tool took.
struct Run {
    calls: u64,
    time: Duration,
    cycles: u64,
    /// The share of the processor time that was busy, in percent; `None` when
    /// it was not measured.
    busy: Option<u32>,
}

/// Runs `tool` once on `case`. The cycles are those of Gozler's process or of
/// the program that was started, not of the programs that it starts, and they
/// do not grow when other work keeps the processor busy, as the time does. The
/// busy share counts every program, so it shows that other work. Gozler's queue
/// keeps its operations in `saved`.
fn measure(program: &str, case: &Case, tool: Tool, saved: &Path) -> Run {
    let fakes = Fakes::start(program, case);
    let measured = if let Some(mut command) = tool.command(case, &fakes) {
        let (load, began) = (Busy::start(), Instant::now());
        let mut child = command.spawn().expect("start the program");
        let job = Job::of(&child);
        let code = child.wait().expect("it ends").code();
        let time = began.elapsed();
        let busy = Some(load.percent());
        let cycles = process_cycles(child.as_handle()).expect("the program's handle is open");
        // Robocopy's codes below 8 all mean that every file was copied.
        let most = if tool == Tool::Robocopy { 7 } else { 0 };
        assert!(
            code.is_some_and(|code| code <= most),
            "{}: {code:?}",
            case.name
        );
        Run {
            calls: job.calls(),
            time,
            cycles,
            busy,
        }
    } else {
        let sources = || {
            (std::fs::read_dir(&fakes.from).expect("list the source"))
                .map(|entry| entry.expect("read an entry").path())
                .collect()
        };
        let request = match case.work {
            Work::Copy => copy(sources(), &fakes.to),
            Work::Move => move_to(sources(), &fakes.to),
            Work::Synchronize | Work::Update | Work::Mirror(_) => Request::Synchronize {
                source: fakes.from.clone(),
                destination: fakes.to.clone(),
                mirror: matches!(case.work, Work::Mirror(_)),
            },
        };
        let (load, began) = (Busy::start(), Instant::now());
        let before = own_process_calls();
        let cycles = own_process_cycles();
        match tool {
            Tool::Gozler(settings) => run_with(saved, request, settings),
            Tool::AtOnce => {
                let mirror = matches!(case.work, Work::Mirror(_));
                synchronize(saved, &fakes.from, &fakes.to, mirror);
            }
            Tool::Robocopy | Tool::Rsync => unreachable!("every other tool is a program"),
        }
        let measured = Run {
            calls: own_process_calls() - before,
            time: began.elapsed(),
            cycles: own_process_cycles() - cycles,
            busy: Some(load.percent()),
        };
        // The next run starts with no operation of this one.
        let _ = std::fs::remove_file(saved);
        measured
    };
    if matches!(case.work, Work::Mirror(_)) {
        let left = files_below(&fakes.to);
        assert_eq!(left, case.files, "{}: the extra files stayed", case.name);
    }
    assert!(
        fakes.are_right(),
        "{}: a file is wrong or missing",
        case.name
    );
    measured
}

#[test]
#[ignore = "needs FakeDrive, and measures time"]
fn no_change_slows_a_copy_between_fake_drives() {
    let Ok(program) = std::env::var("FAKEDRIVE") else {
        panic!("set FAKEDRIVE to the path of fakedrive.exe");
    };
    let has_rsync = std::env::var_os("RSYNC").is_some();
    let saved = Saved::new("gozler-fake");
    let mut slower = String::new();
    // Prints and returns the fewest calls and the shortest time of `runs`: a
    // program that holds a file for a moment only adds calls and time.
    let row = |name: &str, files: u64, runs: &[Run]| {
        let total = runs.iter().map(|run| run.calls).min().expect("a run");
        let time = runs.iter().map(|run| run.time).min().expect("a run");
        let cycles = runs.iter().map(|run| run.cycles).min().expect("a run");
        let seconds = time.as_secs_f64();
        let each: Vec<_> = (runs.iter())
            .map(|run| format!("{:.2}", run.time.as_secs_f64()))
            .collect();
        let lowest = runs.iter().filter_map(|run| run.busy).min();
        let highest = runs.iter().filter_map(|run| run.busy).max();
        let busy = match (lowest, highest) {
            (Some(lowest), Some(highest)) => format!("{lowest}-{highest}"),
            _ => "-".to_owned(),
        };
        println!(
            "  {name:<22} {total:>9} {:>9.1} {:>9.0} {:>9.0} {:>9.2} {seconds:>8.2} {busy:>7}  {}",
            total as f64 / files as f64,
            total as f64 / seconds,
            files as f64 / seconds,
            cycles as f64 / 1e9,
            each.join(", "),
        );
        (total, time)
    };
    let wanted = std::env::var("CASE").unwrap_or_default();
    let is_wanted = |case: &&Case| wanted.split(';').any(|part| case.name.contains(part));
    for case in CASES.iter().filter(is_wanted) {
        println!(
            "\n{:<24} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>7}  Each run",
            case.name, "Calls", "Per file", "Calls/s", "Files/s", "G cycles", "Seconds", "Busy %"
        );
        if let Some((calls, time)) = case.before {
            // Its cycles and its busy share were not measured.
            let before = Run {
                calls,
                time,
                cycles: 0,
                busy: None,
            };
            row("Gozler before", case.files, &[before]);
        }
        let automatic = Tool::Gozler(SpeedSettings::automatic());
        let ringed = Tool::Gozler(SpeedSettings {
            hard_disk: Engine::Ring,
            large_between_ssds: Engine::Ring,
            ..SpeedSettings::automatic()
        });
        let synchronizes = matches!(
            case.work,
            Work::Synchronize | Work::Update | Work::Mirror(_)
        );
        let (mut gozler, mut ring, mut robocopy) = (Vec::new(), Vec::new(), Vec::new());
        let mut at_once = Vec::new();
        for _ in 0..ROUNDS {
            gozler.push(measure(&program, case, automatic, &saved.0));
            if case.ring {
                ring.push(measure(&program, case, ringed, &saved.0));
            }
            if synchronizes {
                at_once.push(measure(&program, case, Tool::AtOnce, &saved.0));
            }
            robocopy.push(measure(&program, case, Tool::Robocopy, &saved.0));
        }
        let (total, time) = row("Gozler now", case.files, &gozler);
        if case.ring {
            row("Gozler, ring", case.files, &ring);
        }
        if synchronizes {
            row("Gozler, at once", case.files, &at_once);
        }
        let (_, fastest) = row("robocopy /mt:16", case.files, &robocopy);
        if has_rsync {
            let rsync = measure(&program, case, Tool::Rsync, &saved.0);
            row("rsync", case.files, &[rsync]);
        }
        if robocopy.iter().all(|run| run.time < time) {
            slower += &format!("{}: every run is slower than robocopy's.\n", case.name);
        }
        let times = time.as_secs_f64() / fastest.as_secs_f64();
        if times > SLOWEST {
            slower += &format!(
                "{}: {times:.1} times as long as robocopy. At most {SLOWEST} times is allowed.\n",
                case.name
            );
        }
        if total > case.most {
            slower += &format!(
                "{}: {total} calls for {} files. At most {} are allowed.\n",
                case.name, case.files, case.most
            );
        }
    }
    assert!(slower.is_empty(), "\n\n{slower}");
}
