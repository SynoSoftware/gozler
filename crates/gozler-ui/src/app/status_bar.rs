//! The status bar (DESIGN.md: Status bar): what the view holds on the
//! left, jobs and index builds in the middle, and the
//! service on the right. The main window and the Settings dialog each have
//! one; Settings shows only its changes and its own work. It owns the native
//! job controls and, in the main window, the transfer summary, memory group
//! and Show inspector. The core supplies the captions and layout; Windows
//! draws every control.

mod indexing;
mod work;

use self::indexing::Indexing;
use self::work::Work;
use crate::core::captions::{
    IndexingCaption, JobCaption, JobProgress, MEMORY_FIGURES, MemoryCaptions, ValuePart,
};
use crate::core::glyph::Glyph;
use crate::core::ids::ControlId;
use crate::core::layout::{
    COMPACT_GAP, Dip, JOB_TEXT_MIN_WIDTH, Px, Rect, RightWidth, StatusLayout, TRANSFER_MIN_WIDTH,
    TextForm,
};
use crate::core::status_bar::Held;
use crate::core::status_transfer::{Caption, Click, Warning};
use crate::win::controls::{self, Label, Tooltip};
use crate::win::gdi::{Font, TextMeter, severity_color};
use crate::win::notify::{ControlEvent, Notification, PartPress};
use crate::win::status_transfer::{Transfer, WARNINGS, WarningEntry};
use crate::win::toolbar::{Tool, Toolbar};
use crate::win::{self, Hwnd};
use gozler_core::alarm::Severity;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

const VIEW_GROUP: usize = 0;
const JOB_GROUP: usize = 1;
/// The right group's first part, where a click on a newer release runs
/// Update. In the main window, the right group's other parts follow it,
/// then the memory figures' parts while they show.
const RIGHT_GROUP: usize = 2;
/// The tooltip areas of the main window's status bar: the memory figures,
/// in their order, then the files total.
const MEMORY: usize = 0;
const FILES_TOTAL: usize = MEMORY + MEMORY_FIGURES;
const ACTIVITY_TEXT: usize = FILES_TOTAL + 1;
const VIEW_TEXT: usize = ACTIVITY_TEXT + 1;
const TRANSFER: usize = VIEW_TEXT + 1;
/// The first of the warnings.
const WARNING: usize = TRANSFER + 1;
const TIP_AREAS: usize = WARNING + WARNINGS;

#[derive(Clone, Copy)]
pub(super) enum Slot {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkId {
    Job(crate::core::model::Job),
    Waiting,
}

pub(super) enum Entry<'a> {
    Text(&'a str),
    Indexing(&'a IndexingCaption),
    Work(WorkId, &'a JobCaption),
    Transfer(QueueCaptions<'a>),
    Values {
        parts: &'a [ValuePart],
        memory: Option<&'a MemoryCaptions>,
    },
}

/// What the bar says of the file operations.
#[derive(Clone, Copy, Default)]
pub(super) struct QueueCaptions<'a> {
    pub(super) transfer: Option<&'a Caption>,
    pub(super) warnings: &'a [Warning],
}

impl QueueCaptions<'_> {
    fn entries(self) -> usize {
        usize::from(self.transfer.is_some()) + usize::from(!self.warnings.is_empty())
    }
}

pub(super) struct StatusBar {
    bar: controls::StatusBar,
    view: Label,
    work: Vec<(WorkId, Work)>,
    indexing: RefCell<Vec<Indexing>>,
    /// The main window's Show inspector, a toolbar of its one icon.
    show_details: Option<Toolbar>,
    /// The tooltips of the main window's memory figures and files total.
    part_tips: Option<Tooltip>,
    transfer: Option<Transfer>,
    warning: Option<WarningEntry>,
    /// The width that the left group holds, so "Searching…" between two
    /// counts moves nothing after it.
    view_held: Cell<Held>,
    /// The width that the warnings hold, and where each stands while it shows.
    warning_held: Cell<Held>,
    warning_places: RefCell<Vec<Rect>>,
    split: Cell<Option<Px>>,
    work_width: Cell<Px>,
}

impl StatusBar {
    /// Creates the main window's status bar at the bottom of `parent`, with
    /// the memory group and Show inspector.
    pub(super) fn for_window(parent: Hwnd) -> windows::core::Result<StatusBar> {
        let mut status = StatusBar::create(parent)?;
        status.transfer = Some(Transfer::create(status.bar.hwnd())?);
        status.warning = Some(WarningEntry::create(status.bar.hwnd())?);
        let id = ControlId::StatusShowDetails.id();
        let show = Toolbar::create(
            status.bar.hwnd(),
            id,
            &[Tool::Icon {
                id,
                glyph: Glyph::ChevronUp,
            }],
        )?;
        show.hwnd().set_visible(false);
        status.show_details = Some(show);
        Ok(status)
    }

    /// Creates a dialog's status bar at the bottom of `dialog`.
    pub(super) fn for_dialog(dialog: Hwnd) -> windows::core::Result<StatusBar> {
        StatusBar::create(dialog)
    }

    fn create(parent: Hwnd) -> windows::core::Result<StatusBar> {
        let bar = controls::StatusBar::create(parent, ControlId::Status.id())?;
        let status = StatusBar {
            bar,
            view: Label::create_heading(bar.hwnd(), ControlId::StatusView.id())?,
            work: [
                WorkId::Job(crate::core::model::Job::Export),
                WorkId::Job(crate::core::model::Job::Fix),
                WorkId::Job(crate::core::model::Job::Operation),
                WorkId::Waiting,
            ]
            .into_iter()
            .map(|id| Work::create(bar.hwnd()).map(|work| (id, work)))
            .collect::<windows::core::Result<_>>()?,
            indexing: RefCell::new(Vec::new()),
            show_details: None,
            part_tips: Some(Tooltip::create_areas(bar.hwnd(), TIP_AREAS)?),
            transfer: None,
            warning: None,
            view_held: Cell::new(Held::default()),
            warning_held: Cell::new(Held::default()),
            warning_places: RefCell::default(),
            split: Cell::new(None),
            work_width: Cell::new(Px(0)),
        };
        Ok(status)
    }

    /// Show inspector, whose tooltip the main window gives.
    pub(super) fn show_details(&self) -> Option<Toolbar> {
        self.show_details
    }

    /// Clear after the warning of failed items, a toolbar as Show inspector
    /// is.
    pub(super) fn clear(&self) -> Option<Toolbar> {
        self.warning.map(WarningEntry::clear)
    }

    /// Gives Show inspector the name that screen readers say.
    pub(super) fn set_show_details_caption(&self, caption: &str) {
        if let Some(show) = self.show_details {
            show.set_text(ControlId::StatusShowDetails.id(), caption);
        }
    }

    /// The controls that show text in their parent's font.
    pub(super) fn text_controls(&self) -> Vec<Hwnd> {
        [self.bar.hwnd(), self.view.hwnd()]
            .into_iter()
            .chain(self.work.iter().flat_map(|(_, work)| work.text_controls()))
            .chain(
                self.indexing
                    .borrow()
                    .iter()
                    .flat_map(Indexing::text_controls),
            )
            .chain(self.transfer.into_iter().flat_map(Transfer::text_controls))
            .chain((self.warning.into_iter()).flat_map(WarningEntry::text_controls))
            .collect()
    }

    pub(super) fn set_progress_captions(&self, captions: &[String; 2]) {
        for (_, work) in &self.work {
            work.set_progress_caption(&captions[1]);
        }
    }

    pub(super) fn set_cancel_caption(&self, caption: &str) {
        for (_, work) in &self.work {
            work.set_cancel_caption(caption);
        }
    }

    /// Gives Cancel its icon, again when icons are shown or hidden.
    pub(super) fn show_cancel_icon(&self) {
        for (_, work) in &self.work {
            work.show_cancel_icon();
        }
    }

    /// Fits the status bar to its parent's new size, with a drawing area
    /// at least `min_height` tall, and returns its height.
    pub(super) fn fit(&self, min_height: Px) -> Px {
        self.bar.set_min_height(min_height);
        self.bar.fit()
    }

    pub(super) fn set_visible(&self, visible: bool) {
        self.bar.hwnd().set_visible(visible);
    }

    pub(super) fn contains(&self, control: Hwnd) -> bool {
        self.bar.hwnd().is_parent_of(control)
    }

    /// Places a dialog's groups and controls.
    pub(super) fn place(&self, layout: &StatusLayout) {
        self.bar.set_parts(&[layout.middle.x]);
        self.place_controls(layout);
    }

    /// Places the main window's groups and controls, and shows Show inspector
    /// while `layout` has a place for it, `right` in the right group and
    /// `memory` in the memory figures' parts.
    pub(super) fn place_in_window(
        &self,
        layout: &StatusLayout,
        right: &[ValuePart],
        memory: Option<&MemoryCaptions>,
    ) {
        self.show_window_end(layout, right, memory);
    }

    fn place_controls(&self, layout: &StatusLayout) {
        let inset = self.content_inset();
        let view = Rect {
            x: inset,
            y: layout.middle.y,
            width: (layout.groups[0] - inset - inset).max(Px(0)),
            height: layout.middle.height,
        };
        win::move_children(&[(self.view.hwnd(), view)]);
        if let Some(tips) = self.part_tips {
            tips.place_area(VIEW_TEXT, view);
            tips.set_area(VIEW_TEXT, &self.view.hwnd().text());
        }
        if let Some(tips) = &self.part_tips {
            // A hidden group's tips cover nothing.
            let figures = layout
                .memory
                .map(|memory| memory.figures)
                .unwrap_or_default();
            for (area, rect) in (MEMORY..).zip(figures) {
                tips.place_area(area, rect);
            }
        }
        let mut moves = Vec::new();
        if let Some(show) = self.show_details {
            if let Some(rect) = layout.show_details {
                moves.push((show.hwnd(), rect));
            }
            show.hwnd().set_visible(layout.show_details.is_some());
        }
        win::move_children(&moves);
    }

    /// Renders one complete frame of entries grouped by slot. Returns
    /// whether an action lost focus when its work disappeared.
    pub(super) fn render(
        &self,
        contents: &[(Slot, Entry<'_>)],
        layout: Option<&StatusLayout>,
    ) -> bool {
        let mut view = Vec::new();
        let mut activity = Vec::new();
        let mut work = Vec::new();
        let mut queue = None;
        let mut right = Vec::new();
        let mut memory = None;
        for (slot, entry) in contents {
            match (slot, entry) {
                (Slot::Left, Entry::Text(text)) => view.push(*text),
                (Slot::Center, Entry::Indexing(caption)) => activity.push(*caption),
                (Slot::Center, Entry::Work(id, caption)) => work.push((*id, *caption)),
                (Slot::Center, Entry::Transfer(captions)) => {
                    assert!(
                        queue.replace(*captions).is_none(),
                        "the transfer queue has one owner"
                    );
                }
                (
                    Slot::Right,
                    Entry::Values {
                        parts,
                        memory: figures,
                    },
                ) => {
                    right.extend_from_slice(parts);
                    if let Some(figures) = figures {
                        assert!(
                            memory.replace(*figures).is_none(),
                            "memory has one producer"
                        );
                    }
                }
                _ => unreachable!("each entry declares the slot of its presentation"),
            }
        }
        let queue: QueueCaptions = queue.unwrap_or_default();
        self.show_view(&view.join(" · "));
        let Some(layout) = layout else { return false };
        let dpi = self.bar.hwnd().dpi();
        let gap = COMPACT_GAP.to_px(dpi);
        let minimum = work.iter().fold(Px(0), |width, (_, job)| {
            width
                + JOB_TEXT_MIN_WIDTH.to_px(dpi)
                + if job.progress != JobProgress::None {
                    layout.progress.width + gap
                } else {
                    Px(0)
                }
                + if job.cancel {
                    layout.cancel.width + gap
                } else {
                    Px(0)
                }
        }) + Dip(TRANSFER_MIN_WIDTH.0 * queue.entries() as i32).to_px(dpi)
            + Dip(COMPACT_GAP.0 * (work.len() as i32 + 2)).to_px(dpi);
        self.work_width.set(minimum);
        let layout = if self.transfer.is_some() {
            self.show_window_end(layout, &right, memory)
        } else {
            self.place(layout);
            *layout
        };
        let (transfer_rect, lost) = self.place_activity(&layout, &work, &activity, queue);
        if let Some(transfer) = self.transfer {
            self.split.set(
                transfer_rect
                    .filter(|_| !work.is_empty() || !activity.is_empty())
                    .map(|rect| rect.x),
            );
            self.show_window_end(&layout, &right, memory);
            match (queue.transfer, transfer_rect) {
                (Some(caption), Some(rect)) => transfer.show(caption, rect),
                _ => transfer.hide(),
            }
            if let Some(tips) = &self.part_tips {
                tips.place_area(TRANSFER, transfer.entry().unwrap_or_default());
                tips.set_area(
                    TRANSFER,
                    (queue.transfer).map_or("", |caption| caption.summary_tip.as_str()),
                );
                let places = self.warning_places.borrow();
                for at in 0..WARNINGS {
                    let tip = queue.warnings.get(at).map_or("", |one| one.tip.as_str());
                    tips.place_area(WARNING + at, places.get(at).copied().unwrap_or_default());
                    tips.set_area(WARNING + at, tip);
                }
            }
        }
        lost
    }

    fn place_activity(
        &self,
        layout: &StatusLayout,
        jobs: &[(WorkId, &JobCaption)],
        activity: &[&IndexingCaption],
        queue: QueueCaptions,
    ) -> (Option<Rect>, bool) {
        let mut content = *layout;
        let inset = self.content_inset();
        content.middle.x = content.middle.x + inset;
        content.middle.width = (content.middle.width - inset - inset).max(Px(0));
        let layout = &content;
        let Ok(font) = Font::of(self.bar.hwnd()) else {
            return (None, false);
        };
        let meter = TextMeter::new(&font);
        let dpi = self.bar.hwnd().dpi();
        let gap = COMPACT_GAP.to_px(dpi);
        let padding = Dip(4).to_px(dpi);
        let indexing_minimum = activity.first().map_or(Px(0), |caption| {
            meter.plain_width(&caption.compact) + padding
        });
        let mut indexing = self.indexing.borrow_mut();
        indexing.truncate(activity.len());
        while indexing.len() < activity.len() {
            let Ok(control) = Indexing::create(self.bar.hwnd()) else {
                return (None, false);
            };
            indexing.push(control);
        }
        let activity_widths: Vec<_> = activity
            .iter()
            .map(|caption| {
                meter.plain_width(&caption.label)
                    + meter.plain_width(&caption.value)
                    + layout.progress.width
                    + gap
                    + gap
            })
            .collect();
        let activity_wanted = activity_widths
            .iter()
            .fold(Px(0), |sum, width| sum + *width)
            + Px(gap.0 * activity.len().saturating_sub(1) as i32);
        let entries = jobs.len() + queue.entries();
        let activity_reserved = activity_wanted
            .min(Dip(150).to_px(dpi))
            .max(indexing_minimum)
            .min((layout.middle.width - Dip(150 * entries as i32).to_px(dpi) - gap).max(Px(0)));
        let mut wanted = Vec::new();
        let mut minimum = Vec::new();
        for (_, job) in jobs {
            let controls = if job.progress != JobProgress::None {
                layout.progress.width + gap
            } else {
                Px(0)
            } + if job.cancel {
                layout.cancel.width + gap
            } else {
                Px(0)
            };
            wanted.push(meter.plain_width(&job.text).min(layout.running_text) + padding + controls);
            minimum.push(JOB_TEXT_MIN_WIDTH.to_px(dpi) + controls);
        }
        if let Some((caption, control)) = queue.transfer.zip(self.transfer) {
            wanted.push(control.width(caption, layout.middle));
            minimum.push(control.least(caption));
        }
        let room = (layout.middle.width
            - activity_reserved
            - if activity_reserved > Px(0) && entries > 0 {
                gap
            } else {
                Px(0)
            })
        .max(Px(0));
        // After the transfer, so a count that changes moves nothing beside it.
        // The entries before it give their room first, then it says less.
        let warning = self.warning.filter(|_| !queue.warnings.is_empty());
        let clear = queue.warnings.first().and_then(|one| one.clear.as_ref());
        let mut says: Vec<&str> = Vec::new();
        if let Some(control) = warning {
            let others = (minimum.iter()).fold(Px(0), |sum, width| sum + *width + gap);
            says.extend(queue.warnings.iter().map(|one| one.text.as_str()));
            if others + control.width(&says, clear, &meter) + padding > room {
                says = queue
                    .warnings
                    .iter()
                    .map(|one| one.brief.as_str())
                    .collect();
            }
            let mut held = self.warning_held.get();
            let width = held.fit(control.width(&says, clear, &meter), Instant::now());
            self.warning_held.set(held);
            wanted.push(width + padding);
            minimum.push(width + padding);
        }
        let widths = crate::core::status_bar::work_widths(room, &wanted, &minimum, gap);
        let used = widths.iter().fold(Px(0), |sum, width| sum + *width)
            + Px(gap.0 * widths.len().saturating_sub(1) as i32);
        let activity_available =
            (layout.middle.width - used - if used > Px(0) { gap } else { Px(0) }).max(Px(0));
        let compact = activity_available < activity_wanted;
        let activity_width = if compact {
            indexing_minimum.min(activity_available)
        } else {
            activity_wanted
        };
        let mut all_widths = widths;
        if activity_width > Px(0) {
            all_widths.push(activity_width);
        }
        let placed = layout.place_entries(&all_widths, dpi);
        let mut lost = false;
        for (id, control) in &self.work {
            if let Some(index) = jobs.iter().position(|(shown, _)| shown == id) {
                lost |= control.show(jobs[index].1, placed[index], layout, &meter, gap);
            } else {
                lost |= control.hide();
            }
        }
        let transfer_rect = (queue.transfer).and_then(|_| placed.get(jobs.len()).copied());
        let warning_rect =
            warning.and_then(|_| placed.get(jobs.len() + queue.entries() - 1).copied());
        *self.warning_places.borrow_mut() = match (warning, warning_rect) {
            (Some(control), Some(rect)) => control.show(&says, clear, rect, &meter),
            _ => {
                self.warning_held.set(Held::default());
                if let Some(control) = self.warning {
                    control.hide();
                }
                Vec::new()
            }
        };
        let activity_rect = if activity_width > Px(0) {
            *placed.last().expect("visible indexing has an entry width")
        } else {
            Rect::default()
        };
        let mut area = activity_rect;
        for (index, ((control, caption), wanted)) in indexing
            .iter()
            .zip(activity)
            .zip(activity_widths)
            .enumerate()
        {
            let width = if compact {
                if index == 0 { activity_width } else { Px(0) }
            } else {
                wanted
            };
            control.show(
                caption,
                Rect { width, ..area },
                layout.progress,
                &meter,
                gap,
                compact,
            );
            area.x = area.x + width + gap;
            area.width = (area.width - width - gap).max(Px(0));
        }
        if let Some(tips) = self.part_tips {
            tips.place_area(ACTIVITY_TEXT, activity_rect);
            let text = activity
                .iter()
                .map(|caption| format!("{} {}", caption.label, caption.value))
                .collect::<Vec<_>>()
                .join(" ");
            tips.set_area(ACTIVITY_TEXT, &text);
        }
        (transfer_rect, lost)
    }

    /// Makes a part of the main window's status bar for each item of
    /// `right` that `layout` has room for, then for each memory figure
    /// while they show, and shows them, each after its icon. A part keeps
    /// the text and icon of the part that had its index before, so every
    /// part after the middle group is shown again, or emptied.
    ///
    /// The files total shows without its size where it does not fit whole.
    /// While that happens, or a total after it is left out, its tooltip
    /// shows both totals whole.
    fn show_window_end(
        &self,
        layout: &StatusLayout,
        right: &[ValuePart],
        memory: Option<&MemoryCaptions>,
    ) -> StatusLayout {
        // The totals read as one sentence, "… and 12 folders", only while no
        // divider stands between them.
        let joined = self.bar.hides_borders();
        let widths: Vec<RightWidth> = right
            .iter()
            .map(|item| {
                let width = |text: &str| {
                    let connected = item
                        .connector
                        .as_ref()
                        .filter(|_| joined)
                        .map(|connector| format!("{text} {connector}"));
                    self.bar
                        .part_width(connected.as_deref().unwrap_or(text), item.glyph)
                };
                RightWidth {
                    whole: width(&item.text),
                    short: item.narrow.as_ref().map(|narrow| width(&narrow.text)),
                }
            })
            .collect();
        let view = self.view.hwnd().text();
        let view = if view.is_empty() {
            self.view_held.set(Held::default());
            Px(0)
        } else {
            let mut held = self.view_held.get();
            let width = held.fit(self.bar.first_part_width(&view), Instant::now());
            self.view_held.set(held);
            width
        };
        let dpi = self.bar.hwnd().dpi();
        let width = self.bar.hwnd().client_size().width;
        let wanted = widths.iter().fold(Px(0), |sum, width| sum + width.whole);
        let layout = layout
            .reserve_middle(self.work_width.get())
            .fit_groups(view, wanted, width, dpi);
        let forms = layout.right_parts_shown(&widths);
        let shown = forms.len();
        let shown_widths: Vec<Px> = (widths.iter().zip(&forms))
            .map(|(width, form)| width.of(*form))
            .collect();
        let layout = layout.fit_groups(
            view,
            shown_widths.iter().fold(Px(0), |sum, width| sum + *width),
            width,
            dpi,
        );
        let mut part_widths = layout.part_widths(&shown_widths);
        let right_group = self.right_group();
        if let Some(start) = self.split.get() {
            let before = (start - layout.middle.x)
                .max(Px(0))
                .min(layout.middle.width);
            part_widths[JOB_GROUP] = before;
            part_widths.insert(JOB_GROUP + 1, layout.middle.width - before);
        }
        self.bar.set_parts(&part_widths);
        if right_group > RIGHT_GROUP {
            self.bar.set_text(JOB_GROUP + 1, "");
            self.bar
                .set_icon(JOB_GROUP + 1, None, severity_color(Severity::Normal));
            self.bar.set_tip(JOB_GROUP + 1, "");
        }
        let memory = memory.filter(|_| layout.memory.is_some());
        if let (Some(tips), Some(memory)) = (&self.part_tips, memory) {
            for (area, figure) in (MEMORY..).zip(&memory.figures) {
                tips.set_area(area, &figure.tip);
            }
        }
        let figures = memory.map(|memory| &memory.figures);
        // The text of a right part is the one its form says.
        let right_items = (right.iter().zip(&forms)).map(|(item, form)| {
            let text = match (&item.narrow, form) {
                (Some(narrow), TextForm::Short) => narrow.text.as_str(),
                _ => item.text.as_str(),
            };
            Some((item, text, Severity::Normal, false))
        });
        // The right group has a part also while it shows nothing. A memory
        // figure's part is as wide as its widest figure.
        let items = right_items.chain((shown == 0).then_some(None)).chain(
            figures.into_iter().flatten().map(|figure| {
                Some((
                    &figure.part,
                    figure.part.text.as_str(),
                    figure.severity,
                    true,
                ))
            }),
        );
        // The parts after them, Show inspector's or none, show nothing.
        let parts = (right_group..=part_widths.len()).zip(items.chain(std::iter::repeat(None)));
        for (part, item) in parts {
            let text = item.map_or("", |(_, text, _, _)| text);
            let connected = item.and_then(|(item, _, _, _)| {
                item.connector
                    .as_ref()
                    .filter(|_| joined && part + 1 < right_group + shown)
                    .map(|connector| format!("{text} {connector}"))
            });
            let text = connected.as_deref().unwrap_or(text);
            let total = item.is_some_and(|(item, _, _, _)| {
                matches!(item.glyph, Some(Glyph::Page | Glyph::Folder))
            });
            // A leading tab centres the text, so a figure narrower than the
            // widest has its spare room on both sides.
            let centred = item.is_some_and(|(_, _, _, centred)| centred);
            let shown_text = if centred {
                std::borrow::Cow::Owned(format!("\t{text}"))
            } else {
                std::borrow::Cow::Borrowed(text)
            };
            self.bar.set_text_with_border(part, &shown_text, !total);
            // A part's tip shows only while its text is cut off. The files
            // total has the tooltip of its own, which also shows while its
            // text is whole but shortened.
            let own_tip = item.is_some_and(|(item, _, _, _)| item.narrow.is_some());
            self.bar.set_tip(part, if own_tip { "" } else { text });
            let (glyph, severity) = item
                .map_or((None, Severity::Normal), |(item, _, severity, _)| {
                    (item.glyph, severity)
                });
            self.bar.set_icon(part, glyph, severity_color(severity));
        }
        self.show_files_tip(right, &forms);
        self.place_controls(&layout);
        layout
    }

    /// Gives the files total's part the tooltip of both totals while its
    /// text is shortened or a total after it is left out, and no tooltip
    /// otherwise.
    fn show_files_tip(&self, right: &[ValuePart], forms: &[TextForm]) {
        let Some(tips) = &self.part_tips else {
            return;
        };
        let tip = (right[..forms.len()].iter())
            .position(|item| item.narrow.is_some())
            .and_then(|index| {
                let narrow = right[index].narrow.as_ref()?;
                let cut = forms[index] == TextForm::Short || forms.len() < right.len();
                cut.then_some((index, narrow.tip.as_str()))
            });
        match tip {
            Some((index, tip)) => {
                tips.place_area(FILES_TOTAL, self.bar.part_rect(self.right_group() + index));
                tips.set_area(FILES_TOTAL, tip);
            }
            None => {
                tips.place_area(FILES_TOTAL, Rect::default());
                tips.set_area(FILES_TOTAL, "");
            }
        }
    }

    fn show_view(&self, text: &str) {
        self.bar.set_text(VIEW_GROUP, "");
        self.view.hwnd().set_text(text);
        self.view.hwnd().set_visible(!text.is_empty());
    }

    fn content_inset(&self) -> Px {
        Dip(6).to_px(self.bar.hwnd().dpi())
    }

    pub(super) fn cancelled(&self, event: ControlEvent) -> Option<WorkId> {
        self.work
            .iter()
            .find_map(|(id, work)| work.cancel_clicked(event).then_some(*id))
    }

    /// The work entry whose text the person clicked, when `notification` is
    /// that click on the bar.
    pub(super) fn work_click(&self, notification: &Notification) -> Option<WorkId> {
        let (press, point) = self.bar.pressed_at(notification)?;
        if press == PartPress::RightClick {
            return None;
        }
        let mut entries = self.work.iter();
        entries.find_map(|(id, work)| work.is_at(point).then_some(*id))
    }

    /// What `notification` does to the transfer entry, when the person
    /// pressed the bar on it. The entry's controls let the mouse through, so
    /// a press on any of them reaches the bar.
    pub(super) fn transfer_click(&self, notification: &Notification) -> Option<Click> {
        let (press, point) = self.bar.pressed_at(notification)?;
        let warned = (self.warning_places.borrow().iter()).position(|place| place.contains(point));
        if let Some(at) = warned {
            return Some(match press {
                PartPress::Click | PartPress::DoubleClick => Click::Warning(at),
                PartPress::RightClick => Click::WarningMenu(at),
            });
        }
        self.transfer?
            .entry()?
            .contains(point)
            .then_some(match press {
                PartPress::Click | PartPress::DoubleClick => Click::Open,
                PartPress::RightClick => Click::Menu,
            })
    }

    /// How long until the left group, the transfer entry or the warnings need
    /// another render to give back room that their texts no longer need.
    pub(super) fn held_remaining(&self, now: Instant) -> Option<Duration> {
        let shows = !self.warning_places.borrow().is_empty();
        let warning = (self.warning_held.get().remaining(now)).filter(|_| shows);
        let transfer = self.transfer.and_then(|transfer| transfer.remaining(now));
        let view = self.view_held.get().remaining(now);
        transfer.into_iter().chain(warning).chain(view).min()
    }

    fn right_group(&self) -> usize {
        RIGHT_GROUP + usize::from(self.split.get().is_some())
    }

    /// Whether `notification` is a click on the right group's first part,
    /// which shows the index state.
    pub(super) fn service_clicked(&self, notification: &Notification) -> bool {
        self.bar.clicked_part(notification) == Some(self.right_group())
    }
}
