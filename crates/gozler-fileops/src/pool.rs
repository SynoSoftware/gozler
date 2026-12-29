//! The work queue that a walk's workers share: the delete's, and the copy's
//! with its lane for large files.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

use crate::retry::Held;

/// Which threads take an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Workers,
    /// The threads that copy large files, of which there are few.
    Large,
}

pub(crate) struct Pool<'a, W> {
    pending: Mutex<Pending<W>>,
    /// One per lane, so a push wakes one thread that can take it.
    workers_ready: Condvar,
    large_ready: Condvar,
    /// Wakes the thread that starts the workers ([`Pool::wants_worker`]).
    worker_wanted: Condvar,
    /// [`Pool::with_large_alone`]. It changes only under the lock of `pending`.
    large_alone: AtomicBool,
    /// Whether the walk stops: cancelled, or a full disk.
    stopped: &'a (dyn Fn() -> bool + Sync),
}

/// The packages of files that wait for each worker at most: enough that no
/// worker runs out while the thread that lists their folder does one itself.
const PACKAGES_PER_WORKER: usize = 4;

struct Pending<W> {
    /// The workers' items that wait behind none: [`Pool::push_first`] and
    /// [`Pool::promote`] put them here.
    first: Vec<W>,
    /// Packages of files of a listed folder.
    files: Vec<W>,
    /// The other items of the workers, which lead to more work: the selected
    /// entries and the folders to list.
    folders: Vec<W>,
    /// The large files, the biggest taken first.
    large: BinaryHeap<Ranked<u64, W>>,
    working: Turns<W>,
    working_large: Turns<W>,
    /// The workers that [`Pool::wants_worker`] was told of.
    started: usize,
}

/// The threads of one lane.
struct Turns<W> {
    /// Those that hold an item.
    busy: usize,
    /// How many may hold one. It can fall below `busy`; then no thread takes
    /// an item until enough of them are done.
    at_once: usize,
    /// Its items that another program refused.
    later: Later<W>,
}

impl<W> Turns<W> {
    fn new(at_once: usize) -> Self {
        Turns {
            busy: 0,
            at_once,
            later: Later::default(),
        }
    }
}

impl<W> Pending<W> {
    fn turns(&mut self, lane: Lane) -> &mut Turns<W> {
        match lane {
            Lane::Workers => &mut self.working,
            Lane::Large => &mut self.working_large,
        }
    }

    /// How many items wait for a worker.
    fn waiting(&self) -> usize {
        self.first.len() + self.files.len() + self.folders.len()
    }

    /// Whether an item waits that no started worker is free to take.
    fn lacks_worker(&self) -> bool {
        self.started < self.working.at_once
            && self.waiting() > self.started.saturating_sub(self.working.busy)
    }

    fn is_quiet(&self) -> bool {
        self.working.busy == 0 && self.working_large.busy == 0
    }

    fn is_done(&self) -> bool {
        self.first.is_empty()
            && self.files.is_empty()
            && self.folders.is_empty()
            && self.large.is_empty()
            && self.working.later.is_empty()
            && self.working_large.later.is_empty()
            && self.is_quiet()
    }
}

/// An item ordered by its rank alone.
struct Ranked<K, W> {
    rank: K,
    item: W,
}

impl<K: Ord, W> PartialEq for Ranked<K, W> {
    fn eq(&self, other: &Self) -> bool {
        self.rank == other.rank
    }
}

impl<K: Ord, W> Eq for Ranked<K, W> {}

impl<K: Ord, W> PartialOrd for Ranked<K, W> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K: Ord, W> Ord for Ranked<K, W> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank.cmp(&other.rank)
    }
}

/// Items that wait for their next try, the one that is due first taken first.
pub(crate) struct Later<W>(BinaryHeap<Ranked<Reverse<Instant>, W>>);

impl<W> Default for Later<W> {
    fn default() -> Self {
        Later(BinaryHeap::new())
    }
}

impl<W> Later<W> {
    pub(crate) fn push(&mut self, item: W, held: Held) {
        self.0.push(Ranked {
            rank: Reverse(held.due()),
            item,
        });
    }

    /// The next item, once it is due.
    pub(crate) fn take(&mut self) -> Option<W> {
        self.due()
            .is_some_and(|due| due <= Instant::now())
            .then(|| {
                let next = self.0.pop();
                next.expect("an item is due").item
            })
    }

    /// When the next item is due.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.0.peek().map(|next| next.rank.0)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes every item, due or not.
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = W> {
        self.0.drain().map(|ranked| ranked.item)
    }
}

/// Waits on `ready`, at most until `due`.
pub(crate) fn wait_until<'g, T>(
    ready: &Condvar,
    guard: MutexGuard<'g, T>,
    due: Option<Instant>,
) -> MutexGuard<'g, T> {
    match due {
        None => ready.wait(guard).expect("no worker panics"),
        Some(due) => {
            let left = due.saturating_duration_since(Instant::now());
            let (guard, _) = ready.wait_timeout(guard, left).expect("no worker panics");
            guard
        }
    }
}

impl<'a, W> Pool<'a, W> {
    /// The queue of `workers` threads, which start with `items`, and of one
    /// thread for large items. [`Pool::set_at_once`] changes both numbers.
    pub(crate) fn new(
        items: Vec<W>,
        workers: usize,
        stopped: &'a (dyn Fn() -> bool + Sync),
    ) -> Self {
        Pool {
            pending: Mutex::new(Pending {
                first: Vec::new(),
                files: Vec::new(),
                folders: items,
                large: BinaryHeap::new(),
                working: Turns::new(workers),
                working_large: Turns::new(1),
                started: 0,
            }),
            workers_ready: Condvar::new(),
            large_ready: Condvar::new(),
            worker_wanted: Condvar::new(),
            large_alone: AtomicBool::new(false),
            stopped,
        }
    }

    /// With `alone`, no worker holds an item while a large file is copied, and
    /// none takes one while a large file waits: a drive that seeks is fastest
    /// with one stream, and the large files do not pile up behind the walk.
    pub(crate) fn with_large_alone(self, alone: bool) -> Self {
        Pool {
            large_alone: AtomicBool::new(alone),
            ..self
        }
    }

    /// Ends [`Pool::with_large_alone`]: the copy found that no drive seeks.
    pub(crate) fn mix_large(&self) {
        let _pending = self.pending.lock().expect("no worker panics");
        self.large_alone.store(false, AtomicOrdering::Relaxed);
        self.wake_all();
    }

    /// The next item of `lane`: for the workers, the first items, then the
    /// files, then the others, each the latest queued first, so the walk goes
    /// deep before it goes wide and fewer folders are in flight; for the large
    /// lane, the biggest. An item of [`Pool::push_later`] comes after them.
    /// `None` when the walk is done or stopped. Call [`Pool::finish`] when the
    /// item is done.
    pub(crate) fn next(&self, lane: Lane) -> Option<W> {
        let mut pending = self.pending.lock().expect("no worker panics");
        loop {
            if (self.stopped)() || pending.is_done() {
                self.wake_all();
                return None;
            }
            let is_free = !self.large_alone.load(AtomicOrdering::Relaxed)
                || match lane {
                    Lane::Workers => pending.large.is_empty() && pending.working_large.busy == 0,
                    Lane::Large => pending.working.busy == 0,
                };
            let turns = pending.turns(lane);
            let has_turn = is_free && turns.busy < turns.at_once;
            let item = match lane {
                _ if !has_turn => None,
                Lane::Workers => (pending.first.pop())
                    .or_else(|| pending.files.pop())
                    .or_else(|| pending.folders.pop()),
                Lane::Large => pending.large.pop().map(|ranked| ranked.item),
            };
            let item = match item {
                None if has_turn => pending.turns(lane).later.take(),
                item => item,
            };
            if let Some(item) = item {
                pending.turns(lane).busy += 1;
                return Some(item);
            }
            let due = if has_turn {
                pending.turns(lane).later.due()
            } else {
                None
            };
            pending = wait_until(self.ready(lane), pending, due);
        }
    }

    fn ready(&self, lane: Lane) -> &Condvar {
        match lane {
            Lane::Workers => &self.workers_ready,
            Lane::Large => &self.large_ready,
        }
    }

    /// Lets `number` threads of `lane` hold an item at once. Those that hold
    /// one now finish it, also when they are more.
    pub(crate) fn set_at_once(&self, lane: Lane, number: usize) {
        let mut pending = self.pending.lock().expect("no worker panics");
        let before = std::mem::replace(&mut pending.turns(lane).at_once, number);
        if number > before {
            self.ready(lane).notify_all();
            self.worker_wanted.notify_all();
        }
    }

    /// Whether a thread of `lane` holds an item.
    pub(crate) fn is_busy(&self, lane: Lane) -> bool {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.turns(lane).busy > 0
    }

    /// Whether more workers hold an item than may.
    pub(crate) fn has_too_many(&self) -> bool {
        let pending = self.pending.lock().expect("no worker panics");
        pending.working.busy > pending.working.at_once
    }

    /// Waits until an item waits that none of the `started` workers is free to
    /// take, and one more may work, or returns `false` once the walk is done or
    /// stopped. A worker without an item costs time: on a busy PC the walk waits
    /// at its end until each one had the processor.
    pub(crate) fn wants_worker(&self, started: usize) -> bool {
        let mut pending = self.pending.lock().expect("no worker panics");
        loop {
            if (self.stopped)() || pending.is_done() {
                return false;
            }
            pending.started = started;
            if pending.lacks_worker() {
                return true;
            }
            pending = (self.worker_wanted.wait(pending)).expect("no worker panics");
        }
    }

    /// How many items wait for a worker.
    pub(crate) fn waiting(&self) -> usize {
        self.pending.lock().expect("no worker panics").waiting()
    }

    /// Wakes a worker for the item just queued in `pending`, and the thread that
    /// starts the workers when they are too few.
    fn wake_worker(&self, pending: &Pending<W>) {
        self.workers_ready.notify_one();
        if pending.lacks_worker() {
            self.worker_wanted.notify_one();
        }
    }

    pub(crate) fn push(&self, item: W) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.folders.push(item);
        self.wake_worker(&pending);
    }

    /// Queues a package of files, or gives it back when enough of them wait.
    /// The thread that lists their folder then does the package itself before
    /// it reads on, so the memory does not grow with the folder, and no
    /// thread waits.
    #[must_use]
    pub(crate) fn push_files(&self, item: W) -> Option<W> {
        let mut pending = self.pending.lock().expect("no worker panics");
        if pending.files.len() >= pending.working.at_once * PACKAGES_PER_WORKER {
            return Some(item);
        }
        pending.files.push(item);
        self.wake_worker(&pending);
        None
    }

    /// Queues an item that the workers take before every item queued with
    /// [`Pool::push`] and [`Pool::push_files`].
    pub(crate) fn push_first(&self, item: W) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.first.push(item);
        self.wake_worker(&pending);
    }

    /// Queues a large item of `size` bytes for the large lane.
    pub(crate) fn push_large(&self, item: W, size: u64) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.large.push(Ranked { rank: size, item });
        self.large_ready.notify_one();
    }

    /// Puts back an item that another program refused, which `lane` takes again
    /// when it is due and nothing else waits.
    pub(crate) fn push_later(&self, lane: Lane, item: W, held: Held) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.turns(lane).later.push(item, held);
        self.ready(lane).notify_one();
    }

    /// Moves the items queued with [`Pool::new`] and [`Pool::push`] that
    /// `wanted` names to the first items, in their order.
    pub(crate) fn promote(&self, mut wanted: impl FnMut(&W) -> bool) {
        let mut pending = self.pending.lock().expect("no worker panics");
        let (promoted, rest): (Vec<W>, Vec<W>) = std::mem::take(&mut pending.folders)
            .into_iter()
            .partition(|item| wanted(item));
        pending.folders = rest;
        for _ in 0..promoted.len() {
            self.workers_ready.notify_one();
        }
        pending.first.extend(promoted);
    }

    pub(crate) fn finish(&self, lane: Lane) {
        let mut pending = self.pending.lock().expect("no worker panics");
        pending.turns(lane).busy -= 1;
        if pending.is_quiet() {
            self.wake_all();
        }
    }

    /// Wakes every thread to see that the walk is done or stopped.
    fn wake_all(&self) {
        self.workers_ready.notify_all();
        self.large_ready.notify_all();
        self.worker_wanted.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::time::{Duration, Instant};

    /// A file that another program holds must not keep the only worker from
    /// the files after it, and the walk is not over before its next try.
    #[test]
    fn a_held_item_comes_after_the_items_that_wait() {
        let never = || false;
        let pool = Pool::new(vec!["b", "held"], 1, &never);
        assert_eq!(pool.next(Lane::Workers), Some("held"));
        let held = Held::next(None, 32).expect("a sharing violation can pass");
        pool.push_later(Lane::Workers, "held", held);
        pool.finish(Lane::Workers);
        assert_eq!(pool.next(Lane::Workers), Some("b"));
        pool.finish(Lane::Workers);
        assert_eq!(pool.next(Lane::Workers), Some("held"));
        assert!(Instant::now() >= held.due());
        pool.finish(Lane::Workers);
        assert_eq!(pool.next(Lane::Workers), None);
    }

    /// The large lane takes the biggest file first, whatever the order the
    /// walk found them in, and the workers take a promoted item before the
    /// items queued after it. A lane that took the latest file would leave
    /// the biggest for last, when no other worker is left to run beside it.
    #[test]
    fn the_biggest_large_file_and_the_promoted_items_go_first() {
        let never = || false;
        let pool = Pool::new(vec!["a", "b", "c"], 1, &never);
        for (name, size) in [("small", 40), ("biggest", 900), ("middle", 300)] {
            pool.push_large(name, size);
        }
        pool.promote(|&item| item == "a");
        pool.push("d");
        let mut large = Vec::new();
        for _ in 0..3 {
            large.push(pool.next(Lane::Large).expect("a large item"));
            pool.finish(Lane::Large);
        }
        assert_eq!(large, ["biggest", "middle", "small"]);
        let mut workers = Vec::new();
        for _ in 0..4 {
            workers.push(pool.next(Lane::Workers).expect("an item"));
            pool.finish(Lane::Workers);
        }
        assert_eq!(workers, ["a", "d", "c", "b"]);
        assert_eq!(pool.next(Lane::Workers), None);
    }

    /// Only the packages of files that wait count toward the limit. Without
    /// it, the memory of a copy grows with the folder. With the folders in
    /// it, a tree of many folders gives every package back, and the one
    /// thread that lists a folder of photos copies all of them.
    #[test]
    fn a_push_over_the_limit_gives_the_package_back_however_many_folders_wait() {
        let never = || false;
        let pool = Pool::new(vec!["folder"; 100], 2, &never);
        for _ in 0..8 {
            assert_eq!(pool.push_files("files"), None);
        }
        assert_eq!(pool.push_files("over"), Some("over"));
        assert_eq!(pool.next(Lane::Workers), Some("files"));
        assert_eq!(pool.push_files("room again"), None);
    }

    /// On a hard disk, a second file beside a large one takes 40 % of its
    /// speed. The workers must go on once the large file is done.
    #[test]
    fn a_large_file_that_must_be_alone_waits_for_the_workers_and_stops_them() {
        let never = || false;
        let pool = Pool::new(vec!["b", "a"], 2, &never).with_large_alone(true);
        assert_eq!(pool.next(Lane::Workers), Some("a"));
        pool.push_large("large", 900);
        let (pool, order) = (&pool, &Mutex::new(Vec::new()));
        std::thread::scope(|scope| {
            for lane in [Lane::Workers, Lane::Large] {
                scope.spawn(move || {
                    while let Some(item) = pool.next(lane) {
                        order.lock().expect("no thread panics").push(item);
                        pool.finish(lane);
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(50));
            let started = order.lock().expect("no thread panics").clone();
            pool.finish(Lane::Workers);
            assert!(started.is_empty(), "{started:?} ran beside a worker");
        });
        let order = order.lock().expect("no thread panics");
        assert_eq!(*order, ["large", "b"]);
    }

    /// A raised number that starts nobody leaves the copy at the old speed. A
    /// lowered one that is not kept leaves the drive as busy as before.
    #[test]
    fn a_running_walk_takes_more_workers_and_then_fewer() {
        let never = || false;
        let pool = Pool::new(vec!["item"; 6], 1, &never);
        let together = AtomicUsize::new(0);
        let deadline = Instant::now() + Duration::from_secs(10);
        std::thread::scope(|scope| {
            let mut started = 0;
            while pool.wants_worker(started) {
                scope.spawn(|| {
                    while pool.next(Lane::Workers).is_some() {
                        pool.set_at_once(Lane::Workers, 3);
                        together.fetch_add(1, Relaxed);
                        while together.load(Relaxed) < 3 && Instant::now() < deadline {
                            std::thread::yield_now();
                        }
                        pool.finish(Lane::Workers);
                    }
                });
                started += 1;
            }
            assert_eq!(started, 3);
        });
        assert_eq!(together.load(Relaxed), 6);
        assert!(Instant::now() < deadline, "three workers never met");

        let pool = Pool::new(vec!["item"; 3], 2, &never);
        assert!(pool.next(Lane::Workers).is_some());
        assert!(pool.next(Lane::Workers).is_some());
        assert!(!pool.has_too_many());
        pool.set_at_once(Lane::Workers, 1);
        assert!(pool.has_too_many());
        pool.finish(Lane::Workers);
        assert!(!pool.has_too_many());
    }
}
