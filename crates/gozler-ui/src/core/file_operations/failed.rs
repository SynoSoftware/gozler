//! The page's Failures (DESIGN.md: What the queue and its failed files say):
//! the files that operations could not do, in groups by reason, by folder or
//! by operation. A list can hold 100,000 files, so everything here is built
//! with the presentation, off the window's thread, and the window asks for one
//! cell at a time.

use super::page::{LookAt, clear_question, commas, name};
use super::retries::{self, Busy, Hold, LocalDrives, Tried, Tries};
use super::*;
use crate::core::unlock::{Words, may_hold};
use gozler_fileops::Place;
use std::ops::Range;

/// Windows' `ERROR_IO_DEVICE`, whose message is too long for a group.
const DRIVE_ERROR: u32 = 1117;

/// Why files are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Cause {
    InUse,
    Denied,
    Unreadable,
    TooLarge,
    /// A link that the destination can't hold.
    Link,
    NoSpace,
    /// The rule kept a newer file at the destination.
    Newer,
    /// The rule or a move left the file alone, because the destination had
    /// it.
    Exists,
    /// Another item has the name of one that a delete was to remove, and
    /// stays.
    Another,
    /// Anything else, with its own text, so nothing is called what it is
    /// not.
    Other(Reason),
}

impl Cause {
    /// The place of its group, from the causes that a person can act on to
    /// those that are no failure.
    pub(super) fn rank(self) -> u8 {
        match self {
            Cause::InUse => 0,
            Cause::Denied => 1,
            Cause::Unreadable => 2,
            Cause::TooLarge => 3,
            Cause::Link => 4,
            Cause::NoSpace => 5,
            Cause::Another | Cause::Other(_) => 6,
            Cause::Newer => 7,
            Cause::Exists => 8,
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Cause::InUse => Glyph::Lock,
            Cause::Denied => Glyph::Shield,
            Cause::TooLarge | Cause::NoSpace => Glyph::HardDrive,
            Cause::Unreadable | Cause::Other(_) => Glyph::Warning,
            Cause::Link | Cause::Newer | Cause::Exists | Cause::Another => Glyph::Info,
        }
    }

    /// The few words of its group and of a row's Reason, and the whole
    /// sentence for a tooltip.
    fn texts(self, words: &Words) -> [String; 2] {
        let keys = match self {
            Cause::InUse => ["operations_page.in_use", "operations_page.in_use_tip"],
            Cause::Denied => ["operations_page.denied", "operations_page.denied_tip"],
            Cause::Unreadable => [
                "operations_page.unreadable",
                "operations_page.unreadable_tip",
            ],
            Cause::TooLarge => ["operations_page.too_large", "operations_page.too_large_tip"],
            Cause::Link => ["operations_page.link", "operations_page.link_tip"],
            Cause::NoSpace => [
                "operations_page.no_space",
                "file_operations.reason_no_space",
            ],
            Cause::Newer => ["operations_page.newer", "operations_page.newer_tip"],
            Cause::Exists => ["operations_page.exists", "operations_page.exists_tip"],
            Cause::Another => ["operations_page.another", "operations_page.another_tip"],
            Cause::Other(reason) => {
                let text = reason_text(words.strings, words.numbers, reason, words.windows);
                if reason == Reason::Failed(DRIVE_ERROR) {
                    return [words.text("operations_page.drive_error"), text];
                }
                // Windows' message is a sentence, and a count follows the words.
                return [text.trim_end_matches('.').to_owned(), text];
            }
        };
        keys.map(|key| words.text(key))
    }

    /// Counts one more file of it in `causes`.
    pub(super) fn count_in(self, causes: &mut Vec<(Cause, u64)>) {
        match causes.iter_mut().find(|(counted, _)| *counted == self) {
            Some((_, count)) => *count += 1,
            None => causes.push((self, 1)),
        }
    }
}

/// What the person does with some files.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Advice {
    pub(crate) glyph: Glyph,
    pub(crate) text: String,
    /// The one path in `text`, which a press shows in its folder.
    pub(crate) target: Option<PathBuf>,
}

/// What the advice for some files needs beside the files themselves.
pub(super) struct Help<'a> {
    /// Where their operation writes, "Z:".
    pub(super) drive: Option<&'a str>,
    /// What the only one of them, a link, points to.
    pub(super) link: Option<&'a Path>,
    /// The last retry left files that failed again.
    pub(super) failed_again: bool,
}

impl Help<'_> {
    /// The advice for the files that `footer` is about; `None` when it is
    /// about none.
    pub(super) fn advice(&self, words: &Words, footer: &Footer) -> Option<Advice> {
        let &(cause, count) = footer.causes.first()?;
        let advice = |glyph, text| Advice {
            glyph,
            text,
            target: None,
        };
        if let Some(help) = (footer.tries).help(words, footer.causes.len() == 1) {
            return Some(advice(Glyph::Info, help));
        }
        if let (Cause::Link, Some((link, drive))) = (cause, self.link.zip(self.drive)) {
            let text =
                (words.strings).format("operations_page.helps_link", &[&text_of(link), drive]);
            return Some(Advice {
                target: Some(link.to_owned()),
                ..advice(cause.glyph(), text)
            });
        }
        let text = self.text(words, &footer.tries, (cause, count));
        Some(advice(cause.glyph(), text))
    }

    /// The advice for `count` files that `cause` alone is about.
    fn text(&self, words: &Words, tries: &Tries, (cause, count): (Cause, u64)) -> String {
        let never = tries.never();
        let key = match cause {
            Cause::Newer => return words.count("operations_page.helps_newer", count, &[]),
            Cause::Exists => return words.count("operations_page.helps_exists", count, &[]),
            // Windows' text alone tells few people what to do.
            Cause::Other(Reason::Failed(code)) => {
                let key = match never {
                    None => "operations_page.helps_error",
                    Some(_) => "operations_page.helps_error_only",
                };
                return words.strings.format(key, &[&code.to_string()]);
            }
            _ if never.is_some() => never.unwrap_or_default(),
            Cause::InUse if tries.may_unlock() && !self.failed_again => {
                "operations_page.helps_in_use"
            }
            Cause::InUse => "operations_page.helps_close",
            Cause::Denied if tries.needs_administrator() => "operations_page.helps_rights",
            Cause::Denied => "operations_page.helps_denied",
            Cause::Unreadable => "operations_page.helps_unreadable",
            Cause::NoSpace => "operations_page.helps_no_space",
            Cause::TooLarge | Cause::Link | Cause::Another | Cause::Other(_) => {
                "operations_page.helps_again"
            }
        };
        words.text(key)
    }
}

/// "Access denied: 30, In use: 4".
pub(super) fn causes_text(words: &Words, causes: &[(Cause, u64)]) -> String {
    let counted = causes.iter().map(|&(cause, count)| {
        let [caption, _] = cause.texts(words);
        let count = words.numbers.integer(count);
        (words.strings).format("file_operations.state_label", &[&caption, &count])
    });
    commas(words, counted)
}

/// What the files are grouped by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Grouping {
    #[default]
    Reason,
    Folder,
    Operation,
}

impl Grouping {
    pub(crate) const ALL: [Grouping; 3] = [Grouping::Reason, Grouping::Folder, Grouping::Operation];

    /// The header of the groups.
    pub(crate) fn header(self) -> &'static str {
        match self {
            Grouping::Reason => "file_operations.column_reason",
            Grouping::Folder => "operations_page.folder",
            Grouping::Operation => "operations_page.operation",
        }
    }
}

/// A group in the list at the left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    /// The files of [`Tree::all`]. Its group shows only when no single group
    /// holds them. The one that does stands for it otherwise.
    All,
    Operation(OperationId),
    Cause {
        cause: Cause,
        /// The dialog can leave a file out for the same cause that another
        /// fails for, and only the second is a failure.
        failed: bool,
    },
    /// The path of the folder, folded.
    Folder(Vec<u16>),
}

/// The files that an operation lists: with its outcome once it ended, and
/// with its progress while it runs.
#[derive(Clone, Debug)]
pub(super) enum Source {
    Ended(Arc<Outcome>),
    Running(Arc<Vec<Arc<Listed>>>),
}

impl Source {
    /// `None` when `operation` lists no file.
    pub(super) fn of(operation: &Operation) -> Option<Source> {
        match &operation.state {
            State::Ended(outcome) if !outcome.listed.is_empty() => {
                Some(Source::Ended(Arc::clone(outcome)))
            }
            State::Running(running) if !running.failures.is_empty() => {
                Some(Source::Running(Arc::clone(&running.failures)))
            }
            _ => None,
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Source::Ended(outcome) => outcome.listed.len(),
            Source::Running(failures) => failures.len(),
        }
    }

    pub(super) fn entry(&self, at: usize) -> &Listed {
        match self {
            Source::Ended(outcome) => &outcome.listed[at],
            Source::Running(failures) => &failures[at],
        }
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = &Listed> {
        (0..self.len()).map(|at| self.entry(at))
    }

    /// Whether the operation still runs, so nothing can try its files again
    /// or take them off the list yet.
    pub(super) fn runs(&self) -> bool {
        matches!(self, Source::Running(_))
    }

    /// Whether `other` is the same list.
    pub(super) fn is(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::Ended(one), Source::Ended(other)) => Arc::ptr_eq(one, other),
            (Source::Running(one), Source::Running(other)) => Arc::ptr_eq(one, other),
            _ => false,
        }
    }
}

/// The operations of `listed` that list files, each with them.
pub(super) fn sources(listed: &[Operation]) -> impl Iterator<Item = (&Operation, Source)> {
    (listed.iter()).filter_map(|operation| Some((operation, Source::of(operation)?)))
}

/// What the person chose in Failures.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Choice {
    grouping: Grouping,
    /// The grouping that the person chose. The files of one operation show
    /// under it whatever that is.
    chosen: Grouping,
    groups: Vec<Key>,
    folded: HashSet<Key>,
    pub(super) sort: Option<HeaderSort>,
    find: String,
    /// The groups that were selected before Find, which come back after it.
    before: Option<Vec<Key>>,
}

impl Choice {
    /// The choice when the page opens again, which keeps the person's grouping.
    pub(super) fn anew(&self) -> Choice {
        Choice {
            grouping: self.chosen,
            chosen: self.chosen,
            ..Choice::default()
        }
    }

    /// What stands in Find.
    pub(super) fn text(&self) -> &str {
        &self.find
    }

    /// Shows the files of the operations `ids`, or all of them when it is
    /// empty.
    pub(super) fn show(&mut self, ids: Vec<OperationId>) {
        if ids.is_empty() {
            self.grouping = self.chosen;
            self.groups = vec![Key::All];
        } else {
            self.grouping = Grouping::Operation;
            self.groups = ids.into_iter().map(Key::Operation).collect();
        }
        self.find.clear();
        self.before = None;
    }

    /// Whether that changed the groups. Those of one grouping are not those of
    /// another, so none of them stays selected.
    pub(super) fn regroup(&mut self, grouping: Grouping) -> bool {
        if self.grouping == grouping {
            return false;
        }
        (self.grouping, self.chosen) = (grouping, grouping);
        self.groups = vec![Key::All];
        self.before = self.before.take().map(|_| vec![Key::All]);
        true
    }

    /// All files and a group beside it say two things, so the one that was
    /// added stays.
    pub(super) fn select(&mut self, mut keys: Vec<Key>) {
        if keys.len() > 1 && keys.contains(&Key::All) {
            if self.groups.contains(&Key::All) {
                keys.retain(|key| *key != Key::All);
            } else {
                keys = vec![Key::All];
            }
        }
        self.groups = keys;
    }

    pub(super) fn fold(&mut self, key: Key, open: Option<bool>) {
        if open.unwrap_or_else(|| self.folded.contains(&key)) {
            self.folded.remove(&key);
        } else {
            self.folded.insert(key);
        }
    }

    pub(super) fn find(&mut self, text: String) {
        if self.find.is_empty() && !text.is_empty() {
            self.before = Some(std::mem::replace(&mut self.groups, vec![Key::All]));
        } else if text.is_empty()
            && let Some(before) = self.before.take()
        {
            self.groups = before;
        }
        self.find = text;
    }
}

/// An operation that lists files.
#[derive(Debug)]
struct Owner {
    id: OperationId,
    glyph: Glyph,
    name: String,
    /// The folder that holds its files, or empty when they have none in
    /// common.
    from: String,
    to: Option<String>,
    request: Arc<Request>,
    source: Source,
}

/// One listed file: its operation, and its place in that operation's list.
#[derive(Clone, Copy, Debug)]
struct At {
    owner: u32,
    entry: u32,
}

/// Every listed file, with the order of each column.
#[derive(Debug)]
struct Files {
    strings: Strings,
    owners: Vec<Owner>,
    files: Vec<At>,
    causes: HashMap<Cause, [String; 2]>,
    /// The files in the ascending order of each [`Column`].
    orders: [Vec<u32>; Column::ALL.len()],
}

/// The columns of the files; a [`HeaderSort`] counts them in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Column {
    Name,
    Reason,
    Folder,
    Operation,
    Size,
}

impl Column {
    pub(crate) const ALL: [Column; 5] = [
        Column::Name,
        Column::Reason,
        Column::Folder,
        Column::Operation,
        Column::Size,
    ];

    pub(crate) fn header(self) -> &'static str {
        match self {
            Column::Name => "operations_page.name",
            Column::Reason => "file_operations.column_reason",
            Column::Size => "operations_page.size",
            Column::Folder => "operations_page.folder",
            Column::Operation => "operations_page.operation",
        }
    }
}

fn folded(text: &str) -> Vec<u16> {
    fold(&text.encode_utf16().collect::<Vec<u16>>())
}

impl Files {
    fn of(words: &Words, listed: &[Operation]) -> Files {
        let owners: Vec<Owner> = sources(listed)
            .map(|(operation, source)| {
                let ends = card_ends(words.strings, words.numbers, operation);
                Owner {
                    id: operation.id,
                    glyph: glyph_of(&operation.request),
                    name: name(words, &operation.request),
                    from: from_of(operation).to_owned(),
                    to: ends.to,
                    request: Arc::clone(&operation.request),
                    source,
                }
            })
            .collect();
        let count = |n: usize| u32::try_from(n).expect("a report's files fit in memory");
        let files: Vec<At> = (owners.iter().enumerate())
            .flat_map(|(owner, one)| {
                (0..one.source.len()).map(move |entry| At {
                    owner: count(owner),
                    entry: count(entry),
                })
            })
            .collect();
        let mut files = Files {
            strings: words.strings.clone(),
            owners,
            files,
            causes: HashMap::new(),
            orders: Default::default(),
        };
        for at in 0..count(files.files.len()) {
            let cause = files.cause(at);
            files
                .causes
                .entry(cause)
                .or_insert_with(|| cause.texts(words));
        }
        files.orders = files.orders();
        files
    }

    /// Whether these are still the files of `listed` in the same language.
    fn are_of(&self, words: &Words, listed: &[Operation]) -> bool {
        self.strings == *words.strings
            && sources(listed).count() == self.owners.len()
            && sources(listed)
                .zip(&self.owners)
                .all(|((operation, source), owner)| {
                    source.is(&owner.source) && from_of(operation) == owner.from
                })
    }

    fn orders(&self) -> [Vec<u32>; Column::ALL.len()] {
        let all = || 0..self.files.len() as u32;
        let names: Vec<Vec<u16>> = all().map(|at| folded(&self.name(at))).collect();
        let mut by_name: Vec<u32> = all().collect();
        by_name.sort_by(|&a, &b| names[a as usize].cmp(&names[b as usize]));
        // The other columns are stable sorts of this order, so equal values
        // stand by name.
        let ranked = |rank: &dyn Fn(u32) -> usize| {
            let mut order = by_name.clone();
            order.sort_by_key(|&at| rank(at));
            order
        };
        let ranks = |mut texts: Vec<Vec<u16>>| {
            texts.sort_unstable();
            texts.dedup();
            texts
        };
        let place = |texts: &[Vec<u16>], text: &str| {
            let text = folded(text);
            texts.partition_point(|other| *other < text)
        };
        let causes = ranks(self.causes.values().map(|[text, _]| folded(text)).collect());
        let causes: HashMap<Cause, usize> = (self.causes.iter())
            .map(|(&cause, [text, _])| (cause, place(&causes, text)))
            .collect();
        let owners = ranks(self.owners.iter().map(|one| folded(&one.name)).collect());
        let owners: Vec<usize> = (self.owners.iter())
            .map(|one| place(&owners, &one.name))
            .collect();
        let folders: Vec<Vec<u16>> = all().map(|at| folded(&self.folder(at))).collect();
        let mut by_folder = by_name.clone();
        by_folder.sort_by(|&a, &b| folders[a as usize].cmp(&folders[b as usize]));
        let mut by_size = by_name.clone();
        by_size.sort_by_key(|&at| self.entry(at).size);
        let by_cause = ranked(&|at| causes[&self.cause(at)]);
        let by_owner = ranked(&|at| owners[self.files[at as usize].owner as usize]);
        [by_name, by_cause, by_folder, by_owner, by_size]
    }

    fn owner(&self, at: u32) -> &Owner {
        &self.owners[self.files[at as usize].owner as usize]
    }

    fn entry(&self, at: u32) -> &Listed {
        (self.owner(at).source).entry(self.files[at as usize].entry as usize)
    }

    fn cause(&self, at: u32) -> Cause {
        Cause::of(&self.owner(at).request, self.entry(at).reason)
    }

    fn name(&self, at: u32) -> String {
        name_of(&text_of(&self.entry(at).path)).to_owned()
    }

    /// The file's folder below the operation's own, and the whole path of
    /// one that stands in that folder itself or outside it.
    fn folder(&self, at: u32) -> String {
        let path = text_of(&self.entry(at).path);
        let folder = parent_of(&path);
        match relative_to(folder, &self.owner(at).from) {
            // A drive's root ends with its `\`, so nothing is left of it.
            "" => folder.to_owned(),
            inside => inside.to_owned(),
        }
    }

    /// Whether Find's `text`, folded, is in what the row says.
    fn matches(&self, at: u32, text: &[u16]) -> bool {
        let has = |of: &str| folded(of).windows(text.len()).any(|part| part == text);
        let [caption, tip] = &self.causes[&self.cause(at)];
        has(&text_of(&self.entry(at).path)) || has(caption) || has(tip)
    }
}

/// A row of the list at the left.
#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub(crate) key: Key,
    pub(crate) label: String,
    pub(crate) tip: String,
    pub(crate) glyph: Glyph,
    /// How far it is indented.
    pub(crate) level: usize,
    /// Whether it is open; `None` for one without groups under it.
    pub(crate) open: Option<bool>,
    /// Its files, as places in [`Tree::order`].
    files: Range<usize>,
}

impl Group {
    pub(crate) fn count(&self) -> usize {
        self.files.len()
    }
}

/// Every group, each before the groups under it. The files stand
/// in the order of the groups, so a group is a range of them.
#[derive(Debug)]
struct Tree {
    groups: Vec<Group>,
    order: Vec<u32>,
    /// What [`Key::All`] stands for: by reason only the files that failed,
    /// when some did, because the others are as the person chose.
    all: Range<usize>,
    /// Whether it stands for the files that failed.
    is_failures: bool,
}

/// The files of each folder, by the folded names of its path, with the names
/// as they show.
type Folders = HashMap<Vec<Vec<u16>>, (Vec<String>, Vec<u32>)>;

/// A folder that holds listed files itself.
struct Spot {
    parts: Vec<Vec<u16>>,
    names: Vec<String>,
    files: Range<usize>,
}

impl Tree {
    fn of(words: &Words, files: &Files, choice: &Choice) -> Tree {
        let find = folded(&choice.find);
        let found: Vec<u32> = (0..files.files.len() as u32)
            .filter(|&at| find.is_empty() || files.matches(at, &find))
            .collect();
        let mut tree = Tree {
            groups: Vec::new(),
            order: Vec::new(),
            all: 0..found.len(),
            is_failures: false,
        };
        let mut all = "operations_page.all_items";
        match choice.grouping {
            Grouping::Reason => {
                let failed = tree.add_causes(files, found);
                if failed > 0 {
                    tree.all = 0..failed;
                    tree.is_failures = true;
                    all = "operations_page.all_failures";
                }
            }
            Grouping::Folder => tree.add_folders(files, found),
            Grouping::Operation => tree.add_operations(words, files, &found),
        }
        if !tree.all.is_empty() && !tree.groups.iter().any(|group| group.files == tree.all) {
            tree.groups.insert(
                0,
                Group {
                    key: Key::All,
                    label: words.text(all),
                    tip: String::new(),
                    glyph: Glyph::View,
                    level: 0,
                    open: None,
                    files: tree.all.clone(),
                },
            );
        }
        for index in 0..tree.groups.len() {
            let level = tree.groups[index].level;
            let is_parent = (tree.groups.get(index + 1)).is_some_and(|next| next.level > level);
            let key = &tree.groups[index].key;
            tree.groups[index].open = is_parent.then(|| !choice.folded.contains(key));
        }
        tree
    }

    /// Adds a group for each cause, those of failures first, and returns how
    /// many files failed.
    fn add_causes(&mut self, files: &Files, found: Vec<u32>) -> usize {
        let mut groups: Vec<((Cause, bool), Vec<u32>)> = Vec::new();
        for at in found {
            let kind = (files.cause(at), has_failed(files.entry(at).reason));
            match groups.iter_mut().find(|(other, _)| *other == kind) {
                Some((_, these)) => these.push(at),
                None => groups.push((kind, vec![at])),
            }
        }
        groups.sort_by_key(|((cause, failed), _)| (!failed, cause.rank(), &files.causes[cause][0]));
        let mut count = 0;
        for ((cause, failed), these) in groups {
            let [label, tip] = files.causes[&cause].clone();
            let start = self.order.len();
            self.order.extend(these);
            if failed {
                count = self.order.len();
            }
            self.groups.push(Group {
                key: Key::Cause { cause, failed },
                label,
                tip,
                glyph: cause.glyph(),
                level: 0,
                open: None,
                files: start..self.order.len(),
            });
        }
        count
    }

    /// Adds a group for each operation, in whose order `found` is.
    fn add_operations(&mut self, words: &Words, files: &Files, found: &[u32]) {
        let owner = |at: &u32| files.files[*at as usize].owner;
        for these in found.chunk_by(|one, next| owner(one) == owner(next)) {
            let one = files.owner(these[0]);
            let start = self.order.len();
            self.order.extend(these);
            self.groups.push(Group {
                key: Key::Operation(one.id),
                label: one.name.clone(),
                tip: route(words, one),
                glyph: one.glyph,
                level: 0,
                open: None,
                files: start..self.order.len(),
            });
        }
    }

    fn add_folders(&mut self, files: &Files, found: Vec<u32>) {
        let mut folders = Folders::new();
        for at in found {
            let path = text_of(&files.entry(at).path);
            let names = split(parent_of(&path));
            let parts = names.iter().map(|name| folded(name)).collect();
            (folders.entry(parts).or_insert((names, Vec::new())).1).push(at);
        }
        let mut folders: Vec<_> = folders.into_iter().collect();
        // By name at each level, a folder before those in it.
        folders.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        let mut spots = Vec::new();
        for (parts, (names, these)) in folders {
            let start = self.order.len();
            self.order.extend(these);
            // A name without a folder stands under no group.
            if !parts.is_empty() {
                spots.push(Spot {
                    parts,
                    names,
                    files: start..self.order.len(),
                });
            }
        }
        self.add_branches(&spots, 0, 0);
    }

    /// Adds the folders of `spots` from the part `depth` on. A folder that
    /// holds only the next one is joined with it.
    fn add_branches(&mut self, spots: &[Spot], depth: usize, level: usize) {
        let mut rest = spots;
        while let Some(first) = rest.first() {
            let count = rest.partition_point(|spot| spot.parts[depth] <= first.parts[depth]);
            let (branch, after) = rest.split_at(count);
            rest = after;
            let mut end = depth + 1;
            while first.parts.len() > end
                && branch
                    .iter()
                    .all(|spot| spot.parts[end] == first.parts[end])
            {
                end += 1;
            }
            let last = branch.last().expect("a branch holds its first folder");
            self.groups.push(Group {
                key: Key::Folder(first.parts[..end].join(&u16::from(b'\\'))),
                tip: first.names[..end].join("\\"),
                label: first.names[depth..end].join("\\"),
                glyph: Glyph::Folder,
                level,
                open: None,
                files: first.files.start..last.files.end,
            });
            let own = usize::from(first.parts.len() == end);
            self.add_branches(&branch[own..], end, level + 1);
        }
    }
}

/// The folder that holds what `operation` takes; empty while the queue has
/// not worked it out, and for several folders.
fn from_of(operation: &Operation) -> &str {
    match &operation.folder {
        SourcesFolder::Shared(folder) => folder,
        SourcesFolder::Several | SourcesFolder::Pending => "",
    }
}

/// `path` relative to the folder `from`, or `path` whole when it is not
/// inside it or `from` is empty.
fn relative_to<'a>(path: &'a str, from: &str) -> &'a str {
    if from.is_empty() {
        return path;
    }
    let from = from.trim_end_matches('\\');
    match path.get(..from.len()) {
        Some(start) if start.eq_ignore_ascii_case(from) && path[from.len()..].starts_with('\\') => {
            &path[from.len() + 1..]
        }
        _ => path,
    }
}

/// The folders of `path`; a server's `\\` stays with its name.
fn split(path: &str) -> Vec<String> {
    let (server, rest) = match path.strip_prefix(r"\\") {
        Some(rest) => (r"\\", rest),
        None => ("", path),
    };
    let mut names: Vec<String> = (rest.split('\\'))
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if let Some(first) = names.first_mut() {
        first.insert_str(0, server);
    }
    names
}

/// "Copy Music to D:\Backup".
fn route(words: &Words, owner: &Owner) -> String {
    let (key, place) = match &owner.to {
        Some(to) => ("operations_page.route_to", to),
        None if owner.from.is_empty() => return owner.name.clone(),
        None => ("operations_page.route_from", &owner.from),
    };
    words.strings.format(key, &[&owner.name, place])
}

/// The two lists of Failures.
#[derive(Debug)]
pub(crate) struct Lists {
    choice: Choice,
    files: Arc<Files>,
    tree: Arc<Tree>,
    /// The groups that no closed group hides.
    pub(crate) groups: Vec<Group>,
    /// The files of the selected groups, in the order they show.
    rows: Vec<u32>,
    /// For each of the owners of the files.
    busy: Vec<Arc<Busy>>,
    /// Whether the chosen groups leave the reason, the folder and the operation
    /// of a file open.
    says_reason: bool,
    says_folder: bool,
    says_operation: bool,
}

/// The line under the files.
#[derive(Debug, PartialEq)]
pub(crate) struct Footer {
    /// "143 items shown · 252 MB · 87 are being retried", then the same with
    /// less, for a window without the room: why the buttons wait is cut last.
    pub(crate) forms: Vec<String>,
    /// The last retry left files that failed again.
    pub(crate) warns: bool,
    /// Each operation with how many files it has.
    pub(crate) tip: String,
    /// What Retry, Replace and Keep both can do with the files.
    pub(crate) tries: Tries,
    /// The size of the files whose size is known.
    pub(super) size: u64,
    /// Why the files are listed, with how many for each cause.
    causes: Vec<(Cause, u64)>,
    /// The operations that list them.
    pub(super) owners: Vec<OperationId>,
    /// The only one of them, when the window can say more of it.
    pub(super) one: Option<LookAt>,
}

impl Lists {
    /// `None` when `prior` still shows the same. A step of a running copy
    /// changes no list, so it builds nothing. `busy` is that of each
    /// operation that [`sources`] gives of `listed`.
    pub(super) fn of(
        words: &Words,
        (listed, busy): (&[Operation], Vec<Arc<Busy>>),
        choice: &mut Choice,
        prior: Option<&Lists>,
    ) -> Option<Lists> {
        let same = prior.filter(|prior| prior.files.are_of(words, listed));
        let same_busy =
            |prior: &Lists| (prior.busy.iter().zip(&busy)).all(|(old, new)| Arc::ptr_eq(old, new));
        if same.is_some_and(|prior| prior.choice == *choice && same_busy(prior)) {
            return None;
        }
        let files = same.map_or_else(
            || Arc::new(Files::of(words, listed)),
            |prior| Arc::clone(&prior.files),
        );
        let same_tree = same.filter(|prior| {
            let prior = &prior.choice;
            (prior.grouping, &prior.find, &prior.folded)
                == (choice.grouping, &choice.find, &choice.folded)
        });
        let tree = same_tree.map_or_else(
            || Arc::new(Tree::of(words, &files, choice)),
            |prior| Arc::clone(&prior.tree),
        );
        // A group whose files are done leaves the selection, and no other
        // takes its place, so a second press acts on no other files.
        let ranges: HashMap<&Key, &Range<usize>> = tree
            .groups
            .iter()
            .map(|one| (&one.key, &one.files))
            .collect();
        let is_done = !tree.is_failures
            && !tree.order.is_empty()
            && prior.is_some_and(|prior| {
                prior.tree.is_failures
                    && (prior.choice.grouping, &prior.choice.find)
                        == (choice.grouping, &choice.find)
            });
        choice.groups.retain(|key| match key {
            Key::All => !is_done,
            key => ranges.contains_key(key),
        });
        let mut shows = vec![false; files.files.len()];
        for key in &choice.groups {
            let range = ranges.get(key).copied().unwrap_or(&tree.all);
            for &at in &tree.order[range.clone()] {
                shows[at as usize] = true;
            }
        }
        let shown = |at: &&u32| shows[**at as usize];
        let rows: Vec<u32> = match choice.sort {
            None => tree.order.iter().filter(shown).copied().collect(),
            Some(sort) => {
                let order = &files.orders[sort.column];
                if sort.descending {
                    order.iter().rev().filter(shown).copied().collect()
                } else {
                    order.iter().filter(shown).copied().collect()
                }
            }
        };
        let mut groups: Vec<Group> = Vec::new();
        let mut closed = None;
        for group in &tree.groups {
            if closed.is_some_and(|level| group.level > level) {
                continue;
            }
            closed = (group.open == Some(false)).then_some(group.level);
            groups.push(group.clone());
        }
        let mut lists = Lists {
            choice: choice.clone(),
            groups,
            rows,
            busy,
            files,
            tree,
            says_reason: true,
            says_folder: true,
            says_operation: true,
        };
        // A column that the person has seen stays until they choose other
        // files, so a retry that ends moves no column.
        let before = prior.filter(|prior| {
            let prior = &prior.choice;
            (prior.grouping, &prior.find, &prior.groups)
                == (choice.grouping, &choice.find, &choice.groups)
        });
        let stays = |says: fn(&Lists) -> bool| before.is_some_and(says);
        lists.says_operation = stays(|prior| prior.says_operation)
            || lists.differ(|at| lists.files.files[at as usize].owner)
            || lists.files.owners.len() > 1 && choice.grouping != Grouping::Operation;
        match choice.grouping {
            Grouping::Reason => {
                lists.says_reason =
                    stays(|prior| prior.says_reason) || lists.differ(|at| lists.files.cause(at));
            }
            Grouping::Folder => {
                lists.says_folder = stays(|prior| prior.says_folder)
                    || lists.differ(|at| lists.files.entry(at).path.parent());
            }
            Grouping::Operation => {}
        }
        Some(lists)
    }

    /// Whether `value` is not the same for every row.
    fn differ<T: PartialEq>(&self, value: impl Fn(u32) -> T) -> bool {
        let mut values = self.rows.iter().map(|&at| value(at));
        let first = values.next();
        values.any(|other| Some(other) != first)
    }

    /// Whether there is no file to show, also without Find.
    pub(crate) fn is_empty(&self) -> bool {
        self.files.files.is_empty()
    }

    /// Whether the rows show the same files as those of `other`. What a row
    /// says can differ, because a retry took its file or ended.
    pub(crate) fn same_rows(&self, other: &Lists) -> bool {
        Arc::ptr_eq(&self.files, &other.files) && self.choice == other.choice
    }

    /// Whether the person sees the files by the same choices, so that other
    /// rows only arrived or left.
    pub(crate) fn same_choice(&self, other: &Lists) -> bool {
        self.choice == other.choice
    }

    /// What the row of the file `at` says while a retry has it.
    fn busy(&self, at: u32) -> Option<&'static str> {
        let At { owner, entry } = self.files.files[at as usize];
        self.busy[owner as usize].says(entry as usize)
    }

    /// What keeps the file `at` from the buttons.
    fn hold(&self, at: u32) -> Hold {
        if self.files.owner(at).source.runs() {
            return Hold::Running;
        }
        let At { owner, entry } = self.files.files[at as usize];
        self.busy[owner as usize].hold(entry as usize)
    }

    pub(crate) fn count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn has_groups(&self) -> bool {
        !self.tree.order.is_empty()
    }

    pub(super) fn is_filtered(&self) -> bool {
        !self.choice.find.is_empty() && !self.is_empty()
    }

    pub(crate) fn is_selected(&self, group: &Group) -> bool {
        self.choice.groups.contains(&group.key)
            || group.files == self.tree.all && self.choice.groups.contains(&Key::All)
    }

    pub(crate) fn sort(&self) -> Option<HeaderSort> {
        self.choice.sort
    }

    pub(crate) fn grouping(&self) -> Grouping {
        self.choice.grouping
    }

    /// The columns that say something. In a small window the operation leaves
    /// its room to the names.
    pub(crate) fn columns(&self, is_small: bool) -> Vec<Column> {
        (Column::ALL.into_iter())
            .filter(|column| match column {
                Column::Reason => self.says_reason,
                Column::Folder => self.says_folder,
                Column::Operation => self.says_operation && !is_small,
                Column::Name | Column::Size => true,
            })
            .collect()
    }

    pub(crate) fn cell(&self, words: &Words, row: usize, column: Column) -> String {
        let Some(&at) = self.rows.get(row) else {
            return String::new();
        };
        let files = &self.files;
        match column {
            // Without the Reason column the name says what a retry does.
            Column::Name => match self.busy(at).filter(|_| !self.says_reason) {
                Some(key) => (words.strings).format(
                    "operations_page.file_state",
                    &[&files.name(at), words.strings.text(key)],
                ),
                None => files.name(at),
            },
            Column::Reason => match self.busy(at) {
                Some(key) => words.text(key),
                None => files.causes[&files.cause(at)][0].clone(),
            },
            Column::Size => (files.entry(at).size)
                .map_or_else(String::new, |n| bytes(words.strings, words.numbers, n)),
            Column::Folder => files.folder(at),
            Column::Operation => files.owner(at).name.clone(),
        }
    }

    /// The icon of the row's reason.
    pub(crate) fn glyph(&self, row: usize) -> Option<Glyph> {
        Some(self.files.cause(*self.rows.get(row)?).glyph())
    }

    /// The whole path, the operation, why the file is listed, and the name
    /// that it was to get.
    pub(crate) fn tip(&self, words: &Words, row: usize) -> String {
        let Some(&at) = self.rows.get(row) else {
            return String::new();
        };
        let entry = self.files.entry(at);
        // A refusal says more than its group, such as the room it needs.
        let why = match entry.reason {
            Reason::Refused(_) => {
                reason_text(words.strings, words.numbers, entry.reason, words.windows)
            }
            _ => self.files.causes[&self.files.cause(at)][1].clone(),
        };
        let mut lines = vec![
            text_of(&entry.path),
            route(words, self.files.owner(at)),
            why,
        ];
        let request = &self.files.owner(at).request;
        if retries::is_unknown(request, entry) {
            lines.push(words.text("operations_page.unknown_tip"));
            if may_hold(request, entry.reason) {
                lines.push(words.text("operations_page.unlock_first"));
            }
        }
        if let Some(Place {
            folder,
            name: Some(name),
            ..
        }) = &entry.to
        {
            lines.push(format!("→ {}", text_of(&folder.join(name))));
        }
        lines.join("\n")
    }

    /// The file that `row` shows, by which the window finds it again after
    /// the list changed.
    pub(crate) fn file(&self, row: usize) -> Option<(OperationId, &Listed)> {
        let at = *self.rows.get(row)?;
        Some((self.files.owner(at).id, self.files.entry(at)))
    }

    /// The paths of `rows`, for Copy path.
    pub(crate) fn paths<'a>(&'a self, rows: &'a [usize]) -> impl Iterator<Item = &'a Path> {
        (self.places(Some(rows))).map(move |at| self.files.entry(at).path.as_path())
    }

    /// Whether a file that is shown belongs to work other than a delete.
    pub(super) fn shows_others(&self) -> bool {
        (self.rows.iter()).any(|&at| !is_delete(&self.files.owner(at).request))
    }

    /// Gives `take` each file of `rows`, or each that is shown, that the
    /// buttons can take.
    pub(super) fn each(
        &self,
        rows: Option<&[usize]>,
        mut take: impl FnMut(OperationId, &Request, &Listed),
    ) {
        for at in self.free(rows) {
            let owner = self.files.owner(at);
            take(owner.id, &owner.request, self.files.entry(at));
        }
    }

    /// The [`Lists::places`] that nothing keeps from the buttons.
    fn free<'a>(&'a self, rows: Option<&'a [usize]>) -> impl Iterator<Item = u32> + 'a {
        (self.places(rows)).filter(move |&at| self.hold(at) == Hold::Free)
    }

    /// The files of `rows`, or all that are shown.
    fn places<'a>(&'a self, rows: Option<&'a [usize]>) -> impl Iterator<Item = u32> + 'a {
        let all = rows.is_none().then_some(&self.rows);
        let some = rows.into_iter().flatten();
        (all.into_iter().flatten().copied())
            .chain(some.filter_map(move |&row| self.rows.get(row).copied()))
    }

    /// The footer for the selected `rows`; `None` when none is selected and
    /// the commands act on every file that is shown. `tried` says what the
    /// last retries came to.
    pub(super) fn footer(
        &self,
        words: &Words,
        rows: Option<&[usize]>,
        local: &LocalDrives,
        tried: Option<Tried>,
    ) -> Footer {
        let (mut size, mut unknown) = (0u64, 0u64);
        let mut causes = Vec::new();
        let mut owners: Vec<u64> = vec![0; self.files.owners.len()];
        let mut tries = Tries::default();
        for at in self.places(rows) {
            let entry = self.files.entry(at);
            tries.add(&self.files.owner(at).request, entry, self.hold(at), local);
            match entry.size {
                Some(known) => size = size.saturating_add(known),
                None => unknown += 1,
            }
            owners[self.files.files[at as usize].owner as usize] += 1;
            self.files.cause(at).count_in(&mut causes);
        }
        let count: u64 = owners.iter().sum();
        if count == 0 {
            // The selected files left the list. The buttons then take none,
            // and the facts are of all that show.
            for at in self.places(None) {
                owners[self.files.files[at as usize].owner as usize] += 1;
            }
        }
        let mut places = self.places(rows);
        let one = places.next().filter(|_| places.next().is_none());
        let key = match rows {
            None if self.rows.len() == self.files.files.len() => "operations_page.all_shown",
            None => "operations_page.files_shown",
            Some(_) => "operations_page.files_selected",
        };
        // The only row says it all itself.
        let is_told = count == 1 && self.rows.len() == 1;
        let sizes =
            (unknown < count && !is_told).then(|| bytes(words.strings, words.numbers, size));
        let unknown = (unknown > 0 && unknown < count)
            .then(|| words.count("operations_page.sizes_unknown", unknown, &[]));
        let shown = (count > 0 && !is_told).then(|| words.count(key, count, &[]));
        let sizes: Vec<String> = sizes.into_iter().chain(unknown).collect();
        // An empty list says itself what the retry came to.
        let tried = tried.filter(|_| !self.rows.is_empty());
        let says: Vec<String> = (tried.map(|tried| tried.text(words)).into_iter())
            .chain(tries.says(words))
            .collect();
        let form = |parts: &[&[String]]| {
            (words.strings).join_parts(parts.iter().copied().flatten().cloned())
        };
        let shown = shown.as_slice();
        let mut forms = vec![form(&[shown, &sizes, &says]), form(&[shown, &says])];
        if !says.is_empty() {
            forms.push(form(&[&says]));
        }
        forms.dedup();
        let these: Vec<(&Owner, u64)> = (self.files.owners.iter().zip(owners))
            .filter(|(_, count)| *count > 0)
            .collect();
        let labelled = |text: &str, count: u64| {
            let count = words.numbers.integer(count);
            (words.strings).format("file_operations.state_label", &[text, &count])
        };
        Footer {
            forms,
            warns: tried.is_some_and(|tried| tried.failed > 0),
            tip: (these.iter())
                .map(|(one, count)| labelled(&route(words, one), *count))
                .collect::<Vec<_>>()
                .join("\n"),
            tries,
            size,
            causes,
            owners: these.iter().map(|(one, _)| one.id).collect(),
            one: one.and_then(|at| self.look_at(at)),
        }
    }

    /// What the window can say more of the file `at`.
    fn look_at(&self, at: u32) -> Option<LookAt> {
        let entry = self.files.entry(at);
        let other = match self.files.cause(at) {
            Cause::Link => None,
            Cause::Newer | Cause::Exists => {
                let Place { folder, name, .. } = entry.to.as_ref()?;
                let name = name.as_deref().or(entry.path.file_name())?;
                Some(folder.join(name))
            }
            _ => return None,
        };
        Some(LookAt {
            path: entry.path.clone(),
            other,
        })
    }

    /// Clear's question for the selected `rows`, or for all that are shown,
    /// without those that the buttons can't take.
    pub(crate) fn question(&self, words: &Words, rows: Option<&[usize]>) -> Option<Question> {
        let count = self.free(rows).count() as u64;
        (count > 0).then(|| clear_question(words, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Folder column, Find and the groups by folder name a file by this,
    /// so one that is not in the operation's folder needs its whole path.
    #[test]
    fn a_file_is_named_relative_to_the_from_folder() {
        let inside = relative_to(r"C:\Photos\2026\a.jpg", r"C:\photos");
        assert_eq!(inside, r"2026\a.jpg");
        assert_eq!(relative_to(r"C:\a.txt", r"C:\"), "a.txt");
        assert_eq!(
            relative_to(r"C:\Photos 2\a", r"C:\Photos"),
            r"C:\Photos 2\a"
        );
        assert_eq!(relative_to(r"D:\a.txt", r"C:\Photos"), r"D:\a.txt");
        assert_eq!(relative_to(r"\\nas\media", ""), r"\\nas\media");
    }
}
