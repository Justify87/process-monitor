use anyhow::{Context, Result};
use std::{ffi::OsString, path::PathBuf, time::Duration};
use windows_service::{
    define_windows_service,
    service::{ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType},
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};
const NAME: &str = "ProcessMonitor";
define_windows_service!(ffi_service_main, service_main);

pub fn dispatch() -> Result<()> {
    service_dispatcher::start(NAME, ffi_service_main)?;
    Ok(())
}

fn service_main(_: Vec<OsString>) {
    let _ = run_service();
}

fn write_error(e: &anyhow::Error) {
    if let Some(path) = std::env::args_os().nth(2).map(PathBuf::from) {
        let _ = std::fs::write(path.with_extension("error.log"), format!("{e:#}\n"));
    }
}

fn status(state: ServiceState, code: u32) -> ServiceStatus {
    let pending = matches!(state, ServiceState::StartPending | ServiceState::StopPending);
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running { ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN } else { ServiceControlAccept::empty() },
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: if pending { 1 } else { 0 },
        wait_hint: if pending { Duration::from_secs(20) } else { Duration::ZERO },
        process_id: None,
    }
}

fn run_service() -> Result<()> {
    let (tx, mut rx) = tokio::sync::watch::channel(false);
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = tx.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let handle = service_control_handler::register(NAME, handler)
        .map_err(anyhow::Error::from).inspect_err(write_error)?;
    handle.set_service_status(status(ServiceState::StartPending, 0))
        .map_err(anyhow::Error::from).inspect_err(write_error)?;
    let result = (|| -> Result<()> {
        let path = PathBuf::from(std::env::args_os().nth(2).context("missing config path")?);
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(crate::web::run(&path, async move {
            if !*rx.borrow() { let _ = rx.changed().await; }
        }, || {
            handle.set_service_status(status(ServiceState::Running, 0))?;
            Ok(())
        }, || {
            handle.set_service_status(status(ServiceState::StopPending, 0))?;
            Ok(())
        }));
        drop(runtime);
        result
    })();
    if let Err(ref e) = result { write_error(e); }
    let code = if result.is_ok() { 0 } else { 1 };
    handle.set_service_status(status(ServiceState::Stopped, code))?;
    result
}
