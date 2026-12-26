//! `move-data` with a made-up data folder.
use super::*;
use crate::{
    move_data::{Report, run},
    tests::*,
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) struct Old {
    pub app: App,
    folder: PathBuf,
    files: BTreeMap<Uuid, Vec<u8>>,
    rest: Option<(tokio::task::JoinHandle<()>, PgPool, String)>,
}
impl Old {
    pub async fn new() -> Self {
        let (app, _, task, admin, name) = setup(0).await;
        let folder = std::env::temp_dir().join(format!("interfaces-old-{}", Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES('old','{}',1)")
            .execute(&app.db)
            .await
            .unwrap();
        let mut old = Self {
            app,
            folder,
            files: BTreeMap::new(),
            rest: Some((task, admin, name)),
        };
        // One byte, text with emoji, exactly one part, and more than two parts.
        let part = 8 * 1024 * 1024;
        for (n, content) in [
            b"x".to_vec(),
            "🥔 Kartoffel\n\0".repeat(100).into_bytes(),
            vec![0; part],
            (0..2 * part + 5).map(|n| (n >> 9) as u8).collect(),
        ]
        .into_iter()
        .enumerate()
        {
            old.add(Uuid::from_u128(n as u128 + 1), content).await;
        }
        old
    }
    fn file(&self, id: Uuid) -> PathBuf {
        self.folder.join(id.to_string())
    }
    async fn add(&mut self, id: Uuid, content: Vec<u8>) {
        std::fs::write(self.file(id), &content).unwrap();
        sqlx::query("INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path,created_at) VALUES($1,'old',$2,'','release',$3,$4,$5,'2026-11-04')")
            .bind(id).bind(if id.as_u128() == 1 { "" } else { "🥔 long name.zip" }).bind(content.len() as i64)
            .bind(format!("{:x}", Sha256::digest(&content)))
            // The path on the old server. The folder can be a copy in another place.
            .bind(format!("/var/lib/old/uploads/{id}")).execute(&self.app.db).await.unwrap();
        self.files.insert(id, content);
    }
    pub async fn run(&self, without: &[Uuid]) -> std::result::Result<Report, String> {
        let without: BTreeSet<Uuid> = without.iter().copied().collect();
        run(&self.app.db, &self.app.files, &self.folder, &without)
            .await
            .map_err(|e| format!("{e:#}"))
    }
    /// Everything in the folder, with the time of its last change.
    fn listing(&self) -> Vec<(PathBuf, u64, SystemTime, SystemTime)> {
        let entries = std::fs::read_dir(&self.folder).unwrap();
        let mut all: Vec<_> = entries
            .map(|entry| {
                let path = entry.unwrap().path();
                let data = std::fs::symlink_metadata(&path).unwrap();
                (
                    path,
                    data.len(),
                    data.modified().unwrap(),
                    data.created().unwrap(),
                )
            })
            .collect();
        all.sort();
        all
    }
    /// All columns of all rows except `object`.
    async fn rows(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT (to_jsonb(u)-'object')::text FROM uploads u ORDER BY id")
            .fetch_all(&self.app.db)
            .await
            .unwrap()
    }
    pub async fn moved(&self) -> i64 {
        sqlx::query_scalar("SELECT count(object) FROM uploads")
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
    async fn objects(&self) -> usize {
        let files = &self.app.files;
        let list = files.s3.list_objects_v2().bucket(&files.bucket);
        list.send().await.unwrap().contents().len()
    }
    pub async fn assert_all_there(&self) {
        use futures_util::TryStreamExt;
        for (id, content) in &self.files {
            let object: String = sqlx::query_scalar("SELECT object FROM uploads WHERE id=$1")
                .bind(id)
                .fetch_one(&self.app.db)
                .await
                .unwrap();
            let (size, file) = self.app.files.open(&object).await.unwrap().unwrap();
            assert_eq!(size, content.len() as i64);
            let file: Vec<bytes::Bytes> = file.try_collect().await.unwrap();
            assert!(file.concat() == *content, "{id}");
        }
    }
    pub async fn end(mut self) {
        std::fs::remove_dir_all(&self.folder).unwrap();
        let (task, admin, name) = self.rest.take().unwrap();
        cleanup(self.app, task, admin, name).await;
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn every_file_is_copied_once_and_the_old_folder_stays() {
    let old = Old::new().await;
    std::fs::write(old.folder.join("unfinished.part"), b"half").unwrap();
    std::fs::write(old.folder.join(Uuid::from_u128(99).to_string()), b"?").unwrap();
    let (rows, listing) = (old.rows().await, old.listing());
    let unknown = vec![
        Uuid::from_u128(99).to_string(),
        "unfinished.part".to_owned(),
    ];
    let first = old.run(&[]).await.unwrap();
    assert_eq!((first.copied, first.there), (4, 0));
    assert_eq!(first.unknown, unknown);
    old.assert_all_there().await;
    // Again: nothing to copy, everything is compared once more.
    let second = old.run(&[]).await.unwrap();
    assert_eq!((second.copied, second.there), (0, 4));
    assert_eq!(old.objects().await, 4);
    // A stop after the copy and before the row: the copy is made again under the same name.
    sqlx::query("UPDATE uploads SET object=NULL WHERE size<100000")
        .execute(&old.app.db)
        .await
        .unwrap();
    let third = old.run(&[]).await.unwrap();
    assert_eq!((third.copied, third.there), (2, 2));
    assert_eq!(old.objects().await, 4);
    old.assert_all_there().await;
    assert_eq!(old.rows().await, rows);
    assert_eq!(old.listing(), listing);
    old.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn it_stops_at_a_difference_and_goes_on_when_it_is_solved() {
    let mut old = Old::new().await;
    let [second, third] = [2, 3].map(Uuid::from_u128);
    // One missing file, and one that is only a link to another file.
    std::fs::remove_file(old.file(second)).unwrap();
    std::fs::remove_file(old.file(third)).unwrap();
    std::os::unix::fs::symlink(old.file(Uuid::from_u128(1)), old.file(third)).unwrap();
    let error = old.run(&[]).await.unwrap_err();
    assert!(error.contains("2 files are missing"), "{error}");
    assert_eq!((old.moved().await, old.objects().await), (0, 0));
    let error = old.run(&[second]).await.unwrap_err();
    assert!(error.contains("1 files are missing"), "{error}");
    std::fs::remove_file(old.file(third)).unwrap();

    // Damaged: the same size but one other byte, and then another size.
    let good = old.files[&third].clone();
    let mut bad = good.clone();
    bad[4_000_000] = 1;
    std::fs::write(old.file(third), &bad).unwrap();
    let error = old.run(&[second]).await.unwrap_err();
    assert!(
        error.contains("SHA-256") && error.contains(&third.to_string()),
        "{error}"
    );
    std::fs::write(old.file(third), &good[1..]).unwrap();
    let error = old.run(&[second]).await.unwrap_err();
    assert!(error.contains("bytes, its row says"), "{error}");
    // The file before it is moved, nothing after it.
    assert_eq!(old.moved().await, 1);
    std::fs::write(old.file(third), &good).unwrap();

    // The loss of one file is accepted by name, and only a real loss can be.
    let error = old.run(&[second, third]).await.unwrap_err();
    assert!(error.contains("is not missing"), "{error}");
    let report = old.run(&[second]).await.unwrap();
    assert_eq!((report.copied, report.there, report.without), (2, 1, 1));
    // Found again later.
    std::fs::write(old.file(second), &old.files[&second]).unwrap();
    assert_eq!(old.run(&[]).await.unwrap().copied, 1);
    old.assert_all_there().await;

    // Damage in storage is found by the comparison at the end.
    let object: String = sqlx::query_scalar("SELECT object FROM uploads WHERE id=$1")
        .bind(third)
        .fetch_one(&old.app.db)
        .await
        .unwrap();
    let damaged = futures_util::stream::iter([Ok(bad.into())]);
    let files = old.app.files.clone();
    files.store(&object, damaged, u64::MAX).await.unwrap();
    let error = old.run(&[]).await.unwrap_err();
    assert!(error.contains("The stored copy"), "{error}");
    files.remove(&object).await.unwrap();
    let error = old.run(&[]).await.unwrap_err();
    assert!(error.contains("is not there"), "{error}");
    old.files.clear();
    old.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn only_one_runs_at_a_time_and_only_with_a_current_database() {
    let old = Old::new().await;
    let (one, two) = tokio::join!(old.run(&[]), old.run(&[]));
    let refused = [&one, &two]
        .iter()
        .filter(|r| r.as_ref().is_err_and(|e| e.contains("Another")))
        .count();
    assert_eq!(refused, 1, "{one:?} {two:?}");
    let empty = BTreeSet::new();
    let nowhere = Path::new("/there/is/no/such/folder");
    assert!(
        run(&old.app.db, &old.app.files, nowhere, &empty)
            .await
            .is_err()
    );
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version=9")
        .execute(&old.app.db)
        .await
        .unwrap();
    let error = old.run(&[]).await.unwrap_err();
    assert!(error.contains("Run migrate first"), "{error}");
    old.end().await;
}
