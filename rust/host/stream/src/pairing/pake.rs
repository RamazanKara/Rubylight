//! Pairing by PIN with SPAKE2, bound to the certificates of both sides: the sessions that wait for
//! their second step, the attempts each address has left, and the two steps themselves.
//!
//! The SHA-256 fingerprints of both certificates are bound into the SPAKE2 transcript and the
//! confirmation MACs, so somebody in between gets at most one online PIN guess and no offline
//! dictionary search.

use super::{
    PAIRING_CANCELLED, PAIRING_OFF, PAIRING_TIMED_OUT, PinGuard, PinRefused,
    complete_invite_pairing, same_peer,
};
use crate::{
    device_access::pairing_refusal,
    pairing_approvals::ApproverRevoked,
    state::{PendingPin, Shared},
};
use butterpollo_crypto::{
    crypto,
    spake2::{
        CONFIRM_LEN, FINGERPRINT_LEN, HostSpake2Pairing, cert_fingerprint_der, identity_fingerprint,
    },
};
use butterpollo_session::state::Client;
use rubylight_protocol::session_cipher::PAKE_MAX_ATTEMPTS;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

const SESSION_TTL: Duration = Duration::from_secs(300);
/// The longest message [`start`] takes from a device, in bytes.
pub const MAX_MESSAGE: usize = 256;
pub(crate) const MAX_SESSIONS: usize = 32;
/// [`SESSION_TTL`] is how long the attempts of an address count.
pub const TOO_MANY_ATTEMPTS: &str =
    "Too many pairings with this PC failed. Wait five minutes, then try again.";

/// Active SPAKE2 pairing sessions and per-peer failed-attempt lockout state.
#[derive(Default)]
pub struct PakeStore {
    pub(crate) sessions: HashMap<String, ActivePake>,
    pub(crate) attempts: HashMap<IpAddr, (u8, Instant)>,
}

pub(crate) struct ActivePake {
    pub(crate) pake: HostSpake2Pairing,
    pub(crate) pairing_id: String,
    pub(crate) cert_pem: String,
    pub(crate) peer: IpAddr,
    pub(crate) client_fp: [u8; FINGERPRINT_LEN],
    pub(crate) permission: Option<u32>,
    pub(crate) offer: Option<butterpollo_crypto::pairing::Offer>,
    pub(crate) approver: Option<String>,
    pub(crate) created: Instant,
}

impl PakeStore {
    fn expire(&mut self) -> Vec<String> {
        let mut abandoned_approved = Vec::new();
        self.sessions.retain(|_, s| {
            let alive = s.created.elapsed() < SESSION_TTL;
            if !alive && s.approver.is_some() {
                abandoned_approved.push(s.pairing_id.clone());
            }
            alive
        });
        self.attempts
            .retain(|_, (_, at)| at.elapsed() < SESSION_TTL);
        abandoned_approved
    }

    pub(crate) fn locked_out(&mut self, peer: IpAddr) -> (bool, Vec<String>) {
        let abandoned = self.expire();
        let group = crate::network::peer_group(peer.to_canonical());
        let locked = self
            .attempts
            .get(&group)
            .is_some_and(|&(count, _)| u32::from(count) >= PAKE_MAX_ATTEMPTS);
        (locked, abandoned)
    }

    pub(crate) fn record_attempt(&mut self, peer: IpAddr) -> (u8, Vec<String>) {
        let abandoned = self.expire();
        let group = crate::network::peer_group(peer.to_canonical());
        let entry = self.attempts.entry(group).or_insert((0, Instant::now()));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = Instant::now();
        (entry.0, abandoned)
    }

    fn clear_failures(&mut self, peer: IpAddr) {
        let group = crate::network::peer_group(peer.to_canonical());
        self.attempts.remove(&group);
    }
}

fn strike_abandoned_approvals(h: &crate::state::Host, ids: Vec<String>) {
    for id in ids {
        crate::pairing_approvals::failed(h, &id);
    }
}

/// What a device sends first.
pub struct Start {
    /// Play outside the home requires a valid invitation.
    pub invite_only: bool,
    pub unique_id: String,
    pub name: Option<String>,
    /// Its SPAKE2 message, or `None` if what it sent could not be read.
    pub client_msg: Option<Vec<u8>>,
    /// The hash of a one-time PIN or an invite's PIN with `salt`, both as hex; without them somebody
    /// on the PC is asked for a PIN.
    pub auth: Option<String>,
    pub salt: Option<String>,
}

/// The PC's answer to [`Start`].
pub struct Started {
    pub session_id: String,
    pub host_msg: Vec<u8>,
    pub host_confirm: [u8; CONFIRM_LEN],
}

/// Why a step of the pairing was refused or failed, in the words its device gets.
#[derive(Debug)]
pub enum PakeError {
    PairingOff,
    Refused(&'static str),
    TooManyAttempts,
    InvalidId,
    InvalidCertificate(anyhow::Error),
    InvalidMessage,
    InvalidName(anyhow::Error),
    /// No one-time PIN is live, or none takes another answer from this address.
    OneTimePin(anyhow::Error),
    WrongOneTimePin,
    Pin(PinRefused),
    Cancelled,
    TimedOut,
    /// The device's message does not work with the PC's.
    Handshake(anyhow::Error),
    TooManySessions,
    /// Another device than the one that started the session.
    OtherDevice,
    UnknownSession,
    WrongPin(anyhow::Error),
    InviteNotCompleted,
    /// The device that approved this lost what is named here.
    ApproverRevoked(&'static str),
    NotSaved,
    Stopped(tokio::task::JoinError),
}
impl std::fmt::Display for PakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PairingOff => f.write_str(PAIRING_OFF),
            Self::Refused(reason) => f.write_str(reason),
            Self::TooManyAttempts => f.write_str(TOO_MANY_ATTEMPTS),
            Self::InvalidId => f.write_str("invalid unique_id"),
            Self::InvalidCertificate(e) => write!(f, "invalid client certificate: {e}"),
            Self::InvalidMessage => f.write_str("invalid client_msg_hex"),
            Self::InvalidName(e) | Self::OneTimePin(e) | Self::Handshake(e) | Self::WrongPin(e) => {
                e.fmt(f)
            }
            Self::WrongOneTimePin => f.write_str("invalid one-time PIN"),
            Self::Pin(refused) => refused.fmt(f),
            Self::Cancelled => f.write_str(PAIRING_CANCELLED),
            Self::TimedOut => f.write_str(PAIRING_TIMED_OUT),
            Self::TooManySessions => f.write_str("too many active SPAKE2 sessions"),
            Self::OtherDevice => f.write_str("SPAKE2 session identity mismatch"),
            Self::UnknownSession => f.write_str("unknown or expired SPAKE2 session"),
            Self::InviteNotCompleted => f.write_str("invite pairing could not be completed"),
            Self::ApproverRevoked(missing) => ApproverRevoked { missing }.fmt(f),
            Self::NotSaved => f.write_str("paired device could not be saved"),
            Self::Stopped(e) => write!(f, "SPAKE2 pairing failed: {e}"),
        }
    }
}
impl std::error::Error for PakeError {}

fn der_to_pem(der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        b64.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        b64.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        b64.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// The first step: resolves the PIN (of an invite, a one-time PIN, or typed by somebody on the PC)
/// and answers the device's message with the PC's own. `client_der` is the certificate whose key
/// the device at `from` proved to hold.
pub async fn start(
    h: &Shared,
    client_der: &[u8],
    from: SocketAddr,
    req: Start,
) -> Result<Started, PakeError> {
    let peer = from.ip().to_canonical();
    if !h.config.read().unwrap().boolean("enable_pairing", true) {
        return Err(PakeError::PairingOff);
    }
    if let Some(reason) = pairing_refusal(&h.paired.read().unwrap(), client_der) {
        return Err(PakeError::Refused(reason));
    }
    let (locked, abandoned) = {
        let mut store = h.pake_sessions.lock().unwrap();
        let (locked, mut abandoned) = store.locked_out(peer);
        if !locked && req.invite_only {
            // Reserve the attempt atomically, before checking the invitation. A valid
            // fifth attempt must still be able to issue and finish its challenge.
            abandoned.extend(store.record_attempt(peer).1);
        }
        (locked, abandoned)
    };
    strike_abandoned_approvals(h, abandoned);
    if locked {
        return Err(PakeError::TooManyAttempts);
    }
    if req.unique_id.is_empty()
        || req.unique_id.len() > 256
        || !req
            .unique_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(PakeError::InvalidId);
    }
    let cert_pem = der_to_pem(client_der);
    if let Err(e) = crypto::verify_pairing_certificate(&cert_pem) {
        return Err(PakeError::InvalidCertificate(e));
    }
    let client_msg = match req.client_msg {
        Some(bytes) if !bytes.is_empty() && bytes.len() <= MAX_MESSAGE => bytes,
        _ => return Err(PakeError::InvalidMessage),
    };
    let name = req.name.unwrap_or_else(|| "Nightjar".into());
    if let Err(e) = butterpollo_crypto::pairing::validate_device_name(&name) {
        return Err(PakeError::InvalidName(e));
    }
    let invitation = if req.invite_only {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
        let matched = crate::invites::matching(
            h,
            req.auth.as_deref().unwrap_or(""),
            req.salt.as_deref().unwrap_or(""),
        );
        if matched.is_none() || req.auth.is_none() || req.salt.is_none() {
            tokio::time::sleep_until(deadline).await;
            return Err(PakeError::WrongOneTimePin);
        }
        matched
    } else {
        None
    };
    let client_fp = cert_fingerprint_der(client_der);
    let pid = super::pairing_id(&req.unique_id, peer);
    // Evict and strike any previously issued, unfinished SPAKE2 session for this pairing ID
    // belonging to the same client certificate *before* awaiting a new approval so retrying
    // `/pake/start` never kills the new attempt's live approval stored under the same
    // deterministic `pid`, while another NAT peer with a different cert cannot abort it.
    let prior_abandoned = {
        let mut store = h.pake_sessions.lock().unwrap();
        let mut abandoned = Vec::new();
        store.sessions.retain(|_, s| {
            let keep = !(s.pairing_id == pid && s.client_fp == client_fp);
            if !keep && s.approver.is_some() {
                abandoned.push(s.pairing_id.clone());
            }
            keep
        });
        abandoned
    };
    strike_abandoned_approvals(h, prior_abandoned);
    let (pin, final_name, permission, offer, approver, invite) = if let (Some(auth), Some(salt)) =
        (req.auth.as_deref(), req.salt.as_deref())
    {
        if let Some((invite, pin)) = invitation.or_else(|| crate::invites::matching(h, auth, salt))
        {
            tracing::info!(client = %name, invite, %peer, "SPAKE2 pairing from an invite");
            (pin, name, None, None, None, Some(invite))
        } else {
            let matched = match h.otp.lock().unwrap().take_matching(auth, salt, peer) {
                Ok(m) => m,
                Err(e) => {
                    let (_, abandoned) = h.pake_sessions.lock().unwrap().record_attempt(peer);
                    strike_abandoned_approvals(h, abandoned);
                    return Err(PakeError::OneTimePin(e));
                }
            };
            if let Some(otp) = matched {
                tracing::info!(client = %name, "SPAKE2 pairing with a one-time PIN");
                let chosen = if otp.device_name.is_empty() {
                    name
                } else {
                    otp.device_name
                };
                (otp.pin, chosen, otp.permission, Some(otp.offer), None, None)
            } else {
                let (count, abandoned) = h.pake_sessions.lock().unwrap().record_attempt(peer);
                strike_abandoned_approvals(h, abandoned);
                tracing::warn!(client = %name, attempts = count, "SPAKE2 one-time PIN mismatch");
                return Err(PakeError::WrongOneTimePin);
            }
        }
    } else {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let pending = PendingPin::new(name.clone(), cert_pem.clone(), peer, sender);
        let guard = PinGuard::install(h, &pid, pending).map_err(PakeError::Pin)?;
        tracing::info!(client = %name, %peer, "SPAKE2 pairing PIN required");
        guard.notify(&name, from);
        let response = tokio::time::timeout(SESSION_TTL, receiver).await;
        drop(guard);
        let (pin, approved_name, permission, approver, offer) = match response {
            Ok(Ok(approved)) => approved,
            Ok(Err(_)) => return Err(PakeError::Cancelled),
            Err(_) => return Err(PakeError::TimedOut),
        };
        (pin, approved_name, permission, offer, approver, None)
    };

    let host_fp = identity_fingerprint(&h.identity);
    let mut pake = match HostSpake2Pairing::from_fingerprints(
        pid.clone(),
        final_name,
        client_fp,
        host_fp,
        &pin,
        invite,
    ) {
        Ok(p) => p,
        Err(e) => {
            if approver.is_some() {
                crate::pairing_approvals::not_saved(h, &pid);
            }
            return Err(PakeError::Handshake(e));
        }
    };
    let (host_msg, host_confirm) = match pake.start_challenge(&client_msg) {
        Ok(res) => res,
        Err(e) => {
            if !req.invite_only {
                let (_, abandoned) = h.pake_sessions.lock().unwrap().record_attempt(peer);
                strike_abandoned_approvals(h, abandoned);
            }
            if approver.is_some() {
                crate::pairing_approvals::failed(h, &pid);
            }
            return Err(PakeError::Handshake(e));
        }
    };
    let session_id = {
        let mut raw = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut raw);
        hex::encode(raw)
    };
    let (abandoned, start_error) = {
        let mut store = h.pake_sessions.lock().unwrap();
        let (locked, mut abandoned) = store.locked_out(peer);
        if locked && !req.invite_only {
            (abandoned, Some(PakeError::TooManyAttempts))
        } else {
            let replacing = store
                .sessions
                .values()
                .any(|s| s.pairing_id == pid && s.client_fp == client_fp);
            if !replacing && store.sessions.len() >= MAX_SESSIONS {
                (abandoned, Some(PakeError::TooManySessions))
            } else {
                // Count every issued SPAKE2 challenge against the peer's attempt budget immediately so
                // abandoned /start attempts (e.g. client detects wrong PIN locally and skips /finish)
                // still trigger the 5-attempt lockout. Cleared on successful /finish.
                if !req.invite_only {
                    abandoned.extend(store.record_attempt(peer).1);
                }
                store
                    .sessions
                    .retain(|_, s| !(s.pairing_id == pid && s.client_fp == client_fp));
                store.sessions.insert(
                    session_id.clone(),
                    ActivePake {
                        pake,
                        pairing_id: pid.clone(),
                        cert_pem,
                        peer,
                        client_fp,
                        permission,
                        offer,
                        approver: approver.clone(),
                        created: Instant::now(),
                    },
                );
                (abandoned, None)
            }
        }
    };
    strike_abandoned_approvals(h, abandoned);
    if let Some(error) = start_error {
        if approver.is_some() {
            crate::pairing_approvals::not_saved(h, &pid);
        }
        return Err(error);
    }
    Ok(Started {
        session_id,
        host_msg,
        host_confirm,
    })
}

/// The second step: pairs and saves the device if `confirm` proves that it knows the PIN.
/// `client_der` and `from` are as in [`start`], whose session only the same device may finish.
pub async fn finish(
    h: Shared,
    client_der: &[u8],
    from: SocketAddr,
    session_id: &str,
    confirm: [u8; CONFIRM_LEN],
) -> Result<(), PakeError> {
    let peer = from.ip().to_canonical();
    let client_fp = cert_fingerprint_der(client_der);
    let (active, mismatch, locked, abandoned) = {
        let mut store = h.pake_sessions.lock().unwrap();
        let mut abandoned = store.expire();
        // Verify peer/certificate identity before removing so a mismatched caller cannot
        // destroy another client's in-flight session. Gate lockout only when no session
        // matched: the 5th attempt's `/pake/start` incremented the counter to
        // `PAKE_MAX_ATTEMPTS` before issuing `session_id`, so rejecting here would brick
        // a valid 5th pairing.
        let identity_ok = store
            .sessions
            .get(session_id)
            .map(|entry| entry.client_fp == client_fp && same_peer(entry.peer, peer));
        match identity_ok {
            Some(false) => {
                let (_, more) = store.record_attempt(peer);
                abandoned.extend(more);
                (None, true, false, abandoned)
            }
            Some(true) => (store.sessions.remove(session_id), false, false, abandoned),
            None => {
                let (locked, more) = store.locked_out(peer);
                abandoned.extend(more);
                (None, false, locked, abandoned)
            }
        }
    };
    strike_abandoned_approvals(&h, abandoned);
    if mismatch {
        return Err(PakeError::OtherDevice);
    }
    let Some(mut active) = active else {
        if locked {
            return Err(PakeError::TooManyAttempts);
        }
        return Err(PakeError::UnknownSession);
    };
    tokio::task::spawn_blocking(move || {
        if let Err(e) = active.pake.finish(&confirm) {
            // Attempt was already counted at /start; do not double-count here.
            crate::pairing_approvals::failed(&h, &active.pairing_id);
            tracing::warn!(client = %active.pake.name, "SPAKE2 confirmation failed");
            return Err(PakeError::WrongPin(e));
        }
        h.pake_sessions.lock().unwrap().clear_failures(peer);
        if let Some(invite) = active.pake.invite {
            if let Err(e) = complete_invite_pairing(
                &h,
                invite,
                &active.pake.name,
                &active.cert_pem,
                peer,
            ) {
                if let Some(refused) = e.downcast_ref::<super::PairingRefused>() {
                    return Err(PakeError::Refused(refused.0));
                }
                tracing::warn!(error = %e, client = %active.pake.name, "SPAKE2 invite pairing failed");
                return Err(PakeError::InviteNotCompleted);
            }
            return Ok(());
        }
        let mut state = h.paired.write().unwrap();
        let der = crypto::certificate_der(&active.cert_pem).map_err(PakeError::InvalidCertificate)?;
        if let Some(reason) = pairing_refusal(&state, &der) {
            return Err(PakeError::Refused(reason));
        }
        let saved = (|| -> anyhow::Result<()> {
            let (perm, extra) = state.paired_device_rights(active.permission, active.offer);
            let crate::pairing_approvals::Granted {
                perm,
                extra,
                approver,
            } = crate::pairing_approvals::capped(
                &state,
                active.approver.as_deref(),
                perm,
                extra,
            )?;
            let uuid = uuid::Uuid::new_v4().to_string();
            state.add(
                &h.paired_path,
                Client {
                    name: active.pake.name.clone(),
                    cert: active.cert_pem.clone(),
                    uuid: uuid.clone(),
                    perm,
                    enabled: true,
                    extra,
                },
            )?;
            drop(state);
            crate::access::changed(&h);
            tracing::info!(client = %active.pake.name, "Client paired via SPAKE2 and saved");
            let mut paired = serde_json::json!({
                "device": crate::webhooks::device(&uuid, &active.pake.name),
                "transport": "moonlight"
            });
            if let Some(approver) = &approver {
                crate::pairing_approvals::paired(
                    &h,
                    &active.pairing_id,
                    approver,
                    &active.pake.name,
                    peer,
                );
                paired["approved_by"] = crate::webhooks::device(&approver.uuid, &approver.name);
            } else {
                crate::pairing_approvals::paired_by_owner(&h, peer);
            }
            h.webhook("pairing.paired", paired);
            Ok(())
        })();
        match saved {
            Ok(()) => Ok(()),
            Err(e) => {
                if let Some(revoked) =
                    e.downcast_ref::<crate::pairing_approvals::ApproverRevoked>()
                {
                    crate::pairing_approvals::approver_revoked(
                        &h,
                        &active.pairing_id,
                        revoked.missing,
                    );
                    return Err(PakeError::ApproverRevoked(revoked.missing));
                }
                tracing::warn!(error = %e, client = %active.pake.name, "SPAKE2 paired device could not be saved");
                crate::pairing_approvals::not_saved(&h, &active.pairing_id);
                Err(PakeError::NotSaved)
            }
        }
    })
    .await
    .unwrap_or_else(|e| Err(PakeError::Stopped(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_out_tailnet_peer_does_not_block_another() {
        let mut store = PakeStore::default();
        let first = "127.78.4.5".parse().unwrap();
        let other = "127.78.4.6".parse().unwrap();
        for _ in 0..PAKE_MAX_ATTEMPTS {
            store.record_attempt(first);
        }
        assert!(store.locked_out(first).0);
        assert!(!store.locked_out(other).0);
    }

    #[test]
    fn late_pairing_approval_failure_cleans_up_without_double_strike_after_wait_expires() {
        let f = crate::state::test_support::Fixture::new();
        let address: IpAddr = "192.168.1.77".parse().unwrap();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        {
            let mut approvals = crate::pairing_approvals::approvals(&f.host);
            approvals.running.insert(
                "req-late".into(),
                crate::pairing_approvals::Approval {
                    approver_name: "Phone".into(),
                    device: "Intruder".into(),
                    address,
                    created: Instant::now(),
                    outcome: Some(tx),
                },
            );
            // Simulate HANDSHAKE_WAIT timing out: `native_api::pairing` takes `outcome` and
            // records the strike once.
            assert!(
                approvals
                    .running
                    .get_mut("req-late")
                    .unwrap()
                    .outcome
                    .take()
                    .is_some()
            );
        }
        // A subsequent late `failed()` must remove the stale entry without recording a second strike.
        crate::pairing_approvals::failed(&f.host, "req-late");
        let approvals = crate::pairing_approvals::approvals(&f.host);
        assert!(!approvals.running.contains_key("req-late"));
        assert_eq!(approvals.wrong_pins_at("192.168.1.77"), 0);
    }
}
