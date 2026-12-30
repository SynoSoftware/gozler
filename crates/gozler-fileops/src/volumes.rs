//! A volume's class and disks, and the method for a pair of volumes ("The
//! Windows engine" and "The ring engine" in the spec). The choices build and
//! are tested on every OS; reading a volume is Windows only.

use crate::ring_plan::{Layout, RingPlan};
use crate::settings::{Engine, SpeedSettings};

/// The classes that decide copy plans. Ordered
/// from fastest to slowest, so the slower end of a pair decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum VolumeClass {
    Ssd,
    /// A USB bulk-only device without a seek penalty, which serves one
    /// file at a time.
    Usb,
    /// A seek penalty.
    HardDisk,
    /// A local volume that does not say whether it seeks, as behind some USB
    /// adapters.
    Unknown,
    /// [`VolumeClass::Unknown`] on a USB bulk-only device. No copy tests
    /// whether it seeks, because it serves one large file at a time either
    /// way.
    UnknownUsb,
    /// A network share, by its path. Its seek penalty cannot be read.
    Share,
}

impl VolumeClass {
    /// BetterCopy's test (`profiler.rs`): a USB device that takes one
    /// command at a time is a bulk-only device.
    pub(crate) fn of_local(seek_penalty: Option<bool>, usb_bulk_only: bool) -> VolumeClass {
        match seek_penalty {
            None if usb_bulk_only => VolumeClass::UnknownUsb,
            None => VolumeClass::Unknown,
            Some(true) => VolumeClass::HardDisk,
            Some(false) if usb_bulk_only => VolumeClass::Usb,
            Some(false) => VolumeClass::Ssd,
        }
    }

    /// Whether its number of files at once is only where a copy starts to
    /// search for the fastest one ([`crate::at_once`]).
    pub(crate) fn is_searched(self) -> bool {
        self.is_unknown() || self == VolumeClass::Share
    }

    /// Whether it is a local volume that seeks, or may.
    pub(crate) fn may_seek(self) -> bool {
        self.is_unknown() || self == VolumeClass::HardDisk
    }

    /// Whether it is a local volume that does not say whether it seeks.
    pub(crate) fn is_unknown(self) -> bool {
        matches!(self, VolumeClass::Unknown | VolumeClass::UnknownUsb)
    }
}

/// The most bytes that a file holds on the file system `name`, as Windows
/// names it: FAT and FAT32 keep a file's size in 32 bits, so a larger file
/// cannot exist there, and exFAT and the others have no limit that a copy
/// meets.
pub(crate) fn max_file_size(file_system: &str) -> Option<u64> {
    fat_or_fat32(file_system).then_some(u64::from(u32::MAX))
}

/// Whether `file_system`, as Windows names it, is FAT or FAT32, and not exFAT.
fn fat_or_fat32(file_system: &str) -> bool {
    matches!(file_system.to_ascii_uppercase().as_str(), "FAT" | "FAT32")
}

/// A physical device counted once in a transfer's admission.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Disk {
    /// As in `\\.\PhysicalDrive0`.
    Number(u32),
    /// A share counts as one disk, named by its server, folded.
    Server(Vec<u16>),
    /// A volume whose disks cannot be read counts as a disk of its own.
    Volume(Vec<u16>),
}

/// What an operation reads about one volume at prepare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Volume {
    pub(crate) class: VolumeClass,
    pub(crate) disks: Vec<Disk>,
    /// It keeps local time, as FAT and FAT32 do, so that after a clock
    /// change Windows reads each of its times an hour off. exFAT keeps the
    /// offset beside each time. A share is not asked, and a server does not
    /// say that the drive it shares is FAT.
    pub(crate) local_time: bool,
}

impl Volume {
    /// Whether it is on disks of this PC, and not on a server or a drive that a
    /// program makes, such as rclone's. Windows itself then keeps to a
    /// handle's sharing, and nobody changes the files behind its back.
    pub(crate) fn is_local(&self) -> bool {
        (self.disks.iter()).all(|disk| matches!(disk, Disk::Number(_)))
    }

    pub(crate) fn layout(&self, other: &Volume) -> Layout {
        if self.disks.iter().any(|disk| other.disks.contains(disk)) {
            Layout::OneDisk
        } else {
            Layout::TwoDisks
        }
    }
}

/// Which ends of a copy are local ([`Volume::is_local`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Local {
    pub(crate) source: bool,
    pub(crate) destination: bool,
}

/// The size from which a file is large on a volume that seeks, or may: a
/// disk of 180 MB/s with 10 ms for a jump copies files of 4 MB and more fastest
/// one at a time, and smaller ones as fast with 16 at once.
const MAYBE_SEEKS: u64 = 4 * 1024 * 1024;

/// How a copy runs between a pair of volumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CopyPlan {
    /// Workers for files that are not large.
    pub(crate) workers: usize,
    /// From this size a file is large.
    pub(crate) large_from: u64,
    /// How many large files run at once on their own lane beside the workers.
    pub(crate) large_lane: usize,
    /// Whether a large file runs without any other file, because a volume
    /// seeks, or may.
    pub(crate) large_alone: bool,
    /// Whether the two numbers are only where the copy starts to search for
    /// the fastest ones ([`crate::at_once`]).
    pub(crate) searches: bool,
    /// Whether an end is a share, where the round trips of many files overlap.
    pub(crate) has_share: bool,
    /// From this size a file is copied unbuffered; `None` on a share, where
    /// every file is buffered so the round trips of one file overlap
    /// another's.
    pub(crate) unbuffered_from: Option<u64>,
    /// The size of the pieces in which `CopyFile2` copies an unbuffered file;
    /// `None` leaves it to Windows, whose small pieces let the read of one
    /// overlap the write of another.
    pub(crate) piece: Option<u32>,
    /// The ring's profile for this pair: the files the settings give it, and
    /// the files Continue resumes. From an SSD to a share it copies the large
    /// files, because `CopyFile2` lets so much of one stand in line that the
    /// small files beside it nearly stop. It never reads from a share: buffered
    /// reads from there read ahead, and AngelCOPY measured its ring 30 times
    /// slower between shares.
    pub(crate) ring: Option<RingPlan>,
    /// The ends of unknown kind that a copy tests ([`CopyPlan::tested`]);
    /// `None` when each end says what it is, or the plan is cautious anyway.
    pub(crate) untested: Option<Untested>,
}

/// The local ends of a pair that do not say whether they seek, and what the
/// plan gives large files when a copy finds that none of them does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Untested {
    pub(crate) source: bool,
    pub(crate) destination: bool,
    large_from: u64,
    large_lane: usize,
    unbuffered_from: Option<u64>,
}

/// The pieces of a copy within one disk that seeks, or may: the disk jumps
/// between the two files twice for each piece.
const ONE_DISK_PIECE: u32 = 32 * 1024 * 1024;

/// The size of the pieces for a file of `size` bytes, at most `most` bytes each.
/// Windows writes also the last piece at its full size and then cuts the file,
/// so equal pieces write the least beyond its end.
pub(crate) fn even_piece(size: u64, most: u32) -> u32 {
    const STEP: u64 = 1024 * 1024;
    let most = u64::from(most);
    let pieces = size.div_ceil(most).max(1);
    let piece = size.div_ceil(pieces).next_multiple_of(STEP).min(most);
    u32::try_from(piece.max(STEP)).expect("a piece is at most `most`, a u32")
}

/// Between SSDs a smaller file is copied through Windows' cache, which returns
/// while the SSD still writes. Unbuffered, a few such files took many times as
/// long as robocopy's buffered copy.
const SSD_UNBUFFERED_FROM: u64 = 256 * 1024 * 1024;

impl CopyPlan {
    /// The plan of the slower of the two `ends`, the source and the
    /// destination, without what the faster one cannot take either.
    pub(crate) fn between(
        ends: [VolumeClass; 2],
        settings: &SpeedSettings,
        layout: Layout,
    ) -> CopyPlan {
        let mut plan = CopyPlan::of(ends, settings, layout);
        let unknown = ends.map(|class| class == VolumeClass::Unknown);
        let steady = ends.map(|class| match class {
            VolumeClass::Unknown => VolumeClass::Ssd,
            class => class,
        });
        // To a share and from one every file is buffered, so none shows the
        // drive, and a hard disk seeks for certain.
        let is_cautious = plan.has_share || steady.iter().any(|class| class.may_seek());
        if unknown.contains(&true) && !is_cautious {
            let steady = CopyPlan::of(steady, settings, layout);
            plan.untested = Some(Untested {
                source: unknown[0],
                destination: unknown[1],
                large_from: steady.large_from,
                large_lane: steady.large_lane,
                unbuffered_from: steady.unbuffered_from,
            });
        }
        plan
    }

    /// The plan once a copy has found that neither end of `untested` seeks:
    /// large files as between SSDs. The other files keep their number and its
    /// search, and the ring its profile.
    pub(crate) fn tested(self, untested: Untested) -> CopyPlan {
        CopyPlan {
            large_from: untested.large_from,
            large_lane: untested.large_lane,
            large_alone: false,
            unbuffered_from: untested.unbuffered_from,
            piece: None,
            untested: None,
            ..self
        }
    }

    fn of(ends: [VolumeClass; 2], settings: &SpeedSettings, layout: Layout) -> CopyPlan {
        let [source, destination] = ends;
        let mut plan = CopyPlan::new(source.max(destination), settings, layout);
        match source.min(destination) {
            VolumeClass::Usb => plan.workers = plan.workers.min(settings.workers.usb.get()),
            faster if faster.may_seek() => {
                plan.large_lane = 1;
                plan.large_alone = true;
            }
            _ => {}
        }
        if ends == [VolumeClass::Ssd, VolumeClass::Share] {
            plan.ring = Some(RingPlan::share(plan.large_from));
        }
        plan
    }

    /// `pair` is the slower class of the two ends, and `layout` says whether
    /// they share a physical disk.
    pub(crate) fn new(pair: VolumeClass, settings: &SpeedSettings, layout: Layout) -> CopyPlan {
        let workers = settings.workers.of(pair).get();
        let searches = pair.is_searched();
        let limit = settings.large_file_limit.bytes();
        match pair {
            VolumeClass::Share => CopyPlan {
                workers,
                large_from: limit.min(MAYBE_SEEKS),
                large_lane: 2,
                large_alone: false,
                searches,
                has_share: true,
                unbuffered_from: None,
                piece: None,
                ring: None,
                untested: None,
            },
            VolumeClass::HardDisk | VolumeClass::Unknown | VolumeClass::UnknownUsb => CopyPlan {
                workers,
                large_from: limit.min(MAYBE_SEEKS),
                large_lane: 1,
                large_alone: true,
                searches,
                has_share: false,
                unbuffered_from: Some(limit),
                piece: (layout == Layout::OneDisk).then_some(ONE_DISK_PIECE),
                ring: Some(RingPlan::hard_disk(
                    settings.ring_hard_disk,
                    layout,
                    settings.hard_disk == Engine::Ring,
                )),
                untested: None,
            },
            VolumeClass::Usb | VolumeClass::Ssd => CopyPlan {
                workers,
                large_from: limit,
                // One large copy reads and writes in turn, so on an SSD a
                // second one writes while the first reads. A USB bulk-only
                // drive takes one command at a time.
                large_lane: if pair == VolumeClass::Ssd { 2 } else { 1 },
                large_alone: false,
                searches,
                has_share: false,
                unbuffered_from: Some(if pair == VolumeClass::Ssd {
                    limit.max(SSD_UNBUFFERED_FROM)
                } else {
                    limit
                }),
                piece: None,
                ring: Some(RingPlan::ssd(
                    settings.ring_ssd,
                    (settings.large_between_ssds == Engine::Ring).then_some(limit),
                )),
                untested: None,
            },
        }
    }
}

#[cfg(windows)]
pub(crate) use read::{SHOWS_SEEKS_FROM, drives, read_volume, seeks};

#[cfg(windows)]
mod read {
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{FileExt, OpenOptionsExt};
    use std::time::{Duration, Instant};

    use super::{Disk, Volume, VolumeClass, fat_or_fat32};
    use crate::at_once::Drive;
    use crate::identity::BACKSLASH;
    use crate::names::fold;
    use crate::settings::CopyWorkers;
    use gozler_core::alarm::disk_key;
    use gozler_winfs::{Access, Reparse, open_entry};

    /// `STORAGE_BUS_TYPE`'s USB.
    const BUS_USB: i32 = 7;

    /// A file from this size shows whether its drive seeks ([`seeks`]): the
    /// places that the test reads are then too far apart for a drive to have
    /// read ahead from one to the next.
    pub(crate) const SHOWS_SEEKS_FROM: u64 = 8 * 1024 * 1024;

    /// A read after a jump that takes this much longer than the read of the
    /// block behind it waited for the drive to seek. A drive that does not
    /// seek takes a tenth of it for either.
    const SEEK: Duration = Duration::from_millis(2);

    /// `FILE_FLAG_NO_BUFFERING`.
    const NO_BUFFERING: u32 = 0x2000_0000;

    /// Whether the drive that holds the file at `path` seeks. The file has
    /// `size` bytes, at least [`SHOWS_SEEKS_FROM`], and its data is on the
    /// drive, where this reads it without Windows' cache: a block at each of
    /// five places far apart, and the block behind each, which no drive seeks
    /// for. Three of the five decide, because another program can delay a
    /// read. A file that cannot be read counts as one on a drive that seeks.
    pub(crate) fn seeks(path: &[u16], size: u64) -> bool {
        const BLOCK: u64 = 4096;
        let test = || -> io::Result<bool> {
            let file = (OpenOptions::new().read(true))
                .custom_flags(NO_BUFFERING)
                .open(OsString::from_wide(path))?;
            // A read without the cache needs memory at a multiple of the
            // drive's sector size.
            let mut space = vec![0u8; 2 * BLOCK as usize];
            let start = space.as_ptr().align_offset(BLOCK as usize);
            let block = (start.checked_add(BLOCK as usize))
                .and_then(|end| space.get_mut(start..end))
                .ok_or_else(|| io::Error::other("no aligned block"))?;
            let mut read = |offset: u64| -> io::Result<Duration> {
                let began = Instant::now();
                file.seek_read(block, offset)?;
                Ok(began.elapsed())
            };
            let (mut slow, mut fast) = (0, 0);
            // Each place is behind or far ahead of the one before.
            for eighth in [5, 1, 4, 0, 3] {
                let place = size / 8 * eighth / BLOCK * BLOCK;
                let jump = read(place)?;
                let behind = read(place + BLOCK)?;
                if jump >= behind + SEEK {
                    slow += 1;
                } else {
                    fast += 1;
                }
                if slow == 3 || fast == 3 {
                    break;
                }
            }
            Ok(slow > fast)
        };
        test().unwrap_or(true)
    }

    /// The disks of `volume`, which `storage` describes, each under a name that
    /// a restart does not change. Windows can give a disk another number, so
    /// one without a serial number goes by the volume.
    pub(crate) fn drives(volume: &[u16], storage: &Volume, workers: &CopyWorkers) -> Vec<Drive> {
        let name = |disk: &Disk| {
            let own = match disk {
                Disk::Number(number) => gozler_winfs::disk_descriptor(*number)
                    .ok()
                    .and_then(|bytes| gozler_core::disk::device(&bytes).ok()?.serial)
                    .map(|serial| disk_key(&serial)),
                Disk::Server(server) => Some(format!(r"\\{}", String::from_utf16_lossy(server))),
                Disk::Volume(_) => None,
            };
            own.unwrap_or_else(|| String::from_utf16_lossy(volume))
        };
        (storage.disks.iter())
            .map(|disk| Drive {
                disk: disk.clone(),
                name: name(disk),
                class: storage.class,
                usual: workers.of(storage.class),
            })
            .collect()
    }

    /// Reads a volume named by an identity's volume part: `\\?\Volume{...}`
    /// or `\\?\UNC\server\share`.
    pub(crate) fn read_volume(volume: &[u16]) -> Volume {
        let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        if let Some(share) = volume.strip_prefix(&unc[..]) {
            let server = share.split(|&unit| unit == u16::from(b'\\')).next();
            return Volume {
                class: VolumeClass::Share,
                disks: vec![Disk::Server(fold(server.unwrap_or(share)))],
                local_time: false,
            };
        }
        let mut root = volume.to_vec();
        root.push(BACKSLASH);
        let local_time = open_entry(&root, Access::Inspect, Reparse::Follow)
            .and_then(|root| root.file_system_name())
            .is_ok_and(|name| fat_or_fat32(&name));
        // The drives that hold a virtual disk's file do its work, so their
        // answers count and not its own. That file can be on a virtual disk too.
        if let Some(host) = gozler_winfs::host_volume(volume) {
            return Volume {
                local_time,
                ..read_volume(&host)
            };
        }
        let Ok(storage) = gozler_winfs::volume_storage(volume) else {
            return Volume {
                class: VolumeClass::Unknown,
                disks: vec![Disk::Volume(volume.to_vec())],
                local_time,
            };
        };
        let usb_bulk_only = storage
            .device
            .is_some_and(|device| device.bus_type == BUS_USB && !device.command_queueing);
        let disks = match storage.disks {
            Some(disks) if !disks.is_empty() => disks.into_iter().map(Disk::Number).collect(),
            _ => vec![Disk::Volume(volume.to_vec())],
        };
        Volume {
            class: VolumeClass::of_local(storage.seek_penalty, usb_bulk_only),
            disks,
            local_time,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the file systems with 32-bit sizes limit a file. exFAT must not
    /// be mistaken for FAT, or a 5 GB file would be refused on a drive that
    /// holds it.
    #[test]
    fn only_fat_and_fat32_limit_a_file_to_4_gib() {
        let limit = Some(4 * 1024 * 1024 * 1024 - 1);
        assert_eq!(max_file_size("FAT32"), limit);
        assert_eq!(max_file_size("fat"), limit);
        for unlimited in ["exFAT", "NTFS", "ReFS", ""] {
            assert_eq!(max_file_size(unlimited), None, "{unlimited}");
        }
    }

    /// The plan for each class: a share buffered, a hard disk 4 small files at
    /// a time, a share and an unknown disk with a search for the number, and a
    /// large file alone on a hard disk and an unknown one, and beside the
    /// workers on the others; with the ring chosen, a hard disk's every file in
    /// FastCopy's profile, an SSD's large files in AngelCOPY's, and those from
    /// an SSD to a share in the share's. Without the ring chosen, the ring's
    /// profile stays for the files Continue resumes, and gets no other file. A
    /// wrong plan makes a hard disk seek between files, reads a share
    /// unbuffered through the ring, or gives the ring files the settings give
    /// the Windows engine.
    #[test]
    fn each_volume_class_gets_its_method() {
        let settings = SpeedSettings::automatic();
        let plan = |class| CopyPlan::new(class, &settings, Layout::TwoDisks);
        let (limit, maybe_seeks) = (32 * 1024 * 1024, 4 * 1024 * 1024);
        let at_once = |class| {
            let plan = plan(class);
            (plan.workers, plan.large_lane, plan.large_alone)
        };
        assert_eq!(at_once(VolumeClass::Share), (16, 2, false));
        assert_eq!(at_once(VolumeClass::Unknown), (16, 1, true));
        assert_eq!(at_once(VolumeClass::HardDisk), (4, 1, true));
        assert_eq!(at_once(VolumeClass::Usb), (2, 1, false));
        // An SSD's workers follow the processors of the PC.
        let (_, large_lane, large_alone) = at_once(VolumeClass::Ssd);
        assert_eq!((large_lane, large_alone), (2, false));
        let searches = |class| plan(class).searches;
        assert!(searches(VolumeClass::Share) && searches(VolumeClass::Unknown));
        assert!(!searches(VolumeClass::HardDisk) && !searches(VolumeClass::Ssd));
        let sizes = |class| {
            let plan = plan(class);
            (plan.large_from, plan.unbuffered_from)
        };
        assert_eq!(sizes(VolumeClass::Share), (maybe_seeks, None));
        assert_eq!(sizes(VolumeClass::HardDisk), (maybe_seeks, Some(limit)));
        // Between SSDs the cache takes a large file under 256 MiB.
        assert_eq!(sizes(VolumeClass::Ssd), (limit, Some(256 * 1024 * 1024)));
        assert_eq!(sizes(VolumeClass::Usb), (limit, Some(limit)));
        for class in [VolumeClass::HardDisk, VolumeClass::Ssd] {
            let plan = plan(class);
            assert!(!plan.has_share, "{class:?}");
            let ring = plan.ring.expect("the ring for Continue");
            assert_eq!(ring.from, None, "{class:?}");
        }
        // Windows' own pieces make a hard disk that copies to itself jump so
        // often that the copy takes twice as long. Between two disks they let a
        // read overlap a write.
        assert_eq!(plan(VolumeClass::HardDisk).piece, None);
        let one_disk = |class| CopyPlan::new(class, &settings, Layout::OneDisk).piece;
        assert_eq!(even_piece(33 << 20, ONE_DISK_PIECE), 17 << 20);
        assert_eq!(even_piece((64 << 20) + 1, ONE_DISK_PIECE), 22 << 20);
        assert_eq!(one_disk(VolumeClass::HardDisk), Some(32 * 1024 * 1024));
        assert_eq!(one_disk(VolumeClass::Ssd), None);
        // The share's plan alone would read the hard disk with 18 files at once,
        // and would give a USB drive that serves one file at a time 16.
        let between = |ends| {
            let plan = CopyPlan::between(ends, &settings, Layout::TwoDisks);
            (plan.workers, plan.large_lane, plan.large_alone)
        };
        let share = VolumeClass::Share;
        assert_eq!(between([VolumeClass::HardDisk, share]), (16, 1, true));
        assert_eq!(between([share, VolumeClass::Usb]), (2, 2, false));
        assert_eq!(between([VolumeClass::Ssd, share]), (16, 2, false));
        // A ring that reads a share is up to 30 times slower, and one beside a
        // hard disk's small files makes it seek.
        let ring_from = |ends| {
            let ring = CopyPlan::between(ends, &settings, Layout::TwoDisks).ring;
            ring.and_then(|ring| ring.from)
        };
        assert_eq!(ring_from([VolumeClass::Ssd, share]), Some(maybe_seeks));
        for source in [share, VolumeClass::HardDisk] {
            assert_eq!(ring_from([source, share]), None);
        }
        assert_eq!(ring_from([share, VolumeClass::Ssd]), None);
        let ring = SpeedSettings {
            large_between_ssds: Engine::Ring,
            hard_disk: Engine::Ring,
            ..SpeedSettings::automatic()
        };
        let ring_plan = |class, layout| CopyPlan::new(class, &ring, layout).ring;
        assert_eq!(ring_plan(VolumeClass::Share, Layout::OneDisk), None);
        let hard_disk = ring_plan(VolumeClass::HardDisk, Layout::OneDisk).expect("the ring");
        assert_eq!(
            (hard_disk.from, hard_disk.one_disk, hard_disk.buffer),
            (Some(0), true, 256 * 1024 * 1024)
        );
        let ssd = ring_plan(VolumeClass::Ssd, Layout::OneDisk).expect("the ring");
        assert_eq!(
            (ssd.from, ssd.one_disk, ssd.buffer, ssd.open_files),
            (Some(limit), false, 64 * 1024 * 1024, 1)
        );
        assert_eq!(VolumeClass::of_local(None, false), VolumeClass::Unknown);
        assert_eq!(VolumeClass::of_local(Some(false), true), VolumeClass::Usb);
        assert_eq!(VolumeClass::Ssd.max(VolumeClass::Share), VolumeClass::Share);
    }

    /// A copy tests only the ends of unknown kind, and only where the answer
    /// can change the plan. A test beside a hard disk would let two large
    /// files seek on it, and one beside a share would read a file whose data
    /// Windows still holds.
    #[test]
    fn only_a_pair_whose_unknown_ends_decide_is_tested() {
        let settings = SpeedSettings::automatic();
        let (ssd, unknown) = (VolumeClass::Ssd, VolumeClass::Unknown);
        let plan = |ends| CopyPlan::between(ends, &settings, Layout::TwoDisks);
        let tested = |ends| (plan(ends).untested).map(|ends| (ends.source, ends.destination));
        assert_eq!(tested([unknown, unknown]), Some((true, true)));
        assert_eq!(tested([ssd, unknown]), Some((false, true)));
        let stick = VolumeClass::of_local(None, true);
        for cautious in [VolumeClass::HardDisk, VolumeClass::Share, stick] {
            assert_eq!(tested([unknown, cautious]), None, "{cautious:?}");
        }
        assert_eq!(tested([ssd, ssd]), None);
        let first = plan([ssd, unknown]);
        let then = first.tested(first.untested.expect("an unknown end"));
        let large = |plan: CopyPlan| (plan.large_from, plan.large_lane, plan.large_alone);
        assert_eq!(large(then), large(plan([ssd, ssd])));
        assert_eq!(then.unbuffered_from, plan([ssd, ssd]).unbuffered_from);
    }
}
