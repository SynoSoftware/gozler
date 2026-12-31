# Design

## Workspace

gozler is seven crates:

- **`gozler-core`**: pure, OS-agnostic. USN, MFT and folder-listing parsing, the index and the steps that bring it up to date after each journal batch, the folder walk, the query engine, the wire protocol, CSV output, and `es`-compatible argv parsing. Tests run on any OS.
- **`gozler-winfs`**: the thin `unsafe` Win32 layer (`windows-sys` only). Buffers, typed structs, and opaque handles; it never parses an ioctl record payload. It depends on nothing else in the workspace, enforced by cargo-deny.
- **`gozler-daemon`** (`gozlerd`): bootstrap, USN journal tail, the tokio named-pipe server, and Windows service integration.
- **`gozler-client`**: the blocking named-pipe client, with the state of the service and the scope-folder check, which `gozler` and the window share. Its error types build on every OS; the pipe is Windows only.
- **`gozler-cli`** (`gozler`): the `es`-compatible CLI.
- **`gozler-ui`** (`gozler-ui`): the gozler window, a native Win32 window that searches, copies, moves and deletes files and, in Commander mode, browses folders. Its `core` module decides what the window shows and holds no Win32 type, so its tests run on any OS; its `win` module holds every Win32 call; `app` joins them. "The window" describes it.
- **`gozler-fileops`**: the engine of the window's file operations: copy, move, delete, rename and new folder, with a queue of operations that wait for each other. It runs in the window's process with the person's own permissions (see "File operations"). It holds no `unsafe`; its Win32 calls go through `gozler-winfs`. "The copy, move and delete engine" describes it.

The command line splits by one rule: what asks the operating system is in `gozler-cli` and `gozler-client`, and everything else is in `gozler-core`, where CI tests it on Ubuntu. `gozler-core` owns the parsing, the vocabulary tables, the help text, the date resolver, the request built from a working directory and a query start it is given, the evaluation, and the output rows. `gozler-cli` reads the arguments, the working directory, the clock and the time zone, resolves drive-relative folders, talks to the pipe through `gozler-client`, and writes to stdout or the export file.

## Index coherence

gozler indexes fixed NTFS and ReFS volumes that have a drive letter or a mount folder; removable drives, other filesystems (exFAT, FAT32) and volumes with no mount, such as Windows' hidden recovery partition, are out of scope and are not tracked, because no program opens a path on a volume without a mount. The set of indexed volumes follows the machine: within a minute, a fixed NTFS or ReFS volume that appears (an attached VHD, an unlocked BitLocker drive, a Dev Drive) is indexed, and a volume that is removed leaves the index. The listing asks each volume on a thread of its own and waits at most 20 s for all of them (`gozler_winfs::enumerate_volumes`), so a disk that does not answer delays the start of the service by that time once and keeps no other drive out: its volume stays `bootstrapping` with an empty index, so a search that reaches it says that results may be missing, until a later listing gets an answer (`VolumeState::unanswered`). One that is indexed already stays. A volume whose drive letter changes is indexed again, because its full paths print with the old one; a further mount folder that comes or goes costs no rebuild, because a search reaches the volume through the folder link on the drive that holds the folder. gozlerd holds each indexed volume open, and Windows refuses to remove a disk while a handle on it is open, so each volume handle has a removal notification (`gozler_winfs::DeviceNotification`). When Windows asks to remove the disk, as Safely Remove Hardware does, gozlerd lets go of the volume before it answers, so the removal succeeds; the volume stays out of the index until Windows says how the removal ended, and a removal that another program refuses has it indexed again at once. A disk pulled without asking leaves the index at once. A `-path` scope on no indexed volume is an error (exit 4, with a message that names the folder), never an empty answer, because an empty answer reads as "no such file". The Include settings can leave out a volume, and folders and names on it (see "Include settings").

The daemon answers queries from the moment it starts. A volume is `bootstrapping` until its first build finishes, and like `rescanning` it marks results incomplete; a volume never indexed that cannot be opened is reported `failed` at once, with the reason, and retried on the same budget as a tail that exits.

Every start builds each index from the volume, because nothing is saved between runs. Each build starts from the root folder's file ID, read from the volume: record 5 on NTFS, and ReFS's own. On NTFS the build reads the MFT once, with `FSCTL_QUERY_FILE_LAYOUT`, which gives each file every name, its attributes, size and date; it is also the size and date pass of "Sizes and dates". One pass instead of two halves the MFT read after a boot (measured on 2 million entries: 10 s instead of 22 s), and that read is most of the time a volume stays `bootstrapping`. When that pass stops part way, at a read that fails or a page that does not parse, the MFT enumeration (`FSCTL_ENUM_USN_DATA`) runs into the same index and names the files the pass did not reach, so a failed read never drops a file from the index. The enumeration gives one name of each file, so their other hard links are missing, and their sizes and dates stay unknown. Every name on the volume is indexed, the NTFS metadata files such as `$Boot` and those under `$Extend` included. A saved journal cursor on its own must never skip that build: it would tell a fresh, empty index that it is current, and the daemon would serve an empty volume as `live`. The index itself is never saved (see "Not planned").

ReFS has no MFT and answers neither request, so a ReFS build walks the folders from the root. It opens each folder by its 128-bit file ID, with backup semantics so that permissions hide no name, and lists it with `FileIdExtdDirectoryInfo`, which gives each name its file ID, attributes, size and date; the walk is also the size and date pass. It reads each folder's security descriptor from the handle it lists the folder with (see "Visibility"). A folder reparse point, such as a junction, is indexed but not entered. A folder that cannot be listed is tried once more after all the others, and one that fails twice leaves out only what is below it: the build ends, and the volume counts as partly read (see "Sizes and dates"). Only a root that cannot be listed fails the build. When a folder failed twice, the build lists the root once more, because a disk that stopped answering for a while fails every folder that was left, and a build that fails is tried again. The walk is slow next to an MFT read: 30 s for the 250,000 entries of a Dev Drive with a cold cache, about 24 times longer per entry. ReFS file IDs are 128 bits, so a ReFS volume reads its journal as V3 records (`READ_USN_JOURNAL_DATA_V1`), and its index keys entries on the whole file ID. NTFS keeps V2 records, because asking it for V3 records switches every record to V3, and its index keeps 8 bytes per file ID, keyed by record number. The daemon decides the width from the volume's filesystem (`Filesystem::ids`, `VolumeIndex::with_ids`), never from the root's ID, so a ReFS index keys whole IDs from before its first build.

A walk lists one folder at a time, so, unlike an MFT read, it can meet an entry twice or miss one that moves. The journal cursor is taken before every build, so each change made during the walk replays. A name the walk meets again never renames its entry: a file met in a second folder is a hard link and keeps both names, and a folder met again moved during the walk, so its replayed rename record moves it. A hard link renamed during the walk can be listed twice or never, so until the reads pass the journal's next USN at the walk's end, or first find nothing new, every renamed file also has its links reconciled (see "Hard links"). The tail's listing of missed folders, below, is a walk too, so its changes replay the same way. A folder moved during the walk from a part not yet listed into one already listed is never listed, and the journal records no change to what it holds. So a rename record for a folder the index lacks makes the tail list that folder and everything under it, and one for a file the index lacks makes the tail read the file's size and date. A folder that is being deleted, which Windows allows only when it is empty, is skipped; a listing by the tail that fails twice for any other reason starts a rescan.

The index is a cache of the filesystem, and a cache that cannot prove it is coherent must rebuild itself. Every sync-loss path (journal wrap, a parse anomaly, a journal that cannot be read at startup, reads that stop answering, even a sick disk that leaves a journal read pending forever, which a supervisor cancels, or a tail thread that exits outright, which the same supervisor revives on a bounded budget) ends in one of three states:

- **in sync**, provably (phase `live`);
- **rescanning**, with a full rescan scheduled (phase `rescanning`); or
- **offline** (phase `offline`, or `failed` once retrying has stopped), reported as no longer tracking. A volume that can never have a journal is `snapshot`: complete as of its last build, and said so once in `--status` instead of on every result page. Only a read-only volume, a filesystem without journals or a volume that rejects the request makes a snapshot; a journal that cannot be created or read for now, such as on a full or waking disk or during a deletion, leaves the volume `offline`, and its rebuild waits for the journal, so it rebuilds once, with a cursor. A first build does not wait, because an index without live updates still answers searches.

There is never a silent fourth state.

Some irregularities do not lose sync and are not rescanned. A delete for a file ID the index does not hold has nothing to remove. A record number that NTFS has given to a new file has its stale entries removed in place. Both are normal while the journal replays changes made during the build, so a rescan would rebuild the same index; they are counted, and `--status` shows the counts. An entry whose walk to the root is longer than the hop limit has no full path and is left out of results. That happens briefly when the replay applies an old move on top of the newer scan, which can close a loop in the parent links until the later moves arrive, and permanently for a real folder tree that deep, which a rescan would rebuild the same way. Neither case starts a rescan. An entry whose folder the index does not hold yet goes below lost+found, under a placeholder for the folder, and has no full path until the folder's record fills the placeholder. A build reads the MFT one record after another, as FILE_LAYOUT gives them, so it makes and fills a placeholder for each entry it reads before its folder: 54,554 on the owner's `C:` by late 2026, while nothing stayed below lost+found. So `--status` shows the entries that still have no full path (`VolumeStatus::orphans`), not the placeholders made. `--status`, the daemon handshake, and every result page decide a volume's state with a single shared rule, so a client can always tell whether the results it just got are complete. A request reads each volume's phase while it holds that volume's index, so the state a page reports is the state of the index that answered it.

A reply reads its rows from the index again when it builds each page (see "Rows on demand"), so a page shows each file as it is then, and leaves out a row that no longer answers the search as it ran: a row whose file was deleted or whose slot holds another file, a row that left the search's folder scope, and a row whose folder has no full path now. Each page's total is the match count less the rows left out so far, because `gozler` reads the last page's total and exits 10 when it shows fewer rows. A file renamed or moved inside the scope may no longer match the search, and is sent anyway, with its new name. A volume whose index a rebuild replaced, or whose entries `optimize_storage` gave new indexes, sends no more rows, and the pages after it set `volumes_incomplete`, so the client knows the answer is incomplete.

## Hard links

A hard-linked file is one record with several names, and a USN record names only one of them.

- **Everything 1.4** never sees a hard link created after its index was built. Per the [Everything documentation](https://www.voidtools.com/support/everything/), *"changes made to a hard link will only update the first hard link entry."* Only a manual **Tools -> Options -> Indexes -> Force rebuild** picks it up. This is a long-standing, documented limitation.
- **gozler** reconciles hard links live. A hard-link-change record names only one link (and may name a dead one), so gozler opens the file by its ID, asks that handle for every name (`FileHardLinkInformation`, and `FileHardLinkFullIdInformation` on ReFS, whose folder IDs are longer) and reconciles the index to exactly that set: names added or removed are applied, not just size and dates. Each name comes with its folder's file ID, not a path, because during the replay of a build the index may not yet know a folder's current name. The names of `FindFirstFileNameW` are paths that would each have to be opened, which Windows refuses for files that only its own installer may read. A walk that cannot complete (it failed part way, or a link's folder is not indexed yet) is not applied as a partial set, because that would delete the names it left out. The file keeps its names and waits in `VolumeIndex::unread_links`, and the tail reads it again on the beat that reads open files' sizes (`settle::read_unread_links`, every 3 seconds): first at the next beat, then after each failure half as often, down to once in 64 beats. Each file's beats are offset by its file ID, and a beat reads at most 256 files, because the tail reads no journal while it reads them. The file leaves the list when a walk succeeds or finds it gone. `--status` shows how many files wait (`VolumeStatus::unread_links`). At most 4,096 files wait. When the list is full, the files already at the longest wait give up their places, so files that never read cannot keep out those a retry would fix; a file given up, or turned away when none is at the longest wait, is not read again and counts in `link_reconciles_dropped` until a rescan. The first time each kind of failure happens on a volume, gozlerd logs it at info level, so its log says why walks fail. A file that is gone by the time of the walk is left to its delete record. While the tail replays the changes made during a folder walk (see "Index coherence"), every renamed file has its links reconciled this way too, because the walk can list a renamed link twice or never. So does every renamed file of an index that may lack names (`VolumeIndex::may_lack_names`): the Include rules left some out, or the last build could not read all of the volume. The gap is visible, never silent.
- **Everything 1.5** (beta) does track new and renamed hard links.

## Include settings

The Include settings decide which drives, folders and names the index holds, for every user of the PC. Settings > Index edits them (see "The Index page"), and `gozler_core::include` owns their rules, so the service, its count and the window read them alike.

- **Only an administrator saves them.** They are the value `Include` of `HKLM\SOFTWARE\Gozler`, as JSON (`IndexSettings`). Only administrators and the system can write that key, so Windows proves who saved the settings, and the pipe needs no trust check of its own (`docs/SECURITY.md`). Every user can read it. A value that is missing or does not parse gives the defaults, which index everything, and gozlerd logs why.
- **`SettingsSaved` makes gozlerd read the value again** and apply it when it differs from what gozlerd applies. Any client may send it, because it can only apply what an administrator saved. A gozlerd that is not running reads the value when it starts.
- **A rebuild is asked for the same way.** Rebuild all on the Index page writes a new token, the time, to the value `Rebuild` of the same key, then sends `SettingsSaved`, so the pipe needs no request and no trust check of its own. gozlerd rebuilds every indexed volume when it reads a token it has not seen; the token saved when it starts asks for nothing, because a start builds every volume. A volume's tail rebuilds it between journal batches (`RescanReason::Asked`), which does not count against the rescan budget, and a volume with no tail gets one, as for changed rules below. One value of `VolumeState` says what a volume's index owes (`Owed`), and a build clears it, so a rebuild and a rules change that arrive together cause one build, and a request during a build causes one more. When the supervisor gives up on the tail started for a rebuild, the volume fails with "the rebuild asked for did not run".
- **The nearest check box at or above an entry decides.** Each drive has a check box, and a folder has one only where it differs from the folder above, so a new folder follows the folder above it, and a folder that is renamed or deleted loses its own choice. To index only `C:\Users\ana`, a person unchecks `C:\` and checks `C:\Users\ana`. Each drive is keyed by its volume GUID path, so a new drive letter keeps its choices, and keeps its name as last seen for the row of a drive that is not connected. A drive without an entry follows "Include new fixed drives automatically"; the window saves an entry for every drive it shows, so a drive is new only until the next save.
- **Name patterns, Exclude hidden and Exclude system** leave out a matching entry, and a matching folder with everything in it, also below a checked folder. A pattern matches the name with `*` and `?`, ignoring case and accents, as search does.
- **A folder above a checked folder stays as the path to it,** so the checked folder has a full path. The search finds that folder, but none of its other entries.
- **A drive with nothing checked is not indexed.** The supervisor removes it at once, as it removes a drive that is gone, and status lists it as left out, so the window shows it as "Left out" and leaves it out of Location. A drive that becomes checked is added from the supervisor's last list of the machine's volumes, without waiting for the next scan.
- **A build reads the whole volume, then removes what the rules leave out** (`VolumeIndex::apply_rules`), because a folder's path is known only once every folder is read. It then compacts the entry table, so the memory of the removed entries returns.
- **A change acts in each volume's tail thread,** so it never races a journal batch. A change that only leaves more out removes the entries in place. A change that keeps anything the index does not hold (`VolumeRules::adds_to`) rebuilds the volume, which reads as `rescanning` meanwhile; that rebuild does not count against the rescan budget. A volume with no tail, a `snapshot` or one whose tail the supervisor gave up on, gets a new tail, as after a restart, whose first build reads the volume with the new rules, even when they only leave more out. Until that build begins, a `snapshot` volume reads as `offline`, so its results are flagged incomplete while its index follows the old rules, also while the new tail fails to start; when the supervisor gives up on it, the volume fails with "the changed Include settings were not applied".
- **The journal follows the rules.** The index keeps the file ID of each folder it left out, so a record inside one is dropped, and a change below an unchecked folder costs nothing. Every other record is checked before it is applied: a folder that moves or is renamed into a left-out place is removed with what is below it; a folder that moves out of a left-out folder is listed, as the missed-folder walk lists a folder after a rename; and an entry whose attributes change so that it is no longer left out is read as an entry the build missed. A folder that is renamed or moved away from the check boxes saved below it is listed too, because the rules then keep what those check boxes left out: after a rename of `Data` to `Data2`, no choice names the unchecked `Data\Old`. A hard link keeps only the names the rules keep. The index does not hold the others, so it cannot tell which of a file's names a record is about. So a record in a left-out place about a file the index holds, and every rename of a held file, has the file's names read again, which also removes a file with no name left that the rules keep.
- **Dates created keeps each entry's date created,** for `dc:`, `-dc` and the window's Date created column. It is a field of the `Include` value (`IndexSettings::dates_created`), not a value of its own, so `SettingsSaved` applies it by the route above; a value saved before it existed reads as off. It is off by default, because it adds 8 bytes per entry to the service's memory. Turning it on keeps what the index does not hold (`VolumeIndex::lacks_for`), so it rebuilds each volume, because only a read of the volume brings the dates; turning it off drops them in place. While it is off, gozlerd refuses a query with `dc:` as invalid input, with a message that names the setting (`IndexSettings::allows`), because an empty answer would read as "no file was created then". A `-dc` column or a sort by date created is not refused: its dates are unknown, as a file's date is when the size and date pass could not read it.
- **`CountIncluded` counts without changing anything:** for each indexed volume, the entries that would stay under the edited settings (`VolumeIndex::count_kept`). The index does not hold what the applied settings leave out, so what edited settings add back is counted only once it is indexed. gozlerd answers only a user who sees every file (see "Visibility").

## Writes

gozlerd counts, for each volume, how often each file name and each folder was written in the last hour, its **Writes**, and how many bytes those writes put on the disk, its **Written**. `gozler_core::index::writes::Writes` owns the table.

- **Only a closed write counts.** A journal record counts only with `CLOSE`, so one open counts once. A file's write of data counts for its name and its folder. A create counts for its folder only, because a build makes thousands of new names an hour. A rename counts for its new name only when the same batch deletes another file under that name, in either order, as a save through a temporary file does; any other rename or move counts nothing. A change of dates or attributes, a folder's own record and a record that the Include rules drop count nothing.
- **A count belongs to a name in a folder,** not to a file ID: a row's key is the hash of the folder's file ID and the name as the index folds it, or of a folder's own file ID. So a program that saves `x` through `x.tmp` and gives it a new file ID each time shows one name with all its writes.
- **Written counts only the bytes gozler knows** (**Owner ruling**), from the sizes that the settle reads after the batch: the growth of a file, exact; a file that the batch created, its size, exact, because all of it was written then; and a file that the same batch created and renamed over a name, as a save through a temporary file, its size, to the name, exact. Any other rename over a name, such as `move /y`, moves no data: it adds no bytes and marks the name "at least", because a temporary file written in an earlier batch is not told apart from a move. A cut (`USN_REASON_DATA_TRUNCATION`) is no proof of a whole-file save: a program may cut only a file's last bytes and append, as one that ends a JSON array does, and another open may cut or write the file again before the size is read. So a batch with a cut, or with a write inside the file (`USN_REASON_DATA_OVERWRITE`), whose bytes the journal does not give, adds only the growth from the size before, and marks the row "at least"; with no growth, no byte is known. Bytes are also unknown for a file whose size before the batch is unknown and that the batch did not create; a file gone before its size was read; and the name's share of the growth of a file created and then written again in one batch, which its folder holds exactly. A write never adds the file's size as an upper bound, because two writes inside a 1.36 GB database then read as 2.7 GB written, and a cut of a 500 MB file's last bytes as 500 MB. A row with unknown bytes is marked "at least" (`Marks::AT_LEAST`), so a value is in one of three states (`Written`): every byte known; some known, so the value is the least the writes put on the disk, as a folder of 5 GB of saves and one database written in place; or none known.
- **A file that a program holds open is read again every 3 seconds.** NTFS writes a record when an open adds a reason bit and when the last handle closes, so a program that keeps a file open and writes it on writes no record, and its Size, Date modified and Written would stop where the last record left them. The tail keeps the files whose latest record has a data bit and no `CLOSE`, up to 256 a volume; a full list takes no new file, because the files held open longest are the ones it is for (`index::settle::OpenFiles`). Every 3 seconds, while journal reads succeed, it reads their size and date on the tail's thread, with the index unlocked, as the size step does (`stat_file` opens by file ID for attributes only, which no program's sharing mode refuses, and the handle's information holds the file's current end), asking the stop flag and beating the pulse before each file, stores those that changed in one short write, and adds the growth by the rules above, rule 1 included: a file the open created adds to its folder's row only, so a temporary file's name gets no row. Writes stay as the journal counts them. A record with `CLOSE`, a delete or a rename takes the file off the list, and so does a read that finds it gone, no longer in the index, or named in a folder the Include rules leave out; the `CLOSE` then adds no growth, because the index holds the size already. Right after a rebuild, before any batch, the tail reads the files again, stores their sizes and marks each that changed "at least" (`OpenSizes::store`), because the build reads sizes from the MFT, which can be older or newer than the last read.
- **The hour is 12 steps of 5 minutes,** moved forward by each record's time stamp and, while the journal is quiet, by the tail's clock. A record or a clock more than an hour behind the table's step means that the clock was set back, and the table empties.
- **The table has a fixed size:** one row for each 16 entries of the volume, 4,096 to 65,536 rows of 128 bytes, allocated when a build ends, outside the write lock, so no batch grows it. A full table drops the eighth of its rows with the least Written and adds what it drops to "may be low by". A rebuild keeps the rows and counts from the time it took its journal cursor, "counted since". Nothing is saved, and a volume without a journal has no table.
- **The results show them.** `writes:` and `written:` test them, `-sort writes` and `-sort written` sort by them, most first, and `--writes` adds the Writes and Written columns and, with `--json`, the item fields `writes`, `written` and `written_at_least` (`Want::Writes`, behind item flag bit 7). The page sends the known bytes and the marks byte, whose "at least" bit (16) an older client also reads as "at least"; bit 8, which an older service set for an upper bound, is no longer sent. A Written with every byte known prints its bytes; one with some known prints them after `>=` in plain text, as its digits with `1` in a `Written At Least` column after Written in CSV and TSV, so a spreadsheet still sums the column, and with `"written_at_least": true` in JSON; one with none known prints a blank cell in plain text, an empty field in CSV and TSV, and `"written": null` in JSON. The window has the two columns and an inspector line such as "412, 1.9 GB in the last hour", and it asks for the values only while a Writes or Written column or the inspector shows them; showing one searches again. A sort by Written orders by the known bytes and puts a value with none known last in either direction. A value is known to lie between what was counted and that plus "may be low by", or to have no upper end when the table counted only part of the hour, some of its bytes are unknown or a step's bytes hit their cap; a test matches only when it holds over that whole span, as `size:` does for a folder whose size is a lower bound. So `written:>1gb` matches a value whose known bytes pass 1 GB, and `written:<1mb` never matches one with unknown bytes. The client is not warned when a test leaves out such a value (see "Exit codes"). A folder the caller may not list has no value, because its writes would tell what happens inside it.
- **`--status`** shows in each volume's row since when its writes are counted, and the note `Writes        values may be up to 3 writes and 40.0 MB low` while that is not 0. `--json` also holds how full the table is.
- **What counting costs.** It runs for every journal record on every PC, under the volume's write lock, so it is measured. The bench `journal_batch_2.1M` applies 5,000 records (a create, a write, a rename and a delete of each of 1,250 files, each with `CLOSE`) to an index of 2.1 million entries, first with no table and then with the table a build installs, in one run. Each rename replaces the file that held its name, as a save through a temporary file does, so the rename and the delete pair. So that the hold stays short, `Batch::of` folds and hashes each name before the write lock, `count` only pairs and lists the writes, one pass at the end of the batch adds them to the rows, so the reads of the rows' memory overlap, and a row's counts share one cache line. One run before that change gave medians of 5.82 million CPU cycles without the table and 7.78 million with it (1.34 times), and one after gave 6.03 and 6.48 million (1.075 times): counting adds about 90 cycles to each record, beside about 1,200 cycles that applying a record costs without it. The batch names the same 1,250 files in every iteration, so these numbers are for rows that exist already; making a row and the drop pass are not measured, and neither is the size step. No volume with a journal runs without a table.

## Disk health

gozlerd reports how worn each physical disk is and how many bytes were written to it over its life, as the disk itself counts them. Only the service reads it: it opens the disk for reading to ask for the health log, and that needs an administrator. The window runs without one; there, Windows also refuses `Get-StorageReliabilityCounter`.

- **The request.** `Request::DiskHealth` has no fields, and the reply `Response::DiskHealth { disks }` holds one `Disk` for each physical disk that holds a fixed volume, in the order of the disk numbers. The service finds the disks from each fixed volume's disk extents (`volume_storage`), so a disk with no volume is not listed and a volume that spans disks names each of them. The request names no file, so it answers every client, as `Status` does, also one whose user gozlerd cannot tell. It runs on the blocking pool with every other request, because each query waits on its disk. A request that comes while the disks are being read, for another request or for the wear alarm, waits for that read and takes its answer (`disks::read_shared`), so a disk that does not answer holds one thread; each waiting request still holds its connection. A unit request inside the tagged `Request` ignores a field it does not know, as `SettingsSaved` does, so a field that would change the answer goes into a new request kind instead.
- **A `Disk`** holds the disk number, the model (the descriptor's product id, such as `KXG50ZNV512G NVMe TOSHIBA 512GB`), the mount points of its fixed volumes, the bus (`STORAGE_BUS_TYPE`), `used` and `written`, `usual`, and `unread`. Each value the disk does not report is `None` on its own, so a disk that reports one value still shows it; `unread` says why a value is missing.
- **`used`** is the NVMe health log's Percentage Used: the disk's own estimate of how much of its rated life it has used. It passes 100 on a disk used past its rating, and 255 means 255 or more. **`written`** is the log's Data Units Written times 512,000 bytes, the unit of the NVMe specification. A count that does not fit in 64 bits is `None`. **`usual`** is not the disk's own figure: it is the usual day that the wear alarm knows from the disk's saved totals (see "Wear alarm"), and `None` until it is known or from an older service.
- **Only NVMe disks are read.** The service reads the bus from the device descriptor (`StorageDeviceProperty`), a query that does not read the media. An NVMe disk is then asked for its SMART / Health Information log (`IOCTL_STORAGE_QUERY_PROPERTY` with `StorageDeviceProtocolSpecificProperty`, `ProtocolTypeNvme`, `NVMeDataTypeLogPage` and log page 2), as Microsoft's "Working with NVMe drives" shows. A disk on any other bus is `UnsupportedBus`: a SATA disk's SMART attributes differ by vendor, and Microsoft documents no meaning of the request values for an ATA log page through the same query, so the service does not guess them. USB, RAID, Storage Spaces and virtual disks are on other buses too.
- **The reasons** (`Unread`): `NoRights`, when the disk cannot be opened for reading, as in a console run without administrator rights; `NotReported`, when the driver answers `ERROR_INVALID_FUNCTION` or `ERROR_NOT_SUPPORTED` or a buffer's lengths and offsets do not fit together; `UnsupportedBus`; and `Failed { code }` with any other Win32 error. Each disk is read on its own, so one that fails never hides the others; a query that does not return holds the whole reply, and the client gives up after 30 seconds of silence. The service logs each failure at the debug level. Only a failed list of the volumes fails the whole request.
- **The bytes are read in `gozler_core::disk`,** from the raw buffers that `gozler-winfs` returns, with every length and offset checked: the protocol data starts `ProtocolDataOffset` bytes after the start of `ProtocolSpecificData`, 8 bytes into the reply, not after the start of the buffer.
- **An addition to the protocol** (rule 5 of "Additions and breaks"): a service of an earlier build refuses the request with `ProtoError::UnknownRequest` and the message `DiskHealth`, through the same second step of `decode_request` as every unknown request kind, so a client can say that the disk health needs a newer service. `Unread` is a reply enum, so a new reason is a break (rule 7).

## Wear alarm

The window can ask gozlerd to warn when something writes much more than normal work does. It sets six limits, and each can be off, and it can ask for a seventh warning, about the memory of `ntfs.sys`. gozlerd checks a limit only while a window asks for it, except the driver's memory (see below), and the warning reaches the window through the same held `Request::Wear` as a folder copied into itself.

Warnings start on for 3,600 writes to one file per hour, disk writes at twice the disk's usual day and at ten times a typical user's week, runaway folder copies and the memory held by `ntfs.sys`. The hourly data limits for one file, one folder and one program start off, with 2 GB, 10 GB and 8 GB in their number boxes. The program limit starts off because its counter counts writes to every drive, network drives and pipes included, so it warns about writes that do not wear an SSD. Standard and the SSD wear page's Reset apply this preset. An upgrade that leaves the Advanced choices untouched keeps the saved limits and warning states.

| Limit (`WearLimits`) | What it reads | Checked |
| --- | --- | --- |
| `file_writes` | the Writes of one file name in the last hour | when a journal batch adds its writes |
| `file_written` | the known bytes (`Values::written`) of one file name in the last hour | when the size step adds the batch's bytes |
| `folder_written` | the known bytes of the files directly in one folder in the last hour | when the size step adds the batch's bytes |
| `program_written` | the bytes one program asked to write in the last hour, by its processes' write counters | every 5 minutes |
| `disk_day` | the bytes a disk wrote in the last 24 hours, against the factor times that disk's usual day | every 5 minutes |
| `disk_week` | the bytes a disk wrote in the last week, against the factor times a typical user's week | every 5 minutes |
| `ntfs_memory` (a bool; the service owns the levels) | the bytes of nonpaged pool that `ntfs.sys` holds under the pool tag `NtFC`, against `alarm::NTFS_MEMORY_LEVELS` | every 5 minutes, always |

- **Files and folders are watched only on an SSD.** When a volume's tail starts, it asks once whether the volume's storage reports no seek penalty (`tail::is_on_ssd`). Storage that does not answer counts as an SSD only when it is an NVMe disk; any other, such as a disk behind some USB adapters, cannot be told from a hard disk. On a volume that is not on an SSD, the tail checks no file or folder limit. A folder copied into itself is watched on every volume, because it fills a hard disk too.
- **"The last hour" is the table of writes' 12 steps** (see "Writes"). A file or a folder is checked at the write that adds to its row, so it crosses its limit at the write that takes its rolling hour over it. Only known bytes count: a write whose bytes are unknown adds nothing, so an unknown part never makes a warning. A new file has no row of its own, so only its folder's limit sees a download or an unpacked archive. Folders have no limit on writes, because unpacking an archive makes thousands of them.
- **A subject warns once for each limit** (`alarm::Warnings`): when it crosses a limit, it takes the next number of the service's counter. It warns again when it reaches a higher limit that a window watches, and otherwise only after its value is under the limit it crossed. A subject that falls under the highest limit it crossed but stays at a lower watched one stays over that lower one, so it warns again at the higher limit and not at the lower one. A reply gives each crossing the request's own limit, not the watched limit it was read against. The tail rechecks the files and folders that warned when it moves the hour (`VolumeIndex::move_hour`) and once in each batch, and the sampler rechecks programs and disks at each sample; a disk that a sample could not read keeps its warning. A file's crossing belongs to its name's row, so a program that saves a file by replacing it warns once, not at each save. Each list holds 64 crossings. A full list makes room by dropping its weakest crossing: one under its limit first, then the one with the lowest limit, then the one numbered lowest. It drops that one only when it is under its limit or its limit is lower than the new crossing's, and otherwise drops the new crossing. So many subjects over a low limit, such as one write an hour, cannot keep a higher limit from warning, and a subject dropped while over its limit does not warn again at that limit while the list is full. `WearReply::dropped` counts each crossing dropped or refused, so a subject that is refused at each check counts at each check.
- **The program counter** is each process's `WriteTransferCount` (`gozler_winfs::process_writes`): the bytes it asked to write since it started, to files on any drive, to pipes and to devices, before the cache. It cannot tell a disk from a pipe; one program on the owner's PC wrote 36 % more by its counter than the whole disk wrote in the same 20 minutes. The first sample of a process is only the base for the next one, because the counter holds the process's whole life; a process that started after the last sample counts from 0, and one that ran only between two samples is missed. A row (`alarm::Programs`) holds the program's hour in 12 steps and its day in 24, and stays under the program's full path until its day is empty. In a full table of 4,096 rows a new program takes the row of the one that wrote least in the day, and gets none when it wrote less than that one, so many small programs cannot hide a large writer. The table runs while a window watches the program limit, or the disks' day on a PC with a disk that reports its total, whose warning names the programs. It starts again when neither holds.
- **The disk's week** comes from the disk's own lifetime total (see "Disk health"). Once a day gozlerd keeps the total as a sample, 8 samples for each disk, in the value `DiskWrites` of `HKLM\SOFTWARE\Gozler` (`alarm::DiskWrites`), under a hash of the disk's serial number, so a disk put in another's place starts its own history. The week is the newest total minus the oldest sample at most 7 days old, and it is compared with the full allowance: factor × 7 × 20 GB (`alarm::TYPICAL_DAY`, Intel's written assumption for a client SSD, 2008). A GB there is 2^30 bytes, as the window shows sizes; the assumption is far coarser than the 7 % difference from 10^9 bytes. So the week counts at most 7 days, and a short history counts fewer; neither can warn early. A total below a sample, or a sample after the current time, drops that disk's samples, and a saved sample before 1601 is dropped when the value is read. A disk with no serial number or no lifetime total has no week. A value that cannot be read or parsed is an empty history, so it only counts low. The week is a state, as the driver's memory below is: a first request (run 0) also gets a disk that is still over its limit, so a window that starts, or that turns the limit on, after the crossing still hears of it. Once no window watches the limit, no sample follows the week, so the sampler forgets that the disk was over, and the next window's first sample warns again.
- **The disk's day** is the last 24 hours, not a calendar day, so a job that runs over midnight stays in one day. It is the newest total minus the oldest one at most 24 hours old. Beside the daily samples, `alarm::DiskWrites` keeps one an hour in memory for this and does not save them, so the registry is not written every hour; after a restart of the service the day starts at a daily sample and can only count low. A wrong hourly sample, such as one from a clock that ran ahead after a start, drops only the hourly ones. The day is compared with the disk's own **usual day**, the middle one of the up to 7 days between its saved samples. An average would rise with one bad day and hide the next. A disk that writes much on most days makes that its usual day, and the week limit then watches it. Fewer than 3 whole days (`alarm::LEAST_DAYS`) give no usual day and no warning, because the first days of a new disk are installs and restored files. A saved day is never shorter than 24 hours and is longer when nothing read the disk for a while, so the usual day can only be too high. A day under 100 GB (`alarm::DAY_FLOOR`) never warns, because a disk that writes 3 GB a day would otherwise warn at each large download. The check reads how many times its usual day the disk wrote (`alarm::times_usual`) and not its bytes, because the usual day moves: a limit in bytes would rise with it and warn again of the same day. The alarm carries the day's bytes and the limit in bytes (`alarm::day_allowance`). **A crossing stands for 24 hours** (`Warnings::expire`): until then the disk does not warn again unless it reaches a higher limit that a window watches, also when it falls under the limit and crosses it again, and a window that starts meanwhile hears of it, as of the week. After it, a disk still over its limit crosses again, because the last 24 hours then start after the crossing. The service alone decides this, because only it keeps the crossing across a restart; the window shows each crossing it gets once. The time and the limit of the crossing are saved with the disk's samples, so a restart of the service or of the PC does not repeat the warning. The bytes and the programs are not saved, because every user can read that registry value and a program's path can name another user's folder; so a window that starts after such a restart does not hear of that crossing.
- **The day's warning names the 5 programs that wrote the most in it** (`Alarmed::DiskDay`, `proto::Writers`), as they were when the disk crossed its limit: the sampler lists the programs once more after it read the disk and before it keeps the crossing (`State::needs_programs`), because the last minutes often hold the bytes that crossed it. They explain the disk's bytes and do not add up to them, because their counters also hold writes to other drives and to pipes, and miss a program that ran only between two samples and writes through a mapped file. `Writers::since` says when the counting began, so a window can tell a part of the day from a whole one. One program has no limit for a day, because a day of its counter says little about an SSD.
- **Which limits are watched** (`wear::watched`, `alarm::Watched`): each held request names the limits that are on, and the service checks every value of each limit over the held requests, against the highest value that a subject reaches (`alarm::Levels`). A request's limits stay watched for a minute after it is answered, because the window asks again at once on a new connection. At most 64 answered requests, as many as there are connections, are kept so, and the one answered first makes room, so a program that asks without end cannot make the checks of each batch longer. The service reads a limit below 1 as 1 and one above the window's most as that most (`WearLimits::bounded`): 1,000,000 writes, 100,000 GB, and 1,000 times a usual day or a typical user. Each reply holds only the crossings that reach the request's own limits; a window with a low limit gets a subject's crossing at each higher limit too, which updates its row.
- **The reply.** `WearReply::alarms` holds the crossings the client has not seen, each an `Alarm` with its number, what crossed (`Alarmed`), the value, whether it is a lower bound, the limit and the time. A file's path is the file its row counted last while the row holds the hour, and then the file the row held when it crossed; a folder's is the folder's, and a volume's root folder is named by its mount point. A path is `None` when the file or folder is gone, which only a user who sees every file is told; another user gets only the crossings in folders they may list (see SECURITY.md). A program is named by its full path. A user who does not see every file gets the file name and an optional `subject` that identifies that program across crossings within the service run. A disk is named by its model and mount points, with the start of its week. The alarms and the copies into themselves share one byte budget, in the order of their numbers, so `highest` never passes one the reply left out.
- **An addition to the protocol.** `WearRequest::limits` is sent only when a limit is on, so a request with all limits off still reaches an older service; with a limit on, an older service refuses the request as `UnknownRequest` (rule 5). `WearReply::alarms` defaults to empty, which is what an older service means, because it answers only requests without limits. `Alarmed` is a reply enum, so a new kind is a break (rule 7) unless only a request that asks for it can cause it (rule 6): `Alarmed::NtfsMemory` is sent only to a request with `ntfs_memory` and `Alarmed::DiskDay` only to one with `disk_day`, so a window that never asks never gets a variant it cannot read.
- **The memory of `ntfs.sys`.** A bug in Microsoft's `ntfs.sys` and `bindflt.sys` (both updated on 2026-10-14) can make the driver keep nonpaged pool memory under the tag `NtFC` and never free it, so the PC slows down for a reason the person cannot see; only restarting Windows frees it. On the owner's PC it reached 7,950 MB in 98.8 hours, 23.7 million allocations, against about 100 allocations after a boot; after the restart of 2026-11-11 it was 8 MB, and it grew to 134 MB by 2026-12-02. One sampler (`alarms::sample_ntfs`) reads the table of pool tags (`gozler_winfs::pool_tags`, `SystemPoolTagInformation`; `gozler_core::pool::nonpaged_bytes` reads the bytes, the 64-bit layout) every 5 minutes on the blocking pool, always, not only while a window watches: one call with a buffer of a few hundred kilobytes, freed at once, and one scan, and the status reply shows the figure to a window that never asked for the warning. It keeps the latest bytes in one place that `build_status` reads (`DaemonStatus::ntfs_memory`, `None` before the first sample and after a failed read, which leaves a standing warning as it was); it reads bytes and not allocations minus frees, because those counters are 32-bit and wrap. A request with `ntfs_memory` warns at 256 MiB and again at each doubling up to 64 GiB (`alarm::NTFS_MEMORY_LEVELS`, through the same `Levels` and `Warnings` re-crossing as the other limits), so a growing leak updates its row. The memory is a state, not an event: a first request (run 0) also gets a crossing that is still over and numbered at or below `highest`, so a window that starts after the crossing still hears it (`alarms::reported`'s `current`). The service cannot know that the memory is a leak; the window words the warning as the memory that the driver holds.
- **What it costs.** With every limit off, a batch runs no check. With the three file and folder limits on, each pending write of a batch looks up to three rows up in the table again: its name's row for the writes, its name's row for the bytes, and its folder's row, which a file the batch created also reaches. By default, only the file's write count is checked in each batch. Each read sums the row's 12 steps several times (`Values`). While a file or folder is over its limit, each batch also looks up each of the at most 64 rows that warned. This cost is not measured. One sampler lists the processes, another the disks and a third reads the driver's memory, each once every 5 minutes on the blocking pool; the first two only while a limit that reads them is watched, as both are by default on a PC with an NVMe disk, the third always; each sample waits for that sampler's last. So a disk that does not answer stops only the disks' samples, and a `DiskHealth` request that comes while the disks are read waits for that read instead of starting another (`disks::read_shared`).

## Command line

gozler keeps goz v0.2.0's option names and accepts the supported options and
search syntax of Everything's `es.exe`. It is not a replacement for every ES
script: unsupported options, syntax and the differences that `gozler --diff`
lists need checking.

- **Names never change.** Every option, alias, search function and syntax that goz v0.2.0 accepts keeps its name and purpose. An es name keeps es's aliases and single-dash form, so a script written for es finds it; that is why `-whole-words`, `-filename-column`, `datemodified:`, `date-modified:`, `attributes:` and `attr:` exist beside the shorter names. A gozler-only option starts with `--`, as `--json` does, so it can never collide with an es option. `-v`, beside `-version` and `--version`, is the one exception, because most command-line programs answer `-v` with their version and es has no `-v`. Messages read `gozler: <error>` and `gozler: warning: <text>`.
- **Owner decision: neither v0.2.0 nor es decides behavior.** They supply the names and the inspiration. gozler's behavior is what we judge best for the user, and an es habit stays only where it is that.
- **Help and version answer only a command line that parses.** gozler reads every argument first, and an unknown option or a bad value anywhere fails as it would without them; then the first help or version option answers. es stops at them, so an option after them is never checked. A script that probes for an option, such as `gozler --files --version`, would then see an older gozler pass in one order and fail in the other.
- **Owner decision: the help describes only what gozler does.** It does not compare gozler with es or say why gozler's behavior is better, because a user needs to know how to run gozler, and a claim about another program stays true only while someone checks it against that program's documentation. This document records the reasons for gozler's behavior.
- **Owner decision: `--diff` lists where gozler breaks compatibility on purpose.** A person who comes from es or Everything 1.5 needs one place that says where gozler answers differently, and why. `--diff` prints `help::DEPARTURES`: each row is a command line, what gozler does, what es or Everything does and how to get that from gozler, and the reason. It is the one place where the help compares gozler with another program; an option or search function whose row would need a comparison ends with "see `gozler --diff`", as `folder:` and `dm:` do. A row names a deliberate break only, never a missing feature.
- **Owner decision: 20 results by default.** A query that forgets `-n` on a volume of a million files would flood an agent's context or a person's console. 20 rows, the command, the warning and the next prompt fit one 25-line console. Without `-n`, gozler prints at most `DEFAULT_LIMIT` rows. When the limit leaves matches out, stderr gives the shown and total counts and gozler exits 10; `-n 0` also exits 10 when anything matches. `-n all` prints every match. `-export-*` writes a file, which floods nothing, so it exports every match unless `-n` is given. `-get-result-count` and the size totals cover every match whatever `-n` says, because a count that stops at the limit tells nothing.
- **es's behavior comes from its documentation and its source.** `es.exe` is never run (owner ruling). gozler copies es where es is right, and each test pins the behavior gozler chose.
- **The tables generate the help.** The options and sort keys (`SWITCHES` and `SORT_KEYS` in `escompat::argv`), the search functions (`SEARCH_FUNCTIONS` in `query::parse`), the attribute letters (`attributes::LETTERS`) and the exit codes (`ExitCode`) each live in one table that the parser and the help both read. A new option, function or sort key is one row, and the help lists it. A test parses every option, function, term and example the help lists, so the help cannot offer something gozler refuses.
- **The help has three screens.** `-h`, `-?`, `/?` and `--h` print the quick help: the examples, each a command with what it finds, then exit codes 0, 2 and 10 in short and the command for the full reference. It fits an 80 by 25 console with the command and the next prompt, so it never scrolls. `--diff` prints the deliberate breaks with es and Everything, described above. `--help` and `-help` print the full reference: every name of every option, grouped by task, with the search functions, attribute letters, notes and every exit code. The full reference and `--diff` wrap to the visible console width, leaving one column free to avoid auto-wrap; redirected output uses 79 characters. An option or search function lists its first name as its usage and its other names below its description. Long commands wrap by the same rule as their descriptions. The full reference opens with the quick help's examples and adds none, because each option and search function has its own row, and its notes are grouped by topic, with results and exit codes last, beside the exit codes. The split exists because a new user, or an agent, needs the common tasks first, and the full reference fills several console screens. Each line of help text is one short sentence-case phrase; detail that does not fit one line is a note in the full reference. Every example is a command that works as typed in both cmd and PowerShell.
- **Bare `gozler` prints the overview**, not a search for every file: the version, what gozler does, the state of the service with the commands that start it, and the commands to search and to read the help, in fewer than 25 lines. A first-time user learns there what gozler is and whether it can answer, and a list of 20 random files tells nothing. A command line of options alone, such as `gozler -n all`, still searches. While a volume that is not ready is being indexed, the overview reads Indexing; when none is, because each such volume is offline or failed, it reads Incomplete and names `gozler --status`, since waiting does not end that. The overview exits 0 when gozlerd answers, and otherwise with the failure's code: 7 when the service is not ready, 8 when it is not running. The overview and the help screens are in color only when stdout is a console that draws ANSI colors and `NO_COLOR` is not set, so a file or a pipe receives plain text. It uses the 16 standard console colors, so it follows the terminal's scheme, and words carry every state, so plain text loses nothing.
- **`/a` and `/o` are prefix families** with their own small parsers, because es's dash-optional name matching would make `/ad` and `/a-d`, or `/on` and `/o-n`, collide as plain rows. They own every token that starts with `/a` or `/o`, and refuse a letter they do not know, or an attribute letter given twice, with exit 4. `-ad` is the same as `/ad`, but a `-a…` or `-o…` token that they refuse, such as `-all`, is an unknown option and exits 6, so a mistyped option does not become an attribute test. Another unknown `/` token is search text, as in es, but as text an `/a` or `/o` token would match nothing. What an `/a` token adds, such as `folder:` for `/ad`, goes before the search text, because after it a trailing `|` or an open quote in the text would take it in: `foo| /ad` would find foo or any folder.
- **gozler takes its arguments as Windows splits them,** because PowerShell, Git Bash and every program that starts gozler write the command line by those rules, and only they can carry a quote inside an argument. One argument with spaces is search text like any other, so a query passed as one argument splits into terms. A phrase needs quotes that reach gozler, as the help's quoting examples show. In cmd, a quoted path that ends in a backslash, such as `-path "C:\my dir\"`, reaches gozler as the folder, a quote and the rest of the line, because those rules read `\"` as a quote. A path never holds a quote, so a path option whose value holds one exits 4 and names the folder to type: `-path "C:\my dir"` (`EsFatal::quote_in_path`). A value that starts with a quote was quoted twice, and the message says that instead.
- **Attribute exclusions apply to one letter.** `/a-h-s` excludes hidden and
  system entries; `/a-hs` excludes hidden and requires system. `-full-path`
  requests the existing full-path column, `-w` requests whole-word matching,
  and `-s` requests ascending Path order, using the existing parent-path and
  name comparator.
- **`--server-version` identifies the connected service**, using the server
  string received during Hello. Text output is that string and a newline;
  `--json` writes it as a JSON string. It does not request status or search.
  `--version` stays the client version and works without the service.
- **`--status` is laid out to be scanned** (`output::status`): how many
  volumes are ready, then one row for each volume, then the service's memory
  with its parts. Figures above each other are right-aligned, so a person
  compares them by their length. A volume in its first build (phase
  `bootstrapping`) reads `indexing 54%` with the entries found so far, then
  `preparing`, because the index it answers from is still empty. What a row
  cannot show, such as why a volume failed or that some sizes are unknown, is
  a note under the rows, and only a volume that has one gets any. A note wraps
  at 79 characters under its own text, not under its label, in the console and
  in the window's Report. The text is
  for people and may change; a script reads `--json`, which also holds what
  the text leaves out, such as the service's working set and the parts of
  each index's memory.
- **`--file-id` names each result's file** in `--json` output: `volume`, the
  GUID path that `--status` reports as the volume's `guid`, and `file_id`,
  the file ID as 32 hex digits, also for a 64-bit NTFS ID, so equal IDs are
  equal text and no JSON parser rounds a 128-bit ReFS ID. A file keeps both
  when it is renamed or moved on its volume, so a script knows it again;
  every hard link of a file has the same ID. The other formats print
  neither, because es names no such column, and an identity is two values
  where a column holds one.
- **Plain text lines up its columns.** A name, folder, path or extension with
  another column after it is padded to the widest one printed so far. Rows are
  written as they arrive, in pages of 4,096 (`PAGE_ROWS`), so a longer text on
  a later page moves the columns right from that page on. On a console the
  padding stops where it would make every row wrap, so one long folder moves
  only its own row; a file or a pipe has no such limit.
- **`--files` and `--folders` add a folder's counts** as the Files and
  Folders columns, from the counts the index keeps (see "Sizes and dates"),
  so a listing of folders gives each folder's size and counts in one search
  with no walk: `gozler -path C:\Users /ad -size --files --folders -tsv`.
  They are column options, so they take their place among the other column
  options, the last occurrence deciding, and Filename stays last. They print
  as Size does: grouped and right-aligned in plain text, digits in CSV and
  TSV, and an empty cell for a file and for unknown counts. `--json` adds
  `files` and `folders` to a folder's item when either option is given. They
  are `Want::Counts`, behind item flag bit 6 (see "Additions and breaks").

## Exit codes

Each outcome that a caller handles differently has its own code. `ExitCode` in `gozler-core` holds every code with its meaning, and the help prints that list. Codes 4 to 8 keep their goz v0.2.0 meanings, so scripts written for it still read them. `Failure::exit_code` in `gozler-cli` is the one place that maps a failure to its code. Each failure writes a `gozler: ` line to stderr that says what failed and, where it helps, what to do next. An unknown option adds `gozler: run gozler --help for every option`, and an unknown function adds `gozler: run gozler --help for every search function`.

When the pipe does not exist, gozler asks Windows for the state of the service and prints the commands that fix that state, each alone on its line so that it can be copied into cmd, Windows PowerShell or PowerShell 7: `net start gozler` for a stopped service, `sc.exe config gozler start= auto` and then `net start gozler` for a disabled one, `pushd` to the folder of the running `gozler.exe` and then `.\gozlerd.exe install` when no service is installed, and the releases page when `gozlerd.exe` is not in that folder. These exit 8. A service that is running, starting, stopping or paused without its pipe exits 7 with `try again shortly`, because the pipe may open soon: a script retries on 7 and repairs on 8.

When several codes apply, the more serious wins: a failure (1, and 3 to 8) before an incomplete answer (2), that before no matches (9) or a cut list (10), and those before a complete answer (0). A failure ends the run before it has an answer; `Answer::exit_code` orders the rest. So an empty answer while a volume in scope is indexing, or from a gozlerd that skipped part of the query (see "Additions and breaks"), exits 2, not 9, because the matches may exist, and a cut list from such a volume exits 2, not 10, because 10 promises that the rows shown are correct. `-no-result-error` exits 9 only when nothing matched, not when `-n 0` hid the matches. A count covers every match, so it never exits 10. Two or more plain words that match nothing together, such as `src rs`, add the hint `gozler: warning: no match for all words together; use | to match any of them`, because a space means AND; it never changes the exit code (`ParsedQuery::plain_words` counts the words, and a word with `|`, `!` or a function, such as `ext:`, is not one).

A closed output reader stops the run successfully and silently. Output errors
propagate through the page callback so the client stops receiving rows and closes
the connection; `main` handles `BrokenPipe` once, rather than swallowing it and
continuing to fetch and format rows no reader can use.

An answer is incomplete (exit 2) for five causes: one of several `-path` folders was left out (see "Search"), a volume in scope is not ready (indexing, rescanning, offline or failed), the search tested a volume past its time limit (see "Answering under load"), the last build could not read all of a volume in scope, so some names, sizes and dates are missing (`metadata_pending`; see "Sizes and dates"), or the query tests `writes:` or `written:` on a volume whose writes cover only part of the last hour, as in the hour after its index was built (`writes_partial`; see "Writes"). A `written:` test that leaves out a value with unknown bytes does not make the answer incomplete: every volume holds such values, because Windows writes its databases in place all the time, so a warning would come with every `written:` search and exit 2 would no longer tell a script anything. Those rows show their state when they are listed, and the help of `written:` says what it leaves out. `--status` exits 2 when any volume is not complete or could not be read completely. `-timeout MS` polls the daemon's status until the volumes in scope are complete or MS runs out, then searches anyway; a volume still incomplete then makes the answer exit 2. The client finds the volumes in scope with `Scope::of`, the rule the daemon routes by, so the two cannot disagree.

## Search

### The client parses, the daemon evaluates

The client parses the query with the `gozler-core` parser and sends the parsed query, its scope and what it wants back (`SearchRequest`). The client resolves everything that depends on where and when it runs: the working directory, the time zone and the query start. The daemon only evaluates.

The arguments are joined with spaces and split into terms again, as goz v0.2.0 does, because scripts build a query in one string: `gozler "ext:cs size:>1mb"` is two terms. Quotes make spaces and operators plain text, also in a function's value: `path:"C:\Program Files"`.

A query is AND-ed clauses, each an OR of terms that may be negated. `|` binds tighter than the space, as in es. `< >` groups expressions: `<a b>|<c d>` matches both a and b, or both c and d; `!` before a group negates it. The parser distributes groups into the same flat clauses the engine already evaluates. It refuses nesting beyond 32 levels and expansion past the existing 256-term budget before allocating the expanded clauses. Empty or unbalanced groups are invalid input (exit 4) whose message names the column of the `<` or `>` at fault, as is an unknown function: treating one as text would give an empty answer that looks valid. Comparisons such as `size:>1mb` keep their meaning. In an unquoted `regex:` value, angles belong to the pattern; put a space before a group's closing `>`, or quote the pattern.

**Case and accents.** A search ignores case and accents, as Everything does with Match Diacritics off: `cafe` finds `Café`, `strasse` finds `Straße`, `kirmizi` finds `kırmızı`, and `file` finds `ﬁle` (`gozler_core::fold::fold_accents`). The index keeps each name in that form only, once, because a second folded copy of every name would cost memory on every volume; ASCII names fold byte by byte. A regular expression follows the same rule: its non-ASCII letters are folded as names are, so `regex:café` finds `Cafe` too. `case:` compares the names as stored, so it tells accents apart too. Before one term, `case:Foo` matches case and `nocase:Foo` ignores it, whatever the query's `case:` says (`Test::Cased`, an addition within protocol 22). A query with a term's own `case:` on a name or path test reads names as stored, as a `case:` query does, and a term with its own `nocase:` there, or one that names a folder, reads the index's folded name and folds the full path itself (`Check::Folded`), so a query without either runs no new code for each entry. A folder that `-path`, `-parent`, `parent:` or `ancestor:` names is found whatever its case, also with Match case (`Test::cased`). A `-path` folder is found ignoring accents as well, and of folders that only case or accents tell apart, such as `Docs` and `docs`, or `Café` and `Cafe`, the one spelled as typed wins (`VolumeIndex::child_dir`). Telling names apart for file operations keeps the accents, as Windows does (`fold::fold`).

`name:` is `nopath:`, and `full-path:` is `path:`; they reuse the same matching and path normalization. `ext:*.rs` normalizes to `ext:rs`, including each member of a semicolon list. This accepts the familiar filename-style prefix without adding general extension wildcard matching.

`name-length:` (`namelen:`) and `full-path-length:` (`fullpathlen:`) compare UTF-16 code-unit counts with a number, comparison or inclusive range, such as `>100` or `10..100`. The full path includes its mount prefix and uses the spelling printed in results, even in a case-insensitive query. The existing folder-path cache carries the raw length alongside its ancestry, so folding cannot change the count and no second path cache is needed.

`child:text` finds folders with an immediate visible child whose name contains text, or whose whole name matches a `*`/`?` pattern. It follows the index's direct-child chains, not the filesystem or descendants: across candidate folders each child is inspected at most once per predicate. It checks the child's visibility as well as the result folder's. An empty value means any visible child; `!child:text` is the complement, so add `folder:` when only folders are wanted.

`child-count:`, `child-file-count:` and `child-folder-count:` find folders by how many entries are directly in them, and `empty:` is `child-count:0`; each takes a number, a comparison or a range, as `namelen:` does. They count the same direct-child chains. A folder whose contents a filtered user may not list has no count for that user (see "Visibility"): it matches neither `empty:` nor `!empty:`, because counting its hidden contents as none would call a full folder empty. `depth:` (`parent-count:`, `parents:`) counts the folders that hold an entry, the root included, so `C:\Windows` has 1; an entry with no full path has no depth.

**Everything 1.5's functions of related entries.** `descendant:`, `sibling:`, `parent-child:`, `parent-sibling:`, `ancestor-child:` and `ancestor-sibling:`, each also with `-file` and `-folder` before its colon (`descendant-file:`), test the names of other entries, as `child:` does: the entries at any depth below a folder, the other entries of the entry's folder, the entries of its folder with the entry itself, the entries of the folder above its folder with that folder itself, of any folder above it with the root, and of any folder above its folder. `ancestor-name:` tests the names of the folders above the entry, the root left out. `sibling-count:` counts the other entries of the entry's folder. The answers come from the parent and child links in the index, and no file is opened. Each answer belongs to a folder, so a scan works it out once for each folder it reaches and keeps it until the scan ends (`query::related::Memo`): a scan of every entry costs one pass over the child links of the folders it reaches, not a pass over a folder for each entry in it. A related entry counts only when the user sees it, and an answer that depends on a folder the user may not list is unknown, so neither the test nor its negation lists the entry. A query holds at most 8 of these tests (`MAX_QUERY_RELATED`), because each keeps a few numbers for each folder it reads; the memory is the search's and is freed when its scan ends, and the index holds nothing more. `descendant-count:` reads the counts of files and folders below each folder that the index keeps for `size:` (`VolumeIndex::contents`), so it costs one read per folder and follows the owner's decision on a folder's size: a filtered user gets the same counts. `child-size:`, `child-date-modified:` (`childdm:`), each with `-file` and `-folder`, and `total-child-size:` read the sizes and dates of the entries directly in a folder. A count function alone means any count but 0. A query that uses none of these runs no new code for each entry: each is a check of its own that the scan calls only for a query that holds it.

A `parent:` value with `*` or `?`, as the jyzgo fork of goz reads it, finds what is directly in every folder whose whole full path matches the pattern by gozler's wildcard rules, where `*` crosses separators: `parent:*node_modules` finds what each `node_modules` folder holds. A pattern that does not start with a wildcard is a folder, so a relative one starts from the working directory. The parser writes it as a regular expression of the full path, a folder part and then a name with no separator, because no wildcard can say that the name holds none; so it counts toward the 8 regular expressions of a query, and it tests only real paths, as every regular expression does. A pattern follows Match case. A `parent:` without `*` or `?`, alone in its clause, visits only what is directly in its folder, which the search looks up in the index (`folders_named`), so it costs that folder and not the volume.

`stem:` tests the name without its extension, and `endwith:` is a name wildcard that starts with `*`, or a path wildcard when its value holds a separator. `ancestor:` finds what is below a folder at any depth: each folder of its `;` list becomes a start of the full path, one of which must match, so it follows links as a typed path does. A folder with `*` or `?` in it becomes a path wildcard instead, which finds what is below every folder whose full path it matches. `diacritics:` compares the name folded for case only, which keeps its accents (`fold::fold`), so `diacritics:café` does not find `cafe.txt`; the index keeps no second form of the name, and the parser adds a plain name term beside it so the name scan finds the candidates. `audio:`, `zip:`, `doc:`, `exe:`, `image:` (`pic:`) and `video:` are Everything 1.5's type macros: each is an `ext:` list of Everything's own extensions, `zip:` also with xz, zst and iso and `exe:` with com, which a later `ext:` does not replace, and its value is a text the files must also match. All six together pass the 256-term limit. A value's own `!` after `file:`, `folder:`, a macro, `size:` or a date function negates what the value tests, as in Everything 1.5: `file:!temp` is the files without temp in their names. An own `!` with nothing after it is refused. A group right after `file:`, `folder:` or a macro is its value too: `file:<a|b>` is the files that match the group, and `file:!<a|b>` those that do not. After a modifier or any other function that does not compare, such as `ext:<pdf|doc>` or `prefix:<a|b>`, a group is refused (**Owner ruling**, 2026-12-30) with the form that works, `<ext:pdf|ext:doc>`, because it was a term of its own before and gave a wrong list. In the value of `stem:` and of the functions of related entries, `!` is text, because a name may start with it; after any other function it is refused, because a search for it as text would find almost nothing and look like a valid answer. gozler reads `folder:!dot` as the folders without dot in their names, where a live Everything 1.5 answers every entry but such folders.

**Search modifiers.** Everything 1.5's modifiers before a term say how it matches: `case:` and `nocase:`; `prefix:`, a word start, and `suffix:`, a word end, which together are whole words; `nopunc:` and `nows:`, which skip punctuation or white space in the name and in the text; `nowildcards:`, which makes `*` and `?` text; and `metric:`, under which a `kb` of a size is 1000 bytes. Their names are compared without case or hyphens, `no` before one switches it off (`no-case:` is `nocase:`, `punc:` switches `nopunc:` off), and `::name:` names the same modifier or function. Modifiers stack, and the outermost of two that disagree wins, so `case:nocase:Foo` matches case. `?name:` sets a modifier for every term after it that does not set it itself, and a later `?name:` replaces it. `starall:` is read and changes nothing, because gozler's `*` already crosses separators. A modifier comes before the function it reaches, as `metric:size:<2kb` and `nocase:file:Foo` do; inside a function's value it is text. `prefix:`, `suffix:`, `nopunc:`, `nows:` and `nowildcards:` reach plain text only, and a wildcard matches the whole name or path, so they leave it alone, as in Everything. `suffix:` alone, `nopunc:` and `nows:` are written as a regular expression, because no other test says them, so each counts toward the 8 regular expressions of a query; the others are the tests gozler already has.

**Lists of values.** A function that compares a number or a date takes a list, `size:1kb;2kb` or `size:<1kb|2kb>`, which passes when one of its values does; with the list's own `!`, as `dm:!2020;2024`, it passes when none does. The `<...>` group is read so only after such a function and within the text up to the next space, and only when it holds a `|` and no `:`, so `<size:<1kb|ext:pdf>` stays a group of two terms. A list is a clause of its own, which a later `size:` does not replace.

`repeats:` finds folders whose path ends in the same group of folder names again and again, of any length, as a step that copies a folder into itself leaves: `a\a\a\a`, `a\b\a\b\a\b\a\b` or `x\a\a\a\a\x\a\a\a\a`. `repeats:4` and `repeats:>=4` both mean at least 4 copies, `repeats:` alone means at least 2, and a comparison or range counts as `depth:` does. Only a folder whose own path ends in the repeated groups matches: in `a\a\a\a\src`, the last `a` matches `repeats:4`, and `src` does not, because its own name occurs once and its path does not end in the copies. One function owns the rule (`index::repeats::RepeatTest`), and gozlerd's journal tail calls it too, for each folder a batch creates. It reads the folder's chain of names upward once, at most `MAX_PATH_HOPS` names, and counts how often the folder's own name occurs: a path that repeats a group N times holds that name N times, so on almost every folder that walk is the whole cost. Only a folder that passes runs the Z-function (Gusfield's Z-algorithm) over the chain, which gives every group length in one pass of at most twice the depth in name comparisons. Of the group lengths that give enough copies, the one whose repeat reaches highest wins, the shortest on a tie, so `a` 8 times is one name 8 times, and the group of 5 names in `x\a\a\a\a` copied 4 times wins over the `a` 4 times inside each copy. Names compare ignoring case and accents, as the index stores them. A path deeper than `MAX_PATH_HOPS`, or one whose parents loop, has 1 copy. The test keeps no state for each folder; it reads the index when it runs, so it finds a tree made before gozlerd started. The bench `repeats_2.6M` measures it on a generated volume of 2.6 million entries shaped like a system drive, in one run: `folder:` alone takes 175 million CPU cycles for its 107,617 rows, `folder: repeats:4` 154 million for 32 rows and `folder: repeats:` 166 million for 10,572 rows. So `folder: repeats:4` costs no more than `folder:` alone, which produces 3,000 times more rows; the test's own cost is not separated from that. Its cost over the owner's `C:`, about 274,000 folders at a depth of about 10, is not measured.

`size:unknown`, `dm:unknown`, `dc:unknown` and `rc:unknown` test missing indexed metadata explicitly; unlike ordinary numeric/date comparisons, they may match missing values and can be negated. A folder's lower-bound size also counts as unknown. `dc:unknown` still requires Dates created to be enabled. Queries using these predicates retain the existing completeness reporting for size/date failures.

Regular expressions use Rust's `regex` crate, which matches in linear time, so no pattern can hang gozlerd. The price is that a pattern has no look-around and no backreferences. When a query compiles, gozlerd reads from each pattern the pieces of text every match holds (`query::need::Need`): a run of positions that can each match only one character in the text the pattern runs on, at least 3 bytes long. A case-insensitive pattern runs on the folded text, where a letter's case spellings, such as `[Kk\u{212A}]` for `k`, leave only the one that folds to itself. An optional part adds nothing, and an alternation adds one requirement of any of its branches. A text that lacks a piece is turned away by a substring search before the pattern runs, so `regex:bin_x64_05\\kernel32` builds the full path of each candidate but runs its automaton only on paths that hold `bin_x64_05\kernel32`. The `regex` crate's own literal search gives up on the case spellings of a long word, as upstream goz found, so without the pieces it would run over every path.

`wfn:` matches the whole name, with `*` and `?` as wildcards. Its aliases are `wholefilename:`, `whole-filename:`, `whole:` and `entire:`. With Match path or a separator in its value, it matches the whole full path. `wfn:regex:` anchors its expression to the whole name or path, including when the expression contains alternatives or multiline flags; any other nested modifier is refused instead of searched as an impossible filename.

**Word start and name start.** `wordstart:` matches a term where a word of the name starts: at the start of the name or after a character that is not a letter or digit, so `wordstart:1234` finds `IMG_1234.jpg` and `wordstart:para` does not find `comparator.txt`. A term that starts with such a character starts its own word, so `wordstart:.dll` finds `7z.dll`, as a person typing `.dll` expects. `startwith:` matches at the start of the name. With `-p`, or with `\` or `/` in the value, each tests the full path instead, as `ww:` does. The window's match mode is a parse default (`ParseOptions::term_match`). Start of words and Start of name reach name terms only; a term with a separator and the values of `path:`, `nopath:`, `file:` and `folder:` stay plain substrings, so a typed folder still finds what is below it. Whole words is `-ww` and keeps its rule, which reaches those terms and values too. With `-p`, a mode tests the full path.

The folded-arena scan needs literals one of which every matching name contains. A clause whose every term is positive supplies them, one literal for each name term, whole-word, word-start or name-start name term and name wildcard, and one for each value of `ext:`: `report` gives one, `report|notes` and `ext:pdf;jpg` give two (`CompiledClause::name_literals`). A literal that holds another is left out, because a name with it holds the other too, and a clause past 8 literals supplies none, because each literal is one pass over the names. Of the clauses that supply literals, the one with the fewest, then the longest shortest literal, drives the scan. A name regular expression supplies what its matches start with, when that is a finite set of literals, or the pieces every match holds (see the regular expressions above), whichever are fewer and then longer: `regex:^(rep|not)` gives `rep` and `not`, `regex:\d+_report` gives `_report`, and `regex:.*x` gives none (`regex_literals`). A pattern that matches case gives its pieces only when they are ASCII, in lowercase, because folding joins a letter with a following accent. A negated term, a path term and a path wildcard never supply one: the literal of `*\docs\*` is `\docs\`, which no name contains, so a scan for it would find nothing. Each pass resumes at the next name after a hit, and maps its hit to its name by trying the next two names and then galloping, so a short literal such as `e` is not found three times in one name, and a rare one skips the names between its hits in a few steps.

The literal of a whole-word, word-start or name-start term counts only where the term does, so in the window's default mode, Start of words, the scan alone decides a one-word search, as it does in Anywhere. At each hit the scan tests the edge as the term's matcher does, and reads the NUL before and after each name as the edge of the name. A hit that fails does not end the name: the scan goes on from the next byte, because a later hit in the same name can be at a word start (`xreport report`). So a name that the scan finds passes the term, and the clause whose terms gave the literals is not tested again, per name or per entry (`CompiledClause::is_proven_by`). When a literal is left out because it holds another, the literals that remain count anywhere, because the other one stands for both. Ordered terms give their longest term, which counts where that term counts: in Start of words, at a word start when the term starts with a letter or digit. Wildcards, `ext:` and regular expressions give literals that count anywhere. Their clauses are still tested once per name. A clause of positive `ext:` terms is tested once per name too, as the name of a file, and leaves a test per entry that the entry is a file, because a folder has no extension. Each ordered term knows where it counts from the moment the query compiles, and a word start reads only the byte before the hit when that byte is ASCII.

The scan then visits the entries that bear the names it found. When those names hold at most one entry in 16 of the volume (`SLOT_PASS_SHARE`), it follows each name's same-name chain, a list through the entry table that stops after the name's count of entries, so it reads no link of the last one. When they hold more, it passes once over every slot of the entry table in order, reads the slot's name and tests one bit for each name. On a real volume, the entries of one name lie in unrelated slots, so each step of a chain reads a slot that the processor cannot fetch ahead. A cache line holds 16 name ids, so from one entry in 16 the pass reads no more cache lines than the chains, and reads them in order. When nothing is left to test of an entry, there is no scope, the user sees every file and lost+found holds nothing, each entry is kept as it is found, untested.

An entry below lost+found, or in or below a loop of folders, has no full path, so the scan leaves it out, and it never takes one of a limited page's rows; both are orphans (`VolumeIndex::has_orphans`). A loop shows when an index is read while folders move: a record puts a folder under its own subfolder, and the folders and what they hold are cut off from the root with nothing under lost+found, so `-n 1 x` could print nothing while a match existed. The move that closes a loop leaves the links as the record says, because the moves still to come may belong to other entries and heal it only that way; the index notes the entry that closed it (`cycle_closers`) and drops the note once a batch or `optimize_storage` finds no loop through it. The scan finds the orphans by one walk of lost+found's subtree and one walk below each noted entry, at the first entry it asks about, and then tests one bit for each entry. An entry whose parents are more than `MAX_PATH_HOPS` is neither: it counts in the total as on an index with no orphan, and its page leaves it out. `--status` counts the orphans of both kinds.

The empty search sorted by name, on an index with nothing below lost+found, tests no entry. Each entry but the root and lost+found matches, because a placeholder is made below lost+found and leaves it only when its own record makes it a real entry. So a limited page takes the entries of the first names in the order of their keys (`NameStore::by_key`): the ranked names in rank order, merged with the names added since the ranks were made, which are keyed and sorted first, so the order holds whatever their number. It stops when the page is full and the names whose keys equal the last one's are taken too. Its total is the live entries less the root and lost+found, and its sums come from one pass over the entries. A filtered user, a scope or another sort scans.

A search that the names alone decide, sorted by name for a limited page, takes its page the same way (`Scan::keep_named`), as upstream goz does: the name scan left nothing to test of an entry, so every entry that bears a name it found matches. When those entries are more than one in 16 of the volume (`SLOT_PASS_SHARE`), one pass over every slot sets a bit for each match, which the total, the sums and the second hold of the lock read, and only the page's entries are keyed: `document` on the bench's 2.1 million entries keys 100 entries instead of 2 million. The first names come from the walk of every name in key order when the matched names are at least one in 8 of the volume's names (`NAME_WALK_SHARE`), because the walk then reaches the page after about 8 names for each row, and else from a sort of the matched names' keys. Fewer entries are visited one by one, each keyed and kept only when it can be among the rows (`Kept`), which costs less than the pass. The bit for each match is kept, instead of a count from each name's number of entries, because a name compaction between the two holds of the lock renumbers the names without a new instance of the index.

A query with no name to scan for that has a clause of one test of one column, a size, a date, the attributes or the kind, reads that column of every slot first and visits only the entries that pass it, so an entry the test fails costs one read of one column. A size test passes a folder whose size is only a lower bound too, and the visit decides it. The kind is chosen last, because most entries pass it.

A search with Match case uses the same scan. Each of its literals must be ASCII, and the scan looks for the literal's lowercase anywhere: a name that holds an ASCII text holds its lowercase when it is folded. Folding drops an accent after a letter, so `e` and U+0301 before `abc` read as one word in the folded name and as two in the stored one, and a word's edge in the folded name says nothing about the stored name. So every clause is tested against the stored name: once per name for a clause that tests only the name or, as above, a clause of positive `ext:` terms, and once per entry for the others. A clause with text outside ASCII, such as `Café` with Match case, supplies no literals, and when no other clause supplies them, the search tests every entry.

**Match path.** `-p` makes every typed term a path term, so the window searches as fast with Match path as without it only because most path terms need no full path. A path term without a separator lies inside one component of the full path: its text cannot span a `\`, and a `\`, like the start or end of a name, is no letter or digit, so a whole word or a word start reads the same in the component as in the path. So the full path matches the term exactly when the root's name (`C:`), the name of a folder above the entry or the entry's own name does. The scan decides that once per folder and query and passes each folder's result down to what the folder holds (`query::paths::ComponentBits`), so no full path is built. It also visits only the candidates: the folded-arena scan finds the names that contain the longest such term of a clause of one positive term, and the scan visits those entries and everything below the ones whose name passes the term, each once. When the candidates pass a quarter of the volume, or the root's name holds the term, or the query matches case, it visits every entry instead. On the bench's 2.1-million-entry volume, `-p kernel32` costs 19 million CPU cycles instead of about 380 million for a path copy of every entry, and `-p report`, which matches every file, costs what `report` does without `-p`. A path wildcard that is a `*` and then text without a `\`, `*` or `?` needs only the name, because the full path ends with `.dll` exactly when the name does, so `-p *.dll` tests the name and scans for `.dll` as `*.dll` does without `-p`; the same text between two `*`s, as in `*report*`, is a path term that the components decide. A `startwith:` without a separator, which Start of name makes of its first typed word, is decided by the root's name alone, because every full path starts with it and a `\`: on `C:`, `-p startwith:report` matches nothing and `-p startwith:c` matches everything, so a volume whose root's name fails such a clause is not scanned at all, and on one whose name passes it, the components decide it with no full path. A term with a separator, any other path wildcard and a regular expression match where the whole path ends, or across a `\`, so they still copy each candidate's full path. The exception is a literal with a separator matched anywhere, in a query whose every path clause holds only such literals: the next paragraph says how each folder's path decides it.

For a literal, wildcard or regular expression path clause with one positive term, texts without a separator, one of which every match's full path contains, drive a bounded candidate walk too (`Matcher::path_needles`). A literal or a wildcard gives the last required literal within one component. A regular expression gives, for each literal its matches start with or hold (`regex_literals`), the longest part between separators, at most 8, leaving out a part that holds another: `-p regex:\.(jpg|png)$` walks from `.jpg` and `.png`, and `regex:docs\\sub` from `docs`. Such a part lies inside one component of the path, so the root's name, a folder above the match or its own name holds it. `regex:.*x` and `regex:^\\` give none. The name scan finds entries containing one and visits their subtrees; the path clauses still test each candidate. If a reaching link path has consumed any of that literal, its target subtree is also visited. Nested candidates are counted once, by a bit for each slot of the index. When every path clause holds only literals with a separator matched anywhere, as `repo\docs` is, no candidate builds its full path. The part of such a literal after its last separator holds none, so an entry's full path, its folder's path, a `\` and its name, holds the literal exactly when the folder's path does, or ends with the part before the last separator while the name starts with the part after it. The scan learns both facts once per folder from the folder's cached path (`query::paths::FolderFacts`), and each entry then costs a test of its name. An entry whose name holds a separator, which only a program that writes to the disk past Windows can give it, a link target and every entry below one, whose paths through the link the term also tests, still copy their full path. One of these texts in the mount prefix, a case-sensitive query, or candidates exceeding a quarter of the volume retain the full scan.

### Paths

- **A path term matches the full path**, as in es. A term with a drive or a separator is a path term, and it matches as a substring: `C:\repo\` finds everything below `repo`, and `C:\repo\x.md` also finds `x.md.bak`. A path wildcard matches the whole full path, so `C:\repo\*.cs` finds the `.cs` files below `repo`. A quoted term with a separator is still a path term, and a `*` in it is still a wildcard, because a path cannot hold a literal `*`.
- **`/` and `\` both separate folders**, because agents and Unix habits write `/`. The parser turns `/` into `\` in every path that a term, a function value or an option names. It never changes a regular expression, where `/` and `\` keep their regex meaning; a regular expression sees `\` separators. Output keeps `\`.
- **A path finds what is below a link, as `cd` does.** **Owner ruling:** every path the person can open in a command prompt or Explorer finds the same entries that a search of the real folder finds. The index holds each entry once, at its real path, and does not enter a junction, a folder symbolic link or a folder that mounts a volume. After a build, gozlerd reads junction and symbolic-link targets by file ID, checks their tags before reading their reparse data, and reads them again only when the journal reports a reparse change or a folder that the index missed brings a link in (`gozler_core::links`). Other mounts of each volume become links to the mount its paths print with. With `C:\repo\artifacts` a junction to `V:\artifacts\repo`, `artifacts\evidence`, `C:\repo\artifacts\evidence\` and `C:\repo\*\evidence\*.log` all find what is in `V:\artifacts\repo\evidence`. The results show real paths. A scope and a `parent:` folder through a link read the real folder from the in-memory table; a scope that holds a link to a folder outside it also searches below that target, except for a lone `parent:` of the scope, which reads only the scope's real folder, because a link below it adds nothing directly in it.
  - A term that one folder name decides, such as `-p artifacts`, matches real paths only. A word names no folder to open, and through Windows' compatibility junctions, such as `Application Data` and `Local Settings`, a word that names a link would find everything below its target.
  - For each literal or wildcard path term, `query::through` computes the finite matcher positions that reach each link target, to a fixed point. It keeps no alternate path strings and has no path-count cap, so chains and loops work alike. The folder-path memo inherits the nearest target; only entries below it test its remaining positions. A term already matched in the reaching path passes everything below the target.
  - Each term asks whether any path to the entry matches, independently of other terms; negation asks whether no path matches. Thus `artifacts\evidence !V:\` excludes rows whose real paths are on V:.
  - Regular expressions test only real paths; following links exactly would require automaton state from a new direct dependency, `regex-automata`.
  - A filtered user's searches go only through the links whose folders the user may list, as a search shows only their names, and a status reply sends the window only those links.
  - gozlerd keeps the link table of a user who sees every file from one request to the next, because building it reads the full path and the target of every link, and every search and every status poll with `links_held` needs it. It builds the table again only when the volume set changed or a volume's mark (`VolumeIndex::folder_mark`) did: a folder came, went, was renamed or moved, a link was set or removed, or the index was rebuilt. A change to a file leaves the table as it is, so a request compares three numbers for each volume. A filtered user's table is built for each request, because it also depends on the user's token and on each folder's descriptor, which the mark does not cover.
  - `Request::Status` carries the cached fingerprint of the links the client holds, and `DaemonStatus` carries the links only when they differ, because the window asks for status every 2 seconds. `gozler` asks for them when a scoped timeout needs coverage; `--status` asks for none. The window compiles the same remainders in its work owner, accepts them only for the shown search and current link table, and bolds only their visible text: `\evidence` in the example, with no bold for text wholly inside the reaching path. Finding a row's target uses indexed path prefixes. The same worker caches resolved scopes and panel folders for coverage, including a link target's incomplete index or unknown sizes. Scans and coverage include primary folder mounts below a scope, even when its containing volume is not indexed. Targets take their spelling from the destination index, and volume GUID targets route through the volume's mount metadata.
- **Folder choices test where an entry really is.** `--leave-out DIR` and `--leave-in DIR` name folders, and the nearest of them at or above an entry decides, as the nearest check box does in the Include settings; the order of the options matters only for two choices of one folder, where the later wins. A program that leaves a folder out means the files in it, so a link does not change a choice: a link into a left-out folder does not bring its files back, and a link inside one does not leave out what it leads to. Library in TinyTorrent leaves out `C:\ProgramData`, whose junctions lead to `C:\Users\Public`, and a path wildcard such as `!"C:\ProgramData\*"` would leave out the music and videos there. A folder that does not exist leaves nothing out and is no error, unlike a scope, because a program keeps its list of folders while a drive is not attached. A folder name matches ignoring case and accents, as a `-path` folder does, so `--leave-out C:\Cafe` also leaves out a separate `C:\Café`; telling them apart would need each candidate's unfolded full path, which only a search that matches case builds. The client sends every choice as one term, `Test::Folders`, which the daemon tests on the real full path with one map lookup per folder above the entry, so a list of any length costs one term of the query's budget. An older gozlerd skips the term (see "Additions and breaks"): the clause it empties matches nothing, and gozler exits 2 and names `--leave-out`.
- **A token that starts with `/` and names an option is that option**, as in es (`/ad`, `/on`, `/p`). So a relative path is written without a leading `/`.
- **The client resolves relative paths.** A path term that starts with `.\` or `..\`, a relative `parent:` folder, and a relative `-path`, `-parent` or `-parent-path` folder are joined to the working directory. `gozler_core::winpath` applies the Windows rules itself, without asking the operating system, so a command line builds the same request on any machine; `std::path::absolute` would turn `C:\repo` into a Unix path on the Ubuntu CI. After the join it removes `.` and `..`, because the daemon looks up each component of a scope as a child folder. A rooted `\foo` takes the drive of the working directory. Only a drive-relative folder such as `-path D:x` is resolved by `gozler-cli`, with `std::path::absolute`, before the request is built, because only Windows knows the current folder of each drive.
- **A scope folder that does not exist is invalid input.** When the folder that `-path`, `-parent-path`, `-parent` or `-get-folder-size` selects does not exist, gozler exits 4 with `gozler: <folder> does not exist` before it connects. es gives an empty answer with exit 0, and an agent reads that as "no such file" when the folder is wrong. Only a folder that the operating system reports as missing is refused: a folder the user cannot read still searches, because gozlerd answers from its index, and the search shows what the user may see there (see "Visibility"). When `-parent` and `-path` are both given, only the `-path` folder is checked, because it is the scope.
- **Several `-path` folders search below any of them.** `-path`, `-parent-path` and `-get-folder-size` each add a scope folder, in the order typed, where es keeps the last. The first folder is the request's `scope`, and the others are `SearchRequest::more_scopes`, an addition sent only with several folders (see "Additions and breaks"): an older gozlerd refuses the field, so it never answers for the first folder alone, and `gozler` says that the running service cannot read several -path folders and exits 7. gozlerd searches each folder as it searches one: it follows the links on each folder's path (`CompiledQuery::with_links`), routes each folder to its volume with `Scope::of`, and walks the folders of each volume under one hold of its index. Of two folders on one volume where one lies in the other, or that name one folder in two spellings, such as `C:\x` and `\\?\Volume{…}\x`, the search keeps the outer one, so no entry is read twice and no row appears twice; folder names compare ignoring case, as the index looks folders up. One folder costs what it cost before. With several, an entry that the search tests outside a folder's walk compares each folder above it with every scope folder (`engine::in_scope`). When a link leads out of any of the folders, the search reads every volume, as it does for one such folder, and tests each entry's path against every folder, spelled as its volume prints its rows (a folder typed by the volume's GUID path or by another mount still finds them). `-parent` adds a `parent:` test that every row passes, whichever folder it is below; it is the scope only when no other switch names one. A totals search with no term reads the stored sums of each folder and of what its links reach, each entry once (see "Sizes and dates"). The answer is incomplete only for the volumes the folders are on or reach through links, and `-timeout` waits for those alone. A folder that cannot be searched is left out, and the search answers from the others (the owner's rule: give the partial answer). `gozler` asks Windows before it connects which folders are missing (`drop_scopes`) and names them as missing, but still sends them, so the request keeps several folders and gozlerd names each other folder it leaves out, also when only one folder exists; gozlerd leaves the missing ones out as folders its index does not hold, and the warning names each folder once. gozlerd leaves out a folder on no indexed volume, and a folder whose volume's index does not hold it, such as one that the Include settings leave out, which only the search, under the hold of the index, can find. gozlerd names both kinds in `Response::FoldersLeftOut` after the search and before the answer, a reply that only a request with `more_scopes` causes, so an addition too. Each left-out folder is named in a warning, such as `gozler: warning: results may be incomplete: some folders were not searched: C:\gone does not exist; D:\x is not on an indexed volume; C:\off is not in the index`, and the answer exits 2. One folder that its volume's index does not hold answers no rows, as before. When every folder is missing, or every folder is on no indexed volume, gozler refuses as it does for one such folder, with exit 4, and before the refusal writes each folder it already left out, such as `gozler: C:\gone does not exist`. When several folders are all on no indexed volume, the refusal names the first. A search names at most 64 folders, because a folder that a link leads out of makes each folder a path test of every entry; gozlerd refuses more.

### Dates

A `dm:`, `dc:` or `rc:` value resolves once, to UTC bounds, from the query start and a time zone. The date resolver in `gozler-core` (`query::dates`, with `jiff`) does it: the client passes its own clock and time zone. The bounds travel as UTC, so the daemon never needs the client's time zone.

The time zone is the one the clock in the taskbar keeps (`gozler_winfs::local_time_zone`), for `dm:`, `dc:` and `rc:` and for every date that gozler and the window show. With "Adjust for daylight saving time automatically" off, that is the zone's standard offset all year. `jiff`'s system zone follows the zone's rules by name and would put every date an hour off through the summer.

- `today`, `yesterday`, `tomorrow` and a `YYYY-MM-DD` date are calendar days in the time zone, from midnight to the next midnight, so a day around a daylight-saving change lasts 23 or 25 hours. `YYYY-MM` is that month and `YYYY` that year, between the same midnights.
- `this`, `last` and `next` before `day`, `week`, `month` or `year` name calendar periods. `current` is `this`, `past`, `prev` and `previous` are `last`, and `coming` is `next`. `prev`, `previous` and `next` also take a count, as Everything 1.5 reads them: `prev2weeks` is the two weeks before this one, `next3days` the three days after today. `lastweek` stays the previous calendar week, where Everything 1.5 reads it as the last 7 days. Weeks start on the first day set in Windows, carried by `QueryStart::week_start`; the pure core never reads the machine's locale.
- `mtd`, `qtd` and `ytd` run from the start of the month, quarter or year to the start of today, as a live Everything 1.5 answers. A month name or its first three letters, such as `may`, names the latest such month that has begun, this one included, and a weekday name, such as `wed` or `thurs`, the latest such day, today included; a month may carry a year, as `may2025`, `dec-2025` and `2026nov` do.
- `Nseconds`, `Nminutes`, `Nhours`, `Ndays` and `Nweeks`, singular too (`1week`), also written `Ns`, `Nsec`, `Nm`, `Nmin`, `Nh`, `Nhrs`, `Nd` and `Nw` and also prefixed by `last`, count fixed durations ending at the query start: 1 second, 60 seconds, 3,600 seconds, 24 hours and seven days per unit. `Nmonths` (`Nmo`) and `Nyears` (`Ny`) step back that many months on the local calendar. Counts must be positive and their resolved times representable. A slash date such as `03/04/2026` is refused because it names a different day in another locale.
- Output prints dates as ISO 8601 in local time, and plain output groups digits with commas, whatever the locale, so a script reads the output without knowing the locale.
- JSON adds `mtime` and `created` in the same local ISO 8601 format when their dates are known, beside the unchanged `mtime_ft` and `created_ft` fields. Its `more` is true when the result limit left matches out: the total passes `-n`, and never without a limit. It is read from the total, so a row the daemon drops from the pages, such as a file deleted since the scan, does not make it true. This output contract belongs to `output::results`; the wire's `QueryResults::more` continues to mean another response frame follows.
- [The script and agent guide](JSON.md) describes the CLI's JSON fields and how to check limits, completeness, counts and status. Count switches keep their numeric output, including with `--json`; `--json -n 0` returns a search object with the total and completeness flags but no rows.
- A comparison of a calendar date compares times at the value's granularity, as es does: `>today` is after today and `<2026` before 2026. **Owner ruling:** a comparison of a duration (`Nminutes`, `Ndays`, `Nmonths` and the others above) compares ages, as Everything 1.5 does: `<7days` is newer than 7 days, the future included, and `>7days` older. gozler 0.6.2 read `<7days` as older, and no compatibility path keeps that reading. A range `lower..upper` runs from the start of `lower` to the end of `upper`; a duration as `upper` ends it that long ago, so `30days..7days` is 30 to 7 days ago. A reversed range is invalid input.
- A value's own `!`, as in `dm:!today`, keeps the entries whose date is known and not in the range, as Everything 1.5 does, which is what `!dm:today` gives too.
- A list, `dm:2020;2024` or `dm:<2020|2024>`, passes when one of its values does, as a list of sizes does (see "Search").

`rc:` (`recentchange:`, `date-recently-changed:`, as in Everything) tests the date recently changed: the last time Windows changed the file or folder in any way, such as its contents, name, folder, attributes, permissions or hard links. A build reads it with the other dates: NTFS's `ChangeTime` in the layout pass, and ReFS's in each folder listing. After the build, each journal record gives its own time to every name of its file. A folder takes a record's time only when the record really adds, removes or moves one of the folder's names in the index, which the file's names before and after the record tell, and only when that time is later than the folder's own. Reason bits accumulate while a handle stays open, so every later record of a created file still carries FILE_CREATE; testing the bit would move the folder's date to each of those records. A hard link that a link reconcile adds or removes gives its folder the file's time. A name the Include rules leave out never enters the index, so it does not move its folder's date until the next build reads it. A kept search learns of a new date from the note the same record makes for the entry, or from the stat it asks for, which notes the file also when the stat finds every value as it was (`settle_batch`); only a record with neither, such as a permissions change, notes the date by itself, so the dates add few notes to the 65,536 that a kept search can follow. A stat that fails notes nothing, so a kept search learns of that change only with the file's next one. The index keeps whole seconds, and a range finds a time when it holds any part of its second: `rc:last10minutes` at 10:00:00.7 finds a change at 09:50:00.9, which the index keeps as 09:50:00. A date not read yet, or before 1970, is unknown, so it matches no range, as for `dm:`, and `rc:unknown` finds it.

- **The date adds 4 bytes for each folder, nothing for a file.** Each entry has a 4-byte `folder` value that names its row in the folder table. A file has no row, so for most entries that value holds the date instead, and a folder's row holds the folder's date (`index::store::FolderOrTime`): 4 more bytes for each row, about 1.1 MB for the 274,208 folders of the owner's `C:`. Rows take the values below 2^28, so finding an entry's row still costs one comparison, and a date runs to 2097. Everything keeps a separate table instead, about 35 bytes for each entry that changed, filled from the journal, so it has no date for a change older than what the journal holds.

### Sizes and dates

A folder's size is the sum of the known sizes of every file below it, each name of a hard-linked file counted: the number `-get-folder-size` gives for that folder, as in Everything with "Index folder size" on. `-size`, `--json` and the CSV and TSV exports show it, `size:` tests it, and the size sort places a folder by it. `-get-total-size` and `-get-folder-size` still add files only, because a folder's size is already the sum of its files. The index always keeps the sums, in each folder's own size slot, so they cost no memory and need no setting. Beside each sum it keeps how many files and how many folders are below the folder, each name of a hard-linked file counted (`index::Counts`), in a column of two 32-bit counts for every entry, which only folders use: 8 bytes an entry, about 17.6 MB for the 2.2 million entries of the owner's `C:`, which is 64 bytes for each of its 274,208 folders (computed from the counts, not measured). A column for every entry keeps each change to one write per folder above it; a table of only the folders' counts would take about a quarter of that memory and cost a lookup for each folder of every change. A folder's size and counts are unknown until the volume's size and date pass ends. Then `VolumeIndex::compute_folder_sizes` sums them once, and from then on every change adds its difference to each folder above it, so a journal change costs a walk up its folders, never a walk of their contents. Every create and every delete changes the counts, so each now walks up its folders, where before only a file of known size did; that cost is one write per folder above the entry and is not measured. A move that opens or closes a loop in the parent links (see "Index coherence") changes each folder of the loop by more than what moved, so it, and a file that becomes a folder, make the index sum every folder again; both are rare. The sums wrap at 2^64, and the counts at 2^32, instead of failing, so each change reverses exactly; only a corrupt size can come near that bound, and a volume holds fewer entries than 2^32. **Owner ruling:** give the partial answer, not the excuse. After a pass that failed or stopped, a folder's size sums the files the pass read, because the space found tells the person more than no size, and the volume's `metadata_pending` says that some sizes are missing. `VolumeIndex::record_size_pass_stopped` then marks every folder's size as a lower bound. A size test matches such a folder only when it holds for every size from that sum up, fails it when it holds for none, and otherwise treats the size as unknown, because a folder whose unread files could take it out of the range must never be listed: `size:>1gb` still finds a folder whose read files already pass 1 GB, while `size:<1mb` and `!size:<1mb` list no folder whose read files sum to 100 KB.

**Owner decision: never walk to answer a folder's size.** A totals search whose query has no term, below a folder or several, as `-get-folder-size`, `-get-total-size` or `-get-result-count` with `-path`, and the inspector ask, visits no entry: `search_totals` reads each folder's sum and counts, the root's for a volume root and for each volume mounted below a folder, and answers at once. A folder that lies in another adds nothing, so each entry counts once. As scans, `-get-folder-size C:\` took 2.2 s and `C:\Users` 2.6 s on the owner's PC. The answer is what the scan gave: every file below the folder, each name of a hard-linked file counted, every folder below it, and the known sizes of the files, without the folder itself and without what lost+found holds. The totals reply carries the files and the folders apart (`QueryTotals::files` and `folders`, an addition), beside `count`, their sum. The scope follows each link on its path, as Windows opens it. A link inside the folder that leads out of it adds its target folder and the target's sums, and so does a link inside such a target, each folder once, because `-path` lists the target folder at the link's path and the entries below it too (`Links::reached_from`); a link back to the folder adds the folder itself, as `-path` lists it. So `-get-folder-size C:\Users`, which holds `All Users`, counts `C:\ProgramData` as `-path C:\Users` lists it, and can be larger than the Size column of `C:\Users`, which counts only the entries on the volume below it. Each folder's size is the stored wrapping sum, so a corrupt size wraps there instead of answering `Overflow` as the scan does; the sums of several folders still answer `Overflow` when they pass `u64::MAX`. Every other totals search scans, and so does one on an index that keeps no sums yet.

**Owner decision: every user gets a folder's size, and it may count files the user cannot see.** A filtered user (see "Visibility"), and a search with `--my-permissions`, get the same sum and counts as a user who sees every file: `-size`, `--files`, `--folders` and `--json` show them, `size:` tests them, the size sort places folders by them, a page's sums add them, and the totals of a whole folder are them. `EntryView::size` is the one reader of a folder's size, so every reader follows one rule. A totals search with a term still counts and sums only the entries the user sees. The reason: waiting costs more than a small difference in the number. A size of only the visible files for each folder would need a sum for every folder above a hidden file for each such user, which is megabytes per user, an update of every such sum under the tail's write lock on every size change, and a pass over every entry when such a user first searches, while searches on that volume wait; a walk of the folder for each request took 2.6 s for `C:\Users`. So a filtered user learns how much space and how many files and folders any folder holds whose path they know, also one they cannot list, as `gozler -get-folder-size C:\Users\ana` shows, but never a name below it; Windows already tells them that the path exists.

A file's size or date is unknown when the size and date pass failed or stopped, or could not read that file. A size or date test, negated or not, never matches an unknown value: `!size:>1mb` does not report an unread file as small, and `report|size:>1mb` still finds `report.txt` through its other term. Because every clause is an OR, this gives the same rows as three-valued logic without tracking unknown results for each entry.

A folder's date modified moves when a name in it is created, deleted or renamed, or gains or loses a hard link, and the journal records no change to the folder itself. So each such record also makes the tail read the date of the record's folder again, and a move reads both folders (`gozler_core::usn::moves_folder_date`). This holds for a name the Include settings leave out, because the folder's date moved all the same.

The size and date pass runs in each build, before the volume serves as live, so a live volume never has the pass still running. The volume's `metadata_pending` means one thing, that the last build could not read all of the volume: the pass stopped part way on NTFS, or a folder could not be listed on ReFS (see "Index coherence"). Then some names are missing as well as sizes and dates, and a folder's size counts only the files read. `--status` shows the flag, and each results page and totals reply carries it for the volumes in scope. With the flag set, every search warns and exits 2, also one for names alone. A warning that a rebuild can end is worth showing each time: Rebuild all in Settings > Index reads the volume again. A comparison before a copy (`Compare`) then calls a name that the index lacks unknown, not missing. A file whose size a complete pass could not read is left out of the totals without exit 2; such files are rare, and the help says so.

### Visibility

gozlerd shows each user the entries of the folders that user may list, and every entry to the users on a stored list, except in a search with `--my-permissions`. The index holds every name on the volume, because a build reads the volume with backup semantics, so without this filter a user could search for `C:\Users\ana\Documents\*` and read the names, sizes and dates of ana's files. A folder's size and counts are not filtered (see "Sizes and dates"), so they show how much she keeps there, but no name. Windows' permissions decide what each user sees; gozler invents no folder permissions of its own, and the stored list is the only exception.

- **A user sees an entry when they may list the folder that holds it.** "May list" means that the folder's security descriptor grants the user's token `FILE_LIST_DIRECTORY`, as `AccessCheck` decides it from the token's user, groups, restricted SIDs and integrity level, and from the security attributes that conditional ACEs test. A user who may list a folder sees every name in it, also of files they cannot open, as in File Explorer. Each hard link is its own entry, so a file with names in two folders shows under the folder the user may list and not under the other. The volume's root has no folder above it, so every user sees it (`VolumeIndex::is_seen`).
- **A full path can name folders the user cannot list.** When a folder deep in a tree is shared with a user, its entries show with their full path, also when the user may not list a folder above it. Windows shows those names to a user who types the path, because every user has "Bypass traverse checking" by default.
- **Who sees every entry.** A request sees every entry when its token's user, or one of its enabled groups, is on the stored list, or when it runs as SYSTEM, which can already read every folder and whose callers are tasks and services that work for the whole PC. **Owner decision:** no administrator exception. An administrator, elevated or not, and a service account such as Local Service or Network Service see what their token may list, unless the list names them. A user or group that the token holds only for deny does not count, so Administrators on the list lets administrators see every entry only when they run elevated. A restricted token, one that a program made to reach less than its user, never sees every entry, through the list or as SYSTEM, because the program that restricted it meant it to reach less; it is filtered by its own `AccessCheck`.
- **A search can use the caller's own permissions.** A search with `--my-permissions` (`SearchRequest::my_permissions`) sees only the entries of the folders its token may list, also when the caller is SYSTEM or on the stored list; folder sizes and counts are the same as without the flag (see "Sizes and dates"). A program that opens the files it finds, such as TinyTorrent's Library, needs the files the person may list, whatever an administrator put on the list. gozlerd then does not read the list, so a caller who is filtered anyway pays nothing more, and a token whose groups do not read is still refused, as for any other request. The flag belongs to the one search that carries it: `Status` still reports what the caller sees without it, and a read or a sort of a result snapshot takes the reader's own access, as it does for every other caller. Only the window makes result snapshots, and it never sets the flag. `-timeout` waits for the volumes that the `Status` reply's folder links reach, so a listed user can wait for a volume behind a folder they cannot list; the search still reads only what they may list, and a `Status` field for the flag would cost more than this rare wait.
- **The stored list**, "Users and groups who see every file", is the `REG_MULTI_SZ` value `SeeEveryFile` of `HKLM\SOFTWARE\Gozler`, beside `Include`, one SID string per line (`S-1-1-0` for Everyone). There is no separate on-off setting: adding Everyone turns the filter off. One list covers every case: a person who works as a standard user for safety on their own PC puts their own account on it and sees every file without running as administrator, and an administrator adds a group or Everyone. Every user may read the list, and only administrators and SYSTEM may write it, because a user who could change it could turn the filter off for themselves. gozlerd reads it for each request, so a change applies from the next search, with no restart and no `SettingsSaved`. A missing value is an empty list. A value that does not read is logged once and counts as empty, so only SYSTEM sees every entry and every other caller is filtered by their own token, the safe answer. A line that is not a SID is skipped without a log line, because only a hand edit writes one. Upgrades keep the list and `Include`; full uninstall removes both so a later install starts fresh.
- **Who is asking.** `gozler` and the window open the pipe at the identification level, and gozlerd reads the token of the client that sent the last message, once for each request, not each connection, because the pipe gives the token of the last message read and the read costs a few microseconds (`access::of_pipe_client`). It impersonates the client only long enough to open the thread token, reverts at once, and keeps an identification-level copy, so gozlerd can read the token's user and groups and run `AccessCheck`, but can never act as the client; if the revert fails, the process stops, because the thread would serve the next client as this user. The client still checks that the pipe belongs to SYSTEM or Administrators before it sends anything, so a program that took the pipe name never gets a token for the user (`docs/SECURITY.md`).
- **An unknown caller is refused.** A search, an Include count, a read or sort of a result snapshot, or a question who uses files from a client that connects anonymously gets `ProtoError::Unsupported` with the message `gozlerd could not tell which user is searching; open the pipe at the identification level`; when Windows gives no token for another reason, the message is `gozlerd could not tell which user is searching`. `gozler` exits 7, its code for `Unsupported`. `Hello`, `Status` and `SettingsSaved` still answer, because they show no name. `Status` also tells each client what it sees (`DaemonStatus::caller_sees`): every file, the files in folders it may list, or nothing, because gozlerd could not tell who it is. The Visibility page shows it, because nothing else tells a person whether the list covers them. Serving an anonymous client as nobody would give it empty answers that look like "no such file", and serving it everything would let any program bypass the filter. This breaks a program that opens the pipe anonymously, until it opens the pipe at the identification level.
- **Status and the Include count.** `--status`, `Hello` and the window's Index page give whole-volume counts: a count of entries shows no name, size or date, and counting for each user would need a full scan for each status request. The Index page's count after OK is the one count of the whole index, and gozlerd answers `CountIncluded` only to a user who sees every file, because its folder and name rules would otherwise let any other user count hidden entries one pattern at a time until the counts spell their names. Any other user gets `Unsupported` with `only a user who sees every file can count what the Include settings keep`. The window does not ask for a filtered user, whom the status names as one, and the page says so (see "The Index page"). **Include decides the index; visibility decides each user's view of it:** an excluded folder is in no user's results, and an included one shows to the users the rules above allow.
- **One descriptor, kept once.** A folder usually inherits its parent's permissions, so a volume has few distinct descriptors. The index keeps each distinct descriptor's bytes once and a column with a 4-byte `DescriptorId` for each entry, set for folders only (`index::descriptors`); the column takes 8.1 MB, 4.1 % more, on the owner's `C:` of 2,015,690 entries (194.6 MB without it). The index compares descriptors only as bytes and never parses one, so `gozler-core` stays free of Windows. A freed or reused entry slot, a compaction and a folder that turns into a file all reset or move the folder's ID with the entry, because a folder in a reused slot with another folder's descriptor would show a user every name in it.
- **Reading a folder's permissions.** `read_folder_descriptor` opens the folder by its file ID with `READ_CONTROL` and calls `GetKernelObjectSecurity` for the owner, the group, the DACL and the integrity label: `AccessCheck` needs the owner and the group, the label carries the integrity level, and the SACL does not decide listing. The read is capped at 64 KiB. A descriptor larger than that, or without an owner or a group, fails the read, because `AccessCheck` refuses such a descriptor and its folders would otherwise be hidden from every filtered user with no sign in `--status`. ReFS gives no `SecurityId`, so its build reads every folder. The ReFS build and the walk of missed folders read each folder's descriptor from the handle they list it with, which costs almost nothing, so the ReFS build also reads the folders that the Include rules then remove; the tail reads the folders of a journal batch on their own. A failed read does not fail a walk. gozlerd's backup privilege grants `READ_CONTROL` whatever the DACL says, so a refused read means that something else stands in the way, such as an antivirus filter driver.
- **The NTFS build reads one descriptor for each `SecurityId`** (`read_build_descriptors`), after the Include rules, so it never reads a folder they removed. NTFS gives every file with the same descriptor the same `SecurityId`, and the layout pass gives it for each folder. Reading all 274,208 folders of the owner's `C:` took 27 s (2026-10-26); the 1,499 reads that sharing needs took 0.11 s, for 1,444 distinct descriptors. The build reads the first kept folder of an ID and gives every folder of that ID its bytes only when that folder's USN still equals the one the layout pass read, because a permission change writes a journal record and so changes the USN; reading the descriptor before the USN makes this safe. Otherwise it reads each folder of the ID on its own, as it does for `SecurityId` 0, which a folder with its own descriptor has. It also reads on its own every folder the layout gave no `SecurityId`, such as each folder that a layout pass that stopped did not reach. A change after a read is in the journal, whose cursor was taken before the build, so the replay reads that folder again. Until the replay, a folder can keep its old descriptor: one read before its change, and one that changed after the layout pass while the first folder of its `SecurityId` did not, so it got that folder's bytes. A right taken away during the build then applies to such a folder only once the build ends. Without the USN check, one folder changed during the build would give its new permissions to every folder that shared its old `SecurityId` until the next rescan. A volume without an active journal reads every folder on its own instead, because without the journal NTFS does not update a folder's USN, so the check could not tell a changed folder from an unchanged one. Every read first checks whether the build was cancelled.
- **NTFS's own folders are never read or counted.** `$Extend` (the root's child in MFT record 11) and every folder below it hold only NTFS's own files, and Windows refuses them even to the backup privilege (`VolumeIndex::wants_descriptor`). Without this rule their failed reads would show in `--status` on every PC. They have no descriptor, so their entries stay hidden from every user who does not see every file. On ReFS a reparse folder, such as a junction, is not read either: the walk lists it but never enters it, so it holds no entry, and it would count as unread for good. On NTFS it is read, because the MFT gives the entries of a reparse folder, such as a OneDrive folder, as of any other.
- **Until gozlerd has read a folder's permissions, the folder's entries are hidden** from every user who does not see every file. `apply_batch` takes the descriptor away from a folder at once, under the batch's write lock, when a record carries `USN_REASON_SECURITY_CHANGE` (`UsnOp::SecurityDirty`) and for a folder that has none, such as a new folder, and `settle_batch` reads those folders right after the apply, before the missed-folder walk and the size, date and link reads, which can take seconds. So a folder that loses a user's permission never shows that user a name added in the same batch, and a new folder's entries wait only for the reads themselves. A permission change that folders inherit writes a record for each changed folder (`SetNamedSecurityInfo`), so each is read. ReFS writes `USN_REASON_SECURITY_CHANGE` as NTFS does, for the changed folder and for a child that inherits the change (checked on a ReFS volume), so a permission change shows as fast as a rename on both. A file's security record changes nothing, because only folders have descriptors.
- **A read that fails hides the folder.** The folder stays without a descriptor, its entries stay hidden, and `VolumeStatus::unread_folders` counts it while the index holds the folder, as it counts a folder whose read is still to come; `--status` shows `Permissions   N folders whose permissions are not read yet or could not be read; such a folder's contents stay hidden from users who do not see every file until the service reads its permissions`, and a volume never indexed shows no such line. A folder that is gone counts nothing, because its delete record removes it. The tail reads the folder again when the journal next records a change to the folder itself. A file added inside it is a change to that file, so such a folder can stay hidden until the next rescan, which reads every folder again. Hiding is the safe default, because showing the entries could show a name to a user who may not see it. A filtered user's answer does not say that it leaves such a folder's entries out; `--status` counts the folders instead. On the owner's `C:` no read failed, a read still to come takes milliseconds, and a mark on each answer would need a count of unread folders kept exact through every journal batch, which is the kind of count that drifted before it was computed from the index. A volume without a journal (`snapshot`) and a volume whose tail has stopped (offline or failed) show no permission change until the next rescan, as for any other change.
- **A request asks once for each distinct descriptor,** under its first hold of each volume and before the scan (`VolumeIndex::listable`). A search for a filtered user gets a `may_list` closure from gozlerd, which runs `ClientToken::may_list` and turns an error into "no", so an error hides and never shows. The answers (`Listable`) last to the end of the request: IDs are only added while an index instance lives, an ID past the answers' end is hidden, and every later hold of a page checks that the instance is the same. Nothing outlives the request, so no answer goes stale and no cache needs a key, a cap or a sweep. Asking before the scan also keeps the cost of the access checks from depending on which names match; the scan still tests hidden names, so its own time does (see "Not covered"). The cost is one `AccessCheck` for each descriptor of each volume the request reads, 1.88 µs each, measured over the 114 distinct descriptors of 20,000 folders under Program Files, ProgramData, Windows and Users; a request that sees everything pays nothing, so the owner pays nothing. The owner's `C:` has 1,444 distinct descriptors, so a filtered request pays about 2.7 ms there. The window sends a request about 150 ms after the last keystroke, for each scrolled chunk, for each selection change and for the selected folder's size, so a filtered user's busiest moment is about 5 requests a second. A cache of answers for each token was left out: its key would have to hold every token input `AccessCheck` reads (the user, the groups, the restricting SIDs, the integrity level, the access flags of the token and the security attributes from AuthZ except `TSA://ProcUnique`), because a packaged process and the user's other processes share the user and logon SIDs, and so do an administrator's elevated and filtered tokens, yet each pair lists different folders. If the checks of one request take over about 10 ms, that design returns, with an LRU cap and an expiry, and first a check that AuthZ gives `WIN://SYSAPPID` for a packaged process.
- **The table is collected when it has grown.** It only gains descriptors, such as a package update's folders, until `DescriptorTable::collect` drops the ones no folder uses, renumbers the rest and gives the index a new instance. That runs when the table holds more than twice what the last collection kept plus 1 MiB, so a user who changes a folder's permissions in a loop cannot grow the daemon's memory without bound. The accepted cost: such a loop makes other users' running searches and result snapshots on that volume start again, and a separate descriptor generation would add a check on every path that now checks the instance. Collection cannot help a volume that really has many distinct descriptors in use, such as explicit permissions on each of millions of folders: its table is large and every filtered request is slow. Only the owner's volumes were measured; `--status` shows the table's memory.
- **One test filters every answer.** `Scan::evaluate` rejects an entry that the request does not see, right after the scope test and before the orphan check and the path clauses, so no hidden entry pays for a path, and the cheap name tests have already rejected most candidates before a parent's descriptor is read. All four scan paths (the scope walk, the folded arena, the component walk and the full scan) pass through it for a filtered user, so a search's rows and `total`, `-get-result-count`, `-get-total-size`, the sums of a page, every query form and a `-path` scope follow it, and filtering comes before the sort and the limit. The totals of every entry below a folder are the exception: they read the folder's stored sum and counts, which no filter changes (see "Sizes and dates"). A page tests each row again in `find_head`, because a file can move into a folder the user cannot list after the scan and an export's pages can be read minutes later; it takes such a row off the total, as it does a row that is gone. A read of a result snapshot tests its rows the same way and reports a row the user cannot see as gone, and a sort of one builds the sorting user's answers first. `EntryView::size` gives every reader a folder's sum, so the size sort and the merge of several volumes order folders by it for every user.
- **A filtered answer is complete.** Leaving out entries the user may not see never causes exit 2 or a warning. Exit codes 9 and 10 count only the entries the user sees, and totals with a term count what the user sees too. Totals of a whole folder are the exception: they count the stored numbers, every entry below the folder (see "Sizes and dates"). So `-get-folder-size <a folder the user cannot list> -no-result-error` exits 0 when the folder holds entries, not 9. So when a folder the user may list lies below one they may not, the totals count its entries, although a copy or a delete that starts above it cannot reach them: the user's own walk cannot list the folder between, and reports that folder as an error.
- **The protocol.** No results page gains or loses a field for filtering. `SearchRequest` gained `my_permissions`, an addition within the protocol version (rule 5 of "Additions and breaks"): a search without it sends no such field, and an older gozlerd refuses a search with it as `UnknownRequest`, so gozler exits 7 instead of showing every file. That gozlerd names only `Search` as the part it cannot read, so gozler names `--my-permissions` in its message instead. `VolumeStatus` gains `unread_folders`, the count of folders whose permissions are not read, `VolumeMemory` the memory of the descriptor table, and `DaemonStatus` `caller_sees`, which raised `PROTO_VERSION` and kept no old form (see "Wire protocol").
- **The service log names no folder.** Every user may read `%SystemRoot%\Logs\Gozler\gozlerd.log`, so a build logs only how many permission reads it made and how many folders it could not read.
- **`gozlerd see-every-file` shows and changes the list.** Without an argument it prints each entry by its account name, or by its SID string when Windows has no name, one for each line; a line of the value that is not a SID is marked as ignored; an empty list says `The list is empty: each user sees the files in folders they can open.` Unless Everyone is on the list, it ends with the commands that show every file to every user, `pushd` with the folder of the gozlerd.exe that runs and `.\gozlerd.exe see-every-file add Everyone`, after a line that says to run them in an administrator terminal, so the way to turn the filter off is found where the list is. It needs no elevation, because every user may read the list. `add <account>` and `remove <account>` change the list. Neither works without elevation, and the check comes before the name is looked up, so a standard user learns at once that the change is not theirs: `gozlerd: changing who sees every file needs an elevated terminal`, then the same command to run in an administrator terminal, after `pushd` with the folder, as docs/WRITING.md asks, with the account in quotes, because a name may hold a space, an `&` or a `'`. An account is a user or group name such as `PC\ana`, `Everyone` in any case, which works on Windows in any language, or a SID such as `S-1-5-32-545`; an unknown name fails with `gozlerd: no user or group is named <account>`. Adding an entry already on the list, or removing one that is not, changes nothing and says so.
- **Setup offers broader name visibility as an explicit choice.** A fresh interactive install shows an unchecked component for seeing every file name under Advanced install. Standard hides the checkboxes and leaves it unchecked. The user is the user of the Windows session (`WTSQuerySessionInformationW`), including when another administrator approved elevation. It explains that names in protected folders become visible without granting access to their contents. Setup stores the choice with `gozlerd install --see-every-file <account>`, or `--see-every-file none`, before starting the service. Upgrades preserve the existing list; Settings > Visibility owns later changes. Silent installation and a session without a signed-in user add nobody. Full uninstall removes the machine's settings, including this list, so a later interactive install starts fresh. A fresh interactive install also clears leftovers from an older uninstaller after the person selects Install. The standalone `gozlerd install` command retains an existing list and warns if an account cannot be resolved.
- **Not covered.** How long a query takes: a query that matches many hidden entries takes longer than one that matches none, and a `-path` search into a hidden folder takes longer the more entries that folder holds, so durations show roughly how many entries a hidden folder holds. Padding the response times would slow every search, and Windows already tells a user which paths exist. Central access policies: on a domain that uses Dynamic Access Control, Windows also applies central access policies and claims when a user opens a folder, but gozlerd checks the folder's descriptor against the token only, so its answer can differ from Explorer's there. Settings > Visibility edits the list (see "The Visibility page").

### Attributes

The index holds each entry's attributes in two bytes (`PackedAttributes`): one bit for each attribute letter but D, because the entry's folder flag already says D. The record's `u32` would take four bytes, and the index holds millions of entries. An attribute without a letter is dropped, so `attrib:` takes letters only.

### Result order

The same query over the same index prints the same list, and a limited list is the start of the full one. `query::order` owns the one comparison that the engine and the daemon both sort by. The sort key decides first, and an unknown size or date sorts last in either direction. Ties then break, always ascending, on the folded name, the volume, the file ID, the parent folder's file ID and the raw name. Hard links need the last two keys: each link name is its own entry, and all of them share one file ID. The raw name separates two links in one case-sensitive folder whose names differ only in case. Each key comes from the row's entry in the index, so no path is rebuilt under the index lock to break a tie. A path sort descending lists every folder's contents before the folder itself, because a folder ranks below every folder inside it.

A search sorts numbers, not names. Each name in the index has a rank, its place among the volume's folded names, and equal folded names, such as `README` and `readme`, share one. A build ranks every name before the index answers a search: 0.12 s for the 2.2 million entries of `C:\`, 0.6 to 0.8 s for 5.6 million distinct names, which cost 8 bytes each. A name the journal adds later has no rank, so a search places it among the ranked names by a binary search. When the unranked names or the removed ranked names pass 0.1 % of the names, the tail merges the new names into the ranks: 0.11 s beside searches and 3 ms under the write lock for 5.6 million names. Each match becomes one 16-byte record, compared as one number: a primary key from the sort (the name's key; the folder's rank and the name's key; the size; the date; or the extension's rank among the matched extensions), the name's key, and the entry. A descending sort inverts the primary key, and unknown sizes and dates stay last. `query::order` owns this encoding beside the comparison, and a test pins that the two agree. Matches whose keys are equal, such as hard links and the many `index.js` of a volume, form a run that the comparison orders. A limited page also orders the matches past its end whose keys equal its last one's, so a limited list stays the start of the full one. On `C:\`, a sort by name has about 271,000 such runs, which hold 1.6 million of the 2.2 million matches and order in 0.03 s.

The index keeps a rank for each distinct name, not an order of every entry, as Everything keeps its name order. A search with a literal, such as `kernel32`, tests each distinct name once and then follows the entries that share it, so a walk of every entry in name order would test more. The journal adds thousands of entries a second, and a sorted list of every entry would move on each insert. A search still needs its own list of matches, because it picks a part of the index.

Several volumes merge one page at a time, by the same comparison, reading each row's keys from its own index. Folder ranks order only one volume's folders, so for a path sort `query::order` compares two folders on different volumes by their folded full paths, which order folders as the ranks do. A volume's root path is its folded mount prefix without the last separator. When no volume's root path starts another's, such as `c:` and `d:`, every path of one volume sorts before every path of the other, so the volumes follow each other with no comparison. Otherwise the merge compares paths: volumes mounted at `C:\Data\` and `C:\Data2\` interleave, because `2` sorts before `\`, and `c:\data` starts `c:\data2`.

### Answering under load

A search takes milliseconds only while the index is in RAM, and a request that waits holds up the others: a search that holds a volume's read lock makes the journal tail wait for its write lock, and every later request waits behind the tail, because a `parking_lot` reader waits behind a waiting writer.

- **gozlerd keeps its indexes in RAM** (`gozler_winfs::LockedPages`). Each column and table of an index takes its own range of addresses from Windows (`VirtualAlloc`), which reserves four times the buffer's size, commits pages in place as the buffer grows, and locks each committed page in RAM (`VirtualLock`), so growth copies a column only when it passes that room, and its pages are never paged out. gozlerd also locks the pages of its own program once at startup (`gozler_winfs::lock_program`); when Windows refuses, it keeps 32 MB of unlocked room for them instead. The folders' permissions, which every filtered request reads under the lock, and the folder links' targets are in the index pages too, and so is the folder links table that gozlerd keeps between requests (`StoredLinks`), because its paths are file names. Nothing else is locked: the result snapshots, the allocator's memory, the threads' stacks and an index's other small side tables, such as a sparse file-ID map, can be paged out. A result snapshot's rows hold no names, only entries and file IDs, and a check of its matches reads its slots after the read lock is released. The compiled query kept with it holds the search's text and, when folder links reach the search, their paths (`query::through`), so those can reach the pagefile while it is kept, for at most 2 minutes after its last read. The working-set minimum follows the locked bytes, because `VirtualLock` fails past the minimum: before a lock that needs more, it is raised to the locked bytes, that lock, 8 MB, and 16 MB more, so that not every commit sets it again, and when the locked bytes fall it is lowered once it is more than 32 MB above them and the 8 MB; while the program is not locked, it keeps the 32 MB of room for it too; the supervisor locks again what a refused lock left out at each scan, every 30 seconds after startup indexing ends, and the pages a block commits after a refused lock wait for that scan too, so a growth under an index's write lock never reads refused pages back from the pagefile; it logs a warning when Windows refuses and again only when it accepts. Without the locks, Windows pages the index out under memory pressure, such as a C++ build, and a search then reads the index back from the pagefile one page at a time while it holds the lock. Before them, gozlerd trimmed its working set after startup indexing; on the owner's machine it then held 458 MB private and 173 MB in RAM, and during a C++ build a search that costs 8 ms of processor time took about a minute (issue #183). Then gozlerd held all its private bytes in RAM, about 460 MB for 2.7 million entries; the index takes 106 bytes for each entry, which `tests/memory.rs` measures and bounds, so its pages are about 290 MB for them. An entry's size stays 8 bytes: 4 bytes with a side map for files of 4 GB and more would save about 4 % of the index and add a lookup to every search that sums sizes, so it was left out. `--status` shows the index pages as their own part of the private bytes, and how many of them are locked. A tail returns the memory its build freed to Windows at once (`run::return_bootstrap_memory`), and a request's encoder hands its freed pages back to the allocator, which returns them to Windows after its purge delay (`run::return_freed_memory`), because mimalloc 3 gives back only the calling thread's freed pages.
- **A page copies its rows before it takes the locks** (`VolumeReader::copy_rows`). A result snapshot's rows and a reply's rows are not locked, so a page copies the rows it will read, and only then takes the volumes' read locks. A search's page does this in holds of at most 1,024 rows (`HOLD_ROWS`); a result snapshot's page, which reads at most 4,096 rows, copies them all, 64 KB, and reads them in one hold. A row that Windows paged out is then read back while no lock is held, so the tail and the later requests do not wait for the disk.
- **Large blocks are pages of their own** (`alloc`). gozlerd's allocator takes every block of 64 KB or more straight from `VirtualAlloc`, which commits only the pages the block covers and returns all of them when it is freed, and leaves smaller blocks with mimalloc, whose thread caches the query path needs. In mimalloc a large block keeps committed slack around it, and a medium block that lives long, such as a tail's read buffer, keeps a whole segment committed after the short-lived blocks beside it are freed; that slack counts in the private bytes and can fill the pagefile. The indexes do not use this allocator (see above). goz, which made this change first while its indexes were still in mimalloc, measured its idle private bytes falling from 586 MB to 494 MB on a 4.8-million-entry index; what it saves beside gozlerd's index pages is not measured. A block of that size that is freed and allocated again pays a map and a zero-fill each time, so the results pages are built in the buffers of pages already sent (`server::PAGE_BUFFERS`), at most `QUERY_PAGE_BACKLOG` of them, each up to 1 MB. The collect that follows each request by `RETURN_MEMORY_AFTER` frees them, so an idle gozlerd keeps none.
- **A search tests one volume for at most 10 seconds** (`engine::SCAN_TIME_LIMIT`). A search that tests every entry against costly terms, such as many wildcards with no text to scan for, would otherwise hold the volume's read lock, and so the journal tail and every later request, for minutes. The scan counts each candidate and each name it tests, reads the clock once in 256 of them, and past the limit tests no more entries. **Owner ruling:** the search then answers with the matches it found, marked incomplete with `volumes_incomplete`, never with an error (`Matches::is_partial`), so `gozler` exits 2. Upstream goz, which set the same limit, refuses such a search. One candidate's test is not interrupted, so many costly terms against a long full path can pass the limit by up to 256 such tests.
- **A name pass shares costly name tests between threads** (`engine::NamePass`). A clause that a name decides, such as a wildcard, an ordered term, a regex or `ext:`, is tested once for each distinct name, not once for each entry. With a literal to scan for, that pass tests the names the literal found. With none, and when the first clause tests only the name, it tests every name that an entry bears, and the entries of the names that pass come next, so a search for `????????????` or a regex with no text to scan for tests a name once however many entries bear it, and a name sorted page reads the first names in order. A cheaper clause that reads a column (`size:`, `attrib:`, `folder:`) sorts first, so those queries keep their pass over the slots. A pass of 65,536 names or more, with a matcher that costs 3 or more (`Check::cost`: a plain word costs 2), also runs on up to 3 helper threads that it starts for the pass, and the calling thread tests names too. The names split into chunks of 64 words of 64 names, each thread takes the next chunk from a list under a lock and sets only its own bits, so the answer is the same for any number of helpers. All searches together hold at most half the cores less one of helper threads, never more than 3 (`FREE_HELPERS`); a search that finds none free tests every name on its own thread, as one search did before. Only the calling thread holds the index's read lock, because a helper that took it could wait behind the journal tail, which waits behind the caller. Each helper has its own copy of the time limit, which reads the clock at its first name, and every thread tests the stop flag at each name, so a cancelled search ends at once on every thread. When any thread passes the time limit the search is incomplete, and the names kept are then a scattered part of the matching names, not a prefix. Each helper takes its own lazy DFA cache of each regex (`MAX_QUERY_REGEXES`). Rayon's pool is not used, because a job sent to it does no work on the calling thread, so a second client's pass would wait, holding its volume's read lock, while its 10 seconds run down. The check `a_name_pass_beats_one_thread` measures the gain in wall time.
- **A slow request logs what it waited for** (`server::Timing`). When gozlerd's part of an answer takes 1 second or more, not counting the time the client takes to read the reply, the service log gets one warning with the kind of request, never its query: the wall time, the time before the request's thread began (the access check and the blocking pool), the time it waited for index locks, the time its client took to read the pages, the thread's cycles and the process's page faults over the request. Wall time far above the cycles with many page faults points at the disk, a long lock wait at the journal tail or another request, and none of them at a busy processor.

## Wire protocol

- **The version gate.** The client sends `Request::Hello` with `PROTO_VERSION` as both its lowest and highest version. **Owner ruling:** the daemon serves only its own version (`OLDEST_PROTO_VERSION` is `PROTO_VERSION`), of gozler or of goz, and refuses any other with `Unsupported`, because `gozler` and `gozlerd` install together from one build, and an old layout kept for an old client would bind every later change. The client prints `gozler: the running service is older than this command; install the matching service`, then the link to the setup, and exits 7. Without the gate, a daemon of another build would misread the request or the client the pages.
- **An addition keeps `PROTO_VERSION`, and only a break raises it by one** (see "Additions and breaks"). A daemon runs the parts of a newer client's request that it can read and tells the client what it skipped, so the client shows the partial answer and says what is missing.
- **No result carries its full path.** gozlerd keeps each match as a row, its entry and its file ID, and a page reads each row's name and folder from the index into a `ResultNames` table, which holds each folder once with its parent, so a reply's memory grows with the folders and not with the folder depth. A results page (`proto::binary`) sends the folders its items need that no earlier page of the reply sent, then each item as its folder and its name; the client keeps the reply's folders and joins each item's full path. On `C:\` with 2.15 million entries this is 73 MB on the pipe instead of 251 MB of full paths. A tree 200 folders deep, such as a copy that copied into itself, costs gozlerd about 100 bytes a row instead of 2 KB or more ([deep folder rows](research/deep-folder-rows.md)).
- **Item fields travel only when the request asks for them** (`Rows::wants`, a list of `Want` values: `Size`, `DateModified`, `DateCreated`, `Attributes`, `Identity`, `Sums`, `Counts`, `Writes` and `Changed`), and each item's flags say which it carries. gozler asks for the size and each date only for JSON or their column, because a field that no output shows costs bytes in every row, and most indexes hold no date created. For `Identity` the page's flags say so: each root the page sends carries its volume's GUID path, and each item its file ID, so the volume travels once per reply, not once per row.
- **A page's sums follow its items.** `Want::Sums` asks for the matches' files and folders and their sizes (`MatchSums`), which the daemon computes in the scan that counts `total`. They travel after the last item, flagged in the page flags.
- **Totals cross the pipe without rows.** `-get-result-count`, `-get-total-size` and `-get-folder-size` ask for `Returns::Totals`, and the daemon sums the sizes it already holds for each hit. Summing on the client would stream every match, and `-get-folder-size C:\` is the whole volume. The sum uses checked arithmetic; an overflow, which only a corrupt size in the index can cause, is `ProtoError::Overflow` and exit 1.

### Additions and breaks

A new `PROTO_VERSION` stops a newly built window or `gozler` from talking to the installed service until the service is installed again, which needs an administrator. So a change that a peer one step older can read safely is an **addition** and keeps the version; every other change to a request, a reply or a results page is a **break** and raises it by one. The owner's target has two parts: fewer breaks, and little legacy code. A break now and then is accepted, so gozler adds no code whose only use is to avoid a rare one. The rules rest on one idea: a peer may ignore what only adds, and must skip, and report, what changes the answer.

1. **A new reply field is an `Option`,** so a missing field reads as unknown and the client shows what it knows. `#[serde(default)]` is right only where the default is what an older daemon means. A count such as `unread_folders` is not such a field: a default of 0 would say that every folder is read. An old client already ignores a field it does not know.
2. **A new filter is a new `Test` variant,** or a new field of an existing test that is sent only when it differs from its default. The daemon skips a term it cannot read, and the answer gets smaller, never wider. A filter that is a new field of another request type is refused by an older daemon (rule 5).
3. **A new requested value is a new `Want` variant.** The results page sends its field only when the request asked for it, behind an item flag bit, or behind a page flag bit for a value of the whole page such as sums and identities, so an old client never meets a flag bit it does not know. The item flags have no free bit, because bit 7 carries the writes (`Want::Writes`), and the page flags have 1, because bit 6 says whether a result snapshot's matches changed (`Want::Changed`); a value past those is a layout break.
4. **A new request field whose absence costs only work,** such as `Status { links_held }`, which lets the daemon leave out a table the client already has, is an addition. An older daemon ignores it and answers in full. This holds only for `Hello` and `Status`; every other request type refuses an unknown field.
5. **A new request kind, a new `Returns` variant, a new sort key or a new field of a request type other than `Hello` and `Status`** is an addition. An older daemon refuses that request with `ProtoError::UnknownRequest` and the part it could not read. A sort key is refused, not skipped, because a search with a limit sorted another way returns other rows; a new field is refused because ignoring it could change the rows, as a second sort key in `SortSpec` would.
6. **A new reply value that only a new request can cause,** such as a `ProtoError` variant for a new request kind, is an addition.
7. **Everything else is a break:** a field removed, renamed or given another type; a field or a value whose meaning changes; a new variant in an enum of a request outside a query term, such as `SortDir`, or of a reply, such as `VolumePhase`; a new Include setting or Include setting value, because `CountIncluded` sends `IndexSettings` and the daemon cannot skip part of a setting; and a change to the results page other than a new requested value. When the owner agrees, several breaks wait and go into one version.

How the daemon reads a newer client's request (`proto::decode_request`):

- **Two steps.** A request first decodes into the types, so a request from a client of the daemon's own build costs nothing more. Only when that fails does the daemon decode it again through a `serde_json::Value`, one part at a time. A query term or a want that does not decode is left out, and its name goes on the list of skipped parts; a term goes with its negation. Any other part that does not decode refuses the request with `ProtoError::UnknownRequest`. A request that is not a JSON object with a `t` field, or that holds a query term with no test or with a test that names no variant, is malformed (`BadQuery`), because no daemon reads it. The second step holds a node for each JSON value of the request, at most tens of MB for a 1 MiB request, and frees them when the request is decoded.
- **Names come from where the decode failed,** never from serde's error text, which belongs to a dependency, and never from a second list of the names the daemon knows. A term's or a want's name is the variant name it carries; another part's name is its path in the request, such as `Search.returns` or `Search.returns.Rows.sort`, and an unknown kind of request is named by its kind.
- **The term cap comes first.** Before it leaves any term out, the second step refuses a query whose clauses hold more terms than `MAX_QUERY_TERMS`, as the compile does (`QueryError::TooManyTerms`), so a request cannot fill the skipped list with thousands of names. The compile still counts the kept terms exactly.
- **Unknown fields refuse.** `deny_unknown_fields` is on `Test` and the structs it holds, so a known term with a field the daemon does not know fails to decode and is skipped. It is also on every other request type except `Hello` and `Status`: `SearchRequest`, `Returns`, `Rows`, `SortSpec`, `ParsedQuery`, `Clause`, `Term`, `SnapshotRowsRequest` and `SortSnapshotRequest`, so an unknown field there refuses the request instead of changing the answer without a report. The window also saves a `SortSpec` in `ui.json` and reads it with `or_default`, so a field that a newer window saved resets the sort to the default, as an unknown sort key does.
- **An emptied clause stays, and matches nothing.** A clause is an OR of terms and a query is an AND of clauses (see "Search"), so a skipped term alone in its clause, negated or not, leaves the clause empty, and the search finds no rows; a skipped term beside other ORed terms leaves the rows they match. Every row shown is a true match, so a delete in Commander mode reaches only files the search really found. The emptied clause must stay: a query with no clauses matches every entry. `scan_with` answers no records at its start for a query that holds an empty clause, instead of visiting every candidate to reject it; the scope check runs before it, and the coverage flags around it, so an empty answer still refuses a scope on no indexed volume and still reports an incomplete volume.
- **The reply says what was skipped.** `Response::Skipped { parts }` comes before the answer, as `Response::ResultSnapshot` comes before its pages, for every `Returns` of a search, for `ResultSnapshotRows` and for `SortResultSnapshot`. The client's search calls return the skipped parts with the answer. The skipped terms of a result snapshot belong to that snapshot: the window keeps them while it shows the snapshot or a sorted copy of it, because later reads of it decode cleanly and report none.
- **The clients show it.** Both name a skipped term as the person typed it, such as `!child:readme`, from the query they sent (`proto::typed_parts`), because the wire name, such as `Child`, is not what the person typed; a range shows only its function, such as `dm:`, because the client resolved what was typed into numbers. `gozler` writes `gozler: warning: results may be incomplete: the running service skipped the parts of the query that only a newer service reads: child:readme` and exits 2, because the matches may exist (see "Exit codes"). The window shows the same in the status bar (see "Status bar"). A refusal is one request's, not the service's: the service still answers `Status`. So `gozler` prints `gozler: the running service cannot read Search.returns in this request; a newer service runs it` with the link to the setup and exits 7, as for an older daemon. The window shows it as its own failure, which starts no status poll (see "Daemon failures").

What gozler accepts:

- **The window's default may move to a new feature,** as word-start matching and result snapshots did. An older daemon then skips or refuses every default search of the window, and the window says each time that a newer service is needed; `gozler` goes on working. Code to fall back to the old default would be the legacy code these rules avoid, and an Update button in the notice would be window work for a state that lasts until the next install.
- **An older client after a break says the daemon is older.** The client reads every refusal at `Hello` as "the daemon is older", also when the daemon is newer. The setup installs both programs together, so only a developer's machine meets this.

What gozler does not do, and why:

- **JSON for results pages.** The page is binary because a large reply carries millions of names. On `C:\` it already carries 73 MB instead of 251 MB of full paths, and JSON would quote each name and repeat each field name in every row. JSON did not cause the version changes: every request and every control reply is JSON already.
- **Protobuf or another schema format.** It reads unknown fields, but it adds a dependency to `gozler-core`'s allowlist and a code generator, and it cannot know that a skipped filter widens an answer, so rule 2 is still needed.
- **A revision number with feature checks in the client.** The skipped report gives the person the same answer with no check to maintain at each addition.
- **A fallback variant in the engine's, the window's or the replies' enums.** `Test`, `Term` and `SortKey` get no catch-all variant, so no code that matches on them changes. Only one version change added a value to a reply enum, `ProtoError::ResultSnapshotGone`, and only its new request causes it (rule 6). Serde also cannot give a fallback to an enum whose variants hold data, such as `IndexProgress`.

### Result snapshots

A result snapshot is the list of one search's matches, in result order, that gozlerd keeps after it answers, so a client reads any rows of it later without searching again. The name is always written in full, in the docs and in code (`ResultSnapshot`, `ResultSnapshotId`), because `VolumePhase::Snapshot` already names a volume without a journal.

- **Making one.** A search with `Returns::ResultSnapshot { rows, replaces }` searches for every match, in `rows`' sort. The reply is one `Response::ResultSnapshot { id, total }`, then the results pages of `rows`' offset and limit, as a read sends them. It costs what a search without a limit costs: the scan under each volume's read lock, the sort without it, and the rows under it again.
- **What it holds** (`query::ResultSnapshot`): each volume's rows, the entry and the file ID that a reply drops after its last page, 16 bytes a row on NTFS and 24 on ReFS, which never change after the search, so readers share them through an `Arc`. A search over several volumes adds the merged order: one byte for each row naming the volume of the next row, and every 4,096 rows each volume's position. The merge compares the values the indexes hold, so it is walked once, a page at a time under the read locks of the volumes the page reads, and a row that could not be sent then is dropped, because a dead slot has no value to compare. The total and the two coverage flags are the search's, and so are the scope folders that their volume's index did not hold (see "Checking the matches").
- **Reading rows.** `Request::ResultSnapshotRows { id, offset, limit, wants }` answers results pages, which carry the search's sums when `wants` holds `Want::Sums`. A read starts at the checkpoint below its offset and replays at most 4,095 bytes without reading an index, so a read at a far offset costs only its own rows. Each row is checked under its volume's read lock as a page checks it (`row_folder`): a row whose file was deleted, moved out of the search's folder, has no full path, or is in a folder the reader may not list (see "Visibility") is gone, and keeps its place and the total, because a client holds rows by their place. A gone row is item flag bit 4 with no folder, no name and no other field (`ResultItem::is_gone`). A renamed or moved file keeps its place in the order until a new search. A volume whose index was replaced, or a volume removed, makes the whole result snapshot gone: `ProtoError::ResultSnapshotGone`, which a client answers with a new search. A read upgrades each volume it holds weakly and checks it is the request's own (`Arc::ptr_eq`), because a tail that the supervisor abandoned still owns its removed volume, and a volume attached again is a new one.
- **Checking the matches.** A read whose `wants` holds `Want::Changed` also says whether the files that match the search changed since it ran: page flag bit 6, `QueryResults::matches_changed`, an addition within the protocol version (rule 3 of "Additions and breaks"). The daemon keeps the compiled query with the result snapshot for it. Each index notes the slots of the entries that came, went, or got another name, folder, size, date, attributes or visibility (`EntryTable::note_change`), the latest 65,536 of them, beside the reused slots; a value written again unchanged, as every journal record writes the attributes, is no change. Each volume's rows keep the note's mark from the search's first hold (`VolumeRows::changed_since`). Under each volume's read lock the read tests only the entries noted since against the query (`EntryTest`), and notes which of the matching ones a new entry took the slot of since the rows' file IDs were read (`VolumeRows::reused_among`); after the lock, it finds them among the rows by the slots the rows name, one bit for each slot (`Slots`, made with the result snapshot), because the result snapshot is not locked in RAM (see "Answering under load"): the matches changed when one matches that is no row, or a row no longer matches, or a new entry took its slot. So a read costs what changed, whatever the number of rows, and a read while nothing changed reads no entry; the search's own scan pays nothing for it. Only a new search can tell, so the read says changed, when more changed than the note keeps, when the search's folder is gone, when a folder was renamed or moved and the query reads full paths, folder depth or a folder scope, and when anything changed and the query reads a folder's contents, sizes or the writes (`CompiledQuery::reach`), because a folder's size changes with the files below it. The read also says changed, with no entry tested, when a new search would reach other folders (`KeptSearch::reaches_as`): gozlerd's volumes changed, the folder links that the reader sees changed, or an index now holds a scope folder that it did not hold at the search (`ResultSnapshot::missing_found`), because no update adds the rows below such a folder. For this the read compares gozlerd's volumes and the fingerprint of the reader's folder links with the search's, and looks up each such folder once. The fingerprint for a user who sees every file comes from the kept table, with no copy of it; a filtered user's folder links are read again, as for each of their searches. A sorted copy keeps the search's mark. `gozler` never asks, so its output does not change.
- **Sorting one again.** `Request::SortResultSnapshot { id, rows }` sorts the result snapshot `id` by `rows`' sort with no search (`ResultSnapshot::sort_again`), and is answered as a search that makes one is: a new result snapshot, which replaces `id`, then the pages of `rows`' offset and limit. Each volume's rows are keyed under one hold of its read lock, where the sorting user's answers are made too (see "Visibility"), sorted without it, and become rows under a second hold, as a search's matches do; only the scan is left out. The rows stay the search's: a file created since is missing, and a file deleted since is left out, because its slot has no value to sort by. The sums and the two coverage flags are the search's. **Owner decision:** a sort change may show the rows of the search's moment until `F5`, as scrolling does, so the window sends this when only the sort changed and the list reads a result snapshot, and keeps the sums the search counted. Before the list has one, a sort change searches again.
- **Updating one.** A search with `Returns::ResultSnapshot { rows, replaces, update: true }` says that `replaces` holds the same search's matches in `rows`' sort, so gozlerd may make the new result snapshot by updating it with the files that changed since, instead of searching (`ResultSnapshot::update`); the reply is the one a search that makes one sends. `update` is an addition within the protocol version (rule 5 of "Additions and breaks"), sent only when set, and the window sends it only after a read said that the matches changed, which only a service that reads it says. Each changed entry leaves its row and, when it matches now and has a full path, takes its place by binary search with the result order's comparison among the rows that did not change, whose values are the search's; so the rows and their order are those a new search gives. A row that changed after the first hold, below, is passed over by the binary search, because its value is newer than its place. A search over several volumes places each such row in the merged order after the rows of every volume that come before it, so no row of the merge is compared again. The work runs as a search's does: under a first hold of each volume, the changed entries are tested, the sums counted again from the slots of the new rows, in the index's order, and whether the writes cover the hour read again; without a hold, the rows that did not change are copied; under a second hold, the binary searches read the index; without a hold, the new rows and their merged order are made. So beside what changed, an update costs one copy of the rows, 32 MB for the empty search on the owner's `C:`, and one pass over the slots they name, against a scan, a sort and the merge for a search. gozlerd searches instead, and the search replaces `replaces`, when the result snapshot is gone or sorted otherwise; when gozlerd's volumes or folder links changed since the search, because they decide the volumes the search reaches and what its query means, or an index now holds a scope folder that it did not hold at the search (`KeptSearch::reaches_as`); when the read of its matches could not tell (see "Checking the matches"); when a volume searched was not complete or lacked sizes and dates; when the rows are sorted by Writes or Written, whose values change with no note; when they are sorted by Size, Files or Folders and the new rows hold a folder whose totals can change when the change note names only its descendants; and when a folder was renamed or moved under a path sort, which moves the rows below it, also between the two holds.
- **Lifetime** (`result_snapshots.rs`). One table for the daemon, because a client's next read comes on another connection, behind a mutex that is never held while a volume lock is taken. The id is 128 random bits (`BCryptGenRandom`), which only the client that made it learns, over its own pipe. Each user, by the client process's user SID, keeps at most 2; all of them hold at most twice the entries of every index in rows; one nobody read for 2 minutes is dropped whenever the table is used, because a broad search holds 16 bytes a match, which are not locked in RAM. Each rule drops the one read least recently, and the request that makes one drops the one it `replaces`. A search or sort whose client left makes none and drops nothing, also when it left during the merge. A dropped result snapshot costs only a new search.
- **Memory.** The empty search on the owner's `C:` (2,015,690 rows) takes 32 MB, beside an index of 194.6 MB; the merged order of several volumes adds about 6 % of the NTFS rows, and the slots the rows name, one bit for each slot of the index up to the last of them, or every slot after an update, add about 0.25 MB for that search. `--status` reports the bytes the kept result snapshots hold (`DaemonStatus::result_snapshots_bytes`), and a status request drops the ones nobody read for the expiry first, so a window that only polls status does not keep them past it. Beside it, `--status` reports the index pages (`DaemonStatus::index_pages`) and what the allocator holds from Windows (`allocator_committed`: mimalloc's `committed` and the pages of its blocks of 64 KB or more), so the private bytes split into the index pages, the result snapshots, the allocator's other memory, in use or freed and not yet returned, and what lies outside the allocator.

### Comparing with a destination

`Request::Compare` says what a copy will meet before it starts: it compares selected entries of one volume with the folder they would be copied into, from the index alone, because a walk of both folders on the disk takes minutes. It is an addition (rule 5 of "Additions and breaks"), so an older service refuses it with `UnknownRequest`.

- **The request** names each entry by its file ID and the name it would get, the destination by its volume and file ID, or as a folder that does not exist yet, and a time limit.
- **The reply** has one answer for each entry (`Compared`): what has its name in the destination, and the files of each class, with their number, the bytes on both sides and the largest file. The classes are missing, older, newer, the same, and the same date with another size, all said of the destination's file, so every conflict rule can be worked out without another request. Dates and sizes compare exactly, as the copy compares them. An entry that is not in the index and one that the user may not see give the same empty answer, so a file ID tells nobody that a hidden file exists.
- **What the index cannot tell is not called missing.** A file is `unknown` when the destination is not indexed, when the user may not list the folder there, when the destination's index is being rebuilt or the Include settings leave entries out of it and the name is not found, or when a date that decides is unknown. `complete` is about the source: `false` means that some files are not counted, so each number is "at least". It is also `false` while the destination's index is not complete, because its dates may be old.
- **One lock at a time** (`query::compare`). The comparison takes turns: it lists source folders under a hold of the source volume, at most about 65,536 entries a hold, then looks their names up under a hold of the destination volume. Each destination folder is listed once for all the names looked up in it. Between holds it keeps file IDs, not entries, so an index that changes or is replaced meanwhile costs only what changed. A source folder with no counterpart is counted without a lookup.
- **Names** match as Windows matches them (`fold::upper`), not as a search does, which also treats two normalization forms of a name as one. Folder links are not entered.
- **It ends** at the request's limit, at most the 10 seconds of a search, or when the client leaves, and answers what it counted. The client sends a large selection in several requests that share the limit (`Client::compare`).

### Listing a tree

`Request::Tree` gives a synchronization what stands in a folder and in every folder below it, so that it need not list each one on the disk. It is an addition (rule 5 of "Additions and breaks"), so an older service refuses it with `UnknownRequest`, and its binary page (`proto::tree`, response tag 2) reaches only a client that asked for it.

Mirror deletes what a source folder lacks, so a wrong answer here can cost files. The answer is therefore folder by folder: gozlerd sends only the folders it **vouches for**, each whole, and says nothing of the others, which the client lists on the disk. A late, partial or missing answer costs time and never correctness.

- **The index first proves that it is up to date** (`VolumeState::prove`). A volume that is `live` can still lag behind its disk by the changes that its tail has not read. The request wakes the tail, which reads the end of the journal, applies everything up to it, and then answers. The request waits at most 5 seconds for that, while the client reads the disk. A journal record is there as soon as the change is, also for a change of a date alone.
- **The index also proves that it lacks no name** (`settle::prove_names`). Files whose hard-link names could not be read are read again, and each entry without a full path must be gone from the disk. When a doubt stays, or there are more than 256, the volume vouches for no folder.
- **A folder is left out** (`query::TreePages`) when the user may not list it, with everything below it, or when it holds an entry that the index does not know as the disk shows it: a reparse point, whose tag the index does not hold, or a file without a size or a date. A changed file that could not be read has no date (`VolumeIndex::forget_date`), so it leaves its folder out too. The folders below such a folder are still sent.
- **The caller's own permissions decide**, as with `--my-permissions`, also for a user who sees every file, because the answer stands for listings that the caller would make.
- **Each page is one hold of the volume's lock**, at most about 65,536 entries. A folder's path is worked out in the hold that reads it, so one that moved meanwhile is never sent under its old path. The answer ends at the 10 seconds of a search, when the client leaves, and when the index is replaced or the Include settings leave entries out of it.

A file that a program holds open can have a newer size in the index than in a listing of its folder, which NTFS updates when the file is closed.

## The window

`gozler-ui` gives the search that `gozler` does a Windows desktop face: a person types, sees the matches at once, narrows them with a few clicks and opens the file. It adds no search feature. Every filter, column and sort is something `gozler` does, and a new search feature goes into `gozler-core` first. For the same query it shows the same count, the same rows in the same order, and exports the same bytes as `gozler`, because both use `gozler-core`'s parser, request rules and output code. When something fails, it says what to do next and, where it can, offers a button that does it. The window has a second mode, Commander mode, a file manager that browses folders itself and takes only the folder sizes and its searches from gozlerd (see "Commander mode"). This chapter describes Search, and the rules that both modes share.

**Owner decision: the priorities, in this order.** Each choice in this chapter serves one of them.

1. Low memory, because the window stays open all day beside other work. It holds no index and no result set (see "Memory budget").
2. Usability and correct Windows behavior.
3. Little code to write and maintain.
4. A polished look. It never justifies substantial code.
5. Dark mode. Windows draws it. It never justifies a painted control where Windows has a dark one.

**Owner decisions.** These are settled:

- **Dark mode is full and flips at once.** While dark mode is on, every window, dialog, page, popup and control of the window is dark. One command, Dark mode, flips light and dark in every window of the process with no restart: the moon at the right end of the main window's menu bar, right of Language, View > Dark mode, and the key the person gives it. The moon is an item of the menu bar with only its icon, so it shows with Show icons off too, and screen readers say Dark mode. A menu bar item has no tooltip and no pressed look (**Owner ruling**, 2026-12-02: the button belongs beside Language, without them): the window's own colors and the check mark of View > Dark mode show the state. Settings > General's Theme box chooses Windows, Light or Dark, and `ui.json` keeps it as `theme`. One module, `win::dark`, owns the three undocumented `uxtheme` exports, the palette and the rules for each control. Windows draws the dark controls through its `DarkMode_DarkTheme` and `DarkMode_Explorer` visual styles; a progress bar names the `Progress` class there, and a moving one the `_Indeterminate` style, or Windows draws it classic and light. The dark status bar draws its base lighter (`#3B3B3B`) than a part (`#2C2C2C`), and a toolbar in it, such as Clear after the warning, asks for its ground with the bar's erase alone, which gives the base; so the bar's procedure has the bar draw its parts into that request too (`status_bar_procedure`), and Windows still draws every pixel. Where Windows has no dark bar, Gozler's own paint of the bar answers that request. A list view trades its sunken edge, which Windows keeps light, for the thin grey border. A dialog has the main window's ground, `#202020`, as WinUI's dark dialogs have, because text and combo boxes hardly show on the visual style's own, lighter one (**Owner ruling**, 2026-12-19). The visual style draws a list's column lines too light and has no setting for them, so Gozler paints them in Fluent's divider color, 1 pixel wide, before the list draws its rows (**Owner ruling**, 2026-12-19). Windows has no dark menu bar, so while the window is dark Gozler paints the look of Windows' own menu bar, the moon included (`WM_UAHDRAWMENU`, `WM_UAHDRAWMENUITEM` and the line under the bar); Windows keeps the menus, the keyboard and accessibility, and in light mode and high contrast it draws the bar itself. A Windows without the `DarkMode_DarkTheme` visual style, which is Windows 10, Windows 11 before 24H2 and 24H2 as it was released, is dark too (**Owner ruling**, 2026-12-19). There Windows draws what File Explorer's older dark styles hold (`DarkMode_Explorer`, `DarkMode_CFD`, `DarkMode_ItemsView` and `DarkMode`), a progress bar is Windows' plain one in dark colors, and Gozler paints only what has no dark form: the status bar, and the text of check boxes, option buttons and group boxes, whose box, circle and outline the visual style still draws. The visual style is asked, not the Windows version, because an update added the new one to 24H2. The window is light only when dark mode cannot work: Windows is older than Windows 10 1903, an export or every dark visual style is missing, or high contrast is on; the moon and View > Dark mode are then unavailable. `docs/research/everything-dark-mode.md` holds the design.
- **Native controls, not drawn ones.** Where Windows has a control for what Gozler would draw, Gozler uses it, because a drawn imitation never looks or behaves quite like the real control on every Windows version, theme and high contrast setting: toolbars for the main window's icon buttons, push buttons with an image list for the dialogs', list views for lists with icons or paths, static icons and etched lines, status bar parts and the list view's own insertion mark. A list view shortens a path itself (`TextMeter::compact_path`, which calls `PathCompactPathW`), so its drive and its name stay, and its info tip shows the path whole.
- **The list reaches every match** of a search, in the chosen order: the rows past the first chunk come from a result snapshot (see "Rows on demand" and "Result snapshots").
- **Only the window is translated.** `gozler` and `gozlerd` stay in English, because their users are scripts, agents and developers. The catalogues are JSON files in the style of TinyTorrent2's localisation contract, so the owner's projects share one catalogue style; Fluent and other translation crates are not used.
- **Start of words is the default match mode**, the rule of the owner's SearchHelper: `para 50` finds `Paracetamol 500mg.pdf`.
- **The window uses TinyTorrent2's words** where both programs mean the same thing, such as Settings, not Options. `CONTEXT.md` holds them.

### Where the unsafe lives

The window is native Win32, through Microsoft's `windows` crate. Two throwaway prototypes of the same window, with a virtual list of 3 million rows, measured it against Slint 1.18.1: 4.6 MB of private memory against 12 MB with Slint's software renderer and 120 MB with its OpenGL renderer, a 182 KB executable against 13.9 MB, and a first release build in under a minute against 9.5 minutes. Windows itself gives the list's selection, keyboard navigation, column resizing and reordering, sort arrows and accessibility, which in a framework are code that gozler would write. The window uses `windows`, not the workspace's `windows-sys`, because it needs COM interfaces such as the folder picker (`IFileOpenDialog`).

- **`core` holds every decision**: what to search, which rows to fetch, which replies are current, what the selection holds, which commands are enabled, where each control goes and what every caption says. It has no Win32 type, so its tests run on Ubuntu, as `gozler-core`'s do beside `gozler-winfs`. It starts with `#![cfg_attr(not(windows), allow(dead_code))]`, because on Ubuntu nothing outside its tests calls it and CI denies warnings.
- **`win` holds every `unsafe` block of the window**, each the smallest block that needs it, behind a safe function, and decides nothing. `core` and `app` start with `#![forbid(unsafe_code)]`, so the compiler rejects `unsafe` there. The test-only `timing` module, which times shell calls on synthetic paths, makes its own calls in `unsafe` blocks and is never built into the window.
- **`app` holds the message handlers**, which turn Windows messages into calls on `core`, and `core`'s answers into calls on `win`.
- **The dialogs are templates** in `resources/gozler-ui.rc`, so Windows runs their modal loop, Tab order, `Enter`, `Esc` and per-monitor DPI scaling. The main window, the menus and the accelerator table are built in code, because the layout follows the window's size and the menus follow the command table and the person's shortcuts.

Window code stays out of `gozler-winfs`, because that crate uses `windows-sys` only and depends on no other workspace crate, and the window needs COM and `core`'s types. A crate of its own for the window's Win32 layer would add a public API and `deny.toml` and CI entries, and protect nothing more, because the layer has one user; if a second program needs it, `src/win/` moves into a crate as it is. Values from `gozler-winfs` and `gozler-client` cross into the window as Rust types, never as raw handles.

The alternatives fail on one Win32 fact or another. A view diffed against the controls would keep a second copy of the selection and the scroll position, which the controls own. The window does run its effects through one applier (`Accepted`, which `apply` runs), and answers `LVN_GETDISPINFO`, which needs each cell's text before it returns, with a short read borrow of the model. Free functions over one global `RefCell` panic when Win32 calls back into the window (window rule 1). `winsafe` makes no stability promise before 1.0 and reads the system DPI, not the monitor's, and `native-windows-gui` has had no release since September 2022.

Controls remain the authority for what they show. Refreshes use cheap native
getters to skip unchanged text, fonts, images, checks, counts and geometry;
they do not keep a second caption or interaction model. Only properties Windows
cannot return, such as marquee mode, have a small flag beside their actual
control owner. Button icons follow native image-list readback, current DPI,
colours and Show icons.

### Window rules

Each rule prevents a failure that is expensive to fix once every handler depends on the code it governs.

1. **No model borrow across a Win32 call.** Many calls send messages to the same window procedure before they return: `SetWindowTextW` on the search box sends `EN_CHANGE`, `SetWindowPos` sends `WM_SIZE` and `LVM_SETITEMSTATE` sends `LVN_ITEMCHANGED`. Calls with their own message loop, such as `TrackPopupMenuEx`, `DialogBoxParamW` and `IFileOpenDialog::Show`, dispatch every message of the thread, the daemon's replies included. A `RefCell` borrowed across such a call panics, and only when Windows happens to send that message. A Win32 call here is any call that can send or dispatch a message: one that takes a window handle, a COM or shell call, or a modal loop. So a handler changes the model in a statement of its own, through a `Model` method that returns what changed, and makes its Win32 calls after that borrow ends. The model's fields are private to `core`, so `app` changes a fact only through a method. In `app`, a borrow is bound with `let` only in a block that makes no Win32 call, such as the `LVN_GETDISPINFO` handler, which formats a row into the list's buffer. A dialog edits its own copy of the values, and OK and Apply give the copy to the main window by a method call.
2. **The window's state outlives each message.** File > Exit calls `DestroyWindow`, which delivers `WM_NCDESTROY` before it returns, so state freed there would leave the Exit handler running on freed memory. The window owns its state through an `Rc`, the window procedure holds its own clone for the length of each message, and `WM_NCDESTROY` drops only the window's reference.
3. **Each request has its own connection and cancel token.** Closing a connection from the UI thread races the thread that reads it, and the daemon closes a connection after 30 seconds with no request (`IDLE_TIMEOUT`), or 5 minutes after its last reply (`WRITE_TIMEOUT`), because the disconnect discards a last page the client has not read yet, as when the console it prints to is paused; so a connection kept for later fails after a pause. Connecting is one pipe open, the owner check and one `Hello`, as each `gozler` run does. The client waits for each reply in an overlapped read, which wakes the moment the reply arrives, and checks the token every 5 ms while it waits for the reply or for a free pipe instance, so a cancel frees the window at once; sending needs no check, because a request of a few hundred bytes fits the pipe's 64 KiB buffer without the daemon reading it. The daemon reads the pipe while a search runs, so a closed connection stops the scan at once and its matches are neither ordered nor kept (`server::handle_connection`); after the scan, the daemon notices a cancel at its next page.
4. **At most one request of each purpose is current.** The purposes are `Results` and `Selection` for each list, `Status`, `Export`, `Program`, `IncludeCount`, `SettingsSaved` and `FolderSizes` for each panel. Replacing a request cancels interest in that purpose alone, so selection never cancels results and one panel never cancels another's sizes. Different purposes use independent connections. A cancelled executing slot remains occupied until native cleanup finishes (rule 5). Model checks reply generations; collection passes also validate their input snapshots before publication. The folder work owner rejects events from a replaced reading, and Panel rejects a read it no longer awaits. Model owns which requests are current, including whether an export runs. Exit cancels request interest; hiding the window cancels none.
5. **No reply reaches a reused handle.** UI work delivers owned replies through the live-window endpoint in `win::work`; a native wake only tells the UI to drain them. The endpoint closes before native registrations and the HWND are destroyed, so a late worker cannot wake a reused handle. Purpose and generation identify the current result. Cancellation removes interest but retains an executing slot until the call and resource cleanup finish, because an uninterruptible native call must not admit unlimited replacements. A panel's folder reading and free space, and the check of Search's Location, keep such slots for each drive or server (`win::work::lanes`): a call that Windows does not return holds back only newer input for the same location, and only once two calls there have not returned, so a panel leaves a share that hangs at once. Replies and cancelled large payloads are retired through the same size policy. No worker joins on the window thread. Normal Exit closes the UI immediately; essential persistence and accepted-operation cleanup can retain the invisible process. Session-end acknowledgment pumps for at most two seconds, checks explicit finalizer completion and preserves an earlier `WM_QUIT` for the outer loop. That bound does not promise that Windows will let an unfinished writer survive sign-out.
6. **Sizes stay device-independent until the last step.** Sizes are designed in `Dip` and converted to `Px` only in `core::layout` and in the font and icon code. The two are distinct types, so the compiler rejects a mix, and per-monitor DPI never means finding every number.
7. **One function places every control.** `Layout::compute` gives every control's rectangle from the client size, the DPI, the shown mode (Search's controls, or Commander mode's two panels and key bar), the panes shown, the inspector's height, the font height and the measured width of each caption that the window places in code. `WM_SIZE`, `WM_DPICHANGED` and a language switch only apply its result, and its margins and gaps are named constants (see "Look"). It also gives the window's minimum size, which leaves out the filter pane's height: when the window is shorter than the pane, the pane gets a scroll range.
8. **Each key has one owner.** An accelerator for `Ctrl+A` or `Ctrl+C` would take those keys from the search box, and `IsDialogMessageW` turns `Enter` and `Esc` into `IDOK` and `IDCANCEL` before any control sees them. So the message loop runs `TranslateAcceleratorW` first, and a shortcut reaches its command whatever control has the focus. Then it takes, from `WM_KEYDOWN`, the keys that `core::commands::control_key` gives the focused control: in the search box `Down` moves to the list, on the row the person left there, or on the first row when none is selected, `Enter` acts on the result (see "Searching"), or runs the search with search as you type off, and `Esc` clears the box; in the list `Enter` acts on the focused result (see "Searching") and `Esc` runs File > Cancel. Then it gives a `WM_SYSCHAR` to the visible toolbar whose button has that access key (`TB_MAPACCELERATOR`, see "Words"), because `IsDialogMessageW` matches access keys only against windows' texts. Then come `IsDialogMessageW` and `DispatchMessageW`. Copy and Select all act on the focused control, so with the search box, or a panel's path box or search box, focused Select all sends it `EM_SETSEL`, and Copy reads its selected text and publishes it as "Copy" below says, because `WM_COPY` would make the window's thread wait for the program whose clipboard it replaces. The Keyboard page refuses every key that a focused control uses, so no shortcut can take one. Commander mode's accelerator table is the exception: it leaves out a person's shortcut on `Alt` with a character, which quick search needs (see "Keys"). Shift+F10 and the Menu key reach the list as `WM_CONTEXTMENU` with no point, and the context menu opens at the focused row, or at the first selected row when Select all left no row focused. The message loop gives each message to the keys of its own top-level window (`GetAncestor(msg.hwnd, GA_ROOT)`): the main window's accelerators and control keys, a Viewer's own keys (`win::window::own_keys`), so `F3` or `F5` in a Viewer never acts on a panel. The main window has an accelerator table for each mode, built when the mode shows. In Commander mode, a panel's list, its path box and its search box also take the keys of "Keys", and the list takes the characters that start a quick search before it sees them. The box in which Rename edits a name takes every key but `Tab` before the accelerators do, because `F8` or `Delete` there would act on the list behind the box (see "Rename"). The File operations page is offered its keys before the accelerators too (`own_keys`), because `Delete` and `Alt+Down` mean something else on it. Its access keys stay among its own controls: Windows can match one to a hidden button behind the page and run that button's command. While a dialog or a message box runs its own loop, a `WH_MSGFILTER` hook (`win::window::MessageFilter`) gives its messages to the same routing as the outer loop (`route_other`), so the Viewers, which stay usable, keep `Tab`, their access keys, `Enter` and `Esc`.
9. **One row per command.** `core::commands` holds one row for each command of "Commands" and "Commands in Commander mode": its ID, its catalogue key, its default keys, its menu and group, and functions of the model that say whether it is enabled and checked. Each row also names the modes it belongs to, and the menu bar and the accelerator table of a mode hold only the commands that belong to it. The menus are built from it, `WM_INITMENUPOPUP` sets each item's state from it, and the match controls and buttons take their state from it, so no surface grows its own idea of a command. Every surface calls the same `MainWindow` method. A command chosen from a menu with its own loop runs after the menu returns, and the handler asks again whether it is enabled (`T11`).
10. **The selection is the files of one moment.** The daemon keeps no result set, so a position names whichever file is there now, and a selection read again later can name other files. So the selection is a set of files built at one moment, and every action reads it (see "The selection"). A command acts on the selection and the focused row of the moment the person gives it: while it waits for them, the list refuses the person's changes of both. It is never built from rows of two moments, such as cached rows and rows fetched later, because an insert between them would list one file twice and miss another.
11. **A panic ends the process after it is reported.** A panic cannot unwind out of a window procedure (`extern "system"`), and the release profile unwinds. The panic hook writes the message to `ui-error.log` in the settings folder, shows a message box with no owner window from a new thread, waits for it, and aborts. The new thread keeps the UI thread from dispatching a message while its state is half changed, and the box has no owner because disabling an owner would wait for the UI thread, which waits for the box. Every request thread has the same hook, so a dead request never leaves a window that waits forever.
12. **The model holds facts, never display text.** A text that was built and stored earlier stays in the language it was built in. So the model and the controls' state hold facts, such as counts, phases, typed failures and parse errors, and every caption is a function of those facts and the current `Strings`. `core::captions::WindowCaptions::new` calls every such function, and `MainWindow::apply_text` sets its result: at creation, after a language switch and after a change to the Windows regional format. `layout::CaptionWidths` measures the same value, so the layout sizes what is shown, and a handler that updates one caption after a reply calls the same function. A catalogue key is written whole, as a literal, so a test finds every key the code uses in `en.json`. The list's cells are formatted when Windows asks for them, so a redraw updates them.
13. **A wake opens no dialog until everything it drained has applied.** A dialog or a message box runs its own message loop, which dispatches the next wakes, so a dialog opened in the middle of a drain lets newer replies and disk events apply before the older ones that the drain still holds. A panel could then show a file again after a newer event said it is gone. So a dialog that a reply, a panel's disk event or a file operation starts is queued as a `ModalStep` and runs from `Message::Deferred`, after the current message returns. The steps run one at a time, so no dialog opens over another, except the questions and messages of a command given in Settings, which open over Settings. A step that acts checks first that it still applies: the setup question that the fix still waits for, the first result while the list still shows the search that `Enter` waited for, and a file operation's question or report as `core::operations` decides. A message box that only reports, such as a failed export, shows as it is. Exit clears the steps that wait, so none runs against the destroyed window.
14. **Move waits and large passes off the window thread.** Disk, network,
    service and process work, and passes above the inline size, use the work
    owner. Native control messages remain on their owning thread.
15. **UI work shares one policy owner.** `core::work` decides admission and
    lifetime, `win::work` executes, and `app::work` routes typed purposes and
    results. Queue retains engine workers, device scheduling and recovery.
16. **Model changes use one update path.** A handler applies its `Accepted`
    through the three phases in "Shared code". Native interaction belongs to
    its control owner; user dialogs keep their existing scoped lifetimes.
17. **Model state by its rules.** Independent facts use booleans; mutually
    exclusive states use enums carrying their data. Constrained transitions
    belong in one transition function. A trait earns its place where behavior
    actually varies. Change a representation that permits impossible states
    rather than spreading agreement checks among callers.
18. **Each fact has one owner.** Cross-area readers consult that owner.
    Core area types exist for private facts or rules; shared facts stay in Model.
19. **Skip unchanged native sets.** Use cheap native readback or an established
    change. Keep only unreadable control properties beside the control; a
    second caption or interaction model is not a setter optimization.
20. **Main-window timer IDs use `Timer`.** One mapping joins its variants to
    native IDs; handlers do not invent another numeric identity.
21. **Tests pin lasting caller-visible behavior.** Use representative cases
    and the boundaries that fail differently, with literal predicted outcomes.
    Pure transitions and invariants need no window. Resolve uncertain native
    behavior with a bounded check; use the After install list for environment
    and visual checks rather than adding a display-only regression suite.

Every text a person sees is a key in `en.json`: no English is written in the code or in the `.rc` file, which holds the templates with control IDs and empty captions. `resources/ids.h` is the one source of the resource and control IDs, the main window's included; the `.rc` file includes it, and `build.rs` turns it into `core::ids`. `build.rs` refuses two controls with one ID, a control with ID 1 or 2, which a dialog sends as `IDOK` and `IDCANCEL`, and a dialog that the script does not define, which `rc.exe` and rustc would both accept.

### Shared code

The window builds its own `SearchRequest` in `core::query`, not through `build_search`, because `build_search` reads the command line's `EsPlan`, parses one query string and asks for rows from offset 0, while the window combines several parses and asks for rows at any offset. Every rule that both need has one owner, which both call:

| Rule | Owner |
| --- | --- |
| Query syntax and its errors | `gozler_core::query::parse`, for the typed text and for each filter's text. The window parses with no working folder, so a relative path is the parser's `RelativePath` error, which asks for the full path. `QueryError::Malformed` carries a typed reason, so the window says in every language what is wrong; its `Display` writes `gozler`'s English. |
| The `-r` and `-parent` tests and the scope `-parent` sets | `gozler_core::escompat::request` |
| How a name term matches | `ParseOptions::term_match`, which the window sets from its match mode, as `-ww` sets whole words |
| The matched part of a name or path | `gozler-core`'s matching, which returns the ranges; the window asks only for the visible rows and draws them bold with `NM_CUSTOMDRAW` |
| `dm:`, `dc:` and `rc:` resolution | `gozler_core::query::dates`, with the local clock and time zone |
| The size words' ranges | one table in `gozler-core` that the parser and the filter pane both read |
| A folder's size | `gozlerd`'s index (see "Sizes and dates") |
| Help > Search syntax | `gozler_core::escompat::search_syntax`, from the tables that `gozler --help` reads |
| Whether a volume's results are complete | `VolumePhase::is_complete` |
| The owner check, the version handshake, the service's state, and the check that a scope folder exists | `gozler-client`. The UI work owner checks Location in the background when it changes and on F5. Searches use its last observation, so typing never reads the folder. `core` parses settings and builds changed-key intent; `app::work` reads the file before the window exists and writes it on its persistence worker. |
| Results pages, and CSV, TSV and TXT output with its date format | `gozler_core::proto` and `gozler_core::output` |

`gozler-client`'s error keeps every distinction that `gozler-cli`'s exit codes need. The window collapses them into the failures of "Daemon failures", and shows `Communication` as a lost connection, because both mean that the pipe failed after the service was found.

Each window feature owns its controls, native interaction state and event
handling. MainWindow coordinates routing, layout, focus, lifetime and commands
that cross features. Shared facts have one Model owner; a feature gets private
core state only for facts or rules it owns. Inspector retains semantic displayed
facts in core and its native icon beside the control; captions remain derived.
Panel's row owner hides storage and ordering behind row operations, while Panel
owns navigation and acceptance. Work's typed groups own task execution and input
coalescing, not accepted presentation facts: Model accepts Location observations
for its current path, and Settings retains labels for its current volume prefixes.

Model transitions return `Accepted { touched, effects }`. MainWindow first
applies structural effects, refreshes only touched areas, then delivers the
remaining ordered actions: requests, focus, timers and dialogs. After every
transition, also an empty one, it compares the model with what it saw last and
starts or stops the status, live refresh, age and save timers, so no transition
asks for them. A nested native
update supersedes older presentation; one Deferred wake repairs interrupted
areas and revalidates pending work against its existing intent identity.
Accepted file commands are consumed once. Repair replies carry the same
generation as their accepted work, so a cancelled repair cannot advance its
replacement before that replacement's worker starts. Viewer transfers saved
state explicitly; refresh does not copy it into Model. Settings keeps its draft,
Viewer its document, and synchronization its preview and explicit commit within
their existing scopes; transfers remain shared inspector content.

The UI work owner (`core::work`, `win::work`, `app::work`) admits one executing
task and one pending replacement per purpose, or per purpose and location
where window rule 5 says so. Cancellation retains the executing
slot until the native call actually returns. Location checks and the fresh Use
local binary check use this owner. Settings opens after its background registry
read; reads and sign-in writes are serialized. Apply acknowledges choices after
shortcut preflight, and a registry answer updates only its submitted field,
preserving newer edits. Include starts after that answer and any failure dialog.
An accepted registry write can finish after the UI closes. Settings reads volume
labels in the background by mount prefix, including before first show, and uses
cached answers on refresh. Its timer does not cancel an unchanged active label
read. About's repository link, Open Services and each list/action retain their
own shell STA and message pump between invocations; returning from URI activation or Properties
is not its lifetime boundary. Panel Enter follows the same route. Accepted open
commands stay with their invocation. Setup has a protected slot and unwinds
modal loops only after activation succeeds; it never waits for the installer.
These calls pass no main HWND to their worker. Queue retains execution and
recovery. Results carry task identities, and a deferred action rechecks its
identity before it runs. Persistence finishes its executing write and combines
pending changed keys, including removals and a value changed back to its prior
value. These paths close delivery before HWND destruction and never join their
workers on the window thread. The file-operation engine retains its own
workers, device scheduling, operation cancellation and recovery; the UI owner
serializes commands through that engine's interface and observes its answers.

Native dialog, Viewer and File operations page creation failures submit diagnostics to
Work instead of opening ui-error.log on UI. One worker serializes the append
requests; pending batches concatenate in constant time. Closing transfers their
completion off UI independently of essential persistence. These diagnostics are
best effort and never keep the window or essential writes waiting.

Work also owns the window watchdog and its dedicated UI-thread heartbeat HWND.
Its worker samples native top-level visibility every 100 ms, including system
dialogs and tray menus while the main window is hidden or minimized. With no
visible, non-minimized window it resets the pending interval. An unanswered
SendNotifyMessage heartbeat reports after 200 ms and then once per second.
Window and dialog trampolines retain a nested numeric message/control-ID context;
the worker copies it under a short lock before querying cycles. A debug build
also appends the stall to ui-slow.log beside ui.json; a release build and the
tests write no log, and the heartbeat and stall detection run the same. Each append locks the
file across processes, and a file that outgrows 128 KB is trimmed to its newest
64 KB under that lock, so separate windows preserve each other's records and
the file is rewritten once per 64 KB of new records. Logs contain no window text, paths or
queries; elapsed wall time and raw CPU cycles remain separate. Closing Work
stops the monitor and closes endpoint delivery before destroying its HWND,
without joining on UI. Sent-message acknowledgment is a diagnostic observation,
not proof that every posted input can run during a cross-thread native wait.

CPU passes use the same work owner with a callback that receives no blocking
capability. `core::work::pass` runs at most 1,000 source items inline and defers a
larger input; its answer follows the same task identity and delivery rules.
Superseded shell/clipboard payloads and replaced taken-path snapshots use this
boundary for disposal, coalescing ownership without walking their contents on
UI. Cached result chunks are immutable shared rows built by their producer;
selection replies partition their selected and cached rows before delivery.
Replacing or rejecting a large cache transfers its disposal to that owner,
including a search panel's nested caches when it changes views. Selected files and
positions also share backing. The common pass materializes cached selections,
filters gone/taken entries and calculates a search panel's selected bytes.
Commands remain unavailable during filtering; native highlights stay until an
accepted answer determines which rows to clear. Selection identity and exact
Taken/kept snapshots guard acceptance. Each list calculates its kept operations
from the fetched-row evidence captured at each completion, even if scrolling
evicts those rows meanwhile. It accepts the previous kept set before dispatching
the next batch, and Queue release waits for all pending lists. An operation
receipt leaves any required selection filtering pending; ordinary filter
acceptance dispatches its effects, including folder-size requests. Receipt
delivery and Queue release continue in bounded slices
through one coalesced native timer per owning window, so a chain of posted
continuations cannot outrank input and painting.
Native deselection also waits for that bookkeeping; conservative hidden rows
used for painting never clear highlights while their status is unresolved.
Inspector/status totals are calculated with the accepted selection and read
directly on refresh, with no second pass over its files.

Task timing follows the last answer or progress, not only its start. An awaited
read becomes visibly slow and offers Cancel where cancellation is safe;
background status, labels and hover observations expire silently and clear only
their matching interest. Expiry does not free an executing native slot or throw
away an accepted write. Search and folder cancellation preserve accepted rows;
a late reply cannot replace a newer navigation. A waiting Settings request and
its Cancel share the same current-page choice, and auxiliary work cannot replace
the status of a running repair or accepted operation.

The model owns whether this is the first window; it alone is eligible for file
operations. Command availability also reads whether its actual queue has been
adopted after recovery, so eligibility never admits commands before the engine
is ready. Search owns its own list, debounce and Enter-on-answer facts; the
panels' search lists do not inherit those Search-only rules. Timer IDs have one
typed mapping, and repeated column-drag notices post only one deferred read.

Copy captures the shared selected rows, of Search or of a panel. Its existing native task serializes
and allocates the clipboard data before publishing it, so both preparation and
publication leave UI. Busy retries keep that exact prepared block. The command
captures the clipboard sequence before encoding, so another program's newer
copy is protected even while preparation runs.

Copy in a text box, which is the search box, a panel's path box or search box, an inspector value, the service report and a compare window's boxes, reads the selected text on the window's thread and publishes it through the same task, so the clipboard has one publication owner. Only the box's own right-click menu copies natively. A compare window has its own task and timer for the retries, because it can run without the main window.

### Requests

The UI thread never waits for the pipe (window rules 3 to 5).

- **At start** the window asks for status beside the first search, because only a status reply names the volumes, which the Location list, the status bar's right group and the decision to poll need.
- **The status poll.** The window asks for status every 2 seconds while `Model::polls_status` says so: the service is not running, runs but does not answer yet, or the connection was lost; a volume in scope is bootstrapping or rescanning; Settings shows its Index, Service or Visibility page; or the status bar's memory group is on screen (see "Status bar"), whatever the failure; a refused request and a failed owner check still keep their message, because a status reply never runs their search again. One timer serves every reason. An offline or failed volume is not polled, because waiting does not complete it. When a status reply shows that the daemon answers again, or that every volume in scope is complete, the search runs again (`T4`).
- **A results page** carries only the combined flags `volumes_incomplete`, `metadata_pending` and `writes_partial`. When a page sets a flag that the latest status does not explain, the model asks for status once. The list decides once why its rows left matches out, and keeps that cause until the next search (`results::Incomplete`, `Model::explain_incomplete`). It decides only when it knows the volumes the search reaches; with folder links, that is after the mark has resolved the search's scope. A status that names a volume in scope not ready gives that cause. Only a status that arrived after the rows can say that every volume in scope is ready, so that the search stopped at its time limit or a volume's index changed during it, because an older status can predate a volume that began indexing since. Rows that the status at hand cannot explain ask for a new status when they arrive, when a refresh shows them, and when the mark resolves their scope, and the status bar says nothing about them until it answers. A later status that says a volume became ready never makes rows that missed it claim the time limit while the search runs again (`T4`).
- **A refused request and a failed owner check** start no poll and stay on screen until the person changes the search, because the same request would fail the same way. A daemon older than the window is polled, because the setup that replaces it ends the failure without a change to the search.
- **A failure means something different for each purpose.** A `Results` failure shows its message in the list. A `Status` failure updates whether the daemon answers and replaces a failure that the list shows for another reason, so the list never offers the fix for a state the service has left; while a search is in flight, its own reply shows instead, and a `Status` failure that leaves the rows shows in the status bar's right group (`T10`). A `Selection` failure is the service failing while rows are shown, so it shows as a `Results` failure does and clears the selection (`T3`); a selection left unread would keep its commands disabled with nothing to say why. An `Export` failure is the export's message box and leaves the list alone.
- **Exit** closes delivery and cancels request interest without joining on the UI thread (window rule 5). A stopped export's partial-file cleanup finishes off UI, independently of essential settings and recovery writes, so a slow export file cannot delay those writes.

### Rows on demand

A search asks for the first chunk of `CHUNK_ROWS` rows (16,384) in the chosen sort; at offset 0 with a limit, the daemon selects the top rows instead of sorting every match. The reply carries the total, and the list's item count is the total. When the list needs rows that are not cached (`LVN_ODCACHEHINT`, or a jump with the scroll bar or `End`), the window asks for their chunk, and those rows show empty cells until it arrives. A chunk past the first comes from the list's result snapshot (see "Result snapshots"): the first request for one makes it, naming the list's earlier one as the one it replaces, and from then on every chunk and every selection read reads it by its id, the first chunk too. A search makes none on its own, because search as you type searches 150 ms after each keystroke and a result snapshot sorts every match; most searches never scroll. When the result snapshot arrives, the cached chunks are dropped, except those whose rows the same reply read again, because they are of an earlier moment than its rows (window rule 10), and the list draws its rows again. A row whose file is gone shows "No longer exists" in Name, with no icon and no other value, and the selection leaves it out. A sort change sorts the list's result snapshot again, with no search. When the service no longer keeps the result snapshot, the list searches again, as `F5` does. At most one chunk request is in flight; when it arrives, the window asks again for what the rows visible now still lack, so fast scrolling never queues a request for every chunk it passed. A request whose chunk has left the view, as after a jump with the scroll bar, is replaced by one for the rows in view, so the jump never waits for the rows it left. The request that makes the result snapshot stays in flight instead, because a replacement would sort every match again: a fast drag of the thumb would start one sort for each step, and the rows where it stopped would wait for all of them, since gozlerd stops the work of a client that left only at its next check, and a sort already running goes on to its end. When its first page names the result snapshot, the rows in view are read from it. A chunk's first page shows as soon as it arrives, and the whole chunk replaces it, so a `Selection` reply does not replace a first page's rows (see "The selection"). Every reply carries the total, and a changed total sets the count again. The cache keeps at most 32,768 rows in whole chunks and drops the chunk used least recently, so memory stays the same for any number of matches.

Every search scans every match before it sorts, about 0.3 seconds for the empty search over 2 million entries on the owner's machine. The scan dominates, so a large chunk costs the daemon little more and halves the waits on a long scroll. Each volume holds its index lock twice to answer a request, so the journal waits for neither the folder ranks nor the sort. The first hold scans the matches. It keys each match as it finds it, except for a sort by path or extension: their keys rank a match among the others, so they are set after the scan, and a sort by path copies each match's folder. A limited page sorted by name, size, a date, writes or Written keeps a record only for a match that can be among its first `offset + limit` rows. It keeps up to twice that many records. When they are full, it selects the first `offset + limit`, keeps them and every record with the same keys as the last of them, and from then on keeps no match whose keys sort after those. From the first match it leaves out, it marks the slot of every match in a bit set, one bit for each slot of the index. The marked slots count every match and give its sums in one pass, so a match that is left out costs no record, no sort and no later test. Until a match is left out, the records are every match, and the sums look up only the folders among them, so a search with few matches, or with no limit, allocates no bit set: the 262 KB for 2 million slots cost about 0.1 million cycles, more than the rest of a search that finds nothing. A totals search keeps no record and keys no match: it marks each match's slot. The empty search sorted by name marks no slot, because every live entry but the root and lost+found matches (see "Search"): the second hold counts the live entries less those two and less each entry made since the first hold, in a slot that a new entry took over or in one the index added. Without the lock, a sort by path ranks the copied folders, and the records are sorted, or, for a limited page, the first `offset + limit` are selected and only they are sorted. The second hold orders the runs of equal keys, and the first `offset + limit` records become the volume's rows: each row is the entry index and the file ID at the index's width. On NTFS a row takes 16 bytes, the size of a record, so the rows are made in place; on ReFS it takes 24, so the rows take a second list. The second hold also leaves out each match whose entry was removed since the first, or whose slot a new entry took over since, which the index's note of the latest 65,536 slots it reused tells. A removed entry is in the index's note of the latest 65,536 changed slots, so the second hold tests only the reused and changed slots against the marked slots, and tests no match when nothing changed. Past the note of changed slots, it tests every match. The note covers the changes the journal applies between the two holds, which last 0.6 s at most for 5.6 million matches, so it keeps a burst of deletes and creates, such as `npm install` over an old `node_modules`, of up to about 100,000 reuses a second, for 256 KB on a volume that reuses that many slots. Past the note, or when a rebuild or `optimize_storage` replaced the index's entries, the volume sends no rows, and the reply says its results are incomplete.

Each page then reads its rows from the indexes while the request holds the read locks of the volumes it reads: each volume with rows left, or, for volumes whose paths follow each other, only the one whose turn it is, so a page never waits behind a writer of a volume it does not read. It takes them in `VolumeSet` order and releases them before it sends the page, so the pipe and a slow client never hold a lock. `query::ResultRows` in `gozler-core` runs every step of the search: the holds above, the row checks, the folder copies and the merge. It takes each volume's lock through `query::IndexedVolume`, in the order the volumes are given; the daemon gives them in `VolumeSet` order, decodes the request and sends the pages. It checks each row as "Index coherence" says, merges the volumes as "Result order" says, and skips the first `offset` rows. A skipped row counts against the page's 4,096 rows like a sent one, so a far offset is skipped a page at a time, and such a page goes out with no rows. The page builder copies each folder a page needs once for the reply, keyed by its slot and checked by its file ID on every use, because a folder whose slot another folder took over must never give a row its path. A folder keeps the name and the parent of the first page that sent it, so the later rows of a folder moved during the reply print its old path. A folder found to have no full path is looked up again on the next page, because the journal can give it one, as when it names the parent of a folder under lost+found.

A chunk comes back short when rows are left out. On one volume, that takes a change, such as a delete, in the moment between the chunk's sort and its pages. Over several volumes, the chunk also ends where a volume runs out of rows while its limit cut off later matches, because that volume's next match is unknown, and sending another volume's later row first would skip it and show that row again in the next chunk. The window caches a chunk by its start, so a short chunk shows its missing rows empty until the next search.

For 5.6 million entries in a tree that copied into itself 190 folders deep, a full export by name holds the lock for 0.13 s, then 0.06 s, then at most 0.04 s for each page, and peaks at 183 MB above the index; by path, 0.41 s, then 0.04 s, then at most 0.04 s a page, also 183 MB. The first page by path holds it for 0.50 s and then 0.03 s, and peaks at 179 MB, most of it the records reserved for every match and the copied folders of the path sort. `End` in a list of 3 million entries makes the result snapshot, which sorts about 3 million records on each volume once; every later chunk then costs only its own rows.

### Main window

| Area | Control |
| --- | --- |
| Top | the menu bar, then a strip with the search box, a toolbar with its Clear button and the Match case and Match path toggles, and the Match: list |
| Left | the filter pane |
| Center | the results list: a list view in report and virtual mode |
| Bottom | the inspector pane, under a splitter that the person drags |
| Bottom edge | the status bar, with three groups, and the memory group while Settings > General turns it on |

The window is per-monitor DPI aware (manifest `PerMonitorV2`). It opens at its saved placement, and a placement that no monitor shows any more opens on the nearest monitor. Its minimum size is the smallest at which every control fits, the filter pane aside, which scrolls. Its title is the typed search and the program's name, "report – Gozler", as Windows titles a document window, or "Gozler" alone while the search is empty.

### Look

The window is made of plain Windows controls, with only the tweaks that cost one call or a few lines, so Windows keeps each control's keyboard behavior, focus, accessibility and high contrast.

Virtual list views expose only visible items during an accessibility tree walk.
`win::controls::list_view::accessibility` hosts Windows' visible-item list proxy
as a server-side provider and delegates properties and control patterns to it.
This bounds UI Automation's bulk traversal, which otherwise enumerates every
offscreen cell on the window thread (issue #158). Native control patterns,
including access to selected offscreen rows, remain available. Provider callbacks stay on the
control's thread, and retained providers stop accessing a destroyed control.
Windows does not document which of its list proxies walks only visible items,
so when that proxy is not found, the list keeps Windows' own provider and
still opens.

- The list keeps Windows' default list style, and its selected rows are light blue as in File Explorer, without a border (see "Selecting entries"). The "Explorer" visual style is not set, because it draws a border around each selected row, which doubles between adjacent rows (**Owner decision**). `LVS_EX_DOUBLEBUFFER`, `LVS_EX_FULLROWSELECT` and `LVS_EX_HEADERDRAGDROP` give no flicker, whole-row selection and column reorder.
- The font is the message font from `SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS)`, with one larger semibold font for the inspector's heading.
- `WM_CTLCOLORSTATIC` returns the window color, so labels and check boxes have no gray dialog background. Every color comes from `win::gdi::system_color`, which gives `GetSysColor` in light mode and in high contrast, and `win::dark`'s palette in dark mode, so high contrast works.
- One-pixel dividers separate the panes instead of 3D edges. Each is an empty static control that `WM_CTLCOLORSTATIC` fills with the 3D light color, so the window paints no divider itself. The search row's toolbar parts it into three groups with its own separators: the search box with Clear, Match case and Match path, and Match: with its list.
- **Icon buttons are toolbars** (`win::toolbar`): the search row's Clear, Match case and Match path, Show filters, the filter pane's Clear and Hide filters, the inspector's copy icons and Hide inspector, and the status bar's Show inspector. Windows draws their hover, pressed, checked and disabled looks and their separators in every theme, and a flat toolbar lets its parent's background show through. A toolbar button is not a window, so it takes no focus and is never a Tab stop, each button's text is its accessible name, and its tooltip comes from `TBN_GETINFOTIP`. `Layout::compute` takes each toolbar's width from `TB_GETIDEALSIZE`, which the window measures after it sets the toolbar's font, texts and images.
- **Icons come from Windows' own icon font:** Segoe Fluent Icons on Windows 11, or Segoe MDL2 Assets on Windows 10, which lacks it, so Gozler ships no images and every icon follows the text colour, the DPI and high contrast. Code names each icon (`core::glyph::Glyph`), by Microsoft's name for it in `docs/segoe-icons.tsv`, such as `Glyph::Copy` or `Glyph::Settings`, and its code point appears only there; only icons that Windows 10's font also has are used; a test checks that both fonts draw every one, and an icon the font on the machine lacks draws nothing, never a box. Which icon a command, a Kind, a Settings page or group has is a fact beside its caption in `core`. `core::layout::icon` holds their sizes: an icon beside one line of text is as tall as the text, 12 px at 100 % (**Owner ruling**, 2026-12-22: a larger icon does not look good beside Win32's text), and an icon without text is Windows' small icon, 16 px. `win::gdi` draws them all, in the system text colour, gray when disabled: before the label of the common commands in the menus and the row's context menu (Open, Open file location, Explore, Properties, Export results…, Settings…, Exit, the copy commands, Select all, Find, Search in this folder, Refresh, Search syntax, About, Show Search and Show Commander), in the column of the check marks, because no item has both; before the caption of every push button, in the main window and in the dialogs, except each Clear, which then shows only its icon, by the catalogue key of its caption (`core::captions::button_glyph`), such as a check mark on OK and an arrow turning back on Reset, through the button's own image list, which makes the shared button widths an icon wider, directly before the word, the two centred in the button as one group, which the button keeps centred itself when its size, caption or font changes (`Button::set_icon`), and a button that asks for administrator permission shows the font's outline shield (`Glyph::Shield`) there instead, also while Show icons is off, because it says that Windows will ask (**Owner decision**, 2026-12-22: not Windows' own shield in blue and yellow); before the caption of each key bar button, the icon of the command it runs, the same as in the menus, so one action has one icon; on each toolbar button that has one, through the toolbar's normal and disabled image lists; on the File operations page's buttons, icon and text when Show icons is on and text alone when off; before each item of the Kind list and the Settings page list, through each list view's image list; before a state in the tables of Settings and Unlock, through the list's image list; before the files and the folders of the status bar's totals; and in the memory group, a processor chip (`Component`) before the service's figure and a window (`Favicon`) before the app's, the nearest that both fonts have to TinyTorrent2's CPU and window icons. Each icon is drawn once at four times its size and averaged down, because GDI's own smoothing draws diagonal strokes much lighter than upright ones, and the image is kept, so a repaint only copies it. Field labels, check boxes and option buttons have none, because an icon there adds nothing the word does not say. Settings > General's Show icons turns every icon beside a text off (see "The General page"); `win::gdi` alone decides from it whether an icon draws, and the layout reads it for the button widths.
- **Spacing** (**Owner decision**, 2026-12-22): 12 px margins at the window's edges, 8 px between related controls and 14 px between groups, at 96 DPI. A push button is 26 px tall, which is Windows' own height, 14 dialog units in the window's font, so the main window, Commander, the File operations page and Compare have the dialogs' margins and buttons. A button beside a text box, such as Browse…, is as tall as the box, 23 px, because Windows sizes a drop-down list from the font and the row keeps one height. They are named constants in `core::layout`, each named for what it is and not for where it is used, so the same thing has the same size in every window.
- **Nothing moves by itself.** Only the window's size, the DPI, the panes shown, the splitter and the language move a control; a count, a path, a message or a state never does. In the status bar, the left group and the entries of the middle group take the width of their text and hold it, so a number that changes does not move what stands after it (see "Held width"), and a text longer than its room ends in an ellipsis. The memory group has a fixed width, and each of its figures a fixed place, sized for every form of a size in MB and GB, so a figure that changes moves neither the next figure nor the right group.
- **What Gozler paints itself has round corners** of 4 px at 96 DPI, as Windows 11 rounds its buttons (**Owner decision**, 2026-12-31): the drive cards, the fill and the focus outline of a row, and the lit item of the dark menu bar (`win::gdi::round_corners`), beside the About window. Buttons, lists and tabs are drawn by Windows and keep their shape. High contrast has no fill of Gozler's own, so it has none of these.
- **Painting.** Windows draws every control of the main window; layout and refresh use native clipping, and one owner, `win::present`, decides when the pixels appear. Each message to a window procedure of the window's thread is an update, which includes the messages that its handler sends (`core::present`). A change only marks the windows it changes, and when the outermost update ends, the presenter paints the marked windows of every window of the thread in one pass (see "Painting"). A modal loop ends the update that is open when it starts, each message inside the loop is an update of its own, and what the handler changes after the loop is a new one. An update that posts `DEFERRED` (`Hwnd::post_deferred`) ends with that message. A native setter that paints its control inside the message runs inside `win::present::mark_after`, which turns drawing off on that one control and marks it, and the test `win::painting` keeps such setters in their `win` wrappers. In a debug build, each update that marked a window is logged to `ui-frames.log` beside `ui-slow.log`, by the watchdog's thread; a release build writes neither file. The layout owner combines geometry and visibility for direct children in one `DeferWindowPos` batch (`MainWindow::layout`, `win::place_children`), skipping unchanged rectangles and visibility while retaining visibility-only changes; a shrinking list fits its columns to the planned smaller width before the move, while a growing list moves before its columns grow. Changed children repaint their new rectangles instead of copying old client pixels (`SWP_NOCOPYBITS`), including when the batch falls back to individual moves. Feature owners prepare the list messages, panel rows and inspector fields for that same batch; their standalone refreshes reuse those rules. Children of another window, such as the filter pane and the File operations page, use their own parent's batch. The page has the texts of its first sheet before it shows, and lays out its children through the existing size notification, without holding a model borrow across native callbacks. Every control the windows create in code has `WS_CLIPSIBLINGS` (`win::controls::child`, `win::pane::create`, `win::window::create_child_window`), because without it a control moved first draws into a sibling's old area, and the sibling's own move copies those pixels as its own: a clipped copy of a neighbour's text that stays until something repaints the control. Where such controls overlap on purpose, the one created first lies above, as the list's message lies above the list. The status bar erases and draws a part for every `SB_SETTEXT`, also an unchanged one, and the whole bar for every `WM_SIZE`, so a part's text, icon and edges are set only when they change (`win::controls::StatusBar`), and the main window sends the bar `WM_SIZE` only when its client size changed or after measuring. The main window has `WS_CLIPCHILDREN`; the batch places with `SWP_NOREDRAW` and marks each moved, resized or shown child with its frame and its children, and the place that a child leaves in its parent, without a whole-window invalidation after layout. Besides `mark_after`, `WM_SETREDRAW` is turned off only by `present::hold_after`, which a list's column changes and a tree's item changes run through (see "Painting"); a list takes each column width by drawing every row it shows, twice when its horizontal scroll bar comes and goes, so a panel's list draws once after all its new widths, and not at all when none changed. A hidden window is not touched, because `WM_SETREDRAW` TRUE would make it visible. A menu bar whose titles stay the same at the same DPI, such as on a switch between Search and Commander mode, gets only new menus and is not drawn again (`win::menu::replace_menu_bar`). `WS_EX_COMPOSITED` is not used. Gozler paints only what the test `win::painting` allows: the Viewer's text area, Search's cells with matches in bold, the fill and focus outline of the lists' rows, the presenter's cover, the menu bar and the lists' column lines while the window is dark, and, while it is dark on a Windows without the `DarkMode_DarkTheme` visual style, the status bar and the text of check boxes, option buttons and group boxes.
- **Text fits.** A control that the window places in code takes its width from its measured caption, so a longer translation widens it instead of clipping it. Dialog templates leave room for twice the English length on captions of up to 12 characters and 50 % more on longer ones.
- **Push buttons share one width,** in each dialog, and in each group of the main window's: the inspector's Explore, Open location, Open and Copy path; the list message's buttons; and the status bar's Cancel alone. The width is 50 DLU in a dialog and 75 px at 96 DPI in the window, as Windows sizes OK and Cancel, or the widest caption among them in the current language when one does not fit. A group in the window shares its width only within itself, because one width for the whole window let the longest caption, such as Search everywhere, widen every button. Choose folder… spans the filter pane instead. Every Clear shares no width. The search row's and the filter pane's are toolbar buttons, which show their icon while icons show and the word Clear while they are hidden. Settings' search and the Keyboard page's are push buttons (`layout::clear_width`): while icons show, a square button with only its icon, as tall as the box beside it, and while they are hidden, as wide as its caption, Clear. Each Clear's caption stays its name for screen readers and its access key, and its tooltip says "Clear", or "Clear all filters." in the filter pane. The widest counts the captions a button shows later, such as every fix's. A dialog's buttons are sized when it opens, its pages' included (`layout::sized_buttons`), and a status bar's Cancel takes the same width, and the window's by its layout (`layout::ButtonWidths`). A row of buttons keeps its right edge and its gaps, and the control to its left, such as an edit box, shrinks to keep its gap; a row at the left margin, such as the Index page's Rebuild all, keeps its left edge. Short captions keep the width small: a button's caption is one word, or two (`AGENTS.md`), and a tooltip says what it does when the caption cannot, as on the inspector's Open location and Explore and each Settings page's Reset.

### Painting

"Look" says what Windows draws; this section says when `win::present` lets the pixels appear, in every window of the window's thread: the main window, the Viewers and the dialogs. The screen shows the window's surface at every frame, and each control paints into that surface on its own, so a pass of several controls that takes longer than a frame shows the window in pieces. A mode switch's controls paint for about 38 ms at the median, almost all of it inside comctl32 (#154).

- **When a pass runs.** When the outermost update ends, the presenter asks `GetQueueStatus(QS_PAINT)` whether a window waits to paint, and finds, inside each top-level window of the thread on screen (`EnumThreadWindows`), the windows with an update region (`GetUpdateRect`). It paints them with one `RedrawWindow(RDW_UPDATENOW | RDW_ALLCHILDREN)` for each top-level window that has one, when the pass is due: nothing waits in the queue (`QS_INPUT`, `QS_POSTMESSAGE`), the oldest change that no pass has shown is 1/60 s old, the cover went up during the changes, or a `PRESENT` arrived. Otherwise the marks wait, and the presenter posts one `PRESENT`, whose update paints them. Input and posted messages go before `WM_PAINT`, so marks left to `WM_PAINT` waited for seconds behind a stream of search results; under load, keys still go first and the marks of several updates paint in one pass. Messages to a native control, such as the mouse over a list, end no update, so a waiting mark needs `PRESENT`.
- **Where an update ends.** Every post of `DEFERRED` goes through `Hwnd::post_deferred`, so the update that posts it ends in that message, and extends again when its handler posts another; when the post fails, it ends at once. What the deferred work changes, such as the status line's count after a selection, then paints with the rows. A modal loop ends the open update and pushes a level: Gozler's own loops (dialogs, message boxes, the file dialog, popup menus, drag-and-drop) through a guard, and the loops that `DefWindowProc` runs at `WM_ENTERMENULOOP` and `WM_ENTERSIZEMOVE`, unless a popup menu's guard is active. Each message inside the loop is an update of its own, so Settings Apply paints while Settings stays open, and the pop opens a new update for what the handler changes after the loop. A level never outlives the message that runs its loop (`Updates::enter`), so a start and an end that do not pair cannot keep later messages from ending their updates. Only window procedures enter a message (`present::enter`), each once: a subclass of a dialog leaves it to the dialog procedure, and a control's subclass never enters, because native controls run loops of their own with no message at their start or end, such as a list's drag detection or a scroll bar's thumb, and an entered message would keep its update open until the mouse goes up. The one exception is a timer that the subclass set itself, such as the wait before a list fits its columns: that message runs no loop of the control. `WM_DESTROY` of the main window ends the update. A request thread wakes the window with one posted message for each purpose until the window takes it (`OpenWaker::deliver`), because a post for each result kept input and paint waiting.
- **Scrolling and focus.** A list copies its rows on the screen inside a scroll message, even with its drawing off. Repeated partial-page scrolls can corrupt those reused pixels, so `present::scroll_now` releases its drawing hold and invalidates the client before scrolling, without erasing the background. It paints the list at once afterwards. `ensure_visible` sends nothing when the row is already in view. `Hwnd::focus` marks the control that loses the focus and the one that gets it, because a button paints its focus cue inside the message; a list marks only its focused and selected rows.
- **The cover.** A pass that paints two or more of the main window's windows runs under the cover, a copy of the old picture. A child window cannot hold it: a transparent child paints after its siblings, a hidden container's children paint one by one when it shows, and only a top-level window can be cloaked. So the cover is a top-level static control (`SS_BITMAP`) that the main window owns, hidden and cloaked between passes, with DWM transitions and Windows 11's corner rounding off. For a pass it:
  1. copies the client and the menu bar above it from the main window's window DC (`GetWindowDC`, `BitBlt`), which still holds the old picture, because every change only marked. The menu bar is part of the frame, but it paints into the same surface, and a Dark mode flip redraws it about 80 ms before the client;
  2. takes that shape, less each shown scroll bar out to its control's outer edge, with the main window's rounded bottom corners. Windows 11 draws a scroll bar's track above the window's surface, so the copy has none, and the real scroll bars show through. A copy from the screen DC had no track either, and `PrintWindow` with `PW_RENDERFULLCONTENT` took 90 to 112 ms;
  3. goes directly above the main window, in the main window's band, so a dialog or another program's window above Gozler stays above, and "always on top" is kept;
  4. paints while cloaked and then uncloaks; the windows paint under it, then `GdiFlush`, and it is cloaked and hidden again.

  No `DwmFlush` waits before the cloak: the changes lie under the opaque cover, so a flush waited until something else on the screen changed, up to most of a second. The pass goes without the cover when it paints less than a quarter of the client, when it is the first, and until a pass has painted the client since its size last changed, because the surface holds no whole picture before that, also when the size returns to the painted one, as after a minimize. During a drag of the window's border, input keeps passes waiting, so an update can come after a resize before any pass; a cover that copied that surface showed its own grey ground for one to three frames. A layout batch raises the cover before it moves controls (`present::cover_now`), because combo boxes inside `EndDeferWindowPos`, list headers and `SetFocus` paint before the update ends, and a cover raised at the end copied that half-built picture. Dark mode raises it before it changes anything (`dark::show`), because handlers of the messages it sends paint before the update ends, and the frame it changes waits for the pass (`SWP_NOREDRAW`), so the menu bar and the client switch in one pass. DWM draws the title bar outside the window's surface, so no copy can hold it, and it can switch one frame earlier.
- **The other windows.** The Viewer and the dialogs have few controls each, so their pass paints without a cover. The Viewer's text area draws into a buffer (`BeginBufferedPaint`) that is copied to the screen in one step, so a scroll never shows its rows change one by one.
- **The frame log (debug build only).** Each update that marked a window is a line in `ui-frames.log`: its start and end, the thread's cycles, the message that opened it, the windows it marked, the windows that painted during its changes (`early`), the time of the change, the cover and the paint pass, and what the cover did. A bounded channel takes the record without waiting and counts the records dropped while it is full; the watchdog's thread takes them each cycle and appends them every 10 seconds, or once 16 KB gather, and when it stops, capped as `ui-slow.log` is, so the file takes a few hundred writes an hour, below the SSD wear alarm's default limit for one file. A release build and the tests set up no channel and write no record.
- **Drawing off drops marks.** `WM_SETREDRAW` FALSE drops the marks that a control and its children already have, so `mark_after` marks them again afterwards, and a setter that changes one part, such as a status bar part's text, marks only that part (`mark_rect_after`), because marking the whole bar made every part flash.
- **Holding a list or a tree.** A list draws its header and every row it shows for each column change, and a tree draws itself and its scroll bar for each item, so these changes run through `present::hold_after`: the control's drawing goes off at the first change of the update and comes on once when the update ends, and the control repaints whole, so app code makes plain calls and never batches. Drawing off clears `WS_VISIBLE`, so `Hwnd::is_visible` reads a held control as visible, and a placement or a scroll ends the hold first (`present::release`), because it reads or needs the control's own visibility. Outside an update, and on a hidden control, the change runs as `mark_after` does, because nothing would end the hold.
- **The build test.** `win::painting` allows `RDW_UPDATENOW` and `UpdateWindow(` only in the presenter, `WM_SETREDRAW` only in `present::set_drawing`, and each setter that paints at once only in the `win` wrapper that runs it through `mark_after`. A native message found to paint at once joins that list.
- **Known gaps.** Windows resizes the frame inside `SetWindowPos`, before `WM_SIZE`, so DWM can show the new frame with the old client for a frame. A list handles its scroll itself, so a frame can show the new scroll bar with the old rows.

These mechanisms were recorded and rejected; reuse the evidence instead of measuring them again:
- Raising the cover for every list scroll: the owner observed 2–3 frames per second while holding Page Down in `C:\Windows\WinSxS`.
- Whole-window `WS_EX_COMPOSITED`: about five times the UI cycles, a Commander mode resize over 200 ms, and a toolbar that still painted in pieces ([the native buffering evaluation](research/native-window-buffering.md)). Turning it on for one update is a narrower form with the same toolbar result.
- Drawing off for a mode switch's whole update, then one `RDW_UPDATENOW`: Commander to Search still showed the Search list over the panels' rows across about three frames.
- `WM_SETREDRAW` FALSE on the main window around the layout batch or a list's column changes: it clears the top-level window's `WS_VISIBLE`, and Gozler lost "always on top" in the one run with it.
- Without a cover, these still showed pieces: root class redraw, root preserved-region changes, a pending-paint flush, `SWP_NOREDRAW` with restoration, toolbar buffering, a DWM-transition override on the main window, and parent redraw scopes.

### Words

- Labels use sentence-style capitalization, as current Windows does: "Open file location", "Copy path". Where File Explorer has a word for the same act, the window uses it.
- A label is a verb phrase for a command and a noun phrase for a setting, and it names what happens, not how: "Copy name", not "Copy file name to clipboard". A command that opens a dialog ends in "…".
- Every menu item, dialog label and button has an access key, except OK and Cancel, which `Enter` and `Esc` press, as in Windows' own dialogs, and the status bar's Cancel (see "Status bar"), and the icon buttons, the inspector's copy icons, Hide inspector and Show inspector and the filter pane's hide and show icons, which show an icon, not a caption; the Edit menu's Copy name and Copy folder have keys. `IsDialogMessageW` matches an access key only against a window's text, and a toolbar button is not a window, so the message loop first asks each visible toolbar of the main window for the key (`TB_MAPACCELERATOR`) and presses the button that has it, such as Match &case. Each catalogue chooses its own letters, unique within each menu and each dialog. The main window's letters also differ from the menu bar's, so an access key never opens a menu by accident. The six attribute combo boxes share one letter, on the Attributes label, which focuses the first.
- A message says what happened in one sentence, then what to do (see "Feedback"). It never blames the person and never shows a code alone.

### Search box

While the filter pane is hidden, Show filters stands at the row's left margin and the search box starts a gap after it (see "Filter pane"); while the pane shows, the search box starts at the margin. The search box shows the cue banner "Find files and folders" while it is focused and empty (`EM_SETCUEBANNER` with `wParam` TRUE), because the window opens with the box focused. Clear, the first button of the toolbar right of the box, empties it as `Esc` does and is disabled while the box is empty; it has no access key, because `Esc` is its key. Beside it are the match controls, in this order, so the drop-down list ends at the row's right margin:

| Control | Choices | Command line |
| --- | --- | --- |
| Match &case (toolbar toggle) | off by default | `-case` |
| Match &path (toolbar toggle) | on in a new install | `-p` |
| M&atch: (drop-down list) | Start of words (default), Start of name, Anywhere, Whole words, Regular expression | `wordstart:`, `startwith:`, a plain term, `-ww`, `-r` |

- **The match mode is one drop-down list,** because its modes exclude each other: a regular expression reads the whole text as one pattern, so no other mode applies to it, and separate check boxes would allow combinations that mean nothing.
- **Match case and Match path are toggle buttons with their words** (`BTNS_CHECK`), because each is one independent choice, and the toolbar shows a checked one pressed in, as File Explorer's command bar shows a toggle.
- **Positive bare literal words stay in their typed order, without overlapping.** Start of words matches each prefix at a word start, allowing other words between them: `para 50 mg` finds `paracetamol extra 500 tablets.mg`, but not `500mg paracetamol.mg`. With Match path on, the sequence reads the whole path: `para` can be in a folder, `50` in the filename and `mg` in its extension. Start of name anchors the first prefix at the beginning of the searched name or full path and matches later prefixes at word starts. Anywhere uses ordered substrings, and Whole words uses ordered whole words. Search functions, separator-bearing path terms, negated terms and alternatives retain their independent query meanings. The command line keeps its unordered AND matching. The request sends each word once; the daemon derives component prefilters within its compiled query, without consuming extra semantic terms. The ordered matcher searches forward from each preceding match and reads word boundaries from the original text. An ordered filename can also prove a full-path match: the compiler checks whether it implies every component clause, and the scan then validates the parent path without checking the same words again or building the full path. Other path constraints still apply.
- **Filename wildcards test names.** With Match path on, `gozler*.exe` still tests the filename. A separator in a wildcard, or an explicit `path:` pattern, tests the full path.
- **The modes apply to name terms.** A path term, a wildcard and a search function keep their own meaning, so `ext:pdf para` finds PDF files with a word that starts with `para` (see "Word start and name start"). Start of words differs from SearchHelper in one way that keeps gozler's own rule: a typed term is matched whole, so `report.txt` finds `my report.txt`.

### Searching

- **Owner ruling: where Open goes.** Search behaves as Everything and Commander mode as Total Commander, so each mode has its own rule:
  - **Search.** Enter and a double-click act on the focused result alone, as in Total Commander, and Open on the selected results (see "Selecting entries"). Each runs the command set in Settings > Search, Folders for a folder and Files for a file, so a person who prefers Total Commander to Commander mode goes there. Without one, the result shows in Commander, as Show in Commander does: a folder opens there, and a file shows in its containing folder with the file focused. Explorer opening from Gozler's own search is the failure this rule prevents. With several results selected, each result with a command runs it, and Commander shows the first result without one, because Commander shows one place. `core::open::Commands::open_route` decides this.
  - **Commander mode.** Enter and a double-click act on the focused row alone, as in Total Commander: `..` shows the parent folder, a folder, also a search panel's, shows in the panel, and a file opens as Windows opens it, so an `.exe` runs, in its own folder as File Explorer starts it. `core::panel::Panels::enter` decides this. The row menu's Open, its bold default, does what a double-click does: one folder shows in the panel, and a file or several entries open as Windows opens them. Settings > Search's commands never run in Commander mode (`core::open::Commands::for_list`), because a person in Commander mode has chosen it as their file manager.

  Settings > Search has no separate Enter choice. Show in Commander stays a command of its own, so a person with an Open folders command can still go to a result in Commander.

  Show in Commander, also as Open, changes the window only after the folder opens, as File Explorer and Total Commander stay where they are when a folder refuses them. The shell worker first opens the folder for listing, as a panel does; when the result is gone the window reports it as for Open, and when Windows refuses the folder, such as `C:\Windows\Prefetch` for a user who is not an administrator, the window stays where it was and says "Windows couldn't open" the folder, with Windows' reason, or names the missing target of a link, as a panel does, or, when Windows refuses it for lack of permission, offers to show the entry as administrator, as a panel does (see "A panel"). A slow folder shows in the status bar as any slow open does, with Cancel. From Search, the active panel then reads the folder while Search still shows; Commander mode shows when that listing and the other panel's initial listing are ready (see "Commander mode's window"). The requested folder appears directly, and the panel reads it once.
- Search as you type starts a search 150 ms after the last keystroke. `Enter` in the search box then acts on the selected row, or the first row when none is selected, as `Enter` in the list does, so a person types a name and presses `Enter` to reach it. When the search for the current text has not answered yet, because `Enter` came within the 150 ms or while the search runs, the search runs at once and its first row takes `Enter` when it answers; a search that finds nothing does nothing, and typing again before the answer cancels it (`Model::enter_in_search_box`). With search as you type off, `Enter` runs the search.
- While a search runs, the list keeps the previous results, and the status bar keeps their counts and totals until the new ones arrive. Only a search that has run 300 ms without an answer makes the status bar say "Searching…" and drop the totals, so a search that answers at once, as most do while the person types, changes the status bar once instead of blinking on every keystroke (**Owner ruling**). The search itself starts at once. The new results replace the previous ones at once, scrolled to the first row (`T1`, `T2`).
- When the Location folder does not exist, the window does not search, as `gozler` refuses the same search (`S8`).
- `F5` runs the search again. The values of the rows on screen update by themselves every 3 seconds, and the rows update by themselves when the files that match the search change, as Everything's list follows the disk: a file created, renamed or moved so that it matches shows, and one deleted or renamed so that it no longer matches leaves (see "Results list"). A file that changed and still matches keeps its place in the order until such an update, which places every file that changed by its new values, except while the rows are sorted by Writes or Written.

### Results list

| Column | Default | Content |
| --- | --- | --- |
| Name | shown; cannot be hidden | the name, with its extension's icon |
| Path | shown | the folder of the full path |
| Size | shown | the size in one unit for every row, so sizes line up for comparison: KB, rounded up, as File Explorer shows it, unless Settings > General's Show sizes in chooses MB or Bytes (see "The General page"); for a folder, its folder size, and an empty cell when that is unknown; "Unknown" for a file whose size is unknown |
| Date modified | shown | the local timestamp in Settings > General's Short date format |
| Date created | hidden | as Date modified; empty while Dates created is off (see "Include settings") |
| Extension | hidden | the extension; empty for a folder |
| Attributes | hidden; not sortable | the attribute letters, as `gozler` prints them |
| Files, Folders | hidden | for a folder, how many files and how many folders are below it, as `--files` and `--folders` print them. The first sort puts the largest count first. Blank values for files and unknown counts come last in either direction. The list asks for the counts (`Want::Counts`) only while one of the two columns shows. Showing a count column searches again if the list does not already have the counts. |
| Writes, Written | hidden | the writes of the last hour, and the bytes they are known to have put on the disk in the Size unit (see "Writes"); `≥` before a Written that is only the least the writes put on the disk, and an empty Written cell when no byte is known (`text::written_cell`); both empty for no writes or unknown ones. A sort by Written puts a value with no known byte last in either direction |

- **The matched part of a name or path is bold,** as in Everything, so the person sees why a row matched: `para 50` makes "Para" and "50" bold in `Paracetamol 500mg.pdf`. `gozler-core` gives the ranges, so the bold part is always what the daemon matched. A regular expression shows its match; filter clauses show none.
- **A folder's Size cell is empty whenever its size is unknown,** as File Explorer leaves every folder's Size cell empty: while a size pass runs. The volume's state already says when a pass runs. "Unknown" in every folder row would read as "still loading". A file's unknown size still reads "Unknown".
- A cell whose text is cut off shows the whole text in a tooltip.
- **A short header never widens a column for its full name.** Date modified, Date created and Extension have the optional short headings Modified, Created and Ext in Search and Commander mode. Fits measure the short heading; the native header shows the full name whenever it fits the allocated width, and switches back as the width changes. Column menus keep the full names. Headers and cells supply `core::text::Text`, a full text and an optional short form, and `ListView::fitting_text` chooses from the list's measured text width and cell padding. Date cells fit their full timestamps; only a header uses its short form when measuring a fit.
- A header click shows the rows in that order, and a second click reverses it. While the list reads a result snapshot, gozlerd sorts it again with no search (see "Result snapshots"); otherwise the search runs again in that order. The first click on Size, Date modified or Date created sorts largest or newest first, as gozler's sort keys do. The header shows the arrow, and View > Sort by shows the same choice and gives the keyboard a way to sort.
- **The values on screen refresh every 3 seconds by themselves,** so sizes, dates, counts and writes follow the disk without `F5`. One owner, `Model::read_visible`, decides for every list when a value on screen is read again, on one timer (`Timer::Live`, `LIVE_MS`) that runs while the window is on screen; gozlerd pushes no change, and on the owner's `C:` a file changes about every second, so a push would wake as often. Each tick reads only the rows on screen: the window gives their range, and the list reads them again from its result snapshot (`Request::ResultSnapshotRows`, as scrolling does), whose read takes every value from the index at that moment. The rows keep their order and their places, so the count, the selection, the focus and the scroll position stay, and only those rows draw again; a row whose file is gone shows "No longer exists", as a scroll would. The request's thread copies the cached chunk that holds them with the new rows in place (`ValuesAsk::merge`), so the window's thread copies no chunk, and the window takes the copy only while the cache still holds the chunk it was made from (`Results::accept_values`); a chunk that scrolling or a selection read replaced meanwhile keeps its newer rows. The selected files on screen take their new values in place, so the inspector and the status bar follow, up to half of `INLINE_ITEMS` files. A tick costs one request of the rows on screen, about 30 to 100, and no search. It sends nothing while the list's last request waits, while a menu, a dialog or a drag is open or the person moves or resizes the window (all modal loops, `present::in_modal_loop`; rows that a resize brings into view are still read, as a scroll reads them), while a command waits for the selection, or while ended operations' rows are kept or an operation takes files, because a taken row shows as it was until the next search. A list with no result snapshot yet, which shows only its first chunk, runs its search again, as below, and that search makes the result snapshot the next ticks read; so does a list whose result snapshot the service no longer keeps (`ResultSnapshotGone`), which never searches again as `F5` does, because that would empty the selection and scroll to the top. Such a search runs only while the rows on screen lie in the first chunk; a list scrolled past it whose result snapshot is gone keeps its values until the person scrolls to rows not cached, or back to the top. A search whose rows are dropped before they show, as below, runs again at the next tick, and the result snapshot it made is the one the next search replaces (`Results::accept`, or `Results::keep_made` for a reply that came after the refresh ended), so the service keeps no snapshot nobody reads. **Owner decision:** each list keeps its result snapshot, which holds 16 bytes per match in the service, about 41 MB for the owner's 2.56 million entries, at most 2 per person, because one sort costs less than a search of the whole index every 3 seconds.
- **The rows follow the files that match,** as Everything's list does: a file created, or renamed or moved so that it matches, shows, and a file deleted, or renamed or moved so that it no longer matches, leaves. Each values read also asks whether the files that match the search changed since its result snapshot was made (`Want::Changed`, see "Result snapshots"); a list with no row on screen cached, such as an empty one, sends the same read with no row. When they changed, the list asks at once for the first chunk of its search as it is now, as the refresh above does (`Effect::Refresh`), and the service answers by updating the list's result snapshot with the files changed since (`FromSnapshot::Update`, see "Result snapshots"), with no scan and no sort; it searches again only when an update cannot give a new search's rows, such as under a sort by size when the rows hold a folder, whose size changes with the files below it (see "Updating one"). The service drops the result snapshot it updates, so from the moment the list asks for the update it no longer reads that snapshot. While the update runs, a chunk or selection read that would make a new result snapshot waits, because two snapshots made at once would leave one that nobody reads, and the list asks for it again when the update answers, fails or runs too long (`Results::snapshot_pending`). When the update's rows show, the list reads the updated snapshot. When they are dropped, the list reads none, as after `ResultSnapshotGone` above: rows past the first chunk keep their values until the person scrolls to rows not cached, whose read makes a new snapshot that replaces the updated one. So a new file shows at most 3 seconds, one tick, after it reaches the index, plus the time the update takes, with the count, the selection, the focus and the scroll position held, and a broad search, such as the empty box that shows every file, sorted by name, path, extension or a date, does not search the whole index again for each file the disk makes. A list that cannot hold its place now, because the person scrolled past the first chunk or selected too many rows, keeps reading its values without asking again, because the service would test every file changed since, and updates when it can. The check reads no entry while no file changed, and otherwise tests each changed file against the search, so a list whose matches do not change never updates. A file that changed and still matches keeps its place until an update, which places it by its new values. An older service skips `Want::Changed`, and the list then keeps the rows of its search until `F5`.
- **Sorted by Writes or Written, the results search again every 3 seconds** (**Owner decision**), so the person sees what is being written without `F5`: the order is what that sort shows, and a new writer rises only in a new search. Each such refresh scans the search's matches again, about 0.3 s for 2 million entries (0.39 to 0.42 s for the owner's whole index of 2.56 million, measured with `gozler` on 2026-11-23, its process included), and asks for the first chunk alone, which the service selects without sorting every match. The refresh never flashes: its request is a background one (`Purpose::Refresh`), so it shows no wait, offers no Cancel and fails silently, and its rows replace the shown ones in place only once its whole first chunk has arrived and a work task (`results::Remap`) has found the selected files and the focused file among them by path, with their new values and sums. Then the count, the rows and the selection change in one update, with the scroll position kept. The model takes the selected files' new values in place (`Model::accept_refresh`), so the selection is not read or filtered again, and a folder selected alone keeps its counted contents: the inspector and the status bar never blank. A selected file that is no longer among the first `CHUNK_ROWS` rows leaves the selection; a focused file that left them leaves the focus on the same row, or on the last. A focused row that is the selection only because nothing is selected stays unselected. The person comes first: a refresh does not start while rows past the first chunk show, a selected or the focused row lies past the first chunk, which is all a refresh reads, a menu, a dialog or a drag is open, a command waits for its selection, a file operation takes files, or the selection is read or filtered. Nor does it start while more than half of `INLINE_ITEMS` rows are selected: the list writes each row whose selection changes one by one on the window's thread, and two such selections differ on at most `INLINE_ITEMS` rows, which one turn writes. So the list holds still while a large selection is kept, and refreshes again once it is smaller. A refresh's rows are dropped, before they show, when the person changes the selection or the focus or scrolls past the first chunk; the next tick tries again.
- View > Columns and a right-click on the header show and hide columns. Column order, visibility and Auto fit are saved; widths are not, because the columns fill the list's width, as TableView's do (`lib/TableView/docs/tableview-contract.md`, section 10), and a file from an earlier version keeps its columns and ignores their widths.
- **The columns fill the list's width.** A fill measures each column on the rows the list shows and one row above and below them, never on rows off screen: its widest cell, with the list's padding and, in Name, the icon, and no narrower than its header; a column that none of those rows shows anything in is empty, and its fit is its header. The rules are TableView's (`lib/TableView/docs/tableview-contract.md`, section 10), and no column has a width of its own (`column_sizing::fill_widths`). Spare width goes to the columns with content, by one factor, because an empty column has nothing to show in more. A shortfall comes from the empty columns first, because a cut header hides less than a cut value, and then from the columns with content, by one factor. When no column is empty, or every column is, they all take part at once. One factor keeps the fitted proportions, and taking only the width that is missing keeps a resize from making a column jump. A column with content keeps 150 DIP, or its fit when that is narrower, so a narrow list does not cut a name to its first letter; when even that does not fit, the columns at the right run past the edge. Size, Extension, Date modified and Date created always get exactly their widest cell: never less, because part of a size or a date is a wrong value (`ColumnRow::can_shrink`), and never more, so the room the list has left goes to the columns whose text can use it (`ColumnRow::can_grow`). The fill takes the list's whole width, less the vertical scroll bar only while the rows need it (`ListView::fill_width`), so a list without the bar shows no empty strip at its right. When a change of the row count brings or takes away the bar, the columns fill the new width at once from their last fits and measure nothing (`ColumnSizing::scroll_bar_changed`), so the bar never brings a horizontal one. WinUI's lists draw their bar above the rows instead, but a Win32 list's bar is part of its frame, and only a bar that Gozler paints could lie above the rows. A horizontal scroll bar shows only when the person drags a column wider than the list, or the columns at their least widths do not fit. A fill sets only the widths that change, and the list draws once after it.
- **A fill happens by itself** at TableView's times. `core::layout::column_sizing::ColumnSizing` owns them, one for each list, and the window only measures the texts and sets the widths it answers:
  - When the window shows, and whenever the list's width changes: a resize, the filter pane shown or hidden, or the window moved to a monitor with another DPI. While the person drags the window's border, the first fill measures and the next ones scale the same fits, so the widths follow the pointer, and when the drag ends (`WM_EXITSIZEMOVE`) the columns are fitted again at the final width; a size change outside a drag, such as maximize, restore or a snap, fits at once. Minimizing and restoring do not fill, so they keep the widths the person dragged.
  - When a sort shows its first order, as the rows in that order show, so the person sees one change.
  - When the list's first rows show, as the first results do after the window showed before them.
  - When a different list has shown for 300 ms (`FILL_DELAY_MS`): a new search's results, or another folder in a panel. Each newer list starts the wait again, so the lists a person passes through while typing, or with Enter and Backspace in a panel, show at once and never wait for a fill. A list that shows nothing, such as an empty folder, a search that finds nothing or a panel that shows "Reading…", keeps the widths, so the list after it shows in the widths the last rows had and waits too.
  - When a value is cut off in a column at least as wide as its last fit, such as a longer name scrolled into view, a size that grows, or a match that turns bold. Rows that arrive or change their values start the 300 ms wait, unless one already runs, and the window measures the rows on screen once when it ends. Rows that scroll into view, by a key such as Page Down, the wheel, the scroll bar or a jump to a row, start the wait again each time the list draws from another top row (`LVN_ODCACHEHINT`), so scrolling costs one measure, after it stops. `LVN_ENDSCROLL` would not do: the list sends it for the wheel and the scroll bar, not for a key. Unlike TableView's cells, which know when they cut their text, the window must format and measure every cell on screen to find a cut value, so a burst of updates, such as a folder's sizes and icons arriving, costs one measure and at most one fill. A column narrower than its last fit asks for nothing, because a fill or the person made it narrower, and a fill would only narrow it again or undo the person's width.
  - When Settings > General's "Show sizes in" changes every Size cell.

  Rows that arrive, change or scroll into view without cutting a value off, and showing or hiding a column, do not fill, so the columns do not move under the person's eyes. A column shown again gets the width it had when it was hidden, which the window keeps while it runs, as TableView does, and a column shown for the first time fits its header and the rows on screen.
- **Every other table fits its columns by the same rules,** on the File operations page and in each dialog, so no table has a width of its own to keep right. The table's owner calls `ListView::auto_fit` once, after it has inserted the columns, and forwards nothing: the list hears its own resizes, new rows and changed values, reads its headers and cells back, and asks its own `ColumnSizing` (`win::controls::list_view::auto_fit`). A right-aligned column holds numbers and gets exactly its fit, as Size does. It also keeps the widest fit it had for these rows, so a speed that changes several times a second does not move the columns back and forth. A virtual table measures the rows on screen, and a table that holds its own rows, which is short, measures all of them. The person can drag a divider until the next fill; these tables have no Auto fit command. Search and the panels measure for themselves, because a list view cannot tell their bold matches and short headers.
- **Auto fit**, a check item in the header's right-click menu, turns these fills off and on, as TableView's does. While it is off, only the person's drags, Fit column and Fit columns change a width, and a move to a monitor with another DPI keeps each width's size on screen. Turning it on fills at once, because the person who asked for fitted columns is looking at them.
- **A double-click on a header divider fits that column,** and the header's right-click menu starts with Fit column "Name" for the column under the pointer, then Auto fit and Fit columns for every shown column, then the columns to show and hide. A fit changes only the column it names. A width the person drags or fits holds until the next fill.
- **Icons** come from `SHGetFileInfoW` with `SHGFI_USEFILEATTRIBUTES` and `SHGFI_SYSICONINDEX`, once for each extension, so Windows gives the extension's icon without reading the file. A per-file icon, such as an `.exe`'s own, would read every file from disk. A file type's icon can come from any program's file or icon handler, so the window's thread never makes this call (`ImageList::system_index` takes `OffThread`): a row with an extension not looked up yet shows Windows' icon of a file of no known type at once, the shell worker looks the extension up (`app::work::icons`), and when it answers, only the visible rows with that extension draw again, and the inspector's icon. A folder, a file without an extension and a panel's `..` show Windows' own icons (`SHGetStockIconInfo`), which the window asks for once when it starts, because they come from Windows' own icon files and never from a file type's program. When Windows gives no icon for an extension, or the work gives up on a lookup after 10 seconds, its extensions keep the icon of no known type until a row that shows one draws again, which asks again. A junction or a symbolic link shows Windows' link arrow over its icon, as File Explorer does. The list draws the system image list's link overlay itself (`ImageList::link_overlay`), which Gozler finds by reading the list's overlays, because `SHGetIconOverlayIndexW` would load every installed overlay handler into the window. A panel's listing gives each entry's reparse tag. The index records only the reparse-point attribute, which a cloud file has too, so the first time a result row with that attribute shows, a worker opens it to read its tag (`app::work::links`), and the arrow appears when it answers. Windows has no mark for a link whose target is gone; opening one says which target is missing (see "A panel").
- A right-click on a row that is not selected selects it first, as in File Explorer, and a right-click below the last row shows no menu. Typing in the list does nothing, because a virtual list must find the row itself (`LVN_ODFINDITEM`) and most rows are not in the window; `Ctrl+F` goes to the search box.

### The selection

The selection is a set of files, fixed when the person makes it, and a command acts on the selection and the focused row that the list holds when the person gives it. Every action on it acts on those files, however long the person waits and whatever changes in the index meanwhile, and no action refuses (window rule 10).

- **The list owns which positions are selected.** The window never reimplements comctl32's anchors, Ctrl+Shift or marquee; the cursor and selection keys are Total Commander's (see "Selecting entries"). Native notifications are coalesced into one deferred capture; their ranges are confirmed against the control's count and selected rows before use. If that evidence is insufficient, a native cursor reads at most the work owner's inline size of selected rows per UI turn. One native-selection timer continues reads and writes after input and painting, rather than a chain of posted messages that outranks both. Whole-range bookkeeping runs through the work owner. A shorter list drops positions past its count without a notification, so capture leaves them out. Earlier synchronous reads of 100,000 rows held the window for about half a second on Ctrl+click. Every command surface uses the same capture path before deciding availability; a command that must wait retains its originating list and the selection it was given on, and runs when capture and filtering finish. The list stays enabled meanwhile, because disabling a list repaints it whole for the moment the wait takes, and refuses the person's changes of the selection and of the focused row instead, because a command acts on the focused row when nothing is selected: a click, and a key the list handles itself, ask the window first (`LVN_ITEMCHANGING`, which an owner-data list never sends itself, so the list's own handler sends it); a refused click only makes the list the focused control, and the cursor and selection keys, and quick search's moves, are dropped. A header click, which would order the rows anew, does nothing then. A new search drops the waiting command, because its rows replace those the command was given on and the person has started something new. UI Automation's selection through the list's native proxy writes the list directly and is not refused. A second command that reads or changes the selection is refused while the first waits. A wait that lasts 3 seconds (`core::work::SLOW`), whatever it waits for, shows "Waiting…" with Cancel on the list and disables those commands; Cancel and Esc forget the waiting command. At most 100,000 rows are read (`SELECTION_LIMIT`): one `LVM_GETSELECTEDCOUNT` checks the limit before reading positions. Past it, the selection holds no files and the status bar says "3,000,000 selected · Select up to 100,000 to use a command" (`S4`).
- **A remapped selection retains its unchanged intersection.** A bounded cursor writes only changed rows, counting range traversal against the same turn budget. Whole-list changes use native bulk messages; clearing also wins when its cost is below the smallest possible difference. An interrupted native update has no reliable prior selection and resets before writing its replacement. These writes and their eventual disposal retain shared inputs through the work owner. A run of `Shift` with a cursor key over more rows than the inline size uses the same writes, because a write of each row alone is a message and a notification on the window's thread: the focus moves at once, `core::selection::marked` gives the selection with the run's rows, and the list tells its model when the writes end, as it tells a click. A run that comes while the selection is still read waits for it as a command does. After the writes, the taken rows among the run's rows lose their highlight in bounded turns. The list stays enabled between the turns of writes: a click or a key that changes the selection meanwhile ends the writes, and the list keeps the person's selection and reads it again; a key that only moves the focus leaves it where the person moved it. A walk over taken rows that waits goes on after the writes, over every selected row.
- **Every selected row cached:** the selection is those rows, the files the person sees.
- **Filtering is selection state.** Model's `Selection::Filtering` retains the input snapshot while the common work owner checks taken entries and kept operations and computes the sums. File commands wait for an accepted answer; stale answers cannot publish files or totals for another input. Taken rows lose their native highlight only after the matching filtering result is accepted, so highlights and command availability follow the same selection. A whole selection can be cleared with one native message; scattered changes use bounded turns.
- **Otherwise** the selection is being read: 150 ms after the last change, one `Selection` request asks for the rows from the first selected position to the last. Until it arrives, the status bar and the inspector show how many rows are selected, "3 selected", and the size joins the count when the files arrive, so no busy text flashes; a read that turns slow shows "Waiting…" with Cancel in the middle group. The commands that act on the selection are disabled, and their keys do nothing (`S12`, `T6`). The request thread keeps the selected rows and the rows of the cached chunks inside the span, and drops every other row, so a Ctrl+click on row 0 and on row 99,999 carries two files and at most the cache. Its chunks replace the cached ones, so the highlighted rows show the files that the selection holds, from the same moment.
- **A selected row the person never saw** is the file at that position in the list's result snapshot, of the moment the result snapshot was made; before the list has one, a selection that reaches past the first chunk makes it.
- **The files** are kept in selection order, each with its full path, whether it is a folder, its size and its date, and at most once. Open, Open file location, Properties, Search in this folder, the three copies and the inspector's sums read them, and no action fetches. Open, Open file location, Explore and Properties first check through the work owner which of Search's files still exist, because the index can be behind the disk and a share that stopped answering would hold the window, then act on those and say that the first missing one no longer exists. Each List/action has a bounded slot: unrelated purposes stay independent, while only the newest replacement waits for an executing check of the same purpose. A panel's entries come from a listing, and Windows reports a missing one itself, so Commander mode checks none.
- **A new search, sort or refresh** clears the selection, in the same step that accepts the new rows.
- **A row whose entry a delete or a move took** shows struck through, in grey, with the text and icon it had and no bold part, from the moment the operation takes it, and the selection leaves it out; the list then unhighlights the taken rows, every row with one message when the selection lost every file, so a delete of 100,000 selected rows reads and changes no row one by one. It stays until the next search, because gozlerd numbers its results again when it applies the delete, so a list that removed the row itself would map later positions to the wrong files (see "The person never waits for the disk").

### Copy

Copy, Copy name, Copy folder and Copy path read the selection's files.
`ClipboardData` in `core` knows each format's exact size before it writes a
byte: for `CF_HDROP`, the `DROPFILES` header with `fWide` set and the double-NUL
path list, and for the other three, the text. `win::clipboard` allocates one
`GMEM_MOVEABLE` block of that size, which `SetClipboardData` requires, and `core`
writes into it once, so a copy holds no second buffer. After a successful
`SetClipboardData` Windows owns the block; after a failure its owner frees it.
One bounded task publishes on its own native message-only window. Both opening
and clearing the previous owner happen off UI. A busy clipboard keeps the same
prepared allocation for up to five attempts, with a 20 ms timer between them.
Supersession and the sequence are checked while the clipboard is held, before
clearing it; an unrelated newer copy wins. Once clearing begins, publication
finishes its formats and closes even if cancellation arrives. File copies keep
their preferred Copy or Move effect. The formats are eager and survive the
worker's owner window; no delayed rendering is installed. Native failures and
busy exhaustion return through a current-identity checked error on UI.

- **Copy puts files on the clipboard as File Explorer's Copy does,** `CF_HDROP` with `Preferred DropEffect` set to copy, and Cut as File Explorer's Cut does, with it set to move. Cut rows are not dimmed, because any program can change the clipboard at any time.
- **Paste moves files with Gozler's engine.** In Search it pastes into the one selected folder row. In a panel it pastes into the folder that the panel shows, whatever is selected, as File Explorer does, and Paste on a folder row's context menu pastes into that folder. A search panel shows no folder, so only a folder row's Paste works there. Paste asks nothing first: a file pasted into its own folder gets a number. It moves the files that were cut, in Gozler or in File Explorer, and copies the files that were copied, with the engine and its saved policy (see "File operations"). The window listens for clipboard changes (`AddClipboardFormatListener`), so Paste is enabled while the clipboard holds files. Paste reads the clipboard on a thread of its own, which keeps the data until the paste is submitted or dropped, because the program that holds the clipboard answers each call as slowly as it does. Each Paste that comes while another is still read has its own thread, so a program that does not answer holds up only its own files.
- **After a move is submitted,** and only if the clipboard still holds the data that Paste read (`GetClipboardSequenceNumber`), Paste sets `Paste Succeeded` to move on that data and empties the clipboard, as File Explorer does after its own paste. Checking the sequence number keeps anything the person copied since. Paste never sets `Performed DropEffect` to move, because that value tells the program that cut the files to delete them itself ("Handling Shell Data Transfer Scenarios", delete-on-paste). Gozler's files pasted in File Explorer move too, but with File Explorer's engine.

### Dragging

Dragging selected rows out of Search's list or a Commander panel behaves as a drag from File Explorer: File Explorer, Total Commander, an editor, an email or the Recycle Bin take the drop, the drag shows Explorer's drag image, Ctrl, Shift and Alt choose copy, move or link at the target, and a drag with the right button gives the target's menu.

- **Start:** `LVN_BEGINDRAG` or `LVN_BEGINRDRAG` reads the selection, as a command does, and drags the entries that the list's file commands act on: Search's selected files; a panel's selected entries, else its focused entry, never `..`. A selection that is still being read drags nothing (see "The selection").
- **Data:** `SHParseDisplayName` names each path through a bind context that carries the row's find data under `STR_FILE_SYS_BIND_DATA`: the folder attribute, the row's attributes, its size and its date modified where the row has them; a panel's row has them all, as its folder listing read them. So the shell does not read the entry from the disk: 1,000 files took 685–1,130 ms without the find data and 9.6 ms with it, measured in a release build on the owner's laptop. `SHCreateDataObject` makes the shell's own data object, with the common folder and each entry's last ID when all share one folder, or each entry's ID from the desktop when they do not. So the target gets `CF_HDROP` and the Shell IDList Array, as from Explorer. `SHDoDragDrop` runs the drag with the shell's drop source and drag image, allowing copy, move and link. After a move the window does nothing: the index follows the journal.
- **OLE:** the window's thread calls `OleInitialize` after `CoInitializeEx`, which the drag needs.
- **No shell extension loads:** only the drop target's code runs, as with any drag, so the rule against loading shell context menus holds.
- **At most 1,000 entries:** the window names every entry and builds the data object on its thread before the drag starts. A larger selection does not start a drag; a message gives the limit and the number selected and points to Edit > Copy, which has no limit, or in a panel to `F5`, which copies to the other panel without the clipboard.
- **A missing entry:** a deleted entry is dragged too, because its path is named from the row and not from the disk; the drop target reports it, as File Explorer's own drop targets report any stale item. A path that the shell cannot name at all, such as one on a drive that is gone, is left out, the others are dragged, and after the drop the window reports the first one, as Open does.
- **Dropping into Gozler:** files dropped on a folder row, from another program or from one of Gozler's lists, are copied or moved into it by the engine, as Paste does. In a panel, `..` takes them into the parent folder, and any other place in the list, a file row or the empty area, takes them into the folder that the panel shows, as in Total Commander (`Panels::drop_folder`); a search panel shows no folder, so only its folder rows take them. The panel under the pointer decides, whichever panel is active. `core::drop_target` chooses the effect, and `win::drop_target` follows the shell's rules for an optimized move and for a source that works asynchronously, below. Only the window that owns the file operations accepts a drop. File Explorer's rules choose the effect: a move when the files are on the folder's volume, a copy otherwise; `Ctrl` forces a copy and `Shift` a move, each only where the source allows that effect (`DragEnter`'s effect mask). The folder row under the pointer is highlighted, and the pointer shows "not allowed" where no folder takes the files, such as a file row of Search, over a folder that already holds them when the drop would move them, and for data without `CF_HDROP`, such as an e-mail attachment, because the engine copies paths. The saved policy resolves conflicts without another question (see "File operations").
  - **The drop reads the paths again.** `DragEnter`'s `CF_HDROP` only chooses the effect. A source can make its files only when the button is released: 7-Zip names just its empty `7zE…` temporary folder until then, and extracts the files, with its own Copying progress, when the target asks for `CF_HDROP` after the drop. So after `Drop` a thread of its own reads `CF_HDROP` through an agile reference to the data object, and the window starts the operation with those paths when they arrive; data that holds none drops nothing. The thread waits for the source's process, and the window does not.
  - **A move is reported as optimized.** Gozler moves the files itself, so `Drop` returns copy, not move, and, unless the source works asynchronously, sets `CFSTR_PERFORMEDDROPEFFECT` to none. Reporting move would make the source delete the originals as well ("Handling Shell Data Transfer Scenarios", optimized move).
  - **A source that works synchronously keeps its files until the operation ends.** A source without `IDataObjectAsyncCapability` in asynchronous mode, such as 7-Zip, deletes the files it made for the drag as soon as `Drop` returns. So `Drop` returns only when the operation has ended, as File Explorer's does ("Dragging and Dropping Shell Objects Asynchronously"), and runs the window's message loop until then, so the window does not wait. The source stays frozen for the operation's whole life: while it waits in the queue, while it is paused, until a dialog opened meanwhile closes, and, when another such drop came meanwhile, until that drop's operation ends too. Exit ends the wait. The list's own drag is not held: its files are the person's, which no source deletes, and a wait would hold the drag that started it, with every later drag inside it. The shell's data object that it carries ignores `SetAsyncMode`, so `Drop` compares the dropped object with it by COM identity (`IUnknown`) instead.
  - **A modal dialog or a modal step blocks drops.** While a modal dialog runs on the window's thread, which Windows shows by disabling its owner, or a modal step runs (window rule 13), the window offers no effect and `Drop` does nothing, as for the person's other input. A drop under the dialog would leave it without its keys, and the code that waits for its answer, until the drop's operation ended. A step can wait with no window disabled, such as Open's call into another program, and a drop held under it would never let that call return.
  - **A source that works asynchronously keeps its files until it is told.** When the data supports `IDataObjectAsyncCapability` with asynchronous mode on, `Drop` calls `StartOperation` and returns at once, sets no `CFSTR_PERFORMEDDROPEFFECT`, and the window keeps the data object under the operation's id until the operation ends; the engine holds no COM object. When the operation ends, Gozler sets `CFSTR_PERFORMEDDROPEFFECT` and calls `EndOperation` with the same effect: none for a move, so the source deletes nothing, also not the files the move skipped or could not move; copy for a copy. The result code says whether the operation succeeded. `EndOperation`'s effect has the meaning of `CFSTR_PERFORMEDDROPEFFECT`, so move there would tell the source to delete its originals. These calls run through the work owner on a worker with agile references to the data object. Closing the window queues abort feedback for remaining sources and starts a one-second completion opportunity, independently of settings and recovery writes. The off-UI finalizer waits only for the remainder of that same second; other cleanup consumes the budget rather than starting another one. A frozen native COM call can outlive the budget, and feedback queued behind it may be lost when the process ends.
- **A drop with the right button** shows File Explorer's menu, from another program and from the list's own right-drag alike: Copy here and Move here, with the effect a drop without the menu would have in bold, then Cancel. An item that the source does not allow, or that would do nothing, such as Move here into the files' own folder, is disabled. Gozler makes no shortcuts, so the menu has no shortcut item. Cancel, or a click outside the menu, drops nothing. `DragEnter` records the right button, because the keys that `Drop` gets no longer hold the released button.
- **The list under the pointer scrolls during a drag** while the pointer rests on its header or within a row's height of its top or bottom edge, a row each tenth of a second, as File Explorer's list does. Each row it scrolls moves the highlight to the folder row now under the pointer.

### Status bar

The status bar has three groups, as TinyTorrent2's has: what the view holds on the left, work in the middle and the service on the right. While Settings > General's Memory use in the status bar is on, the main window's bar also has the memory group at its right end, before Show inspector. No status bar has a size grip, because the person resizes a window by its edges, and the dark visual style draws no panel for a grip's part, which then shows the bar's lighter ground. A bar gives itself a grip when its parent can be resized, whatever its own style says, and keeps it, so `StatusBar::create` turns the parent's sizing border off while it creates the bar. The main window's last part is only the right margin, as wide as a scroll bar, with Show inspector or nothing, and every figure before it has a part of its own (`StatusLayout::part_widths`). `app::status_bar` owns the Win32 status bar and its native child controls, including the left caption and the middle group's padding, `core::captions` gives it the texts and `core::layout::StatusLayout` the places.

| Group | Shows |
| --- | --- |
| Left | the results, then the selection: "1,204 results · 3 selected · 12.4 MB". The results are "1,204 results" or "Searching…", with "· Filtered" added while a filter is set and the filter pane is hidden (`S10`). The selection is "3 selected · 12.4 MB", with the files' sizes only, "3 selected" when only folders are selected or while the selection is read |
| Middle | independent entries for Export, update/service repair and Delete, each with its own progress bar and Cancel, beside the transfer summary, its warning and indexing progress (see "File operations"). An entry shows once its job has run 0.3 seconds (`core::work::BUSY`), and its Cancel once it has run 3 seconds (`core::work::SLOW`), so a job that ends sooner shows only its result and nothing flashes; until then the entry keeps what it showed of the job before, such as "Exported … to x.csv" or a failure, and File > Cancel stops the new job meanwhile. Settings' status bar keeps its fix line the same way. Starting one task keeps the others visible; its Cancel stops only that task. A click on the text of Delete's entry opens the File operations page on its Deletes tab; the text lets the mouse through, so the window tests the click's point against the text's place, as for the transfer summary. Entries share the available width, shortening text before their controls; a tooltip shows the whole text. Delete shows its completed item count and items per second using the same rolling meter as copying; the rate waits for a one-second sample and disappears while paused. Successful export, file-operation and service-fix messages, such as "Gozler is up to date.", each clear five seconds after completion, in Settings too, except an export whose results might be incomplete, which stays until the next export; progress stays while work runs, and failures and cancellations stay until the next job of that kind |
| Right | the service or index state when it affects the answer, then the shown search’s totals: "1,192 files (3.4 GB) and 12 folders". The file and folder totals each follow their icon in adjacent native status bar parts, without borders between them in light mode; in dark mode they have borders, because the visual style draws a part without one on a lighter ground. Every part after a divider has as much room after its text as Windows leaves before its icon or text, 4 pixels at 100 %, and the first part's label has 6 pixels on each side. A memory figure's part is as wide as its widest figure, and a shorter figure is centred in it, so its spare room is split between both sides. The files part sums known file sizes and omits the unknown-size count. The folders part shows only its count. A kind with no matches is left out, and "and" appears only while both totals are shown and no divider stands between them, so never in dark mode. Each total after the first right-hand part shows only when it fits whole. Where the file total does not fit, it drops the size. Its tooltip shows both totals whole when either is shortened or left out. The totals cover the whole result set, not the selection, and come from the service’s search scan. A later deleted or moved row can lower the result count without changing these totals until the next search. No totals show while a search is running or when the service sent no sums. The Settings dialog’s status bar belongs to Settings |
| Memory | the memory that the file system driver, the service and the app hold, each after its icon, from the machine to the window, as TinyTorrent2 shows its engine's and its UI's, but with no "Memory" caption before them, because the words NTFS, Service and UI with their icons already say what each figure is: "NTFS 134 MB  Service 380 MB  UI 45 MB". The service's and the app's figures are the process's working set, the figure of Task Manager's Working set column; the Service page shows the same figure for the service. The NTFS figure is the bytes of nonpaged pool that `ntfs.sys` holds (pool tag `NtFC`), which the service reads every 5 minutes for the memory warning (see "Wear alarm") and sends in each status reply (`DaemonStatus::ntfs_memory`); the window adds no check box for it, because a person who shows the memory group wants every figure in it. The service reports its own in each status reply, and the app reads its own with one call when a reply brings the service's, so both come from the same moment. A figure that is unknown shows "—": the service's while it does not answer, because the latest status can be from before it stopped, and the NTFS figure while the service sends none (an older service, or the first read still to come). The word is "NTFS", not "leak", because a large figure is not proof of a leak. Each figure has a tooltip that says what it measures. The NTFS icon turns yellow, then red, as the figure grows (`alarm::Severity`: normal, then elevated from the level at which the warning starts, then critical from 2 GB; the colours are WinUI's caution and critical colours, `win::gdi::severity_color`, and high contrast keeps the text colour); the text keeps the text colour, because only the icon carries a status colour. With icons off the colour has nothing to show, and the warning (see "Wear alarm") still comes. Each figure is a part of the status bar of its own, with its icon (`SB_SETICON`) and its text, and only the main window's bar has the group |

- **Cancel** stops the job that the group shows: an export, a running file operation, or a fix while it waits for the service, finds the latest release or downloads its setup (see "Service fixes"). File > Cancel does the same, and so does `Esc` in the results list, as `Esc` in the search box empties the box, except for a file operation (see "Commands"); the Keyboard page can give File > Cancel other keys. `Tab` reaches the button in the Settings dialog, as it reaches every button of a dialog, but not in the main window (see "Dialogs"). It has no access key, because every letter of the English "Cancel" belongs to the menu bar or another control of the window; File > Cancel has one. When the job ends while Cancel has the focus after a click, the focus moves to the search box, because a hidden control keeps the focus but takes no key.
- **The progress bar moves without measuring, except for a download,** because an export does not know its total, and a fix does not know how long Windows and the service take. A download measures its bytes against the setup's size, which GitHub gives.
- **The Settings dialog's status bar belongs to Settings.** It sits below OK, Cancel and Apply. Its fixed left part says "Unsaved changes" only while the edited settings differ from those last applied; its remaining width belongs to Settings' work. It shows "Saving settings…" while an Include save awaits Windows and "Requesting rebuild…" while a rebuild request awaits Windows, from 0.3 seconds after the save started (`core::work::BUSY`), so a quick save shows only its result. OK, Cancel, Apply, Reset all and Rebuild do nothing while a save runs, and are disabled only once it has run 3 seconds (`core::work::SLOW`), so a quick save never dims them. Those bars stay out of the main window. A service fix running when Settings opens, or started while it is open, shows its progress and result here, and the main window leaves out that same fix's text, progress and Cancel until Settings closes. Settings' Cancel stops that fix directly, even while an export or file operation runs elsewhere. A newly opened dialog does not show an earlier fix's result. Search counts, file operations, exports, their completion messages, memory figures and update notices stay in the main window; the service's and the drives' states stay on the Service and Index pages. Settings places progress and Cancel against its own right edge and shortens a long running message in the space left, with the full message in its tooltip.
- **Show inspector** stands at the right end of the main window's status bar while the inspector is hidden: a toolbar button with only its icon, as high as Cancel (see "Inspector pane"). `Tab` does not reach it; View > Inspector does the same.
- **The memory figures are fresh every 2 seconds while the window is on screen,** neither minimized nor hidden in the notification area, through the status poll (see "Requests"), and when the window comes back on screen it asks at once. A hidden window asks for no figure, because nobody reads it.
- **Held width.** A status entry's text that changes while work runs, such as an item count or a rate, has a held width (`core::status_bar::Held`, which takes the width the text needs and the time). It grows at once, so the text is never cut, and it shrinks only after the text has needed less for 3 seconds (`core::work::SLOW`), to the widest text of those 3 seconds, so a rate that goes from 50 bytes/s to 10,000 bytes/s and back does not move what stands after it. The left group holds its width the same way, so the "Searching…" of a search that runs again between two counts does not move the warning beside it. A status entry's text is right-aligned, so a shorter text has its spare room in front: "  0 bytes/s" while the column still holds "118 MB/s". The percent column starts as wide as "100%". When another transfer shows, the held widths start again; a transfer that ended keeps them until they shrink as above. Room still comes first: when the bar is narrow the summary drops its parts from the last, the file rate, then the byte rate, then the end of a long activity, the time left, the percent and the bar (`status_transfer::Layout::compute`). The transfer summary uses it; the Delete and indexing entries do not yet.
- **The progress bar, Cancel and Show inspector are children of the status bar,** which passes their notifications to the window, so a themed button draws its corners, and the flat toolbar its background, on the status bar's background. Cancel is a compact button 6 px taller than its font at 96 DPI, and the status bar's drawing area is Cancel's height plus 2 px above and below it.

The right group shows the service's failure when the list keeps its rows or another message, so the window still says that the service stopped (`T10`); then the parts of the search that the service skipped, because only a newer version reads them, such as "The service skipped child:readme, which only a newer version reads. Results might be incomplete." (see "Additions and breaks"); and reports an offline or failed volume in scope; then that the search stopped at its time limit, "The search stopped at its time limit. Results might be incomplete.", when a status that arrived after the rows names every volume in scope ready (see "Requests" and "Answering under load"). Active indexing appears only in the center group's progress bars. A volume in scope that is ready but was not read completely shows "Some names, sizes and dates on C:\ aren't in the index." A successful service start adds no completion message. When Check for updates finds a newer release, its notice runs Update when clicked.

Index builds publish their progress in the same status replies as the volume
phase, separately from the entry count of the published index. Each active
drive has a label, a native progress bar and a value in the center slot, alongside other
work. NTFS shows an estimated scan percentage from the MFT record position
and the MFT's size at the start of the scan. Sequence bits are excluded from
the position; unused records are part of the scan, not files still to find.
The estimate stays below 100% until the scan ends. If the MFT size cannot be
read or records arrive out of order, the entry shows names found instead,
as the ReFS folder walk does. The row reads "Indexing C: [bar] 55% · D: [bar] 230,000 entries".
Final processing keeps the moving bar and entry count. The entry disappears
when the volume is ready or fails. These updates
use the existing two-second status poll while the window is on screen,
including drives outside the search's scope. Settings > Index shows the
same progress and the build's current entry count. Each volume keeps its
existing worker; reporting adds no scan or thread, and no work on the window's
thread. At narrow widths the per-drive details collapse to a complete
"Indexing" label. Generic-job text gives up width before that label or the
job's progress and Cancel controls. The tooltip retains all drive details.

### Window lifetime

#### Requests from another program

`gozler-ui --search <query>` opens Search and runs the supplied query, including
an empty query, even when Search normally waits for Enter. `--location <folder>`
limits it to that folder and its subfolders; without it, Location is Everywhere.
The other filters start clear. Matching and sorting start with the person's
preferences unless the request supplies these options:

| Option | Values |
| --- | --- |
| `--match-mode` | `start-of-words`, `start-of-name`, `anywhere`, `whole-words`, `regex` |
| `--match-case` | `on`, `off` |
| `--match-path` | `on`, `off` |
| `--sort` | `name`, `path`, `extension`, `size`, `date-modified`, `date-created` |
| `--sort-direction` | `ascending`, `descending` |

These modifiers require `--search`. An omitted sort direction keeps the person's
preferred direction, including when `--sort` supplies a new key. They use
Search's normal matching rules, including ordered name terms, rather than
changing the CLI's matching rules.
The requested filters, matching and sort stay temporary: saving the window or
closing it does not turn them into preferences. A person's later changes use
the normal setting owners.

`gozler-ui --reveal <file>` opens the containing folder in Commander and keeps
the cursor on the file, on screen, without marking it selected. It cannot be
combined with Search, Location or Search modifiers. The existing work owner
checks the destination in the background before navigation changes the mode
or folder. Failure leaves the current location and explains the problem; a
newer request or navigation in either panel or Search supersedes a pending reveal.
Editing a search panel's query or scope also supersedes it; background search
refreshes leave Reveal running.

`gozler-ui --open <path>` goes to the path in Commander as the path box does: a
folder opens, and a file's folder opens with the cursor on the file. Commander
mode shows once that listing is ready, and a path that cannot be opened leaves
the window where it was and says why. It cannot be combined with Search,
Location, Search modifiers or Reveal. Continue passes it to the copy that runs
as administrator (see "A panel"), except for a file that Show in Commander
could not show, which it passes with `--reveal`.

`--new-window` opens another window rather than handing over or replacing the
running program. It can accompany either request and leaves the saved
one-window choice alone. The normal additional-window rules below apply;
sign-in retains its existing behavior.

Startup and handoff use one request implementation. Handoff extends the
existing `WM_COPYDATA` route, accepts the legacy Location message, and bounds
structured messages before allocating. Relative destination paths are resolved
in the sending process. These options add no indexing or content reads.

#### Running windows

- **One window per user session, unless the person allows more.** `main` creates the named mutex `Local\gozler.ui`, and the `Local\` namespace is already one per session. A second start finds the first window by its class name, calls `AllowSetForegroundWindow` for its process, posts it a registered message and exits; the first window comes forward as the person left it, in the same mode, restored when it was minimized and still maximized when it was maximized, with the search box focused and its text selected in Search, or the active panel's list focused in Commander mode (`MainWindow::show_window`, `C24`). A File operations page that is open stays and takes the focus. A second start with a request shows the mode the request asks for: `--search` and `--location` show Search, and `--open` shows Commander mode. A second start with `--location <folder>` also sets Location, through `WM_COPYDATA`. A start with `--location`, the first or a second, shows Search, because Location is Search's filter.
- **Coming forward asks Windows twice.** Every way to show the window, the tray, a second start and the Show Search and Show Commander shortcuts, ends in `Hwnd::bring_to_front`, which calls `SetForegroundWindow`. Windows refuses when another process got the last input, as after a Windows-key shortcut: the keyboard hook swallows the key and only posts `WM_HOTKEY`. The window then sends one input that moves nothing, which makes Gozler the source of the last input, and asks again. A second refusal leaves Windows' own taskbar flash, because waiting or attaching to another program's input could freeze the window when that program is not responding.
- **A second start of another program replaces the first window,** because a person who starts a build expects to see that build. Another program is another file, such as another build's folder or a running copy that a developer renamed so the build could replace it, or the same file written after the first process started (`app::runs_another_program`); names compare without case, as NTFS does, and a process whose file Windows does not name counts as the same program, so a start never closes a window it cannot name. The second start sends the first window the registered message `gozler.ui.exit`, which runs the same Exit as File > Exit: with file operations running or waiting, the first window comes forward and asks the Exit question, so they are saved for Continue. When the first window ends, the second start waits, without a limit, for that process to end, which can outlive its window while essential persistence and accepted cleanup finish, and then becomes the first window; when the person keeps the operations, or the first window has a dialog open, the first window stays in front and the second start ends. A first window from a build before this message does not answer it, and comes forward instead. A start at sign-in never closes the running window. The setup sends the same message when the person selects Install, not when it starts, and the uninstaller once the person confirms the uninstall; each says that Gozler is running only when it stays. Unlike a second start, they first close an open dialog (see "An update from another window closes the first window too"), because the person has just asked for the program to be replaced or removed.
- **A start as administrator replaces a window that runs without it,** in the same way, because a person who starts Gozler as administrator wants a window that may open every folder; a start without it hands over to a window that runs as administrator. Windows drops a message from a program with fewer rights, so the window that runs as administrator accepts the show and exit messages, `WM_COPYDATA`, `TaskbarCreated`, `TaskbarButtonCreated` and its notification area icon's message from them (`win::instance::accept_from_lower`). Its title ends with " (Admin)", as in "Gozler (Admin)", shorter than the "Administrator: " that Windows' consoles put first, and its taskbar button shows the administrator shield (`win::instance::mark_taskbar_button`), sent again at each `TaskbarButtonCreated`, because a taskbar without labels shows no title. The programs it starts run as administrator too, Windows does not let a program without administrator rights drag files onto it, and drive letters mapped without administrator rights do not exist for it, so a panel saved on one shows that drive as not ready. With "Allow only one window at a time" off, it opens beside the first window, as any start then does.
- **A first process without a window** is starting, and shows its window, or ending, while its threads finish, and still holds the mutex. A second start waits up to 10 seconds for either: it hands over to the window that appears, or becomes the first window when the mutex is free, so a start just after Exit still shows a window. After 10 seconds it opens another window, as when "Allow only one window at a time" is off, because a start never ends without showing a window; a start at sign-in ends instead, because nobody waits for its window.
- With `--data-dir`, the mutex and the class name end in an FNV-1a hash of the folder (`app::instance_suffix`), because a mutex name allows no backslash after `Local\`, so a test's window and the person's window never hand over to each other.
- **"Allow only one window at a time"** (Settings > General, on by default, as Total Commander's "Allow only 1 copy of Total Commander at a time") decides what a second start does. Off, it opens another window in its own process, and `--location` sets that window's Location. Another window has no tray icon, no shortcut to show Gozler and no update check, because the first window does those; Close ends it; and it saves only its favorites and what its Settings and its Language menu apply, so closing it never undoes a setting that another window saved. A setting that two windows change is the one saved last. A start at sign-in never opens another window. `main` reads `ui.json` before the mutex, so the second start knows the choice.
- **"Keep running in the notification area"** (Settings > General, on by default, as Everything's "Run in background"):

  | | Off | On |
  | --- | --- | --- |
  | Close (`Alt+F4`, the title bar's X) | exits | hides the window |
  | Tray icon | none | shown while Gozler runs |
  | The shortcut from any program | works while the window is open | always works |
  | At sign-in, with "Start when I sign in" on | the window starts minimized | Gozler starts in the notification area, with no window |
  | Exit (File > Exit, `Ctrl+Q`, the tray menu) | exits | exits |

- **The tray icon** uses `Shell_NotifyIconW` with `NOTIFYICON_VERSION_4`. A click or `Enter` on it shows Search (`NIN_SELECT`, `NIN_KEYSELECT`); its menu holds Show Search, bold and the default, Show Commander, and Exit, and its tooltip is "Gozler". Before its menu opens, the window calls `SetForegroundWindow`, as the `Shell_NotifyIconW` documentation requires so that the menu closes on a click elsewhere. Explorer drops every tray icon when it restarts, so the registered `TaskbarCreated` message adds the icon again. While Explorer is too busy to confirm a new icon, Gozler tries again each second, five times in all.
- **The first time** the window hides, a Windows notification (`NIF_INFO`) is titled "Gozler is still running" and says on two lines how to show it, with the shortcut or its icon, and how to exit. `ui.json` records it, so it shows once, and again after Settings' Reset all.
- Hiding the window changes nothing else: an export goes on, and the status bar's middle group shows its result when the window shows again. Exit cancels request interest and closes the UI; required finalization may retain the invisible process (window rule 5, `T14`).

### Commands

`core::commands` holds each command's menu, group and default keys (window rule 9), and Settings > Keyboard changes the keys. A disabled command stays in its menu, gray, so the menus never change shape. "The selection is read" means that it holds its files.

| ID | Command | Enabled when | Acts on |
| --- | --- | --- | --- |
| C1 | Open | 1 to 15 rows selected, and the selection is read | in Search, the configured folder or file command, or without one the result in Commander; in Commander mode, as Windows opens it (see Searching) |
| C36 | Show in Commander | one Search row selected and read | once the folder opens, shows it in Commander mode, or the file's containing folder with the file focused; a folder Windows refuses leaves the window where it was (see Searching) |
| C2 | Open file location | as C1 | the folder of each entry, with the entry selected, or the "Open file location" command |
| C26 | Explore | as C1 | each entry in File Explorer, whatever the open commands say, as Everything's Explore: a folder opens, and a file's folder opens with the file selected; it has no default shortcut |
| C3 | Properties | exactly 1 row selected, and the selection is read | the shell's Properties dialog for the entry |
| C4 | Export results… | the list shows results and no export runs | every match of the shown search, not only the rows the list reaches |
| C5 | Cancel | the newest running job can stop: an export, a file operation, or a fix waiting for the service, finding the latest release, downloading or checking its setup | that job; each status entry's Cancel instead targets its own job; a stopped export's partial file is deleted; `Esc` in the results list runs it, except for a file operation |
| C6 | Settings… | always | — |
| C7 | Exit | always | ends Gozler |
| C8 | Copy | the list is focused with rows selected and read, or the search box has selected text | the files, as `CF_HDROP`, as File Explorer copies them; or the selected text |
| C9 | Copy path | rows selected, and the selection is read | each full path in double quotes on its own line, as File Explorer's Copy as path |
| C10 | Copy name | as C9 | each name on its own line |
| C25 | Copy folder | as C9 | the path of the folder that holds each entry, on its own line, a drive's root with its backslash, such as `C:\`; it has no default shortcut |
| C11 | Select all | always | the focused control: the search box's text, or every row |
| C12 | Search in this folder | exactly 1 row selected, and the selection is read | sets Location to the entry's folder, or to the folder itself |
| C13 | Filters | always | shows or hides the filter pane; the pane's hide icon and Show filters run it too |
| C14 | Inspector | always | shows or hides the inspector pane |
| C15 | Columns ▸ one item per column | always; Name cannot be hidden, and in Commander mode a folder panel cannot show Path | shows or hides the column; in Commander mode, in the active panel (see "A panel") |
| C16 | Language ▸ Windows default, each shipped language | always | the window's language (see "Language") |
| C17 | Refresh | a search has run | runs the shown search again |
| C18 | Find | always | focuses the search box and selects its text |
| C19 | the match controls | always | the match mode or option; runs the search again |
| C20 | Sort by ▸ each sortable column; Ascending, Descending | always | the sort; sorts the result snapshot again, or runs the search again |
| C21 | Clear filters | a filter is set | sets every filter group to its first choice; the pane's Clear runs it |
| C22 | Search syntax | always | a dialog with examples, the search terms, the search functions, the attribute letters and notes; no options, sort keys, shell quoting or exit codes, because none applies in the search box |
| C23 | About Gozler | always | a dialog with the window's version and the version of the service it is connected to |
| C24 | Show Search | the window is running | shows Search and selects the search box's text |
| C35 | Show Commander | the window is running | shows Commander mode and focuses the active panel |
| C27 | Copy to folder… | rows selected and read, in the window that owns the file operations | the files, copied to the destination with the accepted policy (see "File operations"); it has no default shortcut |
| C28 | Move to folder… | as C27 | the files, moved as C27 copies them |
| C29 | Delete | as C27 | the files, deleted permanently after the Delete question; `Delete` and `Shift+Delete` in the list run it |
| C30 | Cut | the list is focused, and as C27 | the files, on the clipboard to be moved (see "Copy"); `Ctrl+X` in the list runs it |
| C31 | Paste | the list is focused, the window owns the file operations, the clipboard holds files, and exactly one folder row is selected and read | the clipboard's files, moved into the folder when they were cut and copied when they were copied (see "Copy"); `Ctrl+V` in the list runs it |
| C32 | File operations | the window owns the file operations | opens the File operations page on its operations, or closes it there; while it shows, `MenuItem::is_covered` turns off what acts on the lists it covers |
| C42 | Failures | the window owns the file operations | opens the File operations page on the files that were not done, or closes it there; `Ctrl+Shift+J` runs it |
| C33 | Commander | always | shows Commander mode (see "Commander mode") |
| C37 | Clear selection | rows are selected | the list's selection; in Search's list `Num -` runs it, and `Num +` then selects the same rows again while nothing else has changed the selection, so a key pressed by mistake costs nothing |
| C38 | View | rows selected and read: exactly 1, a file, or more than 1 | the file, or the selected files, in a Viewer (see "The Viewer"); `F3` runs it, as in a panel |
| C34 | Synchronize folders… | the window owns the file operations | compares explicit source and destination folders, then offers Synchronize; no default shortcut |
| C39 | Compare by content… | exactly 2 rows selected and read, both files | the two files, in the comparison tool or the compare window (see "Compare by content"); `Ctrl+Shift+C` runs it |
| C40 | Multi-Rename… | as C27 | the selected files, renamed by a rule (see "Multi-Rename"); `Ctrl+M` runs it |
| C41 | Unlock… | as C27 | the selected files and folders, and what the folders hold: who uses them, and frees them (see "Unlock"); `Ctrl+Shift+U` runs it |

Copy to folder… and Move to folder… have no default shortcut in Search, because File Explorer has none and `F5` is Refresh in Search. `Delete`, `Shift+Delete`, `Ctrl+X` and `Ctrl+V` are keys of the list, not accelerators (window rule 8), so in the search box they keep deleting, cutting and pasting text. `Esc` never stops a file operation, because one stray key would leave a copy half done; File > Cancel and the status bar's Cancel do. Select all reaches rows the person never saw, up to 100,000 (`S4`), so the Delete question gives the count.

Open, Open file location and Explore stop at 15 entries, because File Explorer asks before it opens more than 15 items, and the window would rather not open many windows by accident. An empty Folders or Files command shows the result in Commander, and an empty File location command opens File Explorer (see "The Search page").

### Menus

Groups are separated by a separator, in this order:

- **File:** Open, Open file location, Show in Commander, View, Properties | Copy to folder…, Move to folder…, Multi-Rename…, Delete | Unlock… | Synchronize folders…, Compare by content… | Export results…, Cancel | Settings… | Exit
- **Edit:** Cut, Copy, Paste, Copy path, Copy name, Copy folder | Select all, Clear selection | Find. Cut, Copy and Paste are in File Explorer's order.
- **View:** Commander (`Alt+F12`) | Filters, Inspector, Columns | Sort by | Refresh | File operations, Failures
- **Help:** Search syntax | About Gozler
- **Language,** aligned right on the menu bar (`MFT_RIGHTJUSTIFY`): Windows default | each shipped language by its own name
- **The context menu on a row:** Open, Open file location, Explore | Cut, Copy, Paste, Copy path, Copy name, Copy folder, Copy to folder…, Move to folder…, Delete | Unlock… | Search in this folder | Properties. Paste shows only on a folder row, which it pastes into. Each item is shown, shown only with Shift down, or hidden as Settings > Context menu says (see "The Context menu page"). Gozler builds this menu itself and never asks Windows for the shell's context menu (`IContextMenu`), because that loads every installed shell extension, other programs' code, which can take seconds and crash the window.
- **The tray menu:** Show Search | Show Commander | Exit

An item shows its shortcut, or else the key that runs it in the list, as `Del` beside Delete and `Num -` beside Clear selection (`MenuItem::shortcut`).

The menu bar has four menus besides Language, as TinyTorrent2's has, and each holds what its name says: File acts on the selected files and the window, Edit on the clipboard and the selection, View on what the window shows, and Help on how to use it. There is no Search menu: a menu closes after each click, so setting two match controls took two trips, while the strip beside the search box shows and changes them in one place. Find is in Edit, where Notepad has it, and Sort by in View, where File Explorer has it. A context menu shows no shortcuts, as File Explorer's does. The shortcut that a menu item shows comes from the same row as its accelerator, so they cannot differ, and the modifier names come from the catalogue, because German Windows writes `Strg` for `Ctrl`.

### States

What the list area and the results in the status bar's left group show. Each failure's message is in "Daemon failures".

| ID | State | List area | Results in the status bar |
| --- | --- | --- | --- |
| S1 | Starting, before the first reply | empty, no message | empty, then Searching… after 300 ms |
| S2 | A new search runs | the previous rows | the previous counts, then Searching… after 300 ms |
| S3 | Results | the rows | "1,204 results" |
| S4 | More than 100,000 rows are selected | unchanged | unchanged; the selection after them says "3,000,000 selected · Select up to 100,000 to use a command" |
| S5 | No results | "No files match.", with Clear filters when a filter is set and Search everywhere when Location is set | "0 results" |
| S6 | The empty search, with "Show every file and folder when the box is empty" off | "Type to search." | empty |
| S7 | The search does not parse | the parser's message and how to fix it, such as "dm: needs a date, such as dm:today or dm:2026-01-31" | empty |
| S8 | The Location folder does not exist | "The folder D:\Old doesn't exist.", with Choose folder… and Search everywhere | empty |
| S9 | A daemon failure | the failure's message and its button | empty |
| S10 | A filter is set and the filter pane is hidden | the rows | "· Filtered" added |
| S11 | An export runs | unchanged | unchanged; the middle group shows its progress |
| S12 | The selection is being read | unchanged | unchanged; the selection after them says how many rows are selected, "3 selected" |
| S13 | A volume in scope is not complete | the rows | unchanged; the right group says so |
| S14 | A row's file is gone since the list's result snapshot was made | the row says "No longer exists" in Name | unchanged |

### Transitions

What changes, and what does not, when an event arrives. The `Model` test for a row has the row's ID in its name, such as `t3_a_failure_while_rows_are_shown_removes_them`.

| ID | Event | What the person sees | Work in progress |
| --- | --- | --- | --- |
| T1 | The search text, a match control, a filter or the sort changes | the previous rows and selection stay; the status bar says Searching… once the search has run 300 ms | the running search is cancelled; an export and a selection read go on |
| T2 | A new search's first rows arrive | the new rows replace the old ones, scrolled to the top; the selection is cleared, and its commands are disabled | a selection read for the old search is cancelled |
| T3 | A search fails while rows are shown | the rows are removed and the failure's message shows | a selection read is cancelled; an export goes on and ends by itself |
| T4 | Status shows that the daemon answers again, or that every volume in scope is complete | the search runs again | the status poll stops when nothing needs it |
| T5 | A volume in scope starts or ends indexing | its progress entry appears or disappears; the rows stay | the status poll starts or stops |
| T6 | The selection changes while it is read | the status bar says how many rows are selected; its commands stay disabled | the old read is cancelled; one new read starts 150 ms after the last change |
| T7 | The selection changes while a folder's size is counted | the inspector shows the new selection | the old size request is cancelled |
| T8 | An export ends while a search runs | the middle group shows the export's result; the left group still shows the search's state (S2) | none |
| T9 | An export fails | a message box names the file and Windows' reason; the middle group is cleared | the partial file is deleted |
| T10 | The service stops while the Settings dialog is open | the dialog stays usable; its Service page shows the failure; the main window shows it behind | the status poll runs |
| T11 | New results arrive while the context menu is open | the menu stays open; a command chosen from it acts on the selection when it is chosen, and does nothing when the selection was cleared meanwhile | none |
| T12 | The language changes | every caption changes; nothing else does | none; no search runs |
| T13 | The window moves to a monitor with another DPI | the layout and fonts scale; nothing else changes | none |
| T14 | Gozler exits while work runs | the window closes at once | every request is cancelled; a partial export is deleted; the settings are saved |

### Feedback

Each kind of message has one place, so the person always knows where to look:

- **A lasting fact** about the results or the index is in the status bar.
- **The result of a search** that has no rows, or failed, is in the list's empty area, with a button for the fix when there is one.
- **The progress and result of an export and of a file operation** share the status bar's middle group as separate objects (see "File operations").
- **A failed action that the person started** is a message box owned by the window. It names the file and Windows' reason and says what to do, as Notepad does for a failed save. It plays Windows' error sound (**Owner ruling**, 2026-12-30), so a failure is heard when the person looks elsewhere. A question plays none, because the person has just asked for it.
- Nothing shows success for an action whose result the person can see, such as Open or Copy.

Every message box and every question with buttons is one dialog of Gozler's own, `IDD_MESSAGE` (`win::dialog::message`), which `ask`, `choose`, `error_box` and `info_box` show. It is made of native controls, so it is light or dark as the window is; a Windows task dialog cannot be, because it draws its texts dark blue and black also on a dark ground. A caller gives only texts and the buttons' icons, and decides no key, focus or place:

- The title bar names the command, and the heading, in a larger font, says what the box asks. The text under it says what the heading does not, such as the versions; a part with no text takes no room, so a heading alone stands right above the buttons.
- An error shows Windows' error icon, a report Windows' information icon, and a choice the person may regret the warning icon (`Guard::Warning`). The footer stands under a divider, beside the small information icon.
- Sentences wrap at a width of about 57 average characters. Lines of a label and a value, and the footer, keep one line up to the width of the monitor's work area. The box sizes itself to its texts at its DPI and centres on its owner.
- The buttons stand at the bottom right, the primary first and Cancel last, as Windows places them, and all have one width. The focus starts on the default button, so `Enter` presses the button the person sees focused. The default is the primary, or Cancel when the primary cannot be undone or may be regretted (`Guard::CancelFirst` and `Guard::Warning`), so a reflex `Enter` destroys nothing. A choice between several ways on, such as Compare's Save, Save as… and Don't save, is the same box with more buttons, the first the default.
- Each button shows its caption's icon, as every push button does (see "Look"), and a button that asks for administrator permission the shield instead. An error without an owner, as at start and from the panic hook, shows no icon on OK, because Show icons may not be read yet.
- `Esc` and the close button mean Cancel at once, as in a Windows message box; a report has only OK, and `Esc` closes it.
- A report's OK is Windows' word for it in the Windows display language, because an error can show before the window has its strings, as at start and from the panic hook.

The message boxes cover an export that cannot write its file, a clipboard that another program holds, a file to open that no longer exists, an open command that cannot start, settings that cannot be saved, and a shortcut that another program holds at start. A failed save shows once per session, because the changes still apply until Gozler exits. The shortcut's message shows the first time the window shows in that session, because at sign-in Gozler starts without a window.

### Daemon failures

A failure empties the list, and its empty area shows the message and its button. The message says what is wrong and that Gozler cannot search, such as "The service is stopped, so you can't search."; the button says what it does in one common Windows word, two at most, because the sentence beside it gives the context. The window then recovers by itself: after a daemon restart or a late service start, it searches again with no action from the person (`T4`). The service states are the ones `gozler` tells apart for its fix-it messages (see "Exit codes"):

| Failure | Button |
| --- | --- |
| The service is stopped | Start |
| The service is disabled | Turn on: the service starts automatically from then on |
| The service is not installed, and `gozlerd.exe` is beside the window | Install: it installs that `gozlerd.exe` |
| The service is not installed, and `gozlerd.exe` is missing | Install: it downloads and runs the latest setup |
| The daemon is older than the window | Update: it downloads and runs the latest setup; Downgrade when that release is older than the window. Before it, Use local, when the `gozlerd.exe` beside the window serves the window's protocol: it points the service at that `gozlerd.exe` |
| The service's state cannot be read | Open Services |
| The service runs but does not answer yet; or the connection is lost, or the pipe cannot be opened or read | none: the window polls |
| The owner check fails | none: the message says to restart Windows, so that the Gozler service starts first |
| The daemon refuses the request | none: the message says to change the search, followed by the daemon's English detail |
| The daemon cannot read a part of the request, which only a newer daemon reads | none: the message says that the search needs a newer version of the service, followed by the part's path, such as `Search.returns`. Like a refused request, it starts no status poll, which would send the same request each time |

The buttons run the commands that `gozler` prints for the same failure, as a service fix (see "Service fixes"). A button that runs them as administrator shows the administrator shield, as Windows' own buttons that ask for permission do. The status poll that the failure started then notices the service and searches again. Update replaces a daemon older than the window with the latest release's setup. When the service is first found older than the window and Check for updates is on, the window asks GitHub for the latest release on a thread of its own, and the button reads Downgrade once the release is known to be older than the window; until then, when GitHub does not answer, and with Check for updates off, it reads Update, and the question after the click says whether it updates or downgrades (see "Service fixes"). Use local is a button of its own, because the `gozlerd.exe` beside the window may be a development build, so the person chooses it. It shows only when that file serves the window's protocol, which the window reads from the file's hidden `gozlerd protocol` command, without starting a service, once for each build of the file, and only when its bytes differ from the program that the service's configuration names (`core::programs` decides the order of these checks, and `app::work::local_service` reads and runs the files). The setup's build pairs the window with the gozlerd.exe built with it: `installer\Pair.ps1` writes that file's SHA-256 into gozler-ui.exe after the build, because cargo cannot make the window's link wait for gozlerd.exe. A paired window offers Use local only for a gozlerd.exe with that SHA-256, compares it before it runs the file's `protocol` command, and again when the person confirms Use local, because the file may have been rebuilt or replaced since the check. Otherwise Use local stays off, and when the second comparison fails, a message says "Use local isn't available because the gozlerd.exe beside this app comes from a different build." and nothing runs. The pairing catches a wrong, stale or half-built gozlerd.exe and one replaced on its own, but not both programs replaced together, because they sit in one folder; there are no signed releases or published hashes to compare with. A window that was never paired, such as one from `cargo build`, offers any gozlerd.exe that passes the other checks. The work owner checks metadata and runs the file checks in separate bounded tasks, and ends a program that has not answered after 10 seconds, so a status request never waits for it and the button shows as soon as the check ends. A check that ended a program at that limit, such as during an antivirus scan, runs once more at the next status, and its result is then kept until the next build of the file; while it runs again, Settings > Index keeps showing the first check's result. A blocked check retains its execution slot but cannot hold the window open at Exit. The bytes decide, because a development build reports the same version as the release it follows, and an installed Gozler, whose window runs beside the service's own `gozlerd.exe`, then never offers it. Its tooltip says "Switch the service to version 0.5.0, which matches this app." and gives that file's path on a second line. Update and the download's Install run the latest setup, which asks for permission itself, and Open Services opens `services.msc` without elevation.

### Service fixes

A fix runs a failure's commands, or downloads and starts the latest setup, and shows its current step in the owning status surface. `core::fixer` owns the distinct command and setup states, so a step of one cannot pair with the other. `app::work::fixes` runs them through the common work owner and reports steps through its bounded channel and live-window wake endpoint. Model owns the one fix, which outlives the Settings dialog; the list and Settings buttons both call `MainWindow::run_fix`.

| Step | Middle group | Progress bar | Cancel |
| --- | --- | --- | --- |
| Asking Windows | "Waiting for permission…" | none | no: the prompt is Windows' |
| Running the commands | "Starting the service…", "Installing the service…" or "Switching the service…" | moving | no: a half-run `sc.exe` command is worse than a finished one |
| Waiting for the service | "Waiting for the service to respond…" | moving | yes |
| Finding the release | "Checking for updates…" | moving | yes |
| Asking the person | "Checking for updates…", under the question | none | no: the question is modal |
| Downloading | "Downloading Gozler 0.4.0… 3.1 MB of 8.4 MB" | bytes of the setup's size | yes |
| Checking the file | "Verifying the download…" | moving | yes: stops before the setup starts |
| Starting the setup | "Closing to install Gozler 0.4.0…" | none | no |

A fix ends as done (the status line clears and the window searches again, or "Gozler is up to date."), cancelled ("Stopped waiting for the service." or "Download cancelled."; a declined question says nothing), refused ("Permission wasn't granted."), or failed: "Couldn't start the service." (or install, or switch) with Windows' reason or the exit code, "Couldn't run the commands." or "Couldn't start the setup." with Windows' words, "The service didn't respond after the commands ran.", "Couldn't check for updates. Check your internet connection and try again.", "The download failed. Check your internet connection and try again.", "Couldn't save the setup in C:\Users\…\Temp\Gozler." with Windows' reason or "The download was damaged and was deleted. Try again."

- **The commands are watched.** `app::work::fixes` joins them with `&&` into one `cmd /c`, which `win::shell::Session::start_as_administrator` starts with the `runas` verb and `SEE_MASK_NOCLOSEPROCESS`, so Windows asks for permission once, a failed command stops the ones after it, and the window never sees or passes credentials. `ERROR_CANCELLED` from the prompt is the refused result. The fix's thread waits for the process and reads its exit code.
- **A failed command says Windows' reason.** The commands run hidden as administrator, and `net start` ends with 2 for any failure, so the exit code says nothing. Each command therefore appends what it writes, and its errors, to a file in the person's `%TEMP%`. When the commands fail, the window reads the last line that says something and shows it after a translated sentence, as it shows the daemon's English detail: "The service could not be started. The service cannot be started, either because it is disabled or because it has no enabled devices associated with it." `net`'s closing pointer to `NET HELPMSG` is skipped, because it says nothing itself. `net` writes in the console's code page and `gozlerd` in UTF-8, so the line is read as UTF-8 when it is valid UTF-8, and in the console's code page otherwise. Without such a line, the sentence gives the exit code. The file is deleted when the commands end, which the fix's thread waits for also after the window closed. A file that a killed Gozler left goes with the folders that the next download deletes. A `%TEMP%` that administrators cannot write makes the commands fail before they run, which is rare enough to need no other path.
- **After the commands, the fix waits up to 30 seconds for the service** to answer a status request. The window asks once when the commands end and then through the status poll, which runs while the fix waits, because a service that answered while the commands ran has already stopped the poll. An answer before the commands end does not end the fix, because the commands may still fail.
- **Use local asks, then points the service at the local program.** A message box captioned "Use local" asks "Switch to the local service?", says "Installed version: 0.3.0" and "Compatible version: 0.3.0 (2026-10-19 21:10)" on two lines, offers Switch, with the administrator shield, as the default, and Cancel, and says where the new version comes from in its footer, beside an information icon: "Found in: C:\Source\gozler\target\debug". The service refuses the window before it says its version, so the installed version is what the service's program prints for `--version`; the line is left out when that fails. Then its commands run that `gozlerd.exe install`, the Install fix's commands, which change the service's configuration to that file, and then stop and start the service. `install` comes first, because it changes only the configuration of a service that runs, so a failed `install` leaves the service running its old program. Nothing is copied: the running service locks its program, and the setup that installed it still owns that file. A later setup points the service back at its own `gozlerd.exe`. The window stays open and searches again once the service answers.
- **Update, Downgrade and the download's Install ask before they download.** They ask GitHub for the latest release, as Check for updates does, and take its asset `gozler-<version>-x64-Setup.exe` (`core::update::setup_to_install`). Then a message box (see "Feedback"), owned by the Settings dialog while it is open and else by the window, asks. Its title names the command, as Windows' own dialogs do, and its body gives the versions and its footer, beside an information icon, says where the new version comes from, because nobody reads long text:

  | | Update | Downgrade |
  | --- | --- | --- |
  | Title | "Update" | "Downgrade" |
  | Question | "Update Gozler to version 0.4.0?" | "Downgrade Gozler to version 0.3.0?" |
  | Body | "Installed version: 0.3.0 (2026-10-19 21:10)" | the same |
  | Footer | "You'll download 3.74 MB from GitHub." | the same |
  | Icon | none | warning, as Windows marks a choice the person may regret |
  | Buttons | Update, the default, and Cancel | Downgrade and Cancel, the default |

  The installed version is the window's, with a local build's time. No line of these dialogs wraps: the message box sets its width from its longest line, measured in its own fonts, footer included, at most the width of the monitor's work area. The values in a body line up: the message box measures each label, such as "Installed version:", in its font, which is proportional, and puts spaces after the shorter labels until each value starts within half a space of the others (`win::dialog::message::aligned`). The download's Install asks "Install Gozler 0.4.0?" and says "You'll download 3.9 MB from GitHub. This app closes while the setup installs.". The buttons carry the window's words, because Windows' common Cancel follows the Windows display language. Cancel ends the fix with nothing in the status bar. When the release gives no setup, a message box says "The latest Gozler release has no setup that can be verified, so nothing was downloaded.".
- **The download** goes over HTTPS to a folder of its own in `%TEMP%\Gozler\`, named by the process and the fix, so a stopped download that ends late never deletes the next one's file. A download first deletes such folders that are older than a day, which hold the setups that ran before. It reads the file back and compares its SHA-256 with the asset's `digest`. A file that differs is deleted and the fix fails as damaged; a file that cannot be written or read back, such as one that antivirus software took away, fails with Windows' reason; a release without a digest gives no setup, because a setup that cannot be checked is not run. The window then starts the setup and closes, because the setup replaces `gozler-ui.exe`, which a running window locks; the setup's own window shows the install and offers to start Gozler again.
- **The window closes for the setup only outside every modal loop.** Settings, the service report, a message box or the folder picker may be open when the setup starts, and destroying the window inside one leaves that loop running on a destroyed owner. So the window posts `WM_QUIT` instead of closing: the loops of a dialog, a message box and the file dialog each end on it and post it again, and the window closes once its own message loop has returned (`MainWindow::close_for_setup`). A menu's loop neither ends on `WM_QUIT` nor posts it again, so an open menu is ended first (`win::window::quit_modal_loops`). A dialog that `WM_QUIT` ends returns its default button's ID and leaves its owner disabled, and so does the file dialog, so `win::window::quit_ended_modal` enables the owner, and each counts as cancelled: a Custom date or size is not applied on the way out, and a window that stays, because the person kept the file operations, can be used.
- **The setup asks for permission itself, after Gozler has closed.** The window starts it as a double-click does, not with `runas`, because the setup restarts Gozler as the person who started it, and with `runas` that would be the administrator. The window therefore cannot see a refused prompt; the person sees the prompt and answers it.
- **An update from another window closes the first window too.** At Install, the setup asks it to exit, as a start of another build does (see "Window lifetime"), and stops with "Gozler is still running" only when the person keeps its file operations. An open dialog, such as Settings, first closes as its Cancel does, so what the person typed there and did not save is lost. Setup sends the registered message `gozler.ui.close_dialogs` for this, and again until none is open, for up to 10 seconds. The window answers at once and ends the dialogs' loops with `WM_QUIT`, as for its own update, and then its message loop runs on, so the request to exit reaches it outside every modal loop.
- **A release older than this window is a downgrade,** never an update: its version is lower than the window's, or it is the same and GitHub published it before this local build was built, so its setup would put the build's changes back. A release of the window's own version is not older for a release build, so a window from a release can repair its own service. The status bar names only a newer release.
- **No fix runs by itself;** each starts from a click on its button, because each changes the machine or downloads a program.
- **One fix runs at a time.** While one runs, every repair button is disabled, in the list and on the Service page. Open Services stays enabled, because it starts nothing that a fix could meet.
- **Cancel ends interest in a cancellable fix step.** The worker checks cancellation while waiting for the service and between download reads, and cleans up a stopped download's partial file. A later fix can be accepted without waiting on the UI thread, but its execution waits for the old native call and cleanup to release the bounded slot. Old events cannot update the newer fix.
- **Closing the window closes the fix's delivery** without waiting on the UI thread. Accepted repair commands finish off UI; a download loses interest and finishes its cancellation and partial-file cleanup there. This cleanup is independent of settings and recovery writes (window rule 5).

### Filter pane

A pane on the left, shown and hidden with View > Filters (`C13`). Its width follows its widest measured caption. A header heads the pane: the title "Filters" at the left, in the semibold of the window's font, as Settings' page headings are, and at the right a toolbar with Clear and Hide filters. Clear runs Clear filters (`C21`), is enabled only while a filter is set, and has the tooltip "Clear all filters.". Hide filters shows only an arrow that points left into a bar, the side the pane goes to (`Glyph::OpenPane`, as Microsoft names it), with the tooltip "Hide filters", and runs View > Filters. While the pane is hidden, a toolbar button with the arrow that points right, out of the bar (`Glyph::ClosePane`), and the tooltip "Show filters" stands at the left margin of the search row, and runs View > Filters too. Hide filters and Show filters have no access key, as the copy icons have none. When the pane hides with the focus in it, the focus moves to the search box, because a toolbar button takes no focus. There is no close button and no pin: hiding keeps the pane one click away, and a pin needs a pane that hides by itself, which Gozler does not have. Under the header comes one group per filter. When the window is shorter than the pane, the controls under the header scroll and the header stays, because the lists need about 630 px at 100 %, and at 150 % a 1080p screen cannot hold them beside the rest of the window. The wheel scrolls them as many lines at a notch as Windows' mouse setting says, or a page, as it does the lists. Choose folder… spans the pane, with the same edges as its lists and boxes, so it is not part of the window's one button width. Groups combine with AND, and with the typed text; a group left at its first choice adds nothing.

Each group except Location produces one clause of query text, such as `audio:`. The window parses that text on its own, with gozler's parser, and adds its clauses to those of the typed text, as `gozler` does for `-r` and `-parent`. So the parser stays the only owner of the syntax, and nothing the person types changes what a filter means: an unclosed `"`, a trailing `|` or a typed `ext:` stays inside the typed text.

| Group | Control | Choices | Adds |
| --- | --- | --- | --- |
| Kind | list view, with an icon before each kind and one selection | All, Folders, Files, Audio, Archives, Documents, Executables, Pictures, Videos | `folder:`, `file:`, or the type function of the kind, such as `audio:`, so a filter and the function find the same files, as in Everything (**Owner ruling**, 2026-12-30) |
| Location | list view, with Choose folder… below it | Everywhere, each indexed volume by its mount prefix, and the chosen folders | the scope, as `-path` |
| | check box | Only directly in this folder | the parent folder, as `-parent` |
| Date modified | combo box | Any time, Today, Yesterday, Last 7 days, Last 30 days, Last 365 days, Custom… | `dm:today`, …, `dm:2026-01-01..2026-03-31` |
| Size | combo box | Any size, the size words with their ranges, such as "Tiny (up to 10 KB)", Custom… | `size:empty`, …, `size:1mb..10mb` |
| Attributes | one combo box each for Hidden, System, Read-only, Link, Compressed and Encrypted | Any, Only, Exclude | `attrib:h` or `!attrib:h` |

- **Location** lists the volumes from status, and a volume that is not complete shows its phase after its name ("D:\ (indexing)"). Choose folder… is a button, not a list item, so moving through the list with the arrow keys never opens a dialog. It opens the Windows folder picker (`IFileOpenDialog` with `FOS_PICKFOLDERS`), and the chosen folder becomes a selected list item; Cancel keeps the previous choice. Every Windows folder picker and save dialog opens at the folder in question, which a worker looks up (`win::work::start_folder`); when the folder's server has not answered after 0.3 seconds, the dialog opens where Windows chooses. Each chosen folder, also from Search in this folder (`C12`), stays an item of its own, so the person can go back to an earlier one, and choosing a listed folder again selects it. The list keeps the 5 latest, as many as it shows rows, and the oldest leaves first. They are saved with the other filter choices, and Clear filters keeps them. A path wider than the list loses its middle, as Windows shortens a path, so its drive and last folder stay visible, and the list's info tip shows it whole.
- **Custom…** opens its dialog when the drop-down list closes on it, or on `Enter`. Moving onto it with the arrow keys while the list is closed opens nothing and keeps the previous clause, and Cancel in the dialog returns the combo box to the previous choice. Custom date has From and To, each a box for a typed date such as `2026-10-11`, which may stay empty: From alone adds `dm:>=FROM`, and To alone `dm:<=TO`. A date picker has no dark form, so the boxes are edit boxes in light and in dark. A new range opens with From at 7 days ago and To empty, because a range from today alone is what Today already gives. Custom size has Minimum and Maximum, either of which may be empty, and a unit. A custom range shows as its own item above Custom…, such as "At least 1 MB", so the combo box always shows the filter that is set.
- **No counts beside the choices,** because a count is one totals search per choice, which multiplies the cost of every keystroke.
- **Other attribute letters** are left to `attrib:` in the search box, because sixteen combo boxes would bury the six that people use.

### Inspector pane

A pane under the list, behind a splitter, shown and hidden with View > Inspector. Its height is saved, and the first height fits every field of one entry. Values are read-only edit controls, so the person can select and copy any part of them, as in File Explorer's Properties. Its sums come from the selection's files, so they need no request of their own.

- **One entry:** the icon, the name, then Folder, Size (the formatted size and the exact bytes, or "Unknown"; once when the two read the same, as "16 bytes"), Date modified (to the second, then its age in the muted text colour: "· 2 hours ago", or "· in 2 days" for a date to come), Writes ("412, 1.9 GB in the last hour", with "at least" before a Written that is only the least the writes put on the disk, and, when no byte is known, why: "3 in the last hour, bytes unknown: written inside the file" for a write over data in place, or "bytes unknown" otherwise (`text::writes_in_words`); empty for an entry with no writes in the last hour, or whose writes are unknown, so the row stays and the rows and buttons below it never move), and Attributes (each as a word, such as "Hidden, System, Archive"). The icon is the shell's large icon of the entry, in a static icon control. There is no line for the full path, which is the folder and the name, for the type, which the name's extension and its icon show, or for the drive, which starts the folder. For a folder, Size shows the summed size of its files and how many files and folders are below it, "2 KB (2,048 bytes) in 7 files and 2 folders", leaving out a kind there is none of, from a totals search scoped to the folder, as `gozler -get-folder-size` asks. The service answers it from the sums it keeps, without a walk (see "Sizes and dates"), so the field stays empty for an answer that arrives within `core::work::BUSY` (300 ms), and only then says "Calculating…", which the answer replaces in place; every user gets the same numbers. A new selection cancels the request (`T7`). From a service that sends no files and folders apart, the field shows the number of entries, "in 9 items".
- **Copy icons:** right after the name and right after the folder stands a toolbar of one button with the copy icon (`Glyph::Copy`, see "Look"), 16 px at 100 % in a square as high as a field row, 8 px after the text and centred on its line. It shows no border or background until the mouse is on it or it is pressed; it is always visible, so a first-time user finds it. It runs Copy name or Copy folder, so the status bar says what it copied, and its tooltip is that command's name. Tab does not reach it; Edit > Copy name, Copy path and Copy folder do the same. A text too long for its line ends in an ellipsis before the icon, so the icon stays visible.
- **Hide inspector** is a toolbar button at the right end of the heading's row, with only the arrow that points down, the way the pane goes (`Glyph::ChevronDown`), and the tooltip "Hide inspector". It runs View > Inspector. While the pane is hidden, Show inspector, with the arrow that points up (`Glyph::ChevronUp`) and the tooltip "Show inspector", stands at the right end of the status bar (see "Status bar") and runs View > Inspector too, so the pane is one click away without the menu. Neither has an access key, as the copy icons have none. When the pane hides with the focus in it, the focus moves to the search box, as when the filter pane hides.
- **Copy path** is a text button at the right end of the Date modified row, as wide as the buttons below and with its right edge on theirs, because the full path has no line of its own. It runs Copy path. The date and its age end before it.
- **Explore, Open location and Open** stand at the right end of one entry's last row, Attributes, centred on it, in that order from the left, so Open, the one used most, is at the right edge and the buttons end the content, however tall the pane is. They share one width with Copy path and have the gap between related controls. The row's value ends before them, so no control overlaps them. The lowest pane shows every row.
- **Long values:** a value too long for its line ends in "…", and a path loses its middle, as Windows shortens one, while the value does not have the focus; with the focus, it holds its whole text, so the person selects what is there. The values work with the mouse only: Tab does not reach them and their labels have no access keys (owner ruling), and the Copy commands copy the name, the path and the folder.
- **Age and muted text:** the age is in the largest whole unit, rounded down, the same way for the past and the future: "just now" under a minute, then minutes, hours, days under 30 days, months of 30 days under a year, then years. It is computed from the current time when it shows, and again every minute while one entry shows. The muted text colour is the system gray text colour, and in high contrast the normal text colour, because there gray means unavailable. The age is a text of its own after the date, which keeps the normal colour, and ends in "…" when the line is too short.
- **Several entries:** how many files and how many folders, and the summed size of the selected files, with unknown sizes counted apart: "12.4 MB, 2 files unknown". Folder contents are not added, because a selected folder and a selected file below it would be counted twice. While the selection is read, the heading says how many rows are selected, and the size is empty until the files arrive.
- **Nothing selected:** the number of matches when available, and the hint "Select an item to see its details.", including before the first search, so the empty pane says what it is for.

### Export

File > Export results… opens the Windows save dialog (`IFileSaveDialog`) with the formats CSV, TSV and TXT. The export is one `Export` request with no limit, so it writes every match of the shown search, not only the rows the list reaches. The request thread writes each page through `gozler_core::output` as it arrives, so a CSV or TSV file holds the same bytes as `gozler -export-csv FILE` with `-size`, `-dm`, `-dc`, `-ext` and `-attributes` for the visible columns, and a TXT file holds the full paths, as `-export-txt` writes them. Name and Path are parts of the full path, so the full path stands for both. The thread sends a progress reply about twice a second, which the status bar's middle group shows. When a volume was not ready, or the search tests values that the index does not have for every file, the file is kept and the result says "Exported 1,204 rows to results.csv. Results might be incomplete." A failure to create or write the file is the export's own outcome, apart from the daemon failures, and a cancelled or failed export deletes its partial file.

### Settings dialog

File > Settings… opens a dialog with a page list on the left and the page on the right, as Everything's Options dialog does: General, Search, Files, Context menu, Keyboard, SSD wear, Index, Service and Visibility. The first six are the person's own settings, and the last three are about the service. Each page is a child-dialog template, made when it first shows, so the dialog opens without making every page's controls; the dialog's copy of the settings holds the values of a page not made yet. Its push buttons get the one width of "Look" from every page's captions, also those of a page not made yet. Each page has its name as a heading, its controls in sections and, on every page but Service and Visibility, Reset at its bottom right, which sets that page's controls to their defaults without applying them. **Reset all,** at the bottom left on the row of OK, Cancel and Apply, starts Gozler again as a new installation, as TinyTorrent2's Reset all does, because each page's Reset already restores that page. It asks first, with Cancel as the default, because it cannot be undone. Then Gozler exits as File > Exit does, `run` deletes `ui.json` and the sign-in entry, and the window opens again, so the favorites and the saved renames are gone, and every setting, the match controls, the sort, the columns, the panes, the filters and the one-time notices are a new installation's. The Include settings and the list on the Visibility page stay, because the service keeps them and changing them asks for administrator rights. **Every page has one layout, so the eye learns it once.** The page's name stands at the top, a quarter larger and semibold. Each group's title is semibold and ends in a colon. Labels and titles share one column at the left edge, and boxes and check boxes a second one, so each column has one straight edge; a table takes the whole width, and its icons and texts start under their headers. A group of check boxes or option buttons has its title at its left; a group of labelled boxes or a table has it above, and so do the lines of SSD wear, which start at the left edge. A line one pixel high (`IDC_DIVIDER`) separates groups. A note that explains a control is muted (`captions::SETTINGS_NOTES`), and longer help is in a tooltip. Windows draws every part. A check box or option button whose caption goes on from its group's title, and a table, give a screen reader that title as part of their name.

**Index, Service and Visibility start with their answer:** a large icon, a few words in the heading's font and a muted note, such as "Running" and "Uses 395 MB of memory.", so one look tells the state. The icon has a color only for a state that is good, needs care or is bad (`core::glyph::Tone`), and the words always say the state too, so nothing depends on the color. The service's failure shows on all three, in few words, with the full message in the answer's tooltip; Index and Visibility send the person to the Service page when that page has the button that fixes it. Tables (`win::controls::CellList`) show the details below, each state with its icon. The texts of a column start at one place, also where a cell has no icon.

- **A search box across the top of the dialog**, with Clear at its right and the page list and the page in a row below it, keeps the pages whose name or captions hold every word typed, each at the start of a word, ignoring case, so a few letters find a setting without matching inside words: "upd" finds General, by "Check for updates", and "dates" finds nothing. The shown page stays while it is kept; otherwise the first kept page shows, and when none is kept, the page area says "No settings match your search." A setting that Apply refuses shows its page, and empties the search when the search left that page out. On every page, a caption that holds a word of the search shows in bold, because the page list says only which page holds the setting; a page's heading and its groups' titles keep their own font.

- **The settings change what Gozler does, never how it looks.** The look follows File Explorer and Windows ("Look"), because the owner does not want appearance settings. Show sizes in is the owner's exception: File Explorer shows KB and Total Commander bytes, and people compare sizes with both. Memory use in the status bar is another, which TinyTorrent2 has too: the figures cost a status request every 2 seconds, so the person turns them on. The function key bar in Commander mode is a third, as Total Commander's "Show function key buttons" is: a person who knows the keys can give the bar's row to the panels. An option of Everything comes in only when it changes what Gozler finds or does, and Gozler does not already decide it (see "Not planned").
- **General, Search, Files, Context menu, Keyboard and SSD wear are the person's settings,** saved in their `ui.json`. Service shows the service's state, which one service keeps for every user of the PC, so anyone can read it without administrator permission. Index and Visibility are the service's settings: Index decides what the index holds, and Visibility who sees every file, for every user, so anyone can read them and only an administrator saves them (see "The Index page" and "The Visibility page"). Rebuild all, on the Index page, also needs an administrator.
- The dialog edits its own copy of the settings (window rule 1). While it runs, Windows disables the main window and the accelerators do not run, but replies still reach the main window, which handles them as usual. Apply and OK check the input (see "Dialogs"), then give the copy to the model and save it. `core::settings::SettingsDraft` decides what Apply's outcome leaves on the pages: a shortcut that Windows refuses applies nothing, a registry setting whose write failed shows its earlier value again, and the service's settings (the Include settings and the list on Visibility) stay edited, with the administrator shield on OK and Apply, until they are saved. It also holds the text of a number box that its range refuses, so whether Apply is enabled is one rule of the copy. The dialog tells the model which page it shows, so the main window's status poll serves Index, Service and Visibility, and a 2-second timer of its own only shows the model's latest status on them. When the dialog opened while the service gave no settings, it takes them once the service answers.

| Page | Group | Setting | Default |
| --- | --- | --- | --- |
| General | Display | Language | Windows default |
| | | Theme: Windows default, Light or Dark | Windows default |
| | Show | Icons in menus, buttons and lists | on |
| | | Memory use in the status bar | off, as in TinyTorrent2 |
| | | Function key bar in Commander mode | off |
| | Formats | Show sizes in: Bytes, KB or MB | KB, as File Explorer |
| | | Short date format: Date/Time, Date only or Relative date | Date/Time |
| | Starting | Start when I sign in to Windows | off |
| | | Check for updates at startup | off |
| | | Allow only one window at a time | on |
| | Closing | Keep running in the notification area | on, as in Everything |
| Search | Search box | Search as I type | on, `Enter` acts on the result; off, `Enter` runs the search |
| | | Show every file and folder when the box is empty | on, as in Everything; off, the empty search shows nothing (`S6`) |
| | Select the text | When I click the box | on |
| | | When the window is activated | off |
| | Open search results with | Folders, Files, File location: each an edit box with Browse…; the Use Total Commander link | empty |
| Files | Copy and move | Existing files: Replace older files, Update changed files, Keep both, Skip existing files | Replace older files |
| | Other programs | External viewer, Editor, Comparison tool: each an edit box with Browse… | empty |
| | Num + and Num − | Select files only, Also select folders | Also select folders |
| Context menu | — | each item of the row menu, with Open as Open (folders) and Open (files), and when the menu shows it | — |
| | the selected item's name | Shown, Only with Shift, Hidden | Shown |
| Keyboard | From any program | Separate Show Search and Show Commander boxes capture the keys pressed, the Windows key included; each Clear removes its shortcut, as `Backspace` in that box does | none |
| | Commands | Find; the list of commands; the shortcuts of the selected command, with Add…, Edit… and Remove | the defaults of "Commands" |
| SSD wear | Warn me about | see "The SSD wear page" | — |
| Index | — | the answer: the entries indexed now, and after OK | — |
| | — | each drive with its state, its entries and what is left out of it; Rebuild all and Modify… | every drive, nothing left out |
| | Drives | Index new fixed drives automatically | on |
| | Leave out | Hidden files and folders; System files and folders | off |
| | | Names to leave out: name patterns separated by `;` | empty |
| | Also index | Dates created: the Date created column and `dc:` | off |
| Service | — | the answer: the service's state and memory, with the failure's fix and Report | — |
| | Programs | the service's program and the gozlerd.exe beside the window, and Use local | — |
| Visibility | — | the answer: what the person sees | — |
| | Who sees every file | Every user | on only when the list holds Everyone |
| | | the list, with Add… and Remove | the list the service keeps; empty until the setup or an administrator stores one |

"Select the text: When the window is activated" acts only when the person switches to Gozler from another program; closing one of Gozler's own dialogs leaves the focus where it was.

### The General page

Setup uses Inno's native destination and component pages, followed by progress and completion. When it finds goz or another copy of Gozler, the Keep or remove other programs page comes first. The destination page shows the install folder, Browse and Inno's required space. The default is Program Files; an upgrade retains its installed folder and does not offer relocation, so Browse is disabled and the line that asks to select it says that an update stays in the same folder. The divider above the buttons carries no text, and Back, Next and Cancel have equal gaps between them. Native path and disk-space validation run before installation. An existing folder is reused without a confirmation; uninstall removes installed files and empty folders, preserving files it did not install. Cleanup never removes the selected destination.

The components page is titled Choose settings. A first interactive install starts with the native Standard install (recommended) type selected. Its components enable sign-in startup, keeping the app in the notification area after closing its window, Win+S to show Search, and the default SSD wear and file system alerts (see "Wear alarm"). The checkboxes and the Standard summary list them in that order: the app starts, stays, opens and warns. `AlwaysShowComponentsList=no` hides the checkboxes under Standard. In their place, under the type choice, Standard shows a short list of what it turns on, which ends by saying that Advanced changes it; the text above the type choice is empty. Advanced install is Inno's custom type and shows the checkboxes. Each checkbox's text is one line, so the rows have one height, and the list ends after its last row. The text of any two rows, and of any two lines of the Standard summary, is 8 pixels apart. A line separates the visibility checkbox, which Standard never turns on, from the others. The required disk space shows only on the folder page, because the settings don't change it. When the person picks a type, Inno records that type and the boxes ticked at that moment; changing a checkbox selects Advanced, and when the ticked boxes again equal the record, Inno selects the recorded type again. So after the person picks Advanced, ticking Standard's four boxes keeps Advanced. Picking Standard restores those choices and clears a visibility grant. All components use `disablenouninstallwarning`, because deselecting a preference does not uninstall files. Alerts, sign-in and keep-running are independent. Alerts work only while Gozler runs. Setup does not say so; the SSD wear page asks to turn on sign-in startup and keep-running when a warning is turned on without them. Rust validates and saves the choices through `--setup-settings`.

Setup offers one shortcut component, checked by default on a fresh install: use Win+S to show Search, replacing Windows Search and Win+Shift+S. It remains independent of sign-in. Other shortcuts are configured under File > Settings > Keyboard; Setup has no key capture or shortcut-validity rules. An update with a different saved shortcut offers to switch Search to Win+S, unchecked, and preserves the saved one unless Win+S is selected. Unchecking an existing Win+S shortcut saves no Search shortcut. The app validates every shortcut through `ShowShortcut::from_name`. The visibility component appears only on a fresh interactive install with a signed-in user. Broader name visibility is unchecked and requires an explicit choice. Reinstalling over an installed copy is an upgrade and preserves the list; uninstalling first resets it.

On an interactive update, `UsePreviousSetupType=no` prevents Inno from restoring its previous type and component selections. Setup extracts the bundled app, lets Users read and run that copy, because Setup's temporary folder admits only the account that elevated, and runs it hidden as the original user with `--read-setup-settings Win+S`, the shortcut Setup offers. This uses the incoming version's settings parser and alert rules on every upgrade. The app reads preferences and the sign-in registry value without writing settings. Its exit code (`startup::setup_answer`) is 256 plus 1 for sign-in startup, 2 for keep running, 4 if any SSD wear or file system warning is on, 8 when the saved Search shortcut is the offered one and 16 when another is saved. Setup starts the update in Advanced install, with the components checked according to the answer. If the reader cannot run or returns an error, Advanced shows a message and keeps the saved settings. Standard remains available.

A saved shortcut stays visible even when sign-in is off. On an Advanced upgrade, Setup passes `keep` for each final component selection that matches the saved choice. The app leaves `ui.json` alone when it keeps all three file choices. Selecting Standard applies the four Standard components, including the default warning states and thresholds, even when alerts were already checked. For shortcuts, `keep` preserves any binding, `-` clears it and `Win+S` selects the only binding offered by Setup. The installed app saves changes as the user who started Setup and restores the previous Windows shortcut overrides when the shortcut changes while Gozler is closed, including when Launch is unchecked. The window's shortcut owner applies the saved bindings when it next runs. A silent install preserves the choices.

Full uninstall removes the desktop user's preferences, sign-in registration and Gozler registry key, and the machine's settings. It restores Windows shortcuts before removing their backup. On a fresh interactive install, the newly installed app runs that same cleanup after files are copied, before the service starts and selected choices are saved; shared settings are cleared at the same point. Cleanup failures display a message and installation continues. The elevated helper enables the privileges needed to open the desktop shell's user token, duplicates it as a primary token, starts cleanup with that token and profile, and waits for child exit before uninstall removes the executable. Cleanup initializes COM on its worker and records failures in `ui-error.log`. It deletes only `ui.json` and `ui.json.tmp`, leaving saved file operations intact; it does not traverse other users' profiles. Uninstall without a signed-in session skips desktop cleanup. A desktop cleanup failure displays its Windows error and lets uninstall continue. Older uninstall-log shortcut commands are accepted as no-ops because cleanup already handles the correct user's shortcuts. Upgrades and silent installs skip the fresh-install reset.

Before it replaces files, Setup ends each `gozler.exe` that runs from its own folder (`EndSearches`), and so does uninstall. A shell that is ended while it starts a search leaves a process that Windows created and never let run. It locks its file and answers no request to close, so Inno's own message could only be shown again and again. A search only reads, so ending one loses no data. `installer/Test-Update.ps1` updates over such a process in the `programs` job of `ci.yml`.

Setup also closes each other `gozler-ui.exe` that runs from its own folder (`CloseOtherWindows`), and so does uninstall, because it locks its file as the first window does. A window started with `--data-dir` has its own class and mutex, and another window has no mutex, so the request to the first window finds neither. Setup asks each such window on its desktop to exit, as it asks the first window, and stops with "Gozler is still running" when one stays. It then ends each process that is left in its own Windows session: one whose window is on another desktop, as a test's window can be, or does not answer. No message reaches such a window, and the person cannot exit a window they cannot see, so Inno's own message could only say that the file cannot be replaced. The window of another signed-in user is left alone, because it can be in the middle of a move and only that user can answer its Exit question; Inno's message then says that the file is in use. A `gozler-ui.exe` of another folder is left alone too. `installer/Test-Update.ps1` also updates over a `gozler-ui.exe` that was never let run, and over a window with `--data-dir` and an open Settings dialog, which has to exit on request.

Setup stops the service with `net stop` after preparation succeeds. Service-start, settings-save and PATH failures display a message and retain Inno's normal completion page; a service-start failure also skips saving the choices and removing other copies. The cleanup page offers to remove detected goz and older Gozler copies, and Setup removes the selected ones after the new service starts; silent installation removes none. The native file manifest owns this installation's files, and the native uninstall command removes the service.

Setup's resizable What's new window uses Inno's native RichEdit viewer. An update offers it on the destination page, the components page and the final page. Packaging formats the current release's Markdown headings, bold text, code and bullets as embedded RTF. The Markdown remains the source for GitHub release notes; no notes file needs to be shipped beside Setup.

The page reads in five groups: Display holds Language and Theme; Show the icons, the memory use and the function key bar; Formats the sizes and the short date format; Starting and Closing the check boxes that decide when Gozler starts and stops.

Compact sizes throughout the window use whole bytes and KB, then up to three
significant digits from MB upward. Extra digits are dropped rather than rounded;
precision is automatic, with no separate setting. The Size column keeps the
chosen unit and its rounding rules below.

- **Show sizes in** sets how the Size column shows sizes, folder sizes included: KB, rounded up, as File Explorer shows them; MB with two decimals, rounded up to the hundredth, so a file that is not empty never shows 0.00 MB; or Bytes, the exact count, as Total Commander shows it. Each uses the regional number format. The status bar, the inspector and Export keep their own formats. Applying a change fits Search's columns again and sizes both panels' Size columns for the new unit. Size's minimum includes the singular unit and the largest supported size, even before any rows arrive, so larger values in later rows cannot be clipped by a fill.
- **Short date format** applies to Search's Date modified and Date created columns and both panels' Date modified columns. Every cell shows the Windows short date and time when it fits its column, measured in the list's font with its cell padding. When it does not fit, Date/Time keeps it, Date only falls back to the Windows short date, and Relative date uses one short label: Now for less than a minute in either direction; Yesterday or Tomorrow for an adjacent local calendar day; otherwise, on the same local day, a whole number of minutes or hours, such as "5 min ago", "In 5 min", "3 hr ago" or "In 3 hr". Other days fall back to the Windows short date. Column sizing measures the full date and time, so a fallback never holds a column at its shorter width. Relative labels refresh once a minute while the window is on screen, without reading disk or changing column widths. The inspector and Export keep their exact timestamps, and sorting always compares timestamps. The saved `date_format` defaults to Date/Time when missing or damaged.
- **Keep running in the notification area** decides what Close does and whether the shortcut works after the window closes (see "Window lifetime").
- **Start at sign-in** writes the `gozler` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, `"<this gozler-ui.exe>" --sign-in`, which starts Gozler as "Window lifetime" says. The check box shows on only when that value exists and Windows has not turned it off: Task Manager's Startup apps page and Windows Settings turn an entry off without removing it, by a `gozler` value under `...\Explorer\StartupApproved\Run` whose first byte is odd. That format is not documented; Task Manager writes 2 for on and 3 for off. Turning the check box on deletes that value, and off deletes both. The registry is the only copy, so the check box and Task Manager never disagree. Uninstalling Gozler removes both values.
- **Allow only one window at a time** decides what a second start does (see "Window lifetime").
- **Icons in menus, buttons and lists** shows or hides every icon beside a text (see "Look"), at once, Settings included; off, the window looks as it did before it had icons: no icon column in the menus, buttons and the Kind list as narrow as their text, and status bar totals without their icon. The icon-only buttons keep their icons, because they have no text, and so do the answers of Index, Service and Visibility, because they show a state. It is a setting because the icons are new and might not render well on every machine.
- **Memory use in the status bar** shows the status bar's memory group (see "Status bar"). Off, the default, as in TinyTorrent2, the group has no part, the right group takes its width, and the app neither asks for status nor reads its own memory for it. Apply shows the group at once, with the app's figure read then; the service's and the NTFS driver's arrive with the status reply that Apply asks for.
- **Function key bar in Commander mode** shows the key bar (see "The key bar"). Off, the bar and the line above it have no row, and the panels reach down to the status bar; the function keys still work. Apply lays the window out again at once.
- **Check for updates** asks `https://api.github.com/repos/SynoSoftware/gozler/releases/latest` with WinHTTP, from its own thread, when Gozler starts, until GitHub answers, and then at most once a day. A newer tag shows in the status bar's right group, where a click runs Update; Gozler downloads and installs a release only when the person clicks Update or Install and then accepts the question (see "Service fixes"). A failed request is ignored, because no update is worth a message. On, Gozler also asks once when it finds the service older than the window, so the service's fix button can read Downgrade before the click (see "Daemon failures"). Off, Gozler makes no network request but the one after Help > Check for updates or a click on Update, Downgrade or Install.
- **Help > Check for updates…** asks GitHub at once, in both modes and whatever the setting, as in TinyTorrent2, and is disabled only while a fix runs. It is the Update fix: a newer release asks "Update Gozler to version 0.4.0?"; otherwise the status bar says "Gozler is up to date.", unless the service is older than the window, which the release's setup repairs, so the question asks then too. A failed request says "Couldn't check for updates. Check your internet connection and try again.", because the person asked.

### The Search page

The page sets the search box and the programs that open a result.

- **Open search results with** holds the three open commands, Folders, Files and File location, each in an edit box with Browse…. They serve Search only (see Searching): Folders runs for Open (`C1`) on a folder, Files for Open on a file, and File location for `C2`. A person who browses with another file manager, such as Total Commander, sets them, so a result opens there. An empty Folders or Files command shows the result in Commander. An empty File location command opens the folder in File Explorer with the entry selected. Commander mode never runs them. In a command, `%1` is the entry's full path, as in Everything and Windows' own commands, so a command copied from inside Everything's `$exec(...)` works as it is. With several entries selected, the command runs once for each. Explore (`C26`) ignores the commands and always uses File Explorer. The commands keep the keys `open_folders`, `open_files` and `open_file_location` in `ui.json`. Each empty box shows what it does, and its tooltip says which actions run the command and what `%1` is. The Use Total Commander link stands under the boxes.
- **Browse…** opens the Windows file dialog for programs and writes the chosen program in quotes, followed by ` "%1"`, or ` "%1" "%2"` for the Comparison tool. The three buttons of a page have no access key, because one letter cannot name three buttons; Tab reaches them.
- **Use Total Commander** fills Folders and Files with `"<path>" /O /A /P=L /L="%1"`, because nobody remembers Total Commander's options, and leaves File location alone. It finds Total Commander in the index with one search, `file: totalcmd*.exe` sorted newest first, and takes `TOTALCMD64.EXE`, or `TOTALCMD.EXE` when there is no 64-bit one; of several, it takes the newest by date modified, because an older copy is usually a backup. The boxes show the path, so the person sees which one it took. When both boxes already hold that command, a balloon on the link says "Total Commander is already set.", because the click would otherwise seem to do nothing. When it finds none, a balloon on the link says so and the commands keep their text; while the service cannot search, the balloon gives the service's message. The dialog stays responsive while the request runs, and closing it cancels the request. Like every change on the page, the filled commands apply with OK or Apply.

### The Files page

The page sets what both modes do with files: how a copy or move treats a file that is already there, the programs that show a file, and what `Num +` and `Num −` select.

- **Existing files** is the saved copy policy, which the Copy and Move dialogs share. Committing remembers it; Cancel leaves it unchanged. Paste and Drop capture it on acceptance and display it with their progress. Later Settings changes affect future requests. Beside Update changed files the page says "Also replaces newer files.", because the name does not.
- **External viewer** holds the command that `Alt+F3` runs on the focused file, in both modes, as Total Commander's external viewer (see "The Viewer"), in an edit box with Browse…; `%1` is the file's full path. An empty box opens the file with Windows' default program, which the box says. It keeps the key `external_viewer` in `ui.json`, and the page's Reset empties it.
- **Editor** holds the command that `F4` runs on the focused file in Commander mode, in an edit box with Browse…; `%1` is the file's full path. An empty box opens the file in Notepad, which the box says: the one in Windows' own folder, by its full path, so a program named `notepad.exe` beside the file never runs. It keeps the key `editor` in `ui.json`, and the page's Reset empties it.
- **Comparison tool** holds the command that Compare by content runs on two files, in both modes (see "Compare by content"), in an edit box with Browse…; `%1` and `%2` are the two files' full paths. An empty box opens the built-in compare window, which the box says.
- **Browse…** works as on the Search page.
- **`Num +` and `Num −`** select and clear files only, or folders too, which is the default (see "Selecting entries").

### The Context menu page

The page sets a row's context menu, as Everything's Context Menu page does: a table of the menu's items in the menu's order, each with when the menu shows it, so one look checks the whole menu. The option buttons below it change the selected item, whose name stands at their left. Open is two items, Open (folders) and Open (files), because a person may want one in the menu and not the other.

- **Shown, Only with Shift and Hidden** decide whether the row menu shows the item. Shift is read as the menu opens, by a right-click or by Shift+F10 and the Menu key, as File Explorer's extended menu does. Open follows the first selected row's kind: a folder takes Open (folders)'s setting, a file Open (files)'s. A group whose items are all hidden leaves no separator, and with every item hidden the menu does not open. A hidden item still runs from its shortcut, the menu bar and the inspector, because the setting is about the menu only. The settings are saved in `ui.json` under `context_menu`, and a missing or damaged value shows the item.
- **Gozler does not change File Explorer.** Earlier versions could add "Search with Gozler" to File Explorer's menu on folders; Gozler now removes that entry when it starts, so no item it no longer serves stays there, and uninstalling removes it too.

### The Keyboard page

The page has two parts: the separate shortcuts that show Search and Commander from any program, and the shortcuts of the window's commands. The existing `show_shortcut` setting now means Show Search, preserving the person's key; `commander_shortcut` is separate and starts empty. `app::main_window::shortcuts` owns registration, replacement and dispatch. Each registration has an ID; both native hotkeys and the shared Windows-key hook deliver that ID through `WM_HOTKEY`. The shortcut owner maps it to a mode, and every show command calls `MainWindow::show_mode` before bringing the window forward. The mode left open never decides a shortcut's destination.

- **Each shortcut to show Search or Commander needs the Windows key, or two of `Ctrl`, `Alt` and `Shift`,** because a shortcut with one of them, such as `Ctrl+F`, would take that key from every program. The box turns such a combination into `Ctrl+Alt` and the key, as the Shortcut key field of a Windows shortcut does. On keyboards with AltGr, `Ctrl+Alt` with some keys types a character, such as `@` with `Ctrl+Alt+Q` on a German keyboard; a person whose character stops working chooses another shortcut.
- **The box takes the Windows key as it is pressed,** such as `Win+S`, which the Windows hotkey control cannot enter, so the page needs no Windows key check box. While the box has the focus, a low-level keyboard hook on its own thread (`win::shortcut::Capture`) gives each key pressed to Settings instead of to the box or the shell, so `Win+E` reaches the box and does not open File Explorer. The modifiers pass, and so do `Tab` and `Esc`, because Windows switches programs and opens Task Manager with them, and `Enter` alone, which presses OK. The box shows only what Settings writes in it. Each empty box says, in gray, to press the keys together. Neither says Backspace, which also removes the shortcut, because the Clear button beside each box does that in sight. Print Screen passes through with any modifier, so a screenshot works while the box has the focus, and no shortcut uses it. A key that no shortcut can be, such as `;`, leaves the box as it is, and a balloon says which keys work.
- **A shortcut with `Ctrl`, `Alt` and `Shift` only** is a `RegisterHotKey` on the main window. When another program holds it, the dialog says so, and Gozler never takes such a shortcut from another program.
- **Windows-key shortcuts share one low-level keyboard hook** (`WH_KEYBOARD_LL`), because Explorer registers most Windows-key combinations, so `RegisterHotKey` fails for them. `win::shortcut::Registry` shares the hook between registrations; its last registration dropping stops the hook. It runs on its own thread with its own message loop, because Windows removes a low-level hook whose callback does not return within `LowLevelHooksTimeout`, and the window's thread can be inside a modal loop. The callback matches the active bindings and posts `WM_HOTKEY` with the chosen registration's ID. It owns each swallowed physical key through repeats and release, so changing modifiers while holding a key cannot switch bindings or lose its release. Before the Windows key comes up, it sends one unassigned key (`0xE8`), so the shell sees a combination and does not open Start. `Win+L` always locks the computer, so the box ignores it. While a program that runs as administrator is in front, its keys reach Windows, not Gozler.
- **Windows' own shortcut is disabled in Explorer's registry setting** for each registered shortcut that uses a letter or digit with the Windows key. The Settings worker adds those characters to `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\DisabledHotkeys`, preserving the other characters and the string's type. This setting disables the key across modifiers: `S` can disable both Windows Search's `Win+S` and screen capture's `Win+Shift+S`. Some Windows shortcuts ignore it; keys other than letters and digits retain only the live hook. The lines under the boxes say which Windows shortcut it replaces when known, that signing out applies it, unless a registered shortcut took that key already, and that other shortcuts with the same key may stop working. Gozler never restarts Explorer. The setting does not launch Gozler when it is not running.
- **Gozler restores only its own registry change** when either saved shortcut changes, is cleared, or Gozler is uninstalled. `WindowsShortcutBackup` under `HKCU\Software\Gozler` saves the added keys and prior string and type, including an absent value, before changing Explorer. The earlier single-key backup also loads. A character already present is left alone; later edits to other characters survive restoration. The backup remains until restoration succeeds, so the next first window can recover after a crash. The existing Settings writer serializes changes off the window thread; failures appear in the window and its error log. The registry override follows the saved shortcut across Exit and sign-out, so Explorer can read it at sign-in. Uninstall calls `gozler-ui --remove-settings`, which uses the same restoration. Explorer may retain its old setting until sign-out.
- **After the window closes,** the shortcut works only while Gozler keeps running in the notification area. The boxes' tooltip says so, because it concerns a setting on the General page and is help, not a warning.
- **The two lines under the boxes** show the Windows key warning, which a person must see before they apply, and are empty otherwise. Keys that the other box holds move to the box being edited, because one shortcut cannot show both modes, and a balloon on the other box says where they went, as Total Commander's key editor clears the command that had the key. Their place is fixed, so the Commands group never moves while the person types, as Windows' guidelines ask of a stable layout; each catalogue's longest warning fits them.
- **The command list** shows every command that is one item of the menu bar, of a submenu of commands or of the context menu, as its menu and its name, such as "Edit > Find" or "Edit > Files or folders only > Select only folders…", with its shortcuts. The keys of a panel's list, such as `Num +`, are not shortcuts and are not listed; a command can still have a shortcut of its own. A submenu of choices, such as Columns, Sort by or Language, the match controls and Clear filters take no command shortcut. The first rows are "Notification area > Show Search" and "Notification area > Show Commander", each with its registered shortcut, so the list shows what works in the system: it changes when Apply registers the box's shortcut, and it is empty while Windows refuses the saved one or another Gozler window holds it. The two boxes above set those shortcuts, so Add…, Edit… and Remove are disabled on those rows. "Find" keeps the commands whose name or shortcut contains the text, so `ctrl+e` finds the command that has it. A change that takes the command out of Find's result empties Find, so the command stays selected. Add… and Edit… open a small dialog, titled "Add shortcut" or "Edit shortcut", with one box labelled with the command, such as "Shortcut for Edit > Find:", which shows the keys pressed in it. `Tab`, `Esc` and `Enter` alone work the dialog, and `Backspace` alone empties the box, as on the page. It is an edit box, because Windows' hotkey control stays white in dark mode. A key that no shortcut can be, such as `;`, alone or with `Ctrl`, stays out of the box, and a balloon says which keys work. And a command can have several shortcuts, as Find has `Ctrl+F` and `Ctrl+E`.
- **The command list starts in the menus' order.** A click on Command or Shortcuts sorts by it, and a second click reverses the order. Sorted by Shortcuts, the commands without one come last in both directions, so the keys in use stand together.
- **A command shortcut needs `Ctrl`, `Alt` or a function key.** `Alt` with a letter or a digit is refused, because those keys open the menus and reach the window's controls ("Words"), and a key with neither `Ctrl` nor `Alt` is refused unless it is a function key, because the search box needs it for typing. A shortcut that another command has moves to the command being edited, and a balloon on its shortcut list names the command it came from, so two commands never share one and the person never has to remove it there first. Keys that belong to a control keep their meaning and are refused: `Tab`, `Enter`, `Esc`, `Shift+F10`, `Alt+F4`, `Ctrl+V`, `Ctrl+X`, `Ctrl+Z`, and `Ctrl` with an arrow, `Home`, `End`, `Page Up`, `Page Down`, `Backspace` or `Delete`.
- **The mode keys are fixed:** `Alt+F7` selects Search and `Alt+F12` selects Commander. The shortcut dialog refuses these keys and names their mode. Saved command bindings on these keys are removed when loaded; the other bindings remain.
- **Commander mode keeps some keys** (see "Keys"): `F3` to `F9`, `Alt+F1`, `Alt+F2`, `Alt+Left`, `Alt+Right`, `Alt+Down`, `Ctrl+D`, `Ctrl+F`, `Ctrl+L`, `Ctrl+R`, `Ctrl+S`, `Ctrl+T` and `Ctrl+W`, and `Alt` with a letter, a digit, a comma or a period. Its accelerator table leaves out a person's shortcut on one of these keys, so such a shortcut works in Search only. The shortcut dialog says so in a balloon when the person picks one of these keys, and OK still accepts it; the page shows no standing note, because the limit matters only to a person who picks such a key.
- **The menus show the person's shortcuts,** so what a menu says is always what the key does. Reset gives every command its default keys again.

### The SSD wear page

The page holds the wear alarm's six lines, "Runaway folder copies", "Too much memory held by ntfs.sys" (`WearAlarm::ntfs_memory`, a check box with no number box, because the service owns the levels; its tooltip builds the first level from `alarm::NTFS_MEMORY_LEVELS`) and its Reset. Reset and a Standard install both use `Choices::reset_wear` to restore the default warnings and thresholds. In Advanced Setup, checking alerts enables the default warnings with the saved thresholds; clearing it turns off every warning on the page (`Choices::set_alerts`). A `ui.json` from before the memory check box or the disk's day line has them follow its saved weekly disk line, because earlier installers used that line for the alerts choice. A `ui.json` without the copy warning keeps it off, because the warning was off by default when that file was written. `Choices::wear_warnings` lists the page's eight warnings once for `watches_wear` and `turns_on_wear`. The warnings come only while Gozler runs, so turning one on with Apply asks to turn on Start when I sign in and Keep running too, naming the ones that are off. The check box's tooltip explains the copy warning and says after how many repeats of a folder's path it comes (`gozler_core::index::repeats::EVENT_COPIES`, put into the text, never typed). While the service refuses the watch, which stops every warning on the page, the warnings' title says "These warnings need a newer service." The page's icon is Sync.

- **The alarm's lines** (`core::settings::WearAlarm`, saved in `ui.json` as `wear_alarm`) each turn one limit of the service's wear alarm on or off (see "Wear alarm" under the service): "Writes to one file [3,600] per hour", "Data written to one file [2] GB per hour", "Data written to one folder [10] GB per hour", "Data written by one program [8] GB per hour", "Data written by the disk in a day [2] times its usual day" and "Data written by the disk in a week [10] times a typical user". Each line is a check box with its caption, a number box and a unit, and the lines share three columns: the check boxes 150 dialog units wide, sized for the longest caption of the four languages, the number boxes at one place and width, and the units after them. The captions are short; each line's tooltip, on its check box and its number box, wraps at the page's width and says what counts, such as that the program counter counts writes to every drive, not just SSDs, and the disk lines' build a typical user's figures, the least day that warns and the days that make a usual day from the constants of `gozler_core::alarm`. A number box is disabled while its check box is off. A number outside its range is refused when OK or Apply is pressed, with a message that gives the range, but not while its line is off. Each line loads on its own: a line that is missing or damaged in `ui.json` gets its default, and the other lines keep theirs. A GB is 2^30 bytes, as the window shows sizes.
- **The first window holds one wear request while a warning is on** (`app::work::wear`), with the limits that are on and, with the copy warning off, more copies than any folder has. A change of a line starts the request again from now.

- **Disk health** is the page's last group, above Reset. It is one bordered list with the headers Disk, Used, Written and Usual day, as the Keyboard page's command list, and one row for each disk that reports its wear or the bytes written to it, as the service reads them (see "Disk health" under the service): the disk's model and its drives, such as "Samsung SSD 990 PRO 2TB (C:, D:)", "4%", the disk's own estimate of how much of its rated life it has used, "34.9 TB" in the window's compact size, and "58 GB", the day that the line "in a day" multiplies, or "Not known yet" while the service does not know it. A disk without a model shows as "Disk 1". A disk that reports neither value has no row, and a value that a disk does not report leaves its cell empty; the reason the service gives for it is not shown. No bar shows the wear.
- **The list is always as tall as its header and six rows** (**Owner decision**), so a PC with one disk shows the same table as one with six, and only a seventh disk brings its scroll bar.
- **The page asks the service when it is made,** off the window's thread through `app::work`'s settings work, and again each time Settings opens. The list stays hidden until the answer, so a quick answer shows only itself; once the answer takes `core::work::BUSY`, the list shows with "Waiting…". With no row, the list's empty text says "No disk reports its health.", "Needs a newer service" when the service cannot read the request (`ProtoError::UnknownRequest`) or is older than the window, or the service's failure.
- **The warning window** (`app::main_window::wear`), titled "Warnings", has a lead text built from its rows (`wear::Warnings::lead`). It explains disk writes when a file, folder, disk or copy row exists, the write counter when a program is listed, and the driver's memory when its row exists, each on its own line, and says that short programs may be missing while the programs of a disk's day are listed. The window lists each folder copied into itself and each limit crossed in four columns: what, such as a full path, a program's file name, a disk with its drives, or `ntfs.sys`; its kind (file, folder, program, disk, driver, or copied into itself); how much, such as "4,210 writes", "≥ 2.4 GB" when part of the bytes is unknown, or "1.6 TB in 7 days"; and the limit, such as "2 GB an hour". A file or folder that is gone shows "No longer exists". A program shows its file name, because a cell cuts a path at its end, and its tooltip the full path. Under the row of a disk's day, each program that wrote the most has a line of its own (`wear::Line`), indented and the largest writer first, with its bytes, or "71.0 GB in 19 hours" when its counting began inside the day. These lines come and go with their disk's row. A newer crossing changes the open list in place, and the selection follows what was selected (`Line::key`, `ReportList::move_rows`), so Show never opens another program's folder. The indent is spaces in the text, because a list view counts its own indent in icon widths and this list has no icons. Each warns at most once a day while Gozler runs, and a newer crossing of one already listed updates its row (`core::wear`). For a disk's day the service decides when it may warn again, so the window shows each of its crossings once. A program reply with only a file name groups rows by its opaque identifier. When an older service omits the identifier, such rows stay separate by crossing number. Show opens the selected file, folder or program in Commander, in its folder, and a volume's root folder, such as `C:\`, itself, because it has no folder to show it in; for a disk, it searches the disk's drives sorted by Written, most first, and shows the Writes and Written columns when they are hidden, as View > Columns does, so the choice is saved; the person sees what writes there now and how much, and the search keeps its results current as any search does. Show is off for a row that names nothing to open, such as a program the service named only by its file name, and for the driver's memory, whose row shows the bytes held and the level crossed, such as "7.9 GB" and "4 GB", with no "an hour".

### The Index page

The page says what the service indexes, for every user, and changes it. It follows Windows' Indexing Options, which every Windows user can meet: a list of the indexed places with what is left out of each, a Modify… button that opens a folder tree with check boxes, and a count of what is indexed. "Include settings" has the rules it edits.

- **The top of the page says** "For everyone on this PC. Changes need administrator permission.", after the administrator shield. While the settings differ from what the service applies, OK and Apply show the shield.
- **The answer** is the number of entries the index holds, and its note the number of drives. While the edited settings differ from the applied ones, the note says instead what OK would change, before it is pressed: "After OK: about 1,871,204." The service counts it with `CountIncluded`, 300 ms after the last change, through the window's worker, and a newer change cancels the older request (window rule 4). Each change, and closing Settings, also forgets the count that arrived (`Model::forget_included_count`), so the note says "After OK: counting…" until the count of the settings it shows arrives, and a late count never shows in the next Settings session. After Cancel in the status bar, it says "After OK: not counted." until the next change. An edit reads the connected drives from the status, without asking Windows for their labels. Folders checked again add ", plus folders you added", because the index does not hold them yet. It counts the whole index, not the entries the person may see, because the change reaches every user, so gozlerd gives it only to a person who sees every file (see "Visibility"). For a filtered user, whom the status names as one, the window asks for no count, and the note says that only users who see every file can see it. A count that failed says so, with the reason in the tooltip.
- **The table** has one row for each fixed NTFS or ReFS drive, named as File Explorer names it, such as "Windows (C:)", with its state, its entries and what the edited settings leave out of it. Removable drives, network drives and other filesystems are not in the list, because the daemon does not index them (see "Index coherence"). Under Left out stand the folders by their path in the drive, "None", "Whole drive", or "Other folders" when only some folders of the drive are indexed; each of those then has its own row below the drive. A row's tooltip gives the full paths, because the column cuts a long list off. The entries of a folder left out are not shown, because the index holds nothing for it. The list is read-only, as in Windows; Modify… changes it, and so does a double-click on a row.
- **A drive's state** is the service's, not the edited settings': Live, Indexing with its percentage, Doesn't update, Offline, or Not indexed, which names a drive that the service failed to index. A live drive that the last build could not read completely reads Incomplete, and its tooltip says that some names, sizes and dates aren't in the index and that Rebuild all reads the drive again. A drive that the applied settings leave out reads Left out, and one that is not connected Not connected; it keeps its row, so a choice for a docking drive is not lost. While the service does not answer, the states read Unknown.
- **The page refreshes** its states and counts every 2 seconds while it is shown. A refresh sets only the texts and cells that changed, because setting a control redraws it, and the entry counts change at nearly every refresh, so a page that set everything would flash. The list keeps its selection, and its columns only grow, so a changing number never moves them.
- **Rebuild all** has the service read every indexed drive again and build a new index, for an index the person no longer trusts; the service keeps itself current without it. It acts at once, so it shows the administrator shield, and Windows asks for permission as saving does: the window starts `gozler-ui.exe --rebuild-index` with the `runas` verb, which writes the rebuild token (see "Include settings") and exits with 0 or the Windows error code, and the window then sends `SettingsSaved`. The dialog waits for the answer, with OK, Cancel, Apply, Reset all and Rebuild all disabled, and a failure says "Couldn't rebuild the index." with Windows' words. While a drive rebuilds it reads Indexing, and searches give incomplete results. The button is enabled while the service answers, and its tooltip says what it does.
- **Modify… opens Indexed folders,** Windows' "Indexed Locations" dialog: a tree of each drive with its label, opened one level deep so the folders to uncheck are in view, the hint "Clear a folder's check box to leave it out of the index. To index only some folders, clear the drive, then select those folders.", and a summary of the indexed folders, where selecting a row opens the tree to that folder. Its OK puts the choices on the page for the Settings dialog's OK or Apply.
- **The tree lists the folders on the drive, not in the index,** so a folder that is left out can be checked again. It lists a folder's subfolders, the drives' roots included, on a thread of its own when the folder first opens, because a folder such as `C:\Windows\WinSxS` takes most of a second to list and a sleeping disk takes seconds to wake, and adds them when they arrive. Each item that the tree adds, removes or checks costs Windows an accessibility event, up to a few tenths of a millisecond, so the 24,408 folders of WinSxS take seconds. The dialog therefore adds them, and sets the check boxes after a click, 15 ms at a time between the person's input; a folder opens with its first subfolders, and the rest follow. The newest work goes first, so a folder the person opens, or a click, does not wait behind a large folder, and while a click's check boxes are set, the rows in view get theirs first in each slice, so the person never sees or clicks an old one. A summary row whose folder is not listed yet opens the tree once the folders on the way are in it. OK and Cancel close the dialog at once, and the window removes the tree's items afterwards the same way. As in File Explorer's folder tree, the tree has no horizontal scroll bar (`TVS_NOHSCROLL`, with `TVS_EX_AUTOHSCROLL`), because a tree with the bar measures every name that opening a folder shows: 1.4 s for WinSxS. It does not scroll sideways under the pointer, so a folder nested deeper than the tree is wide shows cut off at the right; Space still sets the selected folder's check box. It does not open a junction or a symbolic link, because they lead elsewhere. A partial check box means that some folders below it differ.
- **Clicking a check box sets the folder and everything below it,** and drops the choices below it, as Windows' folder trees do: a checked folder becomes unchecked, and an unchecked or partial one checked. The dialog sets every check box from the settings after each click, so the control's own partial step never shows.
- **Dates created** has the service keep each entry's date created, for the Date created column and `dc:` (see "Include settings"). It is off by default, because it adds 8 bytes an entry to the service's memory (`gozler_core::index::CREATED_ENTRY_BYTES`). Its note says how much that is for the entries the service holds, "Uses about 20 MB more service memory.", summed from the last status reply, and says only "Uses more service memory." while the status has no entries. Its tooltip lists what the index always holds, and why. It takes over Everything's Index date created, as Rebuild all takes over Force Rebuild.
- Folder sizes cost about 8 bytes a folder, 2.2 MB for the 270,137 folders on the owner's machine against 196 MB for the whole index, so they are always held and need no setting.
- **Saving asks Windows for permission.** OK or Apply writes the settings to a file in the temporary folder and starts `gozler-ui.exe --save-include <file>` with the `runas` verb, so Windows shows its permission prompt. That copy writes the registry value, and the Visibility list when it changed too, and exits with 0, or with the Windows error code, which the window shows in a message. A thread of its own waits for the person's answer and for that copy, so the window keeps working; the dialog waits for the answer, with OK, Cancel, Apply and Reset all disabled. Once the settings are saved, the window sends `SettingsSaved` itself, so the copy never waits for the service, and after OK the dialog closes. A person who says no to the prompt leaves the dialog open with the settings unsaved; the person's other settings apply as usual.
- **While the service gives no settings,** the answer says why and the controls that change them are disabled, because the window knows neither the settings nor the drives.

### The Service page

- **The answer** is the service's state: Running, with the memory it uses, Starting, Stopped, Turned off, Not installed, Out of date, State unknown, Wrong program or Connection lost. Its note says what that means for a search, and its tooltip gives the whole message of the list. A search that the service refused is no failure of the service, so it reads Running.
- **Start and Report** stand at the answer's right. The first is the failure's fix, such as Update or Turn on, the same as the list's. Both always show, so nothing moves: a button with nothing to offer is disabled, as Windows' Services dialog disables Start while a service runs. Without a fix, the fix's button reads Start, with no shield and no tooltip.
- **Report** opens the service's report, the text that `gozler --status` prints, in English as `gozler` prints it, in a read-only box in a monospaced font, because the report aligns its values in a column. Copy selects the whole report and copies it, so a person can paste it into a bug report, and the selection stays visible while Copy has the focus. The button is enabled while the service answers, because only then is there a report. The report shows the service's state at the moment it opened; it does not change while it is open, so the copied text is the text the person read.
- **The table says which programs run.** Installed is the gozlerd.exe that the service's configuration names, and Local the one beside the window, when there is one. Each has its state, version, date modified and folder, with the whole path in its tooltip. The date has seconds, because two builds can print the same version. Installed reads In use while the service answers, Unknown when the failure does not tell the program's state, and otherwise the answer's state. Local reads Same build when it holds the service program's bytes, Fits this app when Use local offers it, and otherwise Other build, whose version is Unknown because it is never run. A local file that is not the pair of an installed window (see "Daemon failures") says in its tooltip why Use local is not available. The table keeps its files while the service does not answer, because they are read from the disk.
- **Use local** stands under the table, disabled with its caption while it has nothing to offer. A developer who runs a new window against an older debug service sees the two builds differ and switches with one click and Windows' permission prompt.

### The Visibility page

The page shows and changes the list of users and groups who see every file; "Visibility" has the rules it edits. It reads the list from the registry when Settings opens, and anyone may read it.

- **The top of the page says** that the settings are for everyone on this PC and need administrator permission, in the Index page's words. While the list differs from the stored one, OK and Apply show the administrator shield.
- **The answer says what the person sees,** from the status, which the page asks for when it shows: "You see every file", "You see some files", with the note that these are the ones in folders they can open, or, when gozlerd could not tell who they are, "You see no files". While the service does not answer, it names that failure, and points to the Service page when that page can fix it. It says what the service decides now, not what the edited list would decide, so it changes after OK or Apply.
- **Who sees every file** is the check box Every user and the list below it. The list has one row for each entry, by its account name as Windows gives it (`DOMAIN\name`), by its SID string while Windows has not answered, by the line itself when a hand edit stored a line that is not a SID, or, for a SID that Windows knows no account for, such as a deleted account's, "Account unknown (S-1-5-21-…)", as Windows' permission editor shows it. The names come from a thread of its own, because asking can wait on a domain controller. Its Condition column says "As administrator" for the Administrators group: the window runs without elevation, and Windows then gives an administrator's token that group for deny only (see "Visibility"), so an administrator who adds it would otherwise see no change. Add… and Remove stand below the list.
- **Every user** is checked when the list holds Everyone. Checking it adds Everyone and clearing it removes Everyone, so it stores nothing of its own, and Everyone shows as a row of the list too.
- **Add… opens Windows' Select Users or Groups dialog,** the one Windows' own permission editors open, for the users and groups of this PC and of its domain. It adds those the person chose that the list does not hold. If the dialog cannot open, a message box says "Couldn't open Select Users or Groups." with Windows' words. **Remove** takes the selected row off the list and selects the row that takes its place; it is disabled while no row is selected. When Remove takes the last row, the focus moves to Add…, because a disabled button keeps the focus but takes no key.
- **An empty list says** "No users or groups." in the list's area.
- **A note below the list says** that everyone else sees only what they can open. It is empty while Every user is checked, because then there is no one else, and while the list could not be read.
- **A list that cannot be read changes nothing.** The check box, the list and Add… are disabled and the list's area says "Couldn't read the list." with Windows' words, because saving a list that was never read would replace the stored one.
- **Only a real change is saved.** An account picked again, or Everyone turned on and off, leaves the list as it was, so OK and Apply show no shield and ask Windows for nothing. The window compares two lists as sets, ignoring case, because the service reads the list as a set: a list that is only reordered, or whose SID strings differ only in letter case, counts as unchanged.
- **Saving asks Windows for permission once for all the service's settings.** OK or Apply starts the same `gozler-ui.exe --save-include <file>` copy, with the `runas` verb, as the Index page does, and that copy writes each service setting that changed, so a change to both pages asks once. A failure shows "Couldn't save the settings for everyone on this PC." with Windows' words. The service reads the list for each search, so a change to the list alone sends no `SettingsSaved`. Once the list is saved, the main window's Search list searches again, as F5 does, also while Commander mode shows, because it keeps its results until it shows again; in Commander mode each panel reads its folder again, and in Search the panels read theirs when they next show. The window also asks for the status, so the answer shows what the person sees now.
- **The page has no Reset, and Reset all leaves the list alone,** because the service keeps it for every user and changing it asks for administrator rights.

### Dialogs

Every dialog follows the same rules, so the person never has to look for a button:

- The buttons are at the bottom right, in the Windows order: OK, Cancel, then Apply where there is one. About and Search syntax have one button, Close; Service report has Copy and Close.
- OK is the default button and `Enter` presses it; `Esc` is Cancel.
- Apply is disabled until a value changes. OK applies and closes. Cancel closes and changes nothing that Apply has not already applied.
- Focus starts on the first field, and Tab moves through the fields in reading order.
- A dialog checks its input when OK or Apply is pressed. An invalid field shows a balloon tip that says what to enter, focus moves to it, and the dialog stays open. The balloon goes when the person edits the field, moves the dialog or switches to another window.

About uses TinyTorrent's lightweight acrylic popup appearance: Gozler's identity, description, window and service versions, and copyright on the left, with equal-sized publisher, source and Credits cards on the right. The owner approved this painted surface on 2026-10-30. Native static controls and buttons retain their accessible names, Tab order and activation; the existing modal dialog owns focus, Escape and lifetime. Close is at the top right and OK at the bottom right. The background moves the window through Windows' caption hit test, as rawBit does. Buffered GDI paint applies TinyTorrent's premultiplied tint over the Windows blur, with opaque fallbacks for disabled transparency and high contrast. The surface is light or dark as the window is (`win::dark`), using system colors in high contrast. Fonts and geometry scale together on a DPI change and fit the monitor's work area without scrollbars. There is no UI framework or splash timer. The publisher opens `https://synapse.sr`; source and Credits use the package repository, `https://github.com/SynoSoftware/gozler`, with Credits linking directly to `ACKNOWLEDGMENTS.md`. All three open through the shell work owner.

Custom date needs at least one date, each a real one, and From on or before To; with both boxes empty, OK stays disabled. Custom size takes numbers with the Windows decimal separator, at least one of them, and Minimum no larger than Maximum. The open commands take any text, so a command that cannot start shows its message when it is used ("Feedback"). The shortcuts follow "The Keyboard page", and each refusal names what to choose instead.

The window also does what a Windows user expects without being told: Shift+F10 and the Menu key open the context menu at the focused row, `Alt+Enter` opens Properties, as in File Explorer. Every task works with the mouse alone, and every task but selecting part of an inspector value works with the keyboard alone.

**Owner ruling: in the main window, Tab reaches only the search box and the results.** Tab after typing a search therefore reaches the results at once, as in Everything. The owner prefers shortcuts to Tab stops: the status bar's Cancel is not one, because File > Cancel and `Esc` in the results stop the job it shows, and a toolbar button never is one. Every other control is for the mouse, its access key, a menu command or a shortcut, and the inspector's values are for the mouse only (see "Inspector pane"). Those controls keep their tab stop only so a label's access key reaches the control after it; from such a control, Tab goes to the results and Shift+Tab to the search box (`commands::tab_stop`).

### Where settings are saved

`%LOCALAPPDATA%\Gozler\ui.json`, found through the Windows known-folder API, is written by the window alone: to a temporary file, then renamed over the old one. A setting is written at once: when Settings applies, when the Language menu changes the language, and when a copy or move starts with another choice for the files that exist at the destination, which the next one offers first. The window's own state, such as a panel's folder, is written a minute after its first change that is not saved yet, and later changes wait for that same write instead of putting it off; it is also written when the window hides, at Exit, and with any setting written at once, such as the choice a copy or move starts with. So a window that ends without Exit, such as one ended by a crash or a rebuild, loses at most a minute of navigation, and a person who keeps navigating causes one write a minute, not one for each folder. `MainWindow::apply` looks for a change after each accepted transition, and `MainWindow::note_saved_state` after each other change that can touch the saved state, the panels' folders, sorts and active panel and the Viewer's size, place, Wrap long lines and text size included. Both start the timer only when that state changed. A save writes over the file only the settings that changed since this window's last save, a setting being a key of `settings` or `window`, and keeps the others, so a setting that another window saved meanwhile stays; nothing is written when nothing changed, and a save that failed is not tried again until the next change. The placement is recorded on every `WM_WINDOWPOSCHANGED` once the window shows, so maximize, a snap or `Win+Arrow` is saved, and a window that starts in the notification area keeps the saved placement. The column order is saved after a header drag. A value that is missing or damaged falls back to its default, and a failed save shows its message ("Feedback"). `gozler-ui --data-dir <folder>` keeps `ui.json` and `ui-error.log` in another folder instead, so a test never touches the person's settings. It holds two groups:

- `settings`: the settings above, with the language as a language tag, such as `de`, or absent for Windows default.
- `window`: the placement, the mode (a file without it opens in Search), column order and visibility, the sort, whether the filter pane is shown and its choices, whether the inspector is shown and its height, the match controls, whether the tray notification has been shown, each panel's folder, sort and last folders and which panel is active, the Viewer's size, place, Wrap long lines and text size, and the compare window's size, place, check boxes, extra lines, two-line list, Above each other and text size.

The keys are the file format, so renaming a key needs a migration.

The read/merge/write runs on one persistence worker. It reads the latest file
at each attempt and keeps unrelated keys saved by another window. Only a
missing or damaged file is written whole; a file that cannot be read now, such
as one that another program locks, stays as it is and the save fails. Queuing a
save advances this window's attempted baseline even on failure, preserving the
retry-on-next-change rule. Failures are logged on the worker before delivery,
so closing the UI cannot discard a deferred error without a record.

Settings/recovery finalization starts after the window is destroyed and never
joins its writer on the UI thread. Essential writes can retain the invisible
process until they finish. Completion has its own signal, since
setup may already have posted WM_QUIT. At Windows session end, the destroyed
window's thread dispatches messages for at most two seconds, preserves an
earlier quit for outer loops, then returns. Windows may terminate the writer
afterward, so the newest state cannot be guaranteed at sign-out; atomic file
replacement keeps the last valid file. Nonessential readers lose delivery and
large discarded payloads retire off UI; accepted-mutation cleanup has its own
background lifetime.

### Language

The window's text is translated, and the person changes the language while the window runs.

- **Two places choose it.** The Language menu, the last item of the menu bar, aligned right, with a radio mark on the current choice, is one click from the window and stays in the same place in every language. The Language list at the top of Settings > General is where Everything and TinyTorrent2 keep it. Both list "Windows default", then each shipped language by its name in the current language and, when that differs, its own name in brackets, as Chrome does: "Dutch (Nederlands)" in English, "Nederlands" in Dutch. The translated name reads as a word of the current language, which "Nederlands" alone did not for an English reader, and the own name lets a person who picked a language they cannot read still find their own. Both show even when only English ships, so the window has one layout.
- **At once.** A click in the Language menu changes the language immediately, with no restart, and saves the choice; in Settings, OK or Apply does the same. `MainWindow::set_language` loads the new `Strings`, records the choice and the strings in a statement of its own, and runs `apply_text`, whose changes the window paints once, when the update ends (see "Painting"). A combo box, list box or list view gets its items again with the same selection index. A selection set by a message sends no `CBN_SELCHANGE` or `LBN_SELCHANGE`, and the Kind list's `LVN_ITEMCHANGED` selects the kind the filter already holds, so no filter changes and no search starts. The typed search, the results, the selection, the scroll position and the focus are never touched, and no search runs again, because the results do not depend on the language (`T12`). The switch takes about 100 to 150 ms on the owner's laptop, which is accepted for a rare, deliberate choice. After Apply, the open Settings dialog keeps its text and shows the new language the next time it opens, because changing the text of four open pages would need a second caption pass for one moment.
- **Windows default** is the choice until the person makes another. It takes the first language in the Windows display language list that the window ships, or its parent language (`pt` for `pt-BR`), and English when none matches. Numbers, dates and times follow the Windows regional format in every language, because the region is a separate Windows choice: Windows formats them (`GetNumberFormatEx`, `GetDateFormatEx`, `GetTimeFormatEx`), through a `Numbers` value that `win` implements and the tests implement in English, and a `WM_SETTINGCHANGE` with `intl` runs `apply_text`.
- **What stays in English:** the search syntax, such as `ext:` and the size words, because a query must mean the same in every language, so Help > Search syntax shows it from the same tables as `gozler --help`: the examples that use no option, in their search-box form, and the notes that hold for a search box, plus two notes on the Match list, because the term descriptions describe Anywhere and a regular expression there reads the whole box; the detail that the daemon or a library gives, such as why a regular expression does not compile, which follows a translated sentence, because the daemon sends English text and no code; the service report that Report opens, because it is `gozler --status`'s text, which a bug report quotes as `gozler` prints it; paths, names, exported files and copied text, which are data; and Windows' own dialogs, which follow the Windows display language. The parser's messages are translated in full, with what to do, because a mistyped search is the failure a person meets most.
- **Catalogues.** `resources/en.json` holds every key and its English text, and another language is `<tag>.json` with the same keys, grouped by surface in one level of objects with snake_case names, such as `menu.export`. Placeholders are numbered, `{0}`, so a translation may reorder them. A counted message has an `_one` and an `_other` form; the first shipped language that needs another plural rule takes it from the ICU that Windows includes (`uplrules_select`), and no ICU is bundled. Text is plain data, and a menu item, dialog label or button holds its access key as `&`, so each language chooses its own letters. Size units, such as "MB", are catalogue messages.
- **Loading.** `include_str!` embeds each catalogue, and a table in `core::text` lists each language's tag, its own name, the key of its translated name and its catalogue. Every catalogue names every shipped language in its `language` group, such as `language.dutch`, so listing the languages loads no other catalogue. The loader rejects a key it has already seen, because `serde_json` keeps the last of two equal keys without a word. A message comes from the language, then its parent language, always whole with all its plural forms; a translated message whose key English lacks, or whose placeholders differ from English, is ignored. A missing translation does not fall back to English: a message that the language and its parent both lack shows as its dotted key, such as `settings_index.after_ok`, so a person sees the gap and nothing panics. A catalogue that does not parse is a build defect that the catalogue test catches; at run time each of its messages shows as its dotted name. Another language ships when the owner adds its catalogue, its row in the table and its name in every catalogue.
- **The core reports codes, not sentences.** The window maps each `QueryError` variant with its typed reason and each `VolumePhase` to a key with a `match`, which fails to compile when a variant is added. Attribute letters are `char`s, so the catalogue test checks that every letter has its key.
- **The pseudo-language** `qps-ploc`, the tag Windows uses for its own long-text pseudo-locale, is generated from `en.json` by `build.rs`, only with the crate's `pseudo-language` feature. A message of up to 12 characters becomes twice as long and a longer one 50 % longer, with accented letters, keeping placeholders and access keys, so a screenshot shows where a control still clips. A shipped executable never contains it.

### Memory budget

The release `gozler-ui.exe` stays under 16 MB of private bytes in steady state: after the empty search has been scrolled to its last reachable row, with no selection held. The full cache of 32,768 rows takes about 6.5 MB, at about 200 bytes a row for the average full path of about 110 characters. When a commit raises the measured figure by more than 1 MB, its message says why. Two actions that the person starts use more, only while they last: a large selection holds its files, about 20 MB for 100,000 rows, until it changes, and a large copy builds its clipboard data once, about 22 MB for 100,000 paths, which Windows owns after the copy. The window stays responsive during both: no message waits more than 100 ms.

Commander mode holds more, in proportion to what its panels show, so the 16 MB describes Search. A folder panel holds about 116 bytes for each entry of its folder, which makes about 116 MB for a folder of a million entries while the panel shows it: an entry is at most 64 bytes (a test pins it), plus its row's index and its name on the heap. Its date created takes 8 of them, and 8 more point to what gozlerd gave it besides a folder's size, which only an entry with a value of a chosen column holds on the heap. An entry keeps a hash of its folded name, not the folded name, to stay within that size. A search panel caches its rows as Search's list does, about 7 MB for its two chunks, and drops them when it leaves the search. A Viewer keeps at most 16 blocks of 64 KB, 1 MB, whatever the file's size; only while Copy runs does it hold the selected bytes and their text (see "The Viewer").

The last measurement, at f5573d9, before the panels' rows were drawn by the list view (6bb243a), with `docs/research/file-manager/scripts/stage7-memory.ps1`: both panels listed hold 8.80 MB; one search panel with `*` on all drives, 2.26 million results, adds 6.96 MB against a budget of 7.5 MB; two such search panels add 14.43 MB against 15 MB; leaving both searches and filling them again adds nothing (-0.46 MB); and Search, scrolled to its last row, holds 10.44 MB against its 16 MB. It is to be run again on the current code. Commander mode's minimum client width was 833 DIP in English, 859 in Spanish and 853 in Dutch and Turkish (`stage7-minwidth.ps1`), set by the panels' search row. The key bar's icons add 20 DIP to each of its six buttons, so it now sets Spanish's, whose widest caption is `F7 Nueva carpeta`, at about 879 DIP, and the others stay at 833, 853 and 853. These figures are worked out from the layout's rule and Segoe UI's character widths, not measured: run `stage7-minwidth.ps1` again and record what it gives.

gozlerd's memory grows with the volumes, so its budgets are per entry and per search, and `crates/gozler-core/tests/memory.rs` fails the build when a change passes one. Each budget is its measured figure plus 1%, the most a feature may add. Over its 100,000 files, an index allocates at most 107.92 bytes per entry (106.86 measured), and the window's first chunk, 16,384 rows with the sums, holds at most 294,099 bytes of heap at its peak for the empty search (291,188 measured) and 548,476 for `report`, a word in most names (543,046 measured). The test counts the bytes the heap gives and takes back, so its figures repeat exactly. A change that needs more raises the budget, and its commit says why. The service's working set, which also holds the kept result snapshots and the allocator's free memory, shows in `gozler --status`.

### How normal changes land

| Change | Where it lands |
| --- | --- |
| A new command | a row in "Commands", a row in `core::commands`, and its `MainWindow` method |
| A new column | a `Column` entry in `core`, and its arm in `text::cell`, which the `LVN_GETDISPINFO` handler calls |
| A new filter | `Filters` and its clause text, one control, and its rectangle in `Layout::compute` |
| A new Settings page | one child-dialog template and its dialog procedure |
| A new control or window | `win::dark` themes a control made in code through `win::controls::child`, a dialog template's controls through the dialog's walk, and a new top-level window before it is shown. A colour the code chooses comes from `system_color`, never a constant |
| A new text | a key in `en.json` and in every other catalogue, which otherwise shows the dotted key, and the function that formats it (window rule 12) |
| A new language | its `<tag>.json` in `resources/`, a row in the language table, and its name in the `language` group of every catalogue |
| A right-to-left language | the main window and the dialogs created with `WS_EX_LAYOUTRTL`, which mirrors their coordinates, so `Layout::compute` does not change; whether a switch between directions must create the controls again is not verified |
| A second top-level window | another window procedure with the same trampoline, and `win::window::own_keys` when it takes its own keys, as the Viewer does |

## Commander mode

Commander mode is the window's second mode: a file manager that works like Norton Commander. A person who knows Norton Commander or Total Commander presses the same keys and gets the same result. Search is the other mode. A panel lists the disk itself and takes only the folder sizes from gozlerd, because gozlerd does not index USB, network and FAT drives, and a file manager must browse them. The disk work of a file operation is done by the engine, `gozler-fileops` (see "File operations"); this chapter says what the person sees and does.

**Owner decisions.** These are settled:

- **A Norton Commander style mode,** with Norton Commander's keys:

  | Key | Result |
  | --- | --- |
  | `F3` | view the file, as text or as hex |
  | `F4` | edit the file in the person's editor |
  | `F5` | copy to the other panel |
  | `F6` | move to the other panel, or rename |
  | `F7` | new folder |
  | `F8` | delete |
  | `Alt+F7` | show Search, the window's search with gozlerd; `Ctrl+F` searches in the panel |
  | `Alt`+a letter | quick search: go to the first name that starts with the letters |
  | `Alt+F1`, `Alt+F2` | change the left or the right panel's drive or folder |

- **gozlerd finds the files and gives the folder sizes.** Each folder in a panel shows its size, which gozlerd already knows, without a key press.
- **Copy, move and delete are as fast as possible,** with the engine's methods: parallel deletion and the copy engine that measures faster.
- **Only the asked features:** the keys above, with what makes them usable, such as selecting several entries for `F5`, and the features the owner approved since: Back and Forward, the filter, tabs, and drops on a panel. "Not planned" lists what this left out.
- **No Recycle Bin.** Every delete is permanent and fast. A person who wants the Recycle Bin uses File Explorer.
- **Operations run in the background,** with a queue (see "Waits").
- **The window never waits for disk work:** a command replies when the person's choice is recorded, the disk work runs on a worker, and its progress shows on the operation.
- **No custom drawing for little gain.** The list view draws the panels' rows and Windows draws the key bar's buttons, because a drawn imitation needs care in every theme and still does not look or work quite like the real control.

### Commander mode's window

| Area | Control |
| --- | --- |
| Top | the menu bar |
| Left half, right half | a panel: its tabs while a panel has two or more, the drive button and the path box, the list, the filter's row while it is open, and the status line |
| Under the panels | the key bar |
| Bottom edge | the status bar |

- **Commander mode and Search share one window.** View > Search and View > Commander choose the mode, and the window opens in the mode it closed in. Choosing the active mode keeps it active. When Search shows again, its list scrolls its focused row, or else its first selected row, into view. Each panel takes half the window, with no splitter between them. The filter pane and the inspector belong to Search, and Commander mode does not show them.
- **Switching modes keeps each mode's state:** the search text, its results and the panels' folders. While Search shows, the panels stop watching their folders and ask gozlerd nothing, because a watched folder on a USB drive blocks its removal and nobody sees the changes. Choosing Commander starts both panels' readings in the background. Search stays visible until both initial listings are ready, and the panels, columns and active cursor then appear in one presenter update. Later switches keep the panels' previous listings during their refresh. A slow initial reading has the status bar's Cancel; cancelling or choosing another destination leaves Search visible and stops the hidden panels' watches.
- **The title is "Gozler",** because a title that names one panel's folder would be wrong for the other.
- **Show Commander** (the tray or its shortcut from any program) explicitly selects Commander mode and focuses the active panel's list. Show Search explicitly selects Search, and a second start shows the window in the mode the person left it in (see "Window lifetime").

### A panel

- **The drive button** shows the drive letter, such as `C:`, and opens the drive menu (see "The drive menu"), so the mouse reaches it too. A folder on a share shows `\\`.
- **The path box** shows the full path of the panel's folder, and its arrow lists the visited folders (see "Back and Forward"). `Ctrl+L` or a click focuses it, with its text selected. The person types a path and presses `Enter` to go there. `%USERPROFILE%` and the other environment variables are expanded, as File Explorer does. A relative path, such as `..\Other`, is joined to the panel's folder. Double quotes around the whole path, as Copy path writes them, are dropped. A file's path shows its folder with the file focused. `Esc` puts the folder's path back and returns the focus to the list. When the path box loses the focus without `Enter`, such as from a click in the list, it also puts the folder's path back. The path box decides nothing from the disk: the panel's reading thread opens the typed path, and the list keeps the old folder's rows until it has. A typed path that cannot be opened then leaves the panel in its folder, and a message box says why, such as "D:\Old doesn't exist." or "Windows couldn't open D:\Private: Access is denied." A junction or symbolic link whose target is gone names that target, as in "C:\Skills\review is a link to C:\Tools\review, which doesn't exist.", because the link itself exists and shows in Search (`win::folder::link_target`). When it closes, the path box has the focus with the typed text selected, so the person corrects it.
- **A folder that Windows refuses for lack of permission,** such as `C:\Windows\Prefetch`, can open as administrator, as File Explorer offers Continue for a folder that it may not open. When the window runs with an administrator's filtered token, which is how Windows runs an administrator's programs (`win::instance::may_run_as_administrator`), a question says "You don't have permission to open C:\Windows\Prefetch.", with Continue, which shows the administrator shield, and Cancel. Continue starts `gozler-ui.exe --open <path>` with the `runas` verb, on the shell worker's thread, because the call waits for Windows' permission prompt. That copy replaces this window (see "Running windows") and shows the folder in Commander, and Gozler then runs as administrator until the person exits it, so a later protected folder opens without a question. A refused prompt leaves the panel where it was, with nothing more to say. A window that already runs as administrator, or runs for a standard user, shows the message box instead, because elevating gains it nothing, or asks for another account, whose Gozler has other settings. So does a folder on a share or a mapped network drive (`win::folder::on_this_pc`), because the file server decides who opens it, and a program that runs as administrator does not see drives mapped without it. A folder that administrators may not open either, such as `C:\System Volume Information`, still offers Continue, as File Explorer does, because this window cannot read that folder's permissions; the window that runs as administrator then shows the message box.
- **The list** is a virtual list view in report mode, as Search's is, so a folder of a million entries shows at once. It shows four columns until the person hides them, and after them the columns the person chooses:

  | Column | Content |
  | --- | --- |
  | Name | the full name, with the extension's icon, as in Search |
  | Ext | the extension without its dot; empty for a folder |
  | Size | a file's size, in the unit of Settings > General's "Show sizes in", as in Search (see "Results list"); a folder's size from gozlerd, or "Folder" while gozlerd does not know it |
  | Date modified | as in Search |
  | Date created | chosen; as in Search, from the folder's listing, so it shows on every drive |
  | Attributes | chosen; the attribute letters, as in Search, from the listing |
  | Writes, Written | chosen; as in Search, from gozlerd (see "Folder sizes"), with `≥` and an empty Written cell as Search shows them, and the same sort; empty for no writes, an unknown value or a drive gozlerd does not index |
  | Files, Folders | chosen; for a folder, how many files and folders are below it, as in Search, from gozlerd |

  - **Each panel chooses its columns,** as Total Commander's panels do: View > Columns in Commander mode, and a right-click on a panel's header, which makes that panel active first, show and hide the columns of the active panel. Both list every Search column, in Search's order and with Search's names, and run the same command (`Model::toggle_panel_column`). Name cannot be hidden, so it shows checked and disabled, as in Search. Path is a search panel's Folder column; a folder panel lists it disabled, because every row of it is in the same folder (`Panel::can_show`). The header menu has no Fit column, Auto fit or Fit columns, because a panel's columns always fill its list and a panel has no fit of its own. The columns keep a fixed order (`PanelColumn::ALL`), in a folder panel and a search panel alike. `ui.json` saves with each panel the chosen columns it shows (`SavedPanel::columns`) and the four it hid (`SavedPanel::hidden`), so a file from before the four could be hidden shows them, with its chosen columns after them; a column name a file names that this version does not know is left out, so the panel keeps its other settings. A column that shows values the rows were read without asks gozlerd again: a folder panel asks for its sizes, and a search panel searches again.
  - The first row is `..` in every folder except a drive's or a share's root. Its icon is Windows' open folder (`SIID_FOLDEROPEN`), which is already in the system image list, so the list draws it as it draws every other icon (**Owner decision**: no arrow, because the native control wins over a detail of the prototype; on Windows 11 the small open folder looks almost like a closed one, and that is accepted). It has no size and no date, and no command acts on it.
  - Folders come first, then files. Each group is sorted by the chosen column. Names compare by their folded form, as Search's name sort does, so the two modes order names the same.
  - A click on a column header sorts by it, and a second click reverses the order. View > Sort by offers the same orders for the active panel, except Path. A search panel can sort by its Folder header. The first sort by Size, Date modified, Date created, Files, Folders, Writes or Written puts the largest, newest or most first, as in Search. The header shows the arrow. A search panel's gozlerd sorts its results. A folder panel sorts on its reading thread and sorts again when gozlerd supplies the sizes, counts or writes the sort needs. It asks for counts when sorted by Files or Folders even if the column is hidden. Blank counts come last in either direction. Attributes shows a set of flags and has no sort order.
  - Hidden and system entries are shown, in the gray text color, as File Explorer shows them when "Hidden items" is on. A copy of a folder copies them too, so the person must see them.
  - The columns fill the list's width by Search's rules and at Search's times (see "Results list"), with Auto fit always on, because a panel's header menu only chooses columns. Ext, Size, Date modified and the chosen columns but Attributes get exactly their widest cell, never less and never more, as their Search columns do. A changed choice of columns makes the list's columns after the first that changed again, in one update, and fills them. Name and a search panel's Folder share the rest; a cut name ends in "…", and the label tip shows it whole. Another folder and a search panel's new results fill after 300 ms, as a new search does, and a new order fills as its rows show, as Search's sort does. Folder sizes that arrive and changes on the disk fill only when they cut a value off. If a background change moves a focused entry that was visible, it stays in view. The columns fit after the native selection and focus finish applying, including updates written over several turns. The person can drag a column's divider; widths are not saved.
- **The status line** under the list counts the panel's entries, without `..`, and shows the free space of the panel's drive at its right end, so before `F5` the person compares the selection's size with the other panel's free space without leaving the panel:

  | Case | Left | Right |
  | --- | --- | --- |
  | Nothing selected | "14 items · 5.2 GB" | "120 GB free" |
  | A filter that leaves some out, nothing selected | "2 of 6 items · 779 KB" | "120 GB free" |
  | Entries selected | "3 of 14 selected · 4.2 GB" | "120 GB free" |
  | A search panel | "1,204 results in C:\Users\me", or "3 of 1,204 selected · 4.2 GB" | the searched drive's free space; for All drives, the focused result's full folder, because the Folder column may cut it off. A folder that does not fit loses its middle, so the drive and the last folders stay |

  The size adds the sizes of the counted files and folders, in the short form of Search's status bar (see "Status bar"), such as "4.2 GB", because the Size column's one unit does not compare at a glance with the free space. A panel's files always have their size, so the size sums the known sizes and counts the folders without one, as "14 items · (3.4 GB, 12 unknown)". A search panel's selection counts the same way: an entry with no known size, such as every folder for a person who does not see every file (see "Visibility"), is counted as unknown, and never hides the sum of the others. It never says only "size unknown": when no counted size is known, it shows the count alone, as "(12 unknown)" (**Owner ruling**: show what is known and how many are not). Until gozlerd first answers the sizes asked for a folder just listed, a sum that lacks some shows no size, "14 items", because the folders are not yet unknown, only not yet asked, and the line would flash "(…, 12 unknown)" on each move into a folder. The panel keeps the sum as entries come and go, so a large folder is never added up again. The free space is read on a thread, and again after each change in the panel.
- **The active panel** has the focus. Its focused row shows which panel is active, and both path boxes look alike (**Owner ruling**, 2026-12-19). The other panel shows its selected entries in the gray that Windows gives a list without the focus, and no focused row. Commands act on the active panel. The other panel's folder is the destination of `F5` and `F6`. `Tab` makes the other panel active, and so does a click anywhere in it.
- **Reading a folder** runs on the panel's own thread, so a slow network share never holds the window. The path box shows the new path at once. The list keeps the old folder's rows until the new listing replaces them in one update, so it never shows empty in between, and a folder that cannot be opened leaves the panel where it was. Only a listing that takes longer than 0.3 seconds after the folder opened (`core::work::BUSY`) shows the new folder and "Reading…" first. While the old rows show, commands and `Enter` do nothing, as on the empty list before, quick search waits for the new rows, and `Backspace` goes up from the folder the person goes to. Going to another folder cancels the reading. The thread sorts the listing by the panel's sort, so a large folder is never sorted on the window's thread. **The listing never waits for folder sizes,** in any sort, because going into a folder or up from one must be instant (**Owner ruling**, 2026-11-19): a folder whose size gozlerd has not given yet shows "Folder" and sorts as a folder without a size, so a new folder sorted by Size first shows its folders by name. When the sizes arrive (see "Folder sizes"), they fill in, a panel sorted by Size sorts its folders again on a thread, the focus and the selection stay on their entries, and the columns fill by the rules above. A focused entry that shows stays on the same row of the screen, so the rows around it take their new order while the row the person looks at does not move. **Reading the shown folder again** (after lost changes, after an operation ends, on `Ctrl+R`) keeps its rows, the focus, the selection and the scroll position until the new listing is complete, then applies it by name, so the person never loses their place.
- **The list follows the disk.** The panel watches its folder, not the subfolders, with `ReadDirectoryChangesW`, and applies each change by name, so a file that another program creates appears at once. The reading opens the watch before it lists the folder, so a change between the two is not lost: the thread reports the changes after the listing, which they then apply to. When Windows reports that it lost changes, the panel reads the folder again; a folder that is just being opened shows its listing first, so a busy folder still opens (`Panels::lost`). The focus and the selection stay on the same names. When the focused entry goes, the focus moves to the next row, and when a change brings the name back, as an editor does that saves through a temporary name, the focus returns to it. A change costs work in proportion to the change: the reading thread folds each name once, and the entry keeps a hash of it, so the window finds a name by the hash and folds a name only when the hash matches. A name that the watch reports as added, or as the new name of a rename, is the name as stored on the disk, so it matches by exact name only, and `makefile` added beside `Makefile` in a case-sensitive folder removes nothing. A removed name and the old name of a rename match without regard to case, as NTFS compares names.
- **Safe removal requires actual handle closure.** The watch's handle and a Viewer's file handle are registered with `RegisterDeviceNotificationW`. A removal query requests release from their workers and consents only after the workers acknowledge closure. If closure is still pending, Gozler denies that attempt; the person can retry once the handles close. The ensuing failure notification does not reopen a handle when Gozler itself denied the attempt. If Gozler consented and another program stops removal, it resumes the watch or Viewer instead. Explicit navigation or Retry can also reopen the drive. Removal-pending and removal-complete notifications retire the registration; the panel shows its "not ready" state with Retry. The window neither waits for a worker nor closes a handle another thread may be using.
- **A folder that Windows cannot watch,** such as one on some network shares, is read again when an operation in it ends and on `Ctrl+R`. The error of the watch's first wait tells it, `ERROR_INVALID_FUNCTION`, `ERROR_NOT_SUPPORTED` or `ERROR_INVALID_PARAMETER`, not how soon it came, because a share can refuse late and a folder can be deleted at once; any other error reads the folder again.
- **No disk call holds the window or Exit.** The threads that read a folder, watch it, read the drive labels and the free space, and read for a Viewer can block for a minute on a network share that stopped answering. They are ended with `CancelSynchronousIo`, as the engine's are, and also on a thread of its own, because that call waits for the drive when the driver cannot cancel. They are not joined at Exit, and wake the window only while it is open (window rule 5).
- **A panel remembers** its folder, its sort, its tabs and its last folders in `ui.json`, and the window remembers which panel was active. The first time, the left panel shows Documents and the right panel Downloads, the two folders a person copies between most, or `C:\` when Windows names neither. At start, a folder that no longer exists, or that Windows does not let this window open, such as one that a window running as administrator saved, is replaced by the nearest folder above it that opens; the reading thread finds it, so a saved folder on a network share never delays the start.

Structural panel calculations use the common work owner. The panel keeps an
immutable accepted row snapshot while a large listing, watcher batch, taken-file
filter or size/order calculation runs. Its private candidate owns the changes;
current selection, focus and visibility can be remapped before publication
without replaying the disk change. Rows and their place publish together. File
commands wait for a current answer, while selection and focus remain usable.
Pending structural events are bounded, and watcher batches that wait join, up to
1,000 changes. Overflow requests a fresh listing, and only a complete listing
started after every omitted end can release retained operations. While the panel
goes to another folder, that fresh listing starts the same move again, so what
waits for the folder, such as Show in Commander, still gets it. The awaited
command's end acknowledgment survives a discarded row candidate. Known folder
sizes share the previous snapshot until the reading thread has applied them,
then release it before watching. Counts and command input preparation still
have separate migration work in the architecture plan.

What the list area shows:

| State | List area | Status line |
| --- | --- | --- |
| Reading | "Reading…" | empty |
| The folder | its rows | the counts |
| An empty folder | the `..` row only | "0 items" |
| The shown drive is removed, or stops answering | "Drive E:\ isn't ready. Reconnect it and try again.", with Retry and Choose drive below it | empty |
| The shown folder is deleted | the nearest folder above it that exists, as File Explorer does | its counts |

A folder that cannot be opened, from the path box, a navigation key or the drive menu, is not a state: the panel stays in its folder, and a message box says why, as File Explorer and Total Commander do (see "Feedback", a failed action that the person started). After a navigation key or the drive menu, the path box shows the panel's folder again; after a typed path, it keeps the typed text, as above.

Choose drive opens the same menu as the drive selector above the list, with its volume names and favorites. The failed path stays until another folder opens. The recovery buttons fit the panel at its minimum size, wrapping when needed; the window reserves no room for a list of drive letters.

### Moving around

| Key | Does |
| --- | --- |
| `Up`, `Down`, `PgUp`, `PgDn`, `Home`, `End` | move the focus and keep the selection, as Total Commander's cursor does (see "Selecting entries") |
| `Enter`, a double-click | On the focused row alone, as in Total Commander: on `..`, show the parent folder; on a folder, show it; on a file, open it as Windows does (see Searching) |
| `Backspace` | show the parent folder, with the folder the person came from focused |
| `Alt+Left`, `Alt+Right` | Back and Forward (see "Back and Forward") |
| `Alt+Down` | open the path box's list of visited folders (see "Back and Forward") |
| `Ctrl+D` | open the favorites menu (see "Favorites") |
| `Ctrl+Left`, `Ctrl+Right` | show in the left or the right panel, as in Total Commander: on a folder, that folder; on `..`, the parent folder, with the folder the panel came from focused; on a file, the folder that holds it, with the file focused. The active panel stays active. A panel that already shows that folder reads nothing, so `Ctrl+Left` on a file of the left panel keeps its selection |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | show the next or the previous tab (see "Tabs") |
| `Tab`, `Shift+Tab` | make the other panel active, from the list, the path box, the search box, the filter's box and Look in; from any other control, such as a drive button, return to the active panel. Search's controls are hidden, so `Tab` never reaches them |
| `Alt+F1`, `Alt+F2` | open the left or the right panel's drive menu |
| `Ctrl+L` | focus the path box |
| `Ctrl+R` | read the folder again, and ask gozlerd for the folder sizes again |
| `Esc` | close the quick search box; when it is closed, clear the selection; when nothing is selected, close the filter, or in a search panel, show the folder again. Each press does the first that applies, so the first `Esc` never drops a search whose results are selected |
| `Alt` pressed and released alone, `F9`, `F10` | open the menu bar, because `Alt`+a letter is quick search |

Going to a parent folder focuses the folder that the panel came from, as Norton Commander and File Explorer do, so `Backspace` then `Enter` returns.

### Back and Forward

Each tab remembers the folders it showed, up to 100, until Gozler closes, and goes through them as File Explorer does (`core::panel::trail`).

- **Three ways:** `Alt+Left` and `Alt+Right` with View > Back and View > Forward, on the active panel; the mouse's side buttons, on the panel under the pointer; and the visited folders below. A keyboard's Back and Forward keys work too, because Windows sends both as `WM_APPCOMMAND`. A panel shows no Back and Forward buttons (**Owner decision**), as Total Commander's panels show none.
- **The visited folders:** the arrow at the right end of the path box, or `Alt+Down`, opens a list of the folders that the tab showed, as Total Commander's does: each folder once, the latest first, the shown one marked. The panel's last 10 folders from before follow, which `ui.json` saves, so the list also works after a restart. A click or `Enter` goes to a folder as Back and Forward do, and `Esc` closes the list. The path box is Windows' combo box, so Windows draws the arrow and the list.
- **The entry that was focused** when the panel left the folder is focused again.
- **Another folder after Back** drops the folders that Forward went to, as in a browser.
- **In a panel's search,** Back shows the searched folder again, as `Backspace` does.
- **A folder that cannot be opened** leaves the panel, and its place among the folders, as they were, and a message box says why (see "A panel"). The list changes only once the folder opened (`Route`), so a refused or cancelled reading changes nothing.

### Favorites

A favorite is a folder that the person marked to return to, as in Total Commander's directory hotlist. Both panels share one list, which `ui.json` saves (`core::favorites`).

- **`Ctrl+D`** opens the favorites menu under the active panel's path box. `1` to `9` and `0` choose the first ten.
- **Add this folder** adds the panel's folder at the end, under its own name. For a folder that is already a favorite, the item is Remove this folder. In a search panel it is disabled, because the panel shows no folder.
- **Edit list…** opens the Favorites dialog, where Rename edits the name in its row, Remove takes the favorite off the list, and Up and Down order the list. OK saves the changes.
- **The drive menu** lists the favorites below the drives.
- **No menu waits for a favorite.** The menus and the dialog show only the saved names and paths, and never ask a drive or a server whether a folder exists. Choosing a favorite opens it as the path box does: the panel reads it in the background and says why when it does not open.

### Tabs

A panel can hold several folders, each in a tab, as File Explorer and Total Commander do (`core::panel::tabs`).

- **The tab row** shows above the path box only while a panel has two or more tabs, and then in both panels, so their lists stay level. A person who uses no tabs sees none.
- **Open:** `Ctrl+T` or View > New tab opens the shown folder in a new tab right of the shown one, and shows it. Open in new tab, `Ctrl+Enter` on a folder, opens that folder so.
- **Close:** `Ctrl+W`, View > Close tab or a middle click on the tab. The tab right of the closed one shows then, or else the one left of it; when the panel already goes to another tab, that tab shows. The last tab does not close.
- **Switch:** a click, or `Ctrl+Tab` and `Ctrl+Shift+Tab`.
- **A right-click on a tab** shows New tab, Close tab and Close other tabs.
- **Each tab keeps** its folder, its sort and its Back and Forward folders. Only the shown tab's folder is read and watched, so a tab in the background costs nothing and holds no drive; switching reads the folder, and the old rows stay until the new listing is ready. A tab whose folder cannot be opened, such as one on a removed drive, leaves the panel on its tab, and a message box says why.
- **At the next start** the tabs are there again: `ui.json` keeps the folder and the sort of each (`tabs_before` and `tabs_after`, around the shown one).
- **The row is a toolbar,** not Windows' tab control, because the tab control has no dark look before the `DarkMode_DarkTheme` visual style (see "Look") and the toolbar has one. The shown tab is the pressed button. A tab is 160 DIP wide, or narrower when the row is full, a name that does not fit ends in "…", and the tooltip gives the full path.

### Filter

`Ctrl+S`, as in Total Commander, or View > Filter opens a box under the active panel's list, above the status line. While the person types, the list shows only the entries whose names contain the text, without regard to case. A text with `*` or `?` is a mask as in Select files…, such as `*.pdf` (see "Selecting entries"). `..` always shows.

- **The count** beside the box and in the status line says what shows: "2 of 6 items".
- **`Down` and `Enter`** go to the list, with the filter kept, so the person works on what it left. `Ctrl+S` goes back to the box.
- **`Esc`** in the box closes the filter and shows every entry; in the list it first clears the selection. Another folder or tab closes it too.
- **An entry that does not show is not selected,** so `F8` never deletes an entry that the person cannot see. An entry that appears on the disk while the filter is open shows only when it matches.
- **It looks at one folder,** and quick search only moves the focus. Find (`Ctrl+F`) searches the subfolders.
- **A large folder is filtered through the work owner,** as its other row calculations are, so typing never waits; an answer for an older text is calculated again with the text of now.

### Selecting entries

Search's list and a panel's keep the focused row, the cursor, apart from the selected entries, as Total Commander does (**Owner decision**, 2026-10-28: Total Commander's behavior, not File Explorer's, and the same in both lists). The cursor keys move only the focus and keep the selection; `Insert`, `Space` and `Shift` with a cursor key select. In Commander, the left mouse button selects as Total Commander 11.58's does in its default left-button mode, observed with real clicks (**Owner decision**, 2026-11-15: a click must clear the selection, as Total Commander's does). A plain click moves the cursor and starts the next Shift-click range. On a row that is not selected it also clears the selection and leaves the row unselected, so the focused row is what commands act on. On a selected row it keeps the selection, so a drag takes every selected entry, and a click that does not drag keeps that row selected alone. A click on the empty area changes nothing. Ctrl-click and Shift-click keep the native list's selection behavior, except that a Ctrl-click while nothing is selected also selects the focused row, because that row is then the selection. Search's mouse keeps the native list's behavior.

- **The list view already keeps both:** the focused row is its `LVIS_FOCUSED` row, and the selected entries are its `LVIS_SELECTED` rows. So Narrator reads the selection, and `Ctrl`+click, `Shift`+click and `Ctrl+A` keep Windows' own behavior. The list owns which rows are selected, as in Search (see "The selection"). The window reads the selected rows once for each action of the person. When a change moves rows, the panel captures their stored names and selects the same exact names among the new visible rows; selection does not mutate the entries.
- **The window takes the cursor keys** (`core::selection::moved` and `passed`, which `MainWindow::select_key` applies to either list). `Up`, `Down`, `PgUp`, `PgDn`, `Home` and `End` move the focus as the list would: a page key first goes to the last or the first row in view, then a page further. `Ctrl` with them is the list's own and also moves only the focus.
- **The list view draws the rows** in Windows' default list style, as in Search's list. Gozler does not ask for the "Explorer" visual style, which draws a border around each selected row, so adjacent selected rows show a double line. In the list that has the focus, selected rows are File Explorer's light blue, behind the text and the icon, without a border (**Owner decision**). Before the list draws such a row (`NM_CUSTOMDRAW`, item prepaint), the window fills the row and has the list draw it as unselected, with its text on that fill and no text background of its own. A list draws a row's icon on white, so after the list (item postpaint) the window fills the icon's box again and draws the icon on it. A list draws a focus outline only over the cells it drew, and Search draws its Name and Path cells itself, so in the focused list the window draws the focused row's outline over the whole row after the list. Before a label tip shows a row's full text, the list asks for the row's font with an empty rectangle and a DC of the list itself, and the window then draws nothing, because a fill at that stage painted over the row's cells on the screen. A list without the focus keeps Windows' own selection colors while light, and high contrast keeps them always. The focused row has an outline while its list has the focus, so a focused selected row is an outline on the fill. A focused row that is not selected gets a light gray under its outline, so the row that `Enter` opens shows (**Owner decision**, 2026-10-28: the outline alone was too faint to find, and a blue fill looked like a selection). The gray is lighter than the selection of a list without the focus. Dark mode keeps the same scheme: a dark blue selection (VS Code's dark list selection) and a gray focused row well above the ground. The focused row's outline is a solid gray line, at least 3 : 1 against the gray fill and the ground, as WCAG asks of a control's state, and shows also after a click moved the focus, because Windows' dotted outline vanished on the dark ground. A list without the focus shows its selection in a dim form of that blue, because Windows' own is darker than the dark ground and does not show, and the active path box takes the same blue as the highlight instead of Windows' accent blue. Its lists, trees, edit boxes and the Viewer have a soft white text (220 of 255), because the visual style's white glares on the dark ground over a screen of rows; labels and the menu bar keep that white, because Windows draws check boxes and buttons in it whatever colour Gozler gives. While the search box has the focus, Search's list draws its selected rows and that row as the focused list does, without the outline, because `Enter` in the box opens that row, and Windows' gray for a list without the focus would look like the cursor row's gray. The list's own drawing follows the theme and high contrast. Before the list draws a row, the window also sets its font and color (`NM_CUSTOMDRAW`, item prepaint): hidden and system entries in gray, and a taken result of a search panel struck through, in gray. The fill and the outline have round corners (see "Look").
- **Commands act on the selected entries,** or on the focused row when nothing is selected, as in Norton Commander. No command acts on `..`, and `..` cannot be selected. In a list of results, the selection is then the focused row (`Model::set_selection`), so `Enter`, the commands and the inspector use it, and the status bar counts no selected entry.

| Key or mouse | Does |
| --- | --- |
| `Insert` | select the focused row, or clear it when it is selected, and move the focus down |
| `Space` | select the focused row, or clear it when it is selected, and keep the focus there, as Total Commander does by default; while quick search is open, it types into it |
| `Ctrl+Space` | the list's own: select the focused row, or clear it |
| `Shift+Up`, `Shift+Down`, `Shift+PgUp`, `Shift+PgDn`, `Shift+Home`, `Shift+End` | select the rows the focus leaves as it moves, and the row it ends on when the list's edge stops it, which `Shift+Home` and `Shift+End` always reach. A run of these keys gives its rows the state opposite to its first row's, so a run that starts on a selected row clears; a new run starts when Shift is pressed again or the focus has moved another way, so a second run adds another range. `..` is left out |
| `Ctrl+A` | select every entry |
| a click | in Commander, focus that row; on a row that is not selected, also clear the selection; on a selected row, keep the selection for a drag, and without one keep that row selected alone; on the empty area, nothing. In Search, select only that row and focus it |
| `Ctrl`+click | select the row, or clear it when it is selected; in Commander, while nothing is selected, select the focused row too |
| `Shift`+click | select the rows from the selection anchor to the clicked one; background changes keep the anchor on the same entry |
| a right-click | on a row that is not selected: clear the selection and focus the row, as File Explorer does; on a selected row: focus it and keep the selection; then open the context menu |
| `Esc`, Edit > Clear selection | clear the whole selection (**Owner decision**), because every delete is permanent, so a forgotten selection must take one key to drop |
| `Num +`, Edit > Select files… | select every entry whose name a mask matches, as Total Commander's Select group does. The mask is written as in Total Commander (`gozler_core::query::NameMask`): masks apart by spaces or `;`, such as `*.txt *.md`, double quotes around one that holds a space, such as `"My report*.docx"`, the masks to leave out after `\|`, such as `*.*\|*.bak *.old`, a regular expression after `<`, matched anywhere in the name, and after `>` the masks of the entries that go with a matched one: `*.jpg>*.cr2` selects the `.jpg` files and each `.cr2` file with the same name. Quote a regular expression that holds a space, `;`, `\|` or `>`. A wildcard matches a whole name without regard to case, where `*.*` matches every name. Settings > Files includes folders by default; Select files only keeps folders in their current state. The box shows the newest mask, `*.*` at first, and its list holds the last 20 masks, newest first, which ui.json keeps; `Shift+Del` removes the mask that the open list highlights, as in Total Commander. The number pad's keys are other keys than the main keyboard's `+` and `-`, which still type into quick search |
| `Shift+Num +` | Select files… with the folder choice opposite to the setting's, as Total Commander's `Shift` keys do: Edit > Files or folders only > Select only files… while the setting includes folders, Select files and folders… while it does not |
| `Num -`, Edit > Unselect files… | clear every entry that a mask matches, files and folders, whatever the setting says, because a folder left selected would be deleted by the next Delete with the rest. Total Commander's Unselect that follows the setting is left out for that reason |
| `Shift+Num -` | Edit > Files or folders only > Unselect only files…: clear the files that a mask matches, and keep the folders as they are |
| `Num *`, Edit > Invert selection | select what is not selected and clear what is, with the setting's folder choice; `Shift+Num *` with the other one |
| `Num /`, Edit > Restore selection | select again what the panel's last copy, move or delete acted on, or what Edit > Save selection saved after it, and clear every other entry. It selects by full path, so another folder's entries with the same names are never selected. When some of them are not shown, a message says how many it found: "Selected 18 of 20. 2 entries aren't in this folder." |
| `Alt+Num +`, `Alt+Num -`, Edit > Select same extension, Unselect same extension | select or clear every entry with the focused entry's extension. A folder has no extension, as the Ext column shows, so on a folder they take the names without one |
| `Ctrl+Num +`, `Ctrl+Shift+Num +` | select every entry with the setting's folder choice, which is `Ctrl+A` while it includes folders, or with the other one: Select all files or Select all |
| `Ctrl+Num -`, `Ctrl+Shift+Num -` | clear the whole selection, as `Esc` does, or only its files: Unselect all files |

- **The selection is cleared** when the panel shows another folder, and when the person submits a copy, a move or a delete of it, because the rows of a move or a delete leave the panel.
- **The entries an operation does not finish are selected again** when it ends, so `F5`, `F6` or `F8` tries them again, as Total Commander keeps them selected (its help: Copy files). That happens only while the panel still shows the folder the operation started in, and nothing was selected there since it was submitted, nor does a command wait there for its selection; otherwise the selection stays as the person left it, and the operation's report lists what failed. An entry is unfinished when the report lists it or anything below it. After a cancel or a full disk every entry that the panel still shows is unfinished, because the operation does not say which ones it finished; a move's and a delete's finished entries have left the folder. A search panel selects nothing again (see below).
- **Each selection command is a rule** (`core::selection::Rule`, from `CommandId::selection_rule`): the entries it matches (a mask, every entry, the focused entry's extension, name or folder, or full paths), what it does to them (select, clear, invert, or select them and clear every other), and which of them it changes (files, folders or both; the others keep their state). A command that clears changes folders too, whatever the setting says. Edit > Files or folders only holds the commands with a fixed choice, which exist because nothing else selects only the folders, for example to move every subfolder. Edit > By focused entry holds the commands that start from the focused entry: Select by extension… opens Select files… with `*.ext` typed, Select same name takes the name without its extension, so `photo.jpg` finds `photo.cr2`, Select same folder takes the panel's folder, and Select and move down, Unselect and move down and Toggle and move down (`Insert`) act on the focused row.
- **A rule runs through the work owner** on a shared snapshot of the folder and its selection (`core::panel::Selecting`). The native selection owner records the accepted rule before preparing its snapshot, and waits for any pending native read or row calculation. The list stays enabled, because disabling it would repaint it for the moment a rule takes: a selection the person changes meanwhile cancels the rule, and a command that reads or changes the selection waits for the rule's selection and then runs on it, in the order the person gave them. While such a command waits, the list keeps the selection, as for any waiting command (see "The selection"), so the rule is not cancelled under it. Only a rule that turns slow disables those commands. Navigation and the other panel stay available. Esc cancels the rule without clearing the previous selection, and with it a command that waits for the rule's selection, which will then never exist; a slow rule also shows Cancel, which does the same. A rule whose rows changed before its answer ends the same way. Navigation, changed rows or a newer interaction discard an older answer; the selection of an operation's unfinished entries then starts again. `..` is never selected.
- **Edit > Save selection** makes what `Num /` selects again the chosen entries, so a selection built for a later copy survives another command that runs first.
- **Edit > Selection list** keeps a selection outside the window. Save selection to file… writes the chosen entries' names one per line, or their full paths in a search panel, in UTF-8 with a byte-order mark, which Total Commander also reads. Load selection from file… reads such a file, UTF-16 after its byte-order mark and UTF-8 otherwise, and Load selection from clipboard reads the clipboard's text, or the full paths of the files on it, as Copy puts them there. A line that is a name names an entry of the panel's folder, a full path an entry of its own folder; double quotes around a line, as Copy as path writes them, are dropped. Loading selects the named entries and clears every other, as `Num /` does, and says how many of them the folder does not show: "Selected 180 of 200. 20 entries aren't in this folder." The reads and the write run through the work owner (`app::work::panels`), so a file on a slow share never holds the window.
- **The selection commands act on a panel that lists a folder.** A search panel's results are read from gozlerd a page at a time, so a rule that looks at every result's name or kind has nothing to look at; there they are disabled, as Select files… is, and the list's own `Ctrl+A`, `Esc`, `Insert`, `Space` and `Shift` keys work. Save selection to file… works there too, because it reads only the selection.
- **Search's list and a search panel use the same keys and the same list selection.** A search panel's selection is read from gozlerd, as Search's is.

### Quick search

`Alt` and a letter, a digit or a punctuation key opens the quick search box, as in Norton Commander. The same key without `Alt` opens it too, because the panels have no command line to type into, and File Explorer's lists jump the same way. These are keys of a panel's list (window rule 8): in the path box a letter is typed, and `Alt`+a letter opens the menus. The message loop takes the list's `WM_CHAR` and `WM_SYSCHAR` before the list sees them, and lets the `WM_SYSKEYDOWN` through, so releasing `Alt` after a quick search does not open the menu bar, while `Alt` pressed and released alone still does. So in Commander mode the menu bar opens with `Alt` pressed and released alone and then the letter, or with `F9` or `F10`, as in Far Manager; `Alt+F` does not open the File menu while a panel's list has the focus.

- **The box** takes the place of the active panel's status line while it is open, and shows the typed text, such as "Find: rep". It opens with the first character.
- **The first row whose name starts with the typed text is focused,** as a cursor key would, and the selection stays, from the top of the list, without regard to case. `..` never matches. The text is the start of a name, not a pattern, so `*` and `?` match themselves.
- **Each next character extends the text,** with or without `Alt`. `Space` is a character while the box is open, so a name with spaces is found. A character after which no name would match is not added, so the focus never leaves a matching row; a first character that matches nothing does not open the box.
- **A folder update preserves pending characters.** A background match retries against changed rows; newer selection, focus, navigation or `Esc` invalidates its old intent instead.
- **`Backspace`** removes the last character, and the first row that matches the shorter text is focused.
- **`Up` and `Down`** go to the previous and the next row that matches.
- **`Enter`** closes the box and does what `Enter` does on the focused row.
- **`Esc`** closes the box. The row stays focused.
- **Any other key, or a click,** closes the box and then does what it does without the box. So `F5` after a quick search copies the focused row.
- **In a search panel** it looks only at the rows already fetched, because the rest are not in the window.

### The drive menu

`Alt+F1` opens the drive menu of the left panel and `Alt+F2` that of the right panel, as in Norton Commander, whichever panel is active. The drive button opens it too. The panel becomes active.

- **The menu** opens under the panel's drive button. It lists every drive, "&C:  Windows", with the drive letter as its access key, so `Alt+F1` then `D` goes to drive D, as in Norton Commander. A separator follows, then the favorites, with the access keys `1` to `9` and `0` (see "Favorites"). The folders that the panel showed are in the path box's list. The panel's own drive has the radio mark, and the menu opens with it highlighted, as Norton Commander's drive menu opens on the current drive.
- **A drive** shows the folder that the panel last showed on that drive in this session, as Norton Commander remembers a folder for each drive, or the drive's root. The drive that the panel already shows goes to its root, because otherwise the choice would do nothing. In a search panel, a choice also leaves the search.
- **The drives** are read when the menu opens (`GetLogicalDrives`, which touches no drive). **The labels** are read on a thread and kept, so a sleeping network or optical drive never delays the menu. A label not read yet is left out.
- **A drive that is not ready,** such as a card reader with no card or a disconnected network drive, is listed. Choosing it leaves the panel in its folder, and a message box says "Drive E:\ isn't ready." with Windows' reason.

### Folder sizes

A folder's size is the size of everything below it, as gozlerd keeps it (see "Sizes and dates"). The panels ask for it; they never count.

- **One request gives every size.** When a panel has read a folder that holds folders, it asks gozlerd for the folder's direct subfolders: a search for `folder:` with the folder as its `-parent` scope. The reply gives each subfolder's name and size, and the panel matches them to its rows by name, exactly first, then without regard to case, as NTFS compares names. The request reads at most 100,000 subfolders; a folder of more shows "Folder" for the rest. A panel sorted by size has its folders sorted by the new sizes on a thread before it shows them, because sorting a folder of many subfolders would hold the window.
- **The same request gives the chosen columns' values** (`Panel::needs`). While Files or Folders shows, it asks for each subfolder's counts (`Want::Counts`). While Writes or Written shows, or a folder panel is sorted by them, it asks for the writes (`Want::Writes`), and the search becomes `folder: | writes:>0`, so each file written in the last hour comes too, and only those files, because a folder of a million files would otherwise send every one; it is asked even for a folder that holds only files. The 100,000-row limit counts these files too. An entry the answer leaves out has no value, and an entry that the watch reports changed keeps its values until the next answer, as its folder size does, so a written file's cell does not blank between two answers.
- **A folder panel's values follow the disk.** Every 3 seconds, on the live refresh's timer (`Timer::Live`, `LIVE_MS`; see "Results list"), which runs in Commander mode while the window is on screen, each folder panel asks gozlerd again for the entries on screen (`Model::read_visible`, `Panels::ask_visible`): each by its name (`wfn:"name"`, at most 200, below the service's 256 terms), with the `-parent` scope, so gozlerd reads only the folder's own entries and the answer carries only rows the screen shows. A folder is asked for its size and counts, and a file only while a column or the sort shows its writes, because a file's size and dates come from the disk. The answer changes only the entries asked for; the others keep their values (`FolderRows::apply_sizes`), and an answer that changes none of their values leaves the rows as they are. It takes the path of any folder-size answer: a background request, so it shows no wait, offers no Cancel and fails silently, and its values update the cells in place, with the focus and the selection kept on their entries; a panel sorted by size or by writes sorts again, as after any size answer. A tick sends nothing while the panel's last size request waits, or for a folder on a volume gozlerd does not index (`Model::indexes`, the rule that the "not indexed" message uses too); the same tick reads the panel's free space again. So a folder written several times a second, which never leaves the 500 ms of quiet that the settle below waits for, still shows new values every 3 seconds, and so does a subfolder whose size changes deeper in the tree, which its watch does not see. A search panel does not refresh by itself yet; `Ctrl+R` runs its search again.
- **Each panel has its own work** (window rule 4), so one panel's request never cancels the other's. The request goes out after the listing shows, in every sort, and the sizes fill in when it answers (see "A panel", "Reading a folder").
- **The request reads only the folder's own entries.** gozlerd answers a `-parent` scope by visiting the entries directly in the folder through the index's child chain, a drive's root included (`Scan::finds_only_children_of`), also when a link in the folder leads out of it, as `All Users` does in `C:\Users`. Such a link made gozlerd scan every volume, 372 to 389 ms for `C:\Users`, before the sizes filled in.
- **A size that gozlerd does not know shows "Folder".** That happens when the drive is not indexed (USB, FAT, network), Include leaves the folder out, the volume's size pass has not completed, or the service has not answered since the folder opened. The panel never counts a size by walking the folder, because the person never waits for a count (owner ruling). The status bar's right group says why for a drive whose size pass failed or that is not indexed (see "The status bar in Commander mode").
- **An accepted size answer replaces the previous sizes,** including an empty answer or one with only unknown sizes. Missing sizes become unknown in totals and Size sorting. A failed or expired request keeps the previously accepted sizes until another answer arrives.
- **The panel asks for the whole folder again** after each reading of the folder, 500 ms after the last change in the folder, when a file operation whose source or destination is in or below the folder ends, and on `Ctrl+R`, because these change which entries it holds and the order of those off screen. The service applies a change from the volume's journal after the disk has it, so after an operation ends the panel asks once more 2 seconds later. A change deeper in the tree reaches the entries on screen through the live refresh above.

### Search in a panel

`Ctrl+F` turns the active panel into a search panel, as Norton Commander's Find File searches from the current folder.

- **The search box** takes the place of the path box, with a drop-down list beside it, "Look in": "This folder and subfolders" (the default), as Far Manager's search does, or "All drives". The drive button stays, so its menu leaves the search with the mouse too. The focus goes to the box. While the box is empty, the list area says "Type a name to search C:\Users\me and its subfolders.", or "Type a name to search all indexed drives." On a drive that gozlerd does not index, it shows the "not indexed" message below instead, so the person learns it before typing.
- **The search** runs as the person types, 150 ms after the last key, through gozlerd, as in Search. It uses Search's syntax with the default match: Start of words, without Match case and Match path. Search's match controls and filters do not apply, because the panel does not show them; the typed syntax, such as `case:` or `regex:`, gives the rest.
- **One state for each list.** Search's list and each panel keep their own search text, results, selection and taken entries, and each list has its own `Results` and `Selection` requests (window rule 4), so a search in one list never cancels or replaces another list's.
- **The list** shows Name, Ext, Folder, Size and Date modified, but those the panel hid, then the panel's chosen columns (see "A panel"), whose values gozlerd sends only while they show. With "This folder and subfolders", Folder is the path below the searched folder, such as `Projects\Accounts`, or empty for the folder itself; with All drives, it is the full path. A path that does not fit ends in "…", and the list's label tip shows it whole, as any cut-off cell's (**Owner decision**: no custom drawing for little gain). Its cells are Search's, so a folder of unknown size has an empty Size cell and a file of unknown size reads "Unknown" (see "Results list"). Its rows come on demand, every match, as in Search (see "Rows on demand"). It does not follow the disk; `Ctrl+R` runs the search again. A search that finds nothing says "No items match your search.", and with "This folder and subfolders" a second line says "Choose All drives in Look in to search every indexed drive." The panel drops its rows when it leaves the search, so a search panel costs memory only while it shows. It leaves the search by `Esc` with nothing selected, `Backspace`, or a choice in the drive menu. A searched folder that was deleted meanwhile opens the nearest folder above it that exists.
- **The sort** is the panel's own, the one its folder uses, so the header works as in a folder panel; gozlerd sorts the results. It never changes Search's sort. A click on the Folder header sorts the results by folder, then by name. That order belongs to the search: `Esc` or another folder brings back the panel's own sort, because a folder has no Folder column, and `ui.json` does not save it.
- **A folder on a drive that gozlerd does not index** cannot be searched with "This folder and subfolders". The list area says "E:\ isn't indexed, so it can't be searched. Choose All drives in Look in to search the indexed drives.", instead of an empty list that reads as "no such file".
- **Keys in the search box:** `Down` and `Enter` go to the list. `Esc` shows the folder again, with the row that was focused before the search. `Tab` goes to the other panel's list, as from the path box. `Alt+L`, the access key of "Look in", goes to the drop-down list, whose `Enter` returns to the search box.
- **Keys in the list:**

  | Key | Does |
  | --- | --- |
  | `Enter` | as in a folder panel: a folder result shows that folder, and a file result opens as Windows opens it |
  | `Esc` | clear the selection; with nothing selected, show the folder again, as before the search |
  | `Backspace` | show the folder again, as before the search |
  | `Ctrl+F` | go to the search box with its text selected |

- **Commands:** `F3` views and `F4` edits the focused result, as in a folder panel. `F5`, `F6` and `F8` act on the selected results, or on the focused one (see "Selecting entries"). New folder is disabled, because the list shows gozlerd's results, not a folder. When the other panel is a search panel too, `F5` and `F6` are disabled, because there is no destination folder.
- **A result that a delete or a move takes shows struck through, in gray** (see "The person never waits for the disk").
- **States:** the list area shows Search's messages for no results, a search that does not parse and a failure of the service (see "States", `S5`, `S7` and `S9`), and the "not indexed" state above, without Search's buttons, because "Look in" is the panel's only filter. A list whose service failure can recover searches again when the service answers; one that cannot does not repeat its request.

### The key bar

A row of push buttons under the panels: `F3 View`, `F4 Edit`, `F5 Copy`, `F6 Move`, `F7 New folder`, `F8 Delete`.

- **Each caption has the key and the word,** as Total Commander's bar does, because the bar is there to teach the keys. The word follows the owner ruling on button captions (`AGENTS.md`). Windows draws the buttons, in every theme and in high contrast.
- **Holding Alt shows the Alt keys:** `Alt+F7 Search` returns to Search and selects its search text. Buttons with no Alt command are blank and disabled. Releasing Alt or leaving the window restores the plain function keys. The layout measures both sets of captions, so holding Alt does not resize the window.
- **The buttons share the window's width equally.**
- **Settings > General can hide the bar** (Function key bar in Commander mode, off by default). The panels then take its row.
- **Each button shows its command's icon** before its caption while Show icons is on, the same icon as that command has in the menus (see "Look"): View, Edit, Copy to folder, Move to folder, New folder and Delete. The caption still starts with its key. The icon and its gap widen each button, so the key bar's minimum width counts them while icons show.
- **A click runs the command** on the active panel. The buttons take no focus, so the focus stays in the panel, and `Tab` does not reach them, because `Tab` switches panels.
- **A button is disabled when its command is,** never hidden. While a panel reads or works out its rows, the buttons keep their state until the work is slow (`core::work::SLOW`), so moving through folders never dims them. `F6 Move`'s tooltip says "Move to the other panel, or rename.", because the caption does not say that a new name typed there renames.

### Commands in Commander mode

| Command | Keys | Enabled when | Acts on |
| --- | --- | --- | --- |
| View | `F3` | the focused row is a file, or more than 1 entry is selected | the focused file, or the selected files, in a Viewer (see "The Viewer") |
| Edit | `F4` | the focused row is a file | the focused file, in the Editor of Settings > Files, or in Notepad when none is set |
| Copy to folder… | `F5` | an entry is selected or focused | the selected entries, or the focused row |
| Move to folder… | `F6` | as Copy to folder… | as Copy to folder… |
| Multi-Rename… | `Ctrl+M` | as Copy to folder… | as Copy to folder… (see "Multi-Rename") |
| Rename | `F2`, `Shift+F6` | an entry is focused | the focused row (see "Rename") |
| New folder… | `F7` | the panel shows a folder | the panel's folder |
| Delete | `F8`, `Delete`, `Shift+Delete` | an entry is selected or focused | the selected entries, or the focused row |
| Unlock… | `Ctrl+Shift+U` | as Copy to folder… | as Copy to folder… (see "Unlock") |
| Cut, Copy | `Ctrl+X`, `Ctrl+C` | the list is focused, and an entry is selected or focused; Copy also in the path box and the search box with text selected | the selected entries, or the focused row, on the clipboard (see "Copy"); or the selected text |
| Paste | `Ctrl+V` | the list is focused, the panel shows a folder, and the clipboard holds files | the clipboard's files, into the panel's folder (see "Copy") |
| Copy path, Copy name | none | an entry is selected or focused | the selected entries' full paths or names, or the focused row's, as text on the clipboard |
| Explore | none | as in Search | the entries, in File Explorer |
| Back, Forward | `Alt+Left`, `Alt+Right` | there is a folder to go to | the active panel (see "Back and Forward") |
| Filter | `Ctrl+S` | the panel shows a folder | the panel's folder (see "Filter") |
| Open in new tab | `Ctrl+Enter` | one folder is selected or focused | that folder (see "Tabs") |
| New tab | `Ctrl+T` | the panel shows a folder | the panel's folder |
| Close tab | `Ctrl+W` | the panel has two or more tabs | the shown tab |
| Find | `Ctrl+F` | always | the active panel (see "Search in a panel") |
| Open, Properties | `Enter` on a file in a folder panel; none | as in Search | the focused row, or the selected entries |
| Select all | `Ctrl+A` | always | the panel's entries, or the focused box's text |
| Select files… | `Num +` | the panel lists a folder | the files whose names the mask matches (see "Selecting entries") |
| Unselect files… | `Num -` | the panel lists a folder | as Select files…, clearing them |
| Invert selection | `Num *` | the panel lists a folder | the panel's entries |
| Select same extension, Unselect same extension | `Alt+Num +`, `Alt+Num -` | the focused row is an entry of a folder | the entries with its extension |
| Restore selection | `Num /` | the panel lists a folder and remembers entries | the last copy's, move's or delete's entries, or Save selection's |
| Save selection | none | an entry is selected or focused | the selected entries, or the focused row |
| Edit > Files or folders only, By focused entry | as "Selecting entries" says | as their commands above | as "Selecting entries" says |
| Edit > Selection list > Save selection to file… | none | an entry is selected or focused, also in a search panel | the selected entries, or the focused row |
| Edit > Selection list > Load selection from file…, Load selection from clipboard | none | the panel lists a folder | the entries that the file or the clipboard names |
| Clear selection | `Esc` | an entry is selected | the panel's selection |
| Refresh | `Ctrl+R` | always | the panel's folder and its sizes, or its search |

Copy to folder… and Move to folder… are commands of both modes (window rule 9). Both use the destination dialog of "Copy and Move". The key bar still reads `F5 Copy` and `F6 Move`. The key bar, the menus and the context menus show each command disabled by these rules, on the active panel's state, so the key bar never offers a key that does nothing. A second Gozler window, which owns no file operations, disables Copy to folder…, Move to folder…, Rename, Cut, Paste, Synchronize folders…, New folder… and Delete (see "Interrupted operations").

`Ctrl+C`, `Ctrl+X` and `Ctrl+V` in the path box, the search box and the filter's box edit their text, as in any edit box.

### Keys

**Keys belong to a mode.** `F5` is Refresh in Search and Copy to folder… in Commander mode. Each mode has its own accelerator table, built when the mode shows. Both include the fixed mode keys: `Alt+F7` selects Search and `Alt+F12` selects Commander. Selecting the current mode does nothing, preserving its query, rows, selection and focus. The other keys have one of three owners:

- **Commander mode's fixed keys** are accelerators of Commander mode. They work wherever the focus is in Commander mode, the path box included, as Norton Commander's function keys do. They are fixed because they are the keys people choose Norton Commander for.
- **Keys of the focused control** (window rule 8) act only in that control. A panel's list takes the keys marked "list" below; the path box takes `Enter`, `Esc` and `Tab`; a panel's search box and its filter's box take `Down`, `Enter`, `Esc` and `Tab`; the box in which Rename edits a name takes every key. The path box and the search box keep every other key for their text.
- **The person's shortcuts** (Settings > Keyboard) for a command that both modes have, such as Settings…, work in both modes. In Commander mode a fixed key wins over a shortcut on the same key, and the menus show the key that works in the shown mode, so a menu never shows a key that does something else. Commander mode's accelerator table also leaves out a person's shortcut on `Alt` with a letter, a digit, `,` or `.`, such as `Alt+.`, because the message loop translates accelerators first and quick search needs those keys; such a shortcut works only in Search, and the Keyboard page says so (see "The Keyboard page").

| Key | Commander mode | Owner in Commander mode | Search |
| --- | --- | --- | --- |
| `F2` | Rename | a shortcut that the person can change | — |
| `Shift+F6` | Rename, as in Total Commander | list | — |
| `F3` | View | fixed | — |
| `Shift+F3`, `Alt+F3` | view the focused file alone, or with the External viewer (see "The Viewer") | list | the same, for the one selected file |
| `F4` | Edit | fixed | — |
| `F5` | Copy to folder… | fixed | Refresh |
| `F6` | Move to folder… | fixed | — |
| `F7` | New folder… | fixed | — |
| `F8` | Delete | fixed | — |
| `F9`, `F10` | open the menu bar | fixed; `F10` is Windows' own | `F10` opens the menu bar |
| `Alt+F1`, `Alt+F2` | the left or the right drive menu | fixed | — |
| `Alt+F7` | show Search, with its search box focused and its text selected, as Total Commander's `Alt+F7` opens its search | fixed | no action |
| `Alt+F12` | no action | fixed | show Commander, with the active panel focused |
| `Alt+Left`, `Alt+Right` | Back, Forward | fixed | no action |
| `Alt+Down` | the list of visited folders | fixed | no action |
| `Ctrl+D` | the favorites menu | fixed | — |
| `Ctrl+S` | Filter | fixed | — |
| `Ctrl+T`, `Ctrl+W` | New tab, Close tab | fixed | — |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | the next or the previous tab | fixed | — |
| `Ctrl+Enter` | Open in new tab | list | the list's own |
| `Ctrl+F` | Find | fixed | `Ctrl+F` and `Ctrl+E` are Find |
| `Ctrl+R` | Refresh | fixed | — |
| `Ctrl+L` | focus the path box | fixed | — |
| `Delete`, `Shift+Delete` | Delete | list | the same, a key of the list |
| `Ctrl+C`, `Ctrl+X`, `Ctrl+V` | Copy, Cut and Paste of entries; in the path box and the search box, of text | list, or the box | Copy, Cut and Paste |
| `Ctrl+A` | Select all | acts on the focused control, as in Search | the same |
| `Enter`, `Backspace`, `Esc`, arrows, `PgUp`, `PgDn`, `Home`, `End` | as "Moving around" says | list | the list's own |
| `Ctrl+Left`, `Ctrl+Right` | as "Moving around" says | list | — |
| `Insert`, `Space`, `Shift`+arrows | as "Selecting entries" says | list | — |
| `Num +`, `Num -` | Select files…, Unselect files… | list | `Num -` clears the selection and `Num +` selects it again (C37) |
| `Num *`, `Num /`, and `Shift`, `Ctrl` or `Alt` with the number pad's keys | the selection commands of "Selecting entries" | list | — |
| a character, `Alt`+a character | quick search | list | — |
| `Tab` | the other panel's list | list, path box and search box | the next control |

The View menu shows only the other mode: Commander (`Alt+F12`) in Search, and Search (`Alt+F7`) in Commander mode. These are ordinary commands with their Windows icons, without check marks or radio dots. The shortcuts work in both modes.

### Copy and Move

1. **The question** is a dialog titled Copy to folder or Move to folder, in both modes. It says what goes, such as "report.pdf, 88.3 MB" or "4 of 5 items", then "To:" with a combo box that holds the other panel's folder, ending in `\`, all selected, then the rule for existing files, and below these what the transfer costs (see "What a copy costs"). `F6` on one entry adds the entry's name, with the name selected without its extension, as Total Commander's does, so the person sees that typing a name renames (**Owner decision**). Left as it started, that box moves the entry into the other panel's folder, as the folder alone does, so a folder of the same name there is merged and not entered. The other panel's folder counts from the moment it opens, also while it still says "Reading…". When the other panel shows no folder, such as a search or a drive that is not ready, the box starts empty, so the person types the destination. Its buttons are Copy or Move, the default, and Cancel; Copy or Move is disabled while the box is empty or nothing can go. `Enter` starts the operation at once, as in Norton Commander.
   The box lists the last 20 folders that this dialog went to, newest first (`Model::destinations`, saved in `ui.json`). `F4`, `Alt+Down` or the arrow opens the list, the arrow keys go through it while it is closed, and `Shift+Delete` takes the highlighted folder out, as in the mask box. A folder is listed once prepare has decided it, because only then is it known whether a typed path is a folder or an entry's new name; for a new name it is the folder that holds it, and a refused transfer lists nothing. Mirror and Sync list the folder that receives the selected one.
2. **The dialog closes at once,** because it waits for nothing from the disk. Its costs come in the background, and `Enter` before they arrive takes everything that is ticked; the engine then decides. The place that the text names, the dialog decides from the text alone: a path that ends in `\` or `/`, or any path while several entries are selected, names a folder, and so does a path that ends in the one entry's own name, case included, as `F6` fills the box. It stays open only for a path that is not valid as text, such as one with `*` or `?`, and then a message box gives the reason. Each name in the path follows "Names the person types". The engine's prepare, on its own thread, decides the rest from the disk, so a slow network share never holds the dialog:

   | The edit box holds | Result |
   | --- | --- |
   | an existing folder | the entries go into it |
   | a path ending in `\`, or any path while several entries are selected | a folder; it is created, with its missing parents, when it does not exist, as Total Commander does |
   | any other path while one entry is selected | the entry's new full path: it is copied or moved under that name. `F6` with a new name in the same folder renames, as Norton Commander's RenMov does, and the focus and the selection go with the renamed entry, also to a name that Replace takes from an entry already there. A name that differs only in case renames the entry in place |
   | a relative path | joined to the active panel's folder, so `report-old.pdf` copies the file beside itself |
   | a path that Windows refuses when the operation runs | Failures on the File operations page lists the entry with Windows' reason (see "File operations") |

3. **Then the operation goes on as every operation does,** with its accepted policy, on the File operations page (see "File operations").
4. **The engine** takes a missing destination folder: prepare opens the nearest folder above it that exists, and takes from it the identity, the volume, the disks and the free space that it checks. The missing folders below it are new: they have no conflicts, and the run creates them before it writes into them. A second operation into the same new folder runs, and is not refused. For one entry copied to a full path, prepare checks conflicts under the new name, and the run writes the entry under that name; the saved operation records the new name, so Continue after a crash writes the same file, and a saved file without it, from an earlier version, loads as before. The missing-folder rule applies to every copy and move, so Search's Copy to folder… also creates a chosen folder that was deleted after it was chosen, as Total Commander does.

### What a copy costs

The dialog of Copy and Move says what it does before it does it.
`core::file_operations::transfer` decides, `cost` words it for the dialog and
for the page, and the engine's `Queue::facts` gives the numbers.

- **One question serves every choice.** The dialog asks the engine off the window's thread when it opens, and again for another destination, 0.2 seconds after the last key. A newer question cancels the older. Another rule or tick only adds up the same facts again. The old lines stay until the new ones are there, or until 0.3 seconds have passed (`core::work::BUSY`); then they say "Counting…".
- **Replaces** counts the files at the destination that go, and for a copy those that the rule leaves there: "82 older files, 6 newer stay, 2 of another size stay". Replace older files does not name the files of the same date and size, because they are the same. A newer file that goes puts a warning icon before the line. An information icon stands there when newer files may be among those that go, because not all files could be compared. For a move, **Not moved** counts the files that stay at the source.
- **Uses** is what the drive loses, not what is copied, with its share of the whole drive: "88.3 GB, 4% of D:". When it does not fit, it says how much is too much, after what the queue already takes. A move on one drive uses nothing.
- **A number says how exact it is:** "Over 12,000 older files" is a lower bound, "Up to 1.8 GB" an upper one, and "Older files, number not known" shows when the index holds one of the drives not or not yet.
- **An item that can't go is left out in the dialog's own list,** so no second question comes. The list shows for several items, with the size of each and what is at the destination. An item that is too large for the drive, or for which no room is left, has no check box; a warning icon and the reason stand in its row, so there is nothing to press that would do nothing. It goes again once another rule, folder or tick makes room, unless the person unticked it (`Ticks`). The operation lists it on the Failures tab with that reason; what the person unticked is not sent.
- **Waits for** shows only while another transfer runs or waits. It names the drives it waits for and the operations that hold them, also when they are on another partition of the same disk (`Facts::sharing`), and promises no time. An SSD beside a slower drive is no reason to wait, so the line then says that the copy runs beside the other. Run first does what Run first does on the page (`page::front`), once the operation joins the queue. Mirror and Sync follow it too, and keep that place from the comparison to the synchronization.
- **It keeps its size while it is open.** The lines that this transfer never needs are gone from the start.

### Names the person types

The engine opens paths with `\\?\`, which turns off Windows' own trimming and its device names, so New folder, Rename, the Copy and Move box and the boxes of Synchronize folders apply them to each name they are given, as File Explorer does. `core::typed` owns the rules:

- Trailing dots and spaces are trimmed: `Photos. ` creates `Photos`.
- A device name, `CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9` or `LPT1` to `LPT9`, also with `¹`, `²` or `³` as the digit or with an extension such as `nul.txt`, is refused with a message box: "Windows uses the name NUL for a device. Choose another name."
- A character that no name holds, `< > : " | ? *` or a control character, is refused with a message box that says what the balloon of New folder says, also when it was pasted. New folder and Rename take it out as it is typed, with that balloon. In the Copy and Move box, `\` and `/` separate the names, and `:` may follow a drive letter. Double quotes around the whole path, as Copy path writes them, are dropped.
- The Copy and Move box reads a trailing `\` or `/` after it expands the environment variables, and before it removes the separators that end a path, so `%BACKUP%\2026\` names a folder, not a file `2026`.
- The other panel's folder that the Copy and Move box opens with is a real path, so a text that starts with it expands, trims and checks only what follows, and a folder named `%USERNAME%` or `Work.` stays so. The entry's own name is compared before it is trimmed, so `F6` left as it opened on `notes.` moves `notes.` and does not rename it to `notes`.

### New folder

`F7` opens a dialog titled New folder, with "Name:" and an empty edit box, and Create and Cancel. Create is disabled while the box holds no name, also while it holds only dots and spaces. The name follows "Names the person types".

The accepted folder-row snapshot carries compact exact and folded name orders,
prepared with its filtering and ordering through the existing Calculation work.
Name validation searches these orders instead of scanning all rows on UI. Exact
spelling wins; a folded match keeps the first shown spelling. The indexes and
rows publish and retire together, including after watch and taken-entry changes.

- A character that Windows does not allow in a name is refused as it is typed, with File Explorer's balloon: "A file name can't contain any of the following characters: \ / : * ? " < > |". So `\` is refused too, because the box names one folder.
- A name that a row of the panel shows, without regard to case: a message box says "Photos is already in this folder. Choose another name.", and the dialog stays open with the name selected. It names the row's entry as the row spells it, without its folder, because a long path breaks across the message box's lines. The check reads the panel's rows in memory, never the disk, and leaves out the rows that a delete or a move takes, because the person does not see them. A name that another program takes meanwhile is refused by the engine, which never replaces it, and a message box says so.
- The engine creates the folder (`Request::NewFolder`). When it appears in the list, the focus goes to it. The same holds for the new name of a rename that Gozler starts in the panel's folder. The panel waits for the name only while it shows that folder, and stops when a listing read after the operation ended lacks the name, because then the operation did not create it.

### Rename

`F2` and `Shift+F6` edit the focused entry's name in its row, as File Explorer and Total Commander do. The name starts selected without its extension; a folder's name starts selected whole. `Enter` renames, and so does a click elsewhere, `Tab` or a menu command. `Esc` leaves the name as it was. With several entries selected, only the focused one is renamed; Multi-Rename renames several. A second click on a name does not start it, because a slow double-click would rename by accident.

- **The box is the list view's own** (`LVM_EDITLABEL`), so Windows draws and places it. Opening it makes the list select that row alone, so while it is open the panel ignores the list's selection, and closing it shows the panel's selection again.
- **The name follows "Names the person types".** An empty name, or the same one, changes nothing. A name that differs only in case renames.
- **A name that the folder already holds** is refused: "invoice-0413.pdf is already in this folder. Choose another name.", in a message box titled Rename. The row is then edited again with the typed name. Rename never replaces a file: the engine runs it with `InUse::Fail`, so a name taken meanwhile, or one in a search panel, whose folder the window does not list, ends as "Couldn't rename".
- **When the panel's rows change while the box is open,** the box closes and opens again on the entry's new row with the typed text and its selection. It goes away when the entry does. A half-typed name never renames.
- **After it ends,** the focus stays on the renamed entry, and the entry stays selected if it was. A click that ended the edit keeps the focus where the person clicked.

### Delete

`F8`, `Delete` and `Shift+Delete` ask the Delete question of "File operations". After the delete is submitted, the selection is cleared and the first row after the deleted ones is focused. The entries it could not delete are selected again when it ends (see "Selecting entries").

### Menus in Commander mode

The menus follow Search's (see "Menus"): File acts on the selected entries and the window, Edit on the selection, View on what the window shows. The items of the menu bar show their keys, a panel's list keys included, such as `Esc` beside Clear selection, so the menus teach the keys as the key bar does.

- **File:** Open, View, Edit, Properties | Copy to folder…, Move to folder…, Rename, Multi-Rename…, New folder…, Delete | Unlock… | Synchronize folders…, Compare by content… | Cancel | Settings… | Exit. Cancel stops the job that the status bar shows, as its Cancel does.
- **Edit:** Cut, Copy, Paste, Copy path, Copy name | Select all, Select files…, Unselect files…, Invert selection, Select same extension, Unselect same extension, Restore selection, Save selection, Clear selection, Files or folders only ▸, By focused entry ▸, Selection list ▸ | Find. The submenus hold the selection commands without a key of their own, so the menu stays short (see "Selecting entries").
- **View:** Search (`Alt+F7`) | Back, Forward | Filter | New tab, Close tab | Columns ▸ (the active panel's columns, see "A panel") | Sort by ▸ | Refresh | File operations, Failures. Search's View menu instead offers Commander (`Alt+F12`).
- **Help** and **Language** as in Search.
- **The context menu on a row:** Open, View, Edit on a file, or Open, Open in new tab, View on a folder | Cut, Copy, Copy path, Copy name, Paste, Copy to folder…, Move to folder…, Rename, Delete | Unlock… | Explore, Properties. Paste is there only on a folder, and shows no key, because `Ctrl+V` pastes into the folder that the panel shows. The context menu on the empty area of a list: Paste | New folder… | Refresh.

### The status bar in Commander mode

It has Search's three groups (see "Status bar"):

| Group | Shows |
| --- | --- |
| Left | the active panel's drive and its free space, "C: 49.8 GB free", and nothing while the free space is not known. The panel's own status line, directly above, has its counts and sizes, so the bar does not repeat them, and the group changes its width only with the drive |
| Middle | the running job, as in Search, or what the last operation did (see "File operations") |
| Right | in a folder panel, the index state when it leaves the panel's sizes unknown: "C:\ is offline. Folder sizes might be missing." or "C:\ couldn't be indexed. Folder sizes might be missing.", "Some names, sizes and dates on C:\ aren't in the index." while the volume is ready but its last build could not read all of it, or "E:\ isn't indexed, so folder sizes aren't shown." when no indexed volume holds the folder; in a search panel, the search's totals, as in Search |

The memory group follows the right group while Settings > General shows it, as in Search. Search's Show inspector does not show; the File operations page covers both modes.

### The Viewer

`F3` on a file, in a panel or in Search's results, opens the Viewer, a window of its own, as Total Commander's Lister is. Each `F3` opens a new Viewer, so the person can view two files side by side. A Viewer is a top-level window that no window owns, so it has its own taskbar button and stays reachable while the main window is hidden. Its keys are its own (window rule 8), so `F3` or `F5` in a Viewer never act on a panel, also while a dialog of the main window is open. Exit in the main window closes every Viewer; closing the main window to the notification area leaves them open. A second Viewer opens below and to the right of the last one by the height of a caption, so the two never cover each other exactly.

- **Several files:** `F3` while several entries are selected, in a panel or in Search's list, opens one Viewer of the selected files, as Total Commander's Lister opens the marked files. It starts at the focused file when that is one of them, else at the first. `N` or `Alt+Right` shows the next file and `P` or `Alt+Left` the previous one, as File > Next file and File > Previous file do, and the title says which one shows: "app.log (2 of 5) – View". The page and the title of the file that shows stay until the next file has opened, as Reload keeps them, and then that file shows from its start; meanwhile the keys and the scroll act on that page, Copy and Find do nothing, because the reader reads the next file, another `N` or `P` steps on from the file that opens, so held keys advance on a slow share, a step back to the file that shows keeps it where it is, and `Esc` or Cancel keeps it too. Folders among the selected entries are left out; when only folders are selected, the focused file shows, and with no focused file the Viewer says "None of the selected items is a file.". The Viewer's reading thread reads the selection, because a selection can hold many entries (see "Rows on demand"); until then the title says "View". `Shift+F3` views only the focused file, also while files are selected, and `Alt+F3` opens it with Settings > Files > External viewer, or with Windows' default program when that box is empty. In Search's list, the file that these keys view is the one selected file.
- **The title** is the file's name and the command: "settings.ini – View".
- **It opens at once, for a file of any size.** It reads only the part it shows, in blocks of 64 KB, on its own thread, and keeps the last 16 blocks. Until the first block arrives, it says "Reading…", once the file has been opening for 0.3 seconds (`core::work::BUSY`), so a quick open shows only the page. So a 50 GB file or a file on a slow network share never holds a window. The file's length is the length when it opened: a file that shrinks ends where its bytes end, and a file that grows shows no more until Reload. Copy and Find read the file again, so they first check that no program wrote it since it opened, by its length and its last-write time. When one did, the selection and the page's place can name other text now, so they do nothing and say "app.log changed since it was opened. Press F2 to read it again." This also holds for a log that a program still writes.
- **Reload:** `F2` or File > Reload opens the file again and reads its length again, as Total Commander's `F2` does, so a log that a program still writes shows its new lines. The page shows the place and the mode that it shows when the file has opened again, in the encoding the person chose, so scrolling meanwhile is kept; when it showed the end, it shows the new end. The old page stays readable until the file opened again: `Esc` or Cancel keeps it, and the old file stays open until the new one has opened and is registered for its drive's removal. Reload and Retry keep the selection.
- **Removing a USB drive closes the file:** the Viewer follows the panel's acknowledged-release rule (see "A panel"). A removal query shows "Preparing to remove the drive."; removal-pending or removal-complete shows "The drive was removed." Retry opens the file at the same place. After Gozler consents, a failed removal restores the file; after its own veto it stays closed for the next attempt.
- **It opens the file so that other programs can still write, rename and delete it** (`FILE_SHARE_READ`, `FILE_SHARE_WRITE` and `FILE_SHARE_DELETE`), so a log file that a program writes opens, and the Viewer never blocks a delete.
- **Text or Hex** is chosen from the first 64 KB: Hex when it holds a zero byte and no UTF-16 byte order mark, otherwise Text. UTF-16 without a byte order mark holds zero bytes, so it shows as Hex until the person chooses UTF-16. `1` shows Text and `3` shows Hex, as in Total Commander's Lister, and so do View > Text and View > Hex, which show the choice.
- **Text:**
  - The encoding comes from the byte order mark: UTF-8, UTF-16 LE or UTF-16 BE. Without one, the text is UTF-8 when the first 64 KB is valid UTF-8, and Windows' ANSI code page otherwise, which the status bar names "ANSI". The status bar names the encoding that shows.
  - **The Encoding menu** reads the text in another encoding: ANSI (`A`), OEM (`S`), UTF-8 (`7`), UTF-16 LE (`6`), UTF-16 BE, and under Other code pages the common Windows code pages by script, such as "Cyrillic (Windows-1251)", "Cyrillic (KOI8-R)" or "Japanese (Shift_JIS)". The keys are Total Commander's. ANSI and OEM are Windows' code pages of the moment, which Windows decodes. A choice shows Text, also from Hex, from the first line at or after the shown byte, and lasts for the file while it shows, Reload and Retry included; the next file of `N` and `P` is detected again. A byte order mark stays out of the text in the encoding it names.
  - A line ends at CR LF, LF or CR. A tab moves to the next multiple of 8 columns. A wide character, such as a Chinese, Japanese or Korean one, or an emoji, takes two columns, and a wrapped row with only one column left moves it to the next. Bytes that the encoding cannot read show as �, as Notepad shows them.
  - Long lines wrap at the window's width. `W` and View > Wrap long lines switch wrapping off, as in Total Commander's Lister; then `Left` and `Right` scroll sideways. Wrapping is on by default. In Hex both are disabled, because a hex row is always 16 bytes. A line longer than 10,000 characters is shown in pieces, because the Viewer finds a line's start by reading back from the shown position.
- **Hex:** each row shows its offset, 8 hex digits, or 16 for a file of 4 GB or more; then 16 bytes in hex, with a gap after the eighth; then the same 16 bytes as characters, with `.` for each byte outside the printable ASCII range.
- **Moving:** `Up`, `Down`, `PgUp`, `PgDn`, the mouse wheel, which scrolls as many rows at a notch as Windows' mouse setting says, or a page, and the scroll bar. `Home` or `Ctrl+Home` goes to the start, and `End` or `Ctrl+End` to the end. The scroll bar maps to the byte position in the file, also past 4 GB, so dragging it to the middle of a 50 GB file shows the middle at once. In Text, a jump shows the first line that starts at or after that byte. When the whole file shows, the scroll bar is disabled, as Notepad's is.
- **The text cursor:** `F6` or Edit > Text cursor shows Windows' caret in Text at the page's first character, as Total Commander's `F6` does, and hides it again. While it shows, the arrows, `Home` and `End` move it in the line, `PgUp` and `PgDn` by a page, and `Ctrl+Home` and `Ctrl+End` to the file's start and end, and the page follows it. `Shift` with those keys selects from where the caret was, also while it is hidden, which shows it. A click or a drag moves a caret that shows. The caret shows only while the text area has the focus, because a thread has one caret. `F6` shows the caret only on a complete page, as a move starts from one: while the page waits for the disk, `F6` does nothing and Edit > Text cursor is disabled, unless the caret shows, which `F6` always hides. A move of the caret that waits for the disk changes the caret and the selection only when it ends: a click, `F6`, Find, `Esc`, the scroll bar or another width or wrapping meanwhile ends it, and the caret stays where it was.
- **Find:** `F7`, `Ctrl+F` or Edit > Find… opens the Find dialog: the text, Match case, Whole words only, and Hex bytes, such as `4D 5A`, which turns the other two off; Find is disabled until there is something to look for. `F3` or Edit > Find next finds the next match after the selected one, or from the page's first byte; `Shift+F3` or Edit > Find previous the one before; both open the dialog when nothing was looked for yet. The dialog shows what was looked for last, in any Viewer. Find selects the match and shows its line at the top unless the page shows it already. Nothing found shows "Couldn't find "error"." Find compares bytes: the text is spelled in the file's encoding, each character also in its other case unless the case must match, so a match's offsets are exact and no file is decoded whole. Text matches start at whole characters after the byte order mark; hex bytes match at any byte. The reading thread reads the file in parts of 1 MB and stops between parts when the person cancels, so a long search shows "Waiting for…" with Cancel, as a slow read does, and `Esc` cancels it. A search that ends after the person chose another encoding shows nothing, neither a match nor "Couldn't find", because it read other text. Regular expressions are not offered (see "Not planned").
- **Closing:** `Esc`, `Q`, `F10`, `Alt+F4` or File > Close, as in Total Commander's Lister. `F3` is Find next. Closing a Viewer activates the main window, with the same focused row, so `F3`, `Esc`, `Down`, `F3` walks through the files as in Norton Commander. Windows would otherwise activate whichever window was behind the Viewer. A main window that the person minimized or hid stays so. A held `Esc` closes one Viewer, not the ones behind it, and the repeats of a held `F3` that opened a Viewer are ignored until the key is released, so they neither open its Find dialog nor find the next match.
- **`F4` does nothing in the Viewer.** Total Commander's `F4` opens the file in the editor, as Commander mode's Edit does; another meaning here would contradict that key.
- **The status bar:** the file's name, the encoding (Text) and the file's size, and at the right the position: "Top", "37%" or "End" in Text, and the first row's offset in Hex.
- **Selecting:** in Text, a drag selects from where the button went down to the pointer, Shift+click selects from where the selection started, or else from the text cursor while it shows, to the click, and a double-click selects a word, a run of spaces or one other character, as in Notepad; the keys of "The text cursor" select too. A drag past an edge of the area scrolls toward the pointer. Over the text the pointer is the I-beam. `Ctrl+A` or Edit > Select all selects the whole file. The selection shows in the system's selection colours, a selected line end as one cell after its line, and stays while the person scrolls, wraps long lines or resizes the window. Switching between Text and Hex keeps Select all and clears a part of the text, because Hex shows bytes, not characters. In Hex, a match of Find selects its bytes, in the hex digits and in the characters; a click clears the selection.
- **Copy:** `Ctrl+C` or Edit > Copy puts the selection on the clipboard as text, and is disabled while nothing is selected. In Text it copies the decoded text, after the byte order mark, with the file's own line ends and tabs; in Hex it copies the rows as the Viewer shows them, with CR LF between them, and selected bytes as hex pairs, such as `4D 5A`. The Viewer's reading thread reads the selected bytes and puts the text on the clipboard, so the window never waits, and a copy that takes a while shows "Waiting for…" with Cancel, as a slow read does. Copy and Find run one after the other: `Ctrl+C`, `F3`, `Shift+F3` or Find… pressed while a file opens, or while another Copy or Find runs, waits and then runs in the order pressed, on the page as it shows then; a newer Copy or Find replaces one of its kind that waits, and `Esc` cancels them with the read. While another program holds the clipboard, it tries again as the main window's Copy does, and then says "Another program is using the clipboard. Try again in a moment." Copy takes at most 32 million characters, 64 MB on the clipboard, because it holds the selected bytes and their text in memory at once: a text file up to 32 MB, or about 6.5 MB as Hex. A larger file shows "huge.log is too large to copy. Copy takes files up to 32.0 MB as text.", a larger part of the text shows "The selection is too large to copy. Copy takes up to 32.0 MB of text.", and neither copies anything.
- **Menus:** File: Next file, Previous file | Reload | Close. Edit: Copy | Select all | Find…, Find next, Find previous | Text cursor. View: Text, Hex | Wrap long lines | Zoom ▸ Zoom in, Zoom out | Restore default zoom. Encoding: ANSI, OEM, UTF-8, UTF-16 LE, UTF-16 BE | Other code pages ▸. Next file and Previous file are disabled past the ends of the files, and Copy while nothing is selected.
- **A file that cannot be opened:** the Viewer's area says "Windows couldn't open settings.ini: Access is denied.", with Retry. A file that fails while the Viewer reads it says "Windows couldn't read settings.ini: The network name is no longer available.", with Retry. `Esc` or Cancel while no row of the page is there yet, as after a Reload from a slow share, says "Cancelled" with Retry, which shows the place that the page waited for; a page that has rows stays.
- **The font** is Consolas, at the height of the window's message font, because columns of text and hex must line up. `Ctrl+Plus`, `Num +` and `Ctrl`+wheel up make it larger, `Ctrl+Minus`, `Num -` and `Ctrl`+wheel down smaller, in steps of 10% from 50% to 400%, as View > Zoom does, and `Ctrl+0` restores 100%.
- **The Viewer remembers** its size and position, Wrap long lines and the text size in `ui.json`.
- **Bytes from the disk are untrusted:** no function of `core::viewer` panics on any input, and each allocates in proportion to its input.

### Compare by content

File > Compare by content… compares two files in a window of its own, as Total Commander's internal compare does. Like a Viewer, it is a top-level window that no window owns, with its own keys (window rule 8), and several can be open. Its default key is `Ctrl+Shift+C`, which Total Commander does not give it; Copy path has no default key.

- **Which two files**, by Total Commander's four rules: with two or more files selected in the active panel, the first two; with one selected, it and the first selected file of the other panel; with one selected and none in the other panel, it and the file of the same name in the other panel's folder; with none selected, the focused file and the file of the same name in the other panel's folder. In Search, which has no other panel, it compares the two selected results (`C39`). Folders are left out, and a file of the same name counts only when it is there. The window's own thread reads the selections, as the Viewer's does. With one file, the window opens with it in the left path box, the focus in the empty right one, and "Choose a file to compare with a.txt." in the sides' place, because the person asked to compare that file. With none, it says "Choose two files to compare." and opens no window.
- **A comparison tool:** Settings > Files > Comparison tool holds a command with `%1` and `%2` for the two files, such as `"C:\Program Files\WinMerge\WinMergeU.exe" "%1" "%2"`. While it holds one, the command runs it, and the command with `Shift` held opens the built-in window instead, as in Total Commander. It keeps the key `compare_tool` in `ui.json`, and the page's Reset empties it. A tool that does not start says "Couldn't start WinMergeU.exe. The system cannot find the file specified. Check the comparison tool in File > Settings > Files."
- **Identical files** show "a.txt and b.txt are identical." and no window. Files are identical when their bytes are; files that differ only where the check boxes compare lines as equal, such as in line ends or case, open the window with "No differences found". The window stays hidden until the comparison ends, or until it has taken 0.3 seconds; then it shows with the progress. While it still looks for the two files then, as on a share that hardly answers, it says "Reading…" in the sides' place.
- **The window** is laid out as Total Commander's "Compare contents", with no menu bar, as Total Commander's has none. At the top, the two path boxes, each with Browse…; a path box shows the end of its path, so the file's name shows. Below them two rows. The first moves through the comparison and decides what matches: Compare, Next, Previous, Find… and Find next, then Binary, Case sensitive (off), Ignore repeated spaces (on) and Ignore frequent lines (on). The second decides what shows: Edit mode, Show only differences with Extra lines: (2), Above each other, Save, and the encodings button, which names each side's encoding, "UTF-8 ↔ ANSI", and opens a menu of Left ▸ and Right ▸, each with the Viewer's encodings, as Total Commander's "ANSI<->ANSI" button does; the progress and Cancel are at the end. In a window too narrow for a row, the row goes on in a row below, and Show only differences stays beside its extra lines. While a comparison runs, the progress, and "Comparing…" in the status bar, show from 0.3 seconds after it started (`core::work::BUSY`), and Cancel from 3 seconds (`core::work::SLOW`), so a quick comparison, such as after a check box, shows only its result; `Esc` cancels it meanwhile. A comparison that replaces one that runs, after a check box, keeps that one's start, so what shows of it stays. Find and Save run long only on a drive that hardly answers, and then the status bar says "Searching…" or "Saving…" from 0.3 seconds, without the progress; from 3 seconds, Cancel shows for Find, and it and `Esc` stop Find. A save has no Cancel, because a save that started always ends. "Comparing…" goes before both. They keep their place while they are hidden, so the sides never move when a comparison starts or ends. A check box compares again at once. Binary compares as Hex while it is checked and as Text while it is not. The extra lines box takes up to three digits and is disabled, with its label, while Show only differences is off. A window opens 1,040 × 600 DIP when none was moved or closed before, because Windows' default size fills most of a large screen. Dropping one file on a side's half of the window sets that side, or the empty path box while the other holds a file; dropping two sets both. Compare, or `Enter` in a path box, compares them; Compare is disabled while a path box is empty. Then the two sides, left and right, each with its line numbers; Above each other puts the left file above the right one. Below them the two-line list shows the caret's row from each side, one above the other, so a long line reads in full, up to its first 65,536 characters, because the list reads the row at every move of the caret; `F9` and the context menu's Two-line list hide and show it. The status bar says "Difference 2 of 3" while the caret is in a difference, else "3 differences found".
- **A comparison that fails** leaves the person where they were (AGENTS.md: established behavior first). While a comparison shows, it stays, a message box says "Windows couldn't read b.txt: Access is denied.", and the path boxes keep the paths the person entered, with the focus in the box of the file that failed and its text selected, as File Explorer's address bar keeps a typed address it cannot open. While no comparison shows, the same text stands in the sides' place, and the path boxes hold the two files, so Compare tries them again. Cancel returns the path boxes to the files that show, or, while none shows, says "Cancelled" in the sides' place. A Hex comparison that can no longer read a file to build its rows again keeps the rows, and the status bar says why.
- **Native controls draw it** (AGENTS.md: Windows draws the window). Each side is a RichEdit control, which colours ranges of text, edits, selects and copies; the line numbers are a read-only RichEdit beside it, and the two-line list another. A RichEdit colours characters, not a whole row, so the line-number column carries a row's colour across its width, and the text marks only the words that differ. Because a RichEdit holds all its text in memory, the sizes below bound what it shows. So that the window's thread does not wait in proportion to a side, the rows stream in by slices (see "Large files" below); an edit reads back only the rows between the selection it replaced and the caret; when the rows align again, the worker sends only the rows that changed, which replace their old rows; the line-number column numbers only the rows near those in view, because an added line numbers every row below it again; and Swap sides swaps the controls, which keep their text.
- **The title** names the two files and the command: "a.txt – b.txt – Compare". A file with changes that are not saved shows `*` before its name, as Notepad shows it: "*a.txt – b.txt – Compare".
- **Lines:** the comparison matches lines with one method: lines common to both files that occur least often anchor the match, as histogram diff does, so blank lines and braces never pull the files out of line. A row that the other file does not have shows an empty row on that side. Ignore frequent lines, as Total Commander's, keeps frequent lines from resyncing lines that differ: a run of equal lines between two differences that only frequent lines make up, and that is no longer than the difference on either side, joins the two differences, whose lines then pair in order. A line is frequent when it occurs at least 3 times in a file and is at least one in 50 of its lines, such as a blank line. So two files that share only their blank lines, such as two different documents, pair line for line, as in Total Commander, instead of falling apart into a difference at each blank line with empty rows between. Two lines that pair in order and are equal, such as two blank lines, are an equal row. The person turns it off for files whose repeated lines matter, such as lists. Each row's line number is followed by a colon, "12:", as Total Commander writes it. A row that differs shows its line number in red on a grey column, and an empty row a grey column with no number. Within two lines that differ, the words that differ show in red, as in Total Commander, matched with the same method, so an inserted word marks only itself; a line longer than 64 KB is marked whole, because splitting it into words takes time and memory in proportion to its length. The match of a line's words gets less effort than the match of the files' lines (`core::compare::diff::Effort`), because the window's thread marks the caret's row at every move; past it, a stretch of repeated words is marked whole. Case sensitive off treats "A" and "a" as equal; Ignore repeated spaces treats a run of spaces and tabs as one space, so lines that differ only there show as equal. In high contrast, the marks use the system's selection colours.
- **Differences:** a run of rows that differ is one difference. The window opens with the caret on the first one. Next and Previous, and `Alt+Down` and `Alt+Up`, go to the next and the previous one, and are disabled where there is none, as the Viewer's Next file and Previous file are past the ends. The buttons' tooltips name the command and its key, "Next difference (Alt+Down)", built from the command's label and key. `F2` and `Shift+F2` go to the next and the previous marked word in the caret's row, and past its end to the next row that differs.
- **Show only differences** hides the rows more than the extra lines away from a difference; a grey row says "125 lines" in their place, and cannot be edited.
- **Hex:** a file whose first 64 KB holds a zero byte and no UTF-16 byte order mark is compared as Hex, as the Viewer decides, and Binary compares any two files so. While such files, or files over the limits below, show, the status bar says why they are compared as Hex, and Binary stays checked and is disabled, because Text would compare them as Hex again. Each row holds 16 bytes, as in the Viewer; rows at the same offset are compared, and the bytes that differ are marked in the hex and in the characters. Case and spaces do not apply. Show only differences and its extra lines build the rows again from the rows that the comparison found to differ, and read only the rows that show, not both files. When a file can no longer be read for that, or another program changed it since the comparison read it, which its size and last-write time tell, the rows stay as they were, and the status bar says why: "b.txt changed since it was compared. Select Compare to read it again." So the marks always belong to the bytes beside them.
- **Encodings:** each side detects its encoding as the Viewer does, from the first 64 KB; when those are all ASCII, the 64 KB from the first other byte on decide, because ANSI letters read as UTF-8 would all be the same � and show as equal. The encodings button's Left and Right read a side in another encoding. A choice compares Text, also from Hex, as in the Viewer, so a file that holds zero bytes, such as UTF-16 without a byte order mark, compares as text in the encoding chosen for it. The button is disabled for files over the limits below, and while either side has changes, because reading a side again would lose them; saving or undoing the changes enables them. Different bytes that the encoding cannot read, and the characters that break a line in RichEdit, such as a form feed, all show as � and match each other. So while both sides have such characters, the status bar says "Characters that can't be read show as � and count as equal. Select Binary to compare every byte."
- **Resync from here:** when the match pairs the wrong lines, the person puts the caret on a line in each side and chooses Resync from here in the context menu; the two lines are paired, and the rows before and after them are matched again. Compare, or any edit, forgets it.
- **Find:** `F7`, `Ctrl+F` or Find… opens the Viewer's Find dialog, with Match case and Whole words only; its Hex bytes is disabled here. Find next or `F3`, and `Shift+F3`, find the next and the previous match, first in the side with the caret, then in the other. Find searches the rows that show, matching as the Viewer's Find does. The window's worker searches the sides' lines, or reads the hex rows again, so a side of 32 MB never holds the window. A match found in rows that an edit changed meanwhile shows nothing, because it was found in other text. When another program changed a file since its Hex comparison, Find looks for nothing and says so, as the rows of Hex do. Find does nothing while no comparison shows.
- **Selecting and Copy:** the mouse, `Shift` with the arrows, a double-click and `Ctrl+A` select as in any edit box; `Insert` or `Space` selects the caret's line while edit mode is off. `Ctrl+C` or `Ctrl+Insert` copies the selection as text, without the empty rows that face the other file's lines.
- **Edit mode:** `F6` or the Edit mode check box lets the person type in either side, paste plain text (`Ctrl+V`, `Shift+Insert`) and delete. `Alt+Right` and `Alt+Left` copy the selected lines, or else the difference with the caret, to the other side, replacing the lines they are paired with. Lines of a read-only side that show � or hold a character that RichEdit would change are not copied, because a save would then write other characters than their file holds; a message says so, and nothing of that copy is made. The rows align again 0.3 seconds after the person stops typing. A command that reads the rows, such as Copy to right, Resync from here, Swap sides, Next difference or Find next, first waits for the rows of the latest edit, so it never acts on a line the edit moved. `Delete` or `Backspace` that only joins an empty row facing the other file's line changes no line, so the empty row shows again. `Ctrl+Z`, `Alt+Backspace` and the context menu's Undo undo step by step, back to the files as they were read; typing in one line is one step. A side stays read-only in Hex, for a file over 4 MB, which the status bar says, and when its text would not save back to the same bytes, such as with mixed line ends, or holds a character that RichEdit would change: one that breaks a line, such as a form feed, or one that it drops or gives back as another, such as U+0007. While edit mode is on, or when neither side can be edited, the status bar then says "A file can't be edited, because edit mode can't keep its line ends or characters".
- **Save:** `Ctrl+S` or Save asks one question about the sides with changes, as Total Commander does. With one side changed, it asks "Save changes to b.txt?" with Save right, Save right as…, Don't save and Cancel. With both changed, it asks "Save changes to a.txt and b.txt?" with Save left, Save right and Save both, each also with "as…", then Don't save and Cancel. Save writes the text to a new file in the same folder and replaces the original with it (`ReplaceFileW`), so a failed save never leaves half a file, and the original's attributes stay. When Windows has already moved the original away and cannot put the new file in its place, the new file stays beside it, and the message names it. Any other failed save says why and how to save elsewhere: "Couldn't save b.txt. Access is denied. To save it in another folder, save again and choose Save right as…". A save to a side's own file first compares the file's size and last-write time with those from when Gozler last read or wrote it. When another program changed it, the save writes nothing, the side keeps its changes, and the message says "b.txt changed since Gozler read it, so it wasn't saved. To replace it, save again, choose Save right as… and use the same name."; Windows then asks before it replaces the file. Save both as… does not take one file for both sides: it says so and asks for the second name again. A file opened through a symbolic link is saved where the link leads, and the link stays. It keeps no `.bak`: Notepad keeps none, and Total Commander's stays beside the file forever. The saved file keeps the original's encoding, byte order mark and line end, and ends with a line end when the original did. A character that the file's code page cannot hold stops the save, and the message names the first one and its line, so the person can find it: "b.txt has characters that Windows-1252 can't hold, such as € in line 12, so it wasn't saved." The person can go on typing while a file saves: the save forgets only the changes that it wrote, so a later change still counts as unsaved, and Undo stops at the changes that a running save writes.
- **Closing:** `Esc`, `Alt+F4` or the title bar's Close; with changes, the window asks Save's question first. After Don't save, a side loses its changes at once. After a Save answer, a side that the answer does not save keeps its changes until the save succeeds, and keeps them when it fails, so a text that cannot be encoded or a file that cannot be written loses nothing. Cancel keeps the window open. Comparing other files asks too, and a comparison that is cancelled or fails then shows the files without the lost changes. While a save runs, the question asks about the changes made since, and the window closes or compares once the saves end; a save that fails keeps the window open. `Esc` first cancels a comparison that runs. The check boxes and the extra lines that change while a comparison runs apply when it ends; Text, Hex and the encodings start it again.
- **Exit, signing out and updating:** Exit asks each compare window with changes in turn, and waits for the saves that the answers start; Cancel in any window stops Exit, and no window closes for it. When Windows signs out or shuts down while a compare window has changes, Gozler holds it, as Notepad does: Windows names the window with "Your changes aren't saved.", and the window asks Save's question; each window that the answer settles closes. The process of `--compare` holds it too. Each sign-out that Windows asks about is held and asked about again while changes remain. Updating Gozler, and a start of another build that asks Gozler to exit, ask the question as Exit does, and Gozler exits, and says so, only after the saves end; Cancel keeps Gozler running, and the setup or the start is told so.
- **Large files:** the window's thread never reads a file. The comparison runs on the window's own worker with a progress bar and Cancel, and opens each file with read, write and delete sharing, so other programs can still write, rename and delete it. Lines are compared for files up to 32 MB and 1,000,000 lines; larger files are compared byte by byte as Hex at the same offsets, reading 1 MB at a time, and the status bar says why. At most 200,000 rows show; past that only differences show, and past that again the first 200,000 rows. The rows also stop before their marked parts pass 600,000, both sides together, because RichEdit lays out each one: two files of 100 MB and 1.3 MB that differ in almost every byte took it about 22 seconds for 200,000 rows. The status bar says where the rows stop, with the number of rows that show: "Showing the first 200,000 rows". The window's thread streams the rows into the sides in slices of about 64 KB of RTF: one slice of each side at first, then more for about 30 ms at a time, after the messages that wait, so the window answers while a large comparison loads. A slice of hex rows that differ in every byte takes about 40 ms, so such a load answers every 50 to 70 ms. Rows that change while others stay, as after an edit or a check box, replace their rows in one message when their RTF is at most about 256 KB, so the view stays where it is. More rows replace all of a side's rows, as a new comparison's do: the first slice shows the first rows, and each later slice goes below the rows that are in and moves neither the caret nor the view. The line numbers follow the rows that are in. The caret goes to its place once the rows around it are in, unless the person has moved the caret or scrolled meanwhile. Meanwhile the sides take no typing, and a command that reads the rows, such as Next difference, Find next or Swap sides, waits until all the rows are in. The commands that wait then go to the session in the order the person gave them; one that changes the lines makes the next ones wait for fresh rows, and of those only the last runs, as when keys are pressed quickly. A newer comparison or alignment replaces the rows of each side that it changes. A side that it leaves alone goes on with the slices it has not streamed yet, and a side whose rows it changes before they are all in streams again whole.
- **Swap:** `Ctrl+U` or the context menu swaps the sides, with their changes.
- **Zoom:** `Ctrl+Plus`, `Ctrl+Minus`, `Ctrl`+wheel and `Ctrl+0`, as in the Viewer, in both sides at once. The theme sets the colours; there is no Font button.
- **Menus:** the window has no menu bar. The context menu: Undo | Copy, Paste, Select all | Copy to right, Copy to left | Resync from here | Swap sides, Two-line list. Find previous, Next difference in line, Previous difference in line and the zoom are on their keys only, as in Total Commander.
- **From another program:** `gozler-ui.exe --compare <a> <b>` opens only the compare window, in a process of its own that ends when the window closes, so Git and other tools can use it as their diff program. Identical files show only the message. This process reads `ui.json` and never writes it, because the main window owns it.
- **The window remembers** its size and position, Case sensitive, Ignore repeated spaces, Ignore frequent lines, Show only differences, the extra lines, the two-line list, Above each other and the text size in `ui.json`. An open window keeps its own options, and a new one opens with the last choice made in any of them.
- **Bytes from the disk are untrusted:** as in `core::viewer`, no function of `core::compare` panics on any input.

### Multi-Rename

Multi-Rename… (`Ctrl+M`, in both modes) gives many entries new names in one step, as Total Commander's Multi-Rename tool does (`cm_MultiRenameFiles`). The person writes a rule, such as "the old name, a dash and a number", sees every new name before anything changes, and starts the renames. The engine does the renames, never replaces a file, and can reverse them (see "Batch rename"). A Total Commander mask works unchanged, except for the placeholders that "Left out" lists. `core::multi_rename` owns the rules, and the dialog is `app::main_window::multi_rename`.

- **It acts on the selected entries, or on the focused row,** never on `..`, in Search, in a search panel and in a folder panel, so found files are renamed in one step; Total Commander needs Feed to listbox first. It is enabled as Copy to folder… is. The dialog opens at once: it takes each entry's path, kind, size and date modified from the rows the list already holds, and reads nothing from the disk.
- **The fields start as the person left them** while the window runs, and as the defaults after Gozler starts: name `[N]`, extension `[E]`, empty Search for and Replace with, Extension too on and the other check boxes off, Case Unchanged, counter start 1, step 1, digits 1. The name box has the focus.
- **A dialog that stays open after Start!,** as Total Commander's does: the renamed rows leave the list, the rows that failed stay, so Start! tries them again, and Undo is one key away.

#### The dialog

The dialog is laid out as Total Commander's Multi-Rename tool, with its captions and access keys, because people who know that tool find every field where they expect it (AGENTS.md: established behavior first). The title bar says Multi-Rename, the command's name. The dialog is modal and resizable; it opens at Total Commander's height and wide enough for the status text's three counts beside the bottom row, and wider when a translation needs wider buttons. A resize keeps the band of fields as it is, gives the list the extra width and height, and moves the bottom row down with the status text taking the extra width; the size is saved in `ui.json`. Windows draws every control.

| Area | Controls |
| --- | --- |
| Rename mask: file name | an editable combo box with the name mask and its history; buttons `[N]  Name`, `+`, `[YMD]  Date`, `[N#-#] Range`, `#`, `[hms]  Time` and `[C]  Counter` |
| Extension | an editable combo box with the extension mask and its history, kept although Total Commander's is a plain box, because the history saves typing; buttons `[E]  Ext.`, `[E#-#] Range` and `[C]  Counter` |
| Search & Replace | Search for and Replace with, editable combo boxes with history; check boxes `^`, `1x`, `[E]`, RegEx and Subst. |
| Upper/lowercase | a drop-down list: Unchanged, All lowercase, All UPPERCASE, First letter uppercase, First of each word uppercase, First of each word uppercase (English in Titles) |
| `?` and the names button | `?` opens Regular expressions; the button with a pencil opens a menu of Load names from file… and Edit names… |
| Define counter [C] | Start at and Step by, each an edit box with an up-down control, and Digits, a drop-down list of 1 to 10 and `a` |
| Saved renames | a drop-down list below the counter, which shows "F2 Saved renames" while no saved rename is chosen (see "Saved renames") |
| The list | a virtual list view: Old name, Ext., New name, Size, Date and Location |
| Bottom | the status text, the next step button with an arrow, Start! (the default), Undo, Result list and Close |

- **A placeholder button inserts at the caret** of the box it belongs to, in place of the selected text, so the placeholder shows in the box and the person learns it. Its caption shows the placeholder before its word, as in Total Commander, and its tooltip says what it inserts, such as "Insert [N], the name without its extension". The placeholder buttons, `?` and the two icon buttons keep the width of Total Commander's grid; the bottom row's other buttons share one width.
- **`+`** opens a menu of every placeholder that has no button, with what it inserts, in Total Commander's order. `[X]` shows only while the clipboard holds text, because without text it keeps every name.
- **`#`** opens a menu of the texts whose ranges no button inserts: the whole name with its extension, the folder that holds the entry, the folder above that, and the full path. Each opens Range on that text and inserts `[A2-5]`, `[P2-5]`, `[G2-5]` or `[2-5]`.
- **Range** shows the focused row's text in a read-only edit box, three check boxes, "Measure first character from the end", "Measure last character from the end" and "Use [first,length] instead of [first-last]", and at the lower left the placeholder that OK inserts, which follows the selection and the check boxes. So selecting characters gives `[N3-6]`, `[N-8-5]`, `[N3--5]` or `[N3,4]`. A first character counted from the end counts the last one from the end too, because no range form counts only the first from the end. OK is disabled while nothing is selected.
- **The symbol check boxes have full names:** `^` is Match case, `1x` First only, `[E]` Extension too, RegEx Regular expression and Subst. Whole name. Each name is the check box's tooltip and, through `IAccPropServices`, its name for a screen reader, which reads the symbols as punctuation. The icon buttons' captions are their names for a screen reader, and their tooltips name their keys.
- **Regular expressions** (`?`) is a dialog with Gozler's own text on what Search for and Replace with take with RegEx on, because Total Commander's regular expressions differ from Gozler's.

#### The mask

The name mask and the extension mask are text with placeholders in square brackets. Text outside brackets goes into the new name as it is. The new name is the name mask's result, then a dot and the extension mask's result when that result is not empty. Placeholders are case-sensitive: `[M]` is the month and `[m]` the minutes.

| Placeholder | Inserts |
| --- | --- |
| `[N]` | the name without its extension; a folder's whole name |
| `[E]` | the extension without its dot; empty for a folder |
| `[A]` | the whole name, with its extension |
| `[P]` | the name of the folder that holds the entry |
| `[G]` | the name of the folder above that |
| `[B0]` … `[B9]` | a folder counted up from the entry: `[B0]` is `[P]`, `[B1]` is `[G]` |
| `[B+0]` … `[B+9]` | a folder counted down from the root: `[B+0]` is the drive letter without its colon, or the server of a share, whose `[B+1]` is the share; `[B+1]` the first folder |
| `[2-5]`, and every other range without a letter | characters of the full path, with the extension |
| `[S]` | the size in bytes; nothing for an entry whose size the list does not know |
| `[%USERNAME%]` | an environment variable, read once when the dialog opens; `[%x%\]` its last folder, and `[%x%_]` its value with each `\` replaced by the character after the second `%`, here `_`, and `:` removed. A variable that does not exist inserts nothing, so the rest of the name is still made |
| `[X]`, `[X+]` | the clipboard's text without the line ends at its end, such as the one that a copied Excel cell ends in, and with `*?:\|"<>` and every other control character as `_`. Without text, `[X]` keeps the row's name with "No text on the clipboard", and `[X+]` inserts nothing |
| `[u]` | nothing; anywhere in the mask, it joins separated accents to their letters (NFC) in the entry's name before the other placeholders read it. Total Commander requires it first; the result is the same |
| `[[]`, `[]]` | `[` and `]` |
| `[I]`, `[I0]`, `[I1]` | nothing |

**The clipboard** is read through the work owner when a mask with `[X]` changes, because the program that owns the clipboard can make a read wait. Until the text arrives, the list keeps its previous names, and Start! does nothing; "Updating names…" and a disabled Start! follow the timing of "Names are computed through the work owner" below.

**A folder has no extension.** `[N]` is a folder's whole name and `[E]` is empty, as a panel's Ext column is empty for a folder, so folders whose names hold dots rename without a switch. Total Commander splits `My.Folder` unless the mask starts with `[I]`; Gozler accepts `[I]` and ignores it, so Total Commander masks keep working.

**Ranges.** Each of `[N]`, `[E]`, `[A]`, `[P]` and `[G]` takes a range after its letter; `[B…]` takes one after `_`, as `[B1_2-5]`. Positions count characters from 1. Each Unicode character counts once, also one that Windows stores as two UTF-16 units, such as an emoji.

| Range | Characters |
| --- | --- |
| `[N3]` | the 3rd |
| `[N-3]` | the 3rd from the end |
| `[N2-5]` | 2 to 5 |
| `[N2,5]` | 5 characters from the 2nd |
| `[N2-]` | from the 2nd to the end |
| `[N-8,5]` | 5 characters from the 8th from the end |
| `[N-8-5]` | from the 8th from the end to the 5th from the end |
| `[N2--5]` | from the 2nd to the 5th from the end |
| `[N-5-]` | from the 5th from the end to the end |
| `[N02-9]`, `[N 2-9]` | 2 to 9, filled from the left with zeros or spaces to 8 characters when fewer exist |

A range past the end of a name gives the characters that exist, and an empty text when there are none, so a rule that works on most names keeps working on short ones.

**The counter**

| Placeholder | Inserts |
| --- | --- |
| `[C]` | the counter, with the Counter fields |
| `[C10+5:3]` | the counter starting at 10, stepping by 5, 3 digits; each part is optional, as `[C10]`, `[C+5]`, `[C:3]`, and the step can be `-5` |
| `[C:a]` | digits from the largest value the counter reaches in the list, as Auto does |
| `[C+1/100]` | a counter that steps once every 100 rows, such as for `[C+1/100]\[N]` |
| `[Caa+1]` | letters: `aa`, `ab` … `az`, `ba`; the start sets the width |
| `[c]`, `[c1]` | the number of entries in the list |
| `[c2]` | the same, with the Digits of Define counter |
| `[c3]` | the last value of the counter of Define counter |

Every row of the list takes the next value in the list's order, including a row that keeps its name, so one row's problem never renumbers the others. A placeholder with its own settings takes the parts it leaves out from the Counter fields, so `[C10]` steps and pads as the fields say. Fewer digits than the value needs show the whole value.

**Dates and times**

| Placeholder | Inserts |
| --- | --- |
| `[Y]`, `[y]` | the year, 4 or 2 digits |
| `[M]`, `[D]` | the month and the day, 2 digits |
| `[h]`, `[H]` | the hour, 00 to 23 or 01 to 12 |
| `[m]`, `[s]`, `[v]` | minutes and seconds, 2 digits; milliseconds, 3 digits |
| `[i]`, `[i1]` | `am` or `pm`; `a` or `p` |
| `[d]`, `[t]` | the date and the time in Windows' short formats, with `/` as `-` and `:` as `.` |
| `[YMD]`, `[hms]` | several date letters in one bracket insert one after another |
| `[T1]` | the date fields after it read Date modified; this is the default. An entry whose row has no Date modified keeps its name, and its row says "No date modified" |
| `[T2]` | the date fields after it read the time the dialog opened |
| `[T3]` | the date fields after it read the time the fields last changed |
| `[T4]` | the date fields after it read Date taken, or Media created for a video; an entry without one keeps its name, and its row says "No date taken" |
| `[T1+60m]`, `[T4-2h]` | the same, moved by a number of `s`, `m`, `h`, `D`, `M` or `Y`, such as to correct a camera clock |

Dates are local time, as the list shows them. Date taken comes from Windows' property system, the values that File Explorer shows as Date taken (`System.Photo.DateTaken`) and Media created (`System.Media.DateEncoded`), because a parser of our own would be untrusted-bytes code to maintain for the same answer. It is read once for each entry, on the work owner, only when a mask uses `[T4]`; the status line counts "Reading dates taken… 120 of 400", and while the mask uses `[T4]`, the list cannot be sorted or edited until every date is read, because the dates are read in the rows' order. A rule that reads no date taken stops the read, and `[T4]` then starts it again.

**Case placeholders** change the case of the text the mask makes after them: `[U]` uppercase, `[L]` lowercase, `[F]` the first letter of each word uppercase and the rest lowercase, `[f]` the same with English title rules, `[n]` back to the case the text has. Words follow the search rule: a word starts at the beginning of the text or after a character that is not a letter or a digit. English title rules keep these words lowercase, except as the first or the last word: a, an, the, at, by, for, in, of, on, to, from, up, and, as, but, or, nor, yet, so, vs. When the text makes folders, each name between two `\` has a first letter, a first word and a last word of its own.

A mask that cannot be read, such as `[Q]` or a `[` with no `]`, gives no new names; the status line names the first error: "[Q] isn't a placeholder." or "A [ has no ].".

#### Search and replace, Case and the order of the steps

- **Search for** finds text without regard to case, or with it when Match case is on. It does not ignore accents, so `ä` can be replaced by `ae`. `*` stands for any characters and `?` for one. `*` takes as few characters as it can, except at the end of Search for, where it takes the rest of the name.
- **Several pairs** are separated by `|`: `ä|ö` with `ae|oe`. A pair without a replacement replaces with nothing.
- **First only** replaces the first match of each pair. **Extension too** also searches the extension; off, only the name changes.
- **Regular expression** reads Search for in the syntax of Search's `regex:`, and Match case applies to it as above. Replace with takes `$1` to `$9` and `${name}`. `\U`, `\L` and `\F` directly before a group make that group uppercase, lowercase or first letter uppercase, and `\n` keeps its case. Anywhere else, `\` separates folders, so `\New` keeps its letters. **Whole name**, available only with Regular expression, replaces the whole name with Replace with when the expression matches, and keeps it when it does not. An expression that does not parse gives no new names, and the status line says why.
- **Upper/lowercase** changes the new name last. All lowercase and All UPPERCASE change the whole name, the extension included. First letter uppercase and the two First of each word uppercase change the name without its extension, because an extension such as `Jpg` is never wanted.
- **The order** for each row: the masks, then search and replace, then Upper/lowercase, then the checks of "Names that cannot be used", then numbering. A row whose result equals its name keeps its name, which New name shows, and the status line does not count it.

#### Folders and names that cannot be used

- **A `\` in the result** separates folders below the entry's folder; the missing ones are created. `..` goes up a folder, as in Total Commander. A trailing `\` is removed. A rename stays on the entry's drive: a name that goes above the drive's root cannot be used, and a new path that reaches another volume through a mount point is a failure that the engine finds.
- **Each folder name in the result** follows "Names the person types" (`core::typed`): trailing dots and spaces are trimmed, and a device name such as `NUL` or a character that no name holds cannot be used. A name longer than 255 characters, an empty name, a path that starts with a drive, `\` or `\\`, and an empty folder name such as `a\\b` cannot be used either.
- **A row with a problem keeps its name, and the other rows are renamed,** as Total Commander skips a file that has no date taken. Its New name says why, where Total Commander shows `<Error!>`: "Not valid: " and the reason, "No date taken", "No date modified" or "No text on the clipboard", and the status line counts these rows.

#### Numbering

Names are compared without regard to case, as NTFS compares them.

- **Two rows that get the same new name:** the first in the list's order gets it, and each later one gets the first free numbered name, `name (2).ext`, then `(3)`, with the numbering of Keep both. A row whose own name is that first free name keeps it.
- **A new name that an entry outside the batch holds,** or an entry of the batch that keeps its name: numbered the same way, in the preview, so no question is needed and nothing is replaced. Total Commander asks at Start! instead, and its preview does not show the numbers. The preview knows the rows of a folder panel's folder; in a folder that the preview does not list, as in Search, the engine finds the name in use and numbers it, and the list of that folder shows the name it got.
- **Not in use:** a name that another row of the batch gives up, as in a swap or a shift (`1→2`, `2→3`), and a change of case only.
- The preview calls the engine's numbering function, so the two never number differently. A numbered row shows its numbered name, and the status line counts these rows.

#### The list

- **The columns:** Old name is the whole name with its extension, as in Total Commander. Ext. is the extension, empty for a folder; a click on it sorts by extension, then by name. New name is the new name, or the reason a row keeps its name. Size and Date are the size and the date modified as Gozler's lists show them. Location is the folder that holds the entry, shown always, because it tells apart two entries of the same name. The headers can be dragged into another order.
- **The list starts in the order the entries had,** in the panel or in Search, so the counter follows what the person saw. A click on a column header sorts by it, and a second click reverses the order. The selection and the focus stay on their rows. The order is computed through the work owner, as the names are, and a sort that is still computed ends when rows move or leave the list, or when the batch starts. `Alt+Up` and `Alt+Down` move the focused row, as in the transfer queue, because `Shift` with an arrow selects rows in Gozler's lists. A drag moves a row as in Total Commander: the row follows the mouse through the list until the button is released, and `Esc` stops it where it is. `Delete` removes the selected rows from the list, not from the disk, and the context menu calls it Remove from list.
- **Names are computed through the work owner.** A list of up to its inline size of 1,000 rows is computed at once; a larger one keeps its previous names while the work runs, and a newer change cancels the older work. The status line says "Updating names…", or counts the dates taken it reads, only once the work has run 0.3 seconds (`core::work::BUSY`), counted from the first change since the names were last current, so typing on keeps what shows; until then it keeps the previous names' counts, or says nothing before the first names. Start! and Next step act only when the names shown belong to the fields and the rows shown; a change marks them out of date at once, because `Enter` arrives before the timer that computes them. They keep how they looked for the previous names, and do nothing, until the work has run 3 seconds (`core::work::SLOW`); only then are they disabled, so a quick computation never dims them.
- **The status text** sits left of the buttons, where Total Commander's is, on two lines. When a translation widens the buttons, the dialog grows by the same width, so the status text keeps its width. It counts what Start! will do, and never hides the known counts behind a problem in some rows: "9 of 12 entries get a new name. 2 are numbered. 1 can't be renamed." A row that failed at Start! keeps its new name in the cell, because Start! tries it again, and its tooltip gives Windows' reason.

#### Next step

Next step (`F5`, or the arrow button left of Start!) applies a second rule to the result of the first, as Total Commander's does.

- **Each row's new name becomes the name the masks read,** with the numbering it got, and the fields return to their defaults. A row with no change or a problem keeps the name it had. The status text says the step: "Step 2. 9 of 12 entries get a new name." `F5` again adds a step.
- **`[N]`, `[E]` and `[A]` read the last part of a step name;** a folder part that an earlier step made, such as `sub\` in `sub\a.txt`, stays in front of what the next step makes. `[P]`, `[G]`, `[B…]`, the full path, sizes and dates still read the entry on disk. When the next step cannot make a name for a row, the row keeps the name of the step before.
- **Old name keeps the name on disk,** and Start! renames from it to the last step's name in one batch, so one Undo reverses every step. The steps belong to the list, not to the fields: a saved rename, (Default) and Edit names change only the current step. Start! and Close end the steps.

#### Start!

- **Start!** is enabled when at least one row gets a new name. It submits one batch with the rows that get a new name, the rows that failed before first, then the others in the list's order, and leaves out the rows with no change or a problem. A numbered row is sent with the name before its numbering, so the engine counts from that name also in a folder that the preview does not list. It puts the texts of the four boxes first in their histories.
- **While it runs,** the fields, the list and Start! take no input, nor do the keys that open or change something, such as `F2`, `F5`, `F10`, `Delete` and `Alt+Up`; a pick in Saved renames goes back to the rename that applies. Once it has run 0.3 seconds (`core::work::BUSY`) the status text counts "Renaming… 4,210 of 10,000". Once it has run 3 seconds (`core::work::SLOW`) they are disabled too and Close has the focus, so a quick batch never dims them. Close closes the dialog; the batch goes on.
- **The batch shows as a rename does,** with Move's transfer presentation, and takes its entries as a move does: they leave the folder panels and show struck through in the search lists until the lists read again. Its row says "Rename {folder}", and the status bar "Renaming 12 items" and "Renamed 12 items"; Cancel all cancels it as any transfer. A failure goes to the operation's Report.
- **When it ends with the dialog open,** the renamed rows leave the list. Each row that failed stays, and keeps the new name it had, so the counter does not number it again, also after a sort, a move or a removal; a change to a field, a saved rename, Next step or Edit names computes its name again. The status text says "Renamed 98 entries. 2 couldn't be renamed.", and Start! tries the failed rows again. Total Commander shows the failed rows in bold; Gozler leaves that out, because every row with a new name that stays after Start! is one that failed.
- **Result list** is enabled once a batch, an Undo included, ends while the dialog is open, as in Total Commander. It opens a dialog titled Result list with one line for each entry of that batch, "old path → new path", and "path: Couldn't rename: " and Windows' reason for each failure, in a read-only box with Copy and Close.
- **The selection follows the renamed entries.** When the dialog closes, a folder panel selects the renamed entries that are in its folder, under their new names, and focuses the new name of the entry it had focused, as it follows an `F6` rename. After an Undo it selects them under the names they have again; while an Undo still runs, it keeps its selection.

#### Undo

- **The window keeps the renamed entries of the last 20 batches,** each as its old path and the path it got, newest first, until Exit, as Total Commander does. A batch that renamed nothing is not kept. It reverses Multi-Rename batches only; it is not a general Undo of file operations.
- **Undo** (`Alt+U`) is enabled while a batch is kept. It asks first, in a dialog titled Undo: "Undo the last Multi-Rename of 12 entries?", or for one entry, "Undo renaming "a.txt" to "a-1.txt"?", with "Entries that changed since then keep their names." below it, and Undo, the default, and Cancel.
- **Undo submits a batch** that renames each entry back, the last rename first. An entry that is no longer at the path it got, or whose old name is in use, fails and is listed; nothing is numbered or replaced. The folders that the batch created stay. The batch leaves the list of kept batches, and the Undo itself is not kept, so each press goes one batch further back. The status line says "Undid the renames of 12 entries." and "1 couldn't be undone.".
- A row in the open dialog whose entry the Undo renamed fails at Start! as any entry that no longer exists does.

#### Edit names

The names button and `F10` open a menu of Load names from file… and Edit names…, as Total Commander's do; its Configure editor… is left out, because Edit names edits the names in Gozler. Load names from file… opens the common file dialog, reads the file through the work owner, as UTF-8 with or without a byte-order mark or as UTF-16 with one, and opens Edit names with its lines once no batch runs and nothing else is open over the dialog, so the count check and OK stay in one place. A file that cannot be read says why in the status text: "Couldn't read names.txt: Access is denied.", before the counts

Edit names… opens a dialog titled Edit names, with "New names, one per line:" and a multi-line edit box that holds the rows' new names in the list's order, with their extensions and any folders. While those names are computed, it does nothing, as Start! does. The person types or pastes, which needs no external editor as Total Commander's does. OK gives each row the name on its line and closes; the names then pass the checks and the numbering, as computed names do. The fields are disabled, and the status line says "The names come from Edit names.". Choosing (Default) or a saved rename returns to the fields. A count of lines other than the count of rows keeps the dialog open with a balloon: "There are 98 names for 100 entries. Write one name on each line." Empty lines at the end are not counted.

#### Saved renames

- **Saved renames** (`F2`) is a drop-down list: (Default), then each saved rename by name in alphabetical order, as Total Commander sorts them, then Save… and Delete…. A saved rename holds every field of the dialog. Selecting one fills the fields; (Default) sets the defaults. Save… and Delete… open their dialog only when the person chooses them in the open list, by a click or `Enter`, so the arrow keys pass them by, as the filter pane's Custom… does.
- **Save…** asks for a name in a dialog titled Save. A name in use asks "Replace the saved rename "Photos by date"?", with Replace and Cancel. **Delete…** asks "Delete the saved rename "Photos by date"?", with Delete and Cancel, for the saved rename chosen last. While none is chosen, it says to choose one first.
- **History.** The name, extension, Search for and Replace with boxes each keep their last 20 texts, newest first. `Shift+Delete` in an open list removes one.
- Both are saved in `ui.json` under `multi_rename`, with the dialog's size. A missing value gives an empty list, and a saved rename that this version cannot read is left out without the others.

#### Keys

| Key | Does |
| --- | --- |
| `Enter` | Start!, from a box or the list; in an open drop-down list, closes the list |
| `Esc` | Close, also from a box; in an open drop-down list, closes the list |
| `F2` | open Saved renames |
| `F5` | Next step |
| `F10` | the names menu: Load names from file… and Edit names… |
| `Alt` and an underlined letter | the field or button with that access key, as in Total Commander, such as `Alt+M` for the name mask and `Alt+U` for Undo |
| `Delete`, `Alt+Up`, `Alt+Down` | in the list: remove rows, move the focused row |
| `Shift+Delete` | in an open history list: remove the entry |

#### Left out

| Total Commander | Task | Why not |
| --- | --- | --- |
| `[=plugin.field]`, `[=?]  Plug-in`, `[?#-#]` | a content plug-in field | Gozler has no plug-ins; the Plug-in button's place stays empty |
| Configure editor… | edit the names in another program | Edit names edits them in Gozler |
| `MULTIRENAME=<name>`, `MULTIRENAME <UNDO>` | run a saved rename or Undo from a button | Gozler has no button bar |
| The question at Start! about names in use | number names in use | the preview numbers them, so nothing waits for an answer |
| "Please press 'Start!' to start renaming!" | — | the status text's counts say more |
| Bold failed rows | see which renames failed | the rows with a new name that stay after Start! are the failed ones, and the status text counts them |
| Restart as administrator | rename where Windows denies it | Move to folder… does not offer it either |
| `wincmd.ini` keys such as `MultiRenameUndoHistoryLen` | — | Gozler keeps its own settings in `ui.json` |

## File operations

These rules apply to both modes. Search reaches them through Copy to folder…, Move to folder…, Delete, Cut, Paste and a drop on a folder row (see "Commands", "Copy" and "Dragging"); Commander mode through `F5`, `F6`, `F7`, `F8`, Rename, Cut and Paste. The engine, `gozler-fileops`, does the disk work, in the window's process with the person's own permissions, never in gozlerd, because a pipe request to a service that runs as SYSTEM would let any local user delete any file. "The copy, move and delete engine" holds the engine's design.

The UI work owner constructs the engine Queue in the background. Commands
become available only after its saved operations have been read and adopted,
so no new operation can replace recovery state before restoration finishes.
Closing during restoration adds no command or persistence wait. Queue keeps
its own scheduler and process-exit lifetime.

- **Copy and Move ask first.** Both modes use the dialog of "Copy and Move", titled "Copy to folder" or "Move to folder". Browse opens the standard Windows folder picker. Search opens at the last folder chosen there.
- **Delete asks:** "Permanently delete 12 items?" and below it "They won't go to the Recycle Bin."; for one entry it names it, "Permanently delete "report.pdf"?", and below it "It won't go to the Recycle Bin." Delete and Cancel, with Cancel as the default. Gozler never uses the Recycle Bin (owner ruling).
- **A delete of rows nobody saw asks for a word.** When Search's selection holds a row that its list did not show when Delete ran, such as after `Ctrl+A`, a dialog says "Permanently delete 12 items?" and "Some of them aren't on screen. They won't go to the Recycle Bin.", and its Delete button is enabled only once the person types "delete", in the window's language and without regard to case (**Owner decision**, 2026-10-28), because Search reaches files across every drive. Cancel needs no word. A selection that the list shows whole, and every delete in a panel, asks the question above, because a panel shows one folder, where deleting all of it is ordinary, as in Total Commander and File Explorer.
- **Copy and Move capture one policy before preparing.** Replace older files, the default (**Owner decision**, 2026-12-22), replaces only a strictly older destination, even when equal dates have different sizes, and lists the files it keeps as skipped, so a copy never costs the person newer work. Update changed files replaces every same-name file whose size or last-write time differs, including a newer destination. A `ui.json` that holds a rule keeps it. Under both, a file of equal size and last-write time counts as done, not skipped, so a copy onto a current backup completes without errors; a move keeps that source and lists it as kept. Keep both uses the first free numbered name. Skip existing files keeps the destination. Missing names are written, same-name folders merge, and file/folder mismatches fail. The tooltip of the rule says that Update changed files also replaces newer destination files, and the line Replaces counts them. There are no later conflict questions, including for a file that appears after preparation.
- **The operation then runs in the background.** The person goes on browsing, searching and starting other operations.
- **File operations is a page over the whole window,** in Search and in Commander mode, from the menu bar down, so it covers the status bar too. It has two views: the operations, and Failures, which are the files that were not done (**Owner decision**, 2026-12-31: "failures on their own page is by far the best that I've seen here"). View > File operations (`Ctrl+J`) and View > Failures (`Ctrl+Shift+J`) open their view, turn the page to it, and close the page when it shows. A click on the status bar's summary opens the operations, and one on its warning the failures. The link at the top right of each view goes to the other. `Esc` and the back arrow return to the view that the person came from, else to the list, with its focus (`Change::Back`); while Find holds a text, `Esc` empties it first. The page is a child window that shows only after it has its texts, and what it covers keeps its place, so nothing flashes (`app::file_operations::page`). **No command reaches a list behind the page,** by key or by menu: only the commands that need no list work (`MenuItem::is_covered`), and Copy, Select all and Find work in the page's Find. Search, Commander and Show in Commander close the page, because it would hide what they show. `core::file_operations::page` decides everything it says and does, off the window's thread, and `core::file_operations::layout` places its controls. The page is light grey, with the drive cards and the frame around the lists in white. These are Windows' own colours of a plain static control under them, so nothing is painted; in the dark theme both are the window's one ground, and the frames separate them.
- **Each thing has one place, whatever is selected and on both tabs** (**Owner decision**, 2026-12-31: "whenever I look, I know exactly where to look"). The operations show the back arrow and the title, the drive cards (see "The drive cards"), the progress with MB/s and IOPS at its right, the two tabs, which `Ctrl+Tab` goes through, in their frame the list and four lines of facts, and the buttons. Failures show the grouping, Find, the groups, the files, what helps, the facts and the buttons, without the drives and the progress. All buttons are as wide as the widest, so Retry and Clear keep their place on both views. A window below 900 px of width or 600 px of height is a small one: its spaces are smaller, and the Operation column of the failures goes. Failures keeps its lines of facts while the lists stay 110 px high. Names are cut last, with the whole name in the tooltip. `Shift` and `Ctrl` select several rows.
- **The tabs are Windows' own tab control** (`win::tabs`), all of one width. It lies below the page's other controls. The control fills the ground beside its tabs with the light system colour in every visual style, so its window region leaves that ground out and the page shows there (`Tabs::cut`). Where Windows has no dark tab control (`dark::Styles::Partial`), its tabs stay light.
- **The queue's order changes by dragging,** with a line where the row would go, by the row's menu and by `Alt+Up` and `Alt+Down`. `Alt+Home` and Run next in the menu put an operation before all that wait, without a stop of what runs, and `Alt+End` puts it last. Windows draws a list view's own insertion mark only in its icon and tile views, so the line is a static control. `Ctrl+Enter` is Run first: the engine first quiesces the displaced transfer, preserves its progress and later readmits it. A manual pause survives that return. `Delete` cancels only what has not started, and clears what ended. The engine decides whether it has started (`Queue::withdraw`), because the page can still show a copy as waiting for a moment after it started. Once a transfer has started, also while it is paused, makes room for another or waits for its drive, only Cancel stops it (**Owner decision**, 2026-12-22: "fix the delete key so it never cancels a running copy").
- **Edit changes a copy or a move that has not started,** also one that is paused or still prepares. The button, `Enter`, a double-click and the row's menu open the dialog of "Copy and Move", titled "Edit copy" or "Edit move", with Save in place of Copy or Move and without Mirror and Sync, which a waiting copy can't become. It acts on one row, so it is off with several selected.
  - The dialog opens once the queue holds the operation, so the copy never starts under it. One that started at the moment of the press opens no dialog.
  - It lists what the operation takes and what did not fit in it. An entry that the person unticked before is no longer in the operation, so it does not come back. A relative path in To is in the folder of the first entry.
  - Save prepares the operation again at its place in the queue, and Run first puts it in front as on the page. Cancel changes nothing.
  - The next copy starts with neither the rule nor the folder that Save set, because the person corrected one operation.
  - When fewer entries go than a Paste of cut files brought, the clipboard keeps those files, because not all of them move.
- **On Failures the commands act on the selected files, or on all that are shown when none is selected.** When the selected files leave the list, none is selected and the commands are off until the person selects again, so a second press acts on no other files. A click on the group, also on the one that is already selected, goes back to all its files. The facts are then of all that show, and the text under the list still says what the retry came to. The groups open and close with their arrow, `Enter`, `Left` and `Right`. `Space` acts as a click. The menu of a file also has Show in Commander and Copy path.
- **The status bar shows one transfer summary.** Its progress covers all accepted work in the current queue, retaining finished contributions until a new queue starts. While a location does not answer, the bar follows the queue from left to right: what was done, the skipped transfers' piece in yellow, what is done after it in green, and the rest empty (`Batch::gap`). The yellow piece is as long as the work it stands for, but at least 5% of the bar, and it has that length when the size is not known, because no folder is read to find it. When nothing else can run, all that is left is yellow. The percent counts only finished work, the tooltip names the location, and a transfer that goes on keeps its place, so the bar does not jump. The yellow piece is a second native bar over the first (`GapBar`). The bar is up to 220 px wide at 96 DPI, and gives way to the percent and the rates down to 64 px. Unknown or mixed totals remain indeterminate. **It names what really moves:** a transfer that is paused, or that waits for a location that does not answer, comes first only when nothing moves, and then it shows no speed and no time left. A transfer that starts keeps the summary of the transfers that ended before it, or none, until it has run 0.3 seconds (`core::work::BUSY`), and its Pause and Cancel show from 3 seconds (`core::work::SLOW`), so a fast copy shows only its result; Cancel all and the page cancel it meanwhile. The summary is plain status and has no buttons: native static controls and a progress bar show the operation's icon (`Glyph::CopyTo` for a Copy, because the clipboard icon `Glyph::Copy` reads as copying to the clipboard), the activity with its name, "Copying Music and 2 more", the bar, the percent, the time left, MB/s and IOPS, and their widths follow "Held width" below. The activity is a link. A click on the summary opens the File operations page; a right click opens the context menu of what the displayed transfer can do (`core::file_operations::menu_nodes`): Pause or Resume and Cancel, which appear from 3 seconds on as above, and Report, which opens the page, once only files that were left alone remain. Those actions act on the displayed operation id. The summary's controls and its progress bar let the mouse through (`HTTRANSPARENT`), so the status bar sends the click (`NM_CLICK`, `NM_DBLCLK`, `NM_RCLICK`) and the window tests the click's point against the summary's own place (`Transfer::entry`), which leaves the indexing entry beside it out. Completed work has no disabled Pause or Cancel placeholders. After the last transfer ended, the summary counts the files that a rule or a move left alone, such as "Copy 156 kept", until they are cleared. Export, service fixes and Delete keep their separate status object beside it. Only the status engine separates those shared objects. File > Cancel targets its displayed operation. The taskbar combines running progress, and shows it once the status bar shows a running transfer or Delete, so a fast operation never shows it there either. It is yellow (`TBPF_PAUSED`) while everything left is paused or waits for a location that does not answer.
- **The status bar warns of what is not done.** After the summary stand a yellow warning icon and two links, "34 items failed, 3 more so far · 1 operation interrupted". It says "item", because an entry can be a folder or a link. Before a warning is cut the rates go, the bar gets shorter, and the activity says only what it does, "Copying" (**Owner decision**, 2026-12-31), with the whole text in the tooltip. Then the warnings take their short form, "37 failed · 1 interrupted". It counts the failed files of every ended operation, of a delete too and of the operations that an earlier start left, the files that running operations could not do so far, and the interrupted operations, so a copy that runs for hours tells of its failures at once. It stays until the files are done or cleared, whatever starts meanwhile. A click on the first opens Failures, and one on the second the queue. Clear stands after the first link, an icon button with Clear's icon, and a right click on a warning offers Show and, on the first, Clear. Clear there does what Clear on Failures does for the ended operations that the warning counts: it asks "Clear 204 items from the list?" with all that they still list, also the items that a rule left alone, and takes them off, except what an unfinished retry has. The operations stay on the page, so a cancelled one keeps its Continue. It is off, and its tooltip says why, while only running operations have failures. They stand last, and their texts have a held width, so a count moves nothing beside it. `Page::warnings` words them from the counts that the page shows too.
- **When an operation ends,** panels refresh and taken entries are released, whether or not the person looked at its files. Successful and cancelled transfers disappear from the status bar; files that failed or were left alone remain there until they are cleared. Successful item counts exclude skipped or failed source entries; recovery and unfinished-output cleanup errors do not subtract successfully processed items. Reports hold shared immutable outcomes; Clear releases that report and its status contribution, so it does not come back at the next start. The page keeps every ended copy, move, synchronization and delete until then.
- **A failure does not stop other possible work.** The page lists what an operation could not do (see "What the queue and its failed files say"), also after a refusal and a full disk. A failed delete is told as a failed copy is. A new folder that failed says so in one message box only, with the folder's name and Windows' reason, because it is no operation of the page and the person waits for it in the panel.
- **Failed files are told once,** so the person learns of them without looking (`core::file_operations::unseen`, which `MainWindow::tell_failures` asks at each step of the queue, when the window comes to the front, and every 250 ms while something waits to be told):
  - Once nothing goes on by itself any more, the page opens on Failures with the operations that failed, and a page that is open turns to them. It does so once, not while a dialog, a menu, a drag or a rename is open, and only after two seconds without a key, a click or a movement of the mouse, because its lists would take keys that were meant for a panel. Until then the page never turns by itself. A paused or edited transfer, or one that waits for a location that does not answer, does not hold it back.
  - While another program is in front, a Windows notification and a red taskbar button (`TBPF_ERROR`) say it instead, also when the page is open. A click on the notification opens the failures. What fails later replaces the notification with one that counts everything. Both go when the window comes to the front; without a click the page then opens by the rule above.
  - The notification needs an icon in the notification area. Without "Keep running in the notification area" the icon shows for the notification only, and goes when that closes or the window comes to the front (`app::work::tray`).
  - Nothing is told of a new folder, which has its message box, of files that a rule or a move left alone, of links that the drive can't hold, after a Cancel, which the person chose, and of an operation that ended before this start.
- **Exit while an operation runs** asks first; the question says how many operations run and offers to stop them and exit. Close, when Gozler keeps running in the notification area, only hides the window, and the operations go on.

### What the queue and its failed files say

`core::file_operations::page`, `failed` and `retries` decide this.

- **The progress is of what works now,** never of what is selected, so it does not change its meaning with a click. It is a table of three rows, each at its own place: All copies and moves (or All deletes), the operation at work and its current file. With several at work the second is the selected one that the open tab lists, otherwise the first there. Each text has a column of its own, on both tabs, and one without a value leaves its place empty: name, items, size, time, percent and bar. A copy that goes on keeps its place, so nothing below the progress moves until the last operation is cleared.
- **The third row names a file only when it is a long one,** which takes 3 seconds or more at the speed of now, and then shows its size, percent and bar. Of small files it shows only their folder, because their names change too fast to read and their bars never fill.
- **MB/s and IOPS stand large beside the progress, once, at every window size** (**Owner decision**, 2026-12-31). They are of everything that runs on the open tab, and the list has both for each operation. Deletes move no bytes, so there the place of MB/s stays empty. The page never shows items per second: next to IOPS it reads as a second answer to the same question. `CONTEXT.md` says what Speed and IOPS count.
- **The time left says only the time,** "7 min left". What it leaves out, because a drive does not answer, is in its tooltip, "Without \\nas, which doesn't answer", as is what the yellow piece of the bar waits for (**Owner decision**, 2026-12-31).
- **When the last operation ended, one row stays:** what all of them did, with "Finished", "Cancelled", or what is missing, "463 bytes not done". It goes on with the operations that it counted while the work went on, so no number jumps; at a start of Gozler it is of all that the tab lists. The bar stops where the work stopped, and never reads 100% while something was not done. An operation that ended before its total was known has no bar.
- **Work without a total says what it has done and that the total is not known,** "4.12 GB" and "Total unknown", or "1 total unknown" in the row of all, and Unknown stands in the list's column Left. It says so once the work has run 0.3 seconds, because a copy that has just started finds its total in a moment.
- **The title says how much of the work is in each state,** "2 running · 18 waiting", and once nothing goes on what it came to: "Finished", "Finished with failures" or "Cancelled". On Failures it counts them, "3 failed · 631 not copied". Without an operation it is "File operations".
- **There are always two tabs,** Copies and moves, and Deletes, in this order, so none moves under the mouse. An empty one says so in its list.
- **What ended stays in the list until the person clears it** (**Owner decision**, 2026-12-31: "Keep them"), also when it left nothing, so the person who comes back sees what was done (`file_operations::stays`). Clear on Failures takes only its files. A row goes at the press, although the queue can keep the operation for a moment (`Operation::removed`). A rename and a new folder leave at once, because the panel shows them. The next start of Gozler shows only those that still list files.
- **Cancel loses nothing that Continue can't bring back** (**Owner decision**, 2026-12-31). A cancelled copy, move, synchronization or delete keeps its row, "Cancelled 17%", and Continue goes on with the rest until Gozler closes (`Operation::can_continue`). So Cancel of one operation asks nothing.
- **Work of a moment changes nothing around it.** A retry or an operation that was not there as the page opened shows its drive cards and its progress from `core::work::BUSY` on, and a retry its row, with Pause and Cancel, from `SLOW` on (`Page::lasts`). Until then the title and the progress say what they said before.
- **Failures holds the files of every operation,** of a delete too. The link to it has a warning icon and says how many failed and are not done yet, so the number falls while a retry runs. When none failed it has the information icon and says how many were left alone, "634 not copied". It is not there while nothing is listed. The command is always there, and the page then says "Nothing failed."
- **Group by Reason, Folder or Operation** switches the groups, also with `Alt` and the letter of each, and Gozler keeps the choice while it runs, also when the page groups by Operation for the files of one. By reason, the files that failed stand first, and All failures leaves out those that a rule left alone. The page opens with every group closed on all of it, or on the operations that the person asked for: a click on Not done in the facts, and Show failures in a row's menu.
- **A failed file is listed at once,** also while its operation still runs (`Running::failures`), with its reason. No button takes it before the operation ended, and the line under the files says when Retry works.
- **Under the files stand the facts of the operation that left them,** of the selected files or else of all that show, and of several operations their names and the size of the files. For one file that a rule left alone they also show its size and date and those of the one at the destination. The window reads these in the background (`Sheet::unread`, `app::work::transfer`), and their places are empty until then.
- **What helps is a line of its own,** directly under the files, with the icon of their reason (`failed::Help`): "Retry shows which program uses it.", "Retry for 3. Replace or Keep both for 156." It is as wide as the page, so it shows whole in every language. For a link that the drive can't hold it names what to copy instead, "Copy V:\artifacts instead. Z: can't hold links.", and that path is a link that shows it in Commander, where `F5` copies it. The window reads the path in the background as it does the facts.
- **A link that the drive can't hold is not copied, and is no failure** (`file_operations::has_failed`). It is listed with its reason and counted as "2 not copied", without a warning icon, a notification or a red taskbar button, because no retry changes it and every file arrived. One folder of packages can hold hundreds of links, and their warning would hide the one file that did fail.
- **A column that repeats the groups does not show.** Grouped by reason, Reason shows only while files of more than one reason are in sight or a slow retry (`SLOW`) has one of them, and grouped by folder or by operation the same holds for Folder and Operation. While the column Reason does not show, the name says what a retry does, "report.txt (Retrying)". A column that came stays until the person chooses other files. The count beside the groups has no header and is as wide as its widest number.
- **It says item where an entry can be a folder,** as in All items and "Clear 3 items from the list?", and file only where it can't, as in Existing files.
- **No row is selected as the page opens,** so that no single press ends a copy that the person did not pick. The facts are then of the operation that matters most: the one that the last press paused, else one that runs, else one that waits, else one that was interrupted, else the first. Its row has a quiet mark. Only Pause, Resume and Continue act on it, because a wrong Pause loses nothing. Resume after a Pause goes on with what that press paused, and not with the copy that started meanwhile (`Change::Paused`). The others need a selected row.
- **Deletes have a tab of their own** (**Owner decision**, 2026-12-26), because a delete starts at once and waits for no disk, so it has no place in the queue's order. The one list shows the rows of the open tab, and every column has the same place on both (`page::columns`).
  - The columns are Operation, From, To, Status, Left, Speed, IOPS and Time left. A delete goes nowhere and moves no bytes, so it has no To and no Speed, and its Left counts items.
  - Run first and Edit are off, and their tooltips say why: "A delete starts at once." and "A delete has nothing to edit."
  - The names Copies and moves and Deletes carry the percent of their whole, "Deletes 39%", the same number as All copies and moves or All deletes, or the number of unfinished operations, "Deletes (2)", when no percent is known. Once all of them ended it is how many the list has. The number shows once the tab's work has run 0.3 seconds (`core::work::BUSY`) and its tooltip says what it counts. The tabs keep their width whatever the number.
  - The page opens on Copies and moves, unless only the other tab has work, or lists something. A click on the status bar's summary prefers the queue, and a click on the text of its Delete entry prefers the deletes (`Change::Open`). A warning that names a copy and a delete opens Copies and moves.
  - The selection is one set over both lists, and a click replaces all of it. The buttons, the facts and the keys act only on the selected rows that the open tab lists, so nothing stops an operation that the person does not see. Cancel all stops everything.
  - Pause works for a delete too.
- **A sum of sizes says what is missing in it.** Left of several selected operations and Done of a copy that left files add the known sizes and count the others: "10.0 GB, 1 size unknown".
- **A waiting row names the operations that hold its drives,** not the drives, because the person can act on an operation. One with the same name as the row's own is named with its kind, "Copy Music".
- **A waiting row says why it does not start** when no operation holds it: "Paused", "Being edited", or "Doesn't fit on F:" once the operations before it left too little room.
- **Replaces and Uses say what the dialog said** (see "What a copy costs"). The page takes them from the dialog, and asks the engine for a waiting operation that has none, such as one from an earlier start. They stay as they were when the operation starts.
- **Speed, IOPS and Time left are empty until they are measured.** Gozler keeps no speeds, so an earlier number would be invented.
- **Each fact of the selected operation has its own place,** the same for every operation, and one without a value leaves it empty: Operation, From, To and Waits for or Not done at the left, and Existing files, Replaces, Uses and Done at the right.
- **The selection never moves to another operation by itself,** because Cancel would then stop one that the person did not pick. When the selected operation ends while another works, nothing is selected. An ended operation whose files are tried again stays selected, and so does one that Continue can go on with.
- **Delete cancels what has not started and clears what ended.** It leaves alone what has started, also when that is selected with the others.
- **Clear asks when a list of files goes with the operation,** because nothing brings that back: "Clear Copy Music?". An operation that left no file goes without a question. Cancel asks from two operations on, and Cancel all always.
- **A cause is one group.** `Cause::of` groups Windows' error codes. A code that it does not name is a group of its own with Windows' text, so no failure is hidden or called something it is not. Files that a rule left alone because the destination is newer count as "newer at destination", the others that a rule left alone as kept, those that the dialog left out of a copy because they do not fit as not copied, and those that a move left at their source as not moved, not as failed.
- **A group is a range of the files.** The files stand in the order of the groups, so 100,000 files are held once. Groups and orders are built with the presentation, off the window's thread, and kept while the listed files stay the same. A folder that holds only another folder is joined with it.
- **When the files of the selected groups are done, nothing is selected,** so a second press does not act on all the others.
- **A press right after another group, tab or text to find waits for its files,** because the list still shows the ones before when it is long. A newer choice drops the press.
- **Retry, Replace and Keep both run listed files again,** on Failures, and Retry also on the queue for all that the selected operations list. `Request::can_retry` alone says which files a button takes, so a kind of operation that the engine learns to run again needs no change here. A button that takes none is off, and its tooltip says why: nothing is selected, a retry has the files already, they are too large for the drive, it can't hold links, they stayed because the destination had them, which Replace and Keep both are for, or a delete can't tell them from other items that got their names. For Replace and Keep both the destination did not already have them.
- **A file of a delete that Retry can't recognize says what to do instead.** This is so on a FAT stick, which has no file IDs, and for a delete that was refused before it started. The row gives the reason, and its tooltip adds "Retry can't tell whether this is still the same item. Delete it in its folder." and, when a program can hold it, to free it there with Unlock first.
- **Retry shows the administrator shield when Windows denied a file that it would take,** on Failures and on the queue, also while icons are hidden, and its tooltip says that Windows asks for permission. A press then runs those files as administrator (`Queue::retry_as_administrator`) and after them the others of the same operation as an ordinary retry. The files of each operation have a process of their own, so Windows asks once for each operation that has such files. There is no shield for a drive letter that stands for a share, because the server decides there, in a window that already runs as administrator, for a standard user, and before Windows 10 22H2, where the process refuses to work. Retry is then an ordinary one. The thread that owns the queue asks Windows which letters are shares, once each time a list changes (`LocalDrives`), so no press and no row waits for the answer.
- **While Windows' question is open the row and the status bar say "Waiting for permission",** and other copies go on. Cancel ends the retry, but the question stays until the person answers it, and then changes nothing. After a No the row and the footer say how many files were not tried, and the files stay listed as they were.
- **A file that an unfinished retry has says "Retrying", "Replacing" or "Keeping both"** in its row once the retry takes `core::work::SLOW`, and no button, tooltip, question or Unlock counts it then. The queue leaves it out from the start, and a shorter retry changes only the list, so no button turns off for a moment. A file of an interrupted retry says "Interrupted", and the page then opens on the queue, where Continue and Dismiss are. `retries::Busy` finds these files by path, as the engine compares paths, once for each change and off the window's thread. The rows change in place.
- **Replace asks first,** and says how many of the files at the destination are newer. Retry asks "Permanently delete 2 files?" when it would delete files and the files in sight include one that it does not delete. It does not ask when every file in sight is one to delete, because the person confirmed that delete before. On the queue it then turns to the files instead, because the person sees there what would be deleted.
- **Every button that is off says why in its tooltip.** Windows gives a disabled control no mouse, so the tooltip is of a place of the page behind it (`Controls::offs`).
- **The row of buttons is one stop of the `Tab` key,** at the first that is on and never first at Cancel all, and the arrow keys go through it. A row's menu has Files at once for each drive of its operation, because only the mouse reaches the drive cards.
- **A press does nothing while the one before it is not in the queue yet,** so a double-click asks once. When the search for the programs that hold the files is slow, the title says so, because the page covers the status bar.
- **An operation's row shows its retry,** "Retrying 38%", and so do the progress and the status bar, which name what the retry has, "Retrying report.txt" or "Retrying 3 items", and not the whole copy. Pause, Resume, Cancel, Continue and Dismiss act on the retries of the row, and Clear on the files that no unfinished retry has. When the retry ends, the row and the footer say what it came to, "191 done, 13 failed again", and after a Cancel also how many were not tried. Several retries of one press count together. That stays until the next retry starts or the page opens again, because beside the files of a later copy it would read as the result of that copy. Its failures are told as those of an operation are.

### The drive cards

One card for each physical drive and server that the queue has work for says how busy it is, so the person knows whether a slow copy can go faster. `core::drives` decides what is read and what a card says, `core::file_operations::devices` what the operations need of each drive, and `app::work::drives` reads the disks.

- **A card says** the kind of drive with its number and its letters, "SSD 1 C: G:", then the MB/s and the IOPS, each with its share of the most that this drive ever did, "46% of peak". The words "of peak" go when the cards get narrow. The number counts the drives of one kind. Numbers, units and shares stand in columns of a fixed width. The badge shows the kind of drive, and goes when a card has no room for it or while icons are hidden. The tooltip adds the model, whether the drive can go faster, "Reading. It can do more." or "Writing at its limit, with many small files", and in one column Now, Peak, Files at once and Used by.
- **Drives in use come first,** then those that something waits for, each group by letter. A drive that became idle keeps its card and its place until the page opens again, so nothing jumps. Without an operation there are no cards.
- **The cards have one width,** at most 212 px, from the left, because a wide card pulls a name and its numbers apart. They get narrower down to 138 px. When they do not all fit, the last place says how many more there are, and its tooltip which. Every window size shows both numbers (**Owner decision**, 2026-12-31): a small window only gets less space around them.
- **A click or a right-click on a card opens its menu,** Files at once: the numbers 1 to 32 with a dot on the one in use, and Detect, which is off while the number is being detected. The menu opens below the card, so its speed stays in sight, and it opens for no drive that only a delete uses. The default of a drive that says what it is is marked "(default)", as Windows marks a recommended display scale, so the person finds the way back; a share and an unknown disk have none. The tooltip says the number, and whether it was detected or is being detected. "The Windows engine" says what the number does.
- **The arrow says what the queue does there:** up is read, down is written, both is a copy within the drive. A delete has no arrow, because it moves no data.
- **The arrow and the higher share have one colour** (**Owner decision**, 2026-12-22, the exception to "only the icon has a status colour"): green for a drive that is full at a good speed, red for one that is full with operations below half of its best MB/s, as with small files, and gray for one with room left. Yellow, a warning icon and "No answer" are only for a drive that does not answer. The higher share is bold too, so colour is never the only sign. The colours are in `win::gdi::drive_color`, for light and dark; in high contrast all are the text's colour.
- **Full** means that a drive with a seek penalty was idle for less than 10% of the second. Small files keep a hard disk busy far below its best second, and a share alone would call that room left. Any other drive must also reach 90% of its peak, because one stream can keep an SSD busy without filling it. It stays full until it is idle for 20% or falls below 80%, so its colour does not flicker.
- **The numbers of a disk** come from `IOCTL_DISK_PERFORMANCE`, which needs no administrator rights and counts what every program does. Each disk is read once a second by a call of its own, off the window's thread, only while the page is open and an operation uses the disk, so one that hangs holds up only its own card. A server, and a volume whose disks cannot be read, shows Gozler's own speed and no IOPS. It stays gray, because nothing says how long it was idle.
- **The peak** is the most that a drive did in one second in which it was idle for less than 10%, because a slower second does not show what it can do. The best MB/s counts only from a second whose operations were 128 KB or larger on average. The peak of a server is the most that Gozler copied. A number without a peak shows no share. `ui.json` keeps the peaks by the disk's serial number, or the server's name; a drive without a serial number keeps its peak while the window runs.
- **Gozler draws the arrows itself** (**Owner decision**, 2026-12-22), because the thin arrows of the icon font lose their colour. `win::drive_arrow` draws each once for its shape, size and colour into a picture that a static control shows, and frees the pictures when the colours or the DPI change and with the page. Everything else on a card is a static control, updated in place.
- **The cards have round corners** (**Owner decision**, 2026-12-31), as Windows 11 rounds its buttons, and so has whatever else Gozler paints itself (see "Look"). A static control has no setting for them, so `win::drive_ground` works out one picture of the ground and its frame for the size of the cards, and the control shows it.

### Copy policy and recovery

The metadata comparison selects files; it does not verify their contents.
A skipped move retains its source. Equal metadata never permits deleting a
source the operation did not transfer. Self-copy numbering and no-follow
link checks precede policy handling. Two selected entries never overwrite
one another; replacement policies number the second, including when pairs
run concurrently. Ordinary copies keep destination-only files.

Recovery checks completed and unfinished files before new conflicts.
Continue retains an explicit saved policy. Legacy Replace stays
unconditional, Skip and Keep both retain their meaning, and a missing
legacy choice uses Update changed files afterward. Recovery retains its
existing timestamp tolerances. First-run selection compares the last-write
timestamps after `conflicts::time_there`: a destination file of the same size
whose time is the source's as a coarser file system rounds it counts as
having the source's time. So does a time exactly one hour before or after it,
when only one end is a FAT or FAT32 drive (`TargetVolume::hour_apart`): such a
drive keeps local time, so Windows reads each of its times an hour off after a
daylight saving change, and each run would copy every file again. A file of
the same size that was changed exactly one hour apart then counts as
unchanged. exFAT keeps the offset beside each time and does not get this.
Prepare reads the file system once for each volume (`Volume::local_time`)
and asks no share, so a FAT drive that a server shares does not get it
either.

### Synchronize folders

The Copy to folder dialog also offers Mirror and Sync at the left of its
button row, with Copy and Cancel at the right. Copy remains the default;
F5 still opens Copy. These extra actions require one selected folder and
apply immediately, without opening the comparison dialog. They follow Copy's
destination rules: a folder destination receives the selected folder under
its own name; a new typed name renames that destination root. Sync keeps
extra files. Mirror permanently deletes extras only inside that root, never
its siblings. The Copy policy does not change the synchronization rule. Move
offers neither extra action.

Before a destination that is missing is created, prepare checks that it does not
stand in the source. For one that is there it reads the folders for the
comparison and for the copy at the same time, and both refuse the same, because
on a share each read is a round trip ([measured](BENCHMARKS.md#subfolders-in-turn-on-a-nas)).
Prepare asks gozlerd only about folders on local volumes
(`Identity::is_local`), because gozlerd indexes no share and its answer would
hold up the start.

Nobody reviews these two (`prepare::Update`). The thread that runs one first
asks the index for both trees, and when each begins to arrive within 50 ms
(`totals::PATIENCE`), it compares them alone and goes on with the
synchronization itself, whose copy reads only the folders with work. Otherwise
the copy starts at once: one walk lists each folder on both sides and copies
what differs there, as the copy with Update changed files does. That copy
writes the source folder under the destination's name in the folder above it.
The destination is the root of a drive or a share only when a synchronization
of the Synchronize dialog runs again, because Sync and Mirror of the Copy dialog
put the folder under a name. A root stands in no folder, so there the source
folder gets no name and its entries go into the root itself
(`Source::is_unnamed`). The walk also
notes whether a destination folder held an entry that its source folder lacks.
Only then does Mirror compare the trees, after the copy, and delete the extras
with the checks below. It compares what the walk listed (`Roots::give`): each
source folder that merged into one that was there, and each destination folder
that the copy merged into and wrote no entry into. So a Mirror lists none of
these folders a second time to find its extras. The comparison reads from the
disk only the root folders, the folders that the copy wrote into or made, and
those that the walk did not give, such as an extra folder.
With the older listing of a folder that the copy wrote into, the comparison
would take each written entry for one that is still to copy, and the check
before the delete would look for each of them, which is a round trip for each
file on a share (`Walk::outdate`). A walk's listing can be as old as the
copy is long, so the delete relies on its check of each extra, as it does after
the index gave the trees: an extra whose name the source has by then stays. A
file that the person moves to another source folder during the copy can be
missed on both walks. Its old copy is then deleted as an extra, and the next
Mirror copies it to its new place, as with `robocopy /mir`. A Mirror whose comparison the person sees
lists both trees again, to show them as they are after the copy. A second
listing of both trees made a Mirror to a NAS take 0.90 to 1.27 s where robocopy
took 0.73 to 1.43 s ([measured](BENCHMARKS.md#subfolders-in-turn-on-a-nas)).
When
the source folder is empty, as where a drive was mounted, a Mirror waits until
the person has seen what it would delete. When the source turns out empty only
after the copy, Mirror deletes nothing and ends as changed. Of names in one
source folder that differ only in case, the walk takes the first of the listing
and lists the others as failed.

A file and a folder of one name conflict. They stay as they are and are listed,
and everything else is synchronized. Mirror then keeps all extras, because one
can be the only copy of what was not copied, and some stand in the folder that
conflicts.

File > Synchronize folders opens a native dialog in either mode. Source and
Destination are explicit folder roots. Commander mode fills them from its actual
folder panels, from active to other; Search selections never stand in for a
folder tree. Changes go one way, from Source to Destination. Delete extra
files (Mirror) starts unchecked. Browse uses the standard Windows folder picker.
A folder that the dialog opened with or that Browse gave is used as it is,
because a real folder's name can end in a dot. Any other text follows "Names the
person types", and a relative path is in the active panel's folder; a name that
Windows refuses shows its reason below the list, and nothing is compared.

Compare reads both complete trees under device admission. It reads them at the
same time, each on a thread of its own, and one after the other only when both
are on one hard disk, which would seek between them. An error of one also ends
the reading of the other. On volumes that Gozler indexes, the comparison first
asks the service for both trees ("Listing a tree"), and its one thread is enough
when each begins to arrive within 50 ms (`Roots::ask`). Otherwise the service is
asked while the reading of the disk already runs, and a folder that it gave in
time is not listed on the disk.
Until it has answered, for at most half a second, only one thread reads the
disk, and more start only for folders that the disk has to give
(`sync::windows::enumerate`). A drive that seeks, or may, is read by one thread,
and any other local drive by one for each processor. A share is read by 16, its
number of files at once, because a round trip to a server needs no processor.
On a PC whose processor is busy, a new thread
waited 50 ms for its turn (2026-12-26), longer than a small tree takes, and the
end of the work waits for every thread. On such a PC, Synchronize of 1,600
unchanged files took 0.70 to 2.01 seconds, and 0.17 to 0.45 at a higher
priority, where its threads do not wait (2026-12-27). Gozler does not raise the
priority, because a copy would then take the processor from the window and other
programs. The service there took 9 ms to 1 second to begin a tree, and once
gave none in 5 seconds, so Gozler does not wait longer for it. The copy and the
delete start their threads the same way, one for each item that none is free to take
(`Pool::wants_worker`). A thread does not end with its work: it waits 60 seconds
for the next job, and four wait without end (`gozler_winfs::threads`), because
on that PC a thread that waits began its job after 0.03 ms and a new one after
36 to 161 ms ([measured](BENCHMARKS.md#a-new-thread-on-a-busy-pc)). The service
keeps the threads that answer requests the same way (`server::BLOCKING_KEPT`);
by default they end after 10 seconds without a request.
Each side decides for itself, so a network drive is read on the disk while the
local side comes from the index. Everything that follows the comparison looks
at the disk alone: the copy lists each folder again that has work, and Mirror
checks each extra before it deletes it. Compare's virtual Action/Path list shows additions,
replacements, unchanged entries, conflicts, and destination-only entries to
keep or delete.
It starts sorted by path. A click on Action groups the rows by action, each
group by path, so every Delete stands together, and a second click on a header
reverses the order. The engine works both orders out with the comparison, so a
click never waits.
Comparison releases its devices while the person reviews it. Synchronize
stays disabled until comparison is complete.
Editing either root or Mirror invalidates the preview; Cancel closes it and
cancels that comparison. Synchronize commits the retained intent on the same
operation id, reacquires its devices, and shows on the File operations page.
Compare again keeps the shown rows, summary and Synchronize's state until
the new rows arrive, and the summary says "Comparing…" only once the
comparison has run 0.3 seconds (`core::work::BUSY`), so a quick one shows
only its result. Compare again while a comparison runs keeps that
comparison's start, so "Comparing…" and a disabled OK that show stay. While
a comparison or a commit runs, Synchronize does nothing, and while a commit
runs the roots, Mirror, Browse… and Compare do nothing and keep showing what
it commits: a path box puts a typed change back before it draws it
(`EN_UPDATE`), with the caret and the selection where they were, and Mirror is a
plain check box that changes only when the window accepts the click. They
are disabled only once the commit has run 3 seconds (`core::work::SLOW`), so
a quick one never dims them.

Synchronization uses Update changed files and includes empty folders. A link
is compared, copied and deleted as a link and never entered. Only a chosen
folder that is itself a link is entered, by the comparison and by the copy
(`prepare::behind_link`). On a FAT or exFAT
destination a file of the same size is unchanged when its time is the source's
as the drive rounds it (`conflicts::time_there`, which every copy and move uses
too), and with a FAT or FAT32 drive at one end also when it is exactly one
hour apart; the comparison and the run use the same rule. A folder that Windows
cannot list is shown as "No access", which the comparison's summary counts when
there is one, and listed as failed, and all others are synchronized. When it is
at the source, Mirror deletes nothing at all, and the result lists that
(`Reason::ExtrasKept`): any extra can be what the folder
holds now, under its old name. Folders that are hidden and system folders at once, such as
`System Volume Information`, are Windows' own and do not stop Mirror.

A source folder that tells capitals apart, as Linux programs make it, can hold
`README.txt` and `Readme.txt`, and the destination has one place for both. The
name that the destination already has gets it, and otherwise the first one
listed. The comparison shows that name as "No access", the copy leaves the
other one out, a folder with all that is in it, and the result lists it as
failed at every run (`Review::unplaced`), so the person can rename it. Mirror
then deletes nothing, and the result lists that too. The other one gets no number in its name, as a copy
would give it: each run would add one more file, and an edited file could not
be told from the person's own `Readme (2).txt`. The comparison
ends only when a root went away. An extra that changes after its folder was
listed stays, and the result lists it.

Mirror and Sync of the Copy to folder dialog start without a look at the
comparison. When the source is empty, Mirror would delete everything there, and
the folder where a drive was mounted is empty while the drive is away. The
operation then waits at its comparison. Continue on the File operations page
opens that comparison in the Synchronize dialog, where the person starts it.

The copy reads only the folders in which the comparison found something to
copy (`idle` in `sync/windows.rs`): an entry to add or replace, or one that
cannot be read. It lists those folders again, as any copy does, so it also
copies a file that changed in them after the comparison. A copy of the other
folders would read both trees a second time only to pass every entry, so the
copy leaves each of them out, and each entry directly in the source folder that
holds nothing to copy. When nothing is left, it does not run. A file that
changes in such a folder after the comparison is copied by the next
synchronization.

Synchronization keeps destination-only entries by default. Mirror permanently
deletes only approved extras, and only when every entry of the source stands
at the destination. The comparison itself saw the unchanged ones there, so
`Review::verify_output` looks only for those that the copy had to write: from a
new listing of their folders, and through relative no-follow opens for what the
listing does not show as expected. So when the copy had nothing to write,
Mirror reads the destination once, as Robocopy does. A file that is missing
there can be an extra's data under a new name, and the extra is then its only
copy there; so when a file is missing, every extra stays and the result lists that (`Reason::ExtrasKept`). A file that
changed after the comparison, such as a log, or that is locked, stands there as
an older version and stops no deletion. An entry of another kind in the place
of a required one stops them all. Each candidate is then
checked again for source absence and unchanged kind, size and last-write time
on the handle being deleted. One request answers for the kind, the size and the
time (`Entry::stat_attributes`). Its identity is not checked: size and
last-write time are what the comparison itself calls an unchanged file by, the
identity costs several requests for each extra, and rsync and Robocopy delete
an extra by its name alone. The change time is no substitute, because deleting
one hard link of a file moves it for the others. Extra folders go only
when their approved descendants are gone and they are empty, so newly arrived
children survive. Both chosen root bindings are checked before verification
and once before the extras of each depth are deleted, which is enough because
each delete goes through the handle of the destination root. A thread opens a folder
once, at the source and at the destination, and opens each extra in it, as a
delete opens the entries of a folder (D1). So an extra costs no round trip for
the folders on the way to it, and a folder with many extras is divided among
the threads (`pieces`). These checks are point-in-time observations, not a
filesystem snapshot. Copy output uses the existing path-based executors and
does not lock intermediate names against replacement.

Overall synchronization progress counts processed entries across updates and
Mirror cleanup; copying every byte cannot complete the meter while deletions
remain. The current copy retains its independent byte meter. Mirror shows the
current deletion path without a byte meter. The operation's Cancel, Pause and
Run now use the same admission rules as Copy and Move; Cancel all includes it.
Recovery saves the roots, Mirror, and whether the person started the
synchronization, never what it would delete. After a drive went away or a
crash, one that the person started copies on (`prepare::Update::asks`): the copy
finds what is left as it goes, and it can harm nothing that they did not
approve. Mirror then compares the folders and waits for the person before it
deletes, because they approved the deletes for the folders as they were. One
that was only being compared opens a fresh comparison at Continue and requires
Synchronize (`Operation::asks`).

### The person never waits for the disk

These rules come from TinyTorrent2's removal redesign (SynoSoftware/TinyTorrent2#540, its `docs/plans/14-removed-torrents-plan.md`), where a removed item kept in the list with a flag made 44 readers remember to skip it, and one forgot.

- **A command replies when the person's choice is recorded.** The disk work runs on worker threads, and transfer progress shows in the status bar and on the File operations page. Listing a slow folder, such as a network share, also runs off the window's thread; the panel says "Reading…" until it arrives.
- **Prepare runs off the window's thread too.** The File operations page shows "Preparing…", and submission follows when prepare is done. Prepare's thread first works out the folder that holds the operation's sources, which the window names as From and in the operation's row (`SourcesFolder`), because reading every source on the window's thread took 56 to 96 ms for 100,000 sources, three to six frames; the queue does the same on a thread of its own for each interrupted operation when it opens. Until then the row names how many sources there are, such as "Copy 4,210 items → D:\Backup".
- **An entry that a delete or a move takes leaves the folder panels and shows struck through in the search lists at once,** before the disk work ends. A row never carries a "being deleted" flag.
- **A folder panel's rows** are the folder listing minus the sources of the deletes and moves that prepare, wait or run, and of those that ended until the panel has read its folder again (the engine's taken entries). When an operation ends whose destination is the panel's folder or a path in it, such as a new name or a created folder, or a delete or a move whose source is in the panel's folder, is that folder or holds it, the panel reads its folder once more, because the change notifications and the operation's end arrive in no fixed order, and a folder that cannot be watched gets none. The first complete listing that the panel started after the end, of this folder or of another one the person went to, releases the operation: it takes nothing more from the panel. So an entry that a delete could not remove, a cancelled move's leftovers and a file copied back to a path it was moved from all show, and a deleted row never shows again for a moment. A moment counter orders the ends and the starts of the readings. An entry that a delete or a move hides loses its selection, so a delete that fails does not select the entry again later.
- **Each search list keeps the ended operations it shows struck through,** and releases them on its own next search, or when a search panel leaves its search and drops its rows. So one list's new search never makes another list's struck-through rows show deleted files as present again. Search's list and each search panel are separate lists. The queue lets go of an ended operation when no list keeps it.
- **A search list shows a taken row struck through, in gray,** with the text and icon it had, so the person sees what the delete or move took, and the selection leaves taken rows out. The list keeps gozlerd's count and positions, because gozlerd renumbers its results when its journal tail applies the delete, and a list that removed rows itself would then map positions to the wrong files. The struck-through rows go when the person searches again, or when their chunk is fetched again after gozlerd has applied the delete.
- **A rename uses Move's transfer presentation.** New folder remains outside the transfer list; the panel shows the change when the disk has it.

### Device admission

The engine's Queue admits each copy, move or synchronization transfer between one source
volume and one destination volume. It grants all of the devices that the
transfer holds together or none. A transfer holds the physical devices of both
volumes, except an SSD that copies with a slower drive (`waits::Plan::copy`):
the slower drive sets the speed, and the SSD has room for other work. So a copy
from an SSD to a USB stick runs beside a copy between two SSDs, and one SSD
fills two USB sticks at once. A hard disk is always held, because a second
stream makes it seek. An external SSD that takes several commands at a time
counts as an SSD. Partitions on one disk share a device;
spanned volumes may need several. A virtual disk that is a file, such as a Dev
Drive in a VHDX, counts as the disks that hold the file, and their class
decides its copy plan. It counts as a disk of its own when the file is on a
share or Windows does not name the volume that holds it. Network shares use
their server identity, and unreadable device information falls back to a
separate volume identity.
The copy plan and workers are chosen for each volume pair. All pairs in one
operation share destination name ownership, including nested merged folders.

One transfer at a time holds a device, and no setting changes that. Two at
once make a hard disk seek between their files. On one SSD they
[ended 15 % sooner](BENCHMARKS.md#ssd-overlap-small-files-beside-one-large-file)
in one mixture, but the small files were ready later.
Ready work is scanned in queue order, and blocked work reserves no device,
so a later independent transfer can start. A retry and Run now make the only
exceptions, as said below. Ordinary Delete, New folder, a rename and a move within one
volume start independently of transfer slots, because a rename moves no data.
When a move also takes entries from another volume, its renames are a part of
their own, which starts at once and does not wait for the copies. It needs no
room, so the copies still decide which entries have room when they start
(`prepare::Room`).

**Operations that use the same files do not overlap** (`waits::Paths`). A copy,
a move or a synchronization that has not started waits for an earlier one when
one of the two changes files that the other uses. Without this rule, a copy
from an SSD to a USB stick starts while an earlier copy still fills its source
folder, copies what is there, and ends complete with files missing. Two that
only read the same files run at the same time. Only the entries that use those
files wait: prepare puts them in a part of their own for each set of operations
that they wait for (`Transfer::split`), and the others start. The rule is asked
again for each part at each scheduling, because Run first, Edit and a retry
change who goes first. An operation that enters the queue later is compared with
whole parts, so a part of it can wait as a whole. An earlier operation that is
paused, or whose drive does not answer, holds up nobody, and what the person
puts first with Run first waits for none. Nor does a retry, which goes first
on its drives for the few files the person pressed it for. An entry that gets a number, such as
a duplicate in its own folder, has no name before the run, so all of its
folder counts. The Copy dialog names the operation that it would wait for. The Queue infers nothing for a
delete or a rename: the person who starts one during a copy means it now.

Pause stops dispatch and releases each transfer's grants only after its
backend is quiet. Resume requests fresh admission. A transfer that had started
gets its disks back at Resume, and at Continue after a cancel: the transfers
behind it in the run order make room, as for Run now, and go on after it
(`Operations::put_back`). It overtakes nothing that stands before it. Run now yields only
conflicting transfers and returns them automatically after the priority work
ends; a manual Pause remains paused. Nested priority changes retain their
return order. The last press wins: an operation that Run now puts first makes
room for none that was first before it, so no two wait for each other. While
the transfers that have its disks make room, the one that is first keeps all
its disks from the work after it (`Grants::yields`): a later copy that fits
beside one of them would otherwise start in its place. One
that is first but paused, or that needs a disk that does not answer or that a
transfer has which makes no room for it, holds up nobody until it can go on. Cancelled workers clean up at once, without waiting
for their devices, because the cleanup only deletes. Never-started work is
discarded without a worker. Cancellation and completion remain scoped to the
whole operation.

**A retry goes first on its drives** (`waits::Grants`), because the person
pressed it for a few files and a copy of hours would make them wait for it.

- Every copy or move that shares a disk with the retry stops at the gate that
  Run first uses. The retry starts once they are quiet.
- A stopped transfer keeps all its disks from the copies after it, so a retry
  of one file costs no copy its turn. When the retry ends, it goes on before
  all other waiting work. One that the person pauses or cancels meanwhile
  keeps nothing.
- An operation that the person puts first during a retry does not stop the
  retry. It keeps its disks from others in the same way and goes next, before
  the transfers that the retry stopped.
- Retries run in the order of the presses, not in the order in which their
  prepare ended.
- A retry that cannot start or go on stops no copy: a paused one, one that
  waits for an earlier retry, and one that needs a disk that does not answer.
  Resume stops the copies that started meanwhile.
- Each scheduling works out anew who makes room for a retry. The one mark that
  stays is `Part::displaced`, by which a stopped transfer goes on first.
- The room of a retry is the free space without what earlier retries and the
  operations that started before it will still write. What waits behind it
  takes none of it.

**A location that does not answer holds up only what needs it.** Total
Commander hangs when a network drive goes offline during a copy; the owner
requires that Gozler never does.

- **A transfer that stands still gives back the devices that others can use.**
  Each engine thread counts a beat for each block, chunk and entry. After 3
  seconds without one (`waits::STILL`) the queue opens the root of each volume
  of the transfer, on a thread for each, because that open can hang too. The
  transfer keeps the devices of the volumes that do not open, so the next copy
  from that share waits instead of hanging as well, and gives back the others.
  An SSD that the transfer did not hold, and that does not open, is held from
  then on. While every root opens it keeps its turn, because a USB stick that
  writes its cache stalls for seconds; after 15 seconds (`waits::STUCK`) it
  gives back every device that answers, because a bad sector or a cached root
  can hide what hangs. When its call returns, the transfer stops at the gate
  that Run now uses, and asks for its devices again.
- **A transfer whose location went away waits for it.** An error that can mean
  this, "not found" included, makes the engine open the roots of every volume
  that it uses, held or not (`location::Reach`). When one does not open, no
  file is listed as failed or counted as gone, and the operation ends its run
  and waits (`queue::Phase::Away`) without a device. The queue opens the roots
  again at once, after 0.25 and 0.75 seconds, and then after an eighth of the
  time away each try, at least every second and at most every 30 seconds, so
  the wait after the location is back is short against the break. The window
  names the location, in the row and on the drive's card, only when these
  first tries found it closed, or when a try has not returned for 3 seconds,
  because a text that shows for a moment is a flash. It goes on naming a
  location that it named while the run stood still. When one of them opens, the operation runs again as Continue does. Each is tried on a thread of its own, because one can hang while another is back. The run leaves aside the entries on a location that is still closed (`prepare::Aside`), and then waits for that one. When every root opens, the file itself failed and is listed. A
  synchronization
  compares again and waits for approval, because the approval to delete was for
  the folders as they were. The operation keeps its place in the queue, and a
  cancel before its next run lists what failed until then
  (`queue::Earlier`).
- **A drive that does not answer from the start waits in the same way.**
  Prepare reads the selected entries of each drive on a thread of its own
  (`receive::read_volumes`). When one drive is read and another has stood still
  for 3 seconds, a copy or a move starts without the entries of that one and
  comes back to them. A delete reads them itself while it deletes the others,
  because running it again would delete what the person made at those paths
  since. A destination that does not answer still holds up the operation.
- **At Exit** such an operation stays saved and is Interrupted at the next start.

### Interrupted operations

A crash, a power loss or a forced exit does not mean the person changed their mind, but the person must know what happened.

- **The engine saves each running operation** before it changes a file. The window gives it the file `%LOCALAPPDATA%\Gozler\operations.json`, or the same name in the `--data-dir` folder.
- **A power cut does not empty the saved file.** No write of it waits for the disk, because a flush would hold up the start and the end of every operation (owner decision of 2026-12-26). Each write instead keeps the file that it replaces as `operations.json.bak`, with one more rename. When `operations.json` is missing or no JSON at the next start, the one before it is read. That one can name an operation that has ended since, which Continue finds done.
- **At the next start,** saved transfers are available as Interrupted on the File operations page, with Continue and Dismiss; startup never opens the page automatically.
- **The files that an operation did not finish survive Exit.** An operation that ended and still lists entries is loaded with them at the next start, and the status bar shows its report again until the person clears it. It does not count as one that just ended: no dialog opens, and no clipboard or drop source hears of it (`Operation::restored`).
- **A copy or move to a new name is saved without `destination`,** under `named`, so v0.4.0, which knows no new name and needs `destination`, leaves it out instead of continuing it under the entry's old name, which Replace would overwrite.
- **A batch rename never leaves a temporary name.** Continue finishes the batch; Dismiss gives each entry that holds a temporary name its old name back, because the person never chose that name (see "Batch rename").
- **Waiting operations are not saved:** they have changed no file, and the Exit question says they will not run.
- **Another window offers no file operations.** When "Allow only one window at a time" is off, a second window shows Delete, Cut, Paste, Copy to folder…, Move to folder…, Multi-Rename… and New folder… disabled and accepts no drop, as it shows no tray icon, because the first window's queue owns the saved file (one queue for each user session).

### Unlock

A program that has a file open keeps it from being deleted or moved, and Windows does not say which one. Unlock… (`Ctrl+Shift+U`, in both modes) shows who uses the selection and what the selected folders hold. The same dialog opens when Retry on the File operations page runs a file again that a program can hold: a sharing or lock violation or a mapped file, and for an operation that removes the file also "Access is denied". When no program holds one, the files are tried again at once. No operation opens it by itself, because its files wait on the page.

**Owner decision: one press.** The owner chose this from three working prototypes. Each program has a proposal, "What happens", and one press of Retry or Unlock does all of them, and Retry then tries the files again. The others asked the person to work through the programs one at a time, or began with the items; both need a decision for each program, while most people only want the operation to go on. Unlock from the shortcut frees the items and never deletes.

- **Two lists.** The upper one shows the programs, with a check box for each; the lower one what the selected program uses. Clearing an item leaves it where it is. The lists are as high as their rows need when the dialog opens, and nothing moves after that.
- **The gentlest way that works comes first.** A program loses its handle and keeps running. One with a window that can write the item closes instead, so it asks to save, except when Retry only deletes files, because the delete removes what it would save. A service stops. A program that runs from the item, or has it loaded, must close or, without a window, end. File Explorer never closes: its process also draws the taskbar, so closing its windows does not end it and frees no library. It restarts instead, after a question, and `end_program` ends it with an exit code after which Windows starts it again. Change offers the other ways. The main button is the default only when no work can be lost, and ending a program that has a window asks first.
- **The shortcut ticks only what keeps running,** because the person asked who uses the items, not to close anything. Retry ticks everything.
- **Retry starts at the press with the files that no program can hold** (`retries::Press`), because they need no answer. The dialog is only about the others, and tries them once their programs let go. A file that a program still uses, because it is not ticked, is not tried and stays on the list. A program that did not let go keeps the dialog open and says why. Cancel leaves the files of the dialog on the list. The dialog lists a file once, and the line above its buttons counts it for each operation that tries it again.
- **A program that would change nothing stays alone:** when each of its items stays in use by another program, it is left as it is, and the row names the other one.
- **What Unlock cannot free, it says:** a disk image that Windows has mounted, what another PC has open, and a process that Windows needs, because Windows stops with a blue screen when that process ends. A file that this window has open, for a transfer or a view, gets a row that says so, because only the person can finish that.
- **Rows stay.** A program that lets go, also by itself, stays in the list with what happened to it. Every second the dialog checks the items it shows.
- **A program that the person keeps open stops the press.** A program with a question comes to the front, and the press waits for the answer without a limit. Cancel in that question, or No to Windows' permission prompt, leaves the rest as it is. Cancel or Close in the dialog ends that wait; any other step at work runs to its end.

**How the holders are found.** The window asks the service (`Request::Holders`), because Windows does not let the window read the handles of a program that runs as administrator. On the owner's PC 158 of 449 programs refused the window, and they held 24% of the open files. `gozler_winfs::open_handles` reads the handle table of Windows and keeps the files and folders whose NT path is an item or lies below one. `mapped_files` finds the programs and libraries that run from there. The service does this only when a window asks, one request at a time and for at most 8 seconds, so it costs nothing while nobody uses Unlock. It only looks: the window frees the items, with the person's own permission.

- **The window looks itself when the service cannot answer:** the service is stopped, out of date or fails, or an item is on a network share, which the service does not open. It uses the same two functions, and sees only the programs that the person's own permissions reach.
- **Windows protects some programs also from the service,** such as antivirus and parts of Windows. So Windows is also asked who uses each item itself (`Entry::users`), for up to 32 items, which covers every program. That answer has no handles. A press then looks for them by the file's identity and not only by its path (`handles_to`), because a program can have opened the file by another hard link. What a protected program has open inside a folder stays unknown, and so does a program that uses a file of the folder by a link outside it.
- **A line says what could not be checked, and why** (`core::unlock::Unchecked`): the items that did not open, with Windows' reason; the number of programs with the reason, such as "Windows protects 9 programs, so the service can't check what they use."; or that Windows did not list every open file in time. The message that no program was found shows every such line, and then says "Found no program" and not "No program is using". The dialog has room for one line under the programs, and what Windows always protects comes last. The programs and the time are left out when Windows answered for every item itself and none is a folder, because nothing can be missing then.
- **A search that can see less than an earlier one takes no row away.** When the service stops while the dialog is open, a program that the new search does not show can still hold its items. Its row stays until the check of every second finds it free.
- **A request stays below 64 KiB,** what the pipe holds, so sending it never waits. For a selection whose paths are longer, the window sends the folder that holds them all and drops the other files from the answer.
- **The reply carries NT paths in UTF-16,** each file once with the ids of its users. It is not a results page: a file in use is rare, and a page's folders would need the index, which does not know every file.
- **A busy handle is named through a second open of its file.** Windows makes a question about a handle wait for the call that its program runs on it, which can take for ever, as with a program that waits for a folder to change. A second open has no such call. It costs about four times the question, so a search uses it only for a handle that Windows does not signal as idle. Unlocking and the check of every second always use it, so they never wait.
- **A handle whose name still does not come within 250 ms is left out.** Windows gives no way to end that call, so one thread stays behind for the handle until the call returns, and later searches leave the handle out meanwhile. At 32 such threads a search ends early and says so, because any program can make its handles wait.

**How they are freed.** `app::work::unlock` does one program at a time, away from the window's thread. A handle is closed inside its program (`DUPLICATE_CLOSE_SOURCE`), after its path is read again, because the program can have closed it and given its number to another file. A process counts as the same one only with the same ID and program path.

**Administrator permission.** Programs that need it are done first, by one copy of the window (`gozler-ui.exe --unlock-as-administrator <file>`), so Windows asks once and No leaves everything as it was. The file in the temporary folder holds the orders, and its presence is the permission to go on: Cancel deletes it, and the copy then waits for no program any longer and starts no further one. The copy enables `SeDebugPrivilege`, without which even an administrator may not open a program that runs as Local System or as another person. A service needs this copy when its own permissions refuse to stop it, also when its process belongs to the person. The copy gives back one exit code for all its programs, so after a failure the dialog of the Unlock command searches again to show what is left. Retry's main button shows the shield also when Windows denied some of its files. Windows then asks a second time, after the programs let go, because the files run in another process.

**Finishing.** Retry hands the files to the queue once the dialog closed (`Queue::retry`).

### What a stopped operation leaves

The person must always know where each file is. "What a stopped operation leaves on disk", under "The copy, move and delete engine", says what each stopped operation leaves on disk. The window adds two things: a crash also leaves the operation saved as Interrupted, and the File operations page says how many items were done, so the person knows that a result is partial.

## The copy, move and delete engine

`gozler-fileops` copies, moves and deletes files for the window's two modes,
Commander mode and Search. This section says what the engine does and why each
method was chosen; "File operations" and "Commander mode" say what the person
sees. Every claim about another tool or a Windows API, with its source and
its numbers, is in [the research record](research/fast-copy-delete.md), and
each decision names the record's section that holds its evidence.

### Owner decisions

| Date | Decision |
| --- | --- |
| 2026-10-19 | Copy, move and delete as fast as the disks allow. |
| 2026-10-19 | A Norton Commander style mode with two panels; operations run in the background, with a queue. |
| 2026-10-19 | The UI never waits for disk work: a command replies when the person's choice is recorded, and the progress shows on the operation. |
| 2026-10-19 | Where the research does not show which method is faster, Gozler implements both, and measurements choose. |
| 2026-12-24 | **Owner ruling: few file system operations per file.** A copy is as fast as it can be, so no safety measure adds an operation to each small file. The mark of an unfinished file comes only after a copy has run for 1 second, and the second name of a Replace only from 32 MiB (Copy, "Few operations per file"). A test counts the operations, and only the owner raises its limits. |
| 2026-12-24 | One transfer at a time uses a device, and no page offers another number. Until then the person could choose 1 to 3 for all devices together, which is wrong for a hard disk as soon as it is right for an SSD. |
| 2026-12-24 | Gozler chooses the speed settings: every operation starts with Automatic, which the measurements fill, and no page offers them. People cannot know a better value, and nobody can use a page with that many settings. Until then the person chose a preset or their own values. |
| 2026-10-19 | **Owner ruling: resume inside a file.** A copy writes straight to the final name, with no temporary name and no rename. A file in progress when the operation is interrupted stays, and Continue resumes it at its last confirmed byte, never discarding bytes it can confirm. No file-size limit decides this. Recovery adds no work to a copy that is not interrupted, because maximum copy speed comes first. A reliable resume comes before a fast one: where a case is in doubt, the file is copied from the start or goes to the conflict choice. Which unfinished file is the operation's own is decided by the date, as FastCopy and AngelCOPY decide by dates, not by a record that would slow the copy. A move deletes a source only after its copy is complete. |
| 2026-10-19 | **Owner ruling: no Recycle Bin.** Every delete is permanent, with the fast method of D1. Gozler is the tool a person picks for speed; a person who wants the Recycle Bin uses File Explorer. |

### Decisions

Each row is settled unless it says otherwise. "Research" names the section of
the research record that holds the evidence.

| # | Question | Chosen | Not chosen | Why | Research |
| --- | --- | --- | --- | --- | --- |
| D1 | How to delete a file | Open the entry relative to its parent folder's handle, with `DELETE` and the open-reparse-point flag, and also `FILE_WRITE_ATTRIBUTES` only when the entry is read-only, because an open fails when it asks a right the file's permissions deny, while `DELETE` alone can come from the parent folder's `FILE_DELETE_CHILD`; set `FileDispositionInfoEx` with POSIX semantics and "ignore read-only". Where the file system refuses the flags (`ERROR_INVALID_PARAMETER`, `ERROR_NOT_SUPPORTED`, `ERROR_INVALID_FUNCTION`), clear the read-only attribute through `FileBasicInfo` on the same handle and set classic `FileDispositionInfo`. The first refusal on a volume is remembered for the rest of the operation, so every later entry on that volume goes straight to the classic delete | `DeleteFileW`; detecting support from the file system's name; `DeleteFileW` after `SetFileAttributesW`; `FILE_FLAG_DELETE_ON_CLOSE`; opening each entry by its full path, as rmbrr does | One call per file, the name leaves at once so the folder can go at once, and a read-only file needs no second call on NTFS, which made FastDelete 2× slower on read-only files. The open relative to the parent and the reparse-point flag are Rust's fix for CVE-2022-21658: a folder swapped for a link during the walk cannot redirect the delete, and a file symbolic link is deleted, not its target. The classic delete refuses a read-only file, which TinyTorrent2's `Payload.cpp` learned on FAT. Support depends on the Windows version and the driver, not only on the file system's name (ReFS refused it in 2020), so the refusal itself is the test; remembering it saves a failed call per file, 10,000 calls for a FAT drive with 10,000 files | Deleters (rmbrr, Rust's standard library, fs_at); Delete APIs |
| D2 | How many delete workers | One per logical processor for each drive, because a drive that does not answer would otherwise hold them all and stop the delete on the others; a work item is one folder, at most 256 files of it. Stage D confirmed it: on 30,000 small files with 8 processors, one per processor and 4 workers cost the same CPU cycles within 3 %, one per processor ran 13 % faster, and 16 workers cost 15 % more cycles (`docs/BENCHMARKS.md`) | One thread (`rd /s`); a fixed 8 (AngelCOPY) | rmbrr and FastDelete use one per processor; AngelCOPY found 16 no better than 8 on 10,000 files, which leaves the count open. The 256-file split lets one large folder use several workers, which FastDelete cannot | Deleters |
| D3 | When a folder is deleted | As soon as its last file and subfolder are gone, by the worker that removed the last one | One pass at the end, as AngelCOPY deletes folders deepest first after its files | A combination of two sources. The counter that deletes a folder when its last child goes is rmbrr's (`broker.rs`), but rmbrr first walks the whole tree on one thread and holds every path. The streaming walk in items of up to 256 files of one folder is AngelCOPY's (`Delete.cpp`). Together, folders go while the walk runs elsewhere, and no list of the whole tree is held; stage A's "partly deleted" test proves the combination | Deleters |
| D4 | How to list a folder | `GetFileInformationByHandleEx` with `FileFullDirectoryInfo` on a folder handle, parsed in `gozler_core::layout` | `FileIdExtdDirectoryInfo`, which gozlerd's ReFS walk parses; `FindFirstFileExW` (rmbrr, FastCopy); `NtQueryDirectoryFile` | The engine needs the name, attributes, size, date and reparse tag, not file IDs. `FileFullDirectoryInfo` gives all of them, the tag in `EaSize` for a reparse point (MS-FSCC), and every Windows file system answers it, FAT included. `FileIdExtdDirectoryInfo` is not handled by the FAT driver sample, so it would need this class as a fallback anyway | Listing APIs |
| D5 | Where an operation's totals come from | **Owner ruling: the person never waits for a count, and the work starts at once.** Prepare of a copy or a move takes its item and byte totals from gozlerd when they come within 50 ms (`totals::PATIENCE`). Otherwise the work starts, a thread of its own asks gozlerd for the total, and the window shows it when it arrives; the space check then knows no size for its folders, as for a source that gozlerd does not index. A delete asks only so, because nothing at prepare needs its total. When gozlerd's index may hold less than the disk below a selected folder (its volume is not indexed or not live, a size is unknown, or the Include settings leave entries out on that volume), the operation has no total and shows the count of items done. Each folder has its own total, so the free-space check still counts the folders that have one. A folder's total is the size and the counts that the index keeps for the folder itself, which its row in the folder that holds it carries: they follow no link, as the copy follows none (`totals::Index::below`). Prepare compares only the selected entries' own names with the destination folder: a selected folder that merges into a folder of its name counts as a merge, and the run applies the accepted policy to each file it meets inside, because gozlerd's results lack the creation time and reparse tag that the conflict rules read (Conflicts). The delete and the copy's run list each folder from disk as they reach it (D3, Copy step 1), so no pass counts before the work | Walking the disk to count, as File Explorer does before it starts; deleting from gozlerd's list of the entries below the selection | A count by walking makes the person wait before anything happens, and the index already holds the totals: a count of 2,156,101 entries took 0.1 s. A list from gozlerd makes the delete wait instead: gozlerd builds and sorts every result's full path before it sends the first row, which took 5.6 s for those entries, and in a deep tree each path grows with the depth, to gigabytes in gozlerd. The walk deletes from the first folder it lists, and it opens each folder relative to the one above it, so a deep folder costs the same as a shallow one. SynoSoftware/gozler#84 holds a gozlerd request that would make a list fit. The visibility plan's filter would hide only the entries of folders the person may not list, which a walk with the person's token could not list either | — |
| D6 | The Recycle Bin | Not used (owner ruling) | `IFileOperation` with `FOFX_RECYCLEONDELETE`, as TinyTorrent2's `RecycleBin.cs` does | Recycling runs at File Explorer's speed and only through File Explorer's engine, which would also need its own thread, its own wait rules and its own questions | Delete APIs |
| D7 | Which copy engine | **Both, and Gozler chooses** (owner decisions 4 and 5): the Windows copy engine (`CopyFile2`) and Gozler's ring, combined for each case by the speed settings. A large file from an SSD to a share always goes to the ring, because `CopyFile2` leaves the small files beside it almost no turns ([measured](BENCHMARKS.md#a-large-file-beside-small-ones-to-a-nas)). For the two cases that the settings decide, Automatic chooses the Windows engine, which stage D confirmed on an SSD: for one 8 GiB file the Windows engine with D9's `ioDesiredSize` cost 9 % fewer CPU cycles than the ring's SSD profile, and 8 MiB ring blocks 40 % fewer than 2 MiB blocks; stage E's 1,600 MiB file gave the Windows engine the shorter wall time in 3 of 4 runs (`docs/BENCHMARKS.md`). The After install checks replace the hard-disk, USB and share values they measure ("Speed settings") | One engine; a choice between whole engines only | The research does not settle it: no source compares a ring with `CopyFile2` and `COPY_FILE_NO_BUFFERING`, and no source measured a hard disk. On simulated hard disks the ring won no kind of copy clearly in every run, and lost within one disk ([measured](BENCHMARKS.md#the-ring-against-windows-copy-on-a-hard-disk)). The ring wins in theory on one hard disk with two partitions and measured +32 % on one large NVMe file; it also writes every byte itself, so a defect damages files with nothing to detect it | Copiers; What the research leaves open |
| D8 | The Windows engine's rules | Rename on one volume; `CopyFile2` across volumes; `COPY_FILE_NO_BUFFERING` from 32 MiB between local volumes, and between SSDs only from 256 MiB (owner decision, 2026-12-28); files under 32 MiB on one worker for each logical processor between volumes without a seek penalty (owner ruling: the number follows the processors), 2 on a USB volume, and files under 4 MiB on 4 workers on a hard disk; files of 32 MiB and more 2 at once between SSDs, and otherwise one at a time; on a share and on a volume that does not say what it is, 16 workers from which the copy searches for the fastest number | Explorer's defaults; robocopy `/MT` | Copied from AngelCOPY's `NativeCopy.cpp`, through TinyTorrent2's `Payload::Move`: the rename, the 16 workers with 256-file items, and `CopyFile2` for shares, each measured by AngelCOPY. Not copied: for files of 32 MiB and more AngelCOPY uses its ring, and TinyTorrent2 put unbuffered `CopyFile2` there instead, with AngelCOPY's size limit, when it decided not to build a ring. Stage D measured it: for files of 32, 64 and 128 MiB the unbuffered copy one at a time cost 32 % to 45 % fewer CPU cycles than the buffered copy on 16 workers, so the limit stays at AngelCOPY's 32 MiB rather than BetterCopy's 256 MiB (`docs/BENCHMARKS.md`). BetterCopy's 2 workers for a USB bulk-only device. Its 2 for a share were not kept: on a simulated share, 1,500 small files took 6.9 s with 2 at once and 1.5 s with 16 (`docs/BENCHMARKS.md`) | Copiers |
| D9 | `COPYFILE2_EXTENDED_PARAMETERS_V2::ioDesiredSize` | At most 32 MiB for an unbuffered copy within one disk that seeks, or may (`CopyPlan::piece`), in equal pieces, because Windows writes the last one at its full size and then cuts the file (`volumes::even_piece`), from Windows build 22621, where the sparse flag also starts; otherwise left to `CopyFile2` | 32 MiB for every unbuffered copy, as until 2026-12-24; 8 MiB | Windows' own pieces of about 1 MiB let the read of one overlap the write of another: on simulated drives they were 5 % to 24 % faster than 32 MiB between two SSDs, two hard disks, to a USB drive and within one SSD. Within one hard disk the disk jumps twice for each piece, and 32 MiB was 2.4 times faster ([measured](BENCHMARKS.md#the-size-of-the-pieces)). Stage D had measured one 8 GiB file on an SSD 22 % faster with 32 MiB, in one run each, and there `robocopy /j`, which leaves the size to Windows, was faster than both | Copy APIs |
| D10 | Where a copy is written, and where an interrupted file resumes | At its final name (owner ruling), created only when the name is free. An interrupted file stays (What a stopped operation leaves on disk), and Continue resumes it on the ring: it compares the file with the source block by block from the start, and writes from the first block that differs (Saved operations). Only a Replace of a large file goes to a second name first (Copy, step 6). A normal copy does no extra work for this: no checkpoint, no flush, no record | A temporary name renamed when complete (rsync's default, browsers); `COPY_FILE_RESTARTABLE`, as robocopy `/z`; a checkpoint flushed as the copy runs; a check of the last block only; rsync `--append-verify`, which resumes at the destination's size, useless for a file preallocated to its full size, and verifies the whole file afterwards | No copier that the research read gives both full speed and crash recovery, so this is Gozler's own design, proven by stage E's tests rather than by another tool's use; SynoSoftware/gozler#80 records what was weighed. FastCopy opens every file with `CREATE_ALWAYS` and AngelCOPY deletes a partial file; robocopy `/z` slows every copy, Microsoft says "significantly", and recovery must not (owner ruling); Ultracopier resumes only within one running process. The compare is correct whatever happened before it: a block is kept only when it equals the source, and the source stays open without write sharing from the compare to the end of the copy. So a gap from out-of-order writes, the zero tail of a preallocated file, a power loss, an interrupted Replace and a source changed since the crash all end at the first block that differs. A last block that matches would prove nothing about the blocks before it. The compare read 1.11 GB/s against 0.41 GB/s for a copy, so a 50 GB file stopped at 49 GB resumes in about 47 s instead of 120 s. Stage D measured the temporary name at 43 % more CPU cycles on 30,000 small files, which stage E removed (`docs/BENCHMARKS.md`) | Resuming inside a file |
| D11 | When the file list is made | When the work starts, by walking the disk as the work goes (D5) | When the person asks | An operation can wait in the queue for minutes. TinyTorrent2 rejected a design that took the names at the request, because renames still running changed them | Lessons from TinyTorrent2 |
| D12 | How paths are compared | By identity: the final path (`GetFinalPathNameByHandleW`), component by component, with `VOLUME_NAME_GUID` on a local volume and `VOLUME_NAME_DOS` on a share, which has no volume GUID path. A drive that a program makes, as rclone and SSHFS do with WinFsp, can have neither, and goes by its device, `\\?\GLOBALROOT\Device\…`, which `VOLUME_NAME_NT` gives | The path text | Two strings name one folder through case, short names, mount points and junctions; a text compare would miss an overlap or move a folder into itself | Lessons from TinyTorrent2 |
| D13 | What may be deleted | The entries of a delete; a moved source after its copy is complete, without a wait for the disk (owner decision, 2026-12-28); an emptied source folder; a file this operation was writing when the person cancelled it; the file that Replace replaces; a link at a name that Replace replaces, never its target; the operation's own unfinished file when its streams cannot be kept; unchanged destination-only entries approved by a complete Mirror comparison, after every required entry is seen at the destination | Anything else, such as a folder a copy merged into | A path that an operation protects is never also a path it deletes; Mirror separately revalidates its approved extras | Lessons from TinyTorrent2; Synchronize folders |
| D14 | Device admission | Queue admits all distinct devices of each source/destination volume pair together or none, 1 transfer per device. An SSD that copies with a slower drive is not held, so only the slower drive limits. Waiting work reserves nothing, except what a retry stopped or the person put first during it. Delete, New folder, a rename, a batch rename and a move within a volume, which change only names, bypass admission. A copy, a move or a synchronization also waits for an earlier one when one of them changes files that the other uses | HDD-only serialization; a scheduler in the window | One scheduler limits contention independently of drive class. Pause releases grants after quiescence and Resume requests admission. Run now yields only conflicting transfers, and a retry goes first on its drives | Copy behaviour |
| D15 | Where the engine runs | In the window's process, with the person's token | In gozlerd | A pipe request to an elevated service would let any local user delete files as SYSTEM | — |
| D16 | Rename on one volume | Yes, for a move | Copy and delete, as FastCopy does | A rename changes only the folder entry, so 100 GB moves in milliseconds; AngelCOPY, BetterCopy and Ultracopier rename too | Copiers |
| D17 | Our own copy loop for the Windows engine | Only for small, ordinary files from or to a share (owner decision, 2026-12-29); `CopyFile2` for all others | A loop of `ReadFile`/`WriteFile` for every file; none at all | BetterCopy deleted its own loop in favour of `CopyFileExW`. Between local drives a short loop made 13 calls a file instead of 24 and was not faster, because Windows answers the calls that it saves from memory. On a real NAS, where such a call can be a round trip, it beat robocopy in every round ([measured](BENCHMARKS.md#a-short-copy-of-small-files)). The ring (D7) is the one own loop, for the files that Continue resumes and for large files from an SSD to a share | Copiers |
| D18 | Verify a copy by reading it back | Not now | FastCopy's and TeraCopy's Verify | It reads every byte twice. The ring's own tests compare hashes; a Verify setting returns when the ring shows a defect in use | Copiers |
| D19 | How an operation survives a crash | The engine saves each operation before it changes a file, and offers it as Interrupted at the next start; the person chooses Continue or Dismiss | No record, as File Explorer; continue by itself, as TinyTorrent2 does once | Without the record, the person does not know which files moved. TinyTorrent2 continues a move once by itself because a torrent must be whole; a file manager that starts a large move at sign-in surprises the person. TinyTorrent2 never repeats an interrupted delete; Gozler offers it, because the person chooses Continue and the run walks the disk again, so it deletes only what is still there | Lessons from TinyTorrent2 |
| D20 | A copy within one volume that can clone blocks | A volume can clone when its flags (`GetVolumeInformationByHandleW`) include `FILE_SUPPORTS_BLOCK_REFCOUNTING`; a volume whose flags cannot be read, such as a share, cannot. There the ring clones the blocks itself (`FSCTL_DUPLICATE_EXTENTS_TO_FILE`), on every Windows version, then copies the metadata as for any file. The Windows engine leaves the clone to `CopyFile2` | The ring's full copy; an own clone in the Windows engine too; detecting ReFS by the file system's name, which says nothing about the volume's version or about another file system that clones | A clone writes no data, so it takes milliseconds for any size, and the ring would otherwise write every byte. `CopyFile2` clones by itself from Windows 11 23H2 with the February 2024 update (KB5034848); an own clone in the Windows engine would help only Windows before that, which has no Dev Drive. The owner's Dev Drive is ReFS | Copy APIs |
| D21 | A link inside a copied tree | Copied as a link and not entered: a junction or symbolic link becomes the same link at the destination | Follow it, as robocopy does without `/XJ` or `/SJ` | Following a link copies data from outside the selection and can loop forever; the copy then also differs from its source | Copy APIs |

### What an operation receives

Full paths: the active panel's selection, or Search's selection, which is
the files of one moment (window rule 10).

- **The engine reads each entry's kind itself.** It opens every selected
  entry with the open-reparse-point flag and reads its attributes and
  reparse tag (`FileAttributeTagInfo`), because Search's selection holds no
  reparse tag, and a junction taken for a folder would be entered.
- An entry below another selected folder is dropped; it goes with that
  folder. Two entries with one identity, such as one folder reached through
  two junctions, are one entry.
- For a copy or move, a selected folder that holds the destination, or is it,
  is left out and listed. The other entries go on, also those selected in that
  folder. When nothing else is selected, the operation is refused, as File
  Explorer refuses it. A share gives a folder a second name, which the
  paths do not show, and a copy into such a folder would copy what it wrote
  without an end. So when a selected folder and the destination are on volumes
  with different names and one of them is a share, prepare compares
  identities: each folder above the destination, opened once, with each folder
  that holds a selected folder (`receive::holding`). Synchronize refuses its
  two roots the same way when one is in the other.
- **Each entry of a copy or a move carries its own place**: a folder in the
  tree of the one destination, and its name there. The entries of one source
  volume are one transfer, whatever their folders. Before the run writes an
  entry that goes below the destination, it takes the folders on the way one
  by one from the names of the folder above. It creates a missing one, and
  refuses a link or a file in the place of one, as a walk does. A folder has
  one list of names for every entry that goes there. A place outside the
  destination, which only a damaged saved file can hold, is a failure of its
  entry, and nothing is written.
- An entry moved to the folder it is already in is left alone.
- **A selected entry that no longer exists** is not a refusal, because the
  selection is the files of one moment. A delete counts it as deleted. A
  move lists it as a failure, except at Continue, which counts it as moved
  when something exists at its final name, or for Keep both at one of its
  numbered names: after a crash Continue meets exactly these entries,
  because they already moved, while on a first run the engine knows it
  moved nothing, so a source gone meanwhile is never reported as moved. A
  copy lists it as a failure.
- **An entry is gone only when its drive is there.** Windows gives the same
  error for a deleted file and for one on an unplugged drive, so receive also
  opens the root of the volume, and lists the entry as a failure when that
  does not open. At Continue a move also needs the folder that held the entry,
  because another drive can have the same letter. For a retried move that is
  the folder that holds the selected entry, because the retry deletes the
  folders that it empties. When a drive went away since, the entry is not
  listed: the move meets it again when the drive is back. A file at the
  destination that has the mark of an unfinished copy counts as half-written,
  not as moved. A retry looks there too when an earlier retry was cut and
  not continued, and then takes only an entry that was created in that
  retry's time for moved (`Found::is_from`): what stood there before is
  another file of the name.
- A selected entry whose identity cannot be read, for example a file whose
  permissions deny the person every right, is listed as a failure with
  Windows' error and left out; the operation does not touch it. An unreadable destination identity
  refuses the operation, as does an unreadable standalone rename source.
- **Many entries of one folder** (16 or more) are read from one listing of
  that folder instead of one open each, because an open takes about 0.2 ms,
  20 s for 100,000 files before the first one is copied. Each entry's
  identity is then the folder's final path and the name the listing gives,
  which is the entry's own final path. A name the listing does not hold
  exactly, such as a short name, is opened on its own. Its size and times
  also come from the listing, which can be older than the file's own for a
  file that is being written or for another name of a hard link. Only the
  total and the free-space check of prepare use them; the work reads each
  entry again on its own handle before it decides anything about it. An
  entry read from the listing that the person cannot open is listed when
  the work reaches it, because the work opens each selected entry again,
  and the operation still does not touch it. The listing stops once it has found every name,
  or after 32 entries for each name it looks for, so a few names in a large
  folder cost no more than their opens.

Each test uses the identity comparison of D12.

**Which opens follow links.** A selected entry and every entry the walk
meets are opened with the open-reparse-point flag, so the engine never acts
on a link's target by accident. The destination is a folder the person
chose, so it is opened following links, and its identity is its target's:
a destination `C:\out` that is a junction to `C:\proj\build` is inside
`C:\proj`, and a copy of `C:\proj` there is refused.

**A folder with a reparse tag that is not a name surrogate,** such as a
OneDrive folder, is listed through a second handle opened without the
flag, after a check that both handles have the same volume serial number
and file ID (`FileIdInfo`), because a file ID is unique only on its own
volume. A folder of
Files On-Demand gets its children from the cloud filter, and a listing that
bypassed the filter could see an empty folder, which a move would then
delete. The check keeps a folder swapped for a junction between the two
opens from redirecting the walk.

**One volume or two** is decided at prepare, from the identities of the
sources and the resolved destination, because it decides whether the
transfer moves bytes, its device admission and its free-space check. A
rename that fails at run time with `ERROR_NOT_SAME_DEVICE` is a listed
failure, never a copy that nothing waited for or counted.

### Delete

1. A work item is one folder, or a package of up to 256 of its files. A
   worker lists the folder (D4), and while it lists, it queues the files and
   the subfolders as new work items (D2). The worker that takes a subfolder
   opens and lists it, so the workers share the round trips that this costs
   on a share, and a folder that waits holds no handle of its own. Each file is
   deleted as D1 says. The
   packages that wait are limited as a copy's are (Copy, step 1). A work
   item carries the open handle of the folder that holds its files or its
   subfolder, not a path, so every open below
   it is relative to that handle (D1) and a swap of a parent for a link
   cannot redirect it.
2. Each folder counts what is still open below it: its own listing until
   the listing ends, each item of its files until the item is done, and
   each subfolder until it is deleted. A folder whose count reaches zero is
   deleted, and its parent's count goes down (D3); a folder that keeps a
   failed entry is not tried, so it and its parents stay. rmbrr's counter was
   complete before its first delete, because rmbrr walks first; with the
   streaming walk, a count of the subfolders alone would reach zero while
   other workers still delete the folder's files.
3. **A link is deleted, never entered.** A folder whose reparse tag is a name
   surrogate (`IsReparseTagNameSurrogate`: a junction, a symbolic link or a
   mount point) is deleted as a link, because entering it would delete files
   outside the selection. A cloud placeholder's tag is not a name surrogate,
   so a OneDrive folder is entered.
4. **Short retries.** A delete refused with a sharing violation or a lock
   violation, and a folder that is still not empty, are tried again, the
   first wait 1 ms and each wait 1.2 times longer than the one before,
   until the waits add up to 200 ms, as rimraf does; scanners and indexers hold files open for a
   moment. A file waits in the queue and not with a worker (`retry::Held`), so
   the workers go on with the others and come back to it, and a thousand held
   files cost 200 ms together and not each. A folder keeps its worker, which
   is the last one in it. Access denied is a failure at once: D1 already deletes read-only
   files, so what remains is a permission, which does not change in 200 ms,
   and retrying it would cost 125 s on 10,000 files the person may not
   delete. rimraf and Rust's standard library do not retry it either.
5. **One failure does not stop the rest.** A file that cannot be deleted is
   recorded with Windows' error, and its folders stay. A file the walk
   listed that is already gone counts as deleted.
6. **A deleted file counts its size,** from its folder's listing, or from
   its own handle for a selected file; a link counts its own size, not its
   target's. The status bar then says how much went: "Deleted 3 items
   (4.2 GB)". A delete's total from gozlerd has no bytes, so its progress
   still counts entries.
7. **What failed is known again later.** A listed entry keeps its volume
   serial number and file ID, the time of its failure, and whether it is a
   folder that the delete had emptied (`Stayed`). An entry that could not be
   identified, as on a FAT drive or on a share that went away, has none of
   them and never runs again.
8. **A retry deletes only the entry that stayed.** It goes from the selected
   entry to the listed one by names, each opened in the folder before it, and
   through no link. It deletes a file only when the open file has the
   identity in the list. Another file under that name stays, and is listed
   as changed. An entry that is gone counts as done, but only while the
   volume that held it is there; a drive that is away leaves its entries on
   the list.
9. **What came into a folder later stays.** A retry deletes a folder that the
   delete had emptied, and the folders above a listed entry up to the
   selected one, only while they hold nothing. For the folders above, that
   they hold something is no failure. A folder that the delete could not read
   is deleted with what it holds, except entries created after the failure.
   Such a folder stays on the list with "The directory is not empty". A file
   that was moved into it keeps its older creation time, so the retry cannot
   tell it from the others.
10. **Continue deletes only what was there when the delete first ran.** It
    walks the selected entries again. A selected entry that is gone is done,
    and one that has its path since then stays. So does every entry that was
    created or changed since the first start, by the times in the listing of
    its folder; only a selected entry is asked on its own handle. A file
    counts as changed also when only its permissions or its number of hard
    links did, because Windows keeps one time for all of these. A selected
    entry that stays is listed as changed. A folder that holds one stays on
    the list with "The directory is not empty", and a retry then deletes only
    the empty folder. FAT keeps no time of a change, so there an entry that
    was moved in is not recognised. A server stamps with its own clock, so
    what came just after the start is not recognised when that clock is
    behind.

### Copy

1. **The walk streams,** as the delete does and as AngelCOPY's `WalkStream`
   does. It runs when the copy starts (D11), on the same workers as the
   files, so the worker count of the volume pair bounds both. A work item
   is one source folder, or a package of its files. The worker that lists a
   folder (D4) creates its destination folder, reads that folder's existing
   names once (step 2), and hands the files on while it still lists: the files
   under the large-file limit in packages for the workers, and each large
   file to the large lane. After the listing it queues the subfolders as new
   work items, so folder setup does not leave the large lane idle
   ([SSD measurements](BENCHMARKS.md#ssd-early-dispatch-before-and-after)).
   The worker that takes a subfolder opens it, creates its destination folder
   or reads the names of the one it merges into, and lists it. So all workers
   set up the subfolders of a wide folder at once: on a share each takes
   several round trips, and one thread that set them up in turn made a
   Synchronize on a NAS 3 to 6 times as slow as robocopy
   ([measured](BENCHMARKS.md#subfolders-in-turn-on-a-nas)).
   The lane runs beside the workers. When either volume is a hard disk, or does
   not say what it is, a large file runs alone (`CopyPlan::large_alone`), because
   a second stream makes a hard disk seek: no worker takes an item while a large
   file waits, and the file starts when the workers are done. A drive that does
   not say what it is stays so only until the copy has tested it ("The Windows
   engine").
   A name-surrogate entry is copied as a link and not entered (D21).

   A package closes at 256 files or at 8 MiB, whichever comes first. So a
   folder of photos goes to all workers, and tiny files of one folder stay with
   one worker. The workers take packages before folders, and the newest first,
   so few folders are open at once. At most four packages for each worker wait
   (`Pool::push_files`). When that many wait, the thread that lists the folder
   copies the next package itself and then reads on. So the copy starts with the
   first files found, no thread waits, and a folder with 3 million files
   needs memory for the names in its destination folder, not for every waiting
   file. Folders that wait do not count: with many of them, one worker would
   copy a whole folder of photos. The files of the large lane and of the ring
   have no limit. Large files that the person selected directly are taken before
   the other selected entries, by the sizes that prepare read.

   The large lane takes the biggest file that waits for it, not the latest
   (`Pool::push_large`). A walk that took folders latest first copied the
   small files above a folder before it listed the folder, so a large file
   below them was found when the lane had long been idle, and the biggest
   copied alone at the end. So beside the copy, a plan whose lane runs beside
   the workers asks
   gozlerd for the 256 largest files of at least the large-file limit below
   each selected folder (`Index::largest`: one search for files by size,
   biggest first, which gozlerd answers from its index without a walk), and
   the folders on the way to them are listed before all others
   (`Walk::hint`, `Pool::promote`). The paths only order the walk: one that
   is out of date or missing costs order, never a file, and the walk still
   lists and copies everything itself. The index holds every size, so the
   answer is due within 250 ms for each selected folder (`LOOKUP_LIMIT`, one
   search each). When it takes longer, or gozlerd fails to answer, the copy
   goes on without it and the status line of the ended copy says so for 5
   seconds, however the copy ended (`Shortfalls::lookup`), because a slow
   answer is a defect of the index. A
   machine without the service, or whose index is not ready, names no file
   and reports nothing, because the window shows that state elsewhere.
2. **Conflicts.** One listing of each destination folder that already
   exists gives the set of its names, folded as Windows compares them: each
   UTF-16 unit upper-cased one to one (`CharUpperW` on the unit, or a table
   in `gozler-fileops`), with no normalization. Neither
   `gozler_core::fold`, which normalizes, nor Rust's `to_uppercase`, which
   turns `ß` into `SS`, matches NTFS, and a false match with Skip would
   leave a file uncopied. Several workers hand files into one destination
   folder, for example the destination of a Search selection from many
   folders, so each set has its own lock. The worker that hands a file on
   decides its final name, its number included, under that lock and adds
   the name to the set, so two workers never give one number. A conflict,
   and Keep both's first free number, are lookups in that set, not one
   probe per name: a folder that holds `index (2).html` to
   `index (500).html` costs no 500 probes. A name taken after the listing is
   caught when the file is created (step 5). Two selected entries with one name
   are also a conflict. Folders with one name merge, as in File Explorer,
   but never into a junction or folder link at the destination: that is a
   listed failure, because writing through it would write outside the
   destination. Prepare applies the same rules to the selected entries'
   own names without walking a folder that merges
   (D5).
3. **Free space.** One function (`fit`) decides which selected entries go: in
   their order, each entry that fits in what the entries before it left, and
   no file above the drive's limit for one file. The copy dialog calls it,
   and the run calls it again before its first write, without counting again.
   Prepare does not decide, because a copy can wait in the queue until there
   is room. The entries that go are copied and the others are listed.
   The operation is refused only when no entry has room.
   - The room is the free space less what the operations that started before
     this one will still write to that volume (`Operations::ahead`), so two
     copies that start together are not both refused for each other's room. For
     a copy that waits, and in the dialog, it also lacks what goes before it in
     the queue. A file counts as written from its start, because both engines
     give it its full size at once.
   - An entry needs the bytes it writes less those of the files it replaces
     (`fit::Arrival::uses`, for the dialog and the run). For a folder that
     merges into an existing one, gozlerd's comparison gives both. Prepare
     waits at most 50 ms for gozlerd (`totals::PATIENCE`), and compares no more
     than 256 such folders, because it opens each for its file ID.
   - Only the known part of a need counts. It is 0 when gozlerd gave no total
     or comparison for the entry, or Continue merges it, and such an entry
     always goes. It is also 0 within one volume that can clone blocks, because
     both engines clone there (D20). When the known part alone does not fit,
     the entry does not go, and a refusal says that it needs "at least" that
     much.
   - An entry that the dialog left out is listed as left out, which is no
     failure. One that only the engine leaves out failed, because nobody was
     told.
   - While a copy waits, the queue reads the free space every 5 seconds and
     says when the copy no longer fits (`State::Waiting::short`).

   A disk that fills during the copy, also on a Windows that does
   not clone, stops it as step 9 says.
4. **Folders** are created with `CreateDirectoryExW` and the source folder
   as the template, which keeps its attributes, each by the one worker that
   lists its source folder, so no two workers create one folder. Creating a
   folder and opening a file use the delete's short retries (Delete, step
   4), and a folder create also retries `ERROR_PATH_NOT_FOUND` when this
   operation made its parent: AngelCOPY added that after about 30 folders
   on a file server returned it and their subtrees were lost.
5. **Files** are copied by the engine that the speed settings choose for
   their case (D7), straight to their final name (D10). The file is created
   only when the name is free: the ring creates it with `CREATE_NEW`, and the
   Windows engine passes `COPY_FILE_FAIL_IF_EXISTS`. When another file took
   the name after the walk, the create fails with `ERROR_FILE_EXISTS` or
   `ERROR_ALREADY_EXISTS`. It fails with `ERROR_ACCESS_DENIED` both for a
   hidden or read-only file and for a folder whose permissions refuse the
   create, so on that code the engine asks whether the name exists
   (`GetFileAttributesExW`). A name that exists is a conflict with someone
   else's file, never deleted (D13): the operation's choice applies (Keep
   both takes the next free number, Replace writes over it), and with Skip
   the file is listed as skipped. The default replaces only an older file.
   Until the source's time replaces it at the end, an unfinished file has the
   last write time 1980-03-24 (`conflicts::UNFINISHED`), as robocopy's has. So
   any later copy knows a file that was not finished, also when Continue never
   runs. The Windows engine sets this mark when a copy has run for a second. The
   mark is one more operation, so a shorter copy gets none (see "Few operations
   per file"). The ring marks each file at once, because it first gives the file
   its size rounded up to whole sectors, and without the mark Continue knows only
   a cut file that has the source's size.
   Otherwise the error is a failure. A file of one of two selected entries with one name never
   replaces the other's copy (Conflicts).
6. **Replace** clears the read-only, hidden and system attributes of the
   file it replaces, and gives them back when it fails or is cancelled before the old file is
   gone. It copies with the engine the speed settings choose for the file. The ring opens it in place without following a reparse
   point and writes over it as Continue resumes a file (D10). The Windows
   engine writes over a plain file under an Update rule, which looks at the
   old file anyway (`place::is_plain`): one with no other hard link, and
   neither a link nor encrypted, compressed or sparse. That is one change of
   the drive, where a delete and a create are two, and a server makes the
   changes of all files one after another. `COPY_FILE_COPY_SYMLINK` keeps the
   copy from following a link that takes the name meanwhile. The file keeps its
   permissions and its creation time, as in the ring's Replace. Any other entry
   it deletes at the name without following it (D13), and copies with
   `COPY_FILE_FAIL_IF_EXISTS`; an entry that takes the name between the delete
   and the copy makes the copy fail and be listed. So it does for a file that
   refuses the write but allows the delete, for a move and for entries that
   share a name, which know their own copies by the creation time, and in a
   process with administrator rights. **From 32 MiB the old file stays until the new one is
   whole:** the Windows engine writes `name.gozler-part` beside it and renames
   it over the old file at the end. The copy then takes minutes, in which it can
   fail, and the person can save the old file, so the choice applies to the old
   file again just before the rename. For a small file the second name would
   take a third of the copy's time on a share. It needs room for both files, so
   it does not happen when the drive is known to lack room for all files of the
   operation without what they replace. A disk that fills all the same makes the
   copy start again in the old way, but only when the old file's room is enough.
   A program that holds the old file open refuses the rename, and then the old
   file is deleted; one that holds the new file, as a virus scanner does, leaves
   the old file and deletes the new one. Once the old file is gone the new one
   is never deleted: when it does not get the name, it stays at
   `name.gozler-part` and is listed. Continue finishes a `.gozler-part` that a crash
   left, a new copy deletes it and starts again, and after Dismiss it stays. A
   cancel that comes when the old file is gone and the new one is not whole
   lists the file. Before
   either engine changes the old file, it opens the source for its data and
   reads the first block, and it keeps the source open until the copy ends.
   A source that is locked, denied or gone is listed, and the old file
   stays. A link has no data, so it is not read. A source that fails after
   that, in the middle of a small Replace, still loses the old file, as with
   File Explorer, robocopy and FastCopy. The ring writes no file in place that has
   another hard link, because the other name would get the new bytes: it
   deletes the name and creates a new file, as the Windows engine does.
   A link replaces only another link (`Placing::is_link`), on a copy and on a
   move: the file at the name can be the very file that the link points to, and
   the link holds none of its data. Over a file it is a listed failure.
7. **A link at a destination name is never written through.** Every open
   of an existing destination file uses `FILE_FLAG_OPEN_REPARSE_POINT`. A
   reparse point found there is never the operation's unfinished file
   (Saved operations); Replace deletes the link itself through its handle
   and creates the file with `CREATE_NEW`. Writing through a link would
   write outside the destination, wherever the link points.
8. **A file and a folder with one name** are a listed failure whatever the
   choice, never replaced, as File Explorer refuses them.
9. **Failures.** A file that fails is recorded with Windows' error, and the
   copy goes on. A file in a folder counts as gone, which is no failure, only
   when its source is gone: "not found" also comes when the destination's
   folder is what is gone. When a file finds the destination disk full, the copy
   goes on with the files that are smaller than each file that had no room, and
   that write over or delete no file of the person's (`Walk::has_no_room`). It
   does not try the others. A folder counts as an item when its
   destination folder is there, so one that fails later, such as one that
   cannot be listed, is listed and not counted again.
10. **What the destination cannot hold is refused before it is written**
    (`TargetVolume::refuses`, read from the destination's file system at
    prepare, and applied once the walk has decided that the entry is
    written, so an entry that the choice skips is listed as skipped): a file
    over 4 GiB less one byte on FAT or FAT32 (`ERROR_FILE_TOO_LARGE`), a
    link on a volume without reparse points (`ERROR_NOT_SUPPORTED`), and an
    encrypted file on a volume that cannot encrypt
    (`ERROR_ENCRYPTION_FAILED`). Without it, a 5 GB file writes 4 GB and then
    fails, a folder link leaves an empty folder, and `CopyFile2` refuses the
    encrypted file only after Replace deleted the old one. exFAT has no such
    limit on size. A volume whose flags cannot be read refuses no link and no
    encrypted file.

Hard links in a copied tree become separate files, as with File Explorer and
robocopy.

#### Few operations per file

**Owner ruling: a copy is very fast, so it does as few file system operations
per file as it can.** Each open, each change of a time and each flush is a
request to the drive or the server, and a tree of 100,000 small files pays it
100,000 times. A safety measure therefore costs a small file nothing: it applies
from a duration (the mark, after 1 second) or a size (the second name of a
Replace, from 32 MiB), or it runs only at Continue. A test counts the operations
for each small file (`tests/calls_per_file.rs`), and only the owner raises its
limits. A second one (`tests/fake_drives.rs`) copies and moves 10,000 files
between drives that FakeDrive simulates, and compares the total and the time with
the engine before and with robocopy.

#### The Windows engine

| Case | Method |
| --- | --- |
| Both volumes local, file of 32 MiB or more | `CopyFile2`: 2 files at once between SSDs, because one copy reads and writes in turn and the second fills the pauses of the first; otherwise one. With `COPY_FILE_NO_BUFFERING`, but between SSDs only from 256 MiB (`volumes::SSD_UNBUFFERED_FROM`): a smaller file goes through Windows' cache, so the copy ends while the SSD still writes |
| Both volumes local without a seek penalty, file under 32 MiB | `CopyFile2` on one worker for each logical processor, 2 when either volume is on USB, each taking a package of up to 256 files or 8 MiB of one folder |
| A network share at either end | `CopyFile2`, buffered, on 16 workers, so the round trips of one file overlap another's, and files of 4 MiB or more 2 at a time beside them; both numbers are searched (below). From an SSD to a share the ring copies the files of 4 MiB or more ("The ring engine"). Shares use their server identity for device admission, with one transfer at a time, as on local disks |
| A volume that does not say whether it seeks, file under 4 MiB | `CopyFile2`, buffered, on 16 workers; the number is searched |
| A hard disk at either end, file under 32 MiB | `CopyFile2`, buffered: files under 4 MiB on 4 workers, so the disk can sort several requests by their place on it, and larger ones one at a time |

The 32 MiB limit and the worker counts are speed settings; the table shows
the values of Automatic. A pair of volumes uses the method of its
slower class, without what the faster one cannot take either
(`CopyPlan::between`): a hard disk that copies to a share still copies a file
of 4 MiB or more alone, and a USB drive keeps its 2 workers.

**The number of files at once belongs to the drive** (`at_once`).

- **A drive that does not say what it is is measured by the copy itself:** a
  share, and a volume that does not tell whether it seeks. The first copy runs
  16 files at once for at least a second. On a share it then tries 32, and 64
  when 32 was 10 % faster, because a server that is far away needs more files at
  once to fill the line. Unless more was faster, it tries 8, 4, 2 and 1, but only
  once the copy has run for 10 seconds, because most drives are slower with fewer
  files: on a simulated SSD these trials took 0.7 of the 4 seconds of a copy
  ([measured](BENCHMARKS.md#what-the-search-costs-a-short-copy)). A copy that
  ends 250 files a second or more with 16 never tries them and keeps 16, because
  a drive that seeks does not reach that, and only such a drive is faster with
  fewer. It stops
  when a number is 10 % slower than the best. Equal numbers do not end it, because
  a hard disk copies large files as slowly 2 at a time as 16, and is fast only
  with one ([simulated drives](BENCHMARKS.md#files-at-once-on-simulated-drives)).
  Another number wins only when it is 10 % faster than 16 and beats it again
  in a second measurement. Files of 4 MiB or more have a number of their own,
  from 2 down on a share.
- **The search starts again when a large file starts or ends beside the small
  ones,** because they are slower beside it. Without this, a large file during
  the first measurement could make a worse number win, and the drive kept it.
- **The number is kept** in `ui.json` by the disk's serial number, the server's
  name or the volume, so a drive is measured once. A copy whose two ends can
  both be the slow one keeps none. For such a copy a number that a copy
  detected is the most its drive takes, not the copy's number
  (`Drives::holds`, `Drives::limited`): the 64 files that a share takes from
  an SSD would all seek on a hard disk, and a share that is best with one
  file stays at one. The person's own number holds for it too.
- **The person sets the number, or asks to detect it,** in the menu of the drive
  card, and the copy that runs follows at once. The person's number is for the
  files that are not large. Choosing the default forgets the drive's number, so
  it follows the speed settings again. Any drive can be detected, in a copy
  whose other end is an SSD or the same disk.
- **The slower drive of a pair decides.** A number kept for the faster one can
  only lower the copy's.

**A copy tests whether a drive of unknown kind seeks** (`Walk::test_seeks`,
`volumes::seeks`). Windows shows an SSD that does not say what it is exactly as
a hard disk that does not, and one file at a time, which is 2.4 times as fast
as robocopy on the hard disk, is 15 to 20 % slower than robocopy on the SSD
([measured](BENCHMARKS.md#against-robocopy-and-rsync-on-simulated-drives)).

- **The first large file shows it.** It is copied alone and unbuffered, as on a
  hard disk, so its data is on both drives. The copy then reads that file and
  its copy without Windows' cache: one block at each of five places far apart,
  and the block behind each. A drive that seeks takes milliseconds longer for
  the first of the two, and three of the five places decide, because another
  program can delay one read. A file that cannot be read counts as one on a
  drive that seeks.
- **When no end seeks, large files go on as between SSDs:** 2 at once beside
  the small ones, through Windows' cache below 256 MiB (`CopyPlan::tested`).
  The small files keep their number and its search. When an end seeks, nothing
  changes.
- **It costs a hard disk three reads,** once in each copy: 30 ms on the
  simulated one. It costs an SSD the careful copy of the first large file,
  which runs alone: 0.03 s for 64 MB on the simulated one. No answer is kept
  for the drive, so each copy tests again, and a wrong answer lasts for one
  copy.
- **It waits for the end of the first large file.** Windows holds a copy
  exclusively while it writes it, so an earlier test must pause that copy.
  That was built and measured: it gained nothing on the SSD and made the
  hard disk about 10 % slower.
- **Not tested:** a pair with a hard disk, which seeks for certain; a pair with
  a share, where every file is buffered and none shows the drive; and a USB
  device that takes one command at a time (`VolumeClass::UnknownUsb`), which
  copies one large file at a time either way.

A link, an entry whose reparse tag is a name surrogate, is copied as a link
(D21), with `COPY_FILE_DIRECTORY` added for a folder. A symbolic link is
remade from the target in its reparse data (`create_symlink`:
`CreateSymbolicLinkW` with `SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE`,
a relative target staying relative), which needs no right to create
symbolic links when Developer Mode is on. The new link gets the source
link's attributes and times, so the next copy finds it unchanged.
`CopyFile2` with `COPY_FILE_COPY_SYMLINK` always needs that right, which a
person who is not an administrator lacks, and fails with
`ERROR_PRIVILEGE_NOT_HELD`. Without Developer Mode and the right, `create_symlink` fails the same way, a listed
failure. A symbolic link whose target is not a drive or volume path, such
as a share's, or is longer than `CreateSymbolicLinkW` takes without the
`\\?\` prefix (`MAX_PATH`), goes to `CopyFile2` with
`COPY_FILE_COPY_SYMLINK`. A copy of a
folder link that fails leaves the plain folder that `CopyFile2` made first,
which a later run refuses as a folder where a link belongs, so the copy
removes it when it has no reparse tag and is empty, and only where the name
was free before the copy (`Walk::remove_residue`), so a folder that another
program made is never removed. Every other link, a
junction or a mount point, is copied with
`COPY_FILE_OPEN_AND_COPY_REPARSE_POINT` (Windows 10 build 19041 and later),
which does not need that right. A symbolic link never gets
`COPY_FILE_OPEN_AND_COPY_REPARSE_POINT`: without the right, `CopyFile2`
then succeeds without the link, copying a file link's target's data and
making a folder link an empty folder ("Not verified" has the run). Every
other file is copied without either flag, because a OneDrive
placeholder, a compressed (WOF) or a deduplicated file also has a reparse
point, and copying that point instead of reading through its filter gives
a file without its data. A sparse file stays sparse with
`COPY_FILE_ENABLE_SPARSE_COPY` on Windows build 22621 and later when the
destination supports sparse files. No copy asks for the right to change the
destination's permissions, which it does not use. A file under 1 MiB is
written without its space reserved first
(`COPY_FILE_DISABLE_PRE_ALLOCATION`, Windows build 19041 and later), because
both make small files faster
([measured](BENCHMARKS.md#two-flags-of-the-copy)). A copy from or to a share
reserves the space, because a full server could otherwise refuse the bytes
after the copy has ended well. `CopyFile2` keeps alternate data streams
such as `Zone.Identifier`, attributes and dates, and tries ODX and SMB
offload by itself: its parameter page says that only its low free space
mode does not. Between shares on one server AngelCOPY measured
`CopyFileExW` 30 times faster than its ring.

**The short copy (D17)** copies a file of up to 64 KiB from or to a share
without `CopyFile2` (`copy/short.rs`). It opens the source, reads it, asks for
other data streams, creates the destination, writes it and sets the
attributes and the last write time.

- **Only a file that loses nothing takes it:** no link or other reparse point,
  no extended attributes, and no attribute such as sparse, compressed or
  encrypted. The folder listing shows all of these without a call for each
  file. A selected file has no such listing, so `CopyFile2` copies it, and
  also a file that is written over in place.
- **A file with another data stream, or one that changed since the listing,**
  goes to `CopyFile2` before anything is created.
- **On a share the copy is written without Windows' cache,** so a full server
  refuses the bytes while the copy can still fail. A copy that fails deletes
  what it made.
- **A server can refuse a step,** as a Windows server refuses such a write that
  is not a whole number of its disk's sectors. `CopyFile2` then copies that
  file, and when it can, also the rest of the operation. When it is refused too,
  the folder refused the file and not the server, so the other files keep the
  short copy.

Rules that TinyTorrent2's `Payload.cpp` and the copiers learned:

- **The 32 MiB limit is AngelCOPY's; BetterCopy uses 256 MiB** for
  `COPY_FILE_NO_BUFFERING`, and so does Gozler between SSDs (owner decision,
  2026-12-28): on C:, 4 files of 64 MB took 7.2 to 8.4 s unbuffered and
  0.10 to 0.16 s through the cache, where robocopy's buffered copy took 0.1 s
  ([measured](BENCHMARKS.md#against-robocopy-and-rsync-on-real-drives)).
  Stage D had compared the time until the data is on the disk, and the
  person waits only until the copy ends. Elsewhere 32 MiB stays until #205
  measures it: stage D's comparison ran its 16 workers as one.
- **The seek penalty and the bus type** come from
  `IOCTL_STORAGE_QUERY_PROPERTY` on a volume handle opened with no access
  rights, as BetterCopy reads them, so no administrator right is needed.
- **A volume's class** is one of five, and the worker counts and the ring's
  profile read it: a share, by its path; unknown, when Windows does not tell
  the seek penalty, as behind some USB adapters; a hard disk, with a seek
  penalty; USB, without a seek penalty and a USB bulk-only device by
  BetterCopy's test in `profiler.rs`; otherwise an SSD. An unknown volume gets
  the ring's hard-disk profile.
- **`COPY_FILE_REQUEST_COMPRESSED_TRAFFIC` is not set:** compression helps
  only on a slow link and costs CPU on a fast one. Robocopy leaves it to its
  `/compress` switch.
- **The Windows build** comes from `RtlGetVersion`, because
  `GetVersionEx` reports the build that the executable's manifest declares,
  not the running one. The sparse flag is passed only where it exists:
  Microsoft does not document what an older Windows does with it.
- **The free space a copy needs** counts a sparse file that stays sparse at
  its allocated size (`GetCompressedFileSizeW`), and every other file at its
  full size, because a sparse file copied where it cannot stay sparse takes
  its full size on the destination.
- **Progress is limited to the file's size:** `CopyFile2`'s
  `uliTotalBytesTransferred` also counts the alternate data streams.
- **Long paths:** every path goes to Windows with the `\\?\` prefix, or
  `\\?\UNC\` for a share, because Windows takes a path longer than
  `MAX_PATH` only with it. A volume root goes without the prefix, because not
  every volume query accepts it.

#### The ring engine

Gozler's own copy loop, from FastCopy's and AngelCOPY's designs (research,
"Copiers"). Their code is not used: FastCopy v3 is GPLv3 and AngelCOPY has no
licence.

| Setting | Hard-disk profile (FastCopy) | SSD profile (AngelCOPY) |
| --- | --- | --- |
| Applies to | every file, when either volume has a seek penalty | files of 32 MiB and more, when neither volume has one; smaller files use the Windows engine's workers |
| Block | 2 MB, FastCopy v5's default | 8 MiB |
| Blocks in flight | 8 reads and 8 writes, as FastCopy's help recommends | 8 in total, each reading or writing, as AngelCOPY's `RingCopyFile` |
| Buffer | 256 MB, shared by all files | the 8 blocks, 64 MiB |
| One physical disk | read until the buffer is full, then write all of it | not used: an SSD has no seeks |
| Two disks | reader and writer run at the same time | each block is written when it is read |
| Files opened ahead | 16 threads, up to 256 open files | one file at a time |

The 32 MiB limit, the blocks, the blocks in flight and the buffer are speed
settings; the table shows the values of Automatic.

**The share profile** copies files of 4 MiB and more from an SSD to a share. The
large file fills the line, and the small files beside it, which the Windows
engine copies, use the requests that the server can answer. It never reads from
a share.

- **It sends one file at a time, in blocks of 64 KiB while small files are
  copied,** so a request of a small file waits only a moment behind a block.
  When no small file is copied, a block is 1 MiB, which costs the processor a
  third as much. The size is chosen as each block is read, so it follows small
  files that start or end during a large one. Up to 4 files are open, so the
  next one starts as soon as the last block of the one before is sent.
- **The amount in flight regulates itself** (`ring_plan::Flow`), by the rule of
  TCP Vegas. The fastest block shows how long one takes that waits for no other.
  What a block takes longer, it waited in line. The ring sends more while fewer
  than 2 blocks wait and less when more than 4 do, up to 8 MiB. Each of the two
  block sizes has its own number.
- **A file that stalls does not hold the line.** When nothing ends for 100 ms,
  what is in flight no longer counts, and the next open file fills the line
  until the first one goes on.
- **It copies only what comes out as from `CopyFile2`.** A file that another
  program has open for writing, a sparse file, a file that Continue resumes and
  every file in a process with administrator rights go to the Windows engine. A
  Replace deletes the old file, or writes beside it from 32 MiB, and compares
  nothing, because that would read the old file over the network.
- **The end of file is the true size from the start.** Cutting the file at the
  end made a NAS wait 60 to 160 ms for its disks. A Windows server refuses a
  last block that is not whole sectors; that block is then written again as whole
  sectors, and the file is cut.

All profiles, where the share profile does not say otherwise:

- **Unbuffered:** sources open with `FILE_FLAG_NO_BUFFERING`; destinations of
  64 KB and more too. Smaller destinations in the hard-disk profile go
  through the cache, because a small unbuffered write waits for the disk.
  Each block starts at an address aligned to the larger sector size of the
  two volumes.
- **Overlapped** I/O on a completion port for files of 512 KB and more;
  smaller files use synchronous I/O.
- **A ring error falls back.** Any error of the ring other than a cancel, a
  sharing violation or a full disk copies that file again with the Windows
  engine and counts it in the result, as AngelCOPY's `CopyOneBig` does, so
  a file the ring cannot copy, such as one on a disk with an unusual sector
  size, is still copied. A sharing violation stays a listed failure,
  because it is how the ring refuses a file another program is writing. It is
  listed after the short retries, for which the ring puts the file back behind
  the others. A file without room is left (Copy, step 9).
- **FAT destinations** are written unbuffered from 128 KB, not 64 KB,
  FastCopy's limit for FAT.
- **The end of file is set first,** to the size rounded up to a whole
  sector, as FastCopy and AngelCOPY do, and then set to the true size after
  the last block. A write that extends a file runs synchronously (Microsoft
  KB 156932), so growing the file with each write would serialize the
  writes in flight. Ultracopier reserves space with `FileAllocationInfo`
  instead, so that a partial file stays short and a check of the size alone
  cannot take it for complete. Gozler's check compares the last write time
  too, which both engines set last, and Continue finds where a file stopped
  by comparing it, not from its size.
- **Resume and Replace (D10)** open the existing destination in place,
  without following a reparse point, and the source. Two reader threads
  compare them with the profile's blocks from the start, up to the smaller
  of the two sizes. A block is kept only when it is whole and equal; the
  source's last, shorter block is kept when the destination holds all of
  it. The ring then sets the end of file to the kept length, sets or
  clears the sparse mark to the source's, and copies from there as for a
  new file, so the reads and writes stay aligned. A destination with an
  alternate data stream or extended attributes, or whose streams cannot be
  read, is deleted and copied from the start, because writing over it in
  place would keep a stream the source may lack, such as an old
  `Zone.Identifier`. A compare that fails gives the file to the Windows
  engine. The compare is part of the copy: it shows the file and its
  progress, counts a beat for each block, and stops for Pause and Cancel
  after a block. Cancel also ends a read that the drive does not answer. A
  Replace that is cancelled in it leaves the old file, which nothing changed
  yet. Every unfinished file resumes on the ring, also one
  the Windows engine wrote, except the files the ring hands to the Windows
  engine (below), which `CopyFile2` copies again from the start, because it
  cannot start inside a file; for a network end that costs no time, as the
  compare would read the written part across the network. A clone (D20)
  starts again, because it writes no data and takes milliseconds.
- **Sources share read and delete, not write.** A file that another program
  has open for writing then fails with a sharing violation and is listed,
  instead of being copied as a mix of old and new bytes under its final
  name.
- **Sparse files:** the reader reads only the allocated ranges
  (`FSCTL_QUERY_ALLOCATED_RANGES`). On a destination that supports sparse
  files, the writer marks it sparse (`FSCTL_SET_SPARSE`), sets its size, and
  writes only those ranges; elsewhere the holes are written as zeros.
- **Metadata:** every alternate data stream and the extended attributes go
  through `BackupRead`/`BackupWrite`, skipping the main stream; attributes and
  the last write time through `FileBasicInfo`. The copy keeps a creation time of
  its own, as with `CopyFile2`. Security
  descriptors are not copied, as `CopyFile2` does not copy them by default.
  This is FastCopy's method. AngelCOPY's ring copies only times and
  attributes and so loses `Zone.Identifier`, the mark that makes Windows
  warn before it runs a downloaded file. A file with a sparse alternate data
  stream goes to the Windows engine: `BackupRead` gives that stream's data as
  sparse blocks after it, which the ring does not copy, so the ring would
  write an empty stream.
- **The clone (D20):** within one volume that can clone blocks the ring marks
  the destination sparse, sets its end of file to the source's size, and
  clones the data in ranges under 4 GB, the largest range Windows accepts.
  It then clears the sparse mark when the source is not sparse. This is
  what `CopyFileExW` does: ReFS reserves the whole size of a file that is
  not sparse, so a clone into such a file needs free space for all of it.
  When the volume cannot hold the whole size, ReFS refuses to clear the
  mark and the copy stays sparse, as `CopyFileExW` leaves it. The data
  stream is then complete, and the metadata follows as for a copied file. A
  refused clone falls back to the ring's copy and is counted in the result,
  so a clone that never runs shows.
- **Handed to the Windows engine:** a network end, except in the share profile,
  an unbuffered open that a file system filter refuses, any entry with a reparse
  tag, and an EFS file. The walk opens entries without following reparse points,
  so a ring read of a OneDrive placeholder or a compressed file would bypass its
  filter. AngelCOPY measured its ring 30 times slower than `CopyFileExW` between
  two shares on one server, and about 2 times slower from a share to a local
  disk, because buffered reads from a share read ahead.
- **Progress** counts each byte once, when it is written, and the empty parts
  of a sparse file when the file is done. On one hard disk
  the progress moves in steps of up to 256 MB.
- The buffer exists only while a copy runs.

#### Speed settings

The settings choose between the two engines only for large files between SSDs and
when a hard disk is at either end; everywhere else the choice is fixed. The speed
settings decide those cases and the numbers both engines use. Every copy,
move and delete receives them, and a saved operation keeps them, so
Continue runs with the same ones. They are one typed value whose
constructor refuses a value out of range, so a bad value in a saved
operation never reaches a copy.

Gozler starts every operation with the same values, called Automatic
(`SpeedSettings::automatic`), and no setting changes them.

| Setting | Range | Automatic | What it decides |
| --- | --- | --- | --- |
| Large-file limit | 1 to 1,024 MiB | 32 MiB | from this size, a file between two local volumes is large: the Windows copy function copies it 2 at once between SSDs and otherwise one at a time, unbuffered, but between SSDs only from 256 MiB or this limit when it is higher, and between SSDs the next row may give it to the ring |
| Large files between SSDs | Windows copy function, unbuffered; or the ring's SSD profile | Windows copy function (D7) | the first case where the engines differ |
| A hard disk at either end | Windows copy function; or the ring's hard-disk profile, for every file | Windows copy function (D7) | the second case |
| Workers for files that are not large | 1 to 64, set separately for SSD, USB, hard disk and share | one per logical processor / 2 / 4 / 16 (D8) | how many files Windows' copy function copies at once. A drive with a number of its own uses that one, and a share or an unknown volume without one starts its search at the share's number |
| Ring, SSD profile | blocks of 64 KiB to 64 MiB, a power of two; 1 to 64 in flight | 8 MiB × 8 | a power of two keeps every block aligned to any sector size |
| Ring, hard-disk profile | blocks as for the SSD profile; 1 to 64 reads in flight and as many writes; a buffer of 16 to 1,024 MiB | 2 MiB × 8, 256 MiB | |
| Delete workers | 1 to 64, or one per logical processor | one per logical processor | D2 |

Other values serve the tests, the measurements, and Continue of an operation
saved before 2026-12-24, when the person could still choose them.

### Move

- **On one volume** each selected entry is renamed (`MoveFileExW` without
  `MOVEFILE_COPY_ALLOWED`), a whole folder in one call. Windows and a server
  deny the rename of a folder while a file in it is open. A scanner holds one
  for a moment, and a NAS still holds the files of a copy that has just ended
  ([measured](BENCHMARKS.md#a-folder-renamed-right-after-a-copy-on-a-nas)),
  so a folder's rename that is denied is tried again with the delete's short
  retries (Delete, step 4). The first folder that stays denied has a
  permission against it, and the folders after it are tried once, so folders
  that the person may not move cost 200 ms together and not each. No walk runs, except
  into folders that merge: a folder of that name at the destination makes
  the move enter both, rename each child into the existing folder, merge
  child folders the same way, and delete each emptied source folder.
  A selected entry that has not moved yet can stand at the place of another,
  at any depth: `C:\app\app` moved to `C:\` merges into the folder that
  holds it, and has itself at the place of its child `app`. Nothing replaces
  such an entry and nothing merges into it, because its files would be lost
  or would meet those that have not moved yet. The entry that wanted the
  place stays, listed, and so do the folders that hold it
  (`moves::Run::is_unmoved`).
  Prepare counts each merge as it does for a copy (D5). A share can hold
  folders of more than one drive, which its path does not show. Windows then
  refuses the rename (`ERROR_NOT_SAME_DEVICE`), the entry is listed, and Retry
  copies it and deletes the source.
- **Across volumes** it is a copy as the speed settings choose. The thread
  that copied a file deletes its source right after the copy is complete, as
  `robocopy /move` does (`Walk::finish`). The source is deleted only when it is
  still the file that was copied: the same file ID, size and last write
  time as before the copy. FAT, exFAT and the drives of some programs have no
  128-bit ID, so the 64-bit file index stands for it there
  (`Entry::current_identity`). Otherwise it stays and is listed, because the
  Windows engine copies a file another program has open for writing, and
  a program can replace a file by renaming a new one over it. A source folder is
  deleted when it is empty (D3). A cancel takes effect before a file's
  copy is complete or after its source's delete, never between them, so a
  cancel or a failure leaves each file in one place.
  **The move does not wait until the disk has the copy** (owner decision,
  2026-12-28). Windows keeps a written file in memory for some seconds, so a
  power loss within those seconds after a move can lose the files that were
  moved in them, as with `robocopy /move`. Until that day the engine flushed
  each copy (`FlushFileBuffers`) before it deleted the source. That took about
  0.4 ms of each small file however the waits were arranged, and a move between
  two drives then took longer than robocopy's
  ([measured](BENCHMARKS.md#waiting-for-the-disk-in-a-move)). A pause lets each
  thread finish the file that it copies, with the delete of its source. The
  delete itself is F8's (`Disposition::delete_entry`). A file that Windows
  does not let the move open for delete is not copied, so the destination
  stays as it was. For a running program Windows allows that open and
  refuses only the delete itself. The copy is then deleted again, once the
  source is seen to be unchanged, so the same move, run again when the file
  is free, starts from nothing. The copy stays when the source cannot be
  read any more, because it can then be the only one, and when it replaced
  a file, because nothing else is left at that name. So before a Replace the
  move also looks whether a program runs from the source, which Windows then
  does not open for writing, and leaves both files alone.
- **A small file stays open until its source is deleted** (`Walk::is_brief`,
  `Original::Held`), which costs 3 operations beside `CopyFile2`: open the
  source, delete it, close it. The handle of the source lets others read and write it but not
  rename, replace or delete it, so it stays the file that was copied, and only
  its size and dates are compared. For that time, which is short for a file
  below the large-file size, a program that
  refuses to share the file with a delete cannot open the source. A larger file
  is opened again instead, and so is a small one when it is paused halfway,
  because a pause can last for hours.
  Only a source on a disk of this PC is held (`Volume::is_local`). A server or a
  program that makes a drive can let another file take the name in spite of the
  handle, and the delete could then remove a file that nobody copied. Such a
  source is found again by its name and compared by its file ID too.
- **A retry deletes the source folders that it empties,** on one volume and
  across volumes, up to the selected entry and by the rules of a delete's
  retry (`delete_emptied`). It does so after a cancel too, because no list
  names those folders. After Exit, Continue does it.

### Batch rename

`Request::Rename` renames many entries in one operation, for Multi-Rename and its Undo. Each entry has its full path and its new name, which is relative to the entry's folder and may hold `\` and `..`. The engine owns these rules; the dialog checks none of them on the disk.

1. **Prepare** reads each entry's identity (D12) and its volume without following links, and resolves its new path. From 16 entries of one folder on it reads them from one listing of the folder, with their file IDs, and opens only one of them, which shows that the drive lists the IDs that it gives for an open file. A drive that does not has each entry opened. A new path on another volume is a listed failure for that entry.
2. **It never replaces.** With `InUse::Number`, a new path that holds an entry outside the batch, or one that the batch does not move away, gets the first free numbered name, as the preview does. Undo's request uses `InUse::Fail`, which fails such an entry instead.
3. **Order.** An entry is renamed only after the entry that holds its new name has moved away, so a shift such as `1→2`, `2→3`, `3→4` runs from the end. A cycle, such as a swap, moves one entry to a temporary name in its folder first, `~gozler-1` or the next free number; the engine records the name before it uses it. Names are compared by identity, so a change of case is a rename of one entry. An entry inside a folder of the batch, as Search can select both, is renamed before that folder, so the path it was prepared with still leads to it. An entry whose new name that folder holds cannot wait for it, so it gets the first free numbered name, and Undo's entry fails. A new path that goes into a folder of the batch means the folder as it was when the batch began, so the entry still goes into it when the folder has its new name already.
4. **Missing folders** of a new path are created before the entry moves into them, as a copy creates a missing destination.
5. **No device admission** (D14). The progress counts entries.
6. **Cancel** takes effect between two renames. A cycle that has started finishes, so no entry keeps a temporary name. An entry whose rename fails at its temporary name takes its old name back, numbered when the other entry of a swap took it.
7. **The result** lists each renamed entry, as the index of its entry in the request, its old path and the path it got, both where the batch left them: below the new name of a folder that the batch renamed after the entry. Each failure is listed with Windows' error. The dialog finds its rows by the index, because the paths change when a folder of the batch is renamed later.
8. **Saved before the first change,** with each rename and each temporary name. After a crash, Continue renames what is left: an entry at its new path is done, and an entry at a temporary name goes on to its new path; the engine finds each by its identity, and lists one that is at none of them. An entry that the batch renamed before it renamed a folder above it is done below that folder's new name (`renames::windows::moved_along`). Continue plans the temporary names again, so its first rename saves the batch again with those. An entry at a temporary name that Continue cannot place, and each one of a batch that is cancelled after Continue before it ran, gets its old name back as Dismiss gives it. Dismiss gives each entry at a temporary name its old name back, numbered when another entry took it, without replacing anything, and leaves the rest. FAT and exFAT have no 128-bit ID, and the 64-bit index that stands for it there can change with a longer name. After a crash on such a drive, Continue can list a renamed entry as not found, and an entry can keep its temporary name.

D13 needs no change, because a batch deletes nothing.

### Conflicts

Copy/Move captures its policy before preparation and runs without conflict questions.
Settings and the command dialogs share the saved policy; Paste and Drop snapshot
it on acceptance. Late intake cannot change it.

| Policy | Existing same-name file | Second selected entry of one name |
| --- | --- | --- |
| Replace older files (default) | Replace only if the source last-write time is later | Number it |
| Update changed files | Skip equal size/time; replace otherwise, including a newer destination | Number it |
| Keep both | First free numbered name | Number it |
| Skip existing files | Skip and retain source | Skip |

Equal metadata does not verify contents. A skipped move retains its source.
A file/folder mismatch remains a failure. The policy also governs entries
appearing after the destination listing; no-follow placement checks still
protect link targets. Interrupted legacy requests retain an explicitly saved
Replace, Skip or Keep both. A missing legacy choice uses Update changed files
after recovery checks for completed and unfinished outputs.

- Two selected entries never replace each other: on a move that would delete
  one of the person's files, and on a copy the result would depend on the
  order. This holds inside two selected folders with one name, which merge
  when the destination already has a folder of that name: a file there
  created at or after the operation's start is the other entry's copy and
  is treated as the second entry of one name; an older file is the
  person's and gets the choice. A retry treats every file there so, because
  the operation can have written it long before.
- A copy into the entry's own folder gets a number without a question, as
  in File Explorer, because Replace would replace the source with its own
  copy. A share gives a folder a second name, as `\\PC\Data` for `D:\Data`,
  which the paths do not show. So when the two volumes differ and one of them
  is a share, prepare compares the identity of the destination folder with
  that of each folder that holds a source, each opened once
  (`prepare::OneFolder`). A transfer between local volumes asks nothing. Where
  a server gives no identity, the paths alone decide, as before.

### What a stopped operation leaves on disk

| Operation | Stopped by | Leaves |
| --- | --- | --- |
| Copy | Cancel or a failure | the files copied so far and the folders made; the files in progress are deleted. A Continue that is cancelled before it reaches an unfinished file leaves that file |
| Copy | Exit, power loss or a crash | the files copied so far and the folders made, and the files in progress, unfinished at their final names or, for a large Replace, at `name.gozler-part` beside the old file, until Continue resumes them; Dismiss leaves them, and the Interrupted row says so. At Exit the queue's `close()` cancels the run without stopping `CopyFile2`, which deletes its file when stopped, so a Windows-engine file keeps growing until the process ends |
| Copy | A drive or share that went away | the files copied so far and the folders made, and the files that the ring was copying, unfinished as after Exit, which the next run resumes. `CopyFile2` deletes the file that it was copying when it still reaches the destination, except one whose copy was paused and cannot go on |
| Move on one volume | anything | each entry in one place: a rename is complete or did not happen |
| Move across volumes | Cancel or a failure | each file in one place: moved, or still at its source |
| Move across volumes | Exit, power loss or a crash | each file in one place, except the file in progress, which is whole at its source and unfinished at the destination, and the files whose source delete had not run, which are at both: at most one for each thread that copies |
| Delete | anything | the entries not yet deleted |

An unfinished file has the time 1980-03-24 when the ring copied it, or when the
Windows engine's copy ran for more than a second or was paused. Otherwise it has
the time it was last written, because both engines set the source's time last. So
a copy that compares size and date, Gozler's or robocopy's, never takes it for
complete. The mark also counts when it is one hour off (`conflicts::is_mark`),
as a FAT drive shows it after a daylight saving change. One without the mark
that no Continue finishes can stay as a newer file under Update newer. A Replace
of a file below 32 MiB that stops has already deleted or cut the file it
replaces (Copy, step 6).

### The interface

The window talks to one object, the engine's queue. It creates the queue at
start with two things: the file where operations are saved, and a wake
function that the queue calls after each change of an operation's state.
The window's wake function only posts a message (window rule 5) and then
reads the states. It posts only while a flag that the window clears in
`WM_DESTROY` is set, because at Exit engine threads can outlive the window
by up to 3 seconds, and a message to a destroyed window handle can reach a
new window that reuses it.

1. **Prepare** takes the kind (copy, move, synchronize, delete or new folder), the
   speed settings, the sources and the destination, and returns an id at once.
   On a queue thread it applies "What an operation receives" and ends
   prepared, or ended with a typed refusal: a destination inside a source,
   a destination that does not exist, a destination whose identity cannot
   be read, or too little free space for every entry. A selected entry that no longer exists counts as
   "What an operation receives" says. A
   prepared operation holds identities (D12), volume-pair transfers with
   their copy plans and distinct devices, and shared operation-wide
   destination name ownership. A copy or a move takes its items
   and bytes from gozlerd, and a delete takes its items from gozlerd while
   it runs; neither walks to count them (D5), so prepare ends at once; with
   no total, the progress is the count of items done. It keeps no conflict
   counts or list of files (D11). Synchronization instead opens its two roots
   and prepares a comparison; enumeration starts only after device admission.
2. **Submit** takes the id of a prepared operation whose request already
   holds its policy. The queue starts the operation as soon as D14
   lets it.
3. **The operation runs** on its own thread: it checks the free space again
   (Copy, step 3), walks as it copies, applies "Conflicts", and ends complete, cancelled, or stopped
   by a full disk, with the counts of what was done and the entries it
   lists, in the order they happened.

**Edit** changes a copy or a move that has not started
(`Operation::editable`). While the dialog is open the queue holds the
operation (`Queue::edit`), because a copy must not start to a folder that the
person is correcting.

- The hold is a fact of its own beside the person's Pause, which the person set
  for another reason and finds unchanged afterwards.
- A held operation keeps its place and no device, as a paused one does, so the
  operations behind it go on while the dialog stands open. It starts at its
  turn once the hold ends.
- A transfer that it displaced by Run first goes on, because it would stand
  still until the dialog closes. Run first is refused during the hold for the
  same reason, and the operation stays first among the waiting ones.
- Save (`Queue::resolve`) replaces the whole request, with what the dialog left
  out this time, and prepares it again. The operation keeps its id, its place
  and its Pause, and needs no second submit. When prepare refuses the new
  destination, the operation ends as refused and lists its entries.
- Cancel (`Queue::end_edit`) only ends the hold.
- An operation that still prepares can be held too. That stops its prepare,
  which can hang on a share; Save or Cancel starts another one.
- An operation that ran before an interruption or before its location went away
  has changed files, so it is not editable, also while it waits again.

**A listed entry** has its path, the reason, its size when it is a file whose
size was read, and where it was to go: the destination folder, and its name
there when that differs from the source's. The entries that were to go to one
folder share it, because an operation can list 100,000 of them. A file that
the policy left alone says whether the destination was newer or was there for
another reason, because only the engine knows it, at the moment it skips the
file, and the destination can change afterwards.

**Every end that is not complete or cancelled lists something,** because the
list is all that tells the person what is left to do. A copy that found the
disk full lists each selected entry that is not complete, with the reason that
there was no space, also when it was cancelled later. A folder stands for everything below it, so
its files that were copied are in it; a copy of it again finds them done. A
folder that got a number, as beside itself, is listed with that name, because
the rest of it belongs there. A
refused operation lists every selected entry with the refusal, or itself, by
its destination, when it has none, as a paste whose files are gone. A
synchronization lists its source folder. A cancelled operation lists only what
failed before the cancel, because the person chose the rest.

**Each operation's state** is one of: preparing; prepared, waiting for the
submission; waiting for device capacity, with every operation that holds one
of its disks, or for the person, who paused or edits it, with its totals and
the drive it no longer fits on; running;
compared, waiting for explicit synchronization commitment;
ended, with its result; or interrupted. A running operation carries its
counts of items and bytes, the blocks that it read and wrote and the entries
that it deleted (`Running::calls`), how many entries failed so far, its totals,
whether it only renames, whether it
is paused, and its current file. Entries that the policy, a move's own rule
or the dialog left alone are not in the count of failures. An ended operation stays until
the person removes it: `Queue::remove` takes it out with its list, and
`Queue::clear` when it takes the last entry off the list. Both wait until the
window has released it (see "Taken entries"). One that lists nothing is not
saved for the next start. One that was cancelled before it started leaves when
it is released, and so does a
new folder, because the person waits for it and is
told at once. The queue is the one owner of which operations exist.
`Queue::operations()` lists each with its request: the running ones in the
order they started, then the waiting ones in run order, with those that wait
for a drive or prepare again at their place among them, then the rest in
the order they were prepared. A retry is no row of its own: it is listed in
the operation whose files it runs, and a waiting one puts that row before all
others that wait.

**The disks of an operation** stand in its snapshot (`Operation::devices`), one
for each disk and server of each transfer: its name as the person knows it,
whether the transfer reads or writes there, and whether it works there, waits
for its turn, or waits for a drive that does not answer. A paused or stopped
transfer waits, also while its last block still runs. A delete and a rename
have their disks here too, although a delete waits for none. The row of an
operation shows the disks of its retry. The disks were read at prepare, so a
snapshot asks no disk. `Device::blocks` says that a new copy on this disk would
wait for the operation. The Copy dialog gets the disks that its copy needs in
`Facts::devices`, and `Facts::sharing` matches the two, so the dialog names
the operations that the queue would make it wait for and has no rule of its
own.

Snapshots hold a weak comparison reference;
the dialog releases its strong preview through Queue's worker so destroying
a large preview never holds the window.

**Synchronize** compares complete source and destination trees under the same
device grant. It rejects identical/nested roots and unknown or name-surrogate
subtrees. The retained comparison holds source fingerprints and approved
destination-only candidates. It releases its grant for review; explicit
commitment reacquires the devices and uses the existing Update changed files
copy executor, with totals from comparison rather than another daemon read.
Mirror verifies required output before removing extras. Relative no-follow
opens, matched cloud-filter views and chosen-root identity checks prevent
unknown or redirected output from authorizing deletion. Candidate removal
checks source absence and unchanged identity/metadata on the same handle it
deletes; extra folders are removed only if empty. It never recursively deletes
new children. Failed required copies or cancellation prevent starting the
deletion phase. On a share each open is a round trip, so the comparison lists
the folders of a root on several threads, and Mirror
removes the extras of one depth on several threads: as many as a delete uses,
and one when the destination is a drive that seeks (`Root::threads`). The
source answers one lookup for each extra, in a folder that is open, so its
drive does not limit them. Each extra still gets every check. These are
point-in-time checks; ordinary copy remains path-based and does not lock
intermediate names. Overall synchronization progress uses processed entries,
including approved deletions; current-copy progress still uses bytes.

**Pause** closes an operation's transfer gates. Each transfer keeps its
grants until its workers and native I/O are quiet, then releases them.
Resume requests fresh admission. Cancelled work cleans up at once, without
fresh admission. Never-started work needs no worker.
The ring pauses between blocks; CopyFile2 pauses through its native return;
other workers pause between entries. Shared destination initialization
publishes before releasing its initializer's grant, so it does not pause;
waiting consumers are idle and reacquire their gate before returning.

**The current file** is a file that the operation copies now, with
its destination, its bytes copied and its size; for a delete, the entry
being deleted, with no destination and 0 for both. With several workers it
is the one that was shown before, until its copy ends, and then the largest
that started beside it (`Shown`), so its bar does not jump back to 0%.

**Taken entries.** The queue gives the sources of the deletes and moves
that wait, run or ended, and of the renames that ended, and which of them
ended. A rename that waits or runs takes nothing, so each row stays until it
has its new name. A path is taken when it
equals or is below a source of a waiting or running one, or of an ended one
that the list keeps, compared as Windows compares names, ignoring case. The
window asks this, and nothing else, to leave those entries out of the panels
and show them struck through, in grey, in the search results.
Each list keeps the ended operations it still needs
("The person never waits for the disk"): a
folder panel keeps an operation whose end makes it read its folder
again until its first complete listing started after the end, because the
change notifications and the end arrive in no fixed order; a search list
keeps an ended operation only when, at its end, the operation takes a row
of the list's fetched results, and then until its next search, because
gozlerd applies a large delete's journal records for some time after the
delete.
The window releases an ended operation when no list keeps it
(`Queue::release`), and its entries are then not taken any more.
This display rule on the original path text creates no scheduler dependency.

The test runs for every row Windows paints, about 50 rows per paint, so it
must not compare a row with every taken path: 100,000 deleted rows would
cost 5 million compares per paint. The queue keeps the taken sources in a
hash map from each folded full path to the operations that take it, and a
row is taken when its folded path or one of its parent paths is in the map
for an operation that takes it from that list. A parent path is looked up only
when a taken path has its length, so most rows need one or two lookups.
At each wake the window takes a snapshot of the map (`Arc`), so a paint
never waits for the engine's lock while a worker holds it, and decides from
that snapshot which lists keep each operation that ended.

**Identity comparisons** use a trie for selection deduplication,
entries below another selected folder and destinations inside a source.
The same trie tells the Queue whether two operations use the same files
("Device admission").

**Cancel** takes an id. **Cancel all** atomically cancels every accepted
copy, move and synchronization, including pending source intake, before scheduling other
work; ordinary Delete and dormant Interrupted work are independent.
A cancelled operation ends for the person at the press (**Owner ruling**,
2026-12-25: nothing blocks). The queue shows it as ended, with `End::Cancelled`
and what it did until then, and the window shows nothing of what its threads
still do: they end, and the unfinished file is removed, when the drive answers.
Until then the operation keeps its files taken, so a new operation on them
goes after it, and a wait for it names the drive that does not answer
(`State::Waiting::silent`) instead of the cancelled operation. Its whole end
then takes the place of the first one: it adds what failed, also from before
the press, because the workers hold their lists until they end. Removed and
released meanwhile, it leaves the rows, and leaves the
queue at its whole end unless that lists something; then its row comes back
with the list, as an operation that ended before. A cancelled transfer that
has not ended keeps its turn on no disk that answers (`Part::look`). If the
person exits before the drive answers, the operation stays saved and is
Interrupted at the next start, because its unfinished file is still there.
A running one stops within one `CopyFile2` chunk (its callback returns
`COPYFILE2_PROGRESS_CANCEL`), one ring block, or one delete and its 200 ms of
retries. A `CreateFileW` blocked on a share that stopped answering is ended
with `CancelSynchronousIo` on its thread, as `gozler_winfs`'s
`cancel_synchronous_io` does for gozler's other blocked calls. Some drivers
cannot cancel a call, WinFsp's for example, and `CancelSynchronousIo` itself
then returns only when the drive answers. So the queue calls it on a thread of
its own and not under its lock, and the other operations go on. A read in
flight inside `CopyFile2` is overlapped (its page says only the low free
space mode uses no overlapped I/O), so it waits for the share's timeout.

**Continue after Cancel.** An operation that was cancelled after it started
can go on with the rest until the window closes (`Operation::can_continue`):
a copy, a move, a synchronization or a delete, but no rename and no retry. It
keeps its id, settings, choice and place, and runs again as an interrupted one
does ("Interrupted operations"). A press while its threads still end shows it
as preparing at once, and it goes on when they have ended; Cancel takes that
press back. What the cancelled run listed gives way to the list of the next
run. While a retry of it is unfinished, it cannot continue, because both would
write the same files.

**One queue per user session.** Only the window that owns the
single-instance mutex creates a queue. Another window, which Gozler opens
when "Allow only one window at a time" is off (DESIGN.md, "Window
lifetime"), offers no file operations, as it shows no tray icon: two queues
would replace each other's saved file, and an interrupted operation would
then be missing at the next start.

**Saved operations (D19).** Before a running operation changes its first
file, the queue writes its kind, its speed settings, its sources, the entries
that the dialog left out, its
destination, its conflict choice and the time it first started to the saved
file: to a temporary file, then renamed over the old one, as `ui.json` is
written. The start time comes from `GetSystemTimeAsFileTime`, which never
runs ahead of the clock that stamps files, and Continue keeps the first
run's. It removes the operation when it ends, cancelled included, unless the
operation still lists entries (see "Reports" below).
A waiting operation is not saved, because it has changed no file. The
operation's own thread, and for a removal the window asked for, a thread
of the queue, writes the file, because the file lists every source of
every saved operation and the window's calls wait for no disk write. A
failed initial save refuses only a batch rename, whose record names the
entries that stand at temporary names. Any other operation runs, because
without its record the person cannot continue it after a crash, but loses no
file; and on a full system drive a refusal would stop the delete that makes
room. The next save tries again. A failed removal is reported without reducing the count of successful file operations.
A cancelled operation stays saved until it has ended, because until then it
can have an unfinished file. When Exit comes first, the next start shows it
as Interrupted. Exit keeps the process alive for the background persistence
result, also when setup ended the message loop first. When the queue is
created, each saved operation becomes an interrupted one.

**Reports.** An operation that ended and still lists entries stays in the saved
file, under the key `ended`, with its kind, destination, policy, settings, end
and counts. A version without reports ignores that key, so it does not offer
the operation as interrupted. The entries it was for and the entries it lists
are in a file of their own beside the saved file, `operations-report-….json`,
which the saved file names, because the saved file is written whole each time
any operation starts or ends, and a list of 100,000 entries in it would delay
every later copy.

- A thread of the queue writes the report when the operation ends, before its
  end shows, and again when the window takes entries off its list, so a
  cleared entry does not come back. When nothing is listed any more, the
  operation leaves the saved file, and then its report is deleted.
- The report is written before the saved file that names it. A crash between
  the two leaves an unused file, never a name without its report.
- An operation whose report is missing, malformed or larger than 256 MB loads
  as an operation that lists its report as the entry that could not be read, so
  the person sees that it did not finish and can clear it.
- A destination that the person typed, and that was refused before prepare
  decided whether it is a folder or a new name, is saved as it was typed.

**Retry, Replace and Keep both.** `Queue::retry` runs listed files of an ended
operation again. A copied or moved one goes into the folder and under the name
that its row holds. The list is the only record of what was not done, so in
every doubt a file stays on it.

- **A retry is an operation of its own that names its parent,** the operation
  that lists the files. It has its own request, settings, cancel, pause,
  progress and saved entry, and the parent stays ended meanwhile.
  `Operation::retries` shows it inside the parent's row, and Cancel, Pause,
  Continue and Dismiss of the parent reach its retries.
- **`Request::can_retry` says what can run again.** Replace and Keep both take
  only files that a rule kept or that a move left at its source, because on a
  file that failed Replace could write over one that no rule compared. Retry
  takes only the others, because the rule would keep those files again. A file
  too large for the drive's file system, an unfinished file at the destination
  and Gozler's own saved file never run again.
- **A delete** takes Retry for each entry that it can recognize, by the rules
  under "Delete".
- **A synchronization** runs its files again as a copy with Update changed
  files, so its retry deletes nothing. The extras of a Mirror do not run again,
  because the person approved their delete for the folders as they were, and
  neither does a synchronization that was refused or that found the disk full,
  because it needs a new comparison.
- **A batch rename** has no retry. Undo reverses the entries that the batch
  itself renamed, so it would leave out those of a retry. Start! tries the
  failed rows again while the dialog is open.
- **A file leaves the list only when the run names it as ended**
  (`Rerun::merge`). A cancel, a refusal, a full disk or Exit names none that it
  did not reach, so those stay. What failed again takes the place of its old
  row, and a folder that ended takes the rows in it along. The outcome of the
  ended retry lists only what failed in it, so the window can tell the person
  of the new failures alone.
- **Retries of one operation run one after the other,** because two at once
  could write one file, each with names of its own. A second press leaves out
  the files that an unfinished retry has, and Clear leaves them on the list.
- **One lock orders the changes of a list** (`Shared::listing`). Clear, a press
  and the end of a retry each work on up to 100,000 rows outside the queue's
  lock, and without that order one would undo the other.
- **A retry never replaces the copy of another selected entry.** It compares
  the first name below the destination with those of every entry that the
  person selected for the parent, also when only one of them runs again. The
  row of an entry that got a number, because another one had its name, holds
  the numbered name, so its retry does not write over the other one
  (`conflicts::listed_name`).
- **What arrived before a full disk is found by size and time,** by the rule of
  Continue, but only inside a folder: a file that the full disk stopped was
  deleted. For every other file a close time proves nothing, because the rule
  may have kept it for just that difference. The time that the parent started
  is never used, because a file that the person made there since then would
  pass for an unfinished one.
- **A retry is saved under the key `retries`,** with its files and the name of
  the parent's report. A version without retries ignores the key, so it never
  copies the files into the destination itself. A damaged entry loses the retry
  and not the list. When a retry ends, the parent's report is written before
  the retry leaves the saved file, so a crash in between offers the retry
  again, which finds its files done.
- **Continue uses the retry's own start,** by the rules below, with two
  differences: size and time must be equal exactly, and with Keep both the file
  at the plain name is never taken for the copy, because it is the file to
  keep.
- **After Dismiss, or a cancel while a drive is away,** an unfinished file can
  stay at the destination. The rows keep the time from the start of the retry
  to that moment (`Before::unfinished`), so the next retry finishes a file
  written in it instead of keeping it as the person's newer one. A file that
  Continue was to resume but could not, such as one whose source is locked,
  is listed with the time from the first start to then, for the same reason, and
  so is every row of a Continue that the destination refused.
  Dismiss doesn't delete the file, because it can be the person's, and the
  drive can be gone.

**Retry as administrator.** `Queue::retry_as_administrator` runs the files that
Windows denied (`Request::needs_administrator`) in a second process of this
program, which has administrator rights and no window
(`queue/administrator.rs`). `docs/SECURITY.md` says how it is protected.

- **To the queue it is a retry like any other.** It names its parent, holds
  its drives, is saved under `retries` and ends through `Rerun::merge`. Only
  its work differs (`Work::Administrator`): the process prepares and runs the
  files with this engine and returns the end, the rows and the entries that
  ended.
- **Windows asks while the retry prepares,** when it holds no drive, so the
  copies go on while the question is open. So do the other retries of the
  same operation, because nobody may be there to answer. Once the person
  allowed it, the process waits until no other retry of that operation runs,
  because two could write one file, and then for its drives.
- **When there is no report, nothing counts as done.** After a refused
  question, or when the process is killed, every file stays listed as it was,
  with its `Stayed`. After a kill the rows also keep the time of the run, by
  which the next retry knows an unfinished file.
- **Pause and Cancel go over the pipe.** Pause closes the gate of the process,
  and the drives are free once its workers are quiet. While Windows' question
  is open Pause only keeps the retry from starting, and Cancel ends the retry
  but cannot take the question back; a process that starts after it finds no
  pipe and ends.
- **Exit closes the pipe, and the process stops.** The retry stays saved.
  Continue asks for permission again.
- **A drive that goes away ends the retry** instead of making it wait, because
  Windows' question would otherwise come back by itself later.
- **Files on a server are left out,** also behind a mapped letter, and so is an
  entry whose typed destination was never decided. The ordinary retry takes
  them.
- **The ring copies every file,** whatever the speed settings say, because
  `CopyFile2` follows a link that takes the name of a new file. Links and
  encrypted files still go to the Windows engine.
- **Its free-space check does not know what other operations will still
  write.** A disk that fills stops it as it stops any copy.

Synchronization saves only roots and Mirror intent, never the approved
deletion list. Continue makes a fresh comparison for explicit review and
commitment before further changes. Copy/Move retain the recovery rules below.

- **Continue** prepares and submits it again with two more rules, which its
  prepare applies while it counts, from the destination listing it reads
  for conflicts, so that a file found done counts no bytes and an unfinished
  file counts only what it lacks: otherwise a 100 GB copy that crashed at
  90 GB on a drive with 120 GB free could not continue.
  - **Done:** a file at the destination's final name, or at one of its
    numbered names where the run can have given it one (Keep both, a copy
    into its own folder, or another selected entry of its name), with the
    source's size and last write time. A time that the destination's file
    system rounded, to 10 ms on exFAT and to 1 or 2 seconds on FAT, is the
    source's (`conflicts::time_there`). The time itself shows that, so this also
    holds for a USB stick behind a router, which calls it NTFS. Times one hour
    apart are equal too, after a daylight saving change.
  - **Unfinished:** a file there that a copy began and did not finish. It is
    no reparse point (Copy, step 7), and no other selected entry has its name,
    because it could then be the other's. It is resumed (D10), never put to the
    conflict choice. A copy that ran for a second or more marked it (Copy, step
    5). A shorter one left no mark, so Continue looks at each file that has the
    source's size, or none, and that was last written since an hour before the
    operation started, because the clock of a server can differ. It reads that
    file: a copy that a crash cut holds in each page of 4 KB either the
    source's bytes or zeros (`copy::cut::is_cut`). A file that holds anything
    else is the person's, such as a finished copy that they edited, and goes to
    the conflict choice.
  - **A folder copied into its own folder** goes on in the numbered folder
    that was created while the interrupted run ran (`made_folder`). When there
    are several, any can be another operation's, so the copy starts again
    under a new number.
  - An operation saved before the start time was recorded finds no file
    unfinished; every file that is not done goes to the conflict choice.
- **A continued move never replaces a file that it may have moved there,**
  because the source of that file is gone and the file is the last copy. The
  next one that wants the name gets a number instead. An entry that is gone
  still counts as one of its name, for two selected files or folders of one
  name. For `README.txt` and `Readme.txt` of one folder, which Continue cannot
  see were two, the file at the name decides: one that changed since an hour
  before the operation started can be the operation's. FAT keeps no time of a
  change, so there the creation time decides. A file of the person's that
  changed in that time also stays, and nothing is lost.
- **A move that runs again compares a file found done,** at Continue and in a
  retry, because the earlier run can have ended between the copy and the delete
  of its source. When the bytes, the other streams and the extended attributes
  are equal, the source goes (`copy::cut::is_whole`). On a volume that keeps
  no alternate data streams (`TargetVolume::streams`) only the bytes are
  compared, because Windows copies a file there without them. The file at the
  destination is only read, because it can be the person's own. The creation
  time does not decide: a copy that replaced a file has that file's, and a
  server's clock can be behind. Only a file that was created since an hour
  before the operation started is Continue's own, and is resumed when it is
  not whole but holds what a cut copy leaves (`Walk::finish_own`). Every
  other source of a file found done stays and is listed, because equal size and
  time are a guess. So does the source under Skip, unless the file was created
  since an hour before the operation started, because the person chose to keep
  the source of a file that was there before, and one whose name another
  selected entry has. When both paths lead to one file, as through two shares,
  it stays too. Windows can tell that only where it knows the disk, so between
  two servers or drives of programs, which can show one folder twice, every
  source of a file found done stays.
- **Dismiss** removes it.
- The file's keys are a saved format: an older entry that lacks a key keeps
  its old meaning, as `AGENTS.md` asks of the wire.

**Rename and new folder** retain their existing engine calls. Same-volume
moves, standalone rename, ordinary Delete and New folder bypass admission;
standalone rename refuses an unreadable source identity.
Rename uses MoveFileExW without replacement and New folder uses
CreateDirectoryW, so an existing name is refused.

**Progress** is atomic counters of bytes or entries and the current file,
which the window reads about twice a second. A file the run counts without
copying it, such as one that Continue finds done or one it skips, adds its
bytes to a counter of their own, so the progress reaches the total and the
speed counts only the bytes copied. The window never shows more done than
the total, because gozlerd's total can miss entries, such as those a
delete removed before gozlerd answered.

**Threads.** The queue owns every engine thread: one for each preparing or
admitted transfer, and the workers of each transfer, which are scoped threads
that the run creates and joins. Dropping the queue cancels every operation
and joins every thread, so no engine thread outlives it. At Exit the window
signals the operations to stop and waits off the window thread for recovery
state to be written; the process does not join all engine workers. An
operation that had not ended stays in the saved file
and shows as Interrupted at the next start, which is the truth. The process
keeps its single-instance mutex until it ends, because a second Gozler
started earlier would read and rewrite the same saved file.

**Handles.** Every handle the engine opens shares delete, so its own handles
never make a delete fail. TinyTorrent2's mark writer opens without
`FILE_SHARE_DELETE`, and a delete of the same file then fails.

### Where the code goes

- **`gozler-winfs`:** every Win32 call, as safe functions: open an entry
  relative to a folder handle, list a folder, delete one entry, rename,
  `CopyFile2` with a progress closure that can cancel, clone a file's blocks,
  create a folder from a template, the final path, a volume's class and
  disks and free space, and the ring's unbuffered, overlapped reads and
  writes, sparse ranges and backup streams. An overlapped read or write owns
  its buffer until the I/O completes, and waits for that completion when it
  is dropped, because Windows writes into the buffer until then.
- **`gozler-core`:** the `FileFullDirectoryInfo` parser, and the parser of
  `BackupRead`'s stream headers (`WIN32_STREAM_ID`), each with a
  test that malformed bytes return an error, because `gozler-winfs` parses
  nothing. `deny.toml`'s list of `gozler-core`'s dependents gains
  `gozler-fileops`.
- **`gozler-fileops`:** everything in this section. No `unsafe`, no window code.
  Its decisions (the numbers for Keep both, which file is unfinished, nested
  selections, a destination inside a source, device admission, taken paths,
  the method for a pair of volumes, the ring's block plan) build and test on
  every OS; the disk work is Windows only.
- **`gozler-ui`:** the window that this document describes. It
  shows the queue's states and decides nothing about which
  operation waits.

The engine is a crate because `gozler-ui` is a binary only: the measurement
program and the engine's tests on real folders need a library.

### Windows behavior checked once

Each Win32 case below ran once, with its result here; a case not run is
in the engine's checks of [After install](plans/ui-after-install.md).

- The ring can set the true end of file on its unbuffered handle (stage C,
  run once on 2026-10-19 on the owner's Dev Drive, to 12288 and to 10000
  bytes). The ring still sets it on the handle that copies the streams, as
  AngelCOPY sets it on a reopened handle, because that handle is opened
  for the streams anyway.
- What one listing per destination folder costs on a share. After install
  times a small-file copy to a share.
- `CopyFile2` and an interrupted copy (D10), run once in stage E on
  2026-10-20, 4 GiB, unbuffered, `ioDesiredSize` 32 MiB:
  - A process that ends during the copy leaves the destination at its full
    size, because `CopyFile2` sets the size first, with a creation time
    when the copy started and a last write time when the process ended. So
    the done rule never matches it. On 2026-12-24, in every killed copy each
    4 KB page held the source's bytes or zeros, on NTFS, on a fake hard disk
    and on a fake share.
  - The mark: a last write time set through the destination's handle in the
    progress callback stays until the copy ends, on NTFS and on a share, also
    after a pause. Windows keeps it only from the writes of the handle that set
    it, so each further stream and a resumed call set it again.
  - The progress callback's STOP and CANCEL both return
    `ERROR_REQUEST_ABORTED` and delete the file; PAUSE returns `S_OK` and
    copies the whole file. So Exit does not stop `CopyFile2` (What a
    stopped operation leaves).
- The compare's speed against a copy, stage E on the owner's SSD with a
  1,600 MiB file: 1.11 GB/s against 0.41 GB/s (`docs/BENCHMARKS.md`). Not
  measured on a hard disk, where the compare reads two files on one disk.
- No test cuts the power. Stage E's tests build each interrupted state
  directly: a prefix, a zero tail, a zero block inside, a changed, grown
  and shrunk source, a link at the name, and two entries with one name.

- ReFS accepts `FILE_DISPOSITION_FLAG_POSIX_SEMANTICS` (stage A, run once on
  2026-10-19, Windows 11 25H2 build 26200, the owner's Dev Drive): with
  "ignore read-only" it deleted a file, a read-only file and an empty
  folder, as NTFS did, so D1's fallback is not taken there. An older ReFS
  that refuses it takes the fallback.
- A share refuses `FILE_DISPOSITION_FLAG_POSIX_SEMANTICS` with
  `ERROR_INVALID_PARAMETER`, so a delete there takes D1's classic delete
  (stage A, run once on 2026-10-19 through `\\localhost\C$`). The delete
  opens ask for no `SYNCHRONIZE` and no synchronous I/O, so that a file
  whose own permissions grant nothing is still deleted through its
  folder's `FILE_DELETE_CHILD`. Over the share, on those handles, the
  refused POSIX call, the `FileBasicInfo` query and set, and the classic
  delete all completed: stage A's delete tests passed with their folders on
  the share, a read-only file, a held file and a file that grants nothing
  included.
- That `GetFinalPathNameByHandleW` with `VOLUME_NAME_DOS` gives one path for
  one share folder reached two ways (D12). After install.
- `CopyFile2` copies a file that another program has open for writing,
  when that program shares reading, as a log writer does; it fails with
  `ERROR_SHARING_VIOLATION` only when the writer shares nothing (stage B,
  run once on 2026-10-19). The Windows engine does nothing about it, as
  File Explorer and robocopy do not: refusing such a file needs one more
  open of every file, without the write sharing, held through the copy.
  The ring refuses it, as "The ring engine" says, and to a share gives it to the
  Windows engine.
- How `CopyFile2` copies links, run once on 2026-10-19 without elevation,
  with Developer Mode on (the owner's machine has it; turning it off is not
  the engine's to do):
  - A folder junction with `COPY_FILE_OPEN_AND_COPY_REPARSE_POINT`: refused
    with `ERROR_ACCESS_DENIED`; with `COPY_FILE_DIRECTORY` added, copied as
    a junction to the same target.
  - A folder symbolic link: with `COPY_FILE_OPEN_AND_COPY_REPARSE_POINT` and
    `COPY_FILE_DIRECTORY`, an empty folder, without the link; with
    `COPY_FILE_COPY_SYMLINK` and `COPY_FILE_DIRECTORY`,
    `ERROR_PRIVILEGE_NOT_HELD`.
  - A file symbolic link: with `COPY_FILE_OPEN_AND_COPY_REPARSE_POINT`, a
    plain file holding its target's data; with `COPY_FILE_COPY_SYMLINK`,
    `ERROR_PRIVILEGE_NOT_HELD`.

  Developer Mode does not let `CopyFile2` create a symbolic link without the
  right. Not run: a symbolic link copied by an elevated Gozler, which holds
  the right, and Developer Mode off. After install.
- A share refused every link (2026-12-04, Developer Mode on, not elevated):
  PowerShell's `New-Item` made no file symbolic link ("Access is denied"), no
  folder symbolic link and no junction on a mapped share, where all three
  work on `C:`. Copying a tree of source folders to the share listed 1,067 links:
  `ERROR_PRIVILEGE_NOT_HELD` for the symbolic links, `ERROR_UNTRUSTED_MOUNT_POINT`
  (448) for a junction, and, on a second run, `ERROR_ALREADY_EXISTS` for each
  folder link, because the failed copy had left an empty folder at its name.
  Not run: `create_symlink` on `C:`, the removal of that folder, and a copy
  of a link to a share that refuses it, which lists each link with Windows'
  reason. After install.
- `GetStorageDependencyInformation` names the volume that holds a virtual
  disk's file without administrator rights, on a volume opened with no access
  rights (2026-12-23, the owner's Dev Drive, a VHDX on `C:`). It took under
  1 ms. `FSCTL_QUERY_DEPENDENT_VOLUME` fails there with
  `ERROR_INVALID_FUNCTION`. Not run: a file on a share, a differencing disk,
  and a virtual disk inside another.
- `GetDiskFreeSpaceExW` takes a folder path with the `\\?\` prefix and a
  trailing backslash, locally and as `\\?\UNC\localhost\C$\...` (stage B,
  run once on 2026-10-19), so the free-space check reads the destination
  as the copy writes it.
- `COPY_FILE_NO_BUFFERING` does not stop `CopyFile2`'s own clone within
  one volume that can clone blocks (stage D, 2026-10-19, the owner's Dev
  Drive): 20 files of 64 MiB with the flag copied in 0.14 s, so the Windows
  engine keeps the flag there. That clone cost 0.22 G CPU cycles against
  the ring's 0.36 G, both under 0.4 s; the ring keeps its own clone (D20),
  which works on every Windows version.
- `FSCTL_DUPLICATE_EXTENTS_TO_FILE` (D20), run once in stage C on
  2026-10-19 on the owner's Dev Drive (ReFS, 4 KB clusters), through the
  ring:
  - It takes a range rounded up to a whole cluster past the true end of
    file: a file of 33 MiB + 333 bytes and one of 6 GiB + 12345 bytes, the
    second in two ranges, cloned in 20 ms to 1 s and matched byte for byte.
  - A sparse 64 MiB file stays sparse, with 139264 bytes allocated.
  - The end of file set before the clone on a destination that is not
    sparse takes the whole size from the free space; `CopyFileExW` and a
    clone into a destination marked sparse whose mark is then cleared take
    the same 6.2 GB for the 6 GB file. A destination marked sparse takes
    4 KB.
  - With 5.2 GB free, the end of file of a 6 GB destination that is not
    sparse fails with `ERROR_DISK_FULL`. `CopyFileExW` then still clones
    and leaves its copy sparse; clearing the ring's sparse mark fails with
    `ERROR_DISK_FULL`, and the ring keeps the mark, as "The clone" says.
  - ReFS reports space freed by a delete up to about a minute late.
- Whether the parallel walk is slower than one walker on a hard disk.
- Every speed claim of D2 and D7 to D9 between two disks, on a hard disk,
  a USB drive or a share. Stage D measured them on one SSD
  (`docs/BENCHMARKS.md`); the rest is in the engine's checks of
  [After install](plans/ui-after-install.md).

## Not planned

Each of these waits for a concrete need:

- Content search: `rg` does that.
- Paging: es's `-viewport-offset` and `-viewport-count` are unknown options (exit 6). The pipe protocol keeps its `offset` field for other applications.
- EFU file lists, playlists, bookmarks, macros, and the size and date format menus.
- In the window: search and run history; an order that follows the new values of files that still match at once, for every sort, because each such change would send the first chunk again where the tick reads only the rows on screen (`F5` searches again; the timer updates visible values, updates the rows when the files that match change, and searches again while the rows are sorted by Writes or Written, see "Results list"); the other hard links of a file, because no search finds the entries of one file ID; and right-to-left languages, because no such catalogue is planned (see "How normal changes land").
- In Commander mode: a command line under the panels, as Norton Commander had, because Windows Terminal does that; counting a folder's size by walking it on a drive that gozlerd does not index, because the person never waits for a count; searching inside files' contents, because gozlerd indexes names; archives as folders and FTP; thumbnails and other views than the report list, and choosing the panels' columns; a splitter between the panels; and, beyond the owner's list, selecting by pattern and inverting the selection (`Num +`, `Num -`, `Num *`), swapping the panels (`Ctrl+U`) and the sort keys (`Ctrl+F3` to `Ctrl+F6`).
- In the Viewer: selecting part of a file in Hex with the mouse or the keys, images, printing, and regular expressions in Find, which over bounded reads need an engine of their own.
- A speed limit for a file operation.

These do not fit gozler:

- A second command-line grammar beside es's: `/NAME:value` options, `/F`, `/D`, `/EXT:` and `/NOT:` lists, `AND`/`OR`/`NOT` keywords, and exact-path lookups keyed on a trailing separator.
- Accessed dates: Windows can turn their updates off (`NtfsDisableLastAccessUpdate`), so they can mislead.
- A scheduled-task install: gozlerd is a service.
- Appearance settings in the window, such as fonts, colors, size and date formats and editable menus, and polish such as Mica, a custom title bar, custom-drawn buttons or taller rows: the owner wants Windows and File Explorer to decide the look, polish that needs a paint routine for every state costs more code than it gives, and a list at Windows' compact height shows more results.
- Rename in Search's list: Open file location gives File Explorer for it.
- A window that starts as administrator by itself: only the service needs administrator rights, so the window asks for them only for a folder that Windows refused (see "A panel"). One main window serves a session unless the person allows more (see "One window per user session, unless the person allows more"); the Viewers have separate top-level windows; transfers stay in the main window.
- Staging all output before printing it: exit codes 2 and 7 already mark a late failure.
- Saving the index between runs: the file would keep every name on the volume on disk after gozlerd stops, where backups and disk images copy it, and a damaged or planted file could be served as `live`. One MFT pass already builds a volume of 2 million entries in about 10 s.

## Golden corpus

The golden corpus records what gozler prints for a set of command lines over fixed data, so a change that alters behavior fails a row. The search corpus (`gozler-core`, `escompat::corpus`) runs each command line through `parse_argv` and `build_search` into the search the daemon runs, `query::ResultRows` and its pages or `query::search_totals`, over a fixture index. The output corpus (`gozler-core`, `output::results::corpus`) prints a fixed result set through `ResultWriter`, which `gozler` and the window's Export both write through, in each output format. Dates render in UTC, so every row passes in any time zone.

goz v0.2.0 returned a wrong answer that looked valid, or hid a limit, for each command line below. A corpus row or test marked `Bug N` keeps bug N fixed.

| # | Command line | goz v0.2.0 | gozler |
| --- | --- | --- | --- |
| 1 | `gozler C:\repo\docs\testing.md` | nothing, because paths were matched without the drive | that file: a drive path is a path term |
| 2 | `gozler dm:today`, or any unknown function | nothing: searched as text | the function, or exit 4 for an unknown one |
| 3 | `gozler /a-d report` | nothing: `/a-d` searched as text | files only |
| 4 | `gozler report -n 20` with 300 matches | 20 rows, exit 0, no sign of more | the same rows, a warning, exit 10 |
| 5 | any query while a volume indexes | results and a warning, exit 0 | the same, exit 2 |
| 6 | `gozler report -size -dm` | paths only | size and date columns |
| 7 | `gozler -help` | exit 6 | the help, exit 0 |
| 8 | a pipe server that fails the trust check | exit 9, es's code for no results | exit 3 |
| 9 | `gozler docs/agents/testing` | nothing | the same matches as with `\` |
| 10 | `gozler 'path:"C:\Program Files"'` | searched as a name | quotes delimit a function's value, and a quoted term with a separator is a path term |
| 11 | `gozler "*\docs\*"` | nothing: wildcards matched names only | a wildcard with `\` matches the whole full path |
| 12 | `gozler size:0..` on `C:` | 627 fewer files than `gozler file:`: names of hard-linked files had no size or date | each name of a hard-linked file gets its size and date (issue #6; issue #47 holds the check on a live `C:`); the corpus pins that a file with an unknown size never matches `size:` |
