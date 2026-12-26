# Copy: what is still to measure

The six stages of this plan are written: no lost file, no copy that stands
still, all workers for one copy, a slow drive that no longer blocks a fast one,
right totals, and a Mirror that reads both drives at once. Their rules are in
`docs/DESIGN.md`, and their checks after install in
[ui-after-install.md](ui-after-install.md). What is left is to measure numbers
that came from other tools.

## Schedule

| When | What | Issue |
|---|---|---|
| When the owner approves the writes to the SSD | The worker count and the 32 MiB limit on an SSD | #205 |
| Later, when the drives are at hand | Hard disks, USB drives and network shares | #208, #209 |

## The measurement on an SSD

#205 lists the runs. They change numbers only: the worker count of the
Automatic setting, the 256 files of a package and the 32 MiB limit. Without a
clear winner, today's numbers stay. The rows of `docs/BENCHMARKS.md` that are
not valid are replaced.

As #205 describes them, the runs write about 39 GB: 34 GB for the 20 files of
each size, and 5 GB for the small files.

## Not in this plan

- **A list ordered by size for the small files.** The total work is the same in
  any order, and no measurement shows a gain.
- **What else grows with millions of files** (#213).
- **Two copies between SSDs at once,** and a delete that makes room for a copy.
  Nothing was measured.
- **Reorganising code** (#207, #211, #212), the texts of #210, and the test
  files of #176. They stay issues.
- **The suspicions of #200.** Each needs its proof first.
