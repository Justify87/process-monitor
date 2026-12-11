use anyhow::{Context, Result, ensure};
use std::{ffi::{OsStr, OsString}, os::windows::ffi::{OsStrExt, OsStringExt}, path::{Path, PathBuf}, ptr::null_mut};
use windows_sys::Win32::UI::{Shell::{ShellExecuteW, AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE}, WindowsAndMessaging::{MessageBoxW, MB_OK, MB_ICONERROR, SW_SHOWNORMAL}};

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }

pub fn default_config() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not available")?);
    ensure!(dir.is_absolute(), "invalid LocalAppData directory");
    Ok(dir.join("ProcessMonitor").join("config.toml"))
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
    // All callers use an internal loopback URL with a per-run hex fragment.
    // Reject unexpected data before constructing a Windows argument string.
    let (port, fragment) = url.strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.split_once("/#")).context("invalid browser endpoint")?;
    ensure!(!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
        && fragment.len() == 64 && fragment.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid browser endpoint");
    Ok(format!("--no-first-run \"{url}\""))
}

pub fn open_browser(url: &str) -> Result<()> {
    let verb = wide(OsStr::new("open"));
    // Owner requirement: every explicit Edge launch includes --no-first-run,
    // including the initial dashboard, repeat activation and CLI open.
    // Other handlers retain the ordinary native protocol invocation.
    let edge = http_handler().filter(|path| path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("msedge.exe")));
    let (target, parameters) = match edge {
        Some(path) => {
            ensure!(path.is_file(), "registered Edge executable is unavailable");
            (wide(path.as_os_str()), Some(wide(OsStr::new(&edge_parameters(url)?))))
        }
        None => (wide(OsStr::new(url)), None),
    };
    // Never log the argument/URL, which carries a temporary session credential.
    // Native browser launch (including normal URL association) can expose this
    // fragment in the browser process command line to the same user.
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
        let url = format!("http://127.0.0.1:12345/#{}", "ab".repeat(32));
        assert_eq!(edge_parameters(&url).unwrap(), format!("--no-first-run \"{url}\""));
        assert!(edge_parameters("https://example.org").is_err());
        assert!(edge_parameters(&format!("{url}\" --other")).is_err());
        assert!(edge_parameters(&url.replace(":12345", ":0")).is_err());
    }
}

pub fn show_error(error: &str) {
    let title = wide(OsStr::new("Process Monitor"));
    let message = wide(OsStr::new(error));
    unsafe { MessageBoxW(null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR); }
}

pub fn diagnostics(path: &Path) -> Result<()> {
    use std::{fs::{self, OpenOptions}, sync::Mutex};
    let dir = path.parent().context("missing diagnostics directory")?;
    fs::create_dir_all(dir)?;
    let log = dir.join("monitor.log");
    if fs::metadata(&log).is_ok_and(|m| m.len() > 2 * 1024 * 1024) {
        fs::rename(&log, dir.join("monitor.previous.log")).context("rotate monitor log")?;
    }
    let file = OpenOptions::new().create(true).append(true).open(&log).context("open monitor.log")?;
    let level = match std::env::var("PM_LOG").as_deref() {
        Ok("debug") => tracing::Level::DEBUG,
        Ok("trace") => tracing::Level::TRACE,
        _ if crate::config::Config::load(path).is_ok_and(|config| config.debug) => tracing::Level::DEBUG,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt().with_ansi(false).with_target(false)
        .with_max_level(level).with_writer(Mutex::new(file)).try_init()
        .map_err(|e| anyhow::anyhow!("initialize diagnostics: {e}"))?;
    std::panic::set_hook(Box::new(|info| {
        // Record location, not arbitrary panic payloads (which may contain secrets).
        tracing::error!(location = ?info.location(), "unexpected panic");
    }));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "monitor starting");
    Ok(())
}

pub fn hide_private_console() {
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    let mut processes = [0u32; 2];
    unsafe {
        if GetConsoleProcessList(processes.as_mut_ptr(), 2) == 1 {
            let window = GetConsoleWindow();
            if !window.is_null() { ShowWindow(window, SW_HIDE); }
        }
    }
}
