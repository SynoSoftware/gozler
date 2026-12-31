//! Retry, Replace and Keep both (DESIGN.md: What the queue and its failed
//! files say): what an operation shows of its retries, and what one press of
//! a button runs again. `gozler_fileops::Request::can_retry` alone says which
//! files a button takes.

use super::page::{Tab, asked, entries, list};
use super::*;
use crate::core::captions::ButtonIcon;
use crate::core::unlock::may_hold;
use gozler_fileops::{Retried, Retry, Retrying};
use std::borrow::Cow;

/// The retry that `operation` shows: the one at work, or the first that
/// waits, else one that a crash cut.
pub(super) fn shown(operation: &Operation) -> Option<&Retrying> {
    let first = |fits: fn(&State) -> bool| operation.retries.iter().find(|one| fits(&one.state));
    first(|state| !matches!(state, State::Ended(_) | State::Interrupted))
        .or_else(|| first(|state| matches!(state, State::Interrupted)))
}

/// What `operation` does now, which is what the retry that it shows does. Its
/// own state stays ended, with the list of its files.
pub(crate) fn state(operation: &Operation) -> &State {
    shown(operation).map_or(&operation.state, |retry| &retry.state)
}

/// `operation` with what it does now as its state.
pub(super) fn work(operation: &Operation) -> Cow<'_, Operation> {
    match shown(operation) {
        None => Cow::Borrowed(operation),
        Some(retry) => Cow::Owned(Operation {
            state: retry.state.clone(),
            ..operation.clone()
        }),
    }
}

/// The id by which the work of `operation` is measured.
pub(super) fn id(operation: &Operation) -> OperationId {
    shown(operation).map_or(operation.id, |retry| retry.id)
}

/// How many failed files the retry that runs now did, which stay on the list
/// of `operation` until it ends. None while its items are not the files that
/// it was given, such as those of a folder.
pub(super) fn recovered(operation: &Operation) -> u64 {
    let done = |retry: &Retrying| {
        let State::Running(running) = &retry.state else {
            return None;
        };
        let is_exact = running.total?.items == retry.files.len() as u64;
        (is_exact && retry.how == Retry::Again)
            .then(|| running.items.saturating_sub(running.failures.len() as u64))
    };
    operation.retries.iter().filter_map(done).sum()
}

/// `operations` with each retry as an operation of its own, for what measures
/// and counts work.
pub(crate) fn split(operations: &[Operation]) -> Cow<'_, [Operation]> {
    if operations.iter().all(|one| one.retries.is_empty()) {
        return Cow::Borrowed(operations);
    }
    let mut all = Vec::with_capacity(operations.len() + 1);
    for operation in operations {
        all.extend(operation.retries.iter().map(|retry| Operation {
            id: retry.id,
            state: retry.state.clone(),
            retries: vec![retry.clone()],
            ..operation.clone()
        }));
        all.push(Operation {
            retries: Vec::new(),
            ..operation.clone()
        });
    }
    Cow::Owned(all)
}

/// Whether Windows asks the person now for the administrator rights of the
/// retry that `operation` shows.
pub(super) fn asks(operation: &Operation) -> bool {
    shown(operation)
        .is_some_and(|retry| retry.as_administrator && matches!(retry.state, State::Preparing))
}

/// What `operation` says while it prepares.
pub(super) fn preparing(operation: &Operation) -> &'static str {
    if asks(operation) {
        "operations_page.asks"
    } else {
        "file_operations.preparing"
    }
}

/// The drives of this PC whose denied files Retry runs as administrator. A
/// letter that stands for a share is none of them, and there is none where
/// Windows can't give the rights.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LocalDrives(HashSet<char>);

impl LocalDrives {
    /// Those of the drives with files that Windows denied, of which
    /// `is_local` holds.
    pub(crate) fn of<'a>(
        lists: impl Iterator<Item = (&'a Request, &'a Outcome)>,
        is_local: impl Fn(char) -> bool,
    ) -> LocalDrives {
        let mut letters = HashSet::new();
        for (request, outcome) in lists {
            for entry in &outcome.listed {
                if request.needs_administrator(entry) {
                    letters.extend(letters_of(entry));
                }
            }
        }
        letters.retain(|&letter| is_local(letter));
        LocalDrives(letters)
    }

    /// Whether Retry runs `entry` as administrator.
    fn need(&self, request: &Request, entry: &Listed) -> bool {
        // Most lists need no look at each file.
        !self.0.is_empty()
            && request.needs_administrator(entry)
            && letters_of(entry).all(|letter| self.0.contains(&letter))
    }
}

/// The drive letters of `entry` and of the folder where it was to go.
fn letters_of(entry: &Listed) -> impl Iterator<Item = char> + '_ {
    let folder = entry.to.as_ref().map(|to| &*to.folder);
    [Some(entry.path.as_path()), folder]
        .into_iter()
        .flatten()
        .filter_map(|path| path.to_string_lossy().chars().next())
        .map(|letter| letter.to_ascii_uppercase())
}

/// The operation whose row shows `id`, which can be a retry.
pub(crate) fn row_of(operations: &[Operation], id: OperationId) -> OperationId {
    (operations.iter())
        .find(|one| one.retries.iter().any(|retry| retry.id == id))
        .map_or(id, |one| one.id)
}

/// The files on an operation's list that its unfinished retries have, which
/// the queue leaves out of another press and of Clear. Built once for each
/// change of either, because both can hold 100,000 files.
#[derive(Debug, Default)]
pub(crate) struct Busy {
    /// Each with what the rows of its files say.
    retries: Vec<(OperationId, &'static str)>,
    /// For each listed file what its row says, or empty without a retry.
    files: Vec<Option<&'static str>>,
}

impl Busy {
    /// Of an operation that lists `listed` and has the unfinished `retries`.
    pub(super) fn of<'a>(retries: &[&Retrying], listed: impl Iterator<Item = &'a Listed>) -> Busy {
        if retries.is_empty() {
            return Busy::default();
        }
        let given: HashMap<Vec<u16>, &'static str> = (retries.iter())
            .flat_map(|retry| (retry.files.iter()).map(move |file| (key(&file.path), says(retry))))
            .collect();
        let has = |entry: &Listed| {
            let path = key(&entry.path);
            // A retry of a folder has what is listed in it too.
            std::iter::successors(Some(&path[..]), |path| {
                let end = path.iter().rposition(|&unit| unit == BACKSLASH)?;
                Some(&path[..end])
            })
            .find_map(|path| given.get(path).copied())
        };
        Busy {
            files: listed.map(has).collect(),
            retries: (retries.iter())
                .map(|retry| (retry.id, says(retry)))
                .collect(),
        }
    }

    /// Whether `retries` are still the same. The files of one never change.
    pub(super) fn is_of(&self, retries: &[&Retrying]) -> bool {
        (retries.iter().map(|retry| (retry.id, says(retry)))).eq(self.retries.iter().copied())
    }

    /// What the row of the file at `index` of the list says of its retry.
    pub(super) fn says(&self, index: usize) -> Option<&'static str> {
        self.files.get(index).copied().flatten()
    }

    /// What keeps the file at `index` of the list from the buttons.
    pub(super) fn hold(&self, index: usize) -> Hold {
        match self.says(index) {
            None => Hold::Free,
            Some(INTERRUPTED) => Hold::Cut,
            Some(_) => Hold::Retried,
        }
    }
}

const INTERRUPTED: &str = "file_operations.interrupted";

fn says(retry: &Retrying) -> &'static str {
    match retry.state {
        State::Interrupted => INTERRUPTED,
        _ => busy_text(retry.how),
    }
}

pub(super) fn unfinished(operation: &Operation) -> impl Iterator<Item = &Retrying> {
    (operation.retries.iter()).filter(|retry| !matches!(retry.state, State::Ended(_)))
}

const BACKSLASH: u16 = b'\\' as u16;

/// `path` as the engine compares paths, without the `\` that ends a drive's
/// root.
fn key(path: &Path) -> Vec<u16> {
    let mut key = fold(&units(path));
    while key.last() == Some(&BACKSLASH) {
        key.pop();
    }
    key
}

#[cfg(windows)]
pub(crate) fn units(path: &Path) -> Vec<u16> {
    std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect()
}

/// As on Windows, for CI's compile check, the only build of this crate
/// elsewhere.
#[cfg(not(windows))]
pub(crate) fn units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

/// What the row of a file that a retry has says.
pub(super) fn busy_text(how: Retry) -> &'static str {
    match how {
        Retry::Again => "operations_page.is_retrying",
        Retry::Replace => "operations_page.is_replacing",
        Retry::KeepBoth => "operations_page.is_keeping",
    }
}

/// What a retry does, before what [`subject`] says.
pub(super) fn doing(how: Retry) -> &'static str {
    match how {
        Retry::Again => "operations_page.retrying",
        Retry::Replace => "operations_page.replacing",
        Retry::KeepBoth => "operations_page.keeping_both",
    }
}

/// The file or the number of items that `retry` was given.
pub(super) fn subject(words: &Words, retry: &Retrying) -> String {
    entries(
        words.strings,
        words.numbers,
        retry.files.len(),
        retry.files.first().map(|one| &*one.path),
    )
}

/// "Retrying Music", and "Retrying" where that has no room, of the retry `id`;
/// `None` for an operation of its own.
pub(crate) fn caption(
    words: &Words,
    operations: &[Operation],
    id: OperationId,
) -> Option<[String; 2]> {
    let retry = (operations.iter().flat_map(|one| &one.retries)).find(|retry| retry.id == id)?;
    let activity = words.strings.format(
        "file_operations.running_label",
        &[words.strings.text(doing(retry.how)), &subject(words, retry)],
    );
    Some([activity, words.text(busy_text(retry.how))])
}

/// What retries came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Tried {
    pub(super) done: u64,
    pub(super) failed: u64,
    /// What a Cancel left as it was.
    untried: u64,
    /// The bytes that they copied.
    pub(super) bytes: u64,
    pub(super) cancelled: bool,
    /// Something ended them before their work was done: a Cancel, a full
    /// disk or a refusal.
    pub(super) stopped: bool,
}

impl Tried {
    /// Of `retry`, once it ended.
    pub(super) fn of(retry: &Retrying) -> Option<Tried> {
        let State::Ended(outcome) = &retry.state else {
            return None;
        };
        let Retried {
            done,
            failed,
            untried,
        } = retry.retried?;
        Some(Tried {
            done,
            failed,
            untried,
            bytes: outcome.bytes,
            cancelled: outcome.end == End::Cancelled,
            stopped: outcome.end != End::Complete,
        })
    }

    /// With what the `later` retry of the same operation came to.
    pub(super) fn then(self, later: Tried) -> Tried {
        Tried {
            cancelled: later.cancelled,
            stopped: later.stopped,
            ..self.plus(later)
        }
    }

    pub(super) fn plus(self, other: Tried) -> Tried {
        Tried {
            done: self.done + other.done,
            failed: self.failed + other.failed,
            untried: self.untried + other.untried,
            bytes: self.bytes + other.bytes,
            cancelled: self.cancelled || other.cancelled,
            stopped: self.stopped || other.stopped,
        }
    }

    /// "191 done, 13 failed again".
    pub(super) fn text(self, words: &Words) -> String {
        let done = words.count("operations_page.tried_done", self.done, &[]);
        [
            ("operations_page.tried_failed", self.failed),
            ("operations_page.tried_not", self.untried),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .fold(done, |all, (key, count)| {
            let next = words.count(key, count, &[]);
            words
                .strings
                .format("operations_page.comma", &[&all, &next])
        })
    }
}

/// Says that Retry takes none of the files, whose reasons differ or need no
/// words of their own.
const NEVER: &str = "operations_page.try_never";

/// Says that Retry takes none of a delete's files, as [`is_unknown`] says
/// why.
const UNKNOWN: &str = "operations_page.try_unknown";

/// Whether `entry` failed in a delete and Retry does not take it, because it
/// could not tell it from another item that got its name.
pub(super) fn is_unknown(request: &Request, entry: &Listed) -> bool {
    matches!(request, Request::Delete { .. })
        && matches!(entry.reason, Reason::Failed(_) | Reason::Refused(_))
        && !request.can_retry(entry, Retry::Again)
}

/// Why Retry does not take `entry`, as the key of its tooltip.
fn refusal(request: &Request, entry: &Listed) -> &'static str {
    match failed::Cause::of(request, entry.reason) {
        _ if request.can_retry(entry, Retry::Replace) => "operations_page.try_kept",
        _ if is_unknown(request, entry) => UNKNOWN,
        failed::Cause::Another => "operations_page.try_another",
        failed::Cause::TooLarge => "operations_page.try_too_large",
        failed::Cause::Link => "operations_page.try_link",
        _ => NEVER,
    }
}

/// What keeps a listed file from the buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    Free,
    /// A retry has it.
    Retried,
    /// A retry that was interrupted has it, until the person continues or
    /// dismisses that.
    Cut,
    /// Its operation still runs.
    Running,
}

/// How many of some listed files each button takes, and what the person hears
/// of them first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tries {
    files: u64,
    /// An unfinished retry has them already, so no other count has them.
    busy: u64,
    /// Of those: the retry was interrupted.
    cut: u64,
    /// Of those: a delete's, whose retry the Deletes tab shows.
    busy_deletes: u64,
    /// Their operation still runs, so no other count has them.
    later: u64,
    /// Of those: a copy's.
    later_copies: u64,
    /// For each [`Retry`], in its order.
    can: [u64; 3],
    /// Of those that Retry takes: a program can hold them.
    held: u64,
    /// Of those that Retry takes: it deletes them.
    deletes: u64,
    /// Of those that Retry takes: Windows asks for permission for them.
    denied: u64,
    /// The destination has a newer file.
    newer: u64,
    /// Why Retry does not take the others.
    refusal: Option<&'static str>,
}

impl Tries {
    pub(super) fn add(
        &mut self,
        request: &Request,
        entry: &Listed,
        hold: Hold,
        local: &LocalDrives,
    ) {
        self.files += 1;
        match hold {
            Hold::Free => {}
            Hold::Retried | Hold::Cut => {
                self.busy += 1;
                self.cut += u64::from(hold == Hold::Cut);
                self.busy_deletes += u64::from(is_delete(request));
                return;
            }
            Hold::Running => {
                self.later += 1;
                self.later_copies += u64::from(matches!(request, Request::Copy { .. }));
                return;
            }
        }
        let hows = [Retry::Again, Retry::Replace, Retry::KeepBoth];
        for (how, count) in hows.into_iter().zip(&mut self.can) {
            *count += u64::from(request.can_retry(entry, how));
        }
        if request.can_retry(entry, Retry::Again) {
            self.held += u64::from(may_hold(request, entry.reason));
            self.deletes += u64::from(matches!(request, Request::Delete { .. }));
            self.denied += u64::from(local.need(request, entry));
        } else {
            self.refuse(refusal(request, entry));
        }
        self.newer += u64::from(entry.reason == Reason::Skipped(Skipped::Newer));
    }

    fn refuse(&mut self, why: &'static str) {
        self.refusal = match self.refusal {
            Some(other) if other != why => Some(NEVER),
            _ => Some(why),
        };
    }

    pub(super) fn plus(self, other: Tries) -> Tries {
        let [again, replace, both] = self.can;
        let mut all = Tries {
            files: self.files + other.files,
            busy: self.busy + other.busy,
            cut: self.cut + other.cut,
            busy_deletes: self.busy_deletes + other.busy_deletes,
            later: self.later + other.later,
            later_copies: self.later_copies + other.later_copies,
            can: [
                again + other.can[0],
                replace + other.can[1],
                both + other.can[2],
            ],
            held: self.held + other.held,
            deletes: self.deletes + other.deletes,
            denied: self.denied + other.denied,
            newer: self.newer + other.newer,
            refusal: self.refusal,
        };
        if let Some(why) = other.refusal {
            all.refuse(why);
        }
        all
    }

    pub(super) fn busy(&self) -> u64 {
        self.busy
    }

    pub(super) fn has_files(&self) -> bool {
        self.files > 0
    }

    /// How many files nothing keeps from the buttons, which Clear takes.
    pub(crate) fn free(&self) -> u64 {
        self.files - self.busy - self.later
    }

    /// Why the buttons wait, as the line under the files says it. What helps
    /// says what each button does.
    pub(super) fn says(&self, words: &Words) -> Vec<String> {
        let busy =
            (self.busy > 0).then(|| words.count("operations_page.being_retried", self.busy, &[]));
        let waits = (self.free() == 0 && self.later > 0).then(|| {
            words.text(match self.waits_for_copies() {
                true => "operations_page.after_copy",
                false => "operations_page.after_operation",
            })
        });
        busy.into_iter().chain(waits).collect()
    }

    /// Whether the files of running work are all of copies.
    fn waits_for_copies(&self) -> bool {
        self.later_copies == self.later
    }

    /// The names of the tabs that show the unfinished retries.
    fn busy_on(&self, words: &Words) -> String {
        let tabs = [
            (self.busy > self.busy_deletes, Tab::Queue),
            (self.busy_deletes > 0, Tab::Deletes),
        ];
        let names: Vec<String> = (tabs.into_iter())
            .filter(|(has, _)| *has)
            .map(|(_, tab)| words.text(tab.name()))
            .collect();
        list(words, &names)
    }

    /// What the person does with files of several causes, or with files that
    /// a retry has; `None` for others of one cause, which decides it.
    pub(super) fn help(&self, words: &Words, is_one_cause: bool) -> Option<String> {
        let format = |key, count| (words.strings).format(key, &[&words.numbers.integer(count)]);
        if self.busy > 0 && self.free() == 0 {
            return Some(match self.cut {
                0 => (words.strings).format("operations_page.helps_busy", &[&self.busy_on(words)]),
                _ => self.cut_text(words),
            });
        }
        if is_one_cause && self.busy == 0 {
            return None;
        }
        let [again, replace, _] = self.can;
        let free = self.free();
        let does = match (again, replace) {
            (0, 0) => self.never().map(|why| words.text(why)),
            (0, _) => Some(format("operations_page.helps_replace", replace)),
            (_, 0) if self.later > 0 && self.deletes == again => {
                Some(format("operations_page.helps_delete", again))
            }
            (_, 0) if self.busy > 0 => Some(format("operations_page.helps_others", again)),
            (_, 0) if again == free && self.later == 0 => {
                Some(words.text("operations_page.helps_all"))
            }
            (_, 0) => Some(format("operations_page.helps_retry", again)),
            _ => {
                let number = |count| words.numbers.integer(count);
                let counts = [number(again), number(replace)];
                Some(
                    (words.strings).format("operations_page.helps_each", &[&counts[0], &counts[1]]),
                )
            }
        };
        let waits = (self.later > 0).then(|| {
            let key = match self.waits_for_copies() {
                true => "operations_page.helps_after_copy",
                false => "operations_page.helps_after_operation",
            };
            words.count(key, self.later, &[])
        });
        let says: Vec<String> = does.into_iter().chain(waits).collect();
        Some(says.join(" "))
    }

    /// Where the person goes on with an interrupted retry.
    fn cut_text(&self, words: &Words) -> String {
        (words.strings).format("operations_page.try_cut", &[&self.busy_on(words)])
    }

    /// Whether Retry can look for the program that holds a file. Of work that
    /// still runs nobody knows yet.
    pub(super) fn may_unlock(&self) -> bool {
        self.held > 0 || self.later > 0
    }

    /// Whether Retry runs files as administrator.
    pub(super) fn needs_administrator(&self) -> bool {
        self.denied > 0
    }

    /// Why Retry takes none of the files, as the key of one line; `None` while
    /// it takes some, or will.
    pub(super) fn never(&self) -> Option<&'static str> {
        (self.can(Retry::Again) == 0 && self.later == 0).then(|| match self.refusal {
            Some(UNKNOWN) => "operations_page.unknown_tip",
            why => why.unwrap_or(NEVER),
        })
    }

    /// How many files `how` takes.
    pub(crate) fn can(&self, how: Retry) -> u64 {
        self.can[how as usize]
    }

    pub(super) fn deletes(&self) -> bool {
        self.deletes > 0
    }

    /// The icon of the button `how`, whose own is `glyph`: the shield on a
    /// Retry for which Windows asks the person.
    pub(crate) fn icon(&self, how: Retry, glyph: Glyph) -> ButtonIcon {
        if how == Retry::Again && self.denied > 0 {
            ButtonIcon::Shield
        } else {
            ButtonIcon::Glyph(glyph)
        }
    }

    /// What the button `how` does with the files, or why it does nothing.
    pub(crate) fn tip(&self, words: &Words, how: Retry) -> String {
        let count = self.can(how);
        if count == 0 {
            return (self.held_up(words)).unwrap_or_else(|| {
                words.text(match how {
                    Retry::Again => self.refusal.unwrap_or(NEVER),
                    Retry::Replace | Retry::KeepBoth => "operations_page.try_not_kept",
                })
            });
        }
        let key = match how {
            Retry::Again => "operations_page.try_again",
            Retry::Replace => "operations_page.try_replace",
            Retry::KeepBoth => "operations_page.try_both",
        };
        let mut tip = words.count(key, count, &[]);
        if how == Retry::Again && self.held > 0 {
            tip.push('\n');
            tip.push_str(&words.count("operations_page.try_unlocks", self.held, &[]));
        }
        if how == Retry::Again && self.denied > 0 {
            tip.push('\n');
            tip.push_str(&words.count("operations_page.try_asks", self.denied, &[]));
        }
        tip
    }

    /// What Clear does with the files, or why it does nothing.
    pub(crate) fn clear_tip(&self, words: &Words) -> String {
        (self.held_up(words)).unwrap_or_else(|| words.text("operations_page.clear_files_tip"))
    }

    /// What keeps every file from every button.
    fn held_up(&self, words: &Words) -> Option<String> {
        if self.free() > 0 {
            return None;
        }
        Some(if self.files == 0 {
            words.text("operations_page.try_none")
        } else if self.cut > 0 {
            self.cut_text(words)
        } else if self.busy > 0 {
            words.text("operations_page.try_now")
        } else if self.waits_for_copies() {
            words.text("operations_page.try_after_copy")
        } else {
            words.text("operations_page.try_after_operation")
        })
    }
}

/// The listed files that a press acts on. There can be 100,000, so their
/// entries are read away from the window's thread.
#[derive(Debug)]
pub(crate) enum Chosen {
    /// These rows of the files, or all that are shown.
    Files(Arc<failed::Lists>, Option<Vec<usize>>),
    /// Everything that these operations list.
    Operations(Vec<(Operation, Arc<Busy>)>),
}

impl Chosen {
    pub(crate) fn count(&self) -> usize {
        match self {
            Chosen::Files(lists, rows) => rows.as_ref().map_or(lists.count(), Vec::len),
            Chosen::Operations(operations) => (operations.iter())
                .map(|(operation, _)| match &operation.state {
                    State::Ended(outcome) => outcome.listed.len(),
                    _ => 0,
                })
                .sum(),
        }
    }

    /// Gives `take` each file that no unfinished retry has.
    fn each(&self, mut take: impl FnMut(OperationId, &Request, &Listed)) {
        match self {
            Chosen::Files(lists, rows) => lists.each(rows.as_deref(), take),
            Chosen::Operations(operations) => {
                for (operation, busy) in operations {
                    let State::Ended(outcome) = &operation.state else {
                        continue;
                    };
                    for (index, entry) in outcome.listed.iter().enumerate() {
                        if busy.says(index).is_none() {
                            take(operation.id, &operation.request, entry);
                        }
                    }
                }
            }
        }
    }

    /// Whether the person sees work other than deletes among the files.
    fn shows_others(&self) -> bool {
        match self {
            Chosen::Files(lists, _) => lists.shows_others(),
            Chosen::Operations(operations) => {
                (operations.iter()).any(|(operation, _)| !is_delete(&operation.request))
            }
        }
    }

    /// The entries of each operation, for `Queue::clear`.
    pub(crate) fn entries(&self) -> HashMap<OperationId, HashSet<Listed>> {
        let mut entries: HashMap<_, HashSet<Listed>> = HashMap::new();
        self.each(|id, _, entry| {
            entries.entry(id).or_default().insert(entry.clone());
        });
        entries
    }
}

/// What one press runs again.
#[derive(Clone, Debug)]
pub(crate) struct Press {
    /// The files that run at once, because they need no answer.
    pub(crate) free: Arc<Retrial>,
    /// The files that a program can hold, which run once the person decided
    /// about that program.
    pub(crate) held: Arc<Retrial>,
    /// The files that it deletes stand among others.
    is_mixed: bool,
}

impl Press {
    pub(crate) fn of(chosen: &Chosen, how: Retry, local: &LocalDrives) -> Press {
        // A file waits for every operation that tries it again.
        let mut paths = HashSet::new();
        if how == Retry::Again {
            chosen.each(|_, request, entry| {
                if request.can_retry(entry, how) && may_hold(request, entry.reason) {
                    paths.insert(entry.path.clone());
                }
            });
        }
        let (mut free, mut held) = (Retrial::new(how), Retrial::new(how));
        chosen.each(|id, request, entry| {
            if !request.can_retry(entry, how) {
                return;
            }
            let is_held = paths.contains(&entry.path);
            let retrial = if is_held { &mut held } else { &mut free };
            if !(retrial.files.entry(id).or_default()).insert(entry.clone()) {
                return;
            }
            retrial.tries.add(request, entry, Hold::Free, local);
            if is_held {
                *retrial.held.entry(entry.path.clone()).or_default() += 1;
            }
        });
        Press {
            free: Arc::new(free),
            held: Arc::new(held),
            is_mixed: chosen.shows_others(),
        }
    }

    pub(crate) fn count(&self) -> u64 {
        self.free.count() + self.held.count()
    }

    /// What is asked first. Replace names every file that it writes over.
    /// Retry names those that it deletes when other files stand beside them,
    /// but not where only deletes are in sight, which the person agreed to.
    pub(crate) fn question(&self, words: &Words) -> Option<Question> {
        let count = self.count();
        let Tries { newer, deletes, .. } = self.free.tries.plus(self.held.tries);
        match self.free.how {
            Retry::Replace if count > 0 => Some(asked(
                words,
                words.text("operations_page.replace"),
                words.count("operations_page.replace_files", count, &[]),
                match newer {
                    0 => words.text("operations_page.replace_body"),
                    _ => words.count("operations_page.replace_newer", newer, &[]),
                },
            )),
            Retry::Again if deletes > 0 && self.is_mixed => Some(asked(
                words,
                words.text("operations_page.retry"),
                words.count("operations_page.retry_deletes", deletes, &[]),
                match deletes == count {
                    true => words.text("operations_page.retry_deletes_rest"),
                    false => words.count("operations_page.retry_deletes_body", count, &[]),
                },
            )),
            _ => None,
        }
    }
}

/// The files of a [`Press`] that run together.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Retrial {
    how: Retry,
    files: HashMap<OperationId, HashSet<Listed>>,
    tries: Tries,
    /// The files that a program can hold, each with how many operations try
    /// it again.
    held: HashMap<PathBuf, u64>,
}

impl Retrial {
    fn new(how: Retry) -> Retrial {
        Retrial {
            how,
            files: HashMap::new(),
            tries: Tries::default(),
            held: HashMap::new(),
        }
    }

    pub(crate) fn how(&self) -> Retry {
        self.how
    }

    pub(crate) fn count(&self) -> u64 {
        self.tries.can(self.how)
    }

    /// Whether every file is one that a delete left.
    pub(crate) fn only_deletes(&self) -> bool {
        self.tries.deletes > 0 && self.tries.deletes == self.count()
    }

    /// Whether Windows asks the person before it goes on.
    pub(crate) fn needs_administrator(&self) -> bool {
        self.tries.denied > 0
    }

    /// The files that a program can hold, each once.
    pub(crate) fn held(&self) -> impl ExactSizeIterator<Item = &PathBuf> {
        self.held.keys()
    }

    /// How many operations try `path` again.
    pub(crate) fn times(&self, path: &Path) -> u64 {
        self.held.get(path).copied().unwrap_or(1)
    }

    /// The files of each operation without those at `kept`, which a program
    /// still holds.
    pub(crate) fn without(
        &self,
        kept: &HashSet<PathBuf>,
    ) -> impl Iterator<Item = (OperationId, Cow<'_, HashSet<Listed>>)> {
        self.files.iter().map(move |(&id, files)| {
            let files = if kept.is_empty() {
                Cow::Borrowed(files)
            } else {
                let free = files.iter().filter(|entry| !kept.contains(&entry.path));
                Cow::Owned(free.cloned().collect())
            };
            (id, files)
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gozler_fileops::{Policy, Shortfalls};

    /// The Retry of the files at `paths`, which were in use.
    pub(crate) fn in_use(paths: &[PathBuf]) -> Arc<Retrial> {
        let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
        let listed: Vec<_> = (paths.iter())
            .map(|path| (&**path, Reason::Failed(32)))
            .collect();
        let chosen = Chosen::Operations(vec![(copy(1, &listed), Arc::default())]);
        Press::of(&chosen, Retry::Again, &LocalDrives::default()).held
    }

    fn copy(n: u64, listed: &[(&str, Reason)]) -> Operation {
        // Its destination is typed, so its rows need no place of their own.
        let listed = (listed.iter())
            .map(|&(path, reason)| Listed::new(PathBuf::from(path), reason))
            .collect();
        Operation {
            id: OperationId::for_tests(n),
            folder: SourcesFolder::Pending,
            request: Arc::new(Request::Copy {
                policy: Policy::default(),
                sources: vec![PathBuf::from(r"C:\f")],
                destination: Destination::Typed(PathBuf::from(r"D:\Backup")),
                left_out: Vec::new(),
            }),
            state: State::Ended(Arc::new(Outcome::new(
                End::Complete,
                9,
                0,
                listed,
                Shortfalls::default(),
            ))),
            restored: false,
            asks: false,
            editable: false,
            can_continue: false,
            removed: false,
            devices: Vec::new(),
            retries: Vec::new(),
        }
    }

    /// A file that needs no answer must not wait for the person who frees
    /// another one. Unlock lists a file once, and a wrong count says that fewer
    /// files are tried again than are. A file of a program that was not ticked
    /// would fail again if it went along.
    #[test]
    fn a_file_of_two_operations_is_held_once_and_tried_twice() {
        let (book, other) = (r"C:\f\Book.xlsx", r"C:\f\other.txt");
        let in_use = Reason::Failed(32);
        let operations = [
            copy(1, &[(book, in_use), (other, Reason::Failed(1117))]),
            copy(2, &[(book, in_use)]),
        ];
        let chosen = (operations.into_iter())
            .map(|one| (one, Arc::default()))
            .collect();
        let chosen = Chosen::Operations(chosen);
        let press = Press::of(&chosen, Retry::Again, &LocalDrives::default());
        let paths = |retrial: &Retrial, kept: &HashSet<PathBuf>| -> Vec<PathBuf> {
            (retrial.without(kept))
                .flat_map(|(_, files)| files.into_owned())
                .map(|entry| entry.path)
                .collect()
        };
        assert_eq!(paths(&press.free, &HashSet::new()), [Path::new(other)]);
        let held = &press.held;
        assert_eq!(held.held().collect::<Vec<_>>(), [Path::new(book)]);
        assert_eq!((held.count(), held.times(Path::new(book))), (2, 2));
        assert_eq!(
            paths(held, &HashSet::from([PathBuf::from(book)])),
            [] as [&Path; 0]
        );
    }

    /// While a retry runs, its row must say what the retry does and keep the
    /// list of its files, and two counted at once would let Cancel miss one.
    #[test]
    fn an_operation_shows_the_retry_at_work() {
        let retry = |n: u64, state: State| Retrying {
            id: OperationId::for_tests(n),
            how: Retry::Again,
            files: [Listed::new(PathBuf::from(r"C:\f\a"), Reason::Failed(5))].into(),
            state,
            retried: None,
            as_administrator: false,
        };
        let mut operation = copy(1, &[(r"C:\f\a", Reason::Failed(5))]);
        operation.retries = vec![
            retry(2, State::Interrupted),
            retry(3, State::Preparing),
            retry(4, State::Preparing),
        ];
        assert_eq!(id(&operation), OperationId::for_tests(3));
        assert!(matches!(work(&operation).state, State::Preparing));
        assert!(matches!(operation.state, State::Ended(_)));
        let operations = [operation];
        assert_eq!(split(&operations).len(), 4);
        let row = row_of(&operations, OperationId::for_tests(4));
        assert_eq!(row, OperationId::for_tests(1));
    }

    /// Without the reason a person gives up on files that Replace takes, or
    /// presses Retry on a delete that can never run again. One reason for
    /// files of several is wrong for some of them.
    #[test]
    fn retry_says_why_it_takes_none_of_the_files() {
        let delete = Request::Delete {
            sources: vec![PathBuf::from(r"C:\f")],
        };
        let copy = copy(1, &[]);
        let why = |files: &[(&Request, Reason)]| {
            let mut tries = Tries::default();
            for &(request, reason) in files {
                tries.add(
                    request,
                    &Listed::new(PathBuf::from(r"C:\f\a"), reason),
                    Hold::Free,
                    &LocalDrives::default(),
                );
            }
            assert_eq!(tries.can(Retry::Again), 0);
            tries.refusal.expect("Retry refused each file")
        };
        let kept = (&*copy.request, Reason::Skipped(Skipped::Newer));
        let locked = (&delete, Reason::Failed(32));
        assert_eq!(why(&[kept, kept]), "operations_page.try_kept");
        assert_eq!(why(&[locked]), "operations_page.try_unknown");
        let replaced = (&delete, Reason::SourceChanged);
        assert_eq!(why(&[replaced]), "operations_page.try_another");
        assert_eq!(why(&[kept, locked]), NEVER);
    }
}
