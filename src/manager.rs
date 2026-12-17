use crate::{config::{ProcessConfig, RestartPolicy}, job::Job};
use serde::Serialize;
use std::{time::{Duration, Instant},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}},
    thread::{self, JoinHandle}};

const MAX_RETRIES: u8 = 5;
const RETRY_DELAY: Duration = Duration::from_secs(5);
const STABLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum RetryCause { Exit(Option<u32>), TransientLaunch }

impl RestartPolicy {
    fn permits(self, cause: RetryCause) -> bool {
        match (self, cause) {
            (Self::Never, _) => false,
            (Self::Always, _) => true,
            (Self::OnFailure, RetryCause::Exit(Some(code))) => code != 0,
            (Self::OnFailure, RetryCause::TransientLaunch) => true,
            (Self::OnFailure, RetryCause::Exit(None)) => false,
        }
    }
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Phase { Stopped, Starting, Running, Stopping, RestartWait, Exited, Failed, Unknown }

const MAX_LIFECYCLE_WORKERS: usize = 16;
static LIFECYCLE_WORKERS: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct LifecyclePermit;
impl LifecyclePermit {
    pub(crate) fn acquire() -> Option<Self> {
        LIFECYCLE_WORKERS.try_update(Ordering::AcqRel, Ordering::Acquire,
            |n| (n < MAX_LIFECYCLE_WORKERS).then_some(n + 1)).ok().map(|_| Self)
    }
}
impl Drop for LifecyclePermit {
    fn drop(&mut self) { LIFECYCLE_WORKERS.fetch_sub(1, Ordering::AcqRel); }
}
// Permanent admission failures require operator repair, not automatic retry.
enum LaunchFailure {
    Permanent(anyhow::Error),
    Transient(anyhow::Error),
    Blocked(crate::observation::Evidence),
}
// One reservation set per supervisor. A generation acquires its claim
// after resolution on the native worker and holds it through Job destruction
// and terminal cleanup. No filesystem calls or provider work under this lock.
#[derive(Default)]
pub(crate) struct Reservations(Mutex<Vec<Arc<ReservedClaim>>>);
struct ReservedClaim {
    owner: String,
    // Only the optional child selector changes after acquisition.
    claim: Mutex<crate::identity::Claim>,
    job: Mutex<std::sync::Weak<crate::job::Membership>>,
}
struct Reservation {
    registry: Arc<Reservations>,
    claim: Arc<ReservedClaim>,
}
impl Reservations {
    fn acquire(self: &Arc<Self>, launch: &crate::launch::ResolvedLaunch) -> anyhow::Result<Reservation> {
        let claim = crate::identity::Claim::from_launch(launch)?;
        let mut live = self.0.lock().map_err(|_| anyhow::anyhow!("application reservation unavailable"))?;
        if !launch.allow_multiple_instances {
            if let Some(other) = live.iter().find(|other| other.current().matches(&claim)) {
                anyhow::bail!("Application already reserved by {}. Stop that application or explicitly allow multiple instances.", other.owner);
            }
        }
        let claim = Arc::new(ReservedClaim { owner: launch.id.clone(), claim: Mutex::new(claim), job: Mutex::new(std::sync::Weak::new()) });
        live.push(claim.clone());
        Ok(Reservation { registry: self.clone(), claim })
    }
}
impl ReservedClaim {
    fn current(&self) -> crate::identity::Claim { self.claim.lock().unwrap_or_else(|e| e.into_inner()).clone() }
}
impl Reservation {
    fn attach(&self, job: &Job) {
        *self.claim.job.lock().unwrap_or_else(|e| e.into_inner()) = job.membership();
    }
    fn claim(&self) -> crate::identity::Claim { self.claim.current() }
    // Atomic with every other acquisition: a protected profile edit cannot
    // hide an overlap with any active or in-flight generation.
    fn set_child(&self, child: Option<crate::identity::Selector>, protected: bool) -> anyhow::Result<Option<crate::identity::Selector>> {
        let live = self.registry.0.lock().map_err(|_| anyhow::anyhow!("application reservation unavailable"))?;
        let mut own = self.claim.claim.lock().unwrap_or_else(|e| e.into_inner());
        let candidate = own.with_child(child);
        if protected {
            if let Some(other) = live.iter().find(|other| !Arc::ptr_eq(other, &self.claim) && other.current().matches(&candidate)) {
                anyhow::bail!("Child process identity overlaps running application {}. Stop it or explicitly allow multiple instances.", other.owner);
            }
        }
        let previous = own.child().cloned();
        *own = candidate;
        Ok(previous)
    }
}
impl Reservations {
    // OS membership, never PID/name heuristics. The registry lock is not
    // held across native queries, and observers cannot control owned jobs.
    pub(crate) fn owner_of(&self, process: &std::os::windows::io::OwnedHandle) -> Option<String> {
        let claims = self.0.lock().ok()?.clone();
        for claim in claims {
            let handle = claim.job.lock().ok()?.upgrade();
            if handle.as_ref().is_some_and(|job| job.contains(process).unwrap_or(false)) {
                return Some(claim.owner.clone());
            }
        }
        None
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut live = self.registry.0.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|claim| !Arc::ptr_eq(claim, &self.claim));
    }
}
// Rust drops fields in declaration order. The job and terminal boundary are
// destroyed before the reservation is released, even on cancellation/panic.
struct Generation {
    job: Job,
    _reservation: Reservation,
}
impl std::ops::Deref for Generation {
    type Target = Job;
    fn deref(&self) -> &Job { &self.job }
}
enum Worker {
    Launch { task: JoinHandle<Result<(Generation, crate::observation::Evidence), LaunchFailure>>, cancel: Arc<AtomicBool> },
    Close(JoinHandle<()>),
}
impl Worker {
    fn finished(&self) -> bool {
        match self { Self::Launch { task, .. } => task.is_finished(), Self::Close(task) => task.is_finished() }
    }
}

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
    restart_policy: RestartPolicy,
    retries: u8,
    editable: bool,
    profile_editable: bool,
    identity: Option<crate::observation::Evidence>,
    allow_multiple_instances: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_url: Option<String>,
    /// Last configured-action run; omitted in service mode, where actions
    /// are unavailable. Independent of `phase`, `last_exit` and `retries`.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<crate::action::Status>,
    /// Configured actions in saved order, without command details, for the
    /// dashboard controls; omitted in service mode and when none exist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    actions: Vec<ActionSummary>,
}

/// Presentation fields of one configured action. Program, runtime, working
/// directory and arguments stay in the settings view only.
#[derive(Serialize)]
pub struct ActionSummary { id: String, name: String, icon: String, requires_app_stopped: bool, confirm_before_run: bool }

/// Rejection of an action request; never changes the application state.
#[derive(Debug, PartialEq, Eq)]
pub enum ActionError { NotFound, Unavailable(String), Conflict(String) }

pub struct Entry {
    config: ProcessConfig,
    history: Arc<crate::history::History>,
    output: crate::terminal::Output,
    job: Option<Generation>,
    worker: Option<Worker>,
    reservations: Arc<Reservations>,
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
    identity: Option<crate::observation::Evidence>,
    inspection: u64,
    run: Option<crate::action::Run>,
}

impl Entry {
    pub fn new(config: ProcessConfig, history: Arc<crate::history::History>) -> Self {
        let desired = config.autostart;
        let mut e = Self { config, history, output:crate::terminal::output(), job:None, worker:None, reservations:Arc::new(Reservations::default()), phase:Phase::Stopped, started:None, pending:None, desired, stopping:false, retries:0, exit:None, error:None, observation_error:None, active:Some(0), pid:None, service:false, identity:None, inspection:0, run:None };
        if desired { e.pending = Some(Instant::now()); e.phase = Phase::RestartWait; }
        e
    }
    pub fn for_service(mut self, service: bool) -> Self { self.service = service; self }
    pub(crate) fn with_reservations(mut self, reservations: Arc<Reservations>) -> Self {
        self.reservations = reservations;
        self
    }
    pub fn id(&self) -> &str { &self.config.id }
    pub fn terminal(&self) -> tokio::sync::watch::Receiver<crate::terminal::OutputState> {
        self.output.subscribe()
    }
    /// Application console plus the last action run's own terminal.
    pub fn terminal_outputs(&self) -> Vec<tokio::sync::watch::Receiver<crate::terminal::OutputState>> {
        std::iter::once(self.terminal()).chain(self.run.as_ref().map(crate::action::Run::terminal)).collect()
    }
    pub fn config(&self) -> &ProcessConfig { &self.config }
    pub fn editable(&self) -> bool { !self.has_job() && self.pending.is_none() }
    pub fn action_active(&self) -> bool { self.run.as_ref().is_some_and(crate::action::Run::active) }
    /// No application generation, queued start or action run in flight.
    pub fn idle(&self) -> bool { self.editable() && !self.action_active() }
    pub fn has_workload(&self) -> bool { self.has_job() || self.action_active() }
    /// Supervisor stop-all: the application and its action run.
    pub fn stop_all(&mut self) {
        let _ = self.action("stop");
        if self.action_active() { if let Some(run) = &mut self.run { let _ = run.stop(); } }
    }
    /// Run a configured action by ID only. At most one action per
    /// application; `requires_app_stopped` is checked, never enforced by
    /// stopping the application.
    pub fn run_action(&mut self, action_id: &str) -> Result<(), ActionError> {
        if self.service { return Err(ActionError::Unavailable("Application actions are available only in desktop or foreground mode.".into())); }
        self.observe();
        let action = self.config.action.iter().find(|a| a.id == action_id).ok_or(ActionError::NotFound)?;
        if let Some(run) = self.run.as_ref().filter(|r| r.active()) {
            return Err(ActionError::Conflict(format!("{} is already running for {}. Wait for it to finish or stop it.", run.status().name, self.config.name)));
        }
        if action.requires_app_stopped && !self.editable() {
            return Err(ActionError::Conflict(format!("{} requires {} to be stopped. Stop the application first; it is not stopped automatically.", action.name, self.config.name)));
        }
        tracing::info!(process = %self.config.id, action = %action.id, "action run requested");
        self.run = Some(crate::action::Run::start(&self.config, action, &self.history, self.service).map_err(ActionError::Conflict)?);
        Ok(())
    }
    pub fn stop_action(&mut self, action_id: &str) -> Result<(), ActionError> {
        if self.service { return Err(ActionError::Unavailable("Application actions are available only in desktop or foreground mode.".into())); }
        let action = self.config.action.iter().find(|a| a.id == action_id).ok_or(ActionError::NotFound)?;
        match self.run.as_mut().filter(|r| r.id() == action_id) {
            Some(run) => run.stop().map_err(ActionError::Conflict),
            None => Err(ActionError::Conflict(format!("{} is not running", action.name))),
        }
    }
    pub fn generation(&self) -> u64 { self.output.borrow().generation }
    pub(crate) fn begin_inspection(&mut self) -> Option<(ProcessConfig, u64)> {
        if !self.editable() { return None; }
        self.inspection = self.inspection.wrapping_add(1);
        Some((self.config.clone(), self.inspection))
    }
    pub(crate) fn publish_inspection(&mut self, ticket: u64, evidence: crate::observation::Evidence) -> bool {
        if !self.editable() || self.inspection != ticket { return false; }
        self.identity = Some(evidence);
        true
    }
    /// A stable running generation (no launch/teardown worker, no queued
    /// start) may change only its optional child profile.
    pub(crate) fn profile_editable(&self) -> bool {
        self.editable() || (self.job.is_some() && self.worker.is_none() && !self.stopping && self.pending.is_none())
    }
    pub(crate) fn profile_only(old: &ProcessConfig, new: &ProcessConfig) -> bool {
        old.child != new.child && ProcessConfig { child: old.child.clone(), ..new.clone() } == *old
    }
    /// Reserve the new child selector first, then persist; `revert_profile`
    /// restores it if persistence fails. Never terminates any process.
    pub(crate) fn update_profile(&mut self, config: ProcessConfig, child: Option<crate::identity::Selector>)
        -> anyhow::Result<Option<crate::identity::Selector>> {
        anyhow::ensure!(self.profile_editable() && Self::profile_only(&self.config, &config),
            "Stop {} before changing it. While running, only its child process may change.", self.id());
        let previous = match &self.job {
            Some(generation) => generation._reservation.set_child(child, !config.allow_multiple_instances)?,
            None => None,
        };
        self.config = config;
        Ok(previous)
    }
    pub(crate) fn revert_profile(&mut self, config: ProcessConfig, child: Option<crate::identity::Selector>) {
        // Another generation may have reserved an overlap meanwhile. Never
        // restore an unchecked claim; keep the narrower one in that case.
        if let Some(generation) = &self.job {
            if let Err(error) = generation._reservation.set_child(child, !config.allow_multiple_instances) {
                tracing::warn!(process = %self.config.id, %error, "previous child process claim not restored");
            }
        }
        self.config = config;
    }
    /// Learning reads only the verified owned job of a stable generation.
    pub(crate) fn learning_scope(&self) -> Option<(std::sync::Weak<crate::job::Membership>, u32, u64)> {
        let generation = self.job.as_ref().filter(|_| self.profile_editable())?;
        Some((generation.membership(), generation.pid, self.generation()))
    }
    pub fn new_idle(config: ProcessConfig, history: Arc<crate::history::History>) -> Self {
        let mut entry = Self::new(config, history);
        entry.pending = None;
        entry.desired = false;
        entry.phase = Phase::Stopped;
        entry
    }
    fn retry(&mut self, now: Instant, cause: RetryCause) {
        self.pending = None;
        if self.desired && self.config.restart_policy.permits(cause) && self.retries < MAX_RETRIES {
            self.retries += 1;
            self.pending = Some(now + RETRY_DELAY);
            self.phase = Phase::RestartWait;
            tracing::debug!(process = %self.config.id, retry = self.retries, "automatic restart scheduled");
        } else {
            self.desired = false;
        }
    }
    fn launch_failed(&mut self, failure: LaunchFailure) {
        if self.stopping {
            self.complete_generation(Instant::now());
        } else {
            let (e, retryable) = match failure {
                LaunchFailure::Permanent(e) => (e, false),
                LaunchFailure::Transient(e) => (e, true),
                LaunchFailure::Blocked(evidence) => {
                    let message = evidence.block_message().unwrap_or("Instance protection rejected this launch");
                    let error = anyhow::anyhow!("{message}. Resolve the conflict and retry, or explicitly allow multiple instances.");
                    self.identity = Some(evidence);
                    (error, false)
                }
            };
            tracing::warn!(process = %self.config.id, error = %e, "launch failed");
            self.error = Some(format!("{e:#}"));
            self.phase = Phase::Failed;
            if retryable { self.retry(Instant::now(), RetryCause::TransientLaunch); }
            else { self.pending = None; self.desired = false; }
        }
    }
    fn launch(&mut self) {
        if self.has_job() { return; }
        let Some(permit) = LifecyclePermit::acquire() else {
            self.pending = Some(Instant::now());
            self.phase = Phase::Starting;
            return;
        };
        self.pending = None;
        self.stopping = false;
        self.inspection = self.inspection.wrapping_add(1);
        self.identity = None;
        self.error = None;
        self.observation_error = None;
        self.phase = Phase::Starting;
        let config = self.config.clone();
        let history = self.history.clone();
        let updates = self.output.clone();
        let service = self.service;
        let reservations = self.reservations.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        // Native process creation and failure cleanup may block. Do not do
        // either on the manager mutex or an HTTP executor thread.
        match thread::Builder::new().name("process-launch".into()).spawn(move || {
            let _permit = permit;
            let resolved = crate::launch::resolve(&config, service).map_err(LaunchFailure::Permanent)?;
            let _guards = crate::launch::admit(&resolved, service).map_err(LaunchFailure::Permanent)?;
            if cancelled.load(Ordering::Acquire) {
                return Err(LaunchFailure::Permanent(anyhow::anyhow!("launch cancelled")));
            }
            let reservation = reservations.acquire(&resolved).map_err(LaunchFailure::Permanent)?;
            if cancelled.load(Ordering::Acquire) {
                return Err(LaunchFailure::Permanent(anyhow::anyhow!("launch cancelled")));
            }
            let evidence = crate::observation::inspect_resolved(
                resolved.clone(), reservation.claim(), reservations.clone(), &cancelled);
            if cancelled.load(Ordering::Acquire) {
                return Err(LaunchFailure::Permanent(anyhow::anyhow!("launch cancelled")));
            }
            if evidence.block_message().is_some() {
                return Err(LaunchFailure::Blocked(evidence));
            }
            let native = Job::launch(&resolved, &history, updates).map_err(LaunchFailure::Transient)?;
            reservation.attach(&native);
            let job = Generation { job: native, _reservation: reservation };
            if cancelled.load(Ordering::Acquire) {
                let _ = job.stop();
                // Job's kill-on-close and terminal drain complete before this
                // worker resolves; no replacement can overlap this generation.
                drop(job);
                return Err(LaunchFailure::Permanent(anyhow::anyhow!("launch cancelled")));
            }
            Ok((job, evidence))
        }) {
            Ok(task) => self.worker = Some(Worker::Launch { task, cancel }),
            Err(e) => self.launch_failed(LaunchFailure::Transient(e.into())),
        }
    }
    fn complete_generation(&mut self, now: Instant) {
        self.started = None;
        self.pid = None;
        self.active = Some(0);
        if self.stopping {
            self.stopping = false;
            self.phase = Phase::Stopped;
            if self.desired { self.pending = Some(now); self.phase = Phase::RestartWait; }
        } else {
            self.phase = match self.exit {
                Some(0) => Phase::Exited,
                Some(_) => Phase::Failed,
                None => Phase::Unknown,
            };
            self.retry(now, RetryCause::Exit(self.exit));
        }
    }
    fn close_generation(&mut self) {
        self.phase = Phase::Stopping;
        let Some(permit) = LifecyclePermit::acquire() else { return; };
        let Some(job) = self.job.take() else { return; };
        // Keep ownership recoverable if spawning the teardown worker fails.
        let slot = Arc::new(Mutex::new(Some(job)));
        let closing = slot.clone();
        match thread::Builder::new().name("process-close".into()).spawn(move || {
            let _permit = permit;
            let job = closing.lock().unwrap().take();
            drop(job);
        }) {
            Ok(task) => self.worker = Some(Worker::Close(task)),
            Err(e) => {
                self.job = slot.lock().unwrap().take();
                self.observation_error = Some(format!("terminal cleanup could not start: {e}"));
            }
        }
    }
    // Observation collects completed native work, but never launches a process.
    pub fn observe(&mut self) {
        if let Some(run) = &mut self.run { run.poll(); }
        let now = Instant::now();
        if self.worker.as_ref().is_some_and(|w| !w.finished()) { return; }
        if let Some(worker) = self.worker.take() {
            match worker {
                Worker::Launch { task, .. } => match task.join() {
                    Ok(Ok((job, evidence))) => {
                        self.identity = Some(evidence);
                        self.pid = Some(job.pid);
                        self.active = None;
                        self.job = Some(job);
                        self.started = Some(now);
                        self.phase = Phase::Running;
                        tracing::info!(process = %self.config.id, pid = ?self.pid, "process started");
                        if self.stopping {
                            // Stop could race the worker's last cancellation check.
                            if let Some(job) = &self.job {
                                if let Err(e) = job.stop() {
                                    self.error = Some(format!("stop failed: {e}"));
                                    self.stopping = false;
                                    self.desired = false;
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => { self.launch_failed(e); return; }
                    Err(_) => {
                        self.error = Some("native launch worker panicked".into());
                        self.desired = false;
                        self.pending = None;
                        self.phase = Phase::Failed;
                        self.stopping = false;
                        return;
                    }
                },
                Worker::Close(task) => {
                    if task.join().is_err() {
                        self.error = Some("native terminal cleanup worker panicked".into());
                        self.desired = false;
                        self.pending = None;
                        self.phase = Phase::Failed;
                        self.stopping = false;
                        return;
                    }
                    self.complete_generation(now);
                    return;
                }
            }
        }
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
                        self.close_generation();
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
                }
            }
        }
    }
    fn reset_retry_budget(&mut self, now: Instant) {
        if self.started.is_some_and(|t| now.saturating_duration_since(t) >= STABLE) { self.retries = 0; }
    }
    pub fn tick(&mut self) {
        self.observe();
        if !self.has_job() && self.desired && self.pending.is_some_and(|t| Instant::now() >= t) {
            self.launch();
        }
    }
    pub fn action(&mut self, action: &str) -> Result<(), String> {
        tracing::debug!(process = %self.config.id, action, "process action");
        match action {
            "start" => {
                self.observe();
                if self.has_job() {
                    if self.stopping || self.phase == Phase::Stopping { return Err("stop in progress; use restart to queue a start".into()); }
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
                if let Some(worker) = &self.worker {
                    if let Worker::Launch { cancel, .. } = worker {
                        cancel.store(true, Ordering::Release);
                    }
                    self.stopping = true;
                    self.phase = Phase::Stopping;
                } else if let Some(job) = &self.job {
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
    pub fn has_job(&self) -> bool { self.job.is_some() || self.worker.is_some() }
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            id:self.config.id.clone(), name:self.config.name.clone(), phase:self.phase,
            root_pid:self.pid, active_processes:self.active,
            uptime_seconds:self.started.map(|s| s.elapsed().as_secs()),
            last_exit:self.exit, error:self.observation_error.clone().or_else(|| self.error.clone()), restart_policy:self.config.restart_policy,
            retries:self.retries, editable:self.idle(), profile_editable:self.profile_editable() && !self.action_active(), identity:self.identity.clone(),
            allow_multiple_instances:self.config.allow_multiple_instances,
            web_url:self.config.web_url.clone(),
            action:if self.service { None } else { self.run.as_ref().map(crate::action::Run::status) },
            actions:if self.service { Vec::new() } else { self.config.action.iter().map(|a| ActionSummary { id:a.id.clone(), name:a.name.clone(), icon:a.icon.clone(),
                requires_app_stopped:a.requires_app_stopped, confirm_before_run:a.confirm_before_run }).collect() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn entry(autostart: bool) -> Entry {
        // Intentionally invalid executable; tests exercise intent and budget without spawning.
        let config = ProcessConfig {
            id: "state-test".into(), name: "State test".into(),
            program: PathBuf::from(r"C:\nonexistent-pm-test\missing.exe"),
            runtime: None, cwd: PathBuf::from(r"C:\nonexistent-pm-test"),
            args: vec![], autostart, restart_policy: crate::config::RestartPolicy::Always, allow_multiple_instances: false, env:Default::default(), child: None, action: Vec::new(), web_url: None,
        };
        Entry::new(config, crate::history::History::open(std::env::temp_dir().join(format!("pm-intent-store-{}", crate::config::random_token().unwrap())), 256))
    }
    fn assert_stop_cancels_pending(mut e: Entry, _label: &str) {
        let before = e.output.borrow().generation;
        e.action("stop").unwrap();
        e.tick();
        assert_eq!(e.phase, Phase::Stopped);
        assert!(e.pending.is_none() && !e.has_job() && !e.desired);
        assert!(e.error.is_none());
        assert_eq!(e.output.borrow().generation, before);
        assert!(e.history.sessions().is_empty());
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
        e.retry(Instant::now() - RETRY_DELAY, RetryCause::Exit(Some(1)));
        assert_stop_cancels_pending(e, "retry");
    }
    #[test]
    fn stop_cancels_queued_restart_after_old_job_has_exited() {
        let dir = std::env::temp_dir().join(format!("pm-manager-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
        let mut e = Entry::new(ProcessConfig {
            id: "queued".into(), name: "Queued restart".into(),
            program: system.join("PING.EXE"), runtime: None, cwd: system,
            args: vec!["-n".into(), "62".into(), "127.0.0.1".into()],
            autostart: false, restart_policy: crate::config::RestartPolicy::Always, allow_multiple_instances: false, env:Default::default(), child: None, action: Vec::new(), web_url: None,
        }, crate::history::History::open(dir.join("terminal-history"), 256));
        e.action("start").unwrap();
        let launch_deadline = Instant::now() + Duration::from_secs(10);
        while e.job.is_none() && Instant::now() < launch_deadline {
            e.observe();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(e.job.is_some());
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
        let previous_generation = e.output.borrow().generation;
        e.observe();
        let close_deadline = Instant::now() + Duration::from_secs(10);
        while e.has_job() && Instant::now() < close_deadline {
            e.observe();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.phase, Phase::RestartWait);
        assert!(e.output.borrow().finalized, "completed generation did not publish its terminal boundary");
        assert!(e.pending.is_some() && e.job.is_none());
        e.action("stop").unwrap();
        e.tick();
        assert_eq!(e.phase, Phase::Stopped);
        assert!(e.job.is_none() && e.pending.is_none() && !e.desired);
        assert_eq!(e.output.borrow().generation, previous_generation);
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
    fn stalled_recorder_does_not_block_another_native_generation() {
        let dir = std::env::temp_dir().join(format!("pm-stall-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let make = |id: &str, program: PathBuf, cwd: PathBuf, args: Vec<String>| {
            Entry::new(ProcessConfig { id: id.into(), name: id.into(), program, runtime: None, cwd,
                args, autostart: false, restart_policy: crate::config::RestartPolicy::Never, allow_multiple_instances: false, env: Default::default(), child: None, action: Vec::new(), web_url: None }, history.clone())
        };
        let mut stalled = make("stall", system.join("PING.EXE"), system.clone(),
            vec!["-n".into(), "60".into(), "127.0.0.1".into()]);
        let mut other = make("other", system.join("PING.EXE"), system,
            vec!["-n".into(), "61".into(), "127.0.0.1".into()]);
        let (entered, release) = history.stall_recording_for_test("stall");
        stalled.action("start").unwrap();
        let blocked_since = entered.recv_timeout(Duration::from_secs(5))
            .expect("recorder never reached its first-write gate");
        let readiness = Duration::from_secs(2);
        // The recorder can reach the gate before CreateProcessW returns.
        // Establish the stalled fixture's own native readiness separately;
        // never infer it from the second generation's completion order.
        while blocked_since.elapsed() < readiness {
            stalled.observe();
            if stalled.phase == Phase::Running { break; }
            thread::sleep(Duration::from_millis(10));
        }
        let first_elapsed = blocked_since.elapsed();
        let first_phase = stalled.phase;
        let first_error = stalled.error.clone();
        let start = Instant::now();
        other.action("start").unwrap();
        while start.elapsed() < readiness {
            stalled.observe(); other.observe();
            if other.phase == Phase::Running { break; }
            thread::sleep(Duration::from_millis(10));
        }
        let elapsed = start.elapsed();
        let other_phase = other.phase;
        let other_error = other.error.clone();
        // Inspect real live capture while the gate is still held.
        let state = stalled.output.borrow().clone();
        let mut captured = Vec::new();
        if let Some(capture) = state.capture {
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until {
                match capture.read(captured.len() as u64) {
                    crate::terminal::ReadWindow::Data(bytes, skip) => captured.extend_from_slice(&bytes[skip..]),
                    crate::terminal::ReadWindow::Pending => thread::sleep(Duration::from_millis(10)),
                    _ => break,
                }
                if captured.windows(b"127.0.0.1".len()).any(|x| x == b"127.0.0.1") { break; }
            }
        }
        let had_live = captured.windows(b"127.0.0.1".len()).any(|x| x == b"127.0.0.1");
        // Preserve the five-second minimum fault duration, without using a
        // timed sleep in the recorder as a surrogate for synchronization.
        let minimum = Duration::from_secs(5);
        while blocked_since.elapsed() < minimum {
            thread::sleep(minimum.saturating_sub(blocked_since.elapsed()));
        }
        stalled.observe(); other.observe();
        let stalled_phase = stalled.phase;
        let other_still_running = other.phase == Phase::Running;
        let not_recorded = stalled.output.borrow().committed == 0;
        let stop = Instant::now();
        let other_stop = other.action("stop");
        let stalled_stop = stalled.action("stop");
        let cleanup = Duration::from_secs(10);
        // Even teardown of another real generation must finish while the
        // stalled recorder is still held. Retain the single cleanup deadline.
        while other.has_job() && stop.elapsed() < cleanup {
            stalled.observe(); other.observe();
            thread::sleep(Duration::from_millis(10));
        }
        let independent_stop = stop.elapsed();
        let other_finalized = !other.has_job() && other.phase == Phase::Stopped
            && other.output.borrow().finalized;
        let stalled_owned = stalled.has_job();
        let held = blocked_since.elapsed();
        let gate_released = release.send(()).is_ok();
        while (stalled.has_job() || other.has_job()) && stop.elapsed() < cleanup {
            stalled.observe(); other.observe();
            thread::sleep(Duration::from_millis(10));
        }
        let finalized = stop.elapsed();
        assert!(!stalled.has_job() && !other.has_job() && finalized < cleanup,
            "owned cleanup deadline exceeded: {finalized:?}");
        assert_eq!(stalled.phase, Phase::Stopped);
        assert!(stalled.output.borrow().finalized, "stalled generation not finalized");
        assert!(other_stop.is_ok() && stalled_stop.is_ok(), "native stop failed: other={other_stop:?}, stalled={stalled_stop:?}");
        assert!(gate_released && held >= minimum && stalled_owned,
            "recorder was not held through independent teardown: {held:?}");
        assert!(first_phase == Phase::Running && first_elapsed < readiness,
            "stalled native readiness: {first_elapsed:?}, phase={first_phase:?}, error={first_error:?}");
        assert!(other_phase == Phase::Running && elapsed < readiness,
            "unrelated native readiness: {elapsed:?}, other={other_phase:?}, stalled={stalled_phase:?}, error={other_error:?}");
        assert_eq!(stalled_phase, Phase::Running, "stalled fixture must remain alive during independent readiness");
        assert!(other_still_running, "independent fixture exited before explicit stop");
        assert!(had_live && not_recorded,
            "native ping capture while recorder stalled: marker={had_live}, uncommitted={not_recorded}, captured_bytes={}, capture_error={:?}, recording_error={:?}",
            captured.len(), stalled.output.borrow().error, stalled.output.borrow().recording_error);
        assert!(other_finalized && independent_stop < cleanup,
            "independent generation could not finalize with recorder held: {independent_stop:?}");
        println!("stalled recorder: first readiness={first_elapsed:?}, unrelated readiness={elapsed:?}, live_bytes={}, held={held:?}, independent cleanup={independent_stop:?}, both generations finalized={finalized:?}", captured.len());
        drop(stalled); drop(other); drop(history);
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn remove_dir(dir: &std::path::Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => break,
                Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
                    thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!("test directory cleanup failed: {e}"),
            }
        }
    }
    // Real BAT actions under a temp dir; the application is a PING.EXE that
    // only some tests start.
    fn action_fixture(prefix: &str) -> (PathBuf, Entry) {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        std::fs::write(dir.join("ok.cmd"), "@echo off\r\necho action-ok\r\nexit /b 0\r\n").unwrap();
        std::fs::write(dir.join("fail.cmd"), "@echo off\r\necho action-fail\r\nexit /b 3\r\n").unwrap();
        std::fs::write(dir.join("wait.cmd"), format!("@echo off\r\n\"{}\" -n 30 127.0.0.1 >nul\r\n", system.join("PING.EXE").display())).unwrap();
        let action = |id: &str, file: &str, requires_app_stopped: bool| crate::config::ActionConfig {
            id: id.into(), name: format!("Action {id}"), icon: "tool".into(), program: dir.join(file), runtime: None,
            cwd: dir.clone(), args: vec![], requires_app_stopped, confirm_before_run: false };
        let config = ProcessConfig { id: "action-app".into(), name: "Action app".into(), program: system.join("PING.EXE"), runtime: None,
            cwd: system, args: vec!["-n".into(), "60".into(), "127.0.0.1".into()], autostart: false,
            restart_policy: RestartPolicy::Never, allow_multiple_instances: false, env: Default::default(), child: None,
            action: vec![action("ok", "ok.cmd", false), action("fail", "fail.cmd", false), action("wait", "wait.cmd", false), action("gated", "ok.cmd", true)],
            web_url: None };
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        (dir, Entry::new_idle(config, history))
    }
    fn finish_action(e: &mut Entry) -> crate::action::Status {
        let deadline = Instant::now() + Duration::from_secs(15);
        while e.action_active() && Instant::now() < deadline {
            e.observe();
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!e.action_active(), "action did not finish");
        e.snapshot().action.expect("action status")
    }
    fn assert_app_untouched(e: &Entry) {
        assert_eq!(e.phase, Phase::Stopped);
        assert!(!e.has_job() && e.pending.is_none() && !e.desired);
        assert!(e.exit.is_none() && e.error.is_none() && e.retries == 0);
        assert!(e.output.borrow().session_id.is_none(), "application console must not carry an action session");
    }
    #[test]
    fn action_runs_in_own_session_and_reports_its_own_result() {
        let (dir, mut e) = action_fixture("pm-action-run");
        // Dashboard summary: saved order, presentation fields only.
        let json = serde_json::to_value(e.snapshot()).unwrap();
        let ids: Vec<_> = json["actions"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(ids, ["ok", "fail", "wait", "gated"]);
        assert_eq!(json["actions"][3]["requires_app_stopped"], true);
        assert!(json["actions"][0].get("program").is_none() && json["actions"][0].get("args").is_none());
        e.run_action("ok").unwrap();
        let ok = finish_action(&mut e);
        assert_eq!((ok.id.as_str(), ok.state, ok.exit_code), ("ok", crate::action::State::Succeeded, Some(0)), "{:?}", ok.error);
        assert!(ok.finished_ms.is_some_and(|f| f >= ok.started_ms));
        let session = ok.session.clone().expect("action session");
        let meta = e.history.sessions().into_iter().find(|s| s.id == session).expect("retained action session");
        assert_eq!((meta.app_id.as_str(), meta.app_name.as_str()), ("action-app", "Action app"));
        assert_eq!((meta.action_id.as_deref(), meta.action_name.as_deref()), (Some("ok"), Some("Action ok")));
        assert_ne!(meta.recording, crate::history::Recording::Recording);
        let text = std::fs::read(e.history.path(&session)).unwrap();
        assert!(text.windows(9).any(|w| w == b"action-ok"), "action output not retained");
        assert_app_untouched(&e);
        // A nonzero action exit is the action's failure only.
        e.run_action("fail").unwrap();
        let failed = finish_action(&mut e);
        assert_eq!((failed.state, failed.exit_code), (crate::action::State::Failed, Some(3)));
        assert_ne!(failed.session, Some(session));
        assert_app_untouched(&e);
        assert_eq!(e.history.sessions().iter().filter(|s| s.action_id.is_some()).count(), 2);
        // IDs are the only authority.
        assert_eq!(e.run_action("missing"), Err(ActionError::NotFound));
        assert_eq!(e.run_action("Bad ID"), Err(ActionError::NotFound));
        assert_eq!(e.stop_action("missing"), Err(ActionError::NotFound));
        assert_eq!(e.snapshot().action.unwrap().id, "fail");
        assert_app_untouched(&e);
        // Action definitions are not a running-profile change.
        let mut changed = e.config().clone();
        changed.action.pop();
        assert!(!Entry::profile_only(e.config(), &changed));
        drop(e);
        remove_dir(&dir);
    }
    #[test]
    fn duplicate_action_is_rejected_and_stop_ends_the_owned_tree() {
        let (dir, mut e) = action_fixture("pm-action-dup");
        e.run_action("wait").unwrap();
        assert!(e.action_active() && !e.idle() && e.has_workload() && e.editable());
        for other in ["wait", "ok"] {
            assert!(matches!(e.run_action(other), Err(ActionError::Conflict(_))), "{other}");
        }
        assert_eq!(e.snapshot().action.unwrap().id, "wait");
        assert!(matches!(e.stop_action("ok"), Err(ActionError::Conflict(_))));
        e.stop_action("wait").unwrap();
        let stopped = finish_action(&mut e);
        assert_eq!((stopped.id.as_str(), stopped.state), ("wait", crate::action::State::Stopped));
        assert!(e.idle() && !e.has_workload());
        assert!(matches!(e.stop_action("wait"), Err(ActionError::Conflict(_))));
        assert_app_untouched(&e);
        drop(e);
        remove_dir(&dir);
    }
    #[test]
    fn requires_app_stopped_rejects_running_or_queued_app_without_changing_it() {
        let (dir, mut e) = action_fixture("pm-action-gate");
        // Queued start: rejected, the queue and intent are untouched.
        let due = Instant::now() + Duration::from_secs(3600);
        e.desired = true;
        e.pending = Some(due);
        e.phase = Phase::RestartWait;
        assert!(matches!(e.run_action("gated"), Err(ActionError::Conflict(_))));
        assert!(e.desired && e.pending == Some(due) && e.phase == Phase::RestartWait && e.run.is_none());
        e.action("stop").unwrap();
        e.action("start").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while e.phase != Phase::Running && Instant::now() < deadline {
            e.observe();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.phase, Phase::Running);
        let pid = e.pid;
        let generation = e.generation();
        assert!(matches!(e.run_action("gated"), Err(ActionError::Conflict(_))));
        e.observe();
        assert!(e.phase == Phase::Running && e.pid == pid && e.generation() == generation && e.desired && e.run.is_none());
        // Never stopped automatically; once the user stops it, the gate opens.
        e.action("stop").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while e.has_job() && Instant::now() < deadline {
            e.observe();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.phase, Phase::Stopped);
        e.run_action("gated").unwrap();
        let gated = finish_action(&mut e);
        assert_eq!((gated.state, gated.exit_code), (crate::action::State::Succeeded, Some(0)));
        assert_eq!(e.phase, Phase::Stopped);
        assert_eq!(e.generation(), generation);
        drop(e);
        remove_dir(&dir);
    }
    #[test]
    fn service_mode_rejects_actions_and_omits_status() {
        let (dir, e) = action_fixture("pm-action-service");
        let mut e = e.for_service(true);
        assert!(matches!(e.run_action("ok"), Err(ActionError::Unavailable(_))));
        assert!(matches!(e.stop_action("ok"), Err(ActionError::Unavailable(_))));
        assert!(e.run.is_none() && e.history.sessions().is_empty());
        let json = serde_json::to_value(e.snapshot()).unwrap();
        assert!(json.get("action").is_none() && json.get("actions").is_none());
        assert_app_untouched(&e);
        drop(e);
        remove_dir(&dir);
    }
    #[test]
    fn restart_policy_distinguishes_exit_unknown_transient_and_stop() {
        for policy in [RestartPolicy::Never, RestartPolicy::OnFailure, RestartPolicy::Always] {
            for exit in [Some(0), Some(1), None] {
                let mut e = entry(false);
                e.config.restart_policy = policy;
                e.desired = true;
                e.exit = exit;
                e.complete_generation(Instant::now());
                let expected = policy == RestartPolicy::Always
                    || (policy == RestartPolicy::OnFailure && exit == Some(1));
                assert_eq!(e.pending.is_some(), expected, "{policy:?}, {exit:?}");
                assert_eq!(e.retries, u8::from(expected));
                if !expected {
                    assert_eq!(e.phase, match exit {
                        Some(0) => Phase::Exited, Some(_) => Phase::Failed, None => Phase::Unknown,
                    });
                    assert!(!e.desired);
                }
            }
            let mut transient = entry(false);
            transient.config.restart_policy = policy;
            transient.desired = true;
            transient.launch_failed(LaunchFailure::Transient(anyhow::anyhow!("transient")));
            assert_eq!(transient.pending.is_some(), policy != RestartPolicy::Never);
            let mut permanent = entry(false);
            permanent.config.restart_policy = policy;
            permanent.desired = true;
            permanent.launch_failed(LaunchFailure::Permanent(anyhow::anyhow!("permanent")));
            assert!(permanent.pending.is_none() && !permanent.desired);
            for restart in [false, true] {
                let mut stopped = entry(false);
                stopped.config.restart_policy = policy;
                stopped.stopping = true;
                stopped.desired = restart;
                stopped.complete_generation(Instant::now());
                assert_eq!(stopped.pending.is_some(), restart);
                assert_eq!(stopped.retries, 0);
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
            e.retry(now, RetryCause::Exit(Some(1)));
            assert_eq!(e.retries, attempt);
            assert_eq!(e.pending, Some(now + RETRY_DELAY));
        }
        e.pending = None;
        e.phase = Phase::Failed;
        e.retry(now, RetryCause::Exit(Some(1)));
        assert!(!e.desired && e.pending.is_none());
        e.started = Some(now);
        e.reset_retry_budget(now + STABLE - Duration::from_secs(1));
        assert_eq!(e.retries, MAX_RETRIES);
        e.reset_retry_budget(now + STABLE);
        assert_eq!(e.retries, 0);
    }
}
