//! The work queue that a walk's workers share: the delete's, and the copy's
//! with its lane for large files.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::{Condvar, Mutex};

/// Which threads take an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Workers,
    /// The one thread that copies large files one at a time.
    Large,
}

pub(crate) struct Pool<'a, W> {
    pending: Mutex<Pending<W>>,
    /// One per lane, so a push wakes one thread that can take it.
    workers_ready: Condvar,
    large_ready: Condvar,
    /// Whether the walk stops: cancelled, or a full disk.
    stopped: &'a (dyn Fn() -> bool + Sync),
}

struct Pending<W> {
    /// The workers' items that wait behind none: [`Pool::push_first`] and
    /// [`Pool::promote`] put them here.
    first: Vec<W>,
    workers: Vec<W>,
    /// The large files, the biggest taken first.
    large: BinaryHeap<Ranked<W>>,
    /// Threads holding an item.
    busy: usize,
}

/// A large item ordered by its size alone.
struct Ranked<W> {
    size: u64,
    item: W,
}

impl<W> PartialEq for Ranked<W> {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size
    }
}

impl<W> Eq for Ranked<W> {}

impl<W> PartialOrd for Ranked<W> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<W> Ord for Ranked<W> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.size.cmp(&other.size)
    }
}

impl<'a, W> Pool<'a, W> {
    pub(crate) fn new(items: Vec<W>, stopped: &'a (dyn Fn() -> bool + Sync)) -> Self {
        Pool {
            pending: Mutex::new(Pending {
                first: Vec::new(),
                workers: items,
                large: BinaryHeap::new(),
                busy: 0,
            }),
            workers_ready: Condvar::new(),
            large_ready: Condvar::new(),
            stopped,
        }
    }

    /// The next item of `lane`: for the workers, the first items before the
    /// others, each the latest queued first, so the walk goes deep before it
    /// goes wide and fewer folders are in flight; for the large lane, the
    /// biggest. `None` when the walk is done or stopped. Call
    /// [`Pool::finish`] when the item is done.
    pub(crate) fn next(&self, lane: Lane) -> Option<W> {
        let mut pending = self.pending.lock().expect("no worker panics");
        loop {
            let done = pending.first.is_empty()
                && pending.workers.is_empty()
                && pending.large.is_empty()
                && pending.busy == 0;
            if (self.stopped)() || done {
                self.wake_all();
                return None;
            }
            let item = match lane {
                Lane::Workers => pending.first.pop().or_else(|| pending.workers.pop()),
                Lane::Large => pending.large.pop().map(|ranked| ranked.item),
            };
            if let Some(item) = item {
                pending.busy += 1;
                return Some(item);
            }
            let ready = match lane {
                Lane::Workers => &self.workers_ready,
                Lane::Large => &self.large_ready,
            };
            pending = ready.wait(pending).expect("no worker panics");
        }
    }

    pub(crate) fn push(&self, item: W) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.workers.push(item);
        self.workers_ready.notify_one();
    }

    /// Queues an item that the workers take before every item queued with
    /// [`Pool::push`].
    pub(crate) fn push_first(&self, item: W) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.first.push(item);
        self.workers_ready.notify_one();
    }

    /// Queues a large item of `size` bytes for the large lane.
    pub(crate) fn push_large(&self, item: W, size: u64) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.large.push(Ranked { size, item });
        self.large_ready.notify_one();
    }

    /// Moves the queued items that `wanted` names to the first items, in
    /// their order.
    pub(crate) fn promote(&self, mut wanted: impl FnMut(&W) -> bool) {
        let mut pending = self.pending.lock().expect("no worker panics");
        let (promoted, rest): (Vec<W>, Vec<W>) = std::mem::take(&mut pending.workers)
            .into_iter()
            .partition(|item| wanted(item));
        pending.workers = rest;
        for _ in 0..promoted.len() {
            self.workers_ready.notify_one();
        }
        pending.first.extend(promoted);
    }

    pub(crate) fn finish(&self) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.busy -= 1;
        if pending.busy == 0 {
            self.wake_all();
        }
    }

    /// Wakes every thread to see that the walk is done or stopped.
    fn wake_all(&self) {
        self.workers_ready.notify_all();
        self.large_ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The large lane takes the biggest file first, whatever the order the
    /// walk found them in, and the workers take a promoted item before the
    /// items queued after it. A lane that took the latest file would leave
    /// the biggest for last, when no other worker is left to run beside it.
    #[test]
    fn the_biggest_large_file_and_the_promoted_items_go_first() {
        let never = || false;
        let pool = Pool::new(vec!["a", "b", "c"], &never);
        for (name, size) in [("small", 40), ("biggest", 900), ("middle", 300)] {
            pool.push_large(name, size);
        }
        pool.promote(|&item| item == "a");
        pool.push("d");
        let mut large = Vec::new();
        for _ in 0..3 {
            large.push(pool.next(Lane::Large).expect("a large item"));
            pool.finish();
        }
        assert_eq!(large, ["biggest", "middle", "small"]);
        let mut workers = Vec::new();
        for _ in 0..4 {
            workers.push(pool.next(Lane::Workers).expect("an item"));
            pool.finish();
        }
        assert_eq!(workers, ["a", "d", "c", "b"]);
        assert_eq!(pool.next(Lane::Workers), None);
    }
}
