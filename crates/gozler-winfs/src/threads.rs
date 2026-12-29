//! Threads that stay between the jobs they run.
//!
//! A new thread waits for a processor before its first instruction, and on a
//! PC whose processors are all busy that wait is many times longer than the
//! wake of a thread that already waits. An operation of the copy engine runs
//! for well under a second on a small tree, so it takes its threads from here
//! instead of starting them: [`spawn`] and [`scope`] are used as those of
//! `std::thread` are, and a job runs on a thread that waits for one, or on a
//! new thread only when none waits.
//!
//! This module calls no Win32 function. It is in this crate because lending a
//! thread to a job that borrows needs one `unsafe` block, and this crate is
//! where the workspace keeps them.

use std::any::Any;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send + 'static>;

/// How long a thread waits for a job before it ends.
const KEPT: Duration = Duration::from_secs(60);

/// The threads that wait for a job however long none comes, so that an
/// operation after a pause still starts none: the one that prepares it, the
/// one that runs it, and its first workers.
const ALWAYS: usize = 4;

struct Parked {
    jobs: VecDeque<Job>,
    /// Threads in [`WORK`]'s wait, each counted until it holds the lock again.
    waiting: usize,
    /// Threads that were started and have not taken the lock yet.
    starting: usize,
}

static PARKED: Mutex<Parked> = Mutex::new(Parked {
    jobs: VecDeque::new(),
    waiting: 0,
    starting: 0,
});
static WORK: Condvar = Condvar::new();

#[cfg(test)]
static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// No job runs under a lock of this module, and each one catches its panic,
/// so a poisoned lock still guards whole values.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives `job` to a thread that waits, or to a new one when each waiting
/// thread already has a job to take. When Windows refuses a new thread, a
/// waiting job runs on the calling thread instead, so that none is left
/// without a thread.
fn run(job: Job) {
    let mut parked = lock(&PARKED);
    parked.jobs.push_back(job);
    if parked.jobs.len() <= parked.waiting + parked.starting {
        drop(parked);
        WORK.notify_one();
        return;
    }
    parked.starting += 1;
    drop(parked);
    if std::thread::Builder::new().spawn(work).is_err() {
        let mut parked = lock(&PARKED);
        parked.starting -= 1;
        let job = parked.jobs.pop_back();
        drop(parked);
        if let Some(job) = job {
            job();
        }
    }
}

fn work() {
    #[cfg(test)]
    STARTED.fetch_add(1, Ordering::Relaxed);
    let mut parked = lock(&PARKED);
    parked.starting -= 1;
    loop {
        if let Some(job) = parked.jobs.pop_front() {
            drop(parked);
            job();
            parked = lock(&PARKED);
            continue;
        }
        parked.waiting += 1;
        let (woken, wait) = WORK
            .wait_timeout(parked, KEPT)
            .unwrap_or_else(PoisonError::into_inner);
        parked = woken;
        parked.waiting -= 1;
        if wait.timed_out() && parked.jobs.is_empty() && parked.waiting >= ALWAYS {
            return;
        }
    }
}

/// What a job leaves for the one that joins it.
struct Packet<T> {
    result: Mutex<Option<std::thread::Result<T>>>,
    filled: Condvar,
}

impl<T> Packet<T> {
    fn new() -> Arc<Self> {
        Arc::new(Packet {
            result: Mutex::new(None),
            filled: Condvar::new(),
        })
    }

    fn fill(&self, result: std::thread::Result<T>) {
        *lock(&self.result) = Some(result);
        self.filled.notify_all();
    }

    fn is_filled(&self) -> bool {
        lock(&self.result).is_some()
    }

    fn take(&self) -> std::thread::Result<T> {
        let mut result = lock(&self.result);
        loop {
            match result.take() {
                Some(result) => return result,
                None => {
                    result = self
                        .filled
                        .wait(result)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

/// A job that [`spawn`] started.
pub struct JoinHandle<T>(Arc<Packet<T>>);

impl<T> JoinHandle<T> {
    /// Whether the job has ended, so that [`JoinHandle::join`] would not wait.
    pub fn is_finished(&self) -> bool {
        self.0.is_filled()
    }

    /// Waits for the job, and gives what it returned.
    ///
    /// # Errors
    ///
    /// The panic's payload, when the job panicked.
    pub fn join(self) -> std::thread::Result<T> {
        self.0.take()
    }
}

/// Runs `job` as `std::thread::spawn` does, on a thread of this module.
pub fn spawn<F, T>(job: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let packet = Packet::new();
    let theirs = Arc::clone(&packet);
    run(Box::new(move || {
        theirs.fill(catch_unwind(AssertUnwindSafe(job)));
    }));
    JoinHandle(packet)
}

struct Running {
    jobs: Mutex<usize>,
    ended: Condvar,
    panicked: AtomicBool,
}

/// Where [`scope`]'s jobs start; see `std::thread::Scope`.
pub struct Scope<'scope, 'env: 'scope> {
    running: Arc<Running>,
    scope: PhantomData<&'scope mut &'scope ()>,
    env: PhantomData<&'env mut &'env ()>,
}

/// A job that [`Scope::spawn`] started.
pub struct ScopedJoinHandle<'scope, T> {
    packet: Arc<Packet<T>>,
    scope: PhantomData<&'scope ()>,
}

impl<T> ScopedJoinHandle<'_, T> {
    /// Whether the job has ended, so that [`ScopedJoinHandle::join`] would
    /// not wait.
    pub fn is_finished(&self) -> bool {
        self.packet.is_filled()
    }

    /// Waits for the job, and gives what it returned.
    ///
    /// # Errors
    ///
    /// The panic's payload, when the job panicked. Its scope then panics at
    /// its end too.
    pub fn join(self) -> std::thread::Result<T> {
        self.packet.take()
    }
}

/// Runs `body`, whose jobs may borrow what outlives this call, and returns
/// when each of them has ended, as `std::thread::scope` does.
///
/// # Panics
///
/// With `body`'s panic, or when a job panicked, each after every job has
/// ended.
pub fn scope<'env, F, T>(body: F) -> T
where
    F: for<'scope> FnOnce(&'scope Scope<'scope, 'env>) -> T,
{
    let scope = Scope {
        running: Arc::new(Running {
            jobs: Mutex::new(0),
            ended: Condvar::new(),
            panicked: AtomicBool::new(false),
        }),
        scope: PhantomData,
        env: PhantomData,
    };
    let result = catch_unwind(AssertUnwindSafe(|| body(&scope)));
    let running = &scope.running;
    let mut jobs = lock(&running.jobs);
    while *jobs > 0 {
        jobs = running
            .ended
            .wait(jobs)
            .unwrap_or_else(PoisonError::into_inner);
    }
    drop(jobs);
    match result {
        Err(panic) => resume_unwind(panic),
        Ok(_) if running.panicked.load(Ordering::Relaxed) => panic!("a scoped job panicked"),
        Ok(result) => result,
    }
}

impl<'scope> Scope<'scope, '_> {
    /// Runs `job` on a thread of this module. The scope waits for it.
    pub fn spawn<F, T>(&'scope self, job: F) -> ScopedJoinHandle<'scope, T>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        let packet = Packet::new();
        let theirs = Arc::clone(&packet);
        let running = Arc::clone(&self.running);
        *lock(&running.jobs) += 1;
        let job: Box<dyn FnOnce() + Send + 'scope> = Box::new(move || {
            let result: Result<T, Box<dyn Any + Send>> = catch_unwind(AssertUnwindSafe(job));
            if result.is_err() {
                running.panicked.store(true, Ordering::Relaxed);
            }
            theirs.fill(result);
            // The result can borrow from the scope, so this thread gives up
            // its hold on it before the scope may end.
            drop(theirs);
            *lock(&running.jobs) -= 1;
            running.ended.notify_all();
        });
        // SAFETY: the two types differ only in the lifetime bound, so they
        // have one layout. The job borrows for `'scope` only through `job`
        // and its result. `job` is consumed by the call, and this thread's
        // hold on the result is dropped, before the count of running jobs
        // goes down; `scope` returns only at a count of zero, also when its
        // body panics, and `run` leaves no job without a thread. After the
        // count goes down the job touches only `running`, which it owns.
        let job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'scope>, Job>(job) };
        run(job);
        ScopedJoinHandle {
            packet,
            scope: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// The tests share the module's threads, and one of them counts them.
    static ALONE: Mutex<()> = Mutex::new(());

    fn wait_for_a_waiting_thread() {
        while lock(&PARKED).waiting == 0 {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_job_runs_on_a_thread_that_waits_instead_of_a_new_one() {
        let _alone = lock(&ALONE);
        spawn(|| ()).join().expect("the job does not panic");
        wait_for_a_waiting_thread();
        let started = STARTED.load(Ordering::Relaxed);
        let value = spawn(|| 7).join().expect("the job does not panic");
        assert_eq!(value, 7);
        assert_eq!(STARTED.load(Ordering::Relaxed), started);
    }

    #[test]
    fn a_scope_ends_when_its_jobs_have_written_what_they_borrow() {
        let _alone = lock(&ALONE);
        let written = AtomicUsize::new(0);
        let mut names = vec![String::from("a"), String::from("b")];
        let length = scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(20));
                    written.fetch_add(1, Ordering::Relaxed);
                });
            }
            let joined = scope.spawn(|| {
                names.push(String::from("c"));
                names.len()
            });
            joined.join().expect("the job does not panic")
        });
        assert_eq!(length, 3);
        assert_eq!(written.load(Ordering::Relaxed), 8);
        assert_eq!(names.last().map(String::as_str), Some("c"));
    }

    #[test]
    fn a_job_that_panics_ends_its_scope_with_a_panic_and_keeps_its_thread() {
        let _alone = lock(&ALONE);
        let ended = AtomicBool::new(false);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            scope(|scope| {
                scope.spawn(|| panic!("the job's panic"));
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(20));
                    ended.store(true, Ordering::Relaxed);
                });
            });
        }));
        assert!(outcome.is_err());
        assert!(ended.load(Ordering::Relaxed));
        wait_for_a_waiting_thread();
        let started = STARTED.load(Ordering::Relaxed);
        spawn(|| ()).join().expect("the job does not panic");
        assert_eq!(STARTED.load(Ordering::Relaxed), started);
    }
}
