//! The ring's run. One loop on one completion port reads blocks into the
//! buffer and writes them out; threads around it open files ahead, and
//! close each file the loop has written: its streams, attributes and times,
//! then [`Walk::finish`]. The hard-disk profile is FastCopy's, with 16 such
//! threads and up to 256 open files; the SSD profile is AngelCOPY's, with
//! one of each, so one file moves at a time. To a share one file moves at a
//! time too, and the next one goes on when it stalls. `ring_plan` holds the
//! decisions.
//!
//! A file the ring cannot copy goes to the Windows engine and is counted,
//! as AngelCOPY's `CopyOneBig` does, except after a cancel, a full disk, or
//! a sharing violation at the open, which is how the ring refuses a file
//! that another program writes. To a share the Windows engine copies that
//! file too.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gozler_winfs::{
    AlignedBuffer, BasicInfo, Completion, Entry, Existing, IoRing, RingOpen, RingWaker, WinError,
    create_ring_destination, open_ring_destination, open_ring_source, set_path_attributes,
};

use super::streams::{finish_streams, has_other_streams};
use super::{Ended, Handed, Made, Original, Snapshot, Walk, Write};
use crate::conflicts::UNFINISHED;
use crate::identity::join;
use crate::io_threads::IoThreads;
use crate::operation::{CurrentFile, Listed, Reason};
use crate::place::{Placed, place, remove_replaced};
use crate::pool::{Lane, Later, wait_until};
use crate::receive::plain;
use crate::retry::{retry, retry_to_end};
use crate::ring_plan::{
    Flow, OVERLAPPED_FROM, RingPlan, Space, clone_ranges, destination_unbuffered, round_up,
};
use crate::win32::{
    ERROR_ALREADY_EXISTS, ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_HANDLE_EOF,
    ERROR_INVALID_PARAMETER, ERROR_LOCK_VIOLATION, ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION,
    ERROR_WRITE_FAULT, FILE_ATTRIBUTE_SPARSE_FILE, is_gone,
};

/// Every block's place in the buffer and every unbuffered read and write
/// is aligned to at least a page, and to the larger sector size of the two
/// volumes.
const PAGE: u64 = 4096;

/// How long the loop and the compare wait before they look for a cancel again.
/// A file sent to a share of which nothing ends for this long has stalled.
const WAIT_MS: u32 = 100;
const WAIT: Duration = Duration::from_millis(WAIT_MS as u64);

pub(super) struct Ring {
    pub(super) plan: RingPlan,
    shared: Mutex<Shared>,
    /// Wakes the threads around the loop.
    changed: Condvar,
    /// Wakes the loop.
    waker: RingWaker,
}

#[derive(Default)]
struct Shared {
    /// From the walk, not yet opened.
    handed: VecDeque<Handed>,
    /// Those that another program refused at their open.
    later: Later<Handed>,
    /// Handed files not yet in `opened` or done: queued or being opened.
    opening: usize,
    /// Opened, for the loop.
    opened: VecDeque<Job>,
    /// Read and written, for a thread to close.
    written: VecDeque<Job>,
    /// Given up by the loop, for a thread to copy with the Windows engine.
    to_windows: VecDeque<(Handed, u32)>,
    /// Files held open, from their open to their close.
    open: usize,
    input_closed: bool,
    loop_ended: bool,
}

/// An open file in the ring.
struct Job {
    handed: Handed,
    source: Arc<Entry>,
    destination: Arc<Entry>,
    size: u64,
    basic: BasicInfo,
    before: Option<Snapshot>,
    /// The data still to read, as `(offset, length)`. Each starts at a cluster
    /// boundary, so every block starts at a sector boundary.
    ranges: VecDeque<(u64, u64)>,
    overlapped: bool,
    /// The destination is written in whole sectors, as an unbuffered write
    /// must be, and cut at the end. A share gets the true length, until its
    /// server refuses that.
    in_sectors: bool,
    align: u64,
    /// Blocks read or being read, and not yet written.
    chunks: usize,
    /// Its reads and its writes in flight.
    reads: usize,
    writes: usize,
    /// [`Loop::stall`].
    stalled: bool,
    failed: Option<u32>,
    /// Bytes written, which the progress counts.
    written: u64,
    /// While the destination is still the person's file, which a copy given up
    /// now leaves there.
    intact: Option<Intact>,
    made: Made,
    /// Set when the compare or the loop reads its first block, which is when
    /// the person would call it started: the hard-disk profile opens files
    /// ahead.
    current: Option<Arc<CurrentFile>>,
}

/// The person's file at the destination, whose bytes the copy has not changed.
struct Intact {
    /// [`Placed::Named`]'s, which the file gets back.
    cleared: Option<u32>,
}

/// One block's place in the buffer.
struct Chunk {
    job: usize,
    offset: u64,
    /// The file's bytes in it.
    len: usize,
    at: usize,
    room: usize,
    read: usize,
    /// The bytes its write asks for.
    writing: usize,
    /// Whether small files were copied beside it when it was read.
    beside: bool,
    /// When its write started, or before that its read.
    started: Instant,
}

enum Task {
    Close(Box<Job>),
    Windows(Handed, u32),
    Open(Handed),
    Discard(Vec<Handed>),
}

impl Ring {
    /// The ring and its buffer, or `None` when the buffer cannot be
    /// allocated.
    pub(super) fn new(plan: RingPlan) -> Option<(Ring, IoRing)> {
        let io = IoRing::new(plan.buffer, plan.slots()).ok()?;
        let ring = Ring {
            plan,
            shared: Mutex::default(),
            changed: Condvar::new(),
            waker: io.waker(),
        };
        Some((ring, io))
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().expect("no worker panics")
    }

    pub(super) fn hand(&self, handed: Handed) {
        let mut shared = self.shared();
        shared.handed.push_back(handed);
        shared.opening += 1;
        self.changed.notify_one();
    }

    /// Whether it has a file open.
    pub(super) fn is_busy(&self) -> bool {
        self.shared().open > 0
    }

    pub(super) fn close_input(&self) {
        self.shared().input_closed = true;
        self.changed.notify_all();
        self.waker.wake();
    }

    /// One of the threads around the loop, until the loop ends.
    pub(super) fn open_and_close(&self, walk: &Walk) {
        let _entered = walk.copying.io.enter();
        loop {
            // Opening creates a destination file and closing finishes one,
            // so neither happens while paused.
            walk.copying.pause.wait(walk.copying.cancel);
            let task = {
                let mut shared = self.shared();
                loop {
                    if let Some(job) = shared.written.pop_front() {
                        break Task::Close(Box::new(job));
                    }
                    if let Some((handed, error)) = shared.to_windows.pop_front() {
                        break Task::Windows(handed, error);
                    }
                    if walk.stopped() && !(shared.handed.is_empty() && shared.later.is_empty()) {
                        let mut dropped: Vec<_> = shared.handed.drain(..).collect();
                        dropped.extend(shared.later.drain());
                        shared.opening -= dropped.len();
                        break Task::Discard(dropped);
                    }
                    let has_room = shared.open < self.plan.open_files;
                    let handed = if has_room {
                        (shared.handed.pop_front()).or_else(|| shared.later.take())
                    } else {
                        None
                    };
                    if let Some(handed) = handed {
                        shared.open += 1;
                        break Task::Open(handed);
                    }
                    if shared.loop_ended {
                        return;
                    }
                    let due = if has_room { shared.later.due() } else { None };
                    shared = wait_until(&self.changed, shared, due);
                }
            };
            let _active = walk.copying.pause.enter(walk.copying.cancel);
            match task {
                Task::Close(job) => {
                    self.close(walk, *job);
                    self.shared().open -= 1;
                    self.changed.notify_all();
                }
                Task::Windows(handed, error) => {
                    self.windows(walk, handed, error);
                }
                Task::Discard(dropped) => {
                    for handed in dropped {
                        release(walk, handed);
                    }
                    self.waker.wake();
                }
                Task::Open(handed) => {
                    let job = self.open(walk, handed);
                    let mut shared = self.shared();
                    shared.opening -= 1;
                    match job {
                        Some(job) => shared.opened.push_back(job),
                        None => shared.open -= 1,
                    }
                    drop(shared);
                    self.changed.notify_all();
                    self.waker.wake();
                }
            }
        }
    }

    /// Opens a handed file for the loop. `None` when it is done here: listed,
    /// cloned, or copied by the Windows engine.
    fn open(&self, walk: &Walk, handed: Handed) -> Option<Job> {
        let file = &handed.file;
        let folder = handed.folder.as_deref();
        if walk.stopped() {
            release(walk, handed);
            return None;
        }
        if walk.has_no_room(file) {
            walk.leave(file, folder);
            release(walk, handed);
            return None;
        }
        if let Err(error) = walk.original(file, folder) {
            let ended = walk.refused(file, folder, handed.held, error);
            return self.end_open(walk, handed, &ended);
        }
        let cancel = walk.copying.cancel;
        let overlapped = file.size >= OVERLAPPED_FROM;
        let open = RingOpen {
            unbuffered: true,
            overlapped,
        };
        let source = match open_ring_source(&file.from, open).map_err(|error| error.code) {
            Ok(source) => source,
            Err(error @ (ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) => {
                // To a share the Windows engine copies a file that a program
                // writes.
                let ended = if self.plan.to_share && !file.target.is_held() {
                    walk.copy_file(file, handed.folder.as_ref(), handed.held)
                } else {
                    walk.refused(file, folder, handed.held, error)
                };
                if self.plan.to_share && !matches!(ended, Ended::Held(_)) {
                    walk.to_windows.fetch_add(1, Ordering::Relaxed);
                }
                return self.end_open(walk, handed, &ended);
            }
            // A file the walk listed that is gone since.
            Err(error) if folder.is_some() && walk.is_gone(error) => {
                walk.copying.progress.pass(file.size);
                release(walk, handed);
                return None;
            }
            Err(_) if walk.cancelled() => {
                release(walk, handed);
                return None;
            }
            // Such as an unbuffered open that a file system filter refuses.
            Err(error) => return self.windows(walk, handed, error),
        };
        let read = || -> Result<_, WinError> {
            let stat = source.stat()?;
            let basic = source.basic_info()?;
            let sector = source.sector_size()?;
            Ok((stat.size, basic, sector))
        };
        let (size, basic, sector) = match read() {
            Ok(read) => read,
            Err(error) => return self.windows(walk, handed, error.code),
        };
        // For a move, the source as the ring reads it.
        let before = if walk.copying.moving {
            match Snapshot::of(&source) {
                Ok(before) => Some(before),
                Err(error) => return self.windows(walk, handed, error),
            }
        } else {
            None
        };
        let target = walk.copying.target;
        let unbuffered = destination_unbuffered(size, target.fat);
        let open = RingOpen {
            unbuffered,
            overlapped,
        };
        let code = |error: WinError| error.code;
        let mut placing = file.placing(&walk.copying.target);
        let recovering = placing.recovering || file.beside().is_some();
        // Resume and Replace write over the file there in place, keeping its
        // bytes as far as the compare below finds the source's.
        let mut resumed = None;
        if let Some(path) = file.beside() {
            let there = if matches!(file.write, Write::ReplaceBeside { begun: false, .. }) {
                create_ring_destination(&path, open)
                    .map(InPlace::File)
                    .map_err(code)
            } else {
                open_in_place(cancel, &path, open)
            };
            match there {
                Ok(InPlace::File(destination)) => resumed = Some((destination, path)),
                // The Windows engine deletes it and copies from the start.
                Ok(InPlace::Link(other) | InPlace::Anew(other)) => {
                    drop(other);
                    return self.windows(walk, handed, ERROR_ALREADY_EXISTS);
                }
                Err(error) => return self.windows(walk, handed, error),
            }
        } else if file.write == Write::Resume {
            let path = join(&file.target.verbatim, &file.final_name);
            match open_in_place(cancel, &path, open) {
                Ok(InPlace::File(destination)) => resumed = Some((destination, path)),
                // A link put at the name since the listing is not this
                // operation's file, so the choice applies to it.
                Ok(InPlace::Link(_)) => placing.replace = false,
                // The operation's own file is deleted, so whatever holds the
                // name when the copy creates it is another program's.
                Ok(InPlace::Anew(destination)) => {
                    if let Err(error) = walk.destination.delete_entry(&destination) {
                        return self.windows(walk, handed, error);
                    }
                    placing.replace = false;
                }
                Err(error) => return self.windows(walk, handed, error),
            }
        }
        let created = match resumed {
            Some((destination, path)) => {
                let made = Made {
                    path,
                    replaced: true,
                    size,
                    started: false,
                };
                Placed::Named {
                    written: (destination, true, made),
                    cleared: None,
                }
            }
            None => {
                let create = |to: &[u16], existing, _| {
                    let made = Made {
                        path: to.to_vec(),
                        replaced: existing == Existing::Replace,
                        size,
                        started: false,
                    };
                    if existing == Existing::Replace {
                        // As the Windows engine does: a source whose start
                        // cannot be read costs the old file nothing.
                        let block = PAGE.max(u64::from(sector)) as usize;
                        AlignedBuffer::new(block)
                            .and_then(|mut start| source.read_at(0, &mut start))
                            .map_err(code)?;
                        if self.plan.to_share {
                            // Keeping its equal bytes would read all of them
                            // over the network.
                            remove_replaced(cancel, &walk.destination, to)?;
                        } else {
                            match open_in_place(cancel, to, open) {
                                Ok(InPlace::File(destination)) => {
                                    return Ok((destination, true, made));
                                }
                                // Deleted through the handle, which closes at
                                // the end of the arm, so the name is free for
                                // the create below.
                                Ok(InPlace::Link(other) | InPlace::Anew(other)) => {
                                    walk.destination.delete_entry(&other)?;
                                }
                                Err(error) if is_gone(error) => {}
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    retry(cancel, || create_ring_destination(to, open).map_err(code))
                        .map(|created| (created, false, made))
                };
                place(&file.target, placing, walk.copying.rule.choice, create)
            }
        };
        let ((destination, compare, made), cleared) = match created {
            Placed::Named { written, cleared } => (written, cleared),
            Placed::Skipped(skipped) => {
                walk.list_entry(file.listed(Reason::Skipped(skipped)), folder);
                release(walk, handed);
                return None;
            }
            Placed::Failed(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) => {
                walk.disk_full(file, folder);
                release(walk, handed);
                return None;
            }
            Placed::Failed(error) => return self.windows(walk, handed, error),
        };
        let sparse = basic.attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0;
        let mut job = Job {
            handed,
            source: Arc::new(source),
            destination: Arc::new(destination),
            size,
            basic,
            before,
            ranges: VecDeque::new(),
            overlapped,
            in_sectors: unbuffered && !self.plan.to_share,
            align: PAGE,
            chunks: 0,
            reads: 0,
            writes: 0,
            stalled: false,
            failed: None,
            written: 0,
            intact: (compare && !recovering).then_some(Intact { cleared }),
            made,
            current: None,
        };
        let mut prepared = || -> Result<bool, WinError> {
            job.align = PAGE
                .max(u64::from(sector))
                .max(u64::from(job.destination.sector_size()?));
            if let Some(cluster) = target.clone_cluster {
                // A clone takes no time, so a file written in place is cloned
                // again.
                if compare {
                    job.intact = None;
                    job.destination.set_end_of_file(0)?;
                }
                if Ring::cloned(walk, &job, u64::from(cluster), sparse)? {
                    return Ok(true);
                }
            } else if compare {
                self.keep(walk, &mut job)?;
                job.intact = None;
            }
            // Before the file gets its size, for the reason that `cut` gives.
            // Without a time set through it, this handle's writes would date
            // the file.
            let _ = job.destination.set_last_write(UNFINISHED);
            if compare {
                // Nothing the compare did not confirm stays, so a hole of the
                // source cannot keep the earlier file's bytes.
                job.destination.set_end_of_file(job.written)?;
            }
            let kept = job.written;
            // A file written in place may carry a mark that the source lacks.
            if target.sparse_files && (sparse || compare) {
                job.destination.set_sparse(sparse)?;
            }
            // The reader reads only the ranges that hold data.
            job.ranges = if size == kept {
                VecDeque::new()
            } else if sparse {
                let ranges = job.source.allocated_ranges(size)?;
                (ranges.into_iter())
                    .filter_map(|(offset, len)| {
                        let start = offset.max(kept);
                        (offset + len > start).then(|| (start, offset + len - start))
                    })
                    .collect()
            } else {
                VecDeque::from([(kept, size - kept)])
            };
            // A write that extends a file runs synchronously, so the whole
            // file is there before the first write (Microsoft KB 156932).
            let end = if job.in_sectors {
                round_up(size, job.align)
            } else {
                size
            };
            job.destination.set_end_of_file(end)?;
            Ok(false)
        };
        match prepared() {
            Ok(false) => Some(job),
            Ok(true) => {
                walk.copying.progress.add_bytes(size);
                job.written = size;
                self.close(walk, job);
                None
            }
            Err(error) => {
                let given_up = self.give_up(walk, job, error.code);
                given_up.and_then(|handed| self.windows(walk, handed, error.code))
            }
        }
    }

    /// Counts the start of `job`'s destination that [`Ring::kept`] finds as
    /// written. The compare is part of the copy: it can read for minutes, so
    /// the person sees its file and its progress, and Pause and Cancel take
    /// effect after a block.
    fn keep(&self, walk: &Walk, job: &mut Job) -> Result<(), WinError> {
        let (progress, pause) = (walk.copying.progress, walk.copying.pause);
        let path = job.made.path.clone();
        let current = progress.start_file(&job.handed.file.path, Some(path), job.size);
        job.current = Some(Arc::clone(&current));
        let written = &mut job.written;
        let mut compared = |kept: Option<u64>| {
            // Without a block there is no `wait`, whose beat would hide from
            // the queue that the drive does not answer.
            if let Some(kept) = kept {
                progress.add_bytes(kept - *written);
                // One block of each file.
                progress.add_calls(2);
                *written = kept;
                current.set_done(kept);
                pause.wait(walk.copying.cancel);
            }
            if walk.stopped() {
                return Err(WinError {
                    code: ERROR_REQUEST_ABORTED,
                    context: "compare",
                });
            }
            Ok(())
        };
        let files = [&*job.source, &*job.destination];
        Ring::kept(files, self.plan.block, walk.copying.io, &mut compared)?;
        Ok(())
    }

    /// Resume and Replace: how many bytes from the start of the destination
    /// hold the source's, compared block by block. A block is kept only when
    /// it is whole and equal, and the source's last block when the
    /// destination holds all of it; the copy writes the rest. The source is
    /// open without write sharing from before this compare to the end of the
    /// copy, so every byte kept still equals the source when the copy ends.
    /// Each file is read on a thread of its own, a block ahead. `compared`
    /// gets the bytes kept so far after each block, and `None` each time that
    /// no read ends for [`WAIT`]. Its error ends the compare, also a read
    /// that the drive does not answer.
    fn kept(
        [source, destination]: [&Entry; 2],
        block: usize,
        io: &IoThreads,
        compared: &mut dyn FnMut(Option<u64>) -> Result<(), WinError>,
    ) -> Result<u64, WinError> {
        let (source_size, destination_size) = (source.stat()?.size, destination.stat()?.size);
        let end = source_size.min(destination_size);
        let mut buffers = Vec::new();
        for _ in 0..2 {
            let (free, taken) = mpsc::channel();
            for _ in 0..2 {
                free.send(AlignedBuffer::new(block)?)
                    .expect("the receiver is here");
            }
            buffers.push((free, taken));
        }
        gozler_winfs::threads::scope(|scope| {
            // Carries nothing: it closes when both readers have ended.
            let (running, ended) = mpsc::channel::<()>();
            let mut readers = Vec::new();
            for ((free, taken), file) in buffers.into_iter().zip([source, destination]) {
                let (sender, filled) = mpsc::channel();
                let running = running.clone();
                scope.spawn(move || {
                    let _running = running;
                    let _entered = io.enter();
                    read_blocks(file, end, block, &taken, &sender);
                });
                readers.push((free, filled));
            }
            drop(running);
            let mut compare = || -> Result<u64, WinError> {
                let [(source_free, source), (destination_free, destination)] = &readers[..] else {
                    unreachable!("two readers");
                };
                let mut kept = 0u64;
                while kept < end {
                    let want = (source_size - kept).min(block as u64);
                    if kept + want > destination_size {
                        break;
                    }
                    let (from, from_read) = next_block(source, compared)?;
                    let (to, to_read) = next_block(destination, compared)?;
                    let len = want as usize;
                    let same = from_read >= len && to_read >= len && from[..len] == to[..len];
                    // A reader that ended no longer takes buffers back.
                    let _ = (source_free.send(from), destination_free.send(to));
                    if !same {
                        break;
                    }
                    kept += want;
                    compared(Some(kept))?;
                }
                Ok(kept)
            };
            let mut found = compare();
            // Without the channels each reader ends after the read that it is
            // in.
            drop(readers);
            while ended.recv_timeout(WAIT) == Err(RecvTimeoutError::Timeout) {
                if let Err(error) = compared(None) {
                    found = Err(error);
                    // Again at each turn, because a reader can have begun one
                    // more read since the last.
                    source.cancel_io();
                    destination.cancel_io();
                }
            }
            found
        })
    }

    /// Clones the whole file within its volume (D20); `false` when the
    /// volume refused, which is counted, and the destination is then empty
    /// and not sparse for the ring to copy into.
    ///
    /// ReFS reserves the whole size of a file that is not sparse, so the
    /// clone goes into a destination marked sparse, as `CopyFileExW` does.
    /// The mark is cleared afterwards for a source that is not sparse. ReFS
    /// refuses to clear it when the volume cannot hold the whole size; the
    /// copy then stays sparse, as `CopyFileExW` leaves it.
    fn cloned(walk: &Walk, job: &Job, cluster: u64, sparse: bool) -> Result<bool, WinError> {
        let destination = &job.destination;
        let cloned = destination
            .set_sparse(true)
            .and_then(|()| destination.set_end_of_file(job.size))
            .and_then(|()| {
                for (offset, len) in clone_ranges(job.size, cluster) {
                    destination.clone_range(&job.source, offset, len)?;
                }
                Ok(())
            });
        if cloned.is_err() {
            walk.clones_refused.fetch_add(1, Ordering::Relaxed);
            destination.set_end_of_file(0)?;
            destination.set_sparse(false)?;
            return Ok(false);
        }
        if !sparse
            && let Err(error) = destination.set_sparse(false)
            && error.code != ERROR_DISK_FULL
        {
            return Err(error);
        }
        Ok(true)
    }

    /// Puts back a file whose source another program refused at the open, or
    /// lets it go when it `ended` there.
    fn end_open(&self, walk: &Walk, handed: Handed, ended: &Ended) -> Option<Job> {
        if let Ended::Held(held) = *ended {
            let mut shared = self.shared();
            // The caller gives up the count of this open.
            shared.opening += 1;
            let handed = Handed {
                held: Some(held),
                ..handed
            };
            shared.later.push(handed, held);
        } else {
            release(walk, handed);
        }
        None
    }

    /// Copies a handed file with the Windows engine now, and counts it, because
    /// the ring failed with `error`. In a process with administrator rights the
    /// file failed, because `CopyFile2` follows a link that takes its name.
    fn windows(&self, walk: &Walk, handed: Handed, error: u32) -> Option<Job> {
        if handed.file.target.is_held() {
            walk.list_entry(handed.file.failed(error), handed.folder.as_deref());
            release(walk, handed);
            return None;
        }
        walk.to_windows.fetch_add(1, Ordering::Relaxed);
        walk.copy_now(&handed.file, handed.folder.as_ref());
        release(walk, handed);
        None
    }

    /// Ends a file the ring could not copy: takes back its progress and
    /// deletes the file it wrote through its own handle, then closes both
    /// handles. A file of the person's that it did not change yet stays. At
    /// Exit, and when a location went away, any file stays for the next run to
    /// resume. Returns the file when the Windows engine is to copy it; after a
    /// cancel or a full disk it is done here.
    fn give_up(&self, walk: &Walk, job: Job, error: u32) -> Option<Handed> {
        let Job {
            handed,
            source,
            destination,
            size,
            written,
            intact,
            made,
            current,
            ..
        } = job;
        walk.copying.progress.remove_bytes(written);
        if current.is_some() {
            walk.copying.progress.unstart(size);
        }
        // Also stops the copy when a location went away.
        let is_lost = walk.copying.reach.loses(error);
        let is_closing = walk.copying.closing.load(Ordering::Relaxed);
        let stays = intact.is_some() || is_closing || (is_lost && !walk.cancelled());
        let delete = || walk.destination.delete_entry(&destination);
        if !stays
            && let Err(error) = retry_to_end(|_| false, delete)
            && !is_lost
        {
            walk.add(Listed::new(plain(&made.path), Reason::CleanupFailed(error)));
        }
        // The name leaves when the handles close, before the Windows engine
        // writes it again.
        drop((source, destination));
        if let Some(Intact {
            cleared: Some(attributes),
        }) = intact
        {
            let _ = set_path_attributes(&made.path, attributes);
        }
        // The Windows engine deletes the old file first when only that makes
        // room for the new one.
        if matches!(error, ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL)
            && !walk.stopped()
            && !(handed.file.beside().is_some() && walk.fits_alone(&handed.file))
        {
            walk.disk_full(&handed.file, handed.folder.as_deref());
            release(walk, handed);
            return None;
        }
        if walk.stopped() {
            // `made` and not `write` knows of a file that took the name after
            // the listing and was replaced.
            let is_old_gone = intact.is_none()
                && made.replaced
                && handed.file.write != Write::Resume
                && handed.file.beside().is_none();
            if is_old_gone && walk.cancelled() && !is_closing {
                walk.list_lost(&handed.file, handed.folder.as_deref());
            }
            if let Some(folder) = &handed.folder {
                folder.keep();
            }
            release(walk, handed);
            return None;
        }
        Some(handed)
    }

    /// Closes a file the loop wrote whole: its true end of file, streams,
    /// attributes and times, then [`Walk::finish`].
    fn close(&self, walk: &Walk, job: Job) {
        let cut = job.in_sectors.then_some(job.size);
        match finish_streams(&job.source, &job.destination, cut, job.basic) {
            Ok(calls) => walk.copying.progress.add_calls(calls),
            Err(error) => {
                if let Some(handed) = self.give_up(walk, job, error) {
                    self.windows(walk, handed, error);
                }
                return;
            }
        }
        // The empty parts of a sparse file, which the loop did not write.
        let empty = job.size.saturating_sub(job.written);
        walk.copying.progress.add_bytes(empty);
        if let Some(current) = &job.current {
            current.set_done(job.size);
        }
        let Job {
            handed,
            source,
            destination,
            before,
            made,
            size,
            current,
            ..
        } = job;
        drop((source, destination));
        let file = &handed.file;
        let made = Made {
            started: current.is_some(),
            ..made
        };
        let placed = if file.beside().is_some() {
            walk.swap(file, &made)
        } else {
            Placed::Named {
                written: made,
                cleared: None,
            }
        };
        let reason = match placed {
            Placed::Named { written, .. } => {
                walk.finish(
                    file,
                    handed.folder.as_ref(),
                    before.map(Original::Seen),
                    written,
                );
                release(walk, handed);
                return;
            }
            Placed::Skipped(skipped) => Reason::Skipped(skipped),
            Placed::Failed(error) => Reason::Failed(error),
        };
        // The source can have grown since its folder was listed.
        walk.copying.progress.remove_bytes(size);
        if current.is_some() {
            walk.copying.progress.unstart(size);
        }
        walk.list_entry(file.listed(reason), handed.folder.as_deref());
        release(walk, handed);
    }

    /// The loop, until the walk hands nothing more and every file is out.
    pub(super) fn run(&self, walk: &Walk, io: IoRing) {
        let _entered = walk.copying.io.enter();
        let _active = walk.copying.pause.enter(walk.copying.cancel);
        let mut run = Loop {
            ring: self,
            walk,
            io,
            jobs: Slab::default(),
            chunks: Slab::default(),
            slots: vec![None; self.plan.slots()],
            reading: VecDeque::new(),
            filled: VecDeque::new(),
            space: Space::new(self.plan.buffer),
            reads: 0,
            writes: 0,
            flows: (self.plan.to_share).then(|| {
                let flow = |beside| Flow::new(self.plan.block_beside(beside));
                Flows {
                    beside: flow(true),
                    alone: flow(false),
                }
            }),
            writing: false,
            stopped: false,
        };
        run.run();
    }
}

/// The entry at a destination name, opened itself, never what a reparse
/// point there points to.
enum InPlace {
    /// A file whose bytes the copy can keep.
    File(Entry),
    /// A reparse point, such as a link, which writing would write through.
    Link(Entry),
    /// A file that the copy creates again instead of writing over it: one
    /// with an alternate data stream or extended attributes that the source
    /// may not have, or with another hard link, whose other name would get the
    /// copy's bytes. So is one of which this cannot be read.
    Anew(Entry),
}

fn open_in_place(cancel: &AtomicBool, path: &[u16], open: RingOpen) -> Result<InPlace, u32> {
    let code = |error: WinError| error.code;
    let entry = retry(cancel, || open_ring_destination(path, open).map_err(code))?;
    Ok(if entry.attribute_tag().map_err(code)?.reparse_tag != 0 {
        InPlace::Link(entry)
    } else if has_other_streams(&entry) != Ok(false)
        || !entry.link_count().is_ok_and(|count| count <= 1)
    {
        InPlace::Anew(entry)
    } else {
        InPlace::File(entry)
    })
}

/// One block of a compared file, with the bytes read into it.
type Filled = Result<(AlignedBuffer, usize), WinError>;

/// The next block that [`read_blocks`] sends, for [`Ring::kept`] and with its
/// `compared`.
fn next_block(
    filled: &mpsc::Receiver<Filled>,
    compared: &mut dyn FnMut(Option<u64>) -> Result<(), WinError>,
) -> Filled {
    loop {
        match filled.recv_timeout(WAIT) {
            Ok(read) => return read,
            Err(RecvTimeoutError::Timeout) => compared(None)?,
            Err(RecvTimeoutError::Disconnected) => {
                unreachable!("a reader sends every block below the end")
            }
        }
    }
}

/// Reads `file` from its start in blocks below `end`, each into a buffer
/// from `free`, and sends it to `filled`, until the end, an error, or the
/// compare stops taking them.
fn read_blocks(
    file: &Entry,
    end: u64,
    block: usize,
    free: &mpsc::Receiver<AlignedBuffer>,
    filled: &mpsc::Sender<Filled>,
) {
    let mut offset = 0;
    while offset < end {
        let Ok(mut buffer) = free.recv() else {
            return;
        };
        let read = file.read_at(offset, &mut buffer);
        let failed = read.is_err();
        if filled.send(read.map(|read| (buffer, read))).is_err() || failed {
            return;
        }
        offset += block as u64;
    }
}

fn release(walk: &Walk, handed: Handed) {
    if let Some(folder) = handed.folder {
        walk.release(folder);
    }
}

/// Items named by their index, which is reused once they are removed.
struct Slab<T> {
    items: Vec<Option<T>>,
    free: Vec<usize>,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab {
            items: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Slab<T> {
    fn insert(&mut self, item: T) -> usize {
        match self.free.pop() {
            Some(id) => {
                self.items[id] = Some(item);
                id
            }
            None => {
                self.items.push(Some(item));
                self.items.len() - 1
            }
        }
    }

    fn get(&mut self, id: usize) -> &mut T {
        self.items[id].as_mut().expect("an id names a live item")
    }

    fn remove(&mut self, id: usize) -> T {
        self.free.push(id);
        self.items[id].take().expect("an id names a live item")
    }

    fn is_empty(&self) -> bool {
        self.free.len() == self.items.len()
    }

    fn ids(&self) -> Vec<usize> {
        (self.items.iter().enumerate())
            .filter_map(|(id, item)| item.as_ref().map(|_| id))
            .collect()
    }
}

/// How many writes may be in flight to a share, for each size of block.
struct Flows {
    beside: Flow,
    alone: Flow,
}

impl Flows {
    fn of(&mut self, beside: bool) -> &mut Flow {
        if beside {
            &mut self.beside
        } else {
            &mut self.alone
        }
    }
}

struct Loop<'r, 'w> {
    ring: &'r Ring,
    walk: &'r Walk<'w>,
    io: IoRing,
    jobs: Slab<Job>,
    chunks: Slab<Chunk>,
    /// The chunk of each slot in flight, and whether it is a write.
    slots: Vec<Option<(usize, bool)>>,
    /// Jobs with blocks still to read, in the order they came.
    reading: VecDeque<usize>,
    /// Chunks read, in the order they were read, waiting to be written.
    filled: VecDeque<usize>,
    space: Space,
    /// The reads and the writes in flight, without those of a stalled job.
    reads: usize,
    writes: usize,
    /// `None` when the plan's number of writes holds.
    flows: Option<Flows>,
    /// On one disk: the buffer is being written out, and nothing is read.
    writing: bool,
    /// Cancelled, a full disk, or a failed completion port.
    stopped: bool,
}

impl Loop<'_, '_> {
    fn run(&mut self) {
        let one_disk = self.ring.plan.one_disk;
        loop {
            self.take_opened();
            if !self.stopped && self.walk.stopped() {
                // The walk's stop gives no file to the Windows engine, so
                // the error is never read.
                self.stop(ERROR_WRITE_FAULT);
            }
            let paused = self.walk.copying.pause.is_paused();
            if !self.stopped && !paused {
                self.read();
                if one_disk && !self.writing && self.reads == 0 && self.reading.is_empty() {
                    // Nothing more to read now: write what the buffer holds.
                    self.writing = !self.filled.is_empty();
                }
                if !one_disk || (self.writing && self.reads == 0) {
                    self.write();
                }
                if one_disk && self.writing && self.filled.is_empty() && self.writes == 0 {
                    self.writing = false;
                    continue;
                }
            }
            if self.jobs.is_empty() && self.io.in_flight() == 0 {
                let mut shared = self.ring.shared();
                if shared.input_closed && shared.opening == 0 && shared.opened.is_empty() {
                    shared.loop_ended = true;
                    drop(shared);
                    self.ring.changed.notify_all();
                    return;
                }
            }
            if paused && !self.walk.cancelled() && self.io.in_flight() == 0 {
                // Between blocks, with nothing in flight. A loop that stopped
                // waits too, because the files that it still has to give back
                // are with threads that wait.
                self.walk.copying.pause.wait(self.walk.copying.cancel);
                continue;
            }
            match self.io.wait(WAIT_MS) {
                Ok(Some(Completion::Done { slot, result })) => {
                    self.walk.copying.pause.beat();
                    self.completed(slot, result);
                }
                Ok(Some(Completion::Woken)) => {}
                Ok(None) => self.stall(),
                // Every file goes to the Windows engine instead.
                Err(error) => self.stop(error.code),
            }
        }
    }

    /// Nothing ended for [`WAIT_MS`], so every job with something in flight has
    /// stalled. To a share, what it has in flight then no longer counts, and
    /// the next job fills the line until the stalled one goes on.
    fn stall(&mut self) {
        if self.flows.is_none() {
            return;
        }
        for id in self.jobs.ids() {
            let job = self.jobs.get(id);
            job.stalled = job.reads + job.writes > 0;
        }
        (self.reads, self.writes) = (0, 0);
    }

    fn take_opened(&mut self) {
        let opened: Vec<Job> = self.ring.shared().opened.drain(..).collect();
        for job in opened {
            let associated = !job.overlapped
                || (self.io.associate(&job.source))
                    .and_then(|()| self.io.associate(&job.destination))
                    .is_ok();
            let has_data = !job.ranges.is_empty();
            let id = self.jobs.insert(job);
            if !associated || self.stopped {
                self.fail(id, ERROR_WRITE_FAULT);
            } else if has_data {
                self.reading.push_back(id);
            }
            self.settle(id);
        }
    }

    /// Cancels every operation in flight and gives up every file with
    /// `error`; each settles when its last operation ends.
    fn stop(&mut self, error: u32) {
        self.stopped = true;
        self.io.cancel();
        for chunk in std::mem::take(&mut self.filled) {
            self.free(chunk);
        }
        for id in self.jobs.ids() {
            self.fail(id, error);
            self.settle(id);
        }
        self.ring.changed.notify_all();
    }

    fn read(&mut self) {
        let plan = self.ring.plan;
        while !(plan.one_disk && self.writing) && self.reads < plan.reads {
            let jobs = &mut self.jobs;
            let next = (self.reading.iter()).position(|&id| !jobs.get(id).stalled);
            let Some(next) = next else {
                return;
            };
            let id = self.reading[next];
            let job = self.jobs.get(id);
            let beside = plan.to_share && self.walk.pool.is_busy(Lane::Workers);
            let block = plan.block_beside(beside);
            if job.chunks - job.writes >= plan.ahead(block) {
                return;
            }
            let range = (job.ranges.front_mut()).expect("a job in `reading` has data");
            let (offset, left) = *range;
            let len = left.min(block as u64) as usize;
            let room = round_up(len as u64, job.align) as usize;
            let Some(at) = self.space.take(room) else {
                // The buffer is full.
                self.writing = plan.one_disk;
                return;
            };
            *range = (offset + len as u64, left - len as u64);
            if range.1 == 0 {
                job.ranges.pop_front();
            }
            if job.ranges.is_empty() {
                self.reading.remove(next);
            }
            if job.current.is_none() {
                let progress = self.walk.copying.progress;
                let file = &job.handed.file;
                let current =
                    progress.start_file(&file.path, Some(job.made.path.clone()), job.size);
                current.set_done(job.written);
                job.current = Some(current);
            }
            job.chunks += 1;
            let (overlapped, source) = (job.overlapped, Arc::clone(&job.source));
            let chunk = self.chunks.insert(Chunk {
                job: id,
                offset,
                len,
                at,
                room,
                read: 0,
                writing: 0,
                beside,
                started: Instant::now(),
            });
            if overlapped {
                match self.io.start_read(&source, offset, at, room) {
                    Ok(slot) => {
                        self.slots[slot] = Some((chunk, false));
                        self.reads += 1;
                        self.jobs.get(id).reads += 1;
                    }
                    Err(error) => self.chunk_failed(chunk, error.code),
                }
            } else {
                match self.io.read_sync(&source, offset, at, room) {
                    Ok(read) => {
                        self.walk.copying.progress.add_calls(1);
                        self.chunks.get(chunk).read = read;
                        self.filled.push_back(chunk);
                    }
                    Err(error) => self.chunk_failed(chunk, error.code),
                }
            }
        }
    }

    fn write(&mut self) {
        loop {
            let (jobs, chunks) = (&mut self.jobs, &mut self.chunks);
            let next =
                (self.filled.iter()).position(|&chunk| !jobs.get(chunks.get(chunk).job).stalled);
            let Some(next) = next else {
                return;
            };
            let chunk = self.filled[next];
            let beside = chunks.get(chunk).beside;
            let most = (self.flows.as_mut())
                .map_or(self.ring.plan.writes, |flows| flows.of(beside).blocks());
            if self.writes >= most {
                return;
            }
            self.filled.remove(next);
            let id = self.chunks.get(chunk).job;
            let job = self.jobs.get(id);
            let (overlapped, in_sectors, align) = (job.overlapped, job.in_sectors, job.align);
            let failed = job.failed.is_some();
            let destination = Arc::clone(&job.destination);
            if failed {
                let job = self.free(chunk);
                self.settle(job);
                continue;
            }
            let entry = self.chunks.get(chunk);
            if entry.read < entry.len {
                // The file is shorter than its size said.
                self.chunk_failed(chunk, ERROR_HANDLE_EOF);
                continue;
            }
            // The bytes past the end go when the true end of file is set.
            entry.writing = if in_sectors {
                round_up(entry.len as u64, align) as usize
            } else {
                entry.len
            };
            entry.started = Instant::now();
            let (offset, at, len) = (entry.offset, entry.at, entry.writing);
            if overlapped {
                match self.io.start_write(&destination, offset, at, len) {
                    Ok(slot) => {
                        self.slots[slot] = Some((chunk, true));
                        self.writes += 1;
                        self.jobs.get(id).writes += 1;
                    }
                    Err(error) => self.write_failed(chunk, error.code),
                }
            } else {
                match self.io.write_sync(&destination, offset, at, len) {
                    Ok(bytes) => self.written(chunk, bytes),
                    Err(error) => self.write_failed(chunk, error.code),
                }
            }
        }
    }

    fn completed(&mut self, slot: usize, result: Result<usize, u32>) {
        let (chunk, write) = self.slots[slot]
            .take()
            .expect("a completion has a started slot");
        let entry = self.chunks.get(chunk);
        let job = self.jobs.get(entry.job);
        if std::mem::take(&mut job.stalled) {
            self.reads += job.reads;
            self.writes += job.writes;
        }
        if write {
            // A shorter block, the last of its file, is faster than the line.
            if let Some(flows) = &mut self.flows
                && result.is_ok()
                && entry.len == self.ring.plan.block_beside(entry.beside)
            {
                let flow = flows.of(entry.beside);
                if self.writes >= flow.blocks() {
                    flow.ended(entry.started.elapsed());
                }
            }
            job.writes -= 1;
            self.writes -= 1;
        } else {
            job.reads -= 1;
            self.reads -= 1;
        }
        match (write, result) {
            (true, Ok(bytes)) => self.written(chunk, bytes),
            (false, Ok(bytes)) => {
                self.walk.copying.progress.add_calls(1);
                let id = self.chunks.get(chunk).job;
                if self.stopped || self.jobs.get(id).failed.is_some() {
                    let job = self.free(chunk);
                    self.settle(job);
                } else {
                    self.chunks.get(chunk).read = bytes;
                    self.filled.push_back(chunk);
                }
            }
            (true, Err(error)) => self.write_failed(chunk, error),
            (false, Err(error)) => self.chunk_failed(chunk, error),
        }
    }

    /// A Windows server refuses the last write of an unbuffered file when it
    /// is not a whole number of sectors, so it is written again as one. A NAS
    /// takes it, which saves the slow cut at the end.
    fn write_failed(&mut self, chunk: usize, error: u32) {
        let entry = self.chunks.get(chunk);
        let job = self.jobs.get(entry.job);
        let is_odd = !(entry.writing as u64).is_multiple_of(job.align);
        if error == ERROR_INVALID_PARAMETER && is_odd && !self.stopped {
            job.in_sectors = true;
            self.filled.push_front(chunk);
        } else {
            self.chunk_failed(chunk, error);
        }
    }

    /// A chunk's write ended with `bytes` written.
    fn written(&mut self, chunk: usize, bytes: usize) {
        self.walk.copying.progress.add_calls(1);
        let entry = self.chunks.get(chunk);
        let (asked, len) = (entry.writing, entry.len as u64);
        if bytes < asked {
            return self.chunk_failed(chunk, ERROR_WRITE_FAULT);
        }
        let id = self.free(chunk);
        let job = self.jobs.get(id);
        if job.failed.is_none() {
            job.written += len;
            if let Some(current) = &job.current {
                current.set_done(job.written);
            }
            self.walk.copying.progress.add_bytes(len);
        }
        self.settle(id);
    }

    fn chunk_failed(&mut self, chunk: usize, error: u32) {
        let job = self.free(chunk);
        self.fail(job, error);
        self.settle(job);
    }

    /// Gives a chunk's place back; returns its job.
    fn free(&mut self, chunk: usize) -> usize {
        let chunk = self.chunks.remove(chunk);
        self.space.give_back(chunk.at, chunk.room);
        self.jobs.get(chunk.job).chunks -= 1;
        chunk.job
    }

    /// Stops reading a job; its chunks in flight still end.
    fn fail(&mut self, id: usize, error: u32) {
        let job = self.jobs.get(id);
        job.failed.get_or_insert(error);
        job.ranges.clear();
        self.reading.retain(|&reading| reading != id);
    }

    /// Hands a job on once nothing of it is in the buffer or in flight:
    /// written, to be closed, or failed, to be given up.
    fn settle(&mut self, id: usize) {
        let job = self.jobs.get(id);
        if job.chunks > 0 || !job.ranges.is_empty() {
            return;
        }
        let job = self.jobs.remove(id);
        let Some(error) = job.failed else {
            self.ring.shared().written.push_back(job);
            self.ring.changed.notify_one();
            return;
        };
        let given_up = self.ring.give_up(self.walk, job, error);
        let mut shared = self.ring.shared();
        shared.open -= 1;
        if let Some(handed) = given_up {
            shared.to_windows.push_back((handed, error));
        }
        drop(shared);
        self.ring.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::units;

    /// A resume keeps exactly the start of the destination that equals the
    /// source, in whole blocks, and the source's last block only when the
    /// destination holds all of it, and writes the rest again. A byte kept
    /// that differs from the source would stay wrong in the copy, and a
    /// block not kept is a block written again. The files are large enough
    /// that both are read overlapped, as the ring opens them.
    #[test]
    fn a_resume_keeps_only_the_start_that_equals_the_source() {
        const BLOCK: usize = 256 * 1024;
        let scratch = crate::tests::Scratch::new("kept");
        let size = 3 * BLOCK + 100;
        let old: Vec<u8> = (0..size as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let with = |edit: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = old.clone();
            edit(&mut bytes);
            bytes
        };
        let other_after_two = with(&|bytes| bytes[2 * BLOCK..].fill(0x5A));
        let zeros_after_two = with(&|bytes| {
            bytes[2 * BLOCK..].fill(0);
            bytes.resize(size.next_multiple_of(4096), 0);
        });
        let zero_block = with(&|bytes| bytes[BLOCK..2 * BLOCK].fill(0));
        let changed = with(&|bytes| bytes[BLOCK + 7] ^= 1);
        let grown = with(&|bytes| bytes.extend_from_slice(&[9; BLOCK]));
        let cut = with(&|bytes| bytes.truncate(2 * BLOCK + 10));
        let cases: [(&str, &[u8], &[u8], u64); 8] = [
            ("equal", &old, &old, size as u64),
            ("other bytes", &old, &other_after_two, 2 * BLOCK as u64),
            ("preset zeros", &old, &zeros_after_two, 2 * BLOCK as u64),
            ("a zero block", &old, &zero_block, BLOCK as u64),
            ("source changed", &changed, &old, BLOCK as u64),
            ("source grew", &grown, &old, 3 * BLOCK as u64),
            (
                "source shrank",
                &old[..2 * BLOCK + 100],
                &old,
                2 * BLOCK as u64 + 100,
            ),
            ("cut mid-block", &old, &cut, 2 * BLOCK as u64),
        ];
        let open = RingOpen {
            unbuffered: true,
            overlapped: true,
        };
        for (case, source, destination, kept) in cases {
            let (from, to) = (scratch.path("source"), scratch.path("destination"));
            std::fs::write(&from, source).expect("write the source");
            std::fs::write(&to, destination).expect("write the destination");
            let from_entry = open_ring_source(&units(&from), open).expect("open the source");
            let to_entry = open_ring_destination(&units(&to), open).expect("open the copy");
            let (files, io) = ([&from_entry, &to_entry], IoThreads::default());
            let found = Ring::kept(files, BLOCK, &io, &mut |_| Ok(()));
            assert_eq!(found.expect("compared"), kept, "{case}");
        }
    }
}
