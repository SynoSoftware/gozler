# A warning when ntfs.sys leaks memory

Not scheduled. Delete this file when the work is done: its rules move into
`docs/DESIGN.md` ("Wear alarm", "The SSD wear page", "Status bar") and the
help.

## Problem

A Microsoft bug in `ntfs.sys` and `bindflt.sys` (both updated 2026-10-14) can
make the driver keep nonpaged pool memory under the pool tag `NtFC` and never
free it. On the owner's PC it reached 7,950 MB in 98.8 hours (23.7 million
allocations, against about 100 right after a boot). The PC slows down and the
person cannot see why. Only restarting Windows frees the memory.

gozler already warns about hidden machine problems with the wear alarm, and
it already shows machine facts in the status bar. This work adds the driver's
memory to both: a warning, and a figure in the status bar.

## Decisions

Fixed by the owner:

- A check box on Settings > SSD wear, under "Warn me about runaway folder
  copies", for the warning.
- No second check box. The status bar's memory group, which Settings >
  General's "Show memory use in the status bar" already controls, gets a third
  figure: the memory the driver holds, beside the service's and the window's.
- The installer's "alerts" option also turns the warning on and off. The
  installer's logic does not change. Its two text lines do (see "Installer
  text").
- Fresh installs: the warning on.
- The wire changes as additions (`PROTO_VERSION` stays).

Settled by two independent architects and a debate between them. They agreed
on every item below except the four marked "decided here", where each
architect adopted the other's position, so the code decided:

| Part | Decision |
|---|---|
| Subject | The warning is a seventh warning of the wear alarm, not a new request or a new window. |
| Sampling | One always-running sampler in `gozler-daemon/src/alarms.rs`: every 5 minutes, on the blocking pool, `pool_tags` then `nonpaged_bytes`. It stores the latest bytes in one place (`Mutex<Option<u64>>`; `None` after a failed or malformed read) and runs the warning check on each sample. It has no "a window watches" gate: the leak is a fact about the machine, and a status request does not say whether a window shows the figure. Cost: 288 calls a day on every PC, each one system call with a 200 to 400 KB buffer freed at once. The status reply and the warning never read the pool themselves. (Decided here.) |
| Request | `WearLimits::ntfs_memory: bool`, sent only when true. It decides only who gets the warning; the service owns the levels and sends no limit to check. (Decided here.) |
| Levels | `alarm::NTFS_MEMORY_LEVELS`: 256 MiB, doubling to 64 GiB. The existing `Levels` and `Warnings` re-cross rule warns again at each doubling and the row updates in place. A single limit would show "1 GB" while the leak grows to 8 GB. (Decided here.) |
| Reply | `Alarmed::NtfsMemory`, a unit variant, sent only to a request that has `ntfs_memory` (an addition under rule 6). `Alarm.value` is the bytes held, `limit` the level reached. No `driver` or `tag` field: there is one leak. (Decided here.) |
| Parser | `gozler_core::pool::nonpaged_bytes(bytes, tag) -> Result<u64, Malformed>`. It owns the layout of the pool tag table; `alarm::NTFS_TAG = *b"NtFC"` owns which tag leaks. Rows start at offset 8, `NonPagedUsed` is at +32 (x64 only). A missing tag is 0. It measures bytes, not allocations minus frees, because those counters are 32-bit and wrap. |
| Win32 call | `gozler_winfs::pool_tags() -> Result<Vec<u8>, WinError>`: `NtQuerySystemInformation` class 22 through `raw-dylib`, as `cache.rs` does. It grows the buffer on `STATUS_INFO_LENGTH_MISMATCH`, caps it at 16 MiB, and asserts 64-bit. It returns raw bytes. |
| New watcher | A leak is a state, not an event. A window that starts after the crossing must still hear it. A run-0 reply also carries leak crossings that are still over and numbered at or below `highest` (`Warning::is_over`, one predicate in `wear::answer`). Without this, Apply, a restart of Gozler or a quick sign-out never shows the leak again, because `KEPT` (60 s) keeps the watch alive. |
| Status | `DaemonStatus::ntfs_memory: Option<u64>`, read from the stored value, skipped when `None` (rule 1). An older window ignores it; an older service leaves it out, so the window shows no part. `--status` does not print it: its output is a command-line contract. |
| Memory figure | The service measures how much memory the driver holds; it cannot know whether that is a leak, so the figure never says "leak". It is the memory group's third figure, in the same form as the other two: a label, the size, and an icon before it while icons show: "NTFS 134 MB", beside "Service 380 MB" and "UI 45 MB". It shows whenever the group shows, so a person who wants to see memory sees all three, and there is no setting of its own. It is "—" while the service does not answer or sends no value (an older service, a failed read), as the other two are. The status poll already runs while the group shows, so no poll is added. |
| Figure state | The icon carries the state, and only the icon (`icons.md`: only the icon carries a status colour; the text stays in the primary text colour): normal below `NTFS_MEMORY_LEVELS[0]` (256 MiB, where the warning starts), yellow from there, red from `alarm::NTFS_MEMORY_HIGH` (2 GiB). Yellow reuses the warning's first level, so the figure and the warning cannot disagree. A pure function in core gives the state from the bytes; the window maps it to the icon's colour. With icons off the figure has no icon and so no colour; the warning still tells the person. |
| Figure parts | `core::captions::MemoryCaptions` gets `ntfs` and `ntfs_tip`; `MemoryWidest` gets the figure's widest forms ("NTFS 99.9 GB" in each language), so the part does not resize as the value grows; `core::layout::MemoryWidths` and `MemoryLayout` get a third rect, and the width list `StatusLayout` builds from `memory` gets a third entry. The order from the left is NTFS, Service, UI: from the machine to the window. Each part keeps its width at any window width, as the other two do. `app::status_bar` sets the text, tooltip and icon in place and changes the icon only when the state changes, never on each poll. `win::controls::status_bar::set_icon` takes the glyph's colour as a parameter (today it always draws `COLOR_BTNTEXT`; `glyph_icon` already takes a colour); the other two figures pass `COLOR_BTNTEXT`. No owner draw: the status bar draws the icon. The yellow and red come from the window's existing status colours, or system colours in high contrast; the implementer checks what exists before adding any. The glyph is one from the app's set; the implementer picks the one that fits and adds none unless none fits. Tooltip: what the driver holds, and at yellow and red that only restarting Windows frees it. |
| Settings state | `WearAlarm.ntfs_memory: bool`, saved in `wear_alarm` as `"ntfs_memory"`. A missing key follows the saved `disk_week` line, so an upgrade keeps an earlier "alerts off". `limits()` is the only place that builds the request. |
| One list | `Choices::wear_warnings()` lists the page's seven warnings once. `watches_wear` and `turns_on_wear` use it. |
| Installer | `WearAlarm::alerts()` (disk week or leak on) and `set_alerts(bool)` (sets both) are the one mapping. `setup_answer` bit 2 and `save_setup_choices` use them. `SetupChoices::disk_warning` becomes `alerts`. |
| Warning window | Title "Warnings" (was "SSD wear"). The lead text is built from the rows that exist: the write sentence for a write or copy row, a leak sentence for the leak row, then "Select one and choose Show to see it." One derived query on `core::wear::Warnings`, no stored state. The leak row: name "ntfs.sys", kind "Driver", amount, level; Show off. (Decided here.) |

Rejected, with the reason:

- A sixth `WearLine`: it means check box, number box and range. This warning
  has no number, so `range()`, `refused()`, `fill_wear` and the saved value
  would each special-case it.
- A bool in `Choices` next to `warn_repeats`: four places would read it
  (`follow_wear`, the change test in `apply_choices`, Reset, `limits()`).
- The window samples the pool, or the status handler reads it on each
  request: a 200 to 400 KB query every 2 seconds for a value that changes by
  about 6 MB a day, and a second place that reads the bytes.
- A separate request for the amount, or the amount as text on the Settings
  page: a second path for the same number, and a hung disk query could hold
  it back.
- Keeping the sampler gated, with a flag in the status request: a request
  field and a second gate to save 288 cheap calls a day.
- A table of known leaks, a `Tag` newtype, a data-carrying variant: one case
  exists.
- A neutral title with one neutral text for every row: it drops the
  explanation from the rows that need it.

## Rules the change must follow

- The window never waits: the sampler runs in the daemon; the warning reaches
  the window through the held `Request::Wear`, the figure through the status
  poll the window already makes. No new thread, timer or request.
- Partial answer: a failed read stores `None`, shows nothing new and keeps
  what the window already shows; a missing row is 0 bytes.
- `docs/COMMENTS.md`: no count in a comment unless a test asserts it. The
  measurement above goes in `docs/DESIGN.md`, not in a constant's comment.
  Naming: `ntfs_memory` counts only the `NtFC` tag, not all of the driver's
  pool; the doc comment says so.

## Installer text

The owner chose the caption (option 3). Two text lines in
`installer/Setup.iss` change; no logic does.

- `DiskWarning=Warn me about SSD wear and file system problems%nHeavy writes, and Windows memory that the file system does not free. Warnings come only while the app runs.`
- `SelectComponentsLabel2`: "Standard warns about heavy SSD writes" becomes
  "Standard warns about SSD wear and file system problems".

## Stage plan

One implementer keeps the context through all of it. No build runs: the owner
starts every build.

1. **gozler-core.** `pool.rs` (new) and `lib.rs`; `alarm.rs` (`NTFS_TAG`,
   `NTFS_MEMORY_LEVELS`, `NTFS_MEMORY_HIGH`, `Warning::is_over`);
   `proto/types.rs` (`WearLimits::ntfs_memory`, `Alarmed::NtfsMemory`,
   `DaemonStatus::ntfs_memory`).
2. **gozler-winfs.** `pool.rs` (new) and `lib.rs`.
3. **gozler-daemon.** `alarms.rs` (the always-on sampler, the stored value,
   `check_ntfs`, `reported`); `wear.rs` (`own_limit` returns `None`,
   `path_bytes` 0, the run-0 rule in `answer`); the code that builds the
   status reply (the field).
4. **gozler-ui core.** `core/settings.rs` (`WearAlarm.ntfs_memory`,
   `alerts`, `set_alerts`, `wear_warnings`), `core/startup.rs`,
   `core/wear.rs`, `core/layout.rs` and its tests (the memory group's third
   part), `core/captions.rs` and `core/captions/status.rs` (`MemoryCaptions`,
   `MemoryWidest`), the model's status (the figure beside
   `service_working_set`).
5. **gozler-ui app and resources.** `app/mod.rs`, `app/settings.rs` (the
   warning's check box), `app/status_bar.rs`, `win/controls/status_bar.rs`
   (`set_icon`'s colour), `app/main_window/wear.rs`, `ids.h`, `gozler-ui.rc`
   (the check box under the copy warning with the divider, Disk health heading
   and list down 14 DLU; the lead text three lines high), `en`, `es`, `nl`,
   `tr` JSON.
6. **Docs and installer text.** `docs/DESIGN.md`, `installer/Setup.iss`.
   `CONTEXT.md` gets an entry only if a new word needs one.

Other sessions hold uncommitted edits in `en.json`, `es.json`, `nl.json`,
`tr.json`, `docs/DESIGN.md` and possibly `core/layout.rs`. Edit only the
lines of this change, with the Edit tool, and do not stage or commit.

`docs/DESIGN.md` changes: six limits become seven (a table row); a "Driver
memory" bullet (tag, bytes, levels, the sampler, the run-0 rule); the sentence
that calls a new `Alarmed` kind a break (rule 7) says that one sent only to a
request that asks for it is an addition (rule 6); the measurement (7,950 MB,
98.8 hours, 23.7 million allocations, about 100 after a boot; 8 MB after the
restart of 2026-11-11 and 134 MB on 2026-12-02) in the Wear alarm section;
the installer lines about the "weekly SSD alert"; "The SSD wear page" (the
check box, the window's title and text); the status bar's Memory row and the
sentence about the poll (a third figure, its state); the cost
paragraph (one call every 5 minutes on every PC).

## Tests

Each test names the failure it watches.

1. `core::pool` fixture: two rows, `NtFC` on the second with different numbers
   at +24, +28 and +32; assert the +32 value. The same buffer without `NtFC`
   gives 0. *Watches:* rows read from offset 4, or the allocation count shown
   as bytes.
2. `core::pool` proptest: arbitrary bytes and counts return a value or an
   error and never panic; a count longer than the buffer is an error.
   *Watches:* kernel bytes that panic the service (AGENTS.md "Return errors
   from untrusted input").
3. `gozler-daemon` wear: after `check_ntfs` crosses, a request without
   `ntfs_memory` gets no `NtfsMemory`, also on a first request; a request with
   it gets one; a run-0 request gets a crossing that is still over, and the
   next `Above(highest)` request gets none; a crossing no longer over is not
   reported. *Watches:* an older window that cannot decode the variant; a
   window that starts after the crossing and never warns, or warns twice.
4. `core::settings`: a saved `wear_alarm` without the key loads off when
   `disk_week` is off and on when it is on. *Watches:* an upgrade that turns
   on a warning the person declined at install.
5. `setup_answer` (existing test, updated): drive it with `set_alerts`; a
   saved state with only the leak on answers bit 2. *Watches:* Setup showing
   "alerts" cleared while a warning is on.
6. `core::wear`: the lead text's reasons are write only, leak only, both.
   *Watches:* a memory row under text about SSD writes.
7. `core::layout` (the existing memory-group cases, extended): with the group
   on, the three parts do not overlap each other, the totals or the size
   grip, at each dpi and stretch; with it off there is none. *Watches:* a
   third part that overlaps its neighbours or the grip.
8. The icon's state (a pure function in core): just below the first warning
   level is normal, the level itself is yellow, just below 2 GiB is yellow,
   2 GiB is red. *Watches:* an icon that turns yellow at another point than
   the warning starts, or red too early or late.

Existing tests to update: the defaults test for new settings
(`new_settings_watch_frequent_file_writes_and_weekly_disk_writes`).

No test for the level constants, the enum's JSON round trip or the winfs call.

## Unverified until the owner builds

- That `NtQuerySystemInformation` class 22 answers from the service and how its
  returned length behaves.
- That `raw-dylib` links the declaration, and the JSON of the unit variant
  inside `Alarm`.
- The moved layout of the SSD wear page, the three-line lead text, and the
  NTFS part's width in es, nl and tr.

## After install (owner)

- Settings > SSD wear shows the warning's check box under the folder-copy
  warning, on by default on a fresh install. The page, the Disk health list
  and Reset still fit. Settings > General has no new check box.
- With "Show memory use in the status bar" on, the status bar's right end
  shows "NTFS 134 MB" (`pool.csv` shows 134 MB on 2026-12-02), "Service" and
  "UI", each after its icon, within 5 minutes of the service starting. The
  NTFS icon is normal at 134 MB, yellow from 256 MiB and red from 2 GiB; the
  text never changes colour. With the setting off none of the three shows.
  With icons off no icon shows and the labels stay. Nothing flashes, moves or
  resizes while the figure grows, and with the service stopped the figure
  shows "—". The yellow and red icons are readable in light, dark and high
  contrast themes. The tooltip names what the figure is.
- At a narrow window the three figures keep their places and the totals give
  up width first.
- The setup's "alerts" choice, cleared and ticked on an upgrade, clears and
  ticks both the weekly disk limit and the warning box; leaving it unchanged
  keeps a box you set by hand. The memory figures are not touched by it.
- With the warning box on, Gozler's warning window is titled "Warnings". On a
  PC whose NtFC passes 256 MiB, the row appears with the amount and level,
  updates in place at the next doubling, and appears again after Gozler
  restarts. A leak cannot be made on demand; the unit tests stand in for it.

## Decisions for the owner

- The window title "Warnings" shows on the taskbar button without the
  product's name. Keep it, or use "Gozler warnings".
- The level 256 MiB for the warning. The leak was about 80 MB an hour before
  the 2026-11-02 fix, so the first warning came about 3 hours after a boot.
  Since the last restart (2026-11-11) NtFC grew from 8 MB to 134 MB, about 6
  MB a day (the `pc-watch` log, read 2026-12-02), so this PC would reach 256
  MiB in about 3 weeks. One constant to change.
- The icon turns yellow at 256 MiB (the warning's first level) and red at
  2 GiB. The 2 GiB is a guess: the owner's PC slowed at 7.9 GB, and nothing
  is known below that. One constant to change.
- With icons off, the NTFS figure has no icon, so no yellow or red. The
  warning still tells the person. Keep it so, or give the text a state too
  (which breaks the rule that only the icon carries a status colour).

## Follow-up (separate work)

The disk-week warning has the same gap as the leak had: a window that starts
after its crossing does not hear it. File a GitHub issue when this work is
done.
