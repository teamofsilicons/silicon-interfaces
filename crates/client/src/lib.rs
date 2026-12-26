//! Stateless Silicon Interfaces API client.
pub mod endpoints;

pub struct Client {
    http: reqwest::Client,
    base: String,
}

/// A file for `POST /v1/interfaces/{id}/uploads?category=image|release`.
pub struct Upload {
    pub filename: String,
    pub content_type: String,
    pub body: reqwest::Body,
    pub len: u64,
}

impl Client {
    pub fn new(base: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            base: base.trim_end_matches('/').to_owned(),
        }
    }
    pub async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, reqwest::Error> {
        self.send(method, path, token, key, body)
            .await?
            .error_for_status()?
            .json()
            .await
    }
    /// Like [`Client::request`], but an API error comes back as its HTTP status and JSON body
    /// (`{"error":{"code","message"}}`) instead of being discarded.
    pub async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, serde_json::Value), reqwest::Error> {
        answer(self.send(method, path, token, key, body).await?).await
    }
    /// Sends a file's bytes as they are; `path` is e.g. `interfaces/potato/uploads?category=image`.
    pub async fn upload(
        &self,
        path: &str,
        token: &str,
        key: &str,
        file: Upload,
    ) -> Result<(u16, serde_json::Value), reqwest::Error> {
        let response = self
            .http
            .post(self.url(path))
            .bearer_auth(token)
            .header("Idempotency-Key", key)
            .header("X-Filename", encode(&file.filename))
            .header(reqwest::header::CONTENT_TYPE, file.content_type)
            .header(reqwest::header::CONTENT_LENGTH, file.len)
            .body(file.body)
            .send()
            .await?;
        answer(response).await
    }
    fn url(&self, path: &str) -> String {
        format!("{}/v1/{}", self.base, path.trim_start_matches('/'))
    }
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<reqwest::Response, reqwest::Error> {
        let mut r = self.http.request(method, self.url(path));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(k) = key {
            r = r.header("Idempotency-Key", k);
        }
        if let Some(b) = body {
            r = r.json(b);
        }
        r.send().await
    }
}

async fn answer(response: reqwest::Response) -> Result<(u16, serde_json::Value), reqwest::Error> {
    let status = response.status().as_u16();
    let text = response.text().await?;
    let body = serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text));
    Ok((status, body))
}

/// Percent-encodes a query value or the X-Filename header (RFC 3986 unreserved bytes kept).
pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
