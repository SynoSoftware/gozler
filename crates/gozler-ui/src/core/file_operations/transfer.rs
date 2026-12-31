//! What the Copy and Move dialog says and decides (DESIGN.md: Copy and
//! Move): which of the selected entries go, what stands in each row and what
//! the copy costs. The window asks the engine for the facts and shows what
//! this decides.

use super::cost::{Cost, Line, Sign, counted, sentence};
use super::page::{is_live, list, name, subject};
use super::*;
use crate::core::work::Retirement;
use gozler_core::proto::Standing;
use gozler_fileops::{EntryFacts, Facts, LeftOut, Policy};

/// The engine's facts, matched to the rows of the dialog.
pub(crate) struct Found {
    facts: Facts,
    /// Each row's entry in `facts`; `None` for one that the engine has no
    /// facts of, such as an entry that is gone.
    entries: Vec<Option<usize>>,
    /// Each entry's row.
    rows: Vec<usize>,
}

impl Found {
    /// `facts` keep the order of `sources`, so one walk matches them.
    pub(crate) fn new(sources: &[PathBuf], facts: Facts) -> Found {
        let mut rows = Vec::with_capacity(facts.entries.len());
        let entries = (sources.iter().enumerate())
            .map(|(row, source)| {
                let entry = rows.len();
                let found = facts.entries.get(entry)?;
                (found.path.as_os_str() == source.as_os_str()).then(|| rows.push(row))?;
                Some(entry)
            })
            .collect();
        Found {
            facts,
            entries,
            rows,
        }
    }
}

/// Every entry that Edit's dialog lists: what goes, then what did not fit
/// when the person decided it, because another folder can have room for it.
pub(crate) fn offered(request: &Request) -> Vec<PathBuf> {
    let (Request::Copy {
        sources, left_out, ..
    }
    | Request::Move {
        sources, left_out, ..
    }) = request
    else {
        return Vec::new();
    };
    let left_out = left_out.iter().map(|left| &left.path);
    sources.iter().chain(left_out).cloned().collect()
}

/// Which of the wanted entries of a dialog go, decided off the window's
/// thread for a large selection.
pub(crate) struct Weighing {
    found: Arc<Found>,
    wanted: Arc<Vec<bool>>,
    policy: Policy,
}

/// What [`Weighing::run`] decided.
pub(crate) struct Verdict {
    /// Why an entry of the facts can't go.
    stops: Vec<Option<NoFit>>,
    stopped: usize,
    cost: Cost,
}

impl Weighing {
    pub(crate) fn items(&self) -> usize {
        self.wanted.len()
    }

    pub(crate) fn run(self) -> Verdict {
        let Found { facts, rows, .. } = &*self.found;
        let wants = |entry: usize| rows.get(entry).is_some_and(|&row| self.wanted[row]);
        let stops = facts.fit(self.policy, wants);
        let stopped = stops.iter().flatten().count();
        let goes = |entry: usize| wants(entry) && stops[entry].is_none();
        let some_go = (0..stops.len()).any(goes);
        // When nothing fits, the line says how much is missing for all of it.
        let priced = |entry: usize| {
            goes(entry) || !some_go && wants(entry) && stops[entry] == Some(NoFit::NoSpace)
        };
        let cost = Cost::of(facts, self.policy, priced);
        Verdict {
            stops,
            stopped,
            cost,
        }
    }
}

/// Which entries the person wants. An entry that can't go stays wanted, so
/// it goes again as soon as another rule, folder or tick makes room for it;
/// only the person takes the wish back.
struct Ticks {
    wanted: Arc<Vec<bool>>,
    /// How many of `wanted` are set.
    count: usize,
}

impl Ticks {
    fn new(entries: usize) -> Ticks {
        Ticks {
            wanted: Arc::new(vec![true; entries]),
            count: entries,
        }
    }

    /// The box of `row`; `None` for one that can't go, which has no box to
    /// press.
    fn shown(&self, row: usize, stop: Option<NoFit>) -> Option<bool> {
        let wanted = self.wanted[row];
        (!wanted || stop.is_none()).then_some(wanted)
    }

    fn set(&mut self, row: usize, wanted: bool) {
        let shown = &mut Arc::make_mut(&mut self.wanted)[row];
        if *shown != wanted {
            *shown = wanted;
            self.count = if wanted {
                self.count + 1
            } else {
                self.count - 1
            };
        }
    }
}

/// What the dialog hands over when the person starts the transfer.
pub(crate) struct Going {
    pub(crate) sources: Vec<PathBuf>,
    pub(crate) left_out: Vec<LeftOut>,
    /// `None` when the person was faster than the facts.
    pub(crate) cost: Option<Cost>,
}

impl Going {
    /// The request, and what it costs once it is in the queue.
    pub(crate) fn into_request(
        self,
        moves: bool,
        policy: Policy,
        destination: Destination,
    ) -> (Request, Option<Box<Cost>>) {
        let Going {
            sources,
            left_out,
            cost,
        } = self;
        let request = if moves {
            Request::Move {
                policy,
                sources,
                destination,
                left_out,
            }
        } else {
            Request::Copy {
                policy,
                sources,
                destination,
                left_out,
            }
        };
        (request, cost.map(|cost| Box::new(cost.queued())))
    }

    /// The one entry of a dialog for one, also where a copy could not take
    /// it, because Mirror and Sync have rules of their own.
    pub(crate) fn into_one(mut self) -> Option<PathBuf> {
        (self.sources.pop()).or_else(|| self.left_out.pop().map(|left| left.path))
    }
}

/// The lines of the dialog that change.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Lines {
    pub(crate) items: Line,
    pub(crate) replaces: Line,
    pub(crate) stays: Line,
    pub(crate) uses: Line,
}

/// The dialog's state.
pub(crate) struct Plan {
    sources: Arc<Vec<PathBuf>>,
    moves: bool,
    policy: Policy,
    ticks: Ticks,
    found: Option<Arc<Found>>,
    verdict: Option<Verdict>,
    /// The facts of the destination that the box names are on their way.
    /// Meanwhile those of the one before stay on screen, so nothing flashes.
    is_asking: bool,
    /// `verdict` is for the destination, the rule and the ticks of now.
    /// Otherwise it decides nothing.
    is_settled: bool,
    /// The facts take long enough to say so.
    is_counting: bool,
    /// What the window drops off its thread.
    retired: Retirement,
}

impl Plan {
    pub(crate) fn new(sources: Vec<PathBuf>, moves: bool, policy: Policy) -> Plan {
        Plan {
            ticks: Ticks::new(sources.len()),
            sources: Arc::new(sources),
            moves,
            policy,
            found: None,
            verdict: None,
            is_asking: false,
            is_settled: false,
            is_counting: false,
            retired: Retirement::default(),
        }
    }

    pub(crate) fn sources(&self) -> &Arc<Vec<PathBuf>> {
        &self.sources
    }

    pub(crate) fn policy(&self) -> Policy {
        self.policy
    }

    pub(crate) fn rows(&self) -> usize {
        self.ticks.wanted.len()
    }

    pub(crate) fn take_retired(&mut self) -> Retirement {
        std::mem::take(&mut self.retired)
    }

    /// Lets go of everything when the dialog ends.
    pub(crate) fn close(&mut self) -> Retirement {
        self.forget(false);
        let items = self.rows();
        self.retired.push(std::mem::take(&mut self.sources), items);
        self.take_retired()
    }

    /// The box names another destination, whose facts the window asks for.
    pub(crate) fn ask(&mut self) {
        self.is_asking = true;
        self.is_settled = false;
    }

    /// Forgets the facts, because the box names no destination, or, when
    /// `counting`, because those of the new one take long.
    pub(crate) fn forget(&mut self, counting: bool) {
        let items = self.rows();
        self.retired
            .push((self.found.take(), self.verdict.take()), items);
        self.is_asking = counting;
        self.is_settled = false;
        self.is_counting = counting;
    }

    /// The facts of the destination that the box names now.
    pub(crate) fn accept(&mut self, found: Arc<Found>) -> Option<Weighing> {
        self.is_asking = false;
        self.is_counting = false;
        let items = self.rows();
        self.retired
            .push((self.found.replace(found), self.verdict.take()), items);
        self.weigh()
    }

    fn weigh(&mut self) -> Option<Weighing> {
        self.is_settled = false;
        Some(Weighing {
            found: Arc::clone(self.found.as_ref()?),
            wanted: Arc::clone(&self.ticks.wanted),
            policy: self.policy,
        })
    }

    pub(crate) fn decide(&mut self, verdict: Verdict) {
        let items = self.rows();
        self.retired.push(self.verdict.replace(verdict), items);
        self.is_settled = !self.is_asking;
    }

    /// The person chose another rule.
    pub(crate) fn set_policy(&mut self, policy: Policy) -> Option<Weighing> {
        self.policy = policy;
        self.weigh()
    }

    /// The person ticked or unticked `rows`. Those without a box stay as
    /// they are.
    pub(crate) fn tick(
        &mut self,
        rows: impl IntoIterator<Item = usize>,
        wanted: bool,
    ) -> Option<Weighing> {
        for row in rows {
            if self.shown(row).is_some() {
                self.ticks.set(row, wanted);
            }
        }
        self.weigh()
    }

    fn entry(&self, row: usize) -> Option<&EntryFacts> {
        let found = self.found.as_ref()?;
        found.facts.entries.get(found.entries[row]?)
    }

    fn stop(&self, row: usize) -> Option<NoFit> {
        let entry = self.found.as_ref()?.entries[row]?;
        self.verdict.as_ref()?.stops[entry]
    }

    /// The box of `row`, or `None` for one that can't go.
    pub(crate) fn shown(&self, row: usize) -> Option<bool> {
        self.ticks.shown(row, self.stop(row))
    }

    fn stopped(&self) -> usize {
        self.verdict.as_ref().map_or(0, |verdict| verdict.stopped)
    }

    /// Whether Copy or Move does something. Before the facts are there it
    /// does, and the engine decides, also when they are of a path that the
    /// person has `typed` over.
    pub(crate) fn can_start(&self, typed: bool) -> bool {
        if typed || !self.is_settled {
            return self.ticks.count > 0;
        }
        let refused = (self.found.as_ref()).is_some_and(|found| found.facts.refusal.is_some());
        !refused && self.ticks.count > self.stopped()
    }

    /// The columns of `row`: its name, its size and what stands at the
    /// destination, or why it can't go.
    pub(crate) fn cell(&self, words: &Words, row: usize, column: usize) -> String {
        let entry = self.entry(row);
        match (column, entry) {
            (0, _) => (self.sources.get(row))
                .map(|source| name_of(&text_of(source)).to_owned())
                .unwrap_or_default(),
            (1, Some(entry)) => size_text(words, entry),
            (2, Some(entry)) => match self.why(words, row) {
                Some(why) => why,
                None => there_text(words, entry, self.policy),
            },
            _ => String::new(),
        }
    }

    /// Why `row` can't go.
    fn why(&self, words: &Words, row: usize) -> Option<String> {
        let size = |n| bytes(words.strings, words.numbers, n);
        let drive = self.found.as_ref()?.facts.drive.as_ref()?;
        Some(match self.stop(row)? {
            // The limit is one byte less than the size that people know.
            NoFit::FileTooLarge => {
                let limit = size(drive.max_file?.saturating_add(1));
                words.strings.format("transfer.too_large", &[&limit])
            }
            NoFit::NoSpace => {
                let needs = self.entry(row)?.uses(self.policy).least;
                let missing = (u64::try_from(needs).ok()).zip(drive.room);
                match missing.and_then(|(needs, room)| needs.checked_sub(room)) {
                    Some(missing) if missing > 0 => {
                        (words.strings).format("transfer.no_room", &[&size(missing)])
                    }
                    _ => words.text("transfer.no_room_together"),
                }
            }
        })
    }

    /// What it waits for among `operations`; empty before the facts came.
    /// `first` is Run first, for which a copy makes room and a retry does
    /// not.
    pub(crate) fn waits(&self, words: &Words, operations: &[Operation], first: bool) -> String {
        let Some(facts) = self.found.as_ref().map(|found| &found.facts) else {
            return String::new();
        };
        if facts.devices.is_empty() {
            return String::new();
        }
        let sharing = facts.sharing(operations);
        let mut busy: Vec<String> = Vec::new();
        let mut holders = Vec::new();
        for one in &sharing {
            if one.waits.is_empty() || (first && (one.yields || one.follows)) {
                continue;
            }
            holders.push(one.operation);
            add_drives(&mut busy, one.waits.iter().copied());
        }
        let strings = words.strings;
        if !holders.is_empty() {
            let names = named(words, &holders);
            return strings.format("transfer.in_use", &[&list(words, &busy), &names]);
        }
        let yielding: Vec<&Operation> = (sharing.iter())
            .filter(|one| first && one.yields)
            .map(|one| one.operation)
            .collect();
        if !yielding.is_empty() {
            let names = named(words, &yielding);
            return words.count("transfer.goes_first", yielding.len() as u64, &[&names]);
        }
        if sharing.is_empty() {
            let mut needs = Vec::new();
            add_drives(
                &mut needs,
                facts.devices.iter().map(|one| one.name.as_path()),
            );
            return strings.format("transfer.free", &[&list(words, &needs)]);
        }
        let others: Vec<&Operation> = sharing.iter().map(|one| one.operation).collect();
        strings.format("transfer.beside", &[&named(words, &others)])
    }

    pub(crate) fn lines(&self, words: &Words) -> Lines {
        let items = self.items(words);
        if self.is_counting {
            let counting = Line::plain(words.text("transfer.counting"));
            return Lines {
                items,
                replaces: counting.clone(),
                stays: counting.clone(),
                uses: counting,
            };
        }
        let Some(found) = &self.found else {
            return Lines {
                items,
                ..Lines::default()
            };
        };
        if let Some(refusal) = found.facts.refusal {
            let text = refusal_text(words.strings, words.numbers, refusal, words.windows);
            return Lines {
                items,
                uses: Line::signed(Sign::Warning, text, String::new()),
                ..Lines::default()
            };
        }
        let Some(verdict) = &self.verdict else {
            return Lines {
                items,
                ..Lines::default()
            };
        };
        Lines {
            items,
            replaces: verdict.cost.replaces(words, self.moves),
            stays: verdict.cost.stays(words),
            uses: verdict.cost.uses(words),
        }
    }

    /// The one entry with its size, or how many of several go.
    fn items(&self, words: &Words) -> Line {
        let strings = words.strings;
        let warning = |text: &str, why: &str| {
            let text = strings.format("operations_page.comma", &[text, why]);
            Line::signed(Sign::Warning, text, String::new())
        };
        let stopped = self.stopped();
        if self.rows() == 1 {
            let one = self.cell(words, 0, 0);
            // The line Uses says how much room is missing.
            if self.stop(0) == Some(NoFit::FileTooLarge)
                && let Some(why) = self.why(words, 0)
            {
                return warning(&one, &why);
            }
            let size = self.cell(words, 0, 1);
            return Line::plain(if size.is_empty() {
                one
            } else {
                strings.format("operations_page.comma", &[&one, &size])
            });
        }
        let all = words.count("file_operations.size_items", self.rows() as u64, &[]);
        let goes = words.numbers.integer((self.ticks.count - stopped) as u64);
        let text = strings.format("transfer.chosen", &[&goes, &all]);
        let drive = (self.found.as_ref()).and_then(|found| found.facts.drive.as_ref());
        match drive {
            Some(drive) if stopped > 0 => {
                let name = text_of(&drive.name);
                let left = words.count("transfer.stopped", stopped as u64, &[&name]);
                warning(&text, &left)
            }
            _ => Line::plain(text),
        }
    }

    /// What goes, and what the dialog showed as left out. Before the facts
    /// of this destination, rule and choice are there, everything that is
    /// ticked goes and the engine decides.
    pub(crate) fn finish(&mut self) -> Going {
        if !self.is_settled {
            self.verdict = None;
        }
        let sources = std::mem::take(&mut self.sources);
        let sources = Arc::try_unwrap(sources).unwrap_or_else(|shared| (*shared).clone());
        let cost = (self.verdict.as_ref()).map(|verdict| verdict.cost.clone());
        if self.ticks.count == sources.len() && self.stopped() == 0 {
            return Going {
                sources,
                left_out: Vec::new(),
                cost,
            };
        }
        let mut going = Vec::with_capacity(self.ticks.count);
        let mut left_out = Vec::new();
        for (row, path) in sources.into_iter().enumerate() {
            match self.stop(row) {
                Some(cause) => left_out.push(LeftOut {
                    path,
                    size: (self.entry(row))
                        .and_then(|entry| u64::try_from(entry.size().exact()?).ok()),
                    cause,
                }),
                None if self.ticks.wanted[row] => going.push(path),
                None => {}
            }
        }
        Going {
            sources: going,
            left_out,
            cost,
        }
    }
}

/// "≥ 1.2 GB" for a folder that the index could not count whole.
fn size_text(words: &Words, entry: &EntryFacts) -> String {
    let size = entry.size();
    let least = u64::try_from(size.least).unwrap_or_default();
    let text = bytes(words.strings, words.numbers, least);
    match size.exact() {
        Some(_) => text,
        None if least > 0 => crate::core::text::at_least(&text),
        None => words.text("transfer.unknown"),
    }
}

/// What stands at the destination under the name of `entry`: for a file how
/// it compares, and for a folder how many of its files are there.
fn there_text(words: &Words, entry: &EntryFacts, policy: Policy) -> String {
    if entry.numbered() && policy != Policy::Skip {
        return words.text("transfer.numbered");
    }
    let all = entry.replaces(policy) + entry.stays(policy);
    words.text(match entry.there {
        Standing::Unknown => "transfer.unknown",
        Standing::Nothing => "transfer.nothing",
        Standing::FolderLink => "transfer.link",
        Standing::File { .. } => match [all.newer, all.older, all.same, all.resized]
            .map(|class| class.exact() == Some(1))
        {
            [true, ..] => "transfer.newer_file",
            [_, true, ..] => "transfer.older_file",
            [_, _, true, _] => "transfer.same_file",
            [.., true] => "transfer.resized_file",
            _ => "transfer.file",
        },
        Standing::Folder { .. } => {
            let classes = [
                (all.newer, "transfer.newer"),
                (all.older, "transfer.older"),
                (all.same, "transfer.same"),
                (all.resized, "transfer.resized"),
            ];
            let parts = counted(words, &classes);
            if !parts.is_empty() {
                return sentence(words, parts);
            }
            if classes.iter().all(|(class, _)| class.exact().is_some()) {
                "transfer.folder"
            } else {
                "transfer.unknown"
            }
        }
    })
}

/// Whether a transfer other than the dialog's runs or waits.
pub(crate) fn has_others(operations: &[Operation]) -> bool {
    (operations.iter()).any(|one| one.request.is_transfer() && is_live(one))
}

/// Adds each of `names` to `drives` once.
fn add_drives<'a>(drives: &mut Vec<String>, names: impl Iterator<Item = &'a Path>) {
    for name in names {
        let name = text_of(name);
        if !drives.contains(&name) {
            drives.push(name);
        }
    }
}

/// The names of `operations`, the whole one for a second of the same name.
fn named(words: &Words, operations: &[&Operation]) -> String {
    let mut names: Vec<String> = Vec::new();
    for one in operations {
        let short = subject(words, &one.request);
        names.push(if names.contains(&short) {
            name(words, &one.request)
        } else {
            short
        });
    }
    list(words, &names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};
    use gozler_fileops::{Access, Device, Disk, Hold, RunningPhase};

    /// Decides as the engine does: each wanted entry in its order, while
    /// `room` lasts.
    fn fit(ticks: &Ticks, sizes: &[u64], mut room: u64) -> Vec<Option<NoFit>> {
        (sizes.iter().zip(&*ticks.wanted))
            .map(|(&size, &wanted)| {
                if !wanted {
                    return None;
                }
                match room.checked_sub(size) {
                    Some(left) => room = left,
                    None => return Some(NoFit::NoSpace),
                }
                None
            })
            .collect()
    }

    fn boxes(ticks: &Ticks, sizes: &[u64], room: u64) -> Vec<Option<bool>> {
        (fit(ticks, sizes, room).into_iter().enumerate())
            .map(|(row, stop)| ticks.shown(row, stop))
            .collect()
    }

    /// An entry that the facts unticked must come back when it fits, or the
    /// copy leaves behind a file that the person wanted, and one that the
    /// person unticked must not, or the copy brings a file that they refused.
    #[test]
    fn an_entry_is_ticked_again_once_it_fits_unless_the_person_unticked_it() {
        let sizes = [60, 50, 10];
        let mut ticks = Ticks::new(3);
        assert_eq!(boxes(&ticks, &sizes, 100), [Some(true), None, Some(true)]);
        // Another folder has room for all.
        assert_eq!(boxes(&ticks, &sizes, 200), [Some(true); 3]);

        ticks.set(0, false);
        ticks.set(0, false);
        assert_eq!(ticks.count, 2);
        // The first left its room to the second.
        assert_eq!(
            boxes(&ticks, &sizes, 100),
            [Some(false), Some(true), Some(true)]
        );
        // And stays unticked where there is room.
        assert_eq!(
            boxes(&ticks, &sizes, 200),
            [Some(false), Some(true), Some(true)]
        );
    }

    /// `Enter` before the facts must copy what is ticked and nothing else.
    #[test]
    fn what_starts_before_the_facts_is_everything_that_is_ticked() {
        let sources = [r"C:\a", r"C:\b"].map(PathBuf::from).to_vec();
        let mut plan = Plan::new(sources, false, Policy::default());
        assert!(plan.tick([0], false).is_none());
        assert!(plan.can_start(false));
        let going = plan.finish();
        assert_eq!(going.sources, [PathBuf::from(r"C:\b")]);
        assert!(going.left_out.is_empty() && going.cost.is_none());
    }

    fn device(disk: u32, name: &str, blocks: bool) -> Device {
        Device {
            disk: Disk::Number(disk),
            name: PathBuf::from(name),
            access: Access::Both,
            hold: Hold::Held,
            blocks,
        }
    }

    fn running(source: &str, device: Device) -> Operation {
        Operation {
            id: OperationId::for_tests(1),
            folder: SourcesFolder::Pending,
            request: Arc::new(Request::Copy {
                policy: Policy::default(),
                sources: vec![PathBuf::from(source)],
                destination: Destination::Folder(PathBuf::from(r"H:\")),
                left_out: Vec::new(),
            }),
            state: State::Running(Running {
                phase: RunningPhase::Executing,
                items: 0,
                bytes: 0,
                passed: 0,
                failures: Default::default(),
                total: None,
                renames: false,
                paused: false,
                yielded: false,
                waiting_for: None,
                current: None,
                calls: 0,
            }),
            restored: false,
            asks: false,
            editable: false,
            can_continue: false,
            removed: false,
            devices: vec![device],
            retries: Vec::new(),
        }
    }

    /// The person decides by this line whether to press Run first. Compared by
    /// their letters, two partitions of one disk would seem free of each other.
    #[test]
    fn waits_names_who_holds_the_disk_and_not_one_that_leaves_room() {
        let strings = english();
        let words = Words {
            strings: &strings,
            numbers: &English,
            windows: &|code| code.to_string(),
        };
        let mut plan = Plan::new(vec![PathBuf::from(r"C:\Work")], false, Policy::default());
        let facts = Facts {
            devices: vec![device(0, "C:", false), device(1, "F:", false)],
            ..Facts::default()
        };
        let found = Found::new(plan.sources(), facts);
        assert!(plan.accept(Arc::new(found)).is_some());
        let says = |device, first| plan.waits(&words, &[running(r"D:\Videos", device)], first);
        assert_eq!(says(device(0, "D:", true), false), "C:, in use by Videos");
        assert_eq!(says(device(0, "D:", true), true), "Nothing, Videos waits");
        assert_eq!(
            says(device(0, "D:", false), false),
            "Nothing, runs beside Videos"
        );
        assert_eq!(
            says(device(2, "G:", true), false),
            "No operation uses C: and F:"
        );
    }
}
