//! Bounded per-source admission. Only the local reverse proxy may supply the
//! single X-Forwarded-For address that it overwrites from its TCP peer.
use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const WINDOW: Duration = Duration::from_secs(60);
const CLIENT_LIMIT: u32 = 120;
const SERVICE_LIMIT: u32 = 12_000;
const MAX_CLIENTS: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Client {
    ip: Option<IpAddr>,
    local_service: bool,
}

fn client(peer: Option<SocketAddr>, headers: &HeaderMap) -> Client {
    let peer_ip = peer.map(|p| p.ip());
    if peer_ip.is_some_and(|ip| ip.is_loopback()) {
        if let Some(value) = headers.get(header::HeaderName::from_static("x-forwarded-for")) {
            // Multiple addresses, malformed values and non-UTF8 are never trusted.
            return Client {
                ip: value.to_str().ok().and_then(|v| v.trim().parse().ok()),
                local_service: false,
            };
        }
        return Client {
            ip: peer_ip,
            local_service: true,
        };
    }
    Client {
        ip: peer_ip,
        local_service: false,
    }
}

struct Bucket {
    started: Instant,
    count: u32,
}

struct Buckets {
    clients: HashMap<Client, Bucket>,
    last_prune: Instant,
}

impl Buckets {
    fn allow(&mut self, client: Client, limit: u32, now: Instant, trusted: bool) -> bool {
        if now.duration_since(self.last_prune) >= WINDOW {
            self.clients
                .retain(|_, bucket| now.duration_since(bucket.started) < WINDOW);
            self.last_prune = now;
        }
        // Reserve a handful of slots for the configured Developer address and
        // the local catalog even if anonymous clients fill the public table.
        let capacity = if trusted {
            MAX_CLIENTS + 3
        } else {
            MAX_CLIENTS
        };
        if !self.clients.contains_key(&client) && self.clients.len() >= capacity {
            return false;
        }
        let bucket = self.clients.entry(client).or_insert(Bucket {
            started: now,
            count: 0,
        });
        if now.duration_since(bucket.started) >= WINDOW {
            *bucket = Bucket {
                started: now,
                count: 0,
            };
        }
        if bucket.count >= limit {
            return false;
        }
        bucket.count += 1;
        true
    }
}

pub struct Limiter {
    buckets: Mutex<Buckets>,
    developer_ip: Option<IpAddr>,
    site_token: Option<String>,
}

impl Limiter {
    pub fn new(developer_ip: Option<IpAddr>, site_token: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            buckets: Mutex::new(Buckets {
                clients: HashMap::new(),
                last_prune: Instant::now(),
            }),
            developer_ip,
            site_token,
        })
    }

    /// The pages run on Vercel, where all visitors share a few changing addresses. A request with
    /// the site's secret is counted against the visitor it names instead.
    fn visitor(&self, headers: &HeaderMap) -> Option<Client> {
        let given = headers.get("x-interfaces-site-token")?;
        let expected = self.site_token.as_ref()?;
        if !bool::from(given.as_bytes().ct_eq(expected.as_bytes())) {
            return None;
        }
        let visitor = headers.get("x-interfaces-visitor")?.to_str().ok()?;
        Some(Client {
            ip: Some(visitor.parse().ok()?),
            local_service: false,
        })
    }

    fn allow(&self, client: Client) -> bool {
        let trusted =
            client.local_service || (client.ip.is_some() && client.ip == self.developer_ip);
        let limit = if trusted { SERVICE_LIMIT } else { CLIENT_LIMIT };
        self.buckets
            .lock()
            .map(|mut buckets| buckets.allow(client, limit, Instant::now(), trusted))
            .unwrap_or(false)
    }
}

pub async fn enforce(
    State(limiter): State<Arc<Limiter>>,
    request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|p| p.0);
    let client = limiter
        .visitor(request.headers())
        .unwrap_or_else(|| client(peer, request.headers()));
    if !limiter.allow(client) {
        let mut response = (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":{"code":"rate_limited","message":"Too many requests. Please try again shortly."}}))).into_response();
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, "60".parse().unwrap());
        return response;
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn forwarded_header_only_applies_to_local_proxy_and_requires_one_ip() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(
            client(Some("198.51.100.5:1234".parse().unwrap()), &headers).ip,
            Some("198.51.100.5".parse().unwrap())
        );
        assert_eq!(
            client(Some("127.0.0.1:1234".parse().unwrap()), &headers).ip,
            Some("203.0.113.9".parse().unwrap())
        );
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.9, 198.51.100.5"),
        );
        assert_eq!(
            client(Some("127.0.0.1:1234".parse().unwrap()), &headers).ip,
            None
        );
        assert_eq!(client(None, &headers).ip, None);
    }

    #[test]
    fn limits_are_per_client_and_reset_after_a_window() {
        let now = Instant::now();
        let mut buckets = Buckets {
            clients: HashMap::new(),
            last_prune: now,
        };
        let a = Client {
            ip: Some("192.0.2.1".parse().unwrap()),
            local_service: false,
        };
        let b = Client {
            ip: Some("192.0.2.2".parse().unwrap()),
            local_service: false,
        };
        assert!(buckets.allow(a, 2, now, false));
        assert!(buckets.allow(a, 2, now, false));
        assert!(!buckets.allow(a, 2, now, false));
        assert!(buckets.allow(b, 2, now, false));
        assert!(buckets.allow(a, 2, now + WINDOW, false));
    }

    #[test]
    fn full_map_rejects_new_clients_without_unbounded_allocation() {
        let now = Instant::now();
        let mut buckets = Buckets {
            clients: HashMap::new(),
            last_prune: now,
        };
        for n in 0..MAX_CLIENTS {
            let ip = IpAddr::V4(std::net::Ipv4Addr::from(n as u32));
            assert!(buckets.allow(
                Client {
                    ip: Some(ip),
                    local_service: false
                },
                1,
                now,
                false
            ));
        }
        let extra = Client {
            ip: Some("203.0.113.99".parse().unwrap()),
            local_service: false,
        };
        assert!(!buckets.allow(extra, 1, now, false));
        assert_eq!(buckets.clients.len(), MAX_CLIENTS);
        assert!(buckets.allow(extra, 1, now, true));
        assert!(buckets.allow(extra, 1, now + WINDOW, false));
    }

    #[test]
    fn only_the_sites_secret_lets_it_name_a_visitor() {
        let secret = "fixture-site-token-of-32-characters";
        let request = |token: &str, visitor: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("x-interfaces-site-token", token.parse().unwrap());
            headers.insert("x-interfaces-visitor", visitor.parse().unwrap());
            headers
        };
        let limiter = Limiter::new(None, Some(secret.into()));
        let named = limiter.visitor(&request(secret, "203.0.113.9")).unwrap();
        assert_eq!(named.ip, Some("203.0.113.9".parse().unwrap()));
        assert!(!named.local_service);
        assert_eq!(limiter.visitor(&request("wrong", "203.0.113.9")), None);
        assert_eq!(limiter.visitor(&request(secret, "unknown")), None);
        assert_eq!(limiter.visitor(&HeaderMap::new()), None);
        let without = Limiter::new(None, None);
        assert_eq!(without.visitor(&request("", "203.0.113.9")), None);
    }
}
