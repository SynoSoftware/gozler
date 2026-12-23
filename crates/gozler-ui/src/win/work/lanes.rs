//! One purpose's calls, kept apart by the location they reach, so a drive or
//! server that does not answer holds up only its own calls (DESIGN.md:
//! window rule 5).

use super::{OpenWaker, Task};
use crate::core::work::{Location, Retirement, Waiting};
use std::time::Instant;

/// How many calls one location may hold before newer input for it waits. A
/// bad sector hangs one folder and not its disk, so a second call goes beside
/// the first; when neither returns, the location itself does not answer.
const CALLS: usize = 2;

struct Lane<I, O> {
    location: Location,
    task: Task<I, O>,
}

pub(crate) struct Lanes<I, O> {
    make: fn(OpenWaker) -> Task<I, O>,
    waker: OpenWaker,
    /// The newest input is in the last lane. The others hold calls that the
    /// person left and Windows has not returned.
    lanes: Vec<Lane<I, O>>,
    retired: Retirement,
}

impl<I: Send + 'static, O: Send + 'static> Lanes<I, O> {
    pub(crate) fn new(waker: OpenWaker, make: fn(OpenWaker) -> Task<I, O>) -> Self {
        Self {
            make,
            waker,
            lanes: Vec::new(),
            retired: Retirement::default(),
        }
    }

    pub(crate) fn replace(&mut self, location: Location, input: I) {
        self.cancel();
        self.drop_returned(self.lanes.len());
        let here = |lane: &Lane<I, O>| lane.location == location;
        let lane = if self.lanes.iter().filter(|lane| here(lane)).count() < CALLS {
            Lane {
                location,
                task: (self.make)(self.waker.clone()),
            }
        } else {
            let at = self.lanes.iter().rposition(here);
            self.lanes
                .remove(at.expect("the location holds CALLS lanes"))
        };
        self.lanes.push(lane);
        self.newest().expect("a lane was just added").replace(input);
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(task) = self.newest() {
            task.cancel();
        }
    }

    /// Interrupts again the calls that the person left, so they let go of
    /// what they hold open.
    pub(crate) fn interrupt_left(&self) {
        for lane in &self.lanes {
            lane.task.interrupt_left();
        }
    }

    pub(crate) fn take(&mut self) -> Option<O> {
        self.drop_returned(self.lanes.len().saturating_sub(1));
        self.newest()?.take().map(|(_, output)| output)
    }

    pub(crate) fn tick(&mut self, now: Instant) -> Option<Waiting> {
        self.newest()?.tick(now)
    }

    pub(crate) fn waiting(&self, now: Instant) -> Option<Waiting> {
        self.lanes.last()?.task.waiting(now)
    }

    pub(crate) fn progress(&mut self, now: Instant) {
        if let Some(task) = self.newest() {
            task.progress(now);
        }
    }

    pub(crate) fn take_retired(&mut self) -> Retirement {
        for lane in &mut self.lanes {
            self.retired.append(lane.task.take_retired());
        }
        std::mem::take(&mut self.retired)
    }

    /// [`Task::close_delivery`] of every lane.
    pub(crate) fn close_delivery(&mut self) -> Retirement {
        for lane in &mut self.lanes {
            self.retired.append(lane.task.close_delivery());
        }
        std::mem::take(&mut self.retired)
    }

    fn newest(&mut self) -> Option<&mut Task<I, O>> {
        self.lanes.last_mut().map(|lane| &mut lane.task)
    }

    /// Drops those of the first `left` lanes whose calls have returned.
    /// Their input was cancelled, so an answer only retires.
    fn drop_returned(&mut self, left: usize) {
        let mut at = 0;
        let retired = &mut self.retired;
        self.lanes.retain_mut(|Lane { task, .. }| {
            at += 1;
            if at > left {
                return true;
            }
            let _ = task.take();
            retired.append(task.take_retired());
            task.is_running()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::work::Replacement;
    use crate::win::Hwnd;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;
    use windows::Win32::Foundation::HWND;

    /// What a call answers, once the sender of its receiver is dropped.
    type Call = (Option<Receiver<()>>, &'static str);

    fn answer(lanes: &mut Lanes<Call, &'static str>) -> &'static str {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(answer) = lanes.take() {
                return answer;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the call did not start");
    }

    #[test]
    fn a_share_that_does_not_answer_holds_up_only_itself() {
        let waker = OpenWaker::new(Hwnd(HWND::default()));
        waker.close();
        let mut lanes: Lanes<Call, &'static str> = Lanes::new(waker, |waker| {
            Task::new(waker, Replacement::Cancel, |(hangs, answer): Call, _, _| {
                if let Some(hangs) = hangs {
                    let _ = hangs.recv();
                }
                answer
            })
        });
        let share = || Location::of(r"\\nas\media");
        let disk = || Location::of(r"C:\");
        let (first, hangs) = channel();
        lanes.replace(share(), (Some(hangs), "first"));
        lanes.replace(disk(), (None, "disk"));
        assert_eq!(answer(&mut lanes), "disk");

        let (second, hangs) = channel();
        lanes.replace(share(), (Some(hangs), "second"));
        lanes.replace(Location::of(r"\\NAS\other"), (None, "third"));
        assert!(lanes.take().is_none());
        lanes.replace(disk(), (None, "disk again"));
        assert_eq!(answer(&mut lanes), "disk again");

        lanes.replace(share(), (None, "fourth"));
        assert!(lanes.take().is_none());
        drop((first, second));
        assert_eq!(answer(&mut lanes), "fourth");
    }
}
