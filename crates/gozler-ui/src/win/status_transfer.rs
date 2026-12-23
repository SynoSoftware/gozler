use super::controls::{GlyphLabel, Label, ProgressBar};
use super::file_operations::GapBar;
use super::gdi::{Font, TextMeter, icons_shown, severity_color, system_color};
use super::{Hwnd, move_children};
use crate::core::captions::JobProgress;
use crate::core::glyph::Glyph;
use crate::core::ids::ControlId;
use crate::core::layout::{Dpi, Px, Rect, icon};
use crate::core::status_bar::Held;
use crate::core::status_transfer::{Caption, Layout, Warning, Widths};
use gozler_core::alarm::Severity;
use gozler_fileops::OperationId;
use std::cell::Cell;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::COLOR_WINDOWTEXT;
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_NCDESTROY, WM_NCHITTEST, WM_SETTINGCHANGE, WM_THEMECHANGED,
};

/// The widest percent, whose width the percent column starts with.
const WIDEST_PERCENT: &str = "100%";

/// The native assignments already made, so polling does not redraw them.
#[derive(Clone, Copy)]
struct Applied {
    layout: Layout,
    dpi: Dpi,
    icons: bool,
    color: u32,
    glyph: Option<Glyph>,
}

/// The columns that hold their width: the activity, the percent, the time
/// left, the byte rate and the file rate.
const HELD: usize = 5;

struct State {
    id: Cell<Option<OperationId>>,
    /// Where the entry stands while it shows, which outlives `applied`, so
    /// the entry still takes clicks after a theme change.
    entry: Cell<Option<Rect>>,
    applied: Cell<Option<Applied>>,
    progress: Cell<Option<JobProgress>>,
    paused: Cell<bool>,
    held: Cell<[Held; HELD]>,
}

/// The status entry of the transfers: a plain line of native static
/// controls and a progress bar, which the main window's clicks on the status
/// bar reach (DESIGN.md: Status bar).
#[derive(Clone, Copy)]
pub(crate) struct Transfer {
    icon: GlyphLabel,
    name: Label,
    activity: Label,
    /// The piece of `progress` whose location does not answer.
    gap: GapBar,
    progress: ProgressBar,
    percent: Label,
    left: Label,
    byte_rate: Label,
    file_rate: Label,
}

impl Transfer {
    pub(crate) fn create(parent: Hwnd) -> windows::core::Result<Transfer> {
        let name = Label::create_line(parent, ControlId::StatusTransferName.id())?;
        let state = Box::into_raw(Box::new(State {
            id: Cell::new(None),
            entry: Cell::new(None),
            applied: Cell::new(None),
            progress: Cell::new(None),
            paused: Cell::new(false),
            held: Cell::new([Held::default(); HELD]),
        }));
        // SAFETY: the subclass owns `state` until WM_NCDESTROY; it never
        // changes the label's native drawing or keyboard handling.
        unsafe {
            if !SetWindowSubclass(name.hwnd().0, Some(state_procedure), 0, state as usize).as_bool()
            {
                drop(Box::from_raw(state));
                return Err(windows::core::Error::from_thread());
            }
        }
        let gap = GapBar::create(parent)?;
        let progress = ProgressBar::create(parent, ControlId::StatusTransferProgress.id())?;
        for bar in [gap.hwnd(), progress.hwnd()] {
            // SAFETY: the subclass keeps no data, and removes itself at
            // WM_NCDESTROY.
            unsafe {
                if !SetWindowSubclass(bar.0, Some(transparent_procedure), 0, 0).as_bool() {
                    return Err(windows::core::Error::from_thread());
                }
            }
        }
        let transfer = Transfer {
            icon: GlyphLabel::create(parent, ControlId::StatusTransferIcon.id())?,
            name,
            activity: Label::create_right_line(parent, ControlId::StatusTransferActivity.id())?,
            gap,
            progress,
            percent: Label::create_right_line(parent, ControlId::StatusTransferPercent.id())?,
            left: Label::create_right_line(parent, ControlId::StatusTransferLeft.id())?,
            byte_rate: Label::create_right_line(parent, ControlId::StatusTransferByteRate.id())?,
            file_rate: Label::create_right_line(parent, ControlId::StatusTransferFileRate.id())?,
        };
        transfer.hide();
        Ok(transfer)
    }

    pub(crate) fn text_controls(self) -> [Hwnd; 6] {
        [
            self.name.hwnd(),
            self.activity.hwnd(),
            self.percent.hwnd(),
            self.left.hwnd(),
            self.byte_rate.hwnd(),
            self.file_rate.hwnd(),
        ]
    }

    fn controls(self) -> [Hwnd; 9] {
        [
            self.icon.hwnd(),
            self.name.hwnd(),
            self.activity.hwnd(),
            self.gap.hwnd(),
            self.progress.hwnd(),
            self.percent.hwnd(),
            self.left.hwnd(),
            self.byte_rate.hwnd(),
            self.file_rate.hwnd(),
        ]
    }

    pub(crate) fn hide(self) {
        for control in self.controls() {
            control.set_visible(false);
        }
        let mut moving = false;
        with_state(self.name.hwnd(), |state| {
            moving = state.progress.take() == Some(JobProgress::Unmeasured);
            state.id.set(None);
            state.entry.set(None);
        });
        if moving {
            self.progress.set_moving(false);
        }
    }

    /// Where the entry stands while it shows, in the status bar's client
    /// coordinates: what a click on the bar is tested against.
    pub(crate) fn entry(self) -> Option<Rect> {
        let mut entry = None;
        with_state(self.name.hwnd(), |state| entry = state.entry.get());
        entry
    }

    /// How long until a column of the entry that shows may shrink
    /// ([`Held::remaining`]).
    pub(crate) fn remaining(self, now: Instant) -> Option<Duration> {
        let mut remaining = None;
        with_state(self.name.hwnd(), |state| {
            if state.id.get().is_some() {
                let held = state.held.get();
                remaining = held.iter().filter_map(|held| held.remaining(now)).min();
            }
        });
        remaining
    }

    /// Where the parts of `caption` stand in `middle`, with the widths that
    /// its columns hold now.
    fn measured(self, caption: &Caption, middle: Rect) -> Option<(Layout, Dpi)> {
        if middle.width <= Px(0) {
            return None;
        }
        let Ok(font) = Font::of(self.name.hwnd()) else {
            return None;
        };
        let meter = TextMeter::new(&font);
        let dpi = self.name.hwnd().dpi();
        let icons = icons_shown();
        let mut held = [Held::default(); HELD];
        with_state(self.name.hwnd(), |state| {
            // Another transfer starts its columns again. One that ended
            // keeps them until they shrink, as they do while it runs.
            if state.id.get() != Some(caption.id) {
                state.held.set([Held::default(); HELD]);
            }
            held = state.held.get();
        });
        let now = Instant::now();
        let mut hold = |column: usize, needed: Px| held[column].fit(needed, now);
        let widths = Widths {
            icon: if caption.glyph.is_some() && icons {
                icon::TEXT_HEIGHT.to_px(dpi) + icon::GAP.to_px(dpi)
            } else {
                Px(0)
            },
            name: meter.plain_width(&caption.name),
            activity: hold(0, meter.plain_width(&caption.status)),
            percent: hold(
                1,
                if caption.percent.is_empty() {
                    Px(0)
                } else {
                    meter
                        .plain_width(WIDEST_PERCENT)
                        .max(meter.plain_width(&caption.percent))
                },
            ),
            left: hold(2, meter.plain_width(&caption.left)),
            byte_rate: hold(3, meter.plain_width(&caption.byte_rate)),
            file_rate: hold(4, meter.plain_width(&caption.file_rate)),
            bar: caption.progress != JobProgress::None,
            line: meter.height(),
        };
        with_state(self.name.hwnd(), |state| state.held.set(held));
        Some((Layout::compute(middle, &widths, dpi), dpi))
    }

    /// How wide the entry wants to be in `room`.
    pub(crate) fn width(self, caption: &Caption, room: Rect) -> Px {
        self.measured(caption, room)
            .map_or(Px(0), |(layout, _)| layout.entry.width)
    }

    pub(crate) fn show(self, caption: &Caption, middle: Rect) {
        let Some((layout, dpi)) = self.measured(caption, middle) else {
            return self.hide();
        };
        let applied = Applied {
            layout,
            dpi,
            icons: icons_shown(),
            color: system_color(COLOR_WINDOWTEXT).0,
            glyph: caption.glyph.filter(|_| layout.icon.is_some()),
        };
        let mut previous = None;
        let mut previous_progress = None;
        let mut previous_paused = false;
        with_state(self.name.hwnd(), |state| {
            previous = state.applied.replace(Some(applied));
            previous_progress = state.progress.replace(Some(caption.progress));
            previous_paused = state.paused.replace(caption.paused);
            state.id.set(Some(caption.id));
            state.entry.set(Some(layout.entry));
        });
        let geometry_changed = previous.is_none_or(|old| old.layout != layout);
        let appearance_changed = previous.is_none_or(|old| {
            old.dpi != dpi || old.icons != applied.icons || old.color != applied.color
        });
        for (control, text) in [
            (self.name.hwnd(), caption.name.as_str()),
            (self.activity.hwnd(), caption.status.as_str()),
            (self.percent.hwnd(), caption.percent.as_str()),
            (self.left.hwnd(), caption.left.as_str()),
            (self.byte_rate.hwnd(), caption.byte_rate.as_str()),
            (self.file_rate.hwnd(), caption.file_rate.as_str()),
        ] {
            set_text(control, text);
        }
        if let Some(glyph) = applied.glyph
            && (appearance_changed || previous.is_none_or(|old| old.glyph != applied.glyph))
        {
            self.icon.show_glyph(glyph, icon::TEXT_HEIGHT.to_px(dpi));
        }
        if geometry_changed {
            let mut children = vec![
                (self.name.hwnd(), layout.name),
                (self.activity.hwnd(), layout.activity),
            ];
            let optional = [
                (self.icon.hwnd(), layout.icon),
                (self.progress.hwnd(), layout.progress),
                (self.percent.hwnd(), layout.percent),
                (self.left.hwnd(), layout.left),
                (self.byte_rate.hwnd(), layout.byte_rate),
                (self.file_rate.hwnd(), layout.file_rate),
            ];
            children.extend(
                optional
                    .into_iter()
                    .filter_map(|(control, rect)| rect.map(|rect| (control, rect))),
            );
            move_children(&children);
        }
        self.name.hwnd().set_visible(true);
        self.activity.hwnd().set_visible(true);
        self.icon.hwnd().set_visible(applied.glyph.is_some());
        self.progress.hwnd().set_visible(layout.progress.is_some());
        self.percent.hwnd().set_visible(layout.percent.is_some());
        self.left.hwnd().set_visible(layout.left.is_some());
        self.byte_rate
            .hwnd()
            .set_visible(layout.byte_rate.is_some());
        self.file_rate
            .hwnd()
            .set_visible(layout.file_rate.is_some());
        if previous_progress != Some(caption.progress) || previous_paused != caption.paused {
            match caption.progress {
                JobProgress::None => self.progress.set_moving(false),
                JobProgress::Unmeasured => self.progress.set_moving(!caption.paused),
                JobProgress::Measured { done, total } => self.progress.set_measured(done, total),
            }
        }
        super::file_operations::show_paused(self.progress, caption.paused);
        self.gap.show(layout.progress, caption.gap);
    }
}

/// The status bar's warning: an icon and a line, which let the mouse through
/// as the transfer entry does.
#[derive(Clone, Copy)]
pub(crate) struct WarningEntry {
    icon: GlyphLabel,
    text: Label,
}

impl WarningEntry {
    pub(crate) fn create(parent: Hwnd) -> windows::core::Result<WarningEntry> {
        let entry = WarningEntry {
            icon: GlyphLabel::create(parent, ControlId::StatusWarningIcon.id())?,
            text: Label::create_line(parent, ControlId::StatusWarning.id())?,
        };
        entry.hide();
        Ok(entry)
    }

    pub(crate) fn text_control(self) -> Hwnd {
        self.text.hwnd()
    }

    pub(crate) fn hide(self) {
        self.icon.hwnd().set_visible(false);
        self.text.hwnd().set_visible(false);
    }

    fn icon_width(self) -> Px {
        if icons_shown() {
            let dpi = self.text.hwnd().dpi();
            icon::TEXT_HEIGHT.to_px(dpi) + icon::GAP.to_px(dpi)
        } else {
            Px(0)
        }
    }

    /// How wide `warning` is, measured in the status bar's font.
    pub(crate) fn width(self, warning: &Warning, meter: &TextMeter) -> Px {
        self.icon_width() + meter.plain_width(&warning.text)
    }

    pub(crate) fn show(self, warning: &Warning, place: Rect, meter: &TextMeter) {
        let side = icon::TEXT_HEIGHT.to_px(self.text.hwnd().dpi());
        let before = self.icon_width();
        let line = |x: Px, width: Px, height: Px| Rect {
            x,
            y: place.y + Px((place.height - height).0 / 2),
            width,
            height,
        };
        set_text(self.text.hwnd(), &warning.text);
        if before > Px(0) {
            (self.icon).show_colored(Glyph::Warning, side, severity_color(Severity::Elevated));
        }
        let room = (place.width - before).max(Px(0));
        move_children(&[
            (self.icon.hwnd(), line(place.x, side, side)),
            (
                self.text.hwnd(),
                line(place.x + before, room, meter.height()),
            ),
        ]);
        self.icon.hwnd().set_visible(before > Px(0));
        self.text.hwnd().set_visible(true);
    }
}

fn set_text(control: Hwnd, text: &str) {
    if control.text() != text {
        control.set_text(text);
    }
}

fn with_state(hwnd: Hwnd, apply: impl FnOnce(&State)) {
    let mut data = 0;
    // SAFETY: this subclass owns its State until destruction, and `apply`
    // neither retains the reference nor dispatches messages.
    unsafe {
        if GetWindowSubclass(hwnd.0, Some(state_procedure), 0, Some(&mut data)).as_bool() {
            apply(&*(data as *const State));
        }
    }
}

/// The subclass of the name, which holds the entry's state and forgets what
/// it applied when the theme or the system settings change.
unsafe extern "system" fn state_procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    if msg == WM_THEMECHANGED || msg == WM_SETTINGCHANGE {
        // SAFETY: the state belongs to this live label's subclass.
        let state = unsafe { &*(data as *const State) };
        state.applied.set(None);
    }
    if msg == WM_NCDESTROY {
        // SAFETY: this is the subclass's last message; the state was
        // allocated once when the subclass was installed.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(state_procedure), 0);
            drop(Box::from_raw(data as *mut State));
        }
    }
    // SAFETY: Windows supplied the unchanged message parameters.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// The subclass of the progress bars, which lets the mouse through, so a
/// click on the bar reaches the status bar as a click on the text beside it
/// does (a static control answers the same).
unsafe extern "system" fn transparent_procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // HTTRANSPARENT.
    if msg == WM_NCHITTEST {
        return LRESULT(-1);
    }
    if msg == WM_NCDESTROY {
        // SAFETY: this is the subclass's last message.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(transparent_procedure), 0) };
    }
    // SAFETY: Windows supplied the unchanged message parameters.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
