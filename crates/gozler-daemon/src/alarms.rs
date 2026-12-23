//! The wear alarm's checks that no volume holds ([`gozler_core::alarm`]):
//! what each program wrote in the last hour, from the processes' write
//! counters, what each disk wrote in the last week, from the lifetime
//! total it reports, and how much memory `ntfs.sys` holds under
//! [`NTFS_TAG`]. Three samplers, one for each, sample every 5 minutes on the
//! blocking pool, and each waits for its last sample. The programs' and the
//! disks' run while a window watches their limit ([`crate::wear::watched`]).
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
    DiskWeeks, Levels, NTFS_TAG, Process, Programs, Warning, Warnings, Watched, disk_key,
    week_allowance,
};
use gozler_core::include::SETTINGS_KEY;
use gozler_core::pool;
use gozler_core::proto::{Alarm, Alarmed, WearLimits};
use gozler_winfs::ProcessWrites;

use crate::disks::DiskRead;
use crate::wear::NUMBERS;

/// How often the counters are read: one step of the table of writes.
const EVERY: Duration = Duration::from_secs(5 * 60);

/// The value of [`SETTINGS_KEY`] that holds the disks' daily samples as
/// JSON ([`DiskWeeks`]).
const SAMPLES_VALUE: &str = "DiskWrites";

static PROGRAM_IDS: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// What the samples found, shared by the task that takes them and the held
/// wear requests that report them.
struct State {
    /// `None` while no window watches the program limit, so a new watch
    /// starts from a base instead of from counters read long ago.
    programs: Option<Programs>,
    /// Programs that crossed the limit, by full path.
    program_warnings: Warnings<String>,
    /// Read from the registry at the first disk sample.
    weeks: Option<DiskWeeks>,
    /// Disks that crossed the limit, by [`disk_key`].
    disk_warnings: Warnings<String>,
    /// What a reply names each disk by, by [`disk_key`].
    disks: HashMap<String, DiskName>,
    /// The levels of the driver's memory crossed; its one subject is the
    /// driver.
    ntfs_warnings: Warnings<()>,
}

struct DiskName {
    model: Option<String>,
    mounts: Vec<String>,
    /// When the week that crossed the limit started, a FILETIME.
    since: i64,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    let mut program_warnings = Warnings::allocate();
    program_warnings.number_from(&NUMBERS);
    let mut disk_warnings = Warnings::allocate();
    disk_warnings.number_from(&NUMBERS);
    let mut ntfs_warnings = Warnings::allocate();
    ntfs_warnings.number_from(&NUMBERS);
    Mutex::new(State {
        programs: None,
        program_warnings,
        weeks: None,
        disk_warnings,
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
/// limit, and wakes the held wear requests when a program crossed it.
fn sample_programs(watched: &Watched) {
    let limits = &watched.program_written;
    if limits.is_off() {
        state().programs = None;
        return;
    }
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

/// Reads the disks' lifetime totals while a window watches the disk limit,
/// and wakes the held wear requests when a disk crossed it.
fn sample_disks(watched: &Watched) {
    let limits = &watched.disk_week;
    if limits.is_off() {
        // No sample follows the week now, so no disk counts as still over:
        // the next window's first sample warns again.
        state().disk_warnings.rearm(|_| Some((0, limits)));
        return;
    }
    // Read before the state is locked: a disk query can wait.
    let read = crate::disks::read_shared();
    let now = gozler_winfs::system_time();
    match &*read {
        Ok(disks) => {
            if state().check_disks(now, disks, limits) {
                crate::wear::wake();
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not list the disks"),
    }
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
        // A program that wrote nothing in the hour has no row.
        self.program_warnings
            .rearm(|program| Some((programs.written(program).unwrap_or(0), limits)));
        let mut crossed = false;
        for (program, written) in programs.hour() {
            if let Some(reading) = limits.reading(written, false, now) {
                crossed |= self.program_warnings.check(program.to_owned(), reading);
            }
        }
        crossed
    }

    /// Answers whether a disk crossed a limit.
    fn check_disks(&mut self, now: i64, disks: &[DiskRead], limits: &Levels) -> bool {
        let weeks = self.weeks.get_or_insert_with(read_weeks);
        let mut changed = false;
        let mut read = HashMap::new();
        // A disk with no serial number could not be told from another put
        // in its place, and one that does not report its total has no week.
        for disk in disks {
            let (Some(serial), Some(written)) = (&disk.serial, disk.disk.written) else {
                continue;
            };
            let key = disk_key(serial);
            let (week, saved) = weeks.add(&key, now, written);
            changed |= saved;
            let name = self.disks.entry(key.clone()).or_insert(DiskName {
                model: None,
                mounts: Vec::new(),
                since: week.since,
            });
            name.model.clone_from(&disk.disk.model);
            name.mounts.clone_from(&disk.disk.mounts);
            read.insert(key, week);
        }
        if changed {
            let json = weeks.to_json();
            if let Err(e) = gozler_winfs::set_machine_strings(SETTINGS_KEY, SAMPLES_VALUE, &[json])
            {
                tracing::warn!(error = %e, "could not save the disks' daily samples");
            }
        }
        // A disk this sample could not read keeps its warning, so a read
        // that fails once does not make it warn again.
        self.disk_warnings
            .rearm(|key| read.get(key).map(|week| (week.written, limits)));
        let mut crossed = false;
        for (key, week) in read {
            let Some(reading) = limits.reading(week.written, false, now) else {
                continue;
            };
            if self.disk_warnings.check(key.clone(), reading) {
                crossed = true;
                if let Some(name) = self.disks.get_mut(&key) {
                    name.since = week.since;
                }
            }
        }
        crossed
    }
}

/// The disks' saved daily samples; none when they are missing or cannot be
/// read, which only shortens each disk's week, so it counts low.
fn read_weeks() -> DiskWeeks {
    let saved = match gozler_winfs::machine_strings(SETTINGS_KEY, SAMPLES_VALUE) {
        Ok(saved) => saved,
        Err(e) => {
            tracing::warn!(error = %e, "could not read the disks' daily samples");
            None
        }
    };
    let Some(json) = saved.as_ref().and_then(|lines| lines.first()) else {
        return DiskWeeks::default();
    };
    DiskWeeks::from_json(json).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "the disks' daily samples do not parse");
        DiskWeeks::default()
    })
}

/// The programs, disks and the driver that crossed a limit and that
/// `wanted` keeps by their number, as a reply to a request with `limits`
/// sends them, and how many crossings the lists dropped. A disk's week and
/// the driver's memory are states, not events, so `current` also keeps a
/// crossing of theirs that is still over and that a window starting now has
/// not seen: a window started after the crossing still hears of it. A client
/// that does not see every file gets a program's file name and an opaque
/// identifier, because the service sees every user's programs.
pub(crate) fn reported(
    limits: &WearLimits,
    wanted: impl Fn(u64) -> bool,
    current: impl Fn(u64) -> bool,
    sees_everything: bool,
) -> (Vec<Alarm>, u64) {
    let state = state();
    let mut alarms = Vec::new();
    if let Some(limit) = limits.program_written {
        let reaches = |w: &&Warning<String>| wanted(w.number) && w.reading.value >= limit;
        for warning in state.program_warnings.iter().filter(reaches) {
            let (path, subject) = if sees_everything {
                (warning.subject.clone(), None)
            } else {
                let name = Path::new(&warning.subject).file_name();
                let path =
                    name.map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                (path, Some(PROGRAM_IDS.hash_one(&warning.subject)))
            };
            alarms.push(warning.alarm(Alarmed::ProgramWritten { path, subject }));
        }
    }
    if let Some(factor) = limits.disk_week {
        let limit = week_allowance(factor);
        // The value is the crossing's own; `reading.limit` follows the week
        // down, so it says which limit the disk is still over.
        let reaches = |w: &&Warning<String>| {
            (wanted(w.number) && w.reading.value >= limit)
                || (current(w.number) && w.is_over() && w.reading.limit >= limit)
        };
        for warning in state.disk_warnings.iter().filter(reaches) {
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
    let dropped = state.program_warnings.dropped() + state.disk_warnings.dropped();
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
        assert!(state().disk_warnings.check("disk".to_owned(), reading));
        let asks = WearLimits {
            disk_week: Some(10),
            ..WearLimits::default()
        };
        let told = || reported(&asks, |_| false, |_| true, true).0.len();
        assert_eq!(told(), 1);
        sample_disks(&Watched::default());
        assert_eq!(told(), 0);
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
