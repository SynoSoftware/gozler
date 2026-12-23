//! The state of a Windows service and the program it runs, as the Service
//! Control Manager reports them. The client asks the state why the daemon's
//! pipe is missing; the window asks for the program before it replaces it,
//! and which services run in a process that holds a file, to stop them.

use core::mem::size_of;
use core::ptr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
    ERROR_SERVICE_REQUEST_TIMEOUT,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW,
    OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus,
    SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE,
    SERVICE_ACCEPT_STOP, SERVICE_ACTIVE, SERVICE_CONTROL_STOP, SERVICE_DISABLED,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_WIN32,
};

use crate::error::{WinError, last_error};
use crate::util::to_wide_nul;

/// What the Service Control Manager reports about one service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    /// No service has the name.
    NotInstalled,
    /// Stopped, with the start type disabled, so it cannot start.
    Disabled,
    Stopped,
    /// Starting, stopping, paused, or moving between those.
    Changing,
    Running,
}

/// The state of the service `name`. Needs no elevation, because Windows lets
/// every user query a service's status and configuration.
pub fn service_state(name: &str) -> Result<ServiceState, WinError> {
    let service = match open_service(name, SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG) {
        Ok(service) => service,
        Err(error) if error.code == ERROR_SERVICE_DOES_NOT_EXIST => {
            return Ok(ServiceState::NotInstalled);
        }
        Err(error) => return Err(error),
    };
    Ok(match current_state(&service)? {
        SERVICE_RUNNING => ServiceState::Running,
        SERVICE_STOPPED if config(&service, |config| config.dwStartType)? == SERVICE_DISABLED => {
            ServiceState::Disabled
        }
        SERVICE_STOPPED => ServiceState::Stopped,
        _ => ServiceState::Changing,
    })
}

/// `dwCurrentState` of `service`, which is open with `SERVICE_QUERY_STATUS`.
fn current_state(service: &ScHandle) -> Result<u32, WinError> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service` is open with SERVICE_QUERY_STATUS; `status` is a live
    // out param.
    if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
        return Err(last_error("QueryServiceStatus"));
    }
    Ok(status.dwCurrentState)
}

/// A service that runs in a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningService {
    pub process: u32,
    /// The name that [`stop_service`] takes.
    pub name: String,
    pub display_name: String,
    /// Whether the service lets anyone stop it; some of Windows' own do not.
    pub accepts_stop: bool,
}

/// Every running service. Needs no elevation.
///
/// # Errors
///
/// [`WinError`] when the Service Control Manager refuses the list.
pub fn running_services() -> Result<Vec<RunningService>, WinError> {
    // EnumServicesStatusExW documents 256 KiB as the most it takes at once;
    // a longer list comes in parts.
    const BYTES: usize = 256 * 1024;
    let manager = open_manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
    let mut buffer = vec![0u64; BYTES / size_of::<u64>()];
    let mut services = Vec::new();
    let mut resume = 0u32;
    loop {
        let (mut needed, mut returned) = (0u32, 0u32);
        // SAFETY: `manager` is open with the rights the call asks for;
        // `buffer` is live, aligned for the structure and `BYTES` long; the
        // counts are live out params; a null group lists every service.
        let ok = unsafe {
            EnumServicesStatusExW(
                manager.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                buffer.as_mut_ptr().cast(),
                BYTES as u32,
                &mut needed,
                &mut returned,
                &mut resume,
                ptr::null(),
            )
        };
        let error = (ok == 0).then(|| last_error("EnumServicesStatusExW"));
        if let Some(error) = &error
            && (error.code != ERROR_MORE_DATA || returned == 0)
        {
            return Err(error.clone());
        }
        // SAFETY: the call wrote `returned` structures at the start of
        // `buffer`, which is aligned for them.
        let listed = unsafe {
            core::slice::from_raw_parts(
                buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                returned as usize,
            )
        };
        services.extend(listed.iter().map(|service| {
            let status = &service.ServiceStatusProcess;
            RunningService {
                process: status.dwProcessId,
                // SAFETY: the call wrote both names into `buffer`, which is
                // still live, each ending in NUL.
                name: unsafe { text_at(service.lpServiceName) },
                // SAFETY: as above.
                display_name: unsafe { text_at(service.lpDisplayName) },
                accepts_stop: status.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
            }
        }));
        if error.is_none() {
            return Ok(services);
        }
    }
}

/// Stops the service `name` and waits until it has, `wait` at most. A
/// service that has stopped already is a success. Needs an elevated token
/// for most services.
///
/// # Errors
///
/// `ERROR_DEPENDENT_SERVICES_RUNNING` while other services need it,
/// `ERROR_SERVICE_REQUEST_TIMEOUT` when it does not stop in time, or the
/// error of the refusal.
pub fn stop_service(name: &str, wait: Duration) -> Result<(), WinError> {
    let service = open_service(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service` is open with SERVICE_STOP; `status` is a live out
    // param.
    if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
        let error = last_error("ControlService (stop)");
        if error.code != ERROR_SERVICE_NOT_ACTIVE {
            return Err(error);
        }
    }
    let started = Instant::now();
    while current_state(&service)? != SERVICE_STOPPED {
        if started.elapsed() >= wait {
            return Err(WinError {
                code: ERROR_SERVICE_REQUEST_TIMEOUT,
                context: "stop_service",
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Whether this process may stop the service `name`. The service's own
/// permissions decide it, not those of the process it runs in: a service
/// that Windows runs for the signed-in person has a process that the person
/// may open, and only an administrator may stop it.
#[must_use]
pub fn may_stop_service(name: &str) -> bool {
    open_service(name, SERVICE_STOP).is_ok()
}

/// The program the service `name` runs, without its arguments. Needs no
/// elevation, as [`service_state`] does not.
pub fn service_program(name: &str) -> Result<PathBuf, WinError> {
    let service = open_service(name, SERVICE_QUERY_CONFIG)?;
    let command_line = config(&service, |config| {
        // SAFETY: QueryServiceConfigW wrote the command line into the
        // buffer that `config` keeps alive during this call, ending in NUL.
        unsafe { text_at(config.lpBinaryPathName) }
    })?;
    Ok(PathBuf::from(program_of(&command_line)))
}

/// The program of a service's command line: the quoted path at its start,
/// else the text before its first space, which is where Windows looks
/// first for an unquoted path.
fn program_of(command_line: &str) -> &str {
    match command_line.strip_prefix('"') {
        Some(rest) => rest.split_once('"').map_or(rest, |(program, _)| program),
        None => command_line
            .split_once(' ')
            .map_or(command_line, |(program, _)| program),
    }
}

/// The text at `text`.
///
/// # Safety
///
/// `text` points to UTF-16 units that end in NUL and stay live and unchanged
/// during the call.
unsafe fn text_at(text: *const u16) -> String {
    // SAFETY: the caller promises a NUL, and no unit after it is read.
    let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    // SAFETY: the `length` units before that NUL are live.
    String::from_utf16_lossy(unsafe { core::slice::from_raw_parts(text, length) })
}

/// Opens the Service Control Manager of the local computer with `access`.
fn open_manager(access: u32) -> Result<ScHandle, WinError> {
    // SAFETY: null machine and database names select the local active
    // services database.
    let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), access) };
    if manager.is_null() {
        return Err(last_error("OpenSCManagerW"));
    }
    Ok(ScHandle(manager))
}

/// Opens the service `name` on the local computer with `access`.
fn open_service(name: &str, access: u32) -> Result<ScHandle, WinError> {
    let manager = open_manager(SC_MANAGER_CONNECT)?;
    let wide = to_wide_nul(name);
    // SAFETY: `manager` is open; `wide` is a NUL-terminated service name.
    let service = unsafe { OpenServiceW(manager.0, wide.as_ptr(), access) };
    if service.is_null() {
        return Err(last_error("OpenServiceW"));
    }
    Ok(ScHandle(service))
}

/// What `read` takes from the configuration of `service`, which is open
/// with `SERVICE_QUERY_CONFIG`.
fn config<T>(
    service: &ScHandle,
    read: impl FnOnce(&QUERY_SERVICE_CONFIGW) -> T,
) -> Result<T, WinError> {
    // QueryServiceConfigW documents 8 KiB as the largest configuration it
    // returns. `u64` elements align the buffer for QUERY_SERVICE_CONFIGW.
    const BYTES: usize = 8 * 1024;
    let mut buffer = vec![0u64; BYTES / size_of::<u64>()];
    let mut needed = 0u32;
    // SAFETY: `service` is open with SERVICE_QUERY_CONFIG; `buffer` is live,
    // writable, aligned for QUERY_SERVICE_CONFIGW and `BYTES` long; `needed`
    // is a live out param.
    let ok = unsafe {
        QueryServiceConfigW(
            service.0,
            buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
            BYTES as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(last_error("QueryServiceConfigW"));
    }
    // SAFETY: the call succeeded, so the buffer starts with the
    // QUERY_SERVICE_CONFIGW it wrote, whose strings point into the buffer.
    Ok(read(unsafe {
        &*buffer.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()
    }))
}

/// A Service Control Manager handle, closed on drop.
struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: this module opened the handle, and drop closes it once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::{ServiceState, program_of, service_state};

    /// A missing service is a state, not an error, so gozler prints how to
    /// install the service instead of "could not find out why".
    #[test]
    fn a_service_that_does_not_exist_is_not_installed() {
        assert_eq!(
            service_state("gozler-test-no-such-service").expect("the SCM answers any user"),
            ServiceState::NotInstalled
        );
    }

    /// The setup installs into Program Files, so a path cut at its first
    /// space would name a program that does not exist.
    #[test]
    fn the_program_is_the_quoted_path_before_the_arguments() {
        assert_eq!(
            program_of(r#""C:\Program Files\Gozler\gozlerd.exe" run --service"#),
            r"C:\Program Files\Gozler\gozlerd.exe"
        );
        assert_eq!(
            program_of(r"C:\Gozler\gozlerd.exe run --service"),
            r"C:\Gozler\gozlerd.exe"
        );
    }
}
