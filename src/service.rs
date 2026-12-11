use anyhow::{Context, Result};
use std::{ffi::OsString, path::{Path, PathBuf}, time::{Duration, Instant}};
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
    let stop = tx.clone();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            tx.send_replace(true);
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
        let lock = crate::config::acquire(&path)?;
        crate::diagnostics::initialize(&path)?;
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(crate::web::run(&path, stop, async move {
            if !*rx.borrow() { let _ = rx.changed().await; }
        }, |url| {
            crate::config::record_url(&lock, url)?;
            handle.set_service_status(status(ServiceState::Running, 0))?;
            Ok(())
        }, || {
            handle.set_service_status(status(ServiceState::StopPending, 0))?;
            lock.set_len(0)?;
            Ok(())
        }, None, crate::web::Mode::Service));
        drop(runtime);
        result
    })();
    if let Err(ref e) = result { tracing::error!(error = %e, "service failed"); write_error(e); }
    let code = if result.is_ok() { 0 } else { 1 };
    handle.set_service_status(status(ServiceState::Stopped, code))?;
    result
}

pub fn install(path: &Path) -> Result<()> {
    use windows_service::{service::{ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType},
        service_manager::{ServiceManager, ServiceManagerAccess}};
    // Require a preconfigured protected location and a deliberately elevated caller.
    // The service runs as LocalService, never LocalSystem.
    crate::config::Config::load(path)?.validate_service_port()?;
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .context("install-service requires an elevated administrator terminal")?;
    let info = ServiceInfo {
        name: NAME.into(), display_name: "Process Monitor".into(), service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand, error_control: ServiceErrorControl::Normal,
        executable_path: std::env::current_exe()?,
        launch_arguments: vec!["service".into(), path.as_os_str().to_owned()],
        dependencies: vec![], account_name: Some(r"NT AUTHORITY\LocalService".into()), account_password: None,
    };
    let service = manager.create_service(&info, ServiceAccess::CHANGE_CONFIG)?;
    service.set_description("Local process supervisor (LocalService)")?;
    println!("Service registered. Grant LocalService access to the config, log directory and managed applications before starting in Services.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    use windows_service::{service::ServiceAccess, service_manager::{ServiceManager, ServiceManagerAccess}};
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)?;
    if service.query_status()?.current_state != ServiceState::Stopped {
        if service.query_status()?.current_state != ServiceState::StopPending { service.stop()?; }
        let deadline = Instant::now() + Duration::from_secs(30);
        while service.query_status()?.current_state != ServiceState::Stopped {
            anyhow::ensure!(Instant::now() < deadline, "service did not stop");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    service.delete()?;
    println!("Service removed. Configuration and logs retained.");
    Ok(())
}
