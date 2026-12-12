use crate::{config::ProcessConfig, job::Job};
use serde::Serialize;
use std::{path::PathBuf, time::{Duration, Instant}};

const MAX_RETRIES: u8 = 5;
const RETRY_DELAY: Duration = Duration::from_secs(5);
const STABLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Phase { Stopped, Running, Stopping, RestartWait, Exited, Failed, Unknown }

#[derive(Serialize)]
pub struct Snapshot {
    id: String,
    name: String,
    phase: Phase,
    root_pid: Option<u32>,
    active_processes: Option<u32>,
    uptime_seconds: Option<u64>,
    last_exit: Option<u32>,
    error: Option<String>,
    autorestart: bool,
    retries: u8,
    editable: bool,
}

pub struct Entry {
    config: ProcessConfig,
    log: PathBuf,
    output: crate::terminal::Output,
    job: Option<Job>,
    phase: Phase,
    started: Option<Instant>,
    pending: Option<Instant>,
    desired: bool,
    stopping: bool,
    retries: u8,
    exit: Option<u32>,
    error: Option<String>,
    observation_error: Option<String>,
    active: Option<u32>,
    pid: Option<u32>,
    service: bool,
}

impl Entry {
    pub fn new(config: ProcessConfig, logs: &std::path::Path) -> Self {
        let log = logs.join(format!("process-{}.log", config.id));
        let desired = config.autostart;
        let mut e = Self { config, log, output:crate::terminal::output(), job:None, phase:Phase::Stopped, started:None, pending:None, desired, stopping:false, retries:0, exit:None, error:None, observation_error:None, active:Some(0), pid:None, service:false };
        if desired { e.pending = Some(Instant::now()); e.phase = Phase::RestartWait; }
        e
    }
    pub fn for_service(mut self, service: bool) -> Self { self.service = service; self }
    pub fn id(&self) -> &str { &self.config.id }
    pub fn terminal(&self) -> (PathBuf, tokio::sync::watch::Receiver<crate::terminal::OutputState>) {
        (self.log.clone(), self.output.subscribe())
    }
    pub fn config(&self) -> &ProcessConfig { &self.config }
    pub fn editable(&self) -> bool { self.job.is_none() && self.pending.is_none() }
    pub fn new_idle(config: ProcessConfig, logs: &std::path::Path) -> Self {
        let mut entry = Self::new(config, logs);
        entry.pending = None;
        entry.desired = false;
        entry.phase = Phase::Stopped;
        entry
    }
    fn retry(&mut self, now: Instant) {
        self.pending = None;
        if self.desired && self.config.autorestart && self.retries < MAX_RETRIES {
            self.retries += 1;
            self.pending = Some(now + RETRY_DELAY);
            self.phase = Phase::RestartWait;
            tracing::debug!(process = %self.config.id, retry = self.retries, "automatic restart scheduled");
        } else {
            self.desired = false;
        }
    }
    fn launch(&mut self) {
        if self.job.is_some() { return; }
        self.pending = None;
        self.stopping = false;
        self.error = None;
        self.observation_error = None;
        let result = if self.service { crate::service_security::workload(&self.config) } else { Ok(Vec::new()) }
            .and_then(|_guards| Job::launch(&self.config, &self.log, self.output.clone()));
        match result {
            Ok(job) => {
                self.pid = Some(job.pid);
                self.active = None;
                self.job = Some(job);
                self.started = Some(Instant::now());
                self.phase = Phase::Running;
                tracing::info!(process = %self.config.id, pid = ?self.pid, "process started");
            }
            Err(e) => {
                tracing::warn!(process = %self.config.id, error = %e, "launch failed");
                self.error = Some(format!("{e:#}"));
                self.phase = Phase::Failed;
                self.retry(Instant::now());
            }
        }
    }
    // Observation may schedule a start, but never launches a process.
    pub fn observe(&mut self) {
        let now = Instant::now();
        if let Some(job) = &self.job {
            match (job.active(), job.root_pid()) {
                (Ok(n), Ok(pid)) => {
                    self.observation_error = None;
                    self.active = Some(n);
                    self.pid = pid;
                    if n == 0 && pid.is_none() {
                        self.exit = job.exit_code().ok();
                        tracing::info!(process = %self.config.id, exit = ?self.exit, "process tree ended");
                        self.reset_retry_budget(now);
                        self.job = None;
                        self.started = None;
                        if self.stopping {
                            self.stopping = false;
                            self.phase = Phase::Stopped;
                            if self.desired { self.pending = Some(now); self.phase = Phase::RestartWait; }
                        } else {
                            self.phase = if self.exit == Some(0) { Phase::Exited } else { Phase::Failed };
                            self.retry(now);
                        }
                    } else {
                        self.phase = if self.stopping { Phase::Stopping } else { Phase::Running };
                        if !self.stopping { self.reset_retry_budget(now); }
                    }
                }
                (a, b) => {
                    self.phase = Phase::Unknown;
                    self.active = None;
                    self.pid = None;
                    if self.observation_error.is_none() { tracing::warn!(process = %self.config.id, "job observation failed"); }
                    self.observation_error = Some(format!("job query failed: {a:?}, {b:?}"));
                    // Retain ownership; never launch another tree when status is uncertain.
                }
            }
        }
    }
    fn reset_retry_budget(&mut self, now: Instant) {
        if self.started.is_some_and(|t| now.saturating_duration_since(t) >= STABLE) { self.retries = 0; }
    }
    pub fn tick(&mut self) {
        self.observe();
        if self.job.is_none() && self.desired && self.pending.is_some_and(|t| Instant::now() >= t) {
            self.launch();
        }
    }
    pub fn action(&mut self, action: &str) -> Result<(), String> {
        tracing::debug!(process = %self.config.id, action, "process action");
        match action {
            "start" => {
                self.observe();
                if self.job.is_some() {
                    if self.stopping { return Err("stop in progress; use restart to queue a start".into()); }
                    return Ok(());
                }
                self.desired = true;
                self.retries = 0;
                self.launch();
            }
            "stop" | "restart" => {
                // Apply the stop intent before observing a completed generation.
                self.desired = false;
                self.pending = None;
                self.observe();
                self.desired = action == "restart";
                self.pending = None;
                self.retries = 0;
                self.error = None;
                if let Some(job) = &self.job {
                    if !self.stopping {
                        if let Err(e) = job.stop() {
                            tracing::warn!(process = %self.config.id, error = %e, "stop failed");
                            self.error = Some(format!("stop failed: {e}"));
                            self.desired = false;
                            return Err(self.error.clone().unwrap_or_default());
                        }
                        self.stopping = true;
                        self.phase = Phase::Stopping;
                    }
                } else {
                    self.phase = Phase::Stopped;
                    if self.desired { self.launch(); }
                }
            }
            _ => return Err("unknown action".into()),
        }
        Ok(())
    }
    pub fn has_job(&self) -> bool { self.job.is_some() }
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            id:self.config.id.clone(), name:self.config.name.clone(), phase:self.phase,
            root_pid:self.pid, active_processes:self.active,
            uptime_seconds:self.started.map(|s| s.elapsed().as_secs()),
            last_exit:self.exit, error:self.observation_error.clone().or_else(|| self.error.clone()), autorestart:self.config.autorestart,
            retries:self.retries, editable:self.editable(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(autostart: bool) -> Entry {
        // Intentionally invalid executable; tests exercise intent and budget without spawning.
        let config = ProcessConfig {
            id: "state-test".into(), name: "State test".into(),
            program: PathBuf::from(r"C:\nonexistent-pm-test\missing.exe"),
            cwd: PathBuf::from(r"C:\nonexistent-pm-test"),
            args: vec![], autostart, autorestart: true, env:Default::default(),
        };
        Entry::new(config, std::path::Path::new(r"C:\nonexistent-pm-test"))
    }
    fn assert_stop_cancels_pending(mut e: Entry, label: &str) {
        let dir = std::env::temp_dir().join(format!("pm-intent-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        e.log = dir.join("attempt.log");
        // Even a failed launch opens the log before CreateProcessW. This detects
        // a transient launch attempt whose error would otherwise be cleared by stop.
        assert!(!e.log.exists());
        e.action("stop").unwrap();
        e.tick();
        assert_eq!(e.phase, Phase::Stopped);
        assert!(e.pending.is_none() && e.job.is_none() && !e.desired);
        assert!(e.error.is_none() && !e.log.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn stop_cancels_due_autostart_without_launching() {
        let e = entry(true);
        assert!(e.pending.is_some());
        assert_eq!(e.phase, Phase::RestartWait);
        assert_stop_cancels_pending(e, "autostart");
    }
    #[test]
    fn stop_cancels_due_retry_without_launching() {
        let mut e = entry(false);
        e.desired = true;
        e.retry(Instant::now() - RETRY_DELAY);
        assert_stop_cancels_pending(e, "retry");
    }
    #[test]
    fn stop_cancels_queued_restart_after_old_job_has_exited() {
        let dir = std::env::temp_dir().join(format!("pm-manager-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
        let mut e = Entry::new(ProcessConfig {
            id: "queued".into(), name: "Queued restart".into(),
            program: system.join("PING.EXE"), cwd: system,
            args: vec!["-n".into(), "60".into(), "127.0.0.1".into()],
            autostart: false, autorestart: true, env:Default::default(),
        }, &dir);
        e.action("start").unwrap();
        assert!(e.has_job());
        e.observation_error = Some("old query error".into());
        e.observe();
        assert!(e.observation_error.is_none());
        e.action("restart").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        // Wait using the existing job only, without observing/scheduling through Entry.
        let job = e.job.as_ref().unwrap();
        while (job.active().unwrap() != 0 || job.root_pid().unwrap().is_some()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(job.active().unwrap(), 0);
        assert!(job.root_pid().unwrap().is_none());
        e.log = dir.join("unexpected-restart.log");
        e.observe();
        assert_eq!(e.phase, Phase::RestartWait);
        assert!(e.pending.is_some() && e.job.is_none());
        e.action("stop").unwrap();
        e.tick();
        assert_eq!(e.phase, Phase::Stopped);
        assert!(e.job.is_none() && e.pending.is_none() && !e.desired);
        assert!(!e.log.exists());
        drop(e);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => break,
                Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
                    std::thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!("test directory cleanup failed: {e}"),
            }
        }
    }
    #[test]
    fn retry_budget_is_capped_and_resets_after_stable_run() {
        let mut e = entry(false);
        let now = Instant::now();
        e.desired = true;
        for attempt in 1..=MAX_RETRIES {
            e.pending = None;
            e.retry(now);
            assert_eq!(e.retries, attempt);
            assert_eq!(e.pending, Some(now + RETRY_DELAY));
        }
        e.pending = None;
        e.phase = Phase::Failed;
        e.retry(now);
        assert!(!e.desired && e.pending.is_none());
        e.started = Some(now);
        e.reset_retry_budget(now + STABLE - Duration::from_secs(1));
        assert_eq!(e.retries, MAX_RETRIES);
        e.reset_retry_budget(now + STABLE);
        assert_eq!(e.retries, 0);
    }
}
