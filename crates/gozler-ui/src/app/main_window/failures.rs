//! Carries out how the person learns of failed files, which
//! [`crate::core::file_operations::unseen`] decides.

use super::{FileOperations, Hwnd, MainWindow, Side, Timer, Words, win};
use crate::core::file_operations::unseen::{Moment, Tell};
use gozler_fileops::OperationId;

/// Between two looks at whether the person stopped typing or closed a menu.
const AGAIN_MS: u32 = 250;

impl MainWindow {
    /// Opens the page on the failed files, or notifies of them, when it is
    /// time to.
    pub(super) fn tell_failures(&self, hwnd: Hwnd) {
        let in_front = win::window::is_in_front(hwnd);
        let busy = !hwnd.is_enabled()
            || win::window::input_held()
            || Side::BOTH
                .into_iter()
                .any(|side| self.controls().panels.edits_name(side));
        if busy {
            win::window::note_press();
        }
        let tell = self.model.borrow_mut().tell_failures(Moment {
            in_front,
            busy,
            quiet: win::window::since_press(),
            page_open: false,
            runs: false,
        });
        if in_front && let Some(tray) = &mut self.created().work.borrow_mut().tray {
            tray.withdraw_failures();
        }
        if tell == Tell::Later {
            hwnd.set_timer(Timer::Failures.id(), AGAIN_MS);
        } else {
            hwnd.kill_timer(Timer::Failures.id());
        }
        match tell {
            Tell::Nothing | Tell::Later => {}
            Tell::Open(operations) => self.attend_page(operations),
            Tell::Notify => self.notify_failures(),
        }
        self.show_taskbar();
    }

    fn notify_failures(&self) {
        let [title, text] = {
            let (model, numbers) = (self.model.borrow(), self.numbers.borrow());
            model.failure_notification(&Words {
                strings: model.strings(),
                numbers: &*numbers,
                windows: &|code| win::error_text(&std::io::Error::from_raw_os_error(code as i32)),
            })
        };
        if let Some(tray) = &mut self.created().work.borrow_mut().tray {
            tray.notify_failures(&title, &text);
        }
    }

    /// A click on the notification. While a dialog is open, the window only
    /// comes to the front, and the page opens once the dialog closed.
    pub(super) fn open_notified(&self, hwnd: Hwnd) {
        let operations = (hwnd.is_enabled())
            .then(|| self.model.borrow_mut().take_notified())
            .flatten();
        self.show_window(hwnd);
        if let Some(operations) = operations {
            self.attend_page(operations);
        }
        self.tell_failures(hwnd);
    }

    /// Opens the page, or turns the open one, to what `operations` left.
    pub(super) fn attend_page(&self, operations: Vec<OperationId>) {
        if (self.file_operations.get()).is_some_and(FileOperations::make_page) {
            self.model.borrow_mut().attend_page(operations);
            self.refresh_operations();
        }
    }
}
