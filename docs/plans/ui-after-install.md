# The window: after install

The owner's checklist for the window and the copy, move and delete engine.
Each item needs the installed
Gozler, the owner's own settings, registry or taskbar, a second monitor, or
for the engine other disks or an elevated run, so no agent runs it. Delete this file when the
owner has run it, and file an issue for each item that fails.

## Install

- The Start menu shortcut "Gozler" starts the window, and the window searches
  through the installed `gozlerd`.
- The setup's last page offers "Launch Gozler". The window it starts runs
  without administrator rights: Task Manager's Details page shows it with
  Elevated "No".
- On an upgrade, the last page also offers "View what's new", unchecked.
  With Launch cleared, selecting it opens the installed release notes in
  the default text editor, even offline. A fresh installation offers only
  Launch, and a silent installation opens neither.
- Against the installed `gozlerd`, `gozler ext:cs -n 3`,
  `gozler -get-result-count ext:cs`, `gozler --status` and
  `gozler -path X:\no-such-folder x` exit with the codes they gave before, and
  their output has the same form: three full paths, one number, the same
  status headings, the same message.
- For a folder, `gozler <folder> -size` shows the same size as
  `gozler -get-folder-size <folder>`; after a file below it grows, both show
  the new sum.
- After uninstall, neither `gozler` value under the current user's `Run` and
  `Explorer\StartupApproved\Run` keys is left, and File Explorer's menu on a
  folder no longer shows "Search with Gozler".

## SSD wear and live values

- The SSD wear window's four columns fit without a horizontal scroll bar.
- Settings > SSD wear aligns the six limits and fits six disk rows below
  the Disk, Used, Written and Usual day headers, in all four languages.
- After the update, Usual day shows a figure at once on a PC that ran the
  weekly disk limit for 3 days or more, because the service already saved its
  daily totals. On a new PC it shows "Not known yet".
- When a disk crosses its day limit, the warning lists the programs under the
  disk, each with its file name. The tooltip shows a program's full path, and
  Show opens its folder. The lead text shows all its lines.
- Commander offers all eleven column choices. Name stays on and Path is
  disabled in a folder panel.
- Search and folder panels refresh visible values without flashing or
  moving the focus or scroll position. Append a few bytes at a time to an
  open file and watch Written grow. The release window leaves the frame log
  alone.

## The ntfs.sys memory warning

- Settings > SSD wear shows "Too much memory held by ntfs.sys" under the
  folder-copy warning, on by default on a fresh install. The page,
  the Disk health list and Reset still fit. Settings > General has no new
  check box.
- With "Memory use in the status bar" on, the status bar's right end
  shows "NTFS 134 MB", "Service" and "UI", each after its icon, within
  5 minutes of the service starting. The NTFS icon is normal below 256 MB,
  yellow from 256 MB and red from 2 GB; the text never changes colour. With
  the setting off none of the three shows. With icons off no icon shows and
  the labels stay. Nothing flashes, moves or resizes while the figure grows,
  and with the service stopped the figure shows "—". The yellow and red
  icons are readable in light, dark and high contrast themes. The tooltip
  names what the figure is.
- At a narrow window the three figures keep their places and the totals give
  up width first.
- Standard and the SSD wear page's Reset apply the same warning states and
  thresholds (see "Wear alarm" in DESIGN.md). On upgrade, try a profile with
  custom thresholds and only the file-write-count warning on. Advanced starts
  with alerts checked and keeps the custom profile when left untouched.
  Clearing alerts turns off every warning. Checking alerts when they were all
  off enables the default warnings with the saved thresholds. Selecting
  Standard restores the default thresholds too. The memory figures are
  independent of the warnings.
- When warnings list two programs from different folders that share a file
  name, a user without full visibility sees two rows with that name.
  Program-only warnings explain what the write total measures. When none of
  the listed programs has a visible path, Show is disabled and its
  instruction is hidden.
- With the warning box on, the warning window is titled "Warnings". On a PC
  whose ntfs.sys memory passes 256 MB, the row appears with the amount and
  level, updates in place at the next doubling, and appears again after
  Gozler restarts. A leak cannot be made on demand; the unit tests stand in
  for it.

## The service

- With the service stopped, the list says that the Gozler service is stopped
  and offers Start the service; after Windows' permission prompt, the service
  starts and the search runs by itself.
- Restart the service while the window shows results and scrolls: the list
  says that the connection was lost, then searches again by itself.
- After a restart of Windows, while C:\ indexes, the status bar's service
  group says so, and the results complete by themselves.
- With the Settings dialog open, stop the service: the dialog stays usable,
  its Index page shows the failure, and the main window shows it behind the
  dialog.
- Settings > Index > Rebuild all shows the administrator shield and
  its tooltip. After Windows' permission prompt, each drive reads Indexing,
  then Live again, and `gozler --status` shows each rebuilt; saying no to the
  prompt changes nothing. Clicking it again while the drives index rebuilds
  them once more, not twice.
- Settings > Index > Dates created, then OK, shows the
  administrator shield on OK. After Windows' permission prompt, each drive
  reads Indexing, then Live; View > Columns > Date created then shows the
  dates File Explorer shows, and `gozler dc:today -dc` finds the files
  created today. Turned off again, the service's memory falls by about 8
  bytes an entry, and `gozler dc:today` exits 4 with a message that names
  Dates created.

## Running as administrator

- In Commander, open `C:\Windows\Prefetch`: a question offers Continue with
  the administrator shield. Cancel leaves the panel where it was. Continue,
  then Windows' permission prompt, replaces the window with one that Task
  Manager shows Elevated "Yes", in Commander, in that folder; saying no to
  the prompt leaves the first window as it was. The new window's title
  reads "Gozler (Admin)", and its taskbar button shows the shield,
  also after Explorer restarts. Show in Commander on a file found in that
  folder does the same and puts the cursor on the file.
- With the administrator window open, start Gozler from the Start menu: the
  administrator window comes forward, and no second window opens. Its tray
  icon answers clicks, also after Explorer restarts.
- Exit the administrator window while a panel shows `C:\Windows\Prefetch`,
  then start Gozler normally: the panel shows `C:\Windows`.
- A folder on a share that you may not open shows the message box, without
  Continue.

## The selection and its actions

- Open, Open file location and Properties act on the selected entries. Open on
  a folder and on a file uses the open commands, or shows it in Commander when
  they are empty.
- Copy followed by a paste in File Explorer copies the selected files; Copy as
  path and Copy name followed by a paste in a text editor give the quoted paths
  and the names.
- Copy 100,000 selected rows: Task Manager shows the window's memory rise by
  about 22 MB at most, the window stays responsive, and afterwards shows
  whether the clipboard's memory still counts in the window's private bytes.
- Drag a marquee over rows in the list: it selects them.
- Drop files from File Explorer and an archiver onto a folder result, including
  a right-button drop. Leave and re-enter while preview is pending; old feedback
  must not return. Own-list drops use precisely the entries dragged.
- Cancel a receiving drop while its source is slow, then close during another
  intake. The UI remains responsive, cancellation cannot restart the transfer,
  and synchronous sources keep their temporary files until file use ends.
- In a large scattered selection, request a command or context menu in the
  left panel, then activate the right panel while capture finishes. The command
  still acts on the left. Select all and Clear selection during row remapping
  take effect after its native update, rather than being overwritten.
- In a large folder or search panel, type quick-search text rapidly, including
  a character that matches nothing, then use Up, Down and Backspace. Escape or
  a newer mouse selection must prevent an older answer from moving the focus
  or reopening quick search.
- The labels the window shares with File Explorer, such as "Open file
  location" and "Copy as path", match File Explorer's wording.

## Panels and the Viewer

- Press `Enter` on a folder, and `Backspace`. The list keeps the old rows
  until the new folder's rows replace them in one step, and never shows empty
  in between. A folder that takes longer than 250 ms to list, such as a large
  folder or a share, shows the new folder with "Reading…". While the old rows
  still show, `Enter`, `Delete`, `F5` and `F6` do nothing, and quick search
  waits. `Backspace` pressed twice quickly goes up from the folder being
  opened, not from the folder still on screen (DESIGN.md: A panel).
- Rename the folder a panel shows from File Explorer: within 2 seconds the
  panel opens the nearest folder that exists. Repeat on a FAT or exFAT USB
  drive, where `FileIdInfo` may fail; the panel must still notice.
- Select all in a folder of tens of thousands of files and press `F8`: the
  panel stays responsive while the rows go.
- In a panel's list, `Alt`+letter starts quick search, and releasing `Alt`
  afterwards does not open the menu bar; `Alt` pressed and released alone
  still opens it. In a search panel's box, `Alt+L` reaches Look in, while in
  the list `Alt+L` stays quick search.
- Search in a panel in a folder reached through a junction or a mount prefix:
  the Folder column shows the right folder for each result.
- In the Viewer, `Esc`, `Q`, `F10` and `Alt+F4` close it, and the main window
  keeps its focused row, so `F3`, `Esc`, `Down`, `F3` walks through the files.
  A held `Esc` closes one Viewer only, and holding the `F3` that opened a
  Viewer neither opens its Find dialog nor finds a match. File > Exit closes
  every Viewer, and a second Viewer opens offset by the caption height.
- Memory and minimum width on the current build: run
  `docs/research/file-manager/scripts/stage7-memory.ps1` and
  `stage7-minwidth.ps1`, and write the figures into DESIGN.md "Memory budget".
  The last figures predate the Viewer, Compare and Multi-Rename.

## Settings

- Apply saves edited settings without losing the current page or focus. Switch
  the language and check the search and panel column headers.
- Show every page: its push buttons share one width, and the lists, tooltips,
  search highlight, Reset and Apply work. A page is made when it first shows,
  so a search typed before a page was shown must find it, and Show icons
  changed before a page was shown must apply to it.
- Apply and OK after an Include change, with the permission prompt accepted,
  declined and failing. While the prompt shows, the main window keeps working,
  and OK, Cancel, Apply and Reset are disabled.
- In Search, each open command runs for its own case, for Enter, double-click
  and Open alike. An empty Folders or Files box shows the result in Commander,
  and an empty File location box opens File Explorer. Show in Commander
  navigates to the selected folder, or shows the file's containing folder with
  the file focused.
- Total Commander fills
  `"C:\Program Files\totalcmd\TOTALCMD64.EXE" /O /A /P=L /L="%1"` into Open
  folders and Open files. Then Open on a folder and on a file opens it in
  Total Commander, and Open file location, left empty, opens File Explorer
  with the entry selected.
- After a restart of Windows with "Start when I sign in" on: with "Keep
  running in the notification area" off, the window starts minimized;
  with it on, Gozler starts in the notification area with no window, and the
  shortcut or the tray icon shows it. Turned off, the `gozler` value under the
  current user's `Run` key is gone. Turned off in Task Manager's Startup apps,
  the check box shows off; turned on again, Task Manager shows the entry on.
- After an earlier version added "Search with Gozler", File Explorer's menu
  on a folder no longer shows it once Gozler has started.
- With "Check for updates" on and an older version installed, the status bar
  names the newer release and its link opens the release page; off, Gozler
  makes no request (Resource Monitor's Network page shows none).

## The shortcuts and the tray

- With `Win+S` set, Windows Search does not open, Start stays closed and
  Gozler comes forward in Search, even after leaving it in Commander. Set a
  different shortcut for Show Commander and check that it always shows Two
  panels. Swap the two shortcuts, then clear one: each still shows its named
  mode, and the cleared shortcut stops working. The Keyboard page names Windows Search and warns that
  related combinations can be disabled and that Windows may need a sign-out.
  Explorer's `DisabledHotkeys` value gains `S` without losing other keys.
  Choose `Win+E`: `S` is restored before `E` is added, and the page names File
  Explorer. Clear the shortcut or uninstall: the prior value and its type are
  restored, including its absence; a key disabled before Gozler stays disabled.
  If another program changes the value meanwhile, its other keys survive.
  After terminating Gozler without normal exit, its next start recovers the
  saved registry change. Check Explorer's behavior after sign-out as well:
  the registry setting may outlast the live hook until then. Keys outside
  letters and digits keep the hook alone, and the page says so.
- Settings > Keyboard > Add… and Edit…, in dark and in light mode: the box has
  the ground of the page's other boxes. `Ctrl+K`, `Alt+F1` and `F9` show as
  pressed, and after `Alt+F1` the next key goes into the box too. `Backspace`
  empties it and disables OK, `;`, `Ctrl+;` and a paste stay out with a
  balloon, `Tab` leaves the box, and `Esc` cancels. While `F5` is held down,
  the balloon stays still. In Multi-rename, `Alt+Up` twice moves the row twice.
- The tray icon: a click and `Enter` show Search; its menu holds Show
  Search, Show Commander and Exit; it comes back after Explorer restarts; the first hide shows
  the notification once, and later hides show none.
- With Explorer unresponsive, show or hide the window, change the tray setting
  and Exit. The UI stays usable; tray cleanup does not delay settings writes.

## Background work and Exit

- Close during a search, an export, a folder read on an unresponsive share and
  a copy. The UI closes immediately; at next start its place and the interrupted
  operation are restored. Export cleanup may finish in the invisible process.
- Close while an administrator prompt is open for Include, Rebuild or a service
  fix. The UI closes immediately. Accepted changes finish if permission is given;
  settings persistence proceeds independently of that prompt.
- Restart Explorer while a copy runs: the taskbar button shows the copy's
  progress again.
- While Paste waits for another program, cancel it and navigate elsewhere.
  Late clipboard data cannot start the cancelled transfer or change its target.
- While another program holds the clipboard open, Copy and Paste leave the UI
  usable. Release it and check the pending command's result; cancel a waiting
  command and verify that it cannot publish or start a transfer later.
- Open Indexed folders on a sleeping volume, close and reopen it, then expand
  folders on another volume. The dialog stays usable, the independent volume
  lists, and the earlier dialog's results never enter the new tree.
- With a panel and Viewer open on a removable drive, attempt safe removal.
  An attempt while release is pending is denied without freezing the window;
  retry after closure succeeds unless another program holds the drive. Gozler's
  own veto leaves its handles closed. After Gozler consents, another program's
  veto restores the panel watch and Viewer. Also unplug the drive without a
  query and navigate away during release. Close during a pending read remains
  immediate.

## DPI and contrast

"Painting" in [the design](../DESIGN.md) says how the window paints.
Closing the architecture implementation did not mark these visual or
environment checks passed.

- In the normal light/system theme, resize both modes, drag the splitter and
  open the File operations page: controls leave no cleared or half-drawn areas.
- The window moves between monitors with different DPI, and the layout, the
  fonts and the icons scale with nothing else changing. The Settings dialog and
  its pages scale too.
- At 150 % DPI, and in high contrast, every screen passes the screenshot
  standard: no text is clipped or overlaps, margins and gaps follow
  `core::layout`, controls in a column share their left edge, two states never
  look the same, and the list's rows, header and selection look like File
  Explorer's.

## Dark mode on an older Windows

On Windows 10 1903 or later, or Windows 11 without the `DarkMode_DarkTheme`
visual style, with Windows' app mode dark:

- Gozler starts dark. The moon and View > Dark mode flip it to light and back,
  in an open Settings dialog too, with no light part left and no dark one. The
  title bar flips at the same moment.
- The status bar shows light text and icons, its dividers, a working Cancel
  and a moving and a measuring progress bar. Text too long for its part ends
  in an ellipsis, and its tooltip still shows.
- Settings > General and Files: the check boxes, option buttons and drop-down
  lists have light text. They change under the pointer, on a click and with
  `Space`; `Tab` shows the focus rectangle and `Alt` the underlines.
  A disabled one is gray.
- The scroll bars are dark in the results list, the Folders tree and Help >
  Search syntax, and so are the column headers, the drop-down lists, Match
  case and Match path, and the tooltips.

## The transfer summary in the status bar

- Copy a large tree. The summary shows the Copy icon (two pages with an arrow,
  not the clipboard icon), "Copy", the item count, the bar, the percent, the
  time left and the rates, without a box or a button. Nothing after the rates moves while the
  rate changes, and a Delete entry beside it does not move either. A rate that
  drops from "118 MB/s" to "0 bytes/s" shows "  0 bytes/s" with spare room in
  front, and shrinks to "0 bytes/s" after about 3 seconds.
- Click the summary: the File operations page opens. Click on the text, the
  bar and the icon: each works. A click on the indexing entry beside the
  summary does not open the page.
- Right-click the summary while a copy runs and is paused: Pause or Resume and
  Cancel. A copy younger than 3 seconds offers no Pause or Cancel yet. Once
  only kept files are left it offers Report. Choose each item.
- Narrow the window: the file rate goes first, then the byte rate, the
  time left, the percent and the bar. Do this in light, dark and high contrast, and at
  another DPI.
- Hover the summary: its tooltip names the activity, and "Show File
  operations."

## The File operations page

- **P1.** Start copies on two pairs of disks, then a third that needs one disk
  of each pair. The two run at once, and the third names both copies.
- **P2.** Select two waiting copies to a USB stick and press Run first. Both
  finish before the copy that they displaced goes on, and it goes on by itself.
- **P3.** Press `F5`, `Enter` on a large folder at once. The copy starts, and
  nothing waits for the numbers.
- **P4.** Copy a film above 4 GB and a small file to a FAT32 stick. The film has
  no check box and says why, and the small file arrives. Untick and tick the
  small file with a click and with the space bar.
- **P5.** Copy a folder over an older backup of it. The replaced and kept counts
  are what the copy then does, and the drive loses about what Uses said.
- **P6.** Copy a folder while Excel has a file in it open, then press Retry on
  the File operations page. Unlock opens, and the file arrives in its own
  subfolder.
- **Recent folders.** Copy one file to `D:\Archive`, typed without the last
  `\`, and another to a second folder. The next `F5` opens with the other
  panel's folder selected, and the arrow of the To box lists both folders,
  the second one first. Picking one changes the lines below. `Shift+Delete`
  in the open list removes a folder, also after a restart. `F6` on one file
  still opens with only the name selected, without its extension.
- **P7.** Copy files that only an administrator can read, from two drives that
  no other operation uses, while a large copy runs on other drives. Retry shows
  the shield, and its tooltip says that Windows asks. Press it, and leave
  Windows' question open for a minute: the row says "Waiting for permission",
  and the large copy goes on. After Yes the files arrive, and the large copy
  never stopped. Then do it with a large copy that uses one of the same drives:
  it goes on while the question is open, waits while the files run, and goes on
  right after them. Answer No once: the row says how many files were not tried,
  and they stay on the list.
- **P7, a delete.** Delete a file that only an administrator may delete. No
  dialog opens: the page opens on Failed by reason, and Retry with the shield
  deletes the file. Gozler does not restart.
- **P8.** Open the page in dark mode, in high contrast and at 150%. Nothing is
  cut, and the arrows and icons are visible. On the drive cards the arrows have
  smooth edges, the numbers, units and percentages stand in columns, and a
  change of the theme while a copy runs gives the arrows their new color at
  once. In high contrast the arrows have the color of the text, and the higher
  percentage is still bold.
- **P9.** Let a copy with a locked file end while another program is in front,
  once with "Keep running in the notification area" on and once with it off.
  Windows shows a notification, the taskbar button is red, and a click opens
  Failed by reason on that copy. With the setting off, the icon goes with the
  notification. Then let a second copy fail before the first notification
  closed: the new one counts the files of both, and its icon stays while it
  shows.
- **P10.** Exit with failed files listed, and start Gozler again. The status bar
  shows the warning, and the files are listed.
- **P11.** Retry a locked file while a large copy runs on the same drive. The
  copy waits, the file arrives, and the copy goes on right after it.
- **P12.** Copy one large film to a hard disk, then 10,000 small files. The card
  is green for the film and red for the small files.

## Slow window tasks

- On a sleeping disk, typing a Location uses its last observation; F5 refreshes
  it. With a share offline, Enter, F3 and Properties leave the UI usable. Pull a
  USB drive during a read; Settings > Index and Service stay usable
  with the drive asleep or offline.
- Check focus after Enter, Esc, Tab and a mode switch, including while work is
  pending. A cancelled folder recovery stays on Retry when another operation ends.
- Sort Search by Writes while a program writes files, with two rows selected
  and a third focused: every 3 seconds the rows take their new order with no
  flash, no "Searching…" and no jump of the scroll position, and the
  selection and the focus stay on the same files. A right-click menu held open
  over the list sees no change until it closes.
- In each panel, choose Writes, Written, Files, Folders, Date created and
  Attributes from View > Columns and from a right-click on the header: the
  columns appear in one redraw, fill with values on an indexed drive, stay
  empty on a USB drive, and come back after Exit and start. Sort a folder
  panel by Writes while a file in it is written: its row keeps its value
  while the watch reports the write.
- Use a debug build normally for a day, then inspect `ui-slow.log`, which a
  release build does not write. File one issue
  per distinct message and cause, adding repeats to the existing issue. A sent
  message acknowledgment alone does not prove posted input was processed.
- Leave a search, selection or folder read waiting on an unavailable source.
  After three seconds its own area offers Waiting and Cancel. Cancel or Esc
  stops that read; a running copy or export continues. Retry of a cancelled
  folder uses its retained path, and a late old reply cannot restore it.
- Open a file from a slow share, then seek beyond the cached Viewer page.
  Waiting and Cancel use the existing message and button; a later block wait
  keeps the document visible. Cancel survives resizing, and navigation can
  request another block. Check the compact row at narrow widths and high DPI.
- Delay a Settings request or accepted save. Settings owns its waiting message;
  accepted saves have no Cancel. A current-page preview or program search can
  be cancelled without stopping a fix or applying a buffered old answer.
- Close and reopen Indexed folders while a listing waits. Its hint names the
  current session's path and Cancel ends only that session.

## Multi-Rename

- Gozler's and Total Commander's Multi-Rename side by side on the same
  files: the band of fields, the captions, the columns and the bottom row
  match, apart from the departures that DESIGN.md's "Multi-Rename" names.
- Every `Alt` key of Total Commander's dialog moves to the same field in
  Gozler's.
- Narrator reads "Match case" on `^` and "Next step" on the arrow button
  left of Start!.

## The copy, move and delete engine

- With one folder selected, F5 opens Copy with Copy as the default. Mirror
  and Sync stay at the left, Copy and Cancel at the right, on one line at
  each DPI and in each language. Enter from the destination box copies.
  Mirror and Sync start without another dialog; only Mirror deletes extra
  files, inside the selected folder's destination, leaving siblings alone.
  A file or multiple selection disables the extra actions; F6 hides them.

- Copy over a backup while a program has a newer file locked. The file is
  listed, and the backup's old file is still there.
- Press Run first on a waiting copy, then on the one that it stopped. The one
  pressed last runs.
- Copy one folder with very many files. The first files are there at once.
- Copy from the SSD to a USB stick, then start a second copy on the SSD. Both
  run.
- Copy a folder that holds a folder link. The bar reaches its end.
- Open a waiting transfer's context menu, including by right-clicking a row
  that was not selected. Move up and Move down update while the native menu
  stays open; choosing one moves that row only when Queue still allows it.
- With a large restored transfer queue, resize or change DPI during population,
  scroll after it finishes, and reorder a waiting operation. Rows retain their
  operation identity; only the queue list waits during a structural replacement,
  and card Cancel remains usable. A large nontransfer failure report opens
  without populating every native row; its visible paths and tooltips agree.
- Select a different queue row and immediately use Delete, Enter or the reorder
  keys while its card is still updating. List commands target the selected row;
  Cancel on the displayed card continues to target that card's operation.

These need a second disk, a share, a USB drive, OneDrive or an elevated run.
`crates/gozler-fileops/examples/measure.rs` runs the measurements, elevated,
and its rows go into `docs/BENCHMARKS.md`. The decisions named here are those
of [DESIGN.md](../DESIGN.md), "The copy, move and delete engine".

- The measurement's copy cases between two disks: on a hard disk with two
  partitions, where the ring's hard-disk profile should help most, and to a
  USB drive; and a small-file copy to a share with 1, 2 and 16 workers,
  which also times the listing of each destination folder there. Their
  winners replace Automatic's hard-disk, USB and share values
  (D7).
- Showing the current file costs one allocation and one lock for each file
  copied or deleted. The measurement's small-file copy and a delete of the
  small tree, compared with the "Stage E" rows in `docs/BENCHMARKS.md`,
  show whether that cost is visible.
- A move across volumes, for example to a USB drive: the sources go, the
  progress shows bytes, and a cancel leaves each file in one place.
- A copy from a share whose server is switched off during the copy: the
  operation shows Cancelling until the share times out. Exit closes the UI
  immediately; essential recovery can finish in the invisible process, leaving
  the copy Interrupted for the next start.
- A copy to a FAT32 USB drive of a folder with a file over 4 GiB and a
  symbolic link: the file and the link are listed as failed at once, with
  Windows' reasons ("The file size exceeds the limit allowed" and "The request
  is not supported"), after the other files copy, and no empty folder stays
  where the link was. Repeat on an exFAT drive, which takes the large file.
- A delete of a tree with read-only files on a FAT32 USB drive, which takes
  D1's classic fallback.
- A copy of a folder symbolic link and of a file symbolic link by an
  elevated Gozler, which holds the right to create them, and by Gozler
  without elevation with Developer Mode off: each arrives as the same link,
  or is listed with `ERROR_PRIVILEGE_NOT_HELD` (the spec's "Not verified").
- One share folder reached through two drive mappings: a copy from one into
  the other is refused as a copy into itself (D12).
- A move to another drive of a OneDrive folder whose files are only in the
  cloud: every file arrives with its data, and the source folder goes only
  after its files (the spec's "What an operation receives", the second
  handle).
