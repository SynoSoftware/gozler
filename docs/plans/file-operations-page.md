# Copy, move and delete: the dialog and the page

The Copy dialog says what a copy will replace and how much of the drive it
will use, before it starts. A full page, File operations, replaces the pane
under the panels. It shows the queue, and the files that were not done,
grouped by reason or by folder, with the buttons that finish them.

The owner chose this from working prototypes on 2026-12-22. The sketch is the
prototype **Overview**, `process/version.html?idea=tabs&layout=overview` under
`crates/gozler-ui/prototypes/transfers/`:

- the page: `process/idea-tabs.js` and `idea-tabs.css`
- the lists of failed files: `process/astra.js` and `astra.css`
- the Copy and Move dialog: `process/idea-know.js`
- the status bar and the notification: `process/shell.js`
- Unlock from Retry: `process/unlock.js`

The owner approved a new layout of the page on 2026-12-27:
`crates/gozler-ui/prototypes/file-operations-page.html`. It wins where the two
differ. On the same day the owner approved
`crates/gozler-ui/prototypes/file-operations-purpose.html`, with a tab for each
list, which wins over both: a tab only for a list that has something, "Queue"
named Copies and moves, and the facts under the failed files. "File operations"
and the two sections after it in `docs/DESIGN.md` have the rules of both.

On 2026-12-31 the owner chose a page of its own for the failures, two tabs that
always show, and MB/s and IOPS beside the progress. "File operations" in
`docs/DESIGN.md` has the rules, and wins over every stage below.

Their sizes, speeds and files are invented, and their code does not move to Rust.
`process/README.md` records what the owner rejected, with the owner's words.
Read it before you change a text or a control.

## Schedule

**All stages are written and reviewed, and not built.** The owner starts each build and
asks for each commit.

| Stage | What the person gets | Needs |
|---|---|---|
| 1 | "Replace older files" as the default, and the outline shield | nothing |
| 2 | The full page: Queue, Deletes and Failures | nothing |
| 3 | The Copy and Move dialog that knows before | nothing; the page shows its facts once stage 2 is in |
| 4 | Edit for a waiting copy | 2 and 3 |
| 5 | Retry, Replace and Keep both | 2 |
| 6 | Retry as administrator | 5 |
| 7 | The drive cards | 2 |

Each stage is useful alone and is its own commit.

## How the work runs

- One implementer keeps its context through the stages and fixes the review's
  findings. One reviewer reads each stage and reports. It does not fix or
  build.
- A rule that `core`, `gozler-core` or the engine decides is proven by a unit
  test. Each stage names its tests. The rest is code review.
- Each stage saves screenshots of the states it adds, for the owner to review
  later. No stage waits for them.
- What needs a second disk, a USB drive or administrator rights goes into
  [ui-after-install.md](ui-after-install.md).
- Each stage moves its rules into `docs/DESIGN.md` and removes the text it
  replaces there. It adds its texts to all four catalogues.

## What stays

- **A copy that starts, or ends well,** changes only the status bar. Only
  failed files open the page by themselves, as said below.
- **F5, Enter is enough,** also before any fact has arrived. The dialog reads
  nothing from a disk on the window's thread.
- **Mirror and Sync** stay at the left of the Copy dialog. Synchronize
  transfers show in the queue as today.
- **A drive that does not answer** keeps its approved look: a yellow icon in
  the queue, the yellow part of the bar, and a tooltip that names the drive
  (`Batch::gap`, `Card::stuck`).
- **Interrupted operations** keep Continue and Dismiss, now on the Queue tab,
  and for a delete on the Deletes tab.
- **No dialog reports a failure** (owner, 2026-12-22: "just activate the tab").
  Delete's failure dialog goes in stage 6, because until then only it can
  delete as administrator. **Until stage 6 a failed delete shows that dialog
  and opens no page and no notification,** so it never reports twice; its files
  are on Failures. New folder keeps its message: it is no operation of
  this page, and the person waits for it in the panel. Unlock no longer opens
  by itself after a delete or a move once stage 5 is in: Retry opens it. This
  replaces the earlier decision in `docs/DESIGN.md`, "Unlock", which changes
  with the code.
- **The person learns of failures without looking.** Once nothing runs any
  more, the window opens Failures with the operations that failed: once for
  the queue, not over a dialog, a menu or a rename, and after two seconds
  without a key, a click or a movement of the mouse. When the window is not in front, it shows
  a Windows notification and a red taskbar button instead, also when the page
  is open, and a click opens that tab. What fails later, while the window is
  still behind, replaces the notification with one that counts everything. The
  end of a Retry, Replace or Keep both counts like the end of a copy, for the
  files that failed in it. The status bar keeps the warning until the files are
  done or cleared. Files that a rule, a move or the dialog left alone open
  nothing. When the page is already open, its tab does not change by itself.
- **The notification needs an icon in the notification area** (`NIF_INFO`).
  Without "Keep running in the notification area" the window adds its icon
  for the notification only and removes it when the notification closes or the
  window comes to the front. A window that is hidden there has no taskbar
  button, so the notification is the only sign.
- **A yellow taskbar button** (`TBPF_PAUSED`) says that everything left waits
  for a drive that does not answer.
- **Exit does not lose the failed files.** Today `Queue::unsave` removes an
  operation from `operations.json` when it ends, so its report ends with the
  window. An operation that still lists files (failed, left out, kept or not
  moved) stays there until they are done or cleared. At the next start the
  status bar shows the warning again; the page does not open by itself then.
  **Its report is a file of its own** beside `operations.json`, which holds
  only that file's name. `saved::write` writes the whole of `operations.json`
  each time any operation starts or ends, so a report of 100,000 files in it
  would be written again before every later copy. The report is written on
  the queue's thread when the operation or a Retry ends, and again when files
  leave the list by Clear, Replace or Keep both, so a cleared file does not
  come back at the next start. It is removed with the operation. A missing or
  malformed report loads as an operation without files. An `operations.json`
  from before still loads.
- **A running operation says how many files failed so far,** in its row, the
  head and the status bar, because a copy can run for hours, and Failures lists
  them at once. The engine's `Running` has the list.
- **Files that the dialog showed as unticked are left out, not failed.** They
  are listed on Failures, count as "left out", and give no warning. Edit
  offers them again, because another folder may take them. Retry is off for one
  that is larger than the whole drive. **What the engine leaves out by itself is
  failed,** with the same reason, because nobody was told: after paste and drop,
  after F5, Enter before the facts, and when the drive filled up meanwhile.
- **Every operation that did not finish lists something,** because the warning,
  the tabs, Retry and the saved report all count listed files. Today two ends
  list nothing. `End::DiskFull` names one file, and what was not reached is
  nowhere: the engine then lists each selected entry that is not complete, with
  the reason "No space". `End::Refused` lists every selected entry with the
  refusal as its reason. A paste or drop whose files are gone has no entries
  (`Queue::fail_intake`), so it lists one row for itself, with its destination
  and the refusal; Retry is off for it. An operation refused before its typed
  destination was decided keeps that text in the saved form, because
  `Saved::new` returns `None` for `Destination::Typed` today. Cancel lists
  nothing: the person chose it.
- **The status bar names what really moves.** An operation that waits for a
  silent drive or is paused comes first only when nothing moves, and has no
  time left. A Retry shows as work with its bar. Failed files and interrupted
  operations stand together in the warning.
- **Clear always asks,** also about one file and about files that were tried
  again. A key meant for a panel can land on the page just as it opens, and
  nothing brings the list back.
- **Replace asks about every file it replaces,** and says how many of them are
  newer at the destination.
- **A move says what stays at its source** (`Reason::SourceKept`,
  `Reason::Skipped`): in the dialog before it starts, and as "not moved" in
  the queue, the head and the status bar. The files are on Failures.
- **The dialog's facts are about the folder that the copy will use.** It
  resolves the typed path as Windows does, and knows a folder with another
  name, such as a junction, by its file ID. When that isn't known yet, the
  number of replaced files is not known either.
- **Paste and drop** ask nothing and use the saved rule.

## Stage 1: the default rule and the shield

**The rule.** Today's default, Update changed files, also replaces a file that
is newer at the destination. The owner made the other rule the default and
named it for what it does.

- The text of `Policy::UpdateNewer` becomes "Replace older files" in the
  dialog and in Settings, and it is first in both lists.
- It becomes the default of a new installation and of Reset in Settings.
- The saved value `update-newer` keeps its name, so existing settings load.
- `saved.rs` reads an interrupted operation without a saved rule with
  `unwrap_or_default`. It must name `UpdateChanged` there, because that is
  what the operation ran with. Without this, moving the default would change
  what Continue does.
- **Settings that are already saved keep their rule.** `ui.json` does not say
  whether the person chose Update changed files or only never changed it. The
  owner picks the new rule once, in the dialog or in Settings.
- Paste and drop use the same saved rule, so they stop replacing newer files
  too.

**The shield.** The owner rejected Windows' blue and yellow administrator
shield: "no Ukraine flag!". `Button::set_icon` in `win/controls.rs` is the one
place that draws it (`BCM_SETSHIELD`). It draws the outline shield of the icon
font there instead, in the color of the other button icons. That changes every
button that asks for administrator permission, in Settings, Unlock and the
messages. A button that needs permission shows the shield also while icons
are hidden, as today. The small shield on the taskbar button of a window that
runs as administrator (`win/instance.rs`) is not a button and stays.

**Tests.** An interrupted operation without a saved rule still continues with
Update changed files. Failure watched: Continue silently leaves changed files
out after the update.

## Stage 2: the page

**What the person sees.** The page fills the window below the menu bar. From
top to bottom:

1. **The head.** A back arrow and, as the page's title, "2 running · 18
   waiting", or "Finished" with "3 copies, 17.7 GB, none failed" after it. The
   name File operations is only on the menu (**Owner decision**, 2026-12-28),
   because the page also shows what failed when nothing runs. The arrow and
   Esc go back to the list that the person came from. There is no Close
   button.
2. **The drive cards.** Stage 7 adds this row.
3. **The progress of what works now,** in one table: the whole queue, only when
   more than one operation counts or a drive does not answer, then the
   operation, then its file. With several at work it shows the selected one,
   otherwise the first. For a delete the first row is All deletes (see
   "Deletes" below).
4. **Three tabs:** Queue, Deletes, and Failures with the number that failed,
   which shows only while files are listed. The head is the same on all three,
   so nothing moves when the person changes the tab. Group by Reason or Folder
   and Find stand in the page of Failures.

View > File operations, `Ctrl+J` and a click on the status bar open and close
it. While something runs or waits it opens on Queue, on the operation that was
started last. When nothing does and files are listed, it opens on Failures, and
the progress is not shown. No tab opens with a row selected.

**When the last operation ends while the page is open, nothing jumps** (the
owner called that a "dodgy render"). The progress stays as finished, with full
bars and "Copied …", or after Cancel all with "Cancelled" and the bar where it
was. The bars stay below 100% when a file failed. The page then turns to
Failures by the rule of "What stays". The progress goes when the page opens
again, and the result in the head stays until the next queue starts.

**A drive that does not answer** is named at the right of the head: "\\nas isn't
answering" with the link "32.9 GB blocked", which selects the operations that
wait for it. The counts in the head say "1 blocked".

**What goes.** The pane under the panels, its splitter and saved height, Flip,
Maximize and Restore, and the double click on the summary. The queue's tiles
become a list with columns. `InspectorContent::Transfers` and its measurements
in `core/layout.rs` go with them. `ui.json` files that hold the removed values
still load.

**Queue tab.**

- Columns: Operation, From (the drive), To, Status, Left, Speed and Time left.
- Status is a few words: "Copying 38% · 12 failed", "Waits for Videos", "Paused
  at 21%", "D: isn't answering, 34%", "34 failed · 156 kept". "Doesn't fit on
  F:" comes with stage 3, which knows it. A waiting row
  names the operations that hold its drives, not the drives. `State::Waiting`
  names only one operation today, so the engine adds every one that holds a
  drive. When the name is the same as the row's own, the kind stands before it:
  "Waits for Copy Music".
- **Speed and Time left show only while an operation runs,** Time left also
  only when its total is known. It is what is left divided by the measured
  speed (`Meter`). Before that the cell is empty: the engine keeps no speeds,
  so any number would be invented.
- Under the list stand the facts of the selected operation, or of the one that
  matters most when none is selected: two columns of four, without a bar. Left:
  its name with its items, From, To, and Waits for or Not done. Right: Existing
  files, Replaces, Uses and Done. Each fact has its own place for every
  operation, and one without a value leaves it empty.
- The list takes several selected rows. When the selected operation ends while
  another works, nothing is selected any more. The selection never moves to
  another operation by itself, because Cancel would then stop one that the
  person did not pick.
- With nothing selected Pause, Continue, Retry and Clear act on the operation
  that is shown. Cancel all, and Cancel of several, ask first and name how many.
- Buttons: Cancel all at the left. At the right Pause, Run first, Edit, Cancel,
  Retry and Clear, all of one width. Edit comes with stage 4 and Retry with
  stage 5. Pause is Resume or Continue where that applies, and Cancel is
  Dismiss for interrupted operations. A button that does not apply is
  disabled, not hidden. The owner rejected Move up and Move down as buttons:
  the order is changed by dragging, and with the row's menu and `Alt+Up` and
  `Alt+Down`.
- **Run first is in the engine already.** `Queue::move_waiting` before the
  first running transfer stops only the transfers on the same disks, and they
  go on by themselves afterwards. It must be a transfer: `Operations::priority`
  refuses a place before a running delete. This stage adds the button, its menu
  item and `Ctrl+Enter`. A row that is moved above a running operation on the
  same disks runs first too, as it does today.
- Delete cancels only what has not started, and clears what ended. It never
  stops what has started.

**Failures.** It has two lists: the groups at the left, by reason or by folder,
and the files of the selected groups at the right.

- The groups are All files, then each operation with its reasons or its
  folders under it. With one operation its groups stand without it. They open
  and close with the list view's own indent and an arrow icon.
- The files have the columns Name, Reason, Folder, Operation and Size.
  Operation shows only when they come from several, and not in a small window.
  Each file has the icon of its reason. The
  list has no group headings, because a virtual list view has none
  (`LVS_OWNERDATA`).
- Coming from Queue, they show the files of the operations selected there, or
  all files when none of those has any.
- With no file selected the commands act on all files that are shown, and the
  footer says so: "All 204 files shown · 277.0 MB", and what a button takes when
  it does not take all.
- The files of a running operation are listed too. The footer says when Retry
  works.
- A reason is a group of Windows error codes, decided in one function in
  `core/file_operations.rs`: in use by another program, access denied, could
  not be read, too large for the disk, no space, kept because the destination
  is newer, and already there. **Every other code is a group of its own with
  Windows' text,** so no failure is hidden or called something it is not.
- Files that the person's own rule or a move left alone are counted as kept or
  not moved, not as failed.
- `Listed` holds only the path and the reason. The engine adds the size and
  where the entry was to go: the destination folder, and its name there when
  that differs from the source's. A copy to a new name (`Destination::Named`)
  and a batch rename have such a name, and a retry without it would write the
  file under the wrong one. The folder is shared between entries, because one
  operation can list 100,000 files.
- `Reason::Skipped` says only that a rule left the file alone. The engine splits
  it: the destination was newer, or it was there for another reason, such as
  Skip or equal dates with another size. It knows this when it skips the file,
  and later the destination may have changed.
- The groups are built off the window's thread with the report's orders, as
  `Report::sort_rows` is today. A step of a running copy does not build them
  again when the list of files did not change.
- Clear is the only command on this tab until stage 5.

**Also in this stage,** from "What stays": how the person learns of failures,
the notification and the taskbar button, the status bar, the counter of a
running operation, Clear's question, and the reports that survive Exit.

**Deletes** have a tab of their own, after Queue (owner, 2026-12-26, approved
as drawn in `crates/gozler-ui/prototypes/deletes-tab.html`), because a delete
starts at once and waits for no disk, so it is not in the queue's order. Their
files that failed are on Failures too. `docs/DESIGN.md`, "File operations",
has the rules of the tab: its columns, the number in a tab's name, All deletes,
which tab opens, and the selection across the two lists.

**Small windows.** Below 600 px of height the facts take two lines. Below 900
px of width the captions and columns keep their words and the names are cut,
with the whole name in the tooltip.

**Native controls.** The back arrow is a toolbar button. The tabs are Windows'
tab control (`win/tabs.rs`), which stays light where Windows has no dark one.
The groupings are option buttons, the lists are list views, and the bars are
progress bars. This stage paints nothing.

**Tests.** An unknown error code gets its own group. An operation that waits
for two disks names every operation that holds them. Time left is empty without
a total or a speed. An operation that ended with failed files is loaded with
them at the next start, one without is not, and a malformed report is an
operation without files. A full disk lists the entries that are not complete,
and a refused operation lists its entries, or itself when it has none. Failures
watched: a file missing from Failures, a status that names the wrong
cause, and an Exit that loses the only record of what was not copied.

## Stage 3: the dialog that knows before

**What the person sees.** Under the destination and the rule, two lines:

- **Replaces:** "82 older files, 6 newer stay", or a warning when newer files
  would be replaced.
- **Uses:** "88.3 GB, 4% of D:". The percentage is of the whole drive, and less
  than one percent reads "<1%". When the copy does not fit, the line says how
  much is missing: "41.7 GB, 16.1 GB too much". **The room is the free space
  less what earlier operations in the queue will still write to that drive,**
  otherwise the dialog promises room that the queue uses. The row of a waiting
  copy that no longer fits says "Doesn't fit on F:". The owner found the longer
  "less than 1% of the drive" difficult to scan.

**Waits for,** with a Run first check box, shows only when another operation
runs or waits. Nothing promises a time.

With several items, a list shows each one with its size and what stands at the
destination. An item that cannot go is unticked, with its reason on the row.
Copy takes the rest. No second dialog asks about it.

**Uses is what the drive loses, not what is copied.** The prototype shows the
bytes that the copy writes. Replacing a 100 MB file with one of 101 MB writes
101 MB and uses 1 MB. The product subtracts the size of each file that is
replaced, because the owner asked how much of the drive the copy costs. A copy
that needs no more room says "Nothing".

**Where the numbers come from.** gozlerd's index has the name, size and date
of every file on an indexed drive. A new request compares the selected entries
with the destination folder and answers for each entry: how many files are
missing there, older, newer, the same, or of equal date and another size, with
the bytes on both sides. It is an addition, so `PROTO_VERSION` stays (rule 5
of "Additions and breaks").

- The reply has the numbers for every rule, so another rule in the dialog asks
  nothing.
- The comparison is a function in `gozler-core`. It reads one volume at a time
  and never holds the locks of two, so two comparisons in opposite directions
  cannot stop each other or the journal. It looks each file up by name in its
  destination folder and does not compare every pair.
- It has the time limit of a search. A comparison that reaches it returns what
  it counted, and the dialog says "Over 12,000 older files".
- It counts only files that the person may see, as a search does.
- Before the service is updated, or for a drive that is not indexed, such as
  a USB stick or a share, the dialog says what it knows: "Older files, number
  not known" and "Up to 9.1 GB, 15% of F:". The drive's size, its free
  space and its limit for one file are read from Windows, in the background.
- The dialog opens complete and keeps its size. A line stays empty until its
  fact arrives, and says "Counting…" only after `core::work::BUSY`.

**What cannot go.** Today a copy that needs more space than is free is refused
whole (`check_space`). One function in `gozler-fileops` decides which entries
go: in their order, each entry that fits in what the entries before it left,
and no single file above the drive's limit for one file. The dialog calls it
to untick, and the engine calls it again before the first write, because the
free space may have changed and because F5, Enter can come before the facts.
What the dialog showed as unticked is "left out". What only the engine leaves
out is failed (see "What stays"). The operation is refused only when
nothing can go. An entry of unknown size is never left out before the copy.

A comparison also lets the engine check the space for a folder that merges
into an existing one. Today `Surveyed::needed` is unknown there, and the copy
runs until the disk is full.

**Tests.** The comparison counts each class, including names that differ only
in case. Malformed requests return an error. Entries that fit go and the rest
are listed, also when a later small one fits after a large one did not. The
net size of a replaced file is right. A file too large for the drive that no
dialog named is failed, and one that it named is left out. The room counts what
earlier operations still write there. Failures watched: a wrong number of files
that would be overwritten, a whole copy refused for one large item, and a pasted
file that is missing without a word.

**Bench.** The comparison is new code, so it slows nothing that exists. Measure
it once on two folders of 100,000 files, and state the time in the report.

## Stage 4: Edit a waiting copy

Edit, or Enter on a waiting row, opens the same dialog with Save in place of
Copy. The person changes the folder, the rule and the items. What was left out
is offered again, because another folder may take it.

- The operation does not start while the dialog is open. The engine holds it
  with a fact of its own and not with Pause, because the person's own Pause
  must survive the dialog.
- Save gives the operation its new request and prepares it again. It keeps its
  id and its place in the queue. Cancel only ends the hold.
- An operation that has started, a delete and a synchronization cannot be
  edited, and Edit is disabled.
- `Queue::resolve` already completes the request of an accepted operation, and
  `Shared::enqueue` gives an operation its place. The change extends these two
  and adds no second path into the queue.

**Tests.** An operation under Edit does not start when its disk becomes free.
Save keeps its place. A paused operation is still paused after Edit. Failure
watched: a copy that starts to the old folder while the person corrects it.

## Stage 5: Retry, Replace and Keep both

The buttons on Failures act on the selected files, or on all files
shown when none is selected, so one press does all of it. The queue's Retry
does the same for the selected operations. When a delete is among other
operations there, it opens Failures with those files and the focus on
Retry, where the question names the files that would be deleted.

- **Retry** runs the selected files again with the operation's rule. For the
  entries of a full disk it runs as `Run::Continue { started: None }`: what
  arrived already is recognised by size and date and not copied again, also
  under Keep both. **It never passes the time the operation started.** With that
  time `classify` takes a file that the person edited at the destination since
  then for an unfinished one and writes the source over it. No unfinished file
  is lost by this, because a copy that finds the disk full deletes what it wrote
  of the files it stops. After a refusal Retry prepares the operation again.
- **Replace** and **Keep both** act on files that a rule kept, and on files that
  a move left at its source because they were already there. For a move both
  also remove the source after the copy, so the person can finish the move
  here.
- Files that a program holds open go to the Unlock dialog, which frees them
  and then finishes the copy, as it does for a delete and a move. Its
  `Purpose` has no copy today, so this stage adds one. A copy never opens the
  dialog by itself, only Retry does. The selected files that no program can
  hold are tried again at the press, because they need no answer. The button
  of the dialog frees the others and then retries them. Files of a program
  that is not ticked stay in the list, and Cancel leaves the files of the
  dialog there.
- **The files go first on their drives,** as Run first does, and the copies
  they displace go on by themselves. The person asked for them now, they are
  few, and a program that Unlock closed can be open again when a long copy
  ends. `Operations::priority` skips the files of an earlier Retry, so two of
  them run one after the other. A Retry waits only for such an earlier one and
  for a drive that does not answer, and its row says so.
- **A copy that a Retry displaced goes on right after it.** Waiting work
  reserves nothing (`waits.rs`), so another copy could take its second drive
  meanwhile and hold it for hours. While a Retry works, the copies that it
  displaced, and one that the person puts first meanwhile, therefore keep
  their drives: `Shared::schedule` counts their plans as running for all
  others except another Retry. A paused Retry holds nothing, and neither does a
  copy that the person paused or cancelled meanwhile. Run first without a Retry
  stays as it is.
- **Each press hands over its files at once,** and the button is free for the
  next. A second Retry on the same operation waits behind the first under the
  same row, and Cancel on the row ends both.
- The head shows their progress on all three tabs, also for Replace and Keep
  both. With one that is paused and one that works, the head and the status bar
  show the one that works. Pause and Cancel
  act on them. Cancel leaves the files not yet tried in the list as they were,
  and the footer counts them.
- Unlock lists a file once, and counts it for each operation that tries it
  again. After Cancel the list shows which files are still in use.
- The files run again under the same operation, and its rows show the result:
  "191 done, 13 failed again". Files that succeed leave the list.
- Retry is disabled when it cannot help, such as for a file above the limit
  of the drive.

**The engine.** A `Request` has one destination folder, but the files that
failed inside a copied folder go to many folders. A retry therefore takes each
file with the destination folder and name that stage 2 recorded. The files of
one pair of volumes stay one transfer, so a retry of files in 5,000 folders
starts one transfer and not 5,000. A move deletes each source after its copy,
as before. A retry is saved to `operations.json` like every operation, so a
crash leaves it Interrupted.

**First step of the stage:** decide how `Transfer` carries a destination for
each source, because today it holds one for all. This is the largest change to
the engine in this plan, and the reviewer reads that design before the rest is
written.

**Tests.** A file that failed in a subfolder arrives in the matching subfolder,
and one that was copied to a new name arrives under that name. After a full disk
Keep both does not number what had arrived. A file that the person edited at
the destination is still there after Retry under Replace older files, Skip and
Keep both. Update changed files replaces it, as that rule says.
Replace overwrites a newer file, and Keep both numbers it. A retried move
removes its source only after the copy. A retry that a crash cut continues.
After a retry on one of its two drives, the displaced copy runs next, also
when a third copy waits for the other drive.
Failures watched: a file written to the wrong folder, a source deleted without
its copy, and a running copy that a short retry puts behind a long one.

## Stage 6: Retry as administrator

Files that Windows denied show the shield on Retry. Windows asks for
permission once, for all of them.

Today only a delete can do this, and it restarts the window as administrator,
which stops the copies that run. A retry from the page must not stop them. So
a second Gozler process without a window does only the listed files and ends,
as Unlock's administrator process does (`free_as_administrator`).

- It receives the files in a file, as that process receives its orders. The
  window shows "Retrying…" until it ends.
- **First step of the stage:** decide how the result comes back. Unlock's
  process returns only one exit code, and Retry needs a reason for each file.
  Proposed: a pipe that the window creates, on which the process first checks
  that the other end is the window that started it. A result file is worse,
  because a process with administrator rights would write to a place that the
  person's own programs can redirect.
- A refused prompt leaves only the denied files as they were.
- Read `docs/SECURITY.md` first. The process runs with administrator rights on
  a list that the person's own account can write, so it checks the size and
  the form of that list, opens nothing through a link, and does nothing that
  the list does not name.
- The delete moves to this process too. `--delete-as-administrator` and its
  restart go, and with them the delete's failure dialog, as the owner decided.

**Tests.** A malformed or oversized list is refused. The rest needs Windows'
permission prompt and is in the checks below.

## Stage 7: the drive cards

One card for each physical drive that the queue still has work for says how
busy it is, so the person knows whether a slow copy can go faster.

**What the person sees.** "SSD 1 C: G:", then two lines, "144.0 MB/s 90%" and
"87 IOPS 36%". The percentage is of the most that this drive ever did. An arrow
says that it is read, written or both. Drives in use come first, then those
that something waits for, each group by letter. The cards have one width. When
they do not all fit, the last one says how many more there are. Cards of drives
that just became idle stay until the page opens again, so nothing jumps.

**The colors** (owner): the arrow and the limiting percentage are green when
the drive is full at a good speed, and red when it is full with operations at a
low speed, as with small files. Yellow is only for a drive that does not
answer. In use with room left is grey, and an idle card has no arrow. The
limiting percentage, the higher of the two, is bold too, so color is never the
only sign. The colors are tokens of the light, dark and high contrast themes.

- **Full** on a drive with a seek penalty means that it was idle for less than
  10% of the second. Small files keep a hard disk busy far below its best
  second, and a share of the best would call that "room left". On every other
  drive full also needs 90% of its best second, because one stream can keep an
  SSD busy without filling it. Full lasts until the drive is idle for 20%, or
  falls below 80%, so the color does not flicker. A server has no idle time, so
  its card shows the share of its peak and stays grey.
- **Low speed** is less than 50% of the drive's best MB/s.

**Where the numbers come from.**

- `IOCTL_DISK_PERFORMANCE` on `\\.\PhysicalDriveN` returns the bytes, the
  operations and the idle time since Windows started counting. Two readings
  give the rates. It counts what every program does, as the card should,
  because the question is whether the drive is full. Tried on 2026-12-22: it
  works without administrator rights and takes about 10 microseconds.
- A server has no such counter. Its speed is what Gozler copies to or from it
  (`Meter`), and it shows no IOPS.
- `volume_storage` names the physical disks of a volume today. The letters of a
  card are the volumes on its disk, or the letters mapped to its server. The
  kind (SSD, HDD, USB, SD) comes from the bus and the seek penalty that it
  reads, and the number counts the drives of one kind by disk number.
- A volume on several disks gives each of them a card with the same letters. A
  volume whose disks cannot be read (`Disk::Volume`) gets a card like a
  server's: Gozler's own speed and no IOPS.
- The drives are read once a second, off the window's thread, and only while
  the page is open and an operation runs. A drive that does not answer is not
  read.

**The peak.** The most MB/s and IOPS seen in one second while the drive was
idle for less than 10% of it, which is when Microsoft calls a disk fully used.
A slower second says nothing about what the drive can do. The best MB/s counts
only from a second whose operations were 128 KB or larger on average, because
small files say nothing about the drive's speed. A value without a peak shows
without a percentage, and the card has no green or red before the drive has a
best MB/s. A server has no idle time, so its peak is the most that Gozler
copied. Of a peak that is raised later, only the shares change.

Peaks are kept in `ui.json` by the drive's serial number, because disk numbers
change. `disk_descriptor` reads the descriptor, `gozler_core::disk` finds the
serial in it, and `alarm::disk_key` makes the key, as the wear alarm does. A
drive without a serial number, such as some USB sticks, keeps its peak only
while the window runs. A server's key is its name.

**The arrow is painted.** The owner allowed it on 2026-12-22, because the thin
arrows of Windows' icon font lose their color: "if you can draw it properly
without performance issues, you have approval to do so". They gave it to the
session that designed the page and builds it. An implementer in another session
asks again, because a plan gives no such permission (`AGENTS.md`). Its function
joins
`allowed` in `win::painting` with that reason. It is drawn once for each size,
color and theme, and then shown as a picture. Everything else on a card is a
static control.

**Tests.** Two readings give the rates, also when a counter starts again. A
slower second does not lower or set a peak, and small files do not set the best
MB/s. A busy hard disk with small files is red also at half of its best IOPS. A
drive near the limit keeps its color. Failure watched: a card
that calls a drive full that is not, so the person buys or waits for the wrong
thing.

## Checks after install

They go into `ui-after-install.md` with the stage that adds them.

| # | Stage | Do | Expect |
|---|---|---|---|
| P1 | 2 | Start copies on two pairs of disks, then a third that needs one disk of each pair | The two run at once. The third names both copies |
| P2 | 2 | Select two waiting copies to a USB stick and press Run first | Both finish before the copy that they displaced goes on, and it goes on by itself |
| P3 | 3 | Press F5, Enter on a large folder at once | The copy starts, and nothing waits for the numbers |
| P4 | 3 | Copy a film above 4 GB and a small file to a FAT32 stick | The film is unticked with its reason, and the small file arrives |
| P5 | 3 | Copy a folder over an older backup of it | The replaced and kept counts are what the copy then does, and the drive loses about what Uses said |
| P6 | 5 | Copy a folder while Excel has a file in it open, then Retry | Unlock opens, and the file arrives in its own subfolder |
| P7 | 6 | Copy files that only an administrator can read, while another copy runs, then Retry | One prompt from Windows, the files arrive, and the other copy never stops |
| P8 | 2 | Open the page in dark mode, in high contrast and at 150% | Nothing is cut, and the arrows and icons are visible |
| P9 | 2 | Let a copy with a locked file end while another program is in front, once with "Keep running in the notification area" on and once with it off | Windows shows a notification, and a click opens the Failures tab on that copy |
| P10 | 2 | Exit with failed files listed, and start Gozler again | The status bar shows the warning, and the files are listed |
| P11 | 5 | Retry a locked file while a large copy runs on the same drive | The copy waits, the file arrives, and the copy goes on right after it |
| P12 | 7 | Copy one large film to a hard disk, then 10,000 small files | The card is green for the film and red for the small files |

## Not in this plan

- A question before a delete, or an undo. The delete question stays as it is.
- A time before a copy runs. Gozler keeps no speeds.
- Copying files that the person selects on Failures to another folder.
- The 20 seconds that a copy of 100,000 selected files prepares
  (SynoSoftware/gozler#138).

When stage 7 is done, delete this plan and
`crates/gozler-ui/prototypes/transfers/`.
