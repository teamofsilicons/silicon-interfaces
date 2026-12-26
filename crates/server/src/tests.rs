use super::*;
use std::sync::atomic::{AtomicU16, Ordering};
#[derive(Clone)]
pub(crate) struct Upstream {
    pub failure: Arc<AtomicU16>,
    pub receipts: Arc<tokio::sync::Mutex<BTreeMap<String, Value>>>,
    pub last_sync: Arc<tokio::sync::Mutex<Value>>,
}
async fn sync(
    State(mock): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = headers["Idempotency-Key"].to_str().unwrap().to_owned();
    let failure = mock.failure.swap(0, Ordering::SeqCst);
    *mock.last_sync.lock().await = body.clone();
    if failure == 504 {
        return (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({"error":{"code":"dependency_unavailable"}})),
        )
            .into_response();
    }
    let value=mock.receipts.lock().await.entry(key).or_insert_with(||json!({"interface_id":body["interface_id"],"revision":body["revision"],"kind":body["kind"],"interface_secret":"local-test-secret"})).clone();
    if value == json!({"cancelled":true}) {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":{"code":"interface_sync_cancelled"}})),
        )
            .into_response();
    }
    if failure != 0 {
        return (StatusCode::from_u16(failure).unwrap(),Json(json!({"error":{"code":if failure==409{"idempotency_result_unavailable"}else{"dependency_unavailable"},"message":"Simulated lost result"}}))).into_response();
    }
    Json(value).into_response()
}
async fn reconcile_sync(
    State(mock): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = headers["Idempotency-Key"].to_str().unwrap().to_owned();
    let mut receipts = mock.receipts.lock().await;
    let status = match receipts.get(&key) {
        Some(value) if *value == json!({"cancelled":true}) => "cancelled",
        Some(_) => "committed",
        None => {
            receipts.insert(key, json!({"cancelled":true}));
            "cancelled"
        }
    };
    Json(json!({"status":status,"revision":body["revision"]})).into_response()
}
pub(crate) async fn setup(
    failure: u16,
) -> (App, Upstream, tokio::task::JoinHandle<()>, PgPool, String) {
    let admin_url = std::env::var("INTERFACES_TEST_ADMIN_URL")
        .expect("set INTERFACES_TEST_ADMIN_URL to isolated local PostgreSQL");
    let admin = PgPool::connect(&admin_url).await.unwrap();
    let name = format!("interfaces_test_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .unwrap();
    let mut url = url::Url::parse(&admin_url).unwrap();
    url.set_path(&name);
    let db = PgPool::connect(url.as_str()).await.unwrap();
    sqlx::migrate!("../../migrations").run(&db).await.unwrap();
    let mock = Upstream {
        failure: Arc::new(AtomicU16::new(failure)),
        receipts: Default::default(),
        last_sync: Default::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/v1/internal/interfaces/sync", post(sync))
        .route(
            "/v1/internal/interfaces/sync/reconcile",
            post(reconcile_sync),
        )
        .with_state(mock.clone());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let app = app(db, &origin);
    (app, mock, task, admin, name)
}
/// The server's own state, with Accounts at `origin`.
pub(crate) fn app(db: PgPool, origin: &str) -> App {
    App {
        db,
        accounts: AccountsClient::new(origin).unwrap(),
        issuer: Default::default(),
        http: reqwest::Client::new(),
        config: Arc::new(Config {
            organizations_url: None,
            allow_local_urls: true,
            accounts_url: origin.into(),
            internal_token: "test-only".into(),
            cells_link_token: Some("test-only-cells-link-token-32-bytes".into()),
            public_url: "http://localhost".into(),
            data_dir: std::env::temp_dir(),
            upload_quota_bytes: 1024 * 1024 * 1024,
            upload_concurrency: 4,
            upload_timeout: std::time::Duration::from_secs(60),
        }),
        cipher: Arc::new(Aes256Gcm::new(&[7u8; 32].into())),
    }
}
pub(crate) fn actor_fixture() -> Account {
    Account {
        publishing: Default::default(),
        publishing_error: None,
        app_audience: String::new(),
        uuid: Uuid::new_v4().to_string(),
        id: "c:fixture".into(),
        display_name: "Fixture".into(),
        pfp_url: None,
    }
}
pub(crate) fn proposed(a: &Account) -> Interface {
    serde_json::from_value(json!({"interface_id":"recovery-fixture","name":"Recovery fixture","app_ids":["dm"],"creators":[a],"revision":1})).unwrap()
}
pub(crate) fn headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("Idempotency-Key", "test-request".parse().unwrap());
    h
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn service_unlink_reconciles_exact_pending_link_and_fences_stale_retry() {
    for failure in [503, 504] {
        let (app, mock, task, admin, name) = setup(0).await;
        let actor = actor_fixture();
        let initial = proposed(&actor);
        let mut create = HeaderMap::new();
        create.insert("Idempotency-Key", "create-fixture".parse().unwrap());
        registry::mutate(
            &app,
            &actor,
            &create,
            &initial.interface_id,
            "create",
            &json!({"name":"fixture"}),
            initial.clone(),
            true,
            false,
        )
        .await
        .unwrap();
        let callback = "https://one.cells.example/interface-auth/callback";
        let mut link = initial.clone();
        link.revision += 1;
        link.redirect_uris.push(callback.into());
        link.cell_broker = Some(CellBroker {
            cell_id: "one".into(),
            callback_url: callback.into(),
            generation: 1,
            active: true,
        });
        let mut original = HeaderMap::new();
        original.insert("Idempotency-Key", "original-cells-link".parse().unwrap());
        let original_body =
            json!({"cell_id":"one","callback_url":callback,"generation":1,"allowed_origins":[]});
        mock.failure.store(failure, Ordering::SeqCst);
        assert!(
            registry::mutate(
                &app,
                &actor,
                &original,
                &link.interface_id,
                "cells_link",
                &original_body,
                link.clone(),
                false,
                false
            )
            .await
            .is_err()
        );
        let op: Uuid =
            sqlx::query_scalar("SELECT pending_operation FROM interfaces WHERE interface_id=$1")
                .bind(&link.interface_id)
                .fetch_one(&app.db)
                .await
                .unwrap();
        // Service-only unlink does not need the original creator's bearer.
        let mut unlink = HeaderMap::new();
        unlink.insert("Idempotency-Key", "cleanup".parse().unwrap());
        unlink.insert(
            "x-cells-service-authorization",
            "Bearer test-only-cells-link-token-32-bytes"
                .parse()
                .unwrap(),
        );
        let body = json!({"cell_id":"one","callback_url":callback,"current_generation":1,"tombstone_generation":2});
        let result = registry::cells_unlink(
            State(app.clone()),
            Path(link.interface_id.clone()),
            unlink,
            Json(body),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(result["status"], "unlinked");
        let current = load(&app, &link.interface_id).await.unwrap();
        assert_eq!(current.cell_broker.as_ref().unwrap().generation, 2);
        assert!(!current.cell_broker.as_ref().unwrap().active);
        if failure == 504 {
            assert_eq!(
                mock.receipts.lock().await.get(&op.to_string()),
                Some(&json!({"cancelled":true}))
            );
            let stale = registry::mutate(
                &app,
                &actor,
                &original,
                &link.interface_id,
                "cells_link",
                &original_body,
                link.clone(),
                false,
                false,
            )
            .await
            .unwrap_err();
            assert_eq!(stale.status, StatusCode::CONFLICT);
        }
        cleanup(app, task, admin, name).await;
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn newer_selection_recovers_only_older_pending_cell_link() {
    for failure in [503, 504] {
        let (app, mock, task, admin, name) = setup(0).await;
        let actor = actor_fixture();
        let initial = proposed(&actor);
        let mut create = HeaderMap::new();
        create.insert("Idempotency-Key", "create-fixture".parse().unwrap());
        registry::mutate(
            &app,
            &actor,
            &create,
            &initial.interface_id,
            "create",
            &json!({"name":"fixture"}),
            initial.clone(),
            true,
            false,
        )
        .await
        .unwrap();
        let mut old = initial.clone();
        old.revision += 1;
        let old_callback = "https://one.cells.example/interface-auth/callback";
        old.redirect_uris.push(old_callback.into());
        old.cell_broker = Some(CellBroker {
            cell_id: "one".into(),
            callback_url: old_callback.into(),
            generation: 1,
            active: true,
        });
        let mut first = HeaderMap::new();
        first.insert("Idempotency-Key", "old-link".parse().unwrap());
        let body = json!({"cell_id":"one","callback_url":old_callback,"generation":1});
        mock.failure.store(failure, Ordering::SeqCst);
        assert!(
            registry::mutate(
                &app,
                &actor,
                &first,
                &old.interface_id,
                "cells_link",
                &body,
                old.clone(),
                false,
                false
            )
            .await
            .is_err()
        );
        // Same/lower generations never trigger cancellation or recovery.
        registry::reconcile_older_pending_cell_link(&app, &old.interface_id, 1)
            .await
            .unwrap();
        let pending: bool = sqlx::query_scalar(
            "SELECT pending_operation IS NOT NULL FROM interfaces WHERE interface_id=$1",
        )
        .bind(&old.interface_id)
        .fetch_one(&app.db)
        .await
        .unwrap();
        assert!(pending);
        registry::reconcile_older_pending_cell_link(&app, &old.interface_id, 2)
            .await
            .unwrap();
        let mut next = load(&app, &old.interface_id).await.unwrap();
        next.revision += 1;
        let callback = "https://two.cells.example/interface-auth/callback";
        next.redirect_uris.push(callback.into());
        next.cell_broker = Some(CellBroker {
            cell_id: "two".into(),
            callback_url: callback.into(),
            generation: 2,
            active: true,
        });
        let mut second = HeaderMap::new();
        second.insert("Idempotency-Key", "new-link".parse().unwrap());
        registry::mutate(
            &app,
            &actor,
            &second,
            &next.interface_id,
            "cells_link",
            &json!({"cell_id":"two","callback_url":callback,"generation":2}),
            next.clone(),
            false,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            load(&app, &next.interface_id)
                .await
                .unwrap()
                .cell_broker
                .unwrap()
                .cell_id,
            "two"
        );
        if failure == 504 {
            assert_eq!(
                registry::mutate(
                    &app,
                    &actor,
                    &first,
                    &old.interface_id,
                    "cells_link",
                    &body,
                    old.clone(),
                    false,
                    false
                )
                .await
                .unwrap_err()
                .status,
                StatusCode::CONFLICT
            );
        }
        cleanup(app, task, admin, name).await;
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn unlink_rejection_retains_exact_pending_operation_for_retry() {
    let (app, mock, task, admin, name) = setup(0).await;
    let actor = actor_fixture();
    let callback = "https://one.cells.example/interface-auth/callback";
    let mut initial = proposed(&actor);
    initial.redirect_uris.push(callback.into());
    initial.cell_broker = Some(CellBroker {
        cell_id: "one".into(),
        callback_url: callback.into(),
        generation: 1,
        active: true,
    });
    registry::mutate(
        &app,
        &actor,
        &headers(),
        &initial.interface_id,
        "create",
        &json!({"name":"fixture"}),
        initial.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    let mut unlink = HeaderMap::new();
    unlink.insert("Idempotency-Key", "cleanup-rejection".parse().unwrap());
    unlink.insert(
        "x-cells-service-authorization",
        "Bearer test-only-cells-link-token-32-bytes"
            .parse()
            .unwrap(),
    );
    let body = json!({"cell_id":"one","callback_url":callback,"current_generation":1,"tombstone_generation":2});
    // The mock records the effect before returning 403, representing an
    // uncertain earlier success followed by a rejected retry.
    mock.failure.store(403, Ordering::SeqCst);
    assert!(
        registry::cells_unlink(
            State(app.clone()),
            Path(initial.interface_id.clone()),
            unlink.clone(),
            Json(body.clone())
        )
        .await
        .is_err()
    );
    let pending: Uuid =
        sqlx::query_scalar("SELECT pending_operation FROM interfaces WHERE interface_id=$1")
            .bind(&initial.interface_id)
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert!(
        mock.receipts
            .lock()
            .await
            .contains_key(&pending.to_string())
    );
    let result = registry::cells_unlink(
        State(app.clone()),
        Path(initial.interface_id.clone()),
        unlink,
        Json(body),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(result["status"], "unlinked");
    assert_eq!(mock.receipts.lock().await.len(), 2); // creation plus one unlink operation
    cleanup(app, task, admin, name).await;
}
pub(crate) async fn cleanup(
    app: App,
    task: tokio::task::JoinHandle<()>,
    admin: PgPool,
    name: String,
) {
    task.abort();
    app.db.close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn cell_unlink_recovers_uncertain_sync_and_cannot_remove_newer_binding() {
    let (app, mock, task, admin, name) = setup(0).await;
    let actor = actor_fixture();
    let callback = "https://one.cells.example/interface-auth/callback";
    let mut i = proposed(&actor);
    i.redirect_uris.push(callback.into());
    i.cell_broker = Some(CellBroker {
        cell_id: "one".into(),
        callback_url: callback.into(),
        generation: 1,
        active: true,
    });
    registry::mutate(
        &app,
        &actor,
        &headers(),
        &i.interface_id,
        "create",
        &json!({"name":"fixture"}),
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    let mut h = HeaderMap::new();
    h.insert("Idempotency-Key", "unlink-operation".parse().unwrap());
    let body = json!({"cell_id":"one","callback_url":callback,"current_generation":1,"tombstone_generation":2});
    assert_eq!(
        registry::cells_unlink(
            State(app.clone()),
            Path(i.interface_id.clone()),
            h.clone(),
            Json(body.clone())
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::FORBIDDEN
    );
    h.insert(
        "x-cells-service-authorization",
        "Bearer test-only-cells-link-token-32-bytes"
            .parse()
            .unwrap(),
    );
    mock.failure.store(503, Ordering::SeqCst);
    assert_eq!(
        registry::cells_unlink(
            State(app.clone()),
            Path(i.interface_id.clone()),
            h.clone(),
            Json(body.clone())
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let unlinked = registry::cells_unlink(
        State(app.clone()),
        Path(i.interface_id.clone()),
        h.clone(),
        Json(body.clone()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(unlinked["status"], "unlinked");
    assert_eq!(
        registry::cells_unlink(
            State(app.clone()),
            Path(i.interface_id.clone()),
            h.clone(),
            Json(body.clone())
        )
        .await
        .unwrap()
        .0,
        unlinked
    );
    let mut newer = load(&app, &i.interface_id).await.unwrap();
    assert!(!newer.cell_broker.as_ref().unwrap().active);
    newer.revision += 1;
    newer
        .redirect_uris
        .push("https://two.cells.example/interface-auth/callback".into());
    newer.cell_broker = Some(CellBroker {
        cell_id: "two".into(),
        callback_url: "https://two.cells.example/interface-auth/callback".into(),
        generation: 3,
        active: true,
    });
    let mut next_headers = HeaderMap::new();
    next_headers.insert("Idempotency-Key", "select-newer".parse().unwrap());
    registry::mutate(
        &app,
        &actor,
        &next_headers,
        &newer.interface_id,
        "cells_link",
        &json!({"selection":"two"}),
        newer.clone(),
        false,
        false,
    )
    .await
    .unwrap();
    h.insert("Idempotency-Key", "unlink-stale-retry".parse().unwrap());
    assert_eq!(
        registry::cells_unlink(
            State(app.clone()),
            Path(i.interface_id.clone()),
            h,
            Json(body)
        )
        .await
        .unwrap()
        .0["status"],
        "superseded"
    );
    assert_eq!(
        load(&app, &i.interface_id)
            .await
            .unwrap()
            .cell_broker
            .unwrap()
            .cell_id,
        "two"
    );
    // Cleanup can arrive before the first link. It must still synchronize a
    // tombstone, otherwise that delayed link could later become current.
    let mut never_linked = proposed(&actor);
    never_linked.interface_id = "never-linked".into();
    let mut create = HeaderMap::new();
    create.insert("Idempotency-Key", "create-never-linked".parse().unwrap());
    registry::mutate(
        &app,
        &actor,
        &create,
        &never_linked.interface_id,
        "create",
        &json!({"name":"never"}),
        never_linked.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    let mut unlink = HeaderMap::new();
    unlink.insert("Idempotency-Key", "unlink-never-linked".parse().unwrap());
    unlink.insert(
        "x-cells-service-authorization",
        "Bearer test-only-cells-link-token-32-bytes"
            .parse()
            .unwrap(),
    );
    let body = json!({"cell_id":"one","callback_url":callback,"current_generation":1,"tombstone_generation":2});
    assert_eq!(
        registry::cells_unlink(
            State(app.clone()),
            Path(never_linked.interface_id.clone()),
            unlink,
            Json(body)
        )
        .await
        .unwrap()
        .0["status"],
        "unlinked"
    );
    let saved = load(&app, &never_linked.interface_id)
        .await
        .unwrap()
        .cell_broker
        .unwrap();
    assert!(!saved.active);
    assert_eq!(saved.generation, 2);
    let delayed = CellBroker {
        cell_id: "one".into(),
        callback_url: callback.into(),
        generation: 1,
        active: true,
    };
    assert!(!delayed.succeeds(Some(&saved)));
    cleanup(app, task, admin, name).await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn lost_upstream_result_recovers_exact_secret_without_duplicate_effect() {
    let (app, mock, task, admin, name) = setup(503).await;
    let a = actor_fixture();
    let h = headers();
    let i = proposed(&a);
    let body = json!({"name":"Recovery fixture"});
    let first = registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &body,
        i.clone(),
        true,
        false,
    )
    .await;
    assert_eq!(first.unwrap_err().status, StatusCode::SERVICE_UNAVAILABLE);
    let pending: bool = sqlx::query_scalar("SELECT pending_operation IS NOT NULL FROM interfaces")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert!(pending);
    let result = registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &body,
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!(result["interface_secret"], "local-test-secret");
    let replay = registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &body,
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!(result, replay);
    assert_eq!(mock.receipts.lock().await.len(), 1);
    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(events, 1);
    let conflict = registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &json!({"name":"Different"}),
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    cleanup(app, task, admin, name).await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn uncertain_secret_receipt_does_not_delete_registry_reservation() {
    let (app, _, task, admin, name) = setup(409).await;
    let a = actor_fixture();
    let i = proposed(&a);
    let h = headers();
    let b = json!({});
    let e = registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &b,
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "idempotency_result_unavailable");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM interfaces WHERE pending_operation IS NOT NULL")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(count, 1);
    registry::mutate(
        &app,
        &a,
        &h,
        &i.interface_id,
        "create",
        &b,
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn resume_replays_secret_after_pending_pointer_clears_and_later_updates() {
    let (app, mock, task, admin, name) = setup(503).await;
    let a = actor_fixture();
    let i = proposed(&a);
    let original = registry::mutate(
        &app,
        &a,
        &headers(),
        &i.interface_id,
        "create",
        &json!({}),
        i.clone(),
        true,
        false,
    )
    .await;
    assert_eq!(
        original.unwrap_err().status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let co_creator = actor_fixture();
    let mut shared = i.clone();
    shared.creators.push(co_creator.clone());
    sqlx::query("UPDATE interfaces SET state=$1")
        .bind(serde_json::to_value(shared).unwrap())
        .execute(&app.db)
        .await
        .unwrap();
    let forbidden = registry::resume_operation(&app, &co_creator, &i.interface_id, "other-resume")
        .await
        .unwrap_err();
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    let saved = registry::resume_operation(&app, &a, &i.interface_id, "resume-key")
        .await
        .unwrap();
    assert_eq!(saved["interface_secret"], "local-test-secret");
    // The client lost the successful response; the pending pointer is already gone.
    let replay = registry::resume_operation(&app, &a, &i.interface_id, "resume-key")
        .await
        .unwrap();
    assert_eq!(saved, replay);
    assert_eq!(mock.receipts.lock().await.len(), 1);
    let mut changed = i.clone();
    changed.revision += 1;
    changed.name = "A later edit".into();
    let mut update_headers = headers();
    update_headers.insert("Idempotency-Key", "later-save".parse().unwrap());
    registry::mutate(
        &app,
        &a,
        &update_headers,
        &i.interface_id,
        "update",
        &json!({"name":"A later edit"}),
        changed,
        false,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        saved,
        registry::resume_operation(&app, &a, &i.interface_id, "resume-key")
            .await
            .unwrap()
    );
    assert_eq!(
        load(&app, &i.interface_id).await.unwrap().name,
        "A later edit"
    );
    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(events, 2);
    // Serialize a cached secret replay with a creator departure. The replay must
    // wait for the current ownership decision, rather than read the old MVCC row.
    let mut departing = load(&app, &i.interface_id).await.unwrap();
    departing.creators = vec![co_creator];
    let mut departure = app.db.begin().await.unwrap();
    sqlx::query("UPDATE interfaces SET state=$1 WHERE interface_id=$2")
        .bind(serde_json::to_value(departing).unwrap())
        .bind(&i.interface_id)
        .execute(&mut *departure)
        .await
        .unwrap();
    let replay_app = app.clone();
    let replay_actor = a.clone();
    let replay_id = i.interface_id.clone();
    let mut concurrent = tokio::spawn(async move {
        registry::resume_operation(&replay_app, &replay_actor, &replay_id, "resume-key").await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut concurrent)
            .await
            .is_err()
    );
    departure.commit().await.unwrap();
    assert_eq!(
        concurrent.await.unwrap().unwrap_err().status,
        StatusCode::FORBIDDEN
    );
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn upload_quota_and_slots_are_enforced_across_concurrent_requests() {
    let (mut app, _, task, admin, name) = setup(0).await;
    let config = Arc::get_mut(&mut app.config).unwrap();
    config.upload_quota_bytes = 100;
    config.upload_concurrency = 4;
    let (one, two) = tokio::join!(
        uploads::reserve(&app, Uuid::new_v4(), 70),
        uploads::reserve(&app, Uuid::new_v4(), 70),
    );
    assert_eq!([one.is_ok(), two.is_ok()].iter().filter(|&&v| v).count(), 1);
    assert_eq!(
        one.err().or_else(|| two.err()).unwrap().status,
        StatusCode::INSUFFICIENT_STORAGE
    );
    sqlx::query("DELETE FROM upload_reservations")
        .execute(&app.db)
        .await
        .unwrap();
    Arc::get_mut(&mut app.config).unwrap().upload_concurrency = 1;
    let first = uploads::reserve(&app, Uuid::new_v4(), 20).await.unwrap();
    assert_eq!(
        uploads::reserve(&app, Uuid::new_v4(), 20)
            .await
            .unwrap_err()
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    sqlx::query("UPDATE upload_reservations SET active=false WHERE id=$1")
        .bind(first)
        .execute(&app.db)
        .await
        .unwrap();
    // Finished/failed streams no longer hold a concurrency slot, but their
    // bytes remain counted until their staged data has been cleaned up.
    assert!(uploads::reserve(&app, Uuid::new_v4(), 80).await.is_ok());
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn upload_cleanup_preserves_committed_and_live_files() {
    let (mut app, _, task, admin, name) = setup(0).await;
    let dir = std::env::temp_dir().join(format!("interfaces-upload-test-{}", Uuid::new_v4()));
    tokio::fs::create_dir(&dir).await.unwrap();
    Arc::get_mut(&mut app.config).unwrap().data_dir = dir.clone();
    let creator = actor_fixture();
    let interface = proposed(&creator);
    sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES($1,$2,1)")
        .bind(&interface.interface_id)
        .bind(serde_json::to_value(&interface).unwrap())
        .execute(&app.db)
        .await
        .unwrap();
    let committed = Uuid::new_v4();
    tokio::fs::write(dir.join(committed.to_string()), b"committed")
        .await
        .unwrap();
    sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path) VALUES($1,$2,'file','application/octet-stream','release',9,'hash',$3)")
        .bind(committed).bind(&interface.interface_id).bind(dir.join(committed.to_string()).to_string_lossy().as_ref()).execute(&app.db).await.unwrap();
    let old = uploads::reserve(&app, committed, 20).await.unwrap();
    tokio::fs::write(dir.join(format!("{old}.part")), b"stale")
        .await
        .unwrap();
    let orphan = Uuid::new_v4();
    let orphan_reservation = uploads::reserve(&app, orphan, 20).await.unwrap();
    tokio::fs::write(dir.join(orphan.to_string()), b"orphan")
        .await
        .unwrap();
    tokio::fs::write(dir.join(format!("{orphan_reservation}.part")), b"stale")
        .await
        .unwrap();
    let live_id = Uuid::new_v4();
    let expired = uploads::reserve(&app, live_id, 20).await.unwrap();
    let active = uploads::reserve(&app, live_id, 20).await.unwrap();
    tokio::fs::write(dir.join(live_id.to_string()), b"live")
        .await
        .unwrap();
    tokio::fs::write(dir.join(format!("{active}.part")), b"active")
        .await
        .unwrap();
    sqlx::query(
        "UPDATE upload_reservations SET expires_at=now()-interval '1 second' WHERE id=ANY($1)",
    )
    .bind(vec![old, orphan_reservation, expired])
    .execute(&app.db)
    .await
    .unwrap();
    uploads::sweep_expired(&app).await.unwrap();
    assert_eq!(
        tokio::fs::read(dir.join(committed.to_string()))
            .await
            .unwrap(),
        b"committed"
    );
    assert!(!dir.join(orphan.to_string()).exists());
    assert!(!dir.join(format!("{old}.part")).exists());
    assert!(!dir.join(format!("{orphan_reservation}.part")).exists());
    assert_eq!(
        tokio::fs::read(dir.join(live_id.to_string()))
            .await
            .unwrap(),
        b"live"
    );
    assert_eq!(
        tokio::fs::read(dir.join(format!("{active}.part")))
            .await
            .unwrap(),
        b"active"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM upload_reservations")
            .fetch_one(&app.db)
            .await
            .unwrap(),
        1
    );
    tokio::fs::remove_dir_all(&dir).await.unwrap();
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
async fn upload_stream_enforces_reserved_bytes_and_deadline() {
    let path = std::env::temp_dir().join(format!("interfaces-stream-test-{}", Uuid::new_v4()));
    let too_large = uploads::write_file(&path, axum::body::Body::from("12345"), 4)
        .await
        .unwrap_err();
    assert_eq!(too_large.status, StatusCode::PAYLOAD_TOO_LARGE);
    tokio::fs::remove_file(&path).await.unwrap();
    let stalled = axum::body::Body::from_stream(futures_util::stream::pending::<
        std::result::Result<Vec<u8>, std::io::Error>,
    >());
    let timed = uploads::before_deadline(
        std::time::Duration::from_millis(25),
        uploads::write_file(&path, stalled, 4),
    )
    .await
    .unwrap_err();
    assert_eq!(timed.status, StatusCode::REQUEST_TIMEOUT);
    let _ = tokio::fs::remove_file(&path).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn public_catalog_filters_drafts_and_paginates_literal_search() {
    let (app, _, task, admin, name) = setup(0).await;
    let creator = actor_fixture();
    for n in 0..55 {
        let mut item = proposed(&creator);
        item.interface_id = format!("catalog-{n:02}");
        item.name = if n == 2 {
            "Has 100% focus".into()
        } else {
            format!("Catalog {n:02}")
        };
        item.description = if n == 3 {
            "A Needle in the description".into()
        } else {
            "Published fixture".into()
        };
        item.published = n != 0;
        sqlx::query(
            "INSERT INTO interfaces(interface_id,state,revision,updated_at) VALUES($1,$2,1,now())",
        )
        .bind(&item.interface_id)
        .bind(serde_json::to_value(&item).unwrap())
        .execute(&app.db)
        .await
        .unwrap();
    }
    let result = |query: BTreeMap<String, String>| {
        registry::list(State(app.clone()), HeaderMap::new(), Query(query))
    };
    let Json(first) = result(BTreeMap::new()).await.unwrap();
    assert_eq!(first["interfaces"].as_array().unwrap().len(), 50);
    assert_eq!(first["pagination"]["has_more"], true);
    assert!(
        !first["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["interface_id"] == "catalog-00")
    );
    let Json(second) = result(BTreeMap::from([
        ("limit".into(), "50".into()),
        ("offset".into(), "50".into()),
    ]))
    .await
    .unwrap();
    assert_eq!(second["interfaces"].as_array().unwrap().len(), 4);
    assert_eq!(second["pagination"]["has_more"], false);
    assert!(!second["interfaces"].as_array().unwrap().iter().any(|x| {
        first["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|y| x["interface_id"] == y["interface_id"])
    }));
    let Json(search) = result(BTreeMap::from([("q".into(), "NEEDLE".into())]))
        .await
        .unwrap();
    assert_eq!(search["interfaces"].as_array().unwrap().len(), 1);
    assert_eq!(search["interfaces"][0]["interface_id"], "catalog-03");
    let Json(literal) = result(BTreeMap::from([("q".into(), "%".into())]))
        .await
        .unwrap();
    assert_eq!(literal["interfaces"].as_array().unwrap().len(), 1);
    assert_eq!(literal["interfaces"][0]["interface_id"], "catalog-02");
    assert_eq!(
        result(BTreeMap::from([("limit".into(), "101".into())]))
            .await
            .unwrap_err()
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        result(BTreeMap::from([("offset".into(), "100001".into())]))
            .await
            .unwrap_err()
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with INTERFACES_TEST_ADMIN_URL and --ignored"]
async fn organization_drafts_do_not_leak_credentials_and_replays_recheck_roles() {
    let (app, mock, task, admin, name) = setup(0).await;
    let mut author = actor_fixture();
    author.publishing=serde_json::from_value(json!({"account_uuid":author.uuid,"organizations":[{"org_id":"example","name":"Example","admin":false,"teams":["drafts"],"permissions":{"interfaces":["create"]}}]})).unwrap();
    let mut i = proposed(&author);
    i.organization_id = Some("example".into());
    i.organization_name = Some("Example".into());
    i.organization_access = ResourcePolicy::for_creator(&author.uuid);
    i.visibility = "private".into();
    i.created_by = Some(author.uuid.clone());
    let request = json!({"organization_id":"example"});
    let h = headers();
    let result = registry::mutate(
        &app,
        &author,
        &h,
        &i.interface_id,
        "create",
        &request,
        i.clone(),
        true,
        false,
    )
    .await
    .unwrap();
    assert!(result.get("interface_secret").is_none());
    assert!(i.permits(&author, Permission::Edit));
    assert!(!i.permits(&author, Permission::Publish));
    let mut published = i.clone();
    published.revision += 1;
    published.published = true;
    assert_eq!(
        registry::mutate(
            &app,
            &author,
            &h,
            &i.interface_id,
            "publish",
            &json!({}),
            published.clone(),
            false,
            false
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::FORBIDDEN
    );
    let mut member = actor_fixture();
    member.publishing=serde_json::from_value(json!({"account_uuid":member.uuid,"organizations":[{"org_id":"example","name":"Example","admin":false,"teams":[],"permissions":{"interfaces":[]}}]})).unwrap();
    assert!(!i.visible(Some(&member)));
    assert!(published.visible(Some(&member)));
    assert!(!published.visible(None));
    published.organization_access.audience.exclude.insert(
        silicon_publishing_policy::Subject::Account(member.uuid.clone()),
    );
    assert!(!published.visible(Some(&member)));
    author.publishing.organizations.clear();
    assert_eq!(
        registry::mutate(
            &app,
            &author,
            &h,
            &i.interface_id,
            "create",
            &request,
            i.clone(),
            true,
            false
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(mock.receipts.lock().await.len(), 1);
    cleanup(app, task, admin, name).await;
}
