//! Shared, thread-safe per-volume state.
//!
//! The raw volume handle is NOT stored here (it is `Send` but not `Sync`): it
//! is moved into the tail thread, so `VolumeState` stays `Sync` and can be
//! shared across the tokio runtime via `Arc`.
//!
//! A volume has two `parking_lot::RwLock`s. One holds [`Indexed`], the index
//! and the facts of the build that made it: the tail takes its write lock for
//! micro-batches of journal updates, and pipe-server requests take read locks.
//! The other holds the phase. The rules:
//!
//! - The index lock is taken before the phase lock, and nothing holds the
//!   phase lock while it takes the index lock.
//! - A request that holds several volumes' index locks at once, as each page
//!   of a reply does, takes them in [`VolumeSet`] order. A `parking_lot`
//!   reader waits behind a waiting writer, so two requests that took them in
//!   different orders could each wait for the other's volume.
//! - A phase change never takes the index lock, because a `parking_lot` writer
//!   that waits behind a long export blocks every new reader. A build installs
//!   its index and releases the lock before it sets the phase, and
//!   [`VolumeState::begin_build`] reads the index the same way, before it
//!   sets the phase.
//! - Build facts change only with the index, in [`Building::finish`].
//! - Only the tail thread takes an upgradable read, through
//!   [`SharedIndex::replace`] (a compaction, and the room a journal batch
//!   needs), because an upgradable read queues behind another.
//!
//! [`VolumeState::read`] reads the phase while it holds the index, and that
//! phase describes that index: an index is swapped only while the phase is
//! `Bootstrapping` or `Rescanning`, and the phase after the build is set after
//! the swap.
//!
//! The phase changes only through the methods of [`VolumeState`], each an
//! event in one table, [`next`], so no caller can set a phase the table does
//! not lead to. Two writers hand the phase over: the tail writes it while it
//! runs, and the supervisor writes it only after the tail's pulse reads
//! `Retired`, or when no tail ever started, and never while a start is
//! pending. So the phase a writer last saw is the phase it moves from.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gozler_core::include::VolumeRules;
use gozler_core::index::settle::SharedIndex;
use gozler_core::index::writes::Writes;
use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
use gozler_core::scope::VolumeMounts;
use gozler_core::types::{IndexProgress, VolumePhase};
use parking_lot::{
    Condvar, MappedRwLockReadGuard, MappedRwLockWriteGuard, Mutex, RwLock, RwLockReadGuard,
    RwLockUpgradableReadGuard, RwLockWriteGuard,
};

use crate::bootstrap::{BuiltIndex, Filesystem, JournalSetup};

/// Live state for one indexed volume, shared between its tail thread and the
/// query server.
pub(crate) struct VolumeState {
    pub guid: String,
    pub mounts: Vec<String>,
    pub filesystem: Filesystem,
    /// `false` for [`Self::unanswered`].
    pub answered: bool,
    indexed: RwLock<Indexed>,
    phase: RwLock<Phase>,
    /// The Include rules a build of the volume applies, and what the index
    /// owes since the last build began or the tail last took it. Never held
    /// with another lock.
    rules: Mutex<Rules>,
    proofs: Proofs,
}

/// The requests that need an index with every change made before they asked,
/// and the tail's answers. The journal says nothing of a change that the tail
/// has not read yet, so a volume that is `Live` can still lag behind its disk.
#[derive(Default)]
struct Proofs {
    /// Never held with another lock.
    turns: Mutex<Turns>,
    changed: Condvar,
}

#[derive(Default)]
struct Turns {
    /// The last ticket a request took.
    asked: u64,
    /// The last ticket the tail answered, which answers every earlier one.
    answered: u64,
    /// The answer: the instance of the index that then held every name of its
    /// volume, `None` when it could lack one.
    proven: Option<u64>,
}

struct Phase {
    value: VolumePhase,
    progress: Option<IndexProgress>,
}

struct Rules {
    rules: Arc<VolumeRules>,
    next: Owed,
    /// What a new tail was started to build the volume for, and no build
    /// has begun since: `Owed::Rules` means the index follows older rules.
    unbuilt: Owed,
}

/// What a volume's index owes beyond the journal's changes, each owing more
/// than the one before, because a build applies the rules too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Owed {
    Nothing,
    /// Include rules that the index does not apply yet.
    Rules,
    /// A build, which an administrator asked for.
    Build,
}

/// An index and the facts of the build that made it, installed together.
pub(crate) struct Indexed {
    pub index: VolumeIndex,
    /// The build could not read all of the volume, so some names, sizes and
    /// dates are missing.
    pub metadata_pending: bool,
    /// Maximum size of the volume's USN journal as of the build, `None`
    /// without a journal. Surfaced by `--status` because the journal's size
    /// bounds how many changes can wait, while a build runs or the tail is
    /// held up, before the volume is built again.
    pub journal_max_bytes: Option<u64>,
    /// A finished build made this index, so the volume's next build is a
    /// rebuild. Only the empty index of a volume never indexed lacks it.
    pub built: bool,
}

thread_local! {
    /// How long this thread has waited for index locks in
    /// [`VolumeState::read`] since [`take_lock_wait`] last took it.
    static LOCK_WAIT: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// How long this thread waited for index locks in [`VolumeState::read`]
/// since the last call, which the server logs for a slow request.
pub(crate) fn take_lock_wait() -> Duration {
    LOCK_WAIT.with(|wait| wait.replace(Duration::ZERO))
}

/// One volume as a request reads it: the index held, and the phase read while
/// it was held.
pub(crate) struct VolumeRead<'a> {
    indexed: RwLockReadGuard<'a, Indexed>,
    phase: VolumePhase,
    pub progress: Option<IndexProgress>,
}

impl VolumeRead<'_> {
    pub(crate) fn index(&self) -> &VolumeIndex {
        &self.indexed.index
    }

    pub(crate) fn phase(&self) -> &VolumePhase {
        &self.phase
    }

    pub(crate) fn metadata_pending(&self) -> bool {
        self.indexed.metadata_pending
    }

    pub(crate) fn journal_max_bytes(&self) -> Option<u64> {
        self.indexed.journal_max_bytes
    }

    /// [`VolumeIndex::unread_folder_count`], or 0 for the empty index of a
    /// volume never indexed, whose root has no descriptor only because no
    /// build has read it.
    pub(crate) fn unread_folders(&self) -> u64 {
        if self.indexed.built {
            self.indexed.index.unread_folder_count() as u64
        } else {
            0
        }
    }
}

/// A build of a volume's index under way, from [`VolumeState::begin_build`].
/// Dropping it without [`Building::finish`] leaves the old index and the
/// build's phase in place, as a build that failed or was stopped does.
#[must_use = "a build that is not finished leaves the volume Bootstrapping or Rescanning"]
pub(crate) struct Building<'a> {
    state: &'a VolumeState,
    first: bool,
}

impl Building<'_> {
    pub(crate) fn report(&self, progress: IndexProgress) {
        self.state.phase.write().progress = Some(progress);
    }

    /// Whether this is the volume's first build rather than a rebuild.
    pub(crate) fn is_first(&self) -> bool {
        self.first
    }

    /// Installs `built` with its build facts, then sets the phase that
    /// `journal` leads to. The new index takes the old one's folders copied
    /// into themselves and limits crossed, and numbers its own from the
    /// service's counter.
    /// With a journal, it also takes the old one's writes, counted from
    /// `since`, when the build took its journal cursor; without one, it
    /// counts none.
    pub(crate) fn finish(self, built: BuiltIndex, journal: &JournalSetup, since: i64) {
        let metadata_pending = built.metadata_pending();
        let mut index = built.index;
        let writes = match journal {
            // Without a journal nothing counts writes, so a build that ends
            // without one drops the values.
            JournalSetup::Active(_) => Some(Writes::for_entries(index.len())),
            JournalSetup::Refused | JournalSetup::Unavailable => None,
        };
        let mut indexed = self.state.indexed.write();
        std::mem::swap(index.repeats_mut(), indexed.index.repeats_mut());
        index.repeats_mut().number_from(&crate::wear::NUMBERS);
        std::mem::swap(index.alarms_mut(), indexed.index.alarms_mut());
        index.alarms_mut().number_from(&crate::wear::NUMBERS);
        if let Some(mut writes) = writes {
            writes.keep(indexed.index.writes_mut(), since);
            *index.writes_mut() = writes;
        }
        let old = std::mem::replace(
            &mut *indexed,
            Indexed {
                index,
                metadata_pending,
                journal_max_bytes: match journal {
                    JournalSetup::Active(c) => Some(c.maximum_size),
                    JournalSetup::Refused | JournalSetup::Unavailable => None,
                },
                built: true,
            },
        );
        drop(indexed);
        self.state.apply(Event::Built(journal));
        // Freed after the lock, because freeing returns each block of the
        // index's pages to Windows, and searches would wait for that.
        drop(old);
    }
}

impl VolumeState {
    /// A volume that is not indexed yet: an empty index of the filesystem's
    /// ID width, phase `Bootstrapping`. The first build replaces the index
    /// with one rooted at the volume's own root; until then the root, whose
    /// ID nothing reads, is the NTFS one.
    pub(crate) fn new(
        guid: String,
        mounts: Vec<String>,
        filesystem: Filesystem,
        rules: Arc<VolumeRules>,
    ) -> Self {
        Self {
            guid,
            mounts,
            filesystem,
            answered: true,
            indexed: RwLock::new(Indexed {
                index: VolumeIndex::with_ids(
                    NTFS_ROOT_FRN,
                    filesystem.ids(),
                    crate::run::INDEX_PAGES,
                ),
                metadata_pending: false,
                journal_max_bytes: None,
                built: false,
            }),
            phase: RwLock::new(Phase {
                value: VolumePhase::Bootstrapping,
                progress: None,
            }),
            rules: Mutex::new(Rules {
                rules,
                next: Owed::Nothing,
                unbuilt: Owed::Nothing,
            }),
            proofs: Proofs::default(),
        }
    }

    /// A volume whose disk did not answer yet, so nobody knows whether it is
    /// one to index. It stays `Bootstrapping` with an empty index and never
    /// gets a tail, so a search that reaches it says that results may be
    /// missing, and the window asks again. The supervisor puts another in its
    /// place, or none, once the disk answers.
    pub(crate) fn unanswered(guid: String, mounts: Vec<String>, rules: Arc<VolumeRules>) -> Self {
        let mut state = Self::new(guid, mounts, Filesystem::Ntfs, rules);
        state.answered = false;
        state
    }

    /// Waits until the tail has applied every change made before this call,
    /// and returns the instance of the index that then holds every name of the
    /// volume. `None` when the index can lack a name, when no tail follows the
    /// volume, when the tail does not answer within `limit`, and once `stop`
    /// is set. The volume can change again at once, as it can while a program
    /// lists its folders.
    pub(crate) fn prove(&self, limit: Duration, stop: &AtomicBool) -> Option<u64> {
        /// How often the wait asks `stop`.
        const STOP_CHECK: Duration = Duration::from_millis(20);
        if self.phase() != VolumePhase::Live {
            return None;
        }
        let deadline = Instant::now() + limit;
        let mut turns = self.proofs.turns.lock();
        turns.asked += 1;
        let ticket = turns.asked;
        self.proofs.changed.notify_all();
        while turns.answered < ticket {
            let now = Instant::now();
            if now >= deadline || stop.load(Ordering::Relaxed) {
                return None;
            }
            let wait = STOP_CHECK.min(deadline - now);
            self.proofs.changed.wait_for(&mut turns, wait);
        }
        turns.proven
    }

    /// The last ticket of [`Self::prove`] that waits for an answer. The tail
    /// takes it before it asks the journal how far it reaches, so that end
    /// lies after every change the request means.
    pub(crate) fn proof_asked(&self) -> Option<u64> {
        let turns = self.proofs.turns.lock();
        (turns.asked > turns.answered).then_some(turns.asked)
    }

    /// Answers every request up to `ticket`, as [`Turns::proven`] says.
    pub(crate) fn answer_proof(&self, ticket: u64, proven: Option<u64>) {
        let mut turns = self.proofs.turns.lock();
        turns.answered = ticket;
        turns.proven = proven;
        self.proofs.changed.notify_all();
    }

    /// Waits for `time`, or until a request asks for a proof.
    pub(crate) fn idle(&self, time: Duration) {
        let mut turns = self.proofs.turns.lock();
        if turns.asked == turns.answered {
            self.proofs.changed.wait_for(&mut turns, time);
        }
    }

    /// The Include rules that a build of the volume applies.
    pub(crate) fn rules(&self) -> Arc<VolumeRules> {
        self.rules.lock().rules.clone()
    }

    /// Gives the volume new Include rules, which its tail applies at its next
    /// turn. Rules that keep and leave out the same entries as the current
    /// ones change nothing, so the tail does not check the index for them.
    pub(crate) fn set_rules(&self, rules: Arc<VolumeRules>) {
        let mut slot = self.rules.lock();
        if rules.adds_to(&slot.rules) || slot.rules.adds_to(&rules) {
            slot.rules = rules;
            slot.next = slot.next.max(Owed::Rules);
        }
    }

    /// Has the volume's tail rebuild its index at its next turn, with the
    /// rules set by then.
    pub(crate) fn request_build(&self) {
        self.rules.lock().next = Owed::Build;
    }

    /// What the index owes since the last call or the last build began.
    pub(crate) fn take_owed(&self) -> Owed {
        std::mem::replace(&mut self.rules.lock().next, Owed::Nothing)
    }

    /// Takes what the index owes since the last build began, for the build
    /// of a new tail, which a volume without a running tail needs: a
    /// snapshot, or one given up on. Until that build begins, the volume
    /// reads as not complete, because its index follows the old rules or is
    /// one an administrator no longer trusts. Call it only when no tail
    /// runs.
    pub(crate) fn take_owed_for_new_tail(&self) -> bool {
        {
            let mut slot = self.rules.lock();
            let owed = std::mem::replace(&mut slot.next, Owed::Nothing);
            if owed == Owed::Nothing {
                return false;
            }
            slot.unbuilt = owed;
        }
        self.apply(Event::BuildOwed);
        true
    }

    /// Where the volume is mounted.
    pub(crate) fn mounted(&self) -> VolumeMounts<'_> {
        VolumeMounts {
            mounts: &self.mounts,
            guid: &self.guid,
        }
    }

    /// The prefix full paths on this volume print with
    /// ([`VolumeMounts::display_prefix`]).
    pub(crate) fn mount_prefix(&self) -> &str {
        self.mounted().display_prefix()
    }

    /// The volume for a request: its index, build facts and phase, which
    /// describe each other (see the module doc). The wait for the index lock
    /// adds to this thread's [`take_lock_wait`].
    pub(crate) fn read(&self) -> VolumeRead<'_> {
        let asked = Instant::now();
        let indexed = self.indexed.read();
        LOCK_WAIT.with(|wait| wait.set(wait.get() + asked.elapsed()));
        let phase = self.phase.read();
        VolumeRead {
            indexed,
            phase: phase.value.clone(),
            progress: phase.progress,
        }
    }

    /// The index alone, for the tail and the supervisor. A reply to a client
    /// reads through [`read`](Self::read), so it reports the phase of the
    /// index that answered it.
    pub(crate) fn index(&self) -> MappedRwLockReadGuard<'_, VolumeIndex> {
        RwLockReadGuard::map(self.indexed.read(), |i| &i.index)
    }

    /// The index for the tail's journal batches. A build's facts change only
    /// with its index, in [`Building::finish`].
    pub(crate) fn index_mut(&self) -> MappedRwLockWriteGuard<'_, VolumeIndex> {
        RwLockWriteGuard::map(self.indexed.write(), |i| &mut i.index)
    }

    pub(crate) fn phase(&self) -> VolumePhase {
        self.phase.read().value.clone()
    }

    /// Compacts the name arenas or merges the name ranks, blocking queries
    /// only for the install.
    ///
    /// The expensive half copies every live name into fresh arenas (hundreds
    /// of MB on a large volume), or sorts the unranked names and merges them
    /// into the rank order, so it runs while queries keep reading
    /// ([`SharedIndex::replace`]). The exclusive lock covers only the column
    /// writes, and the old arenas are freed after it.
    pub(crate) fn compact_index(&self) {
        let started = Instant::now();
        let (planned, blocked) = (Cell::new(Duration::ZERO), Cell::new(Duration::ZERO));
        let compacted = self.replace(
            |index| {
                let plan = index.plan_compaction();
                planned.set(started.elapsed());
                plan
            },
            |index, plan| {
                let old = index.apply_compaction(plan);
                blocked.set(started.elapsed() - planned.get());
                old
            },
        );
        if !compacted {
            return; // raced with another compaction, or no longer worth it
        }

        // `blocked_ms` is the only part that stops queries; `planned_ms` runs
        // alongside them.
        tracing::debug!(
            volume = %self.mount_prefix(),
            planned_ms = planned.get().as_millis() as u64,
            blocked_ms = blocked.get().as_millis() as u64,
            "compacted the name store"
        );
    }

    /// The tail starts building the index. Read the rules for the build after
    /// this call: it marks the rules set so far as applied.
    pub(crate) fn begin_build(&self) -> Building<'_> {
        {
            let mut slot = self.rules.lock();
            slot.next = Owed::Nothing;
            slot.unbuilt = Owed::Nothing;
        }
        let first = !self.is_built();
        self.apply(Event::BuildStarted { first });
        Building { state: self, first }
    }

    /// Whether a build has ever installed an index for this volume.
    pub(crate) fn is_built(&self) -> bool {
        self.indexed.read().built
    }

    /// A rebuild waits for a journal that it cannot read yet, so the index
    /// no longer tracks the volume.
    pub(crate) fn journal_unavailable(&self) {
        self.apply(Event::JournalUnavailable);
    }

    /// The tail's journal reads have kept failing long enough that the index
    /// no longer tracks the volume.
    pub(crate) fn reads_keep_failing(&self) {
        self.apply(Event::ReadsKeepFailing);
    }

    /// The tail's journal reads answer again after
    /// [`reads_keep_failing`](Self::reads_keep_failing).
    pub(crate) fn reads_recovered(&self) {
        self.apply(Event::ReadsRecovered);
    }

    /// The tail stops for good, for `reason`.
    pub(crate) fn fail(&self, reason: String) {
        self.apply(Event::Failed(reason));
    }

    /// The supervisor is about to start a tail in place of one that retired
    /// or never started. Call it only after the tail's pulse reads `Retired`,
    /// or when no tail started.
    pub(crate) fn tail_retired(&self) {
        self.apply(Event::TailRetired);
    }

    /// The supervisor stops starting tails for this volume, after `attempts`
    /// revivals; `last_failure` is why the last start failed, if it did. Call
    /// it only after the tail's pulse reads `Retired`, or when no tail
    /// started.
    pub(crate) fn give_up(&self, last_failure: Option<&str>, attempts: u32) {
        let unbuilt = self.rules.lock().unbuilt;
        self.apply(Event::GaveUp {
            last_failure,
            attempts,
            unbuilt,
        });
    }

    /// Moves the phase as [`next`] says. A pair the table refuses is a bug in
    /// a caller, so the phase stays and the refusal is logged.
    fn apply(&self, event: Event<'_>) {
        let mut phase = self.phase.write();
        let to = next(&phase.value, &event);
        if to.is_none() {
            tracing::error!(
                volume = %self.mount_prefix(),
                phase = ?phase.value,
                ?event,
                "refused a phase change the volume's phase table does not allow"
            );
        }
        debug_assert!(to.is_some(), "{:?} refused {event:?}", phase.value);
        if let Some(to) = to {
            phase.value = to;
            if matches!(event, Event::BuildStarted { .. }) || !phase.value.is_indexing() {
                phase.progress = None;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn in_state(mount: &str, indexed: Indexed, phase: VolumePhase) -> Self {
        Self {
            guid: r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".to_string(),
            mounts: vec![mount.to_string()],
            filesystem: Filesystem::Ntfs,
            answered: true,
            indexed: RwLock::new(indexed),
            phase: RwLock::new(Phase {
                value: phase,
                progress: None,
            }),
            rules: Mutex::new(Rules {
                rules: Arc::new(gozler_core::include::IndexSettings::default().rules_for("")),
                next: Owed::Nothing,
                unbuilt: Owed::Nothing,
            }),
            proofs: Proofs::default(),
        }
    }
}

impl SharedIndex for VolumeState {
    fn read<R>(&self, f: impl FnOnce(&VolumeIndex) -> R) -> R {
        f(&self.index())
    }

    fn write<R>(&self, f: impl FnOnce(&mut VolumeIndex) -> R) -> R {
        f(&mut self.index_mut())
    }

    /// The upgradable read lets searches read while `plan` runs and keeps
    /// every writer out until it upgrades, so the plan cannot go stale.
    fn replace<P, O>(
        &self,
        plan: impl FnOnce(&VolumeIndex) -> Option<P>,
        install: impl FnOnce(&mut VolumeIndex, P) -> O,
    ) -> bool {
        let read = self.indexed.upgradable_read();
        let Some(new) = plan(&read.index) else {
            return false;
        };
        let mut indexed = RwLockUpgradableReadGuard::upgrade(read);
        let old = install(&mut indexed.index, new);
        drop(indexed);
        drop(old);
        true
    }
}

/// What happened to a volume, as [`next`] reads it.
#[derive(Debug)]
enum Event<'a> {
    BuildStarted {
        first: bool,
    },
    Built(&'a JournalSetup),
    JournalUnavailable,
    ReadsKeepFailing,
    ReadsRecovered,
    Failed(String),
    TailRetired,
    /// A new tail starts to build a volume that no tail ran, for changed
    /// Include rules or a rebuild asked for.
    BuildOwed,
    GaveUp {
        last_failure: Option<&'a str>,
        attempts: u32,
        /// What the tails were started to build, when none began the
        /// build.
        unbuilt: Owed,
    },
}

/// The phase `event` moves a volume in `phase` to, or `None` for a pair the
/// volume can never meet.
fn next(phase: &VolumePhase, event: &Event<'_>) -> Option<VolumePhase> {
    use VolumePhase::{Bootstrapping, Failed, Live, Offline, Rescanning, Snapshot};
    let to = match (phase, event) {
        (Offline, Event::ReadsRecovered) => Live,
        (Live, Event::ReadsKeepFailing) => Offline,
        // Only a built volume waits for its journal. A failed volume already
        // reads as incomplete, and keeps saying why.
        (Live | Offline, Event::JournalUnavailable) => Offline,
        (Failed { .. }, Event::JournalUnavailable) => phase.clone(),
        // A volume's first build keeps the phase `Bootstrapping`, so
        // `--status` tells a volume that was never indexed from one being
        // rebuilt. A volume whose first build failed is still never indexed.
        (Bootstrapping | Failed { .. }, Event::BuildStarted { first: true }) => Bootstrapping,
        (Live | Offline | Failed { .. }, Event::BuildStarted { first: false }) => Rescanning,
        (Bootstrapping | Rescanning, Event::Built(journal)) => match journal {
            JournalSetup::Active(_) => Live,
            // Snapshot, not Offline: nothing is wrong and nothing will change,
            // so the volume must not flag every result incomplete.
            JournalSetup::Refused => Snapshot,
            // Built, but with nothing to tail, so the volume is not tracking
            // and its results are flagged incomplete.
            JournalSetup::Unavailable => Offline,
        },
        // A volume never indexed fails again on each revival that cannot
        // open it, and says the latest reason.
        (Bootstrapping | Rescanning | Live | Offline | Failed { .. }, Event::Failed(reason)) => {
            Failed {
                reason: reason.clone(),
            }
        }
        // Every deliberate exit of a tail sets Failed or Offline first, so a
        // phase still claiming to track is the panic signature. It is
        // corrected before the revival starts, so a revival blocked on sick
        // hardware cannot extend a false Live indefinitely.
        (Live | Rescanning, Event::TailRetired) => Offline,
        (Bootstrapping | Offline | Failed { .. }, Event::TailRetired) => phase.clone(),
        // The index follows the old Include rules, or is one an
        // administrator no longer trusts, until the new tail's build begins,
        // so the results are flagged incomplete until then, as a built
        // volume that nothing tails. A volume never indexed or given up on
        // already reads as incomplete.
        (Snapshot, Event::BuildOwed) => Offline,
        (Bootstrapping | Failed { .. }, Event::BuildOwed) => phase.clone(),
        // The tail never started or never finished the first build. Without
        // Failed the volume would claim to be indexing forever.
        (Bootstrapping, Event::GaveUp { last_failure, .. }) => Failed {
            reason: format!(
                "never indexed: {}",
                last_failure.unwrap_or("its tail kept stopping")
            ),
        },
        // The last revived tail died while tracking, the panic signature, and
        // no revival follows to correct it.
        (Live | Rescanning, Event::GaveUp { .. }) => Failed {
            reason: "tail thread kept dying; live updates stopped".into(),
        },
        // The tails started for a build owed never built the volume, so its
        // index still follows the old Include settings, or is the one an
        // administrator asked to rebuild.
        (
            Offline,
            Event::GaveUp {
                last_failure,
                unbuilt: Owed::Rules,
                ..
            },
        ) => Failed {
            reason: format!(
                "the changed Include settings were not applied: {}",
                last_failure.unwrap_or("its tail kept stopping")
            ),
        },
        (
            Offline,
            Event::GaveUp {
                last_failure,
                unbuilt: Owed::Build,
                ..
            },
        ) => Failed {
            reason: format!(
                "the rebuild asked for did not run: {}",
                last_failure.unwrap_or("its tail kept stopping")
            ),
        },
        // Retrying has stopped, and a volume that is no longer retried is
        // Failed, not Offline.
        (Offline, Event::GaveUp { attempts, .. }) => Failed {
            reason: format!("live updates stopped and {attempts} revivals did not restart them"),
        },
        // The tail's own exit already set this reason, and logged it.
        (Failed { .. }, Event::GaveUp { .. }) => phase.clone(),
        _ => return None,
    };
    Some(to)
}

/// The indexed volumes at one moment. A request works on one of these from
/// start to end, so a volume that appears or goes meanwhile cannot change its
/// answer halfway.
pub(crate) type VolumeSet = Arc<Vec<Arc<VolumeState>>>;

/// The indexed volumes as they change: the supervisor adds a volume when it
/// appears and removes it when it goes, and every reader takes a
/// [`VolumeSet`] from [`VolumeRegistry::current`].
#[derive(Default)]
pub(crate) struct VolumeRegistry(RwLock<VolumeSet>);

impl VolumeRegistry {
    pub(crate) fn current(&self) -> VolumeSet {
        self.0.read().clone()
    }

    pub(crate) fn add(&self, volume: Arc<VolumeState>) {
        let mut set = self.0.write();
        let mut volumes = Vec::clone(&set);
        volumes.push(volume);
        *set = Arc::new(volumes);
    }

    pub(crate) fn remove(&self, guid: &str) {
        let mut set = self.0.write();
        let volumes: Vec<_> = set.iter().filter(|v| v.guid != guid).cloned().collect();
        *set = Arc::new(volumes);
    }
}

#[cfg(test)]
mod tests {
    use super::{Indexed, Owed, VolumeState};
    use crate::bootstrap::{BuiltIndex, Filesystem, JournalSetup};
    use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
    use gozler_core::types::{Frn, IndexProgress, VolumePhase};
    use gozler_core::usn::record::{ParsedUsnRecord, USN_REASON_FILE_CREATE};
    use gozler_winfs::JournalInfo;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    #[test]
    fn indexing_progress_belongs_to_the_build_not_the_published_index() {
        let state = VolumeState::new(
            "volume".into(),
            vec![r"C:\".into()],
            Filesystem::Ntfs,
            Arc::new(gozler_core::include::IndexSettings::default().rules_for("")),
        );
        let building = state.begin_build();
        building.report(IndexProgress::Scanning {
            entries: 12000,
            percent: Some(62),
        });
        let read = state.read();
        assert_eq!(read.index().len(), 2);
        assert_eq!(
            read.progress,
            Some(IndexProgress::Scanning {
                entries: 12000,
                percent: Some(62)
            })
        );
        drop(read);
        building.finish(built(1, false), &active_journal(), 0);
        assert_eq!(state.read().progress, None);
        let building = state.begin_build();
        assert_eq!(state.read().progress, None);
        building.report(IndexProgress::Preparing { entries: 2 });
        state.apply(super::Event::Failed("read failed".into()));
        assert_eq!(state.read().progress, None);
    }

    /// A finished build of an index holding the root and `files` files.
    fn built(files: u128, metadata_pending: bool) -> BuiltIndex {
        let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
        for frn in 100..100 + files {
            index.insert_enum(&ParsedUsnRecord {
                frn: Frn(frn),
                parent_frn: NTFS_ROOT_FRN,
                reason: USN_REASON_FILE_CREATE,
                attributes: 0,
                name: format!("{frn}.txt").into_bytes(),
                time: 0,
            });
        }
        if metadata_pending {
            index.record_size_pass_stopped();
        }
        BuiltIndex {
            index,
            read_secs: 0.0,
            enum_secs: None,
            descriptor_reads: 0,
        }
    }

    fn active_journal() -> JournalSetup {
        JournalSetup::Active(JournalInfo {
            journal_id: 1,
            first_usn: 0,
            next_usn: 0,
            lowest_valid_usn: 0,
            max_usn: i64::MAX,
            maximum_size: 32 << 20,
        })
    }

    /// A rebuild serves the old index with its own facts, flagged incomplete,
    /// until the new index installs with the new facts; a first build is not
    /// reported as a rebuild, and a build without a journal does not report
    /// complete.
    #[test]
    fn a_rebuild_serves_its_old_index_as_rescanning_until_it_installs() {
        let volume = VolumeState::new(
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".into(),
            vec![r"C:\".into()],
            Filesystem::Ntfs,
            Arc::new(gozler_core::include::IndexSettings::default().rules_for("")),
        );
        let first = volume.begin_build();
        assert!(first.is_first());
        assert_eq!(volume.read().phase(), &VolumePhase::Bootstrapping);
        let a = built(1, false);
        let a_len = a.index.len();
        first.finish(a, &active_journal(), 0);
        {
            let read = volume.read();
            assert_eq!(read.phase(), &VolumePhase::Live);
            assert_eq!(read.index().len(), a_len);
            assert_eq!(read.journal_max_bytes(), Some(32 << 20));
        }

        let rebuild = volume.begin_build();
        assert!(!rebuild.is_first());
        {
            let read = volume.read();
            assert_eq!(read.phase(), &VolumePhase::Rescanning);
            assert_eq!(read.index().len(), a_len);
            assert!(!read.metadata_pending());
            assert_eq!(read.journal_max_bytes(), Some(32 << 20));
        }
        let b = built(2, true);
        let b_len = b.index.len();
        assert_ne!(a_len, b_len);
        rebuild.finish(b, &JournalSetup::Unavailable, 0);
        let read = volume.read();
        assert_eq!(read.phase(), &VolumePhase::Offline);
        assert_eq!(read.index().len(), b_len);
        assert!(read.metadata_pending());
        assert_eq!(read.journal_max_bytes(), None);
    }

    /// A tail that died, by panic or otherwise, leaves no volume reading as
    /// tracking: while its revival is blocked on sick hardware, a volume still
    /// Live would report complete results it no longer keeps current. Once
    /// revivals stop, every volume is Failed: one never indexed must not claim
    /// to be indexing forever.
    #[test]
    fn a_dead_tail_leaves_no_volume_claiming_to_track() {
        for phase in [
            VolumePhase::Bootstrapping,
            VolumePhase::Live,
            VolumePhase::Rescanning,
            VolumePhase::Offline,
            VolumePhase::Failed { reason: "x".into() },
        ] {
            let in_phase = || {
                let indexed = Indexed {
                    index: VolumeIndex::new(NTFS_ROOT_FRN),
                    metadata_pending: false,
                    journal_max_bytes: None,
                    built: phase != VolumePhase::Bootstrapping,
                };
                VolumeState::in_state(r"C:\", indexed, phase.clone())
            };
            let volume = in_phase();
            volume.tail_retired();
            assert!(
                !matches!(volume.phase(), VolumePhase::Live | VolumePhase::Rescanning),
                "retired from {phase:?}: {:?}",
                volume.phase()
            );

            let volume = in_phase();
            volume.give_up(Some("open failed"), 3);
            let after = volume.phase();
            assert!(
                matches!(after, VolumePhase::Failed { .. }),
                "gave up from {phase:?}: {after:?}"
            );
            if phase == VolumePhase::Bootstrapping {
                assert!(
                    matches!(&after, VolumePhase::Failed { reason } if reason.starts_with("never indexed: open failed")),
                    "{after:?}"
                );
            }
        }
    }

    /// A snapshot volume given changed Include rules has no tail to apply
    /// them, and a build by a new tail must. Until that build begins, its
    /// index follows the old rules, so it must not read as complete, also
    /// while the new tail fails to start; giving up then says the settings
    /// were not applied.
    #[test]
    fn a_snapshot_with_unapplied_rules_reads_incomplete_until_its_build() {
        let snapshot = || {
            let indexed = Indexed {
                index: VolumeIndex::new(NTFS_ROOT_FRN),
                metadata_pending: false,
                journal_max_bytes: None,
                built: true,
            };
            let volume = VolumeState::in_state(r"D:\", indexed, VolumePhase::Snapshot);
            let settings = gozler_core::include::IndexSettings {
                exclude_hidden: true,
                ..Default::default()
            };
            volume.set_rules(Arc::new(settings.rules_for("")));
            volume
        };
        let volume = snapshot();
        assert!(volume.take_owed_for_new_tail());
        assert!(!volume.read().phase().is_complete());
        volume.tail_retired();
        assert!(!volume.phase().is_complete(), "a start that failed");
        volume.give_up(Some("open failed"), 3);
        assert_eq!(
            volume.phase(),
            VolumePhase::Failed {
                reason: "the changed Include settings were not applied: open failed".into()
            }
        );

        let volume = snapshot();
        assert!(volume.take_owed_for_new_tail());
        let rebuild = volume.begin_build();
        rebuild.finish(built(1, false), &JournalSetup::Refused, 0);
        assert_eq!(volume.phase(), VolumePhase::Snapshot);
        assert!(!volume.take_owed_for_new_tail(), "the build applied them");
    }

    /// A rules change and a rebuild that arrive together must cause one
    /// build, whichever comes first: a rules change after a rebuild that
    /// lowered what is owed to the rules would apply them in place and skip
    /// the rebuild that an administrator asked for.
    #[test]
    fn a_rebuild_and_a_rules_change_owe_one_build() {
        let indexed = Indexed {
            index: VolumeIndex::new(NTFS_ROOT_FRN),
            metadata_pending: false,
            journal_max_bytes: None,
            built: true,
        };
        let volume = VolumeState::in_state(r"D:\", indexed, VolumePhase::Live);
        let hidden = gozler_core::include::IndexSettings {
            exclude_hidden: true,
            ..Default::default()
        };
        volume.request_build();
        volume.set_rules(Arc::new(hidden.rules_for("")));
        assert_eq!(volume.take_owed(), Owed::Build);
        assert_eq!(volume.take_owed(), Owed::Nothing);

        volume.request_build();
        let _ = volume.begin_build();
        assert_eq!(volume.take_owed(), Owed::Nothing, "the build began");
    }

    /// The tail takes a ticket, reads the end of the journal and works up to
    /// it. A request that comes meanwhile can mean a later change, so that
    /// answer is not its answer.
    #[test]
    fn an_answer_is_not_for_a_request_that_came_after_the_tail_began() {
        let indexed = Indexed {
            index: VolumeIndex::new(NTFS_ROOT_FRN),
            metadata_pending: false,
            journal_max_bytes: None,
            built: true,
        };
        let volume = VolumeState::in_state(r"D:\", indexed, VolumePhase::Live);
        let never = AtomicBool::new(false);
        let prove = || volume.prove(Duration::from_secs(30), &never);
        let next_ticket = |after: Option<u64>| {
            loop {
                match volume.proof_asked() {
                    Some(ticket) if Some(ticket) != after => return ticket,
                    _ => std::thread::yield_now(),
                }
            }
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(prove);
            let ticket = next_ticket(None);
            let second = scope.spawn(prove);
            let later = next_ticket(Some(ticket));
            volume.answer_proof(ticket, Some(7));
            assert_eq!(first.join().expect("the first request ends"), Some(7));
            volume.answer_proof(later, None);
            assert_eq!(second.join().expect("the second request ends"), None);
        });
    }

    /// A volume whose first build failed was still never indexed, so the
    /// build its revived tail starts is a first build too, and `--status`
    /// calls the volume bootstrapping, not rescanning.
    #[test]
    fn a_revival_after_a_failed_first_build_still_bootstraps() {
        let volume = VolumeState::new(
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".into(),
            vec![r"C:\".into()],
            Filesystem::Ntfs,
            Arc::new(gozler_core::include::IndexSettings::default().rules_for("")),
        );
        let _ = volume.begin_build();
        volume.fail("x".into());
        volume.tail_retired();
        let revived = volume.begin_build();
        assert!(revived.is_first());
        assert_eq!(volume.phase(), VolumePhase::Bootstrapping);
    }
}
