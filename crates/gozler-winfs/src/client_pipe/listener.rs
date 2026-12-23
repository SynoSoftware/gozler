//! The server's end of a pipe for one client, a process that this one started
//! as administrator.

use core::mem::zeroed;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
    INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::GetProcessId;

use super::{ClientPipe, milliseconds};
use crate::error::{WinError, last_error};
use crate::pipe_sd::administrators_pipe_security;
use crate::util::to_wide_nul;

/// The only instance of a new pipe, which nobody has opened yet.
pub struct Listener {
    /// `None` once a process has it.
    pipe: Option<ClientPipe>,
    /// Boxed so that its address stays fixed while a connect is pending.
    connect: Box<OVERLAPPED>,
    pending: bool,
}

// SAFETY: as for `ClientPipe`: the OVERLAPPED names only this pipe's own
// event, and lives in a box until `Drop` sees a pending connect end.
unsafe impl Send for Listener {}

impl Listener {
    /// Creates the pipe `name`, which only a process with administrator
    /// rights can open. Its reads return at most `buffer` bytes.
    ///
    /// # Errors
    /// Fails when another program has a pipe of that name already.
    pub fn new(name: &str, buffer: usize) -> Result<Listener, WinError> {
        let security = administrators_pipe_security()?;
        let name = to_wide_nul(name);
        // SAFETY: `name` is NUL-terminated, and it and `security` outlive the
        // call, which only reads them.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                buffer as u32,
                buffer as u32,
                0,
                security.attributes_ptr().cast::<SECURITY_ATTRIBUTES>(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateNamedPipeW"));
        }
        // SAFETY: a new handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Listener {
            pipe: Some(ClientPipe::over(handle, buffer)?),
            // SAFETY: OVERLAPPED is plain data, valid when zeroed.
            connect: Box::new(unsafe { zeroed() }),
            pending: false,
        })
    }

    /// Waits up to `wait` for `process` to open the pipe, and gives its pipe
    /// once it did. Any other process that opens it is disconnected.
    ///
    /// # Panics
    /// When it already gave the pipe.
    pub fn accept(
        &mut self,
        process: BorrowedHandle<'_>,
        wait: Duration,
    ) -> Result<Option<ClientPipe>, WinError> {
        let pipe = self.pipe.as_ref().expect("the pipe is given once");
        let handle = pipe.handle.as_raw_handle();
        if !self.pending {
            // SAFETY: OVERLAPPED is plain data, valid when zeroed.
            *self.connect = unsafe { zeroed() };
            self.connect.hEvent = pipe.read_done.as_raw_handle();
            // SAFETY: the OVERLAPPED is boxed, so it stays at its address
            // until the connect completes, which `Drop` waits for.
            if unsafe { ConnectNamedPipe(handle, &mut *self.connect) } == 0 {
                let error = last_error("ConnectNamedPipe");
                match error.code {
                    ERROR_IO_PENDING => self.pending = true,
                    ERROR_PIPE_CONNECTED => {}
                    // A process opened the pipe and left again.
                    ERROR_NO_DATA => {
                        disconnect(handle);
                        return Ok(None);
                    }
                    _ => return Err(error),
                }
            }
        }
        if self.pending {
            let mut none = 0u32;
            // SAFETY: the pending connect of this handle and OVERLAPPED; the
            // call waits for its event and then only reads the OVERLAPPED.
            let connected = unsafe {
                GetOverlappedResultEx(handle, &*self.connect, &mut none, milliseconds(wait), 0)
            };
            if connected == 0 {
                let error = last_error("ConnectNamedPipe");
                if error.code == WAIT_TIMEOUT || error.code == ERROR_IO_INCOMPLETE {
                    return Ok(None);
                }
                self.pending = false;
                return Err(error);
            }
            self.pending = false;
        }
        let mut client = 0u32;
        // SAFETY: `handle` is a live server end, `process` a live process
        // handle, which keeps its ID from going to another process, and
        // `client` a live out param.
        let is_process = unsafe {
            GetNamedPipeClientProcessId(handle, &mut client) != 0
                && client == GetProcessId(process.as_raw_handle())
        };
        if is_process {
            return Ok(self.pipe.take());
        }
        disconnect(handle);
        Ok(None)
    }
}

/// Ends the connection of the server end `handle`, so another process can
/// open the pipe.
fn disconnect(handle: RawHandle) {
    // SAFETY: `handle` is a live server end of a pipe.
    unsafe { DisconnectNamedPipe(handle) };
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(pipe) = self.pipe.as_ref().filter(|_| self.pending) {
            let handle = pipe.handle.as_raw_handle();
            let mut none = 0u32;
            // SAFETY: the pending connect of this handle and OVERLAPPED. A
            // cancelled connect still completes, and only then may the
            // OVERLAPPED go, so the second call waits for it.
            unsafe {
                CancelIoEx(handle, &*self.connect);
                GetOverlappedResult(handle, &*self.connect, &mut none, 1);
            }
        }
    }
}
