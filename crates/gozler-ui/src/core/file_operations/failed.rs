//! The two Failed tabs (DESIGN.md: What the queue and its failed files say):
//! the files that ended operations list, in groups by reason or by folder. A
//! list can hold 100,000 files, so everything here is built with the
//! presentation, off the window's thread, and the window asks for one cell at
//! a time.

use super::page::{clear_question, name};
use super::retries::{self, Busy, LocalDrives, Tries};
use super::*;
use crate::core::unlock::{Words, may_hold};
use gozler_fileops::Place;
use std::ops::Range;

/// Why files are listed. Each cause is one group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Cause {
    InUse,
    Denied,
    Unreadable,
    TooLarge,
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
            Cause::NoSpace => 4,
            Cause::Another | Cause::Other(_) => 5,
            Cause::Newer => 6,
            Cause::Exists => 7,
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Cause::InUse => Glyph::Lock,
            Cause::Denied => Glyph::Shield,
            Cause::TooLarge | Cause::NoSpace => Glyph::HardDrive,
            Cause::Unreadable | Cause::Other(_) => Glyph::Warning,
            Cause::Newer | Cause::Exists | Cause::Another => Glyph::Info,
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
            Cause::NoSpace => [
                "operations_page.no_space",
                "file_operations.reason_no_space",
            ],
            Cause::Newer => ["operations_page.newer", "operations_page.newer_tip"],
            Cause::Exists => ["operations_page.exists", "operations_page.exists_tip"],
            Cause::Another => ["operations_page.another", "operations_page.another_tip"],
            Cause::Other(reason) => {
                let text = reason_text(words.strings, words.numbers, reason, words.windows);
                return [text.clone(), text];
            }
        };
        keys.map(|key| words.text(key))
    }
}

/// "Access denied: 30, In use: 4".
pub(super) fn causes_text(words: &Words, causes: &[(Cause, u64)]) -> String {
    let counted = causes.iter().map(|&(cause, count)| {
        let [caption, _] = cause.texts(words);
        let count = words.numbers.integer(count);
        (words.strings).format("file_operations.state_label", &[&caption, &count])
    });
    counted
        .reduce(|all, next| {
            words
                .strings
                .format("operations_page.comma", &[&all, &next])
        })
        .unwrap_or_default()
}

/// A group in the list at the left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    All,
    Operation(OperationId),
    Cause(OperationId, Cause),
    /// The folder by its path below the operation's own, folded.
    Folder(OperationId, Vec<u16>),
}

impl Key {
    fn operation(&self) -> Option<OperationId> {
        match self {
            Key::All => None,
            Key::Operation(id) | Key::Cause(id, _) | Key::Folder(id, _) => Some(*id),
        }
    }
}

/// What the person chose on the Failed tabs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Choice {
    pub(super) by_folder: bool,
    groups: Vec<Key>,
    folded: HashSet<Key>,
    pub(super) sort: Option<HeaderSort>,
    find: String,
    /// The groups that were selected before Find, which come back after it.
    before: Option<Vec<Key>>,
}

impl Choice {
    /// What stands in Find.
    pub(super) fn text(&self) -> &str {
        &self.find
    }

    /// Shows the files of `keys`, or all of them when it is empty.
    pub(super) fn show(&mut self, keys: Vec<Key>) {
        self.groups = if keys.is_empty() {
            vec![Key::All]
        } else {
            keys
        };
        self.find.clear();
        self.before = None;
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

    /// The operations of the selected groups; empty for All files.
    pub(super) fn operations(&self) -> Vec<OperationId> {
        self.groups.iter().filter_map(Key::operation).collect()
    }
}

/// An ended operation that lists files.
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
    outcome: Arc<Outcome>,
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
    Size,
    Folder,
    Operation,
}

impl Column {
    pub(crate) const ALL: [Column; 5] = [
        Column::Name,
        Column::Reason,
        Column::Size,
        Column::Folder,
        Column::Operation,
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
        let owners: Vec<Owner> = ended(listed)
            .map(|(operation, outcome)| {
                let ends = card_ends(words.strings, words.numbers, operation);
                Owner {
                    id: operation.id,
                    glyph: glyph_of(&operation.request),
                    name: name(words, &operation.request),
                    from: match &operation.folder {
                        SourcesFolder::Shared(folder) => folder.clone(),
                        _ => String::new(),
                    },
                    to: ends.to,
                    request: Arc::clone(&operation.request),
                    outcome: Arc::clone(outcome),
                }
            })
            .collect();
        let count = |n: usize| u32::try_from(n).expect("a report's files fit in memory");
        let files: Vec<At> = (owners.iter().enumerate())
            .flat_map(|(owner, one)| {
                (0..one.outcome.listed.len()).map(move |entry| At {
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
            && ended(listed).count() == self.owners.len()
            && ended(listed)
                .zip(&self.owners)
                .all(|((_, outcome), owner)| Arc::ptr_eq(outcome, &owner.outcome))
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
        [by_name, by_cause, by_size, by_folder, by_owner]
    }

    fn owner(&self, at: u32) -> &Owner {
        &self.owners[self.files[at as usize].owner as usize]
    }

    fn entry(&self, at: u32) -> &Listed {
        &self.owner(at).outcome.listed[self.files[at as usize].entry as usize]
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

pub(super) fn ended(listed: &[Operation]) -> impl Iterator<Item = (&Operation, &Arc<Outcome>)> {
    listed
        .iter()
        .filter_map(|operation| match &operation.state {
            State::Ended(outcome) if !outcome.listed.is_empty() => Some((operation, outcome)),
            _ => None,
        })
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

/// Every group of one tab, each before the groups under it. The files stand
/// in the order of the groups, so a group is a range of them.
#[derive(Debug)]
struct Tree {
    groups: Vec<Group>,
    order: Vec<u32>,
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
        let mut tree = Tree {
            groups: Vec::new(),
            order: Vec::new(),
        };
        let mut at = 0;
        for owner in &files.owners {
            let all = at..at + owner.outcome.listed.len() as u32;
            at = all.end;
            let found: Vec<u32> = all
                .filter(|&at| find.is_empty() || files.matches(at, &find))
                .collect();
            if found.is_empty() {
                continue;
            }
            let start = tree.order.len();
            let several = files.owners.len() > 1;
            if several {
                tree.groups.push(Group {
                    key: Key::Operation(owner.id),
                    label: owner.name.clone(),
                    tip: route(words, owner),
                    glyph: owner.glyph,
                    level: 0,
                    open: Some(true),
                    files: start..start + found.len(),
                });
            }
            let level = usize::from(several);
            if choice.by_folder {
                tree.add_folders(files, owner, found, level);
            } else {
                tree.add_causes(files, owner, found, level);
            }
        }
        tree.groups.insert(
            0,
            Group {
                key: Key::All,
                label: words.text("operations_page.all_files"),
                tip: String::new(),
                glyph: Glyph::View,
                level: 0,
                open: None,
                files: 0..tree.order.len(),
            },
        );
        for index in 0..tree.groups.len() {
            let level = tree.groups[index].level;
            let is_parent = (tree.groups.get(index + 1)).is_some_and(|next| next.level > level);
            let key = &tree.groups[index].key;
            tree.groups[index].open = is_parent.then(|| !choice.folded.contains(key));
        }
        tree
    }

    fn add_causes(&mut self, files: &Files, owner: &Owner, found: Vec<u32>, level: usize) {
        let mut groups: Vec<(Cause, Vec<u32>)> = Vec::new();
        for at in found {
            let cause = files.cause(at);
            match groups.iter_mut().find(|(other, _)| *other == cause) {
                Some((_, these)) => these.push(at),
                None => groups.push((cause, vec![at])),
            }
        }
        groups.sort_by_key(|(cause, _)| (cause.rank(), &files.causes[cause][0]));
        for (cause, these) in groups {
            let [label, tip] = files.causes[&cause].clone();
            let start = self.order.len();
            self.order.extend(these);
            self.groups.push(Group {
                key: Key::Cause(owner.id, cause),
                label,
                tip,
                glyph: cause.glyph(),
                level,
                open: None,
                files: start..self.order.len(),
            });
        }
    }

    fn add_folders(&mut self, files: &Files, owner: &Owner, found: Vec<u32>, level: usize) {
        let mut folders = Folders::new();
        for at in found {
            let path = text_of(&files.entry(at).path);
            let folder = parent_of(&path);
            let inside = relative_to(folder, &owner.from);
            let is_own = !owner.from.is_empty() && folded(folder) == folded(&owner.from);
            let names: Vec<String> = if is_own { Vec::new() } else { split(inside) };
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
            // The files of the operation's own folder stand under no group.
            if !parts.is_empty() {
                spots.push(Spot {
                    parts,
                    names,
                    files: start..self.order.len(),
                });
            }
        }
        self.add_branches(&spots, owner, 0, level);
    }

    /// Adds the folders of `spots` from the part `depth` on. A folder that
    /// holds only the next one is joined with it.
    fn add_branches(&mut self, spots: &[Spot], owner: &Owner, depth: usize, level: usize) {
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
            let label = first.names[depth..end].join("\\");
            let below = first.names[..end].join("\\");
            let last = branch.last().expect("a branch holds its first folder");
            self.groups.push(Group {
                key: Key::Folder(owner.id, first.parts[..end].join(&u16::from(b'\\'))),
                tip: if owner.from.is_empty() {
                    below
                } else {
                    joined(&owner.from, &below)
                },
                label,
                glyph: Glyph::Folder,
                level,
                open: None,
                files: first.files.start..last.files.end,
            });
            let own = usize::from(first.parts.len() == end);
            self.add_branches(&branch[own..], owner, end, level + 1);
        }
    }
}

/// `path` relative to the folder `from`, or `path` whole when it is not
/// inside it.
fn relative_to<'a>(path: &'a str, from: &str) -> &'a str {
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

/// The two lists of the Failed tab that is in front.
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
    has_reason: bool,
    has_owners: bool,
}

/// The line under the files.
#[derive(Debug, PartialEq)]
pub(crate) struct Footer {
    /// "All 204 files shown · 277 MB", or how many are selected, and what the
    /// last retries came to.
    pub(crate) summary: String,
    /// The operation of the files, or how many each kind has.
    pub(crate) operations: String,
    /// Each operation with how many files it has.
    pub(crate) tip: String,
    /// What Retry, Replace and Keep both can do with the files.
    pub(crate) tries: Tries,
}

impl Lists {
    /// `None` when `prior` still shows the same. A step of a running copy
    /// changes no list, so it builds nothing. `busy` is that of each
    /// operation that [`ended`] gives of `listed`.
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
        // With one operation its groups stand without it.
        if let [only] = files.owners.as_slice() {
            for key in &mut choice.groups {
                if *key == Key::Operation(only.id) {
                    *key = Key::All;
                }
            }
        }
        let same_tree = same.filter(|prior| {
            let prior = &prior.choice;
            (prior.by_folder, &prior.find, &prior.folded)
                == (choice.by_folder, &choice.find, &choice.folded)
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
        choice.groups.retain(|key| ranges.contains_key(key));
        let mut shows = vec![false; files.files.len()];
        for key in &choice.groups {
            for &at in &tree.order[ranges[key].clone()] {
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
        let first = rows.first().copied();
        let differs = |differs: &dyn Fn(u32, u32) -> bool| {
            first.is_some_and(|first| rows.iter().any(|&at| differs(first, at)))
        };
        let has_causes = differs(&|a, b| files.cause(a) != files.cause(b));
        let has_owners = differs(&|a, b| files.owner(a).id != files.owner(b).id);
        // Its column stays while the same groups are selected, or it would
        // come and go with a short retry.
        let had_reason = prior.is_some_and(|prior| {
            prior.has_reason
                && prior.choice.by_folder == choice.by_folder
                && prior.choice.groups == choice.groups
        });
        let mut lists = Lists {
            choice: choice.clone(),
            groups,
            rows,
            busy,
            has_reason: choice.by_folder || has_causes || had_reason,
            has_owners,
            files,
            tree,
        };
        let is_retried = lists.rows.iter().any(|&at| lists.busy(at).is_some());
        lists.has_reason |= is_retried;
        Some(lists)
    }

    /// Whether the rows show the same files as those of `other`. What a row
    /// says can differ, because a retry took its file or ended.
    pub(crate) fn same_rows(&self, other: &Lists) -> bool {
        Arc::ptr_eq(&self.files, &other.files) && self.choice == other.choice
    }

    /// What the row of the file `at` says while a retry has it.
    fn busy(&self, at: u32) -> Option<&'static str> {
        let At { owner, entry } = self.files.files[at as usize];
        self.busy[owner as usize].says(entry as usize)
    }

    pub(crate) fn count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn has_groups(&self) -> bool {
        !self.tree.order.is_empty()
    }

    pub(super) fn is_filtered(&self) -> bool {
        !self.choice.find.is_empty() && !self.files.files.is_empty()
    }

    pub(crate) fn is_selected(&self, group: &Group) -> bool {
        self.choice.groups.contains(&group.key)
    }

    pub(crate) fn sort(&self) -> Option<HeaderSort> {
        self.choice.sort
    }

    /// The columns that say something. The group names the reason of files
    /// that have one, but a folder does not, and neither says which files are
    /// tried again now. In a `narrow` window, below 900 pixels, the operation
    /// leaves its room to the names.
    pub(crate) fn columns(&self, narrow: bool) -> Vec<Column> {
        (Column::ALL.into_iter())
            .filter(|column| match column {
                Column::Reason => self.has_reason,
                Column::Operation => self.has_owners && !narrow,
                Column::Name | Column::Size | Column::Folder => true,
            })
            .collect()
    }

    pub(crate) fn cell(&self, words: &Words, row: usize, column: Column) -> String {
        let Some(&at) = self.rows.get(row) else {
            return String::new();
        };
        let files = &self.files;
        match column {
            Column::Name => files.name(at),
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

    /// The operations of `rows`, for [`super::page::Change::Tab`].
    pub(crate) fn operations(&self, rows: &[usize]) -> Vec<OperationId> {
        let these: HashSet<OperationId> = (self.places(Some(rows)))
            .map(|at| self.files.owner(at).id)
            .collect();
        these.into_iter().collect()
    }

    /// Gives `take` each file of `rows`, or each that is shown, that no
    /// unfinished retry has.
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

    /// The [`Lists::places`] that no unfinished retry has.
    fn free<'a>(&'a self, rows: Option<&'a [usize]>) -> impl Iterator<Item = u32> + 'a {
        self.places(rows).filter(move |&at| self.busy(at).is_none())
    }

    /// The files of `rows`, or all that are shown.
    fn places<'a>(&'a self, rows: Option<&'a [usize]>) -> impl Iterator<Item = u32> + 'a {
        let all = rows.is_none().then_some(&self.rows);
        let some = rows.into_iter().flatten();
        (all.into_iter().flatten().copied())
            .chain(some.filter_map(move |&row| self.rows.get(row).copied()))
    }

    /// The footer for the selected `rows`; `None` when none is selected and
    /// the commands act on every file that is shown.
    pub(crate) fn footer(
        &self,
        words: &Words,
        rows: Option<&[usize]>,
        local: &LocalDrives,
    ) -> Footer {
        let (mut size, mut unknown) = (0u64, 0u64);
        let mut owners: Vec<u64> = vec![0; self.files.owners.len()];
        let mut tries = Tries::default();
        for at in self.places(rows) {
            let entry = self.files.entry(at);
            tries.add(
                &self.files.owner(at).request,
                entry,
                self.busy(at).is_some(),
                local,
            );
            match entry.size {
                Some(known) => size = size.saturating_add(known),
                None => unknown += 1,
            }
            owners[self.files.files[at as usize].owner as usize] += 1;
        }
        let count: u64 = owners.iter().sum();
        let key = match rows {
            None => "operations_page.all_shown",
            Some(_) => "operations_page.files_selected",
        };
        let sizes = (unknown < count).then(|| bytes(words.strings, words.numbers, size));
        let unknown = (unknown > 0 && unknown < count)
            .then(|| words.count("operations_page.sizes_unknown", unknown, &[]));
        let summary = joined_parts(
            words.strings,
            (count > 0)
                .then(|| words.count(key, count, &[]))
                .into_iter()
                .chain(sizes)
                .chain(unknown),
        );
        let these: Vec<(&Owner, u64)> = (self.files.owners.iter().zip(owners))
            .filter(|(_, count)| *count > 0)
            .collect();
        let labelled = |text: &str, count: u64| {
            let count = words.numbers.integer(count);
            (words.strings).format("file_operations.state_label", &[text, &count])
        };
        Footer {
            summary,
            operations: match these.as_slice() {
                [(only, _)] => route(words, only),
                several => joined_parts(
                    words.strings,
                    several
                        .iter()
                        .map(|(one, count)| labelled(&one.name, *count)),
                ),
            },
            tip: (these.iter())
                .map(|(one, count)| labelled(&route(words, one), *count))
                .collect::<Vec<_>>()
                .join("\n"),
            tries,
        }
    }

    /// Clear's question for the selected `rows`, or for all that are shown,
    /// without the files that Clear leaves to an unfinished retry.
    pub(crate) fn question(&self, words: &Words, rows: Option<&[usize]>) -> Option<Question> {
        let count = self.free(rows).count() as u64;
        (count > 0).then(|| clear_question(words, count, 0))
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
    }
}
