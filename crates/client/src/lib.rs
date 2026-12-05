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
        let response = self.send(method, path, token, key, body).await?;
        let status = response.status().as_u16();
        let text = response.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text));
        Ok((status, body))
    }
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<reqwest::Response, reqwest::Error> {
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
        r.send().await
    }
}
