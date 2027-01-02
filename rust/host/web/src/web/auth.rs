//! Browser session authentication, sign-in rate limiting, CSRF checks, and auth/password endpoints.
mod cache;
use super::{error, response};
use axum::{
    Json,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use butterpollo_crypto::{auth, crypto};
use butterpollo_session::state::{Credentials, CredentialsChanged};
use butterpollo_stream::web_sessions::Grant;
use butterpollo_stream::{network, state::Shared, tls::Connection, web_sessions};
pub(super) use cache::{BASIC_CACHE, BasicCache};
use cache::{FAILED_SIGN_INS, FailureReason, SIGN_INS};
#[cfg(test)]
pub(super) use cache::{FailedSignIns, SignIns, mask_peer};

fn record_failed_sign_in(peer: std::net::IpAddr, reason: FailureReason) {
    let wall = web_sessions::now();
    if let Some(event) = FAILED_SIGN_INS.lock().unwrap().record(peer, reason, wall) {
        tracing::warn!(
            target: "butterpollo_web::auth",
            source = %event.source,
            reason = event.reason.as_str(),
            attempts = event.count,
            suppressed = event.suppressed,
            grouped = event.grouped,
            "console sign-in failed"
        );
    }
}
use serde_json::{Value, json};
use std::hash::Hasher;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

pub(crate) fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            if k == name { Some(v.to_owned()) } else { None }
        })
}

pub(crate) fn access(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned)
        .or_else(|| cookie(headers, "__Host-apollo_session"))
}

/// Serializes uncached PBKDF2 checks so concurrent bursts with the same valid
/// Basic credentials verify once and coalesce onto [`BASIC_CACHE`] instead of
/// tripping the failed-attempt limiter while the first hash is in flight.
static SIGN_IN_VERIFY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Replace `stored`, just verified with `password`, by a current PBKDF2
/// hash. Blocking: run it on the blocking pool.
fn rehash_if_needed(h: &Shared, stored: Credentials, password: &str) -> Credentials {
    match Credentials::new(stored.username.clone(), password) {
        Ok(upgraded) => match h.rehash_credentials(&stored, &upgraded) {
            Ok(()) => {
                BASIC_CACHE.lock().unwrap().forget(&stored);
                return upgraded;
            }
            Err(error) => tracing::warn!(%error, "could not save upgraded password hash"),
        },
        Err(error) => tracing::warn!(%error, "could not upgrade password hash"),
    }
    stored
}

/// Check `user`/`pass` against the stored credentials on the blocking pool,
/// as one sign-in attempt from `peer`, and upgrade a legacy hash that
/// passes. Concurrent uncached attempts wait on `SIGN_IN_VERIFY` so parallel
/// guesses still count sequentially against [`SIGN_INS`] without holding the
/// mutex across `.await`, while matching valid requests coalesce onto
/// [`BASIC_CACHE`].
async fn sign_in(
    h: &Shared,
    peer: std::net::IpAddr,
    user: &str,
    pass: &str,
) -> Option<Credentials> {
    if !SIGN_INS.lock().unwrap().allowed(peer, Instant::now()) {
        record_failed_sign_in(peer, FailureReason::LockedOut);
        return None;
    }
    let _verify = SIGN_IN_VERIFY.lock().await;
    let now = Instant::now();
    if !SIGN_INS.lock().unwrap().allowed(peer, now) {
        record_failed_sign_in(peer, FailureReason::LockedOut);
        return None;
    }
    let initial = h.credentials.read().unwrap().clone();
    let mut stored = match initial {
        Some(stored) => stored,
        None => {
            let host = h.clone();
            let _ = tokio::task::spawn_blocking(move || host.reload_credentials()).await;
            let reloaded = h.credentials.read().unwrap().clone();
            let Some(stored) = reloaded else {
                SIGN_INS.lock().unwrap().failed(peer, now);
                record_failed_sign_in(peer, FailureReason::NotConfigured);
                return None;
            };
            stored
        }
    };
    let mut key = BasicCache::key(&stored, user, pass);
    if !stored.needs_rehash() && BASIC_CACHE.lock().unwrap().hit(&key, now) {
        SIGN_INS.lock().unwrap().succeeded(peer);
        return Some(stored);
    }
    let (user, pass) = (user.to_owned(), pass.to_owned());
    let mut verified = tokio::task::spawn_blocking({
        let stored = stored.clone();
        let user = user.clone();
        let pass = pass.clone();
        move || stored.verifies(&user, &pass)
    })
    .await
    .unwrap_or(false);
    // If `--creds` updated the file within the hot-path stat-throttle window, reload once now.
    if !verified {
        let host = h.clone();
        let refreshed = tokio::task::spawn_blocking(move || {
            host.reload_credentials();
            host.credentials.read().unwrap().clone()
        })
        .await
        .ok()
        .flatten();
        if let Some(fresh) = refreshed
            && fresh != stored
        {
            stored = fresh;
            key = BasicCache::key(&stored, &user, &pass);
            verified = tokio::task::spawn_blocking({
                let stored = stored.clone();
                let pass = pass.clone();
                move || stored.verifies(&user, &pass)
            })
            .await
            .unwrap_or(false);
        }
    }
    if !verified {
        SIGN_INS.lock().unwrap().failed(peer, Instant::now());
        record_failed_sign_in(peer, FailureReason::InvalidCredentials);
        return None;
    }
    SIGN_INS.lock().unwrap().succeeded(peer);
    if stored.needs_rehash() {
        let h = h.clone();
        stored = tokio::task::spawn_blocking(move || rehash_if_needed(&h, stored, &pass))
            .await
            .ok()?;
    } else {
        BASIC_CACHE
            .lock()
            .unwrap()
            .insert(key, &stored, Instant::now());
    }
    Some(stored)
}

/// Persists the live browser session map after a `last_seen` update while holding
/// [`Host::web_sessions`] (preserving the `web_sessions` -> `aliases` lock order used by
/// `logout`, `delete_session`, `revoke_sign_ins`, and `new_web_session`). Skips the write if the
/// session was concurrently removed or updated, and reverts `last_seen` if persistence fails.
fn persist_last_seen(host: &Shared, key: &str, previous: u64, wall: u64) -> anyhow::Result<()> {
    let mut sessions = host.web_sessions.lock().unwrap();
    if !sessions.get(key).is_some_and(|s| s.last_seen == wall) {
        return Ok(());
    }
    let result = host.save_web_sessions(&sessions);
    if result.is_err()
        && let Some(session) = sessions.get_mut(key)
        && session.last_seen == wall
    {
        session.last_seen = previous;
    }
    result
}

/// Whether the request is signed in: a browser session, or Basic
/// credentials from `peer`, which count against its sign-in attempts.
pub(crate) async fn authenticated(
    h: &Shared,
    headers: &HeaderMap,
    peer: Option<std::net::IpAddr>,
) -> bool {
    if let Some(token) = access(headers) {
        let save = {
            let mut sessions = h.web_sessions.lock().unwrap();
            let Some(key) = web_sessions::resolve_hash(&sessions, &token) else {
                return false;
            };
            let Some(session) = sessions
                .get_mut(&key)
                .filter(|s| s.expires > Instant::now())
            else {
                return false;
            };
            let wall = web_sessions::now();
            if wall.saturating_sub(session.last_seen) >= 300 {
                let previous = session.last_seen;
                session.last_seen = wall;
                Some((key, previous, wall))
            } else {
                None
            }
        };
        if let Some((key, previous, wall)) = save {
            let host = h.clone();
            let revert_key = key.clone();
            let saved =
                tokio::task::spawn_blocking(move || persist_last_seen(&host, &key, previous, wall))
                    .await
                    .unwrap_or_else(|e| {
                        if let Some(session) = h.web_sessions.lock().unwrap().get_mut(&revert_key)
                            && session.last_seen == wall
                        {
                            session.last_seen = previous;
                        }
                        Err(e.into())
                    });
            if let Err(error) = saved {
                tracing::debug!(%error, "browser session activity could not be saved");
            }
        }
        return true;
    }
    if let Some(encoded) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded)
        && let Ok(text) = std::str::from_utf8(&decoded)
        && let Some((user, pass)) = text.split_once(':')
    {
        let peer = peer.unwrap_or(std::net::Ipv4Addr::UNSPECIFIED.into());
        // Verified lately: no PBKDF2. A legacy hash always goes through
        // `sign_in`, which upgrades it.
        let cached = h
            .credentials
            .read()
            .unwrap()
            .as_ref()
            .filter(|c| !c.needs_rehash())
            .map(|c| BasicCache::key(c, user, pass));
        let now = Instant::now();
        if let Some(key) = cached
            && BASIC_CACHE.lock().unwrap().hit(&key, now)
        {
            let mut sign_ins = SIGN_INS.lock().unwrap();
            if !sign_ins.allowed(peer, now) {
                drop(sign_ins);
                record_failed_sign_in(peer, FailureReason::LockedOut);
                return false;
            }
            sign_ins.succeeded(peer);
            return true;
        }
        return sign_in(h, peer, user, pass).await.is_some();
    }
    false
}

struct CachedTokens {
    generation: u64,
    count: usize,
    fingerprint: u64,
    compiled: Arc<auth::CompiledTokens>,
}

static TOKEN_CATALOG_CACHE: OnceLock<Vec<auth::Scope>> = OnceLock::new();
static TOKEN_CACHE: Mutex<Vec<CachedTokens>> = Mutex::new(Vec::new());

struct HashWriter<H>(H);

impl<H: std::hash::Hasher> std::io::Write for HashWriter<H> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn token_fingerprint(raw: &Value) -> Option<(usize, u64)> {
    let arr = raw.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut writer = HashWriter(std::collections::hash_map::DefaultHasher::new());
    serde_json::to_writer(&mut writer, raw).ok()?;
    Some((arr.len(), writer.0.finish()))
}

pub(super) fn token_authenticated(
    h: &Shared,
    headers: &HeaderMap,
    path: &str,
    method: &str,
) -> bool {
    let Some(secret) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    let credentials = h.credentials.read().unwrap();
    let Some(username) = credentials.as_ref().map(|c| c.username.clone()) else {
        return false;
    };
    drop(credentials);
    // A token reaches only what the catalogue offers now: a scope saved before its route left the
    // catalogue (`/api/password` and `/api/browse` did) no longer works.
    let catalog = TOKEN_CATALOG_CACHE.get_or_init(super::token_catalog);
    let compiled = loop {
        let (generation, count, fingerprint) = {
            let aliases = h.aliases.lock().unwrap();
            let raw = &aliases["root"]["api_tokens"];
            if raw.is_null() || raw == "" {
                return false;
            }
            let Some((count, fingerprint)) = token_fingerprint(raw) else {
                return false;
            };
            (super::tokens::generation(), count, fingerprint)
        };
        let cached = TOKEN_CACHE
            .lock()
            .unwrap()
            .iter()
            .find(|entry| {
                entry.generation == generation
                    && entry.count == count
                    && entry.fingerprint == fingerprint
            })
            .map(|entry| Arc::clone(&entry.compiled));
        if let Some(compiled) = cached {
            if super::tokens::generation() == generation {
                break compiled;
            }
            continue;
        }
        let tokens = {
            let aliases = h.aliases.lock().unwrap();
            let raw = &aliases["root"]["api_tokens"];
            if raw.is_null() || raw == "" {
                return false;
            }
            let Some((now_count, now_fingerprint)) = token_fingerprint(raw) else {
                return false;
            };
            if super::tokens::generation() != generation
                || now_count != count
                || now_fingerprint != fingerprint
            {
                continue;
            }
            let Ok(tokens) = auth::read(&aliases) else {
                return false;
            };
            tokens
        };
        let compiled = Arc::new(auth::CompiledTokens::new(&tokens, catalog));
        if super::tokens::generation() == generation {
            let mut cache = TOKEN_CACHE.lock().unwrap();
            if !cache.iter().any(|entry| {
                entry.generation == generation
                    && entry.count == count
                    && entry.fingerprint == fingerprint
            }) {
                if cache.len() >= 8 {
                    cache.remove(0);
                }
                cache.push(CachedTokens {
                    generation,
                    count,
                    fingerprint,
                    compiled: Arc::clone(&compiled),
                });
            }
            break compiled;
        }
    };
    compiled.permits(secret, &username, path, method)
}

/// A state-changing request with Basic credentials needs no CSRF token
/// (docs/api.md), and a browser that cached those credentials attaches them
/// to a cross-site form too, with no Origin if the browser or an extension
/// drops it. A form's content type, or the browser's own word that the
/// request is cross-site, gives that away. Scripts send JSON or no body and
/// no `Sec-Fetch-Site`.
pub(super) fn basic_auth_cross_site(headers: &HeaderMap) -> bool {
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Basic "));
    let cross_site = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|site| !matches!(site, "same-origin" | "none"));
    let form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|kind| kind.trim().to_ascii_lowercase())
        .is_some_and(|kind| {
            matches!(
                kind.as_str(),
                "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
            )
        });
    basic && (cross_site || form)
}

fn valid_host_authority(raw: &str) -> Option<axum::http::uri::Authority> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b <= b' ' || b == b'\x7f' || matches!(b, b'/' | b'?' | b'#' | b'\\' | b'@'))
    {
        return None;
    }
    let authority = raw.parse::<axum::http::uri::Authority>().ok()?;
    if authority.as_str() != raw || authority.host().is_empty() {
        return None;
    }
    let after_host = if raw.starts_with('[') {
        raw.split_once(']')?.1
    } else {
        raw.strip_prefix(authority.host())?
    };
    if !after_host.is_empty() {
        let port = after_host.strip_prefix(':')?;
        if port.is_empty()
            || port.starts_with('0')
            || !port.bytes().all(|b| b.is_ascii_digit())
            || authority.port_u16().is_none()
        {
            return None;
        }
    }
    Some(authority)
}

/// A `Host` without its brackets and closing dot, in lower case.
fn bare_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn local_host_allowed(host: &str, pc_name: Option<&str>) -> bool {
    let bare = bare_host(host);
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        // IP literals cannot be DNS-rebound; allow loopback, private LAN, link-local,
        // and RFC 6598 CGNAT (100.64.0.0/10, e.g. Tailscale/overlay VPNs).
        let ip = ip.to_canonical();
        return ip.is_loopback()
            || match ip {
                std::net::IpAddr::V4(v4) => {
                    let octets = v4.octets();
                    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
                    v4.is_private() || v4.is_link_local() || is_cgnat
                }
                std::net::IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
            };
    }
    if bare == "localhost" {
        return true;
    }
    pc_name.is_some_and(|name| {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        !name.is_empty() && (bare == name || bare.strip_suffix(".local") == Some(name.as_str()))
    })
}

/// What routers and local DNS servers put behind a PC's name. No website can have a name under
/// these and point it at this PC: fritz.box belongs to the router's maker, the others are no
/// public domains.
const HOME_DOMAINS: &[&str] = &[
    "fritz.box",
    "home.arpa",
    "lan",
    "home",
    "internal",
    "localdomain",
];

/// Whether `host` is this PC under a name or address that counts only for a browser at home
/// ([`network::peer_at_home`]): `pc_name` with one of [`HOME_DOMAINS`] or a tailnet's name behind
/// it and nothing in front, or `local`, the global IPv6 address the browser reached.
fn home_host(host: &str, pc_name: Option<&str>, local: std::net::IpAddr) -> bool {
    let bare = bare_host(host);
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        let ip = ip.to_canonical();
        return ip.is_ipv6() && ip == local.to_canonical();
    }
    let name = pc_name.map(bare_host).filter(|name| !name.is_empty());
    let domain = name.and_then(|name| bare.strip_prefix(&name)?.strip_prefix('.'));
    domain.is_some_and(|domain| {
        HOME_DOMAINS.contains(&domain)
            || domain
                .strip_suffix(".ts.net")
                .is_some_and(|tailnet| !tailnet.is_empty() && !tailnet.contains('.'))
    })
}

/// Whether the browser itself connects from the home network or a VPN. One on this PC over
/// loopback may be a reverse proxy or a tunnel, for a browser anywhere.
fn browser_at_home(connection: &Connection) -> bool {
    !connection.peer.ip().to_canonical().is_loopback()
        && network::peer_at_home(connection.peer, connection.local)
}

fn host_authority_matches_origin(
    headers: &HeaderMap,
    origin: &str,
) -> Option<axum::http::uri::Authority> {
    let origin_authority = origin.strip_prefix("https://")?;
    let mut hosts = headers.get_all(header::HOST).iter();
    let host_value = hosts.next()?;
    if hosts.next().is_some() {
        return None;
    }
    let host_raw = host_value.to_str().ok()?;
    let authority = valid_host_authority(host_raw)?;
    origin_authority
        .eq_ignore_ascii_case(host_raw)
        .then_some(authority)
}

fn origin_matches_host(headers: &HeaderMap, origin: &str, pc_name: Option<&str>) -> bool {
    host_authority_matches_origin(headers, origin)
        .is_some_and(|authority| local_host_allowed(authority.host(), pc_name))
}

fn configured_origin_allowed(h: &Shared, origin: &str) -> bool {
    let configured = h
        .config
        .read()
        .unwrap()
        .get("csrf_allowed_origins", "[]")
        .to_owned();
    butterpollo_config::config::Config::parse(&format!("csrf_allowed_origins = {configured}\n"))
        .map(|c| c.list("csrf_allowed_origins"))
        .unwrap_or_default()
        .iter()
        .any(|allowed| allowed == origin)
}

/// Whether `origin` is the console's own (`https://` and a valid local `Host` authority, for a
/// browser at home also a [`home_host`]) or one of `csrf_allowed_origins`. Rejects untrusted
/// `Host` names to block DNS rebinding.
pub(super) fn origin_allowed(
    h: &Shared,
    connection: Option<&Connection>,
    headers: &HeaderMap,
    origin: &str,
) -> bool {
    let pc_name = butterpollo_win_io::net::host_name();
    let pc_name = pc_name.as_deref();
    origin_matches_host(headers, origin, pc_name)
        || connection.is_some_and(|connection| {
            host_authority_matches_origin(headers, origin).is_some_and(|authority| {
                home_host(authority.host(), pc_name, connection.local.ip())
            }) && browser_at_home(connection)
        })
        || configured_origin_allowed(h, origin)
}

/// The refusal of a request [`origin_allowed`] turned away. A browser at home that opened the
/// console itself, under a name this PC doesn't know, learns the address that works.
pub(super) fn origin_refused(
    connection: Option<&Connection>,
    headers: &HeaderMap,
    origin: &str,
) -> Response {
    let address = connection
        .filter(|_| host_authority_matches_origin(headers, origin).is_some())
        .filter(|connection| browser_at_home(connection))
        .map(|connection| {
            (
                connection.local.ip().to_canonical(),
                connection.local.port(),
            )
        });
    match address {
        Some((ip, port)) => error(
            StatusCode::FORBIDDEN,
            &format!(
                "This PC doesn't know the address this page was opened at. Open https://{}:{port} instead, or add this page's address under Trusted web origins in Settings.",
                network::url_host(&ip)
            ),
        ),
        None => error(StatusCode::FORBIDDEN, "request origin is not allowed"),
    }
}

/// Whether `origin` matches the single validated HTTPS `Host` authority for public guest links
/// (which may arrive over the internet via a public IP or DDNS hostname) or `csrf_allowed_origins`.
pub(super) fn public_origin_allowed(h: &Shared, headers: &HeaderMap, origin: &str) -> bool {
    host_authority_matches_origin(headers, origin).is_some() || configured_origin_allowed(h, origin)
}

async fn issue_session(
    h: &Shared,
    grant: Grant,
    remember_me: bool,
    headers: &HeaderMap,
    connection: &Connection,
) -> (Response, Option<String>) {
    let ttl = h
        .config
        .read()
        .unwrap()
        .integer("session_token_ttl_seconds", 7200)
        .clamp(60, 604800) as u64;
    let user_agent: String = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(512)
        .collect();
    let peer_ip = connection.peer.ip().to_string();
    let host = h.clone();
    let created = tokio::task::spawn_blocking(move || {
        host.issue_web_session(grant, remember_me, user_agent, peer_ip)
    })
    .await
    .unwrap_or_else(|e| Err(e.into()));
    let (access, refresh, csrf, refresh_ttl) = match created {
        Ok(tokens) => tokens,
        Err(e) => {
            if e.is::<CredentialsChanged>() {
                let host = h.clone();
                let _ = tokio::task::spawn_blocking(move || host.reload_credentials()).await;
                return (
                    error(
                        StatusCode::UNAUTHORIZED,
                        "credentials changed; please sign in again",
                    ),
                    None,
                );
            }
            if e.is::<web_sessions::Rotated>() {
                return (
                    error(StatusCode::UNAUTHORIZED, "refresh token expired"),
                    None,
                );
            }
            tracing::error!(error=%e, "browser session could not be persisted");
            return (
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "browser session could not be saved",
                ),
                None,
            );
        }
    };
    let ttl = ttl.min(refresh_ttl);
    let mut r = response(
        StatusCode::OK,
        json!({"status":true,"access_token":access,"refresh_token":refresh,"csrf_token":csrf,"expires_in":ttl,"refresh_expires_in":refresh_ttl,"remember_me":remember_me,"redirect":"/"}),
    );
    for (name, value, lifetime) in [
        ("__Host-apollo_session", access, ttl),
        ("__Host-apollo_refresh", refresh, refresh_ttl),
    ] {
        let expiry = if remember_me {
            format!("; Max-Age={lifetime}")
        } else {
            String::new()
        };
        r.headers_mut().append(
            header::SET_COOKIE,
            format!("{name}={value}; Path=/; HttpOnly; SameSite=Strict; Secure{expiry}")
                .parse()
                .unwrap(),
        );
    }
    (r, Some(csrf))
}

async fn refresh_browser_with_csrf(
    h: &Shared,
    headers: &HeaderMap,
    connection: &Connection,
) -> Option<(Response, Option<String>)> {
    let token = cookie(headers, "__Host-apollo_refresh")?;
    let previous = h.find_refresh_session(&token)?;
    let remember = previous.remember_me;
    Some(issue_session(h, Grant::Refresh(previous), remember, headers, connection).await)
}

pub(crate) async fn refresh_browser(
    h: &Shared,
    headers: &HeaderMap,
    connection: &Connection,
) -> Option<Response> {
    refresh_browser_with_csrf(h, headers, connection)
        .await
        .map(|(r, _)| r)
}

pub(super) async fn status(h: &Shared, headers: &HeaderMap, connection: &Connection) -> Response {
    let configured = h.credentials.read().unwrap().is_some();
    let authenticated = authenticated(h, headers, Some(connection.peer.ip())).await;
    // The web app asks this on load. A remembered browser whose access
    // cookie lapsed (after session_token_ttl_seconds) is renewed here, as
    // the console page does, instead of being sent to the login page.
    if configured
        && !authenticated
        && let Some(issued) = refresh_browser(h, headers, connection).await
        && issued.status().is_success()
    {
        let mut result = Json(json!({"authenticated":true,"credentials_configured":true,"login_required":false,"status":true})).into_response();
        for value in issued.headers().get_all(header::SET_COOKIE) {
            result
                .headers_mut()
                .append(header::SET_COOKIE, value.clone());
        }
        return result;
    }
    let mut status = json!({"authenticated":authenticated,"credentials_configured":configured,"login_required":configured&&!authenticated,"status":true});
    // The sign-in page on this PC uses the local program to pick its recovery
    // instructions. It grants no access to the Windows administrator dialog.
    if configured
        && !authenticated
        && butterpollo_stream::network::browser_on_this_pc(
            connection.peer,
            connection.local,
            headers,
        )
        && let Ok(program) = std::env::current_exe()
    {
        status["creds_program"] = program.display().to_string().into();
    }
    Json(status).into_response()
}

pub(super) async fn login(
    h: &Shared,
    method: &Method,
    headers: &HeaderMap,
    connection: &Connection,
    data: &Value,
) -> Response {
    if *method != Method::POST {
        return error(StatusCode::METHOD_NOT_ALLOWED, "POST required");
    }
    if !SIGN_INS
        .lock()
        .unwrap()
        .allowed(connection.peer.ip(), Instant::now())
    {
        record_failed_sign_in(connection.peer.ip(), FailureReason::LockedOut);
        return error(StatusCode::TOO_MANY_REQUESTS, "try again in one minute");
    }
    let text = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    let username = text("username");
    let password = text("password");
    if let Some(account) = sign_in(h, connection.peer.ip(), username, password).await {
        let remember = data.get("remember_me").is_some_and(|v| {
            v.as_bool()
                .unwrap_or_else(|| matches!(v.as_str(), Some("true" | "1" | "on")))
        });
        return issue_session(h, Grant::Login(account), remember, headers, connection)
            .await
            .0;
    }
    error(StatusCode::UNAUTHORIZED, "invalid username or password")
}

pub(super) async fn refresh(
    h: &Shared,
    method: &Method,
    headers: &HeaderMap,
    connection: &Connection,
    data: &Value,
) -> Response {
    if *method != Method::POST {
        return error(StatusCode::METHOD_NOT_ALLOWED, "POST required");
    }
    let text = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    let header_token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Refresh "))
        .map(str::to_owned);
    let cookie_token = header_token
        .is_none()
        .then(|| cookie(headers, "__Host-apollo_refresh"))
        .flatten();
    let from_cookie = cookie_token.is_some();
    let token = header_token
        .or(cookie_token)
        .unwrap_or_else(|| text("refresh_token").into());
    let previous = h.find_refresh_session(&token);
    // The browser sends the refresh cookie with any request to the console, so a refresh that
    // rests on it needs the page's CSRF token: the session's, or the anonymous one
    // `/api/csrf-token` hands a tab whose access cookie lapsed. A token sent in a header or the
    // body is a script's, which no other site can make the browser send.
    if from_cookie && !refresh_csrf_matches(headers, previous.as_ref().map(|s| s.csrf.as_str())) {
        return error(StatusCode::BAD_REQUEST, "CSRF token required");
    }
    match previous {
        Some(s) => {
            let remember = s.remember_me;
            issue_session(h, Grant::Refresh(s), remember, headers, connection)
                .await
                .0
        }
        None => error(StatusCode::UNAUTHORIZED, "refresh token expired"),
    }
}

/// Whether a cookie refresh carries the page's CSRF token: `session`'s, or the anonymous token in
/// `__Host-apollo_anon_csrf`.
fn refresh_csrf_matches(headers: &HeaderMap, session: Option<&str>) -> bool {
    let Some(got) = headers.get("X-CSRF-Token").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    !got.is_empty()
        && [
            session.map(str::to_owned),
            cookie(headers, "__Host-apollo_anon_csrf"),
        ]
        .into_iter()
        .flatten()
        .any(|expected| crypto::equal(expected.as_bytes(), got.as_bytes()))
}

pub(super) async fn logout(h: &Shared, method: &Method, headers: &HeaderMap) -> Response {
    if *method != Method::POST {
        return error(StatusCode::METHOD_NOT_ALLOWED, "POST required");
    }
    if let Some(token) = access(headers) {
        let host = h.clone();
        let saved = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let mut sessions = host.web_sessions.lock().unwrap();
            let mut next = sessions.clone();
            if let Some(key) = web_sessions::resolve_hash(&next, &token) {
                next.remove(&key);
            }
            host.save_web_sessions(&next)?;
            *sessions = next;
            Ok(())
        })
        .await
        .unwrap_or_else(|e| Err(e.into()));
        if let Err(e) = saved {
            return error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
    }
    let mut r = Json(json!({"status":true})).into_response();
    for name in ["__Host-apollo_session", "__Host-apollo_refresh"] {
        r.headers_mut().append(
            header::SET_COOKIE,
            format!("{name}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0")
                .parse()
                .unwrap(),
        );
    }
    r
}

pub(super) async fn csrf_token(
    h: &Shared,
    method: &Method,
    headers: &HeaderMap,
    connection: &Connection,
) -> Response {
    if *method != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "GET required");
    }
    let token = access(headers);
    let csrf = token
        .and_then(|t| {
            web_sessions::find(&h.web_sessions.lock().unwrap(), &t)
                .filter(|s| s.expires > Instant::now())
                .map(|s| s.csrf.clone())
        })
        .unwrap_or_default();
    if !csrf.is_empty() {
        return Json(json!({"status":true,"csrf_token":csrf,"token":csrf})).into_response();
    }
    let configured = h.credentials.read().unwrap().is_some();
    if configured
        && let Some((issued, Some(csrf))) = refresh_browser_with_csrf(h, headers, connection).await
    {
        let mut result =
            Json(json!({"status":true,"csrf_token":csrf,"token":csrf})).into_response();
        for value in issued.headers().get_all(header::SET_COOKIE) {
            result
                .headers_mut()
                .append(header::SET_COOKIE, value.clone());
        }
        return result;
    }
    let csrf = hex::encode(crypto::random::<32>());
    let mut result = Json(json!({"status":true,"csrf_token":csrf,"token":csrf})).into_response();
    result.headers_mut().insert(
        header::SET_COOKIE,
        format!("__Host-apollo_anon_csrf={csrf}; Path=/; HttpOnly; SameSite=Strict; Secure; Max-Age=3600")
            .parse()
            .unwrap(),
    );
    result
}

pub(super) fn list_sessions(h: &Shared, headers: &HeaderMap) -> Value {
    let sessions = h.web_sessions.lock().unwrap();
    let current = web_sessions::resolve_hash(&sessions, &access(headers).unwrap_or_default());
    let sessions: Vec<_> = sessions
        .iter()
        .filter(|(_, s)| s.refresh_expires > Instant::now())
        .map(|(token, s)| {
            let mut row = web_sessions::record(token, s);
            let object = row.as_object_mut().unwrap();
            object.remove("refresh_token_hash");
            object.remove("rotation_id");
            object.remove(web_sessions::SIGN_IN_ID);
            object.remove("hash");
            object.insert("id".into(), json!(token));
            object.insert(
                "current".into(),
                json!(
                    current
                        .as_ref()
                        .is_some_and(|current| crypto::equal(token.as_bytes(), current.as_bytes()))
                ),
            );
            row
        })
        .collect();
    let failed_sign_ins = FAILED_SIGN_INS
        .lock()
        .unwrap()
        .snapshot(web_sessions::now());
    json!({"status":true,"sessions":sessions,"failed_sign_ins":failed_sign_ins})
}

pub(super) fn delete_session(h: &Shared, hash: &str) -> anyhow::Result<Value> {
    let mut sessions = h.web_sessions.lock().unwrap();
    let mut next = sessions.clone();
    next.retain(|token, _| !token.eq_ignore_ascii_case(hash));
    h.save_web_sessions(&next)?;
    *sessions = next;
    Ok(json!({"status":true,"deleted":true}))
}

fn save_new_password(
    h: &Shared,
    previous: Option<&Credentials>,
    new_username: String,
    new_password: &str,
    confirm_password: &str,
) -> anyhow::Result<Value> {
    if new_password != confirm_password {
        anyhow::bail!("password confirmation does not match");
    }
    let c = Credentials::new(new_username, new_password)?;
    h.change_credentials(previous, &c)?;
    super::tokens::bump_generation();
    if let Some(previous) = previous {
        BASIC_CACHE.lock().unwrap().forget(previous);
    }
    Ok(json!({"status":true}))
}

/// HTTP handler for `POST /api/password`. Gates current-password PBKDF2 checks
/// behind [`SIGN_INS`] and [`SIGN_IN_VERIFY`] (returning `429` on lockout) so a
/// stolen session cookie cannot hammer parallel PBKDF2 verifications.
pub(super) async fn change_password_http(
    h: &Shared,
    connection: &Connection,
    data: &Value,
) -> Response {
    let text = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    let previous = h.credentials.read().unwrap().clone();
    if let Some(stored) = previous.clone() {
        let peer = connection.peer.ip();
        if !SIGN_INS.lock().unwrap().allowed(peer, Instant::now()) {
            record_failed_sign_in(peer, FailureReason::LockedOut);
            return error(StatusCode::TOO_MANY_REQUESTS, "try again in one minute");
        }
        let _verify = SIGN_IN_VERIFY.lock().await;
        if !SIGN_INS.lock().unwrap().allowed(peer, Instant::now()) {
            record_failed_sign_in(peer, FailureReason::LockedOut);
            return error(StatusCode::TOO_MANY_REQUESTS, "try again in one minute");
        }
        let current_user = text("currentUsername").to_owned();
        let current_pass = text("currentPassword").to_owned();
        let verified =
            tokio::task::spawn_blocking(move || stored.verifies(&current_user, &current_pass))
                .await
                .unwrap_or(false);
        if !verified {
            SIGN_INS.lock().unwrap().failed(peer, Instant::now());
            record_failed_sign_in(peer, FailureReason::InvalidCredentials);
            return error(StatusCode::BAD_REQUEST, "current credentials do not match");
        }
        SIGN_INS.lock().unwrap().succeeded(peer);
    }
    let host = h.clone();
    let new_username = text("newUsername").to_owned();
    let new_password = text("newPassword").to_owned();
    let confirm_password = text("confirmNewPassword").to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        save_new_password(
            &host,
            previous.as_ref(),
            new_username,
            &new_password,
            &confirm_password,
        )
    })
    .await
    .unwrap_or_else(|e| Err(e.into()));
    match saved {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[cfg(test)]
pub(super) fn change_password(h: &Shared, data: &Value) -> anyhow::Result<Value> {
    let text = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    let previous = h.credentials.read().unwrap().clone();
    if let Some(c) = &previous
        && !c.verifies(text("currentUsername"), text("currentPassword"))
    {
        anyhow::bail!("current credentials do not match");
    }
    save_new_password(
        h,
        previous.as_ref(),
        text("newUsername").into(),
        text("newPassword"),
        text("confirmNewPassword"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_stream::state::test_support::Fixture;

    fn bearer_headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers
    }

    fn saved_session_hashes(f: &Fixture) -> Vec<String> {
        let doc = butterpollo_session::state::load_json(&f.host.aliases_path, json!({})).unwrap();
        doc["root"]["session_tokens"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["hash"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn simultaneous_password_changes_commit_once_and_keep_paired_devices() {
        use butterpollo_session::state::load_json;
        use butterpollo_stream::state::Host;
        use std::sync::Barrier;

        for (first_dialog, second_dialog) in [(false, false), (false, true), (true, true)] {
            let f = Fixture::new();
            let h = &f.host;
            let account = Credentials::new("admin".into(), "old-password").unwrap();
            h.save_credentials(&account).unwrap();
            f.client(u32::MAX);
            let paired = || load_json(&h.paired_path, Value::Null).unwrap()["root"].clone();
            let before = paired();
            let snapshot = h.paired.read().unwrap().snapshot();
            // Both callers legitimately observed the same account. Neither
            // may re-authorize itself against the winning password.
            let ready = Barrier::new(2);
            let change = |dialog: bool, password: &str| {
                ready.wait();
                if dialog {
                    Host::reset_credentials_in_profile(
                        &h.directory,
                        Some(&account),
                        "admin".into(),
                        password,
                    )
                } else {
                    save_new_password(h, Some(&account), "admin".into(), password, password)
                        .map(|_| ())
                }
            };
            let (left, right) = std::thread::scope(|scope| {
                let left = scope.spawn(|| change(first_dialog, "first-password"));
                let right = change(second_dialog, "second-password");
                (left.join().unwrap(), right)
            });
            let (winner, rejected) = match (left, right) {
                (Ok(()), Err(error)) => ("first-password", error),
                (Err(error), Ok(())) => ("second-password", error),
                other => panic!("expected exactly one successful password change: {other:?}"),
            };
            assert!(rejected.is::<CredentialsChanged>());
            assert_eq!(paired(), before);
            // A previously taken pairing snapshot also keeps the winner.
            snapshot.save(&h.paired_path).unwrap();
            assert_eq!(paired(), before);
            let saved = Credentials::load(&h.credentials_path).unwrap().unwrap();
            assert!(saved.verifies("admin", winner));
        }
    }

    #[tokio::test]
    async fn recovery_after_password_verification_cannot_issue_or_refresh_a_session() {
        let f = Fixture::new();
        let h = &f.host;
        let account = Credentials::new("admin".into(), "old-password").unwrap();
        h.save_credentials(&account).unwrap();
        let connection = f.connection(true);
        let (_, refresh, _, _) = h
            .new_web_session(
                "admin".into(),
                true,
                "browser".into(),
                "127.0.0.1".into(),
                None,
            )
            .unwrap();
        let old = h.find_refresh_session(&refresh).unwrap();
        h.issue_web_session(
            Grant::Refresh(old.clone()),
            true,
            String::new(),
            String::new(),
        )
        .unwrap();

        let verified = sign_in(h, connection.peer.ip(), "admin", "old-password")
            .await
            .unwrap();
        // The launcher commits while the browser is between verifying the
        // password and issuing cookies. No HTTP request reloads the account.
        butterpollo_stream::state::Host::reset_credentials_in_profile(
            &h.directory,
            Some(&account),
            "admin".into(),
            "new-password",
        )
        .unwrap();
        // A pending hash upgrade or metadata save must not restore either
        // the old credential or the sessions copied before recovery.
        let upgraded = Credentials::new("admin".into(), "old-password").unwrap();
        assert!(
            h.rehash_credentials(&account, &upgraded)
                .unwrap_err()
                .is::<CredentialsChanged>()
        );
        assert!(
            h.save_aliases(&h.aliases.lock().unwrap())
                .unwrap_err()
                .is::<CredentialsChanged>()
        );
        assert!(saved_session_hashes(&f).is_empty());
        let retry = h.issue_web_session(Grant::Refresh(old), true, String::new(), String::new());
        assert!(retry.unwrap_err().is::<CredentialsChanged>());
        let (response, csrf) = issue_session(
            h,
            Grant::Login(verified),
            true,
            &HeaderMap::new(),
            &connection,
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        assert!(csrf.is_none());
        // A second old login finishing after the live host has reloaded
        // must fail even though memory and disk now agree with each other.
        let late = h.issue_web_session(Grant::Login(account), true, String::new(), String::new());
        assert!(late.unwrap_err().is::<CredentialsChanged>());
        assert!(h.web_sessions.lock().unwrap().is_empty());
        assert!(saved_session_hashes(&f).is_empty());
        assert!(
            h.credentials
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .verifies("admin", "new-password")
        );
    }

    #[tokio::test]
    async fn web_session_last_seen_flush_does_not_resurrect_logged_out_session() {
        let f = Fixture::new();
        let (access_1, _, _, _) = f
            .host
            .new_web_session(
                "admin".into(),
                false,
                "UA1".into(),
                "127.0.0.1".into(),
                None,
            )
            .unwrap();
        let (access_2, _, _, _) = f
            .host
            .new_web_session(
                "admin".into(),
                false,
                "UA2".into(),
                "127.0.0.1".into(),
                None,
            )
            .unwrap();
        let hash_1 = web_sessions::hash(&access_1);
        let hash_2 = web_sessions::hash(&access_2);

        // Simulate step 1 of `authenticated` updating `last_seen` for session 1 before releasing
        // `web_sessions`, followed by a concurrent logout of session 1 before step 2 persists.
        let wall = web_sessions::now();
        let previous = wall.saturating_sub(600);
        {
            let mut sessions = f.host.web_sessions.lock().unwrap();
            sessions.get_mut(&hash_1).unwrap().last_seen = wall;
        }
        let res = logout(&f.host, &Method::POST, &bearer_headers(&access_1)).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!f.host.web_sessions.lock().unwrap().contains_key(&hash_1));

        // Now the deferred `last_seen` flush runs: it must NOT resurrect session 1 on disk.
        persist_last_seen(&f.host, &hash_1, previous, wall).unwrap();
        let on_disk = saved_session_hashes(&f);
        assert!(
            !on_disk.contains(&hash_1),
            "logged-out session was resurrected on disk: {on_disk:?}"
        );
        assert!(on_disk.contains(&hash_2));

        // Conversely, if session 3 is created concurrently before session 2's `last_seen` flush
        // runs, persisting the live map keeps session 3 on disk too.
        {
            let mut sessions = f.host.web_sessions.lock().unwrap();
            sessions.get_mut(&hash_2).unwrap().last_seen = wall;
        }
        let (access_3, _, _, _) = f
            .host
            .new_web_session(
                "admin".into(),
                false,
                "UA3".into(),
                "127.0.0.1".into(),
                None,
            )
            .unwrap();
        let hash_3 = web_sessions::hash(&access_3);
        persist_last_seen(&f.host, &hash_2, previous, wall).unwrap();
        let on_disk = saved_session_hashes(&f);
        assert!(on_disk.contains(&hash_2));
        assert!(
            on_disk.contains(&hash_3),
            "concurrently created session was clobbered on disk: {on_disk:?}"
        );
    }

    #[tokio::test]
    async fn web_session_authenticated_reverts_last_seen_on_save_error() {
        let f = Fixture::new();
        let (access, _, _, _) = f
            .host
            .new_web_session("admin".into(), false, "UA".into(), "127.0.0.1".into(), None)
            .unwrap();
        let hash = web_sessions::hash(&access);
        let stale = web_sessions::now().saturating_sub(600);
        f.host
            .web_sessions
            .lock()
            .unwrap()
            .get_mut(&hash)
            .unwrap()
            .last_seen = stale;

        // Replace `aliases_path` with a directory so `save_web_sessions` fails cleanly.
        let _ = std::fs::remove_file(&f.host.aliases_path);
        std::fs::create_dir(&f.host.aliases_path).unwrap();

        assert!(authenticated(&f.host, &bearer_headers(&access), None).await);
        assert_eq!(
            f.host.web_sessions.lock().unwrap()[&hash].last_seen,
            stale,
            "failed last_seen persistence must revert last_seen so a later request retries"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn web_session_concurrent_authenticated_and_logout_never_resurrects() {
        let f = Fixture::new();
        for _ in 0..10 {
            let (access, _, _, _) = f
                .host
                .new_web_session("admin".into(), false, "UA".into(), "127.0.0.1".into(), None)
                .unwrap();
            let hash = web_sessions::hash(&access);
            f.host
                .web_sessions
                .lock()
                .unwrap()
                .get_mut(&hash)
                .unwrap()
                .last_seen = web_sessions::now().saturating_sub(600);

            let h1 = f.host.clone();
            let h2 = f.host.clone();
            let headers_auth = bearer_headers(&access);
            let headers_logout = bearer_headers(&access);
            let (auth_task, logout_task) = tokio::join!(
                tokio::spawn(async move { authenticated(&h1, &headers_auth, None).await }),
                tokio::spawn(async move { logout(&h2, &Method::POST, &headers_logout).await }),
            );
            auth_task.unwrap();
            assert_eq!(logout_task.unwrap().status(), StatusCode::OK);
            assert!(!f.host.web_sessions.lock().unwrap().contains_key(&hash));
            assert!(
                !saved_session_hashes(&f).contains(&hash),
                "logged-out session must never reappear on disk after concurrent authenticated()"
            );
        }
    }

    #[test]
    fn origin_allowed_rejects_dns_rebinding_and_malformed_host_authorities() {
        let headers_with = |host: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            headers
        };

        // Loopback, private LAN IPs, and this PC's hostname pass.
        for (host, origin) in [
            ("127.0.0.1:47990", "https://127.0.0.1:47990"),
            ("[::1]:47990", "https://[::1]:47990"),
            ("localhost:47990", "https://localhost:47990"),
            ("LOCALHOST:47990", "https://localhost:47990"),
            ("192.168.1.50:47990", "https://192.168.1.50:47990"),
            ("10.0.0.2:47990", "https://10.0.0.2:47990"),
            ("100.64.1.2:47990", "https://100.64.1.2:47990"),
            ("gaming-pc:47990", "https://gaming-pc:47990"),
            ("gaming-pc.local:47990", "https://gaming-pc.local:47990"),
            ("localhost", "https://localhost"),
            ("[::1]", "https://[::1]"),
        ] {
            assert!(
                origin_matches_host(&headers_with(host), origin, Some("GAMING-PC")),
                "expected {host} / {origin} to be allowed"
            );
        }

        // DNS-rebinding names, public IPs, wrong scheme/port, userinfo, paths, and whitespace fail.
        for (host, origin) in [
            ("evil.example:47990", "https://evil.example:47990"),
            (
                "localhost.evil.example:47990",
                "https://localhost.evil.example:47990",
            ),
            ("8.8.8.8:47990", "https://8.8.8.8:47990"),
            ("127.0.0.1:47990", "http://127.0.0.1:47990"),
            ("127.0.0.1:47990", "https://127.0.0.1:47991"),
            ("127.0.0.1:47990", "https://evil.example:47990"),
            ("user@127.0.0.1:47990", "https://user@127.0.0.1:47990"),
            ("127.0.0.1:47990/path", "https://127.0.0.1:47990/path"),
            ("127.0.0.1:", "https://127.0.0.1:"),
            ("127.0.0.1:0", "https://127.0.0.1:0"),
            ("127.0.0.1:047990", "https://127.0.0.1:047990"),
            (" 127.0.0.1:47990", "https:// 127.0.0.1:47990"),
            ("127.0.0.1:47990 ", "https://127.0.0.1:47990 "),
            ("other-pc.local:47990", "https://other-pc.local:47990"),
        ] {
            assert!(
                !origin_matches_host(&headers_with(host), origin, Some("GAMING-PC")),
                "expected {host} / {origin} to be rejected"
            );
        }

        // A router's or a tailnet's name for this PC, and the IPv6 address the browser reached:
        // for a browser at home, and with nothing in front of the PC's name.
        let local = "2001:db8::5".parse().unwrap();
        for (host, home) in [
            ("gaming-pc.fritz.box", true),
            ("GAMING-PC.fritz.box.", true),
            ("gaming-pc.home.arpa", true),
            ("gaming-pc.lan", true),
            ("gaming-pc.home", true),
            ("gaming-pc.internal", true),
            ("gaming-pc.localdomain", true),
            ("gaming-pc.tail1234.ts.net", true),
            ("[2001:db8::5]", true),
            ("[2001:db8::6]", false),
            ("8.8.8.8", false),
            ("[::ffff:8.8.8.8]", false),
            ("gaming-pc", false),
            ("gaming-pc.", false),
            ("gaming-pc.example", false),
            ("gaming-pc.fritz.box.example", false),
            ("gaming-pc.lan.example", false),
            ("evil.gaming-pc.lan", false),
            ("evilgaming-pc.lan", false),
            ("gaming-pc2.lan", false),
            ("gaming-pc.evil.lan", false),
            ("fritz.box", false),
            ("lan", false),
            ("gaming-pc.ts.net", false),
            ("gaming-pc..ts.net", false),
            ("gaming-pc.evil.tail1234.ts.net", false),
            ("gaming-pc.tail1234.ts.net.example", false),
        ] {
            assert_eq!(home_host(host, Some("GAMING-PC"), local), home, "{host}");
        }
        for no_name in [None, Some(""), Some(".")] {
            assert!(!home_host(".lan", no_name, local));
            assert!(!home_host("lan", no_name, local));
        }

        // Multiple Host headers are rejected as ambiguous.
        let mut dup = headers_with("127.0.0.1:47990");
        dup.append(header::HOST, "evil.example:47990".parse().unwrap());
        assert!(!origin_matches_host(
            &dup,
            "https://127.0.0.1:47990",
            Some("GAMING-PC")
        ));

        // Explicitly configured csrf_allowed_origins still works.
        let f = Fixture::new();
        *f.host.config.write().unwrap() = butterpollo_config::config::Config::parse(
            "csrf_allowed_origins = [\"https://console.example\"]\n",
        )
        .unwrap();
        assert!(origin_allowed(
            &f.host,
            None,
            &headers_with("console.example"),
            "https://console.example"
        ));
        assert!(!origin_allowed(
            &f.host,
            None,
            &headers_with("evil.example"),
            "https://evil.example"
        ));

        // Public guest links allow matching HTTPS public IPs and DDNS hosts, while still
        // rejecting mismatched origins, plain HTTP, malformed authorities, and duplicate Host.
        for (host, origin) in [
            ("203.0.113.5:47991", "https://203.0.113.5:47991"),
            (
                "myhost.duckdns.org:47991",
                "https://myhost.duckdns.org:47991",
            ),
        ] {
            assert!(
                public_origin_allowed(&f.host, &headers_with(host), origin),
                "expected public guest {host} / {origin} to be allowed"
            );
        }
        for (host, origin) in [
            ("203.0.113.5:47991", "http://203.0.113.5:47991"),
            ("203.0.113.5:47991", "https://evil.example:47991"),
            ("user@203.0.113.5:47991", "https://user@203.0.113.5:47991"),
        ] {
            assert!(
                !public_origin_allowed(&f.host, &headers_with(host), origin),
                "expected invalid public guest {host} / {origin} to be rejected"
            );
        }
        assert!(!public_origin_allowed(
            &f.host,
            &dup,
            "https://127.0.0.1:47990"
        ));
    }

    #[tokio::test]
    async fn change_password_http_throttles_wrong_current_password_with_429() {
        let f = Fixture::new();
        let stored = Credentials::new("pw-user".into(), "right-pass").unwrap();
        f.host.save_credentials(&stored).unwrap();
        *f.host.credentials.write().unwrap() = Some(stored);
        let peer: std::net::IpAddr = "203.0.113.77".parse().unwrap();
        let mut conn = f.connection(true);
        conn.peer = std::net::SocketAddr::new(peer, 50000);
        let wrong = json!({
            "currentUsername": "pw-user",
            "currentPassword": "wrong",
            "newUsername": "pw-user",
            "newPassword": "new",
            "confirmNewPassword": "new",
        });
        // Pre-fill limiter to one below lockout so we do not run 10x 600k PBKDF2 rounds in tests.
        {
            let mut sign_ins = SIGN_INS.lock().unwrap();
            let now = Instant::now();
            for _ in 0..9 {
                sign_ins.failed(peer, now);
            }
        }
        let first = change_password_http(&f.host, &conn, &wrong).await;
        assert_eq!(first.status(), StatusCode::BAD_REQUEST);
        let locked = change_password_http(&f.host, &conn, &wrong).await;
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
        SIGN_INS.lock().unwrap().succeeded(peer);
    }

    #[test]
    fn token_authenticated_tracks_generation_and_direct_mutations() {
        let f = Fixture::new();
        let stored = Credentials::new("tok-user".into(), "test-password-1").unwrap();
        f.host.save_credentials(&stored).unwrap();
        *f.host.credentials.write().unwrap() = Some(stored);

        let scope = auth::Scope {
            path: "/api/apps".into(),
            methods: vec!["GET".into()],
        };
        let (secret_1, token_1) = auth::issue(
            "tok-user".into(),
            vec![scope.clone()],
            &super::super::token_catalog(),
        )
        .unwrap();
        let (secret_2, token_2) = auth::issue(
            "tok-user".into(),
            vec![scope],
            &super::super::token_catalog(),
        )
        .unwrap();

        f.host.aliases.lock().unwrap()["root"]["api_tokens"] = json!([token_1]);
        assert!(token_authenticated(
            &f.host,
            &bearer_headers(&secret_1),
            "/api/apps",
            "GET"
        ));
        assert!(!token_authenticated(
            &f.host,
            &bearer_headers(&secret_2),
            "/api/apps",
            "GET"
        ));

        // Direct in-place replacement (same array length) still invalidates cache.
        f.host.aliases.lock().unwrap()["root"]["api_tokens"] = json!([token_2]);
        assert!(!token_authenticated(
            &f.host,
            &bearer_headers(&secret_1),
            "/api/apps",
            "GET"
        ));
        assert!(token_authenticated(
            &f.host,
            &bearer_headers(&secret_2),
            "/api/apps",
            "GET"
        ));

        // Revocation via tokens::revoke bumps generation and rejects token.
        super::super::tokens::revoke(&f.host, &token_2.hash).unwrap();
        assert!(!token_authenticated(
            &f.host,
            &bearer_headers(&secret_2),
            "/api/apps",
            "GET"
        ));
    }

    #[test]
    fn failed_sign_ins_mask_addresses_group_floods_and_expire() {
        assert_eq!(mask_peer("127.0.0.1".parse().unwrap()), "loopback");
        assert_eq!(mask_peer("::1".parse().unwrap()), "loopback");
        assert_eq!(mask_peer("192.168.1.42".parse().unwrap()), "192.168.1.x");
        assert_eq!(
            mask_peer("2001:db8:85a3:42:1:2:3:4".parse().unwrap()),
            "2001:db8:85a3:42::/64"
        );

        let mut log = FailedSignIns::default();
        let t0 = 1_700_000_000u64;
        let peer_a: std::net::IpAddr = "192.168.1.42".parse().unwrap();
        let peer_b: std::net::IpAddr = "192.168.1.99".parse().unwrap();
        let first = log.record(peer_a, FailureReason::InvalidCredentials, t0);
        assert!(first.is_some());
        // Repeated attempt within the log window is grouped and log-suppressed.
        assert!(
            log.record(peer_b, FailureReason::InvalidCredentials, t0 + 10)
                .is_some()
        );
        assert!(
            log.record(peer_a, FailureReason::InvalidCredentials, t0 + 20)
                .is_none()
        );
        // After the rate-limit interval a summary log emits with suppressed count.
        let summary = log
            .record(peer_a, FailureReason::InvalidCredentials, t0 + 61)
            .expect("summary log due");
        assert_eq!(summary.count, 3);
        assert_eq!(summary.suppressed, 1);
        assert_eq!(summary.source, "192.168.1.x");

        // Flood beyond MAX_ENTRIES collapses into one grouped row without unbounded growth.
        for idx in 0..(FailedSignIns::MAX_ENTRIES + 15) {
            let ip: std::net::IpAddr = format!("10.0.{}.5", idx + 1).parse().unwrap();
            log.record(ip, FailureReason::InvalidCredentials, t0 + 70);
        }
        let rows = log.snapshot(t0 + 70);
        assert_eq!(rows.len(), FailedSignIns::MAX_ENTRIES + 1);
        let serialized = serde_json::to_string(&rows).unwrap();
        assert!(!serialized.contains("192.168.1.42"));
        let grouped = rows
            .iter()
            .find(|r| r["grouped"] == true)
            .expect("grouped flood row");
        assert_eq!(grouped["source"], "Multiple addresses");
        assert_eq!(grouped["reason"], "flood");
        assert_eq!(grouped["count"], 17);

        // Entries expire after RETENTION_SECS.
        assert!(
            log.snapshot(t0 + 70 + FailedSignIns::RETENTION_SECS)
                .is_empty()
        );
    }

    #[tokio::test]
    async fn login_records_failed_disabled_and_locked_out_without_typed_data() {
        let f = Fixture::new();
        let peer: std::net::IpAddr = "198.51.100.24".parse().unwrap();
        let mut conn = f.connection(true);
        conn.peer = std::net::SocketAddr::new(peer, 54321);
        let body = json!({
            "username": "secret-typed-user",
            "password": "secret-typed-password",
        });

        // Disabled (no credentials configured): records not_configured, keeps 401.
        let unconfigured = login(&f.host, &Method::POST, &HeaderMap::new(), &conn, &body).await;
        assert_eq!(unconfigured.status(), StatusCode::UNAUTHORIZED);

        // Configure credentials: wrong password records invalid_credentials, keeps 401.
        let stored = Credentials::new("real-owner".into(), "right-secret").unwrap();
        f.host.save_credentials(&stored).unwrap();
        *f.host.credentials.write().unwrap() = Some(stored);
        let failed = login(&f.host, &Method::POST, &HeaderMap::new(), &conn, &body).await;
        assert_eq!(failed.status(), StatusCode::UNAUTHORIZED);

        // Right password still succeeds and keeps the prior failure visible for review.
        let good = json!({"username": "real-owner", "password": "right-secret"});
        let ok = login(&f.host, &Method::POST, &HeaderMap::new(), &conn, &good).await;
        assert_eq!(ok.status(), StatusCode::OK);

        // Locked-out peer stays 429 and records locked_out.
        let locked_peer: std::net::IpAddr = "198.51.100.77".parse().unwrap();
        conn.peer = std::net::SocketAddr::new(locked_peer, 54322);
        {
            let mut sign_ins = SIGN_INS.lock().unwrap();
            let now = Instant::now();
            for _ in 0..10 {
                sign_ins.failed(locked_peer, now);
            }
        }
        let locked = login(&f.host, &Method::POST, &HeaderMap::new(), &conn, &body).await;
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
        SIGN_INS.lock().unwrap().succeeded(locked_peer);

        let listed = list_sessions(&f.host, &HeaderMap::new());
        let rows = listed["failed_sign_ins"].as_array().unwrap();
        let text = serde_json::to_string(rows).unwrap();
        for secret in [
            "secret-typed-user",
            "secret-typed-password",
            "real-owner",
            "right-secret",
            "198.51.100.24",
            "198.51.100.77",
        ] {
            assert!(!text.contains(secret), "{secret} leaked in {text}");
        }
        for reason in ["not_configured", "invalid_credentials", "locked_out"] {
            assert!(
                rows.iter().any(|r| r["reason"] == reason),
                "missing {reason} in {text}"
            );
        }
    }
}
