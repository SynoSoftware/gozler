//! Unlock (DESIGN.md: Unlock): shows who uses the selection, or what a
//! delete or a move left, frees it as the person ticks, and then finishes
//! that delete or move.

use super::{MainWindow, ModalStep};
use crate::app::work::unlock::{Answer, Asker, Job, Search};
use crate::core::captions::{ButtonIcon, DialogCaptions, DialogItem};
use crate::core::commands::{Mark, MenuNode};
use crate::core::file_operations::QueueAction;
use crate::core::ids::{ControlId, DialogId};
use crate::core::layout::Px;
use crate::core::status_bar::Notice;
use crate::core::text::{Strings, name_of};
use crate::core::unlock::{Asked, Proposal, Purpose, Refusal, Step, Words, left_any};
use crate::core::work::{BUSY, Retirement, SLOW};
use crate::win::controls::{Button, CheckList, Tooltip};
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::file_operations::QUEUE_CHANGED;
use crate::win::gdi::Font;
use crate::win::menu::Menu;
use crate::win::{self, Hwnd, instance};
use gozler_fileops::{End, OperationId, Request, State};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// The timer that reads the answers of the dialog's work.
const POLL: usize = 1;
const POLL_MS: u32 = 100;

/// How many polls lie between two questions whether the programs still use
/// the items.
const WATCH_POLLS: u32 = 10;

/// The Delete, Move or Unlock button, and Cancel or Close.
const MAIN: u16 = DialogItem::Ok.id();
const DISMISS: u16 = DialogItem::Cancel.id();

impl MainWindow {
    /// The Unlock command, on the selected `paths`.
    pub(super) fn unlock_paths(&self, paths: Vec<PathBuf>) {
        let one = match paths.as_slice() {
            [] => return,
            [one] => Some(name_of(&one.to_string_lossy()).to_owned()),
            _ => None,
        };
        self.created().work.borrow_mut().unlock.search(Search {
            asker: Asker::Command,
            purpose: Purpose::Unlock { one },
            asked: Asked::Selection(Arc::new(paths)),
        });
    }

    /// Whether the ended delete or move `id` left items that a program may
    /// use. It then looks for those programs, and [`MainWindow::unlock`]
    /// goes on from the answer.
    pub(super) fn search_holders(&self, id: OperationId) -> bool {
        // The dialog showed what this one left.
        if self.unlocking.get() == Some(id) {
            return false;
        }
        let Some(operation) = self.model.borrow().operation_report(id) else {
            return false;
        };
        let State::Ended(outcome) = operation.state else {
            return false;
        };
        let Some(purpose) = Purpose::of(&operation.request, &outcome) else {
            return false;
        };
        self.created().work.borrow_mut().unlock.search(Search {
            asker: Asker::Operation(id),
            purpose,
            asked: Asked::Stopped {
                request: operation.request,
                outcome,
            },
        });
        true
    }

    /// Shows who uses the items of `answer`. Without anyone, a delete shows
    /// its report, and the answer is whether that is being prepared.
    pub(super) fn unlock(&self, hwnd: Hwnd, answer: Answer) -> bool {
        let operation = match answer.asker {
            Asker::Operation(id) => Some(id),
            Asker::Command | Asker::Dialog => None,
        };
        // The person cleared the report in the meantime.
        if let Some(id) = operation
            && self.model.borrow().operation_report(id).is_none()
        {
            self.administrator_delete_ended(hwnd, id);
            return false;
        }
        if answer.found.programs.is_empty() {
            return match (operation, &answer.purpose) {
                (Some(id), Purpose::Delete { .. }) => self.report_failure(id),
                (Some(_), _) => false,
                (None, _) => {
                    self.show_nothing_used(hwnd, &answer);
                    false
                }
            };
        }
        let deletes = matches!(answer.purpose, Purpose::Delete { .. });
        let strings = self.model.borrow().strings().clone();
        let captions = DialogCaptions::unlock(&strings, &answer.purpose);
        let state = Unlock {
            main: self,
            strings,
            asked: RefCell::new(answer.asked),
            again: RefCell::new(answer.again),
            proposal: RefCell::new(Proposal::new(answer.purpose, answer.found)),
            stage: RefCell::new(Stage::Deciding),
            operation: Cell::new(operation),
            row: Cell::new(0),
            painting: Cell::new(false),
            replies: Cell::new(false),
            polls: Cell::new(0),
            in_use: Cell::new(0),
            elevates: instance::may_run_as_administrator(),
            shield: Cell::new(None),
            finished_some: Cell::new(false),
            has_unchecked: Cell::new(false),
            lists: OnceCell::new(),
            tips: OnceCell::new(),
        };
        if let Err(error) = dialog::run_modal(hwnd, DialogId::Unlock, &captions, &state) {
            self.log_error(format!("The Unlock dialog did not open: {error}"));
        }
        // A delete has no other place for its report, and a move keeps its
        // own in the transfer pane.
        if deletes
            && let Some(last) = state.operation.get()
            && self.shutdown.borrow().is_none()
        {
            self.model.borrow_mut().operation_reported(last);
            self.start_list_passes();
            hwnd.post(QUEUE_CHANGED);
        }
        if let Some(id) = operation {
            self.administrator_delete_ended(hwnd, id);
        }
        let asked = state.asked.into_inner();
        let items = asked.size();
        let mut retired = Retirement::default();
        retired.push((asked, state.again, state.proposal), items);
        self.created().work.borrow_mut().retire(retired);
        false
    }

    fn show_nothing_used(&self, hwnd: Hwnd, answer: &Answer) {
        let strings = self.model.borrow().strings().clone();
        let one = match &answer.purpose {
            Purpose::Unlock { one } => one.as_ref(),
            Purpose::Delete { .. } | Purpose::Move { .. } => None,
        };
        let unchecked = answer.found.unchecked.lines(&Words {
            strings: &strings,
            numbers: &*self.numbers.borrow(),
            windows: &error_text,
        });
        let text = match (unchecked.is_empty(), one) {
            (true, Some(name)) => strings.format("unlock.free_name", &[name]),
            (true, None) => strings.text("unlock.free_items").to_owned(),
            (false, one) => {
                let found = match one {
                    Some(name) => strings.format("unlock.none_found_name", &[name]),
                    None => strings.text("unlock.none_found_items").to_owned(),
                };
                format!("{found}\n\n{}", unchecked.join("\n"))
            }
        };
        win::dialog::info_box(hwnd, &text, strings.text("unlock.title"));
    }

    /// Opens what the searches for programs found.
    pub(super) fn take_unlock_answers(&self, hwnd: Hwnd) {
        let answers = self.created().work.borrow_mut().unlock.take_answers();
        for answer in answers {
            self.defer(hwnd, ModalStep::Unlock(Box::new(answer)));
        }
    }

    /// Says in the status bar that `count` items are free now.
    fn tell_unlocked(&self, strings: &Strings, count: u64) {
        let text = strings.count("unlock.unlocked", count, &*self.numbers.borrow(), &[]);
        self.unlocked.replace(Some((text, Notice::default())));
        self.update_status();
    }
}

/// Windows' text for the error `code`.
fn error_text(code: u32) -> String {
    win::error_text(&std::io::Error::from_raw_os_error(code as i32))
}

/// What the dialog does now.
enum Stage {
    /// The person decides.
    Deciding,
    /// A press frees the programs of `doing`, which end with one answer, and
    /// then those of `left`.
    Freeing {
        doing: Vec<Step>,
        left: VecDeque<Step>,
        since: Instant,
    },
    /// The delete or move runs again.
    Finishing { id: OperationId, since: Instant },
    /// Looks who uses what a press left.
    Searching { since: Instant },
}

impl Stage {
    fn since(&self) -> Option<Instant> {
        match self {
            Stage::Deciding => None,
            Stage::Freeing { since, .. }
            | Stage::Finishing { since, .. }
            | Stage::Searching { since } => Some(*since),
        }
    }
}

struct Unlock<'a> {
    main: &'a MainWindow,
    strings: Strings,
    asked: RefCell<Asked>,
    /// The delete or move that a press starts once the programs let go.
    again: RefCell<Option<Request>>,
    proposal: RefCell<Proposal>,
    stage: RefCell<Stage>,
    /// The delete or move whose items the dialog shows: the one that opened
    /// it, or the last that a press started.
    operation: Cell<Option<OperationId>>,
    /// The selected row of the programs.
    row: Cell<usize>,
    /// Whether the dialog itself changes the lists, whose notifications then
    /// say nothing new.
    painting: Cell<bool>,
    /// Whether a [`DialogMessage::Reply`] is on its way, which paints once
    /// for all the rows that one click changed.
    replies: Cell<bool>,
    polls: Cell<u32>,
    /// How many items were in use when the press began.
    in_use: Cell<u64>,
    /// Whether Windows can give a copy of Gozler more rights.
    elevates: bool,
    /// Whether the main button shows the administrator shield; `None` before
    /// it shows an icon.
    shield: Cell<Option<bool>>,
    /// Whether a delete or move ran again, so Cancel has nothing to take
    /// back.
    finished_some: Cell<bool>,
    /// Whether the dialog has made room for the line that says what could
    /// not be checked.
    has_unchecked: Cell<bool>,
    lists: OnceCell<[CheckList; 2]>,
    tips: OnceCell<Tooltip>,
}

impl Unlock<'_> {
    fn read<T>(&self, read: impl FnOnce(&Proposal, &Words) -> T) -> T {
        let numbers = self.main.numbers.borrow();
        let words = Words {
            strings: &self.strings,
            numbers: &*numbers,
            windows: &error_text,
        };
        read(&self.proposal.borrow(), &words)
    }

    fn is_deciding(&self) -> bool {
        matches!(*self.stage.borrow(), Stage::Deciding)
    }

    /// Shows the proposal as it is now. Everything is set in place, so only
    /// what changed is drawn.
    fn paint(&self, dialog: Hwnd) {
        let Some([programs, items]) = self.lists.get() else {
            return;
        };
        let row = self.row.get();
        let (program_rows, item_rows) = self
            .read(|proposal, words| (proposal.program_rows(words), proposal.item_rows(words, row)));
        self.painting.set(true);
        programs.update(program_rows);
        items.update(item_rows);
        if programs.selected() != Some(row) {
            programs.select(row);
        }
        self.painting.set(false);

        let texts = self.read(|proposal, words| {
            [
                (ControlId::UnlockHeading, proposal.heading(words)),
                (ControlId::UnlockUses, proposal.uses_label(words, row)),
                (ControlId::UnlockResult, proposal.result(words)),
            ]
        });
        for (id, text) in texts {
            if let Some(control) = dialog::item(dialog, id.id()) {
                control.set_text(&text);
            }
        }
        self.paint_buttons(dialog);
    }

    fn paint_buttons(&self, dialog: Hwnd) {
        let Some([programs, _]) = self.lists.get() else {
            return;
        };
        let (can_press, is_safe, needs_administrator, can_change) = self.read(|proposal, words| {
            (
                proposal.can_press(),
                proposal.is_safe(),
                proposal.needs_administrator(),
                !proposal.choices(words, self.row.get()).is_empty(),
            )
        });
        let since = self.stage.borrow().since();
        // A fast press ends before a button would go grey and come back.
        let quick = since.is_some_and(|since| since.elapsed() < SLOW);
        let decides = since.is_none();
        for (id, enabled) in [
            (MAIN, quick || decides && can_press),
            (ControlId::UnlockChange.id(), quick || decides && can_change),
        ] {
            let Some(button) = dialog::item(dialog, id) else {
                continue;
            };
            // A disabled control would keep the focus and take no key.
            if !enabled && Hwnd::focused() == Some(button) {
                programs.hwnd().focus();
            }
            button.set_enabled(enabled);
        }
        if decides {
            let default = if is_safe { MAIN } else { DISMISS };
            dialog::set_default_button(dialog, default);
        }
        let shield = self.elevates && needs_administrator;
        if self.shield.replace(Some(shield)) != Some(shield)
            && let Some(button) = Button::of_dialog(dialog, MAIN)
        {
            button.set_icon(Some(if shield {
                ButtonIcon::Shield
            } else {
                ButtonIcon::Glyph(self.proposal.borrow().purpose().glyph())
            }));
        }
        if self.finished_some.get()
            && let Some(button) = dialog::item(dialog, DISMISS)
        {
            button.set_text(self.strings.text("button.close"));
            if let Some(tips) = self.tips.get() {
                tips.set(button, self.strings.text("unlock.tip_close"));
            }
        }
    }

    /// Paints once the messages of this click have all come.
    fn paint_soon(&self, dialog: Hwnd) {
        if !self.replies.replace(true) {
            dialog::post_reply(dialog);
        }
    }

    fn row_checked(&self, dialog: Hwnd, id: u16, row: usize, checked: bool) {
        // Read while the notification runs, because the list has changed the
        // row already; the paint puts back what the model refuses.
        if self.is_deciding() {
            if id == ControlId::UnlockPrograms.id() {
                self.proposal.borrow_mut().tick_program(row, checked);
                self.select(row);
            } else {
                let program = self.row.get();
                self.proposal.borrow_mut().tick_item(program, row, checked);
            }
        }
        self.paint_soon(dialog);
    }

    /// Shows the items of the program in `row` below.
    fn select(&self, row: usize) {
        if self.row.replace(row) != row
            && let Some([programs, items]) = self.lists.get()
        {
            self.painting.set(true);
            programs.select(row);
            items.start_over();
            self.painting.set(false);
        }
    }

    /// Opens Change's menu below the button, or at the point `at`.
    fn change(&self, dialog: Hwnd, at: Option<(i32, i32)>) {
        if !self.is_deciding() {
            return;
        }
        let row = self.row.get();
        let choices = self.read(|proposal, words| proposal.choices(words, row));
        let below = || {
            let button = dialog::item(dialog, ControlId::UnlockChange.id())?.screen_rect();
            Some((button.x.0, button.bottom().0))
        };
        let Some(point) = at.or_else(below).filter(|_| !choices.is_empty()) else {
            return;
        };
        let items: Vec<MenuNode> = (choices.iter().enumerate())
            .map(|(index, (_, text, current))| MenuNode::Item {
                id: index as u16 + 1,
                text: text.clone(),
                mark: if *current { Mark::Radio } else { Mark::None },
                glyph: None,
            })
            .collect();
        let chosen = Menu::track_popup(dialog, &items, point, &[], None);
        if let Some(id) = chosen
            && let Some(&(way, ..)) = choices.get(usize::from(id).wrapping_sub(1))
        {
            self.proposal.borrow_mut().choose(row, way);
            self.paint(dialog);
        }
    }

    /// The main button: frees what is ticked, then finishes the delete or
    /// move.
    fn press(&self, dialog: Hwnd) {
        if !self.is_deciding() || !self.proposal.borrow().can_press() {
            return;
        }
        if let Some(question) = self.read(Proposal::end_question)
            && !dialog::ask(dialog, &question)
        {
            return;
        }
        self.main.created().work.borrow_mut().unlock.stop_watching();
        let steps = {
            let mut proposal = self.proposal.borrow_mut();
            proposal.begin();
            self.in_use.set(proposal.in_use());
            proposal.steps()
        };
        // Windows asks first, so a No leaves everything as it was.
        let (elevated, here): (Vec<Step>, Vec<Step>) =
            steps.into_iter().partition(|step| self.is_elevated(step));
        self.free(dialog, elevated, here.into());
    }

    fn is_elevated(&self, step: &Step) -> bool {
        self.elevates && (self.proposal.borrow().program(step.row)).needs_administrator
    }

    /// Frees the programs of `doing`, or without any the first of `left`.
    fn free(&self, dialog: Hwnd, mut doing: Vec<Step>, mut left: VecDeque<Step>) {
        if doing.is_empty() {
            doing.extend(left.pop_front());
        }
        let job = {
            let proposal = self.proposal.borrow();
            match doing.as_slice() {
                [] => None,
                [step] if !self.is_elevated(step) => Some(Job::Here(proposal.order(step))),
                steps => Some(Job::AsAdministrator(
                    steps.iter().map(|step| proposal.order(step)).collect(),
                )),
            }
        };
        let Some(job) = job else {
            return self.finish(dialog);
        };
        self.main.created().work.borrow_mut().unlock.free(job);
        self.stage.replace(Stage::Freeing {
            doing,
            left,
            since: Instant::now(),
        });
        self.paint(dialog);
    }

    /// Every program of the press has answered.
    fn finish(&self, dialog: Hwnd) {
        if self.proposal.borrow().purpose().is_operation() {
            // It has no request only when nothing is left to do.
            let again = self.again.take();
            let id = again.and_then(|request| self.main.start_operation(request, None));
            let Some(id) = id else {
                return dialog::end(dialog, DialogEnd::Ok);
            };
            self.main.unlocking.set(Some(id));
            self.stage.replace(Stage::Finishing {
                id,
                since: Instant::now(),
            });
            self.paint(dialog);
        } else if self.proposal.borrow().has_refusal() {
            self.search(dialog);
        } else {
            self.end_unlocked(dialog);
        }
    }

    fn end_unlocked(&self, dialog: Hwnd) {
        let freed = (self.in_use.get()).saturating_sub(self.proposal.borrow().in_use());
        self.main.tell_unlocked(&self.strings, freed);
        dialog::end(dialog, DialogEnd::Ok);
    }

    /// Looks again who uses the items.
    fn search(&self, dialog: Hwnd) {
        self.main.created().work.borrow_mut().unlock.search(Search {
            asker: Asker::Dialog,
            purpose: self.proposal.borrow().purpose().clone(),
            asked: self.asked.borrow().clone(),
        });
        self.stage.replace(Stage::Searching {
            since: Instant::now(),
        });
        self.paint(dialog);
    }

    /// Reads the answers that came since the last poll.
    fn poll(&self, dialog: Hwnd) {
        let stage = self.stage.replace(Stage::Deciding);
        match stage {
            Stage::Deciding => self.watch(dialog),
            Stage::Freeing { doing, left, since } => {
                let freed = self.main.created().work.borrow_mut().unlock.take_freed();
                let Some(freed) = freed else {
                    let row = doing.first().map(|step| step.row);
                    self.stage.replace(Stage::Freeing { doing, left, since });
                    let is_news =
                        since.elapsed() >= BUSY && self.proposal.borrow_mut().set_working(row);
                    if is_news {
                        self.paint(dialog);
                    }
                    self.paint_buttons(dialog);
                    return;
                };
                for step in &doing {
                    self.proposal.borrow_mut().end_step(step, freed.clone());
                }
                // The person who keeps one program open wants to look again.
                if matches!(freed, Err(Refusal::Cancelled | Refusal::Declined)) {
                    self.paint(dialog);
                } else {
                    self.free(dialog, Vec::new(), left);
                }
            }
            Stage::Finishing { id, since } => {
                self.stage.replace(Stage::Finishing { id, since });
                self.poll_operation(dialog, id);
            }
            Stage::Searching { since } => {
                let answer = self.main.created().work.borrow_mut().unlock.take_again();
                let Some(answer) = answer else {
                    self.stage.replace(Stage::Searching { since });
                    self.paint_buttons(dialog);
                    return;
                };
                self.accept(dialog, answer);
            }
        }
    }

    fn poll_operation(&self, dialog: Hwnd, id: OperationId) {
        let Some(operations) = self.main.file_operations.get() else {
            return;
        };
        operations.request_refresh();
        let operation =
            (operations.operation(id)).or_else(|| self.main.model.borrow().operation_report(id));
        let Some(operation) = operation else {
            // One that did everything leaves the queue without a report.
            if !operations.is_pending(id) {
                dialog::end(dialog, DialogEnd::Ok);
            }
            return;
        };
        let State::Ended(outcome) = operation.state else {
            self.paint_buttons(dialog);
            return;
        };
        if let Some(earlier) = self.operation.replace(Some(id)) {
            self.main.model.borrow_mut().operation_reported(earlier);
        }
        if outcome.end != End::Complete {
            // Such as Cancel in the transfer pane, or a full disk, which
            // nothing here can solve: the operation's own report says it.
            self.operation.set(None);
            dialog::end(dialog, DialogEnd::Cancel);
        } else if left_any(&outcome) {
            self.asked.replace(Asked::Stopped {
                request: operation.request,
                outcome,
            });
            self.finished_some.set(true);
            self.search(dialog);
        } else {
            dialog::end(dialog, DialogEnd::Ok);
        }
    }

    fn accept(&self, dialog: Hwnd, answer: Answer) {
        self.asked.replace(answer.asked);
        self.again.replace(answer.again);
        let (is_done, row) = {
            let mut proposal = self.proposal.borrow_mut();
            proposal.accept(answer.found);
            let is_done = !proposal.purpose().is_operation() && !proposal.is_held();
            let kept = self.row.get();
            let row = if kept < proposal.rows() && proposal.row_holds(kept) {
                kept
            } else {
                proposal.first_held()
            };
            (is_done, row)
        };
        if is_done {
            return self.end_unlocked(dialog);
        }
        self.select(row);
        self.show_unchecked(dialog);
        self.paint(dialog);
    }

    /// Shows a program that let go by itself, and asks again now and then.
    fn watch(&self, dialog: Hwnd) {
        let still = self.main.created().work.borrow_mut().unlock.take_watched();
        if let Some(still) = still
            && self.proposal.borrow_mut().keep(&still)
        {
            self.paint(dialog);
        }
        let polls = self.polls.get() + 1;
        self.polls.set(polls % WATCH_POLLS);
        if polls == WATCH_POLLS {
            let watched = self.proposal.borrow().watched();
            if !watched.is_empty() {
                self.main.created().work.borrow_mut().unlock.watch(watched);
            }
        }
    }

    /// Cancel or Close. The program at work finishes its own step, and the
    /// rest stays as it is.
    fn dismiss(&self) {
        let finishing = match *self.stage.borrow() {
            Stage::Finishing { id, .. } => Some(id),
            _ => None,
        };
        if let Some(id) = finishing {
            self.main.act_operation(id, QueueAction::Cancel);
        }
    }

    /// Shows under the programs what could not be checked. The dialog makes
    /// room for that line the first time there is one, and keeps it, so
    /// nothing moves back.
    fn show_unchecked(&self, dialog: Hwnd) {
        let controls = [ControlId::UnlockUnchecked, ControlId::UnlockUses]
            .map(|id| dialog::item(dialog, id.id()));
        let [Some(line), Some(below)] = controls else {
            return;
        };
        let text = self.read(Proposal::unchecked);
        if text.is_some() && !self.has_unchecked.replace(true) {
            let place = line.rect_in(dialog);
            let room = place.height + Px(place.height.0 / 2);
            dialog::heighten(dialog, below.rect_in(dialog).y, room);
            win::move_children(&[(line, place)]);
            line.set_visible(true);
        }
        line.set_text(text.as_deref().unwrap_or_default());
    }

    /// Makes the lists as high as their rows need, within limits, once, so
    /// nothing moves while the dialog is open.
    fn fit_lists(&self, dialog: Hwnd) {
        let Some(lists) = self.lists.get() else {
            return;
        };
        let rows = {
            let proposal = self.proposal.borrow();
            [
                proposal.rows().clamp(3, 6),
                proposal.most_items().clamp(4, 8),
            ]
        };
        for (list, rows) in lists.iter().zip(rows) {
            if let Some(height) = list.height(rows) {
                let rect = list.hwnd().rect_in(dialog);
                dialog::heighten(dialog, rect.bottom(), height - rect.height);
            }
        }
    }
}

impl DialogProc for Unlock<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        let text = |key| self.strings.text(key);
        let programs = CheckList::of_dialog(
            dialog,
            ControlId::UnlockPrograms.id(),
            &[
                (text("unlock.used_by"), 30, false),
                (text("unlock.items"), 23, false),
                (text("unlock.happens"), 47, false),
            ],
        );
        let items = CheckList::of_dialog(
            dialog,
            ControlId::UnlockItems.id(),
            &[
                (text("header.name"), 36, false),
                (text("header.folder"), 44, false),
                (text("unlock.used_as"), 20, false),
            ],
        );
        if let Some(lists) = programs.zip(items) {
            let _ = self.lists.set(lists.into());
        }
        let mut fonts = Vec::new();
        if let Some(heading) = dialog::item(dialog, ControlId::UnlockHeading.id())
            && let Ok(font) = Font::of(heading).and_then(|font| font.instruction())
        {
            heading.set_font(&font);
            fonts.push(font);
        }
        if let Some(change) = Button::of_dialog(dialog, ControlId::UnlockChange.id()) {
            change.drop_anywhere();
        }
        let purpose = self.proposal.borrow().purpose().clone();
        let tips: Vec<(Hwnd, &str)> = [
            (MAIN, purpose.main_tip()),
            (DISMISS, purpose.dismiss_tip()),
            (ControlId::UnlockChange.id(), "unlock.tip_change"),
        ]
        .into_iter()
        .filter_map(|(id, key)| Some((dialog::item(dialog, id)?, text(key))))
        .collect();
        let buttons: Vec<Hwnd> = tips.iter().map(|(button, _)| *button).collect();
        if let Ok(tooltip) = Tooltip::create(dialog, &buttons) {
            for (button, tip) in tips {
                tooltip.set(button, tip);
            }
            let _ = self.tips.set(tooltip);
        }
        self.paint(dialog);
        dialog.set_timer(POLL, POLL_MS);
        Opened {
            focus: ControlId::UnlockPrograms.id(),
            fonts,
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Command { id } if id == MAIN => self.press(dialog),
            DialogMessage::Command { id } if id == DISMISS => {
                self.dismiss();
                return false;
            }
            DialogMessage::Command { id } if id == ControlId::UnlockChange.id() => {
                self.change(dialog, None);
            }
            DialogMessage::RowChecked { id, row, checked } => {
                if !self.painting.get() {
                    self.row_checked(dialog, id, row, checked);
                }
            }
            DialogMessage::Edited { id } if id == ControlId::UnlockPrograms.id() => {
                if !self.painting.get()
                    && let Some([programs, _]) = self.lists.get()
                {
                    if let Some(row) = programs.selected() {
                        self.select(row);
                    }
                    self.paint_soon(dialog);
                }
            }
            DialogMessage::ContextMenu { target, at }
                if (self.lists.get()).is_some_and(|[programs, _]| programs.hwnd() == target) =>
            {
                self.change(dialog, at);
            }
            DialogMessage::Reply => {
                self.replies.set(false);
                self.paint(dialog);
            }
            DialogMessage::Timer { id } if id == POLL => self.poll(dialog),
            _ => return false,
        }
        true
    }

    fn info_tip(&self, id: u16, row: usize) -> Option<String> {
        self.read(|proposal, words| {
            if id == ControlId::UnlockPrograms.id() {
                proposal.program_tip(words, row)
            } else {
                proposal.item_tip(self.row.get(), row)
            }
        })
    }

    fn later_captions(&self) -> Vec<(String, bool)> {
        let main = self.proposal.borrow().purpose().command();
        vec![
            (self.strings.text(main).to_owned(), true),
            (self.strings.text("button.close").to_owned(), false),
        ]
    }

    fn buttons_sized(&self, dialog: Hwnd, _width: Px) {
        self.fit_lists(dialog);
        self.show_unchecked(dialog);
    }

    fn colors_changed(&self, dialog: Hwnd) {
        if let Some(lists) = self.lists.get() {
            for list in lists {
                list.set_icons();
            }
        }
        // The main button has its purpose's glyph again.
        self.shield.set(None);
        self.paint(dialog);
    }

    fn closed(&self, dialog: Hwnd) {
        dialog.kill_timer(POLL);
        if let Some(lists) = self.lists.get() {
            for list in lists {
                list.close();
            }
        }
        self.main.created().work.borrow_mut().unlock.stop_dialog();
    }
}
