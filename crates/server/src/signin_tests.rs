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
    let header = json!({"alg":"EdDSA","typ":"JWT","kid":"test"});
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
pub(crate) async fn accounts(
    key: &Ed25519KeyPair,
    db: PgPool,
) -> (App, String, tokio::task::JoinHandle<()>) {
    let jwks = json!({"keys":[{"kty":"OKP","crv":"Ed25519","use":"sig","alg":"EdDSA","kid":"test",
        "x":B64.encode(key.public_key().as_ref())}]});
    let info = json!({"uuid":UUID,"sub":UUID,"id":"si:fixture","kind":"silicon",
        "display_name":"Fixture","pfp_url":"https://example.test/fixture.png"});
    let discovery = json!({"issuer":ISSUER,"authorization_endpoint":format!("{ISSUER}/authorize"),
        "token_endpoint":format!("{ISSUER}/v1/oauth/token"),"jwks_uri":format!("{ISSUER}/.well-known/jwks.json")});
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
