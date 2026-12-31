//! A limit on the file system calls that each small file costs an operation,
//! so a change that adds one for every file, such as one that sets a date,
//! fails the build. On a network drive each call is a round trip, and with a
//! million small files the calls are the time that the operation takes. Only
//! the owner raises a limit.
//!
//! The count ([`own_process_calls`]) is of the whole process, so this file holds
//! one test. It counts calls and not time, so the speed of the drive and a virus
//! scanner do not change it.
#![cfg(windows)]

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, SystemTime};

use gozler_fileops::Request;
use gozler_winfs::{Existing, own_process_calls};

use common::{copy, move_to, run};

const COPY: &str = "Copy to a new folder";
const COPY_AGAIN: &str = "The same copy again, with nothing changed";
const REPLACE: &str = "Copy that replaces changed files";
const SYNCHRONIZE: &str = "Synchronize with nothing changed";
const SYNCHRONIZE_NEW: &str = "Synchronize with new files";
const MIRROR: &str = "Mirror that deletes extra files";
/// The same three as the Copy dialog runs them, without a comparison first.
const AT_ONCE: &str = "Sync of the Copy dialog with nothing changed";
const AT_ONCE_NEW: &str = "Sync of the Copy dialog with new files";
const AT_ONCE_MIRROR: &str = "Mirror of the Copy dialog that deletes extra files";
const MOVE_FOLDER: &str = "Move of a folder on the same drive";
const MOVE_FILES: &str = "Move of selected files on the same drive";
const MOVE_AWAY: &str = "Move to another drive";
const DELETE: &str = "Delete";

/// Not operations of Gozler, but the measure for those that copy or rename.
const WINDOWS_COPY: &str = "Windows' own copy function";
const WINDOWS_RENAME: &str = "Windows' own rename function";

/// What an operation may cost for each file.
#[derive(Clone, Copy)]
enum Limit {
    Calls(u64),
    /// This many beside those of a function of Windows, which can differ between
    /// versions of Windows and are therefore measured in the same run.
    Beside(&'static str, u64),
}

const LIMITS: [(&str, Limit); 13] = [
    (COPY, Limit::Beside(WINDOWS_COPY, 0)),
    (COPY_AGAIN, Limit::Calls(0)),
    (REPLACE, Limit::Beside(WINDOWS_COPY, 5)),
    (SYNCHRONIZE, Limit::Calls(0)),
    (SYNCHRONIZE_NEW, Limit::Beside(WINDOWS_COPY, 0)),
    (MIRROR, Limit::Calls(5)),
    (AT_ONCE, Limit::Calls(0)),
    (AT_ONCE_NEW, Limit::Beside(WINDOWS_COPY, 0)),
    (AT_ONCE_MIRROR, Limit::Calls(5)),
    (MOVE_FOLDER, Limit::Calls(0)),
    (MOVE_FILES, Limit::Beside(WINDOWS_RENAME, 3)),
    (MOVE_AWAY, Limit::Beside(WINDOWS_COPY, 3)),
    (DELETE, Limit::Calls(3)),
];

/// The two sizes of the folder. What an operation costs whatever its size,
/// such as starting its threads, is in both, and so not in the difference.
/// From 16 selected files the engine reads their folder once instead of each
/// file, so both sizes are on that side.
const FEW: u64 = 16;
const MANY: u64 = 32;

/// Another program that holds a file for a moment makes the engine try again,
/// which only adds calls. So the lowest count is the true one, and a count that
/// is not at its limit is taken this many times.
const ROUNDS: usize = 3;

/// `path` as the engine gives it to Windows.
fn verbatim(path: &Path) -> Vec<u16> {
    let units = path.as_os_str().encode_wide();
    r"\\?\".encode_utf16().chain(units).collect()
}

/// A folder under the temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let name = format!("gozler-calls-per-file-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).expect("create the test folder");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `path` through this PC's own network share of its drive, which the engine
/// takes for another drive, so a move copies there and then deletes. `None`
/// where Windows does not let this person use that share.
fn over_the_network(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(drive)) = parts.next() else {
        return None;
    };
    let Prefix::Disk(letter) = drive.kind() else {
        return None;
    };
    let share = format!(r"\\localhost\{}$\", char::from(letter));
    let shared = Path::new(&share).join(parts.as_path().strip_prefix(r"\").ok()?);
    shared.is_dir().then_some(shared)
}

fn synchronize(source: &Path, destination: &Path, mirror: bool) -> Request {
    Request::Synchronize {
        source: source.to_owned(),
        destination: destination.to_owned(),
        mirror,
    }
}

/// Renames each of `files` into `folder` with the function that the engine uses.
/// `fs::rename` can use another one.
fn rename_into(files: &[PathBuf], folder: &Path) {
    for file in files {
        let to = folder.join(file.file_name().expect("a file has a name"));
        gozler_winfs::rename(&verbatim(file), &verbatim(&to), Existing::Refuse)
            .expect("rename a file");
    }
}

/// The names in `folder`; none when it is not there.
fn names(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder).map_or_else(
        |_| Vec::new(),
        |entries| (entries.map(|entry| entry.expect("read an entry").path())).collect(),
    )
}

/// Runs every operation on a folder of `files` small files in `scratch`, a new
/// folder, each on what the one before left, and counts its calls.
fn costs(scratch: &Path, files: u64) -> Vec<(&'static str, u64)> {
    let folder = |name: &str| {
        let path = scratch.join(name);
        fs::create_dir_all(&path).expect("create a folder");
        path
    };
    let source = folder("source");
    let set = folder(r"source\set");
    let write = |contents: &[u8], age: Duration| {
        for file in 0..files {
            let path = set.join(format!("file {file}.txt"));
            fs::write(&path, contents).expect("write a file");
            let file = (fs::File::options().write(true).open(&path)).expect("open a file");
            (file.set_modified(SystemTime::now() - age)).expect("date a file");
        }
    };
    let hour = Duration::from_secs(3600);
    write(&[b'a'; 300], 2 * hour);

    let saved = scratch.join("operations.json");
    let mut costs = Vec::new();
    // `there` is where the files are after `work`.
    let mut count = |name, work: &dyn Fn(), there: &Path| {
        let before = own_process_calls();
        work();
        costs.push((name, own_process_calls() - before));
        assert_eq!(names(there).len() as u64, files, "{name}: {there:?}");
    };

    let (copied, synchronized) = (folder("copied"), folder("synchronized"));
    let set_copied = copied.join("set");
    let copy_set = || run(&saved, copy(vec![set.clone()], &copied));
    count(COPY, &copy_set, &set_copied);
    count(COPY_AGAIN, &copy_set, &set_copied);
    let compared = |to: &Path, mirror| run(&saved, synchronize(&source, to, mirror));
    let at_once = |to: &Path, mirror| common::synchronize(&saved, &source, to, mirror);
    let write_extras = || {
        for file in 0..files {
            let extra = set_copied.join(format!("extra {file}.txt"));
            fs::write(extra, b"extra").expect("write a file");
        }
    };
    count(SYNCHRONIZE, &|| compared(&copied, false), &set_copied);
    write_extras();
    count(MIRROR, &|| compared(&copied, true), &set_copied);
    let set_synchronized = synchronized.join("set");
    count(
        SYNCHRONIZE_NEW,
        &|| compared(&synchronized, false),
        &set_synchronized,
    );
    count(AT_ONCE, &|| at_once(&copied, false), &set_copied);
    write_extras();
    count(AT_ONCE_MIRROR, &|| at_once(&copied, true), &set_copied);
    let new = folder("synchronized at once");
    count(AT_ONCE_NEW, &|| at_once(&new, false), &new.join("set"));

    write(&[b'b'; 400], hour);
    count(REPLACE, &copy_set, &set_copied);
    let replaced = fs::metadata(copied.join(r"set\file 0.txt")).expect("the file is there");
    assert_eq!(replaced.len(), 400, "{REPLACE}: the old file stayed");

    let moved = folder("moved");
    let set_moved = moved.join("set");
    let move_folder = || run(&saved, move_to(vec![set_synchronized.clone()], &moved));
    count(MOVE_FOLDER, &move_folder, &set_moved);
    let selected = folder("selected");
    // Windows renames the same files to the same place first: on some versions
    // the calls of its function depend on the folders, from 9 to 51 a file.
    let files_moved = names(&set_moved);
    let before = own_process_calls();
    rename_into(&files_moved, &selected);
    let windows_rename = own_process_calls() - before;
    rename_into(&names(&selected), &set_moved);
    let move_files = || run(&saved, move_to(files_moved.clone(), &selected));
    count(MOVE_FILES, &move_files, &selected);
    if let Some(away) = over_the_network(&folder("away")) {
        let move_away = || run(&saved, move_to(vec![set.clone()], &away));
        count(MOVE_AWAY, &move_away, &away.join("set"));
        assert!(!set.exists(), "{MOVE_AWAY}: the source stayed");
    }
    let before = own_process_calls();
    let sources = vec![selected.clone()];
    run(&saved, Request::Delete { sources });
    costs.push((DELETE, own_process_calls() - before));
    assert!(!selected.exists(), "{DELETE}: the files stayed");

    let (from, to) = (copied.join("set"), folder("by Windows"));
    let before = own_process_calls();
    for file in 0..files {
        let name = format!("file {file}.txt");
        fs::copy(from.join(&name), to.join(&name)).expect("copy a file");
    }
    costs.push((WINDOWS_COPY, own_process_calls() - before));
    costs.push((WINDOWS_RENAME, windows_rename));
    costs
}

/// The lowest count of each operation for each of the two sizes.
#[derive(Default)]
struct Lowest(HashMap<(&'static str, u64), u64>);

impl Lowest {
    /// What one more file costs. `None` for an operation that did not run.
    fn per_file(&self, name: &'static str) -> Option<u64> {
        let (few, many) = (self.0.get(&(name, FEW))?, self.0.get(&(name, MANY))?);
        let files = MANY - FEW;
        // To the nearest whole number, so a few calls that only one run made
        // are not taken for one for each file.
        Some((many.saturating_sub(*few) + files / 2) / files)
    }

    fn limit(&self, limit: Limit) -> u64 {
        match limit {
            Limit::Calls(calls) => calls,
            Limit::Beside(function, calls) => {
                calls + self.per_file(function).expect("each round measures it")
            }
        }
    }
}

#[test]
fn no_change_adds_a_file_system_call_for_each_small_file() {
    let scratch = Scratch::new();
    let mut lowest = Lowest::default();
    for round in 0..ROUNDS {
        for files in [FEW, MANY] {
            let folder = scratch.0.join(format!("{files} files, round {round}"));
            for (name, calls) in costs(&folder, files) {
                let low = lowest.0.entry((name, files)).or_insert(calls);
                *low = calls.min(*low);
            }
        }
        let is_at_limit = |&(name, limit): &(&'static str, Limit)| {
            (lowest.per_file(name)).is_none_or(|now| now == lowest.limit(limit))
        };
        if LIMITS.iter().all(is_at_limit) {
            break;
        }
    }

    let mut report = String::from("\nFile system operations for each small file:\n");
    let mut too_many = String::new();
    for (name, limit) in LIMITS {
        let Some(now) = lowest.per_file(name) else {
            report += &format!(
                "  {name}: not measured, because Windows does not let this person use the \
                 network share of this PC's own drive.\n"
            );
            continue;
        };
        let parts = match limit {
            Limit::Calls(_) => String::new(),
            Limit::Beside(function, own) => {
                let windows = lowest.limit(limit) - own;
                format!(", which is {windows} for {function} and {own} for Gozler")
            }
        };
        let limit = lowest.limit(limit);
        report += &format!("  {name}: {now}. The limit is {limit}{parts}.\n");
        if now < limit {
            report += &format!(
                "    Now {} fewer. Lower the limit to keep that.\n",
                limit - now
            );
        } else if now > limit {
            too_many += &format!(
                "{name}: each small file now costs {now} file system operations. The limit is \
                 {limit}{parts}. A change added {} for every file, which makes Gozler slower.\n",
                now - limit
            );
        }
    }
    // A test that passes does not show what `print!` writes.
    let _ = std::io::stderr().write_all(report.as_bytes());
    assert!(
        too_many.is_empty(),
        "\n\n{too_many}\nTake the added operations out again. Only the owner may raise a \
         limit, in {}.\n",
        file!()
    );
}
