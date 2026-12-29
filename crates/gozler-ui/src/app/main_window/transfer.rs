//! The Copy and Move dialog (DESIGN.md: Copy and Move): where to, by which
//! rule, and what that costs before it starts.
//! `core::file_operations::transfer` decides what it says and which entries
//! go; this asks the engine in the background and shows the answers.

use super::MainWindow;
use crate::app::dialogs::refusal_text;
use crate::app::work::transfer::Question;
use crate::core::captions::{DialogCaptions, DialogItem};
use crate::core::commands::{Key, Keystroke};
use crate::core::file_operations::cost::{Cost, Line, Sign};
use crate::core::file_operations::page::{Change, front};
use crate::core::file_operations::policy_names;
use crate::core::file_operations::transfer::{Going, Plan, Weighing, has_others};
use crate::core::glyph::Glyph;
use crate::core::ids::{ControlId, DialogId};
use crate::core::layout::{Px, Rect, icon};
use crate::core::panel;
use crate::core::text::Strings;
use crate::core::typed::{self, Refusal};
use crate::core::unlock::Words;
use crate::core::work::BUSY;
use crate::win::controls::{
    CheckBox, ComboBox, DropDownList, GlyphLabel, ListColumn, ListView, Tooltip,
};
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::gdi::{Font, TextMeter, severity_color};
use crate::win::{self, Hwnd};
use gozler_core::alarm::Severity;
use gozler_fileops::{Destination, Operation, OperationId, Policy, Request};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The timer that reads the answers of the dialog's work.
const POLL: usize = 1;
const POLL_MS: u32 = 50;

/// How many polls lie between two looks at the queue.
const QUEUE_POLLS: u32 = 10;

/// How long the person must stop typing before the dialog asks about the
/// folder, so it does not ask a server for each letter of its name.
const TYPING: Duration = Duration::from_millis(200);

/// The rows that the list shows before it scrolls.
const LIST_ROWS: usize = 5;

/// The warning in [`ListView::set_glyphs`]' yellow half of one glyph.
const WARNING: i32 = 1;

const PATH: u16 = ControlId::TransferPath.id();
const POLICY: u16 = ControlId::TransferPolicy.id();
const LIST: u16 = ControlId::TransferList.id();
const RUN_FIRST: u16 = ControlId::TransferRunFirst.id();
const MIRROR: u16 = ControlId::TransferMirror.id();
const SYNC: u16 = ControlId::TransferSync.id();
const START: u16 = DialogItem::Ok.id();

/// What the dialog opens with.
pub(in crate::app) struct TransferStart {
    pub(in crate::app) moves: bool,
    pub(in crate::app) policy: Policy,
    /// The box's text, and the part of it selected.
    pub(in crate::app) text: String,
    pub(in crate::app) selected: (usize, usize),
    /// The active panel's folder, which a relative path is in.
    pub(in crate::app) folder: String,
    /// The known folder prefix, which [`typed::destination`] keeps
    /// unexpanded.
    pub(in crate::app) other: String,
    /// The name of the one entry it acts on; `None` for several.
    pub(in crate::app) one: Option<String>,
    /// Mirror and Sync act on one folder only.
    pub(in crate::app) single_folder: bool,
    /// The waiting operation that the dialog changes; `None` for a new one.
    pub(in crate::app) edited: Option<OperationId>,
}

impl TransferStart {
    /// What Edit's dialog opens with, over the `entries` that `operation`
    /// has; `None` for one that has no such dialog. No panel is in front of
    /// it, so a relative path is in the folder of the first entry.
    fn edit(operation: &Operation, entries: &[PathBuf]) -> Option<TransferStart> {
        let request = &*operation.request;
        let (Request::Copy {
            policy,
            destination,
            ..
        }
        | Request::Move {
            policy,
            destination,
            ..
        }) = request
        else {
            return None;
        };
        let first = entries.first()?;
        let folder = first.parent().unwrap_or(first);
        let one = (entries.len() == 1).then(|| first.file_name().unwrap_or_default());
        let (other, name) = typed::parts(destination);
        let units = |text: &str| text.encode_utf16().count();
        let start = units(&other);
        let selected = if name.is_empty() {
            (0, start)
        } else {
            (start, start + units(panel::stem(&name, false)))
        };
        Some(TransferStart {
            moves: matches!(request, Request::Move { .. }),
            policy: *policy,
            text: format!("{other}{name}"),
            selected,
            folder: folder.to_string_lossy().into_owned(),
            other,
            one: one.map(|name| name.to_string_lossy().into_owned()),
            single_folder: false,
            edited: Some(operation.id),
        })
    }
}

pub(super) enum Action {
    Transfer(Policy),
    Synchronize { mirror: bool },
}

/// What the person starts.
pub(super) struct Order {
    pub(super) destination: Destination,
    pub(super) action: Action,
    pub(super) going: Going,
    /// Run first.
    pub(super) first: bool,
}

impl MainWindow {
    /// Shows the dialog over `sources`, with the title and the main button
    /// that `captions` give it; `None` after Cancel.
    pub(super) fn ask_transfer(
        &self,
        hwnd: Hwnd,
        captions: &DialogCaptions,
        start: TransferStart,
        sources: Vec<PathBuf>,
    ) -> Option<Order> {
        let recent = self.model.borrow().destinations().to_vec();
        let state = Transfer {
            main: self,
            recent: RefCell::new(recent.clone()),
            strings: self.model.borrow().strings().clone(),
            plan: RefCell::new(Plan::new(sources, start.moves, start.policy)),
            title: captions.title.clone(),
            other: RefCell::new(start.other.clone()),
            start,
            destination: RefCell::new(None),
            typed: Cell::new(None),
            asked: Cell::new(None),
            polls: Cell::new(0),
            chosen: RefCell::new(None),
            list: OnceCell::new(),
            meter: OnceCell::new(),
            tips: OnceCell::new(),
        };
        if let Err(error) = dialog::run_modal(hwnd, DialogId::Transfer, captions, &state) {
            self.log_error(format!("The Copy dialog did not open: {error}"));
        }
        let left = state.recent.into_inner();
        let gone: Vec<String> = (recent.into_iter())
            .filter(|folder| !left.contains(folder))
            .collect();
        if !gone.is_empty() {
            let accepted = self.model.borrow_mut().forget_destinations(&gone);
            self.apply(hwnd, accepted);
        }
        let mut plan = state.plan.into_inner();
        let order = state
            .chosen
            .into_inner()
            .map(|(destination, action, first)| Order {
                destination,
                action,
                going: plan.finish(),
                first,
            });
        self.created().work.borrow_mut().retire(plan.close());
        order
    }

    /// Edit's dialog over `entries`, while the queue holds the operation
    /// `id`. Save gives it the new request. The rule and the folder stay its
    /// own: the next copy starts with neither.
    pub(super) fn edit_transfer(&self, hwnd: Hwnd, id: OperationId, entries: Vec<PathBuf>) {
        let Some(operations) = self.file_operations.get() else {
            return;
        };
        let start = (operations.operation(id))
            .filter(|operation| operation.editable)
            .and_then(|operation| TransferStart::edit(&operation, &entries));
        let Some(start) = start else {
            operations.end_edit(id);
            self.retire_paths(entries);
            return;
        };
        let moves = start.moves;
        let offered = entries.len();
        let captions = DialogCaptions::edit(self.model.borrow().strings(), moves);
        let Some(Order {
            destination,
            action: Action::Transfer(policy),
            going,
            first,
        }) = self.ask_transfer(hwnd, &captions, start, entries)
        else {
            operations.end_edit(id);
            return;
        };
        if going.sources.len() < offered {
            operations.release_paste(id);
        }
        let (request, cost) = going.into_request(moves, policy, destination);
        operations.save_edit(id, request, cost, first);
    }

    /// Gives the page the cost of an operation that Edit changed; without
    /// one, the page asks for it.
    pub(super) fn show_cost(&self, id: OperationId, cost: Option<Box<Cost>>) {
        (self.created().work.borrow_mut().transfer).stop_pricing();
        (self.model.borrow_mut()).change_page(Change::Cost(id, cost));
    }

    /// Hands to the page what it lacked: the cost of a waiting operation, or
    /// more about a listed file.
    pub(super) fn take_page_facts(&self) {
        let (priced, looked) = {
            let work = &mut self.created().work.borrow_mut().transfer;
            (work.take_priced(), work.take_looked())
        };
        let changes = [
            priced.map(|(id, cost)| Change::Cost(id, cost.map(Box::new))),
            looked.map(|(file, look)| Change::Read(file, look)),
        ];
        for change in changes.into_iter().flatten() {
            self.model.borrow_mut().change_page(change);
            self.start_list_passes();
        }
    }

    /// Finds out what the page lacks of what it shows: the cost of a waiting
    /// operation, or more about a listed file.
    pub(super) fn find_page_facts(&self) {
        let Some(operations) = self.file_operations.get() else {
            return;
        };
        let unread = operations
            .with_sheet(|sheet| sheet.unread.clone())
            .flatten();
        if let Some(file) = unread {
            self.created().work.borrow_mut().transfer.look(file);
        }
        let unpriced = operations
            .with_sheet(|sheet| {
                sheet
                    .unpriced()
                    .map(|one| (one.id, Arc::clone(&one.request)))
            })
            .flatten();
        if let Some((id, request)) = unpriced {
            let engine = operations.engine();
            (self.created().work.borrow_mut().transfer).price(engine, id, request);
        }
    }
}

/// Windows' text for the error `code`.
fn error_text(code: u32) -> String {
    win::error_text(&std::io::Error::from_raw_os_error(code as i32))
}

struct Transfer<'a> {
    main: &'a MainWindow,
    strings: Strings,
    start: TransferStart,
    title: String,
    /// [`TransferStart::other`], or the folder that Browse or the box's list
    /// gave.
    other: RefCell<String>,
    /// The folders that the box lists, without the ones that `Shift+Delete`
    /// took out.
    recent: RefCell<Vec<String>>,
    plan: RefCell<Plan>,
    /// Where the box's text leads, as the last question had it.
    destination: RefCell<Option<Destination>>,
    /// When the person typed last, until the dialog asks about it.
    typed: Cell<Option<Instant>>,
    /// When the open question was asked, until its answer or until the lines
    /// say that they count.
    asked: Cell<Option<Instant>>,
    polls: Cell<u32>,
    chosen: RefCell<Option<(Destination, Action, bool)>>,
    /// Only for several entries.
    list: OnceCell<ListView>,
    meter: OnceCell<Font>,
    tips: OnceCell<Tooltip>,
}

impl Transfer<'_> {
    fn read<T>(&self, read: impl FnOnce(&Plan, &Words) -> T) -> T {
        let numbers = self.main.numbers.borrow();
        let words = Words {
            strings: &self.strings,
            numbers: &*numbers,
            windows: &error_text,
        };
        read(&self.plan.borrow(), &words)
    }

    /// Mirror and Sync show for a copy that starts here, because a waiting
    /// copy can't become one of them.
    fn offers_sync(&self) -> bool {
        !self.start.moves && self.start.edited.is_none()
    }

    fn resolve(&self, dialog: Hwnd) -> Result<Option<Destination>, Refusal> {
        let text = dialog::item(dialog, PATH).map_or_else(String::new, |path| path.text());
        typed::destination(
            &text,
            &self.start.folder,
            &self.other.borrow(),
            self.start.one.as_deref(),
            |name| std::env::var(name).ok(),
        )
    }

    /// Asks what a transfer to the folder of the box costs, unless the last
    /// question was the same.
    fn ask(&self, dialog: Hwnd) {
        self.typed.set(None);
        let destination = self.resolve(dialog).ok().flatten();
        if *self.destination.borrow() == destination {
            self.paint_buttons(dialog);
            return;
        }
        self.destination.replace(destination.clone());
        let question =
            destination
                .zip(self.main.file_operations.get())
                .map(|(destination, operations)| Question {
                    engine: operations.engine(),
                    sources: Arc::clone(self.plan.borrow().sources()),
                    destination,
                    moves: self.start.moves,
                    edited: self.start.edited,
                });
        self.asked.set(question.as_ref().map(|_| Instant::now()));
        match question {
            Some(question) => {
                self.plan.borrow_mut().ask();
                (self.main.created().work.borrow_mut().transfer).ask(question);
                self.paint_buttons(dialog);
            }
            None => {
                self.plan.borrow_mut().forget(false);
                (self.main.created().work.borrow_mut().transfer).stop_asking();
                self.paint(dialog);
            }
        }
        self.paint_waits(dialog);
    }

    /// Decides again which entries go. The verdict of a short selection is
    /// there at once, so nothing on screen lags a press.
    fn weigh(&self, dialog: Hwnd, weighing: Option<Weighing>) {
        if let Some(weighing) = weighing {
            (self.main.created().work.borrow_mut().transfer).weigh(weighing);
        }
        self.decide();
        self.paint(dialog);
    }

    fn decide(&self) -> bool {
        let verdict = (self.main.created().work.borrow_mut().transfer).take_verdict();
        let is_news = verdict.is_some();
        if let Some(verdict) = verdict {
            self.plan.borrow_mut().decide(verdict);
        }
        is_news
    }

    /// Reads the answers that came since the last poll.
    fn poll(&self, dialog: Hwnd) {
        if (self.typed.get()).is_some_and(|typed| typed.elapsed() >= TYPING) {
            self.ask(dialog);
        }
        let found = (self.main.created().work.borrow_mut().transfer).take_found();
        if let Some(found) = found {
            self.asked.set(None);
            let weighing = self.plan.borrow_mut().accept(Arc::new(found));
            self.weigh(dialog, weighing);
            self.paint_waits(dialog);
        } else if self.decide() {
            self.paint(dialog);
        } else if (self.asked.get()).is_some_and(|asked| asked.elapsed() >= BUSY) {
            self.asked.set(None);
            self.plan.borrow_mut().forget(true);
            self.paint(dialog);
        }
        let retired = self.plan.borrow_mut().take_retired();
        self.main.created().work.borrow_mut().retire(retired);
        let polls = self.polls.get() + 1;
        self.polls.set(polls % QUEUE_POLLS);
        if polls == QUEUE_POLLS {
            self.paint_waits(dialog);
        }
    }

    /// Shows the plan as it is now. Everything is set in place, so only what
    /// changed is drawn.
    fn paint(&self, dialog: Hwnd) {
        let lines = self.read(|plan, words| plan.lines(words));
        for (text, sign, line) in [
            (
                ControlId::TransferItems,
                ControlId::TransferItemsSign,
                &lines.items,
            ),
            (
                ControlId::TransferReplaces,
                ControlId::TransferReplacesSign,
                &lines.replaces,
            ),
            (
                ControlId::TransferStays,
                ControlId::TransferStaysSign,
                &lines.stays,
            ),
            (
                ControlId::TransferUses,
                ControlId::TransferUsesSign,
                &lines.uses,
            ),
        ] {
            self.show_line(dialog, text.id(), line);
            if let Some(control) = GlyphLabel::of_dialog(dialog, sign.id()) {
                self.show_sign(control, line.sign);
            }
        }
        if let Some(list) = self.list.get() {
            list.redraw_visible();
        }
        self.paint_buttons(dialog);
    }

    fn show_sign(&self, control: GlyphLabel, sign: Option<Sign>) {
        let side = icon::TEXT_HEIGHT.to_px(control.hwnd().dpi());
        match sign {
            Some(Sign::Warning) => {
                control.show_colored(Glyph::Warning, side, severity_color(Severity::Elevated));
            }
            Some(Sign::Info) => control.show_glyph(Glyph::Info, side),
            None => {}
        }
        control.hwnd().set_visible(sign.is_some());
    }

    /// Shows the text of `line` in the control `id`, and in its tooltip why,
    /// after the whole text where the control cuts it.
    fn show_line(&self, dialog: Hwnd, id: u16, line: &Line) {
        let Some(control) = dialog::item(dialog, id) else {
            return;
        };
        control.set_text(&line.text);
        let is_cut = (self.meter.get()).is_some_and(|font| {
            TextMeter::new(font).width(&line.text) > control.rect_in(dialog).width
        });
        let tip = match (is_cut, line.tip.is_empty()) {
            (false, _) => line.tip.clone(),
            (true, true) => line.text.clone(),
            (true, false) => format!("{}\n{}", line.text, line.tip),
        };
        if let Some(tips) = self.tips.get() {
            tips.set(control, &tip);
        }
    }

    /// The transfers of the queue besides the one that the dialog changes.
    fn others(&self) -> Vec<Operation> {
        let snapshot = (self.main.file_operations.get()).map(|operations| operations.snapshot());
        (snapshot.iter().flat_map(|all| all.iter()))
            .filter(|one| Some(one.id) != self.start.edited)
            .cloned()
            .collect()
    }

    /// Says what the transfer waits for. It costs a copy of the queue's
    /// list, so it runs less often than the rest.
    fn paint_waits(&self, dialog: Hwnd) {
        let Some(first) = CheckBox::of_dialog(dialog, RUN_FIRST) else {
            return;
        };
        let others = self.others();
        let text = self.read(|plan, words| plan.waits(words, &others, first.is_checked()));
        let line = Line {
            text,
            ..Line::default()
        };
        self.show_line(dialog, ControlId::TransferWaits.id(), &line);
        first
            .hwnd()
            .set_enabled(first.is_checked() || front(&others).is_some());
    }

    /// Copy, Move and Save stay disabled while there is nowhere to go or
    /// nothing goes. What was refused says nothing about a path that was typed
    /// since, so Enter works at once.
    fn paint_buttons(&self, dialog: Hwnd) {
        let empty = dialog::item(dialog, PATH).is_none_or(|path| path.text().trim().is_empty());
        let can_start = (self.plan.borrow()).can_start(self.typed.get().is_some());
        dialog::set_ok_enabled(dialog, !empty && can_start);
        for id in [MIRROR, SYNC] {
            if let Some(button) = dialog::item(dialog, id) {
                button.set_enabled(!empty && self.start.single_folder);
            }
        }
    }

    /// Takes away the rows of the dialog that this transfer never needs.
    fn fit_rows(&self, dialog: Hwnd) {
        let place = |id: ControlId| {
            dialog::item(dialog, id.id()).map_or(Rect::default(), |item| item.rect_in(dialog))
        };
        let hide = |ids: &[ControlId]| {
            for id in ids {
                if let Some(control) = dialog::item(dialog, id.id()) {
                    control.set_visible(false);
                }
            }
        };
        let row = place(ControlId::TransferUses).y - place(ControlId::TransferStays).y;
        // From the bottom up, because what is below a row moves.
        if !has_others(&self.others()) {
            hide(&[
                ControlId::TransferWaitsLabel,
                ControlId::TransferWaits,
                ControlId::TransferRunFirst,
            ]);
            let below = place(ControlId::TransferWaits).bottom() + Px(1);
            dialog::heighten(dialog, below, Px(-row.0));
        }
        if !self.start.moves {
            hide(&[
                ControlId::TransferStaysLabel,
                ControlId::TransferStaysSign,
                ControlId::TransferStays,
            ]);
            let below = place(ControlId::TransferUses).y;
            dialog::heighten(dialog, below, Px(-row.0));
        }
        let rows = self.plan.borrow().rows();
        let list = place(ControlId::TransferList);
        if rows < 2 {
            hide(&[ControlId::TransferList]);
            let below = place(ControlId::TransferItems).y;
            dialog::heighten(dialog, below, list.y - below);
            return;
        }
        let Some(view) = ListView::of_dialog(dialog, LIST) else {
            return;
        };
        let columns = [
            ("header.name", false),
            ("header.size", true),
            ("transfer.there", false),
        ];
        for (index, (header, right_aligned)) in columns.into_iter().enumerate() {
            let column = ListColumn {
                header: self.strings.text(header),
                width: Px(0),
                right_aligned,
            };
            view.insert_column(index, &column);
        }
        view.show_boxes();
        view.set_glyphs(&[Glyph::Warning]);
        view.set_count(rows as u64);
        if let Some(height) = view.height(rows.min(LIST_ROWS)) {
            dialog::heighten(dialog, list.bottom(), height - list.height);
        }
        view.auto_fit();
        let _ = self.list.set(view);
    }

    fn row_checked(&self, dialog: Hwnd, row: usize, checked: bool) {
        let Some(list) = self.list.get() else {
            return;
        };
        // A press on one of several selected rows acts on all of them.
        let rows: Vec<usize> = if list.row_state(row as u64).1 {
            std::iter::successors(list.next_selected(None), |&row| {
                list.next_selected(Some(row))
            })
            .filter_map(|row| usize::try_from(row).ok())
            .collect()
        } else {
            vec![row]
        };
        let weighing = self.plan.borrow_mut().tick(rows, checked);
        self.weigh(dialog, weighing);
    }

    fn browse(&self, dialog: Hwnd) {
        let Some(path) = dialog::item(dialog, PATH) else {
            return;
        };
        if let Some(folder) = win::shell::pick_folder(dialog, Some(&path.text())) {
            let text = panel::join(&folder, "");
            self.other.replace(text.clone());
            path.set_text(&text);
            path.focus();
            self.ask(dialog);
        }
    }

    /// Copy, Move, Save, Mirror or Sync.
    fn press(&self, dialog: Hwnd, id: u16) {
        match self.resolve(dialog) {
            Ok(Some(destination)) => {
                // Facts of another folder would leave out the wrong entries, and
                // the button was not judged by those of a path typed again.
                if self.typed.get().is_some()
                    || *self.destination.borrow() != Some(destination.clone())
                {
                    self.plan.borrow_mut().ask();
                }
                let action = if id == START {
                    Action::Transfer(self.plan.borrow().policy())
                } else {
                    Action::Synchronize {
                        mirror: id == MIRROR,
                    }
                };
                let first =
                    CheckBox::of_dialog(dialog, RUN_FIRST).is_some_and(CheckBox::is_checked);
                self.chosen.replace(Some((destination, action, first)));
                dialog::end(dialog, DialogEnd::Ok);
            }
            // The buttons are disabled then.
            Ok(None) => {}
            Err(refusal) => {
                let text = refusal_text(
                    &refusal,
                    self.strings.text("name.characters"),
                    self.strings.text("name.reserved"),
                );
                dialog::error_box(Some(dialog), &text, &self.title);
                if let Some(path) = dialog::item(dialog, PATH) {
                    path.focus();
                }
            }
        }
    }
}

impl DialogProc for Transfer<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        let mut hints = vec![
            (POLICY, "copy_policy.hint"),
            (RUN_FIRST, "transfer.run_first_tip"),
        ];
        if self.offers_sync() {
            hints.extend([
                (MIRROR, "transfer.mirror_hint"),
                (SYNC, "transfer.sync_hint"),
            ]);
        } else {
            for button in [MIRROR, SYNC] {
                if let Some(button) = dialog::item(dialog, button) {
                    button.set_visible(false);
                    // A hidden caption must not widen the other buttons.
                    button.set_text("");
                }
            }
        }
        let lines = [
            ControlId::TransferItems,
            ControlId::TransferReplaces,
            ControlId::TransferStays,
            ControlId::TransferUses,
            ControlId::TransferWaits,
        ];
        let controls: Vec<Hwnd> = (lines.iter().map(|id| id.id()))
            .chain(hints.iter().map(|&(id, _)| id))
            .filter_map(|id| dialog::item(dialog, id))
            .collect();
        if let Ok(tips) = Tooltip::create(dialog, &controls) {
            tips.wrap();
            for (id, hint) in hints {
                if let Some(control) = dialog::item(dialog, id) {
                    tips.set(control, self.strings.text(hint));
                }
            }
            let _ = self.tips.set(tips);
        }
        if let Ok(font) = Font::of(dialog) {
            let _ = self.meter.set(font);
        }
        if let Some(list) = DropDownList::of_dialog(dialog, POLICY) {
            let selected = (Policy::ALL.iter())
                .position(|policy| *policy == self.start.policy)
                .unwrap_or(0);
            list.set_items(&policy_names(&self.strings), selected);
        }
        // `Shift+Delete` reaches `message` before the box cuts its text.
        win::window::own_keys(dialog, true);
        self.fit_rows(dialog);
        if let Some(path) = ComboBox::of_dialog(dialog, PATH) {
            path.set_items(&self.recent.borrow());
            path.hwnd().set_text(&self.start.text);
            path.focus_selected(self.start.selected.0, self.start.selected.1);
        }
        self.ask(dialog);
        self.paint(dialog);
        dialog.set_timer(POLL, POLL_MS);
        Opened {
            focus: PATH,
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::Edited { id: PATH } => {
                self.typed.set(Some(Instant::now()));
                self.paint_buttons(dialog);
            }
            // The box shows the picked folder only after this message, so the
            // next poll reads it.
            DialogMessage::Picked { id: PATH } => {
                let picked = ComboBox::of_dialog(dialog, PATH).and_then(ComboBox::picked);
                if let Some(folder) = picked {
                    self.other.replace(folder);
                    self.typed.set(Some(Instant::now()));
                }
            }
            DialogMessage::Key {
                target,
                keystroke:
                    Keystroke {
                        key: Key::Delete,
                        ctrl: false,
                        alt: false,
                        shift: true,
                    },
            } => {
                return ComboBox::of_dialog(dialog, PATH)
                    .is_some_and(|path| path.forget(target, &mut self.recent.borrow_mut()));
            }
            DialogMessage::Edited { id: POLICY } => {
                let policy = DropDownList::of_dialog(dialog, POLICY)
                    .and_then(DropDownList::selected)
                    .and_then(|index| Policy::ALL.get(index).copied());
                if let Some(policy) = policy {
                    let weighing = self.plan.borrow_mut().set_policy(policy);
                    self.weigh(dialog, weighing);
                }
            }
            DialogMessage::RowChecked {
                id: LIST,
                row,
                checked,
            } => self.row_checked(dialog, row, checked),
            DialogMessage::Command { id: RUN_FIRST } => self.paint_waits(dialog),
            DialogMessage::Command { id } if id == ControlId::TransferBrowse.id() => {
                self.browse(dialog);
            }
            DialogMessage::Command {
                id: id @ (START | MIRROR | SYNC),
            } => self.press(dialog, id),
            DialogMessage::Timer { id: POLL } => self.poll(dialog),
            _ => return false,
        }
        true
    }

    fn list_cell(&self, _id: u16, row: u64, column: usize) -> Option<String> {
        let row = usize::try_from(row).ok()?;
        Some(self.read(|plan, words| plan.cell(words, row, column)))
    }

    fn row_box(&self, id: u16, row: usize) -> Option<bool> {
        let plan = self.plan.borrow();
        (id == LIST && row < plan.rows())
            .then(|| plan.shown(row))
            .flatten()
    }

    fn row_icon(&self, id: u16, row: usize) -> Option<i32> {
        let plan = self.plan.borrow();
        (id == LIST && row < plan.rows() && plan.shown(row).is_none()).then_some(WARNING)
    }

    /// Mirror and Sync stand at the left, apart from the button that starts
    /// what the lines above describe.
    fn buttons_sized(&self, dialog: Hwnd, width: Px) {
        if !self.offers_sync() {
            return;
        }
        let ids = [MIRROR, SYNC, START, DialogItem::Cancel.id()];
        let Some(buttons) = (ids.into_iter())
            .map(|id| dialog::item(dialog, id))
            .collect::<Option<Vec<Hwnd>>>()
        else {
            return;
        };
        let first = buttons[0].rect_in(dialog);
        let margin = first.x;
        let gap = buttons[1].rect_in(dialog).x - first.right();
        let right = dialog.client_size().width - margin;
        let places = [
            margin,
            margin + width + gap,
            right - width - width - gap,
            right - width,
        ];
        for (button, x) in buttons.into_iter().zip(places) {
            button.set_rect(Rect { x, width, ..first });
        }
    }

    fn icons_outdated(&self, dialog: Hwnd) {
        if let Some(list) = self.list.get() {
            list.set_glyphs(&[Glyph::Warning]);
        }
        self.paint(dialog);
    }

    fn closed(&self, dialog: Hwnd) {
        win::window::own_keys(dialog, false);
        dialog.kill_timer(POLL);
        if let Some(list) = self.list.get() {
            list.free_boxes();
        }
        (self.main.created().work.borrow_mut().transfer).stop_asking();
    }
}
