//! One-time pairing PINs, pending PIN requests, and pairing tray notice formatting.

use anyhow::Result;
use butterpollo_crypto::pairing::Offer;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// A one-time PIN that lets a client pair with a passphrase, valid
/// [`ONE_TIME_PIN_LIFETIME`] and for [`OtpMisses`] wrong tries.
pub struct OneTimePin {
    pub pin: String,
    pub passphrase: String,
    pub device_name: String,
    pub created: Instant,
    pub misses: OtpMisses,
    /// The access the owner chose ([`butterpollo_session::state::pairing_access`]).
    pub permission: Option<u32>,
    /// What it offered when it was shown. Its device never gets more.
    pub offer: Offer,
}

/// Wrong one-time PIN answers by device address. Pairing needs no client
/// certificate, so one global count let any LAN device use up the invitation
/// meant for another.
#[derive(Default)]
pub struct OtpMisses {
    by_peer: HashMap<std::net::IpAddr, u8>,
    total: u8,
}
impl OtpMisses {
    /// Wrong answers one address may give.
    pub const PER_PEER: u8 = 5;
    /// Wrong answers from all addresses before the PIN is spent.
    pub const TOTAL: u8 = 32;
    pub fn refuses(&self, peer: std::net::IpAddr) -> bool {
        let key = crate::network::peer_group(peer);
        self.by_peer
            .get(&key)
            .is_some_and(|misses| *misses >= Self::PER_PEER)
    }
    /// Counts a wrong answer from `peer`; false once the PIN is spent.
    pub fn miss(&mut self, peer: std::net::IpAddr) -> bool {
        let key = crate::network::peer_group(peer);
        *self.by_peer.entry(key).or_default() += 1;
        self.total += 1;
        self.total < Self::TOTAL
    }
    /// Wrong answers from `peer` so far.
    #[cfg(any(test, feature = "test-support"))]
    pub fn count(&self, peer: std::net::IpAddr) -> u8 {
        let key = crate::network::peer_group(peer);
        self.by_peer.get(&key).copied().unwrap_or(0)
    }
}

pub const ONE_TIME_PIN_LIFETIME: Duration = Duration::from_secs(180);
/// Why a one-time PIN pairing found no live PIN.
pub const ONE_TIME_PIN_SPENT: &str =
    "no one-time pairing code is live: it was used or has expired; show a new one on the PC";

impl OneTimePin {
    pub fn live(&self) -> bool {
        self.created.elapsed() < ONE_TIME_PIN_LIFETIME
    }
    /// Whether it gives no more than a code made now for `permission`. What it offered when it
    /// was shown doesn't matter: a device paired since makes both give less.
    fn within(&self, permission: Option<u32>) -> bool {
        const VIEW: u32 = butterpollo_session::state::LATER_DEVICE_PERMISSION;
        // Without a choice the device may get to approve others, never with Watch only.
        (self.permission.is_some() || permission != Some(VIEW))
            && self.permission.unwrap_or(VIEW) & !permission.unwrap_or(VIEW) == 0
    }
}

/// The one-time PINs: the console's QR code, those it showed before, and the
/// PIN typed in Artemis. Making a typed one never replaces a QR code's, nor the
/// other way round, and pairing consumes only the one that matched.
#[derive(Default)]
pub struct OneTimePins {
    pub qr: Option<OneTimePin>,
    pub typed: Option<OneTimePin>,
    /// QR codes shown before `qr`, for no more access than it: their links may
    /// be on their way to a device, and work until their own time ends.
    pub earlier: Vec<OneTimePin>,
}
impl OneTimePins {
    /// The QR code for a device with `permission` and `offer`: the live one
    /// with just these while it has `reuse_left`, else one from `make`. A code's
    /// rights never change, as its link may be sent already. One for more access
    /// than is asked for now is withdrawn, any other keeps working.
    pub fn show_qr(
        &mut self,
        permission: Option<u32>,
        offer: Offer,
        reuse_left: Duration,
        make: impl FnOnce() -> OneTimePin,
    ) -> &OneTimePin {
        let mut codes = std::mem::take(&mut self.earlier);
        codes.extend(self.qr.take());
        codes.retain(OneTimePin::live);
        let shown = codes
            .iter()
            .position(|otp| {
                otp.permission == permission
                    && otp.offer == offer
                    && otp.created.elapsed() + reuse_left <= ONE_TIME_PIN_LIFETIME
            })
            .map(|at| codes.remove(at));
        codes.retain(|otp| {
            otp.within(permission)
                && otp.offer.seconds.unwrap_or(u32::MAX) <= offer.seconds.unwrap_or(u32::MAX)
        });
        self.earlier = codes;
        self.qr.insert(shown.unwrap_or_else(make))
    }
    /// The live PIN that with its passphrase and `salt` hashes to `auth`
    /// (Artemis' `otpauth`), taken out. PINs that refuse `peer`
    /// ([`OtpMisses::refuses`]) are not tried. A miss counts a wrong answer
    /// from `peer` against every PIN tried and closes one once it is
    /// spent. Fails when no PIN is live or every live one refuses `peer`.
    pub fn take_matching(
        &mut self,
        auth: &str,
        salt: &str,
        peer: std::net::IpAddr,
    ) -> Result<Option<OneTimePin>> {
        let auth = hex::decode(auth).ok();
        let (mut live, mut tried) = (false, false);
        let mut matches = |otp: &OneTimePin| {
            live = true;
            if otp.misses.refuses(peer) {
                return false;
            }
            tried = true;
            let expected = butterpollo_crypto::crypto::hash(
                format!("{}{salt}{}", otp.pin, otp.passphrase).as_bytes(),
            );
            auth.as_deref()
                .is_some_and(|auth| butterpollo_crypto::crypto::equal(&expected, auth))
        };
        for slot in [&mut self.qr, &mut self.typed] {
            if slot.as_ref().is_some_and(|otp| !otp.live()) {
                *slot = None;
            }
            if slot.as_ref().is_some_and(&mut matches) {
                return Ok(slot.take());
            }
        }
        self.earlier.retain(OneTimePin::live);
        if let Some(at) = self.earlier.iter().position(&mut matches) {
            return Ok(Some(self.earlier.remove(at)));
        }
        if !live {
            // Used, expired or never shown: `pair` answers 400, which clients
            // show as a refused code rather than an unreachable PC.
            anyhow::bail!("{ONE_TIME_PIN_SPENT}");
        }
        if !tried {
            anyhow::bail!("too many wrong one-time PIN answers from this address");
        }
        for slot in [&mut self.qr, &mut self.typed] {
            if let Some(otp) = slot.as_mut()
                && !otp.misses.refuses(peer)
                && !otp.misses.miss(peer)
            {
                *slot = None;
            }
        }
        self.earlier
            .retain_mut(|otp| otp.misses.refuses(peer) || otp.misses.miss(peer));
        Ok(None)
    }
}

/// What the console sends a waiting pairing request: the PIN, the device's
/// name, the access the owner chose (`None` keeps the default) and the uuid of
/// the paired device that typed the PIN (`None` from the console), and
/// a time-limited offer when the owner chose an end.
pub type PinEntry = (String, String, Option<u32>, Option<String>, Option<Offer>);

pub struct PendingPin {
    /// Per wait, even when the device retries with the same unique ID and certificate.
    pub request_id: uuid::Uuid,
    pub name: String,
    /// The requesting device's certificate: Moonlight's apps share one
    /// unique ID, so this tells another device apart.
    pub certificate: String,
    /// Where the request came from, shown with the name: the name is the device's to choose.
    pub address: std::net::IpAddr,
    pub created: Instant,
    pub sender: tokio::sync::oneshot::Sender<PinEntry>,
}

impl PendingPin {
    pub fn new(
        name: String,
        certificate: String,
        address: std::net::IpAddr,
        sender: tokio::sync::oneshot::Sender<PinEntry>,
    ) -> Self {
        Self {
            request_id: uuid::Uuid::new_v4(),
            name,
            certificate,
            address,
            created: Instant::now(),
            sender,
        }
    }

    pub fn waiting(&self) -> bool {
        self.created.elapsed() < Duration::from_secs(300) && !self.sender.is_closed()
    }
}

/// Where a pairing request came from, as the owner reads it: loopback is this PC, which for a
/// browser far away means a tunnel or proxy on it; an internet play tunnel's range is a device on
/// the internet, and the built-in Tailscale's range one on that network.
pub fn pairing_source(address: std::net::IpAddr) -> String {
    let address = address.to_canonical();
    if rubylight_traverse::peers::on_tailnet(address) {
        "a device on Tailscale".into()
    } else if rubylight_traverse::peers::tunnel_range(address) {
        "a device over the internet".into()
    } else if address.is_loopback() {
        "this PC (a tunnel or proxy)".into()
    } else {
        address.to_string()
    }
}

/// The longest part of a device's name a pairing notice shows.
const NOTICE_NAME_CHARS: usize = 40;

/// The tray notice for a pairing request, title and text. The address is the title, apart from
/// the name the device chose, which is cut short so it can neither push the address out of the
/// notice (Windows keeps 255 UTF-16 units) nor pass for it.
pub fn pairing_notice(name: &str, address: std::net::IpAddr) -> (String, String) {
    let text = if rubylight_traverse::peers::on_tailnet(address) {
        "wants to pair over Tailscale. Enter its PIN in the Rubylight console only if you expect it."
    } else if pairing_from_internet(address) {
        "wants to pair from the internet. Enter its PIN in the Rubylight console only if you expect it."
    } else {
        "wants to pair. Enter the PIN it shows in the Rubylight console."
    };
    (
        format!("Pairing request from {}", pairing_source(address)),
        format!("{} {text}", notice_name(name)),
    )
}

/// Whether a pairing request came from outside the local network: a PIN pairing there crosses
/// networks nobody vouches for, so the owner should be expecting it.
pub fn pairing_from_internet(address: std::net::IpAddr) -> bool {
    crate::network::reach(address) == crate::network::Reach::Wan
}

fn prompt_blocked(h: &crate::state::Shared) -> bool {
    let sessions = h.sessions.lock().unwrap_or_else(|e| e.into_inner());
    !sessions.pending.is_empty() || sessions.active.values().any(|session| !session.stopping())
}

/// Evaluate the host full-screen pairing PIN prompt guard and, when allowed, open the
/// couch-readable prompt for `request_id` (LAN-only, opt-in, never during active streams).
pub fn maybe_show_pairing_popup(
    h: &crate::state::Shared,
    device_id: &str,
    request_id: uuid::Uuid,
    device_name: &str,
    peer: std::net::SocketAddr,
) -> butterpollo_session::pairing_popup::PopupEligibility {
    let enabled = h
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .boolean("pairing_pin_popup", false);
    let from_internet = crate::network::peer_reach(peer) == crate::network::Reach::Wan;
    let active_stream = prompt_blocked(h);
    let eligibility = butterpollo_session::pairing_popup::should_show_popup(
        butterpollo_session::pairing_popup::PopupPolicyInput {
            enabled,
            from_internet,
            active_stream,
            interactive_session: enabled
                && !from_internet
                && !active_stream
                && butterpollo_win_io::pairing_popup::interactive_session(),
        },
    );
    if !eligibility.may_show() {
        if enabled && from_internet {
            tracing::info!(
                client = %device_name,
                %peer,
                "pairing PIN popup suppressed for internet request; confirm in the web console"
            );
        }
        return eligibility;
    }
    let host = h.clone();
    let id = device_id.to_owned();
    let shown_name = notice_name(device_name);
    let source = pairing_source(peer.ip());
    // A retry can replace this request while the desktop check runs. Register
    // the popup under the same lock as replacement so an old retry cannot
    // displace the current prompt. Both platforms run the UI on a worker.
    let pins = h.pins.lock().unwrap_or_else(|e| e.into_inner());
    if !pins
        .get(device_id)
        .is_some_and(|p| p.request_id == request_id && p.waiting())
    {
        return eligibility;
    }
    butterpollo_win_io::pairing_popup::show(
        request_id.to_string(),
        shown_name,
        source,
        butterpollo_session::pairing_popup::POPUP_TIMEOUT,
        move |outcome| {
            apply_popup_outcome(&host, &id, request_id, outcome);
        },
    );
    drop(pins);
    // Launch may have dismissed the previous popup before registration.
    if prompt_blocked(h) {
        dismiss_pairing_popup(Some(&request_id.to_string()));
    }
    eligibility
}

/// Apply the user's decision from the host full-screen pairing PIN prompt to `h.pins`.
pub fn apply_popup_outcome(
    h: &crate::state::Shared,
    device_id: &str,
    request_id: uuid::Uuid,
    outcome: butterpollo_session::pairing_popup::PopupOutcome,
) {
    use butterpollo_session::pairing_popup::PopupOutcome;
    let pin = match outcome {
        PopupOutcome::Approved(pin) => Some(pin),
        PopupOutcome::Denied => None,
        PopupOutcome::TimedOut | PopupOutcome::Cancelled => return,
    };
    if pin.is_some() && prompt_blocked(h) {
        tracing::info!("the PIN from the host prompt came too late: a stream runs or starts");
        return;
    }
    let pending = {
        let mut pins = h.pins.lock().unwrap_or_else(|e| e.into_inner());
        if !pins
            .get(device_id)
            .is_some_and(|p| p.request_id == request_id && p.waiting())
        {
            return;
        }
        pins.remove(device_id)
    };
    if let Some(p) = pending {
        if let Some(pin) = pin {
            if p.sender.send((pin, p.name, None, None, None)).is_ok() {
                tracing::info!("pairing PIN approved from host prompt");
            }
        } else {
            tracing::info!("pairing request denied from host prompt");
        }
    }
}

/// Dismiss the host pairing PIN prompt if open for `request_id` (or any request when `None`).
pub fn dismiss_pairing_popup(request_id: Option<&str>) {
    butterpollo_win_io::pairing_popup::dismiss(request_id);
}

fn notice_name(name: &str) -> String {
    let name = butterpollo_crypto::pairing::without_direction_controls(name);
    let mut shown: String = name.chars().take(NOTICE_NAME_CHARS).collect();
    if shown.len() < name.len() {
        shown.push('…');
    }
    shown
}

/// The tray notice when a device paired because another one approved it.
pub fn pairing_approved_notice(approver: &str, name: &str) -> (String, String) {
    (
        "Device paired".into(),
        format!(
            "{} approved {}. It can now stream from this PC.",
            notice_name(approver),
            notice_name(name)
        ),
    )
}

/// The tray notice when wrong PINs ended an address's requests on other devices.
pub fn pairing_ended_notice(address: std::net::IpAddr) -> (String, String) {
    (
        "Pairing ended".into(),
        format!(
            "Three wrong PINs from {}. Other devices can't approve it for now; the Rubylight console still can.",
            pairing_source(address)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otp_misses_are_counted_per_ipv6_64_prefix() {
        let mut misses = OtpMisses::default();
        let addr1: std::net::IpAddr = "2001:db8:abcd:0001::1".parse().unwrap();
        let addr2: std::net::IpAddr = "2001:db8:abcd:0001::2".parse().unwrap();
        let other_prefix: std::net::IpAddr = "2001:db8:abcd:0002::1".parse().unwrap();

        for _ in 0..OtpMisses::PER_PEER {
            assert!(misses.miss(addr1));
        }
        assert!(misses.refuses(addr1));
        assert!(
            misses.refuses(addr2),
            "sibling IID in same /64 must share refusal cap"
        );
        assert!(!misses.refuses(other_prefix));
    }

    /// The console opened again in a sent link's last minute shows a new code; the link used to
    /// stop working then instead of after its three minutes.
    #[test]
    fn a_new_qr_code_leaves_the_last_one_its_last_minute() {
        const REUSE_LEFT: Duration = Duration::from_secs(60);
        let offer = Offer {
            seconds: None,
            permission: 1,
            approve: false,
        };
        let code = |pin: &str| OneTimePin {
            pin: pin.into(),
            passphrase: "phrase".into(),
            device_name: String::new(),
            created: Instant::now(),
            misses: OtpMisses::default(),
            permission: None,
            offer,
        };
        let mut pins = OneTimePins::default();
        pins.show_qr(None, offer, REUSE_LEFT, || code("1111"));
        pins.qr.as_mut().unwrap().created -= Duration::from_secs(125);
        let shown = pins.show_qr(None, offer, REUSE_LEFT, || code("2222"));
        assert_eq!(shown.pin, "2222");
        // Shown again it is the new one, not the one about to end.
        let shown = pins.show_qr(None, offer, REUSE_LEFT, || code("3333"));
        assert_eq!(shown.pin, "2222");

        let auth = hex::encode(butterpollo_crypto::crypto::hash(b"1111saltphrase"));
        let peer = "192.168.1.9".parse().unwrap();
        let used = pins.take_matching(&auth, "salt", peer).unwrap();
        assert_eq!(used.unwrap().pin, "1111");
        assert!(pins.earlier.is_empty());
        assert_eq!(pins.qr.unwrap().pin, "2222");
    }

    #[test]
    fn host_pairing_popup_respects_opt_in_wan_guard_and_applies_outcomes() {
        use butterpollo_session::pairing_popup::{PopupEligibility, PopupOutcome};
        let f = crate::state::test_support::Fixture::new();
        let lan: std::net::SocketAddr = "192.168.1.42:51000".parse().unwrap();
        let wan: std::net::SocketAddr = "203.0.113.5:51000".parse().unwrap();

        // Off by default (opt-in).
        assert_eq!(
            maybe_show_pairing_popup(&f.host, "req-lan", uuid::Uuid::new_v4(), "TV", lan),
            PopupEligibility::Disabled
        );

        // Enabled: WAN peer is still strictly blocked.
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("pairing_pin_popup".into(), "true".into());
        assert_eq!(
            maybe_show_pairing_popup(&f.host, "req-wan", uuid::Uuid::new_v4(), "Remote", wan),
            PopupEligibility::BlockedWan
        );

        let request_id = uuid::Uuid::new_v4();
        // Approved outcome delivers PIN to pending oneshot channel.
        let (tx, rx) = tokio::sync::oneshot::channel();
        f.host.pins.lock().unwrap().insert(
            "req-approve".into(),
            PendingPin {
                request_id,
                name: "Shield TV".into(),
                certificate: "cert".into(),
                address: lan.ip(),
                created: Instant::now(),
                sender: tx,
            },
        );
        apply_popup_outcome(
            &f.host,
            "req-approve",
            request_id,
            PopupOutcome::Approved("7391".into()),
        );
        let (pin, name, perm, approver, _) = rx.blocking_recv().unwrap();
        assert_eq!(pin, "7391");
        assert_eq!(name, "Shield TV");
        assert_eq!(perm, None);
        assert_eq!(approver, None);

        // Denied outcome removes pending entry and closes the sender.
        let (tx2, rx2) = tokio::sync::oneshot::channel();
        f.host.pins.lock().unwrap().insert(
            "req-deny".into(),
            PendingPin {
                request_id,
                name: "Phone".into(),
                certificate: "cert".into(),
                address: lan.ip(),
                created: Instant::now(),
                sender: tx2,
            },
        );
        // Neither decision on an older popup can affect a new wait under the same device ID.
        let stale = uuid::Uuid::new_v4();
        for outcome in [PopupOutcome::Denied, PopupOutcome::Approved("9157".into())] {
            apply_popup_outcome(&f.host, "req-deny", stale, outcome);
            assert!(f.host.pins.lock().unwrap().contains_key("req-deny"));
        }
        apply_popup_outcome(&f.host, "req-deny", request_id, PopupOutcome::Denied);
        assert!(f.host.pins.lock().unwrap().get("req-deny").is_none());
        assert!(rx2.blocking_recv().is_err());
    }
}
