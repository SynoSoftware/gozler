//! The rows of the warning window: the folders that the service saw copied
//! into themselves, the files, folders, programs and disks that crossed
//! a limit of the wear alarm, and the memory that `ntfs.sys` holds. Each
//! warns at most once a day while Gozler runs, so one that keeps going
//! updates its row instead of warning again. For a disk's day the service
//! decides when it may warn again, so each of its crossings warns once. The
//! row of a disk's day has a line under it for each program that wrote the
//! most ([`Line`]).

use super::captions::with_mounts;
use super::query::MatchMode;
use super::startup::{Request, Search};
use super::text::{self, Numbers, Strings, name_of};
use gozler_core::alarm::{DAY_TICKS, HOUR_TICKS, SAMPLE_MINUTES};
use gozler_core::proto::{Alarm, Alarmed, RepeatingFolder, Writer};
use gozler_core::types::{SortDir, SortKey};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long what warned stays quiet ([`Row::quiet_key`]).
const QUIET: Duration = Duration::from_secs(24 * 60 * 60);

/// What the window lists.
pub(crate) enum Row {
    /// A folder copied into itself: the highest folder that the repeat
    /// reaches, and how many times its path repeats.
    Copies { top: String, copies: u32 },
    /// A limit of the wear alarm crossed.
    Alarm(Alarm),
}

/// A line of the window's list.
pub(crate) enum Line<'a> {
    Row(&'a Row),
    /// A program under the row of the disk's day it wrote in. `hours` is
    /// how many its bytes cover, unless they cover the whole day.
    Program {
        disk: &'a Row,
        writer: &'a Writer,
        hours: Option<u64>,
    },
}

enum Target<'a> {
    Reveal(&'a str),
    Open(&'a str),
    Drives(&'a [String]),
}

/// Under a disk's row. The list view's own indent is counted in icon
/// widths, and this list has no icons.
const INDENT: &str = "    ";

/// The program's full path; `None` when the service named only its file.
fn full_path(path: &str, subject: Option<u64>) -> Option<&str> {
    (subject.is_none() && path.contains('\\')).then_some(path)
}

impl Row {
    /// What the row warns about, as the service names it; a file or folder
    /// that is gone has no name, so its crossing's number stands in.
    fn key(&self) -> String {
        let alarm = match self {
            Row::Copies { top, .. } => return format!("copies|{}", top.to_lowercase()),
            Row::Alarm(alarm) => alarm,
        };
        let (kind, name) = match &alarm.what {
            Alarmed::FileWrites { path } => ("file writes", path.clone()),
            Alarmed::FileWritten { path } => ("file written", path.clone()),
            Alarmed::FolderWritten { path } => ("folder written", path.clone()),
            Alarmed::ProgramWritten {
                subject: Some(subject),
                ..
            } => return format!("program written|subject:{subject}"),
            Alarmed::ProgramWritten { path, .. } => {
                ("program written", path.contains('\\').then(|| path.clone()))
            }
            Alarmed::DiskDay { model, mounts, .. } | Alarmed::DiskWeek { model, mounts, .. } => {
                let kind = match alarm.what {
                    Alarmed::DiskDay { .. } => "disk day",
                    _ => "disk week",
                };
                let model = model.as_deref().unwrap_or("");
                (kind, Some(format!("{model}|{}", mounts.join("|"))))
            }
            Alarmed::NtfsMemory => ("ntfs memory", Some(String::new())),
        };
        match name {
            Some(name) => format!("{kind}|{}", name.to_lowercase()),
            None => format!("{kind}#{}", alarm.number),
        }
    }

    /// What stays quiet for [`QUIET`] once it warned: the row's subject, and
    /// for a disk's day only this crossing, which the service sends again
    /// when the watch starts again.
    fn quiet_key(&self) -> String {
        match self {
            Row::Alarm(Alarm {
                what: Alarmed::DiskDay { .. },
                time,
                ..
            }) => format!("{}|{time}", self.key()),
            _ => self.key(),
        }
    }

    /// What Show opens: a file, a folder or a program in Commander, in its
    /// folder, a volume's root folder itself, and for
    /// a disk, a search of its drives sorted by Written, most first, which
    /// shows what writes there now; the main window also shows the Writes
    /// and Written columns for it. `None` for a file or folder that is
    /// gone, for a program the service named only by its file name, and for
    /// the driver's memory, which has nothing to open.
    fn target(&self) -> Option<Target<'_>> {
        let alarm = match self {
            Row::Copies { top, .. } => return Some(Target::Reveal(top)),
            Row::Alarm(alarm) => alarm,
        };
        match &alarm.what {
            Alarmed::FileWrites { path } | Alarmed::FileWritten { path } => {
                path.as_deref().map(Target::Reveal)
            }
            // A volume's root, which the service names by its mount point,
            // has no folder to show it in, so it opens itself.
            Alarmed::FolderWritten { path } => path.as_deref().map(|path| {
                if path.ends_with('\\') {
                    Target::Open(path)
                } else {
                    Target::Reveal(path)
                }
            }),
            Alarmed::ProgramWritten { path, subject } => {
                full_path(path, *subject).map(Target::Reveal)
            }
            Alarmed::DiskDay { mounts, .. } | Alarmed::DiskWeek { mounts, .. }
                if !mounts.is_empty() =>
            {
                Some(Target::Drives(mounts))
            }
            _ => None,
        }
    }

    /// The programs that wrote the most in a disk's day, the largest writer
    /// first; none for every other row.
    fn programs(&self) -> impl Iterator<Item = Line<'_>> {
        let day = match self {
            Row::Alarm(Alarm {
                what: Alarmed::DiskDay { writers, .. },
                time,
                ..
            }) => Some((writers, *time)),
            _ => None,
        };
        day.into_iter().flat_map(move |(writers, time)| {
            let ticks = time.saturating_sub(writers.since).max(1);
            let hours =
                (ticks < DAY_TICKS).then(|| ticks.unsigned_abs().div_ceil(HOUR_TICKS as u64));
            (writers.programs.iter()).map(move |writer| Line::Program {
                disk: self,
                writer,
                hours,
            })
        })
    }

    /// The row's cells: what warns, its kind, how much it wrote, and the
    /// limit it crossed. A value with an unknown part shows "≥".
    fn cells(&self, strings: &Strings, numbers: &dyn Numbers) -> [String; 4] {
        let alarm = match self {
            Row::Copies { top, copies } => {
                let copies = strings.count("wear.copies", u64::from(*copies), numbers, &[]);
                let kind = strings.text("wear.kind_copies").to_owned();
                return [top.clone(), kind, copies, String::new()];
            }
            Row::Alarm(alarm) => alarm,
        };
        let bytes = |n| text::bytes(strings, numbers, n);
        let gone = || strings.text("cell.gone").to_owned();
        let per_hour = |limit: String| strings.format("wear.per_hour", &[&limit]);
        let disk = |model: Option<&str>, mounts: &[String]| {
            let name = model.unwrap_or_else(|| strings.text("wear.kind_disk"));
            with_mounts(strings, name.to_owned(), mounts)
        };
        let (name, kind, amount, limit) = match &alarm.what {
            Alarmed::FileWrites { path } => (
                path.clone().unwrap_or_else(gone),
                "wear.kind_file",
                strings.count("wear.writes", alarm.value, numbers, &[]),
                per_hour(numbers.integer(alarm.limit)),
            ),
            Alarmed::FileWritten { path } | Alarmed::FolderWritten { path } => (
                path.clone().unwrap_or_else(gone),
                match alarm.what {
                    Alarmed::FileWritten { .. } => "wear.kind_file",
                    _ => "wear.kind_folder",
                },
                bytes(alarm.value),
                per_hour(bytes(alarm.limit)),
            ),
            Alarmed::ProgramWritten { path, .. } => (
                name_of(path).to_owned(),
                "wear.kind_program",
                bytes(alarm.value),
                per_hour(bytes(alarm.limit)),
            ),
            Alarmed::DiskDay { model, mounts, .. } => (
                disk(model.as_deref(), mounts),
                "wear.kind_disk",
                strings.format("wear.day", &[&bytes(alarm.value)]),
                strings.format("wear.per_day", &[&bytes(alarm.limit)]),
            ),
            Alarmed::DiskWeek {
                model,
                mounts,
                since,
            } => {
                // Whole days, at least one: a week is at most 7.
                let ticks = u64::try_from(alarm.time.saturating_sub(*since)).unwrap_or(0);
                let ticks = ticks.max(1);
                let days = ticks.div_ceil(DAY_TICKS as u64);
                let written = bytes(alarm.value);
                (
                    disk(model.as_deref(), mounts),
                    "wear.kind_disk",
                    strings.count("wear.days", days, numbers, &[&written]),
                    strings.format("wear.per_week", &[&bytes(alarm.limit)]),
                )
            }
            // The driver's own name, which no language translates.
            Alarmed::NtfsMemory => (
                "ntfs.sys".to_owned(),
                "wear.kind_driver",
                bytes(alarm.value),
                bytes(alarm.limit),
            ),
        };
        let amount = if alarm.at_least {
            text::at_least(&amount)
        } else {
            amount
        };
        [name, strings.text(kind).to_owned(), amount, limit]
    }
}

impl Line<'_> {
    /// What the line shows, as [`Row::key`] names it: the selection follows
    /// it when a newer crossing moves the lines.
    pub(crate) fn key(&self) -> String {
        match self {
            Line::Row(row) => row.key(),
            Line::Program { disk, writer, .. } => {
                format!("{}|{}|{:?}", disk.key(), writer.path, writer.subject)
            }
        }
    }

    pub(crate) fn show(&self) -> Option<Request> {
        let target = match self {
            Line::Row(row) => row.target()?,
            Line::Program { writer, .. } => {
                Target::Reveal(full_path(&writer.path, writer.subject)?)
            }
        };
        Some(match target {
            Target::Reveal(path) => Request::Reveal(path.to_owned()),
            Target::Open(path) => Request::Open(path.to_owned()),
            Target::Drives(mounts) => Request::Search(Search {
                text: mounts
                    .iter()
                    .map(|mount| format!("startwith:\"{mount}\""))
                    .collect::<Vec<_>>()
                    .join(" | "),
                // The text is terms, which a regular expression does not read.
                mode: Some(MatchMode::Anywhere),
                sort: Some(SortKey::Written),
                direction: Some(SortDir::Desc),
                ..Search::default()
            }),
        })
    }

    /// The full path of a program, whose cell shows only its file name.
    pub(crate) fn tip(&self) -> Option<&str> {
        match self {
            Line::Row(Row::Alarm(Alarm {
                what: Alarmed::ProgramWritten { path, subject },
                ..
            })) => full_path(path, *subject),
            Line::Row(_) => None,
            Line::Program { writer, .. } => full_path(&writer.path, writer.subject),
        }
    }

    /// The line's cells: [`Row::cells`], or a program's name, kind and
    /// bytes, with the hours they cover when that is not the disk's whole
    /// day.
    pub(crate) fn cells(&self, strings: &Strings, numbers: &dyn Numbers) -> [String; 4] {
        let (writer, hours) = match self {
            Line::Row(row) => return row.cells(strings, numbers),
            Line::Program { writer, hours, .. } => (writer, *hours),
        };
        let written = text::bytes(strings, numbers, writer.written);
        let amount = match hours {
            Some(hours) => strings.count("wear.hours", hours, numbers, &[&written]),
            None => written,
        };
        [
            format!("{INDENT}{}", name_of(&writer.path)),
            strings.text("wear.kind_program").to_owned(),
            amount,
            String::new(),
        ]
    }
}

/// Why the rows of the window warn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reasons {
    writes: bool,
    program: bool,
    /// Programs of a disk's day are listed, which can lack short ones.
    day_programs: bool,
    memory: bool,
}

#[derive(Default)]
pub(crate) struct Warnings {
    /// The rows the window shows, in the order they came; empty while it
    /// is closed.
    rows: Vec<Row>,
    /// When each row came, by [`Row::quiet_key`].
    warned: HashMap<String, Instant>,
}

impl Warnings {
    /// Takes the folders and the crossings of a reply at `now`: one that
    /// has a row replaces it, and one that got no row in the last day gets
    /// one. Answers whether a row changed or came, so the window flashes
    /// again.
    pub(crate) fn take(
        &mut self,
        events: &[RepeatingFolder],
        alarms: &[Alarm],
        now: Instant,
    ) -> bool {
        let copies = events.iter().map(|event| Row::Copies {
            top: event.top.clone(),
            copies: event.copies,
        });
        let alarms = alarms.iter().cloned().map(Row::Alarm);
        let mut changed = false;
        for row in copies.chain(alarms) {
            let key = row.key();
            if let Some(shown) = self.rows.iter_mut().find(|shown| shown.key() == key) {
                changed |= !same(shown, &row);
                self.warned.entry(row.quiet_key()).or_insert(now);
                *shown = row;
            } else if self
                .warned
                .get(&row.quiet_key())
                .is_none_or(|warned| now.duration_since(*warned) >= QUIET)
            {
                self.warned.insert(row.quiet_key(), now);
                self.rows.push(row);
                changed = true;
            }
        }
        changed
    }

    /// The lines of the list, in its order.
    pub(crate) fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (self.rows.iter()).flat_map(|row| std::iter::once(Line::Row(row)).chain(row.programs()))
    }

    fn reasons(&self) -> Reasons {
        let mut reasons = Reasons::default();
        for line in self.lines() {
            match line {
                Line::Program { .. } => {
                    reasons.program = true;
                    reasons.day_programs = true;
                }
                Line::Row(Row::Alarm(alarm)) => match alarm.what {
                    Alarmed::ProgramWritten { .. } => reasons.program = true,
                    Alarmed::NtfsMemory => reasons.memory = true,
                    _ => reasons.writes = true,
                },
                Line::Row(Row::Copies { .. }) => reasons.writes = true,
            }
        }
        reasons
    }

    /// The window's lead text: why the rows warn, each reason on its own
    /// line. It follows the rows, so a row never stands under words about
    /// another kind.
    pub(crate) fn lead(&self, strings: &Strings) -> String {
        let reasons = self.reasons();
        let text = |key| strings.text(key).to_owned();
        let program = if reasons.day_programs {
            let short = strings.format("wear.text_short", &[&SAMPLE_MINUTES.to_string()]);
            format!("{} {short}", strings.text("wear.text_program"))
        } else {
            text("wear.text_program")
        };
        [
            reasons.writes.then(|| text("wear.text_writes")),
            reasons.program.then_some(program),
            reasons.memory.then(|| text("wear.text_memory")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }

    /// The window closed: its rows go, and what they named stays quiet.
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
    }

    /// The window did not open: its rows go, and what they named may warn
    /// again, because nobody saw them.
    pub(crate) fn forget(&mut self) {
        for row in self.rows.drain(..) {
            self.warned.remove(&row.quiet_key());
        }
    }
}

/// Whether two rows of one subject show the same values: all but the
/// service's number of the crossing.
fn same(a: &Row, b: &Row) -> bool {
    match (a, b) {
        (Row::Copies { copies: a, .. }, Row::Copies { copies: b, .. }) => a == b,
        (Row::Alarm(a), Row::Alarm(b)) => {
            a.what == b.what
                && a.value == b.value
                && a.at_least == b.at_least
                && a.limit == b.limit
                && a.time == b.time
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alarm(what: Alarmed) -> Alarm {
        Alarm {
            number: 1,
            what,
            value: 1,
            at_least: false,
            limit: 1,
            time: 0,
        }
    }

    /// The lead text follows the rows; a memory row under words about
    /// writes to an SSD would tell the person the wrong cause.
    #[test]
    fn the_reasons_follow_the_kinds_of_rows() {
        let now = Instant::now();
        let reasons = |alarms: &[Alarm]| {
            let mut warnings = Warnings::default();
            warnings.take(&[], alarms, now);
            warnings.reasons()
        };
        let memory = alarm(Alarmed::NtfsMemory);
        let writes = alarm(Alarmed::FileWrites { path: None });
        let only = |writes, memory| Reasons {
            writes,
            memory,
            ..Reasons::default()
        };
        assert_eq!(reasons(&[]), only(false, false));
        assert_eq!(reasons(std::slice::from_ref(&memory)), only(false, true));
        assert_eq!(reasons(std::slice::from_ref(&writes)), only(true, false));
        assert_eq!(reasons(&[writes, memory]), only(true, true));
    }

    #[test]
    fn redacted_programs_with_the_same_name_keep_separate_rows_without_show() {
        let now = Instant::now();
        let mut warnings = Warnings::default();
        let program = |subject| {
            alarm(Alarmed::ProgramWritten {
                path: "writer.exe".into(),
                subject: Some(subject),
            })
        };
        assert!(warnings.take(&[], &[program(1), program(2)], now));
        let mut update = program(1);
        update.value = 2;
        assert!(warnings.take(&[], &[update], now));
        let [Row::Alarm(first), Row::Alarm(second)] = &warnings.rows[..] else {
            panic!("each program should have its own row");
        };
        assert_eq!((first.value, second.value), (2, 1));
        assert!(warnings.lines().all(|line| line.show().is_none()));
        let strings = crate::core::text::tests::english();
        assert_eq!(warnings.lead(&strings), strings.text("wear.text_program"));
    }

    /// Without a mode of its own the search takes the saved one, and under
    /// Regular expression it finds nothing.
    #[test]
    fn show_on_a_disk_searches_with_the_query_syntax() {
        let disk = Row::Alarm(alarm(Alarmed::DiskWeek {
            model: None,
            mounts: vec![r"C:\".into()],
            since: 0,
        }));
        let Some(Request::Search(search)) = Line::Row(&disk).show() else {
            panic!("a disk's row shows what was written to it");
        };
        assert_eq!(search.mode, Some(MatchMode::Anywhere));
    }

    /// The list's line number chooses what Show opens and what the tooltip
    /// names, and a newer crossing moves the programs. With the programs
    /// left out of the count, or the selection left on its number, Show
    /// opens another program's folder.
    #[test]
    fn a_program_of_a_disks_day_keeps_its_own_line_when_the_order_changes() {
        const GB: u64 = 1 << 30;
        let writer = |path: &str, gb| Writer {
            path: path.into(),
            subject: None,
            written: gb * GB,
        };
        let day = |programs| Alarm {
            value: 117 * GB,
            limit: 116 * GB,
            time: 19 * HOUR_TICKS,
            ..alarm(Alarmed::DiskDay {
                model: Some("SSD".into()),
                mounts: vec![r"C:\".into()],
                usual: 58 * GB,
                writers: gozler_core::proto::Writers { since: 1, programs },
            })
        };
        let copy = || writer(r"C:\Tools\copy.exe", 71);
        let mut warnings = Warnings::default();
        let first = day(vec![copy(), writer(r"C:\Old\copy.exe", 22)]);
        warnings.take(&[], &[first, alarm(Alarmed::NtfsMemory)], Instant::now());
        let strings = crate::core::text::tests::english();
        let cells: Vec<_> = (warnings.lines())
            .map(|line| line.cells(&strings, &crate::core::text::tests::English))
            .collect();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0][2..], ["117 GB in 24 hours", "116 GB a day"]);
        assert_eq!(
            cells[1],
            ["    copy.exe", "Program", "71.0 GB in 19 hours", ""]
        );
        assert_eq!(cells[3][0], "ntfs.sys");
        let selected = warnings.lines().nth(1).expect("a program's line").key();
        let second = day(vec![writer(r"C:\Old\copy.exe", 90), copy()]);
        warnings.take(&[], &[second], Instant::now());
        let found = (warnings.lines()).find(|line| line.key() == selected);
        let found = found.expect("the program is still listed");
        assert_eq!(found.tip(), Some(r"C:\Tools\copy.exe"));
        assert!(
            matches!(found.show(), Some(Request::Reveal(path)) if path == r"C:\Tools\copy.exe")
        );
        assert!(warnings.lines().position(|line| line.key() == selected) == Some(2));
    }

    /// The service sends a crossing again when a setting changes, and a new
    /// one when a day has passed on its own clock. A quiet time here for the
    /// disk instead of the crossing would drop that new one, and nobody
    /// would hear of the second day.
    #[test]
    fn each_crossing_of_a_disks_day_warns_once() {
        let crossed = |time| Alarm {
            time,
            ..alarm(Alarmed::DiskDay {
                model: Some("SSD".into()),
                mounts: Vec::new(),
                usual: 1,
                writers: gozler_core::proto::Writers {
                    since: 0,
                    programs: Vec::new(),
                },
            })
        };
        let now = Instant::now();
        let mut warnings = Warnings::default();
        assert!(warnings.take(&[], &[crossed(1)], now));
        warnings.clear();
        assert!(!warnings.take(&[], &[crossed(1)], now));
        assert!(warnings.take(&[], &[crossed(2)], now));
        assert!(!warnings.take(&[], &[crossed(2)], now));
    }
}
