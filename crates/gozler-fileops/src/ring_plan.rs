//! The ring engine's decisions, which build and are tested on every OS: its
//! three profiles, how much is in flight to a share, and which parts of the
//! buffer are free. The run is `copy::ring`.
//!
//! The ring is Gozler's own copy loop, from FastCopy's and AngelCOPY's
//! designs (spec, "The ring engine"); their code is not used. AngelCOPY's
//! `RingCopyFile` copies one file at a time through 8 blocks of 8 MiB, and
//! each block is written as soon as it is read. FastCopy's hard-disk mode
//! shares one large buffer between every file, opens files ahead on 16
//! threads, and on one physical disk reads until the buffer is full and
//! then writes all of it, so the disk seeks once per buffer and not once
//! per block.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::time::Duration;

use crate::settings::{RingHardDisk, RingSsd};

/// Files of this size and more use overlapped I/O; smaller ones read and
/// write synchronously.
pub(crate) const OVERLAPPED_FROM: u64 = 512 * 1024;

/// The physical disks of the two ends of a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    OneDisk,
    TwoDisks,
}

/// How the ring runs for a pair of volumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RingPlan {
    /// Files of this size and more go to the ring; smaller ones to the
    /// Windows engine's workers. `None` when the settings choose the Windows
    /// engine for the pair: the ring then copies only the files that
    /// Continue resumes, because only it resumes inside a file.
    pub(crate) from: Option<u64>,
    /// The size of a block, except beside small files to a share
    /// ([`RingPlan::block_beside`]).
    pub(crate) block: usize,
    pub(crate) reads: usize,
    pub(crate) writes: usize,
    pub(crate) buffer: usize,
    /// Read until the buffer is full, then write all of it.
    pub(crate) one_disk: bool,
    /// Threads that open and close files around the loop.
    pub(crate) openers: usize,
    /// The most files open at once.
    pub(crate) open_files: usize,
    /// The files go to a share. The ring then finds by itself how much it has
    /// in flight ([`Flow`]), up to `writes` blocks, and `CopyFile2` copies
    /// each file that the ring would copy with another result.
    pub(crate) to_share: bool,
}

impl RingPlan {
    /// AngelCOPY's profile, for files of `from` bytes and more: its blocks in
    /// flight are its whole buffer, so each block is reading or writing.
    pub(crate) fn ssd(settings: RingSsd, from: Option<u64>) -> RingPlan {
        let block = settings.block.bytes() as usize;
        let in_flight = settings.in_flight.get();
        RingPlan {
            from,
            block,
            reads: in_flight,
            writes: in_flight,
            buffer: block * in_flight,
            one_disk: false,
            openers: 1,
            open_files: 1,
            to_share: false,
        }
    }

    /// FastCopy's hard-disk profile, for every file when `chosen`.
    pub(crate) fn hard_disk(settings: RingHardDisk, layout: Layout, chosen: bool) -> RingPlan {
        let buffer = settings.buffer.bytes() as usize;
        RingPlan {
            from: chosen.then_some(0),
            // A block never exceeds the buffer it is read into.
            block: (settings.block.bytes() as usize).min(buffer),
            reads: settings.in_flight.get(),
            writes: settings.in_flight.get(),
            buffer,
            one_disk: layout == Layout::OneDisk,
            openers: 16,
            open_files: 256,
            to_share: false,
        }
    }

    /// The profile of a share, for files of `from` bytes and more. It sends one
    /// file at a time. The other open files are ready to follow.
    pub(crate) fn share(from: u64) -> RingPlan {
        RingPlan {
            from: Some(from),
            block: 1024 * 1024,
            reads: 8,
            writes: MOST_TO_SHARE / BLOCK_BESIDE,
            buffer: 64 * 1024 * 1024,
            one_disk: false,
            openers: 4,
            open_files: 4,
            to_share: true,
        }
    }

    /// The most reads and writes in flight. What a stalled file has in flight
    /// to a share does not count toward the limits of the next one.
    pub(crate) fn slots(&self) -> usize {
        let files = if self.to_share { self.open_files } else { 1 };
        files * (self.reads + self.writes)
    }

    /// The size of the next block to read. `beside` tells whether small files are
    /// copied too: to a share, each of their requests waits behind the blocks in
    /// flight. A large block costs the processor less.
    pub(crate) fn block_beside(&self, beside: bool) -> usize {
        if self.to_share && beside {
            BLOCK_BESIDE
        } else {
            self.block
        }
    }

    /// The most blocks of `block` bytes of one file that wait in the buffer for
    /// their write. To a share they are few, because large ones go out before
    /// the small ones that follow when a small file starts, and the next file
    /// needs room when one stalls.
    pub(crate) fn ahead(&self, block: usize) -> usize {
        if self.to_share {
            4 * 1024 * 1024 / block
        } else {
            usize::MAX
        }
    }
}

const BLOCK_BESIDE: usize = 64 * 1024;

/// The most bytes in flight to a share, which fill a line of 1 Gbit/s to a
/// server 60 ms away.
const MOST_TO_SHARE: usize = 8 * 1024 * 1024;

/// How many blocks wait in line at the server or before it: enough that the
/// line never runs empty, and few because each request of a small file waits
/// behind them.
const WAITING: RangeInclusive<f64> = 2.0..=4.0;

/// How many blocks are in flight to a share, by the rule of TCP Vegas. The
/// fastest block so far waited behind no other. What a block takes longer it
/// waited, which tells how many of the blocks in flight only stand in line.
/// So a distant server gets as many as fill its line, and a near one no queue.
#[derive(Debug)]
pub(crate) struct Flow {
    blocks: usize,
    most: usize,
    fastest: Duration,
    /// The fastest block of this round, so that a slow one alone changes
    /// nothing. A round is as many blocks as are in flight.
    round: Duration,
    /// The blocks of this round that did not end yet.
    left: usize,
    /// Too few blocks waited in every round so far, so each doubles them.
    doubles: bool,
}

impl Flow {
    /// For blocks of `block` bytes, because a larger one takes longer.
    pub(crate) fn new(block: usize) -> Flow {
        let most = MOST_TO_SHARE / block;
        let blocks = 8.min(most);
        Flow {
            blocks,
            most,
            fastest: Duration::MAX,
            round: Duration::MAX,
            left: blocks,
            doubles: true,
        }
    }

    /// How many blocks may be in flight now.
    pub(crate) fn blocks(&self) -> usize {
        self.blocks
    }

    /// Counts a whole block that took `took` while as many as allowed were in
    /// flight.
    pub(crate) fn ended(&mut self, took: Duration) {
        self.fastest = self.fastest.min(took);
        self.round = self.round.min(took);
        self.left -= 1;
        if self.left > 0 {
            return;
        }
        let unhindered = self.fastest.as_secs_f64() / self.round.as_secs_f64();
        let waiting = self.blocks as f64 * (1.0 - unhindered);
        let too_few = waiting < *WAITING.start();
        self.doubles &= too_few;
        if self.doubles {
            self.blocks *= 2;
        } else if too_few {
            self.blocks += 1;
        } else if waiting > *WAITING.end() {
            self.blocks -= 1;
        }
        self.blocks = self.blocks.min(self.most);
        self.left = self.blocks;
        self.round = Duration::MAX;
    }
}

pub(crate) fn round_up(value: u64, to: u64) -> u64 {
    value.div_ceil(to) * to
}

/// Whether a file of `size` bytes is written unbuffered: from 64 KB, or
/// FastCopy's 128 KB on FAT, because a small unbuffered write waits for
/// the disk.
pub(crate) fn destination_unbuffered(size: u64, fat: bool) -> bool {
    size >= if fat { 128 * 1024 } else { 64 * 1024 }
}

/// The ranges a clone covers: the whole file rounded up to a cluster, in
/// ranges under 4 GB, the largest that Windows clones at once.
pub(crate) fn clone_ranges(size: u64, cluster: u64) -> Vec<(u64, u64)> {
    let total = round_up(size, cluster);
    let most = (1u64 << 32) - cluster;
    let mut ranges = Vec::new();
    let mut at = 0;
    while at < total {
        let len = (total - at).min(most);
        ranges.push((at, len));
        at += len;
    }
    ranges
}

/// The free parts of the buffer, first fit, so blocks of one size reuse
/// each other's place as AngelCOPY's slots do, and small files pack
/// together as in FastCopy's buffer.
#[derive(Debug)]
pub(crate) struct Space {
    /// Offset to length.
    free: BTreeMap<usize, usize>,
}

impl Space {
    pub(crate) fn new(capacity: usize) -> Space {
        Space {
            free: BTreeMap::from([(0, capacity)]),
        }
    }

    /// The offset of `len` free bytes, now taken.
    pub(crate) fn take(&mut self, len: usize) -> Option<usize> {
        let (&at, &room) = self.free.iter().find(|&(_, &room)| room >= len)?;
        self.free.remove(&at);
        if room > len {
            self.free.insert(at + len, room - len);
        }
        Some(at)
    }

    pub(crate) fn give_back(&mut self, at: usize, len: usize) {
        let (mut at, mut len) = (at, len);
        if let Some((&before, &room)) = self.free.range(..at).next_back()
            && before + room == at
        {
            self.free.remove(&before);
            at = before;
            len += room;
        }
        if let Some(room) = self.free.remove(&(at + len)) {
            len += room;
        }
        self.free.insert(at, len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blocks of `block` bytes in flight, after many of them, to a server
    /// that answers after `distance`, over a line of 1 Gbit/s. Every hundredth
    /// block takes a second, as when the server pauses.
    fn settled(distance: Duration, block: usize) -> usize {
        let line = Duration::from_nanos(9 * block as u64);
        let mut flow = Flow::new(block);
        flow.ended(distance + line);
        for block in 1..3_000 {
            let took = if block % 100 == 0 {
                Duration::from_secs(1)
            } else {
                (distance + line).max(line * flow.blocks() as u32)
            };
            flow.ended(took);
        }
        flow.blocks()
    }

    /// A fixed number of blocks is wrong for one of two servers: it leaves the
    /// line to a distant one half empty, or lets the small files beside it
    /// wait behind a queue at a near one.
    #[test]
    fn a_distant_server_gets_a_full_line_and_a_near_one_a_short_queue() {
        let near = Duration::from_millis(1);
        let (small, large) = (64 * 1024, 1024 * 1024);
        assert!((4..=8).contains(&settled(near, small)));
        assert!((3..=6).contains(&settled(near, large)));
        // 51 small blocks, or 4 large ones, fill the line for 30 ms.
        let distant = Duration::from_millis(30);
        assert!((52..=60).contains(&settled(distant, small)));
        assert!((6..=8).contains(&settled(distant, large)));
    }
}
