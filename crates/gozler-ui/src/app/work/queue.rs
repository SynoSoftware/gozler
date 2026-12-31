//! Ordered access to Queue from the common work owner. The UI retains published
//! snapshots and reserves ids; only the session worker calls engine decisions.

use crate::core::file_operations::cost::Cost;
use crate::core::file_operations::retries::{Chosen, LocalDrives, Retrial};
use crate::core::file_operations::transfer::offered;
use crate::core::file_operations::{ExitCounts, Shift};
use crate::core::work::{INLINE_ITEMS, Replacement, Retirement, Waiting};
use crate::win::instance;
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task};
use gozler_client::CancelToken;
use gozler_fileops::{
    Comparison, Operation, OperationId, OrderRefused, Outcome, Queue, Request, ReservedId, Retry,
    SpeedSettings, State, Taken,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::time::Instant;

struct QueueStart {
    path: PathBuf,
    waker: OpenWaker,
}

pub(in crate::app) struct Work {
    loading: Task<QueueStart, Option<Ready>>,
    session: Option<Task<Session, ()>>,
    waker: OpenWaker,
}

impl Work {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            loading: Task::new(waker.clone(), Replacement::Cancel, restore_queue)
                .with_size(|_| INLINE_ITEMS + 1),
            session: Some(
                Task::new(
                    waker.clone(),
                    Replacement::Finish,
                    |session: Session, worker, _| session.run(worker),
                )
                .with_size(|_| INLINE_ITEMS + 1),
            ),
            waker: waker.for_message(crate::win::file_operations::QUEUE_CHANGED),
        }
    }

    /// The window took the queue's message ([`OpenWaker::woken`]).
    pub(in crate::app) fn woken(&self) {
        self.waker.woken();
    }

    pub(in crate::app) fn restore(&mut self, path: PathBuf) {
        self.loading.submit(
            QueueStart {
                path,
                waker: self.waker.clone(),
            },
            |_, new| new,
        );
    }

    pub(in crate::app) fn take(&mut self) -> Option<Ready> {
        self.loading.take().and_then(|(_, queue)| queue)
    }

    pub(in crate::app) fn adopt(&mut self, ready: Ready) -> Client {
        let (client, session) = ready.adopt();
        self.session
            .as_mut()
            .expect("the work owner remains open during queue adoption")
            .replace(session);
        client
    }

    pub(super) fn waiting(&self, now: Instant) -> Option<Waiting> {
        self.loading.waiting(now)
    }

    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.loading.tick(now).is_some()
    }

    pub(super) fn take_retired(&mut self) -> Retirement {
        let mut retired = self.loading.take_retired();
        if let Some(session) = &mut self.session {
            retired.append(session.take_retired());
        }
        retired
    }

    pub(super) fn close(
        &mut self,
    ) -> (Retirement, impl FnOnce(&OffThread) + Send + 'static + use<>) {
        self.loading.cancel();
        let mut retired = self.loading.close_delivery();
        retired.append(self.take_retired());
        let session = self.session.take();
        (retired, move |worker| {
            if let Some(session) = session {
                session.finish(worker);
            }
        })
    }
}

fn restore_queue(start: QueueStart, worker: &OffThread, cancel: &CancelToken) -> Option<Ready> {
    if cancel.is_cancelled() {
        return None;
    }
    Some(restore(start.path, start.waker, worker))
}

const BATCH: usize = 32;

#[derive(Clone, Copy)]
pub(in crate::app) enum CheckPurpose {
    Shift(Shift),
    Drag,
}

impl CheckPurpose {
    const COUNT: usize = Shift::ALL.len() + 1;

    fn index(self) -> usize {
        match self {
            Self::Shift(shift) => shift as usize,
            Self::Drag => Shift::ALL.len(),
        }
    }
}

#[derive(Clone, Copy)]
struct Check {
    serial: u64,
    revision: u64,
    id: OperationId,
    before: Option<OperationId>,
}

enum Command {
    Prepare(ReservedId, Request),
    SynchronizeTo(ReservedId, PathBuf, gozler_fileops::Destination, bool),
    Accept(ReservedId, Request),
    Resolve(OperationId, Request),
    Edit(OperationId),
    EndEdit(OperationId),
    Save(OperationId, Request, Option<Box<Cost>>),
    FailIntake(OperationId),
    Submit(OperationId),
    Synchronize(OperationId),
    Cancel(OperationId),
    Withdraw(OperationId),
    Release(OperationId),
    Remove(OperationId),
    Clear(Chosen),
    /// Without the files that a program still holds.
    Retry(Arc<Retrial>, HashSet<PathBuf>),
    Pause(OperationId, bool),
    Continue(OperationId),
    Dismiss(OperationId),
    Move(OperationId, Option<OperationId>),
    ReleaseComparison(Arc<Comparison>),
    Check(CheckPurpose),
    Refresh,
    Close(Sender<io::Result<()>>),
}

pub(in crate::app) enum Accepted {
    Resolved(OperationId, bool),
    /// The queue answered. One that is prepared again meanwhile was refused,
    /// and is submitted again.
    Submitted(OperationId),
    Moved(OperationId, bool),
    /// The queue holds the operation for Edit, whose dialog lists these
    /// entries; `None` when it can no longer be changed.
    Editing(OperationId, Option<Vec<PathBuf>>),
    /// Whether Edit's new request took the place of the old one, and its
    /// cost, which comes with the snapshot that has the request.
    Saved(OperationId, bool, Option<Box<Cost>>),
}

enum Reply {
    Accepted(Accepted),
    Created(OperationId),
    Synchronized(OperationId, bool),
    Checked(CheckPurpose, Check, Result<(), OrderRefused>),
}

struct Update {
    snapshot: Option<Arc<Snapshot>>,
    replies: Vec<Reply>,
}

struct Snapshot {
    operations: Arc<[Operation]>,
    by_id: HashMap<OperationId, usize>,
    taken: Arc<Taken>,
    exit: ExitCounts,
    local: Arc<LocalDrives>,
}

impl Snapshot {
    fn read(queue: &Queue, rights: &mut Rights) -> Self {
        // Taken precedes operations, matching its established observation contract.
        let taken = queue.taken();
        let operations: Arc<[Operation]> = queue.operations().into();
        let by_id = operations
            .iter()
            .enumerate()
            .map(|(at, operation)| (operation.id, at))
            .collect();
        Self {
            exit: ExitCounts::of(&operations),
            local: rights.local(&operations),
            operations,
            by_id,
            taken,
        }
    }
}

/// What Retry can do as administrator.
struct Rights {
    /// Windows can give the rights to a second process.
    available: bool,
    /// The lists that `local` is about.
    lists: Vec<Arc<Outcome>>,
    local: Arc<LocalDrives>,
}

impl Rights {
    fn new() -> Self {
        Self {
            available: instance::may_retry_as_administrator(),
            lists: Vec::new(),
            local: Arc::default(),
        }
    }

    /// The local drives with denied files. Asks Windows about each drive once
    /// for each change of the lists.
    fn local(&mut self, operations: &[Operation]) -> Arc<LocalDrives> {
        if self.available {
            let ended = || {
                (operations.iter()).filter_map(|operation| match &operation.state {
                    State::Ended(outcome) => Some((&*operation.request, outcome)),
                    _ => None,
                })
            };
            let is_known = ended().count() == self.lists.len()
                && (ended().zip(&self.lists)).all(|((_, new), old)| Arc::ptr_eq(new, old));
            if !is_known {
                self.lists = ended().map(|(_, outcome)| Arc::clone(outcome)).collect();
                let lists = ended().map(|(request, outcome)| (request, &**outcome));
                let is_local = |letter| matches!(gozler_winfs::mapped_share(letter), Ok(None));
                self.local = Arc::new(LocalDrives::of(lists, is_local));
            }
        }
        Arc::clone(&self.local)
    }
}

pub(in crate::app) struct Ready {
    seed: Seed,
    session: Session,
}

struct Seed {
    queue: Arc<ManuallyDrop<Queue>>,
    sender: Sender<Command>,
    refresh: Arc<AtomicBool>,
    checks: [SyncSender<Check>; CheckPurpose::COUNT],
    replies: Receiver<Update>,
    snapshot: Arc<Snapshot>,
    waker: OpenWaker,
}

pub(in crate::app) struct Session {
    // Dropping Queue joins native transfers and can remove partial output;
    // process exit must instead preserve that output for Continue.
    queue: Arc<ManuallyDrop<Queue>>,
    commands: Receiver<Command>,
    refresh: Arc<AtomicBool>,
    /// In the order of [`CheckPurpose::index`].
    checks: Vec<Receiver<Check>>,
    replies: SyncSender<Update>,
    waker: OpenWaker,
    rights: Rights,
}

pub(in crate::app) fn restore(path: PathBuf, waker: OpenWaker, _worker: &OffThread) -> Ready {
    let (sender, commands) = channel();
    let refresh = Arc::new(AtomicBool::new(false));
    let wake_sender = sender.clone();
    let wake_refresh = Arc::clone(&refresh);
    let queue = Arc::new(ManuallyDrop::new(Queue::new(path, move || {
        request_refresh(&wake_sender, &wake_refresh);
    })));
    queue.elevate_with(Box::new(super::elevated::start_retry));
    let mut rights = Rights::new();
    let snapshot = Arc::new(Snapshot::read(&queue, &mut rights));
    let (replies, incoming) = sync_channel(1);
    let mut asked = Vec::new();
    let checks = std::array::from_fn(|_| {
        let (check, read) = sync_channel(1);
        asked.push(read);
        check
    });
    Ready {
        seed: Seed {
            queue: Arc::clone(&queue),
            sender,
            refresh: Arc::clone(&refresh),
            checks,
            replies: incoming,
            snapshot,
            waker: waker.clone(),
        },
        session: Session {
            queue,
            commands,
            refresh,
            checks: asked,
            replies,
            waker,
            rights,
        },
    }
}

fn request_refresh(sender: &Sender<Command>, pending: &AtomicBool) {
    if !pending.swap(true, Ordering::AcqRel) {
        let _ = sender.send(Command::Refresh);
    }
}

impl Session {
    pub(in crate::app) fn run(mut self, _worker: &OffThread) {
        while let Ok(first) = self.commands.recv() {
            let mut command = first;
            let mut publish = false;
            let mut replies = Vec::new();
            for index in 0..BATCH {
                let refresh_snapshot =
                    !matches!(&command, Command::ReleaseComparison(_) | Command::Check(_));
                match command {
                    Command::Close(saved) => {
                        let result = self.queue.close().recv().unwrap_or_else(|_| {
                            Err(io::Error::other(
                                "the recovery writer ended without acknowledging",
                            ))
                        });
                        let _ = saved.send(result);
                        return;
                    }
                    Command::Prepare(id, request) => {
                        let created = id.id();
                        self.queue
                            .prepare_reserved(id, request, SpeedSettings::automatic());
                        replies.push(Reply::Created(created));
                    }
                    Command::Accept(id, request) => {
                        let created = id.id();
                        self.queue
                            .accept_reserved(id, request, SpeedSettings::automatic());
                        replies.push(Reply::Created(created));
                    }
                    Command::SynchronizeTo(id, source, destination, mirror) => {
                        let created = id.id();
                        self.queue.synchronize_reserved(
                            id,
                            source,
                            destination,
                            mirror,
                            SpeedSettings::automatic(),
                        );
                        replies.push(Reply::Created(created));
                    }
                    Command::Resolve(id, request) => {
                        let accepted = self.queue.resolve(id, request);
                        replies.push(Reply::Accepted(Accepted::Resolved(id, accepted)));
                    }
                    Command::Edit(id) => {
                        // The copy of a long list stays off the window's thread.
                        let entries = (self.queue.edit(id).ok())
                            .and_then(|()| self.queue.operation(id))
                            .map(|operation| offered(&operation.request));
                        replies.push(Reply::Accepted(Accepted::Editing(id, entries)));
                    }
                    Command::EndEdit(id) => self.queue.end_edit(id),
                    Command::Save(id, request, cost) => {
                        let accepted = self.queue.resolve(id, request);
                        replies.push(Reply::Accepted(Accepted::Saved(id, accepted, cost)));
                    }
                    Command::FailIntake(id) => self.queue.fail_intake(id),
                    Command::Submit(id) => {
                        let _ = self.queue.submit(id);
                        replies.push(Reply::Accepted(Accepted::Submitted(id)));
                    }
                    Command::Synchronize(id) => {
                        let accepted = self.queue.synchronize(id).is_ok();
                        replies.push(Reply::Synchronized(id, accepted));
                    }
                    Command::Cancel(id) => self.queue.cancel(id),
                    Command::Withdraw(id) => self.queue.withdraw(id),
                    Command::Release(id) => self.queue.release(id),
                    Command::Remove(id) => self.queue.remove(id),
                    Command::Clear(files) => {
                        for (id, entries) in files.entries() {
                            self.queue.clear(id, &entries);
                        }
                    }
                    Command::Retry(retrial, kept) => {
                        let elevates = self.rights.available && retrial.how() == Retry::Again;
                        for (id, entries) in retrial.without(&kept) {
                            if elevates {
                                let _ = self.queue.retry_as_administrator(id, &entries);
                            }
                            // Nothing runs when Clear or an earlier retry
                            // has the files by now.
                            let _ = self.queue.retry(id, &entries, retrial.how());
                        }
                    }
                    Command::Pause(id, paused) => self.queue.set_paused(id, paused),
                    Command::Continue(id) => {
                        let _ = self.queue.resume(id);
                    }
                    Command::Dismiss(id) => {
                        let _ = self.queue.dismiss(id);
                    }
                    Command::Move(id, before) => {
                        let accepted = self.queue.move_waiting(id, before).is_ok();
                        replies.push(Reply::Accepted(Accepted::Moved(id, accepted)));
                    }
                    Command::ReleaseComparison(comparison) => {
                        drop(comparison);
                    }
                    Command::Check(purpose) => {
                        if let Ok(check) = self.checks[purpose.index()].try_recv() {
                            let answer = self.queue.check_move(check.id, check.before);
                            replies.push(Reply::Checked(purpose, check, answer));
                        }
                    }
                    Command::Refresh => {
                        self.refresh.store(false, Ordering::Release);
                    }
                }
                publish |= refresh_snapshot;
                if index + 1 < BATCH
                    && let Ok(next) = self.commands.try_recv()
                {
                    command = next;
                } else {
                    break;
                }
            }
            if publish || !replies.is_empty() {
                let snapshot =
                    publish.then(|| Arc::new(Snapshot::read(&self.queue, &mut self.rights)));
                let _ = self.replies.send(Update { snapshot, replies });
                self.waker.deliver(|| true);
            }
        }
    }
}

struct CheckAnswer {
    check: Check,
    result: Option<Result<(), OrderRefused>>,
}

struct Cache {
    snapshot: Arc<Snapshot>,
    revision: u64,
    serial: u64,
    checks: [Option<CheckAnswer>; CheckPurpose::COUNT],
    pending: HashSet<OperationId>,
    synchronized: HashMap<OperationId, Option<bool>>,
    retired: Retirement,
}

/// The queue itself, for a question that takes long, which a worker asks.
pub(in crate::app) type Engine = Arc<ManuallyDrop<Queue>>;

#[derive(Clone)]
pub(in crate::app) struct Client {
    queue: Arc<ManuallyDrop<Queue>>,
    sender: Sender<Command>,
    refresh: Arc<AtomicBool>,
    checks: [SyncSender<Check>; CheckPurpose::COUNT],
    replies: Rc<RefCell<Option<Receiver<Update>>>>,
    cache: Rc<RefCell<Cache>>,
    closed: Rc<Cell<bool>>,
    waker: OpenWaker,
}

impl Ready {
    pub(in crate::app) fn adopt(self) -> (Client, Session) {
        let Seed {
            queue,
            sender,
            refresh,
            checks,
            replies,
            snapshot,
            waker,
        } = self.seed;
        let client = Client {
            queue,
            sender,
            refresh,
            checks,
            replies: Rc::new(RefCell::new(Some(replies))),
            cache: Rc::new(RefCell::new(Cache {
                snapshot,
                revision: 0,
                serial: 0,
                checks: Default::default(),
                pending: HashSet::new(),
                synchronized: HashMap::new(),
                retired: Retirement::default(),
            })),
            closed: Rc::new(Cell::new(false)),
            waker,
        };
        (client, self.session)
    }
}

impl Client {
    pub(in crate::app) fn engine(&self) -> Engine {
        Arc::clone(&self.queue)
    }

    fn send(&self, command: Command) {
        if !self.closed.get() {
            self.sender
                .send(command)
                .unwrap_or_else(|_| panic!("the queue session owns accepted commands until close"));
        }
    }

    pub(in crate::app) fn update(&self) -> Vec<Accepted> {
        let mut found = Vec::new();
        let update = self
            .replies
            .borrow()
            .as_ref()
            .and_then(|replies| replies.try_recv().ok());
        if let Some(update) = update {
            if let Some(snapshot) = update.snapshot {
                let mut cache = self.cache.borrow_mut();
                let old = std::mem::replace(&mut cache.snapshot, snapshot);
                cache.revision += 1;
                cache.retired.push(old, INLINE_ITEMS + 1);
            }
            for reply in update.replies {
                match reply {
                    Reply::Checked(purpose, check, result) => {
                        let mut cache = self.cache.borrow_mut();
                        if check.revision == cache.revision
                            && let Some(current) = &mut cache.checks[purpose.index()]
                            && current.check.serial == check.serial
                        {
                            current.result = Some(result);
                        }
                    }
                    Reply::Synchronized(id, accepted) => {
                        if let Some(answer) = self.cache.borrow_mut().synchronized.get_mut(&id) {
                            *answer = Some(accepted);
                        }
                    }
                    Reply::Created(id) => {
                        self.cache.borrow_mut().pending.remove(&id);
                    }
                    Reply::Accepted(reply) => found.push(reply),
                }
            }
        }
        found
    }

    pub(in crate::app) fn take_retired(&self) -> Retirement {
        std::mem::take(&mut self.cache.borrow_mut().retired)
    }
    pub(in crate::app) fn snapshot(&self) -> Arc<[Operation]> {
        Arc::clone(&self.cache.borrow().snapshot.operations)
    }
    pub(in crate::app) fn taken(&self) -> Arc<Taken> {
        Arc::clone(&self.cache.borrow().snapshot.taken)
    }
    pub(in crate::app) fn local_drives(&self) -> Arc<LocalDrives> {
        Arc::clone(&self.cache.borrow().snapshot.local)
    }
    pub(in crate::app) fn exit_counts(&self) -> ExitCounts {
        let cache = self.cache.borrow();
        cache.snapshot.exit.with_pending(cache.pending.len())
    }
    pub(in crate::app) fn operation(&self, id: OperationId) -> Option<Operation> {
        let cache = self.cache.borrow();
        cache
            .snapshot
            .by_id
            .get(&id)
            .map(|&at| cache.snapshot.operations[at].clone())
    }
    pub(in crate::app) fn is_pending(&self, id: OperationId) -> bool {
        self.cache.borrow().pending.contains(&id)
    }
    pub(in crate::app) fn refresh(&self) {
        if !self.closed.get() {
            request_refresh(&self.sender, &self.refresh);
        }
    }

    pub(in crate::app) fn prepare(&self, request: Request) -> OperationId {
        let reserved = self.queue.reserve_id();
        let id = reserved.id();
        self.cache.borrow_mut().pending.insert(id);
        self.send(Command::Prepare(reserved, request));
        id
    }
    pub(in crate::app) fn synchronize_to(
        &self,
        source: PathBuf,
        destination: gozler_fileops::Destination,
        mirror: bool,
    ) -> OperationId {
        let reserved = self.queue.reserve_id();
        let id = reserved.id();
        self.cache.borrow_mut().pending.insert(id);
        self.send(Command::SynchronizeTo(
            reserved,
            source,
            destination,
            mirror,
        ));
        id
    }

    pub(in crate::app) fn accept(&self, request: Request) -> OperationId {
        let reserved = self.queue.reserve_id();
        let id = reserved.id();
        self.cache.borrow_mut().pending.insert(id);
        self.send(Command::Accept(reserved, request));
        id
    }
    pub(in crate::app) fn resolve(&self, id: OperationId, request: Request) {
        self.send(Command::Resolve(id, request));
    }
    pub(in crate::app) fn edit(&self, id: OperationId) {
        self.send(Command::Edit(id));
    }
    pub(in crate::app) fn end_edit(&self, id: OperationId) {
        self.send(Command::EndEdit(id));
    }
    /// Gives an operation under [`Self::edit`] its new request, which costs
    /// `cost`.
    pub(in crate::app) fn save(&self, id: OperationId, request: Request, cost: Option<Box<Cost>>) {
        self.send(Command::Save(id, request, cost));
    }
    pub(in crate::app) fn fail_intake(&self, id: OperationId) {
        self.send(Command::FailIntake(id));
    }
    pub(in crate::app) fn submit(&self, id: OperationId) {
        self.send(Command::Submit(id));
    }
    pub(in crate::app) fn synchronize(&self, id: OperationId) {
        self.cache.borrow_mut().synchronized.insert(id, None);
        self.send(Command::Synchronize(id));
    }
    pub(in crate::app) fn take_synchronized(&self, id: OperationId) -> Option<bool> {
        let mut cache = self.cache.borrow_mut();
        let answer = cache.synchronized.get(&id).copied().flatten()?;
        cache.synchronized.remove(&id);
        Some(answer)
    }
    pub(in crate::app) fn cancel(&self, id: OperationId) {
        self.cache.borrow_mut().synchronized.remove(&id);
        self.send(Command::Cancel(id));
    }
    /// Cancels `id` only while it has not started.
    pub(in crate::app) fn withdraw(&self, id: OperationId) {
        self.send(Command::Withdraw(id));
    }
    pub(in crate::app) fn release(&self, id: OperationId) {
        self.cache.borrow_mut().synchronized.remove(&id);
        self.send(Command::Release(id));
    }
    pub(in crate::app) fn remove(&self, id: OperationId) {
        self.send(Command::Remove(id));
    }
    /// Takes files off the lists of their operations.
    pub(in crate::app) fn clear(&self, files: Chosen) {
        self.send(Command::Clear(files));
    }
    /// Runs the files of `retrial` again, except those at `kept`.
    pub(in crate::app) fn retry(&self, retrial: Arc<Retrial>, kept: HashSet<PathBuf>) {
        self.send(Command::Retry(retrial, kept));
    }
    pub(in crate::app) fn set_paused(&self, id: OperationId, paused: bool) {
        self.send(Command::Pause(id, paused));
    }
    pub(in crate::app) fn resume(&self, id: OperationId) {
        self.send(Command::Continue(id));
    }
    pub(in crate::app) fn dismiss(&self, id: OperationId) {
        self.send(Command::Dismiss(id));
    }
    pub(in crate::app) fn move_waiting(&self, id: OperationId, before: Option<OperationId>) {
        self.send(Command::Move(id, before));
    }
    pub(in crate::app) fn release_comparison(&self, comparison: Arc<Comparison>) {
        self.send(Command::ReleaseComparison(comparison));
    }

    /// Whether the queue would move `id` before `before`; `None` until it
    /// answered. Each snapshot asks again, because an operation can have
    /// started since. The last answer stands meanwhile, so what shows it
    /// does not change for a moment, and the queue refuses a late move.
    pub(in crate::app) fn check_move(
        &self,
        purpose: CheckPurpose,
        id: OperationId,
        before: Option<OperationId>,
    ) -> Option<Result<(), OrderRefused>> {
        let mut cache = self.cache.borrow_mut();
        let index = purpose.index();
        let mut last = None;
        if let Some(known) = &cache.checks[index]
            && known.check.id == id
            && known.check.before == before
        {
            if known.check.revision == cache.revision {
                return known.result;
            }
            last = known.result;
        }
        cache.serial += 1;
        let check = Check {
            serial: cache.serial,
            revision: cache.revision,
            id,
            before,
        };
        match self.checks[index].try_send(check) {
            Ok(()) => {
                cache.checks[index] = Some(CheckAnswer {
                    check,
                    result: last,
                });
                self.send(Command::Check(purpose));
            }
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => {
                return None;
            }
        }
        last
    }

    pub(in crate::app) fn close(&self) -> Receiver<io::Result<()>> {
        self.waker.close();
        let mut cache = self.cache.borrow_mut();
        if let Some(replies) = self.replies.borrow_mut().take() {
            cache.retired.push(replies, INLINE_ITEMS + 1);
        }
        let empty = Arc::new(Snapshot {
            operations: Arc::from([]),
            by_id: HashMap::new(),
            taken: Arc::default(),
            exit: ExitCounts::default(),
            local: Arc::default(),
        });
        let snapshot = std::mem::replace(&mut cache.snapshot, empty);
        cache.retired.push(snapshot, INLINE_ITEMS + 1);
        let pending = std::mem::take(&mut cache.pending);
        let synchronized = std::mem::take(&mut cache.synchronized);
        cache.retired.push(pending, INLINE_ITEMS + 1);
        cache.retired.push(synchronized, INLINE_ITEMS + 1);
        let (saved, answer) = channel();
        self.send(Command::Close(saved));
        self.closed.set(true);
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::work;
    use gozler_fileops::{End, Refusal};
    use std::time::Duration;

    #[test]
    fn terminal_close_drains_accepted_commands_with_a_full_delivery_slot() {
        let folder = std::env::temp_dir().join(format!("gozler-ui-close-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let saved_path = folder.join("operations.json");
        let waker = OpenWaker::closed();
        let ready = work::spawn(move |worker| restore(saved_path, waker, worker))
            .join()
            .unwrap();
        let (client, session) = ready.adopt();
        session
            .replies
            .send(Update {
                snapshot: None,
                replies: Vec::new(),
            })
            .ok()
            .unwrap();
        let engine = Arc::clone(&client.queue);
        let id = client.accept(Request::Delete {
            sources: vec![PathBuf::from(r"C:\selected")],
        });
        for _ in 0..BATCH {
            client.set_paused(id, false);
        }
        client.fail_intake(id);
        let running = work::spawn(move |worker| session.run(worker));
        let saved = client.close();
        let retired = client.take_retired();
        work::spawn(move |_| drop(retired)).join().unwrap();
        saved
            .recv_timeout(Duration::from_secs(5))
            .expect("terminal close reaches recovery despite full UI delivery")
            .unwrap();
        running.join().unwrap();
        let operation = engine
            .operation(id)
            .expect("accepted intake survives closing delivery");
        assert!(
            matches!(operation.state, State::Ended(ref outcome) if outcome.end == End::Refused(Refusal::SourceUnavailable))
        );
        drop(operation);
        drop(client);
        let queue = Arc::try_unwrap(engine)
            .ok()
            .expect("the session released its engine reference");
        drop(ManuallyDrop::into_inner(queue));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
