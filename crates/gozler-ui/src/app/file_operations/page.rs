//! The File operations page (DESIGN.md: File operations): a child window over
//! the whole main window. It shows the follower's newest sheet, updates its
//! controls in place, and hands what the person does to the main window. It
//! decides nothing itself: `core::file_operations::page` does.

use super::DRAG_SCROLL_MS;
use super::drives::DriveCards;
use crate::app::work::{CheckPurpose, QueueClient};
use crate::core::captions::ButtonIcon;
use crate::core::commands::{Key, Keystroke, Mark, MenuNode};
use crate::core::drives::{Card, FilesChoice, FilesMenu, Measure};
use crate::core::file_operations::failed::{Column, Lists};
use crate::core::file_operations::page::{COLUMNS, Change, Command, Line, Sheet, Tab, Value};
use crate::core::file_operations::retries::{Chosen, Tries};
use crate::core::file_operations::{
    self, Bar, DriveMetrics, Layout, LineRects, Metrics, Parts, ROW_GLYPHS, icon_index,
};
use crate::core::glyph::Glyph;
use crate::core::ids::ControlId;
use crate::core::layout::{Dip, Px, Rect, SCROLL_BAR, icon, image_button_width};
use crate::core::operations::Presentation;
use crate::core::text::{Numbers, Strings};
use crate::core::unlock::Words;
use crate::core::work::{INLINE_ITEMS, Retirement};
use crate::win::controls::{
    Button, Divider, Edit, GlyphLabel, Label, ListColumn, ListView, ProgressBar, Tooltip,
};
use crate::win::file_operations::{
    GapBar, LinkLabel, PathLabel, QUEUE_CHANGED, show_drag_cursor, show_paused,
};
use crate::win::gdi::{Font, TextMeter};
use crate::win::locale::WindowsNumbers;
use crate::win::menu::Menu;
use crate::win::notify::{self, ControlEvent, ListNotify, Notification};
use crate::win::toolbar::{Tool, Toolbar};
use crate::win::window::{self, Message, WindowProc};
use crate::win::{self, Hwnd};
use gozler_fileops::{Disk, OperationId, OrderRefused, Retry};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::LRESULT;

const WINDOW_CLASS: &str = "gozler.ui.file_operations";
const BACK: u16 = 1;

/// The timer that scrolls the queue while a dragged row is held above or
/// below it.
const DRAG_SCROLL: usize = 1;

const MOVE_UP: u16 = 1;
const MOVE_DOWN: u16 = 2;
/// The menu item of the first button; the others follow it.
const FIRST_BUTTON: u16 = 3;

/// The buttons that run files again, which stand before Clear.
const RETRIES: [(Retry, &str, Glyph); 3] = [
    (Retry::Again, "operations_page.retry", Glyph::Refresh),
    (Retry::Replace, "operations_page.replace", Glyph::CopyTo),
    (Retry::KeepBoth, "operations_page.keep_both", Glyph::TwoPage),
];

/// What the buttons of [`RETRIES`] can do with the files that `sheet` shows.
fn tries(sheet: &Sheet) -> Tries {
    (sheet.footer.as_ref()).map_or_else(Tries::default, |footer| footer.tries)
}

/// The icons of both Failed lists: a group's arrow, then what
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
    Log(String),
}

/// What a button below the files does with them.
#[derive(Clone, Copy)]
enum Press {
    Retry(Retry),
    Clear,
}

/// A bar's controls.
struct Bars {
    name: PathLabel,
    /// Lies over the bar, while its drive does not answer.
    gap: GapBar,
    bar: ProgressBar,
    moving: Cell<bool>,
    share: Label,
    amount: Label,
}

impl Bars {
    fn create(page: Hwnd) -> windows::core::Result<Bars> {
        Ok(Bars {
            name: PathLabel::create(page, 0)?,
            gap: GapBar::create(page)?,
            bar: ProgressBar::create(page, 0)?,
            moving: Cell::new(false),
            share: Label::create_right_line(page, 0)?,
            amount: Label::create_right_line(page, 0)?,
        })
    }

    fn hwnds(&self) -> [Hwnd; 4] {
        [
            self.name.hwnd(),
            self.bar.hwnd(),
            self.share.hwnd(),
            self.amount.hwnd(),
        ]
    }

    fn show(&self, line: &Line) {
        self.name.hwnd().set_text(&line.name);
        self.share.hwnd().set_text(&line.share);
        self.amount.hwnd().set_text(&line.amount);
        match line.bar {
            Bar::Measured(measure) => {
                self.moving.set(false);
                self.bar.set_measured(measure.done, measure.total);
            }
            Bar::Moving => {
                // The yellow piece covers a bar without a total, so nothing
                // moves under it.
                let runs = !line.paused && line.gap.is_none();
                if self.moving.replace(runs) != runs {
                    self.bar.set_moving(runs);
                }
            }
        }
        show_paused(self.bar, line.paused);
    }

    fn place(&self, rects: LineRects) -> [(Hwnd, Rect); 4] {
        let [name, bar, share, amount] = self.hwnds();
        [
            (name, rects.name),
            (bar, rects.bar),
            (share, rects.share),
            (amount, rects.amount),
        ]
    }
}

struct FactRow {
    label: Label,
    value: PathLabel,
    parts: [Label; 3],
}

struct Controls {
    /// Made first, so they lie over the lists.
    drop_line: Divider,
    nothing: Label,
    back: Toolbar,
    title: Label,
    counts: Label,
    drives: DriveCards,
    whole: Bars,
    warning_icon: GlyphLabel,
    warning: Label,
    link: LinkLabel,
    divider: Divider,
    activity: PathLabel,
    speed: Label,
    operation: Bars,
    file: Bars,
    tabs: Toolbar,
    find: Edit,
    queue: ListView,
    groups: ListView,
    files: ListView,
    facts: [Vec<FactRow>; 2],
    /// In the order of [`Sheet::buttons`].
    buttons: [Button; 7],
    footer: [PathLabel; 2],
    /// In the order of [`RETRIES`], then Clear.
    actions: [Button; 4],
    tips: Tooltip,
}

pub(super) struct Fonts {
    pub(super) ui: Font,
    pub(super) strong: Font,
    title: Font,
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
    fn on_failed(self) -> bool {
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
    /// Stands in place of the counts while a press takes long, because the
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
        window::register_class::<Page>(WINDOW_CLASS, crate::core::ids::IconId::Gozler.id())?;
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
        let fact = || -> windows::core::Result<FactRow> {
            Ok(FactRow {
                label: line()?,
                value: path()?,
                parts: [right()?, right()?, line()?],
            })
        };
        let facts = || {
            (0..4)
                .map(|_| fact())
                .collect::<windows::core::Result<Vec<_>>>()
        };
        // The order of creation is the order of Tab.
        let drop_line = Divider::create(hwnd)?;
        let nothing = Label::create_centred(hwnd, 0)?;
        let back = [Tool::Icon {
            id: BACK,
            glyph: Glyph::Back,
        }];
        let back = Toolbar::create(hwnd, ControlId::OperationsPageBack.id(), &back)?;
        let whole = Bars::create(hwnd)?;
        let link = LinkLabel::create(hwnd, ControlId::OperationsPageBlocked.id())?;
        let activity = path()?;
        let operation = Bars::create(hwnd)?;
        let file = Bars::create(hwnd)?;
        let tabs = Toolbar::create_tabs(hwnd, ControlId::OperationsPageTabs.id())?;
        let find = Edit::create(hwnd, ControlId::OperationsPageFind.id())?;
        let queue = ListView::create(hwnd, ControlId::OperationsPageQueue.id())?;
        let groups = ListView::create(hwnd, ControlId::OperationsPageGroups.id())?;
        let files = ListView::create(hwnd, ControlId::OperationsPageFiles.id())?;
        let facts = [facts()?, facts()?];
        let buttons = [
            button(ControlId::OperationsPageCancelAll)?,
            button(ControlId::OperationsPagePause)?,
            button(ControlId::OperationsPageRunFirst)?,
            button(ControlId::OperationsPageEdit)?,
            button(ControlId::OperationsPageCancel)?,
            button(ControlId::OperationsPageRetry)?,
            button(ControlId::OperationsPageClear)?,
        ];
        let footer = [path()?, path()?];
        let actions = [
            button(ControlId::OperationsPageRetryFiles)?,
            button(ControlId::OperationsPageReplace)?,
            button(ControlId::OperationsPageKeepBoth)?,
            button(ControlId::OperationsPageClearFiles)?,
        ];
        let mut tipped = vec![activity.hwnd(), file.name.hwnd(), whole.name.hwnd()];
        tipped.extend(facts.iter().flatten().map(|fact| fact.value.hwnd()));
        tipped.extend(buttons.map(Button::hwnd));
        tipped.extend(actions.map(Button::hwnd));
        tipped.push(footer[1].hwnd());
        let tips = Tooltip::create(hwnd, &tipped)?;
        let controls = Controls {
            drop_line,
            nothing,
            back,
            title: line()?,
            counts: line()?,
            drives: DriveCards::create(hwnd, self.queue.engine())?,
            whole,
            warning_icon: GlyphLabel::create(hwnd, 0)?,
            warning: line()?,
            link,
            divider: Divider::create(hwnd)?,
            activity,
            speed: right()?,
            operation,
            file,
            tabs,
            find,
            queue,
            groups,
            files,
            facts,
            buttons,
            footer,
            actions,
            tips,
        };
        controls.drop_line.hwnd().set_visible(false);
        for list in [controls.queue, controls.groups, controls.files] {
            list.show_info_tips();
        }
        for index in 0..COLUMNS.len() {
            controls.queue.insert_column(index, &column(index > 3));
        }
        for index in 0..2 {
            controls.groups.insert_column(index, &column(index > 0));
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
        let c = self.controls();
        let mut plain = vec![c.nothing.hwnd(), c.back.hwnd(), c.counts.hwnd()];
        plain.extend([c.warning.hwnd(), c.link.hwnd(), c.speed.hwnd()]);
        plain.extend([c.tabs.hwnd(), c.find.hwnd(), c.queue.hwnd()]);
        plain.extend([c.groups.hwnd(), c.files.hwnd()]);
        plain.extend(c.actions.map(Button::hwnd));
        plain.extend(c.footer.map(PathLabel::hwnd));
        plain.extend(c.buttons.map(Button::hwnd));
        for bars in [&c.whole, &c.operation, &c.file] {
            plain.extend(bars.hwnds());
        }
        for fact in c.facts.iter().flatten() {
            plain.extend([fact.label.hwnd(), fact.value.hwnd()]);
            plain.extend(fact.parts.map(Label::hwnd));
        }
        for control in plain {
            control.set_font(&ui);
        }
        let first = c.facts[0][0].value.hwnd();
        for control in [
            c.activity.hwnd(),
            c.whole.name.hwnd(),
            c.whole.share.hwnd(),
            first,
        ] {
            control.set_font(&strong);
        }
        c.title.hwnd().set_font(&title);
        c.drives.clear_arrows();
        // The controls hold the old fonts until they get the new ones.
        self.fonts.replace(Some(Fonts { ui, strong, title }));
        let metrics = self.metrics(hwnd);
        c.back.show_images(Dip(28).to_px(hwnd.dpi()));
        c.tabs
            .show_images(crate::core::layout::box_height(metrics.font, metrics.dpi));
        c.queue.set_glyphs(&ROW_GLYPHS);
        c.groups.set_glyphs(&FAILED_GLYPHS);
        c.files.set_glyphs(&FAILED_GLYPHS);
        (c.warning_icon).show_glyph(Glyph::Warning, icon::TEXT_HEIGHT.to_px(hwnd.dpi()));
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

    /// After the DPI, the colours or Show icons changed.
    pub(super) fn restyle(&self, hwnd: Hwnd) {
        self.apply_fonts(hwnd);
        self.layout(hwnd);
    }

    fn apply_strings(&self) {
        let strings = self.strings.borrow();
        let c = self.controls();
        c.title
            .hwnd()
            .set_text(strings.text("file_operations.title"));
        c.back.set_text(BACK, strings.text("operations_page.back"));
        c.find.set_cue(strings.text("operations_page.find"));
        let captions = RETRIES.map(|(_, caption, _)| caption);
        for (button, caption) in
            (c.actions.iter()).zip(captions.into_iter().chain(["button.clear"]))
        {
            button.hwnd().set_text(strings.text(caption));
        }
        let [.., clear] = c.actions;
        (c.tips).set(
            clear.hwnd(),
            strings.text("operations_page.clear_files_tip"),
        );
        for (index, key) in COLUMNS.into_iter().enumerate() {
            c.queue.set_header(index, strings.text(key));
        }
        c.groups
            .set_header(1, strings.text("operations_page.files"));
        for (index, column) in self.columns.borrow().iter().enumerate() {
            c.files.set_header(index, strings.text(column.header()));
        }
    }

    /// Words the page in the language of `strings`; the operations' own texts
    /// follow with the next sheet.
    pub(super) fn set_strings(&self, strings: Strings) {
        self.strings.replace(strings);
        self.metrics.set(None);
        self.apply_strings();
        if let Some(hwnd) = self.hwnd.get() {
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

    fn metrics(&self, hwnd: Hwnd) -> Metrics {
        if let Some(metrics) = self.metrics.get() {
            return metrics;
        }
        let dpi = hwnd.dpi();
        let px = |dip| Dip(dip).to_px(dpi);
        let fonts = self.fonts.borrow();
        let Some(fonts) = fonts.as_ref() else {
            return Metrics {
                dpi,
                font: px(15),
                title_font: px(20),
                title: px(110),
                share: px(32),
                size: px(60),
                amount: px(125),
                labels: [px(70), px(80)],
                button: px(100),
                drive: DriveMetrics {
                    name: px(36),
                    number: px(44),
                    unit: px(28),
                    badge: px(32),
                },
            };
        };
        let strings = self.strings.borrow();
        let ui = TextMeter::new(&fonts.ui);
        let strong = TextMeter::new(&fonts.strong);
        let title = TextMeter::new(&fonts.title);
        let widest = |keys: &[&str]| {
            (keys.iter().map(|key| ui.width(strings.text(key))))
                .max()
                .unwrap_or_default()
        };
        let labels = [
            widest(&[
                "operations_page.selected",
                "operations_page.is_running",
                "file_operations.from",
                "file_operations.to",
                "operations_page.waits",
                "operations_page.not_done",
            ]),
            widest(&["operations_page.existing", "operations_page.done"]),
        ];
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
            "button.clear",
        ]);
        let size = ui.width("888.8 MB");
        let units = Measure::ALL.map(|measure| ui.width(measure.unit(&strings)));
        let drive = DriveMetrics {
            name: strong.width("SSD 8").max(strong.width("HDD 8")),
            number: ui.width(&self.numbers.borrow().integer(888_888)),
            unit: units[0].max(units[1]),
            badge: if win::gdi::icons_shown() {
                px(icon::LARGE.0)
            } else {
                Px(0)
            },
        };
        let metrics = Metrics {
            dpi,
            font: ui.height(),
            title_font: title.height(),
            title: title.width(strings.text("file_operations.title")),
            share: strong.width(&strings.format("file_operations.percent", &["100"])),
            size,
            amount: ui
                .width(&strings.format("file_operations.bytes_of", &["888.8 MB", "888.8 MB"])),
            labels,
            button: image_button_width(captions, dpi),
            drive,
        };
        self.metrics.set(Some(metrics));
        metrics
    }

    fn layout(&self, hwnd: Hwnd) {
        let Some(shown) = self.shown.borrow().clone() else {
            return;
        };
        let Some(sheet) = &shown.page else {
            return;
        };
        let c = self.controls();
        let metrics = self.metrics(hwnd);
        let progress = sheet.progress.as_ref();
        let silent = progress.and_then(|progress| progress.silent.as_ref());
        let width = |text: &str| {
            let fonts = self.fonts.borrow();
            fonts
                .as_ref()
                .map_or(Px(0), |fonts| TextMeter::new(&fonts.ui).width(text))
        };
        // In steps, so a speed that changes moves nothing at each update.
        let step = Dip(24).to_px(metrics.dpi).0.max(1);
        let speed = width(progress.map_or("", |progress| progress.speed.as_str()));
        let on_queue = sheet.tab == Tab::Queue;
        let l = Layout::compute(
            hwnd.client_size(),
            &metrics,
            Parts {
                tab: sheet.tab,
                drives: c.drives.count(),
                progress: progress.is_some(),
                whole: progress.is_some_and(|progress| progress.whole.is_some()),
                link: silent.map_or(Px(0), |silent| width(&silent.amount)),
                speed: Px((speed.0 + step - 1) / step * step),
            },
        );
        let glyph = icon::TEXT_HEIGHT.to_px(metrics.dpi);
        let after = if silent.is_some() && win::gdi::icons_shown() {
            glyph + icon::GAP.to_px(metrics.dpi)
        } else {
            Px(0)
        };
        let warning_icon = Rect {
            width: glyph,
            ..l.warning
        };
        let warning = Rect {
            x: l.warning.x + after,
            width: (l.warning.width - after).max(Px(0)),
            ..l.warning
        };
        let list = if on_queue { l.queue } else { l.files };
        let header = c.files.header().client_size().height;
        let nothing = Rect {
            y: list.y + header + header,
            height: (list.height - header - header).max(Px(0)),
            ..list
        };
        let mut moves = vec![
            (c.back.hwnd(), l.back),
            (c.title.hwnd(), l.title),
            (c.counts.hwnd(), l.counts),
            (c.warning_icon.hwnd(), warning_icon),
            (c.warning.hwnd(), warning),
            (c.link.hwnd(), l.link),
            (c.divider.hwnd(), l.divider),
            (c.activity.hwnd(), l.activity),
            (c.speed.hwnd(), l.speed),
            (c.tabs.hwnd(), l.tabs),
            (c.nothing.hwnd(), nothing),
        ];
        moves.extend(c.whole.place(l.whole));
        moves.extend(c.operation.place(l.operation));
        moves.extend(c.file.place(l.file));
        if on_queue {
            moves.push((c.queue.hwnd(), l.queue));
            moves.extend(c.buttons.map(Button::hwnd).into_iter().zip(l.buttons));
        } else {
            moves.extend([
                (c.find.hwnd(), l.find),
                (c.groups.hwnd(), l.groups),
                (c.files.hwnd(), l.files),
            ]);
            moves.extend(c.actions.map(Button::hwnd).into_iter().zip(l.actions));
            moves.extend(c.footer.map(PathLabel::hwnd).into_iter().zip(l.footer));
        }
        let has_whole = progress.is_some_and(|progress| progress.whole.is_some());
        let has_file = progress.is_some_and(|progress| progress.file.is_some());
        let mut shows = vec![
            (c.divider.hwnd(), has_whole),
            (c.warning_icon.hwnd(), silent.is_some() && after > Px(0)),
            (c.warning.hwnd(), silent.is_some()),
            (c.link.hwnd(), silent.is_some()),
            (c.activity.hwnd(), progress.is_some()),
            (c.speed.hwnd(), progress.is_some()),
            (c.queue.hwnd(), on_queue),
            (c.nothing.hwnd(), !self.nothing(sheet).is_empty()),
        ];
        shows.extend(c.whole.hwnds().map(|hwnd| (hwnd, has_whole)));
        shows.extend((c.operation.hwnds()).map(|hwnd| (hwnd, progress.is_some())));
        shows.extend(c.file.hwnds().map(|hwnd| (hwnd, has_file)));
        shows.extend(c.buttons.map(|button| (button.hwnd(), on_queue)));
        for hwnd in [c.find.hwnd(), c.groups.hwnd(), c.files.hwnd()] {
            shows.push((hwnd, !on_queue));
        }
        shows.extend(c.actions.map(|button| (button.hwnd(), !on_queue)));
        shows.extend(c.footer.map(|line| (line.hwnd(), !on_queue)));
        for (controls, (rects, facts)) in c.facts.iter().zip(l.facts.iter().zip(&sheet.facts)) {
            for (row, (rect, fact)) in controls.iter().zip(rects.iter().zip(facts)) {
                let fact = fact
                    .as_ref()
                    .filter(|_| on_queue && rect.label.width > Px(0));
                let parts = matches!(fact.map(|fact| &fact.value), Some(Value::Parts(_)));
                moves.extend([
                    (row.label.hwnd(), rect.label),
                    (row.value.hwnd(), rect.value),
                ]);
                moves.extend(row.parts.map(Label::hwnd).into_iter().zip(rect.parts));
                shows.push((row.label.hwnd(), fact.is_some()));
                shows.push((row.value.hwnd(), fact.is_some() && !parts));
                shows.extend(row.parts.map(|part| (part.hwnd(), parts)));
            }
        }
        let old = self.layout.replace(l);
        if old == l {
            moves.clear();
        }
        // Windows takes the focus from a control that it hides.
        let focused = Hwnd::focused().filter(|focused| {
            shows
                .iter()
                .any(|(control, visible)| control == focused && !visible)
        });
        win::place_children(&moves, &shows);
        self.show_cards();
        for (bars, line, rect) in [
            (&c.whole, progress.and_then(|p| p.whole.as_ref()), l.whole),
            (&c.operation, progress.map(|p| &p.operation), l.operation),
            (&c.file, progress.and_then(|p| p.file.as_ref()), l.file),
        ] {
            bars.gap
                .show(line.map(|_| rect.bar), line.and_then(|line| line.gap));
        }
        let texts: Vec<String> = sheet.tabs.to_vec();
        c.tabs.set_tabs(&texts, tab_index(self.tab()), l.tab);
        if old.queue.width != l.queue.width && on_queue {
            c.queue
                .set_column_widths(l.queue_columns(&metrics).into_iter().enumerate());
        }
        if !on_queue && (old.files.width != l.files.width || old.groups.width != l.groups.width) {
            self.size_files();
        }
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
        if let (Some(hwnd), Some(fonts)) = (self.hwnd.get(), fonts.as_ref()) {
            let (row, metrics) = (self.layout.get().drives, self.metrics(hwnd));
            self.with_words(|words| self.controls().drives.show(row, &metrics, fonts, words));
        }
    }

    fn nothing(&self, sheet: &Sheet) -> String {
        if sheet.tab == Tab::Queue && sheet.rows.is_empty() {
            return self
                .strings
                .borrow()
                .text("file_operations.queue_empty")
                .to_owned();
        }
        sheet.nothing.clone()
    }

    /// Gives the columns of both Failed lists their widths.
    fn size_files(&self) {
        let c = self.controls();
        let (Some(hwnd), l) = (self.hwnd.get(), self.layout.get()) else {
            return;
        };
        let bar = SCROLL_BAR.to_px(hwnd.dpi());
        let count = Dip(56).to_px(hwnd.dpi());
        let label = (l.groups.width - count - bar).max(Px(0));
        c.groups.set_column_widths([(0, label), (1, count)]);
        let size = Dip(76).to_px(hwnd.dpi());
        let part = |column: &Column| match column {
            Column::Name | Column::Folder => 12,
            Column::Reason => 9,
            Column::Operation => 13,
            Column::Size => 0,
        };
        let columns = self.columns.borrow();
        let all: i32 = columns.iter().map(part).sum();
        let rest = (l.files.width - size - bar).max(Px(0));
        let widths: Vec<_> = (columns.iter())
            .map(|column| match column {
                Column::Size => size,
                _ => Px(rest.0 * part(column) / all.max(1)),
            })
            .collect();
        c.files.set_column_widths(widths.into_iter().enumerate());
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

        self.show_counts();
        if let Some(progress) = &sheet.progress {
            c.activity.hwnd().set_text(&progress.activity);
            c.speed.hwnd().set_text(&progress.speed);
            c.operation.show(&progress.operation);
            for (bars, line) in [(&c.whole, &progress.whole), (&c.file, &progress.file)] {
                if let Some(line) = line {
                    bars.show(line);
                }
            }
            let prior = before.and_then(|before| before.progress.as_ref());
            let tip = |line: &Option<Line>| line.as_ref().map(|line| line.tip.clone());
            if prior.is_none_or(|prior| prior.activity != progress.activity) {
                c.tips.set(c.activity.hwnd(), &progress.activity);
            }
            if prior.is_none_or(|prior| tip(&prior.file) != tip(&progress.file)) {
                (c.tips).set(c.file.name.hwnd(), &tip(&progress.file).unwrap_or_default());
            }
            if let Some(silent) = &progress.silent {
                c.warning.hwnd().set_text(&silent.warning);
                c.link.set_text(&silent.amount);
            }
        }
        // The sheet lacks what the person did since it was asked for.
        let unsent = self.unsent.get();
        let is_change = |action: &PageAction| matches!(action, PageAction::Change(_));
        let is_behind = !current
            || unsent.queue
            || unsent.on_failed()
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
        }
        self.show_facts(sheet, before);
        self.show_buttons(sheet, before);
        c.nothing.hwnd().set_text(&self.nothing(sheet));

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
            let place = focused_row
                .or_else(|| wanted.iter().next().copied())
                .and_then(|id| sheet.rows.position(id));
            c.queue.focus_in_place(place.map(|row| row as u64));
        }
        if let Some(row) = self.moved.take().and_then(|id| sheet.rows.position(id)) {
            c.queue.ensure_visible(row as u64);
        }
        // The person's rows name files of the lists that show. A turned tab
        // has other lists, and their own selection.
        let keeps = ahead.on_failed()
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
        if !is_behind && self.attends.take() && sheet.tab == Tab::Reasons {
            let retry = c.actions[0].hwnd();
            if retry.is_enabled() {
                retry.focus();
            }
        }
        if !is_behind
            && let Some(press) = self.pressed.take()
            && sheet.tab != Tab::Queue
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
            self.show_counts();
        }
    }

    fn show_counts(&self) {
        let waiting = self.waiting.borrow().clone();
        if let Some(text) = waiting.or_else(|| self.with_sheet(|sheet| sheet.counts.clone())) {
            self.controls().counts.hwnd().set_text(&text);
        }
    }

    fn show_facts(&self, sheet: &Sheet, before: Option<&Sheet>) {
        let c = self.controls();
        for side in 0..2 {
            for (at, row) in c.facts[side].iter().enumerate() {
                let fact = sheet.facts[side][at].as_ref();
                if before.is_some_and(|before| before.facts[side][at].as_ref() == fact) {
                    continue;
                }
                let Some(fact) = fact else {
                    c.tips.set(row.value.hwnd(), "");
                    continue;
                };
                row.label.hwnd().set_text(&fact.label);
                match &fact.value {
                    Value::Text(text) => {
                        row.value.hwnd().set_text(text);
                        c.tips.set(row.value.hwnd(), text);
                    }
                    Value::Parts(parts) => {
                        for (label, text) in row.parts.iter().zip(parts) {
                            label.hwnd().set_text(text);
                        }
                    }
                }
            }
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
            c.tips.set(button.hwnd(), &says.tip);
            if old.is_none_or(|old| old.icon != says.icon) {
                button.set_icon(Some(says.icon));
            }
            if !says.enabled && Hwnd::focused() == Some(button.hwnd()) {
                c.queue.hwnd().focus();
            }
            button.hwnd().set_enabled(says.enabled);
        }
        if let Some(footer) = &sheet.footer {
            c.footer[0].hwnd().set_text(&footer.summary);
            c.footer[1].hwnd().set_text(&footer.operations);
            let old = before.and_then(|before| before.footer.as_ref());
            if old.is_none_or(|old| old.tip != footer.tip) {
                c.tips
                    .set(c.footer[1].hwnd(), &footer.tip.replace('\n', "\r\n"));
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
            for (button, (how, ..)) in c.actions.iter().zip(RETRIES) {
                let tip = self.with_words(|words| tries.tip(words, how));
                c.tips.set(button.hwnd(), &tip);
            }
        }
        let retries = RETRIES.map(|(how, ..)| tries.can(how) > 0);
        for (button, enabled) in
            (c.actions.iter()).zip(retries.into_iter().chain([tries.free() > 0]))
        {
            if !enabled && Hwnd::focused() == Some(button.hwnd()) {
                c.groups.hwnd().focus();
            }
            button.hwnd().set_enabled(enabled);
        }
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
        let header = match sheet.tab {
            Tab::Folders => "operations_page.folder",
            _ => "file_operations.column_reason",
        };
        c.groups.set_header(0, self.strings.borrow().text(header));
        c.groups.set_count(lists.groups.len() as u64);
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
        self.show_columns(lists);
        c.files.deselect_all();
        c.files.set_count(lists.count() as u64);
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
        let columns = lists.columns(self.is_narrow());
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
            self.size_files();
        }
        let sorted = lists.sort().and_then(|sort| {
            let at = columns
                .iter()
                .position(|one| *one == Column::ALL[sort.column])?;
            Some((at, !sort.descending))
        });
        c.files.show_sort(columns.len(), sorted);
    }

    fn is_narrow(&self) -> bool {
        self.hwnd
            .get()
            .is_some_and(|hwnd| Layout::is_narrow(hwnd.client_size(), hwnd.dpi()))
    }

    /// The list that the tab is about, which takes the keyboard first.
    pub(super) fn home(&self) -> Hwnd {
        let c = self.controls();
        let on_queue = self.with_sheet(|sheet| sheet.tab == Tab::Queue);
        let list = if on_queue == Some(false) {
            c.groups
        } else {
            c.queue
        };
        list.hwnd()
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

    /// Whether the person chose other files than the list shows: another
    /// group, another tab or another text to find.
    fn is_turning(&self) -> bool {
        let find = self.controls().find.text();
        self.ahead.get().groups
            || self.turned.get().is_some()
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
        let files = self.lists().map_or_else(Vec::new, |lists| {
            lists.operations(&selected_rows(self.controls().files))
        });
        self.controls().find.hwnd().set_text("");
        self.change(Change::Tab { tab, files });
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
                let tabs = [Tab::Queue, Tab::Reasons, Tab::Folders];
                let shown = tab_index(self.tab());
                self.turn(tabs[(shown + if key.shift { 2 } else { 1 }) % 3]);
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
            let tries = self.with_sheet(tries).unwrap_or_default();
            for (id, (how, caption, glyph)) in (FIRST_BUTTON..).zip(RETRIES) {
                let glyph = tries.icon(how, glyph).glyph();
                items.push(item(id, self.strings.borrow().text(caption), Some(glyph)));
            }
            items.push(MenuNode::Separator);
            let clear = FIRST_BUTTON + RETRIES.len() as u16;
            let caption = self.strings.borrow().text("button.clear").to_owned();
            items.push(item(clear, &caption, Some(Glyph::EraseTool)));
            let states: Vec<_> = (FIRST_BUTTON..)
                .zip(&c.actions)
                .map(|(id, button)| (id, button.hwnd().is_enabled(), false))
                .collect();
            if let Some(id) = Menu::track_popup(hwnd, &items, point, &states, None) {
                match RETRIES.get(usize::from(id.saturating_sub(FIRST_BUTTON))) {
                    Some((how, ..)) => self.press(Press::Retry(*how)),
                    None => self.press(Press::Clear),
                }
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
        // The menu runs its own message loop, so nothing is borrowed here.
        let chosen = Menu::track_popup_live(hwnd, &items, point, &states, None, |menu| {
            self.order_menu.set(only.zip(menu));
        });
        // The queue went on meanwhile and can have cleared the selection, so
        // the choice acts on the rows that the menu was opened on.
        match chosen {
            Some(MOVE_UP) => self.step(only, true),
            Some(MOVE_DOWN) => self.step(only, false),
            Some(id) => {
                let at = usize::from(id - FIRST_BUTTON) + 1;
                if let Some(button) = buttons.get(at) {
                    self.run_on(button.command, &selected);
                }
            }
            None => {}
        }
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
        } else if let Some(tab) = c.tabs.clicked(event) {
            self.turn(match tab {
                1 => Tab::Queue,
                2 => Tab::Reasons,
                _ => Tab::Folders,
            });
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

    fn on_notify(&self, hwnd: Hwnd, mut notification: Notification) -> Option<LRESULT> {
        let c = self.controls.get()?;
        if c.link.clicked(&notification) {
            let silent = self.with_sheet(|sheet| {
                Some(sheet.progress.as_ref()?.silent.as_ref()?.operations.clone())
            });
            if let Some(blocked) = silent.flatten() {
                self.turned.set(Some(Tab::Queue));
                self.change(Change::Tab {
                    tab: Tab::Queue,
                    files: Vec::new(),
                });
                self.change(Change::Select(blocked));
            }
            return Some(LRESULT(0));
        }
        if let Some(request) = c.back.tip_request(&notification) {
            request.set(self.strings.borrow().text("operations_page.back"));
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
            ListNotify::SelectionChanged(_) if !self.applying.get() => {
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
        } else if let Some(lists) = self.lists() {
            if list.hwnd() == c.files.hwnd() {
                image = lists.glyph(row).and_then(glyph_at);
                let column = self.columns.borrow().get(info.column()).copied();
                if info.wants_text() {
                    text = column
                        .map(|column| self.with_words(|words| lists.cell(words, row, column)));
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
                let [name, from, to, status, ..] = &row.cells;
                let says = [name, from, to, status].into_iter().chain(&row.stuck);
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

fn tab_index(tab: Tab) -> usize {
    match tab {
        Tab::Queue => 0,
        Tab::Reasons => 1,
        Tab::Folders => 2,
    }
}

/// A column whose header and width come later.
fn column(right_aligned: bool) -> ListColumn<'static> {
    ListColumn {
        header: "",
        width: Px(80),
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
                    // A wider window has room for the Operation column.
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
                let muted = control == c.file.name.hwnd()
                    || control == c.footer[1].hwnd()
                    || c.facts
                        .iter()
                        .flatten()
                        .any(|fact| fact.label.hwnd() == control);
                Some(if control == c.drop_line.hwnd() {
                    colors.drop_line()
                } else if control == c.divider.hwnd() {
                    colors.divider()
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
