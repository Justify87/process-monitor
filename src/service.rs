use anyhow::{Context, Result, ensure};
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
        crate::service_security::verify_runtime(&path, crate::service_security::LOCAL_SERVICE)?;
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

use windows_service::{service::{Service, ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType},
    service_manager::{ServiceManager, ServiceManagerAccess}};

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access).context("open Windows Service Control Manager")
}
fn missing(e: &windows_service::Error) -> bool {
    matches!(e, windows_service::Error::Winapi(e) if e.raw_os_error() == Some(1060))
}
fn command_parts(command: &std::ffi::OsStr) -> Result<Vec<OsString>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
    let text: Vec<u16> = command.encode_wide().chain(Some(0)).collect();
    let mut count = 0;
    let ptr = unsafe { CommandLineToArgvW(text.as_ptr(), &mut count) };
    ensure!(!ptr.is_null() && count >= 0, "parse registered service command");
    let values = unsafe {
        let mut values = Vec::new();
        for index in 0..count as usize {
            let value = *ptr.add(index);
            let mut len = 0;
            while *value.add(len) != 0 { len += 1; }
            values.push(OsString::from_wide(std::slice::from_raw_parts(value, len)));
        }
        LocalFree(ptr.cast());
        values
    };
    Ok(values)
}

fn owned(service: &Service) -> Result<()> {
    let config = service.query_config()?;
    let expected = vec![crate::service_security::image()?.into_os_string(),
        OsString::from("service"), crate::service_security::config()?.into_os_string()];
    ensure!(config.service_type == ServiceType::OWN_PROCESS
        && config.account_name.as_ref().is_some_and(|a| a.eq_ignore_ascii_case(r"NT AUTHORITY\LocalService"))
        && command_parts(config.executable_path.as_os_str())? == expected,
        "Existing ProcessMonitor service is not this protected installation. No changes were made. Inspect the existing service in Windows Services.");
    let _guard = crate::service_security::protected(&crate::service_security::image()?)?;
    Ok(())
}

pub fn install(source: Option<&Path>) -> Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .context("service setup requires an elevated administrator")?;
    match manager.open_service(NAME, ServiceAccess::QUERY_CONFIG) {
        Ok(_) => anyhow::bail!("A ProcessMonitor service already exists; it was not replaced"),
        Err(e) if missing(&e) => {}
        Err(e) => return Err(e.into()),
    }
    crate::service_security::prepare(source, crate::service_security::LOCAL_SERVICE)?;
    let info = ServiceInfo {
        name: NAME.into(), display_name: "Process Monitor".into(), service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand, error_control: ServiceErrorControl::Normal,
        executable_path: crate::service_security::image()?,
        launch_arguments: vec!["service".into(), crate::service_security::config()?.into_os_string()],
        dependencies: vec![], account_name: Some(r"NT AUTHORITY\LocalService".into()), account_password: None,
    };
    let service = manager.create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_CONFIG | ServiceAccess::DELETE)?;
    if let Err(e) = service.set_description("Local process supervisor (LocalService)").map_err(anyhow::Error::from)
        .and_then(|_| owned(&service)) {
        let rollback = service.delete();
        return match rollback { Ok(()) => Err(e), Err(cleanup) => Err(e.context(format!("service registration rollback failed: {cleanup}"))) };
    }
    println!("Protected service registered, Manual start, LocalService. Data retained in the protected installation. Stop former workload owners before configuring or starting it.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(NAME, ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)?;
    owned(&service)?;
    stop(&service)?;
    service.delete()?;
    println!("Service removed. Protected executable, configuration and logs retained.");
    Ok(())
}

fn stop(service: &Service) -> Result<()> {
    let state = service.query_status()?.current_state;
    if state == ServiceState::Stopped { return Ok(()); }
    if state != ServiceState::StopPending { service.stop()?; }
    let deadline = Instant::now() + Duration::from_secs(30);
    while service.query_status()?.current_state != ServiceState::Stopped {
        ensure!(Instant::now() < deadline, "service did not stop");
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
