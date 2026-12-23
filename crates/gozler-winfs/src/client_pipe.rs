//! The client's end of a named pipe, read overlapped, so a wait for the
//! server's reply wakes the moment its bytes arrive and still ends at a time
//! the caller chooses. `gozler-client` waits for gozlerd's replies through it.

mod listener;

pub use listener::Listener;

use core::mem::zeroed;
use core::ptr;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_PIPE_NOT_CONNECTED,
    ERROR_WRITE_FAULT, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, ReadFile, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE};

use crate::error::{WinError, last_error};
use crate::util::to_wide_nul;

/// An open end of a named pipe: a client's, or the one that a [`Listener`]
/// gives.
pub struct ClientPipe {
    handle: OwnedHandle,
    /// Set when the pending read completes.
    read_done: OwnedHandle,
    /// Set when a write completes.
    write_done: OwnedHandle,
    /// Boxed so that its address stays fixed while a read is pending.
    overlapped: Box<OVERLAPPED>,
    buffer: Box<[u8]>,
    pending: bool,
}

// SAFETY: the handles are kernel objects that any thread may use, and the
// OVERLAPPED names only this pipe's own event. A read still pending when
// the thread that started it exits ends as aborted, which `read` returns as
// an error; its buffer and OVERLAPPED live in boxes until `Drop` sees it end.
unsafe impl Send for ClientPipe {}

fn event() -> Result<OwnedHandle, WinError> {
    // SAFETY: a manual-reset event with no name or security attributes.
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if event.is_null() {
        return Err(last_error("CreateEventW"));
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

/// Whether a failed read or write means that the server closed the pipe.
fn closed(error: &WinError) -> bool {
    error.code == ERROR_BROKEN_PIPE || error.code == ERROR_PIPE_NOT_CONNECTED
}

/// Waits up to `wait` for an instance of the pipe `name` to be free, so a
/// client that found every instance busy opens one the moment the server
/// makes it. Returns `false` when the time passed first, or at once when no
/// pipe of that name exists.
pub fn wait_for_pipe(name: &str, wait: Duration) -> bool {
    let name = to_wide_nul(name);
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { WaitNamedPipeW(name.as_ptr(), milliseconds(wait)) != 0 }
}

/// `wait` as a timeout for a Win32 wait, which never reads as `INFINITE`.
fn milliseconds(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis()).unwrap_or(INFINITE - 1)
}

impl ClientPipe {
    /// Opens the pipe `name`, whose reads return at most `buffer` bytes.
    ///
    /// The pipe is opened at the identification level, so the server can
    /// tell which user is asking but cannot act as that user. That level
    /// does not authenticate the server;
    /// [`pipe_server_is_trusted`](crate::pipe_server_is_trusted) does.
    ///
    /// # Errors
    /// Fails with the Win32 code of the open: `ERROR_FILE_NOT_FOUND` when no
    /// pipe of that name exists, `ERROR_PIPE_BUSY` when every instance is in
    /// use ([`wait_for_pipe`] waits for one).
    pub fn open(name: &str, buffer: usize) -> Result<ClientPipe, WinError> {
        let name = to_wide_nul(name);
        // SAFETY: `name` is NUL-terminated and outlives the call; no security
        // attributes and no template are supplied.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateFileW (pipe)"));
        }
        // SAFETY: a new handle that nothing else owns.
        ClientPipe::over(unsafe { OwnedHandle::from_raw_handle(handle) }, buffer)
    }

    /// An end of a pipe that `handle` opened overlapped.
    fn over(handle: OwnedHandle, buffer: usize) -> Result<ClientPipe, WinError> {
        Ok(ClientPipe {
            handle,
            read_done: event()?,
            write_done: event()?,
            // SAFETY: OVERLAPPED is plain data, valid when zeroed.
            overlapped: Box::new(unsafe { zeroed() }),
            buffer: vec![0; buffer].into_boxed_slice(),
            pending: false,
        })
    }

    /// Writes all of `bytes`, and returns once the pipe holds them.
    pub fn write_all(&self, bytes: &[u8]) -> Result<(), WinError> {
        let handle = self.handle.as_raw_handle();
        let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        let mut written = 0u32;
        // SAFETY: `bytes` and `overlapped` outlive the write, which
        // `GetOverlappedResult` waits for before they go out of scope.
        unsafe {
            let mut overlapped: OVERLAPPED = zeroed();
            overlapped.hEvent = self.write_done.as_raw_handle();
            if WriteFile(
                handle,
                bytes.as_ptr(),
                len,
                ptr::null_mut(),
                &mut overlapped,
            ) == 0
            {
                let error = last_error("WriteFile (pipe)");
                if error.code != ERROR_IO_PENDING {
                    return Err(error);
                }
            }
            if GetOverlappedResult(handle, &overlapped, &mut written, 1) == 0 {
                return Err(last_error("WriteFile (pipe)"));
            }
        }
        // A byte-mode pipe completes a write only once it holds every byte.
        if written as usize != bytes.len() {
            return Err(WinError {
                code: ERROR_WRITE_FAULT,
                context: "WriteFile (pipe)",
            });
        }
        Ok(())
    }

    /// Waits up to `wait` for the server's next bytes and returns them. An
    /// empty slice means the server closed the pipe. `None` means nothing
    /// arrived in that time; the read stays pending, so bytes that arrive
    /// before the next call are kept for it.
    pub fn read(&mut self, wait: Duration) -> Result<Option<&[u8]>, WinError> {
        let handle = self.handle.as_raw_handle();
        if !self.pending {
            // SAFETY: OVERLAPPED is plain data, valid when zeroed.
            *self.overlapped = unsafe { zeroed() };
            self.overlapped.hEvent = self.read_done.as_raw_handle();
            let len = u32::try_from(self.buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the buffer and the OVERLAPPED are boxed, so they stay
            // at their addresses until the read completes, which `Drop`
            // waits for. ReadFile resets the event when the read starts.
            let ok = unsafe {
                ReadFile(
                    handle,
                    self.buffer.as_mut_ptr(),
                    len,
                    ptr::null_mut(),
                    &mut *self.overlapped,
                )
            };
            if ok == 0 {
                let error = last_error("ReadFile (pipe)");
                if closed(&error) {
                    return Ok(Some(&[]));
                }
                if error.code != ERROR_IO_PENDING {
                    return Err(error);
                }
            }
            self.pending = true;
        }
        let mut read = 0u32;
        // SAFETY: the pending read of this handle and OVERLAPPED; the call
        // waits for its event and then only reads the OVERLAPPED.
        let ok = unsafe {
            GetOverlappedResultEx(handle, &*self.overlapped, &mut read, milliseconds(wait), 0)
        };
        if ok == 0 {
            let error = last_error("ReadFile (pipe)");
            if error.code == WAIT_TIMEOUT || error.code == ERROR_IO_INCOMPLETE {
                return Ok(None);
            }
            self.pending = false;
            return if closed(&error) {
                Ok(Some(&[]))
            } else {
                Err(error)
            };
        }
        self.pending = false;
        let len = (read as usize).min(self.buffer.len());
        Ok(Some(&self.buffer[..len]))
    }
}

impl AsHandle for ClientPipe {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        self.handle.as_handle()
    }
}

impl Drop for ClientPipe {
    fn drop(&mut self) {
        if self.pending {
            let handle = self.handle.as_raw_handle();
            let mut read = 0u32;
            // SAFETY: the pending read of this handle and OVERLAPPED. A
            // cancelled read still completes, and only then may its buffer
            // go, so the second call waits for it.
            unsafe {
                CancelIoEx(handle, &*self.overlapped);
                GetOverlappedResult(handle, &*self.overlapped, &mut read, 1);
            }
        }
    }
}
