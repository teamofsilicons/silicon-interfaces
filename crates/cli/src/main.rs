//! The Silicon Interfaces CLI: discover published interfaces and, signed in through Silicon
//! Accounts, create and manage your own. Carbons and Silicons sign in the same way, with a
//! short-lived token for the `silicon-interfaces` app, which is a public client (no secret).
use anyhow::{Context, bail, ensure};
use clap::{Parser, Subcommand};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use silicon_accounts_client::{AccountsClient, TokenResponse};
use silicon_interfaces_client::{Client, Upload, encode, endpoints};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const APP_ID: &str = "silicon-interfaces";
const SIGN_IN: &str =
    "silicon-accounts login --app silicon-interfaces | silicon-interfaces login --token-stdin";

const ABOUT: &str = "\
Discover published Silicon Interfaces, and create and manage your own.

SIGN IN (Carbons and Silicons alike)
  silicon-accounts login --app silicon-interfaces | silicon-interfaces login --token-stdin
  silicon-interfaces whoami                  # account, eligibility, invitations addressed to you

DISCOVER
  silicon-interfaces search potato
  silicon-interfaces show potato

CREATE AND MANAGE
  silicon-interfaces available potato
  silicon-interfaces create potato --name Potato --app write --app ring
  silicon-interfaces update potato --body '{\"description\":\"Grow potatoes with Write and Ring.\"}'
  silicon-interfaces upload potato logo.png --category image
  silicon-interfaces readiness potato
  silicon-interfaces publish potato
  silicon-interfaces invite potato si:helper # co-creators: c:ID, si:ID or org:ID
  silicon-interfaces accept INVITE_ID

Commands that change an interface fill in its current revision. `silicon-interfaces request`
calls any route; its --help lists them all. Output is JSON. An API error is printed as
{\"error\":{\"code\",\"message\"}} and the command exits 1. The sign-in is saved in
HOME/.interfaces/session.json (owner-only) and renewed automatically.

YOUR OWN SERVERS
  silicon-interfaces config set accounts-backend-url https://backend.accounts.example.com
  silicon-interfaces config set interfaces-backend-url https://backend.interfaces.example.com
  silicon-interfaces config show

An address is taken from its flag (--accounts-backend-url), else the environment
(SILICON_ACCOUNTS_BACKEND_URL), else the saved setting, else the default. Each Accounts backend
has its own saved sign-in, and a token is only ever sent to the backends it was made for.";

const ROUTES: &str = "\
ROUTES (PATH may omit /v1/; ID is an interface_id; writes take a JSON --body)
  GET    /v1/me                              Your account, creation eligibility and pending invitations
  GET    /v1/interfaces?q=TEXT               Search published interfaces (&limit, &offset)
  GET    /v1/interfaces?mine=true            Interfaces you manage (&deleted=true: recoverable ones)
  GET    /v1/interfaces/availability/ID      Whether an interface_id is free
  POST   /v1/interfaces                      Create: {\"interface_id\",\"name\",\"app_ids\":[...],
                                             \"kind\"?: unverified|verified|trusted, \"logo_url\"?, \"organization_id\"?}
  GET    /v1/interfaces/ID                   One interface, with its management details for creators
  PATCH  /v1/interfaces/ID                   Update: {\"revision\":N, ...changed fields}
  DELETE /v1/interfaces/ID                   Delete (restorable for 30 days): {\"interface_id\":ID,\"revision\":N}
  POST   /v1/interfaces/ID/restore           {\"revision\":N}
  GET    /v1/interfaces/ID/readiness         What publishing still needs
  POST   /v1/interfaces/ID/publish           {\"revision\":N} (/unpublish likewise)
  POST   /v1/interfaces/ID/uploads?category=image|release   A file's raw bytes (use `upload`)
  GET    /v1/interfaces/ID/uploads           Its uploaded files
  POST   /v1/interfaces/ID/releases          {\"revision\":N,\"version\",\"notes\"?,\"assets\":[{\"platform\",\"upload_id\"}]}
  POST   /v1/interfaces/ID/rotate-secret     {\"revision\":N}; the new secret is shown once
  GET    /v1/interfaces/ID/history           Changes and who made them
  GET    /v1/interfaces/ID/requests          Verification and trust requests (POST to make one)
  GET    /v1/interfaces/ID/invites           Its creator invitations
  POST   /v1/interfaces/ID/invites           Invite a co-creator: {\"target\":\"c:ID\" | \"si:ID\" | \"org:ID\"}
  POST   /v1/invites/INVITE_ID/accept        Accept an invitation (/decline to refuse); whoami lists yours
  POST   /v1/interfaces/ID/leave             Stop being a creator: {\"revision\":N} (at least one must remain)
  PUT    /v1/interfaces/ID/organization-access   {\"revision\":N,\"access\":{...}}
  DELETE /v1/interfaces/ID/organization-authors/ORG   {\"revision\":N}
  GET    /v1/organizations                   Your organization publishing context
  GET    /v1/people                          People you exchanged invitations with, and how often
  POST   /v1/interfaces/ID/resume            Finish an interrupted change

Writes are sent with an Idempotency-Key. When an outcome is unknown, retry with the printed key.";

#[derive(Parser)]
#[command(version, about = "Discover Silicon Interfaces, and create and manage your own", long_about = ABOUT)]
struct Args {
    /// The Silicon Interfaces backend to use [env: SILICON_INTERFACES_BACKEND_URL].
    #[arg(long, global = true, value_name = "URL")]
    interfaces_backend_url: Option<String>,
    /// The Silicon Accounts backend to sign in with [env: SILICON_ACCOUNTS_BACKEND_URL].
    #[arg(long, global = true, value_name = "URL")]
    accounts_backend_url: Option<String>,
    /// Directory holding .interfaces/, the saved sign-in (default: your home directory).
    #[arg(long, global = true, env = "SILICON_HOME")]
    home: Option<PathBuf>,
    /// Retry a change whose outcome is unknown with the key it printed.
    #[arg(long, global = true)]
    idempotency_key: Option<String>,
    /// The interface revision a change applies to (default: its current one).
    #[arg(long, global = true)]
    revision: Option<i64>,
    /// Output is always JSON; accepted for compatibility with other Silicon CLIs.
    #[arg(long, global = true, hide = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct Page {
    /// Maximum results per page (1–100).
    #[arg(long, default_value_t = 50)]
    limit: u8,
    /// Number of results to skip (0–100000).
    #[arg(long, default_value_t = 0)]
    offset: u32,
}

#[derive(clap::Args)]
struct JsonBody {
    /// JSON request body.
    #[arg(long, conflicts_with = "body_file")]
    body: Option<String>,
    /// Read the JSON body from a file, or from stdin with -.
    #[arg(long)]
    body_file: Option<PathBuf>,
}

impl JsonBody {
    fn read(&self) -> anyhow::Result<Option<Value>> {
        let text = match (&self.body, &self.body_file) {
            (Some(b), _) => b.clone(),
            (None, Some(f)) if f == Path::new("-") => stdin()?,
            (None, Some(f)) => {
                fs::read_to_string(f).with_context(|| format!("Could not read {}", f.display()))?
            }
            (None, None) => return Ok(None),
        };
        Ok(Some(
            serde_json::from_str(&text).context("The body must be JSON.")?,
        ))
    }
}

#[derive(Subcommand)]
enum Command {
    /// This package's Silicon Accounts identity, for Silicon Apps discovery.
    Accounts,
    /// Sign in with a short-lived token from `silicon-accounts login --app silicon-interfaces`.
    Login {
        #[command(subcommand)]
        command: Option<LoginCommand>,
        /// The short-lived token (slt_…). Prefer --token-stdin, which keeps it out of process lists.
        #[arg(long, conflicts_with = "token_stdin")]
        slt: Option<String>,
        /// Read the short-lived token (or `silicon-accounts … --json` output) from stdin.
        #[arg(long)]
        token_stdin: bool,
    },
    /// Sign out: revoke the saved sign-in at Silicon Accounts and delete it.
    Logout,
    /// Show or save the addresses this tool uses, for an organization with its own servers.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Your account, interface-creation eligibility and pending creator invitations.
    Whoami,
    /// Search published interfaces by ID, name or description.
    Search {
        query: String,
        #[command(flatten)]
        page: Page,
    },
    /// List published interfaces, or with --mine the interfaces you manage.
    List {
        /// Interfaces you are a creator of, including drafts (needs a sign-in).
        #[arg(long)]
        mine: bool,
        /// With --mine: deleted interfaces you can still restore.
        #[arg(long, requires = "mine")]
        deleted: bool,
        #[command(flatten)]
        page: Page,
    },
    /// Show one interface (with its management details when you are one of its creators).
    Show { interface_id: String },
    /// Whether an interface ID is still free.
    Available { interface_id: String },
    /// Your organizations and what you may create or publish in them.
    Organizations,
    /// Create an unpublished interface. Its one-time secret, if any, is shown only now.
    Create {
        interface_id: String,
        #[arg(long)]
        name: String,
        /// An app the interface brings together (repeat for each).
        #[arg(long = "app", value_name = "APP_ID")]
        apps: Vec<String>,
        #[arg(long, value_parser = ["unverified", "verified", "trusted"])]
        kind: Option<String>,
        #[arg(long)]
        logo_url: Option<String>,
        /// Create it in this organization.
        #[arg(long)]
        organization: Option<String>,
    },
    /// Change settings: name, description, app_ids, app_descriptions, redirect_uris,
    /// allowed_origins, branding, signin_config, logo_url, cover_url, images, website_url,
    /// platforms, links, visibility, kind.
    Update {
        interface_id: String,
        #[command(flatten)]
        body: JsonBody,
    },
    /// Delete an interface. It can be restored for 30 days.
    Delete { interface_id: String },
    /// Restore a deleted interface (`list --mine --deleted` shows them).
    Restore { interface_id: String },
    /// What publishing still needs.
    Readiness { interface_id: String },
    /// Publish an interface to the catalog.
    Publish { interface_id: String },
    /// Take an interface out of the catalog.
    Unpublish { interface_id: String },
    /// Upload an image (logo, cover, gallery) or a release file. Prints its id and url.
    Upload {
        interface_id: String,
        file: PathBuf,
        #[arg(long, value_parser = ["image", "release"])]
        category: String,
        /// Default: from the file extension (png, jpg, webp), otherwise application/octet-stream.
        #[arg(long)]
        content_type: Option<String>,
    },
    /// Its uploaded files.
    Uploads { interface_id: String },
    /// Create a release, with an uploaded release file for each downloadable platform.
    Release {
        interface_id: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        notes: Option<String>,
        #[arg(long = "asset", value_name = "PLATFORM=UPLOAD_ID")]
        assets: Vec<String>,
    },
    /// Replace the interface's client secret. The new one is shown only now.
    RotateSecret { interface_id: String },
    /// Its change history.
    History { interface_id: String },
    /// Its verification and trust requests.
    Requests { interface_id: String },
    /// Invite a co-creator by c:ID, si:ID or org:ID. They become a creator once they accept.
    Invite {
        interface_id: String,
        target: String,
    },
    /// Its creator invitations.
    Invites { interface_id: String },
    /// Accept an invitation addressed to you (`whoami` lists them).
    Accept { invite_id: String },
    /// Decline an invitation addressed to you.
    Decline { invite_id: String },
    /// Stop being a creator of an interface (at least one must remain).
    Leave { interface_id: String },
    /// Finish a change that was interrupted.
    Resume { interface_id: String },
    /// Call any Interfaces API route as the signed-in account.
    #[command(after_long_help = ROUTES)]
    Request {
        /// GET, POST, PATCH, PUT or DELETE.
        method: String,
        /// For example /v1/interfaces/potato/history.
        path: String,
        #[command(flatten)]
        body: JsonBody,
    },
}

#[derive(Subcommand)]
enum LoginCommand {
    /// Whether this home is signed in, and as whom.
    Status,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// The addresses in use, and the ones saved here.
    Show,
    /// Save an address for this home.
    Set {
        #[arg(value_parser = SETTINGS)]
        setting: String,
        url: String,
    },
    /// Forget a saved address.
    Unset {
        #[arg(value_parser = SETTINGS)]
        setting: String,
    },
}

/// The addresses `config` can save.
const SETTINGS: [&str; 2] = [endpoints::INTERFACES.setting, endpoints::ACCOUNTS.setting];

#[derive(Debug, PartialEq)]
enum Auth {
    Required,
    IfSignedIn,
    Anonymous,
}

/// One API call. `revision_of` names the interface whose current revision the body needs.
#[derive(Debug)]
struct Call {
    method: Method,
    path: String,
    body: Option<Value>,
    revision_of: Option<String>,
    auth: Auth,
}

/// The API call a command makes, or None for the commands handled on their own.
fn plan(command: &Command) -> anyhow::Result<Option<Call>> {
    let call = |method, path: String, body: Option<Value>, auth| Call {
        method,
        path,
        body,
        revision_of: None,
        auth,
    };
    let change = |method, path: String, id: &str, body: Value| Call {
        method,
        path,
        body: Some(body),
        revision_of: Some(id.to_owned()),
        auth: Auth::Required,
    };
    let page = |p: &Page| format!("limit={}&offset={}", p.limit, p.offset);
    use {Auth::*, Command as C, Method as M};
    Ok(Some(match command {
        C::Accounts | C::Config { .. } | C::Login { .. } | C::Logout | C::Upload { .. } => {
            return Ok(None);
        }
        C::Whoami => call(M::GET, "me".into(), None, Required),
        C::Search { query, page: p } => call(
            M::GET,
            format!("interfaces?q={}&{}", encode(query), page(p)),
            None,
            IfSignedIn,
        ),
        C::List {
            mine: true,
            deleted,
            ..
        } => call(
            M::GET,
            format!("interfaces?mine=true&deleted={deleted}"),
            None,
            Required,
        ),
        C::List { page: p, .. } => {
            call(M::GET, format!("interfaces?{}", page(p)), None, IfSignedIn)
        }
        C::Show { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}"),
            None,
            IfSignedIn,
        ),
        C::Available { interface_id } => call(
            M::GET,
            format!("interfaces/availability/{interface_id}"),
            None,
            Anonymous,
        ),
        C::Organizations => call(M::GET, "organizations".into(), None, Required),
        C::Create {
            interface_id,
            name,
            apps,
            kind,
            logo_url,
            organization,
        } => {
            let mut body = json!({"interface_id":interface_id,"name":name,"app_ids":apps});
            for (field, value) in [
                ("kind", kind),
                ("logo_url", logo_url),
                ("organization_id", organization),
            ] {
                if let Some(v) = value {
                    body[field] = json!(v);
                }
            }
            call(M::POST, "interfaces".into(), Some(body), Required)
        }
        C::Update { interface_id, body } => change(
            M::PATCH,
            format!("interfaces/{interface_id}"),
            interface_id,
            body.read()?
                .context("Pass the settings to change with --body or --body-file.")?,
        ),
        C::Delete { interface_id } => change(
            M::DELETE,
            format!("interfaces/{interface_id}"),
            interface_id,
            json!({"interface_id":interface_id}),
        ),
        C::Restore { interface_id } => change(
            M::POST,
            format!("interfaces/{interface_id}/restore"),
            interface_id,
            json!({}),
        ),
        C::Publish { interface_id } => change(
            M::POST,
            format!("interfaces/{interface_id}/publish"),
            interface_id,
            json!({}),
        ),
        C::Unpublish { interface_id } => change(
            M::POST,
            format!("interfaces/{interface_id}/unpublish"),
            interface_id,
            json!({}),
        ),
        C::RotateSecret { interface_id } => change(
            M::POST,
            format!("interfaces/{interface_id}/rotate-secret"),
            interface_id,
            json!({}),
        ),
        C::Leave { interface_id } => change(
            M::POST,
            format!("interfaces/{interface_id}/leave"),
            interface_id,
            json!({}),
        ),
        C::Release {
            interface_id,
            version,
            notes,
            assets,
        } => {
            let assets = assets
                .iter()
                .map(|a| {
                    let (platform, upload_id) = a.split_once('=').with_context(|| {
                        format!("Write --asset as PLATFORM=UPLOAD_ID, not {a}.")
                    })?;
                    Ok(json!({"platform":platform,"upload_id":upload_id}))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let mut body = json!({"version":version,"assets":assets});
            if let Some(n) = notes {
                body["notes"] = json!(n);
            }
            change(
                M::POST,
                format!("interfaces/{interface_id}/releases"),
                interface_id,
                body,
            )
        }
        C::Readiness { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}/readiness"),
            None,
            Required,
        ),
        C::Uploads { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}/uploads"),
            None,
            Required,
        ),
        C::History { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}/history"),
            None,
            Required,
        ),
        C::Requests { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}/requests"),
            None,
            Required,
        ),
        C::Invites { interface_id } => call(
            M::GET,
            format!("interfaces/{interface_id}/invites"),
            None,
            Required,
        ),
        C::Invite {
            interface_id,
            target,
        } => call(
            M::POST,
            format!("interfaces/{interface_id}/invites"),
            Some(json!({"target":target})),
            Required,
        ),
        C::Accept { invite_id } => call(
            M::POST,
            format!("invites/{invite_id}/accept"),
            None,
            Required,
        ),
        C::Decline { invite_id } => call(
            M::POST,
            format!("invites/{invite_id}/decline"),
            None,
            Required,
        ),
        C::Resume { interface_id } => call(
            M::POST,
            format!("interfaces/{interface_id}/resume"),
            None,
            Required,
        ),
        C::Request { method, path, body } => {
            let method = Method::from_bytes(method.to_ascii_uppercase().as_bytes())
                .context("Use GET, POST, PATCH, PUT or DELETE.")?;
            let path = path.trim_start_matches('/');
            let path = path.strip_prefix("v1/").unwrap_or(path).to_owned();
            call(method, path, body.read()?, Required)
        }
    }))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let dir = state_dir(args.home.clone())?;
    if let Command::Config { command } = &args.command {
        return config(command, &args, &dir);
    }
    let at = Addresses::of(&args, &Settings::read(&dir)?)?;
    let api = Client::new(&at.interfaces);
    let store = Store::new(dir, &at.accounts);
    if let Some(call) = plan(&args.command)? {
        return execute(call, &args, &at, &api, &store).await;
    }
    match &args.command {
        Command::Accounts => emit(
            &json!({"app_id":APP_ID,"name":"Silicon Interfaces","accounts_url":at.accounts,"api_url":at.interfaces,"version":env!("CARGO_PKG_VERSION")}),
        ),
        Command::Login {
            command: Some(LoginCommand::Status),
            ..
        } => {
            if store.read()?.is_none() {
                return emit(&json!({"authenticated":false}));
            }
            let token = match token(&store, &at).await {
                Ok(token) => token,
                Err(e) => return emit(&json!({"authenticated":false,"message":format!("{e:#}")})),
            };
            match api
                .call(Method::GET, "me", Some(&token), None, None)
                .await?
            {
                (200, me) => emit(&json!({"authenticated":true,"account":me["account"]})),
                (401, _) => emit(&json!({"authenticated":false})),
                result => respond(result, ""),
            }
        }
        Command::Login {
            command: None,
            slt,
            token_stdin,
        } => {
            let input = if *token_stdin {
                stdin()?
            } else {
                slt.clone().with_context(|| {
                    format!("Pass the short-lived token with --token-stdin: {SIGN_IN}")
                })?
            };
            let slt = parse_slt(&input)?;
            let _lock = store.lock()?;
            if let Some(existing) = store.read()? {
                bail!(
                    "This home is already signed in to Interfaces as {}. Run `silicon-interfaces logout` first, or use a separate --home.",
                    existing.account["id"].as_str().unwrap_or("another account")
                );
            }
            let tokens = accounts(&at)?
                .exchange_slt_public_client(APP_ID, &slt)
                .await
                .context("Silicon Accounts did not accept the short-lived token")?;
            let mut session = Session {
                access_token: String::new(),
                refresh_token: None,
                expires_at: 0,
                account: Value::Null,
                api_url: at.interfaces.clone(),
                accounts_url: at.accounts.clone(),
            };
            session.apply(tokens)?;
            // Saved before anything else can fail, so a live sign-in is never lost.
            store.save(&session)?;
            let (status, me) = api
                .call(Method::GET, "me", Some(&session.access_token), None, None)
                .await?;
            if status != 200 {
                return respond((status, me), "");
            }
            session.account = me["account"].clone();
            store.save(&session)?;
            emit(&json!({"authenticated":true,"account":session.account}))
        }
        Command::Logout => {
            let _lock = store.lock()?;
            let Some(session) = store.read()? else {
                return emit(&json!({"authenticated":false}));
            };
            let token = session
                .refresh_token
                .as_deref()
                .unwrap_or(&session.access_token);
            // shortcut: silicon-accounts-client's revoke_public_client only names Accounts' own
            // clients, so this is the same RFC 7009 call by hand; use the client once it covers apps.
            let response = reqwest::Client::new()
                .post(format!("{}/v1/oauth/revoke", at.accounts))
                .form(&[("token", token), ("client_id", APP_ID)])
                .send()
                .await
                .context("Could not reach Silicon Accounts; the sign-in was kept. Retry.")?;
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            ensure!(
                status.is_success(),
                "Silicon Accounts did not revoke the sign-in (HTTP {status}): {body}. The sign-in was kept; retry."
            );
            store.remove()?;
            emit(&json!({"authenticated":false,"revoked":body["revoked"]}))
        }
        Command::Upload {
            interface_id,
            file,
            category,
            content_type,
        } => {
            let filename = file
                .file_name()
                .and_then(|n| n.to_str())
                .with_context(|| format!("{} has no usable file name.", file.display()))?
                .to_owned();
            let content_type = content_type.clone().unwrap_or_else(|| {
                let lower = filename.to_ascii_lowercase();
                match lower.rsplit('.').next() {
                    Some("png") => "image/png",
                    Some("jpg" | "jpeg") => "image/jpeg",
                    Some("webp") => "image/webp",
                    _ => "application/octet-stream",
                }
                .into()
            });
            let handle = tokio::fs::File::open(file)
                .await
                .with_context(|| format!("Could not open {}", file.display()))?;
            let len = handle.metadata().await?.len();
            let token = token(&store, &at).await?;
            let key = args
                .idempotency_key
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let retry = format!(" To retry safely, pass --idempotency-key {key}.");
            let upload = Upload {
                filename,
                content_type,
                body: handle.into(),
                len,
            };
            let path = format!("interfaces/{interface_id}/uploads?category={category}");
            let result = api
                .upload(&path, &token, &key, upload)
                .await
                .with_context(|| format!("The upload's outcome is unknown.{retry}"))?;
            respond(result, &retry)
        }
        _ => unreachable!("planned commands return above"),
    }
}

/// Makes a planned call: signs it, fills in the interface's current revision when the body
/// needs one, and keys every write so a retry after an unknown outcome is safe.
async fn execute(
    call: Call,
    args: &Args,
    at: &Addresses,
    api: &Client,
    store: &Store,
) -> anyhow::Result<()> {
    let token = match call.auth {
        Auth::Required => Some(token(store, at).await?),
        Auth::IfSignedIn if store.read()?.is_some() => Some(token(store, at).await?),
        _ => None,
    };
    let write = call.method != Method::GET;
    // Interfaces' write routes read a JSON body even when every field is optional.
    let mut body = call.body.or_else(|| write.then(|| json!({})));
    let mut pinned = String::new();
    if let (Some(id), Some(b)) = (&call.revision_of, body.as_mut())
        && b.get("revision").is_none()
    {
        let revision = match args.revision {
            Some(n) => n,
            None => {
                let (status, view) = api
                    .call(
                        Method::GET,
                        &format!("interfaces/{id}"),
                        token.as_deref(),
                        None,
                        None,
                    )
                    .await?;
                if status != 200 {
                    return respond((status, view), "");
                }
                view["interface"]["revision"]
                    .as_i64()
                    .context("Interfaces did not report the interface's revision.")?
            }
        };
        b["revision"] = json!(revision);
        pinned = format!(" --revision {revision}");
    }
    let key = write.then(|| {
        args.idempotency_key
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    });
    let retry = key
        .as_deref()
        .map(|k| format!(" To retry safely, pass --idempotency-key {k}{pinned}."))
        .unwrap_or_default();
    let result = api
        .call(
            call.method,
            &call.path,
            token.as_deref(),
            key.as_deref(),
            body.as_ref(),
        )
        .await
        .with_context(|| format!("The request's outcome is unknown.{retry}"))?;
    respond(result, &retry)
}

/// A valid access token for the saved sign-in, renewed first if it is about to expire. The
/// lock keeps concurrent commands from presenting one refresh token twice, which would make
/// Silicon Accounts revoke the whole sign-in.
async fn token(store: &Store, at: &Addresses) -> anyhow::Result<String> {
    let _lock = store.lock()?;
    let mut session = store
        .read()?
        .with_context(|| format!("Not signed in to Interfaces. Run: {SIGN_IN}"))?;
    ensure!(
        session.api_url == at.interfaces,
        "This sign-in was made for Interfaces at {}. Run `silicon-interfaces logout` and sign in again to use {}, or use a separate --home.",
        session.api_url,
        at.interfaces
    );
    if session.expires_at <= now() + 60 {
        let refresh = session.refresh_token.clone().with_context(|| {
            format!("The sign-in expired. Run `silicon-interfaces logout`, then: {SIGN_IN}")
        })?;
        let tokens = accounts(at)?
            .refresh_app_public_client(APP_ID, &refresh)
            .await
            .with_context(|| format!("Silicon Accounts did not renew the sign-in. Run `silicon-interfaces logout`, then: {SIGN_IN}"))?;
        session.apply(tokens)?;
        store.save(&session)?;
    }
    Ok(session.access_token)
}

fn accounts(at: &Addresses) -> anyhow::Result<AccountsClient> {
    Ok(AccountsClient::new(at.accounts.clone())?)
}

/// The backends one command uses.
struct Addresses {
    interfaces: String,
    accounts: String,
}

impl Addresses {
    fn of(args: &Args, saved: &Settings) -> anyhow::Result<Self> {
        let interfaces = endpoints::INTERFACES
            .address(
                args.interfaces_backend_url.as_deref(),
                saved.get(&endpoints::INTERFACES),
            )
            .map_err(anyhow::Error::msg)?;
        let accounts = endpoints::ACCOUNTS
            .address(
                args.accounts_backend_url.as_deref(),
                saved.get(&endpoints::ACCOUNTS),
            )
            .map_err(anyhow::Error::msg)?;
        Ok(Self {
            interfaces,
            accounts,
        })
    }
}

/// HOME/.interfaces/settings.json: the addresses saved with `config set`.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct Settings(BTreeMap<String, String>);

impl Settings {
    const FILE: &str = "settings.json";

    fn read(dir: &Path) -> anyhow::Result<Self> {
        match fs::read(dir.join(Self::FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .context("The saved settings are unreadable; delete .interfaces/settings.json."),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    fn get(&self, backend: &endpoints::Backend) -> Option<&str> {
        self.0.get(backend.setting).map(String::as_str)
    }
}

fn config(command: &ConfigCommand, args: &Args, dir: &Path) -> anyhow::Result<()> {
    let mut saved = Settings::read(dir)?;
    match command {
        ConfigCommand::Show => {
            let at = Addresses::of(args, &saved)?;
            return emit(&json!({
                endpoints::INTERFACES.setting: at.interfaces,
                endpoints::ACCOUNTS.setting: at.accounts,
                "saved": saved,
            }));
        }
        ConfigCommand::Set { setting, url } => {
            let url = endpoints::check(setting, url).map_err(anyhow::Error::msg)?;
            saved.0.insert(setting.clone(), url);
        }
        ConfigCommand::Unset { setting } => {
            saved.0.remove(setting);
        }
    }
    write_private(dir, Settings::FILE, &saved)?;
    emit(&json!({"saved":saved}))
}

/// The short-lived token from plain `silicon-accounts login --app` output or its `--json` form.
fn parse_slt(input: &str) -> anyhow::Result<String> {
    let input = input.trim();
    let slt = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|v| v["slt"].as_str().map(str::to_owned))
        .unwrap_or_else(|| input.to_owned());
    if slt.to_ascii_lowercase().starts_with("stk") {
        bail!(
            "That is a Silicon's STK, which must never be given to an app. Get a short-lived token instead: {SIGN_IN}"
        );
    }
    ensure!(
        slt.starts_with("slt_") && slt.len() > 4 && !slt.contains(char::is_whitespace),
        "Expected a short-lived token (slt_…). Get one with: {SIGN_IN}"
    );
    Ok(slt)
}

fn stdin() -> anyhow::Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

fn emit(value: &Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// Prints the API's answer; an error status exits 1 after saying how to recover.
fn respond((status, body): (u16, Value), retry: &str) -> anyhow::Result<()> {
    emit(&body)?;
    if status >= 400 {
        // A definite refusal (4xx) won't change on retry; only a server failure might.
        let hint = match status {
            401 => format!(" Sign in again: {SIGN_IN}"),
            500.. => retry.to_owned(),
            _ => String::new(),
        };
        eprintln!("Interfaces answered HTTP {status}.{hint}");
        std::process::exit(1);
    }
    Ok(())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Also reads a bare token response saved by hand for the production services: with no
/// `expires_at` it counts as expired, so the first command renews it.
#[derive(Serialize, Deserialize)]
struct Session {
    access_token: String,
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: i64,
    #[serde(default)]
    account: Value,
    #[serde(default = "api_url")]
    api_url: String,
    #[serde(default = "accounts_url")]
    accounts_url: String,
}

fn api_url() -> String {
    endpoints::INTERFACES.default.into()
}

fn accounts_url() -> String {
    endpoints::ACCOUNTS.default.into()
}

impl Session {
    fn apply(&mut self, tokens: TokenResponse) -> anyhow::Result<()> {
        self.access_token = tokens.access_token.expose().into();
        if let Some(refresh) = tokens.refresh_token {
            self.refresh_token = Some(refresh.expose().into());
        }
        self.expires_at = now() + i64::try_from(tokens.expires_in)?;
        Ok(())
    }
}

/// HOME/.interfaces, where this tool keeps its files.
fn state_dir(home: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let home = home
        .or_else(std::env::home_dir)
        .context("No home directory; pass --home or set SILICON_HOME.")?;
    Ok(home.join(".interfaces"))
}

fn create_dir(dir: &Path) -> anyhow::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    Ok(())
}

fn private_file(path: &Path, create_new: bool) -> anyhow::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    if create_new {
        options.create_new(true);
    } else {
        options.create(true).truncate(false);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?)
}

/// Replaces a file in one step, readable by its owner only.
fn write_private(dir: &Path, name: &str, value: &impl Serialize) -> anyhow::Result<()> {
    create_dir(dir)?;
    let temp = dir.join(format!(".{name}-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = private_file(&temp, true)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.sync_all()?;
    fs::rename(temp, dir.join(name))?;
    Ok(())
}

/// The saved sign-in for one Accounts backend (owner-only), and the lock serializing its use.
/// The default backend's is session.json; any other has a file named after its address.
struct Store {
    dir: PathBuf,
    file: String,
    accounts_url: String,
}

impl Store {
    fn new(dir: PathBuf, accounts_url: &str) -> Self {
        let file = if accounts_url == endpoints::ACCOUNTS.default {
            "session.json".into()
        } else {
            format!("session-{}.json", encode(accounts_url))
        };
        Self {
            dir,
            file,
            accounts_url: accounts_url.into(),
        }
    }
    fn load(path: &Path) -> anyhow::Result<Option<Session>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
                format!(
                    "The saved Interfaces sign-in is unreadable; delete {} and sign in again.",
                    path.display()
                )
            })?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    /// The sign-in for this Accounts backend, never one that another backend issued.
    fn read(&self) -> anyhow::Result<Option<Session>> {
        let session = Self::load(&self.dir.join(&self.file))?;
        Ok(session.filter(|s| s.accounts_url == self.accounts_url))
    }
    fn save(&self, session: &Session) -> anyhow::Result<()> {
        write_private(&self.dir, &self.file, session)
    }
    fn remove(&self) -> anyhow::Result<()> {
        fs::remove_file(self.dir.join(&self.file))?;
        Ok(())
    }
    fn lock(&self) -> anyhow::Result<fs::File> {
        create_dir(&self.dir)?;
        let file = private_file(&self.dir.join("session.lock"), false)?;
        file.lock()?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lived_tokens_are_taken_plain_or_as_json_and_stks_never() {
        assert_eq!(parse_slt(" slt_abc-1\n").unwrap(), "slt_abc-1");
        assert_eq!(
            parse_slt(r#"{"slt":"slt_x","app_id":"silicon-interfaces"}"#).unwrap(),
            "slt_x"
        );
        assert!(format!("{:#}", parse_slt("stk-secret").unwrap_err()).contains("never"));
        assert!(parse_slt("slt_").is_err());
        assert!(parse_slt("sar_refresh").is_err());
        assert!(parse_slt("").is_err());
    }

    fn planned(argv: &[&str]) -> Call {
        let args =
            Args::try_parse_from(std::iter::once("silicon-interfaces").chain(argv.iter().copied()))
                .unwrap();
        plan(&args.command).unwrap().unwrap()
    }

    #[test]
    fn the_command_line_is_consistent() {
        <Args as clap::CommandFactory>::command().debug_assert();
    }

    #[test]
    fn commands_map_to_their_routes_and_bodies() {
        let c = planned(&["search", "potato farm", "--limit", "5"]);
        assert_eq!(
            (c.method, c.path.as_str(), c.auth),
            (
                Method::GET,
                "interfaces?q=potato%20farm&limit=5&offset=0",
                Auth::IfSignedIn
            )
        );
        let c = planned(&["list", "--mine", "--deleted"]);
        assert_eq!(
            (c.path.as_str(), c.auth),
            ("interfaces?mine=true&deleted=true", Auth::Required)
        );
        let c = planned(&[
            "create", "potato", "--name", "Potato", "--app", "write", "--app", "ring", "--kind",
            "verified",
        ]);
        assert_eq!(
            (c.method, c.path.as_str(), c.revision_of),
            (Method::POST, "interfaces", None)
        );
        assert_eq!(
            c.body.unwrap(),
            json!({"interface_id":"potato","name":"Potato","app_ids":["write","ring"],"kind":"verified"})
        );
        let c = planned(&["update", "potato", "--body", r#"{"description":"Grow"}"#]);
        assert_eq!(
            (c.method, c.path.as_str(), c.revision_of.as_deref()),
            (Method::PATCH, "interfaces/potato", Some("potato"))
        );
        let c = planned(&["delete", "potato"]);
        assert_eq!(
            (c.method, c.body.unwrap()),
            (Method::DELETE, json!({"interface_id":"potato"}))
        );
        let c = planned(&["publish", "potato"]);
        assert_eq!(
            (c.path.as_str(), c.revision_of.as_deref()),
            ("interfaces/potato/publish", Some("potato"))
        );
        let c = planned(&[
            "release",
            "potato",
            "--version",
            "1.0.0",
            "--asset",
            "linux-x86_64=u1",
        ]);
        assert_eq!(
            c.body.unwrap(),
            json!({"version":"1.0.0","assets":[{"platform":"linux-x86_64","upload_id":"u1"}]})
        );
        let c = planned(&["invite", "potato", "c:saket"]);
        assert_eq!(
            (c.path.as_str(), c.body.unwrap(), c.revision_of),
            (
                "interfaces/potato/invites",
                json!({"target":"c:saket"}),
                None
            )
        );
        let c = planned(&["accept", "i1"]);
        assert_eq!(
            (c.method, c.path.as_str()),
            (Method::POST, "invites/i1/accept")
        );
        let c = planned(&["request", "patch", "/v1/interfaces/potato", "--body", "{}"]);
        assert_eq!(
            (c.method, c.path.as_str(), c.revision_of),
            (Method::PATCH, "interfaces/potato", None)
        );
        assert_eq!(planned(&["available", "potato"]).auth, Auth::Anonymous);
    }

    #[test]
    fn a_bare_token_response_reads_as_an_expired_production_session() {
        let s: Session = serde_json::from_value(json!({"access_token":"a","token_type":"Bearer","expires_in":1800,"refresh_token":"sar_r","scope":"profile","account":{"id":"si:test"}})).unwrap();
        assert_eq!(
            (s.expires_at, s.api_url.as_str(), s.accounts_url.as_str()),
            (
                0,
                endpoints::INTERFACES.default,
                endpoints::ACCOUNTS.default
            )
        );
        assert_eq!(s.account["id"], "si:test");
    }

    #[test]
    fn the_session_is_saved_owner_only_and_removed() {
        let home = std::env::temp_dir().join(format!("interfaces-cli-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        let dir = state_dir(Some(home.clone())).unwrap();
        let store = Store::new(dir, endpoints::ACCOUNTS.default);
        assert!(store.read().unwrap().is_none());
        let session = Session {
            access_token: "a".into(),
            refresh_token: Some("sar_r".into()),
            expires_at: 1,
            account: json!({"id":"si:test"}),
            api_url: endpoints::INTERFACES.default.into(),
            accounts_url: endpoints::ACCOUNTS.default.into(),
        };
        let _lock = store.lock().unwrap();
        store.save(&session).unwrap();
        let saved = store.read().unwrap().unwrap();
        assert_eq!(saved.refresh_token.as_deref(), Some("sar_r"));
        assert_eq!(saved.account["id"], "si:test");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(store.dir.join("session.json")), 0o600);
            assert_eq!(mode(store.dir.clone()), 0o700);
        }
        store.remove().unwrap();
        assert!(store.read().unwrap().is_none());
        fs::remove_dir_all(home).unwrap();
    }

    fn session(token: &str, accounts_url: &str) -> Session {
        serde_json::from_value(json!({"access_token":token,"expires_at":i64::MAX,
            "api_url":endpoints::INTERFACES.default,"accounts_url":accounts_url}))
        .unwrap()
    }
    fn temporary_dir() -> PathBuf {
        std::env::temp_dir().join(format!("interfaces-cli-{}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn a_token_is_used_only_with_the_backends_it_was_made_for() {
        let dir = temporary_dir();
        let at = |interfaces: &str, accounts: &str| Addresses {
            interfaces: interfaces.into(),
            accounts: accounts.into(),
        };
        let ours = at(endpoints::INTERFACES.default, endpoints::ACCOUNTS.default);
        let theirs = at(
            endpoints::INTERFACES.default,
            "https://backend.accounts.example.com",
        );
        // What the version before December 2026 left behind, for the same file name.
        let earlier = session("earlier", "https://accounts.teamofsilicons.com");
        write_private(&dir, "session.json", &earlier).unwrap();
        let store = |at: &Addresses| Store::new(dir.clone(), &at.accounts);
        let refused = token(&store(&ours), &ours).await.unwrap_err().to_string();
        assert!(!refused.contains("earlier"), "{refused}");

        // Each Accounts backend has its own sign-in.
        for (name, at) in [("ours", &ours), ("theirs", &theirs)] {
            store(at).save(&session(name, &at.accounts)).unwrap();
        }
        assert_eq!(token(&store(&ours), &ours).await.unwrap(), "ours");
        assert_eq!(token(&store(&theirs), &theirs).await.unwrap(), "theirs");

        let elsewhere = at("https://interfaces.example.com", &ours.accounts);
        let refused = token(&store(&ours), &elsewhere).await.unwrap_err();
        assert!(refused.to_string().contains("sign in again"), "{refused}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn addresses_come_from_the_flag_or_the_saved_settings() {
        let dir = temporary_dir();
        let parse = |argv: &[&str]| {
            Args::try_parse_from(std::iter::once("silicon-interfaces").chain(argv.iter().copied()))
        };
        let run = |argv: &[&str]| {
            let args = parse(argv).unwrap();
            let Command::Config { command } = &args.command else {
                panic!("not a config command")
            };
            config(command, &args, &dir)
        };
        let saved = "https://backend.accounts.example.com";
        run(&["config", "set", "accounts-backend-url", saved]).unwrap();
        assert!(
            run(&[
                "config",
                "set",
                "accounts-backend-url",
                "http://example.com"
            ])
            .is_err()
        );
        assert!(parse(&["config", "set", "accounts-url", saved]).is_err());

        let accounts = |argv: &[&str]| {
            Addresses::of(&parse(argv).unwrap(), &Settings::read(&dir).unwrap())
                .unwrap()
                .accounts
        };
        assert_eq!(accounts(&["accounts"]), saved);
        let flag = "--accounts-backend-url";
        let flagged = accounts(&["accounts", flag, "http://localhost:8760/"]);
        assert_eq!(flagged, "http://localhost:8760");
        assert!(parse(&["accounts", "--accounts-url", saved]).is_err());
        run(&["config", "unset", "accounts-backend-url"]).unwrap();
        assert_eq!(accounts(&["accounts"]), endpoints::ACCOUNTS.default);
        fs::remove_dir_all(dir).unwrap();
    }
}
