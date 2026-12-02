# Index memory

gozlerd keeps each volume's index in RAM, and no file name in it reaches
`pagefile.sys`. It does this with less RAM than the working-set pin of
`20f4c94`, which kept about 520 MB, every private byte of the process, in
RAM.

## Why

A search reads the index under the volume's read lock. When Windows paged the
index out, as it did during a C++ build, the journal tail and each search read
it back one page at a time while they held the lock, and a search waited about
a minute. The pin of `20f4c94` (`run::keep_resident`) stopped that: the
working-set minimum became the private bytes plus 32 MB. It also kept about
300 MB more in RAM than before: the result snapshots, the allocator's free
memory and the buffers of finished searches, which no search waits for. And a
minimum chooses no pages: Windows still trims by age, so it can write an index
page, file names included, to the pagefile.

The reasoning and the figures per buffer are in two design notes, which this
plan follows: `fable-ram-open.md` and `fable-design-ram.md` (the session's
scratchpad, 2026-12-01). The owner chose where they differed.

## Schedule

**Scheduled:** now (2026-12-01). One implementer writes every part; the owner
builds once at the end. Parts 1 to 7 and 9 land together. Part 8, the 4-byte
file sizes, is not written yet: it is a change of its own, made after the rest
is committed and benched, which the owner accepts only if matched bench runs
agree.

## Words

**Locked pages:** memory that `VirtualLock` keeps in RAM. Windows documents
that a read of a locked page never waits for the disk, and that a locked page
is never written to the pagefile while it is locked.

**Index pages:** the memory a `VolumeIndex` takes its buffers from
(`index::Pages`). gozlerd's index pages are locked pages; a test's or a
bench's are the heap.

## The parts

1. **The index takes its memory from a source.** `VolumeIndex::with_ids`
   takes an `index::Pages`. Its entry columns, the folder table, the name
   arenas and tables, the dense and wide file-ID maps and the folder lookup
   table are `allocator_api2` buffers of that source. `VolumeIndex::new`
   gives the heap, for tests and benches. The permissions (one buffer of
   their bytes, which every filtered request reads under the lock), the
   folder links' targets and the folder links table the server keeps between
   requests (`links::StoredLinks`) are in the index pages too, because they
   hold paths or are read under the lock. An index's other small side
   tables, such as the sparse file-ID map and the change note, stay on the
   heap. A buffer grows by a 64th at a time for both sources, because a
   locked buffer grows without a copy, and a larger step's slack would be
   committed, locked RAM that nothing reads.
2. **gozlerd's source is `gozler_winfs::LockedPages`.** Each buffer is its
   own `VirtualAlloc` range: reserved four times larger than asked, committed
   in place as the buffer grows, locked with `VirtualLock` at each commit,
   and released with `VirtualFree`. A buffer that outgrows its range moves to
   a new one, and so does a buffer that shrinks (`shrink_vec`). Because a buffer
   grows in place, `make_room` makes no copies of the entry columns and name
   buffers for this source; it still grows the hash tables off the lock.
3. **Nothing else is locked,** except the `gozlerd.exe` image, locked once at
   startup. The working-set minimum is the locked bytes plus a small margin:
   Windows lets a process lock about as much as its minimum. If Windows
   refuses the image lock, the margin is 32 MB of unlocked room, as the pin
   had. If Windows refuses an index lock, gozlerd keeps running with those
   pages unlocked, logs it once, and tries again on each supervisor scan.
4. **The pin goes.** `run::keep_resident` and its call in
   `Supervisor::settle_memory` are removed.
5. **`--status` shows the index pages.** `DaemonStatus` gains the bytes the
   index pages hold and the bytes of them that are locked (additions, so
   `PROTO_VERSION` stays). "Other allocator memory" becomes the allocator's
   bytes less the result snapshots, because the indexes are no longer in the
   allocator.
6. **Result snapshots stay pageable,** so nothing reads them under an index
   lock: a page copies the rows it reads before it takes the read locks
   (`ResultRows::page_placed`, `SnapshotRows::page`). A search's page reads in
   holds of at most 1,024 rows (`HOLD_ROWS`), so the copy stays within the
   memory budget of a window's first chunk; a result snapshot's page, at most
   4,096 rows, is copied whole, 64 KB, and read in one hold. A check of the
   matches (`SnapshotRows::check_matches`) tests the changed entries under
   the lock and compares them with the rows' slots after it. A sort again touches its rows before its hold. A row
   stays 16 bytes. A snapshot expires after 2 minutes instead
   of 10; `PER_USER` and the cap stay.
7. **The index shrinks, with no data lost:**
   - The folder-only values (`first_child`, `descriptor`, `below`, 16 bytes
     an entry) move to a folder table of one row per folder, 20 bytes with
     the folder's change time (`rc:`). Each entry gets a 4-byte `folder`
     column, the row of its folder values or, for an entry without a row,
     its change time. A row is made when an entry first gets a child, a count or a
     descriptor, and freed when the entry is removed.
   - The folder lookup table (`dir_children`) keeps only each folder's entry
     number, and hashes its parent and folded name from the columns, as
     `NameStore::by_bytes` does for names.
   - The wide file-ID map (ReFS) keeps only each file's entry number, and
     hashes the ID from the `frn` column.
   - `NamePair` takes 8 bytes: a folded name's length comes from the next
     name's offset, and a separately stored original-case name carries its
     length in two bytes before it.
   - A build of an NTFS volume makes the file-ID map dense from the MFT's
     record count (upstream goz `dd10552`), so the build holds no hash map of
     every record. The columns are not reserved from the record count, as
     goz does, because they grow in place and a reservation would commit and
     lock the MFT's free records too.
8. **File sizes in 4 bytes**, with a side map for files of 4 GB and more and
   the folders' sums in the folder table. Its own change, judged by matched
   bench runs, because every search with sums reads each match's size.
9. **The allocator.** mimalloc 3 collects only the calling thread's heap, so
   each thread that does large work collects its own: a tail after its build
   (`run::return_bootstrap_memory`, which returns the memory at once), and a
   request's encoder after its last page (`run::return_freed_memory`, which
   keeps mimalloc's purge delay).

## Expected memory

From the design notes' per-buffer figures, for `C:` (2.35 M entries, about
0.45 M folders) and `V:` (0.33 M entries, ReFS):

| | Before | After |
|---|---|---|
| Index bytes per entry, `C:` | about 120 | about 100 |
| Index pages, both volumes | 378 MB allocated | about 300 MB, all locked |
| Locked in RAM | 520 MB (the pin) | about 300 MB index + image |

The 135 bytes-per-entry budget of `tests/memory.rs` is measured again by the
owner's build.

## What only a build can show

- That `VirtualLock` accepts about 300 MB on the owner's PC, and the time a
  commit and lock takes under the write lock.
- The bench cost of the folder table and the 8-byte `NamePair` on the search
  path, and of part 8.
- What the 80 to 90 MB of other allocator memory holds after part 9.

## When this plan is done

Its rules move to `docs/DESIGN.md` ("Answering under load", "Memory budget")
and this file is deleted.
