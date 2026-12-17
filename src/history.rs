//! Sole durable application-terminal store. Legacy process-*.log files are outside it.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap, fs::{self, File, OpenOptions}, io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt}, path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::{SystemTime, UNIX_EPOCH},
};
const MIB: u64 = 1024 * 1024;
const MAX_RECORDS: usize = 128;
const MAX_META: u64 = 16 * 1024;
const REPARSE: u32 = 0x400;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recording { Recording, Complete, Limited, Incomplete }

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    version: u8,
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub started_ms: u64,
    pub committed: u64,
    pub recording: Recording,
    /// Present only for a configured action run; `app_id`/`app_name` then
    /// name its parent application. Version-1 records without them load as
    /// application console sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_name: Option<String>,
}
impl Session {
    pub fn new(id: String, app_id: &str, app_name: &str) -> Self {
        Self { version: 1, id, app_id: app_id.to_owned(),
            app_name: app_name.chars().take(512).collect(),
            started_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            committed: 0, recording: Recording::Recording, action_id: None, action_name: None }
    }
    pub fn for_action(mut self, action_id: &str, action_name: &str) -> Self {
        self.action_id = Some(action_id.to_owned());
        self.action_name = Some(action_name.chars().take(512).collect());
        self
    }
    fn valid(&self) -> bool {
        valid_session(&self.id) && valid_app(&self.app_id)
            && self.action_id.as_deref().is_none_or(valid_app)
            && self.action_id.is_some() == self.action_name.is_some()
    }
}

struct Record {
    meta: Session,
    physical: u64,
    reservation: u64,
    pins: Arc<AtomicUsize>,
    blocked: bool,
    active: bool,
    ready: bool,
    pruning: bool,
}
impl Record {
    fn charge(&self) -> u64 { self.physical.max(self.reservation) }
}
#[derive(Default)]
struct Catalog {
    records: HashMap<String, Record>,
    error: Option<String>,
}
#[derive(Serialize)]
pub struct HistoryStatus {
    pub limit_bytes: u64,
    pub charged_bytes: u64,
    pub records: usize,
    pub record_limit: usize,
    pub blocked_records: usize,
    pub over_budget: bool,
    pub error: Option<String>,
}
pub struct History {
    root: PathBuf,
    limit: u64,
    count_limit: usize,
    catalog: Mutex<Catalog>,
    admission: Mutex<()>,
    #[cfg(test)]
    recorder_stall: Mutex<Option<RecorderStall>>,
}

// Test-only rendezvous at the recorder's first write boundary. The release
// sender is owned by the test; dropping it on unwind also releases the worker.
#[cfg(test)]
struct RecorderStall {
    app: String,
    entered: std::sync::mpsc::Sender<std::time::Instant>,
    release: std::sync::mpsc::Receiver<()>,
}

fn valid_session(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_app(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn regular(path: &Path, directory: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    ensure!(m.file_attributes() & REPARSE == 0 &&
        if directory { m.is_dir() } else { m.is_file() }, "unsafe terminal store path");
    Ok(m)
}
fn publish(dir: &Path, meta: &Session) -> Result<()> {
    let _directory = directory_handle(dir)?;
    let temp = dir.join("meta.tmp");
    let target = dir.join("meta.toml");
    if target.exists() { regular(&target, false)?; }
    let bytes = toml::to_string(meta)?;
    ensure!(bytes.len() as u64 <= MAX_META, "terminal metadata too large");
    let mut file = OpenOptions::new().create_new(true).write(true).open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}
fn read_meta(dir: &Path) -> Result<Record> {
    let _directory = directory_handle(dir)?;
    let path = dir.join("meta.toml");
    let mut text = String::new();
    open_original(&path, false)?.take(MAX_META + 1).read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= MAX_META, "terminal metadata too large");
    let mut meta: Session = toml::from_str(&text)?;
    ensure!(meta.version == 1 && meta.valid()
        && dir.file_name().and_then(|n| n.to_str()) == Some(format!("session-{}", meta.id).as_str()),
        "invalid terminal metadata identity");
    let data = dir.join("output.vt");
    let physical = match regular(&data, false) {
        Ok(m) => m.len(),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => 0,
        Err(e) => return Err(e),
    };
    let temp = dir.join("meta.tmp");
    if temp.exists() { regular(&temp, false)?; fs::remove_file(&temp)?; }
    let mut blocked = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !matches!(entry.file_name().to_str(), Some("meta.toml" | "output.vt")) { blocked = true; }
    }
    let old = meta.committed;
    meta.committed = meta.committed.min(physical);
    if meta.recording == Recording::Recording || old != physical {
        meta.recording = Recording::Incomplete;
        if let Err(e) = publish(dir, &meta) {
            tracing::warn!(error=%e, "could not publish recovered terminal metadata");
            blocked = true;
        }
    }
    Ok(Record { meta, physical, reservation: 0, pins: Arc::new(AtomicUsize::new(0)), blocked, active: false, ready: true, pruning: false })
}
impl History {
    pub fn open(root: PathBuf, limit_mib: u64) -> Arc<Self> {
        Self::open_limits(root, limit_mib * MIB, MAX_RECORDS)
    }
    pub(crate) fn open_limits(root: PathBuf, limit: u64, count_limit: usize) -> Arc<Self> {
        let mut catalog = Catalog::default();
        let recovered = (|| -> Result<()> {
            let parent = root.parent().context("missing terminal store parent")?;
            fs::create_dir_all(parent)?;
            regular(parent, true)?;
            fs::create_dir_all(&root)?;
            regular(&root, true)?;
            let _parent = directory_handle(parent)?;
            let _root = directory_handle(&root)?;
            for entry in fs::read_dir(&root)? {
                let entry = entry?;
                match read_meta(&entry.path()) {
                    Ok(record) => { catalog.records.insert(record.meta.id.clone(), record); }
                    Err(e) => {
                        tracing::warn!(error=%e, "unrecognized terminal record preserved");
                        catalog.error = Some("Terminal history contains unaccounted files; new recordings are disabled".into());
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = recovered {
            tracing::error!(error=%e, "terminal store unavailable; native capture remains enabled");
            catalog.error = Some("Terminal history requires recovery; existing data was preserved".into());
        }
        let history = Arc::new(Self { root, limit, count_limit, catalog: Mutex::new(catalog), admission: Mutex::new(()),
            #[cfg(test)] recorder_stall: Mutex::new(None),
        });
        let recovered = history.catalog.lock().unwrap().error.is_none();
        if recovered {
            if let Err(e) = history.prune(0, false) {
                tracing::warn!(error=%e, "existing terminal store exceeds reclaimable retention");
            }
        }
        history
    }
    #[cfg(test)]
    pub(crate) fn stall_recording_for_test(&self, app: &str)
        -> (std::sync::mpsc::Receiver<std::time::Instant>, std::sync::mpsc::Sender<()>) {
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let mut slot = self.recorder_stall.lock().unwrap();
        assert!(slot.is_none(), "recorder test gate already armed");
        *slot = Some(RecorderStall { app: app.to_owned(), entered, release: wait });
        (observed, release)
    }
    #[cfg(test)]
    pub(crate) fn apply_test_recorder_stall(&self, app: &str) {
        let stall = {
            let mut slot = self.recorder_stall.lock().unwrap();
            if slot.as_ref().is_some_and(|gate| gate.app == app) { slot.take() } else { None }
        };
        // Do not hold the catalog, admission or fixture mutex while blocked.
        // Entry acknowledgement is not proof of native process readiness.
        if let Some(gate) = stall {
            if gate.entered.send(std::time::Instant::now()).is_ok() {
                let _ = gate.release.recv();
            }
        }
    }
    pub fn path(&self, id: &str) -> PathBuf { self.dir(id).join("output.vt") }
    fn dir(&self, id: &str) -> PathBuf { self.root.join(format!("session-{id}")) }
    fn charged(c: &Catalog) -> u64 {
        c.records.values().fold(0u64, |sum, r| sum.saturating_add(r.charge()))
    }
    // Admission serializes reservation and pruning, but no file I/O is
    // performed under the catalog lock. Readers/status and other finalizers
    // stay responsive even while storage admission is blocked by the OS.
    fn prune(&self, reserve: u64, new_record: bool) -> Result<()> {
        loop {
            let id = {
                let mut catalog = self.catalog.lock().unwrap();
                if catalog.records.len().saturating_add(usize::from(new_record)) <= self.count_limit &&
                    Self::charged(&catalog).saturating_add(reserve) <= self.limit { return Ok(()); }
                let id = catalog.records.values()
                    .filter(|r| r.ready && !r.active && !r.pruning && r.meta.recording != Recording::Recording && r.pins.load(Ordering::Acquire) == 0 && !r.blocked)
                    .min_by_key(|r| (r.meta.started_ms, r.meta.id.clone()))
                    .map(|r| r.meta.id.clone()).context("terminal retention has no reclaimable capacity")?;
                catalog.records.get_mut(&id).unwrap().pruning = true;
                id
            };
            let dir = self.dir(&id);
            let result = (|| -> Result<()> {
                let _logs = directory_handle(self.root.parent().context("missing log directory")?)?;
                let _root = directory_handle(&self.root)?;
                let session = directory_handle(&dir)?;
                // Inspect before deleting anything. Preserve foreign entries and
                // keep the full conservative charge if a deletion is denied.
                for entry in fs::read_dir(&dir)? {
                    ensure!(matches!(entry?.file_name().to_str(), Some("meta.toml" | "output.vt")),
                        "unexpected file in terminal session");
                }
                let data = dir.join("output.vt");
                if data.exists() { regular(&data, false)?; fs::remove_file(data)?; }
                let meta = dir.join("meta.toml");
                regular(&meta, false)?;
                fs::remove_file(meta)?;
                drop(session);
                fs::remove_dir(dir)?;
                Ok(())
            })();
            let mut catalog = self.catalog.lock().unwrap();
            if let Err(e) = result {
                tracing::warn!(error=%e, "terminal history deletion failed");
                if let Some(record) = catalog.records.get_mut(&id) { record.blocked = true; record.pruning = false; }
            } else {
                catalog.records.remove(&id);
            }
        }
    }
    pub fn begin(&self, meta: Session) -> Result<(File, u64)> {
        ensure!(meta.valid(), "invalid terminal identity");
        let reserve = (16 * MIB).min(self.limit);
        let _admission = self.admission.lock().unwrap();
        {
            let c = self.catalog.lock().unwrap();
            ensure!(c.error.is_none(), "terminal store is unavailable");
            ensure!(!c.records.contains_key(&meta.id), "duplicate terminal session");
        }
        self.prune(reserve, true)?;
        {
            let mut c = self.catalog.lock().unwrap();
            c.records.insert(meta.id.clone(), Record { meta: meta.clone(), physical: 0, reservation: reserve,
                pins: Arc::new(AtomicUsize::new(0)), blocked: false, active: true, ready: false, pruning: false });
        }
        let created = (|| -> Result<File> {
            let _logs = directory_handle(self.root.parent().context("missing log directory")?)?;
            let _root = directory_handle(&self.root)?;
            let dir = self.dir(&meta.id);
            fs::create_dir(&dir)?;
            let _session = directory_handle(&dir)?;
            publish(&dir, &meta)?;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_FLAG_OPEN_REPARSE_POINT};
            Ok(OpenOptions::new().create_new(true).write(true).share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(self.path(&meta.id))?)
        })();
        let mut c = self.catalog.lock().unwrap();
        let r = c.records.get_mut(&meta.id).context("reserved terminal record missing")?;
        match created {
            Ok(file) => { r.ready = true; Ok((file, reserve)) }
            Err(e) => {
                // A partially created session is never silently overwritten.
                r.blocked = true;
                r.meta.recording = Recording::Incomplete;
                c.error = Some("Terminal session creation failed; existing data was preserved".into());
                Err(e)
            }
        }
    }
    pub fn checkpoint(&self, id: &str, committed: u64) -> Result<()> {
        let mut meta = {
            let c = self.catalog.lock().unwrap();
            let r = c.records.get(id).context("terminal record missing")?;
            ensure!(r.active && committed <= r.reservation, "terminal reservation exceeded");
            r.meta.clone()
        };
        meta.committed = committed;
        let _logs = directory_handle(self.root.parent().context("missing log directory")?)?;
        let _root = directory_handle(&self.root)?;
        publish(&self.dir(id), &meta)?;
        let mut c = self.catalog.lock().unwrap();
        let r = c.records.get_mut(id).context("terminal record missing")?;
        r.meta = meta;
        r.physical = committed;
        Ok(())
    }
    pub fn finish(&self, id: &str, committed: u64, physical: Option<u64>, state: Recording) -> Result<()> {
        let mut meta = {
            let c = self.catalog.lock().unwrap();
            c.records.get(id).context("terminal record missing")?.meta.clone()
        };
        meta.committed = committed;
        meta.recording = state;
        let result = (|| -> Result<()> {
            let _logs = directory_handle(self.root.parent().context("missing log directory")?)?;
            let _root = directory_handle(&self.root)?;
            publish(&self.dir(id), &meta)
        })();
        let mut c = self.catalog.lock().unwrap();
        let r = c.records.get_mut(id).context("terminal record missing")?;
        if result.is_ok() { r.meta = meta; }
        else { r.meta.recording = Recording::Incomplete; r.blocked = true; }
        // Unknown physical usage remains conservatively charged to the reservation.
        r.physical = physical.unwrap_or(r.reservation);
        r.reservation = 0;
        result
    }
    pub fn deactivate(&self, id: &str) {
        if let Ok(mut c) = self.catalog.lock() {
            if let Some(record) = c.records.get_mut(id) { record.active = false; }
        }
    }
    pub fn contains_app(&self, id: &str) -> bool {
        self.catalog.lock().unwrap().records.values().any(|r| r.meta.app_id == id)
    }
    pub fn status(&self) -> HistoryStatus {
        let c = self.catalog.lock().unwrap();
        let charged = Self::charged(&c);
        HistoryStatus { limit_bytes: self.limit, charged_bytes: charged, records: c.records.len(),
            record_limit: self.count_limit, blocked_records: c.records.values().filter(|r| r.blocked).count(),
            over_budget: charged > self.limit || c.records.len() > self.count_limit, error: c.error.clone() }
    }
    pub fn sessions(&self) -> Vec<Session> {
        let c = self.catalog.lock().unwrap();
        let mut sessions = c.records.values().filter(|r| r.ready && !r.pruning).map(|r| r.meta.clone()).collect::<Vec<_>>();
        sessions.sort_by(|a,b| b.started_ms.cmp(&a.started_ms).then_with(|| a.id.cmp(&b.id)));
        sessions
    }
    pub fn pin(self: &Arc<Self>, id: &str) -> Result<(Pin, File)> {
        ensure!(valid_session(id), "invalid terminal session");
        let pin = {
            let c = self.catalog.lock().unwrap();
            ensure!(c.records.values().map(|r| r.pins.load(Ordering::Acquire)).sum::<usize>() < 8, "terminal viewer capacity reached");
            let r = c.records.get(id).context("terminal session unavailable")?;
            ensure!(r.ready && !r.pruning, "terminal session unavailable");
            r.pins.fetch_add(1, Ordering::AcqRel);
            Pin { pins: r.pins.clone(), meta: r.meta.clone() }
        };
        let _logs = directory_handle(self.root.parent().context("missing log directory")?)?;
        let _root = directory_handle(&self.root)?;
        let _session = directory_handle(&self.dir(id))?;
        let file = open_original(&self.path(id), true)?;
        Ok((pin, file))
    }
}
pub struct Pin {
    pins: Arc<AtomicUsize>,
    pub meta: Session,
}
impl Drop for Pin {
    fn drop(&mut self) { self.pins.fetch_sub(1, Ordering::AcqRel); }
}

// Hold ancestor directories against rename/delete until the file handle is
// acquired. Never follow a final-component reparse point. The open file itself
// excludes replacement for the life of a snapshot.
fn directory_handle(path: &Path) -> Result<File> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let m = file.metadata()?;
    ensure!(m.is_dir() && m.file_attributes() & REPARSE == 0, "unsafe terminal directory");
    Ok(file)
}
fn open_original(path: &Path, recording: bool) -> Result<File> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | if recording { FILE_SHARE_WRITE } else { 0 })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let m = file.metadata()?;
    ensure!(m.is_file() && m.file_attributes() & REPARSE == 0, "unsafe terminal file");
    Ok(file)
}
#[derive(Serialize)]
pub struct LegacyFile { pub name: String, pub bytes: u64 }
fn legacy_name(name: &str) -> bool {
    name.strip_prefix("process-").and_then(|s| s.strip_suffix(".log")).is_some_and(valid_app)
}
impl History {
    pub fn legacy_files(&self) -> Result<Vec<LegacyFile>> {
        let logs = self.root.parent().context("missing log directory")?;
        let _directory = directory_handle(logs)?;
        let mut files = Vec::new();
        for entry in fs::read_dir(logs)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !legacy_name(&name) { continue; }
            if let Ok(m) = regular(&entry.path(), false) {
                files.push(LegacyFile { name, bytes: m.len() });
            }
        }
        files.sort_by(|a,b| a.name.cmp(&b.name));
        Ok(files)
    }
    pub fn legacy_file(&self, name: &str) -> Result<File> {
        ensure!(legacy_name(name), "invalid legacy filename");
        let logs = self.root.parent().context("missing log directory")?;
        let _directory = directory_handle(logs)?;
        open_original(&logs.join(name), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reservations_prune_only_unpinned_finalized_sessions_and_recover() {
        let root = std::env::temp_dir().join(format!("pm-history-{}", crate::config::random_token().unwrap()));
        let history = History::open_limits(root.clone(), 32, 2);
        // Full-session reservation consumes the tiny fixture quota.
        let first = Session::new("a".repeat(64), "app", "first");
        let (mut file, limit) = history.begin(first.clone()).unwrap();
        assert_eq!(limit, 32);
        assert!(history.begin(Session::new("b".repeat(64), "app", "second")).is_err());
        file.write_all(b"hello").unwrap(); file.sync_all().unwrap(); drop(file);
        history.finish(&first.id, 5, Some(5), Recording::Complete).unwrap();
        assert!(history.begin(Session::new("b".repeat(64), "app", "second")).is_err());
        history.deactivate(&first.id);
        let pin = history.pin(&first.id).unwrap();
        assert!(history.begin(Session::new("b".repeat(64), "app", "second")).is_err());
        drop(pin);
        let second = Session::new("b".repeat(64), "app", "second");
        let (mut file, _) = history.begin(second.clone()).unwrap();
        file.write_all(b"prefix").unwrap(); file.sync_all().unwrap();
        history.checkpoint(&second.id, 6).unwrap();
        file.write_all(b"uncommitted").unwrap(); drop(file);
        assert_eq!(history.sessions().len(), 1);
        drop(history);
        let reopened = History::open_limits(root.clone(), 32, 2);
        let records = reopened.sessions();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].committed, 6);
        assert_eq!(records[0].recording, Recording::Incomplete);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn version_one_metadata_without_action_fields_loads_and_action_metadata_roundtrips() {
        let root = std::env::temp_dir().join(format!("pm-meta-{}", crate::config::random_token().unwrap()));
        let old = "c".repeat(64);
        let dir = root.join(format!("session-{old}"));
        fs::create_dir_all(&dir).unwrap();
        // Exact pre-action version-1 record layout.
        fs::write(dir.join("meta.toml"), format!("version = 1\nid = \"{old}\"\napp_id = \"app\"\napp_name = \"Old\"\nstarted_ms = 1\ncommitted = 2\nrecording = \"complete\"\n")).unwrap();
        fs::write(dir.join("output.vt"), b"ok").unwrap();
        let history = History::open_limits(root.clone(), 64 * MIB, 8);
        let records = history.sessions();
        assert_eq!(records.len(), 1);
        assert_eq!((records[0].id.as_str(), records[0].app_id.as_str(), records[0].committed), (old.as_str(), "app", 2));
        assert_eq!(records[0].recording, Recording::Complete);
        assert!(records[0].action_id.is_none() && records[0].action_name.is_none());
        let action = Session::new("d".repeat(64), "app", "Parent").for_action("clean-cache", "Clean cache");
        let (mut file, _) = history.begin(action.clone()).unwrap();
        file.write_all(b"done").unwrap(); file.sync_all().unwrap(); drop(file);
        history.finish(&action.id, 4, Some(4), Recording::Complete).unwrap();
        history.deactivate(&action.id);
        assert!(history.begin(Session::new("e".repeat(64), "app", "Parent").for_action("Bad ID", "x")).is_err());
        drop(history);
        let reopened = History::open_limits(root.clone(), 64 * MIB, 8);
        let action = reopened.sessions().into_iter().find(|s| s.id == "d".repeat(64)).unwrap();
        assert_eq!((action.app_id.as_str(), action.app_name.as_str()), ("app", "Parent"));
        assert_eq!((action.action_id.as_deref(), action.action_name.as_deref()), (Some("clean-cache"), Some("Clean cache")));
        assert_eq!(reopened.sessions().len(), 2);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn count_limit_and_denied_deletion_preserve_data_and_accounting() {
        let root = std::env::temp_dir().join(format!("pm-count-{}", crate::config::random_token().unwrap()));
        let history = History::open_limits(root.clone(), 64 * MIB, 2);
        let create = |id: &str, started_ms| {
            let mut meta = Session::new(id.repeat(64), "app", "Count fixture");
            meta.started_ms = started_ms;
            let (mut file, _) = history.begin(meta.clone()).unwrap();
            file.write_all(id.as_bytes()).unwrap();
            file.sync_all().unwrap(); drop(file);
            history.finish(&meta.id, 1, Some(1), Recording::Complete).unwrap();
            history.deactivate(&meta.id);
            meta
        };
        let a = create("a", 1);
        let b = create("b", 2);
        // Real Windows share denial, independent of the catalog pin.
        let lock = open_original(&history.path(&a.id), false).unwrap();
        let pin = history.pin(&b.id).unwrap();
        assert!(history.begin(Session::new("c".repeat(64), "app", "Third")).is_err());
        let status = history.status();
        assert_eq!(status.records, 2);
        assert_eq!(status.blocked_records, 1);
        assert_eq!(status.charged_bytes, 2);
        assert_eq!(fs::read(history.path(&a.id)).unwrap(), b"a");
        drop(pin); drop(lock);
        let c = create("c", 3);
        assert!(!history.dir(&b.id).exists());
        assert_eq!(history.status().records, 2);
        assert_eq!(fs::read(history.path(&c.id)).unwrap(), b"c");
        drop(history);
        let reopened = History::open_limits(root.clone(), 64 * MIB, 2);
        assert_eq!(reopened.status().records, 2);
        assert_eq!(reopened.status().charged_bytes, 2);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn legacy_and_managed_reads_reject_reparse_targets() {
        let root = std::env::temp_dir().join(format!("pm-reparse-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&root).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, b"outside fixture").unwrap();
        let logs = root.join("logs");
        let history = History::open_limits(logs.join("terminal-history"), 32, 2);
        let legacy = logs.join("process-link.log");
        std::os::windows::fs::symlink_file(&outside, &legacy).expect("native symlink fixture");
        assert!(history.legacy_file("process-link.log").is_err());
        assert!(history.legacy_files().unwrap().is_empty());
        let meta = Session::new("e".repeat(64), "app", "Reparse fixture");
        let (file, _) = history.begin(meta.clone()).unwrap();
        drop(file);
        history.finish(&meta.id, 0, Some(0), Recording::Complete).unwrap();
        history.deactivate(&meta.id);
        let path = history.path(&meta.id);
        fs::remove_file(&path).unwrap();
        std::os::windows::fs::symlink_file(&outside, &path).expect("native transcript symlink fixture");
        assert!(history.pin(&meta.id).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"outside fixture");
        drop(history);
        fs::remove_file(path).unwrap(); fs::remove_file(legacy).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn failed_metadata_publication_preserves_last_confirmed_prefix() {
        let root = std::env::temp_dir().join(format!("pm-meta-{}", crate::config::random_token().unwrap()));
        let history = History::open_limits(root.clone(), 32, 2);
        let session = Session::new("d".repeat(64), "app", "Metadata fixture");
        let (mut file, _) = history.begin(session.clone()).unwrap();
        file.write_all(b"prefix").unwrap(); file.sync_all().unwrap();
        history.checkpoint(&session.id, 6).unwrap();
        file.write_all(b"tail").unwrap(); file.sync_all().unwrap(); drop(file);
        let lock = open_original(&history.dir(&session.id).join("meta.toml"), false).unwrap();
        assert!(history.finish(&session.id, 10, Some(10), Recording::Complete).is_err());
        assert_eq!(history.sessions()[0].committed, 6);
        assert_eq!(history.sessions()[0].recording, Recording::Incomplete);
        assert_eq!(history.status().charged_bytes, 10);
        drop(lock); history.deactivate(&session.id); drop(history);
        let reopened = History::open_limits(root.clone(), 32, 2);
        assert_eq!(reopened.sessions()[0].committed, 6);
        assert_eq!(reopened.sessions()[0].recording, Recording::Incomplete);
        assert_eq!(fs::read(reopened.path(&session.id)).unwrap(), b"prefixtail");
        drop(reopened); fs::remove_dir_all(root).unwrap();
    }
}
