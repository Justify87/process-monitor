use crate::{config::Config, manager::Entry};
use anyhow::{Context, Result};
use axum::{
    Router, Json,
    extract::{Path as RoutePath, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use std::{future::Future, path::Path, sync::{Arc, Mutex}, time::Duration};

struct App {
    token: String,
    host: String,
    localhost: String,
    entries: Mutex<Option<Vec<Entry>>>,
}
type Shared = Arc<App>;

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
            .is_some_and(|v| same_token(v.as_bytes(), app.token.as_bytes()))
    {
        (StatusCode::UNAUTHORIZED, "invalid or missing token").into_response()
    } else {
        next.run(req).await
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

async fn index() -> Html<&'static str> { Html(include_str!("../web/index.html")) }
async fn js() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/app.js")) }
async fn css() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/style.css")) }

async fn list(State(app): State<Shared>) -> Response {
    match app.entries.lock() {
        Ok(mut guard) => {
            let Some(entries) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
            for e in entries.iter_mut() { e.observe(); }
            Json(entries.iter().map(Entry::snapshot).collect::<Vec<_>>()).into_response()
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "manager unavailable").into_response(),
    }
}

async fn action(State(app): State<Shared>, RoutePath((id, action)): RoutePath<(String, String)>) -> Response {
    let Ok(mut guard) = app.entries.lock() else { return (StatusCode::INTERNAL_SERVER_ERROR, "manager unavailable").into_response(); };
    let Some(entries) = guard.as_mut() else { return StatusCode::SERVICE_UNAVAILABLE.into_response(); };
    let Some(e) = entries.iter_mut().find(|e| e.id() == id) else { return StatusCode::NOT_FOUND.into_response(); };
    if let Err(message) = e.action(&action) {
        return (StatusCode::CONFLICT, message).into_response();
    }
    Json(e.snapshot()).into_response()
}

pub async fn run(config_path: &Path, shutdown: impl Future<Output = ()>, ready: impl FnOnce() -> Result<()>, stopping: impl FnOnce() -> Result<()>) -> Result<()> {
    let config = Config::load(config_path)?;
    let logs = config_path.parent().context("configuration directory")?.join("logs");
    std::fs::create_dir_all(&logs).context("create logs directory")?;
    let host = format!("127.0.0.1:{}", config.port);
    let listener = tokio::net::TcpListener::bind(&host).await.context("bind loopback listener")?;
    let app = Arc::new(App {
        token: config.token,
        host,
        localhost: format!("localhost:{}", config.port),
        entries: Mutex::new(Some(config.process.into_iter().map(|p| Entry::new(p, &logs)).collect())),
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(js))
        .route("/style.css", get(css))
        .route("/api/processes", get(list))
        .route("/api/processes/{id}/{action}", post(action))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app.clone());
    ready()?;
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let server = async { axum::serve(listener, router).await };
    tokio::pin!(server);
    tokio::pin!(shutdown);
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            result = &mut server => break result.context("HTTP server"),
            _ = interval.tick() => {
                let mut guard = match app.entries.lock() {
                    Ok(guard) => guard,
                    Err(_) => break Err(anyhow::anyhow!("manager lock poisoned")),
                };
                if let Some(entries) = guard.as_mut() {
                    for e in entries.iter_mut() { e.tick(); }
                }
            }
        }
    };
    // Close the action gate atomically, then move ownership out of the mutex.
    // The accept loop is no longer polled; existing requests see 503.
    let mut entries = app.entries.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let status_result = stopping();
    let cleanup = shutdown_entries(&mut entries).await;
    // Kill-on-close remains the fallback if a job cannot be verified in time.
    drop(entries);
    result.and(status_result).and(cleanup)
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
