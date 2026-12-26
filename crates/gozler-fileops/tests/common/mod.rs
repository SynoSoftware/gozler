//! What the tests share that count the file system calls of an operation with
//! [`gozler_winfs::own_process_calls`].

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
