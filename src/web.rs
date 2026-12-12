use crate::{config::{Config, ProcessConfig}, manager::Entry};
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
use std::{future::Future, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

struct App {
    token: String,
    session_token: String,
    active_port: u16,
    host: String,
    localhost: String,
    state: Mutex<Option<SettingsState>>,
    config_path: PathBuf,
    history: Arc<crate::history::History>,
    shutdown: tokio::sync::watch::Sender<bool>,
    mode: Mode,
    picker: Option<crate::picker::Client>,
}
struct SettingsState {
    config: Config,
    revision: u64,
    instance: String,
    entries: Vec<Entry>,
}
#[derive(Serialize)]
struct Settings {
    instance: String,
    revision: u64,
    port: u16,
    config_path: PathBuf,
    log_path: PathBuf,
    active_port: u16,
    debug: bool,
    process: Vec<ProcessConfig>,
    can_quit: bool,
    desktop: bool,
    separate_desktop: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsUpdate {
    instance: String,
    revision: u64,
    port: u16,
    #[serde(default)]
    debug: bool,
    process: Vec<ProcessConfig>,
}
type Shared = Arc<App>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode { Desktop { separate: bool }, Foreground, Service }
impl Mode {
    fn can_quit(self) -> bool { self != Self::Service }
    fn desktop(self) -> bool { matches!(self, Self::Desktop { .. }) }
    fn separate(self) -> bool { matches!(self, Self::Desktop { separate: true }) }
}

fn same_token(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

async fn guard(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let host_ok = req.headers().get(header::HOST).and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == app.host || v == app.localhost);
    let origin_ok = req.headers().get(header::ORIGIN).is_none_or(|v| {
        v.to_str().ok().is_some_and(|v| v == format!("http://{}", app.host) || v == format!("http://{}", app.localhost))
    });
    let mut response = if !host_ok || !origin_ok {
        (StatusCode::FORBIDDEN, "local origin required").into_response()
    } else if req.uri().path().starts_with("/api/") &&
        !req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|v| same_token(v.as_bytes(), app.token.as_bytes()) || same_token(v.as_bytes(), app.session_token.as_bytes()))
    {
        (StatusCode::UNAUTHORIZED, "invalid or missing token").into_response()
    } else {
        next.run(req).await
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

fn settings_view(app: &App, state: &SettingsState) -> Settings {
    Settings { instance: state.instance.clone(), revision: state.revision, port: state.config.port, config_path: app.config_path.clone(),
        log_path: app.config_path.with_file_name("monitor.log"), active_port: app.active_port, debug: state.config.debug, process: state.config.process.clone(),
        can_quit: app.mode.can_quit(), desktop: app.mode.desktop(), separate_desktop: app.mode.separate() }
}

async fn get_settings(State(app): State<Shared>) -> Response {
    let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    Json(settings_view(&app, state)).into_response()
}

fn apply_settings(state: &mut SettingsState, update: SettingsUpdate, path: &Path, history: &Arc<crate::history::History>, service: bool) -> Result<()> {
    let candidate = Config { port: update.port, token: state.config.token.clone(), debug: update.debug, process: update.process };
    candidate.validate()?;
    for p in &candidate.process {
        if service { crate::service_security::workload(p)?; }
        if !state.config.process.iter().any(|old| old == p) {
            anyhow::ensure!(p.program.is_file(), "{}: application file not found.", p.name);
            anyhow::ensure!(p.cwd.is_dir(), "{}: working directory not found.", p.name);
        }
    }
    for entry in &mut state.entries {
        entry.observe();
        if !candidate.process.iter().any(|p| p == entry.config()) {
            anyhow::ensure!(entry.editable(), "Stop {} before changing or removing it.", entry.id());
        }
    }
    // Persist first. A failed write does not modify the active configuration.
    candidate.save(path)?;
    let mut previous = std::mem::take(&mut state.entries);
    state.entries = candidate.process.iter().map(|p| {
        if let Some(i) = previous.iter().position(|e| e.config() == p) {
            previous.swap_remove(i)
        } else { Entry::new_idle(p.clone(), history.clone()).for_service(service) }
    }).collect();
    state.config = candidate;
    state.revision += 1;
    tracing::info!(revision = state.revision, count = state.entries.len(), "settings saved");
    Ok(())
}

async fn save_settings(State(app): State<Shared>, Json(update): Json<SettingsUpdate>) -> Response {
    let Ok(mut guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
    let Some(state) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    if *app.shutdown.borrow() { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
    if update.instance != state.instance || update.revision != state.revision {
        return (StatusCode::CONFLICT, "Settings changed in another tab or monitor instance. Reload explicitly before saving.").into_response();
    }
    if !app.mode.can_quit() && update.port == 0 {
        return (StatusCode::BAD_REQUEST, "Windows service requires a fixed nonzero dashboard port.").into_response();
    }
    if update.port != 0 && update.port != state.config.port && update.port != app.active_port
        && std::net::TcpListener::bind(("127.0.0.1", update.port)).is_err() {
        return (StatusCode::BAD_REQUEST, "The selected port is already in use. Choose another.").into_response();
    }
    if let Err(e) = apply_settings(state, update, &app.config_path, &app.history, app.mode == Mode::Service) {
        return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response();
    }
    Json(settings_view(&app, state)).into_response()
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

// Temporary raw latest-session transport; the shared capture window can
// supply live bytes even while recording is unavailable. Never splice a gap.
async fn console_stream(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    use std::io::{self, SeekFrom};
    use crate::terminal::ReadWindow;
    let mut changes = {
        let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
        let Some(entry) = state.entries.iter().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
        entry.terminal()
    };
    let initial = changes.borrow_and_update().clone();
    let shutdown = app.shutdown.subscribe();
    let stream = futures_util::stream::unfold(
        (changes, shutdown, 0u64, initial.generation, false),
        |(mut changes, mut shutdown, mut offset, mut generation, failed)| async move {
            if failed { return None; }
            loop {
                if *shutdown.borrow() { return None; }
                let state = changes.borrow_and_update().clone();
                if generation != state.generation {
                    generation = state.generation;
                    offset = 0;
                    // Compatibility with the preliminary raw transport only;
                    // this reset is not written to any transcript.
                    return Some((Ok(vec![0x1b, b'c']), (changes, shutdown, offset, generation, false)));
                }
                if let Some(error) = state.error {
                    return Some((Err(io::Error::other(error)), (changes, shutdown, offset, generation, true)));
                }
                let result = if offset < state.committed {
                    async {
                        let path = state.path.as_ref().ok_or_else(|| io::Error::other("missing session path"))?;
                        let mut file = tokio::fs::File::open(path).await?;
                        file.seek(SeekFrom::Start(offset)).await?;
                        let mut chunk = vec![0u8; (state.committed - offset).min(32768) as usize];
                        file.read_exact(&mut chunk).await?;
                        Ok(Some(chunk))
                    }.await
                } else if let Some(capture) = state.capture {
                    match capture.read(offset) {
                        ReadWindow::Data(bytes, skip) => Ok(Some(bytes[skip..].to_vec())),
                        ReadWindow::Gap => {
                            // A recorder commit may have advanced since the snapshot.
                            if changes.borrow().committed > offset { continue; }
                            Err(io::Error::other("Terminal output gap; reconnect to restore retained prefix"))
                        }
                        ReadWindow::Pending | ReadWindow::End => Ok(None),
                    }
                } else { Ok(None) };
                if changes.borrow().generation != generation { continue; }
                match result {
                    Ok(Some(chunk)) => {
                        offset += chunk.len() as u64;
                        return Some((Ok(chunk), (changes, shutdown, offset, generation, false)));
                    }
                    Err(e) => return Some((Err(e), (changes, shutdown, offset, generation, true))),
                    Ok(None) => {}
                }
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return None; },
                    _ = shutdown.changed() => return None,
                }
            }
        });
    ([(header::CONTENT_TYPE, "application/octet-stream")], axum::body::Body::from_stream(stream)).into_response()
}

// Stream exactly the committed prefix of the current immutable session file.
async fn console_download(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Response {
    use tokio::io::AsyncReadExt;
    let session = {
        let Ok(guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let Some(state) = guard.as_ref() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
        let Some(entry) = state.entries.iter().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
        let session = entry.terminal().borrow().clone();
        session
    };
    let Some(path) = session.path else { return StatusCode::NO_CONTENT.into_response(); };
    let len = session.committed;
    if len == 0 { return StatusCode::NO_CONTENT.into_response(); }
    let file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let stream = futures_util::stream::unfold(Some(file.take(len)), |file| async move {
        let mut file = file?;
        let mut buf = vec![0u8; 32768];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => { buf.truncate(n); Some((Ok(buf), Some(file))) },
            Err(e) => Some((Err(e), None)),
        }
    });
    let disposition = format!("attachment; filename=\"terminal-{id}.vt\"");
    ([(header::CONTENT_TYPE, "application/octet-stream".to_owned()), (header::CONTENT_DISPOSITION, disposition), (header::CONTENT_LENGTH, len.to_string())], axum::body::Body::from_stream(stream)).into_response()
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
        "folder" => crate::picker::Kind::Folder,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    // No manager lock is held during the native modal interaction.
    match picker.pick(kind).await {
        Ok(path) => Json(Selection { path }).into_response(),
        Err(crate::picker::Error::Busy) => (StatusCode::CONFLICT, "A native picker is already open.").into_response(),
        Err(crate::picker::Error::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(crate::picker::Error::Native(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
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

async fn quit(State(app): State<Shared>) -> Response {
    if app.mode.can_quit() {
        // Serialize the exit intent with API actions; no new work after it.
        let Ok(_guard) = app.state.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        app.shutdown.send_replace(true);
        (StatusCode::ACCEPTED, Json(true)).into_response()
    } else { (StatusCode::CONFLICT, "Stop the Windows service through Services.").into_response() }
}

pub async fn run(config_path: &Path, stop: tokio::sync::watch::Sender<bool>, shutdown: impl Future<Output = ()>, ready: impl FnOnce(&str) -> Result<()>, stopping: impl FnOnce() -> Result<()>, picker: Option<crate::picker::Client>, mode: Mode) -> Result<()> {
    let interactive = mode.can_quit();
    let mut quit_rx = stop.subscribe();
    let (config, first) = match std::fs::metadata(config_path) {
        Ok(_) => (Config::load(config_path)?, false),
        Err(e) if interactive && e.kind() == std::io::ErrorKind::NotFound => (Config::initial()?, true),
        Err(e) => return Err(e).context("read configuration"),
    };
    let logs = config_path.parent().context("configuration directory")?.join("logs");
    let history = crate::history::History::open(logs.join("terminal-history"), 256);
    if !interactive {
        config.validate_service_port()?;
        for entry in &config.process { crate::service_security::workload(entry)?; }
    }
    let requested_port = if mode.separate() { 0 } else { config.port };
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", requested_port)).await {
        Ok(listener) => listener,
        // Windows exclusive/reserved port conflicts may appear as WSAEACCES.
        // Only a desktop preference can fall back; never rewrite it on disk.
        Err(e) if interactive && config.port != 0 && (e.kind() == std::io::ErrorKind::AddrInUse || e.raw_os_error() == Some(10013)) => {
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
    let host = format!("127.0.0.1:{active_port}");
    // The automatic browser credential expires with this monitor instance.
    let session_token = crate::config::random_token()?;
    let url = format!("http://{host}/#{session_token}");
    let entries = config.process.iter().cloned().map(|p| {
        if mode.separate() { Entry::new_idle(p, history.clone()) }
        else { Entry::new(p, history.clone()).for_service(mode == Mode::Service) }
    }).collect();
    if mode.separate() { tracing::info!("Separate desktop session: automatic workload startup suppressed"); }
    let app = Arc::new(App {
        token: config.token.clone(),
        session_token,
        active_port,
        host,
        localhost: format!("localhost:{active_port}"),
        state: Mutex::new(Some(SettingsState { config, revision: 0, instance: crate::config::random_token()?, entries })),
        config_path: config_path.to_owned(),
        history,
        shutdown: stop.clone(),
        mode,
        picker,
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(js))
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
        .route("/api/picker/{kind}", post(choose_path))
        .route("/api/service", get(service_view))
        .route("/api/service/{action}", post(service_action))
        .route("/api/startup", get(get_startup).put(set_startup))
        .route("/api/quit", post(quit))
        .route("/api/processes/{id}/{action}", post(action))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app.clone());
    // Serve on the existing runtime before publishing readiness or launching
    // the browser. Confirm an actual authenticated HTTP exchange over TCP.
    let mut server = tokio::spawn(async move { axum::serve(listener, router).await });
    if let Err(error) = confirm_ready(&app).await.and_then(|_| {
        anyhow::ensure!(!*stop.borrow(), "shutdown requested during startup");
        ready(&url)
    }) {
        server.abort();
        let _ = server.await;
        return Err(error);
    }
    tracing::info!(host = %app.host, "dashboard ready");
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(shutdown);
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            _ = async { if !*quit_rx.borrow() { let _ = quit_rx.changed().await; } } => break Ok(()),
            result = &mut server => break result.context("HTTP task").and_then(|r| r.context("HTTP server")),
            _ = interval.tick() => {
                let mut guard = match app.state.lock() {
                    Ok(guard) => guard,
                    Err(_) => break Err(anyhow::anyhow!("manager lock poisoned")),
                };
                if let Some(state) = guard.as_mut() {
                    if !*stop.borrow() { for e in state.entries.iter_mut() { e.tick(); } }
                }
            }
        }
    };
    // Close the action gate before removing state or terminating owned jobs.
    stop.send_replace(true);
    server.abort();
    // Existing accepted connections may finish, but the action gate stays closed.
    let mut entries = app.state.lock().unwrap_or_else(|e| e.into_inner()).take().map(|s| s.entries).unwrap_or_default();
    tracing::info!("monitor stopping");
    let status_result = stopping();
    let cleanup = shutdown_entries(&mut entries).await;
    // Kill-on-close remains the fallback if a job cannot be verified in time.
    drop(entries);
    result.and(status_result).and(cleanup)
}

async fn confirm_ready(app: &App) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", app.active_port)).await?;
        let request = format!("GET /api/settings HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            app.host, app.session_token);
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        (&mut stream).take(4096).read_to_end(&mut response).await?;
        anyhow::ensure!(response.starts_with(b"HTTP/1.1 200 "), "dashboard readiness authentication failed");
        Ok::<(), anyhow::Error>(())
    }).await.context("dashboard readiness timed out")??;
    Ok(())
}

async fn shutdown_entries(entries: &mut [Entry]) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    // Issue stop to all entries first, never wait on one before signaling the others.
    for e in entries.iter_mut() { let _ = e.action("stop"); }
    loop {
        for e in entries.iter_mut() {
            if e.has_job() {
                e.observe();
                // If termination failed, retry; observing never starts a process.
                if e.has_job() { let _ = e.action("stop"); }
            }
        }
        if entries.iter().all(|e| !e.has_job()) { return Ok(()); }
        if tokio::time::Instant::now() >= deadline {
            let ids = entries.iter().filter(|e| e.has_job()).map(Entry::id).collect::<Vec<_>>().join(", ");
            anyhow::bail!("shutdown timed out waiting for: {ids}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_tokens() {
        assert!(same_token(b"abc", b"abc"));
        assert!(!same_token(b"abc", b"abd"));
        assert!(!same_token(b"abc", b"abcd"));
    }
}
