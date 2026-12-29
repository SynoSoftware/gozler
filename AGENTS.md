# gozler

gozler finds files instantly on Windows NTFS and ReFS volumes, and its window
copies, moves and deletes them at full speed. An elevated daemon (`gozlerd`)
indexes the MFT, or walks a ReFS volume's folders, and serves queries over
`\\.\pipe\gozler-v1` to a command-line client (`gozler`) and to the
window (`gozler-ui`). The window's engine (`gozler-fileops`) does the file
work with the person's own permissions. Each crate's `lib.rs` or `main.rs`
opens with a doc comment that explains its design; read it before you change
the crate.

## Read for the change

- `docs/DESIGN.md` describes how gozler works now and why. It is too long to
  read whole, so read the sections for your change;
  `git grep -nE '^##+ ' docs/DESIGN.md` lists them. Read "Command line" and
  "Exit codes" before you change command-line behavior, output or exit codes,
  and "The client parses, the daemon evaluates" before you change query syntax.
- `docs/plans/` sets where gozler is going and outranks filed issues. Each
  plan says when it is scheduled, so read the plans before you act on an
  issue. Read `docs/PLANNING.md` before you write or change a plan. When a plan is done, its rules move into `docs/DESIGN.md` and the
  help, and the plan is deleted, because a finished plan read as current
  misleads.
- `docs/WRITING.md` says how the help, the messages, the exit-code meanings,
  the window's text and the release notes in `docs/WHATS-NEW.md` read. Read it
  before you change any of them.
- `docs/COMMENTS.md` says when code earns a comment and what a doc comment
  holds. Read it before you add, change or review a comment, and check every
  comment your diff adds against it before you finish.
- `CONTEXT.md` holds the vocabulary. Use its words.

## Common sense before asking

Look at the actual problem and its purpose; often the answer is then obvious.
If it is not, reason through what each person affected needs, and choose the
most sensible solution. Ask the owner only when a meaningful ambiguity remains
that you cannot responsibly resolve yourself.

## Everything and es.exe

**Owner ruling: Everything is inspiration, not compatibility.** gozler takes
an option name, a query term or a behavior from Everything, es.exe or
upstream goz when it serves a gozler user, and does better wherever it can.
It already departs often: it shows colored help, and run without arguments it
prints a short help instead of every file. Compatibility with another
product is never a reason by itself.

**Owner ruling: an early decision is not a contract.** gozler is work in
progress, and the owner is its only user. When a decision made before the
case was foreseen gives a worse result, do the better thing in the change at
hand and update `docs/DESIGN.md` and the help with it. This is not a reason
to refactor beyond the change: leave sound decisions alone.

## The window

**Owner ruling: established behavior first.** Search behaves as Everything
does, and Commander mode as Total Commander and Norton Commander do. Where they
say nothing, the window behaves as File Explorer does and as Nielsen's
usability heuristics and Microsoft's Windows design guidelines say. People
already know that behavior; a different design names what the person
gains. For example, a command that takes the person to another mode, folder
or dialog first checks that the destination opens; when it does not, the
person stays where they were and is told why.

**Owner ruling: the window never lags.** Gozler exists because Everything
becomes unresponsive. If Gozler becomes unresponsive too, it has no reason to
exist. So a wait in the window is a defect to remove, never a limit to
document: find what the slow step reads, and use what the index already holds
instead. When the task at hand cannot fix such a wait, file it at once as a
GitHub issue (`gh issue create --repo SynoSoftware/gozler`), so it is never
lost. This holds for a wait that was measured and for one found or suspected
while reading code, such as in a review. The issue names the slow step and
what it reads, and says whether its cost was measured or is suspected.

In code, slow work runs in the background through one owner. A call that can
wait on a disk, the network, the service or another program, and a pass over
more items than the owner's inline size, run through `core::work`,
`win::work` and `app::work`, which decide cancelling, what a slow task shows
and what happens at exit. Read "Window rules" and "Shared code" in
`docs/DESIGN.md` before you add such work. A thread written beside that owner carries its own copy of
those rules, and a call left on the window's thread is how the window freezes
on a dead share. Domain engines keep their own workers, scheduling and
recovery. Messages to a control stay on the window's thread, which owns it.

**Owner ruling: the window never flashes.** A state that shows for a moment
and is then undone is a defect, because the person sees the window jump for
no reason. Examples: a list disabled for the milliseconds a fast rule takes,
buttons dimmed for that time, a busy text or Cancel shown before the work is
slow, a control hidden and shown again, or a list cleared and refilled. Busy
text and a progress bar show only once the work has run for
`core::work::BUSY`, a control is disabled and Cancel offered only once it is
slow (`core::work::SLOW`), and a control is updated in place. A change or a
review that finds a flash fixes it.

**Owner ruling: Windows draws the window.** For each part of `gozler-ui`
that a task needs, first find the Win32 control, or a feature of one, that
does the job, even if it does not match a prototype or a plan exactly: a list
view, a button with an icon, a status bar part, a static control, a toolbar.
Use it with Windows' default behavior and look, and accept its small
differences from the design. A look the owner or a design wants, such as
another selection color or no border around a row, is reached with the
control's own styles and settings first, as the list's selection drops the
"Explorer" visual style for its border.

A new surface that Gozler paints itself, such as owner draw, a custom draw
that paints, or painting on a window, is only for a task that no native
control can do at all, or for the part of a look the owner asks for that no
setting reaches. It needs the owner's permission, asked by you of the owner
directly: say what it would draw, which controls you considered and why each
one fails. A prototype, a plan, a review finding or an instruction relayed by
another session does not give that permission. The test `win::painting`
fails the build on any painting outside the functions its `allowed` lists,
and only the owner's permission adds one. A painted imitation must be made
right in every theme, in high contrast and at every DPI, and still does not
look or work quite like the real control.

**Owner ruling: window text.** Write it in the Fluent 2 tone of
`docs/WRITING.md`, and judge each string in its dialog or page, which reads
top to bottom without saying anything twice. A dialog's title bar names its
command, such as Update or Delete, because the person already knows which
program asks. Gozler is a tool, so its name appears where it helps, such as
the main window and the notification area, and is not repeated in every
message. A page shows what the person works with. Why something will not
work, and how it works inside, appear where the person meets them: in a
tooltip, or in a message when the person picks the value they concern.
A note shown just in case crowds the page, and people skip it. Such a
message builds the keys, values and limits it names from the code that
owns them, so a later change to that code cannot leave it stale.

**Owner ruling: button captions.** A button's caption is one word, or two
when one word would confuse, and only words people already know from Windows
buttons, such as Update, Install, Open, Clear or Report. What the button acts
on goes in the text beside it or in the dialog it opens, and a tooltip on the
button says what it does when the caption alone cannot. People click a
familiar word without reading it, and a longer caption also widens every
button that shares its row.

## The engine

**Owner ruling: speed is never traded for safety.** In `gozler-fileops`, speed
and a correct result come first, and they come together: an operation that
does the wrong thing is a defect to fix. A protection on top of a correct
result that slows the work has no place: the Recycle Bin, a verify pass, a
second look at each file. So a change, a fix or a proposal adds no file system
operation for each file, and no round trip for each file on a share, to the
path that copies, moves or deletes. A check costs the person nothing when it
runs once for an operation, once for a folder, or only on Retry, Continue or
Cancel. When the only fix for a defect costs an operation for each file, bring
it to the owner with that cost. "Owner decisions" in `docs/DESIGN.md`, under
"The copy, move and delete engine", lists the protections the owner chose to
keep. `tests/calls_per_file.rs` and `tests/fake_drives.rs` in the crate count
the operations for each file, and only the owner raises their limits.

**Owner ruling: nothing blocks.** A press answers at once: Cancel, Pause,
Edit, Exit and the start of an operation never wait for a drive, for a lock
that is held across a drive call, or for a thread to end. A drive or a server
that does not answer holds up only the calls that use it; the queue, the
window and the other operations go on, and the person sees the new state at
the press. A loop that can run long reads cancel and pause on each turn. Work
starts without a pass that counts, lists or compares first: the engine does each
item as it finds it, and leaves for the end only what needs the whole picture,
such as Mirror's delete. Any wait that is found, measured or
only suspected while reading code, is investigated and removed as soon as
possible, before other work. When it cannot be removed in the change at hand,
file it at once as "The window" says for a wait in the window.

**Owner ruling: nothing stops the rest.** An item that fails, conflicts or
waits holds up only itself: the engine takes the next one from the list and
comes back to this one, or lists it with its reason, when the others are done.
That holds at every level: a file that a program has open, a folder that cannot
be read, a file where a folder should be, a drive that is full or gone, an
operation in the queue. So an operation refuses to start, or ends early, only
when none of its work can be done, and a question to the person never holds up
work that does not need the answer. Only what the failed item makes unsafe
stays undone: Mirror keeps the extra files when a file could not be copied,
because one of them can be its only copy. A check that refuses the whole for
one item is a defect to fix.

## Code style

The best code is the simplest correct code whose intent and ownership are
obvious on first reading. An engineer new to the feature can find what an
operation does, where its rules live and how its data changes by reading
the code. Correctness, security and reliability come first; simplicity
never justifies weaker behavior.

Before you edit, map the change: the owner of the state you touch, every
entry point that reaches it (a window message, a menu command or key, a pipe
request, a journal record, a worker's answer, a timer), and every output
(what the window shows, a reply on the pipe, `ui.json` or `operations.json`,
a file changed on disk). Rethink the design when it would store a fact twice,
put a rule in a second place, depend on timing or a hidden side effect, or
copy logic from another area, or when you cannot explain it in two or three
sentences.

- **Fit the code around you.** Solve the problem the way the code beside your
  change already does. Make the smallest coherent change that solves the whole
  problem, and restructure the code you are changing when that makes its
  ownership or flow clearer. Remove the superseded implementation in that
  change; retain compatibility only for a real contract such as saved settings.
- **One responsibility, one owner, one implementation.** Menus, keys and
  buttons for one operation call the same implementation. Callers request
  work through a small interface that hides its preparation, ordering and
  cleanup. Keep each fact and rule with its owner; the main window coordinates
  owners rather than taking their decisions over. Store facts and derive
  presentation, retaining a second representation only for a measured need.
- **Let the types hold the rules.** Use booleans for independent facts,
  enums carrying data for exclusive states, as `VolumePhase` does, and one
  transition function when sequencing is constrained. Interacting flags and
  repeated agreement checks call for a better representation. Wrap an id
  in a newtype when it could be mixed up with another integer, as `Frn` is.
  Then the compiler catches the misuse instead of a reviewer. Use a trait
  where behavior actually varies, not to mirror every concrete type.
- **Make effects explicit.** Pass the dependencies an owner needs at
  construction. Names and signatures reveal operations that save, send or
  change shared state. Use named types for domain inputs, outcomes and errors
  whose meaning a caller would otherwise reconstruct from strings or tuples.
  A function takes at most four parameters besides `self`. Past four, give
  the work to the owner that holds the values, or pass a type that already
  owns them, never a struct made only to carry one call's arguments. A
  signature that Win32 or a trait fixes keeps its shape, and an existing
  function meets the limit when a change already restructures it.
- **Return errors from untrusted input.** Bytes from the disk, the journal and
  the pipe can be anything. Read them the way the existing parsers do, through
  `zerocopy` views and checked lengths, so a malformed record becomes an error,
  not a panic. Cap any capacity read from a disk or wire field, as
  `proto::binary` and `layout::parse` do, because a failed allocation aborts
  the daemon. A new parser gets a test that malformed input returns an error,
  such as a `proptest` over arbitrary bytes.
- **Panic only on a broken invariant.** Use `expect` where the code guarantees
  the value, and write the guarantee in the message:
  `expect("total counts every remaining item")`.
- **Give errors types.** Library crates return their own error types, with a
  separate variant for each failure a caller handles differently. `anyhow` is
  for the daemon binary.
- **Keep Win32 `unsafe` in `gozler-winfs`,** in the smallest block that needs
  it, behind a safe function. `gozler-ui` keeps its Win32 `unsafe` in its
  `win` module the same way. The daemon's few allocator and pipe-constructor
  calls are the only `unsafe` elsewhere.
- **Keep the daemon's async runtime free.** Tokio serves the pipe. In
  `gozlerd`, blocking calls and heavy work go to their own thread or
  `spawn_blocking`, as the journal tail and the result encoder do, so one
  slow volume or one broad query cannot stall other clients.
- **Count allocations.** The index holds millions of entries, so a byte per
  entry or an allocation per hit is a real cost. Borrow instead of cloning on
  hot paths and size buffers up front. Code that runs once per entry or
  candidate, such as `Scan::visit`, what it calls and `DirPaths`, is the
  hottest path: a change there states what each candidate now runs in
  addition (a call, a struct copy, a test whose answer is the same for the
  whole query), decides a per-query test once by choosing the loop, passes
  structs by reference, and gives a helper extracted from it `#[inline]` or
  a look at the disassembly. Measure with the criterion benches in
  `crates/gozler-core/benches` before you claim a speed-up, and compare
  with `pwsh ./build.ps1 -Bench <name filter> -Against <commit>`. A
  difference counts only when every run of one side lies beyond every run of
  the other; report any other result as mixed. Read "Comparing two versions"
  in `docs/BENCHMARKS.md` before you run a bench or read its results. A bench
  run is a build, so it follows "Building and finishing".
- **Choose algorithms for the expected scale.** Consider time, memory and
  established library implementations. Among comparably effective solutions,
  choose the easiest to read; fewer lines do not justify an inferior algorithm.
- **Use plain Rust and native Win32.** Use `std`, the existing dependencies
  and the established safe Win32 wrappers. Each new file, layer, trait,
  generic or macro names the current requirement or repeated rule it serves.
  Split by responsibility, lifetime or thread ownership, not a line-count
  target. Keep related declarations together; a forwarding layer or a new
  filename alone does not make the code easier to maintain.

## Naming

Treat the codebase as a language. Use `CONTEXT.md`'s terms consistently and
judge names where callers read them. The goal is a clear concept with only
the distinctions the reader still needs, not the shortest possible name.

- **Do not repeat the owner.** A name does not repeat context already clear
  from its module, enclosing type, method or access path: `panel.path`,
  `command.label` and `task.cancel()`, not `panel.panel_path`,
  `command.command_label` or `task.cancel_task()`. Likewise, prefer
  `work::Id` to `work::WorkId` when the module supplies the distinction.
  Keep an object's own parts, such as `pair.key`, and words that distinguish
  different operations, such as `find_by_name` and `find_by_id`.
- **Let structure carry context.** Qualify or import a type at its use site
  when that resolves an ambiguity; do not concatenate its whole ownership
  path into its name. A bare identifier passed apart from its owner still
  needs a clear identity: use the domain's typed id rather than an ambiguous
  primitive. Prefer the established owner to a new wrapper made only to
  shorten names.
- **Use domain meaning and Rust conventions.** Types and traits use
  `UpperCamelCase`; modules, fields, functions and locals use `snake_case`;
  constants use `SCREAMING_SNAKE_CASE`. Types name concepts, methods name
  actions, collections are plural, and boolean queries read affirmatively,
  such as `is_active`, `has_selection` or `can_edit`. Use familiar words
  instead of invented abbreviations or type prefixes.
- **Keep platform names at their boundary.** Win32 calls, handles, constants
  and ABI fields retain the Windows SDK's vocabulary inside the platform
  code. Safe interfaces use clear Rust names. Add no alias or forwarding
  wrapper whose only purpose is to disguise a native name.
- **Every word earns its place.** Challenge `Data`, `Info`, `Manager`,
  `Helper`, `Request` and `Result`; retain them when they name a real
  distinction. Name enduring concepts rather than their current screen,
  storage or transport. Because the structure carries the context, a new or
  changed name prefers one word and normally takes two at most. A third
  word stays when it carries a distinction the structure cannot, and your
  report names that distinction; ask the owner before you settle on four.
  A test's name states its scenario and outcome, so it reads as a sentence.

Before accepting a new or changed name, identify its concept, the context
its callers already have, and the distinction each word adds. Remove
redundancy; if qualifiers accumulate, reconsider ownership. Review public
callers and literal consumers before renaming a contract, including saved
JSON names, resource IDs and wire fields. Apply these rules to the change
at hand; they do not authorize unrelated renaming.

## Tests

Every test adds compile time to each check and is code the next
change must keep passing, so a test earns its place by the failure it watches.
Write a test, take a capture or run a check only to answer an open question
that the code, the compiler and the platform cannot settle, and write that
question down before you run it. An explicit request from the owner is a
question of its own. Reuse existing evidence that already answers it.

- **Name the failure first:** what breaks, what a script or user would see,
  and why the compiler and the existing tests miss it. With no answer, write
  no test and say so.
- **Failures worth watching here:** untrusted input that panics or allocates
  without a cap; a payload an older peer cannot read; command-line output or an
  exit code that scripts depend on; an index state that hides incomplete
  results; an invariant; a fixed defect that a plausible simplification would
  bring back.
- **Pin a rule with one representative case,** plus one case for each boundary
  that fails differently, or with one proptest. A regression test watches the
  reported failure and its boundaries, not adjacent features. A case that
  differs only in its literal, a getter, every arm of an enum and help-text
  wording watch nothing.
- **Assert the outcome a caller would see,** against a literal the scenario
  predicts rather than a value the code under test computes again. Exact bytes
  are the assertion where bytes are the contract: CSV output and wire frames.
- **Decide why a test fails before you touch it.** Production is wrong: fix
  production. The behavior changed on purpose: delete or rewrite the test and
  report what it pinned. The test is wrong: fix it and say why. Keep the
  behavior the test checks; a weaker assertion that turns green hides the
  failure.
- **Drive tests with fixture buffers,** and keep every test independent of a
  running daemon, because a developer machine usually has one.
- **Test what lasts.** Test lasting behavior and invariants once the
  implementation settles, and prune redundant tests. Code the current work
  will replace or delete gets no test.

**Owner ruling: a test run ends when its tests end.** A test process, or a
process that a test started, that is still running after the run has passed
or failed, so that the run ends only at a timeout, is a failure of the test
suite. Fix it at once, before other work, also when every test passed. Each
such run waits out its timeout on the owner's shared laptop, and a process
that stays open keeps its executable locked, so the next build cannot replace
it.

**Owner ruling: fake drives first.** A test or a measurement of a copy, move,
delete or synchronization runs first on the drives that FakeDrive simulates
(`fake_drives.exe` from `check.ps1 -Programs`, with `FAKEDRIVE` set to
`C:\SynoSoftware\FakeDrive\build\fakedrive.exe`). It runs on a real drive once
it has passed there. Start on the real drive only for what a fake drive cannot
show, such as how a real file system or server behaves, and say so.

**Keep diagnosis proportional.** Trace the failing behavior and choose the
smallest credible check. Reuse existing tests and fixtures before building
new infrastructure. If a new probe or fixture fails before it reaches the
behavior under investigation, correct its setup once; if it still cannot
reach that behavior, check it a simpler way instead of extending the harness.
Once the cause is established, implement the correction, and reopen the
investigation only when new evidence contradicts it. When you report a
failure or a delay, say whether it is a product defect, a mistake in a newly
written check or an environment restriction.

## Contracts

- **`gozler-core` runs on any OS.** Everything that interprets bytes lives
  there. CI tests it on Ubuntu and pins its direct dependencies to the
  allowlist in the `gozler-core purity` step of `ci.yml`, so a new dependency
  there is a deliberate choice, and the same change adds it to that list.
  Platform code stays out of it, and Win32 calls go through `gozler-winfs`,
  which depends on no other workspace crate (`deny.toml`).
- **The command line.** The "Command line" and "Exit codes" sections of
  `docs/DESIGN.md` say what each option, output and exit code means. They
  change in the same change as the code and the help. The rules live in `gozler_core::escompat` (arguments, exit codes and
  the help), `gozler_core::output::table` (output rows),
  `gozler_core::query::parse` (query syntax) and `gozler-cli`'s
  `failure.rs` (which failure exits with which code) and `main.rs` (the
  `--status` code).
- **Truthful volume state.** A client must always be able to tell whether its
  results are complete. Read the coherence section of `docs/DESIGN.md` before
  you change how the index tracks a volume.
- **The wire protocol.** **Owner ruling:** an addition to a request or a
  reply keeps `PROTO_VERSION`, and only a break raises it, because each new
  version stops a newly built client from talking to the installed service.
  The daemon is to run the parts of a newer client's request that it can
  read and tell the client what it skipped, so the client shows the partial
  answer. gozlerd still serves only its own version, of gozler or of goz,
  and keeps no old layout, because `gozler` and `gozlerd` install together
  from one build, and a layout kept for an old client would bind every
  later change. "Additions and breaks" in `docs/DESIGN.md` says what counts
  as an addition and how the daemon skips what it cannot read.
  Read `gozler_core::proto::types` and `gozler_core::proto::binary` before
  you change a payload; no result carries its full path, because a path grows
  with the folder depth.
- **The pipe trust check.** Read `docs/SECURITY.md` before you change the pipe,
  elevation or the server-owner check.

## Building and finishing

This file owns gozler's build and test rules, also where a parent repository's
instructions differ.

A build takes minutes of the owner's shared laptop, which interactive work and
other agents also use, and a first build compiles every dependency. Build only
through `check.ps1`, which has GitHub do it, or `build.ps1`, which owns the
local cargo commands and their priority, and says why `RUSTFLAGS` stays unset.
`build.ps1` runs every step and lists each failure, because a script that stops
at its first failure hides every later result behind one formatting error, and
finding them then takes a full run for each. Only code that does not compile
ends a run early, because no test can run then.
A change only to Markdown or `ci.yml` needs no build. A change to `build.ps1`
is verified by running it.

**Owner preference: use judgment, not ceremony.** Code larger coherent
batches: finish the agreed change, replace or delete its temporary paths, and
review it before you compile. Reuse valid review and verification evidence.

**Owner ruling: a build on GitHub needs no approval, and one on this PC does.**
Run `check.ps1` yourself when the work is ready for it. The PC has a 15 W CPU,
so a build there is slow and slows down everything else, and the owner approves
each one. A build is any compilation or test run: `check.ps1`, `build.ps1` in
any mode, a benchmark, a probe or a release package.

1. **Before any build,** finish the code, and check that the code, `docs/` and
   the open issues cannot answer the question. A mechanism that a plan or
   `docs/DESIGN.md` rejected already has its answer, and so does a narrower
   form of it. All sessions share this
   checkout, so if another session has built your code, use its result. For a
   build on this PC, then ask, and say in one sentence what it will tell us.
2. **Before you start,** check whether another session still codes on the
   current tree or already has a run on GitHub. If one does, agree with it on
   one run for both: `check.ps1` sends the whole tree, and a second one ends
   the first.
3. **Build until it passes.** Fix everything a build reports as well as you
   can, and build again. When the same error returns after your fix, stop and
   report it instead. One approval covers these repeats on this PC, and the
   next build there needs a new one. If the owner stops a build, ask before
   you start it again, and only for a new reason.

Without a build, say in your report what is not verified.

**Owner ruling: a speed test needs a named slowdown or gain.** Run the benches
only when you can name the work that the change adds to, or removes from, code
they measure. Before a release, also run them when you suspect that a change
since the last release slowed that code, and compare with that release's tag.
Filter `-Bench` to the cases in question, because comparing every case takes
about 3 hours.

Read the final diff as its next maintainer. Each new file, type, state,
dependency and branch names the requirement that forces it. Simplify a
helper for trivial logic, an extraction with one caller, a pass-through, a
rule implemented twice, data reshaped twice and work added per entry. Leave
the code free of unused and commented-out lines, check each new comment
against `docs/COMMENTS.md`, and for a changed contract (the wire protocol,
command-line output, saved settings) name every consumer and what it needs.

Final verification is the CI workflow on GitHub, which also checks the window,
takes about 4 minutes and leaves the laptop free. The ruling above covers its
push to the branch `work`, and the owner accepts that unfinished work is public
there. Run `pwsh ./check.ps1`: it sends the whole working tree, other sessions'
edits included, to the branch `work`, waits for the result, deletes the branch,
and leaves `main`, the index and the files as they are. Name each new untracked
file with `-Add`. When GitHub cannot run it, `pwsh ./build.ps1 -AllTests` is
the final verification.

**Owner ruling: GitHub compiles, this laptop runs.** For an installer to try or
a timing test on fake or real drives, `check.ps1 -Programs` has GitHub build
the setup, `fake_drives.exe` and `real_drives.exe` and downloads them. Run a
timing test with `--ignored --nocapture --test-threads=1`.

**Owner ruling: tests run separately.** A plain `build.ps1` run checks
formatting, clippy and the docs, and runs no test. Run tests on this laptop
only when the owner asks for them or GitHub cannot run them:
`-Test <name filter>` for the ones a fix touches, `-AllTests` for all.

The work is ready for final verification when you have read the diff, traced
each changed behavior from its callers, and named the failure each new test
watches. While the errors left to fix are all outside `gozler-ui`, add
`-NoWindow` to each `build.ps1` run before the last: it leaves the window out,
which takes most of the compile time. If a failure belongs to another
session's work outside the authorized task, report it instead of changing
those files without authorization.

`build.ps1 -AllTests` runs the Windows half of CI's test job. CI runs on pushes
to `main`, on pull requests and for `check.ps1`: it also compiles on Ubuntu,
where the `cfg(not(windows))` code in `gozler-cli` and `gozler-daemon` is
checked, asserts `gozler-core`'s dependency allowlist, builds with the minimum
Rust version and runs cargo-deny. Locally, the full CI set passes when
`build.ps1 -AllTests` is green and each of those checks that your change can
affect is run or reported as left to CI. When you add a dependency and
`cargo deny --version` answers, also run
`cargo deny check advisories bans licenses sources`. Use the tools already
installed; the owner installs new ones.

Report, in this order: the CI run's link and result; `build.ps1` green and the
number of full runs, the step it stopped at, or that no build ran and what that
leaves unverified; each `-Test` and `-Bench` run; each new test with the
failure it watches; each CI check left to CI that your change can affect.

Commit subjects follow the log: `type(scope): imperative summary`, with the
crate's short name as the optional scope, such as `core`, `ui` or `daemon`.
