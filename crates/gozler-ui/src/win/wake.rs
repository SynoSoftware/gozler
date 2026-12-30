//! Wakes the main window from a request thread (DESIGN.md: window rule 5).

use super::Hwnd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// The message an [`OpenWaker`] posts; the window then drains the reply channel.
pub(crate) const WAKE: u32 = WM_APP;

// The private messages of the windows stand in this one list, so that no two
// have the same number.

/// Offers a key to the main window, or to a window that
/// [`own_keys`](super::window::own_keys) names
/// ([`KeyDown`](super::window::Message::KeyDown)).
pub(super) const KEY_DOWN: u32 = WAKE + 1;

/// A window posts itself this ([`Deferred`](super::window::Message::Deferred)).
pub(crate) const DEFERRED: u32 = WAKE + 2;

/// Tells the main window where a key moved the focus
/// ([`FocusMoved`](super::window::Message::FocusMoved)).
pub(super) const FOCUS_MOVED: u32 = WAKE + 3;

/// The tray icon sends this to its callback endpoint.
pub(super) const TRAY: u32 = WAKE + 4;

/// The file operations' queue posts this to the main window after an
/// operation's state changed.
pub(crate) const QUEUE_CHANGED: u32 = WAKE + 5;

/// Tells a dialog that a reply is ready
/// ([`Reply`](super::dialog::DialogMessage::Reply)).
pub(crate) const REPLY: u32 = WAKE + 6;

/// Offers a character to the main window
/// ([`Char`](super::window::Message::Char)).
pub(super) const CHAR: u32 = WAKE + 7;

pub(super) const MODIFIERS_CHANGED: u32 = WAKE + 8;

/// The viewer's area asks its Viewer to paint it; the Viewer answers 1 when
/// it painted.
pub(crate) const AREA_PAINT: u32 = WAKE + 9;

/// The viewer's area tells its Viewer that the left button went down; the
/// Viewer reads the pointer and Shift itself.
pub(crate) const AREA_CLICKED: u32 = WAKE + 10;

/// The presenter posts this to the main window when an update leaves marks
/// unpainted; the update it opens paints them.
pub(super) const PRESENT: u32 = WAKE + 11;

/// The viewer's area tells its Viewer of a double-click.
pub(crate) const AREA_DOUBLE_CLICKED: u32 = WAKE + 12;

/// The viewer's area tells its Viewer that it got the focus, so the Viewer
/// shows the caret again.
pub(crate) const AREA_FOCUSED: u32 = WAKE + 13;

/// A side of the compare window tells its window that it may have scrolled,
/// by any means, so the other side and the line numbers follow it.
pub(crate) const SIDE_SCROLLED: u32 = WAKE + 14;

/// SSD wear's Show asks the main window to show the selected folder in
/// Commander.
pub(crate) const WEAR_SHOW: u32 = WAKE + 15;

/// A [`Capture`](super::shortcut::Capture) posts this to its dialog for each
/// key pressed in the shortcut box, which
/// [`captured`](super::shortcut::captured) reads.
pub(super) const CAPTURED: u32 = WAKE + 16;

/// A delivery lifetime shared by workers and the window. Closing it before
/// HWND destruction prevents an admitted reply from reaching a reused handle.
#[derive(Clone)]
pub(crate) struct OpenWaker {
    window: isize,
    message: u32,
    open: Arc<Mutex<bool>>,
    /// Whether a message is posted that the window has not taken yet
    /// ([`Self::woken`]); one for each message, so a waiting WAKE does not
    /// hold back another.
    posted: Arc<AtomicBool>,
}

impl OpenWaker {
    #[cfg(test)]
    pub(crate) fn closed() -> Self {
        let waker = Self::new(Hwnd(HWND::default()));
        waker.close();
        waker
    }

    pub(crate) fn new(window: Hwnd) -> OpenWaker {
        OpenWaker::posting(window, WAKE)
    }

    /// Posts a pointer-free message. The owner must close this lifetime while
    /// its window is still valid, before destroying the HWND.
    pub(crate) fn posting(window: Hwnd, message: u32) -> OpenWaker {
        OpenWaker {
            window: window.0.0 as isize,
            message,
            open: Arc::new(Mutex::new(true)),
            posted: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A different message on the same delivery lifetime; closing either closes both.
    pub(crate) fn for_message(&self, message: u32) -> Self {
        Self {
            message,
            posted: Arc::new(AtomicBool::new(false)),
            ..self.clone()
        }
    }

    /// Runs `deliver`, which leaves a result for the window, and wakes the
    /// window, while the window is open. `deliver` returns whether it left
    /// one. A message the window has not taken yet wakes it for this result
    /// too, so a stream of results posts one message instead of one each;
    /// those messages go before input and paint, and kept both waiting.
    pub(crate) fn deliver(&self, deliver: impl FnOnce() -> bool) {
        self.while_open(|| {
            if deliver() && !self.posted.swap(true, Ordering::SeqCst) {
                // SAFETY: the delivery gate closes before HWND destruction;
                // this cross-thread post carries no pointer and never waits.
                let posted = unsafe {
                    PostMessageW(
                        Some(HWND(self.window as *mut _)),
                        self.message,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
                if posted.is_err() {
                    self.posted.store(false, Ordering::SeqCst);
                }
            }
        });
    }

    /// The window took this waker's message. Its handler calls this before
    /// it reads any result, so a result left while it reads posts again.
    pub(crate) fn woken(&self) {
        self.posted.store(false, Ordering::SeqCst);
    }

    /// Runs a bounded, nonblocking action before this lifetime closes. The
    /// action must not reenter the UI, because `close` waits for this gate.
    pub(crate) fn while_open(&self, action: impl FnOnce()) -> bool {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if !*open {
            return false;
        }
        action();
        true
    }

    pub(crate) fn close(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }
}

/// Sends the window what a paste or a drop still has to tell its source,
/// and wakes it to take that.
pub(crate) struct CompletionSender<T> {
    sender: mpsc::Sender<T>,
    waker: OpenWaker,
}

impl<T> CompletionSender<T> {
    pub(crate) fn new(waker: OpenWaker) -> (Self, mpsc::Receiver<T>) {
        let (sender, receiver) = mpsc::channel();
        (Self { sender, waker }, receiver)
    }

    pub(super) fn send(&self, completion: T) {
        if self.sender.send(completion).is_ok() {
            self.waker.deliver(|| true);
        }
    }
}

// Written out because a derived Clone would ask for a `T` that is Clone.
impl<T> Clone for CompletionSender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            waker: self.waker.clone(),
        }
    }
}
