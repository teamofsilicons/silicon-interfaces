//! Who a session token signs in, against a stand-in for Silicon Accounts that signs like it does.
use super::*;
use axum::routing::get;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{Ed25519KeyPair, KeyPair};

pub(crate) const UUID: &str = "11111111-2222-4333-8444-555555555555";
/// The name in every token. It is not the address the tests call Accounts at.
const ISSUER: &str = "https://accounts.teamofsilicons.com";

pub(crate) fn key() -> Ed25519KeyPair {
    let random = ring::rand::SystemRandom::new();
    Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&random).unwrap().as_ref()).unwrap()
}
pub(crate) fn sign(key: &Ed25519KeyPair, claims: &Value) -> String {
    sign_as("test", key, claims)
}
fn sign_as(name: &str, key: &Ed25519KeyPair, claims: &Value) -> String {
    let header = json!({"alg":"EdDSA","typ":"JWT","kid":name});
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    let signature = B64.encode(key.sign(input.as_bytes()));
    format!("{input}.{signature}")
}
/// The claims of a current session.
pub(crate) fn session(aud: &str) -> Value {
    let now = chrono::Utc::now().timestamp();
    json!({"iss":ISSUER,"sub":UUID,"aud":aud,"iat":now,"exp":now + 600,"kind":"silicon",
        "id":"si:fixture","fid":"fixture-family","mid":format!("{aud}:{UUID}")})
}
fn jwks(name: &str, key: &Ed25519KeyPair) -> Value {
    json!({"keys":[{"kty":"OKP","crv":"Ed25519","use":"sig","alg":"EdDSA","kid":name,
        "x":B64.encode(key.public_key().as_ref())}]})
}
fn info() -> Value {
    json!({"uuid":UUID,"sub":UUID,"id":"si:fixture","kind":"silicon",
        "display_name":"Fixture","pfp_url":"https://example.test/fixture.png"})
}
fn discovery() -> Value {
    json!({"issuer":ISSUER,"authorization_endpoint":format!("{ISSUER}/authorize"),
        "token_endpoint":format!("{ISSUER}/v1/oauth/token"),"jwks_uri":format!("{ISSUER}/.well-known/jwks.json")})
}
pub(crate) async fn accounts(
    key: &Ed25519KeyPair,
    db: PgPool,
) -> (App, String, tokio::task::JoinHandle<()>) {
    let (jwks, info, discovery) = (jwks("test", key), info(), discovery());
    let router = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || async move { Json(discovery) }),
        )
        .route(
            "/.well-known/jwks.json",
            get(move || async move { Json(jwks) }),
        )
        .route("/v1/userinfo", get(move || async move { Json(info) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (tests::app(db, &origin).await, origin, task)
}
async fn sign_in(app: &App, token: &str) -> Result<Account> {
    let mut headers = HeaderMap::new();
    headers.insert("Authorization", format!("Bearer {token}").parse().unwrap());
    actor(app, &headers).await
}

#[tokio::test]
async fn only_a_current_developer_or_interfaces_session_signs_in() {
    let key = key();
    // Signing in never reads the registry, so this pool is never connected.
    let db = PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
    let (app, origin, task) = accounts(&key, db).await;

    for aud in ["silicon-interfaces", "developer"] {
        let account = sign_in(&app, &sign(&key, &session(aud))).await.unwrap();
        assert_eq!(account.uuid, UUID);
        assert_eq!(account.id, "si:fixture");
        assert_eq!(account.app_audience, aud);
    }

    let with = |field: &str, value: Value| {
        let mut claims = session("silicon-interfaces");
        claims[field] = value;
        sign(&key, &claims)
    };
    let without = |field: &str| {
        let mut claims = session("silicon-interfaces");
        claims.as_object_mut().unwrap().remove(field);
        sign(&key, &claims)
    };
    let good = sign(&key, &session("silicon-interfaces"));
    let (signed, _) = good.rsplit_once('.').unwrap();
    let other = sign(&self::key(), &session("silicon-interfaces"));
    for (why, token) in [
        (
            "expired",
            with("exp", json!(chrono::Utc::now().timestamp() - 600)),
        ),
        ("another app's session", with("aud", json!("briefcase"))),
        ("another issuer", with("iss", json!("https://example.test"))),
        ("the address as issuer", with("iss", json!(origin))),
        ("another account", with("sub", json!("someone-else"))),
        ("no token family", without("fid")),
        ("no membership", without("mid")),
        ("signed by another key", other),
        ("no signature", format!("{signed}.")),
        ("not a token", "not-a-token".into()),
    ] {
        match sign_in(&app, &token).await {
            Err(e) => assert_eq!(e.status, StatusCode::UNAUTHORIZED, "{why}: {}", e.code),
            Ok(_) => panic!("{why}: this token must not sign anyone in"),
        }
    }
    task.abort();
}

/// What the stand-in for Accounts and Organizations was asked, and how it answers now.
struct Neighbours {
    asked: Vec<String>,
    jwks: Value,
    down: bool,
    signed_out: bool,
}

#[tokio::test]
async fn keys_are_stored_but_access_is_asked_for_every_time() {
    use std::time::Duration;
    let (first, second) = (key(), key());
    let now = Arc::new(Mutex::new(Neighbours {
        asked: vec![],
        jwks: jwks("first", &first),
        down: false,
        signed_out: false,
    }));
    let answers = {
        let now = now.clone();
        async move |uri: axum::http::Uri| {
            let mut now = now.lock().unwrap();
            now.asked.push(uri.path().to_owned());
            if now.down {
                return Err(Error::new(503, "down", "Not now"));
            }
            Ok(Json(match uri.path() {
                "/.well-known/openid-configuration" => discovery(),
                "/.well-known/jwks.json" => now.jwks.clone(),
                "/v1/userinfo" if now.signed_out => {
                    return Err(Error::new(401, "signed_out", "Signed out"));
                }
                "/v1/userinfo" => info(),
                "/v1/integrations/silicon-interfaces/publishing" => json!({"account_uuid":UUID}),
                other => panic!("nobody should ask for {other}"),
            }))
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().fallback(answers);
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let db = PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
    let mut app = tests::app(db, &origin).await;
    Arc::get_mut(&mut app.config).unwrap().organizations_url = Some(origin);
    let asked = || {
        let mut asked = std::mem::take(&mut now.lock().unwrap().asked);
        asked.sort();
        asked
    };
    let every_time = [
        "/v1/integrations/silicon-interfaces/publishing",
        "/v1/userinfo",
    ];
    let keys = "/.well-known/jwks.json";
    let old = sign_as("first", &first, &session("silicon-interfaces"));
    let new = sign_as("second", &second, &session("silicon-interfaces"));
    let made_up = sign_as("made-up", &second, &session("silicon-interfaces"));
    let status = async |token: &str| match sign_in(&app, token).await {
        Ok(account) => {
            assert_eq!(account.publishing_error, None);
            200
        }
        Err(e) => e.status.as_u16(),
    };

    assert_eq!(status(&old).await, 200);
    let mut wanted = vec!["/.well-known/openid-configuration", keys];
    wanted.extend(every_time);
    wanted.sort();
    assert_eq!(asked(), wanted);
    // From now on, only the two questions about access.
    assert_eq!(status(&old).await, 200);
    assert_eq!(asked(), every_time);

    // Bad tokens ask nobody. A name that no key has asks once in five seconds.
    let forged = sign_as("first", &second, &session("silicon-interfaces"));
    for token in [&forged, "not-a-token"] {
        assert_eq!(status(token).await, 401);
    }
    assert_eq!(asked(), [""; 0]);
    for _ in 0..20 {
        assert_eq!(status(&made_up).await, 401);
    }
    assert_eq!(asked(), [keys]);
    // Accounts has a new key.
    now.lock().unwrap().jwks = jwks("second", &second);
    assert_eq!(status(&new).await, 401);
    app.keys.age(Duration::from_secs(5));
    assert_eq!(status(&new).await, 200);
    assert_eq!(status(&old).await, 401);
    assert_eq!(asked(), [keys, every_time[0], every_time[1]]);

    // While Accounts does not answer, the stored keys stay, for five minutes and no longer.
    now.lock().unwrap().down = true;
    app.keys.age(Duration::from_secs(5));
    assert_eq!(status(&made_up).await, 503);
    assert_eq!(
        app.keys.claims(&app.accounts, &new).await.unwrap().sub,
        UUID
    );
    app.keys.age(Duration::from_secs(5 * 60));
    assert!(app.keys.claims(&app.accounts, &new).await.is_err());
    now.lock().unwrap().down = false;
    assert_eq!(status(&new).await, 200);
    // Whoever lost access has lost it with the next request. This comes last: the server drops its
    // other question then, which can still arrive later.
    now.lock().unwrap().signed_out = true;
    assert_eq!(status(&new).await, 401);
    task.abort();
}
