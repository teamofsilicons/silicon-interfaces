//! Rows saved before the addresses changed: they are shown with today's links and stay as they are.
use super::*;
use crate::{signin_tests as signin, tests::*};

const OLD: [&str; 2] = [
    "https://api.interfaces.teamofsilicons.com/v1/",
    "https://accounts.teamofsilicons.com/v1/photos/",
];
const BACKEND: &str = "https://backend.interfaces.teamofsilicons.com";

/// A published interface whose links use these two addresses. Everything else stays the same.
fn listing(id: &str, creator: &str, [files, photos]: [&str; 2]) -> Value {
    json!({
        "interface_id": id,
        "name": "Kartoffel 🥔 \"quoted\" \\ back\nslash",
        "app_ids": ["dm"],
        "description": format!("Text that names {}interfaces/{id}/uploads/1 stays.", OLD[0]),
        "logo_url": format!("{files}interfaces/{id}/uploads/{}", Uuid::from_u128(1)),
        "cover_url": "https://example.com/?next=https://api.interfaces.teamofsilicons.com/v1/interfaces/x",
        "website_url": null,
        "images": [
            format!("{files}interfaces/{id}/uploads/{}?a=1&b=🥔", Uuid::from_u128(3)),
            "https://api.interfaces.teamofsilicons.com.example.com/v1/another-site",
            "https://accounts.teamofsilicons.com/v1/userinfo",
        ],
        "branding": {
            "logo_dark_url": format!("{files}interfaces/{id}/uploads/{}", Uuid::from_u128(4)),
            "logo_url": null,
            "accent": "",
            "note": format!("{}x is where it was", OLD[0]),
        },
        "creators": [
            {"uuid": creator, "id": "si:fixture", "display_name": "", "pfp_url": format!("{photos}a.png")},
            {"uuid": "b", "id": "si:bob", "display_name": "Bob", "pfp_url": "https://example.com/v1/photos/b.png"},
            {"uuid": "d", "id": "c:dora", "display_name": "Dora", "pfp_url": null},
        ],
        "releases": [{"id": "r1", "version": "1.0.0", "notes": "", "created_at": "2026-11-04T00:00:00Z",
            "assets": [{"platform": "macos", "upload_id": Uuid::from_u128(2).to_string(),
                "url": format!("{files}interfaces/{id}/uploads/{}", Uuid::from_u128(2)),
                "filename": "🥔.dmg", "size": 4, "sha256": "hash"}]}],
        "links": [{"label": "", "url": format!("{photos}linked.png")}],
        "published": true,
        "revision": 1,
        "created_by": creator,
    })
}
fn person(uuid: &str, [_, photos]: [&str; 2]) -> Value {
    json!({"uuid":uuid,"id":"c:erin","display_name":"Erin 🤖","pfp_url":format!("{photos}erin.png")})
}

#[test]
fn only_links_that_start_with_an_old_address_change() {
    // Building the state needs a runtime only because the database pool does.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut app = runtime.block_on(async {
        let db = PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
        app(db, "https://backend.accounts.example.com/")
    });
    Arc::get_mut(&mut app.config).unwrap().public_url = "https://files.example.com/".into();
    let new = [
        "https://files.example.com/v1/",
        "https://backend.accounts.example.com/v1/photos/",
    ];
    let current = |v: Value| app.config.current_links(v);
    assert_eq!(current(listing("a", "a", OLD)), listing("a", "a", new));
    // Reading today's links, or nothing at all, changes nothing.
    for same in [
        listing("a", "a", new),
        json!({}),
        json!(null),
        json!(""),
        json!([1, 2.50, true, null, "", {"a": ""}]),
    ] {
        assert_eq!(current(same.clone()), same);
    }
}

/// Every row of every table as PostgreSQL writes it, and where it is stored. An UPDATE always
/// moves a row, even one that writes back the same value.
async fn rows(db: &PgPool) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for table in [
        "interfaces",
        "operations",
        "operation_resumes",
        "invitations",
        "events",
        "uploads",
        "collaboration_receipts",
    ] {
        let sql = format!("SELECT ctid::text, t::text FROM {table} t ORDER BY 2");
        let found: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_all(db)
            .await
            .unwrap();
        assert!(!found.is_empty(), "{table}");
        all.extend(found);
    }
    all
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn saved_rows_with_old_links_are_shown_with_new_ones_and_never_rewritten() {
    let (stand_in, _, task, admin, name) = setup(0).await;
    let key = signin::key();
    let (mut app, origin, accounts) = signin::accounts(&key, stand_in.db.clone()).await;
    Arc::get_mut(&mut app.config).unwrap().public_url = BACKEND.into();
    let photos = format!("{origin}/v1/photos/");
    let new = [&*format!("{BACKEND}/v1/"), &photos];
    let me = signin::UUID;

    let mut deleted = listing("deleted", me, OLD);
    deleted["deleted_at"] = json!(chrono::Utc::now().timestamp());
    for (id, state) in [("listed", listing("listed", me, OLD)), ("deleted", deleted)] {
        sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES($1,$2,1)")
            .bind(id)
            .bind(state)
            .execute(&app.db)
            .await
            .unwrap();
    }
    for (n, target) in [person("erin", OLD), json!({"id":"org:example"})]
        .into_iter()
        .enumerate()
    {
        sqlx::query("INSERT INTO invitations(id,interface_id,inviter_uuid,target_uuid,target) VALUES($1,'listed',$2,$3,$4)")
            .bind(Uuid::from_u128(n as u128 + 1)).bind(me).bind(target["uuid"].as_str().unwrap_or("org:example")).bind(&target).execute(&app.db).await.unwrap();
    }
    // One peer is known from an invitation, the other only as a creator.
    for peer in ["erin", me] {
        sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail) VALUES('listed',$1,'creator_invited',$2)")
            .bind(if peer == me { "d" } else { me }).bind(json!({"target_uuid":peer})).execute(&app.db).await.unwrap();
    }
    let invited = |address| json!({"invite":{"id":"1","target":person("erin",address)}});
    let body = json!({"target":"c:erin"});
    let hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!({"action":"invite","target":"listed","body":body})).unwrap()
        )
    );
    sqlx::query("INSERT INTO collaboration_receipts(actor_uuid,key,request_hash,response) VALUES($1,'invited',$2,$3)")
        .bind(me).bind(hash).bind(invited(OLD)).execute(&app.db).await.unwrap();
    let answer = |address| json!({"interface":listing("listed",me,address)});
    let body_hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(
                &json!({"id":"listed","action":"update","body":{"name":"x","revision":0}})
            )
            .unwrap()
        )
    );
    let op = Uuid::new_v4();
    sqlx::query("INSERT INTO operations(id,actor_uuid,key,request_hash,target_id,proposed_state,response_cipher,accounts_acknowledged,action) VALUES($1,$2,'saved',$3,'listed',$4,$5,true,'update')")
        .bind(op).bind(me).bind(body_hash).bind(listing("listed", me, OLD)).bind(app.seal(&answer(OLD)).unwrap()).execute(&app.db).await.unwrap();
    sqlx::query("INSERT INTO operation_resumes(actor_uuid,key,target_id,operation_id) VALUES($1,'resumed','listed',$2)")
        .bind(me).bind(op).execute(&app.db).await.unwrap();
    // The logo, a release file, and a file that no published listing uses.
    let file = std::env::temp_dir().join(format!("interfaces-listed-{}", Uuid::new_v4()));
    tokio::fs::write(&file, b"file").await.unwrap();
    for n in [1, 2, 9] {
        sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path) VALUES($1,'listed','file','image/png','image',4,'hash',$2)")
            .bind(Uuid::from_u128(n)).bind(file.to_string_lossy().as_ref()).execute(&app.db).await.unwrap();
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let routes = registry::routes()
        .merge(collaborators::routes())
        .merge(uploads::routes())
        .with_state(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let token = signin::sign(&key, &signin::session("silicon-interfaces"));
    let request = |method, path: &str, key: Option<&str>, body: Option<Value>| {
        let mut request = app
            .http
            .request(method, format!("{site}{path}"))
            .bearer_auth(&token);
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        async move {
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), 200);
            response.json::<Value>().await.unwrap()
        }
    };
    let get = |path| request(reqwest::Method::GET, path, None, None);
    let before = rows(&app.db).await;

    // Anybody sees the listing and its files, even though the saved links are old.
    let wanted = app
        .config
        .interface(listing("listed", me, new))
        .unwrap()
        .public_view_filtered(true);
    let public = reqwest::get(format!("{site}/v1/interfaces/listed"));
    let public: Value = public.await.unwrap().json().await.unwrap();
    assert_eq!(public["interface"], wanted);
    let public = reqwest::get(format!("{site}/v1/interfaces")).await.unwrap();
    let public: Value = public.json().await.unwrap();
    assert_eq!(public["interfaces"], json!([wanted]));
    for (upload, status) in [(1, 200), (2, 200), (9, 401)] {
        let upload = Uuid::from_u128(upload);
        let url = format!("{site}/v1/interfaces/listed/uploads/{upload}");
        assert_eq!(reqwest::get(url).await.unwrap().status(), status);
    }
    // The creator, too: the listing itself, invited people, known people and saved answers.
    let mine = get("/v1/interfaces/listed").await["interface"].clone();
    let whole = serde_json::to_value(app.config.interface(listing("listed", me, new)).unwrap());
    for (field, value) in whole.unwrap().as_object().unwrap() {
        assert_eq!(&mine[field], value, "{field}");
    }
    let all = get("/v1/interfaces?mine=true").await;
    assert_eq!(all["interfaces"][0]["logo_url"], mine["logo_url"]);
    let invites = get("/v1/interfaces/listed/invites").await;
    let photos: Vec<&Value> = invites["invites"].as_array().unwrap().iter().collect();
    assert!(photos.iter().any(|i| i["target"] == person("erin", new)));
    assert!(
        photos
            .iter()
            .any(|i| i["target"] == json!({"id":"org:example"}))
    );
    let people = get("/v1/people").await;
    assert!(
        people["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| { p["uuid"] == "erin" && p["pfp_url"] == person("erin", new)["pfp_url"] })
    );
    let again = request(
        reqwest::Method::POST,
        "/v1/interfaces/listed/invites",
        Some("invited"),
        Some(body),
    );
    assert_eq!(again.await, invited(new));
    let again = request(
        reqwest::Method::PATCH,
        "/v1/interfaces/listed",
        Some("saved"),
        Some(json!({"name":"x","revision":0})),
    );
    assert_eq!(again.await, answer(new));
    let again = request(
        reqwest::Method::POST,
        "/v1/interfaces/listed/resume",
        Some("resumed"),
        None,
    );
    assert_eq!(again.await, answer(new));

    assert_eq!(rows(&app.db).await, before, "reading must change no row");
    server.abort();
    let _ = server.await;
    accounts.abort();
    tokio::fs::remove_file(&file).await.unwrap();
    app.db.close().await;
    cleanup(stand_in, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn a_known_creator_is_shown_with_a_new_photo_link() {
    let (stand_in, _, task, admin, name) = setup(0).await;
    let key = signin::key();
    let (app, origin, accounts) = signin::accounts(&key, stand_in.db.clone()).await;
    let mut state = listing("listed", "someone", OLD);
    state["creators"][0]["uuid"] = json!("frank");
    sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES('listed',$1,1)")
        .bind(state)
        .execute(&app.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail) VALUES('listed','frank','creator_invited',$1)")
        .bind(json!({"target_uuid":signin::UUID})).execute(&app.db).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let routes = collaborators::routes().with_state(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let token = signin::sign(&key, &signin::session("developer"));
    let people = app.http.get(format!("{site}/v1/people")).bearer_auth(token);
    let people: Value = people.send().await.unwrap().json().await.unwrap();
    assert_eq!(people["items"][0]["uuid"], "frank");
    assert_eq!(
        people["items"][0]["pfp_url"],
        format!("{origin}/v1/photos/a.png")
    );
    server.abort();
    let _ = server.await;
    accounts.abort();
    app.db.close().await;
    cleanup(stand_in, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn a_waiting_save_reaches_accounts_as_it_was_saved_and_is_shown_with_new_links() {
    let (mut app, mock, task, admin, name) = setup(504).await;
    Arc::get_mut(&mut app.config).unwrap().public_url = BACKEND.into();
    let creator = actor_fixture();
    let old: Interface = serde_json::from_value(listing("listed", &creator.uuid, OLD)).unwrap();
    let save = || {
        let (app, creator, old) = (app.clone(), creator.clone(), old.clone());
        async move {
            let (body, h) = (json!({"name":"fixture"}), headers());
            registry::mutate(
                &app, &creator, &h, "listed", "create", &body, old, true, false,
            )
            .await
        }
    };
    // The first try was saved with old links and got no answer.
    assert!(save().await.is_err());
    let first = mock.last_sync.lock().await.clone();
    assert!(first["logo_url"].as_str().unwrap().starts_with(OLD[0]));
    *mock.last_sync.lock().await = Value::Null;

    let photos = format!("{}/v1/photos/", app.config.accounts_url);
    let new = [&*format!("{BACKEND}/v1/"), &photos];
    let wanted: Interface = serde_json::from_value(listing("listed", &creator.uuid, new)).unwrap();
    let wanted = serde_json::to_value(wanted).unwrap();
    let finished = registry::resume_operation(&app, &creator, "listed", "resume-key")
        .await
        .unwrap();
    assert_eq!(
        *mock.last_sync.lock().await,
        first,
        "Accounts sees the same request"
    );
    assert_eq!(finished["interface"], wanted);
    assert_eq!(finished["interface_secret"], "local-test-secret");
    // Both ways to ask again give the same answer, and so does the interface itself.
    assert_eq!(save().await.unwrap(), finished);
    let again = registry::resume_operation(&app, &creator, "listed", "resume-key").await;
    assert_eq!(again.unwrap(), finished);
    let shown = load(&app, "listed").await.unwrap();
    assert_eq!(serde_json::to_value(shown).unwrap(), wanted);
    let saved: Value = sqlx::query_scalar("SELECT state FROM interfaces")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(saved, serde_json::to_value(&old).unwrap());
    cleanup(app, task, admin, name).await;
}
