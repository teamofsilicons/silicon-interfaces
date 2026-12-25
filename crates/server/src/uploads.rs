use super::*;
use axum::body::Body;
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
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
    let reservation = reserve(&app, upload_id, reserved_bytes).await?;
    let temp = app.config.data_dir.join(format!("{reservation}.part"));
    let outcome = before_deadline(
        app.config.upload_timeout,
        process_upload(
            &app,
            &id,
            &a,
            &headers,
            category,
            &filename,
            content_type,
            body,
            upload_id,
            reserved_bytes,
            &temp,
        ),
    )
    .await;
    // Success has committed metadata. On failure, leave the durable reservation
    // for the sweeper, which checks committed metadata before deleting any file.
    if outcome.is_ok() {
        sqlx::query("DELETE FROM upload_reservations WHERE id=$1")
            .bind(reservation)
            .execute(&app.db)
            .await?;
    } else {
        // Retain the byte reservation during the grace period even on errors:
        // a timed-out filesystem or database operation may still be finishing.
        sqlx::query("UPDATE upload_reservations SET active=false, expires_at=now()+interval '5 minutes' WHERE id=$1")
            .bind(reservation).execute(&app.db).await?;
    }
    outcome
}

pub(crate) async fn before_deadline<T>(
    duration: std::time::Duration,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(duration, future)
        .await
        .unwrap_or_else(|_| {
            Err(Error::new(
                408,
                "upload_timeout",
                "The upload took too long. Retry the upload.",
            ))
        })
}

#[allow(clippy::too_many_arguments)]
async fn process_upload(
    app: &App,
    id: &str,
    _a: &Account,
    headers: &HeaderMap,
    category: &str,
    filename: &str,
    content_type: &str,
    body: Body,
    upload_id: Uuid,
    reserved_bytes: i64,
    temp: &std::path::Path,
) -> Result<Json<Value>> {
    let result = write_file(&temp, body, reserved_bytes as usize).await;
    let (size, sha) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(e);
        }
    };
    if category == "image" {
        let bytes = tokio::fs::read(&temp).await?;
        let validation = (|| -> std::result::Result<(), String> {
            let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .map_err(|_| "Invalid image.")?;
            let expected = match content_type {
                "image/png" => image::ImageFormat::Png,
                "image/jpeg" => image::ImageFormat::Jpeg,
                _ => image::ImageFormat::WebP,
            };
            if reader.format() != Some(expected) {
                return Err("Image bytes do not match Content-Type.".into());
            }
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| "Invalid image dimensions.")?;
            if w == 0 || h == 0 || w > 8192 || h > 8192 || u64::from(w) * u64::from(h) > 32_000_000
            {
                return Err(
                    "Image dimensions exceed 32 million pixels or 8192 pixels per edge.".into(),
                );
            }
            Ok(())
        })();
        if let Err(e) = validation {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(Error::invalid(e));
        }
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(upload_id.to_string())
        .execute(&mut *tx)
        .await?;
    // Revalidate organization membership after a potentially long upload.
    let a = actor(&app, &headers).await?;
    // Recheck ownership under the interface lock after a potentially long upload.
    let state: Value =
        sqlx::query_scalar("SELECT state FROM interfaces WHERE interface_id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let i: Interface = serde_json::from_value(state)?;
    if !i.permits(&a, Permission::Edit) {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(Error::forbidden());
    }
    if let Some(row) = sqlx::query("SELECT * FROM uploads WHERE id=$1")
        .bind(upload_id)
        .fetch_optional(&mut *tx)
        .await?
    {
        let _ = tokio::fs::remove_file(&temp).await;
        if row.get::<String, _>("sha256") != sha
            || row.get::<String, _>("filename") != filename
            || row.get::<String, _>("category") != category
            || row.get::<String, _>("content_type") != content_type
        {
            return Err(Error::conflict(
                "This upload key was used for a different file.",
            ));
        }
        tx.commit().await?;
        return Ok(Json(json!({"upload":view(app,id,&row)})));
    }
    let destination = app.config.data_dir.join(upload_id.to_string());
    tokio::fs::rename(&temp, &destination).await?;
    let row=sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *").bind(upload_id).bind(id).bind(&filename).bind(content_type).bind(category).bind(size as i64).bind(&sha).bind(destination.to_string_lossy().as_ref()).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"upload":view(app,id,&row)})))
}
pub(crate) async fn write_file(
    path: &std::path::Path,
    body: Body,
    max: usize,
) -> Result<(usize, String)> {
    let mut file = tokio::fs::File::create(path).await?;
    let mut stream = body.into_data_stream();
    let mut size = 0;
    let mut hash = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| {
            Error::new(
                400,
                "upload_interrupted",
                "The upload ended before the file finished. Retry with the same key.",
            )
        })?;
        size += chunk.len();
        if size > max {
            return Err(Error::new(
                413,
                "upload_too_large",
                "The upload exceeded its size limit.",
            ));
        }
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    if size == 0 {
        return Err(Error::invalid("Cannot upload an empty file."));
    }
    file.sync_all().await?;
    Ok((size, format!("{:x}", hash.finalize())))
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
    let file = tokio::fs::File::open(row.get::<String, _>("path")).await?;
    let is_image = row.get::<String, _>("category") == "image";
    let filename = row.get::<String, _>("filename");
    let encoded = url::form_urlencoded::byte_serialize(filename.as_bytes()).collect::<String>();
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
        .header("Content-Length", row.get::<i64, _>("size").to_string())
        .header("Cache-Control", "private, no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox")
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
        .map_err(|_| Error::new(500, "response_error", "Could not serve the file."))?)
}

// A fixed database advisory lock coordinates admission and cleanup across API
// instances that share this database and the same persistent upload directory.
const CAPACITY_LOCK: i64 = 0x5349_554c;

pub(crate) async fn reserve(app: &App, upload_id: Uuid, bytes: i64) -> Result<Uuid> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CAPACITY_LOCK)
        .execute(&mut *tx)
        .await?;
    let (stored, reserved, active): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COALESCE(sum(size),0)::bigint FROM uploads), COALESCE(sum(reserved_bytes),0)::bigint, count(*) FILTER (WHERE active)::bigint FROM upload_reservations"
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
    sqlx::query("INSERT INTO upload_reservations(id,upload_id,reserved_bytes,expires_at) VALUES($1,$2,$3,now()+$4*interval '1 second')")
        .bind(id).bind(upload_id).bind(bytes).bind(lifetime).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn sweep_loop(app: App) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        interval.tick().await;
        if let Err(e) = sweep_expired(&app).await {
            tracing::warn!(code=%e.code,"Upload cleanup will retry");
        }
    }
}

async fn remove_if_present(path: &std::path::Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) async fn sweep_expired(app: &App) -> Result<()> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CAPACITY_LOCK)
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query("SELECT id,upload_id FROM upload_reservations WHERE expires_at < now() ORDER BY expires_at LIMIT 100 FOR UPDATE")
        .fetch_all(&mut *tx).await?;
    for row in rows {
        let id: Uuid = row.get("id");
        let upload_id: Uuid = row.get("upload_id");
        // The writer holds this same lock across rename and metadata commit.
        // Wait for any in-flight finalization before deciding a file is orphaned.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(upload_id.to_string())
            .execute(&mut *tx)
            .await?;
        remove_if_present(&app.config.data_dir.join(format!("{id}.part"))).await?;
        let committed: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM uploads WHERE id=$1)")
                .bind(upload_id)
                .fetch_one(&mut *tx)
                .await?;
        let another_live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM upload_reservations WHERE upload_id=$1 AND id<>$2 AND expires_at>=now())")
            .bind(upload_id).bind(id).fetch_one(&mut *tx).await?;
        if !committed && !another_live {
            remove_if_present(&app.config.data_dir.join(upload_id.to_string())).await?;
        }
        sqlx::query("DELETE FROM upload_reservations WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
