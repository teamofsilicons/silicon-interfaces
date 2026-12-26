//! When this server has no rights in AWS, that is our mistake: work waits, and nothing counts as
//! lost.
use super::*;
use crate::{
    move_data_tests::Old,
    uploads::sweep_expired,
    uploads_tests::{Site, bytes},
};
use aws_credential_types::provider::{ProvideCredentials, error::CredentialsError, future};

/// Fails like the place where a pod asks for its rights.
#[derive(Debug)]
struct NoRights;
impl ProvideCredentials for NoRights {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::ready(Err(CredentialsError::provider_error("not available")))
    }
}

/// The same files for a server that gets no rights, and for one whose rights S3 does not accept.
async fn refused(files: &files::Files) -> [files::Files; 2] {
    let s3 = async |request: Request| {
        let error = "<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";
        let body = if request.method() == "HEAD" {
            ""
        } else {
            error
        };
        (StatusCode::FORBIDDEN, body)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // It ends with the test.
    tokio::spawn(async move { axum::serve(listener, Router::new().fallback(s3)).await });
    let with = |config: aws_sdk_s3::config::Builder| files::Files {
        s3: aws_sdk_s3::Client::from_conf(config.build()),
        bucket: files.bucket.clone(),
    };
    let config = || files.s3.config().to_builder();
    [
        with(config().credentials_provider(NoRights)),
        with(config().endpoint_url(url)),
    ]
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn uploads_and_the_clean_up_wait_for_rights() {
    let mut site = Site::new().await;
    let (_, there) = site.upload("there", bytes(100)).await;
    let good = site.app.files.clone();
    for (n, bad) in refused(&good).await.into_iter().enumerate() {
        site.serve(bad).await;
        // Small ones and those in parts fail with something that may be tried again.
        for size in [100, 8 * 1024 * 1024] {
            let (status, answer) = site.upload(&format!("key-{n}"), bytes(size)).await;
            assert_eq!(status, 503, "{answer}");
            assert_eq!(answer["error"]["code"], "storage_unavailable");
        }
        // A file is not called missing.
        let file = site.get(&there["upload"]).await;
        assert_eq!(file.status(), 503);
        let answer: Value = file.json().await.unwrap();
        assert_eq!(answer["error"]["code"], "storage_unavailable");
        // The clean-up keeps the reservations and lets go of them only when it did its work.
        let waiting = "SELECT count(*) FROM upload_reservations";
        assert_eq!(site.count(waiting).await, 2);
        assert_eq!(site.sweep().await, 0);
        assert_eq!(site.count(waiting).await, 2);
        site.serve(good.clone()).await;
        assert_eq!(sweep_expired(&site.app).await.unwrap(), 0);
        sqlx::query("UPDATE upload_reservations SET cleaning_until=now()-interval '1 second'")
            .execute(&site.app.db)
            .await
            .unwrap();
        assert_eq!(sweep_expired(&site.app).await.unwrap(), 2);
        assert_eq!(site.count(waiting).await, 0);
        // The same key works now.
        let (status, answer) = site.upload(&format!("key-{n}"), bytes(100)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(site.stored().await.0.len(), n + 2);
    }
    site.end().await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn move_data_waits_for_rights() {
    let mut old = Old::new().await;
    let good = old.app.files.clone();
    let bad = refused(&good).await;
    for files in &bad {
        old.app.files = files.clone();
        let error = old.run(&[]).await.unwrap_err();
        assert!(error.contains("was not copied"), "{error}");
        assert!(!error.contains("missing"), "{error}");
        assert_eq!(old.moved().await, 0);
    }
    old.app.files = good.clone();
    assert_eq!(old.run(&[]).await.unwrap().copied, 4);
    // The same during the comparison of what was moved before.
    for files in &bad {
        old.app.files = files.clone();
        let error = old.run(&[]).await.unwrap_err();
        assert!(error.contains("File storage could not"), "{error}");
        assert!(!error.contains("not there"), "{error}");
        assert_eq!(old.moved().await, 4);
    }
    old.app.files = good;
    old.assert_all_there().await;
    old.end().await;
}
