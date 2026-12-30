//! Synchronization uses Queue for comparison and execution; this dialog only
//! reads its ready preview through a native virtual list.

use super::MainWindow;
use crate::app::dialogs::refusal_text;
use crate::app::file_operations::FileOperations;
use crate::core::captions::DialogItem;
use crate::core::file_operations::page::Step;
use crate::core::file_operations::{self, QueueAction};
use crate::core::ids::{ControlId as C, DialogId};
use crate::core::layout::{Dpi, Px, Rect, Size};
use crate::core::panel::Side;
use crate::core::settings::Mode;
use crate::core::synchronize::{self, Listing, Preview};
use crate::core::text::Strings;
use crate::core::typed::{self, Refusal};
use crate::core::work;
use crate::win::controls::{CheckBox, Edit, ListColumn, ListView};
use crate::win::dialog::{self, DialogEnd, DialogMessage, DialogProc, Opened};
use crate::win::{self, Hwnd};
use gozler_fileops::{End, OperationId, Request, State, SyncAction};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const POLL: usize = 1;

/// Action and Path.
const COLUMNS: usize = 2;

impl MainWindow {
    /// Opens the Synchronize dialog: on the comparison of `continuing`, which
    /// Continue on the File operations page asked for, or on the panels'
    /// folders.
    pub(super) fn synchronize_folders(&self, hwnd: Hwnd, continuing: Option<OperationId>) {
        let Some(operations) = self.file_operations.get() else {
            return;
        };
        let recovered = continuing.and_then(|id| operations.operation(id));
        let (source, destination, mirror) = match recovered.as_ref() {
            Some(operation)
                if matches!(operation.state, State::Interrupted | State::Compared(_)) =>
            {
                let Request::Synchronize {
                    source,
                    destination,
                    mirror,
                } = &*operation.request
                else {
                    return;
                };
                (
                    source.to_string_lossy().into_owned(),
                    destination.to_string_lossy().into_owned(),
                    *mirror,
                )
            }
            Some(_) => return,
            None if continuing.is_some() => return,
            None => {
                let model = self.model.borrow();
                let panels = model.panels();
                let folder = |side: Side| {
                    if model.mode() == Mode::Commander
                        && matches!(panels.panel(side).view(), crate::core::panel::View::Folder)
                    {
                        panels.panel(side).folder().to_owned()
                    } else {
                        String::new()
                    }
                };
                (
                    folder(panels.active()),
                    folder(panels.active().other()),
                    false,
                )
            }
        };
        let (strings, folder) = {
            let model = self.model.borrow();
            let panels = model.panels();
            let folder = panels.panel(panels.active()).folder().to_owned();
            (model.strings().clone(), folder)
        };
        let state = Synchronize {
            main: self,
            operations,
            listing: Cell::new(Listing::new(&strings)),
            strings,
            source: RefCell::new(source),
            destination: RefCell::new(destination),
            folder,
            mirror,
            continuing,
            preview: RefCell::default(),
            started: Cell::new(None),
            list: OnceCell::new(),
            layout: OnceCell::new(),
            dpi: Cell::new(hwnd.dpi()),
        };
        self.open_dialog(hwnd, DialogId::Synchronize, &state);
        state.clear();
    }
}

struct Synchronize<'a> {
    main: &'a MainWindow,
    operations: &'a FileOperations,
    strings: Strings,
    /// The folders that the boxes opened with or that Browse gave
    /// ([`Self::root`]).
    source: RefCell<String>,
    destination: RefCell<String>,
    /// The active panel's folder, which a relative path is in.
    folder: String,
    mirror: bool,
    continuing: Option<OperationId>,
    preview: RefCell<Preview>,
    /// When the comparison or the commit that runs started.
    started: Cell<Option<Instant>>,
    listing: Cell<Listing>,
    list: OnceCell<ListView>,
    layout: OnceCell<Layout>,
    dpi: Cell<Dpi>,
}

struct Layout {
    dpi: Dpi,
    client: Size,
    minimum: Size,
    controls: Vec<(u16, Hwnd, Rect)>,
}

impl Synchronize<'_> {
    fn text(dialog: Hwnd, id: C) -> String {
        dialog::item(dialog, id.id()).map_or_else(String::new, Hwnd::text)
    }

    fn set_text(dialog: Hwnd, id: C, text: &str) {
        if let Some(control) = dialog::item(dialog, id.id())
            && control.text() != text
        {
            control.set_text(text);
        }
    }

    fn detach(&self) -> Option<OperationId> {
        let preview = self.preview.take();
        let id = preview.id();
        self.release(preview);
        id
    }

    /// Gives the comparison that `preview` holds back to the queue, which
    /// drops it off the window's thread.
    fn release(&self, preview: Preview) {
        if let Preview::Ready { comparison, .. }
        | Preview::Committing { comparison, .. }
        | Preview::Comparing {
            shown: Some(comparison),
            ..
        } = preview
        {
            self.operations.release_comparison(comparison);
        }
    }

    /// How long the comparison or the commit that runs has run.
    fn running_for(&self) -> Option<Duration> {
        let running = matches!(
            *self.preview.borrow(),
            Preview::Comparing { .. } | Preview::Committing { .. }
        );
        self.started
            .get()
            .filter(|_| running)
            .map(|started| started.elapsed())
    }

    fn clear(&self) {
        if let Some(id) = self.detach() {
            self.operations.act(id, QueueAction::Cancel);
        }
    }

    fn invalidate(&self, dialog: Hwnd) {
        self.clear();
        dialog.kill_timer(POLL);
        if let Some(list) = self.list.get() {
            list.set_count(0);
        }
        Self::set_text(dialog, C::SyncSummary, "");
        Self::set_text(dialog, C::SyncHint, self.strings.text("sync.initial"));
        self.enable(dialog);
    }

    /// Enables the controls. A comparison or a commit that runs keeps them
    /// as they were, and `message` refuses what they would do, until it has
    /// run [`work::SLOW`], so a quick one never dims them.
    fn enable(&self, dialog: Hwnd) {
        let slow = self.running_for().is_some_and(|ran| ran >= work::SLOW);
        let committing = slow && matches!(*self.preview.borrow(), Preview::Committing { .. });
        for id in [
            C::SyncSource,
            C::SyncDestination,
            C::SyncSourceBrowse,
            C::SyncDestinationBrowse,
            C::SyncMirror,
        ] {
            if let Some(control) = dialog::item(dialog, id.id()) {
                control.set_enabled(!committing);
            }
        }
        let filled = !Self::text(dialog, C::SyncSource).trim().is_empty()
            && !Self::text(dialog, C::SyncDestination).trim().is_empty();
        if let Some(compare) = dialog::item(dialog, C::SyncCompare.id()) {
            compare.set_enabled(filled && !committing);
        }
        let ready = match &*self.preview.borrow() {
            Preview::Comparing { shown: Some(_), .. } | Preview::Committing { .. } => !slow,
            preview => preview.can_commit(),
        };
        dialog::set_ok_enabled(dialog, ready);
    }

    fn sort(&self, column: usize) {
        let Some(list) = self.list.get() else {
            return;
        };
        let shown = self.listing.get();
        let listing = shown.clicked(column);
        let focused = {
            let preview = self.preview.borrow();
            (preview.comparison().zip(list.focused())).and_then(|(comparison, row)| {
                listing.row(comparison, shown.entry(comparison, row as usize)?)
            })
        };
        self.listing.set(listing);
        list.show_sorted(COLUMNS, listing.sort, focused);
    }

    /// The folder that the box `id` names, or `None` while it is empty. The
    /// `known` folder is a real one, whose name can end in a dot that a typed
    /// name loses, so it is taken as it is. So is a path that starts with
    /// `\\?\`, which asks Windows for exactly the names it holds.
    fn root(
        &self,
        dialog: Hwnd,
        id: C,
        known: &RefCell<String>,
    ) -> Result<Option<PathBuf>, Refusal> {
        let text = Self::text(dialog, id);
        let exact = text.starts_with(r"\\?\") || text == *known.borrow();
        if !text.is_empty() && exact {
            return Ok(Some(text.into()));
        }
        let typed = typed::destination(&text, &self.folder, "", None, |name| {
            std::env::var(name).ok()
        })?;
        Ok(typed.map(|folder| folder.path()))
    }

    fn compare(&self, dialog: Hwnd) {
        let roots = (
            self.root(dialog, C::SyncSource, &self.source),
            self.root(dialog, C::SyncDestination, &self.destination),
        );
        let (source, destination) = match roots {
            (Ok(Some(source)), Ok(Some(destination))) => (source, destination),
            (Err(refusal), _) | (_, Err(refusal)) => {
                let text = refusal_text(
                    &refusal,
                    self.strings.text("name.characters"),
                    self.strings.text("name.reserved"),
                );
                return Self::set_text(dialog, C::SyncHint, &text);
            }
            _ => return,
        };
        // The rows shown stay, with the summary, until the new rows
        // arrive, so comparing again never empties the list.
        // A comparison that replaces one that runs keeps its start, so
        // "Comparing…" and OK stay as they show (`poll`, `enable`).
        let (previous, shown, replaces) = match self.preview.take() {
            Preview::Ready { id, comparison } => (Some(id), Some(comparison), false),
            Preview::Comparing { id, shown } => (Some(id), shown, true),
            preview => {
                let id = preview.id();
                self.release(preview);
                (id, None, false)
            }
        };
        if let Some(id) = previous {
            self.operations.act(id, QueueAction::Cancel);
        }
        dialog.kill_timer(POLL);
        let mirror =
            CheckBox::of_dialog(dialog, C::SyncMirror.id()).is_some_and(CheckBox::is_checked);
        if let Some(id) = self.main.start_operation(
            Request::Synchronize {
                source,
                destination,
                mirror,
            },
            None,
        ) {
            self.preview.replace(Preview::Comparing { id, shown });
            if !replaces || self.started.get().is_none() {
                self.started.set(Some(Instant::now()));
            }
            dialog.set_timer(POLL, 200);
            self.poll(dialog);
        } else {
            if let Some(shown) = shown {
                self.operations.release_comparison(shown);
            }
            self.invalidate(dialog);
        }
    }

    fn poll(&self, dialog: Hwnd) {
        let committing = match *self.preview.borrow() {
            Preview::Committing { id, .. } => Some(id),
            _ => None,
        };
        if let Some(id) = committing {
            match self.operations.take_synchronized(id) {
                Some(true) => {
                    self.detach();
                    dialog::end(dialog, DialogEnd::Ok);
                }
                Some(false) => self.invalidate(dialog),
                None => self.enable(dialog),
            }
            return;
        }
        let id = match *self.preview.borrow() {
            Preview::Comparing { id, .. } => id,
            _ => return,
        };
        self.operations.request_refresh();
        let state = self
            .operations
            .operation(id)
            .map(|operation| operation.state)
            .or_else(|| {
                self.main
                    .model
                    .borrow()
                    .operation_outcome(id)
                    .map(State::Ended)
            });
        let Some(state) = state else {
            if !self.operations.is_pending(id) {
                self.invalidate(dialog);
            }
            return;
        };
        match state {
            State::Compared(comparison) => {
                let Some(comparison) = comparison.upgrade() else {
                    self.invalidate(dialog);
                    return;
                };
                let count = comparison.len() as u64;
                let summary =
                    synchronize::summary(&self.strings, &*self.main.numbers.borrow(), &comparison);
                let hint = if comparison.has_conflicts() {
                    "sync.conflicts"
                } else if !comparison.with_action(SyncAction::Delete).is_empty() {
                    "sync.delete_hint"
                } else {
                    "sync.ready"
                };
                let shown = self.preview.replace(Preview::Ready { id, comparison });
                self.release(shown);
                dialog.kill_timer(POLL);
                if let Some(list) = self.list.get() {
                    list.replace_rows(count);
                }
                Self::set_text(dialog, C::SyncSummary, &summary);
                Self::set_text(dialog, C::SyncHint, self.strings.text(hint));
                self.enable(dialog);
            }
            State::Ended(outcome) => {
                let reason = match &outcome.end {
                    End::Refused(refusal) => file_operations::refusal_text(
                        &self.strings,
                        &*self.main.numbers.borrow(),
                        *refusal,
                        &win::code_text,
                    ),
                    End::Cancelled => self.strings.text("file_operations.cancelled").to_owned(),
                    _ => self.strings.text("sync.initial").to_owned(),
                };
                let shown = self.preview.replace(Preview::Failed(id));
                self.release(shown);
                dialog.kill_timer(POLL);
                if let Some(list) = self.list.get() {
                    list.set_count(0);
                }
                Self::set_text(
                    dialog,
                    C::SyncSummary,
                    self.strings.text("sync.failed_short"),
                );
                Self::set_text(dialog, C::SyncHint, &reason);
                self.enable(dialog);
            }
            // The summary and the hint keep what they said until the
            // comparison has run `work::BUSY`, so a quick one shows only its
            // result.
            state => {
                if self.running_for().is_some_and(|ran| ran >= work::BUSY) {
                    let key = match state {
                        State::Waiting { .. } => "file_operations.waiting",
                        State::Running(ref running) if running.paused => "file_operations.paused",
                        _ => "sync.comparing",
                    };
                    Self::set_text(dialog, C::SyncSummary, self.strings.text(key));
                    Self::set_text(dialog, C::SyncHint, self.strings.text("sync.initial"));
                }
                self.enable(dialog);
            }
        }
    }
}

impl DialogProc for Synchronize<'_> {
    fn init(&self, dialog: Hwnd) -> Opened {
        let source = self.source.borrow().clone();
        let destination = self.destination.borrow().clone();
        Self::set_text(dialog, C::SyncSource, &source);
        Self::set_text(dialog, C::SyncDestination, &destination);
        if let Some(mirror) = CheckBox::of_dialog(dialog, C::SyncMirror.id()) {
            mirror.set_checked(self.mirror);
        }
        if let Some(list) = ListView::of_dialog(dialog, C::SyncList.id()) {
            list.insert_column(
                0,
                &ListColumn {
                    header: self.strings.text("sync.action"),
                    width: Px(0),
                    right_aligned: false,
                },
            );
            list.insert_column(
                1,
                &ListColumn {
                    header: self.strings.text("header.path"),
                    width: Px(0),
                    right_aligned: false,
                },
            );
            list.auto_fit();
            list.show_sorted(COLUMNS, self.listing.get().sort, None);
            let _ = self.list.set(list);
        }
        self.enable(dialog);
        if let Some(id) = self.continuing {
            self.preview.replace(Preview::Comparing { id, shown: None });
            self.started.set(Some(Instant::now()));
            // The queue ignores it for one whose comparison is there already.
            self.operations.step(Step::Continue(id));
            dialog.set_timer(POLL, 200);
            self.poll(dialog);
        }
        Opened {
            focus: C::SyncSource.id(),
            fonts: Vec::new(),
        }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        // A commit that runs keeps the folders it compared, and the
        // controls keep showing them: they refuse a change, and are disabled
        // only once it runs long (`enable`).
        let committing = match &*self.preview.borrow() {
            Preview::Committing { roots, .. } => Some(roots.clone()),
            _ => None,
        };
        let controls = [
            C::SyncSource,
            C::SyncDestination,
            C::SyncMirror,
            C::SyncCompare,
            C::SyncSourceBrowse,
            C::SyncDestinationBrowse,
        ];
        if let Some(roots) = committing {
            match message {
                // A path box puts a typed change back before it draws it;
                // the text it puts back comes here again, and is the root.
                DialogMessage::Updating { id } => {
                    let shown = [C::SyncSource, C::SyncDestination]
                        .into_iter()
                        .zip(roots)
                        .find(|(box_id, _)| box_id.id() == id);
                    if let Some((box_id, root)) = shown
                        && let Some(edit) = Edit::of_dialog(dialog, box_id.id())
                    {
                        let typed = edit.hwnd().text_units();
                        let root_units: Vec<u16> = root.encode_utf16().collect();
                        if typed != root_units {
                            edit.hwnd().set_text(&root);
                            let (start, end) = refused_selection(&root_units, &typed);
                            edit.select(start, end);
                        }
                    }
                    return true;
                }
                // Mirror is a plain check box, which changes only when the
                // click is accepted below.
                DialogMessage::Edited { id } | DialogMessage::Command { id }
                    if controls.iter().any(|control| control.id() == id) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        match message {
            DialogMessage::Edited { id }
                if id == C::SyncSource.id() || id == C::SyncDestination.id() =>
            {
                self.invalidate(dialog);
                true
            }
            // Mirror decides permanent deletes, so it shows checked only
            // when a comparison will use it (`BS_CHECKBOX`).
            DialogMessage::Command { id } if id == C::SyncMirror.id() => {
                if let Some(mirror) = CheckBox::of_dialog(dialog, id) {
                    mirror.set_checked(!mirror.is_checked());
                }
                self.invalidate(dialog);
                true
            }
            DialogMessage::Command { id } if id == C::SyncCompare.id() => {
                self.compare(dialog);
                true
            }
            DialogMessage::Command { id }
                if id == C::SyncSourceBrowse.id() || id == C::SyncDestinationBrowse.id() =>
            {
                let (target, known) = if id == C::SyncSourceBrowse.id() {
                    (C::SyncSource, &self.source)
                } else {
                    (C::SyncDestination, &self.destination)
                };
                let text = Self::text(dialog, target);
                if let Some(folder) = win::shell::pick_folder(dialog, Some(&text))
                    && let Some(edit) = Edit::of_dialog(dialog, target.id())
                {
                    edit.hwnd().set_text(&folder);
                    known.replace(folder);
                }
                true
            }
            DialogMessage::Command { id } if id == DialogItem::Ok.id() => {
                let ready = self.preview.borrow().can_commit();
                if ready && let Preview::Ready { id, comparison } = self.preview.take() {
                    // A change of a box ends the comparison it showed
                    // (`invalidate`), so the boxes show what it compared.
                    let roots = [
                        Self::text(dialog, C::SyncSource),
                        Self::text(dialog, C::SyncDestination),
                    ];
                    self.preview.replace(Preview::Committing {
                        id,
                        comparison,
                        roots,
                    });
                    self.started.set(Some(Instant::now()));
                    self.operations.synchronize(id);
                    self.enable(dialog);
                    dialog.set_timer(POLL, 200);
                }
                true
            }
            DialogMessage::ColumnClicked { id, column } if id == C::SyncList.id() => {
                self.sort(column);
                true
            }
            DialogMessage::Timer { id: POLL } => {
                self.poll(dialog);
                true
            }
            _ => false,
        }
    }

    fn list_cell(&self, id: u16, row: u64, column: usize) -> Option<String> {
        if id != C::SyncList.id() {
            return None;
        }
        let preview = self.preview.borrow();
        let comparison = preview.comparison()?;
        let index = (self.listing.get()).entry(comparison, usize::try_from(row).ok()?)?;
        let entry = comparison.entry(index)?;
        match column {
            0 => Some(synchronize::action(&self.strings, entry.action)),
            1 => Some(entry.path.clone()),
            _ => None,
        }
    }

    fn buttons_sized(&self, dialog: Hwnd, _width: Px) {
        let controls = [
            C::SyncSourceLabel,
            C::SyncSource,
            C::SyncSourceBrowse,
            C::SyncDestinationLabel,
            C::SyncDestination,
            C::SyncDestinationBrowse,
            C::SyncDirection,
            C::SyncMirror,
            C::SyncCompare,
            C::SyncList,
            C::SyncSummary,
            C::SyncHint,
        ]
        .into_iter()
        .map(C::id)
        .chain([DialogItem::Ok.id(), DialogItem::Cancel.id()])
        .filter_map(|id| {
            dialog::item(dialog, id).map(|control| (id, control, control.rect_in(dialog)))
        })
        .collect();
        let rect = dialog.rect_in(dialog.parent());
        let _ = self.layout.set(Layout {
            dpi: dialog.dpi(),
            client: dialog.client_size(),
            minimum: Size {
                width: rect.width,
                height: rect.height,
            },
            controls,
        });
        self.resized(dialog);
    }

    fn minimum_size(&self) -> Option<Size> {
        let layout = self.layout.get()?;
        Some(Size {
            width: layout.minimum.width.rescale(layout.dpi, self.dpi.get()),
            height: layout.minimum.height.rescale(layout.dpi, self.dpi.get()),
        })
    }

    fn resized(&self, dialog: Hwnd) {
        let Some(layout) = self.layout.get() else {
            return;
        };
        let dpi = dialog.dpi();
        self.dpi.set(dpi);
        let scale = |px: Px| px.rescale(layout.dpi, dpi);
        let size = dialog.client_size();
        let dx = size.width - scale(layout.client.width);
        let dy = size.height - scale(layout.client.height);
        let moves = layout
            .controls
            .iter()
            .map(|&(id, control, rect)| {
                let mut rect = Rect {
                    x: scale(rect.x),
                    y: scale(rect.y),
                    width: scale(rect.width),
                    height: scale(rect.height),
                };
                if [
                    C::SyncSourceBrowse.id(),
                    C::SyncDestinationBrowse.id(),
                    DialogItem::Ok.id(),
                    DialogItem::Cancel.id(),
                ]
                .contains(&id)
                {
                    rect.x = rect.x + dx;
                } else if id != C::SyncCompare.id() {
                    rect.width = rect.width + dx;
                }
                if id == C::SyncList.id() {
                    rect.height = rect.height + dy;
                }
                if [
                    C::SyncSummary.id(),
                    C::SyncHint.id(),
                    DialogItem::Ok.id(),
                    DialogItem::Cancel.id(),
                ]
                .contains(&id)
                {
                    rect.y = rect.y + dy;
                }
                (control, rect)
            })
            .collect::<Vec<_>>();
        win::move_children(&moves);
    }
}

/// Where the caret and the selection of `root` were before the refused
/// change that made `typed` of it, as UTF-16 positions, with the caret at
/// the second. The edit tells nothing before a change, so this reads it
/// from the change: typing or pasting over a selection had that selection,
/// typing or pasting with none had the caret where it inserted, and a
/// deletion had the caret after what it deleted, as `Backspace` has.
fn refused_selection(root: &[u16], typed: &[u16]) -> (usize, usize) {
    let start = root
        .iter()
        .zip(typed)
        .take_while(|(root, typed)| root == typed)
        .count();
    let common = root.len().min(typed.len()) - start;
    let same_end = root
        .iter()
        .rev()
        .zip(typed.iter().rev())
        .take(common)
        .take_while(|(root, typed)| root == typed)
        .count();
    let removed_end = root.len() - same_end;
    let inserted = typed.len() - same_end > start;
    if inserted {
        (start, removed_end)
    } else {
        (removed_end, removed_end)
    }
}
