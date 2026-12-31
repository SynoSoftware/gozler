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

The program `ssd_copy`, which this section, "SSD follow-up" and "SSD early
dispatch" used, was removed on 2026-12-30, because its questions are answered.
Commit f5497747 is the last one that has it.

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

### What the search costs a short copy

Run on 2026-12-27: 10,000 files of 1 to 4 KB, from a simulated NVMe drive to a simulated SATA SSD, which does not say what it is, so the copy searches for its number. Files a second while the copy ran, read from FakeDrive every 50 ms, in the first of three runs that looked alike.

| Second | Files at once | Gozler | `robocopy /mt:16` |
| --- | ---: | ---: | ---: |
| 0 to 1 | 16 | 3,000 | 3,390 |
| 1 to 2 | 8, a trial | 2,370 | 3,590 |
| 2 to 3 | 4, a trial | 1,540 | 3,440 |
| 3 to the end | 16 | 2,770 | |

The copies took 4.23, 4.39 and 4.79 s, and robocopy's 3.18, 3.37 and 3.24 s. To a simulated server the rate fell from 850 to between 640 and 820 files a second during the trials, and the copies took 12.46 s against 11.93 s. So a copy tries fewer files at once only after 10 seconds. robocopy itself took 2.81 to 3.77 s with 8 at once and 2.71 to 3.58 s with 16.

**Large files on such a drive:** 20 files of 64 MB took 3.14, 3.17 and 3.17 s, and robocopy 2.72 to 2.73 s. Gozler copies them one at a time, because the drive may be a hard disk, which is up to 1.7 times slower with 2 at once. `robocopy /mt:2` took 2.88 and 2.75 s.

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

A move therefore waited with 4 threads on a local disk. One wait for a group is no faster than that on an SSD, and it is not measured on a hard disk.

With 2,000 files the result is another one. Run on 2026-12-27 with a stand-alone script on the same SSD, the processors 14 to 35 % busy: 2,000 new files of 2 KB in 20 folders, written through the file cache, then each opened, flushed and closed. Milliseconds for all 2,000, two rounds in each order of the ways on C:, and two and one on V:.

| Way | C: (NTFS) | V: (ReFS) |
| --- | --- | --- |
| `FlushFileBuffers`, 4 at once | 720, 1,081, 783, 402 | 836, 985, 697 |
| `FlushFileBuffers`, 16 at once | 400, 478, 299, 420 | 382, 443, 489 |
| `FLUSH_FLAGS_NO_SYNC` on 1 thread, then one `FlushFileBuffers` | 627, 648, 708, 656 | 515, 586, 658 |
| The same on 4 threads | 269, 290, 476, 528 | 397, 367, 536 |
| The same on 16 threads | 240, 405, 239, 349 | 320, 375, 562 |

- **16 waits at once take about half the time of 4:** in every run on V:, and in the median on C:, where one run of 4 was as fast. The 32 files of the first table were too few to show it, because the 16 threads had hardly started when the files were done.
- **One wait for a group is no faster than 16 waits at once,** so the move keeps `FlushFileBuffers` for each file. A move to an SSD from an SSD or a share now waits with 16 threads (`volumes::SSD_SETTLERS`); every other move to a local disk keeps 4.

In a move the waits run beside the copy of the next files. A second script of the same day does that: 8 threads write the 2,000 files and hand each one on, at most 64 ahead, and other threads wait for the disk. Milliseconds from the first write to the last wait, two rounds, the second in the other order of the ways.

| Way | C: (NTFS) | V: (ReFS) |
| --- | --- | --- |
| No wait | 347, 394 | 147, 177 |
| `FlushFileBuffers` for each file, 4 threads (before) | 1,310, 1,819 | 1,163, 1,467 |
| `FlushFileBuffers` for each file, 16 threads (now) | 998, 1,193 | 897, 1,072 |
| Groups of up to 64 with `FLUSH_FLAGS_NO_SYNC` and one `FlushFileBuffers`, 4 threads | 1,032, 1,153 | 894, 1,034 |
| The same, 16 threads | 1,022, 1,057 | 931, 1,078 |
| `FlushFileBuffers` for each file, 16 threads, after all writes | 1,161, 1,145 | 863, 900 |

- **16 threads save a quarter to a third of the time of 4,** in every run.
- **Larger files lose nothing with 16 threads:** 32 files of 512 KB on C: took 318 and 319 ms with 4 threads, and 297 and 299 ms with 16.
- **Every other way ends at the same 0.9 to 1.2 s.** So this SSD takes about 0.4 ms to hold one small file safely, however the waits are arranged, and a move that waits cannot take less than that for its 2,000 files. `robocopy /move`, which does not wait, took 1.08 to 1.70 s for the whole move.
- **More than 16 threads gain nothing.** Run on 2026-12-28 with the same script, four rounds, the processors 79 to 100 % busy. On C: 16 threads took 1,531, 1,368, 2,735 and 1,125 ms, 32 took 2,679, 2,583, 1,218 and 1,406 ms, and 64 took 2,036, 2,137, 1,969 and 1,247 ms. On V: 16 took 1,522, 1,695, 872 and 1,053 ms, 32 took 1,057, 1,300, 772 and 916 ms, and 64 took 1,057, 1,420, 850 and 712 ms. No wait took 525 to 879 ms on C: and 200 to 297 ms on V:.
- **The wait is gone since 2026-12-28** (owner decision): no way to arrange it made a move as fast as robocopy's, which does not wait. The numbers of this section show why. The results without it are under [Against robocopy and rsync on real drives](#against-robocopy-and-rsync-on-real-drives).
- **Writing without the file cache gains nothing either.** The same script wrote each file of 4 KB with `FILE_FLAG_NO_BUFFERING`, so its data is on the disk when the write returns, and waited once for each group of up to 64 files. Three rounds on 2026-12-28, the processors 88 to 100 % busy. On C: such writes alone, with no wait, took 897, 1,230 and 1,308 ms, and with the waits 989 to 1,506 ms, where the cached writes with a wait for each file took 1,137, 1,124 and 1,547 ms and cached writes alone 416 to 625 ms. On V: they took 637 to 887 ms alone and 765 to 1,132 ms with the waits, against 1,093 to 1,143 ms and 207 to 526 ms. So the time goes to bringing each small file to the disk, about 0.4 ms each, however that is asked for.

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

The short copy made 13 calls a file instead of 24 on the simulated SSD and was not faster on any drive, so `CopyFile2` stays between local drives (D17). Of the 26 calls that `CopyFile2` makes on NTFS, 13 are questions, which took about 0.09 ms of 1.1 ms; the create of the destination took a third. Its flags `COPY_FILE_DISABLE_PRE_ALLOCATION` and `COPY_FILE_DONT_REQUEST_DEST_WRITE_DAC` save 3 calls. That run showed no gain in time in every round; a later one did ([Two flags of the copy](#two-flags-of-the-copy)).

robocopy took 3.1 s for the 10,000 files on the simulated SSD, also in the same minutes, because of the order of the files and not of its copy. It calls `CopyFile2` for each file too, on Windows' thread pool. The stand-alone program had 16 threads copy the files of one folder at once, and creating files in one folder happens one after another. With one thread for each folder, as Gozler copies, `CopyFile2` took 2.89, 2.93 and 3.35 s, the short copy 2.79, 2.71 and 3.01 s and robocopy 2.99, 2.73 and 2.94 s; with the folders shared again, `CopyFile2` took 6.55 and 5.03 s. Gozler itself took 3.65 and 3.99 s, and robocopy beside it 3.33 and 3.85 s. On the real SSD stage D had robocopy slower than Gozler, in one run each; #205 measures small files there again.

**On a real NAS the short copy is faster.** Run on 2026-12-29 with a stand-alone program on the NAS with hard disks over 1 Gbit/s, 500 files of 2,500 bytes in 25 folders, 16 threads, 12 rounds of every way in a random order, the processors 7 to 16 % busy. Here the short copy asks for other streams, and writes the destination without Windows' cache (`FILE_FLAG_NO_BUFFERING`), so the server answers each write before the copy ends. `CopyFile2` has the flag that Gozler passes to a share. Milliseconds, sorted:

| From, to | Way | Median | Each round |
| --- | --- | ---: | --- |
| The laptop, the NAS | Short copy | 449 | 414, 416, 419, 434, 441, 448, 449, 458, 464, 470, 475, 486 |
| | `CopyFile2` | 492 | 445, 449, 463, 470, 477, 487, 492, 502, 504, 519, 536, 543 |
| | `robocopy /mt:16` | 618 | 533, 536, 553, 558, 564, 607, 618, 628, 632, 635, 638, 646 |
| The NAS, the NAS | Short copy | 597 | 521, 525, 527, 553, 561, 594, 597, 628, 631, 645, 697, 719 |
| | `CopyFile2` | 726 | 647, 691, 704, 709, 712, 718, 726, 741, 772, 788, 795, 803 |
| | `robocopy /mt:16` | 824 | 727, 730, 733, 742, 778, 785, 824, 872, 875, 890, 902, 954 |

Every round of the short copy beats every round of robocopy on both ways; the rounds of the short copy and of `CopyFile2` overlap. In a run of 7 rounds within the NAS before it, one round of the short copy (697 ms) was slower than robocopy's fastest (686 ms). The copies had the right bytes, dates and permissions. A full NAS was not tested. The simulated server could not show this gain, because its limit is 850 new files a second. Gozler uses the short copy with a share since this measurement (D17).

**Gozler with the short copy.** `real_drives` on the same NAS on 2026-12-29, 2,000 files of 1 to 4 KB in 20 folders, 3 rounds in turn with robocopy. Seconds, and the share of the processors that was busy over the rounds:

| From, to | Program | Gozler | `robocopy /mt:16` beside it | Busy |
| --- | --- | --- | --- | --- |
| The laptop's SSD, the NAS | With the short copy | 1.60, 1.67, 1.78 | 3.03, 2.16, 2.60 | 46 to 93 % |
| | Before | 2.02, 1.87, 1.70 | 2.02, 2.24, 2.18 | 29 to 58 % |
| The NAS, the laptop's SSD | With the short copy | 1.15, 0.74, 0.95 | 2.21, 1.81, 1.95 | 65 to 79 % |
| The NAS, the NAS | With the short copy | 2.84, 2.53, 2.02 | 4.38, 4.05, 3.61 | 45 to 98 % |
| | Before | 3.62, 2.65, 2.61 | 3.42, 3.17, 3.49 | 31 to 56 % |

- **Every round with the short copy beats every round of robocopy beside it.** The rounds of the two Gozler programs overlap, so three rounds do not prove the gain over `CopyFile2`.
- **The simulated server refuses a step of the short copy,** so `CopyFile2` copied the files there: 22.2 calls a file with either program, and 11.91 to 11.95 s against 11.91 to 12.10 s.
- **Not measured:** a Windows server, and a full NAS.

The other cases on that NAS with this program, the processors 4 to 56 % busy:

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.25, 0.35, 0.37 | 0.36, 0.33, 0.34 | 0.87, 0.34, 0.38 |
| Synchronize, 200 files to copy | 0.56, 0.47, 0.41 | 0.46, 0.51, 0.58 | 0.72, 0.74, 0.80 |
| Mirror, 200 extra files | 0.51, 0.52, 0.81 | 0.47, 0.49, 0.63 | 0.67, 0.64, 0.67 |
| Copy 4 files of 64 MB within the NAS | 0.22, 0.24, 0.28 | | 0.25, 0.27, 0.28 |
| Move 2,000 small files within the NAS | 0.55, 0.35, 0.44 | | 7.65, 7.85, 8.29 |

Three rounds left two of these cases open, so they ran 12 rounds more, in 4 runs of 3, the processors 10 to 59 % busy. Seconds, the runs divided by semicolons:

| Case | Gozler | `robocopy /mt:16` | Medians |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.28, 0.29, 0.33; 0.28, 0.32, 0.34; 0.37, 0.35, 0.32; 0.27, 0.30, 0.29 | 0.97, 0.38, 0.34; 0.74, 0.30, 0.26; 0.80, 0.36, 0.24; 0.85, 0.39, 0.28 | 0.31, 0.37 |
| Mirror, 200 extra files | 0.71, 0.59, 0.52; 0.52, 0.65, 0.52; 0.51, 0.52, 0.49; 0.50, 0.61, 0.54 | 0.91, 0.67, 0.84; 0.65, 0.66, 0.84; 0.68, 0.78, 0.67; 0.64, 0.65, 0.80 | 0.52, 0.68 |

Mirror is faster than the robocopy run after it in each of the 12 rounds, though the two ranges touch. Synchronize with nothing changed is level: robocopy is slow in the first round of every run, and in the others neither is ahead.

### Two flags of the copy

Run on 2026-12-29 with a stand-alone program that calls `CopyFile2` for each file, one thread for each folder, every way in a random order in each round. `COPY_FILE_DONT_REQUEST_DEST_WRITE_DAC` leaves out the right to change permissions, which the copy does not use; robocopy passes it. `COPY_FILE_DISABLE_PRE_ALLOCATION` writes the file without first reserving its space.

The simulated SSD, 10,000 files of 1 to 4 KB in 100 folders, 16 threads. The processor time is that of the program and of FakeDrive together:

| Way | Seconds, sorted | Processor seconds, median |
| --- | --- | ---: |
| Neither flag, 7 rounds | 2.91, 2.93, 2.93, 2.95, 2.96, 2.97, 3.02 | 18.1 |
| Both flags | 2.70, 2.76, 2.76, 2.76, 2.78, 2.78, 2.80 | 16.4 |
| `robocopy /mt:16` | 2.40, 2.41, 2.41, 2.43, 2.44, 2.46, 2.48 | 16.1 |
| Neither flag, second run, 6 rounds | 2.89, 2.91, 2.91, 2.93, 2.94, 2.96 | 18.0 |
| `COPY_FILE_DONT_REQUEST_DEST_WRITE_DAC` alone | 2.79, 2.83, 2.83, 2.88, 2.89, 2.90 | 17.2 |
| `COPY_FILE_DISABLE_PRE_ALLOCATION` alone | 2.80, 2.81, 2.83, 2.83, 2.87, 2.87 | 17.1 |
| Both flags | 2.67, 2.72, 2.74, 2.77, 2.80, 2.80 | 16.6 |

Real drives, 500 files of 2,500 bytes in 25 folders, milliseconds, sorted:

| Drive | Neither flag | Without the right alone | Both flags |
| --- | --- | --- | --- |
| C: (NVMe SSD, NTFS), 8 threads | 131, 138, 138, 214, 242, 303 | 134, 146, 155, 175, 178, 602 | 112, 115, 118, 122, 124, 133 |
| The NAS, 16 threads | 634, 659, 703, 711, 751, 755, 801, 814 | 640, 715, 722, 728, 755, 800, 833, 843 | 625, 633, 646, 654, 660, 667, 680, 703 |

- **Every run with both flags beats every one without them on the simulated SSD,** in both runs. On the real drives the ranges touch, and the medians are 122 against 214 ms and 660 against 751 ms. The copies have the same permissions either way.
- **A full simulated drive reports its error at the same file with and without the flags,** also when Windows keeps the files in memory. No full share was tested, so a copy with a share reserves the space as before.
- **Three other ideas gained nothing** on the simulated SSD: threads that help with the largest folder once no new one is left (2.74 against 2.77 s), 8 threads (2.95 s), and 24 or 32 (2.83 and 2.91 s). 12 threads took 2.68 s against 2.76 s with 16, with ranges that touch.
- **Why robocopy is still ahead there is not known.** It creates the files one folder after another, and 8 to 9 of its 16 threads run at any moment. The stand-alone program in that order took 5.8 to 7.1 s, also with robocopy's flags, its thread pool and its call to `SetFileAttributesW` before each copy.

**Gozler with both flags.** The new program and the one before in turn on the simulated SSD, 3 runs of 3 rounds each on 2026-12-29, 10,000 small files, while the test kept the processors 99 to 100 % busy. Seconds, the runs divided by semicolons, and the lowest G cycles among the rounds of each run:

| Case | Program | Gozler | `robocopy /mt:16` beside it | G cycles, Gozler | G cycles, robocopy |
| --- | --- | --- | --- | --- | --- |
| Copy | New | 2.00, 2.16, 2.86; 3.02, 3.36, 3.04; 2.98, 3.17, 3.23 | 2.00, 2.15, 3.24; 3.25, 3.08, 2.96; 2.67, 2.93, 3.04 | 12.10, 16.50, 16.66 | 12.48, 16.93, 17.21 |
| Copy | Before | 3.28, 3.36, 3.23; 3.27, 3.24, 3.28; 3.19, 3.07, 3.31 | 2.76, 3.02, 3.22; 2.93, 3.09, 3.16; 2.79, 2.87, 2.80 | 18.24, 18.10, 17.96 | 17.08, 16.92, 17.20 |
| Move | New | 3.88, 3.89, 4.09; 3.97, 4.35, 3.77; 4.27, 4.18, 3.83 | 4.07, 4.05, 4.19; 3.91, 4.22, 3.94; 3.84, 4.05, 4.07 | 25.39, 24.87, 24.63 | 25.16, 24.83, 25.24 |
| Move | Before | 3.92, 4.05, 4.24; 4.18, 4.29, 4.24; 4.09, 4.23, 4.22 | 4.34, 4.07, 4.18; 3.88, 3.76, 3.69; 4.13, 3.91, 3.93 | 26.56, 26.80, 26.36 | 25.35, 25.10, 25.22 |

- **The new program is level with robocopy.** The medians are 3.02 against 2.96 s for the copy and 3.97 against 4.05 s for the move, and the ranges overlap. With the program before, every copy was slower than robocopy's in each of the 3 runs, and the medians were 3.27 against 2.93 s and 4.22 against 3.93 s.
- **A copy makes 21.2 calls a file, as robocopy's does,** where it made 24.2. A move makes 32.2 where it made 35.2 and robocopy's makes 28.3.
- **On C:** the copy of 2,000 small files took 0.79, 1.03 and 0.87 s against robocopy's 2.47, 2.14 and 1.49 s, the processors 65 to 98 % busy.

**The same program on the NAS,** source and destination both on its share, one run of 419 s on 2026-12-29, the processors 7 to 38 % busy. Seconds for each of 3 rounds:

| Case | Gozler | `robocopy /mt:16` |
| --- | --- | --- |
| Copy 2,000 small files | 2.31, 2.67, 2.60 | 3.09, 3.13, 3.27 |
| Copy 4 files of 64 MB | 0.25, 0.27, 0.25 | 0.25, 0.26, 0.28 |
| Move 2,000 small files | 0.38, 0.39, 0.44 | 7.40, 7.50, 6.75 |

Every round of the small files is faster than robocopy's, where a run earlier that day was mixed (2.95, 3.22, 2.53 against 3.01, 2.90, 2.73). The two programs did not run in turn, so how much of that comes from the changes between them is not measured.

### A new thread on a busy PC

Run on 2026-12-27 on the laptop, while other programs kept every processor at 100 %. A stand-alone program measured the time from the moment one thread hands work over until the other thread runs its first instruction. The first thread kept its processor meanwhile. Each range is over the rounds.

| The thread that takes the work | Median, ms | Worst, ms |
| --- | ---: | ---: |
| Waits on a Win32 event | 0.023 to 0.091 | 19 |
| Waits in `WaitOnAddress`, as Rust's `Condvar` does | 0.024 to 0.048 | 29 |
| Is new (`CreateThread`) | 36 to 161 | 994 |

The mean for a new thread was 66 to 207 ms. A new thread that started one priority step higher had a mean of 38, 35 and 0.4 ms in three rounds, so a higher priority does not help in every round. An operation starts three threads one after another before its first file (the one that prepares it, the one that runs it, and its first worker), so the engine's threads wait for the next job instead of ending (`gozler_winfs::threads`).

### Subfolders in turn on a NAS

Run on 2026-12-27 on a NAS with hard disks over a line of 1 Gbit/s, source and destination both on its share, while other programs kept every processor at 100 %: 1,600 files of 64 bytes in 400 folders, with the engine that set up the subfolders of a folder on one thread, one after another. Seconds, in turn; rsync ran once.

| Case | Gozler | `robocopy /mt:16` | rsync |
| --- | --- | --- | ---: |
| Synchronize, nothing changed | 5.56, 6.87, 3.44, 5.12, 3.67 | 2.09, 1.10, 0.69, 1.56, 0.60 | 80.2 |
| Synchronize, 200 files to copy | 14.21, 15.39, 5.67, 3.65, 5.76 | 2.22, 2.25, 1.31, 1.41, 1.46 | 69.8 |
| Mirror, 200 extra files | 4.95, 3.87, 3.36, 7.79, 5.86 | 6.45, 1.25, 2.19, 2.19, 2.18 | 219.1 |

A share has no index, so Synchronize runs as a copy that passes the files that are the same. For each subfolder that copy opened the source folder and opened and listed the destination folder, all on the thread that had listed the parent. To open, list and close one folder of that share takes 3.8 ms on one thread ("What a folder costs on a NAS"), so the 800 folders of both trees take 3 seconds on an idle PC and more on a busy one, where robocopy has 16 threads make its round trips at once. The test took 988 s, of which rsync took 369 s.

With the workers sharing the subfolders, run on the same day on the same share with 800 files in 400 folders, three rounds in turn, while the processors were 34 to 99 % busy. "Compares first" is the route of the Synchronize dialog, which lists both trees and then copies and deletes; a share has no index, so the engine itself copies first.

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` | rsync |
| --- | --- | --- | --- | ---: |
| Synchronize, nothing changed | 0.42, 0.43, 0.42; 0.43, 0.34, 0.31 | 0.33, 0.37, 0.36; 0.47, 0.28, 0.36 | 0.76, 0.30, 0.30; 0.92, 0.26, 0.26 | 22.4 |
| Synchronize, 200 files to copy | 0.69, 0.62, 0.92; 0.57, 0.67, 0.61 | 0.73, 0.80, 0.80; 0.70, 0.77, 0.91 | 0.90, 1.23, 1.00; 0.98, 0.89, 0.92 | 31.7 |
| Mirror, 200 extra files | 1.21, 1.18, 1.27; 1.03, 0.93, 0.90 | 0.68, 0.85, 0.63; 0.83, 0.58, 0.53 | 1.43, 1.07, 1.35; 0.73, 0.84, 1.00 | 25.6 |

The test ran twice, the second time after the semicolon and with rsync, which ran once.

Before, Gozler took 3 to 6 times as long as robocopy here. Now Synchronize with nothing changed is within 0.1 s of robocopy, behind in most rounds, and Synchronize with files to copy is faster in every round of the second run. Mirror that copies first is behind in most rounds: once the copy has met an extra file it lists both trees a second time to find them all. Mirror that compares first lists them once: 0.53 to 0.85 s against robocopy's 0.73 to 1.43 s.

Mirror that copies first now takes from its copy the destination folders that the copy merged into and wrote no entry into (`Roots::give`), so it lists none of them a second time, and reads only the source again. The same test, run twice later that day while the processors were 20 to 100 % busy, without rsync; each run took 102 s.

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.49, 0.44, 0.42; 0.53, 0.41, 0.48 | 0.46, 0.31, 0.37; 0.33, 0.39, 0.40 | 0.84, 0.47, 0.34; 1.01, 0.49, 0.39 |
| Synchronize, 200 files to copy | 0.61, 0.78, 0.53; 0.70, 0.61, 0.67 | 0.74, 0.83, 0.93; 0.85, 0.72, 0.77 | 1.01, 0.93, 0.98; 0.91, 1.00, 1.17 |
| Mirror, 200 extra files | 0.92, 0.87, 0.95; 0.84, 0.75, 0.84 | 0.85, 0.61, 0.68; 0.54, 0.56, 0.75 | 0.90, 0.92, 0.84; 0.79, 0.70, 1.07 |

Mirror that copies first took 0.75 to 0.95 s where it took 0.90 to 1.27 s before, and is now level with robocopy's 0.70 to 1.07 s. Synchronize with files to copy is faster than robocopy in every round of both runs. The 200 extra files alone take 0.22 to 0.33 s to delete with 16 threads and 0.70 to 0.87 s with one.

### A folder renamed right after a copy on a NAS

A move within one share renames each selected folder, so 2,000 files in 20 folders moved in 0.37 to 0.50 s where `robocopy /move`, which copies and deletes, took about 4 s. But in each of four runs on 2026-12-27 the NAS denied access to one of the 20 renames of the third move, each time another folder, and the move listed that folder as failed. The files had been copied into those folders a few milliseconds before.

A stand-alone script without Gozler shows the same: it copies 2,000 files within the share on 16 threads with `File.Copy`, renames the 20 new folders at once, and tries a refused rename again every 10 ms.

| Round | 1 | 2 | 3 | 4 | 5 | 6 |
| --- | --- | --- | --- | --- | --- | --- |
| Renames refused at first, of 20 | 0 | 1 | 1 | 0 | 0 | 0 |
| The refused one went at try | | 2, after 72 ms | 2, after 44 ms | | | |

After a write alone, without a copy from the share, no rename of 100 was refused. So the NAS still holds a copied file for a moment, and the rename of its folder goes through some tens of milliseconds later. The move now tries a folder's denied rename again as a delete tries a held file again (`moves::Run::place_entry`). With that, the same test passed on that share: the three moves took 0.46, 0.39 and 0.40 s and listed no folder.

### Against robocopy and rsync on simulated drives

Run on 2026-12-27 with `fake_drives`, twice, each with three rounds in turn; other programs kept the processors 16 to 45 % busy. Seconds, in the order of the rounds, the second run after the semicolon. A simulated drive does not say what it is, so the engine takes it for a drive that may seek. Rsync ran once; its times for the first five and the last three cases are from a run of the same day before this change.

| Case | Gozler | `robocopy /mt:16` | rsync |
| --- | --- | --- | ---: |
| Copy 10,000 small files to an SSD | 3.09, 3.80, 3.41; 2.59, 3.30, 3.49 | 3.33, 3.24, 3.20; 2.94, 3.08, 3.13 | 48.5 |
| Copy 10,000 small files to a server | 14.62, 11.93, 11.94; 14.65, 11.92, 11.92 | 12.18, 11.94, 11.94; 11.93, 11.92, 11.93 | 206.4 |
| Move 10,000 small files to an SSD | 4.13, 4.18, 4.17; 4.67, 4.52, 4.47 | 4.19, 4.04, 4.15; 3.86, 3.87, 3.92 | 57.5 |
| Move 10,000 small files to a server | 12.11, 11.95, 11.94; 11.96, 11.93, 11.94 | 11.95, 11.94, 11.92; 11.93, 11.92, 11.92 | 219.3 |
| Copy 20 files of 64 MB to an SSD | 3.18, 3.13, 3.14; 3.17, 3.13, 3.13 | 2.71 in all six | 10.7 |
| The same on the ring | 2.90, 2.87, 2.87; 2.92, 2.86, 2.87 | | |
| Copy 300 small files to a hard disk | 3.39, 3.38, 3.38; 3.38, 3.38, 3.38 | 3.38 in all six | 5.29 |
| Copy 6 files of 64 MB to a hard disk | 2.50, 2.49, 2.46; 2.52, 2.48, 2.52 | 6.11, 6.10, 6.11; 6.11, 6.10, 6.10 | 4.79 |
| The same on the ring | 3.04, 3.08, 2.97; 2.98, 2.97, 2.98 | | |
| Synchronize with a server, nothing changed | 0.05, 0.06, 0.07; 0.07, 0.08, 0.08 | 0.05, 0.05, 0.05; 0.06, 0.06, 0.05 | 19.8 |
| Synchronize with a server, 200 files to copy | 0.34, 0.35, 0.36; 0.36, 0.37, 0.39 | 0.30, 0.33, 0.32; 0.30, 0.32, 0.32 | 23.8 |
| Mirror to a server, 200 extra files | 0.34, 0.34, 0.31; 0.35, 0.35, 0.31 | 0.80, 0.76, 0.76; 0.84, 0.76, 0.75 | 40.6 |

- **The later changes to Mirror and to a move's waits change nothing here.** The program with them and the one before, run in the same minute for the last three cases while the processors were 40 to 100 % busy, made the same calls (1,267, 8,258 and 2,341 against 2,343) and took the same time: 0.08 to 0.11 s, 0.38 to 0.39 s and 0.33 to 0.37 s against 0.13 to 0.14 s, 0.39 to 0.41 s and 0.39 to 0.50 s.
- **The server takes 850 new files a second,** so 10,000 files take 11.9 s with any program.
- **A move to an SSD was level in the first run and 15 % slower in the second.** It uses the whole processor with either program, and Gozler's needs 28 G cycles where robocopy's needs 25, and 36 calls a file where robocopy's makes 28. A move then waited until each copy was on the disk before it deleted the source; robocopy does not ([measured](#waiting-for-the-disk-in-a-move)). Without that wait, on 2026-12-28 while the test kept the processors 99 to 100 % busy, the move took 6.00, 5.40 and 4.96 s and then 4.50, 6.44 and 4.75 s, where robocopy's took 5.10, 4.65 and 5.28 s and then 4.60, 5.18 and 4.61 s: neither is ahead. It makes 35 calls a file where robocopy's makes 28, and needs 26.4 to 26.6 G cycles against 25.4 to 25.6 G. The move to the server took 14.77, 11.99 and 11.99 s against 11.96, 12.48 and 12.10 s; the first round holds Windows' first contact with the share.
- **A drive that may seek gets one large file at a time.** That is 2.5 times as fast as robocopy when the drive is a hard disk, and 15 % slower when it is an SSD that does not say so. A real SSD says what it is and gets 2 large files at once. No way of copying one file at a time wins on both drives, which look the same to Windows. Run twice on 2026-12-28, 87 s each, the processors 61 to 100 % busy, seconds for each of 3 rounds: to the SSD, `CopyFile2` 3.26 to 3.53, the ring 3.03 to 3.72, the ring with one read and one write at a time 3.27 to 3.46, robocopy 2.74 to 2.89. To the hard disk, `CopyFile2` 2.53 to 2.57, the ring 3.06 to 3.21, the ring with one read and one write at a time 2.48 to 2.79, robocopy 6.12 to 7.02.
- **Since 2026-12-28 the copy tests whether such a drive seeks,** after its first large file, and copies 2 large files at once when it does not (`Walk::test_seeks`). Three runs of 62 s that day, the processors 19 to 97 % busy, seconds for each of 3 rounds. To the SSD: 2.78, 2.77, 2.78; 2.76, 2.77, 2.77; 2.79, 2.79, 2.83, where robocopy took 2.74, 2.71, 2.72; 2.71, 2.73, 2.71; 2.73 three times. To the hard disk: 2.55, 2.52, 2.59; 2.53, 2.51, 2.54; 2.54, 2.49, 2.56, where robocopy took 6.11 to 6.14: the test finds that the disk seeks, and its three reads do not show in the time. The copy to the SSD makes 1,977 calls and the one to the hard disk 761.
- **About 0.05 s are left, and their cause is not proven.** One file at a time copies at 388 MB a second and two at once at 472, so the first file, which runs alone before the test, and the last of the 19 that remain should cost about 0.03 s each. A test during the first file did not win its part back. Windows' copy holds its destination exclusively (a script tried every 0.2 s to open a copy of 430 MB on the NAS for reading while it was written, and 14 of 14 tries were refused), so that version paused the first copy once it had 16 MiB, tested, and resumed it. Two runs on 2026-12-28, 67 and 84 s, the processors 55 to 100 % busy: to the SSD 2.81, 2.82, 2.82 and 2.87, 2.84, 2.85, where robocopy took 2.73, 2.73, 2.76 and 3.78, 2.97, 4.39; to the hard disk 2.87, 2.82, 2.86 and 2.75, 2.73, 2.75, against 2.49 to 2.59 without the pause, and 833 calls against 761. It was removed.
- **Synchronize is up to 70 ms behind robocopy.** The comparison alone took 65 to 107 ms, and the copy starts after it; robocopy copies while it lists. The drives are not what the comparison waits for: a stand-alone script lists the 10,000 files in 100 folders of the simulated SSD in 20 to 23 ms on one thread and in 7 to 11 ms on 4 or 16, and those of the simulated server in 15 to 17 ms on 16 threads. The comparison needs the processor: Gozler used 0.21 G cycles in 0.08 s, about one processor at a time, where robocopy used 0.26 G cycles in 0.06 s. A drive that does not say what it is gets one listing thread (`Roots::open`), and the entries of both trees are then compared on one thread.
- **The three synchronization rows above are the Synchronize dialog,** which compares both trees and shows the list before it changes anything (`Request::Synchronize`). Sync and Mirror of the Copy dialog copy at once, without that list, as robocopy does, and `fake_drives` now shows this route beside the other (`Tool::AtOnce`). Run on 2026-12-28, three runs of three rounds, while other programs kept the processors 100 % busy. Seconds, the runs divided by semicolons:

  | Case | Gozler, with the list | Gozler, at once | `robocopy /mt:16` |
  | --- | --- | --- | --- |
  | Synchronize, nothing changed | 0.17, 0.25, 0.16; 0.22, 0.15, 0.14; 3.03, 0.15, 0.14 | 0.17, 0.12, 0.12; 0.12, 0.10, 0.16; 0.17, 0.13, 0.10 | 0.37, 0.16, 0.46; 0.24, 0.30, 0.22; 0.34, 0.25, 1.18 |
  | Synchronize, 200 files to copy | 0.44, 0.53, 0.55; 0.48, 0.46, 0.59; 0.57, 0.43, 0.47 | 0.41, 0.89, 0.42; 0.37, 0.47, 0.35; 0.38, 0.36, 0.34 | 0.81, 1.52, 1.32; 3.21, 0.84, 0.82; 1.27, 1.04, 1.08 |
  | Mirror, 200 extra files | 0.42, 0.59, 0.39; 0.40, 0.49, 0.37; 0.40, 0.40, 0.38 | 0.72, 0.52, 0.50; 0.45, 0.52, 0.51; 0.57, 0.58, 0.51 | 7.66, 3.86, 7.34; 3.94, 2.99, 2.35; 4.56, 4.34, 8.34 |

  On a busy PC both routes are ahead of robocopy, which then waits for its 16 threads. At once, a synchronization needs fewer processor cycles than robocopy: 0.20 G against 0.28 G with nothing changed, and 0.67 to 0.71 G against 0.82 to 0.84 G with 200 files to copy, in 1,273 and 7,139 calls. A Mirror at once needs 0.57 to 0.59 G against robocopy's 0.62 to 0.65 G, in 2,873 to 2,886 calls; with the list it needs 0.43 G, because it reads each tree once. The destination of these cases is the root of a share, where the source folder gets no name (`Source::is_unnamed`).

  A run of the same day while the processors were 23 % busy before it: with nothing changed, at once took 0.11, 0.07 and 0.08 s, with the list 0.08, 0.15 and 0.09 s, and robocopy 0.26, 0.09 and 0.06 s. With 200 files to copy, at once took 0.30, 0.32 and 0.31 s, with the list 0.38, 0.40 and 0.38 s, and robocopy 0.32, 0.32 and 0.33 s. The Mirror took 0.47 to 0.52 s at once and 0.34 to 0.42 s with the list, where robocopy took 1.11 to 1.68 s. So at once a synchronization is level with robocopy on a quiet PC and ahead of it on a busy one, and the route with the list is 0.06 to 0.08 s behind with files to copy: its copy lists the folders with work again, after the comparison has listed them.

  Robocopy shows what it would do only in a run of its own (`/l`), and then lists both trees again to copy. A script ran that on the same simulated drives, in the minute of a `fake_drives` run, the processors 36 to 100 % busy: the preview took 0.07 to 0.18 s and the copy after it 0.33 to 0.59 s, together 0.43, 0.44, 0.78, 0.49 and 0.72 s, and 1.83 s once. Gozler with the list took 0.38, 0.43 and 0.45 s in that minute, at once 0.32, 0.38 and 0.36 s, and robocopy without a preview 0.34, 0.47 and 0.41 s.
- **The first copy to the simulated server took 2.7 s longer than the next ones** in both runs, all before the first file. Windows causes it: a script without Gozler that calls `Directory.Exists` on the simulated share waits 2,668 ms at the first call and 1 ms at each later one, also after FakeDrive starts again. Gozler runs before robocopy in the test, so it pays that wait. On the real NAS the same step took 27 to 79 ms.

### Against robocopy and rsync on real drives

Run on 2026-12-27 with `real_drives`, each program in turn, three rounds, while other programs kept the processors 15 to 99 % busy. Seconds. Source and destination are folders of one drive.

On C:, an NVMe SSD with NTFS that the service indexes:

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` | rsync |
| --- | --- | --- | --- | ---: |
| Copy 2,000 files of 1 to 4 KB | 1.66, 0.68, 0.81 | | 2.05, 1.82, 1.56 | 7.36 |
| The same, a second run | 1.25, 0.85, 0.65 | | 1.68, 1.55, 1.51 | |
| Copy 4 files of 64 MB | 7.22, 8.39, 8.32 | | 0.12, 0.11, 0.10 | 5.80 |
| The same through Windows' cache, on 2026-12-28 | 0.16, 0.10, 0.12 | | 0.11, 0.11, 0.11 | |
| Move 2,000 files of 1 to 4 KB | 0.06, 0.11, 0.05 | | 2.33, 2.56, 2.53 | 9.19 |
| Synchronize 800 files, nothing changed | 0.13, 0.05, 0.04 | 0.03, 0.02, 0.02 | 0.17, 0.05, 0.05 | 1.07 |
| Synchronize, 200 files to copy | 0.14, 0.24, 0.14 | 0.15, 0.13, 0.16 | 0.18, 0.23, 0.19 | 1.82 |
| Mirror, 200 extra files | 0.07, 0.08, 0.08 | 0.06, 0.06, 0.05 | 0.17, 0.16, 0.14 | 1.58 |

- **A move renames,** so it takes a fortieth of the time of `robocopy /move`, which copies and deletes.
- **With the index,** the comparison of the Synchronize dialog reads no folder from the disk. It is 2 to 3 times as fast as robocopy.
From C: to V:, a ReFS volume of the same PC, the processors 30 % busy outside the run:

| Case | Gozler | `robocopy /mt:16` | rsync |
| --- | --- | --- | ---: |
| Copy 2,000 files of 1 to 4 KB | 0.58, 0.44, 0.51 | 0.80, 0.92, 0.81 | 4.65 |
| Move 2,000 files of 1 to 4 KB | 3.12, 2.70, 1.86 | 1.70, 1.65, 1.08 | 5.43 |

- **The copy is 1.7 times as fast as robocopy's, and the move takes 1.7 times as long.** The move is the same copy and then waits until each file is on the disk before it deletes the source (D13), which adds 1.4 to 2.6 s for the 2,000 files, 0.7 to 1.3 ms each. The processors were 43 to 58 % busy during Gozler's move and 63 to 85 % during robocopy's, which does not wait ([measured before](#waiting-for-the-disk-in-a-move)).
- **Without the wait the move takes 1.18, 1.35 and 1.17 s** where robocopy's took 1.44, 1.58 and 1.47 s (owner decision of 2026-12-28: a move deletes each source right after its copy, as `robocopy /move` does). That run began with the processors 37 % busy; its copy took 0.66, 0.60 and 0.62 s against 0.89, 0.77 and 0.87 s. In the run before it, with the processors 100 % busy at its start, the move took 1.61, 1.54 and 1.71 s against 1.56, 2.16 and 1.86 s, and the copy 1.02, 0.64 and 0.58 s against 0.96, 0.90 and 1.04 s. Each run took 41 to 51 s.
- **A move from C: to the NAS takes 2.27, 2.05 and 2.86 s** where robocopy's took 3.41, 4.19 and 3.48 s, the same day, the processors 41 % busy before the run.
- **With 16 waits at once the move took 1.69, 1.37 and 1.79 s** where robocopy's took 1.52, 1.30 and 1.29 s in the same run, later that day while the processors were 58 to 100 % busy. Every round is faster than each of the three with 4 waits. The move is still behind robocopy's in the median, by the time the disk needs to hold 2,000 files safely. The copy of that run took 0.77, 0.48 and 0.58 s against robocopy's 0.80, 0.79 and 0.78 s.

On a share of a NAS with hard disks over a line of 1 Gbit/s, which has no index:

| Case | Gozler | `robocopy /mt:16` | rsync |
| --- | --- | --- | ---: |
| Copy 2,000 files of 1 to 4 KB | 2.83, 3.05, 2.83 | 3.66, 3.54, 3.25 | 116.3 |
| Copy 4 files of 64 MB | 0.24, 0.26, 0.27 | 0.27, 0.28, 0.44 | 4.96 |
| Move 2,000 files of 1 to 4 KB | 0.46, 0.39, 0.40 | 8.02, 8.03, 8.19 | 107.6 |

The same on 2026-12-28, with the move that does not wait for the disk and the test for a drive of unknown kind, the processors 17 to 98 % busy; the three runs took 48 s, 101 s and 442 s:

| Case | Gozler | `robocopy /mt:16` |
| --- | --- | --- |
| C:, copy 2,000 files of 1 to 4 KB | 1.04, 1.38, 1.13 | 1.49, 2.33, 1.79 |
| C:, move 2,000 files of 1 to 4 KB | 0.05, 0.28, 0.05 | 2.77, 3.74, 2.34 |
| NAS, copy 2,000 files of 1 to 4 KB | 3.95, 3.53, 3.64 | 4.66, 4.40, 4.25 |
| NAS, copy 4 files of 64 MB | 0.24, 0.30, 0.32 | 0.31, 0.35, 0.37 |
| NAS, move 2,000 files of 1 to 4 KB | 0.39, 0.40, 0.43 | 7.43, 8.09, 7.94 |
| NAS, Synchronize 800 files, nothing changed | 0.41, 0.38, 0.38 | 0.74, 0.33, 0.32 |
| NAS, Synchronize, 200 files to copy | 0.49, 0.67, 0.53 | 0.94, 0.94, 0.75 |
| NAS, Mirror, 200 extra files | 0.87, 0.85, 0.87 | 0.72, 0.83, 0.90 |

The three NAS synchronizations are Sync and Mirror of the Copy dialog, which copy at once. The Synchronize dialog, which compares first, took 0.43, 0.37, 0.40; 0.78, 0.78, 0.65; and 0.83, 0.68, 0.66 s.

Its Synchronize and Mirror are under [Subfolders in turn on a NAS](#subfolders-in-turn-on-a-nas). The NAS copies the large files itself, so they take as long with either program.

- **The 4 files of 64 MB on C: were 70 times slower than robocopy's on 2026-12-27.** A file of 32 MiB or more was copied without Windows' cache (D8), and this SSD wrote 20 to 45 MB a second that way on this day. Windows' own `CopyFileExW`, called by a stand-alone script for one file of 64 MB, took 0.03 and 0.11 s through the cache and 3.06 and 1.43 s with `COPY_FILE_NO_BUFFERING`. Robocopy copies through the cache, so it returns while the data is still in memory. A second script copied an existing file of 62 MB and then called `FlushFileBuffers` on the copy: through the cache the copy returned after 0.03 s and was on the disk after 1.48 s; without the cache it returned after 1.99 s. So the drive itself wrote only 30 to 40 MB a second, and the cache hides that from the person, as long as the files fit in memory. The runs that chose D8 ended each copy with `FlushFileBuffers`: they compared the time until the data is on the disk, not the time until the copy returns.
- **Between SSDs a file under 256 MiB now goes through the cache** (`volumes::SSD_UNBUFFERED_FROM`, owner decision of 2026-12-28). The same 4 files then took 0.16, 0.10 and 0.12 s where robocopy took 0.11 s in each round of that run, 70 times less than before and level with robocopy. The processors were 47 to 59 % busy during Gozler's rounds, which copy 2 such files at once, and 75 to 83 % during robocopy's, which copies all 4 at once. The whole run took 13 s.
- **What robocopy does,** read in the decompilation of `robocopy.exe` 10.0.26300 on 2026-12-28. It copies every file, at every size, with one `CopyFile2` call with the flags `0x02000008` and without `COPY_FILE_NO_BUFFERING`, which only `/J` adds. It imports no `FlushFileBuffers`: a `/MOVE` deletes each source on the thread that copied it, right after the copy. It lists a source folder and its destination folder with `NtQueryDirectoryFile` into a buffer of 64 KB, merges the two sorted lists, and queues that folder's files and then its subfolders to one thread pool, so copies run while the walk goes on. After each copy it opens the destination again and sets the times and attributes, which Gozler leaves to `CopyFile2`.
- **Robocopy's flag `COPY_FILE_DONT_REQUEST_DEST_WRITE_DAC` (`0x02000000`) saves nothing on the NAS.** A stand-alone script copied 143 files under 8 KB to the share on one thread, in turn with and without the flag, in 9 rounds: 797 to 1,032 ms with it and 829 to 1,111 ms without, with neither ahead in the rounds.

Since 2026-12-28 the copy of a Mirror also keeps what it listed of the source folders, so the comparison after it reads the source no second time. On the simulated server that is 2,388 calls where it was 2,888. Mirror with 200 extra files on the same NAS, the new program and the one before in turn, seconds for each of 3 rounds, the processors 40 to 100 % busy:

| Program | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| New | 0.75, 1.01, 0.80 | 0.89, 0.74, 0.64 | 1.94, 1.50, 1.39 |
| Before | 0.89, 1.10, 0.99 | 0.82, 0.87, 0.70 | 1.21, 0.89, 1.89 |
| New | 1.01, 0.82, 0.79 | 1.00, 0.67, 0.73 | 1.97, 1.18, 2.72 |
| Before | 1.15, 1.44, 3.22 | 1.18, 1.09, 1.08 | 2.54, 3.93, 1.94 |

All cases with the new program, two runs of 112 and 103 s, each begun when the processors were 15 to 25 % busy:

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.52, 0.41, 0.35; 0.45, 0.46, 0.50 | 0.43, 0.43, 0.26; 0.35, 0.42, 0.41 | 1.08, 0.34, 0.26; 1.12, 0.30, 0.30 |
| Synchronize, 200 files to copy | 0.51, 0.86, 0.61; 0.72, 0.58, 0.72 | 0.66, 0.64, 0.80; 0.70, 0.71, 0.78 | 0.90, 1.04, 0.97; 0.87, 0.90, 1.12 |
| Mirror, 200 extra files | 0.74, 0.62, 0.68; 0.87, 0.76, 0.60 | 0.73, 0.57, 0.57; 0.59, 0.72, 0.60 | 0.80, 0.68, 0.93; 1.35, 0.73, 0.75 |

- **Synchronize with nothing changed was still behind robocopy's second and third rounds,** by about 0.1 s. Robocopy's first round is the slow one, and Gozler's is not.
- **45 ms of it were the preparation,** which read both folders three times, one call after another.

Since 2026-12-29 the preparation skips the first of these readings when the destination is there, and makes the other two at the same time (`prepare::synchronize`). It takes 26 to 36 ms where it took 41 to 48 ms, in every run. Synchronize with nothing changed on the same NAS, the new program and the one before in turn, the processors 19 to 60 % busy, seconds for each of 3 rounds:

| Program | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| New | 0.38, 0.38, 0.42 | 0.32, 0.38, 0.38 | 0.73, 0.31, 0.34 |
| Before | 0.38, 0.34, 0.41 | 0.32, 0.29, 0.41 | 0.82, 0.30, 0.27 |
| New | 0.38, 0.36, 0.35 | 0.37, 0.38, 0.40 | 0.84, 0.38, 0.29 |
| Before | 0.44, 0.41, 0.44 | 0.34, 0.34, 0.32 | 0.85, 0.33, 0.32 |
| New | 0.36, 0.41, 0.45 | 0.32, 0.46, 0.42 | 0.82, 0.29, 0.29 |
| Before | 0.39, 0.42, 0.45 | 0.39, 0.39, 0.37 | 0.73, 0.37, 0.37 |

The rounds of the two programs overlap, so only the preparation is proven faster and not the whole. All cases with the new program, one run of 102 s, the processors 22 to 57 % busy:

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.34, 0.32, 0.47 | 0.39, 0.40, 0.35 | 0.84, 0.28, 0.36 |
| Synchronize, 200 files to copy | 0.62, 0.80, 0.54 | 0.72, 0.60, 0.70 | 0.94, 0.94, 0.87 |
| Mirror, 200 extra files | 0.56, 0.86, 0.58 | 0.55, 0.67, 0.54 | 0.63, 0.75, 0.63 |

**How much a faster walk could still gain there.** A stand-alone program listed two equal trees of 400 folders on that NAS, 12 or 14 rounds of every way in a random order, milliseconds:

| Way | Median | Range |
| --- | ---: | --- |
| `robocopy /e /mt:16`, the whole run | 239 | 228 to 270 |
| Each folder by itself, 16 threads | 223 | 210 to 244 |
| Each folder by itself, 32 threads | 217 | 204 to 239 |
| Source and destination folder in turn, as the copy walks, 16 threads | 230 | 214 to 260 |
| The same, 32 threads | 236 | 207 to 245 |

In another run, the flag that asks for a folder and the class of information that robocopy asks for gave medians of 233 to 242 ms, where the way that Gozler lists gave 248 and robocopy took 275, with ranges that overlap. Later runs with less scatter showed that the flag does help; see "Folders opened as folders" below.

**No question about a share to gozlerd.** Until 2026-12-29 prepare asked gozlerd for the totals of a folder on a share, and for a comparison, for which it opened the folder and the destination again. gozlerd names its volumes by GUID and a share has none, so it never had an answer. The program `gozler` takes 15 ms longer with one request for the status than without. Prepare now asks only about folders on local volumes (`Identity::is_local`). The preparation of a Synchronize on the same NAS takes 9 to 16 ms where it took 25 to 33 ms, and that of a copy to the NAS 15 to 25 ms where it took 31 to 43 ms, in every run. The new program and the one before in turn, Synchronize with nothing changed, the processors 19 to 61 % busy:

| Program | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| New | 0.36, 0.37, 0.32 | 0.40, 0.36, 0.38 | 0.82, 0.38, 0.31 |
| Before | 0.35, 0.40, 0.39 | 0.35, 0.31, 0.30 | 0.85, 0.34, 0.29 |
| New | 0.40, 0.40, 0.43 | 0.37, 0.32, 0.32 | 0.81, 0.37, 0.27 |
| Before | 0.36, 0.33, 0.44 | 0.42, 0.40, 0.31 | 0.82, 0.30, 0.29 |
| New | 0.31, 0.37, 0.32 | 0.37, 0.38, 0.42 | 0.78, 0.34, 0.38 |
| Before | 0.32, 0.45, 0.39 | 0.40, 0.33, 0.33 | 0.70, 0.37, 0.29 |

The whole is still within the scatter of this NAS. The simulated server scatters less and shows it, seconds for each of 3 rounds:

| Case on the simulated server | Sync and Mirror buttons | Synchronize dialog | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.02, 0.02, 0.03 | 2.74, 0.07, 0.10 | 0.04, 0.10, 0.05 |
| Synchronize, 200 files to copy | 0.28, 0.28, 0.28 | 0.33, 0.36, 0.41 | 0.29, 0.30, 0.32 |
| Mirror, 200 extra files | 0.30, 0.32, 0.33 | 0.35, 0.35, 0.34 | 0.78, 0.77, 0.79 |

The 2.74 s are Windows' first call to a new share name. The dialog's route compares both trees first, because a person looks at the result before it starts.

Every case on the NAS with the new program, the processors 6 to 70 % busy:

| Case | Gozler | `robocopy /mt:16` |
| --- | --- | --- |
| Synchronize, nothing changed | 0.38, 0.40, 0.40 | 0.79, 0.33, 0.35 |
| Synchronize, 200 files to copy | 0.65, 0.72, 0.67 | 1.01, 0.86, 0.89 |
| Mirror, 200 extra files | 0.75, 0.64, 0.57 | 0.65, 0.68, 0.66 |
| Copy 2,000 small files | 2.95, 3.22, 2.53 | 3.01, 2.90, 2.73 |
| Copy 4 files of 64 MB | 0.23, 0.29, 0.26 | 0.27, 0.27, 0.27 |
| Move 2,000 small files | 0.34, 0.47, 0.40 | 7.66, 7.19, 7.49 |

**Folders opened as folders.** An open can tell Windows that it expects a folder (`FILE_DIRECTORY_FILE`). Gozler did not say so until 2026-12-29. A stand-alone program listed two equal trees of 400 folders on the same NAS with 16 threads, 15 rounds of every way in a random order, the processors 5 to 8 % busy, milliseconds:

| Way | Median | Range |
| --- | ---: | --- |
| `robocopy /e /mt:16`, the whole run | 231 | 212 to 263 |
| `FindFirstFileExW` by path | 199 | 188 to 217 |
| As Gozler listed | 217 | 212 to 228 |
| The same without the right to read attributes | 215 | 207 to 229 |
| The same with the pattern `*` | 215 | 213 to 223 |
| The same with `FILE_DIRECTORY_FILE` | 196 | 188 to 208 |

Every round with the flag is faster than every one without it. Reading what the folder is between the open and the listing does not cancel the gain: 186 ms against 210 in a second run of 17 rounds, where a few rounds overlap. Why the flag helps was not examined. Every open for a listing now asks for a folder, and an entry that is none is opened again without the flag.

The new program and the one before in turn, Synchronize with nothing changed, the processors 21 to 68 % busy:

| Program | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| New | 0.31, 0.37, 0.29 | 0.38, 0.31, 0.37 | 0.72, 0.30, 0.36 |
| Before | 0.37, 0.42, 0.38 | 0.34, 0.45, 0.36 | 0.77, 0.30, 0.36 |
| New | 0.29, 0.34, 0.29 | 0.30, 0.29, 0.29 | 0.84, 0.36, 0.25 |
| Before | 0.35, 0.32, 0.33 | 0.36, 0.39, 0.44 | 0.72, 0.33, 0.37 |
| New | 0.26, 0.36, 0.30 | 0.33, 0.29, 0.29 | 0.84, 0.33, 0.24 |
| Before | 0.31, 0.42, 0.37 | 0.34, 0.36, 0.30 | 0.83, 0.40, 0.27 |

The median of Gozler is 0.30 s with the new program and 0.37 s with the one before, and robocopy's without its slow first rounds is 0.33 s. The rounds of all three overlap, so Gozler is level with robocopy here and not proven faster. All cases in one run of 101 s with the new program, the processors 19 to 66 % busy:

| Case | Gozler | Gozler, compares first | `robocopy /mt:16` |
| --- | --- | --- | --- |
| Synchronize, nothing changed | 0.29, 0.36, 0.36 | 0.29, 0.33, 0.30 | 0.70, 0.32, 0.25 |
| Synchronize, 200 files to copy | 0.46, 0.52, 0.52 | 0.72, 0.78, 0.67 | 0.73, 0.75, 0.75 |
| Mirror, 200 extra files | 0.70, 0.71, 0.53 | 0.62, 0.58, 0.61 | 0.80, 0.65, 0.72 |

On C: (NVMe SSD, NTFS) the flag changes nothing: Synchronize with nothing changed took 0.13, 0.05, 0.05 and 0.12, 0.05, 0.05 s with the new program, 0.12, 0.05, 0.05 and 0.10, 0.05, 0.05 s with the one before, and robocopy 0.05 to 0.17 s.

The simulated drives with the same program, 287 s, seconds for each of 3 rounds:

| Case | Gozler | `robocopy /mt:16` | Processors busy |
| --- | --- | --- | --- |
| Copy small files to an SSD | 2.28, 3.26, 3.44 | 1.96, 2.77, 3.20 | 99 to 100 % |
| Copy small files to a server | 14.59, 11.90, 11.90 | 11.92, 11.92, 11.93 | 42 to 48 % |
| Move small files to an SSD | 4.17, 4.28, 4.30 | 4.11, 4.12, 4.39 | 99 to 100 % |
| Move small files to a server | 11.92, 11.91, 11.91 | 11.93, 12.00, 11.93 | 53 to 74 % |
| Copy large files to an SSD | 2.77, 2.74, 2.75 | 2.71, 2.71, 2.71 | 32 to 77 % |
| Copy small files to a hard disk | 3.37, 3.37, 3.37 | 3.38, 3.38, 3.38 | 17 to 19 % |
| Copy large files to a hard disk | 2.48, 2.60, 2.57 | 6.10, 6.11, 6.11 | 10 to 25 % |
| Synchronize with a server, nothing changed | 0.03, 0.03, 0.02 | 0.04, 0.04, 0.06 | 56 to 75 % |
| Synchronize with a server, 200 files to copy | 0.28, 0.28, 0.29 | 0.29, 0.32, 0.31 | 39 to 90 % |
| Mirror to a server, 200 extra files | 0.32, 0.34, 0.30 | 0.81, 1.19, 0.76 | 33 to 83 % |

The last three rows are the Sync and Mirror buttons. The test failed for three cases in which every run was slower than robocopy's: the large files to an SSD, and the two Synchronize cases of the dialog, which compares first (0.06, 0.07, 0.07 and 0.32, 0.36, 0.38 s).

**The checks before Mirror's deletes cost no measurable time there.** Run on 2026-12-29 with a stand-alone program on the same NAS: 200 extra files, one in each of 200 folders, 16 threads, 12 rounds of every way in a random order, the processors 10 to 11 % busy. The NAS refuses the POSIX delete (error 87), so every way uses the classic one. Milliseconds:

| Way | Median | Range |
| --- | ---: | --- |
| As Mirror: open both folders, ask the source for the name, check the file, read its attributes, delete | 313 | 233 to 397 |
| The same without reading the attributes a second time | 273 | 226 to 490 |
| Without the source | 270 | 223 to 324 |
| From the root of the destination, with the check of the file | 297 | 217 to 407 |
| The same without that check | 298 | 221 to 433 |
| As robocopy: `SetFileAttributesW`, `DeleteFileW` | 336 | 257 to 449 |

All ranges overlap, so to leave out a check gains nothing that shows.

### What a folder costs on a NAS

Run on 2026-12-27 with a stand-alone program that only reads: the same 400 folders of that share, each variant in turn, in two or three rounds. Milliseconds for all 400.

| Threads that list at once | 1 | 2 | 4 | 8 | 16 | 32 | 64 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Open, list, close each folder | 1,735 to 2,290 | 970 to 1,088 | 598 to 634 | 481 to 495 | 469 to 483 | 473 to 502 | 486 to 542 |

The NAS lists no more folders a second with 32 or 64 requests at once than with 16, so more threads cannot make a Synchronize faster than robocopy's there. A comparison lists a share with 16 threads (`settings.workers.share`) and no longer with one for each processor, which is 2 or 4 on a small PC.

| Calls for each folder | 1 thread | 16 threads |
| --- | --- | --- |
| Open, close | 863, 874 | 106, 121 |
| Open, read its attributes and reparse tag, close | 826, 889 | 112, 131 |
| Open, list, close | 1,522, 1,553 | 357, 376 |
| Open, read its attributes and reparse tag, list, close | 1,496, 1,513 | 355, 355 |
| `FindFirstFileExW` by path with `FIND_FIRST_EX_LARGE_FETCH`, `FindClose` | 1,290, 1,292 | 351, 356 |

To read what a folder is after it is opened costs no round trip on a share, so that check stays. With 16 threads these ways to list end at the same time. An open that asks for a folder (`FILE_DIRECTORY_FILE`) was not among them, and is about 10 % faster ([measured](#subfolders-in-turn-on-a-nas)).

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
