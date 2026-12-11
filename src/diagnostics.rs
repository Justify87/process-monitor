//! Synchronous bounded monitor logging, using the existing tracing subscriber.
//! Managed application stdout/stderr is deliberately a separate retention policy.
use std::{fs::{self, File, OpenOptions}, io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf}, sync::{Mutex, atomic::{AtomicU64, Ordering}}};
use anyhow::{Context, Result};

const LIMIT: u64 = 2 * 1024 * 1024;
static LOST: AtomicU64 = AtomicU64::new(0);
pub fn lost_writes() -> u64 { LOST.load(Ordering::Relaxed) }

struct Bounded {
    current: PathBuf,
    previous: PathBuf,
    limit: u64,
    lost: &'static AtomicU64,
}

impl Bounded {
    fn new(path: &Path, limit: u64, lost: &'static AtomicU64) -> Self {
        Self { current: path.to_owned(), previous: path.with_file_name("monitor.previous.log"), limit, lost }
    }
    fn length(path: &Path) -> io::Result<u64> {
        match fs::metadata(path) {
            Ok(m) => Ok(m.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }
    // Existing logs from older versions may already exceed the retention limit.
    // Keep their most recent bytes, without allocating the whole file.
    fn trim(path: &Path, limit: u64) -> io::Result<()> {
        let size = Self::length(path)?;
        if size <= limit { return Ok(()); }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(size - limit))?;
        let mut tail = Vec::new();
        file.take(limit).read_to_end(&mut tail)?;
        let mut target = OpenOptions::new().write(true).truncate(true).open(path)?;
        target.write_all(&tail)
    }
    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        let length = Self::length(&self.current)?;
        if length.saturating_add(data.len() as u64) > self.limit {
            Self::trim(&self.current, self.limit)?;
            // No persistent open writer handle prevents rotation on Windows.
            fs::rename(&self.current, &self.previous)?;
        }
        Self::trim(&self.previous, self.limit)?;
        let mut file = OpenOptions::new().create(true).append(true).open(&self.current)?;
        // The configuration-directory owner is the only supported writer.
        // Never allow our write to exceed the cap, even after an external edit.
        if file.metadata()?.len().saturating_add(data.len() as u64) > self.limit {
            return Err(io::Error::other("monitor log exceeds retention limit"));
        }
        file.write_all(data)
    }
}
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        let data = if bytes.len() as u64 > self.limit {
            // Avoid partial diagnostic events and accidental secret disclosure
            // from arbitrarily large formatting payloads.
            &b"[oversized monitor diagnostic omitted]\n"[..]
        } else { bytes };
        if data.len() as u64 > self.limit || self.append(data).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
            // Do not recursively emit tracing events or fail product operations.
            // The sticky counter is independently visible in the dashboard.
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub fn initialize(path: &Path) -> Result<()> {
    let dir = path.parent().context("missing diagnostics directory")?;
    let level = match std::env::var("PM_LOG").as_deref() {
        Ok("debug") => tracing::Level::DEBUG,
        Ok("trace") => tracing::Level::TRACE,
        _ if crate::config::Config::load(path).is_ok_and(|config| config.debug) => tracing::Level::DEBUG,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt().with_ansi(false).with_target(false)
        .with_max_level(level).with_writer(Mutex::new(Bounded::new(&dir.join("monitor.log"), LIMIT, &LOST)))
        .try_init().map_err(|e| anyhow::anyhow!("initialize diagnostics: {e}"))?;
    std::panic::set_hook(Box::new(|info| {
        tracing::error!(location = ?info.location(), "unexpected panic");
    }));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "monitor starting");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotates_during_uptime_and_degrades_without_growth_when_blocked() {
        use std::os::windows::fs::OpenOptionsExt;
        static FAILURES: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("pm-log-{}", crate::config::random_token().unwrap()));
        fs::create_dir(&dir).unwrap();
        let log = dir.join("monitor.log");
        let previous = dir.join("monitor.previous.log");
        let mut writer = Bounded::new(&log, 64, &FAILURES);
        writer.write_all(&[b'a'; 48]).unwrap();
        writer.write_all(&[b'b'; 48]).unwrap();
        assert_eq!(fs::read(&previous).unwrap(), vec![b'a'; 48]);
        assert_eq!(fs::read(&log).unwrap(), vec![b'b'; 48]);
        let blocked = OpenOptions::new().read(true).share_mode(3).open(&log).unwrap();
        writer.write_all(&[b'c'; 48]).unwrap();
        assert_eq!(FAILURES.load(Ordering::Relaxed), 1);
        assert_eq!(fs::read(&log).unwrap(), vec![b'b'; 48]);
        drop(blocked);
        writer.write_all(&[b'd'; 48]).unwrap();
        assert_eq!(fs::read(&previous).unwrap(), vec![b'b'; 48]);
        assert_eq!(fs::read(&log).unwrap(), vec![b'd'; 48]);
        // A previous startup-only logger could leave oversized logs behind.
        fs::write(&log, [b'x'; 200]).unwrap();
        writer.write_all(b"resumed\n").unwrap();
        assert_eq!(fs::metadata(&previous).unwrap().len(), 64);
        assert_eq!(fs::read(&log).unwrap(), b"resumed\n");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn unavailable_log_does_not_fail_the_calling_operation() {
        static FAILURES: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("pm-log-{}", crate::config::random_token().unwrap()));
        let mut writer = Bounded::new(&dir.join("monitor.log"), 64, &FAILURES);
        writer.write_all(b"first\n").unwrap();
        assert_eq!(FAILURES.load(Ordering::Relaxed), 1);
        fs::create_dir(&dir).unwrap();
        writer.write_all(b"second\n").unwrap();
        assert_eq!(fs::read(dir.join("monitor.log")).unwrap(), b"second\n");
        fs::remove_dir_all(dir).unwrap();
    }
}
