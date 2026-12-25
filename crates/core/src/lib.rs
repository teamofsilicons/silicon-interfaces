//! Interface registry types and validation, independent of HTTP and storage.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
mod signin;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Unverified,
    Verified,
    Trusted,
}
impl Default for Kind {
    fn default() -> Self {
        Self::Unverified
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    #[serde(skip)]
    pub publishing: silicon_publishing_policy::Context,
    #[serde(skip)]
    pub publishing_error: Option<String>,
    #[serde(skip)]
    pub app_audience: String,
    pub uuid: String,
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub pfp_url: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub platform: String,
    pub upload_id: String,
    pub url: String,
    pub filename: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub notes: String,
    pub created_at: String,
    pub assets: Vec<ReleaseAsset>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Interface {
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub organization_id: Option<String>,
    #[serde(default)]
    pub author_organizations: Vec<String>,
    /// UTC Unix seconds. Deleted IDs stay reserved even after recovery expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<i64>,
    #[serde(default)]
    pub organization_name: Option<String>,
    #[serde(default)]
    pub organization_access: silicon_publishing_policy::ResourcePolicy,
    #[serde(default = "public_visibility")]
    pub visibility: String,
    pub interface_id: String,
    pub name: String,
    #[serde(default)]
    pub logo_url: Option<String>,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub app_ids: Vec<String>,
    #[serde(default)]
    pub app_descriptions: BTreeMap<String, String>,
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// The current Cell broker, maintained only by the Cell-link operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_broker: Option<CellBroker>,
    #[serde(default = "object")]
    pub branding: Value,
    #[serde(default = "object")]
    pub signin_config: Value,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub website_url: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub published: bool,
    pub revision: i64,
    pub creators: Vec<Account>,
    #[serde(default)]
    pub releases: Vec<Release>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CellBroker {
    pub cell_id: String,
    pub callback_url: String,
    pub generation: i64,
    #[serde(default = "broker_active")]
    pub active: bool,
}
fn broker_active() -> bool {
    true
}
impl CellBroker {
    pub fn succeeds(&self, previous: Option<&Self>) -> bool {
        self.generation > 0
            && match previous {
                None => true,
                Some(old) => {
                    (self.generation > old.generation
                        && (self.active
                            || (self.cell_id == old.cell_id
                                && self.callback_url == old.callback_url)))
                        || (self.generation == old.generation && self == old)
                }
            }
    }
}
fn object() -> Value {
    json!({})
}
fn public_visibility() -> String {
    "public".into()
}
pub fn valid_id(id: &str) -> bool {
    (3..=30).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}
pub fn valid_app_id(id: &str) -> bool {
    ((3..=30).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')))
        || ((2..=40).contains(&id.len())
            && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
}
pub const PLATFORMS: &[&str] = &["web", "macos", "windows", "linux", "android", "ios"];
pub fn http_url(value: &str, allow_local: bool) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| "Use a complete URL.".to_string())?;
    let local = allow_local
        && url.host_str().is_some_and(|host| {
            matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost")
        });
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
        || !(url.scheme() == "https" || (local && url.scheme() == "http"))
    {
        return Err("Use HTTPS, or HTTP on localhost for local development, without credentials in the URL.".into());
    }
    if value.len() > 4096 {
        return Err("URL is too long.".into());
    }
    Ok(())
}

/// Public listing URLs must not make another visitor's browser contact its own loopback services.
pub fn public_listing_url(value: &str, allow_local: bool) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| "Use a complete URL.".to_string())?;
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .trim_end_matches('.');
    let localhost =
        host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost");
    let local_v4 = |v4: std::net::Ipv4Addr| {
        v4.is_loopback()
            || v4.is_private()
            || v4.is_link_local()
            || v4.is_unspecified()
            || v4.is_broadcast()
    };
    let local_ip = host
        .parse::<std::net::IpAddr>()
        .ok()
        .is_some_and(|ip| match ip {
            std::net::IpAddr::V4(v4) => local_v4(v4),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
                    || v6.to_ipv4_mapped().is_some_and(local_v4)
            }
        });
    if !allow_local && (localhost || local_ip) {
        return Err(
            "Public listing URLs cannot point to localhost or a private network address.".into(),
        );
    }
    http_url(value, allow_local)
}
impl Interface {
    pub fn permits(
        &self,
        actor: &Account,
        permission: silicon_publishing_policy::Permission,
    ) -> bool {
        self.deleted_at.is_none() && self.has_permission(actor, permission)
    }
    pub fn has_permission(
        &self,
        actor: &Account,
        permission: silicon_publishing_policy::Permission,
    ) -> bool {
        actor.publishing.author_allows(
            &self.author_organizations,
            silicon_publishing_policy::ResourceKind::Interfaces,
            permission,
        ) || self.organization_id.as_ref().map_or_else(
            || self.is_creator(&actor.uuid),
            |org| {
                actor.publishing.allows(
                    org,
                    silicon_publishing_policy::ResourceKind::Interfaces,
                    &self.organization_access,
                    permission,
                )
            },
        )
    }
    pub fn visible(&self, actor: Option<&Account>) -> bool {
        if self.deleted_at.is_some() {
            return false;
        }
        actor.is_some_and(|a| self.permits(a, silicon_publishing_policy::Permission::Read))
            || (self.published
                && (self.visibility == "public"
                    || self.organization_id.as_ref().is_some_and(|org| {
                        actor.is_some_and(|a| {
                            a.publishing.audience_allows(
                                org,
                                silicon_publishing_policy::ResourceKind::Interfaces,
                                &self.organization_access,
                            )
                        })
                    })))
    }
    pub fn validate_public_urls(&self, allow_local: bool) -> Result<(), String> {
        for url in self
            .logo_url
            .iter()
            .chain(self.cover_url.iter())
            .chain(self.images.iter())
            .chain(self.website_url.iter())
            .chain(self.links.iter().map(|link| &link.url))
        {
            public_listing_url(url, allow_local)?;
        }
        Ok(())
    }
    pub fn is_creator(&self, uuid: &str) -> bool {
        self.creators.iter().any(|c| c.uuid == uuid)
    }
    pub fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.interface_id) {
            return Err(
                "interface_id must be 3–30 lowercase letters, digits, hyphens or underscores."
                    .into(),
            );
        }
        if self.name.trim().is_empty() || self.name.len() > 160 {
            return Err("Name must contain 1–160 characters.".into());
        }
        if self.creators.is_empty() && self.organization_id.is_none() {
            return Err("An interface must retain at least one creator.".into());
        }
        if self.kind != Kind::Trusted && self.app_ids.is_empty() {
            return Err("Choose at least one app for an unverified or verified interface.".into());
        }
        if self.app_ids.len() > 100
            || self.app_ids.iter().any(|id| !valid_app_id(id))
            || self.app_ids.iter().collect::<BTreeSet<_>>().len() != self.app_ids.len()
        {
            return Err("Choose at most 100 distinct valid app IDs.".into());
        }
        if self.app_descriptions.len() > 100
            || self
                .app_descriptions
                .iter()
                .any(|(id, reason)| !self.app_ids.contains(id) || reason.len() > 500)
        {
            return Err(
                "App explanations must refer to selected apps and be at most 500 characters each."
                    .into(),
            );
        }
        if self.description.len() > 20000
            || self.images.len() > 20
            || self.links.len() > 20
            || self.redirect_uris.len() > 50
            || self.allowed_origins.len() > 50
        {
            return Err("Interface details exceed their supported size.".into());
        }
        for url in self
            .logo_url
            .iter()
            .chain(self.cover_url.iter())
            .chain(self.images.iter())
            .chain(self.website_url.iter())
        {
            http_url(url, true)?;
        }
        for link in &self.links {
            if link.label.trim().is_empty() || link.label.len() > 100 {
                return Err("Links need a label of 1–100 characters.".into());
            }
            http_url(&link.url, true)?;
        }
        for uri in &self.redirect_uris {
            http_url(uri, true)?;
            if url::Url::parse(uri).unwrap().fragment().is_some() {
                return Err("Redirect URLs cannot have fragments.".into());
            }
        }
        for origin in &self.allowed_origins {
            http_url(origin, true)?;
            let u = url::Url::parse(origin).unwrap();
            if u.origin().ascii_serialization() != *origin {
                return Err(
                    "An allowed origin contains only scheme, host and optional port.".into(),
                );
            }
        }
        if self
            .platforms
            .iter()
            .any(|p| !PLATFORMS.contains(&p.as_str()))
        {
            return Err(
                "Choose supported platform IDs: web, macos, windows, linux, android, ios.".into(),
            );
        }
        if !self.branding.is_object() || self.branding.to_string().len() > 65536 {
            return Err("Branding must be an object no larger than 64 KiB.".into());
        }
        signin::reject_credentials(&self.branding)?;
        signin::validate(&self.signin_config)?;
        Ok(())
    }
    pub fn readiness(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if self.description.trim().is_empty() {
            missing.push("Add a description.".into());
        }
        if self.logo_url.is_none() {
            missing.push("Add a logo.".into());
        }
        if self.platforms.is_empty() {
            missing.push("Choose supported platforms.".into());
        }
        if self.platforms.iter().any(|p| p == "web") && self.website_url.is_none() {
            missing.push("Add a website for the web platform.".into());
        }
        for p in self.platforms.iter().filter(|p| p.as_str() != "web") {
            if !self
                .releases
                .iter()
                .any(|r| r.assets.iter().any(|a| &a.platform == p))
            {
                missing.push(format!("Upload a release for {p}."));
            }
        }
        missing
    }
    pub fn public_view(&self) -> Value {
        json!({"author_organizations":self.author_organizations,"organization_id":self.organization_id,"organization_name":self.organization_name,"visibility":self.visibility,"interface_id":self.interface_id,"name":self.name,"logo_url":self.logo_url,"description":self.description,"website_url":self.website_url,"cover_url":self.cover_url,"images":self.images,"platforms":self.platforms,"links":self.links,"published":self.published,"creators":self.creators,"releases":self.releases})
    }
    /// Filter old listing URLs at the public boundary as well as validating new writes.
    pub fn public_view_filtered(&self, allow_local: bool) -> Value {
        let mut view = self.public_view();
        for field in ["logo_url", "cover_url", "website_url"] {
            if view[field]
                .as_str()
                .is_some_and(|url| public_listing_url(url, allow_local).is_err())
            {
                view[field] = Value::Null;
            }
        }
        for field in ["images", "links"] {
            if let Some(values) = view[field].as_array_mut() {
                values.retain(|item| {
                    let url = if field == "links" {
                        item["url"].as_str()
                    } else {
                        item.as_str()
                    };
                    url.is_some_and(|url| public_listing_url(url, allow_local).is_ok())
                });
            }
        }
        if let Some(releases) = view["releases"].as_array_mut() {
            for release in releases {
                if let Some(assets) = release["assets"].as_array_mut() {
                    assets.retain(|asset| {
                        asset["url"]
                            .as_str()
                            .is_some_and(|url| public_listing_url(url, allow_local).is_ok())
                    });
                }
            }
        }
        view
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cell_broker_generation_cannot_be_rewound_or_reused_for_another_cell() {
        let one = CellBroker {
            cell_id: "one".into(),
            callback_url: "https://one.example/interface-auth/callback".into(),
            generation: 1,
            active: true,
        };
        let two = CellBroker {
            cell_id: "two".into(),
            callback_url: "https://two.example/interface-auth/callback".into(),
            generation: 2,
            active: true,
        };
        assert!(one.succeeds(None));
        assert!(one.succeeds(Some(&one)));
        assert!(two.succeeds(Some(&one)));
        assert!(!one.succeeds(Some(&two)));
        let conflicting = CellBroker {
            generation: 2,
            ..one
        };
        assert!(!conflicting.succeeds(Some(&two)));
        let tombstone = CellBroker {
            cell_id: two.cell_id.clone(),
            callback_url: two.callback_url.clone(),
            generation: 3,
            active: false,
        };
        assert!(tombstone.succeeds(Some(&two)));
        assert!(tombstone.succeeds(Some(&tombstone)));
        assert!(!two.succeeds(Some(&tombstone)));
    }
    fn sample() -> Interface {
        serde_json::from_value(json!({"interface_id":"potato","name":"Potato","app_ids":["write"],"revision":1,"creators":[{"uuid":"a","id":"c:owner","display_name":"Owner"}]})).unwrap()
    }
    #[test]
    fn rejects_empty_app_list_except_trusted() {
        let mut i = sample();
        i.app_ids.clear();
        assert!(i.validate().is_err());
        i.kind = Kind::Trusted;
        assert!(i.validate().is_ok());
    }
    #[test]
    fn legacy_app_ids_remain_usable() {
        let mut i = sample();
        i.app_ids = vec!["dm".into(), "briefcase".into()];
        assert!(i.validate().is_ok());
    }
    #[test]
    fn public_data_does_not_reveal_security_configuration() {
        let mut i = sample();
        i.kind = Kind::Trusted;
        i.redirect_uris
            .push("https://example.com/private-callback".into());
        i.cell_broker = Some(CellBroker {
            cell_id: "private-cell".into(),
            callback_url: "https://example.com/interface-auth/callback".into(),
            generation: 1,
            active: true,
        });
        let public = i.public_view();
        assert!(public.get("kind").is_none());
        assert!(public.get("redirect_uris").is_none());
        assert!(public.get("app_ids").is_none());
        assert!(public.get("cell_broker").is_none());
    }
    #[test]
    fn cannot_publish_a_platform_without_a_download() {
        let mut i = sample();
        i.description = "A potato tool".into();
        i.logo_url = Some("https://example.com/logo.png".into());
        i.platforms = vec!["android".into()];
        assert_eq!(i.readiness(), vec!["Upload a release for android."]);
    }
    #[test]
    fn only_http_local_or_https_without_credentials() {
        assert!(http_url("javascript:alert(1)", true).is_err());
        assert!(http_url("https://user:pass@example.com", true).is_err());
        assert!(http_url("http://example.com", true).is_err());
        assert!(http_url("http://localhost:9000/callback", true).is_ok());
        assert!(
            http_url(
                "http://cell.cells.localhost:8674/interface-auth/callback",
                true
            )
            .is_ok()
        );
        assert!(http_url("http://localhost.evil.example/callback", true).is_err());
    }
    #[test]
    fn public_listing_rejects_local_addresses_unless_explicitly_enabled() {
        for url in [
            "http://127.0.0.1:8670/file",
            "https://localhost/file",
            "https://preview.localhost/file",
            "https://10.0.0.1/file",
            "https://[::1]/file",
            "https://[::ffff:127.0.0.1]/file",
        ] {
            assert!(public_listing_url(url, false).is_err(), "{url}");
        }
        assert!(public_listing_url("http://127.0.0.1:8670/file", true).is_ok());
        assert!(public_listing_url("https://cdn.example.com/file", false).is_ok());
        let mut i = sample();
        i.logo_url = Some("https://localhost/logo".into());
        assert!(i.validate_public_urls(false).is_err());
        i.logo_url = None;
        i.redirect_uris
            .push("http://localhost:8672/callback".into());
        i.allowed_origins.push("http://localhost:8672".into());
        assert!(i.validate().is_ok());
        assert!(i.validate_public_urls(false).is_ok());
        i.logo_url = Some("https://localhost/logo".into());
        i.images = vec![
            "https://10.0.0.1/screen".into(),
            "https://cdn.example.com/screen".into(),
        ];
        i.links = vec![Link {
            label: "unsafe".into(),
            url: "https://127.0.0.1/link".into(),
        }];
        let public = i.public_view_filtered(false);
        assert!(public["logo_url"].is_null());
        assert_eq!(public["images"], json!(["https://cdn.example.com/screen"]));
        assert_eq!(public["links"], json!([]));
    }
    #[test]
    fn origins_are_exact() {
        let mut i = sample();
        i.allowed_origins = vec!["https://example.com/extra".into()];
        assert!(i.validate().is_err());
        i.allowed_origins = vec!["https://example.com".into()];
        assert!(i.validate().is_ok());
    }
}
