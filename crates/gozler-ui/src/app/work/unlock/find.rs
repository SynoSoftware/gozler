use super::{Answer, Asker, Search};
use crate::core::text::name_of;
use crate::core::unlock::{
    Asked, Cause, Found, Item, Kind, Lock, Process, Program, Unchecked, Use,
};
use crate::win::folder::verbatim_wide;
use crate::win::programs;
use crate::win::work::OffThread;
use gozler_client::{CancelToken, Client, ClientError};
use gozler_core::proto::{Holders, PIPE_NAME, ProtoError};
use gozler_winfs::{
    Access, Also, Entry, Reparse, RunningService, Wanted, WinError, fold_path, open_entry,
};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BACKSLASH: u16 = b'\\' as u16;

/// Windows' own process, which holds mounted disks and what another PC has
/// open.
const SYSTEM: u32 = 4;

/// How long the report of a stopped delete or move waits for the search. It
/// then shows what is found so far.
const OPERATION_WAIT: Duration = Duration::from_secs(10);

/// The most items asked about one by one, at some 40 ms each. Only a program
/// that nothing else can look into needs this question.
const MOST_ASKED: usize = 32;

/// The most UTF-16 units of paths sent to the service, which keeps the
/// request below the 64 KiB that [`Client::holders`] allows.
const MOST_SENT: usize = 10_000;

/// `FILE_TRAVERSE | SYNCHRONIZE`, the rights of a process's handle to the
/// folder it works in.
const CURRENT_FOLDER: u32 = 0x0010_0020;

/// `FILE_WRITE_DATA | FILE_APPEND_DATA`.
const WRITES: u32 = 0x6;

const FILE_NOT_FOUND: u32 = 2;
const PATH_NOT_FOUND: u32 = 3;

/// An item asked about, with the paths that it and what it holds start with.
struct Root {
    item: usize,
    path: Vec<u16>,
    device_path: Vec<u16>,
    is_folder: bool,
}

/// The items asked about, by their NT paths.
struct Roots {
    roots: Vec<Root>,
    by_path: gozler_winfs::Asked,
}

impl Roots {
    /// The items that open, and what the others leave unchecked.
    fn of(items: &[Item], stopped: &dyn Fn() -> bool) -> (Roots, Unchecked) {
        let mut roots: Vec<Root> = Vec::new();
        let mut unchecked = Unchecked::default();
        for (item, asked) in items.iter().enumerate() {
            if stopped() {
                unchecked.late = true;
                break;
            }
            let path: Vec<u16> = asked.path.as_os_str().encode_wide().collect();
            let seen = opened(&path).and_then(|entry| {
                let is_folder = entry.attribute_tag()?.attributes & 0x10 != 0;
                Ok((entry.device_path()?, is_folder))
            });
            let (device_path, is_folder) = match seen {
                Ok(seen) => seen,
                // Nobody uses an item that is gone.
                Err(error) if matches!(error.code, FILE_NOT_FOUND | PATH_NOT_FOUND) => continue,
                Err(error) => {
                    let (count, first) = unchecked.unopened.unwrap_or((0, error.code));
                    unchecked.unopened = Some((count + 1, first));
                    continue;
                }
            };
            roots.push(Root {
                item,
                path: without_end(path),
                device_path: without_end(device_path),
                is_folder,
            });
        }
        let by_path = gozler_winfs::Asked::new(roots.iter().map(|root| root.device_path.clone()));
        (Roots { roots, by_path }, unchecked)
    }

    /// The item at `path`, or the closest one above it.
    fn above(&self, path: &[u16]) -> Option<&Root> {
        self.by_path.above(path).map(|index| &self.roots[index])
    }

    /// The paths to ask the service about: the items, or for many the folder
    /// that holds them all, whose other files [`Uses::add`] drops.
    fn to_send(&self) -> Vec<Vec<u16>> {
        let paths = || self.roots.iter().map(|root| root.device_path.as_slice());
        if paths().map(<[u16]>::len).sum::<usize>() <= MOST_SENT {
            return paths().map(<[u16]>::to_vec).collect();
        }
        let common = paths().reduce(|common, path| {
            let same = (common.iter().zip(path))
                .take_while(|(one, other)| one == other)
                .count();
            &common[..same]
        });
        let folder = common.and_then(|common| {
            let end = common.iter().rposition(|unit| *unit == BACKSLASH)?;
            Some(common[..end].to_vec())
        });
        folder.into_iter().collect()
    }

    fn any_on_a_share(&self) -> bool {
        (self.roots.iter()).any(|root| is_on_a_share(&root.device_path))
    }
}

fn is_on_a_share(device_path: &[u16]) -> bool {
    fold_path(device_path).starts_with(&fold_path(&wide(r"\Device\Mup\")))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn opened(path: &[u16]) -> Result<Entry, WinError> {
    open_entry(&verbatim_wide(path), Access::Inspect, Reparse::Open)
}

/// `path` without the backslash that ends the path of a drive.
fn without_end(mut path: Vec<u16>) -> Vec<u16> {
    if path.last() == Some(&BACKSLASH) {
        path.pop();
    }
    path
}

/// What each process uses, by its id and then by the path.
#[derive(Default)]
struct Uses(BTreeMap<u32, BTreeMap<Vec<u16>, Lock>>);

/// One use of one path, as Windows tells it.
struct Seen {
    process: u32,
    device_path: Vec<u16>,
    is_folder: bool,
    usage: Use,
    handle: Option<usize>,
}

impl Uses {
    /// Leaves out the folders that this window has open: it watches the ones
    /// that it shows, which keeps none of them in place.
    fn add(&mut self, roots: &Roots, seen: Seen) {
        if seen.is_folder && seen.process == std::process::id() {
            return;
        }
        let Some(root) = roots.above(&seen.device_path) else {
            return;
        };
        let below = &seen.device_path[root.device_path.len()..];
        let mut path = [root.path.as_slice(), below].concat();
        if path.last() == Some(&u16::from(b':')) {
            path.push(BACKSLASH);
        }
        let lock = (self.0.entry(seen.process).or_default())
            .entry(fold_path(&seen.device_path))
            .or_insert_with(|| Lock {
                path: PathBuf::from(OsString::from_wide(&path)),
                device_path: seen.device_path,
                is_folder: seen.is_folder,
                usage: seen.usage,
                handles: Vec::new(),
                item: root.item,
            });
        lock.usage = stronger(lock.usage, seen.usage);
        lock.handles.extend(seen.handle);
    }

    fn holds(&self, root: &Root) -> bool {
        (self.0.values().flat_map(BTreeMap::values)).any(|lock| lock.item == root.item)
    }

    fn knows(&self, process: u32, path: &[u16]) -> bool {
        (self.0.get(&process)).is_some_and(|locks| locks.contains_key(&fold_path(path)))
    }
}

/// The use that decides how a program lets go of a file that it uses in both
/// ways.
fn stronger(one: Use, other: Use) -> Use {
    match (one, other) {
        (Use::Open { writes: one }, Use::Open { writes: other }) => Use::Open {
            writes: one || other,
        },
        (Use::Open { .. }, other) => other,
        (one, Use::Open { .. }) => one,
        (Use::CurrentFolder, other) => other,
        (one, _) => one,
    }
}

pub(super) fn find(search: Search, _worker: &OffThread, cancel: &CancelToken) -> Answer {
    let started = Instant::now();
    let waits = matches!(search.asker, Asker::Operation(_));
    let stopped = || cancel.is_cancelled() || waits && started.elapsed() > OPERATION_WAIT;
    let Search {
        asker,
        purpose,
        asked,
    } = search;
    let items = asked.items();
    let (roots, mut unchecked) = Roots::of(&items, &stopped);
    let roots = Arc::new(roots);
    let mut uses = Uses::default();
    if !roots.roots.is_empty() {
        let searched = add_all(&mut uses, &roots, &stopped, cancel);
        unchecked.programs = searched.programs;
        unchecked.late |= searched.late;
    }
    let programs = programs(uses);
    let again = asked.again(&items);
    let found = if matches!(asked, Asked::Stopped { .. }) {
        Found {
            programs,
            items,
            unchecked,
        }
    } else {
        by_use(programs, unchecked)
    };
    Answer {
        asker,
        purpose,
        asked,
        found,
        again,
    }
}

/// Adds every use of the `roots` and what they hold, and gives what could not
/// be checked. The service sees more programs than this process, so this
/// process looks itself only when the service cannot answer.
fn add_all(
    uses: &mut Uses,
    roots: &Arc<Roots>,
    stopped: &dyn Fn() -> bool,
    cancel: &CancelToken,
) -> Unchecked {
    let unchecked = match ask_service(roots, cancel) {
        Ok(holders) => add_holders(uses, roots, holders),
        Err(cause) => add_seen_here(uses, roots, stopped, cause),
    };
    let answered = ask_each(uses, roots, stopped);
    // The question about each item covers every program, and only a folder
    // can hold a file that it does not ask about.
    if answered && !roots.roots.iter().any(|root| root.is_folder) {
        Unchecked::default()
    } else {
        unchecked
    }
}

/// What the service says about the `roots`, or why it cannot say.
fn ask_service(roots: &Roots, cancel: &CancelToken) -> Result<Holders, Cause> {
    if roots.any_on_a_share() {
        return Err(Cause::Network);
    }
    Client::connect(PIPE_NAME, true, cancel.clone())
        .and_then(|mut client| client.holders(roots.to_send()))
        .map_err(|error| match error {
            ClientError::NotRunning(_) => Cause::ServiceStopped,
            ClientError::TooOld
            | ClientError::Refused {
                code: ProtoError::UnknownRequest,
                ..
            } => Cause::ServiceTooOld,
            _ => Cause::ServiceFailed,
        })
}

fn add_holders(uses: &mut Uses, roots: &Roots, holders: Holders) -> Unchecked {
    for file in holders.files {
        let mut add = |process, usage, handle| {
            uses.add(
                roots,
                Seen {
                    process,
                    device_path: file.path.clone(),
                    is_folder: file.is_folder,
                    usage,
                    handle,
                },
            );
        };
        for open in &file.open {
            let usage = open_use(file.is_folder, open.access);
            add(open.process, usage, usize::try_from(open.handle).ok());
        }
        for &process in &file.running {
            add(process, Use::RunsFrom, None);
        }
        for &process in &file.loaded {
            add(process, Use::Loaded, None);
        }
    }
    unchecked(holders.protected as usize, Cause::Protected, holders.late)
}

fn unchecked(programs: usize, cause: Cause, late: bool) -> Unchecked {
    Unchecked {
        unopened: None,
        programs: (programs > 0).then_some((programs as u64, cause)),
        late,
    }
}

/// How a program uses what it opened with the rights `access`.
fn open_use(is_folder: bool, access: u32) -> Use {
    if is_folder && access == CURRENT_FOLDER {
        Use::CurrentFolder
    } else {
        Use::Open {
            writes: access & WRITES != 0 && !is_folder,
        }
    }
}

/// Adds the uses that this process sees itself, after the service could not
/// say more because of `cause`.
fn add_seen_here(
    uses: &mut Uses,
    roots: &Arc<Roots>,
    stopped: &dyn Fn() -> bool,
    cause: Cause,
) -> Unchecked {
    let wanted: Wanted = {
        let roots = Arc::clone(roots);
        Arc::new(move |path: &[u16]| roots.above(path).is_some())
    };
    let mut refused = 0;
    let mut late = false;
    let also = Also {
        shares: roots.any_on_a_share(),
        own: true,
    };
    match gozler_winfs::open_handles(&wanted, also, stopped) {
        Ok(open) => {
            refused = open.refused.len();
            late |= open.late;
            for handle in open.found {
                uses.add(
                    roots,
                    Seen {
                        process: handle.process,
                        device_path: handle.path,
                        is_folder: handle.is_folder,
                        usage: open_use(handle.is_folder, handle.access),
                        handle: Some(handle.value),
                    },
                );
            }
        }
        Err(_) => late = true,
    }
    match gozler_winfs::mapped_files(&wanted, stopped) {
        Ok(files) => {
            for file in files {
                let usage = if file.is_program {
                    Use::RunsFrom
                } else {
                    Use::Loaded
                };
                uses.add(
                    roots,
                    Seen {
                        process: file.process,
                        device_path: file.path,
                        is_folder: false,
                        usage,
                        handle: None,
                    },
                );
            }
        }
        Err(_) => late = true,
    }
    unchecked(refused, cause, late || stopped())
}

/// Adds the programs that use an item itself and that nothing else could look
/// into, first for the items that no program holds yet. Whether Windows
/// answered for every item.
fn ask_each(uses: &mut Uses, roots: &Roots, stopped: &dyn Fn() -> bool) -> bool {
    let mut answered = roots.roots.len() <= MOST_ASKED;
    let (held, free): (Vec<&Root>, Vec<&Root>) =
        (roots.roots.iter()).partition(|root| uses.holds(root));
    for root in free.into_iter().chain(held).take(MOST_ASKED) {
        if stopped() {
            return false;
        }
        let Ok(users) = opened(&root.path_to_open()).and_then(|entry| entry.users()) else {
            answered = false;
            continue;
        };
        for process in users {
            // The question itself has the item open in this process.
            if process == std::process::id() || uses.knows(process, &root.device_path) {
                continue;
            }
            uses.add(
                roots,
                Seen {
                    process,
                    device_path: root.device_path.clone(),
                    is_folder: root.is_folder,
                    usage: if process == SYSTEM && root.is_disk_image() {
                        Use::Disk
                    } else {
                        Use::Open { writes: false }
                    },
                    handle: None,
                },
            );
        }
    }
    answered
}

impl Root {
    fn path_to_open(&self) -> Vec<u16> {
        let mut path = self.path.clone();
        if path.last() == Some(&u16::from(b':')) {
            path.push(BACKSLASH);
        }
        path
    }

    fn is_disk_image(&self) -> bool {
        let name = String::from_utf16_lossy(&self.path).to_lowercase();
        [".vhd", ".vhdx", ".iso"].iter().any(|e| name.ends_with(e))
    }
}

/// The programs behind `uses`, by name. One that has ended since is left out.
fn programs(uses: Uses) -> Vec<Program> {
    if uses.0.is_empty() {
        return Vec::new();
    }
    let mut services: HashMap<u32, Vec<RunningService>> = HashMap::new();
    for service in gozler_winfs::running_services().unwrap_or_default() {
        services.entry(service.process).or_default().push(service);
    }
    let windows = programs::with_windows();
    let shell = programs::shell();
    let mut programs: Vec<Program> = (uses.0.into_iter())
        .filter_map(|(process, locks)| {
            let app = if process == std::process::id() {
                Kind::Own
            } else if Some(process) == shell {
                Kind::Shell
            } else {
                Kind::App {
                    window: windows.contains(&process),
                }
            };
            let locks = locks.into_values().collect();
            program(process, locks, services.remove(&process), app)
        })
        .collect();
    programs.sort_by_cached_key(|program| program.name.to_lowercase());
    programs
}

/// The program that runs as process `id`, which is an `app` when it runs no
/// services.
fn program(
    id: u32,
    locks: Vec<Lock>,
    services: Option<Vec<RunningService>>,
    app: Kind,
) -> Option<Program> {
    if id == SYSTEM {
        return Some(Program {
            process: Process {
                id,
                image: Vec::new(),
            },
            name: "Windows".to_owned(),
            path: None,
            user: None,
            kind: Kind::System,
            needs_administrator: false,
            locks,
        });
    }
    let image = gozler_winfs::program_path(id)?;
    let facts = gozler_winfs::program_facts(id, &image);
    let kind = match &services {
        _ if facts.is_critical == Some(true) => Kind::System,
        Some(services) if services.iter().all(|service| service.accepts_stop) => Kind::Service {
            names: services.iter().map(|each| each.name.clone()).collect(),
        },
        Some(_) => Kind::System,
        None => app,
    };
    let needs_administrator = match &kind {
        Kind::Service { names } => !(names.iter()).all(|name| gozler_winfs::may_stop_service(name)),
        _ => !facts.may_change,
    };
    let name = match services {
        Some(services) => (services.into_iter())
            .map(|service| service.display_name)
            .collect::<Vec<_>>()
            .join(", "),
        None => (facts.description)
            .unwrap_or_else(|| name_of(&String::from_utf16_lossy(&image)).to_owned()),
    };
    Some(Program {
        process: Process { id, image },
        name,
        path: facts.path,
        user: facts.user,
        kind,
        needs_administrator,
        locks,
    })
}

/// What a person who asks about a selection sees as its items: each file or
/// folder in use, not the selection they already know.
fn by_use(mut programs: Vec<Program>, unchecked: Unchecked) -> Found {
    let mut items = Vec::new();
    let mut known: HashMap<Vec<u16>, usize> = HashMap::new();
    for lock in programs.iter_mut().flat_map(|program| &mut program.locks) {
        lock.item = *(known.entry(fold_path(&lock.device_path))).or_insert_with(|| {
            items.push(Item {
                path: lock.path.clone(),
                reason: None,
            });
            items.len() - 1
        });
    }
    Found {
        programs,
        items,
        unchecked,
    }
}

/// Whether `process` still runs.
pub(super) fn is_running(process: &Process) -> bool {
    process.id == SYSTEM
        || gozler_winfs::program_path(process.id).as_deref() == Some(process.image.as_slice())
}

/// For each of `watched`, whether its program still uses it. A use without a
/// known handle, or in a program that Windows does not let this process look
/// into, lasts as long as the program.
pub(super) fn still_used(watched: &[(Process, Lock)], cancel: &CancelToken) -> Vec<bool> {
    (watched.iter())
        .map(|(process, lock)| {
            let ends_with_program = !lock.usage.can_unlock() || lock.handles.is_empty();
            cancel.is_cancelled()
                || is_running(process)
                    && (ends_with_program
                        || (lock.handles.iter()).any(|&value| {
                            gozler_winfs::still_open(process.id, value, &lock.device_path)
                        }))
        })
        .collect()
}
