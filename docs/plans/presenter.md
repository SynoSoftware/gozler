# The presenter: rules that code enforces

Scheduled after the session that changes the cover to hold the menu bar
(`menu_bar_height`, `copy_picture` in `win/present.rs`) commits its work,
because stages 1, 2 and 4 rewrite the same functions. Delete this file when
the work is done: its rules move into `docs/DESIGN.md` ("Painting").

## Problem

The presenter (`win::present`, `core::present`) decides when the window's
pixels appear. Its model is sound, but it rests on three conventions that no
code checks:

- every window procedure enters each message once (`present::enter`), and a
  control's subclass only a timer that it set itself;
- every nested message loop holds a guard (`present::modal_loop`);
- every native call that paints at once runs through a wrapper.

The About window broke the first: it entered each message twice, and a drag
of About left a modal level behind, so no update ended again until restart.
Multi-rename's row drag broke the second. The build test `win::painting` does
not know six column and tree messages, so it cannot catch a break of the
third. And the decisions about when a pass runs and when the cover goes up
live in Win32 code that no test reaches.

Already done, before this plan: About's subclass no longer enters, a level
never outlives the message that runs its loop (`Updates::enter`, with the
test `a_level_left_by_a_message_entered_twice_ends_with_that_message`), and
`ListView::follow_row_drag` holds a guard.

## Decisions

The owner made Fable's advice authoritative for this design. Rejected, with
the reason:

- Merging a second entry of the same message into the first: a handler that
  sends `WM_COMMAND` to its own window is a real nested message with the same
  window and message, and the state machine cannot tell the two apart.
- Moving the held controls and the raised cover into `Updates`: `is_held`,
  which `Hwnd::is_visible` calls, would then run under the `UPDATES` borrow,
  and a Win32 call inside that borrow enters again and panics. Every path but
  `forget` already ends through `finish`.
- `present::enter` in control subclasses: native controls run loops of their
  own with no message at their start or end, and an entered message would
  keep its update open until the mouse goes up. The one exception is a timer
  that the subclass set itself, because that message runs no loop.
- A cover for the compare window: no recording shows it painting in pieces.
- An app fact for "a loop runs" beside the presenter's levels: the live
  refresh keeps stopping during a move or resize of the window, and a second
  record would have to stay in step with the levels.

## Way of working

One implementer keeps its context through the stages and fixes the review's
findings; the reviewer reads and reports. A rule that `core::present`
decides is proven by a unit test there. Before stage 2, the implementer reads
the other session's commit again instead of relying on this plan's reading.
The proof at the end is one full `build.ps1` run, which the owner starts.

## Stage 1: loop levels and the loop check

- Each level records who pushed it: a guard (`modal_loop`, `menu_loop`) or a
  native message (`WM_ENTERMENULOOP`, `WM_ENTERSIZEMOVE`).
  `WM_ENTERMENULOOP` adds no level when the top level already equals
  `depth - 1`; `WM_EXITMENULOOP` and `WM_EXITSIZEMOVE` pop only a native
  level. The thread-wide `menus` counter goes. This fixes a dialog of
  Gozler's opened while a popup menu runs, whose move loop gets no level
  today.
- At the main window's `WM_DESTROY`, `present::enter` takes `OPEN` and drops
  its raised cover, as `finish` does, after `Updates::forget`.
- `win::painting` gets a check in the shape of `PRESENTING` and `presents`:
  `GetMessageW`, `PeekMessageW`, `DialogBoxParamW`, `MessageBoxW`,
  `TrackPopupMenuEx`, `DoDragDrop` and the file dialog's `Show` may stand
  only in listed functions, each of which holds a guard or has a stated
  reason. The list names the loops that exist today (`run_messages`,
  `dispatch_until_finished`, `run_other_loop`, the loops in `shortcut.rs`,
  `work/shell.rs` and `list_view/accessibility.rs`) and the two uses of
  `PeekMessageW` in `win/window.rs` that run no loop (`quit_pending` and the
  quit check in its test).
- Tests in `core::present`: a popup menu's guard and its `WM_ENTERMENULOOP`
  make one level; a dialog's move loop opened inside a popup menu gets its
  level. Each watches a level pushed or popped by the wrong owner.

## Stage 2: the paint decisions in `core::present`

- A type in `core::present` takes the facts that `finish` gathers and
  returns what to do: wait, post `PRESENT`, paint, or paint under the cover.
  It answers in steps, because `finish` runs for every message:
  1. nothing waits to paint (`QS_PAINT`): done;
  2. whether the pass is due, from the queue state and the ticks alone;
  3. only for a pass, or for the debug log, `finish` gathers the marks, and
     the type decides on the cover from the marked areas, the client size and
     what the surface holds.

  Today a pass that is not due still walks every descendant of every window
  (`find_marked`), and a release build uses that walk for nothing.
- The type owns the `PRESENT` state (`Idle`, `Posted`, `Arrived`) and
  defines when a `Posted` that never arrived counts as lost, so `finish` can
  post again.
- `Surface` and its changes (`note_size`, the end of `publish`) move into the
  type. The Win32 outcomes `CopyFailed` and `ShowFailed` stay in `win`.
- `dark.rs` `thread_windows` and `present.rs` `shown_windows` become one
  `EnumThreadWindows` walk with one filter for the cover.
- Tests, each against plain values: a pass is due once the oldest mark is
  1/60 s old while input keeps arriving; a second `PRESENT` is not posted
  while one is on its way, and a lost one is posted again; the surface is
  `Resized` after a resize and stays so after a return to the painted size;
  the cover is used only over a whole picture and for at least a quarter of
  the client.

## Stage 3: the native calls that paint at once

- `PRESENTING` gains `LVM_SETCOLUMNWIDTH`, `LVM_SETCOLUMNW`,
  `LVM_DELETECOLUMN`, `TVM_INSERTITEMW`, `TVM_SETITEMW` and `TVM_EXPAND`.
- Where the test checks a strategy, the list names it: for example, a
  function that sends `LVM_SETCOLUMNWIDTH` also calls `hold_after`. A
  strategy that nothing checks is not written down.
- The sends that the new entries flag get `hold_after` or a stated reason:
  in `win/controls.rs`, `row_size` and `fill_column` and `fit_columns`
  (`LVM_SETCOLUMNWIDTH`) and `set_header` (`LVM_SETCOLUMNW`); in
  `win/dark.rs`, the column width send in the list's theme change.

## Stage 4: `PRESENT` in every process

Only if the frame log of a `gozler --compare` process shows marks that wait
for `WM_PAINT` (see "After install"). The presenter then creates a hidden
message-only window, as `tray.rs`, `watchdog.rs` and `clipboard.rs` do, whose
procedure calls `present::enter`, and posts `PRESENT` to it; the main
window's record keeps only the cover. `EnumThreadWindows` does not list
message-only windows, so `shown_windows` does not change.

## After install

What only the owner can check, with a debug build's `ui-frames.log`. No stage
waits for these.

- One click in a list: count the lines with `published=1`. More than one
  means a click publishes in several passes, which the subclasses cause.
- Show the window from the notification area, and unlock the session: does
  the first large pass copy a stale or empty picture under the cover?
- Drag a splitter: does the cover go up on every mouse move, and what does
  each copy cost?
- `gozler --compare`: do marks wait for `WM_PAINT`? Record a scroll and a
  resize of the compare window: does it paint in pieces?

## Not in this plan

- The permission for `copy_picture` in `win::painting`'s `allowed` list
  belongs to the session that renamed `copy_client`, and its request must say
  that the copy now includes the menu bar.
- The `Surface` and `note_size` change in `win/present.rs` is committed with
  or after the menu-bar session's work, not before.
