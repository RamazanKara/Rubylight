//! Pairing a device: PINs, approvals and invites, shared by every protocol.

use crate::state::{PendingPin, Shared};
use anyhow::Result;
use butterpollo_crypto::crypto;
use butterpollo_session::state::Client;
use std::time::{Duration, Instant};

pub mod pake;

/// The console's Devices page offers this button where pairing is off.
pub const PAIRING_OFF: &str = "Pairing is turned off on this PC. In the Rubylight console, open Devices and choose Allow pairing.";
pub const PAIRING_TIMED_OUT: &str =
    "Nobody entered the PIN on the PC within 5 minutes. Pair again.";
pub const PAIRING_CANCELLED: &str = "Pairing was cancelled on the PC. Pair again to get a new PIN.";
pub const ANOTHER_DEVICE_PAIRING_MSG: &str =
    "another device is pairing with this PC; finish or cancel that first";

/// Whether a pairing request has to wait for another device's: Moonlight's
/// apps share one unique ID, so only the certificate tells devices apart. The
/// same device asking again replaces its own request, as after a wrong PIN.
pub fn another_device_pairing(existing: Option<(&str, bool)>, certificate: &str) -> bool {
    existing.is_some_and(|(theirs, active)| active && theirs != certificate)
}

/// Why nobody is asked for the PIN of a device that wants to pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinRefused {
    AnotherDevice,
    TooMany,
    TooManyFromAddress,
}
impl std::fmt::Display for PinRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AnotherDevice => ANOTHER_DEVICE_PAIRING_MSG,
            Self::TooMany => "pairing request limit reached",
            Self::TooManyFromAddress => "pairing request limit reached for this address",
        })
    }
}
impl std::error::Error for PinRefused {}

/// A device may try again while its old handler is still unwinding. The console,
/// popup and cleanup all refer to the same single wait for both pairing methods.
pub struct PinGuard {
    host: Shared,
    device: String,
    request_id: uuid::Uuid,
}

impl PinGuard {
    pub fn install(h: &Shared, id: &str, pending: PendingPin) -> Result<Self, PinRefused> {
        let mut pins = h.pins.lock().unwrap();
        pins.retain(|_, p| p.created.elapsed() < Duration::from_secs(300));
        // Recheck under the insertion lock: the earlier certificate check and
        // removal of an unfinished handshake are separate from publication.
        if another_device_pairing(
            pins.get(id).map(|p| (p.certificate.as_str(), p.waiting())),
            &pending.certificate,
        ) {
            return Err(PinRefused::AnotherDevice);
        }
        if pins.len() >= 32 && !pins.contains_key(id) {
            return Err(PinRefused::TooMany);
        }
        if pins
            .iter()
            .filter(|(key, p)| key.as_str() != id && same_peer(p.address, pending.address))
            .count()
            >= 2
        {
            return Err(PinRefused::TooManyFromAddress);
        }
        let request_id = pending.request_id;
        pins.insert(id.to_owned(), pending);
        Ok(Self {
            host: h.clone(),
            device: id.to_owned(),
            request_id,
        })
    }

    pub fn notify(&self, name: &str, peer: std::net::SocketAddr) {
        if may_notify_peer(peer.ip(), Instant::now()) {
            let (title, text) = crate::state::pairing_notice(name, peer.ip());
            butterpollo_win_io::tray::notify_pairing(&self.device, &title, &text);
        }
        crate::state::maybe_show_pairing_popup(
            &self.host,
            &self.device,
            self.request_id,
            name,
            peer,
        );
    }
}

impl Drop for PinGuard {
    fn drop(&mut self) {
        {
            let mut pins = self.host.pins.lock().unwrap_or_else(|e| e.into_inner());
            if pins
                .get(&self.device)
                .is_none_or(|p| p.request_id == self.request_id)
            {
                pins.remove(&self.device);
                butterpollo_win_io::tray::pairing_request_ended(&self.device);
            }
        }
        crate::state::dismiss_pairing_popup(Some(&self.request_id.to_string()));
    }
}

/// How many tray pairing notices one peer (an IPv4 address or an IPv6 /64, which a whole home
/// network may share) raises in [`NOTICE_WINDOW`]: enough for a request cancelled and tried again
/// or a second device of the same network, few enough that a device asking again and again
/// doesn't flood the desktop. The console lists every request.
const NOTICE_BURST: usize = 3;
const NOTICE_WINDOW: Duration = Duration::from_secs(30);
type Notices = std::collections::BTreeMap<std::net::IpAddr, Vec<Instant>>;
static NOTICES: std::sync::Mutex<Notices> = std::sync::Mutex::new(Notices::new());

/// Whether `peer` may raise the tray's pairing notice at `now`, and if so, counts it. Only a
/// notice that shows counts.
fn may_notify(notices: &mut Notices, peer: std::net::IpAddr, now: Instant) -> bool {
    notices.retain(|_, shown| {
        shown.retain(|at| now.saturating_duration_since(*at) < NOTICE_WINDOW);
        !shown.is_empty()
    });
    let shown = notices
        .entry(crate::network::peer_group(peer.to_canonical()))
        .or_default();
    if shown.len() >= NOTICE_BURST {
        return false;
    }
    shown.push(now);
    true
}

fn may_notify_peer(peer: std::net::IpAddr, now: Instant) -> bool {
    may_notify(&mut NOTICES.lock().unwrap(), peer, now)
}

/// Whether two peers count as one for the pairing limits: the same IPv4 address, or the same IPv6
/// /64, whose privacy addresses one device rotates through.
pub fn same_peer(a: std::net::IpAddr, b: std::net::IpAddr) -> bool {
    let group = |ip: std::net::IpAddr| crate::network::peer_group(ip.to_canonical());
    group(a) == group(b)
}

pub fn pairing_id(id: &str, peer: std::net::IpAddr) -> String {
    format!(
        "{}_{}",
        hex::encode(crypto::hash(id.as_bytes())),
        hex::encode(crypto::hash(peer.to_canonical().to_string().as_bytes()))
    )
}
/// A known pairing restriction, safe to return after proof of the certificate.
#[derive(Debug)]
pub(crate) struct PairingRefused(pub &'static str);
impl std::fmt::Display for PairingRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for PairingRefused {}

/// Pairs the device that answered invite `invite`, and spends it. A device already paired on its own
/// keeps its rights, and the invite stays.
pub fn complete_invite_pairing(
    h: &Shared,
    invite: u32,
    name: &str,
    certificate: &str,
    peer: std::net::IpAddr,
) -> Result<()> {
    let der = crypto::certificate_der(certificate)?;
    let mut state = h.paired.write().unwrap();
    if let Some(reason) = crate::device_access::pairing_refusal(&state, &der) {
        return Err(PairingRefused(reason).into());
    }
    let existing = state
        .clients
        .iter()
        .find(|c| c.der().is_ok_and(|b| crypto::equal(&b, &der)));
    if existing.is_some_and(|c| crate::invites::invited(c).is_none()) {
        return Err(PairingRefused(
            "This device is already paired with this PC. Open the PC without the invite.",
        )
        .into());
    }
    let existing = existing.map(|c| c.uuid.clone());
    let uuid = existing
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let (perm, guest) = crate::invites::entitle(h, &state, invite)?;
    let before = state.clone();
    let mut extra = std::collections::BTreeMap::new();
    extra.insert(
        butterpollo_session::invites::MARKER.to_owned(),
        guest.marker(),
    );
    state
        .add(
            &h.paired_path,
            Client {
                name: name.to_owned(),
                cert: certificate.to_owned(),
                uuid: uuid.clone(),
                perm,
                enabled: true,
                extra,
            },
        )
        .map_err(|error| {
            tracing::error!(error = %format!("{error:#}"), "an invited device could not be saved");
            error.context(crate::pairing_approvals::NotSaved)
        })?;
    if existing.is_some() {
        let mut next = state.clone();
        if let Some(client) = next.clients.iter_mut().find(|c| c.uuid == uuid)
            && crate::invites::apply(client, perm, guest)
        {
            next.save(&h.paired_path)?;
            *state = next;
        }
    }
    // Spent only now: a device that could not be saved leaves the link usable. `paired` is still
    // held, so no other pairing took it meanwhile; one taken back or ended in between pairs
    // nothing.
    if let Err(error) = crate::invites::spend(h, invite, &uuid, name) {
        // In memory whatever the disk says: a save that fails here must not leave the device
        // paired for a link that was taken back.
        let saved = before.save(&h.paired_path);
        *state = before;
        if let Err(save_error) = saved {
            tracing::error!(error = %format!("{save_error:#}"), "an unspent invite's device could not be removed from the saved list");
        }
        return Err(error);
    }
    drop(state);
    tracing::info!(client=%name, invite, %peer, until = guest.until, "device paired from an invite");
    crate::internet_play::refresh(h);
    h.webhook(
        "pairing.paired",
        serde_json::json!({"device": crate::webhooks::device(&uuid, name), "transport": "invite"}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_peer_raises_three_tray_notices_per_30_seconds_across_its_ipv6_prefix() {
        let mut notices = Notices::new();
        let start = Instant::now();
        let ip = |text: &str| text.parse::<std::net::IpAddr>().unwrap();
        assert!(may_notify(&mut notices, ip("fd00:1:2:3::1"), start));
        // A request tried again and a second device of the same /64 still raise theirs.
        let soon = start + Duration::from_secs(5);
        assert!(may_notify(&mut notices, ip("fd00:1:2:3::1"), soon));
        assert!(may_notify(&mut notices, ip("fd00:1:2:3:aaaa::9"), soon));
        // A fourth within the window, from any address of the prefix, waits.
        assert!(!may_notify(&mut notices, ip("fd00:1:2:3:bbbb::7"), soon));
        // Another prefix and an IPv4 peer have their own count, however the address is written.
        assert!(may_notify(&mut notices, ip("fd00:1:2:4::1"), soon));
        for _ in 0..NOTICE_BURST {
            assert!(may_notify(&mut notices, ip("::ffff:192.168.1.9"), soon));
        }
        assert!(!may_notify(&mut notices, ip("192.168.1.9"), soon));
        // The first notice leaves the window: one more may show.
        assert!(may_notify(
            &mut notices,
            ip("fd00:1:2:3::2"),
            start + NOTICE_WINDOW
        ));
        assert!(!may_notify(
            &mut notices,
            ip("fd00:1:2:3::2"),
            start + NOTICE_WINDOW
        ));
    }

    #[test]
    fn the_pairing_limits_count_an_ipv6_prefix_as_one_peer() {
        let ip = |text: &str| text.parse::<std::net::IpAddr>().unwrap();
        assert!(same_peer(ip("fd00:1:2:3::1"), ip("fd00:1:2:3:ffff::2")));
        assert!(!same_peer(ip("fd00:1:2:3::1"), ip("fd00:1:2:4::1")));
        assert!(same_peer(ip("::ffff:10.0.0.2"), ip("10.0.0.2")));
        assert!(!same_peer(ip("10.0.0.2"), ip("10.0.0.3")));
    }

    #[test]
    fn access_ends_full_pairing_keeps_its_name_rights_and_unused_invite() {
        let f = crate::state::test_support::Fixture::new();
        let identity = crypto::Identity::generate().unwrap();
        let uuid = "paired-full-uuid";
        f.host
            .paired
            .write()
            .unwrap()
            .add(
                &f.host.paired_path,
                Client {
                    name: "Steam Deck".into(),
                    cert: identity.certificate.clone(),
                    uuid: uuid.into(),
                    perm: u32::MAX,
                    enabled: true,
                    extra: Default::default(),
                },
            )
            .unwrap();

        let created = crate::invites::create(&f.host, None, None, None).unwrap();
        let reformatted = format!(
            "  {}\r\n",
            identity.certificate.trim().replace('\n', "\r\n")
        );
        {
            let mut state = f.host.paired.write().unwrap();
            state.clients[0]
                .set_access_duration(Some(butterpollo_session::state::access::FOUR_HOURS));
        }
        let end = f.host.paired.read().unwrap().clients[0].access_end();
        let refusal = complete_invite_pairing(
            &f.host,
            created.id,
            "Steam Deck Renamed",
            &reformatted,
            "127.0.0.1".parse().unwrap(),
        )
        .unwrap_err();
        assert!(refusal.to_string().contains("already paired"));

        let paired = f.host.paired.read().unwrap();
        assert_eq!(paired.clients[0].access_end(), end);
        assert_eq!(paired.clients.len(), 1);
        assert_eq!(paired.clients[0].uuid, uuid);
        assert_eq!(paired.clients[0].perm, u32::MAX);
        assert!(
            butterpollo_session::invites::invited_guest(&paired.clients[0]).is_none(),
            "existing full client must not be marked as an invite guest"
        );
        assert_eq!(paired.clients[0].name, "Steam Deck");
        drop(paired);
        let invite = f.host.invites.locked().revoke(created.id).unwrap();
        assert!(
            invite.redeemed.is_none(),
            "single-use invite must stay unspent when redeemed by an already-paired client"
        );
    }

    #[test]
    fn another_device_cannot_take_over_a_pairing_in_progress() {
        use super::another_device_pairing as blocked;
        // Nothing pending, or this device asking again (after a wrong PIN).
        assert!(!blocked(None, "mine"));
        assert!(!blocked(Some(("mine", true)), "mine"));
        // Another device whose request is still waiting or handshaking.
        assert!(blocked(Some(("theirs", true)), "mine"));
        // Another device that gave up: its stale request is replaced.
        assert!(!blocked(Some(("theirs", false)), "mine"));
    }
}
