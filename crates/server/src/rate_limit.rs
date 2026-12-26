//! How many requests a visitor may make in a minute, counted over all servers in PostgreSQL. Each
//! server counts in its own memory first, so that a flood from one address does not reach the
//! database. When the database can't count, this first count still applies.
use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ipnet::IpNet;
use serde_json::json;
use sqlx::PgPool;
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

impl Client {
    fn visitor(ip: Option<IpAddr>) -> Self {
        Self {
            ip,
            local_service: false,
        }
    }
}

/// Whose request this is. A proxy adds the address it sees to the end of X-Forwarded-For, so read
/// the list from its end and skip the proxies we trust. What stands before the first other address
/// was written by a stranger.
fn client(trusted: &[IpNet], peer: Option<SocketAddr>, headers: &HeaderMap) -> Client {
    let Some(peer) = peer.map(|peer| peer.ip().to_canonical()) else {
        return Client::visitor(None);
    };
    let forwarded: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .flat_map(|value| value.to_str().unwrap_or("not text").split(','))
        .collect();
    if peer.is_loopback() && forwarded.is_empty() {
        return Client {
            ip: Some(peer),
            local_service: true,
        };
    }
    let mut address = peer;
    for name in forwarded.iter().rev() {
        if !trusted.iter().any(|network| network.contains(&address)) {
            break;
        }
        match name.trim().parse::<IpAddr>() {
            Ok(ip) => address = ip.to_canonical(),
            Err(_) => return Client::visitor(None),
        }
    }
    Client::visitor(Some(address))
}

/// The networks in TRUSTED_PROXY_NETWORKS: `10.0.0.0/16, 2001:db8::/32`, or single addresses.
pub fn networks(list: &str) -> anyhow::Result<Vec<IpNet>> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let address = name.parse::<IpAddr>().map(IpNet::from);
            address.or_else(|_| name.parse()).map_err(|_| {
                anyhow::anyhow!("TRUSTED_PROXY_NETWORKS contains something that is no network")
            })
        })
        .collect()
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
    db: PgPool,
    trusted_proxies: Vec<IpNet>,
    developer_ip: Option<IpAddr>,
    site_token: Option<String>,
}

impl Limiter {
    pub fn new(
        db: PgPool,
        trusted_proxies: Vec<IpNet>,
        developer_ip: Option<IpAddr>,
        site_token: Option<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            buckets: Mutex::new(Buckets {
                clients: HashMap::new(),
                last_prune: Instant::now(),
            }),
            db,
            trusted_proxies,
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
        let visitor: IpAddr = visitor.parse().ok()?;
        Some(Client::visitor(Some(visitor.to_canonical())))
    }

    fn is_service(&self, client: Client) -> bool {
        client.local_service || (client.ip.is_some() && client.ip == self.developer_ip)
    }
    fn limit(&self, client: Client) -> u32 {
        if self.is_service(client) {
            SERVICE_LIMIT
        } else {
            CLIENT_LIMIT
        }
    }

    async fn allow(&self, client: Client) -> bool {
        self.allow_here(client) && self.allow_everywhere(client).await
    }

    /// The first guard: the count in the memory of this server.
    fn allow_here(&self, client: Client) -> bool {
        let (service, limit) = (self.is_service(client), self.limit(client));
        self.buckets
            .lock()
            .map(|mut buckets| buckets.allow(client, limit, Instant::now(), service))
            .unwrap_or(false)
    }

    /// The count that all servers share.
    async fn allow_everywhere(&self, client: Client) -> bool {
        if client.local_service {
            // Somebody on this very machine: no other server has the same visitor.
            return true;
        }
        let name = client.ip.map_or("unknown".into(), |ip| ip.to_string());
        let limit = self.limit(client) as i32;
        let count = sqlx::query_scalar::<_, i32>(
            "INSERT INTO rate_limits AS r (client,started_at,count) VALUES($1,now(),1)
             ON CONFLICT(client) DO UPDATE SET
              count=CASE WHEN r.started_at<=now()-$3*interval '1 second' THEN 1 ELSE LEAST(r.count+1,$2) END,
              started_at=CASE WHEN r.started_at<=now()-$3*interval '1 second' THEN now() ELSE r.started_at END
             RETURNING count",
        )
        .bind(name)
        .bind(limit + 1)
        .bind(WINDOW.as_secs() as i32)
        .fetch_one(&self.db);
        match tokio::time::timeout(Duration::from_secs(1), count).await {
            Ok(Ok(count)) => count <= limit,
            _ => {
                tracing::warn!(
                    "requests are only counted in this server: the database did not answer"
                );
                true
            }
        }
    }
}

/// Forgets visitors whose minute is over. One server at a time does this.
pub async fn forget(db: &PgPool) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await?;
    let mine: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(0x5349_524c_i64)
        .fetch_one(&mut *tx)
        .await?;
    if !mine {
        return Ok(0);
    }
    let old = sqlx::query("DELETE FROM rate_limits WHERE started_at<now()-$1*interval '1 second'")
        .bind(2 * WINDOW.as_secs() as i32)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(old.rows_affected())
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
        .unwrap_or_else(|| client(&limiter.trusted_proxies, peer, request.headers()));
    if !limiter.allow(client).await {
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
    fn only_trusted_proxies_name_the_visitor() {
        let trusted = networks("127.0.0.1/32, 10.1.0.0/16,2001:db8::/32,").unwrap();
        for (peer, forwarded, visitor) in [
            // The proxy adds the visitor at the end. What the visitor wrote before it counts nothing.
            ("10.1.2.3", &["203.0.113.9"][..], Some("203.0.113.9")),
            (
                "10.1.2.3",
                &["198.51.100.1, 203.0.113.9"],
                Some("203.0.113.9"),
            ),
            ("10.1.2.3", &["garbage, 203.0.113.9"], Some("203.0.113.9")),
            (
                "10.1.2.3",
                &["198.51.100.1", "203.0.113.9"],
                Some("203.0.113.9"),
            ),
            // Two proxies in a row, and a visitor behind IPv6.
            (
                "10.1.2.3",
                &["198.51.100.1,203.0.113.9,10.1.9.9"],
                Some("203.0.113.9"),
            ),
            (
                "::ffff:10.1.2.3",
                &["2001:db9::1, 2001:db8::7"],
                Some("2001:db9::1"),
            ),
            // The proxy itself, and somebody inside who comes through it.
            ("10.1.2.3", &[], Some("10.1.2.3")),
            ("10.1.2.3", &["10.1.7.7"], Some("10.1.7.7")),
            // Something no proxy writes.
            ("10.1.2.3", &["203.0.113.9, garbage"], None),
            // Everybody else is who they are.
            ("10.2.0.1", &["203.0.113.9"], Some("10.2.0.1")),
            ("198.51.100.5", &["203.0.113.9"], Some("198.51.100.5")),
        ] {
            let mut headers = HeaderMap::new();
            for value in forwarded {
                headers.append("x-forwarded-for", HeaderValue::from_static(value));
            }
            let peer = SocketAddr::new(peer.parse().unwrap(), 1234);
            let found = client(&trusted, Some(peer), &headers);
            let wanted = visitor.map(|v| v.parse().unwrap());
            assert_eq!(
                found,
                Client::visitor(wanted),
                "{peer} forwarded {forwarded:?}"
            );
            // Without the setting nobody is trusted.
            let found = client(&[], Some(peer), &headers);
            assert_eq!(found.ip, Some(peer.ip().to_canonical()));
        }
        let local = Some("127.0.0.1:1".parse().unwrap());
        assert!(client(&[], local, &HeaderMap::new()).local_service);
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert!(!client(&[], local, &headers).local_service);
        assert_eq!(client(&trusted, None, &headers).ip, None);
        assert_eq!(networks("").unwrap(), []);
        assert!(networks("10.0.0.0/33").is_err() && networks("proxy").is_err());
    }

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
    async fn all_servers_count_together_and_go_on_alone_without_the_database() {
        let (app, _, task, admin, name) = crate::tests::setup(0).await;
        let developer = "198.51.100.7".parse().unwrap();
        let server = || Limiter::new(app.db.clone(), vec![], Some(developer), None);
        let (one, two) = (server(), server());
        let visitor = |ip: &str| Client::visitor(Some(ip.parse().unwrap()));
        let ask = async |visitor: Client, times: usize| {
            let mut allowed = 0;
            for n in 0..times {
                let server = if n % 2 == 0 { &one } else { &two };
                allowed += usize::from(server.allow(visitor).await);
            }
            allowed
        };
        assert_eq!(ask(visitor("203.0.113.9"), 130).await, 120);
        assert_eq!(ask(visitor("203.0.113.10"), 10).await, 10);
        assert_eq!(ask(Client::visitor(None), 3).await, 3);
        assert_eq!(ask(Client::visitor(Some(developer)), 130).await, 130);
        // The first guard: this server alone lets no more than the limit through to the database.
        let flood = visitor("203.0.113.11");
        for _ in 0..500 {
            one.allow(flood).await;
        }
        let counted: i32 =
            sqlx::query_scalar("SELECT count FROM rate_limits WHERE client='203.0.113.11'")
                .fetch_one(&app.db)
                .await
                .unwrap();
        assert_eq!(counted, 120);
        // A new minute.
        sqlx::query("UPDATE rate_limits SET started_at=now()-interval '61 seconds'")
            .execute(&app.db)
            .await
            .unwrap();
        assert!(server().allow(visitor("203.0.113.9")).await);
        assert_eq!(forget(&app.db).await.unwrap(), 0);
        sqlx::query(
            "UPDATE rate_limits SET started_at=now()-interval '3 minutes' WHERE client<>'203.0.113.9'",
        )
        .execute(&app.db)
        .await
        .unwrap();
        assert_eq!(forget(&app.db).await.unwrap(), 4);
        // The table is gone, as if the database had a fault: each server counts alone.
        sqlx::query("DROP TABLE rate_limits")
            .execute(&app.db)
            .await
            .unwrap();
        let alone = server();
        let mut allowed = 0;
        for _ in 0..130 {
            allowed += u32::from(alone.allow(visitor("203.0.113.12")).await);
        }
        assert_eq!(allowed, CLIENT_LIMIT);
        crate::tests::cleanup(app, task, admin, name).await;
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

    #[tokio::test]
    async fn only_the_sites_secret_lets_it_name_a_visitor() {
        let secret = "fixture-site-token-of-32-characters";
        let request = |token: &str, visitor: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("x-interfaces-site-token", token.parse().unwrap());
            headers.insert("x-interfaces-visitor", visitor.parse().unwrap());
            headers
        };
        let db = PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
        let limiter = Limiter::new(db.clone(), vec![], None, Some(secret.into()));
        let named = limiter.visitor(&request(secret, "203.0.113.9")).unwrap();
        assert_eq!(named.ip, Some("203.0.113.9".parse().unwrap()));
        assert!(!named.local_service);
        assert_eq!(limiter.visitor(&request("wrong", "203.0.113.9")), None);
        assert_eq!(limiter.visitor(&request(secret, "unknown")), None);
        assert_eq!(limiter.visitor(&HeaderMap::new()), None);
        let without = Limiter::new(db, vec![], None, None);
        assert_eq!(without.visitor(&request("", "203.0.113.9")), None);
    }
}
