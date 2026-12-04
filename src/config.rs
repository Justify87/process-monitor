use anyhow::{Result, ensure, Context};
use serde::Deserialize;
use std::{collections::HashSet, path::{Path, PathBuf}};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub process: Vec<ProcessConfig>,
}

#[derive(Clone, Deserialize)]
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

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "configuration path must be absolute");
        let text = std::fs::read_to_string(path).context("read configuration")?;
        // Do not include parse errors with source snippets: they may contain the token.
        let config: Self = toml::from_str(&text).map_err(|_| anyhow::anyhow!("invalid TOML configuration or unknown/missing field"))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.port > 0, "port must be nonzero");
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
