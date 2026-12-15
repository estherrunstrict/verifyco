//! What the pages add to the funnel: whether both submits to a room came from one client, and a
//! partner's interest in the verified Clean Pass. Neither stores anything about a person.

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::rooms::{ParticipantToken, RoomId, RoomKey, RoomStatus, SubmitOutcome};

/// A random id for the browser, so a second submit from the same browser can be recognised.
const COOKIE: &str = "vc_client";
const COOKIE_BYTES: usize = 16;
/// A little longer than a room stays open.
const COOKIE_MAX_AGE_SECS: u32 = 8 * 24 * 60 * 60;

/// The cookie mark and the network mark, as stored on the sealed input.
type StoredMarks = (Option<Vec<u8>>, Option<Vec<u8>>);

pub fn routes(pool: PgPool) -> Router {
    Router::new()
        .route("/api/r/{token}/interest", post(interest))
        .with_state(pool)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCidr;

impl std::fmt::Display for InvalidCidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid CIDR entry")
    }
}

impl std::error::Error for InvalidCidr {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cidr {
    V4 { network: u32, mask: u32 },
    V6 { network: u128, mask: u128 },
}

impl Cidr {
    pub fn parse(raw: &str) -> Result<Self, InvalidCidr> {
        let (addr_str, prefix_str) = raw.trim().split_once('/').ok_or(InvalidCidr)?;
        let addr: IpAddr = addr_str.trim().parse().map_err(|_| InvalidCidr)?;
        let prefix: u8 = prefix_str.trim().parse().map_err(|_| InvalidCidr)?;
        match addr {
            IpAddr::V4(v4) => {
                if prefix > 32 {
                    return Err(InvalidCidr);
                }
                Ok(Self::ipv4(v4, prefix))
            }
            IpAddr::V6(v6) => {
                if prefix > 128 {
                    return Err(InvalidCidr);
                }
                if prefix >= 96
                    && let Some(v4) = v6.to_ipv4_mapped()
                {
                    return Ok(Self::ipv4(v4, prefix - 96));
                }
                let mask = if prefix == 0 {
                    0u128
                } else {
                    u128::MAX << (128 - prefix)
                };
                Ok(Self::V6 {
                    network: u128::from(v6) & mask,
                    mask,
                })
            }
        }
    }

    fn ipv4(v4: Ipv4Addr, prefix: u8) -> Self {
        let mask = if prefix == 0 {
            0u32
        } else {
            u32::MAX << (32 - prefix)
        };
        Self::V4 {
            network: u32::from(v4) & mask,
            mask,
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (*self, canonical_ip(ip)) {
            (Self::V4 { network, mask }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == network,
            (Self::V6 { network, mask }, IpAddr::V6(v6)) => (u128::from(v6) & mask) == network,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrustedProxies {
    cidrs: Arc<[Cidr]>,
}

impl TrustedProxies {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn parse(raw: &str) -> Result<Self, InvalidCidr> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::empty());
        }
        let mut cidrs = Vec::new();
        for part in trimmed.split(',') {
            let item = part.trim();
            if item.is_empty() {
                return Err(InvalidCidr);
            }
            cidrs.push(Cidr::parse(item)?);
        }
        Ok(Self {
            cidrs: Arc::from(cidrs),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.cidrs.is_empty()
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        self.cidrs.iter().any(|cidr| cidr.contains(ip))
    }
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddr(pub Option<IpAddr>);

impl ClientAddr {
    pub fn bucket_ip(self) -> IpAddr {
        self.0.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientAddr {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let trusted = parts.extensions.get::<TrustedProxies>();
        Ok(Self(resolve_client_ip(peer, &parts.headers, trusted)))
    }
}

/// What a request says about the browser that sent it. The raw values live only in this value for
/// the length of the request; only marks keyed by the room key are stored.
pub struct Client {
    cookie: Option<String>,
    net: Option<String>,
}

impl<S: Send + Sync> FromRequestParts<S> for Client {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let trusted = parts.extensions.get::<TrustedProxies>();
        Ok(Client {
            cookie: client_cookie(&parts.headers),
            net: resolve_client_ip(peer, &parts.headers, trusted).map(|ip| {
                let agent = parts
                    .headers
                    .get(header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                format!("{ip}\n{agent}")
            }),
        })
    }
}

fn resolve_client_ip(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted: Option<&TrustedProxies>,
) -> Option<IpAddr> {
    match trusted {
        Some(list) => client_ip(peer, headers, list),
        None => peer.map(canonical_ip),
    }
}

pub fn client_ip(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted: &TrustedProxies,
) -> Option<IpAddr> {
    let peer = canonical_ip(peer?);
    if !trusted.contains(peer) {
        return Some(peer);
    }
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .flat_map(|v| v.as_bytes().split(|&b| b == b','))
        .map(<[u8]>::trim_ascii)
        .rfind(|s| !s.is_empty())
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.parse::<IpAddr>().ok())
        .map(canonical_ip);
    Some(forwarded.unwrap_or(peer))
}

fn client_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value.to_owned())
        .filter(|value| {
            value.len() == COOKIE_BYTES * 2
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Gives a browser a client cookie with the first page it loads, and renews it with every page
/// after that, so it lasts 8 days past the browser's last visit.
pub async fn client_cookie_layer(request: Request, next: Next) -> Response {
    let wants = request.method() == Method::GET;
    let known = client_cookie(request.headers());
    let mut response = next.run(request).await;
    let is_page = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    if wants && is_page {
        let id = known.unwrap_or_else(|| {
            let mut id = [0u8; COOKIE_BYTES];
            rand::fill(&mut id);
            id.iter().map(|b| format!("{b:02x}")).collect()
        });
        let cookie =
            format!("{COOKIE}={id}; Path=/; Max-Age={COOKIE_MAX_AGE_SECS}; HttpOnly; SameSite=Lax");
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

/// A submitter's client, as SHA-256 over the room key and one signal. Only someone who holds the
/// room key can test a guess against a mark, and the server never stores that key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks {
    cookie: Option<[u8; 32]>,
    net: Option<[u8; 32]>,
}

impl Marks {
    pub fn of(client: &Client, room: RoomId, key: &RoomKey) -> Self {
        let mark = |kind: &str, value: &str| -> [u8; 32] {
            let mut h = Sha256::new();
            for part in [
                "verifyco-client-v1",
                &key.to_hex(),
                &room.0.to_string(),
                kind,
                value,
            ] {
                h.update((part.len() as u64).to_be_bytes());
                h.update(part.as_bytes());
            }
            h.finalize().into()
        };
        Self {
            cookie: client.cookie.as_deref().map(|c| mark("cookie", c)),
            net: client.net.as_deref().map(|n| mark("net", n)),
        }
    }

    fn from_stored(cookie: Option<Vec<u8>>, net: Option<Vec<u8>>) -> Self {
        Self {
            cookie: cookie.and_then(|c| c.try_into().ok()),
            net: net.and_then(|n| n.try_into().ok()),
        }
    }
}

/// Whether two submits came from one client: the same browser cookie, or the same address and
/// user agent. None when no signal was present on both sides.
pub fn same_client(first: &Marks, second: &Marks) -> Option<bool> {
    let mut compared = false;
    for pair in [(first.cookie, second.cookie), (first.net, second.net)] {
        if let (Some(a), Some(b)) = pair {
            if a == b {
                return Some(true);
            }
            compared = true;
        }
    }
    compared.then_some(false)
}

/// Wraps one submit. It reads the waiting submit's marks before the submit can delete them, and
/// records this submit's marks or the comparison after it succeeds. A failure here is logged and
/// never fails the submit: the funnel then counts the room as unknown.
pub struct SubmitProbe {
    room: RoomId,
    marks: Marks,
    waiting: Option<Marks>,
}

impl SubmitProbe {
    pub async fn before(pool: &PgPool, room: RoomId, key: &RoomKey, client: &Client) -> Self {
        let waiting: Result<Option<StoredMarks>, _> = sqlx::query_as(
            "SELECT client_cookie_mark, client_net_mark FROM sealed_inputs WHERE room_id = $1",
        )
        .bind(room.0)
        .fetch_optional(pool)
        .await;
        let waiting = match waiting {
            Ok(row) => row.map(|(cookie, net)| Marks::from_stored(cookie, net)),
            Err(err) => {
                tracing::error!(error = %err, "reading client marks failed");
                None
            }
        };
        Self {
            room,
            marks: Marks::of(client, room, key),
            waiting,
        }
    }

    pub async fn after(self, pool: &PgPool, outcome: SubmitOutcome) {
        let result = match (outcome.from, outcome.to) {
            (RoomStatus::Created, RoomStatus::WaitingForPartner) => {
                sqlx::query(
                    "UPDATE sealed_inputs SET client_cookie_mark = $2, client_net_mark = $3
                     WHERE room_id = $1",
                )
                .bind(self.room.0)
                .bind(self.marks.cookie.as_ref().map(|m| &m[..]))
                .bind(self.marks.net.as_ref().map(|m| &m[..]))
                .execute(pool)
                .await
            }
            (_, RoomStatus::Opened) => {
                let Some(same) = self
                    .waiting
                    .as_ref()
                    .and_then(|w| same_client(w, &self.marks))
                else {
                    return;
                };
                sqlx::query(
                    "UPDATE room_events SET same_client = $2
                     WHERE room_id = $1 AND event = 'SECOND_SUBMITTED'",
                )
                .bind(self.room.0)
                .bind(same)
                .execute(pool)
                .await
            }
            _ => return,
        };
        if let Err(err) = result {
            tracing::error!(error = %err, "recording client marks failed");
        }
    }
}

fn api_error(status: StatusCode, code: &'static str) -> Response {
    (status, axum::Json(json!({ "error": code }))).into_response()
}

/// A partner on an opened room asks for the verified Clean Pass. The room keeps one row however
/// often either partner clicks, and the row names neither of them.
async fn interest(State(pool): State<PgPool>, Path(token): Path<String>) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_error(StatusCode::NOT_FOUND, "not_found");
    };
    let room: Result<Option<(Uuid, String)>, _> = sqlx::query_as(
        "SELECT r.id, r.status FROM participants p JOIN rooms r ON r.id = p.room_id
         WHERE p.token_hash = $1",
    )
    .bind(token.hash().as_bytes())
    .fetch_optional(&pool)
    .await;
    let (room_id, status) = match room {
        Ok(Some(found)) => found,
        Ok(None) => return api_error(StatusCode::NOT_FOUND, "not_found"),
        Err(err) => {
            tracing::error!(error = %err, "interest lookup failed");
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal");
        }
    };
    if status != RoomStatus::Opened.as_str() {
        return api_error(StatusCode::CONFLICT, "not_opened");
    }
    match sqlx::query("INSERT INTO interest (room_id) VALUES ($1) ON CONFLICT (room_id) DO NOTHING")
        .bind(room_id)
        .execute(&pool)
        .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => {
            tracing::error!(error = %err, "interest insert failed");
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn client_ip_ignores_forwarded_header_without_trusted_proxies() {
        let empty = TrustedProxies::empty();
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let private: IpAddr = "10.1.2.3".parse().unwrap();
        let public: IpAddr = "203.0.113.7".parse().unwrap();
        let forwarded = headers(&[("x-forwarded-for", "198.51.100.4")]);

        assert_eq!(client_ip(Some(local), &forwarded, &empty), Some(local));
        assert_eq!(client_ip(Some(private), &forwarded, &empty), Some(private));
        assert_eq!(client_ip(Some(public), &forwarded, &empty), Some(public));
        assert_eq!(client_ip(None, &forwarded, &empty), None);
    }

    #[test]
    fn client_ip_uses_rightmost_hop_only_for_trusted_proxies() {
        let trusted = TrustedProxies::parse("127.0.0.1/32, 10.0.0.0/8, fd00::/8").unwrap();
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let private_trusted: IpAddr = "10.20.30.40".parse().unwrap();
        let private_untrusted: IpAddr = "192.168.1.5".parse().unwrap();
        let v6_trusted: IpAddr = "fd12::1".parse().unwrap();
        let v4_mapped: IpAddr = IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001));
        let forwarded = headers(&[("x-forwarded-for", "192.0.2.1, 198.51.100.4")]);
        let two_headers = headers(&[
            ("x-forwarded-for", "192.0.2.1"),
            ("x-forwarded-for", "203.0.113.9"),
        ]);
        let bad_tail = headers(&[("x-forwarded-for", "198.51.100.4, not-an-ip")]);

        assert_eq!(
            client_ip(Some(local), &forwarded, &trusted),
            Some("198.51.100.4".parse().unwrap())
        );
        assert_eq!(
            client_ip(Some(private_trusted), &two_headers, &trusted),
            Some("203.0.113.9".parse().unwrap())
        );
        assert_eq!(
            client_ip(Some(v6_trusted), &forwarded, &trusted),
            Some("198.51.100.4".parse().unwrap())
        );
        assert_eq!(
            client_ip(Some(v4_mapped), &forwarded, &trusted),
            Some("198.51.100.4".parse().unwrap())
        );
        assert_eq!(
            client_ip(Some(private_untrusted), &forwarded, &trusted),
            Some(private_untrusted)
        );
        assert_eq!(
            client_ip(Some(local), &HeaderMap::new(), &trusted),
            Some(local)
        );
        assert_eq!(client_ip(Some(local), &bad_tail, &trusted), Some(local));
    }

    #[test]
    fn client_ip_handles_obs_text_in_forwarded_headers_without_falling_back_to_spoofed_hop() {
        let trusted = TrustedProxies::parse("127.0.0.1/32").unwrap();
        let peer: IpAddr = "127.0.0.1".parse().unwrap();

        let mut single = HeaderMap::new();
        single.append(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"\x80, 203.0.113.9").unwrap(),
        );
        assert_eq!(
            client_ip(Some(peer), &single, &trusted),
            Some("203.0.113.9".parse().unwrap())
        );

        let mut two_valid_tail = HeaderMap::new();
        two_valid_tail.append(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"198.51.100.1").unwrap(),
        );
        two_valid_tail.append(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"\x80, 203.0.113.9").unwrap(),
        );
        assert_eq!(
            client_ip(Some(peer), &two_valid_tail, &trusted),
            Some("203.0.113.9".parse().unwrap())
        );

        let mut two_obs_tail = HeaderMap::new();
        two_obs_tail.append(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"198.51.100.1").unwrap(),
        );
        two_obs_tail.append("x-forwarded-for", HeaderValue::from_bytes(b"\x80").unwrap());
        assert_eq!(client_ip(Some(peer), &two_obs_tail, &trusted), Some(peer));
    }

    #[test]
    fn cidr_canonicalizes_ipv4_mapped_ipv6_ranges() {
        let cidr = Cidr::parse("::ffff:127.0.0.1/128").unwrap();
        let v4: IpAddr = "127.0.0.1".parse().unwrap();
        let v4_mapped: IpAddr = IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001));
        let other_v4: IpAddr = "127.0.0.2".parse().unwrap();

        assert!(cidr.contains(v4));
        assert!(cidr.contains(v4_mapped));
        assert!(!cidr.contains(other_v4));

        let slash_24 = Cidr::parse("::ffff:10.0.0.0/104").unwrap();
        assert!(slash_24.contains("10.20.30.40".parse().unwrap()));
        assert!(!slash_24.contains("11.0.0.1".parse().unwrap()));
    }

    #[test]
    fn trusted_proxies_rejects_malformed_cidrs() {
        assert!(TrustedProxies::parse("").unwrap().is_empty());
        assert!(TrustedProxies::parse("0.0.0.0/0, ::/0").is_ok());
        for bad in [
            "127.0.0.1",
            "127.0.0.1/33",
            "::1/129",
            "127.0.0.1/32,",
            ",127.0.0.1/32",
            "not-an-ip/24",
            "10.0.0.0/-1",
        ] {
            assert!(TrustedProxies::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_well_formed_client_cookie_counts() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            client_cookie(&headers(&[("cookie", &format!("a=1; vc_client={id}"))])),
            Some(id.to_owned())
        );
        assert_eq!(
            client_cookie(&headers(&[("cookie", "vc_client=XYZ")])),
            None
        );
        assert_eq!(client_cookie(&HeaderMap::new()), None);
    }

    fn client(cookie: Option<&str>, net: Option<&str>) -> Client {
        Client {
            cookie: cookie.map(str::to_owned),
            net: net.map(str::to_owned),
        }
    }

    #[test]
    fn marks_compare_within_one_room_and_key_only() {
        let room = RoomId(Uuid::from_u128(1));
        let key = RoomKey::generate();
        let a = Marks::of(&client(Some("c1"), Some("ip\nua")), room, &key);
        let same_cookie = Marks::of(&client(Some("c1"), None), room, &key);
        let same_net = Marks::of(&client(Some("c2"), Some("ip\nua")), room, &key);
        let other = Marks::of(&client(Some("c2"), Some("ip2\nua")), room, &key);
        assert_eq!(same_client(&a, &same_cookie), Some(true));
        assert_eq!(same_client(&a, &same_net), Some(true));
        assert_eq!(same_client(&a, &other), Some(false));
        assert_eq!(same_client(&a, &Marks::default()), None);

        let other_key = Marks::of(
            &client(Some("c1"), Some("ip\nua")),
            room,
            &RoomKey::generate(),
        );
        let other_room = Marks::of(
            &client(Some("c1"), Some("ip\nua")),
            RoomId(Uuid::from_u128(2)),
            &key,
        );
        assert_eq!(same_client(&a, &other_key), Some(false));
        assert_eq!(same_client(&a, &other_room), Some(false));
    }
}
