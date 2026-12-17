use anyhow::{Result, ensure, Context};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashSet}, path::{Path, PathBuf}};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub port: u16,
    /// Listen on all local network interfaces instead of loopback only.
    #[serde(default)]
    pub network_access: bool,
    // Earlier versions stored a dashboard access token. It is accepted so
    // existing configurations keep loading and is dropped on the next save.
    #[serde(default, rename = "token", skip_serializing)]
    pub _legacy_token: Option<serde::de::IgnoredAny>,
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestartPolicy {
    #[default]
    Never,
    OnFailure,
    Always,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "ProcessConfigInput")]
pub struct ProcessConfig {
    pub id: String,
    pub name: String,
    pub program: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<PathBuf>,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub autostart: bool,
    pub restart_policy: RestartPolicy,
    pub allow_multiple_instances: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Optional user-confirmed long-lived child process (for example the
    /// program a batch launcher starts). It supplements, never replaces, the
    /// automatic application identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child: Option<ChildIdentity>,
    /// Configured application actions, persisted as `[[process.action]]`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub action: Vec<ActionConfig>,
    /// Optional Web UI link shown on the dashboard; never probed or scraped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
}

/// Single authority for action icon keys; each names a built-in sprite entry.
pub const ACTION_ICONS: &[&str] = &["start", "restart", "update", "download", "terminal", "tool", "clean", "folder", "settings", "logs"];
pub const MAX_ACTIONS: usize = 16;
const MAX_ACTION_NAME: usize = 64;

/// A user-defined command attached to one application. Validated and
/// resolved through the same command rules as the managed application.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ActionConfig {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub program: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<PathBuf>,
    pub cwd: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub requires_app_stopped: bool,
    #[serde(default)]
    pub confirm_before_run: bool,
}

impl ProcessConfig {
    pub(crate) fn command(&self) -> crate::launch::CommandSpec<'_> {
        crate::launch::CommandSpec { id: &self.id, program: &self.program, runtime: self.runtime.as_deref(), cwd: &self.cwd, args: &self.args }
    }
}

impl ActionConfig {
    pub(crate) fn command(&self) -> crate::launch::CommandSpec<'_> {
        crate::launch::CommandSpec { id: &self.id, program: &self.program, runtime: self.runtime.as_deref(), cwd: &self.cwd, args: &self.args }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Absolute EXE plus argument tokens that must all occur, in this order,
/// among the process arguments. Never executed or used to launch.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChildIdentity {
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
}

// Legacy bool is accepted only at the input boundary. A canonical in-memory
// policy and canonical output prevent contradictory persisted state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessConfigInput {
    id: String,
    name: String,
    program: PathBuf,
    #[serde(default)]
    runtime: Option<PathBuf>,
    cwd: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    autostart: bool,
    #[serde(default)]
    restart_policy: Option<RestartPolicy>,
    #[serde(default)]
    autorestart: Option<bool>,
    #[serde(default)]
    allow_multiple_instances: bool,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    child: Option<ChildIdentity>,
    #[serde(default)]
    action: Vec<ActionConfig>,
    #[serde(default)]
    web_url: Option<String>,
}
impl TryFrom<ProcessConfigInput> for ProcessConfig {
    type Error = &'static str;
    fn try_from(input: ProcessConfigInput) -> std::result::Result<Self, Self::Error> {
        let legacy = input.autorestart.map(|value| if value { RestartPolicy::Always } else { RestartPolicy::Never });
        let restart_policy = match (input.restart_policy, legacy) {
            (Some(current), Some(old)) if current != old => return Err("conflicting restart_policy and legacy autorestart"),
            (Some(current), _) => current,
            (_, Some(old)) => old,
            (None, None) => RestartPolicy::Never,
        };
        Ok(Self { id: input.id, name: input.name, program: input.program, runtime: input.runtime,
            cwd: input.cwd, args: input.args, autostart: input.autostart, restart_policy,
            allow_multiple_instances: input.allow_multiple_instances, env: input.env, child: input.child, action: input.action, web_url: input.web_url })
    }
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
        Ok(Self { port: 0, network_access: false, _legacy_token: None, debug: false, open_dashboard_on_launch: false, stop_managed_on_exit: false, terminal_retention_mib: default_terminal_retention(), process: vec![] })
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
        // Do not include parse errors with source snippets: they may contain user data.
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
        ensure!(!self.network_access || self.port != 0, "Network access requires a fixed nonzero dashboard port");
        let mut ids = HashSet::new();
        for p in &self.process {
            ensure!(valid_id(&p.id), "invalid process ID");
            // Prefix log names to avoid reserved Windows device names.
            ensure!(ids.insert(&p.id), "duplicate process ID: {}", p.id);
            ensure!(!p.name.trim().is_empty(), "empty process name");
            crate::launch::validate(p)?;
            if let Some(url) = &p.web_url {
                validate_web_url(url).with_context(|| format!("{}: invalid web_url", p.id))?;
            }
            ensure!(p.action.len() <= MAX_ACTIONS, "{}: at most {MAX_ACTIONS} actions per application", p.id);
            let mut action_ids = HashSet::new();
            for a in &p.action {
                ensure!(valid_id(&a.id), "{}: invalid action ID", p.id);
                ensure!(action_ids.insert(&a.id), "{}: duplicate action ID: {}", p.id, a.id);
                ensure!(!a.name.trim().is_empty() && a.name.chars().count() <= MAX_ACTION_NAME, "{}: action name must be 1-{MAX_ACTION_NAME} characters", p.id);
                ensure!(ACTION_ICONS.contains(&a.icon.as_str()), "{}: unknown action icon", p.id);
                crate::launch::validate_command(&a.command()).with_context(|| format!("{}: invalid action {}", p.id, a.id))?;
            }
        }
        Ok(())
    }
}

fn parse_nonzero_port(port_str: &str) -> Result<u16> {
    ensure!(!port_str.is_empty() && port_str.bytes().all(|b| b.is_ascii_digit()), "invalid port");
    let port: u16 = port_str.parse().context("invalid port")?;
    ensure!(port != 0, "port must be nonzero");
    Ok(port)
}

pub fn validate_web_url(url: &str) -> Result<()> {
    ensure!(!url.is_empty() && url.len() <= 512, "web_url must be 1–512 bytes");
    ensure!(
        !url.bytes().any(|b| b <= 0x20 || b == 0x7f) && !url.chars().any(char::is_whitespace),
        "web_url must not contain whitespace or control characters"
    );
    if let Some(rest) = url.strip_prefix(':') {
        let (port_str, tail) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        parse_nonzero_port(port_str)?;
        ensure!(!tail.starts_with("//"), "port-relative web_url path must not start with '//'");
        return Ok(());
    }
    let after_scheme = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .context("web_url must use http://, https://, or :port")?;
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    ensure!(!authority.is_empty(), "web_url is missing host");
    ensure!(!authority.contains('@'), "web_url must not contain credentials");
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, rest)) = after_open.split_once(']') else {
            anyhow::bail!("web_url has unclosed IPv6 host");
        };
        ensure!(
            !ipv6.is_empty()
                && ipv6.contains(':')
                && ipv6.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.'),
            "web_url has invalid IPv6 host"
        );
        if !rest.is_empty() {
            let port_str = rest.strip_prefix(':').context("web_url has invalid port separator")?;
            parse_nonzero_port(port_str)?;
        }
    } else {
        let (host, port_opt) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        ensure!(
            !host.is_empty()
                && !host.starts_with('.')
                && !host.ends_with('.')
                && !host.starts_with('-')
                && !host.ends_with('-')
                && !host.contains("..")
                && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'),
            "web_url has invalid host"
        );
        if let Some(port_str) = port_opt {
            parse_nonzero_port(port_str)?;
        }
    }
    Ok(())
}

// The lock record contains an endpoint only after a confirmed readiness
// exchange. Check the actual listener owner and process creation identity before
// trusting the recorded instance identity.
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

fn loopback_listeners() -> Result<Vec<(u16, u32)>> {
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
        // Loopback and wildcard listeners are both reachable at 127.0.0.1.
        return Ok(rows.iter().filter(|row| row.dwLocalAddr.to_ne_bytes() == [127, 0, 0, 1] || row.dwLocalAddr == 0)
            .map(|row| (u16::from_be(row.dwLocalPort as u16), row.dwOwningPid)).collect());
    }
    anyhow::bail!("TCP listener table changed during verification")
}

fn listener_owned(port: u16, pid: u32) -> Result<bool> {
    let rows = loopback_listeners()?;
    let mut matching = rows.iter().filter(|row| row.0 == port);
    Ok(matching.next() == Some(&(port, pid)) && matching.next().is_none())
}

// Resolve only a unique actual loopback listener owned by the SCM process.
// Never read the protected service configuration or probe arbitrary local web servers.
fn unique_service_port(rows: &[(u16, u32)], pid: u32) -> Result<u16> {
    ensure!(pid != 0, "Invalid service process identity");
    let mut ports = rows.iter().filter(|row| row.1 == pid && row.0 != 0);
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
        assert_eq!(unique_service_port(&[(9123,42),(8787,17)],42).unwrap(),9123);
        assert!(unique_service_port(&[(8787,17)],42).is_err());
        assert!(unique_service_port(&[(9123,42),(9124,42)],42).is_err());
        assert!(unique_service_port(&[(9123,42),(9123,17)],42).is_err());
        assert!(unique_service_port(&[(9123,0)],0).is_err());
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
    fn restart_policy_migrates_legacy_input_and_serializes_only_canonical() {
        let fixture = r#"id="test"
name="Test"
program='C:\Apps\test.exe'
cwd='C:\Apps'
"#;
        for (fields, expected) in [
            ("", RestartPolicy::Never),
            ("autorestart=false", RestartPolicy::Never),
            ("autorestart=true", RestartPolicy::Always),
            ("restart_policy=\"on_failure\"", RestartPolicy::OnFailure),
            ("restart_policy=\"always\"\nautorestart=true", RestartPolicy::Always),
            ("restart_policy=\"never\"\nautorestart=false", RestartPolicy::Never),
        ] {
            let config: ProcessConfig = toml::from_str(&format!("{fixture}{fields}")).unwrap();
            assert_eq!(config.restart_policy, expected);
            let serialized = toml::to_string(&config).unwrap();
            assert!(!serialized.contains("autorestart"));
            assert!(serialized.contains("restart_policy"));
            assert_eq!(toml::from_str::<ProcessConfig>(&serialized).unwrap().restart_policy, expected);
            let serialized = serde_json::to_value(&config).unwrap();
            assert!(serialized.get("autorestart").is_none());
            assert!(serialized.get("restart_policy").is_some());
        }
        for fields in [
            "restart_policy=\"never\"\nautorestart=true",
            "restart_policy=\"on_failure\"\nautorestart=true",
            "restart_policy=\"always\"\nautorestart=false",
            "restart_policy=\"invalid\"",
            "restart_polciy=\"never\"",
        ] {
            assert!(toml::from_str::<ProcessConfig>(&format!("{fixture}{fields}")).is_err(), "{fields}");
        }
        let mut legacy = serde_json::to_value(&config().process[0]).unwrap();
        legacy.as_object_mut().unwrap().remove("restart_policy");
        legacy["autorestart"] = true.into();
        assert_eq!(serde_json::from_value::<ProcessConfig>(legacy.clone()).unwrap().restart_policy, RestartPolicy::Always);
        legacy["restart_policy"] = "never".into();
        assert!(serde_json::from_value::<ProcessConfig>(legacy).is_err());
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
        assert!(!c.network_access);
        // A legacy access token still loads but is never written back.
        assert!(!toml::to_string(&config()).unwrap().contains("token"));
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
        c.port = 0;
        assert!(c.validate().is_ok());
        assert!(c.validate_service_port().is_err());
        c.network_access = true;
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
    const ACTIONS: &str = r#"
[[process.action]]
id = "update"
name = "Update"
icon = "update"
program = 'C:\Apps\updater.exe'
cwd = 'C:\Apps'
args = ["--channel", "stable"]
requires_app_stopped = true
confirm_before_run = true

[[process.action]]
id = "clean-cache"
name = "Clean cache"
icon = "clean"
program = 'C:\Apps\clean.cmd'
cwd = 'C:\Apps'

[[process.action]]
id = "logs"
name = "Collect logs"
icon = "logs"
program = 'C:\Apps\logs.ps1'
runtime = 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
cwd = 'C:\Apps'
args = ["-Verbose"]

[[process.action]]
id = "1-tool"
name = "Tool"
icon = "tool"
program = 'C:\Apps\tool.py'
runtime = 'C:\Python312\python.exe'
cwd = 'C:\Apps\work'
"#;
    const BASE: &str = r#"port = 8787
[[process]]
id = "test"
name = "Test"
program = 'C:\Apps\test.exe'
cwd = 'C:\Apps'
"#;
    #[test]
    fn configuration_without_actions_loads_and_writes_none() {
        let c = Config::parse(BASE).unwrap();
        assert!(c.process[0].action.is_empty());
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(!text.contains("action"));
        assert!(Config::parse(&text).unwrap().process[0].action.is_empty());
        assert!(config().process[0].action.is_empty());
    }
    #[test]
    fn valid_actions_roundtrip_in_order() {
        let c = Config::parse(&format!("{BASE}{ACTIONS}")).unwrap();
        let actions = &c.process[0].action;
        assert_eq!(actions.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["update", "clean-cache", "logs", "1-tool"]);
        assert_eq!(actions[0].args, ["--channel", "stable"]);
        assert!(actions[0].requires_app_stopped && actions[0].confirm_before_run);
        assert!(!actions[1].requires_app_stopped && !actions[1].confirm_before_run && actions[1].args.is_empty() && actions[1].runtime.is_none());
        assert_eq!(actions[3].runtime.as_deref(), Some(Path::new(r"C:\Python312\python.exe")));
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("[[process.action]]"));
        let again = Config::parse(&text).unwrap();
        assert!(again.process[0] == c.process[0]);
        assert_eq!(toml::to_string_pretty(&again).unwrap(), text);
        // Action IDs are scoped to their application.
        let mut c = c;
        let mut other = c.process[0].clone();
        other.id = "other".into();
        c.process.push(other);
        assert!(c.validate().is_ok());
    }
    #[test]
    fn rejects_invalid_actions() {
        let valid = Config::parse(&format!("{BASE}{ACTIONS}")).unwrap();
        let reject = |edit: &dyn Fn(&mut ActionConfig)| {
            let mut c = valid.clone();
            edit(&mut c.process[0].action[0]);
            c.validate().is_err()
        };
        assert!(reject(&|a| a.id = "clean-cache".into()));
        assert!(reject(&|a| a.id = "Update".into()));
        assert!(reject(&|a| a.id = "up date".into()));
        assert!(reject(&|a| a.id = String::new()));
        assert!(reject(&|a| a.id = "a".repeat(49)));
        assert!(reject(&|a| a.name = "  ".into()));
        assert!(reject(&|a| a.name = "n".repeat(65)));
        assert!(!reject(&|a| a.name = "n".repeat(64)));
        assert!(reject(&|a| a.icon = "rocket".into()));
        assert!(reject(&|a| a.icon = "<svg/>".into()));
        assert!(reject(&|a| a.program = "updater.exe".into()));
        assert!(reject(&|a| a.cwd = "Apps".into()));
        assert!(reject(&|a| a.program = r"C:\Apps\run.txt".into()));
        assert!(reject(&|a| a.args.push("a\0b".into())));
        assert!(reject(&|a| a.runtime = Some(r"C:\Python312\python.exe".into())));
        assert!(reject(&|a| { a.program = r"C:\Apps\run.bat".into(); }));
        assert!(!reject(&|a| { a.program = r"C:\Apps\run.bat".into(); a.args.clear(); }));
        assert!(reject(&|a| { a.program = r"C:\Apps\%TEMP%.bat".into(); a.args.clear(); }));
        assert!(reject(&|a| a.program = r"C:\Apps\run.ps1".into()));
        assert!(reject(&|a| { a.program = r"C:\Apps\run.ps1".into(); a.runtime = Some(r"C:\Python312\python.exe".into()); }));
        let mut c = valid.clone();
        let template = c.process[0].action[0].clone();
        c.process[0].action = (0..16).map(|i| ActionConfig { id: format!("a{i}"), ..template.clone() }).collect();
        assert!(c.validate().is_ok());
        c.process[0].action.push(ActionConfig { id: "a16".into(), ..template });
        assert!(c.validate().is_err());
        for field in ["env = { A = \"b\" }", "icon_path = 'C:\\x.png'", "autostart = true"] {
            assert!(Config::parse(&format!("{BASE}{ACTIONS}{field}\n")).is_err(), "{field}");
        }
        assert!(Config::parse(&format!("{BASE}{ACTIONS}")).is_ok());
    }
    #[test]
    fn rejects_relative_and_shell_expanding_paths() {
        let mut c = config();
        c.process[0].program = "test.exe".into();
        assert!(c.validate().is_err());
        c.process[0].program = r"C:\%TEMP%\run.bat".into();
        assert!(c.validate().is_err());
    }
    #[test]
    fn web_url_absent_loads_none_and_omits_on_serialize() {
        let c = Config::parse(BASE).unwrap();
        assert_eq!(c.process[0].web_url, None);
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(!text.contains("web_url"));
        let dir = std::env::temp_dir().join(format!("pm-web-url-none-{}", random_token().unwrap()));
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        let snapshot = crate::manager::Entry::new_idle(c.process[0].clone(), history).snapshot();
        let json = serde_json::to_value(&snapshot).unwrap();
        assert!(json.get("web_url").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn web_url_valid_roundtrips_and_appears_in_snapshot() {
        let dir = std::env::temp_dir().join(format!("pm-web-url-valid-{}", random_token().unwrap()));
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        for link in [
            "http://127.0.0.1:8188/",
            "https://my-app.tail1234.ts.net/ui",
            "http://[::1]:8080/",
            ":8188",
            ":8188/ui?x=1",
        ] {
            let input = format!("{BASE}web_url = \"{link}\"\n");
            let c = Config::parse(&input).unwrap();
            assert_eq!(c.process[0].web_url.as_deref(), Some(link));
            let text = toml::to_string_pretty(&c).unwrap();
            let again = Config::parse(&text).unwrap();
            assert_eq!(again.process[0].web_url.as_deref(), Some(link));
            let snapshot = crate::manager::Entry::new_idle(again.process[0].clone(), history.clone()).snapshot();
            let json = serde_json::to_value(&snapshot).unwrap();
            assert_eq!(json.get("web_url").and_then(|v| v.as_str()), Some(link));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn web_url_rejects_unsafe_and_malformed_values() {
        let too_long = format!("http://127.0.0.1/{}", "a".repeat(500));
        for bad in [
            "",
            "javascript:alert(1)",
            "file:///C:/app",
            "ftp://127.0.0.1/",
            "data:text/html,hi",
            "http://user:pass@127.0.0.1:8080/",
            "http://127.0.0.1:0",
            "http://127.0.0.1:70000",
            "http://:8080",
            "http://",
            ":0",
            ":70000",
            ":+80",
            ":8080//evil",
            "http://exam ple.com",
            too_long.as_str(),
        ] {
            let mut c = config();
            c.process[0].web_url = Some(bad.to_owned());
            assert!(c.validate().is_err(), "expected rejection for {bad:?}");
        }
    }
}
