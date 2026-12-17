use crate::{config::{Config, ProcessConfig}, manager::{Entry, Reservations}};
use serde::{Deserialize, Serialize};
use anyhow::{Context, Result};
use axum::{
    Router, Json,
    extract::{Path as RoutePath, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use std::{collections::HashMap, future::Future, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

struct App {
    active_port: u16,
    network_active: bool,
    state: Mutex<Option<SettingsState>>,
    config_path: PathBuf,
    history: Arc<crate::history::History>,
    viewers: Arc<tokio::sync::Semaphore>,
    settings_admission: Arc<tokio::sync::Semaphore>,
    exports: Arc<tokio::sync::Semaphore>,
    grants: Mutex<std::collections::HashMap<String, DownloadGrant>>,
    shutdown: tokio::sync::watch::Sender<bool>,
    mode: Mode,
    picker: Option<crate::picker::Client>,
    desktop_exit: Option<crate::desktop_session::ExitEvent>,
}
struct SettingsState {
    config: Config,
    revision: u64,
    instance: String,
    entries: Vec<Entry>,
    reservations: Arc<Reservations>,
}
#[derive(Serialize)]
struct Settings {
    instance: String,
    revision: u64,
    port: u16,
    config_path: PathBuf,
    log_path: PathBuf,
    active_port: u16,
    network_access: bool,
    network_active: bool,
    // Dashboard URLs for other devices while network access is active.
    addresses: Vec<String>,
    debug: bool,
    open_dashboard_on_launch: bool,
    stop_managed_on_exit: bool,
    terminal_retention_mib: u64,
    process: Vec<ProcessConfig>,
    can_quit: bool,
    desktop: bool,
    separate_desktop: bool,
    // Save responses only: configured entries with overlapping identities.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsUpdate {
    instance: String,
    revision: u64,
    port: u16,
    #[serde(default)]
    network_access: Option<bool>,
    #[serde(default)]
    debug: bool,
    #[serde(default)]
    terminal_retention_mib: Option<u64>,
    #[serde(default)]
    open_dashboard_on_launch: Option<bool>,
    #[serde(default)]
    stop_managed_on_exit: Option<bool>,
    process: Vec<ProcessConfig>,
}
type Shared = Arc<App>;
// Fixed admission limits: three viewers plus one export leave two typical
// HTTP/1.1 connections for control. No competing or nested permits.
const CONSOLE_VIEWER_LIMIT: usize = 3;
const CONSOLE_EXPORT_LIMIT: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode { Desktop { separate: bool }, Foreground, Service }
impl Mode {
    fn can_quit(self) -> bool { self != Self::Service }
    fn desktop(self) -> bool { matches!(self, Self::Desktop { .. }) }
    fn separate(self) -> bool { matches!(self, Self::Desktop { separate: true }) }
}

// No authentication: every client that reaches the listener has full
// control. Websites must not gain it through the user's browser, so only
// Host names that address this machine (DNS rebinding) are served and the
// API accepts only same-origin requests. Static pages stay reachable from
// links on other sites; they carry no data or control.
fn allowed(headers: &axum::http::HeaderMap, port: u16, api: bool) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false; };
    if !api { return crate::network::host_allowed(host, port, || crate::network::local().ok()); }
    let origin_ok = headers.get(header::ORIGIN).is_none_or(|v| v.to_str().ok()
        .is_some_and(|v| v.strip_prefix("http://").is_some_and(|o| o.eq_ignore_ascii_case(host))));
    let site_ok = headers.get("sec-fetch-site").is_none_or(|v| v == "same-origin" || v == "none");
    origin_ok && site_ok && crate::network::host_allowed(host, port, || crate::network::local().ok())
}

async fn guard(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let mut response = if allowed(req.headers(), app.active_port, req.uri().path().starts_with("/api/")) {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "Access from this address or website is not allowed").into_response()
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; style-src-elem 'self' 'unsafe-inline'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

#[derive(Serialize)]
struct About { version: &'static str, license: &'static str, dependencies: &'static str }
async fn about() -> Json<About> {
    Json(About { version: env!("CARGO_PKG_VERSION"), license: include_str!("../LICENSE"), dependencies: include_str!("../THIRD_PARTY_NOTICES.txt") })
}

async fn index() -> Html<&'static str> { Html(include_str!("../web/index.html")) }
async fn js() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/app.js")) }
async fn console_js() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/console.js")) }
async fn css() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/style.css")) }
async fn xterm_js() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/vendor/xterm.js")) }
async fn xterm_css() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/vendor/xterm.css")) }
async fn logo() -> impl IntoResponse { ([(header::CONTENT_TYPE, "image/svg+xml")], include_str!("../assets/process-monitor.svg")) }

async fn list(State(app): State<Shared>) -> Response {
    match app.state.lock() {
        Ok(mut guard) => {
            let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
            for e in state.entries.iter_mut() { e.observe(); }
            Json(state.entries.iter().map(Entry::snapshot).collect::<Vec<_>>()).into_response()
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "manager unavailable").into_response(),
    }
}

async fn action(State(app): State<Shared>, RoutePath((id, action)): RoutePath<(String, String)>) -> Response {
    let Ok(mut guard) = app.state.lock() else { return (StatusCode::INTERNAL_SERVER_ERROR, "manager unavailable").into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    let Some(e) = state.entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
    if let Err(message) = e.action(&action) {
        return (StatusCode::CONFLICT, message).into_response();
    }
    Json(e.snapshot()).into_response()
}

// Configured actions run by application/action ID only; the request carries
// no command. Desktop/foreground only: the service never runs actions.
async fn action_request(app: Shared, id: String, action_id: String, run: bool) -> Response {
    if app.mode == Mode::Service {
        return (StatusCode::FORBIDDEN, "Application actions are available only in desktop or foreground mode.").into_response();
    }
    let Ok(mut guard) = app.state.lock() else { return (StatusCode::INTERNAL_SERVER_ERROR, "manager unavailable").into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    let Some(e) = state.entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
    use crate::manager::ActionError;
    match if run { e.run_action(&action_id) } else { e.stop_action(&action_id) } {
        Ok(()) => Json(e.snapshot()).into_response(),
        Err(ActionError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(ActionError::Unavailable(message)) => (StatusCode::FORBIDDEN, message).into_response(),
        Err(ActionError::Conflict(message)) => (StatusCode::CONFLICT, message).into_response(),
    }
}
async fn run_action(State(app): State<Shared>, RoutePath((id, action_id)): RoutePath<(String, String)>) -> Response {
    action_request(app, id, action_id, true).await
}
async fn stop_action(State(app): State<Shared>, RoutePath((id, action_id)): RoutePath<(String, String)>) -> Response {
    action_request(app, id, action_id, false).await
}

// Explicit read-only identity check. Ordinary status polling never starts
// native discovery. Fence publication by settings revision and entry ticket;
// a start/edit/remove racing this call cannot publish stale evidence.
async fn refresh_identity(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let (revision, config, ticket, reservations) = {
        let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
        if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
        let Some(entry) = state.entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
        entry.observe();
        let Some((config, ticket)) = entry.begin_inspection() else {
            return (StatusCode::CONFLICT, "Stop this application before checking other instances.").into_response();
        };
        (state.revision, config, ticket, state.reservations.clone())
    };
    let service = app.mode == Mode::Service;
    let Ok(evidence) = tokio::task::spawn_blocking(move || crate::observation::inspect(config, service, reservations)).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let stale = || (StatusCode::CONFLICT, "Application changed while checking instances. Check again.").into_response();
    if state.revision != revision { return stale(); }
    let Some(entry) = state.entries.iter_mut().find(|e| e.id() == id) else { return stale(); };
    entry.observe();
    if !entry.publish_inspection(ticket, evidence) { return stale(); }
    Json(entry.snapshot()).into_response()
}

// Explicit learning request for a stable running generation. Only processes
// verified in this application's own job are offered; nothing is persisted.
async fn child_candidates(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let scope = {
        let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
        if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
        let Some(entry) = state.entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
        entry.observe();
        entry.learning_scope()
    };
    let Some((membership, root, generation)) = scope else {
        return (StatusCode::CONFLICT, "Start this application and wait until it is running to detect its processes.").into_response();
    };
    let candidates = match tokio::task::spawn_blocking(move || crate::observation::owned_candidates(membership, root)).await {
        Ok(Ok(candidates)) => candidates,
        Ok(Err(e)) => return (StatusCode::SERVICE_UNAVAILABLE, format!("Process detection unavailable: {e}")).into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    let Some(entry) = state.entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
    entry.observe();
    if entry.learning_scope().is_none_or(|(_, _, current)| current != generation) {
        return (StatusCode::CONFLICT, "Application restarted or stopped while detecting processes. Try again.").into_response();
    }
    Json(candidates).into_response()
}

// Advisory only: name configured pairs whose identities overlap so the user
// is not surprised by a later blocked start. Read-only file identity checks.
fn overlap_warnings(candidate: &Config, changed: &[String], service: bool) -> Vec<String> {
    let claims: Vec<_> = candidate.process.iter().map(|p| crate::launch::resolve(p, service).ok()
        .filter(|l| !service || local_paths(l))
        .and_then(|l| crate::identity::Claim::from_launch(&l).ok())).collect();
    let mut warnings = Vec::new();
    for (i, a) in candidate.process.iter().enumerate() {
        for (j, b) in candidate.process.iter().enumerate().skip(i + 1) {
            if !(changed.contains(&a.id) || changed.contains(&b.id)) { continue; }
            if a.allow_multiple_instances && b.allow_multiple_instances { continue; }
            if claims[i].as_ref().zip(claims[j].as_ref()).is_some_and(|(x, y)| x.matches(y)) {
                warnings.push(format!("{} and {} identify the same application. Only one of them can run unless multiple instances are allowed for both.", a.name, b.name));
            }
        }
    }
    warnings.truncate(8);
    warnings
}
// Protected mode never opens remote paths for advisory checks.
fn local_paths(launch: &crate::launch::ResolvedLaunch) -> bool {
    let local = |p: &Path| matches!(p.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)));
    local(&launch.target)
}

fn settings_view(app: &App, state: &SettingsState) -> Settings {
    let addresses = if !app.network_active { Vec::new() } else {
        crate::network::local().map(|local| std::iter::once(local.hostname).map(|name| format!("http://{name}:{}/", app.active_port))
            .chain(local.addresses.iter().map(|ip| format!("http://{ip}:{}/", app.active_port))).collect()).unwrap_or_default()
    };
    Settings { instance: state.instance.clone(), revision: state.revision, port: state.config.port, config_path: app.config_path.clone(),
        log_path: app.config_path.with_file_name("monitor.log"), active_port: app.active_port,
        network_access: state.config.network_access, network_active: app.network_active, addresses, debug: state.config.debug, open_dashboard_on_launch: state.config.open_dashboard_on_launch, stop_managed_on_exit: !app.mode.desktop() || state.config.stop_managed_on_exit, terminal_retention_mib: state.config.terminal_retention_mib, process: state.config.process.clone(),
        can_quit: app.mode.can_quit(), desktop: app.mode.desktop(), separate_desktop: app.mode.separate(), warnings: Vec::new() }
}

async fn get_settings(State(app): State<Shared>) -> Response {
    let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    Json(settings_view(&app, state)).into_response()
}

fn settings_candidate(state: &SettingsState, update: SettingsUpdate, mode: Mode) -> Config {
    let service = mode == Mode::Service;
    Config { port: update.port, network_access: update.network_access.unwrap_or(state.config.network_access), _legacy_token: None, debug: update.debug, open_dashboard_on_launch: if service { state.config.open_dashboard_on_launch } else { update.open_dashboard_on_launch.unwrap_or(state.config.open_dashboard_on_launch) }, stop_managed_on_exit: if mode.desktop() { update.stop_managed_on_exit.unwrap_or(state.config.stop_managed_on_exit) } else { state.config.stop_managed_on_exit }, terminal_retention_mib: update.terminal_retention_mib.unwrap_or(state.config.terminal_retention_mib), process: update.process }
}

// Only execution-relevant changes require re-admission of a retained service
// entry. An unavailable old entry must not prevent unrelated settings repairs.
fn same_workload(a: &ProcessConfig, b: &ProcessConfig) -> bool {
    a.id == b.id && a.program == b.program && a.runtime == b.runtime && a.cwd == b.cwd && a.args == b.args && a.env == b.env && a.child == b.child
}

// Actions are configured only in desktop/foreground mode. The service keeps
// each existing application's action list exactly as loaded and refuses edits.
fn service_actions_unchanged(old: &[ProcessConfig], candidate: &[ProcessConfig]) -> Result<()> {
    for p in candidate {
        let before = old.iter().find(|o| o.id == p.id).map_or(&[][..], |o| &o.action[..]);
        anyhow::ensure!(p.action == before, "Application actions can be changed only in the desktop or foreground monitor, not in the Windows service ({}).", p.id);
    }
    Ok(())
}

fn apply_settings(state: &mut SettingsState, candidate: Config, path: &Path, history: &Arc<crate::history::History>, mode: Mode,
    mut selectors: HashMap<String, Option<crate::identity::Selector>>) -> Result<()> {
    let service = mode == Mode::Service;
    for p in &candidate.process {
        if !state.config.process.iter().any(|old| old.id == p.id) {
            anyhow::ensure!(!history.contains_app(&p.id), "A removed application identity cannot be reused while terminal history exists; create a new application.");
        }
    }
    // A stable running generation may change only its child profile.
    let mut profiles = Vec::new();
    for (index, entry) in state.entries.iter().enumerate() {
        if candidate.process.iter().any(|p| p == entry.config()) { continue; }
        // Action definitions (and the application) stay fixed while a run is in flight.
        anyhow::ensure!(!entry.action_active(), "Wait for the running action of {} to finish, or stop it, before changing or removing the application.", entry.id());
        match candidate.process.iter().find(|p| p.id == entry.id()) {
            Some(p) if !entry.editable() && Entry::profile_only(entry.config(), p) && entry.profile_editable() => {
                let selector = selectors.remove(&p.id).context("child process identity was not verified")?;
                profiles.push((index, p.clone(), selector));
            }
            Some(_) => anyhow::ensure!(entry.editable(), "Stop {} before changing it. While running, only its child process can change.", entry.id()),
            None => anyhow::ensure!(entry.editable(), "Stop {} before removing it.", entry.id()),
        }
    }
    // Reserve updated child claims atomically before persisting; restore
    // them if any later step fails. A conflict leaves everything unchanged.
    let mut applied = Vec::new();
    let mut result = Ok(());
    for (index, config, selector) in profiles {
        let old = state.entries[index].config().clone();
        match state.entries[index].update_profile(config, selector) {
            Ok(previous) => applied.push((index, old, previous)),
            Err(e) => { result = Err(e); break; }
        }
    }
    // Persist first. A failed write does not modify the active configuration.
    if let Err(e) = result.and_then(|_| candidate.save(path)) {
        for (index, old, previous) in applied.into_iter().rev() { state.entries[index].revert_profile(old, previous); }
        return Err(e);
    }
    let mut previous = std::mem::take(&mut state.entries);
    let reservations = state.reservations.clone();
    state.entries = candidate.process.iter().map(|p| {
        if let Some(i) = previous.iter().position(|e| e.config() == p) {
            previous.swap_remove(i)
        } else { Entry::new_idle(p.clone(), history.clone()).for_service(service).with_reservations(reservations.clone()) }
    }).collect();
    state.config = candidate;
    state.revision += 1;
    tracing::info!(revision = state.revision, count = state.entries.len(), "settings saved");
    Ok(())
}

async fn save_settings(State(app): State<Shared>, Json(update): Json<SettingsUpdate>) -> Response {
    let Ok(permit) = app.settings_admission.clone().try_acquire_owned() else {
        return (StatusCode::CONFLICT, "Another settings save is in progress. Try again.").into_response();
    };
    let (instance, revision) = (update.instance.clone(), update.revision);
    let stale = || (StatusCode::CONFLICT, "Settings changed in another tab or monitor instance. Reload explicitly before saving.").into_response();
    let service = app.mode == Mode::Service;
    let (candidate, changed, generations, check_port, profiles, edited) = {
        let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
        if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
        if instance != state.instance || revision != state.revision { return stale(); }
        if service && update.port == 0 {
            return (StatusCode::BAD_REQUEST, "Windows service requires a fixed nonzero dashboard port.").into_response();
        }
        let candidate = settings_candidate(state, update, app.mode);
        let check_port = candidate.port != 0 && candidate.port != app.active_port
            && (candidate.port != state.config.port || candidate.network_access != state.config.network_access);
        if let Err(e) = candidate.validate() { return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(); }
        if service { if let Err(e) = service_actions_unchanged(&state.config.process, &candidate.process) { return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(); } }
        let changed: Vec<_> = candidate.process.iter().filter(|p| !state.config.process.iter().any(|old|
            if service { same_workload(old, p) } else { old == *p })).cloned().collect();
        let generations: Vec<_> = state.entries.iter().filter(|e| !candidate.process.iter().any(|p| p == e.config()))
            .map(|e| (e.id().to_owned(), e.generation())).collect();
        // Child profiles are verified off the state lock like workloads.
        let profiles: Vec<_> = candidate.process.iter().filter(|p| !state.config.process.iter()
            .any(|old| old.id == p.id && old.child == p.child)).map(|p| (p.id.clone(), p.child.clone())).collect();
        let edited: Vec<_> = candidate.process.iter().filter(|p| !state.config.process.contains(p)).map(|p| p.id.clone()).collect();
        (candidate, changed, generations, check_port, profiles, edited)
    };
    let (port, network) = (candidate.port, candidate.network_access);
    // Keep the sole admission permit even if the request disconnects. Native
    // path checks run outside the shared state lock and HTTP executor.
    let advisory = candidate.clone();
    let admission = tokio::task::spawn_blocking(move || -> Result<_> {
        if check_port {
            anyhow::ensure!(std::net::TcpListener::bind((listen_address(network), port)).is_ok(),
                "The selected port is already in use. Choose another.");
        }
        let mut guards = Vec::new();
        for p in &changed {
            let resolved = crate::launch::resolve(p, service)
                .with_context(|| format!("application {}: invalid launch configuration", p.id))?;
            guards.extend(crate::launch::admit(&resolved, service)
                .with_context(|| format!("application {}: launch admission rejected", p.id))?);
        }
        let mut selectors = HashMap::new();
        for (id, child) in profiles {
            let selector = child.as_ref().map(crate::identity::Selector::open).transpose()
                .with_context(|| format!("application {id}: child process file not found or inaccessible"))?;
            selectors.insert(id, selector);
        }
        let warnings = overlap_warnings(&advisory, &edited, service);
        Ok((permit, guards, selectors, warnings))
    }).await;
    let (_permit, _guards, selectors, warnings) = match admission {
        Ok(Ok(value)) => value,
        Ok(Err(e)) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Settings validation failed.").into_response(),
    };
    let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    if instance != state.instance || revision != state.revision { return stale(); }
    for entry in &mut state.entries { entry.observe(); }
    for (id, generation) in generations {
        if !state.entries.iter().any(|e| e.id() == id && e.generation() == generation) {
            return (StatusCode::CONFLICT, "An application restarted during validation. Try saving again.").into_response();
        }
    }
    if let Err(e) = apply_settings(state, candidate, &app.config_path, &app.history, app.mode, selectors) {
        return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response();
    }
    let mut view = settings_view(&app, state);
    view.warnings = warnings;
    Json(view).into_response()
}

fn tail_log(path: &Path) -> Response {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> Result<String> {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(32768)))?;
        let mut bytes = Vec::new();
        file.take(32768).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    match read() {
        Ok(log) => Json(log).into_response(),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            Json("No log entries yet.").into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Diagnostic log is unavailable").into_response(),
    }
}

// Wire format: type (u8), payload length (u32 big-endian), payload.
// 1 session identity, 2 data (u64 byte offset + VT), 3 gap (u64 next offset),
// 4 end, 5 status. Control messages never enter the raw transcript or parser.
const FRAME_LIMIT: usize = 32768 - 5;
fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}
fn data_frame(offset: u64, bytes: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(8 + bytes.len());
    data.extend_from_slice(&offset.to_be_bytes());
    data.extend_from_slice(bytes);
    frame(2, &data)
}
fn current_output(app: &App, id: &str) -> Option<tokio::sync::watch::Receiver<crate::terminal::OutputState>> {
    let guard = app.state.lock().ok()?;
    let state = guard.as_ref()?;
    Some(state.entries.iter().find(|e| e.id() == id)?.terminal())
}
async fn pinned_file(history: Arc<crate::history::History>, id: String) -> std::io::Result<(crate::history::Pin, tokio::fs::File)> {
    let (pin, file) = tokio::task::spawn_blocking(move || {
        history.pin(&id).map_err(std::io::Error::other)
    }).await.map_err(std::io::Error::other)??;
    Ok((pin, tokio::fs::File::from_std(file)))
}
struct ConsoleFeed {
    history: Arc<crate::history::History>,
    latest: Option<tokio::sync::watch::Receiver<crate::terminal::OutputState>>,
    initial: Option<crate::history::Session>,
    shutdown: tokio::sync::watch::Receiver<bool>,
    _viewer: tokio::sync::OwnedSemaphorePermit,
    session: Option<String>,
    offset: u64,
    opened: Option<(crate::history::Pin, tokio::fs::File)>,
    status: String,
    ended: bool,
}
impl ConsoleFeed {
    async fn next(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        use crate::terminal::ReadWindow;
        use std::io::{Error, SeekFrom};
        loop {
            if *self.shutdown.borrow() { return Ok(None); }
            let state = self.latest.as_mut().map(|r| r.borrow_and_update().clone());
            let live = state.as_ref().filter(|s| s.session_id.is_some());
            let id = live.and_then(|s| s.session_id.clone()).or_else(|| self.initial.as_ref().map(|s| s.id.clone()));
            if self.session != id {
                self.session = id;
                self.offset = 0;
                self.opened = None;
                self.status.clear();
                self.ended = false;
                if let Some(id) = &self.session { return Ok(Some(frame(1, id.as_bytes()))); }
            }
            let (committed, ended, status) = if let Some(s) = live {
                let lifecycle = if s.finalized { "Ended" } else if s.ended { "Finishing recording" } else { "Live" };
                let detail = if s.error.is_some() { " · capture failed" } else if s.recording_error.is_some() { " · partial recording" } else { " · read-only" };
                (s.committed, s.finalized, format!("{lifecycle}{detail}"))
            } else if let Some(s) = &self.initial {
                (s.committed, true, if s.recording == crate::history::Recording::Complete {
                    "Ended · retained history".into()
                } else { "Historical snapshot · partial or unfinished recording".into() })
            } else { (0, false, "No terminal session yet".into()) };
            if self.status != status {
                self.status = status;
                return Ok(Some(frame(5, self.status.as_bytes())));
            }
            // Prefer bytes still in the shared native window: live viewers
            // never need to wait for the filesystem when those bytes are present.
            let mut gap = None;
            if let Some(capture) = live.and_then(|s| s.capture.as_ref()) {
                match capture.read(self.offset) {
                    ReadWindow::Data(bytes, skip) => {
                        self.opened = None;
                        let output = data_frame(self.offset, &bytes[skip..]);
                        self.offset += (bytes.len() - skip) as u64;
                        return Ok(Some(output));
                    }
                    ReadWindow::Gap(next) => { gap = Some(next); }
                    ReadWindow::Pending | ReadWindow::End => {}
                }
            }
            if self.offset < committed {
                if self.opened.is_none() {
                    let id = self.session.clone().ok_or_else(|| Error::other("missing session"))?;
                    let (pin, mut file) = pinned_file(self.history.clone(), id).await?;
                    file.seek(SeekFrom::Start(self.offset)).await?;
                    self.opened = Some((pin, file));
                }
                let (_, file) = self.opened.as_mut().unwrap();
                let mut bytes = vec![0u8; (committed - self.offset).min((FRAME_LIMIT - 8) as u64) as usize];
                file.read_exact(&mut bytes).await?;
                let output = data_frame(self.offset, &bytes);
                self.offset += bytes.len() as u64;
                return Ok(Some(output));
            }
            self.opened = None;
            if let Some(next) = gap {
                if self.latest.as_ref().is_some_and(|r| r.borrow().committed > self.offset) { continue; }
                self.offset = next;
                return Ok(Some(frame(3, &next.to_be_bytes())));
            }
            if ended && !self.ended {
                self.ended = true;
                return Ok(Some(frame(4, &[])));
            }
            if let Some(latest) = self.latest.as_mut() {
                tokio::select! {
                    changed = latest.changed() => if changed.is_err() { return Ok(None); },
                    _ = self.shutdown.changed() => return Ok(None),
                }
            } else { return Ok(None); }
        }
    }
}
async fn history_status(State(app): State<Shared>) -> Response {
    let history = app.history.clone();
    match tokio::task::spawn_blocking(move || history.status()).await {
        Ok(status) => Json(status).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn inventory(State(app): State<Shared>) -> Response {
    let history = app.history.clone();
    match tokio::task::spawn_blocking(move || history.sessions()).await {
        Ok(sessions) => Json(sessions).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
fn feed_response(feed: ConsoleFeed) -> Response {
    let stream = futures_util::stream::unfold(Some(feed), |feed| async move {
        let mut feed = feed?;
        match feed.next().await {
            Ok(Some(bytes)) => Some((Ok(bytes), Some(feed))),
            Ok(None) => None,
            Err(e) => Some((Err(e), None)),
        }
    });
    ([(header::CONTENT_TYPE, "application/octet-stream")], axum::body::Body::from_stream(stream)).into_response()
}
async fn console_stream(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let Some(latest) = current_output(&app, &id) else { return StatusCode::NOT_FOUND.into_response(); };
    let Ok(viewer) = app.viewers.clone().try_acquire_owned() else { return StatusCode::TOO_MANY_REQUESTS.into_response(); };
    let history = app.history.clone();
    let has_current = latest.borrow().session_id.is_some();
    let initial = if !has_current {
        let history = history.clone();
        tokio::task::spawn_blocking(move || history.sessions().into_iter().find(|s| s.app_id == id && s.action_id.is_none())).await.ok().flatten()
    } else { None };
    feed_response(ConsoleFeed { history, latest: Some(latest), initial, shutdown: app.shutdown.subscribe(),
        _viewer: viewer, session: None, offset: 0, opened: None, status: String::new(), ended: false })
}
async fn history_stream(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let Ok(viewer) = app.viewers.clone().try_acquire_owned() else { return StatusCode::TOO_MANY_REQUESTS.into_response(); };
    let Ok((pin, file)) = pinned_file(app.history.clone(), id.clone()).await else { return StatusCode::NOT_FOUND.into_response(); };
    let initial = pin.meta.clone();
    // Pin the exact historical file before sending a response. The first
    // session frame is emitted separately; replay never switches generations.
    let feed = ConsoleFeed { history: app.history.clone(), latest: None, initial: Some(initial), shutdown: app.shutdown.subscribe(),
        _viewer: viewer, session: Some(id.clone()), offset: 0, opened: Some((pin, file)), status: String::new(), ended: false };
    let first = futures_util::stream::once(async move { Ok::<_, std::io::Error>(frame(1, id.as_bytes())) });
    let rest = futures_util::stream::unfold(Some(feed), |feed| async move {
        let mut feed = feed?;
        match feed.next().await {
            Ok(Some(bytes)) => Some((Ok(bytes), Some(feed))),
            Ok(None) => None,
            Err(e) => Some((Err(e), None)),
        }
    });
    use futures_util::StreamExt;
    ([(header::CONTENT_TYPE, "application/octet-stream")], axum::body::Body::from_stream(first.chain(rest))).into_response()
}

fn live_committed(app: &App, id: &str) -> Option<u64> {
    let guard = app.state.lock().ok()?;
    let state = guard.as_ref()?;
    state.entries.iter().find_map(|e| {
        e.terminal_outputs().into_iter().find_map(|receiver| {
            let s = receiver.borrow();
            (s.session_id.as_deref() == Some(id)).then_some(s.committed)
        })
    })
}
struct DownloadFile {
    _permit: tokio::sync::OwnedSemaphorePermit,
    _pin: Option<crate::history::Pin>,
    file: tokio::fs::File,
    len: u64,
    name: String,
}
async fn prepare_download(app: &App, id: String, requested: Option<u64>) -> Result<DownloadFile, StatusCode> {
    let permit = app.exports.clone().try_acquire_owned().map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let live = live_committed(app, &id);
    let (pin, file) = pinned_file(app.history.clone(), id.clone()).await.map_err(|_| StatusCode::NOT_FOUND)?;
    let available = live.unwrap_or(pin.meta.committed);
    let len = requested.unwrap_or(available);
    if len == 0 { return Err(StatusCode::NO_CONTENT); }
    if len > available || file.metadata().await.map(|m| m.len() < len).unwrap_or(true) {
        return Err(StatusCode::CONFLICT);
    }
    Ok(DownloadFile { _permit: permit, _pin: Some(pin), file, len, name: format!("terminal-{id}.vt") })
}
fn download_response(app: &App, download: DownloadFile) -> Response {
    use tokio::io::AsyncReadExt;
    let DownloadFile { _permit, _pin, file, len, name } = download;
    let shutdown = app.shutdown.subscribe();
    let stream = futures_util::stream::unfold(Some((_permit, _pin, file.take(len), shutdown)), |state| async move {
        let (permit, pin, mut file, shutdown) = state?;
        if *shutdown.borrow() { return None; }
        let mut bytes = vec![0u8; 32768];
        match file.read(&mut bytes).await {
            Ok(0) => None,
            Ok(n) => { bytes.truncate(n); Some((Ok(bytes), Some((permit, pin, file, shutdown)))) },
            Err(e) => Some((Err(e), None)),
        }
    });
    let disposition = format!("attachment; filename=\"{name}\"");
    ([(header::CONTENT_TYPE, "application/octet-stream".to_owned()), (header::CONTENT_DISPOSITION, disposition), (header::CONTENT_LENGTH, len.to_string())], axum::body::Body::from_stream(stream)).into_response()
}
async fn console_download(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let Some(receiver) = current_output(&app, &id) else { return StatusCode::NOT_FOUND.into_response(); };
    let state = receiver.borrow().clone();
    let Some(id) = state.session_id else { return StatusCode::NO_CONTENT.into_response(); };
    if state.committed == 0 { return StatusCode::NO_CONTENT.into_response(); }
    match prepare_download(&app, id, Some(state.committed)).await {
        Ok(download) => download_response(&app, download),
        Err(status) => status.into_response(),
    }
}
struct DownloadGrant { download: DownloadFile, expires: std::time::Instant }
#[derive(Serialize)]
struct GrantView { url: String }
fn grant(app: &App, download: DownloadFile) -> Response {
    let Ok(token) = crate::config::random_token() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let now = std::time::Instant::now();
    let Ok(mut grants) = app.grants.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    grants.retain(|_, g| g.expires > now);
    // A one-use grant owns the exact already-open snapshot; expiry releases
    // both the pin and export permit.
    grants.insert(token.clone(), DownloadGrant { download, expires: now + Duration::from_secs(30) });
    Json(GrantView { url: format!("/api/console/grant/{token}") }).into_response()
}
async fn issue_grant(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    match prepare_download(&app, id, None).await {
        Ok(download) => grant(&app, download),
        Err(status) => status.into_response(),
    }
}
async fn legacy_inventory(State(app): State<Shared>) -> Response {
    let history = app.history.clone();
    match tokio::task::spawn_blocking(move || history.legacy_files()).await {
        Ok(Ok(files)) => Json(files).into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
async fn legacy_grant(State(app): State<Shared>, RoutePath(name): RoutePath<String>) -> Response {
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Ok(permit) = app.exports.clone().try_acquire_owned() else { return StatusCode::TOO_MANY_REQUESTS.into_response(); };
    let history = app.history.clone();
    let filename = name.clone();
    let Ok(Ok(file)) = tokio::task::spawn_blocking(move || history.legacy_file(&filename)).await else { return StatusCode::NOT_FOUND.into_response(); };
    let Ok(meta) = file.metadata() else { return StatusCode::CONFLICT.into_response(); };
    grant(&app, DownloadFile { _permit: permit, _pin: None, file: tokio::fs::File::from_std(file), len: meta.len(), name })
}
async fn redeem_grant(State(app): State<Shared>, RoutePath(token): RoutePath<String>) -> Response {
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let grant = {
        let Ok(mut grants) = app.grants.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        grants.remove(&token)
    };
    let Some(grant) = grant.filter(|g| g.expires > std::time::Instant::now()) else { return StatusCode::NOT_FOUND.into_response(); };
    download_response(&app, grant.download)
}

#[derive(Serialize)]
struct DiagnosticStatus { lost_writes: u64 }
async fn diagnostic_status() -> Json<DiagnosticStatus> {
    Json(DiagnosticStatus { lost_writes: crate::diagnostics::lost_writes() })
}

async fn open_data(State(app): State<Shared>) -> Response {
    if !app.mode.desktop() { return StatusCode::NOT_FOUND.into_response(); }
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Some(folder) = app.config_path.parent().map(Path::to_owned) else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    match tokio::task::spawn_blocking(move || crate::desktop::open_data_folder(&folder)).await {
        Ok(Ok(())) => Json(true).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
fn resolve_process_folder(mode: Mode, shutdown: bool, state: Option<&SettingsState>, id: &str) -> std::result::Result<PathBuf, StatusCode> {
    if !mode.desktop() { return Err(StatusCode::NOT_FOUND); }
    if shutdown { return Err(StatusCode::SERVICE_UNAVAILABLE); }
    let state = state.ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let entry = state.entries.iter().find(|e| e.id() == id).ok_or(StatusCode::NOT_FOUND)?;
    Ok(entry.config().cwd.clone())
}
async fn open_process_folder(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    let folder = {
        let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        match resolve_process_folder(app.mode, *app.shutdown.borrow(), guard.as_ref(), &id) {
            Ok(folder) => folder,
            Err(status) => return status.into_response(),
        }
    };
    match tokio::task::spawn_blocking(move || crate::desktop::open_folder(&folder, "Working directory")).await {
        Ok(Ok(())) => Json(true).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn diagnostic_log(State(app): State<Shared>) -> Response {
    tail_log(&app.config_path.with_file_name("monitor.log"))
}

#[derive(Serialize)]
struct Selection { path: Option<String> }

async fn choose_path(State(app): State<Shared>, RoutePath(kind): RoutePath<String>) -> Response {
    let Some(picker) = &app.picker else { return StatusCode::NOT_FOUND.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let kind = match kind.as_str() {
        "file" => crate::picker::Kind::File,
        "runtime" => crate::picker::Kind::Runtime,
        "folder" => crate::picker::Kind::Folder,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    // No manager lock is held during native selection. Dropping the request
    // signals the isolated host worker; shutdown independently verifies exit.
    let mut stop = app.shutdown.subscribe();
    let result = tokio::select! {
        biased;
        _ = async { if !*stop.borrow() { let _ = stop.changed().await; } } =>
            return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result = picker.pick(kind) => result,
    };
    match result {
        Ok(path) => Json(Selection { path }).into_response(),
        Err(crate::picker::Error::Busy) => (StatusCode::CONFLICT, "A native picker is already open.").into_response(),
        Err(crate::picker::Error::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(crate::picker::Error::HostLost(code)) => (StatusCode::BAD_GATEWAY, format!("Native picker host exited unexpectedly ({code}).")).into_response(),
        Err(crate::picker::Error::Native(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeQuery { target: PathBuf }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewQuery {
    program: PathBuf,
    #[serde(default)]
    runtime: Option<PathBuf>,
}
#[derive(Serialize)]
struct LaunchPreview {
    executable: PathBuf,
    command_line: String,
}
// The resolver's own command construction, without configured arguments
// (they may carry secrets) and without any filesystem or process access.
async fn launch_preview(State(app): State<Shared>, Json(query): Json<PreviewQuery>) -> Response {
    let service = app.mode == Mode::Service;
    let cwd = query.program.parent().map(Path::to_path_buf).unwrap_or_default();
    let config = ProcessConfig { id: "preview".into(), name: "preview".into(), program: query.program, runtime: query.runtime,
        cwd, args: Vec::new(), autostart: false, restart_policy: Default::default(), allow_multiple_instances: false,
        env: Default::default(), child: None, action: Vec::new(), web_url: None };
    match crate::launch::resolve(&config, service) {
        Ok(launch) => Json(LaunchPreview { executable: launch.executable, command_line: launch.command_line }).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn runtime_candidates(State(app): State<Shared>, Json(query): Json<RuntimeQuery>) -> Response {
    if app.mode == Mode::Service { return StatusCode::NOT_FOUND.into_response(); }
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Ok(permit) = app.settings_admission.clone().try_acquire_owned() else {
        return (StatusCode::CONFLICT, "Another validation is in progress. Try again.").into_response();
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::launch::runtime_candidates(&query.target)
    }).await;
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    match result {
        Ok(Ok(paths)) => Json(paths).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn service_view() -> Json<crate::service::View> {
    Json(crate::service::view())
}

#[derive(Serialize)]
struct ServiceOutcome { completed: bool }

async fn service_action(State(app): State<Shared>, RoutePath(action): RoutePath<String>) -> Response {
    let Some(native) = &app.picker else { return StatusCode::NOT_FOUND.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    let Some(action) = crate::service::AdminAction::parse(&action) else { return StatusCode::NOT_FOUND.into_response(); };
    let Ok(permit) = native.reserve_native() else { return (StatusCode::CONFLICT, "Another native interaction is already open.").into_response(); };
    let (tx, rx) = tokio::sync::oneshot::channel();
    if std::thread::Builder::new().name("native-service-consent".into()).spawn(move || {
        let _permit = permit;
        let result = crate::service::request_admin(action);
        let _ = tx.send(result);
    }).is_err() { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); }
    match rx.await {
        Ok(Ok(completed)) => Json(ServiceOutcome { completed }).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn get_startup(State(app): State<Shared>) -> Response {
    if !app.mode.desktop() { return StatusCode::NOT_FOUND.into_response(); }
    match crate::startup::status() {
        Ok(status) => Json(status).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartupUpdate { enabled: bool, open_dashboard: bool }

async fn set_startup(State(app): State<Shared>, Json(update): Json<StartupUpdate>) -> Response {
    if !app.mode.desktop() { return StatusCode::NOT_FOUND.into_response(); }
    let Ok(_guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    match crate::startup::set(update.enabled, update.open_dashboard) {
        Ok(status) => Json(status).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn desktop_preferences(State(app): State<Shared>) -> Response {
    if !app.mode.desktop() { return StatusCode::NOT_FOUND.into_response(); }
    let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    crate::desktop_session::DesktopPreferences {
        open_dashboard_on_launch: state.config.open_dashboard_on_launch,
        stop_managed_on_exit: state.config.stop_managed_on_exit,
    }.wire().into_response()
}

async fn report_browser_failure(State(app): State<Shared>) -> Response {
    if app.desktop_exit.is_none() { return StatusCode::NOT_FOUND.into_response(); }
    tracing::warn!("automatic browser launch failed");
    StatusCode::ACCEPTED.into_response()
}

async fn attach_desktop(State(app): State<Shared>) -> Response {
    let Some(event) = &app.desktop_exit else { return StatusCode::NOT_FOUND.into_response(); };
    let Ok(_guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    // Serialize reattachment with the quit decision and detached idle shutdown.
    match event.reset() {
        Ok(()) => (StatusCode::ACCEPTED, Json(true)).into_response(),
        Err(error) => {
            tracing::error!(%error, "could not reattach desktop tray");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
struct QuitPreference { stop_managed_on_exit: Option<bool> }

async fn quit(State(app): State<Shared>, axum::extract::Query(expected): axum::extract::Query<QuitPreference>) -> Response {
    if !app.mode.can_quit() {
        return (StatusCode::CONFLICT, "Stop the Windows service through Services.").into_response();
    }
    // Serialize the saved preference, detach or stop decision, and API actions.
    let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    use crate::supervisor::{exit_decision, ExitDecision};
    match exit_decision(app.mode.desktop(), state.config.stop_managed_on_exit,
        expected.stop_managed_on_exit, state.entries.iter().any(|entry| !entry.idle())) {
        ExitDecision::RejectStale => return (StatusCode::CONFLICT, "The saved exit preference changed. Reopen the exit confirmation.").into_response(),
        ExitDecision::Detach => {
            // Keep the original supervisor and every owned handle.
            let Some(event) = &app.desktop_exit else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
            if let Err(error) = event.signal() {
                tracing::error!(%error, "could not detach desktop tray");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            tracing::info!("desktop tray detached; application supervision continues");
        }
        ExitDecision::Shutdown => { app.shutdown.send_replace(true); }
    }
    (StatusCode::ACCEPTED, Json(true)).into_response()
}

fn listen_address(network: bool) -> std::net::Ipv4Addr {
    if network { std::net::Ipv4Addr::UNSPECIFIED } else { std::net::Ipv4Addr::LOCALHOST }
}

pub async fn run(config_path: &Path, stop: tokio::sync::watch::Sender<bool>, shutdown: impl Future<Output = ()>, ready: impl FnOnce(&str, bool) -> Result<()>, stopping: impl FnOnce() -> Result<()>, picker: Option<crate::picker::Client>, mode: Mode) -> Result<()> {
    let interactive = mode.can_quit();
    let mut quit_rx = stop.subscribe();
    let (config, first) = match std::fs::metadata(config_path) {
        Ok(_) => (Config::load(config_path)?, false),
        Err(e) if interactive && e.kind() == std::io::ErrorKind::NotFound => (Config::initial()?, true),
        Err(e) => return Err(e).context("read configuration"),
    };
    let logs = config_path.parent().context("configuration directory")?.join("logs");
    let history = crate::history::History::open(logs.join("terminal-history"), config.terminal_retention_mib);
    if !interactive {
        config.validate_service_port()?;
    }
    // A separate desktop session always uses a free loopback port.
    let network_active = config.network_access && !mode.separate();
    let requested_port = if mode.separate() { 0 } else { config.port };
    let listener = match tokio::net::TcpListener::bind((listen_address(network_active), requested_port)).await {
        Ok(listener) => listener,
        // Windows exclusive/reserved port conflicts may appear as WSAEACCES.
        // Only a loopback desktop preference can fall back; never rewrite it on disk.
        Err(e) if interactive && !network_active && config.port != 0 && (e.kind() == std::io::ErrorKind::AddrInUse || e.raw_os_error() == Some(10013)) => {
            tracing::warn!(preferred_port = config.port, error = %e, "preferred dashboard port unavailable; using automatic port for this session");
            tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.context("find available local port")?
        }
        Err(e) => return Err(e).with_context(|| format!("Dashboard port {} is unavailable", config.port)),
    };
    let active_port = listener.local_addr()?.port();
    if first {
        config.save(config_path)?;
        tracing::info!("created initial configuration");
    }
    // The fragment identifies this monitor instance to its own tray (desktop
    // exit event); it is not a dashboard credential.
    let instance = crate::config::random_token()?;
    let url = format!("http://127.0.0.1:{active_port}/#{instance}");
    let desktop_exit = if mode.desktop() { Some(crate::desktop_session::ExitEvent::create(&instance)?) } else { None };
    let reservations = Arc::new(Reservations::default());
    let entries = config.process.iter().cloned().map(|p| {
        let entry = if mode.separate() { Entry::new_idle(p, history.clone()) }
            else { Entry::new(p, history.clone()).for_service(mode == Mode::Service) };
        entry.with_reservations(reservations.clone())
    }).collect();
    if mode.separate() { tracing::info!("Separate desktop session: automatic workload startup suppressed"); }
    let open_dashboard_on_launch = config.open_dashboard_on_launch;
    let app = Arc::new(App {
        active_port,
        network_active,
        state: Mutex::new(Some(SettingsState { config, revision: 0, instance: crate::config::random_token()?, entries, reservations })),
        config_path: config_path.to_owned(),
        history,
        viewers: Arc::new(tokio::sync::Semaphore::new(CONSOLE_VIEWER_LIMIT)),
        settings_admission: Arc::new(tokio::sync::Semaphore::new(1)),
        exports: Arc::new(tokio::sync::Semaphore::new(CONSOLE_EXPORT_LIMIT)),
        grants: Mutex::new(std::collections::HashMap::new()),
        shutdown: stop.clone(),
        mode,
        picker,
        desktop_exit,
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(js))
        .route("/console.js", get(console_js))
        .route("/xterm.js", get(xterm_js))
        .route("/xterm.css", get(xterm_css))
        .route("/style.css", get(css))
        .route("/process-monitor.svg", get(logo))
        .route("/api/about", get(about))
        .route("/api/processes", get(list))
        .route("/api/settings", get(get_settings).put(save_settings))
        .route("/api/diagnostics", get(diagnostic_log))
        .route("/api/diagnostics/open-data", post(open_data))
        .route("/api/diagnostics/status", get(diagnostic_status))
        .route("/api/processes/{id}/console", get(console_stream))
        .route("/api/processes/{id}/console/download", get(console_download))
        .route("/api/console/sessions", get(inventory))
        .route("/api/console/status", get(history_status))
        .route("/api/console/sessions/{id}/stream", get(history_stream))
        .route("/api/console/sessions/{id}/grant", post(issue_grant))
        .route("/api/console/grant/{token}", get(redeem_grant))
        .route("/api/console/legacy", get(legacy_inventory))
        .route("/api/console/legacy/{name}/grant", post(legacy_grant))
        .route("/api/picker/{kind}", post(choose_path))
        .route("/api/runtime-candidates", post(runtime_candidates))
        .route("/api/launch-preview", post(launch_preview))
        .route("/api/service", get(service_view))
        .route("/api/service/{action}", post(service_action))
        .route("/api/startup", get(get_startup).put(set_startup))
        .route("/api/desktop/preferences", get(desktop_preferences))
        .route("/api/desktop/attach", post(attach_desktop))
        .route("/api/desktop/browser-failure", post(report_browser_failure))
        .route("/api/quit", post(quit))
        .route("/api/processes/{id}/refresh", post(refresh_identity))
        .route("/api/processes/{id}/open-folder", post(open_process_folder))
        .route("/api/processes/{id}/child-candidates", post(child_candidates))
        .route("/api/processes/{id}/actions/{action_id}/run", post(run_action))
        .route("/api/processes/{id}/actions/{action_id}/stop", post(stop_action))
        .route("/api/processes/{id}/{action}", post(action))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app.clone());
    // Serve on the existing runtime before publishing readiness or launching
    // the browser. Confirm an actual HTTP exchange over TCP.
    let mut server_stop = stop.subscribe();
    let mut server = tokio::spawn(async move {
        axum::serve(listener, router).with_graceful_shutdown(async move {
            if !*server_stop.borrow() { let _ = server_stop.changed().await; }
        }).await
    });
    let mut server_finished = false;
    let mut detach_observation_failed = false;
    if let Err(error) = confirm_ready(&app).await.and_then(|_| {
        anyhow::ensure!(!*stop.borrow(), "shutdown requested during startup");
        ready(&url, open_dashboard_on_launch)
    }) {
        stop.send_replace(true);
        server.abort();
        let _ = server.await;
        if let Some(picker) = &app.picker {
            if !matches!(tokio::time::timeout(Duration::from_secs(8), picker.shutdown()).await, Ok(Ok(()))) {
                tracing::error!("native picker cleanup failed during startup; terminating supervisor with failure");
                std::process::exit(1);
            }
        }
        return Err(error);
    }
    tracing::info!(port = app.active_port, network = app.network_active, "dashboard ready");
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(shutdown);
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            _ = async { if !*quit_rx.borrow() { let _ = quit_rx.changed().await; } } => break Ok(()),
            result = &mut server => {
                server_finished = true;
                break result.context("HTTP task").and_then(|r| r.context("HTTP server"));
            },
            _ = interval.tick() => {
                if let Ok(mut grants) = app.grants.lock() { grants.retain(|_, g| g.expires > std::time::Instant::now()); }
                let mut guard = match app.state.lock() {
                    Ok(guard) => guard,
                    Err(_) => break Err(anyhow::anyhow!("manager lock poisoned")),
                };
                if let Some(state) = guard.as_mut() {
                    if !*stop.borrow() { for e in state.entries.iter_mut() { e.tick(); } }
                    // A detached supervisor is no longer needed once all
                    // applications and queued restarts have finished.
                    // Failure to observe a notification is not consent to stop.
                    // Keep the original owner available until an explicit exit.
                    if let Some(event) = &app.desktop_exit {
                        match event.signaled() {
                            Ok(signaled) => {
                                detach_observation_failed = false;
                                if signaled && state.entries.iter().all(Entry::idle) { stop.send_replace(true); }
                            }
                            Err(error) if !detach_observation_failed => {
                                tracing::error!(%error, "desktop detach observation failed; keeping supervisor available");
                                detach_observation_failed = true;
                            }
                            Err(_) => {}
                        }
                    }
                }
            }
        }
    };
    // Close the action gate before removing state or terminating owned jobs.
    stop.send_replace(true);
    if let Ok(mut grants) = app.grants.lock() { grants.clear(); }
    // Existing accepted connections may finish, but the action gate stays closed.
    let mut entries = app.state.lock().unwrap_or_else(|e| e.into_inner()).take().map(|s| s.entries).unwrap_or_default();
    tracing::info!("monitor stopping");
    let status_result = stopping();
    // Existing control responses can finish; console feeds and picker
    // requests observe the same stop signal. An unresponsive HTTP peer must
    // not extend the native workload shutdown deadline.
    let drain = async {
        if server_finished { return Ok(()); }
        match tokio::time::timeout(Duration::from_secs(2), &mut server).await {
            Ok(result) => result.context("HTTP task").and_then(|r| r.context("HTTP server")),
            Err(_) => {
                tracing::warn!("HTTP shutdown drain deadline exceeded; closing remaining connections");
                server.abort();
                let _ = server.await;
                Ok(())
            }
        }
    };
    let picker_cleanup = async {
        if let Some(picker) = &app.picker {
            tokio::time::timeout(Duration::from_secs(8), picker.shutdown()).await
                .context("native picker shutdown deadline exceeded")??;
        }
        Ok::<_, anyhow::Error>(())
    };
    let workloads = async {
        let result = shutdown_entries(&mut entries).await;
        tracing::info!(success = result.is_ok(), "workload shutdown completed");
        result
    };
    let http = async {
        let result = drain.await;
        tracing::info!(success = result.is_ok(), "HTTP shutdown drain completed");
        result
    };
    let picker = async {
        let result = picker_cleanup.await;
        tracing::info!(success = result.is_ok(), "native picker shutdown completed");
        result
    };
    let (cleanup, http_result, picker_result) = tokio::join!(workloads, http, picker);
    tracing::info!(workloads = cleanup.is_ok(), http = http_result.is_ok(),
        picker = picker_result.is_ok(), "supervisor shutdown stages completed");
    if let Err(error) = picker_result {
        tracing::error!(%error, "native picker shutdown failed; terminating supervisor with failure");
        std::process::exit(1);
    }
    if let Err(error) = cleanup {
        // A noncancelable native fault is a failed shutdown, not a successful
        // detached worker. Keep the generation owners and directory lock
        // alive until the process exits, which closes every owned job handle.
        tracing::error!(error=%error, "shutdown deadline exceeded; terminating monitor with failure");
        eprintln!("{error:#}");
        std::process::exit(1);
    }
    drop(entries);
    result.and(status_result).and(http_result)
}

async fn confirm_ready(app: &App) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", app.active_port)).await?;
        let request = format!("GET /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", app.active_port);
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        (&mut stream).take(4096).read_to_end(&mut response).await?;
        anyhow::ensure!(response.starts_with(b"HTTP/1.1 200 "), "dashboard readiness check failed");
        Ok::<(), anyhow::Error>(())
    }).await.context("dashboard readiness timed out")??;
    Ok(())
}

async fn shutdown_entries(entries: &mut [Entry]) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    // Issue stop to all entries first, never wait on one before signaling the others.
    for e in entries.iter_mut() { e.stop_all(); }
    loop {
        for e in entries.iter_mut() {
            if e.has_workload() {
                e.observe();
                // If termination failed, retry; observing never starts a process.
                if e.has_workload() { e.stop_all(); }
            }
        }
        if entries.iter().all(|e| !e.has_workload()) { return Ok(()); }
        if tokio::time::Instant::now() >= deadline {
            let ids = entries.iter().filter(|e| e.has_workload()).map(Entry::id).collect::<Vec<_>>().join(", ");
            anyhow::bail!("shutdown timed out waiting for: {ids}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_foreign_hosts_and_cross_origin_requests() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut map = axum::http::HeaderMap::new();
            for (name, value) in pairs { map.insert(*name, HeaderValue::from_static(value)); }
            map
        };
        assert!(allowed(&headers(&[("host", "127.0.0.1:8787")]), 8787, true));
        assert!(allowed(&headers(&[("host", "192.168.1.20:8787"), ("origin", "http://192.168.1.20:8787"), ("sec-fetch-site", "same-origin")]), 8787, true));
        assert!(allowed(&headers(&[("host", "localhost:8787"), ("sec-fetch-site", "none")]), 8787, true));
        assert!(!allowed(&headers(&[]), 8787, true));
        assert!(!allowed(&headers(&[("host", "127.0.0.1:8787"), ("origin", "http://evil.example")]), 8787, true));
        assert!(!allowed(&headers(&[("host", "127.0.0.1:8787"), ("origin", "null")]), 8787, true));
        assert!(!allowed(&headers(&[("host", "127.0.0.1:8787"), ("origin", "https://127.0.0.1:8787")]), 8787, true));
        assert!(!allowed(&headers(&[("host", "127.0.0.1:8787"), ("sec-fetch-site", "cross-site")]), 8787, true));
        assert!(!allowed(&headers(&[("host", "127.0.0.1:8787"), ("sec-fetch-site", "same-site")]), 8787, true));
        assert!(!allowed(&headers(&[("host", "rebound.invalid:8787")]), 8787, true));
        // A link from another site may open the page, never use the API.
        assert!(allowed(&headers(&[("host", "127.0.0.1:8787"), ("sec-fetch-site", "cross-site")]), 8787, false));
        assert!(!allowed(&headers(&[("host", "rebound.invalid:8787")]), 8787, false));
    }
    #[test]
    fn service_rejects_action_changes_and_preserves_existing_actions() {
        let app = |id: &str, actions: &str| -> ProcessConfig { toml::from_str(&format!(r#"id = "{id}"
name = "Test"
program = 'C:\Apps\test.exe'
cwd = 'C:\Apps'
{actions}"#)).unwrap() };
        let one = "[[action]]\nid = \"update\"\nname = \"Update\"\nicon = \"update\"\nprogram = 'C:\\Apps\\up.exe'\ncwd = 'C:\\Apps'\n";
        let old = vec![app("a", one), app("b", "")];
        // Other edits that keep the configured actions unchanged are accepted.
        let mut renamed = app("a", one); renamed.name = "Renamed".into();
        assert!(service_actions_unchanged(&old, &[renamed, app("b", "")]).is_ok());
        assert!(service_actions_unchanged(&old, &[app("b", "")]).is_ok());
        // Removing, adding or editing actions is refused, also for new applications.
        assert!(service_actions_unchanged(&old, &[app("a", ""), app("b", "")]).is_err());
        assert!(service_actions_unchanged(&old, &[app("a", one), app("b", one)]).is_err());
        assert!(service_actions_unchanged(&old, &[app("a", one), app("c", one)]).is_err());
        let mut edited = app("a", one); edited.action[0].name = "Upgrade".into();
        assert!(service_actions_unchanged(&old, &[edited]).is_err());
    }
    #[test]
    fn resolve_process_folder_enforces_desktop_mode_shutdown_and_known_id() {
        let root = std::env::temp_dir().join(format!("pm-web-folder-{}", crate::config::random_token().unwrap()));
        let history = crate::history::History::open_limits(root.clone(), 32, 2);
        let process: ProcessConfig = toml::from_str(r#"id = "app-1"
name = "Test"
program = 'C:\Apps\test.exe'
cwd = 'C:\Apps'"#).unwrap();
        let expected_cwd = process.cwd.clone();
        let config = Config {
            port: 8787,
            network_access: false,
            _legacy_token: None,
            debug: false,
            open_dashboard_on_launch: false,
            stop_managed_on_exit: false,
            terminal_retention_mib: 256,
            process: vec![process.clone()],
        };
        let state = SettingsState {
            config,
            revision: 1,
            instance: "inst-1".into(),
            entries: vec![Entry::new(process, history.clone())],
            reservations: Arc::new(Reservations::default()),
        };

        assert_eq!(resolve_process_folder(Mode::Service, false, Some(&state), "app-1"), Err(StatusCode::NOT_FOUND));
        assert_eq!(resolve_process_folder(Mode::Foreground, false, Some(&state), "app-1"), Err(StatusCode::NOT_FOUND));
        assert_eq!(resolve_process_folder(Mode::Desktop { separate: false }, true, Some(&state), "app-1"), Err(StatusCode::SERVICE_UNAVAILABLE));
        assert_eq!(resolve_process_folder(Mode::Desktop { separate: false }, false, None, "app-1"), Err(StatusCode::SERVICE_UNAVAILABLE));
        assert_eq!(resolve_process_folder(Mode::Desktop { separate: false }, false, Some(&state), "missing"), Err(StatusCode::NOT_FOUND));
        assert_eq!(resolve_process_folder(Mode::Desktop { separate: false }, false, Some(&state), "app-1"), Ok(expected_cwd.clone()));
        assert_eq!(resolve_process_folder(Mode::Desktop { separate: true }, false, Some(&state), "app-1"), Ok(expected_cwd));

        drop(state);
        drop(history);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reordering_applications_preserves_running_entries_and_updates_snapshot_order() {
        let root = std::env::temp_dir().join(format!("pm-web-reorder-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join("config.toml");
        let history = crate::history::History::open_limits(root.clone(), 32, 2);
        let app1: ProcessConfig = toml::from_str(r#"id = "app-1"
name = "First"
program = 'C:\Apps\first.exe'
cwd = 'C:\Apps'
autostart = true"#).unwrap();
        let app2: ProcessConfig = toml::from_str(r#"id = "app-2"
name = "Second"
program = 'C:\Apps\second.exe'
cwd = 'C:\Apps'
autostart = false"#).unwrap();
        let entry1 = Entry::new(app1.clone(), history.clone());
        assert!(!entry1.editable());
        let rx1 = entry1.terminal();
        let entry2 = Entry::new(app2.clone(), history.clone());
        assert!(entry2.editable());
        let config = Config {
            port: 8787,
            network_access: false,
            _legacy_token: None,
            debug: false,
            open_dashboard_on_launch: false,
            stop_managed_on_exit: false,
            terminal_retention_mib: 256,
            process: vec![app1.clone(), app2.clone()],
        };
        let mut state = SettingsState {
            config: config.clone(),
            revision: 1,
            instance: "inst-1".into(),
            entries: vec![entry1, entry2],
            reservations: Arc::new(Reservations::default()),
        };

        let candidate = Config { process: vec![app2.clone(), app1.clone()], ..config };
        apply_settings(&mut state, candidate, &config_path, &history, Mode::Desktop { separate: false }, HashMap::new()).unwrap();

        assert_eq!(state.revision, 2);
        assert_eq!(state.config.process, vec![app2.clone(), app1.clone()]);
        assert_eq!(state.entries.iter().map(Entry::id).collect::<Vec<_>>(), vec!["app-2", "app-1"]);
        assert!(!state.entries[1].editable());
        assert!(rx1.same_channel(&state.entries[1].terminal()));
        let snapshots: Vec<_> = state.entries.iter().map(|e| serde_json::to_value(e.snapshot()).unwrap()).collect();
        assert_eq!(snapshots.iter().map(|s| s["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["app-2", "app-1"]);
        assert_eq!(snapshots[1]["phase"], "restart_wait");
        let on_disk = Config::load(&config_path).unwrap();
        assert_eq!(on_disk.process, vec![app2, app1]);

        drop(rx1);
        drop(state);
        drop(history);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod terminal_feed_tests {
    use super::*;
    use std::{io::Write, time::Duration};

    fn assert_frame(frame: Vec<u8>, kind: u8, payload: &[u8]) {
        assert_eq!(frame[0], kind);
        assert_eq!(u32::from_be_bytes(frame[1..5].try_into().unwrap()) as usize, payload.len());
        assert_eq!(&frame[5..], payload);
        assert!(frame.len() <= 32768);
    }
    async fn next(feed: &mut ConsoleFeed) -> Vec<u8> {
        tokio::time::timeout(Duration::from_secs(2), feed.next()).await.unwrap().unwrap().unwrap()
    }
    fn bytes_at(offset: u64, bytes: &[u8]) -> Vec<u8> {
        let mut result = offset.to_be_bytes().to_vec();
        result.extend_from_slice(bytes);
        result
    }

    #[tokio::test]
    async fn retained_prefix_live_handoff_gap_generation_and_shutdown_are_ordered() {
        use crate::{history::{History, Session, Recording}, terminal::{Capture, output}};
        let root = std::env::temp_dir().join(format!("pm-feed-{}", crate::config::random_token().unwrap()));
        let history = History::open_limits(root.clone(), 32, 2);
        let id = "a".repeat(64);
        let meta = Session::new(id.clone(), "fixture", "Replay fixture");
        let (mut file, _) = history.begin(meta).unwrap();
        // UTF-8 scalar deliberately split across durable prefix and live data.
        let prefix = [b'A', 0xf0, 0x9f];
        file.write_all(&prefix).unwrap(); file.sync_all().unwrap();
        history.checkpoint(&id, 3).unwrap();
        let capture = Capture::fixture(6);
        capture.fixture_push(&prefix);
        capture.fixture_push(&[0x9a, 0x80, 0x1b]);
        capture.fixture_push(b"[31");
        let output = output();
        output.send_modify(|s| {
            s.session_id = Some(id.clone());
            s.capture = Some(capture.clone());
            s.committed = 3;
        });
        let (shutdown, _) = tokio::sync::watch::channel(false);
        let permits = Arc::new(tokio::sync::Semaphore::new(CONSOLE_VIEWER_LIMIT));
        let make = || ConsoleFeed { history: history.clone(), latest: Some(output.subscribe()),
            initial: None, shutdown: shutdown.subscribe(), _viewer: permits.clone().try_acquire_owned().unwrap(),
            session: None, offset: 0, opened: None, status: String::new(), ended: false };
        let mut fast = make();
        let mut slow = make();
        for feed in [&mut fast, &mut slow] {
            assert_frame(next(feed).await, 1, id.as_bytes());
            assert_frame(next(feed).await, 5, b"Live \xc2\xb7 read-only");
        }
        assert_frame(next(&mut fast).await, 2, &bytes_at(0, &prefix));
        assert_frame(next(&mut fast).await, 2, &bytes_at(3, &[0x9a, 0x80, 0x1b]));
        assert_frame(next(&mut fast).await, 2, &bytes_at(6, b"[31"));
        // The slow viewer sees the retained prefix, then an explicit gap,
        // never the missing bytes silently spliced onto the prefix.
        assert_frame(next(&mut slow).await, 2, &bytes_at(0, &prefix));
        capture.fixture_push(b"mXY");
        output.send_modify(|_| {});
        assert_frame(next(&mut slow).await, 3, &6u64.to_be_bytes());
        assert_frame(next(&mut slow).await, 2, &bytes_at(6, b"[31"));
        assert_frame(next(&mut slow).await, 2, &bytes_at(9, b"mXY"));
        assert_frame(next(&mut fast).await, 2, &bytes_at(9, b"mXY"));
        drop(file);
        history.finish(&id, 3, Some(3), Recording::Incomplete).unwrap();
        history.deactivate(&id);
        capture.fixture_finish();
        output.send_modify(|s| { s.ended = true; s.finalized = true;
            s.recording_error = Some("fixture gap".into()); });
        for feed in [&mut fast, &mut slow] {
            assert_frame(next(feed).await, 5, b"Ended \xc2\xb7 partial recording");
            assert_frame(next(feed).await, 4, &[]);
        }
        let new_id = "b".repeat(64);
        let new_capture = Capture::fixture(6);
        new_capture.fixture_push(b"new");
        output.send_modify(|s| {
            *s = crate::terminal::OutputState::default();
            s.session_id = Some(new_id.clone()); s.capture = Some(new_capture);
        });
        assert_frame(next(&mut fast).await, 1, new_id.as_bytes());
        assert_frame(next(&mut fast).await, 5, b"Live \xc2\xb7 read-only");
        assert_frame(next(&mut fast).await, 2, &bytes_at(0, b"new"));
        shutdown.send_replace(true);
        assert!(tokio::time::timeout(Duration::from_secs(2), fast.next()).await.unwrap().unwrap().is_none());
        drop(fast); drop(slow);
        assert_eq!(permits.available_permits(), CONSOLE_VIEWER_LIMIT);
        drop(history);
        std::fs::remove_dir_all(root).unwrap();
    }
}
