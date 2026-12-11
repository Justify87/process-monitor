use anyhow::{Context, Result, ensure};
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::{Path, PathBuf}, ptr::null_mut};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::{MessageBoxW, MB_OK, MB_ICONERROR, SW_SHOWNORMAL}};

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }

pub fn default_config() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not available")?);
    ensure!(dir.is_absolute(), "invalid LocalAppData directory");
    Ok(dir.join("ProcessMonitor").join("config.toml"))
}

pub fn open_browser(url: &str) -> Result<()> {
    let verb = wide(OsStr::new("open"));
    let url = wide(OsStr::new(url));
    let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    ensure!(result as isize > 32, "Windows could not open the default browser (code {})", result as isize);
    Ok(())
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
