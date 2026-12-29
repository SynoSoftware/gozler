//! What the Copy and Move dialog finds out while it is open (DESIGN.md: Copy
//! and Move), and what the File operations page shows beside its operations:
//! the cost of one that waits, and the two versions of a file that a rule left
//! alone, or the target of a link. `core::file_operations::transfer` decides
//! what the answers mean.

use super::queue::Engine;
use crate::core::file_operations::cost::Cost;
use crate::core::file_operations::page::{Look, LookAt, Version};
use crate::core::file_operations::transfer::{Found, Verdict, Weighing};
use crate::core::work::{Replacement, Retirement};
use crate::win::wake::OpenWaker;
use crate::win::work::Task;
use gozler_fileops::{Destination, OperationId, Policy, Request};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the dialog asks the engine about the destination that it names.
pub(in crate::app) struct Question {
    pub(in crate::app) engine: Engine,
    /// Every entry of the dialog, also the unticked ones.
    pub(in crate::app) sources: Arc<Vec<PathBuf>>,
    pub(in crate::app) destination: Destination,
    pub(in crate::app) moves: bool,
    /// The waiting operation that the dialog edits.
    pub(in crate::app) edited: Option<OperationId>,
}

struct Pricing {
    engine: Engine,
    id: OperationId,
    request: Arc<Request>,
}

pub(in crate::app) struct Work {
    asking: Task<Question, Found>,
    weighing: Task<Weighing, Verdict>,
    pricing: Task<Pricing, (OperationId, Option<Cost>)>,
    looking: Task<LookAt, (LookAt, Look)>,
    /// The file that `looking` reads.
    looked: Option<LookAt>,
}

fn look(file: LookAt) -> (LookAt, Look) {
    let look = match &file.other {
        Some(other) => Look::Files([&file.path, other].map(|path| version(path))),
        // A relative target starts at the link's folder. Show can't open a path
        // that still has its `..`.
        None => Look::Link(std::fs::read_link(&file.path).ok().and_then(|target| {
            let folder = file.path.parent().unwrap_or(Path::new(""));
            std::path::absolute(folder.join(target)).ok()
        })),
    };
    (file, look)
}

fn version(path: &Path) -> Option<Version> {
    let found = std::fs::symlink_metadata(path).ok()?;
    Some(Version {
        bytes: found.file_size(),
        modified: i64::try_from(found.last_write_time()).ok()?,
    })
}

impl Work {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            asking: Task::new(
                waker.clone(),
                Replacement::Cancel,
                |question: Question, _, cancel| {
                    // The facts answer for every rule.
                    let policy = Policy::default();
                    let sources = question.sources.to_vec();
                    let destination = question.destination;
                    let left_out = Vec::new();
                    let request = if question.moves {
                        Request::Move {
                            policy,
                            sources,
                            destination,
                            left_out,
                        }
                    } else {
                        Request::Copy {
                            policy,
                            sources,
                            destination,
                            left_out,
                        }
                    };
                    let stops = cancel.clone().into();
                    let facts = question.engine.facts(&request, question.edited, &stops);
                    Found::new(&question.sources, facts)
                },
            )
            .with_size(|question| question.sources.len())
            .held(),
            weighing: Task::pass(
                waker.clone(),
                Replacement::Cancel,
                Weighing::items,
                |weighing, _| weighing.run(),
            )
            .held(),
            pricing: Task::new(
                waker.clone(),
                Replacement::Cancel,
                |pricing: Pricing, _, cancel| {
                    let policy = match &*pricing.request {
                        Request::Copy { policy, .. } | Request::Move { policy, .. } => *policy,
                        _ => return (pricing.id, None),
                    };
                    let stops = cancel.clone().into();
                    let facts = pricing.engine.facts(&pricing.request, None, &stops);
                    (pricing.id, Some(Cost::of_queued(&facts, policy)))
                },
            )
            .held(),
            looking: Task::new(waker, Replacement::Cancel, |file: LookAt, _, _| look(file)).held(),
            looked: None,
        }
    }

    /// Asks for the facts, in place of an earlier question.
    pub(in crate::app) fn ask(&mut self, question: Question) {
        self.weighing.cancel();
        self.asking.replace(question);
    }

    /// The dialog names no destination now.
    pub(in crate::app) fn stop_asking(&mut self) {
        self.asking.cancel();
        self.weighing.cancel();
    }

    /// The facts of the last question.
    pub(in crate::app) fn take_found(&mut self) -> Option<Found> {
        self.asking.take().map(|(_, found)| found)
    }

    /// Decides which entries go. A short selection has its verdict at once
    /// ([`Work::take_verdict`]).
    pub(in crate::app) fn weigh(&mut self, weighing: Weighing) {
        self.weighing.replace(weighing);
    }

    pub(in crate::app) fn take_verdict(&mut self) -> Option<Verdict> {
        self.weighing.take().map(|(_, verdict)| verdict)
    }

    /// Finds out what the operation `id` costs, unless it does so already.
    pub(in crate::app) fn price(&mut self, engine: Engine, id: OperationId, request: Arc<Request>) {
        if !self.pricing.is_running() {
            self.pricing.replace(Pricing {
                engine,
                id,
                request,
            });
        }
    }

    /// Drops a price that is on its way, because its request was changed.
    pub(in crate::app) fn stop_pricing(&mut self) {
        self.pricing.cancel();
    }

    pub(in crate::app) fn take_priced(&mut self) -> Option<(OperationId, Option<Cost>)> {
        self.pricing.take().map(|(_, priced)| priced)
    }

    /// Reads `file`, in place of another, unless it does so already.
    pub(in crate::app) fn look(&mut self, file: LookAt) {
        if self.looked.as_ref() != Some(&file) {
            self.looked = Some(file.clone());
            self.looking.replace(file);
        }
    }

    pub(in crate::app) fn take_looked(&mut self) -> Option<(LookAt, Look)> {
        let (_, looked) = self.looking.take()?;
        self.looked = None;
        Some(looked)
    }

    pub(super) fn take_retired(&mut self) -> Retirement {
        let mut retired = self.asking.take_retired();
        retired.append(self.weighing.take_retired());
        retired.append(self.pricing.take_retired());
        retired.append(self.looking.take_retired());
        retired
    }

    pub(super) fn close(&mut self) -> Retirement {
        self.stop_asking();
        self.pricing.cancel();
        self.looking.cancel();
        let mut retired = self.asking.close_delivery();
        retired.append(self.weighing.close_delivery());
        retired.append(self.pricing.close_delivery());
        retired.append(self.looking.close_delivery());
        retired
    }
}
