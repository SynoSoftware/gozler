//! The folders a tab showed, which Back and Forward go through (DESIGN.md:
//! Back and Forward).

use super::same_folder;

/// The most folders a tab remembers; the oldest goes first.
const LONGEST: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Back,
    Forward,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stop {
    pub(super) folder: String,
    /// The name that was focused when the tab left the folder.
    pub(super) focus: Option<Box<[u16]>>,
}

/// `stops[at]` is the shown folder; a trail without stops is of a tab that
/// has shown none.
#[derive(Clone, Debug, Default)]
pub(super) struct Trail {
    stops: Vec<Stop>,
    at: usize,
}

impl Trail {
    pub(super) fn new(folder: String) -> Trail {
        Trail {
            stops: vec![Stop {
                folder,
                focus: None,
            }],
            at: 0,
        }
    }

    pub(super) fn at(&self) -> usize {
        self.at
    }

    /// The places of the stops that `way` goes to from `at`, the nearest
    /// first.
    pub(super) fn beyond(&self, at: usize, way: Way) -> Vec<usize> {
        match way {
            Way::Back => (0..at.min(self.stops.len())).rev().collect(),
            Way::Forward => (at + 1..self.stops.len()).collect(),
        }
    }

    pub(super) fn stop(&self, at: usize) -> Option<&Stop> {
        self.stops.get(at)
    }

    pub(super) fn current(&self) -> Option<&Stop> {
        self.stop(self.at)
    }

    /// Each folder once, the latest first.
    pub(super) fn folders(&self) -> Vec<&str> {
        let mut folders: Vec<&str> = Vec::new();
        for stop in self.stops.iter().rev() {
            if !folders.iter().any(|kept| same_folder(kept, &stop.folder)) {
                folders.push(&stop.folder);
            }
        }
        folders
    }

    /// The latest place of `folder`.
    pub(super) fn find(&self, folder: &str) -> Option<usize> {
        (self.stops.iter()).rposition(|stop| same_folder(&stop.folder, folder))
    }

    /// The person leaves the shown folder with `focus` focused.
    pub(super) fn leave(&mut self, focus: Option<Box<[u16]>>) {
        if let Some(stop) = self.stops.get_mut(self.at) {
            stop.focus = focus;
        }
    }

    /// Adds `folder` after the shown one, which forgets the folders Forward
    /// went to; nothing when it is the shown one.
    pub(super) fn arrive(&mut self, folder: &str) {
        if (self.current()).is_some_and(|stop| same_folder(&stop.folder, folder)) {
            return;
        }
        self.stops.truncate(self.at + 1);
        self.stops.push(Stop {
            folder: folder.to_owned(),
            focus: None,
        });
        if self.stops.len() > LONGEST {
            self.stops.remove(0);
        }
        self.at = self.stops.len() - 1;
    }

    /// Goes to the stop `at`, which opened as `folder`.
    pub(super) fn go(&mut self, at: usize, folder: &str) {
        if at < self.stops.len() {
            self.at = at;
        }
        self.settle(folder);
    }

    /// The shown stop opened as `folder`: another one when its own folder is
    /// gone and the nearest folder above it opened.
    pub(super) fn settle(&mut self, folder: &str) {
        match self.stops.get_mut(self.at) {
            Some(stop) if same_folder(&stop.folder, folder) => {}
            Some(stop) => {
                *stop = Stop {
                    folder: folder.to_owned(),
                    focus: None,
                }
            }
            None => *self = Trail::new(folder.to_owned()),
        }
    }
}
