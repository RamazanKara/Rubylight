//! `/pair` and `/unpair`: who may start pairing, the requests waiting for a PIN typed in the
//! server's terminal, and the handshake steps that save a device.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/nvhttp/pairing.rs` and `network.rs` of
//! Rubylight, by RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{
    Host, Shared, admin, lock,
    tls::{self, Connection},
    xml::{self, Status},
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Extension,
    extract::{Query, State, rejection::QueryRejection},
    response::Response,
};
use butterpollo_crypto::{
    crypto,
    pairing::{Pairing, Pairings, validate_device_name},
};
use butterpollo_session::state::{Client, PLAY_DEVICE_PERMISSION};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    net::IpAddr,
    sync::PoisonError,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// How long a request waits for its PIN, and how long a started handshake may take.
const EXPIRY: Duration = Duration::from_secs(300);
/// A handshake this recent is still running; another device may not replace it.
const HANDSHAKE: Duration = Duration::from_secs(30);
/// Unfinished pairings one address may have at once.
pub(crate) const PER_PEER: usize = 2;
/// Requests that may wait for a PIN at once.
pub(crate) const WAITING: usize = 32;

type Args = HashMap<String, String>;
type Fields = Vec<(&'static str, String)>;

/// A PIN of four digits. It has no readable `Debug`, so it can't reach a log.
#[derive(Clone, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Pin(String);

impl Pin {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        (text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit())).then(|| Self(text.to_owned()))
    }
}

impl TryFrom<String> for Pin {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("not a PIN")
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin(hidden)")
    }
}

/// One request of `/pair`, checked as far as its own text allows.
pub(crate) enum Request {
    /// The device asks for the server's certificate, which starts pairing.
    Start(Start),
    Step(Step),
    /// The device asks over HTTPS whether it is paired now.
    Check,
}

pub(crate) struct Start {
    certificate: String,
    salt: Vec<u8>,
    name: String,
}

pub(crate) enum Step {
    Challenge(Vec<u8>),
    Response(Vec<u8>),
    Secret(Vec<u8>),
}

impl Request {
    pub(crate) fn parse(args: &Args) -> Result<Self> {
        match args.get("phrase").map(String::as_str) {
            Some("getservercert") => {
                let certificate = args
                    .get("clientcert")
                    .context("missing client certificate")?;
                ensure!(certificate.len() <= 32768, "certificate too large");
                let certificate = String::from_utf8(hex::decode(certificate)?)?;
                crypto::verify_pairing_certificate(&certificate)?;
                let salt = args.get("salt").context("missing salt")?;
                ensure!((32..=64).contains(&salt.len()), "invalid salt length");
                let name = args
                    .get("devicename")
                    .map_or("Moonlight Client", String::as_str);
                validate_device_name(name)?;
                Ok(Self::Start(Start {
                    certificate,
                    salt: hex::decode(salt)?,
                    name: name.to_owned(),
                }))
            }
            Some("pairchallenge") => Ok(Self::Check),
            _ => Step::parse(args).map(Self::Step),
        }
    }
}

impl Step {
    fn parse(args: &Args) -> Result<Self> {
        if let Some(challenge) = args.get("clientchallenge") {
            ensure!(challenge.len() == 32, "invalid challenge length");
            Ok(Self::Challenge(hex::decode(challenge)?))
        } else if let Some(response) = args.get("serverchallengeresp") {
            ensure!(response.len() == 64, "invalid challenge response length");
            Ok(Self::Response(hex::decode(response)?))
        } else if let Some(secret) = args.get("clientpairingsecret") {
            // A 16-byte secret and an RSA signature of 256 to 1024 bytes.
            ensure!(
                (544..=2080).contains(&secret.len()),
                "invalid pairing secret length"
            );
            Ok(Self::Secret(hex::decode(secret)?))
        } else {
            bail!("unknown pairing phase")
        }
    }
}

/// The key of a device's pairing. Moonlight apps share one ID, so the address is part of it;
/// hashing keeps what the client sent out of it.
fn pairing_key(args: &Args, peer: IpAddr) -> Result<String> {
    let id = args.get("uniqueid").context("missing uniqueid")?;
    ensure!(
        (1..=256).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid uniqueid"
    );
    Ok(format!(
        "{}_{}",
        hex::encode(crypto::hash(id.as_bytes())),
        hex::encode(crypto::hash(peer.to_string().as_bytes()))
    ))
}

fn is_tailscale_v4(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64)
}

/// Whether `peer` may start pairing: this PC, a private network, or a Tailscale address. The
/// Tailscale range is also what providers use for carrier NAT, so it counts only when it
/// reached this PC's own address in that range.
pub(crate) fn may_start_pairing(peer: IpAddr, local: IpAddr) -> bool {
    let (peer, local) = (peer.to_canonical(), local.to_canonical());
    if is_tailscale_v4(peer) {
        return is_tailscale_v4(local);
    }
    match peer {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

/// The pairing requests waiting for a PIN.
#[derive(Default)]
pub(crate) struct PinDesk {
    last: u64,
    waiting: Vec<Waiting>,
}

struct Waiting {
    /// What the owner types before the PIN, so it can't reach another device's request.
    number: u64,
    key: String,
    name: String,
    certificate: String,
    peer: IpAddr,
    created: Instant,
    /// Gone once the PIN was typed.
    answer: Option<oneshot::Sender<Pin>>,
}

impl PinDesk {
    /// Adds a request, after checking that it neither replaces another device's nor goes over
    /// a limit. It replaces this device's own unfinished pairing: Moonlight gives up after a
    /// wrong PIN without telling the server.
    pub(crate) fn add(
        &mut self,
        pairings: &mut Pairings,
        key: &str,
        name: &str,
        certificate: &str,
        peer: IpAddr,
    ) -> Result<(u64, oneshot::Receiver<Pin>)> {
        pairings.expire();
        self.waiting
            .retain(|waiting| waiting.created.elapsed() < EXPIRY);
        let other_waits = self
            .waiting
            .iter()
            .any(|waiting| waiting.key == key && waiting.certificate != certificate);
        let other_runs = pairings.sessions.get(key).is_some_and(|session| {
            session.certificate != certificate && session.created.elapsed() < HANDSHAKE
        });
        ensure!(
            !other_waits && !other_runs,
            "another device is pairing from this address"
        );
        pairings.sessions.remove(key);
        self.waiting.retain(|waiting| waiting.key != key);

        let group = tls::peer_group(peer);
        let same_peer = |other: IpAddr| tls::peer_group(other) == group;
        let waiting = self.waiting.iter().filter(|w| same_peer(w.peer)).count();
        let running = pairings
            .sessions
            .values()
            .filter(|session| session.peer.is_some_and(same_peer))
            .count();
        ensure!(
            waiting + running < PER_PEER && self.waiting.len() < WAITING,
            "too many pairing requests"
        );
        self.last = self
            .last
            .checked_add(1)
            .context("too many pairing requests")?;
        let (answer, answered) = oneshot::channel();
        self.waiting.push(Waiting {
            number: self.last,
            key: key.to_owned(),
            name: name.to_owned(),
            certificate: certificate.to_owned(),
            peer,
            created: Instant::now(),
            answer: Some(answer),
        });
        Ok((self.last, answered))
    }

    /// Gives `pin` to the request `number`. False when no such request waits for one.
    pub(crate) fn answer(&mut self, number: u64, pin: Pin) -> bool {
        self.waiting
            .iter_mut()
            .find(|waiting| waiting.number == number && waiting.created.elapsed() < EXPIRY)
            .and_then(|waiting| waiting.answer.take())
            .is_some_and(|answer| answer.send(pin).is_ok())
    }

    /// The requests that still need a PIN.
    pub(crate) fn waiting(&self) -> Vec<admin::Waiting> {
        self.waiting
            .iter()
            .filter(|waiting| waiting.answer.is_some() && waiting.created.elapsed() < EXPIRY)
            .map(|waiting| admin::Waiting {
                number: waiting.number,
                name: waiting.name.clone(),
                address: waiting.peer,
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn numbers(&self) -> Vec<u64> {
        self.waiting
            .iter()
            .filter(|waiting| waiting.answer.is_some())
            .map(|waiting| waiting.number)
            .collect()
    }
}

/// Takes a request off the desk when its connection ends, however it ends.
struct PinGuard {
    host: Shared,
    number: u64,
}

impl Drop for PinGuard {
    fn drop(&mut self) {
        lock(&self.host.pins)
            .waiting
            .retain(|waiting| waiting.number != self.number);
    }
}

pub(crate) async fn pair(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
    args: Result<Query<Args>, QueryRejection>,
) -> Response {
    let result = match args {
        Ok(Query(args)) => pair_inner(host, &connection, args).await,
        Err(error) => Err(error.into()),
    };
    match result {
        Ok(fields) => {
            let fields: Vec<_> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
            xml::reply(Status::Ok, "OK", &fields)
        }
        Err(error) => {
            tracing::info!(peer = %connection.peer.ip(), "pairing refused: {error}");
            xml::reply(Status::BadRequest, &error.to_string(), &[("paired", "0")])
        }
    }
}

async fn pair_inner(host: Shared, connection: &Connection, args: Args) -> Result<Fields> {
    let peer = connection.peer.ip().to_canonical();
    let key = pairing_key(&args, peer)?;
    // Reading a certificate checks its signature, so it stays off the network threads.
    match tokio::task::spawn_blocking(move || Request::parse(&args)).await?? {
        Request::Start(start) => {
            ensure!(
                may_start_pairing(peer, connection.local.ip()),
                "pairing is only available from the local network"
            );
            wait_for_pin(host, key, peer, start).await
        }
        Request::Step(step) => {
            tokio::task::spawn_blocking(move || advance(&host, &key, peer, &step)).await?
        }
        Request::Check => Ok(vec![(
            "paired",
            u8::from(host.device(connection).is_some()).to_string(),
        )]),
    }
}

async fn wait_for_pin(host: Shared, key: String, peer: IpAddr, start: Start) -> Result<Fields> {
    let (number, answered) = {
        let mut pins = lock(&host.pins);
        let mut pairings = lock(&host.pairings);
        pins.add(&mut pairings, &key, &start.name, &start.certificate, peer)?
    };
    // Held until the session exists, so no other device can slip in between.
    let _guard = PinGuard {
        host: host.clone(),
        number,
    };
    println!(
        "Request {number}: \"{}\" at {peer} wants to pair. Type {number}, a space and its PIN.",
        start.name
    );
    let pin = match tokio::time::timeout(EXPIRY, answered).await {
        Ok(Ok(pin)) => pin,
        Ok(Err(_)) => bail!("a newer request from this device replaced this one"),
        Err(_) => bail!("no PIN was typed in time"),
    };
    let mut session = Pairing::new(key, start.name, start.certificate, &start.salt, &pin.0)?;
    session.peer = Some(peer);
    lock(&host.pairings).insert(session)?;
    Ok(vec![
        ("paired", "1".to_owned()),
        ("plaincert", hex::encode(&host.identity.certificate)),
    ])
}

/// Takes a running handshake one step further. The last step saves the device; any failure
/// ends the handshake, so each typed PIN allows one guess.
fn advance(host: &Host, key: &str, peer: IpAddr, step: &Step) -> Result<Fields> {
    let mut pairings = lock(&host.pairings);
    pairings.expire();
    let session = pairings
        .sessions
        .get_mut(key)
        .context("no pairing is running")?;
    ensure!(
        session.peer == Some(peer),
        "this pairing was started from another address"
    );
    let result = match step {
        Step::Challenge(challenge) => session
            .client_challenge(&host.identity, challenge)
            .map(|reply| vec![("challengeresponse", hex::encode(reply))]),
        Step::Response(response) => session
            .server_response(&host.identity, response)
            .map(|reply| vec![("pairingsecret", hex::encode(reply))]),
        Step::Secret(secret) => session
            .finish(secret)
            .and_then(|()| save_device(host, session))
            .map(|()| Vec::new()),
    };
    if result.is_err() || matches!(step, Step::Secret(_)) {
        pairings.sessions.remove(key);
    }
    result.map(|mut fields| {
        fields.insert(0, ("paired", "1".to_owned()));
        fields
    })
}

fn save_device(host: &Host, session: &Pairing) -> Result<()> {
    host.paired
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .add(
            &host.paired_path,
            Client {
                name: session.name.clone(),
                cert: session.certificate.clone(),
                uuid: uuid::Uuid::new_v4().to_string(),
                perm: PLAY_DEVICE_PERMISSION,
                enabled: true,
                extra: BTreeMap::new(),
            },
        )
        .map_err(|error| {
            tracing::error!("could not save a paired device: {error:#}");
            anyhow::anyhow!("the server could not save this device")
        })?;
    println!("\"{}\" is paired.", session.name);
    Ok(())
}

/// Removes the device that asks, known by its certificate. Nobody can unpair another device.
pub(crate) async fn unpair(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let Some(device) = host.device(&connection) else {
        return xml::reply(Status::Ok, "OK", &[("unpaired", "0")]);
    };
    let removed = tokio::task::spawn_blocking(move || {
        host.paired
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&host.paired_path, &device.uuid)
            .map(|()| println!("\"{}\" unpaired itself.", device.name))
    })
    .await;
    match removed {
        Ok(Ok(())) => xml::reply(Status::Ok, "OK", &[("unpaired", "1")]),
        Ok(Err(error)) => {
            tracing::error!("could not save the paired devices: {error:#}");
            xml::reply(
                Status::Internal,
                "The server could not unpair this device",
                &[],
            )
        }
        Err(error) => {
            tracing::error!("unpairing stopped: {error}");
            xml::reply(
                Status::Internal,
                "The server could not unpair this device",
                &[],
            )
        }
    }
}

#[cfg(test)]
mod properties {
    use super::{Args, Pin, Request, may_start_pairing, pairing_key};
    use proptest::prelude::*;
    use std::net::IpAddr;

    fn args(fields: Vec<(String, String)>) -> Args {
        fields.into_iter().collect()
    }

    proptest! {
        /// A PIN is exactly four ASCII digits, whatever text arrives.
        #[test]
        fn pin_is_four_digits(text in "\\PC{0,8}") {
            let expected = text.len() == 4 && text.chars().all(|c| c.is_ascii_digit());
            prop_assert_eq!(Pin::parse(&text).is_some(), expected);
        }

        /// Parsing the query of `/pair` never panics, and a parsed step carries the exact
        /// decoded sizes its phase allows.
        #[test]
        fn request_parse_never_panics(
            fields in proptest::collection::vec(
                (
                    prop::sample::select(vec![
                        "phrase", "clientcert", "salt", "devicename", "clientchallenge",
                        "serverchallengeresp", "clientpairingsecret", "uniqueid",
                    ]).prop_map(str::to_owned),
                    "\\PC{0,700}",
                ),
                0..6,
            )
        ) {
            if let Ok(Request::Step(step)) = Request::parse(&args(fields)) {
                use super::Step;
                match step {
                    Step::Challenge(bytes) => prop_assert_eq!(bytes.len(), 16),
                    Step::Response(bytes) => prop_assert_eq!(bytes.len(), 32),
                    Step::Secret(bytes) => prop_assert!((272..=1040).contains(&bytes.len())),
                }
            }
        }

        /// The pairing key is a fixed-shape hash whatever ID the client sends, and refuses
        /// IDs outside the accepted alphabet.
        #[test]
        fn pairing_key_shape(id in "\\PC{0,300}", octets in any::<[u8; 4]>()) {
            let peer = IpAddr::from(octets);
            let key = pairing_key(&args(vec![("uniqueid".to_owned(), id.clone())]), peer);
            let valid = (1..=256).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            match key {
                Ok(key) => {
                    prop_assert!(valid);
                    prop_assert_eq!(key.len(), 64 + 1 + 64);
                }
                Err(_) => prop_assert!(!valid),
            }
        }

        /// The address policy never panics, and an address outside every private range
        /// never starts pairing.
        #[test]
        fn public_v4_never_pairs(peer in any::<[u8; 4]>(), local in any::<[u8; 16]>()) {
            let (peer, local) = (IpAddr::from(peer), IpAddr::from(local));
            let allowed = may_start_pairing(peer, local);
            if let IpAddr::V4(v4) = peer
                && !(v4.is_loopback() || v4.is_private() || v4.is_link_local())
                && !(v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64)
            {
                prop_assert!(!allowed);
            }
        }
    }
}
