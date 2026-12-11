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
    // All callers use an internal loopback URL with a per-run hex fragment.
    // Reject unexpected data before constructing a Windows argument string.
    let (port, rest) = url.strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.split_once('/')).context("invalid browser endpoint")?;
    let fragment = rest.strip_prefix('#')
        .or_else(|| rest.strip_prefix("?view=settings#"))
        .or_else(|| rest.strip_prefix("?view=diagnostics#"))
        .context("invalid browser endpoint")?;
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_YESNOCANCEL, MB_ICONWARNING, MB_DEFBUTTON3, IDYES, IDNO};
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
    if answer != IDYES { return Ok(false); }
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
