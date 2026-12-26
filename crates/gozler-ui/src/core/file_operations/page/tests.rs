use super::*;
use crate::core::text::tests::{English, english};
use gozler_fileops::{NoFit, NoRoom, Policy};

fn windows(code: u32) -> String {
    format!("Windows says {code}")
}

fn words(strings: &Strings) -> Words<'_> {
    Words {
        strings,
        numbers: &English,
        windows: &windows,
    }
}

fn id(n: u64) -> OperationId {
    OperationId::for_tests(n)
}

/// A copy of `source` to D:\Backup.
fn copy(n: u64, source: &str, state: State) -> Operation {
    let source = PathBuf::from(source);
    let folder = source.parent().expect("a source is in a folder");
    Operation {
        id: id(n),
        folder: SourcesFolder::Shared(text_of(folder)),
        request: Arc::new(Request::Copy {
            policy: Policy::default(),
            sources: vec![source],
            destination: Destination::Folder(PathBuf::from(r"D:\Backup")),
            left_out: Vec::new(),
        }),
        state,
        restored: false,
        editable: false,
        devices: Vec::new(),
        retries: Vec::new(),
    }
}

fn running(done: u64, total: Option<u64>) -> Running {
    Running {
        phase: gozler_fileops::RunningPhase::Executing,
        items: 1,
        bytes: done,
        passed: 0,
        failed: 0,
        total: total.map(|bytes| Total { items: 2, bytes }),
        renames: false,
        paused: false,
        yielded: false,
        waiting_for: None,
        current: None,
    }
}

fn waiting(on: &[u64]) -> State {
    State::Waiting {
        on: on.iter().map(|&n| id(n)).collect(),
        reason: Wait::Disk,
        total: None,
        short: None,
        silent: None,
    }
}

fn ended(end: End, listed: &[(&str, Reason)]) -> State {
    let listed = (listed.iter())
        .map(|&(path, reason)| Listed::new(PathBuf::from(path), reason))
        .collect();
    State::Ended(Arc::new(Outcome::new(
        end,
        9,
        0,
        listed,
        Shortfalls::default(),
    )))
}

/// The page after one more snapshot of the queue.
fn follow(page: &mut Page, batch: &mut Batch, operations: &[Operation]) -> Sheet {
    batch.record(operations);
    let now = Now {
        snapshot: operations,
        listed: operations.to_vec(),
        meters: &HashMap::new(),
        batch,
    };
    page.sheet(&words(&english()), now)
}

fn opened(operations: &[Operation]) -> (Page, Batch, Sheet) {
    let (mut page, mut batch) = (Page::default(), Batch::default());
    page.change(Change::Open, operations);
    let sheet = follow(&mut page, &mut batch, operations);
    (page, batch, sheet)
}

fn labels(lists: &failed::Lists) -> Vec<(String, usize)> {
    (lists.groups.iter())
        .map(|group| (group.label.clone(), group.count()))
        .collect()
}

/// A code that no group names keeps Windows' own words, so no file is missing
/// from Failed by reason or stands under a cause that it does not have.
#[test]
fn an_unknown_error_code_gets_its_own_group() {
    let listed = [
        (r"C:\f\a", Reason::Failed(32)),
        (r"C:\f\b", Reason::Failed(1117)),
        (r"C:\f\c", Reason::Skipped(Skipped::Newer)),
    ];
    let (_, _, sheet) = opened(&[copy(1, r"C:\f", ended(End::Complete, &listed))]);
    assert_eq!(sheet.tab, Tab::Reasons);
    assert_eq!(sheet.tabs[1], "Failed by reason (2)");
    let expected = [
        ("All files", 3),
        ("In use", 1),
        ("Windows says 1117", 1),
        ("Kept", 1),
    ];
    assert_eq!(
        labels(&sheet.lists.expect("a Failed tab has lists")),
        expected.map(|(label, count)| (label.to_owned(), count))
    );
}

/// A copy that waits and no longer fits says so before its turn comes, or
/// the person finds its files on the Failed tab hours later.
#[test]
fn a_waiting_copy_that_no_longer_fits_says_so_and_lacks_its_cost() {
    let short = State::Waiting {
        on: vec![id(1)],
        reason: Wait::Disk,
        total: None,
        short: Some(PathBuf::from("F:")),
        silent: None,
    };
    let operations = [
        copy(1, r"C:\Music", State::Running(running(1, None))),
        copy(2, r"C:\Films", short),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(2)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.rows[1].cells[3], "Doesn't fit on F:");
    assert_eq!(sheet.unpriced().map(|one| one.id), Some(id(2)));
}

/// "Waiting" for a copy that only the person can let go makes them wait for
/// nothing, and without Resume there is no way on.
#[test]
fn a_copy_paused_before_its_turn_says_so_and_can_go_on() {
    let paused = State::Waiting {
        on: Vec::new(),
        reason: Wait::Paused,
        total: None,
        short: None,
        silent: None,
    };
    let (_, _, sheet) = opened(&[copy(1, r"C:\Music", paused)]);
    assert_eq!(sheet.rows[0].cells[3], "Paused");
    let steps = sheet.steps(Command::Hold, &[id(1)]);
    assert!(matches!(steps[..], [Step::Pause(one, false)] if one == id(1)));
}

/// A row that names one of two holders sends the person to the wrong copy,
/// and "Waits for Music" in the row of Music says that it waits for itself.
#[test]
fn a_waiting_operation_names_every_operation_that_holds_its_drives() {
    let (_, _, sheet) = opened(&[
        copy(1, r"C:\Videos", State::Running(running(1, None))),
        copy(2, r"E:\Music", State::Running(running(1, None))),
        copy(3, r"C:\Music", waiting(&[1, 2])),
    ]);
    assert_eq!(sheet.rows[2].cells[3], "Waits for Videos and Copy Music");
}

/// Any other time would be invented, or a division by zero.
#[test]
fn time_left_needs_a_total_and_a_speed() {
    let speed = |bytes| Speed { items: 1.0, bytes };
    let left = |total, bytes| remaining(&running(100, total), speed(bytes));
    assert_eq!(left(Some(700), 10.0), Some(Duration::from_secs(60)));
    assert_eq!(left(None, 10.0), None);
    assert_eq!(left(Some(700), 0.0), None);
}

/// Cancel after the selected copy ended would otherwise stop one that the
/// person did not pick.
#[test]
fn the_selection_never_moves_to_another_operation() {
    let works = || State::Running(running(1, Some(9)));
    let before = [copy(1, r"C:\a", works()), copy(2, r"E:\b", works())];
    let (mut page, mut batch, _) = opened(&before);
    page.change(Change::Select(vec![id(1)]), &before);
    follow(&mut page, &mut batch, &before);
    let failed = ended(End::Complete, &[(r"C:\a", Reason::Failed(5))]);
    let after = [copy(1, r"C:\a", failed), copy(2, r"E:\b", works())];
    let sheet = follow(&mut page, &mut batch, &after);
    assert!(sheet.selected().is_empty());
    assert!(sheet.targets(Command::End, sheet.selected()).is_empty());
    assert_eq!(sheet.targets(Command::Hold, sheet.selected()), [id(2)]);
}

/// A stray Delete must not leave a copy half done.
#[test]
fn delete_cancels_what_waits_clears_what_ended_and_stops_nothing() {
    let operations = [
        copy(1, r"C:\a", State::Running(running(1, Some(9)))),
        copy(2, r"C:\b", waiting(&[1])),
        copy(
            3,
            r"C:\c",
            ended(End::Complete, &[(r"C:\c", Reason::Failed(5))]),
        ),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(1), id(2), id(3)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let targets = sheet.targets(Command::Delete, sheet.selected());
    assert_eq!(
        sheet.steps(Command::Delete, &targets),
        [Step::Withdraw(id(2)), Step::Clear(id(3))]
    );
    let strings = english();
    let question = sheet
        .question(&words(&strings), Command::Delete, &targets)
        .expect("Clear always asks");
    assert_eq!(question.instruction, "Clear 1 file from the list?");
}

/// The queue puts each one before those put first earlier, so the other way
/// round the second of two selected copies would run first.
#[test]
fn run_first_keeps_the_order_of_the_selected_operations() {
    let operations = [
        copy(1, r"C:\a", State::Running(running(1, Some(9)))),
        copy(2, r"C:\b", waiting(&[1])),
        copy(3, r"C:\c", waiting(&[1])),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(2), id(3)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(
        sheet.steps(
            Command::First,
            &sheet.targets(Command::First, sheet.selected())
        ),
        [Step::Move(id(3), id(1)), Step::Move(id(2), id(1))]
    );
}

/// Edit of a copy that has started would change a folder that already holds
/// some of its files, and of two selected copies it would change only one.
#[test]
fn edit_takes_one_copy_that_has_not_started() {
    let editable = |operation| Operation {
        editable: true,
        ..operation
    };
    let (_, _, sheet) = opened(&[
        copy(1, r"C:\a", State::Running(running(1, Some(9)))),
        editable(copy(2, r"C:\b", waiting(&[1]))),
        editable(copy(3, r"C:\c", waiting(&[1]))),
    ]);
    let targets = |these: &[u64]| {
        let selected = these.iter().map(|&n| id(n)).collect();
        sheet.targets(Command::Edit, &selected)
    };
    assert_eq!(targets(&[2]), [id(2)]);
    assert!(targets(&[1]).is_empty());
    assert!(targets(&[2, 3]).is_empty());
}

/// A full bar after a Cancel says that everything was copied.
#[test]
fn a_cancelled_copy_keeps_its_bar_where_it_was() {
    let before = [copy(1, r"C:\a", State::Running(running(38, Some(100))))];
    let (mut page, mut batch, _) = opened(&before);
    batch.record(&before);
    let after = [copy(1, r"C:\a", ended(End::Cancelled, &[]))];
    batch.record(&after);
    let now = Now {
        snapshot: &after,
        listed: Vec::new(),
        meters: &HashMap::new(),
        batch: &batch,
    };
    let sheet = page.sheet(&words(&english()), now);
    assert_eq!(sheet.counts, "Cancelled");
    let progress = sheet.progress.expect("the page stayed open");
    assert_eq!(progress.activity, "Cancelled · Copy a");
    assert_eq!(progress.operation.share, "38%");
}

/// A full bar beside a full disk says that everything was copied.
#[test]
fn a_copy_that_filled_the_disk_keeps_its_bar_where_it_was() {
    let before = [copy(1, r"C:\a", State::Running(running(38, Some(100))))];
    let (mut page, mut batch, _) = opened(&before);
    let full = End::DiskFull(NoRoom {
        path: PathBuf::from(r"D:\Backup\a"),
        size: 62,
        free: Some(0),
    });
    let after = [copy(1, r"C:\a", ended(full, &[(r"C:\a", Reason::NoSpace)]))];
    let sheet = follow(&mut page, &mut batch, &after);
    let progress = sheet.progress.expect("the page stayed open");
    assert_eq!(progress.operation.share, "38%");
}

/// The bytes of the whole copy beside "1 item" say that the retry copied them.
#[test]
fn a_retry_that_ended_shows_only_its_own_bytes() {
    let end = |bytes, listed| {
        State::Ended(Arc::new(Outcome::new(
            End::Complete,
            1,
            bytes,
            listed,
            Shortfalls::default(),
        )))
    };
    let failed = || Listed::new(PathBuf::from(r"C:\Music\a"), Reason::Failed(32));
    let with = |state: State| {
        let retry = Retrying {
            id: id(2),
            how: Retry::Again,
            files: [failed()].into(),
            retried: matches!(state, State::Ended(_)).then_some(gozler_fileops::Retried {
                done: 1,
                failed: 0,
                untried: 0,
            }),
            as_administrator: false,
            state,
        };
        Operation {
            retries: vec![retry],
            ..copy(1, r"C:\Music", end(9 << 30, vec![failed()]))
        }
    };
    let (mut page, mut batch, _) = opened(&[with(State::Running(running(1, Some(2048))))]);
    let sheet = follow(&mut page, &mut batch, &[with(end(2048, Vec::new()))]);
    let progress = sheet.progress.expect("the page stayed open");
    assert_eq!(progress.operation.name, "1 item");
    assert_eq!(progress.operation.amount, "2 KB");
}

/// Run first and Move down that the queue refuses do nothing at the press.
#[test]
fn nothing_goes_before_an_operation_whose_drive_went_away() {
    let mut away = running(1, Some(9));
    away.waiting_for = Some(PathBuf::from(r"\\nas\media"));
    let operations = [
        copy(1, r"C:\a", waiting(&[])),
        copy(2, r"\\nas\media\b", State::Running(away)),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(1)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let first = (sheet.buttons.iter()).find(|one| one.command == Command::First);
    assert!(!first.expect("the page has Run first").enabled);
    assert_eq!(move_step(&sheet.rows, id(1), false), None);
}

/// "Kept" says that the destination has the file, and this one is not there.
#[test]
fn an_item_left_out_of_a_copy_does_not_count_as_kept() {
    let listed = [
        (r"C:\f\a", Reason::Skipped(Skipped::Newer)),
        (r"C:\f\b", Reason::LeftOut(NoFit::FileTooLarge)),
    ];
    let (_, _, sheet) = opened(&[copy(1, r"C:\f", ended(End::Complete, &listed))]);
    assert_eq!(sheet.counts, "Finished · 1 kept · 1 not copied");
}

/// A sum that hides an unknown size tells the person that less is left.
#[test]
fn what_is_left_says_how_many_sizes_are_unknown() {
    let mut blocked = running(0, Some(2048));
    blocked.waiting_for = Some(PathBuf::from(r"\\nas\media"));
    let mut unknown = running(0, None);
    unknown.waiting_for = Some(PathBuf::from(r"\\nas\media"));
    let operations = [
        copy(1, r"\\nas\media\a", State::Running(blocked)),
        copy(2, r"\\nas\media\b", State::Running(unknown)),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(1), id(2)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let left = sheet.facts[1][3].as_ref().expect("a size is known");
    assert_eq!(left.value, Value::Text("2 KB, 1 size unknown".to_owned()));
    let silent = sheet.progress.and_then(|progress| progress.silent);
    let amount = silent.expect("a drive does not answer").amount;
    assert_eq!(amount, "2 KB blocked, 1 size unknown");
}

/// Without Continue only a Cancel would take a comparison that waits for the
/// person off the queue.
#[test]
fn a_comparison_that_waits_for_the_person_can_go_on() {
    let mirror = Operation {
        request: Arc::new(Request::Synchronize {
            source: PathBuf::from(r"C:\a"),
            destination: PathBuf::from(r"D:\a"),
            mirror: true,
        }),
        ..copy(1, r"C:\a", State::Compared(std::sync::Weak::new()))
    };
    let operations = [mirror];
    let (mut page, mut batch, _) = opened(&operations);
    page.change(Change::Select(vec![id(1)]), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let targets = sheet.targets(Command::Hold, sheet.selected());
    assert_eq!(
        sheet.steps(Command::Hold, &targets),
        [Step::Continue(id(1))]
    );
}

/// Another copy's bar and bytes beside "Cancelled" say that the cancelled one
/// did work that it never did.
#[test]
fn a_copy_cancelled_before_it_ran_shows_no_figures_of_another() {
    let done = || copy(1, r"C:\a", ended(End::Complete, &[]));
    let before = [
        copy(1, r"C:\a", State::Running(running(38, Some(100)))),
        copy(2, r"E:\b", State::Preparing),
    ];
    let (mut page, mut batch, sheet) = opened(&before);
    let progress = sheet.progress.expect("a copy works");
    assert_eq!(progress.operation.share, "38%");
    let between = [done(), copy(2, r"E:\b", State::Preparing)];
    follow(&mut page, &mut batch, &between);
    let after = [done(), copy(2, r"E:\b", ended(End::Cancelled, &[]))];
    let sheet = follow(&mut page, &mut batch, &after);
    let progress = sheet.progress.expect("the page stayed open");
    assert_eq!(progress.activity, "Cancelled · Copy b");
    assert_eq!(progress.operation.share, "0%");
}

/// Clear takes every file that shows when none is selected, so a file selected
/// just before the list changed must stay selected.
#[test]
fn a_file_selected_in_a_replaced_list_stays_selected() {
    let (first, second) = (
        (r"C:\f\a", Reason::Failed(5)),
        (r"C:\f\b", Reason::Failed(5)),
    );
    let before = [copy(1, r"C:\f", ended(End::Complete, &[first, second]))];
    let (mut page, mut batch, sheet) = opened(&before);
    let old = sheet.lists.expect("a Failed tab has lists");
    let row = (0..old.count())
        .find(|&row| {
            old.file(row)
                .is_some_and(|(_, file)| file.path.as_os_str() == second.0)
        })
        .expect("the list shows b");
    let after = [copy(1, r"C:\f", ended(End::Complete, &[second]))];
    follow(&mut page, &mut batch, &after);
    let files = Change::Files {
        lists: old,
        rows: Some(vec![row]),
    };
    page.change(files, &after);
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(sheet.marked.as_deref(), Some([0].as_slice()));
}

/// A step of a running copy that built the lists of 100,000 files again would
/// keep a processor busy as long as it runs. A group whose files are gone
/// must not hand the next Clear all the other files.
#[test]
fn the_lists_change_only_with_the_files() {
    let (denied, kept) = (
        (r"C:\f\a", Reason::Failed(5)),
        (r"C:\f\b", Reason::Skipped(Skipped::Exists)),
    );
    let mut operations = vec![
        copy(1, r"C:\f", ended(End::Complete, &[denied, kept])),
        copy(2, r"E:\b", State::Running(running(1, Some(9)))),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    let tab = Change::Tab {
        tab: Tab::Reasons,
        files: Vec::new(),
    };
    page.change(tab, &operations);
    let group = Key::Cause(id(1), Cause::Denied);
    page.change(Change::Groups(vec![group]), &operations);
    let lists = |sheet: Sheet| sheet.lists.expect("a Failed tab has lists");
    let first = lists(follow(&mut page, &mut batch, &operations));
    assert_eq!(first.count(), 1);
    operations[1] = copy(2, r"E:\b", State::Running(running(5, Some(9))));
    let second = lists(follow(&mut page, &mut batch, &operations));
    assert!(Arc::ptr_eq(&first, &second));
    operations[0] = copy(1, r"C:\f", ended(End::Complete, &[kept]));
    let third = lists(follow(&mut page, &mut batch, &operations));
    assert_eq!(third.count(), 0);
}

/// A folder's group must hold the files of the folders in it, because Clear
/// acts on what the group shows.
#[test]
fn a_folder_group_holds_every_file_below_it() {
    let denied = Reason::Failed(5);
    let listed = [
        (r"C:\f\Work\2026\May\a", denied),
        (r"C:\f\Work\2026\b", denied),
        (r"C:\f\Work\2026\June\c", denied),
        (r"C:\f\Work 2\d", denied),
        (r"C:\f\e", denied),
    ];
    let mut operation = copy(1, r"C:\f", ended(End::Complete, &listed));
    operation.folder = SourcesFolder::Shared(r"C:\f".to_owned());
    let operations = [operation];
    let (mut page, mut batch, _) = opened(&operations);
    let tab = Change::Tab {
        tab: Tab::Folders,
        files: Vec::new(),
    };
    page.change(tab, &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let expected = [
        ("All files", 5),
        (r"Work\2026", 3),
        ("June", 1),
        ("May", 1),
        ("Work 2", 1),
    ];
    assert_eq!(
        labels(&sheet.lists.expect("a Failed tab has lists")),
        expected.map(|(label, count)| (label.to_owned(), count))
    );
}

/// Cancel that cleared the list, or that found nothing to stop, would lose the
/// files or let the retry run on, and the result must outlast the retry. After
/// a refused question the files that were not tried must not vanish behind what
/// the rest of the press did.
#[test]
fn a_retry_works_in_the_row_of_its_operation() {
    let mut failed = copy(
        1,
        r"C:\Music",
        ended(
            End::Complete,
            &[
                (r"C:\Music\a", Reason::Failed(1117)),
                (r"C:\Music\b", Reason::Failed(1117)),
            ],
        ),
    );
    let retry = |state: State| gozler_fileops::Retrying {
        id: id(2),
        how: Retry::Again,
        files: [Listed::new(
            PathBuf::from(r"C:\Music\A"),
            Reason::Failed(1117),
        )]
        .into(),
        retried: matches!(state, State::Ended(_)).then_some(gozler_fileops::Retried {
            done: 0,
            failed: 0,
            untried: 1,
        }),
        as_administrator: false,
        state,
    };
    failed.retries = vec![retry(State::Running(running(38, Some(100))))];
    let operations = [failed.clone()];
    let (mut page, mut batch, sheet) = opened(&operations);
    assert_eq!(sheet.tab, Tab::Queue);
    assert_eq!(sheet.rows[0].cells[3], "Retrying 38%");
    let steps = |sheet: &Sheet, command| sheet.steps(command, &[id(1)]);
    assert_eq!(steps(&sheet, Command::End), [Step::Cancel(id(1))]);
    // The retry keeps its own file on the list.
    let (work, start) = (retries::split(&operations), Instant::now());
    page.clock(&work, start);
    page.clock(&work, start + SLOW);
    let sheet = follow(&mut page, &mut batch, &operations);
    let question = sheet.question(&words(&english()), Command::Clear, &[id(1)]);
    assert_eq!(question.unwrap().instruction, "Clear 1 file from the list?");

    failed.retries = vec![retry(ended(End::Cancelled, &[]))];
    let sheet = follow(&mut page, &mut batch, &[failed.clone()]);
    let left = "0 done, 1 not tried · 2 failed";
    assert_eq!(sheet.rows[0].cells[3], left);
    // The same press ran the files that need no administrator rights.
    let mut other = retry(ended(End::Complete, &[]));
    other.id = id(3);
    other.retried = Some(gozler_fileops::Retried {
        done: 1,
        failed: 0,
        untried: 0,
    });
    failed.retries.push(other);
    let sheet = follow(&mut page, &mut batch, &[failed.clone()]);
    let left = "1 done, 1 not tried · 2 failed";
    assert_eq!(sheet.rows[0].cells[3], left);
    failed.retries.clear();
    let sheet = follow(&mut page, &mut batch, &[failed]);
    assert_eq!(sheet.rows[0].cells[3], left);
}

/// A count, a question or Unlock that names a file which a retry has already
/// promises what the queue leaves out, and rows that are filled anew lose the
/// person's place in a long list.
#[test]
fn files_under_retry_say_so_in_place_and_no_button_takes_them() {
    let locked = Reason::Failed(32);
    let listed = [(r"C:\f\tree\a", locked), (r"C:\f\b", locked)];
    let mut operation = copy(1, r"C:\f", ended(End::Complete, &listed));
    // With a typed destination the rows need no place of their own.
    operation.request = Arc::new(Request::Copy {
        policy: Policy::default(),
        sources: vec![PathBuf::from(r"C:\f")],
        destination: Destination::Typed(PathBuf::from(r"D:\Backup")),
        left_out: Vec::new(),
    });
    let (mut page, mut batch, sheet) = opened(std::slice::from_ref(&operation));
    let before = sheet.lists.expect("a Failed tab has lists");
    assert!(!before.columns(false).contains(&failed::Column::Reason));
    let row_of = |lists: &failed::Lists, path: &str| {
        (0..lists.count())
            .find(|&row| (lists.file(row)).is_some_and(|(_, file)| file.path.as_os_str() == path))
            .expect("the list shows the file")
    };
    let free = row_of(&before, r"C:\f\b");
    let files = Change::Files {
        lists: Arc::clone(&before),
        rows: Some(vec![free]),
    };
    page.change(files, std::slice::from_ref(&operation));

    let folder = Listed::new(PathBuf::from(r"C:\F\Tree"), locked);
    operation.retries = vec![gozler_fileops::Retrying {
        id: id(2),
        how: Retry::Again,
        files: [folder].into(),
        state: State::Preparing,
        retried: None,
        as_administrator: false,
    }];
    let operations = [operation];
    let work = retries::split(&operations);
    let local = LocalDrives::default();
    let start = Instant::now();
    page.clock(&work, start);
    // A short retry must not turn the buttons off for a moment.
    let sheet = follow(&mut page, &mut batch, &operations);
    let lists = sheet.lists.expect("a Failed tab has lists");
    assert_eq!(
        lists.footer(&words(&english()), None, &local).tries.free(),
        2
    );

    page.clock(&work, start + SLOW);
    let sheet = follow(&mut page, &mut batch, &operations);
    let lists = sheet.lists.expect("a Failed tab has lists");
    assert!(lists.same_rows(&before));
    assert_eq!(sheet.marked.as_deref(), Some([free].as_slice()));
    assert!(lists.columns(false).contains(&failed::Column::Reason));
    let strings = english();
    let words = words(&strings);
    let says = |row| lists.cell(&words, row, failed::Column::Reason);
    assert_eq!(says(row_of(&lists, r"C:\f\tree\a")), "Retrying");
    assert_eq!(says(free), "In use");

    let all = lists.footer(&words, None, &local).tries;
    assert_eq!((all.can(Retry::Again), all.free()), (1, 1));
    let clear = lists.question(&words, None).expect("one file is free");
    assert_eq!(clear.instruction, "Clear 1 file from the list?");
    let chosen = Chosen::Files(lists, None);
    let retrial = retries::Retrial::of(&chosen, Retry::Again, &local);
    assert_eq!((retrial.count(), retrial.held().len()), (1, 1));
}
