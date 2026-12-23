//! Owns the UI's Queue client and the File operations page. Engine wakes reach
//! the main window; only that window accepts snapshots and runs lifecycle
//! decisions. The failure dialog of a new folder reads its outcome on demand.

mod drives;
mod page;

use super::work::{QueueAccepted, QueueClient, QueueEngine};
use crate::core::captions::{DialogCaptions, DialogItem};
use crate::core::drives::Card;
use crate::core::file_operations::cost::Cost;
use crate::core::file_operations::page::{Sheet, Step, front};
use crate::core::file_operations::retries::{self, Chosen, LocalDrives, Retrial};
use crate::core::file_operations::{self, Failure, QueueAction, Taskbar};
use crate::core::header_sort::HeaderSort;
use crate::core::ids::{ControlId, DialogId};
use crate::core::layout::{Px, Rect};
use crate::core::operations::{Presentation, QueueStep, Source, SourceStep};
use crate::core::text::Strings;
use crate::core::work::Retirement;
use crate::win::Hwnd;
use crate::win::clipboard::ClipboardFiles;
use crate::win::controls::{Edit, ListColumn, ListView};
use crate::win::dialog::{self, DialogMessage, DialogProc, Opened};
use crate::win::drop_target::DropSource;
use crate::win::file_operations::{QUEUE_CHANGED, TaskbarProgress};
use crate::win::gdi::{Font, TextMeter};
use crate::win::locale::WindowsNumbers;
use gozler_fileops::{Operation, OperationId, Request, SpeedSettings, State, Taken, Wait};
use page::Page;
pub(super) use page::PageAction;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Between two rows that a list scrolls while something is held at its edge:
/// a long list scrolls quickly, and a short hold moves it a row or two.
pub(super) const DRAG_SCROLL_MS: u32 = 100;

/// Item and Reason, in the failure dialog.
const REPORT_COLUMNS: usize = 2;

/// The queue and the File operations page.
pub(super) struct FileOperations {
    owner: Hwnd,
    queue: QueueClient,
    strings: RefCell<Strings>,
    /// The File operations page, made the first time it opens; `None` inside
    /// when it could not open.
    page: OnceCell<Option<Rc<Page>>>,
    /// Where the files of each copy or move came from, until the source
    /// hears what became of them.
    sources: RefCell<HashMap<OperationId, FilesSource>>,
    /// The operations that run first once they join the queue.
    first: RefCell<HashSet<OperationId>>,
    /// From Edit until its dialog closed. Another press meanwhile, such as a
    /// held Enter, would open the dialog again after it.
    editing: Cell<bool>,
    /// Made at the first operation, because the taskbar's interface costs
    /// start-up time.
    taskbar: OnceCell<TaskbarProgress>,
    actions: Rc<RefCell<Vec<PageAction>>>,
}

/// Where the files that an operation copies or moves came from.
pub(super) enum FilesSource {
    /// The clipboard, which Paste read; a move of cut files tells it that
    /// they moved.
    Paste(ClipboardFiles),
    /// A drop whose source keeps its files until the operation ends.
    Drop(DropSource),
}

impl FilesSource {
    pub(super) fn kind(&self) -> Source {
        match self {
            FilesSource::Paste(files) => Source::Paste { cut: files.cut },
            FilesSource::Drop(_) => Source::Drop,
        }
    }
}

impl FileOperations {
    /// Adopts a fully restored queue. The page stays lazy.
    pub(super) fn new(owner: Hwnd, queue: QueueClient, strings: Strings) -> FileOperations {
        FileOperations {
            owner,
            queue,
            strings: RefCell::new(strings),
            page: OnceCell::new(),
            sources: RefCell::new(HashMap::new()),
            first: RefCell::default(),
            editing: Cell::default(),
            taskbar: OnceCell::new(),
            actions: Rc::default(),
        }
    }

    /// The entries that deletes and moves take, which the lists leave out.
    /// Read before [`Self::snapshot`], so every operation they have as
    /// ended is in it.
    pub(super) fn taken(&self) -> Arc<Taken> {
        self.queue.taken()
    }

    pub(super) fn engine(&self) -> QueueEngine {
        self.queue.engine()
    }

    /// Puts the operation `id` before the one that runs, as Run first on the
    /// page does, as soon as it joins the queue.
    pub(super) fn run_first(&self, id: OperationId) {
        self.first.borrow_mut().insert(id);
    }

    /// Every operation in the queue now.
    pub(super) fn snapshot(&self) -> Arc<[Operation]> {
        self.queue.snapshot()
    }

    pub(super) fn local_drives(&self) -> Arc<LocalDrives> {
        self.queue.local_drives()
    }

    pub(super) fn exit_counts(&self) -> file_operations::ExitCounts {
        self.queue.exit_counts()
    }

    pub(super) fn operation(&self, id: OperationId) -> Option<Operation> {
        self.queue.operation(id)
    }

    pub(super) fn synchronize(&self, id: OperationId) {
        self.queue.synchronize(id);
    }

    pub(super) fn take_synchronized(&self, id: OperationId) -> Option<bool> {
        self.queue.take_synchronized(id)
    }

    pub(super) fn is_pending(&self, id: OperationId) -> bool {
        self.queue.is_pending(id)
    }

    pub(super) fn request_refresh(&self) {
        self.queue.refresh();
    }

    pub(super) fn take_retired(&self) -> Retirement {
        let mut retired = self.queue.take_retired();
        if let Some(page) = self.made() {
            retired.append(std::mem::take(&mut *page.retired.borrow_mut()));
        }
        retired
    }

    pub(super) fn update(&self) -> Vec<QueueAccepted> {
        let accepted = self.queue.update();
        self.advance_first();
        if let Some(page) = self.made() {
            for reply in &accepted {
                if let QueueAccepted::Moved(id, true) = reply {
                    page.moved.set(Some(*id));
                }
            }
            page.order_checked();
        }
        accepted
    }

    /// Moves the operations of `first` that joined the queue. One that is
    /// prepared or edited has not joined it yet.
    fn advance_first(&self) {
        let snapshot = self.queue.snapshot();
        self.first.borrow_mut().retain(|&id| {
            let state = (snapshot.iter().find(|one| one.id == id)).map(|one| &one.state);
            match state {
                None => self.queue.is_pending(id),
                Some(
                    State::Preparing
                    | State::Prepared(_)
                    | State::Waiting {
                        reason: Wait::Edit, ..
                    },
                ) => true,
                Some(State::Waiting { .. }) => {
                    if let Some(front) = front(&snapshot) {
                        self.queue.move_waiting(id, Some(front));
                    }
                    false
                }
                Some(_) => false,
            }
        });
    }

    pub(super) fn release_comparison(&self, comparison: Arc<gozler_fileops::Comparison>) {
        self.queue.release_comparison(comparison);
    }

    pub(super) fn set_transfer_limit(&self, limit: gozler_fileops::TransferLimit) {
        self.queue.set_transfer_limit(limit);
    }

    /// Prepares `request` with its accepted policy; the main window submits
    /// it when ready. `source` is where the files
    /// that the request copies or moves came from, which hears what became
    /// of them.
    pub(super) fn start(
        &self,
        request: Request,
        settings: SpeedSettings,
        source: Option<FilesSource>,
    ) -> OperationId {
        let id = self.queue.prepare(request, settings);
        if let Some(source) = source {
            self.sources.borrow_mut().insert(id, source);
        }
        id
    }

    pub(super) fn synchronize_to(
        &self,
        source: std::path::PathBuf,
        destination: gozler_fileops::Destination,
        mirror: bool,
        settings: SpeedSettings,
    ) -> OperationId {
        self.queue
            .synchronize_to(source, destination, mirror, settings)
    }

    pub(super) fn accept(&self, request: Request, settings: SpeedSettings) -> OperationId {
        self.queue.accept(request, settings)
    }

    pub(super) fn resolve(&self, id: OperationId, request: Request, source: Option<FilesSource>) {
        if let Some(source) = source {
            self.sources.borrow_mut().insert(id, source);
        }
        self.queue.resolve(id, request);
    }

    pub(super) fn resolved(&self, id: OperationId, accepted: bool) -> Option<Source> {
        if !accepted {
            let source = self.sources.borrow_mut().remove(&id);
            if let Some(FilesSource::Drop(source)) = source {
                source.end(false);
            }
        }
        self.sources.borrow().get(&id).map(FilesSource::kind)
    }

    pub(super) fn take_actions(&self) -> Vec<PageAction> {
        std::mem::take(&mut *self.actions.borrow_mut())
    }

    pub(super) fn fail_intake(&self, id: OperationId) {
        self.queue.fail_intake(id);
    }

    pub(super) fn run(&self, step: QueueStep) {
        match step {
            QueueStep::Submit { id } => self.queue.submit(id),
            QueueStep::Release(id) => self.queue.release(id),
            QueueStep::Remove(id) => self.queue.remove(id),
        }
    }

    /// Tells an operation's source what `step` says became of its files.
    /// Calls the source, which can be another program.
    pub(super) fn tell_source(&self, step: SourceStep) {
        match step {
            SourceStep::Pasted { id, moved } => {
                let source = self.sources.borrow_mut().remove(&id);
                if let Some(FilesSource::Paste(files)) = source
                    && moved
                {
                    files.moved();
                }
            }
            SourceStep::Ended { id, succeeded } => {
                let source = self.sources.borrow_mut().remove(&id);
                match source {
                    Some(FilesSource::Drop(dropped)) => dropped.end(succeeded),
                    Some(FilesSource::Paste(files)) if succeeded && files.cut => files.moved(),
                    _ => {}
                }
            }
        }
    }

    /// What the status bar's menu asks of a transfer.
    pub(super) fn act(&self, id: OperationId, action: QueueAction) {
        // Of a retry, its operation, so Cancel ends those behind it too.
        let id = retries::row_of(&self.queue.snapshot(), id);
        match action {
            QueueAction::Pause => self.queue.set_paused(id, true),
            QueueAction::Resume => self.queue.set_paused(id, false),
            QueueAction::Cancel => self.queue.cancel(id),
            // Shows the page, which the window does.
            QueueAction::Report => {}
        }
    }

    /// One call to the queue that the page's core decided.
    pub(super) fn step(&self, step: Step) {
        match step {
            Step::Pause(id, paused) => self.queue.set_paused(id, paused),
            Step::Continue(id) => self.queue.resume(id),
            Step::Move(id, before) => self.queue.move_waiting(id, Some(before)),
            // The answer opens the dialog.
            Step::Edit(id) => {
                if !self.editing.replace(true) {
                    self.queue.edit(id);
                }
            }
            Step::Cancel(id) => self.queue.cancel(id),
            Step::Dismiss(id) => self.queue.dismiss(id),
            // Everything that it still lists.
            Step::Clear(id) => self.queue.remove(id),
        }
    }

    /// The queue refused Edit, so no dialog opens.
    pub(super) fn edit_refused(&self) {
        self.editing.set(false);
    }

    /// Edit's dialog closed without Save.
    pub(super) fn end_edit(&self, id: OperationId) {
        self.editing.set(false);
        self.queue.end_edit(id);
    }

    /// Save in Edit's dialog: `request`, which costs `cost`, replaces the old
    /// one. `first` is the dialog's Run first.
    pub(super) fn save_edit(
        &self,
        id: OperationId,
        request: Request,
        cost: Option<Box<Cost>>,
        first: bool,
    ) {
        self.editing.set(false);
        if first {
            self.run_first(id);
        } else {
            self.first.borrow_mut().remove(&id);
        }
        self.queue.save(id, request, cost);
    }

    /// Lets go of the clipboard that a Paste came from. It keeps its cut
    /// files, because the operation no longer moves all of them.
    pub(super) fn release_paste(&self, id: OperationId) {
        let mut sources = self.sources.borrow_mut();
        if matches!(sources.get(&id), Some(FilesSource::Paste(_))) {
            sources.remove(&id);
        }
    }

    pub(super) fn move_before(&self, id: OperationId, before: Option<OperationId>) {
        self.queue.move_waiting(id, before);
    }

    pub(super) fn clear(&self, files: Chosen) {
        self.queue.clear(files);
    }

    /// Runs the files of `retrial` again, except those at `kept`.
    pub(super) fn retry(&self, retrial: Arc<Retrial>, kept: HashSet<PathBuf>) {
        self.queue.retry(retrial, kept);
    }

    /// Whether the page exists, which the first call makes. Without it the
    /// operations show only in the status bar and on the taskbar button.
    pub(super) fn make_page(&self) -> bool {
        self.page().is_some()
    }

    /// Shows the sheet of `next`, as [`Page::show`] does.
    pub(super) fn show(&self, next: Arc<Presentation>, current: bool) {
        if let Some(page) = self.page() {
            page.show(next, current);
        }
    }

    /// Shows `cards` on the page's drive cards.
    pub(super) fn show_drives(&self, cards: Vec<Card>) {
        if let Some(page) = self.made() {
            page.show_drives(cards);
        }
    }

    /// Runs `use_sheet` with the newest sheet that the page shows.
    pub(super) fn with_sheet<T>(&self, use_sheet: impl FnOnce(&Sheet) -> T) -> Option<T> {
        self.made()?.with_sheet(use_sheet)
    }

    /// Places the page in `area`, or hides it without one.
    pub(super) fn prepare_place(
        &self,
        area: Option<Rect>,
        moves: &mut Vec<(Hwnd, Rect)>,
        shown: &mut Vec<(Hwnd, bool)>,
    ) {
        if let Some((page, hwnd)) = self.made().and_then(|page| Some((page, page.hwnd.get()?))) {
            if area.is_none() {
                page.leave();
            }
            moves.extend(area.map(|area| (hwnd, area)));
            shown.push((hwnd, area.is_some()));
        }
    }

    pub(super) fn contains(&self, control: Hwnd) -> bool {
        self.made()
            .and_then(|page| page.hwnd.get())
            .is_some_and(|hwnd| hwnd.is_parent_of(control))
    }

    /// The page's control that takes the keyboard first.
    pub(super) fn home(&self) -> Option<Hwnd> {
        self.made().map(|page| page.home())
    }

    /// The page's Find box, while it shows.
    pub(super) fn find(&self) -> Option<Edit> {
        self.made().and_then(|page| page.find())
    }

    /// Shows `state` on the owner's taskbar button.
    pub(super) fn show_taskbar(&self, state: Taskbar) {
        if state == Taskbar::None && self.taskbar.get().is_none() {
            return;
        }
        (self.taskbar)
            .get_or_init(|| TaskbarProgress::new(self.owner))
            .show(state);
    }

    /// Explorer made the owner's taskbar button again, which shows no
    /// progress until the next [`Self::show_taskbar`].
    pub(super) fn forget_taskbar(&self) {
        if let Some(taskbar) = self.taskbar.get() {
            taskbar.forget();
        }
    }

    /// Words the page in the language of `strings`; the operations' own
    /// texts follow with the next sheet.
    pub(super) fn set_strings(&self, strings: Strings) {
        self.strings.replace(strings.clone());
        if let Some(page) = self.made() {
            page.set_strings(strings);
        }
    }

    /// Gives the page Windows' regional formats, after they changed.
    pub(super) fn set_numbers(&self, numbers: &WindowsNumbers) {
        if let Some(page) = self.made() {
            page.set_numbers(numbers.clone());
        }
    }

    /// Shows or hides the page's icons, after icons were shown or hidden.
    pub(super) fn apply_glyphs(&self) {
        if let Some((page, hwnd)) = self.made().and_then(|page| Some((page, page.hwnd.get()?))) {
            page.restyle(hwnd);
        }
    }

    /// The owner's `WM_DESTROY`: no wake reaches the owner any more, every
    /// operation stops so that Continue finishes it at the next start, and
    /// the window goes. The process then ends without dropping the queue.
    pub(super) fn close(&self) -> std::sync::mpsc::Receiver<std::io::Result<()>> {
        let saved = self.queue.close();
        // The closed queue ends no more operations, so each source hears
        // that its operation failed.
        let sources = std::mem::take(&mut *self.sources.borrow_mut());
        drop(sources);
        if let Some(page) = self.made() {
            page.destroy();
        }
        saved
    }

    fn page(&self) -> Option<&Rc<Page>> {
        let made = self.page.get_or_init(|| {
            let strings = self.strings.borrow().clone();
            let queue = self.queue.clone();
            match Page::open(self.owner, queue, strings, Rc::clone(&self.actions)) {
                Ok(page) => Some(page),
                Err(error) => {
                    self.actions.borrow_mut().push(PageAction::Log(format!(
                        "The File operations page did not open: {error}"
                    )));
                    self.owner.post(QUEUE_CHANGED);
                    None
                }
            }
        });
        made.as_ref()
    }

    /// Has the page say that a press still waits, as `text` words it.
    pub(super) fn show_waiting(&self, text: Option<String>) {
        if let Some(page) = self.made() {
            page.show_waiting(text);
        }
    }

    /// The page, if it was made.
    fn made(&self) -> Option<&Rc<Page>> {
        self.page.get().and_then(Option::as_ref)
    }
}

/// Shows what failed in an ended operation: the failure dialog, or a
/// message box when nothing is listed. It runs its own message loop, and
/// gives back the failure.
pub(super) fn show_failure(owner: Hwnd, strings: &Strings, failure: Failure) -> Failure {
    if failure.rows.is_empty() {
        // A refusal, or a full disk before any entry failed, lists
        // nothing, so the message stands alone.
        let text = format!("{}\n\n{}", failure.instruction, failure.body);
        dialog::error_box(Some(owner), &text, &failure.title);
        return failure;
    }
    let mut captions = DialogCaptions::new(DialogId::FileOperationsFailed, strings);
    captions.title.clone_from(&failure.title);
    let dialog = FailureDialog {
        failure,
        sort: Cell::new(None),
        list: OnceCell::new(),
        columns: [
            strings.text("file_operations.column_item").to_owned(),
            strings.text("file_operations.column_reason").to_owned(),
        ],
    };
    let _ = dialog::run_modal(owner, DialogId::FileOperationsFailed, &captions, &dialog);
    dialog.failure
}

/// The failure dialog (DESIGN.md: File operations): what went wrong, how many
/// items were done, and each entry that failed or was skipped with its reason.
struct FailureDialog {
    failure: Failure,
    columns: [String; REPORT_COLUMNS],
    /// `None` until the person clicks a header.
    sort: Cell<Option<HeaderSort>>,
    list: OnceCell<ListView>,
}

impl FailureDialog {
    /// The path and the reason that the list's row `row` shows.
    fn row(&self, row: usize) -> Option<&[String; 2]> {
        let entry = self.failure.orders.entry(self.sort.get(), row)?;
        self.failure.rows.get(entry)
    }

    fn sort(&self, column: usize) {
        let Some(list) = self.list.get() else {
            return;
        };
        let orders = &self.failure.orders;
        let shown = self.sort.get();
        let sort = HeaderSort::clicked(shown, column);
        let focused =
            (list.focused()).and_then(|row| orders.row(sort, orders.entry(shown, row as usize)?));
        self.sort.set(Some(sort));
        list.show_sorted(REPORT_COLUMNS, sort, focused);
    }
}

impl DialogProc for FailureDialog {
    fn init(&self, dialog: Hwnd) -> Opened {
        let mut fonts = Vec::new();
        if let Some(instruction) = dialog::item(dialog, ControlId::FailedInstruction.id()) {
            instruction.set_text(&self.failure.instruction);
            if let Ok(font) = Font::of(instruction).and_then(|font| font.instruction()) {
                instruction.set_font(&font);
                fonts.push(font);
            }
        }
        if let Some(body) = dialog::item(dialog, ControlId::FailedBody.id()) {
            body.set_text(&self.failure.body);
        }
        if let Some(list) = ListView::of_dialog(dialog, ControlId::FailedList.id()) {
            let width = list.hwnd().client_size().width;
            let path = Px(width.0 * 3 / 5);
            for (index, (header, width)) in
                self.columns.iter().zip([path, width - path]).enumerate()
            {
                list.insert_column(
                    index,
                    &ListColumn {
                        header,
                        width,
                        right_aligned: false,
                    },
                );
            }
            let _ = self.list.set(list);
            list.set_count(self.failure.rows.len() as u64);
            list.show_info_tips();
        }
        Opened {
            focus: DialogItem::Cancel.id(),
            fonts,
        }
    }

    fn message(&self, _: Hwnd, message: DialogMessage) -> bool {
        match message {
            DialogMessage::ColumnClicked { id, column } if id == ControlId::FailedList.id() => {
                self.sort(column);
                true
            }
            _ => false,
        }
    }

    fn list_cell(&self, id: u16, row: u64, column: usize) -> Option<String> {
        if id != ControlId::FailedList.id() {
            return None;
        }
        let text = self.row(usize::try_from(row).ok()?)?.get(column)?;
        if column == 0
            && let Some(list) = self.list.get()
            && let Ok(font) = Font::of(list.hwnd())
        {
            let room = list.column_width(0)
                - crate::core::layout::column_sizing::cell_width(
                    Px(0),
                    Px(0),
                    true,
                    list.hwnd().dpi(),
                );
            return Some(TextMeter::new(&font).compact_path(text, room));
        }
        Some(text.clone())
    }

    /// The entry's whole path and reason, which the row can show cut off.
    fn info_tip(&self, id: u16, row: usize) -> Option<String> {
        let [path, reason] = self.row(row).filter(|_| id == ControlId::FailedList.id())?;
        Some(format!(
            "{path}
{reason}"
        ))
    }
}
