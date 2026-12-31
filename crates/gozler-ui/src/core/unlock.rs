//! What the Unlock dialog proposes and says (DESIGN.md: Unlock): which
//! programs hold the items, how each lets go of them, and what that leads
//! to. `app::work::unlock` finds the programs, and carries out what this
//! decides.

use super::captions::{BoxButton, Guard, Question, QuestionBody};
use super::file_operations::{retries::Retrial, text_of};
use super::glyph::{Cell, Glyph, Icon, Tone};
use super::model::Column;
use super::text::{Numbers, Strings, name_of, path_part, without_access_key};
use gozler_fileops::{Reason, Request};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const FILE_NOT_FOUND: u32 = 2;
pub(crate) const ACCESS_DENIED: u32 = 5;
pub(crate) const SHARING_VIOLATION: u32 = 32;
const LOCK_VIOLATION: u32 = 33;
const USER_MAPPED_FILE: u32 = 1224;

/// The most items that the lower list names, because each row costs the
/// window some calls, and a large folder can hold any number.
const MOST_NAMED: usize = 1000;

/// What the dialog is open for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// The person tries listed files again, and programs hold some of them.
    Retry(Arc<Retrial>),
    /// The person asked who uses the selection: `one` when it is one item.
    Unlock { one: Option<String> },
}

impl Purpose {
    pub(crate) fn is_retry(&self) -> bool {
        matches!(self, Purpose::Retry(_))
    }

    /// The caption key of the main button, which is also the dialog's title.
    pub(crate) fn command(&self) -> &'static str {
        match self {
            Purpose::Retry(_) => "operations_page.retry",
            Purpose::Unlock { .. } => "unlock.title",
        }
    }

    pub(crate) fn glyph(&self) -> Glyph {
        match self {
            Purpose::Retry(_) => Glyph::Refresh,
            Purpose::Unlock { .. } => Glyph::Unlock,
        }
    }

    /// The caption key of the button that leaves the dialog.
    pub(crate) fn dismiss(&self) -> &'static str {
        if self.is_retry() {
            "button.cancel"
        } else {
            "button.close"
        }
    }

    pub(crate) fn dismiss_tip(&self) -> &'static str {
        match self {
            Purpose::Retry(_) => "unlock.tip_cancel_retry",
            Purpose::Unlock { .. } => "unlock.tip_close",
        }
    }

    pub(crate) fn main_tip(&self) -> &'static str {
        match self {
            Purpose::Retry(_) => "unlock.tip_retry",
            Purpose::Unlock { .. } => "unlock.tip_unlock",
        }
    }
}

/// Whether a program that uses an item can be the `reason` it stayed.
/// Windows answers "access denied" both for a missing permission and for a
/// program that runs or a folder with an open file in it.
fn may_be_held(reason: Reason) -> bool {
    matches!(reason, Reason::Failed(code) if code == ACCESS_DENIED || is_held(code))
}

/// Whether a program can be why an operation for `request` lists a file with
/// `reason`. A copy reads its files, which a program that runs from one does
/// not hinder, so "access denied" is a missing permission there.
pub(super) fn may_hold(request: &Request, reason: Reason) -> bool {
    match request {
        Request::Copy { .. } => matches!(reason, Reason::Failed(code) if is_held(code)),
        _ => may_be_held(reason),
    }
}

/// Whether Windows' error `code` says that a program uses the item.
pub(super) fn is_held(code: u32) -> bool {
    matches!(code, SHARING_VIOLATION | LOCK_VIOLATION | USER_MAPPED_FILE)
}

/// What a search is about.
#[derive(Clone, Debug)]
pub(crate) enum Asked {
    /// The selection.
    Selection(Arc<Vec<PathBuf>>),
    /// The files of a Retry that a program can hold.
    Retry(Arc<Retrial>),
}

impl Asked {
    /// How many paths a pass over it reads.
    pub(crate) fn size(&self) -> usize {
        match self {
            Asked::Selection(paths) => paths.len(),
            Asked::Retry(retrial) => usize::try_from(retrial.count()).unwrap_or(usize::MAX),
        }
    }

    pub(crate) fn items(&self) -> Vec<PathBuf> {
        match self {
            Asked::Selection(paths) => paths.to_vec(),
            // One that no program holds any more is tried again like the rest.
            Asked::Retry(retrial) => retrial.held().cloned().collect(),
        }
    }
}

/// How a program uses an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Open {
        writes: bool,
    },
    /// The folder a program works in.
    CurrentFolder,
    /// The program itself.
    RunsFrom,
    /// A library.
    Loaded,
    /// A disk image that Windows mounted.
    Disk,
}

impl Use {
    /// Whether the item can be taken from a program that keeps running.
    pub(crate) fn can_unlock(self) -> bool {
        matches!(self, Use::Open { .. } | Use::CurrentFolder)
    }

    fn label(self) -> &'static str {
        match self {
            Use::Open { .. } => "unlock.use_open",
            Use::CurrentFolder => "unlock.use_folder",
            Use::RunsFrom => "unlock.use_running",
            Use::Loaded => "unlock.use_loaded",
            Use::Disk => "unlock.use_disk",
        }
    }
}

/// One file or folder that a program uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lock {
    pub(crate) path: PathBuf,
    /// Its NT path, by which a handle is found again.
    pub(crate) device_path: Vec<u16>,
    pub(crate) is_folder: bool,
    pub(crate) usage: Use,
    /// The program's handles to it; none when Windows shows them only to an
    /// administrator.
    pub(crate) handles: Vec<usize>,
    /// The index in [`Found::items`] of the item it keeps in place.
    pub(crate) item: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    App {
        /// It has a window that can be asked to close.
        window: bool,
    },
    /// File Explorer's process that also draws the taskbar and the desktop.
    /// Its windows close without its end, so only that frees a library.
    Shell,
    /// A process of these services, all of which can be stopped.
    Service { names: Vec<String> },
    /// Windows itself, which nothing here can make let go.
    System,
    /// This window, whose transfer or view the person ends themself.
    Own,
}

impl Kind {
    /// Whether a press can make it let go.
    fn can_free(&self) -> bool {
        !matches!(self, Kind::System | Kind::Own)
    }
}

/// A running process, which a later process with the same id is not, unless
/// it runs the same program.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Process {
    pub(crate) id: u32,
    /// The NT path of its program; empty for Windows' own process.
    pub(crate) image: Vec<u16>,
}

/// A program that uses at least one of the items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) process: Process,
    pub(crate) name: String,
    pub(crate) path: Option<String>,
    /// The account it runs as, when that is another person's.
    pub(crate) user: Option<String>,
    pub(crate) kind: Kind,
    pub(crate) needs_administrator: bool,
    pub(crate) locks: Vec<Lock>,
}

/// Who uses what.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) programs: Vec<Program>,
    /// The items asked about, or those of them that some program uses.
    pub(crate) items: Vec<PathBuf>,
    pub(crate) unchecked: Unchecked,
}

/// What a search for programs could not look into, so an item can be in use
/// without a row that says so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Unchecked {
    /// How many items did not open, and Windows' error code for the first.
    pub(crate) unopened: Option<(u64, u32)>,
    /// How many programs, and why.
    pub(crate) programs: Option<(u64, Cause)>,
    /// Windows did not give the whole list of open files in time.
    pub(crate) late: bool,
}

/// Why programs were not looked into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// Windows lets nothing look into them, not even the service.
    Protected,
    ServiceStopped,
    ServiceTooOld,
    ServiceFailed,
    /// The files are on a network share, where only this process looks.
    Network,
}

impl Unchecked {
    /// Whether the search can have missed a program that an earlier one saw.
    /// What Windows protects, no search sees.
    fn may_miss(self) -> bool {
        self.late || (self.programs).is_some_and(|(_, cause)| cause != Cause::Protected)
    }

    /// A line for each fact. The dialog has room for one, so what Windows
    /// always protects comes last.
    pub(crate) fn lines(self, words: &Words) -> Vec<String> {
        let unopened = (self.unopened).map(|(count, code)| {
            words.count(
                "unlock.unchecked_unopened",
                count,
                &[&(words.windows)(code)],
            )
        });
        let late = self.late.then(|| words.text("unlock.unchecked_late"));
        let programs = self.programs.map(|(count, cause)| {
            let key = match cause {
                Cause::Protected => "unlock.unchecked_protected",
                Cause::ServiceStopped => "unlock.unchecked_stopped",
                Cause::ServiceTooOld => "unlock.unchecked_too_old",
                Cause::ServiceFailed => "unlock.unchecked_failed",
                Cause::Network => "unlock.unchecked_network",
            };
            words.count(key, count, &[])
        });
        let rest = if matches!(self.programs, Some((_, Cause::Protected))) {
            [late, programs]
        } else {
            [programs, late]
        };
        unopened
            .into_iter()
            .chain(rest.into_iter().flatten())
            .collect()
    }
}

/// How a program lets go of what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Way {
    // In the order a press works through them: a program that can refuse
    // comes first, so a Cancel there leaves the others running.
    /// Its windows close, as with their Close button.
    Close,
    /// Its handles are closed while it keeps running.
    Unlock,
    /// Its services stop.
    Stop,
    /// The process ends at once.
    End,
}

/// Why a program still holds what a press was to free.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The person kept it open in the question it asked.
    Cancelled,
    /// The person said No to administrator permission.
    Declined,
    /// Windows refused, with this error code.
    Failed(u32),
}

/// What a press does with one lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    Take,
    Leave,
    /// The program has let go of it.
    Gone,
}

/// A program's row, which stays while the dialog is open, so that a program
/// that lets go never moves the row below it.
struct Holder {
    program: Program,
    /// One for each of the program's locks.
    holds: Vec<Hold>,
    /// What the person chose with Change.
    way: Option<Way>,
    done: Option<Way>,
    refusal: Option<Refusal>,
}

impl Holder {
    fn locks(&self) -> impl Iterator<Item = (Hold, &Lock)> {
        self.holds.iter().copied().zip(&self.program.locks)
    }

    fn held(&self) -> impl Iterator<Item = &Lock> {
        (self.locks()).filter_map(|(hold, lock)| (hold != Hold::Gone).then_some(lock))
    }

    fn taken(&self) -> impl Iterator<Item = &Lock> {
        (self.locks()).filter_map(|(hold, lock)| (hold == Hold::Take).then_some(lock))
    }

    fn holds_any(&self) -> bool {
        self.held().next().is_some()
    }

    fn takes_any(&self) -> bool {
        self.taken().next().is_some()
    }

    /// Whether a press takes some of what it holds and leaves the rest.
    fn is_partly_taken(&self) -> bool {
        self.takes_any() && self.holds.contains(&Hold::Leave)
    }

    fn has_window(&self) -> bool {
        matches!(self.program.kind, Kind::App { window: true } | Kind::Shell)
    }

    fn is_shell(&self) -> bool {
        self.program.kind == Kind::Shell
    }

    fn ways(&self) -> Vec<Way> {
        match self.program.kind {
            Kind::System | Kind::Own => Vec::new(),
            Kind::Service { .. } => vec![Way::Stop],
            Kind::App { .. } | Kind::Shell => {
                let unlocks = self.held().all(|lock| lock.usage.can_unlock());
                [
                    (self.has_window() && !self.is_shell()).then_some(Way::Close),
                    unlocks.then_some(Way::Unlock),
                    Some(Way::End),
                ]
                .into_iter()
                .flatten()
                .collect()
            }
        }
    }

    /// What the person chose with Change, while the program can still let go
    /// that way.
    fn chosen(&self) -> Option<Way> {
        self.way.filter(|way| self.ways().contains(way))
    }

    /// The way that disturbs the program and its work least.
    fn gentlest(&self, deleting: bool) -> Option<Way> {
        let ways = self.ways();
        // Without its file, a program with a window may fail to save.
        let saves = self.has_window() && writes(self.held()) && !deleting;
        if ways.contains(&Way::Unlock) && !saves {
            return Some(Way::Unlock);
        }
        ways.first().copied()
    }

    fn set(&mut self, hold: Hold) {
        for each in self.holds.iter_mut().filter(|each| **each != Hold::Gone) {
            *each = hold;
        }
    }
}

/// Whether a program may write one of `locks`. Without a handle to it,
/// nobody knows, so it counts.
fn writes<'a>(mut locks: impl Iterator<Item = &'a Lock>) -> bool {
    locks.any(|lock| match lock.usage {
        Use::Open { writes } => writes || lock.handles.is_empty(),
        _ => false,
    })
}

/// The programs that a press acts on, by their rows.
struct Plan {
    on: Vec<bool>,
}

/// What a press does with one program, as the thread that does it needs it,
/// also in the copy that runs as administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Order {
    pub(crate) process: Process,
    pub(crate) way: Way,
    /// The services to stop.
    pub(crate) services: Vec<String>,
    pub(crate) files: Vec<HeldFile>,
}

/// A file or folder that an [`Order`] takes from its program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HeldFile {
    /// Its NT path.
    pub(crate) path: Vec<u16>,
    /// The program's handles to it, as far as they are known.
    pub(crate) handles: Vec<usize>,
}

/// One program's part of a press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) row: usize,
    pub(crate) way: Way,
    /// The indexes of the program's locks to take.
    pub(crate) locks: Vec<usize>,
}

/// A row of either list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) cells: [Cell; 3],
    /// `None` for a row without a check box.
    pub(crate) checked: Option<bool>,
}

/// Every icon that a row shows.
pub(crate) const ICONS: &[Icon] = &[
    (Glyph::Favicon, Tone::Plain),
    (Glyph::CommandPrompt, Tone::Plain),
    (Glyph::Processing, Tone::Plain),
    (Glyph::HardDrive, Tone::Plain),
    (Glyph::Folder, Tone::Plain),
    (Glyph::Page, Tone::Plain),
    (Glyph::Accept, Tone::Plain),
    (Glyph::Cancel, Tone::Plain),
    (Glyph::Lock, Tone::Plain),
    (Glyph::Refresh, Tone::Plain),
    (Glyph::Unlock, Tone::Plain),
    (Glyph::Warning, Tone::Caution),
];

/// What the texts are written with.
pub(crate) struct Words<'a> {
    pub(crate) strings: &'a Strings,
    pub(crate) numbers: &'a dyn Numbers,
    /// Windows' text for an error code.
    pub(crate) windows: &'a dyn Fn(u32) -> String,
}

impl Words<'_> {
    pub(crate) fn text(&self, key: &str) -> String {
        self.strings.text(key).to_owned()
    }

    pub(crate) fn count(&self, key: &str, count: u64, args: &[&str]) -> String {
        self.strings.count(key, count, self.numbers, args)
    }

    fn items(&self, count: usize) -> String {
        self.count("file_operations.size_items", count as u64, &[])
    }
}

/// The dialog's state: what is held, and what a press does about it.
pub(crate) struct Proposal {
    purpose: Purpose,
    holders: Vec<Holder>,
    items: Vec<PathBuf>,
    unchecked: Unchecked,
    /// The row at work, once that has taken long enough to say so.
    working: Option<usize>,
}

impl Proposal {
    pub(crate) fn new(purpose: Purpose, found: Found) -> Proposal {
        let mut proposal = Proposal {
            purpose,
            holders: Vec::new(),
            items: Vec::new(),
            unchecked: Unchecked::default(),
            working: None,
        };
        proposal.accept(found);
        (proposal.holders).sort_by_key(|holder| !holder.program.kind.can_free());
        proposal
    }

    /// Takes over what a new search found. The rows and what the person
    /// ticked stay; a program not seen before gets a row below them.
    pub(crate) fn accept(&mut self, mut found: Found) {
        if found.unchecked.may_miss() {
            self.keep_unseen(&mut found);
        }
        self.items = found.items;
        self.unchecked = found.unchecked;

        let mut programs = found.programs;
        for holder in &mut self.holders {
            let again = (programs.iter())
                .position(|program| program.process == holder.program.process)
                .map(|index| programs.remove(index));
            match again {
                None => holder.holds.fill(Hold::Gone),
                Some(program) => {
                    let left: HashSet<&PathBuf> = (holder.locks())
                        .filter_map(|(hold, lock)| (hold == Hold::Leave).then_some(&lock.path))
                        .collect();
                    // What it opened since goes with the rest only when
                    // some of that was ticked.
                    let leaves =
                        !program.kind.can_free() || holder.holds_any() && !holder.takes_any();
                    // A program that the person keeps running does not end
                    // for a file that only its end frees.
                    let unlocks = holder.is_partly_taken() || holder.chosen() == Some(Way::Unlock);
                    let program = in_order(program);
                    holder.holds = (program.locks.iter())
                        .map(|lock| {
                            let stays = unlocks && !lock.usage.can_unlock();
                            if leaves || stays || left.contains(&lock.path) {
                                Hold::Leave
                            } else {
                                Hold::Take
                            }
                        })
                        .collect();
                    holder.program = program;
                    holder.done = None;
                }
            }
        }
        for program in programs {
            let mut holder = Holder {
                holds: vec![Hold::Take; program.locks.len()],
                program: in_order(program),
                way: None,
                done: None,
                refusal: None,
            };
            // The person who only asks who uses an item has not asked for
            // anything to close.
            let leaves =
                !self.purpose.is_retry() && holder.gentlest(self.deletes()) != Some(Way::Unlock);
            if leaves || !holder.program.kind.can_free() {
                holder.set(Hold::Leave);
            }
            self.holders.push(holder);
        }
    }

    /// Adds to `found` what the rows hold and that search did not see. The
    /// next check of [`Proposal::watched`] tells what of it is free.
    fn keep_unseen(&self, found: &mut Found) {
        let mut items: HashMap<PathBuf, usize> = (found.items.iter().enumerate())
            .map(|(index, item)| (item.clone(), index))
            .collect();
        for holder in &self.holders {
            let again = (found.programs.iter())
                .position(|program| program.process == holder.program.process);
            let mut unseen = Vec::new();
            for lock in holder.held() {
                let is_seen = again.is_some_and(|index| {
                    (found.programs[index].locks.iter()).any(|seen| seen.path == lock.path)
                });
                let item = &self.items[lock.item];
                let index = match items.get(item) {
                    _ if is_seen => continue,
                    Some(index) => *index,
                    None => {
                        found.items.push(item.clone());
                        items.insert(item.clone(), found.items.len() - 1);
                        found.items.len() - 1
                    }
                };
                unseen.push(Lock {
                    item: index,
                    ..lock.clone()
                });
            }
            match again {
                _ if unseen.is_empty() => {}
                Some(index) => found.programs[index].locks.append(&mut unseen),
                None => found.programs.push(Program {
                    locks: unseen,
                    ..holder.program.clone()
                }),
            }
        }
    }

    /// The programs let go of every lock that `still` does not hold any
    /// more, one answer for each of [`Proposal::watched`]. Whether anything
    /// changed.
    pub(crate) fn keep(&mut self, still: &[bool]) -> bool {
        let mut still = still.iter();
        let mut changed = false;
        let held = (self.holders.iter_mut())
            .flat_map(|holder| &mut holder.holds)
            .filter(|hold| **hold != Hold::Gone);
        for hold in held {
            if still.next() == Some(&false) {
                *hold = Hold::Gone;
                changed = true;
            }
        }
        changed
    }

    /// Everything still held, in the order that [`Proposal::keep`] takes the
    /// answers in.
    pub(crate) fn watched(&self) -> Vec<(Process, Lock)> {
        (self.holders.iter())
            .flat_map(|holder| {
                (holder.held()).map(|lock| (holder.program.process.clone(), lock.clone()))
            })
            .collect()
    }

    /// Whether everything goes on to be deleted, so no program has to save it.
    fn deletes(&self) -> bool {
        matches!(&self.purpose, Purpose::Retry(retrial) if retrial.only_deletes())
    }

    pub(crate) fn purpose(&self) -> &Purpose {
        &self.purpose
    }

    pub(crate) fn program(&self, row: usize) -> &Program {
        &self.holders[row].program
    }

    fn way(&self, row: usize) -> Option<Way> {
        let holder = &self.holders[row];
        // Only Unlock can free some items and not the others.
        if holder.is_partly_taken() {
            return Some(Way::Unlock);
        }
        (holder.chosen()).or_else(|| holder.gentlest(self.deletes()))
    }

    /// The choices of Change for the program in `row`, each with its
    /// caption, and which is current; empty when there is nothing to choose.
    pub(crate) fn choices(&self, words: &Words, row: usize) -> Vec<(Way, String, bool)> {
        let Some(holder) = self.holders.get(row).filter(|holder| holder.holds_any()) else {
            return Vec::new();
        };
        let ways = holder.ways();
        if ways.len() < 2 {
            return Vec::new();
        }
        let current = self.way(row);
        let caption = |way| match way {
            Way::Close => "unlock.menu_close",
            Way::Unlock => "unlock.menu_unlock",
            Way::Stop => "unlock.menu_stop",
            Way::End if holder.is_shell() => "unlock.menu_restart",
            Way::End if holder.has_window() => "unlock.menu_end_unsaved",
            Way::End if writes(holder.held()) => "unlock.menu_end_writes",
            Way::End => "unlock.menu_end",
        };
        (ways.into_iter())
            .map(|way| (way, words.text(caption(way)), current == Some(way)))
            .collect()
    }

    /// The person chose `way` in Change. Unlock keeps the items they ticked;
    /// every other way frees them all.
    pub(crate) fn choose(&mut self, row: usize, way: Way) {
        let holder = &mut self.holders[row];
        if way != Way::Unlock || !holder.takes_any() {
            holder.set(Hold::Take);
        }
        holder.way = Some(way);
        holder.refusal = None;
    }

    /// The person ticked or unticked the program in `row`.
    pub(crate) fn tick_program(&mut self, row: usize, ticked: bool) {
        let Some(holder) = self.holders.get_mut(row) else {
            return;
        };
        if holder.program.kind.can_free() {
            holder.set(if ticked { Hold::Take } else { Hold::Leave });
            holder.refusal = None;
        }
    }

    /// The person ticked or unticked the item in row `item` of the program
    /// in `row`. What only the end of its program frees goes with
    /// everything the program holds.
    pub(crate) fn tick_item(&mut self, row: usize, item: usize, ticked: bool) {
        let Some(index) = self.shown_locks(row).nth(item) else {
            return;
        };
        let holder = &mut self.holders[row];
        let unlocks = holder.program.locks[index].usage.can_unlock();
        match holder.program.kind {
            Kind::System | Kind::Own => return,
            Kind::Service { .. } => return self.tick_program(row, ticked),
            _ if ticked && !unlocks => return self.tick_program(row, true),
            Kind::App { .. } | Kind::Shell => {}
        }
        holder.holds[index] = if ticked { Hold::Take } else { Hold::Leave };
        holder.refusal = None;
        if holder.holds.contains(&Hold::Leave) {
            for (hold, lock) in holder.holds.iter_mut().zip(&holder.program.locks) {
                if *hold == Hold::Take && !lock.usage.can_unlock() {
                    *hold = Hold::Leave;
                }
            }
        }
    }

    /// The indexes of the locks that the lower list shows for `row`.
    fn shown_locks(&self, row: usize) -> impl Iterator<Item = usize> {
        (self.holders.get(row).into_iter())
            .flat_map(|holder| holder.holds.iter().enumerate())
            .filter_map(|(index, hold)| (*hold != Hold::Gone).then_some(index))
            .take(MOST_NAMED)
    }

    /// What a press acts on. For a Retry, a program is left alone when each of its items stays in use by another one, because
    /// closing it would gain nothing.
    fn plan(&self) -> Plan {
        let mut plan = Plan {
            on: self.holders.iter().map(Holder::takes_any).collect(),
        };
        while self.purpose.is_retry() {
            let stays = self.stays(&plan);
            let on: Vec<bool> = (self.holders.iter().zip(&plan.on))
                .map(|(holder, on)| *on && holder.taken().any(|lock| !stays[lock.item]))
                .collect();
            if on == plan.on {
                break;
            }
            plan.on = on;
        }
        plan
    }

    /// For each item, whether it stays after a press.
    fn stays(&self, plan: &Plan) -> Vec<bool> {
        let mut stays = vec![false; self.items.len()];
        for (holder, on) in self.holders.iter().zip(&plan.on) {
            for (hold, lock) in holder.locks() {
                if hold == Hold::Leave || hold == Hold::Take && !on {
                    stays[lock.item] = true;
                }
            }
        }
        stays
    }

    /// How many items a press does and how many it leaves. A Retry counts a
    /// file for each operation that tries it again.
    fn outcome(&self, plan: &Plan) -> (u64, u64) {
        let stays = self.stays(plan);
        let count = |weight: &dyn Fn(&Path) -> u64| -> u64 {
            (self.items.iter().zip(&stays))
                .filter(|(_, stays)| **stays)
                .map(|(item, _)| weight(item))
                .sum()
        };
        let (all, stay) = match &self.purpose {
            Purpose::Unlock { .. } => (self.in_use(), count(&|_| 1)),
            Purpose::Retry(retrial) => (retrial.count(), count(&|item| retrial.times(item))),
        };
        (all.saturating_sub(stay), stay)
    }

    /// The files that a program still holds, which a Retry leaves alone.
    pub(crate) fn kept(&self) -> HashSet<PathBuf> {
        (self.items_in_use().into_iter())
            .map(|item| self.items[item].clone())
            .collect()
    }

    fn items_in_use(&self) -> HashSet<usize> {
        (self.holders.iter())
            .flat_map(Holder::held)
            .map(|lock| lock.item)
            .collect()
    }

    pub(crate) fn is_held(&self) -> bool {
        self.holders.iter().any(Holder::holds_any)
    }

    /// Whether a press on `row` can lose unsaved work, or stops a service
    /// that others use.
    fn is_risky(&self, row: usize) -> bool {
        let holder = &self.holders[row];
        match self.way(row) {
            Some(Way::Stop) => true,
            Some(Way::End) => holder.has_window() || writes(holder.taken()),
            Some(Way::Unlock) => writes(holder.taken()) && !(holder.has_window() && self.deletes()),
            Some(Way::Close) | None => false,
        }
    }

    fn acted_on(&self) -> impl Iterator<Item = usize> {
        let plan = self.plan();
        (0..self.holders.len()).filter(move |row| plan.on[*row])
    }

    /// Whether the main button has anything to do.
    pub(crate) fn can_press(&self) -> bool {
        let plan = self.plan();
        plan.on.contains(&true) || self.outcome(&plan).0 > 0
    }

    /// Whether `Enter` may press the main button: never when work could be
    /// lost.
    pub(crate) fn is_safe(&self) -> bool {
        self.can_press() && !self.acted_on().any(|row| self.is_risky(row))
    }

    /// Whether Windows asks the person after a press: to free a program, or to
    /// run denied files again.
    pub(crate) fn needs_administrator(&self) -> bool {
        matches!(&self.purpose, Purpose::Retry(retrial) if retrial.needs_administrator())
            || (self.acted_on()).any(|row| self.holders[row].program.needs_administrator)
    }

    /// The steps of a press, in their order.
    pub(crate) fn steps(&self) -> Vec<Step> {
        let mut steps: Vec<Step> = (self.acted_on())
            .filter_map(|row| {
                Some(Step {
                    row,
                    way: self.way(row)?,
                    locks: (self.holders[row].holds.iter().enumerate())
                        .filter_map(|(index, hold)| (*hold == Hold::Take).then_some(index))
                        .collect(),
                })
            })
            .collect();
        steps.sort_by_key(|step| step.way);
        steps
    }

    /// `step` for the thread that does it.
    pub(crate) fn order(&self, step: &Step) -> Order {
        let program = &self.holders[step.row].program;
        Order {
            process: program.process.clone(),
            way: step.way,
            services: match &program.kind {
                Kind::Service { names } => names.clone(),
                _ => Vec::new(),
            },
            files: (step.locks.iter())
                .map(|&lock| &program.locks[lock])
                .map(|lock| HeldFile {
                    path: lock.device_path.clone(),
                    handles: lock.handles.clone(),
                })
                .collect(),
        }
    }

    /// Asked before a press that ends a program with a window, which has no
    /// chance to save.
    pub(crate) fn end_question(&self, words: &Words) -> Option<Question> {
        let ending: Vec<usize> = (self.acted_on())
            .filter(|&row| self.holders[row].has_window() && self.way(row) == Some(Way::End))
            .collect();
        let count = ending.len() as u64;
        let first = &self.holders[*ending.first()?];
        let name = &first.program.name;
        let (instruction, body, confirm) = if count == 1 && first.is_shell() {
            (
                (words.strings).format("unlock.restart", &[name]),
                words.text("unlock.restart_body"),
                "unlock.restart_button",
            )
        } else {
            (
                words.count("unlock.end", count, &[name]),
                words.count("unlock.end_body", count, &[]),
                "unlock.end_button",
            )
        };
        Some(Question {
            title: without_access_key(&words.text(self.purpose.command())),
            instruction,
            body: QuestionBody::Text(body),
            footer: None,
            confirm: BoxButton::new(words.strings, confirm),
            cancel: BoxButton::new(words.strings, "button.cancel"),
            guard: Guard::Warning,
        })
    }

    /// A press begins: what stopped the last one is no longer news.
    pub(crate) fn begin(&mut self) {
        for holder in &mut self.holders {
            holder.refusal = None;
        }
    }

    /// Whether `row` is news.
    pub(crate) fn set_working(&mut self, row: Option<usize>) -> bool {
        std::mem::replace(&mut self.working, row) != row
    }

    /// `step` ended as `result`.
    pub(crate) fn end_step(&mut self, step: &Step, result: Result<(), Refusal>) {
        self.working = None;
        let holder = &mut self.holders[step.row];
        match result {
            Ok(()) if step.way == Way::Unlock => {
                for &lock in &step.locks {
                    holder.holds[lock] = Hold::Gone;
                }
            }
            Ok(()) => holder.holds.fill(Hold::Gone),
            Err(refusal) => holder.refusal = Some(refusal),
        }
        if !holder.holds_any() {
            holder.done = Some(step.way);
        }
    }

    /// Whether a program of the last press did not let go.
    pub(crate) fn has_refusal(&self) -> bool {
        self.holders.iter().any(|holder| holder.refusal.is_some())
    }

    /// How many items some program uses.
    pub(crate) fn in_use(&self) -> u64 {
        self.items_in_use().len() as u64
    }

    /// The rows of the programs.
    pub(crate) fn rows(&self) -> usize {
        self.holders.len()
    }

    /// The first row that still keeps an item in place.
    pub(crate) fn first_held(&self) -> usize {
        (self.holders.iter())
            .position(Holder::holds_any)
            .unwrap_or(0)
    }

    pub(crate) fn row_holds(&self, row: usize) -> bool {
        self.holders.get(row).is_some_and(Holder::holds_any)
    }

    /// The most rows that the lower list shows for any one row.
    pub(crate) fn most_items(&self) -> usize {
        (self.holders.iter())
            .map(|holder| holder.holds.len())
            .max()
            .unwrap_or(0)
    }
}

/// `program` with its locks in the order the lower list shows them: first
/// what only the end of the program frees, because that decides what happens
/// to it, and last Office's own `~$` files, which nobody looks for.
fn in_order(mut program: Program) -> Program {
    program.locks.sort_by_cached_key(|lock| {
        let name = file_name(&lock.path);
        (
            Reverse(!lock.usage.can_unlock()),
            name.starts_with("~$"),
            name.to_lowercase(),
        )
    });
    program
}

fn file_name(path: &Path) -> String {
    name_of(&text_of(path)).to_owned()
}

/// The folder that holds `path`, by Windows' rules on every system.
fn folder_of(path: &Path) -> String {
    let path = text_of(path);
    path_part(Column::Path, &path).map_or_else(String::new, |part| path[part].to_owned())
}

/// The texts.
impl Proposal {
    pub(crate) fn heading(&self, words: &Words) -> String {
        let one = match &self.purpose {
            Purpose::Retry(_) => None,
            Purpose::Unlock { one } => one.as_deref(),
        };
        let in_use = self.items_in_use();
        let count = self.in_use();
        match (in_use.iter().next(), one) {
            (None, _) => words.text("unlock.nothing_in_use"),
            (Some(&item), _) if count == 1 => {
                (words.strings).format("unlock.in_use_name", &[&file_name(&self.items[item])])
            }
            (_, Some(one)) => words.count("unlock.in_use_in", count, &[one]),
            (_, None) => words.count("unlock.in_use", count, &[]),
        }
    }

    /// The line that says what the lists can leave out, and why.
    pub(crate) fn unchecked(&self, words: &Words) -> Option<String> {
        self.unchecked.lines(words).into_iter().next()
    }

    /// The line that says what a press leads to.
    pub(crate) fn result(&self, words: &Words) -> String {
        let (done, stay) = self.outcome(&self.plan());
        let [all, some] = match self.purpose {
            Purpose::Retry(_) => ["unlock.all_retried", "unlock.some_retried"],
            Purpose::Unlock { .. } => ["unlock.all_unlocked", "unlock.some_unlocked"],
        };
        match (done, stay) {
            (0, _) => {
                let can_tick = (self.holders.iter()).any(|holder| {
                    holder.holds_any() && !holder.takes_any() && !holder.ways().is_empty()
                });
                if can_tick {
                    words.text("unlock.tick")
                } else {
                    String::new()
                }
            }
            (done, 0) => words.count(all, done, &[]),
            (done, stay) => (words.strings).format(
                "unlock.some_and_stay",
                &[
                    &words.count(some, done, &[]),
                    &words.count("unlock.stay_in_use", stay, &[]),
                ],
            ),
        }
    }

    /// The label of the lower list while `row` is selected.
    pub(crate) fn uses_label(&self, words: &Words, row: usize) -> String {
        let Some(holder) = self.holders.get(row) else {
            return String::new();
        };
        let key = if holder.holds_any() {
            "unlock.uses"
        } else {
            "unlock.uses_nothing"
        };
        (words.strings).format(key, &[&holder.program.name])
    }

    pub(crate) fn program_rows(&self, words: &Words) -> Vec<Row> {
        let plan = self.plan();
        let stays = self.stays(&plan);
        let rows = self.holders.iter().enumerate().map(|(row, holder)| {
            let program = &holder.program;
            let name = match &program.user {
                Some(user) => format!("{} ({user})", program.name),
                None => program.name.clone(),
            };
            let icon = match program.kind {
                Kind::App { window: true } | Kind::Shell | Kind::Own => Glyph::Favicon,
                Kind::App { window: false } => Glyph::CommandPrompt,
                Kind::Service { .. } => Glyph::Processing,
                Kind::System => Glyph::HardDrive,
            };
            let (mark, text) = self.status(words, row, plan.on[row], &stays);
            Row {
                cells: [
                    (Some((icon, Tone::Plain)), name),
                    (None, items_text(words, holder)),
                    (Some(mark), text),
                ],
                // What has let go stays ticked: that part is done.
                checked: (program.kind.can_free())
                    .then(|| holder.takes_any() || !holder.holds_any()),
            }
        });
        rows.collect()
    }

    /// What happens to the program in `row`, or what did.
    fn status(&self, words: &Words, row: usize, on: bool, stays: &[bool]) -> (Icon, String) {
        let holder = &self.holders[row];
        let calm = |glyph| (glyph, Tone::Plain);
        let caution = (Glyph::Warning, Tone::Caution);
        if !holder.holds_any() {
            let key = match holder.done {
                Some(Way::Close) | None => "unlock.done_close",
                Some(Way::Unlock) => "unlock.done_unlock",
                Some(Way::Stop) => "unlock.done_stop",
                Some(Way::End) if holder.is_shell() => "unlock.done_restart",
                Some(Way::End) => "unlock.done_end",
            };
            return (calm(Glyph::Accept), words.text(key));
        }
        let Some(way) = self.way(row) else {
            let key = if holder.program.kind == Kind::Own {
                "unlock.own_use"
            } else if holder.held().any(|lock| lock.usage == Use::Disk) {
                "unlock.disk"
            } else {
                "unlock.windows_uses"
            };
            return (caution, words.text(key));
        };
        if self.working == Some(row) {
            let key = match way {
                Way::Close => "unlock.busy_close",
                Way::Unlock => "unlock.busy_unlock",
                Way::Stop => "unlock.busy_stop",
                Way::End => "unlock.busy_end",
            };
            return (calm(Glyph::Refresh), words.text(key));
        }
        if !holder.takes_any() {
            let key = match way {
                Way::Close => "unlock.left_close",
                Way::Unlock => "unlock.left_unlock",
                Way::Stop => "unlock.left_stop",
                Way::End if holder.is_shell() => "unlock.left_restart",
                Way::End => "unlock.left_end",
            };
            return (calm(Glyph::Lock), words.text(key));
        }
        if let Some(refusal) = &holder.refusal {
            let text = match refusal {
                Refusal::Cancelled => words.text("unlock.cancelled"),
                Refusal::Declined => words.text("unlock.declined"),
                Refusal::Failed(code) => {
                    (words.strings).format("unlock.failed", &[&(words.windows)(*code)])
                }
            };
            return (caution, text);
        }
        if !on {
            let count = holder.taken().count() as u64;
            let text = match self.other_user_of(row, stays) {
                Some(other) => words.count("unlock.others_use", count, &[&other.name]),
                None => words.text("unlock.left_unlock"),
            };
            return (calm(Glyph::Lock), text);
        }
        let writes = writes(holder.taken());
        let key = match way {
            Way::Close if self.deletes() => "unlock.closes_deleting",
            Way::Close => "unlock.closes",
            Way::Unlock if !writes => "unlock.keeps_running",
            Way::Unlock if holder.has_window() && self.deletes() => "unlock.stays_open",
            Way::Unlock => "unlock.keeps_running_writes",
            Way::Stop => "unlock.stops",
            Way::End if holder.is_shell() => "unlock.restarts",
            Way::End if holder.has_window() => "unlock.ends_unsaved",
            Way::End if writes => "unlock.ends_writes",
            Way::End => "unlock.ends",
        };
        let glyph = match way {
            Way::Unlock => Glyph::Unlock,
            Way::Close | Way::Stop | Way::End => Glyph::Cancel,
        };
        let mark = if self.is_risky(row) {
            caution
        } else {
            calm(glyph)
        };
        (mark, words.text(key))
    }

    /// Another program that keeps an item of the program in `row` in place.
    fn other_user_of(&self, row: usize, stays: &[bool]) -> Option<&Program> {
        let items: HashSet<usize> = (self.holders[row].taken())
            .map(|lock| lock.item)
            .filter(|item| stays[*item])
            .collect();
        (self.holders.iter().enumerate())
            .filter(|(other, _)| *other != row)
            .find(|(_, other)| other.held().any(|lock| items.contains(&lock.item)))
            .map(|(_, other)| &other.program)
    }

    /// The lower list's rows while `row` is selected.
    pub(crate) fn item_rows(&self, words: &Words, row: usize) -> Vec<Row> {
        let Some(holder) = self.holders.get(row) else {
            return Vec::new();
        };
        let more = holder.held().count().saturating_sub(MOST_NAMED) as u64;
        let more = (more > 0).then(|| Row {
            cells: [
                (None, words.count("unlock.more", more, &[])),
                (None, String::new()),
                (None, String::new()),
            ],
            checked: None,
        });
        self.shown_locks(row)
            .map(|index| {
                let lock = &holder.program.locks[index];
                let icon = if lock.is_folder {
                    Glyph::Folder
                } else {
                    Glyph::Page
                };
                Row {
                    cells: [
                        (Some((icon, Tone::Plain)), file_name(&lock.path)),
                        (None, folder_of(&lock.path)),
                        (None, words.text(lock.usage.label())),
                    ],
                    checked: (holder.program.kind.can_free())
                        .then(|| holder.holds[index] == Hold::Take),
                }
            })
            .chain(more)
            .collect()
    }

    pub(crate) fn program_tip(&self, words: &Words, row: usize) -> Option<String> {
        let program = &self.holders.get(row)?.program;
        let path = program.path.as_ref().unwrap_or(&program.name);
        let id = program.process.id.to_string();
        Some(match &program.user {
            Some(user) => (words.strings).format("unlock.tip_program_user", &[path, &id, user]),
            None => (words.strings).format("unlock.tip_program", &[path, &id]),
        })
    }

    /// The full path of the item in row `item` while `row` is selected.
    pub(crate) fn item_tip(&self, row: usize, item: usize) -> Option<String> {
        let lock = self.shown_locks(row).nth(item)?;
        Some(text_of(&self.holders.get(row)?.program.locks[lock].path))
    }
}

fn items_text(words: &Words, holder: &Holder) -> String {
    let held: Vec<&Lock> = if holder.holds_any() {
        holder.held().collect()
    } else {
        holder.program.locks.iter().collect()
    };
    match held.as_slice() {
        [one] => file_name(&one.path),
        _ if holder.is_partly_taken() => {
            let taken = words.numbers.integer(holder.taken().count() as u64);
            words.count("unlock.some_items", held.len() as u64, &[&taken])
        }
        _ => words.items(held.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::file_operations::retries::tests::in_use;
    use super::super::text::tests::{English, english};
    use super::*;

    const WRITES: Use = Use::Open { writes: true };
    const READS: Use = Use::Open { writes: false };

    /// The program `id`, which uses each of `uses`' items.
    fn program(id: u32, window: bool, uses: &[(usize, Use)]) -> Program {
        Program {
            process: Process {
                id,
                image: Vec::new(),
            },
            name: format!("Program {id}"),
            path: None,
            user: None,
            kind: Kind::App { window },
            needs_administrator: false,
            locks: (uses.iter())
                .map(|&(item, usage)| Lock {
                    path: PathBuf::from(format!(r"C:\work\{item}.txt")),
                    device_path: Vec::new(),
                    is_folder: false,
                    usage,
                    handles: vec![4],
                    item,
                })
                .collect(),
        }
    }

    fn paths(items: usize) -> Vec<PathBuf> {
        (0..items)
            .map(|item| PathBuf::from(format!(r"C:\work\{item}.txt")))
            .collect()
    }

    fn retry(items: usize) -> Purpose {
        Purpose::Retry(in_use(&paths(items)))
    }

    fn proposal(purpose: Purpose, items: usize, programs: Vec<Program>) -> Proposal {
        Proposal::new(
            purpose,
            Found {
                programs,
                items: paths(items),
                unchecked: Unchecked::default(),
            },
        )
    }

    fn asked() -> Purpose {
        Purpose::Unlock { one: None }
    }

    fn acted_on(proposal: &Proposal) -> Vec<(usize, Way)> {
        (proposal.steps().iter())
            .map(|step| (step.row, step.way))
            .collect()
    }

    fn result(proposal: &Proposal) -> String {
        let strings = english();
        proposal.result(&Words {
            strings: &strings,
            numbers: &English,
            windows: &|code| code.to_string(),
        })
    }

    /// Closing a program for an item that another program keeps in place
    /// would cost the person that program and still not free the item.
    #[test]
    fn a_program_whose_only_item_stays_in_use_is_left_alone() {
        let programs = vec![
            program(1, true, &[(0, Use::Loaded)]),
            program(2, true, &[(0, READS), (1, READS)]),
        ];
        let mut proposal = proposal(retry(2), 2, programs);
        assert_eq!(acted_on(&proposal), [(0, Way::Close), (1, Way::Unlock)]);
        assert_eq!(result(&proposal), "Then 2 files are tried again.");

        proposal.tick_item(1, 0, false);
        assert_eq!(acted_on(&proposal), [(1, Way::Unlock)]);
        assert_eq!(
            result(&proposal),
            "Then 1 file is tried again, and 1 stays in use."
        );
    }

    /// A program that writes the file loses the person's work without it, so
    /// it is asked to close; when only asked who uses the file, nothing is
    /// ticked, and `Enter` never presses the button.
    #[test]
    fn a_program_that_can_lose_work_is_never_a_reflex_away() {
        let programs = || vec![program(1, true, &[(0, WRITES)])];
        let mut proposal = proposal(asked(), 1, programs());
        assert_eq!(acted_on(&proposal), []);
        assert!(!proposal.can_press());

        proposal.tick_program(0, true);
        assert_eq!(acted_on(&proposal), [(0, Way::Close)]);
        assert!(proposal.is_safe());
        proposal.choose(0, Way::Unlock);
        assert!(proposal.can_press() && !proposal.is_safe());
        proposal.choose(0, Way::End);
        assert!(proposal.can_press() && !proposal.is_safe());

        // A file that is deleted next needs no save.
        assert_eq!(proposal.holders[0].gentlest(true), Some(Way::Unlock));
    }

    /// The taskbar and the desktop end with File Explorer, and closing its
    /// windows frees no library.
    #[test]
    fn the_taskbar_never_ends_by_reflex() {
        let mut shell = program(1, true, &[(0, Use::Loaded)]);
        shell.kind = Kind::Shell;
        let proposal = proposal(retry(1), 1, vec![shell]);
        assert_eq!(acted_on(&proposal), [(0, Way::End)]);
        assert!(proposal.can_press() && !proposal.is_safe());
    }

    /// A search without the service sees fewer programs, so one that it
    /// leaves out can still hold the item.
    #[test]
    fn a_program_that_a_lesser_search_misses_stays() {
        let mut proposal = proposal(asked(), 1, vec![program(1, false, &[(0, READS)])]);
        let nothing = |cause| Found {
            unchecked: Unchecked {
                programs: Some((158, cause)),
                ..Unchecked::default()
            },
            ..Found::default()
        };
        proposal.accept(nothing(Cause::ServiceStopped));
        assert_eq!(proposal.in_use(), 1);
        proposal.accept(nothing(Cause::Protected));
        assert_eq!(proposal.in_use(), 0);
    }

    /// Only Unlock frees one item and not the next, and a library comes free
    /// only with the whole program.
    #[test]
    fn single_items_are_unlocked_and_a_library_takes_the_program_with_it() {
        let uses = [(0, Use::Loaded), (1, READS), (2, READS)];
        let mut proposal = proposal(asked(), 3, vec![program(1, false, &uses)]);
        proposal.tick_item(0, 1, true);
        assert_eq!(
            proposal.steps(),
            [Step {
                row: 0,
                way: Way::Unlock,
                locks: vec![1],
            }]
        );
        proposal.tick_item(0, 0, true);
        assert_eq!(
            proposal.steps(),
            [Step {
                row: 0,
                way: Way::End,
                locks: vec![0, 1, 2],
            }]
        );
        proposal.tick_item(0, 2, false);
        assert_eq!(proposal.steps()[0].locks, [1]);
    }
}
