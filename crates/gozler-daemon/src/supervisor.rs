//! Volume supervision: one background thread that keeps a tail on every
//! indexed volume and keeps the indexed volumes in step with the machine.
//!
//! A volume is indexed by its tail: the supervisor opens the volume and spawns
//! a tail without a cursor, whose first act is the full build. That one path
//! serves a volume found at startup, a volume that appears later, a volume
//! whose start failed (a disk still spinning up at boot), and a tail that
//! exited. Each scan the supervisor also lists the machine's volumes, adds the
//! fixed NTFS and ReFS volumes it does not index yet, and removes the indexed
//! volumes that are gone, so a query never silently leaves out an attached
//! volume. A volume that the Include settings leave out is not indexed; when
//! the settings change, the supervisor wakes at once and brings the volumes
//! and each volume's rules in step with them. A rebuild an administrator
//! asks for wakes it the same way.
//!
//! For each tail it reads the [`Pulse`] and gives one of three verdicts, one
//! per pulse state:
//!
//! - a **stale beat** means the thread is wedged in a synchronous journal
//!   read (a spinning-down HDD can pend one `FSCTL_READ_USN_JOURNAL` IRP
//!   forever), so its I/O is cancelled and the tail's ordinary retry path
//!   takes over;
//! - **busy** (building the index) is left alone while its steps go on. A
//!   step may take far longer than a journal read, but not without a bound,
//!   because a build blocks in the same kind of syscall and can wedge the
//!   same way;
//! - **retired** means the thread exited (journal permanently lost, rescan
//!   budget spent, or a panic) and is revived on a bounded budget: the
//!   volume is reopened by GUID and a fresh tail spawned whose first act is
//!   a full rescan. A tail that keeps dying gets one `error!` and is dropped
//!   from supervision rather than alarmed about forever.
//!
//! A disk is let go of when Windows asks to remove it, between scans. The
//! start worker registers for the removal events of the volume it opened
//! (see [`watch_removal`]), and a removal query reaches this thread through
//! [`StopFlag::post`]: the volume leaves the registry and its tail stops,
//! closing the handle that would fail the removal, before the query is
//! answered. The volume stays out of discovery until Windows says how the
//! removal ended; if it failed, the volume is indexed again.
//!
//! The supervisor owns the [`TailHandle`]s outright: it is the only place
//! that can replace one (revival) and the natural place to stop them all, so
//! teardown is [`Supervisor::shutdown`] and nothing else holds a tail.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gozler_core::include::IndexSettings;
use gozler_core::proto::LeftOutVolume;
use gozler_core::types::VolumePhase;
use gozler_winfs::{DeviceEvent, DeviceNotification, VolumeInfo, WinError};
use parking_lot::{Condvar, Mutex};

use crate::bootstrap;
use crate::include::Include;
use crate::pulse::{Pulse, awake_secs};
use crate::tail::{self, TailHandle};
use crate::volume_state::{VolumeRegistry, VolumeState};

/// Pause between supervision scans.
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

/// How long a beat may go stale before the tail is presumed wedged and its
/// synchronous I/O cancelled. Must comfortably exceed the tail's retry
/// backoff ceiling plus a scan interval, or a healthy tail sleeping out its
/// backoff could be shot mid-nap; a test pins that coupling.
const BEAT_STALL: Duration = Duration::from_secs(300);

/// How long one step of a build may take before the tail is presumed wedged
/// too. Builds block in the same synchronous ioctls as journal reads and can
/// wedge the same way, so exempting them forever would leave a wedge
/// unrescuable whenever it struck mid-rescan. It bounds the time since the
/// last `Busy` stamp, not the build, which can take hours on a huge slow
/// disk. Generous, because the steps that only compute stamp nothing.
const BUSY_STALL: Duration = Duration::from_secs(30 * 60);

/// Revival attempts a tail gets before the supervisor stops trying. The
/// budget is consecutive: staying healthy for [`HEALTHY_AFTER`] refunds it,
/// so a volume that dies once a month is revived every time, while one that
/// dies every scan is given up on within minutes.
const MAX_REVIVES: u32 = 3;

/// How long a revived tail must beat CONTINUOUSLY before its failure history
/// is forgotten. Continuous beating, not incarnation age: a revived tail can
/// spend longer than this in its initial rebuild alone, and refunding on age
/// would let a volume that dies right after every rebuild revive forever,
/// one full MFT rebuild per cycle, the exact storm the budget exists to stop.
const HEALTHY_AFTER: Duration = Duration::from_secs(10 * 60);

/// How stale an observed beat may be and still count toward the refund. A
/// wedged tail's stamp freezes, and until [`BEAT_STALL`] declares the wedge
/// the frozen stamp would otherwise keep an earlier anchor alive, letting
/// partially earned health mature into a refund while the tail hangs. Must
/// cover one scan interval (a beat is at most one scan old when observed)
/// and stay far under [`BEAT_STALL`]; a test pins both.
const BEAT_FRESH: Duration = Duration::from_secs(60);

/// What one scan of one tail decided. Pure data so [`assess`] stays a
/// function of its inputs and the whole decision table is unit-testable.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    /// Healthy, or legitimately busy: nothing to do.
    Nothing,
    /// A revived tail has proven itself; forget its failure history.
    ResetBudget,
    /// Presumed wedged in a synchronous syscall: cancel its I/O.
    CancelIo { stalled_secs: u64 },
    /// No tail is running and the budget has room: start one.
    Revive,
    /// No tail is running and the budget is spent: stop supervising it.
    GiveUp,
}

/// Decides what to do about one tail. `proven_healthy` is whether the
/// current incarnation has beaten continuously for [`HEALTHY_AFTER`]; it
/// only matters alongside `revive_attempts > 0` (an original has no history
/// to refund).
fn assess(pulse: Pulse, now: u64, revive_attempts: u32, proven_healthy: bool) -> Action {
    match pulse {
        Pulse::Retired => {
            if revive_attempts >= MAX_REVIVES {
                Action::GiveUp
            } else {
                Action::Revive
            }
        }
        Pulse::Busy(since) => {
            let stalled_secs = now.saturating_sub(since);
            if stalled_secs >= BUSY_STALL.as_secs() {
                Action::CancelIo { stalled_secs }
            } else {
                Action::Nothing
            }
        }
        Pulse::Beat(at) => {
            let stalled_secs = now.saturating_sub(at);
            if stalled_secs >= BEAT_STALL.as_secs() {
                Action::CancelIo { stalled_secs }
            } else if revive_attempts > 0 && proven_healthy {
                Action::ResetBudget
            } else {
                Action::Nothing
            }
        }
    }
}

/// Advances the continuous-health anchor for one observation. Health means
/// FRESH beats observed while the volume's phase is `Live`, and nothing
/// else. A beat with the phase Offline is a turning loop that tracks
/// nothing (the read-retry path beats once per backoff turn forever), and a
/// stale beat is a loop that has stopped turning; counting either would
/// refund the budget of a volume delivering zero service and make give-up
/// unreachable, the exact churn the budget exists to stop. The supervisor
/// reads the phase for what it means (is the volume served?), never to decide
/// stall handling.
fn accrue_health(
    prev: Option<Instant>,
    pulse: Pulse,
    live: bool,
    now_secs: u64,
    now: Instant,
) -> Option<Instant> {
    match pulse {
        Pulse::Beat(at) if live && now_secs.saturating_sub(at) < BEAT_FRESH.as_secs() => {
            Some(prev.unwrap_or(now))
        }
        _ => None,
    }
}

/// What wakes the scan sleep: shutdown, new Include settings or a rebuild
/// asked for, and the volumes' removal events. Each is set under the mutex
/// with the condvar woken, so none waits out a full [`SCAN_INTERVAL`].
struct StopFlag {
    signals: Mutex<Signals>,
    wake: Condvar,
}

#[derive(Default)]
struct Signals {
    stopped: bool,
    settings_changed: bool,
    /// Set once shutdown has stopped every tail, so every volume is let go
    /// of; a removal query asked during shutdown waits for it.
    tails_stopped: bool,
    /// Posted by the volumes' removal notifications, oldest first.
    posted: Vec<Posted>,
}

/// One removal event of the volume `guid`.
struct Removal {
    guid: String,
    event: DeviceEvent,
}

/// A removal as posted: for a query, with the notification callback that
/// waits on the answer, told once the volume is let go of so the removal
/// finds it closed.
struct Posted {
    removal: Removal,
    done: Option<mpsc::SyncSender<()>>,
}

/// How long a removal query waits for the supervisor to let go of its volume:
/// one release ([`RELEASE_MAX`]) with slack. A healthy tail is let go of
/// within a teardown poll.
const RELEASE_WAIT: Duration = Duration::from_secs(12);

/// How long a volume let go of for a removal stays out of discovery when
/// Windows never says how the removal ended. It always says, so this only
/// keeps a missed event from hiding a disk that stayed.
const REMOVAL_OUTCOME_WAIT: Duration = Duration::from_secs(60);

impl StopFlag {
    /// Posts a removal event of the volume `guid` and, for a query, waits
    /// until the supervisor has let go of the volume, at most
    /// [`RELEASE_WAIT`]. Runs on the notification's thread-pool thread.
    fn post(&self, guid: &str, event: DeviceEvent) {
        let (done, released) = match event {
            DeviceEvent::QueryRemove => {
                let (tx, rx) = mpsc::sync_channel(1);
                (Some(tx), Some(rx))
            }
            DeviceEvent::QueryRemoveFailed | DeviceEvent::Removed => (None, None),
        };
        {
            let mut signals = self.signals.lock();
            if signals.stopped {
                // Shutdown answers no removal, but it stops every tail,
                // which lets go of every volume; a query waits for that.
                if released.is_some() {
                    let until = Instant::now() + RELEASE_WAIT;
                    while !signals.tails_stopped && Instant::now() < until {
                        self.wake.wait_until(&mut signals, until);
                    }
                }
                return;
            }
            signals.posted.push(Posted {
                removal: Removal {
                    guid: guid.to_owned(),
                    event,
                },
                done,
            });
        }
        self.wake.notify_all();
        // Disconnected means the query was dropped: by shutdown once every
        // tail had stopped, which let go of the volume too, or by a
        // supervisor that panicked and can let go of nothing.
        if let Some(released) = released
            && let Err(mpsc::RecvTimeoutError::Timeout) = released.recv_timeout(RELEASE_WAIT)
        {
            tracing::warn!(
                guid,
                "the volume was not let go of in time for its removal; the removal may fail"
            );
        }
    }

    /// Whether shutdown has begun.
    fn stopping(&self) -> bool {
        self.signals.lock().stopped
    }

    /// Takes back removals not acted on because shutdown began, so
    /// [`Self::tails_stopped`] answers their queries once every volume is let
    /// go of, as it answers a query posted during shutdown.
    fn hand_back(&self, rest: impl IntoIterator<Item = Posted>) {
        self.signals.lock().posted.extend(rest);
    }

    /// Says every tail has stopped, so every volume is let go of: the
    /// queries still posted are dropped, which releases their callbacks,
    /// and a query asked from now on returns at once.
    fn tails_stopped(&self) {
        let mut signals = self.signals.lock();
        signals.stopped = true;
        signals.tails_stopped = true;
        signals.posted.clear();
        drop(signals);
        self.wake.notify_all();
    }
}

/// The supervision thread and the means to stop it. Owns every tail: they
/// live inside the thread while it runs and are shut down by it on exit.
pub(crate) struct Supervisor {
    stop: Arc<StopFlag>,
    join: Option<JoinHandle<()>>,
    volumes: Arc<VolumeRegistry>,
    include: Arc<Include>,
}

impl Supervisor {
    /// Starts indexing every fixed NTFS and ReFS volume in `enumerated`, the
    /// machine's volumes at startup, that `include` does not leave out, and
    /// starts the supervision thread. Returns as soon as each of those volumes
    /// is in [`Supervisor::volumes`] as `Bootstrapping`, so queries are
    /// answered, flagged incomplete, while the volumes index. `rebuild` is
    /// the rebuild token saved at startup ([`Include::new`]). Fails only
    /// when the OS refuses the thread; nothing would index the volumes then.
    pub(crate) fn spawn(
        enumerated: Vec<VolumeInfo>,
        include: IndexSettings,
        rebuild: Option<String>,
    ) -> std::io::Result<Supervisor> {
        let volumes = Arc::new(VolumeRegistry::default());
        let stop = Arc::new(StopFlag {
            signals: Mutex::new(Signals::default()),
            wake: Condvar::new(),
        });
        let woken = stop.clone();
        let include = Arc::new(Include::new(
            include,
            rebuild,
            Box::new(move || {
                woken.signals.lock().settings_changed = true;
                woken.wake.notify_all();
            }),
        ));
        let mut fleet = Fleet::new(volumes.clone(), include.clone(), stop.clone());
        fleet.starting = Some(Instant::now());
        fleet.reconcile(enumerated, Instant::now());
        // `Builder::spawn` consumes its closure even when thread creation
        // fails, so the fleet rides in a slot the failure path can take back;
        // dropping it would detach tails that could then never be joined.
        let slot = Arc::new(Mutex::new(Some(fleet)));
        let thread_slot = slot.clone();
        let thread_stop = stop.clone();
        match std::thread::Builder::new()
            .name("gozler-volume-supervisor".into())
            .spawn(move || {
                let fleet = thread_slot
                    .lock()
                    .take()
                    .expect("the supervisor's fleet is taken exactly once");
                supervise(fleet, &thread_stop);
            }) {
            Ok(join) => Ok(Supervisor {
                stop,
                join: Some(join),
                volumes,
                include,
            }),
            Err(e) => {
                if let Some(fleet) = slot.lock().take() {
                    fleet.stop_all();
                }
                Err(e)
            }
        }
    }

    /// The indexed volumes, which this supervisor keeps current.
    pub(crate) fn volumes(&self) -> Arc<VolumeRegistry> {
        self.volumes.clone()
    }

    /// The Include settings this supervisor applies.
    pub(crate) fn include(&self) -> Arc<Include> {
        self.include.clone()
    }

    /// Stops supervision and every tail, joining all of it. The supervision
    /// thread stops the tails itself (it owns them).
    ///
    /// The join is bounded by [`SUPERVISOR_JOIN_WAIT`], which is sized past
    /// what the thread's exit legitimately takes: stopping its tails
    /// ([`stop_tails`]) and resolving in-flight revivals ([`drain_pending`]).
    pub(crate) fn shutdown(mut self) {
        self.stop.signals.lock().stopped = true;
        self.stop.wake.notify_all();
        if let Some(join) = self.join.take() {
            let deadline = Instant::now() + SUPERVISOR_JOIN_WAIT;
            while !join.is_finished() && Instant::now() < deadline {
                std::thread::sleep(TEARDOWN_POLL);
            }
            if join.is_finished() {
                let _ = join.join();
            } else {
                tracing::error!(
                    "volume supervisor survived its stop signal; abandoning it to process exit"
                );
            }
        }
    }
}

/// What a listing worker hands back.
type Listing = Result<Vec<VolumeInfo>, WinError>;

/// Everything the supervision thread owns.
struct Fleet {
    volumes: Arc<VolumeRegistry>,
    include: Arc<Include>,
    /// The machine's volumes as last listed, which new Include settings are
    /// applied to at once, and when that listing began.
    enumerated: Vec<VolumeInfo>,
    enumerated_at: Instant,
    /// The indexed volumes that have a tail or may get one. A volume leaves
    /// this list, and stays indexed, when its tail is given up on or when it
    /// is a snapshot, which needs no tail. Changed Include settings or a
    /// rebuild bring it back ([`Fleet::start_owed_tail`]).
    supervised: Vec<Supervised>,
    /// Volumes found that gozler does not index, each logged once.
    skipped: HashSet<String>,
    /// The enumeration running on its worker thread, if one is, and when it
    /// began.
    discovery: Option<(mpsc::Receiver<Listing>, Instant)>,
    /// When the daemon started, until no volume is `Bootstrapping`.
    starting: Option<Instant>,
    /// Whether Windows locked every page of the indexes in RAM at the last
    /// scan ([`crate::run::INDEX_PAGES`]); `None` before the first scan.
    resident: Option<bool>,
    /// Where the volumes' removal notifications post.
    signals: Arc<StopFlag>,
    /// Volumes let go of for a removal that has not ended, with the
    /// notifications that will say how it ends. Discovery leaves them out.
    removing: HashMap<String, Removing>,
    /// Volumes removed from the machine, and when. A listing begun before
    /// the removal can still name one, so discovery leaves it out until a
    /// listing begun after.
    removed: Vec<(String, Instant)>,
}

/// A volume let go of for a removal that has not ended.
struct Removing {
    notifications: Vec<DeviceNotification>,
    since: Instant,
}

impl Fleet {
    fn new(volumes: Arc<VolumeRegistry>, include: Arc<Include>, signals: Arc<StopFlag>) -> Fleet {
        Fleet {
            volumes,
            include,
            enumerated: Vec::new(),
            enumerated_at: Instant::now(),
            supervised: Vec::new(),
            skipped: HashSet::new(),
            discovery: None,
            starting: None,
            resident: None,
            signals,
            removing: HashMap::new(),
            removed: Vec::new(),
        }
    }

    /// Brings the indexed volumes in step with `enumerated`, the volumes on
    /// the machine as a listing begun at `taken` saw them, and with the
    /// Include settings: starts indexing each fixed NTFS and ReFS volume that
    /// is not indexed and that the settings do not leave out, and removes
    /// each indexed volume that is no longer listed or that the settings
    /// leave out. A volume that moved to another drive letter or mount folder
    /// ([`moved`]) is removed and found again under its new one. A volume
    /// being removed, or removed after the listing began, is not found.
    ///
    /// A listed volume that now classifies differently stays: a filesystem
    /// or mount query that fails once must not cost a full rebuild.
    fn reconcile(&mut self, enumerated: Vec<VolumeInfo>, taken: Instant) {
        self.removed.retain(|(_, at)| *at > taken);
        let settings = self.include.applied();
        for indexed in self.volumes.current().iter() {
            // Once shutdown has begun, stop_all stops every tail, so a
            // volume left waits for it, and a volume found now would only be
            // stopped.
            if self.signals.stopping() {
                return;
            }
            let Some(listed) = enumerated.iter().find(|e| e.guid_path == indexed.guid) else {
                self.remove(&indexed.guid, "volume is gone; no longer indexed");
                continue;
            };
            if settings.rules_for(&indexed.guid).leaves_out_volume() {
                self.remove(
                    &indexed.guid,
                    "the Include settings leave the volume out; no longer indexed",
                );
            } else if !indexed.answered
                && !matches!(bootstrap::indexed_filesystem(listed), Ok(None))
            {
                self.remove(&indexed.guid, "the volume's disk answered");
            } else if moved(&indexed.mounts, listed.mounts.as_deref()) {
                self.remove(
                    &indexed.guid,
                    "the volume's drive letter or mount folder changed; no longer indexed under the old one",
                );
            }
        }
        if self.signals.stopping() {
            return;
        }
        self.skipped
            .retain(|guid| enumerated.iter().any(|e| &e.guid_path == guid));
        let indexed = self.volumes.current();
        let mut left_out = Vec::new();
        for vol in &enumerated {
            let guid = vol.guid_path.as_str();
            if indexed.iter().any(|v| v.guid == guid)
                || self.removing.contains_key(guid)
                || self.removed.iter().any(|(g, _)| g == guid)
            {
                continue;
            }
            let rules = settings.rules_for(&vol.guid_path);
            match bootstrap::indexed_filesystem(vol) {
                Err(reason) => self.skip(vol, &reason),
                Ok(_) if rules.leaves_out_volume() => {
                    left_out.push(LeftOutVolume {
                        guid: vol.guid_path.clone(),
                        mounts: vol.mounts.clone().unwrap_or_default(),
                    });
                    self.skip(vol, "the Include settings leave it out");
                }
                Ok(filesystem) => {
                    self.skipped.remove(&vol.guid_path);
                    let guid = vol.guid_path.clone();
                    let mounts = vol.mounts.clone().unwrap_or_default();
                    let rules = Arc::new(rules);
                    let Some(filesystem) = filesystem else {
                        let state = VolumeState::unanswered(guid, mounts, rules);
                        tracing::warn!(
                            volume = %state.mount_prefix(),
                            "the volume's disk does not answer; it is indexed once it does"
                        );
                        self.volumes.add(Arc::new(state));
                        continue;
                    };
                    let state = Arc::new(VolumeState::new(guid, mounts, filesystem, rules));
                    tracing::info!(volume = %state.mount_prefix(), "volume found; indexing it");
                    self.volumes.add(state.clone());
                    self.supervised
                        .push(Supervised::start(state, self.signals.clone()));
                }
            }
        }
        self.include.set_left_out(left_out);
        self.enumerated = enumerated;
        self.enumerated_at = taken;
    }

    /// Logs once why a volume is not indexed.
    fn skip(&mut self, vol: &VolumeInfo, reason: &str) {
        if self.skipped.insert(vol.guid_path.clone()) {
            tracing::info!(
                volume = %vol.guid_path,
                mounts = ?vol.mounts,
                reason,
                "volume not indexed"
            );
        }
    }

    /// Applies new Include settings: adds and removes the volumes the
    /// settings include and leave out, and gives each indexed volume its new
    /// rules, which its tail applies. A volume without a tail, a snapshot or
    /// one given up on, gets a new one with a new revival budget, as after a
    /// restart, and its first build applies the rules. That build runs even
    /// when the rules only leave more out: removing the entries in place here
    /// would hold up the scan loop, and with it every other volume's rescue,
    /// while it removes them and compacts the index.
    fn apply_settings(&mut self) {
        // The reason a volume is skipped can change with the settings, so
        // each is logged again.
        self.skipped.clear();
        // First, so a volume the settings now leave out gets no tail.
        self.reconcile(self.enumerated.clone(), self.enumerated_at);
        let settings = self.include.applied();
        for state in self.volumes.current().iter() {
            state.set_rules(Arc::new(settings.rules_for(&state.guid)));
            self.start_owed_tail(
                state,
                "the Include settings changed; indexing the volume again",
            );
        }
    }

    /// Rebuilds every indexed volume, as an administrator asked: a running
    /// tail rebuilds its volume at its next turn, and a volume without one
    /// gets a new tail, as for changed Include settings.
    fn rebuild_all(&mut self) {
        for state in self.volumes.current().iter() {
            state.request_build();
            self.start_owed_tail(state, "a rebuild was asked for; indexing the volume again");
        }
    }

    /// Starts a tail for a volume that has none and whose index owes a
    /// build or new rules, with a new revival budget, as after a restart;
    /// `why` is the log line.
    fn start_owed_tail(&mut self, state: &Arc<VolumeState>, why: &str) {
        if state.answered
            && !self.supervised.iter().any(|s| s.state.guid == state.guid)
            && state.take_owed_for_new_tail()
        {
            tracing::info!(volume = %state.mount_prefix(), "{why}");
            self.supervised
                .push(Supervised::start(state.clone(), self.signals.clone()));
        }
    }

    /// Stops indexing a volume: queries leave it out from now on, and its
    /// tail stops. `why` is the log line.
    fn remove(&mut self, guid: &str, why: &str) {
        retire(self.release(guid, why));
    }

    /// Stops indexing `guid`, logging `why`: queries leave it out from now
    /// on, and its tail stops, which closes its handle on the volume. Returns
    /// the volume's removal notifications, for the caller to keep or retire.
    fn release(&mut self, guid: &str, why: &str) -> Vec<DeviceNotification> {
        let volume = self
            .volumes
            .current()
            .iter()
            .find(|v| v.guid == guid)
            .cloned();
        self.volumes.remove(guid);
        match &volume {
            Some(volume) => tracing::info!(volume = %volume.mount_prefix(), guid, "{why}"),
            None => tracing::info!(guid, "{why}"),
        }
        let Some(i) = self.supervised.iter().position(|s| s.state.guid == guid) else {
            return Vec::new();
        };
        let gone = self.supervised.swap_remove(i);
        let (tails, notifications) = gone.into_parts(Instant::now() + PENDING_DRAIN_WAIT);
        stop_tails(tails);
        notifications
    }

    /// Acts on the removals `posted`, answering each query once its volume is
    /// let go of, and returns whether the volumes should be reconciled now.
    /// `None` once shutdown has begun: the removals left go back to the
    /// [`StopFlag`], so shutdown lets go of one volume at most before
    /// [`Self::stop_all`] stops every tail (see [`SUPERVISOR_JOIN_WAIT`]).
    fn act_on(&mut self, posted: Vec<Posted>) -> Option<bool> {
        let mut relist = false;
        let mut posted = posted.into_iter();
        while let Some(p) = posted.next() {
            if self.signals.stopping() {
                self.signals.hand_back(std::iter::once(p).chain(posted));
                return None;
            }
            relist |= self.on_removal(p.removal);
            // Answered only now, with the volume let go of: the removal
            // fails while any handle on it is open.
            if let Some(done) = p.done {
                let _ = done.send(());
            }
        }
        (!self.signals.stopping()).then_some(relist)
    }

    /// Acts on a removal event of a volume, posted by its notification (see
    /// [`StopFlag::post`]); a query is answered once this returns. Returns
    /// whether the volumes should be reconciled now: a removal that failed
    /// leaves a disk to index again.
    fn on_removal(&mut self, removal: Removal) -> bool {
        let Removal { guid, event } = removal;
        let indexed = self.volumes.current().iter().any(|v| v.guid == guid);
        match event {
            DeviceEvent::QueryRemove => {
                // Let go of the volume, which closes its tail's handle. The
                // notifications stay registered to hear how the removal ends.
                let notifications = if indexed {
                    self.release(&guid, "the volume is being removed; letting go of it")
                } else {
                    Vec::new()
                };
                self.removing
                    .entry(guid)
                    .or_insert_with(|| Removing {
                        notifications: Vec::new(),
                        since: Instant::now(),
                    })
                    .notifications
                    .extend(notifications);
                false
            }
            DeviceEvent::QueryRemoveFailed => {
                let Some(removing) = self.removing.remove(&guid) else {
                    return false;
                };
                tracing::info!(
                    guid,
                    "the volume's removal did not happen; indexing it again"
                );
                retire(removing.notifications);
                true
            }
            DeviceEvent::Removed => {
                // Dropped now rather than at the next listing; a disk pulled
                // without asking has its tail stopped here.
                let mut notifications = if indexed {
                    self.release(&guid, "the volume was removed; no longer indexed")
                } else {
                    Vec::new()
                };
                if let Some(removing) = self.removing.remove(&guid) {
                    tracing::info!(guid, "the volume was removed");
                    notifications.extend(removing.notifications);
                }
                retire(notifications);
                self.removed.retain(|(g, _)| *g != guid);
                self.removed.push((guid, Instant::now()));
                false
            }
        }
    }

    /// Forgets the removals Windows never said the end of after
    /// [`REMOVAL_OUTCOME_WAIT`], so a disk that stayed is found again.
    fn expire_removing(&mut self) {
        let expired: Vec<String> = self
            .removing
            .iter()
            .filter(|(_, r)| r.since.elapsed() >= REMOVAL_OUTCOME_WAIT)
            .map(|(guid, _)| guid.clone())
            .collect();
        for guid in expired {
            if let Some(removing) = self.removing.remove(&guid) {
                tracing::warn!(
                    guid,
                    "no word on how the volume's removal ended; finding it again"
                );
                retire(removing.notifications);
            }
        }
    }

    /// Reconciles the volumes with the last enumeration, if it has finished,
    /// and starts the next. Enumeration waits a while for a disk that does not
    /// answer ([`gozler_winfs::enumerate_volumes`]), so it runs on a worker
    /// thread; one still running is waited for, never stacked.
    fn discover(&mut self) {
        let finished = match &self.discovery {
            None => None,
            Some((rx, taken)) => match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(result) => Some((result, *taken)),
                // The worker died without reporting.
                Err(mpsc::TryRecvError::Disconnected) => None,
            },
        };
        self.discovery = None;
        match finished {
            Some((Ok(enumerated), taken)) => self.reconcile(enumerated, taken),
            Some((Err(e), _)) => {
                tracing::warn!(error = %e, "could not list volumes; trying again next scan")
            }
            None => {}
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let taken = Instant::now();
        match std::thread::Builder::new()
            .name("gozler-volume-discovery".into())
            .spawn(move || {
                let _ = tx.send(gozler_winfs::enumerate_volumes());
            }) {
            Ok(_) => self.discovery = Some((rx, taken)),
            Err(e) => {
                tracing::warn!(error = %e, "could not start listing volumes; trying again next scan")
            }
        }
    }

    /// Once no volume whose disk answers is `Bootstrapping`, logs the startup totals and returns
    /// the memory startup indexing freed, one time only. On every scan, tries
    /// again to lock the index pages that Windows refused to lock
    /// ([`crate::run::INDEX_PAGES`]), and logs only when Windows starts or
    /// stops locking all of them.
    fn settle_memory(&mut self) {
        if let Some(started) = self.starting {
            let volumes = self.volumes.current();
            if volumes
                .iter()
                .any(|v| v.answered && v.phase() == VolumePhase::Bootstrapping)
            {
                return;
            }
            let entries: usize = volumes.iter().map(|v| v.index().len()).sum();
            tracing::info!(
                entries,
                volumes = volumes.len(),
                elapsed_s = started.elapsed().as_secs_f64(),
                "startup indexing finished"
            );
            crate::run::return_bootstrap_memory();
            self.starting = None;
        }
        let mut held = gozler_winfs::LockedPages::held();
        if held.locked < held.committed {
            gozler_winfs::LockedPages::lock_rest();
            held = gozler_winfs::LockedPages::held();
        }
        let all = held.locked == held.committed;
        if self.resident == Some(all) {
            return;
        }
        self.resident = Some(all);
        if all {
            tracing::info!(locked_mb = held.locked >> 20, "keeping the indexes in RAM");
        } else {
            tracing::warn!(
                locked_mb = held.locked >> 20,
                unlocked_mb = (held.committed - held.locked) >> 20,
                "Windows does not keep all of the indexes in RAM; a search may wait for the disk"
            );
        }
    }

    /// Stops every tail, resolving in-flight starts first so a tail a worker
    /// hands over is stopped with the rest.
    ///
    /// A removal query is answered only then, with every volume let go of,
    /// and the removal notifications are unregistered last, on this thread:
    /// no callback waits on it any more (see [`StopFlag::post`]).
    fn stop_all(self) {
        let deadline = Instant::now() + PENDING_DRAIN_WAIT;
        let (tails, notifications): (Vec<_>, Vec<_>) = self
            .supervised
            .into_iter()
            .map(|s| s.into_parts(deadline))
            .unzip();
        stop_tails(tails.into_iter().flatten().collect());
        self.signals.tails_stopped();
        drop(notifications);
        drop(self.removing);
    }
}

/// Whether a volume indexed with the mounts `indexed` is to be indexed again,
/// because its mounts are now `listed`: the mount its paths print with is
/// gone, or it has a drive letter it did not have. `None`, when Windows did
/// not give the mounts, says nothing.
///
/// Another mount folder that comes or goes costs no rebuild, because a program
/// can mount a volume in a folder for a moment, and a search reaches it
/// through the folder link on the volume that holds the folder.
fn moved(indexed: &[String], listed: Option<&[String]>) -> bool {
    let Some(listed) = listed else {
        return false;
    };
    // `X:\`; a mount folder is longer.
    let is_letter = |mount: &str| mount.len() == 3;
    indexed.first().is_some_and(|first| !listed.contains(first))
        || (listed.iter()).any(|mount| is_letter(mount) && !indexed.contains(mount))
}

/// Unregisters removal notifications off the supervision thread:
/// unregistering waits for the callbacks in flight, and one may be waiting on
/// this thread to answer it (see [`StopFlag::post`]). Should no thread start,
/// they unregister here, which waits at most that callback's
/// [`RELEASE_WAIT`].
fn retire(notifications: Vec<DeviceNotification>) {
    if notifications.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("gozler-unregister".into())
        .spawn(move || drop(notifications));
}

/// Registers for the removal events of the volume `handle` is open on,
/// posting them to `signals`. A volume without a registration is still
/// indexed; only safe removal of its disk needs the service stopped.
fn watch_removal(
    handle: &gozler_winfs::VolumeHandle,
    state: &VolumeState,
    signals: Arc<StopFlag>,
) -> Option<DeviceNotification> {
    let guid = state.guid.clone();
    match DeviceNotification::register(handle, move |event| signals.post(&guid, event)) {
        Ok(notification) => Some(notification),
        Err(e) => {
            tracing::warn!(
                volume = %state.mount_prefix(),
                error = %e,
                "cannot watch for the volume's removal; ejecting its disk needs the service stopped"
            );
            None
        }
    }
}

/// What a start worker hands back: the tail, and the notification that
/// reports the removal of its volume (`None` when registering failed, which
/// costs only safe removal of the disk).
struct Started {
    tail: TailHandle,
    notification: Option<DeviceNotification>,
}

/// One supervised volume: its tail plus its revival history.
struct Supervised {
    state: Arc<VolumeState>,
    /// `None` until a start succeeds.
    tail: Option<TailHandle>,
    /// Reports the removal of the volume the current tail opened.
    notification: Option<DeviceNotification>,
    /// Where `notification`, and those of later starts, post.
    signals: Arc<StopFlag>,
    /// Revivals since the budget was last refunded.
    revive_attempts: u32,
    /// When the current unbroken run of healthy observations (a fresh
    /// `Beat` with the phase `Live`, see [`accrue_health`]) began; cleared
    /// by anything else and by a revival. This, not the incarnation's age,
    /// is what earns a budget refund.
    beating_since: Option<Instant>,
    /// A start in flight on its worker thread, polled each scan. `Some`
    /// suppresses further actions on this volume until the worker reports.
    pending: Option<PendingRevival>,
    /// Why the last start failed, for the phase if the supervisor gives up
    /// before the volume was ever indexed.
    last_failure: Option<String>,
}

/// A tail start (the first, or a revival) running on its own short-lived
/// worker thread. It opens the volume, and that open is blocking I/O against
/// possibly-sick hardware; run inline it would wedge the scan loop and cost
/// every OTHER volume its stall rescue and revival, so the supervisor never
/// blocks on it.
struct PendingRevival {
    /// Delivers the worker's outcome over a rendezvous channel (see
    /// [`Supervised::launch`]). Once this receiver drops, the worker's send
    /// fails and the worker shuts down any tail it built, so abandoning a
    /// wedged worker can never leak a live writer.
    rx: mpsc::Receiver<std::io::Result<Started>>,
    /// Real handle to the worker thread, so a wedged `open_volume` can be
    /// cancelled; `None` only if duplication failed on the worker.
    io: Option<gozler_winfs::ThreadIoHandle>,
    /// Joined when the worker reports; abandoned if it never does.
    worker: JoinHandle<()>,
    /// The blocked-revival warning fires once, not per scan.
    reported_blocked: bool,
}

/// Grace given a stopping tail to notice its flag before the first cancel
/// wave, and between waves. Healthy tails exit within one idle poll or one
/// backoff slice (both 50 ms), so one poll of grace covers them all.
const TEARDOWN_POLL: Duration = Duration::from_millis(250);
/// Total time teardown fights for a tail before abandoning it. Covers every
/// clean exit path with a wide margin (backoff sleeps are interruptible,
/// rescans poll the stop flag between ioctls, and the stat/link-walk batches
/// check it per file); only a thread wedged in an IRP that ignores repeated
/// cancels can still be running at the deadline.
const TEARDOWN_WAIT: Duration = Duration::from_secs(5);

/// Total grace teardown gives ALL in-flight revival workers together, not
/// each: a shared deadline, so a machine with many volumes wedging at once
/// cannot stretch teardown past what [`SUPERVISOR_JOIN_WAIT`] covers.
const PENDING_DRAIN_WAIT: Duration = Duration::from_secs(3);

/// The longest letting go of a volume takes, and so [`Fleet::stop_all`] for
/// all of them: a pending start's drain, then its tails' teardown, whose last
/// poll can end a [`TEARDOWN_POLL`] past its deadline.
const RELEASE_MAX: Duration = PENDING_DRAIN_WAIT
    .saturating_add(TEARDOWN_WAIT)
    .saturating_add(TEARDOWN_POLL);

/// Total time [`Supervisor::shutdown`] waits for the supervision thread
/// itself. The thread sees the stop between steps (see [`Fleet::act_on`] and
/// [`Fleet::reconcile`]), so its legitimate worst case is the step under way,
/// one release, then [`Fleet::stop_all`]: two [`RELEASE_MAX`], here with
/// 3.5 s to spare, 20 s in all.
pub(crate) const SUPERVISOR_JOIN_WAIT: Duration = RELEASE_MAX
    .saturating_mul(2)
    .saturating_add(Duration::from_millis(3_500));

/// The supervisor thread body: run the scan loop, then stop every tail. The
/// scan loop is unwind-guarded because the tails were moved in here: a panic
/// that dropped their handles would detach every tail thread with no stop
/// flag set, leaving live index writers nobody could stop, join, or rescue,
/// while `Supervisor::shutdown` returned as if teardown had succeeded.
fn supervise(mut fleet: Fleet, stop: &StopFlag) {
    // AssertUnwindSafe: the closure touches only `fleet` (handles, plain
    // counters, and the registry's lock-guarded list), which stays
    // structurally valid wherever a panic lands; the worst carryover is a
    // half-updated budget on tails that are about to be stopped anyway.
    let scanning = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan_loop(&mut fleet, stop);
    }));
    if scanning.is_err() {
        // Do NOT stop the tails: they are healthy writers, and stopping
        // them would silently end tracking while every phase still says
        // Live and the query server keeps serving. Only supervision (stall
        // rescue, revival, volume discovery) is lost; park until shutdown so
        // teardown still stops and joins everything properly.
        // A removal posted meanwhile is dropped unanswered, so its callback
        // does not wait for what nobody can do.
        tracing::error!(
            "volume supervisor panicked; tails keep running unsupervised (no stuck-I/O rescue, revival, new volumes or safe removal) until shutdown"
        );
        let mut signals = stop.signals.lock();
        while !signals.stopped {
            signals.posted.clear();
            stop.wake.wait(&mut signals);
        }
    }
    fleet.stop_all();
}

/// Resolves one in-flight revival at teardown: cancel the worker's blocked
/// I/O, give it a moment to report, and take any tail it built so teardown
/// stops it with the rest. A worker that stays wedged is abandoned; dropping
/// its receiver makes its eventual send fail, and the worker then shuts down
/// anything it built, so nothing leaks.
fn drain_pending(pending: PendingRevival, mount: &str, deadline: Instant) -> Option<Started> {
    if let Some(io) = &pending.io {
        let _ = gozler_winfs::cancel_synchronous_io(io);
    }
    // The deadline is shared across every pending drain; once it passes,
    // this degrades to a try_recv so a fleet of wedged workers costs
    // teardown [`PENDING_DRAIN_WAIT`] in total, not each.
    let grace = deadline.saturating_duration_since(Instant::now());
    match pending.rx.recv_timeout(grace) {
        Ok(outcome) => {
            let _ = pending.worker.join();
            outcome.ok()
        }
        Err(_) => {
            tracing::warn!(
                volume = %mount,
                "a tail start is still blocked; abandoning it (it cleans up anything it builds)"
            );
            None
        }
    }
}

/// Scan every tail each interval, act on its pulse, and drop the ones that
/// need no more supervision; then bring the volumes in step with the machine.
/// Returns when the stop flag flips.
fn scan_loop(fleet: &mut Fleet, stop: &StopFlag) {
    let mut next_scan = Instant::now() + SCAN_INTERVAL;
    loop {
        let (settings_changed, posted) = {
            let mut signals = stop.signals.lock();
            while !signals.stopped
                && !signals.settings_changed
                && signals.posted.is_empty()
                && Instant::now() < next_scan
            {
                stop.wake.wait_until(&mut signals, next_scan);
            }
            if signals.stopped {
                return;
            }
            (
                std::mem::take(&mut signals.settings_changed),
                std::mem::take(&mut signals.posted),
            )
        };
        // A removal is acted on as soon as it is posted, between scans: the
        // removal it asks about waits on the answer.
        let Some(relist) = fleet.act_on(posted) else {
            return;
        };
        if relist || settings_changed {
            // Scanning now would cut short the grace a tail started here
            // gets before its first poll, so the next scan waits a full
            // interval.
            if settings_changed {
                fleet.apply_settings();
                if fleet.include.take_rebuild() {
                    fleet.rebuild_all();
                }
            } else {
                fleet.reconcile(fleet.enumerated.clone(), fleet.enumerated_at);
            }
            next_scan = Instant::now() + SCAN_INTERVAL;
        }
        if Instant::now() < next_scan {
            continue;
        }
        let now = awake_secs();
        let supervised = &mut fleet.supervised;
        let mut i = 0;
        while i < supervised.len() {
            if supervised[i].scan(now) {
                i += 1;
                continue;
            }
            // Given up on, or a snapshot: its thread already retired, so
            // this join is immediate.
            let done = supervised.swap_remove(i);
            retire(done.notification.into_iter().collect());
            if let Some(tail) = done.tail {
                tail.shutdown();
            }
        }
        fleet.expire_removing();
        // After the scan, so a volume found now gets its first poll a full
        // scan interval after its start, the grace `poll_revival` assumes.
        fleet.discover();
        crate::run::return_freed_memory();
        fleet.settle_memory();
        next_scan = Instant::now() + SCAN_INTERVAL;
    }
}

/// Stops every tail, rescuing wedged ones: flag them all first, then
/// repeatedly cancel blocked synchronous I/O until each thread exits. A
/// thread inside a pended IRP can never observe its stop flag, so a bare join
/// here would hang teardown forever. A thread whose IRP ignores every cancel
/// is abandoned with an error at the deadline rather than hanging shutdown;
/// process exit reclaims it.
fn stop_tails(mut tails: Vec<TailHandle>) {
    // Every flag first: a serial signal-and-join would leave the tails
    // behind a wedged one never even asked to stop.
    for t in &tails {
        t.signal_stop();
    }
    let deadline = Instant::now() + TEARDOWN_WAIT;
    let mut grace = true;
    loop {
        let mut i = 0;
        while i < tails.len() {
            if tails[i].is_finished() {
                tails.swap_remove(i).shutdown(); // exited: join is immediate
            } else {
                i += 1;
            }
        }
        if tails.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            break;
        }
        if !grace {
            // Still running after a grace poll means blocked in a syscall.
            // Aborting it lands the tail in its error path, which rechecks
            // the stop flag promptly. `Ok(false)` (not in a cancellable
            // wait right now) and errors are retried next round.
            for t in &tails {
                let _ = gozler_winfs::cancel_synchronous_io(&t.io_handle);
            }
        }
        grace = false;
        std::thread::sleep(TEARDOWN_POLL);
    }
    for t in tails {
        tracing::error!(
            volume = %t.mount,
            thread_id = t.io_handle.thread_id,
            "tail thread survived its stop flag and every I/O cancel; abandoning it to process exit"
        );
        drop(t);
    }
}

impl Supervised {
    /// A volume that has no tail yet, with its first start under way. The
    /// first start is not a revival, so it costs no budget.
    fn start(state: Arc<VolumeState>, signals: Arc<StopFlag>) -> Supervised {
        let mut supervised = Supervised {
            state,
            tail: None,
            notification: None,
            signals,
            revive_attempts: 0,
            beating_since: None,
            pending: None,
            last_failure: None,
        };
        supervised.launch();
        supervised
    }

    /// Every tail this volume holds or has in flight, resolving a pending
    /// start by `deadline` (see [`drain_pending`]), so the caller stops them
    /// together, and the removal notifications they registered.
    fn into_parts(self, deadline: Instant) -> (Vec<TailHandle>, Vec<DeviceNotification>) {
        let mut tails = Vec::new();
        let mut notifications = Vec::new();
        if let Some(pending) = self.pending
            && let Some(fresh) = drain_pending(pending, self.state.mount_prefix(), deadline)
        {
            tails.push(fresh.tail);
            notifications.extend(fresh.notification);
        }
        tails.extend(self.tail);
        notifications.extend(self.notification);
        (tails, notifications)
    }

    /// One scan of this volume. Returns false when supervision should end.
    fn scan(&mut self, now: u64) -> bool {
        if self.pending.is_some() {
            self.poll_revival();
            return true;
        }
        // No tail yet reads as a retired one: started while budget lasts.
        let pulse = self
            .tail
            .as_ref()
            .map_or(Pulse::Retired, |t| t.pulse.load());
        let phase = self.state.phase();
        if pulse == Pulse::Retired && phase == VolumePhase::Snapshot {
            // The tail built the index and found that the volume has no
            // journal and never will: the index is complete and there is
            // nothing to tail, so reviving it would only rebuild it again.
            if !self.state.take_owed_for_new_tail() {
                return false;
            }
            // Unless the Include settings changed or a rebuild was asked
            // for during the build, which applied the old settings.
            tracing::info!(
                volume = %self.state.mount_prefix(),
                "the Include settings changed or a rebuild was asked for; indexing the volume again"
            );
            if let Some(retired) = self.tail.take() {
                retired.shutdown();
            }
            retire(self.notification.take().into_iter().collect());
            *self = Supervised::start(self.state.clone(), self.signals.clone());
            return true;
        }
        // Sampled at scan granularity, which can only under-count health,
        // never fake it. The anchor is only consulted for a refund, so a
        // never-revived original skips the bookkeeping.
        if self.revive_attempts > 0 {
            let live = matches!(phase, VolumePhase::Live);
            self.beating_since =
                accrue_health(self.beating_since, pulse, live, now, Instant::now());
        }
        let proven_healthy = self
            .beating_since
            .is_some_and(|at| at.elapsed() >= HEALTHY_AFTER);
        match assess(pulse, now, self.revive_attempts, proven_healthy) {
            Action::Nothing => true,
            Action::ResetBudget => {
                tracing::debug!(
                    volume = %self.state.mount_prefix(),
                    "revived tail has stayed healthy; revival budget refunded"
                );
                self.revive_attempts = 0;
                self.beating_since = None;
                true
            }
            Action::CancelIo { stalled_secs } => {
                if let Some(tail) = &self.tail {
                    cancel_stuck_io(tail, stalled_secs);
                }
                true
            }
            Action::Revive => {
                self.launch_revival();
                true
            }
            Action::GiveUp => {
                self.give_up();
                false
            }
        }
    }

    /// Starts replacing a retired tail, or retries a start that failed:
    /// charge the attempt, then [`launch`](Self::launch). The attempt is
    /// charged up front: any failure leaves the retired tail (or none) in
    /// place, a later scan lands back in [`Action::Revive`], and the budget
    /// converts repeated failure into [`Action::GiveUp`] with at least a scan
    /// interval of backoff between tries.
    fn launch_revival(&mut self) {
        self.revive_attempts += 1;
        self.beating_since = None;
        self.state.tail_retired();
        tracing::warn!(
            volume = %self.state.mount_prefix(),
            attempt = self.revive_attempts,
            budget = MAX_REVIVES,
            "{}",
            if self.tail.is_some() {
                "tail thread exited; reviving it"
            } else {
                "the volume's tail did not start; retrying"
            }
        );
        self.launch();
    }

    /// Hands the blocking work of starting a tail (volume open, spawn) to a
    /// worker thread, which [`poll_revival`](Self::poll_revival) polls on
    /// later scans. The tail's first act is the full build.
    fn launch(&mut self) {
        let state = self.state.clone();
        let signals = self.signals.clone();
        let (io_tx, io_rx) = mpsc::sync_channel(1);
        // Capacity 0 (rendezvous) on purpose: a buffered channel would let
        // the worker's send "succeed" with nobody listening, right as
        // teardown's drain gives up, and the buffered TailHandle would then
        // be dropped un-stopped when the receiver drops. Rendezvous makes
        // that unrepresentable; the worker just parks in send until the next
        // poll or fails the send and cleans up itself.
        let (result_tx, result_rx) = mpsc::sync_channel(0);
        let spawned = std::thread::Builder::new()
            .name(format!("gozler-start-{}", self.state.mount_prefix()))
            .spawn(move || {
                // Duplicated ON the worker (the pseudo-handle is per-thread)
                // so the supervisor can cancel an open a sick device pends.
                let _ = io_tx.send(gozler_winfs::current_thread_io_handle());
                let outcome = bootstrap::open_volume(&state.guid)
                    .map_err(|e| std::io::Error::other(format!("{e:#}")))
                    .and_then(|handle| {
                        let notification = watch_removal(&handle, &state, signals);
                        let tail = tail::spawn(state.clone(), handle)?;
                        Ok(Started { tail, notification })
                    });
                // A volume with no index says why now, not when the next scan
                // collects this outcome. The revivals still follow.
                if let Err(e) = &outcome
                    && !state.is_built()
                {
                    state.fail(e.to_string());
                }
                if let Err(returned) = result_tx.send(outcome) {
                    // The supervisor stopped listening (teardown abandoned
                    // this worker). A tail built anyway must not run
                    // unowned; its thread already checks a fresh stop flag.
                    if let Ok(started) = returned.0 {
                        started.tail.shutdown();
                    }
                }
            });
        match spawned {
            Ok(worker) => {
                // The worker sends its handle before any blocking work, so
                // this recv is prompt.
                let io = io_rx.recv().ok().and_then(Result::ok);
                self.pending = Some(PendingRevival {
                    rx: result_rx,
                    io,
                    worker,
                    reported_blocked: false,
                });
            }
            Err(e) => {
                tracing::error!(
                    volume = %self.state.mount_prefix(),
                    error = %e,
                    "could not start a worker to start the tail; retrying next scan while budget lasts"
                );
            }
        }
    }

    /// One poll of an in-flight start. The first poll happens a full scan
    /// interval after launch, which is the grace a legitimate spin-up gets;
    /// a worker still silent after that is presumed blocked in the open and
    /// has its I/O cancelled each scan until it reports.
    fn poll_revival(&mut self) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        match pending.rx.try_recv() {
            Ok(outcome) => {
                let pending = self.pending.take().expect("pending checked above");
                // Reported means the worker is past its send; this join is
                // immediate.
                let _ = pending.worker.join();
                match outcome {
                    Ok(Started { tail, notification }) => {
                        tracing::info!(volume = %tail.mount, "tail started");
                        // The old thread already retired, so this join is
                        // immediate; shutting it down (not just dropping
                        // it) reaps the thread.
                        if let Some(old) = self.tail.replace(tail) {
                            old.shutdown();
                        }
                        retire(
                            std::mem::replace(&mut self.notification, notification)
                                .into_iter()
                                .collect(),
                        );
                    }
                    Err(e) => {
                        tracing::error!(
                            volume = %self.state.mount_prefix(),
                            error = %e,
                            "starting the tail failed; retrying next scan while budget lasts"
                        );
                        self.last_failure = Some(e.to_string());
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                if !pending.reported_blocked {
                    tracing::warn!(
                        volume = %self.state.mount_prefix(),
                        "starting the tail is blocked opening the volume; cancelling its I/O"
                    );
                    pending.reported_blocked = true;
                }
                if let Some(io) = &pending.io {
                    let _ = gozler_winfs::cancel_synchronous_io(io);
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let pending = self.pending.take().expect("pending checked above");
                let _ = pending.worker.join();
                tracing::error!(
                    volume = %self.state.mount_prefix(),
                    "the worker starting the tail died without reporting; retrying next scan while budget lasts"
                );
            }
        }
    }

    /// The budget is spent: say so once, loudly, and stop supervising.
    fn give_up(&self) {
        tracing::error!(
            volume = %self.state.mount_prefix(),
            attempts = self.revive_attempts,
            "the volume's tail keeps failing; giving up until the service restarts, the Include settings change or a rebuild is asked for"
        );
        self.state
            .give_up(self.last_failure.as_deref(), self.revive_attempts);
    }
}

/// Cancels the blocked synchronous I/O of a presumed-wedged tail. The
/// aborted call returns `ERROR_OPERATION_ABORTED` to the tail loop, whose
/// ordinary retry path (backoff, Offline past the degrade window, recovery
/// on success) takes over. Repeats every scan while the stall persists, so
/// an IRP that ignores one cancel gets another.
fn cancel_stuck_io(tail: &TailHandle, stalled_secs: u64) {
    tracing::error!(
        volume = %tail.mount,
        stalled_secs,
        thread_id = tail.io_handle.thread_id,
        "tail thread heartbeat stalled; cancelling its blocked synchronous I/O"
    );
    match gozler_winfs::cancel_synchronous_io(&tail.io_handle) {
        Ok(true) => {
            tracing::warn!(volume = %tail.mount, "stuck journal I/O cancelled; tail will retry")
        }
        Ok(false) => {
            tracing::warn!(volume = %tail.mount, "tail stalled but not in a cancellable wait")
        }
        Err(e) => {
            tracing::error!(volume = %tail.mount, error = %e, "cancelling stuck I/O failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume_state::Indexed;
    use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};

    const NOW: u64 = 1_752_800_000;
    fn beat_ago(secs: u64) -> Pulse {
        Pulse::Beat(NOW - secs)
    }
    fn busy_for(secs: u64) -> Pulse {
        Pulse::Busy(NOW - secs)
    }

    /// The decision table, exhaustively: each pulse state maps to exactly one
    /// family of actions, and Retired never reaches CancelIo.
    #[test]
    fn assess_decides_by_pulse_state() {
        assert_eq!(assess(beat_ago(0), NOW, 0, false), Action::Nothing);
        // Left alone even at the edge of the stall window.
        let edge = BEAT_STALL.as_secs() - 1;
        assert_eq!(assess(beat_ago(edge), NOW, 0, false), Action::Nothing);
        let past = BEAT_STALL.as_secs();
        assert_eq!(
            assess(beat_ago(past), NOW, 0, false),
            Action::CancelIo { stalled_secs: past }
        );
        // Busy is exempt where a beat would already have been shot...
        assert_eq!(assess(busy_for(past), NOW, 0, false), Action::Nothing);
        // ...but not forever: a wedged rebuild is still a wedge.
        let long = BUSY_STALL.as_secs();
        assert_eq!(
            assess(busy_for(long), NOW, 0, false),
            Action::CancelIo { stalled_secs: long }
        );
        // Retired is never a cancel target, however long ago it happened:
        // it is revived while budget lasts and given up on after.
        assert_eq!(assess(Pulse::Retired, NOW, 0, false), Action::Revive);
        assert_eq!(
            assess(Pulse::Retired, NOW, MAX_REVIVES - 1, false),
            Action::Revive
        );
        assert_eq!(
            assess(Pulse::Retired, NOW, MAX_REVIVES, false),
            Action::GiveUp
        );
    }

    /// The budget refund: only a beating revived tail that has proven itself
    /// gets its history erased. An original (no revivals) has nothing to
    /// refund, an unproven revival keeps its count, and a busy or stalled
    /// revival proves nothing.
    #[test]
    fn budget_refund_requires_a_proven_healthy_beat() {
        assert_eq!(assess(beat_ago(0), NOW, 1, true), Action::ResetBudget);
        assert_eq!(assess(beat_ago(0), NOW, 0, true), Action::Nothing);
        assert_eq!(assess(beat_ago(0), NOW, 1, false), Action::Nothing);
        assert_eq!(assess(busy_for(0), NOW, 1, true), Action::Nothing);
        // A stalled revived tail is a wedge first; the refund never masks it.
        let past = BEAT_STALL.as_secs();
        assert_eq!(
            assess(beat_ago(past), NOW, 1, true),
            Action::CancelIo { stalled_secs: past }
        );
    }

    /// Only a fresh `Beat` observed while the volume is `Live` starts or
    /// extends the run (see [`accrue_health`]).
    #[test]
    fn health_accrues_only_on_fresh_live_beats() {
        let t0 = Instant::now();
        // A fresh live beat starts the run and a later one preserves the
        // anchor.
        let started = accrue_health(None, beat_ago(0), true, NOW, t0);
        assert_eq!(started, Some(t0));
        assert_eq!(
            accrue_health(started, beat_ago(0), true, NOW, Instant::now()),
            Some(t0)
        );
        // The same beat with the volume not Live breaks the run.
        assert_eq!(accrue_health(started, beat_ago(0), false, NOW, t0), None);
        // A stale beat breaks it even while Live: six healthy minutes then
        // a wedge under the stall threshold must not mature into a refund,
        // so the frozen stamp cannot carry the run.
        let stale = BEAT_FRESH.as_secs();
        assert_eq!(accrue_health(started, beat_ago(stale), true, NOW, t0), None);
        // Busy and Retired break it regardless of phase.
        assert_eq!(accrue_health(started, busy_for(0), true, NOW, t0), None);
        assert_eq!(accrue_health(started, Pulse::Retired, true, NOW, t0), None);
    }

    /// Only a volume missing from the list leaves the index. An indexed volume
    /// whose filesystem query fails once classifies as not indexable; building
    /// the set from the indexable volumes alone would drop it and rebuild its
    /// whole index on the next scan. A volume gozler skips is not added.
    #[test]
    fn only_a_volume_that_is_no_longer_listed_leaves_the_index() {
        let indexed = r"\\?\Volume{11111111-0000-0000-0000-000000000000}\";
        let usb_stick = r"\\?\Volume{22222222-0000-0000-0000-000000000000}\";
        let volumes = Arc::new(VolumeRegistry::default());
        let defaults = IndexSettings::default();
        volumes.add(Arc::new(VolumeState::new(
            indexed.into(),
            vec![r"E:\".into()],
            bootstrap::Filesystem::Ntfs,
            Arc::new(defaults.rules_for(indexed)),
        )));
        let mut fleet = Fleet::new(
            volumes.clone(),
            Arc::new(Include::new(defaults, None, Box::new(|| {}))),
            stop_flag(),
        );
        let listed = |guid: &str, is_fixed, filesystem: Option<&str>| VolumeInfo {
            guid_path: guid.into(),
            mounts: None,
            is_fixed,
            filesystem: filesystem.map(Into::into),
            answered: true,
        };
        let guids =
            || -> Vec<String> { volumes.current().iter().map(|v| v.guid.clone()).collect() };

        fleet.reconcile(
            vec![
                listed(indexed, true, None),
                listed(usb_stick, false, Some("FAT32")),
            ],
            Instant::now(),
        );
        assert_eq!(guids(), [indexed]);

        fleet.reconcile(Vec::new(), Instant::now());
        assert!(guids().is_empty(), "a volume that is gone leaves the index");
    }

    /// Each full path prints with the mount the volume had when it was
    /// indexed, so a drive that gets another letter must be indexed again, or
    /// its results open nothing until the service restarts. A listing that
    /// could not read the mounts, and a mount folder that comes and goes,
    /// must cost no rebuild.
    #[test]
    fn a_volume_with_a_new_drive_letter_is_indexed_again() {
        let disk = r"\\?\Volume{55555555-0000-0000-0000-000000000000}\";
        let volumes = Arc::new(VolumeRegistry::default());
        let mut fleet = Fleet::new(
            volumes.clone(),
            Arc::new(Include::new(
                IndexSettings::default(),
                None,
                Box::new(|| {}),
            )),
            stop_flag(),
        );
        let mut mounts_after = |mounts: Option<&[&str]>| {
            let listed = VolumeInfo {
                guid_path: disk.into(),
                mounts: mounts.map(|mounts| mounts.iter().map(|m| m.to_string()).collect()),
                is_fixed: true,
                filesystem: Some("NTFS".into()),
                answered: true,
            };
            fleet.reconcile(vec![listed], Instant::now());
            (volumes.current().iter())
                .map(|v| v.mounts.clone())
                .collect::<Vec<_>>()
        };

        assert_eq!(mounts_after(Some(&[r"E:\"])), [[r"E:\"]]);
        assert_eq!(mounts_after(None), [[r"E:\"]]);
        assert_eq!(mounts_after(Some(&[r"E:\", r"C:\mnt\"])), [[r"E:\"]]);
        assert_eq!(mounts_after(Some(&[r"F:\"])), [[r"F:\"]]);
        assert!(mounts_after(Some(&[])).is_empty());
    }

    /// A search that leaves out a drive whose disk does not answer would say
    /// that it is complete, and a script would take a missing file for one
    /// that does not exist.
    #[test]
    fn a_volume_whose_disk_does_not_answer_keeps_results_incomplete_until_it_does() {
        let disk = r"\\?\Volume{66666666-0000-0000-0000-000000000000}\";
        let volumes = Arc::new(VolumeRegistry::default());
        let mut fleet = Fleet::new(
            volumes.clone(),
            Arc::new(Include::new(
                IndexSettings::default(),
                None,
                Box::new(|| {}),
            )),
            stop_flag(),
        );
        let mut phases_after = |filesystem: Option<&str>, answered| {
            let listed = VolumeInfo {
                guid_path: disk.into(),
                mounts: Some(vec![r"D:\".into()]),
                is_fixed: true,
                filesystem: filesystem.map(Into::into),
                answered,
            };
            fleet.reconcile(vec![listed], Instant::now());
            fleet.rebuild_all();
            (volumes.current().iter())
                .map(|v| {
                    (
                        v.mount_prefix().to_owned(),
                        !v.answered && v.phase() == VolumePhase::Bootstrapping,
                    )
                })
                .collect::<Vec<_>>()
        };

        let waits = [(r"D:\".to_owned(), true)];
        assert_eq!(phases_after(None, false), waits);
        assert_eq!(phases_after(None, false), waits);
        assert!(phases_after(Some("exFAT"), true).is_empty());
        assert_eq!(phases_after(None, false), waits);
        let found = phases_after(Some("NTFS"), true);
        assert_eq!(found.len(), 1);
        assert!(volumes.current()[0].answered);
    }

    fn stop_flag() -> Arc<StopFlag> {
        Arc::new(StopFlag {
            signals: Mutex::new(Signals::default()),
            wake: Condvar::new(),
        })
    }

    /// Windows refuses to remove a disk while gozlerd holds its volume open.
    /// A removal query lets go of the volume and keeps it out of discovery
    /// until Windows says how the removal ended: a removal that failed
    /// indexes the disk again, and a disk removed stays out even of a
    /// listing begun before the removal.
    #[test]
    fn a_removal_lets_go_of_the_volume_until_it_ends() {
        let disk = r"\\?\Volume{44444444-0000-0000-0000-000000000000}\";
        let defaults = IndexSettings::default();
        let volumes = Arc::new(VolumeRegistry::default());
        let mut fleet = Fleet::new(
            volumes.clone(),
            Arc::new(Include::new(defaults, None, Box::new(|| {}))),
            stop_flag(),
        );
        let listing = vec![VolumeInfo {
            guid_path: disk.into(),
            mounts: Some(vec![r"X:\".into()]),
            is_fixed: true,
            filesystem: Some("NTFS".into()),
            answered: true,
        }];
        let indexed = || volumes.current().iter().any(|v| v.guid == disk);
        let removal = |event| Removal {
            guid: disk.into(),
            event,
        };
        let before = Instant::now();
        fleet.reconcile(listing.clone(), before);
        assert!(indexed());

        assert!(!fleet.on_removal(removal(DeviceEvent::QueryRemove)));
        assert!(
            !indexed(),
            "the volume is let go of before the query is answered"
        );
        fleet.reconcile(listing.clone(), Instant::now());
        assert!(!indexed(), "a disk being removed is not found again");

        assert!(fleet.on_removal(removal(DeviceEvent::QueryRemoveFailed)));
        fleet.reconcile(listing.clone(), Instant::now());
        assert!(indexed(), "a removal that failed indexes the disk again");

        assert!(!fleet.on_removal(removal(DeviceEvent::QueryRemove)));
        assert!(!fleet.on_removal(removal(DeviceEvent::Removed)));
        fleet.reconcile(listing, before);
        assert!(
            !indexed(),
            "a listing begun before the removal still names it"
        );
    }

    /// Only a tail applies changed Include rules, so a volume that has none,
    /// a snapshot or one given up on, must get one; otherwise searches keep
    /// finding what the new settings leave out until the daemon restarts.
    #[test]
    fn changed_include_settings_start_a_tail_for_a_volume_without_one() {
        let snapshot = r"\\?\Volume{33333333-0000-0000-0000-000000000000}\";
        let defaults = IndexSettings::default();
        let volumes = Arc::new(VolumeRegistry::default());
        volumes.add(Arc::new(VolumeState::new(
            snapshot.into(),
            vec![r"S:\".into()],
            bootstrap::Filesystem::Ntfs,
            Arc::new(defaults.rules_for(snapshot)),
        )));
        let changed = IndexSettings {
            exclude_hidden: true,
            ..defaults
        };
        let mut fleet = Fleet::new(
            volumes,
            Arc::new(Include::new(changed, None, Box::new(|| {}))),
            stop_flag(),
        );
        fleet.enumerated = vec![VolumeInfo {
            guid_path: snapshot.into(),
            mounts: Some(vec![r"S:\".into()]),
            is_fixed: true,
            filesystem: Some("NTFS".into()),
            answered: true,
        }];

        fleet.apply_settings();
        let guids: Vec<_> = fleet.supervised.iter().map(|s| &s.state.guid).collect();
        assert_eq!(guids, [snapshot]);
    }

    /// A snapshot volume has no tail to rebuild it, so a rebuild asked for
    /// must start one, or the index the administrator no longer trusts
    /// stays until the daemon restarts.
    #[test]
    fn a_rebuild_starts_a_tail_for_a_volume_without_one() {
        let indexed = Indexed {
            index: VolumeIndex::new(NTFS_ROOT_FRN),
            metadata_pending: false,
            journal_max_bytes: None,
            built: true,
        };
        let state = Arc::new(VolumeState::in_state(
            r"S:\",
            indexed,
            VolumePhase::Snapshot,
        ));
        let volumes = Arc::new(VolumeRegistry::default());
        volumes.add(state.clone());
        let mut fleet = Fleet::new(
            volumes,
            Arc::new(Include::new(
                IndexSettings::default(),
                None,
                Box::new(|| {}),
            )),
            stop_flag(),
        );

        fleet.rebuild_all();
        let guids: Vec<_> = fleet.supervised.iter().map(|s| &s.state.guid).collect();
        assert_eq!(guids, [&state.guid]);
        assert!(!state.phase().is_complete(), "{:?}", state.phase());
    }

    /// A stamp newer than the scan's clock reading (a tail that beat after
    /// the scan read the clock) must read as "not stalled", never as a huge
    /// stall that shoots a healthy tail.
    #[test]
    fn a_stamp_newer_than_now_never_cancels() {
        assert_eq!(
            assess(Pulse::Beat(NOW + 600), NOW, 0, false),
            Action::Nothing
        );
        assert_eq!(
            assess(Pulse::Busy(NOW + 600), NOW, 0, false),
            Action::Nothing
        );
    }

    /// Pins the couplings between the timing constants that their docs state.
    #[test]
    fn beat_stall_tolerates_a_full_backoff_sleep() {
        assert!(
            BEAT_STALL >= tail::RETRY_BACKOFF_MAX + SCAN_INTERVAL + SCAN_INTERVAL,
            "a tail sleeping out RETRY_BACKOFF_MAX must never look stalled"
        );
        assert!(BUSY_STALL > BEAT_STALL);
        assert!(BEAT_FRESH >= SCAN_INTERVAL);
        assert!(BEAT_FRESH < BEAT_STALL);
        // A removal query outwaits one release.
        assert!(RELEASE_WAIT > RELEASE_MAX);
    }
}
