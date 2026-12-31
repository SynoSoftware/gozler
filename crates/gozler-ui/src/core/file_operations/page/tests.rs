use super::*;
use crate::core::text::tests::{English, english};
use gozler_fileops::{NoFit, NoRoom, Policy, Shortfalls};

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
        asks: false,
        editable: false,
        can_continue: false,
        removed: false,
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
        failures: Default::default(),
        total: total.map(|bytes| Total { items: 2, bytes }),
        renames: false,
        paused: false,
        yielded: false,
        waiting_for: None,
        current: None,
        calls: 0,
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
    let mut deletes = Batch::default();
    deletes.record_deletes(operations);
    let now = Now {
        snapshot: operations,
        listed: operations.to_vec(),
        meters: &HashMap::new(),
        batch,
        deletes: &deletes,
    };
    page.sheet(&words(&english()), now)
}

/// A delete of `source`, which counts items and no bytes.
fn delete(n: u64, source: &str, state: State) -> Operation {
    Operation {
        request: Arc::new(Request::Delete {
            sources: vec![PathBuf::from(source)],
        }),
        ..copy(n, source, state)
    }
}

fn opened(operations: &[Operation]) -> (Page, Batch, Sheet) {
    let (mut page, mut batch) = (Page::default(), Batch::default());
    page.change(Change::Open(None), operations);
    let sheet = follow(&mut page, &mut batch, operations);
    (page, batch, sheet)
}

/// The page on the files that were not done.
fn failures(operations: &[Operation]) -> (Page, Batch, Sheet) {
    let (mut page, mut batch) = (Page::default(), Batch::default());
    page.change(Change::Failures, operations);
    let sheet = follow(&mut page, &mut batch, operations);
    (page, batch, sheet)
}

/// The row of the operation at work, or of the whole once nothing works.
fn line(sheet: &Sheet) -> &Line {
    let [whole, operation, _] = &sheet.progress;
    (operation.as_ref().or(whole.as_ref())).expect("the tab lists an operation")
}

fn labels(lists: &failed::Lists) -> Vec<(String, usize)> {
    (lists.groups.iter())
        .map(|group| (group.label.clone(), group.count()))
        .collect()
}

/// A code that no group names keeps Windows' own words, so no file is missing
/// from Failures or stands under a cause that it does not have. All failures
/// that counted the files a rule kept would alarm for files that are fine.
#[test]
fn an_unknown_error_code_gets_its_own_group() {
    let listed = [
        (r"C:\f\a", Reason::Failed(32)),
        (r"C:\f\b", Reason::Failed(1300)),
        (r"C:\f\c", Reason::Skipped(Skipped::Newer)),
    ];
    let (_, _, sheet) = failures(&[copy(1, r"C:\f", ended(End::Complete, &listed))]);
    assert_eq!(sheet.title, "2 failed · 1 not copied");
    let expected = [
        ("All failures", 2),
        ("In use", 1),
        ("Windows says 1300", 1),
        ("Newer at destination", 1),
    ];
    assert_eq!(
        labels(&sheet.lists.expect("the page has lists")),
        expected.map(|(label, count)| (label.to_owned(), count))
    );
}

/// A copy that waits and no longer fits says so before its turn comes, or
/// the person finds its files among the failures hours later.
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
    let speed = |bytes| Speed {
        items: 1.0,
        bytes,
        iops: 1.0,
    };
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
        .expect("the list of files goes too");
    assert_eq!(question.instruction, "Clear Copy c?");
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
    let after = [copy(1, r"C:\a", ended(End::Cancelled, &[]))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(sheet.title, "Cancelled");
    assert_eq!(sheet.rows[0].cells[3], "Cancelled 38%");
    assert_eq!(line(&sheet).share, "38%");
}

/// A bar that moves on after the Cancel says that the copy still runs, and a
/// full one that it did everything.
#[test]
fn a_copy_that_ended_without_a_total_has_no_bar() {
    let works = State::Running(running(38, None));
    let (mut page, mut batch, sheet) = opened(&[copy(1, r"C:\a", works)]);
    let whole = sheet.progress[0].as_ref().expect("a copy runs");
    assert!(matches!(whole.bar, Some(Bar::Moving)));
    let after = [copy(1, r"C:\a", ended(End::Cancelled, &[]))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert!(line(&sheet).bar.is_none());
    assert_eq!(line(&sheet).items, "9 items");
}

/// 100% beside a failed file tells the person that everything arrived, and
/// they delete the originals.
#[test]
fn a_copy_that_left_a_file_undone_does_not_show_as_all_done() {
    let before = [copy(1, r"C:\a", State::Running(running(38, Some(100))))];
    let (mut page, mut batch, _) = opened(&before);
    // The size of the file is not known.
    let left = vec![Listed::new(PathBuf::from(r"C:\a\b"), Reason::Failed(5))];
    let outcome = Outcome::new(End::Complete, 9, 100, left, Shortfalls::default());
    let after = [copy(1, r"C:\a", State::Ended(Arc::new(outcome)))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(line(&sheet).share, "99%");
    assert_eq!(line(&sheet).time, "1 not done");
}

/// What a copy did before Cancel counts as passed once Continue runs it again.
/// Without it a copy of 100 GB ends as one of 40.
#[test]
fn a_copy_that_was_continued_ends_with_its_whole_size() {
    let runs = |done| copy(1, r"C:\a", State::Running(running(done, Some(100))));
    let (mut page, mut batch, _) = opened(&[runs(60)]);
    let cancelled = copy(1, r"C:\a", ended(End::Cancelled, &[]));
    follow(&mut page, &mut batch, &[cancelled]);
    follow(&mut page, &mut batch, &[runs(90)]);
    let outcome = Outcome::new(End::Complete, 9, 40, Vec::new(), Shortfalls::default());
    let after = [copy(1, r"C:\a", State::Ended(Arc::new(outcome)))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(line(&sheet).size, "100 bytes of 100 bytes");
}

/// The size of a share is not known, and most of its files can be at the
/// destination already. When their bytes leave the count as the copy ends, the
/// row of all falls from 752 MB to 37 while the next copy runs.
#[test]
fn what_a_copy_without_a_total_did_stays_counted_as_it_ends() {
    let passes = Running {
        passed: 60,
        ..running(0, None)
    };
    let next = copy(2, r"C:\b", State::Running(running(5, None)));
    let before = [copy(1, r"C:\a", State::Running(passes)), next.clone()];
    let (mut page, mut batch, sheet) = opened(&before);
    let all = |sheet: &Sheet| sheet.progress[0].as_ref().map(|all| all.size.clone());
    assert_eq!(all(&sheet).as_deref(), Some("65 bytes"));
    let after = [copy(1, r"C:\a", ended(End::Complete, &[])), next];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(all(&sheet).as_deref(), Some("65 bytes"));
}

/// The work that Cancel cut counts as all of it. When Continue keeps that, the
/// bar is full before the copy goes on.
#[test]
fn a_copy_that_continues_is_not_full_before_it_runs() {
    let mut batch = Batch::default();
    let mut bar = |state| {
        batch.record(&[copy(1, r"C:\a", state)]);
        batch.bar()
    };
    bar(State::Running(running(17, Some(100))));
    bar(ended(End::Cancelled, &[]));
    assert_eq!(bar(State::Preparing), Bar::Moving);
}

/// The facts say how much arrived. Another share in the progress above them
/// gives the person two answers for one copy. One file without a size must
/// not turn that share into 99%.
#[test]
fn a_copy_that_left_a_file_says_the_share_that_arrived() {
    let before = [copy(1, r"C:\a", State::Running(running(38, Some(100))))];
    let (mut page, mut batch, _) = opened(&before);
    let mut left = Listed::new(PathBuf::from(r"C:\a\b"), Reason::Failed(5));
    left.size = Some(25);
    let link = Listed::new(PathBuf::from(r"C:\a\link"), Reason::LinkUnsupported);
    let listed = vec![left, link];
    let outcome = Outcome::new(End::Complete, 9, 75, listed, Shortfalls::default());
    let after = [copy(1, r"C:\a", State::Ended(Arc::new(outcome)))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(line(&sheet).share, "75%");
}

/// A file that failed in the first minute of a copy of hours must not wait for
/// its end to show. Until then the queue takes no retry of it, so a Retry that
/// is on would do nothing.
#[test]
fn a_failed_file_is_listed_while_its_copy_runs_and_no_button_takes_it() {
    let failed = Listed::new(PathBuf::from(r"C:\f\a"), Reason::Failed(32));
    let run = Running {
        failures: Arc::new(vec![Arc::new(failed)]),
        ..running(1, Some(9))
    };
    let operations = [copy(1, r"C:\f", State::Running(run))];
    let (mut page, mut batch, sheet) = opened(&operations);
    assert_eq!(sheet.flip.expect("a file failed").text, "1 failed");
    page.change(Change::Failures, &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.lists.expect("the page has lists").count(), 1);
    let footer = sheet.footer.expect("the page has a footer");
    assert_eq!(
        (footer.tries.can(Retry::Again), footer.tries.free()),
        (0, 0)
    );
    assert_eq!(
        footer.forms.last().map(String::as_str),
        Some("Retry works when the copy ends")
    );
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
    assert_eq!(line(&sheet).share, "38%");
}

/// A copy of 9 GB that left a file, with a retry of that file in `state`.
fn retried(state: State) -> Operation {
    let failed = || {
        let mut file = Listed::new(PathBuf::from(r"C:\Music\a"), Reason::Failed(32));
        file.size = Some(3 << 30);
        file
    };
    let outcome = Outcome::new(
        End::Complete,
        1,
        9 << 30,
        vec![failed()],
        Shortfalls::default(),
    );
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
        ..copy(1, r"C:\Music", State::Ended(Arc::new(outcome)))
    }
}

/// The bar of the retry alone reads 99% over facts that say 75%.
#[test]
fn a_retry_that_ended_leaves_the_bar_of_its_copy() {
    let (mut page, mut batch, _) = opened(&[retried(State::Running(running(1, Some(2048))))]);
    let outcome = Outcome::new(End::Complete, 1, 2048, Vec::new(), Shortfalls::default());
    let after = [retried(State::Ended(Arc::new(outcome)))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(line(&sheet).share, "75%");
}

/// "1 done" of an old retry beside the files of a later copy says that the
/// copy did one of them, also while that copy runs.
#[test]
fn the_result_of_a_retry_goes_when_the_page_opens_again() {
    let after = || retried(ended(End::Complete, &[]));
    let later = copy(3, r"E:\b", State::Running(running(1, Some(9))));
    let says = |page: &mut Page, batch: &mut Batch, operations: &[Operation]| {
        follow(page, batch, operations);
        page.change(Change::Failures, operations);
        let footer = follow(page, batch, operations).footer;
        let footer = footer.expect("the page has a footer");
        footer.forms.concat().contains("1 done")
    };
    for operations in [vec![after()], vec![after(), later]] {
        let (mut page, mut batch, _) = opened(&operations);
        assert!(says(&mut page, &mut batch, &operations));
        page.change(Change::Close, &operations);
        page.change(Change::Open(None), &operations);
        assert!(!says(&mut page, &mut batch, &operations));
    }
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
    assert_eq!(move_step(&sheet.rows, id(1), Shift::Down), None);
}

/// "Newer at destination" says that the destination has the file, which it
/// lacks when the dialog left that out.
#[test]
fn a_copy_that_left_files_alone_says_so_and_which_the_destination_has() {
    let listed = [
        (r"C:\f\a", Reason::Skipped(Skipped::Newer)),
        (r"C:\f\b", Reason::LeftOut(NoFit::FileTooLarge)),
    ];
    let operations = [copy(1, r"C:\f", ended(End::Complete, &listed))];
    let (page, _, sheet) = opened(&operations);
    assert_eq!(sheet.flip.expect("the copy left both").text, "2 not copied");
    let strings = english();
    let kept = page.kept(&words(&strings), &operations);
    assert_eq!(
        kept.expect("the copy left both").1,
        "1 newer at destination · 1 not copied"
    );
}

/// One folder of packages holds hundreds of links. A warning of "632 items
/// failed" for them alarms the person when every file arrived, and hides the
/// one that did not.
#[test]
fn links_that_the_drive_cannot_hold_are_not_copied_and_warn_of_nothing() {
    let listed = [
        (r"C:\f\a", Reason::LinkUnsupported),
        (r"C:\f\b", Reason::LinkUnsupported),
    ];
    let operations = [copy(1, r"C:\f", ended(End::Complete, &listed))];
    let (page, _, sheet) = opened(&operations);
    assert_eq!(sheet.title, "Finished");
    let flip = sheet.flip.expect("the copy left both");
    assert_eq!(
        (flip.text.as_str(), flip.glyph),
        ("2 not copied", Glyph::Info)
    );
    assert!(page.warnings(&words(&english()), &operations).is_empty());
}

/// A retry of a moment that shows its progress, a tab and another result for
/// that moment makes the page jump twice.
#[test]
fn a_retry_that_has_just_started_changes_nothing_around_the_files() {
    let locked = (r"C:\f\a", Reason::Failed(32));
    let mut operation = copy(1, r"C:\f", ended(End::Complete, &[locked]));
    let (mut page, mut batch, before) = opened(std::slice::from_ref(&operation));
    operation.retries = vec![Retrying {
        id: id(2),
        how: Retry::Again,
        files: [Listed::new(PathBuf::from(locked.0), locked.1)].into(),
        state: State::Running(running(1, Some(9))),
        retried: None,
        as_administrator: false,
    }];
    let operations = [operation];
    let work = retries::split(&operations);
    let start = Instant::now();
    page.clock(&work, start);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.title, before.title);
    assert_eq!(sheet.progress, before.progress);
    assert_eq!(sheet.tabs, before.tabs);

    page.clock(&work, start + SLOW);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.title, "1 retrying");
}

/// A Retry on a drive that does not answer prepares for minutes. A page that
/// asks for no other look at the time never shows it, and the press seems to
/// have done nothing.
#[test]
fn work_that_prepares_is_new_until_it_is_slow() {
    let work = [copy(1, r"Z:\a", State::Preparing)];
    let (mut page, _, _) = opened(&work);
    let start = Instant::now();
    page.clock(&work, start);
    assert!(page.has_new(&work));
    page.clock(&work, start + SLOW);
    assert!(!page.has_new(&work));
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
    let left = sheet.facts[Place::Done as usize].as_ref();
    assert_eq!(
        left.expect("a size is known").value,
        Value::Text("2 KB, 1 size unknown".to_owned())
    );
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

/// The share of another copy beside "Cancelled" says that the cancelled one did
/// work that it never did.
#[test]
fn a_copy_cancelled_before_it_ran_shows_no_share() {
    let done = || copy(1, r"C:\a", ended(End::Complete, &[]));
    let before = [
        copy(1, r"C:\a", State::Running(running(38, Some(100)))),
        copy(2, r"E:\b", State::Preparing),
    ];
    let (mut page, mut batch, sheet) = opened(&before);
    assert_eq!(line(&sheet).share, "38%");
    let between = [done(), copy(2, r"E:\b", State::Preparing)];
    follow(&mut page, &mut batch, &between);
    let after = [done(), copy(2, r"E:\b", ended(End::Cancelled, &[]))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(sheet.rows[1].cells[3], "Cancelled");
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
    let (mut page, mut batch, sheet) = failures(&before);
    let old = sheet.lists.expect("the page has lists");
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

/// A retry takes the selected files off the list. Without the facts and the
/// result, the person can't tell whether it did anything.
#[test]
fn the_facts_stay_when_the_selected_files_leave_the_list() {
    let (first, second) = (
        (r"C:\f\a", Reason::Failed(5)),
        (r"C:\f\b", Reason::Failed(5)),
    );
    let before = [copy(1, r"C:\f", ended(End::Complete, &[first, second]))];
    let (mut page, mut batch, sheet) = failures(&before);
    let files = Change::Files {
        lists: sheet.lists.expect("the page has lists"),
        rows: Some(vec![0]),
    };
    page.change(files, &before);
    let after = [copy(1, r"C:\f", ended(End::Complete, &[second]))];
    let sheet = follow(&mut page, &mut batch, &after);
    assert_eq!(sheet.marked.as_deref(), Some([].as_slice()));
    assert!(sheet.facts[Place::Operation as usize].is_some());
}

/// A group of one reason has no column for it, and without another place nothing
/// says which of the files a retry has.
#[test]
fn a_file_of_one_group_says_in_its_name_that_a_retry_has_it() {
    let listed = [
        (r"C:\f\a", Reason::Failed(5)),
        (r"C:\f\b", Reason::Failed(5)),
        (r"C:\f\c", Reason::Failed(32)),
    ];
    let mut operations = [copy(1, r"C:\f", ended(End::Complete, &listed))];
    let first = |sheet: Sheet| {
        let lists = sheet.lists.expect("the page has lists");
        assert!(!lists.columns(false).contains(&failed::Column::Reason));
        lists.cell(&words(&english()), 0, failed::Column::Name)
    };
    let (mut page, mut batch, _) = failures(&operations);
    let group = Key::Cause {
        cause: Cause::Denied,
        failed: true,
    };
    page.change(Change::Groups(vec![group]), &operations);
    assert_eq!(first(follow(&mut page, &mut batch, &operations)), "a");

    operations[0].retries = vec![Retrying {
        id: id(2),
        how: Retry::Again,
        files: [Listed::new(PathBuf::from(listed[0].0), listed[0].1)].into(),
        state: State::Running(running(0, Some(9))),
        retried: None,
        as_administrator: false,
    }];
    // A retry that ends before it is slow marks no file.
    let (work, start) = (retries::split(&operations), Instant::now());
    page.clock(&work, start);
    page.clock(&work, start + SLOW);
    drop(work);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(first(sheet), "a (Retrying)");
    operations[0].retries.clear();
    assert_eq!(first(follow(&mut page, &mut batch, &operations)), "a");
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
    let (mut page, mut batch, _) = failures(&operations);
    let group = Key::Cause {
        cause: Cause::Denied,
        failed: true,
    };
    page.change(Change::Groups(vec![group]), &operations);
    let lists = |sheet: Sheet| sheet.lists.expect("the page has lists");
    let first = lists(follow(&mut page, &mut batch, &operations));
    assert_eq!(first.count(), 1);
    operations[1] = copy(2, r"E:\b", State::Running(running(5, Some(9))));
    let second = lists(follow(&mut page, &mut batch, &operations));
    assert!(Arc::ptr_eq(&first, &second));
    operations[0] = copy(1, r"C:\f", ended(End::Complete, &[kept]));
    let third = lists(follow(&mut page, &mut batch, &operations));
    assert_eq!(third.count(), 0);
}

/// All failures stands for every file once none failed. When it stays selected
/// after a Retry, the next press takes the files that a rule left alone.
#[test]
fn after_the_last_failure_is_done_no_other_file_is_chosen() {
    let failed = (r"C:\f\a", Reason::Failed(5));
    let kept = (r"C:\f\b", Reason::Skipped(Skipped::Exists));
    let before = [copy(1, r"C:\f", ended(End::Complete, &[failed, kept]))];
    let (mut page, mut batch, sheet) = failures(&before);
    let count = |sheet: Sheet| sheet.lists.expect("the page has lists").count();
    assert_eq!(count(sheet), 1);
    let after = [copy(1, r"C:\f", ended(End::Complete, &[kept]))];
    assert_eq!(count(follow(&mut page, &mut batch, &after)), 0);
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
    let (mut page, mut batch, _) = failures(&operations);
    page.change(Change::Regroup(Grouping::Folder), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let expected = [
        (r"C:\f", 5),
        (r"Work\2026", 3),
        ("June", 1),
        ("May", 1),
        ("Work 2", 1),
    ];
    assert_eq!(
        labels(&sheet.lists.expect("the page has lists")),
        expected.map(|(label, count)| (label.to_owned(), count))
    );
}

/// The sheet of a long list comes late, so a click back can arrive before it,
/// and a click on the grouping that is on must not lose the selected files.
#[test]
fn the_last_click_on_a_grouping_decides() {
    let denied = Reason::Failed(5);
    let listed = [(r"C:\f\X\a", denied), (r"C:\f\Y\b", denied)];
    let mut operation = copy(1, r"C:\f", ended(End::Complete, &listed));
    operation.folder = SourcesFolder::Shared(r"C:\f".to_owned());
    let operations = [operation];
    let (mut page, mut batch, _) = failures(&operations);
    page.change(Change::Regroup(Grouping::Folder), &operations);
    page.change(Change::Regroup(Grouping::Reason), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let lists = sheet.lists.expect("the page has lists");
    assert_eq!(lists.grouping(), Grouping::Reason);

    let files = Change::Files {
        lists,
        rows: Some(vec![1]),
    };
    page.change(files, &operations);
    page.change(Change::Regroup(Grouping::Reason), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.marked.as_deref(), Some([1].as_slice()));
}

/// Without a group for all, a click on the folders of one drive would leave no
/// way back to the files of both.
#[test]
fn all_items_shows_beside_folders_of_two_drives() {
    let denied = Reason::Failed(5);
    let listed = [(r"C:\f\a", denied), (r"E:\g\b", denied)];
    let operations = [copy(1, r"C:\f", ended(End::Complete, &listed))];
    let (mut page, mut batch, _) = failures(&operations);
    page.change(Change::Regroup(Grouping::Folder), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let expected = [("All items", 2), (r"C:\f", 1), (r"E:\g", 1)];
    assert_eq!(
        labels(&sheet.lists.expect("the page has lists")),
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
    assert_eq!(sheet.rows[0].cells[3], "Retrying 38%");
    assert_eq!(line(&sheet).name, "Retrying A");
    let steps = |sheet: &Sheet, command| sheet.steps(command, &[id(1)]);
    assert_eq!(steps(&sheet, Command::End), [Step::Cancel(id(1))]);
    // The retry keeps its own file on the list.
    let (work, start) = (retries::split(&operations), Instant::now());
    page.clock(&work, start);
    page.clock(&work, start + SLOW);
    let sheet = follow(&mut page, &mut batch, &operations);
    let question = sheet.question(&words(&english()), Command::Clear, &[id(1)]);
    let QuestionBody::Text(body) = question.expect("one file is free").body else {
        panic!("Clear says what goes in words");
    };
    assert!(body.starts_with("The list of 1 item not done goes too."));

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
    let (mut page, mut batch, sheet) = failures(std::slice::from_ref(&operation));
    let before = sheet.lists.expect("the page has lists");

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
    let lists = sheet.lists.expect("the page has lists");
    let footer = lists.footer(&words(&english()), None, &local, None);
    assert_eq!(footer.tries.free(), 2);

    page.clock(&work, start + SLOW);
    let sheet = follow(&mut page, &mut batch, &operations);
    let lists = sheet.lists.expect("the page has lists");
    assert!(lists.same_rows(&before));
    assert_eq!(sheet.marked.as_deref(), Some([free].as_slice()));

    let strings = english();
    let words = words(&strings);
    let says = |row| lists.cell(&words, row, failed::Column::Reason);
    assert_eq!(says(row_of(&lists, r"C:\f\tree\a")), "Retrying");
    assert_eq!(says(free), "In use");

    let all = lists.footer(&words, None, &local, None).tries;
    assert_eq!((all.can(Retry::Again), all.free()), (1, 1));
    let clear = lists.question(&words, None).expect("one file is free");
    assert_eq!(clear.instruction, "Clear 1 item from the list?");
    let chosen = Chosen::Files(lists, None);
    let press = retries::Press::of(&chosen, Retry::Again, &local);
    assert_eq!((press.count(), press.held.held().len()), (1, 1));
}

/// A delete among the queue's rows has no place in its order. A Cancel on the
/// queue that reaches a delete selected on the other tab stops work that the
/// person does not see, and one that is on as the page opens stops work that
/// they did not pick.
#[test]
fn a_delete_is_listed_and_stopped_on_its_own_tab() {
    let operations = [
        copy(1, r"C:\Music", State::Running(running(1, Some(9)))),
        delete(2, r"C:\Old", State::Running(running(0, Some(0)))),
    ];
    let (mut page, mut batch, _) = opened(&operations);
    // As the status bar's entry of the delete opens the page.
    page.change(Change::Open(Some(Tab::Deletes)), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    let ids = |sheet: &Sheet| sheet.rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let cancels = |sheet: &Sheet| {
        let mut buttons = sheet.buttons.iter();
        buttons.any(|button| button.command == Command::End && button.enabled)
    };
    assert_eq!(ids(&sheet), [id(2)]);
    assert_eq!(sheet.rows[0].cells.len(), columns(Tab::Deletes).len());
    assert_eq!(sheet.rows[0].cells[2..4], ["Deleting 50%", "1 item"]);
    assert!(!cancels(&sheet));
    page.change(Change::Select(vec![id(2)]), &operations);
    assert!(cancels(&follow(&mut page, &mut batch, &operations)));

    page.change(Change::Turn(Tab::Queue), &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(ids(&sheet), [id(1)]);
    assert!(sheet.selected().contains(&id(2)));
    assert!(!cancels(&sheet));
}

/// A number in a tab's name that shows for a delete of a moment flashes.
#[test]
fn a_tab_names_its_share_once_its_work_has_run_for_a_moment() {
    let operations = [delete(1, r"C:\Old", State::Running(running(0, Some(0))))];
    let (mut page, mut batch, sheet) = opened(&operations);
    assert_eq!(sheet.tabs[1].caption, "Deletes");
    let start = Instant::now();
    page.clock(&operations, start);
    page.clock(&operations, start + BUSY);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!(sheet.tabs[1].caption, "Deletes 50%");
}

/// A Back that closes the page takes the person away from the copies they came
/// from, and one that only goes to and fro never lets them leave.
#[test]
fn back_returns_to_the_view_that_the_person_came_from_and_then_leaves() {
    let failed = ended(End::Complete, &[(r"C:\a\b", Reason::Failed(5))]);
    let operations = [copy(1, r"C:\a", failed)];
    let (mut page, mut batch, sheet) = opened(&operations);
    assert!(!sheet.returns);
    page.change(Change::Failures, &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!((sheet.view, sheet.returns), (View::Failures, true));
    page.change(Change::Back, &operations);
    let sheet = follow(&mut page, &mut batch, &operations);
    assert_eq!((sheet.view, sheet.returns), (View::Operations, false));

    // The status bar's warning opens the failures at once.
    let (_, _, sheet) = failures(&operations);
    assert!(!sheet.returns);
}

/// The command Failures is always there, so it can open a page without a file.
/// Two empty lists say nothing.
#[test]
fn failures_without_a_file_say_that_nothing_failed() {
    let (_, _, sheet) = failures(&[]);
    assert_eq!(sheet.title, "Failures");
    assert_eq!(sheet.nothing, "Nothing failed.");
}
