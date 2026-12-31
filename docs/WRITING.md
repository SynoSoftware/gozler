# Writing the help and messages

This document says how gozler's words read: the help text in
`gozler_core::escompat::help` and in the help column of its tables, the
`gozler: ` lines on stderr, the meaning of each exit code, and the release notes
in `docs/WHATS-NEW.md`. The "Command line" and "Exit codes" sections of
`DESIGN.md` say what the help contains, how it is split into three screens and
which failure exits with which code.

## The direction

**Owner decision: plain, short and task-first, in the Microsoft Fluent 2 tone.**
A person or an agent reads the help or a message to do something now, so the
text says what to do in common words, and nothing more.

- **Lead with the task.** The quick help opens with examples of common tasks,
  and each example starts with what it does: "Find .cs files", "Show the 10
  largest .iso files". A reader finds the task first and the syntax second.
- **True before polished.** Check every statement against what gozler does, by
  running it in the shells it names. When the text and the behavior disagree,
  fix the text, unless the behavior is the defect. A wrong help that reads well
  costs a user more than a plain one that is right.
- **Fix the words, do not add more.** A correction replaces a phrase; it does
  not add a section. Detail that does not fit one line becomes a note in the
  full reference, as `DESIGN.md` says. A longer help hides the common tasks.
- **Write a list in parallel form.** Every example starts with a verb, such as
  Find, Show or Save, and says what the command does. A second idea gets its
  own sentence, not parentheses, because a reader scans a list by its first
  words.
- **Owner ruling: the text never repeats the product's name.** The name is not
  the subject of a sentence, and a message about gozlerd says "the service".
  Where a person types the name, as in a command, the text takes it from
  `CLI_PROGRAM` or `SERVICE_PROGRAM` in `gozler_core::escompat`, so a rename
  changes one line for each program.
- **Use one word for one thing.** The same option, state or folder has the same
  name on every screen and in every message, as in `CONTEXT.md`. A second name
  makes a reader ask whether it is a second thing.

## Messages

A message that reports a problem has three parts, in this order:

1. `gozler: ` and what is wrong, in one short line.
2. What the next lines do, such as "To start it, open a terminal as
   administrator and run:".
3. Each command alone on its own line, indented two spaces, with nothing else on
   that line, so that a copy takes exactly the command.

```
gozler: the service is stopped
To start it, open a terminal as administrator and run:
  net start gozler
```

- **Every command works as pasted.** Trace what happens when the reader pastes
  it into cmd, Windows PowerShell 5.1 and PowerShell 7, in an administrator
  terminal, which opens in System32. So a message writes `sc.exe`, because
  PowerShell reads `sc` as `Set-Content`; puts two commands on two lines,
  because Windows PowerShell 5.1 has no `&&`; and uses `pushd` with the quoted
  folder of the `gozler.exe` that is running, because that folder is not always
  on `PATH` and `pushd` also changes the drive in cmd. A command that fails when
  pasted turns one problem into two.
- **Say the state the reader can check.** Write "the service is not
  installed" or "is not ready; try again shortly", the states Windows shows in
  Services. Leave out how the state was found out, such as which folder lacks
  gozlerd.exe: a reader who does not know that gozlerd.exe belongs beside
  gozler.exe reads that as a bug, and the line below it already says what to
  do.
- **Show a state as a word, not a symbol.** In plain text a circle or a dot
  reads as a bullet point. Color may mark the state too, but the word carries
  it, so a file, a pipe or a color-blind reader loses nothing.
- **Point to the next step only where it helps.** An unknown option names
  `--help`; a missing `gozlerd.exe` names the releases page. A message
  with no step the reader can take ends after its first line.

## Texts of several sentences in the window

**Owner ruling: a person scans a message, so a block of sentences is a
defect.** Tooltips and message boxes start a new line at `\n` in the catalogue:

- **A message box** says what happened, with Windows' reason on the next line.
  After an empty line it says what to do.
- **A tooltip** starts with what the control does, in one sentence. After an
  empty line, each other fact has a line of its own: a label without a colon,
  such as "Example", "Cause" or "Watches", then `\t` and the value, which
  starts with a capital letter. The window lines up the values in one column.
  A value fits on one line, because a wrapped one starts again under the
  labels. The same fact has the same label in every tooltip.
- **A text that also shows on one line,** such as in the status bar, has no
  `\n`.

## What's new

`docs/WHATS-NEW.md` tells a person why to install a release. Setup and the
GitHub release show its entry. Write it from the person's side, in the Fluent 2
tone.

1. **Read first.** Read every earlier entry for its form, and every commit
   since the last release's tag.
2. **Open with the biggest gain,** as something the person can now do, such as
   "Start a big copy and walk away." It is the biggest feature, or where most
   of the work went. Say what was wrong before, so the gain is clear. Then name
   up to three things to try first, each with its key or command.
3. **Start each point with what the person gains,** in bold. Then say what to
   select or type. Leave out how it works inside. Each point has one gain:
   split a point that has two. Any number of points is fine while each is short
   and easy to read.
4. **Put the most important first,** both the sections and the points in them.
   Importance is how many people gain, and how much. Changed habits come under
   "Changed", just before the fixes: say what is different and what to do now.
   Fixes come last, each one sentence that says what went wrong.
5. **Claim only what is new.** Compare with the code of the last release, not
   only with the commit message. When a part of it already existed, claim only
   the rest.
6. **Cut what changes nothing for the reader:** internal work, sentences that
   repeat an earlier release, and how to upgrade. Keep a change that breaks a
   habit or a script.
7. **Give a number only when it was measured,** and use the names the window
   shows.

## Exit codes and quoting

- **An exit code's meaning is one sentence that a script can act on.** It says
  what the caller can rely on, as in "The result limit left out some matches"
  for 10. A script reads the code, and a person reads the sentence to write that
  script.
- **Separate what gozler receives from what the shell needs.** The search syntax
  lists the text gozler receives. The quoting rows show, for each shell by name,
  how to type that text so the shell passes it unchanged. A reader who mixes the
  two quotes the wrong layer, and the search changes without an error.

## Color

The overview and the three help screens color text by its color token,
`gozler_core::output::style::ColorToken`, never by a color chosen for one line.
One meaning then has one color everywhere, and a new screen picks a meaning,
not a color.

| Token | Color | Used for |
| --- | --- | --- |
| Strong | bold | gozler's name and version, section titles |
| Muted | gray | help descriptions and row labels, such as Service |
| Executable | bold bright blue | the executable in a command example |
| Primary | cyan | options |
| Value | yellow | option values, including numbers, patterns and export files |
| Path | green | paths used as search scope |
| Success | green | gozlerd runs; exit 0 |
| Warning | yellow | gozlerd is not ready; the answer may be incomplete or cut: exits 2, 9 and 10 |
| Danger | red | gozlerd does not run; the command failed: exits 1 and 3 to 8 |

`ExitCode::token` decides each exit code's token, so the quick help and the
full reference show a code in one color.

Search expressions use the terminal's normal foreground, including `ext:cs`.
The option table decides which words are options and which are their values;
the help does not guess a search expression's meaning from its punctuation.
Each help section aligns descriptions after its longest usage. When that
leaves less than 24 columns for descriptions, every row in that section puts
its description below the usage, indented four columns more, so the usages
stand out. A row's usage shows one name of an option or search function; its
other names follow the description on a line that starts with "Other names:",
so the usage column stays narrow enough to scan. Color changes neither text
nor alignment; redirected output and `NO_COLOR` keep the same layout without
ANSI sequences.
