//! Whether this server runs, whether it can work, and how it stops.
use super::*;
use axum::{
    extract::{MatchedPath, Request},
    http::header::CONNECTION,
    middleware::Next,
};
use std::{
    collections::BTreeMap,
    fs,
    process::Command,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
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

static STARTED: OnceLock<Instant> = OnceLock::new();
static REQUESTS_TOTAL: AtomicU64 = AtomicU64::new(0);
static REQUESTS_BY_ENDPOINT: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();

pub(crate) async fn count_requests(request: Request, next: Next) -> axum::response::Response {
    STARTED.get_or_init(Instant::now);
    let endpoint = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| "<unmatched>".to_owned());
    if !matches!(
        endpoint.as_str(),
        "/health" | "/healthz" | "/readyz" | "/health/ready"
    ) {
        REQUESTS_TOTAL.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut by_endpoint) = REQUESTS_BY_ENDPOINT
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
        {
            *by_endpoint.entry(endpoint).or_default() += 1;
        }
    }
    next.run(request).await
}

pub(crate) async fn metrics() -> impl axum::response::IntoResponse {
    axum::Json(snapshot())
}

fn snapshot() -> serde_json::Value {
    let by_endpoint = REQUESTS_BY_ENDPOINT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map(|values| values.clone())
        .unwrap_or_default();
    let (memory_used, memory_total) = memory();
    let (storage_used, storage_total) = storage();
    serde_json::json!({
        "status": "ok", "service": "silicon-interfaces",
        "uptime_seconds": STARTED.get_or_init(Instant::now).elapsed().as_secs(),
        "memory": {"used_bytes": memory_used, "total_bytes": memory_total},
        "storage": {"used_bytes": storage_used, "total_bytes": storage_total},
        "requests_total": REQUESTS_TOTAL.load(Ordering::Relaxed),
        "requests_by_endpoint": by_endpoint,
        "process": {"pid": std::process::id()}
    })
}

fn memory() -> (Option<u64>, Option<u64>) {
    let used = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                line.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
                    .map(|kb| kb * 1024)
            })
        });
    let total = fs::read_to_string("/proc/meminfo").ok().and_then(|info| {
        info.lines().find_map(|line| {
            line.strip_prefix("MemTotal:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
                .map(|kb| kb * 1024)
        })
    });
    (used, total)
}

fn storage() -> (Option<u64>, Option<u64>) {
    let Ok(output) = Command::new("df").args(["-kP", "/"]).output() else {
        return (None, None);
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(line) = stdout.lines().nth(1) else {
        return (None, None);
    };
    let mut fields = line.split_whitespace();
    let total = fields
        .nth(1)
        .and_then(|value| value.parse::<u64>().ok())
        .map(|kb| kb * 1024);
    let used = fields
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .map(|kb| kb * 1024);
    (used, total)
}

#[cfg(test)]
mod metrics_tests {
    #[test]
    fn health_snapshot_has_stable_fields() {
        let value = super::snapshot();
        for key in [
            "status",
            "service",
            "uptime_seconds",
            "memory",
            "storage",
            "requests_total",
            "requests_by_endpoint",
            "process",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
    }
}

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
        .route("/health", get(metrics))
        .route("/healthz", get(async || Json(json!({"status":"ok"}))))
        .layer(axum::middleware::from_fn(count_requests))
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
