use crate::core::captions::{ButtonIcon, JobCaption, JobProgress};
use crate::core::ids::ControlId;
use crate::core::layout::{Px, Rect, StatusLayout};
use crate::win::controls::{Button, Label, ProgressBar, Tooltip};
use crate::win::gdi::TextMeter;
use crate::win::notify::ControlEvent;
use crate::win::{self, Hwnd};
use std::cell::Cell;

pub(super) struct Work {
    text: Label,
    progress: ProgressBar,
    cancel: Button,
    tips: Tooltip,
    shown: Cell<JobProgress>,
    /// Where its text stands while it shows, in the bar's client
    /// coordinates. The text lets the mouse through, so the bar gets a click
    /// on it and shows its tooltip.
    text_place: Cell<Option<Rect>>,
}

impl Work {
    pub(super) fn create(parent: Hwnd) -> windows::core::Result<Self> {
        let text = Label::create_line(parent, ControlId::StatusText.id())?;
        let progress = ProgressBar::create(parent, ControlId::StatusProgress.id())?;
        let cancel = Button::create(parent, ControlId::StatusCancel.id())?;
        let tips = Tooltip::create(parent, &[cancel.hwnd()])?;
        let work = Self {
            text,
            progress,
            cancel,
            tips,
            shown: Cell::new(JobProgress::None),
            text_place: Cell::new(None),
        };
        work.hide();
        Ok(work)
    }

    pub(super) fn text_controls(&self) -> [Hwnd; 2] {
        [self.text.hwnd(), self.cancel.hwnd()]
    }

    pub(super) fn set_cancel_caption(&self, caption: &str) {
        self.cancel.hwnd().set_text(caption);
        self.show_cancel_icon();
    }

    pub(super) fn show_cancel_icon(&self) {
        self.cancel.set_icon(ButtonIcon::of("button.cancel", false));
    }

    pub(super) fn show(
        &self,
        job: &JobCaption,
        area: Rect,
        layout: &StatusLayout,
        meter: &TextMeter,
        gap: Px,
    ) -> bool {
        let progress = job.progress != JobProgress::None;
        let cancel_width = if job.cancel {
            layout.cancel.width + gap
        } else {
            Px(0)
        };
        let progress_width = if progress {
            layout
                .progress
                .width
                .min(Px((area.width - cancel_width).0.max(0) / 3))
                + gap
        } else {
            Px(0)
        };
        let text_width = (area.width - cancel_width - progress_width).max(Px(0));
        let centred = |height: Px| area.y + Px((area.height - height).0 / 2);
        let text = Rect {
            width: text_width,
            y: centred(meter.height()),
            height: meter.height(),
            ..area
        };
        let bar = Rect {
            x: text.right() + gap,
            y: centred(layout.progress.height),
            width: (progress_width - gap).max(Px(0)),
            height: layout.progress.height,
        };
        let cancel = Rect {
            x: area.right() - layout.cancel.width,
            y: centred(layout.cancel.height),
            width: layout.cancel.width,
            height: layout.cancel.height,
        };
        win::move_children(&[
            (self.text.hwnd(), text),
            (self.progress.hwnd(), bar),
            (self.cancel.hwnd(), cancel),
        ]);
        let caption = meter.compact_path(&job.text, text_width);
        self.text.hwnd().set_text(&caption);
        self.tips.set(
            self.cancel.hwnd(),
            &format!("{}: {}", self.cancel.hwnd().text(), job.text),
        );
        self.progress.hwnd().set_text(&job.text);
        if self.shown.replace(job.progress) != job.progress {
            match job.progress {
                JobProgress::None => self.progress.set_moving(false),
                JobProgress::Unmeasured => self.progress.set_moving(true),
                JobProgress::Measured { done, total } => self.progress.set_measured(done, total),
            }
        }
        let lost = !job.cancel && Hwnd::focused() == Some(self.cancel.hwnd());
        self.text_place.set((text_width > Px(0)).then_some(text));
        self.text.hwnd().set_visible(text_width > Px(0));
        self.progress
            .hwnd()
            .set_visible(progress && bar.width > Px(0));
        self.cancel.hwnd().set_visible(job.cancel);
        lost
    }

    pub(super) fn hide(&self) -> bool {
        let lost = Hwnd::focused() == Some(self.cancel.hwnd());
        self.text_place.set(None);
        self.text.hwnd().set_visible(false);
        self.progress.hwnd().set_visible(false);
        self.cancel.hwnd().set_visible(false);
        if self.shown.replace(JobProgress::None) != JobProgress::None {
            self.progress.set_moving(false);
        }
        lost
    }

    pub(super) fn text_place(&self) -> Option<Rect> {
        self.text_place.get()
    }

    /// Whether `point` of the bar is on the text of the entry.
    pub(super) fn is_at(&self, point: (i32, i32)) -> bool {
        (self.text_place.get()).is_some_and(|place| place.contains(point))
    }

    pub(super) fn cancel_clicked(&self, event: ControlEvent) -> bool {
        self.cancel.hwnd().is_visible() && self.cancel.clicked(event)
    }
}
