//! Windows Service Mode (SCM integration).
//!
//! When the binary is launched by the Service Control Manager (no `--console`
//! flag on Windows), `run_windows_service` registers a control handler and
//! blocks in `StartServiceCtrlDispatcherW`. The handler maps SCM control codes
//! onto engine callbacks:
//!
//! - `SERVICE_CONTROL_STOP` / `SERVICE_CONTROL_SHUTDOWN`: request shutdown,
//!   report `SERVICE_STOP_PENDING`, then `SERVICE_STOPPED` once the engine
//!   has restored EC AUTO and the worker thread joined.
//! - `SERVICE_CONTROL_POWEREVENT`: `PBT_APMSUSPEND` forces EC AUTO before the
//!   machine sleeps; `PBT_APMRESUMEAUTOMATIC` / `PBT_APMRESUMESUSPEND` replay
//!   persisted state and re-arm the fan curve.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::Ordering;
#[cfg(windows)]
use std::sync::{Mutex, OnceLock};

pub const SERVICE_NAME: &str = "ChromaStarSvc";

pub type RunFn = Box<
    dyn FnOnce(
            Arc<AtomicBool>,
            Box<dyn Fn() + Send + Sync>,
            Box<dyn Fn() + Send + Sync>,
        ) + Send
        + 'static,
>;

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;

    pub const SERVICE_ACCEPT_STOP: u32 = 0x1;
    pub const SERVICE_ACCEPT_SHUTDOWN: u32 = 0x4;
    pub const SERVICE_ACCEPT_POWEREVENT: u32 = 0x20;

    pub const SERVICE_STOPPED: u32 = 0x1;
    pub const SERVICE_STOP_PENDING: u32 = 0x3;
    pub const NO_ERROR: u32 = 0;

    pub const SERVICE_CONTROL_STOP: u32 = 0x1;
    pub const SERVICE_CONTROL_POWEREVENT: u32 = 0xD;
    pub const SERVICE_CONTROL_SHUTDOWN: u32 = 0x5;

    pub const PBT_APMSUSPEND: u32 = 0x4;
    pub const PBT_APMRESUMESUSPEND: u32 = 0x7;
    pub const PBT_APMRESUMEAUTOMATIC: u32 = 0x12;

    pub const SERVICE_WIN32_OWN_PROCESS: u32 = 0x10;
    pub const SERVICE_START_PENDING: u32 = 0x2;
    pub const ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: u32 = 1063;

    pub type DwServiceStatus = u32;
    pub type ServiceStatusHandle = *mut c_void;
    pub type HandlerExRoutine =
        Option<unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32>;

    #[repr(C)]
    pub struct ServiceStatus {
        pub dw_service_type: u32,
        pub dw_current_state: u32,
        pub dw_controls_accepted: u32,
        pub dw_wait_hint: u32,
        pub dw_check_point: u32,
        pub dw_win32_exit_code: u32,
        pub dw_service_specific_exit_code: u32,
        pub dw_check_point_count: u32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub fn StartServiceCtrlDispatcherW(
            service_table: *const ServiceTableEntryW,
        ) -> u32;
        pub fn RegisterServiceCtrlHandlerExW(
            name: *const u16,
            handler: HandlerExRoutine,
            context: *mut c_void,
        ) -> ServiceStatusHandle;
        pub fn SetServiceStatus(handle: ServiceStatusHandle, status: *const ServiceStatus) -> u32;
    }

    #[repr(C)]
    pub struct ServiceTableEntryW {
        pub service_name: *const u16,
        pub current_state: u32,
        pub win32_exit_code: u32,
        pub check_point: u32,
    }
}

#[cfg(windows)]
use win32::*;

#[cfg(windows)]
struct ServiceContext {
    status_handle: ServiceStatusHandle,
    shutdown: Arc<AtomicBool>,
    suspend_cb: Box<dyn Fn() + Send + Sync>,
    resume_cb: Box<dyn Fn() + Send + Sync>,
}

#[cfg(windows)]
static SERVICE_CTX: OnceLock<Mutex<Option<ServiceContext>>> = OnceLock::new();

#[cfg(windows)]
fn ctx() -> &'static Mutex<Option<ServiceContext>> {
    SERVICE_CTX.get_or_init(|| Mutex::new(None))
}

#[cfg(windows)]
unsafe extern "system" fn service_handler(
    control: u32,
    event: u32,
    _event_data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    let guard = ctx().lock().expect("service ctx poisoned");
    let Some(sc) = guard.as_ref() else {
        return NO_ERROR;
    };
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            sc.shutdown.store(true, Ordering::SeqCst);
            let mut status = ServiceStatus {
                dw_service_type: SERVICE_WIN32_OWN_PROCESS,
                dw_current_state: SERVICE_STOP_PENDING,
                dw_controls_accepted: SERVICE_ACCEPT_STOP
                    | SERVICE_ACCEPT_SHUTDOWN
                    | SERVICE_ACCEPT_POWEREVENT,
                dw_wait_hint: 3000,
                dw_check_point: 0,
                dw_win32_exit_code: 0,
                dw_service_specific_exit_code: 0,
                dw_check_point_count: 0,
            };
            unsafe { SetServiceStatus(sc.status_handle, &status) };
        }
        SERVICE_CONTROL_POWEREVENT => match event {
            PBT_APMSUSPEND => (sc.suspend_cb)(),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => (sc.resume_cb)(),
            _ => {}
        },
        _ => {}
    }
    NO_ERROR
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Blocks in the SCM dispatcher loop until the service stops. `run_fn` receives
/// the shutdown flag plus suspend/resume callbacks and must return once the
/// engine has shut down (EC AUTO restored, worker joined).
#[cfg(windows)]
pub fn run_windows_service(run_fn: RunFn) -> anyhow::Result<()> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let (suspend_cb, resume_cb): (Box<dyn Fn() + Send + Sync>, Box<dyn Fn() + Send + Sync>) =
        (Box::new(|| {}), Box::new(|| {}));
    {
        let mut guard = ctx().lock().expect("service ctx poisoned");
        *guard = Some(ServiceContext {
            status_handle: std::ptr::null_mut(),
            shutdown: Arc::clone(&shutdown),
            suspend_cb,
            resume_cb,
        });
    }

    let name = wide(SERVICE_NAME);
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(service_handler), std::ptr::null_mut()) };
    if handle.is_null() {
        return Err(anyhow::anyhow!("RegisterServiceCtrlHandlerExW failed"));
    }
    {
        let mut guard = ctx().lock().expect("service ctx poisoned");
        if let Some(sc) = guard.as_mut() {
            sc.status_handle = handle;
        }
    }

    let mut status = ServiceStatus {
        dw_service_type: SERVICE_WIN32_OWN_PROCESS,
        dw_current_state: SERVICE_START_PENDING,
        dw_controls_accepted: SERVICE_ACCEPT_STOP
            | SERVICE_ACCEPT_SHUTDOWN
            | SERVICE_ACCEPT_POWEREVENT,
        dw_wait_hint: 3000,
        dw_check_point: 0,
        dw_win32_exit_code: 0,
        dw_service_specific_exit_code: 0,
        dw_check_point_count: 0,
    };
    unsafe { SetServiceStatus(handle, &status) };

    let shutdown_for_run = Arc::clone(&shutdown);
    let run_thread = std::thread::Builder::new()
        .name("chromastar-run".into())
        .spawn(move || run_fn(shutdown_for_run, suspend_cb, resume_cb))
        .map_err(|e| anyhow::anyhow!("failed to spawn service run thread: {e}"))?;

    let table = [ServiceTableEntryW {
        service_name: name.as_ptr(),
        current_state: 0,
        win32_exit_code: 0,
        check_point: 0,
    }];
    let res = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    let dispatch_err = match res {
        NO_ERROR => None,
        ERROR_FAILED_SERVICE_CONTROLLER_CONNECT => {
            Some(anyhow::anyhow!("not launched by the Service Control Manager; use --console"))
        }
        other => Some(anyhow::anyhow!("StartServiceCtrlDispatcherW failed: {other}")),
    };

    let run_result = run_thread.join();
    let run_err = match run_result {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(anyhow::anyhow!(e)),
        Err(_) => Some(anyhow::anyhow!("service run thread panicked")),
    };

    status.dw_current_state = SERVICE_STOPPED;
    status.dw_win32_exit_code = 0;
    unsafe { SetServiceStatus(handle, &status) };

    if let Some(e) = dispatch_err.or(run_err) {
        return Err(e);
    }
    Ok(())
}

/// Non-Windows builds have no SCM; the caller should fall back to console mode.
#[cfg(not(windows))]
pub fn run_windows_service(_run_fn: RunFn) -> anyhow::Result<()> {
    Err(anyhow::anyhow!(
        "Windows Service mode requires Windows; run with --console instead"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_name_constant() {
        assert_eq!(SERVICE_NAME, "ChromaStarSvc");
    }

    #[cfg(not(windows))]
    #[test]
    fn stub_returns_error() {
        let err = run_windows_service(Box::new(|_, _, _| {})).unwrap_err();
        assert!(err.to_string().contains("--console"));
    }
}