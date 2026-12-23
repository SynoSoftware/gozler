# Copy: safe first, then as fast as the drives allow

The copy engine already does the main thing: one thread fills the bandwidth
with the largest file while the others copy small ones. This plan repairs and
polishes it; it does not replace it. The issues hold the evidence and the
places in the code, with #201 as the overview.

## Schedule

**Written on 2026-12-23, not started.** The uncommitted work of
[file-operations-page.md](file-operations-page.md) changes the same files, so
it is committed first.

| Stage | What the person gets | Issues |
|---|---|---|
| 1 | No file is lost or missing without a word | #188, #189, #192, #193 |
| 2 | A copy never stands still for good, and Cancel always works | #190, #191 |
| 3 | One copy uses all workers and starts at once, also with 3 million files | #198, #204 |
| 4 | A slow drive no longer blocks a fast one | #202, #203, #196 |
| 5 | The totals and the progress are right | #194, #195, #197, #199 |
| 6 | Mirror and Sync read both drives at once | #206 |
| After | The worker count and the 32 MiB limit are measured | #205 |
| Later | Hard disks, USB drives and network shares are measured, when they are at hand | #208, #209 |

Each stage is its own commit and moves its rules into `docs/DESIGN.md`. One
implementer does them all; one reviewer reads each stage and reports. The
owner approves two builds: after stage 3, and after stage 6 with the
measurement of #205.

## Rules from the owner

- **Judge files, not folders.** The number and size of the files decide the
  work.
- **Work starts with the first files found.** No copy, move or delete reads a
  whole tree, or a whole folder, first. Only Mirror and Sync must see both
  sides before they delete anything.
- **Fill every physical drive** with bandwidth and with small operations.
- **A partial answer beats none.** An unknown size never hides a known one.

## Stage 1: no file is lost or hidden

- **Replace reads the source first** (#188). Before it deletes the old file,
  the copy opens the source for its data, reads the first block, and keeps it
  open until the copy ends. When that fails, the file is listed and the old
  file stays. A link has no data and is left out of this. The handle shares
  delete, because a move deletes the source at the end.
- **A file counts as gone only when its source is gone** (#189). After error 2
  or 3 the copy looks at the source. When the source is there, the file is
  listed as failed.
- **An unfinished file is remembered** (#192). When Continue cannot open the
  source, the listed file keeps the time in which its unfinished copy was
  made, so Retry resumes it instead of calling it newer.
- **A cancelled copy cleans up at once** (#193), without waiting for its drive,
  because the cleanup only deletes. This reverses a documented rule and
  rewrites the test
  `cancelled_yielded_work_reacquires_every_device_before_cleanup`.
- **A cancelled copy stays saved until it has ended** (#193). When Exit comes
  first, the next start shows it as Interrupted. Exit and Cancel set the same
  flag today, so each operation holds one more fact: the person cancelled it.

`docs/DESIGN.md` says what stays as it is: a source that fails in the middle of
a Replace loses the old file, and a Continue that is cancelled before it
reaches the unfinished file leaves that file.

**Tests, and the failure each watches**

- Replace with a source that another handle locks: the old file is lost.
- A destination folder that is removed during the copy: files are missing and
  the copy says complete.
- Continue with a locked source, then Retry: the damaged file stays.
- Cancel a paused copy, call `close()` and read the saved file: an unfinished
  file has no record. The test does not drop the `Queue`, because that waits
  for the threads and the real Exit does not.

## Stage 2: a copy never stands still

- **Run first cannot make a circle** (#190). A press takes the operation off
  every other operation's list of what it displaced, and replaces its own older
  entry, so the last press wins. An operation that is first but paused, or
  whose drive does not answer, holds up nobody.
- **The compare of a resumed file is part of the copy** (#191). It shows the
  file and its progress, stops for Cancel and Pause within one block, and
  counts as work, so the queue does not take it for stuck.

**Tests, and the failure each watches**

- Run first on the copy that was displaced: both wait for ever.
- The first copy is paused: the displaced one stays stopped.

## Stage 3: one copy uses all workers

The waiting work stays a stack: a thread pushes what it finds and takes the
newest item, so few folders are open at once.

- **A package of files closes at 256 files or at 8 MiB,** whichever comes first
  (#198). So a folder of photos goes to all workers, and a small folder of tiny
  files stays with one.
- **Files go out while the folder is still being read** (#204), page by page, as
  delete does. Subfolders are created after the listing, as today.
- **The waiting packages are limited** (#204), by one rule in `Pool` for copy
  and delete. When more than four packages of files for each worker wait,
  `push` gives the package back. The thread that reads the folder then does
  that work itself and reads on, so no thread waits. Folders do not count: with
  many of them waiting, one worker would copy a whole photo folder again.
- **Large files that the person selected directly are taken first.** Prepare
  already read their sizes.

For 3 million files in one folder, the names given in the destination folder
still take about 0.4 GB (estimated) instead of about 2 GB in all; #213 has the
rest.

**Tests on `Pool` and the packages, and the failure each watches**

- Files of 16 MB in one folder make one package each: one worker copies all.
- A push over the limit gives the package back, also while many folders wait
  below it: the memory grows with the folder, or one worker copies all.

## Stage 4: a slow drive no longer blocks a fast one

- **An SSD that copies with a slower drive goes into the plan's `beside`**
  (#202), as the drives of a delete do. Only the slower drive is held, so
  "Transfers per device" limits that one.
- **A drive that went away is still noticed.** `Reach` gets every location that
  the plan uses, not only those it holds. Without this, unplugging the SSD
  makes a copy say complete with files missing.
- **A move that only renames holds no drive** (#203), as a batch rename.
- **A copy subtracts only the room of copies that started before it** (#196).
  Two copies to one SSD can now start together, and today both can be refused.

Two copies between SSDs still run one after the other, and an external SSD
counts as an SSD.

**Tests, and the failure each watches**

- Which drives are held, for each pair of drive kinds: a USB stick blocks the
  SSD, or two copies share a hard disk.
- The SSD in `beside` goes away: the copy says complete with files missing.
- Two copies that start together, with room for one: both are refused.

## Stage 5: the totals and the progress are right

- **A folder's total follows no link** (#194). The copy reads the size and the
  counts that the index keeps for the folder itself.
- **One function says how many bytes an entry writes** (#195), for the dialog
  and the engine. Each folder has its own total, so the known part counts in
  both. A copy is refused when the known part alone does not fit, and the
  message then says "at least". The progress bar shows a percentage only with a
  full total, as today.
- **Each file and folder counts once** (#197), and the empty parts of a sparse
  file count when it is done.
- **A virtual disk that is a file counts as the drives that hold the file**
  (#199).

**Tests, and the failure each watches**

- A folder with a link to another folder: the total is too large.
- A sparse file that fits only by its real size: the dialog leaves it out.
- One known and one unknown folder: the known size is lost.

## Stage 6: Mirror and Sync

The comparison reads both drives at the same time, and one after the other only
when both sides are on one hard disk (#206). Deleting still waits for the
complete comparison, and each entry is still checked right before its delete.

## After: the measurement

#205 lists the runs. They change numbers only: the worker count of the
Automatic setting, the 256 files of a package and the 32 MiB limit. Without a
clear winner, today's numbers stay. The invalid rows of `docs/BENCHMARKS.md`
are replaced.

## Checks after install

They go into [ui-after-install.md](ui-after-install.md) with their stage.

| Stage | Do | Expect |
|---|---|---|
| 1 | Copy over a backup while a program has a newer file locked | The file is listed, and the backup's old file is still there |
| 2 | Run first on a waiting copy, then on the one that it stopped | The one pressed last runs |
| 3 | Copy one folder with very many files | The first files are there at once |
| 4 | Copy from the SSD to a USB stick, then start a second copy on the SSD | Both run |
| 5 | Copy a folder that holds a folder link | The bar reaches its end |

## Not in this plan

- **A list ordered by size for the small files.** The total work is the same in
  any order, and no measurement shows a gain.
- **What else grows with millions of files** (#213).
- **Two copies between SSDs at once,** and a delete that makes room for a copy.
  Nothing was measured.
- **Reorganising code** (#207, #211, #212), the texts of #210, and the test
  files of #176. They stay issues.
- **The suspicions of #200.** Each needs its proof first.
