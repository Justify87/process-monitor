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
}

pub struct Entry {
    config: ProcessConfig,
    log: PathBuf,
    job: Option<Job>,
    phase: Phase,
    started: Option<Instant>,
    pending: Option<Instant>,
    desired: bool,
    stopping: bool,
    retries: u8,
    exit: Option<u32>,
    error: Option<String>,
    active: Option<u32>,
    pid: Option<u32>,
}

impl Entry {
    pub fn new(config: ProcessConfig, logs: &std::path::Path) -> Self {
        let log = logs.join(format!("process-{}.log", config.id));
        let desired = config.autostart;
        let mut e = Self { config, log, job:None, phase:Phase::Stopped, started:None, pending:None, desired, stopping:false, retries:0, exit:None, error:None, active:Some(0), pid:None };
        if desired { e.pending = Some(Instant::now()); }
        e
    }
    pub fn id(&self) -> &str { &self.config.id }
    fn retry(&mut self, now: Instant) {
        if self.desired && self.config.autorestart && self.retries < MAX_RETRIES {
            self.retries += 1;
            self.pending = Some(now + RETRY_DELAY);
            self.phase = Phase::RestartWait;
        } else {
            self.desired = false;
        }
    }
    fn launch(&mut self) {
        if self.job.is_some() { return; }
        self.pending = None;
        self.stopping = false;
        self.error = None;
        match Job::launch(&self.config, &self.log) {
            Ok(job) => {
                self.pid = Some(job.pid);
                self.active = None;
                self.job = Some(job);
                self.started = Some(Instant::now());
                self.phase = Phase::Running;
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                self.phase = Phase::Failed;
                self.retry(Instant::now());
            }
        }
    }
    pub fn tick(&mut self) {
        let now = Instant::now();
        if let Some(job) = &self.job {
            match (job.active(), job.root_pid()) {
                (Ok(n), Ok(pid)) => {
                    self.active = Some(n);
                    self.pid = pid;
                    if n == 0 {
                        self.exit = job.exit_code().ok();
                        self.job = None;
                        self.started = None;
                        if self.stopping {
                            self.stopping = false;
                            self.phase = Phase::Stopped;
                            if self.desired { self.launch(); }
                        } else {
                            self.phase = if self.exit == Some(0) { Phase::Exited } else { Phase::Failed };
                            self.retry(now);
                        }
                    } else {
                        self.phase = if self.stopping { Phase::Stopping } else { Phase::Running };
                        if self.started.is_some_and(|t| now.duration_since(t) >= STABLE) { self.retries = 0; }
                    }
                }
                (a, b) => {
                    self.phase = Phase::Unknown;
                    self.active = None;
                    self.pid = None;
                    self.error = Some(format!("job query failed: {a:?}, {b:?}"));
                    // Retain ownership; never launch another tree when status is uncertain.
                }
            }
        } else if self.pending.is_some_and(|t| now >= t) {
            self.launch();
        }
    }
    pub fn action(&mut self, action: &str) -> Result<(), String> {
        match action {
            "start" => {
                if self.job.is_some() {
                    if self.stopping { return Err("stop in progress; use restart to queue a start".into()); }
                    return Ok(());
                }
                self.desired = true;
                self.retries = 0;
                self.launch();
            }
            "stop" | "restart" => {
                self.desired = action == "restart";
                self.pending = None;
                self.retries = 0;
                if let Some(job) = &self.job {
                    if !self.stopping {
                        if let Err(e) = job.stop() {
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
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            id:self.config.id.clone(), name:self.config.name.clone(), phase:self.phase,
            root_pid:self.pid, active_processes:self.active,
            uptime_seconds:self.started.map(|s| s.elapsed().as_secs()),
            last_exit:self.exit, error:self.error.clone(), autorestart:self.config.autorestart,
            retries:self.retries,
        }
    }
}
