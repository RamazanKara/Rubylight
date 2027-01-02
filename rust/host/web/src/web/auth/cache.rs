//! Sign-in attempt rate limiter and verified Basic-credential cache for the web console.

use butterpollo_session::state::Credentials;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

/// Sign-in attempts per address over the last minute. The login form,
/// Basic credentials, and password verification share it, so none lets a peer
/// guess the password at full speed. Loopback is intentionally throttled per
/// address as well (local processes and reverse proxies can still brute-force),
/// while non-loopback IPv6 counts per /64, the block one LAN host can take
/// addresses from.
pub(crate) struct SignIns {
    pub(crate) attempts: std::collections::HashMap<std::net::IpAddr, (Instant, u32)>,
}

pub(super) static SIGN_INS: std::sync::LazyLock<std::sync::Mutex<SignIns>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(SignIns {
            attempts: Default::default(),
        })
    });

impl SignIns {
    const LIMIT: u32 = 10;
    const WINDOW: Duration = Duration::from_secs(60);
    pub(crate) const TRACKED: usize = 1024;

    fn key(peer: std::net::IpAddr) -> std::net::IpAddr {
        let peer = peer.to_canonical();
        match peer {
            std::net::IpAddr::V6(address) if !address.is_loopback() => {
                std::net::Ipv6Addr::from(u128::from(address) & (u128::MAX << 64)).into()
            }
            other => other,
        }
    }

    /// Whether `peer` may attempt sign-in without counting against the limit.
    pub(crate) fn allowed(&mut self, peer: std::net::IpAddr, now: Instant) -> bool {
        let key = Self::key(peer);
        self.attempts
            .retain(|_, (since, _)| now.saturating_duration_since(*since) < Self::WINDOW);
        self.attempts
            .get(&key)
            .is_none_or(|(_, count)| *count < Self::LIMIT)
    }

    /// Record a failed sign-in attempt for `peer`.
    pub(crate) fn failed(&mut self, peer: std::net::IpAddr, now: Instant) {
        let key = Self::key(peer);
        self.attempts
            .retain(|_, (since, _)| now.saturating_duration_since(*since) < Self::WINDOW);
        // Full: forget the oldest address instead of refusing every new
        // one, which would let a flood of addresses lock everyone out.
        if self.attempts.len() >= Self::TRACKED
            && !self.attempts.contains_key(&key)
            && let Some(oldest) = self
                .attempts
                .iter()
                .min_by_key(|(_, (since, _))| *since)
                .map(|(address, _)| *address)
        {
            self.attempts.remove(&oldest);
        }
        let (_, count) = self.attempts.entry(key).or_insert((now, 0));
        *count = count.saturating_add(1);
    }

    pub(crate) fn succeeded(&mut self, peer: std::net::IpAddr) {
        let key = Self::key(peer);
        self.attempts.remove(&key);
    }
}

/// Basic credentials that passed PBKDF2 in the last five minutes, so a
/// script that sends them with every request is not slowed (and the host
/// not loaded) by 600,000 rounds each time. A key binds the stored username,
/// salt and hash, so it never matches once the password or its hash changes.
pub(crate) struct BasicCache {
    /// Key: when it was verified, and the stored credentials it was checked against.
    pub(crate) entries: std::collections::HashMap<[u8; 32], (Instant, [u8; 32])>,
}

pub(crate) static BASIC_CACHE: std::sync::LazyLock<std::sync::Mutex<BasicCache>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(BasicCache {
            entries: Default::default(),
        })
    });

impl BasicCache {
    pub(crate) const TTL: Duration = Duration::from_secs(300);
    pub(crate) const CAPACITY: usize = 64;

    fn digest(parts: &[&[u8]]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for part in parts {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
        hasher.finalize().into()
    }

    /// The stored credentials, without the attempt.
    fn owner(stored: &Credentials) -> [u8; 32] {
        Self::digest(&[
            stored.username.as_bytes(),
            stored.salt.as_bytes(),
            stored.password.as_bytes(),
        ])
    }

    /// The attempt `user`/`pass` against `stored`; usernames compare as
    /// [`Credentials::verifies`] does.
    pub(crate) fn key(stored: &Credentials, user: &str, pass: &str) -> [u8; 32] {
        Self::digest(&[
            &Self::owner(stored),
            user.trim().to_ascii_lowercase().as_bytes(),
            pass.as_bytes(),
        ])
    }

    fn expire(&mut self, now: Instant) {
        self.entries
            .retain(|_, (since, _)| now.saturating_duration_since(*since) < Self::TTL);
    }

    /// Whether `key` was verified within the last [`Self::TTL`].
    pub(crate) fn hit(&mut self, key: &[u8; 32], now: Instant) -> bool {
        self.expire(now);
        self.entries.contains_key(key)
    }

    /// Remember that `key` passed against `stored` at `now`; full, the oldest entry goes.
    pub(crate) fn insert(&mut self, key: [u8; 32], stored: &Credentials, now: Instant) {
        self.expire(now);
        if self.entries.len() >= Self::CAPACITY
            && !self.entries.contains_key(&key)
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (since, _))| *since)
                .map(|(key, _)| *key)
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, (now, Self::owner(stored)));
    }

    /// Drop every attempt verified against `stored`, which was just replaced.
    pub(crate) fn forget(&mut self, stored: &Credentials) {
        let owner = Self::owner(stored);
        self.entries.retain(|_, (_, of)| *of != owner);
    }
}

/// Why a console sign-in attempt failed (never carries user-entered text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureReason {
    InvalidCredentials,
    LockedOut,
    NotConfigured,
    Flood,
}

impl FailureReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidCredentials => "invalid_credentials",
            Self::LockedOut => "locked_out",
            Self::NotConfigured => "not_configured",
            Self::Flood => "flood",
        }
    }
}

/// A rate-limited log emission returned by [`FailedSignIns::record`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedLogEvent {
    pub(crate) source: String,
    pub(crate) reason: FailureReason,
    pub(crate) count: u32,
    pub(crate) suppressed: u32,
    pub(crate) grouped: bool,
}

#[derive(Clone, Debug)]
struct FailedEntry {
    id: String,
    key: std::net::IpAddr,
    source: String,
    reason: FailureReason,
    count: u32,
    first_at: u64,
    last_at: u64,
    last_logged_at: u64,
    suppressed_logs: u32,
}

#[derive(Clone, Debug)]
struct GroupedFailures {
    count: u32,
    first_at: u64,
    last_at: u64,
    last_logged_at: u64,
    suppressed_logs: u32,
}

/// Minimized source label for failed sign-in rows and logs. Never returns a full IP address.
pub(crate) fn mask_peer(peer: std::net::IpAddr) -> String {
    match peer.to_canonical() {
        ip if ip.is_loopback() => "loopback".into(),
        std::net::IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            format!("{a}.{b}.{c}.x")
        }
        std::net::IpAddr::V6(v6) => {
            let [s0, s1, s2, s3, ..] = v6.segments();
            format!("{s0:x}:{s1:x}:{s2:x}:{s3:x}::/64")
        }
    }
}

fn failure_id(source: &str, reason: FailureReason) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    hasher.update(b"\0");
    hasher.update(reason.as_str().as_bytes());
    let digest = hasher.finalize();
    format!("f-{}", hex::encode(&digest[..6]))
}

/// Bounded in-memory log of recent failed console sign-in attempts. Groups
/// repeated failures from the same minimized source, folds overflow sources
/// into one grouped flood row, rate-limits log emissions, and never stores
/// usernames, passwords, User-Agents or full IP addresses.
#[derive(Default)]
pub(crate) struct FailedSignIns {
    entries: Vec<FailedEntry>,
    grouped: Option<GroupedFailures>,
}

pub(super) static FAILED_SIGN_INS: std::sync::LazyLock<std::sync::Mutex<FailedSignIns>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(FailedSignIns::default()));

impl FailedSignIns {
    pub(crate) const MAX_ENTRIES: usize = 20;
    pub(crate) const RETENTION_SECS: u64 = 24 * 60 * 60;
    pub(crate) const LOG_INTERVAL_SECS: u64 = 60;
    const GROUPED_ID: &'static str = "f-grouped";
    const GROUPED_SOURCE: &'static str = "Multiple addresses";

    fn prune(&mut self, now: u64) {
        self.entries
            .retain(|entry| now.saturating_sub(entry.last_at) < Self::RETENTION_SECS);
        if self
            .grouped
            .as_ref()
            .is_some_and(|g| now.saturating_sub(g.last_at) >= Self::RETENTION_SECS)
        {
            self.grouped = None;
        }
    }

    /// Record one failed sign-in attempt, returning a log event when one is due.
    pub(crate) fn record(
        &mut self,
        peer: std::net::IpAddr,
        reason: FailureReason,
        now: u64,
    ) -> Option<FailedLogEvent> {
        self.prune(now);
        let key = SignIns::key(peer);
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.key == key && entry.reason == reason)
        {
            entry.count = entry.count.saturating_add(1);
            entry.last_at = now.max(entry.last_at);
            if now.saturating_sub(entry.last_logged_at) >= Self::LOG_INTERVAL_SECS {
                let suppressed = std::mem::take(&mut entry.suppressed_logs);
                entry.last_logged_at = now;
                return Some(FailedLogEvent {
                    source: entry.source.clone(),
                    reason: entry.reason,
                    count: entry.count,
                    suppressed,
                    grouped: false,
                });
            }
            entry.suppressed_logs = entry.suppressed_logs.saturating_add(1);
            return None;
        }
        if self.entries.len() < Self::MAX_ENTRIES {
            let source = mask_peer(key);
            let id = failure_id(&source, reason);
            self.entries.push(FailedEntry {
                id,
                key,
                source: source.clone(),
                reason,
                count: 1,
                first_at: now,
                last_at: now,
                last_logged_at: now,
                suppressed_logs: 0,
            });
            return Some(FailedLogEvent {
                source,
                reason,
                count: 1,
                suppressed: 0,
                grouped: false,
            });
        }
        match &mut self.grouped {
            Some(grouped) => {
                grouped.count = grouped.count.saturating_add(1);
                grouped.last_at = now.max(grouped.last_at);
                if now.saturating_sub(grouped.last_logged_at) >= Self::LOG_INTERVAL_SECS {
                    let suppressed = std::mem::take(&mut grouped.suppressed_logs);
                    grouped.last_logged_at = now;
                    return Some(FailedLogEvent {
                        source: Self::GROUPED_SOURCE.into(),
                        reason: FailureReason::Flood,
                        count: grouped.count,
                        suppressed,
                        grouped: true,
                    });
                }
                grouped.suppressed_logs = grouped.suppressed_logs.saturating_add(1);
                None
            }
            None => {
                self.grouped = Some(GroupedFailures {
                    count: 1,
                    first_at: now,
                    last_at: now,
                    last_logged_at: now,
                    suppressed_logs: 0,
                });
                Some(FailedLogEvent {
                    source: Self::GROUPED_SOURCE.into(),
                    reason: FailureReason::Flood,
                    count: 1,
                    suppressed: 0,
                    grouped: true,
                })
            }
        }
    }

    /// Bounded, newest-first snapshot for `GET /api/auth/sessions`.
    pub(crate) fn snapshot(&mut self, now: u64) -> Vec<serde_json::Value> {
        self.prune(now);
        let mut rows: Vec<(u64, serde_json::Value)> = self
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.last_at,
                    serde_json::json!({
                        "id": entry.id,
                        "source": entry.source,
                        "count": entry.count,
                        "first_at": entry.first_at,
                        "last_at": entry.last_at,
                        "reason": entry.reason.as_str(),
                        "grouped": false,
                    }),
                )
            })
            .collect();
        if let Some(grouped) = &self.grouped {
            rows.push((
                grouped.last_at,
                serde_json::json!({
                    "id": Self::GROUPED_ID,
                    "source": Self::GROUPED_SOURCE,
                    "count": grouped.count,
                    "first_at": grouped.first_at,
                    "last_at": grouped.last_at,
                    "reason": FailureReason::Flood.as_str(),
                    "grouped": true,
                }),
            ));
        }
        rows.sort_by_key(|(last_at, _)| std::cmp::Reverse(*last_at));
        rows.into_iter().map(|(_, row)| row).collect()
    }
}
