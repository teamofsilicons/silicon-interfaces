//! Whether this server runs, whether it can work, and how it stops.
use super::*;
use axum::{http::header::CONNECTION, middleware::Next};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tokio::{
    signal::unix::{self as signal, SignalKind},
    sync::watch,
};

/// After the signal to stop, new requests are still answered for a moment, until everybody has
/// heard from `/readyz` that they should go elsewhere.
pub const LEAVE: Duration = Duration::from_secs(3);
/// So long after the signal, requests that still run are cut off.
pub const FINISH: Duration = Duration::from_secs(25);

#[derive(Default)]
pub struct Health {
    stopping: watch::Sender<bool>,
    current: AtomicBool,
    /// What the database said last, and when.
    last: tokio::sync::Mutex<Option<(Instant, &'static str)>>,
}
impl Health {
    /// Whether the database has everything this program needs. It never loses that again, so after
    /// the first yes nobody has to ask.
    async fn database_is_current(&self, db: &PgPool) -> bool {
        if !self.current.load(Ordering::Relaxed)
            && matches!(database_is_current(db).await, Ok(true))
        {
            self.current.store(true, Ordering::Relaxed);
        }
        self.current.load(Ordering::Relaxed)
    }
    /// How the database is. Anybody may ask, as often as they like, so it is asked at most once a
    /// second. Everybody who asks meanwhile waits for the same answer.
    pub async fn database(&self, db: &PgPool) -> &'static str {
        let mut last = self.last.lock().await;
        if let Some((when, status)) = *last
            && when.elapsed() < Duration::from_secs(1)
        {
            return status;
        }
        let answer = tokio::time::timeout(Duration::from_secs(3), database_is_current(db)).await;
        let status = match answer {
            Ok(Ok(true)) => "ok",
            Ok(Ok(false)) => "database_needs_migrate",
            _ => "database_unavailable",
        };
        *last = Some((Instant::now(), status));
        status
    }
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }
    pub fn stopping(&self) -> bool {
        *self.stopping.borrow()
    }
    pub async fn stopped(&self) {
        // This can only fail when the sender is gone, and the sender is right here.
        let _ = self
            .stopping
            .subscribe()
            .wait_for(|stopping| *stopping)
            .await;
    }
    /// Waits for the next round of timed work. False when the server stops: then no new work starts.
    pub async fn round(&self, db: &PgPool, next: impl Future<Output = ()>) -> bool {
        tokio::select! {
            () = self.stopped() => return false,
            () = next => {}
        }
        while !self.database_is_current(db).await {
            tokio::select! {
                () = self.stopped() => return false,
                () = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
        true
    }
}

pub fn routes() -> Router<App> {
    Router::new()
        // Asks nobody, so a slow neighbour never makes this server look dead.
        .route("/healthz", get(async || Json(json!({"status":"ok"}))))
        // The same answer for people and tools. No counts: it is public.
        .route("/health", get(async || Json(json!({"status":"ok"}))))
        .route("/readyz", get(ready))
}

/// Asks only the database. A server that stops says so at once.
async fn ready(State(app): State<App>) -> Response {
    let status = tokio::select! {
        biased;
        () = app.health.stopped() => "stopping",
        status = app.health.database(&app.db) => status,
    };
    let code = if status == "ok" { 200 } else { 503 };
    let code = StatusCode::from_u16(code).expect("a valid status");
    (code, Json(json!({"status":status}))).into_response()
}

/// Refuses all work while the database is older than this program.
pub async fn gate(State(app): State<App>, request: Request, next: Next) -> Response {
    if !app.health.database_is_current(&app.db).await {
        return Error::new(
            503,
            "not_ready",
            "Interfaces is not ready yet. Retry shortly.",
        )
        .into_response();
    }
    next.run(request).await
}

/// A server that stops asks its callers to connect again elsewhere.
pub async fn say_goodbye(State(app): State<App>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if app.health.stopping() {
        let close = axum::http::HeaderValue::from_static("close");
        response.headers_mut().insert(CONNECTION, close);
    }
    response
}

/// The signal to stop: SIGTERM, or Ctrl+C in a terminal.
pub fn signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut terminate = signal::signal(SignalKind::terminate())?;
    let mut interrupt = signal::signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}
