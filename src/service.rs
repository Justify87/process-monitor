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
        if crate::service_account::current_sid().and_then(|sid| crate::service_security::verify_runtime(&path, &sid)).is_ok() {
            let _ = std::fs::write(path.with_extension("error.log"), format!("{e:#}\n"));
        }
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
        crate::service_security::verify_runtime(&path, &crate::service_account::current_sid()?)?;
        let lock = crate::config::acquire(&path)?;
        crate::diagnostics::initialize(&path)?;
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(crate::web::run(&path, stop, async move {
            if !*rx.borrow() { let _ = rx.changed().await; }
        }, |url, _| {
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

use windows_service::{service::{Service, ServiceAccess, ServiceConfig, ServiceStartType},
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

fn identity(service: &Service) -> Result<(ServiceConfig, String)> {
    let config = service.query_config()?;
    let expected = vec![crate::service_security::image()?.into_os_string(),
        OsString::from("service"), crate::service_security::config()?.into_os_string()];
    ensure!(config.service_type == ServiceType::OWN_PROCESS
        && command_parts(config.executable_path.as_os_str())? == expected,
        "Existing ProcessMonitor service is not this protected installation. No changes were made. Inspect the existing service in Windows Services.");
    let account = config.account_name.as_ref().context("service account is not explicitly configured")?;
    let sid = crate::service_account::sid_for(account)?;
    Ok((config, sid))
}
fn owned(service: &Service) -> Result<String> {
    let (_, sid) = identity(service)?;
    let _guard = crate::service_security::protected(&crate::service_security::image()?)?;
    Ok(sid)
}

// Startup discovery uses public SCM metadata only. Protected service
// configuration and session credentials stay in their original trust boundary.
pub fn registered_state() -> Result<Option<ServiceState>> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = match manager.open_service(NAME, ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS) {
        Ok(service) => service,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    identity(&service)?;
    Ok(Some(service.query_status()?.current_state))
}

pub fn dashboard_port() -> Result<u16> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(NAME, ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS)?;
    let _guard = crate::service_security::protected(&crate::service_security::image()?)?;
    identity(&service)?;
    let before = service.query_status()?;
    ensure!(before.current_state == ServiceState::Running, "The Windows service is not running. Start it through Windows Services first.");
    let pid = before.process_id.filter(|p| *p != 0).context("Service process identity unavailable")?;
    let port = crate::config::service_listener_port(pid)?;
    let after = service.query_status()?;
    ensure!(after.current_state == ServiceState::Running && after.process_id == Some(pid),
        "The Windows service changed during dashboard discovery. Try again.");
    Ok(port)
}

pub fn install(source: Option<&Path>) -> Result<()> {
    install_as(&std::env::current_exe()?, source, crate::service_account::Account::local_service())
}

pub(crate) fn install_as(image: &Path, source: Option<&Path>, account: crate::service_account::Account) -> Result<()> {
    crate::service_account::require_elevated()?;
    let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .context("service setup requires an elevated administrator")?;
    match manager.open_service(NAME, ServiceAccess::QUERY_CONFIG) {
        Ok(_) => anyhow::bail!("A ProcessMonitor service already exists; it was not replaced"),
        Err(e) if missing(&e) => {}
        Err(e) => return Err(e.into()),
    }
    // Authenticate before provisioning and keep newly assigned rights scoped
    // to this operation until the SCM registration has been verified.
    let right = account.service_right()?;
    crate::service_security::prepare(image, source, &account.sid)?;
    account.register(&crate::service_security::image()?, &crate::service_security::config()?)?;
    let service = match manager.open_service(NAME, ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_CONFIG | ServiceAccess::DELETE) {
        Ok(service) => service,
        Err(error) => {
            // SCM did register it; if we cannot acquire the verification handle,
            // retain the account right rather than breaking an existing service.
            if let Some(right) = right { right.commit(); }
            return Err(error).context("service registered, but could not verify it; inspect Windows Services before retrying");
        }
    };
    if let Err(e) = service.set_description("Local process supervisor").map_err(anyhow::Error::from)
        .and_then(|_| owned(&service))
        .and_then(|sid| { ensure!(sid == account.sid, "SCM account differs from requested identity"); Ok(()) }) {
        let rollback = service.delete();
        return match rollback {
            Ok(()) => Err(e),
            Err(cleanup) => {
                if let Some(right) = right { right.commit(); }
                Err(e.context(format!("service registration rollback failed: {cleanup}")))
            }
        };
    }
    if let Some(right) = right { right.commit(); }
    println!("Protected service registered, Manual start. Stop former workload owners before configuring or starting it.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    crate::service_account::require_elevated()?;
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


#[derive(serde::Serialize)]
pub struct View {
    state: String,
    owned: bool,
    start_type: Option<String>,
    account: Option<String>,
    config_path: Option<PathBuf>,
    image_path: Option<PathBuf>,
    source_trusted: bool,
    detail: String,
}
pub fn view() -> View {
    let source_trusted = std::env::current_exe().and_then(|p|
        crate::service_security::protected(&p).map(|_| ()).map_err(std::io::Error::other)).is_ok();
    let mut v = View { state:"unavailable".into(), owned:false, start_type:None,
        account:None, config_path:crate::service_security::config().ok(),
        image_path:crate::service_security::image().ok(), source_trusted, detail:String::new() };
    let result = (|| -> Result<()> {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = match manager.open_service(NAME, ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS) {
            Ok(s) => s,
            Err(e) if missing(&e) => { v.state = "not_installed".into(); return Ok(()); }
            Err(e) => return Err(e.into()),
        };
        v.state = match service.query_status()?.current_state {
            ServiceState::Stopped => "stopped",
            ServiceState::Running => "running",
            ServiceState::StartPending => "start_pending",
            ServiceState::StopPending => "stop_pending",
            ServiceState::Paused => "paused",
            _ => "other",
        }.into();
        let config = service.query_config()?;
        v.start_type = Some(match config.start_type {
            ServiceStartType::OnDemand => "manual",
            ServiceStartType::AutoStart => "automatic",
            ServiceStartType::Disabled => "disabled",
            _ => "other",
        }.into());
        v.account = config.account_name.map(|a| a.to_string_lossy().into_owned());
        match identity(&service) {
            Ok(_) => { v.owned = true; }
            Err(e) => { v.detail = format!("{e:#}"); }
        }
        Ok(())
    })();
    if let Err(e) = result { v.detail = format!("{e:#}"); }
    v
}

#[derive(Clone, Copy)]
pub enum AdminAction { InstallLocal, InstallDedicated, Start, Stop, Automatic, Manual, Remove }
impl AdminAction {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "install-local" => Self::InstallLocal, "install-dedicated" => Self::InstallDedicated,
            "start" => Self::Start, "stop" => Self::Stop,
            "automatic" => Self::Automatic, "manual" => Self::Manual, "remove" => Self::Remove,
            _ => return None,
        })
    }
    fn name(self) -> &'static str { match self {
        Self::InstallLocal => "install-local", Self::InstallDedicated => "install-dedicated",
        Self::Start => "start", Self::Stop => "stop", Self::Automatic => "automatic",
        Self::Manual => "manual", Self::Remove => "remove",
    } }
    fn installation(self) -> bool { matches!(self, Self::InstallLocal | Self::InstallDedicated) }
    fn description(self) -> &'static str { match self {
        Self::InstallLocal => "Install Process Monitor as a Manual-start Windows service using LocalService? Desktop applications are not copied. Stop the previous owner before configuring service workloads.",
        Self::InstallDedicated => "Install Process Monitor as a Manual-start Windows service using an existing dedicated non-administrator local user? Windows may need to grant Log on as a service. Desktop applications are not copied.",
        Self::Start => "Start the protected Process Monitor service? Ensure no other supervisor is running the same applications.",
        Self::Stop => "Stop the protected Process Monitor service and forcibly terminate all of its owned application trees?",
        Self::Automatic => "Enable automatic Windows service startup? Ensure the same workloads are not configured to start in the desktop supervisor.",
        Self::Manual => "Set the protected Process Monitor service to Manual startup?",
        Self::Remove => "Stop and remove the protected Process Monitor service? Configuration, executable and logs will remain. Existing account rights are not removed automatically.",
    } }
}

// Elevated native entry point, never a web server. The operation has no
// browser-supplied path, account, credential, port or arbitrary command.
pub fn admin(action: AdminAction) -> Result<bool> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_YESNO, MB_DEFBUTTON2, MB_ICONQUESTION, IDYES};
    crate::service_account::require_elevated()?;
    let _source = crate::service_security::protected(&std::env::current_exe()?)?;
    let wide = |value: &str| OsStr::new(value).encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let title = wide("Process Monitor — Windows service");
    let text = wide(action.description());
    if unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) } != IDYES {
        return Ok(false);
    }
    if action.installation() {
        let account = match action {
            AdminAction::InstallLocal => crate::service_account::Account::local_service(),
            _ => match crate::service_account::Account::prompt()? { Some(account) => account, None => return Ok(false) },
        };
        install_as(&std::env::current_exe()?, None, account)?;
        return Ok(true);
    }
    manage_registered(action)
}

// Shared native SCM operation, reached only after explicit native confirmation
// in the product. The integration test exercises the same operating-system path.
pub(crate) fn manage_registered(action: AdminAction) -> Result<bool> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Services::{ChangeServiceConfigW, SERVICE_NO_CHANGE, SERVICE_AUTO_START, SERVICE_DEMAND_START};
    crate::service_account::require_elevated()?;
    ensure!(!action.installation(), "installation requires explicit account selection");
    if matches!(action, AdminAction::Remove) { uninstall()?; return Ok(true); }
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let access = match action {
        AdminAction::Start => ServiceAccess::START,
        AdminAction::Stop => ServiceAccess::STOP,
        _ => ServiceAccess::CHANGE_CONFIG,
    };
    let service = manager.open_service(NAME, ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS | access)?;
    let sid = owned(&service)?;
    match action {
        AdminAction::Start | AdminAction::Automatic => {
            let data = crate::service_security::data()?;
            let config = crate::service_security::config()?;
            let _data = crate::service_security::private(&data, &data, &sid)?;
            let _config = crate::service_security::private(&config, &data, &sid)?;
            let candidate = crate::config::Config::load(&config)?;
            candidate.validate_service_port()?;
            for entry in &candidate.process { crate::service_security::workload(entry)?; }
        }
        _ => {}
    }
    match action {
        AdminAction::Start => {
            let state = service.query_status()?.current_state;
            if state == ServiceState::Running { return Ok(true); }
            ensure!(state == ServiceState::Stopped, "Wait for the current SCM operation to finish");
            service.start::<&str>(&[])?;
            let deadline = Instant::now()+Duration::from_secs(30);
            loop {
                let actual = service.query_status()?;
                if actual.current_state == ServiceState::Running { break; }
                ensure!(actual.current_state != ServiceState::Stopped,
                    "Service stopped during startup. Check protected service diagnostics and account/application access.");
                ensure!(Instant::now()<deadline, "SCM startup is still pending; refresh actual service status");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        AdminAction::Stop => stop(&service)?,
        AdminAction::Manual | AdminAction::Automatic => {
            let automatic = matches!(action, AdminAction::Automatic);
            let code = unsafe { ChangeServiceConfigW(service.raw_handle(), SERVICE_NO_CHANGE,
                if automatic { SERVICE_AUTO_START } else { SERVICE_DEMAND_START },
                SERVICE_NO_CHANGE, std::ptr::null(), std::ptr::null(), null_mut(),
                std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null()) };
            ensure!(code != 0, "set service start type: {}", std::io::Error::last_os_error());
            ensure!(service.query_config()?.start_type == if automatic { ServiceStartType::AutoStart } else { ServiceStartType::OnDemand },
                "SCM start type does not match the requested value");
        }
        _ => unreachable!(),
    }
    Ok(true)
}

// Called on a dedicated native helper thread (not Tokio's blocking pool):
// pending Secure Desktop consent must not prevent the monitor from exiting.
pub fn request_admin(action: AdminAction) -> Result<bool> {
    use std::{ffi::OsStr, mem::{size_of, zeroed}, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}}, ptr::{null, null_mut}};
    use windows_sys::Win32::{System::{Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        Threading::{WaitForSingleObject, GetExitCodeProcess}},
        UI::{Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NOASYNC},
        WindowsAndMessaging::SW_SHOWNORMAL}};
    let target = if action.installation() { std::env::current_exe()? } else {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = manager.open_service(NAME, ServiceAccess::QUERY_CONFIG)?;
        identity(&service)?;
        crate::service_security::image()?
    };
    let guard = crate::service_security::protected(&target)
        .context("Service operations require a trusted administrator-protected EXE. See the Windows Service setup instructions.")?;
    let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
    ensure!(hr >= 0, "initialize native elevation ({hr:#x})");
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
    let _apartment = Apartment;
    let wide = |value: &OsStr| value.encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let verb = wide(OsStr::new("runas"));
    let file = wide(target.as_os_str());
    let directory = wide(target.parent().context("missing protected service executable directory")?.as_os_str());
    let args = wide(OsStr::new(&format!("--service-admin {}", action.name())));
    let mut info: SHELLEXECUTEINFOW = unsafe { zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.hwnd = null_mut();
    info.lpVerb = verb.as_ptr(); info.lpFile = file.as_ptr(); info.lpParameters = args.as_ptr();
    info.lpDirectory = directory.as_ptr(); info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(1223) { return Ok(false); }
        return Err(error).context("Windows did not launch the elevated service operation");
    }
    ensure!(!info.hProcess.is_null(), "Windows did not return the elevated operation process");
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    drop(guard);
    ensure!(unsafe { WaitForSingleObject(process.as_raw_handle(), u32::MAX) } == 0, "wait for native service operation");
    let mut code = 0;
    ensure!(unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0, "read service operation outcome");
    match code {
        0 => Ok(true), 2 => Ok(false),
        _ => anyhow::bail!("Native service operation failed. See the native error dialog and refresh actual SCM status."),
    }
}
