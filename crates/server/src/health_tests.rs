//! What several servers with one database do: start, share timed work, and stop.
use super::*;
use crate::{recovery::acknowledge, tests::*};
use std::time::Duration;

/// The whole server, as `serve` runs it.
async fn start(app: &App) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let limiter = rate_limit::Limiter::new(app.db.clone(), vec![], None, None);
    let service =
        routes(app.clone(), limiter).into_make_service_with_connect_info::<std::net::SocketAddr>();
    let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    (url, task)
}
async fn ask(url: &str, path: &str) -> (u16, Value) {
    let response = reqwest::get(format!("{url}{path}")).await.unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn it_refuses_work_until_the_database_is_current() {
    let (db, admin, name) = empty_database().await;
    let app = app(db, "http://127.0.0.1:1").await;
    let (url, server) = start(&app).await;
    let old = json!({"status":"database_needs_migrate"});
    assert_eq!(ask(&url, "/healthz").await, (200, json!({"status":"ok"})));
    assert_eq!(ask(&url, "/health").await, (200, json!({"status":"ok"})));
    assert_eq!(ask(&url, "/readyz").await, (503, old));
    let (status, body) = ask(&url, "/v1/interfaces").await;
    assert_eq!((status, &body["error"]["code"]), (503, &json!("not_ready")));
    assert_eq!(ask(&url, "/health/ready").await.0, 200);
    // Several at once do the work once.
    let (one, two, three) = tokio::join!(
        migrate_database(&app.db),
        migrate_database(&app.db),
        migrate_database(&app.db)
    );
    one.and(two).and(three).unwrap();
    // The last answer counts for a second.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(ask(&url, "/readyz").await, (200, json!({"status":"ok"})));
    assert_eq!(ask(&url, "/v1/interfaces").await.0, 200);
    // A newer program was here. The older one can still run beside it, and `migrate` accepts it.
    sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES(9999,'newer',true,'',0)")
        .execute(&app.db).await.unwrap();
    assert_eq!(ask(&url, "/readyz").await.0, 200);
    migrate_database(&app.db).await.unwrap();

    // Within a second the database is not asked again: here it could not even answer.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let nowhere = PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
    assert_eq!(app.health.database(&app.db).await, "ok");
    assert_eq!(app.health.database(&nowhere).await, "ok");

    // When it stops, it says so, and asks its callers to connect again.
    let open = reqwest::get(format!("{url}/v1/interfaces")).await.unwrap();
    assert!(open.headers().get("connection").is_none());
    app.health.stop();
    let stopping = json!({"status":"stopping"});
    assert_eq!(ask(&url, "/readyz").await, (503, stopping));
    assert_eq!(ask(&url, "/healthz").await.0, 200);
    let last = reqwest::get(format!("{url}/v1/interfaces")).await.unwrap();
    assert_eq!(
        (last.status().as_u16(), &last.headers()["connection"]),
        (200, &"close".parse().unwrap())
    );
    assert!(!app.health.round(&app.db, std::future::pending()).await);
    server.abort();
    let _ = server.await;
    cleanup(app, tokio::spawn(async {}), admin, name).await;
}

#[tokio::test]
async fn without_a_database_it_runs_but_is_not_ready() {
    let db = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(300))
        .connect_lazy("postgres://unused@127.0.0.1:1/unused")
        .unwrap();
    let app = app(db, "http://127.0.0.1:1").await;
    let (url, server) = start(&app).await;
    let unavailable = json!({"status":"database_unavailable"});
    assert_eq!(ask(&url, "/healthz").await.0, 200);
    assert_eq!(ask(&url, "/readyz").await, (503, unavailable));
    assert_eq!(ask(&url, "/v1/interfaces").await.0, 503);
    // The platform asks more often than a visitor may.
    for _ in 0..150 {
        assert_eq!(ask(&url, "/healthz").await.0, 200);
    }
    server.abort();
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn several_servers_acknowledge_every_receipt_once() {
    let (mut app, _, task, admin, name) = setup(0).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bad = Uuid::from_u128(1);
    let accounts = {
        let seen = seen.clone();
        post(async move |Json(body): Json<Value>| {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let key: Uuid = body["key"].as_str().unwrap().parse().unwrap();
            seen.lock().unwrap().push(key);
            if key == bad {
                return Err(Error::new(503, "busy", "Not now"));
            }
            Ok(Json(json!({"ok":true})))
        })
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    Arc::get_mut(&mut app.config).unwrap().accounts_url =
        format!("http://{}", listener.local_addr().unwrap());
    let accounts = Router::new().route("/v1/internal/interfaces/sync/ack", accounts);
    let accounts = tokio::spawn(async move { axum::serve(listener, accounts).await.unwrap() });
    // The oldest one is refused. One has no answer yet, and one is acknowledged already.
    for n in 1..=12_u128 {
        sqlx::query("INSERT INTO operations(id,actor_uuid,key,request_hash,target_id,proposed_state,response_cipher,accounts_acknowledged,created_at) VALUES($1,'a',$2,'','listed','{}',$3,$4,now()-interval '1 hour'+$5*interval '1 second')")
            .bind(Uuid::from_u128(n)).bind(n.to_string()).bind((n != 11).then_some("sealed")).bind(n == 12).bind(n as i32)
            .execute(&app.db).await.unwrap();
    }
    let servers = [(); 3].map(|_| {
        let app = app.clone();
        tokio::spawn(async move { acknowledge(&app).await.unwrap_or(0) })
    });
    for server in servers {
        server.await.unwrap();
    }
    // The server that was refused stopped its round. In the next one only the refused one is left,
    // and it waits a few seconds so that it does not stand in the way of others.
    assert_eq!(acknowledge(&app).await.unwrap(), 0);
    let mut keys = seen.lock().unwrap().clone();
    keys.sort();
    let wanted: Vec<Uuid> = (1..=10).map(Uuid::from_u128).collect();
    assert_eq!(keys, wanted);
    let open: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM operations WHERE NOT accounts_acknowledged ORDER BY id")
            .fetch_all(&app.db)
            .await
            .unwrap();
    assert_eq!(open, [bad, Uuid::from_u128(11)]);
    accounts.abort();
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn a_saved_receipt_is_acknowledged_at_once() {
    let (app, _, task, admin, name) = setup(0).await;
    let timer = tokio::spawn(recovery::run(app.clone()));
    let actor = actor_fixture();
    let new = proposed(&actor);
    registry::mutate(
        &app,
        &actor,
        &headers(),
        &new.interface_id,
        "create",
        &json!({"name":"fixture"}),
        new.clone(),
        true,
        true,
    )
    .await
    .unwrap();
    // The timer alone would need five seconds.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let open: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM operations WHERE NOT accounts_acknowledged",
            )
            .fetch_one(&app.db)
            .await
            .unwrap();
            if open == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("acknowledged");
    app.health.stop();
    timer.await.unwrap();
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn an_idle_server_asks_the_database_rarely() {
    let (app, _, task, admin, name) = setup(0).await;
    let (queries, _guard) = Queries::count();
    // Time passes in steps of five seconds. In between, everything that is due gets done.
    let minutes = async |minutes: usize| {
        for _ in 0..12 * minutes {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(5)).await;
            tokio::time::resume();
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    };
    let clean_up = tokio::spawn(uploads::sweep_loop(app.clone()));
    let timer = tokio::spawn(recovery::run(app.clone()));
    minutes(1).await;
    queries.take();
    minutes(5).await;
    let now = queries.take() as f64 / 5.0;
    timer.abort();
    // The timer as it was before.
    let timer = tokio::spawn({
        let app = app.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                acknowledge(&app).await.unwrap();
            }
        }
    });
    minutes(5).await;
    let before = queries.take() as f64 / 5.0;
    println!("an idle server makes {before} queries a minute before, {now} now");
    assert!(now <= 8.0 && before > now, "{before} before, {now} now");
    timer.abort();
    clean_up.abort();
    cleanup(app, task, admin, name).await;
}
