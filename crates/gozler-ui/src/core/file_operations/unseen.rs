//! How the person learns that files failed without looking for them
//! (DESIGN.md: Failed files are told once). One owner decides when: the
//! follower adds each end once, and the window asks what to do now.

use super::*;

/// How long the person must leave the keys and the mouse alone before the
/// Failures tab opens by itself, so it takes no key or click that was meant
/// for what it covers.
const QUIET: Duration = Duration::from_secs(2);

/// An operation of this window, or a retry of one, that ended with failed
/// files.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Failing {
    id: OperationId,
    request: Arc<Request>,
    files: u64,
}

impl Failing {
    /// `None` when no file failed, because one that a rule or a move left alone
    /// is no failure, and after a Cancel, which the person knows of.
    pub(crate) fn of(id: OperationId, request: &Arc<Request>, outcome: &Outcome) -> Option<Self> {
        let files = (outcome.listed.iter())
            .filter(|entry| entry.reason.is_failure())
            .count() as u64;
        (outcome.end != End::Cancelled && files > 0).then(|| Failing {
            id,
            request: Arc::clone(request),
            files,
        })
    }
}

/// What the window and the person do at the moment of the question.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Moment {
    /// The window, or a dialog of it, is the one that the person works in.
    pub(crate) in_front: bool,
    /// A dialog, a menu, a drag or a rename is open.
    pub(crate) busy: bool,
    /// The time since the last key, click or mouse movement in the window.
    pub(crate) quiet: Duration,
    /// The Failures tab is open.
    pub(crate) in_sight: bool,
    /// Work goes on, so more can fail.
    pub(crate) runs: bool,
}

/// What the window does now.
#[derive(Debug, PartialEq)]
pub(crate) enum Tell {
    Nothing,
    /// Asks again soon, because no event comes when the person stops typing or
    /// closes a menu.
    Later,
    /// Opens the Failures tab on the files of these operations.
    Open(Vec<OperationId>),
    /// Shows [`Unseen::notification`] and the red taskbar button.
    Notify,
}

/// The operations whose failures the person was not shown yet.
#[derive(Debug, Default)]
pub(crate) struct Unseen {
    failing: Vec<Failing>,
    /// How many of them the notification counts, while it stands for them.
    notified: Option<usize>,
}

impl Unseen {
    pub(crate) fn add(&mut self, failing: impl IntoIterator<Item = Failing>) {
        self.failing.extend(failing);
    }

    /// Forgets the operations that no longer list files, such as after Clear.
    pub(crate) fn keep(&mut self, lists: impl Fn(OperationId) -> bool) {
        self.failing.retain(|one| lists(one.id));
        self.notified = (self.notified)
            .map(|counted| counted.min(self.failing.len()))
            .filter(|counted| *counted > 0);
    }

    pub(crate) fn is_notified(&self) -> bool {
        self.notified.is_some()
    }

    pub(crate) fn tell(&mut self, now: Moment) -> Tell {
        if now.in_front {
            self.notified = None;
            if now.in_sight {
                self.failing.clear();
            }
        }
        if self.failing.is_empty() || now.runs {
            return Tell::Nothing;
        }
        if !now.in_front {
            let counted = self.notified.replace(self.failing.len());
            return if counted == self.notified {
                Tell::Nothing
            } else {
                Tell::Notify
            };
        }
        if now.busy || now.quiet < QUIET {
            return Tell::Later;
        }
        Tell::Open(self.take())
    }

    /// What a click on the notification opens.
    pub(crate) fn take(&mut self) -> Vec<OperationId> {
        self.notified = None;
        (self.failing.drain(..)).map(|one| one.id).collect()
    }

    /// The title and the text of the notification, which counts everything
    /// that the person was not shown.
    pub(crate) fn notification(&self, words: &Words) -> [String; 2] {
        let files = self.failing.iter().map(|one| one.files).sum();
        match self.failing.as_slice() {
            [one] => [
                (words.strings).format(
                    "operations_page.notice_title",
                    &[&words.text(kind_of(&one.request).name)],
                ),
                words.count(
                    "operations_page.notice_named",
                    files,
                    &[&page::subject(words, &one.request)],
                ),
            ],
            _ => [
                words.text("operations_page.notice_title_several"),
                words.count("operations_page.notice", files, &[]),
            ],
        }
    }
}

/// Whether any of `operations` goes on by itself. One that is paused or
/// edited, that waits for a location that does not answer, or that waits for
/// such a one can stay so for hours, so it does not hold back what already
/// failed.
pub(crate) fn runs(operations: &[Operation]) -> bool {
    let waits_for_held = |on: &[OperationId]| {
        (operations.iter()).any(|other| {
            on.contains(&other.id)
                && match retries::state(other) {
                    State::Running(running) => !running.is_active(),
                    State::Waiting { .. } => true,
                    _ => false,
                }
        })
    };
    operations.iter().any(|one| match retries::state(one) {
        State::Running(running) => running.is_active(),
        State::Preparing | State::Prepared(_) => true,
        State::Waiting {
            silent: Some(_), ..
        } => false,
        State::Waiting { on, reason, .. } => match reason {
            Wait::Paused | Wait::Edit => false,
            Wait::Disk => !waits_for_held(on),
        },
        State::Compared(_) | State::Interrupted | State::Ended(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};

    const FRONT: Moment = Moment {
        in_front: true,
        busy: false,
        quiet: QUIET,
        in_sight: false,
        runs: false,
    };
    const BEHIND: Moment = Moment {
        in_front: false,
        ..FRONT
    };

    fn id(n: u64) -> OperationId {
        OperationId::for_tests(n)
    }

    fn failing(n: u64, files: u64) -> Failing {
        Failing {
            id: id(n),
            request: Arc::new(Request::Copy {
                policy: gozler_fileops::Policy::default(),
                sources: vec![PathBuf::from(r"C:\Documents")],
                destination: Destination::Folder(PathBuf::from(r"D:\Backup")),
                left_out: Vec::new(),
            }),
            files,
        }
    }

    /// The page that opens twice, over a menu, or while the person types takes
    /// their keys, and one that never opens hides the failure.
    #[test]
    fn a_failure_opens_the_page_once_and_waits_for_the_person() {
        let mut unseen = Unseen::default();
        unseen.add([failing(1, 3)]);
        for (moment, says) in [
            (
                Moment {
                    runs: true,
                    ..FRONT
                },
                Tell::Nothing,
            ),
            (
                Moment {
                    busy: true,
                    ..FRONT
                },
                Tell::Later,
            ),
            (
                Moment {
                    quiet: QUIET / 2,
                    ..FRONT
                },
                Tell::Later,
            ),
            (FRONT, Tell::Open(vec![id(1)])),
            (FRONT, Tell::Nothing),
        ] {
            assert_eq!(unseen.tell(moment), says);
        }
        unseen.add([failing(2, 1)]);
        let open = Moment {
            in_sight: true,
            ..FRONT
        };
        assert_eq!(unseen.tell(open), Tell::Nothing);
        assert_eq!(unseen.tell(FRONT), Tell::Nothing);
    }

    /// An open Edit dialog must not hide the files that failed in the copy
    /// before it until the person happens to close it.
    #[test]
    fn a_copy_that_only_the_person_can_let_go_does_not_count_as_running() {
        let waiting = |reason| Operation {
            id: id(2),
            folder: SourcesFolder::Pending,
            request: failing(2, 0).request,
            state: State::Waiting {
                on: Vec::new(),
                reason,
                total: None,
                short: None,
                silent: None,
            },
            restored: false,
            asks: false,
            editable: true,
            can_continue: false,
            removed: false,
            devices: Vec::new(),
            retries: Vec::new(),
        };
        assert!(!runs(&[waiting(Wait::Edit)]));
        assert!(!runs(&[waiting(Wait::Paused)]));
        assert!(runs(&[waiting(Wait::Disk)]));
    }

    /// A notification that counts only the last operation, or that comes
    /// again at every step, misleads a person who is in another program.
    #[test]
    fn a_later_failure_behind_another_window_counts_everything() {
        let strings = english();
        let words = Words {
            strings: &strings,
            numbers: &English,
            windows: &|code| code.to_string(),
        };
        let mut unseen = Unseen::default();
        unseen.add([failing(1, 3)]);
        let open = Moment {
            in_sight: true,
            ..BEHIND
        };
        assert_eq!(unseen.tell(open), Tell::Notify);
        assert_eq!(unseen.tell(open), Tell::Nothing);
        assert_eq!(
            unseen.notification(&words),
            [
                "Copy finished with errors",
                "Documents: 3 items failed. Select to view."
            ]
        );
        unseen.add([failing(2, 2)]);
        assert_eq!(unseen.tell(BEHIND), Tell::Notify);
        assert_eq!(
            unseen.notification(&words),
            [
                "File operations finished with errors",
                "5 items failed. Select to view."
            ]
        );
        assert_eq!(unseen.take(), [id(1), id(2)]);
        assert!(!unseen.is_notified());
    }
}
