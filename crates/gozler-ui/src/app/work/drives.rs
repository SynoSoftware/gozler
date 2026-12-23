//! Reads the disks of the drive cards once a second. Each disk has a call of
//! its own, so one that Windows does not answer for holds up only itself.
//! `core::drives` decides which disks are read and what the numbers mean.

use crate::core::drives::{Answer, Counters, Device, Disk, Layout, Wanted};
use crate::core::work::{Replacement, Retirement, SLOW};
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task};
use gozler_client::CancelToken;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const PERIOD: Duration = Duration::from_secs(1);

struct Reading {
    disk: u32,
    /// When to read. The worker waits for it, so no timer of the window runs
    /// for the cards.
    at: Instant,
}

struct Reader {
    disk: u32,
    task: Task<Reading, Option<Counters>>,
    wanted: bool,
    /// When the call that runs was to read; `None` once it took too long and
    /// that was said.
    due: Option<Instant>,
}

impl Reader {
    fn read(&mut self, at: Instant) {
        self.due = Some(at);
        self.task.replace(Reading {
            disk: self.disk,
            at,
        });
    }

    /// The counters, or `None` in their place when they cannot be read or the
    /// call takes too long.
    fn take(&mut self, now: Instant) -> Option<Option<Counters>> {
        if let Some((_, counters)) = self.task.take() {
            self.read(now + PERIOD);
            return Some(counters);
        }
        let late = (self.due).is_some_and(|due| now.saturating_duration_since(due) >= SLOW);
        if self.wanted && late {
            self.due = None;
            return Some(None);
        }
        None
    }
}

pub(in crate::app) struct Work {
    /// Also those that are not wanted any more whose call has not returned, so
    /// a disk that hangs never holds a second call.
    readers: Vec<Reader>,
    layout: Task<Vec<u32>, Layout>,
    waker: OpenWaker,
}

impl Work {
    pub(super) fn new(waker: OpenWaker) -> Self {
        Self {
            readers: Vec::new(),
            layout: Task::new(waker.clone(), Replacement::Cancel, read_layout).held(),
            waker,
        }
    }

    /// Reads what the cards want from now on, and stops the rest.
    pub(in crate::app) fn follow(&mut self, wanted: Wanted, now: Instant) {
        if let Some(disks) = wanted.layout {
            self.layout.replace(disks);
        }
        for reader in &mut self.readers {
            if reader.wanted && !wanted.disks.contains(&reader.disk) {
                reader.wanted = false;
                reader.task.cancel();
            }
        }
        for disk in wanted.disks {
            let known = self.readers.iter().position(|one| one.disk == disk);
            let place = known.unwrap_or_else(|| {
                self.readers.push(Reader {
                    disk,
                    task: Task::new(self.waker.clone(), Replacement::Cancel, read_counters).held(),
                    wanted: false,
                    due: None,
                });
                self.readers.len() - 1
            });
            let reader = &mut self.readers[place];
            if !reader.wanted {
                reader.wanted = true;
                reader.read(now);
            }
        }
    }

    /// What was read since the last call. Each disk whose counters came is
    /// read again a second later.
    pub(in crate::app) fn take(&mut self, now: Instant) -> Vec<Answer> {
        let layout = self.layout.take();
        let mut answers: Vec<Answer> = (layout.into_iter())
            .map(|(_, layout)| Answer::Layout(layout))
            .collect();
        for reader in &mut self.readers {
            if let Some(counters) = reader.take(now) {
                answers.push(Answer::Counters(reader.disk, counters));
            }
        }
        (self.readers).retain(|reader| reader.wanted || reader.task.is_running());
        answers
    }

    pub(super) fn take_retired(&mut self) -> Retirement {
        let mut retired = self.layout.take_retired();
        for reader in &mut self.readers {
            retired.append(reader.task.take_retired());
        }
        retired
    }

    pub(super) fn close(&mut self) -> Retirement {
        self.layout.cancel();
        let mut retired = self.layout.close_delivery();
        for mut reader in self.readers.drain(..) {
            reader.task.cancel();
            retired.append(reader.task.close_delivery());
        }
        retired
    }
}

fn read_counters(reading: Reading, _worker: &OffThread, cancel: &CancelToken) -> Option<Counters> {
    std::thread::sleep(reading.at.saturating_duration_since(Instant::now()));
    if cancel.is_cancelled() {
        return None;
    }
    let counted = gozler_winfs::disk_performance(reading.disk).ok()?;
    Some(Counters {
        bytes: counted.bytes_read.saturating_add(counted.bytes_written),
        operations: counted.reads.wrapping_add(counted.writes),
        idle: counted.idle_time,
        at: counted.query_time,
    })
}

/// Reads what is behind each drive letter, and `disks`, which can have none.
/// Nothing here asks a server or reads a disk's media.
fn read_layout(disks: Vec<u32>, _worker: &OffThread, cancel: &CancelToken) -> Layout {
    let mut letters: BTreeMap<u32, Vec<char>> =
        disks.into_iter().map(|disk| (disk, Vec::new())).collect();
    let mut servers: BTreeMap<Device, Vec<char>> = BTreeMap::new();
    for letter in crate::win::folder::drives() {
        if cancel.is_cancelled() {
            break;
        }
        match gozler_winfs::mapped_share(letter) {
            Ok(Some(share)) => {
                if let Some(server) = Device::server(&share) {
                    servers.entry(server).or_default().push(letter);
                }
            }
            Ok(None) => {
                let volume: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().collect();
                let storage = gozler_winfs::volume_storage(&volume).ok();
                for disk in storage
                    .and_then(|storage| storage.disks)
                    .into_iter()
                    .flatten()
                {
                    letters.entry(disk).or_default().push(letter);
                }
            }
            Err(_) => {}
        }
    }
    let disks = (letters.into_iter())
        .map(|(number, letters)| (number, read_disk(number, letters)))
        .collect();
    Layout { disks, servers }
}

fn read_disk(number: u32, letters: Vec<char>) -> Disk {
    let device = (gozler_winfs::disk_descriptor(number).ok())
        .and_then(|bytes| gozler_core::disk::device(&bytes).ok());
    let (bus, model, serial) = device.map_or((None, None, None), |device| {
        (Some(device.bus), device.model, device.serial)
    });
    Disk {
        letters,
        bus,
        seeks: gozler_winfs::disk_seek_penalty(number),
        model,
        serial,
    }
}
