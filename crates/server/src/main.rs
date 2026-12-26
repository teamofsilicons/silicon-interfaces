use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, rand_core::RngCore},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use silicon_accounts_client::{AccountsClient, VerifyOptions, verify_access_token};
use silicon_interfaces_client::endpoints;
use silicon_interfaces_core::*;
use silicon_publishing_policy::{Permission, ResourceKind, ResourcePolicy};
use sqlx::{PgPool, Row};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;
mod collaborators;
mod links;
#[cfg(test)]
mod links_tests;
mod rate_limit;
mod recovery;
mod registry;
#[cfg(test)]
mod signin_tests;
#[cfg(test)]
mod tests;
mod uploads;
#[derive(Clone)]
struct App {
    db: PgPool,
    accounts: AccountsClient,
    /// Who signs session tokens, as Accounts itself says. A name, not an address to call.
    issuer: Arc<tokio::sync::OnceCell<String>>,
    http: reqwest::Client,
    config: Arc<Config>,
    cipher: Arc<Aes256Gcm>,
}
struct Config {
    organizations_url: Option<String>,
    /// The Accounts backend.
    accounts_url: String,
    internal_token: String,
    cells_link_token: Option<String>,
    public_url: String,
    data_dir: std::path::PathBuf,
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
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::new(
            503,
            "storage_unavailable",
            "File storage could not finish this operation.",
        )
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
    let jwks = app.accounts.jwks().await.map_err(sdk_error)?;
    let issuer = app
        .issuer
        .get_or_try_init(async || {
            let discovery = app.accounts.oidc_discovery().await.map_err(sdk_error)?;
            Ok::<_, Error>(discovery.issuer)
        })
        .await?;
    let mut options = VerifyOptions::for_app("silicon-interfaces").with_issuer(issuer);
    options.audiences.push("developer".into());
    let claims = verify_access_token(&jwks, token, &options).map_err(|_| {
        Error::new(
            401,
            "invalid_token",
            "This interface management session is invalid or expired.",
        )
    })?;
    if claims.aud != ["developer"] && claims.aud != ["silicon-interfaces"] {
        return Err(Error::new(
            401,
            "token_wrong_audience",
            "Use a Developer or Interfaces session.",
        ));
    }
    let info = app
        .accounts
        .as_app("silicon-interfaces", "")
        .userinfo(token)
        .await
        .map_err(sdk_error)?;
    let a = info.account;
    if a.uuid != claims.sub {
        return Err(Error::new(
            401,
            "invalid_token",
            "Account identity did not match the session.",
        ));
    }
    let (publishing, publishing_error) = match &app.config.organizations_url {
        Some(base) => match silicon_publishing_policy::fetch(
            base,
            if claims.aud == ["developer"] {
                "developer"
            } else {
                "silicon-interfaces"
            },
            token,
            &a.uuid,
        )
        .await
        {
            Ok(context) => (context, None),
            Err(message) => (Default::default(), Some(message)),
        },
        None => (
            Default::default(),
            Some("Organizations is not configured.".into()),
        ),
    };
    Ok(Account {
        publishing,
        publishing_error,
        app_audience: if claims.aud == ["developer"] {
            "developer"
        } else {
            "silicon-interfaces"
        }
        .into(),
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
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let database = std::env::var("INTERFACES_DATABASE_URL")?;
    let accounts_url = endpoints::ACCOUNTS
        .address(None, None)
        .map_err(anyhow::Error::msg)?;
    let secret = std::env::var("INTERFACES_SEAL_KEY")?;
    anyhow::ensure!(
        secret.len() >= 32,
        "INTERFACES_SEAL_KEY must contain at least 32 characters"
    );
    // A server that was not told its own address is a local one.
    let public_url = endpoints::INTERFACES
        .address(None, Some("http://localhost:8670"))
        .map_err(anyhow::Error::msg)?;
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(10)
        .connect(&database)
        .await?;
    sqlx::migrate!("../../migrations").run(&db).await?;
    let upload_quota_bytes: i64 = std::env::var("INTERFACES_UPLOAD_QUOTA_BYTES")
        .unwrap_or_else(|_| (10_i64 * 1024 * 1024 * 1024).to_string())
        .parse()?;
    let upload_concurrency: i64 = std::env::var("INTERFACES_UPLOAD_CONCURRENCY")
        .unwrap_or_else(|_| "4".into())
        .parse()?;
    let upload_timeout_secs: u64 = std::env::var("INTERFACES_UPLOAD_TIMEOUT_SECONDS")
        .unwrap_or_else(|_| "900".into())
        .parse()?;
    anyhow::ensure!(
        upload_quota_bytes >= 512 * 1024 * 1024
            && (1..=64).contains(&upload_concurrency)
            && (30..=3600).contains(&upload_timeout_secs),
        "Invalid upload limits"
    );
    let config = Config {
        organizations_url: Some(
            endpoints::ORGANIZATIONS
                .address(None, None)
                .map_err(anyhow::Error::msg)?,
        ),
        accounts_url: accounts_url.clone(),
        internal_token: std::env::var("ACCOUNTS_INTERNAL_TOKEN")?,
        cells_link_token: std::env::var("INTERFACES_CELLS_LINK_TOKEN")
            .ok()
            .filter(|s| s.len() >= 32),
        public_url,
        data_dir: std::env::var("INTERFACES_DATA_DIR")
            .unwrap_or_else(|_| ".dev/data".into())
            .into(),
        allow_local_urls: std::env::var("INTERFACES_ALLOW_LOCAL_URLS").is_ok_and(|v| v == "true"),
        upload_quota_bytes,
        upload_concurrency,
        upload_timeout: std::time::Duration::from_secs(upload_timeout_secs),
    };
    tokio::fs::create_dir_all(&config.data_dir).await?;
    let app = App {
        db,
        accounts: AccountsClient::new(&accounts_url)?,
        issuer: Default::default(),
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()?,
        cipher: Arc::new(Aes256Gcm::new(&Sha256::digest(secret).into())),
        config: Arc::new(config),
    };
    tokio::spawn(recovery::run(app.clone()));
    tokio::spawn(uploads::sweep_loop(app.clone()));
    let developer_proxy_ip = std::env::var("INTERFACES_DEVELOPER_PROXY_IP")
        .ok()
        .map(|value| value.parse::<std::net::IpAddr>())
        .transpose()?;
    let site_token = std::env::var("INTERFACES_SITE_TOKEN")
        .ok()
        .filter(|s| s.len() >= 32);
    let limiter = rate_limit::Limiter::new(developer_proxy_ip, site_token);
    let routes = Router::new()
        .route("/health/ready", get(health))
        .merge(registry::routes())
        .merge(collaborators::routes())
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .merge(uploads::routes())
        .layer(axum::middleware::from_fn_with_state(
            limiter,
            rate_limit::enforce,
        ))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(app);
    let bind = std::env::var("INTERFACES_BIND").unwrap_or_else(|_| "127.0.0.1:8670".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(%bind,"Interfaces ready");
    axum::serve(
        listener,
        routes.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

async fn health(State(app): State<App>) -> Result<Json<Value>> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok(Json(json!({"status":"ok","service":"silicon-interfaces"})))
}
