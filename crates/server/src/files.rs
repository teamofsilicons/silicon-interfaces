//! Uploaded files in S3, or in anything that speaks its language. Files pass through in parts of
//! 8 MiB: nothing is written to disk, and a 512 MiB file needs no more memory than a small one.
use super::*;
use aws_config::{
    BehaviorVersion, environment::EnvironmentVariableRegionProvider,
    meta::region::RegionProviderChain, timeout::TimeoutConfig,
};
use aws_sdk_s3::{
    error::{ProvideErrorMetadata, SdkError},
    types::{CompletedMultipartUpload, CompletedPart},
};
use bytes::{Bytes, BytesMut};
use futures_util::{
    Stream, StreamExt,
    stream::{self, BoxStream},
};
use std::time::Duration;

/// The bytes of a stored file as they arrive.
pub type Content = BoxStream<'static, std::io::Result<Bytes>>;

const PART: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct Files {
    pub(crate) s3: aws_sdk_s3::Client,
    pub(crate) bucket: String,
}

/// The log gets the reason, the person only that it failed.
fn unavailable<E, R>(error: SdkError<E, R>) -> Error
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug + 'static,
{
    let mut reason = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(inner) = source {
        reason = format!("{reason}: {inner}");
        source = inner.source();
    }
    tracing::error!(code = error.code(), %reason, "file storage error");
    Error::new(
        503,
        "storage_unavailable",
        "File storage could not finish this operation. Retry shortly.",
    )
}

impl Files {
    /// Finds the AWS credentials and region the usual way. `endpoint` replaces S3 itself, for tests.
    pub async fn connect(bucket: String, endpoint: Option<String>) -> Self {
        let mut aws = aws_config::defaults(BehaviorVersion::latest()).timeout_config(
            TimeoutConfig::builder()
                .connect_timeout(Duration::from_secs(5))
                .operation_attempt_timeout(Duration::from_secs(45))
                .operation_timeout(Duration::from_secs(100))
                .build(),
        );
        if let Some(endpoint) = &endpoint {
            let region = EnvironmentVariableRegionProvider::new();
            aws = aws
                .endpoint_url(endpoint)
                .region(RegionProviderChain::first_try(region).or_else("us-east-1"));
        }
        let config = aws_sdk_s3::config::Builder::from(&aws.load().await)
            .force_path_style(endpoint.is_some())
            .build();
        Self {
            s3: aws_sdk_s3::Client::from_conf(config),
            bucket,
        }
    }

    /// Stores a file of 1 to `max` bytes, and returns its size and SHA-256. When this fails or is
    /// dropped, an unfinished or finished object can stay behind: `remove` takes away both.
    pub async fn store(
        &self,
        object: &str,
        mut file: impl Stream<Item = Result<Bytes>> + Unpin,
        max: u64,
    ) -> Result<(i64, String)> {
        let (mut size, mut hash) = (0_u64, Sha256::new());
        let mut part = BytesMut::new();
        let mut upload = None;
        while let Some(chunk) = file.next().await {
            let mut chunk = chunk?;
            size += chunk.len() as u64;
            if size > max {
                return Err(Error::new(
                    413,
                    "upload_too_large",
                    "The upload exceeded its size limit.",
                ));
            }
            hash.update(&chunk);
            while part.len() + chunk.len() >= PART {
                part.extend_from_slice(&chunk.split_to(PART - part.len()));
                let full = std::mem::replace(&mut part, BytesMut::with_capacity(PART));
                self.send_part(object, &mut upload, full.freeze()).await?;
            }
            part.extend_from_slice(&chunk);
        }
        if size == 0 {
            return Err(Error::invalid("Cannot upload an empty file."));
        }
        if upload.is_some() {
            if !part.is_empty() {
                self.send_part(object, &mut upload, part.freeze()).await?;
            }
            let (id, parts) = upload.expect("the parts before this one");
            let parts = CompletedMultipartUpload::builder()
                .set_parts(Some(parts))
                .build();
            self.s3
                .complete_multipart_upload()
                .bucket(&self.bucket)
                .key(object)
                .upload_id(id)
                .multipart_upload(parts)
                .send()
                .await
                .map_err(unavailable)?;
        } else {
            self.s3
                .put_object()
                .bucket(&self.bucket)
                .key(object)
                .body(part.freeze().into())
                .send()
                .await
                .map_err(unavailable)?;
        }
        if self.size(object).await? != Some(size as i64) {
            tracing::error!(object, "a stored object has another size than the file");
            return Err(Error::new(
                503,
                "storage_unavailable",
                "File storage did not keep the whole file. Retry shortly.",
            ));
        }
        Ok((size as i64, format!("{:x}", hash.finalize())))
    }

    async fn send_part(
        &self,
        object: &str,
        upload: &mut Option<(String, Vec<CompletedPart>)>,
        bytes: Bytes,
    ) -> Result<()> {
        if upload.is_none() {
            let created = self.s3.create_multipart_upload();
            let created = created.bucket(&self.bucket).key(object).send().await;
            let id = created.map_err(unavailable)?.upload_id.unwrap_or_default();
            *upload = Some((id, Vec::new()));
        }
        let (id, parts) = upload.as_mut().expect("just created");
        let number = parts.len() as i32 + 1;
        let sent = self
            .s3
            .upload_part()
            .bucket(&self.bucket)
            .key(object)
            .upload_id(&*id)
            .part_number(number)
            .body(bytes.into())
            .send()
            .await
            .map_err(unavailable)?;
        parts.push(
            CompletedPart::builder()
                .part_number(number)
                .set_e_tag(sent.e_tag)
                .set_checksum_crc32(sent.checksum_crc32)
                .set_checksum_crc64_nvme(sent.checksum_crc64_nvme)
                .build(),
        );
        Ok(())
    }

    /// The size of an object, or nothing when there is none.
    pub async fn size(&self, object: &str) -> Result<Option<i64>> {
        let head = self.s3.head_object().bucket(&self.bucket).key(object);
        match head.send().await {
            Ok(head) => Ok(head.content_length),
            Err(e) if e.as_service_error().is_some_and(|e| e.is_not_found()) => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }

    /// The size and the bytes of an object, or nothing when there is none.
    pub async fn open(&self, object: &str) -> Result<Option<(i64, Content)>> {
        let get = self.s3.get_object().bucket(&self.bucket).key(object);
        match get.send().await {
            Ok(got) => {
                let bytes = stream::try_unfold(got.body, |mut body| async {
                    let bytes = body.try_next().await.map_err(std::io::Error::other)?;
                    Ok::<_, std::io::Error>(bytes.map(|bytes| (bytes, body)))
                });
                Ok(Some((got.content_length.unwrap_or(-1), Box::pin(bytes))))
            }
            Err(e) if e.as_service_error().is_some_and(|e| e.is_no_such_key()) => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }

    /// Takes away an object and what is left of unfinished attempts to write it. Only for an object
    /// that no row in `uploads` names. It is no error when there is nothing.
    pub async fn remove(&self, object: &str) -> Result<()> {
        let list = self.s3.list_multipart_uploads().bucket(&self.bucket);
        let unfinished = list.prefix(object).send().await.map_err(unavailable)?;
        for upload in unfinished.uploads() {
            if upload.key() != Some(object) {
                continue;
            }
            let abort = self.s3.abort_multipart_upload().bucket(&self.bucket);
            let abort = abort.key(object).set_upload_id(upload.upload_id.clone());
            match abort.send().await {
                Ok(_) => {}
                // Somebody else was faster.
                Err(e) if e.as_service_error().is_some_and(|e| e.is_no_such_upload()) => {}
                Err(e) => return Err(unavailable(e)),
            }
        }
        let delete = self.s3.delete_object().bucket(&self.bucket).key(object);
        delete.send().await.map_err(unavailable)?;
        Ok(())
    }
}
