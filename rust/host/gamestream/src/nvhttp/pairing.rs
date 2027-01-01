//! `/pair` and `/unpair`: Moonlight's pairing handshake, one device at a time.

use super::*;
pub use butterpollo_stream::pairing::pairing_id;
use butterpollo_stream::pairing::{
    ANOTHER_DEVICE_PAIRING_MSG, PAIRING_CANCELLED, PAIRING_OFF, PAIRING_TIMED_OUT, PinGuard,
    another_device_pairing, complete_invite_pairing, same_peer,
};

/// Whether a legacy `/pair` initiation may start from `peer` on `local`:
/// from this PC or the local network ([`butterpollo_stream::network::peer_at_home`]), or from a device of
/// the built-in Tailscale.
/// The legacy handshake derives its PIN key from the salt it sends in the clear,
/// so a passive observer who captures a pairing started from the internet can
/// recover the 4-digit PIN offline and finish it; a LAN-only start keeps that
/// oracle off the internet. SPAKE2 (`/access/v1/pake/*`) is untouched, and a
/// stock LAN pairing is unaffected.
///
/// Tailscale encrypts what a tailnet device sends, so nobody on the way sees the salt, as with
/// the Tailscale app on this PC. Only `tsnet/pairing.go` connects from 127.78.x.y, after the
/// tailnet named the device: an address of its own each, by which wrong PINs are counted. No
/// other machine can send from a loopback address. A tunnel of Play over the internet comes from
/// 127.77.x.y or the host's own address and stays refused.
pub(super) fn pairing_initiation_allowed(
    peer: std::net::SocketAddr,
    local: std::net::SocketAddr,
) -> bool {
    butterpollo_stream::network::peer_at_home(peer, local)
        || rubylight_traverse::peers::on_tailnet(peer.ip())
}

pub(super) async fn pair(
    State(state): State<GamestreamState>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    if args.get("phrase").is_some_and(|s| s == "pairchallenge") {
        let paired = authenticated(&state.host, &connection, 0).is_ok();
        return xml(
            200,
            &[("paired", if paired { "1" } else { "0" }.into())],
            None,
        );
    }
    let proven = connection.certificate.as_deref().filter(|_| connection.tls);
    match do_pair_peer(state, &args, connection.peer, connection.local, proven).await {
        Ok(fields) => xml(
            200,
            &fields
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect::<Vec<_>>(),
            None,
        ),
        // Stock Moonlight and Nightjar detect ALREADY_IN_PROGRESS on HTTP 200 with
        // `<paired>1</paired>` and no `<plaincert>`.
        Err(e) if e.to_string() == ANOTHER_DEVICE_PAIRING_MSG => {
            xml(200, &[("paired", "1".into())], None)
        }
        Err(e) => xml(400, &[("paired", "0".into())], Some(e.to_string())),
    }
}
#[cfg(any(test, feature = "test-support"))]
pub async fn do_pair(
    state: GamestreamState,
    args: &Args,
    peer: std::net::IpAddr,
) -> Result<Vec<(String, String)>> {
    // Test support has no connection to take a local address from: the peer is
    // taken to have arrived on one of this PC's addresses of its own kind, so
    // the CGNAT-neighbour check is judged at the HTTP route, which passes the
    // real `connection.local`.
    let peer_addr = std::net::SocketAddr::new(peer, 0);
    do_pair_peer(state, args, peer_addr, peer_addr, None).await
}

/// `proven` is the certificate whose key the peer holds, known over TLS only.
async fn do_pair_peer(
    GamestreamState {
        host: h, pairings, ..
    }: GamestreamState,
    args: &Args,
    peer_addr: std::net::SocketAddr,
    local_addr: std::net::SocketAddr,
    proven: Option<&[u8]>,
) -> Result<Vec<(String, String)>> {
    let peer = peer_addr.ip().to_canonical();
    let id = args.get("uniqueid").context("missing uniqueid")?.clone();
    if id.is_empty()
        || id.len() > 256
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("invalid uniqueid");
    }
    // Moonlight shares wire IDs across devices; one LAN peer must not reserve
    // that ID for every other device waiting to pair.
    let id = pairing_id(&id, peer);
    if !h.config.read().unwrap().boolean("enable_pairing", true) {
        bail!(PAIRING_OFF);
    }
    if args.get("phrase").is_some_and(|s| s == "getservercert") {
        // The check keeps strangers from a 4-digit PIN. An invite's has 128 bits, and its friend is
        // elsewhere: a Nightjar older than SPAKE2 pairing opens its link here.
        let salt_text = args.get("salt").map_or("", String::as_str);
        let invite = args
            .get("otpauth")
            .and_then(|auth| butterpollo_stream::invites::matching(&h, auth, salt_text));
        if invite.is_none() && !pairing_initiation_allowed(peer_addr, local_addr) {
            bail!(
                "This PC pairs new devices only on its own network. Connect this device to the same network, then pair again."
            );
        }
        if let Some(reason) = proven.and_then(|der| pairing_refusal(&h.paired.read().unwrap(), der))
        {
            bail!(reason);
        }
        let text = args
            .get("clientcert")
            .context("missing client certificate")?;
        if text.len() > 32768 {
            bail!("certificate too large");
        }
        let certificate = String::from_utf8(hex::decode(text)?)?;
        crypto::verify_pairing_certificate(&certificate)?;
        if pairing_refusal(
            &h.paired.read().unwrap(),
            &crypto::certificate_der(&certificate)?,
        )
        .is_some()
        {
            bail!(CLIENT_MAY_BE_DISABLED);
        }
        let salt = hex::decode(args.get("salt").context("missing salt")?)?;
        if salt.len() < 16 || salt.len() > 32 {
            bail!("invalid salt length");
        }
        let name = args
            .get("devicename")
            .cloned()
            .unwrap_or("Moonlight Client".into());
        butterpollo_crypto::pairing::validate_device_name(&name)?;
        // Another device's request still waiting for its PIN, or in the
        // seconds of its handshake, is not replaced: the PIN typed for it
        // would reach this device instead.
        let waiting = h
            .pins
            .lock()
            .unwrap()
            .get(&id)
            .map(|p| (p.certificate.clone(), p.waiting()));
        let handshaking = pairings.lock().unwrap().sessions.get(&id).map(|p| {
            (
                p.certificate.clone(),
                p.created.elapsed() < Duration::from_secs(30),
            )
        });
        if another_device_pairing(
            waiting.as_ref().map(|(c, a)| (c.as_str(), *a)),
            &certificate,
        ) || another_device_pairing(
            handshaking.as_ref().map(|(c, a)| (c.as_str(), *a)),
            &certificate,
        ) {
            bail!("{ANOTHER_DEVICE_PAIRING_MSG}");
        }
        // A new certificate request replaces this device's unfinished
        // pairing, as in the previous host. Moonlight abandons a pairing after
        // a wrong PIN without telling the host, and its apps share one unique
        // ID, so the stale session refused every later attempt until restart.
        pairings.lock().unwrap().sessions.remove(&id);
        butterpollo_stream::pairing_approvals::failed(&h, &id);
        if pairings
            .lock()
            .unwrap()
            .sessions
            .values()
            .filter(|p| {
                p.peer.is_some_and(|theirs| same_peer(theirs, peer))
                    && p.created.elapsed() < Duration::from_secs(300)
            })
            .count()
            >= 2
        {
            bail!("pairing request limit reached for this address");
        }
        if let Some(auth) = args.get("otpauth") {
            // An invite's PIN (`butterpollo_stream::invites`): 128 bits derived from the link's secret. It
            // is spent only when the pairing completes, so a dropped handshake can try again.
            if let Some((invite, pin)) = invite {
                tracing::info!(client=%name, invite, %peer, "Pairing from an invite");
                let mut pair = Pairing::for_invite(id, name, certificate, &salt, &pin, invite)?;
                pair.peer = Some(peer);
                pairings.lock().unwrap().insert(pair)?;
                return Ok(vec![
                    ("paired".into(), "1".into()),
                    (
                        "plaincert".into(),
                        hex::encode(h.identity.certificate.as_bytes()),
                    ),
                ]);
            }
            // One-time PIN pairing (Artemis). A wrong hash still gets an
            // ordinary answer, with a random PIN that fails the next step.
            // The QR code's PIN and the one typed in Artemis are tried both.
            let matched = h.otp.lock().unwrap().take_matching(auth, salt_text, peer)?;
            let (pin, name, permission, offer) = if let Some(otp) = matched {
                tracing::info!(client=%name, "Pairing with a one-time PIN");
                let name = if otp.device_name.is_empty() {
                    name
                } else {
                    otp.device_name
                };
                (otp.pin, name, otp.permission, Some(otp.offer))
            } else {
                tracing::warn!(client=%name, "One-time PIN pairing failed");
                (
                    format!(
                        "{:04}",
                        rand::Rng::gen_range(&mut rand::thread_rng(), 0..10_000u16)
                    ),
                    name,
                    None,
                    None,
                )
            };
            let mut pair = Pairing::new(id, name, certificate, &salt, &pin)?;
            pair.peer = Some(peer);
            pair.permission = permission;
            pair.offer = offer;
            pairings.lock().unwrap().insert(pair)?;
            return Ok(vec![
                ("paired".into(), "1".into()),
                (
                    "plaincert".into(),
                    hex::encode(h.identity.certificate.as_bytes()),
                ),
            ]);
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let guard = PinGuard::install(
            &h,
            &id,
            PendingPin::new(name.clone(), certificate.clone(), peer, sender),
        )?;
        tracing::info!(client=%name,%peer,"Pairing PIN required in the web interface");
        guard.notify(&name, peer_addr);
        let response = tokio::time::timeout(Duration::from_secs(300), receiver).await;
        drop(guard);
        let (pin, name, permission, approver, offer) = response
            .context(PAIRING_TIMED_OUT)?
            .context(PAIRING_CANCELLED)?;
        let mut pair = Pairing::new(id, name, certificate, &salt, &pin)?;
        pair.peer = Some(peer);
        pair.permission = permission;
        pair.offer = offer;
        pair.approver = approver;
        pairings.lock().unwrap().insert(pair)?;
        return Ok(vec![
            ("paired".into(), "1".into()),
            (
                "plaincert".into(),
                hex::encode(h.identity.certificate.as_bytes()),
            ),
        ]);
    }
    if args.get("phrase").is_some_and(|s| s == "pairchallenge") {
        return Ok(vec![("paired".into(), "1".into())]);
    }
    // A malformed step is refused before the pairing is touched: from any
    // other device it must not end someone else's pairing.
    enum Step {
        Challenge(Vec<u8>),
        Response(Vec<u8>),
        Secret(Vec<u8>),
    }
    let step = if let Some(v) = args.get("clientchallenge") {
        if v.len() != 32 {
            bail!("invalid challenge length");
        }
        Step::Challenge(hex::decode(v)?)
    } else if let Some(v) = args.get("serverchallengeresp") {
        if v.len() != 64 {
            bail!("invalid challenge response length");
        }
        Step::Response(hex::decode(v)?)
    } else if let Some(v) = args.get("clientpairingsecret") {
        // 16-byte client secret + RSA-2048..8192 PKCS#1 signature (256..=1024 bytes).
        if !(544..=2080).contains(&v.len()) || !v.len().is_multiple_of(2) {
            bail!("invalid pairing secret length");
        }
        Step::Secret(hex::decode(v)?)
    } else {
        bail!("unknown pairing phase")
    };
    let result = tokio::task::spawn_blocking(move || -> Result<Vec<(String, String)>> {
        let mut pairings = pairings.lock().unwrap();
        pairings.expire();
        let p = pairings
            .sessions
            .get_mut(&id)
            .context("no pending pairing")?;
        if p.peer.is_some_and(|started| started != peer) {
            bail!("this pairing was started from another address");
        }
        let result = (|| -> Result<Vec<(String, String)>> {
            match &step {
                Step::Challenge(challenge) => {
                    let response = p.client_challenge(&h.identity, challenge)?;
                    Ok(vec![
                        ("paired".into(), "1".into()),
                        ("challengeresponse".into(), hex::encode(response)),
                    ])
                }
                Step::Response(response) => {
                    let response = p.server_response(&h.identity, response)?;
                    Ok(vec![
                        ("paired".into(), "1".into()),
                        ("pairingsecret".into(), hex::encode(response)),
                    ])
                }
                Step::Secret(secret) if p.invite.is_some() => {
                    p.finish(secret)?;
                    finish_invite(&h, p, peer)
                }
                Step::Secret(secret) => {
                    p.finish(secret)?;
                    let mut state = h.paired.write().unwrap();
                    if let Some(reason) = pairing_refusal(&state, &crypto::certificate_der(&p.certificate)?) {
                        bail!(reason);
                    }
                    let (perm, extra) = state.paired_device_rights(p.permission, p.offer);
                    let butterpollo_stream::pairing_approvals::Granted {
                        perm,
                        extra,
                        approver,
                    } = butterpollo_stream::pairing_approvals::capped(
                        &state,
                        p.approver.as_deref(),
                        perm,
                        extra,
                    )?;
                    let uuid = uuid::Uuid::new_v4().to_string();
                    state
                        .add(
                            &h.paired_path,
                            Client {
                                name: p.name.clone(),
                                cert: p.certificate.clone(),
                                uuid: uuid.clone(),
                                perm,
                                enabled: true,
                                extra,
                            },
                        )
                        .map_err(|error| error.context(butterpollo_stream::pairing_approvals::NotSaved))?;
                    drop(state);
                    butterpollo_stream::access::changed(&h);
                    tracing::info!(client=%p.name,"Client paired and saved");
                    let mut paired = serde_json::json!({"device": butterpollo_stream::webhooks::device(&uuid, &p.name), "transport": "moonlight"});
                    if let Some(approver) = &approver {
                        butterpollo_stream::pairing_approvals::paired(&h, &id, approver, &p.name, peer);
                        paired["approved_by"] =
                            butterpollo_stream::webhooks::device(&approver.uuid, &approver.name);
                    } else {
                        butterpollo_stream::pairing_approvals::paired_by_owner(&h, peer);
                    }
                    h.webhook("pairing.paired", paired);
                    Ok(vec![("paired".into(), "1".into())])
                }
            }
        })();
        if result.is_err() || matches!(step, Step::Secret(_)) {
            pairings.sessions.remove(&id);
        }
        if let Err(error) = &result {
            if let Some(revoked) = error.downcast_ref::<butterpollo_stream::pairing_approvals::ApproverRevoked>()
            {
                butterpollo_stream::pairing_approvals::approver_revoked(&h, &id, revoked.missing);
            } else if error.is::<butterpollo_stream::pairing_approvals::NotSaved>() {
                butterpollo_stream::pairing_approvals::not_saved(&h, &id);
            } else {
                // Any other step that fails still counts, malformed ones too: the PIN can
                // be worked out from an earlier reply, so a device must not choose to fail
                // in a way that costs it nothing.
                butterpollo_stream::pairing_approvals::failed(&h, &id);
            }
        }
        result
    })
    .await
    .context("pairing step stopped")?;
    if let Err(error) = &result
        && error.is::<butterpollo_stream::pairing_approvals::NotSaved>()
    {
        // Log on the async task (outside `spawn_blocking`) so both production and
        // task-scoped test log subscribers record the underlying save error while
        // Moonlight hears only the generic `NotSaved` wording.
        tracing::error!(error = %format!("{error:#}"), "a Moonlight device could not be saved");
    }
    result
}

/// The end of a pairing that answered an invite: the invite is spent, and the device is paired as
/// an invited guest (`butterpollo_session::invites`), never with a first device's rights. A device
/// already paired on its own keeps its rights.
fn finish_invite(
    h: &Shared,
    p: &butterpollo_crypto::pairing::Pairing,
    peer: std::net::IpAddr,
) -> Result<Vec<(String, String)>> {
    let invite = p.invite.context("not an invite's pairing")?;
    complete_invite_pairing(h, invite, &p.name, &p.certificate, peer)?;
    Ok(vec![("paired".into(), "1".into())])
}

pub(super) async fn unpair(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    // Only a paired client's own certificate can unpair it; anything else is
    // answered like Vibepollo, with nothing removed. That goes for an approval
    // in flight too: Moonlight sends this after a wrong PIN, but without a
    // certificate, so it proves nothing about who is asking.
    let Ok(client) = authenticated(&h, &connection, 0) else {
        return xml(200, &[("unpaired", "0".into())], None);
    };
    // From either of its screens, the device goes, with both screens' streams.
    let device = butterpollo_session::state::device_uuid(&client.uuid).to_owned();
    let outcome = tokio::task::spawn_blocking(move || {
        h.unpair_with_network_history(Some(&device))?;
        end_device(&h, &device);
        h.notify_webrtc_clients_changed();
        release_device(&h, &device);
        Ok::<_, anyhow::Error>(())
    })
    .await;
    match outcome {
        Ok(Ok(())) => xml(200, &[("unpaired", "1".into())], None),
        Ok(Err(e)) => xml(500, &[("unpaired", "0".into())], Some(e.to_string())),
        Err(e) => xml(500, &[("unpaired", "0".into())], Some(e.to_string())),
    }
}

#[cfg(test)]
mod notice_tests {
    use super::*;
    use butterpollo_stream::device_access::CLIENT_DISABLED;

    #[tokio::test]
    async fn a_switched_off_device_is_refused_before_anyone_is_asked_for_a_pin() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let device = crypto::Identity::generate().unwrap();
        let client = Client {
            name: "TV".into(),
            cert: device.certificate.clone(),
            uuid: "tv".into(),
            perm: u32::MAX,
            enabled: false,
            extra: Default::default(),
        };
        f.host
            .paired
            .write()
            .unwrap()
            .add(&f.host.paired_path, client)
            .unwrap();
        let args: Args = [
            ("uniqueid", "0123456789ABCDEF".to_owned()),
            ("phrase", "getservercert".to_owned()),
            ("salt", "00".repeat(16)),
            ("clientcert", hex::encode(&device.certificate)),
        ]
        .map(|(key, value)| (key.to_owned(), value))
        .into();
        let peer: std::net::SocketAddr = "192.168.1.20:5000".parse().unwrap();
        let ask = |args: Args, proven: Option<Vec<u8>>| {
            let h = GamestreamState::new(f.host.clone());
            async move {
                // An answer, not a wait for the PIN.
                tokio::time::timeout(
                    Duration::from_secs(20),
                    do_pair_peer(h, &args, peer, peer, proven.as_deref()),
                )
                .await
                .expect("the PC asked for a PIN")
                .unwrap_err()
                .to_string()
            }
        };
        // Plain HTTP: anyone can name a certificate, so the answer doesn't say it is known.
        let named = ask(args.clone(), None).await;
        assert_eq!(named, CLIENT_MAY_BE_DISABLED);
        // Another device naming it over TLS learns no more, and is not refused as this one.
        let other = crypto::Identity::generate().unwrap().der;
        assert_eq!(ask(args.clone(), Some(other)).await, named);
        // The device itself does, also when it only asks why, without a certificate to pair.
        let own = Some(device.der.clone());
        assert_eq!(ask(args.clone(), own.clone()).await, CLIENT_DISABLED);
        let mut why = args.clone();
        why.remove("clientcert");
        assert_eq!(ask(why, own.clone()).await, CLIENT_DISABLED);
        assert!(f.host.pins.lock().unwrap().is_empty());
        {
            let mut roster = f.host.paired.write().unwrap();
            roster.clients[0].enabled = true;
            roster.clients[0].extra.insert(
                butterpollo_session::state::access::WINDOW.into(),
                serde_json::Value::Null,
            );
        }
        assert_eq!(ask(args.clone(), None).await, named);
        assert_eq!(ask(args.clone(), own.clone()).await, CLIENT_ACCESS_ENDED);
        // With pairing off, that comes first, on both paths.
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("enable_pairing".into(), "false".into());
        assert_eq!(ask(args.clone(), None).await, PAIRING_OFF);
        assert_eq!(ask(args, own).await, PAIRING_OFF);
    }

    /// Moonlight's apps share one unique ID. Devices of the built-in Tailscale are told apart by
    /// the address each has here, and so are their wrong PINs.
    #[tokio::test]
    async fn moonlight_pairs_over_the_built_in_tailscale_and_each_device_counts_alone() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let peers = ["127.78.4.5:5000", "127.78.4.6:5000"]
            .map(|peer| peer.parse::<std::net::SocketAddr>().unwrap());
        let ask = |peer: std::net::SocketAddr| {
            let h = GamestreamState::new(f.host.clone());
            let device = crypto::Identity::generate().unwrap();
            let args: Args = [
                ("uniqueid", "0123456789ABCDEF".to_owned()),
                ("phrase", "getservercert".to_owned()),
                ("salt", "00".repeat(16)),
                ("clientcert", hex::encode(&device.certificate)),
            ]
            .map(|(key, value)| (key.to_owned(), value))
            .into();
            let local = "127.0.0.1:47989".parse().unwrap();
            async move { do_pair_peer(h, &args, peer, local, None).await }
        };
        let waiting = peers.map(|peer| tokio::spawn(ask(peer)));
        let started = Instant::now();
        while f.host.pins.lock().unwrap().len() < 2 {
            assert!(started.elapsed() < Duration::from_secs(20), "no PIN asked");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The same PC reached through Play over the internet asks nobody for a PIN.
        let tunnelled = ask("127.77.4.5:5000".parse().unwrap()).await;
        assert!(
            tunnelled
                .unwrap_err()
                .to_string()
                .contains("only on its own network")
        );
        assert_eq!(f.host.pins.lock().unwrap().len(), 2);
        // The PIN typed for one device goes to that one.
        let id = pairing_id("0123456789ABCDEF", peers[1].ip());
        let pending = f.host.pins.lock().unwrap().remove(&id).unwrap();
        assert_eq!(pending.address, peers[1].ip());
        let entry = ("1234".into(), "TV".into(), None, None, None);
        assert!(pending.sender.send(entry).is_ok());
        let [first, second] = waiting;
        assert!(second.await.unwrap().is_ok());
        assert!(!first.is_finished());
        first.abort();

        let mut codes = butterpollo_stream::state::OtpMisses::default();
        let mut approvals = butterpollo_stream::pairing_approvals::approvals(&f.host);
        for _ in 0..butterpollo_stream::state::OtpMisses::PER_PEER {
            codes.miss(peers[0].ip());
            approvals.strike_at(peers[0].ip());
        }
        assert!(codes.refuses(peers[0].ip()) && !codes.refuses(peers[1].ip()));
        assert!(approvals.ended(peers[0].ip()) && !approvals.ended(peers[1].ip()));
    }

    #[test]
    fn legacy_pairing_initiation_is_local_network_only() {
        use std::net::SocketAddr;
        let addr = |text: &str| text.parse::<SocketAddr>().unwrap();
        // This PC, a LAN address, carrier-grade NAT (Tailscale) reaching this
        // PC's own shared-space address, and a unique-local IPv6 address may
        // start a legacy pairing, as a stock LAN client does.
        for (peer, local) in [
            ("127.0.0.1:47984", "127.0.0.1:47984"),
            ("192.168.1.20:5000", "192.168.1.69:47984"),
            ("10.0.0.2:9", "10.0.0.1:47984"),
            ("100.64.1.2:9", "100.64.1.1:47984"),
            ("[::1]:9", "[::1]:47984"),
            ("[fd00:1:2:3::1]:9", "[fd00::1]:47984"),
            // A device of the built-in Tailscale, also on a host that listens on one address.
            ("127.78.4.5:9", "127.0.0.1:47989"),
            ("127.78.4.5:9", "192.168.1.69:47989"),
        ] {
            assert!(
                pairing_initiation_allowed(addr(peer), addr(local)),
                "{peer} on {local}"
            );
        }
        // An internet peer may not: it would get the offline PIN oracle.
        for (peer, local) in [
            ("8.8.8.8:5000", "192.168.1.69:47984"),
            ("203.0.113.9:47984", "192.168.1.69:47984"),
            // A CGNAT neighbour is in the same 100.64/10 space by address, but
            // arriving on this PC's LAN address puts it on the internet side
            // of the NAT, not on the local network: refused like `/play`.
            ("100.64.1.2:9", "192.168.1.69:47984"),
            ("100.64.1.2:9", "127.0.0.1:47984"),
            // A tunnel of Play over the internet.
            ("127.77.4.5:9", "127.0.0.1:47989"),
            // Addresses that only read like it.
            ("78.127.4.5:9", "192.168.1.69:47989"),
            ("[::127.78.4.5]:9", "[::1]:47989"),
            ("[64:ff9b::7f4e:405]:9", "[::1]:47989"),
        ] {
            assert!(
                !pairing_initiation_allowed(addr(peer), addr(local)),
                "{peer} on {local}"
            );
        }
    }
}
