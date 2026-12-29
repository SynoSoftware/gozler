//! The File operations page (DESIGN.md: File operations): a child window over
//! the whole main window. It shows the follower's newest sheet, updates its
//! controls in place, and hands what the person does to the main window. It
//! decides nothing itself: `core::file_operations::page` does.

use super::drives::DriveCards;
use super::{DRAG_SCROLL_MS, compact_cell};
use crate::app::work::{CheckPurpose, QueueClient};
use crate::core::captions::ButtonIcon;
use crate::core::commands::{Key, Keystroke, Mark, MenuNode};
use crate::core::drives::{Card, FilesChoice, FilesMenu, Measure};
use crate::core::file_operations::failed::{Column, Lists};
use crate::core::file_operations::page::{
    Change, Command, Fact, Line, NUMBERS, Place, Sheet, Tab, Value, columns,
};
use crate::core::file_operations::retries::{Chosen, Tries};
use crate::core::file_operations::{
    self, Bar, DriveMetrics, FactRects, Labels, Layout, LineRects, Metrics, Parts, ROW_GLYPHS,
    SilentParts, icon_index,
};
use crate::core::glyph::Glyph;
use crate::core::ids::ControlId;
use crate::core::layout::{
    CHECK_BOX_CHROME, Dip, Px, Rect, button_height, icon, image_button_width,
};
use crate::core::operations::Presentation;
use crate::core::text::{Numbers, Strings};
use crate::core::unlock::Words;
use crate::core::work::{INLINE_ITEMS, Retirement};
use crate::win::controls::{
    Button, Divider, Edit, GlyphLabel, Label, ListColumn, ListView, OptionButton, ProgressBar,
    Tooltip,
};
use crate::win::file_operations::{
    GapBar, LinkLabel, PathLabel, QUEUE_CHANGED, show_drag_cursor, show_paused,
};
use crate::win::gdi::{Font, TextMeter, severity_color};
use crate::win::locale::WindowsNumbers;
use crate::win::menu::Menu;
use crate::win::notify::{self, ControlEvent, ListNotify, Notification};
use crate::win::tabs::Tabs;
use crate::win::toolbar::{Tool, Toolbar};
use crate::win::window::{self, Message, WindowProc};
use crate::win::{self, Hwnd};
use gozler_core::alarm::Severity;
use gozler_fileops::{Disk, OperationId, OrderRefused, Retry};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::LRESULT;

const WINDOW_CLASS: &str = "gozler.ui.file_operations";
const BACK: u16 = 1;

/// The warning before what the work came to, as tall as its text.
const OUTCOME_ICON: Dip = Dip(20);

/// The timer that scrolls the queue while a dragged row is held above or
/// below it.
const DRAG_SCROLL: usize = 1;

const MOVE_UP: u16 = 1;
const MOVE_DOWN: u16 = 2;
const SHOW: u16 = 3;
const COPY_PATHS: u16 = 4;
/// The menu item of the first button; the others follow it.
const FIRST_BUTTON: u16 = 5;

/// The buttons that run files again, which stand before Clear. Retry stands
/// where the queue has it.
const RETRIES: [(Retry, &str, Glyph); 3] = [
    (Retry::Replace, "operations_page.replace", Glyph::Switch),
    (Retry::KeepBoth, "operations_page.keep_both", Glyph::TwoPage),
    (Retry::Again, "operations_page.retry", Glyph::Refresh),
];
/// The place of Retry in [`RETRIES`].
const RETRY: usize = 2;

/// The order of Left and Right in the row of [`Sheet::buttons`]. Cancel all,
/// which stands apart, comes last, so `Tab` never stops at it first.
const ROW: [usize; 7] = [1, 2, 3, 4, 5, 6, 0];

/// The IDs in the menu of a row that belong to one drive.
const DRIVE_ITEMS: u16 = 0x1000;

/// What the buttons of [`RETRIES`] can do with the files that `sheet` shows.
fn tries(sheet: &Sheet) -> Tries {
    (sheet.footer.as_ref()).map_or_else(Tries::default, |footer| footer.tries)
}

/// Whether the groups and Find show beside the files of `sheet`.
fn is_grouped(sheet: &Sheet) -> bool {
    (sheet.lists.as_ref()).is_some_and(|lists| lists.is_grouped())
}

/// The icons of both lists of files: a group's arrow, then what
/// [`Lists::glyph`] and a group's own glyph can be.
const FAILED_GLYPHS: [Glyph; 14] = [
    Glyph::ChevronDown,
    Glyph::ChevronRight,
    Glyph::View,
    Glyph::Lock,
    Glyph::Shield,
    Glyph::HardDrive,
    Glyph::Warning,
    Glyph::Info,
    Glyph::Folder,
    Glyph::Refresh,
    Glyph::CopyTo,
    Glyph::MoveToFolder,
    Glyph::Delete,
    Glyph::Rename,
];

/// The captions of the two ways to group the files. Alone in its window, each
/// has a key.
const GROUPINGS: [&str; 2] = ["operations_page.by_reason", "operations_page.by_folder"];

/// What the person did, for the main window to carry out.
pub(crate) enum PageAction {
    Change(Change),
    Close,
    Run(Command, Vec<OperationId>),
    /// Takes these rows of the files off the list, or all of them.
    Clear(Arc<Lists>, Option<Vec<usize>>),
    Retry(Chosen, Retry),
    Move(OperationId, Option<OperationId>),
    /// How many files a drive copies at once.
    FilesAtOnce(Disk, FilesChoice),
    /// Shows this file in its folder in Commander.
    Show(PathBuf),
    CopyPaths(Vec<PathBuf>),
    Log(String),
}

/// What a button below the files does with them.
#[derive(Clone, Copy)]
enum Press {
    Retry(Retry),
    Clear,
}

/// A row of the progress.
struct ProgressRow {
    name: PathLabel,
    /// Where the operation writes, right after its name.
    target: PathLabel,
    /// Lies over the bar, while its drive does not answer.
    gap: GapBar,
    bar: ProgressBar,
    moving: Cell<bool>,
    share: Label,
    amount: Label,
    speed: Label,
    time: Label,
    note: Label,
    /// The current file steps back.
    is_muted: Cell<bool>,
}

impl ProgressRow {
    fn create(page: Hwnd) -> windows::core::Result<ProgressRow> {
        let right = || Label::create_right_line(page, 0);
        Ok(ProgressRow {
            name: PathLabel::create_name(page, 0)?,
            target: PathLabel::create(page, 0)?,
            gap: GapBar::create(page)?,
            bar: ProgressBar::create(page, 0)?,
            moving: Cell::new(false),
            share: right()?,
            amount: right()?,
            speed: right()?,
            time: right()?,
            note: right()?,
            is_muted: Cell::new(false),
        })
    }

    fn texts(&self) -> [Hwnd; 7] {
        [
            self.name.hwnd(),
            self.target.hwnd(),
            self.share.hwnd(),
            self.amount.hwnd(),
            self.speed.hwnd(),
            self.time.hwnd(),
            self.note.hwnd(),
        ]
    }

    /// Shows `line` at `rects`, or an empty row. The answer, which is the
    /// first row, stands out.
    fn show(&self, line: Option<&Line>, rects: LineRects, is_answer: bool, fonts: &Fonts) {
        let Some(line) = line else {
            let controls = self.texts().into_iter().chain([self.bar.hwnd()]);
            let hidden: Vec<_> = controls.map(|control| (control, false)).collect();
            win::place_children(&[], &hidden);
            return self.gap.show(None, None);
        };
        for (control, text) in self.texts().into_iter().zip([
            &line.name,
            &line.target,
            &line.share,
            &line.amount,
            &line.speed,
            &line.time,
            &line.note,
        ]) {
            control.set_text(text);
        }
        let name_font = if line.is_file {
            &fonts.ui
        } else {
            &fonts.strong
        };
        let answer_font = if is_answer { &fonts.strong } else { &fonts.ui };
        self.name.hwnd().set_font(name_font);
        for label in [self.share, self.time, self.note] {
            label.hwnd().set_font(answer_font);
        }
        if self.is_muted.replace(line.is_file) != line.is_file {
            self.texts().into_iter().for_each(Hwnd::invalidate);
        }
        match line.bar {
            Some(Bar::Measured(measure)) => {
                self.moving.set(false);
                self.bar.set_measured(measure.done, measure.total);
            }
            Some(Bar::Moving) => {
                // The yellow piece covers a bar without a total, so nothing
                // moves under it.
                let runs = !line.paused && line.gap.is_none();
                if self.moving.replace(runs) != runs {
                    self.bar.set_moving(runs);
                }
            }
            None => {}
        }
        show_paused(self.bar, line.paused);

        let room = Rect {
            width: match line.bar {
                Some(_) => rects.name.width,
                None => rects.bar.right() - rects.name.x,
            },
            ..rects.name
        };
        let (name, target) = after(room, &line.name, name_font, fonts);
        let has_note = !line.note.is_empty();
        let places = [
            (self.name.hwnd(), name, true),
            (self.target.hwnd(), target, !line.target.is_empty()),
            (self.bar.hwnd(), rects.bar, line.bar.is_some()),
            (self.share.hwnd(), rects.share, true),
            (self.amount.hwnd(), rects.amount, true),
            (self.speed.hwnd(), rects.speed, !has_note),
            (self.time.hwnd(), rects.time, !has_note),
            (self.note.hwnd(), rects.note, has_note),
        ];
        win::place_children(
            &places.map(|(control, rect, _)| (control, rect)),
            &places.map(|(control, _, visible)| (control, visible)),
        );
        self.gap.show(line.bar.map(|_| rects.bar), line.gap);
    }
}

/// Where in `room` the text `first` stands in `font`, and what follows it.
fn after(room: Rect, first: &str, font: &Font, fonts: &Fonts) -> (Rect, Rect) {
    let space = TextMeter::new(&fonts.ui).plain_width(" ");
    let width = TextMeter::new(font).plain_width(first).min(room.width);
    let start = (width + space).min(room.width);
    let rest = Rect {
        x: room.x + start,
        width: room.width - start,
        ..room
    };
    (Rect { width, ..room }, rest)
}

struct FactRow {
    label: Label,
    value: PathLabel,
    /// The last also follows the name of an operation.
    parts: [Label; 3],
}

impl FactRow {
    /// `is_short` leaves out what follows an operation's name.
    fn show(&self, fact: Option<&Fact>, rects: &FactRects, is_short: bool, fonts: &Fonts) {
        let fact = fact.filter(|_| rects.label.width > Px(0));
        let [size, share, of] = self.parts.map(Label::hwnd);
        let mut places = vec![(self.label.hwnd(), rects.label, fact.is_some())];
        match fact.map(|fact| &fact.value) {
            Some(Value::Parts(_)) => {
                places.push((self.value.hwnd(), rects.value, false));
                let parts = [size, share, of].into_iter().zip(rects.parts);
                places.extend(parts.map(|(part, rect)| (part, rect, true)));
            }
            Some(Value::Named([name, rest])) => {
                let (name, after) = after(rects.value, name, &fonts.strong, fonts);
                // The rest starts with its own comma.
                let gap = after.x - name.right();
                let after = Rect {
                    x: name.right(),
                    width: after.width + gap,
                    ..after
                };
                places.push((self.value.hwnd(), name, true));
                places.extend([size, share].map(|part| (part, rects.value, false)));
                places.push((of, after, !rest.is_empty() && !is_short));
            }
            value => {
                places.push((self.value.hwnd(), rects.value, value.is_some()));
                places.extend([size, share, of].map(|part| (part, rects.value, false)));
            }
        }
        let moves: Vec<_> = (places.iter())
            .filter(|(.., visible)| *visible)
            .map(|&(control, rect, _)| (control, rect))
            .collect();
        let shows: Vec<_> = (places.iter())
            .map(|&(control, _, visible)| (control, visible))
            .collect();
        win::place_children(&moves, &shows);
    }
}

struct Controls {
    /// Made first, so they lie over the lists.
    drop_line: Divider,
    nothing: Label,
    back: Toolbar,
    outcome_icon: GlyphLabel,
    /// What the work came to or does, which is the page's title.
    outcome: Label,
    /// The rest of the head.
    counts: Label,
    warning_icon: GlyphLabel,
    warning: Label,
    link: LinkLabel,
    drives: DriveCards,
    progress: [ProgressRow; 3],
    group_by: Label,
    /// By reason, then by folder.
    groupings: [OptionButton; 2],
    find: Edit,
    queue: ListView,
    groups: ListView,
    /// The line between the groups and the files.
    split: Divider,
    files: ListView,
    /// What helps with the files: a text, or a sentence with a link.
    advice_icon: GlyphLabel,
    advice: PathLabel,
    advice_link: LinkLabel,
    /// The line above what helps and the facts.
    rule: Divider,
    /// In the order of [`Place::ALL`].
    facts: Vec<FactRow>,
    /// In the order of [`Sheet::buttons`].
    buttons: [Button; 7],
    footer_icon: GlyphLabel,
    footer: PathLabel,
    /// In the order of [`RETRIES`], then Clear.
    actions: [Button; 4],
    /// The white ground of the lists and the facts, over the page of `tabs`.
    ground: Divider,
    tabs: Tabs,
    tips: Tooltip,
    /// A place of the page behind each of `buttons` and `actions`. Windows
    /// gives the mouse over a button that is off to the page, so this says
    /// why it is off.
    offs: Tooltip,
}

impl Controls {
    /// The row of buttons that has `control`, in the order of Left and Right.
    fn row(&self, control: Hwnd) -> Option<Vec<Button>> {
        self.rows()
            .into_iter()
            .find(|row| row.iter().any(|button| button.hwnd() == control))
    }

    fn rows(&self) -> [Vec<Button>; 2] {
        [
            ROW.map(|at| self.buttons[at]).to_vec(),
            self.actions.to_vec(),
        ]
    }
}

/// Lets the `Tab` key stop at one button of `row`: `wanted`, or the one of now
/// while it is on, or the first that is on.
fn rest(row: &[Button], wanted: Option<Hwnd>) {
    let on = || row.iter().filter(|button| button.hwnd().is_enabled());
    let stop = (on().find(|button| Some(button.hwnd()) == wanted))
        .or_else(|| on().find(|button| button.is_tab_stop()))
        .or_else(|| on().next())
        .map(|button| button.hwnd());
    for button in row {
        button.set_tab_stop(Some(button.hwnd()) == stop);
    }
}

pub(super) struct Fonts {
    pub(super) ui: Font,
    pub(super) strong: Font,
    outcome: Font,
}

/// A row being dragged to another place in the queue.
#[derive(Clone, Copy)]
struct Drag {
    id: OperationId,
    /// The gap the row would go to, while the queue allows it.
    gap: Option<usize>,
}

/// The lists whose selection the person changed.
#[derive(Clone, Copy, Default)]
struct Selected {
    queue: bool,
    groups: bool,
    files: bool,
}

impl Selected {
    fn on_files(self) -> bool {
        self.groups || self.files
    }
}

pub(super) struct Page {
    actions: Rc<RefCell<Vec<PageAction>>>,
    pub(super) hwnd: Cell<Option<Hwnd>>,
    queue: QueueClient,
    owner: Hwnd,
    strings: RefCell<Strings>,
    numbers: RefCell<WindowsNumbers>,
    controls: OnceCell<Controls>,
    fonts: RefCell<Option<Fonts>>,
    metrics: Cell<Option<Metrics>>,
    layout: Cell<Layout>,
    /// The sheet that the controls show.
    shown: RefCell<Option<Arc<Presentation>>>,
    /// What the groups and the files show: the sheet's lists, or the ones
    /// before them while the person's selection in those is newer.
    listed: RefCell<Option<Arc<Lists>>>,
    /// The tab that the person turned to, while the sheet still lacks it.
    turned: Cell<Option<Tab>>,
    /// The tab whose columns the list of operations has now.
    listing: Cell<Tab>,
    /// The columns of the files now.
    columns: RefCell<Vec<Column>>,
    /// The window sets a selection, so the lists' notifications are not the
    /// person's.
    applying: Cell<bool>,
    /// Since the last [`Message::Deferred`], which reads the selection once
    /// for each action.
    unsent: Cell<Selected>,
    /// Since the last sheet that followed everything the person did.
    ahead: Cell<Selected>,
    /// Waits for the files that the person chose just before it, while the
    /// list still shows others.
    pressed: Cell<Option<Press>>,
    drag: Cell<Option<Drag>>,
    /// Retry of the queue turned to the files, and Retry there gets the focus.
    attends: Cell<bool>,
    /// Stands in place of the head while a press takes long, because the
    /// page covers the status bar.
    waiting: RefCell<Option<String>>,
    /// The row that the person moved, which the next sheet keeps in sight.
    pub(super) moved: Cell<Option<OperationId>>,
    order_menu: Cell<Option<(OperationId, Menu)>>,
    pub(super) retired: RefCell<Retirement>,
}

fn windows_text(code: u32) -> String {
    win::error_text(&std::io::Error::from_raw_os_error(code as i32))
}

impl Page {
    /// Creates the hidden page in `owner`.
    pub(super) fn open(
        owner: Hwnd,
        queue: QueueClient,
        strings: Strings,
        actions: Rc<RefCell<Vec<PageAction>>>,
    ) -> windows::core::Result<Rc<Page>> {
        window::register_page_class::<Page>(WINDOW_CLASS, crate::core::ids::IconId::Gozler.id())?;
        let page = Rc::new(Page {
            actions,
            hwnd: Cell::new(None),
            queue,
            owner,
            strings: RefCell::new(strings),
            numbers: RefCell::new(WindowsNumbers::new()),
            controls: OnceCell::new(),
            fonts: RefCell::new(None),
            metrics: Cell::new(None),
            layout: Cell::new(Layout::default()),
            shown: RefCell::new(None),
            listed: RefCell::default(),
            turned: Cell::default(),
            listing: Cell::default(),
            columns: RefCell::default(),
            applying: Cell::new(false),
            unsent: Cell::default(),
            ahead: Cell::default(),
            pressed: Cell::default(),
            drag: Cell::new(None),
            attends: Cell::new(false),
            waiting: RefCell::new(None),
            moved: Cell::new(None),
            order_menu: Cell::new(None),
            retired: RefCell::default(),
        });
        let hwnd = window::create_child_window(WINDOW_CLASS, Rc::clone(&page), owner)?;
        page.hwnd.set(Some(hwnd));
        window::own_keys(hwnd, true);
        page.create_controls(hwnd)?;
        page.apply_fonts(hwnd);
        page.apply_strings();
        Ok(page)
    }

    fn controls(&self) -> &Controls {
        self.controls.get().expect("open creates the controls")
    }

    fn create_controls(&self, hwnd: Hwnd) -> windows::core::Result<()> {
        let line = || Label::create_line(hwnd, 0);
        let right = || Label::create_right_line(hwnd, 0);
        let path = || PathLabel::create(hwnd, 0);
        let button = |id: ControlId| Button::create(hwnd, id.id());
        let list = |id: ControlId| ListView::create(hwnd, id.id());
        // The order of creation is the order of Tab, and of what lies over
        // what.
        let drop_line = Divider::create(hwnd)?;
        let nothing = Label::create_centred(hwnd, 0)?;
        let back = [Tool::Icon {
            id: BACK,
            glyph: Glyph::Back,
        }];
        let back = Toolbar::create(hwnd, ControlId::OperationsPageBack.id(), &back)?;
        let glyph = || GlyphLabel::create(hwnd, 0);
        let (outcome_icon, outcome, counts) = (glyph()?, line()?, line()?);
        let link = LinkLabel::create(hwnd, ControlId::OperationsPageBlocked.id())?;
        let row = || ProgressRow::create(hwnd);
        let progress = [row()?, row()?, row()?];
        let by = [
            ControlId::OperationsPageByReason,
            ControlId::OperationsPageByFolder,
        ];
        let groupings = OptionButton::create_two(hwnd, by.map(ControlId::id))?;
        let find = Edit::create_after_options(hwnd, ControlId::OperationsPageFind.id())?;
        let queue = list(ControlId::OperationsPageQueue)?;
        let groups = list(ControlId::OperationsPageGroups)?;
        let files = list(ControlId::OperationsPageFiles)?;
        let advice = PathLabel::create_name(hwnd, 0)?;
        let advice_link = LinkLabel::create(hwnd, ControlId::OperationsPageAdvice.id())?;
        let facts = (Place::ALL.iter())
            .map(|place| {
                Ok(FactRow {
                    label: line()?,
                    value: match place {
                        Place::From | Place::To => path()?,
                        _ => PathLabel::create_name(hwnd, 0)?,
                    },
                    parts: [right()?, right()?, line()?],
                })
            })
            .collect::<windows::core::Result<Vec<_>>>()?;
        let buttons = [
            button(ControlId::OperationsPageCancelAll)?,
            button(ControlId::OperationsPagePause)?,
            button(ControlId::OperationsPageRunFirst)?,
            button(ControlId::OperationsPageEdit)?,
            button(ControlId::OperationsPageCancel)?,
            button(ControlId::OperationsPageRetry)?,
            button(ControlId::OperationsPageClear)?,
        ];
        let footer = path()?;
        let actions = [
            button(ControlId::OperationsPageReplace)?,
            button(ControlId::OperationsPageKeepBoth)?,
            button(ControlId::OperationsPageRetryFiles)?,
            button(ControlId::OperationsPageClearFiles)?,
        ];
        let mut tipped: Vec<Hwnd> = (progress.iter()).map(|row| row.name.hwnd()).collect();
        tipped.extend(facts.iter().map(|fact| fact.value.hwnd()));
        tipped.extend(buttons.map(Button::hwnd));
        tipped.extend(actions.map(Button::hwnd));
        tipped.extend([footer.hwnd(), advice.hwnd(), advice_link.hwnd()]);
        let tips = Tooltip::create(hwnd, &tipped)?;
        let offs = Tooltip::create_areas(hwnd, buttons.len() + actions.len())?;
        let controls = Controls {
            drop_line,
            nothing,
            back,
            outcome_icon,
            outcome,
            counts,
            warning_icon: glyph()?,
            warning: line()?,
            link,
            drives: DriveCards::create(hwnd, self.queue.engine())?,
            progress,
            group_by: line()?,
            groupings,
            find,
            queue,
            groups,
            split: Divider::create(hwnd)?,
            files,
            advice_icon: glyph()?,
            advice,
            advice_link,
            rule: Divider::create(hwnd)?,
            facts,
            buttons,
            footer_icon: glyph()?,
            footer,
            actions,
            ground: Divider::create(hwnd)?,
            tabs: Tabs::create(hwnd, ControlId::OperationsPageTabs.id())?,
            tips,
            offs,
        };
        controls.drop_line.hwnd().set_visible(false);
        for list in [controls.queue, controls.groups, controls.files] {
            list.show_info_tips();
        }
        let count = columns(Tab::default()).len();
        for index in 0..count {
            (controls.queue).insert_column(index, &column(index + NUMBERS >= count));
        }
        for index in 0..2 {
            controls.groups.insert_column(index, &column(index > 0));
        }
        for list in [controls.queue, controls.groups, controls.files] {
            list.auto_fit();
        }
        let _ = self.controls.set(controls);
        Ok(())
    }

    /// Creates the fonts for the window's DPI and gives them and the icons to
    /// the controls.
    fn apply_fonts(&self, hwnd: Hwnd) {
        self.metrics.set(None);
        let Ok(ui) = Font::message(hwnd.dpi()) else {
            return;
        };
        let (Ok(strong), Ok(title)) = (ui.semibold(), ui.instruction()) else {
            return;
        };
        let Ok(outcome) = title.semibold() else {
            return;
        };
        let c = self.controls();
        let mut plain = vec![c.nothing.hwnd(), c.back.hwnd(), c.warning.hwnd()];
        plain.extend([
            c.counts.hwnd(),
            c.link.hwnd(),
            c.group_by.hwnd(),
            c.find.hwnd(),
        ]);
        plain.extend(c.groupings.map(OptionButton::hwnd));
        plain.extend([c.queue.hwnd(), c.groups.hwnd(), c.files.hwnd()]);
        plain.extend([c.footer.hwnd(), c.advice.hwnd(), c.advice_link.hwnd()]);
        plain.extend(c.actions.map(Button::hwnd));
        plain.extend(c.buttons.map(Button::hwnd));
        plain.extend(c.progress.iter().flat_map(ProgressRow::texts));
        for fact in &c.facts {
            plain.extend([fact.label.hwnd(), fact.value.hwnd()]);
            plain.extend(fact.parts.map(Label::hwnd));
        }
        for control in plain {
            control.set_font(&ui);
        }
        c.facts[Place::Operation as usize]
            .value
            .hwnd()
            .set_font(&strong);
        c.outcome.hwnd().set_font(&outcome);
        c.drives.clear_arrows();
        // The controls hold the old fonts until they get the new ones.
        self.fonts.replace(Some(Fonts {
            ui,
            strong,
            outcome,
        }));
        self.size_tabs(hwnd);
        c.back.show_images(Dip(28).to_px(hwnd.dpi()));
        c.queue.set_glyphs(&ROW_GLYPHS);
        c.groups.set_glyphs(&FAILED_GLYPHS);
        c.files.set_glyphs(&FAILED_GLYPHS);
        for (control, side) in [
            (c.warning_icon, icon::TEXT_HEIGHT),
            (c.footer_icon, icon::TEXT_HEIGHT),
            (c.outcome_icon, OUTCOME_ICON),
        ] {
            let color = severity_color(Severity::Elevated);
            control.show_colored(Glyph::Warning, side.to_px(hwnd.dpi()), color);
        }
        self.with_sheet(|sheet| self.show_advice_icon(sheet));
        if let Some(clear) = c.actions.last() {
            clear.set_icon(Some(ButtonIcon::Glyph(Glyph::EraseTool)));
        }
        let tries = self.with_sheet(tries).unwrap_or_default();
        for (button, (how, _, glyph)) in c.actions.iter().zip(RETRIES) {
            button.set_icon(Some(tries.icon(how, glyph)));
        }
        self.with_sheet(|sheet| {
            for (button, says) in c.buttons.iter().zip(&sheet.buttons) {
                button.set_icon(Some(says.icon));
            }
        });
    }

    /// Gives the tabs their font, and the width of the widest in the language
    /// of now.
    fn size_tabs(&self, hwnd: Hwnd) {
        if let (Some(metrics), Some(fonts)) = (self.metrics(hwnd), self.fonts.borrow().as_ref()) {
            let height = button_height(metrics.font, metrics.dpi);
            (self.controls().tabs).set_look(&fonts.ui, metrics.tab, height);
        }
    }

    /// After the DPI, the colours or Show icons changed.
    pub(super) fn restyle(&self, hwnd: Hwnd) {
        self.apply_fonts(hwnd);
        self.layout(hwnd);
    }

    fn apply_strings(&self) {
        let strings = self.strings.borrow();
        let c = self.controls();
        c.back.set_text(BACK, strings.text("operations_page.back"));
        c.find.set_cue(strings.text("operations_page.find"));
        let captions = RETRIES.map(|(_, caption, _)| caption);
        for (button, caption) in
            (c.actions.iter()).zip(captions.into_iter().chain(["operations_page.clear_list"]))
        {
            button.hwnd().set_text(strings.text(caption));
        }
        for (button, caption) in c.groupings.iter().zip(GROUPINGS) {
            button.hwnd().set_text(strings.text(caption));
        }
        let group_by = strings.text("operations_page.group_by");
        c.group_by.hwnd().set_text(group_by);
        for (index, key) in columns(self.listing.get()).iter().enumerate() {
            c.queue.set_header(index, strings.text(key));
        }
        for (index, column) in self.columns.borrow().iter().enumerate() {
            c.files.set_header(index, strings.text(column.header()));
        }
        for list in [c.queue, c.groups, c.files] {
            list.fit_columns();
        }
    }

    /// Words the page in the language of `strings`; the operations' own texts
    /// follow with the next sheet.
    pub(super) fn set_strings(&self, strings: Strings) {
        self.strings.replace(strings);
        self.metrics.set(None);
        self.apply_strings();
        if let Some(hwnd) = self.hwnd.get() {
            self.size_tabs(hwnd);
            self.layout(hwnd);
        }
    }

    pub(super) fn set_numbers(&self, numbers: WindowsNumbers) {
        self.numbers.replace(numbers);
        self.metrics.set(None);
    }

    /// Runs `use_words` with the page's language and Windows' formats.
    fn with_words<T>(&self, use_words: impl FnOnce(&Words) -> T) -> T {
        let (strings, numbers) = (self.strings.borrow(), self.numbers.borrow());
        use_words(&Words {
            strings: &strings,
            numbers: &*numbers,
            windows: &windows_text,
        })
    }

    pub(super) fn with_sheet<T>(&self, use_sheet: impl FnOnce(&Sheet) -> T) -> Option<T> {
        let shown = self.shown.borrow().clone();
        shown.as_ref()?.page.as_ref().map(use_sheet)
    }

    fn tab(&self) -> Tab {
        (self.turned.get())
            .or_else(|| self.with_sheet(|sheet| sheet.tab))
            .unwrap_or_default()
    }

    fn lists(&self) -> Option<Arc<Lists>> {
        self.listed.borrow().clone()
    }

    /// The room that the page's texts need; `None` until it has its fonts.
    fn metrics(&self, hwnd: Hwnd) -> Option<Metrics> {
        if let Some(metrics) = self.metrics.get() {
            return Some(metrics);
        }
        let dpi = hwnd.dpi();
        let px = |dip| Dip(dip).to_px(dpi);
        let fonts = self.fonts.borrow();
        let fonts = fonts.as_ref()?;
        let strings = self.strings.borrow();
        let ui = TextMeter::new(&fonts.ui);
        let strong = TextMeter::new(&fonts.strong);
        let widest = |keys: &[&str]| {
            (keys.iter().map(|key| ui.width(strings.text(key))))
                .max()
                .unwrap_or_default()
        };
        let number = |count: u64| self.numbers.borrow().integer(count);
        let captions = widest(&[
            "file_operations.cancel_all",
            "file_operations.pause",
            "file_operations.resume",
            "file_operations.continue",
            "operations_page.run_first",
            "operations_page.edit",
            "file_operations.cancel",
            "file_operations.dismiss",
            "operations_page.retry",
            "operations_page.replace",
            "operations_page.keep_both",
            "operations_page.clear_list",
        ]);
        let units = Measure::ALL.map(|measure| ui.width(measure.unit(&strings)));
        let drive = DriveMetrics {
            name: strong.width("SSD 8").max(strong.width("HDD 8")),
            number: ui.width(&number(888_888)),
            unit: units[0].max(units[1]),
            peak: widest(&["drives.share_of_peak"]) + icon::GAP.to_px(dpi),
            badge: if win::gdi::icons_shown() {
                px(icon::LARGE.0)
            } else {
                Px(0)
            },
        };
        let hundred = strings.format("file_operations.percent", &["100"]);
        let of = |done: &str, all: &str| strings.format("file_operations.bytes_of", &[done, all]);
        let items = |count: u64| {
            let number = number(count);
            strings.count(
                "file_operations.items_of",
                count,
                &*self.numbers.borrow(),
                &[&number],
            )
        };
        let time = strings.format("operations_page.minutes", &["59"]);
        let tab = [
            (Tab::Queue.name(), "tab_share", hundred.as_str()),
            (Tab::Deletes.name(), "tab_share", hundred.as_str()),
            (Tab::Failures.name(), "tab_count", "88,888"),
            ("operations_page.not_done", "tab_count", "88,888"),
        ]
        .map(|(name, form, number)| {
            let form = format!("operations_page.{form}");
            ui.width(&strings.format(&form, &[strings.text(name), number]))
        });

        let rules = file_operations::policy_names(&strings);
        let circle = CHECK_BOX_CHROME.to_px(dpi);
        let metrics = Metrics {
            dpi,
            font: ui.height(),
            outcome_font: TextMeter::new(&fonts.outcome).height(),
            share: strong.width(&hundred),
            amount: (ui.width(&of("888.8 GB", "888.8 GB")))
                .max(ui.width(&items(88_888)))
                .max(px(130)),
            speed: ui.width("888 MB/s").max(px(78)),
            time: strong
                .width(&strings.format("operations_page.time", &[&time]))
                .max(strong.width(strings.text("file_operations.total_unknown")))
                + px(4),
            note: ui.width(&items(888_888)),
            size: ui.width("888.8 GB"),
            labels: Labels {
                left: widest(&[
                    "operations_page.selected",
                    "operations_page.is_running",
                    "operations_page.is_blocked",
                    "operations_page.finished",
                    "file_operations.interrupted",
                    "file_operations.cancelled",
                    "file_operations.waiting",
                    "file_operations.from",
                    "file_operations.to",
                    "operations_page.folder",
                    "operations_page.items",
                    "operations_page.waits",
                    "operations_page.not_done",
                ]),
                right: widest(&["operations_page.existing", "operations_page.replaces"]),
                rule: widest(&[
                    "operations_page.existing",
                    "operations_page.replaces",
                    "operations_page.waits",
                    "operations_page.not_done",
                ]),
                sizes: widest(&["operations_page.uses", "operations_page.done"]),
                files: widest(&[
                    "operations_page.existing",
                    "operations_page.this_file",
                    "operations_page.at_destination",
                    "operations_page.done",
                ]),
            },
            rule: (rules.iter().map(|rule| ui.width(rule)))
                .max()
                .unwrap_or_default(),

            group_by: [
                widest(&["operations_page.group_by"]),
                widest(&GROUPINGS[..1]) + circle,
                widest(&GROUPINGS[1..]) + circle,
            ],
            reason: widest(&[
                "operations_page.in_use",
                "operations_page.denied",
                "operations_page.unreadable",
                "operations_page.newer",
                "operations_page.exists",
                "operations_page.link",
            ]),
            count: ui.width(&number(8_888)),
            // Windows draws the tab in front 2 pixels higher and joins it to
            // the page under it.
            strip: button_height(ui.height(), dpi) + px(4),
            // The warning icon stands before the text.
            tab: (tab.into_iter().max().unwrap_or_default() + px(36)).max(px(140)),
            button: image_button_width(captions, dpi),
            drive,
        };
        self.metrics.set(Some(metrics));
        Some(metrics)
    }

    fn layout(&self, hwnd: Hwnd) {
        let Some(shown) = self.shown.borrow().clone() else {
            return;
        };
        let (Some(sheet), Some(metrics)) = (&shown.page, self.metrics(hwnd)) else {
            return;
        };
        let fonts = self.fonts.borrow();
        let Some(fonts) = fonts.as_ref() else {
            return;
        };
        let c = self.controls();
        let ui = TextMeter::new(&fonts.ui);
        let tab = (!sheet.tabs.is_empty()).then_some(sheet.tab);
        let on_files = tab == Some(Tab::Failures);
        let on_list = tab.is_some() && !on_files;
        let is_grouped = on_files && is_grouped(sheet);
        // In steps, so an amount that changes moves nothing at each update.
        let step = Dip(24).to_px(metrics.dpi).0.max(1);
        let stepped = |width: Px| Px((width.0 + step - 1) / step * step);
        let amount = (sheet.progress.iter())
            .map(|line| stepped(ui.plain_width(&line.amount)))
            .max();
        let has_icons = win::gdi::icons_shown();
        let before = |side: Dip| match has_icons {
            true => side.to_px(metrics.dpi) + icon::GAP.to_px(metrics.dpi),
            false => Px(0),
        };
        let warning = before(icon::TEXT_HEIGHT);
        let has_outcome = !c.outcome.hwnd().text().is_empty();
        let warns = has_outcome && sheet.head.warns && self.waiting.borrow().is_none();
        let outcome = if warns { before(OUTCOME_ICON) } else { Px(0) };
        let l = Layout::compute(
            hwnd.client_size(),
            &metrics,
            Parts {
                tab,
                is_grouped,
                drives: c.drives.count(),
                lines: sheet.lines,
                amount: amount.unwrap_or_default(),
                outcome: outcome
                    + TextMeter::new(&fonts.outcome).plain_width(&c.outcome.hwnd().text()),
                counts: ui.plain_width(&c.counts.hwnd().text()),
                silent: (sheet.silent.as_ref()).map(|silent| SilentParts {
                    warning: warning + ui.plain_width(&silent.warning),
                    brief: warning + ui.plain_width(&silent.brief),
                    link: LinkLabel::width(&silent.amount, &ui),
                }),
            },
        );
        // The places of a warning icon and of the text after it.
        let split = |room: Rect, side: Dip, before: Px| {
            let side = side.to_px(metrics.dpi);
            let picture = Rect {
                y: room.y + Px((room.height - side).0 / 2),
                width: side,
                height: side,
                ..room
            };
            let text = Rect {
                x: room.x + before,
                width: (room.width - before).max(Px(0)),
                ..room
            };
            [picture, text]
        };
        let [outcome_icon, outcome_text] = split(l.outcome, OUTCOME_ICON, outcome);
        let mut places = vec![
            (c.back.hwnd(), l.back, true),
            (c.outcome_icon.hwnd(), outcome_icon, outcome > Px(0)),
            (c.outcome.hwnd(), outcome_text, has_outcome),
            (c.counts.hwnd(), l.counts, true),
            (c.tabs.hwnd(), l.tabs, tab.is_some()),
            (c.ground.hwnd(), l.page, tab.is_some()),
        ];
        let is_silent = sheet.silent.is_some();
        if let Some(silent) = &sheet.silent {
            let says = if l.is_brief {
                &silent.brief
            } else {
                &silent.warning
            };
            c.warning.hwnd().set_text(says);
            c.link.set_text(&silent.amount);
        }
        let [silent_icon, silent] = split(l.silent, icon::TEXT_HEIGHT, warning);
        places.extend([
            (c.warning_icon.hwnd(), silent_icon, is_silent && has_icons),
            (c.warning.hwnd(), silent, is_silent),
            (c.link.hwnd(), l.link, is_silent),
        ]);
        let list = if on_files { l.files } else { l.queue };
        let header = c.files.header().client_size().height;
        let nothing = Rect {
            y: list.y + header + header,
            height: (list.height - header - header).max(Px(0)),
            ..list
        };
        let [advice_icon, advice] = split(l.advice, icon::TEXT_HEIGHT, warning);
        let advised = sheet.advice.is_some();
        let target = (sheet.advice.as_ref())
            .and_then(|says| Some((says, file_operations::text_of(says.target.as_deref()?))));
        if let Some((says, target)) = &target {
            // The sentence keeps its words, and the path loses its middle.
            let missing = LinkLabel::width(&says.text, &ui) - advice.width;
            let part = if missing > Px(0) {
                ui.compact_path(target, ui.plain_width(target) - missing)
            } else {
                target.clone()
            };
            let sentence = says.text.replacen(target, &part, 1);
            c.advice_link.set_sentence(&sentence, &part);
        }
        let has_facts = sheet.facts.iter().any(Option::is_some);
        let fails = on_files && has_icons && sheet.footer.as_ref().is_some_and(|one| one.warns);
        let footer_before = if fails { warning } else { Px(0) };
        let [footer_icon, footer] = split(l.footer, icon::TEXT_HEIGHT, footer_before);
        places.extend([
            (c.nothing.hwnd(), nothing, !sheet.nothing.is_empty()),
            (c.queue.hwnd(), l.queue, on_list),
            (c.rule.hwnd(), l.rule, has_facts),
            (c.group_by.hwnd(), l.group_by[0], is_grouped),
            (c.groupings[0].hwnd(), l.group_by[1], is_grouped),
            (c.groupings[1].hwnd(), l.group_by[2], is_grouped),
            (c.find.hwnd(), l.find, is_grouped),
            (c.groups.hwnd(), l.groups, is_grouped),
            (c.split.hwnd(), l.split, is_grouped),
            (c.files.hwnd(), l.files, on_files),
            (c.advice_icon.hwnd(), advice_icon, advised && has_icons),
            (c.advice.hwnd(), advice, advised && target.is_none()),
            (c.advice_link.hwnd(), advice, target.is_some()),
            (c.footer_icon.hwnd(), footer_icon, fails),
            (c.footer.hwnd(), footer, on_files),
        ]);
        let of = |buttons: &[Button], rects: &[Rect], visible: bool| {
            (buttons.iter().zip(rects))
                .map(|(button, rect)| (button.hwnd(), *rect, visible))
                .collect::<Vec<_>>()
        };
        places.extend(of(&c.buttons, &l.buttons, on_list));
        places.extend(of(&c.actions, &l.actions, on_files));
        let behind = (l.buttons.iter().map(|rect| (rect, on_list)))
            .chain(l.actions.iter().map(|rect| (rect, on_files)));
        for (at, (rect, shows)) in behind.enumerate() {
            let rect = if shows { *rect } else { Rect::default() };
            c.offs.place_area(at, rect);
        }

        self.layout.set(l);
        // Windows takes the focus from a control that it hides.
        let focused = Hwnd::focused()
            .filter(|focused| (places.iter()).any(|(one, _, visible)| one == focused && !visible));
        let moves: Vec<_> = (places.iter())
            .filter(|(.., visible)| *visible)
            .map(|&(control, rect, _)| (control, rect))
            .collect();
        let shows: Vec<_> = (places.iter())
            .map(|&(control, _, visible)| (control, visible))
            .collect();
        win::place_children(&moves, &shows);
        for (at, (row, rects)) in c.progress.iter().zip(l.progress).enumerate() {
            row.show(sheet.progress.get(at), rects, at == 0, fonts);
        }
        // The items then have a line of their own.
        let is_short = l.facts[Place::Items as usize].label.width > Px(0);
        for (row, (fact, rects)) in c.facts.iter().zip(sheet.facts.iter().zip(&l.facts)) {
            row.show(fact.as_ref(), rects, is_short, fonts);
        }
        if let Some(says) = sheet.footer.as_ref().filter(|_| on_files) {
            let fits = |form: &&String| ui.plain_width(form) <= footer.width;
            let form = says.forms.iter().find(fits).or(says.forms.last());
            (c.footer.hwnd()).set_text(form.map_or("", String::as_str));
        }
        self.show_cards();
        if focused.is_some() {
            self.home().focus();
        }
    }

    /// Shows `cards`. Only another number of them moves what stands below.
    pub(super) fn show_drives(&self, cards: Vec<Card>) {
        let drives = &self.controls().drives;
        let before = drives.count();
        let count = cards.len();
        drives.set(cards);
        match self.hwnd.get() {
            Some(hwnd) if count != before => self.layout(hwnd),
            _ => self.show_cards(),
        }
    }

    /// Writes the drive cards at their places of now.
    fn show_cards(&self) {
        let fonts = self.fonts.borrow();
        let metrics = self.hwnd.get().and_then(|hwnd| self.metrics(hwnd));
        if let (Some(metrics), Some(fonts)) = (metrics, fonts.as_ref()) {
            let row = self.layout.get().drives;
            self.with_words(|words| self.controls().drives.show(row, &metrics, fonts, words));
        }
    }

    /// Gives the list of operations the columns of the list on `tab`, and
    /// answers whether they changed, so that the caller fits them to the rows
    /// that follow.
    fn list_columns(&self, tab: Tab) -> bool {
        let c = self.controls();
        let (old, new) = (columns(self.listing.replace(tab)), columns(tab));
        if old == new {
            return false;
        }
        for index in (0..old.len()).rev() {
            c.queue.delete_column(index);
        }
        for (index, key) in new.iter().enumerate() {
            (c.queue).insert_column(index, &column(index + NUMBERS >= new.len()));
            c.queue.set_header(index, self.strings.borrow().text(key));
        }
        true
    }

    /// Shows the sheet of `next`. `current` says that it follows everything
    /// the person did; otherwise the lists keep the person's newer selection.
    pub(super) fn show(&self, next: Arc<Presentation>, current: bool) {
        let Some(hwnd) = self.hwnd.get() else {
            return;
        };
        let old = self.shown.borrow().clone();
        if old.as_ref().is_some_and(|old| Arc::ptr_eq(old, &next)) {
            return;
        }
        let Some(sheet) = &next.page else {
            return;
        };
        let before = old.as_ref().and_then(|old| old.page.as_ref());
        let c = self.controls();
        let mine = self.selected_operations();
        let focused_row = (c.queue.focused())
            .and_then(|row| Some(before?.rows.get(usize::try_from(row).ok()?)?.id));
        let replaced = self.shown.replace(Some(Arc::clone(&next)));
        let was_applying = self.applying.replace(true);

        self.show_head();
        for (at, row) in c.progress.iter().enumerate() {
            let tip = |sheet: &Sheet| sheet.progress.get(at).map(|line| line.tip.clone());
            let tips = [before.and_then(tip), tip(sheet)];
            if before.is_none() || tips[0] != tips[1] {
                let [_, tip] = tips;
                c.tips.set(row.name.hwnd(), &tip.unwrap_or_default());
            }
        }
        if before.is_none_or(|before| before.tabs != sheet.tabs) {
            c.tabs.set_labels(&sheet.tabs);
        }
        // The sheet lacks what the person did since it was asked for.
        let unsent = self.unsent.get();
        let is_change = |action: &PageAction| matches!(action, PageAction::Change(_));
        let is_behind = !current
            || unsent.queue
            || unsent.on_files()
            || self.actions.borrow().iter().any(is_change);
        let chosen = self.ahead.get();
        let ahead = if is_behind {
            chosen
        } else {
            Selected::default()
        };
        self.ahead.set(ahead);
        if !is_behind {
            self.turned.set(None);
            if c.find.text() != sheet.find {
                c.find.hwnd().set_text(&sheet.find);
            }
            if let Some(lists) = &sheet.lists {
                let by_folder = lists.by_folder();
                c.groupings[0].set_checked(!by_folder);
                c.groupings[1].set_checked(by_folder);
            }
        }
        let front = self.tab();
        if let Some(at) = sheet.tabs.iter().position(|label| label.tab == front) {
            c.tabs.select(at);
        }
        self.show_facts(sheet, before);
        self.show_advice(sheet, before);
        self.show_buttons(sheet, before);
        c.nothing.hwnd().set_text(&sheet.nothing);
        let has_new_columns = self.list_columns(sheet.tab);

        let before_rows = (before.map(|before| &before.rows))
            .filter(|before_rows| before_rows.same_order(&sheet.rows));
        let same_order = before_rows.is_some();
        // The line and the row of a drag stand in the queue as it was.
        if !same_order || sheet.tab != Tab::Queue {
            self.cancel_drag();
        }
        if let Some(before_rows) = before_rows {
            for (row, (old, new)) in before_rows.iter().zip(sheet.rows.iter()).enumerate() {
                if old != new {
                    c.queue.redraw_rows(row as u64..row as u64 + 1);
                }
            }
        } else {
            c.queue.set_count(sheet.rows.len() as u64);
        }
        if has_new_columns {
            c.queue.fit_columns();
        }
        let wanted = if ahead.queue { &mine } else { sheet.selected() };
        if !same_order || mine != *wanted {
            for (row, says) in sheet.rows.iter().enumerate() {
                let selected = wanted.contains(&says.id);
                if c.queue.row_state(row as u64).1 != selected {
                    c.queue.select(row as u64, selected);
                }
            }
        }
        if !same_order {
            // The selection can also hold rows of the other list.
            let place = (focused_row.and_then(|id| sheet.rows.position(id)))
                .or_else(|| sheet.rows.iter().position(|row| wanted.contains(&row.id)));
            c.queue.focus_in_place(place.map(|row| row as u64));
        }
        if let Some(row) = self.moved.take().and_then(|id| sheet.rows.position(id)) {
            c.queue.ensure_visible(row as u64);
        }
        // The person's rows name files of the lists that show. A turned tab
        // has other lists, and their own selection.
        let keeps = ahead.on_files()
            && before.is_some_and(|before| before.tab == sheet.tab && before.lists.is_some());
        if !keeps {
            self.ahead.set(Selected {
                queue: ahead.queue,
                ..Selected::default()
            });
            self.show_lists(sheet, chosen.groups);
        }
        self.applying.set(was_applying);
        self.layout(hwnd);
        if !is_behind && self.attends.take() && sheet.tab == Tab::Failures {
            let retry = c.actions[RETRY].hwnd();
            if retry.is_enabled() {
                retry.focus();
            }
        }
        if !is_behind
            && let Some(press) = self.pressed.take()
            && sheet.tab == Tab::Failures
        {
            self.press(press);
        }
        // Asked for now, so that the menu and a key have the answer.
        for row in sheet
            .rows
            .iter()
            .filter(|row| sheet.selected().contains(&row.id))
        {
            let _ = (self.can_step(row.id, true), self.can_step(row.id, false));
        }
        (self.retired.borrow_mut()).push((replaced, old), INLINE_ITEMS + 1);
    }

    /// Says that a press still waits, as `text` words it, or no more.
    pub(super) fn show_waiting(&self, text: Option<String>) {
        if self.waiting.replace(text.clone()) != text {
            self.show_head();
            if let Some(hwnd) = self.hwnd.get() {
                self.layout(hwnd);
            }
        }
    }

    /// Writes what the work came to, or what it does; the caller places it.
    fn show_head(&self) {
        let c = self.controls();
        if let Some(text) = &*self.waiting.borrow() {
            c.outcome.hwnd().set_text(text);
            return c.counts.hwnd().set_text("");
        }
        self.with_sheet(|sheet| {
            c.outcome.hwnd().set_text(&sheet.head.outcome);
            c.counts.hwnd().set_text(&sheet.head.rest);
        });
    }

    /// Says what helps. A sentence with a link gets its text once its room is
    /// known.
    fn show_advice(&self, sheet: &Sheet, before: Option<&Sheet>) {
        if before.is_some_and(|before| before.advice == sheet.advice) {
            return;
        }
        let c = self.controls();
        let text = (sheet.advice.as_ref()).map_or("", |advice| &advice.text);
        c.advice.hwnd().set_text(text);
        for control in [c.advice.hwnd(), c.advice_link.hwnd()] {
            c.tips.set(control, text);
        }
        self.show_advice_icon(sheet);
    }

    fn show_advice_icon(&self, sheet: &Sheet) {
        let control = self.controls().advice_icon;
        let side = icon::TEXT_HEIGHT.to_px(control.hwnd().dpi());
        match sheet.advice.as_ref().map(|advice| advice.glyph) {
            Some(Glyph::Warning) => {
                let color = severity_color(Severity::Elevated);
                control.show_colored(Glyph::Warning, side, color);
            }
            Some(glyph) => control.show_glyph(glyph, side),
            None => {}
        }
    }

    fn show_facts(&self, sheet: &Sheet, before: Option<&Sheet>) {
        let c = self.controls();
        for (at, (row, fact)) in c.facts.iter().zip(&sheet.facts).enumerate() {
            if before.is_some_and(|before| before.facts[at] == *fact) {
                continue;
            }
            let Some(fact) = fact else {
                c.tips.set(row.value.hwnd(), "");
                continue;
            };
            row.label.hwnd().set_text(&fact.label);
            let [_, _, last] = row.parts;
            let tip = match &fact.value {
                Value::Text(text) => {
                    row.value.hwnd().set_text(text);
                    text.clone()
                }
                Value::Named([name, rest]) => {
                    row.value.hwnd().set_text(name);
                    last.hwnd().set_text(rest);
                    format!("{name}{rest}")
                }
                Value::Parts(parts) => {
                    for (label, text) in row.parts.iter().zip(parts) {
                        label.hwnd().set_text(text);
                    }
                    String::new()
                }
            };
            c.tips.set(row.value.hwnd(), &tip);
        }
    }

    fn show_buttons(&self, sheet: &Sheet, before: Option<&Sheet>) {
        let c = self.controls();
        for (at, (button, says)) in c.buttons.iter().zip(&sheet.buttons).enumerate() {
            let old = before.and_then(|before| before.buttons.get(at));
            if old == Some(says) {
                continue;
            }
            button.hwnd().set_text(&says.caption);
            self.set_tip(at, *button, &says.tip);
            if old.is_none_or(|old| old.icon != says.icon) {
                button.set_icon(Some(says.icon));
            }
            if !says.enabled && Hwnd::focused() == Some(button.hwnd()) {
                c.queue.hwnd().focus();
            }
            button.hwnd().set_enabled(says.enabled);
        }
        if let Some(footer) = &sheet.footer {
            let old = before.and_then(|before| before.footer.as_ref());
            if old.is_none_or(|old| old.tip != footer.tip) {
                c.tips
                    .set(c.footer.hwnd(), &footer.tip.replace('\n', "\r\n"));
            }
        }
        let tries = tries(sheet);
        let known = before.map(self::tries);
        for (button, (how, _, glyph)) in c.actions.iter().zip(RETRIES) {
            let icon = tries.icon(how, glyph);
            if known.is_none_or(|known| known.icon(how, glyph) != icon) {
                button.set_icon(Some(icon));
            }
        }
        if before.and_then(|before| before.footer.as_ref()) != sheet.footer.as_ref() {
            let tips = self.with_words(|words| {
                let [replace, both, again] = RETRIES.map(|(how, ..)| tries.tip(words, how));
                [replace, both, again, tries.clear_tip(words)]
            });
            for (at, (button, tip)) in c.actions.iter().zip(&tips).enumerate() {
                self.set_tip(c.buttons.len() + at, *button, tip);
            }
        }
        let retries = RETRIES.map(|(how, ..)| tries.can(how) > 0);
        for (button, enabled) in
            (c.actions.iter()).zip(retries.into_iter().chain([tries.free() > 0]))
        {
            if !enabled && Hwnd::focused() == Some(button.hwnd()) {
                self.home().focus();
            }
            button.hwnd().set_enabled(enabled);
        }
        c.rows().iter().for_each(|row| rest(row, None));
    }

    /// Shows `tip` over `button`, also while it is off, in the place `at`
    /// behind it.
    fn set_tip(&self, at: usize, button: Button, tip: &str) {
        let c = self.controls();
        let tip = tip.replace('\n', "\r\n");
        c.tips.set(button.hwnd(), &tip);
        c.offs.set_area(at, &tip);
    }

    /// Shows the groups and the files of `sheet`. With `chosen` the person
    /// selected groups, which the sheet can answer with the same lists and
    /// another selection.
    fn show_lists(&self, sheet: &Sheet, chosen: bool) {
        let c = self.controls();
        let focused = |list: ListView| usize::try_from(list.focused()?).ok();
        let (group, file) = (focused(c.groups), focused(c.files));
        let shown = self.listed.replace(sheet.lists.clone());
        let group = (group.zip(shown.as_ref()))
            .and_then(|(row, shown)| Some((row, shown.groups.get(row)?.key.clone())));
        let both = shown.as_ref().zip(sheet.lists.as_ref());
        let same = both.is_some_and(|(shown, lists)| lists.same_rows(shown));
        let says_more = both.is_some_and(|(shown, lists)| !Arc::ptr_eq(shown, lists));
        let same_choice = both.is_some_and(|(shown, lists)| lists.same_choice(shown));
        let show_rows = |list: ListView, count: usize| {
            if same_choice {
                list.set_count(count as u64);
            } else {
                list.replace_rows(count as u64);
            }
        };
        (self.retired.borrow_mut()).push(shown, INLINE_ITEMS + 1);
        let Some(lists) = &sheet.lists else {
            return;
        };
        if same {
            if chosen {
                self.select_groups(lists);
            }
            // A retry took files of these rows or let them go.
            if says_more {
                self.show_columns(lists);
                c.files.redraw_visible();
            }
            if sheet.marked.is_none() && c.files.selected_count() > 0 {
                c.files.deselect_all();
            }
            return;
        }
        let header = if lists.by_folder() {
            "operations_page.folder"
        } else {
            "file_operations.column_reason"
        };
        c.groups.set_header(0, self.strings.borrow().text(header));
        show_rows(c.groups, lists.groups.len());
        self.select_groups(lists);
        // Rows that left the list take no focus with them.
        if let Some((row, key)) = group
            && let Some(last) = lists.groups.len().checked_sub(1)
        {
            let place = lists.groups.iter().position(|group| group.key == key);
            c.groups
                .focus_in_place(Some(place.unwrap_or(row.min(last)) as u64));
        }
        if c.groups.focused().is_none() {
            let first = lists
                .groups
                .iter()
                .position(|group| lists.is_selected(group));
            c.groups.focus_in_place(first.map(|row| row as u64));
        }
        c.files.deselect_all();
        show_rows(c.files, lists.count());
        self.show_columns(lists);
        match sheet.marked.as_deref() {
            Some(rows) if !rows.is_empty() && rows.len() == lists.count() => c.files.select_all(),
            Some(rows) => {
                for &row in rows {
                    c.files.select(row as u64, true);
                }
            }
            None => {}
        }
        if let Some((row, last)) = file.zip(lists.count().checked_sub(1)) {
            c.files.focus_in_place(Some(row.min(last) as u64));
        }
    }

    fn select_groups(&self, lists: &Lists) {
        let groups = self.controls().groups;
        for (row, group) in lists.groups.iter().enumerate() {
            let selected = lists.is_selected(group);
            if groups.row_state(row as u64).1 != selected {
                groups.select(row as u64, selected);
            }
        }
    }

    /// Gives the files the columns that say something, and the sort's arrow.
    fn show_columns(&self, lists: &Lists) {
        let c = self.controls();
        let columns = lists.columns(self.is_small());
        if *self.columns.borrow() != columns {
            let old = self.columns.replace(columns.clone());
            for index in (0..old.len()).rev() {
                c.files.delete_column(index);
            }
            for (index, shown) in columns.iter().enumerate() {
                (c.files).insert_column(index, &column(*shown == Column::Size));
                c.files
                    .set_header(index, self.strings.borrow().text(shown.header()));
            }
            c.files.fit_columns();
        }
        let sorted = lists.sort().and_then(|sort| {
            let at = columns
                .iter()
                .position(|one| *one == Column::ALL[sort.column])?;
            Some((at, !sort.descending))
        });
        c.files.show_sort(columns.len(), sorted);
    }

    fn is_small(&self) -> bool {
        self.hwnd
            .get()
            .is_some_and(|hwnd| Layout::is_small(hwnd.client_size(), hwnd.dpi()))
    }

    /// The list that the tab is about, which takes the keyboard first.
    pub(super) fn home(&self) -> Hwnd {
        let c = self.controls();
        let home = self.with_sheet(|sheet| match sheet.tab {
            _ if sheet.tabs.is_empty() => c.back.hwnd(),
            Tab::Failures if is_grouped(sheet) => c.groups.hwnd(),
            Tab::Failures => c.files.hwnd(),
            Tab::Queue | Tab::Deletes => c.queue.hwnd(),
        });
        home.unwrap_or(c.queue.hwnd())
    }

    /// The Find box, while it shows.
    pub(super) fn find(&self) -> Option<Edit> {
        let find = self.controls().find;
        find.hwnd().is_visible().then_some(find)
    }

    /// The page hides, so a drag and a selection on it are over.
    pub(super) fn leave(&self) {
        self.cancel_drag();
        self.unsent.set(Selected::default());
        self.ahead.set(Selected::default());
        self.turned.set(None);
        self.pressed.set(None);
        self.attends.set(false);
    }

    fn post(&self, action: PageAction) {
        self.actions.borrow_mut().push(action);
        self.owner.post(QUEUE_CHANGED);
    }

    fn change(&self, change: Change) {
        self.post(PageAction::Change(change));
    }

    /// The operations whose rows are selected in the list now.
    fn selected_operations(&self) -> HashSet<OperationId> {
        self.with_sheet(|sheet| {
            (selected_rows(self.controls().queue).into_iter())
                .filter_map(|row| sheet.rows.get(row).map(|row| row.id))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Runs `command` on what the list selects now, which can be ahead of the
    /// sheet.
    fn run(&self, command: Command) {
        self.run_on(command, &self.selected_operations());
    }

    fn run_on(&self, command: Command, selected: &HashSet<OperationId>) {
        let targets = self.with_sheet(|sheet| sheet.targets(command, selected));
        let Some(targets) = targets.filter(|targets| !targets.is_empty()) else {
            return;
        };
        if command != Command::Retry {
            return self.post(PageAction::Run(command, targets));
        }
        match self.with_sheet(|sheet| sheet.retried(&targets)).flatten() {
            Some(files) => self.post(PageAction::Retry(files, Retry::Again)),
            None => {
                self.attends.set(true);
                self.change(Change::Attend(targets));
            }
        }
    }

    /// The files that a button acts on: the selected rows, or all that are
    /// shown.
    fn chosen(&self) -> Option<(Arc<Lists>, Option<Vec<usize>>)> {
        let lists = self.lists().filter(|lists| lists.count() > 0)?;
        let rows = selected_rows(self.controls().files);
        if rows.is_empty() {
            // The files that were selected are done, and a second press acts
            // on no others.
            let none = self.with_sheet(|sheet| sheet.marked.as_ref().is_some_and(|m| m.is_empty()));
            if none == Some(true) {
                return None;
            }
        }
        Some((lists, (!rows.is_empty()).then_some(rows)))
    }

    /// The paths of the selected files; `None` when none is selected.
    fn chosen_paths(&self) -> Option<Vec<PathBuf>> {
        let rows = selected_rows(self.controls().files);
        let paths = self.lists()?.paths(&rows);
        (!paths.is_empty()).then_some(paths)
    }

    /// Whether the person chose other files than the list shows: another
    /// group or grouping, another tab or another text to find.
    fn is_turning(&self) -> bool {
        let find = self.controls().find.text();
        let by_folder = self.controls().groupings[1].is_checked();
        self.ahead.get().groups
            || self.turned.get().is_some()
            || self
                .lists()
                .is_some_and(|lists| lists.by_folder() != by_folder)
            || self.with_sheet(|sheet| sheet.find != find) == Some(true)
    }

    fn press(&self, press: Press) {
        if self.is_turning() {
            return self.pressed.set(Some(press));
        }
        if let Some((lists, rows)) = self.chosen() {
            self.post(match press {
                Press::Retry(how) => PageAction::Retry(Chosen::Files(lists, rows), how),
                Press::Clear => PageAction::Clear(lists, rows),
            });
        }
    }

    fn turn(&self, tab: Tab) {
        if self.tab() == tab {
            return;
        }
        self.turned.set(Some(tab));
        self.pressed.set(None);
        self.controls().find.hwnd().set_text("");
        self.change(Change::Turn(tab));
    }

    /// Opens or closes the group at `row`, or with `None` changes it to the
    /// other. The sheet can lag behind the keys, so it does not decide whether
    /// there is something to do.
    fn fold(&self, row: Option<u64>, open: Option<bool>) {
        let lists = self.lists();
        let group = row
            .and_then(|row| usize::try_from(row).ok())
            .and_then(|row| lists.as_ref()?.groups.get(row));
        if let Some(group) = group.filter(|group| group.open.is_some()) {
            self.change(Change::Fold(group.key.clone(), open));
        }
    }

    /// Whether the page took `key`, pressed in `target`.
    fn key(&self, target: Hwnd, key: Keystroke) -> bool {
        let c = self.controls();
        let plain = !key.alt && !key.ctrl && !key.shift;
        let only = |ctrl: bool, alt: bool| key.ctrl == ctrl && key.alt == alt && !key.shift;
        let on_queue = target == c.queue.hwnd();
        let on_files = target == c.files.hwnd();
        let on_groups = target == c.groups.hwnd();
        let step = match key.key {
            Key::Left | Key::Up if plain => Some(-1),
            Key::Right | Key::Down if plain => Some(1),
            _ => None,
        };
        if let Some((step, row)) = step.zip(c.row(target)) {
            let on: Vec<Button> = (row.iter().copied())
                .filter(|button| button.hwnd().is_enabled())
                .collect();
            if let Some(at) = on.iter().position(|button| button.hwnd() == target) {
                let next = (at as isize + step).rem_euclid(on.len() as isize);
                let next = on[next as usize].hwnd();
                rest(&row, Some(next));
                next.focus();
            }
            return true;
        }
        match key.key {
            Key::Escape if plain => {
                if self.drag.get().is_some() {
                    self.cancel_drag();
                } else if c.find.hwnd().is_visible() && !c.find.text().is_empty() {
                    // Its EN_CHANGE sends the change.
                    c.find.hwnd().set_text("");
                } else {
                    self.post(PageAction::Close);
                }
            }
            Key::Tab if key.ctrl && !key.alt => {
                let front = self.tab();
                let next = self.with_sheet(|sheet| {
                    let count = sheet.tabs.len();
                    let shown = sheet.tabs.iter().position(|label| label.tab == front)?;
                    let step = if key.shift { count - 1 } else { 1 };
                    Some(sheet.tabs[(shown + step) % count].tab)
                });
                if let Some(next) = next.flatten() {
                    self.turn(next);
                }
            }
            Key::Up | Key::Down if on_queue && only(false, true) => {
                self.step(self.only(), key.key == Key::Up);
            }
            Key::Enter if on_queue && only(true, false) => self.run(Command::First),
            // `IsDialogMessageW` would take it from the lists.
            Key::Enter if on_queue && plain => self.run(Command::Edit),
            Key::Enter if on_groups && plain => self.fold(c.groups.focused(), None),
            Key::Delete if on_queue && plain => self.run(Command::Delete),
            Key::Delete if (on_files || on_groups) && plain => self.press(Press::Clear),
            Key::Letter(b'A') if on_queue && only(true, false) => c.queue.select_all(),
            Key::Letter(b'A') if on_files && only(true, false) => c.files.select_all(),
            Key::Left | Key::Right if on_groups && plain => {
                self.fold(c.groups.focused(), Some(key.key == Key::Right));
            }
            Key::Down | Key::Enter if target == c.find.hwnd() && plain => c.files.hwnd().focus(),
            _ => return false,
        }
        true
    }

    /// The one selected operation, which Move up and Move down move.
    fn only(&self) -> Option<OperationId> {
        let selected = self.selected_operations();
        let mut selected = selected.into_iter();
        selected.next().filter(|_| selected.next().is_none())
    }

    fn step(&self, only: Option<OperationId>, up: bool) {
        let before = only.and_then(|id| {
            let before = self.with_sheet(|sheet| file_operations::move_step(&sheet.rows, id, up));
            Some((id, before.flatten()?))
        });
        if let Some((id, before)) = before {
            self.post(PageAction::Move(id, before));
        }
    }

    /// Whether the queue lets the operation move up or down.
    fn can_step(&self, id: OperationId, up: bool) -> Result<bool, OrderRefused> {
        let step = self.with_sheet(|sheet| file_operations::move_step(&sheet.rows, id, up));
        let Some(before) = step.flatten() else {
            return Ok(false);
        };
        let purpose = if up {
            CheckPurpose::Up
        } else {
            CheckPurpose::Down
        };
        (self.queue.check_move(purpose, id, before))
            .map_or(Ok(false), |answer| answer.map(|()| true))
    }

    /// Opens the menu of the drive card at `point`, in client coordinates,
    /// below the card, so its numbers stay in sight.
    fn show_files_menu(&self, hwnd: Hwnd, point: (i32, i32)) {
        let row = self.layout.get().drives;
        let Some(at) = (0..row.cards).find(|&at| row.place(at).contains(point)) else {
            return;
        };
        let Some(disk) = self.controls().drives.drive(at) else {
            return;
        };
        // A drive that only a delete uses has no number.
        let Some(at_once) = self.queue.engine().at_once(&disk) else {
            return;
        };
        let menu = self.with_words(|words| FilesMenu::new(at_once, words.strings, words.numbers));
        let current = menu.states.iter().position(|(_, _, current)| *current);
        let (page, card) = (hwnd.screen_rect(), row.place(at));
        let below = ((page.x + card.x).0, (page.y + card.bottom()).0);
        let chosen = Menu::track_popup_highlighted(
            hwnd,
            &menu.items,
            below,
            &menu.states,
            current.unwrap_or(0),
        );
        if let Some(choice) = chosen.and_then(FilesMenu::choice) {
            self.post(PageAction::FilesAtOnce(disk, choice));
        }
    }

    fn show_menu(&self, hwnd: Hwnd, from: Hwnd, point: Option<(i32, i32)>) {
        let c = self.controls();
        let list = if from == c.queue.hwnd() {
            c.queue
        } else if from == c.groups.hwnd() {
            c.groups
        } else if from == c.files.hwnd() {
            c.files
        } else {
            return;
        };
        let Some(point) = point.or_else(|| list.focused_row_point()) else {
            return;
        };
        let item = |id, text: &str, glyph| MenuNode::Item {
            id,
            text: text.to_owned(),
            mark: Mark::None,
            glyph,
        };
        if from != c.queue.hwnd() {
            let mut items = Vec::new();
            let mut states = Vec::new();
            let paths = self.chosen_paths().filter(|_| from == c.files.hwnd());
            if let Some(paths) = &paths {
                let show = self
                    .strings
                    .borrow()
                    .text("command.show_in_commander")
                    .to_owned();
                let copy = self
                    .strings
                    .borrow()
                    .text("command.copy_as_path")
                    .to_owned();
                items.push(item(SHOW, &show, None));
                items.push(item(COPY_PATHS, &copy, Some(Glyph::Copy)));
                items.push(MenuNode::Separator);
                states.extend([(SHOW, paths.len() == 1, false), (COPY_PATHS, true, false)]);
            }
            let tries = self.with_sheet(tries).unwrap_or_default();
            for (id, (how, caption, glyph)) in (FIRST_BUTTON..).zip(RETRIES) {
                let glyph = tries.icon(how, glyph).glyph();
                items.push(item(id, self.strings.borrow().text(caption), Some(glyph)));
            }
            items.push(MenuNode::Separator);
            let clear = FIRST_BUTTON + RETRIES.len() as u16;
            let caption = self
                .strings
                .borrow()
                .text("operations_page.clear_list")
                .to_owned();
            items.push(item(clear, &caption, Some(Glyph::EraseTool)));
            states.extend(
                (FIRST_BUTTON..)
                    .zip(&c.actions)
                    .map(|(id, button)| (id, button.hwnd().is_enabled(), false)),
            );
            match Menu::track_popup(hwnd, &items, point, &states, None) {
                Some(SHOW) => {
                    if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                        self.post(PageAction::Show(path));
                    }
                }
                Some(COPY_PATHS) => self.post(PageAction::CopyPaths(paths.unwrap_or_default())),
                Some(id) => match RETRIES.get(usize::from(id.saturating_sub(FIRST_BUTTON))) {
                    Some((how, ..)) => self.press(Press::Retry(*how)),
                    None => self.press(Press::Clear),
                },
                None => {}
            }
            return;
        }
        let selected = self.selected_operations();
        if selected.is_empty() {
            return;
        }
        let only = self.only();
        let buttons =
            self.with_sheet(|sheet| self.with_words(|words| sheet.buttons(words, &selected)));
        let buttons = buttons.unwrap_or_default();
        let mut items = Vec::new();
        let mut states = Vec::new();
        for (id, button) in (FIRST_BUTTON..).zip(buttons.iter().skip(1)) {
            items.push(item(id, &button.caption, Some(button.icon.glyph())));
            states.push((id, button.enabled, false));
        }
        items.push(MenuNode::Separator);
        for (id, key, up) in [
            (MOVE_UP, "file_operations.menu_move_up", true),
            (MOVE_DOWN, "file_operations.menu_move_down", false),
        ] {
            items.push(item(id, self.strings.borrow().text(key), None));
            let can = only.is_some_and(|id| matches!(self.can_step(id, up), Ok(true)));
            states.push((id, can, false));
        }
        let drives = self.add_drives(only, &mut items, &mut states);
        // The menu runs its own message loop, so nothing is borrowed here.
        let chosen = Menu::track_popup_live(hwnd, &items, point, &states, None, |menu| {
            self.order_menu.set(only.zip(menu));
        });
        // The queue went on meanwhile and can have cleared the selection, so
        // the choice acts on the rows that the menu was opened on.
        match chosen {
            Some(MOVE_UP) => self.step(only, true),
            Some(MOVE_DOWN) => self.step(only, false),
            Some(id) if id >= DRIVE_ITEMS => {
                let disk = drives.get(usize::from(id / DRIVE_ITEMS) - 1).cloned();
                let choice = FilesMenu::choice(id % DRIVE_ITEMS);
                if let Some((disk, choice)) = disk.zip(choice) {
                    self.post(PageAction::FilesAtOnce(disk, choice));
                }
            }
            Some(id) => {
                let at = usize::from(id - FIRST_BUTTON) + 1;
                if let Some(button) = buttons.get(at) {
                    self.run_on(button.command, &selected);
                }
            }
            None => {}
        }
    }

    /// Adds the menu of each drive card that the operation uses to the menu
    /// of its row, because only the mouse reaches the cards. Returns the
    /// drives, whose items have the IDs from [`DRIVE_ITEMS`] times their place
    /// on, counted from 1.
    fn add_drives(
        &self,
        only: Option<OperationId>,
        items: &mut Vec<MenuNode>,
        states: &mut Vec<(u16, bool, bool)>,
    ) -> Vec<Disk> {
        let engine = self.queue.engine();
        let used = only.and_then(|id| self.with_sheet(|sheet| sheet.drives(id)));
        let mut drives = Vec::new();
        for disk in used.unwrap_or_default() {
            let name = self.with_words(|words| self.controls().drives.name(&disk, words.strings));
            // A drive that only a delete uses has no number.
            let Some((name, at_once)) = name.zip(engine.at_once(&disk)) else {
                continue;
            };
            if drives.is_empty() {
                items.push(MenuNode::Separator);
            }
            drives.push(disk);
            let first = DRIVE_ITEMS * drives.len() as u16;
            let menu = self.with_words(|words| {
                FilesMenu::new(at_once, words.strings, words.numbers).within(first)
            });
            items.push(MenuNode::Submenu {
                text: (self.strings.borrow()).format("operations_page.menu_files", &[&name]),
                children: menu.items,
                aligned_right: false,
            });
            states.extend(menu.states);
        }
        drives
    }

    /// The queue answered whether a row may move, which the open menu and a
    /// drag show.
    pub(super) fn order_checked(&self) {
        if let Some((id, menu)) = self.order_menu.get() {
            for (item, up) in [(MOVE_UP, true), (MOVE_DOWN, false)] {
                menu.set_state(item, matches!(self.can_step(id, up), Ok(true)), false);
            }
        }
        if self.drag.get().is_some()
            && let Some(point) = self.hwnd.get().and_then(Hwnd::cursor_point)
        {
            self.drag_to(point);
        }
    }

    fn begin_drag(&self, hwnd: Hwnd) {
        // The queue refuses what may not move, and the pointer says so.
        if let Some(id) = self.only() {
            self.drag.set(Some(Drag { id, gap: None }));
            hwnd.capture_mouse();
            hwnd.set_timer(DRAG_SCROLL, DRAG_SCROLL_MS);
        }
    }

    /// Marks the gap under `point` with a line where the queue allows the
    /// drop.
    fn drag_to(&self, point: (i32, i32)) {
        let Some(drag) = self.drag.get() else {
            return;
        };
        let list = self.controls().queue;
        let landing = list.gap_at(point).and_then(|gap| {
            self.with_sheet(|sheet| {
                let (gap, before) = file_operations::landing(&sheet.rows, gap);
                let stays = file_operations::stays_in_place(&sheet.rows, drag.id, before);
                (!stays).then_some((gap, before))
            })
            .flatten()
        });
        let checked = landing.map(|(gap, before)| {
            (
                gap,
                self.queue.check_move(CheckPurpose::Drag, drag.id, before),
            )
        });
        let gap = match checked {
            Some((gap, Some(Ok(())))) => Some(gap),
            _ => None,
        };
        if gap != drag.gap {
            let height = Dip(2).to_px(list.hwnd().dpi());
            let line = self.controls().drop_line.hwnd();
            let place = gap.and_then(|gap| list.gap_line(gap, height));
            let moves: Vec<_> = place.map(|place| (line, place)).into_iter().collect();
            win::place_children(&moves, &[(line, place.is_some())]);
        }
        show_drag_cursor(matches!(checked, Some((_, Some(Err(_))))));
        self.drag.set(Some(Drag { gap, ..drag }));
    }

    fn drag_scroll(&self, hwnd: Hwnd) {
        let list = self.controls().queue;
        if self.drag.get().is_some()
            && let Some(point) = hwnd.cursor_point()
            && let Some(edge) = list.edge_past(point)
        {
            list.scroll_row(edge);
            // The line stands at the place of a row, which scrolled away.
            self.controls().drop_line.hwnd().set_visible(false);
            self.drag
                .set((self.drag.get()).map(|drag| Drag { gap: None, ..drag }));
            self.drag_to(point);
        }
    }

    fn drop_drag(&self) {
        let Some(drag) = self.drag.get() else {
            return;
        };
        self.cancel_drag();
        let before = drag
            .gap
            .and_then(|gap| self.with_sheet(|sheet| file_operations::landing(&sheet.rows, gap).1));
        if let Some(before) = before {
            self.post(PageAction::Move(drag.id, before));
        }
    }

    fn cancel_drag(&self) {
        if self.drag.get().is_some() {
            self.end_drag();
            window::release_mouse();
        }
    }

    fn end_drag(&self) {
        if self.drag.take().is_some() {
            if let Some(hwnd) = self.hwnd.get() {
                hwnd.kill_timer(DRAG_SCROLL);
            }
            self.controls().drop_line.hwnd().set_visible(false);
        }
    }

    fn on_control(&self, event: ControlEvent) {
        let c = self.controls();
        if c.back.clicked(event) == Some(BACK) {
            self.post(PageAction::Close);
        } else if let Some(at) = (c.groupings.iter()).position(|button| button.clicked(event)) {
            let by_folder = at == 1;
            if self
                .lists()
                .is_some_and(|lists| lists.by_folder() != by_folder)
            {
                self.pressed.set(None);
                self.change(Change::Regroup { by_folder });
            }
            // Its access key asks for the groups, not for the button.
            if window::only_alt_held() {
                c.groups.hwnd().focus();
            }
        } else if c.find.changed(event) {
            if !self.applying.get() {
                self.pressed.set(None);
                self.change(Change::Find(c.find.text()));
            }
        } else if let Some(at) = c.actions.iter().position(|button| button.clicked(event)) {
            match RETRIES.get(at) {
                Some((how, ..)) => self.press(Press::Retry(*how)),
                None => self.press(Press::Clear),
            }
        } else if let Some(at) = c.buttons.iter().position(|button| button.clicked(event)) {
            let command = self.with_sheet(|sheet| sheet.buttons.get(at).map(|says| says.command));
            if let Some(command) = command.flatten() {
                self.run(command);
            }
        }
    }

    /// Tells the follower what the person selected, once for each action.
    fn send_selected(&self) {
        let c = self.controls();
        let changed = self.unsent.take();
        if changed.queue {
            self.change(Change::Select(
                self.selected_operations().into_iter().collect(),
            ));
        }
        let Some(lists) = self.lists() else {
            return;
        };
        if changed.groups {
            let keys = (selected_rows(c.groups).into_iter())
                .filter_map(|row| lists.groups.get(row).map(|group| group.key.clone()))
                .collect();
            self.change(Change::Groups(keys));
        } else if changed.files {
            let rows = selected_rows(c.files);
            let rows = (!rows.is_empty()).then_some(rows);
            self.change(Change::Files { lists, rows });
        }
    }

    /// Has the follower take what is selected in `list` once the message ends.
    fn follow_selected(&self, hwnd: Hwnd, list: ListView) {
        let c = self.controls();
        for cell in [&self.unsent, &self.ahead] {
            let mut selected = cell.get();
            selected.queue |= list.hwnd() == c.queue.hwnd();
            selected.groups |= list.hwnd() == c.groups.hwnd();
            selected.files |= list.hwnd() == c.files.hwnd();
            cell.set(selected);
        }
        // The press was for the files that were chosen then.
        self.pressed.set(None);
        hwnd.post_deferred();
    }

    fn on_notify(&self, hwnd: Hwnd, mut notification: Notification) -> Option<LRESULT> {
        let c = self.controls.get()?;
        if c.link.clicked(&notification) {
            let silent = self.with_sheet(|sheet| Some(sheet.silent.as_ref()?.operations.clone()));
            if let Some(blocked) = silent.flatten() {
                self.turned.set(Some(Tab::Queue));
                self.change(Change::Turn(Tab::Queue));
                self.change(Change::Select(blocked));
            }
            return Some(LRESULT(0));
        }
        if c.advice_link.clicked(&notification) {
            let target = self.with_sheet(|sheet| sheet.advice.as_ref()?.target.clone());
            if let Some(target) = target.flatten() {
                self.post(PageAction::Show(target));
            }
            return Some(LRESULT(0));
        }
        if let Some(request) = c.back.tip_request(&notification) {
            request.set(self.strings.borrow().text("operations_page.back"));
            return Some(LRESULT(0));
        }
        if let Some(at) = c.tabs.turned(&notification) {
            let tab = self.with_sheet(|sheet| sheet.tabs.get(at).map(|label| label.tab));
            if let Some(tab) = tab.flatten() {
                self.turn(tab);
            }
            return Some(LRESULT(0));
        }
        for list in [c.queue, c.groups, c.files] {
            if let Some(tip) = list.info_tip(&mut notification) {
                let text = self.row_tip(list, tip.row()?)?;
                return Some(tip.set(&text));
            }
        }
        let from = notification.sender();
        let list = [c.queue, c.groups, c.files]
            .into_iter()
            .find(|list| from == list.hwnd())?;
        match list.notification(notification)? {
            ListNotify::GetDispInfo(mut info) => {
                self.fill_cell(list, &mut info);
                Some(LRESULT(0))
            }
            ListNotify::CacheHint(_) => {
                list.rows_drawn();
                Some(LRESULT(0))
            }
            ListNotify::SelectionChanged(_) if !self.applying.get() => {
                self.follow_selected(hwnd, list);
                None
            }
            ListNotify::BeginDrag if list.hwnd() == c.queue.hwnd() => {
                self.begin_drag(hwnd);
                None
            }
            ListNotify::ColumnClick(column) if list.hwnd() == c.files.hwnd() => {
                let clicked = self.columns.borrow().get(column).copied();
                if let Some(at) = Column::ALL.iter().position(|one| Some(*one) == clicked) {
                    self.change(Change::Sort(at));
                }
                Some(LRESULT(0))
            }
            ListNotify::Activated if list.hwnd() == c.queue.hwnd() => {
                self.run(Command::Edit);
                None
            }
            ListNotify::Activated if list.hwnd() == c.groups.hwnd() => {
                self.fold(c.groups.focused(), None);
                None
            }
            ListNotify::Clicked if list.hwnd() == c.groups.hwnd() => {
                // A click on the selected group changes no selection, but it
                // goes back from single files to all of the group.
                self.follow_selected(hwnd, list);
                self.fold(
                    window::cursor_screen().and_then(|at| c.groups.icon_at(at)),
                    None,
                );
                None
            }
            _ => None,
        }
    }

    fn fill_cell(&self, list: ListView, info: &mut notify::DispInfo) {
        let c = self.controls();
        let Ok(row) = usize::try_from(info.row()) else {
            return;
        };
        let glyph_at = |glyph: Glyph| FAILED_GLYPHS.iter().position(|one| *one == glyph);
        let mut image = None;
        let mut text = None;
        let mut indent = 0;
        if list.hwnd() == c.queue.hwnd() {
            self.with_sheet(|sheet| {
                let shown = sheet.rows.get(row);
                image = shown.map(icon_index);
                text = shown.and_then(|row| row.cells.get(info.column()).cloned());
            });
            let is_folder = matches!(
                columns(self.listing.get()).get(info.column()),
                Some(&("file_operations.from" | "file_operations.to" | "operations_page.folder"))
            );
            if is_folder && info.wants_text() {
                text = text.map(|text| compact_cell(list, info.column(), &text));
            }
        } else if let Some(lists) = self.lists() {
            if list.hwnd() == c.files.hwnd() {
                image = lists.glyph(row).and_then(glyph_at);
                let column = self.columns.borrow().get(info.column()).copied();
                if info.wants_text() {
                    text = column
                        .map(|column| self.with_words(|words| lists.cell(words, row, column)));
                    if column == Some(Column::Folder) {
                        text = text.map(|text| compact_cell(list, info.column(), &text));
                    }
                }
            } else if let Some(group) = lists.groups.get(row) {
                image = glyph_at(match group.open {
                    Some(true) => Glyph::ChevronDown,
                    Some(false) => Glyph::ChevronRight,
                    None => group.glyph,
                });
                indent = group.level;
                text = Some(if info.column() == 0 {
                    group.label.clone()
                } else {
                    self.with_words(|words| words.numbers.integer(group.count() as u64))
                });
            }
        }
        if info.wants_image() {
            info.set_image(image.and_then(|image| i32::try_from(image).ok()));
        }
        info.set_indent(indent);
        if info.wants_text() {
            info.set_text(&text.unwrap_or_default());
        }
    }

    fn row_tip(&self, list: ListView, row: usize) -> Option<String> {
        let c = self.controls();
        if list.hwnd() == c.queue.hwnd() {
            let tip = self.with_sheet(|sheet| {
                let row = sheet.rows.get(row)?;
                // The names, which a narrow column cuts, and not the numbers.
                let names = row.cells.len().saturating_sub(NUMBERS);
                let says = row.cells[..names].iter().chain(&row.stuck);
                let lines: Vec<&str> = says
                    .map(String::as_str)
                    .filter(|line| !line.is_empty())
                    .collect();
                Some(lines.join("\n"))
            });
            return tip.flatten();
        }
        let lists = self.lists()?;
        if list.hwnd() == c.groups.hwnd() {
            let group = lists.groups.get(row)?;
            return Some(if group.tip.is_empty() {
                group.label.clone()
            } else {
                group.tip.clone()
            });
        }
        Some(self.with_words(|words| lists.tip(words, row)))
    }

    pub(super) fn destroy(&self) {
        let shown = (self.shown.take(), self.listed.take());
        self.retired.borrow_mut().push(shown, INLINE_ITEMS + 1);
        if let Some(controls) = self.controls.get() {
            controls.drives.clear_arrows();
        }
        if let Some(hwnd) = self.hwnd.take() {
            hwnd.destroy();
        }
    }
}

/// A column whose header comes later, and which the list fits.
fn column(right_aligned: bool) -> ListColumn<'static> {
    ListColumn {
        header: "",
        width: Px(0),
        right_aligned,
    }
}

fn selected_rows(list: ListView) -> Vec<usize> {
    if list.selected_count() == list.count() {
        return (0..usize::try_from(list.count()).unwrap_or(0)).collect();
    }
    let next = |after: Option<u64>| list.next_selected(after);
    std::iter::successors(next(None), |row| next(Some(*row)))
        .filter_map(|row| usize::try_from(row).ok())
        .collect()
}

impl WindowProc for Page {
    fn message(&self, hwnd: Hwnd, message: Message<'_>) -> Option<LRESULT> {
        match message {
            Message::Destroy => {
                window::own_keys(hwnd, false);
                self.hwnd.set(None);
                Some(LRESULT(0))
            }
            Message::Size => {
                if self.controls.get().is_some() {
                    self.layout(hwnd);
                    // A larger window has room for the Operation column.
                    if let Some(lists) = self.lists() {
                        self.show_columns(&lists);
                    }
                }
                Some(LRESULT(0))
            }
            Message::DpiChanged { .. } => {
                self.restyle(hwnd);
                Some(LRESULT(0))
            }
            Message::Deferred => {
                self.send_selected();
                Some(LRESULT(0))
            }
            // A held `Esc` that emptied Find does not go on to close the page.
            Message::KeyDown {
                target,
                keystroke,
                repeat,
            } => Some(LRESULT(isize::from(
                (repeat && keystroke == Keystroke::plain(Key::Escape))
                    || self.key(target, keystroke),
            ))),
            Message::Command(notify::Command::Control(event)) => {
                self.on_control(event);
                Some(LRESULT(0))
            }
            Message::Notify(notification) => self.on_notify(hwnd, notification),
            Message::LeftButtonDown { point } => {
                self.show_files_menu(hwnd, point);
                Some(LRESULT(0))
            }
            Message::ContextMenu { from, point } => {
                if from == hwnd {
                    if let Some(point) = point.and_then(|_| hwnd.cursor_point()) {
                        self.show_files_menu(hwnd, point);
                    }
                } else {
                    self.show_menu(hwnd, from, point);
                }
                Some(LRESULT(0))
            }
            Message::MouseMove { point } => {
                self.drag_to(point);
                Some(LRESULT(0))
            }
            Message::LeftButtonUp => {
                self.drop_drag();
                Some(LRESULT(0))
            }
            Message::CaptureChanged => {
                self.end_drag();
                Some(LRESULT(0))
            }
            Message::Timer(DRAG_SCROLL) => {
                self.drag_scroll(hwnd);
                Some(LRESULT(0))
            }
            Message::CtlColorStatic { colors, control } => {
                let c = self.controls.get()?;
                if let Some(ink) = c.drives.ink(control) {
                    return Some(ink.answer(colors));
                }
                if let Some(row) = (c.progress.iter()).find(|row| row.texts().contains(&control)) {
                    return Some(if row.is_muted.get() {
                        colors.note()
                    } else {
                        colors.on_ground()
                    });
                }
                let on_page = [
                    c.outcome_icon.hwnd(),
                    c.outcome.hwnd(),
                    c.counts.hwnd(),
                    c.warning_icon.hwnd(),
                    c.warning.hwnd(),
                    c.link.hwnd(),
                    c.footer_icon.hwnd(),
                    c.footer.hwnd(),
                ];
                let muted = control == c.group_by.hwnd()
                    || control == c.nothing.hwnd()
                    || c.facts.iter().any(|fact| fact.label.hwnd() == control);
                Some(if control == c.drop_line.hwnd() {
                    colors.drop_line()
                } else if control == c.split.hwnd() || control == c.rule.hwnd() {
                    colors.divider()
                } else if on_page.contains(&control) {
                    colors.on_ground()
                } else if muted {
                    colors.muted_text()
                } else {
                    colors.window_background()
                })
            }
            Message::SysColorChange => {
                self.restyle(hwnd);
                hwnd.invalidate();
                None
            }
            _ => None,
        }
    }
}
