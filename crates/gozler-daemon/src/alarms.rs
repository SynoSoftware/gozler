//! The wear alarm's checks that no volume holds ([`gozler_core::alarm`]):
//! what each program wrote in the last hour and the last day, from the
//! processes' write counters, what each disk wrote in the last day and the
//! last week, from the lifetime total it reports, and how much memory
//! `ntfs.sys` holds under [`NTFS_TAG`]. Three samplers, one for each, sample
//! every 5 minutes on the blocking pool, and each waits for its last sample.
//! The programs' and the disks' run while a window watches a limit that
//! reads them ([`crate::wear::watched`]). The disks' day limit reads both,
//! because its warning names the programs that wrote the most, but the
//! programs only while some disk reports its total: no other disk can cross
//! it.
//! The driver's runs always: it is one cheap call, and the status reply
//! shows its figure to a window that never asked for the warning. So a disk
//! query that hangs stops only the disks' samples, and holds one thread,
//! which a `DiskHealth` request that comes meanwhile waits on too
//! ([`crate::disks::read_shared`]).
//!
//! The disks' daily samples are kept in the registry beside the Include
//! settings, where only administrators and the system can write, so no
//! user can plant a file for the service to write through.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use gozler_core::alarm::{
    DAY_TICKS, DiskWrites, Levels, NTFS_TAG, Process, Programs, Recent, SAMPLE_MINUTES, Warning,
    Warnings, Watched, disk_key, times_usual, week_allowance,
};
use gozler_core::include::SETTINGS_KEY;
use gozler_core::pool;
use gozler_core::proto::{Alarm, Alarmed, WearLimits, Writer, Writers};
use gozler_winfs::ProcessWrites;

use crate::disks::DiskRead;
use crate::wear::NUMBERS;

/// How often the counters are read: one step of the table of writes.
const EVERY: Duration = Duration::from_secs(SAMPLE_MINUTES * 60);

/// The value of [`SETTINGS_KEY`] that holds the disks' daily samples as
/// JSON ([`DiskWrites`]).
const SAMPLES_VALUE: &str = "DiskWrites";

/// The most programs a day's warning names.
const MOST_WRITERS: usize = 5;

static PROGRAM_IDS: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// What the samples found, shared by the task that takes them and the held
/// wear requests that report them.
struct State {
    /// `None` while no window watches a limit that reads them, so a new
    /// watch starts from a base instead of from counters read long ago.
    programs: Option<Programs>,
    /// Programs that crossed the limit, by full path.
    program_warnings: Warnings<String>,
    /// Read from the registry at the first use.
    writes: Option<DiskWrites>,
    /// Disks that crossed the day limit, by [`disk_key`]. Their readings are
    /// in times the disk's usual day ([`times_usual`]).
    day_warnings: Warnings<String>,
    /// Disks that crossed the week limit, by [`disk_key`].
    week_warnings: Warnings<String>,
    /// Each disk that reported its total, by [`disk_key`].
    disks: HashMap<String, WatchedDisk>,
    /// The levels of the driver's memory crossed; its one subject is the
    /// driver.
    ntfs_warnings: Warnings<()>,
}

/// What a reply says of a disk that crossed a limit.
struct WatchedDisk {
    model: Option<String>,
    mounts: Vec<String>,
    /// When the week that crossed the limit started, a FILETIME.
    since: i64,
    /// The day that crossed the limit; `None` before one does.
    day: Option<Day>,
}

/// A disk's day as it was when it crossed the limit, so a reply sent later
/// still names the bytes and the programs of the crossing.
#[derive(Clone)]
struct Day {
    written: u64,
    usual: u64,
    /// By full path.
    writers: Writers,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    let mut program_warnings = Warnings::allocate();
    program_warnings.number_from(&NUMBERS);
    let mut day_warnings = Warnings::allocate();
    day_warnings.number_from(&NUMBERS);
    let mut week_warnings = Warnings::allocate();
    week_warnings.number_from(&NUMBERS);
    let mut ntfs_warnings = Warnings::allocate();
    ntfs_warnings.number_from(&NUMBERS);
    Mutex::new(State {
        programs: None,
        program_warnings,
        writes: None,
        day_warnings,
        week_warnings,
        disks: HashMap::new(),
        ntfs_warnings,
    })
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes of [`NTFS_TAG`] memory at the last sample, which the status
/// reply sends; `None` before the first sample and after a read that
/// failed. It stands apart from [`STATE`], so a status request never waits
/// on a check.
static NTFS_MEMORY: Mutex<Option<u64>> = Mutex::new(None);

/// The bytes `ntfs.sys` held under [`NTFS_TAG`] at the last sample.
pub(crate) fn ntfs_memory() -> Option<u64> {
    *NTFS_MEMORY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Samples the program and the disk counters and the driver's memory every
/// 5 minutes, for as long as the pipe server's runtime runs.
pub(crate) async fn sample_every_step() {
    tokio::join!(
        every_step(sample_programs),
        every_step(sample_disks),
        every_step(sample_ntfs)
    );
}

/// Runs `sample` with the watched limits every 5 minutes. The next sample
/// waits for the last one.
async fn every_step(sample: fn(&Watched)) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let watched = crate::wear::watched();
        if tokio::task::spawn_blocking(move || sample(&watched))
            .await
            .is_err()
        {
            tracing::error!("the wear alarm's sample panicked");
        }
    }
}

/// Reads the processes' write counters while a window watches the program
/// limit, or the disks' day with a disk that can cross it.
fn sample_programs(watched: &Watched) {
    {
        let mut state = state();
        let explains_disks = !watched.disk_day.is_off() && !state.disks.is_empty();
        if watched.program_written.is_off() && !explains_disks {
            state.programs = None;
            return;
        }
    }
    read_programs(&watched.program_written);
}

/// Reads the processes' write counters now, and wakes the held wear requests
/// when a program crossed one of `limits`.
fn read_programs(limits: &Levels) {
    /// Held from the listing until its counters are added. Both samplers
    /// list the programs, and an older listing added after a newer one would
    /// make the next sample count the bytes between them again.
    static LISTING: Mutex<()> = Mutex::new(());
    let _listing = LISTING.lock().unwrap_or_else(PoisonError::into_inner);
    let now = gozler_winfs::system_time();
    match gozler_winfs::process_writes() {
        Ok(processes) => {
            if state().check_programs(now, &processes, limits) {
                crate::wear::wake();
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not list the processes"),
    }
}

/// Reads the disks' lifetime totals while a window watches a disk limit,
/// and wakes the held wear requests when a disk crossed one.
fn sample_disks(watched: &Watched) {
    state().forget_old(gozler_winfs::system_time(), watched);
    if watched.disk_day.is_off() && watched.disk_week.is_off() {
        return;
    }
    // Read before the state is locked: a disk query can wait.
    let read = crate::disks::read_shared();
    let now = gozler_winfs::system_time();
    let disks = match &*read {
        Ok(disks) => disks,
        Err(e) => {
            tracing::warn!(error = %e, "could not list the disks");
            return;
        }
    };
    let recent = state().take_totals(now, disks, watched);
    // The bytes that take a disk over its limit are often the last ones, so
    // the programs are read again after the disk and before the crossing
    // keeps them. The program sampler has its own pace and can be behind.
    if state().needs_programs(&recent, watched) {
        read_programs(&watched.program_written);
    }
    if state().check_disks(now, &recent, watched) {
        crate::wear::wake();
    }
}

/// The bytes that the disk with the serial number `serial` writes on its
/// usual day; `None` until enough days are known. It can read the registry.
pub(crate) fn usual_day(serial: &str) -> Option<u64> {
    state().writes().usual_day(&disk_key(serial))
}

/// Reads the memory `ntfs.sys` holds, keeps it for the status reply, and
/// wakes the held wear requests when it reached a level. A read that fails
/// keeps no figure and leaves the warning as it was, so one failure does
/// not make a standing warning warn again.
fn sample_ntfs(_: &Watched) {
    let now = gozler_winfs::system_time();
    let read = gozler_winfs::pool_tags()
        .map_err(|e| e.to_string())
        .and_then(|table| pool::nonpaged_bytes(&table, NTFS_TAG).map_err(|e| e.to_string()));
    let bytes = match read {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            tracing::warn!(error = %e, "could not read the pool tags");
            None
        }
    };
    *NTFS_MEMORY.lock().unwrap_or_else(PoisonError::into_inner) = bytes;
    if let Some(bytes) = bytes
        && state().check_ntfs(now, bytes)
    {
        crate::wear::wake();
    }
}

impl State {
    /// Answers whether the driver's memory reached a level.
    fn check_ntfs(&mut self, now: i64, bytes: u64) -> bool {
        let levels = Levels::ntfs_memory();
        self.ntfs_warnings.rearm(|_| Some((bytes, &levels)));
        levels
            .reading(bytes, false, now)
            .is_some_and(|reading| self.ntfs_warnings.check((), reading))
    }

    /// Answers whether a program crossed a limit.
    fn check_programs(&mut self, now: i64, processes: &[ProcessWrites], limits: &Levels) -> bool {
        let programs = self.programs.get_or_insert_with(Programs::default);
        programs.sample(
            now,
            processes.iter().map(|p| Process {
                id: p.id,
                created: p.created,
                image: &p.image,
                written: p.written,
            }),
        );
        self.program_warnings
            .rearm(|program| Some((programs.written(program), limits)));
        let mut crossed = false;
        for (program, written) in programs.hour() {
            if let Some(reading) = limits.reading(written, false, now) {
                crossed |= self.program_warnings.check(program.to_owned(), reading);
            }
        }
        crossed
    }

    /// The disks' samples, read from the registry at the first use, with
    /// the days over their limit that an earlier run of the service warned
    /// of.
    fn writes(&mut self) -> &mut DiskWrites {
        self.writes.get_or_insert_with(|| {
            let writes = read_writes();
            for (key, crossing) in writes.crossings() {
                self.day_warnings.restore(key.to_owned(), crossing);
            }
            writes
        })
    }

    /// Lets a disk warn again of its day 24 hours after it did, whatever it
    /// wrote between: this is the one rule for how often a day warns, and
    /// the window shows each crossing it gets. A disk's week may warn again
    /// as soon as no window watches that limit, because no sample follows
    /// it.
    fn forget_old(&mut self, now: i64, watched: &Watched) {
        self.day_warnings.expire(now, DAY_TICKS);
        if watched.disk_week.is_off() {
            self.week_warnings.rearm(|_| Some((0, &watched.disk_week)));
        }
    }

    /// Adds the disks' totals to their samples, and lets the disks now under
    /// their week limit warn again. Answers what each disk that reports its
    /// total wrote lately, by [`disk_key`].
    fn take_totals(
        &mut self,
        now: i64,
        disks: &[DiskRead],
        watched: &Watched,
    ) -> HashMap<String, Recent> {
        let mut changed = false;
        let mut read = HashMap::new();
        // A disk with no serial number could not be told from another put
        // in its place, and one that does not report its total has no day
        // or week.
        for disk in disks {
            let (Some(serial), Some(written)) = (&disk.serial, disk.disk.written) else {
                continue;
            };
            let key = disk_key(serial);
            let (recent, saved) = self.writes().add(&key, now, written);
            changed |= saved;
            let name = self.disks.entry(key.clone()).or_insert(WatchedDisk {
                model: None,
                mounts: Vec::new(),
                since: recent.week.since,
                day: None,
            });
            name.model.clone_from(&disk.disk.model);
            name.mounts.clone_from(&disk.disk.mounts);
            read.insert(key, recent);
        }
        if changed {
            save_writes(self.writes());
        }
        // A disk this sample could not read keeps its warning, so a read
        // that fails once does not make it warn again. A day's warning ends
        // with time alone ([`Self::forget_old`]).
        self.week_warnings
            .rearm(|key| Some((read.get(key)?.week.written, &watched.disk_week)));
        read
    }

    /// Whether the programs must be read before [`Self::check_disks`]: a
    /// disk is about to cross its day limit, or the table of programs has
    /// not started and a disk can cross it later.
    fn needs_programs(&self, recent: &HashMap<String, Recent>, watched: &Watched) -> bool {
        if watched.disk_day.is_off() || recent.is_empty() {
            return false;
        }
        self.programs.is_none()
            || recent.iter().any(|(key, recent)| {
                (watched.disk_day.reached(times(recent)))
                    .is_some_and(|limit| self.day_warnings.is_new(key, limit))
            })
    }

    /// Answers whether a disk crossed a limit.
    fn check_disks(
        &mut self,
        now: i64,
        recent: &HashMap<String, Recent>,
        watched: &Watched,
    ) -> bool {
        let mut crossed = false;
        let mut changed = false;
        for (key, recent) in recent {
            let disk = (self.disks.get_mut(key)).expect("each disk read has an entry");
            if let Some(reading) = watched.disk_day.reading(times(recent), false, now)
                && self.day_warnings.check(key.clone(), reading)
            {
                crossed = true;
                disk.day = recent.usual.map(|usual| Day {
                    written: recent.day.written,
                    usual,
                    writers: writers(self.programs.as_ref(), now),
                });
            }
            let week = recent.week;
            if let Some(reading) = watched.disk_week.reading(week.written, false, now)
                && self.week_warnings.check(key.clone(), reading)
            {
                crossed = true;
                disk.since = week.since;
            }
            let standing = self.day_warnings.standing(key);
            changed |= self.writes().set_crossing(key, standing);
        }
        if changed {
            save_writes(self.writes());
        }
        crossed
    }
}

/// How many times its usual day a disk wrote; 0 while its usual day is not
/// known, which is under every limit.
fn times(recent: &Recent) -> u64 {
    (recent.usual).map_or(0, |usual| times_usual(recent.day.written, usual))
}

fn save_writes(writes: &DiskWrites) {
    let json = writes.to_json();
    if let Err(e) = gozler_winfs::set_machine_strings(SETTINGS_KEY, SAMPLES_VALUE, &[json]) {
        tracing::warn!(error = %e, "could not save the disks' daily samples");
    }
}

/// The programs that wrote the most in the day that ends `now`; none before
/// `programs` has a sample to count from.
fn writers(programs: Option<&Programs>, now: i64) -> Writers {
    let since = programs.and_then(Programs::since).unwrap_or(now);
    let top = programs.map_or_else(Vec::new, |programs| programs.top_of_day(MOST_WRITERS));
    let programs = (top.into_iter())
        .map(|(path, written)| Writer {
            path: path.to_owned(),
            subject: None,
            written,
        })
        .collect();
    Writers { since, programs }
}

/// The disks' saved daily samples; none when they are missing or cannot be
/// read, which only shortens each disk's history, so it counts low.
fn read_writes() -> DiskWrites {
    let saved = match gozler_winfs::machine_strings(SETTINGS_KEY, SAMPLES_VALUE) {
        Ok(saved) => saved,
        Err(e) => {
            tracing::warn!(error = %e, "could not read the disks' daily samples");
            None
        }
    };
    let Some(json) = saved.as_ref().and_then(|lines| lines.first()) else {
        return DiskWrites::default();
    };
    DiskWrites::from_json(json).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "the disks' daily samples do not parse");
        DiskWrites::default()
    })
}

/// The programs, disks and the driver that crossed a limit and that
/// `wanted` keeps by their number, as a reply to a request with `limits`
/// sends them, and how many crossings the lists dropped. A disk's day and
/// week and the driver's memory are states, not events, so `current` also
/// keeps a crossing of theirs that is still over and that a window starting
/// now has not seen: a window started after the crossing still hears of it.
/// A client that does not see every file gets a program's file name and an
/// opaque identifier, because the service sees every user's programs.
pub(crate) fn reported(
    limits: &WearLimits,
    wanted: impl Fn(u64) -> bool,
    current: impl Fn(u64) -> bool,
    sees_everything: bool,
) -> (Vec<Alarm>, u64) {
    let state = state();
    let mut alarms = Vec::new();
    let named = |program: &str| {
        if sees_everything {
            return (program.to_owned(), None);
        }
        let name = Path::new(program).file_name();
        let name = name.map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        (name, Some(PROGRAM_IDS.hash_one(program)))
    };
    if let Some(limit) = limits.program_written {
        let reaches = |w: &&Warning<String>| wanted(w.number) && w.reading.value >= limit;
        for warning in state.program_warnings.iter().filter(reaches) {
            let (path, subject) = named(&warning.subject);
            alarms.push(warning.alarm(Alarmed::ProgramWritten { path, subject }));
        }
    }
    // The value is the crossing's own; `reading.limit` follows a disk's
    // week down, so it says which limit the disk is still over.
    let reaches = |w: &Warning<String>, limit: u64| {
        (wanted(w.number) && w.reading.value >= limit)
            || (current(w.number) && w.is_over() && w.reading.limit >= limit)
    };
    if let Some(factor) = limits.disk_day.map(u64::from) {
        for warning in (state.day_warnings.iter()).filter(|w| reaches(w, factor)) {
            let Some(name) = state.disks.get(&warning.subject) else {
                continue;
            };
            // One that an earlier run of the service warned of has no day.
            let Some(mut day) = name.day.clone() else {
                continue;
            };
            for writer in &mut day.writers.programs {
                (writer.path, writer.subject) = named(&writer.path);
            }
            alarms.push(Alarm {
                value: day.written,
                ..warning.alarm(Alarmed::DiskDay {
                    model: name.model.clone(),
                    mounts: name.mounts.clone(),
                    usual: day.usual,
                    writers: day.writers,
                })
            });
        }
    }
    if let Some(factor) = limits.disk_week {
        let limit = week_allowance(factor);
        for warning in (state.week_warnings.iter()).filter(|w| reaches(w, limit)) {
            let name = state.disks.get(&warning.subject);
            let what = Alarmed::DiskWeek {
                model: name.and_then(|name| name.model.clone()),
                mounts: name.map(|name| name.mounts.clone()).unwrap_or_default(),
                since: name.map_or(warning.reading.time, |name| name.since),
            };
            alarms.push(warning.alarm(what));
        }
    }
    if limits.ntfs_memory {
        let reaches = |w: &&Warning<()>| wanted(w.number) || (w.is_over() && current(w.number));
        alarms.extend(
            (state.ntfs_warnings.iter())
                .filter(reaches)
                .map(|warning| warning.alarm(Alarmed::NtfsMemory)),
        );
    }
    let dropped = state.program_warnings.dropped()
        + state.day_warnings.dropped()
        + state.week_warnings.dropped();
    (alarms, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gozler_core::alarm::NTFS_MEMORY_LEVELS;

    /// A disk's week is a state too, but only while a window has it sampled:
    /// after that, "still over" would warn a later window of an old week.
    #[test]
    fn a_disk_over_its_week_reaches_a_new_watcher_until_no_window_watches() {
        let week = week_allowance(10);
        let mut watched = Levels::default();
        watched.add(Some(week));
        let reading = watched.reading(week, false, 1).expect("the limit reached");
        assert!(state().week_warnings.check("disk".to_owned(), reading));
        let asks = WearLimits {
            disk_week: Some(10),
            ..WearLimits::default()
        };
        let told = || reported(&asks, |_| false, |_| true, true).0.len();
        assert_eq!(told(), 1);
        sample_disks(&Watched::default());
        assert_eq!(told(), 0);
    }

    /// An older window cannot decode the day's variant, so only a request
    /// that asks for the day may get it, and only at its own factor. A user
    /// who does not see every file must not learn another user's paths from
    /// the programs in it.
    #[test]
    fn a_day_over_its_limit_reaches_only_a_request_that_asks_and_hides_paths() {
        let written = 120 << 30;
        let usual = 50 << 30;
        let mut watched = Levels::default();
        watched.add(Some(2));
        let reading = (watched.reading(times_usual(written, usual), false, 1)).expect("twice it");
        {
            let mut state = state();
            assert!(state.day_warnings.check("day".to_owned(), reading));
            let day = Day {
                written,
                usual,
                writers: Writers {
                    since: 0,
                    programs: vec![Writer {
                        path: r"C:\Users\ada\copy.exe".to_owned(),
                        subject: None,
                        written: 70 << 30,
                    }],
                },
            };
            let name = WatchedDisk {
                model: None,
                mounts: Vec::new(),
                since: 0,
                day: Some(day),
            };
            state.disks.insert("day".to_owned(), name);
        }
        let told = |disk_day| {
            let limits = WearLimits {
                disk_day,
                ..WearLimits::default()
            };
            reported(&limits, |_| true, |_| false, false).0
        };
        assert!(told(None).is_empty());
        assert!(told(Some(3)).is_empty());
        let alarms = told(Some(2));
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].value, written);
        let Alarmed::DiskDay { writers, .. } = &alarms[0].what else {
            panic!("a day, not {:?}", alarms[0].what);
        };
        assert_eq!(writers.programs[0].path, "copy.exe");
        assert!(writers.programs[0].subject.is_some());
    }

    /// The driver's memory is a state: a window that starts after the
    /// crossing must still be told of it while it lasts, and a request that
    /// did not ask for it must never get the variant, which an older window
    /// cannot decode.
    #[test]
    fn a_driver_crossing_reaches_a_new_watcher_while_it_lasts_and_only_a_request_that_asks() {
        assert!(state().check_ntfs(1, NTFS_MEMORY_LEVELS[0]));
        let number = state()
            .ntfs_warnings
            .iter()
            .next()
            .expect("a crossing")
            .number;
        let asks = WearLimits {
            ntfs_memory: true,
            ..WearLimits::default()
        };
        let sees = |limits: &WearLimits, wanted: bool, current: bool| {
            reported(limits, |_| wanted, |n| current && n <= number, true).0
        };
        // A request that did not ask gets nothing, as a new event or as a
        // first request.
        assert!(sees(&WearLimits::default(), true, true).is_empty());
        // One that asks gets it as a new event, and as a first request.
        let kinds = |alarms: Vec<Alarm>| alarms.into_iter().map(|a| a.what).collect::<Vec<_>>();
        assert_eq!(kinds(sees(&asks, true, false)), [Alarmed::NtfsMemory]);
        assert_eq!(kinds(sees(&asks, false, true)), [Alarmed::NtfsMemory]);
        // One that has seen it gets it again only as a new event.
        assert!(sees(&asks, false, false).is_empty());
        // Once the memory is under the level, a first request is not told.
        assert!(!state().check_ntfs(2, 0));
        assert!(sees(&asks, false, true).is_empty());
    }
}
