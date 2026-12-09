use anyhow::{Result, ensure, Context};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::{Path, PathBuf}};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub debug: bool,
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
}

pub fn random_token() -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 32];
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    ensure!(status == 0, "Windows random generator failed");
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

// Exclusive lock for a configuration directory, held for the life of the monitor.
pub fn acquire(path: &Path) -> Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = path.parent().context("missing configuration directory")?;
    std::fs::create_dir_all(dir).context("create configuration directory")?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .share_mode(1).open(dir.join("monitor.lock"))
        .context("configuration is already in use or the directory is not writable")?;
    file.set_len(0)?;
    Ok(file)
}

impl Config {
    pub fn initial() -> Result<Self> {
        Ok(Self { port: 0, token: random_token()?, debug: false, process: vec![] })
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
        // Do not include parse errors with source snippets: they may contain the token.
        let config: Self = toml::from_str(&text).map_err(|_| anyhow::anyhow!("invalid TOML configuration or unknown/missing field"))?;
        config.validate()?;
        Ok(config)
    }

    // Services need a predictable endpoint; desktop port zero means OS-assigned.
    pub fn validate_service_port(&self) -> Result<()> {
        ensure!(self.port != 0, "Windows service requires a fixed nonzero dashboard port");
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.token.len() == 64 && self.token.bytes().all(|b| b.is_ascii_hexdigit()) && self.token != "0".repeat(64), "token must be a randomly generated 64-character hexadecimal string");
        let mut ids = HashSet::new();
        for p in &self.process {
            ensure!(!p.id.is_empty() && p.id.len() <= 48 && p.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "invalid process ID");
            // Prefix log names to avoid reserved Windows device names.
            ensure!(ids.insert(&p.id), "duplicate process ID: {}", p.id);
            ensure!(!p.name.trim().is_empty(), "empty process name");
            ensure!(p.program.is_absolute() && p.cwd.is_absolute(), "{}: absolute program and cwd required", p.id);
            ensure!(!p.program.to_string_lossy().contains('\0') && !p.cwd.to_string_lossy().contains('\0') && p.args.iter().all(|a| !a.contains('\0')), "{}: NUL in command", p.id);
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

pub fn existing_url(path: &Path) -> Result<String> {
    use std::{io::Read, os::windows::fs::OpenOptionsExt};
    let dir = path.parent().context("missing configuration directory")?;
    let mut file = std::fs::OpenOptions::new().read(true).share_mode(3).open(dir.join("monitor.lock"))?;
    let mut url = String::new();
    file.by_ref().take(256).read_to_string(&mut url)?;
    let (port, token) = url.strip_prefix("http://127.0.0.1:").and_then(|s| s.split_once("/#"))
        .context("Monitor is starting or shutting down. Try opening it again.")?;
    ensure!(port.parse::<u16>().is_ok_and(|p| p != 0) && token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid monitor endpoint");
    Ok(url)
}

pub fn record_url(lock: &mut std::fs::File, url: &str) -> Result<()> {
    use std::io::{Write, Seek, SeekFrom};
    lock.set_len(0)?;
    lock.seek(SeekFrom::Start(0))?;
    write!(lock, "{url}")?;
    lock.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_ne!(c.token, Config::initial().unwrap().token);
        c.save(&path).unwrap();
        c.debug = true;
        c.port = 12345;
        c.save(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(loaded.debug);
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
        let endpoint = format!("http://127.0.0.1:8787/#{}", random_token().unwrap());
        record_url(&mut lock, &endpoint).unwrap();
        assert!(acquire(&path).is_err());
        assert_eq!(existing_url(&path).unwrap(), endpoint);
        drop(lock);
        let lock = acquire(&path).unwrap();
        assert!(existing_url(&path).is_err());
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
