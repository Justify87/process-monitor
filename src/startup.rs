//! Current-user Windows Run registration; the registry is the authority.
use anyhow::{Result, Context, ensure};
use serde::Serialize;
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path, ptr::{null_mut}};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RegGetValueW, RegSetKeyValueW, RegDeleteKeyValueW, REG_SZ, RRF_RT_REG_SZ,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "ProcessMonitor";
fn wide(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() }

fn command_for(path: &Path, dashboard: bool) -> Result<String> {
    let path_str = path.to_str().context("non-Unicode monitor executable path")?;
    ensure!(path.is_absolute() && !path_str.contains(['"', '\0']), "invalid monitor executable path");
    Ok(format!("\"{path_str}\" {}", if dashboard { "--login-dashboard" } else { "--login" }))
}

#[derive(Serialize)]
pub struct Status {
    pub state: &'static str,
    pub open_dashboard: bool,
    pub can_enable: bool,
}

pub fn status() -> Result<Status> {
    let exe = std::env::current_exe()?;
    let silent = command_for(&exe, false)?;
    let visible = command_for(&exe, true)?;
    let can_enable = silent.encode_utf16().count() <= 260;
    let key = wide(KEY);
    let name = wide(NAME);
    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(),
        RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr().cast(), &mut bytes) };
    let (state, open_dashboard) = match code {
        2 | 3 => ("disabled", false),
        1630 | 234 => ("stale", false), // unsupported type / oversized existing value
        0 => {
            let end = buffer.iter().position(|&n| n == 0).context("unterminated Run value")?;
            let actual = String::from_utf16_lossy(&buffer[..end]);
            if actual == silent { ("enabled", false) }
            else if actual == visible { ("enabled", true) }
            else { ("stale", false) }
        }
        _ => return Err(std::io::Error::from_raw_os_error(code as i32)).context("read login startup registration"),
    };
    Ok(Status { state, open_dashboard, can_enable })
}

pub fn set(enabled: bool, dashboard: bool) -> Result<Status> {
    let key = wide(KEY);
    let name = wide(NAME);
    let code = if enabled {
        let command = command_for(&std::env::current_exe()?, dashboard)?;
        ensure!(command.encode_utf16().count() <= 260, "Windows login startup command exceeds 260 characters; move the EXE to a shorter path");
        let data = wide(&command);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(),
            REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if code != 0 && (enabled || !matches!(code, 2 | 3)) {
        return Err(std::io::Error::from_raw_os_error(code as i32)).context("change login startup registration");
    }
    let actual = status()?;
    ensure!(if enabled { actual.state == "enabled" && actual.open_dashboard == dashboard } else { actual.state == "disabled" },
        "login startup registry verification differs from the requested state");
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn run_command_quotes_spaces_and_separates_login_modes() {
        let path = Path::new(r"C:\My Tools\Process Monitor.exe");
        assert_eq!(command_for(path, false).unwrap(), r#""C:\My Tools\Process Monitor.exe" --login"#);
        assert_eq!(command_for(path, true).unwrap(), r#""C:\My Tools\Process Monitor.exe" --login-dashboard"#);
        assert!(command_for(Path::new("relative.exe"), false).is_err());
    }
}
