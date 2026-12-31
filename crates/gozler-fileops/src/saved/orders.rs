//! What the window and the process that it started as administrator say to
//! each other. Both are one version of one program, so these keys are no saved
//! format.
//!
//! The process acts on these orders with rights that the person's other
//! programs don't have, so [`Orders::restore`] refuses all of them when one
//! names a file that the operation was not for.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{SavedEnd, SavedPath, SavedRetry, report, saved_paths};
use crate::again::{Paths, Rerun};
use crate::conflicts::{Rule, Run};
use crate::operation::{End, Listed, OperationId, Request};
use crate::settings::SpeedSettings;

#[derive(Serialize, Deserialize)]
pub(crate) enum ToAdministrator {
    Orders(Box<Orders>),
    Pause,
    Resume,
    Cancel,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum ToWindow {
    /// What the run did so far.
    Progress {
        items: u64,
        bytes: u64,
        calls: u64,
    },
    /// After Pause: nothing uses a drive now.
    Quiet,
    Ended(Box<Report>),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Orders {
    retry: SavedRetry,
    /// [`Rerun::selected`].
    selected: Vec<SavedPath>,
    /// The run is a [`Run::Continue`].
    continues: bool,
    /// Its `ended`.
    ended: Option<i64>,
}

/// Orders that passed the check.
pub(crate) struct Ordered {
    pub(crate) request: Request,
    pub(crate) settings: SpeedSettings,
    pub(crate) rule: Rule,
    pub(crate) retry: Rerun,
}

impl Orders {
    /// `retry`, which runs as `request` since `started`.
    pub(crate) fn new(
        retry: &Rerun,
        request: &Request,
        (run, started): (Run, i64),
        settings: &SpeedSettings,
    ) -> Option<Orders> {
        let (continues, ended) = match run {
            Run::First { .. } => (false, None),
            Run::Continue { ended, .. } => (true, ended),
        };
        Some(Orders {
            retry: SavedRetry::new("", retry, request, (started, settings))?,
            selected: saved_paths(&retry.selected),
            continues,
            ended,
        })
    }

    /// `None` when they are damaged, or when one names a place that is not on
    /// a drive of this PC or a file outside the selected entries. Prepare fails
    /// a file that is to go outside the destination.
    pub(crate) fn restore(self) -> Option<Ordered> {
        let restored = self.retry.restore()?;
        let request = restored.restored.request;
        let selected: Vec<PathBuf> = self.selected.iter().map(SavedPath::path).collect();
        let chosen = Paths::of(selected.iter().map(PathBuf::as_path));
        // A synchronization has no selected entries.
        let is_chosen = |file: &Listed| {
            (selected.is_empty() && request.destination().is_some()) || chosen.holds(&file.path)
        };
        let is_ordered = |file: &Listed| is_chosen(file) && request.needs_administrator(file);
        if !restored.files.iter().all(is_ordered) {
            return None;
        }
        let started = Some(restored.started);
        let run = if self.continues {
            Run::Continue {
                started,
                ended: self.ended,
            }
        } else {
            Run::First { started }
        };
        let rule = Rule {
            choice: request.policy(),
            run,
        };
        let files = (restored.files, restored.how);
        let retry = Rerun {
            selected,
            ..Rerun::new(OperationId(0), files, &request, &[])
        };
        Some(Ordered {
            request,
            settings: restored.restored.settings,
            rule,
            retry,
        })
    }
}

/// What the run did.
#[derive(Serialize, Deserialize)]
pub(crate) struct Report {
    end: SavedEnd,
    listed: report::SavedList,
    reached: Vec<SavedPath>,
    /// A drive went away, which can leave an unfinished file there.
    pub(crate) lost: bool,
    pub(crate) items: u64,
    pub(crate) bytes: u64,
}

impl Report {
    pub(crate) fn new(
        end: &End,
        (listed, lost): (&[Listed], bool),
        reached: &[PathBuf],
        (items, bytes): (u64, u64),
    ) -> Report {
        Report {
            end: end.into(),
            listed: report::SavedList::new(listed),
            reached: saved_paths(reached),
            lost,
            items,
            bytes,
        }
    }

    /// `None` when it is damaged.
    pub(crate) fn restore(self) -> Option<(End, Vec<Listed>, Vec<PathBuf>)> {
        let reached = self.reached.iter().map(SavedPath::path).collect();
        Some((self.end.into(), self.listed.restore()?, reached))
    }
}
