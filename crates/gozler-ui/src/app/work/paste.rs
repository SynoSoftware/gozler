//! Each Paste is read at once, by a reader that no other one keeps busy: the
//! program that owns the clipboard can hang, and a read that waits is lost when
//! the clipboard changes. A reader's apartment outlives the source that it read.

use crate::core::work::{INLINE_ITEMS, Replacement, Retirement};
use crate::win::clipboard::{ClipboardFiles, Completion, CompletionSender, Read};
use crate::win::shell::Session;
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task};
use gozler_client::CancelToken;
use gozler_fileops::OperationId;
use std::collections::{HashMap, LinkedList};
use std::sync::mpsc::Receiver;

struct Reading {
    id: OperationId,
    read: Read,
    wanted: CancelToken,
    batch: CancelToken,
}

type Reader = Task<Reading, (OperationId, Option<ClipboardFiles>)>;

pub(in crate::app) struct Work {
    readers: Vec<Reader>,
    accepted: HashMap<OperationId, CancelToken>,
    batch: CancelToken,
    finishing: Task<LinkedList<Completion>, ()>,
    completion: CompletionSender,
    completions: Receiver<Completion>,
    retired: Retirement,
    waker: OpenWaker,
}

impl Work {
    pub(in crate::app) fn new(waker: OpenWaker) -> Self {
        let (completion, completions) = CompletionSender::new(waker.clone());
        Self {
            readers: Vec::new(),
            accepted: HashMap::new(),
            batch: CancelToken::default(),
            finishing: finisher(waker.clone()),
            completion,
            completions,
            retired: Retirement::default(),
            waker,
        }
    }

    pub(in crate::app) fn read(&mut self, id: OperationId, sequence: u32) {
        let wanted = CancelToken::default();
        self.accepted.insert(id, wanted.clone());
        let input = Reading {
            id,
            read: Read {
                sequence,
                completion: self.completion.clone(),
            },
            wanted,
            batch: self.batch.clone(),
        };
        let free = self.readers.iter().position(|reader| !reader.is_running());
        let at = free.unwrap_or_else(|| {
            self.readers.push(reader(self.waker.clone()));
            self.readers.len() - 1
        });
        self.readers[at].submit(input, |_, _| unreachable!("the reader is free"));
    }

    pub(in crate::app) fn take(&mut self) -> Option<(OperationId, Option<ClipboardFiles>)> {
        self.finish_sources();
        for reader in &mut self.readers {
            let Some((_, (id, mut files))) = reader.take() else {
                continue;
            };
            if self.accepted.remove(&id).is_some() {
                return Some((id, files));
            }
            if let Some(files) = &mut files {
                files.release_source();
            }
            self.retired.push(files, INLINE_ITEMS + 1);
        }
        None
    }

    pub(in crate::app) fn cancel(&mut self, id: OperationId) {
        if let Some(wanted) = self.accepted.remove(&id) {
            wanted.cancel();
        }
    }

    pub(in crate::app) fn cancel_all(&mut self) {
        self.batch.cancel();
        self.batch = CancelToken::default();
        let accepted = std::mem::take(&mut self.accepted);
        self.retired.push(accepted, INLINE_ITEMS + 1);
    }

    fn finish_sources(&mut self) {
        let mut completions = LinkedList::new();
        for _ in 0..INLINE_ITEMS {
            let Ok(completion) = self.completions.try_recv() else {
                break;
            };
            completions.push_back(completion);
        }
        if completions.len() == INLINE_ITEMS {
            self.waker.deliver(|| true);
        }
        if !completions.is_empty() {
            submit_completions(&mut self.finishing, completions);
        }
        let _ = self.finishing.take();
    }

    pub(in crate::app) fn take_retired(&mut self) -> Retirement {
        let mut retired = std::mem::take(&mut self.retired);
        for reader in &mut self.readers {
            retired.append(reader.take_retired());
        }
        retired.append(self.finishing.take_retired());
        retired
    }

    /// Run separately from essential persistence; a provider may never return.
    pub(in crate::app) fn close(&mut self) -> impl FnOnce(&OffThread) + Send + 'static {
        self.cancel_all();
        for reader in &mut self.readers {
            reader.cancel();
        }
        self.finish_sources();
        let retired = self.take_retired();
        let mut readers = std::mem::take(&mut self.readers);
        let mut finishing = std::mem::replace(&mut self.finishing, finisher(self.waker.clone()));
        let (sender, receiver) = CompletionSender::new(self.waker.clone());
        let old_sender = std::mem::replace(&mut self.completion, sender);
        let completions = std::mem::replace(&mut self.completions, receiver);
        drop(old_sender);
        move |worker| {
            drop(retired);
            drain_completions(&mut finishing, &completions, worker);
            for reader in &mut readers {
                while reader.is_running() {
                    drop(reader.wait(worker));
                    drop(reader.take_retired());
                    drain_completions(&mut finishing, &completions, worker);
                }
            }
            drain_completions(&mut finishing, &completions, worker);
            // All returned source leases have released on the feedback lane;
            // only now may the original data object's apartment stop pumping.
            drop(readers);
            drop(finishing);
        }
    }
}

fn reader(waker: OpenWaker) -> Reader {
    Task::shell(waker, Replacement::Finish, read).with_size(|_| INLINE_ITEMS + 1)
}

fn read(
    input: Reading,
    session: &Session,
    worker: &OffThread,
    cancel: &CancelToken,
) -> (OperationId, Option<ClipboardFiles>) {
    let wanted =
        || !input.wanted.is_cancelled() && !input.batch.is_cancelled() && !cancel.is_cancelled();
    let files = if wanted() {
        input.read.run(session, worker)
    } else {
        None
    };
    (input.id, if wanted() { files } else { None })
}

fn finisher(waker: OpenWaker) -> Task<LinkedList<Completion>, ()> {
    Task::shell(
        waker,
        Replacement::Finish,
        |batch: LinkedList<Completion>, session, worker, _| {
            for completion in batch {
                completion.run(session, worker);
            }
        },
    )
}

fn submit_completions(task: &mut Task<LinkedList<Completion>, ()>, batch: LinkedList<Completion>) {
    task.submit(batch, |mut old, mut next| {
        old.append(&mut next);
        old
    });
}

fn drain_completions(
    task: &mut Task<LinkedList<Completion>, ()>,
    receiver: &Receiver<Completion>,
    worker: &OffThread,
) {
    let batch = receiver.try_iter().collect::<LinkedList<_>>();
    if !batch.is_empty() {
        submit_completions(task, batch);
    }
    while task.is_running() {
        let _ = task.wait(worker);
    }
}
