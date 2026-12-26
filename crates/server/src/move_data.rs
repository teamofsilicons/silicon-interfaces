//! `move-data --from FOLDER`: copies the uploaded files of the old server from its data folder to
//! S3. It only reads the folder. It can be stopped and run again: a file counts as moved when its
//! row names an object, and that happens after the copy was read back and compared.
use super::*;
use anyhow::{Context, bail, ensure};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use std::{collections::BTreeSet, path::Path};

/// One `move-data` at a time.
const LOCK: i64 = 0x5349_4d56;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// Files copied now, and files that an earlier run or a newer server had put in storage.
    pub copied: usize,
    pub there: usize,
    /// Files left out on purpose, because their content is lost.
    pub without: usize,
    /// Entries of the folder that no row knows.
    pub unknown: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    path: String,
    size: i64,
    sha256: String,
    object: Option<String>,
}
impl Row {
    /// The name of its file in the folder. The folder itself can be a copy in another place.
    fn name(&self) -> Option<&str> {
        Path::new(&self.path).file_name()?.to_str()
    }
    fn check(&self, what: &str, size: i64, sha256: &str) -> anyhow::Result<()> {
        ensure!(
            size == self.size,
            "{what} of upload {} has {size} bytes, its row says {}",
            self.id,
            self.size
        );
        ensure!(
            sha256 == self.sha256,
            "{what} of upload {} has another SHA-256 than its row",
            self.id
        );
        Ok(())
    }
}

/// Counts files and their checksums, so that two lists of files can be compared.
#[derive(Default, PartialEq, Debug)]
struct Total {
    files: usize,
    bytes: i64,
    checksums: BTreeSet<(Uuid, String)>,
}
impl Total {
    fn add(&mut self, id: Uuid, size: i64, sha256: &str) {
        self.files += 1;
        self.bytes += size;
        self.checksums.insert((id, sha256.to_owned()));
    }
    fn checksum(&self) -> String {
        let mut hash = Sha256::new();
        for (id, sha256) in &self.checksums {
            hash.update(format!("{id} {sha256}\n"));
        }
        format!("{:x}", hash.finalize())
    }
}

pub async fn command(arguments: &[String]) -> anyhow::Result<()> {
    let (mut folder, mut without) = (None, BTreeSet::new());
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match (argument.as_str(), arguments.next()) {
            ("--from", Some(value)) => folder = Some(value),
            ("--without", Some(value)) => {
                without.insert(
                    value
                        .parse::<Uuid>()
                        .context("--without needs the ID of an upload")?,
                );
            }
            _ => bail!("Use move-data --from FOLDER [--without UPLOAD_ID]..."),
        }
    }
    let folder = folder.context("Use move-data --from FOLDER [--without UPLOAD_ID]...")?;
    let db = database(sqlx::postgres::PgPoolOptions::new().max_connections(2))?;
    run(&db, &file_storage().await?, Path::new(folder), &without).await?;
    Ok(())
}

async fn rows(db: &PgPool) -> anyhow::Result<Vec<Row>> {
    let rows = sqlx::query_as("SELECT id,path,size,sha256,object FROM uploads ORDER BY id");
    Ok(rows.fetch_all(db).await?)
}

/// The size and SHA-256 of a stream of bytes.
async fn measure<E: Into<anyhow::Error>>(
    mut bytes: impl Stream<Item = std::result::Result<Bytes, E>> + Unpin,
) -> anyhow::Result<(i64, String)> {
    let (mut size, mut hash) = (0, Sha256::new());
    while let Some(chunk) = bytes.next().await {
        let chunk = chunk.map_err(Into::into)?;
        size += chunk.len() as i64;
        hash.update(&chunk);
    }
    Ok((size, format!("{:x}", hash.finalize())))
}
async fn open(path: &Path) -> anyhow::Result<tokio_util::io::ReaderStream<tokio::fs::File>> {
    let file = tokio::fs::File::open(path).await?;
    Ok(tokio_util::io::ReaderStream::with_capacity(
        file,
        1024 * 1024,
    ))
}
/// Reads an object back and compares it with its row.
async fn check_object(files: &files::Files, row: &Row, object: &str) -> anyhow::Result<()> {
    let found = files
        .open(object)
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?;
    let (_, bytes) = found.with_context(|| {
        format!(
            "Upload {} is in storage according to its row, but is not there",
            row.id
        )
    })?;
    let (size, sha256) = measure(bytes).await?;
    row.check("The stored copy", size, &sha256)
}

pub async fn run(
    db: &PgPool,
    files: &files::Files,
    folder: &Path,
    without: &BTreeSet<Uuid>,
) -> anyhow::Result<Report> {
    ensure!(
        database_is_current(db).await?,
        "The database is too old. Run migrate first"
    );
    // The lock ends with this connection.
    let mut lock = db.acquire().await?.detach();
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(LOCK)
        .fetch_one(&mut lock)
        .await?;
    ensure!(locked, "Another move-data is running");

    // First look at everything, and only then copy.
    let before = rows(db).await?;
    let mut unknown = BTreeSet::new();
    let mut entries = tokio::fs::read_dir(folder)
        .await
        .context("Can't read the folder")?;
    while let Some(entry) = entries.next_entry().await? {
        unknown.insert(entry.file_name().to_string_lossy().into_owned());
    }
    let mut missing = BTreeSet::new();
    for row in &before {
        if let Some(name) = row.name() {
            unknown.remove(name);
        }
        let there = match row.name() {
            // Not a link to somewhere else: `symlink_metadata` looks at the entry itself.
            Some(name) => tokio::fs::symlink_metadata(folder.join(name))
                .await
                .is_ok_and(|entry| entry.is_file()),
            None => false,
        };
        if row.object.is_none() && !there {
            missing.insert(row.id);
        }
    }
    for name in &unknown {
        tracing::warn!(file = name, "no row knows this file; it is not copied");
    }
    for id in &missing {
        tracing::warn!(upload=%id, "the file of this upload is missing in the folder");
    }
    if let Some(id) = missing.difference(without).next() {
        bail!(
            "{} files are missing in the folder, for example {id}. Nothing was copied. Put them back, or accept each loss with --without ID",
            missing.difference(without).count()
        );
    }
    if let Some(id) = without.difference(&missing).next() {
        bail!("Upload {id} is not missing, so it can't be left out");
    }

    let mut report = Report {
        without: missing.len(),
        unknown: unknown.into_iter().collect(),
        ..Default::default()
    };
    let mut moved = Total::default();
    for row in &before {
        if row.object.is_some() || missing.contains(&row.id) {
            continue;
        }
        let path = folder.join(row.name().context("just looked at")?);
        let (size, sha256) = measure(open(&path).await?).await?;
        row.check("The file", size, &sha256)?;
        // Always the same name, so that a run that was stopped leaves nothing double behind. No row
        // names this object yet.
        let object = format!("uploads/{}/moved", row.id);
        let stored = async {
            files.remove(&object).await?;
            let file = open(&path)
                .await
                .map_err(|e| Error::new(500, "", e.to_string()))?;
            let file = file.map(|b| b.map_err(|e| Error::new(500, "", e.to_string())));
            files.store(&object, file, row.size as u64).await
        };
        let (size, sha256) = stored
            .await
            .map_err(|e| anyhow::anyhow!("Upload {} was not copied: {}", row.id, e.message))?;
        row.check("The copied file", size, &sha256)?;
        check_object(files, row, &object).await?;
        let saved = sqlx::query(
            "UPDATE uploads SET object=$2 WHERE id=$1 AND object IS NULL AND size=$3 AND sha256=$4",
        )
        .bind(row.id)
        .bind(&object)
        .bind(row.size)
        .bind(&row.sha256)
        .execute(db)
        .await?;
        ensure!(
            saved.rows_affected() == 1,
            "The row of upload {} changed during the copy",
            row.id
        );
        moved.add(row.id, row.size, &row.sha256);
        report.copied += 1;
        tracing::info!(upload=%row.id, bytes=row.size, "copied");
    }

    // Compare the whole list with what is in storage. Files copied just now were read back already.
    let after: BTreeMap<Uuid, Row> = rows(db).await?.into_iter().map(|r| (r.id, r)).collect();
    let mut wanted = Total::default();
    for row in after.values() {
        let Some(object) = &row.object else {
            ensure!(
                missing.contains(&row.id),
                "Upload {} has no object after the move",
                row.id
            );
            continue;
        };
        wanted.add(row.id, row.size, &row.sha256);
        if !moved.checksums.contains(&(row.id, row.sha256.clone())) {
            check_object(files, row, object).await?;
            moved.add(row.id, row.size, &row.sha256);
            report.there += 1;
        }
    }
    for old in &before {
        ensure!(
            after.get(&old.id).is_some_and(
                |new| (new.size, &new.sha256, &new.path) == (old.size, &old.sha256, &old.path)
            ),
            "The row of upload {} is gone or changed",
            old.id
        );
    }
    ensure!(moved == wanted, "The files in storage differ from the rows");
    ensure!(
        after.len() == wanted.files + report.without,
        "The number of files in storage differs from the number of rows"
    );
    tracing::info!(
        rows = after.len(),
        copied = report.copied,
        there = report.there,
        left_out = report.without,
        unknown_files = report.unknown.len(),
        bytes = moved.bytes,
        checksum = moved.checksum(),
        "every file is in storage and equals its row"
    );
    Ok(report)
}
