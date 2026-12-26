# Benchmarks

Historical measurements of **goz v0.2.0** vs Everything 1.4.1.1032 (`es.exe` 1.1.0.30), same machine, each warm. Single substring term, `-sort name` on both, full result set, median of 6 runs after 2 warmups, interleaved. Median milliseconds; **bold** is faster. These original search and memory figures are retained as a record, not maintained as measurements of the current Gozler release.

| Query                    | Matches   | Everything (file) | goz (file) | Everything (pipe) | goz (pipe) |
| ------------------------ | --------: | ----------------: | ---------: | ----------------: | ---------: |
| `kernel32.dll`           | 38        | 47.5              | **27.0**   | 32.0              | **14.0**   |
| `.pdf`                   | 424       | 51.0              | **27.0**   | 39.5              | **14.5**   |
| `.config`                | 4,287     | 71.5              | **35.0**   | 44.0              | **18.5**   |
| `.mui`                   | 21,789    | 148.0             | **39.0**   | 93.5              | **26.5**   |
| `.dll`                   | 141,666   | 724.0             | **139.0**  | 416.5             | **119.0**  |
| `e` (~73% of all files)  | 2,884,148 | 14,700            | **2,394**  | 7,511             | **2,470**  |

Faster in every cell: 1.8x to 6.1x to a file, 2.3x to 3.5x piped.

## Folder-scoped queries

For the file-manager case (`-path <folder> <term> -n 200`), goz walks the folder's subtree via per-entry child chains instead of scanning the volume, so cost tracks the folder, not the disk. Scoped to a ~12k-entry Downloads, every query, from `invoice` to a single letter, answers in ~17 ms end-to-end vs `es.exe`'s ~26 ms. Broad single-letter scoped queries previously spiked to ~300 ms; the subtree walk made breadth irrelevant.

## Setup

Ryzen 7 7800X3D (8C/16T), 31 GB RAM, Windows 11 Pro 26200, NVMe SSD. 4 live NTFS volumes, ~3.97M entries (C: 3.77M, F: 176k, D: 24k, E: 2.7k). Counts agreed exactly on five of six queries; `e` differed by 0.03% (live churn between the interleaved runs). `WindowsApps` queries were excluded (Everything under-reports them here). Process spawn (~18-21 ms) is included in every number. Inside the daemon, a selective query is single-digit milliseconds (`cargo bench -p gozler-core`).

## Query bench cases

`cargo bench -p gozler-core --bench query` has two sets of search cases. `query_2M` searches 2.1 million entries whose names are all different and lie in name order, in match-anywhere mode with a limit of 100 and no sums. That keeps its results comparable across versions, but it is not what the window asks.

`query_window_1M` sends the window's first-chunk request: Start of words, ordered terms, wildcards on names, sort by name, 16,384 rows and the sums. It searches about a million files in which about 30% of the names are unique, the other files repeat the names of a pool (a few of them very often), and each name's files lie in unrelated folders, as a real volume has them. The cases are the empty search (every entry), `report`, `doc rep`, `report` with Match case, `ext:txt`, and two filters with no name, as `size:>1gb` and `dm:today` are on a real volume: `size:>9mb`, which about 5 % of the files pass, because the files' sizes lie below 10 MB, and `dm:1h`, which about 3 % pass, because their dates lie in the first 30 hours of 1601 and the bench's query starts at the end of the 24th. The bench prints the index's size and unique names and the matches of each case, and asserts that each case finds files. `doc rep` can find fewer files than a first chunk holds.

## Comparing two versions

`pwsh ./build.ps1 -Bench <name filter> -Against <commit>` builds the benches of that commit in a copy and those of the working tree, runs them in turn 6 times each, and calls each case faster, slower or mixed. One source's medians differ by up to 2 times between runs on the owner's laptop, so a run against an older row of the results file cannot show a regression.

`pwsh ./build.ps1 -Bench <name filter>` alone keeps the medians of each source it measures in `crates/gozler-core/benches/results.csv`, keyed by a hash of the measured files, committed or not. When the file lacks any case that the filter selects, it runs and records every selected case again; the file shows where the time goes.

`build.ps1 -Timing optimizations` checks that each shortcut still beats the work it replaces. On Windows the benches count the bench thread's CPU cycles, not wall time, so time the thread waits for a CPU does not count.

## Memory footprint

The original goz v0.2.0, on the same box, each index warm at ~3.97M entries.

| Metric                                          | Everything | goz        |
| ----------------------------------------------- | ---------: | ---------: |
| Binaries shipped                                | **2.3 MB** | 4.1 MB     |
| Committed memory (private bytes)                | 527 MB     | **525 MB** |
| Resident RAM, idle after indexing               | 369 MB     | **12 MB**  |
| Resident RAM, steady after heavy querying       | 554 MB     | **215 MB** |
| Resident RAM, peak (2.88M-match sorted export)  | 1.2 GB     | 1.2 GB     |
| Committed memory, peak (same query)             | **1.2 GB** | 1.5 GB     |

goz wins the two resident-RAM rows that matter for a background daemon and edges out committed memory at rest. It loses two: a larger binary (a statically linked Rust build vs Everything's shared runtime), and ~0.3 GB more peak committed memory during a full sorted export, where sorting 2.88M matches materializes sort keys that Everything does not.

Why the resident footprint is small: filenames are interned (only ~31% are unique in the real world), entries carry a 4-byte name id, and paths are rebuilt from parent pointers. About 12 of the ~57 bytes per entry are the child chains that make folder-scoped queries cost the folder instead of the disk; this was a deliberate trade (~45 MB of committed memory for the folder-scoped speedup). goz's two resident-RAM rows came from trimming its working set after indexing, which leaves the index in the pagefile; gozler keeps everything it holds in RAM instead, because a search that waits for the pagefile makes the window wait (`docs/DESIGN.md`: Answering under load). Verify any of this with `gozler --status`, which prints the daemon's memory and a per-component breakdown of every index.

## Copy, move and delete engine

The engine's stage D measurement, run once on 2026-10-19 by `crates/gozler-fileops/examples/measure.rs`, elevated, on the owner's laptop: Intel Core i7-8550U (4C/8T), 16 GB RAM, Windows 11 build 26200, Toshiba KXG50ZNV512G NVMe SSD. The fixtures were on C: (NTFS); the last row is on V:, a ReFS Dev Drive that is a virtual disk file on the same SSD. Gozler's engine and the program were release builds.

**What is counted.** CPU cycles (`QueryProcessCycleTime`), at the owner's request, because other work on the machine changes wall time but not cycles: the measuring process's cycles, which hold Gozler's engine and the direct `CopyFile2` calls, plus the compared tool's process. Wall time is shown for reference. Time spent waiting for the disk costs no cycles, and the pages that Windows' lazy writer writes before a copy's closing flush count in the System process, which the program does not open.

**How each case runs.** The program waits 3 s, empties the standby list, so the case reads from the disk, and then runs the case. A copy ends with `FlushFileBuffers` on every copied file, so its count includes writing the data. The plan asked for a flush of the whole volume; Windows refused that with `ERROR_ACCESS_DENIED`, also with `SeManageVolumePrivilege` enabled. Each case runs once; a case within 10 % of its row's fewest cycles runs twice more, as does the fewest, and the middle run counts. robocopy and `rmdir` ran with the owner's approval; FastCopy and rmbrr were not compared. The "CopyFile2" rows call the Windows copy function directly, as the engine calls it for one file, because the speed settings cannot ask for a buffered 8 GiB copy or for `ioDesiredSize`; the small-file pair copies on 16 threads with and without the engine's temporary name (D10).

| Fixture | Case | CPU cycles (G) | Cycles | Runs | Wall time (s) |
| --- | --- | ---: | ---: | ---: | ---: |
| 30,000 files of 1 to 64 KB in 5,000 folders | Gozler delete, one worker per processor (8) | 27.08 | 903 k per file | 3 | 6.41 |
| | Gozler delete, 4 workers | **26.36** | 879 k per file | 3 | 7.35 |
| | Gozler delete, 16 workers | 31.04 | 1,035 k per file | 1 | 6.12 |
| | `rmdir /s /q` | 30.68 | 1,023 k per file | 1 | 19.07 |
| the same, copied within C: | Gozler copy, Windows engine, 16 workers | 140.35 | 139.7 M per MB | 1 | 90.92 |
| | `CopyFile2` on 16 threads, to the final name | **96.34** | 95.9 M per MB | 1 | 43.94 |
| | `CopyFile2` on 16 threads, to a temporary name, renamed (D10) | 137.70 | 137.1 M per MB | 1 | 95.79 |
| | `robocopy /e /mt:16` | 139.45 | 138.9 M per MB | 1 | 119.32 |
| one 8 GiB file | `CopyFile2`, buffered | 2.02 | 0.24 M per MB | 1 | 42.56 |
| | `CopyFile2`, unbuffered | 1.37 | 0.16 M per MB | 1 | 32.52 |
| | `CopyFile2`, unbuffered, `ioDesiredSize` 8 MiB | 1.42 | 0.17 M per MB | 1 | 29.22 |
| | `CopyFile2`, unbuffered, `ioDesiredSize` 32 MiB | **1.03** | 0.12 M per MB | 3 | 25.43 |
| | Gozler ring, 8 MiB x 8 | 1.13 | 0.13 M per MB | 3 | 23.77 |
| | Gozler ring, 2 MiB x 8 | 1.88 | 0.22 M per MB | 1 | 23.28 |
| | `robocopy /j` | 1.23 | 0.14 M per MB | 1 | 21.95 |
| 20 files of 32 MiB | Gozler, Windows engine buffered, 16 workers | 0.38 | 0.57 M per MB | 1 | 2.35 |
| | Gozler, Windows engine unbuffered, one at a time | **0.21** | 0.31 M per MB | 1 | 2.24 |
| 20 files of 64 MiB | Gozler, Windows engine buffered, 16 workers | 0.41 | 0.31 M per MB | 1 | 3.28 |
| | Gozler, Windows engine unbuffered, one at a time | **0.28** | 0.21 M per MB | 1 | 2.25 |
| 20 files of 128 MiB | Gozler, Windows engine buffered, 16 workers | 0.75 | 0.28 M per MB | 1 | 7.00 |
| | Gozler, Windows engine unbuffered, one at a time | **0.45** | 0.17 M per MB | 1 | 7.49 |
| 20 files of 64 MiB on the Dev Drive, within the volume | Gozler ring's clone (D20) | 0.36 | 0.27 M per MB | 1 | 0.38 |
| | Gozler, Windows engine (`CopyFile2`, unbuffered) | **0.22** | 0.16 M per MB | 1 | 0.14 |

What the rows decide, in the spec's terms:

- **D2, delete workers:** one per processor (8 here) and 4 differ by 3 % in cycles, within the rerun's noise, and 8 is 13 % faster in wall time; 16 costs 15 % more cycles. One per processor stays. Gozler's delete costs 12 % fewer cycles than `rmdir /s /q` and is 3 times faster.
- **D8, the large-file limit:** from 32 MiB to 128 MiB, the unbuffered copy one at a time costs 32 % to 45 % fewer cycles than the buffered copy on 16 workers, and its wall time is lower or at most 7 % higher. AngelCOPY's 32 MiB stays; BetterCopy's 256 MiB would copy these files buffered. A limit below 32 MiB was not measured. **Not valid as a comparison:** the 20 files made one package, so the case named 16 workers ran on one (#198). A package now closes at 8 MiB, and #205 measures it again.
- **D9, `ioDesiredSize`:** 32 MiB costs 25 % fewer cycles than leaving it to `CopyFile2` and is 22 % faster; 8 MiB gives nothing. The engine then passed 32 MiB for every unbuffered copy; [a later measurement](#the-size-of-the-pieces) limits that to one hard disk. Without it, the engine's large-file copy cost more cycles than `robocopy /j` (1.37 G against 1.23 G); with it, fewer (1.03 G).
- **D7, ring or Windows for large files between SSDs:** the Windows engine with `ioDesiredSize` 32 MiB costs 9 % fewer cycles than the ring's SSD profile, so Automatic keeps the Windows engine. Within the ring, 8 MiB blocks cost 40 % fewer cycles than 2 MiB blocks, so the profile keeps 8 MiB x 8. In wall time the ring (21.8 to 23.8 s) and `robocopy /j` (22.0 s) were faster than the Windows engine (24.6 to 28.6 s).
- **D10, the temporary name:** writing each small file under `.gozler-partial` and renaming it costs 43 % more cycles than writing it to its final name, and more than doubles the wall time; Gozler's engine costs the same as that pair, so the rename is its whole extra cost. Gozler's small-file copy costs the same cycles as `robocopy /e /mt:16` (140.35 G against 139.45 G, one run each) and is 24 % faster.
- **D20, the clone:** `CopyFile2` with `COPY_FILE_NO_BUFFERING` still clones within the Dev Drive: it copied 1.28 GB in 0.14 s. Its clone costs fewer cycles than the ring's (0.22 G against 0.36 G for 20 files, about 7 M cycles more per file in the ring); both take under 0.4 s.

Not measured here, and in the engine's checks of `docs/plans/ui-after-install.md`: two disks, a hard disk, a USB drive and a share, whose winners replace Automatic's hard-disk, USB and share values.

### Stage E: final names and resume

Run on 2026-10-20 by the same program, elevated, on the same laptop and SSD, with stage D's fixtures divided by 5 at the owner's request: 6,000 files of 1 to 64 KB in 1,000 folders (201 MB), and one 1,600 MiB file. Counted and run as in stage D. The totals do not compare with stage D's, so the comparison is per file and per MB.

| Fixture | Case | CPU cycles (G) | Cycles | Runs | Wall time (s) |
| --- | --- | ---: | ---: | ---: | ---: |
| 6,000 files of 1 to 64 KB in 1,000 folders | Gozler copy, Windows engine, 16 workers, to the final name | 19.20 | 3.20 M per file, 95.5 M per MB | 3 | 13.38 |
| | `CopyFile2` on 16 threads, to the final name | 19.95 | 3.33 M per file, 99.2 M per MB | 3 | 12.53 |
| one 1,600 MiB file | Gozler, Windows engine unbuffered, `ioDesiredSize` 32 MiB (Automatic) | 0.60 | 0.36 M per MB | 1 | 4.65 |
| | Gozler ring, 8 MiB x 8 | 0.39 | 0.23 M per MB | 1 | 4.25 |
| the 1,600 MiB file and a copy that holds all its bytes | Continue: the ring compares the whole file and writes nothing | 1.10 | 0.66 M per MB | 1 | 1.51 |

What the rows decide:

- **D10, the final name:** Gozler's small-file copy now costs what `CopyFile2` costs straight to the final name, 95.5 M cycles per MB against 139.7 M in stage D, when it wrote under a temporary name and renamed. Writing to the final name removed the rename's cost and added none.
- **D10, resume:** the compare read the two files at 1.11 GB/s (2.22 GB/s in total), against 0.41 GB/s for a copy by the Windows engine and 0.39 GB/s by the ring (medians of 4 runs). So a 50 GB file stopped at 49 GB resumes in about 47 s (49 GB compared, then 1 GB copied) against about 120 s to copy it again, and writes 1 GB instead of 49 GB. Computed from these rates; nothing near 50 GB was copied.
- **D7:** the Windows engine had the shorter wall time in 3 of 4 runs of the large file (median 4.09 s against 4.29 s), so Automatic keeps it for large files between SSDs. A file a fifth of stage D's size carries each copy's fixed cost over fewer MB, so both engines cost more per MB than in stage D.

### SSD overlap: small files beside one large file

Run on 2026-10-23 with `pwsh ./build.ps1 -Bench ssd_copy`, through the real
Queue and device admission, on the working-tree engine. The machine has
8 logical processors, Toshiba KXG50ZNV512G NVMe storage, Windows build
26200.9711, and about 110 GB free on C:. Sources and destination were on
that same physical SSD, on NTFS; the storage query reported no seek penalty,
NVMe command queueing and physical disk 0. No cloning was involved. Existing
security settings were preserved: Defender reported antivirus enabled and
real-time protection disabled. This differs from a test with synchronous
antivirus scanning enabled.

The disposable fixture contained 6,000 files of 1–64 KiB in 1,000 folders,
199,612,667 bytes in total, plus one 1,600 MiB file. Each case ran three
times, with case order rotated between rounds. Small source files were read
before each case to warm the system cache. The large file used Automatic's
unbuffered Windows engine. Preparation was outside timing. Timing began
before submission, ended first when the Queue reported all work complete,
and ended again after opening and flushing every destination file. Output
file count and total byte count were checked in every sample. Fixtures were
removed; [raw samples](research/ssd-copy-2026-10-23.csv) are retained.

Each table value is its own column's median, not necessarily the same sample.
The range is the minimum and maximum of time including the final flush.
Class completion times mean Queue-reported completion, before the final
flush; the mixed operation exposes no separate class completion event.
Process cycles include the final flush, but exclude System and other
processes. These wall-time results come from a shared interactive machine.

| Case | Copy complete (s) | Including flush (s) | Flush-inclusive range (s) | Small complete (s) | Large complete (s) | CPU cycles (G) |
| --- | ---: | ---: | --- | ---: | ---: | ---: |
| Separate transfers, limit 1, small first, 16 small workers | 7.24 | 14.74 | 14.68–15.06 | 2.32 | 7.24 | 21.66 |
| Separate transfers, limit 1, large first, 16 small workers | 6.76 | 16.83 | 15.30–17.23 | 6.76 | 4.53 | 20.63 |
| One mixed transfer, existing large lane beside 16 small workers | 6.75 | 14.17 | 14.04–15.46 | — | — | 19.01 |
| Separate transfers, limit 2, large beside 4 small workers | 6.29 | 13.43 | 12.16–14.56 | 6.29 | 5.55 | 17.87 |
| Separate transfers, limit 2, large beside 8 small workers | 5.99 | 13.12 | 12.30–13.90 | 5.25 | 5.13 | 18.99 |
| Separate transfers, limit 2, large beside 16 small workers | 5.59 | 12.46 | 9.22–13.36 | 5.30 | 5.48 | 20.90 |

What this establishes:

- Overlapping separate large-only and small-only transfers was useful in
  this workload. With 16 small workers, median time including the final
  flush fell 15.5% against small-first serialization. Every overlap sample
  was below every small-first serialized sample, although overlap's range
  was wide. Four and eight small workers also improved total time in each
  corresponding round.
- The improvement trades away small-file latency: the small transfer's
  median reported completion increased from 2.32 s to 5.30 s with 16
  workers. It does not make each class finish sooner.
- The existing mixed operation's median was 3.9% below small-first
  serialization, but its ranges overlap and one round was slower. This
  does not establish a reliable gain for that case or explain why it
  differed from the two-operation mixture.
- Queue admission is not an exact account of device I/O: small buffered
  copies can report completion while Windows still has writes pending.
  Omitting the final flush would overstate the elapsed-time benefit.

Limit 2 is gone since 2026-12-24: one transfer at a time uses a device, and
the `overlap` cases left the bench with it.

This is evidence to pursue SSD scheduling, not a new default or a universal
rule to keep a large file active. It tests one available large file, not
continuous replenishment, several large-file sizes, cold small-file reads,
two physical SSDs, sustained cache exhaustion or antivirus scanning. The
large file was known up front; no indexed candidate lookup was timed.
The next experiment should isolate whether indexed lookahead starts useful
large-file work earlier in a real selected tree, while sharing the Queue's
existing ownership and retaining the disk walk for correctness.

### SSD follow-up: repeatability and discovery

Run on 2026-10-23 with `pwsh ./build.ps1 -Bench ssd_copy_followup`, using
the same SSD, filesystem, fixture bytes and existing antivirus settings as
the first overlap experiment. One untabulated mixed warm-up took 14.485 s
including flush. Five rounds then rotated five cases so each case occupied
each position once. [The 25 raw samples](research/ssd-copy-followup-2026-10-23.csv)
also retain preparation and large-destination observation times.

The three control cases retain the original source layout. Both mixed and
separate-overlap controls receive the large file up front: recursive
discovery cannot explain a difference between them. The new wide fixture
puts the large file directly beside 1,000 immediate subfolders, each holding
six small files. Hard links reuse the original source data, so this fixture
has the same file count and byte sizes without another large-data write.
The copied output still contains independent files.

`wide-walk` selects that one root. `wide-listed` supplies its 1,001 children
up front, with the same destination layout. This is a diagnostic for earlier
knowledge, not an implementation of indexed promotion: it changes intake,
the selected roots and preparation. Child enumeration and destination-root
creation are included in its preparation time. Small-source warming remains
outside timing. The combined column sums each sample's preparation and
flush-inclusive copy times; it excludes harness setup and warming.

The harness observes destination-file existence between snapshots, waiting
up to 20 ms for a Queue wake between probes. It records the actual last-absent
and first-present interval rather than assuming a 20 ms timing guarantee.
This is a proxy for large-copy startup, not first data transfer or large-file
completion. All compared cases use the same observation. Table values are
independent column medians.

| Case | Prepare (s) | Large first observed (s after submit) | Copy complete (s) | Including flush (s) | Flush-inclusive range (s) | Prepare + copy + flush (s) |
| --- | ---: | ---: | ---: | ---: | --- | ---: |
| Serial, small first, 16 workers | 0.008 | 2.211 | 6.78 | 13.46 | 13.20–17.23 | 13.47 |
| One mixed transfer, 16 workers | 0.007 | 0.048 | 4.85 | 13.17 | 11.04–13.47 | 13.18 |
| Two overlapping transfers, 16 small workers | 0.008 | 0.028 | 5.25 | 12.97 | 9.79–13.22 | 12.97 |
| Wide folder, normal walk | 0.007 | 2.491 | 7.15 | 14.16 | 13.90–14.88 | 14.17 |
| Wide folder, children supplied up front | 0.198 | 0.033 | 5.38 | 13.47 | 11.71–14.52 | 13.67 |

The larger run narrows the first result. Overlap's median flush-inclusive
advantage over serialization is 3.7%, rather than the first run's 15.5%.
Separate overlap beats the mixed operation in only two of five paired
rounds; their ranges overlap substantially. There is no reliable evidence
here that splitting an already mixed workload into more operations helps.
Shared locks and startup differences remain hypotheses, not diagnosed costs.

The discovery delay is repeatable. Every wide-walk sample first observes
the large file after 2.15–2.80 s; every upfront sample does so after
0.024–0.044 s. `Walk::list` initializes all immediate subfolders before it
dispatches direct files, even though its listing already returned those
files. Upfront knowledge reduces median reported copy time by 1.78 s.
Including preparation and the final flush, the median reduction is only
0.50 s (3.5%), and the ranges overlap; two paired upfront cases are slower.
Earlier startup is established more strongly than a durable-copy speedup.

The simplest production experiment is to dispatch known direct large files
earlier through the existing lane, while preserving destination-name and
conflict-policy ownership. It should be tested before adding index hints for
this particular delay. Indexed hints could instead prioritize a large file's
not-yet-visited parent. [The source audit](research/ssd-copy-followup-audit.md)
records the ownership obligations and unmeasured alternatives. No production
ordering or admission default was changed by either experiment.

### Indexed size lookup cost

After the copy run, the installed `C:\Program Files\Gozler\gozler.exe`
reported version 0.4.0. Fifteen read-only probes measured that installed
client and its matching service, not the working-tree 0.5.0 copy benchmark.
Each used `-timeout 5000 -n 1 -size --json -path` scoped to this repository,
with `file:` and the byte range below as a `size:` filter. Five rounds
rotated the three ranges. Timings include a new CLI process, pipe exchange
and JSON output. Returned paths were not copied; live size checks happened
after timing. [Raw lookup samples](research/ssd-copy-index-lookup-2026-10-23.csv)
retain counts and sizes without paths.

| Size band | Median lookup (ms) | Range (ms) | Matches | Returned |
| --- | ---: | --- | ---: | ---: |
| 32–128 MiB | 61.14 | 60.19–73.82 | 182 | 1 |
| 128–512 MiB | 63.62 | 58.14–65.57 | 0 | 0 |
| 512–2,048 MiB | 62.08 | 60.42–71.24 | 0 | 0 |

The returned candidate's indexed and live size both measured 65,228,800
bytes. Every reply reported complete volumes and no pending metadata.
Exit 10 for the nonempty range means the requested limit omitted matches;
the empty ranges exited 0. A sandbox pipe-access refusal was resolved by
repeating the same read-only query outside the sandbox.

The measured lookup cost is small compared with the wide-folder startup
delay, which makes bounded background hints plausible. It does not measure
integrated scheduling, permission and identity checks, destination setup,
deduplication against the walk or a sustained speedup. Empty ranges also
show why a policy must keep ordinary discovery working when no suitable
candidate exists.

### SSD early dispatch: before and after

Run on 2026-10-23 with `pwsh ./build.ps1 -Bench ssd_copy_wide` once before
and once after changing `Walk::list`. Each run used an untabulated mixed
warm-up, then five rounds alternating which wide case ran first. The SSD,
NTFS volume, fixture bytes, engines, worker counts, warming, observation and
final flush procedure were the same as above. Warm-ups took 12.920 s before
and 13.929 s after. Both runs checked 6,001 copied files and their total
size in every sample and removed their disposable fixtures.
[Before samples](research/ssd-copy-wide-before-2026-10-23.csv),
[after samples](research/ssd-copy-wide-after-2026-10-23.csv).

The change dispatches a folder's direct large files through the existing
lane before opening and creating its subfolders, on plans whose large lane
runs beside the workers. Destination names, conflict decisions, ring routing
and folder lifetime accounting still use their existing owners. Hard-disk
and share plans retain their ordering. No index query or admission change
is involved. The children-supplied case is a control: its large file was
already selected up front, and its six-file subfolders contain no large file.

The first timing column records when the destination **filename first
exists**, as observed by `Path::try_exists`; 0.176 s does not mean the
1,600 MiB file finished copying then. A destination can exist before its
data is written. This helps diagnose startup delay; it does not measure
first-byte transfer or individual file completion.
"Copy complete" is when Queue reports the entire 6,001-file operation
complete. "Including flush" also includes opening and calling `sync_all`
on every output file; it is the elapsed-time comparison used in the README.

| Case | Destination filename first observed (s) | Copy complete (s) | Including flush (s) | Flush-inclusive range (s) | Prepare + copy + flush (s) |
| --- | ---: | ---: | ---: | --- | ---: |
| Normal walk, before | 2.363 | 7.40 | 14.32 | 11.51–14.70 | 14.32 |
| Normal walk, after | 0.176 | 5.12 | 11.84 | 11.17–13.15 | 11.85 |
| Children supplied, before | 0.038 | 5.66 | 13.03 | 11.22–13.89 | 13.18 |
| Children supplied, after | 0.024 | 5.42 | 13.25 | 10.80–15.53 | 13.38 |

For the normal walk, median reported completion fell 30.8%, and every after
sample completed before the fastest before sample. Median time including
the final flush fell 17.3%; four of five corresponding rounds improved,
but ranges overlap. The control's median reported completion fell 4.1%,
while its flush-inclusive median increased 1.6%. This supports retaining
early dispatch for this startup delay; it does not establish a general
17% SSD throughput gain. The process-cycle medians fell in both cases
(walk 21.69 to 18.44 G; control 21.82 to 18.13 G), so attributing their
reduction to this change would be unwarranted.

These are not cold-cache measurements. The harness deliberately reads the
small sources before each case, and does not purge filesystem metadata or
control the SSD's caches. The large file uses unbuffered copying, and the
final destination flush does not make source reads cold. Matching those
conditions and repeating the control strengthens the comparison but does
not eliminate every cache effect or establish sustained media throughput.

Large-file existence was first observed at 0.162–0.180 s after submission
in every changed normal-walk sample, versus 2.261–2.637 s before. This
establishes earlier destination creation, not the time of its first byte
or its individual completion. Separate small/large completion times remain
unavailable for a mixed operation. The ordering change was committed as
`0df3df7`; it neither finds a large file deeper in an unvisited subtree nor
keeps the lane continuously occupied. Indexed hints still need their own
integrated benchmark, as do other SSDs, sustained writes and antivirus modes.

#### Competitor context

The 17.3% elapsed-time reduction compares Gozler before and after early
dispatch. Neither AngelCOPY nor FastCopy ran this mixed-file fixture, so
it is not a measured percentage lead over either tool. The older copy
measurements above also do not contain a direct FastCopy comparison.

There is a source-confirmed scheduling difference with AngelCOPY. In
`RunNativeJobs`, the published engine joins the small-file worker pool
before iterating its collected large files; `ExecutePlan` likewise finishes
`RunSmallPool` before processing `plan.big`. Gozler's separate SSD lane can
overlap these classes. This recheck also corrects the engine spec's former
claim that AngelCOPY already ran its large lane beside the small workers.
[AngelCOPY source, commit b5c63a72](https://github.com/vangel76/AngelCOPY/blob/b5c63a721073a6574667a625bc681d54af3f37df/AngelCopyRunner/NativeCopy.cpp).

FastCopy's official help describes overlapped read/write I/O and SSD
parallelism. It does not establish whether Gozler's dispatch change gives a
speed advantage over FastCopy. A direct comparison needs both competitors
on the same fixture, with equivalent copy options and completion/flush
timing. [FastCopy v5.12.0 help](https://fastcopy.jp/help/fastcopy_eng.htm).

### Files at once on simulated drives

Run on 2026-12-23 with `robocopy /mt` on drives that a WinFsp program simulates in memory, so nothing was written to the SSD. The hard disk moves 180 MB/s and does 100 operations a second, with a seek between two files. The share moves 110 MB/s, and each operation takes 1 ms. Each cell is one run, in MB/s. This compares numbers of files at once, not engines, and no real hard disk or share has confirmed it.

| File size | Hard disk, 1 | 2 | 16 | Share, 1 | 2 | 16 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 MB | 49 | 57 | 59 | 46 | 97 | 105 |
| 2 MB | 58 | 60 | 61 | 62 | 95 | 105 |
| 4 MB | 68 | 62 | 62 | 73 | 101 | 104 |
| 8 MB | 88 | 65 | 63 | 81 | 103 | 105 |
| 20 MB | 105 | 63 | 63 | 88 | 104 | 105 |

- **1,500 small files to the share** took 6.9 s with 2 at once and 1.5 s with 16.
- **300 small files on the hard disk** took 3.4 s with either number.

What the rows decide: from 4 MB a hard disk is fastest with one file at a time, and 2 at once is as slow as 16, so the search for a drive's number tries every step down to 1. A share gets 96 % or more of its speed for files from 4 MB with 2 at once, so its lane for them starts there.

A second run on 2026-12-24 chose the numbers that Automatic uses without a search. The hard disk is the same, and the SSD reads 550 MB/s and writes 500 MB/s. Seconds; the hard disk has two runs in opposite order with Gozler's engine, and the SSD has one or two with `robocopy /j /mt`, which uses the same Windows copy function.

| Case | 1 at once | 2 | 4 | 16 |
| --- | ---: | ---: | ---: | ---: |
| Hard disk, copy 300 files of 1 to 64 KB | 5.84, 6.17 | | 3.70, 4.07 | 3.92, 3.90 |
| Hard disk, move the same files | 5.18, 5.78 | | 3.99, 4.02 | 4.17, 4.81 |
| Hard disk, copy 80 files of 2 MB | 2.83, 2.65 | | 2.85, 3.20 | 3.26, 3.18 |
| SSD, copy 10 files of 200 MB | 7.20, 6.79 | 5.08, 4.71 | 4.89 | 4.67 |

- **A hard disk copies files under 4 MiB 4 at a time.** 16 gives the small files nothing more and slows the 2 MB files. The simulated disk cannot sort waiting requests as a real one does, so a real one can gain more: Seagate rates the Exos X16 at 170 random reads a second with 16 waiting.
- **An SSD copies 2 large files at once,** because more adds little. WinFsp passes the requests for one file to the simulated drive one after another, so a real SSD can gain less.

Then the engine itself, before and after the three changes, with the drive's type given to it because a simulated drive does not report one. Seconds, two runs each in opposite order; robocopy runs with `/mt:16`.

| Case | Before | After | robocopy |
| --- | ---: | ---: | ---: |
| Hard disk, 300 small files, copy | 4.36, 4.12 | 3.67, 3.45 | 3.63, 3.44 |
| Hard disk, 300 small files, move | 4.44, 4.36 | 3.59, 3.50 | 3.45, 3.44 |
| SSD, 10 files of 200 MB, copy | 6.26, 7.44 | 4.97, 4.93 | 4.25, 4.24 |
| SSD, 10 files of 200 MB, move | 6.17, 6.70 | 4.94, 5.26 | 4.26, 4.43 |
| SSD, 5,000 small files, copy | 2.07, 2.15 | 1.97, 1.70 | 4.07, 4.89 |
| SSD, 5,000 small files, move | 3.52, 3.12 | 3.11, 3.07 | 4.36, 4.43 |

### The size of the pieces

Run on 2026-12-24: `CopyFile2` with `COPY_FILE_NO_BUFFERING`, called directly, on simulated drives. The NVMe drive has the rated speed of the laptop's own SSD, 3,000 MB/s read and 1,050 MB/s write, and answers 320,000 requests a second with 32 at once. Seconds; each value is one run.

| Case | Files at once | `ioDesiredSize` 32 MiB | Left to Windows |
| --- | ---: | ---: | ---: |
| Two NVMe drives, 6 files of 200 MB | 2 | 1.64, 1.60 | 1.39, 1.33 |
| | 1 | 2.61 | 1.84 |
| Within one NVMe drive, 6 files of 200 MB | 2 | 1.85, 1.82 | 1.69, 1.77 |
| | 1 | 2.20 | 2.01 |
| Two SATA SSDs, 10 files of 200 MB | 2 | 4.94, 4.97 | 4.22, 4.25 |
| | 1 | 6.67 | 5.09 |
| SSD to a hard disk, 3 files of 200 MB | 1 | 4.97 | 4.22 |
| Within one hard disk, 3 files of 200 MB | 1 | 7.92, 7.89 | 18.63 |
| SSD to a USB drive, 2 files of 100 MB | 1 | 9.67 | 7.35 |

- **D9:** only a copy within one hard disk gets 32 MiB. 8 MiB took 8.40 s there.
- **On the laptop's real SSD** the question stayed open: 2 files of 500 MB at once took 7.7 to 13.7 s with 32 MiB and 6.9 to 23.3 s with Windows' size, three runs each, both with a median near 9.6 s. The drive was far below its rated speed, for a reason that was not found.

### Waiting for the disk in a move

Run on 2026-12-24 on the laptop's NVMe SSD: 32 new files of 32 bytes, each opened, flushed with `FlushFileBuffers` and closed. Three rounds in random order.

| Waits at once | ms for 32 files | Median for each file |
| --- | --- | ---: |
| 16 | 181.0, 32.8, 89.7 | 2.80 ms |
| 4 | 17.4, 18.2, 13.1 | 0.54 ms |
| 1 | 29.5, 40.0, 75.4 | 1.25 ms |
| 1, with one wait for all 32 files (`FLUSH_FLAGS_NO_SYNC` for the others) | 17.9, 23.7, 15.4 | 0.56 ms |

A move therefore waits with 4 threads on a local disk. One wait for a group is no faster than that on an SSD, and it is not measured on a hard disk.

What the wait costs a whole move, run on 2026-12-25 from NTFS to ReFS on that SSD, 500 files of 1 to 16 KB, seconds, in turn: Gozler 0.59, 0.58, 0.63, 0.62, 0.61; without the wait 0.21, 0.36, 0.21, 0.36, 0.26; robocopy, which does not wait, 0.34, 0.43, 0.34, 0.38, 0.32. So the wait takes about 0.7 ms of each small file.

On a hard disk even 4 waits are too many for larger files. Run on 2026-12-25: a move from a simulated SSD to a simulated hard disk of 180 MB/s, with Windows' file cache on. Seconds, three runs each, in turn.

| Files | 4 waits at once | Files of 4 MiB and more one at a time |
| --- | --- | --- |
| 100 of 500 KB | 1.44, 1.44, 1.42 | 1.42, 1.43, 1.45 |
| 40 of 4 MB | 2.70, 2.60, 2.62 | 1.57, 1.53, 1.47 |
| 20 of 8 MB | 2.55, 2.57, 2.57 | 1.29, 1.30, 1.31 |
| 8 of 30 MB | 3.83, 3.78, 3.81 | 1.77, 1.73, 1.66 |
| 2 of 100 MB | 1.36, 1.30, 1.41 | 1.29, 1.32, 1.30 |

The disk jumps between the files that are flushed at once. From 32 MB a file skips the cache, so its flush has little left to write. Moves from a hard disk and between two SSDs took the same time as before. One wait at a time for every file made 200 files of 1 to 64 KB 1 to 2 % slower, so small files keep 4.

Waiting for every file only after the last copy is not faster. Run on 2026-12-25 on the same simulated drives, and in the last row between two simulated SSDs, three runs each, in turn. The last column deletes without any wait, which a power loss would punish: the move ends early, but the drive has the data no sooner.

| Files | As now | All waits and deletes at the end | No wait: move ends / drive has the data |
| --- | --- | --- | --- |
| 40 of 4 MB | 1.47, 1.50, 1.48 | 2.24, 2.03, 2.01 | 0.72, 0.58, 0.53 / 2.23, 1.99, 1.93 |
| 100 of 500 KB | 1.42, 1.50, 1.48 | 1.61, 1.46, 1.63 | 0.17, 0.37, 1.47 / 1.53, 1.73, 2.83 |
| 200 of 8 KB | 2.42, 2.26, 2.26 | 2.48, 2.43, 2.33 | 0.30, 0.45, 0.32 / 2.42, 2.57, 2.41 |
| 500 of 8 KB, between two SSDs | 0.68, 0.72, 1.51 | 0.77, 0.90, 0.93 | 0.70, 0.59, 1.14 / 0.95, 0.85, 1.41 |

### A short copy of small files

Run on 2026-12-25 with a stand-alone program. The short copy opens the source, asks whether it has other streams, creates the destination with the attributes that the folder listing gave, reads, writes, sets the dates and closes both. It leaves out everything else that `CopyFile2` asks for each file. Both copied 16 files at once, in turn.

| Drives and files | `CopyFile2`, ms | Short copy, ms |
| --- | --- | --- |
| Simulated SSD, 10,000 files of 1 to 4 KB, first session, without the question about streams | 10,049, 7,310, 7,151 | 7,378, 6,485, 8,819 |
| Simulated SSD, the same files, second session | 7,003, 7,188 | 7,108, 7,872 |
| Simulated server, the same files, without the question about streams | 3,426, 3,561, 3,521 | 3,337, 3,378, 3,607 |
| The laptop's NVMe SSD, 300 files of 300 bytes | 197, 191, 313 | 544, 199, 438 |

The short copy made 13 calls a file instead of 24 on the simulated SSD and was not faster on any drive, so `CopyFile2` stays (D17). Of the 26 calls that `CopyFile2` makes on NTFS, 13 are questions, which took about 0.09 ms of 1.1 ms; the create of the destination took a third. Its flags `COPY_FILE_DISABLE_PRE_ALLOCATION` and `COPY_FILE_DONT_REQUEST_DEST_WRITE_DAC` save 3 calls and no time that shows in every round.

robocopy took 3.1 s for the 10,000 files on the simulated SSD, also in the same minutes, because of the order of the files and not of its copy. It calls `CopyFile2` for each file too, on Windows' thread pool. The stand-alone program had 16 threads copy the files of one folder at once, and creating files in one folder happens one after another. With one thread for each folder, as Gozler copies, `CopyFile2` took 2.89, 2.93 and 3.35 s, the short copy 2.79, 2.71 and 3.01 s and robocopy 2.99, 2.73 and 2.94 s; with the folders shared again, `CopyFile2` took 6.55 and 5.03 s. Gozler itself took 3.65 and 3.99 s, and robocopy beside it 3.33 and 3.85 s. On the real SSD stage D had robocopy slower than Gozler, in one run each; #205 measures small files there again.

### Files at once and logical processors

Run on 2026-12-25 on a laptop with 8 logical processors: 2,000 files of 1 to 3 KB in 40 folders, already in memory, from NTFS to ReFS on one NVMe SSD. Seconds, in turn.

| Processors that Gozler may use | 8 files at once | 16 files at once |
| --- | --- | --- |
| all 8 | 0.62, 0.64, 0.58, 0.56, 0.72 | 0.81, 0.83, 0.74, 0.65, 0.87 |
| 4 | 2.08, 1.32, 1.37 | 1.71, 1.36, 1.48 |

- **An SSD gets one file for each logical processor (D8).** 8 was faster than 16 in each of the five rounds with all processors, and took 4.2 G cycles instead of 4.5 G. Such files keep the PC 91 to 100 % busy, while the SSD, rated for about 320,000 requests a second, gets about 1,000.
- **A share still starts at 16.** From the same PC to a NAS with hard disks, 4,000 such files took 6.14 and 6.70 s with 8, 4.90 and 4.97 s with 16, and 4.61 and 4.70 s with 64: most of the time a file waits for the network.
- **Not measured:** files that must first be read from the SSD, for which more at once than processors can help, and a PC with another number of processors.

### The ring against Windows' copy on a hard disk

Run on 2026-12-25: the engine with Automatic, and with the ring's hard-disk profile for every file. The simulated hard disk of 180 MB/s takes 10 ms for a jump, and Windows' file cache was on. FakeDrive as it is keeps the cache off and counts each request that does not follow the last one exactly as a jump. Both make Windows' copy look up to twice as slow, so these runs used a build with the cache on, in which a request within 4 MiB of the last one is no jump, because a real disk sorts such requests. Seconds until the copy ends.

| Copy | Windows' copy | Ring |
| --- | --- | --- |
| Between two hard disks, 20 files of 8 MB | 1.38, 1.55, 1.33 | 1.64, 1.47, 1.50 |
| Hard disk to SSD, 20 files of 8 MB | 1.42, 1.34, 1.38 | 1.21, 1.35, 1.21 |
| Hard disk to SSD, 8 files of 30 MB | 1.80, 2.23, 1.79 | 1.53, 1.64, 2.27 |
| Between two hard disks, 2 files of 100 MB | 1.32, 1.30, 1.32 | 1.29, 1.29, 1.31 |
| Hard disk to SSD, 2 files of 100 MB | 1.24, 1.22, 1.26 | 1.22, 1.22, 1.24 |
| Within one hard disk, 12 files of 16 MB | 1.44, 1.45, 1.35 | 3.37, 3.35, 3.32 |

- **No case goes to the ring (D7).** It wins no copy in every run by more than the runs differ, and it loses clearly within one hard disk and, on the stricter disk, with files under 1 MB.
- **A move between two disks of files of 2 to 30 MB** was mostly faster with the ring. From an SSD to a hard disk the cause was the four waits (see "Waiting for the disk in a move"), and Windows' copy with one wait beat the ring there: 1.3 s against 1.9 s for the files of 8 MB.
- **A real hard disk was not measured** (#208). The ring also refuses a file that another program has open for writing, which Windows' copy copies.

### A large file beside small ones to a NAS

Run on 2026-12-25 from the laptop's NVMe SSD to a NAS with hard disks over a line of 1 Gbit/s, in turn, while other programs kept the PC 85 to 93 % busy. "Before" copies each file with `CopyFile2`; "Now" gives files of 4 MiB or more to the ring's share profile. Seconds until the copy ends, in the order of the rounds.

| Files | Before | Now |
| --- | --- | --- |
| 3 of 100 MB and 4,000 small ones | 7.26, 7.54, 7.14, 7.13, 8.03, 9.47 | 6.16, 5.16, 6.01, 7.21, 5.54, 5.86 |
| The 3 of 100 MB alone | 2.88, 3.36, 2.69, 2.68, 2.82, 3.74, 2.70, 2.63, 2.78 | 2.80, 2.77, 2.72, 2.68, 3.59, 2.73, 2.63, 3.29, 3.90 |
| The 4,000 small ones alone | 5.01, 4.65, 4.59, 5.28, 5.29, 5.74, 5.36 | 5.21, 4.62, 4.92, 5.65, 5.34, 5.07, 5.61 |
| 30 of 4 to 6 MB alone, sized but never written, so the SSD had nothing to read | 1.64, 1.60, 1.67, 1.55, 1.51, 1.72 | 1.39, 1.40, 1.82, 1.41, 1.39, 1.92 |

- **The mix takes 5.9 s instead of 7.4 s** (medians). In the first second, beside a large file, the NAS took 16 to 41 small files before and takes 356 to 638 now. One run now, of 7.21 s, was slower than the two fastest before.
- **Large files alone and small files alone take the same time:** the medians are 2.77 and 2.78 s, and 5.21 and 5.28 s. The files of 4 to 6 MB were faster in the median, but two of six runs were slower than every run before. Over all 27 rounds of the 3 large files with these values, the earlier batches included, the medians are 2.85 s now and 2.82 s before, and the means 3.21 and 3.05 s. In one batch of five, every run now was slower than every run before: 3.05 to 4.73 s against 2.62 to 3.02 s.
- **Blocks of 64 KiB cost the processor too much when no small file is copied:** the median of the copy's own work rose from 0.19 to 1.63 G cycles for the 3 large files. So the ring reads 1 MiB at a time then, and 64 KiB only beside small files. Run later that day, in turn, against the build from the same morning, and against yesterday's build for the large files alone:

| Files | `CopyFile2` | Ring, always 64 KiB | Ring, 1 MiB when alone (now) |
| --- | --- | --- | --- |
| 3 of 100 MB and 4,000 small ones, seconds | 8.44, 9.96, 10.54 | 8.36, 8.32 | 5.77, 7.09, 5.79; 6.36, 5.72, 6.41; 7.68, 5.92, 6.30 |
| The 3 of 100 MB alone, seconds | 5.02, 3.17, 3.92, 3.46, 3.56, 2.64, 3.63 | 2.75, 2.97, 3.03, 3.43, 3.18 | 2.85, 2.80, 2.67, 3.56, 3.86, 3.68, 3.25; 2.85, 2.94, 2.91, 2.80, 3.28 |
| The same, G cycles of the copy's own process | 0.14 to 0.33 | 1.55 to 2.01 | 0.42 to 0.47 |
| The 4,000 small ones alone, seconds | 6.50, 7.73, 5.65, 5.27 | | 6.26, 6.58, 4.94, 4.86 |

- **1 MiB blocks beside small files are too large:** with 64 small files at once the mix took 7.11, 7.83 and 9.25 s with them, and 4.78, 5.08 and 6.17 s with 64 KiB.
- **A file that stalls:** the ends of one file's requests were held back for a second in a test build. The next file filled the line at 11 to 12 MB in each 100 ms from about 200 ms later, and the copy took 2.75 s.
- **Not measured:** another server, a faster or a longer line, and a source on a hard disk, which still uses `CopyFile2`.
