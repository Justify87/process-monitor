use anyhow::{Context, Result, ensure};
use std::{ffi::{OsStr, OsString}, os::windows::ffi::{OsStrExt, OsStringExt}, path::{Path, PathBuf}, ptr::null_mut};
use windows_sys::Win32::UI::{Shell::{ShellExecuteW, AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE}, WindowsAndMessaging::{MessageBoxW, MB_OK, MB_ICONERROR, SW_SHOWNORMAL}};

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }

pub fn default_config() -> Result<PathBuf> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::{SHGetKnownFolderPath, FOLDERID_LocalAppData}};
    let mut value = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut value) };
    ensure!(hr == 0 && !value.is_null(), "Windows LocalAppData known folder is unavailable ({hr:#x})");
    let dir = unsafe {
        let mut len = 0;
        while *value.add(len) != 0 { len += 1; }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(value, len)));
        CoTaskMemFree(value.cast());
        path
    };
    ensure!(dir.is_absolute(), "invalid LocalAppData known folder");
    let path = dir.join("ProcessMonitor").join("config.toml");
    // Never silently ignore an existing environment-derived configuration.
    // Canonicalization handles Windows short/long path aliases.
    if let Some(legacy) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let legacy = legacy.join("ProcessMonitor").join("config.toml");
        if legacy.is_absolute() && legacy.is_file() {
            ensure!(legacy == path || (path.exists() && legacy.canonicalize()? == path.canonicalize()?),
                "Existing configuration differs from the Windows known folder. No data was moved. Resolve the legacy configuration location before starting.");
        }
    }
    Ok(path)
}

// Respect the current user's HTTP protocol association, not a hardcoded
// installation path or a registry UserChoice implementation detail.
fn http_handler() -> Option<PathBuf> {
    let protocol = wide(OsStr::new("http"));
    let verb = wide(OsStr::new("open"));
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE,
            protocol.as_ptr(), verb.as_ptr(), buffer.as_mut_ptr(), &mut len)
    };
    if hr != 0 || len < 2 || len as usize > buffer.len() { return None; }
    let end = buffer.iter().position(|&c| c == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    path.is_absolute().then_some(path)
}

fn edge_parameters(url: &str) -> Result<String> {
    // The dashboard needs no credential: only the plain loopback endpoint,
    // optionally with a panel selection, is ever passed to a browser.
    let (port, rest) = url.strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.split_once('/')).context("invalid browser endpoint")?;
    ensure!(!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0), "invalid browser endpoint");
    ensure!(matches!(rest, "" | "?view=settings" | "?view=diagnostics"), "invalid browser endpoint");
    Ok(format!("--no-first-run \"{url}\""))
}

pub fn open_browser(endpoint: &str) -> Result<()> {
    // Internal endpoints carry the instance identity as a fragment; it is not
    // a browser credential and never leaves the monitor.
    let url = endpoint.split_once('#').map_or(endpoint, |(url, _)| url);
    let parameters_text = edge_parameters(url)?;
    let verb = wide(OsStr::new("open"));
    // Owner requirement: every explicit Edge launch includes --no-first-run,
    // including the initial dashboard, repeat activation and CLI open.
    // Other handlers retain the ordinary native protocol invocation.
    let edge = http_handler().filter(|path| path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("msedge.exe")));
    let (target, parameters) = match edge {
        Some(path) => {
            ensure!(path.is_file(), "registered Edge executable is unavailable");
            (wide(path.as_os_str()), Some(wide(OsStr::new(&parameters_text))))
        }
        None => (wide(OsStr::new(url)), None),
    };
    let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), target.as_ptr(),
        parameters.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
        std::ptr::null(), SW_SHOWNORMAL) };
    ensure!(result as isize > 32, "Windows could not open the default browser (code {})", result as isize);
    Ok(())
}

#[cfg(test)]
mod browser_tests {
    use super::*;

    #[test]
    fn edge_receives_first_run_switch_and_exact_loopback_url() {
        let url = "http://127.0.0.1:12345/";
        assert_eq!(edge_parameters(url).unwrap(), format!("--no-first-run \"{url}\""));
        assert_eq!(edge_parameters("http://127.0.0.1:8787/?view=settings").unwrap(), "--no-first-run \"http://127.0.0.1:8787/?view=settings\"");
        assert!(edge_parameters(&format!("{url}#{}", "ab".repeat(32))).is_err());
        assert!(edge_parameters("http://127.0.0.1:8787/?token=secret").is_err());
        assert!(edge_parameters("https://example.org").is_err());
        assert!(edge_parameters(&format!("{url}\" --other")).is_err());
        assert!(edge_parameters(&url.replace(":12345", ":0")).is_err());
    }
}

pub fn open_folder(folder: &Path, label: &str) -> Result<()> {
    ensure!(folder.is_absolute() && folder.is_dir(), "{label} is unavailable");
    let verb = wide(OsStr::new("open"));
    let folder = wide(folder.as_os_str());
    let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), folder.as_ptr(),
        std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    ensure!(result as isize > 32, "Windows could not open the {} (code {})", label.to_ascii_lowercase(), result as isize);
    Ok(())
}

pub fn open_data_folder(folder: &Path) -> Result<()> {
    open_folder(folder, "Monitor data directory")
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn open_folder_rejects_relative_missing_and_file_paths() {
        let relative = open_folder(Path::new("relative/dir"), "Working directory").unwrap_err();
        assert_eq!(relative.to_string(), "Working directory is unavailable");

        let root = std::env::temp_dir().join(format!("pm-open-folder-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&root).unwrap();

        let missing = open_folder(&root.join("missing"), "Working directory").unwrap_err();
        assert_eq!(missing.to_string(), "Working directory is unavailable");

        let file = root.join("file.txt");
        std::fs::write(&file, b"ok").unwrap();
        let file_err = open_folder(&file, "Working directory").unwrap_err();
        assert_eq!(file_err.to_string(), "Working directory is unavailable");

        std::fs::remove_dir_all(root).unwrap();
    }
}

pub fn show_error(error: &str) {
    let title = wide(OsStr::new("Process Monitor"));
    let message = wide(OsStr::new(error));
    unsafe { MessageBoxW(null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR); }
}

pub enum StartupChoice { Desktop, SeparateDesktop, Exit }

pub fn choose_startup(login: bool, open_on_start: bool) -> Result<StartupChoice> {
    use windows_service::service::ServiceState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_YESNOCANCEL, MB_ICONINFORMATION, MB_DEFBUTTON1, IDYES, IDNO};
    let state = match crate::service::registered_state() {
        Ok(Some(state)) => state,
        Ok(None) => return Ok(StartupChoice::Desktop),
        // Preserve silent logon even when the SCM identity is unavailable.
        Err(_) if login => return Ok(StartupChoice::Exit),
        Err(error) => {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_YESNO, MB_ICONWARNING, MB_DEFBUTTON2};
            let title = wide(OsStr::new("Process Monitor — service verification"));
            let text = wide(OsStr::new(&format!(
                "The Windows service registration could not be verified. No service operation will be attempted.\n\n{error:#}\n\nYes: open or start a separate desktop session without automatic workload startup. No: cancel."
            )));
            return Ok(if unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } == IDYES {
                StartupChoice::SeparateDesktop
            } else { StartupChoice::Exit });
        }
    };
    // A login registration must remain silent and must not automatically
    // create a second supervisor when a service is installed.
    if login {
        if open_on_start && state == ServiceState::Running {
            if let Ok(port) = crate::service::dashboard_port() {
                if !browser_suppressed() { let _ = open_browser(&format!("http://127.0.0.1:{port}/")); }
            }
        }
        return Ok(StartupChoice::Exit);
    }
    let title = wide(OsStr::new("Process Monitor — choose startup mode"));
    let service_action = match state {
        ServiceState::Running => "Yes: open the Windows service dashboard.",
        ServiceState::Stopped => "Yes: request starting the Windows service, then open its dashboard (administrator consent required).",
        _ => "Yes: open the service dashboard if the service is running; otherwise show its current unavailability.",
    };
    let text = wide(OsStr::new(&format!(
        "A Process Monitor Windows service is already installed.\n\n{service_action}\n\nNo: open the existing desktop monitor or start a separate desktop session on a free port. Managed applications will not start automatically in a new separate session. Do not start the same workloads in both modes.\n\nCancel: exit without changes."
    )));
    match unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNOCANCEL | MB_ICONINFORMATION | MB_DEFBUTTON1) } {
        IDNO => Ok(StartupChoice::SeparateDesktop),
        IDYES => {
            if state == ServiceState::Stopped && !crate::service::request_admin(crate::service::AdminAction::Start)? {
                return Ok(StartupChoice::Exit);
            }
            let port = crate::service::dashboard_port()?;
            if !browser_suppressed() { open_browser(&format!("http://127.0.0.1:{port}/"))?; }
            Ok(StartupChoice::Exit)
        }
        _ => Ok(StartupChoice::Exit),
    }
}

pub fn browser_suppressed() -> bool {
    std::env::var("PM_NO_BROWSER").as_deref() == Ok("1")
}

pub fn attach_cli_console() {
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE,
        System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE}};
    unsafe {
        let has_stream = |kind| {
            let h = GetStdHandle(kind);
            !h.is_null() && h != INVALID_HANDLE_VALUE
        };
        if !has_stream(STD_OUTPUT_HANDLE) && !has_stream(STD_ERROR_HANDLE) {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub fn recover_config(path: &Path) -> Result<bool> {
    use std::io::Write;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_YESNOCANCEL, MB_ICONWARNING, MB_DEFBUTTON3, IDYES, IDNO, IDCANCEL};
    let original = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e).context("read existing configuration; no data was changed"),
    };
    if std::str::from_utf8(&original).ok().is_some_and(|text| crate::config::Config::parse(text).is_ok()) {
        return Ok(true);
    }
    let title = wide(OsStr::new("Process Monitor — configuration recovery"));
    let text = wide(OsStr::new("The existing configuration is damaged or invalid. No settings have been changed.\n\nYes: save an exact backup, then create a new empty configuration.\nNo: open the configuration folder and exit; repair the file and start again.\nCancel: exit without changing anything."));
    let answer = unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(),
        MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON3) };
    if answer == IDNO {
        let folder = wide(path.parent().context("missing configuration directory")?.as_os_str());
        let verb = wide(OsStr::new("open"));
        let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), folder.as_ptr(),
            std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
        ensure!(result as isize > 32, "open configuration folder failed; no data was changed");
        return Ok(false);
    }
    if answer == IDCANCEL { return Ok(false); }
    ensure!(answer == IDYES, "configuration recovery dialog failed: {}", std::io::Error::last_os_error());
    // Exclusive owner; do not overwrite if an external editor changed the
    // input after the user saw the recovery decision.
    ensure!(std::fs::read(path)? == original, "configuration changed during recovery; start again");
    let backup = path.with_extension(format!("invalid-{}.toml", crate::config::random_token()?));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&backup)
        .context("create recovery backup; original retained")?;
    file.write_all(&original).context("write recovery backup; original retained")?;
    file.sync_all().context("flush recovery backup; original retained")?;
    drop(file);
    ensure!(std::fs::read(&backup)? == original, "verify recovery backup; original retained");
    ensure!(std::fs::read(path)? == original, "configuration changed during recovery; start again");
    crate::config::Config::initial()?.save(path).context("create replacement configuration; backup retained")?;
    Ok(true)
}

/// Per-thread native COM apartment; no role-specific state is shared.
pub(crate) struct Apartment;
impl Apartment {
    pub(crate) fn new() -> Result<Self> {
        use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        anyhow::ensure!(hr >= 0, "initialize native desktop COM ({hr:#x})");
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) { unsafe { windows_sys::Win32::System::Com::CoUninitialize(); } }
}

/// Native completion waits use the actual thread handles as well as messages.
/// No timer, polling, or reliance on a successfully queued wakeup.
pub(crate) fn wait_for_input(handles: &[windows_sys::Win32::Foundation::HANDLE]) -> Result<Option<usize>> {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, UI::WindowsAndMessaging::{MsgWaitForMultipleObjectsEx, QS_ALLINPUT, MWMO_INPUTAVAILABLE}};
    let status = unsafe { MsgWaitForMultipleObjectsEx(handles.len() as u32, handles.as_ptr(), u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    if status == WAIT_OBJECT_0 + handles.len() as u32 { Ok(None) }
    else if (WAIT_OBJECT_0..WAIT_OBJECT_0 + handles.len() as u32).contains(&status) { Ok(Some((status - WAIT_OBJECT_0) as usize)) }
    else { Err(std::io::Error::last_os_error()).context("wait for native message or worker") }
}

/// Cross-thread native modal loops process sent notifications as well as
/// queued messages. Completion handles remain the outer loop's authority.
pub(crate) fn notify_window(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wp: usize) -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendNotifyMessageW, PostMessageW};
    ensure!(!hwnd.is_null(), "native notification has no owner window");
    if unsafe { SendNotifyMessageW(hwnd, message, wp, 0) } != 0 { return Ok(()); }
    if unsafe { PostMessageW(hwnd, message, wp, 0) } != 0 { return Ok(()); }
    Err(std::io::Error::last_os_error()).context("notify native window")
}
