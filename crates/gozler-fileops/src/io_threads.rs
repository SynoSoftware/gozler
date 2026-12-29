//! The threads of a running operation, so that a cancel ends a call
//! blocked on a share that stopped answering, as `gozler_winfs`'s
//! `cancel_synchronous_io` does for gozler's other blocked calls. The call
//! then fails with `ERROR_OPERATION_ABORTED`, which the cancelled run does
//! not list.

use std::sync::Mutex;

use gozler_winfs::{ThreadIoHandle, cancel_synchronous_io, current_thread_io_handle};

#[derive(Debug, Default)]
pub(crate) struct IoThreads(Mutex<Vec<ThreadIoHandle>>);

impl IoThreads {
    /// Registers the calling thread until the returned guard drops. A thread
    /// whose handle cannot be read runs unregistered, and a cancel then
    /// waits for its call. A thread that has entered already stays registered
    /// once, until its first guard drops: a second [`cancel_synchronous_io`]
    /// would end the call that cleans up after the first.
    pub(crate) fn enter(&self) -> Entered<'_> {
        let mut threads = self.0.lock().expect("no worker panics");
        let thread = (current_thread_io_handle().ok())
            .filter(|thread| threads.iter().all(|one| one.thread_id != thread.thread_id));
        let id = thread.as_ref().map(|thread| thread.thread_id);
        threads.extend(thread);
        Entered { threads: self, id }
    }

    /// Ends the synchronous call each registered thread is blocked in.
    pub(crate) fn cancel(&self) {
        for thread in self.0.lock().expect("no worker panics").iter() {
            let _ = cancel_synchronous_io(thread);
        }
    }
}

pub(crate) struct Entered<'a> {
    threads: &'a IoThreads,
    id: Option<u32>,
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let mut threads = self.threads.0.lock().expect("no worker panics");
            threads.retain(|thread| thread.thread_id != id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread that stands here twice gets two cancels for one press. One
    /// that leaves with its second guard gets none, and Cancel then waits for
    /// the drive.
    #[test]
    fn a_thread_that_enters_twice_is_registered_once_until_its_first_guard_drops() {
        let threads = IoThreads::default();
        let registered = || threads.0.lock().expect("no test thread panics").len();
        let first = threads.enter();
        let second = threads.enter();
        assert_eq!(registered(), 1);
        drop(second);
        assert_eq!(registered(), 1);
        drop(first);
        assert_eq!(registered(), 0);
    }
}
