//! Uploads and downloads through the real routes, with a stand-in for S3.
use super::*;
use crate::{
    signin_tests as signin,
    tests::*,
    uploads::{before_deadline, object, received, reserve, sweep_expired},
};
use axum::body::Body;
use bytes::Bytes;
use futures_util::stream;
use std::time::Duration;

const NEEDS: &str = "/v1/interfaces/recovery-fixture/uploads";

pub(crate) struct Site {
    pub app: App,
    url: String,
    token: String,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    stand_in: Option<(App, tokio::task::JoinHandle<()>, PgPool, String)>,
}
impl Site {
    /// A server with one interface whose creator is signed in.
    pub async fn new() -> Self {
        let (stand_in, _, task, admin, name) = setup(0).await;
        let key = signin::key();
        let (mut app, _, accounts) = signin::accounts(&key, stand_in.db.clone()).await;
        app.files = stand_in.files.clone();
        let mut creator = actor_fixture();
        creator.uuid = signin::UUID.into();
        sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES($1,$2,1)")
            .bind("recovery-fixture")
            .bind(serde_json::to_value(proposed(&creator)).unwrap())
            .execute(&app.db)
            .await
            .unwrap();
        let files = app.files.clone();
        let mut site = Self {
            app,
            url: String::new(),
            token: signin::sign(&key, &signin::session("silicon-interfaces")),
            tasks: vec![accounts],
            stand_in: Some((stand_in, task, admin, name)),
        };
        site.serve(files).await;
        site
    }
    /// Starts a server that keeps its files there. From now on, this one is asked.
    pub async fn serve(&mut self, files: files::Files) {
        self.app.files = files;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        self.url = format!("http://{}", listener.local_addr().unwrap());
        let routes = uploads::routes().with_state(self.app.clone());
        self.tasks.push(tokio::spawn(async move {
            axum::serve(listener, routes).await.unwrap()
        }));
    }
    async fn send(
        &self,
        key: &str,
        name: &str,
        kind: &str,
        body: impl Into<reqwest::Body>,
    ) -> reqwest::Result<(u16, Value)> {
        let category = if kind.starts_with("image/") {
            "image"
        } else {
            "release"
        };
        let response = reqwest::Client::new()
            .post(format!("{}{NEEDS}?category={category}", self.url))
            .bearer_auth(&self.token)
            .header("Idempotency-Key", key)
            .header("X-Filename", name)
            .header("Content-Type", kind)
            .body(body)
            .send()
            .await?;
        Ok((response.status().as_u16(), response.json().await?))
    }
    pub async fn upload(&self, key: &str, body: Vec<u8>) -> (u16, Value) {
        self.send(key, "file.zip", "application/zip", body)
            .await
            .unwrap()
    }
    pub async fn get(&self, upload: &Value) -> reqwest::Response {
        let url = format!("{}{NEEDS}/{}", self.url, upload["id"].as_str().unwrap());
        let request = reqwest::Client::new().get(url).bearer_auth(&self.token);
        request.send().await.unwrap()
    }
    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
    async fn active(&self) -> i64 {
        self.count("SELECT count(*) FROM upload_reservations WHERE active")
            .await
    }
    /// The names of all objects, and the number of unfinished ones.
    pub async fn stored(&self) -> (Vec<String>, usize) {
        let files = &self.app.files;
        let list = files.s3.list_objects_v2().bucket(&files.bucket);
        let list = list.send().await.unwrap();
        let open = files.s3.list_multipart_uploads().bucket(&files.bucket);
        let open = open.send().await.unwrap();
        (
            list.contents()
                .iter()
                .map(|o| o.key().unwrap().to_owned())
                .collect(),
            open.uploads().len(),
        )
    }
    /// As if the time to clean up had come.
    pub async fn sweep(&self) -> usize {
        sqlx::query(
            "UPDATE upload_reservations SET expires_at=now()-interval '1 second' WHERE NOT active",
        )
        .execute(&self.app.db)
        .await
        .unwrap();
        sweep_expired(&self.app).await.unwrap()
    }
    pub async fn end(mut self) {
        for task in &self.tasks {
            task.abort();
        }
        let (stand_in, task, admin, name) = self.stand_in.take().unwrap();
        self.app.db.close().await;
        cleanup(stand_in, task, admin, name).await;
    }
}
pub(crate) fn bytes(size: usize) -> Vec<u8> {
    (0..size).map(|n| (n / 7) as u8 ^ (n >> 13) as u8).collect()
}
/// A body that is sent piece by piece, when the test says so.
fn by_hand() -> (
    tokio::sync::mpsc::Sender<std::io::Result<Bytes>>,
    reqwest::Body,
) {
    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    let body = stream::unfold(receiver, |mut r| async { r.recv().await.map(|b| (b, r)) });
    (sender, reqwest::Body::wrap_stream(body))
}
async fn wait_for(what: &str, mut ready: impl AsyncFnMut() -> bool) {
    for _ in 0..100 {
        if ready().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what}: not within five seconds");
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn files_come_back_as_they_were_sent() {
    let site = Site::new().await;
    // One small file, one of exactly one part, and one that ends in the middle of a part.
    for (n, size) in [1, 8 * 1024 * 1024, 20 * 1024 * 1024 + 3]
        .into_iter()
        .enumerate()
    {
        let (status, answer) = site.upload(&format!("key-{n}"), bytes(size)).await;
        assert_eq!(status, 200, "{answer}");
        let upload = &answer["upload"];
        assert_eq!(upload["size"], size);
        assert_eq!(
            upload["sha256"],
            format!("{:x}", Sha256::digest(bytes(size)))
        );
        let file = site.get(upload).await;
        assert_eq!(file.status(), 200);
        for (header, value) in [
            ("content-type", "application/octet-stream"),
            (
                "content-disposition",
                "attachment; filename*=UTF-8''file.zip",
            ),
            ("content-length", &size.to_string()),
            ("cache-control", "private, no-cache"),
            ("x-content-type-options", "nosniff"),
            ("content-security-policy", "default-src 'none'; sandbox"),
        ] {
            assert_eq!(file.headers()[header], value);
        }
        assert!(file.bytes().await.unwrap() == bytes(size), "{size} bytes");
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let (status, answer) = site
        .send(
            "image",
            "%F0%9F%A5%94+1%2B2%2A.png",
            "image/png",
            png.clone(),
        )
        .await
        .unwrap();
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["upload"]["filename"], "🥔 1+2*.png");
    let file = site.get(&answer["upload"]).await;
    assert_eq!(file.headers()["content-type"], "image/png");
    assert_eq!(
        file.headers()["content-disposition"],
        "inline; filename*=UTF-8''%F0%9F%A5%94%201%2B2%2A.png"
    );
    assert!(file.bytes().await.unwrap() == png);
    for (key, kind, body) in [
        ("jpeg", "image/jpeg", png),
        ("no-image", "image/png", bytes(100)),
        ("empty", "image/png", vec![]),
        ("empty-file", "application/zip", vec![]),
    ] {
        let (status, _) = site.send(key, "x", kind, body).await.unwrap();
        assert_eq!(status, 422, "{key}");
    }
    assert_eq!(site.count("SELECT count(*) FROM uploads").await, 4);
    assert_eq!(site.active().await, 0);
    site.sweep().await;
    assert_eq!(site.stored().await.0.len(), 4);
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn a_key_belongs_to_one_file_also_when_two_attempts_run_at_once() {
    let site = Site::new().await;
    let same = || site.upload("same", bytes(9 * 1024 * 1024));
    let (one, two) = tokio::join!(same(), same());
    assert_eq!((one.0, two.0), (200, 200));
    assert_eq!(one.1, two.1);
    assert_eq!(same().await, one);
    let (status, answer) = site.upload("same", bytes(9)).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (409, &json!("conflict"))
    );
    assert_eq!(site.count("SELECT count(*) FROM uploads").await, 1);
    // Three attempts were for nothing. Only their objects go.
    assert_eq!(site.stored().await.0.len(), 4);
    assert_eq!(site.sweep().await, 3);
    let object: String = sqlx::query_scalar("SELECT object FROM uploads")
        .fetch_one(&site.app.db)
        .await
        .unwrap();
    assert_eq!(site.stored().await, (vec![object], 0));
    let file = site.get(&one.1["upload"]).await.bytes().await.unwrap();
    assert!(file == bytes(9 * 1024 * 1024));
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn an_upload_that_is_cut_off_frees_its_slot_at_once() {
    let site = Site::new().await;
    for ending in ["error", "gone"] {
        let (sender, body) = by_hand();
        let upload = site.send(ending, "file.zip", "application/zip", body);
        let cut = async {
            sender
                .send(Ok(bytes(9 * 1024 * 1024).into()))
                .await
                .unwrap();
            wait_for("a first part", async || site.stored().await.1 == 1).await;
            assert_eq!(site.active().await, 1);
        };
        if ending == "error" {
            let (result, ()) = tokio::join!(upload, async {
                cut.await;
                let _ = sender.send(Err(std::io::Error::other("cut"))).await;
            });
            assert!(result.is_err());
        } else {
            tokio::select! {
                _ = upload => panic!("can't be finished"),
                () = cut => {}
            }
        }
        wait_for("a free slot", async || site.active().await == 0).await;
        assert_eq!(site.sweep().await, 1);
        assert_eq!(site.stored().await, (vec![], 0));
    }
    assert!(site.app.uploading.lock().unwrap().is_empty());
    // A server that is killed can't free anything. Its slot is free when it stops to show that it
    // runs, and the clean-up comes five minutes later.
    let id = reserve(&site.app, Uuid::new_v4(), 5).await.unwrap();
    sqlx::query("UPDATE upload_reservations SET alive_until=now()-interval '1 second'")
        .execute(&site.app.db)
        .await
        .unwrap();
    for _ in 0..4 {
        reserve(&site.app, Uuid::new_v4(), 5).await.unwrap();
    }
    let full = reserve(&site.app, Uuid::new_v4(), 5).await.unwrap_err();
    assert_eq!(full.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(sweep_expired(&site.app).await.unwrap(), 0);
    sqlx::query(
        "UPDATE upload_reservations SET alive_until=now()-interval '6 minutes' WHERE id=$1",
    )
    .bind(id)
    .execute(&site.app.db)
    .await
    .unwrap();
    assert_eq!(sweep_expired(&site.app).await.unwrap(), 1);
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn what_changes_during_an_upload_counts_at_its_end() {
    let site = Site::new().await;
    // Another creator takes this one out, or the clean-up was here in the meantime.
    for (change, sql, status) in [
        (
            "clean-up",
            "UPDATE upload_reservations SET expires_at=now()-interval '1 second'",
            408,
        ),
        (
            "being cleaned",
            "UPDATE upload_reservations SET cleaning_until=now()+interval '1 minute'",
            408,
        ),
        (
            "creator",
            "UPDATE interfaces SET state=jsonb_set(state,'{creators,0,uuid}','\"other\"')",
            403,
        ),
    ] {
        let (sender, body) = by_hand();
        let upload = site.send(change, "file.zip", "application/zip", body);
        let changes = async {
            sender.send(Ok(bytes(10).into())).await.unwrap();
            wait_for("a slot", async || site.active().await == 1).await;
            sqlx::query(sql).execute(&site.app.db).await.unwrap();
            if change == "clean-up" {
                assert_eq!(sweep_expired(&site.app).await.unwrap(), 1);
            }
            sender.send(Ok(bytes(10).into())).await.unwrap();
            drop(sender);
        };
        let (result, ()) = tokio::join!(upload, changes);
        let (got, answer) = result.unwrap();
        assert_eq!(got, status, "{change}: {answer}");
        sqlx::query("UPDATE upload_reservations SET cleaning_until=NULL")
            .execute(&site.app.db)
            .await
            .unwrap();
        site.sweep().await;
        assert_eq!(site.stored().await, (vec![], 0), "{change}");
        assert_eq!(site.count("SELECT count(*) FROM uploads").await, 0);
    }
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn a_file_without_content_is_an_error_and_never_an_empty_file() {
    let site = Site::new().await;
    let (_, answer) = site.upload("key", bytes(100)).await;
    let object: String = sqlx::query_scalar("SELECT object FROM uploads")
        .fetch_one(&site.app.db)
        .await
        .unwrap();
    let ask = async || {
        let response = site.get(&answer["upload"]).await;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap();
        (status, body["error"]["code"].as_str().unwrap().to_owned())
    };
    // Another content of another size, no content, and a file that move-data has not copied yet.
    let shorter = stream::iter([Ok(bytes(99).into())]);
    site.app.files.store(&object, shorter, 100).await.unwrap();
    assert_eq!(ask().await, (500, "file_missing".into()));
    site.app.files.remove(&object).await.unwrap();
    assert_eq!(ask().await, (500, "file_missing".into()));
    sqlx::query("UPDATE uploads SET object=NULL, path='/old/folder/file'")
        .execute(&site.app.db)
        .await
        .unwrap();
    assert_eq!(ask().await, (503, "file_not_moved".into()));
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn several_servers_clean_up_once_and_keep_files_and_running_uploads() {
    let site = Site::new().await;
    let store = async |upload: Uuid, attempt: Uuid| {
        let file = stream::iter([Ok(Bytes::from_static(b"file"))]);
        let name = object(upload, attempt);
        site.app.files.store(&name, file, 4).await.unwrap();
        name
    };
    // A file whose reservation stayed behind, a running upload, and twelve that were cut off.
    let mut keep = Vec::new();
    let finished = Uuid::new_v4();
    let left = reserve(&site.app, finished, 20).await.unwrap();
    keep.push(store(finished, left).await);
    sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path,object) VALUES($1,'recovery-fixture','file','application/octet-stream','release',4,'hash','',$2)")
        .bind(finished).bind(&keep[0]).execute(&site.app.db).await.unwrap();
    let mut over = vec![left];
    for _ in 0..12 {
        let upload = Uuid::new_v4();
        let attempt = sqlx::query_scalar("INSERT INTO upload_reservations(id,upload_id,active,reserved_bytes,expires_at) VALUES($1,$2,false,20,now()) RETURNING id")
            .bind(Uuid::new_v4()).bind(upload).fetch_one(&site.app.db).await.unwrap();
        over.push(attempt);
        store(upload, attempt).await;
    }
    sqlx::query(
        "UPDATE upload_reservations SET expires_at=now()-interval '1 second' WHERE id=ANY($1)",
    )
    .bind(&over)
    .execute(&site.app.db)
    .await
    .unwrap();
    let running = Uuid::new_v4();
    let attempt = reserve(&site.app, running, 20).await.unwrap();
    keep.push(store(running, attempt).await);
    // One is being cleaned by a server that is slow. The others don't wait for it.
    sqlx::query(
        "UPDATE upload_reservations SET cleaning_until=now()+interval '1 minute' WHERE id=$1",
    )
    .bind(over[1])
    .execute(&site.app.db)
    .await
    .unwrap();

    let (a, b, c) = tokio::join!(
        sweep_expired(&site.app),
        sweep_expired(&site.app),
        sweep_expired(&site.app)
    );
    assert_eq!(a.unwrap() + b.unwrap() + c.unwrap(), 12);
    let (stored, _) = site.stored().await;
    assert_eq!(stored.len(), 3);
    assert!(keep.iter().all(|k| stored.contains(k)));
    // It stopped. After its time another one takes over.
    sqlx::query("UPDATE upload_reservations SET cleaning_until=now()-interval '1 second' WHERE cleaning_until IS NOT NULL")
        .execute(&site.app.db).await.unwrap();
    assert_eq!(sweep_expired(&site.app).await.unwrap(), 1);
    keep.sort();
    let mut stored = site.stored().await.0;
    stored.sort();
    assert_eq!(stored, keep);
    site.end().await;
}

#[tokio::test]
async fn an_upload_has_a_deadline_and_must_not_stand_still() {
    let stalled = || {
        Body::from_stream(stream::pending::<
            std::result::Result<Vec<u8>, std::io::Error>,
        >())
    };
    let next = async |body, idle| received(body, idle).next().await.unwrap().map(|_| ());
    use futures_util::StreamExt;
    let idle = next(stalled(), Duration::from_millis(25)).await;
    assert_eq!(idle.unwrap_err().status, StatusCode::REQUEST_TIMEOUT);
    let late = before_deadline(
        Duration::from_millis(25),
        next(stalled(), Duration::from_secs(60)),
    )
    .await;
    assert_eq!(late.unwrap_err().status, StatusCode::REQUEST_TIMEOUT);
}
