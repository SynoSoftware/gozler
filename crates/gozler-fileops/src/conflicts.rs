//! What a copy or a move does with each entry whose name a destination
//! folder already holds. Preparation and execution share [`classify`];
//! [`decide`] also reserves the chosen name for the operation.

use crate::names::{Found, Holder, Kind, Names};
use crate::operation::Skipped;

/// The file conflict rule captured when a copy or move is accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Policy {
    /// "Replace older files": a file replaces one that was last written
    /// before it.
    #[default]
    UpdateNewer,
    UpdateChanged,
    /// Unconditional replacement retained for legacy interrupted operations.
    Replace,
    /// A file at the destination stays, and the source is not copied or
    /// moved; of two selected entries with one name, the second is skipped.
    Skip,
    /// The new entry gets the first free number: `report (2).pdf`.
    KeepBoth,
}

impl Policy {
    pub const ALL: [Policy; 4] = [
        Self::UpdateNewer,
        Self::UpdateChanged,
        Self::KeepBoth,
        Self::Skip,
    ];

    pub(crate) fn replaces(self, source_size: u64, source_time: i64, size: u64, time: i64) -> bool {
        match self {
            Self::UpdateChanged => source_size != size || source_time != time,
            Self::UpdateNewer => source_time > time,
            Self::Replace => true,
            Self::Skip | Self::KeepBoth => false,
        }
    }

    /// Why this policy leaves a source last written at `source_time` alone,
    /// when the entry it keeps at the destination was last written at
    /// `time`.
    pub(crate) fn leaves(self, source_time: i64, time: i64) -> Skipped {
        if self == Self::UpdateNewer && time > source_time {
            Skipped::Newer
        } else {
            Skipped::Exists
        }
    }
}

/// How the run treats a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    /// Copies and moves capture their policy before preparation; other work has none.
    pub(crate) choice: Option<Policy>,
    pub(crate) run: Run,
}

/// Which run of an operation the rule is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Run {
    First {
        /// When the run started, as a `FILETIME`; `None` while prepare
        /// prepares the selected entries, before anything is written.
        started: Option<i64>,
    },
    /// Continue after an interruption: a file already at the destination
    /// with the source's size and last write time is done, and one that holds
    /// what a cut copy leaves is unfinished ([`Clash::Unfinished`]).
    Continue {
        /// When the operation first ran, as a `FILETIME`; `None` for an
        /// operation saved before it was recorded, which finds no file
        /// unfinished.
        started: Option<i64>,
        /// A time after the interrupted run's last write, which keeps a folder
        /// that the person made since from passing for its own; `None` for a
        /// run whose drive went away, where they could not.
        ended: Option<i64>,
    },
}

impl Run {
    pub(crate) fn started(self) -> Option<i64> {
        let (Run::First { started } | Run::Continue { started, .. }) = self;
        started
    }
}

/// What earlier runs may have left at the destination of an entry that runs
/// again after its operation ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct Before {
    /// Files of it that are whole, because the disk was full before the entry
    /// was complete.
    pub(crate) arrived: bool,
    /// An unfinished file that was written between these `FILETIME`s: a retry
    /// was cut in that time and not continued, or Continue could not resume
    /// the file.
    pub(crate) unfinished: Option<(i64, i64)>,
    /// The rule kept the file at its name, which Keep both keeps too.
    pub(crate) kept: bool,
}

/// The source entry that wants a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    pub(crate) last_write: i64,
    /// A copy into the entry's own folder gets a number without a question,
    /// as in File Explorer, because Replace would replace the source with
    /// its own copy.
    pub(crate) own_folder: bool,
    /// Its bytes are copied, so an interrupted run may have left it
    /// unfinished at the destination; a move by rename leaves nothing
    /// unfinished.
    pub(crate) copied: bool,
    /// Its source is deleted after the copy. Continue then compares a copy
    /// that is there with the source, which the interrupted run did not get to
    /// delete.
    pub(crate) moving: bool,
    /// [`TargetVolume::hour_apart`](crate::copy::TargetVolume::hour_apart).
    pub(crate) hour_apart: bool,
    /// Another selected entry has its name, or the name of the selected
    /// folder it is in. The run gives the plain and the numbered names in
    /// the order its workers meet the entries, so a file at its name that
    /// the run may have written may be the other entry's copy.
    pub(crate) shared: bool,
    /// Only for a retry, whose operation may have written any file there.
    pub(crate) before: Option<Before>,
}

/// What prepare sees for one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Clash {
    Free,
    /// A copy into the entry's own folder, which always gets a number.
    OwnFolder,
    /// A file, or a link, that the destination holds.
    Conflict,
    /// An update keeps the file there.
    Skipped(Skipped),
    /// Another entry of this operation already took the name.
    SameName,
    /// A folder into the folder `name`: they merge, as in File Explorer. It is
    /// the folder of its name, or at Continue the one that [`made_folder`]
    /// finds.
    Merge {
        name: Vec<u16>,
    },
    /// The file is already at the destination, at `name`: found by
    /// Continue, or unchanged under an update policy.
    Done {
        name: Vec<u16>,
    },
    /// An earlier copy was writing the file at `name`, which holds `size`
    /// bytes now, as `trace` shows.
    Unfinished {
        name: Vec<u16>,
        size: u64,
        trace: Trace,
    },
    /// A file and a folder with one name, refused whatever the choice, as
    /// File Explorer refuses them.
    Mismatch,
}

/// What shows that an earlier copy was writing a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trace {
    /// It has the mark ([`UNFINISHED`]).
    Marked,
    /// Its size and its time let it be a cut copy, so its bytes still have to
    /// show that (`copy::cut::is_cut`).
    Cut,
    /// It has the source's size and time, so that it can be whole and only the
    /// delete of a moved source is left. Its bytes still have to show which.
    Whole,
}

pub(crate) fn classify(names: &Names, name: &[u16], wanted: Wanted, rule: Rule) -> Clash {
    let is_folder = wanted.kind != Kind::File;
    let continued = matches!(rule.run, Run::Continue { .. });
    let before = wanted.before.unwrap_or_default();
    if wanted.kind == Kind::File && (continued || before != Before::default()) {
        // Keep both, and a copy into its own folder, wrote a numbered name, and
        // so did the second of two entries of one name, except under Skip.
        let numbered = wanted.own_folder
            || rule.choice == Some(Policy::KeepBoth)
            || (wanted.shared && rule.choice != Some(Policy::Skip));
        let mut written = Vec::new();
        if !wanted.own_folder
            && let Some(holder) = names.get(name)
        {
            written.push((name.to_vec(), holder));
        }
        if numbered {
            written.extend(names.numbered(name, is_folder));
        }
        let files: Vec<(Vec<u16>, Found)> = (written.into_iter())
            .filter_map(|(name, holder)| match holder {
                Holder::Found(found) if found.kind == Kind::File => Some((name, found)),
                _ => None,
            })
            .collect();
        let may_resume = wanted.copied && !wanted.shared;
        let started = rule.run.started().filter(|_| continued);
        // A retry gets files that failed, or that the rule kept because of
        // the file there, so a time that is only close proves nothing about
        // them, and with Keep both the file at the plain name is the one to
        // keep.
        let done = files.iter().find(|(at, found)| {
            if wanted.before.is_none_or(|before| before.arrived) {
                is_done(*found, wanted)
            } else {
                continued
                    && (found.size, found.last_write) == (wanted.size, wanted.last_write)
                    && !(rule.choice == Some(Policy::KeepBoth) && at[..] == *name)
            }
        });
        if let Some((name, found)) = done {
            let name = name.clone();
            let is_ours = started.is_some_and(|started| found.created >= started - CLOCKS_APART);
            return if wanted.moving && may_resume && !found.reparse_point && is_ours {
                Clash::Unfinished {
                    name,
                    size: found.size,
                    trace: Trace::Whole,
                }
            } else {
                Clash::Done { name }
            };
        }
        // Both engines give a file its full size before its first byte.
        // Neither writes a reparse point for a file it copies, and writing
        // into one would write wherever it points.
        let is_kept =
            |at: &[u16]| before.kept && rule.choice == Some(Policy::KeepBoth) && *at == *name;
        let may_be_cut = |found: &Found| {
            let since = |time: i64| found.last_write >= time - CLOCKS_APART;
            let until = |time: i64| found.last_write <= time + CLOCKS_APART;
            (found.size == wanted.size || found.size == 0)
                && (started.is_some_and(since)
                    || (before.unfinished).is_some_and(|(from, to)| since(from) && until(to)))
        };
        // Keep both took the first free number, so of several files that may be
        // cut, those before the last one were there already.
        let unfinished = || {
            let candidates =
                || (files.iter().rev()).filter(|(at, found)| !found.reparse_point && !is_kept(at));
            (candidates().find(|(_, found)| is_marked(found, wanted)))
                .or_else(|| candidates().find(|(_, found)| may_be_cut(found)))
        };
        if may_resume && let Some((name, found)) = unfinished() {
            return Clash::Unfinished {
                name: name.clone(),
                size: found.size,
                trace: if is_marked(found, wanted) {
                    Trace::Marked
                } else {
                    Trace::Cut
                },
            };
        }
    }
    if wanted.own_folder {
        let made = (wanted.kind == Kind::Folder && !wanted.shared)
            .then(|| made_folder(names, name, rule.run))
            .flatten();
        return made.map_or(Clash::OwnFolder, |name| Clash::Merge { name });
    }
    // Whether this operation may have written `found`: at Continue and in a
    // retry any file, and in a first run one created since it started, which
    // a folder that two selected folders merge into lists when the other
    // one's walk has already copied there.
    let maybe_ours = |found: Found| {
        continued
            || wanted.before.is_some()
            || (rule.run.started()).is_some_and(|started| found.created >= started - FAT_TOLERANCE)
    };
    // Whether Continue of a move may have found the last copy of another of its
    // files: `README.txt`, moved before `Readme.txt` of the same folder. FAT
    // keeps no time of the change.
    let may_have_moved = |found: Found| {
        let since = |started| found.changed.max(found.created) >= started - CLOCKS_APART;
        wanted.moving && continued && rule.run.started().is_none_or(since)
    };
    match names.get(name) {
        None => Clash::Free,
        Some(Holder::Ours) => Clash::SameName,
        // An earlier copy, of this operation or not, left it, so no choice
        // that keeps the person's files keeps it.
        Some(Holder::Found(found))
            if wanted.kind == Kind::File
                && wanted.copied
                && !wanted.shared
                && found.kind == Kind::File
                && !found.reparse_point
                && is_marked(&found, wanted) =>
        {
            Clash::Unfinished {
                name: name.to_vec(),
                size: found.size,
                trace: Trace::Marked,
            }
        }
        Some(Holder::Found(found)) => match (wanted.kind, found.kind) {
            (Kind::Folder, Kind::Folder) => Clash::Merge {
                name: name.to_vec(),
            },
            // The other selected entry's copy is never replaced.
            (wanted_kind, found_kind)
                if wanted_kind == found_kind && wanted.shared && maybe_ours(found) =>
            {
                Clash::SameName
            }
            (wanted_kind, found_kind) if wanted_kind == found_kind => {
                let policy = rule.choice.unwrap_or_default();
                let last_write = time_there(
                    (wanted.size, wanted.last_write),
                    (found.size, found.last_write),
                    wanted.hour_apart,
                );
                if matches!(policy, Policy::UpdateChanged | Policy::UpdateNewer)
                    && !policy.replaces(wanted.size, wanted.last_write, found.size, last_write)
                {
                    // An unchanged file or link is an update's success, not a
                    // skip: a backup that is already current completes.
                    if (found.size, last_write) == (wanted.size, wanted.last_write) {
                        Clash::Done {
                            name: name.to_vec(),
                        }
                    } else {
                        Clash::Skipped(policy.leaves(wanted.last_write, last_write))
                    }
                } else if may_have_moved(found) {
                    Clash::SameName
                } else {
                    Clash::Conflict
                }
            }
            _ => Clash::Mismatch,
        },
    }
}

/// Continue: the numbered folder that the interrupted run made for the folder
/// `name`, copied into its own folder: the one that was created while the run
/// ran. Of several, each can be another operation's, so none is taken and the
/// copy starts again under a new number.
fn made_folder(names: &Names, name: &[u16], run: Run) -> Option<Vec<u16>> {
    let Run::Continue {
        started: Some(started),
        ended,
    } = run
    else {
        return None;
    };
    let is_made = |holder: Holder| {
        matches!(holder, Holder::Found(found) if found.kind == Kind::Folder
            && found.created >= started - FAT_TOLERANCE
            && ended.is_none_or(|ended| found.created <= ended + FAT_TOLERANCE))
    };
    let mut made = names
        .numbered(name, true)
        .filter(|(_, holder)| is_made(*holder));
    let (name, _) = made.next()?;
    made.next().is_none().then_some(name)
}

/// What the run does with one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Write the entry under `name`, which this operation now holds;
    /// `replace` writes it over the file found there.
    Write { name: Vec<u16>, replace: bool },
    /// Merge the folder into the folder `name`.
    Merge { name: Vec<u16> },
    /// The file at `name` has the source's size and last write time.
    Done { name: Vec<u16> },
    /// Resume the unfinished file at `name`. This operation holds the name of
    /// a [`Trace::Marked`] one, and the caller takes that of another.
    Resume { name: Vec<u16>, trace: Trace },
    /// Listed in the result as skipped.
    Skip(Skipped),
    /// Listed as a failure with `ERROR_ALREADY_EXISTS`.
    Mismatch,
}

/// Applies `rule` to `name`, and takes the name it decides in `names`, so
/// no second entry gets it.
pub(crate) fn decide(names: &mut Names, name: &[u16], wanted: Wanted, rule: Rule) -> Decision {
    let is_folder = wanted.kind != Kind::File;
    let numbered = |names: &mut Names| Decision::Write {
        name: names.keep_both(name, is_folder),
        replace: false,
    };
    match classify(names, name, wanted, rule) {
        Clash::Free => {
            names.insert(name, Holder::Ours);
            Decision::Write {
                name: name.to_vec(),
                replace: false,
            }
        }
        Clash::OwnFolder => numbered(names),
        // Two entries of one operation never replace each other: on a move
        // that would delete one of the person's files, and on a copy the
        // result would depend on the order.
        Clash::SameName => match rule.choice.unwrap_or_default() {
            Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer | Policy::KeepBoth => {
                numbered(names)
            }
            Policy::Skip => Decision::Skip(Skipped::Exists),
        },
        Clash::Skipped(skipped) => {
            names.insert(name, Holder::Ours);
            Decision::Skip(skipped)
        }
        Clash::Conflict => match rule.choice.unwrap_or_default() {
            Policy::Replace | Policy::UpdateChanged | Policy::UpdateNewer => {
                names.insert(name, Holder::Ours);
                Decision::Write {
                    name: name.to_vec(),
                    replace: true,
                }
            }
            Policy::KeepBoth => numbered(names),
            Policy::Skip => Decision::Skip(Skipped::Exists),
        },
        Clash::Merge { name } => Decision::Merge { name },
        // So no later entry of this name takes the copy for its own.
        Clash::Done { name } => {
            names.insert(&name, Holder::Ours);
            Decision::Done { name }
        }
        Clash::Unfinished { name, trace, .. } => {
            if trace == Trace::Marked {
                names.insert(&name, Holder::Ours);
            }
            Decision::Resume { name, trace }
        }
        Clash::Mismatch => Decision::Mismatch,
    }
}

/// The name that the row of an entry gives, for which a retry then asks: the
/// one that it was `given`, because the retry does not know the other entry
/// of its name and would replace that one's file. With Keep both it is the
/// `wanted` one, which the retry numbers again.
pub(crate) fn listed_name<'a>(
    choice: Option<Policy>,
    wanted: &'a [u16],
    given: &'a [u16],
) -> &'a [u16] {
    if choice == Some(Policy::KeepBoth) {
        wanted
    } else {
        given
    }
}

/// The last write time of a file whose copy takes long and has not ended:
/// 1980-03-24 13:57:46 UTC as a `FILETIME`, which no program sets by chance,
/// and which FAT, that begins in 1980 and keeps even seconds, can hold.
pub(crate) const UNFINISHED: i64 = 119_672_278_660_000_000;

/// Whether `time` is the mark, also as a FAT drive shows it after a daylight
/// saving change: an hour off, because it keeps local time.
fn is_mark(time: i64) -> bool {
    is_same(UNFINISHED, time, true)
}

impl Found {
    /// Whether it has the mark of a copy that did not end.
    pub(crate) fn has_mark(&self) -> bool {
        is_mark(self.last_write)
    }

    /// Whether it was created between the two `FILETIME`s, as far as a
    /// server's clock tells.
    pub(crate) fn is_from(&self, (from, to): (i64, i64)) -> bool {
        self.created >= from - CLOCKS_APART && self.created <= to + CLOCKS_APART
    }
}

/// Whether `found` is a copy of `wanted` that did not end. A source that
/// itself has the mark gives it to a whole copy.
fn is_marked(found: &Found, wanted: Wanted) -> bool {
    found.has_mark() && !is_mark(wanted.last_write)
}

/// One second as a `FILETIME` difference.
const SECOND: i64 = 10_000_000;

/// FAT keeps times to 2 seconds.
const FAT_TOLERANCE: i64 = 2 * SECOND;

/// How far the clocks of this PC and of the server that dates the files can
/// be apart.
const CLOCKS_APART: i64 = 3600 * SECOND;

/// The last write time of `there`, a file's size and time at the destination,
/// as the rules compare it with those of `source`: a file of the same size
/// whose time is the source's as a coarser file system rounds it has the
/// source's time. Without this each run would copy every file again, or list
/// it as newer. The file system's name does not tell, because a server gives
/// another one for the FAT drive that it shares. With `hour_apart` a time one
/// hour before or after the source's is the source's too.
pub(crate) fn time_there(source: (u64, i64), there: (u64, i64), hour_apart: bool) -> i64 {
    if source.0 == there.0 && is_same(source.1, there.1, hour_apart) {
        source.1
    } else {
        there.1
    }
}

/// What a daylight saving change moves the times of a FAT drive by, which
/// keeps local time.
const CLOCK_CHANGE: i64 = 3600 * SECOND;

/// Whether `there` is `time`, also as a coarser file system rounds it, and
/// with `hour_apart` also when a clock change lies between them.
fn is_same(time: i64, there: i64, hour_apart: bool) -> bool {
    let shifts: &[i64] = if hour_apart {
        &[0, CLOCK_CHANGE, -CLOCK_CHANGE]
    } else {
        &[0]
    };
    shifts.iter().any(|shift| {
        let there = there.saturating_add(*shift);
        there == time || is_rounded(time, there)
    })
}

/// Whether `there` is `time` rounded down or up to what exFAT, HFS+ or FAT
/// keeps.
fn is_rounded(time: i64, there: i64) -> bool {
    [SECOND / 100, SECOND, FAT_TOLERANCE].iter().any(|unit| {
        let down = time - time.rem_euclid(*unit);
        there == down || (time != down && there == down + unit)
    })
}

/// Continue's rule: the same size and last write time, also when that is
/// rounded, or an hour apart after a daylight saving change, because FAT keeps
/// local time.
fn is_done(found: Found, wanted: Wanted) -> bool {
    found.kind == Kind::File
        && found.size == wanted.size
        && is_same(wanted.last_write, found.last_write, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    const FILE: Wanted = Wanted {
        kind: Kind::File,
        size: 10,
        last_write: 1_000_050_001,
        own_folder: false,
        copied: true,
        moving: false,
        hour_apart: false,
        shared: false,
        before: None,
    };

    /// After a clock change Windows reads the times of a FAT drive an hour
    /// off, and Update changed files would copy every file of it again.
    #[test]
    fn a_time_one_hour_apart_is_the_same_only_where_an_end_keeps_local_time() {
        let source = (10, 1_000_050_001);
        // As FAT rounds it up to 2 seconds, and an hour later.
        let there = (10, 1_020_000_000 + 3600 * SECOND);
        assert_eq!(time_there(source, there, true), source.1);
        assert_eq!(time_there(source, there, false), there.1);
        let later = there.1 + FAT_TOLERANCE;
        assert_eq!(time_there(source, (10, later), true), later);
        assert_eq!(time_there(source, (11, there.1), true), there.1);
    }

    /// When the interrupted run of `continue_finds_what_is_done` started.
    const STARTED: i64 = 1_000_000_000_000;
    const HOUR: i64 = 3600 * SECOND;

    /// [`FILE`]'s last write time as FAT rounds it.
    const ROUNDED: i64 = 1_020_000_000;

    /// A file created and last written at `time`.
    fn found(kind: Kind, size: u64, time: i64) -> Holder {
        Holder::Found(Found {
            kind,
            size,
            created: time,
            last_write: time,
            changed: time,
            reparse_point: false,
        })
    }

    /// A retry gets files that failed or that a rule kept, so what stands at
    /// the name counts as its copy only when nothing else can explain it:
    /// otherwise the file leaves the list without having been copied, or the
    /// person's file is written over.
    #[test]
    fn a_retry_takes_no_other_file_for_its_copy() {
        let created = STARTED + 60 * SECOND;
        let there = |last_write| {
            let mut names = Names::default();
            let found = Found {
                kind: Kind::File,
                size: 10,
                created,
                last_write,
                changed: created,
                reparse_point: false,
            };
            names.insert(&utf16("a.txt"), Holder::Found(found));
            names
        };
        let asked = |before, names: &Names, choice, run| {
            let wanted = Wanted {
                before: Some(before),
                ..FILE
            };
            classify(names, &utf16("a.txt"), wanted, Rule { choice, run })
        };
        let first = Run::First { started: None };
        let later = Run::Continue {
            started: Some(created + 60 * SECOND),
            ended: None,
        };
        let done = Clash::Done {
            name: utf16("a.txt"),
        };
        let (equal, close) = (there(FILE.last_write), there(ROUNDED));
        let skip = Some(Policy::Skip);
        let failed = Before::default();
        let full = Before {
            arrived: true,
            ..failed
        };
        assert_eq!(asked(full, &close, skip, first), done);
        assert_eq!(asked(failed, &close, skip, first), Clash::Conflict);
        assert_eq!(asked(failed, &close, skip, later), Clash::Conflict);
        assert_eq!(asked(failed, &equal, skip, later), done);
        let keep_both = Some(Policy::KeepBoth);
        assert_eq!(asked(failed, &equal, keep_both, later), Clash::Conflict);

        // Only a file from the time of the cut retry is the unfinished one.
        let cut = |from, to| Before {
            unfinished: Some((from, to)),
            ..failed
        };
        let unfinished = Clash::Unfinished {
            name: utf16("a.txt"),
            size: 10,
            trace: Trace::Cut,
        };
        let half = there(created);
        let during = cut(STARTED, created);
        assert_eq!(asked(during, &half, skip, first), unfinished);
        // Another program can make the file that Keep both keeps anew while
        // its retry is interrupted.
        let kept = Before {
            kept: true,
            ..during
        };
        assert_eq!(asked(kept, &half, keep_both, later), Clash::Conflict);
        let earlier = cut(STARTED - 2 * HOUR, STARTED - HOUR);
        assert_eq!(asked(earlier, &half, skip, first), Clash::Conflict);
    }

    /// Two selected entries with one name never replace each other: the
    /// second gets a number, or is skipped with Skip; and a copy into its
    /// own folder gets a number without a question. The real-folder tests
    /// cover each choice onto a file at the destination.
    #[test]
    fn selected_entries_never_replace_each_other() {
        let write = |name: &str| Decision::Write {
            name: utf16(name),
            replace: false,
        };
        for (choice, second) in [
            (Some(Policy::Replace), write("C (2).TXT")),
            (Some(Policy::Skip), Decision::Skip(Skipped::Exists)),
            (None, write("C (2).TXT")),
        ] {
            let rule = Rule {
                choice,
                run: Run::First { started: None },
            };
            let mut names = Names::default();
            assert_eq!(
                decide(&mut names, &utf16("c.txt"), FILE, rule),
                write("c.txt")
            );
            assert_eq!(decide(&mut names, &utf16("C.TXT"), FILE, rule), second);
        }
        let own = Wanted {
            own_folder: true,
            ..FILE
        };
        let rule = Rule {
            choice: None,
            run: Run::First { started: None },
        };
        let mut names = Names::default();
        names.insert(&utf16("d.txt"), found(Kind::File, 10, 0));
        assert_eq!(
            decide(&mut names, &utf16("d.txt"), own, rule),
            write("d (2).txt")
        );
    }

    #[test]
    fn update_changed_replaces_every_file_that_differs() {
        let rule = Rule {
            choice: Some(Policy::UpdateChanged),
            run: Run::First { started: None },
        };
        let mut names = Names::default();
        names.insert(&utf16("same.txt"), found(Kind::File, 10, FILE.last_write));
        names.insert(&utf16("size.txt"), found(Kind::File, 11, FILE.last_write));
        names.insert(
            &utf16("newer.txt"),
            found(Kind::File, 10, FILE.last_write + 1),
        );
        assert_eq!(
            decide(&mut names, &utf16("same.txt"), FILE, rule),
            Decision::Done {
                name: utf16("same.txt"),
            }
        );
        assert_eq!(
            decide(&mut names, &utf16("size.txt"), FILE, rule),
            Decision::Write {
                name: utf16("size.txt"),
                replace: true,
            }
        );
        assert_eq!(
            decide(&mut names, &utf16("newer.txt"), FILE, rule),
            Decision::Write {
                name: utf16("newer.txt"),
                replace: true,
            }
        );
    }

    #[test]
    fn the_default_never_replaces_an_equal_or_newer_destination() {
        let rule = Rule {
            choice: Some(Policy::default()),
            run: Run::First { started: None },
        };
        let mut names = Names::default();
        names.insert(&utf16("same.txt"), found(Kind::File, 10, FILE.last_write));
        names.insert(&utf16("equal.txt"), found(Kind::File, 99, FILE.last_write));
        names.insert(
            &utf16("newer.txt"),
            found(Kind::File, 99, FILE.last_write + 1),
        );
        names.insert(
            &utf16("older.txt"),
            found(Kind::File, 10, FILE.last_write - 1),
        );
        assert_eq!(
            decide(&mut names, &utf16("same.txt"), FILE, rule),
            Decision::Done {
                name: utf16("same.txt"),
            }
        );
        assert_eq!(
            decide(&mut names, &utf16("equal.txt"), FILE, rule),
            Decision::Skip(Skipped::Exists)
        );
        assert_eq!(
            decide(&mut names, &utf16("newer.txt"), FILE, rule),
            Decision::Skip(Skipped::Newer)
        );
        assert_eq!(
            decide(&mut names, &utf16("older.txt"), FILE, rule),
            Decision::Write {
                name: utf16("older.txt"),
                replace: true,
            }
        );
    }

    /// A USB stick with FAT rounds the time that a copy sets, also one behind a
    /// router that calls it NTFS. The next copy to it must find the file done,
    /// and must still see a file of another time or size.
    #[test]
    fn a_rounded_time_is_the_sources() {
        let mut names = Names::default();
        let exfat = 1_000_100_000;
        names.insert(&utf16("fat.txt"), found(Kind::File, 10, ROUNDED));
        names.insert(&utf16("exfat.txt"), found(Kind::File, 10, exfat));
        names.insert(&utf16("size.txt"), found(Kind::File, 11, ROUNDED));
        names.insert(&utf16("newer.txt"), found(Kind::File, 10, exfat + 1));
        let clash = |name: &str| {
            let rule = Rule {
                choice: Some(Policy::UpdateNewer),
                run: Run::First { started: None },
            };
            classify(&names, &utf16(name), FILE, rule)
        };
        let done = |name: &str| Clash::Done { name: utf16(name) };
        assert_eq!(clash("fat.txt"), done("fat.txt"));
        assert_eq!(clash("exfat.txt"), done("exfat.txt"));
        assert_eq!(clash("size.txt"), Clash::Skipped(Skipped::Newer));
        assert_eq!(clash("newer.txt"), Clash::Skipped(Skipped::Newer));
    }

    /// Continue takes a file of the source's size and time as done, at the
    /// name or, for Keep both, at a numbered name, and never the source itself
    /// in its own folder. One that a copy marked, and one that holds as much as
    /// the source and was written during the run, or that is empty, is
    /// unfinished. Every other file is the person's: one of another size, one
    /// last written before the run, a reparse point, and each file for a move
    /// by rename, for an operation saved without its start, and for an entry
    /// that shares its name with another selected entry.
    #[test]
    fn continue_finds_what_is_done() {
        const CHANGED: Option<Policy> = Some(Policy::UpdateChanged);
        const SKIP: Option<Policy> = Some(Policy::Skip);
        const KEEP_BOTH: Option<Policy> = Some(Policy::KeepBoth);
        let mut names = Names::default();
        for (name, size, time) in [
            ("same.txt", 10, ROUNDED),
            ("dst.txt", 10, FILE.last_write - HOUR),
            ("other.txt", 11, FILE.last_write),
            ("late.txt", 10, FILE.last_write + 3 * SECOND),
            ("kept.txt", 1, 0),
            ("kept (2).txt", 10, FILE.last_write),
            ("half.txt", 10, STARTED),
            ("empty.txt", 0, STARTED),
            ("theirs.txt", 10, STARTED - HOUR - 1),
            ("theirs (2).txt", 10, STARTED + 1),
            ("edited.txt", 4, STARTED + 1),
            ("marked.txt", 4, UNFINISHED),
            ("shifted.txt", 4, UNFINISHED + HOUR),
        ] {
            names.insert(&utf16(name), found(Kind::File, size, time));
        }
        let arrived = Found {
            kind: Kind::File,
            size: 10,
            created: STARTED,
            last_write: FILE.last_write,
            changed: STARTED,
            reparse_point: false,
        };
        names.insert(&utf16("arrived.txt"), Holder::Found(arrived));
        let link = Found {
            last_write: STARTED,
            reparse_point: true,
            ..arrived
        };
        names.insert(&utf16("link.txt"), Holder::Found(link));
        let rule = |choice| Rule {
            choice,
            run: Run::Continue {
                started: Some(STARTED),
                ended: None,
            },
        };
        let clash =
            |name: &str, wanted, choice| classify(&names, &utf16(name), wanted, rule(choice));
        let done = |name: &str| Clash::Done { name: utf16(name) };
        assert_eq!(clash("same.txt", FILE, CHANGED), done("same.txt"));
        assert_eq!(clash("dst.txt", FILE, CHANGED), done("dst.txt"));
        assert_eq!(clash("other.txt", FILE, CHANGED), Clash::Conflict);
        assert_eq!(clash("late.txt", FILE, CHANGED), Clash::Conflict);
        assert_eq!(clash("kept.txt", FILE, KEEP_BOTH), done("kept (2).txt"));
        assert_eq!(clash("kept.txt", FILE, SKIP), Clash::Conflict);
        let own = Wanted {
            own_folder: true,
            ..FILE
        };
        assert_eq!(clash("same.txt", own, CHANGED), Clash::OwnFolder);
        assert_eq!(clash("kept.txt", own, CHANGED), done("kept (2).txt"));

        let unfinished = |name: &str, size, trace| Clash::Unfinished {
            name: utf16(name),
            size,
            trace,
        };
        let half = unfinished("half.txt", 10, Trace::Cut);
        let marked = unfinished("marked.txt", 4, Trace::Marked);
        assert_eq!(clash("half.txt", FILE, SKIP), half);
        let empty = unfinished("empty.txt", 0, Trace::Cut);
        assert_eq!(clash("empty.txt", FILE, SKIP), empty);
        assert_eq!(clash("marked.txt", FILE, SKIP), marked);
        // As a FAT drive shows the mark after a clock change.
        let shifted = unfinished("shifted.txt", 4, Trace::Marked);
        assert_eq!(clash("shifted.txt", FILE, SKIP), shifted);
        for name in ["theirs.txt", "edited.txt", "link.txt"] {
            assert_eq!(clash(name, FILE, CHANGED), Clash::Conflict, "{name}");
        }
        assert_eq!(
            clash("theirs.txt", FILE, KEEP_BOTH),
            unfinished("theirs (2).txt", 10, Trace::Cut)
        );
        let renamed = Wanted {
            copied: false,
            ..FILE
        };
        assert_eq!(clash("half.txt", renamed, CHANGED), Clash::Conflict);

        // The run copied it and did not get to delete the source.
        let moving = Wanted {
            moving: true,
            ..FILE
        };
        let arrived = unfinished("arrived.txt", 10, Trace::Whole);
        assert_eq!(clash("arrived.txt", FILE, CHANGED), done("arrived.txt"));
        assert_eq!(clash("arrived.txt", moving, CHANGED), arrived);
        assert_eq!(clash("same.txt", moving, CHANGED), done("same.txt"));
        // Another file that the run may have moved there is never replaced.
        assert_eq!(clash("edited.txt", moving, CHANGED), Clash::SameName);
        assert_eq!(clash("other.txt", moving, CHANGED), Clash::Conflict);

        let shared = Wanted {
            shared: true,
            ..FILE
        };
        for name in ["half.txt", "marked.txt"] {
            let clash = clash(name, shared, Some(Policy::Replace));
            assert_eq!(clash, Clash::SameName, "{name}");
        }
        // The run gave the second entry of the name this number.
        assert_eq!(clash("kept.txt", shared, CHANGED), done("kept (2).txt"));
        let first = |choice| Rule {
            choice,
            run: Run::First {
                started: Some(STARTED),
            },
        };
        // In a first run, only a file created since the run started may be
        // the other entry's copy.
        let replace = first(Some(Policy::Replace));
        let first_clash = |name: &str| classify(&names, &utf16(name), shared, replace);
        assert_eq!(first_clash("half.txt"), Clash::SameName);
        assert_eq!(first_clash("theirs.txt"), Clash::Conflict);
        // A first run knows only the mark.
        let first_clash = |name: &str| classify(&names, &utf16(name), FILE, first(SKIP));
        assert_eq!(first_clash("marked.txt"), marked);
        assert_eq!(first_clash("half.txt"), Clash::Conflict);
        let unsaved = Rule {
            choice: CHANGED,
            run: Run::Continue {
                started: None,
                ended: None,
            },
        };
        assert_eq!(
            classify(&names, &utf16("half.txt"), FILE, unsaved),
            Clash::Conflict
        );
    }
}
