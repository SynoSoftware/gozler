//! What the test programs share that run whole operations on a queue.

// Each test program uses some of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use gozler_fileops::{Destination, End, Policy, Queue, Request, SpeedSettings, State};

/// Runs `request` to its end on a queue of its own, which keeps its operations
/// in the file `saved`.
pub(crate) fn run(saved: &Path, request: Request) {
    let (woken, wakes) = mpsc::channel();
    let queue = Queue::new(saved, move || {
        let _ = woken.send(());
    });
    let id = queue.prepare(request, SpeedSettings::automatic());
    loop {
        match queue.operation(id).expect("kept until released").state {
            State::Prepared(_) => queue.submit(id).expect("it is prepared"),
            State::Compared(_) => queue.synchronize(id).expect("it is compared"),
            State::Ended(outcome) => {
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
