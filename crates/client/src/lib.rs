//! Stateless Silicon Interfaces API client.
pub struct Client {
    http: reqwest::Client,
    base: String,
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
        let mut r = self.http.request(
            method,
            format!("{}/v1/{}", self.base, path.trim_start_matches('/')),
        );
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(k) = key {
            r = r.header("Idempotency-Key", k);
        }
        if let Some(b) = body {
            r = r.json(b);
        }
        r.send().await?.error_for_status()?.json().await
    }
}
