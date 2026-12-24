# Wear alarm: a day limit, and who wrote

The wear alarm gets a limit for one day of a disk. It warns when a disk wrote
much more in 24 hours than on its usual days, and the warning names the
programs that wrote the most in that time, also those that ran for seconds.

The reason is one day on the owner's PC. From 21 to 22 December 2026 the disk
wrote 148 GB, against 51 to 73 GB on each other day of that week. No warning
came, and nothing could say who wrote. The week was 517 GB, far under its
limit of 1,400 GB.

A GB here is 2^30 bytes, as the window shows sizes.

## Schedule

**The owner approved stages 1 and 2 and the sketch on 23 December 2026.**
Their code is written. Stage 3 waits for its capture. Each
stage is useful alone.

| Stage | What the person gets | Needs |
|---|---|---|
| 1 | The day limit, and the Usual day column | approved |
| 2 | The programs in the warning, from the 5-minute samples | 1 |
| 3 | The programs that ran only between two samples | 2, and the capture below |

One implementer keeps its context through the stages and fixes the review's
findings. One reviewer reads and reports. Each stage moves its rules into
`docs/DESIGN.md`, adds its texts to all four catalogues, and adds what only
the installed service can show to [ui-after-install.md](ui-after-install.md).

## What this alarm does not catch

It would not have caught the copy tests that wrote 890 MB per run. 81 runs in
a month are about 70 GB, or 2 to 3 GB a day, on a disk that writes 58 GB on a
usual day. The tests would show in the program list only on a day when the
disk crosses its limit. 81 runs in one day would be about 70 GB in the list.

It also cannot say who wrote the 148 GB on 21 December. No program totals
were kept for that day.

## Decisions for the owner

1. **The sketch** below: one new line, one new column, and program rows under
   the disk in the warning.
2. **The defaults:** on, at 2 times the usual day, and never under 100 GB.
3. **Stages 1 and 2 now, and stage 3 only after its capture.** Stage 3 finds
   the programs that ran for seconds, which this plan started from, but it
   also brings the most drawbacks below. Without it, the warning names
   every program that a 5-minute sample saw, and says that short ones may be
   missing. On a PC that builds code those can be the largest writers, because
   compilers and tests end within seconds or minutes. So the capture should
   come soon after stage 2.

## Drawbacks

**Speed.** Searches, the index and the journal do no new work. The new work is
in the background of the service:

- Stage 1 adds a few sums to a read that already runs every 5 minutes.
- Stage 2 adds up each program's day after the processes are listed. That
  listing starts to run by default. It already runs on the owner's PC, where
  the program limit is on; 366 processes ran there on 23 December 2026.
- Stage 3 makes Windows write one event each time a program starts or ends. A
  build that starts thousands of programs pays it each time. The cost is
  expected to be far below the cost of starting a program, but **it is not
  measured**.

**Memory.** Stage 1 adds under 1 KB for each disk. Stage 2 adds about 180 KB
for 300 programs, and about 2.8 MB when its table is full. The service used 303 MB on the owner's
PC. Stage 3 adds 64 to 256 KB of memory that Windows cannot page out, where
662 MB was in use.

**What can go wrong:**

| Drawback | Stage | What limits it |
|---|---|---|
| A large download or a restored backup warns, although nothing is wrong | 1 | at least 100 GB, and at most one warning in 24 hours for each limit, also after a restart of the service |
| One long job can warn on two days: what it wrote after the first warning is still in the last 24 hours a day later | 1 | the amount shown is true |
| A disk crosses its limit at night and the PC restarts before anybody looks: that warning is not shown again | 1 | the week limit; the service cannot know whether somebody saw the warning |
| A disk that writes much for 4 days of 7 makes that its usual day, and the day limit goes silent | 1 | the week limit |
| The programs' amounts are not SSD bytes. A program that wrote to a hard disk or a pipe can stand first | 2 | the text above the list says so; no amount can be made exact |
| Writes through a file mapped into memory are not write calls, so their program can be missing from the list | 2 | nothing |
| The programs are those of the moment the limit was crossed. One that writes later is not added | 2 | nothing |
| Microsoft does not document the event's fields and can change them | 3 | an unknown version counts as lost, and the warning says that programs may be missing |
| The session takes 1 of about 64 in Windows, and 1 of 8 for this provider. With all 8 taken, a diagnostic or security tool gets no process events | 3 | nothing; Microsoft advises against sessions on customers' machines for this reason |
| After a crash of the service the session goes on without a reader, and Windows can then buffer its events on the disk | 3 | Windows limits that buffer, and the next start of the service stops the session |
| Short programs also count for the hourly program limit, so it warns more often | 3 | it is then right more often; the limit is off by default |
| New `unsafe` code, a parser, a thread, and rules that join events with samples | 3 | the capture first, and stage 3 as its own commit |

A new window with an older service gets no wear warning at all until the
service is updated, because the service refuses the whole request. The setup
installs both together, so only a developer meets this.

## Part 1: the day limit

### The comparison

- **The day is the last 24 hours,** not a calendar day, as the hour and the
  week of the other limits are. A job that runs over midnight stays in one
  day, and the service needs no time zone.
- **The usual day is the middle value of the disk's last days.** `DiskWrites`
  already saves 8 daily totals for each disk, so there are up to 7 differences
  between two neighbours. Sorted, the usual day is the one at `len / 2`: the
  middle one, or the higher of the two middle ones.
- **The middle, not the average,** because one bad day would raise the average
  and hide the next bad day. Up to 3 bad days of 7 leave the middle value on a
  normal day. A disk that writes much every day makes that its usual day, and
  the week limit then watches it.
- **The limit is the usual day times the person's number, and at least
  100 GB** (`alarm::DAY_FLOOR`, 5 times `TYPICAL_DAY`). Without a lowest
  value, a disk that writes 3 GB a day would warn at a 10 GB download. 100 GB
  a day is half of what the default week limit allows for each day.
- **A saved difference is never shorter than 24 hours.** It is longer when the
  PC was off or no window watched the limit. It is not divided by its length,
  because the service cannot tell a PC that was off from writes nobody
  watched. So it can only make the usual day too high, and the warning late.

The seven saved days of the owner's disk, read on 23 December 2026:

| Day from 10:54 local time | Written | Times the usual day before it |
|---|---|---|
| 16 December | 58.2 GB | not known yet |
| 17 December | 51.4 GB | not known yet |
| 18 December | 72.0 GB | not known yet |
| 19 December | 58.3 GB | 1.0 |
| 20 December | 56.5 GB | 1.0 |
| 21 December | 147.9 GB | **2.5** |
| 22 December | 73.0 GB | 1.3 |

At 2, only 21 December warns: its limit is 116 GB. At 3 the limit is 175 GB
and the alarm stays silent, as it did. This is one week of one PC, so the
number stays the person's to change.

### A short history

- **Under 3 whole days, the limit does not warn.** The first days on a new PC
  or a new disk are installs and restored files, so a warning then would
  nearly always be false. The week limit still watches.
- **The page says so meanwhile:** Usual day shows "Not known yet".
- An existing installation has its 8 samples already, so the limit works from
  the first sample after the update.

### Where the last 24 hours come from

Every 5 minutes `check_disks` already reads each disk's total. `DiskWrites`
also keeps one total an hour in memory, at most 25 for each disk, not saved.
The last 24 hours are the newest total minus the oldest one, hourly or daily,
that is at most 24 hours old. The week already works this way over 7 days, so
one function serves both.

After a restart of the service the hourly totals are gone, and the 24 hours
start at the last daily total. So the value can be too low for a day, never
too high. The registry is written once a day, and when a crossing starts or
ends.

### Owners

| Fact or rule | Owner |
|---|---|
| Daily and hourly totals, the last 24 hours, the usual day | `alarm::DiskWeeks`, renamed `DiskWrites` as its registry value is; the saved form stays |
| The limit in bytes, with its lowest value | `alarm::day_allowance(factor, usual)` beside `week_allowance` |
| Which numbers the windows ask for | `alarm::Watched::disk_day`, a `Levels` of factors |
| Which disks are over it, and re-arming | `State::day_warnings` in `gozlerd`'s `alarms`, a `Warnings<String>` by `disk_key` |
| The bytes, the usual day and the programs at a crossing | `WatchedDisk::day` there, beside `since` |
| The time and the limit of a crossing, across restarts | `alarm::Crossing`, saved with the disk's samples |
| The line in Settings, its default and its range | `core::settings::WearLine::DiskDay` |

The limit differs for each disk, so `check_disks` reads how many times its
usual day a disk wrote (`alarm::times_usual`) and compares that with the
watched factors. A limit in bytes would rise with the usual day and warn again
of the same day.
`sample_disks` runs while the week or the day limit is watched. The day is a
state, as the week is: a window that starts while a disk is still over its
limit hears of it. A crossing stands for 24 hours, also when no window watches
meanwhile, and the service saves its time and limit, so a restart does not warn
again.

## Part 2: who wrote

### Totals for a day

- **`alarm::Programs` keeps 24 steps of an hour beside its 12 steps of 5
  minutes,** in the same row, filled by the same call. The hour limit reads
  the 12 and the day warning reads the 24.
- A row leaves when its 24 hours are empty. A row is 288 bytes and its path,
  so with its hash table 300 programs are about 180 KB, and the table's 4,096
  rows about 2.8 MB.
- **A full table drops the program with the least bytes in the day.** Today it
  ignores each new program. With rows kept for a day, installers and build
  scripts could fill it and hide the one that matters.
- The table runs while a window watches the program limit, or the day limit on
  a PC with a disk that reports its total,
  and starts empty. `Programs` records when it started, because the warning
  says so.
- When a disk crosses its day limit, `check_disks` copies the 5 programs with
  the most bytes in the day into `WatchedDisk`, after it listed the programs
  once more, because the last minutes often hold the bytes that crossed the
  limit. They then belong to the moment
  the warning names, as its amount does.

**There is no day limit for one program.** The counter includes other disks,
network drives and pipes, so a day of it says little about an SSD. The disk's
own total decides that there is a warning, and the programs only explain it.

### Programs between two samples

`Programs::sample` misses a process that starts and ends between two samples.
It also loses what any process writes between its last sample and its end.
Windows reports both in the provider `Microsoft-Windows-Kernel-Process`:

| Question | Answer | Source |
|---|---|---|
| Does the stop event hold the bytes? | Yes: `WriteTransferKiloBytes`, 32 bits, in versions 1 and 2 | the manifest on this PC |
| On which Windows? | Version 1 is in Windows 10 1511, version 2 was added by Windows 11 at the latest. Windows 10 1507 was not checked | [published manifests](https://github.com/jdu2600/Windows10EtwEvents), not Microsoft's |
| Is the stop event's `ImageName` a full path? | **Not documented, so not assumed.** It is an ANSI string there and a Unicode string in the start event, which suggests a short name and a path | the manifest |
| Is each event delivered? | No. Windows drops events when the session's buffers are full, and counts them in `EventsLost` | [EVENT_TRACE_PROPERTIES](https://learn.microsoft.com/windows/win32/api/evntrace/ns-evntrace-event_trace_properties) |
| May the service start a session? | Yes, as LocalSystem | [StartTrace](https://learn.microsoft.com/windows/win32/api/evntrace/nf-evntrace-starttracew) |
| Can it fail? | Yes: at most 64 sessions on most PCs, and 8 for one provider | StartTrace, [EnableTraceEx2](https://learn.microsoft.com/windows/win32/api/evntrace/nf-evntrace-enabletraceex2) |

Microsoft documents neither the events' fields nor a promise to keep them. So
the design treats the events as an addition to the samples, never as their
replacement.

**The path comes from the start event, and the bytes from the stop event.**
The process id and `CreateTime` join them, as they already join two samples.
A process that started before the session has its path from a sample. A
process with neither shows the stop event's own name.

### The rules that keep the sum right

The samples and the events change one table, `Programs`, under the lock that
`alarms::STATE` already has.

1. **A stop adds the final counter minus the counter last sampled.** For a
   process that started after the table did, the base is 0. A process that is
   older than the table and was never sampled adds nothing, because its
   counter holds its whole life.
2. **A sample ignores a process whose stop already arrived.** The sample may
   have read it just before it ended, and would add the same bytes again.
   `Programs` keeps the ended processes until the next sample.
3. **A process that is missing from a sample keeps its base for one more
   sample.** Its stop event can arrive up to 10 seconds after it ended.
4. The event counts in KiB and the sample in bytes, so a difference below 0
   counts as 0.

### The session

`gozler_winfs::process_events` holds the Win32 calls: start, enable, read, stop.
`gozler_core::process_event` reads the bytes of versions 0 to 4 of the start
event and 1 and 2 of the stop event, with checked lengths. Any other version
is an error that the service counts as a lost event. `gozlerd`'s new module
`exits` owns the thread, which blocks in `ProcessTrace`, and gives each event
to `alarms`.

- **Only processes:** the keyword `WINEVENT_KEYWORD_PROCESS` (0x10) and the
  event ids 1 and 2. No thread, image, file or disk event.
- **Small:** real-time mode, buffers of 16 KB shared by all processors
  (`EVENT_TRACE_NO_PER_PROCESSOR_BUFFERING`, which also keeps the events in
  order), 4 to 16 of them, flushed every 10 seconds.
  `EVENT_TRACE_INDEPENDENT_SESSION_MODE` keeps a full buffer here from costing
  another session its events.
- **One fixed name,** "Gozler process events". A session outlives the process
  that started it, so the service stops an old one with that name before it
  starts its own, and at its own stop.
- **It lives as long as the table does.** It starts when the table starts and
  stops when no window watches either limit.
- **The kernel path becomes a drive path** through `gozler_winfs`'s
  `programs::dos_path`, once for each path, and only for a process that wrote.
  It opens the program's file, so a program on a network share is not opened:
  its path is built from the text. A dead share would otherwise stop the
  thread. A program whose file is gone shows its file name.
- **A session that does not start, or that lost events, changes one sentence**
  in the warning. The service logs the reason once.

### The capture before stage 3

No event has been captured yet, and three answers decide details of stage 3:

1. the exact form of both `ImageName` values;
2. whether `CreateTime` equals the time `GetProcessTimes` gives;
3. whether `WriteTransferKiloBytes` equals `WriteTransferCount` / 1,024.

It needs an administrator terminal, so the owner runs it. It needs no build
and writes about 64 KB of test data. In PowerShell 7:

```powershell
logman start GozlerProbe -p Microsoft-Windows-Kernel-Process 0x10 4 -o "$env:TEMP\gozler-probe.etl" -ets
pwsh -NoProfile -OutputFormat Text { [IO.File]::WriteAllBytes("$env:TEMP\gozler-probe.bin", [byte[]]::new(65536)); "$PID $((Get-Process -Id $PID).StartTime.ToFileTime()) $((Get-CimInstance Win32_Process -Filter "ProcessId=$PID").WriteTransferCount)" } > "$env:TEMP\gozler-probe.txt"
logman stop GozlerProbe -ets
Get-Content "$env:TEMP\gozler-probe.txt"
Get-WinEvent -Path "$env:TEMP\gozler-probe.etl" -Oldest | Where-Object Id -in 1, 2 | ForEach-Object { "$($_.Id) v$($_.Version) $(($_.Properties.Value | ForEach-Object { $_ -is [datetime] ? $_.ToFileTime() : $_ }) -join ' | ')" }
```

The first line of the output is the process's id, start time and bytes, read
just before it ended. Its stop event must have the same id and start, and as
many KiB or a few more. A program whose name is longer than 15 characters
shows whether the stop event cuts the name.

When the stop event's bytes prove wrong or missing, stage 3 is dropped, and
the warning keeps its sentence about short programs. When they are right, the
owner decides about stage 3 with the cost of one program start measured with
and without the session.

## The protocol

Every change is an addition, so `PROTO_VERSION` stays ("Additions and breaks"
in `docs/DESIGN.md`):

| Change | Stage | Why it is an addition |
|---|---|---|
| `WearLimits::disk_day: Option<u32>`, times the usual day, bounded by `MOST_FACTOR`, not sent while it is off | 1 | Rule 5: an older service refuses the request, and the page says "These warnings need a newer service." |
| `Alarmed::DiskDay { model, mounts, usual, writers }` | 1 | Rule 6: only a request with `disk_day` can cause it |
| `writers: Writers` in it, with no program while none is known | 2 | It comes with the variant, because stages 1 and 2 ship together |
| `Disk::usual: Option<u64>` in `DiskHealth` | 1 | Rule 1; an older window ignores it |

`Writers` holds `since`, when the counting began, and up to 5 programs, each
with its path, its bytes and the `subject` that `ProgramWritten` has. Stage 3
adds whether every short program was counted since then, as an optional field
that reads as "no" when it is missing. A client that
does not see every file gets file names only, by the rule that
`alarms::reported` already applies to `ProgramWritten`. `path_bytes` in
`wear.rs` counts the paths, so a reply stays inside its frame. `own_limit`
computes a window's own limit from its factor and the alarm's `usual`.

`docs/SECURITY.md` gets two sentences: the day warning names programs under
the same rule, and any user may read a disk's usual day, as they may read its
lifetime total.

## The defaults

| Setting | New installation | Existing `ui.json` |
|---|---|---|
| Data written by the disk in a day | on, 2 times its usual day | 2 times, on when the saved week line is on |
| Every other line | as today | as saved |

A file without the new line follows its week line, as the `ntfs.sys` warning
does, so a person who turned the alarm off is not warned again. Reset, the
Standard install and the installer's alerts box take the new line through
`WearLine::ALL`.

## The sketch

The person opens the page to decide what is worth a warning, and reads the
warning to find what to stop.

Ideas for showing who wrote:

1. **Rows under the disk's row in the list.** Chosen: Show, the columns and
   the tooltips work as they are, and the disk and its programs read together.
2. A second list under the first. It is empty for every other warning.
3. Names inside the text above the list. Nothing can be selected or opened.
4. List view groups, with the disk as the group's title. Every other kind of
   row would need a group too.
5. A Programs list on the Settings page. The page is where limits are set, and
   the question comes with the warning.

The sketch is shown in the chat, and its file stays in the notes of the
session that wrote this plan until the owner approves a design.

**Settings > SSD wear.** The new line is above the week line, which now says
"in a week". The two check boxes, the divider and Disk health move down 18
dialog units, which the page has free above Reset.

```
[x] Writes to one file                    [3,600]  per hour
[ ] Data written to one file              [2    ]  GB per hour
[ ] Data written to one folder            [10   ]  GB per hour
[ ] Data written by one program           [8    ]  GB per hour
[x] Data written by the disk in a day     [2    ]  times its usual day
[x] Data written by the disk in a week    [10   ]  times a typical user
[x] Warn me about runaway folder copies
[x] Warn me when ntfs.sys holds too much memory
----------------------------------------------------------------------
Disk health
  Disk                                       Used  Written      Usual day
  KXG50ZNV512G NVMe TOSHIBA 512GB (C:, G:)    31%  40.6 TB          58 GB
  Samsung SSD 990 PRO 2TB (D:)                 4%  34.9 TB  Not known yet
```

- **Usual day is on the page because the new number multiplies it.** The last
  24 hours are not: the warning names them when they matter.
- The tooltip of the new line: "Warns when the disk writes more in 24 hours
  than this many of its usual days, and at least {100} GB. The usual day is
  the middle one of its last 7 days, and is known after 3 days. Only NVMe
  disks report what they have written."
- The columns' shares become 53, 12, 16 and 19 %, which fit the headers and
  values in all four languages, measured in Segoe UI at 96 DPI. Turkish names
  the Used column "Aşınma" (wear), because "Kullanılan" does not fit. A cut name shows whole when the person points at it.
- A disk that reports no total leaves the cell empty, as Written does.
- **Dutch says "Per dag geschreven door de schijf"** and "Per week …", because
  the translation of the English words does not fit the check boxes' column.

**The warning.** The window, its text and its columns keep their sizes.

```
Heavy disk writes can fill the disk and wear out an SSD.
A program's amount includes writes to every drive and pipe. Programs that ran for less than 5 minutes may be missing.

  Name                                      Kind                 Amount         Limit
  KXG50ZNV512G NVMe TOSHIBA 512GB (C:, G:)  Disk     117 GB in 24 hours  116 GB a day
    gozler_fileops-54c2fed905f7783e.exe     Program               71 GB
    rustc.exe                               Program               22 GB
    claude.exe                              Program              9.4 GB

                                                              [ Show ] [ Close ]
```

- **The programs are indented under their disk,** the largest writer first, so
  the list shows what belongs together also beside other warnings. The indent
  is spaces in the text: the list view counts its own indent in icon widths,
  and this list has no icons (checked with comctl32 6.16).
- **A program's amount has no time of its own,** because the disk's row above
  it says "in 24 hours". When the counting began later, each one says so:
  "71 GB in 19 hours". A time of day would not say which day it means.
- **Every program row shows the file name,** also one that crossed its hourly
  limit, which shows its full path today. A path is cut at its end, where the
  name is. Pointing at the row shows the full path. Show opens its folder, as
  today.
- **Show on the disk** searches its drives by Written, as for the week.
- **Each reason stands on its own line.** `wear.text_program` becomes "A
  program's amount includes writes to every drive and pipe." and serves both
  kinds of program row. "Programs that ran for less than 5 minutes may be
  missing." follows it while rows from a day are listed. With stage 3 it
  follows only when the session did not run or lost events.
- **"Select one and choose Show to see it." goes** from every warning, because
  the button says it.
- With no program known, the disk's row stands alone and the sentences about
  programs are left out.
- `core::wear::Line` is a row or a program under it, made from the disk's row.
  A new crossing of the disk replaces its programs as one set. They follow their disk's day of
  quiet and have none of their own.

The amounts of the programs are examples, not measurements.

## What it costs the service

| Work | When | Cost |
|---|---|---|
| The disk's total | every 5 minutes | no new read; the week limit makes it already |
| Hourly totals | in memory | at most 25 pairs of 16 bytes for each disk |
| Listing the processes | every 5 minutes, now by default when a disk reports its total | about 108 million CPU cycles for 355 processes, or 0.02 % of one core; the Windows calls measured from a script on the owner's PC, 212 processes opened and the rest computed |
| The program table | in memory | about 180 KB for 300 programs, computed |
| Process events | 2 for each process | under 1 KB together, estimated from the fields; 10,000 processes a day are under 10 MB through memory |
| Session buffers | while it runs | 64 KB of nonpaged memory, at most 256 KB |
| The reading thread | while it runs | one, asleep between flushes |

While its reader runs, the session writes nothing to the disk: it has no file.
Microsoft says that a real-time session without a reader takes disk space, so
the service starts its reader at once and stops an old session first.

No code runs for each journal record, so the hot path is unchanged and no
bench is needed.

## Tests

Each is a unit test in `gozler-core` unless it says otherwise.

| Test | The failure it watches |
|---|---|
| The seven days above warn on the sixth only, at 2 | another comparison that stays silent on the day that started this plan |
| Two whole days give no usual day and no warning; three do | false warnings in the first days of a new disk |
| A disk that writes 3 GB a day does not warn at 60 GB | a lost lowest value, and a warning for each large download |
| After a restart, the last 24 hours never count bytes from before them | the daily total of 30 hours ago taken as the start |
| An hour from a wrong clock does not drop the saved days | no usual day, and so no warning, for 3 days |
| A day that warned warns again after 24 hours, and not after a restart | a warning at each restart, or a disk that stays silent |
| The selected program keeps its line when the order changes (`gozler-ui`) | Show opens another program's folder |
| A process that started and stopped between two samples counts once, also when a sample read it before its stop arrived | its bytes counted twice, or not at all |
| Arbitrary bytes as either event give an error, by proptest | a malformed event that stops the service |
| A request without `disk_day` never gets `DiskDay` (`gozlerd`) | an older window that cannot read the reply |
| A `ui.json` without the line follows its week line (`gozler-ui`) | a warning for a person who turned the alarm off |

## Left out

- **Which files a program wrote.** Show on the disk already searches its
  drives by Written.
- **Exact bytes for each program on each disk.** The disk events name the
  thread that issued a write. Cached writes are written later by Windows, so
  they do not lead back to the program, and there is one event for each write.
- **Windows' own usage database** (SRUM), and WMI's process-stop event. The
  first has no documented format, and the second has no byte count.
- **More frequent samples.** A sample every 10 seconds would still miss
  shorter programs, and lists every process 30 times as often.
- **SATA disks.** The service reads no lifetime total from them ("Disk
  health").
