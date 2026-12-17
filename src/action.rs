//! One-shot configured action runs. Separate from the managed application's
//! lifecycle: no autostart, retry or health checks, and completion never
//! changes the application's state. Reuses the canonical resolver, ConPTY
//! capture, Job Object ownership and terminal history.
use crate::{config::{ActionConfig, ProcessConfig}, job::Job, manager::LifecyclePermit};
use serde::Serialize;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, thread::{self, JoinHandle}, time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State { Starting, Running, Stopping, Succeeded, Failed, Stopped }

/// Last action run of one application, as reported in its snapshot.
#[derive(Clone, Serialize)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub state: State,
    pub exit_code: Option<u32>,
    pub error: Option<String>,
    /// Terminal-history session of this run (never the application's).
    pub session: Option<String>,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
}

enum Task {
    Launch { task: JoinHandle<anyhow::Result<Job>>, cancel: Arc<AtomicBool> },
    Running(Job),
    Close(JoinHandle<()>),
}

pub struct Run {
    status: Status,
    output: crate::terminal::Output,
    task: Option<Task>,
    stop_requested: bool,
}

fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64 }

impl Run {
    /// Resolution, admission and native creation run on a worker thread,
    /// never on the manager mutex or an HTTP executor thread.
    pub fn start(app: &ProcessConfig, action: &ActionConfig, history: &Arc<crate::history::History>, service: bool) -> Result<Self, String> {
        let permit = LifecyclePermit::acquire().ok_or("Too many lifecycle operations are in progress; try again shortly.")?;
        let (app, action, history) = (app.clone(), action.clone(), history.clone());
        let status = Status { id: action.id.clone(), name: action.name.clone(), state: State::Starting, exit_code: None,
            error: None, session: None, started_ms: now_ms(), finished_ms: None };
        let output = crate::terminal::output();
        let updates = output.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let task = thread::Builder::new().name("action-launch".into()).spawn(move || {
            let _permit = permit;
            let resolved = crate::launch::resolve_action(&app, &action, service)?;
            let _guards = crate::launch::admit(&resolved, service)?;
            anyhow::ensure!(!cancelled.load(Ordering::Acquire), "action cancelled");
            let job = Job::launch(&resolved, &history, updates)?;
            if cancelled.load(Ordering::Acquire) {
                let _ = job.stop();
                drop(job);
                anyhow::bail!("action cancelled");
            }
            Ok(job)
        }).map_err(|e| format!("action could not start: {e}"))?;
        Ok(Self { status, output, task: Some(Task::Launch { task, cancel }), stop_requested: false })
    }

    pub fn terminal(&self) -> tokio::sync::watch::Receiver<crate::terminal::OutputState> { self.output.subscribe() }
    pub fn active(&self) -> bool { self.task.is_some() }
    pub fn id(&self) -> &str { &self.status.id }
    pub fn status(&self) -> Status {
        let mut status = self.status.clone();
        status.session = self.output.borrow().session_id.clone();
        status
    }

    fn finish(&mut self, state: State) {
        self.task = None;
        self.status.state = state;
        self.status.finished_ms = Some(now_ms());
    }

    /// Collect completed native work. Never launches anything.
    pub fn poll(&mut self) {
        match self.task.take() {
            None => {}
            Some(Task::Launch { task, cancel }) if !task.is_finished() => self.task = Some(Task::Launch { task, cancel }),
            Some(Task::Launch { task, .. }) => match task.join() {
                Ok(Ok(job)) => {
                    self.status.state = State::Running;
                    if self.stop_requested {
                        self.status.state = State::Stopping;
                        if let Err(e) = job.stop() { self.status.error = Some(format!("stop failed: {e}")); }
                    }
                    self.task = Some(Task::Running(job));
                    self.poll();
                }
                Ok(Err(e)) => {
                    tracing::warn!(action = %self.status.id, error = %e, "action launch failed");
                    self.status.error = Some(format!("{e:#}"));
                    self.finish(if self.stop_requested { State::Stopped } else { State::Failed });
                }
                Err(_) => {
                    self.status.error = Some("native action launch worker panicked".into());
                    self.finish(State::Failed);
                }
            },
            Some(Task::Running(job)) => match (job.active(), job.root_pid()) {
                (Ok(0), Ok(None)) => {
                    self.status.exit_code = job.exit_code().ok();
                    tracing::info!(action = %self.status.id, exit = ?self.status.exit_code, "action process tree ended");
                    // Terminal drain may block; close on a worker thread.
                    let Some(permit) = LifecyclePermit::acquire() else { self.task = Some(Task::Running(job)); return; };
                    let slot = Arc::new(std::sync::Mutex::new(Some(job)));
                    let closing = slot.clone();
                    match thread::Builder::new().name("action-close".into()).spawn(move || {
                        let _permit = permit;
                        let job = closing.lock().unwrap().take();
                        drop(job);
                    }) {
                        Ok(task) => self.task = Some(Task::Close(task)),
                        Err(_) => self.task = slot.lock().unwrap().take().map(Task::Running),
                    }
                }
                (Ok(_), Ok(_)) => self.task = Some(Task::Running(job)),
                (a, b) => {
                    self.status.error = Some(format!("job query failed: {a:?}, {b:?}"));
                    self.task = Some(Task::Running(job));
                }
            },
            Some(Task::Close(task)) if !task.is_finished() => self.task = Some(Task::Close(task)),
            Some(Task::Close(task)) => {
                if task.join().is_err() { self.status.error = Some("native action cleanup worker panicked".into()); }
                self.finish(if self.stop_requested { State::Stopped }
                    else if self.status.exit_code == Some(0) && self.status.error.is_none() { State::Succeeded }
                    else { State::Failed });
            }
        }
    }

    /// Forcefully stops the owned process tree. Never touches the application.
    pub fn stop(&mut self) -> Result<(), String> {
        self.poll();
        match &self.task {
            None => return Err(format!("{} is not running", self.status.name)),
            Some(Task::Launch { cancel, .. }) => cancel.store(true, Ordering::Release),
            Some(Task::Running(job)) => if !self.stop_requested {
                job.stop().map_err(|e| format!("stop failed: {e}"))?;
            },
            Some(Task::Close(_)) => return Ok(()),
        }
        self.stop_requested = true;
        self.status.state = State::Stopping;
        Ok(())
    }
}
