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

    pub type ServiceStatusHandle = *mut c_void;
    pub type HandlerExRoutine =
        Option<unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32>;

    #[repr(C)]
    pub struct ServiceStatus {
        pub dw_service_type: u32,
        pub dw_current_state: u32,
        pub dw_controls_accepted: u32,
        pub dw_win32_exit_code: u32,
        pub dw_service_specific_exit_code: u32,
        pub dw_check_point: u32,
        pub dw_wait_hint: u32,
    }

    #[repr(C)]
    pub struct ServiceTableEntryW {
        pub service_name: *const u16,
        pub service_proc: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub fn StartServiceCtrlDispatcherW(
            service_table: *const ServiceTableEntryW,
        ) -> i32;
        pub fn RegisterServiceCtrlHandlerExW(
            name: *const u16,
            handler: HandlerExRoutine,
            context: *mut c_void,
        ) -> ServiceStatusHandle;
        pub fn SetServiceStatus(handle: ServiceStatusHandle, status: *const ServiceStatus) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetLastError() -> u32;
    }
}

#[cfg(windows)]
use win32::*;

#[cfg(windows)]
pub const SERVICE_RUNNING: u32 = 0x4;

#[cfg(windows)]
struct ServiceContext {
    status_handle: ServiceStatusHandle,
    shutdown: Arc<AtomicBool>,
    suspend_cb: Arc<dyn Fn() + Send + Sync>,
    resume_cb: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(windows)]
unsafe impl Send for ServiceContext {}

#[cfg(windows)]
static SERVICE_CTX: OnceLock<Mutex<Option<ServiceContext>>> = OnceLock::new();

#[cfg(windows)]
static PENDING_RUN_FN: OnceLock<Mutex<Option<RunFn>>> = OnceLock::new();

#[cfg(windows)]
fn ctx() -> &'static Mutex<Option<ServiceContext>> {
    SERVICE_CTX.get_or_init(|| Mutex::new(None))
}

#[cfg(windows)]
fn pending_run_fn() -> &'static Mutex<Option<RunFn>> {
    PENDING_RUN_FN.get_or_init(|| Mutex::new(None))
}

#[cfg(windows)]
unsafe extern "system" fn service_handler(
    control: u32,
    event: u32,
    _event_data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    let mut power_cb: Option<Arc<dyn Fn() + Send + Sync>> = None;
    {
        let guard = ctx().lock().expect("service ctx poisoned");
        let Some(sc) = guard.as_ref() else {
            return NO_ERROR;
        };
        match control {
            SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
                sc.shutdown.store(true, Ordering::SeqCst);
                let status = ServiceStatus {
                    dw_service_type: SERVICE_WIN32_OWN_PROCESS,
                    dw_current_state: SERVICE_STOP_PENDING,
                    dw_controls_accepted: SERVICE_ACCEPT_STOP
                        | SERVICE_ACCEPT_SHUTDOWN
                        | SERVICE_ACCEPT_POWEREVENT,
                    dw_win32_exit_code: 0,
                    dw_service_specific_exit_code: 0,
                    dw_check_point: 0,
                    dw_wait_hint: 3000,
                };
                unsafe { SetServiceStatus(sc.status_handle, &status) };
            }
            SERVICE_CONTROL_POWEREVENT => match event {
                PBT_APMSUSPEND => power_cb = Some(Arc::clone(&sc.suspend_cb)),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    power_cb = Some(Arc::clone(&sc.resume_cb))
                }
                _ => {}
            },
            _ => {}
        }
    }
    if let Some(cb) = power_cb {
        cb();
    }
    NO_ERROR
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let name = wide(SERVICE_NAME);
    let handle = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(service_handler), std::ptr::null_mut());
    if handle.is_null() {
        return;
    }

    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let mut guard = ctx().lock().expect("service ctx poisoned");
        *guard = Some(ServiceContext {
            status_handle: handle,
            shutdown: Arc::clone(&shutdown),
            suspend_cb: Arc::new(|| {}),
            resume_cb: Arc::new(|| {}),
        });
    }

    let mut status = ServiceStatus {
        dw_service_type: SERVICE_WIN32_OWN_PROCESS,
        dw_current_state: SERVICE_START_PENDING,
        dw_controls_accepted: SERVICE_ACCEPT_STOP
            | SERVICE_ACCEPT_SHUTDOWN
            | SERVICE_ACCEPT_POWEREVENT,
        dw_win32_exit_code: 0,
        dw_service_specific_exit_code: 0,
        dw_check_point: 0,
        dw_wait_hint: 3000,
    };
    SetServiceStatus(handle, &status);

    status.dw_current_state = SERVICE_RUNNING;
    status.dw_check_point = 0;
    SetServiceStatus(handle, &status);

    let run_fn = pending_run_fn()
        .lock()
        .expect("pending run fn poisoned")
        .take();
    if let Some(run_fn) = run_fn {
        run_fn(Arc::clone(&shutdown), Box::new(|| {}), Box::new(|| {}));
    }

    status.dw_current_state = SERVICE_STOPPED;
    SetServiceStatus(handle, &status);
}

/// Blocks in the SCM dispatcher loop until the service stops. `run_fn` receives
/// the shutdown flag plus suspend/resume callbacks and must return once the
/// engine has shut down (EC AUTO restored, worker joined).
#[cfg(windows)]
pub fn run_windows_service(run_fn: RunFn) -> anyhow::Result<()> {
    *pending_run_fn()
        .lock()
        .expect("pending run fn poisoned") = Some(run_fn);

    let name = wide(SERVICE_NAME);
    let table = [
        ServiceTableEntryW {
            service_name: name.as_ptr(),
            service_proc: Some(service_main),
        },
        ServiceTableEntryW {
            service_name: std::ptr::null(),
            service_proc: None,
        },
    ];
    let res = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if res == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_FAILED_SERVICE_CONTROLLER_CONNECT {
            return Err(anyhow::anyhow!(
                "not launched by the Service Control Manager; use --console"
            ));
        }
        return Err(anyhow::anyhow!("StartServiceCtrlDispatcherW failed: {}", err));
    }
    Ok(())
}

/// Registers suspend/resume callbacks for SCM `SERVICE_CONTROL_POWEREVENT`.
#[cfg(windows)]
pub fn register_power_callbacks(
    suspend: Box<dyn Fn() + Send + Sync>,
    resume: Box<dyn Fn() + Send + Sync>,
) {
    let mut guard = ctx().lock().expect("service ctx poisoned");
    if let Some(sc) = guard.as_mut() {
        sc.suspend_cb = Arc::from(suspend);
        sc.resume_cb = Arc::from(resume);
    }
}

/// Non-Windows builds have no SCM; power callbacks are no-ops.
#[cfg(not(windows))]
pub fn register_power_callbacks(
    _suspend: Box<dyn Fn() + Send + Sync>,
    _resume: Box<dyn Fn() + Send + Sync>,
) {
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