use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, rand_core::RngCore},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use silicon_accounts_client::AccountsClient;
use silicon_interfaces_client::endpoints;
use silicon_interfaces_core::*;
use silicon_publishing_policy::{Permission, ResourceKind, ResourcePolicy};
use sqlx::{PgPool, Row};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use uuid::Uuid;
mod collaborators;
mod files;
mod health;
#[cfg(test)]
mod health_tests;
mod keys;
mod links;
#[cfg(test)]
mod links_tests;
#[cfg(test)]
mod lists_tests;
mod move_data;
#[cfg(test)]
mod move_data_tests;
mod rate_limit;
mod recovery;
mod registry;
#[cfg(test)]
mod rights_tests;
#[cfg(test)]
mod signin_tests;
#[cfg(test)]
mod tests;
mod uploads;
#[cfg(test)]
mod uploads_tests;
#[derive(Clone)]
struct App {
    db: PgPool,
    accounts: AccountsClient,
    keys: Arc<keys::Keys>,
    http: reqwest::Client,
    config: Arc<Config>,
    cipher: Arc<Aes256Gcm>,
    files: files::Files,
    /// The uploads this server receives at the moment, to free their slots when it stops.
    uploading: Arc<Mutex<HashSet<Uuid>>>,
    health: Arc<health::Health>,
    /// Wakes `recovery` when a receipt waits for its acknowledgement.
    receipt_saved: Arc<tokio::sync::Notify>,
}
struct Config {
    organizations_url: Option<String>,
    /// The Accounts backend.
    accounts_url: String,
    internal_token: String,
    cells_link_token: Option<String>,
    public_url: String,
    allow_local_urls: bool,
    upload_quota_bytes: i64,
    upload_concurrency: i64,
    upload_timeout: std::time::Duration,
}
#[derive(Debug)]
struct Error {
    status: StatusCode,
    code: String,
    message: String,
}
type Result<T> = std::result::Result<T, Error>;
impl Error {
    fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            code: code.into(),
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new(422, "invalid_input", message)
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, "conflict", message)
    }
    fn forbidden() -> Self {
        Self::new(
            403,
            "not_a_creator",
            "Only an accepted creator can manage this interface.",
        )
    }
    fn missing() -> Self {
        Self::new(404, "not_found", "The interface or resource was not found.")
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({"error":{"code":self.code,"message":self.message}})),
        )
            .into_response()
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if e.as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            return Self::conflict("This identifier or request already exists. Refresh and retry.");
        }
        tracing::error!(error=%e,"database error");
        Self::new(
            503,
            "database_unavailable",
            "The registry could not save this operation. Retry with the same Idempotency-Key.",
        )
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::invalid(e.to_string())
    }
}
fn sdk_error(e: silicon_accounts_client::Error) -> Error {
    if let silicon_accounts_client::Error::Api(e) = e {
        return Error::new(e.status, &e.code, e.message);
    }
    Error::new(
        503,
        "accounts_unavailable",
        "Accounts did not complete the request. Retry later.",
    )
}
fn field<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::invalid(format!("{key} is required.")))
}
fn request_key(headers: &HeaderMap) -> Result<String> {
    headers
        .get("Idempotency-Key")
        .and_then(|h| h.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .map(str::to_owned)
        .ok_or_else(|| Error::invalid("Supply an Idempotency-Key of 1–200 characters."))
}
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("Authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}
async fn actor(app: &App, headers: &HeaderMap) -> Result<Account> {
    let token = bearer(headers)
        .ok_or_else(|| Error::new(401, "unauthenticated", "Sign in to manage interfaces."))?;
    let claims = app.keys.claims(&app.accounts, token).await?;
    let audience = if claims.aud == ["developer"] {
        "developer"
    } else {
        "silicon-interfaces"
    };
    if claims.aud != [audience] {
        return Err(Error::new(
            401,
            "token_wrong_audience",
            "Use a Developer or Interfaces session.",
        ));
    }
    // Both are asked on every request, so that lost access counts at once. They are asked at the
    // same time, because neither needs the other's answer.
    let accounts = app.accounts.as_app("silicon-interfaces", "");
    let account = async { accounts.userinfo(token).await.map_err(sdk_error) };
    let publishing = async {
        let Some(base) = &app.config.organizations_url else {
            return Ok(Err("Organizations is not configured.".into()));
        };
        Ok::<_, Error>(silicon_publishing_policy::fetch(base, audience, token, &claims.sub).await)
    };
    let (info, publishing) = tokio::try_join!(account, publishing)?;
    let a = info.account;
    if a.uuid != claims.sub {
        return Err(Error::new(
            401,
            "invalid_token",
            "Account identity did not match the session.",
        ));
    }
    let (publishing, publishing_error) = match publishing {
        Ok(context) => (context, None),
        Err(message) => (Default::default(), Some(message)),
    };
    Ok(Account {
        publishing,
        publishing_error,
        app_audience: audience.into(),
        uuid: a.uuid,
        id: a.id,
        display_name: a.display_name,
        pfp_url: (!a.pfp_url.is_empty()).then_some(a.pfp_url),
    })
}
async fn internal(
    app: &App,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    key: Option<&str>,
) -> Result<Value> {
    let mut r = app
        .http
        .request(
            method,
            format!(
                "{}/v1/internal/interfaces{}",
                app.config.accounts_url.trim_end_matches('/'),
                path
            ),
        )
        .bearer_auth(&app.config.internal_token);
    if let Some(b) = body {
        r = r.json(b);
    }
    if let Some(k) = key {
        r = r.header("Idempotency-Key", k);
    }
    let response=r.send().await.map_err(|_|Error::new(503,"accounts_unavailable","Accounts is temporarily unavailable. Retry this operation with the same Idempotency-Key."))?;
    let status = response.status();
    let body: Value = response.json().await.map_err(|_| {
        Error::new(
            502,
            "accounts_invalid_response",
            "Accounts returned an invalid response.",
        )
    })?;
    if !status.is_success() {
        return Err(Error::new(
            status.as_u16(),
            body["error"]["code"].as_str().unwrap_or("accounts_error"),
            body["error"]["message"]
                .as_str()
                .unwrap_or("Accounts refused this operation."),
        ));
    }
    Ok(body)
}
impl App {
    fn seal(&self, v: &Value) -> Result<String> {
        let mut n = [0u8; 12];
        aes_gcm::aead::OsRng.fill_bytes(&mut n);
        let data = serde_json::to_vec(v)?;
        let sealed = self
            .cipher
            .encrypt((&n).into(), data.as_ref())
            .map_err(|_| Error::new(500, "seal_failed", "Could not protect the response."))?;
        let mut output = n.to_vec();
        output.extend(sealed);
        Ok(URL_SAFE_NO_PAD.encode(output))
    }
    fn unseal(&self, v: &str) -> Result<Value> {
        let bytes = URL_SAFE_NO_PAD
            .decode(v)
            .map_err(|_| Error::new(500, "invalid_saved_response", "Saved response is invalid."))?;
        if bytes.len() < 13 {
            return Err(Error::new(
                500,
                "invalid_saved_response",
                "Saved response is invalid.",
            ));
        }
        let clear = self
            .cipher
            .decrypt((&bytes[..12]).into(), &bytes[12..])
            .map_err(|_| {
                Error::new(
                    500,
                    "invalid_saved_response",
                    "Saved response cannot be opened.",
                )
            })?;
        Ok(serde_json::from_slice(&clear)?)
    }
}
async fn load(app: &App, id: &str) -> Result<Interface> {
    let state: Value = sqlx::query_scalar("SELECT state FROM interfaces WHERE interface_id=$1")
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(Error::missing)?;
    app.config.interface(state)
}
async fn owned(app: &App, id: &str, a: &Account) -> Result<Interface> {
    let i = load(app, id).await?;
    if i.organization_id.is_some()
        && let Some(error) = &a.publishing_error
    {
        return Err(Error::new(503, "organizations_unavailable", error));
    }
    if !i.permits(a, Permission::Read) {
        return Err(Error::forbidden());
    }
    Ok(i)
}
/// The database changes in this program. `migrate` applies them; `serve` needs all of them.
static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// A setting from the environment. An empty one counts as missing.
fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}
fn required(name: &str) -> anyhow::Result<String> {
    setting(name).ok_or_else(|| anyhow::anyhow!("The setting {name} is missing"))
}
fn number<T: std::str::FromStr>(name: &str, default: T) -> anyhow::Result<T> {
    match setting(name) {
        None => Ok(default),
        Some(value) => value
            .parse()
            .map_err(|_| anyhow::anyhow!("The setting {name} must be a number")),
    }
}

fn database(options: sqlx::postgres::PgPoolOptions) -> anyhow::Result<PgPool> {
    Ok(options.connect_lazy(&required("INTERFACES_DATABASE_URL")?)?)
}
async fn file_storage() -> anyhow::Result<files::Files> {
    let bucket = required("INTERFACES_UPLOADS_BUCKET")?;
    Ok(files::Files::connect(bucket, setting("INTERFACES_S3_URL")).await)
}

fn main() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let command = async {
        match arguments.first().map(String::as_str) {
            None | Some("serve") => serve().await,
            Some("migrate") => migrate().await,
            Some("move-data") => move_data::command(&arguments[1..]).await,
            Some(_) => Err(anyhow::anyhow!(
                "Unknown command. Use serve, migrate or move-data"
            )),
        }
    };
    if let Err(error) = threads().and_then(|threads| threads.block_on(command)) {
        tracing::error!("{error:#}");
        std::process::exit(1);
    }
}

/// Not one thread for each processor: a pod sees all of its machine and may use only a small part.
fn threads() -> anyhow::Result<tokio::runtime::Runtime> {
    let threads = number("INTERFACES_THREADS", 2_usize)?;
    anyhow::ensure!(
        (1..=64).contains(&threads),
        "INTERFACES_THREADS must be 1 to 64"
    );
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()?)
}

/// Applies the database changes that are missing. Two at once are safe: the second one waits. A
/// change that only a newer program knows is no error, so that an older one can be put back.
async fn migrate() -> anyhow::Result<()> {
    let db = database(sqlx::postgres::PgPoolOptions::new().max_connections(1))?;
    migrate_database(&db).await?;
    tracing::info!("The database is up to date");
    Ok(())
}
async fn migrate_database(db: &PgPool) -> anyhow::Result<()> {
    let mut migrations =
        sqlx::migrate::Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
    migrations.set_ignore_missing(true);
    Ok(migrations.run(db).await?)
}
/// Whether the database has every change that this program needs.
async fn database_is_current(db: &PgPool) -> std::result::Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(db)
        .await?;
    if !exists {
        return Ok(false);
    }
    let needed: Vec<i64> = MIGRATIONS.iter().map(|m| m.version).collect();
    let done: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM _sqlx_migrations WHERE success AND version=ANY($1)",
    )
    .bind(&needed)
    .fetch_one(db)
    .await?;
    Ok(done == needed.len() as i64)
}

async fn serve() -> anyhow::Result<()> {
    let accounts_url = endpoints::ACCOUNTS
        .address(None, None)
        .map_err(anyhow::Error::msg)?;
    let secret = required("INTERFACES_SEAL_KEY")?;
    anyhow::ensure!(
        secret.len() >= 32,
        "INTERFACES_SEAL_KEY must contain at least 32 characters"
    );
    let allow_local_urls = setting("INTERFACES_ALLOW_LOCAL_URLS").is_some_and(|v| v == "true");
    // Every link to a file starts with this, so a wrong one breaks them for everybody.
    anyhow::ensure!(
        allow_local_urls || setting(endpoints::INTERFACES.env).is_some(),
        "The setting {} is missing: the public address of this server",
        endpoints::INTERFACES.env
    );
    let public_url = endpoints::INTERFACES
        .address(None, Some("http://localhost:8080"))
        .map_err(anyhow::Error::msg)?;
    let upload_quota_bytes = number("INTERFACES_UPLOAD_QUOTA_BYTES", 10_i64 * 1024 * 1024 * 1024)?;
    let upload_concurrency = number("INTERFACES_UPLOAD_CONCURRENCY", 4_i64)?;
    let upload_timeout_secs = number("INTERFACES_UPLOAD_TIMEOUT_SECONDS", 900_u64)?;
    let connections = number("INTERFACES_DATABASE_CONNECTIONS", 5_u32)?;
    anyhow::ensure!(
        upload_quota_bytes >= 512 * 1024 * 1024
            && (1..=64).contains(&upload_concurrency)
            && (30..=3600).contains(&upload_timeout_secs),
        "Invalid upload limits"
    );
    anyhow::ensure!(
        (2..=50).contains(&connections),
        "INTERFACES_DATABASE_CONNECTIONS must be 2 to 50"
    );
    let config = Config {
        organizations_url: Some(
            endpoints::ORGANIZATIONS
                .address(None, None)
                .map_err(anyhow::Error::msg)?,
        ),
        accounts_url: accounts_url.clone(),
        internal_token: required("ACCOUNTS_INTERNAL_TOKEN")?,
        cells_link_token: setting("INTERFACES_CELLS_LINK_TOKEN").filter(|s| s.len() >= 32),
        public_url,
        allow_local_urls,
        upload_quota_bytes,
        upload_concurrency,
        upload_timeout: std::time::Duration::from_secs(upload_timeout_secs),
    };
    let options = sqlx::postgres::PgPoolOptions::new()
        .max_connections(connections)
        .acquire_timeout(std::time::Duration::from_secs(10))
        // Whatever happens to this server, the database soon gives its locks to the others.
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::raw_sql(
                    "SET statement_timeout='30s'; SET idle_in_transaction_session_timeout='30s'",
                )
                .execute(connection)
                .await?;
                Ok(())
            })
        });
    let db = database(options)?;
    let app = App {
        db,
        accounts: AccountsClient::new(&accounts_url)?,
        keys: Default::default(),
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()?,
        cipher: Arc::new(Aes256Gcm::new(&Sha256::digest(secret).into())),
        files: file_storage().await?,
        uploading: Default::default(),
        health: Default::default(),
        receipt_saved: Default::default(),
        config: Arc::new(config),
    };
    let developer_proxy_ip = setting("INTERFACES_DEVELOPER_PROXY_IP")
        .map(|value| value.parse::<std::net::IpAddr>())
        .transpose()?;
    let site_token = setting("INTERFACES_SITE_TOKEN").filter(|s| s.len() >= 32);
    let trusted_proxies =
        rate_limit::networks(&setting("TRUSTED_PROXY_NETWORKS").unwrap_or_default())?;
    let limiter = rate_limit::Limiter::new(
        app.db.clone(),
        trusted_proxies,
        developer_proxy_ip,
        site_token,
    );
    let signal = health::signal()?;
    tokio::spawn(recovery::run(app.clone()));
    tokio::spawn(uploads::sweep_loop(app.clone()));
    let bind = setting("INTERFACES_BIND").unwrap_or_else(|| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(%bind,"Interfaces listens");
    let server = axum::serve(
        listener,
        routes(app.clone(), limiter).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    );
    let stop = {
        let health = app.health.clone();
        async move {
            signal.await;
            tracing::info!("Stopping");
            health.stop();
            tokio::time::sleep(health::LEAVE).await;
        }
    };
    let too_late = async {
        app.health.stopped().await;
        tokio::time::sleep(health::FINISH).await;
    };
    tokio::select! {
        served = server.with_graceful_shutdown(stop).into_future() => served?,
        () = too_late => tracing::warn!("Requests that still ran were cut off"),
    }
    uploads::free_all(&app).await;
    tracing::info!("Stopped");
    Ok(())
}

fn routes(app: App, limiter: Arc<rate_limit::Limiter>) -> Router {
    registry::routes()
        .merge(collaborators::routes())
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .merge(uploads::routes())
        .layer(from_fn_with_state(app.clone(), health::gate))
        .route("/health/ready", get(health))
        .layer(from_fn_with_state(limiter, rate_limit::enforce))
        .layer(
            // The route and never the address itself, which can name a private interface.
            TraceLayer::new_for_http()
                .make_span_with(|request: &Request| {
                    let route = request.extensions().get::<MatchedPath>();
                    let route = route.map_or("none", |route| route.as_str());
                    tracing::info_span!("request", method = %request.method(), route)
                })
                .on_response(DefaultOnResponse::new().level(tracing::Level::INFO)),
        )
        // The questions of the platform are neither counted nor logged.
        .merge(health::routes())
        .layer(axum::middleware::from_fn(health::count_requests))
        .layer(from_fn_with_state(app.clone(), health::say_goodbye))
        .with_state(app)
}

async fn health(State(app): State<App>) -> Result<Json<Value>> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok(Json(json!({"status":"ok","service":"silicon-interfaces"})))
}
