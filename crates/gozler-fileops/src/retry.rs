//! Short retries of a delete or an open that another program refuses for a
//! moment, as rimraf retries them: scanners and indexers hold files open
//! briefly.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::win32::{
    ERROR_DIR_NOT_EMPTY, ERROR_LOCK_VIOLATION, ERROR_OPERATION_ABORTED, ERROR_SHARING_VIOLATION,
};

/// Whether a refusal may pass within the retries. Access denied may not: the
/// delete already deletes read-only files, so what remains is a permission,
/// and retrying it would cost 125 s on 10,000 files the person may not
/// delete. rimraf and Rust's standard library do not retry it either.
pub(crate) fn is_brief(code: u32) -> bool {
    matches!(
        code,
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_DIR_NOT_EMPTY
    )
}

/// The first wait between two tries.
const SHORTEST: Duration = Duration::from_millis(1);

/// How much longer each wait is than the one before.
const GROWTH: f64 = 1.2;

/// The waits end once they add up to this.
const LONGEST: Duration = Duration::from_millis(200);

/// The waits between tries.
fn waits() -> impl Iterator<Item = Duration> {
    let mut wait = SHORTEST;
    let mut total = Duration::ZERO;
    std::iter::from_fn(move || {
        (total < LONGEST).then(|| {
            let this = wait;
            total += wait;
            wait = wait.mul_f64(GROWTH);
            this
        })
    })
}

/// The next try of an entry that another program refused. A walk puts the
/// entry back in its queue until then, because a worker that waits for each
/// of many held files copies or deletes nothing else meanwhile.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held {
    first: Instant,
    wait: Duration,
    due: Instant,
}

impl Held {
    /// The try after the one that `error` refused, which was `held` unless it
    /// was the first. `None` when the refusal does not pass, or has lasted as
    /// long as [`retry`] waits.
    pub(crate) fn next(held: Option<Held>, error: u32) -> Option<Held> {
        let now = Instant::now();
        let (first, wait) = match held {
            _ if !is_brief(error) => return None,
            None => (now, SHORTEST),
            Some(held) if now.duration_since(held.first) < LONGEST => {
                (held.first, held.wait.mul_f64(GROWTH))
            }
            Some(_) => return None,
        };
        Some(Held {
            first,
            wait,
            due: now + wait,
        })
    }

    pub(crate) fn due(self) -> Instant {
        self.due
    }

    /// Waits here for the next try, for an entry that cannot go back.
    pub(crate) fn wait(self) {
        std::thread::sleep(self.due.saturating_duration_since(Instant::now()));
    }
}

/// Runs `attempt` until it succeeds, fails with a refusal that does not
/// pass, the waits run out, or `cancel` is set. Returns its last result.
pub(crate) fn retry<T>(
    cancel: &AtomicBool,
    attempt: impl FnMut() -> Result<T, u32>,
) -> Result<T, u32> {
    retry_also(cancel, |_| false, attempt)
}

/// [`retry`], which also retries the refusals that `also` names.
pub(crate) fn retry_also<T>(
    cancel: &AtomicBool,
    also: impl Fn(u32) -> bool,
    mut attempt: impl FnMut() -> Result<T, u32>,
) -> Result<T, u32> {
    let mut waits = waits();
    loop {
        match attempt() {
            Err(code) if (is_brief(code) || also(code)) && !cancel.load(Ordering::Relaxed) => {
                match waits.next() {
                    Some(wait) => std::thread::sleep(wait),
                    None => return Err(code),
                }
            }
            result => return result,
        }
    }
}

/// [`retry_also`] for a step that is finished even after a cancel, because
/// half of it would lose or leave behind a file. The cancel's
/// `CancelSynchronousIo` may abort the step once, so that is retried too.
pub(crate) fn retry_to_end<T>(
    also: impl Fn(u32) -> bool,
    attempt: impl FnMut() -> Result<T, u32>,
) -> Result<T, u32> {
    let never = AtomicBool::new(false);
    retry_also(
        &never,
        |code| code == ERROR_OPERATION_ABORTED || also(code),
        attempt,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ERROR_ACCESS_DENIED: u32 = 5;

    #[test]
    fn only_brief_refusals_are_retried() {
        let mut tries = 0;
        let _ = retry::<()>(&AtomicBool::new(false), || {
            tries += 1;
            Err(ERROR_ACCESS_DENIED)
        });
        assert_eq!(tries, 1);
        assert!(is_brief(ERROR_SHARING_VIOLATION));
        assert!(is_brief(ERROR_LOCK_VIOLATION));
        assert!(is_brief(ERROR_DIR_NOT_EMPTY));
        let total: Duration = waits().sum();
        assert!((200..250).contains(&total.as_millis()), "{total:?}");
    }
}
