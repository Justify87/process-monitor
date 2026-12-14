use anyhow::{Result, ensure, Context};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashSet}, path::{Path, PathBuf}};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub debug: bool,
    #[serde(default)]
    pub open_dashboard_on_launch: bool,
    #[serde(default)]
    pub stop_managed_on_exit: bool,
    #[serde(default = "default_terminal_retention")]
    pub terminal_retention_mib: u64,
    #[serde(default)]
    pub process: Vec<ProcessConfig>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProcessConfig {
    pub id: String,
    pub name: String,
    pub program: PathBuf,
    pub cwd: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub autorestart: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub detection: crate::discovery::Detection,
}

pub fn random_token() -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 32];
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    ensure!(status == 0, "Windows random generator failed");
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

// Exclusive lock for a configuration directory, held for the life of the monitor.
pub fn acquire(path: &Path) -> Result<std::fs::File> { acquire_named(path, "monitor.lock") }

pub fn acquire_tray(path: &Path) -> Result<std::fs::File> { acquire_named(path, "tray.lock") }

/// Only consult this while acquisition is denied by the exclusive tray lock.
/// A record denotes readiness, not independent ownership or process liveness.
pub(crate) fn tray_published(path: &Path) -> bool {
    use std::io::Read;
    let Some(dir) = path.parent() else { return false; };
    let Ok(file) = std::fs::File::open(dir.join("tray.lock")) else { return false; };
    let mut record = String::new();
    file.take(32).read_to_string(&mut record).is_ok()
        && record.ends_with('\n')
        && record.trim().parse::<u32>().is_ok_and(|pid| pid != 0)
}

fn acquire_named(path: &Path, name: &str) -> Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = path.parent().context("missing configuration directory")?;
    std::fs::create_dir_all(dir).context("create configuration directory")?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .share_mode(1).open(dir.join(name))
        .context("configuration is already in use or the directory is not writable")?;
    file.set_len(0)?;
    Ok(file)
}

fn default_terminal_retention() -> u64 { 256 }

impl Config {
    pub fn initial() -> Result<Self> {
        Ok(Self { port: 0, token: random_token()?, debug: false, open_dashboard_on_launch: false, stop_managed_on_exit: false, terminal_retention_mib: default_terminal_retention(), process: vec![] })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        self.validate()?;
        let text = toml::to_string_pretty(self).context("serialize configuration")?;
        let temp = path.with_extension(format!("{}.tmp", random_token()?));
        let result = (|| -> Result<()> {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            // Same-directory rename replaces the target atomically on Windows.
            std::fs::rename(&temp, path).context("replace configuration")?;
            Ok(())
        })();
        if result.is_err() { let _ = std::fs::remove_file(&temp); }
        result
    }
    pub fn load(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "configuration path must be absolute");
        let text = std::fs::read_to_string(path).context("read configuration")?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        // Do not include parse errors with source snippets: they may contain the token.
        let config: Self = toml::from_str(text).map_err(|_| anyhow::anyhow!("invalid TOML configuration or unknown/missing field"))?;
        config.validate()?;
        Ok(config)
    }

    // Services need a predictable endpoint; desktop port zero means OS-assigned.
    pub fn validate_service_port(&self) -> Result<()> {
        ensure!(self.port != 0, "Windows service requires a fixed nonzero dashboard port");
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!((16..=1024).contains(&self.terminal_retention_mib), "terminal history retention must be 16–1024 MiB");
        ensure!(self.token.len() == 64 && self.token.bytes().all(|b| b.is_ascii_hexdigit()) && self.token != "0".repeat(64), "token must be a randomly generated 64-character hexadecimal string");
        let mut ids = HashSet::new();
        for p in &self.process {
            ensure!(!p.id.is_empty() && p.id.len() <= 48 && p.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "invalid process ID");
            // Prefix log names to avoid reserved Windows device names.
            ensure!(ids.insert(&p.id), "duplicate process ID: {}", p.id);
            ensure!(!p.name.trim().is_empty(), "empty process name");
            ensure!(p.program.is_absolute() && p.cwd.is_absolute(), "{}: absolute program and cwd required", p.id);
            ensure!(!p.program.to_string_lossy().contains('\0') && !p.cwd.to_string_lossy().contains('\0') && p.args.iter().all(|a| !a.contains('\0')), "{}: NUL in command", p.id);
            p.detection.validate().with_context(|| format!("{}: invalid detection profile", p.id))?;
            crate::environment::validate(&p.env).with_context(|| format!("{}: invalid environment overrides", p.id))?;
            let extension = p.program.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            ensure!(matches!(extension.as_str(), "exe" | "bat" | "cmd"), "{}: use EXE, BAT or CMD", p.id);
            if extension != "exe" {
                ensure!(p.args.is_empty(), "{}: batch arguments not supported; use a wrapper script", p.id);
                ensure!(!p.program.to_string_lossy().chars().any(|c| "%!&|<>^\"\r\n".contains(c)), "{}: unsafe batch path", p.id);
            }
        }
        Ok(())
    }
}

// The lock record contains an endpoint only after an authenticated readiness
// exchange. Check the actual listener owner and process creation identity before
// allowing the temporary browser credential to leave this process.
fn process_creation(handle: windows_sys::Win32::Foundation::HANDLE) -> Result<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit = created;
    let mut kernel = created;
    let mut user = created;
    ensure!(unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) } != 0,
        "query monitor process identity");
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn loopback_listeners() -> Result<Vec<(u16, u32, bool)>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable,
        TCP_TABLE_OWNER_PID_LISTENER, MIB_TCPROW_OWNER_PID};
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    let mut size = 0u32;
    let mut buffer: Vec<u32> = Vec::new();
    for _ in 0..4 {
        let code = unsafe { GetExtendedTcpTable(
            if buffer.is_empty() { std::ptr::null_mut() } else { buffer.as_mut_ptr().cast() },
            &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if code == 122 { // ERROR_INSUFFICIENT_BUFFER; table may change between calls
            ensure!(size <= 16 * 1024 * 1024, "TCP listener table unexpectedly large");
            buffer.resize((size as usize).div_ceil(4), 0);
            continue;
        }
        ensure!(code == 0 && !buffer.is_empty(), "query TCP listener ownership ({code})");
        let count = buffer[0] as usize;
        ensure!(count <= (buffer.len() * 4 - 4) / std::mem::size_of::<MIB_TCPROW_OWNER_PID>(),
            "invalid TCP listener table");
        let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), count) };
        return Ok(rows.iter().filter_map(|row| {
            let loopback = row.dwLocalAddr.to_ne_bytes() == [127, 0, 0, 1];
            (loopback || row.dwLocalAddr == 0).then_some((u16::from_be(row.dwLocalPort as u16), row.dwOwningPid, loopback))
        }).collect());
    }
    anyhow::bail!("TCP listener table changed during verification")
}

fn listener_owned(port: u16, pid: u32) -> Result<bool> {
    let rows = loopback_listeners()?;
    let mut matching = rows.iter().filter(|row| row.0 == port);
    Ok(matching.next() == Some(&(port, pid, true)) && matching.next().is_none())
}

// Resolve only a unique actual loopback listener owned by the SCM process.
// Never read the protected service token or probe arbitrary local web servers.
fn unique_service_port(rows: &[(u16, u32, bool)], pid: u32) -> Result<u16> {
    ensure!(pid != 0, "Invalid service process identity");
    let mut ports = rows.iter().filter(|row| row.1 == pid && row.2 && row.0 != 0);
    let port = ports.next().context("The service has no verified dashboard listener")?.0;
    ensure!(ports.next().is_none() && rows.iter().filter(|row| row.0 == port).count() == 1,
        "Ambiguous service dashboard listener");
    Ok(port)
}

pub fn service_listener_port(pid: u32) -> Result<u16> {
    unique_service_port(&loopback_listeners()?, pid)
}

pub(crate) fn read_owned_endpoint(path: &Path) -> Result<(String, std::os::windows::io::OwnedHandle)> {
    use std::{io::Read, os::windows::{fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}}};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let dir = path.parent().context("missing configuration directory")?;
    let lock = dir.join("monitor.lock");
    let file = std::fs::OpenOptions::new().read(true).share_mode(3).open(&lock)?;
    let mut record = String::new();
    file.take(512).read_to_string(&mut record)?;
    ensure!(record.ends_with('\n'), "monitor endpoint is not published yet");
    let mut lines = record.lines();
    let url = lines.next().context("missing monitor endpoint")?;
    let pid: u32 = lines.next().context("missing monitor PID")?.parse()?;
    let created: u64 = lines.next().context("missing monitor identity")?.parse()?;
    ensure!(lines.next().is_none(), "invalid monitor endpoint record");
    let (port, token) = url.strip_prefix("http://127.0.0.1:").and_then(|s| s.split_once("/#"))
        .context("invalid monitor endpoint")?;
    let port: u16 = port.parse()?;
    ensure!(port != 0 && token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "invalid monitor endpoint");
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x00100000 /* SYNCHRONIZE */, 0, pid) };
    ensure!(!handle.is_null(), "monitor owner is no longer available");
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    ensure!(process_creation(handle.as_raw_handle())? == created && listener_owned(port, pid)?,
        "published monitor endpoint no longer belongs to its owner");
    // The writer must still hold the exclusive config-directory lock. Do not
    // use acquire(), which would truncate the record if the former owner left.
    match std::fs::OpenOptions::new().write(true).share_mode(3).open(&lock) {
        Ok(_) => anyhow::bail!("monitor is no longer running"),
        Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => {}
        Err(e) => return Err(e).context("verify monitor ownership"),
    }
    Ok((url.to_owned(), handle))
}

pub fn existing_url(path: &Path) -> Result<String> { existing_owner(path).map(|(url, _)| url) }

pub fn existing_owner(path: &Path) -> Result<(String, std::os::windows::io::OwnedHandle)> {
    // Only on explicit repeat activation: bounded coordination with the initial
    // owner, not a background polling mechanism.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match read_owned_endpoint(path) {
            Ok(owner) => return Ok(owner),
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(_) => anyhow::bail!("Monitor is starting, stopping, or its endpoint cannot be verified. Try opening it again."),
        }
    }
}

pub fn record_url(mut lock: &std::fs::File, url: &str) -> Result<()> {
    use std::io::{Write, Seek, SeekFrom};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let created = process_creation(unsafe { GetCurrentProcess() })?;
    let record = format!("{url}\n{}\n{created}\n", std::process::id());
    lock.set_len(0)?;
    lock.seek(SeekFrom::Start(0))?;
    lock.write_all(record.as_bytes())?;
    lock.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_port_requires_unique_owned_loopback_listener() {
        assert_eq!(unique_service_port(&[(9123,42,true),(8787,17,true)],42).unwrap(),9123);
        assert!(unique_service_port(&[(8787,17,true)],42).is_err());
        assert!(unique_service_port(&[(9123,42,false)],42).is_err());
        assert!(unique_service_port(&[(9123,42,true),(9124,42,true)],42).is_err());
        assert!(unique_service_port(&[(9123,42,true),(9123,17,false)],42).is_err());
        assert!(unique_service_port(&[(9123,0,true)],0).is_err());
    }
    fn config() -> Config {
        toml::from_str(&format!(r#"
port = 8787
token = "{}"
[[process]]
id = "test"
name = "Test"
program = 'C:\Apps\test.exe'
cwd = 'C:\Apps'
"#, "ab".repeat(32))).unwrap()
    }
    #[test]
    fn config_roundtrip_and_failed_validation_preserve_disk() {
        let dir = std::env::temp_dir().join(format!("pm-config-{}", random_token().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut c = Config::initial().unwrap();
        assert_eq!(c.port, 0);
        assert!(!c.open_dashboard_on_launch);
        assert!(!config().open_dashboard_on_launch);
        assert!(!config().stop_managed_on_exit);
        assert!(!c.stop_managed_on_exit);
        c.stop_managed_on_exit = true;
        c.open_dashboard_on_launch = true;
        assert_ne!(c.token, Config::initial().unwrap().token);
        c.save(&path).unwrap();
        c.debug = true;
        c.port = 12345;
        c.save(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(loaded.debug);
        assert!(loaded.open_dashboard_on_launch);
        assert!(loaded.stop_managed_on_exit);
        assert_eq!(loaded.port, 12345);
        assert_eq!(loaded.token, c.token);
        c.port = 0;
        assert!(c.validate().is_ok());
        assert!(c.validate_service_port().is_err());
        c.token.clear();
        assert!(c.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn directory_lock_excludes_writers_but_allows_endpoint_read() {
        let dir = std::env::temp_dir().join(format!("pm-lock-{}", random_token().unwrap()));
        let path = dir.join("config.toml");
        let mut lock = acquire(&path).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://127.0.0.1:{}/#{}", listener.local_addr().unwrap().port(), random_token().unwrap());
        record_url(&mut lock, &endpoint).unwrap();
        assert!(acquire(&path).is_err());
        assert_eq!(existing_url(&path).unwrap(), endpoint);
        drop(lock);
        let lock = acquire(&path).unwrap();
        assert!(read_owned_endpoint(&path).is_err());
        drop(lock);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn validates_and_rejects_duplicate_ids() {
        let mut c = config();
        assert!(c.validate().is_ok());
        c.process.push(c.process[0].clone());
        assert!(c.validate().is_err());
    }
    #[test]
    fn rejects_relative_and_shell_expanding_paths() {
        let mut c = config();
        c.process[0].program = "test.exe".into();
        assert!(c.validate().is_err());
        c.process[0].program = r"C:\%TEMP%\run.bat".into();
        assert!(c.validate().is_err());
    }
}
