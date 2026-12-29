//! What the test programs share that run whole operations on a queue.

// Each test program uses some of it.
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gozler_fileops::{
    Comparison, Destination, End, OperationId, Policy, Queue, Request, SpeedSettings, State,
};
use gozler_winfs::{ProcessorTime, processor_time};

/// Runs `request` to its end on a queue of its own, which keeps its operations
/// in the file `saved`.
pub(crate) fn run(saved: &Path, request: Request) {
    run_with(saved, request, SpeedSettings::automatic());
}

/// As [`run`], with `settings`.
pub(crate) fn run_with(saved: &Path, request: Request, settings: SpeedSettings) {
    let (woken, wakes) = mpsc::channel();
    let queue = Queue::new(saved, move || {
        let _ = woken.send(());
    });
    let id = queue.prepare(request, settings);
    finish(&queue, id, &wakes);
}

/// How busy the processors are from a moment on, with every program's work.
pub(crate) struct Busy(ProcessorTime);

impl Busy {
    pub(crate) fn start() -> Busy {
        Busy(processor_time())
    }

    /// The share of the processor time since the start that was busy, from 0
    /// to 100, and 0 when Windows counted no time.
    pub(crate) fn percent(&self) -> u32 {
        let now = processor_time();
        let busy = now.busy.saturating_sub(self.0.busy);
        let share = (busy * 100).checked_div(now.total - self.0.total);
        share.unwrap_or(0).min(100) as u32
    }
}

/// Synchronizes the folder `source` with `destination` as Sync, or Mirror, in
/// the Copy dialog does: at once, without a preview.
pub(crate) fn synchronize(saved: &Path, source: &Path, destination: &Path, mirror: bool) {
    let (woken, wakes) = mpsc::channel();
    let queue = Queue::new(saved, move || {
        let _ = woken.send(());
    });
    let reserved = queue.reserve_id();
    let id = reserved.id();
    // The root of a drive or a share stands in no folder under a name.
    let (folder, name) = match (destination.parent(), destination.file_name()) {
        (Some(folder), Some(name)) => (folder.to_owned(), name.to_owned()),
        _ => (destination.to_owned(), OsString::new()),
    };
    let destination = Destination::Named { folder, name };
    let settings = SpeedSettings::automatic();
    queue.synchronize_reserved(reserved, source.to_owned(), destination, mirror, settings);
    finish(&queue, id, &wakes);
}

/// With `PHASES` set, prints when the operation reached each state, to show
/// which part of a short run takes its time.
fn finish(queue: &Queue, id: OperationId, wakes: &mpsc::Receiver<()>) {
    let began = Instant::now();
    let reached = |state: &str| {
        if std::env::var_os("PHASES").is_some() {
            println!(
                "    {state} after {:.1} ms",
                began.elapsed().as_secs_f64() * 1e3
            );
        }
    };
    loop {
        match queue.operation(id).expect("kept until released").state {
            State::Prepared(_) => {
                reached("prepared");
                queue.submit(id).expect("it is prepared");
            }
            State::Compared(_) => {
                reached("compared");
                queue.synchronize(id).expect("it is compared");
            }
            State::Ended(outcome) => {
                reached("ended");
                assert!(
                    outcome.end == End::Complete && outcome.listed.is_empty(),
                    "the operation did not do all of its work: {outcome:?}"
                );
                return;
            }
            _ => {
                (wakes.recv_timeout(Duration::from_secs(120)))
                    .expect("it moves on within 2 minutes");
            }
        }
    }
}

/// The preview of the synchronization `request`, which changes nothing. Its
/// queue keeps its operations in the file `saved`.
pub(crate) fn compare(saved: &Path, request: Request) -> Arc<Comparison> {
    let (woken, wakes) = mpsc::channel();
    let queue = Queue::new(saved, move || {
        let _ = woken.send(());
    });
    let id = queue.prepare(request, SpeedSettings::automatic());
    loop {
        match queue.operation(id).expect("kept until released").state {
            State::Prepared(_) => queue.submit(id).expect("it is prepared"),
            State::Compared(preview) => {
                return preview.upgrade().expect("the queue holds it");
            }
            State::Ended(outcome) => panic!("the comparison failed: {outcome:?}"),
            _ => {
                (wakes.recv_timeout(Duration::from_secs(120)))
                    .expect("it moves on within 2 minutes");
            }
        }
    }
}

/// The file in the temporary folder in which a test's queues keep their
/// operations. It goes when dropped, with the copy that the queue keeps beside
/// it, also when the test fails.
pub(crate) struct Saved(pub(crate) PathBuf);

impl Saved {
    pub(crate) fn new(name: &str) -> Saved {
        Saved(std::env::temp_dir().join(format!("{name}-{}.json", std::process::id())))
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        for file in [self.0.with_extension("json.bak"), self.0.clone()] {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// How many files stand below `folder`.
pub(crate) fn files_below(folder: &Path) -> u64 {
    (std::fs::read_dir(folder).expect("list a folder"))
        .map(|entry| {
            let entry = entry.expect("read an entry");
            if entry.file_type().expect("its kind").is_dir() {
                files_below(&entry.path())
            } else {
                1
            }
        })
        .sum()
}

/// `path` as the rsync of MSYS2 names it: the drive `G:` is `/g`.
pub(crate) fn msys(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    match path.split_once(':') {
        Some((letter, rest)) => format!("/{}{rest}", letter.to_lowercase()),
        None => path,
    }
}

pub(crate) fn copy(sources: Vec<PathBuf>, destination: &Path) -> Request {
    Request::Copy {
        sources,
        destination: Destination::Folder(destination.to_owned()),
        policy: Policy::default(),
        left_out: Vec::new(),
    }
}

pub(crate) fn move_to(sources: Vec<PathBuf>, destination: &Path) -> Request {
    Request::Move {
        sources,
        destination: Destination::Folder(destination.to_owned()),
        policy: Policy::default(),
        left_out: Vec::new(),
    }
}
