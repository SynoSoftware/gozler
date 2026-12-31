# Review fixes: the list of the whole repository

**Status:** all 231 items are closed: 230 are fixed and 1 is dropped (320). No decision is open. The fixes are committed. They passed https://github.com/SynoSoftware/gozler/actions/runs/52888768226.

The second review of 2026-12-30 read every file at commit f5497747 with 20 readers. One agent compared their inventories for
things that exist twice, and 11 independent reviewers tried to refute each finding and each fix. The fixes below are the
corrected ones. The review only read: no build and no test ran for it. The faults of items 253, 254 and 259 were also seen
with the installed Gozler 0.6.5.

`/refactor fix` continues from this file alone. Mark an item as fixed or dropped, with the reason, as soon as that is known.
A path without a crate is below the crate that its review id names: `core-…` is `crates/gozler-core/src/`, `daemon-…`
`crates/gozler-daemon/src/`, `ops-…` `crates/gozler-fileops/src/`, `ui-…` `crates/gozler-ui/src/`. Texts name other items by review id.
The first review of the same day is closed. It stands at the end of this file, with items 1 to 247.
When every item is closed, the items can go. This file and its section "Refused" stay.

## Decisions for the owner

| | Question | Recommended | Answer | Item |
|---|---|---|---|---|
| B | `ext:<pdf\|doc>` and `child:<a\|b>` find the wrong files today. Refuse them with a message that shows the right form, or make them work as a group? | Refuse. `ext:pdf;doc` already says it, and making the group work needs rules for quotes, `!` and nested functions. | As recommended, 2026-12-30 | 254 |
| C | Should Gozler play Windows' error sound when it shows an error box? | Yes for errors, and no sound for questions such as Delete. | As recommended, 2026-12-30 | 375 |
| D | May the benchmark `ssd_copy` go? Its questions were answered in October, and one of its three modes compares nothing. | Yes. The results stay in the documents. | As recommended, 2026-12-30 | 388 |
| E | Delete `crates/gozler-ui/probe.ps1` (3,321 lines), or repair it? It has not run to its end since 2026-10-26, and nothing asks for it. | Delete it, and keep the pseudo-language. | As recommended, 2026-12-30 | 476 |
| F | May the Kind filters show the same files as `image:`, `audio:`, `video:`, `doc:`, `exe:` and `zip:`, as in Everything? Pictures then also shows .heif, .avif and .psd, but Documents also shows source files such as .c, .js and .json, and Videos shows .ts files. | Yes, one list. Search behaves as Everything does. | As recommended, 2026-12-30 | 377 |

With another answer to B or F, the fix of the item changes. With "no" to C, D or E, the item becomes the repair that its text names, or is dropped.

## Still uncertain

- `core-index-U1`: A new hard link in a kept folder can stay out of the index when the file's other names are left out. What settles it: as administrator, make a file in folder A, run `fsutil hardlink create B\new A\old`, and read the last records with `fsutil usn readjournal C: csv`. The name in the record with "Hard link change" is the answer. The same record says how often case 1 of core-index-1 happens.
- `daemon-U2`: A volume reads as live before the changes made during its build are applied. What settles it: log the time from "index built; tailing the journal" to the first read that clears `build_end`, after a boot of the owner's PC.
- `ui-panel-core-uncertain`: Shift+PgDn near the end of a list leaves the last row unmarked. What settles it: in Total Commander, focus a row less than a page above the end of a long folder, press `Shift+PgDn` once, and look whether the last row is marked.
- `ui-win-14`: Can the taskbar button's progress make the window wait for Explorer? What settles it: whether `CTaskbarList` in the shipped `explorerframe.dll` calls `PostMessageW`, or `SendMessageW` or `SendMessageTimeoutW`; or the time of one `SetProgressValue` while Explorer is suspended.
- `ui-controls-win`: After a move to a monitor with another scale, a dialog's heading can lose its larger font, and a divider its one pixel. What settles it: open a message box with a footer, and Settings, and move each between a 100 % and a 200 % monitor.
- `ui-controls-win`: Check boxes in a list can keep the old look after a change of dark mode or scale while the dialog is open. What settles it: open Unlock in light mode, turn on dark mode for Windows with Gozler's Theme on Windows, and look at the boxes.

`ui-win-14` is also filed as SynoSoftware/gozler#231.

## Order

- `ops-copy-1` and `ops-copy-2`; `ops-copy-3`, then `ops-queue-2`; `ops-queue-1`, then `ops-queue-5` and `ops-queue-7`; `ops-copy-5` with
  `ops-copy-11`, then `ops-copy-12`; `ops-rest-9` with `ops-rest-12`; `dup-5` before `ops-rest-15`, which comes after the other engine changes.
- `core-index-3` before or with `core-index-1`; `daemon-4` after `core-index-3`; `dup-8` with or after `daemon-13`.
- `core-search-1` with `core-search-2`, then `core-search-4`; `core-search-3` with `core-search-5`; `core-query-1` with `core-query-2` and
  `core-query-5`, then `core-query-3` and `core-query-9`; `core-edges-6` with `core-edges-7`; `winfs-build-6` with `winfs-build-7`.
- `ui-docs-app-1`, `ui-docs-app-2` and `ui-docs-app-21`; `ui-docs-app-4`, then `ui-docs-app-5`; `ui-docs-app-3`, `ui-docs-app-15` and
  `ui-docs-app-19`; `ui-docs-app-14` with `ui-docs-app-18`.
- `ui-panel-core-1`, then `ui-panel-core-2`; `ui-panel-core-8`, then `dup-1`; `ui-layout-core-1` before `ui-layout-core-2`; `ui-layout-core-4`
  with or before `ui-layout-core-6`; `ui-layout-core-8` before `ui-texts-3`.
- `ui-model-core-1` with `ui-model-core-12`; `ui-model-core-4`, then `ui-model-core-10`, then `ui-model-core-8`; `ui-model-core-2` with the
  `ExportAsk` part of `ui-model-core-11`.
- `ui-dialogs-app-10` first, then `ui-dialogs-app-4`, `ui-dialogs-app-balloon` and `ui-win-4`; `ui-win-1` with `ui-win-10`; `ui-dialogs-app-7`
  before `ui-dialogs-app-8`, which goes with `ui-controls-win-3`; `ui-dialogs-app-11` with `ui-win-15`.
- `ui-texts-2` with `ui-texts-3`; `ui-texts-5` to `ui-texts-8` in one change, with `ui-texts-7` after `ui-texts-3`; `ui-texts-1` with `ui-texts-11`;
  `dup-6` after `ui-ops-core-8` and `ui-ops-core-10`.

## Serious

### 248. Paste and New folder write into the folder the panel is leaving, although the path box already names the new one

- State: fixed
- Review id: `ui-panel-core-1`
- Note on the group: raised from medium: cut files are moved to a folder that the person did not choose, without a question and without a message
- Benefit: `Ctrl+V` and `F7` never put files into a folder that the person has already left.
- Why: the exact sequence, each step read in the code:
  1. The left panel shows `D:\Inbox`. The clipboard holds files that were cut in `C:\Work`. The person presses `Enter` on the folder `D:\Inbox\2026`. `enter_row` (app/main_window/panels.rs 1846) calls `Panels::enter` (core/panel.rs 2563), which calls `go`, `start` and `start_read`. They set `panel.read = Some(Read { kind: Go, path: "D:\Inbox\2026", reached: Asked })`. `folder` stays `D:\Inbox` and `view` stays `View::Folder`.
  2. `MainWindow`'s panel code `read` (panels.rs 1036) hands the reading to its thread and calls `show_panel`. `Panel::path_box` (1183) now gives `D:\Inbox\2026`, so the path box shows it. The focus stays in the list.
  3. The thread opens the folder. On a sleeping disk, a USB drive or a slow share this takes seconds. Nothing in the panel changes until `ReadEvent::Opened`, and after it up to 0.3 seconds more (`Timer::PanelReading`), when `show_reading` (2770) sets `view = View::Reading` and `folder` to the new folder. For all of that time steps 4 to 7 are possible.
  4. The person presses `Ctrl+V`. The list's key table runs `CommandId::Paste` through `MainWindow::run` (app/main_window.rs 2112).
  5. `run_in_context` finds no reason to stop. `selection_command_disabled` asks only for a waiting command or a rule. `prepare_selection_command` (app/main_window/selection.rs 471) asks `selection_waiting` (559), which tests `is_calculating()`. A Go whose listing has not come is not a calculation (`invalidate` just set it to `Idle`), so the command is not held.
  6. `run_command` asks the command table. `paste` (core/commands.rs 1127) is `can_paste && lists_folder`, and `lists_folder` (1044) tests only `View::Folder`. Paste is enabled.
  7. `MainWindow::paste` (app/main_window.rs 5253) takes `panel(side).folder()`, which is `D:\Inbox`. `paste_files` accepts a transfer to `D:\Inbox`, and `finish_paste` submits it with `moves = files.cut`. Paste asks nothing (docs/DESIGN.md 880). The files leave `C:\Work` and arrive in `D:\Inbox`. The panel then shows `D:\Inbox\2026` without them. Only the File operations page names the folder.

  `F7` has the same hole and stays open longer. `C::NewFolder` (core/commands.rs 599) tests only `View::Folder`, and it does not read the selection, so nothing holds it, also while the arrived listing is worked out. `new_folder` (panels.rs 2454) takes `folder()` before its dialog opens, and the dialog does not name the folder.

  It is unintended: docs/DESIGN.md, "A panel", "Reading a folder", says "While the old rows show, commands and `Enter` do nothing". Every other writer refuses here: `drop_folder` (2645), `chosen_count` (3127), `chosen_source` (3143), `focused` (3185), `select_matching` (2945) and `enter` (2574). No test covers Paste or New folder during a Go.
- Fix:
  1. core/panel.rs, `Panel`: add
     `/// Whether the rows are those of the folder that the path box names, so a command can write into it: not while a Go reads.`
     `pub(crate) fn lists_folder(&self) -> bool { matches!(self.view, View::Folder) && self.going_to().is_none() }`
  2. core/commands.rs: `fn lists_folder` calls `state.model.panels().panel(side).lists_folder()`. `C::NewFolder` becomes `|s| operations_available(s) && lists_folder(s)`. Paste, New folder, Filter, the selection rules, Save selection and Load selection then follow one rule.
  3. Extend the test `paste_writes_only_into_a_folder_that_the_panel_shows` (core/commands.rs 3376) with a Go: after `panels_mut().go(Side::Left, r"C:\g".into(), None)`, Paste and New folder are disabled; after `list(..)` they are enabled. It watches a cut file that lands in the folder that was left. The compiler and the existing tests miss that.
  docs/DESIGN.md already states the rule, so it does not change.
- Conditions:
  - Test `going_to`, not `rows_pending`: a calculation for the same folder must not disable New folder, and Paste already waits for it through `prepare_selection_command`.
  - `Ctrl+R` and a new sort read the same folder as `ReadKind::Again`, for which `going_to` is `None`, so nothing changes there.
  - A Paste that waits while an arrived listing is worked out is dropped today, because `apply_panel_update` passes `keep_action = false` for another folder. That is the same rule, "commands do nothing", and it stays.
  - A New folder dialog that opened before the Go keeps the folder it was opened for. That is right.
  - `F7` in the key bar now goes grey with the others for each Go, so do it with ui-panel-core-2.
  - No cost for each entry.
- Files: core/panel.rs, core/commands.rs

### 249. Cancel of a paused delete still deletes more of the selected files, for good

- State: fixed
- Review id: `ops-copy-1`
- Benefit: after Pause and Cancel no further file is lost.
- Why: a delete of files selected in a panel or in Search has one `Work::Selected` for each file (`delete/walk.rs` `delete_read`, 121-130). The exact order of events, with worker threads W1..Wn (one per logical processor for each volume, 8 on the owner's PC):
  1. The person presses Pause: `Pause::set(true)`.
  2. Each W ends its file, calls `pool.next` (239), which gives it the next item because nothing is stopped, and then waits in `self.pause.wait(self.cancel)` (240) holding that item.
  3. The person presses Cancel: `cancel_matching` (`queue.rs` 1031, 1045) stores `cancel` and calls `pause.wake()`. The window shows the delete as ended.
  4. `Pause::wait` (`operation.rs` 1138) returns, because `state.manual && !cancel` is false.
  5. Each W runs `self.selected(...)` (242). Nothing in it (318-342) reads `cancel`; it opens the entry and calls `remove_once` (331). The file is gone, and there is no Recycle Bin.
  Only then does `pool.next` return `None`. So up to one selected file for each worker goes after the Cancel. The same happens at Exit during a pause, because `Queue::close` sets `cancel` too. `Work::Root` of a retry has the same gap (247, then `again`, 671). `Work::Files` (488), `Work::Again` (594) and `Work::List` (386) do check. DESIGN.md ("What a stopped operation leaves on disk") and the comment of the test `a_paused_delete_waits_between_entries` (`tests.rs`, about 3657) promise the opposite; that test selects one folder, so it never reaches `Work::Selected` with a file. The copy, a move by rename (`moves.rs` 74-75, 371-374) and Mirror's extras (`sync/windows.rs` 435, 446) all check after the wait.
- Fix: in `Walk::work` of `delete/walk.rs`, after the wait, add a first arm `Work::Selected(..) | Work::Root(..) if self.cancelled() => {}`. `pool.finish` still runs after it. The other kinds must still run, because each gives up its count of a folder. Extend `a_paused_delete_waits_between_entries` with a second shape: the sources are three files selected themselves, still with `workers: 1`. The first deleted file reports and sets the pause, the worker then parks with the second file, and after the cancel exactly the files that stood at the pause must still stand. One worker is enough and makes the test exact; with several, a second worker can still delete while the first one is parked, and the count read at the pause is then not stable.
- Conditions: one relaxed atomic load for each item, no file system call. Nothing is listed, as for the files that `files` leaves after a cancel; a retry's entries stay on the list because they are not in `done`.
- Files: `delete/walk.rs`, `tests.rs`

### 250. Copy to right or left writes � into the other file in place of a form feed or an unreadable byte, and then shows no difference

- State: fixed. The message reads "Nothing was copied." on its first line, then the reason, then how to copy the other lines, and does not name Gozler. After the check for regressions, only a � that stands for something else stops the copy; one that the file itself holds is copied.
- Review id: `ui-docs-app-1`
- Benefit: a copy in edit mode never puts wrong characters into a file that the person then saves.
- Why: `read_text` (`src/core/compare.rs`) replaces the `breaks_line` characters (NUL, U+000B, U+000C, U+2028, U+2029) in
  `Text.lines` by U+FFFD, and `decode_piece` gives U+FFFD for bytes that cannot be read. That side is not `editable`.
  `Session::copy` (`src/core/compare_window/session.rs`, about 992) tests only `texts[to.index()].editable`, and `copy_change` takes
  the source's lines as they are. `can_edit` needs one editable side, and `command_state` enables the copy for an editable target.
  So a form feed on the left becomes EF BF BD in a UTF-8 file on the right. After the rows align again, both lines hold U+FFFD and
  the row is equal. Nothing later corrects it: `encoded` writes U+FFFD in UTF-8 and UTF-16. Only a code page target refuses the save.
  Second path, also true: `is_changed` characters (U+0007, U+FFF9 to U+FFFC, U+FFFE, U+FFFF) stay in the lines, so a copy puts
  them into an editable side, and the next typing in that line loses them (`Pane::edited` reads the whole row back). Fix 76 of
  the last review keeps a file with these characters read-only for exactly that reason. No comment, document or test makes it intended.
- Fix:
  1. In `Session::copy`, after `copy_change` gave a change and before it is applied: when the source side is not `editable` and a
     line of `change.inserted` holds U+FFFD or an `is_changed` character, change nothing and push a new `Effect::NotCopied(Side)`
     with the source side. Put the test in `core/compare.rs` beside `is_changed`, such as
     `pub(crate) fn is_lossy(line: &str) -> bool`. `copy` then needs `effects`, as its neighbours have. An editable source holds
     only a real U+FFFD, so it copies as today.
  2. `CompareWindow::run` answers the effect with `error_box(Some(hwnd), ..)`, title `compare.window`, and a new text in en, es, nl
     and tr: "Nothing was copied, because these lines of {0} have characters that Gozler can't copy, such as a form feed or a
     byte that it can't read."
  3. `docs/DESIGN.md`, "Edit mode", one sentence: lines with such characters are not copied to the other side, and a message says so.
  4. One test in `session.rs`: left not editable with a line `a\u{FFFD}b`, right editable; the copy leaves the right lines as they
     were and gives the effect. `World::apply` gets the new arm.
  The finding's larger fix (real characters in `lines`, a `shown_line`, and read-only lines in place of read-only files) is not worth its
  risk: the lines would then hold characters that no control holds, for a few files with form feeds.
- Conditions: the test runs once for a copy, over the copied lines only. Lines without such characters still copy from a side that is
  read-only for mixed line ends or its size. Do it together with ui-docs-app-21, which changes `editable`.
- Files: src/core/compare.rs, src/core/compare_window/session.rs, src/app/compare.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 251. With Include rules, a file that also has a name in a left-out place disappears from the search

- State: fixed. Also, a file whose last kept name goes away now dates the folder it left in reconcile_links, because the record no longer removes it at once. core-index-U1 stays open: it needs an administrator to read a journal record.
- Review id: `core-index-1`
- Benefit: a hard-linked file that the rules keep stays in the search, in folder sizes and in the exit code's promise.
- Why: after the rules applied, the index holds only the kept names (`leave_out`, `kept_links`). A file with one kept and one left-out name then looks like a file with one name, and two paths act on that.
  1. `VolumeIndex::screen` (index/volume/include.rs 155-171). The verdict `LeftOut` is about the name in the record, but the arm `Some(head) => { self.leave_out(head); Screen::Drop }` removes the held entry, which can be the other, kept name. The arm does not look at the reason, so every record that carries the left-out name does it, not only a link change: a rename of the left-out name to another left-out name is the certain case. Nothing corrects it later: `Drop` skips every op, so no link read is asked for, and the entry returns only with a later link change or a rebuild.
  2. A rename of the left-out name to a kept place: the verdict is Kept, `upsert_link` (index/volume.rs 2230-2234) finds a head without a next link and rewrites it. The kept name is lost, the new name takes its place. `NeedsReconcile` comes only for a chain of two or more, and `settle_batch` (index/settle.rs 361-375) reads the names of renamed files only while a walk replays.
  The volume is `live` meanwhile. DESIGN.md "Include settings" promises "A hard link keeps only the names the rules keep". The one test, `a_hard_linked_file_that_becomes_hidden_leaves_the_index` (index/tests.rs 2118), has two held names.
- Fix:
  1. In `screen`, a record about a held file always asks for the file's real names. The match becomes: `Some(_) if deleted => Apply`, `Some(_) if !rec.is_dir() => Relink`, `Some(head) => { leave_out(head); Drop }` for a folder, `None => Drop`. The `Relink` arm of `apply_batch` already stores the record's attributes first, `read_links` and `kept_links` keep the right names, and an empty set removes the file. This is simpler than the author's test of "the record's own name", and correct for a file that became hidden too.
  2. In `settle_batch`, one condition states the rule for renames: `if batch.replaying_walk || index.read(|i| i.may_lack_names())`. `VolumeIndex::may_lack_names()` is new: Include rules apply, or the layout pass stopped (core-index-3). Extend `relink` as now, but keep only the files the index holds after the batch (`head_of(frn).is_some()`), so a rename inside a left-out folder still costs nothing. Do not add a second copy of the rule in the `Upsert` arm.
  3. Update the docs of `Screen::Relink` and `Screen::Drop`, the comment in `settle_batch`, and in DESIGN.md "The journal follows the rules": a record in a left-out place about a file the index holds has the file's names read again, and so does every rename of a held file.
  4. Two tests in index/settle.rs, which has the fake link reads: a file held as `keep\a` with a left-out second name, whose left-out name is renamed inside the left-out place, keeps `keep\a`; the same file, whose left-out name is renamed to a kept place, has both names.
- Conditions: a volume without rules runs nothing new. With rules, each held file that is renamed, or moved to a left-out place, costs one stat and one link read for a batch (deduplicated), off the index lock. A file that is gone before the read keeps its entry until its delete record, which `screen` lets through. The existing test `journal_records_follow_the_include_rules` still gives its set, because the folder `ana` moves out after `doc.tmp`; read it again when you change the arm. Do with core-index-3 (`may_lack_names`) and after core-index-U1 is answered.
- Files: crates/gozler-core/src/index/volume/include.rs, index/volume.rs, index/settle.rs, docs/DESIGN.md

### 252. After a folder above an unchecked folder is renamed, what the unchecked folder holds is never indexed

- State: fixed
- Review id: `core-index-2`
- Benefit: a renamed folder shows all its files, as a rebuild with the same rules would.
- Why: `C:\` is checked and `C:\Data\Old` is not. After the rename of `C:\Data` to `Data2` no choice names `Data2\Old`, and DESIGN.md says that a renamed folder loses its own choice and follows the folder above. In the `Upsert` arm (index/volume.rs 821-840) `missed` is false, because the index holds `Data`, so only `recheck_below` runs, and that only removes. `Old` stays in `left_out`, and `screen` drops every record inside it. The same holds for an unchecked `Data` that is held only as the path to a checked `Data\Keep`: after the rename its other files are kept by the rules and missing in the index. The volume is `live`. It is rare (it needs a folder choice and a rename above it), but the answer is wrong and looks right.
- Fix:
  1. `VolumeRules` gets a method that gives a `Place`'s node when that node has children, which means that a check box below the folder is saved (`folder_check`, include.rs 239 already relies on this).
  2. In the `Upsert` arm, for a folder that the index holds while rules apply, take that node from `standing` before `upsert_link` and again after it. When the first is `Some(node)` and the second is not the same node, push the folder to `outcome.needs_walk`. `settle_batch` lists it and everything below, and its `recheck_listed` removes what the rules still leave out. Keep `recheck_below` for the immediate removal.
  3. Add the case to "The journal follows the rules" in DESIGN.md, and one test in index/settle.rs beside `a_folder_moved_out_of_a_left_out_folder_is_listed_by_the_rules`.
- Conditions: the author's test "a choice names the folder or one below it" also walks a checked folder with nothing unchecked in it; the test for children avoids that. Two climbs for each folder rename while rules apply. The walk lists everything below the renamed folder, so a very large folder holds that volume's tail for its duration, as each missed-folder walk does. Later records of the same rename see the same place twice and ask for no second walk.
- Files: crates/gozler-core/src/include.rs, index/volume.rs, index/volume/include.rs, index/settle.rs, docs/DESIGN.md

### 253. `file:!<temp|bak>` lists the files WITH temp or bak, the opposite of what was asked

- State: fixed. Only part 2: an own `!` with nothing after it is refused, so `file:!<a|b>` is refused too, because its group form belongs to 254, which waits for the owner; `file:!<a|b>` is in the test.
- Review id: `core-search-1`
- Benefit: a search that leaves files out cannot return exactly those files any more.
- Why: in `lex` (query/parse.rs 2684-2708) a `!` right after the colon of `file:`, `folder:`, `dir:` or a type macro is pushed into the word, so the word is `file:!`. The next `<` or space ends the word, because `Word::starts_comparison` (2606) is true only for comparing functions. In `bare_operand` the `Kind` arm (1832) and the `Type` arm (1837) get `(true, "")` from `own_not`. `text_test("")` returns `None`, so `test.map(..)` drops the negation without an error. The group or the next word then becomes a positive clause. No test pins this, and docs/DESIGN.md ("A value's own `!`") promises that the `!` negates what the value tests.
- Fix: two parts.
  1. The group form is answered correctly by the lexer change in core-search-2: `file:!<a|b>` becomes the files that match neither.
  2. The rest (`file:! a`, `file:!|a`, `file:!` at the end) is refused. Add a helper beside `own_not`: `fn negated_text(value: &str) -> Result<(bool, &str), QueryError>`, which calls `own_not` and returns `Malformed::NotWithoutTerm` when the value is negated and the rest is empty. The `Kind` and `Type` arms call it in place of `own_not`. `Size` and `Date` keep `own_not`, because an empty size or date is already refused.
  Tests: add `file:!`, `file:! a` and `audio:!` to `an_operator_without_its_term_is_refused` (3131). In docs/DESIGN.md, after "`file:!temp` is the files without temp in their names", add: "An own `!` with nothing after it is refused."
- Conditions: `file:!temp`, `file:!"a b"` and `file:` alone keep their meaning. `stem:!` and the functions of related entries keep `!` as text. `NotWithoutTerm` already has its text in the four languages. Parser of the client only: no wire change, no cost for each entry. Do it with core-search-2.
- Files: crates/gozler-core/src/query/parse.rs, docs/DESIGN.md

### 254. `ext:<pdf|doc>` lists files WITHOUT an extension whose names hold pdf or doc, and no .pdf file

- State: fixed. With answer B: a group is refused after every function that takes none, and is the value of `file:`, `folder:` and the type macros. This also gives `file:!<a|b>` of item 253 its right list.
- Review id: `core-search-2`
- Benefit: a group after a function gives the right answer or a message that shows how to write it, never a wrong list with exit code 0.
- Why: after any function that does not compare, `<` ends the word (query/parse.rs 2712), so the function runs with an empty value and the group becomes a clause of plain names.
  - `ext:` alone is `Extensions::Without` (2200-2215), so the answer holds no `.pdf` file.
  - `child:`, `stem:`, `ancestor-name:` and the related functions test "anything", and the group is searched in the entry's own name.
  - `endwith:`, `startwith:`, `wordstart:`, `ww:`, `path:`, `nopath:` and `diacritics:` become `Operand::Nothing`. A modifier alone (`prefix:<a|b>`, `nocase:<a|b>`) does too (1686).
  A person has good reason to type it: gozler takes `size:<1kb|2kb>`, and Everything's documentation says that `content:<abc|123>` is `content:abc | content:123`, and that modifiers apply to `< >` groups.
  The finding is wrong in one point: `file:<a|b>` without `!` is right only when it stands alone. `|` binds tighter than the space, so `x|file:<a|b>` is read as `(x or file:) and (a or b)`, which leaves out a folder named x. `file:<a|b>|c` leaves out a folder named c, while `file:a|c` finds it.
- Fix: in `lex`, at the branch for `<` and `>` (2712), when the unquoted word is a function or modifier with nothing after its colon but at most `!`:
  1. **`file:`, `folder:` and the type macros, with no modifier in front:** make the function part of the group, because "the files that match the group" is what it says. For `<`, push `Lexeme::Open(column)`, the word without its `!`, `Lexeme::Not` when it had one, and `Lexeme::Open(column)`. A `Vec<bool>` in `lex` keeps, for each open group, whether its `>` closes two; `>` pops it and pushes one or two `Lexeme::Close(column)` (an empty stack pushes one, so an unbalanced `>` keeps its error). `file:<a|b>`, `file:!<a|b>`, `!file:<a|b>`, `x|file:<a|b>` and `file:<a|b>|c` are then all right, with no special case.
  2. **Every other known function, and modifiers with no text:** return a new `Malformed::GroupAsValue(String)` with the word as typed, without a final `!`: `query: {0} takes no group; write it before each term, as in <{0}a|{0}b>`. `case:file:<a|b>` belongs here, because the modifier would not reach the group.
  3. **Not touched:** comparing functions (`starts_comparison`), `regex:` and `wfn:regex:` (taken before this branch), `case:` alone (the whole query matches case), `empty:`, and `?mod:` such as `?prefix:<a|b>`, whose modifier already reaches the terms of the group. An unknown function keeps its own error.
  `query_error` in crates/gozler-ui/src/core/captions/search.rs matches `Malformed` without a wildcard, so it needs an arm and the key `query.group_as_value`:
  - en: `{0} can't take a group in < >. Write it before each term, such as <{0}a|{0}b>.`
  - es: `{0} no admite un grupo entre < y >. Escríbelo delante de cada término, como <{0}a|{0}b>.`
  - nl: `{0} kan geen groep tussen < en > hebben. Zet het voor elke term, zoals <{0}a|{0}b>.`
  - tr: `{0} < > içinde bir grup alamaz. <{0}a|{0}b> gibi her terimin önüne yazın.`
  One table test: `file:!<a|b>` equals `<file: !a !b>`; `x|file:<a|b>` equals `x|<file: a|b>`; `!file:<a|b>` equals `!<file: a|b>`; `ext:<pdf|doc>`, `prefix:<a|b>` and `case:file:<a|b>` are refused; `?prefix:<a|b>` equals `<prefix:a|prefix:b>`. In docs/DESIGN.md, "Lists of values", state both rules.
- Conditions: `ext: <a|b>` with a space stays two terms. `<a ext:>` still closes its group. `<size:<1kb|ext:pdf>` stays a group of two terms. `file:<..>` uses two of the 32 group levels. No wire change and no cost for each entry. Do it with core-search-1.
- Question for the owner: should `ext:<pdf|doc>` and `child:<a|b>` be refused with a message, or work as Everything documents for `content:<abc|123>`? Recommended: refuse. `ext:pdf;doc` and `<child:a|child:b>` already say it, and the message shows that form. Making it work needs the function put before every term of a nested group, with rules for quotes, `!` and functions inside it.
- Files: crates/gozler-core/src/query/parse.rs, crates/gozler-ui/src/core/captions/search.rs, crates/gozler-ui/resources/en.json, es.json, nl.json, tr.json, docs/DESIGN.md

### 255. A user without administrator rights can make the service, as SYSTEM, open a folder on a server that they choose

- State: fixed
- Review id: `daemon-1`
- Benefit: closes a security hole that docs/SECURITY.md says does not exist.
- Why: followed through the code. `holders::answer` (holders.rs 47-48) leaves remote files out of `open_handles` (`Also::default()`, `is_on_disk`), but `mapped_files` (gozler-winfs/src/holders.rs 464-508) returns every program and library whose path the client asked about, also one that runs from a share. For a client that does not see every file, `Seen::may_see` (110-127) then calls `read_descriptor_at` with that folder, and it opens `\\?\GLOBALROOT` + the NT path with `CreateFileW` (gozler-winfs/src/file_id.rs 214). So a program started from `\\server\share` and a request for `\Device\Mup\server\share` make SYSTEM contact that server and sign in as the computer. No hostile intent is needed either: `Roots::to_send` (gozler-ui find.rs 99) sends the common folder of many items, which for items on two volumes is `\Device`, and that matches every program that runs from a share. A server that does not answer then holds `ONE_AT_A_TIME`.
- Fix: in the service only, where the rule belongs. Move `is_on_a_share` and its `\Device\Mup\` test from `gozler-ui/src/app/work/unlock/find.rs` 122 to gozler-winfs (holders.rs) and export it. In `holders::answer` the closure becomes: `asked.above(path).is_some() && !gozler_winfs::is_on_a_share(path)`. Both `open_handles` and `mapped_files` ask that closure, so neither signature changes. The window needs no change besides the import: it never asks the service about an item on a share (`ask_service` returns `Cause::Network`), and its own search keeps finding programs that run from one. SECURITY.md, the `Request::Holders` point: "It leaves out files on a network share, also a program that runs from one, and opens only the local folder of a file that Windows named, to read its permissions." Correct "never opens them" there and in the module doc of holders.rs. Test in gozler-winfs: `is_on_a_share` for `\Device\Mup\server\share\a.exe` in another case, and not for `\Device\HarddiskVolume3\a.exe`.
- Conditions: the author's fix adds a parameter to `mapped_files` and two callers for the same result. One test of a prefix for each path that already matched. Not run: that Windows gives the program's path in the `\Device\Mup\` form comes from the window's code and from the constant's use there.
- Files: crates/gozler-winfs/src/holders.rs, crates/gozler-winfs/src/lib.rs, crates/gozler-daemon/src/holders.rs, crates/gozler-ui/src/app/work/unlock/find.rs, docs/SECURITY.md

### 256. The measuring program deletes the whole folder that the person names on the Dev Drive

- State: fixed. `gozler-measure` in each named folder now holds everything that the program writes and deletes.
- Review id: `ops-rest-1`
- Note on the group: lost data; only for a person who runs this program by hand
- Benefit: `measure C:\work D:\projects` can no longer delete everything in `D:\projects`.
- Why: `examples/measure.rs` writes only to `<dev>\fixtures` and `<dev>\out` (197, 1045), `fs::create_dir_all(dev)` (1037) accepts a folder that is there already, and the end calls `fs::remove_dir_all(dev)` (1080) on the named folder. No check and no line of the usage says so. For the first folder it deletes only `<work>\fixtures` (1078). Each case also clears `out`, and `fixtures()` deletes a `fixtures` folder without its mark, so an own folder of these names in either place goes too. `docs/plans/ui-after-install.md` 463 still plans runs with the program.
- Fix: In `measure::main`, keep `args.work` and `args.dev` for the checks before the first write. `free_space` reads the parent of the named folder, and that parent must exist; the parent of an own folder below it may not. After the checks, set `let (work, dev) = (args.work.join(OWN), args.dev.join(OWN))` with `const OWN: &str = "gozler-measure"`, and use these for the fixtures, `out`, `queue.json` and `resume.json`. At the end remove `work\fixtures` and the own folder `dev`. Leave `measure-results.md` in the own folder of `work`; the last line already prints its path. Correct the module comment: it works in a folder `gozler-measure` in each named folder and deletes nothing else.
- Conditions: the name is fixed and the folder may exist, so a stopped run finds its fixtures again (`done`, `done-resume`). With `--resume` the Dev Drive folder stays unused. No product code.
- Files: examples/measure.rs

## Medium

### 257. After Pause and Cancel, a copy deletes the old version of a file that it had not begun to copy

- State: fixed
- Review id: `ops-copy-2`
- Benefit: Cancel during a pause no longer costs an old file at the destination.
- Why: order of events for a Replace of a file of 4 to 32 MiB on a hard disk or a share (below `BESIDE_FROM`, so written at its final name):
  1. The large lane L is idle in `pool.next(Lane::Large)`. The person presses Pause while a worker reads a folder page; the worker still pushes the page's large file.
  2. L gets the item and waits in `pause.enter` (`copy.rs` 885).
  3. The person presses Cancel; `enter` returns.
  4. `Work::Large` → `copy_on` → `copy_file` → `place` → `Attempt::copy_to`. None of them reads `cancel`. `copy_to` calls `remove_replaced` (2387), whose first try runs also with `cancel` set (`retry_also` tests it only after a failure), or starts `CopyFile2` with `overwrite`, which empties the old file.
  5. The first `on_chunk` (2472) sees the cancel, and Windows deletes the output. Both versions at the destination are gone. `list_lost` (1961) lists the file.
  The same path is open for `Work::Held` (a source that another program held, at any size below 32 MiB) and for a file that the ring gave back: `copy/ring.rs` 201 takes `Task::Windows` also after a stop, and `windows` (705) → `copy_now` has no check. `copy_next` (1331), `Walk::selected` (1061) and the ring's `open` (264) do check. It is not "serious" because the source still holds the new version and the file is listed. Beside it, `Work::Subfolder` (892) creates one more empty folder for each worker after the Cancel.
- Fix: put the check where every way passes, as the first lines of `Attempt::copy_to`, for every file and not only a Replace, so that no small new file is copied after the Cancel either:
  - `if walk.stopped() { ...; return Err(ERROR_REQUEST_ABORTED); }`.
  - Inside it, before the return: when `replaces && file.write != Write::Resume && walk.cancelled() && !closing()` and `path_attributes(to)` is `Ok(None)`, set `self.removed = true`. This is the file whose old version the ring had already deleted or cut before it gave the file back (`give_up`); `copy_file` then lists it through `list_lost`, as today. The `!closing()` is needed and was missing in the finding: at Exit nothing may be listed, because Continue copies the file (the ring's own `give_up` has the same test at 779).
  - In `Walk::work`, run `self.subfolder(...)` only when `!self.stopped()`, and always `self.release(parent)`.
  The rest is right as it is: `place` gives back the attributes that `clear_protection` cleared when the write returns an error; `ERROR_REQUEST_ABORTED if self.cancelled()` lists nothing; when a drive went away, `list_uncounted` lists nothing and keeps the source folder.
  Test: the finding's scenario ("set Pause before the walk starts") does not reach the code, because the item is then still a `Work::Selected`, which already checks. Use a held file: select `held.bin` (small, exists at the destination with other bytes) and `other.bin` (`STOPPABLE` bytes, new), rule `Policy::Replace`, the "windows" plan with 2 workers. The test keeps the source `held.bin` open without sharing. `other.bin`'s first report sets the pause. Wait until `pause.waiting` is 2, close the held file, set `cancel`, wake. Then the old bytes of `held.bin` stand at the destination and nothing is listed.
- Conditions: one atomic load for each file; the attribute call runs only after a stop. No operation for each file, so `tests/calls_per_file.rs` keeps its limits. A stop at Exit leaves the old file for Continue, as DESIGN.md says for a file that was not reached.
- Files: `copy.rs`, `tests.rs`

### 258. Update, Downgrade, Install and Use local, clicked in Settings, stop without a word until the person closes Settings

- State: fixed. After the check, the message that follows Reset all again holds back other dialogs.
- Review id: `ui-window-app-1`
- Benefit: the repair buttons on Settings > Service work while Settings is open, as `docs/DESIGN.md` 1190 and 1203 say.
- Why: Settings opens only from the step `ModalStep::OpenSettings` (`app/main_window.rs` 2867-2878). `run_modal_steps` has set `modal_running` (2779) and clears it only after the loop (3066), and `show_settings` (`app/main_window/settings.rs` 200-229) runs the whole dialog inside that step. A click on Update asks GitHub, the answer gives `Effect::ConfirmSetup`, and `app/main_window/update.rs` 305 queues `ModalStep::ConfirmSetup`. The next `Message::Deferred` calls `run_modal_steps`, which returns at once because `modal_running` is true. The status line stays on "Checking for updates…" (`core/captions/status.rs` 568), with no question and no Cancel. The same holds for `ExplainNoSetup`; for `Paired`, so that nothing happens after Switch; for `Opened` of `ShellPurpose::Setup`, so that Gozler does not close for a setup that it started; and for `Opened` with a failure of Open Services or of a link in Settings. It is a regression of 206f1e6f (2026-10-23): before it, a command opened Settings directly, with `modal_running` false. `fix_owner` (1456) exists only for these questions over Settings. The same regression is in the release v0.7.2.
- Fix:
  1. `ModalStep::belongs_to_settings(&self) -> bool`: true for `ConfirmSetup`, `ExplainNoSetup`, `Paired(..)`, and `Opened(ShellPurpose::Setup | ShellPurpose::Target(Surface::Settings, _), ..)`. `ShellPurpose::Target` already carries the surface, so nothing new has to be carried, against the finding's step 1.
  2. In the `OpenSettings` arm, `self.modal_running.set(false)` before `show_settings` and `set(true)` after it.
  3. `run_modal_steps` takes its next step from a new `fn next_modal_step(&self) -> Option<ModalStep>`. With `self.settings.open` empty, it takes the front step, as now. With Settings open, it returns `None` while the Settings dialog is disabled, because then a dialog or a message box is over it; otherwise it removes and returns the first step that `belongs_to_settings`.
  4. A step that waited for a dialog over Settings needs a wake. The finding's `SERVICE_TIMER` runs only on the pages Index, Service and Visibility (`app/settings.rs` 2300-2304), so it does not cover the others. Windows sends `WM_ENABLE` to Settings when the dialog over it ends: add `DialogMessage::Enabled` in `win/dialog.rs`, and let `SettingsDialog` answer it with `self.window.post_deferred()`.
  5. `app/main_window/drops.rs` 223 refuses drops with `modal_running`. Add `self.hwnd().is_enabled()`, because `modal_running` is now false while Settings is open.
  6. Window rule 13 (`docs/DESIGN.md` 506): "The steps run one at a time, so no dialog opens over another, except the questions and messages of a command given in Settings, which open over Settings."
  7. Extend the window test in `app/main_window/navigation_tests.rs`, which already queues steps and disables the window: with `settings.open` set, a queued `ExportFailed` stays, and `next_modal_step` returns the `ConfirmSetup` queued after it.
- Conditions: every other step must keep waiting. Its box is owned by the main window, and closing it would enable the main window under the open Settings dialog. `dropped.md`, `app-settings-3`, stays right for those steps. A setup that starts ends Settings through `quit_modal_loops`, as DESIGN 1203 says. No cost for each file or row.
- Files: `app/main_window.rs`, `app/main_window/drops.rs`, `app/settings.rs`, `win/dialog.rs`, `app/main_window/navigation_tests.rs`, `docs/DESIGN.md`

### 259. With Match case, a folder typed in another case (`-case -path c:\repo README`) finds nothing and says nothing

- State: fixed. `ResultSnapshot::missing_found` also lost its parameter `query`, which only the scope case used, so gozlerd's result_snapshots.rs changed too.
- Review id: `core-query-1`
- Benefit: Match case applies to the text searched for, and a folder is found however its name is typed, as everywhere in Windows.
- Why: `ResultRows::search` passes `query.scope_case()` to `resolve_scope` (query/rows.rs 1321), whose second half compares each name byte for byte (query/engine.rs 5087-5104). The client has already asked Windows, which finds the folder. One folder that the index does not hold answers no rows and no warning (docs/DESIGN.md 278), so the answer is empty with exit code 0. With several folders, the warning says that the folder "is not in the index", which is false.
  The same fault is in `-parent` and `parent:` (`Check::Parent` compares the stored path). The finding misses one place: `ancestor:c:\repo` with Match case, because the parser writes it as `Test::PathStart`.
  `--leave-out` already ignores case for this reason (engine.rs 429). The rule came with upstream goz's first release (f27589fe). Four tests pin it, no owner decision states it, and the help says only "Match case". AGENTS.md: "an early decision is not a contract". It is medium and not serious because it was deliberate.
- Fix: one rule, "a test that names a folder never matches case", with one owner, `Test::cased` (query/parse.rs).
  1. `Test::cased` returns `false` for the case when the inner test is `Test::Parent` or `Test::Folders`, whatever the query or a `Cased` around it says. `compile`, `CompiledQuery::new` and `MatchedParts::new` all read the case there. Take `Test::Parent` out of `reads_case`, so the parser does not wrap it.
  2. Add `Test::Folders` to `reads_scan_form` (engine.rs 1422) and remove its special case in `compile` (1451-1454). `Check::Folded` then folds the path for both. This is core-query-5.
  3. In the `Ancestor` arm of `bare_operand`, wrap the start of a plain folder in `Test::Cased { match_case: false, .. }`. A `parent:` or `ancestor:` value with `*` or `?` is a pattern and keeps following Match case.
  4. Remove the parameter `match_case` and the second half of `resolve_scope`, the field and the getter `scope_case`, and the parameter in query/rows.rs (1321, 1503, 1510, 1545, 1573-1578, 1656-1661, 1771, 1784) and query/rows/snapshot.rs 317. In `CompiledQuery::new` the local value stays as the query's own case. The scope clause in `with_links` (792-796) passes `false`.
  5. `Scan::finds_only_children_of` (4206) must also see a `Check::Parent` inside `Check::Folded`, and compare with `fold_accents` of the folder's path. Without this, `-case -parent` tests the whole volume. Give `CompiledClause` one method that returns the folded folder of a lone positive `parent:`; core-query-3 uses it too.
  6. Do core-query-2 in the same change.
  Tests: turn the last assertions of `the_case_switch_reaches_the_matcher_and_the_scope` (crates/gozler-daemon/src/server.rs 3041) and of the `parent:` test (engine.rs 6288) to the new rule, and the row `-case -path C:\Repo` in escompat/corpus.rs 701, which then prints the two testing.md files. Delete `a_case_sensitive_scope_takes_the_exact_names` (engine.rs 5370); core-query-2 has its replacement. `new_functions_map_onto_their_tests` expects the wrapped `ancestor:` tests; add one assertion that `case: ancestor:c:\repo` finds what is in `C:\repo`.
  Texts: the doc of `parse_query_with` (parse.rs 1362) and the docs of `resolve_scope` and `Read::resolve`; in docs/DESIGN.md, "Case and accents": "A folder that `-path`, `-parent`, `parent:` or `ancestor:` names is found whatever its case, also with Match case." Help of `-case`: "Match case; a folder's name after `-path` ignores it".
- Conditions: a typed path term such as `C:\repo\` stays text and follows Match case. Folding a full path cannot trip `expect("a full path ends with its name")`, because `push_without_accent` works within one path component (fold.rs, pinned by `a_path_folds_as_its_parts`). A search without Match case runs the same code as now. With Match case, `parent:` folds the path of each candidate that reaches it, and the scope folds nothing for each entry. No wire change.
- Files: crates/gozler-core/src/query/engine.rs, query/parse.rs, query/rows.rs, query/rows/snapshot.rs, escompat/corpus.rs, escompat/argv.rs, crates/gozler-daemon/src/server.rs, docs/DESIGN.md

### 260. `gozler report -all` searches only links and exits 0; unknown options that start with `-a` or `-o` exit 4 instead of 6

- State: fixed
- Review id: `core-edges-1`
- Benefit: a mistyped option is refused, instead of an answer that looks complete and is wrong.
- Why: in `escompat/argv.rs`, `parse_argv` (1066) sends every `-name` token to `match_switch` (1120), which tries the families after the exact names. `parse_attribute_switch` (1169) takes any name of `a` and attribute letters and never checks for a letter given twice. So `-all` is `a` + L + L, the reparse point letter, and becomes `attrib:L report`: links only, no warning, exit 0. A person or an agent types `-all` for `-n all`. `-offset`, `-output` and `-about` reach the families' `Refused`, which `apply_switch` (1290) turns into exit 4 with a text about sorts or attributes. The module comment (lines 10 to 15) and DESIGN.md 138 give the families only the tokens with `/`, and `ExitCode::UnknownSwitch` (6) is the code for an unknown option. No test uses the dash form.
- Fix:
  1. In the `-` branch of `parse_argv`, answer `EsFatal::unknown_switch(token)` for `None` and also for `Some(SwitchAction::Refused(_))`. The `/` branch does not change.
  2. In `parse_attribute_switch`, also return `NOT_ATTRIBUTES` when a letter is given twice. Each letter is one bit, so it is enough to compare the number of letters typed with the number of bits set, for `required` and for `excluded`.
  3. Say that `-ad` is the same as `/ad`, and that an unknown `-a...` or `-o...` option exits 6: in the module comment and in the "prefix families" item of DESIGN.md (138). In the help row of `/aLETTERS` (argv.rs 595 to 604) add only "`-ad` is the same as `/ad`".
  4. Tests: add `/all` to the refused list of `attribute_switches_become_attribute_functions_or_exit_4` (exit 4), `-a-d` gives `file:` there, and add `-all` and `-offset` to `unknown_dash_switch_is_exit_6_with_token`.
- Conditions: the dash form must stay, because `docs/JSON.md` 108 shows `-a-d`. `/ad`, `/a-d`, `/on`, `-ad` and `-on` keep their meaning; `/ab` keeps exit 4 and its text (`corpus.rs` 469). A dash name of different valid letters, such as `-archive`, is still accepted; that rest is the price of the dash form. `/ahh` now exits 4. Nothing runs for each entry.
- Files: `crates/gozler-core/src/escompat/argv.rs`, `docs/DESIGN.md`

### 261. `dm:30days..7days` also lists the files of the last 7 days

- State: fixed. The release note stands under "Fixed" of 0.6.5, which is not released yet.
- Review id: `core-search-3`
- Benefit: "between 30 and 7 days ago" can be asked, and the second value is no longer ignored.
- Why: `period` (query/dates.rs 270-274) gives every duration the end `start.now`, and the range branch of `date_range` (96-115) uses `before(p.end)` of the upper period. So any duration as the upper value means "until now": `30days..7days` equals `30days`, and `..7days` is every file changed until now. The reversed check compares the starts, so it accepts `30days..7days` and refuses `7days..30days`; it already reads both values as moments in the past. docs/DESIGN.md states the present rule in general form. The owner ruling in the same paragraph covers only comparisons, and it reads a duration as an age. No test has a duration as the upper value. Everything's documentation does not say. The group is medium and not serious because DESIGN.md documents the rule.
- Fix: in the range branch, `max: upper.map_or(i64::MAX, |p| if p.age { from(p.start) } else { before(p.end) })`, the same bound as `>=7days`. In docs/DESIGN.md: "A range `lower..upper` runs from the start of `lower` to the end of `upper`; a duration as `upper` ends it that long ago, so `30days..7days` is 30 to 7 days ago." Change the module comment of dates.rs (11) in the same way. In the help of `dm:` (query/parse.rs 840), name `30days..7days` among the ranges. One line in the notes of the next release. One test: `30days..7days` holds a date 10 days old and not one 1 day old.
- Conditions: calendar ranges, `7days..` and `7days..today` keep their result. `dc:`, `rc:` and `child-date-modified:` change with it. The window's date filter writes only ISO dates (crates/gozler-ui/src/core/query.rs 436-439), so it does not change.
- Files: crates/gozler-core/src/query/dates.rs, crates/gozler-core/src/query/parse.rs, docs/DESIGN.md, docs/WHATS-NEW.md

### 262. Reset all deletes the favorites and the saved renames, and its question does not say so

- State: fixed
- Review id: `ui-texts-1`
- Benefit: nobody loses a list that they made by hand because of a question that names only settings.
- Why: the question's text (`en.json` 586) names the search options, the filters, the columns and the panes. `reset_and_start_again` (`src/app/mod.rs` 366) deletes the whole `ui.json`, which also holds `WindowState::favorites` (`src/core/settings.rs` 1016) and `MultiRenameState::saved` (1186). No copy is kept. That Reset all starts as a new installation is settled (DESIGN.md 1252); only the text is wrong.
- Fix: `settings.reset_all_body`, first paragraph; the second stays:
  - en "This also deletes your favorites and saved renames, and resets the search options, the filters and the window's columns and panes. Gozler then opens again."
  - es "También elimina tus favoritos y cambios de nombre guardados, y restablece las opciones de búsqueda, los filtros y las columnas y los paneles de la ventana. Luego Gozler vuelve a abrirse."
  - nl "Dit verwijdert ook uw favorieten en opgeslagen naamwijzigingen, en herstelt de zoekopties, de filters en de kolommen en deelvensters van het venster. Gozler opent daarna opnieuw."
  - tr "Sık kullanılanlarınız ve kayıtlı adlandırmalarınız da silinir; arama seçenekleri, filtreler ile pencerenin sütunları ve bölmeleri sıfırlanır. Sonra Gozler yeniden açılır."
  - DESIGN.md 1252: "so the favorites and the saved renames are gone, and every setting, the match controls, ... are a new installation's".
- Conditions: texts only. Cancel stays the default.
- Files: `crates/gozler-ui/resources/{en,es,nl,tr}.json`, `docs/DESIGN.md`

### 263. The copy that Run first stopped does not go on when the first one ends; other waiting copies go before it

- State: fixed. The reordering moved into `Operations::move_waiting`, so that a test can reach it.
- Review id: `ops-queue-1`
- Benefit: Run first costs the running copy only the time of the chosen one, as DESIGN.md promises.
- Why: `Queue::move_waiting` (`queue.rs` 1433-1439) gives the waiting operations new numbers from 0. A running operation is not in `Operations::waiting` (2061) and keeps its number from `next_order`, which only grows. Example, one disk, two operations ended before: X runs (2), Y (3) and Z (4) wait. Run first on Z makes Z 0 and Y 1. X stops (`put_first`, `set_gates`). Z ends, and `schedule` drops its priority. X has `Rank::Queued(2)`, because `Part::displaced` is set only for a retry (1944-1949), and Y has `Rank::Queued(1)`, so `admission` starts Y. X stands half done for the whole of Y and every other copy that waited. DESIGN.md, "Device admission": "returns them automatically after the priority work ends". Any drag or Alt+Up of a waiting copy does the same to a running copy whose drive goes away for a moment, because it comes back with `place = run.order` (2551); so the fix of review-fixes item 25 is incomplete. With one earlier operation the numbers tie and the smaller id wins, which hides it.
- Fix: move the body between the lock and `schedule` into `Operations::move_waiting(&mut self, id, before) -> Result<(), OrderRefused>`, which `Queue::move_waiting` calls. In it, hand out the numbers that the waiting operations already have: read `order()` of each of `waiting()`, which is sorted, before the change, and give the i-th operation of the new sequence the i-th number. In the example Z gets 3 and Y 4, and X (2) goes on. Numbers stay unique, because `next_order` gives each once and a move only exchanges them.
  Test in the test module of `queue.rs`, with `queued`, `on`, `stop`, `end` and `admitted`: X runs with order 2, Y (3) and Z (4) wait on the same disk; `operations.move_waiting(Z, Some(X))`, schedule, stop X, Z is admitted, end Z, schedule: X runs and Y does not. In the same test, move Z before Y while X runs and check `waiting()`. No test calls `move_waiting` today. The test must not go through `Queue::move_waiting`, as the finding asks: that starts real workers for the fixtures' empty work.
- Conditions: once for each move. `waiting()` includes operations in `Phase::Away` and in `Phase::Preparing` with a `place`; set `place` for those, as now. Do it before ops-queue-5 and ops-queue-7.
- Files: `queue.rs`

### 264. After Cancel, the status bar counts skipped files as copied, and the wrong number stays

- State: fixed. `Progress::undone` holds the count of listed entries that are items.
- Review id: `ops-queue-2`
- Benefit: "Copy to D:\Backup cancelled after 500 items" and not 9,500.
- Why: `Tracked::cut_short` (`queue.rs` 2236-2257) makes the end that shows at the press: items less `progress.failures()`. That list holds only reasons with `is_failure`, so skipped files, and the files of which a move kept the source, count as completed. The full end subtracts every reason with `is_item` (`operation.rs` 824) and `progress.known()` (`queue.rs` 3393). The window takes its status line from the first end only (`last_ended`, gozler-ui `core/operations.rs` 286); the arm for the full end of a cancelled operation (326-330) leaves it. `cut_short` also subtracts failures that are no items, such as `CleanupFailed`.
- Fix: in `Progress` (`operation.rs`), an `AtomicU64` `undone`, which `Progress::list` raises when `entry.reason.is_item()`, with a getter. `cut_short` becomes: `completed = items.saturating_sub(progress.undone()).saturating_sub(progress.known())`, and no longer reads the failures. Test in `queue.rs`: a tracked copy whose `Progress` counted three items and listed two of them as `Skipped` gives `completed == 1` from `cut_short`.
- Conditions: one relaxed add for each listed row, beside a push into its list. A synchronization drops its skipped rows from its report (`is_of_synchronization`), so its first end can say less than its full end; its status text shows no count, so nothing changes there. After or with ops-copy-3, because `undone` assumes that every listed item was counted.
- Files: `operation.rs`, `queue.rs`

### 265. A delete that has failures says that fewer items were deleted than were

- State: fixed
- Review id: `ops-copy-3`
- Benefit: "Deleted 8 items" and "8 of 10" are true.
- Why: `Outcome::new` (`operation.rs` 824-832) computes `completed = items - failed`, for the reasons that `Reason::is_item` calls "counted as an item done". The documentation of `Running::items` says the same: "skipped and failed ones included". The copy (`list_entry`), the move by rename (`moves.rs` 133), Mirror's extras (`sync/windows.rs` 459), the batch rename and `not_in_work` count a failed entry. The delete does not: `list_failure` (`delete/walk.rs` 302) only lists it. Ten files, two open in another program: `items` 8, `failed` 2, `completed` 6. The status bar then says 6 items (`completion_line`, gozler-ui `core/file_operations.rs` 1431, 1468) and the Items column "6 of 8" (`item_counts`, `core/file_operations/page.rs` 2341). A retry adds its own wrong count (`again.rs` 359).
- Fix: count each failure where it is listed:
  1. `Walk::list_failure` in `delete/walk.rs`: `self.progress.add_items(1)` beside `progress.list`. All failures of the walk, and a retry's (`list_again`), go through it.
  2. `delete_late` in `delete/walk.rs` (113-116) lists its failures directly with `progress.list`, which the finding missed: add `deleting.progress.add_items(received.failures.len() as u64)`, as the line above it does for the missing ones.
  3. `Walk::list_lost` in `copy.rs`: `self.copying.progress.pass(file.size)`, as `list_entry` does. Its caller has taken the file's bytes back already.
  4. `run` in `queue.rs` (4174): `progress.add_items(1)` for each entry that `delete_emptied` returns, because that walk counts into a `Progress` of its own.
  Test: delete two files of which the test holds one open without sharing; the outcome has `completed == 1`.
- Conditions: only a failed entry pays, with one atomic add. While a delete runs, its count then includes failed items, as a copy's does and as `Running::items` says. The administrator's process copies the count and needs no change. Do it before or with ops-queue-2, which gives the end at the press the same rule.
- Files: `delete/walk.rs`, `copy.rs`, `queue.rs`, `tests.rs`

### 266. Mirror keeps all extra files and does not say so when a source folder cannot be read, or when two names differ only in capitals

- State: fixed. `keeps_extras` is true only when there was an entry to delete, so one condition replaces the two.
- Review id: `ops-rest-2`
- Benefit: the result says that the extras stayed, so the person does not take the destination for an exact copy.
- Why: `Roots::differences` (`src/sync/windows.rs` 857, 900) gives no extra the action `Delete` when a source node has `Contents::HidesFiles`. `Review::deletes()` is then false, and `delete_extras` (`src/queue.rs` 4398-4402) lists `Reason::ExtrasKept` only for `keeps_for_conflicts()`, which asks for a `Conflict` (`src/sync/windows.rs` 199-203). An unreadable folder has the action `Unreadable`. So Mirror from the Copy dialog lists only the folder that could not be read. For a conflict and for a failed copy the same result does list the row. No text in DESIGN.md gives the silence as intended; 2527-2541 only say that nothing is deleted. The preview of the Synchronize dialog is right already: its hint is then "Extra files stay." (`sync.ready`).
- Fix: One decision after the loop of `differences`, which has that pass for conflicts already:
  - In the loop, an entry that only the destination has becomes `Delete` and goes to `extras` when `self.mirror && node.is_compared() && !is_hidden`, without `keeps_extras`.
  - After the loop: `let keeps = hides_files || <an entry is a Conflict>`, and `let keeps_extras = keeps && !extras.is_empty()`. When `keeps`, clear `extras` and turn each `Delete` into `Keep`, as the present pass does.
  - Put `keeps_extras: bool` in `Differences` and `Review` ("Mirror would delete entries and leaves them all, because the source holds something that has no copy there"). `delete_extras` lists `extras_kept()` when it is set. Delete `keeps_for_conflicts`. `Comparison::has_conflicts` stays, the dialog's hint uses it.
  - Tests: `a_mirror_keeps_what_an_unreadable_source_could_hold` (`src/tests.rs` 780) expects the row `(folder-out, ExtrasKept)` after the failed folder. `a_synchronization_leaves_out_names_that_differ_only_in_capitals` (839) expects `(out, ExtrasKept)` after its three rows.
  - `docs/DESIGN.md` 2530 ("Mirror deletes nothing at all") and 2539-2540 ("Mirror then deletes nothing"): add "and the result lists that (`Reason::ExtrasKept`)".
- Conditions: no row without an extra that Mirror would delete, none for Windows' own folders, and none for an entry that stays for a reason of its own (below an unreadable folder, or not compared). The text "The extra files stay, because some files couldn't be copied." fits and is in all four languages. No file system call is added.
- Files: src/sync/windows.rs, src/queue.rs, src/tests.rs, docs/DESIGN.md

### 267. Two files that differ only in bytes that cannot be read show "No differences found"

- State: fixed. The note comes first after the count, because it qualifies "No differences found".
- Review id: `ui-docs-app-2`
- Note on the group: wrong and looks right, but such files are rare
- Benefit: the window says when its answer is not complete.
- Why: `decode_piece` maps each unreadable byte to the same U+FFFD, and `match_lines` compares decoded lines. `detect_whole` helps only
  when the first 64 KB are ASCII. Two UTF-8 logs that hold one valid letter early and the bytes E9 and E8 later compare as equal. So do a
  form feed and a vertical tab, because `read_text` replaces both. `compare_files` computes `identical` from the bytes, but the window
  uses it only for the first message. DESIGN.md lists line ends, case and spaces as what "No differences found" can hide, not this.
- Fix: `Text` gets `unreadable: bool`, "the text shows � where the file holds something else", set in `read_text` as
  `!editable && lines.iter().any(|line| line.contains('\u{FFFD}'))` after the replacement. The `!editable` part is the correction: a
  faithful file that really holds U+FFFD, as this repository's sources do, must not get a false note. `show_status`
  (`src/app/compare.rs`) adds `Note::Unreadable` when both texts are `unreadable`, also when other differences show: "Characters that
  can't be read show as � and count as equal. Select Binary to compare every byte." Four languages, and the "Encodings" paragraph of
  DESIGN.md. No new test: the flag is one expression.
- Conditions: the scan runs on the worker once for each comparison. A file over `EDIT_LIMIT` is never `editable`, so a large pair with real
  U+FFFD gets the note without need; that is harmless.
- Files: src/core/compare.rs, src/core/compare_window.rs, src/app/compare.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 268. After two new lines or a paste beside an empty row, the caret jumps to another line, and typing goes there

- State: fixed
- Review id: `ui-docs-app-4`
- Benefit: the person can type or paste several lines next to a difference without the caret moving under them.
- Why: `on_outcome`, `Realigned`, calls `capture_place` before the session takes the new rows. `capture_place` reads the control's row of
  now and looks it up in `showing.view().rows`, the rows from before the edit. I traced the example: left L0, L1; right L0, R, L1. The old rows are
  (0,0), (none,1), (1,2). `Enter` twice at the end of L0 gives the control L0, "", "", empty row, L1, with the caret in row 2. The pane
  holds Line 0, Line 1, Line 2, Gap, Line 3, so the caret is on line 2. The old row 2 holds line 1, so `place_row` finds line 1 in the new rows,
  which is the first new line, one row too high. One `Enter` lands on the old empty row, whose line is `None`, and works only through
  the fallback to the row number. Typing two lines quickly beside a difference is normal use of edit mode.
- Fix: `Pane::line(&self, row: usize) -> Option<usize>` in `core/compare.rs`, and
  `Session::line_at(&self, side: Side, row: usize) -> Option<u64>`: the pane's answer while `panes` is `Some`, else
  `showing.view.rows.rows.get(row)?.line(side)`. `capture_place` calls `line_at`. One test: with the two files above, edit mode on and two
  line ends typed at the end of L0, `line_at(Side::Left, 2)` is `Some(2)`.
- Conditions: `line_at` returns the pane's `None` for an empty row and must not then ask the old rows. The panes live until
  `present`, so they are there when `capture_place` runs. After Undo and the copies they are gone, and the answer is as today. Swap sides also
  calls `capture_place`, with fresh rows, where both answers are the same.
- Files: src/core/compare.rs, src/core/compare_window/session.rs, src/app/compare.rs

### 269. Text copied from a compare window has blank lines that the file does not have

- State: fixed
- Review id: `ui-docs-app-5`
- Benefit: a block copied from one side pastes as it is in the file.
- Why: an empty row that faces the other file's line is an empty paragraph of the RichEdit. `C::Copy` publishes
  `RichText::selected_text`, the control's text with CR LF for each CR. So each such row in the selection becomes a blank line. The title
  bar and DESIGN.md ("copies the selection as text") do not say so. What Total Commander does is unknown here; blank lines that no file
  holds are wrong whatever it does.
- Fix: a function in `core/compare.rs` that goes over `text.split_inclusive('\n')` with the row numbers from the selection's first row on
  and leaves out each piece that is empty but for its line end and whose row has no line (`Session::line_at` of ui-docs-app-4 is `None`).
  The rule "leave out the row together with its own line end" matters: dropping paragraphs and joining the rest would also take the line
  end of the line above. In `C::Copy`, apply it when the focused control is a side; when nothing is left, copy nothing, so the clipboard
  keeps what it had. One test: rows L0, empty row, L1 give "L0\r\nL1", and a real blank line stays. DESIGN.md, "Selecting and Copy":
  "without the empty rows that face the other file's lines".
- Conditions: after ui-docs-app-4. A fold's row still copies as its text, because it is not empty. The two-line list and the boxes copy as now.
  Cost: one pass over the selected text, which `selected_text` already makes. `Ctrl+X` is not a command of the window; the
  RichEdit handles it itself and is unchanged.
- Files: src/core/compare.rs, src/app/compare.rs, docs/DESIGN.md

### 270. F2, the next word that differs, can hold every window of Gozler while it looks for one

- State: fixed. `ShownRows::with_marked` sets the lists after `cut`.
- Review id: `ui-docs-app-17`
- Note on the group: the owner's rule "the window never lags"; the length of the wait is suspected, not measured
- Benefit: `F2` answers at once in every file.
- Why: `go_to_mark` (`src/app/compare.rs`) walks row by row on the window's thread until `marks_of` gives a mark on the caret's side. For
  each row that differs and has a line there, `row_marks` splits both lines into words and matches them. When the right side only adds text to each
  line, the left side has no marks. The walk then matches every row to the end, up to `SHOWN_LIMIT` = 200,000, finds nothing, and does it again
  at the next press. `MARKS_LIMIT` (600,000) does not stop such a file, with one mark for each row. In Hex the walk is short: two rows with bytes
  on both sides that differ have marks on both, but for the row where the shorter file ends. Issue #160 made the walk cheaper and did not bound it.
- Fix: the worker already computes the marks of every row in `render_rows` (`src/app/work/compare.rs`). It collects for each side the
  indexes of the rows whose marks are not empty, after the `MARKS_LIMIT` check, and stores them in `ShownRows` as `marked: [Vec<u32>; 2]`, after `cut`.
  `ShownRows::swapped` swaps the two lists. `ShownRows::next_marked(side, row, forward) -> Option<usize>` is a `partition_point`, as
  `next_difference` is. `go_to_mark` computes the marks of the caret's row and, when none is left there, of the row that `next_marked` gives.
  One test: `next_marked` at both ends and after `swapped`.
- Conditions: `F2` runs only on fresh rows, so the lists match them. At most 1.6 MB for 200,000 rows that differ. `marks_of` keeps its own check
  that the row differs, because the caret's row can be any row. When it is not done now, AGENTS.md wants it in issue #160.
- Files: src/core/compare.rs, src/app/work/compare.rs, src/app/compare.rs

### 271. After Start! or Undo, Multi-Rename numbers a new name that is free, or shows a name as free that is in use

- State: fixed. The check for a further `\` in an old name is left out, because such a rest is never among the names.
- Review id: `ui-layout-core-1`
- Benefit: a second round of renames in the same dialog gives the names that the person asked for, and the preview tells the truth.
- Why: `MultiRename.known` (`src/app/main_window/multi_rename.rs:266`) holds the names of the panel's folder. `prepare_paths` (`src/app/work/operations.rs:273-279`) builds it once, and nothing writes it later. `batch_ended` (`:1403-1467`) takes the renamed rows out of the list and then calls `update`, which numbers against the old names. In `number` (`src/core/multi_rename.rs:862-868`) a name counts as free only when a row of the list gives it up. The row of a renamed file has left the list, so its old name stays "in use". Example in a folder panel with `a.txt` and `b.txt`: rename `a` to `c`, then `b` to `a`. The preview shows `a (2).txt`, that name goes to the engine, and the file gets it although `a.txt` is free. The other direction: a new name equal to `c.txt` shows as free, and the engine then numbers it. No later correction exists; the dialog is modal and never reads the panel again. DESIGN.md (Multi-Rename, Numbering) promises that the two never number differently.
- Fix:
  1. Move `known` from `MultiRename` into `Shown`, as `Option<Arc<Known>>`; `update` clones it from there. Derive `Clone` for `Known`.
  2. Add `Known::renamed(&mut self, renamed: &[Renamed])` in `src/core/multi_rename.rs`. For a path, fold its units (`units`, `fold`) and take what follows `folder` and a `\`; a path outside the folder gives nothing. First, for each `from` whose rest has no further `\`, remove that rest. Then, for each `to`, insert the rest up to its first `\`. The second rule also adds a folder that the batch created, such as `sub` for `sub\a.txt`. All removals come before all insertions, so a swap stays right.
  3. In `batch_ended`, call it through `Arc::make_mut` with `renamed`, for `Renames::Rows` and `Renames::Back` alike, before `self.update(dialog)`.
  4. One test in `core::multi_rename`: names `a.txt`, `b.txt`; after `a.txt` became `c.txt`, a rule that gives `a.txt` gets it unnumbered, and a rule that gives `c.txt` is numbered. It watches a preview made from the names of before the batch.
- Conditions: work on UTF-16 units, not on `Path`, so the test also runs on Ubuntu. The engine reports each path in the spelling that the dialog sent (`Moved.from` is `entry.original`), so the folder comparison holds. Cost: two folded paths for each renamed entry, once for each batch, beside the path copies that `batch_ended` already makes. An Undo can hold a batch of another folder; the folder comparison leaves it out. No document changes.
- Files: `src/core/multi_rename.rs`, `src/app/main_window/multi_rename.rs`

### 272. A file that denies you all access disappears from a folder panel when it changes, although it is still there

- State: fixed. Only file-not-found and path-not-found count as gone, also after the second read, so a share that stops answering keeps its rows After the check, a changed file that Windows names by its short name has the folder read again, so it gets no second row.
- Review id: `ui-win-1`
- Benefit: a panel never hides a file that exists.
- Why: `stat` (win/folder/work.rs 317) opens the changed name with `open_entry(.., Access::Inspect, ..).ok()?`, and `changes` (342) turns every `None` into `FolderChange::Gone`. `Rows::merge` (core/panel/rows.rs) then removes the row. `gozler-winfs/src/entry.rs` 88-93 says that `CreateFileW` is refused for a file whose own permissions grant nothing, because it always asks for `SYNCHRONIZE`. The listing needs no open, so the row was there before. A file that Windows holds without sharing, such as `C:\pagefile.sys`, fails the same way with ERROR_SHARING_VIOLATION. The row stays away until the panel is read again.
- Fix: `stat` returns one of three outcomes: the entry, gone, or unknown.
  1. The open, `attribute_tag` and `stat` succeed: the entry, as now.
  2. The open fails with ERROR_FILE_NOT_FOUND or ERROR_PATH_NOT_FOUND: gone.
  3. Any other failure: read the name with `std::fs::symlink_metadata` on the `verbatim` path. For ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION the standard library then reads the folder's own record of the file (`FindFirstFileExW`), and app/work/shell.rs already relies on that. Build the `Entry` from `MetadataExt` (`file_attributes`, `file_size`, `last_write_time`, `creation_time`), with `linked(file_type().is_symlink())`, which tests the same name-surrogate bit as `is_link_tag`. `NotFound` here means gone; any other error means unknown.
  In `changes`: unknown reports nothing for `Added` and `Modified`, so the row keeps what it showed. For `RenamedTo`, unknown reports `Gone(from)`, because the old name is certainly gone.
  Test in win/folder/work.rs: a file in a temporary folder after `icacls <file> /inheritance:r`, as `a_file_that_grants_nothing_is_deleted` in gozler-fileops does it; `stat` gives the entry with its size. It watches that a file without access is reported as gone.
- Conditions: no extra call for a name that opens. The author's ERROR_DELETE_PENDING needs no case: `CreateFileW` reports a delete that waits as ERROR_ACCESS_DENIED, step 3 then either finds the name or not, and Windows sends `Removed` when the name goes. The long name for a name with `~` stays for entries that open. ui-win-10 changes the constants of the same file.
- Files: win/folder/work.rs

### 273. After Alt+Left, a tab key or a mouse side button in a panel's search box, the keyboard does nothing

- State: fixed. Also covers a folder of more than 1,000 entries: its rows are worked out on a thread, and app/main_window.rs did not call left_search when that answer ended the search, so it does now.
- Review id: `ui-panels-app-1`
- Benefit: after leaving a panel's search with a key, the arrow keys and `Enter` work at once.
- Why: `Ctrl+F` gives the focus to the panel's search box (app/main_window/panels.rs 1602). `Alt+Left`, `Ctrl+Tab`, `Ctrl+W`, `Ctrl+T` and the mouse's side buttons work there and only start a reading (app/main_window/tabs.rs 177-256); none moves the focus. When the folder shows, `show_read` calls `left_search` (1306), and `prepare_panel` hides the search box (633) through `place_children`, which uses `SWP_HIDEWINDOW` and moves no focus. `fit_rows` (577) covers the same case only for the filter's box, `reconcile_focus` runs only for effects that a reading does not have, and the check in `Message::Activate` helps only after a switch to another program. The code says the effect itself: "a hidden control would keep the focus but take no key" (app/main_window.rs 1241). `Esc` and `Backspace` are right, because they focus the list first. A letter typed into the hidden box also stays there for the next search, because `set_typed_search` ignores a panel without a search. A second way to the same state: `Enter` on a folder result, then `Ctrl+F` before the folder opened, because `enter_search` returns at once for a panel that still searches.
- Fix: at the start of `Panels::left_search` (app/main_window/panels.rs 1030): `let c = self.panel(side); if Hwnd::focused().is_some_and(|focused| focused == c.search.hwnd() || focused == c.look_in.hwnd()) { c.list.hwnd().focus(); }`, with the comment "A hidden box would keep the focus but take no key." Add the case to app/main_window/navigation_tests.rs, which has a search panel in a real window: focus the panel's search box, call `go_way(Back)`, wait until the panel lists its folder, and assert that its list has the focus.
- Conditions: both callers (1306 and 2870) hold no borrow of the model there. The focus moves only when one of these two controls has it, so a person in the other panel or on the File operations page keeps it. No cost for each entry.
- Files: app/main_window/panels.rs, app/main_window/navigation_tests.rs

### 274. Failures grouped by Folder highlights a folder with 3 files while 5 files show, and after a click the other 2 cannot be reached

- State: fixed. As written, with a new test
- Review id: `ui-ops-core-1`
- Benefit: every failed file stays reachable, and the highlighted group is the one whose files show.
- Why: `Tree::add_folders` (`ui/core/file_operations/failed.rs` 678) puts files that stand directly in the operation's folder under no group. `Tree::of` (629) adds "All items" only over more than one top group. One operation with 2 files in its own folder and 3 in `X` has the one group "X (3)". `is_selected` (989) lets it stand for all, so it is highlighted beside 5 files. One plain click on it is enough: `ListNotify::Clicked` on the groups calls `follow_selected` (`ui/app/file_operations/page.rs` 2260), which sends `Change::Groups([X])`, and 3 files show. No group leads back. DESIGN 2309, "All items is a group only over several others", did not foresee files without a group.
- Fix: In `Tree::of`, replace the count of top groups by `if tree.groups.first().is_some_and(|first| first.count() < tree.order.len())`. The first group is always a top one, so this is true for several top groups, as now, and for one that does not hold every file. Correct the doc comment of `Key::All` ("Its group shows only when no single group holds every file") and the sentence in `docs/DESIGN.md` 2309: "All items is a group only when no other group holds all the files." Test in `page/tests.rs`: folder `C:\f`, files `C:\f\a` and `C:\f\X\b`, grouped by folder, gives "All items" 2 and "X" 1.
- Conditions: files of the own folder alone still give no group. One group with every file still gets no "All items". No cost for each file.
- Files: ui/core/file_operations/failed.rs, ui/core/file_operations/page/tests.rs, docs/DESIGN.md

### 275. A path that Gozler's own Copy path put on the clipboard is refused by the path box and by the Copy, Move and Synchronize boxes

- State: fixed
- Review id: `dup-1`
- Benefit: a path copied with Copy path, or with File Explorer's Copy as path, can be pasted wherever Gozler asks for a path.
- Why: Copy path writes each path in double quotes (`docs/DESIGN.md` 1034). `box_path` (`app/compare.rs` 441) and `listed_paths` (`core/panel/selecting.rs` 303) drop them. `typed_path` (`core/panel.rs` 1903) only trims, so `absolute` (`crates/gozler-core/src/winpath.rs` 36) finds no root in `"D:\My photos"` and joins it to the panel's folder; the panel then says that it cannot open that path. `typed::destination` (`core/typed.rs` 59) gives the text to `checked`, which refuses `"` as a character that no name holds. Both are normal uses of the command. The rule in DESIGN 1941 that `"` is refused "also when it was pasted" is about a character in a name, and is not an owner ruling.
- Fix: in `core/typed.rs`: `pub(crate) fn unquoted(text: &str) -> &str`, which drops one pair of `"` around the text, does not trim, and returns any other text as it is.
  1. `box_path` keeps its name and its trim, because five places call it, and its body becomes `unquoted(text.trim())`.
  2. `listed_paths`: `.map(|line| unquoted(line.trim_end()))`.
  3. `typed_path` and `destination`: `let typed = unquoted(typed.trim());` BEFORE the test for an empty text, so `""` counts as empty.
  4. `root` (`app/main_window/synchronize.rs` 245): unquote the text before the tests for `\\?\` and for the known folder, so a quoted known folder whose name ends in a dot is still taken as it is. `enable` (213) reads `filled` through the same function, so Compare is not enabled for `""`, where it would do nothing.
  5. `docs/DESIGN.md`: in "The path box" (1569) and in "Names the person types" (1941) add: "Double quotes around the whole path, as Copy path writes them, are dropped."
  6. Tests: one case in `a_typed_path_is_a_full_path` (`core/panel.rs` 5246), and one in the tests of `typed::destination`: a quoted path of one entry that ends in the entry's own name.
- Conditions: no name on Windows holds `"`, so no path is lost; a quote inside the path stays refused, as in New folder and Rename. `listed_paths` must keep the spaces at the start of a line, so the shared function does not trim. Do it after ui-panel-core-8, which rewrites the first lines of `destination`: the quotes go first, then the known folder is looked for. About 6 lines more.
- Files: `core/typed.rs`, `core/panel.rs`, `core/panel/selecting.rs`, `app/compare.rs`, `app/main_window/synchronize.rs`, `docs/DESIGN.md`

### 276. One disk that does not answer keeps the whole service from starting, and later stops the search for new volumes

- State: fixed. A volume enters the static list only when its 20 s ran out, not when it is asked, because two listings at one time would otherwise show a healthy volume as unanswered. After the check, a drive that does not answer shows as indexing, so a search says that results may be missing. While it hangs, Settings can show the drives without their names.
- Review id: `daemon-3`
- Benefit: every healthy drive is searchable while one drive hangs or wakes up.
- Why: `start_engine` (run.rs 18-26) lists the volumes before the pipe opens, and `enumerate_volumes` (gozler-winfs/src/volume.rs 69-137) asks them one after the other with `GetVolumeInformationW`, also removable ones. The doc of `Fleet::discover` (supervisor.rs 726) says that a sick device can block that query. While it blocks, service.rs 380-398 reports StartPending, which accepts no Stop, and gozler finds no pipe. Later `discover` returns early while the last listing runs (733-734), so no new drive is found. It breaks "Nothing stops the rest".
- Fix: only in `enumerate_volumes`. Collect the GUID paths first, which asks only the mount manager. Then classify each volume on a thread of its own, all at once, and wait at most 20 s for all of them (`tail.rs` 102 gives a disk's spin-up up to about 15 s). A volume that did not answer is listed with `is_fixed: true`, `mounts: None` and `filesystem: None`. `indexed_filesystem` then skips it and logs "its drive letter or mount folder could not be read", `reconcile` and `moved` already keep an indexed volume that is listed like this, and the next scan asks again. A static set of the GUID paths whose thread has not returned keeps it to one waiting thread for each volume: such a volume is listed as unanswered at once. Put the wait in a function that takes the question as an argument, and test that one volume that never answers leaves the other's answer. Say it in DESIGN.md "Index coherence" and in the doc of `discover`.
- Conditions: the author's step 2, a service that starts with no volumes, is a regression: until the first listing, `-path C:\` would exit 4 ("on no indexed volume"), an empty volume set reads as complete (`all_volumes_live`, server.rs 1162), and the window would show no drives. It needs a new state in every reply. With the time limit in the listing, the start waits at most 20 s once, and nothing in the server changes. `disks::read_all` uses the same listing and gains too. About 40 lines.
- Files: crates/gozler-winfs/src/volume.rs, crates/gozler-daemon/src/supervisor.rs (doc), docs/DESIGN.md

### 277. One folder that cannot be read keeps a whole ReFS volume out of the search

- State: fixed. No new field in `BuiltIndex`: its method `metadata_pending()` reads the flag that the index already keeps, `VolumeIndex::folder_sizes_at_least()`. After the check, a disk that stopped answering for a while fails the build, so that it is tried again.
- Review id: `daemon-4`
- Benefit: a Dev Drive with one damaged folder stays searchable, and the search says that something is missing.
- Why: `walk_folders` (gozler-core index/settle.rs 290-304) ends at the first folder that fails, `build_index` (bootstrap.rs 372-386) passes that on, `rescan` marks the volume Failed (tail.rs 725), and each of the 3 revivals starts again from the root. DESIGN.md settles only the tail's listing. The global owner ruling "one unreadable item must never hide every item that was read" decides it.
- Fix:
  1. `walk_folders` goes on after a failure and tries each failed folder once more when all others are listed, so a read that the supervisor cancelled or a busy disk does not lose a folder. `Walk::Complete` carries the folders that failed twice (`Vec<WalkFailed<_>>`). The number of parameters stays four.
  2. `settle_batch` returns the first of them as `WalkFailed`, so the tail rescans as now (test `a_folder_that_cannot_be_listed_fails_the_settle` stays).
  3. `build_index` fails only when the root is among them. Otherwise it logs their number, not their names (DESIGN.md: "The service log names no folder"), and the build counts as partly read: `BuiltIndex` gets a field for it, set for a stopped layout pass or a failed folder, which `metadata_pending()` returns, and `record_size_pass_stopped` runs for both.
  4. No new count in the index, the wire or `--status`: the flag of core-index-3 already gives the warning, exit 2 and the status note.
  5. Tests: a walk with one failing folder keeps the others and names it; a folder that fails once and then answers is listed.
- Conditions: do it only after or with core-index-3. Without the flag, the volume would read as complete, and Synchronize could take the missing folders for deleted ones: `TreePages` refuses only while the flag is set (query/tree.rs 73). A page listed before the failure is listed again; `insert_listed` accepts that.
- Files: crates/gozler-core/src/index/settle.rs, crates/gozler-daemon/src/bootstrap.rs, crates/gozler-daemon/src/volume_state.rs (tests), docs/DESIGN.md

### 278. A delete opens the subfolders of a folder one after another, on the thread that lists it; on a server the other workers can run out of work, and Cancel and Pause do not act within a page

- State: fixed. But the two deletes of about 2,000 folders that the item asks to time were not run, because this work runs no program.
- Review id: `ops-copy-5`
- Benefit: a delete of a wide tree on a share uses all its workers, an unlimited number of open handles goes away, and the walk has the copy's form.
- Why: `list` (`delete/walk.rs` 397) calls `subfolder` (431-479) in its entry closure. That opens the subfolder and reads its tag, one or two round trips on a share for each, all on one thread, and queues it with its open handle. The copy had this form and was changed (DESIGN.md, Copy, step 1). Each waiting subfolder of the delete holds an open handle, so 100,000 subfolders are 100,000 handles. The closure also does not read `cancel` (only `list` does, between pages of 64 KiB with several hundred entries), so after Cancel each remaining subfolder of the page is still opened. The slowdown is not measured, and it is smaller than the copy's was: the copy also created or listed the destination folder there. It is largest for many folders with few files, where the lister's 1 to 2 round trips for each folder stand against about 7 that the other workers share.
- Fix: as `copy.rs` does (`Work::Subfolder`, 892 and 1220-1231): add `Work::Subfolder(Arc<Folder>, FolderEntry)`. The closure of `list` starts with `if self.cancelled() { return; }`, and for a folder does `folder.hold()` and pushes the item. `work` does for it: `if !self.cancelled() { self.subfolder(&parent, listed, &mut page) }`, then always `self.release(parent)`. `subfolder` ends with `self.list(folder, page)` instead of a push, so a folder's handle opens only when it is listed. Say in DESIGN.md (Delete, step 1) that the worker that takes a subfolder opens and lists it.
- Conditions: the same calls for each folder, none for a file. A folder still goes only after all in it, because the item holds its parent. After a cancel a `Role::Whole` parent is not deleted (`stop` is `cancel`). The memory holds a name for each waiting folder instead of a handle. Time one delete of about 2,000 small folders on a simulated or real share, and one on the local SSD, before and after; if the share shows no gain, keep only the first line of the closure (ops-copy-6). Do it together with ops-copy-11.
- Files: `delete/walk.rs`, `docs/DESIGN.md`

## Small

### 279. After another program changes a file, a Hex comparison shows the new bytes with the old marks

- State: fixed. `rebuild_hex` went, because with the stamps it only forwarded seven values; `run` calls `open_both` and `hex_view`.
- Review id: `ui-docs-app-3`
- Note on the group: it needs a file that changes while its Hex comparison is open, and then an option, a theme or a language change, or Find
- Benefit: a Hex comparison never mixes two versions of a file.
- Why: `align_if_needed` sends `AlignInput::Hex { paths, sizes, found }`; `rebuild_hex` opens the paths again and `hex_view` reads the
  rows, but takes `differs` and the count from the old `found`. A row whose new bytes differ shows without marks. `search` reads the files
  again in the same way. Neither compares a stamp, although `Showing.stamps` holds them and Save uses them. The Viewer checks this for
  Copy and Find (`Reading::changed`), so the rule is already the product's.
- Fix: `AlignInput::Hex` and `Searched::Hex` also carry `stamps: [Option<Stamp>; 2]`, from `Showing.stamps`, which Swap sides
  already swaps. `open_both` takes them and fails for a file where `Some(stamp(&file.metadata()?))` is not its stamp. `ReadFailure` becomes the side and
  `enum Unread { Changed, Failed(io::Error) }`, which `Outcome::Failed` and `Found::Failed` carry. `Notice` gets
  `Changed { name }`. New text: "{0} changed since it was compared. Select Compare to read it again.", in the status bar for the rows and in the
  message box for Find. `Session::failed` already keeps the rows and puts the options back. DESIGN.md: "When a file can no longer be read
  for that, or changed since, the rows stay as they were", and the "Find" paragraph. One test in `src/app/work/compare.rs` is not needed: the check is one comparison.
- Conditions: one metadata call for each opened file, on the worker. In Hex, `Showing.stamps` is always `Some`, because only a save sets
  `None` and Hex cannot save. Do not keep the stamps in `HexFound`: Swap sides does not swap it. Do it with ui-docs-app-15 and -19, which change the same functions.
- Files: src/core/compare_window/session.rs, src/app/work/compare.rs, src/app/compare.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 280. Esc in a Viewer that waits for a slow disk leaves an empty window and can lose the place

- State: fixed. `reopening` also says `end` while the move to the file's end waits without rows, because a Reload at the end would otherwise go back to the start after Esc and Retry.
- Review id: `ui-docs-app-6`
- Benefit: after `Esc` the window says what happened, and Retry goes on at the same place.
- Why: `show_from` and `jump_as` (`src/core/viewer_window.rs`) clear the rows before the block is read. `Esc` runs `cancel_read`
  (`src/app/viewer.rs`), and `Document::cancel` sets `Idle`. The document stays, so `Shown::File` gives no message and no Retry, and the
  area is empty. After `jump_as`, `after` is `End`, so `end_shown` is true for `Idle` and the status bar says "Top" or "End". The next key runs
  `resume`, which shows from `top`: after a Reload that is the file's start, because `reopen` sets only the jump's offset. In Hex after a
  switch from Text it is the text offset, so the rows are not on multiples of 16, and `previous_line` (`checked_sub(16)`) never reaches
  0. It needs a block that is not among the 16 kept ones, so mostly a Reload or `PgDn` on a slow share.
- Fix: `Document::has_page(&self) -> bool`: `self.settled() || !self.rows.is_empty()`. The `settled()` part is needed: a complete page of an
  empty file has no rows, and `Esc` during a Find there must not show "Cancelled". In `cancel_read`, when the document has no page, call
  `remember_place()` first, while the task still holds the jump's offset, and then set `Shown::Cancelled` in place of `document.cancel()`.
  The message "Cancelled" with Retry exists, and Retry and `F2` run `read_file`, which takes `resume` with the place, the mode and the
  encoding. DESIGN.md, "The Viewer": `Esc` while no row of the page is there yet says "Cancelled" with Retry, which shows that place. One test:
  a jump that waits has no page and `reopening` keeps its offset; an empty file has one.
- Conditions: a page that still shows rows (a drag of the scroll box, `End`, a Reload that has not opened) stays as now. `asked` and `opening`
  are already cleared there.
- Files: src/core/viewer_window.rs, src/app/viewer.rs, docs/DESIGN.md

### 281. Hex, Text or an encoding chosen while the scroll box's jump waits goes back to the old place

- State: fixed. Its test case shares one test with item 282.
- Review id: `ui-docs-app-7`
- Benefit: the place that the person dragged to counts for the next command too.
- Why: `jump` sets only `Task::Jump { offset }` and leaves `top`. `set_mode` and `choose_encoding` call `jump_as(.., self.top.line)`, which
  replaces the task, so the dragged place is gone. `reopening` already prefers the offset of a jump that waits, so the rule exists and
  two of its three users miss it.
- Fix: a private `fn offset(&self) -> u64` with the match of `reopening` (`Task::Jump { offset } => offset, _ => self.top.line`).
  `reopening`, `set_mode` and `choose_encoding` call it, the last two as the argument of `jump_as`. The name `place` is taken by the status bar. One test case: a jump that waits, then `set_mode(Hex)`, shows the row of the offset.
- Conditions: with no jump that waits, nothing changes. `reopen` calls `choose_encoding` on a new document, whose task is a page.
- Files: src/core/viewer_window.rs

### 282. Find selects a match, but the page moves away from it

- State: fixed
- Review id: `ui-docs-app-8`
- Benefit: a match that Find found is on the screen.
- Why: `show_found` leaves the page alone when the match's row is in `self.rows`. While `Task::Jump` or `Task::Up` waits for a block, `rows`
  are those of the page before. `Reader::request` drops a block read while a Find is pending, and a Find replaces a block read that waits
  (`can_copy_or_find`). So: drag the scroll box on a slow share, press `F3` before the block comes. `find_in` starts at `top`, the old page,
  the match is in the old rows, and `go_on` then continues the jump. The selection is off the screen.
- Fix: in both arms of `show_found`, the page shows the match only when no move waits:
  `let moves = matches!(self.task, Task::Up { .. } | Task::Jump { .. });` once at the top, after `end_caret_move`, and
  `if moves || !self.rows.iter().any(..)`. `show_from` and the new `Task::Jump` replace the task that waits. One test: a jump
  that waits, then `show_found` for a match in the old rows, gives a page with the match.
- Conditions: a complete page, an idle one and one that still adds rows keep their place, as DESIGN.md says.
- Files: src/core/viewer_window.rs

### 283. Lines with a rocket, a check mark or a coloured circle draw out of line in the Viewer

- State: fixed. Checked against EastAsianWidth.txt 18.0, which adds U+2630 to 2637, 268A to 268F, 16FE0 to 191D2, 1AFF0 to 1B2FB, 1D300 to 1D376, 1F1AE and 1F7DA to the list.
- Review id: `ui-docs-app-9`
- Benefit: selection, caret and wrapping are right in logs and Markdown files with emoji.
- Why: `is_wide` (`src/core/viewer.rs`) misses U+1F680 to 1F6FF and U+1FA70 to 1FAFF. It also misses the wide emoji below U+1F300, such as ✅
  U+2705, ❌ U+274C, ✨ U+2728 and ⭐ U+2B50, and 🟢 U+1F7E2. `cells` counts one column for them, and in a row without a `FILLER` `paint_area`
  passes no advances, so Windows' own wider glyph moves the rest of the row. The open question of the finding needs no look: Unicode lists
  these as East Asian Wide, and once a character is wide, `advances` gives it exactly two cells, whatever the font's own width is.
- Fix: complete the table from Unicode's EastAsianWidth.txt (W and F), as ranges: 0x231A..=0x231B, 0x23E9..=0x23EC, 0x23F0, 0x23F3, 0x25FD..=0x25FE,
  0x2614..=0x2615, 0x2648..=0x2653, 0x267F, 0x2693, 0x26A1, 0x26AA..=0x26AB, 0x26BD..=0x26BE, 0x26C4..=0x26C5, 0x26CE, 0x26D4, 0x26EA,
  0x26F2..=0x26F3, 0x26F5, 0x26FA, 0x26FD, 0x2705, 0x270A..=0x270B, 0x2728, 0x274C, 0x274E, 0x2753..=0x2755, 0x2757, 0x2795..=0x2797, 0x27B0,
  0x27BF, 0x2B1B..=0x2B1C, 0x2B50, 0x2B55, 0x1F004, 0x1F0CF, 0x1F18E, 0x1F191..=0x1F19A, 0x1F200..=0x1F265, 0x1F680..=0x1F6FF, 0x1F7E0..=0x1F7F0,
  0x1FA70..=0x1FAFF. I wrote this list from memory of the standard, so check it against the file. The doc comment names that file as the
  source. DESIGN.md: "such as a Chinese, Japanese or Korean one, or an emoji". No new test: a table row that differs only in its literal
  watches nothing.
- Conditions: it runs for each character of a shown line only. The test of wide characters stays.
- Files: src/core/viewer.rs, docs/DESIGN.md

### 284. A comparison that fails takes the keyboard from the window the person works in

- State: fixed
- Review id: `ui-docs-app-10`
- Benefit: typing in the main window's search box never lands in a path box.
- Why: `Outcome::Failed` ends with `select_box(side)`, which calls `focus()`, a plain `SetFocus`. When no comparison shows and the window is
  visible (it shows after 0.3 s), no message box comes first and `show_window` returns early. All windows share one thread, and
  `SetFocus` to a control of another top-level window of the thread activates that window. Fix 137 of the last review handled the same fault
  in `on_found`.
- Fix: `fn focus_control(&self, hwnd: Hwnd, control: Hwnd) -> bool`: when the focus is `hwnd` or in it, focus the control and return `true`; else
  store it in `self.focused`, which `Message::Activate` uses, and return `false`. `select_box` calls it and still selects the text.
  `on_found` calls it and keeps its `go_to_row` for `false`. `select_box` gets `hwnd`.
- Conditions: when a comparison shows, the message box activates the compare window first, so that path is unchanged.
- Files: src/app/compare.rs

### 285. A path typed, dropped or browsed while a comparison runs is replaced when the comparison ends

- State: fixed
- Review id: `ui-docs-app-11`
- Benefit: the person can prepare the next comparison while one runs.
- Why: `start_compare` puts the request's paths in the boxes for every comparison, because `Effect::Compare` is the only way to one. The loop
  in `Outcome::Compared` puts the same paths there again, so its only effect is to overwrite what the person entered since. The boxes stay enabled
  meanwhile. Swap sides during a comparison goes through `Effect::Compare` too.
- Fix: delete the loop `for side in Side::BOTH { self.set_path(side, &compared.paths[side.index()]); }` in the `Compared` arm.
- Conditions: a window that was hidden still shows the ends of the paths, because `show_window` calls `scroll_paths`. Cancel still puts the
  shown files' paths back, as DESIGN.md says.
- Files: src/app/compare.rs

### 286. Compare by content shows an empty window while it looks for the second file on a slow drive

- State: fixed
- Review id: `ui-docs-app-12`
- Benefit: the window says that it reads, as the Viewer does.
- Why: `start` runs `Job::Choose`, which resolves the selections and asks `exists` for the file of the same name. On a share that does not
  answer, `SHOW_TIMER` shows the window after 0.3 s. No `compare_started` is set, so `running_now` is `None`, and `notice` is `None`, so the
  sides, the boxes and the status bar are empty.
- Fix: `Notice::Choosing`, whose text is `panel.reading` ("Reading…"). In the `SHOW_TIMER` arm, before `refresh`, set it when the stage is `First`
  and the session neither compares nor shows. Clear it in one place, `start_compare`: when the notice is `Choosing`, replace it with `None`.
  That covers the chosen files and also a person who enters two paths meanwhile and selects Compare, which replaces the job.
  `ChooseSecond` replaces it by itself. No test.
- Conditions: nothing new shows before 0.3 s. `focus_target` treats every notice but `Failed` alike, so the focus is as now. `Esc` still closes.
- Files: src/app/compare.rs, docs/DESIGN.md ("Identical files" paragraph, which says when the window shows)

### 287. Ctrl+V in the two-line list, or on a button, pastes into a file

- State: fixed
- Review id: `ui-docs-app-13`
- Benefit: a paste goes only where the caret is.
- Why: `key_focus` gives the list `KeyFocus::Text`, and `compare_key` also returns Paste for `KeyFocus::Other`, a button or a check box. `C::Paste`
  tests only `editing()` and pastes into the side that was active last. `command_state` says that Paste needs a side with the focus, but
  the keys do not ask it.
- Fix: in `C::Paste`: while editing, find `Hwnd::focused().and_then(|focused| c.side_of(focused))` and call `paste_text` on that side, else do nothing.
- Conditions: the context menu focuses the side before it opens, so its Paste works. Do not use `command_state` for all keys: `Alt+Right` with
  the focus on Next is useful. GitHub issue #229 (Paste can wait for the clipboard's owner) changes the same line.
- Files: src/app/compare.rs

### 288. The Binary check box goes on, off and on again after one click

- State: fixed
- Review id: `ui-docs-app-18`
- Note on the group: a flash, which AGENTS.md calls a defect
- Benefit: the box shows what the person chose, and a second click goes back.
- Why: Windows checks the box at the click. `Event::View` starts the comparison, `run` ends with `refresh`, and `apply_commands` sets the box from
  `menu_state().shown`, the mode that still shows. So the box goes off until the Hex comparison ends, and a second click asks for Hex again.
  `Session::request()` alone is not the answer: for a file that is not text, `Request.hex` is what the person asked, `false`, so the box would be
  cleared although DESIGN.md says that Binary stays checked and disabled there.
- Fix: `Session::binary(&self) -> bool`: "Whether the files compare as Hex, or will once the comparison that runs ends":
  `self.request().is_some_and(|request| request.hex) || self.showing.as_ref().is_some_and(|showing| showing.note().is_some())`. `note()` is `Some`
  exactly when the files show as Hex whichever was chosen. Match on `job` and `showing` directly, so no request is cloned at each refresh.
  `apply_commands` uses it for `hex` in place of `command_state(state, C::Hex).1`; whether the box is enabled stays as it is. The checked state of
  `C::Text` and `C::Hex` in `command_state` then has no reader and becomes `false`.
- Conditions: after Cancel, a failure or Cancel in Save's question, `request()` answers from what shows, so the box goes back. Compare again on
  files that are not text keeps the box checked. While no comparison shows, the box is disabled as now.
- Files: src/core/compare_window/session.rs, src/core/compare_window.rs, src/app/compare.rs

### 289. Two large identical files make the person wait for rows that nobody sees

- State: fixed. `Job::Compare` holds a `Comparison` (request, first, options, progress) whose methods replace `compare_files` and `compare_hex`, so no function has more than four parameters; an identical pair over 32 MB ends before its rows are built.
- Review id: `ui-docs-app-19`
- Note on the group: cost not measured
- Benefit: "are identical" shows as soon as the bytes are read, and the window does not free the two texts itself.
- Why: `compare_files` knows `identical` before it decodes, and still decodes both files, matches the lines and builds the RTF. For the first
  comparison, `on_outcome` shows the message and drops `compared` and `rendering`, up to 2,000,000 strings, on the window's thread, while other
  large values go through `retire`. Files over 32 MB have no such cost: as Hex without differences they show one row.
- Fix: `Job::Compare` holds the session's `Request` in place of `paths`, `hex` and `encodings`, and `first: bool`, which `start_compare` sets to
  `self.stage.get() == Stage::First`. (`compare_files` has seven parameters now; the `Request` makes room, because Clippy refuses an eighth.) Right
  after both files are read, before the test for Hex: `if first && contents[0] == contents[1] { return Outcome::Identical { paths } }`. In the
  `as_hex` closure of ui-docs-app-15, an outcome `Compared` with `first` and `view.differences == 0` becomes `Outcome::Identical` too, which
  covers the files over 32 MB. The message moves to that arm of `on_outcome`, and `Compared::identical` goes, also from the session's test `World`.
- Conditions: a later comparison of identical files still shows its rows, because `stage` is `Shown` then. `Compared` still sets the
  stage to `Shown`. The other case of a job that a newer one replaced is dropped by `Task`, as now.
- Files: src/app/work/compare.rs, src/app/compare.rs, src/core/compare_window/session.rs

### 290. Ctrl+F in an empty compare window opens Find, and then nothing happens

- State: fixed
- Review id: `ui-docs-app-20`
- Benefit: the keys do what the disabled Find button says.
- Why: `command_state` disables Find while no comparison shows. `on_command` opens the dialog anyway, and `Session::command` drops
  `FindNext`, because `fresh()` needs `showing` and nothing is queued without it.
- Fix: in `on_command`, one arm before the two Find arms: `C::Find | C::FindNext | C::FindPrevious if self.session.borrow().showing().is_none() => {}`.
- Conditions: while a comparison shows and another runs, Find works as now.
- Files: src/app/compare.rs

### 291. When the drive is unplugged during a delete, the selected files on it count as deleted

- State: fixed
- Review id: `ops-copy-4`
- Note on the group: it needs a drive that is pulled out during a delete of files selected one by one
- Benefit: the person learns that the files are still on the stick.
- Why: `Walk::selected` (`delete/walk.rs` 320) opens each selected entry by its full path, and `lost` (524) counts "not found" as deleted. Windows gives the same error for a file on a drive that is gone. DESIGN.md ("What an operation receives": "An entry is gone only when its drive is there") forbids that; `receive::read`, the copy (`Walk::is_gone` with `Reach`) and a delete's retry (`is_absent`) follow it, the first run of a delete does not. Entries below an open folder are opened from its handle and do not have this problem.
- Fix: in `receive.rs`, move the open of a root out of the closure `is_there` into `pub(crate) fn root_opens(root: &[u16]) -> bool` (`open_entry(root, Access::Inspect, Reparse::Follow).is_ok()`); the closure calls it. In `lost`, count the entry as deleted only when `is_gone(error.code)` and (`parent.is_some()` or `root_opens(&volume_root(&verbatim(path)))`); otherwise `fail`. Test in `tests.rs`: take the `Selected` of a real file from `receive`, change its `path` and `verbatim` to a path on a volume that does not exist (`\\?\Volume{<a GUID of the test>}\a.txt`), run `walk::delete`, and expect one listed failure and no item deleted.
  The finding says that Retry then works. It does not: `fail` cannot open the entry, so `stayed` is `None`, and DESIGN.md (Delete, 7) says such an entry never runs again. The person deletes the files anew. That is enough; do not add an identity for it.
- Conditions: the extra open happens only for a selected entry that is not found, never for one that is deleted.
- Files: `delete/walk.rs`, `receive.rs`, `tests.rs`

### 292. The Copy dialog does not see that the destination is the files' own folder under a share's second name

- State: fixed
- Review id: `ops-copy-7`
- Benefit: the dialog says what the run will do, and the rule stands once.
- Why: `\\PC\Data` can be `D:\Data`. Prepare asks `selected.stays_in(...) || one_folder.holds(...)` (`prepare.rs` 1163-1164). The dialog's `Meeting::meet` asks only `stays_in` (`facts.rs` 607). It then shows the files as the same or replaced, and the run gives them numbers. No file is at risk, because the run decides by the full rule.
- Fix: make `OneFolder` `pub(crate)` with `new(&Destination)` and one method `is_home(&mut self, selected, name, folded) -> bool`, which is `stays_in(&destination.identity, folded) || holds(...)`. `prepare.rs` 1162-1164 calls it for an entry that goes directly into the destination. `Meeting` holds an `Option<OneFolder<'a>>` made from `into`, and `meet` calls `is_home` with `fold(name)`. DESIGN.md already states the rule (Conflicts, "A copy into the entry's own folder").
- Conditions: `OneFolder` opens each folder that holds a source once, and only when `can_be_one` says that a share is an end. The facts are read off the window's thread.
- Files: `facts.rs`, `prepare.rs`

### 293. A move that takes its copy back still counts the bytes as moved

- State: fixed. `unstart` runs only when the copy was counted as started (`Made::started`), because the ring does not start a file that holds no data; the entry goes through `leave` and `count`, not `pass` and `reach`.
- Review id: `ops-copy-8`
- Benefit: the bytes of the result are those that moved, also after a retry, which adds its own.
- Why: when a move across volumes cannot delete a source, as for a running program, `finish` (`copy.rs` 2262-2276) calls `take_back`, which deletes the copy, lists the file and then calls `count`. The bytes that the copy reported stay in `Progress::bytes`, and the size stays in `started`. Every other end without a copy takes them back (`copy.rs` 1951, 1959; `ring.rs` 842).
- Fix: `take_back` returns whether the copy is gone (deleted, or not found). When it is, `finish` calls `remove_bytes(size)`, `unstart(size)` and `pass(file.size)`, and marks the selected entry with `reach`, in place of `count`. `size` must be the bytes that the copy counted, not `file.size`: the ring counts the size that it read from the open source (`Job::size`), which can differ from the listing's, and `remove_bytes` is a `fetch_sub` that would wrap below zero. So give `Made` a field `size`: `file.size` in `Attempt::copy_to`, `Job::size` in the ring. `finish_arrived` and `finish_own` pass `replaced: true` and never come to `take_back`.
- Conditions: only a move whose source stays pays. The item stays counted once.
- Files: `copy.rs`, `copy/ring.rs`

### 294. DESIGN.md says that a stopped move can leave 64 files at both places

- State: fixed
- Review id: `ops-copy-9`
- Benefit: the document says what the engine does.
- Why: the table "What a stopped operation leaves on disk" says "at most the 64 that wait and one for each thread that deletes". Since 2026-12-28 the thread that copied a file deletes its source itself (`Walk::finish`, `copy.rs` 2221-2277), as the section "Move" of the same document says. No file waits.
- Fix: in that row: "and the files whose source delete had not run, which are at both: at most one for each thread that copies".
- Conditions: text only.
- Files: `docs/DESIGN.md`

### 295. DESIGN.md gives a wrong time for the count before a copy

- State: fixed
- Review id: `ops-copy-10`
- Benefit: as above.
- Why: Copy, step 3 says "Prepare lets gozlerd count for 0.2 seconds". The code gives the comparison of merging folders 30 ms (`COMPARE_MS`, `survey.rs` 29) within the 50 ms of `totals::PATIENCE`. D5 in the same document has the 50 ms right.
- Fix: "Prepare waits at most 50 ms for gozlerd (`totals::PATIENCE`), and compares no more than 256 such folders, because it opens each for its file ID."
- Conditions: text only.
- Files: `docs/DESIGN.md`

### 296. After a power cut, an operation that left files undone can come back as "Completed"

- State: fixed
- Review id: `ops-queue-3`
- Benefit: the person sees that the list of undone files was lost, and can clear the row.
- Why: `SavedEnded::restore` (`saved.rs` 622) turns a report that is missing, empty or malformed into one without entries. Reports are written without a flush and, unlike `operations.json`, have no `.bak`, so a power cut just after the end can empty one. The page shows an ended operation without a list as "Completed" (gozler-ui `core/file_operations/page.rs` 2115-2127). For one that was cancelled, Clear is off, because an empty list there means "still to come" (2656-2663), so the row and its saved entry return at every start and nothing removes them. DESIGN.md ("Reports") says it loads so "the person still sees that it did not finish"; the person does not.
- Fix: `report::read` returns `Result<Report, u32>`: Windows' code of the failed open or read (`raw_os_error`, else `ERROR_INVALID_DATA`), and `ERROR_INVALID_DATA` for one that does not parse or is over the limit. On an error `restore` lists one row, `Listed::new(folder.join(&self.report), Reason::RecoveryFailed(code))`, with the request without its sources as now. That reason is no item, cannot run again (`again.rs` 78) and has its text (Windows' message). Change the bullet in DESIGN.md to: "loads as an operation that lists its report as the entry that could not be read, so the person sees that it did not finish and can clear it", and the test `a_damaged_report_loads_as_an_operation_without_files` (`tests.rs`) to expect that row, with a name that says so.
- Conditions: the saved counts stay. Once for each damaged report at the start, on the queue's thread. The saved format does not change.
- Files: `saved.rs`, `saved/report.rs`, `tests.rs`, `docs/DESIGN.md`

### 297. While a batch rename runs, its rows vanish from the panel when another operation starts or ends

- State: fixed. "Taken entries" in DESIGN.md now says it too.
- Review id: `ops-queue-4`
- Benefit: the rows of a running batch rename stay until they have their new names.
- Why: `prepare_after` (`queue.rs` 2726) builds the taken entries for a delete or a move only, so a rename that starts takes nothing. `takers` (4046) and `retake` (3652) include a rename that prepares or runs, and `retake` runs whenever any other operation prepares as a delete or move, ends, is refused or is released. So a second operation hides all old names of the first at once. DESIGN.md states the rule for deletes and moves only ("The person never waits for the disk" and "Taken entries"); only the comments of `taken.rs` include a running rename.
- Fix: in `takers`, leave out an operation whose request is `Request::Rename` and whose phase is not `Phase::Ended`. An ended one stays in: the lists keep it until they have read again (`took` in gozler-ui `core/operations.rs`, `core/search_list/keeping.rs`). Correct the module comment and the comment of `Taken` in `taken.rs`: a delete or a move takes its sources while it waits or runs, and a delete, a move or a rename that ended takes them from the lists that keep it. Add the ended rename to "Taken entries" in DESIGN.md.
- Conditions: deletes and moves do not change. F2 has its own `Request::Rename` path through the same function and gets the same rule. Do not go the other way (a `retake` when a rename starts): the row of each F2 would vanish and come back, which is a flash.
- Files: `queue.rs`, `taken.rs`, `docs/DESIGN.md`

### 298. An operation that the person put first loses that when its drive goes away for a moment

- State: fixed
- Review id: `ops-queue-5`
- Benefit: Run first survives a short break of the network.
- Why: the `retain` in `schedule` (`queue.rs` 2995-2999) keeps a priority only for `Phase::Queued` with an unfinished part. When the drive of the first operation Z goes away, `finish_part` sets its last part to `Ending` (3346) and calls `schedule`, which drops the priority before `wait_for_location` makes it `Phase::Away`. The stopped copy X goes on, which is right. When the drive is back 250 ms later, Z waits for all of X. DESIGN.md: one that is first and "needs a disk that does not answer, holds up nobody until it can go on".
- Fix: keep a priority while its operation exists and its phase is `Phase::Queued(_) | Phase::Away(_) | Phase::Preparing`. `end` sets `Phase::Ended` before the next `schedule`, so it leaves then; `Queue::edit` removes the priority itself (839); a synchronization that waits in `Phase::Compared` for the person loses it, as now. Extend `a_first_copy_that_cannot_go_on_holds_up_no_other`: the first copy goes to `Phase::Preparing` with its `place`, a `schedule` runs and X goes on, `enter` puts it back, and X has to make room again.
- Conditions: meanwhile it holds up nobody, because `yielding` asks `goes_on`, which is false for a part that ended and for an operation without parts. `priorities.len()` shifts all running rows equally. After ops-queue-1.
- Files: `queue.rs`

### 299. The row of a copy jumps to the end of the list and back when its drive goes away for a moment

- State: fixed. The comment of `in_turn` in gozler-ui's `page.rs` is corrected.
- Review id: `ops-queue-7`
- Benefit: the rows stay where they are during a short break of the network, and after Save in Edit.
- Why: `snapshot` (`queue.rs`) gives `Phase::Away` the place `(1, u64::MAX)` (3934), behind all that wait, and `Phase::Preparing` the place `(2, id)` (3819), among the ended ones. A copy whose drive is back after 250 ms goes Running, Away, Preparing, Waiting, Running, so its row goes down twice and up again within a second. The queue itself keeps its place in the run order (`Tracked::order`, 2285). AGENTS.md: "The window never flashes".
- Fix: work out the place of a row that waits in one spot: `(0, u64::MAX)` for a retry, else `(1, order)` with `operation.order()`. Use it for `Phase::Queued` that has not started (as now), for `Phase::Away`, and for `Phase::Preparing` when `place` is set. One that prepares for the first time has no order and stays at `(2, id)`. The finding gives no place for a retry that is away; with `(1, order)` its row would drop behind other work. Change the comment of `in_turn` (gozler-ui `core/file_operations/page.rs` 2963-2965), which says that such a row stands behind all that wait. Change DESIGN.md ("Each operation's state"): `Queue::operations()` lists the waiting ones in run order, with those that wait for a drive or prepare again at their place among them.
  `front` needs no exception, against the finding: a transfer that runs has the place `(0, …)` and is found first. When only the one that is away is there, Run first moves the chosen copy before it (`priority` gives `None`, `reordered` accepts it, because `waiting()` includes it), which is what the person asks for.
- Conditions: the places must be unique, because the sort is unstable, so this goes after ops-queue-1.
- Files: `queue.rs`, `crates/gozler-ui/src/core/file_operations/page.rs`, `docs/DESIGN.md`

### 300. One extra file that is open makes Mirror list every extra folder above it as failed too, each after 200 ms

- State: fixed. The set is called `holding`. After the check, folders that stay because of a file in them no longer count as done.
- Review id: `ops-rest-3`
- Benefit: one open file gives one row in the result, as Delete gives, and not one for each folder above it.
- Why: `Review::remove_extras` (`src/sync/windows.rs` 389-487) goes by depth, deepest first, and tries each extra folder also when an entry below it stayed. `remove` retries `ERROR_DIR_NOT_EMPTY` for 200 ms (`src/retry.rs` 14-28), and the folder is then listed as `Failed(145)`. Delete does not do that: `tree::Folder::keep` marks the folders above a held file (`src/tree.rs`).
- Fix: In `remove_extras`, keep `stayed: Mutex<HashSet<&[u16]>>` with the paths of folders that hold an extra that stayed. When an extra fails, insert `folder_of(&extra.path)`. Before an extra folder that is no link is tried, look whether its own path is in the set. If it is, insert its `folder_of` too, call `progress.add_items(1)` and go on, without a row and without `start_file`. All paths are built from the same listing, so they need no folding. The levels run one after the other, so the set is complete for a level when it starts. Test: a Mirror whose extra tree `old\a\b` holds a file that is open without delete sharing lists exactly that file, and `old`, `a` and `b` stay.
- Conditions: a folder that got a new entry after the comparison is still tried and listed, because nothing else tells of it (`synchronization_deletes_only_unchanged_approved_extras_and_empty_folders`). A cancelled extra does not enter the set. The lock is taken once for an extra folder and once for a failure, never for a file that is deleted. It saves file system calls and adds none.
- Files: src/sync/windows.rs, src/tests.rs

### 301. While a synchronization runs, the Copy dialog can say that another copy fits when it does not

- State: fixed
- Review id: `ops-rest-4`
- Benefit: the dialog and the waiting copies count the room that a running synchronization still needs.
- Why: `Review::claim` (`src/sync/windows.rs` 244-261) gives `net`, what the drive loses, and `gross: self.total.bytes`, all bytes of the source. `run_synchronization` passes the unchanged bytes at once (`src/queue.rs` 4309-4311), `Progress::gone` includes them (`src/operation.rs` 1225), and `Claim::still` (`src/fit.rs` 176) shrinks `net` by their share. With 1,000 GB of which 900 GB are unchanged, `still` falls from 100 GB to 10 GB before a byte is written. `Operations::ahead` (`src/queue.rs` 1976) feeds the dialog (1407), the note on a waiting copy that no longer fits (2434) and the room at the start (3193). The device rule limits the harm: normally a second transfer to the same drive starts after the first, and its room is read again then, so its files are listed as without room. Two transfers write to one drive at once only when it is an SSD beside slower sources, or after Run first or a retry.
- Fix: `Claim` gets `writes: u64`, "the bytes that it writes", in place of `gross`, and a field `gross` stays as the total that `gone` counts in. `still`: `let left = self.gross.saturating_sub(gone).min(self.writes)`, and `net * left / writes`, 0 when `writes` is 0. `differences` adds up the sizes of the `Add` and `Replace` entries beside `net`, and `Review::claim` gives them. `prepare::claim` (`src/prepare.rs` 1435) does not know what a merging copy skips, so it gives `writes: gross`, as now. The two test values in `src/queue.rs` (5070, 5187) give `writes` equal to `gross`. Extend `a_claim_shrinks_with_what_is_written` with `gross: 1000, writes: 100, net: 50`: it is 50 at 0 and at 900, 25 at 950, and 0 at 1000.
- Conditions: the result never exceeds `net`, and it is never less than what is still to write, because `gross - gone` includes that. One addition for each compared entry, no file system call.
- Files: src/fit.rs, src/sync/windows.rs, src/prepare.rs, src/queue.rs (tests)

### 302. Undo of a batch rename leaves an entry behind when the entry left a folder that the same batch moved

- State: fixed. `folder_moved` updates the record and the targets for all three renames.
- Review id: `ops-rest-5`
- Note on the group: the rarest item of this list; do it last
- Benefit: Undo puts every entry back, as the comment of `Record` promises.
- Why: The person selects `D\A` and `D\A\x` in Search and uses the mask `..\[N]`. `x` goes first to `D\x`, then `A` leaves `D`. `Record::moved` (`src/renames/windows.rs` 782) changes the old path of `x` to one inside the moved `A`. Undo sends the renames in the opposite order (`ui/core/multi_rename.rs` 1035), so `A` comes first in the queue. `Order::new` (`src/renames.rs` 253-268) makes an entry wait for a folder only when it stands below that folder, not when it goes into it. So `A` goes back first, and the `Target` of `x`, fixed by `open_folder` in prepare, names a path that is gone. `rename_free` gets "path not found" and `x` stays in `D`. The same happens in a first batch when an entry goes into a folder that the batch renames before it.
- Fix: In `renames::windows::run`, let the targets follow a folder of the batch. After each rename that works (`Step::Temporary`, `Step::Final` and `rename_back`), and only when the entry is a folder, change each `Target` whose folded `path` is the old path or stands below it: replace that part of `path` and of `opened`, and set `shown` from `plain(&path)`. Take the replacement of the first part of a path out of `Record::moved` into one function, `along(path, from, to)`, that both use. `missing` needs no change: a folder of the batch existed at prepare, so it is never one of the folders that were missing. An order rule in `plan` is not enough, because an entry can stand below a folder and go into it, and `Order::run` (310) panics on such a circle. Test in `src/tests.rs`: rename `d\a` to `..\a` and `d\a\x` to `..\x` in one batch, run the undo request, and compare all paths with the start.
- Conditions: a file costs nothing; a renamed folder costs one pass over the target folders. The result still names the paths where the batch left them. A new path then means the folder as it was when the batch began; add this half sentence to rule 3 of "Batch rename" in `docs/DESIGN.md` (3666).
- Files: src/renames/windows.rs, src/tests.rs, docs/DESIGN.md

### 303. F2 reads the whole folder before it renames one entry

- State: fixed. `open_folder` gets no listing buffer when the names are not needed.
- Review id: `ops-rest-7`
- Benefit: F2 in a very large folder, above all on a share, renames at once.
- Why: `give_name` (`ui/app/main_window/rename.rs` 209) sends `Request::Rename` with one entry and `InUse::Fail`. `prepare` lists the target folder whole (`open_folder`, `src/renames/windows.rs` 417-450). With one entry the names serve only to see that the name is taken, which the rename refuses itself (`Existing::Refuse`). No number is given with `InUse::Fail`, and one entry makes no circle, so no temporary name is chosen. The panel has checked its own rows before. AGENTS.md, "Nothing blocks": "Work starts without a pass that counts, lists or compares first." The rule decides this; no measurement is needed.
- Fix: In `prepare`, `let lists_names = asked.len() > 1 || in_use == InUse::Number`, and give it to `open_folder`, which takes `Names::default()` when it is false. Extend the comment there: the names of a folder that cannot be listed, or of the only entry of a batch that numbers nothing, are not known, and the rename refuses a name in use. In `rename_free`, return `Err(ERROR_ALREADY_EXISTS)` when the name is taken and `next` gives none. Today a read-only or hidden entry in the way gives "access denied" there, which the listing hid until now.
- Conditions: `open_destination` still opens the folder, so the check of the volume stays. A change of capitals in the entry's own name works as now, because Windows renames an entry to its own name in other case. `a_name_in_use_is_numbered_or_fails_undo` stays as it is and watches the reason. An Undo of one rename gets the same saving.
- Files: src/renames/windows.rs

### 304. A synchronization lists a file as failed when the file was deleted after the comparison, but only directly in the source folder

- State: fixed
- Review id: `ops-rest-8`
- Benefit: no false "couldn't be copied" for a file that is gone on purpose.
- Why: `Review::copy_request` (`src/sync/windows.rs` 265-287) names the entries directly in the source folder as sources. One that is deleted while the preview is open comes back as `missing` (`src/receive.rs` 293) and `run_transfer` lists it as `Failed(ERROR_FILE_NOT_FOUND)` (`src/queue.rs` 4735-4738). One folder deeper the copy lists the folder again and does not meet the file, so there is no row. `verify_output` states the rule: "A temporary file that is gone at the source too is not missed."
- Fix: In `run_synchronization` (`src/queue.rs` 4272), before `run_transfer`: `let gone = std::mem::take(&mut transfer.missing); progress.add_items(gone.len() as u64);` with the comment that an entry that is gone since the comparison needs no copy. Do not test `Option<Synchronizing>` in `run_transfer`, as proposed: `update` passes it too, and there the only source is the root folder. When that folder is gone, the result would say that all is well. Test: compare, delete `source\a.txt` which was to be added, synchronize; the result lists nothing and succeeds.
- Conditions: a normal copy still lists a selected entry that is gone (`a_missing_source_does_not_erase_a_successful_copys_count`). A source folder that went away is caught before, by `review.current()`. A missing entry on a drive that does not open is a failure and not `missing` (`receive.rs`), so it is still listed.
- Files: src/queue.rs, src/tests.rs

### 305. Show on a disk in the Warnings window finds nothing when Match is set to Regular expression

- State: fixed. As written, with a new test
- Review id: `ui-ops-core-2`
- Benefit: Show lists what writes to the drive, whatever the person chose in Match.
- Why: `Line::show` (`ui/core/wear.rs` 259-280) searches for `startwith:"C:\"` and leaves `mode` empty. `Model::prepare_search` (`ui/core/model.rs` 1169) then takes the saved mode. With Regular expression, `Search::new` (`crates/gozler-core/src/search.rs` 66) takes the whole text as one pattern. The list is empty and looks like "nothing was written".
- Fix: `mode: Some(MatchMode::Anywhere)` in that `Search`, with a short comment that the text needs the query syntax. Test in `wear.rs`: `show` of a disk's row has this mode.
- Conditions: the mode belongs to the temporary search, so the saved choice stays. `startwith:` means the same under every mode that parses terms (`parse.rs` 1715).
- Files: ui/core/wear.rs

### 306. The result of an old retry stays beside the files of a new copy when the page opens while that copy runs

- State: fixed. As written; the function is `is_retrying`, and the test runs with and without a later copy
- Review id: `ui-ops-core-3`
- Benefit: "191 done, 13 failed again" never reads as the result of another copy.
- Why: `Page::show` (`ui/core/file_operations/page.rs` 915) returns at 931 when any operation is live, before `self.tried.clear()` (936). DESIGN 2347 says that the result stays only "until the next retry starts or the page opens again", for exactly this reason. `came_to` (1316) then gives the old result to the footer of Failures.
- Fix: In `show`, before the test for live work: `if !listed.iter().any(under_way) { self.tried.clear(); self.footer = None; }`, and remove the later `self.tried.clear()`. Make `under_way` of `follow_retries` (1500) a function that both use. Move the half of the comment about retries with it. Extend `the_result_of_a_retry_goes_when_the_page_opens_again` with a second copy that runs at the second opening, on the tab Failures.
- Conditions: results of a press whose other retries still run stay, because they count together. `counted` keeps the ids of ended retries, so a cleared result does not come back.
- Files: ui/core/file_operations/page.rs, ui/core/file_operations/page/tests.rs

### 307. The status bar's "and 1 more" leaves out a retry that runs beside a copy

- State: fixed. As written, with a new test
- Review id: `ui-ops-core-4`
- Benefit: the status bar and the head of the page count the same work.
- Why: `Operations::captions` (`ui/core/operations.rs` 512-518) counts by `one.state`. An operation whose files are tried again is `Ended`; the state of the retry is in `retries`. The operation that the caption names comes from `record`, which gets `retries::split` (`ui/core/operations/following.rs` 203), so the ids already are those of retries.
- Fix: count over `file_operations::retries::split(&listed)` with the same filter. Test: a running copy and an ended copy with a running retry give "and 1 more".
- Conditions: the retry that the caption names has the id of the caption, so it does not count itself. An operation whose retry runs is `Ended` itself, so it does not count twice.
- Files: ui/core/operations.rs

### 308. The taskbar button shows no progress for a paused copy whose total is not known

- State: fixed
- Review id: `ui-ops-core-5`
- Benefit: a paused copy looks paused on the taskbar and not ended.
- Why: `taskbar` (`ui/core/file_operations.rs` 714-726) gives `Taskbar::None` when no running operation knows its total, none is active and none waits for a location. DESIGN 2288 says that the button is yellow "while everything left is paused or waits for a location that does not answer". With a total the same Pause gives yellow.
- Fix: in the branch `measured.is_empty()`: `Taskbar::Moving` when one is active, else `Taskbar::Paused(Measure { done: 1, total: 1 })`. The third branch goes. Extend `work_that_waits_for_a_silent_drive_turns_the_taskbar_button_yellow` (`ui/core/operations.rs` 1184) with a paused copy without a total.
- Conditions: `running` is not empty there, so no work still gives `None`. An operation that gave its place to another is yellow too, as it is now with a total.
- Files: ui/core/file_operations.rs, ui/core/operations.rs (test)

### 309. Copy says which older files it replaces, but not that newer files may go too

- State: fixed. As written, with a case added to an existing test
- Review id: `ui-ops-core-6`
- Benefit: before a copy the person sees that newer files at the destination may be replaced, when gozler could not compare all.
- Why: `counted` (`ui/core/file_operations/cost.rs` 97) drops a number that is not known. `EntryFacts::classes` (`src/facts.rs` 315) gives the newer files as "0 at least, no upper bound" when the comparison was cut, and an entry that the index does not know has no numbers at all. So one older file beside a folder on a share gives "Over 1 older file", and nothing says that the newer files are unknown. The warning (155-189) asks for `gone.newer.least > 0`.
- Fix: at the end of `Cost::replaces`, between the two present branches: when `gone.newer.exact().is_none()` (`least` is 0 there), return `Line::signed(Sign::Info, text, words.text("cost.newer_unknown_tip"))`. The tip in English: "Newer files may be replaced too. Not all files could be compared." Add it in the four languages. In `docs/DESIGN.md` 1928 ("Replaces"), after "A newer file that goes puts a warning icon before the line": "An information icon stands there when newer files may be among those that go, because not all files could be compared."
- Conditions: under Replace older files the number is exactly 0, so no icon. The known numbers stay in the line. No new question to the service.
- Files: ui/core/file_operations/cost.rs, crates/gozler-ui/resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 310. The "more" row of the Unlock dialog shows the path of one file as its tooltip

- State: fixed
- Review id: `ui-ops-core-7`
- Benefit: "200 more" no longer has the tooltip of one file, and one limit replaces two.
- Why: `item_rows` (`ui/core/unlock.rs` 1236) and `tick_item` (735) take `MOST_NAMED` of `shown_locks`; `item_tip` (1270) does not, so row 1000 gives the path of the 1001st file. The window asks for the tip of every row (`ui/app/main_window/unlock.rs` 663).
- Fix: put `.take(MOST_NAMED)` into `shown_locks` and take it out of the other two.
- Conditions: these three are its only callers. The count of the "more" row comes from `held()`.
- Files: ui/core/unlock.rs

### 311. After a build that could not read all of a volume, names are missing and the search says that every row is there

- State: fixed. The three tests of compare.rs and the one of tree.rs share the new `HeldVolume::holds_every_entry`; `ParsedQuery::tests_size_or_date` had no reader left and is gone; the window's export now also reports "incomplete" for every search that reaches such a volume.
- Review id: `core-index-3`
- Benefit: one flag then means one thing, "the last build could not read all of the volume", and the special cases for sizes go away.
- Why: when `FSCTL_QUERY_FILE_LAYOUT` stops, `build_index` (daemon bootstrap.rs 411-431) names the rest with `FSCTL_ENUM_USN_DATA`, one record and so one name for each file; `enrich` says so (index/volume.rs 685). `Answer::warnings` (escompat/answer.rs 119-127) warns only about sizes and dates, and DESIGN.md twice says "exits 0, because every row is there". `Compare` is wrong too: query/compare.rs 395, 419 and 466 test the Include rules and `held.complete`, not the flag, so the window can call a file "missing there" that is there. `Tree` is safe (query/tree.rs 73). It needs a disk error in the middle of the pass, so it is rare.
- Fix:
  1. `metadata_pending` set means exit 2 for every search that reaches the volume, with one warning: "results may be incomplete: the last build of the index could not read all of a volume in scope, so some names, sizes and dates are missing; Rebuild all in Settings > Index reads it again". The rule in `VolumePhase::is_complete` (types.rs 214) against a warning that is always on does not apply: it is about a volume that nothing can improve, and here a rebuild can.
  2. That makes these unnecessary, so remove them: `Answer::{reads_size_or_date, shows_sizes, sorts_by_size_or_date}`, `Warning::SizesShort`, `scope::leaves_matches_out`, the third parameter of `Coverage::of`, and `Model::reads_size_or_date` (gozler-ui core/model.rs 2963, 3206). Rename `Coverage::sizes_or_dates_unknown` to say "partly read".
  3. In compare.rs, the three tests also need `!held.metadata_pending`.
  4. Texts: the `--status` note "Sizes, dates" (output/status.rs 121) and its warning (gozler-cli main.rs 474), the help (escompat/help.rs 479 and 549), the test `a_size_or_date_query_on_a_volume_with_unknown_sizes_exits_2` (escompat/corpus.rs 1224), DESIGN.md "Exit codes" and "Sizes and dates", and the window's `status.metadata` and `settings_index.incomplete_tip` in en, es, nl and tr.
- Conditions: the rows still show; the wire does not change; the field keeps its wire name. A script that treats 2 as "incomplete" is now right on such a volume. Do it before or with daemon-4, which sets the same flag, and with core-index-1 (`may_lack_names`).
- Files: crates/gozler-core/src/escompat/{answer,corpus,help}.rs, scope.rs, query/compare.rs, output/status.rs, crates/gozler-cli/src/main.rs, crates/gozler-ui/src/core/{model.rs,captions/status.rs}, crates/gozler-ui/resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 312. A program can make the wear alarm's list of limits so long that the index updates wait for it

- State: fixed
- Review id: `daemon-2`
- Benefit: no local program can slow the index updates of the SSD volumes.
- Why: each `Request::Wear` with a limit pushes a `Watch` that stays for 60 s after its request ended (wear.rs 80-115). Nothing limits their number, and a request with `after.run == 0` is answered at once on a connection that takes the next request, so one program adds them as fast as the pipe answers. The tail of each SSD volume calls `watched()` for each batch and every 3 s (tail.rs 373, 411, 485, 508), which inserts every limit into a sorted `Vec`. No normal client does this: the window holds one request. So it needs a hostile program on a PC with one user, which makes it small, but server.rs already guards against "a silent/hostile local client", and the fix is a few lines.
- Fix: in `Watching::start`, under the lock it takes: when 64 watches have ended (`MAX_CONNECTIONS`, made `pub(crate)`), remove the one that ended first (`min_by_key` on `ended`). Held watches are limited by the connections, so `watched()` reads at most 128. Leave out the author's second rule, the merge of equal limits: the cap alone bounds the work. One test: 1,000 ended requests with different limits leave at most 64 ended watches, the newest among them. Name the cap in DESIGN.md "Wear alarm".
- Conditions: a window that asks again within 60 s must find its limits watched in between; under a flood it can lose that, and only then. The test takes the `HOLDS` lock of the other wear tests, because the list is a static.
- Files: crates/gozler-daemon/src/wear.rs, crates/gozler-daemon/src/server.rs, docs/DESIGN.md

### 313. `gozlerd scan` leaves volumes out and does not say so

- State: fixed
- Review id: `daemon-5`
- Benefit: the scan command says which volume failed and why.
- Why: `scan_all` (bootstrap.rs 189-202) reports a failed volume only with `tracing::error!`, and only `run_console` (run.rs 118) and the service (service.rs 519) start a log output, so the line goes nowhere. "see the log for per-volume errors" then names a log that does not exist. `scan` is a diagnostic command, so small.
- Fix: give `run_scan` the log output that `run_console` has. Take the `tracing_subscriber::fmt()…init()` of `run_console` into a function in run.rs with the default level as its argument, `info` for run and `warn` for scan, and call it first in `run_scan`. Every warning and error of a build then shows on stderr. Change the two messages: "no volume could be read; the errors are above", and "no volume to scan: this PC has no fixed NTFS or ReFS volume with a drive letter, or the Include settings leave every one out".
- Conditions: stdout keeps its table. The author's new return type is not needed.
- Files: crates/gozler-daemon/src/run.rs, main.rs, bootstrap.rs

### 314. The service log does not say why the service failed to start

- State: fixed
- Review id: `daemon-6`
- Benefit: the log holds the Windows error, which is what a diagnosis needs.
- Why: `{}` of an `anyhow` error prints only the outermost text. service.rs 369 sends `e.to_string()` ("enumerating volumes"), 445 and 306 print `%e`, and server.rs 212 and 325 print a `with_context` error ("creating pipe instance …") without its code. main.rs 157 and tail.rs 726 already use `{e:#}`.
- Fix: `format!("{e:#}")` at service.rs 306, 369 and 445 and server.rs 212 and 327.
- Conditions: log text only. In service.rs 415 the message then already holds every cause.
- Files: crates/gozler-daemon/src/service.rs, server.rs

### 315. A damaged page of the MFT read fails the volume, although a failed read does not

- State: fixed
- Review id: `daemon-8`
- Benefit: the volume stays searchable, and one path handles both failures.
- Why: in `layout_pass` (bootstrap.rs 785-808) a read error gives `Stopped`, but a page that does not parse leaves with `?` and fails the build, and with it the volume after 3 more full reads. DESIGN.md: "When that pass stops part way, the MFT enumeration … names the files the pass did not reach".
- Fix: a page that does not parse logs the same warning with its error and returns `LayoutPass::Stopped`. No other error is left, so the function returns `LayoutPass` without `Result`; drop the `?` in `build_index` and the `expect` in the tests. Extend `layout_pass_reports_a_failed_read_as_stopped` with a page that does not parse.
- Conditions: the pages before stay in the index. The enumeration's own parse error still fails the build, because nothing is behind it. With core-index-3 the search says that names can be missing.
- Files: crates/gozler-daemon/src/bootstrap.rs

### 316. The reason of a failed volume starts with a name from the source code

- State: fixed
- Review id: `daemon-10`
- Benefit: `gozler --status` says what went wrong in words.
- Why: `mark_failed` (tail.rs 906-915) builds `"{reason:?}: {detail}"`, and `--status` prints it (output/status.rs 115), such as "NoCursor: rescan rebuild failed: …". Every first build has the reason `NoCursor`.
- Fix: `mark_failed` sets the phase to its text alone; the log line keeps the field `reason`. The two callers give: "the volume could not be read: {e:#}" (726) and "the index was rebuilt {MAX_RESCANS} times and lost track of the volume again: {detail}" (653-656). At 477 use `{e}` instead of `{e:?}` for the parse error. No table with a text for each `RescanReason` is needed, because `detail` already holds the cause.
- Conditions: no program reads the text. The window shows its own text for a failed volume.
- Files: crates/gozler-daemon/src/tail.rs

### 317. `size:<1kb;>1gb` is refused with a message about an unbalanced group

- State: fixed
- Review id: `core-search-4`
- Benefit: the `;` form of a list takes comparisons, as the `<..|..>` form does.
- Why: `starts_comparison` (query/parse.rs 2606) accepts `<` or `>` only when the value is empty or `!`. After `;` the branch at 2712 therefore ends the word and pushes `Close` or `Open`, and `parse_groups` refuses the query. `value_list` (2054) would split the values correctly. `size:>1gb;<1kb` fails in the same way.
- Fix: do not widen `starts_comparison`, because the search for a value group (2653) must keep the strict test. Add beside it `fn takes_comparison(&self) -> bool`: true when `starts_comparison()` is, or when the word is a comparing function whose value ends in `;`. Use it only in the guard at 2712. Add `size:<1kb;>1gb` to `a_list_of_values_passes_when_one_does` (3636).
- Conditions: `<size:1kb;2kb>` still closes its group. `<size:1kb;>` becomes an error, which is right for an unfinished list. The guard at 2712 is also edited by core-search-2, so do this after it.
- Files: crates/gozler-core/src/query/parse.rs

### 318. In a folder that holds both `Docs` and `docs`, `-path ...\docs` can search `Docs`

- State: fixed
- Review id: `core-query-2`
- Benefit: in a case-sensitive folder, as WSL makes them, the folder typed is the folder searched.
- Why: `VolumeIndex::child_dir` (index/volume.rs 1695-1713) finds both names under one hash and breaks the tie with `fold(name)`, which is equal for both, so the first in the table wins. Today `-case` still tells them apart. core-query-1 removes that way, so this must come with it.
- Fix: in `child_dir`, among several candidates take the one whose stored name equals `name` byte for byte, else the one equal after `fold`, else the first. Collect the candidates in a `SmallVec` and search it twice; one candidate returns early, as now. Add `Docs` and `docs` to `a_search_ignores_accents_and_a_scope_prefers_the_typed_spelling` (query/engine.rs 6173). Add the exact spelling to the doc of `child_dir`. The two false comments that the finding names (engine.rs 5092-5096 and 5366-5368) go with the code and the test that core-query-1 deletes.
- Conditions: one lookup for each folder of a scope path, nothing for each entry.
- Files: crates/gozler-core/src/index/volume.rs, crates/gozler-core/src/query/engine.rs

### 319. `parent:C:\folder` typed alone tests every entry of every volume to list one folder

- State: fixed. The walk stands just after the scope of a volume root is dropped, so `parent:` below `-path C:\` uses it too.
- Review id: `core-query-3`
- Benefit: listing one folder by `parent:` in the search box costs that folder, not the whole index.
- Why: the walk of one folder's children needs exactly one scope folder (`visit_candidates`, query/engine.rs 3230). `Search::new` (search.rs 102-107) sets that scope for the option `-parent` only. `path_candidate` (3145) takes only text tests. So `parent:C:\x` reaches the pass over every live entry and builds each full path. docs/DESIGN.md gives about 380 million cycles for that pass on 2.1 million entries; the cost of this query itself is not measured. Issue #184 covers `descendant:`, `sibling:` and `ancestor:`, not `parent:`.
- Fix: in `visit_candidates`, before the test of `scope`, when `scope` is empty and the query has a clause of one positive `parent:` (the method from core-query-1), find its folders in this index and visit the children of each, as the walk at 3236-3241 does. The folder is folded: strip `fold_accents(root_name(mount_prefix))`, which must end at the folder's end or at a `\`; no match means no rows on this volume. Then go down one component at a time with a new `VolumeIndex::child_dirs(parent, folded_name)`, which gives every candidate. `child_dir` picks its winner from that same iterator, so the hash lookup keeps one implementation.
  Do not solve it by making the folder the scope in `Search::new`: a missing folder in `parent:` would then end with exit code 4, and `Cafe` and `Café` would become one folder.
  Test: `parent:C:\Cafe` with `Cafe` and `Café` in the root finds the children of both; a folder on another volume finds nothing.
- Conditions: same rows as now. Every other clause still tests each child. A volume mounted nowhere has an empty root name and keeps the full pass. A folder whose stored name holds `\`, which only a program that writes past Windows can make, is not found by the walk; accept it. Nothing is added for a query without a lone `parent:` except one look at its clauses. After core-query-1.
- Files: crates/gozler-core/src/query/engine.rs, crates/gozler-core/src/index/volume.rs

### 320. A cut list sorted by date created promises correct rows when some dates are unknown

- State: dropped. Item 311 (core-index-3) makes every search on such a volume exit 2 and removes the field that this item extends; docs/JSON.md now says the rule of 311, because no item lists that file for it.
- Review id: `core-edges-2`
- Benefit: `gozler -sort dc -n 10` no longer misses the newest file with exit 10, the code that promises correct rows.
- Why: `Answer::new` (`escompat/answer.rs` 65) sets `sorts_by_size_or_date` only for `SortKey::Size | SortKey::DateModified`. `SortKey::DateCreated` sorts unknown values last too (`types.rs` 102, `query/order.rs` 188), and the same size and date pass fills it. A test of `dc:` does exit 2 (`query/parse.rs` 489 to 505), so only the sort was forgotten when the last review added this rule.
- Fix: add `SortKey::DateCreated` to the match, and change the field's comment to "sorted by size, date modified or date created". Name the date created also in DESIGN.md, "Exit codes" (the sentence "A list that the limit cut after a sort by size or date modified") and "Sizes and dates" (the same words), and in `docs/JSON.md` 134 to 136, which the finding missed. The warning's text says "sorted by size or date" and stays. No test covers a cut list with unknown values today, so add one case to `a_size_or_date_query_on_a_volume_with_unknown_sizes_exits_2` in `corpus.rs`: `-sort dc -n 1` exits 2, and `-sort dc -n all` does not.
- Conditions: an uncut list stays exit 0. `-sort writes` and `-sort written` never warn.
- Files: `crates/gozler-core/src/escompat/answer.rs`, `crates/gozler-core/src/escompat/corpus.rs`, `docs/DESIGN.md`, `docs/JSON.md`

### 321. `gozler` and `gozler --status` count a KB as 1,000 bytes, while the search and the window count 1,024

- State: fixed
- Review id: `core-edges-3`
- Benefit: one size reads the same in the overview, `--status`, `size:` and the window.
- Why: `output::status::bytes` (`output/status.rs` 262) divides by 1,000 and prints KB, MB and GB. The help says "Sizes use 1,024-based units" (`help.rs` 459), `query/parse.rs` 60 does so, and so does the window (`gozler-ui/src/core/text.rs` 415). The overview prints the total size of all files with it (`gozler-cli/src/overview.rs` 80), about 7 % more GB than the window's units give. In one `--status` table "Index memory" counts in 1,000s and "Journal" beside it in 1,024s as "MiB" (line 105). 999,950 to 999,999 bytes print as "1000.0 KB", because the unit is chosen before the number is rounded.
- Fix: in `bytes`, print `n B` below 1,000. Otherwise divide by 1,024 and go to the next unit while the value is 999.95 or more, through KB, MB, GB and TB. TB is new, because the overview adds every drive. Print the Journal column with `column_bytes`, and drop "MiB". Correct the comment ("largest decimal unit"). The test `each_volume_shows_its_own_progress_and_failure` then expects 37.4 MB, 64.0 MB, 202.6 MB, 167.8 MB, 0 B, 32.0 MB and 2.8 MB.
- Conditions: `--json` prints plain bytes and does not change. The window keeps its own function, because it translates units and follows the regional format. The digits stay right-aligned through `column_bytes`.
- Files: `crates/gozler-core/src/output/status.rs`

### 322. The help does not say that write tests and an older service make a search exit 2

- State: fixed
- Review id: `core-edges-5`
- Benefit: a script writer finds every cause of exit 2 in the help.
- Why: `Warning::exit_code` (`answer.rs` 199) gives exit 2 also for `WritesPartial` and `Skipped`. The note in `help.rs` (538 to 551) lists the volumes that are not ready, the time limit and the folders left out, and the note on sizes names unknown sizes and dates (480). Neither the notes nor the rows of `writes:` and `written:` name the other two.
- Fix: add to the note at 538, before the sentence on `--status`: "A search with `writes:` or `written:` also exits 2 until the service has counted writes for an hour, and so does a search with a part that an older service cannot read."
- Conditions: text only, by `docs/WRITING.md`.
- Files: `crates/gozler-core/src/escompat/help.rs`

### 323. In three context menus two items share one letter, in English too

- State: fixed. As written; a script finds no double letter in the places that the item names
- Review id: `ui-texts-2`
- Benefit: Shift+F10 and a letter runs the command again.
- Why: I compared the letters of each menu in the four files with a script. The queue's menu (`src/app/file_operations/page.rs` 1920 to 1945): en "R&un first" and "Move &up", "E&dit" and "Move &down"; es "&Borrar" and "&Bajar", "De&scartar" and "&Subir"; nl "D&oorgaan" and "&Omhoog". The menu of the files that were not done (1862 to 1885): en "Copy &path" and "Re&place"; es "Copiar &ruta" and "&Reintentar". The compare window (`src/core/compare_window.rs` 230): es "&Deshacer" and "Lista de &dos líneas", "Copiar a la &izquierda" and "&Intercambiar lados"; nl "&Kopiëren" and "&Kanten omwisselen"; tr "&Tümünü seç" and "Tarafları değiş &tokuş et". With a double letter Windows only moves the highlight.
- Fix:
  - `file_operations.menu_move_up`: en "Mo&ve up", es "S&ubir", nl "Om&hoog". `file_operations.menu_move_down`: en "Move dow&n", es "Ba&jar".
  - `operations_page.replace`: en "Repl&ace". `operations_page.retry`: es "Rei&ntentar", and `file_operations.resume`: es "&Reanudar".
  - `compare.swap`: es "Intercam&biar lados", nl "Kanten o&mwisselen", tr "Tarafları &değiş tokuş et". `compare.two_line_list`: es "&Lista de dos líneas".
- Conditions: the same script finds no double letter after these changes, in these menus, on the File operations page with the menu bar, in the compare window, in the Viewer's menus and in the Unlock dialog that Retry opens. Do it with ui-texts-3.
- Files: `crates/gozler-ui/resources/{en,es,nl,tr}.json`

### 324. The Spanish window says both "tú" and "usted", and the Dutch one both "u" and "je"

- State: fixed. As written, and also es `operations_page.unlock_first` and `multi_rename.delete_none` (new from another group), which said usted
- Review id: `ui-texts-5`
- Benefit: one voice in each language.
- Why: I searched the Spanish and Dutch files for the other form. Spanish uses "tú" except in the texts below. Dutch uses "u" except in two.
- Fix, es:
  - `custom_date.not_a_date` "Escribe una fecha como {0}."
  - `viewer.changed`: "Presiona {1}" for "Presione {1}".
  - In `operations_page`: `try_none`, `pause_none_tip`, `cancel_off` and `retry_off`: "Selecciona"; `try_too_large`: "Cópialos"; `try_link` and `helps_link`: "Copia"; `try_cut`: "Continúalo o descártalo en {0}."; `try_kept`: "Usa"; `try_unknown`: "Elimínalos" and "libéralo"; `helps_close`: "Cierra el programa que lo usa y luego usa Reintentar."; `helps_denied`: "Date acceso en Windows y luego usa Reintentar."; `helps_unreadable`: "Usa Reintentar. Si vuelve a fallar, revisa la unidad."; `helps_no_space`: "Libera espacio en el destino y luego usa Reintentar."; `helps_error`: "Usa Reintentar."; `unknown_tip`: "Elimínalo"; `run_first_tip`: "arrástrala o presiona Alt+Arriba." (the key as in ui-texts-8).
- Fix, nl: `cost.newer_tip` "Deze bestanden zijn op de bestemming later gewijzigd dan die van u."; `operations_page.clear_tip` "Uw bestanden blijven staan."
- Conditions: the placeholders and the line breaks stay. Do ui-texts-5 to 8 as one change of texts.
- Files: `crates/gozler-ui/resources/es.json`, `crates/gozler-ui/resources/nl.json`

### 325. In Dutch, the Visibility page says that others see what they "may" see, not what they can open

- State: fixed
- Review id: `ui-texts-6`
- Benefit: the note tells the rule, as the other languages do.
- Why: `settings_visibility.note` (`nl.json` 866) is "Anderen zien alleen wat ze mogen zien.", which explains nothing. English: "Everyone else sees only what they can open."
- Fix: "Anderen zien alleen wat ze kunnen openen."
- Conditions: with ui-texts-5.
- Files: `crates/gozler-ui/resources/nl.json`

### 326. One thing has two words in the Dutch and Spanish windows

- State: fixed. As written, and the nine Dutch texts that name the button Beide houden now say Beide behouden
- Review id: `ui-texts-7`
- Benefit: a rule and its button, and one command in two places, have the same name.
- Why: the pairs are there, but two of the proposed changes would fail the tests, and one letter is wrong.
- Fix:
  - nl: `operations_page.keep_both` "Beide beho&uden", as the rule "Beide behouden". The finding's "Beide be&houden" takes the H of the menu Help on the same page.
  - nl: "beheerder" in `settings_visibility.as_administrator` ("Als beheerder") and `as_administrator_tip`.
  - nl: `drives.share_of_peak` "van hoogste".
  - es: "Agregar" in `sync.add` and `sync.summary`, and "Agrega" in `operations_page.try_both_*`, `helps_newer_*` and `helps_exists_*`.
- Not to do: nl "Bijwerken" for `fix.update` and tr "Yükle" for `fix.install_service`. The list's message shows these buttons beside the menus, the filters and the inspector, and every letter of both words is taken there, so `access_keys_are_unique_in_every_menu_and_language` would fail. That is why "Actua&liseren" and "&Şimdi yükle" are there. tr `share_of_peak` stays, because the longer words would widen a narrow card for no real gain.
- Conditions: with ui-texts-5, and after ui-texts-3, whose tests check the letter of "Beide beho&uden".
- Files: `crates/gozler-ui/resources/es.json`, `crates/gozler-ui/resources/nl.json`

Addition, from the comparison for duplicates:

- Benefit: Search, the Viewer's Find, the compare window's Find and Multi-Rename name one option in the same words, as in English.
- Why: `match.case`, `viewer.match_case` and `multi_rename.tip_match_case` are "Match case" in English. In es the last two are "Coincidir mayúsculas y minúsculas" beside "Distinguir mayúsculas"; in nl the third is "Identieke hoofdletters/kleine letters" beside "Hoofdlettergevoelig"; in tr the last two are "… eşleştir" beside "… duyarlı". The words of `match.case` are the ones to keep, because they are the shortest and stand on the search row, where room is short.
- Text to add to the fix of ui-texts-7:
  - es: `viewer.match_case` "Distinguir &mayúsculas", `multi_rename.tip_match_case` "Distinguir mayúsculas".
  - nl: `multi_rename.tip_match_case` "Hoofdlettergevoelig".
  - tr: `viewer.match_case` "&Büyük/küçük harf duyarlı", `multi_rename.tip_match_case` "Büyük/küçük harf duyarlı".
- Conditions: the letters M and B are the ones that Find uses today, so no access key changes. The title of ui-texts-7 then also names Turkish.
- Files: `crates/gozler-ui/resources/es.json`, `nl.json`, `tr.json`

### 327. A folder panel says "is indexing" about a drive that is not being indexed

- State: fixed
- Review id: `ui-texts-9`
- Benefit: the person does not wait for an indexing that never comes to an end.
- Why: `panel_index_status` (`src/core/captions/status.rs` 758) shows `panel.indexing`, "{0} is indexing — sizes may be missing.", when a volume is live and `metadata_pending` is set. That flag means that the size and date pass failed or stopped (`proto/types.rs` 1097), and "a live volume never has the pass still running" (DESIGN.md, "Sizes and dates"). The state lasts until the next rebuild. Settings > Index calls the same state "Incomplete", and the status bar in Search says "Some sizes and dates on {0} are unknown." (`status.metadata`, line 753).
- Fix: use `status.metadata` in that arm of `panel_index_status`, and delete `panel.indexing` from the four files. In DESIGN.md 1991 replace the quoted text: "Some sizes and dates on C:\ are unknown." while the volume is complete but its size and date pass failed.
- Conditions: one text less in each language. The panel shows it at the same place, and no other code uses the key.
- Files: `crates/gozler-ui/src/core/captions/status.rs`, `crates/gozler-ui/resources/{en,es,nl,tr}.json`, `docs/DESIGN.md`

### 328. A favorite added in a second Gozler window is gone after that window closes

- State: fixed
- Review id: `ui-model-core-1`
- Note on the group: the finding said medium; it needs "Allow only one window at a time" off, or a first process that shows no window for 10 seconds, and the setting is on by default
- Benefit: Add this folder and OK in the Favorites dialog keep what they say they keep, in every window.
- Why: `Model::save_favorites` (`core/model.rs` 526) changes only `settings.window.favorites`. A window that is `Instance::Another` saves with `SaveScope::Choices` (`app/main_window.rs` 5665-5683), and `Model::settings_changes` (`core/model.rs` 3609-3625) then puts the old `saved.window` in place of the whole `window` group. So the favorite never reaches `ui.json`, and nothing says so. `docs/DESIGN.md` 1003 gives the reason for the narrow scope: closing the window must not undo what another window saved. That holds for the placement and the panels, which change by themselves. A favorite changes only when the person changes it, and `Settings::changes` writes only changed keys, so closing a window that did not touch the list still writes nothing.
- Fix:
  1. In the `SaveScope::Choices` arm: `window: WindowState { favorites: self.settings.window.favorites.clone(), ..self.saved.window.clone() }`.
  2. Change three texts from "only what its Settings (and its Language menu) apply" to "only its favorites and what its Settings and its Language menu apply": the doc of `SaveScope`, the doc of `Instance::Another`, and `docs/DESIGN.md` 1003. The doc of `MainWindow::save_settings` says the same and changes too.
  3. Extend `another_window_saves_only_its_choices` (`core/model.rs` 3992): a favorite is saved too, the placement still is not. Rename it to match, such as `another_window_saves_only_its_choices_and_favorites`.
- Conditions: `favorites` is one key. When two windows both change the list, the list saved last wins, which is the documented rule for a setting. Multi-Rename and the file operations are disabled in such a window, so their saved state needs nothing. Do it together with ui-model-core-12, which corrects the same doc comment.
- Files: `core/model.rs`, `app/main_window.rs`, `docs/DESIGN.md`

### 329. An export that misses matches still says "Exported N rows"

- State: fixed
- Review id: `ui-model-core-2`
- Note on the group: the finding said medium; it needs a volume that starts to rescan between the search and the export, or an export scan that passes 10 seconds
- Benefit: the person learns that the file is not complete, as `gozler -export-csv` already says with a warning and exit code 2.
- Why: `export` (`app/work/requests.rs` 370-403) runs its own search. Its page closure counts and writes the rows and drops `page.volumes_incomplete`, `metadata_pending` and `writes_partial`. `Outcome::Exported { rows }` and `Export::Done { path, rows }` have no place for them, and `export_status` (`core/captions/status.rs` 478-487) shows the plain success text. The comment above the `match` explains only the skipped query parts, which the list does name.
- Fix:
  1. In `export`, collect with one OR for each page, and decide at the end with the rules that exist: `volumes_incomplete || leaves_matches_out(metadata_pending, ask.search.query.tests_size_or_date()) || (writes_partial && ask.search.query.tests_writes())`. A SORT by size or date does not count, against the finding's text: an export has no limit, so unknown values change only the order, and `Answer::warnings` (`crates/gozler-core/src/escompat/answer.rs` 119-127) counts the sort only when the list was cut.
  2. `Outcome::Exported { rows, incomplete: bool }`, kept in `Export::Done { path, rows, incomplete }`.
  3. A second counted text, `status.exported_incomplete_one` and `_other`: "Exported {0} rows to {1}. Results might be incomplete.", with the sentence that the other status texts already use in each of the four languages.
  4. In `Model::refresh_job_notice` (`core/model.rs` 2713), only `Export::Done { incomplete: false, .. }` is transient, so the incomplete text stays until the next export, as a failure does.
  5. `docs/DESIGN.md`: one sentence in "Export" (1248), and the exception in the Middle row of "Status bar" (909), which says that successful messages clear after five seconds.
  6. Extend the existing export test (`core/model.rs` 6093-6103) with one incomplete end.
- Conditions: the file's bytes stay those of `gozler -export-csv`. The file is kept, because the rows in it are right.
- Files: `app/work/requests.rs`, `core/fetch.rs`, `core/model.rs`, `core/captions/status.rs`, the four language files, `docs/DESIGN.md`

### 330. Select all empties the rows on screen for a moment

- State: fixed. Adopt_snapshot takes the chunks to keep, and the new accept_reading joins it with replace_cached, instead of a second copy of the adoption
- Review id: `ui-model-core-3`
- Benefit: `Ctrl+A` in a list of 16,385 to 100,000 matches no longer blinks, which the ruling "The window never flashes" asks for.
- Why: such a selection reaches past the first chunk, so `Results::selection_ask` (`core/results.rs` 721) widens the span to the cached first chunk and asks for a new result snapshot when the list has none yet. The reply carries fresh rows for that chunk. `accept_selection` (`core/model.rs` 3451-3455) calls `adopt_snapshot` first, which removes every chunk (`core/results.rs` 1194-1210). `replace_cached` then finds no chunk with that start and retires the fresh rows (771-776). `Effect::Redraw` draws empty cells until the chunk that `Effect::FetchVisible` asks for arrives.
- Fix: one method of `Results`, such as `accept_reading(made: Option<ResultSnapshotId>, cached: Vec<CachedRows>) -> Range<u64>`, replaces the two calls. When `made` is new to the list, it sets `snapshot`, `last_snapshot` and `outdated` as `adopt_snapshot` does, keeps of the old chunks only those that `cached` names, with the fresh rows, retires every other chunk, and returns `0..total`. When `made` is not new, it does what `replace_cached` does now. `adopt_snapshot` stays for `Results::accept`; `replace_cached` stays for the values read (`core/results.rs` 980). Correct the sentence in `docs/DESIGN.md` "Rows on demand" (693): "When the result snapshot arrives, the cached chunks are dropped, …" gets "except those whose rows the same reply read again".
- Conditions: no row from before the result snapshot may stay (window rule 10), so a chunk that the reply does not name always goes. `a_selection_read_makes_the_result_snapshot_that_rows_are_read_from` (`core/model.rs` 5725) stays green, because its selection does not overlap the first chunk. Add one test: `0..40_000` selected, the reply makes a result snapshot, and row 5 is still cached, with the reply's path.
- Files: `core/results.rs`, `core/model.rs`, `docs/DESIGN.md`

### 331. After each search in a chosen folder, the status bar can name an offline drive that the search does not read, and take it away again

- State: fixed. After the check, an offline drive is named again while the list shows a message instead of rows.
- Review id: `ui-model-core-4`
- Benefit: no false "E:\ is offline" that comes and goes while typing.
- Why: `Results::accept` starts each new search with `coverage_scope: None` (`core/results.rs` 1338). `Model::coverage` (`core/model.rs` 2948-2961) reads that as every volume while folder links exist, and Windows always has some. `apply_at` (`app/main_window/update.rs`) refreshes the status bar before it runs `Effect::MarkMatches`, and the mark answers from a worker, so `service_status` (`core/captions/status.rs` 725-731) always writes the wrong text first. It needs an offline or failed volume and a Location on another one.
- Fix:
  1. In the `InFlight::Search` arm of `Results::accept`, take `coverage_scope` over from the shown rows when `ask.search.scope` equals the shown ask's `search.scope`. The value depends only on the scope and the links, and it is stored with the links' fingerprint, which `coverage_scope` and `scope_resolved` check. The finding carried it over only for an equal `search`, which leaves the gap for every typed character, the case it describes.
  2. Take `matched` over when the whole `search` is equal, so a new sort and F5 do not drop the bold parts and draw them again. `install_refresh` (1033-1034) already does both for the live refresh.
  3. In `service_status`, leave out the offline and failed texts and the "sizes unknown" text while `Model::scope_known(list)` is false, as `explain_incomplete` does. This serves only the first search after a change of Location. Step 1 must come with it: without step 1, a person whose searched drive IS offline would see its right text blink at every search.
- Conditions: `polls_status` keeps reading every volume until the scope is known (doc of `Results::coverage_scope`). `accept_mark` still replaces both values. Add one test in `core/model.rs`: with folder links, two volumes with D: offline, and a search in a folder of C:, the status text is empty before the first mark and after a second search in the same folder.
- Files: `core/results.rs`, `core/model.rs`, `core/captions/status.rs`

### 332. After Search as you type is turned on, Enter opens a file of the search before

- State: fixed
- Review id: `ui-model-core-5`
- Benefit: Enter never opens a file that the typed text does not find. A simpler rule also replaces the present one: `due` then says one fact.
- Why: with the setting off, `set_typed_search` stores `due = search_as_you_type`, so `false` (`core/model.rs` 1332). `set_choices` (783) starts no search when the setting goes on. `enter_in_search_box` (1363) then finds `due` false and nothing in flight and returns `Enter`, which opens a row of the old search. The test `enter_after_a_cancelled_search_searches_again` watches the same failure for a cancelled search.
- Fix: in `set_typed_search`, set `self.search.due = true` for Search at every change of the text, and return `self.choices().search_as_you_type` as `soon`. Give `SearchArea::due` a doc that says "the typed text has not been searched". `enter_in_search_box` is the only reader, and it tests the setting first, so nothing changes while the setting is off.
- Conditions: `start_search_list_search` (1982) and `prepare_search` (1201) set it to `false`, and `cancel_results` (2221) stays right. Extend the named test with this case.
- Files: `core/model.rs`, `core/search.rs`

### 333. One value that cannot be read hides every saved rename, every favorite, or both panels

- State: fixed
- Review id: `ui-model-core-6`
- Benefit: after an older build reads the file of a newer one, only the unknown item is lost.
- Why: `or_default` (`core/settings.rs` 1337) reads a whole value or gives the default. One element that cannot be read empties `WindowState::columns`, `favorites` and `MultiRenameState::saved`. The next save of that key writes the empty list, so the loss is permanent. The panels are worse. `SavedPanel` (`core/panel.rs` 848) reads `sort`, `tabs_before` and `tabs_after` with no reader of their own, so one unknown sort key in one tab fails the whole `SavedPanels`, and `window.panels` falls back to its default: both panels lose their folder, tabs, history and columns. `Peaks` (`core/drives.rs` 274) and `named_columns` (`core/panel.rs` 586) already read each element by itself, and the comment of `named_columns` promises that "a file from a newer version keeps the panel's other settings".
- Fix:
  1. `core/settings.rs`: `pub(crate) fn readable<T: DeserializeOwned>` as a `deserialize_with` for `Vec<T>`. It reads a `Value`, and keeps each element of an array that converts; anything but an array gives an empty list.
  2. Use it for `columns`, `saved`, `SavedPanel::tabs_before` and `tabs_after`. `Favorites` is `transparent`, so give its one field the same reader and keep `or_default` on the outside.
  3. Make `or_default` `pub(crate)` and use it for `SavedPanel::folder`, `sort` and `history`, `SavedTab::sort`, and `SavedPanels::left`, `right` and `active`.
  4. Use `readable` in `named_columns` too, so the rule has one implementation.
  5. Correct the doc of `MultiRenameState`, and the sentence in `docs/DESIGN.md` that says that a damaged value gives an empty list.
- Conditions: a saved rename with an unknown Case is left out whole, because a rename with another Case would give wrong names. An empty `columns` still means the default columns. One test in `core/settings.rs` beside `a_damaged_drive_peak_loses_only_itself`: one bad and one good saved rename, and one tab with an unknown sort key, whose panel keeps its folder and its other tab. The same item as ui-layout-core-10; do it once.
- Files: `core/settings.rs`, `core/panel.rs`, `core/favorites.rs`, `docs/DESIGN.md`

### 334. `--data-dir` without a folder uses the person's own settings

- State: fixed
- Review id: `ui-model-core-7`
- Benefit: a test script with a missing folder gets an error, not a window on the owner's `ui.json`.
- Why: `Arguments::parse` (`core/startup.rs` 256, 259, 274) reads `--data-dir`, `--save-include` and `--location` with `args.next().map(…)`, so a missing value counts as "not given"; every other option returns `Error::Missing`. The finding's own example, an EMPTY variable in quotes, takes another way: the value is `""`, `data_dir` is `Some("")`, and `app/mod.rs` joins it to `ui.json`, so Gozler reads and writes `ui.json` in the current folder.
- Fix: one helper, `fn argument(args, option) -> Result<OsString, Error>`, which returns `Error::Missing(option)`; `value` calls it and then converts to `String`. `--data-dir` and `--save-include` use `argument`, because their paths need not be Unicode, and return `Error::Value(option)` for an empty value. `--location` uses `argument` and keeps `legacy_location` and its lossy text; `Request::validate` already refuses an empty one. Extend `request_errors_do_not_open_an_unrequested_search` with `--data-dir` alone and `--data-dir ""`.
- Conditions: `legacy_location` still repairs `C:"`. Every program that starts Gozler with these options passes a value (`push_data_dir`, `app/mod.rs` 392, File Explorer's command, `include`).
- Files: `core/startup.rs`

### 335. One command that cannot start keeps the other selected entries from opening

- State: fixed
- Review id: `ui-window-app-2`
- Benefit: with a wrong program in Settings > Search for folders, the selected files still open.
- Why: `act_on_entries` (`app/work/shell.rs` 535-590) remembers a failed open by Windows and goes on, but a configured command that fails leaves the function with `?` (546-551). The entries after it are not opened, the files collected for Open file location are dropped, and a failure remembered before it is lost. `AGENTS.md`, "Nothing stops the rest", asks for the opposite.
- Fix: `if let Err(error) = session.run_command(&line.program, &line.parameters) { failure.get_or_insert_with(|| OpenFailure { target: OpenTarget::Command(line.program), error }); }`, then `continue`.
- Conditions: the message still names the first failure, and the loop still ends at a cancel. No test: the function needs a shell session, and the change copies the handling nine lines below it. ui-win-2 changes what `show_in_folder` returns to the same function; the two do not conflict.
- Files: `app/work/shell.rs`

### 336. An update check without a network counts as done, so the next one is a day away

- State: fixed
- Review id: `ui-window-app-3`
- Benefit: a Gozler that starts at sign-in before the Wi-Fi is up still hears of a new version at a later start.
- Why: `update_check_due` (`core/model.rs` 830-842) stores `last_update_check = now` before the request. When the request fails, `check_release` (`app/work.rs` 518) gives `ReleaseAnswer::Newer(None)`, the same as "no newer release", and `app/main_window.rs` 3641 ignores it. `check_for_updates` runs only when the window opens (770), so every other start of that day asks nothing.
- Fix:
  1. `ReleaseAnswer::Newer(Option<String>)` becomes `Checked(Option<String>)`, sent only when `latest_release()` gave a reply, and `Unreachable` when it gave none.
  2. `update_check_due(&self, now)` only answers. A new `update_checked(&mut self, now)` stores the time.
  3. In the loop at `app/main_window.rs` 3631, `Checked(newer)` calls `update_checked` and then, with a version, `set_newer_release`. With no version it applies `Accepted::default()`, so the save timer sees the change. `Unreachable` does nothing.
  4. Change the last sentence of the doc of `update_check_due`, and `docs/DESIGN.md` 1339: "at most once a day" becomes "until GitHub answers, and then at most once a day".
- Conditions: at most one request for each start stays true, because only `open` asks. A failed check stays silent (DESIGN 1339). `ReleasePurpose::ServiceVersion` does not change.
- Files: `app/main_window.rs`, `app/work.rs`, `core/model.rs`, `docs/DESIGN.md`

### 337. Show in the status bar's warning menu can open the wrong files

- State: fixed
- Review id: `ui-window-app-5`
- Benefit: Show opens what the person right-clicked.
- Why: `warning_menu` (`app/main_window.rs` 3743) keeps the position `at` while the menu runs its own message loop, and `show_warned(at)` reads the list again afterwards. `warnings` (`core/file_operations/page.rs` 1387) puts "failed" before "interrupted". When the only warning is "interrupted" and a running copy fails a file while the menu is open, position 0 is now "failed", and Show opens those files. `transfer_menu` below it keeps the operation's id.
- Fix: clone `warning.operations` in the block that builds the menu, and on `SHOW` call `self.attend_page(operations)` (`app/main_window/failures.rs` 75). `show_warned` stays for the direct click.
- Conditions: `Model::attend_page` gets ids that can be gone by then, as it does from a notification (`open_notified`). No test: it would need an open menu.
- Files: `app/main_window.rs`

### 338. A folder that Windows refuses to list looks empty in Indexed folders

- State: fixed
- Review id: `ui-window-app-6`
- Benefit: the dialog says that it could not read the folder, not that it has no subfolders.
- Why: `subfolders` (`app/work/indexed.rs` 258-264) returns an empty list when `read_dir` fails, and `listed` (`app/indexed_folders.rs` 219-229) then calls `set_childless`, so the arrow goes and nothing says why. Another person's profile folder is an example: the service indexes it with its own rights.
- Fix:
  1. `Listed::folders` becomes `io::Result<Subfolders>`, and `subfolders` returns the error of `read_dir`. A cancelled listing stays an empty `Ok`.
  2. In the dialog, an error leaves the node `Listing::Listed` and childless, as now, and stores the text in a new `RefCell<Option<String>>`. Do NOT set the node back to `NotListed`, as the finding proposes: `reveal_more` (374-406) calls `list_later` for each folder on the way, `work` calls `reveal_more` at each tick, and a node that is `NotListed` again would be listed again at every tick for as long as a summary row below it is being revealed.
  3. `show_waiting` (279-296) sets the note's text at every tick, so writing the note directly would last one tick. It shows, in this order, the slow wait, the stored text, the hint. `list_later` clears the stored text when it accepts a new listing.
  4. A new text, `indexed_folders.unreadable`: "Couldn't read {0}.\n{1}", with the wording of `message.selection_not_read` in each of the four languages. It has two lines, as the hint has.
- Conditions: the check box of such a folder keeps working. Opening the dialog again lists the folder again.
- Files: `app/work/indexed.rs`, `app/indexed_folders.rs`, the four language files

### 339. The SSD wear window keeps the old number format after a change in Windows' regional settings

- State: fixed
- Review id: `ui-window-app-7`
- Benefit: one line makes the last window follow the format that the others follow.
- Why: the arm `Message::SettingChange { regional_format: true }` (`app/main_window.rs` 6239-6251) replaces `self.numbers` and refreshes the main window, Settings and the File operations page. The wear window's rows are texts that `show_rows` made with the old numbers (`app/main_window/wear.rs` 122-144). A change of the language does call `wear.set_strings` (1066).
- Fix: add `self.wear.set_strings(self.model.borrow().strings(), &self.numbers);` to that arm, with the strings cloned first, because `set_strings` sends messages to controls and window rule 1 forbids a model borrow across them: `let strings = self.model.borrow().strings().clone();`.
- Conditions: `set_strings` keeps the selection and returns at once while the window is closed. The finding's one-line form breaks window rule 1.
- Files: `app/main_window.rs`

### 340. With the function key bar on, its buttons go grey and come back each time a panel reads another folder

- State: fixed
- Review id: `ui-panel-core-2`
- Note on the group: lowered from medium: the bar is off by default, docs/DESIGN.md 1268 and 1812, and nothing works wrongly
- Benefit: the key bar stays still while the person moves through folders.
- Why: `read` (app/main_window/panels.rs 1036) calls `show_panel`, whose `prepare_panel` ends with `update_key_bar` (643). `KeyBar::update_key_bar` (app/main_window/key_bar.rs 89) asks the command table, and `chosen_count` and `focused` (core/panel.rs 3127, 3185) answer "nothing" while `rows_pending()`. So F5, F6 and F8 are disabled in the message of the key press and enabled again in the message of the listing. `rows_pending` also covers the row calculations of a folder with more than 1,000 entries. The presenter paints at the end of an update when no message waits (docs/DESIGN.md 746), so the grey state reaches the screen whenever the reading takes longer than that update. AGENTS.md names "buttons dimmed for that time" as a defect, and `selection_command_disabled` (app/main_window/selection.rs 198) states the right rule for the same bar: "fast work never dims the menus and the key bar". How many frames it shows on a fast disk was not measured.
- Fix:
  1. app/main_window/panels.rs: one method `reading_slow(&self, window, side) -> bool` with the test `folders.waiting(side, Instant::now()) == Some(Waiting::Slow)`. `prepare_panel_message` (667) and `panel_message_clicked` use it in place of their own copy.
  2. `KeyBar` gets `shown: Cell<Option<(List, bool)>>`: the list and the Alt state that the buttons were last set for. `update_key_bar` returns early when all of these hold: the active list is `List::Panel(side)`, that panel's `rows_pending()` is true, neither `reading_slow` nor `slow_list_work(list)` says slow, and `shown` already holds this list and this Alt state. Otherwise it sets the buttons as now and stores the pair.
  3. docs/DESIGN.md, "The key bar", the bullet "A button is disabled when its command is": add "While a panel reads or works out its rows, the buttons keep their state until the work is slow (`core::work::SLOW`), so moving through folders never dims them."
- Conditions:
  - The pair in `shown` is needed: without it, Alt or a change of the active panel during a reading would leave the buttons of the other set or panel. The author's fix named only the side and missed Alt.
  - A press during that time runs `run_command`, which asks the command table again, so it does nothing.
  - No state can stay stale: `on_wake` ends with `poll_work`, which calls `update_key_bar`, and every answer of a reading or a calculation comes through it or through `show_panel`.
  - The menus need no change, because `update_menu` sets them when they open.
  - Do it with or after ui-panel-core-1.
- Files: app/main_window/key_bar.rs, app/main_window/panels.rs, docs/DESIGN.md

### 341. A renamed folder loses its size for a moment, and jumps in a panel sorted by Size

- State: fixed
- Review id: `ui-panel-core-3`
- Benefit: after a rename of a folder, its size and counts stay, and its row does not jump away and back.
- Why: `FolderRows::merge` (core/panel/rows.rs 675-681) turns `Renamed { from, to }` into `from` gone and `to` added. The values that a change keeps are collected in `replaced` by the name of the removed entry (697) and looked up by the new name (745), so the renamed entry gets none. The status line counts it as unknown, and a panel sorted by Size moves it. The next listing cannot help, because `ReadSizes` gives values by name from the same rows. The values are still true, because a rename changes no size. The doc comment of `merge` keeps values for a replaced entry for this reason and names an exception only for the selection.
- Fix: in `merge`, beside `last`, keep `let mut renamed: HashMap<Box<[u16]>, Box<[u16]>>`: the new name and the name the entry had before the batch.
  - `Renamed` arm: `let first = renamed.remove(&from).unwrap_or_else(|| from.clone()); renamed.insert(to.name.clone(), first);`
  - `Gone` arm: `renamed.remove(&name);`
  - at 745: `let given = match renamed.get(&name) { Some(first) if entry.is_folder() => replaced.get(first), _ => replaced.get(&name) };`

  Doc comment: "A replaced folder keeps its size until gozlerd gives it again, and a renamed folder keeps its values under its new name". Test: in `a_batch_keeps_sizes_and_the_selection` (core/panel.rs 4571) add a second batch that renames `Photos` (40) to `Pictures`, which still has 40.
- Conditions:
  - Carry the first name through a chain, as above. The author's fix looked up only the last step and then the entry's own new name. For a swap in one batch (`a` to `tmp`, `b` to `a`, `tmp` to `b`), which Multi-Rename makes, `b` would then show the size of the old `b`, which is wrong.
  - Only folders take the values of their old name. An editor that saves `doc.txt` by renaming `doc.tmp` to it must keep the Writes and Written of `doc.txt`, as now, and not take the empty ones of `doc.tmp`. The author's fix lost them when `doc.tmp` had a row. A renamed file shows no Writes until the next answer, as today.
  - The selection must still not follow a rename by another program (`a_save_with_a_backup_keeps_one_selected`), so `remember` does not change.
  - An answer that gozlerd made before it read the rename still leaves the new name without a size until the next one, as for any new folder.
  - One map entry for each rename, none for each row.
- Files: core/panel/rows.rs, core/panel.rs (test)

### 342. A failed request for folder sizes wipes every size the panel already shows

- State: fixed
- Review id: `ui-panel-core-4`
- Benefit: the sizes stay on screen while the service restarts, for example during an update.
- Why: `accept_sizes` (core/panel.rs 3568) drops an answer that is no `Outcome::Rows` only when the request named entries. For the whole folder (`names: None`) it submits it, and `apply_sizes` (core/panel/rows.rs 273) reads a failure as an empty list, so `give_sizes` sets every folder's size to `None`. `requests.rs` 238 delivers `Outcome::Failed` when the service does not answer, and `on_panel_settled` asks for the whole folder 500 ms after any change in it. A failed live refresh and an expired request keep the sizes, so one rule has two results. docs/DESIGN.md 1779 says "or the service does not run" for "Folder", but no owner decision asks for known sizes to be removed, and the global owner ruling on partial answers asks for the opposite. No test pins it.
- Fix:
  1. In `accept_sizes`, after `panel.sized |= names.is_none()`: an outcome that is not `Outcome::Rows` is retired and returns `true`, whatever was asked. For rows, the test `sizes_change` stays only for a request with names.
  2. `RowChange::Sizes` then holds the rows (`chunk.rows`) in place of `Box<Outcome>`, and `apply_sizes` takes `&[ResultItem]`. Its arm for a failure and the two sentences of its doc comment about a failed answer go.
  3. docs/DESIGN.md, "Folder sizes": in "A size that gozlerd does not know shows "Folder"", write "or the service has not answered since the folder opened" in place of "or the service does not run". In "An accepted size answer replaces the previous sizes", write "A failed or expired request keeps the previously accepted sizes until another answer arrives."
  4. One test: `give_sizes`, then `ask_sizes` and `accept_sizes(.., Outcome::Failed(..))`; the sizes still show.
- Conditions: an answer with rows, also with none, still replaces everything. A first request that fails still sets `sized`, so the folders count as unknown and the sum shows.
- Files: core/panel.rs, core/panel/rows.rs, core/panel/calculation.rs, docs/DESIGN.md

### 343. The status line's sum disappears for a moment after each re-listing when one folder's size is unknown

- State: fixed
- Review id: `ui-panel-core-5`
- Benefit: the sum stays after `Ctrl+R`, a new sort or a file operation in a folder that holds one folder of unknown size.
- Why: `accept_calculated` (core/panel.rs 1735) sets `sized = false` for every listing. A listing of the same folder keeps the known sizes (`ReadSizes`, test `reading_again_keeps_the_folder_sizes`). `apply_panel_update` then asks for the sizes again, and `counts()` (1469) hides a sum with unknown sizes while `sizes_asked` is set and `sized` is not. The text goes from "14 items · (3.4 GB, 1 unknown)" to "14 items" and back. docs/DESIGN.md allows the hidden sum only "until gozlerd first answers the sizes asked for a folder just listed", and the field's doc comment says "since the list was emptied".
- Fix: move `self.sized = false;` from the `Listed` block (1738) into the block `if answer.is_other()` (1728). `clear` keeps its own reset. Extend `the_first_size_wait_ends_only_on_its_reply_or_its_own_expiry`: after the answer, `read_again`, `complete` and `ask_sizes`, `counts().size` still has 1 unknown.
- Conditions: `is_other` is true for every Go, also to the same path, so a folder that was just opened still shows no sum before its first answer (`going_up_sorted_by_size_shows_the_listing_before_its_sizes`).
- Files: core/panel.rs

### 344. With more than 1,000 entries selected, each change of the selection blinks the size in the status line

- State: fixed
- Review id: `ui-panel-core-6`
- Benefit: the size stays in the status line while a large selection grows.
- Why: a change by the person goes through `select_shared` (core/panel.rs 1479), which sets `CountState::Needed` when more than 1,000 rows must be added up. `counts()` (1461) then gives no size, the panel shows that text, and the worker's answer shows the size again (app/main_window.rs 3373). The last review fixed the same blink only for a change of the rows (docs/plans/review-fixes.md 338-341). `counts()` has two readers, both texts in core/captions/panels.rs, so an older value misleads no command.
- Fix: `CountState { Needed(Counts), Running(Counts), Ready(Counts) }`, where the first two hold the last complete counts. `counts()` takes the `Counts` of any state, and the branch that builds one without a size goes. `select_shared` passes on the `Counts` it finds, and `take_count` turns `Needed(old)` into `Running(old)`. Its doc comment says that the last count shows until the new one is there. One test with 1,100 entries: select 1,050 and count them, then select 1,051; before the count, `counts()` gives the old pair of count and size, not a count without a size.
- Conditions: count and size must come from one count, so do not show the new count with the old size. `clear` counts empty rows inline, so another folder never shows the old line.
- Files: core/panel.rs

### 345. Ctrl+Left, Ctrl+Right and Find use the folder being left, and Ctrl+Left or Right can be ignored

- State: fixed. The test shows and leaves another pair of folders in the right panel.
- Review id: `ui-panel-core-7`
- Benefit: the keys act on the folder that the path box names.
- Why: three uses of `panel.folder` without a look at the Go:
  1. `show_in` (core/panel.rs 2612) reads the row of `side` while `side` runs a Go. The row belongs to the folder it leaves, for which `enter` returns `Nothing`.
  2. It answers "`to` shows that folder already" from `target.folder`. The right panel shows `D:\a` and reads `E:\slow`; `Ctrl+Right` on `D:\a` does nothing, and the right panel ends in `E:\slow`.
  3. `enter_search` (2679) drops the reading and searches `panel.folder`. This is real only until `show_reading` runs, at most 0.3 seconds after the folder opened, because that sets `folder` to the new one.
- Fix:
  1. `show_in`: return `None` when `self.panel(side).going_to().is_some()`. Compare with `target.going_to().unwrap_or(&target.folder)`.
  2. Take the lines of `show_reading` that make the opened folder the shown one (replace the route with `Route::Stay`, `arrive`, set `folder`) into one private method of `Panel`, `enter_opened(&mut self, folder: String)`. `show_reading` calls it, and `enter_search` calls it first when the Go's `reached` is `Opened` or `Listed`. In that case the search's `back` is `None`, because the focused name is of the other folder. A folder that was only asked for may not exist, so the search then stays in the shown folder, whose name the list area gives.
  3. One test for case 2: a panel that shows `C:\a` and reads `C:\b` accepts `show_in` to `C:\a`.
- Conditions: `arrive` must run before `clear`, because it reads the focused name for Back.
- Files: core/panel.rs

### 346. Copy and Move go to another folder when the other panel's folder ends in a dot

- State: fixed
- Review id: `ui-panel-core-8`
- Benefit: a copy to a folder named `foo.` goes into `foo.`, not silently into a new `foo`.
- Why: the box opens with the other panel's folder and a `\` (app/main_window/panels.rs 2417). `typed::destination` (core/typed.rs 60) does not expand that part, but then runs `checked` over the whole text, which trims the dots of every name. `D:\foo.\` becomes `D:\foo`, which the engine creates. For a folder such as `D:\aux` the box refuses the folder that the other panel shows. That it is unintended is proven by the sister code: `Synchronize::root` (app/main_window/synchronize.rs) takes the known folder as it is, because its "name can end in a dot that a typed name loses".
- Fix: in `destination`: `let (real, rest) = match typed.strip_prefix(other) { Some(rest) if !other.is_empty() => (other, expand(rest, var)), _ => ("", expand(typed, var)) };`. `into` and `named` read `format!("{real}{rest}")`. Split `checked` into the part that lets a drive start the path and a function `names(rest)` that checks and trims each name. `destination` calls `names(&rest)` after a real folder and `checked(&rest)` without one, and gives `real` and the result joined to `absolute`. In the test `the_folder_and_the_name_the_box_opens_with_are_kept` add `opened_with(r"D:\foo.\", r"D:\foo.\", None)`, which gives `D:\foo.`. docs/DESIGN.md, "Names the person types", last bullet: "a text that starts with it expands, trims and checks only what follows".
- Conditions: `other` always ends in `\`, so `rest` starts at a name. A drive such as `D:` in `rest` must stay refused, which `names` does. A text that the person changed inside the folder part is checked whole, as now.
- Files: core/typed.rs, docs/DESIGN.md

### 347. The focus can land many rows away when a move and a change on the disk arrive together

- State: fixed. `Entry::is`, which only the removed search used, went too.
- Review id: `ui-panel-core-9`
- Benefit: after F6 or F8 in a busy large folder, the focus is on the next entry, and about 20 lines go.
- Why: for a watch batch, `Calculation::run` sets `mapping.reach` to the number of changes plus 1 (core/panel/calculation.rs 221), and `place_of` looks for the neighbours of a focused entry that went only that near (core/panel/rows.rs 497). The bound holds only for the batch itself. The same calculation also applies the taken entries of now (`rows.filter`), and a remap keeps the bound (180-186). In a folder with more than 1,000 entries, `set_taken` answers `Pending` while a batch runs or waits. When 20 selected entries with the focus on the last one then go, the rows after them move up by 19, and the neighbour is outside the 2 rows that `place_of` looks at. It takes a later neighbour that happens to be there.
- Fix: remove `Mapping::reach`, the parameter `near` of `FolderRows::row_of` and of `Panel::row_of`, and the linear search in `row_of` (rows.rs 438-447). `place_of(remembered, changed, up)` looks up the focused name first. When it is gone, it takes the first of the 64 neighbours that shows and whose name is not in `mapping.changed`, then the first that shows at all, then `row.min(last)`. One test: more than 1,000 entries, a batch of one change and 5 taken entries in one calculation, the focus on the last taken one; the focus goes to the entry after it.
- Conditions: the second pass over the neighbours is needed. The author's fix skipped every changed neighbour, so with one neighbour that is written at that moment and no other, the focus would fall on a row number. Build a set of `changed` only when the focused entry is gone. The lookups are at most 64 binary searches, on the worker for a large folder.
- Files: core/panel/rows.rs, core/panel/calculation.rs, core/panel.rs

### 348. While a large Multi-Rename waits to be shown, the window copies all its new names on its own thread again and again

- State: fixed
- Review id: `ui-panel-core-10`
- Benefit: no repeated copy of up to 100,000 names on the window's thread while a large rename ends.
- Why: `interaction()` (core/panel.rs 1567) clones `Awaited` with its `Vec<Name>`, one allocation for each name, for every calculation: each watch batch, size answer and remap. `Awaited::items` (999) counts only `origin`, which is `None` here, so the old copy counts as 0 items and is freed on the window's thread too. The time was not measured.
- Fix: `Awaited::names` becomes `Arc<[Name]>`, and `Awaited::items` adds `self.names.len()`. `await_name` builds `Arc::from([name.clone()])`, `await_names` collects into the `Arc`.
- Conditions: leave out the author's second half (an `OnceLock` that a worker fills). It would move one pass at the moment when the dialog closes, and `Shown::following` (app/main_window/multi_rename.rs 423) copies and walks all rows on the same thread at the same moment. A lazily filled cell in shared state costs more to understand than one pass gives.
- Files: core/panel.rs

### 349. DESIGN.md says that View needs a focused file, but it also works with several entries selected

- State: fixed
- Review id: `ui-panel-core-11`
- Benefit: the table says what `F3` does.
- Why: docs/DESIGN.md 1821 says "the focused row is a file". The code also enables it for more than one chosen entry (core/commands.rs 542), and docs/DESIGN.md says so itself in "The Viewer", "Several files", and in row C38.
- Fix: in the row for View, column "Enabled when": "the focused row is a file, or more than 1 entry is selected"; column "Acts on": "the focused file, or the selected files, in a Viewer (see "The Viewer")".
- Conditions: none.
- Files: docs/DESIGN.md

### 350. When Show in Commander fails late, the focus goes to a panel that nobody sees

- State: fixed
- Review id: `ui-panels-app-2`
- Benefit: after the message, the person goes on typing in Search.
- Why: when the reading for Show in Commander is refused, `show_read` keeps the person in Search (app/main_window/panels.rs 1354) and defers `PanelRefused`. `refuse` ends with `None if !covered => c.list.hwnd().focus()` (1474), and `covered` asks only for the File operations page. In Search the list is hidden, and `Hwnd::focus` calls `SetFocus` without a look at that. The message box had already given the focus back to the right control. The keys then go to the hidden list, where `Enter` opens an entry of a panel that does not show.
- Fix: in `refuse`, replace `covered` by `let shows = self.panel_visible(window);`, which asks for Commander mode and no page, and focus the path box or the list only when `shows`. The comment becomes "Search, or the File operations page, which covers the panel, keeps the focus."
- Conditions: a typed path that was refused in Commander mode still goes back into the path box with the focus.
- Files: app/main_window/panels.rs

### 351. Two dialogs disable the control that has the focus, and the keyboard stops until a click

- State: fixed. ReportList::focus, whose only user was the Favorites copy, became ReportList::hwnd.
- Review id: `ui-panels-app-3`
- Benefit: the Copy, Move and Synchronize dialogs always answer the keyboard, and the rule is written once for four dialogs.
- Why: a disabled control keeps the focus and takes no key; five places in the repository say so. `paint_waits` (app/main_window/transfer.rs 494) disables Run first when it is clear and nothing waits in front, also when Space just cleared it. `enable` (app/main_window/synchronize.rs 200) disables OK after `work::SLOW` of a comparison or a commit, and both boxes during a slow commit, while one of them can have the focus. `invalidate` leaves OK disabled after a refused commit.
- Fix: in win/dialog.rs, beside `set_ok_enabled`: `/// Enables or disables `control`. A disabled control would keep the focus but take no key, so `next` gets it.` `pub(crate) fn set_enabled(control: Hwnd, enabled: bool, next: Hwnd)`, which focuses `next` first when `!enabled` and `control` has the focus. Callers:
  - Transfer, Run first: `next` is the path box.
  - Synchronize, every control of `enable`, OK included: `next` is Cancel while a slow commit runs, else the source box, which is enabled then.
  - Unlock (app/main_window/unlock.rs 263) and Favorites (app/main_window/favorites.rs 172) use it in place of their own copy.
- Conditions: leave `focus_off` in app/settings.rs as it is, against the author's fix: it also serves controls that are about to be hidden, and its callers disable them in other ways. Leave Multi-Rename as it is, because it looks at the edit inside a combo box. In Synchronize nothing is disabled before the work is slow, so the focus does not move before that.
- Files: win/dialog.rs, app/main_window/transfer.rs, app/main_window/synchronize.rs, app/main_window/unlock.rs, app/main_window/favorites.rs

### 352. Load selection clears the selection of another folder when the person went there meanwhile

- State: fixed. The folder and the navigation are both taken before the file dialog opens.
- Review id: `ui-panels-app-4`
- Benefit: a selection made in the new folder stays, and no message counts entries of the old one.
- Why: `load_selection` (app/main_window/panels.rs 2572) captures the folder and reads the file or the clipboard on a thread. `Panels::read` cancels a running rule when the panel goes elsewhere (1039), but not this task. `select_loaded` (2608) starts a rule with `Change::Replace` on the folder that shows now. `Selecting::run` (core/panel/selecting.rs 161) finds no path of that folder, so it clears every entry and reports "Selected 0 of 200". Window rule 10 says that a command acts on what it was given on.
- Fix: `Load` and `Loaded` (app/work/panels.rs) carry `navigation: u64`, taken from `Panels::navigation(side)` at the command. `select_loaded` first compares it with the panel's navigation. When it differs, it gives the answer to `work.retire` and returns, also for a failure, because the folder the command was for no longer shows.
- Conditions: compare the navigation, not the text of the folder, because a person who left and came back made a new selection. `Ctrl+R` and a change on the disk keep the navigation. The list can hold 64 MB of names, so it is not dropped on the window's thread.
- Files: app/main_window/panels.rs, app/work/panels.rs

### 353. Unlock says that a program did not let go, although it ended during the press

- State: fixed
- Review id: `ui-panels-app-5`
- Benefit: Unlock reports success when the program is gone, and one file that cannot be looked up does not keep the program's other files locked.
- Why: `unlock` (app/work/unlock/free.rs 180) ends with a check that turns a failure into success when the program no longer runs. `handles_to(id, &file.path)?` (189) leaves the function before that check, and it fails as soon as the process ended, because it opens it (gozler-winfs holders.rs 391). The same `?` also skips the known handles of every other file, which breaks the ruling "nothing stops the rest".
- Fix: `match gozler_winfs::handles_to(id, &file.path) { Ok(found) if found.is_empty() => result = result.and(Err(WinError { code: SHARING_VIOLATION, context: "unlock (no handle)" })), Ok(found) => handles.extend(..), Err(error) => result = result.and(Err(error)) }`. The comment on a file held without a handle stays at its arm.
- Conditions: use `result.and` for both arms, so the first error is kept, as the loop over `close_handle` does; today the arm without a handle overwrites it. A program that Windows does not let us open still reports its error, because it still runs.
- Files: app/work/unlock/free.rs

### 354. After Settings moves to a monitor with another scale, buttons, texts and the status bar keep the old scale

- State: fixed. Highlight_page takes the two fonts out of their cell while it sends, instead of a shared borrow or an Rc.
- Review id: `ui-dialogs-app-1`
- Benefit: Settings stays readable when it is moved between the laptop's screen and another monitor.
- Why: `WM_DPICHANGED` (win/dialog.rs 436) lets the dialog manager scale the dialog and posts `DEFERRED`, which ends in `SettingsDialog::icons_outdated` (app/settings.rs 2989). That redraws icons and calls `update_apply`, and measures nothing. Three values stay in pixels of the old DPI:
  1. `button_width`, which `make_page` gives to each page made later.
  2. `highlight`, set once in `init`. The next letter typed in Search settings makes `highlight_page` set one of the two old fonts on every caption of every made page.
  3. `status_widths` and `status_layout`, with which `update_apply` > `show_status` > `StatusBar::render` places the bar.
  Microsoft documents (`DIALOG_DPI_CHANGE_BEHAVIORS`, DDC_DEFAULT) that the dialog manager then does "update the font on each control". So the fonts that Settings sets itself, the page headings and the group titles of `set_title_fonts`, are replaced too. Whether each gets its own font scaled or the dialog's font is not documented. The fix below is right in both cases, so the second "Uncertain" point of the author is settled by it and needs no item. `docs/plans/ui-after-install.md`, "DPI and contrast", already requires that "the Settings dialog and its pages scale too".
- Fix: in app/settings.rs:
  1. Add `measured: Cell<Option<Dpi>>`, set in `init`. In `icons_outdated`, when `dialog.dpi()` differs from it, store the new DPI and call a new `measure_again(dialog)` before `redraw_icons`.
  2. Split `add_status_bar`: the half that sets the font of `status.text_controls()`, measures `StatusWidths` and stores `status_widths` becomes `measure_status(dialog)`. The half that creates the bar and makes the dialog taller stays and runs once. `status_widths` becomes a `RefCell<Option<..>>`.
  3. `highlight` becomes a `RefCell<Option<(Font, Font)>>`. Its fonts come from `Font::of(dialog)`, not from the General page's label, because that label can be bold at that moment while a search is active. Every template uses the same font (Segoe UI 9).
  4. `measure_again` runs, in this order: `measure_status`; the two highlight fonts; `set_title_fonts` for each made page; `highlight(&search)` when Search settings holds text; `let width = dialog::size_buttons(dialog, self); self.buttons_sized(dialog, width)`, as `apply_ready` does after Show icons changed.
  5. Push every replaced font to `self.fonts`, which lives until the dialog ends, so no control uses a deleted font.
  Correct the comment of `DialogProc::buttons_sized` ("Runs once, after init"), which is already false.
- Conditions: a colour change also reaches `icons_outdated` and must move nothing; the DPI comparison takes care of that. No borrow of `highlight`, `status_widths` or `fonts` may be held across `set_font` (window rule 1): `highlight_page` needs its fonts while it sends, so take a shared borrow there only if nothing can replace them meanwhile, or keep them in an `Rc`. No test: the check is by eye and is on the After install list.
- Files: app/settings.rs, win/dialog.rs

### 355. On Failures, a quick click on Folder and back on Reason leaves the files grouped by folder

- State: fixed. With the test the_last_click_on_a_grouping_decides.
- Review id: `ui-dialogs-app-2`
- Benefit: the last click counts, also with a long list of failed files.
- Why: `Page::on_control` (app/file_operations/page.rs 2119-2127) sends `Change::Regroup` only when the clicked grouping differs from `self.lists().by_folder()`, the grouping of the last sheet. With more than 1,000 items the sheet comes from a worker. Until it arrives, a click back to Reason equals the old sheet, so nothing is sent. The sheet of the first click is then current, and `show` (1222-1225) sets the option buttons from it, so Folder is on again. `fold` (1698) names the same trap in its comment and avoids it.
- Fix: in `on_control`, always run `self.pressed.set(None); self.change(Change::Regroup { by_folder });`. In core/file_operations/page.rs, the `Change::Regroup` arm does nothing when `self.choice.by_folder == by_folder`; otherwise `mark(None)` and `regroup`, as now. Without that guard, a click on the option that is already on would clear the marked files and turn the selected groups into their operations (`Choice::regroup`). Test in core/file_operations/page/tests.rs, beside `a_folder_group_holds_every_file_below_it`: Regroup to folder and back before one `follow` gives a sheet by reason; a Regroup to the same grouping keeps the marked files. It watches that the last click wins and that a click on the option that is on loses no selection.
- Conditions: the access key still moves the focus to the groups (2129-2131).
- Files: app/file_operations/page.rs, core/file_operations/page.rs, core/file_operations/page/tests.rs

### 356. Editing or removing a shortcut found with Find selects another command

- State: fixed. The DESIGN sentence is in "The command list".
- Review id: `ui-dialogs-app-3`
- Benefit: after a change the person still sees the command that they changed, and a second Remove cannot take a shortcut from another command.
- Why: `command_rows` (core/shortcuts.rs 91) keeps a command whose place or keys contain the text of Find, and DESIGN gives `ctrl+e` as an example. After `edit_shortcut` or `remove_shortcut` (app/settings.rs 2735, 2787) the edited command no longer matches. `fill_commands(Some(command))` then selects the first remaining row, `edit_shortcut` calls `fill_keys(position)` and its "moved here from" balloon for that other command, and Remove acts on `selected_command()`, which is now the other one.
- Fix: a helper `fill_changed(command)` that both functions call instead of `fill_commands(Some(command))`: it runs `fill_commands(Some(command))`; when `self.selected_command() != Some(command)`, it empties the Find box inside `self.filling(..)` and runs `fill_commands(Some(command))` again. DESIGN already has this rule for the search of the whole dialog: a refused setting "empties the search when the search left that page out". Add one sentence to "The command list" in DESIGN: a change that takes the command out of Find's result empties Find.
- Conditions: typing in Find, sorting and Apply keep `fill_commands(self.selected_command())`. The `EN_CHANGE` of the emptied box is ignored while `filling` is set (`DialogMessage::Edited if self.filling.get()`).
- Files: app/settings.rs, docs/DESIGN.md

### 357. New folder's balloon about a forbidden character stays while the person types a valid name

- State: fixed. The written fix would hide and show the balloon again at each forbidden character, because the cleaned text sends a nested change; NameCharacters ignores that change, for New folder and for Rename, which flashed the same way.
- Review id: `ui-dialogs-app-4`
- Benefit: the balloon goes when its reason is gone, as in Rename.
- Why: `NewFolder::message` (app/dialogs.rs 561-572) shows the balloon when `refuse_characters` removed something, and nothing in `NewFolder` ever hides it. It is a tracking tooltip, and Microsoft documents that "tracking tooltips remain visible until they are explicitly closed by the application". Rename hides its balloon in the same case (app/main_window/rename.rs 141), and Custom date and Custom size hide theirs at each edit.
- Fix: in the `Edited` arm: when `refuse_characters(name)` is true, show the balloon; else hide it.
- Conditions: `refuse_characters` sets the text, which sends a nested `EN_CHANGE` that hides first, and the outer call shows after it. Do it together with ui-dialogs-app-10, which changes the same lines.
- Files: app/dialogs.rs

### 358. One account that Windows cannot name quickly keeps the names of all the others away

- State: fixed. The task takes one SID instead of the first of a list, so the caller picks it; the behavior is as written.
- Review id: `ui-dialogs-app-6`
- Benefit: known account names show although one of them waits for a domain controller.
- Why: `read_account_names` (app/work/settings.rs 437) looks up all SIDs in one task and answers at the end. The case is worse than the finding says: the task is `background()`, and `Task::tick` cancels a background task after 10 seconds (`BACKGROUND_LIMIT`, core/work.rs 19). The answer is then thrown away, so names that were already found never show. That is the case of the owner's ruling "Give the partial answer".
  The second half of the finding, the drive names of `read_labels`, is left out. `GetVolumeInformationW` asks a mounted volume for its label, and nothing shows that this waits for a drive to spin up. A fix there needs a second way to merge labels, because `accept_labels` replaces the whole list.
- Fix: one lookup for each task, with no channel. `account_rows` (app/main_window/settings.rs 529) already asks for every SID that has no name yet, and each accepted answer makes the open dialog fill the list again (`take_account_names_changed` > `fill_visibility`). So `read_account_names` looks up only the first SID of its input and returns that one pair; the refill asks for the rest. Change the answer type to `(String, Option<String>)`, simplify `take_account_names` and `accept_account_names` to one pair, and say in the comment of `account_names` that each answer makes the page ask for the next.
- Conditions: a SID that Windows does not know is stored with `None`, so it is not asked again and the chain ends. A lookup that expires after 10 seconds stops the chain until the page fills again; the names before it stay. About the same number of lines as now.
- Files: app/work/settings.rs, app/main_window/settings.rs, app/main_window.rs

### 359. "Unsaved changes" goes away while Windows asks for permission

- State: fixed
- Review id: `ui-dialogs-app-7`
- Benefit: the status bar tells the truth while a save waits.
- Why: `show_status` (app/settings.rs 1879) reads "changed" from whether Apply is enabled. `update_apply` (1750) also disables Apply once a save has run for 3 seconds. DESIGN, "Status bar", says that the part shows "Unsaved changes" while the edited settings differ from those last applied.
- Fix: `let changed = self.draft.borrow().can_apply();` in `show_status`.
- Conditions: `can_apply` is the owner of this rule and `update_apply` uses it. No caller holds a mutable borrow of `draft` when it calls `show_status`.
- Files: app/settings.rs

### 360. A paused copy whose total is unknown shows the bar of the copy before it

- State: fixed
- Review id: `ui-dialogs-app-8`
- Benefit: no nearly full bar beside "Total unknown".
- Why: in `ProgressRow::show` (app/file_operations/page.rs 227-241) a measured bar sets `moving` to false. When the row then shows a paused operation without a total, `runs` is false as well, so `moving` does not change and nothing touches the bar. It keeps the fill of the operation before. `Page::at_work` gives this order of events: a running copy goes first, and when it ends, a started and paused one takes the row. The transfer summary has the same gap: `set_moving(false)` (win/status_transfer.rs 321, win/controls.rs 1866) stops the movement and leaves the position.
- Fix: a bar without a total that does not run is an empty measured bar.
  - `ProgressRow::show`, `Some(Bar::Moving)`: when `runs`, call `set_moving(true)` only if `moving` was false; otherwise set `moving` to false and call `self.bar.set_measured(0, 1)`.
  - win/status_transfer.rs, `JobProgress::Unmeasured`: `set_measured(0, 1)` when `caption.paused`, else `set_moving(true)`.
- Conditions: `set_measured` returns early when the bar already stands there, so a poll sends nothing. Resume starts the movement again in both places. `GapBar` does not change.
- Files: app/file_operations/page.rs, win/status_transfer.rs

### 361. A balloon stays over other programs and does not move with its dialog

- State: fixed
- Review id: `ui-dialogs-app-balloon`
- Benefit: no balloon over another program after `Alt+Tab`.
- Why: `Balloon` is a `WS_EX_TOPMOST` tooltip with `TTF_TRACK | TTF_ABSOLUTE` (win/controls.rs 1472-1534). Microsoft, "How to Implement Tracking Tooltips": "Tracking tooltips remain visible until they are explicitly closed by the application", and with `TTF_ABSOLUTE` the tip stays at the given pixel. win/dialog.rs handles neither `WM_ACTIVATE` nor `WM_MOVE`. So a refusal in Custom date, Custom size, New folder, Edit names, Settings or the shortcut dialog stays on the screen when the person switches to another program or drags the dialog. The balloon of Rename is not affected by a switch, because its box closes when it loses the focus.
- Fix: add `fn balloon(&self) -> Option<&Balloon> { None }` to `DialogProc`; the six dialogs return theirs. In `procedure` (win/dialog.rs), at `WM_ACTIVATE` with `WA_INACTIVE` and at `WM_MOVE`, hide it and return 0, so the dialog manager still does its own work.
- Conditions: after ui-dialogs-app-10. The next refusal shows the balloon again.
- Files: win/dialog.rs, app/dialogs.rs, app/settings.rs, app/main_window/multi_rename/asks.rs

### 362. Open file location opens the wrong folder when the panel's entry is just gone

- State: fixed
- Review id: `ui-win-2`
- Benefit: the person is told that the file is gone, instead of seeing the folder above.
- Why: `show_in_folder` (win/shell.rs 412) leaves out each entry that `ILCreateFromPathW` cannot name. With none left it calls `SHOpenFolderAndSelectItems(folder, [], 0)`, and Microsoft documents that a count of zero "opens the parent folder and selects that item". The call succeeds, so no message shows. `Invocation::Entries` (app/work/shell.rs 513) checks the entries only for `List::Search`. A watched panel removes a deleted row at once, so this needs a folder that Windows cannot watch, such as some shares, or a very recent delete.
- Fix: in `show_in_folder`, when no list could be made, free `folder` and return `io::ErrorKind::NotFound`. In `act_on_entries`, report the failure of `show_in_folder` with the first entry's path instead of the folder's: `OpenFailure::of_path(entries.swap_remove(0), error)`. An entry whose folder is gone is gone too, so the text is true in both cases.
- Conditions: when some entries exist, they show and the missing ones stay unmentioned, as now; a second message for them is not worth the code. Every `ITEMIDLIST` is still freed.
- Files: win/shell.rs, app/work/shell.rs

### 363. Close in Unlock does not show the question of a minimized program

- State: fixed
- Review id: `ui-win-3`
- Benefit: the person sees the question that Unlock waits for.
- Why: `close` (app/work/unlock/free.rs) brings the program's window forward once and then waits without a limit. `bring_forward` (win/programs.rs 110) calls only `SetForegroundWindow`, which activates a minimized window and does not restore it; `Hwnd::bring_to_front` calls `ShowWindow(SW_RESTORE)` first for that reason. A program that asks inside its own minimized window therefore stays in the taskbar.
- Fix: in `bring_forward`, when `IsIconic(window)`, call `ShowWindowAsync(window, SW_RESTORE)` before `GetLastActivePopup(window)` is set to the foreground. Only the window itself needs it: restoring it also shows the dialogs that it owns.
- Conditions: `ShowWindowAsync`, not `ShowWindow`, because the other program can be busy. What a given program does with its question while it is minimized can be seen only in a run.
- Files: win/programs.rs

### 364. The two boxes for Show Search and Show Commander swallow a key such as `;` and say nothing

- State: fixed
- Review id: `ui-win-4`
- Benefit: both ways to set a shortcut on the Keyboard page answer the same key in the same way.
- Why: `capture_hook` (win/shortcut.rs) takes every key but the modifiers, `Tab`, `Esc`, `Print Screen` and `Enter` alone. `captured` gives `None` for a key without a name, and win/dialog.rs 663 turns that into `DialogMessage::Other`. The command dialog answers the same key with `settings_keyboard.unsupported`, and DESIGN describes that only for the command dialog.
  Two corrections. First, `ShowShortcut::pressed` gives `None` only for `Win+L`, because a key with too few modifiers becomes `Ctrl+Alt` and the key. DESIGN says that the box ignores `Win+L`, and the text "Use a letter, a digit or a function key" would be wrong for it. So that case stays silent. Second, `SettingsDialog::message` hides the balloon and shows it again for each message, so a held key would make it flash.
- Fix: `captured` returns `(usize, bool, Option<Keystroke>)`, and `DialogMessage::KeysCaptured` carries `keystroke: Option<Keystroke>`. In the `KeysCaptured` arm, after the token check, `None` puts `settings_keyboard.unsupported` in `self.note` at the box of `mode`; `Some` calls `keys_captured` as now. The text exists in the four languages. DESIGN, "The box takes the Windows key as it is pressed": add that a key that no shortcut can be, such as `;`, leaves the box as it is and a balloon says which keys work.
- Conditions: after ui-dialogs-app-10, whose `Balloon` leaves an equal balloon alone, so a held key does not flash.
- Files: win/shortcut.rs, win/dialog.rs, app/settings.rs, docs/DESIGN.md

### 366. The notification of failed files is lost when Explorer is too busy to add the icon

- State: fixed
- Review id: `ui-win-6`
- Benefit: the person hears of failed files also when Explorer restarts at that moment.
- Why: `Work::start` (app/work/tray.rs) takes the notice out of `desired`. `Session::update` (win/tray/work.rs) returns before it reaches the notice when `add` failed five times or the icon did not load, and the notice is dropped. `restart` after `TaskbarCreated` adds the icon with no notice, and `failures` stays `Sent`, so an icon without a text stays until the window shows.
- Fix: `Session` gets `notice: Option<Notice>`. `update` stores `update.notice` there when it is `Some`, before the first early return and after the `enabled` check. After the icon is `Shown`, it takes the notice and sends it. `remove` clears it.
- Conditions: `withdraw_failures` sends an empty notice, which replaces the kept one, so no old text shows after the person saw the window. A notice that was sent is not sent again after a later restart of Explorer, as now.
- Files: win/tray/work.rs

### 367. In Search, files that get one name can end as `photo (2) (2).txt`

- State: fixed
- Review id: `ui-layout-core-2`
- Benefit: the names count 2, 3, 4 when the folder already holds the wanted name.
- Why: `rename` (`src/app/main_window/multi_rename.rs:1313-1328`) sends the preview's numbered name. The engine numbers from the name it was asked for (`crates/gozler-fileops/src/renames.rs:120-130`). In Search the preview does not know the folder. Example: three found files of one folder get the name `photo.txt`, and that folder already holds a `photo.txt`. The preview sends `photo.txt`, `photo (2).txt`, `photo (3).txt`. The engine finds `photo.txt` in use and gives the first file `photo (2).txt`. The second file asked for that name, so it gets `photo (2) (2).txt`. So no rare `photo (2).txt` on the disk is needed. DESIGN.md says that a taken name gets the first free numbered name.
- Fix:
  1. In `Outcome::New`, replace `numbered: bool` with `asked: Option<String>`: the name before numbering, `Some` only for a numbered row. `Counts::of` counts `asked.is_some()`. `number` puts the old name there when it numbers.
  2. Add `Outcome::asked()`, which gives `asked`, else the name. `rename` sends that; `renames()` and `name()` stay as they are for the list, `following` and Next step.
  3. In `rename`, put the rows that failed before (`Outcome::Failed`) first in the batch, then the others in the list's order. `number` lets failed rows claim their names first (`:869-874`), so the engine must see them first too, or it gives an unfailed row the name that the preview kept for the failed one. `submitted` already maps each entry to its row, so the order is free.
  4. DESIGN.md, "Start!": "in the list's order" becomes "the rows that failed before first, then the others in the list's order", and one sentence says that a numbered row is sent with the name before numbering, so the engine counts from it.
  5. Extend `numbering_of_equal_names_and_names_in_use` with the asked name of one numbered row.
- Conditions: with a known folder the engine gives the same numbers as the preview, because both walk the rows in one order, take the first free number from 2, and treat a name that a row of the batch gives up as free. A row whose own name is its first free number is not in the batch, and the engine then finds its name in the folder's listing. A failed row keeps the name it showed, as DESIGN.md says. Do it after ui-layout-core-1, which touches the same functions.
- Files: `src/core/multi_rename.rs`, `src/app/main_window/multi_rename.rs`, `docs/DESIGN.md`

### 368. A file whose own name Windows reserves, such as `aux.h`, shows as a problem although nothing renames it

- State: fixed
- Review id: `ui-layout-core-3`
- Benefit: the dialog no longer opens with "1 can't be renamed" for a file that the person did not try to rename.
- Why: `Source::outcome` (`src/core/multi_rename.rs:773-784`) runs `checked` before it compares the result with the row's name. `typed::entry_name` refuses `aux.h`, because the part before the first dot is a device name. A name that ends in a space is trimmed, so it gets a new name with the default fields. DESIGN.md: a row whose result equals its name keeps its name and is not counted.
- Fix: after `made` is known, return `Outcome::NoChange` when `made == row.name`, before `checked`. Keep the later comparison, because trimming can also lead to the own name. Add one row `aux.h` with the default fields to `a_folder_keeps_its_dots` or a test beside it, expecting `NoChange`.
- Conditions: the finding also names a file that ends in a dot. This fix does not reach it: for `foo.` the masks give `foo` with an empty extension, and the dot is lost in `joined`, before the comparison. Leave that case; the preview shows the new name, and such a file is very rare. One string comparison for each row.
- Files: `src/core/multi_rename.rs`

### 369. Multi-Rename can open with its title bar above the screen

- State: fixed. A dialog whose size stays is moved too when it opens partly outside the work area.
- Review id: `ui-layout-core-4`
- Benefit: after use on a large monitor, the dialog opens whole on the laptop's screen.
- Why: `buttons_sized` (`src/app/main_window/multi_rename.rs:2556-2571`) limits the saved size only from below and grows the rectangle around the centre that `DS_CENTER` gave it. With a saved height above the work area, the top is negative. `closed` (`:2635-2641`) also saves the size of a maximized dialog, which is a few pixels larger than the work area on every side, so even on the same monitor the next opening cuts the top. No later code moves the dialog back.
- Fix: `src/win/dialog/message.rs:443-450` already holds the rule, as the closure `centred`: centre a length on another one, then keep it inside the work area, with the start edge winning. Move it to `src/core/layout.rs` as `fn centred(size: Size, around: Rect, area: Rect) -> Rect`, with the present treatment of an empty area, and call it from both dialogs. In `buttons_sized`, first limit the size: `width.min(area.width).max(minimum.width)`, and the same for the height, while `area` is not empty; `area` is `dialog.work_area()` and `around` is `outer`.
- Conditions: the minimum wins over the work area, and the top left corner then stays on the screen. Message boxes keep their places. Do it with ui-layout-core-6 or before it.
- Files: `src/core/layout.rs`, `src/win/dialog/message.rs`, `src/app/main_window/multi_rename.rs`

### 370. "Delete…" in the list of saved renames does nothing while no saved rename is chosen

- State: fixed
- Review id: `ui-layout-core-5`
- Benefit: the person learns what to do, instead of a command that seems broken.
- Why: `show_saved` (`src/app/main_window/multi_rename.rs:812-841`) always lists the command, and `delete_saved` (`:1894-1917`) does nothing when `state.chosen` is `None`. That is the state at each opening of the dialog, so F2 and then Delete… is the direct way there.
- Fix: do not hide the item. Windows sends `CBN_SELCHANGE` also for each arrow key in the open list, and `select_saved` then calls `show_saved`. A list whose items differ is emptied and filled again (`DropDownList::set_items`, whose comment says that only unchanged items keep an open list open). So with the proposed fix, the first step from (Default) to a saved rename would refill the list under the person's hand. Instead, in `delete_saved`, when nothing is chosen, show `dialog::info_box(dialog, text, title)` with the title `multi_rename.delete_title` and a new text `multi_rename.delete_none`, then `show_saved` as now:
  - en "Choose a saved rename in the list first, then choose Delete…."
  - es "Elija primero un cambio de nombre guardado en la lista y después Eliminar…."
  - nl "Kies eerst een opgeslagen naamwijziging in de lijst en daarna Verwijderen…."
  - tr "Önce listeden kayıtlı bir adlandırma seçin, sonra Sil… öğesini seçin."
  Add one sentence to DESIGN.md, "Saved renames": while none is chosen, Delete… says to choose one first.
- Conditions: `run_saved` already waits until the list has closed, so the box opens over the dialog alone. No item moves.
- Files: `src/app/main_window/multi_rename.rs`, `resources/{en,es,nl,tr}.json`, `docs/DESIGN.md`

### 371. In a low results list, the buttons under the message lie over the inspector or the status bar

- State: fixed
- Review id: `ui-layout-core-12`
- Benefit: Clear filters, Search everywhere and the service fixes stay whole and clickable at the smallest list, as in Commander mode.
- Why: `compute_search` (`src/core/layout.rs:1752`) lets the list shrink to four rows, 88 px at 100 % with a 15 px font. `MessageArea` (`:693-776`) limits the text to the list but not the buttons. A message of two lines and one row of buttons ends at 22 + 12 + 30 + 14 + 26 = 104 px. The splitter lets the person make the list that low, and the smallest window has it. DESIGN.md already sets the rule for a panel: "The recovery buttons fit the panel at its minimum size, wrapping when needed", and `compute_commander` (`:1477-1498`) implements it.
- Fix: move the block of `compute_commander` that computes `recovery_buttons` and the new `list_min_height` into one function `list_min_height(width: Px, captions, dpi, font_height) -> Px`: four rows, or a header, two lines of message, two buttons wrapped at `width` and a margin, whichever is more. Commander calls it with `panel_min_width`. Search calls it twice: with the list's real width for the list and the inspector's room, and with `LIST_MIN_WIDTH` for `min_client`. Give the check of the message buttons in `the_commander_panels_share_the_window` a small function, and call it from `every_control_fits_without_overlap` too. That test's check of the list height (four rows) stays true.
- Conditions: the finding's "about 20 px" is wrong. At 100 % the lowest list grows by 28 px while the two buttons share a row, and by 62 px at a width of 300 px where they wrap. With the real width, a normal window loses only the 28 px of the inspector's greatest height. The list's message buttons are at most two (`message_buttons: [Button; 2]`). A message of three or more lines can still pass the list, as in Commander.
- Files: `src/core/layout.rs`

### 372. Progress bars that stand side by side in the status bar have two heights

- State: fixed
- Review id: `ui-layout-core-13`
- Benefit: the bars of an index build and of a copy look the same.
- Why: a job's and an index build's bar take `PROGRESS_HEIGHT`, 12 px (`src/core/layout.rs:213, 2060-2065`). The transfer's bar is `Dip(10)`, written twice (`src/core/status_transfer.rs:218, 220`). DESIGN.md, "Spacing" (owner decision): named constants, so the same thing has the same size in every window. No document or comment gives a reason for 10.
- Fix: use `layout::PROGRESS_HEIGHT` in both places. In `src/core/layout.rs:2033`, name the `Dip(220)` as `JOB_TEXT_MAX_WIDTH`, "The most room that the smallest window plans for a running job's text", and use it in the test at `:2207`.
- Conditions: the bar stays centred, and the yellow piece (`GapBar`) takes its height from the same rectangle. `BAR[1]`, also 220, is another fact and stays.
- Files: `src/core/status_transfer.rs`, `src/core/layout.rs`

### 373. In dark mode on Windows 10 and on Windows 11 before 24H2, the toolbars in the status bar get no ground to draw on

- State: fixed. The DESIGN sentence stands after "Windows still draws every pixel", which would otherwise be false.
- Review id: `ui-controls-win-1`
- Benefit: dark mode on those Windows versions, which an owner ruling promises, has the fix that 01ff808c made for the newer ones.
- Why: `status_bar_procedure` (`src/win/controls/status_bar.rs:355-370`) answers every `WM_ERASEBKGND` with 1 while `status_colours()` gives a value, before the arm at 378 that serves a toolbar's DC. That later arm exists because a toolbar asks for its ground with this message alone (its comment, and the commit message). So on those versions nothing is drawn into the toolbar's DC, and the toolbar draws over what was there.
- Fix: in the first block:
  `WM_ERASEBKGND => { if WindowFromDC(HDC(wparam)) != hwnd { bar.paint(HDC(wparam), colours); } return LRESULT(1); }`
  with the later arm's SAFETY comment. DESIGN.md, "Dark mode is full", after "has the bar draw its parts into that request too": add "and Gozler's own paint does it where Windows has no dark bar".
- Conditions: the bar's own erase must keep drawing nothing, because `WM_PAINT` draws it whole. `paint` keeps its one caller, so `win::painting` needs no new entry. This PC has the newer style, so the owner cannot see the change here; the exact wrong pixels are derived, not seen.
- Files: `src/win/controls/status_bar.rs`, `docs/DESIGN.md`

### 374. A message box moved to a monitor with another scale keeps its icon at the old size

- State: fixed
- Review id: `ui-controls-win-2`
- Benefit: the icon matches the text after the move. Low value: a message box is seldom moved between monitors.
- Why: `Showing::init` (`src/win/dialog/message.rs`) loads both icons at the DPI of the opening. The controls are `SS_ICON | SS_CENTERIMAGE` (`resources/gozler-ui.rc:653, 657`), so the icon keeps its own size in the scaled control. Windows documents that the dialog manager scales the font, size and position of the controls; an icon is not in that list. `icons_outdated` (`:281-287`) renews only the buttons' icons.
- Fix: one method `show_icons(&self, dialog)` with the two `show_icon` calls at `dialog.dpi()`, called from `init` and from `icons_outdated`. The footer's icon shows when the control `MessageFooter` still exists (`item(dialog, …)`), not when `message.footer` is `Some`: `fill` also removes the footer for an empty text.
- Conditions: `show_icon` sets the new icon before anything is freed, and `self.icons` frees all of them when the box closes. It runs on a change of scale and of the system colours.
- Files: `src/win/dialog/message.rs`

### 375. An error box makes no sound, while Windows' own does

- State: fixed. With answer C: `error_box` plays the sound; questions and information play none.
- Review id: `ui-controls-win-sound`
- Benefit: a failure is heard when the person looks elsewhere.
- Why: true. No `MessageBeep` exists in the crate, and `src/win/dialog/message.rs` draws its own box, while Windows' `MessageBox` plays the system sound of its icon. No document says whether silence is wanted. This is a product choice.
- Fix: if the owner says yes, `report` calls `MessageBeep` for the error icon before the box shows. It returns at once.
- Conditions: question for the owner: "Should Gozler play Windows' error sound when it shows an error box?" Recommended answer: yes for error boxes, and no sound for questions such as Delete, because the person has just asked for them.
- Files: `src/win/dialog/message.rs`

### 376. A list of names that Multi-Rename loads correctly can select nothing in Load selection from file

- State: fixed
- Review id: `dup-2`
- Benefit: one reader for a text file of names, so both commands take the same files.
- Why: `names_text` (`core/multi_rename.rs` 435) reads UTF-16 of either byte order after its mark. `decoded` (`core/panel/selecting.rs` 289) knows only the mark `FF FE`; a file saved as "UTF-16 BE", which Notepad offers, is read as UTF-8, and every name then holds NUL characters. DESIGN 1740 and 2225 promise UTF-16 after its mark for both. Both also do it for the same reason, a list of names one per line. The reads differ too: Load selection stops at 64 MiB (`LIST_LIMIT`), and `read_names` (`app/work.rs` 483) reads a file of any size into memory.
- Fix: the finding puts the function in `core/text.rs`, but that file owns the window's own texts and languages. Its place is `core/panel/selecting.rs`, beside `listing`, which writes this file; Multi-Rename already uses `core::panel` for `stem`.
  1. Move `names_text` with its doc comment there in place of `decoded`, export it from `core/panel.rs` 57 in place of `decoded`, and say in its comment that Load selection and Load names both read with it. `UTF8_BOM` stays for `listing`.
  2. `app/work/panels.rs` 381 and `app/work.rs` 488 call it.
  3. `read_names` reads with `shell::read_capped(&path, panels::LIST_LIMIT)`; make `LIST_LIMIT` `pub(super)` and let its comment name both commands.
  4. Tests: `a_saved_selection_loads_back_and_other_programs_lists_load` (`core/panel.rs` 3785) calls `names_text` and gets one big-endian case. `a_names_file_in_utf16_reads_as_text` (`core/multi_rename.rs` 1720) goes, because it would test the same function twice.
- Conditions: UTF-8 and little-endian UTF-16 read as today. A names file above 64 MiB is refused with "Couldn't read big.bin: invalid data", the text that Load selection already gives. About 14 lines go.
- Files: `core/panel/selecting.rs`, `core/panel.rs`, `core/multi_rename.rs`, `app/work.rs`, `app/work/panels.rs`

### 377. The filter Pictures leaves out picture files that the search `image:` finds, and so do Audio, Archives, Videos, Documents and Executables

- State: fixed. With answer F: one list, that of the type functions.
- Review id: `dup-3`
- Benefit: a filter and the search function of the same name find the same files, from one list.
- Why: `Kind::clause` (`core/query.rs` 227) has lists of its own from October (54b1f147). `SEARCH_FUNCTIONS` (`crates/gozler-core/src/query/parse.rs` 766-831) got Everything 1.5's lists in December (b0708e06). So Pictures hides `.heif`, `.avif`, `.jfif` and `.psd`, Videos hides `.3gp`, `.mts` and `.vob`, and nothing says so. In Everything there is one definition: its help (voidtools.com, "Searching") says that `audio:`, `doc:` and the others stand for the search of the filter. AGENTS.md rules that search behaves as Everything does. DESIGN 226 calls the lists "Everything's own extensions", and DESIGN 1220 says of the filter only "from one table in `core`".
- What still needs the owner: Everything's lists are wide. `doc:` holds source and web files (`c`, `cs`, `h`, `js`, `json`, `html`, `ini`, `xml`), and `video:` holds `ts` and `mod`, so on a PC with source code Documents and Videos also show those files, TypeScript included.
- Question for the owner: "May the Kind filters use the same lists as `audio:`, `zip:`, `doc:`, `exe:`, `image:` and `video:`, as in Everything? Pictures then also shows .heif, .avif and .psd, and Videos .3gp and .mts. But Documents then also shows source and web files such as .c, .js and .json, and Videos shows TypeScript's .ts files. The other choice is to keep the shorter lists and only add the missing picture, audio, video and Office types to them." Recommended: yes, one list. It is what Everything does, and two lists drift apart again. The owner should say no if Documents without source code matters more to them.
- Fix, after a yes:
  1. `Kind::clause` gives `audio:`, `zip:`, `doc:`, `exe:`, `image:` and `video:`; its six lists go.
  2. `parse.rs`: add `xz;zst;iso` to `zip:` and `com` to `exe:`, so no filter loses a type. Help of `zip:`: "Archives, by Everything 1.5's list of extensions such as zip, 7z and rar, and also xz, zst and iso; …". Help of `exe:`: add `com` to the types it names.
  3. `docs/DESIGN.md` 226: "each is an `ext:` list of Everything's own extensions, and `zip:` also has xz, zst and iso, and `exe:` com". 1216: the example `ext:mp3;wav` becomes `audio:`. 1220, the row Kind: "`folder:`, `file:`, or the type function of the kind, such as `audio:`".
  4. Test `each_filter_group_searches_as_its_gozler_query` (`core/query.rs` 805): the literal `documents` becomes `doc:`, and the later assertion `documents.len() == 14` (912), which the finding missed, becomes 71.
- Conditions: `ext:` and the type functions both become `Test::Extension`, so a candidate runs the same kind of test against a longer list, as a typed `doc:` does today. The filter stays a clause of its own, so a typed `ext:` still narrows it. The lists have 40, 46, 71, 10, 34 and 75 entries after the change, so the longest filter leaves 181 of the 256 terms for the typed text; today it leaves 242. The query on the pipe does not change its form. In the same file as core-search-1 and core-search-2; independent of them.
- Files: `core/query.rs`, `crates/gozler-core/src/query/parse.rs`, `docs/DESIGN.md`

## Cleanup (simpler code)

### 378. Remove the parts of the compare window's commands that no menu, key or button uses

- State: fixed
- Review id: `ui-docs-app-14`
- Benefit: the command list says what the window has, and four languages lose three texts that nobody sees.
- Why: `item` is called only for Undo, Copy, Paste, Select all, the two copies, Resync, Swap, Two-line list and the encodings, and `tip` only for
  Next, Previous, Find, Find next and Save. `CompareCommand::Close` is made nowhere: `KEYS` maps `Esc` to `CompareKey::Cancel`, and the
  title bar sends `Message::Close`. `compare.edit_mode`, `compare.next_in_line` and `compare.previous_in_line` occur only in `label`.
- Fix: delete `Close`: from the enum, `FIXED` (26 entries), `label`, `keystroke`, `glyph`, `command_state`, `on_command` and `held_close`, which
  becomes `key == CompareKey::Cancel`. Delete the glyph arms of Find and Compare and the mark arms of Text, Hex, EditMode, OnlyDifferences and
  AboveEachOther. In `label`, the commands that show no name (Compare, FindPrevious, EditMode, NextInLine, PreviousInLine, Text, Hex, OnlyDifferences,
  AboveEachOther, the three zooms) share one arm that names each of them and is
  `unreachable!("only a command in a menu or on a button with a tooltip shows a name")`. This keeps the match exhaustive and needs no
  `Option` with an `expect` in two callers. Delete the three texts in en, es, nl and tr.
- Conditions: the command IDs are not saved. The keys keep working, because `KEYS` does not use `label`. The arm must not be `_`, so a new
  command still has to choose. Do it with ui-docs-app-18, which takes the check state of Hex out of `command_state`.
- Files: src/core/compare_window.rs, src/app/compare.rs, resources/{en,es,nl,tr}.json

### 379. `compare_files` writes the same call to compare as Hex five times

- State: fixed. The one-line call is the method `Comparison::as_hex` in place of a closure.
- Review id: `ui-docs-app-15`
- Benefit: the reasons for Hex read one under the other.
- Why: true, and there are five calls, not four: LargeBytes, LargeBytes after the file grew, NotText, chosen Hex, ManyLines. Only `stamps` and
  `note` differ, and three of them take ten lines each.
- Fix: after the files are open,
  `let as_hex = |stamps, note| compare_hex(paths.clone(), files, stamps, note, options, progress, cancel);`, and each reason is one line. The
  borrow of `paths` ends at the last use, before `Compared` takes `paths`. About 25 lines go.
- Conditions: one more copy of two paths for each Hex comparison. Do it with ui-docs-app-19.
- Files: src/app/work/compare.rs

### 380. Comments name menus that the compare window does not have

- State: fixed
- Review id: `ui-docs-app-16`
- Benefit: the comments send the next reader to controls that exist.
- Why: checked with `git grep`: "View > Hex" in `session.rs` 56 and 120, "View > Text or Hex" in 419, "View > Text" in `src/app/work/compare.rs` 459,
  "File > Close" in `src/app/compare.rs` 3074. DESIGN.md says that the window has no menu bar. `HEX_CHUNK` (`work/compare.rs` 34) says "The files a
  Hex comparison reads at a time" and is a number of bytes.
- Fix: "Binary is checked." (56), "Whether Binary was checked for its comparison." (120), "The person checked or cleared Binary." (419), "because
  Text could not compare it" (459), "`Esc`, `Alt+F4` or the title bar's Close: asks about changes first." (3074), and "The bytes that a Hex
  comparison reads at a time, from each side." (34).
- Conditions: none.
- Files: src/core/compare_window/session.rs, src/app/work/compare.rs, src/app/compare.rs

### 381. The width of the line numbers and the reason a file is read-only are each decided twice

- State: fixed
- Review id: `ui-docs-app-21`
- Benefit: each rule has one owner.
- Why: `number_rows` and `sizes` (`src/app/compare.rs`) both compute `lines.max(1).to_string().len()`, and `sizes` adds the 2 that belongs to the
  format of `number_row` (`src/core/compare_window.rs`). `read_text` decides `editable` with `EDIT_LIMIT` and the faithful round trip, and
  `show_status` compares `showing.sizes()` with `EDIT_LIMIT` again, twice, to find out which reason it was.
- Fix: beside `number_row`, `pub(crate) fn number_digits(lines: usize) -> usize` and a constant for the two characters around the number, which
  `number_row` and `sizes` use. `Text.editable: bool` becomes `pub(crate) enum Editable { Yes, TooLarge, Unfaithful }`; `Showing::editable(side)` stays a
  `bool`. `show_status` gives `EditLarge` when a side is `TooLarge` and `EditChanges` when one is `Unfaithful`. The tests compare with the enum.
- Conditions: the texts and when they show stay. The size decides first, as now, so the costly round trip runs only for files within the limit.
  Do it together with ui-docs-app-1 and -2, which read `editable`.
- Files: src/core/compare.rs, src/core/compare/timing.rs, src/core/compare_window.rs, src/core/compare_window/session.rs, src/app/compare.rs

### 382. Opening a folder to walk it is written six times

- State: fixed. The type is `tree::Opened`.
- Review id: `ops-copy-11`
- Benefit: the rule "list through the filter's view, and only when both opens are the same entry" stands once, and `Folder::new` loses its clippy exception.
- Why: the same steps (open for listing, a second open that follows when the reparse tag is not 0, `same_entry`) stand in `delete/walk.rs` (`selected` 343-374, `subfolder` 451-478, `again` 709-734), `copy.rs` (`selected` 1125-1160, `subfolder` 1398-1430) and `moves.rs` (`merge` 328-347). `tree::Folder::new` takes seven arguments with an `allow`.
- Fix: in `tree.rs` a type `Opened { entry, view: Option<Entry>, attributes }` with `Opened::new(entry: Entry, tag: AttributeTag, follow: impl FnOnce() -> Result<Entry, WinError>) -> Result<Opened, u32>`, which calls `follow` only for a tag that is not 0 and checks `same_entry`. It has `children()`. `Folder` holds an `Opened` instead of the three fields, and `Folder::new(opened, path, parent, walk)` takes the disposition from the parent; `Folder::top(opened, path, disposition, walk)` is for a selected folder. `moves.rs` uses `Opened` alone. Each place keeps its own handling of the error; in the delete, "not found" from the second open must still count as deleted (`lost`), so `lost` takes the error code.
- Conditions: the same calls in the same order: in `copy.rs` the second open stays after `folder_target`. About 60 lines less. Together with ops-copy-5, which rewrites `subfolder` of the delete.
- Files: `tree.rs`, `delete/walk.rs`, `copy.rs`, `moves.rs`

### 383. "Finish this step even after a cancel" is written out at each place, and two places have only half of it

- State: fixed. The function is `retry::retry_to_end`.
- Review id: `ops-copy-12`
- Benefit: one function owns the rule, and a cancelled move no longer leaves an empty source folder or a part file because the cancel hit its last delete.
- Why: the cancel's `CancelSynchronousIo` can abort one call of a cleanup with `ERROR_OPERATION_ABORTED`. So such a step uses a flag that is never set and also retries that code: `copy.rs` 2236-2241 and 2299-2301, `copy/ring.rs` 744-748, `place.rs` 466-472. `copy.rs` 2322 (the delete of an emptied source folder) and 2012 (the delete of the `.gozler-part`) have the flag without the code.
- Fix: in `retry.rs`, `pub(crate) fn retry_to_end<T>(also: impl Fn(u32) -> bool, attempt: impl FnMut() -> Result<T, u32>) -> Result<T, u32>`, which calls `retry_also(&AtomicBool::new(false), |code| code == ERROR_OPERATION_ABORTED || also(code), attempt)`, with the reason as its doc comment. Use it in the four places (`place.rs` passes its two extra codes) and at 2322 with `|| remove_once(&folder.disposition, reopen)`. For 2012, split `remove_part` so that the caller gives the retry. Name it other than `finish`, which `Walk::finish` is already.
- Conditions: the waits stay those of `retry.rs`.
- Files: `retry.rs`, `copy.rs`, `copy/ring.rs`, `place.rs`

### 384. One rule merges the ends of the parts, written in two places, and the shortfalls in two

- State: fixed. `End::merge` and `Shortfalls::add`.
- Review id: `ops-queue-8`
- Benefit: a new count in `Shortfalls` cannot be forgotten in one place.
- Why: "the first end that is not complete wins, and Cancelled gives way to another one" stands in `finish_part` (`queue.rs` 3373-3377) and in `carry_out` (`queue/administrator.rs`, the loop over `ready.work`). The sum of two `Shortfalls` stands in `finish_part` (3369-3372) and in `run_synchronization` (4362-4364).
- Fix: in `operation.rs`, `End::merge(&mut self, other: End)` and `Shortfalls::add(&mut self, other: Shortfalls)`, which destructures `other` without `..`, so the compiler names a forgotten field. Call them in the four places.
- Conditions: once for each part. `End::after`, which joins a retry with its operation, is another rule and stays.
- Files: `operation.rs`, `queue.rs`, `queue/administrator.rs`

### 385. The folder that an operation shows as From compares names by another rule than the rest of the program

- State: fixed. `same_name` compares by `gozler_core::fold::upper`.
- Review id: `ops-queue-9`
- Benefit: one rule says when two names are one.
- Why: `same_name` (`operation.rs` 369-372) says "one name to Windows" and compares with `char::to_lowercase`. The engine's rule is one-to-one capitals (`names::fold` through `gozler_core::fold::upper`), and its test pins that other foldings are wrong. They differ for a few characters, such as the Kelvin sign. Only the text of From can be wrong.
- Fix: `a == b || a.encode_utf16().map(upper).eq(b.encode_utf16().map(upper))`, with `gozler_core::fold::upper`.
- Conditions: no allocation, off the window's thread. The fast test for equal text stays. `operation.rs` builds on every OS, as `names.rs` does.
- Files: `operation.rs`

Addition, from the comparison for duplicates:

- Benefit: a reader finds both halves of the rule.
- Why: the window's half is dup-4. The two share no code: `same_name` compares two texts of the engine, and `folder_key` makes a key.
- Text to add to the conditions of ops-queue-9: "dup-4 brings the window's comparison of folders to the same rule; the two changes are independent."
- Files: none

### 386. The test on fake drives has two rules for "slower than robocopy"

- State: fixed
- Review id: `ops-rest-12`
- Benefit: one rule, the one that AGENTS.md gives, and about 12 lines less.
- Why: `tests/fake_drives.rs` 515 fails when every robocopy run beats Gozler's fastest. 518-524 fails when Gozler's fastest takes more than 1.5 times robocopy's fastest. The second adds a failure only when the first does not fire, so when at least one robocopy run was as slow as Gozler. AGENTS.md calls that result mixed: "A difference counts only when every run of one side lies beyond every run of the other".
- Fix: Delete `SLOWEST` with its comment (42-44), `times` and the check at 518-524. The row of robocopy is then printed without its result being used. The row "Gozler before" keeps the history that the comment gave.
- Conditions: do it with ops-rest-9, which touches the same lines.
- Files: tests/fake_drives.rs

### 387. A test calls Windows itself with `unsafe`, beside the crate that owns such calls

- State: fixed. `Job` is in gozler-winfs and the workspace has the feature `Win32_System_JobObjects`.
- Review id: `ops-rest-13`
- Benefit: `gozler-fileops` is free of `unsafe` again, as its `Cargo.toml` says ("No unsafe; Win32 goes through gozler-winfs"), and a structure written by hand goes.
- Why: `Job` in `tests/fake_drives.rs` 246-303 declares three Win32 functions and the layout of `JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION` itself. AGENTS.md keeps Win32 `unsafe` in `gozler-winfs`. The other counters of the same test are there already for tests only (`own_process_calls`, `process_cycles`).
- Fix: Move `Job` to `crates/gozler-winfs/src/processes.rs` as `pub struct Job` with `of(process: BorrowedHandle<'_>) -> Result<Job, WinError>` and `calls(&self) -> Result<u64, WinError>`. Use the declarations and structures of `windows-sys`, whose feature `Win32_System_JobObjects` joins the list in the workspace `Cargo.toml`. Export it in `lib.rs`. The test calls `Job::of(child.as_handle())`.
- Conditions: no change of behavior. The doc comment says that it also counts the programs that the process starts.
- Files: tests/fake_drives.rs, crates/gozler-winfs/src/processes.rs, crates/gozler-winfs/src/lib.rs, Cargo.toml

### 388. The benchmark `ssd_copy` answers questions that are settled, and one of its three modes compares nothing

- State: fixed. With answer D: the program is deleted, and its results stay.
- Review id: `ops-rest-14`
- Benefit: 461 lines and three special cases in `build.ps1` go, and nobody starts a run that writes 17 to 39 GB to the SSD for an answer that is known.
- Why: `ssd_copy_wide` is to compare `wide-walk` with `wide-listed`, but the code takes `&FOLLOWUP[3..]` (404) of a list of 4, which is `wide-listed` alone. The list lost an entry later, and nobody saw it. The results are in `docs/BENCHMARKS.md` 120-300 and `docs/research/`, and no plan names the bench. AGENTS.md starts such measurements on fake drives, and `fake_drives` and `real_drives` measure copies now.
- Fix: Delete `benches/ssd_copy.rs`, its `[[bench]]` entry in `crates/gozler-fileops/Cargo.toml`, and in `build.ps1` the words at 29 and the filter with its comment at 210-216. In `docs/BENCHMARKS.md` (120, 189, 284) say once that the program was removed and name the last commit that has it, f5497747. The link in `docs/research/ssd-copy-followup-audit.md` 22 then points to a missing file: name the commit there too.
- Conditions: the results stay. If the owner keeps the bench, the repair is `&FOLLOWUP[2..]`.
- Question for the owner: "May the benchmark `ssd_copy` go? Its questions were answered in October, `fake_drives` and `real_drives` measure copies now, and one of its modes has been broken without anybody noticing." Recommended: yes.
- Files: benches/ssd_copy.rs, crates/gozler-fileops/Cargo.toml, build.ps1, docs/BENCHMARKS.md, docs/research/ssd-copy-followup-audit.md

### 389. A path is turned into UTF-16 by hand in about 25 places, although a function for it exists

- State: fixed. The places that already called `taken::units` (`again.rs`, `saved.rs`, `delete/walk.rs`, `queue/administrator.rs`) import it from `identity` now.
- Review id: `ops-rest-15`
- Benefit: `units(&path)` in place of a line with a written type, in about 25 places.
- Why: `taken::units` (`src/taken.rs` 198-209) is the function, and item 174 of `docs/plans/review-fixes.md` made `saved.rs` use it. `git grep "encode_wide()"` still shows the long form for whole paths in `renames/windows.rs`, `sync/windows.rs`, `prepare.rs`, `receive.rs`, `location.rs`, `facts.rs` 517, `delete/walk.rs` 86, `copy/short.rs` 129, `copy/ring.rs` 1456 and `queue.rs` 5892, and `tests.rs` 119 has a copy of the function.
- Fix: Move `units` with both `cfg` forms to `src/identity.rs`, which owns path text, and call it where a whole `Path` is turned into units. Delete the copy in `tests.rs`. Places that turn one name (`OsStr`) into units, such as `prepare.rs` 951, 952, 1025 and 1034, stay.
- Conditions: no change of behavior. Imports of `OsStrExt` that are then unused go. Do it after the other changes to these files, because it touches many lines of them. The two `units` of `gozler-ui` are another crate's and stay.
- Files: src/identity.rs, src/taken.rs, src/saved.rs, src/tests.rs and the files above

### 390. The line "Copying Projects to D:\Backup" is written for a place that never shows it

- State: fixed. `doing_line` asks for the two names of a rename only in its Rename arm, else a move under a new name in one folder would say "Renaming a to b" in the headline instead of "Moving a"
- Review id: `ui-ops-core-8`
- Benefit: what a running operation is called has one owner, and two texts in four languages go.
- Why: `doing_line` (`ui/core/file_operations.rs` 1370) is called by `status_line`, by `running_line` and by `headline`. `operation_status` (`ui/core/captions/status.rs` 498) returns before `status_line` for every transfer that has not ended, because `reports_lookup` is true only for an ended one. `status_widest` gives `running_line` only a delete and a new folder. `headline` (`ui/core/file_operations/page.rs` 1937) handles copy and move itself. So nothing shows `file_operations.status_copying` and `status_moving`.
- Fix: the arms for copy and move of `doing_line` give `operations_page.now_copying` and `operations_page.now_moving` with `what(sources)`. Remove the two arms from `headline`; `(None, _)` reaches them. Remove the two texts from the four language files. The example in the doc comment becomes "Copying Projects".
- Conditions: `subject(words, request)` and `what(sources)` both call `page::entries` with the same values, so the headline does not change.
- Files: ui/core/file_operations.rs, ui/core/file_operations/page.rs, crates/gozler-ui/resources/{en,es,nl,tr}.json

### 391. Closing a report recalculates the transfer line for a case that cannot happen

- State: fixed
- Review id: `ui-ops-core-9`
- Benefit: 7 lines less, and no false hint that a report can be the transfer.
- Why: `Operations::reported` (`ui/core/operations.rs` 374-385) is reached only through `operation_reported`, whose one caller is `report_new_folder` (`ui/app/main_window.rs` 4951). `self.transfer` holds only a transfer that has not ended (`transfer_status`, 532), and a new folder is none.
- Fix: remove the `if` with its body.
- Conditions: the tests at 694 and 851 call it for operations that ended, so their results stay.
- Files: ui/core/operations.rs

### 392. The function that puts a name after a folder exists twice

- State: fixed
- Review id: `ui-ops-core-10`
- Benefit: 8 lines and one duplicate less.
- Why: `joined` (`ui/core/file_operations.rs` 541) and `panel::join` (`ui/core/panel.rs` 1866) have the same body.
- Fix: call `panel::join` in `target_of` (553) and in `Tree::add_branches` (`ui/core/file_operations/failed.rs` 732), and remove `joined`.
- Conditions: `captions::joined` is another function and stays.
- Files: ui/core/file_operations.rs, ui/core/file_operations/failed.rs

### 393. The design document gives the wrong size for a row of the Writes table

- State: fixed
- Review id: `core-index-5`
- Benefit: the document gives the memory that the table takes: 8 MB at most, not 7 MB.
- Why: `Row` is `#[repr(C, align(64))]` (index/writes.rs 235): 8 + 4 + 12 + 24 bytes, a 16-byte `Frn` and 48 bytes make 112, which the alignment rounds up to 128.
- Fix: docs/DESIGN.md line 75: "rows of 128 bytes".
- Conditions: none.
- Files: docs/DESIGN.md

### 394. The log says what starts a given-up volume again, but leaves out Rebuild index

- State: fixed
- Review id: `daemon-12`
- Benefit: a true log line.
- Why: `give_up` (supervisor.rs 1412) names a restart and the Include settings; `rebuild_all` (576) starts such a volume too, through `start_owed_tail`.
- Fix: "the volume's tail keeps failing; giving up until the service restarts, the Include settings change or a rebuild is asked for".
- Conditions: log text only.
- Files: crates/gozler-daemon/src/supervisor.rs

### 395. The phase table handles states that cannot occur, and one of its comments is false

- State: fixed
- Review id: `daemon-13`
- Benefit: the table shows only what can happen, about 20 lines less.
- Why: checked each way into `Snapshot`. Only `Event::Built` with `Refused` gives it (volume_state.rs 649), and `rescan` then ends the tail (tail.rs 760-768). `Supervised::scan` (supervisor.rs 1197) sees the ended tail first and either stops supervising or calls `take_owed_for_new_tail`, which moves the volume to `Offline` before a new tail starts; so does `start_owed_tail`. So no journal wait, build, retirement or give-up meets `Snapshot`. A tail that is `None` belongs to a volume that never started or is already `Offline`, so `&& self.tail.is_some()` is always true there. The comment at 634 says that a snapshot "already reads as incomplete", but `is_complete` counts it as complete.
- Fix: remove `Snapshot` from the arms at 637, 642 and 666, the `Snapshot` pattern at 698-705 and the `Snapshot |` at 712; "failed or snapshot" becomes "failed" in the comment at 634. In `scan`, remove the condition and its comment (1195-1197). In the tests, take `Snapshot` out of `a_dead_tail_leaves_no_volume_claiming_to_track`; in `indexing_progress_belongs_to_the_build_not_the_published_index` end the first build with an active journal, which needs no other change.
- Conditions: keep `(Snapshot, BuildOwed)` and `a_snapshot_with_unapplied_rules_reads_incomplete_until_its_build`. `apply` has a `debug_assert` for a refused pair, so the tests report a path that was missed; a release build keeps the phase.
- Files: crates/gozler-daemon/src/volume_state.rs, supervisor.rs

### 396. Two kinds of lock in one crate

- State: fixed. `state()`, `watches()` and `disks::lock` are gone, and wear.rs's test lock is a `parking_lot` one too.
- Review id: `daemon-14`
- Benefit: one kind of lock and no code for poisoned locks, about 15 lines less.
- Why: alarms.rs, wear.rs, disks.rs and result_snapshots.rs use `std::sync::Mutex` with `PoisonError::into_inner` at seven places and `.expect("no table user panics")` at three; every other file uses `parking_lot`.
- Fix: `parking_lot::Mutex` and `Condvar` in the four files; remove `disks::lock`, the `unwrap_or_else` and the `expect`. `state()` and `watches()` stay only if they still shorten the callers; `STATE.lock()` and `WATCHES.lock()` do the same. In disks.rs `Condvar::wait` takes the guard by `&mut`.
- Conditions: the statics stay, because `parking_lot::Mutex::new` is `const`. After a panic the three first files behave as today. Do it together with daemon-2, which changes wear.rs.
- Files: crates/gozler-daemon/src/alarms.rs, wear.rs, disks.rs, result_snapshots.rs

### 397. A comment and DESIGN.md say that a connection serves one request

- State: fixed
- Review id: `daemon-16`
- Benefit: the stated reason for the table is true.
- Why: `handle_connection` (server.rs 389-552) answers any number of requests on a connection, and `Client::connect` already sends `Hello` first (gozler-client/src/client.rs 180).
- Fix: result_snapshots.rs 4: "A client opens a new connection for each search and each read, so a result snapshot must outlive the connection that made it. It lives in one daemon-wide table, …". DESIGN.md "Lifetime": "One table for the daemon, because a client's next read comes on another connection, behind a mutex that is never held while a volume lock is taken."
- Conditions: text only.
- Files: crates/gozler-daemon/src/result_snapshots.rs, docs/DESIGN.md

### 398. The date operator `=` has two copies of the plain value

- State: fixed
- Review id: `core-search-5`
- Benefit: about 10 lines and two unnamed `_` arms less in the date rules.
- Why: in `date_range` (query/dates.rs 117-176) `=` gives `from(p.start)` to `before(p.end)` in both `match` blocks, and the plain value after the loop gives the same range.
- Fix: take `"="` out of the operator list. After the loop, `let p = period(value.strip_prefix('=').unwrap_or(value), start, field)?;`. In each `match`, the last operator becomes the `_` arm.
- Conditions: strip `=` after the loop, so `=>5days` stays refused (`period` gets `>5days`). `==5days` stays refused too. The tests of `=` stay. Do it with core-search-3.
- Files: crates/gozler-core/src/query/dates.rs

### 399. The rule "this entry has a full path" is written twice

- State: fixed
- Review id: `core-search-6`
- Benefit: one owner for a rule whose trap (`depth` is `None` for the root too) is easy to miss.
- Why: `has_full_path` (query/tree.rs 114) and the closure in `shows` (query/compare.rs 521) hold the same expression. `VolumeIndex::depth` (index/volume.rs 1183) documents that the root gives `None`. The only other caller, `Check::Depth`, wants `None` for the root.
- Fix: move `has_full_path` to `VolumeIndex` beside `depth`, as `pub(crate) fn has_full_path(&self, idx: EntryIdx) -> bool`, and call it from both places.
- Conditions: no change in behavior or cost.
- Files: crates/gozler-core/src/query/tree.rs, crates/gozler-core/src/query/compare.rs, crates/gozler-core/src/index/volume.rs

### 400. `through::Target` is a struct around one string

- State: fixed
- Review id: `core-search-7`
- Benefit: one type and one of three meanings of "target" less in the engine.
- Why: `Target { raw: String }` (query/through.rs 13) has no method and one field. The engine imports it as `LinkTarget`, the name of an unrelated type in index/volume.rs 128, and has an own `Target` enum (engine.rs 493).
- Fix: make `LinkPaths::targets` and `CompiledQuery::link_targets` a `Vec<String>`. Read `target` in place of `target.raw` at through.rs 50 and 345 and engine.rs 2506 and 4097. Remove the struct and the import (engine.rs 33).
- Conditions: a target's number stays its place in the vector.
- Files: crates/gozler-core/src/query/through.rs, crates/gozler-core/src/query/engine.rs

### 401. Three comments in the parser are false since modifiers came

- State: fixed
- Review id: `core-search-8`
- Benefit: the next reader of the parser is not misled.
- Why: `Function::Case` (query/parse.rs 712) says that a `case:` value it does not accept is searched as text, but `case:Foo` is a modifier. `Operand::Text` (1557) names a date test, but `dm:`, `dc:` and `rc:` give `Operand::Terms` (1800). The doc of the test `a_value_s_own_not_negates_its_test` (3522) says that `!` is text in any other value, but the lexer refuses it after most functions, as the test at 3134 shows with `ext:!pdf`.
- Fix: say that `case:` with another value is a modifier ([`modifiers`]); remove "date" at 1557; say that `!` is text in the value of `stem:` and of the functions of related entries, and refused after any other function.
- Conditions: comments only. The third is beside the tests of core-search-1.
- Files: crates/gozler-core/src/query/parse.rs

### 402. `--leave-out` folds the full path with its own code beside the shared one

- State: fixed
- Review id: `core-query-5`
- Benefit: one implementation of "this test reads the path folded".
- Why: `Check::Folders` has a field `fold_path` (query/engine.rs 437), a branch in `test_rare` (1981-1985), a buffer `Scratch::folded_path` (1405) and a special case in `compile` (1451-1454). `Check::Folded { path: true }` does the same for every other path test.
- Fix: steps 1 and 2 of core-query-1. Then `Check::Folders` holds only the map; remove the field, the branch, the buffer and the special case (about 12 lines), and the sentence on `fold_path` in its doc.
- Conditions: the path is folded once for each entry that reaches the test, as now. `Check::Folded { path: true }` already answers `reads_path` and `reach` as `Folders` does, and `link_matcher` gives nothing for it, so links stay as they are. Part of core-query-1.
- Files: crates/gozler-core/src/query/engine.rs

### 403. The rule "a term that starts with no letter or digit starts its own word" is written twice

- State: fixed
- Review id: `core-query-6`
- Benefit: one owner for a rule of the word-start mode; today the two copies read different texts.
- Why: the closure `word_start` in `Check::new` (query/engine.rs 1484-1490) reads the first character as typed. `Test::Ordered` (1548) reads the first character of the folded text. They differ for a sign that folds to letters, such as `™` (folded `tm`): alone it is found anywhere, and beside a second word it must start a word, so `foo™` is missed.
- Fix: one function `fn starts_with_word(term: &str) -> bool { is_word(term.chars().next().map(u32::from)) }`, used by both with the text as typed.
  Leave out the second half of the finding (`Occurrence::counts` for the table of `TermMatch`): the rules themselves already have one owner, `is_word_start` and `is_whole_word`; only a `match` of four arms repeats, one arm differs in the arena, and the change would touch the hottest loop of the name scan for about three lines.
- Conditions: runs while a query compiles. An ASCII term behaves as now.
- Files: crates/gozler-core/src/query/engine.rs

### 404. `Matcher::literal` repeats `Matcher::exact_literal`

- State: fixed
- Review id: `core-query-7`
- Benefit: one list of the matchers that compare a text, so a new matcher is added once.
- Why: both match the same four variants and give the same text (query/engine.rs 2178-2186 and 2272-2280).
- Fix: the body of `literal` becomes `self.exact_literal().map(|(text, _)| text)`.
- Conditions: runs while a query compiles.
- Files: crates/gozler-core/src/query/engine.rs

### 405. The longest walk from an entry to the root has three values

- State: fixed
- Review id: `core-query-8`
- Benefit: one constant for one limit.
- Why: `MAX_PATH_HOPS` is 4096 (index/volume.rs 82). `in_scope` writes 4096 as a number (query/engine.rs 4745), and `sums_of` has its own `MAX_DEPTH` of 32,768 (105). Both only end a walk in a loop of folders.
- Fix: use `MAX_PATH_HOPS` in both. The comment in `sums_of` becomes: "A loop in the parent links never reaches the root, so the walk stops at the depth past which an entry has no full path."
- Conditions: only a tree deeper than 4,096 folders could tell the difference in `sums_of`, and its entries cannot be listed.
- Files: crates/gozler-core/src/query/engine.rs

### 406. Comments say what the engine no longer does

- State: fixed
- Review id: `core-query-9`
- Benefit: the comments of the hardest file are true.
- Why and fix, all in query/engine.rs:
  1. 4540-4542 in `evaluate`: the part on loops is false, because `VolumeIndex::orphans` holds the entries in and below a loop (index/volume.rs 2770), and `a_loop_of_folders_is_neither_counted_nor_listed` pins it. The part on `MAX_PATH_HOPS` is true (`has_orphans`, index/volume.rs 598). New text: "An entry more than `MAX_PATH_HOPS` deep is no orphan, so it counts, and its page leaves it out." The field `Scan::orphans` (3832) names only lost+found; write "The entries below lost+found or in or below a loop of folders".
  2. 7040-7042: a clause drives the name scan when each of its terms gives a literal (`name_literals`, 1121), not only a clause of one term. Write: "Only a clause whose every term gives a literal may drive the folded-arena scan, with all of them".
  3. 6411: a path term walks its candidates (`path_candidate`). 6437: a search with Match case scans the names for the lowercase text (1146-1154). Write "the path term the path candidate walk", and "with and without `-case`" for the second.
  4. Wrap the broken lines at 5245-5248, 6169-6172 and 4147-4149 again.
- Conditions: text only. After core-query-1, which edits the same tests.
- Files: crates/gozler-core/src/query/engine.rs

### 407. The size limit of a regular expression is written twice, and a mask method ignores its mask

- State: fixed
- Review id: `core-query-10`
- Benefit: "as a query's" is enforced by the code instead of a comment.
- Why: query/mask.rs 14 repeats `REGEX_SIZE_LIMIT` of query/engine.rs 227. `NameMask::fold` (mask.rs 102) takes `&self` and never uses it.
- Fix: make the engine's constant `pub(super)`, import it in mask.rs, and delete the copy. Make `fold` a method of `MaskScratch`: `fn fold(&mut self, name: &[u8])`.
- Conditions: none.
- Files: crates/gozler-core/src/query/engine.rs, crates/gozler-core/src/query/mask.rs

### 408. `NamePass::run` tells the time limit what it already knows

- State: fixed
- Review id: `core-query-11`
- Benefit: the reader does not look for a second limit that is not there.
- Why: `NamePass::test` returns `limit.reached` of the limit it was given, and for the calling thread that is `limit` itself, so `limit.absorb(own)` (query/engine.rs 4022-4023) changes nothing: when `reached` is set, `read_clock` has already set `until_clock` to 1.
- Fix: `self.test(chunks, count, limit, passes);` and delete the `absorb` line. The loop over the helpers stays.
- Conditions: none.
- Files: crates/gozler-core/src/query/engine.rs

### 409. One bench measures an operation that is gone, and two cases have names that mislead

- State: fixed
- Review id: `core-edges-7`
- Benefit: less bench time, and a bench report that does not look like a comparison of two commits.
- Why: `benches/compact.rs` 163 to 174 measures "plan+install (the old inline stall)", which gozlerd does not do; the two other cases give both halves. In `benches/query.rs` 164 the cases "before" and "after" are one version of the code with `ordered_terms` off and on. No document names either.
- Fix: delete the third case and its comment. In `query.rs` name the pair `("any order", false), ("typed order", true)` and the variable `order`.
- Conditions: criterion compares by name, so the renamed cases start a new history. Do it with core-edges-6.
- Files: `crates/gozler-core/benches/compact.rs`, `crates/gozler-core/benches/query.rs`

### 410. The comment of `typed_parts` describes a rule that was removed

- State: fixed
- Review id: `core-edges-8`
- Benefit: the comment is true again.
- Why: `proto/decode.rs` 175 to 179 says that a want "keeps its name, or the option that asks for it (`skip_want`)". `skip_want` (157) always notes the variant's name.
- Fix: end the sentence with "and a part that names no term, a want, keeps its name."
- Conditions: none.
- Files: `crates/gozler-core/src/proto/decode.rs`

### 411. `docs/WRITING.md` counts two help screens; there are three

- State: fixed
- Review id: `core-edges-9`
- Benefit: a change of the help's text or color does not forget `--diff`.
- Why: `HelpScreen` (`escompat/argv.rs` 67) has `Quick`, `Full` and `Diff`, and DESIGN.md says "The help has three screens". WRITING.md says "two screens" (7) and "both help screens" (134).
- Fix: "three screens" in line 7, and "The overview and the three help screens" in line 134.
- Conditions: none.
- Files: `docs/WRITING.md`

### 412. Five places must know how to combine the two fields of an item's Written

- State: fixed
- Review id: `core-edges-10`
- Benefit: the rule that `written` means something only together with `marks` has one owner.
- Why: `Written::of(w.written, w.marks)` on an `ItemWrites` stands in `output/table.rs` 351, `output/results.rs` 133, `gozler-ui/src/core/text.rs` 619 and 642, and `gozler-ui/src/core/panel/rows.rs` 896. The finding saw only the first two.
- Fix: add `pub fn written_bytes(&self) -> Written` to `ItemWrites` (`proto/types.rs` 902), and call it in the five places. The private function `written` of `table.rs` goes; its two callers use `item.writes.map(|w| w.written_bytes())`. Not the name `known`, which the finding proposed: `Written::known` exists and returns another type, so the panel's sort would read `known().known()`.
- Conditions: no output changes. The calls on `index::writes::Values` (`query/engine.rs` 4885, `query/rows.rs` 1058) are another type and stay.
- Files: `crates/gozler-core/src/proto/types.rs`, `crates/gozler-core/src/output/table.rs`, `crates/gozler-core/src/output/results.rs`, `crates/gozler-ui/src/core/text.rs`, `crates/gozler-ui/src/core/panel/rows.rs`

### 413. `encode_frame` is public, but only tests call it

- State: fixed
- Review id: `core-edges-11`
- Benefit: one public function less in the protocol.
- Why: `git grep encode_frame` finds the definition (`proto/frame.rs` 27), the export, comments, and calls only in the test module of `frame.rs`.
- Fix: move the function into that test module and take it out of `pub use frame::{..}` in `proto/mod.rs`. In the module comment of `proto/mod.rs` (line 11) name only [`FrameDecoder`], the request encoder and the tagged response frames: `begin_frame` and `end_frame` are `pub(crate)`, and a link from public documentation to them makes a rustdoc warning. In the comment of `end_frame`, drop "as `encode_frame` does" and add that the decoder's caps keep real frames far below that length.
- Conditions: none.
- Files: `crates/gozler-core/src/proto/frame.rs`, `crates/gozler-core/src/proto/mod.rs`

### 414. Two small texts do not use their owner

- State: fixed
- Review id: `core-edges-12`
- Benefit: the program's name has one owner, and a comment points to the right place.
- Why: `gozler-client/src/client.rs` 65 writes `"gozlerd.exe"`, while `lib.rs` 158 of the same crate uses `SERVICE_PROGRAM`. The comment of `MemPair` (`proto/types.rs` 1031) says "in gozler-core" inside gozler-core.
- Fix: `format!("{SERVICE_PROGRAM}.exe")` in `client.rs`, and the link [`IndexMemory`](crate::index::IndexMemory) in the comment.
- Conditions: none.
- Files: `crates/gozler-client/src/client.rs`, `crates/gozler-core/src/proto/types.rs`

### 415. A held folder needs one open handle, not two, and its comment names a protection that Windows does not give

- State: fixed
- Review id: `winfs-build-1`
- Benefit: nobody removes the handle that really protects the folder, because the comment says which one it is.
- Why: `HeldFolder::new` (`administrator.rs` 178) opens `_folder` with `FILE_READ_ATTRIBUTES` only. Windows takes part in the sharing check only for an open with read, write, execute or delete access, so that handle stops no rename and no delete. The protection comes from `_file`: it has `DELETE` access and shares no delete, so nobody can remove it, the folder is never empty and cannot become a link, and Windows renames no folder above an open file. The comment on `_folder` (106) says the opposite. The guarantee of `docs/SECURITY.md` holds today.
- Fix: in `HeldFolder::new`, create the temporary file first and check `is_at(&name)`. Only for `ERROR_WRITE_PROTECT` open the folder, check `is_at(path)` and let it close. Keep one field, `_file: Option<Held>`, with one comment that gives the reason above, and that a write-protected drive lets nobody rename anything. Remove "Checked after both are open". In `entry.rs` 169, say in the comment of `hold_entry` that it holds only with an access that reads, writes or deletes, not with `Access::Inspect`.
- Conditions: a missing folder now gives `ERROR_PATH_NOT_FOUND` where it gave `ERROR_FILE_NOT_FOUND`; `is_gone` (`gozler-fileops/src/win32.rs` 37) takes both, so `Sources::hold` works the same. It is one open less for each held folder. The test `a_held_folder_cannot_be_renamed_deleted_or_emptied` stays unchanged and proves it. This is a security check, so read it twice.
- Files: `crates/gozler-winfs/src/administrator.rs`, `crates/gozler-winfs/src/entry.rs`

### 416. Two safe functions of the ring let go of their memory too early when a caller passes an overlapped file

- State: fixed. The shared function takes the buffer range as one slice pointer, so it has four parameters.
- Review id: `winfs-build-2`
- Benefit: no caller can cause memory corruption from safe code, and two copies of one function become one.
- Why: `IoRing::read_sync` and `write_sync` (`ring.rs` 854, 889) keep the `OVERLAPPED` on the stack and return at once on any error, also `ERROR_IO_PENDING`. For an overlapped file Windows would then write into memory that is no longer theirs. No caller does this: `gozler-fileops/src/copy/ring.rs` 1200 and 1261 branch on `job.overlapped`. The product is correct today.
- Fix: one private function with `write: bool`, called by both. `IoRing` keeps one event, made in `IoRing::new` with `util::event()`. The function sets `hEvent` to that event with the low bit set, as `Entry::read_at` (293) does, and on `ERROR_IO_PENDING` waits with `GetOverlappedResult(.., 1)`. One event is enough, because both functions take `&mut self` and wait. Two forms of the finding do not work: `unsafe fn` cannot be called, because `gozler-fileops` has `#![forbid(unsafe_code)]` (`lib.rs` 48), and an event made only after `ERROR_IO_PENDING` is too late, because it must be in the `OVERLAPPED` before the call.
- Conditions: the copy path. No new call for a block, and no operation for a file. `ERROR_HANDLE_EOF` still reads as 0 bytes, also after the wait. About 20 lines fewer.
- Files: `crates/gozler-winfs/src/ring.rs`

### 417. The pool table's buffer can be up to 7 bytes shorter than the length that Windows is given

- State: fixed
- Review id: `winfs-build-3`
- Benefit: the safety comment is true whatever Windows returns.
- Why: `pool_tags` (`pool.rs` 32 to 70) takes the next size from `returned`, then allocates `bytes / 8` units and passes `bytes`. A size that is no multiple of 8 would leave the buffer short. Today's table has only sizes that are multiples of 8, so it does not happen.
- Fix: one line: `bytes = wanted.max(bytes * 2).next_multiple_of(size_of::<u64>());`. Everything after it stays right.
- Conditions: none; it runs once for each reading.
- Files: `crates/gozler-winfs/src/pool.rs`

### 418. The check of the service's pipe owner can use the SID type that the crate already has

- State: fixed
- Review id: `winfs-build-4`
- Benefit: about 25 lines and two unsafe blocks less in a security check that must be easy to read.
- Why: `owner_is_trusted` (`pipe_trust.rs` 96) builds each trusted SID with `CreateWellKnownSid` in its own 68-byte buffer and compares with `EqualSid`. `caller.rs` has `Sid`, compared by its bytes, with `Sid::SYSTEM` and `Sid::copy_from`.
- Fix: in `caller.rs` add `ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0]`, the binary form of `S-1-5-32-544` (544 is 0x220), and make `copy_from` `pub(crate)`. In `pipe_server_is_trusted` copy the owner before `LocalFree` and answer whether its bytes equal `Sid::SYSTEM` or `Sid::ADMINISTRATORS`. `MAX_SID_SIZE`, `TRUSTED_OWNERS` and `owner_is_trusted` go. Take `CreateWellKnownSid` out of the "Errors" part.
- Conditions: a null owner still answers `false`, and a failed `GetSecurityInfo` stays an error. The test `trust_verdict_tracks_the_creating_token` stays; GitHub's elevated runner proves the accepting side and an ordinary user the refusing side.
- Files: `crates/gozler-winfs/src/pipe_trust.rs`, `crates/gozler-winfs/src/caller.rs`

### 419. A comment says that GitHub ships no programs, but it does

- State: fixed
- Review id: `winfs-build-5`
- Benefit: whoever changes the release job reads the condition that it must keep.
- Why: `.cargo/config.toml` 5 to 9 says "harmless today because CI ships no binaries; a future release job must ...". `release.yml` publishes the setup and the zip. They are right, because `build.ps1` 174 to 176 clears `RUSTFLAGS` and only CI's minimum-version job sets it (`ci.yml` 100).
- Fix: replace the second half of the caveat: "Only CI's minimum-version job exports it, and that job ships nothing. `build.ps1` clears it, so the released programs have the static runtime. A job that builds a program without `build.ps1` must leave it unset."
- Conditions: text only.
- Files: `.cargo/config.toml`

### 420. The time limit for a Windows wait is computed in three places

- State: fixed
- Review id: `winfs-build-6`
- Benefit: one rule instead of three copies, and a comment that is exact.
- Why: `client_pipe.rs` 67, `programs.rs` 191 and `watch.rs` 159 each write `u32::try_from(..as_millis()).unwrap_or(INFINITE - 1)`. The first promises that the result "never reads as `INFINITE`", but exactly 4,294,967,295 ms would. Every caller passes a short time.
- Fix: move `milliseconds` to `util.rs` as `pub(crate)` with `.unwrap_or(INFINITE).min(INFINITE - 1)`, and call it in the three places and in `client_pipe/listener.rs` 116.
- Conditions: do it with winfs-build-7, which touches the same file.
- Files: `crates/gozler-winfs/src/{util,client_pipe,programs,watch}.rs`, `crates/gozler-winfs/src/client_pipe/listener.rs`

### 421. A few small helpers repeat what the crate already has

- State: fixed
- Review id: `winfs-build-7`
- Benefit: about 35 lines less, and no bare numbers for the link tags.
- Why: checked one by one. `path_file_id` (`file_id.rs` 124) has one caller and does what `open_entry` with `Access::Inspect` and `Entry::identity` do: the same right, sharing and flags, and the same `FILE_ID_INFO`. `disk_path` (`storage.rs` 265) adds the NUL by hand. A `FILETIME` becomes a number by hand in `clock.rs` 44 and 95, `file_stat.rs` 57 and 59, and `processes.rs` 128. `read_reparse_point` (`file_id.rs` 289) compares with `0xA000_0003 | 0xA000_000C`. `pin_working_set` is exported, but only `locked.rs` calls it.
- Fix: `root_folder_id` opens the path, as UTF-16 without a NUL, with `open_entry(.., Access::Inspect, Reparse::Follow)?.identity()?.file_id`, and `path_file_id` goes. `disk_path` calls `to_wide_nul`. One `pub(crate) fn ticks(time: FILETIME) -> u64` in `util.rs`. `IO_REPARSE_TAG_MOUNT_POINT` and `IO_REPARSE_TAG_SYMLINK` from `windows-sys`, whose feature `Win32_System_SystemServices` is on. `pin_working_set` leaves the `pub use` and becomes `pub(crate)`.
- Conditions: the volume's path keeps its last backslash, or the open gives the volume and not its root folder. `clock.rs` and `file_stat.rs` return `i64` and convert. No call is added for a file.
- Files: `crates/gozler-winfs/src/{file_id,storage,clock,file_stat,processes,util,lib,working_set}.rs`

### 422. Four translated tooltips name a key otherwise than the menus do

- State: fixed
- Review id: `ui-texts-8`
- Benefit: a key has one name in each language.
- Why: the menus take key names from `key.*`: es "Arriba" and "Entrar", nl "Omhoog", tr "Yukarı". The tooltips write es "Alt+Flecha arriba" and "Enter", nl "Alt+Pijl-omhoog", tr "Alt+Yukarı ok".
- Fix: change only the four texts: `operations_page.run_first_tip` es "Alt+Arriba", nl "Alt+Omhoog", tr "Alt+Yukarı tuşlarına basın", and `settings_search.command_tip` es "Entrar". Do not build the tooltips from code, as the finding proposed. The page's keys are arms of a `match` (`src/app/file_operations/page.rs` 1759 to 1767) with no value that a text could read, so the code would hold each key a second time. 255 is Windows' limit for a name and does not change.
- Conditions: with ui-texts-5.
- Files: `crates/gozler-ui/resources/{es,nl,tr}.json`

### 423. DESIGN.md and two comments describe a text, a line and a command that changed

- State: fixed
- Review id: `ui-texts-11`
- Benefit: the documents match the window.
- Why: DESIGN.md 1256 quotes "No setting matches the search."; `settings.no_match` is "No settings match your search." DESIGN.md 1252 says "An etched line (`SS_ETCHEDHORZ`) separates groups"; the templates use `IDC_DIVIDER`, an empty static control that `thin_dividers` (`src/win/dialog.rs` 765) makes one pixel high. `resources/ids.h` 450 and `resources/gozler-ui.rc` 583 say Multi-Rename's "Edit…"; the command is "Edit names…" (`en.json` 1488).
- Fix: correct the four places; for the line: "A line one pixel high (`IDC_DIVIDER`) separates groups."
- Conditions: text only. DESIGN.md 1252 also changes in ui-texts-1.
- Files: `docs/DESIGN.md`, `crates/gozler-ui/resources/ids.h`, `crates/gozler-ui/resources/gozler-ui.rc`

### 424. The model builds the same results in many shapes

- State: fixed. Set_newer_release built the same Accepted as accept_status, so the one builder service_changed serves all three
- Review id: `ui-model-core-8`
- Benefit: about 60 lines less, and a reader sees that equal sets are equal.
- Why: confirmed. The form `{ let mut accepted = …; accepted.effects.extend(…); accepted }` stands at the end of functions that could return it directly, such as `forget_total_commander`, `set_typed_search`, `snapshot_gone`, `show_failure`, both arms of `accept_status`, and in `cancel`. `STATUS | SEARCH | INSPECTOR | KEY_BAR` stands eleven times in `core/model.rs`.
- Fix: write the effects in the literal, or extend and return without the inner block. Add two constants beside `Areas::OUTSIDE_FILTERS` (`core/model/accepted.rs` 27), one for what a job changes and one for what the service's state changes. In `accept_status`, both arms build the same `Accepted`; build it once and extend it with what the arm adds.
- Conditions: the order of the effects stays, because `apply` runs them in order and the tests compare whole `Accepted` values. Do it after ui-model-core-4 and -10, which change the same functions.
- Files: `core/model.rs`, `core/model/accepted.rs`

### 425. A code path waits for a first page that a live refresh never gets

- State: fixed
- Review id: `ui-model-core-9`
- Benefit: seven lines and one false case less in `Results::accept`.
- Why: only `rows` with `Some(first)` makes a chunk with `rest_follows` (`app/work/requests.rs` 275), and `run` calls it with `None` for `Ask::Refresh` (line 213). So the branch at `core/results.rs` 1285-1291 has no way in. The doc of `Ask::Refresh` says "answered whole". The three tests with `rest_follows: true` are for a search and a chunk.
- Fix: delete the branch and its comment.
- Conditions: none.
- Files: `core/results.rs`

### 426. Whether a list asks for a new status is decided by two rules

- State: fixed
- Review id: `ui-model-core-10`
- Benefit: one rule for "these rows left matches out, ask why". A list that already knows that its search stopped at the time limit no longer asks the service again at each chunk the person scrolls to.
- Why: `accept_results` (`core/model.rs` 3198-3217) decides from the page flags and the coverage; `explain_or_ask` (3013), used after a refresh and after a mark, decides from `Incomplete::Unexplained`. For a list settled as `Stopped`, the flags still say "unexplained", so each chunk sends a status request whose answer changes nothing.
- Fix: in `accept_results`, replace the `flags.0 && …` part and the call of `explain_incomplete` by `let mut ask = self.explain_or_ask(list);`. Keep the two other reasons there, and only when `ask` is `None`: sizes or dates that no volume in the coverage explains, and another list with a failure that ends by itself; then `ask = self.status_needed().map(Effect::Fetch)`. Read the coverage after the rows are accepted, as now.
- Conditions: one difference from today, which the finding denied: while the scope is not known and some volume is not ready, today's code waits for the mark, and the new code asks at once. That is at most one small request more, because `status_needed` allows one at a time. ui-model-core-4 makes that state rare. The tests `a_page_flag_that_the_status_does_not_explain_asks_for_status`, `a_search_stopped_at_its_time_limit_says_results_might_be_incomplete` and `rows_that_missed_a_volume_being_indexed_never_claim_the_time_limit` must stay green.
- Files: `core/model.rs`

### 427. Small repetitions in the list types

- State: fixed
- Review id: `ui-model-core-11`
- Benefit: about 50 lines less, with no change of behavior.
- Why and fix, each checked:
  - `Results::count()` (`core/results.rs` 672) only returns `total()`. Keep `total` and change the callers in `core/model.rs`, `app/main_window.rs` 3972, `app/main_window/search.rs` 553, `app/main_window/update.rs` 133 and 141, and `core/results.rs`.
  - `Model::set_taken` (`core/model.rs` 643): the loop covers `List::ALL`, Search included, so it always overwrites `search_deselect`. Start from `Deselect::Nothing`, find the `Deselect` effect with `filtered.and_then(…)`, and write the fallback once with one `unwrap_or_else`.
  - `SearchList::accept_end` (`core/search_list.rs` 209): `let Some(ended) = ended.filter(|_| current) else { … }` removes the `expect`.
  - `ExportAsk` (`core/fetch.rs` 353): hold a `Needs` in place of `want_writes` and `want_counts`, made with `Needs::of` from the exported columns, and let one method of `Needs` add the two wants for both `ExportAsk::request` and `ChunkAsk::request`.
  - The tests of `core/model.rs` build `QueryStart` seven times (4122, 4467, 4493, 4628, 5249, 5283, 6321). One helper that takes the moment replaces them. Line 912 is production code and stays.
- Conditions: the order of the wants in a request stays, because tests compare requests. Do the `ExportAsk` part with ui-model-core-2, which changes the same request.
- Files: `core/results.rs`, `core/model.rs`, `core/search_list.rs`, `core/fetch.rs`, `app/main_window.rs`, `app/main_window/search.rs`, `app/main_window/update.rs`

### 428. Two comments say what the code does not do

- State: fixed
- Review id: `ui-model-core-12`
- Benefit: the comments match the code.
- Why: the doc of `Model::polls_status` (`core/model.rs` 2652-2658) lists "an older service" among the states that start no poll, but `DaemonFailure::recovers` (`core/fetch.rs` 698) returns `true` for `TooOld`, and `docs/DESIGN.md` 687 says that it is polled. The doc of `Instance::Another` names "Allow only one Gozler window"; the caption is "Allow only one window at a time" (`resources/en.json` 620).
- Fix: move "an older service" to the states that are polled, with the reason that the setup that replaces it ends the failure. Use the caption's words.
- Conditions: do it with ui-model-core-1.
- Files: `core/model.rs`

### 429. DESIGN.md promises a cleanup of fix output files that the code does not do

- State: fixed
- Review id: `ui-window-app-9`
- Benefit: the document says what happens, and no code is added.
- Why: `docs/DESIGN.md` 1187 says that a command fix deletes "every earlier fix's file when a fix starts, because commands that still run when their window closes write after it has deleted their file". `run_commands` (`app/work/fixes.rs` 207-228) deletes only its own file and folder. The reason is gone too: since cc8fdaba, `run_watched` waits for the commands to end before the file is deleted, also after the window closed (DESIGN, "Closing the window closes the fix's delivery"). Only a process that is killed leaves a file, of a few lines, and the next download removes its folder, because `remove_old` (371) takes every `fix-` folder older than a day.
- Fix: in DESIGN 1187, replace "The file is deleted when the commands end, and every earlier fix's file when a fix starts, because … deleted their file." by "The file is deleted when the commands end, which the fix's thread waits for also after the window closed. A file that a killed Gozler left goes with the folders that the next download deletes." No code changes.
- Conditions: none.
- Files: `docs/DESIGN.md`

### 430. The comment on the live refresh timer describes an earlier design

- State: fixed
- Review id: `ui-window-app-10`
- Benefit: the comment is true again.
- Why: `Timer::Live` (`app/main_window/timer.rs`) says "Search's results sorted by writes refresh". `refresh_live` (`app/main_window.rs` 3107) refreshes every shown list, both panels included, and `Model::refreshes_live` (`core/model.rs` 1659) starts it for any sort.
- Fix: "The shown lists read the values of their rows on screen again (`Model::read_visible`)."
- Conditions: none.
- Files: `app/main_window/timer.rs`

### 431. The status bar's Cancel caption is set in two places

- State: fixed
- Review id: `ui-window-app-11`
- Benefit: seven lines less, and no text and icon set again at every status update.
- Why: `show_status` (`app/main_window.rs` 1228-1234) sets the caption at each update. `apply_text` sets the same text (1085), from the same key (`core/captions.rs` 1089), and calls `show_status` after it. `apply_text` runs at creation (987) and in `refresh_text`, which every change of the language and of the icons setting calls. `show_cancel_icon` covers the icon apart from the caption.
- Fix: delete lines 1228-1234.
- Conditions: the calls of `show_cancel_icon` when icons are switched and when the DPI changes must stay, because `show_status` no longer repeats them by accident.
- Files: `app/main_window.rs`

### 432. The filter pane finds its layout twice to show a focused control

- State: fixed
- Review id: `ui-window-app-12`
- Benefit: about nine lines less.
- Why: `reveal` (`app/main_window/filters.rs` 319-335) repeats the lookup of `scroll_filters` (289-306) and then calls it.
- Fix: `self.scroll_filters(window, |filters, position| self.placed(filters).into_iter().find(|(c, ..)| *c == control).map_or(position, |(_, rect, _)| filters.revealing(position, rect)));`
- Conditions: `scroll_filters` clones the layout and ends its borrow before it calls the closure, and `placed` reads only the pane's own controls. `scroll_filters` places nothing when the position stays.
- Files: `app/main_window/filters.rs`

### 433. The table repeats the same eight lines for 33 selection commands

- State: fixed
- Review id: `ui-panel-core-12`
- Benefit: about 200 lines less, and each selection command reads as one line: its label and its rule.
- Why: counted in core/commands.rs: 33 selection commands have no key, no check mark, no icon and `COMMANDER`. Only the label and the rule differ, and rustfmt gives each row eight lines or more.
- Fix: beside `row`, a function `selecting(label: &'static str, enabled: Enabled)` that returns the tuple of the `match` with `&[]`, `None`, `None` and `COMMANDER`. Rows become `C::InvertSelection => selecting("command.invert_selection", lists_folder),`. `OpenTab` and `CloseTab` have the same shape but are no selection commands, so they stay as they are.
- Conditions: the `match` stays, so a command without a row does not compile. No label, key or order changes. Do it after ui-panel-core-1, which touches the same rows.
- Files: core/commands.rs

### 434. Back and Forward build a list of every folder in the trail to use its first one

- State: fixed
- Review id: `ui-panel-core-13`
- Benefit: the function says what it is for: the next place.
- Why: `Trail::beyond` (core/panel/trail.rs 47) collects up to 100 places. Its only callers are `can_go` (core/panel.rs 1246), which asks whether it is empty, and `go_way` (2399), which takes the first.
- Fix: `pub(super) fn next(&self, at: usize, way: Way) -> Option<usize>`: `Way::Back => at.min(self.stops.len()).checked_sub(1)`, `Way::Forward => Some(at + 1).filter(|at| *at < self.stops.len())`. `can_go` uses `.is_some()`, `go_way` uses `?`. Doc comment: "The place that `way` goes to from `at`."
- Conditions: keep the `min`, because `at` can lie past the end after the trail was cut.
- Files: core/panel/trail.rs, core/panel.rs

### 435. One copy of "a folder as UTF-16 with a `\` at its end" is left

- State: fixed. Both copies.
- Review id: `ui-panel-core-14`
- Benefit: one owner for the rule, three lines less.
- Why: `filter_taken` (core/panel/rows.rs 610-613) writes by hand what `wide_folder` (core/panel.rs 1876) does.
- Fix: `let mut path = super::wide_folder(folder);` in place of the four lines. `wide` above it stays, because `Taken::in_folder` and `Taken::contains` take the folder without the `\`.
- Conditions: the text is converted twice, once for each calculation and only in a folder with a taken entry.
- Files: core/panel/rows.rs

Addition, from the comparison for duplicates:

- Benefit: 3 more lines go, and the rule has one owner.
- Why: `choose_files` (`core/compare.rs` 116-119) writes by hand what `wide_folder` (`core/panel.rs` 1876) does. The entry's title says that one copy is left; there are two.
- Text to add to the fix of ui-panel-core-14: "In `choose_files` (`core/compare.rs` 116-119): `let mut second = wide_folder(folder);` in place of the four lines. Make `wide_folder` `pub(super)`, because `core::compare` is beside `core::panel`." Its title becomes "Two copies of "a folder as UTF-16 with a `\` at its end" are left".
- Conditions: the same result for every folder. Its test `two_files_come_from_the_selection_or_the_same_name` stays.
- Files: `core/compare.rs`, `core/panel.rs`

### 436. Small repetitions in the part

- State: fixed
- Review id: `ui-panels-app-7`
- Benefit: five small rules have one place each.
- Why: each pair was read. Point 3 (let `end_drag_in` take and retire the drag) is dropped: `dropped` (app/main_window/drops.rs 365) needs the drag's target after `end_drag_in`, so the call would have to move behind the accepted transfer to save three lines.
- Fix:
  1. app/main_window/panels.rs 1922-1927: `panel::last_name(&path).encode_utf16().collect()`.
  2. app/main_window/drops.rs, both `search.list.hwnd().parent().kill_timer(Timer::DropScroll.id())`: `self.hwnd().kill_timer(..)`, as the same file does at 309.
  3. app/main_window/synchronize.rs 311, 465 and 576: `const POLL_MS: u32 = 200;`, as transfer.rs and unlock.rs have.
  4. `FILE_NOT_FOUND` (app/work/unlock/find.rs 39, free.rs 33) and `SHARING_VIOLATION` (free.rs 36, core/unlock.rs 19): one `pub(crate) const` each in core/unlock.rs beside `ACCESS_DENIED`.
  5. app/main_window/panels.rs 74, 111, 181 and 205: `RefCell`, which the file imports.
- Conditions: no behavior changes. Do point 4 after ui-panels-app-5, which touches the same file.
- Files: app/main_window/panels.rs, app/main_window/drops.rs, app/main_window/synchronize.rs, app/work/unlock/find.rs, app/work/unlock/free.rs, core/unlock.rs

### 437. Two handlers keep a `RefCell` borrowed across Win32 calls

- State: fixed
- Review id: `ui-dialogs-app-9`
- Benefit: window rule 1 holds everywhere, so a later change cannot turn these two places into a crash.
- Why: `About::message` (app/dialogs.rs 97-107): the guard of `transparency.borrow_mut()` is a temporary of the `if let` condition and lives through `surface.set_transparency(enabled)`. `StatusBar::place_activity` (app/status_bar.rs 380 on) binds `self.indexing.borrow_mut()` with `let` and keeps it to its end, while it creates, places and shows child windows. No path that borrows twice was found, so nothing fails today.
- Fix: `About::message`: `let enabled = self.transparency.borrow_mut().as_mut().and_then(Transparency::take);` as a statement of its own, then draw. `place_activity`: `let mut indexing = self.indexing.take();` and `self.indexing.replace(indexing)` before the return at the end and before the early return when `Indexing::create` fails. The return above the borrow (no font) needs nothing.
- Conditions: the vector goes back on both paths.
- Files: app/dialogs.rs, app/status_bar.rs

### 438. Every dialog with a balloon repeats how a balloon is made, kept and hidden

- State: fixed. Also moves New folder's and Rename's use of the balloon into one owner, NameCharacters in app/dialogs.rs (see 357).
- Review id: `ui-dialogs-app-10`
- Benefit: about 50 lines less, and one owner for the rules that ui-dialogs-app-4, the "balloon over other programs" item and ui-win-4 need.
- Why: `Balloon::create` stands in seven places (app/dialogs.rs 296, 427, 551; app/settings.rs 3016, 3422; app/main_window/multi_rename/asks.rs 145; app/main_window/rename.rs 131), each with a `OnceCell<Balloon>` and an `if let Some(balloon) = self.balloon.get()` before each use. `CustomDate::refuse` and `CustomSize::refuse` are the same function. `CommandShortcut` keeps `said` beside the balloon, only to know what the balloon shows.
- Fix: in win/controls.rs, `Balloon` becomes `Default` and holds a `OnceCell` with the tip's window and its owner, and a `RefCell<Option<(Hwnd, String)>>` with the control and the text that show now.
  - `show(control, text)` makes the window at the first use. The owner is the control's top-level window (`GetAncestor(control, GA_ROOT)`), so no caller passes it, and a control on a page of Settings gets the dialog. A `show` of the same text at the same control does nothing.
  - `hide()` does nothing when nothing shows.
  - The fields become plain `Balloon`; the seven create blocks and the `get()` checks go. `point_at(&Balloon, control, text)` stays, and one `refuse(dialog, &balloon, id, text)` replaces the two.
  - `CommandShortcut::said` goes, because `Balloon` now leaves an equal balloon alone.
  - The end of `SettingsDialog::message` becomes: show the note when there is one, else hide.
- Conditions: `point_at` moves the focus also when Windows made no balloon. The tip is owned by the dialog, so Windows destroys it with the dialog. `dark::control` is still applied when the tip is made. No borrow of the cell is held across a send. Do this first, then ui-dialogs-app-4, the balloon item below and ui-win-4.
- Files: win/controls.rs, app/dialogs.rs, app/settings.rs, app/main_window/rename.rs, app/main_window/multi_rename/asks.rs

### 439. Each caller of a tooltip decides how a line ends

- State: fixed. The one-line show_tip of the drive cards goes too, because it only forwarded.
- Review id: `ui-dialogs-app-11`
- Benefit: one place decides how a tip starts a new line.
- Why: `set_tip` and the footer (app/file_operations/page.rs 1416, 1452) and the drive cards (app/file_operations/drives.rs 359) replace `\n` by `\r\n`; the tip of a progress row (core/file_operations.rs, `card`) and `align_values` (core/text.rs 690) give `\n` alone. Whether Windows breaks a tip at `\n` alone is not documented, so the progress row's tip is not proven wrong. The author's fix is wrong in one part: the texts of core/captions/settings.rs 386 and 523-530 and of core/include.rs 159 go to a list view's info tip (`DialogProc::info_tip`), not to `Tooltip`, so `Tooltip::set_tool` would not convert them.
- Fix: in `Tooltip::set_tool` (win/controls.rs), after the values are aligned, turn every line end into `\r\n`: `text.replace("\r\n", "\n").replace('\n', "\r\n")`, only when the text holds a `\n`. The three `replace` calls go. The texts in `core` stay as they are.
- Conditions: a text that already holds `\r\n` stays the same.
- Files: win/controls.rs, app/file_operations/page.rs, app/file_operations/drives.rs

### 440. A comment in New folder says that a pasted name keeps forbidden characters

- State: fixed
- Review id: `ui-dialogs-app-12`
- Benefit: no false comment.
- Why: app/dialogs.rs 577. A paste sends `EN_CHANGE`, which arrives as `Edited`, and `refuse_characters` removes the characters before Create can run. The branch itself is needed, because `typed::entry_name` also refuses reserved names.
- Fix: delete the comment line.
- Conditions: none.
- Files: app/dialogs.rs

### 441. "Runs as administrator" is implemented twice

- State: fixed
- Review id: `ui-win-7`
- Benefit: one owner for one question.
- Why: `instance::is_elevated` (win/instance.rs 152) and `gozler_winfs::is_elevated` (gozler-winfs/src/elevation.rs 23) read `TokenElevation` of this process, and both answer false when Windows refuses. `gozler-ui` already depends on `gozler-winfs`.
- Fix: app/cleanup.rs 36, app/mod.rs 166 and 203 and win/tray.rs 114 call `gozler_winfs::is_elevated`; `instance::is_elevated` goes. `Process::is_elevated` and `may_run_as_administrator` keep `token_information`.
- Conditions: about 8 lines and one `unsafe` block less. The token's own handle is part of ui-win-8.
- Files: win/instance.rs, win/tray.rs, app/cleanup.rs, app/mod.rs

### 442. Hand-written handle owners do what `OwnedHandle` does

- State: fixed
- Review id: `ui-win-8`
- Benefit: about 40 lines and six `unsafe` blocks less.
- Why: `FirstInstance` and `Process` (win/instance.rs 35, 85), `Process` (win/shell.rs 881, with `unsafe impl Send` and a `From` through `ManuallyDrop`), `Stop` (win/shortcut.rs 108, a handle kept as `isize`) and `UiThread` (win/work/watchdog.rs 50) each close one handle in their own `Drop`. `OwnedHandle` closes itself and is `Send` and `Sync`. win/shell.rs 1008-1028 already uses it.
- Fix: each type holds an `OwnedHandle`; its `Drop`, the `unsafe impl Send` and the `ManuallyDrop` conversion go, and `From<Process> for OwnedHandle` returns the field. `token_information` puts its token into an `OwnedHandle` too. The types stay, because their methods name what the handle is.
- Conditions: the `windows` crate already turns a null handle of `CreateMutexW`, `OpenProcess`, `OpenThread` and `CreateEventW` into an error, and `start_as_administrator` already refuses an invalid process, so no new check is needed. `claim` reads `GetLastError` before anything else runs. `FirstInstance` still closes when it drops. After ui-win-7.
- Files: win/instance.rs, win/shell.rs, win/shortcut.rs, win/work/watchdog.rs

### 443. The point in a mouse message is decoded in four places

- State: fixed
- Review id: `ui-win-9`
- Benefit: the signed 16-bit rule, which matters for a screen left of or above the main one, stands once.
- Why: `client_point` (win/window.rs 1399), `context_point` (646), the `WM_MOUSEWHEEL` arm of `decode` and `TrayEvent::decode` (win/tray.rs 50) each split a value into two signed words.
- Fix: `client_point` becomes `pub(super) fn point(value: usize) -> (i32, i32)`, and the three others call it. `context_point` keeps its test for -1.
- Conditions: about 10 lines less; no change of behavior.
- Files: win/window.rs, win/tray.rs

### 444. Windows constants are written again by hand beside the crate's own names

- State: fixed. The constants of win/folder/work.rs are done; those of win/clipboard.rs follow with ui-win-11
- Review id: `ui-win-10`
- Benefit: about 12 lines less, and no number without a name.
- Why: win/folder/work.rs 42-50 defines eight error codes and `FILE_ATTRIBUTE_DIRECTORY` as numbers beside imports from the `windows` crate, and line 286 writes `code: 13`. win/clipboard.rs 42-45 defines the two drop effects that win/drop_target/work.rs imports.
- Fix: import the names. `failure_of` matches `WIN32_ERROR(error.code)` against the imported constants, so no local constant is needed for the patterns. Use `ERROR_INVALID_DATA.0`, `FILE_ATTRIBUTE_DIRECTORY.0`, as win/folder.rs does, and `DROPEFFECT_COPY.0` and `DROPEFFECT_MOVE.0`.
- Conditions: together with ui-win-1, which compares two of these codes in `stat`.
- Files: win/folder/work.rs, win/clipboard.rs

### 445. Three small pieces of the shell and clipboard code exist twice

- State: fixed. As written; TaskbarProgress and the administrator shield both call instance::taskbar
- Review id: `ui-win-11`
- Benefit: about 20 lines less, and COM is left through one guard.
- Why: 1. `read` (win/clipboard.rs 353) and `drop_paths` (win/clipboard/work.rs 191) turn the paths of an `HDROP` into `PathBuf`s with the same lines. 2. `dates_taken` (win/shell.rs 1140) enters and leaves COM by hand, although `Apartment` (win/drop_target/work.rs 12) is that guard. 3. `mark_taskbar_button` (win/instance.rs 218) and `TaskbarProgress::new` (win/file_operations.rs 200) both create `ITaskbarList3` and call `HrInit`.
- Fix: 1. One function in win/clipboard/work.rs that takes the `HDROP` and gives `Vec<PathBuf>`; both call it. `shell::drop_paths` keeps its `Vec<Vec<u16>>`, which `dropped_files` needs. 2. `Apartment` moves to win/shell.rs, and `dates_taken` holds `let _apartment = Apartment::enter();`. 3. `pub(super) fn taskbar() -> Option<ITaskbarList3>` in win/instance.rs, used by both.
- Conditions: `dates_taken` goes on when the thread is already in another apartment, so it does not use `?`. With ui-win-15, which touches `Apartment`'s users.
- Files: win/clipboard.rs, win/clipboard/work.rs, win/shell.rs, win/drop_target/work.rs, win/instance.rs, win/file_operations.rs

### 446. A Viewer is offered each key twice, and the comment that explains it is out of date

- State: fixed. Taken back in part: the arm stays with a correct comment, because without it a second Viewer got no keys while a dialog of the first one was open.
- Review id: `ui-win-12`
- Benefit: one path for a Viewer's keys, and no false comment.
- Why: the `WM_KEYDOWN` arm of `area_procedure` (win/viewer.rs 113) says that a modal dialog's loop dispatches the area's keys without offering them. Since `MessageFilter` (win/window.rs 860-923) the loops of dialogs and message boxes give each message to `route_other`, which calls `offer_key` first, as `run_messages` does. So a key that the Viewer does not take is offered a second time when it is dispatched. The arm acts alone only inside a handler that the hook started, where `message_filter` passes keys on so that they are "not routed into the handler that is running".
- Fix: delete the arm and its comment. `offer_key` loses `pub(super)`.
- Conditions: when Windows refuses the hook, a Viewer gets no keys while a dialog is open, which the comment of `MessageFilter::install` already accepts.
- Files: win/viewer.rs, win/window.rs

### 447. Some COM references are released after their thread left COM

- State: fixed
- Review id: `ui-win-15`
- Benefit: the code does what the comment of `Apartment::drop` says.
- Why: in win/drop_target/work.rs, `read` owns `data` and `Completion::run` owns `self`; Rust drops both after `_apartment`, so the last `Release` of an agile reference can come after `CoUninitialize`. No document allows or forbids this for `IAgileReference`, and no failure is known. `Setup::run` is not affected: `self.data` keeps a second reference, which leaves the function in `Prepared`.
- Fix: in `read`, after the apartment is entered, move the reference into a local (`let reference = data;`). In `Completion::run`, after the apartment is entered, `let Completion { data, operation, performed, result } = self;`. Locals drop in reverse order, so the guard goes last.
- Conditions: two lines; no change of behavior. With ui-win-11.
- Files: win/drop_target/work.rs

### 448. The clipboard block is written through a slice of memory that was never set

- State: fixed
- Review id: `ui-win-16`
- Benefit: the `unsafe` block meets the documented contract of the function that it calls.
- Why: `ClipboardBlock::written` (win/clipboard.rs 192) makes a `&mut [u8]` from `GlobalAlloc(GMEM_MOVEABLE, ..)`. The documentation of `from_raw_parts_mut` requires initialized values. Both writers fill every byte and read none, so nothing fails today.
- Fix: `GHND` instead of `GMEM_MOVEABLE`, which also clears the block, and the SAFETY comment says so.
- Conditions: it clears the block once for each Copy, on the worker's thread, not the window's.
- Files: win/clipboard.rs

### 449. One owner places the controls of the dialogs that the person can resize

- State: fixed. The new file is src/win/dialog/resizing.rs.
- Review id: `ui-layout-core-6`
- Benefit: the resize and DPI rule stands once, so a fix in it reaches both dialogs.
- Why: `Layout { dpi, client, minimum, controls }`, `minimum_size` and `resized` are the same in `src/app/main_window/multi_rename.rs:585-590, 2581-2621` and `src/app/main_window/synchronize.rs:127-132, 642-705`. Only the question which edges of a control follow the dialog differs. No other dialog implements `resized`.
- Fix: a type `Resizing` in a file under `src/win/dialog/`, with the four fields, the current `dpi` as a `Cell`, and one `Anchor` for each control: four independent booleans `right`, `wider`, `down`, `taller`. Methods: `new(dialog, minimum, &[(u16, Anchor)])`, `minimum_size()` and `resized(dialog)`. Multi-Rename: list wider and taller; status text wider and down; the others right and down. Synchronize: Browse buttons right; OK and Cancel right and down; list wider and taller; summary and hint wider and down; Compare none; the rest wider. Both dialogs keep an `OnceCell` of it and lose their `dpi` cell.
- Conditions: only Multi-Rename saves its size; the finding says that both do. Multi-Rename's minimum includes what wider buttons took (`taken`), so the caller gives the minimum. Until the cell is set, `minimum_size` gives `None`. The move stays one `move_children` call. The net gain is about 40 lines, because the new type costs some.
- Files: `src/app/main_window/multi_rename.rs`, `src/app/main_window/synchronize.rs`, `src/win/dialog.rs`, one new file under `src/win/dialog/`

### 450. The window has one rule for where an extension starts, not two

- State: fixed
- Review id: `ui-layout-core-7`
- Benefit: Multi-Rename, Rename and the transfer dialogs can never split a name differently.
- Why: `extension_dot` (`src/core/multi_rename.rs:321-326`) and `panel::stem` (`src/core/panel.rs:1886-1891`) test the same: the last dot, not a leading one, none for a folder. `extension_dot(name, folder)` equals `panel::stem(name, folder).len()` for every input.
- Fix: delete `extension_dot` and use `panel::stem(name, is_folder).len()` at its three uses (`:204`, `:242`, `:953`). Move the remark "as Keep both's numbering splits it" to `stem`.
- Conditions: the engine's `split` (`crates/gozler-fileops/src/names.rs:135-141`) stays: another crate, on UTF-16 units. No behavior changes.
- Files: `src/core/multi_rename.rs`, `src/core/panel.rs`

Addition, from the comparison for duplicates:

- Benefit: nobody merges the fourth form by mistake.
- Why: `stem_of` (`core/panel/selecting.rs` 319) cuts the extension from the folded bytes of a name, through `gozler_core::query::extension`, for the masks of Select files. `panel::stem` works on text.
- Text to add to the conditions of ui-layout-core-7: "`stem_of` (`src/core/panel/selecting.rs` 319) stays: it works on the folded bytes of a name and takes the extension from `gozler_core::query::extension`, as the search does." No code changes.
- Files: none

### 451. The longest name of an entry stands with the other name rules

- State: fixed
- Review id: `ui-layout-core-8`
- Benefit: a reader finds the limit where the characters and the device names are.
- Why: `LONGEST_NAME` (`src/core/multi_rename.rs:36`) is a rule of Windows for any name. Commander's Rename imports it from Multi-Rename (`src/app/main_window/rename.rs:11, 114`), while `core::typed` owns "Names the person types".
- Fix: move the constant with its comment to `src/core/typed.rs`; the three users import it from there.
- Conditions: the value stays. ui-texts' finding on limits in texts also reads this constant, so do the move first.
- Files: `src/core/typed.rs`, `src/core/multi_rename.rs`, `src/core/multi_rename/mask.rs`, `src/app/main_window/rename.rs`

Addition, from the comparison for duplicates:

- Benefit: nobody looks for a shared constant across the crates.
- Why: `MAX_NAME` (`crates/gozler-fileops/src/copy/cut.rs` 38) and `MAX_NAME_UTF16_BYTES` (`crates/gozler-core/src/types.rs` 83) hold the same limit of Windows, each private to its crate and the second in bytes. Windows fixes the value, so the copies cannot drift.
- Text to add to the conditions of ui-layout-core-8: "`MAX_NAME` in gozler-fileops and `MAX_NAME_UTF16_BYTES` in gozler-core stay; one constant for each crate is enough." No code changes.
- Files: none

### 452. A comment in the masks names a parameter that does not exist

- State: fixed
- Review id: `ui-layout-core-11`
- Benefit: the comment is true.
- Why: the doc comment of `letters` (`src/core/multi_rename/mask.rs:438-440`) speaks of `index`; the parameter is `steps`.
- Fix: "The letters `steps` steps after `start`, as …" becomes "The letters that follow `start` by `steps`, as `aa`, `ab` … `az`, `ba`, in the case of `start`'s first letter, never fewer than `start` has."
- Conditions: none.
- Files: `src/core/multi_rename/mask.rs`

### 453. Retry stands 8 px under the Viewer's message and 14 px under a panel's

- State: fixed
- Review id: `ui-layout-core-14`
- Benefit: the same message looks the same, and the comment is true.
- Why: `viewer_message` (`src/core/layout.rs:581-606`) says "Retry under it, as a panel's Retry is" but uses `RELATED`; a panel's Retry uses `GROUP` (`:768`).
- Fix: use `GROUP` in `viewer_message`.
- Conditions: no test pins the 8 px; `src/app/viewer.rs:622` is the only caller.
- Files: `src/core/layout.rs`

### 454. The status bar's layout no longer computes places that nothing uses

- State: fixed. Status_bar.rs needed no edit.
- Review id: `ui-layout-core-15`
- Benefit: three functions lose their shifts, and a test stops checking places that a person never sees.
- Why: `Work::show` and `Indexing::show` replace the `x` of `StatusLayout::progress` and `cancel`, and `src/app/status_bar.rs` reads only their widths (`:320, 325, 393, 411, 415, 517`). `fit_groups`, `drop_view_group` and `for_dialog` still move that `x`. The `y` and the heights are used.
- Fix: make both fields a `Size`. `Work::show` and `Indexing::show` centre them in `area`, as they do for the text; `Indexing::show` takes `layout.progress` as a `Size`. `for_dialog` computes `running_text` from the widths: `width - view - inset - cancel - related - progress - related - inset`, at least 0. Remove the four shifts. In `every_control_fits_without_overlap`, remove the check of the two places side by side, and keep as one assertion that `running_text`, the bar, Cancel and their gaps fit the middle group, and that both heights fit the status bar.
- Conditions: centring in the middle group instead of in the bar can move a bar by 1 px through rounding. It then stands level with the transfer's bar, which is already centred that way. In a very narrow Settings dialog the old `max(view)` limits have no effect any more, because no control used them.
- Files: `src/core/layout.rs`, `src/app/status_bar/work.rs`, `src/app/status_bar/indexing.rs`, `src/app/status_bar.rs`

### 455. An icon is declared in two places instead of three

- State: fixed
- Review id: `ui-layout-core-16`
- Benefit: about 75 lines go, and the compiler then refuses two icons with one code point.
- Why: `src/core/glyph.rs` says "a new one is one line here", but each icon stands in the enum, in `ALL: [Glyph; 74]` and in the `match` of `code_point`. `data` searches `ALL` for the position. `Switch` and `TwoPage` have no comment and stand out of order.
- Fix: `#[repr(u32)]` and a value for each variant (`Accept = 0xE8FB`). `code_point` is `char::from_u32(self as u32)` with `expect("every value is a character of the icon font")`. `data` is `self as usize`. `from_data` finds the variant in `ALL` whose `data` is equal. The module comment says two lines: the variant and `ALL`. Sort and describe `Switch` and `TwoPage`.
- Conditions: I checked that no code point stands twice today, so the enum compiles. The item data lives only inside the process (`src/win/menu.rs`, `src/win/toolbar.rs`, `src/win/dark.rs`), is never 0, and fits after the toolbar's shift by one bit. `from_data` searches 74 entries for each menu item drawn, which is nothing.
- Files: `src/core/glyph.rs`

### 456. The transfer entry of the status bar no longer keeps a second copy of what its controls show

- State: fixed
- Review id: `ui-controls-win-3`
- Benefit: about 40 lines and one state go, and the entry follows window rule 19 as the warnings beside it do.
- Why: `Applied` (`src/win/status_transfer.rs:28-36`) decides whether to move the parts and to set the icon. `place_children` (`src/win/mod.rs`) already skips a child at its rectangle, and `GlyphLabel::show_colored` (`src/win/controls.rs:627-634`) already skips an equal icon. DESIGN.md, "Where the unsafe lives": native readback, no second model. Windows broadcasts `WM_SETTINGCHANGE` to top-level windows only, so that half of the arm in `state_procedure` never runs.
- Fix: as the finding says. Delete `Applied`, `State::applied`, `previous`, `geometry_changed`, `appearance_changed`, the theme arm and the private `set_text` (`Hwnd::set_text` compares too). `glyph` becomes a local, `caption.glyph.filter(|_| layout.icon.is_some())`. Always call `move_children` and, with a glyph, `show_glyph`. Correct the comments of `State::entry` and `state_procedure`, and the imports.
- Conditions: `progress` and `paused` stay in `State`, because Windows cannot return the marquee mode. The cost is a few rectangle reads for each render. ui-dialogs-app's finding on `set_moving(false)` touches the same function, so do them together.
- Files: `src/win/status_transfer.rs`

### 457. The search for a toolbar's access key uses the window helpers that exist

- State: fixed
- Review id: `ui-controls-win-4`
- Benefit: about 22 lines and two `unsafe` blocks go.
- Why: `press_access_key` (`src/win/toolbar.rs:498-522`) repeats `dialog::add_descendants` (`src/win/dialog.rs:1142-1153`), which `dark.rs` and `present.rs` already use, and `is_toolbar` (`:524-530`) repeats `Hwnd::is_class`.
- Fix: collect with `super::dialog::add_descendants(window, &mut children)`, filter with `child.is_class("ToolbarWindow32") && child.is_visible()`, and delete the callback, `is_toolbar` and the unused imports.
- Conditions: both use `EnumChildWindows`, so the order stays. `is_class` is private to `win`, which `toolbar` can call.
- Files: `src/win/toolbar.rs`

### 458. The two simple lists use the list view's own operations instead of writing them again

- State: fixed. Both lists share a small selected_row for the conversion to usize.
- Review id: `ui-controls-win-5`
- Benefit: about 45 lines go, and the rule for the room beside the scroll bar stands once.
- Why: `IconList` and `ReportList` (`src/win/controls.rs`) wrap the control that `ListView` wraps, and repeat `next_selected(None)`, `set_state`, `ensure_visible`, `show_info_tips`, `fill_width` and `cell_text`. I compared each pair; they do the same.
- Fix:
  - `selected` of both: `ListView(self.0).next_selected(None)`, converted to `usize`.
  - The one-row select in `IconList::set_items` and `ReportList::set_rows`: `ListView(self.0).set_state(index, both, both)`; the scroll in `set_rows`: `ensure_visible`.
  - `IconList::show_info_tips` calls `ListView`'s.
  - `ListView::width_for(count: u64)` holds the rule of `fill_width`; `fill_width` calls it with `self.count()`, `IconList::text_width` with its new count.
  - `IconList::text` calls `cell_text(index, 0)`, made `pub(in crate::win::controls)`.
  Leave the comparison of texts in `IconList::set_items` as it is: its items are pairs, so `same_texts` would need a list built only for the call.
- Conditions: never `select_only` there, because it clears every row first and sends more notices (item 223 of the last review). `ReportList::show_info_tips` stays, because it also turns the label tip off. `cell_text` reads up to 1,024 units instead of 260, which only helps long paths.
- Files: `src/win/controls.rs`, `src/win/controls/list_view.rs`, `src/win/controls/list_view/auto_fit.rs`

### 459. Answering a control with a text is written once instead of three times

- State: fixed
- Review id: `ui-controls-win-6`
- Benefit: one `unsafe` copy into a foreign buffer instead of three, with one set of checks.
- Why: `TipRequest::set` (`src/win/toolbar.rs:478`), `InfoTip::set` (`src/win/notify.rs:378`) and `DispInfo::set_text` (`:418`) do the same. `InfoTip::set` lacks the test for a null pointer that the other two have.
- Fix: `pub(super) unsafe fn copy_text(buffer: PWSTR, room: i32, text: &str)` in `notify.rs`, `#[inline]`, with the body of `DispInfo::set_text`, which allocates nothing. Its safety contract: `buffer` is null or has room for `room` units. The three methods call it.
- Conditions: it runs for each cell that a list draws, so it must not allocate. `InfoTip::set` still answers `LRESULT(0)`.
- Files: `src/win/notify.rs`, `src/win/toolbar.rs`

### 460. A settings page passes on every answer of its dialog, not one chosen kind

- State: fixed
- Review id: `ui-controls-win-7`
- Benefit: a list with editable names or a virtual list on a page works at once, and a false comment goes.
- Why: `page_procedure` (`src/win/dialog.rs:814-822`) copies the answer only for `LVN_GETEMPTYMARKUP`. Its comment says that the dialog leaves its answer unset for the others, but `procedure` also sets one for `LVN_ODFINDITEMW` (472-477) and `LVN_ENDLABELEDITW` (555-557). No page has such a list today, so nothing fails now.
- Fix: for `WM_NOTIFY`, always `SetWindowLongPtrW(hwnd, DWLP_MSGRESULT, answer)`, with the comment "The control reads its answer from the page, so the page gives it the dialog's." In `procedure` (673-693), the `match` that lists 18 messages only to give `None` becomes `if let DialogMessage::Command { id } = message { Some(id) } else { None }`.
- Conditions: when the dialog's procedure does not handle a notification, `SendMessageW` gives 0 and the page answers 0, as now.
- Files: `src/win/dialog.rs`

### 461. DESIGN.md says that no control's subclass opens an update, but one does

- State: fixed
- Review id: `ui-controls-win-8`
- Benefit: nobody removes a correct call because the document forbids it.
- Why: `docs/DESIGN.md` ("Where an update ends") says "a control's subclass never enters". The list's subclass enters for its own `WM_TIMER` (`src/win/controls/list_view/auto_fit.rs:347-354`), and its comment gives the reason. It is the only subclass that does: the other three calls of `present::enter` are in window and dialog procedures.
- Fix: DESIGN.md, after "until the mouse goes up": "The one exception is a timer that the subclass set itself, such as the wait before a list fits its columns: that message runs no loop of the control." In `docs/plans/presenter.md`, add the same exception to the rejected item "`present::enter` in control subclasses" and to the convention at line 14.
- Conditions: text only.
- Files: `docs/DESIGN.md`, `docs/plans/presenter.md`

### 462. Small values and calls that exist twice in the window layer

- State: fixed
- Review id: `ui-controls-win-9`
- Benefit: four facts stand once.
- Why: `rgb` stands in `src/win/gdi.rs:377` and `src/win/dark.rs:328`; `CLR_DEFAULT` in `dark.rs:881` and `notify.rs:510`; `DispInfo::set_image` (`notify.rs:440`) writes -2 with a comment that names `I_IMAGENONE`; `Edit::has_selected_text` (`controls.rs:332`) unpacks `EM_GETSEL` as `Edit::selection` does.
- Fix: keep the `const fn rgb(u8, u8, u8)` in `gdi.rs` as `pub(super)`. Keep `CLR_DEFAULT` as a `COLORREF` in `notify.rs` as `pub(super)`; `dark.rs` uses `CLR_DEFAULT.0 as isize`. Import `I_IMAGENONE`. `has_selected_text` compares the two values of `selection()`. Leave out the fifth item, a helper for the `CAccPropServices` object: it saves about four lines and adds a function between two short ones that read well.
- Conditions: no behavior changes.
- Files: `src/win/gdi.rs`, `src/win/dark.rs`, `src/win/notify.rs`, `src/win/controls.rs`

### 463. The window decides in one place whether two paths name the same folder

- State: fixed
- Review id: `dup-4`
- Benefit: one rule instead of three, and the comment "as Windows compares names" becomes true.
- Why: `folder_key` (`core/panel.rs` 1776) uses `gozler_core::fold::fold`, the form for searching, which also takes the two spellings of `é` (one character, or `e` and an accent) for one. NTFS can hold two such folders beside each other; then `Ctrl+Right` from one to the other does nothing (`show_in`, 2625), and only one of them can be a favorite. `core/drop_target.rs` 219 uses `to_lowercase`, and `app/indexed_folders.rs` 431 ignores case only for A to Z. The rule of Windows exists: `fold_name_into` in `gozler_core::fold`. A person meets the difference very rarely; the gain is the one rule.
- Fix:
  1. `folder_key`: `let mut key = Vec::new(); fold_name_into(folder.trim_end_matches('\\').as_bytes(), &mut key); key`. Make it `pub(super)`.
  2. `drop_target::fold`: `String::from_utf8(folder_key(path)).expect("folding text gives text")`. Its comment says "in capitals" instead of "in lower case", and the example `c:` in the comment of `root` becomes `C:`.
  3. `indexed_folders.rs` 431: `same_folder(child_name, name)`.
  4. `crates/gozler-core/src/fold.rs`, first lines: `fold` "keeps accents, for telling names apart as Windows does" is false, as the same comment says 13 lines later. Write "which keeps accents, for matching without regard to case".
- Not to do:
  - `relative_to` (`core/file_operations/failed.rs` 757). The folder and the paths below it come from one operation, in one spelling, and the worst result is a longer path. A comparison of parts would be more code.
  - A shared `holds` for `within` and `is_within`. One works on text, because `parent` and `root` beside it do, and the other on keys. It is one short expression each, and the shared form saves nothing.
- Conditions: every user of `folder_key` compares a key with another key of the same function, and no key is saved (`drive_folders` lives only in memory). `Dragged` keeps folding each path once, when the drag enters. The comparison of entry names in a panel (`rows::same_name`) keeps the search form, which the quick search needs. The number of lines stays the same. ops-queue-9 is the same rule in the engine; independent.
- Files: `core/panel.rs`, `core/drop_target.rs`, `app/indexed_folders.rs`, `crates/gozler-core/src/fold.rs`

### 464. The function that puts `\\?\` before a path exists twice, in the engine and in the window

- State: fixed. `win/folder.rs` calls it as `gozler_winfs::verbatim`, because its own `verbatim(&str)` stays under that name.
- Review id: `dup-5`
- Benefit: one owner for the form of a path that `open_entry` needs.
- Why: `verbatim` (`crates/gozler-fileops/src/receive.rs` 602) and `verbatim_wide` (`win/folder.rs` 236) have the same three branches and give the same result for every input, for the same reason: `gozler_winfs::open_entry` asks for "a full path with the `\\?\` or `\\?\UNC\` prefix" (`entry.rs` 163). gozler-winfs is the right owner. It needs nothing from gozler-core, so the ban in `deny.toml` holds, and preparing a path for a Win32 call is what its `util.rs` does already. All callers are Windows code.
- Fix: move the function to `crates/gozler-winfs/src/entry.rs` beside `open_entry` as `pub fn verbatim(path: &[u16]) -> Vec<u16>`, with the doc comment of `receive.rs`, which says more, and the shorter body of `win/folder.rs` (`concat`). Export it in `lib.rs`. Delete both copies and change the imports. `folder::verbatim(&str)` stays as the one-line form for text and calls it. `plain` and `volume_root` stay in `receive.rs`, because only the engine uses them.
- Conditions: no change of behavior. The engine calls it once for each selected entry or folder, not for each file in a folder, and the shorter body allocates no more than the old one. The small `verbatim` in `tests/calls_per_file.rs` 76 can stay: it takes a `Path` on a local drive. Do it before ops-rest-15, which touches the same lines of `receive.rs`, `delete/walk.rs`, `prepare.rs` and `renames/windows.rs` last. About 12 lines go.
- Files: `crates/gozler-winfs/src/entry.rs`, `crates/gozler-winfs/src/lib.rs`, `crates/gozler-fileops/src/receive.rs` and the files that import `verbatim` from it, `win/folder.rs`, `win/compare.rs`, `win/viewer/work.rs`, `app/work/unlock/find.rs`

### 465. "Parts with a middle dot between them, without the empty ones" is written twice

- State: fixed. As written, `Strings::join_parts`
- Review id: `dup-6`
- Benefit: one function and one text for the separator, instead of two of each.
- Why: `joined` (`core/captions.rs` 1165) is `joined_parts` (`core/file_operations.rs` 1021) for two parts: both leave out an empty part and put " · " between the others. They use two texts, `status.view` ("{0} · {1}") and `file_operations.separator` (" · "), which are equal in all four languages.
- Fix:
  1. A method of `Strings` in `core/text.rs`: `pub(crate) fn join_parts(&self, parts: impl IntoIterator<Item = String>) -> String`, with the body of `joined_parts` and the text `status.separator`.
  2. Delete `joined`, `joined_parts`, `status.view` and `file_operations.separator`. The callers of `joined` pass an array of two.
  3. `core/operations.rs` 225, `core/captions/status.rs` 505, `core/drives.rs` 517 and `core/synchronize.rs` 158 call the method; `status.rs` then needs no test for an empty backlog. `app/compare.rs` 2039 calls it too.
  4. `probe.ps1` 915 reads `status.view`, which the finding missed: `$ViewSeparator = Caption 'status.separator'`. The line goes if ui-texts-4 deletes the script.
- Not to do: `app/dialogs.rs` 57 is a fixed line of two texts and never has an empty part. `app/status_bar.rs` 308 has no catalogue. `status.selected`, `status.progress_percent`, `viewer.status_text` and `viewer.status_hex` are sentences with places of their own.
- Conditions: the shown texts stay the same. ui-ops-core-10 deletes another `joined`, in `core/file_operations.rs` 541; its remark "`captions::joined` is another function and stays" no longer holds after this change. Do this after ui-ops-core-8 and ui-ops-core-10, which change the same files. About 15 lines go.
- Files: `core/text.rs`, `core/captions.rs`, `core/captions/status.rs`, `core/captions/panels.rs`, `core/file_operations.rs`, `core/file_operations/page.rs`, `core/file_operations/failed.rs`, `core/operations.rs`, `core/drives.rs`, `core/synchronize.rs`, `app/compare.rs`, the four catalogues, `crates/gozler-ui/probe.ps1`

### 466. Three functions list the top-level windows of the window's thread, each with its own unsafe callback

- State: fixed
- Review id: `dup-7`
- Benefit: about 30 lines and two `unsafe` callbacks go.
- Why: `thread_windows` (`win/dark.rs` 1147) and the first half of `shown_windows` (`win/present.rs` 770) are the same code. `modal_dialog_open` (`win/drop_target.rs` 115) tests the same windows in a callback of its own. No reason is written for the copies.
- Fix: move `thread_windows` with its comment to `win/mod.rs`. `shown_windows` becomes `let mut windows = thread_windows();`, then its `cover` and `retain`. `modal_dialog_open` becomes `thread_windows().into_iter().any(|window| window.is_visible() && !window.is_enabled())`. In `win/dark.rs` 1140 and 1209 use `is_class("tooltips_class32")`; `class_name` stays for 642.
- Conditions: the order of the windows stays that of `EnumThreadWindows`, which `shown_windows` hands on. `modal_dialog_open` runs at each move of a drag and then makes one short list; it reads the same flags as before. `any_visible` (`win/work/watchdog.rs` 174) stays: it runs on another thread and must read only plain flags. Independent of ui-controls-win-4, which removes a callback over child windows.
- Files: `win/mod.rs`, `win/present.rs`, `win/dark.rs`, `win/drop_target.rs`

### 467. "This drive is being indexed now" is written out in five places

- State: fixed. The two `match` arms in filters.rs and captions/settings.rs stay.
- Review id: `dup-8`
- Benefit: the type says which phases are a running build, as it says which are complete.
- Why: `Bootstrapping | Rescanning` stands as a test in `core/model.rs` 3628, `core/captions/status.rs` 641, `core/captions/settings.rs` 591, `crates/gozler-cli/src/main.rs` 174 and `crates/gozler-daemon/src/volume_state.rs` 544. All five ask the same question. `VolumePhase::is_complete` (`crates/gozler-core/src/types.rs` 215) says why such a rule belongs to the type.
- Fix: beside `is_complete`: `/// Whether a build of the volume's index runs.` and `pub fn is_indexing(&self) -> bool { matches!(self, VolumePhase::Bootstrapping | VolumePhase::Rescanning) }`. The five places call it, and the function `is_indexing` in `core/model.rs` goes. The `match` arms that give each phase its own text or its next phase stay.
- Conditions: a method changes nothing on the wire. In `volume_state.rs` do it with or after daemon-13, which edits the phase table below it. About 15 lines go.
- Files: `crates/gozler-core/src/types.rs`, `core/model.rs`, `core/captions/status.rs`, `core/captions/settings.rs`, `crates/gozler-cli/src/main.rs`, `crates/gozler-daemon/src/volume_state.rs`

### 468. Multi-Rename's Save has the width of the other dialogs with one box

- State: fixed
- Review id: `dup-10`
- Benefit: the four small dialogs with one box and two buttons look the same.
- Why: New folder, Select files and the command shortcut are 220×58 dialog units (`resources/gozler-ui.rc` 394, 460, 473), and `IDD_SAVE_RENAME` (596) is 200×58 with the same rows. Nothing gives a reason for 200.
- Fix: `IDD_SAVE_RENAME DIALOGEX 0, 0, 220, 58`; the label and the box 206 wide; OK at x 109 and Cancel at x 163.
- Not to do: the check boxes of `IDD_PICK_RANGE` (575-577). Their step of 14 units leaves 4 units between two boxes, about 8 px, which is the owner's distance between related controls (`docs/DESIGN.md` 736, owner decision of 2026-12-22). The step of 12 in Settings and Find leaves about 4 px. So the finding would move the one dialog that keeps the rule away from it.
- Conditions: none.
- Files: `crates/gozler-ui/resources/gozler-ui.rc`

## Tests and documents

### 469. No test limits the calls or the time of Sync and Mirror as the Copy dialog runs them

- State: fixed. Neither test was run, so whether the three new rows meet their limits is not known yet.
- Review id: `ops-rest-9`
- Benefit: a change that adds a call for each file to Sync or Mirror of the Copy dialog fails a test.
- Why: `tests/fake_drives.rs` measures `Tool::AtOnce` and only prints it (499, 508); the checks (515-530) use `gozler`, the flow with the preview. `tests/calls_per_file.rs` 179-194 counts only `Request::Synchronize`. The flow at once has code of its own: the walk notes both listings (`Synchronizing::listings`), and Mirror compares them after the copy (`queue::update`).
- Fix: In `fake_drives.rs`, put the check against robocopy and the check of `case.most` in one closure over a name, the times and the calls, and run it for `gozler` and, when the case synchronizes, for `at_once`. Recorded values fit the limits: 1,273 of 1,400, 7,139 of 8,800, and 2,873 to 2,886 of 2,950 (`docs/BENCHMARKS.md` 703-712). In `calls_per_file.rs`, add three rows, the synchronizations at once, with the limits of the three present ones: `count` takes the work as a closure, and the new rows call `common::synchronize`. Write new extras before the second Mirror.
- Conditions: only the owner raises a limit, so if the first run shows a higher number, the difference is a finding for the owner and not a new limit. One run on GitHub settles the numbers of `calls_per_file.rs`; `fake_drives` needs a run on this PC. Do it together with ops-rest-12.
- Files: tests/fake_drives.rs, tests/calls_per_file.rs

### 470. The drive tests pass without testing anything when `CASE` names no case

- State: fixed
- Review id: `ops-rest-10`
- Benefit: a typing error in `CASE` no longer reads as "ok", and a run of one copy case no longer fills a real drive for the other test.
- Why: `tests/fake_drives.rs` 464-466 filters the cases, and an empty rest leaves `slower` empty. In `tests/real_drives.rs`, `a_synchronization_leaves_the_right_files_on_real_drives` copies the files once for the source and once for each tool before it looks at `CASE` (filter at the loop over `cases`), and times the deletes at the end also when no case of it is wanted.
- Fix: `fake_drives.rs`: collect the wanted cases and `assert!(!wanted.is_empty(), "CASE names no case")`. `real_drives.rs`: move `cases` to the top of that test, filter it there, and when none is left print "CASE names no case of this test" and return before the first drive starts. The other copy test already skips each unwanted title before it touches a drive. A check over the titles of both tests is not needed.
- Conditions: no `CASE`, and several parts with `;`, work as now.
- Files: tests/fake_drives.rs, tests/real_drives.rs

### 471. The test of a paused move can pass after the move has ended

- State: fixed
- Review id: `ops-rest-11`
- Benefit: the test always tests a pause, with less code.
- Why: `a_paused_move_locks_no_file` (`src/tests.rs` 4549-4598) waits for `3.txt` or for the end of the move and then sets the pause. When the move ends first, `locked` counts nothing and every assertion holds.
- Fix: Use `pause_at_first_report` (`src/tests.rs` 3548), which sets the pause from the first progress report, waits until an engine thread waits in the pause, and fails when the move ended without that. `run` is the `copy_with` of the test with the pause that it gets. `parked` counts the locked files with the present 5 second limit, reads whether `source` still holds files, resumes, and returns both. Assert that files were left and that none was locked. The thread scope and the loop on `3.txt` go.
- Conditions: `parked` must resume the pause before it returns, and may not panic, as the helper's comment says.
- Files: src/tests.rs

### 472. Three assertions compare a constant with its own definition

- State: fixed
- Review id: `daemon-17`
- Benefit: the test holds only what can fail.
- Why: in `beat_stall_tolerates_a_full_backoff_sleep` (supervisor.rs 1759-1776) the assertion about `RELEASE_MAX` repeats the sum that defines it (952-954), the one about `SUPERVISOR_JOIN_WAIT` repeats `RELEASE_MAX * 2 + 3.5 s` (961-963), and `MAX_REVIVES > 0` tests a literal.
- Fix: remove the three assertions, the comment above the last one, and "A test pins the coupling." at 960. Keep `RELEASE_WAIT > RELEASE_MAX` with the half of its comment that is about it, and the `BEAT_*` and `BUSY_STALL` assertions.
- Conditions: none.
- Files: crates/gozler-daemon/src/supervisor.rs

### 473. Many tests write the same nine arguments to get a search's answer

- State: fixed
- Review id: `core-query-12`
- Benefit: about 90 lines less, and a new parameter of `find_matches` is added in one place for these tests.
- Why: ten calls of `find_matches` in the tests (query/engine.rs 7691, 7727, 7757, 7793, 7827, 7875, 7947, 8073, 8197 and 8585) differ only in the index, the query, the sort and the limit. The prefix and the scope are empty, there are no sums, and the user sees everything.
- Fix: beside `read_all` (7517), `fn matches_of(index: &VolumeIndex, query: &CompiledQuery, sort: SortSpec, limit: Option<u32>) -> OrderedMatches`, which calls `find_matches` and `.order()`. The proposed fifth parameter for the prefix is left out, because AGENTS.md allows four: the calls with a prefix, a scope or sums (7648, 7912, 7987, 8037, 8110, 8163, 8291 and 8559) keep the full form.
- Conditions: `.order()` can be inside, because every test that changes the index does so after it; `.read_rows(..)` stays in the tests. No assertion changes.
- Files: crates/gozler-core/src/query/engine.rs

### 474. The compaction bench also times the freeing of the whole index

- State: fixed
- Review id: `core-edges-6`
- Benefit: the number that "matters", how long queries wait, stops including work that the service never does there.
- Why: `benches/compact.rs` 158 moves `fresh`, an index of about 200,000 files, into the timed closure and returns only the replaced storage, so `fresh` is dropped inside the timed part. In criterion 0.5.1, `iter_batched` ends its measurement after `outputs.extend(inputs.map(routine))` and drops only the returned values after that.
- Fix: `|(mut fresh, plan)| { let replaced = fresh.apply_compaction(black_box(plan)); (fresh, replaced) }`.
- Conditions: earlier results of this case do not compare with later ones. Do it with core-edges-7.
- Files: `crates/gozler-core/benches/compact.rs`

### 475. No test compares the letters of the Viewer's menus, the compare window, the File operations menus and Multi-Rename's Start!

- State: fixed
- Review id: `ui-texts-3`
- Benefit: a new or translated caption that takes a used letter fails on GitHub, not at the person's keyboard.
- Why: ui-texts-2 shows the gap. `access_keys_are_unique_in_every_menu_and_language` (`src/core/commands.rs`) walks the menu bar and the row, panel and tray menus. `every_dialog_label_has_its_own_access_key` (`src/core/captions.rs` 1502) walks the `keyed` captions and `sets_outside_tables`. `multi_rename.start_button` stands in `plain`, "whose key another place checks", and no place does.
- Fix: in `sets_outside_tables`:
  - in the loop over Hold and End, add a second set without the menu bar: the Hold and End captions, Run first, Edit, Retry, Clear, `file_operations.menu_move_up` and `file_operations.menu_move_down`;
  - one set for the files' menu: `command.show_in_commander`, `command.copy_as_path`, and the page's `replace`, `keep_both`, `retry` and `clear_list`;
  - one set for the compare window's controls (`src/app/compare.rs` 1904 to 1919, without `button.cancel`, which has no letter).
  For the two menus that the core builds, a small helper in the test walks the `MenuNode`s of `viewer_window::menu_bar` and `compare_window::context_menu` and compares the letters of each level. It asks only that no letter comes twice, because the entries of Other code pages have no letter. Move `start_button` to `keyed`; its letter is free in all four languages.
- Conditions: with ui-texts-2 in the same change, or the test fails. The favorites menu numbers its items and needs no check. The tab menu is not in the set.
- Files: `crates/gozler-ui/src/core/captions.rs`, `crates/gozler-ui/src/core/commands.rs`

### 476. `probe.ps1` stops halfway, and many of its checks can never pass

- State: fixed. With answer E: the script is deleted, and the pseudo-language stays.
- Review id: `ui-texts-4`
- Benefit: 3,321 lines less that every change of the window must edit and that prove nothing.
- Why: checked in the script and the code.
  - The `settings` group ends the script at its first check: `Hide-Show-Exit` (1383) asks for the command `ShowWindow`, which fb32b623 removed on 2026-10-26, so `Command-Id` (772) throws.
  - 4240f1f9 removed the function `Set-Hotkey` and left two calls (2976, 3023). The control that it drove is an edit box now, so the calls need `Press-Shortcut` and a window in front.
  - `status.showing` and `status.reading` are not in `en.json` any more, so the checks at 1708, 1984, 2390 and 2431 compare with nothing. The expected menu bar (605 to 657) is that of the first stage. The check at 3138 to 3144 expects a refusal, but since 14c618a1 the shortcut moves.
  - `closing during an export` (2773 to 2779) passes when the export never started, and `$ctrlKResult -ne $false` (3186) passes for "not run".
  - So nobody has had a full pass for two months, while 14c618a1, 49a2698f, da6f1748, 6d971a83 and 4240f1f9 still edited it.
  - `docs/PLANNING.md` 36 names "a probe written as a regression suite" as a mistake, and 526674ad says why: it kept driving windows in front of the owner, and "screenshots judge the design, code review checks the behavior, and an API in doubt runs once". No line of `AGENTS.md`, `docs/DESIGN.md`, `docs/BENCHMARKS.md` or CI asks for a run.
- Fix, if deleted: remove `crates/gozler-ui/probe.ps1`. Correct the comment at the top of `resources/ids.h` ("and probe.ps1") and the comments on `-Release` and `-Pseudo` in `build.ps1` (36, 43 to 44), which name the probe. Keep the pseudo-language and `-Pseudo`, because DESIGN.md ("The pseudo-language") uses them to show clipped texts. The working notes in `docs/research/file-manager/` name the script as history and stay.
- Fix, if repaired: `Command-Id 'ShowSearch'`; `Press-Shortcut` at 2976 and 3023; the menu list of today; the two missing texts; the shortcut that moves; `$existed` as a condition at 2778; "not run" when Ctrl+K was not pressed. Then one full run, which opens many windows in front of the owner. Every point is needed before any result of it can be trusted.
- Conditions: deleting loses no working check of the `settings` group. The groups before it can still run with `-Groups`, and some of their checks work. Git keeps the file.
- Files: `crates/gozler-ui/probe.ps1`, `crates/gozler-ui/resources/ids.h`, `build.ps1`

### 477. The test that finds missing texts skips every key with a digit

- State: fixed
- Review id: `ui-texts-10`
- Benefit: a typing mistake in such a key fails the test, instead of showing `viewer.utf9` in a menu.
- Why: `is_key` in `every_catalogue_key_in_the_code_is_in_english` (`src/core/captions.rs` 1548) allows only `a` to `z` and `_`. Six keys in the code hold a digit: `viewer.utf8`, `utf16_le`, `utf16_be`, and `filter.last_7_days`, `last_30_days`, `last_365_days`.
- Fix: also accept `b.is_ascii_digit()` in `is_key`.
- Conditions: no other literal in `src` of the form `group.name` holds a digit, so nothing matches wrongly today.
- Files: `crates/gozler-ui/src/core/captions.rs`

### 478. A timing test measures nothing, and two labels in the same file are wrong

- State: fixed. The first comment of timing.rs stays: every rank that the file names is in the plan that the comment points to
- Review id: `ui-win-13`
- Benefit: about 20 lines less, and no timing that looks like evidence and is none.
- Why: `timing_taken_check_per_paint` (timing.rs 86) times `!taken.is_empty() && …` with an empty `Taken`, so it times `is_empty`. It copies the expression of `SearchList::takes` (core/search_list.rs 193) and does not call it, so it would not notice if production lost the check. "set_taken over the selection" (169) does the same. `timing_select_all_and_copy` says that Copy sizes its data twice; `ClipboardBlock::new` calls `len` once and then `write_into`. Item 243 of docs/plans/review-fixes.md kept the paint timings because they "call production code"; this one does not.
- Fix: delete the test and the "set_taken over the selection" timing, with the `let taken = Taken::default();` before it. The comment and the label of the copy timing say "size and write". Correct the "Ranks" that the first comment of the file still names, if one no longer exists.
- Conditions: "selection filtering and size, one other taken path" stays, because it runs `Filter::run`. `COLUMNS` goes when nothing else uses it.
- Files: timing.rs

### 479. The heap counter of the memory test is copied into the export example

- State: fixed
- Review id: `dup-9`
- Benefit: about 45 lines and one copy of four `unsafe` methods go.
- Why: `Counting` in `crates/gozler-core/tests/memory.rs` 30-86 and in `crates/gozler-core/examples/deep_export.rs` 34-88 differ only in names, comments, and `>=` against `>` for a size that does not change, which adds 0. Both count the bytes held and their peak for the same reason.
- Fix: move it to `crates/gozler-core/tests/common/counting.rs`, with the names and SAFETY comments of `memory.rs`, `HELD`, `PEAK` and `Counting` as `pub`. The test takes it with `#[path = "common/counting.rs"] mod counting;`, the example with `#[path = "../tests/common/counting.rs"] mod counting;`. Each keeps its own `#[global_allocator]`.
- Conditions: the file must lie in a folder below `tests/`, or Cargo builds it as a test of its own. The memory budgets do not change, and no dependency is added, so the purity check of `ci.yml` holds. `BySize` in gozlerd (`alloc.rs` 68) is another allocator and stays.
- Files: `crates/gozler-core/tests/memory.rs`, `crates/gozler-core/tests/common/counting.rs`, `crates/gozler-core/examples/deep_export.rs`

## Refused

A refusal stays when the items are closed, so that a later review does not propose the same thing again. It holds until the
code that it names changes, or a measurement or a failing case shows that its reason is wrong. Both reviews used some of
the same ids for different findings, so an id counts only within its own review.

### Second review, at commit f5497747

- `ui-docs-app-U1` (A text that grows past 4 MB by a copy or a paste stays editable): true: only `read_text` checks `EDIT_LIMIT`, so Copy to right of a 30 MB difference into a small file leaves an editable 30 MB side. The wait it names, `Arc::make_mut` copying the lines on the window's thread, is the part of GitHub issue #160 that is still open, with a fix (lines that are cheap to clone) that covers this case too. A second check of the size at each copy and paste would add a running count of bytes for a rare case. Issue #160 says "up to 4 MB"; when it is worked on, that bound is not true after a copy.
- `core-edges-2` (item 320, a search that says its folder names are incomplete): item 311 makes every search on such a volume exit 2 and removes the field that this finding wanted to extend, so nothing is left to add.
- `ops-copy-6` (Cancel and Pause of a delete do not stop it within a page of the listing): true, but it is part of ops-copy-5, whose fix has the same first line in the closure of `list`. On its own it costs the person nothing visible: the window shows the delete as ended at the press, and nothing is deleted meanwhile except an entry that turned from a folder into a link since the listing.
- `ops-copy-13` (Whether two drives can differ by one hour is worked out twice): what repeats is one comparison, `source.local_time != target.local_time`. It stands in four places, not two: `facts.rs` 468, `prepare.rs` 1225 and 1327, `sync/windows.rs` 630. Each holds its volumes in another form: a map of volumes that were read, a set of names still to read, one pair. A shared function would be longer than the comparison and would need a form that fits none of them. The meaning has one owner already: `Volume::local_time` and `TargetVolume::hour_apart` are documented once.
- `ops-copy-14` (The error for a time-out has a name in one file and is a bare number in another): `is_unreachable` in `win32.rs` 43-66 is a list of 19 numbers, each with its name in a comment. To name only 121 makes the list less even, and to name all 19 adds 19 constants with one use each. `receive.rs` 37 needs the name because it makes the error, and says why there. `SETTABLE` (`copy/streams.rs` 23) names its attributes in its comment. Nothing behaves differently.
- `ops-copy-U1` (A resumed Windows copy that is refused can be listed with a wrong reason (from "Uncertain")): it needs another program that opens the source without sharing exactly while the copy is paused. The file is listed as failed in either case, stays on the list and can be retried; only the reason could say "not found" instead of "in use". A fix would need to know what `CopyFile2` does with the output of a refused resume, which Microsoft does not document.
- `ops-copy-U2` (A move that merges folders on a NAS renames the entries one by one (from "Uncertain")): it is so by design. `moves.rs` is one thread: each decision depends on the renames before it (`Run::unmoved`, `Run::refused`, the names taken in the target). A folder that does not exist at the destination is one rename whatever it holds, so only folders on both sides pay, with about four calls for each entry, where `robocopy /move` copies every byte. There is no measurement and no named case.
- `ops-queue-6` (A new copy does not wait for a paused copy that was cancelled and still removes its unfinished file): true, but the overlap lasts only while the cancelled copy deletes its unfinished file, some milliseconds, and the person would have to cancel and start a copy of the same files within that time. The longer overlap is accepted by design: an operation that is paused holds up nobody (DESIGN.md, "Operations that use the same files do not overlap"), so a new copy may start beside the same unfinished file during the whole pause. The fix also adds a worse wait: a part that cleans up is `PartState::Settling`, and `Tracked::silent` names a drive only for `PartState::Still`, which a `Settling` part never becomes (`is_watched`). So on a share that hangs, the new copy would wait without an end and without a named drive, against "Nothing blocks". The finding's condition "the wait names the drive" is not so.
- `ops-queue-10` (The way a file ID is written in the saved files stands in two places): what repeats is `format!("{:032x}", id)` and `u128::from_str_radix(&id, 16)`, one line each, in `saved.rs` 165 and 306 and `saved/report.rs` 113 and 126. A type with a conversion, a `restore` and a serde attribute is about 12 lines for 4. The two cannot drift apart unnoticed: the format is saved, so neither may change, and each has its test that reads back what it wrote.
- `ops-queue-11` (No test moves a waiting operation): true, and it is the test of ops-queue-1, whose fix has both cases (Run first with a return, and a plain move). No further test is needed.
- `ops-rest-6` (After a crash in a batch rename, Continue lists entries as "not found" that were renamed, when two folders above them were renamed too): The mechanism is true (`moved_along`, `src/renames/windows.rs` 552-574, tries one renamed folder at a time). It needs a crash inside a batch, which takes milliseconds for each entry, and a batch that renamed an entry, its folder and the folder above that. No file is harmed or in a wrong place; one row of the result is wrong. The proposed fix also breaks a case that works: when the rename of the middle folder `B` failed, the entry is at `A2\B\x2`, which today's code finds and a path that carries `B2` along does not. A right fix finds each folder by its identity, recursively, with a guard against circles. That is more code than the case is worth.
- `core-index-4` (`--status` leaves some of an index's memory out of its figure): true, but small: two queues of at most 256 KB, and a few MB only when a volume leaves out 100,000 folders. The proposed fix counts them under `dir_children`, which makes a component's figure false, while the breakdown exists so that "a memory change be judged against one component" (index/volume.rs 180). A right fix needs a new component and a wire field. `--status` already shows the process's private bytes, which hold all of it.
- `daemon-7` (Requests for the health of a disk that does not answer keep their connections after the client left): true, and DESIGN.md describes it ("The request": "each waiting request still holds its connection"). The only client that asks is the window's Settings page (gozler-ui app/work/settings.rs 457), once for each opening, and the read is shared. It takes a disk that hangs and 64 openings of that page before another client is refused. The fix adds a thread, a stop flag through two callers, a wait in steps and a drop guard for a panic that nothing causes.
- `daemon-9` (When the saved Include settings cannot be read once, the service indexes what the administrator left out): `machine_string` fails only for a value of another type or one above 1 MiB (gozler-winfs/src/registry.rs 19, 110-150); an existing registry value does not fail to read once and then succeed. For such a value the next service start gives the defaults anyway, so the fix would only delay the result. DESIGN.md already gives the defaults for a value that cannot be used, and the service logs why.
- `daemon-11` (The service log grows without a limit): the log on this PC is 672 KB after 35 days of development use, 3,562 slow-request lines and 29 starts included (looked at on 30 December 2026). That is about 7 MB a year. The connection messages are already throttled. A rename at the start adds a second log, a rule and a failure path for that.
- `daemon-15` (Storing folder links is written twice): the loop has five lines at two places (tail.rs 733-737, 824-828), one on an index that is not shared yet and one under the write lock. A function with three parameters and its doc takes back what it saves. The last review dropped the same kind of finding (`app-tools-22`).
- `daemon-18` (No test watches that the wear requests stay few, or that a client's leaving frees a waiting request): the first test is part of the fix of daemon-2; the second belongs to daemon-7, which is dropped.
- `daemon-U1` (A volume reads as live for up to 30 s after its tail panicked): it needs a panic in the tail, and no path to one is known. The table and `launch_revival` correct the phase at the next scan, on purpose and with a test.
- `daemon-U3` (One user can hold all 64 connections): `MAX_CONNECTIONS` limits what the service spends, and a limit for each user would protect other users, of which there are none. It needs a hostile program that runs as the owner.
- `daemon-U4` (`gozlerd uninstall` treats a state it could not read as stopped): it needs `query_status` to fail on a handle just opened with that right, and only the printed line would be wrong; the service is deleted either way.
- `core-query-4` (In a regular expression, `?`, `*` or `+` after `ß` or `æ` applies to half of the letter): true (`folded_pattern`, query/engine.rs 2123, writes `ss` and `ae` without a group), but it needs a quantifier directly after one of the few letters that fold to two, without Match case. The fix must know whether the letter stands inside `[...]`, so it needs a small parser for classes, escapes and nested classes in a function that today copies characters. That costs more than this case gives, and inside a class the text stays wrong anyway.
- `core-query-U1` (Matches found before a walk gives up are thrown away, also when the scan after it runs out of time): settled by the code. The answer is marked partial (`Matches::is_partial`), so nothing false is shown. It needs a scan longer than 10 s after a walk that gave up, and a walk gives up early by design (`SUBTREE_WALK_MAX`, a quarter of the volume). Keeping the records would need a way to not count a match twice in the scan that follows.
- `core-query-U2` (`stem:report` shows no bold part): true, but the fix is not small. `MatchedParts::ranges` gets only the full path, and where the stem ends depends on whether the entry is a folder, because a folder has no extension (`extension(name, is_dir)`). So the kind would have to pass through every caller in the window, for a function that few searches use. The row itself is right.
- `core-edges-4` (The version of a test build can show a time that is one hour wrong): true in the code (`escompat/help.rs` 46 uses `TimeZone::system`), but nobody can meet it. A release build prints no time. A test build runs only on the owner's PC, whose zone, SA Eastern Standard Time, has no daylight saving, and the automatic adjustment is on (`DynamicDaylightTimeDisabled` is 0). The fix would also read the time zone at every start of all three programs.
- `winfs-build-uncertain` (A cancelled update can still leave the search service stopped when the service stops slowly): `Setup.iss` 1170 needs `net stop` to fail while the service is still stopping. The service reports progress every 2 s during a stop (`gozler-daemon/src/service.rs` 43), and only a thread that Windows holds in a drive call makes a stop take long (`supervisor.rs` 940). The person must then also cancel in the seconds in which Setup copies files. The result is a stopped service, which the window offers to start with a button and `gozler` names the command for. The proposed WMI query adds code to an installer path that no test reaches.
- `ui-texts-uncertain` (The widths of the translated texts were not checked): it names no text that clips and no place, so it is a check that was not made and not a finding. The pages measure their captions in the shown language.
- `ui-window-app-4` (Two Gozler windows that save at the same moment can lose each other's settings): the race between the read and the rename in `write_settings` (`app/work/settings.rs` 354-376) exists, but the scenario does not. At sign-out only the first window has something to write: another window saves with `SaveScope::Choices`, and `Model::settings_changes` returns `None` when its choices equal those it saved, which they do, because Settings and the Language menu save at once. What is left is an Apply in one window within the few milliseconds of another window's save, with "Allow only one window at a time" off. Nobody has reported it. A named mutex, its wrapper with `unsafe`, a time limit and the way without the mutex are more code and more to understand than that is worth. ui-model-core-1 adds only a favorites change of the last minute to what another window can write at sign-out, which does not change the judgment.
- `ui-window-app-8` ("Date only" columns can show the day of the old time zone): true in principle: `Dates` keeps the time zone of the moment it was set. The person must use the format Date only, which is not the default, have a column too narrow for the full date, change the time zone while Gozler runs, and look at a file saved near midnight. The date is then one day off until the next change of a setting or of the regional format (`apply_text` sets the zone again), or the next start. The fix makes the timer draw both lists again every minute, for as long as the window is on screen, for everyone who uses Date only.
- `ui-panels-app-6` (Each group of background tasks lists all its tasks three times): the repetition is real, but docs/plans/maintainability.md, stage 2, already covers it and rejects this fix by name: "A trait over them would only hide their types ... so it is not the fix", and "there is no trait over tasks, because there is one implementation". The plan moves the retired inputs, the closing and the clocks to the work owner, which removes `tick`, `take_retired` and `close_delivery` from every group. AGENTS.md puts plans above findings. The proposed trait would be written and then removed. The five `take_*` functions of app/work/panels.rs lose most of their lines in that stage too.
- `ui-panels-app-uncertain` (Unlock on a long selection on two drives asks the service about every open file of the PC): true, but not a defect. `Roots::to_send` (app/work/unlock/find.rs 99) sends the common start of the paths once they are longer than 10,000 units, which docs/DESIGN.md ("A request stays below 64 KiB") describes, and `Uses::add` drops the other files, so the answer is right. It needs a Search selection of about 200 long paths on two drives. A selection in two top-level folders of `C:` already asks about the whole of `C:`, where most open files are, so two drives add little. When the 8 seconds end, the dialog says so. No measurement shows a slow case.
- `ui-dialogs-app-5` (The answer of Use Total Commander points at a control of another page): the mechanism is true, but the person must open another page between the click on the link and the answer. The answer is one index search for `totalcmd*.exe` (`Model::find_total_commander`), which takes milliseconds, and a missing service answers at once. The proposed fix keeps the text for a later visit to the page, which adds a state and a path that nobody will meet.
- `ui-dialogs-app` (Headings after a change of the DPI): the fix of ui-dialogs-app-1 sets the title fonts again for each made page, which is right whatever font the dialog manager gave them.
- `ui-win-17` (A Windows-key shortcut can miss one press after the PC was locked while the key was held): the mechanism is plausible: `SWALLOWED` waits for a release that the hook does not see on the lock screen or at a permission prompt. It needs that screen to appear in the fraction of a second in which the shortcut's key is down, and it costs one key press. The obvious repair, to ask `GetAsyncKeyState` whether the key is really down, is wrong: Microsoft documents that the asynchronous state cannot be read for the key inside a low-level hook, so a held key would look like a new press each time and open the window again and again.
- `ui-layout-core-9` (No test watches the access key of Start!): true, but a duplicate. ui-texts-3 contains the same fix (move `multi_rename.start_button` from `plain` to `keyed`, `src/core/captions.rs:474`). I checked the table: the letter is free in English, Spanish, Dutch and Turkish, and the test accepts an `Ok` item in `keyed`.
- `ui-layout-core-10` (One damaged saved rename empties the whole list): true, but a duplicate of ui-model-core-6, which covers `saved`, `columns` and `favorites` with one function. What that item must take from here: DESIGN.md, "Saved renames", says "a missing or damaged value gives an empty list", and the doc comment of `MultiRenameState` (`src/core/settings.rs:1172-1173`) says the same. Both must then say that only the damaged item is left out.
- `ui-layout-core` (ui-layout-core, uncertain. The count beside a panel's filter can be cut in a very large folder): by the estimate only the Spanish text for a folder of more than 100,000 entries with more than 10,000 matches passes the 150 px, by about 5 px. The status line below shows the same count whole. A measured width would add one more text to `CaptionWidths` and a width that changes with the folder.
- `ui-controls-win` (A submenu leaks when building a menu fails): the code is as described (`src/win/menu.rs`, `append`: the `?` after `submenu.append` and after `InsertMenuItemW`). It needs a menu call to fail, which happens only when the process or the session is out of menu handles. Then a leaked handle is not what the person meets.
- `core-edges-12` (`list_commands` writes the program's name by hand): true, but `list_commands` (`crates/gozler-daemon/src/main.rs` 236) is in gozlerd itself, whose messages write "gozlerd" by hand in about ten places (`access.rs` 59, `main.rs` 56, 167 and 299, `run.rs` 127, `server.rs` 1153, `service.rs` 70, 81 and 296). The constant in one of them gives two forms in one crate and no single owner, and the line gets harder to read. core-edges-12 stays as it is.
- `dup-uncertain. An NVMe drive t` (An NVMe drive that does not say whether it seeks is an SSD to the wear alarm, but "unknown" to a copy): the difference is there: `is_on_ssd` (`crates/gozler-daemon/src/tail.rs` 614) and `Disk::kind` (`core/drives.rs` 148) read the bus NVMe, and `VolumeClass::of_local` (`crates/gozler-fileops/src/volumes.rs` 32) does not. `docs/DESIGN.md` 3401-3407 defines the class exactly as the code has it: "unknown, when Windows does not tell the seek penalty". An unknown drive is not refused or misjudged: a copy finds the best number of files at once by a search. No NVMe drive without an answer is known here, so the change would be a rule for a case that nobody has seen, on the path that chooses how to copy.
- `core-edges-uncertain` (A PC with very many folder links may get no service status): settled. This PC has 744 folder links, and the limit is near 60,000.
- `ops-rest-16`: the same change as `ops-copy-9`.
- `ui-win-5`, item 365 (The icon in About is blurred after About opened on a screen with another scaling): refuted by measurement, twice. `LoadImageW` with `LR_SHARED` gives each size its own icon: on 2026-12-30 the icon of `gozler-ui.exe`, asked at 64, 96, 64, 128, 32 and 96 pixels, had exactly those sizes. The first review measured the same, and its refusal never reached this list. Microsoft's page, which says "regardless of the size requested", does not describe what Windows does.

### First review, at commit 4afdaa7d

- `core-index-2`: the mechanism is true (`Writes::shed`, and a refused `add_bytes`, lose the at-least mark). The fix makes answers worse. Rows with unknown bytes and 0 known bytes score lowest, so they are dropped first once a table is full; the fix then gives nearly every entry of the volume no upper bound, and `written:<1mb` finds nothing there for up to an hour. It needs 4,096 to 65,536 names or folders written in an hour, `--status` already says that counts may be low and by how much, and DESIGN settles the drop order.
- `core-rows-6`: true, but only one bold character. The fix puts a reserved named group into a pattern that goes over the pipe, that `Need` reads and that a person's own regex can collide with. That costs more than it gives.
- `core-rows-11`: the three climbs in paths.rs (193, 402, 717) differ (file-ID check, `missing` set, memo type) and run for each candidate folder of a path search. There is no measurement, and a shared form would need a parameter for each difference.
- `core-engine-9`: a move of about 210 lines for its own sake. It uses the engine's private checks, and core-engine-2 repairs the fault that motivated it.
- `daemon-6`: true, but the later instances can fail only when Windows is out of memory for a pipe; nothing shows that it ever happened. The service manager starts the service again after 5 s, and it indexes again. The proposed retry adds a path in the accept loop that no test reaches, and serving the connected client first can let go of the pipe name that docs/SECURITY.md protects.
- `daemon-9`: true, but cheap. Measured on this PC with 2,555,038 entries: `gozler --status` takes 42 ms and `gozler --version` 22 ms (five runs each), so the whole reply, with the pipe, costs at most about 20 ms every 2 s, on the service's threads. A running count must be right at every insert, delete, attribute and descriptor change, and would drift at the first missed place.
- `ui-documents, `diff::anchor` hash map`: no measurement shows that it takes a large share, and a hot loop needs one before it changes.
- `ui-model, snapshot id of a cancelled answer`: DESIGN.md, "Lifetime" of the result snapshots: gozlerd keeps at most two for each user and drops one that nobody read for 2 minutes.
- `ui-model, lists that kept their rows while the service was gone`: DESIGN.md "Daemon failures" promises a new search for a list that a failure emptied, and `accept_status` does that. A list that kept its rows shows the result of its last search, as a search panel always does, because it has no live refresh. When it needs more rows and the snapshot is gone, `snapshot_gone` searches again.
- `ops-copy-8`: it needs `GetQueuedCompletionStatus` to fail on a live port while reads or writes are pending. The review of winfs found no way to that either. Code against a case that cannot happen is maintenance without a gain.
- `ops-copy-10`: DESIGN.md is right. On a first run the plan for the ring is used only when `plan.from.is_some()` or the run resumes (ops/copy.rs 279-283). Automatic's local plans have `from: None`, so the file goes back to `copy_file`, which removes the leftover part and copies anew.
- `ops-sync-5`: true, and part of ops-queue-8, whose fix includes it.
- `ui-panel-12`: a duplicate. Each test it asks for is named in the fix it belongs to: 1, 13, 3 and 8.
- `cli-proto-10`: true, but nothing behaves wrongly. The one JSON tree page that is sent is empty, so it loses nothing. `#[serde(skip)]` on the variants would turn an encoder that cannot fail (`encode_response_frame`) into one that panics at run time, and the wire form of the empty tree would change for no gain. The tests that pin the unused form go with cli-proto-14.
- `app-tools-22`: the two places share about seven lines. One function with two calls saves nothing net, and `list_columns` must fit its columns at another moment than `show_columns`.
- `app-main-3`: true, but it needs more than 1,000 and not all rows selected, the rename box open on one of them, and a change of the folder in the seconds of typing. The loss is a half-typed name. The change would add a state between the box, the paused selection and the bounded writes, where a mistake harms every rename in a folder that changes. Not worth it.
- `app-main-10`: the test is long, but each part has its own assertion text, and the failing line names the part, as issue #186 shows. The parts run in one real window on purpose: eight tests would open eight windows on the owner's screen, and they would compete for the focus when they run in parallel. `cancel_stale_reveal` is a method of the window, so the four cases need a window too. This moves 430 lines and finds no new failure.
- `app-settings-3`: the failure is told, only later: the box shows when Settings closes. That is window rule 13 at work, because the steps run one at a time and no dialog opens over another. It needs a `ui.json` that cannot be written, or a refused registry write for a Windows key. DESIGN.md calls the first harmless for the session, because the changes apply until Gozler exits. The fix adds a second way to report the same two failures and a race with the closing dialog.

Points that its readers had marked as uncertain:

- **A copy that merges into its own source:** dropped. DESIGN.md promises the rule only for a move, a copy keeps its source files unless one is replaced by a newer one, and robocopy takes the same risk.
- **Mirror into the root of a drive deletes `$RECYCLE.BIN`:** dropped. robocopy /mir takes the same risk, and the comparison shows it.
- **The order of a batch rename with many swaps:** dropped. It takes seconds only from about 50,000 pairs that swap their names, which is no real batch.
- Memory of a hostile results page: dropped. It needs a server that passes the owner check, or `--insecure-no-server-check`.
- `push_gone` without a size check: dropped. No realistic tree reaches it.
- `-sort` without Files and Folders: a missing feature, not a defect. Dropped.
- `SettingsSaved` and `DiskHealth` accept unknown fields: no effect until one of them gains a field. Dropped.
- The setup is checked, closed and then started by its path: dropped. A program that can replace the file runs as the same user and can show its own permission prompt.
- `enumerate_volumes` returns nothing when Windows fails in the middle: no known case, and the next scan lists again. Dropped.
- Kernel buffers without `UnsafeCell`: no code that goes wrong was found. Dropped.
- `IoRing::drop` after a failed wait: no way to cause it was found. Dropped.
- **Paste while the side is read-only:** dropped. The command is off then (`core/compare_window.rs` 335, `editing && changes(side)`).
- **A closed Viewer frees its file list on the window's thread:** dropped. It is one free for each path, by my estimate about 10 ms at 100,000 paths, not measured.
- **A waiting Synchronize shows bytes and a running one none:** dropped. The waiting row shows a number that is known and correct. A running synchronization is measured by its items on purpose (`counts_bytes` in `batch.rs`).
- app-settings, `sign_in_answered`: not a defect. A second registry request starts only from `open_settings`, which returns while the dialog is open, or from a save, which waits for the first one. So `sign_in_is_current` is false only while Gozler ends.
- A shared type for `VolumeReader` and `PlaceReader`: dropped. They differ, and nothing shows a gain.
- `scope::mount_len` ignores only ASCII case: dropped. A folder mount typed in another case (`C:\MÜLL` for `C:\Müll`) goes to the drive that holds it, where the mount is a folder link that the index finds with full case folding, and the link's target, a volume GUID path, names the mounted volume (`folder_links` in daemon/server.rs; its test `links_use_indexed_target_case_and_scopes_enter_primary_folder_mounts`).
- The root entry removed by a corrupt journal record: dropped. No healthy volume writes that record.
- `!child:x` lists a folder that the user may not open: dropped. DESIGN says that `!child:text` is the complement.
- A compare save that is interrupted at sign-out: dropped. `has_changes` is "the history is not empty", and the history loses its entries only when the save has answered (`core/compare_window/session.rs` 605 and 1243). So the sign-out is held while a save runs. If the person forces the sign-out, the original file stays whole, because the save writes a temporary file first.

Parts of fixes that were left out, while the rest of the item was fixed:

- `ui-text-13`, four parts: the About text, because the owner ruled that the slogan stays; `newest_total_commander`, because `find` saves two lines and breaks a test whose rows are not in order; `age_beside`, which names what the inspector asks for; and `all_drives`, two short tests in one `impl`.
- `ui-model-2`, an inline filter after the receipt: DESIGN.md says that a receipt leaves the filter pending, and the test `operation_receipts_leave_folder_filters_dispatchable` pins that.
- `app-work-4`, more lanes for the link arrows: `Lanes::replace` cancels the newest input, which does not fit batches, and `docs/plans/locations-that-do-not-answer.md` owns that delay.
- `ui-documents-3`, ANSI when the whole file is not valid UTF-8: it shows a real UTF-8 file with one damaged byte in wrong letters.

---

# The first review of 2026-12-30: closed

**Status:** all 247 items are fixed. 246 are committed (6c38f561 to 425e36db), and item 117 is in the working tree. Four
independent reviewers then looked for regressions, and what they found is corrected. The CI workflow passed on
2026-12-30: https://github.com/SynoSoftware/gozler/actions/runs/52812783640.

The review of 2026-12-30 read every crate at commit 4afdaa7d. Twenty reviewers read the code, and eight independent
reviewers then tried to refute each finding and its fix. The fixes below are the corrected ones. The review only read: no
build and no test ran for it, so a green build and the tests are the proof of a fix.

`/refactor fix` continues from this file alone. Mark an item as fixed or dropped, with the reason, as soon as that is
known.

Paths: in an item from the window's reviews, a path starts below `crates/gozler-ui/src/`; "core/" and "daemon/" in an
item whose review id starts with `core-` or `daemon-` are `crates/gozler-core/src/` and `crates/gozler-daemon/src/`; "ops/"
and "winfs/" are `crates/gozler-fileops/src/` and `crates/gozler-winfs/src/`; the items with the ids `cli-proto`,
`win-shell` and `winfs` give paths below `crates/`. Review ids in a fix name the item that has that id.

## Decisions for the owner

| | Question | Recommended | Answer |
|---|---|---|---|
| A | May the release build use other people's GitHub actions by tags that they can move? A changed step could put another program into the setup that every window downloads and trusts. | No: name each action in `release.yml` by its full commit, and update it by hand. | Settled: the release build runs no action from another repository, so there is nothing to pin. |

Answer A closed the item with the review id `release-actions`.

## Still uncertain

- Whether a copy mixes old and new bytes when its source changes while the copy is paused. One run settles it: pause a copy
  of 64 MB, change the source with the same size, resume, and compare the bytes.
- Whether Windows refuses the mutex of an elevated window by exactly the code that `app-main-1` handles. One normal start
  beside an elevated window settles it.
- Whether file icons have the right size on a second monitor with another scaling. It needs two such monitors.
- How long the queue's lock is held for two selections of 100,000 files (`Operations::meet`). It needs a measurement.
- Which error a pulled memory card gives during a copy. Pulling one settles it.
- Whether Continue on a hard disk reads more slowly beside small files. It needs a timing on a simulated hard disk.
- Whether a delete of more than 1,000 files on a server leaves some behind. It needs one run on the NAS.

## Open GitHub issues that the code already fixes

Read in the code, not tested: #188, #189, #190, #196, #198, #203, #204, #206 and #214. #191 and #192 are fixed except for the
items `ops-copy-2` and `ops-queue-2`. #197 is fixed except for its point 4. 13 of the 16 boxes of #222 are done.

## Serious

### 1. A change on a drive's root folder can empty its whole index under some Include settings

- State: fixed. as written, with the test a_change_on_the_root_leaves_the_index_whole
- Review id: `core-index-1`
- Why: `VolumeIndex::screen` (core/index/volume/include.rs 124-178) looks up the record's parent. The root is its own parent, so `standing` gives `At(rules.root())`, and `verdict(".", hidden+system)` (core/include.rs 495-528) answers LeftOut when hidden or system entries are excluded, when a pattern matches `.`, or when the drive is unchecked and a folder below it is checked. That last case is DESIGN's own example "To index only `C:\Users\ana`". `leave_out(root)` then removes every entry, and later records find their parent left out. The volume stays `live` and empty. Without rules the same record only sets attributes and the descriptor.
- Fix: at the top of `screen`, return `Screen::Apply` when `self.head_of(rec.frn) == Some(self.root)`. Add one regression test: a security-change record for the root (own parent, name `.`, attributes 0x16) under `exclude_system` leaves every path in the index.
- Conditions: the root's attributes and descriptor are still updated. No work for each entry; one compare for each record, only when rules apply.
- Files: core/index/volume/include.rs (and its tests)

### 2. A search below a folder with links loses matches behind them when a term has `case:`

- State: fixed. as written, with one more test case: a plain path term behind a link beside `case:Report
- Review id: `core-engine-1`
- Why: `CompiledQuery::with_links` (engine.rs 786-822) compiles the scope's `PathStart` with its own case, which gives `Check::Folded` in a case-sensitive scan. Only `Check::Text(Target::Path, ..)` gets the links, so nothing behind a link passes, and rows.rs then sees no reason to warn. A plain path term beside `case:Foo` has the same fault.
- Fix: one helper gives the path matcher of a check and the form it reads (`Text(Path, m)`: the scan's form; `Folded` around `Text(Path, m)`: folded). The early return, the link pass and `CompiledClause::passes` use it. For Folded terms compile with a second `LinkPaths::new(links, false)`. In `passes`, cut the rest behind the link from the stored path first, then fold it with `fold_accents_into` into a scratch buffer.
- Conditions: a query without a Folded term runs no new code. A term with its own `nocase:` then follows links too, so remove DESIGN's sentence that says it does not. Test: scope `C:\proj` with `case:Report` in `a_search_through_links_finds_what_is_below_their_targets` (6898). Do core-engine-3 first, because the rest is folded apart from the path.
- Files: core/query/engine.rs, docs/DESIGN.md

### 3. Save in Compare overwrites changes another program made to the file

- State: fixed. the stamps replace the sizes in `Compared`; a file whose stamp cannot be read for a reason other than "not found" is not overwritten and says Windows' reason; a waiting save takes the new stamp only for the same side, so a file open on both sides still says "changed"
- Review id: `ui-documents-1`
- Why: `save_file` and `replace` (`win/compare.rs` 902-985) check nothing about the file they replace. `Compared`, `Showing` and `SaveFile` (`core/compare_window/session.rs`) keep path, size and content, but no time. The Save paragraph of DESIGN.md does not mention this loss. The new question that the finding proposes is not needed, because the failed-save flow already keeps the person's text.
- Fix: 1. In `compare_files` (`app/work/compare.rs`), read a `Stamp` (length and last-write time) from the opened handle before the bytes are read. Keep one for each side in `Compared` and `Showing`, and swap them in `Showing::swap`.
  2. `SaveFile` gets `expected: Option<Stamp>`: set when a side is saved to its own path, `None` for Save as….
  3. The worker compares `expected` once with the file at the path, before `save_file`. A missing file saves as now. A different stamp gives a new `Unsaved::Changed`, which follows the failed-save flow: the side keeps its changes, and Close and Exit stop.
  4. The message says "{0} changed since Gozler read it, so it wasn't saved." and that Save as with the same name replaces it. Build the command's name from its own string. Windows' own overwrite question then asks.
  5. After a save, read the new stamp by path, return it in `SavedFile`, and store it in `Showing`. Put it also into every waiting save of the same path that has an `expected`; otherwise a second queued save falsely says "changed".
  6. Add the string in four languages, and a sentence to DESIGN.md's Save paragraph.
- Conditions: one check for each saved file, on the worker. Two quick saves in a row both succeed. Save after Swap sides compares the right stamp. Probe: after `ReplaceFileW` the file has the new file's own write time, so the stamp must be read after the replace.
- Files: app/work/compare.rs, app/compare.rs, core/compare_window/session.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 4. A move that merges folders can replace and lose another file that was selected

- State: fixed. A selected entry that has not moved yet is never replaced or merged into; the entry that wanted the place is listed with "already exists".
- Review id: `ops-sync-1`
- Why: true. `Run::merge` (ops/moves.rs 325-355) compares path texts, and only for the folder one level down. When the destination is reached through a junction or a `subst` drive, or the same names meet two levels down, a rename replaces a selected file that has not moved yet. DESIGN.md (3582 and 3674) promises the opposite. The written fix needs a look at the disk for each merged folder. The paths that the operation already holds decide it without one.
- Fix: at the start of `move_by_rename`, take for each source that is not `own_folder` its final path (`selected.identity`) below the final path of the destination (`destination.received.identity`), folded, into a set. A source that is not below the destination adds nothing. In `place_entry`, after `decide`, work out the target's path below the destination the same way. When a `Merge` or a `Write { replace: true }` would meet a path of the set, the entry stays and is listed with `ERROR_ALREADY_EXISTS`. Delete `meets_itself` and `own`. This covers every depth, every spelling, and another selected entry that has not moved yet.
- Conditions: `C:\app\app` moved to `C:\` ends as today: the child stays and is listed. When the set is empty, which is nearly always, nothing is computed for an entry. No file system call is added. A move by rename stays on one volume, so the final paths can be compared.
- Files: ops/moves.rs, ops/tests.rs (ops-sync-9)

### 5. A panel can stop for good when a large, busy folder is opened

- State: fixed. As written; `start` keeps the three lines of a new Go, and `start_read`, which `restart_reading` calls, does the rest.
- Review id: `ui-panel-1`
- Why: confirmed. Four places in `core/panel.rs` drop the listing and set `reread`: the overflow in `submit` (1607-1625), the barrier in `accept_calculated` (1651-1661), the `Listed` barrier in `apply_read`, and `accept_operations` (3352-3364). `on_panel_events` (`app/main_window/panels.rs` 1148-1153) clears the flag and calls `read_again`, which returns `None` while `going_to()` is `Some`. Ctrl+R uses `read_again` too. It is rare: it needs more than 1,000 entries, and 32 batches or an ended operation while the listing is worked out.
  The finding's fix alone causes a regression. `restart_reading` calls `start`, and `start` raises `panel.navigation` for each Go. `entering_is_current` and `navigation_is_current` then turn false, and `cancel_stale_reveal` (`app/main_window.rs` 869) silently cancels entering Commander mode or a Show.
- Fix: 1. In `on_panel_events`, after `take_reread`, call `restart_reading(side)` in place of `read_again(side)`.
  2. Take the three lines of `start` that belong to a new Go (`navigation = generation`, `quick.close`, `set_awaited(None)`) out of the part that `restart_reading` uses for a running reading. A restart continues the same navigation, so it keeps all three.
  3. In `submit`, join a `RowChange::Watch` to a `Watch` that is last in `pending`, while that one holds fewer than `INLINE_ITEMS` changes. The queue stays bounded, as DESIGN.md asks, and a busy folder does not overflow again at each restart.
- Conditions: `read_again` still gives `None` during a Go for its other callers (test `reading_again_waits_for_a_move_to_another_folder`). The restarted Go keeps its route. Changes keep their order. `sort` also uses `restart_reading`; that it no longer ends a running Show is right. The test `an_overflow_keeps_the_end_barrier_and_awaited_acknowledgment_until_a_new_listing` sends `Watch` changes that would now join, so it must fill the queue another way. One new test: a Go with more than 1,000 entries, an ended operation, then the restarted reading lists the new folder and `navigation` is unchanged.
- Files: `core/panel.rs`, `app/main_window/panels.rs`

### 6. Files created or deleted while a large folder opens are shown wrong

- State: fixed
- Review id: `ui-panel-13`
- Why: confirmed. `apply_changes` (3278-3282) drops changes unless the view is `Folder`. After `show_reading` (300 ms) the view is `Reading` until the worker has the rows, and nothing sets `reread`.
  The finding's fix leaves a second hole open. `submit` drops every change while `omitted_end` is `Some`, also when the listing that answers it was already accepted and only waits for the worker. `start` calls `invalidate`, which sets `omitted_end` whenever a calculation, a waiting change or an observation existed. This also happens for `ReadKind::Again`.
- Fix: 1. `apply_changes` also accepts when the running reading has `Reached::Listed`. In that case it leaves `panel.focused` as the listing set it.
  2. In `apply_read`, set `panel.omitted_end = None` when a `Listed` has passed the barrier test. `submit` then queues later changes behind the listing.
- Conditions: changes are still dropped in `Cancelled`, `NotReady` and a search with no such reading. If the listing is thrown away later, `invalidate` sets `omitted_end` again, because a calculation runs then. A kept operation is still released only by a listing that started after its end. One new test: a Go with more than 1,000 entries, `show_reading`, `Listed`, a `Gone` change, then the calculation; the entry must not show.
- Files: `core/panel.rs`

### 7. File Explorer freezes while Gozler still reads an earlier drop

- State: fixed. As written; `finish_drops` gives each answer to a new method `accept_drop`.
- Review id: `app-work-1`
- Why: `calls` (`app/work/drops.rs` 47) is one `Task`, and the next call starts only when it is free. `held` becomes true only from the `Setup` answer (`DropSource::prepared`), and `Drop` waits for it in `run_until`. DESIGN.md 893 accepts the wait for a source that works synchronously. For an asynchronous source, 895 says that `Drop` "returns at once", so this is a defect.
- Fix: in `app::work::drops`, replace `calls` and `pending` with a list of readers. A `Setup` or `Read` takes a free one or adds one, as `paste::Work::read` does. `take` goes over the readers.
  The challenge adds: a list of readers in place of `calls` and `pending`. A `Setup` or `Read` takes a free reader or adds one, as `paste::Work::read` does.
- Conditions: the `Setup` of an operation is answered before its `Read` starts, as `finish_drops` does now. `take` gives one answer, so `finish_drops` must loop until there is none. At exit, every call that runs still finishes on the cleanup worker, and completions run after each one. No call that waits is left to retire, because each has its own reader.
- Files: `app/work/drops.rs`, `app/main_window/drops.rs`

### 8. A service fix always runs Windows' own command prompt as administrator

- State: fixed. as written; the check of the folder is GetSystemDirectoryW, so gozler-ui/Cargo.toml has one more feature of the windows crate
- Review id: `win-shell-1`
- Why: confirmed. `app/work/fixes.rs` 230 passes the bare `"cmd.exe"`, and `execute` in `win/shell.rs` passes no directory. Microsoft's page for `SHELLEXECUTEINFOW` says that the current directory is then assumed, and nothing in the crate sets that directory. The finding's fix leaves one hole: the commands are bare too (`net start gozler`, `sc.exe config …`, `gozler-client/src/lib.rs` 147-153), and cmd looks for a program in its current folder first.
- Fix: 1. One small function in `win/shell.rs` gives the full path of a Windows program: `cmd.exe` and `services.msc` from `GetSystemDirectoryW`, `explorer.exe` from `GetWindowsDirectoryW`. `run_watched`, `Session::explore` (line 362) and `ShellTarget::Services` (`app/work/shell.rs` 37) use it.
  2. `Session::start_as_administrator` passes the system folder as `lpDirectory`. Its other callers (`app/work/elevated.rs` 117, 140, 152) start Gozler by its full path, with a full file path or a key as argument, so the directory does not matter to them.
- Conditions: the commands shown to the person and the text after `/c` stay. `pushd "<folder>"` before `.\gozlerd.exe install` still works. `run_command` keeps the program that the person typed. `start_program_as_administrator` does not change, because its arguments can hold a path that the person typed.
- Files: `gozler-ui/src/win/shell.rs`, `gozler-ui/src/app/work/{fixes,shell}.rs`

### 9. Multi-Rename can give a photo the date taken of another photo

- State: fixed. As written; a sort that is still computed is also cancelled when the read of dates starts, because the read pairs dates and rows by position.
- Review id: `app-tools-1`
- Why: true. `can_rename` (`app/main_window/multi_rename.rs` 348) does not look at `dates`. `batch_ended` (1279) takes the renamed rows off the list while `Dates::Reading` still holds one place for each old row, and `dates_read` (977) then pairs dates and rows by position. No failure is needed: rows that had no change also stay in the list.
- Fix: one transition, which also solves app-tools-7. In `update` (805), when the rule reads no date taken (also for Edit names) and `dates` is `Reading`: cancel `work.dates` and set `Dates::Unread`. Then `Reading` always means that the names are not current, so Start! is off until the dates are there. No list of dates by row is needed.
- Conditions: an invalid mask returns earlier in `update`, so a half-typed mask keeps the read. Undo removes no rows, so it may run. When `[T4]` comes back after an unfinished read, the read starts again; finished dates stay. DESIGN.md says that the list cannot be sorted or edited until every date is read: add "while the mask uses `[T4]`".
- Files: `app/main_window/multi_rename.rs`, `docs/DESIGN.md`

### 10. Starting Gozler normally crashes while a Gozler window runs as administrator

- State: fixed. as written; not verified with an elevated window
- Review id: `app-main-1`
- Why: `app/mod.rs` 136 calls `claim(..).expect(..)` before every other choice. `win/instance.rs` 47 turns each `CreateMutexW` error into `Err`. Microsoft's page for `CreateMutexW` says that the call asks for `MUTEX_ALL_ACCESS` when the named mutex exists, and that its default access list comes from the creator's token. An elevated token's default list normally lets only Administrators and SYSTEM modify the object, and the normal token has Administrators for deny only, so Windows refuses with `ERROR_ACCESS_DENIED`. The last step is general Windows knowledge, not something I observed. DESIGN.md "Running windows" promises that such a start hands over, and `accept_from_lower` exists for it. Not verified on this PC, because it needs an elevated start.
- Fix: in `win::instance::claim`, match the result of `CreateMutexW`: an error whose code is `ERROR_ACCESS_DENIED.to_hresult()` answers `Ok(None)`, as `ERROR_ALREADY_EXISTS` does; other errors stay errors. Say in the doc comment that a process with more rights can hold a mutex that this one may not open. `run` does not change.
- Conditions: the loop in `run` calls `claim` again after the first process ended, and then creates the mutex. `Process::of` or `is_elevated` may be refused for the elevated window; `run` then hands over, which is right. "Allow only one window" off, `--search`, `--open` and a start at sign-in take the same `None` path as today.
- Files: `win/instance.rs`

## Medium

### 11. A hand-made request can pass the limits on terms and regular expressions

- State: fixed. as written; Test::cased strips every level and the outermost case wins
- Review id: `core-rows-1`
- Why: same defect as core-engine-4; this is the one verdict and fix for both. `term_count` (core/query/parse.rs 1499) matches `term.test` itself, `Test::uncased` (441) removes one `Cased` level, and `Check::new` (core/query/engine.rs about 1624) compiles whatever is inside. So `Cased(Regex)` or `Cased(Cased(Regex))` escapes a cap.
- Fix: one owner in parse.rs: `Test::cased(&self, query_case: bool) -> (bool, &Test)`, which removes every `Cased` level, the outermost case winning. `uncased()` uses it. `term_count` matches `term.test.uncased()`. The `match_case` detection of `CompiledQuery::new`, `compile` and `MatchedParts::new` use it, and the `Cased` arm of `Check::new` becomes `let (case, test) = test.cased(match_case); Check::new(test, case)`. Do not refuse nested `Cased` and add no error variant: a variant needs window text in four languages.
- Conditions: no wire change; `typed()` stays. Tests: 9 regexes in two `Cased` levels answer `TooManyRegexes`; one wrapped `Extension` of 257 values answers `TooManyTerms`; `arb_test` also makes `Cased`.
- Files: core/query/parse.rs, core/query/engine.rs

### 12. A search with `case:` and `parent:` fails at a name that starts with a combining accent

- State: fixed. as written, with the proptest a_path_folds_as_its_parts
- Review id: `core-engine-3`
- Why: `push_without_accent` (core/fold.rs 193-201) drops an accent when any base character is in the run, also one of the folder before the `\`. The index folds the name alone and keeps the accent, so the `expect("a full path ends with its name")` in `Check::Parent` panics.
- Fix: count a base character only after the run's last `\`: `run.iter().rev().take_while(|&&r| r != '\\').any(..)`.
- Conditions: `folded_lengths` stays right, because `\` starts a segment. Proptest: folding `a\b` equals folding `a`, `\` and folding `b`. The proptest on folding twice stays.
- Files: core/fold.rs

### 13. Stopping the service can hang without limit when a disk does not answer

- State: fixed. as written; the limit is `server::STOP_WAIT`, 2 s
- Review id: `daemon-1`
- Why: `server::run` (daemon/server.rs 119-137) drops the runtime after `block_on`, which waits for every started blocking task. The wear alarm's disk sample (alarms.rs, `every_step`) and each request are such tasks. `supervisor.shutdown()` and its 20 s limit come only after that (service.rs, engine thread), and `run_service` reports a new checkpoint at each heartbeat, so `net stop` in Setup and the uninstaller keep waiting. A running scan delays the stop too, because `stop.store(true)` in `handle_connection` stands after an `await` where the task is dropped.
- Fix: in `server::run` keep the result of `block_on`, call `rt.shutdown_timeout(..)` with a named limit of about 2 s, and return the result. In `handle_connection`, let a small guard that owns the `Arc<AtomicBool>` set it when dropped; `drop` it where `stop.store` stands now, before `drop(rx)` and `encoder.await`.
- Conditions: the encoder sees the flag before the task waits for it. `supervisor.shutdown()` still runs after the server.
- Files: daemon/server.rs

### 14. A drive that takes more than 30 minutes to index has its reads cancelled and is given up

- State: fixed. as written; the build stamps Busy through `BusyGuard::stamp
- Review id: `daemon-2`
- Why: `busy_scope` (daemon/pulse.rs) stamps once, at the start of the build, and `assess` (supervisor.rs 128-135) compares that with `BUSY_STALL`. So it measures the length of the build, not a lack of progress. A cancelled listing fails a ReFS walk (`walk_folders`), each new tail starts from nothing, and `MAX_REVIVES` ends it. How often a build takes that long is unknown; the consequence is a drive that is never searchable.
- Fix: let the build stamp the pulse as it goes, which is what the tail's own `cancelled` closure already does with `pulse.beat()`. `build_index` already asks `cancelled()` before each folder, each page and each descriptor. Change its parameter `stop: Option<&AtomicBool>` to `cancelled: impl Fn() -> bool`. `rescan` passes a closure that stamps Busy again and reads `stop`; `scan_all` passes `|| false`. `BUSY_STALL` then means "no step finished for this long". Correct its doc comment and `Pulse::Busy`'s.
  The challenge adds: `build_index` takes `cancelled: impl Fn() -> bool` instead of `stop`; `rescan` passes a closure that stamps Busy again and reads `stop`; `scan_all` (through bootstrap.rs 231) passes `|| false`. Pass it on by reference or require `Copy`, because the build hands it to several steps. Use the same closure for the build's `read_folder_links`, which reads the disk once for each link folder. Correct the docs of `BUSY_STALL`, `Pulse::Busy`, `busy_scope` and "The rebuild stamps no pulse" in `rescan`.
- Conditions: one call that hangs is still cancelled after `BUSY_STALL`. The stamp stays `Busy`, not `Beat`, because the steps that only compute ask nothing. The guard still ends with a fresh beat.
- Files: daemon/bootstrap.rs, daemon/tail.rs, daemon/pulse.rs, daemon/supervisor.rs

### 15. After a drive gets another letter, results show the old letter until a restart

- State: fixed. as written, with the test a_volume_with_a_new_drive_letter_is_indexed_again
- Review id: `daemon-3`
- Why: `Fleet::reconcile` (supervisor.rs 463-525) skips a volume whose GUID is indexed and never compares `mounts`, which `VolumeState` sets once. No document or issue makes this intended. The proposed fix has two faults: comparing all mounts rebuilds a large drive twice whenever a program mounts it in a folder for a moment, and counting two empty listings adds state.
- Fix: in the first loop of `reconcile`, `remove` an indexed volume when the listing shows that its printed mount (`mounts.first()`) is gone, or that it has a drive letter that `mounts` lacks. The loop that adds volumes then indexes it again in the same pass, or skips it when no mount is left. To tell "no mount" from "Windows did not answer", make `VolumeInfo::mounts` an `Option<Vec<String>>`, `None` when `GetVolumePathNamesForVolumeNameW` failed, as `filesystem` already is; `None` changes nothing.
- Conditions: a second folder mount that comes or goes costs no rebuild: searches reach it through the folder link on the drive that holds it. Two drives that swap letters are both indexed again. Test: a listing with a new letter gives a new volume with that mount; a `None` keeps the old one.
- Files: crates/gozler-winfs/src/volume.rs, daemon/supervisor.rs, daemon/bootstrap.rs, daemon/disks.rs

### 16. Saving both compared files under one name keeps only the right one

- State: fixed. as written, in `save_as_other` around `save_as
- Review id: `ui-documents-2`
- Why: the loop in `ask` (`app/compare.rs`, about 2654-2680) pushes both `SaveFile`s and never compares their paths. The saves run in turn, and `saved` then forgets the changes of both sides.
- Fix: in that loop, after the second dialog, compare the chosen path with the first one, both folded with `gozler_fileops::names::fold`. When they are equal, show an error box that names the file and asks for another name, and open the second dialog again. Do this before `Answer::Save`. One string in four languages.
- Conditions: Cancel in either dialog still cancels the whole save. A single Save as… is unchanged.
- Files: app/compare.rs, resources/{en,es,nl,tr}.json

### 17. Different ANSI files can show as equal when accents start after 64 KB

- State: fixed. the shared UTF-8 test is `viewer::starts_as_utf8`; `compare::detect_whole` applies it
- Review id: `ui-documents-3`
- Why: `detect_encoding` (`core/viewer.rs` 219) reads only the first 64 KB, and pure ASCII there means UTF-8. `read_text` (`core/compare.rs` 173) then decodes each ANSI accent as U+FFFD, so é and è compare as equal. The finding's fix (ANSI when the whole file is not valid UTF-8) would show a real UTF-8 file with one damaged byte in wrong letters.
- Fix: in `read_text` only, when no encoding is chosen, there is no byte-order mark, UTF-8 was detected, and the first 64 KB hold no complete non-ASCII character: apply the same UTF-8 test to the 64 KB that start at the first non-ASCII byte. Extract that test from `detect_encoding` as one helper, and do not look for a byte-order mark in that window. One sentence in DESIGN.md. One test: 64 KB of ASCII, then é in one file and è in the other, shows a difference.
- Conditions: the Viewer's detection stays, because it opens files of any size at once. A UTF-8 file with one damaged byte still reads as UTF-8. A character that the window's end cuts does not count as invalid.
- Files: core/compare.rs, core/viewer.rs, docs/DESIGN.md

### 18. Multi-Rename gets very slow when many files get the same name

- State: fixed. preview` is now `Source::preview`, because the cancel question would be its fifth parameter; it returns `None` once cancelled.
- Review id: `ui-documents-4`
- Why: `number` (`core/multi_rename.rs` 701) starts at 2 again for each row, so n rows with one name cost about n²/2 tries. Up to `INLINE_ITEMS` (1,000) rows run on the window's thread. `name_rows` (`app/main_window/multi_rename.rs` 483) ignores its cancel token, although DESIGN.md says that a newer change cancels older work.
- Fix: keep a map from the wanted name's key, and whether the row is a folder, to the next number to try. The names in use only grow during the pass, so the result is the same. Pass the cancel token from `name_rows` into the row loops of `preview`. Do this together with ui-documents-8.
- Conditions: the names given are the same as now. The number still goes before the extension for a file and at the end for a folder.
- Files: core/multi_rename.rs, app/main_window/multi_rename.rs

### 19. The Synchronize summary doesn't count the items that couldn't be read

- State: fixed
- Review id: `ui-documents-6`
- Why: `summary` (`core/synchronize.rs` 140) leaves out `SyncAction::Unreadable`, so the person can start without seeing that a part was not compared. The fix can be smaller than the finding's new format string.
- Fix: when the count of `Unreadable` is not zero, append " · {label} {count}" with the existing text `sync.unreadable` ("No access"). One test case with an unreadable entry.
- Conditions: the summary without unreadable entries is unchanged. The count uses `numbers.integer`, as the others do.
- Files: core/synchronize.rs

### 20. After an error message, "Waiting…" can appear for a search that no longer matters

- State: fixed
- Review id: `ui-model-1`
- Why: `show_message` (`core/model.rs` 2261) emits only `Cancel(Selection)`. The search's request stays current in the work owner, so once it is slow, `list_message` covers the message with "Waiting…" and Cancel.
- Fix: `show_message` also emits `Effect::Cancel(Purpose::Results(list))`. Do not cancel `Purpose::Refresh`: it shows nothing, and its late reply is how `keep_made` records the snapshot that gozlerd made.
- Conditions: a cancel with no request running does nothing. Tests that compare the effects of `show_message` get the new effect.
- Files: core/model.rs

### 21. Details of selected results flicker while files are copied or deleted

- State: fixed. as written; the existing receipt test now also pins that a receipt that ends nothing keeps the selection
- Review id: `ui-model-2`
- Why: `accept_operation_ends` (`core/model/following.rs` 256) calls `refilter_selection` for every receipt, twice a second. While entries are taken, the selection becomes `Filtering`, and the status bar and the inspector lose its details until the filter answers. This breaks the "never flashes" ruling.
- Fix: call `refilter_selection(list)` there only when `ended` is `Some`. A change of the taken entries already refilters in `set_taken`. Leave out the finding's second part (an inline filter after the receipt): DESIGN.md says that a receipt leaves the filter pending, and the test `operation_receipts_leave_folder_filters_dispatchable` pins that.
- Conditions: a selection that is already `Filtering` stays pending for `ListPasses`. An ended operation still refilters once.
- Files: core/model/following.rs

### 22. After a cancelled search, Enter opens a file from the previous search

- State: fixed. as written, with the test
- Review id: `ui-model-3`
- Why: `cancel_results` (`core/model.rs` 2343) keeps the old rows and leaves `due` false, so `enter_in_search_box` (1392) answers Enter with the old rows.
- Fix: for `List::Search`, set `search.due = true` when `results.searching()` was true before the cancel. A cancelled read of more rows does not count as searching. One test: type, cancel, and Enter searches again.
- Conditions: cancelling a scroll read does not make Enter search. The old rows stay visible.
- Files: core/model.rs

### 23. After a crash at the wrong moment, the unfinished operations are not offered again

- State: fixed. As written; the existing test of the saved file got the case of the missing file.
- Review id: `ops-queue-1`
- Why: `saved::replace` (ops/saved.rs 812-821) renames `operations.json` to `.bak`, then `.tmp` to `operations.json`. `read` (735-744) returns `Loaded::default()` when the file is missing, and reads `.bak` only when the text is no JSON. So a crash between the two renames, or a second rename that a scanner refuses, hides the saved operations although `.bak` holds them. The group goes from serious to medium: the moment is very short, and no file is lost, only the offer to continue.
- Fix: in `read`, take the newest file that can be read: `std::fs::read(path).ok().and_then(|text| parse(&text)).or_else(before)`. Correct the comments of `read` and `replace`. Extend the test `a_saved_file_without_its_bytes_gives_way_to_the_one_before` (tests.rs, about 3686) with the case that the file is missing.
- Conditions: a first start with neither file still loads nothing. An `operations.json` that can be read always wins over `.bak`.
- Files: ops/saved.rs, ops/tests.rs

### 24. Continue without the drive, then Retry, can keep a damaged file as "newer"

- State: fixed. The rows of every ended Continue get the time in one place, `Shared::end`, and the two places in copy.rs are gone; a row that the rule skipped gets none.
- Review id: `ops-queue-2`
- Why: verified through `resume`, `prepare_after`, `end` and `classify`. Continue with the drive unplugged ends with rows whose `before` is empty, and `end` drops `cut`. The Retry runs as `Run::First`, so `classify` has neither `started` nor `before.unfinished`, and takes the cut file for a newer one of the person. The group goes from serious to medium: it needs a crash, an unplugged drive, Continue, Retry, and a file that was cut before it got its mark (a copy of less than a second). The row does say "newer".
- Fix: in `Shared::end`, for an operation that is no retry and whose rule is `Run::Continue` with a `started`, give each listed row `before.unfinished = (started, rule.ended.unwrap_or(now))` when it has a place at the destination (`to`), has no `unfinished` yet, and is not `Skipped` or `SourceKept`. Then delete the two places in copy.rs that stamp the same fact (`decide_file` 1460-1473 with `File::unfinished`, and `File::failed` 717-726), so that one owner remains. This also covers a full disk and every other refusal at Continue. Test: Continue while the destination is gone, then Retry with it back; the cut file ends equal to its source.
- Conditions: the stamp only makes a file a candidate. `is_cut` still compares the bytes before anything is written over, so a file of the person stays. The rows of a listed folder pass `before` on to the files below it, as today. A retry keeps its own stamps.
- Files: ops/queue.rs, ops/copy.rs, ops/tests.rs

### 25. A copy whose drive goes away for a moment loses its place in the queue

- State: fixed. As written, and `Tracked::order` counts a waiting-for-its-drive operation too, so moving others keeps its relative place.
- Review id: `ops-queue-3`
- Why: `wait_for_location` replaces `Phase::Queued(run)` and drops `run.order`. `enqueue` then takes `operation.place`, which is empty, or a new `next_order`. `finish_comparison` keeps the place on purpose, so losing it here is not intended.
- Fix: in `wait_for_location`, set `operation.place = Some(run.order)` before the phase is replaced.
- Conditions: an operation that the person moves while it waits for its drive keeps the new place.
- Files: ops/queue.rs, ops/tests.rs (one case)

### 26. When a drive goes away during a large copy, the copy of that file starts again from zero

- State: fixed. As written, with one test.
- Review id: `ops-copy-1`
- Why: in `Ring::give_up` (ops/copy/ring.rs), `is_lost` only keeps the row "could not be cleaned up" away. The delete of the partial file still runs, and succeeds when the source is the drive that went away. The next run then finds nothing to continue.
- Fix: keep the file when `closing || (is_lost && !walk.cancelled())`. Add the case "a location went away" to the table of partial files in DESIGN.md.
- Conditions: the file has the mark of an unfinished copy, or the trace that it had before, so the next run knows it. A cancel by the person still deletes it. To a share the next run may go to the Windows engine, which removes the file and copies it anew, as today.
- Files: ops/copy/ring.rs, docs/DESIGN.md, ops/tests.rs (one case)

### 27. Mirror or Sync of a folder that is a link only says "already exists"

- State: fixed. As written; the copy gets the path without the `\\?\` prefix, so its rows read as usual.
- Review id: `ops-sync-2`
- Why: true. `prepare::synchronize` prepares a copy of the root itself (`copy_into`), and `Walk::selected` opens it as a link (`Reparse::Open`). The destination is a folder, so the kinds do not match, and nothing is copied. The other route opens the roots through the link (`Root::open`, `Reparse::Follow`) and does the contents. The destination decides which route runs: a USB drive or a share always takes the first. No file is lost.
- Fix: give the copy the folder that the link leads to. In the thread of `synchronize` that prepares the copy, replace each root that is itself a link (`symlink_metadata(path)`, `file_type().is_symlink()`, which is also true for a junction) by `std::fs::canonicalize(path)`, and keep the path as given when that fails. `copy_into` then gets two plain folders, and nothing else changes.
- Conditions: the request, the saved file and `Roots` keep the paths as given. A link inside the folder is still copied as a link. It costs one open for each root, once for an operation. The copy's listings then do not match the path in `Roots::give`, so Mirror lists such a root again, which is correct and only slower. Rows of failed files show the real path. Test: a synchronization whose source is a junction, with an index that knows neither tree.
- Files: ops/prepare.rs, ops/tests.rs

### 28. Cancel and Pause do nothing while a move lists a very large folder

- State: fixed. A listing that several parts of an operation share still asks only for a cancel, because a pause there could make two parts wait for each other for ever.
- Review id: `ops-sync-3`
- Why: the listing in `merge` (ops/moves.rs 318-323) gets `|| false`. The listings of the destination (ops/moves.rs 281-283, ops/place.rs 207, ops/queue.rs 4557, 4563, 4590) ask only for a cancel, not for a pause. The copy's listing (ops/copy.rs 1184) asks for both.
- Fix: pass a closure that waits for the pause and then asks for the stop, as `copy.rs` 1184 does, to each of them, and return `false` when `self.stopped()` after the listing, before `emptied` is used, so a partial listing never deletes the source folder.
  The challenge adds: a closure that waits for the pause and then asks for the stop, in each of them. In `merge`, return `false` when `self.stopped()` directly after the listing, before `emptied` is used.
- Conditions: a listing that was cut short never leads to a delete of its folder, and a cancel is no failed row.
- Files: ops/moves.rs, ops/place.rs, ops/queue.rs

### 29. A panel stops showing new and deleted files after a burst of changes at opening

- State: fixed
- Review id: `ui-panel-2`
- Why: confirmed. The `Lost` arm (`app/main_window/panels.rs` 1106-1122) calls `read_again`, which gives `None` during a Go, and nothing remembers the loss. The mailbox holds 2 events (`win/folder/mailbox.rs`).
  The finding's fix is wrong here. `restart_reading` throws away a listing that is nearly ready. A folder that loses changes at each reading would then never show.
- Fix: show the listing first, then read again. Give `Read` a field `lost: bool`, false in `start`. Add `Panels::lost(side)`: while a Go runs it sets that field and returns `None`; otherwise it returns `read_again(side)`. The `Lost` arm calls it. In `accept_calculated`, where a listing is published and before `self.read = None`, set `update.read_again` when `self.read` has `lost`. Both ways out already act on it: `ReadChange::Listed { stale }` and `apply_panel_update`.
- Conditions: a loss of an older reading stays ignored through `is_reading`. A restart makes a new `Read`, so the old loss is forgotten, which is right because the watch is new.
- Files: `core/panel.rs`, `app/main_window/panels.rs`

### 30. Copied files stay selected when the folder changed while the dialog was open

- State: fixed
- Review id: `ui-panel-3`
- Why: `accept_calculated` calls `select_shared`, which raises `interaction_revision` (1472), and `invalidate` raises `epoch`. `place_is_current` (3114) then fails in `transfer_paths`, `delete_paths` and Multi-Rename. The next F8 acts on the old selection. Late answers stay safe after the fix: `Selected::accept` tests `Arc::ptr_eq(rows)`, and quick search has its own revision and tests the rows.
- Fix: `CommandPlace` holds `navigation` in place of `epoch`, and an accepted row update does not raise `interaction_revision`. Split `select_shared`: the person's path raises the revision and then calls the common part; `accept_calculated` calls only the common part.
  The challenge adds: `CommandPlace` holds `navigation` in place of `epoch`. A row update uses the common part of `select_shared` without raising the revision.
- Conditions: `set_selected`, `Selected::accept`, `show_awaited` and `clear` still raise it. Another folder, another tab or a selection the person changed still makes the place not current. With more than 1,000 separate selected ranges `set_selected` always counts as a change, so that case stays as it is. One new test: a row update between `command_place` and `place_is_current`.
- Files: `core/panel.rs`

### 31. The size of a large selection flickers in the status line

- State: fixed. As written; the shared function is `Counts::of`.
- Review id: `ui-panel-4`
- Why: `select_shared` sets `Needed`, `counts()` then gives no size, and `show_panel` writes that text before `start_list_passes` counts.
- Fix: `Calculation::run` also computes the `Counts` of the rows and selection it returns, because it already owns both on the worker. `accept_calculated` publishes them as `CountState::Ready`. `Counting` stays for the person's own selection changes.
  The challenge adds: `Calculation::run` and `Counting::run` share one function that counts.
- Conditions: the rule "no sum before the first sizes" stays in `counts()`. The person's own selection changes still use `Counting`.
- Files: `core/panel.rs`, `core/panel/calculation.rs`, `core/panel/counting.rs`

### 32. An open folder is rebuilt every 3 seconds although nothing changed

- State: fixed. As written; `FolderRows::apply_sizes` no longer tests for a failed answer to named entries, because `accept_sizes` drops it first.
- Review id: `ui-panel-5`
- Why: `accept_sizes` (3496-3524) submits `RowChange::Sizes` for each answer, also a failed one. That clones every entry and sorts both name indexes. New rows also end a running selection rule. The time was not measured, so the size of the gain is open; the wasted work is certain.
- Fix: in `accept_sizes`, when `names_asked` was `Some`: publish nothing when the outcome is not rows. Otherwise clone only the asked rows that show (at most 200, through `FolderRows::row_named`), run `give_indexed_sizes` on the clones, and compare `Given::of` before and after. Submit only when one differs. `Given` needs `PartialEq`.
- Conditions: a whole-folder answer (`names` is `None`) still publishes and sets `sized`. A row that shows a value which the answer leaves out counts as changed. When a calculation runs or changes wait, submit as today, because the shown rows are not the newest.
- Files: `core/panel.rs`, `core/panel/rows.rs`

### 33. Dragging over folders flashes "not allowed", and a quick drop is lost

- State: fixed
- Review id: `app-work-2`
- Why: `drag_over` (`app/main_window/drops.rs` 251-266) returns `None` directly after `evaluate`, although a pass of up to 1,000 items has already answered. The cursor stays wrong until the next `DragOver`, and `Drop` then goes to `drag_leave`.
- Fix: in `drag_over`, call `take_effect` directly after `evaluate`, and use the answer when its id matches. The matching code in `finish_drops` (115-123) moves to one method of `DragIn` that both call. `transfer.rs` does the same for its short passes: `weigh` then `decide`, with the comment "The verdict of a short selection is there at once".
  The challenge adds: one method of `DragIn` takes an effect answer whose id matches. `drag_over` calls it directly after `evaluate`, and `finish_drops` calls it for later answers.
- Conditions: more than 1,000 items still answer from the worker. The test `hover_expiry_preserves_newer_intent_and_stops_replay` stays valid.
- Files: `app/main_window/drops.rs`

### 34. A failed export no longer empties the export file from last time

- State: fixed. As written; a query that succeeds gives at least one page, so the writer is created on the first page.
- Review id: `cli-proto-1`
- Why: confirmed. `gozler-cli/src/main.rs` 249-260 runs `File::create` before `connect`. Its comment gives only es behavior as the reason. DESIGN.md and the tests do not ask for it. Medium and not serious: the person asked to replace this file, the exit code says that the export failed, and only the previous export is lost.
- Fix: in `send_search`, before `connect`, open the path with `OpenOptions::new().write(true).create(true).truncate(false)`. Report `Failure::ExportCreate` on an error, and drop the handle. In the `query` callback, when the first page arrives, call `File::create` (an error is again `ExportCreate`) and build the `ResultWriter` there. A successful query always gives at least one page (`gozler-client/src/client.rs` 248-270), so an empty result still writes its header. Replace the comment about es, here and in the test.
- Conditions: `unwritable_export_path_exits_5` (`tests/cli.rs` 57) runs without a service, so a bad path must still exit 5 before the connection. A count with `-export-csv` writes no file. `NUL` must work, so do not use `set_len(0)`. A new path may still be left as an empty file after a failure. A connection lost after the first page still leaves a partial file, with exit 7.
- Files: `gozler-cli/src/main.rs`, `gozler-cli/tests/cli.rs` (comment)

### 35. `gozler` alone no longer says "Indexing" for a drive that failed or is offline

- State: fixed. Index` gained `building`; an index that is not ready and builds nothing reads "Incomplete" with a "Details" row naming `gozler --status`.
- Review id: `cli-proto-2`
- Why: `VolumePhase::is_complete` (`proto/types.rs` 228) is true only for `Live` and `Snapshot`. `main.rs` 168-179 and `overview.rs` 52-64 call every other volume "Indexing … so far". `Failed` and `Offline` do not end by themselves, so the text promises something that does not come.
- Fix: `Index` counts the volumes that build (`Bootstrapping`, `Rescanning`) apart from those that stopped (`Offline`, `Failed`). While one builds, keep "Indexing". When none builds and some stopped, print for example `Incomplete · 2 of 3 volumes ready · N files and folders`, and a line in the style of the existing Fix line that names `gozler --status`.
- Conditions: exit 0 when gozlerd answers; under 25 lines; `docs/WRITING.md`.
- Files: `gozler-cli/src/overview.rs`, `gozler-cli/src/main.rs`

### 36. A cancelled update starts the search service again

- State: fixed. as written; not verified with a cancelled setup
- Review id: `win-shell-2`
- Why: confirmed. `PrepareToInstall` in `installer/Setup.iss` (1112-1138) stops the service, and only `CurStepChanged(ssPostInstall)` starts it. There is no `DeinitializeSetup`. The finding does not say what happens when `PrepareToInstall` runs twice (Back, then Install): the second `net stop` fails, because the service is stopped, and must not clear the memory of the first.
- Fix: a global Boolean, for example `ServiceStopped`. In `PrepareToInstall`, set it to True when `net stop` ran and returned 0, and never set it to False there. In `CurStepChanged`, set it to False just before `Exec` of `gozlerd.exe install`, which starts the service itself and reports its own failure. Add `DeinitializeSetup`: when it is still True, run `{sys}\net.exe start gozler` hidden, wait, and log the code.
- Conditions: a service that was stopped before Setup stays stopped. `net start` works with the old or the new `gozlerd.exe`, because the path is the same. Not verified: one run with Cancel during the copying.
- Files: `installer/Setup.iss`

### 37. "Remove the other copy of Gozler" also removes that copy's window program

- State: fixed. with win-shell-5
- Review id: `win-shell-3`
- Why: confirmed. The release zip holds `gozler.exe`, `gozlerd.exe`, `gozler-ui.exe`, `LICENSE`, `LICENSE-MIT` and `README.md` (`.github/workflows/release.yml` 71-78). `RemoveHandInstall` (`Setup.iss` 824-833) does not delete `gozler-ui.exe` and `LICENSE-MIT`, so the folder also stays.
- Fix: one fix with win-shell-5, written there.
- Conditions: see win-shell-5.
- Files: `installer/Setup.iss`

### 38. Browse and Save as open at once, also when their folder's server does not answer

- State: fixed. other design, much smaller: the two dialog functions look the folder up on a worker and dispatch the window's messages (without input, owner disabled, as the dialog itself does) for at most 300 ms; the four callers and app/work did not change
- Review id: `win-shell-4`
- Why: the four callers run `SHCreateItemFromParsingName` on the window's thread (`win/shell.rs` 514, 552), and that call looks the folder up on its server. The length of the wait is suspected, not measured. The finding's fix is risky: with find data in the bind context, the parse also succeeds for a folder that does not exist. In the Copy dialog the start is a typed path, so a missing folder is common there. What the Windows dialog then does is not documented, and it could show an error or no dialog.
- Fix: look the folder up off the window's thread, and open the dialog with what is known.
  1. A `Task::shell` with `Replacement::Cancel` in `app/work` runs `SHParseDisplayName(start)` and answers the item list, which is plain memory, or `None` when the folder does not exist.
  2. The command opens its dialog when the answer comes. After `core::work::BUSY` (300 ms) without an answer it opens the dialog without a start folder, and a late answer is dropped.
  3. `save_dialog` and `pick_folder` take that item list in place of the text and use `SHCreateItemFromIDList` and `SetFolder`.
- Conditions: a missing folder still opens the dialog at its default place. A second press while the lookup runs opens one dialog. The command does nothing when its window or dialog closed meanwhile. `synchronize.rs` 505 and `main_window.rs` 5425 pass no start folder and open directly. The item list is freed once, also when it is dropped. What the Windows dialog does when a server stops answering after the lookup is outside Gozler.
- Files: `gozler-ui/src/win/shell.rs`, `gozler-ui/src/app/work/` (one new owner), `gozler-ui/src/app/main_window/{filters,transfer,panels}.rs`, `gozler-ui/src/app/compare.rs`

### 39. A write that Windows cut short is reported as a failure, not as a copied file

- State: fixed. As written; it covers ops-copy-3 too.
- Review id: `winfs-1`
- Why: `IoRing::write_sync` (`gozler-winfs/src/ring.rs` 939-965) never reads `written`. The caller (`gozler-fileops/src/copy/ring.rs` 1229) passes the length that it asked for, so the test `bytes < asked` in `Loop::written` (1297-1302) can never fire. `BackupWriter::write` (`ring.rs` 665-684) ignores its count too. The overlapped path and `Entry::write` do check. NTFS and ReFS are not known to cut a write; a drive that a program provides, or a server, can. No short write was observed.
- Fix: `write_sync` returns `Result<usize, WinError>`, as `read_sync` does, and the caller matches `Ok(bytes) => self.written(chunk, bytes)`. `BackupWriter::write` returns `ERROR_WRITE_FAULT` when `written` differs from `bytes.len()`.
- Conditions: no file system call is added. `write_failed` keeps its retry in whole sectors. For an unbuffered write, `written` already compares with the rounded length.
- Files: `gozler-winfs/src/ring.rs`, `gozler-fileops/src/copy/ring.rs`

### 40. In Commander the status bar says a drive "is indexing" when its index failed or it is offline

- State: fixed. As written; `docs/DESIGN.md` names the three texts.
- Review id: `ui-text-1`
- Why: `panel_index_status` (`src/core/captions/status.rs` 837-850) gives `panel.indexing` for `Offline` and `Failed`. `VolumePhase::is_complete` (`gozler-core/src/types.rs` 228) is only Live and Snapshot, so its second condition is the only one that names real work. The indexing entries in the middle group (`indexing_progress`, 715) show only Bootstrapping and Rescanning, so nothing corrects the wrong text. Search (`index_status`, 802), the filter pane and Settings > Index each word the two phases truthfully. The person waits for sizes that do not come. The finding's one text for both phases would be false for an offline drive, so two texts are needed.
- Fix: match on `volume.phase` in `panel_index_status`: `Offline` gives a new `panel.offline`, "{0} is offline. Folder sizes might be missing."; `Failed` gives a new `panel.index_failed`, "{0} couldn't be indexed. Folder sizes might be missing."; Live and Snapshot with `metadata_pending` keep `panel.indexing`; every other case gives `None`. Translate both in the four catalogues with the words that `status.volume_offline` and `status.volume_failed` already use there. In DESIGN.md, "The status bar in Commander mode" (1982), the Right row says "while the volume is not complete": replace it with the three cases.
- Conditions: Bootstrapping and Rescanning show in the middle group only. The new texts need no entry in `status_widest`, because ui-text-8 removes the only list that held `panel.indexing`.
- Files: `src/core/captions/status.rs`, four catalogues, `docs/DESIGN.md`

### 41. After Start! or Edit names, no key works in Multi-Rename until a click

- State: fixed. After a batch the name box also gets the focus when no window of Gozler has it, as today, so a person who comes back from another program finds a working control.
- Review id: `app-tools-2`
- Why: true, and more common than written: Start! with edited names that all succeed leaves both Start! and the name box disabled, so the focus stays on a disabled control.
- Fix: in the last block of `show`, when the focus is on a control of this dialog that is now disabled (or on the edit inside a disabled combo box), move it: to Close while a batch runs, else to the list. In `batch_ended`, focus the name box only when it is enabled and the focus is in this dialog.
- Conditions: a batch that ends before `core::work::SLOW` disables nothing, so it moves no focus. A Viewer or compare window in front keeps the focus, because `SetFocus` would bring the dialog forward.
- Files: `app/main_window/multi_rename.rs`

### 42. After a sort in Multi-Rename, Delete removes other files than the selected ones

- State: fixed. A selection of every row is left as it is; the focus and the Shift anchor move with their row, and the list does not scroll.
- Review id: `app-tools-3`
- Why: true. The list is a virtual list, which keeps its selection by row number, and `sort` (1788) only calls `show_sort` and `set_count`. Delete removes rows from the list, not files from the disk, so it is not serious.
- Fix: before the sort, read the selected and the focused rows as `remove_rows` does; after it, select and focus them at their new places through `order`. After a batch, deselect all.
- Conditions: when all rows are selected, use one select-all and not one message for each row.
- Files: `app/main_window/multi_rename.rs`

### 43. Sorting or finishing a very large Multi-Rename holds the window for a moment

- State: fixed. As written; Edit names, a drag and the read of dates cancel the sort too, because they use the rows by position.
- Review id: `app-tools-4`
- Why: true against window rule 14 (more than 1,000 rows go off the window's thread). The cost is not measured; I estimate 100 to 200 ms at 100,000 rows. The proposed fix moves more than is needed.
- Fix: (a) the sort becomes one more `Task::pass` over the shared rows and outcomes, which returns the `order`; `reorder` of app-tools-11 applies it. At most 1,000 rows run inline. A change of the rows or a batch cancels it. (b) `Session` keeps the `Arc<gozler_fileops::Outcome>` instead of a clone of `renamed`. (c) The lines of Result list are made from that outcome when the button is pressed, with each error text formatted once for each code. (d) The map by path in `batch_ended` is built only when something failed.
- Conditions: the other linear passes allocate nothing and stay. A sort that is cancelled leaves the old order and the old header arrow. ui-documents-4 is the numbering in the core; do not solve it here.
- Files: `app/main_window/multi_rename.rs`, `core/multi_rename.rs`

### 44. Undo in Multi-Rename can reverse another batch than the one it asked about

- State: fixed
- Review id: `app-tools-5`
- Why: true. `undo` (1349) reads `batches.front()`, asks, then calls `pop_front()`. While the question shows, `on_operations` can add a batch that ended. Putting the batch back at the front, as the finding says, would break the newest-first order.
- Fix: keep each batch with its `OperationId`. After the answer, find the batch with that id and remove that one; when it is gone, do nothing.
- Conditions: the order stays newest first. Do it with app-tools-4 (b).
- Files: `app/main_window/multi_rename.rs`

### 45. A cut-off message in the status bar cannot be read whole

- State: fixed. As written; the label's own tooltip, which never showed, is gone.
- Review id: `app-tools-23`
- Why: true. `Label::create_line` (`win/controls.rs` 438) has no `SS_NOTIFY`, so the mouse goes to the bar and a tooltip on the label never shows. DESIGN.md promises it for the main window and for Settings.
- Fix: four more areas in the bar's own `part_tips`, one for each `Work`, placed at its `text_place` with the text of the job, and empty when it hides. Raise `TIP_AREAS`. Cancel keeps its own tooltip.
- Conditions: do not add `SS_NOTIFY`, because `work_click` needs the click on the bar. The Settings dialog's bar needs the areas too.
- Files: `app/status_bar.rs`, `app/status_bar/work.rs`

### 46. While many files are renamed, the status bar says "0 items"

- State: fixed
- Review id: `ui-fileops-core-1`
- Why: true. `transfer_caption` (`core/file_operations.rs` 934) uses `&[]` for every request but Copy and Move. DESIGN.md (Multi-Rename, Start!) promises "Renaming 12 items".
- Fix: use `page::subject(words, request)`, which handles Rename, Synchronize and NewFolder; `words` is already a parameter. `operation_title` (882) and `doing_line` (1567) can use `page::entries`.
- Conditions: Synchronize still shows the name of its destination. One source shows its name.
- Files: `core/file_operations.rs`, `core/file_operations/page.rs`

### 47. A long Shift selection can stop half way, and the list then ignores later clicks

- State: fixed
- Review id: `app-main-2`
- Why: confirmed. `selection.rs` 1277-1311: `write_native_place` takes the update out, and returns at `!current()` with `applying` still true and `update` `None`. `CaptureKey` (`core/selection/capture.rs` 11) holds the list's count, and `Effect::Rows` (`update.rs` 329) changes the count for a chunk reply. `Shift+End` itself asks for the chunk at the end, and that request makes a new result snapshot, so any file created or deleted since the search changes the total. After that `selected_rows` answers `None` and `selection_changed` answers `false` for good. While `applying` is true only the count can change the key: `reset` changes the incarnation, and `selection_changed` never reaches `capture.changed`.
  The finding's fix is weak: treating the new count as `superseded` ends the writes, so the person's `Shift+End` selects only the first part of the rows.
- Fix: in `write_native_place`,
  1. `current` becomes `key.same_list(self.native_key(list)) && self.shutdown.borrow().is_none()`. The writes then go on after a changed count; a new place or a seed still ends them, because both raise the incarnation.
  2. At the end, pass the selection to `capture.known(..)` only when `!update.superseded` and `self.native_key(list) == key`. When the count changed, call `native.capture.invalidate()` instead, so the list is read again. That is needed, because `reset` left the capture as "nothing selected".
- Conditions: a write to a row past a smaller count does nothing in the control. A click between two slices still supersedes the rest. A nested `show_native_place` or `seed_native_selection` still wins. A waiting command (`native.action`) resumes from the same end path. Folder panels and search panels use the same function.
- Files: `app/main_window/selection.rs`

### 48. After Apply in Settings, the keyboard does nothing until a click

- State: fixed
- Review id: `app-settings-1`
- Why: `app/settings.rs` 1744-1748: the focus moves only `if slow`, but Apply is also disabled when nothing differs. `Hwnd::set_enabled` only calls `EnableWindow`. The comment of `focus_off` states the effect, and `update_rebuild` has the right form.
- Fix: in `update_apply`, compute `let enabled = changed && !slow;`, call `focus_off(dialog, apply)` when `!enabled`, then `apply.set_enabled(enabled)`. This is the form of `update_rebuild`.
  The challenge adds: `let enabled = changed && !slow; if !enabled { focus_off(dialog, apply); } apply.set_enabled(enabled);`.
- Conditions: `focus_off` acts only when Apply has the focus.
- Files: `app/settings.rs`

### 49. Index settings saved while the service is stopped look unsaved and are later overwritten

- State: fixed
- Review id: `app-settings-2`
- Why: `Model::service` (`core/model.rs` 710) returns the last status beside a failure. `Purpose::SettingsSaved` (3344) changes nothing in it, and `applied_include` (`app/main_window/settings.rs` 219) fills both sides of the next draft from it. `adopt_include` takes the service's settings only when the draft has none. So the next save writes the old values back.
- Fix: `Model::settings_saved(saved: Option<IndexSettings>)` writes `saved` into the held status's `include`, when there is a status, and then builds the `Fetch` as now. `ElevatedJob::Running` carries `include: Option<IndexSettings>`, which `run_as_administrator` clones from the job's `ServiceChanges`, and `finish_elevated_job` passes it on after a success.
- Conditions: a rebuild and a Visibility-only save pass `None`. A declined or failed job changes nothing. The next status replaces the value.
- Files: `core/model.rs`, `app/main_window/settings.rs`, and `app/include.rs` when `Elevated` needs an accessor

### 50. The Viewer cuts off the end of wrapped Chinese, Japanese and Korean lines

- State: fixed. as written, plus: the caret's row end skips the empty last column, a row scrolled sideways onto a filler shows a blank there, and a U+10FFFD of the file shows as U+FFFD because it is the filler.
- Review id: `win-controls-1`
- Why: confirmed. `cells` (`core/viewer.rs` 290) gives each character one column, `text_room` counts Consolas widths, and `paint_area` lets Windows draw the glyphs at their own width, which is nearly two columns. The Viewer offers these encodings by name. With wrapping off the person can scroll to the text, so nothing is lost for good.
  The finding's fix is incomplete: it changes only `cells`, but `Row::end`, `wrapped`, `characters`, `Row::selected`, `ShownRow` and the arithmetic `row * columns` all take one character of the expanded text as one column. A spacing array for every row would also pull the joined letters of Arabic apart.
- Fix: keep the rule "one character of the expanded text is one column", as the spaces of a tab already do.
  1. `core/viewer.rs`: a private `is_wide(c)`: false at once below U+1100, else a short table of the East Asian Wide and Fullwidth ranges. `cells` takes the wrap width (0 for none). A wide character takes 2 columns, and one that would start in a row's last column starts in the next row.
  2. `expand_tabs` writes a space for that skipped column, and after each wide character one filler, a named constant from the private use area. `wrapped`, `characters`, `Row` and `ShownRow` stay as they are.
  3. `column_of` answers where the character starts (`at`), not the sum of widths, and takes the wrap width, as `index_at_column` and `index_under_column` do. The callers in `core/viewer_window.rs` pass `row_width()`. `found_in_text` passes 0.
  4. `paint_area`: a row without a filler draws as today. A row with one leaves the fillers out of the units and passes `ExtTextOutW` a spacing array: a wide character 2 cells, any other 1, the second unit of a surrogate pair 0. The three calls and `unit(..)` for the selection use the same units.
- Conditions: Hex rows and rows without wide characters draw and wrap exactly as now. A click on either half of a wide character finds that character. Find in a very long wrapped line can start the page a few rows early, because its column does not know the wrap width; the match still shows. A test pins one mixed line: its columns, its wrapped rows and `index_at_column`.
- Files: `core/viewer.rs`, `core/viewer_window.rs`, `win/viewer.rs`

### 51. Save in Compare fails for a file whose path is 260 characters or longer

- State: fixed
- Review id: `win-controls-2`
- Why: `win/compare.rs` 937: `ReplaceFileW` and `MoveFileExW` get the plain path, the manifest has no `longPathAware`, and `std::fs` adds the long form by itself, so the window opens the file and cannot save it. The text stays in the window.
- Fix: in `replace`, `wide` becomes `verbatim_wide(std::path::absolute(path)?)` plus the NUL; an error of `absolute` is a `SaveFailure` with `kept: None`. In `save_file`, the temporary name takes at most the first 100 characters of the file name, so it stays under 255 with its suffix.
- Conditions: the new file stays in the same folder. `SaveFailure::kept` keeps the plain path for the person. The codes that `replace` tests stay the same.
- Files: `win/compare.rs`

## Small

### 52. `?case:` or `?nocase:` directly before a function makes the search fail

- State: fixed. as written; in a chain such as `?case:?nocase:x` the second `?nocase:` now applies to x only, where the chain matched nothing before
- Review id: `core-rows-2`
- Why: `lex`, `is_regex` and `starts_comparison` go through `function_parts` and `modifiers`, which do not know the leading `?`.
- Fix: `modifiers()` skips a leading unquoted `?` only when a modifier name and a colon follow it (`?::case:` too). `with_global_modifiers` calls `modifiers(&word)` directly, sets `global = mods.over(global)`, returns `None` when nothing is left and nothing is quoted, and otherwise keeps the rest with `quote_at` shifted, so no modifier applies twice.
- Conditions: `?at.txt`, `?:x` and the quoted `"?case:x"` stay text. Add `?metric:size:<1mb` and `?nocase:regex:a|b` to `modifiers_change_how_a_term_matches`.
- Files: core/query/parse.rs

### 53. A reversed range such as `size:10mb..1mb` finds nothing and says nothing

- State: fixed
- Review id: `core-rows-3`
- Why: `parse_range` (parse.rs 2828) builds an empty range. A reversed date range is already refused (parse.rs 643).
- Fix: in the `..` branch only, return `None` when `min > max`, so the existing "is not a size" or "is not a count" message appears.
- Conditions: `>` the maximum and `<0` keep their empty range. The client parses, so no wire change.
- Files: core/query/parse.rs

### 54. `nopunc:ab\c` also finds `a\b\c`, because it skips folder separators

- State: fixed. as written; the pattern writes the separator as \x5C, because \\ makes a regular expression test the full path
- Review id: `core-rows-4`
- Why: true: `[^\p{L}\p{N}\s]*` in `modified_text` (parse.rs 1973) matches `\`. The proposed fix regresses: `\\` in the pattern makes `has_escaped_backslash` in `regex_test` true, so every name-only `nopunc:` search becomes a slower full-path search with other results.
- Fix: write the backslash as `\x5C` in both classes: `[^\p{L}\p{N}\x5C]*` and `[^\p{L}\p{N}\s\x5C]*`. Update the literal in the test at parse.rs 3664, add one path case, and assert that `nopunc:a.b` stays a `NameRegex`.
- Conditions: name-only terms stay name regexes.
- Files: core/query/parse.rs

### 55. `nopunc:` and `nows:` ignore the chosen match mode, such as Start of words

- State: fixed. as written, together with core-rows-4
- Review id: `core-rows-5`
- Why: the regex branch of `modified_text` reads only the term's own start and end modifiers.
- Fix: work out the `TermMatch` once, before both branches: the modifiers, else `options.term_match`, or `.beyond_name_terms()` for a path term. WholeWords requires a start and an end, WordStart a start, NameStart `\A`, Anywhere nothing. A default WordStart requires a start only when the first kept character is a letter or digit, as `word_start` in `Check::new` does. Do it together with core-rows-4.
- Conditions: `nows:.dll` still finds `7z.dll` in Start of words. A term's own modifiers still win.
- Files: core/query/parse.rs

### 56. `ancestor:*node_modules` can never match and does not say so

- State: fixed. as written, with the help and DESIGN.md
- Review id: `core-rows-7`
- Why: the `Function::Ancestor` arm of `bare_operand` takes the wildcard as a literal folder path.
- Fix: a `;` item with `*` or `?` becomes `Test::PathWildcard("<pattern>\*")`, resolved as `parent_pattern` (2344) does: as typed when it starts with a wildcard, else from the working directory. Share that step with `parent_pattern`. Update the help line and DESIGN's sentence on `ancestor:`.
- Conditions: items without a wildcard are unchanged.
- Files: core/query/parse.rs, docs/DESIGN.md

### 57. `case:Foo bar` that finds nothing does not get the hint about `|`

- State: fixed
- Review id: `core-rows-8`
- Why: `plain_words` (parse.rs 507) matches the test without removing `Cased`. Only escompat/answer.rs 66 and 132 read it.
- Fix: match on `term.test.uncased()`.
- Conditions: after core-rows-1, so `uncased()` removes every level.
- Files: core/query/parse.rs

### 58. The window shows no bold text for a term with its own `case:` or `nocase:`

- State: fixed
- Review id: `core-engine-2`
- Why: `MatchedParts::new` (2402) compiles every term with the query's case, so `case:Foo` becomes a Folded check, which is dropped, and hits a `debug_assert!` in a debug build. Small, not medium: results are right, and only the bold is missing in the released program.
- Fix: take each term's case with `Test::cased` (core-rows-1), compile the inner test with it, build a `Compared` for each target and case that a term uses, and one `LinkPaths` for each case used. Add `case:Para` to the test at 6487.
- Conditions: a query with one case builds one form, as now.
- Files: core/query/engine.rs

### 59. `!child-size:` lists a folder that the person may not open, as if it were empty

- State: fixed
- Review id: `core-engine-5`
- Why: `any_child` (1973-1999) answers "no child" for a folder whose entries the user may not see.
- Fix: after the folder check return `None` (unknown) when `!index.sees_into(subject.idx, subject.seen_by)`, and drop the test of each child, because a filtered user sees a child exactly when they see into its folder.
- Conditions: a user who sees every file gets the same results.
- Files: core/query/engine.rs

### 60. A junction moved out of a left-out folder leads nowhere until the next rebuild

- State: fixed. as written, with the test a_junction_the_index_missed_has_its_target_read; a listed junction that the Include rules leave out is not read
- Review id: `daemon-4`
- Why: `refresh_folder_links` (daemon/tail.rs 805) reads only records with a reparse change. A folder that `settle_batch` lists because the index missed it brings its junctions in without a target. The same happens to a junction that a ReFS build's walk missed.
- Fix: keep the reads in tail.rs, which also reads the links of a build. `Settled` gets `link_folders: Vec<Frn>`: the folders with a reparse change in the batch, plus those among the missed folders and the listed names that have the reparse attribute. `refresh_folder_links` reads that list instead of filtering the records itself. A new method on `VolumeReads`, as proposed, is not needed.
- Conditions: the reads stay outside the index lock. A batch that misses no folder reads the same as now. Test in settle.rs with the existing fake reads: a missed folder that holds a junction puts the junction in the list.
- Files: core/index/settle.rs, daemon/tail.rs

### 61. The Copy dialog can briefly call a file new although the index left it out

- State: fixed
- Review id: `daemon-5`
- Why: `VolumeState::keeps_everything` (volume_state.rs 344) answers from what the index owes: with new rules and a rebuild asked for, `next` is `Build`, so it reads the new rules while the index follows the old ones. `VolumeIndex::include_rules()` is `None` exactly when the applied rules keep everything (include.rs 73), and tree.rs already asks it.
- Fix: use the same question in `compare.rs`: `held.index.include_rules().is_none()`, read under the hold it already takes. Then delete `keeps_everything` from the trait, from its `Arc` implementation, from `VolumeState` and from `server.rs`. One fact then has one owner, and the answer cannot differ from the index that gave it.
  The challenge adds: in compare.rs (393, 418, 466) use `held.index.include_rules().is_none()` and delete `keeps_everything` from `IndexedVolume`, its `Arc` implementation, `VolumeState` and server.rs.
- Conditions: `VolumeRules::keeps_everything` stays. The test volume in compare.rs applies rules to its index instead of setting a flag.
- Files: core/query/compare.rs, core/query/rows.rs, daemon/volume_state.rs, daemon/server.rs

### 62. The question which programs use a file can wait far longer than its limit

- State: fixed
- Review id: `daemon-7`
- Why: `holders::answer` (daemon/holders.rs 38) waits in `ONE_AT_A_TIME.lock()` without a limit, while the comment on `MOST_TIME` includes that wait.
- Fix: `ONE_AT_A_TIME.try_lock_for(MOST_TIME)`; on `None` answer `Holders` with no files, `protected: 0`, `late: true`.
- Conditions: the window already treats `late` as a partial answer (gozler-ui find.rs 302).
- Files: daemon/holders.rs

### 63. Two saves of the Include settings at the same moment can leave the older one applied

- State: fixed
- Review id: `daemon-8`
- Why: `Include::reload` (daemon/include.rs 95-125) reads the registry before it takes the lock, and requests run at the same time.
- Fix: take `self.rebuild.lock()` at the top of `reload` and hold it over both reads and both stores. Release it before `wake`. The comment on `rebuild` says that it also orders the reloads.
- Conditions: `applied` is not held over a registry read, because each status reply reads it.
- Files: daemon/include.rs

### 64. Uninstall can say that the service stopped while it is still stopping

- State: fixed. as written; uninstall waits up to 27 s and then prints "gozler service removed. It is still stopping."
- Review id: `daemon-10`
- Why: `wait_for_stopped` (daemon/service.rs 266-275) gives up after 10 s without telling its caller, while `SUPERVISOR_JOIN_WAIT` alone allows 20 s. `gozlerd.exe` is then still locked when the uninstaller deletes it.
- Fix: `wait_for_stopped` waits up to the server's limit of daemon-1 plus `SUPERVISOR_JOIN_WAIT` plus a few seconds, built from those constants, and answers whether the service stopped. When it did not, `uninstall` still deletes the record and prints that the service is still stopping.
- Conditions: the wait stays finite, and exit code 0 stays, because Setup waits for the command. Do daemon-1 first, because without it no limit holds.
- Files: daemon/service.rs, daemon/supervisor.rs and daemon/server.rs (constants visible in the crate)

### 65. With RegEx on, Replace with loses "\" and a following U, L, F or n

- State: fixed
- Review id: `ui-documents-5`
- Why: the `\` arm of `tokens` (`core/multi_rename/replace.rs`) takes the sign anywhere, so a folder separator before one of these letters disappears with the letter. It is small, not medium: it needs RegEx and a folder in Replace with, and the preview shows the wrong name before Rename.
- Fix: take `\U`, `\L`, `\F` and `\n` only when `$1` to `$9` or `${` follows directly. Otherwise `\` is a plain character and the letter stays. Say "directly before the group" in DESIGN.md and in the help `regex_text` of the four languages.
- Conditions: `\U$1`, `\L${name}`, `\F$1` and `\n$1` work as now.
- Files: core/multi_rename/replace.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 66. Moving through a long line of repeated words can freeze Compare

- State: fixed. Effort` holds both limits; the constant is `WORD_EFFORT` beside `word_marks
- Review id: `ui-documents-7`
- Why: `word_marks` (`core/compare.rs` 572) runs on the window's thread at each caret move (`show_list`) and at F2 (`go_to_mark`), with the edit budget of a whole file (`EDIT_STEPS`, 2^26, `core/compare/diff.rs` 20). The wait is suspected, not measured, and needs a line near 64 KB with few different words, so it is small. The finding's lower edit budget does not cover `anchor`, which visits up to `MAX_CHAIN` (64) places for each word.
- Fix: give `diff` one effort value that holds both the chain limit and the edit steps. Lines keep 64 and 1<<26. Words use a lower one, such as 16 and 1<<20, as one constant in `word_marks`, so the worker and the window make the same marks. Correct the comment at `WORD_MARKS_LIMIT` and the words "in proportion to its length" in DESIGN.md.
- Conditions: marks in ordinary lines are unchanged. The list row and the panes show the same marks.
- Files: core/compare.rs, core/compare/diff.rs, docs/DESIGN.md

### 67. Multi-Rename counts a file as renamed when it keeps its own name

- State: fixed
- Review id: `ui-documents-8`
- Why: `number` gives `Outcome::New` also when the first free numbered name is the row's own name, which `given_up` lets it take.
- Fix: when the candidate equals `row.name` exactly, the outcome is `NoChange` and its key stays claimed. Change it in the same edit as ui-documents-4.
- Conditions: a name that differs only in case is still a rename. No other row can take the claimed name.
- Files: core/multi_rename.rs

### 68. Changing case treats a new folder and the file name as one title

- State: fixed. As written; a word at the start or the end of each name between two `\` counts as its first or last.
- Review id: `ui-documents-9`
- Why: `cased` (`core/multi_rename.rs` 1027) keeps `letter_seen` and the first and last word for the whole text, also across `\`.
- Fix: inside `cased`, set `letter_seen` back to false at each `\`, before the `Unchanged` branch, and decide the first and the last word for each folder part when the words are collected.
- Conditions: a text without `\` gives the same result as now.
- Files: core/multi_rename.rs

### 69. [X] in Multi-Rename fails for text copied from an Excel cell

- State: fixed
- Review id: `ui-documents-10`
- Why: `clipboard_text` (`core/multi_rename/mask.rs` 323) replaces only `*?:|"<>`. `clipboard::read` (`win/clipboard.rs` 317) stops at the NUL and removes nothing, so the last CR LF makes every name invalid.
- Fix: in `clipboard_text`, remove the line ends at the end and replace every other control character with `_`. Add this to the `[X]` row in DESIGN.md.
- Conditions: `\` still makes a folder. An empty clipboard still gives `Missing::Clipboard`.
- Files: core/multi_rename/mask.rs, docs/DESIGN.md

### 70. Find in the Viewer can jump back to the start of a long wrapped line

- State: fixed. FindIn carries the byte offset of the line and `chars`, the two parts of the TextPoint; core::viewer::bytes_of_chars finds the byte on the reading thread.
- Review id: `ui-documents-11`
- Why: `find_in` starts from `self.top.line`, the start of the line, but DESIGN.md says "from the page's first byte". The finding's fix needs a byte position that the window does not have: its rows know characters only (`TextPoint`).
- Fix: `FindIn` carries the `TextPoint` of the page's first row, or for a backward search of the first row after the page. The reading thread (`find` in `win/viewer/work.rs`) reads that line piece and finds, by binary search, the longest byte prefix that `decode_piece` turns into at most that many characters.
- Conditions: Find next after a match still starts at the match. Hex is unchanged. No reading or decoding on the window's thread.
- Files: core/viewer_window.rs, win/viewer/work.rs

### 71. Find can miss a match in a large Chinese ANSI file

- State: fixed
- Review id: `ui-documents-12`
- Why: in GB2312 text every byte is in the lead-byte range. `character_start` (`core/viewer/find.rs` 285) then finds no safe byte in 256 bytes and falls back to `floor`, which is in the middle of a character half of the time. Paragraphs of more than 128 characters are common.
- Fix: raise the look-back of `character_start` to 4 KB. The reader already takes its base from `pattern.back()`. Give `word_before` its own constant of 256, and correct the comment.
- Conditions: the extra read is 4 KB for each 1 MB piece. UTF-8 and UTF-16 are unchanged.
- Files: core/viewer/find.rs

### 72. Compare doesn't say why a file with mixed line ends can't be edited

- State: fixed. the note also shows while edit mode is off when neither side can be edited, because then edit mode cannot start and its disabled check box would give no reason
- Review id: `ui-documents-13`
- Why: the notes of `status` (`app/compare.rs`, about 1947-1965) explain only the size limit (`Note::EditLarge`). `editable` (`core/compare.rs` 205) is also false for mixed line ends, for text that does not encode back to the same bytes, and for characters that the control cannot hold.
- Fix: a second `Note` for a text side that is not `editable` and is not over `EDIT_LIMIT`, shown while edit mode is on. Its text must be true for all three causes, such as "Edit mode can't keep this file's line ends or characters". Four languages, and DESIGN.md's Edit mode.
- Conditions: the size note stays for large files. No note for a side that is not text.
- Files: app/compare.rs, core/compare_window.rs, resources/{en,es,nl,tr}.json, docs/DESIGN.md

### 73. A mistyped huge number in a rename mask can use up all memory

- State: fixed
- Review id: `ui-documents-14`
- Why: `padded` (`core/multi_rename/mask.rs` 508) pads to any width that the mask gives, for every row.
- Fix: cap the width at `LONGEST_NAME` + 1 in `padded`. The name is then too long, and the row shows the existing error.
- Conditions: widths that can give a valid name are unchanged.
- Files: core/multi_rename/mask.rs

### 74. Cancelling a comparison of large files can take long

- State: fixed
- Review id: `ui-documents-15`
- Why: `core/compare/diff.rs` asks for cancel only at every 1,024th part, and one part can use a large edit budget.
- Fix: ask before each part and remove the `steps` counter. The question is small beside a part's work.
- Conditions: the result of a comparison that is not cancelled is unchanged.
- Files: core/compare/diff.rs

### 75. Title case in Multi-Rename writes "Vs" instead of "vs"

- State: fixed
- Review id: `ui-documents-18`
- Why: `SMALL_WORDS` (`core/multi_rename.rs` 30) has no "vs", and DESIGN.md lists it.
- Fix: add "vs".
- Conditions: the first and the last word still get a capital letter.
- Files: core/multi_rename.rs

### 76. Editing a line in Compare can silently lose rare special characters

- State: fixed
- Review id: `ui-documents-19`
- Why: settled by a probe that wrote each character as `row_rtf` does and read it back with `EM_GETTEXTRANGE`, as `text_of` does. RichEdit turns U+0007 into a tab, and drops U+FFF9 to U+FFFC, U+FFFE and U+FFFF. The other control characters of the finding, U+0085 included, came back unchanged, except those that `breaks_line` already names. `Pane::edited` reads back each changed row whole, so an edit of such a line loses the character, and Save writes the loss. The probe used the RichEdit of .NET, not Gozler's window.
- Fix: in `read_text` (`core/compare.rs`), a text that holds one of these characters is not `editable`. Keep the characters in the lines, so the comparison still sees them, and do not add them to `breaks_line`, which replaces them. One test case. The note of ui-documents-13 tells the person.
- Conditions: files with other control characters stay editable. Comparing is unchanged.
- Files: core/compare.rs

### 77. Compare can't save a file that is opened through a symbolic link

- State: fixed
- Review id: `ui-documents-20`
- Why: settled by a probe. `ReplaceFileW` with the flags of `replace` fails on a symbolic link with error 1464, and changes neither the link nor the real file. So nothing is lost, but Save always fails for such a file.
- Fix: at the start of `save_file` (`win/compare.rs` 902), when `symlink_metadata` says that the path is a symbolic link, use `std::fs::canonicalize` of it. The new file is then made beside the real file and replaces that one.
- Conditions: one or two extra calls for each save, on the worker. The link stays a link. A link whose target is missing reports an error.
- Files: win/compare.rs

### 78. Compare by content does nothing while the selection is still loading

- State: fixed
- Review id: `ui-model-4`
- Why: `reads_selection` (`core/commands.rs` 2064) lacks `Compare`. Its enabled rule needs the selected files, which are unknown while they are read, so `run_command` returns without a word.
- Fix: add `C::Compare` beside View and Edit in `reads_selection`.
- Conditions: Compare in a folder panel is unchanged.
- Files: core/commands.rs

### 79. An update can reset all custom shortcuts when F3 was already in use

- State: fixed
- Review id: `ui-model-5`
- Why: `LATER_DEFAULTS` (`core/shortcuts.rs` 318) lacks View, whose F3 came with 0c253341 (first in v0.6.1). A conflict makes the loader refuse the whole table.
- Fix: add `(CommandId::View, Keystroke::plain(Key::Function(3)))`.
- Conditions: a person without a custom F3 gets View on F3.
- Files: core/shortcuts.rs

### 80. After a search from the command line, Gozler can save a sort nobody chose

- State: fixed
- Review id: `ui-model-6`
- Why: `sort_by` (1433) and `set_filters` (1452) in `core/model.rs` save field by field, so a new direction is saved with the old saved column. DESIGN.md 961-963 keeps temporary choices out of the preferences.
- Fix: save the whole `SortSpec` when the person changes the sort. Save `location` and `only_directly` together when either changes. Correct the expected sort in `automation_search_choices_do_not_leak_into_saved_preferences`, which pins a pair that the person never saw.
- Conditions: an external search alone still saves nothing.
- Files: core/model.rs

### 81. A deleted result can stay highlighted after a Shift+click across it

- State: fixed. as written, with the test; set_selection also had to keep cancelling the older request when the only effect left is a Deselect
- Review id: `ui-model-11`
- Why: settled by reading. `set_selection` calls `filter_selection` (`core/model.rs` 2469), whose list of kept effects leaves out `Deselect`. `selection_changed` (`app/main_window/selection.rs` 594) requests no deselection, and only a Shift run by keys does (1004). Above the inline size the worker's answer goes through `accept_filtered`, which does unhighlight. DESIGN.md 850 says that highlights and commands follow the same selection.
- Fix: `filter_selection` also keeps `Effect::Deselect { rows: Deselect::All | Deselect::Taken, .. }`. It still drops `Deselect::Nothing`, which would redraw the list at every click. One test: a selection with one taken row among others returns `Deselect::Taken`.
- Conditions: a selection without taken rows causes no extra redraw.
- Files: core/model.rs

### 82. The status bar can briefly name the wrong drive as being indexed

- State: fixed
- Review id: `ui-model-12`
- Why: `panel_folder` (`core/model.rs` 1279) returns `None` while the real path behind a folder link is unknown. `indexes` treats that as unknown, but `panel_coverage` (1271) passes it to `Coverage::of`, which then covers every volume, and `panel_index_status` names the first one. It shows only for a moment, and only when that first volume is offline, failed or waits for its metadata.
- Fix: `panel_coverage` returns `None` while `panel_folder` is `None`. `panel_index_status` already shows nothing then.
- Conditions: a folder on a drive that is not indexed still shows "not indexed" once its path is known.
- Files: core/model.rs

### 83. After a lost drive is back, Cancel no longer lists what failed before

- State: fixed. One field `Tracked::earlier`, set in `wait_for_location` instead of `tried`; a cancel after the next run started still loses the earlier rows, as the condition says.
- Review id: `ops-queue-4`
- Why: `tried` drops the outcome of `Phase::Away` as soon as the new preparation succeeds. A cancel before the second run reaches those files lists nothing.
- Fix: one fix with ops-queue-5. Give `Tracked` one field for the outcome of the run before (its listed rows and what it reached). Set it in `tried`, and where a run ends in a comparison. A cancel before the next run's first part starts takes it as the outcome. The start of the first part drops it.
- Conditions: the second run lists again what fails again, so the field must be dropped at its start, or rows appear twice.
- Files: ops/queue.rs, ops/tests.rs

### 84. Cancel at the comparison of a repeated Mirror loses the files that failed

- State: fixed. Same field, set in `finish_comparison`; the rows are listed only on a cancel, because an accepted run lists again what fails again.
- Review id: `ops-queue-5`
- Why: `worker` gives `done.review` to `finish_comparison` and drops `done.outcome`, which holds the copy's failures (`update`, ops/queue.rs, returns both).
- Fix: with ops-queue-4, the same field. The person who accepts the comparison also gets those rows, unless the run that follows lists the same path again.
- Conditions: as ops-queue-4.
- Files: ops/queue.rs, ops/tests.rs

### 85. A synchronization's row changes from entries to bytes while it waits for a drive

- State: fixed. The waiting operation keeps the phase of the run that the drive stopped.
- Review id: `ops-queue-6`
- Why: the arm for `Phase::Away` in `snapshot` always says `RunningPhase::Executing`. The window's `moves_bytes` (gozler-ui/src/core/file_operations.rs 734) shows entries only for `Synchronizing`, so the unit changes for the time of the wait.
- Fix: keep `run.phase` in `Away` when `wait_for_location` makes it, and return it in the snapshot.
- Conditions: a copy, a move and a delete show what they show now.
- Files: ops/queue.rs

### 86. Cancel does not end the check of a continued file when its drive stops answering

- State: fixed. The compare waits 100 ms at a time and looks for a cancel; an empty channel shows when both readers ended, and a cancel then ends their reads with `CancelIoEx` (`Entry::cancel_io`, new in gozler-winfs).
- Review id: `ops-copy-2`
- Why: true. `Ring::kept` waits in `recv()` without a limit, and its two readers wait in `GetOverlappedResult`. `IoThreads::cancel` ends only synchronous calls, so nothing ends these. The written fix cancels once, but a reader can start one more read after that.
- Fix: `kept` waits with `recv_timeout` and asks at each timeout whether the walk stopped. When it did, it drops the senders of the buffers and calls `CancelIoEx` for both files (a small `Entry::cancel_io` in winfs), again at each timeout, until both readers have closed their channels. It then returns `ERROR_REQUEST_ABORTED`.
- Conditions: `io.enter()` stays, because files below 512 KiB are read through synchronous handles. A compare that runs normally does the same calls as today.
- Files: ops/copy/ring.rs, winfs/ring.rs

### 87. A paused file stays half copied, and nothing says so, when Resume cannot read its source

- State: fixed. Cancel and a failed resume delete the output in one place (`Walk::remove_paused`); a failed delete is listed only when something still has the name.
- Review id: `ops-copy-4`
- Why: true. `copy_to` drops the only handle of the paused output before it calls `CopyFile2` again. When that call fails at its source, the partial file stays and no row names it. Its mark lets Retry finish it, so nothing is damaged. The fix must also cover a resumed call that fails in the middle, the finding's own uncertain point.
- Fix: keep the `Entry` of `CopyState::Paused` until the attempt ends, its retries included. It is open for attributes only, so it takes no part in the sharing check of the next open. When the attempt fails after a pause, and the reason is neither Exit nor a location that went away, delete the output through that handle with the code that the cancel branch uses, as one shared helper. An output that is no longer there counts as deleted.
- Conditions: Exit and a lost drive keep the file, for Continue. A file that another program put at the name is never touched, because the delete goes through the handle.
- Files: ops/copy.rs, ops/tests.rs

### 88. One folder without write permission makes all other small files copy slower

- State: fixed
- Review id: `ops-copy-5`
- Why: `short::refused` maps access denied to `Short::Refused`, and `copy_to` (ops/copy.rs, about 2449) then sets `refuses_short` for the whole operation, also when `CopyFile2` is refused as well.
- Fix: keep the refusal in a local flag, and store it in `refuses_short` only in the arm where `CopyFile2` then completes the file. Only then did the server refuse the short way and not the folder.
- Conditions: a server that refuses the short copy costs one try for each worker, as today, and no try for each file.
- Files: ops/copy.rs

### 89. After Cancel, a file whose old version is already gone is not always listed

- State: fixed
- Review id: `ops-copy-6`
- Why: `give_up` calls `list_lost` only for `write == Write::Replace`. A file that appeared after the listing is replaced through another path, and `made.replaced` alone knows it.
- Fix: list it when `made.replaced && write != Write::Resume && beside().is_none()`.
- Conditions: a resumed file and one that has its old version beside it are not listed.
- Files: ops/copy/ring.rs

### 90. A small file that failed can leave a part of itself without a word

- State: fixed. Short::Partial` carries both errors: the file is listed with the copy's error, and its cleanup with the delete's.
- Review id: `ops-copy-7`
- Why: when the delete of the partial file fails too (`delete_classic().is_err()` in ops/copy/short.rs), the caller gets only the copy's error, so no row says that the part is there.
- Fix: give `Short` a variant for "failed, and its partial file stayed" that carries the error. The caller adds a row `CleanupFailed` with `walk.add`, unless `reach.loses(error)`, and returns the error.
- Conditions: no call more for a file that succeeds.
- Files: ops/copy/short.rs, ops/copy.rs

### 91. A folder briefly shows sizes that belong to the folder just left

- State: fixed
- Review id: `ui-panel-6`
- Why: true, for the time that a folder with more than 1,000 entries is worked out. The finding's fix makes a flash: `counts()` (1458) hides unknown sizes only while `sizes_asked` is `Some`, so the old folder's line would show "unknown" while it waits.
- Fix: in the first test of `accept_sizes`, also refuse the answer when the running reading has `Reached::Listed`, and leave `sizes_asked` as it is. Publishing the listing asks for the new sizes and replaces it.
- Conditions: `Reached::Listed` is set only for a Go, so a folder read again still takes its sizes. After a cancelled Go the kept folder is read again and asks again.
- Files: `core/panel.rs`

### 92. Closing or opening a tab while a folder loads can end on the wrong tab

- State: fixed. As written; `core/panel/tabs.rs` needed no change.
- Review id: `ui-panel-7`
- Why: all three cases follow from `arrive` (1290), `new_tab` (2384), `close_tab` (2424) and `Trail::go`/`settle`.
- Fix: `Route::Close` carries the id of the closed tab beside the next one. `close_tab` goes to the tab that is being read when there is one, and to `neighbour()` otherwise. `new_tab(None)` turns a running `Route::Stop` into `Route::On`.
- Conditions: the other users of `Route::Close` must take the new field: `tabs()`, `shown_tab()`, the sort in `start`, `arrive`, `close_others`. The test `a_tab_keeps_its_folder_and_sort_and_stays_hidden_when_refused` stays valid.
- Files: `core/panel.rs`, `core/panel/tabs.rs`

### 93. Opening Custom size and pressing OK can change the size you typed before

- State: fixed
- Review id: `ui-panel-8`
- Why: `SizeRange::fields` (`core/query.rs` 585-594) writes `{:.2}`, so 1.234 GB comes back as 1.23 and 0.004 GB as 0.
- Fix: try 0, 1, 2 and more decimals, up to 17, and take the first text that `bytes()` reads back as the same count.
- Conditions: "1.5" stays "1.5". One new test: `fields` read back through `parse` gives the same range for 1.234 GB and 0.004 GB.
- Files: `core/query.rs`

### 94. Select same name on .gitignore also selects .env and similar files

- State: fixed
- Review id: `ui-panel-9`
- Why: `stem_of` (`core/panel/selecting.rs` 319-324) gives an empty stem for each such name. `panel::stem` and `extension_dot` treat a leading dot as no extension.
- Fix: `stem_of` returns the whole name when the stem would be empty.
- Conditions: `stem:` in `gozler-core` keeps its rule.
- Files: `core/panel/selecting.rs`

### 95. New folder accepts names such as COM¹ that Windows reserves

- State: fixed
- Review id: `ui-panel-14`
- Why: settles the first uncertain point. Microsoft's "Naming Files, Paths, and Namespaces" lists COM¹, COM², COM³, LPT¹, LPT² and LPT³ as reserved, and says that `echo test > COM¹` fails. `refuse_reserved` (`core/typed.rs` 133) lists only 1 to 9, and the engine opens `\\?\` paths, which skip Windows' own check. A person almost never meets it.
- Fix: in `refuse_reserved`, also match `COM` or `LPT` followed by one of `¹`, `²`, `³`. In UTF-8 these are two bytes each, so compare text and not single bytes. Add them to the list in DESIGN.md, "Names the person types". No new test.
- Conditions: `COM10` stays allowed. New folder, Rename, Copy and Move, and Multi-Rename all use this one function.
- Files: `core/typed.rs`, `docs/DESIGN.md`

Uncertain, still open: how long ui-panel-5 takes in a very large folder. Only a measurement settles it, and the fix does not depend on it.

### 96. A gozlerd.exe that hangs is started again and again

- State: fixed
- Review id: `app-work-3`
- Why: confirmed. The check expires after 10 s (`.background()`), one program alone may use 10 s (`PRINT_LIMIT`), and `abandon` then clears the cache. Lowered from medium: `--version` normally answers at once, so it needs a program that hangs.
- Fix: `checking` must not be limited by a clock shorter than its own steps. Make it `.held()`: each program is already bounded by `PRINT_LIMIT`. Then `abandon` and its call in `tick` have no caller and go away with their branch.
  The challenge adds: `.held()`, and remove `Cache::abandon`, its call in `tick` and its part of the test.
- Conditions: a check of older files still ends when a newer one replaces it, because `printed` looks at the cancel token.
- Files: `app/work/programs.rs`, `core/programs.rs`

### 97. Link arrows can stay missing after a drive did not answer

- State: fixed. As written; the forget method also empties the list of paths not yet asked, as the icons' does.
- Review id: `app-work-4`
- Why: confirmed. `Icons::is_link` stores `None` and never asks again, and the expiry of `links` is not reported. Lowered from medium: only the small arrow is missing, and only after a drive hung for 10 s.
- Fix: the expiry only. `links::Work::tick` returns its `Waiting`, as `icons` does. `Poll` gets `expired_links`, and `poll_work` calls a new method of `Icons` that removes the `None` entries. In `on_wake` (3310), redraw only when an answer says that a row is a link. Leave out the lanes: `Lanes::replace` cancels the newest input, which does not fit batches, and `docs/plans/locations-that-do-not-answer.md` already owns that delay.
- Conditions: after an expiry do not redraw, so a dead drive is asked again only when its rows are next drawn.
- Files: `app/work/links.rs`, `app/work.rs`, `app/icons.rs`, `app/main_window.rs`

### 98. A settings file that is briefly locked can be overwritten whole

- State: fixed. As written; DESIGN.md and a comment in app/mod.rs say it too.
- Review id: `app-work-5`
- Why: confirmed. `write_settings` (`app/work/settings.rs` 352) turns each read error into "no file", and `Changes::apply(None)` then writes this window's full state.
- Fix: in `write_settings`, treat only `NotFound` and `InvalidData` (not UTF-8) as "no usable file", and return each other error. The caller already logs and reports it. `load_settings` needs no change: the setup's run (`app/mod.rs` 326-340) writes through the same function, so it then fails or writes only the keys it changed.
- Conditions: a damaged file is still replaced. As with each failed save today, the change is not tried again until the next change (DESIGN.md, "Where settings are saved").
- Files: `app/work/settings.rs`

### 99. Saving a second selection list can cut the first file short

- State: fixed. As written; main_window.rs needed no change, because its loop already reports each result. A save that Cancel ended gives no result, also when a later save takes the answer.
- Review id: `app-work-6`
- Why: confirmed. `saving` is `Replacement::Cancel` (`app/work/panels.rs` 127), `save` writes with `std::fs::write`, and the answer of the replaced save is dropped, so no message shows.
- Fix: `Replacement::Finish` with a list of saves as the input, joined as `app/work/compare.rs` `save` does (281-286). `Saved` holds one result for each file, and `on_wake` reports each failure.
- Conditions: Cancel in the status bar still ends a slow save. Leave Exit as it is: it cancels here, as it does for Export, so a share that does not answer cannot keep the ended process alive.
- Files: `app/work/panels.rs`, `app/main_window.rs`

### 100. After Exit, Gozler can stay in memory for up to 30 seconds after a repair

- State: fixed. As written; the wait looks at both tokens through one function that it gets in place of `stop`, so no function gets another parameter.
- Review id: `app-work-7`
- Why: confirmed. `close` (`app/work/fixes.rs` 143) finishes a commands fix without a cancel. After `Succeeded`, `run_watched` (256-266) waits up to 30 s and looks only at `stop`. DESIGN.md 998: a second start waits 10 s for the mutex and then opens another window. It needs Exit in the short time before the service answers, or a service that does not answer.
- Fix: the wait after `Succeeded` serves only the window, so it ends when nobody listens. In `close`, tell the run so: a second token for that wait in `Run`, cancelled by `close`, beside `stop`.
  The challenge adds: a second token in `Run`, kept by `Fixes` and cancelled by `close`. Only the wait after `Succeeded` looks at it.
- Conditions: commands that were allowed still run to their end before their output file is deleted. A commands fix that waits behind a cancelled download still runs.
- Files: `app/work/fixes.rs`

### 101. After Cancel, Retry can do nothing until a dead server answers

- State: fixed
- Review id: `app-work-8`
- Why: `searches_for_retry` (`app/work/unlock.rs` 118) is `is_running()`, which stays true for a cancelled call. `Task` clears its waiting time on Cancel and when the last answer is taken.
- Fix: ask `self.searches[..].waiting(now).is_some()`. `Task` clears `since` on Cancel and when the last answer is taken, so that is true only while a wanted search runs. `current()` does not fit, because it stays set after an answer. The task already keeps one pending input, so the new search starts when the old call returns, and the status bar shows its wait.
  The challenge adds: `waiting(Instant::now()).is_some()`.
- Conditions: a double-click still asks once.
- Files: `app/work/unlock.rs`

### 102. Synchronize folders creates a wrong empty folder for a name that ends in a dot

- State: fixed. As the verdict says; DESIGN.md says it too.
- Review id: `app-work-9`
- Why: confirmed. `compare` (`app/main_window/synchronize.rs` 240) only trims spaces. The engine creates `D:\Backup` with `create_dir_all`, then opens `\\?\D:\Backup.` and refuses.
  The finding's fix needs one guard. `typed::destination` trims each name, also in the known folder `other`. A panel can show a real folder whose name ends in a dot, so using it on every text would point Mirror at a different folder.
- Fix: in `compare`, use a text exactly as it is while it equals what the dialog opened with or what Browse gave. Otherwise call `typed::destination(text, folder, "", None, var)`, with the active panel's folder and the `std::env::var` closure of `transfer.rs` 328, and take the path of its `Destination::Folder`. Show a `Refusal` in `SyncHint` through `dialogs::refusal_text` (`app/dialogs.rs` 534), as the other dialogs do, and start no comparison. Give Browse the typed text as its start folder, as `transfer.rs` 617 does.
- Conditions: the boxes keep the text that the person typed, because the commit compares it (`roots`). A relative path now works, as in the Copy box. Mirror still deletes only after the person saw the comparison.
- Files: `app/main_window/synchronize.rs`

### 103. In Commander mode a hanging Copy shows nothing and cannot be cancelled

- State: fixed. As written; Copy path on the File operations page also gets the list of the mode that shows.
- Review id: `app-work-10`
- Why: `slow` (`app/work.rs` 266) gives `Awaited::Clipboard` only for `List::Search`, and `MainWindow::copy` starts the same task for a panel.
- Fix: `clipboard::Work` keeps the `Option<List>` that its last copy came from, and `slow` compares it with `list`. `copy` gets the list. `copy_text` gets the list of the mode that shows, and the compare window passes `None`.
- Conditions: only the panel that started the copy shows the wait. `cancel_list_work` already stops the retry timer for either list.
- Files: `app/work/clipboard.rs`, `app/work.rs`, `app/main_window.rs`, `app/compare.rs`

### 104. Cancel of an Unlock search also cancels a Retry that runs beside it

- State: fixed. As written; cancel_command is now cancel_shown.
- Review id: `app-work-16`
- Why: settles the second uncertain point. `press_retry` does not look at the Unlock command's search, and each has its own slot, so both can run. `waiting` (`app/work/unlock.rs` 103) reports the first one, and `cancel_command` (110) cancels both, although its comment says "Cancels what `waiting` is about". The Retry then ends without a word. It is rare.
- Fix: `cancel_command` cancels only the first of the two searches for which `waiting(Instant::now())` is `Some`. The status bar then shows the other one with its own Cancel.
- Conditions: with one search the behavior stays the same.
- Files: `app/work/unlock.rs`

Uncertain, dropped: a compare save that is interrupted at sign-out. `has_changes` is "the history is not empty", and the history loses its entries only when the save has answered (`core/compare_window/session.rs` 605 and 1243). So the sign-out is held while a save runs. If the person forces the sign-out, the original file stays whole, because the save writes a temporary file first.

### 105. A search whose reader closed early ends with its own exit code, not with 1

- State: fixed. As written (`failure::to_stderr`).
- Review id: `cli-proto-3`
- Why: `eprintln!` at `main.rs` 227, 336, 419 and `eprint!` at `failure.rs` 82 panic when stderr is a closed pipe, and the panic hook exits 1.
- Fix: one function in `failure.rs` that writes with `writeln!(io::stderr(), …)` and ignores the error. All four places use it.
- Conditions: texts and exit codes stay.
- Files: `gozler-cli/src/failure.rs`, `gozler-cli/src/main.rs`

### 106. `gozler --diff` prints two reasons without a line break in the middle

- State: fixed
- Review id: `cli-proto-4`
- Why: in `escompat/help.rs`, `DEPARTURES`, the entries `folder:!docs` and `dm:lastweek` hold `\n` and 14 spaces inside the string.
- Fix: write each as one sentence, continued with `\` at the end of the source line, as the entries around them. Do it with cli-proto-12.
- Conditions: no other text changes.
- Files: `gozler-core/src/escompat/help.rs`

### 107. A cut list sorted by unknown sizes or dates says that it may be the wrong rows

- State: fixed. As written; the warning ends "and a cut list sorted by size or date may miss them".
- Review id: `cli-proto-5`
- Why: `escompat/answer.rs` 58-62 and 113-131. An unknown size or date sorts last, so the largest file can be missing from a cut list. DESIGN.md gives exit 0 "because every row is there" and says that exit 10 promises correct rows. A cut list keeps neither promise.
- Fix: `Answer` keeps whether the sort key is `Size` or `DateModified`. The condition for `Warning::SizesOrDatesUnknown` (exit 2) becomes: the query tests a size or date, or it sorts by one and `shown < total`. Extend the warning's text, which now names only tests and totals, to name the sort. Add the cause to "Exit codes" and "Sizes and dates" in DESIGN.md and to `docs/JSON.md`.
- Conditions: an uncut list stays exit 0, as the corpus pins. `-sort writes` and `-sort written` never warn (`a_write_test_in_the_first_hour_exits_2`).
- Files: `gozler-core/src/escompat/answer.rs`, its corpus, `docs/DESIGN.md`, `docs/JSON.md`

### 108. A folder typed with quotes inside quotes gets a correct reason and a correct fix

- State: fixed
- Review id: `cli-proto-6`
- Why: `escompat/argv.rs`, `take_path` (1342-1348) and `EsFatal::quote_in_path` take the text before the first quote. That text is empty here, so the message suggests `-path ""`.
- Fix: when the value starts with `"`, say that the value holds quotes of its own, and show the command with the inner text: `-path "C:\my dir"`. Keep the present message for a quote later in the value.
- Conditions: exit 4. The message for `"C:\my dir\"` stays.
- Files: `gozler-core/src/escompat/argv.rs`

### 109. `--json` and the exit code agree on whether rows were left out

- State: fixed. As written; the test is now `json_more_says_whether_matches_were_left_out`.
- Review id: `cli-proto-7`
- Why: `output/results.rs` 169 tests `total > limit`, and `answer.rs` 126 tests `shown < total`. The daemon lowers `total` for a row that disappeared (`find_head` in `rows.rs`), so the two can disagree.
- Fix: `more: (items.len() as u64) < total`. Remove the field `limit` from `ResultFormat::Json` and `Rows::Json`, which nothing then reads. Users: `argv.rs` 224, `answer.rs` 61, `request.rs` 27, `results.rs`, `output/results/corpus.rs` 436. Correct the comment in `results.rs`.
- Conditions: `-n 0` with matches stays `true`. Rewrite `json_more_says_whether_the_limit_left_matches_out` with pages whose total fits their rows.
- Files: `gozler-core/src/output/results.rs`, `output/results/corpus.rs`, `escompat/{argv,answer,request}.rs`

### 110. Setup no longer deletes another program's readme or takes a shared folder off PATH

- State: fixed. as written; not verified with a run of Setup
- Review id: `win-shell-5`
- Why: confirmed in `RemoveHandInstall`: it removes both PATH entries first and then deletes `LICENSE` and `README.md`, whoever they belong to.
- Fix: 1. Delete the programs first: `gozler.exe`, `gozlerd.exe` and `gozler-ui.exe` for a Gozler, `goz.exe` and `gozd.exe` for a goz.
  2. When the folder then holds nothing except `LICENSE`, `LICENSE-MIT` and `README.md`, delete these, remove the folder, and remove it from both PATHs.
  3. Otherwise leave the documents and both PATH entries.
  Change `CleanupText` (line 106), for example: "For each program you select, Setup deletes its program files. A folder that then holds nothing else is removed, also from PATH." Correct the comment above the procedure.
- Conditions: an ordinary hand install disappears completely. The installed Gozler already comes before the old folder on PATH (`AddAppToPath`). When a program file cannot be deleted, step 2 does not apply, so nothing else is lost.
- Files: `installer/Setup.iss`

### 111. Opening the SSD wear window again no longer leaks two icons

- State: fixed
- Review id: `win-shell-6`
- Why: `win/window.rs` 246-281 calls `LoadImageW` without `LR_SHARED`, and `WearDialog::init` (`wear.rs` 308) calls it on each opening.
- Fix: `set_icons` keeps each loaded icon in a thread-local, by icon and size. `LR_SHARED` alone is wrong, because Windows then returns the first size that it cached.
- Conditions: the size stays part of the key, because the window can open at another DPI. `register_class` does not change.
- Files: `gozler-ui/src/win/window.rs`

### 112. After a cut and paste, the moved files leave the clipboard also when it was busy

- State: fixed
- Review id: `win-shell-7`
- Why: `tell_moved` (`win/clipboard/work.rs` 132-147) opens the clipboard once. `read` (`win/clipboard.rs`) tries five times.
- Fix: `open_retrying()` in `win/clipboard.rs`: five tries, `core::clipboard::RETRY_AFTER` apart, that give the `Open` guard. `read` and `tell_moved` use it.
- Conditions: the check `sequence() == captured` stays inside the open clipboard, so newer contents are never emptied. It runs on the paste worker only.
- Files: `gozler-ui/src/win/clipboard.rs`, `gozler-ui/src/win/clipboard/work.rs`

### 113. An uninstall removes every setting that it can, also when one step fails

- State: fixed. as written; a missing local application data folder also no longer keeps the registry steps from running
- Review id: `win-shell-8`
- Why: `remove_settings` (`win/shell.rs` 800-808) and `remove` (`app/cleanup.rs` 35-54) stop at the first error. The first step fails on a damaged shortcut backup, and then the sign-in entry stays and names a deleted program.
- Fix: run each step, keep the first error, and return it at the end, in both functions. Skip only the delete of `Software\Gozler` when `windows_shortcut::set_disabled` failed, because that key holds the backup.
- Conditions: the exit code, the log line and Setup's message still report the failure. The refusal for an elevated process stays first.
- Files: `gozler-ui/src/win/shell.rs`, `gozler-ui/src/app/cleanup.rs`

### 114. `gozler-ui --location` says so when the open window does not answer

- State: fixed
- Review id: `win-shell-12`
- Why: `win/instance.rs` 302 answers true for a location also when `SendMessageTimeoutW` failed.
- Fix: `sent.0 != 0 && (answer == 1 || matches!(request, Request::Location(_)))`.
- Conditions: an older window that answers 0 still counts as reached.
- Files: `gozler-ui/src/win/instance.rs`

### 115. The tray icon appears also when Explorer was too busy the first time

- State: fixed. as written; the exit ends the tries through a new Task::hurry in win/work.rs, because Task::cancel would discard the session that still has to remove the icon
- Review id: `win-shell-13`
- Why: confirmed. `Session::update` (`win/tray/work.rs` 69-76) sets `enabled` without reading the result. The finding's fix is not enough: `Work::enable` (`app/work/tray.rs`) returns at once when the wanted state and the tip are the same, so there may be no next update while the window is closed.
- Fix: `notify_icon` returns whether Windows accepted the call. For a new icon, the worker sends `NIM_ADD`; when that fails it sends `NIM_MODIFY` with the same data, because Explorer can have added the icon after the call timed out. When both fail, it waits one second and tries again, five times at most, and stops when its cancel token is set. `enabled` and `tip` take the result. `NIM_SETVERSION` follows only a success.
- Conditions: `remove` sends `NIM_DELETE` also when `enabled` is false but an add was tried. The wait runs on the worker only, and `Work::close` must not wait for the remaining tries. `TaskbarCreated` still restores the icon.
- Files: `gozler-ui/src/win/tray/work.rs`, `gozler-ui/src/app/work/tray.rs`

### 116. Old downloaded setups no longer collect in the temporary folder

- State: fixed
- Review id: `win-shell-14`
- Why: `app/work/fixes.rs` 68-74 names a new folder for each download, and `Event::drop` (31-40) deletes only a setup that was not taken.
- Fix: before a download makes its own folder, delete the `fix-*` folders in `%TEMP%\Gozler` that are older than one day, and ignore failures.
- Conditions: the age protects a second Gozler that downloads now. It runs on the fix worker.
- Files: `gozler-ui/src/app/work/fixes.rs`

### 117. The release build uses only fixed versions of the build steps of other people

- State: fixed. Differently: the release build runs no action from another repository. It uses the runner's own `rustup` and `gh`; only GitHub's `actions/checkout` stays.
- Review id: `release-actions`
- Why: this was an "Uncertain" point. `.github/workflows/release.yml` runs `softprops/action-gh-release@v3`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2` and `actions/checkout@v7`. Their owners can move these tags. A changed step could put another program into the setup that every Gozler window downloads and trusts. `installer/Get-Compiler.ps1` already pins Inno Setup by its SHA-256.
- Fix: in `release.yml`, name each action by its full commit, with the version in a comment. For `rust-toolchain`, a commit needs `with: toolchain: stable`.
- Conditions: `ci.yml` can stay on tags, because it publishes nothing.
- Files: `.github/workflows/release.yml`

### 118. When the service refuses a status request, the message says why

- State: fixed. As written; the two search loops now say "unexpected reply to a search" instead of "from the service".
- Review id: `winfs-3`
- Why: `hello` (185-194) and `status` (203-212) in `gozler-client/src/client.rs` drop `Response::Error`. The other methods copy the same two arms.
- Fix: a private `unexpected(reply: Response, to: &str) -> ClientError`: `Refused` for `Response::Error`, `Communication` for the rest. Every `match` ends with it.
- Conditions: `hello` keeps `Unsupported => TooOld` before it, and `compare` keeps its arm with a guard. The exit codes in `gozler-cli/src/failure.rs` stay.
- Files: `gozler-client/src/client.rs`

### 119. Three failures log the right Windows error number

- State: fixed
- Review id: `winfs-4`
- Why: `pool.rs` 64-76, `cache.rs` 39-42 and `pipe_client.rs` `random_u128` (109-114) store an NTSTATUS in `WinError.code`, which is a Win32 code.
- Fix: use `error::status_error(status, context)` in all three, and correct the doc comment of `random_u128`.
- Conditions: no caller compares these codes with an NTSTATUS.
- Files: `gozler-winfs/src/{pool,cache,pipe_client}.rs`

### 120. Pressing Stop again on a slow service waits for it instead of failing at once

- State: fixed
- Review id: `winfs-10`
- Why: `stop_service` (`gozler-winfs/src/service.rs` 155) accepts only `ERROR_SERVICE_NOT_ACTIVE`. Microsoft's page for `ControlService` gives `ERROR_SERVICE_CANNOT_ACCEPT_CTRL` for a service in the state "stop pending". Gozler waits 30 seconds (`STOP_WAIT`, `app/work/unlock/free.rs` 31). When a service needs longer and the dialog came from a retry, `finish` (`app/main_window/unlock.rs` 411-416) keeps the old list, so the person can press Stop again, and it fails at once although the service is stopping.
- Fix: also go on to the wait when the error is `ERROR_SERVICE_CANNOT_ACCEPT_CTRL` and `status.dwCurrentState` is `SERVICE_STOP_PENDING`. Windows fills `status` for this error.
- Conditions: a service that is starting still gives its error. The wait keeps its limit.
- Files: `gozler-winfs/src/service.rs`

### 121. Messages say "Press F5" or "press F1" where those keys can do something else

- State: fixed
- Review id: `ui-text-2`
- Why: `report_missing` (`src/app/main_window.rs` 4269) serves `drag_selected` of a panel (`main_window/panels.rs` 2182) and Show in Commander from a panel's search. In Commander, `F5` is Copy to folder (`COMMANDER_KEYS`) and Refresh is `Ctrl+R`, so the message leads to the Copy dialog. `C::Refresh` and `C::SearchSyntax` are ordinary rows whose shortcuts the Keyboard page changes, so the fixed words can also be wrong in Search. The finding's fix is heavier than needed: it passes the shortcuts and the mode through `query_error` and needs a second form of each text for a command without a key.
- Fix: name the menu command, which is the same in both modes and has no setting. Texts already do this ("use Edit > Copy", "File > Settings > Keyboard"). No code changes:
  - `message.no_longer_exists`: "{0} no longer exists. Choose View > Refresh to update the list."
  - `query.unknown_function`: "{0} isn't a search function. Choose Help > Search syntax to see them, or put the text in quotation marks to search for it."
  - `query.attribute_letter`: "{0} isn't an attribute letter. Use a letter such as attrib:h for hidden items, or choose Help > Search syntax to see them all."
  In es, nl and tr, use that catalogue's own words for `menu.view`, `command.refresh`, `menu.help` and `command.search_syntax`, without the `&`.
- Conditions: `F5` in `message.drag_limit_panel` stays, because Commander's keys are fixed (`kept_by_commander`).
- Files: four catalogues

### 122. In Dutch, Spanish and Turkish, four pairs of controls share one access key

- State: fixed. As written; the test makes the sets in one function, because Pause, Resume and Continue, and Cancel and Dismiss, each need a set of their own.
- Review id: `ui-text-3`
- Why: I compared the letters of each surface in the four languages. The four pairs are real, and there is no fifth among the page, the compare question, the Delete dialog, Copy and Synchronize:
  - nl "Re&den" and the menu "Beel&d". The page is offered the key first (`key_owner` before `IsDialogMessageW`, `src/win/window.rs` 809-813), so `Alt+D` never opens View on the Failures tab.
  - nl "&Links opslaan" and "Rechts opslaan a&ls…". `ask` in `src/app/compare.rs` 2618 shows both when both files changed.
  - es "&Escribe {0}…" and "&Eliminar"; tr "&Silmek için {0} yazın:" and "&Sil". Both pairs are in the Delete dialog that asks for a word (`src/app/dialogs.rs` 700).
  With a double letter Windows moves the focus and presses nothing, so nothing is deleted by accident.
- Fix: nl `operations_page.by_reason` "&Reden"; nl `compare.save_right_as` "Rechts &opslaan als…"; es `file_operations.delete_unseen_type` "E&scribe {0} para eliminarlos:"; tr the same key "Silmek için {0} &yazın:". I checked that each new letter is free on its surface. For the tests, add to `every_dialog_label_has_its_own_access_key` one array of the sets that no `CaptionTable` holds, and check each set for a missing or double letter: the seven `compare.save_*` and `compare.dont_save` captions; `delete_unseen_type` with `delete_button`; the menu bar's labels with the page's queue buttons; the menu bar's labels with its Failures buttons and the two Group by options.
- Conditions: Pause, Resume and Continue are one button with three captions, and so are Cancel and Dismiss, so the test takes one caption of each at a time (Turkish Pause and Resume share R correctly). The queue's buttons and the Failures buttons never show together (`src/app/file_operations/page.rs` 1094-1097).
- Files: `resources/es.json`, `nl.json`, `tr.json`, `src/core/captions.rs`

### 123. Copy, Move, Delete, Create, Find and other main buttons have no icon, while Cancel has one

- State: fixed. As written; the test is now `every_dialog_button_has_an_icon`.
- Review id: `ui-text-4`
- Why: DESIGN.md, "Look": an icon stands "before the caption of every push button, in the main window and in the dialogs, except each Clear", and the owner's rule in `buttons.md` says "Every button has one leading icon". `DialogCaptions::new` drops a key that `BUTTON_GLYPHS` lacks without a word. I compared each PUSHBUTTON of `gozler-ui.rc` with the table; the finding's list is complete. Two corrections to its fix: `Glyph::Copy` is the clipboard's icon, and Copy to folder has `Glyph::CopyTo`; and Compare's Find next needs a line in `apply_glyphs` (`src/app/compare.rs` 1893) as well, which lists only eight buttons, although its width already counts an icon (2056).
- Fix: 1. Add to `BUTTON_GLYPHS`, with the icon that the menu gives the same command where there is one: `file_operations.copy` CopyTo, `file_operations.move` MoveToFolder, `file_operations.delete_button` Delete, `new_folder.create` NewFolder, `viewer.find_title` Search, `sync.synchronize` and `transfer.sync` Refresh, `transfer.mirror` Copy, `sync.compare` View, `wear.show` FolderOpen, `compare.find_next` Forward.
  2. Give `DialogCaptions` one private method that sets OK's text and icon from a catalogue key, replacing the icon that is there. `transfer` uses it for Move and `edit` for Save. Today `edit` appends a second icon for OK and `transfer` changes only the text, so Move would show Copy's icon.
  3. Add `(c.find_next, "compare.find_next")` to `apply_glyphs`.
  4. Widen `every_settings_page_button_has_an_icon` (`src/core/captions/settings.rs` 925) to the templates of `DialogId::ALL`, with DEFPUSHBUTTON, IDOK and IDCANCEL, and name Multi-Rename's field buttons as the exception, because they follow Total Commander.
- Conditions: Show icons off still hides them. `size_buttons` measures the icon, so a dialog's shared width can grow. One look at Copy, Move, Edit copy, Synchronize and Compare in the longest language is needed after a build.
- Files: `src/core/captions.rs`, `src/core/captions/settings.rs`, `src/app/compare.rs`

### 124. Switch in the Use local question asks for administrator permission without the shield

- State: fixed. As written; `elevates` is gone with ui-text-18, and the shield is now the icon of the Switch button.
- Review id: `ui-text-5`
- Why: `use_local_question` has `elevates: false` (`src/core/captions.rs` 1304), and the press starts `ModalStep::Paired` and then `start_fix(Fix::UseLocal)`, whose commands run with `runas`. `Fix::needs_administrator` is true for UseLocal (`src/core/results.rs` 214), and `administrator_question` has `elevates: true`. DESIGN.md, "Look": a button that asks for administrator permission shows the shield. No comment or document gives a reason for the exception.
- Fix: `elevates: true`.
  The challenge adds: (`elevates: true`).
- Conditions: Install, Update and Downgrade keep `false`, because the setup asks by itself later.
- Files: `src/core/captions.rs`

### 125. Open with very many selected results can hold the window while it builds a list it does not use

- State: fixed. the bool others_run is false for a single entry, because a needless task would cancel an earlier Open that still runs; the worker's rule is the field commanded_only, set only by the new shell method run_commands
- Review id: `ui-text-6`
- Why: `Commands::open_route` (`src/core/open.rs` 145) builds a UTF-16 path for each of up to 100,000 results and then a command line for each, on the window's thread, to learn whether the command for its kind is empty. With no command set, the default, only the first entry is used. AGENTS.md forbids a pass above `INLINE_ITEMS` there, and the doc comment of `Entries` promises that this does not happen. The time is not measured. It stays "small" because few people press Enter on so many results.
- Fix: 1. Give `Commands` a test by kind, `opens(is_folder) -> bool`: the trimmed command for that kind is not empty.
  2. `open_route` for `List::Search`: both kinds have a command, so `Run`, without a look at the entries. Otherwise take the first entry whose kind has no command, and build only that one `Selected`. None found gives `Run`.
  3. `OpenRoute::Commander` holds `entry` and one bool, whether any command is set, in place of the list `commanded`. When it is true, `open_chosen` also passes the whole `entries` to `open_entries`.
  4. The shell worker, in `Invocation::Entries` (`src/app/work/shell.rs`), leaves out the entries whose kind has no command when the action is Open and the list is Search, before it reads the disk for each. The window shows the first of those in Commander.
- Conditions: with no command, step 2 stops at the first entry. With one command set and a selection of only that kind, it reads one bool for each result and allocates nothing; each of those results then starts a program, so that pass is not what the person waits for. `open_file_with` (`src/app/main_window.rs` 4420) sends one file from Search with only `files` set or empty: an empty command there must still open Windows' default program, so the worker's rule cannot apply to it. Make the rule explicit, for example a field of `Invocation::Entries` that `open_chosen` sets. The case with a folder and a file in `open_goes_to_commander_only_from_search_without_a_command` stays, stated on the new shape.
- Files: `src/core/open.rs`, `src/app/main_window.rs`, `src/app/work/shell.rs`

### 126. The wheel over the filter pane and in the Viewer ignores the Windows scroll setting

- State: fixed. ScrollRequest::Wheel is gone; FilterPane::scroll_wheel and Document::wheel take the step and both use core::layout::wheel_steps.
- Review id: `ui-text-7`
- Why: `FilterLayout::scrolled` (`src/core/layout.rs` 971) uses the constant `WHEEL_LINES` = 3 and divides each message by itself, so the part of a small touchpad turn below one pixel is lost. The finding missed the second place: the Viewer has the constant `WHEEL_ROW` = 40, three rows for a notch (`src/core/viewer_window.rs` 33), though it keeps the remainder. The lists beside both are native and follow Settings > Mouse. Fixing only the pane would leave two rules.
- Fix: one function in `core` that both use: it takes the remainder kept so far, the steps for one notch and the delta, and gives the whole steps, keeping the rest. The pane's steps for a notch are its line height times the lines, and the Viewer's are the rows. `win` reads `SPI_GETWHEELSCROLLLINES` when it decodes `WM_MOUSEWHEEL` and passes it in `Message::MouseWheel`, as a type with two cases: a number of lines, or a page (`WHEEL_PAGESCROLL`). The pane's remainder lives in the filter pane's owner beside its position; the Viewer keeps its field `wheel`. The two `zoom_wheel` counters (`compare.rs` 3233, `viewer.rs` 1436) do the same sum with one step for a notch, so they can call it too. Remove `WHEEL_LINES` and `WHEEL_ROW`.
- Conditions: a setting of 0 lines scrolls nothing. `Ctrl`+wheel still zooms by one step for a notch. Default: 3 lines, as today.
- Files: `src/core/layout.rs`, `src/core/viewer_window.rs`, `src/win/window.rs`, `src/app/main_window.rs`, `src/app/main_window/filters.rs`, `src/app/viewer.rs`, `src/app/compare.rs`

### 127. Seven messages start with the product's name, which the owner ruled out

- State: fixed
- Review id: `ui-text-16`
- Why: `docs/WRITING.md`: "The name is not the subject of a sentence". I listed every English text with "Gozler"; the seven are the ones where the name does something and does not help. "Gozler is up to date.", "Gozler {0} is available" and "Gozler is still running" tell the person which program speaks, which AGENTS.md allows.
- Fix: - `message.drag_limit` and `message.drag_limit_panel`: "You can drag up to {0} items at a time, and {1} are selected." and the rest as it is.
  - `message.internal_error`: "This app had to close. The details are in {0}." The box's title is already "Gozler".
  - `panel.search_not_indexed`: "{0} isn't indexed, so it can't be searched." and the second line as it is.
  - `panel.denied_details`: second line "This app restarts and runs as administrator until you exit it."
  - `cost.unknown_tip`: "Files can be counted only when both drives are indexed."
  - `fixing.install_details`: "You'll download {0} from GitHub. This app closes while the setup installs."
  "This app" is already the window's word (`settings_service.fits`, `fix.use_local_tooltip`).
- Conditions: DESIGN.md quotes `panel.search_not_indexed` (1781) and the Install text (1197); change both quotes.
- Files: four catalogues, `docs/DESIGN.md`

### 128. Browse, Mirror, Sync and both Browse buttons of Synchronize have no access key

- State: fixed
- Review id: `ui-text-17`
- Why: new, from the finding's "Uncertain". DESIGN.md, "Words": every button has an access key, except OK, Cancel, the status bar's Cancel and the icon buttons. The one exception for Browse… is written for the Settings pages with three of them, "because one letter cannot name three buttons" (1343). `TransferBrowse`, `TransferMirror`, `TransferSync`, `SyncSourceBrowse` and `SyncDestinationBrowse` stand in `plain` without a comment, so the test that would catch them does not look. Tab reaches them today.
- Fix: move the five to `keyed`. Synchronize uses the existing `compare.browse` and `compare.browse_right`, whose letters are free there in all four languages. Copy and Move use `compare.browse` too; its Turkish letter is Ö, which `transfer.run_first` "&Öne al" has there, so that one becomes "Öne &al". Letters for Mirror and Sync, free beside the dialog's other labels: en "&Mirror", "&Sync"; es "E&spejo", "S&incronizar"; nl "S&piegelen", "&Synchroniseren"; tr "&Yansıt", "Eşi&tle". `every_dialog_label_has_its_own_access_key` then checks them.
- Conditions: any place that shows `transfer.mirror` or `transfer.sync` outside the button strips the `&` (`text::without_access_key`). `compare.browse` already has its icon, so ui-text-4 needs no row for it. The Settings pages keep `button.browse`.
- Files: `src/core/captions.rs`, four catalogues

### 129. The buttons of message boxes, such as Yes, Delete and Save left, have no icon

- State: fixed. Each button is a `BoxButton`, a caption with its icon, which replaces `elevates` and the box's `shield`; Switch and Continue have no row in `BUTTON_GLYPHS`, because they always show the shield; Exit, Undo, Replace, Delete, End task and Restart in the message boxes got rows too; a box without an owner shows no icon on OK.
- Review id: `ui-text-18`
- Why: new, from the finding's "Uncertain". `win/dialog/message.rs` 479 sets only the shield. DESIGN.md says "every push button, in the main window and in the dialogs", and "Feedback" calls the message box "one dialog of Gozler's own". The owner's `buttons.md` says "Every button has one leading icon". Neither names message boxes, and Windows' own message boxes have no icons on their buttons.
- Fix: `Question` and `choose` take each button's catalogue key, or its text with a `ButtonIcon`, and the box sets the icon as `show_glyphs` does. A report's OK keeps Windows' word and gets the check mark. The buttons need rows in `BUTTON_GLYPHS`: Yes, No, Continue, Switch, Update, Downgrade, Install, Don't save, and each Save and Save as….
- Conditions: the shield replaces the icon where `elevates` is true. Show icons off hides them. A box that shows before the window has its settings, as from the panic hook, shows none.
- Files: `src/win/dialog/message.rs`, `src/core/captions.rs` and each caller that builds a `Question`

### 130. Sorting or removing rows makes a failed file lose the name it was to get

- State: fixed
- Review id: `app-tools-6`
- Why: true. `changed` (782) clears `failed` for each caller, also for a sort, a removal and a move that was refused. DESIGN.md ties the recompute to a change of a field.
- Fix: clear `failed` only from a field edit, `apply` (a saved rename, Next step) and `edit_names`. `sort`, `remove_rows` and the move say whether they changed anything, and only then ask for new names.
- Conditions: a failed row keeps its name and its error until the person changes the rule.
- Files: `app/main_window/multi_rename.rs`

### 131. After Undo in Multi-Rename, the panel loses its selection

- State: fixed. The entry is found by its index in the Undo request and not by `each.from`, because that path differs below a folder that the same batch renamed.
- Review id: `app-tools-8`
- Why: true. `given` keeps the new names after an Undo, so `following` waits for entries that no longer exist and `follow_renames` deselects all.
- Fix: when an Undo ends, for each `Renamed` of it set the entry of `given` whose path is `each.from` to `each.to`, and make `last` the id of the Undo. The selection then follows the entries under their old names. While an Undo still runs at Close, `following` gives `None`, so the panel keeps its selection.
- Conditions: an entry that the Undo could not rename keeps its new name in `given`. Entries of batches of an earlier dialog are not in `given` and are ignored.
- Files: `app/main_window/multi_rename.rs`

### 132. The `?` button looks enabled during a slow rename but does nothing

- State: fixed
- Review id: `app-tools-9`
- Why: true. DESIGN.md says that the dialog takes no input but Close during a slow batch, so the button must be off, not start to work.
- Fix: add `(C::MultiRenameRegexHelp.id(), !running)` to the list of controls in `show`, where `running` is the state that disables the others.
- Conditions: it goes off only from `core::work::SLOW`, with the others, so nothing flashes.
- Files: `app/main_window/multi_rename.rs`

### 133. Edit names can open empty or with old names

- State: fixed
- Review id: `app-tools-10`
- Why: true. `edit_names` pairs the rows with `outcomes`, which is empty until the first names are there.
- Fix: while the names are `Updating`, Edit names without a given text does nothing, as Start! does. A row without an outcome uses its present name.
- Conditions: it still opens when the names are `Failed`.
- Files: `app/main_window/multi_rename.rs`

### 134. A slow Find or Save in a compare window shows nothing

- State: fixed. Find uses the existing text `status.searching`; before 3 seconds `Esc` closes the window as today
- Review id: `app-tools-12`
- Why: true, but medium is too high. Find reads at most 200,000 shown rows that are in memory, and Save writes at most 4 MB a side, so only a drive that hardly answers makes them slow.
- Fix: from `core::work::BUSY`, the window's status text says "Searching…" or "Saving…". From `SLOW`, Cancel and `Esc` cancel Find only. Save gets no Cancel. "Comparing…" goes before both. Use `PROGRESS_TIMER` and let `refresh` stop it only when nothing runs.
- Conditions: DESIGN.md (Compare, "The window") says that progress and Cancel show only while a comparison runs: change that sentence. New texts in the four languages. Nothing shows before 0.3 seconds.
- Files: `app/compare.rs`, `core/compare_window.rs`, `resources/{en,es,nl,tr}.json`, `docs/DESIGN.md`

### 135. Moving an older compare window undoes the options set in a newer one

- State: fixed
- Review id: `app-tools-13`
- Why: true. `save_state` (2598) writes this window's whole copy of the options, also after a move (`remember_placement`) and at close. The fix as written is wrong for three toggles: at 2484, 2488 and 2493 the closure says `x = !x`, which would flip the shared value instead of setting it.
- Fix: `change` becomes `impl Fn(&mut State)` and is applied to this window's state and, separately, to `shared.state`, which is what is saved. The three toggles read the new value from this window first and set it in the closure.
- Conditions: an open window keeps its own options; a new window opens with the last choice made in any of them.
- Files: `app/compare.rs`

### 136. After a language change, "hidden lines" in a compare window keep the old language

- State: fixed. as written; `RowOptions::colours` is now `look` too
- Review id: `app-tools-14`
- Why: true. `Event::Colours` (`core` session 399, 666) rewrites the rows and is sent only by `apply_colors` (3097).
- Fix: rename it to `Look` and send it also from `CompareWindows::set_strings` (264) and from `Message::SettingChange` (3272).
- Conditions: the rows stream in slices as after a colour change, and the caret and the scroll position stay.
- Files: `app/compare.rs`, `core/compare_window/session.rs`

### 137. A slow Find in a compare window takes the keyboard from another window

- State: fixed. without the focus the row is also scrolled into view first, because a RichEdit without the focus may not scroll to its caret
- Review id: `app-tools-15`
- Why: true. `on_found` calls `focus()` without a look at who has the focus.
- Fix: when the focus is not in this window, store the control in `self.focused`, which `Message::Activate` (3261) uses, instead of focusing it.
- Conditions: the match is still selected and scrolled into view.
- Files: `app/compare.rs`

### 138. The message for a failed Copy in a compare window belongs to the main window

- State: fixed
- Review id: `app-tools-16`
- Why: true. `receive` uses `self.main.or(Some(hwnd))` for `CopyNotice::Failed`.
- Fix: use `Some(hwnd)`.
- Conditions: none.
- Files: `app/compare.rs`

### 139. Behind "The files are identical", the window still says "Comparing…"

- State: fixed
- Review id: `app-tools-17`
- Why: true. The box runs its own message loop while `PROGRESS_TIMER` goes on.
- Fix: in the arm of `on_outcome` for identical files, stop both `SHOW_TIMER` and `PROGRESS_TIMER` and hide the window before `info_box`. DESIGN.md says that identical files show the message and no window.
- Conditions: a quick comparison shows only the box, as now.
- Files: `app/compare.rs`

### 140. "Not found" can name a text that this search did not look for

- State: fixed
- Review id: `app-tools-18`
- Why: true; it needs a Find in two compare windows at once. The Viewer already carries `looked_for`.
- Fix: `Found::Nothing` carries the text of the `Find` that the worker had.
- Conditions: none.
- Files: `app/compare.rs`

### 141. A right click on many failed files copies all their paths before the menu opens

- State: fixed. As written; the new variant is `Entries::Failed`, and `retries::units` is shared so that `core/open.rs` still compiles outside Windows.
- Review id: `app-tools-20`
- Why: true against window rule 14, not measured. `show_menu` (1853) builds the paths also for the list of groups, where it throws them away.
- Fix: `show_menu` tests first that the click was on the files, and takes the count and the first path from the lists. `PageAction::CopyPaths` carries `Arc<Lists>` and the rows. A new variant of `core::open::Entries` makes the paths in the clipboard task.
- Conditions: the menu acts on the rows that it opened on, also when the list changes meanwhile.
- Files: `app/file_operations/page.rs`, `app/main_window.rs`, `core/open.rs`

### 142. In Dutch and Turkish, "Preparing…" and "Left" are cut in a small window

- State: fixed. As written; the list is `page::STATES` and also holds "Paused", which the left column did not measure either.
- Review id: `app-tools-21`
- Why: true and wider than written. Measured: "Resterend" needs 52 px in a column of 45. "Preparing…" needs 79 px in a column of 70 in Dutch and 72 in 66 in Turkish, and 60 in 59 in English. The finding says that other words are wider there, which is wrong.
- Fix: put the keys that `state_key` can return in one list beside it, and let `metrics` (`app/file_operations/page.rs` 810) measure that list for the left column. Add `operations_page.left` to what the last column measures. No structure for each `Place` is needed.
- Conditions: the columns keep their width whatever is selected.
- Files: `core/file_operations/page.rs`, `app/file_operations/page.rs`

### 143. Failures can show a server path without its first backslash

- State: fixed. As written; both places read the folder through one function, `from_of`.
- Review id: `ui-fileops-core-2`
- Why: true. With an empty `from`, `relative_to` (`core/file_operations/failed.rs` 749) cuts the first `\` of `\\nas\media`. The finding's uncertain point is also real, in the same code: `Files::are_of` (470) does not compare the folder. The engine sets the folder of a loaded report on its own thread (`queue.rs` 717, `set_folder`), so a page that opens before that keeps whole paths until a list changes.
- Fix: `relative_to` returns `path` when `from` is empty. `are_of` also compares each operation's folder with the owner's `from`, through one function that `Files::of` uses too.
- Conditions: a real `from` and a drive's root stay as they are. Add the empty `from` with a server path to `a_file_is_named_relative_to_the_from_folder`.
- Files: `core/file_operations/failed.rs`

### 144. A cancelled copy on a drive that hangs delays the news of failed files

- State: fixed
- Review id: `ui-fileops-core-3`
- Why: true. `runs` (`core/file_operations/unseen.rs` 147) ignores `silent`, and `on` is empty then, so it says that work goes on. DESIGN.md 2284 says that such a wait does not hold the news back.
- Fix: `State::Waiting { silent: Some(_), .. } => false`, before the present arm.
- Conditions: when it also waits for an active operation, that one makes `runs` true by itself.
- Files: `core/file_operations/unseen.rs`

### 145. After a restart, File operations shows old copies as if they had just finished

- State: fixed. As written; a retry of a restored operation still counts, because `split` gives it the `restored` of its operation.
- Review id: `ui-fileops-core-4`
- Why: true. `Batch::follow` takes loaded reports as new and counts them in `ended`. DESIGN.md 2296 says that files of an earlier queue count only on Failures. The fix as written leaves a hole: after a retry of an old report that clears its list, `Page::result` returns `None`, and the head says that nothing runs instead of what the retry came to.
- Fix: `follow` leaves out an ended operation that is `restored` and not in `seen`, before it works out `new`. In `result` (`page.rs` 1603), return `None` only when `ended()` is empty too, so the head says "Finished" after such a retry.
- Conditions: the test is "restored and not seen", because an operation of this window becomes `restored` when it is released as Hidden (engine `queue.rs` 2209). With only old files on the list, the head still says "Finished with 5 failures", without copies or bytes.
- Files: `core/file_operations/batch.rs`, `core/file_operations/page.rs`

### 146. Unlock can promise to keep a program running when it no longer can

- State: fixed
- Review id: `ui-fileops-core-10`
- Why: true. `accept` (`core/unlock.rs` 528) takes the new locks and keeps `way`. The fix as written has a worse result: after a choice of Unlock, `way` would fall back to `gentlest`, which is Close or End, so the next press would end a program that the person chose to keep. A partly ticked program has the same defect, because a new loaded item gets `Hold::Take` and `way` returns Unlock.
- Fix: in `accept`, when the person chose Unlock for the holder or it is partly taken, a lock that `can_unlock()` refuses gets `Hold::Leave`, as `tick_item` does. Then `way` returns `holder.way` only when `holder.ways()` still has it, else `gentlest`; that covers Close after the window has gone.
- Conditions: work out "partly taken" before the new locks replace the old ones. A choice that is still possible survives the search.
- Files: `core/unlock.rs`

### 147. Copy does not say that files of the same date but another size are left alone

- State: fixed. As written; measured at 100 %, the longest Dutch line takes 451 of about 497 pixels, and the longest Spanish one 494.
- Review id: `tools-new-1`
- Why: under Update (newer), `with_staying` (`core/file_operations/cost.rs` 192) counts only the newer files. Files with the same date and another size stay too (engine `facts.rs`, `by_class`), and nothing in the dialog names them. DESIGN.md 1919 says that a copy counts the files that the rule leaves there. A person who sees the count can choose the rule that copies changed files.
- Fix: add `(self.stays.resized, "cost.other_stay")` to the `UpdateNewer` arm, with the text "{0} of another size stay" in the four languages. Files with the same date and size stay unnamed, because they are the same; say so in the DESIGN.md sentence.
- Conditions: the part shows only when the count is not zero, as `counted` does now. The line must fit the dialog in Dutch.
- Files: `core/file_operations/cost.rs`, `resources/{en,es,nl,tr}.json`, `docs/DESIGN.md`

### 148. Pressing Show twice in File operations can open the first file's folder, not the second's

- State: fixed
- Review id: `app-main-4`
- Why: `main_window.rs` 837: `reveal_entry` replaces `self.reveal` and cancels nothing. `apply_request` (804) and `show_in_commander` (4135) cancel first; `PageAction::Show` (4847) does not. `cancel_reveal` (845) needs the old value to stop the reading, and it also clears `panels.entering`.
- Fix: make `self.cancel_reveal();` the first statement of `reveal_entry`, before it reads `navigation()`.
- Conditions: `apply_request` keeps its own call, which its Search and Location arms need. A second cancel does nothing.
- Files: `app/main_window.rs`

### 149. Going to Commander asks a drive that is not ready twice, and runs a panel's search twice

- State: fixed
- Review id: `app-main-5`
- Why: confirmed. `enter_commander` (`panels.rs` 1907) runs `start_panels`, and `show_commander_after` (1403) applies `show_mode(Commander)`, whose `Effect::SwitchPanels` (`update.rs` 383) runs `start_panels` again. It skips only a side that `folders.watches`. A search panel and a panel whose drive is not ready have no watch. For the second, `read_again` starts a new `Go`, so Commander shows and then reads again, although it waited for both panels to be ready first.
- Fix: in `show_commander_after`, after `show_mode`, remove the effect, as `apply_request` removes `SearchAgain`: `shown.effects.retain(|effect| !matches!(effect, Effect::SwitchPanels));`, and call `window.controls().key_bar.sync_alt(window)`, the other thing that the effect does. A comment says that the entering started both panels.
  In `update.rs`, `Effect::SearchAgain` skips a panel's list unless the mode is Commander. Let it also run while `panels.entering_side().is_some()`, as `apply_panel_update` (`panels.rs` 1205) already allows. Otherwise a service that recovers during the entering would leave the search panel on its failure, which the second start hid until now.
- Conditions: a start of Gozler in Commander mode (`main_window.rs` 762) and other `show_mode` calls keep the effect. `Effect::Layout` and the touched areas of `show_mode` still apply. Cancel while entering still ends the entering.
- Files: `app/main_window/panels.rs`, `app/main_window/update.rs`

### 150. Removing a command's last shortcut leaves the keyboard dead until a click

- State: fixed
- Review id: `app-settings-4`
- Why: `remove_shortcut` → `fill_commands` → `fill_keys` → `update_key_buttons` (`app/settings.rs` 1605) disables Remove while it has the focus. `update_visibility_buttons` (1207) handles the same case.
- Fix: in the loop of `update_key_buttons`, when a button is about to be disabled and has the focus, focus Add. Add comes first in the array, so it is already enabled. When Add is disabled too, call `focus_off`.
- Conditions: a change of the selected row has the focus on the list, and nothing moves.
- Files: `app/settings.rs`

### 151. After Cancel, Settings says "counting…" forever although nothing counts

- State: fixed
- Review id: `app-settings-5`
- Why: confirmed. `cancel_settings_request` (`main_window.rs` 1327) and a changed setting call the same `forget_included_count`, and `after_ok` maps `None` to `Counting`. Cancel shows only after 3 seconds, so this is rare, but the text is false.
- Fix: replace `include_count_asked` and `included_count` in `Model` with one enum: `Waiting` (nothing asked yet), `Asked(Generation)`, `Cancelled`, `Arrived(Result<u64, DaemonFailure>)`. `forget_included_count` sets `Waiting`. A new `cancel_included_count`, called only from `cancel_settings_request`, sets `Cancelled`. Both return `Effect::Cancel` when the state was `Asked`. `after_ok` maps `Cancelled` to a new `AfterOk::Cancelled` with the text "After OK: not counted." (`settings_index.after_ok_cancelled`).
- Conditions: the 300 ms before the request still read "counting…". `Model::awaits` compares the generation of `Asked`. The next Index change counts again. The test at `core/model.rs` 6752-6783 moves to the enum.
- Files: `core/model.rs`, `core/include.rs`, `core/captions/settings.rs`, `app/settings.rs`, `app/main_window.rs`, `app/main_window/settings.rs`, `resources/{en,es,nl,tr}.json`

### 152. A disconnected drive can show as "E:\" instead of with its label

- State: fixed
- Review id: `app-settings-6`
- Why: confirmed. `show_settings` asks for the labels and fills the draft in the same turn, so the first draft of a process has none, and `include_drives` (`core/include.rs` 87) writes an empty label over the saved one. The finding's fix covers only a drive that was saved before with its label. A person who saves the Index page for the first time still gets "E:\".
- Fix: two small changes.
  1. `core::include::include_drives`: when `label(prefix)` is `None`, keep the label of the saved choice of that volume (`IncludeDrive::saved(..).label`), else the empty one.
  2. `SettingsDialog::save_service` (`app/settings.rs` 1145): before `await_step`, so that the captured changes and the job hold the same names, name the drives again with the labels known now: `include.with_drives(&connected_drives(&self.main.settings.include_drives(self.main, &include)))`.
- Conditions: `IndexSettings` equality ignores names, so the draft shows no new difference after the save. A label that the person removed arrives as `Some("")` and still goes away. `with_drives` also adds a choice for a drive connected meanwhile, which the draft does not have, so only the drives that have a choice are named again; with the added choice, OK saved again without end.
- Files: `core/include.rs`, `app/settings.rs`

### 153. The warnings window keeps its rows in the old language after a language change

- State: fixed. show_rows and set_strings take the RefCell of the numbers, so its borrow ends before the list gets messages
- Review id: `app-settings-7`
- Why: `Wear::set_strings` (`app/main_window/wear.rs` 127) words everything but the cells, and `Line::cells` takes `strings`. Only `warn` writes the cells.
- Fix: move the part of `warn` that builds the cells and calls `move_rows` into one function on `Wear`, and call it from `warn` and from `set_strings`, which then also takes the numbers.
  The challenge adds: one `Wear::show_rows(dialog, strings, numbers, selected)` that builds the cells, replaces `shown`, calls `move_rows` and `enable_show`. `warn` and `set_strings` call it; `set_strings` passes the selected line's index.
- Conditions: `set_strings` does not call `show_and_flash`. `warn` reads the selected line before it takes the reply, as now.
- Files: `app/main_window/wear.rs`, `app/main_window.rs`

### 154. Each opening of Indexed folders leaves a few small images in memory

- State: fixed
- Review id: `win-controls-3`
- Why: true. Microsoft's page for `TVS_CHECKBOXES` says that the program must destroy the state image list, and nothing in the crate does. It is one small list for each opening of a dialog that people open rarely, so the group is small, not medium.
- Fix: in `remove_slice` (`win/controls/folder_tree.rs`), read `TVM_GETIMAGELIST` with `TVSIL_STATE` before `DestroyWindow`, and call `ImageList_Destroy` on it afterwards when it is not 0.
- Conditions: after the window is gone, so no paint uses a freed list. OK and Cancel both reach it.
- Files: `win/controls/folder_tree.rs`

### 155. A screen reader gives the Viewer's text area no name

- State: fixed. as written; not verified with a screen reader, and the text itself still needs a UI Automation text provider.
- Review id: `win-controls-4`
- Why: true: `create_area` passes no title, and nothing names the area. The finding's fix through `set_accessible_name` must be removed again at close and needs COM. Windows takes the name of a window without its own accessibility code from its window text, and the area draws none.
- Fix: in `Viewer::apply_title`, also set the area's window text to the same title with `c.area.set_text(..)`. `apply_title` already runs at the opening, for the next and previous file and after a language change.
- Conditions: the area shows no text of its own window, so nothing changes on the screen. Not verified with a screen reader.
  Reading the text itself needs a UI Automation text provider, a feature of its own. This change does not add it, and the report of the fix says so.
- Files: `app/viewer.rs`

### 156. In high contrast, About and Compare show readable text in the "unavailable" colour

- State: fixed
- Review id: `win-controls-5`
- Why: DESIGN.md "Age and muted text" gives the rule, and `gdi::muted_text` owns it. `about.rs` 580 and `compare.rs` 802 use `COLOR_GRAYTEXT` in high contrast.
- Fix: `compare.rs` `palette`: `let muted = rgb(system_color(muted_text()));`. `about.rs` `Palette::read`: take `contrast` from `gdi::high_contrast()` in place of its own query, and `secondary` in high contrast is `foreground`.
- Conditions: do not replace About's other colours with `gdi::system_color`, as the finding proposes: its light ground is `0xf3f3f3` on purpose, not the system's button colour. Outside high contrast nothing changes.
- Files: `win/about.rs`, `win/compare.rs`, `win/gdi.rs` for visibility

### 157. Compare looks for a Windows library in Gozler's own folder first

- State: fixed
- Review id: `win-controls-6`
- Why: `compare.rs` 699 loads by bare name, and the KnownDLLs key of this PC has no `msftedit.dll` (read again), so the comment is false.
- Fix: `LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32`, as `win/dark.rs` 100 loads uxtheme, and correct the comment.
  The challenge adds: `LoadLibraryExW(w!("Msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)`, as `win/dark.rs` 100, and the SAFETY comment says "from System32".
- Conditions: none.
- Files: `win/compare.rs`

## Cleanup (simpler code)

### 158. Code that grows index buffers by copying them is used only by tests

- State: fixed. as written; Pages keeps its two constructors without the flag, and the growth bench runs on LockedPages
- Review id: `core-index-3`
- Why: every production index uses `INDEX_PAGES = Pages::growing_in_place` (daemon/run.rs 100, bootstrap.rs 359, volume_state.rs 265). `Pages::HEAP` is used only by tests, benches and examples.
- Fix: in `make_room` keep only what still has to be replaced as a whole, each through `SharedIndex::replace`: the intern table, the scope index, and the Sparse and Wide FRN maps. Remove `NameStore::grow_buffers`, `EntryTable::grow_buffers`, `FrnColumn::grown`, `grown_vec`, `Pages::in_place`/`grows_in_place`, `Room::name_bytes`/`highest`, `Grow`, `Part`; the Dense arm of `FrnMap::grown` answers `None`. Correct the comments on `reserve_step`, `Pages` and `make_room`.
- Conditions: the test `a_batch_after_make_room_grows_no_buffer` (core/index/settle.rs 1330) must check the capacity of the kept tables directly, because `memory().name_tables` mixes in other vectors, and must use a sparse or wide index for the FRN map. The bench `growth_run`/`bench_growth_hold` (benches/query.rs 985-1080) runs on heap pages, whose columns would then grow under the lock: run it on `gozler_winfs::LockedPages` or correct its comment. Its numbers before and after cannot be compared.
- Files: core/index/volume.rs, core/index/store.rs, core/index/settle.rs, crates/gozler-core/benches/query.rs

### 159. A branch for a file with no entry is reached only by tests

- State: fixed
- Review id: `core-index-4`
- Why: in production `enrich` is called only by `insert_layout` and `insert_listed`, after `upsert_link`, so the entry exists.
- Fix: replace the no-entry branch of `enrich` by a return and make `enrich` private. Tests call `insert_layout` instead (corpus.rs 964; index/tests.rs 357, 835, 1743; engine.rs 5425, 7331; rows.rs 2803; daemon/server.rs 2274, 2304, 2961), except `enrich_with_renamed_directory_never_orphans_children`, which calls `insert_listed`. `set_chain_links` keeps only `reconcile_links`; correct its doc and the doc at volume.rs 2483.
- Conditions: `layout_pass_never_leaks_a_retenanted_record` stays and then tests the real path.
- Files: core/index/volume.rs, core/index/tests.rs, core/escompat/corpus.rs, core/query/engine.rs, core/query/rows.rs, daemon/server.rs (tests)

### 160. A result row is filled field by field in two places

- State: fixed
- Review id: `core-rows-9`
- Why: `Reply::fill_placed` (rows.rs 697) and `SnapshotRows::page` (snapshot.rs 927) set the same fields.
- Fix: one constructor `RowView::of(index, seen_by, folder, (idx, file_id))`, used by both. Leave the one-line `writes()` methods.
- Conditions: no allocation or copy added for a row.
- Files: core/query/rows.rs, core/query/rows/snapshot.rs

### 161. The facts about an answer's completeness are copied at five places

- State: fixed
- Review id: `core-rows-10`
- Why: `ResultSnapshot` stores the parts of `Coverage` as separate fields, and `SearchTotals` is filled by hand at rows.rs 1527 and 1610.
- Fix: `ResultSnapshot` holds one `coverage: Coverage`, set in `into_snapshot` with `volumes_incomplete: self.volumes_incomplete()` (it includes `index_changed`), reused by `sort_again`; `update` sets incomplete and pending to false. One function builds `SearchTotals` from a `Coverage`. Leave the public fields of `SearchTotals`, so gozlerd does not change.
- Conditions: `index_changed` still marks a kept search as incomplete.
- Files: core/query/rows.rs, core/query/rows/snapshot.rs

### 162. The parser's `file:` and `folder:` arms are the same code twice

- State: fixed
- Review id: `core-rows-12`
- Why: parse.rs 1822 and 1830 differ only in the kind.
- Fix: `Function::Kind(Kind)`; places: parse.rs 395-396, 1246, 1252, 1822-1837, 2682-2683.
- Conditions: names and help lines unchanged.
- Files: core/query/parse.rs

### 163. Two places find or create a drive's Include choice

- State: fixed
- Review id: `core-rows-13`
- Why: `with_drives` (core/include.rs 207) and `toggle_folder` (248).
- Fix: a private `drive_mut` used by both.
- Conditions: `toggle_folder` still reads `folder_check` and `above` before it adds the drive.
- Files: core/include.rs

### 164. Three hand-written bit sets stand beside the type `Slots`

- State: fixed
- Review id: `core-engine-7`
- Why: `has_bit`, `set_bits` (3995-4013) and `seen` in `for_each_name_containing_any` (3614-3629) do what `Slots` does.
- Fix: use `Slots`, with a constructor from words. Its module comment names name IDs too. Adapt the tests at 5849-5892.
- Conditions: the test and set functions stay inlined, with no added work for an entry.
- Files: core/query/engine.rs, core/query/slots.rs

### 165. Small leftovers in the search engine mislead a reader

- State: fixed. as written, with plain words for the rule numbers also in index/writes.rs, index/settle.rs and index/volume.rs
- Review id: `core-engine-8`
- Why: the leftovers are true. The dead references to numbered rules reach further than the finding says: DESIGN's "Writes" section has no numbers.
- Fix: remove the `is_synthetic(child)` filters (1836, 1899, 1985), use `root` in place of the second fold at about 3272, repair the doc of `Check::Writes` (418-421), add the blank line before `Matcher::parts` (2241). Put plain words in place of each rule number: engine.rs 2014; core/index/writes.rs 157, 191, 418, 427, 501, 586, 922, 923, 942; settle.rs 719; volume.rs 1042.
- Conditions: the rule references in gozler-ui point to rules that exist, so they stay.
- Files: core/query/engine.rs, core/index/writes.rs, core/index/settle.rs, core/index/volume.rs

### 166. An unused example and an unused dependency are built with every full check

- State: fixed
- Review id: `daemon-12`
- Why: `memsim` builds its index with `VolumeIndex::new` on mimalloc, not on the service's pages, so it does not measure what it claims. Nothing starts it. `jiff` occurs in the crate only in Cargo.toml line 25.
- Fix: delete `crates/gozler-daemon/examples/memsim.rs` and the `jiff` line of `crates/gozler-daemon/Cargo.toml`.
- Conditions: `jiff` stays in the workspace for the other crates; Cargo.lock changes with it.
- Files: the two named, Cargo.lock

Uncertain, settled:
- How often daemon-2 happens: not known. Only the log of a large ReFS volume on hard disks can tell. The verdict does not depend on it.
- What daemon-9 costs: measured above.
- Whether a disk query stays unanswered for minutes (daemon-1): not known. The code expects it, and the wait for a running scan is certain without it.

### 167. Give the Viewer and Compare one shared list of encodings

- State: fixed
- Review id: `ui-documents-16`
- Why: `encoding_label` and `encoding_menu` (`core/compare_window.rs` 206, 226) repeat `label` and a part of `menu_bar` (`core/viewer_window.rs`, about 2073). A new encoding needs both places today.
- Fix: one `encoding_label` and one `encoding_items(strings, item)` in `core/viewer_window.rs`, which both menus call.
- Conditions: the order, the access keys and the check marks of both menus stay.
- Files: core/viewer_window.rs, core/compare_window.rs

### 168. Remove a line-end count in Compare that has no effect

- State: fixed
- Review id: `ui-documents-17`
- Why: `Form::line_end` is only written for an `editable` side. A side is editable only when its lines encode back to the same bytes, so all its line ends are then the same.
- Fix: `split_lines` (`core/compare.rs` 238) returns the first line end, and CR LF when there is none. Correct its doc, the doc of `Form.line_end`, the mixed case in the test (about 1647-1650) and the Save sentence in DESIGN.md.
- Conditions: files with uniform line ends keep them. A file with mixed line ends stays not editable.
- Files: core/compare.rs, docs/DESIGN.md

### 169. Save settings and update timers in one place after each change

- State: fixed. as written; the areas constant is `Areas::OUTSIDE_FILTERS`; transitions that only changed a saved value now return an empty `Accepted`, which `apply` still checks
- Review id: `ui-model-7`
- Why: `InspectAge`, `Polling` and `NoteSavedState` are written by hand in about 40 transitions, and a forgotten one is a silent defect. Each compares the current state with what was applied: `update_poll` compares two booleans, `inspect_age` answers with one timer, and `saved_state_changed` compares the settings in place. Most transitions that touch the window run them already. The finding's limit "an `Accepted` that is not empty" is wrong: a transition that returned only these effects becomes empty, and `apply` returns early for it.
- Fix: remove the three variants. `MainWindow::apply` ends with one method that calls `update_poll`, applies the timer of `inspect_age`, and calls `save_later` when `saved_state_changed` says so. The early return for an empty `Accepted` calls it too. `apply_at` does not call it, and it checks `update_live` first. `inspect_age` returns the timer, and `observe_saved_state`, `Effect::Age` and `Effect::SaveSoon` go away. A named `Areas` constant replaces the repeated list of areas.
- Conditions: the checks run after the areas are refreshed. They need no revision, because they read the current state, so an overtaken update still saves. Do this as a separate change after the behavior fixes in the same file, because it touches every transition.
- Files: core/model.rs, core/model/accepted.rs, core/model/following.rs, app/main_window/update.rs, and the callers that name the variants

### 170. Clear a selection's stored size in one place

- State: fixed
- Review id: `ui-model-8`
- Why: `chosen_size = None` is written by hand beside eight `set_selection` calls. Moving the facts into the `Selection` variants, as the finding proposes, changes many matches for the same gain.
- Fix: `SearchList::set_selection` also sets `chosen_size = None`, as it already resets `selection_sums`. Remove the eight lines (`core/model.rs` 2268, 2405, 2444, 2479, 2662, 2678, 3395; `core/search_list.rs` 173).
- Conditions: `adopt_selection` sets the size after `set_selection`, so it keeps it.
- Files: core/search_list.rs, core/model.rs

### 171. Remove repeated text-box and Shift-key checks from the commands

- State: fixed. Focus::text_selected() -> Option<bool> instead of Focus::edits_text(), because Copy also needs whether text is selected
- Review id: `ui-model-9`
- Why: the same match on the text-editing `Focus` values stands in `copy`, `writes_selection` and `reads_selection`, and `const fn shift` is written four times (`core/commands.rs` 1706, 1820; `core/compare_window.rs` 398; `core/viewer_window.rs` 2281). The builder for the 85 table rows is a mass change for style only: each row is readable now, and the compiler already asks for each column.
- Fix: `Focus::edits_text()`, and `Keystroke::shift` beside `ctrl`, `alt` and `ctrl_shift`. Leave the table as it is.
- Conditions: every shortcut stays the same.
- Files: core/commands.rs, core/compare_window.rs, core/viewer_window.rs

### 172. Remove small duplicates and unused values in the window's model

- State: fixed. as written; TakenShown::search_lost is now search_selected, and the shared indexing test is a private function in core/model.rs
- Review id: `ui-model-10`
- Why: checked: `Model::header_sort` (3836) repeats `panel::header_sort` (about 1735). `job_runs` and `can_cancel` share two arms. `Bootstrapping | Rescanning` is matched in `polls_status` and `indexing_in_scope`. `TakenShown::search_lost` only says that Search has selected files. `Operations::accept` (`core/operations.rs` 244) and the test helper `prepared` (651) have an unused parameter.
- Fix: as written.
- Conditions: no change of behavior.
- Files: core/model.rs, core/panel.rs, core/operations.rs, app/main_window.rs

### 173. A field of the engine is optional, although it is always there

- State: fixed. Execution::request` is a plain reference.
- Review id: `ops-queue-7`
- Why: only two places build an `Execution` (ops/queue.rs 3141, ops/queue/administrator.rs 588), and both pass `Some(&request)`. `hand_over` (277) turns `None` into an error that cannot happen.
- Fix: make it `&Request`, delete the `ok_or` and the `Some` in the pattern, and correct the comment.
  The challenge adds: `request: &Request`, without the `ok_or` in `hand_over` and the `Some` in `run` (4150). Correct the field's comment, because the batch rename uses it too.
- Conditions: none; the type is private to the crate.
- Files: ops/queue.rs, ops/queue/administrator.rs

### 174. Small path helpers and error codes each exist more than once

- State: fixed. The path helpers are in identity.rs, `units` in taken.rs and the error codes in win32.rs.
- Review id: `ops-queue-8`
- Why: true for `units` (saved.rs 423-438, taken.rs 198-211, same bodies), `BACKSLASH` (again.rs 20, identity.rs 6, renames.rs 19, taken.rs 25, listing.rs 19), the folder and name of a path (listing.rs `folder_of`, `name_of`; renames.rs `parent`; renames/windows.rs `split_name`), `ERROR_INVALID_NAME` (win32.rs 20, renames/windows.rs 41) and `ERROR_DIRECTORY` (receive.rs 25, sync/windows.rs 42). This verdict includes ops-sync-5. The part about `retry.rs` is dropped: `retry_also` ends by the sum of its waits and `Held` by the clock, so one schedule would try less often on a slow share, in the path that copies and deletes, to save about 15 lines.
- Fix: saved.rs uses `taken::units`. Move `BACKSLASH`, `join`, `name_of` and `folder_of` from listing.rs to identity.rs, which builds on every OS and owns path text; delete the four other constants, `parent` and `split_name`, and let `sibling` use `folder_of`. Move `ERROR_DIRECTORY` to win32.rs, and import both codes from there.
- Conditions: for a path without a backslash all of them give an empty folder, so the results agree. `from_units` stays in saved.rs, its only user. The codes in tests.rs stay.
- Files: ops/identity.rs, listing.rs, saved.rs, taken.rs, again.rs, renames.rs, renames/windows.rs, receive.rs, sync/windows.rs, win32.rs, and the import lines of the users of listing.rs

### 175. The measuring program names cases that it no longer runs

- State: fixed. As written in the program; the issue #205 is not edited, its new text stands in the last message.
- Review id: `ops-copy-11`
- Why: confirmed. Between SSDs a file is unbuffered only from 256 MiB (`SSD_UNBUFFERED_FROM`, ops/volumes.rs 190) and two run at once, so "unbuffered, one at a time" with files of 32 to 128 MiB is neither. Automatic uses as many workers as the PC has processors, not 16. The temporary name (D10) is decided.
- Fix: name the cases by the setting that they pass, such as "Gozler copy, Automatic". Remove the case with a temporary name and the parameter `temporary`. Remove the case "unbuffered, one at a time", and write in issue #205, which still plans runs with it, that the 256 MiB limit replaced its question.
- Conditions: the old tables in docs/BENCHMARKS.md stay. `--resume` keeps its three rows.
- Files: gozler-fileops/examples/measure.rs

### 176. A function that counts a folder's size has no caller

- State: fixed
- Review id: `ops-sync-4`
- Why: `git grep -w` over all crates finds `measure` and `Measured` of survey.rs only there and in the export of lib.rs. The `Measured` in at_once.rs, queue.rs and examples/measure.rs are other types.
- Fix: delete it with its imports (`list`, `LISTING_WORDS` where unused, `same_entry`, `is_folder`, `join`), its export and the sentence in the module comment. About 115 lines go.
  The challenge adds: about 115 lines, with the sentence in the module comment.
- Conditions: none.
- Files: ops/survey.rs, ops/lib.rs

### 177. A function for numbered names exists only for its own test

- State: fixed
- Review id: `ops-sync-6`
- Why: `is_numbered` (ops/names.rs 124-146) is `#[cfg(test)]`, and only three assertions of one test call it.
- Fix: delete the function, those three assertions and the `report` that they use. The rest of the test stays.
- Conditions: none.
- Files: ops/names.rs

### 178. The move has a branch for a merge that cannot happen

- State: fixed
- Review id: `ops-sync-7`
- Why: `classify` gives `Merge` only when a folder meets a folder, so the guard at ops/moves.rs 250 is always true.
- Fix: `Decision::Merge { .. } => self.merge(target, moved)`, and `Decision::Mismatch` alone in the next arm. Do it with ops-sync-1, which changes the same lines.
- Conditions: none.
- Files: ops/moves.rs

### 179. The comparison builds a full path for every file only to group by the first name

- State: fixed
- Review id: `ops-sync-8`
- Why: `Roots::totals` (ops/sync/windows.rs 940-958) calls `resolved.child(name)` for each entry of the source, one or more allocations for each file, for a map with a key for each top-level name.
- Fix: group in a `HashMap<&[u16], Total>` by the name slice, and make each `Identity` once at the end.
- Conditions: the result has the same keys. `proceed()` is still asked for each entry.
- Files: ops/sync/windows.rs

### 180. Two tests on drives start the same programs with their own code

- State: fixed. As written; `free_drives` gives all free letters, because fake_drives.rs needs two.
- Review id: `ops-sync-13`
- Why: the wait for "Ready", the thread that drains the output, the kill at the end and the options of robocopy and rsync stand in both files.
- Fix: put into tests/common/mod.rs the start of a FakeDrive process from its arguments with the `Drop`, `free_letter`, and `robocopy(from, to, option) -> Command` and `rsync(from, to, option) -> Command`. About 45 lines go.
  The challenge adds: into tests/common/mod.rs: the process of FakeDrive with its `Drop`, the free letter, and `robocopy` and `rsync`, which return a `Command`.
- Conditions: fake_drives.rs keeps its own `are_right` (it writes "quit") and puts the child in a job, so it needs the `Command`. real_drives.rs keeps its check of the exit code.
- Files: gozler-fileops/tests/common/mod.rs, fake_drives.rs, real_drives.rs

### 181. One fact or rule is written several times in the panel code

- State: fixed. focused_extension` now uses `Entry::extension` and treats an empty one as none, so Select by extension on a name such as `a.` shows the newest mask in place of `*.`.
- Review id: `ui-panel-10`
- Why: each pair was read side by side.
- Fix: as written, with two limits. `focused_extension` and `Entry::extension` differ for a name such as `a.` (none against an empty text), so join them only if Select by mask still shows the newest mask there (`app/main_window/panels.rs` 2505). Change `core/query.rs` 144, 277 and 307 to `same_folder` together.
- Conditions: no saved or shown format changes.
- Files: `core/panel.rs`, `core/panel/selecting.rs`, `core/query.rs`

### 182. Code that cancels a panel's row calculation can never run

- State: fixed. As written; the call to Folders::cancel_read in that arm went too.
- Review id: `ui-panel-11`
- Why: `cancel_list_work` returns before `cancel_awaited` for `Listing`. `main_waiting` gives `Listing` only while Commander mode is entered, and `cancel_main_waiting` then calls `cancel_reveal`. Settings never gets `Listing`.
- Fix: remove `PanelWork::cancel` and make the arm do nothing, as `Awaited::Command` does. About 5 lines go, and that wrong state becomes impossible.
- Conditions: `Panels::cancel_read` stays the owner of cancelling a listing.
- Files: `app/work.rs`, `app/work/panels.rs`

### 183. The read of Windows' app mode has a time limit that nothing applies

- State: fixed
- Review id: `app-work-11`
- Why: `tick` (280) and `take_retired` (294) in `app/work/settings.rs` leave out `app_mode`, and `close` has it. Moved from small to cleanup: the call is a registry read, so nobody meets it.
- Fix: add `app_mode` to both. The sentence in `docs/plans/maintainability.md` that no call is missing is then true again, so it needs no edit.
- Conditions: none.
- Files: `app/work/settings.rs`

### 184. Some dialogs that fail to open leave no line in the log

- State: fixed. the four dialogs, five calls, use `MainWindow::open_dialog`, now visible in `app`; after an Apply that changed the language, the service report's captions follow the new language, as its text already did
- Review id: `app-work-12`
- Why: true, but Windows practically never fails to create these dialogs, so the gain is less code and not a cure. The finding's fix does not fit two of its three dialogs: Transfer and Unlock build their own captions, and both already log.
- Fix: these call `MainWindow::open_dialog`, which builds the same captions: `synchronize.rs` 94, `multi_rename.rs` 193, 1627 and 1635, `app/settings.rs` 2458. Leave Transfer, Unlock and the failure dialog in `app/file_operations.rs` as they are.
- Conditions: the owner window stays the dialog that opens the other one.
- Files: `app/main_window/synchronize.rs`, `app/main_window/multi_rename.rs`, `app/settings.rs`, `app/main_window.rs` (visibility)

### 185. The compare window builds its rows with the same loop twice

- State: fixed. render_rows` takes four parameters: the caller adds the count of differences to the view
- Review id: `app-work-13`
- Why: `hex_view` and `realign` in `app/work/compare.rs` were read side by side. They differ only in the two texts, the marks and the read error.
- Fix: one `render_rows(shown, differences, options, cancel, row)`, where `row` gives the two texts and the marks of a `Shown::Row`, or an error. `realign` passes a closure that cannot fail.
- Conditions: hex reads rows in order, a cancel gives `None`, and the first row always stays.
- Files: `app/work/compare.rs`

### 186. The text of a Windows error is built in the same way eleven times

- State: fixed. named `win::code_text`; also used by `report_new_folder` in main_window.rs, `failed_text` in multi_rename.rs and `reason` in win/folder.rs
- Review id: `app-work-14`
- Why: true, and the finding misses two places: `app/main_window/multi_rename.rs` 1180 and 1336.
- Fix: one `win::code_text(code: u32) -> String` beside `win::error_text`; the callers pass it as the function.
  The challenge adds: with those two.
- Conditions: the texts stay the same.
- Files: `win/mod.rs`, and the callers that the finding names, with `multi_rename.rs`

### 187. Two small pieces of code are repeated inside one file

- State: fixed
- Review id: `app-work-15`
- Why: the five lookups in `app/work/lists.rs` and the two finishers in `app/work/drops.rs` are the same.
- Fix: a private `slot(&mut self, list)` in `lists.rs`, and a `finisher(waker)` in `drops.rs`, as `paste.rs` has.
  The challenge adds: Do the part in `drops.rs` with app-work-1, which rewrites those lines.
- Conditions: as written.
- Files: `app/work/lists.rs`, `app/work/drops.rs`

### 188. A search asks for sizes and dates only when the output shows them

- State: fixed. As written; the corpus test that sums row sizes now asks for `-size`.
- Review id: `cli-proto-8`
- Why: `escompat/request.rs` 28-30 always asks for `Size` and `DateModified`. `table.rs` reads them only for their columns, and the "unknown" flag comes from the volumes (`rows.rs` 1466). DESIGN.md 373 says that item fields travel only when the request asks. Up to 16 bytes for each row go for nothing.
- Fix: ask for both by the rule of `DateCreated`: the column, or JSON. Update the comment and the request corpora.
- Conditions: CSV, TSV, TXT and JSON output do not change. Sorting does not depend on the wants.
- Files: `gozler-core/src/escompat/request.rs`, the corpora

### 189. Code for services that Gozler already refuses goes away

- State: fixed. As written; the status test row of a failed volume now reads "0 B" for index memory, because a fixture without memory can no longer exist.
- Review id: `cli-proto-9`
- Why: the client accepts only protocol 22. The commit that began 22 (9f557f8d) already had these fields, and the daemon always sends `memory: Some` and `include: Some` (`server.rs` 1200, 1225). `Want::Writes` and the rename to `--writes` came in one commit (174bfbe9), so no daemon has the rename without the want.
- Fix: `DaemonStatus::include` becomes `IndexSettings`, and `VolumeStatus::memory` becomes `VolumeMemory`. Remove `#[serde(default)]` from them and from `process_working_set`, `process_private_bytes`, `left_out`, `journal_max_bytes`, `placeholders_created`, `delete_of_unknown`, `stale_slots` and `link_reconciles_dropped`. Remove the branch in `gozler-fileops/src/totals.rs` 113-118, the rename in `skip_want` (`proto/decode.rs` 156-168) with its comments, and `part == "--writes"` in `gozler-ui/src/core/results.rs` 1399.
- Conditions: keep `Option` on each field added within 22: `index_pages`, `ntfs_memory`, `orphans`, `unread_links`, `writes`, `VolumeMemory::writes` and `repeats`, `QueryTotals::files` and `folders`. `journal_max_bytes` stays an `Option`, because a volume can have no journal. The window's own `Settings::include` stays an `Option`. `--status --json` prints the same.
- Files: `gozler-core/src/proto/{types,decode}.rs`, `gozler-fileops/src/totals.rs`, `gozler-ui/src/core/results.rs`, the daemon, and fixtures in cli, core, fileops, daemon and ui

### 190. Four small unused or repeated parts of the search protocol go away

- State: fixed. As written; `ResultsPage::new` lost `generation` too.
- Review id: `cli-proto-11`
- Why: each part checked: `JsonResults::sums` is never set; `generation` is 0 in both production calls; `encode_request` and `encode_response_frame` copy a second buffer; `QueryStart` is built twice (`main.rs` 159-164, 208-213).
- Fix: remove `sums`. Remove the parameter `generation` and write 0 in `in_buffer`. Write the JSON between `begin_frame` and `end_frame`. One `query_start()` in `main.rs`.
- Conditions: the bytes on the pipe and the `--json` output stay the same. The wire field and JSON field `generation` stay (`types.rs` 792).
- Files: `gozler-core/src/output/results.rs`, `gozler-core/src/proto/{binary,frame}.rs`, `gozler-cli/src/main.rs`

### 191. The help writer holds its output, color and width in one place

- State: fixed. As written; `pub(crate) wrap` became `escompat::Writer` with `wrap`.
- Review id: `cli-proto-12`
- Why: `wrap` and `wrap_usage` take six parameters, and about 15 calls pass the same `color, line_width`. AGENTS.md allows four. `overview.rs` already has the pattern (`Overview`).
- Fix: a `Writer { text, color, line_width }` in `help.rs`, with `wrap`, `wrap_usage` and the `render…` functions as methods. `output/status.rs` 38 makes a plain writer.
- Conditions: the text stays the same byte for byte, except the two corrections of cli-proto-4.
- Files: `gozler-core/src/escompat/help.rs`, `gozler-core/src/output/status.rs`

### 192. The Windows dialogs and program starts share one piece of code

- State: fixed. execute takes four parameters: a small enum Start holds the folder and decides mask and window
- Review id: `win-shell-9`
- Why: the four lines from `GetResult` to `CoTaskMemFree` stand three times, `SetFolder` twice, and `execute` has seven parameters, of which `owner` is always the default.
- Fix: private helpers `chosen_path(&dialog)` and `start_at(&dialog, folder)`. `execute` loses `owner`. One wrapper gives the ordinary callers the common mask and `SW_SHOWNORMAL`. Do it with win-shell-1 and 4, which change the same lines.
- Conditions: copy the text, free it, then test it. `start_as_administrator` keeps its own mask and `SW_HIDE`.
- Files: `gozler-ui/src/win/shell.rs`

### 193. Three small pieces of the Windows layer exist once instead of twice

- State: fixed. as written; `os_error` is private to `win`, and `error_text` now builds on the new `code_text
- Review id: `win-shell-10`
- Why: `CompletionSender` (17 equal lines), the list tooltip and the error conversion are real copies. `widen` and `heighten` are not: each handles one axis and reads well, and one function for both would need an axis in every line.
- Fix: one generic `CompletionSender<T>` beside `OpenWaker` in `win/wake.rs`. `win/dialog.rs` 525-544 uses `notify::InfoTip`. `os_error` moves from `win/accounts.rs` 35 to `win/mod.rs` beside `error_text`, and `win/folder.rs` 259, 302, 324 and `win/shell.rs` 970 use it. Leave `widen` and `heighten`.
- Conditions: type aliases keep `clipboard::CompletionSender` and `drop_target::CompletionSender` for `app/work/{paste,drops}.rs`.
- Files: `gozler-ui/src/win/{wake,dialog,accounts,mod,folder,shell}.rs`, `gozler-ui/src/win/{clipboard,drop_target}/work.rs`

### 194. Every private window message has its own number

- State: fixed. the numbers stand in win/wake.rs; the modules that owned a message re-export it, so callers did not change
- Review id: `win-shell-11`
- Why: `CHAR` (`win/window.rs` 509) and `CAPTURED` (`win/shortcut.rs` 303) are both `WAKE + 7`. It does no harm today, because they go to different windows.
- Fix: declare all of them in one list in `win/wake.rs`, with their doc comments. `CAPTURED` becomes `WAKE + 16`, the first free number.
- Conditions: no saved data or other program reads the numbers.
- Files: `gozler-ui/src/win/{wake,window,tray,file_operations,dialog,shortcut,viewer,present,compare}.rs`

### 195. Reading a link's target is safe for every kind of open file

- State: fixed. As written; `control` is now an `unsafe fn`, because it takes raw pointers.
- Review id: `winfs-2`
- Why: true, but no caller is wrong today, so it is cleanup and not small. `Entry::reparse_point` sends a control code without waiting, and an entry from `nt_open` is asynchronous. Both callers (`gozler-fileops/src/copy.rs` 2631, `gozler-ui/src/win/folder.rs` 287) use synchronous entries.
- Fix: move `control` from `ring.rs` (208-257) to `ioctl.rs`. `reparse_data` (`file_id.rs` 325-339) calls it.
- Conditions: `ERROR_NOT_A_REPARSE_POINT` still gives `Ok(None)`; test `error.code`.
- Files: `gozler-winfs/src/{ring,ioctl,file_id}.rs`

### 196. The folder watch loses a stop function that nobody calls

- State: fixed
- Review id: `winfs-5`
- Why: `WatchRelease` and `releaser` appear only in `watch.rs` and in the export at `lib.rs` 178.
- Fix: delete `WatchRelease`, `releaser` and `Shared`. `FolderWatch` owns its handle directly, `handle_value` returns `isize`, and the "(released)" errors and the locks go. Correct the module comment, and remove the `let … else` in `gozler-ui/src/win/folder/work.rs` 82.
- Conditions: `Drop` cancels the read, waits for it, and only then frees the handle and the buffer.
- Files: `gozler-winfs/src/{watch,lib}.rs`, `gozler-ui/src/win/folder/work.rs`

### 197. Names in folder notifications are read by the one function that reads names

- State: fixed. As written; the shared conversion is `parse::utf16_units`.
- Review id: `winfs-6`
- Why: `gozler-core/src/layout/notify.rs` 69-94 repeats the checks of `parse::read_name` (`parse.rs` 636-659).
- Fix: call `read_name` with the two field names, and share one small UTF-16 conversion with `listing.rs` 176-177.
- Conditions: the errors keep naming `FILE_NOTIFY_INFORMATION.FileNameLength` and `.FileName`. The tests with malformed input stay unchanged.
- Files: `gozler-core/src/layout/{notify,parse,listing}.rs`

### 198. Handles that the code closes by hand close themselves

- State: fixed. As written; `elevation::open_process_token` opens the token of any process, so programs.rs and pipe_client.rs close nothing by hand either.
- Review id: `winfs-7`
- Why: true, but no leak exists, and the whole list touches about 14 files, the copy path included. The gain is where a caller must remember to close.
- Fix: `elevation::open_current_process_token` returns `OwnedHandle`, and the manual closes in `elevation.rs` 43 and 73, `administrator.rs` 85, `cache.rs` 26 and `programs.rs` (`close_after`) go. `watch::Handle` and `cancel_io::ThreadIoHandle` become `OwnedHandle`. One `event()` makes the manual-reset event for `client_pipe.rs`, `watch.rs` and `ring.rs` 228 and 366. Leave `FileHandle`, `Entry`, `Port`, `Held` and `VolumeHandle`.
- Conditions: refuse `INVALID_HANDLE_VALUE` and null before `OwnedHandle` takes a handle. Keep the order in which `FolderWatch` waits and closes; do this after winfs-5.
- Files: `gozler-winfs/src/{elevation,administrator,cache,programs,watch,cancel_io,client_pipe,ring}.rs`

### 199. Repeated Windows calls go through one helper each

- State: fixed. As written; `info<T>` takes the class and the error's text from an unsafe trait `FileInfo` that only the five structures implement.
- Review id: `winfs-8`
- Why: the copies are real. The two readers of a listing page treat errors differently on purpose, so they stay apart.
- Fix: 1. A private `#[inline]` `info<T>(handle, class, context)` beside `Entry::set_info`, for the ten reads with `GetFileInformationByHandleEx`. It is an `unsafe fn` or bound by a private trait, so that it takes only structures for which any bytes are valid.
  2. One `nul(path)` in `util.rs` for the paths that get a final NUL.
  3. `pipe_client_user` uses `processes::open_process` and `caller::token_user`.
  4. One declaration of `NtQuerySystemInformation` for `holders.rs` and `pool.rs`.
  5. `Entry::file_system_name` uses `util::from_wide_nul`, `nt_open` uses `status_error`, and `locked.rs` uses the constants of `pages.rs`.
- Conditions: the same calls run as before, and none is added for a file. `gozler-daemon/src/server.rs` 354 still gets the bytes of the SID.
- Files: `gozler-winfs/src/{entry,file_id,ring,holders,pool,util,pipe_client,caller,processes,locked,administrator,copy,storage,watch}.rs`

### 200. The status bar measures texts for a layout that it then replaces

- State: fixed
- Review id: `ui-text-8`
- Why: the main window hands `layout.status` to `place_in_window` and `render` (`src/app/main_window.rs` 1225, 1261, 1917). Both go through `show_window_end` (`src/app/status_bar.rs` 564), whose `fit_groups` sets `groups`, `middle.x`, `middle.width` and `right` again. `min_width` (2200) reads `groups[0]`, `minimum_middle` and `end`, and `give_middle_the_rest` changes none of them. `panel_index` is read only as its argument. I left the `done` part to ui-fileops-core-5.
- Fix: remove `give_middle_the_rest` with its two calls, `StatusWidest::panel_index`, `StatusWidths::panel_index` and the block in `status_widest` (410-432). Inline `let edge = cancel.x` in `compute`. Correct two comments that say Commander mode has no left group (`compute_commander`, 1388, and `drop_view_group`): it shows the active panel's drive and free space; the layout only leaves it out of the smallest window width.
- Conditions: `drop_view_group` stays, and the smallest window width does not change. The struct in the test helper `right_room` loses the field. `WIDEST_VERSION` stays while `fix_widest` uses it.
- Files: `src/core/layout.rs`, `src/core/captions/status.rs`, `src/core/captions/settings.rs`

### 201. The status bar's right margin is left out of one width and added back in others

- State: fixed. As written; the smallest window grows by 17 px only while neither the memory figures nor Show inspector show.
- Review id: `ui-text-9`
- Why: `compute` (2102) stores `end` = 0 when neither memory nor Show inspector shows, against the field's own comment. `fit_groups` and `give_middle_the_rest` add the margin back through `followed()`, and `min_width` does not, so the smallest window is 17 px (at 100 %) short of its own sum in that case.
- Fix: in `compute`, store `end.width - right_end.unwrap_or(inner(end))` for the window. Remove `followed` and both branches (about 12 lines).
  The challenge adds: `end: window_end.map_or(Px(0), |end| end.width - right_end.unwrap_or(inner(end)))`, `fit_groups` uses `self.end`, and `followed` goes. Do it with ui-text-8, which removes the other branch.
- Conditions: only the main window calls `fit_groups`, so the Settings dialog, which has no window end, is not affected.
- Files: `src/core/layout.rs`

### 202. A click on the status bar compares two translated sentences to find the update notice

- State: fixed
- Review id: `ui-text-10`
- Why: true: `shows_update` (858) words the update again and compares it with `index_status`. But an enum with nine cases and a function that words it adds more code than it removes. The update is the last choice in both branches of `index_status`, so one split is enough.
- Fix: rename the body of `index_status` without its two update parts to `service_status(model) -> Option<String>`. Then `index_status` is `service_status(model)`, or else the text of `newer_release()`, or else empty; and `shows_update` is `service_status(model).is_none() && model.newer_release().is_some()`. In the same function replace the `find` and the six-arm `match` with a `find_map` that gives the volume and its key for Offline and Failed, which removes the `unreachable!`.
- Conditions: the order of the messages is DESIGN.md's and stays: failure, skipped parts, volume, time limit, writes, sizes and dates, then the update.
- Files: `src/core/captions/status.rs`

### 203. Unused captions, icons and ids, and one dialog template that exists twice

- State: fixed
- Review id: `ui-text-11`
- Why: `git grep` finds no use of `file_operations.hide` beside its icon row, of `IDC_STATUS_ACTIVITY`, or of `ChromeMaximize` and `ChromeRestore` beside the icon table. The two templates are equal line by line. The finding asks for a `DialogCaptions` function for the title, but the one caller (`src/app/main_window/panels.rs` 2518) already replaces the title of both dialogs with `command_title`, so neither table's title ever shows.
- Fix: remove the three unused things. Remove `IDD_UNSELECT_FILES`, `DialogId::UnselectFiles` with its table and its arm in `shares_keys_with`, and `select_files.unselect_title` from the four catalogues. The caller always opens `DialogId::SelectFiles`, and its `match` on `rule.change` goes.
- Conditions: the title still names the command, such as "Select only folders".
- Files: `resources/gozler-ui.rc`, `resources/ids.h`, four catalogues, `src/core/captions.rs`, `src/core/glyph.rs`, `src/app/main_window/panels.rs`

### 204. The rule for the widest size text is written three times

- State: fixed. As written; `StatusLayout::fit_groups` also lost its `dpi` parameter, which nothing read any more.
- Review id: `ui-text-12`
- Why: the same expression stands in `src/core/captions.rs` 1093 and `src/core/captions/status.rs` 133 and 366.
- Fix: one function beside `text::bytes` that takes the range of units and gives the sample byte counts; the three places call it with 2..=5, 2..=3 and 1..=4. The 1,023 bytes stay with their caller.
- Conditions: the same samples, so no width changes.
- Files: `src/core/text.rs`, `src/core/captions.rs`, `src/core/captions/status.rs`

### 205. Two small leftovers in the inspector layout and the shortcut messages

- State: fixed
- Review id: `ui-text-13`
- Why: of the six items, two are worth a change. Left out: the About text, because the owner ruled that the slogan stays (memory `settled-rulings`); `newest_total_commander`, because `find` saves two lines and breaks a test whose rows are not in order; `age_beside`, which names what the inspector asks for; and `all_drives`, two short tests in one `impl`. `let edge` is in ui-text-8.
- Fix: in `InspectorLayout`, remove `button_line`: line 1074 calls `row_top`, and `min_height` adds `row_top` and `row_height` of the last row. In `Refusal::message` (`src/core/shortcuts.rs` 156), the Control and Typing cases use `strings.text`, and the key is worded only for Mode, because the other two texts have no `{0}`.
- Conditions: none.
- Files: `src/core/layout.rs`, `src/core/shortcuts.rs`

### 206. Multi-Rename keeps two lists that must agree and repairs them in many places

- State: fixed. The type is `core::multi_rename::List`; it also owns the sort order and Next step, because both read the rows with their outcomes.
- Review id: `app-tools-11`
- Why: true. About seven checks of the length and four `retain` with a mask exist only for this. Findings 1, 3, 4 and 6 all touch those lines, so the owner type pays for itself now.
- Fix: one type in `core::multi_rename` that owns `Arc<Vec<Row>>` and the outcomes, which are empty or as long as the rows, with `reorder`, `move_row` and `keep`. Do it first, then 1, 3, 4 and 6 on top of it.
- Conditions: the naming task still shares the rows through the `Arc` and copies nothing at the press.
- Files: `core/multi_rename.rs`, `app/main_window/multi_rename.rs`

### 207. The Viewer and the compare window each hold a copy of two window rules

- State: fixed. placement` is in app/viewer.rs and `ask_query` in app/dialogs.rs.
- Review id: `app-tools-19`
- Why: true. `placement` (`app/viewer.rs` 203, `app/compare.rs` 282) is the same function twice; `ask_query` differs only in the constructor.
- Fix: one free function for each. The rest stays apart, because the two states differ.
- Conditions: each kind of window steps from the last one of its own kind.
- Files: `app/viewer.rs`, `app/compare.rs`, `app/dialogs.rs`

### 208. The status bar writes its parts two or three times for each update

- State: fixed. As written; `work_width`, which only carried a value between the two calls, is gone too.
- Review id: `app-tools-24`
- Why: true. `render` (285) calls `show_window_end` twice, the first time with the old `split`, and `MainWindow::layout` (`app/main_window.rs` 1917) adds a third.
- Fix: one function that computes the layout and the text forms, and one that writes the parts when `split` is known. Remove `place_in_window`.
- Conditions: held widths are fitted once for each render. The dialog's bar keeps `place`. Do it after app-tools-23, which adds areas to the same code.
- Files: `app/status_bar.rs`, `app/main_window.rs`

### 209. Some code and two texts of the status bar have no effect

- State: fixed
- Review id: `app-tools-25`
- Why: true. `Work::show` replaces the caption before the bar shows; `file_operations.progress_current` has no reader; `part_tips` is always `Some`.
- Fix: remove both functions, the field `status_progress`, its line in `MainWindow::apply_text` and the two texts in the four language files. Make `part_tips` a plain `Tooltip`. About 30 lines go.
  The challenge adds: Also remove `file_operations.progress_total` in the four language files, whose only reader goes.
- Conditions: the progress bar keeps the job's text as its name for a screen reader.
- Files: `app/status_bar.rs`, `app/status_bar/work.rs`, `app/main_window.rs`, `core/captions.rs`, `resources/{en,es,nl,tr}.json`

### 210. The status bar measures texts that no layout uses

- State: fixed
- Review id: `ui-fileops-core-5`
- Why: true. `StatusWidths::done` is read only at `core/layout.rs` 2053, when `window_end` is `None`; that is only the Settings dialog, which gives an empty list.
- Fix: delete `done` in both types, the ended halves of the two functions and the branch at 2053. About 80 lines go.
- Conditions: the widths of both bars stay the same. Do it before ui-fileops-core-6.
- Files: `core/captions/status.rs`, `core/captions/settings.rs`, `core/file_operations.rs`, `core/layout.rs`

### 211. The status bar has a state and texts that only tests reach

- State: fixed. Also removed `operation_title` and the "Comparing" branch of `running_line`, which nothing reaches any more.
- Review id: `ui-fileops-core-6`
- Why: true. `status` gets the same snapshot that `accept` has just marked (`core/operations/following.rs` 238-253), so each ended operation is in `reported`, and `StatusOperation::Ended` is never built outside tests. `operation_status` returns nothing for a running or waiting transfer.
- Fix: drop `Ended`, the `reported` parameter's use for it, and `ended_line`; the tests build `Summary` from `Completion::of`. Measure only Delete and NewFolder in `status_widest`. `can_cancel` becomes `Pending { .. } | Running { .. }`.
- Conditions: a transfer whose index answer fell short still shows its line, through `Summary`. `status_widest` also sets the main window's minimum width: compare it before and after in each language, because the running Copy and Move lines leave the measurement (it is capped at 220 px at 96 DPI). `doing_line` stays for `page::headline`.
- Files: `core/file_operations.rs`, `core/operations.rs`, `core/captions/status.rs`, `core/model.rs` (tests)

### 212. A failed new folder opens a dialog with a sortable list of one row

- State: fixed. One message box with one text, so the background pass that prepared the report is gone too, with `Reporting`, `PreparedFailure` and the dialog template; the text is the new key `message.new_folder_failed`.
- Review id: `ui-fileops-core-7`
- Why: true. Only `Request::NewFolder` pushes `OperationDialog::Report` (`core/operations.rs` 303). It lists one entry or is refused, and it is never saved, so no restart brings another case.
- Fix: one message box with the name of the folder and Windows' reason, as `show_failure` does now for a refusal. `Orders`, `Order`, `reason_texts`, `no_room_text`, `FailureDialog`, its template, `DialogId::FileOperationsFailed`, its captions and the two tests go.
- Conditions: the text is still made off the window's thread or from one error code only. The report is released after the box closes. Change DESIGN.md 2282, and also 1907, which still says that a copy to a refused path opens this dialog; it is listed on the page.
- Files: `core/file_operations.rs`, `app/file_operations.rs`, `core/operations/following.rs`, `core/captions.rs`, `resources/gozler-ui.rc`, `resources/ids.h`, `docs/DESIGN.md`

### 213. Small rules of the file operations exist two or three times

- State: fixed. ACCESS_DENIED` lives in `core::unlock` beside the other codes, and `gozler_fileops::parent_of` is now public instead of copied.
- Review id: `ui-fileops-core-8`
- Why: true, and `ACCESS_DENIED` stands in a third place, `app/work/unlock/free.rs` 34. ops-queue-8 covers other helpers of the engine, so nothing overlaps.
- Fix: make the engine's `parent_of` public and use it. One `text_of`. One `ACCESS_DENIED` in `core` for the three places. `Caption::menu` returns `Vec<QueueAction>` and `menu_nodes` takes a slice. Leave `file_operations::is_transfer`: it stands beside `is_delete`, and about 15 calls would change for one line.
- Conditions: do not use `gozler_core::winpath::parent_of`, which treats roots differently.
- Files: `crates/gozler-fileops/src/operation.rs`, `crates/gozler-fileops/src/lib.rs`, `core/file_operations.rs`, `core/unlock.rs`, `app/work/unlock/free.rs`, `core/status_transfer.rs`, `app/main_window.rs`

### 214. A retry's reason is recognized by comparing the key of a text

- State: fixed
- Review id: `ui-fileops-core-9`
- Why: partly true. `INTERRUPTED` and `NEVER` are constants that both sides use, so a rename changes both. Only `"operations_page.try_unknown"` is written twice, in `refusal` and in `never`. New enums and two functions for that are more to own, not less.
- Fix: one constant `UNKNOWN` beside `NEVER`, used in `refusal` and in `never`.
- Conditions: no text changes.
- Files: `core/file_operations/retries.rs`

### 215. Copy and Select all find the focused text box through one function

- State: fixed. as written; `focused_value` went into `focused_edit`, its last user
- Review id: `app-main-6`
- Why: `run_command` 2198-2268 repeats the control for each `Focus` twice, and every Copy arm repeats `cancel_copy` and `copy_text`.
- Fix: `focused_edit(&self, focus: Focus, active: Side) -> Option<Edit>` beside `focus_of`, with one arm for each text focus. Copy: with an edit, `cancel_copy`, then `copy_text(edit.selected_text())`. Select all: `edit.select_all()`. The list focuses keep their code.
- Conditions: `Focus::Value` and `Focus::PageFind` can lose their control before the command runs. Copy must then do nothing, as now, and never fall through to copying files. So keep the `match focus` that separates the text focuses from the list focuses, and ask `focused_edit` only in the text arm. `Focus::NameBox` stays with the lists. A copy with nothing selected still cancels a copy that waits.
- Files: `app/main_window.rs`

### 216. Unused arguments and repeated expressions in the main window go away

- State: fixed. hwnd` left out of `open_settings`, `run_as_administrator`, `update_tray`, `transfer`, `copy_to_folder` and `delete_selected`; the rest as written, with `win::code_text
- Review id: `app-main-7`
- Why: each item checked. `Hwnd::set_text` (`win/mod.rs` 95) already returns when the text is equal, so `show_text` (`panels.rs` 318) reads it twice and its comment is wrong. `State { .. operations_ready .. }` is built at six places. The error text from a code is written in `page.rs`, `transfer.rs`, `unlock.rs`, `failures.rs`, `retry.rs`, `synchronize.rs`, `multi_rename.rs` (twice), `main_window.rs` (twice) and `app/work/operations.rs`.
- Fix: remove the arguments, `show_text` and the aliases; use `self`; add `win::error_code_text(code: u32)` beside `error_text`; add `MainWindow::state(&self, model, focus, list)`. About 80 lines go, and `operations_ready` has one source.
  The challenge adds: Put `error_code_text(code: u32)` beside `win::error_text` and use it at all these places. This item also covers the two `_hwnd` parameters of `app/main_window/settings.rs` that app-settings-10 names.
- Conditions: only signatures inside `app/` change.
- Files: `app/main_window.rs`, `app/main_window/{panels,tray,settings,filters,inspector,search,key_bar,failures,retry,synchronize,multi_rename,transfer,unlock}.rs`, `app/file_operations/page.rs`, `app/work/operations.rs`, `win/mod.rs`

### 217. The main window knows its own handle instead of asking a list for its parent

- State: fixed
- Review id: `app-main-8`
- Why: 25 calls of `.hwnd().parent()` mean "this window". Inside the filter pane the same call gives the pane, so a reader must check each one.
- Fix: `hwnd: Hwnd` in `Created`, set in `on_create`, and `MainWindow::hwnd(&self)`; replace the 25 calls. Do not change functions that already receive `hwnd`.
- Conditions: none; `Created` lives as long as the controls' handles.
- Files: `app/main_window.rs`, `app/main_window/{drops,panels,selection,tabs}.rs`

### 218. F3 reads the list's focused row before it borrows the model

- State: fixed
- Review id: `app-main-9`
- Why: `view` (`main_window.rs` 4313) sends `LVM_GETNEXTITEM` inside the block that borrows the model, which window rule 1 forbids. It is harmless today; the fix is two lines.
- Fix: before the block, `let row = (list == List::Search && !focused_only).then(|| self.controls().search.list.focused()).flatten();`, and use `row` in the match arm.
- Conditions: none.
- Files: `app/main_window.rs`

### 219. The refusal of a Show shortcut is written once instead of three times

- State: fixed
- Review id: `app-settings-8`
- Why: the three blocks are equal (`app/settings.rs` 1409, 2546, 2575). The finding also removes `shortcut_control`, but line 761 uses it too, and its `match` is complete where a search in `SHOW_SHORTCUTS` can fail.
- Fix: add `refuse_shortcut(&self, dialog, &error)`, which builds the message and calls `refuse`, and call it at the three places. Keep `shortcut_control`.
- Conditions: the first caller still calls `update_apply` afterwards.
- Files: `app/settings.rs`

### 220. Which drives have labels is decided in one place

- State: fixed. both functions share one helper labelled_prefixes, which reads mounted_drives
- Review id: `app-settings-9`
- Why: `volume_labels` (364) and `accept_labels` (390) each repeat the chain that `core::include::mounted_drives` owns.
- Fix: make `mounted_drives` `pub(crate)`, and let both take the prefixes from it.
- Conditions: the same order, and an empty list without a status.
- Files: `core/include.rs`, `app/main_window/settings.rs`

### 221. Repeated small code in the dialogs goes away

- State: fixed. the focus and the balloon are one function `dialogs::point_at`, which moves the focus also without a balloon; the wildcard is in eleven dialogs, those of settings.rs and indexed_folders.rs included
- Review id: `app-settings-10`
- Why: each item checked. `wear.rs` already ends its `match` with a wildcard, and the lists in the 8 dialogs protect nothing.
- Fix: drop the parameters, call `set_ok_enabled`, give `Balloon` one method that focuses and shows, use the named ID, and use `_ => false` in the dialogs that ignore the rest. About 150 lines go, most of them from the last item.
  The challenge adds: The two unused `_hwnd` belong to app-main-7; do them once.
- Conditions: guard arms stay above the wildcard. In `SettingsDialog::refuse` the focus moves also when there is no balloon, so the new `Balloon` method must not take that away: keep `control.focus()` outside it, or let the dialogs call a helper that takes `Option<&Balloon>`.
- Files: `app/dialogs.rs`, `app/settings.rs`, `app/main_window/wear.rs`, `app/indexed_folders.rs`, `win/controls.rs`

### 222. A second rule for "the same rows" in the tables goes away

- State: fixed
- Review id: `win-controls-7`
- Why: `update_rows` (`win/controls.rs` 2136) has one caller, `app/settings.rs` 1522, which calls it only for lists of equal length with the same commands.
- Fix: delete `update_rows`, make `change_rows` `pub(crate)`, and call it from `settings.rs`.
  The challenge adds: delete it, and make `change_rows` `pub(crate)` with a doc comment that the caller knows the rows are the same ones.
- Conditions: `move_rows` stays.
- Files: `win/controls.rs`, `app/settings.rs`

### 223. The lists ask Windows for a row's place in one function instead of seven

- State: fixed. as written; the one question for the label part of a row (LVIR_LABEL) keeps its own call, because it asks for another rectangle
- Review id: `win-controls-8`
- Why: the same `LVM_GETITEMRECT` block stands five times in `list_view.rs`, once in `check_list.rs` and once in `controls.rs`; the hit test stands twice.
- Fix: one private `ListView::row_rect(row) -> Option<RECT>`, used by all of these; `drag_scroll_edge` and `show_row_at` call `row_places`; one hit-test helper that returns the row and its flags. `CheckList` calls `ListView(self.hwnd())` for its four methods, as `CellList` already does for others.
  The challenge adds: `ListView::set_state` becomes `pub(super)`, and `CheckList` uses it.
- Conditions: `CheckList::select` must not call `select_only`, which clears first and sends more notices; it sets the state of its one row, as now. `IconList::row_size` gives height 0 for an empty list; keep that with `unwrap_or_default`. `row_places` still refuses a height of 0.
- Files: `win/controls/list_view.rs`, `win/controls/check_list.rs`, `win/controls.rs`

### 224. Filling a list and checking a button are written once each

- State: fixed. the helper is split in same_texts and fill_items, as the condition allows
- Review id: `win-controls-9`
- Why: the three `set_items` bodies and the two pairs of check methods are equal line for line, and nobody uses the result of `send_image`.
- Fix: one `fill_items` beside `item_texts`, which takes the reset and add messages and says whether it changed the list; free functions for the check state; one `SS_RIGHT` at the top of the file; no result from `send_image`.
- Conditions: `ComboBox::set_items` reads its text before the reset and sets it again, only when the items change. So the helper is split in "has these items" and "fill", or it gets the box's text back from its caller around the call.
- Files: `win/controls.rs`, `win/present.rs`

## Tests and documents

### 225. Two tests watch nothing that another test does not

- State: fixed
- Review id: `core-index-5`
- Why: the property tests of the index cover both. Nothing else names the file.
- Fix: delete `model_names_are_path_unique` (core/index/tests.rs 1774) and `crates/gozler-core/tests/interned_names.rs`.
- Conditions: none
- Files: the two named

Uncertain (root removed by a corrupt record): dropped. No healthy volume writes that record.

### 226. Four texts describe a text request that the service no longer reads

- State: fixed
- Review id: `core-rows-14`
- Why: `parse_query*` occurs in gozler-daemon only in tests, an example and the demo query (main.rs 367).
- Fix: correct parse.rs 1302-1305 and the test comments at about 3282 and 3751, dates.rs 14-17, DESIGN.md 282.
- Conditions: text only
- Files: core/query/parse.rs, core/query/dates.rs, docs/DESIGN.md

### 227. Texts say that `＼` counts as `\` in a search, which it does not

- State: fixed
- Review id: `core-rows-15`
- Why: same as core-engine-6; this is the one verdict and fix for both. `decompose_for_search` (core/fold.rs 165-185) keeps `＼`.
- Fix: correct DESIGN.md "Match path" (about line 260), the comment at engine.rs 4578-4580 and the proptest doc at 8315-8324. Keep the `memchr` guard and give its true reason: a stored name can hold a `\` that was written past Windows, as query/tree.rs says. In the proptest's name pattern use `\\` in place of `＼`, so it reaches the guard again.
- Conditions: no change of behavior
- Files: docs/DESIGN.md, core/query/engine.rs

### 228. A test of the empty query checks nothing that a user would see

- State: fixed. as written; the test is renamed an_empty_query_matches_every_entry
- Review id: `core-rows-16`
- Why: it now checks only `is_text_empty`, which escompat/help.rs 1113 still uses.
- Fix: in `empty_query_has_no_text_constraints` (parse.rs 3684) assert that `q("")` and `q("   ")` have no clauses.
- Conditions: `is_text_empty` stays.
- Files: core/query/parse.rs

Uncertain, settled by reading:
- A shared type for `VolumeReader` and `PlaceReader`: dropped. They differ, and nothing shows a gain.
- `scope::mount_len` ignores only ASCII case: dropped. A folder mount typed in another case (`C:\MÜLL` for `C:\Müll`) goes to the drive that holds it, where the mount is a folder link that the index finds with full case folding, and the link's target, a volume GUID path, names the mounted volume (`folder_links` in daemon/server.rs; its test `links_use_indexed_target_case_and_scopes_enter_primary_folder_mounts`).

### 229. A comment says that a copy filter reads wildcards as a search does; accents differ

- State: fixed
- Review id: `core-engine-10`
- Why: `NameMask::fold` ignores case and keeps accents; a search drops them.
- Fix: say so in the module comment of core/query/mask.rs (lines 6-8).
- Conditions: text only
- Files: core/query/mask.rs

### 230. Five small tests repeat what stronger tests check

- State: fixed. as written, five tests deleted
- Review id: `core-engine-11`
- Why: five of the six are covered. `sort_path_orders_by_parent_then_name` (6049) is the only one found that covers entries of the root sorting before deeper folders; `path_order_is_parent_folder_then_name` has none.
- Fix: delete `case_insensitive_substring_over_names`, `multi_term_and`, `wildcard_whole_name`, `path_term_matches_full_path` and `limit_cuts_the_page_but_total_is_full_count`. Keep `sort_path_orders_by_parent_then_name`.
- Conditions: none
- Files: core/query/engine.rs

Uncertain (`!child:x`): dropped. DESIGN says that `!child:text` is the complement.

### 231. Texts and a log error say that a large journal lets a restart skip reading the drive

- State: fixed. as written, text only
- Review id: `daemon-11`
- Why: DESIGN "Index coherence" says that every start builds each index, and the crate stores no cursor. The false reason stands in more places than the finding names.
- Fix: give the reason that holds: the journal must keep every change made while a build runs or while the tail is held up, else the volume is built again. Places: daemon/bootstrap.rs 31-36 (`JOURNAL_MAX_SIZE`), 814-833, 870-880 and the log text at 893; daemon/volume_state.rs 124-126; core/output/status.rs 101-102; core/proto/types.rs 1107-1109.
- Conditions: text only. The size rule stays, and the owner need not decide it: a slow ReFS build on a busy drive still needs a journal that does not wrap.
- Files: the four named

### 232. Four comments and a paragraph of DESIGN.md say what the code does not do

- State: fixed. Text only, four comments and the paragraph on renames in DESIGN.md.
- Review id: `ops-queue-9`
- Why: each sentence was compared with the code. `worker` refuses only a batch rename when the record cannot be saved. The window strikes a taken row through and keeps its text. A conflict of a synchronization is listed and the rest is done. `Progress::list` copies the list under its lock while a snapshot holds it. A rename and a move by rename hold no disk (`Plan::beside`).
- Fix: correct each sentence in its place.
  The challenge adds: one corrected sentence in each place.
- Conditions: text only. The copy of the list in `Progress::list` is one pointer for each failure, at most twice a second, so only its comment changes.
- Files: ops/queue.rs, ops/taken.rs, ops/lib.rs, ops/operation.rs, docs/DESIGN.md

### 233. DESIGN.md says that short copies get no mark, but the large-file engine marks all

- State: fixed
- Review id: `ops-copy-9`
- Why: true, and the first mark is needed. The ring sets the size rounded up to a sector, so a cut file without the mark would not have the size by which Continue knows it. The second mark in `finish_streams` is needed too, because writing the streams dates the file. So the code is right, and only the texts are wrong.
- Fix: in DESIGN.md (Copy, step 5, and about 3702) say that the Windows engine marks a file after one second and the ring at once, and why. Correct the comments at ops/copy/ring.rs about 479 and ops/copy/cut.rs 3-9 in the same way. No code changes.
- Conditions: the owner's row about small files (DESIGN.md 2797) stays, because the ring takes files from 4 MiB.
- Files: docs/DESIGN.md, ops/copy/ring.rs, ops/copy/cut.rs (comments)

### 234. No test watches that a merging move keeps the selected files

- State: fixed. One test with the four cases.
- Review id: `ops-sync-9`
- Why: `a_move_on_one_volume_renames_and_merges` is the only test of `merge`, and it has no source below its destination.
- Fix: one test with the four cases of ops-sync-1: one level; the destination through a junction; two levels; and another selected entry in the way that has not moved yet. Each asserts that both texts still exist and that the entry which stayed is listed.
- Conditions: the first case passes today, and the others fail without ops-sync-1.
- Files: ops/tests.rs

### 235. Two tests of a paused copy test only themselves

- State: fixed. As written; the new case stands at the end of the test that stays.
- Review id: `ops-sync-10`
- Why: both call `gozler_winfs::copy_file` and do the engine's work in the test's own code. Both also pass when nothing was paused. `a_paused_copy_waits_until_resumed_or_cancelled` drives the engine through pause, resume and cancel. The two write about 16 MiB to the SSD in each run.
- Fix: delete both. ops-copy-4 changes how a paused output is deleted, so add the case "another program took the name during the pause" to the test that stays, for the Windows engine: rename the output in `parked`, write another file at its name, cancel, and assert that the other file stays.
- Conditions: none outside the tests.
- Files: ops/tests.rs

### 236. The comments of three tests say what the tests do not do

- State: fixed
- Review id: `ops-sync-11`
- Why: all three were read. The first comment says the opposite of its test. The comment of `save` stands above another test. The branch for Skip has no case.
- Fix: write the first comment as the test's rule ("Without the saved file a copy still runs; only a batch rename needs it, for its temporary names"), move the second to `save`, and delete the branch (about 5 lines).
- Conditions: none.
- Files: ops/tests.rs

### 237. The test on a real drive does not notice a wrong file of the right number

- State: fixed
- Review id: `ops-sync-12`
- Why: the test asserts only `files_below(to) == FILES`, and its module comment promises more.
- Fix: compare the sorted relative paths with `files` through `files_in`, and for Missing also the bytes of the `chosen` files, all outside `timed`.
  The challenge adds: compare the sorted relative paths from `files_in` with `files`, and for Missing the bytes of the `chosen` files, outside `timed`.
- Conditions: the measured time stays the same.
- Files: gozler-fileops/tests/real_drives.rs

### 238. A test covers the bytes of a row's writes

- State: fixed. As written; `mixed_items_round_trip` now expects generation 0.
- Review id: `cli-proto-13`
- Why: every item of `mixed_items_round_trip` (`proto/binary.rs`) has `writes: None`. The encoder (372-376) and decoder (712-720) are two hand-written lists, and a difference would misread every later row.
- Fix: give one item `writes: Some(…)` with three distinct values, marks included.
- Conditions: none.
- Files: `gozler-core/src/proto/binary.rs`

### 239. Tests that repeat another test go away, and two useful ones stay

- State: fixed. As written; `sample_items` went too.
- Review id: `cli-proto-14`
- Why: checked one by one. Two tests on the finding's list watch a real failure. `response_status_round_trips_every_phase` covers nested tagged enums, where serde can refuse a value that compiles. `a_closed_reader_stops_output` (`failure.rs`) fails when the error is swallowed, and then gozler would keep reading pages for a closed reader.
- Fix: delete
  - `proto/frame.rs`: `one_byte_at_a_time`, `prefix_split_across_feeds`, `multiple_frames_in_one_feed`, `error_message_names_len_and_cap`;
  - `proto/types.rs`: `request_hello_round_trips`, `request_status_round_trips`, `response_hello_round_trips`, `response_error_round_trips_every_code`, `response_results_round_trips` with `sample_items` if nothing else uses it, and `absent_optional_fields_deserialize_to_none`;
  - `escompat/argv.rs`: `match_case_aliases`, `header_and_double_quote_suppression`, `combined_sort_switches`.
  Keep the two tests named above, and add `VolumePhase::Snapshot` to the first, so that "every phase" is true.
- Conditions: keep `frame_at_exact_cap_is_accepted`, `oversize_rejected_on_prefix_alone_and_sticky`, `many_frames_exercise_compaction`, `unknown_json_fields_are_ignored`, `request_helpers_round_trip`, `last_sort_switch_wins` and `everything_the_help_lists_parses`. They cover what the deleted ones did.
- Files: `gozler-core/src/proto/{frame,types}.rs`, `gozler-core/src/escompat/argv.rs`

### 240. The design and the help name every cause of exit code 2

- State: fixed. As written; the doc comment of `ExitCode::Incomplete` names the same causes.
- Review id: `cli-proto-15`
- Why: DESIGN.md 373 leaves out the wants `Counts`, `Writes` and `Changed`. The meaning of exit 2 (`escompat/exit.rs` 87-90) leaves out a folder that was left out and writes that cover part of an hour.
- Fix: complete the list in DESIGN.md. Shorten the meaning to "Results may be incomplete; the warning says why."
- Conditions: `docs/WRITING.md`. `docs/JSON.md` has its own table and needs only a check.
- Files: `docs/DESIGN.md`, `gozler-core/src/escompat/exit.rs`

### 241. Four comments and one design sentence match the code again

- State: fixed
- Review id: `win-shell-15`
- Why: checked: the `# Safety` text of `decode` stands on `from_another_program` (`win/window.rs` about 1118); a stray line stands at 209; the comment on `CF_HDROP` (`win/clipboard.rs` 38-39) is wrong, because the OLE feature is on; DESIGN.md 1373 names `--unregister-shortcut`, but `Setup.iss` 1102 calls `--remove-settings` and `app/mod.rs` 68 makes the old argument do nothing.
- Fix: move the safety text to `decode`, delete the stray line, use the crate's `CF_HDROP` and `CF_UNICODETEXT`, and write `--remove-settings` in DESIGN.md 1373.
- Conditions: the argument `--unregister-shortcut` stays, because older uninstall logs call it.
- Files: `gozler-ui/src/win/{window,clipboard}.rs`, `docs/DESIGN.md`

### 242. Tests that cannot fail go away, and both checks of the pipe's access list stay

- State: fixed. As written; core's `QUERY_FILE_LAYOUT_RESTART` had no other user and is gone.
- Review id: `winfs-9`
- Why: the others are confirmed. In `pipe_sd.rs` the finding would remove one of two tests. The comment there says that the check for `FILE_CREATE_PIPE_INSTANCE` must survive a later change of the access list. Such a change edits the formula test on purpose, and then only the second test protects the rule.
- Fix: delete `file_name_length_is_bytes_not_chars` (`usn/record.rs` 480) and `recommended_flags_cover_names_streams_and_info` (`layout/parse.rs` 757), and then core's `QUERY_FILE_LAYOUT_RESTART` if nothing else uses it. Merge the test at `usn/ops.rs` 139 into the one at 150, with its equality assertion. Remove the first assertion of `non_ascii_lowercases` (`fold.rs`) and of the test in `working_set.rs`. In `caller.rs` 584, the tests use the production `token_user`. Keep both tests of `pipe_sd.rs`.
- Conditions: `v2_record_bytes_are_byte_exact` stays.
- Files: `gozler-core/src/usn/{record,ops}.rs`, `gozler-core/src/layout/parse.rs`, `gozler-core/src/fold.rs`, `gozler-winfs/src/{working_set,caller}.rs`

### 243. Speed tests of the window measure copies of the code, and one times the wrong folder

- State: fixed
- Review id: `ui-text-14`
- Why: confirmed: `r"\192.0.2.1\share\folder"` has one backslash, so the test times a local miss. `subfolders`, `FindData` and the sleeps are copies. Two more are the same: the clipboard loop in `timing_other_waits` copies a loop that Copy no longer has (it tries again through `Timer::Clipboard`), and the `ShellExecuteW` part times only Windows. These waits left the window's thread, so their question is answered. `drag_data_named_from_find_data…` also writes about 0.5 MB, and tests are to write a few KB at most.
- Fix: delete `timing_disk_and_network_waits`, `timing_drag_preparation`, `FindData`, `timing_drag_with_find_data`, `subfolders`, `drag_data_named_from_find_data_copies_files_and_folders`, `timing_clipboard_retry_sleeps` and `once`. Keep of `timing_other_waits` only the part that saves `ui.json` through `write_settings`, as `timing_settings_save`. About 400 lines go. Correct the file's first comment, which says "without … a disk".
- Conditions: the paint, highlight, matcher, format and selection timings call production code and stay. A finding of `win-shell` points to this file for the find-data code; `src/win/shell.rs` 90-140 holds the shipped one, which it should use.
- Files: `src/timing.rs`

### 244. DESIGN.md and four comments describe the window as it was

- State: fixed
- Review id: `ui-text-15`
- Why: each statement checked. "Look" says that the left and middle groups "have fixed widths", and "Held width" and `fit_groups` say the opposite. "Service fixes" has "Update Gozler" and "Downgrade Gozler" as titles where the catalogue has Update and Downgrade, and two older texts. `Panes::default` says that 132 "fits the seven fields"; `FIELD_ROWS` is 5, and the layout raises 132 to `InspectorLayout::min_height`.
- Fix: - DESIGN.md, "Nothing moves by itself": say that the left group and the entries of the middle group take the width of their text and hold it, and point to "Held width"; keep the sentence about the memory group.
  - DESIGN.md, "Service fixes": the titles, the Install question's text (the wording of ui-text-16) and "The latest Gozler release has no setup that can be verified, so nothing was downloaded."
  - `Panes::default`: change only the comment: the height is below the lowest pane, so the pane starts at the lowest height that shows every row. The number stays, because `ui.json` files hold it and a different one changes nothing on screen.
  - `CaptionTable::plain`: captions without an access key, or whose key another place checks. `status_list`: "in Commander mode", not "in Two panels".
- Conditions: ui-text-17 moves some buttons from `plain` to `keyed`, so write that comment after it.
- Files: `docs/DESIGN.md`, `src/core/layout.rs`, `src/core/captions.rs`, `src/core/captions/status.rs`

### 245. Three comments and two lines of DESIGN.md say what the code no longer does

- State: fixed. As written; after ui-fileops-core-4 only the row and the footer always say what a retry came to, so `docs/DESIGN.md` no longer names the head.
- Review id: `ui-fileops-core-11`
- Why: true for each, read in the code. DESIGN.md 1907 is one more (see ui-fileops-core-7).
- Fix: correct the three comments, and take "the head" out of that sentence in DESIGN.md. If finding 4 is fixed so that the head says what a retry of an old report came to, word the sentence after that.
  The challenge adds: When ui-fileops-core-4 and 6 are done first, the test's comment (2026) goes with its test, and the sentence at DESIGN.md 2338 says that the row and the footer say what the retry came to.
- Conditions: `docs/COMMENTS.md`.
- Files: `core/file_operations.rs`, `docs/DESIGN.md`

### 246. A comment describes check boxes that the Custom date dialog does not have

- State: fixed
- Review id: `app-settings-11`
- Why: `app/dialogs.rs` 432 against 291.
- Fix: "OK stays disabled while both fields are empty, as Custom date's does."
- Conditions: none.
- Files: `app/dialogs.rs`

### 247. Two comments describe code that is gone

- State: fixed
- Review id: `win-controls-10`
- Why: `pane.rs` 90: `procedure` handles no `WM_DRAWITEM`. `present.rs` 192: the cover now includes the menu bar (`raise_cover`, `shape_cover`).
- Fix: `pane.rs`: start the comment with "Passes the controls' notifications…". `present.rs`: "Windows 11 rounds a popup's corners and then draws a border and a shadow around it, which would show at the cover's edges each time it goes up. The cover's region rounds its bottom corners instead."
- Conditions: none.
- Files: `win/pane.rs`, `win/present.rs`
