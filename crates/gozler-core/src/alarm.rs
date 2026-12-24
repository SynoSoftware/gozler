//! The wear alarm: the limits a window sets on how much is written, and the
//! list of the limits crossed that the service sends it ([`Warnings`]).
//!
//! The files and folders are judged from each volume's table of writes
//! (`index::alarms`). This module holds what no volume holds: each
//! program's bytes over the last hour and the last day ([`Programs`]), from
//! the write counters the service samples every 5 minutes, and each disk's
//! bytes over the last day and the last week ([`DiskWrites`]), from the
//! lifetime total the disk reports.
//! Every time comes in as an argument, a FILETIME; nothing here reads a
//! clock or the system.

use std::collections::HashMap;
use std::hash::Hasher;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::index::writes::{STEP_TICKS, STEPS};
use crate::proto::{Alarm, Alarmed, WearLimits};

/// The bytes a typical user writes in a day: "A typical client usage of 20
/// GB writes per day is assumed." (Intel X18-M/X25-M SATA SSD Product
/// Manual, order 319765-002US, section 3.5.4, July 2008). Other sources
/// give 5 to 40 GB; this one is a drive maker's written assumption for
/// client drives and the middle of that range. The figure is a rough
/// estimate, far coarser than the 7 % between 10^9 and 2^30 bytes, so a GB
/// here is 2^30 bytes, as the window shows sizes.
pub const TYPICAL_DAY: u64 = 20 << 30;

/// One hour, one day and one week, in FILETIME ticks of 100 ns.
pub const HOUR_TICKS: i64 = 60 * 60 * 10_000_000;
pub const DAY_TICKS: i64 = 24 * HOUR_TICKS;
pub const WEEK_TICKS: i64 = 7 * DAY_TICKS;

/// The pool tag under which `ntfs.sys` can hold memory that it does not
/// free. The service measures this tag's nonpaged bytes
/// ([`crate::pool::nonpaged_bytes`]), not all of the driver's pool.
pub const NTFS_TAG: [u8; 4] = *b"NtFC";

/// The bytes of [`NTFS_TAG`] at which a warning comes, lowest first. It
/// comes again at each higher level, because the memory only grows until
/// Windows restarts and the person should see how far it went. The first
/// level is far above a healthy PC's.
pub const NTFS_MEMORY_LEVELS: [u64; 9] = [
    256 << 20,
    512 << 20,
    1 << 30,
    2 << 30,
    4 << 30,
    8 << 30,
    16 << 30,
    32 << 30,
    64 << 30,
];

/// The bytes of [`NTFS_TAG`] from which the memory figure is red.
pub const NTFS_MEMORY_HIGH: u64 = 2 << 30;

/// How much the memory of [`NTFS_TAG`] says to the person, which the status
/// bar shows as the colour of an icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Normal,
    /// From the level at which the warning starts.
    Elevated,
    /// From [`NTFS_MEMORY_HIGH`].
    Critical,
}

/// The state of `bytes` of [`NTFS_TAG`] memory. Its first level is the
/// warning's, so the figure and the warning never disagree.
pub fn ntfs_severity(bytes: u64) -> Severity {
    if bytes >= NTFS_MEMORY_HIGH {
        Severity::Critical
    } else if bytes >= NTFS_MEMORY_LEVELS[0] {
        Severity::Elevated
    } else {
        Severity::Normal
    }
}

/// The most crossings a list of [`Warnings`] keeps.
const WARNINGS: usize = 64;

/// The minutes between two samples of the programs' counters and the disks'
/// totals. A program that ends sooner can be missed ([`Programs::sample`]).
pub const SAMPLE_MINUTES: u64 = 5;

/// The most programs [`Programs`] keeps.
const MOST_PROGRAMS: usize = 4096;

/// The steps of one hour that make a program's last day.
const HOURS: usize = 24;

/// The daily samples [`DiskWrites`] keeps for each disk: one more than a
/// week, so the sample from 7 days ago is still there.
const SAMPLES: usize = 8;

/// The fewest whole days that make a disk's usual day. The first days of a
/// new PC or disk are installs and restored files, so a day judged against
/// fewer would nearly always warn.
pub const LEAST_DAYS: usize = 3;

/// The least bytes that a disk's day must reach to be more than usual. A
/// disk that writes little would otherwise warn at each large download.
pub const DAY_FLOOR: u64 = 5 * TYPICAL_DAY;

/// The most disks [`DiskWrites`] keeps.
const MOST_DISKS: usize = 64;

/// The week's bytes that `factor` times a typical user writes.
pub fn week_allowance(factor: u32) -> u64 {
    u64::from(factor) * 7 * TYPICAL_DAY
}

/// The day's bytes at which a disk that writes `usual` on its usual day
/// reaches `factor` times it.
pub fn day_allowance(factor: u32, usual: u64) -> u64 {
    usual.saturating_mul(u64::from(factor)).max(DAY_FLOOR)
}

/// How many times its usual day a disk wrote: the highest factor whose
/// [`day_allowance`] `written` reaches. A day is judged by this and not by
/// its bytes, because the usual day moves: a limit in bytes would rise with
/// it and warn again of the same day.
pub fn times_usual(written: u64, usual: u64) -> u64 {
    if written < DAY_FLOOR {
        return 0;
    }
    written / usual.max(1)
}

/// One limit of the wear alarm as the windows watch it: each window's
/// value, lowest first, each once. A subject is read against the highest
/// value it reaches, so a window's low limit cannot hide another window's
/// higher one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Levels(Vec<u64>);

impl Levels {
    pub fn is_off(&self) -> bool {
        self.0.is_empty()
    }

    /// The levels of [`NTFS_MEMORY_LEVELS`].
    pub fn ntfs_memory() -> Levels {
        Levels(NTFS_MEMORY_LEVELS.to_vec())
    }

    /// Adds `limit` when it is on.
    pub fn add(&mut self, limit: Option<u64>) {
        if let Some(limit) = limit
            && let Err(at) = self.0.binary_search(&limit)
        {
            self.0.insert(at, limit);
        }
    }

    /// The highest limit that `value` reaches; `None` while it is under
    /// every limit.
    pub fn reached(&self, value: u64) -> Option<u64> {
        let reached = self.0.partition_point(|&limit| limit <= value);
        self.0.get(reached.checked_sub(1)?).copied()
    }

    /// `value` read against the highest limit it reaches; `None` while it
    /// is under every limit.
    pub fn reading(&self, value: u64, at_least: bool, time: i64) -> Option<Reading> {
        let limit = self.reached(value)?;
        Some(Reading {
            value,
            at_least,
            limit,
            time,
        })
    }
}

/// The limits that the windows watch, each in the unit it is checked in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watched {
    pub file_writes: Levels,
    pub file_written: Levels,
    pub folder_written: Levels,
    pub program_written: Levels,
    /// In times the disk's usual day ([`times_usual`]).
    pub disk_day: Levels,
    /// In bytes a week ([`week_allowance`]).
    pub disk_week: Levels,
}

impl Watched {
    /// Adds the limits of one window's request.
    pub fn add(&mut self, limits: &WearLimits) {
        self.file_writes.add(limits.file_writes.map(u64::from));
        self.file_written.add(limits.file_written);
        self.folder_written.add(limits.folder_written);
        self.program_written.add(limits.program_written);
        self.disk_day.add(limits.disk_day.map(u64::from));
        self.disk_week.add(limits.disk_week.map(week_allowance));
    }
}

/// What a check read against a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The writes or bytes read.
    pub value: u64,
    /// `value` is a lower bound.
    pub at_least: bool,
    /// The limit `value` is compared with.
    pub limit: u64,
    /// When it was read, a FILETIME.
    pub time: i64,
}

/// A limit crossed, as it is saved for the next run of the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crossing {
    /// When, a FILETIME.
    pub time: i64,
    pub limit: u64,
}

/// A limit that `subject` crossed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning<S> {
    pub subject: S,
    /// The reading that crossed the limit.
    pub reading: Reading,
    /// The service's sequence number of the crossing.
    pub number: u64,
    /// The crossing stands, so the subject does not warn again: the subject
    /// is still over the limit, or, for a disk's day, the crossing is less
    /// than a day old ([`Warnings::expire`]).
    over: bool,
}

impl<S> Warning<S> {
    /// Whether the crossing stands.
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// The crossing as a reply sends it, with `what` crossed the limit.
    pub fn alarm(&self, what: Alarmed) -> Alarm {
        Alarm {
            number: self.number,
            what,
            value: self.reading.value,
            at_least: self.reading.at_least,
            limit: self.reading.limit,
            time: self.reading.time,
        }
    }
}

/// The limits crossed, each subject's latest, in a list of fixed size. A
/// subject warns once when it crosses a limit, again when it crosses a
/// higher one that a window watches, and again only after [`Self::rearm`]
/// finds it under the limit it crossed. A full list makes room by dropping
/// its weakest crossing: one under its limit first, then the one with the
/// lowest limit, then the one numbered lowest. It drops that one only when
/// it is under its limit or its limit is lower than the new crossing's;
/// otherwise it drops the new crossing. So many subjects over a low limit
/// cannot keep a higher limit from warning, and a subject dropped while
/// over its limit does not warn again at that limit while the list is
/// full. [`Self::dropped`] counts each crossing dropped or refused, so a
/// subject refused at each check counts at each check.
pub struct Warnings<S> {
    list: Vec<Warning<S>>,
    /// How many crossings the list dropped.
    dropped: u64,
    /// The service's sequence counter. A list without one records nothing,
    /// so an index that was never installed in the service warns about
    /// nothing.
    numbers: Option<&'static AtomicU64>,
}

impl<S: PartialEq> Warnings<S> {
    /// A list that holds no memory and records nothing.
    pub const fn none() -> Self {
        Warnings {
            list: Vec::new(),
            dropped: 0,
            numbers: None,
        }
    }

    /// Allocates the list at its full size. Allocate outside the index's
    /// write lock.
    pub fn allocate() -> Self {
        Warnings {
            list: Vec::with_capacity(WARNINGS),
            ..Self::none()
        }
    }

    /// Gives the list the service's sequence counter, from which it numbers
    /// every crossing from now on.
    pub fn number_from(&mut self, numbers: &'static AtomicU64) {
        self.numbers = Some(numbers);
    }

    /// Records `reading` of `subject`, read against the highest limit it
    /// reaches ([`Levels::reading`]), with the counter's next number, unless
    /// the subject is already over a limit as high. Answers whether it
    /// recorded a crossing.
    pub fn check(&mut self, subject: S, reading: Reading) -> bool {
        let Some(numbers) = self.numbers else {
            return false;
        };
        if !self.is_new(&subject, reading.limit) {
            return false;
        }
        let at = self.list.iter().position(|w| w.subject == subject);
        if at.is_none() && self.list.len() == WARNINGS {
            let weakest = (0..self.list.len())
                .min_by_key(|&at| {
                    let w = &self.list[at];
                    (w.over, w.reading.limit, w.number)
                })
                .expect("a full list holds warnings");
            self.dropped += 1;
            let w = &self.list[weakest];
            if w.over && w.reading.limit >= reading.limit {
                return false;
            }
            self.list.swap_remove(weakest);
        }
        let warning = Warning {
            subject,
            reading,
            number: numbers.fetch_add(1, Ordering::AcqRel) + 1,
            over: true,
        };
        match at {
            Some(at) => self.list[at] = warning,
            None => self.list.push(warning),
        }
        true
    }

    /// Whether `subject` at `limit` is a new crossing: it is not already
    /// over a limit as high.
    pub fn is_new(&self, subject: &S, limit: u64) -> bool {
        !(self.list.iter()).any(|w| w.subject == *subject && w.over && w.reading.limit >= limit)
    }

    /// Takes over a crossing of `limit` at `time` that an earlier run of the
    /// service recorded, so the subject does not warn again. It has no
    /// number, because its numbers started again.
    pub fn restore(&mut self, subject: S, crossing: Crossing) {
        self.list.push(Warning {
            subject,
            reading: Reading {
                value: 0,
                at_least: false,
                limit: crossing.limit,
                time: crossing.time,
            },
            number: 0,
            over: true,
        });
    }

    /// The crossing of `subject` that stands.
    pub fn standing(&self, subject: &S) -> Option<Crossing> {
        let warning = (self.list.iter()).find(|w| w.subject == *subject && w.over)?;
        Some(Crossing {
            time: warning.reading.time,
            limit: warning.reading.limit,
        })
    }

    /// Lets each subject that crossed its limit `ticks` or more before
    /// `now` warn again, also while it is still over. A time after `now`,
    /// from a clock set back, counts as that old.
    pub fn expire(&mut self, now: i64, ticks: i64) {
        for warning in &mut self.list {
            if !(0..ticks).contains(&now.saturating_sub(warning.reading.time)) {
                warning.over = false;
            }
        }
    }

    /// Lets each subject that `value` now reads under every limit it
    /// crossed warn again. `value` answers a subject's value now and the
    /// limits watched for it, or `None` for a subject it did not read,
    /// which stays as it was. A subject under the highest limit it crossed
    /// but still at a lower watched one stays over that lower one, so it
    /// warns again at the higher limit, and not at the lower one.
    pub fn rearm<'a>(&mut self, mut value: impl FnMut(&S) -> Option<(u64, &'a Levels)>) {
        for warning in self.list.iter_mut().filter(|w| w.over) {
            let Some((value, levels)) = value(&warning.subject) else {
                continue;
            };
            if value >= warning.reading.limit {
                continue;
            }
            match levels.reached(value) {
                Some(lower) => warning.reading.limit = lower,
                None => warning.over = false,
            }
        }
    }

    /// Whether some subject is over its limit, so [`Self::rearm`] has work.
    pub fn any_over(&self) -> bool {
        self.list.iter().any(|w| w.over)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Warning<S>> {
        self.list.iter()
    }

    /// How many crossings the list dropped since it was made.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// A process as the service samples it.
#[derive(Clone, Copy, Debug)]
pub struct Process<'a> {
    pub id: u32,
    /// When the process started, a FILETIME. With `id`, it tells the
    /// process from a later one that reuses its id.
    pub created: i64,
    /// The full path of its program.
    pub image: &'a str,
    /// The bytes it asked to write since it started, to any handle: files,
    /// pipes and devices (`WriteTransferCount`).
    pub written: u64,
}

/// The bytes each program wrote in each step of the last hour and of the
/// last day, by the full path of the program, summed over its processes. A
/// program keeps its row after its processes exit, until its steps leave the
/// day.
#[derive(Default)]
pub struct Programs {
    /// Each process at the last sample, with its counter then.
    seen: HashMap<(u32, i64), u64>,
    rows: HashMap<String, ProgramRow>,
    /// The step the last hour ends in: a FILETIME divided by
    /// [`STEP_TICKS`].
    step: i64,
    /// When the last sample was taken; `None` before the first.
    sampled: Option<i64>,
    /// When the counting of the rows began; `None` before the first sample.
    since: Option<i64>,
}

#[derive(Clone, Copy, Default)]
struct ProgramRow {
    hour: [u64; STEPS],
    day: [u64; HOURS],
}

impl ProgramRow {
    fn day_bytes(&self) -> u64 {
        self.day.iter().sum()
    }
}

/// The slot of `step` in a row of `N` steps.
fn slot<const N: usize>(step: i64) -> usize {
    step.rem_euclid(N as i64) as usize
}

/// Empties the slots of the steps after `from` up to `to`.
fn pass<const N: usize>(slots: &mut [u64; N], from: i64, to: i64) {
    for passed in 1..=(to - from).min(N as i64) {
        slots[slot::<N>(from + passed)] = 0;
    }
}

/// The one-hour step that holds the 5-minute `step`.
fn hour_of(step: i64) -> i64 {
    step.div_euclid(STEPS as i64)
}

impl Programs {
    /// Adds what each of `processes` wrote since the last sample to its
    /// program's steps of `now`. A process that the last sample did not see
    /// and that started before it gives only its counter, as the base of
    /// the next sample: its counter holds the bytes of its whole life. A
    /// process that ran only between two samples is missed.
    pub fn sample<'a>(&mut self, now: i64, processes: impl IntoIterator<Item = Process<'a>>) {
        let step = now.div_euclid(STEP_TICKS);
        self.move_to(step);
        let mut seen = HashMap::with_capacity(self.seen.len());
        for process in processes {
            let id = (process.id, process.created);
            let before = match self.seen.get(&id) {
                Some(&before) => Some(before),
                None if self.sampled.is_some_and(|at| process.created >= at) => Some(0),
                None => None,
            };
            seen.insert(id, process.written);
            let Some(grew) = before.map(|before| process.written.saturating_sub(before)) else {
                continue;
            };
            if grew == 0 {
                continue;
            }
            if let Some(row) = self.row(process.image, grew) {
                for bytes in [
                    &mut row.hour[slot::<STEPS>(step)],
                    &mut row.day[slot::<HOURS>(hour_of(step))],
                ] {
                    *bytes = bytes.saturating_add(grew);
                }
            }
        }
        self.seen = seen;
        self.sampled = Some(now);
        self.since.get_or_insert(now);
    }

    /// The row of `program`, which now wrote `grew` bytes. In a full table a
    /// new program takes the row of the one that wrote least in the day,
    /// and gets none when it wrote less than that one, so many small
    /// programs cannot hide a large writer.
    fn row(&mut self, program: &str, grew: u64) -> Option<&mut ProgramRow> {
        if !self.rows.contains_key(program) {
            if self.rows.len() == MOST_PROGRAMS {
                let (least, bytes) = (self.rows.iter())
                    .map(|(program, row)| (program, row.day_bytes()))
                    .min_by_key(|&(_, bytes)| bytes)
                    .expect("a full table holds programs");
                if grew <= bytes {
                    return None;
                }
                let least = least.clone();
                self.rows.remove(&least);
            }
            self.rows.insert(program.to_owned(), ProgramRow::default());
        }
        self.rows.get_mut(program)
    }

    /// Ends the hour and the day in `step`, emptying each step they leave,
    /// and drops the programs that wrote nothing in the day. A step more
    /// than an hour before the last one means that the clock was set back,
    /// so the counting starts again.
    fn move_to(&mut self, step: i64) {
        if step > self.step {
            for row in self.rows.values_mut() {
                pass(&mut row.hour, self.step, step);
                pass(&mut row.day, hour_of(self.step), hour_of(step));
            }
            self.step = step;
            self.rows.retain(|_, row| row.day_bytes() > 0);
        } else if step <= self.step - STEPS as i64 {
            self.rows.clear();
            self.since = None;
            self.step = step;
        }
    }

    /// The bytes `program` wrote in the last hour.
    pub fn written(&self, program: &str) -> u64 {
        (self.rows.get(program)).map_or(0, |row| row.hour.iter().sum())
    }

    /// Each program and the bytes it wrote in the last hour.
    pub fn hour(&self) -> impl Iterator<Item = (&str, u64)> {
        self.rows
            .iter()
            .map(|(program, row)| (program.as_str(), row.hour.iter().sum()))
    }

    /// The `most` programs that wrote the most in the last day, the largest
    /// writer first, each with its bytes.
    pub fn top_of_day(&self, most: usize) -> Vec<(&str, u64)> {
        let mut programs: Vec<(&str, u64)> = (self.rows.iter())
            .map(|(program, row)| (program.as_str(), row.day_bytes()))
            .collect();
        programs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        programs.truncate(most);
        programs
    }

    /// When the counting began, a FILETIME: the last day is whole once this
    /// is a day ago. `None` before the first sample.
    pub fn since(&self) -> Option<i64> {
        self.since
    }
}

/// The bytes a disk wrote since a sample of its lifetime total.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub written: u64,
    /// When the sample that `written` counts from was taken, a FILETIME.
    pub since: i64,
}

/// What a disk wrote lately, as [`DiskWrites::add`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recent {
    /// Over a day or less.
    pub day: Span,
    /// Over a week or less.
    pub week: Span,
    /// [`DiskWrites::usual_day`].
    pub usual: Option<u64>,
}

/// Each disk's lifetime total of bytes written, once a day for the last 8
/// days, which the service keeps across restarts, and once an hour for the
/// last day, which it does not. A disk is known by [`disk_key`].
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskWrites {
    disks: Vec<DiskSamples>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DiskSamples {
    key: String,
    /// One a day, oldest first.
    samples: Vec<Sample>,
    /// One an hour, oldest first, none older than a day. They are not
    /// saved, so the registry is not written every hour.
    #[serde(skip)]
    hours: Vec<Sample>,
    /// The crossing of its day limit that stands, in times its usual day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    crossed: Option<Crossing>,
}

impl DiskSamples {
    /// What the disk wrote since the oldest sample at most `ticks` before
    /// `now`, at a lifetime total of `written`.
    fn span(&self, now: i64, written: u64, ticks: i64) -> Span {
        let oldest = (self.samples.iter().chain(&self.hours))
            .filter(|sample| now - sample.time <= ticks)
            .min_by_key(|sample| sample.time)
            .expect("the newest daily sample is at most a day old");
        Span {
            written: written - oldest.written,
            since: oldest.time,
        }
    }

    /// The middle one of the days between the daily samples, and the higher
    /// of the two middle ones. An average would rise with one bad day and
    /// hide the next.
    fn usual_day(&self) -> Option<u64> {
        let mut days: Vec<u64> = (self.samples.windows(2))
            .map(|pair| pair[1].written.saturating_sub(pair[0].written))
            .collect();
        if days.len() < LEAST_DAYS {
            return None;
        }
        days.sort_unstable();
        Some(days[days.len() / 2])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Sample {
    time: i64,
    written: u64,
}

/// Whether the newest of `samples` is at least `every` before `now`.
fn is_due(samples: &[Sample], now: i64, every: i64) -> bool {
    (samples.last()).is_none_or(|last| now - last.time >= every)
}

impl DiskWrites {
    /// The samples saved as [`Self::to_json`] wrote them, past the most
    /// disks and samples cut off. A sample before 1601, which no FILETIME
    /// is, is dropped, so [`Self::add`] can subtract any sample's time from
    /// the current one.
    ///
    /// # Errors
    ///
    /// The text is not the JSON of the samples.
    pub fn from_json(json: &str) -> Result<DiskWrites, serde_json::Error> {
        let mut writes: DiskWrites = serde_json::from_str(json)?;
        writes.disks.truncate(MOST_DISKS);
        for disk in &mut writes.disks {
            disk.samples.retain(|sample| sample.time >= 0);
            disk.samples.sort_unstable_by_key(|sample| sample.time);
            let extra = disk.samples.len().saturating_sub(SAMPLES);
            disk.samples.drain(..extra);
        }
        Ok(writes)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the samples are plain numbers and strings")
    }

    /// The bytes the disk of `key` writes on its usual day: the middle one
    /// of its last 7 days, or `None` while fewer than 3 are known. A day is
    /// never shorter than 24 hours, and longer when nothing read the disk
    /// for a while, so the usual day can only be too high.
    pub fn usual_day(&self, key: &str) -> Option<u64> {
        (self.disks.iter())
            .find(|disk| disk.key == key)?
            .usual_day()
    }

    /// Each disk whose crossing of its day limit stood, by its key.
    pub fn crossings(&self) -> impl Iterator<Item = (&str, Crossing)> {
        (self.disks.iter()).filter_map(|disk| Some((disk.key.as_str(), disk.crossed?)))
    }

    /// Keeps the crossing of its day limit that stands for the disk of
    /// `key`. Answers whether that changed, so that it needs saving.
    pub fn set_crossing(&mut self, key: &str, crossed: Option<Crossing>) -> bool {
        let Some(disk) = self.disks.iter_mut().find(|disk| disk.key == key) else {
            return false;
        };
        std::mem::replace(&mut disk.crossed, crossed) != crossed
    }

    /// Reads that the disk of `key` has written `written` bytes over its
    /// life at `now`, and answers what it wrote lately, and whether the
    /// daily samples changed so that they need saving. A day after the
    /// newest daily sample, `now` becomes one, and an hour after the newest
    /// hourly sample, one of those.
    ///
    /// The day and the week can only count low: each starts at a sample
    /// inside it, and a disk with a shorter history counts from its first
    /// sample. A total below a daily sample, from another disk with the same
    /// key or a reset counter, drops the disk's samples, and so does a daily
    /// sample after `now`, from a clock set back. An hourly sample that is
    /// wrong in one of these ways drops only the hourly ones.
    pub fn add(&mut self, key: &str, now: i64, written: u64) -> (Recent, bool) {
        let at = match self.disks.iter().position(|disk| disk.key == key) {
            Some(at) => at,
            None => {
                if self.disks.len() == MOST_DISKS {
                    let stalest = (0..self.disks.len())
                        .min_by_key(|&at| self.disks[at].samples.last().map(|s| s.time))
                        .expect("a full list holds disks");
                    self.disks.swap_remove(stalest);
                }
                self.disks.push(DiskSamples {
                    key: key.to_owned(),
                    samples: Vec::with_capacity(SAMPLES),
                    hours: Vec::new(),
                    crossed: None,
                });
                self.disks.len() - 1
            }
        };
        let disk = &mut self.disks[at];
        let count = disk.samples.len();
        let is_wrong = |sample: &Sample| sample.written > written || sample.time > now;
        if disk.samples.iter().any(is_wrong) {
            disk.samples.clear();
            disk.hours.clear();
        }
        // The clock can have been wrong for a moment after the last daily
        // sample, so a wrong hour says nothing against the days.
        if disk.hours.iter().any(is_wrong) {
            disk.hours.clear();
        }
        let sample = Sample { time: now, written };
        let due = is_due(&disk.samples, now, DAY_TICKS);
        if due {
            if disk.samples.len() == SAMPLES {
                disk.samples.remove(0);
            }
            disk.samples.push(sample);
        }
        disk.hours.retain(|s| now - s.time <= DAY_TICKS);
        if is_due(&disk.hours, now, HOUR_TICKS) {
            disk.hours.push(sample);
        }
        let recent = Recent {
            day: disk.span(now, written, DAY_TICKS),
            week: disk.span(now, written, WEEK_TICKS),
            usual: disk.usual_day(),
        };
        (recent, due || disk.samples.len() != count)
    }
}

/// The key a disk's samples are kept under: a hash of its serial number,
/// so the saved samples do not hold the serial. Another hash function in a
/// later build only starts every disk's history again, which counts low.
pub fn disk_key(serial: &str) -> String {
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write(serial.as_bytes());
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    static NUMBERS: AtomicU64 = AtomicU64::new(0);

    /// A list that numbers its crossings.
    fn list<S: PartialEq>() -> Warnings<S> {
        let mut warnings = Warnings::allocate();
        warnings.number_from(&NUMBERS);
        warnings
    }

    fn levels(limits: &[u64]) -> Levels {
        let mut levels = Levels::default();
        for &limit in limits {
            levels.add(Some(limit));
        }
        levels
    }

    /// A window that watches 1 write an hour must not keep another window
    /// at 3,600 from warning. Read against 1 alone, a file would warn once
    /// at 1, never again while it stays over, and the reply to the window
    /// at 3,600 leaves a crossing read at 1 out. A file that falls back
    /// under 3,600 but stays over 1 must warn again at 3,600 only; warned
    /// again at 1, it would warn each time it went over 3,600 and back.
    #[test]
    fn a_low_limit_of_another_window_does_not_silence_a_higher_one() {
        let mut warnings = list();
        let watched = levels(&[1, 3_600]);
        let at = |value| watched.reading(value, false, 0).expect("over the lowest");
        assert!(warnings.check("nvlog.bin", at(1)));
        assert!(!warnings.check("nvlog.bin", at(2_000)));
        assert!(warnings.check("nvlog.bin", at(3_600)));
        assert!(!warnings.check("nvlog.bin", at(5_000)));
        let crossed: Vec<u64> = warnings.iter().map(|w| w.reading.limit).collect();
        assert_eq!(crossed, [3_600]);
        warnings.rearm(|_| Some((2_000, &watched)));
        assert!(!warnings.check("nvlog.bin", at(2_000)));
        assert!(warnings.check("nvlog.bin", at(3_600)));
        // A list full of files over 1 takes a file at 3,600 in place of one
        // of them, and refuses another file at 1.
        let mut full = list();
        for file in 0..WARNINGS as u32 {
            assert!(full.check(file, at(1)));
        }
        assert!(full.check(1_000, at(3_600)));
        assert!(!full.check(1_001, at(1)));
    }

    /// A window that raises its limit from 2 GB to 5 GB must warn when the
    /// file reaches 5 GB, although the file stayed over 2 GB all along.
    #[test]
    fn a_raised_limit_warns_at_its_new_value() {
        let mut warnings = list();
        let before = levels(&[2 * GB]);
        let crossed = before.reading(2 * GB, false, 0).expect("at the limit");
        assert!(warnings.check("cache.db", crossed));
        let after = levels(&[5 * GB]);
        assert_eq!(after.reading(3 * GB, false, 0), None);
        let crossed = after.reading(5 * GB, false, 0).expect("at the new limit");
        assert!(warnings.check("cache.db", crossed));
    }

    /// A disk that one sample could not read must keep its warning. Taken
    /// as under its limit, it would warn again with a new number at the
    /// next sample that reads it.
    #[test]
    fn a_disk_missing_from_a_sample_does_not_warn_again() {
        let mut warnings = list();
        let watched = levels(&[70 * GB]);
        let over = || watched.reading(80 * GB, false, 0).expect("over the limit");
        assert!(warnings.check("disk", over()));
        warnings.rearm(|_| None);
        assert!(!warnings.check("disk", over()));
    }

    /// A write counter read twice in one step must give only what it grew,
    /// and the bytes must leave the hour 12 steps later; a slot error would
    /// warn on bytes written long ago or count a process's whole life.
    #[test]
    fn a_program_crosses_its_limit_only_on_bytes_of_the_last_hour() {
        let mut programs = Programs::default();
        let image = r"C:\nv\container.exe";
        let process = |written| Process {
            id: 40,
            created: 0,
            image,
            written,
        };
        let step = |n: i64| 1_000 * STEP_TICKS + n * STEP_TICKS;
        // The first sample is the base: 50 GB of the process's past life.
        programs.sample(step(0), [process(50 * GB)]);
        assert_eq!(programs.written(image), 0);
        // 1 GB in each of the next 12 steps: 12 GB in the hour.
        for n in 1..=12 {
            programs.sample(step(n), [process(50 * GB + n as u64 * GB)]);
        }
        assert_eq!(programs.written(image), 12 * GB);
        // A process that starts after the last sample counts from 0.
        let other = Process {
            id: 41,
            created: step(12) + 1,
            image,
            written: 2 * GB,
        };
        programs.sample(step(13), [process(63 * GB), other]);
        assert_eq!(programs.written(image), 14 * GB);
        // Two steps with no writes push two steps out of the hour.
        programs.sample(step(15), [process(63 * GB), other]);
        assert_eq!(programs.written(image), 12 * GB);
    }

    /// A large writer that comes when small programs fill the table, as a
    /// build's scripts do, must still get a row; and the day must hold what
    /// the hour already left. Without either, the warning names the wrong
    /// programs.
    #[test]
    fn a_large_writer_leads_the_day_although_small_programs_filled_the_table_first() {
        let mut programs = Programs::default();
        let step = |n: i64| (1_000 + n) * STEP_TICKS;
        let names: Vec<String> = (0..MOST_PROGRAMS).map(|n| format!("{n}.exe")).collect();
        let small = (names.iter().zip(1..)).map(|(name, id)| Process {
            id,
            created: step(0),
            image: name,
            written: 1,
        });
        let large = Process {
            id: 0,
            created: step(1),
            image: "copy.exe",
            written: 70 * GB,
        };
        programs.sample(step(0), []);
        programs.sample(step(1), small);
        programs.sample(step(2), [large]);
        assert_eq!(programs.written("copy.exe"), 70 * GB);
        // 20 hours later the hour is empty and the day still holds it.
        programs.sample(step(20 * 12), []);
        assert_eq!(programs.written("copy.exe"), 0);
        assert_eq!(programs.top_of_day(1), [("copy.exe", 70 * GB)]);
        // A day after the write it is gone.
        programs.sample(step(25 * 12), []);
        assert!(programs.top_of_day(1).is_empty());
    }

    fn day(d: f64) -> i64 {
        (d * DAY_TICKS as f64) as i64
    }

    /// The week must start at most 7 days back, so a burst written 7.5
    /// days ago does not count, and a short history counts from its first
    /// sample. A window that reached the sample 8 days back would warn on
    /// bytes the person wrote before the week.
    #[test]
    fn the_week_never_counts_bytes_from_before_the_week() {
        let mut writes = DiskWrites::default();
        writes.add("disk", day(0.0), 0);
        // 100 GB at day 0.5, then 10 GB a day, read daily.
        for d in 1..=7 {
            writes.add("disk", day(d as f64), 100 * GB + (d - 1) * 10 * GB);
        }
        // At day 7, the day-0 sample is exactly a week old and still counts.
        let (at_seven, _) = writes.add("disk", day(7.0), 160 * GB);
        assert_eq!(at_seven.week.written, 160 * GB);
        // At day 7.6 the burst is past the week: the week starts at day 1.
        let (recent, _) = writes.add("disk", day(7.6), 166 * GB);
        assert_eq!(
            recent.week,
            Span {
                written: 66 * GB,
                since: day(1.0)
            }
        );
        // A new disk under the key, with a lower total, starts again.
        let (fresh, saved) = writes.add("disk", day(7.7), 5 * GB);
        assert_eq!(fresh.week.written, 0);
        assert!(saved);
    }

    /// The seven days of a real disk, of which one wrote 148 GB against 51
    /// to 73 GB on the others. At 2 times the usual day only that one may
    /// warn; an average, or a usual day known too early, would miss it or
    /// warn on another.
    #[test]
    fn only_the_day_far_above_the_usual_one_reaches_twice_it() {
        const MB: u64 = 1 << 20;
        let days = [58.2, 51.4, 72.0, 58.3, 56.5, 147.9, 73.0].map(|gb| (gb * 1_024.0) as u64 * MB);
        let mut writes = DiskWrites::default();
        let mut total = 0;
        writes.add("disk", 0, total);
        let mut over = Vec::new();
        for (n, written) in days.into_iter().enumerate() {
            // Read just before the day's sample, against the days before.
            total += written;
            let (recent, _) = writes.add("disk", day((n + 1) as f64) - 1, total);
            assert_eq!(recent.usual.is_some(), n >= 3);
            if recent
                .usual
                .is_some_and(|usual| times_usual(recent.day.written, usual) >= 2)
            {
                over.push(n);
            }
            writes.add("disk", day((n + 1) as f64), total);
        }
        assert_eq!(over, [5]);
        // A disk that writes 3 GB a day does not warn at a 60 GB download.
        assert_eq!(times_usual(60 << 30, 3 << 30), 0);
        assert_eq!(times_usual(100 << 30, 3 << 30), 33);
    }

    /// The hourly samples are gone after a restart. The day then starts at
    /// a daily sample inside it; taken from an older one, it would count
    /// writes from before the day and warn of them.
    #[test]
    fn a_day_read_after_a_restart_counts_no_bytes_from_before_the_day() {
        let mut writes = DiskWrites::default();
        writes.add("disk", day(0.0), 0);
        writes.add("disk", day(1.0), 200 * GB);
        for hour in 1..=20 {
            writes.add(
                "disk",
                day(1.0) + hour * HOUR_TICKS,
                200 * GB + hour as u64 * GB,
            );
        }
        // With the hours, the day rolls: at day 2.5 it starts at day 1.5.
        let (rolling, _) = writes.add("disk", day(2.5), 230 * GB);
        assert_eq!(rolling.day.written, 18 * GB);
        let json = writes.to_json();
        let mut restarted = DiskWrites::from_json(&json).expect("the saved samples parse");
        let (recent, _) = restarted.add("disk", day(2.6), 232 * GB);
        assert_eq!(recent.day.written, 2 * GB);
    }

    /// A clock that runs ahead for a moment after a start leaves an hourly
    /// sample in the future. When that sample dropped the saved days too, the
    /// disk had no usual day, and so no warning, for three days.
    #[test]
    fn an_hour_from_a_wrong_clock_does_not_drop_the_saved_days() {
        let mut writes = DiskWrites::default();
        for d in 0..=4 {
            writes.add("disk", day(d as f64), d * 50 * GB);
        }
        writes.add("disk", day(4.4), 210 * GB);
        let (recent, saved) = writes.add("disk", day(4.2), 211 * GB);
        assert_eq!(recent.usual, Some(50 * GB));
        assert_eq!(recent.day.written, 11 * GB);
        assert!(!saved);
    }

    /// The crossing of a disk's day outlives the service. Without that, each
    /// restart within the day warns again, and can no longer name the
    /// programs. It ends after a day, so a disk that stays over its limit
    /// does not stay silent.
    #[test]
    fn a_day_that_warned_warns_again_after_a_day_and_not_after_a_restart() {
        let mut writes = DiskWrites::default();
        writes.add("disk", day(0.0), 0);
        let crossing = Crossing {
            time: day(0.5),
            limit: 2,
        };
        assert!(writes.set_crossing("disk", Some(crossing)));
        assert!(!writes.set_crossing("disk", Some(crossing)));
        let restarted = DiskWrites::from_json(&writes.to_json()).expect("the saved samples parse");
        let mut warnings = Warnings::allocate();
        for (key, crossing) in restarted.crossings() {
            warnings.restore(key.to_owned(), crossing);
        }
        let disk = "disk".to_owned();
        warnings.expire(day(1.4), DAY_TICKS);
        assert!(!warnings.is_new(&disk, 2));
        assert!(warnings.is_new(&disk, 3));
        warnings.expire(day(1.5), DAY_TICKS);
        assert!(warnings.is_new(&disk, 2));
    }

    /// The memory figure turns elevated where the warning starts and
    /// critical at the high mark. A figure that turned at another point
    /// would show a colour before its warning, or never.
    #[test]
    fn the_memory_figure_changes_state_where_the_warning_starts_and_at_the_high_mark() {
        let first = NTFS_MEMORY_LEVELS[0];
        assert_eq!(ntfs_severity(first - 1), Severity::Normal);
        assert_eq!(ntfs_severity(first), Severity::Elevated);
        assert_eq!(ntfs_severity(NTFS_MEMORY_HIGH - 1), Severity::Elevated);
        assert_eq!(ntfs_severity(NTFS_MEMORY_HIGH), Severity::Critical);
    }
}
