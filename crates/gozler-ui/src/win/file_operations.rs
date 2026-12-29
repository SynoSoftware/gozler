//! The Win32 parts of the File operations page that the other controls lack
//! (DESIGN.md: File operations): a path line that loses its middle, a link, a
//! progress bar's paused state and the yellow piece over it, and the progress
//! on the taskbar button.

use super::controls::{ProgressBar, child, send};
use super::gdi::TextMeter;
use super::notify::Notification;
use super::{Hwnd, place_children};
use crate::core::file_operations::{Gap, Taskbar};
use crate::core::layout::{Px, Rect};
use std::cell::Cell;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Controls::{
    NM_CLICK, NM_RETURN, PBM_GETSTATE, PBM_SETSTATE, PBST_NORMAL, PBST_PAUSED,
};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
    TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDC_ARROW, IDC_NO, LoadCursorW, SetCursor, WINDOW_EX_STYLE, WS_TABSTOP,
};
use windows::core::w;

/// The message the file operations' queue posts to the main window after
/// an operation's state changed.
pub(crate) const QUEUE_CHANGED: u32 = super::wake::WAKE + 5;

/// One line of a path that loses its middle when it is too long
/// (`SS_PATHELLIPSIS`), so its drive and its last part stay. It notifies its
/// parent of clicks (`SS_NOTIFY`), without which it lets the mouse through
/// and its tooltip never shows.
#[derive(Clone, Copy)]
pub(crate) struct PathLabel(Hwnd);

impl PathLabel {
    pub(crate) fn create(parent: Hwnd, id: u16) -> windows::core::Result<PathLabel> {
        const SS_PATHELLIPSIS: u32 = 0x8000;
        PathLabel::with(parent, id, SS_PATHELLIPSIS)
    }

    /// A name or a sentence, which loses its end instead: without a folder in the text,
    /// Windows would cut it with no ellipsis.
    pub(crate) fn create_name(parent: Hwnd, id: u16) -> windows::core::Result<PathLabel> {
        const SS_ENDELLIPSIS: u32 = 0x4000;
        PathLabel::with(parent, id, SS_ENDELLIPSIS)
    }

    fn with(parent: Hwnd, id: u16, ellipsis: u32) -> windows::core::Result<PathLabel> {
        const SS_NOTIFY: u32 = 0x100;
        const SS_NOPREFIX: u32 = 0x80;
        child(
            parent,
            w!("STATIC"),
            SS_NOTIFY | SS_NOPREFIX | ellipsis,
            WINDOW_EX_STYLE(0),
            id,
        )
        .map(PathLabel)
    }

    pub(crate) fn hwnd(self) -> Hwnd {
        self.0
    }
}

/// Shows a measuring bar yellow while its operation is paused, as File
/// Explorer's copy shows a paused copy.
pub(crate) fn show_paused(bar: ProgressBar, paused: bool) {
    let state = if paused { PBST_PAUSED } else { PBST_NORMAL };
    if send(bar.hwnd(), PBM_GETSTATE, 0, 0) != state as isize {
        super::present::mark_after(bar.hwnd(), || {
            send(bar.hwnd(), PBM_SETSTATE, state as usize, 0);
            super::dark::progress_colours(bar.hwnd());
        });
    }
}

/// The piece of a progress bar whose work waits for a location that does
/// not answer: a second bar that lies over the first, yellow for the work
/// that waits, and empty for the work that goes on again.
#[derive(Clone, Copy)]
pub(crate) struct GapBar(ProgressBar);

impl GapBar {
    /// Windows shows the control made first in front, so this comes before
    /// the bar that it lies over.
    pub(crate) fn create(parent: Hwnd) -> windows::core::Result<GapBar> {
        let piece = ProgressBar::create(parent, 0)?;
        piece.hwnd().set_visible(false);
        Ok(GapBar(piece))
    }

    pub(crate) fn hwnd(self) -> Hwnd {
        self.0.hwnd()
    }

    /// Shows `gap` over the bar that stands at `bar`; without either, it
    /// hides.
    pub(crate) fn show(self, bar: Option<Rect>, gap: Option<Gap>) {
        let Some((bar, gap)) = bar.zip(gap).filter(|(_, gap)| gap.end > gap.start) else {
            return self.hwnd().set_visible(false);
        };
        let at = |place: u64| {
            let offset = u64::from(bar.width.0.max(0).unsigned_abs()) * place / Gap::WHOLE;
            bar.x + Px(i32::try_from(offset).expect("a place in the bar is inside its width"))
        };
        let (start, end) = (at(gap.start), at(gap.end));
        self.0
            .set_measured(gap.stuck - gap.start, gap.end - gap.start);
        show_paused(self.0, true);
        let rect = Rect {
            x: start,
            width: end - start,
            ..bar
        };
        place_children(&[(self.hwnd(), rect)], &[(self.hwnd(), true)]);
    }
}

/// Shows the cursor of a drag: the arrow, or the "not allowed" cursor over
/// a place that refuses the drop.
pub(crate) fn show_drag_cursor(refused: bool) {
    // SAFETY: both are predefined cursors, which are never destroyed.
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, if refused { IDC_NO } else { IDC_ARROW }) {
            SetCursor(Some(cursor));
        }
    }
}

/// A line that is a link, such as the amount that waits for a drive, or a
/// sentence with one.
#[derive(Clone, Copy)]
pub(crate) struct LinkLabel(Hwnd);

/// Shows `&` as itself.
const LWS_NOPREFIX: u32 = 0x4;

impl LinkLabel {
    pub(crate) fn create(parent: Hwnd, id: u16) -> windows::core::Result<LinkLabel> {
        let style = WS_TABSTOP.0 | LWS_NOPREFIX;
        child(parent, w!("SysLink"), style, WINDOW_EX_STYLE(0), id).map(LinkLabel)
    }

    /// A link that `Tab` does not reach, as nothing in the status bar.
    pub(super) fn create_untabbed(parent: Hwnd, id: u16) -> windows::core::Result<LinkLabel> {
        child(parent, w!("SysLink"), LWS_NOPREFIX, WINDOW_EX_STYLE(0), id).map(LinkLabel)
    }

    pub(crate) fn hwnd(self) -> Hwnd {
        self.0
    }

    /// The room that `text` needs as a link. A link one pixel short of it
    /// wraps to a second line, which nobody sees.
    pub(crate) fn width(text: &str, meter: &TextMeter) -> Px {
        meter.plain_width(text) + Px(2)
    }

    /// `text` as a link of `width` has room for it: its end gives way to "...".
    pub(super) fn fit(text: &str, width: Px, meter: &TextMeter) -> String {
        if Self::width(text, meter) <= width {
            return text.to_owned();
        }
        meter.compact_path(text, width - Self::width("", meter))
    }

    /// Shows `text`, which holds no markup, as the link.
    pub(crate) fn set_text(self, text: &str) {
        self.set_sentence(text, text);
    }

    /// Shows `sentence`, in which `part` is the link. Neither holds markup.
    pub(crate) fn set_sentence(self, sentence: &str, part: &str) {
        let text = sentence.replacen(part, &format!("<a>{part}</a>"), 1);
        if self.0.text() != text {
            self.0.set_text(&text);
            // The new link has none of the colours that dark mode gave.
            super::dark::link_colours(self.0);
        }
    }

    /// Whether `notification` is a click on the link or `Enter` on it.
    pub(crate) fn clicked(self, notification: &Notification) -> bool {
        let header = notification.header();
        header.hwndFrom == self.0.0 && matches!(header.code, NM_CLICK | NM_RETURN)
    }
}

/// The progress of every file operation on the taskbar button of a window,
/// as File Explorer shows its copies. Without the taskbar's interface,
/// such as before Explorer runs, it shows nothing.
pub(crate) struct TaskbarProgress {
    window: Hwnd,
    taskbar: Option<ITaskbarList3>,
    /// What the button shows, as last sent, so a poll that changes nothing
    /// sends nothing; `None` until the first send.
    shown: Cell<Option<Taskbar>>,
}

impl TaskbarProgress {
    pub(crate) fn new(window: Hwnd) -> TaskbarProgress {
        // SAFETY: COM is initialized on this thread at start; the instance
        // is released when it drops.
        let taskbar: Option<ITaskbarList3> =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok();
        // SAFETY: HrInit is the call the interface needs before any other.
        let taskbar = taskbar.filter(|taskbar| unsafe { taskbar.HrInit() }.is_ok());
        TaskbarProgress {
            window,
            taskbar,
            shown: Cell::new(None),
        }
    }

    pub(crate) fn show(&self, state: Taskbar) {
        let Some(taskbar) = &self.taskbar else {
            return;
        };
        if self.shown.replace(Some(state)) == Some(state) {
            return;
        }
        let hwnd = self.window.0;
        // SAFETY: plain values on a window of this process; a failure
        // leaves the button as it was.
        unsafe {
            let _ = match state {
                Taskbar::None => taskbar.SetProgressState(hwnd, TBPF_NOPROGRESS),
                Taskbar::Moving => taskbar.SetProgressState(hwnd, TBPF_INDETERMINATE),
                Taskbar::Measured(measure) => {
                    taskbar.SetProgressState(hwnd, TBPF_NORMAL).and_then(|()| {
                        taskbar.SetProgressValue(hwnd, measure.done, measure.total.max(1))
                    })
                }
                Taskbar::Failed => taskbar
                    .SetProgressState(hwnd, TBPF_ERROR)
                    .and_then(|()| taskbar.SetProgressValue(hwnd, 1, 1)),
                Taskbar::Paused(measure) => {
                    taskbar.SetProgressState(hwnd, TBPF_PAUSED).and_then(|()| {
                        taskbar.SetProgressValue(hwnd, measure.done, measure.total.max(1))
                    })
                }
            };
        }
    }

    /// Forgets what the button shows, after Explorer made the button again
    /// (`TaskbarButtonCreated`), so the next [`Self::show`] sends it.
    pub(crate) fn forget(&self) {
        self.shown.set(None);
    }
}
