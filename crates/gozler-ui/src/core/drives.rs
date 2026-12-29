//! The drive cards of the File operations page: how busy each disk and each
//! server is that the queue uses, so the person knows whether a slow copy can
//! go faster. The window reads the disks and places the cards; this module
//! decides what is read and what a card says.

use super::commands::{Mark, MenuNode};
use super::glyph::Glyph;
use super::text::{Numbers, Strings};
use gozler_core::alarm::disk_key;
use gozler_core::disk::BUS_NVME;
use gozler_fileops::{AtOnce, Count, Origin};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// Microsoft calls a disk fully used that was idle for a smaller part of the
/// second than this.
const BUSY_IDLE: f64 = 0.10;
/// A full disk stays full until it is idle for this part, so its color does
/// not flicker.
const RESTED_IDLE: f64 = 0.20;
/// The part of its peak that a disk without a seek penalty also reaches when
/// it is full.
const FULL: f64 = 0.90;
/// Such a disk stays full until it falls below this part of its peak.
const STILL_FULL: f64 = 0.80;
/// Below this part of its best speed a full drive is overloaded.
const GOOD_SPEED: f64 = 0.50;
/// The average bytes of an operation from which a second shows what speed the
/// disk can reach. Small files say nothing about it.
const LARGE_OPERATION: f64 = 128.0 * 1024.0;
/// How far apart two readings are that count as one second. A clock that was
/// set or a computer that slept must not make a peak, which stays.
const SECOND: RangeInclusive<Duration> = Duration::from_millis(900)..=Duration::from_secs(5);

const MB: f64 = 1024.0 * 1024.0;

/// What one card stands for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Device {
    /// A physical disk, by the number that Windows gave it.
    Disk(u32),
    /// A server, by its name in lower case; [`Device::server`] makes it.
    Server(String),
    /// A volume whose disks cannot be read, as the person knows it, such as
    /// "E:".
    Volume(String),
}

impl Device {
    /// The server of a share such as `\\nas\media`.
    pub(crate) fn server(share: &str) -> Option<Device> {
        let name = share.strip_prefix(r"\\")?.split('\\').next()?;
        (!name.is_empty()).then(|| Device::Server(name.to_lowercase()))
    }
}

/// Which way the queue moves data, which the arrow shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Flow {
    Read,
    Write,
    Both,
}

/// What an operation needs of a device now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Need {
    Used {
        /// `None` for a delete, which moves no data.
        flow: Option<Flow>,
        /// The bytes a second that Gozler copies there, once they are known.
        copied: Option<f64>,
    },
    /// It does not answer, and the operation waits for it.
    Silent,
    /// The operation waits for its turn there.
    Awaited,
}

impl Need {
    /// What two needs of the same device are together.
    pub(crate) fn join(self, other: Need) -> Need {
        match (self, other) {
            (Need::Silent, _) | (_, Need::Silent) => Need::Silent,
            (
                Need::Used { flow, copied },
                Need::Used {
                    flow: other_flow,
                    copied: other_copied,
                },
            ) => Need::Used {
                flow: either(flow, other_flow, |a, b| if a == b { a } else { Flow::Both }),
                copied: either(copied, other_copied, |a, b| a + b),
            },
            (used, Need::Awaited) | (Need::Awaited, used) => used,
        }
    }
}

fn either<T>(a: Option<T>, b: Option<T>, join: impl FnOnce(T, T) -> T) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(join(a, b)),
        (a, b) => a.or(b),
    }
}

/// One device of one operation that the queue still has work for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Use {
    pub(crate) device: Device,
    /// The same device as the queue names it.
    pub(crate) in_queue: gozler_fileops::Disk,
    /// The drive letters that the operation names there. They show until
    /// [`Layout`] tells every letter.
    pub(crate) letters: Vec<char>,
    pub(crate) need: Need,
    /// The operation's name, such as "Copy Music".
    pub(crate) operation: String,
}

/// What Windows says of one physical disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Disk {
    /// The letters of the volumes on it, in the order of the alphabet.
    pub(crate) letters: Vec<char>,
    /// `STORAGE_BUS_TYPE`.
    pub(crate) bus: Option<i32>,
    /// Whether reading at another place costs a seek.
    pub(crate) seeks: Option<bool>,
    pub(crate) model: Option<String>,
    pub(crate) serial: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ssd,
    Hdd,
    Usb,
    Sd,
    /// A disk that does not say what it is, such as a virtual one.
    Unknown,
}

impl Disk {
    fn kind(&self) -> Kind {
        /// `BusTypeUsb`, `BusTypeSd` and `BusTypeMmc`.
        const USB: i32 = 7;
        const SD: i32 = 12;
        const MMC: i32 = 13;
        match (self.bus, self.seeks) {
            (Some(USB), _) => Kind::Usb,
            (Some(SD | MMC), _) => Kind::Sd,
            (_, Some(true)) => Kind::Hdd,
            (Some(BUS_NVME), _) | (_, Some(false)) => Kind::Ssd,
            _ => Kind::Unknown,
        }
    }
}

/// The disks and the servers behind the drive letters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Layout {
    /// By disk number: those with a letter, and those that were asked for.
    pub(crate) disks: BTreeMap<u32, Disk>,
    /// The letters that are mapped to each server.
    pub(crate) servers: BTreeMap<Device, Vec<char>>,
}

/// What Windows counted of a disk since it started counting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counters {
    /// Read and written together, as are the operations.
    pub(crate) bytes: u64,
    /// The count starts again at 0 after 2^32.
    pub(crate) operations: u32,
    /// How long the disk was idle, in 100 ns.
    pub(crate) idle: u64,
    /// When this was read, in 100 ns.
    pub(crate) at: u64,
}

impl Counters {
    /// What the disk did since `before`; `None` when Windows started counting
    /// again in between, or the two are not about a second apart.
    fn since(self, before: Counters) -> Option<Rates> {
        let ticks = self.at.checked_sub(before.at)?;
        let span = Duration::from_nanos(ticks.checked_mul(100)?);
        if !SECOND.contains(&span) {
            return None;
        }
        let bytes = self.bytes.checked_sub(before.bytes)?;
        let idle = self.idle.checked_sub(before.idle)?;
        let operations = self.operations.wrapping_sub(before.operations);
        let seconds = span.as_secs_f64();
        Some(Rates {
            bytes: bytes as f64 / seconds,
            disk: Some(DiskRates {
                operations: f64::from(operations) / seconds,
                idle: idle as f64 / ticks as f64,
            }),
        })
    }
}

/// What a device did in one second.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    bytes: f64,
    /// `None` when only Gozler's own copying is known, as of a server.
    disk: Option<DiskRates>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DiskRates {
    operations: f64,
    /// The part of the second that the disk was idle.
    idle: f64,
}

/// The most that a device did in one second, each `None` until a second
/// showed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Peak {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bytes: Option<NonZeroU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operations: Option<NonZeroU64>,
}

impl Peak {
    /// The peak after a second with `rates`. A disk shows what it can do only
    /// in a second in which it was busy.
    fn raised(mut self, rates: Rates) -> Peak {
        let most =
            |peak: Option<NonZeroU64>, rate: f64| peak.max(NonZeroU64::new(rate.round() as u64));
        let Some(disk) = rates.disk else {
            self.bytes = most(self.bytes, rates.bytes);
            return self;
        };
        if disk.idle < BUSY_IDLE {
            self.operations = most(self.operations, disk.operations);
            if rates.bytes >= disk.operations * LARGE_OPERATION {
                self.bytes = most(self.bytes, rates.bytes);
            }
        }
        self
    }

    fn of(self, measure: Measure) -> Option<f64> {
        let peak = match measure {
            Measure::Speed => self.bytes,
            Measure::Operations => self.operations,
        };
        peak.map(|peak| peak.get() as f64)
    }
}

/// Peaks by what names a device for good: a disk by [`disk_key`], because its
/// number changes, and a server by its name. `ui.json` keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Peaks(BTreeMap<String, Peak>);

impl Peaks {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A damaged peak is left out, so the drive learns it again and the others
/// stay.
impl<'de> Deserialize<'de> for Peaks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Peaks, D::Error> {
        let saved = BTreeMap::<String, Value>::deserialize(deserializer)?;
        Ok(Peaks(
            (saved.into_iter())
                .filter_map(|(key, peak)| Some((key, serde_json::from_value(peak).ok()?)))
                .collect(),
        ))
    }
}

/// The two numbers of a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Measure {
    Speed,
    Operations,
}

impl Measure {
    pub(crate) const ALL: [Measure; 2] = [Measure::Speed, Measure::Operations];

    pub(crate) fn unit(self, strings: &Strings) -> &str {
        strings.text(match self {
            Measure::Speed => "drives.speed_unit",
            Measure::Operations => "drives.operations_unit",
        })
    }

    /// `rate`, in bytes or operations a second, as the number before the unit.
    fn number(self, rate: f64, numbers: &dyn Numbers) -> String {
        match self {
            Measure::Speed if rate < 1000.0 * MB => numbers.decimal(rate / MB, 1),
            Measure::Speed => numbers.integer((rate / MB).round() as u64),
            Measure::Operations => numbers.integer(rate.round() as u64),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Figure {
    pub(crate) measure: Measure,
    /// Bytes or operations a second.
    now: f64,
    /// The part of the peak, at most 1; `None` before the drive has a peak.
    share: Option<f64>,
}

impl Figure {
    fn new(measure: Measure, now: f64, peak: Peak) -> Figure {
        Figure {
            measure,
            now,
            share: peak.of(measure).map(|peak| (now / peak).min(1.0)),
        }
    }

    /// Such as "144.0", before [`Measure::unit`].
    pub(crate) fn number(&self, numbers: &dyn Numbers) -> String {
        self.measure.number(self.now, numbers)
    }

    /// Such as "90%", or "<1%".
    pub(crate) fn percent(&self, strings: &Strings, numbers: &dyn Numbers) -> Option<String> {
        let percent = self.share? * 100.0;
        let number = if percent > 0.0 && percent < 1.0 {
            "<1".to_owned()
        } else {
            numbers.integer(percent.round() as u64)
        };
        Some(strings.format("file_operations.percent", &[&number]))
    }
}

/// How busy a drive in use was in the last second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Load {
    pub(crate) speed: Figure,
    /// `None` when Windows does not count them, as for a server.
    pub(crate) operations: Option<Figure>,
}

impl Load {
    fn new(rates: Rates, peak: Peak) -> Load {
        Load {
            speed: Figure::new(Measure::Speed, rates.bytes, peak),
            operations: (rates.disk)
                .map(|disk| Figure::new(Measure::Operations, disk.operations, peak)),
        }
    }

    pub(crate) fn figure(&self, measure: Measure) -> Option<Figure> {
        match measure {
            Measure::Speed => Some(self.speed),
            Measure::Operations => self.operations,
        }
    }

    /// The figures of a card's two lines. A low window has room for one,
    /// which says how full the drive is.
    pub(crate) fn lines(&self, low: bool) -> [Option<Figure>; 2] {
        if low {
            return [self.limit().or(Some(self.speed)), None];
        }
        Measure::ALL.map(|measure| self.figure(measure))
    }

    /// The figure with the higher share, which limits the drive; `None`
    /// before the drive has a peak.
    pub(crate) fn limit(&self) -> Option<Figure> {
        let operations = self.operations.filter(|one| one.share > self.speed.share);
        operations.or(self.speed.share.map(|_| self.speed))
    }
}

/// What the color of a card says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The queue does not use it now.
    Idle,
    /// In use, with room left or without a peak to tell: grey.
    Room,
    /// Full at a good speed: green.
    Full,
    /// Full with operations at a low speed, as with small files: red.
    Overloaded,
    /// It does not answer: yellow.
    Silent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Name {
    /// The number counts the disks of one kind. One of an unknown kind has
    /// Windows' own number.
    Disk(Kind, u32),
    Server(String),
}

impl Name {
    pub(crate) fn text(&self, strings: &Strings) -> String {
        match self {
            Name::Disk(kind, number) => {
                let kind = match kind {
                    Kind::Ssd => "SSD",
                    Kind::Hdd => "HDD",
                    Kind::Usb => "USB",
                    Kind::Sd => "SD",
                    Kind::Unknown => {
                        let number = number.to_string();
                        return strings.format("settings_ssd_wear.disk", &[&number]);
                    }
                };
                format!("{kind} {number}")
            }
            Name::Server(name) => format!(r"\\{name}"),
        }
    }
}

/// What one card shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Card {
    /// Tells the cards apart from one second to the next.
    pub(crate) device: Device,
    /// [`Use::in_queue`].
    pub(crate) in_queue: gozler_fileops::Disk,
    /// `None` until Windows described the disk, and for a volume whose disks
    /// cannot be read, which only its letters name.
    pub(crate) name: Option<Name>,
    letters: Vec<char>,
    model: Option<String>,
    pub(crate) state: State,
    /// The arrow; `None` also for a drive that is idle or does not answer.
    pub(crate) flow: Option<Flow>,
    /// `None` until the first second was measured, and while the drive is
    /// idle or does not answer.
    pub(crate) load: Option<Load>,
    peak: Peak,
    /// The names of the operations that use the drive or wait for it to
    /// answer.
    users: Vec<String>,
}

impl Card {
    /// The name, and the letters that stand after it. The letters of a volume
    /// whose disks cannot be read are its name.
    pub(crate) fn title(&self, strings: &Strings) -> [String; 2] {
        match (&self.name, &self.device) {
            (Some(name), _) => [name.text(strings), self.letters()],
            (None, Device::Volume(path)) if self.letters.is_empty() => {
                [path.clone(), String::new()]
            }
            (None, Device::Volume(_)) => [self.letters(), String::new()],
            (None, Device::Disk(_) | Device::Server(_)) => [String::new(), self.letters()],
        }
    }

    /// The title on one line, such as "SSD 1 C: G:".
    fn full_title(&self, strings: &Strings) -> String {
        self.title(strings).join(" ").trim().to_owned()
    }

    /// The picture of the kind of drive; `None` until Windows described the
    /// disk, so no other picture shows for a moment first.
    pub(crate) fn glyph(&self) -> Option<Glyph> {
        Some(match (&self.name, &self.device) {
            (Some(Name::Disk(Kind::Ssd, _)), _) => Glyph::SmartcardVirtual,
            (Some(Name::Disk(Kind::Usb, _)), _) => Glyph::USB,
            (Some(Name::Disk(Kind::Sd, _)), _) => Glyph::SDCard,
            (Some(Name::Disk(Kind::Hdd | Kind::Unknown, _)), _) => Glyph::HardDrive,
            (Some(Name::Server(_)), _) => Glyph::Network,
            (None, Device::Volume(_)) => Glyph::HardDrive,
            (None, Device::Disk(_) | Device::Server(_)) => return None,
        })
    }

    /// Such as "C: G:".
    fn letters(&self) -> String {
        let letters: Vec<String> = (self.letters.iter())
            .map(|letter| format!("{letter}:"))
            .collect();
        letters.join(" ")
    }

    /// The word in place of the numbers.
    pub(crate) fn word<'a>(&self, strings: &'a Strings) -> Option<&'a str> {
        match self.state {
            State::Idle => Some(strings.text("drives.idle")),
            State::Silent => Some(strings.text("drives.silent")),
            State::Room | State::Full | State::Overloaded => None,
        }
    }

    /// `at_once` is how many files the drive copies at once, once a copy used
    /// it.
    pub(crate) fn tip(
        &self,
        strings: &Strings,
        numbers: &dyn Numbers,
        at_once: Option<AtOnce>,
    ) -> String {
        let mut title = self.full_title(strings);
        if let Some(model) = &self.model {
            title.push_str(strings.text("file_operations.separator"));
            title.push_str(model);
        }
        let mut lines = vec![title, self.status(strings), String::new()];
        let mut say = |label: &str, value: String| {
            if !value.is_empty() {
                lines.push(format!("{}\t{value}", strings.text(label)));
            }
        };
        // Such as "41.9 MB/s, 1,214 IOPS".
        let both = |number: &dyn Fn(Measure) -> Option<String>| {
            let known = Measure::ALL.into_iter().filter_map(|measure| {
                Some(format!("{} {}", number(measure)?, measure.unit(strings)))
            });
            let add =
                |all: String, next: String| strings.format("operations_page.comma", &[&all, &next]);
            known.reduce(add)
        };
        let now = both(&|measure| Some(self.load?.figure(measure)?.number(numbers)));
        say("drives.now", now.unwrap_or_default());
        let peak = both(&|measure| Some(measure.number(self.peak.of(measure)?, numbers)));
        say(
            "drives.peak",
            peak.map_or_else(String::new, |peak| strings.format("drives.most", &[&peak])),
        );
        let files = at_once.map(|at_once| {
            let files = numbers.integer(at_once.number as u64);
            match at_once.origin {
                Origin::Set => files,
                Origin::Detected => strings.format("drives.detected", &[&files]),
                Origin::Detecting => strings.format("drives.detecting", &[&files]),
            }
        });
        say("drives.menu_files", files.unwrap_or_default());
        // Each on a line of its own, under the first.
        say("drives.used_by", self.users.join("\n\t"));
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// What the drive does, and whether it can go faster.
    fn status(&self, strings: &Strings) -> String {
        match self.state {
            State::Idle => return strings.text("drives.idle").to_owned(),
            State::Silent => return strings.text("drives.silent_tip").to_owned(),
            State::Room | State::Full | State::Overloaded => {}
        }
        let does = strings.text(match self.flow {
            Some(Flow::Read) => "drives.reading",
            Some(Flow::Write) => "drives.writing",
            Some(Flow::Both) => "drives.reading_writing",
            None => "drives.in_use",
        });
        let has_peak = (self.load).is_some_and(|load| load.limit().is_some());
        let key = match (self.state, &self.device) {
            (State::Overloaded, _) => "drives.at_limit",
            (State::Full, _) => "drives.at_full",
            // Nothing says how long a server was idle.
            (_, Device::Disk(_)) if has_peak => "drives.has_room",
            _ => return does.to_owned(),
        };
        strings.format(key, &[does])
    }
}

/// The numbers of files at once that a card's menu offers.
const OFFERED: [usize; 6] = [1, 2, 4, 8, 16, 32];
/// The menu's items that are no number; a number is its own ID.
const FILES_TITLE: u16 = Count::MAX as u16 + 1;
const DETECT: u16 = Count::MAX as u16 + 2;

/// The menu of a card: how many files the drive copies at once, with the
/// drive's own number and its default also when [`OFFERED`] lacks them.
pub(crate) struct FilesMenu {
    pub(crate) items: Vec<MenuNode>,
    /// The ID of each item, whether it is enabled, and whether it has the dot.
    pub(crate) states: Vec<(u16, bool, bool)>,
}

/// What the person picked in a [`FilesMenu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilesChoice {
    Number(Count),
    Detect,
}

impl FilesMenu {
    pub(crate) fn new(at_once: AtOnce, strings: &Strings, numbers: &dyn Numbers) -> FilesMenu {
        let item = |id, text, mark| MenuNode::Item {
            id,
            text,
            mark,
            glyph: None,
        };
        let title = strings.text("drives.menu_files").to_owned();
        let mut items = vec![item(FILES_TITLE, title, Mark::None)];
        let mut states = vec![(FILES_TITLE, false, false)];
        let offered: BTreeSet<usize> = (OFFERED.into_iter())
            .chain([at_once.number])
            .chain(at_once.default)
            .collect();
        for number in offered {
            let mut text = numbers.integer(number as u64);
            if at_once.default == Some(number) {
                text = strings.format("drives.menu_default", &[&text]);
            }
            let id = number as u16;
            items.push(item(id, text, Mark::Radio));
            states.push((id, true, number == at_once.number));
        }
        items.push(MenuNode::Separator);
        let detect = strings.text("drives.menu_detect").to_owned();
        items.push(item(DETECT, detect, Mark::None));
        states.push((DETECT, at_once.origin != Origin::Detecting, false));
        FilesMenu { items, states }
    }

    /// The menu as a submenu of another, whose caption says what the numbers
    /// are, with the IDs from `first` on.
    pub(crate) fn within(self, first: u16) -> FilesMenu {
        let is_title = |id: u16| id == FILES_TITLE;
        let items = (self.items.into_iter())
            .filter(|item| !matches!(item, MenuNode::Item { id, .. } if is_title(*id)))
            .map(|item| match item {
                MenuNode::Item {
                    id,
                    text,
                    mark,
                    glyph,
                } => MenuNode::Item {
                    id: first + id,
                    text,
                    mark,
                    glyph,
                },
                other => other,
            });
        let states = (self.states.into_iter())
            .filter(|(id, ..)| !is_title(*id))
            .map(|(id, enabled, current)| (first + id, enabled, current));
        FilesMenu {
            items: items.collect(),
            states: states.collect(),
        }
    }

    pub(crate) fn choice(id: u16) -> Option<FilesChoice> {
        match id {
            DETECT => Some(FilesChoice::Detect),
            _ => Count::new(u32::from(id)).ok().map(FilesChoice::Number),
        }
    }
}

/// What the last place of the row says of the cards that have no place: how
/// many there are, and in its tooltip which.
pub(crate) fn more(strings: &Strings, numbers: &dyn Numbers, rest: &[Card]) -> [String; 2] {
    let names: Vec<String> = rest.iter().map(|card| card.full_title(strings)).collect();
    [
        strings.format("drives.more", &[&numbers.integer(rest.len() as u64)]),
        names.join("\n"),
    ]
}

/// Where the numbers of a device come from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// Windows' counters, with the last reading.
    Windows(Option<Counters>),
    /// Gozler's own copying, with when its speed was last taken: of a server,
    /// and of a disk whose counters cannot be read.
    Gozler(Option<Instant>),
}

/// A device that has a card.
#[derive(Debug)]
struct Tracked {
    device: Device,
    /// [`Use::in_queue`].
    in_queue: gozler_fileops::Disk,
    /// `None` once the queue has no work for it any more. The card stays where
    /// it is.
    need: Option<Need>,
    /// Its card stands after those in use.
    waits: bool,
    letters: Vec<char>,
    users: Vec<String>,
    source: Source,
    rates: Option<Rates>,
    full: bool,
}

impl Tracked {
    fn new(device: Device, in_queue: gozler_fileops::Disk) -> Tracked {
        let source = match device {
            Device::Disk(_) => Source::Windows(None),
            Device::Server(_) | Device::Volume(_) => Source::Gozler(None),
        };
        Tracked {
            device,
            in_queue,
            need: None,
            waits: false,
            letters: Vec::new(),
            users: Vec::new(),
            source,
            rates: None,
            full: false,
        }
    }

    /// Forgets the last seconds of a drive that is not in use.
    fn rest(&mut self) {
        match &mut self.source {
            Source::Windows(last) => *last = None,
            Source::Gozler(last) => *last = None,
        }
        self.rates = None;
        self.full = false;
    }

    fn disk(&self) -> Option<u32> {
        match self.device {
            Device::Disk(number) => Some(number),
            Device::Server(_) | Device::Volume(_) => None,
        }
    }
}

/// What a peak is kept under.
enum Key {
    Saved(String),
    /// Of a device that nothing names for good, only while the window runs.
    Session(String),
}

#[derive(Debug, Default)]
struct Known {
    layout: Layout,
    session: Peaks,
}

impl Known {
    fn disk(&self, device: &Device) -> Option<&Disk> {
        match device {
            Device::Disk(number) => self.layout.disks.get(number),
            Device::Server(_) | Device::Volume(_) => None,
        }
    }

    /// `None` until Windows described the disk.
    fn key(&self, device: &Device) -> Option<Key> {
        Some(match device {
            Device::Disk(number) => {
                let disk = self.disk(device)?;
                match &disk.serial {
                    Some(serial) => Key::Saved(disk_key(serial)),
                    // Another disk can get the number.
                    None => Key::Session(format!("{number} {:?}", disk.model)),
                }
            }
            Device::Server(name) => Key::Saved(format!(r"\\{name}")),
            Device::Volume(path) => Key::Session(path.clone()),
        })
    }

    fn peak(&self, device: &Device, saved: &Peaks) -> Peak {
        let peak = match self.key(device) {
            Some(Key::Saved(key)) => saved.0.get(&key),
            Some(Key::Session(key)) => self.session.0.get(&key),
            None => None,
        };
        peak.copied().unwrap_or_default()
    }

    /// Takes a second of `one` in, with the peak that it raises.
    fn measure(&mut self, one: &mut Tracked, rates: Rates, saved: &mut Peaks) {
        let before = self.peak(&one.device, saved);
        let peak = before.raised(rates);
        if peak != before {
            match self.key(&one.device) {
                Some(Key::Saved(key)) => {
                    saved.0.insert(key, peak);
                }
                Some(Key::Session(key)) => {
                    self.session.0.insert(key, peak);
                }
                None => {}
            }
        }
        let seeks = self.disk(&one.device).and_then(|disk| disk.seeks) == Some(true);
        let (idle, share) = if one.full {
            (RESTED_IDLE, STILL_FULL)
        } else {
            (BUSY_IDLE, FULL)
        };
        let limit = Load::new(rates, peak).limit().and_then(|one| one.share);
        // Without counters, as of a server, nothing says that it has no room.
        one.full = rates.disk.is_some_and(|disk| {
            // Small files keep a disk that seeks busy far below its best
            // second. One stream can keep any other busy without filling it.
            disk.idle < idle && (seeks || limit.is_some_and(|limit| limit >= share))
        });
        one.rates = Some(rates);
    }

    fn name(&self, device: &Device) -> Option<Name> {
        match device {
            Device::Disk(number) => {
                let kind = self.disk(device)?.kind();
                if kind == Kind::Unknown {
                    return Some(Name::Disk(kind, *number));
                }
                let place = (self.layout.disks.range(..=*number))
                    .filter(|(_, disk)| disk.kind() == kind)
                    .count();
                Some(Name::Disk(kind, place as u32))
            }
            Device::Server(name) => Some(Name::Server(name.clone())),
            Device::Volume(_) => None,
        }
    }

    fn card(&self, one: &Tracked, saved: &Peaks) -> Card {
        let disk = self.disk(&one.device);
        let letters = match disk {
            Some(disk) => Some(&disk.letters),
            None => self.layout.servers.get(&one.device),
        };
        let peak = self.peak(&one.device, saved);
        let load = one.rates.map(|rates| Load::new(rates, peak));
        let good = (load.and_then(|load| load.speed.share)).map(|share| share >= GOOD_SPEED);
        let (state, flow) = match one.need {
            None | Some(Need::Awaited) => (State::Idle, None),
            Some(Need::Silent) => (State::Silent, None),
            Some(Need::Used { flow, .. }) => {
                let state = match good {
                    Some(true) if one.full => State::Full,
                    Some(false) if one.full => State::Overloaded,
                    _ => State::Room,
                };
                (state, flow)
            }
        };
        Card {
            device: one.device.clone(),
            in_queue: one.in_queue.clone(),
            name: self.name(&one.device),
            letters: letters
                .filter(|letters| !letters.is_empty())
                .unwrap_or(&one.letters)
                .clone(),
            model: disk.and_then(|disk| disk.model.clone()),
            state,
            flow,
            load,
            peak,
            users: one.users.clone(),
        }
    }
}

/// What the cards need the window to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// The disks to read once a second; none stops the reading.
    pub(crate) disks: Vec<u32>,
    /// To read the [`Layout`] once, with these disks in it.
    pub(crate) layout: Option<Vec<u32>>,
}

/// What the window read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Layout(Layout),
    /// Of the disk with this number; `None` when its counters cannot be read
    /// or Windows does not answer.
    Counters(u32, Option<Counters>),
}

/// The cards of the page. Peaks stay with the settings, which each call gets.
#[derive(Debug, Default)]
pub(crate) struct Drives {
    tracked: Vec<Tracked>,
    known: Known,
    /// A device came or came back since the layout was last asked for.
    stale: bool,
}

impl Drives {
    /// The page closed: it opens again without the cards of idle drives.
    pub(crate) fn clear(&mut self) {
        self.tracked.clear();
        self.stale = false;
    }

    /// Follows the queue: `uses` holds every device of every operation that is
    /// not done, a device once for each operation.
    pub(crate) fn follow(&mut self, uses: &[Use], saved: &mut Peaks, now: Instant) {
        for one in &mut self.tracked {
            one.need = None;
            one.users.clear();
        }
        for Use {
            device,
            in_queue,
            letters,
            need,
            operation,
        } in uses
        {
            let place = self.tracked.iter().position(|one| one.device == *device);
            let place = place.unwrap_or_else(|| {
                self.stale = true;
                self.tracked
                    .push(Tracked::new(device.clone(), in_queue.clone()));
                self.tracked.len() - 1
            });
            let one = &mut self.tracked[place];
            one.need = either(one.need, Some(*need), Need::join);
            if *need != Need::Awaited {
                one.users.push(operation.clone());
            }
            one.letters.extend(letters);
            one.letters.sort_unstable();
            one.letters.dedup();
        }
        for one in &mut self.tracked {
            if let Some(need) = one.need {
                one.waits = need == Need::Awaited;
            }
            match (one.need, one.source) {
                (
                    Some(Need::Used {
                        copied: Some(bytes),
                        ..
                    }),
                    Source::Gozler(last),
                ) => {
                    // The queue is followed twice a second, and a number that
                    // changes that often is hard to read.
                    if last.is_none_or(|last| now.duration_since(last) >= *SECOND.start()) {
                        one.source = Source::Gozler(Some(now));
                        let rates = Rates { bytes, disk: None };
                        self.known.measure(one, rates, saved);
                    }
                }
                (Some(Need::Used { .. }), _) => {}
                (None | Some(Need::Silent | Need::Awaited), _) => one.rest(),
            }
        }
    }

    /// Says what to read now. The layout is asked for once.
    pub(crate) fn wanted(&mut self) -> Wanted {
        let used = |one: &&Tracked| matches!(one.need, Some(Need::Used { .. }));
        Wanted {
            disks: (self.tracked.iter().filter(used))
                .filter_map(Tracked::disk)
                .collect(),
            layout: std::mem::take(&mut self.stale)
                .then(|| self.tracked.iter().filter_map(Tracked::disk).collect()),
        }
    }

    pub(crate) fn accept(&mut self, answer: Answer, saved: &mut Peaks) {
        let (number, counters) = match answer {
            Answer::Layout(layout) => {
                self.known.layout = layout;
                return;
            }
            Answer::Counters(number, counters) => (number, counters),
        };
        let one = (self.tracked.iter_mut())
            .find(|one| one.disk() == Some(number) && matches!(one.need, Some(Need::Used { .. })));
        let Some(one) = one else {
            return;
        };
        let Some(counters) = counters else {
            if let Source::Windows(_) = one.source {
                one.source = Source::Gozler(None);
            }
            return;
        };
        match std::mem::replace(&mut one.source, Source::Windows(Some(counters))) {
            Source::Windows(Some(before)) => {
                if let Some(rates) = counters.since(before) {
                    self.known.measure(one, rates, saved);
                }
            }
            Source::Windows(None) => {}
            // Another disk can have the number now.
            Source::Gozler(_) => self.stale = true,
        }
    }

    /// The cards in their order: the drives in use, then those that something
    /// waits for, each group by letter. A drive that became idle keeps its
    /// place, so no card jumps.
    pub(crate) fn cards(&self, saved: &Peaks) -> Vec<Card> {
        fn place(card: &Card) -> (bool, &[char], &Device) {
            (
                card.letters.is_empty(),
                card.letters.as_slice(),
                &card.device,
            )
        }
        let mut cards: Vec<(bool, Card)> = (self.tracked.iter())
            .map(|one| (one.waits, self.known.card(one, saved)))
            .collect();
        cards.sort_by(|(waits, card), (other_waits, other)| {
            (waits, place(card)).cmp(&(other_waits, place(other)))
        });
        cards.into_iter().map(|(_, card)| card).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};

    const SERIAL: &str = "S6Z1NJ0T";

    fn megabytes(n: u64) -> u64 {
        n * 1024 * 1024
    }

    fn peak(bytes: u64, operations: u64) -> Peak {
        Peak {
            bytes: NonZeroU64::new(bytes),
            operations: NonZeroU64::new(operations),
        }
    }

    /// A disk that a copy writes to, with a saved peak.
    struct Copying {
        drives: Drives,
        peaks: Peaks,
        counters: Counters,
    }

    impl Copying {
        fn new(seeks: bool, peak: Peak) -> Copying {
            let mut peaks = Peaks(BTreeMap::from([(disk_key(SERIAL), peak)]));
            let mut drives = Drives::default();
            let used = Use {
                device: Device::Disk(1),
                in_queue: gozler_fileops::Disk::Number(1),
                letters: vec!['D'],
                need: Need::Used {
                    flow: Some(Flow::Write),
                    copied: None,
                },
                operation: "Copy Music".to_owned(),
            };
            drives.follow(&[used], &mut peaks, Instant::now());
            let disk = Disk {
                seeks: Some(seeks),
                serial: Some(SERIAL.to_owned()),
                ..Disk::default()
            };
            let layout = Layout {
                disks: BTreeMap::from([(1, disk)]),
                ..Layout::default()
            };
            drives.accept(Answer::Layout(layout), &mut peaks);
            let counters = Counters {
                bytes: 0,
                operations: 0,
                idle: 0,
                at: 0,
            };
            drives.accept(Answer::Counters(1, Some(counters)), &mut peaks);
            Copying {
                drives,
                peaks,
                counters,
            }
        }

        /// The state after one more second.
        fn second(&mut self, bytes: u64, operations: u32, idle_percent: u64) -> State {
            self.counters.bytes += bytes;
            self.counters.operations += operations;
            self.counters.idle += idle_percent * 100_000;
            self.counters.at += 10_000_000;
            let answer = Answer::Counters(1, Some(self.counters));
            self.drives.accept(answer, &mut self.peaks);
            self.drives.cards(&self.peaks)[0].state
        }
    }

    /// A counter that starts again, as when a USB disk is plugged in again,
    /// must not show as billions of operations, which would also stay as the
    /// peak. The count of operations also passes 2^32 while it goes on.
    #[test]
    fn two_readings_give_the_rates_unless_the_count_started_again() {
        let first = Counters {
            bytes: megabytes(1000),
            operations: u32::MAX - 99,
            idle: 500_000_000,
            at: 1_000_000_000,
        };
        let second = Counters {
            bytes: megabytes(1144),
            operations: 100,
            idle: 502_500_000,
            at: 1_010_000_000,
        };
        let rates = Rates {
            bytes: 144.0 * MB,
            disk: Some(DiskRates {
                operations: 200.0,
                idle: 0.25,
            }),
        };
        assert_eq!(second.since(first), Some(rates));
        let again = Counters {
            bytes: megabytes(5),
            operations: 3,
            idle: 0,
            at: 1_020_000_000,
        };
        assert_eq!(again.since(second), None);
    }

    /// A peak from a slow second or from small files is too low, so the card
    /// would call the drive full far below what it can do.
    #[test]
    fn only_a_busy_second_raises_a_peak_and_small_files_never_the_speed() {
        let second = |megabytes: f64, operations: f64, idle: f64| Rates {
            bytes: megabytes * MB,
            disk: Some(DiskRates { operations, idle }),
        };
        let best = Peak::default().raised(second(400.0, 400.0, 0.05));
        assert_eq!(best, peak(megabytes(400), 400));
        assert_eq!(best.raised(second(100.0, 100.0, 0.05)), best);
        assert_eq!(
            Peak::default().raised(second(400.0, 400.0, 0.10)),
            Peak::default()
        );
        assert_eq!(
            Peak::default().raised(second(20.0, 5000.0, 0.0)),
            peak(0, 5000)
        );
    }

    /// Measured by its share alone, the disk would have half its operations
    /// left, and the person would look for the cause elsewhere.
    #[test]
    fn a_busy_hard_disk_with_small_files_is_overloaded_at_half_its_operations() {
        let best = peak(megabytes(180), 200);
        let mut copying = Copying::new(true, best);
        assert_eq!(copying.second(megabytes(3), 100, 5), State::Overloaded);
        let mut copying = Copying::new(false, best);
        assert_eq!(copying.second(megabytes(3), 100, 5), State::Room);
    }

    /// A peak can be from a slower second, so a disk that passes it with time
    /// left would show as full while a second copy could still run on it.
    #[test]
    fn a_disk_with_idle_time_is_not_full_above_its_peak() {
        let mut copying = Copying::new(false, peak(megabytes(500), 1000));
        assert_eq!(copying.second(megabytes(600), 600, 30), State::Room);
    }

    /// Detecting can end at any number, and a menu without the drive's own
    /// one would show no dot and hide the way back to the default.
    #[test]
    fn the_menu_has_the_number_in_use_and_the_default_whatever_they_are() {
        let at_once = AtOnce {
            number: 3,
            default: Some(12),
            origin: Origin::Detecting,
        };
        let menu = FilesMenu::new(at_once, &english(), &English);
        let texts: Vec<&str> = (menu.items.iter())
            .filter_map(|item| match item {
                MenuNode::Item { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let expected = [
            "Files at once",
            "1",
            "2",
            "3",
            "4",
            "8",
            "12 (default)",
            "16",
            "32",
            "&Detect",
        ];
        assert_eq!(texts, expected);
        let dots = menu.states.iter().filter(|(_, _, dot)| *dot);
        assert_eq!(dots.copied().collect::<Vec<_>>(), [(3, true, true)]);
        let off = menu.states.iter().filter(|(_, enabled, _)| !enabled);
        let off: Vec<_> = off.map(|&(id, ..)| FilesMenu::choice(id)).collect();
        assert_eq!(off, [None, Some(FilesChoice::Detect)]);
    }

    /// Without them a drive that has no card looks as if nothing used it.
    #[test]
    fn the_last_place_counts_and_names_the_drives_without_a_card() {
        let uses = ['C', 'D', 'E'].map(|letter| Use {
            device: Device::Volume(format!("{letter}:")),
            in_queue: gozler_fileops::Disk::Volume(vec![letter as u16]),
            letters: vec![letter],
            need: Need::Awaited,
            operation: "Copy Music".to_owned(),
        });
        let (mut drives, mut peaks) = (Drives::default(), Peaks::default());
        drives.follow(&uses, &mut peaks, Instant::now());
        let cards = drives.cards(&peaks);
        let says = more(&english(), &English, &cards[1..]);
        assert_eq!(says, ["2 more", "D:\nE:"]);
    }

    #[test]
    fn a_drive_near_the_limit_keeps_its_color() {
        let mut copying = Copying::new(false, peak(megabytes(500), 1000));
        let states = [460, 425, 390, 425].map(|n| copying.second(megabytes(n), 1, 5));
        assert_eq!(states, [State::Full, State::Full, State::Room, State::Room]);
        let mut copying = Copying::new(true, peak(megabytes(180), 0));
        let states = [5, 15, 20, 15].map(|idle| copying.second(megabytes(150), 150, idle));
        assert_eq!(states, [State::Full, State::Full, State::Room, State::Room]);
    }
}
