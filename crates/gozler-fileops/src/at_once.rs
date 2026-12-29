//! How many files a copy copies at once on each [`Lane`], and how Gozler finds
//! the fastest number for a drive that does not say what it is: a share, and a
//! disk that does not tell whether it seeks.
//!
//! The copy itself is the measurement. A lane copies for a second with its
//! first number. For small files on a share it doubles the number while that is
//! faster, because a server that is far away needs more files at once to fill
//! the line. When the first number is the best so far, it tries half of it, and
//! so on down to one file, until one is slower. Equal ones do not end that,
//! because a hard disk is as slow with 2 large files as with 16 and fast only
//! with one. Most drives are slower with fewer files, so only a copy that has
//! run for a while tries them, and a short one loses no time; a copy that ends
//! more files a second than a seeking drive can never tries them. The window
//! saves the number, so a drive is measured once, and again only when the
//! person asks. A copy whose two ends can both be the slow one measures for
//! itself, never above a saved number, and saves nothing.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

use crate::pool::Lane;
use crate::settings::Count;
use crate::volumes::{CopyPlan, Disk, VolumeClass};

/// How long a number is measured, at least.
const TRIAL: Duration = Duration::from_secs(1);
/// How many files a number is measured with, at least: with fewer, the ones
/// that are only half done at either end decide the result.
const FILES: usize = 16;
/// Without a file that ends for this long, the copy was paused or the lane had
/// no files, so the measurement starts again.
const GAP: Duration = Duration::from_secs(3);
/// A smaller number wins only when it is this much faster, so chance does not
/// decide.
const FASTER: f64 = 1.1;
/// How long a copy runs before it tries fewer files at once. On a simulated SSD
/// these trials took a sixth of the time of a copy of 4 seconds.
const FEWER_AFTER: Duration = Duration::from_secs(10);
/// Files a second that a drive which seeks does not reach. A copy that ends
/// more of them with its first number tries no fewer: only a drive that seeks
/// is faster with fewer files, and the trials would slow every other one.
const SEEKS_BELOW: f64 = 250.0;

/// How many files that are not large a drive copies at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtOnce {
    pub number: usize,
    /// The speed settings' number for a drive that says what it is.
    pub default: Option<usize>,
    pub origin: Origin,
}

/// Where a drive's number comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The speed settings, or the person.
    Set,
    Detected,
    /// A copy looks for the fastest number, or the next one will.
    Detecting,
}

/// What is known of one drive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
struct Known {
    /// For files that are not large.
    files: Number,
    large_files: Option<Count>,
}

/// How many files a drive copies at once, and who decided it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Number {
    #[default]
    Unknown,
    /// By the person.
    Chosen(Count),
    /// By a copy.
    Detected(Count),
    /// The person asked to detect the number, and no copy has found it yet.
    Wanted,
}

impl Number {
    fn count(self) -> Option<Count> {
        match self {
            Number::Chosen(count) | Number::Detected(count) => Some(count),
            Number::Unknown | Number::Wanted => None,
        }
    }
}

/// [`Known`] as `ui.json` holds it. A file saved with other keys would lose
/// the person's number.
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<Count>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    large_files: Option<Count>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    detected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    wanted: bool,
}

impl From<Saved> for Known {
    fn from(saved: Saved) -> Known {
        let files = match saved.files {
            Some(count) if saved.detected => Number::Detected(count),
            Some(count) => Number::Chosen(count),
            None if saved.wanted => Number::Wanted,
            None => Number::Unknown,
        };
        Known {
            files,
            large_files: saved.large_files,
        }
    }
}

impl From<Known> for Saved {
    fn from(known: Known) -> Saved {
        Saved {
            files: known.files.count(),
            large_files: known.large_files,
            detected: matches!(known.files, Number::Detected(_)),
            wanted: known.files == Number::Wanted,
        }
    }
}

/// What is known of each drive, by a name that a restart does not change. The
/// window saves it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KnownDrives(BTreeMap<String, Known>);

impl KnownDrives {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A damaged entry is left out, so its drive is measured again and the others
/// stay.
impl<'de> Deserialize<'de> for KnownDrives {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<KnownDrives, D::Error> {
        let saved = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
        Ok(KnownDrives(
            (saved.into_iter())
                .filter_map(|(name, known)| Some((name, serde_json::from_value(known).ok()?)))
                .collect(),
        ))
    }
}

/// What the running copies and the window share of the drives.
#[derive(Debug, Default)]
pub(crate) struct Kept(Mutex<Table>);

#[derive(Debug, Default)]
struct Table {
    known: KnownDrives,
    /// The disks that a copy of this session uses, because the person points
    /// at a disk.
    used: HashMap<Disk, Used>,
}

#[derive(Debug)]
struct Used {
    /// [`Drive::name`].
    name: String,
    /// What it copies while no number is known of it.
    now: AtOnce,
    /// Counts what the person asked for, after which a running copy that uses
    /// the disk searches from the start. It never falls ([`Drives::requests`]).
    requests: u64,
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.0.lock().expect("no thread panics with the drives")
    }

    pub(crate) fn set(&self, known: KnownDrives) {
        self.lock().known = known;
    }

    pub(crate) fn known(&self) -> KnownDrives {
        self.lock().known.clone()
    }

    /// Takes in the drives of a copy.
    pub(crate) fn meet(&self, drives: &Drives) {
        let mut table = self.lock();
        for drive in &drives.all {
            let number = drive.usual.get();
            let now = if drive.class.is_searched() {
                AtOnce {
                    number,
                    default: None,
                    origin: Origin::Detecting,
                }
            } else {
                AtOnce {
                    number,
                    default: Some(number),
                    origin: Origin::Set,
                }
            };
            // A copy that runs on the disk may not have seen the last request
            // yet.
            let requests = (table.used.get(&drive.disk)).map_or(0, |used| used.requests);
            let used = Used {
                name: drive.name.clone(),
                now,
                requests,
            };
            table.used.insert(drive.disk.clone(), used);
        }
    }

    /// `None` when no copy of this session uses `disk`.
    pub(crate) fn of(&self, disk: &Disk) -> Option<AtOnce> {
        let table = self.lock();
        let used = table.used.get(disk)?;
        let known = table.known.0.get(&used.name).copied().unwrap_or_default();
        let (number, origin) = match known.files {
            Number::Chosen(files) => (files.get(), Origin::Set),
            Number::Detected(files) => (files.get(), Origin::Detected),
            Number::Wanted => (used.now.number, Origin::Detecting),
            Number::Unknown => (used.now.number, used.now.origin),
        };
        Some(AtOnce {
            number,
            origin,
            ..used.now
        })
    }

    /// Sets the number of `disk`, also for the copies that run. Its default
    /// is not kept, so the drive follows the speed settings again.
    pub(crate) fn choose(&self, disk: &Disk, files: Count) {
        self.change(disk, |known, default| {
            known.files = if Some(files.get()) == default {
                Number::Unknown
            } else {
                Number::Chosen(files)
            };
        });
    }

    /// Forgets what is known of `disk`, so that the copy that runs, or the next
    /// one, measures it.
    pub(crate) fn detect(&self, disk: &Disk) {
        self.change(disk, |known, _| {
            *known = Known {
                files: Number::Wanted,
                large_files: None,
            };
        });
    }

    /// Changes what is known of `disk`, which `change` gets with its default.
    fn change(&self, disk: &Disk, change: impl FnOnce(&mut Known, Option<usize>)) {
        let mut table = self.lock();
        let Some(used) = table.used.get_mut(disk) else {
            return;
        };
        used.requests += 1;
        let (name, default) = (used.name.clone(), used.now.default);
        if let Some(number) = default {
            used.now = AtOnce {
                number,
                default,
                origin: Origin::Set,
            };
        }
        let mut known = table.known.0.remove(&name).unwrap_or_default();
        change(&mut known, default);
        if known != Known::default() {
            table.known.0.insert(name, known);
        }
    }
}

/// One disk under a name that a restart does not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Drive {
    pub(crate) disk: Disk,
    pub(crate) name: String,
    pub(crate) class: VolumeClass,
    /// How many files that are not large the speed settings give its class.
    pub(crate) usual: Count,
}

/// The drives of one copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Drives {
    all: Vec<Drive>,
    /// The names of the drive that the numbers found belong to. Empty when
    /// either end can be the slow one, so the numbers hold for this copy alone.
    judged: Vec<String>,
}

impl Drives {
    pub(crate) fn of(source: Vec<Drive>, target: Vec<Drive>) -> Drives {
        let one_disk =
            (source.iter()).any(|drive| target.iter().any(|other| other.disk == drive.disk));
        let is_fast = |end: &[Drive]| end.iter().all(|drive| drive.class == VolumeClass::Ssd);
        let judged = if one_disk || is_fast(&source) {
            &target[..]
        } else if is_fast(&target) {
            &source[..]
        } else {
            &[]
        };
        Drives {
            judged: judged.iter().map(|drive| drive.name.clone()).collect(),
            all: source.into_iter().chain(target).collect(),
        }
    }

    /// Whether `drive` is of the slower class of the two ends, whose plan the
    /// copy uses. The other end's number only limits the copy.
    fn decides(&self, drive: &Drive) -> bool {
        self.all.iter().all(|other| other.class <= drive.class)
    }

    /// Whether the person asked to detect the number of `drive`, and this copy
    /// can: the other end must not be the slow one.
    fn detects(&self, drive: &Drive, known: &KnownDrives) -> bool {
        self.judged.contains(&drive.name)
            && (known.0.get(&drive.name)).is_some_and(|one| one.files == Number::Wanted)
    }

    /// The sum of [`Used::requests`] of both ends, because the faster end's
    /// number limits the copy too. No count falls, so the sum differs after
    /// each request.
    fn requests(&self, table: &Table) -> u64 {
        (self.all.iter())
            .filter_map(|drive| table.used.get(&drive.disk))
            .map(|used| used.requests)
            .sum()
    }

    /// The number that is kept for `drive`.
    fn kept(drive: &Drive, known: &KnownDrives, lane: Lane) -> Option<usize> {
        let one = known.0.get(&drive.name)?;
        let count = match lane {
            Lane::Workers => one.files.count(),
            Lane::Large => one.large_files,
        };
        count.map(Count::get)
    }

    /// `number`, or less when a drive of the copy takes fewer files: the
    /// number that is kept for it, or the usual one of a USB drive at the
    /// faster end, which no search raises. A kept number is the most its
    /// drive takes also where it is not the copy's number
    /// ([`Drives::holds`]), so a drive that is best with one file stays at
    /// one.
    fn limited(&self, known: &KnownDrives, lane: Lane, number: usize) -> usize {
        let limits = self.all.iter().filter_map(|drive| {
            let is_faster_stick =
                lane == Lane::Workers && drive.class == VolumeClass::Usb && !self.decides(drive);
            Self::kept(drive, known, lane).or(is_faster_stick.then(|| drive.usual.get()))
        });
        limits.fold(number, usize::min)
    }

    /// Whether the number kept for `drive` is this copy's number. A copy
    /// detected it where this drive alone could be the slow one
    /// ([`Drives::of`]), so it is the number only of such a copy: the 64
    /// files that a share takes from an SSD would all seek on a hard disk.
    /// Elsewhere it only limits ([`Drives::limited`]). The person's number
    /// always holds.
    fn holds(&self, drive: &Drive, known: &KnownDrives, lane: Lane) -> bool {
        let chosen = lane == Lane::Workers
            && (known.0.get(&drive.name)).is_some_and(|one| matches!(one.files, Number::Chosen(_)));
        chosen || self.judged.contains(&drive.name)
    }

    /// The number that is known for `lane`.
    fn known(&self, known: &KnownDrives, lane: Lane) -> Option<usize> {
        if self.all.iter().any(|drive| self.detects(drive, known)) {
            return None;
        }
        let slower =
            (self.all.iter()).filter(|drive| self.decides(drive) && self.holds(drive, known, lane));
        let number = slower
            .filter_map(|drive| Self::kept(drive, known, lane))
            .min()?;
        Some(self.limited(known, lane, number))
    }
}

/// Decides the numbers of one running copy.
pub(crate) struct Pace<'a> {
    kept: &'a Kept,
    drives: &'a Drives,
    searching: Mutex<Searching>,
}

struct Searching {
    /// The copy's plan as it is now ([`Pace::replan`]).
    plan: CopyPlan,
    /// [`Drives::requests`] when the search began.
    requests: u64,
    /// `None` when the plan's number is not to be questioned.
    workers: Option<Search>,
    large: Option<Search>,
    /// When a file of the workers last ended.
    worked: Option<Instant>,
    /// Whether a large file is copied beside the workers.
    beside_large: bool,
}

impl<'a> Pace<'a> {
    pub(crate) fn new(kept: &'a Kept, drives: &'a Drives, plan: CopyPlan) -> Pace<'a> {
        let searching = Searching::new(&kept.lock(), drives, plan);
        Pace {
            kept,
            drives,
            searching: Mutex::new(searching),
        }
    }

    /// Goes on with `plan` for the large files, which the copy has when it
    /// found out what its drives are. The other files keep their search.
    pub(crate) fn replan(&self, plan: CopyPlan) {
        let mut searching = self.searching.lock().expect("no worker panics");
        let large = Searching::new(&self.kept.lock(), self.drives, plan).large;
        searching.plan = plan;
        searching.large = large;
    }

    /// The number that `lane` starts with.
    pub(crate) fn first(&self, lane: Lane) -> usize {
        let mut searching = self.searching.lock().expect("no worker panics");
        let table = self.kept.lock();
        let plan = searching.plan;
        (self.drives.known(&table.known, lane))
            .or_else(|| searching.lane(lane).as_ref().map(Search::number))
            .unwrap_or_else(|| self.start(&plan, &table.known, lane))
    }

    /// Tells whether a large file is copied beside the workers. When that
    /// changes, their search starts again, because small files are slower
    /// beside a large one, and a number measured beside it would lose to one
    /// measured without it, whichever is faster.
    pub(crate) fn beside_large(&self, is_beside: bool) {
        let mut searching = self.searching.lock().expect("no worker panics");
        if std::mem::replace(&mut searching.beside_large, is_beside) != is_beside
            && matches!(searching.workers, Some(Search::On(_)))
        {
            let plan = searching.plan;
            searching.workers = Searching::new(&self.kept.lock(), self.drives, plan).workers;
        }
    }

    /// Counts a file of `bytes` that `lane` copied until `now`, and returns how
    /// many files the lane copies at once from here on.
    pub(crate) fn ended(&self, lane: Lane, bytes: u64, now: Instant) -> usize {
        self.number(lane, Some((bytes, now)))
    }

    /// [`Pace::ended`] for a file that `lane` did not copy, such as a locked
    /// one, whose time says nothing about the number.
    pub(crate) fn passed(&self, lane: Lane) -> usize {
        self.number(lane, None)
    }

    /// Takes up what the person asked for since the last file, counts the file
    /// `copied`, its bytes and when it ended, and returns the number of `lane`.
    fn number(&self, lane: Lane, copied: Option<(u64, Instant)>) -> usize {
        let mut searching = self.searching.lock().expect("no worker panics");
        let mut table = self.kept.lock();
        let plan = searching.plan;
        if searching.requests != self.drives.requests(&table) {
            *searching = Searching::new(&table, self.drives, plan);
        }
        if let Some(known) = self.drives.known(&table.known, lane) {
            return known;
        }
        let disturbed = copied.is_some_and(|(_, now)| searching.disturbs(lane, now));
        let Some(search) = searching.lane(lane) else {
            return self.start(&plan, &table.known, lane);
        };
        if disturbed {
            let start = self.start(&plan, &table.known, lane);
            // Only the large files are disturbed.
            *search = Search::new(start, start);
        }
        let found = match (&mut *search, copied) {
            (Search::On(trials), Some((bytes, now))) => trials.ended(bytes, now),
            _ => None,
        };
        if let Some(number) = found {
            *search = Search::Found(number);
            self.keep(&mut table.known, lane, number);
        }
        let number = search.number();
        if lane == Lane::Workers {
            let origin = match search {
                Search::On(_) => Origin::Detecting,
                Search::Found(_) => Origin::Detected,
            };
            for drive in &self.drives.all {
                if self.drives.decides(drive)
                    && let Some(used) = table.used.get_mut(&drive.disk)
                {
                    used.now = AtOnce {
                        number,
                        origin,
                        ..used.now
                    };
                }
            }
        }
        number
    }

    /// The number of `lane` while nothing better is found.
    fn start(&self, plan: &CopyPlan, known: &KnownDrives, lane: Lane) -> usize {
        self.drives.limited(known, lane, usual(plan, lane))
    }

    /// Keeps a number for the drive that decided it.
    fn keep(&self, known: &mut KnownDrives, lane: Lane, number: usize) {
        let Some(count) = u32::try_from(number).ok().and_then(|n| Count::new(n).ok()) else {
            return;
        };
        for name in &self.drives.judged {
            let one = known.0.entry(name.clone()).or_default();
            match lane {
                Lane::Workers => one.files = Number::Detected(count),
                Lane::Large => one.large_files = Some(count),
            }
        }
    }
}

/// How many files a search begins with on a drive whose own number is lower.
const START: usize = 16;

/// The most files that a search tries on a share. More take the processor's
/// time, so it is never where a search begins.
const MOST: usize = 64;

fn usual(plan: &CopyPlan, lane: Lane) -> usize {
    match lane {
        Lane::Workers => plan.workers,
        Lane::Large => plan.large_lane,
    }
}

impl Searching {
    fn new(table: &Table, drives: &Drives, plan: CopyPlan) -> Searching {
        let known = &table.known;
        let wanted = drives.all.iter().any(|drive| drives.detects(drive, known));
        let workers = usual(&plan, Lane::Workers);
        let first = if wanted { workers.max(START) } else { workers };
        let limited = |lane, number| drives.limited(known, lane, number);
        let start = limited(Lane::Workers, first);
        // Only the drive that decides the speed may get more files.
        let rises = plan.has_share && !drives.judged.is_empty();
        let most = if rises {
            limited(Lane::Workers, MOST)
        } else {
            start
        };
        let large = limited(Lane::Large, usual(&plan, Lane::Large));
        Searching {
            plan,
            requests: drives.requests(table),
            workers: (wanted || plan.searches).then(|| Search::new(start, most)),
            large: (plan.searches).then(|| Search::new(large, large)),
            worked: None,
            beside_large: false,
        }
    }

    fn lane(&mut self, lane: Lane) -> &mut Option<Search> {
        match lane {
            Lane::Workers => &mut self.workers,
            Lane::Large => &mut self.large,
        }
    }

    /// Whether small files whose number changes disturb the measurement of
    /// `lane`, which had a file until `now`.
    fn disturbs(&mut self, lane: Lane, now: Instant) -> bool {
        if lane == Lane::Workers {
            self.worked = Some(now);
            return false;
        }
        matches!(self.workers, Some(Search::On(_)))
            && (self.worked).is_some_and(|at| now.duration_since(at) < TRIAL)
    }
}

enum Search {
    On(Trials),
    Found(usize),
}

impl Search {
    fn new(start: usize, most: usize) -> Search {
        Search::On(Trials {
            start,
            most,
            number: start,
            phase: Phase::First,
            trial: Trial::after(start),
            began: None,
        })
    }

    fn number(&self) -> usize {
        match self {
            Search::On(trials) => trials.number,
            Search::Found(number) => *number,
        }
    }
}

/// Files and bytes a second. A copy that goes from small files to larger ones
/// raises one of the two and lowers the other, so a number is faster only when
/// both say so.
#[derive(Debug, Clone, Copy)]
struct Rate {
    files: f64,
    bytes: f64,
}

impl Rate {
    fn beats(self, other: Rate, by: f64) -> bool {
        self.files >= other.files * by && self.bytes >= other.bytes * by
    }
}

struct Trials {
    start: usize,
    /// At least `start`.
    most: usize,
    /// The number measured now.
    number: usize,
    phase: Phase,
    trial: Trial,
    /// When the first file ended.
    began: Option<Instant>,
}

/// What a search measures now, with the fastest number so far where another
/// one than the first can be it.
#[derive(Clone, Copy)]
enum Phase {
    /// The number it starts with.
    First,
    /// Numbers above the first.
    Up(Measured),
    /// The first number again, until the copy may try fewer files.
    Wait,
    /// Numbers below the first.
    Down(Measured),
    /// The first number once more. The best must beat it again, because the
    /// first seconds of a copy can be slower than the rest or, from the cache,
    /// faster.
    Check(Measured),
}

#[derive(Clone, Copy)]
struct Measured {
    number: usize,
    rate: Rate,
}

impl Measured {
    fn beats(self, other: Measured) -> bool {
        self.rate.beats(other.rate, FASTER)
    }
}

impl Trials {
    /// Counts a file, and returns the fastest number once it is found.
    fn ended(&mut self, bytes: u64, now: Instant) -> Option<usize> {
        let began = *self.began.get_or_insert(now);
        let measured = Measured {
            number: self.number,
            rate: self.trial.ended(self.number, bytes, now)?,
        };
        match self.phase {
            Phase::First if self.start < self.most => self.up(measured),
            Phase::First | Phase::Wait => self.fewer(measured, now.duration_since(began)),
            Phase::Up(best) => {
                if measured.beats(best) {
                    if measured.number < self.most {
                        self.up(measured)
                    } else {
                        self.check(measured)
                    }
                } else if best.number > self.start {
                    self.check(best)
                } else {
                    // Even when more is much slower, fewer can be faster.
                    self.fewer(best, now.duration_since(began))
                }
            }
            // The drive gains from more files, and the numbers left are smaller.
            Phase::Down(best) if best.beats(measured) => self.check(best),
            Phase::Down(best) => {
                let wins = measured.beats(best);
                let best = if wins { measured } else { best };
                self.down(best, measured.number / 2)
            }
            Phase::Check(best) => Some(if best.beats(measured) {
                best.number
            } else {
                self.start
            }),
        }
    }

    /// Goes on above `best`, the number measured last.
    fn up(&mut self, best: Measured) -> Option<usize> {
        self.measure(Phase::Up(best), (best.number * 2).min(self.most))
    }

    /// Goes on below the first number, which is the `best`, once the copy `ran`
    /// long enough. A drive that is too fast to be one that seeks keeps the
    /// first number, and the search ends.
    fn fewer(&mut self, best: Measured, ran: Duration) -> Option<usize> {
        if self.start > 1 && ran < FEWER_AFTER {
            return self.measure(Phase::Wait, self.start);
        }
        if best.rate.files >= SEEKS_BELOW {
            return self.check(best);
        }
        self.down(best, self.start / 2)
    }

    /// Goes on with `number`, or ends the search below one file.
    fn down(&mut self, best: Measured, number: usize) -> Option<usize> {
        if number == 0 {
            return self.check(best);
        }
        self.measure(Phase::Down(best), number)
    }

    /// Ends the search with the first number, or checks `best` against it.
    fn check(&mut self, best: Measured) -> Option<usize> {
        if best.number == self.start {
            return Some(self.start);
        }
        self.measure(Phase::Check(best), self.start)
    }

    /// Measures `number` next, so nothing is found yet.
    fn measure(&mut self, phase: Phase, number: usize) -> Option<usize> {
        self.trial = Trial::after(self.number);
        self.phase = phase;
        self.number = number;
        None
    }
}

/// One number's measurement.
#[derive(Default)]
struct Trial {
    /// The files that still run from the number before, which do not count.
    before: usize,
    began: Option<Instant>,
    last: Option<Instant>,
    files: usize,
    bytes: u64,
}

impl Trial {
    fn after(before: usize) -> Trial {
        Trial {
            before,
            ..Trial::default()
        }
    }

    fn ended(&mut self, number: usize, bytes: u64, now: Instant) -> Option<Rate> {
        let gap = (self.last.replace(now)).is_some_and(|last| now.duration_since(last) > GAP);
        if gap || self.before > 0 {
            *self = Trial {
                before: if gap { 0 } else { self.before - 1 },
                began: Some(now),
                last: Some(now),
                ..Trial::default()
            };
            return None;
        }
        self.files += 1;
        self.bytes += bytes;
        let took = now.duration_since(self.began?);
        if took < TRIAL || self.files < FILES.max(4 * number) {
            return None;
        }
        Some(Rate {
            files: self.files as f64 / took.as_secs_f64(),
            bytes: self.bytes as f64 / took.as_secs_f64(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_plan::Layout;
    use crate::settings::SpeedSettings;

    const MIB: u64 = 1024 * 1024;

    fn end(class: VolumeClass, disk: Disk) -> Vec<Drive> {
        vec![Drive {
            name: format!("{disk:?}"),
            disk,
            class,
            usual: SpeedSettings::automatic().workers.of(class),
        }]
    }

    fn server() -> Disk {
        Disk::Server(vec![1])
    }

    fn from_ssd_to_share() -> Drives {
        Drives::of(
            end(VolumeClass::Ssd, Disk::Number(0)),
            end(VolumeClass::Share, server()),
        )
    }

    fn plan_for(class: VolumeClass) -> CopyPlan {
        CopyPlan::new(class, &SpeedSettings::automatic(), Layout::TwoDisks)
    }

    fn plan() -> CopyPlan {
        plan_for(VolumeClass::Share)
    }

    /// Copies 5,000 files of `bytes` on `lane` with a drive that finishes
    /// `rate(number)` files a second, and returns the number at the end.
    fn copied(pace: &Pace<'_>, lane: Lane, bytes: u64, rate: impl Fn(usize) -> f64) -> usize {
        let mut now = Instant::now();
        let mut number = pace.first(lane);
        for _ in 0..5_000 {
            now += Duration::from_secs_f64(1.0 / rate(number));
            number = pace.ended(lane, bytes, now);
        }
        number
    }

    fn one_is_best(number: usize) -> f64 {
        if number == 1 { 100.0 } else { 60.0 }
    }

    /// A hard disk is as slow with 2 files as with 16, and fast only with one,
    /// so a search that ends at the first half without a gain keeps 16. A
    /// drive behind a slow line gains from every file more, and one on which
    /// the number does not matter keeps the first.
    #[test]
    fn the_fastest_number_is_found_also_behind_equal_ones() {
        let (kept, drives) = (Kept::default(), Drives::default());
        let found = |rate: fn(usize) -> f64| {
            copied(&Pace::new(&kept, &drives, plan()), Lane::Workers, MIB, rate)
        };
        assert_eq!(found(one_is_best), 1);
        assert_eq!(found(|number| 50.0 * number.min(4) as f64), 16);
        assert_eq!(found(|number| 400.0 / number.max(4) as f64), 4);
        assert_eq!(found(|_| 100.0), 16);
    }

    /// A server behind a slow line gains from more files than the first number.
    /// One that serves only one file well must still be found when the higher
    /// number is so slow that it would end a search that goes down.
    #[test]
    fn a_share_is_also_tried_with_more_files() {
        let drives = from_ssd_to_share();
        let found = |rate: fn(usize) -> f64| {
            let kept = Kept::default();
            copied(&Pace::new(&kept, &drives, plan()), Lane::Workers, MIB, rate)
        };
        assert_eq!(found(|number| 20.0 * number as f64), 64);
        assert_eq!(found(|number| 400.0 / number as f64), 1);
        assert_eq!(found(|number| 20.0 * number.min(32) as f64), 32);
    }

    /// A copy of a few seconds never slows itself down to try fewer files, also
    /// not on a drive that is faster with them.
    #[test]
    fn a_short_copy_keeps_the_first_number() {
        let (kept, drives) = (Kept::default(), Drives::default());
        let pace = Pace::new(&kept, &drives, plan());
        let mut now = Instant::now();
        for _ in 0..900 {
            now += Duration::from_millis(10);
            assert_eq!(pace.ended(Lane::Workers, MIB, now), 16);
        }
    }

    /// A drive that ends 800 files a second does not seek, so a copy of 25
    /// seconds never tries fewer files there.
    #[test]
    fn a_drive_too_fast_to_seek_is_not_tried_with_fewer_files() {
        let (kept, drives) = (Kept::default(), Drives::default());
        let pace = Pace::new(&kept, &drives, plan());
        let mut now = Instant::now();
        for _ in 0..20_000 {
            now += Duration::from_micros(1_250);
            assert_eq!(pace.ended(Lane::Workers, 2_048, now), 16);
        }
    }

    /// The next copy, also after a restart, starts with the drive's number. The
    /// person's choice counts at once in the copy that runs, and asking to
    /// detect measures anew there.
    #[test]
    fn a_number_stays_with_its_drive_until_the_person_changes_it() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        kept.meet(&drives);
        let shown = |number, origin| {
            Some(AtOnce {
                number,
                default: None,
                origin,
            })
        };
        assert_eq!(kept.of(&server()), shown(16, Origin::Detecting));
        let pace = Pace::new(&kept, &drives, plan());
        assert_eq!(copied(&pace, Lane::Workers, MIB, one_is_best), 1);
        assert_eq!(kept.of(&server()), shown(1, Origin::Detected));

        let json = serde_json::to_string(&kept.known()).expect("serializes");
        let read = Kept::default();
        read.set(serde_json::from_str(&json).expect("reads back"));
        let next = Pace::new(&read, &drives, plan());
        assert_eq!(next.first(Lane::Workers), 1);

        kept.choose(&server(), Count::new(8).expect("in range"));
        assert_eq!(pace.ended(Lane::Workers, MIB, Instant::now()), 8);
        assert_eq!(kept.of(&server()), shown(8, Origin::Set));
        kept.detect(&server());
        assert_eq!(pace.ended(Lane::Workers, MIB, Instant::now()), 16);
        assert_eq!(kept.of(&server()), shown(16, Origin::Detecting));
        assert_eq!(copied(&pace, Lane::Workers, MIB, |_| 100.0), 16);
        assert_eq!(kept.of(&server()), shown(16, Origin::Detected));
    }

    /// Windows calls a USB drive by its kind, which copies 2 files at once and
    /// is never measured. When the person asks, the search must begin above
    /// that number, or it finds nothing faster than 2. Its default leaves
    /// nothing in `ui.json`, so the drive follows the speed settings again.
    #[test]
    fn a_drive_of_a_known_kind_is_measured_on_request_and_goes_back_to_its_default() {
        let stick = Disk::Number(1);
        let drives = Drives::of(
            end(VolumeClass::Ssd, Disk::Number(0)),
            end(VolumeClass::Usb, stick.clone()),
        );
        let kept = Kept::default();
        kept.meet(&drives);
        let pace = Pace::new(&kept, &drives, plan_for(VolumeClass::Usb));
        let more_is_better = |number: usize| 20.0 * number as f64;
        assert_eq!(copied(&pace, Lane::Workers, MIB, more_is_better), 2);
        kept.detect(&stick);
        assert_eq!(copied(&pace, Lane::Workers, MIB, more_is_better), 16);
        let shown = |number, origin| {
            Some(AtOnce {
                number,
                default: Some(2),
                origin,
            })
        };
        assert_eq!(kept.of(&stick), shown(16, Origin::Detected));
        kept.choose(&stick, Count::new(2).expect("in range"));
        assert_eq!(kept.of(&stick), shown(2, Origin::Set));
        assert!(kept.known().is_empty());
    }

    /// 8 files at once on an SSD must not become 8 on the USB drive it copies
    /// to, and the USB drive's speed must not become the SSD's number.
    #[test]
    fn the_faster_drive_only_limits_the_copy() {
        let ssd = Disk::Number(0);
        let drives = Drives::of(
            end(VolumeClass::Ssd, ssd.clone()),
            end(VolumeClass::Usb, Disk::Number(1)),
        );
        let kept = Kept::default();
        kept.meet(&drives);
        let pace = Pace::new(&kept, &drives, plan_for(VolumeClass::Usb));
        let ends_with = |files| {
            kept.choose(&ssd, Count::new(files).expect("in range"));
            copied(&pace, Lane::Workers, MIB, one_is_best)
        };
        assert_eq!(ends_with(8), 2);
        assert_eq!(ends_with(1), 1);
        kept.detect(&ssd);
        assert_eq!(copied(&pace, Lane::Workers, MIB, one_is_best), 2);
        assert_eq!(kept.of(&ssd).map(|it| it.origin), Some(Origin::Detecting));
    }

    /// A number out of its range in a hand-edited `ui.json` would let no file
    /// be copied, and must not cost the other drives theirs.
    #[test]
    fn a_damaged_number_is_left_out() {
        let json = r#"{ "a": { "files": 0 }, "b": { "files": 4 } }"#;
        let read: KnownDrives = serde_json::from_str(json).expect("reads");
        let good = Known {
            files: Number::Chosen(Count::new(4).expect("in range")),
            ..Known::default()
        };
        assert_eq!(read.0, BTreeMap::from([("b".to_owned(), good)]));
    }

    /// An entry that cannot be read is left out without a word, so `ui.json`
    /// with other keys would lose the numbers that the person chose.
    #[test]
    fn the_saved_form_of_a_drive_stays() {
        let saved = serde_json::json!({
            "chosen": { "files": 8 },
            "detected": { "files": 8, "large_files": 1, "detected": true },
            "wanted": { "wanted": true },
        });
        let read: KnownDrives = serde_json::from_value(saved.clone()).expect("reads");
        assert_eq!(serde_json::to_value(&read).expect("serializes"), saved);
    }

    /// The person presses Detect, and another copy to the drive is prepared
    /// before the running one ends its next file.
    #[test]
    fn a_request_is_not_lost_when_another_copy_is_prepared() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        kept.meet(&drives);
        let pace = Pace::new(&kept, &drives, plan());
        assert_eq!(copied(&pace, Lane::Workers, MIB, one_is_best), 1);
        kept.detect(&server());
        kept.meet(&drives);
        assert_eq!(pace.ended(Lane::Workers, MIB, Instant::now()), 16);
    }

    /// A folder whose files are all locked or denied ends none that counts. The
    /// person's number must reach the copy all the same.
    #[test]
    fn a_request_reaches_a_copy_whose_files_all_fail() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        kept.meet(&drives);
        let pace = Pace::new(&kept, &drives, plan());
        kept.choose(&server(), Count::new(8).expect("in range"));
        assert_eq!(pace.passed(Lane::Workers), 8);
        kept.detect(&server());
        assert_eq!(pace.passed(Lane::Workers), 16);
        assert_eq!(copied(&pace, Lane::Workers, MIB, one_is_best), 1);
    }

    /// A search that starts again with each choice for any drive measures its
    /// numbers once more, and copies longer with the slow ones.
    #[test]
    fn a_choice_for_another_drive_leaves_the_search_alone() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        let stick = Disk::Number(1);
        kept.meet(&drives);
        kept.meet(&Drives::of(
            end(VolumeClass::Ssd, Disk::Number(0)),
            end(VolumeClass::Usb, stick.clone()),
        ));
        let pace = Pace::new(&kept, &drives, plan());
        let mut now = Instant::now();
        let mut next = || {
            now += Duration::from_millis(10);
            pace.ended(Lane::Workers, MIB, now)
        };
        assert!((0..200).any(|_| next() == 32));
        kept.choose(&stick, Count::new(1).expect("in range"));
        assert_eq!(next(), 32);
        kept.detect(&server());
        assert_eq!(next(), 16);
    }

    /// A share takes 64 files at once from an SSD. A copy from a hard disk
    /// that started with that number would seek for each of them, and no
    /// search corrects a number that is known. A share that is best with one
    /// file must not start at 16 from a hard disk either.
    #[test]
    fn a_detected_number_only_limits_a_copy_from_a_slow_drive() {
        let from_disk = Drives::of(
            end(VolumeClass::HardDisk, Disk::Number(1)),
            end(VolumeClass::Share, server()),
        );
        let name = from_disk.all[1].name.clone();
        let kept = |files| {
            let one = Known {
                files,
                ..Known::default()
            };
            KnownDrives(BTreeMap::from([(name.clone(), one)]))
        };
        let count = |number| Count::new(number).expect("in range");
        let detected = kept(Number::Detected(count(64)));
        let from_ssd = from_ssd_to_share();
        assert_eq!(from_ssd.known(&detected, Lane::Workers), Some(64));
        assert_eq!(from_disk.known(&detected, Lane::Workers), None);
        assert_eq!(from_disk.limited(&detected, Lane::Workers, 16), 16);
        let one = kept(Number::Detected(count(1)));
        assert_eq!(from_disk.limited(&one, Lane::Workers, 16), 1);
        let chosen = kept(Number::Chosen(count(8)));
        assert_eq!(from_disk.known(&chosen, Lane::Workers), Some(8));
    }

    /// Between two drives that can both be the slow one, a kept number would
    /// slow a fast share for good because of the USB drive it was copied to.
    /// The share still shows as detected, or its Detect command would stay
    /// off.
    #[test]
    fn a_copy_between_two_slow_drives_keeps_no_number() {
        let kept = Kept::default();
        let drives = Drives::of(
            end(VolumeClass::Share, server()),
            end(VolumeClass::Usb, Disk::Number(1)),
        );
        kept.meet(&drives);
        let pace = Pace::new(&kept, &drives, plan());
        assert_eq!(copied(&pace, Lane::Workers, MIB, one_is_best), 1);
        assert!(kept.known().is_empty());
        let origin = kept.of(&server()).map(|shown| shown.origin);
        assert_eq!(origin, Some(Origin::Detected));
    }

    /// Small files are slower beside a large one. A large file beside them while
    /// 16 is measured, and another one while it is checked, made 32 look
    /// faster, and the drive kept that number.
    #[test]
    fn a_large_file_beside_the_small_ones_does_not_decide_their_number() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        let pace = Pace::new(&kept, &drives, plan());
        let mut now = Instant::now();
        for file in 0..10_000 {
            let is_beside = matches!(file, 0..150 | 1_200..1_400);
            now += Duration::from_millis(if is_beside { 10 } else { 2 });
            pace.beside_large(is_beside);
            pace.ended(Lane::Workers, MIB, now);
        }
        let known = kept.known();
        let number = known.0.values().next().and_then(|one| one.files.count());
        assert_eq!(number.map(Count::get), Some(16));
    }

    /// Without the wait, the large files would be measured while the small
    /// ones go from 16 at once to one, and a drive that only got rid of the
    /// small files would look faster with one large file.
    #[test]
    fn large_files_wait_until_the_small_ones_have_their_number() {
        let (kept, drives) = (Kept::default(), from_ssd_to_share());
        let pace = Pace::new(&kept, &drives, plan());
        let mut now = Instant::now();
        for _ in 0..200 {
            now += Duration::from_millis(40);
            pace.ended(Lane::Workers, 1, now);
            assert_eq!(pace.ended(Lane::Large, 8 * MIB, now), 2);
        }
        let pace = Pace::new(&kept, &drives, plan());
        assert_eq!(copied(&pace, Lane::Workers, 1, |_| 100.0), 16);
        assert_eq!(copied(&pace, Lane::Large, 8 * MIB, one_is_best), 1);
    }
}
