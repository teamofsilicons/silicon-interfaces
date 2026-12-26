//! Uploads and downloads. Every attempt to upload writes its own object, and the row in `uploads`
//! says which object is the file. So two attempts at once, or a stopped server, can't damage a
//! finished file. An attempt has a row in `upload_reservations` before it writes anything, which is
//! how the clean-up finds what it left behind.
use super::*;
use axum::body::Body;
use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt, stream};
use std::time::Duration;

/// An upload that sends nothing for so long was cut off somewhere on the way.
const IDLE: Duration = Duration::from_secs(60);

/// The object that this attempt writes.
pub(crate) fn object(upload_id: Uuid, attempt: Uuid) -> String {
    format!("uploads/{upload_id}/{attempt}")
}
pub fn routes() -> Router<App> {
    Router::new()
        .route(
            "/v1/interfaces/{id}/uploads",
            get(list).post(upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/interfaces/{id}/uploads/{upload}", get(download))
}
pub fn url(app: &App, id: &str, upload: Uuid) -> String {
    format!(
        "{}/v1/interfaces/{id}/uploads/{upload}",
        app.config.public_url.trim_end_matches('/')
    )
}
fn view(app: &App, id: &str, row: &sqlx::postgres::PgRow) -> Value {
    let upload = row.get::<Uuid, _>("id");
    json!({"id":upload,"url":url(app,id,upload),"filename":row.get::<String,_>("filename"),"content_type":row.get::<String,_>("content_type"),"size":row.get::<i64,_>("size"),"sha256":row.get::<String,_>("sha256"),"category":row.get::<String,_>("category")})
}
async fn list(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    owned(&app, &id, &a).await?;
    let rows = sqlx::query("SELECT * FROM uploads WHERE interface_id=$1 ORDER BY created_at DESC")
        .bind(&id)
        .fetch_all(&app.db)
        .await?;
    Ok(Json(
        json!({"uploads":rows.iter().map(|r|view(&app,&id,r)).collect::<Vec<_>>()}),
    ))
}
async fn upload(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    if !owned(&app, &id, &a).await?.permits(&a, Permission::Edit) {
        return Err(Error::forbidden());
    }
    let key = request_key(&headers)?;
    let category = q
        .get("category")
        .filter(|v| matches!(v.as_str(), "image" | "release"))
        .ok_or_else(|| Error::invalid("Upload category must be image or release."))?;
    let encoded = headers
        .get("X-Filename")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| Error::invalid("Supply X-Filename."))?;
    let pairs = format!("name={encoded}");
    let filename = url::form_urlencoded::parse(pairs.as_bytes())
        .next()
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    if filename.trim().is_empty()
        || filename.len() > 180
        || filename
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '"'))
    {
        return Err(Error::invalid(
            "Use a file name without path separators, quotes or control characters (at most 180 characters).",
        ));
    }
    let content_type = headers
        .get("Content-Type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap()
        .trim();
    if category == "image" && !matches!(content_type, "image/png" | "image/jpeg" | "image/webp") {
        return Err(Error::invalid("Upload a PNG, JPEG or WebP image."));
    }
    let max = if category == "image" {
        10 * 1024 * 1024
    } else {
        512 * 1024 * 1024
    };
    if headers
        .get("Content-Length")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<usize>().ok())
        .is_some_and(|size| size > max)
    {
        return Err(Error::new(
            413,
            "upload_too_large",
            format!("This upload exceeds {max} bytes."),
        ));
    }
    let digest = Sha256::digest(format!("{}:{id}:{key}", a.uuid));
    let mut id_bytes = [0u8; 16];
    id_bytes.copy_from_slice(&digest[..16]);
    let upload_id = Uuid::from_bytes(id_bytes);
    // Reserve before accepting bytes; length-less requests reserve the full
    // category limit. The global DB lock serializes admission across replicas.
    let reserved_bytes = headers
        .get("Content-Length")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(max) as i64;
    let slot = Slot::take(&app, upload_id, reserved_bytes).await?;
    let file = File {
        id: &id,
        category,
        filename: &filename,
        content_type,
    };
    let outcome = before_deadline(
        app.config.upload_timeout,
        process_upload(&app, &headers, &file, body, reserved_bytes as u64, &slot),
    )
    .await;
    slot.close().await;
    outcome
}

pub(crate) async fn before_deadline<T>(
    duration: Duration,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(duration, future)
        .await
        .unwrap_or_else(|_| Err(too_slow()))
}
fn too_slow() -> Error {
    Error::new(
        408,
        "upload_timeout",
        "The upload took too long. Retry the upload.",
    )
}

/// The bytes a client sends. It is an error when they end early or stop coming.
pub(crate) fn received(body: Body, idle: Duration) -> impl Stream<Item = Result<Bytes>> + Unpin {
    Box::pin(stream::try_unfold(
        body.into_data_stream(),
        move |mut body| async move {
            match tokio::time::timeout(idle, body.next()).await {
                Err(_) => Err(too_slow()),
                Ok(None) => Ok(None),
                Ok(Some(Ok(chunk))) => Ok(Some((chunk, body))),
                Ok(Some(Err(_))) => Err(Error::new(
                    400,
                    "upload_interrupted",
                    "The upload ended before the file finished. Retry with the same key.",
                )),
            }
        },
    ))
}

fn check_image(bytes: &[u8], content_type: &str) -> std::result::Result<(), &'static str> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Invalid image.")?;
    let expected = match content_type {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        _ => image::ImageFormat::WebP,
    };
    if reader.format() != Some(expected) {
        return Err("Image bytes do not match Content-Type.");
    }
    let (w, h) = reader
        .into_dimensions()
        .map_err(|_| "Invalid image dimensions.")?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 || u64::from(w) * u64::from(h) > 32_000_000 {
        return Err("Image dimensions exceed 32 million pixels or 8192 pixels per edge.");
    }
    Ok(())
}

/// What a client says about the file it sends, and the interface it is for.
struct File<'a> {
    id: &'a str,
    category: &'a str,
    filename: &'a str,
    content_type: &'a str,
}

async fn process_upload(
    app: &App,
    headers: &HeaderMap,
    file: &File<'_>,
    body: Body,
    max: u64,
    slot: &Slot,
) -> Result<Json<Value>> {
    let object = object(slot.upload_id, slot.id);
    let mut body = received(body, IDLE);
    let (size, sha) = if file.category == "image" {
        // At most 10 MB, so it can be checked in memory before it is stored.
        let mut bytes = BytesMut::new();
        while let Some(chunk) = body.next().await {
            bytes.extend_from_slice(&chunk?);
            if bytes.len() as u64 > max {
                break;
            }
        }
        if !bytes.is_empty() && bytes.len() as u64 <= max {
            check_image(&bytes, file.content_type).map_err(Error::invalid)?;
        }
        let bytes = stream::iter([Ok(bytes.freeze())]);
        app.files.store(&object, bytes, max).await?
    } else {
        app.files.store(&object, body, max).await?
    };
    // Revalidate organization membership after a potentially long upload. Accounts and
    // Organizations are asked before the transaction starts: it must not wait for a neighbour.
    let a = actor(app, headers).await?;
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(slot.upload_id.to_string())
        .execute(&mut *tx)
        .await?;
    // The object is complete, but no row names it yet. The clean-up may remove such an object, and
    // says so in the reservation first. Holding the reservation until the row is saved leaves only
    // two ends: this upload still has it, or it is lost and nothing is saved.
    let reserved = sqlx::query(
        "SELECT 1 FROM upload_reservations WHERE id=$1 AND cleaning_until IS NULL FOR UPDATE",
    )
    .bind(slot.id)
    .fetch_optional(&mut *tx)
    .await?;
    if reserved.is_none() {
        // The clean-up may have been here before the last bytes. Make it come once more.
        sqlx::query(
            "INSERT INTO upload_reservations(id,upload_id,active,reserved_bytes,expires_at) VALUES($1,$2,false,$3,now()+interval '5 minutes')
             ON CONFLICT(id) DO UPDATE SET active=false,cleaning_until=NULL,expires_at=EXCLUDED.expires_at",
        )
        .bind(slot.id)
        .bind(slot.upload_id)
        .bind(size)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Err(too_slow());
    }
    // Recheck ownership under the interface lock after a potentially long upload.
    let state: Value =
        sqlx::query_scalar("SELECT state FROM interfaces WHERE interface_id=$1 FOR UPDATE")
            .bind(file.id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(Error::missing)?;
    if !app.config.interface(state)?.permits(&a, Permission::Edit) {
        return Err(Error::forbidden());
    }
    if let Some(row) = sqlx::query("SELECT * FROM uploads WHERE id=$1")
        .bind(slot.upload_id)
        .fetch_optional(&mut *tx)
        .await?
    {
        // An earlier attempt is the file. The object of this one is cleaned up later.
        if row.get::<String, _>("sha256") != sha
            || row.get::<String, _>("filename") != file.filename
            || row.get::<String, _>("category") != file.category
            || row.get::<String, _>("content_type") != file.content_type
        {
            return Err(Error::conflict(
                "This upload key was used for a different file.",
            ));
        }
        tx.commit().await?;
        return Ok(Json(json!({"upload":view(app,file.id,&row)})));
    }
    let row = sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path,object) VALUES($1,$2,$3,$4,$5,$6,$7,'',$8) RETURNING *")
        .bind(slot.upload_id).bind(file.id).bind(file.filename).bind(file.content_type).bind(file.category).bind(size).bind(&sha).bind(&object)
        .fetch_one(&mut *tx).await?;
    sqlx::query("DELETE FROM upload_reservations WHERE id=$1")
        .bind(slot.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"upload":view(app,file.id,&row)})))
}
async fn download(
    State(app): State<App>,
    Path((id, upload)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    let i = load(&app, &id).await?;
    let public_url = url(
        &app,
        &id,
        Uuid::parse_str(&upload).map_err(|_| Error::missing())?,
    );
    let referenced = i.logo_url.as_ref() == Some(&public_url)
        || i.cover_url.as_ref() == Some(&public_url)
        || i.images.contains(&public_url)
        || i.releases
            .iter()
            .any(|r| r.assets.iter().any(|a| a.url == public_url));
    if !i.visible(None) || !referenced {
        let a = actor(&app, &headers).await?;
        if !i.permits(&a, Permission::Read) && !(i.visible(Some(&a)) && referenced) {
            return Err(Error::missing());
        }
    }
    let upload = Uuid::parse_str(&upload).map_err(|_| Error::missing())?;
    let row = sqlx::query("SELECT * FROM uploads WHERE id=$1 AND interface_id=$2")
        .bind(upload)
        .bind(&id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(Error::missing)?;
    let size: i64 = row.get("size");
    let Some(object) = row.get::<Option<String>, _>("object") else {
        tracing::error!(%upload, "a file is not in storage yet; run move-data");
        return Err(Error::new(
            503,
            "file_not_moved",
            "This file is being moved to new storage. Retry later.",
        ));
    };
    let file = match app.files.open(&object).await? {
        Some((stored, file)) if stored == size => file,
        found => {
            tracing::error!(%upload, wanted=size, stored=found.map(|f| f.0), "a stored file is missing or has another size");
            return Err(Error::new(
                500,
                "file_missing",
                "The content of this file is missing in storage. Upload it again, or ask for help.",
            ));
        }
    };
    let is_image = row.get::<String, _>("category") == "image";
    let filename = row.get::<String, _>("filename");
    // Made for forms: there a plus sign is a space, and a star is allowed. In this header not.
    let encoded = url::form_urlencoded::byte_serialize(filename.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
        .replace('*', "%2A");
    Ok(axum::http::Response::builder()
        .header(
            "Content-Type",
            if is_image {
                row.get::<String, _>("content_type")
            } else {
                "application/octet-stream".into()
            },
        )
        .header(
            "Content-Disposition",
            format!(
                "{}; filename*=UTF-8''{encoded}",
                if is_image { "inline" } else { "attachment" }
            ),
        )
        .header("Content-Length", size)
        .header("Cache-Control", "private, no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox")
        .body(Body::from_stream(file))
        .map_err(|_| Error::new(500, "response_error", "Could not serve the file."))?)
}

// A fixed database advisory lock coordinates admission across all servers that share this database.
const CAPACITY_LOCK: i64 = 0x5349_554c;
/// How long a slot stays taken after the last sign of life of the server that took it.
const ALIVE_SECONDS: i64 = 60;

/// One of the few upload slots that all servers share, and the space reserved for the file.
pub(crate) struct Slot {
    app: App,
    pub id: Uuid,
    pub upload_id: Uuid,
    heartbeat: tokio::task::JoinHandle<()>,
    closed: bool,
}
impl Slot {
    async fn take(app: &App, upload_id: Uuid, bytes: i64) -> Result<Self> {
        let id = reserve(app, upload_id, bytes).await?;
        app.uploading.lock().unwrap().insert(id);
        let db = app.db.clone();
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(ALIVE_SECONDS as u64 / 3)).await;
                let alive = sqlx::query("UPDATE upload_reservations SET alive_until=now()+$2*interval '1 second' WHERE id=$1 AND active")
                    .bind(id).bind(ALIVE_SECONDS).execute(&db).await;
                if let Err(error) = alive {
                    tracing::warn!(%error, "an upload could not show that it still runs");
                }
            }
        });
        Ok(Self {
            app: app.clone(),
            id,
            upload_id,
            heartbeat,
            closed: false,
        })
    }
    /// Frees the slot. A finished upload has no reservation any more; for any other, the clean-up
    /// removes what it wrote.
    async fn close(mut self) {
        self.closed = true;
        free(&self.app, &[self.id]).await;
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.heartbeat.abort();
        self.app.uploading.lock().unwrap().remove(&self.id);
        if !self.closed {
            // The client went away in the middle of the upload.
            let (app, id) = (self.app.clone(), self.id);
            tokio::spawn(async move { free(&app, &[id]).await });
        }
    }
}

/// Frees slots at once. The space stays reserved a little longer: storage may still be finishing
/// what it was last sent, and only then can everything be cleaned up.
async fn free(app: &App, slots: &[Uuid]) {
    let freed = sqlx::query("UPDATE upload_reservations SET active=false, expires_at=LEAST(expires_at,now()+interval '5 minutes') WHERE id=ANY($1) AND active")
        .bind(slots).execute(&app.db).await;
    if let Err(error) = freed {
        tracing::warn!(%error, "an upload slot will be free in a minute");
    }
}

/// Frees the slots of the uploads that are cut off because this server stops.
pub async fn free_all(app: &App) {
    let slots: Vec<Uuid> = app.uploading.lock().unwrap().iter().copied().collect();
    if !slots.is_empty() {
        free(app, &slots).await;
    }
}

pub(crate) async fn reserve(app: &App, upload_id: Uuid, bytes: i64) -> Result<Uuid> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CAPACITY_LOCK)
        .execute(&mut *tx)
        .await?;
    let (stored, reserved, active): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COALESCE(sum(size),0)::bigint FROM uploads), COALESCE(sum(reserved_bytes),0)::bigint, count(*) FILTER (WHERE active AND COALESCE(alive_until,expires_at)>now())::bigint FROM upload_reservations"
    ).fetch_one(&mut *tx).await?;
    if active >= app.config.upload_concurrency {
        return Err(Error::new(
            429,
            "upload_busy",
            "The upload service is busy. Please retry shortly.",
        ));
    }
    if bytes <= 0
        || stored.saturating_add(reserved).saturating_add(bytes) > app.config.upload_quota_bytes
    {
        return Err(Error::new(
            507,
            "upload_capacity",
            "Upload storage is full. Please try again later.",
        ));
    }
    let id = Uuid::new_v4();
    let lifetime = app.config.upload_timeout.as_secs() as i64 + 300;
    sqlx::query("INSERT INTO upload_reservations(id,upload_id,reserved_bytes,expires_at,alive_until) VALUES($1,$2,$3,now()+$4*interval '1 second',now()+$5*interval '1 second')")
        .bind(id).bind(upload_id).bind(bytes).bind(lifetime).bind(ALIVE_SECONDS).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}

/// The clean-up of every minute.
pub async fn sweep_loop(app: App) {
    let minute = || tokio::time::sleep(Duration::from_secs(60));
    while app.health.round(&app.db, minute()).await {
        if let Err(e) = sweep_expired(&app).await {
            tracing::warn!(code=%e.code,"Upload cleanup will retry");
        }
        if let Err(error) = rate_limit::forget(&app.db).await {
            tracing::warn!(%error, "forgetting old visitors will be tried again");
        }
    }
}

/// Removes what unfinished uploads left behind, and returns after how many it cleaned up. Each one is
/// claimed for five minutes, so that servers share the work and none of them waits for another. If
/// one stops in the middle, another takes over after that time.
pub(crate) async fn sweep_expired(app: &App) -> Result<usize> {
    let mut cleaned = 0;
    for _ in 0..100 {
        let claimed: Option<(Uuid, Uuid)> = sqlx::query_as(
            "UPDATE upload_reservations SET active=false, cleaning_until=now()+interval '5 minutes' WHERE id=(
              SELECT id FROM upload_reservations
              WHERE (expires_at<now() OR alive_until<now()-interval '5 minutes') AND (cleaning_until IS NULL OR cleaning_until<now())
              ORDER BY expires_at LIMIT 1 FOR UPDATE SKIP LOCKED
            ) RETURNING id,upload_id",
        )
        .fetch_optional(&app.db)
        .await?;
        let Some((id, upload_id)) = claimed else {
            break;
        };
        match clean(app, id, upload_id).await {
            Ok(()) => cleaned += 1,
            Err(e) => {
                tracing::warn!(code=%e.code,"Cleaning up after an upload will be tried again")
            }
        }
    }
    Ok(cleaned)
}

async fn clean(app: &App, id: Uuid, upload_id: Uuid) -> Result<()> {
    let object = object(upload_id, id);
    // A finished upload has no reservation any more, so no row should name this object. If one does,
    // the object is a file and stays.
    let is_file: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM uploads WHERE object=$1)")
        .bind(&object)
        .fetch_one(&app.db)
        .await?;
    if !is_file {
        app.files.remove(&object).await?;
    }
    // Unless the upload asked for another clean-up meanwhile.
    sqlx::query("DELETE FROM upload_reservations WHERE id=$1 AND cleaning_until IS NOT NULL")
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(())
}
