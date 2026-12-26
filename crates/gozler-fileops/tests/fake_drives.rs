//! Copies and moves 10,000 small files, and a few large ones, between fake
//! drives, and shows for each the file system calls in total, the calls per
//! second and the files per second, beside those of other programs. It fails
//! when the small files together need more calls, or when Gozler is much slower
//! than robocopy. The calls per second alone would not show more calls: a drive
//! at its limit does the same number each second, and the copy takes longer.
//!
//! FakeDrive holds no data and has a speed that the test sets, so nothing is
//! written to a disk and the disk of the PC does not count. Set `FAKEDRIVE` to
//! its `fakedrive.exe` and run `pwsh ./build.ps1 -Timing fake_drives`. Set `RSYNC`
//! to the `rsync.exe` of MSYS2 to see that program beside robocopy.
#![cfg(windows)]

mod common;

use std::ffi::c_void;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr;
use std::time::{Duration, Instant};

use gozler_winfs::own_process_calls;

use common::{copy, move_to, run};

const SMALL: u64 = 10_000;
const LARGE: u64 = 20;

/// How many times robocopy's time, measured in the same run, Gozler may take.
/// The engine before took 5 times as long to copy the small files to a server.
const SLOWEST: f64 = 1.5;

struct Case {
    name: &'static str,
    files: u64,
    size: &'static str,
    /// The disk that gets them, as FakeDrive takes it.
    disk: &'static str,
    /// It is a share of a server.
    share: bool,
    moves: bool,
    /// The calls and the time of all files together with the engine of commit
    /// a734751, from before the search for the best number of files at the same
    /// time, measured on the owner's PC. That engine took a fake drive for a hard
    /// disk, and was told here that it is an SSD, as Windows tells of a real one.
    before: (u64, Duration),
    /// The most calls that are allowed: hardly more than the engine makes now.
    /// Large files are copied in more and smaller pieces than before, which is
    /// faster. A fake drive is a program's, whose files a move does not hold open,
    /// so a move makes 6 more for each file here than from a real disk.
    most: u64,
}

const CASES: [Case; 5] = [
    Case {
        name: "Copy small files to an SSD",
        files: SMALL,
        size: "1K-4K",
        disk: "ssd",
        share: false,
        moves: false,
        before: (242_033, Duration::from_millis(3_440)),
        most: 242_150,
    },
    Case {
        name: "Copy small files to a server",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        moves: false,
        before: (241_729, Duration::from_millis(25_510)),
        most: 241_850,
    },
    Case {
        name: "Move small files to an SSD",
        files: SMALL,
        size: "1K-4K",
        disk: "ssd",
        share: false,
        moves: true,
        before: (392_338, Duration::from_millis(4_870)),
        most: 362_450,
    },
    Case {
        name: "Move small files to a server",
        files: SMALL,
        size: "1K-4K",
        disk: "network",
        share: true,
        moves: true,
        before: (392_035, Duration::from_millis(29_290)),
        most: 362_150,
    },
    Case {
        name: "Copy large files to an SSD",
        files: LARGE,
        size: "64M",
        disk: "ssd",
        share: false,
        moves: false,
        before: (696, Duration::from_millis(5_500)),
        most: 2_100,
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
        let mut process = Command::new(program)
            .args(["disk", "type=nvme", &from])
            .arg(format!("files={}", case.files))
            .arg(format!("size={}", case.size))
            .arg(format!("folders={}", case.files.div_ceil(100)))
            .args(["disk", &format!("type={}", case.disk), &to])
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
    Gozler,
    Robocopy,
    /// Of MSYS2, whose name for the drive `G:` is `/g/`.
    Rsync,
}

impl Tool {
    /// Starts another program on `case`; `None` for Gozler, which runs here.
    fn command(self, case: &Case, fakes: &Fakes) -> Option<Command> {
        let mut command;
        match self {
            Tool::Gozler => return None,
            Tool::Robocopy => {
                command = Command::new("robocopy");
                (command.args([&fakes.from, &fakes.to]))
                    .args(["/e", "/mt:16", "/r:0", "/w:0"])
                    .args(["/nfl", "/ndl", "/njh", "/njs", "/np"])
                    .args(case.moves.then_some("/move"));
            }
            Tool::Rsync => {
                let unix = |path: &Path| {
                    let path = path.to_string_lossy().replace('\\', "/");
                    match path.split_once(':') {
                        Some((letter, rest)) => format!("/{}{rest}", letter.to_lowercase()),
                        None => path,
                    }
                };
                command = Command::new(std::env::var("RSYNC").unwrap_or_default());
                (command.args(["-rt", "--whole-file"]))
                    .args(case.moves.then_some("--remove-source-files"))
                    .args([unix(&fakes.from), unix(&fakes.to)]);
            }
        }
        command.stdout(Stdio::null());
        Some(command)
    }
}

/// The calls and the time of one run of `tool` on `case`.
fn measure(program: &str, case: &Case, tool: Tool) -> (u64, Duration) {
    let fakes = Fakes::start(program, case);
    let measured = if let Some(mut command) = tool.command(case, &fakes) {
        let began = Instant::now();
        let mut child = command.spawn().expect("start the program");
        let job = Job::of(&child);
        let code = child.wait().expect("it ends").code();
        let time = began.elapsed();
        // Robocopy's codes below 8 all mean that every file was copied.
        let most = if tool == Tool::Robocopy { 7 } else { 0 };
        assert!(
            code.is_some_and(|code| code <= most),
            "{}: {code:?}",
            case.name
        );
        (job.calls(), time)
    } else {
        let saved = std::env::temp_dir().join(format!("gozler-fake-{}.json", std::process::id()));
        let sources = (std::fs::read_dir(&fakes.from).expect("list the source"))
            .map(|entry| entry.expect("read an entry").path())
            .collect();
        let request = if case.moves {
            move_to(sources, &fakes.to)
        } else {
            copy(sources, &fakes.to)
        };
        let (began, before) = (Instant::now(), own_process_calls());
        run(&saved, request);
        let measured = (own_process_calls() - before, began.elapsed());
        let _ = std::fs::remove_file(saved);
        measured
    };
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
    let mut slower = String::new();
    let row = |name: &str, files: u64, total: u64, time: Duration| {
        let seconds = time.as_secs_f64();
        println!(
            "  {name:<22} {total:>9} {:>9.1} {:>9.0} {:>9.0} {seconds:>8.2}",
            total as f64 / files as f64,
            total as f64 / seconds,
            files as f64 / seconds,
        );
    };
    for case in &CASES {
        println!(
            "\n{:<24} {:>9} {:>9} {:>9} {:>9} {:>8}",
            case.name, "Calls", "Per file", "Calls/s", "Files/s", "Seconds"
        );
        row("Gozler before", case.files, case.before.0, case.before.1);
        // A program that holds a file for a moment only adds calls and time.
        let [one, other] = [(); 2].map(|()| measure(&program, case, Tool::Gozler));
        let (total, time) = (one.0.min(other.0), one.1.min(other.1));
        row("Gozler now", case.files, total, time);
        let (calls, robocopy) = measure(&program, case, Tool::Robocopy);
        row("robocopy /mt:16", case.files, calls, robocopy);
        if has_rsync {
            let (calls, time) = measure(&program, case, Tool::Rsync);
            row("rsync", case.files, calls, time);
        }
        let times = time.as_secs_f64() / robocopy.as_secs_f64();
        if times > SLOWEST {
            slower += &format!(
                "{}: {times:.1} times as long as robocopy. At most {SLOWEST} times is allowed.\n",
                case.name
            );
        }
        if total > case.most {
            slower += &format!(
                "{}: {total} calls for {} files. Before it was {}, and at most {} are \
                 allowed.\n",
                case.name, case.files, case.before.0, case.most
            );
        }
    }
    assert!(slower.is_empty(), "\n\n{slower}");
}
