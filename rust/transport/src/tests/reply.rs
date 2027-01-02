//! Tests for `ReplySocket` source-address pinning, route checks, and send/receive path cost.
use super::super::datagram::{WaitBudget, send_one};
use super::super::reply::{RECHECK, REFUSAL, REPLY_SOURCES, ROUTE_CHECK};
use super::super::*;
use crate::error::*;
use crate::platform::{RawSocket, raw};
use anyhow::Result;
use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::atomic::Ordering,
};

/// The send path's own cost on loopback, per call: a 64-datagram video
/// batch and one audio datagram, to a peer never heard from ("routed"),
/// one Windows routes from the address it reached ("matched", a LAN
/// client) and one it does not ("pinned"). Run with --release.
#[test]
#[ignore = "timing; run with --release --ignored --nocapture"]
fn send_path_cost() -> Result<()> {
    let receiver = UdpSocket::bind("127.0.0.1:0")?;
    socket2::SockRef::from(&receiver).set_recv_buffer_size(64 << 20)?;
    receiver.set_read_timeout(Some(std::time::Duration::from_millis(200)))?;
    let peer = receiver.local_addr()?;
    let drain = std::thread::spawn(move || {
        let mut buffer = [0u8; 2048];
        while receiver.recv(&mut buffer).is_ok() {}
    });
    let video = vec![vec![7u8; 1200]; 64];
    let audio = vec![9u8; 400];
    // "before" makes the calls 848095f08 made, without a ReplySocket
    // lookup.
    let modes = ["before", "routed", "matched", "pinned"];
    let mut senders = Vec::new();
    for mode in modes {
        let mut sender = ReplySocket::bind("0.0.0.0:0")?;
        configure_udp(&sender)?;
        if mode == "pinned" {
            sender.route = |_, _| Ok(IpAddr::from([192, 0, 2, 9]));
        }
        if mode == "matched" || mode == "pinned" {
            sender.answer_from(peer, Some(peer.ip()));
            assert_eq!(
                sender.sources_where(|from| from == peer),
                [(peer, peer.ip())]
            );
        }
        senders.push((mode, sender, Batch::default(), Vec::new(), Vec::new()));
    }
    // Short turns in a rotating order: this PC's send cost changes over
    // seconds, so each mode sees the same mix.
    for round in 0..40 {
        for i in 0..modes.len() {
            let (mode, sender, batch, batches, datagrams) = &mut senders[(i + round) % modes.len()];
            let started = std::time::Instant::now();
            for _ in 0..200 {
                if *mode == "before" {
                    let mut budget = WaitBudget::default();
                    batch
                        .send_segmented(sender, &video, peer, None, &mut budget)?
                        .unwrap();
                } else {
                    batch.send(sender, &video, peer)?;
                }
            }
            batches.push(started.elapsed().as_nanos() / 200);
            let started = std::time::Instant::now();
            for _ in 0..2000 {
                if *mode == "before" {
                    send_one(sender, &audio, peer, None, &mut WaitBudget::default(), None)?
                        .unwrap();
                } else {
                    send_datagram(sender, &audio, peer)?;
                }
            }
            datagrams.push(started.elapsed().as_nanos() / 2000);
        }
    }
    for (mode, sender, batch, batches, datagrams) in &mut senders {
        // A refused pin would have measured the unpinned path.
        assert_eq!(
            sender.source(peer),
            (*mode == "pinned").then_some(peer.ip()),
            "{mode}"
        );
        assert_eq!(batch.dropped, 0, "{mode}");
        assert!(batch.offload, "{mode}");
        let mean = |values: &[u128]| values.iter().sum::<u128>() / values.len() as u128;
        batches.sort();
        datagrams.sort();
        println!(
            "{mode}: batch mean {} ns, median {} ns; datagram mean {} ns, median {} ns",
            mean(batches),
            batches[batches.len() / 2],
            mean(datagrams),
            datagrams[datagrams.len() / 2]
        );
    }
    drop(senders);
    drain.join().unwrap();
    Ok(())
}

/// The receive path's own cost on loopback, per datagram, as the control
/// thread pays it before input is applied: "before" is recv_from,
/// "settled" WSARecvMsg and answer_from for a peer checked within
/// ROUTE_CHECK, "checked" the same with Windows' route asked every time,
/// as happens once a second per peer. Run with --release.
#[test]
#[ignore = "timing; run with --release --ignored --nocapture"]
fn receive_path_cost() -> Result<()> {
    let modes = ["before", "settled", "checked"];
    let sender = UdpSocket::bind("127.0.0.1:0")?;
    let datagram = [5u8; 64];
    let mut receivers = Vec::new();
    for mode in modes {
        let mut receiver = ReplySocket::bind("0.0.0.0:0")?;
        configure_udp(&receiver)?;
        if mode == "checked" {
            // Every lookup is a route check: the clock jumps past ROUTE_CHECK.
            static TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static BASE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            receiver.now = || {
                *BASE.get_or_init(std::time::Instant::now)
                    + ROUTE_CHECK * TICKS.fetch_add(2, Ordering::Relaxed) as u32
            };
        }
        let port = receiver.local_addr()?.port();
        let target = SocketAddr::from(([127, 0, 0, 1], port));
        receivers.push((mode, receiver, target, Vec::new()));
    }
    let mut buffer = [0u8; 2048];
    for round in 0..40 {
        for i in 0..modes.len() {
            let (mode, receiver, target, costs) = &mut receivers[(i + round) % modes.len()];
            let mut elapsed = std::time::Duration::ZERO;
            for _ in 0..500 {
                sender.send_to(&datagram, *target)?;
                while !wait_readable(raw(receiver), 100)? {}
                let started = std::time::Instant::now();
                if *mode == "before" {
                    receiver.socket.recv_from(&mut buffer)?;
                } else {
                    let (_, peer, local) = receiver.receive(&mut buffer)?;
                    assert!(local.is_some(), "{mode}");
                    receiver.answer_from(peer, local);
                }
                elapsed += started.elapsed();
            }
            costs.push(elapsed.as_nanos() / 500);
        }
    }
    for (mode, _, _, costs) in &mut receivers {
        costs.sort();
        println!(
            "{mode}: datagram mean {} ns, median {} ns, max turn {} ns",
            costs.iter().sum::<u128>() / costs.len() as u128,
            costs[costs.len() / 2],
            costs[costs.len() - 1]
        );
    }
    Ok(())
}

fn dual_stack() -> std::io::Result<UdpSocket> {
    takes_ipv4_too("[::]:0")
}

/// An IPv6 socket on `address` as the host opens it, not IPv6-only.
fn takes_ipv4_too(address: &str) -> std::io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_only_v6(false)?;
    socket.bind(&address.parse::<SocketAddr>().unwrap().into())?;
    Ok(socket.into())
}

/// With `bind_address` set to one IPv6 address the host didn't start: Windows refuses IPv4 options
/// on such a socket. An IPv4 address written as IPv6 still takes IPv4 clients.
#[test]
fn a_host_on_one_ipv6_address_answers_its_clients() -> Result<()> {
    use anyhow::Context;
    for (bound, client) in [
        ("[::1]:0", "[::1]:0"),
        ("[::ffff:127.0.0.1]:0", "127.0.0.1:0"),
    ] {
        let step = |what: &str| format!("{bound}: {what}");
        let socket = takes_ipv4_too(bound).with_context(|| step("bind"))?;
        let host = ReplySocket::new(socket).with_context(|| step("options"))?;
        host.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let client = UdpSocket::bind(client)?;
        client.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let reached = client.local_addr()?.ip();
        client.send_to(b"ping", (reached, host.local_addr()?.port()))?;
        let mut buffer = [0u8; 64];
        let (size, peer, local) = host.receive(&mut buffer).with_context(|| step("receive"))?;
        assert_eq!(&buffer[..size], b"ping", "{bound}");
        assert_eq!(local.map(|ip| ip.to_canonical()), Some(reached), "{bound}");
        host.answer_from(peer, local);
        host.send_to(b"pong", peer)
            .with_context(|| step("answer"))?;
        let (size, from) = client.recv_from(&mut buffer)?;
        assert_eq!(&buffer[..size], b"pong", "{bound}");
        assert_eq!(from.ip(), reached, "{bound}");
    }
    Ok(())
}

/// Sends `host`'s replies to `peer` on every path, each freshly pinned to
/// `pin`: control, audio, a segmented video batch and video datagrams,
/// calling `sent` after each. Returns the senders they came from at
/// `client`.
fn reply_sources(
    host: &ReplySocket,
    client: &UdpSocket,
    peer: SocketAddr,
    pin: Option<IpAddr>,
    sent: &dyn Fn(&str),
) -> Result<Vec<IpAddr>> {
    use anyhow::Context;
    let video: Vec<_> = (0..3).map(|i| vec![i; 256]).collect();
    let mut expected = Vec::new();
    let pin = || {
        host.forget(peer);
        host.answer_from(peer, pin);
    };
    pin();
    host.send_to(b"control", peer).context("control")?;
    sent("control");
    expected.push(b"control".to_vec());
    pin();
    assert!(send_datagram(host, b"audio", peer).context("audio")?);
    sent("audio");
    expected.push(b"audio".to_vec());
    let mut batch = Batch::default();
    pin();
    assert_eq!(
        batch.send(host, &video, peer).context("segmented")?,
        3 * 256
    );
    sent("segmented");
    assert_eq!(batch.offload, !cfg!(target_os = "macos"));
    expected.extend(video.iter().cloned());
    batch.offload = false;
    pin();
    assert_eq!(
        batch.send(host, &video, peer).context("datagrams")?,
        3 * 256
    );
    sent("datagrams");
    expected.extend(video.iter().cloned());
    let slab: Vec<u8> = video.iter().flatten().copied().collect();
    let mut slab_batch = Batch::default();
    pin();
    assert_eq!(
        slab_batch
            .send_slab(host, &slab, 256, video.len(), peer)
            .context("slab segmented")?,
        3 * 256
    );
    sent("slab segmented");
    expected.extend(video.iter().cloned());
    slab_batch.offload = false;
    pin();
    assert_eq!(
        slab_batch
            .send_slab(host, &slab, 256, video.len(), peer)
            .context("slab datagrams")?,
        3 * 256
    );
    sent("slab datagrams");
    expected.extend(video.iter().cloned());
    let mut sources = Vec::new();
    let mut buffer = [0u8; 2048];
    for expected in expected {
        let (size, from) = client.recv_from(&mut buffer)?;
        assert_eq!(&buffer[..size], expected);
        sources.push(from.ip().to_canonical());
    }
    Ok(sources)
}

fn unicast_addresses() -> Result<Vec<IpAddr>> {
    let addresses = if_addrs::get_if_addrs()?
        .into_iter()
        .map(|interface| interface.ip());
    // Linux routes the entire loopback prefix locally. Exercise real source
    // pinning on isolated test runs even when no LAN interface is present.
    #[cfg(target_os = "linux")]
    let addresses = [IpAddr::from([127, 0, 0, 1]), IpAddr::from([127, 0, 0, 2])]
        .into_iter()
        .chain(addresses)
        // The list has them once another crate of the build turns on if-addrs' link-local addresses.
        // Linux sends from one only with its interface, which a client on the same link names as its
        // scope and this list leaves out.
        .filter(|ip| !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local()));
    Ok(addresses.collect())
}

/// Issue #54: a host on every address answers each client from the
/// address the client reached, not the one Windows routes by. To one of
/// its own addresses, Windows replies from that address, so a client on
/// one address of this PC that reached another sees the wrong source
/// without pinning. Skipped without two such addresses of one family.
#[test]
fn replies_leave_from_the_address_the_client_reached() -> Result<()> {
    let addresses = unicast_addresses()?;
    let mut tested = Vec::new();
    type Bind = fn() -> std::io::Result<UdpSocket>;
    let hosts: [(&str, Bind, bool); 3] = [
        ("IPv4", || UdpSocket::bind("0.0.0.0:0"), false),
        ("dual-stack IPv4", dual_stack, false),
        ("IPv6", || UdpSocket::bind("[::]:0"), true),
    ];
    for (name, bind, v6) in hosts {
        let same: Vec<_> = addresses.iter().filter(|a| a.is_ipv6() == v6).collect();
        'pairs: for client_ip in &same {
            for reached in &same {
                if client_ip == reached {
                    continue;
                }
                let host = ReplySocket::new(bind()?)?;
                let Ok(client) = UdpSocket::bind((**client_ip, 0)) else {
                    continue;
                };
                host.set_read_timeout(Some(std::time::Duration::from_millis(300)))?;
                client.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
                let target = SocketAddr::new(**reached, host.local_addr()?.port());
                if client.send_to(b"ping", target).is_err() {
                    continue;
                }
                let mut buffer = [0u8; 64];
                let Ok((size, peer, local)) = host.receive(&mut buffer) else {
                    continue;
                };
                assert_eq!(&buffer[..size], b"ping", "{name}");
                assert_eq!(local, Some(**reached), "{name}");
                host.answer_from(peer, local);
                assert_eq!(
                    host.sources_where(|from| from == peer),
                    [(peer, **reached)],
                    "{name}"
                );
                let sources = reply_sources(&host, &client, peer, local, &|_| {})?;
                assert!(
                    sources.iter().all(|source| source == *reached),
                    "{name}: {client_ip} reached {reached}; replies came from {sources:?}"
                );
                tested.push(name);
                break 'pairs;
            }
        }
    }
    println!("tested {tested:?} among {addresses:?}");
    if tested.len() < hosts.len() {
        println!(
            "skipped {:?}: no two addresses of one family reach each other",
            hosts
                .iter()
                .map(|(name, ..)| *name)
                .filter(|name| !tested.contains(name))
                .collect::<Vec<_>>()
        );
    }
    Ok(())
}

/// A source Windows refuses, such as an address a VPN took away, is
/// dropped: the reply leaves from the routed address, segmentation stays
/// on, and the client's next datagram does not pin it again within
/// REFUSAL. The pin is a documentation address this PC does not have,
/// which Windows always refuses, so this also shows that every path
/// sends from the pinned address. Not 127.0.0.2: for minutes after any
/// process sent from it, such as udp_shaper, Windows's path cache lets
/// every socket send from it.
#[test]
fn a_refused_source_is_forgotten_and_the_reply_still_sent() -> Result<()> {
    let gone: IpAddr = [192, 0, 2, 2].into();
    assert!(!unicast_addresses()?.contains(&gone), "this PC has {gone}");
    let gone = Some(gone);
    type Bind = fn() -> std::io::Result<UdpSocket>;
    let hosts: [(&str, Bind); 2] = [
        ("IPv4", || UdpSocket::bind("0.0.0.0:0")),
        ("dual-stack IPv4", dual_stack),
    ];
    for (name, bind) in hosts {
        let mut host = ReplySocket::new(bind()?)?;
        fake_clock(&mut host);
        let client = UdpSocket::bind("127.0.0.1:0")?;
        host.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        client.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let loopback: IpAddr = [127, 0, 0, 1].into();
        client.send_to(b"ping", (loopback, host.local_addr()?.port()))?;
        let mut buffer = [0u8; 64];
        let (_, peer, local) = host.receive(&mut buffer)?;
        assert_eq!(local, Some(loopback), "{name}");
        host.answer_from(peer, gone);
        assert_eq!(host.source(peer), gone, "{name}: pinned");
        // Each path tried the pin, and forgot it when refused.
        let sources = reply_sources(&host, &client, peer, gone, &|path| {
            assert_eq!(
                host.source(peer),
                None,
                "{name}: {path} never tried the pin"
            )
        })?;
        assert_eq!(sources, vec![loopback; sources.len()], "{name}");
        host.answer_from(peer, gone);
        assert_eq!(host.source(peer), None, "{name}: pinned a refused source");
        host.forget(peer);
        host.answer_from(peer, gone);
        assert_eq!(host.source(peer), gone, "{name}: forgetting the peer");
    }
    Ok(())
}

/// The one loopback source Windows sends from stays pinned on every
/// path, so Windows accepted each path's pktinfo message: IPv4, a
/// dual-stack socket answering a v4-mapped peer, and IPv6. The route is
/// faked to leave from elsewhere, or loopback would not be pinned.
#[test]
fn every_path_keeps_an_accepted_pin() -> Result<()> {
    loopback_replies(Some(|_, _| Ok(IpAddr::from([192, 0, 2, 9]))))
}

/// A client Windows already routes replies to from the address it
/// reached, as on a plain LAN, is answered as before the fix: unpinned,
/// on every path, with Windows's real route lookup.
#[test]
fn a_client_routed_from_the_address_it_reached_is_not_pinned() -> Result<()> {
    loopback_replies(None)
}

/// Replies on every path to loopback clients, with `route` faked or
/// Windows's own; pinned exactly when the route is faked.
fn loopback_replies(
    route: Option<fn(RawSocket, SocketAddr) -> std::io::Result<IpAddr>>,
) -> Result<()> {
    type Bind = fn() -> std::io::Result<UdpSocket>;
    let hosts: [(&str, Bind, &str); 3] = [
        ("IPv4", || UdpSocket::bind("0.0.0.0:0"), "127.0.0.1:0"),
        ("dual-stack IPv4", dual_stack, "127.0.0.1:0"),
        ("IPv6", || UdpSocket::bind("[::]:0"), "[::1]:0"),
    ];
    for (name, bind, client) in hosts {
        let mut host = ReplySocket::new(bind()?)?;
        if let Some(route) = route {
            host.route = route;
        }
        let expected = |local: Option<IpAddr>| local.filter(|_| route.is_some());
        let client = UdpSocket::bind(client)?;
        host.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        client.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let reached = client.local_addr()?.ip();
        client.send_to(b"ping", (reached, host.local_addr()?.port()))?;
        let mut buffer = [0u8; 64];
        let (_, peer, local) = host.receive(&mut buffer)?;
        assert_eq!(local, Some(reached), "{name}");
        if name == "dual-stack IPv4" {
            assert!(matches!(peer.ip(), IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some()));
        }
        let sources = reply_sources(&host, &client, peer, local, &|path| {
            assert_eq!(host.source(peer), expected(local), "{name}: {path}");
            assert_eq!(
                host.sources_where(|from| from == peer),
                [(peer, reached)],
                "{name}"
            );
        })?;
        assert_eq!(sources, vec![reached; sources.len()], "{name}");
    }
    Ok(())
}

/// Only an unpinned send that succeeds blames the pin: an interface
/// without a route back is refused once and stays refused for REFUSAL,
/// while a NIC
/// without UDP segmentation or a network that is down keeps the pin.
#[test]
fn only_a_send_the_pin_broke_drops_it() -> Result<()> {
    let mut host = ReplySocket::bind("127.0.0.1:0")?;
    fake_clock(&mut host);
    host.route = |_, _| Ok(IpAddr::from([192, 0, 2, 9]));
    let peer: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let pin: IpAddr = [192, 0, 2, 2].into();
    let pinned = |first: Code, then: Result<(), Code>| {
        host.forget(peer);
        host.answer_from(peer, Some(pin));
        let mut tried = Vec::new();
        let (result, source) = host
            .send_pinned(peer, Some(pin), |source| {
                tried.push(source);
                Ok::<_, std::convert::Infallible>(if source.is_some() { Err(first) } else { then })
            })
            .unwrap();
        (result, source, tried)
    };
    for unreachable in [
        NETWORK_UNREACHABLE,
        HOST_UNREACHABLE,
        ADDRESS_UNAVAILABLE,
        INVALID,
    ] {
        assert_eq!(
            pinned(unreachable, Ok(())),
            (Ok(()), None, vec![Some(pin), None]),
            "{unreachable:?}"
        );
        assert_eq!(host.source(peer), None);
        host.answer_from(peer, Some(pin));
        assert_eq!(host.source(peer), None, "{unreachable:?} pinned again");
    }
    // No segmentation fails both sends with INVALID; a network that is
    // down fails both too.
    for error in [INVALID, NETWORK_UNREACHABLE] {
        assert_eq!(
            pinned(error, Err(error)),
            (Err(error), Some(pin), vec![Some(pin), None])
        );
        assert_eq!(host.source(peer), Some(pin), "{error:?}");
    }
    // Any other error is the peer's, not the pin's.
    assert_eq!(
        pinned(PORT_UNREACHABLE, Ok(())),
        (Err(PORT_UNREACHABLE), Some(pin), vec![Some(pin)])
    );
    assert_eq!(host.source(peer), Some(pin));
    Ok(())
}

thread_local! {
    /// The time `fake_clock` sockets on this test's thread read.
    static NOW: std::cell::Cell<std::time::Instant> =
        std::cell::Cell::new(std::time::Instant::now());
}

/// Makes `host` read the time from NOW, which only `advance` moves.
fn fake_clock(host: &mut ReplySocket) {
    host.now = || NOW.with(std::cell::Cell::get);
}

fn advance(by: std::time::Duration) {
    NOW.with(|now| now.set(now.get() + by));
}

/// A refused pin lapses after REFUSAL, so a VPN that went down and came
/// back mid-stream is pinned again.
#[test]
fn a_refused_pin_is_taken_again_after_the_refusal_lapses() -> Result<()> {
    let mut host = ReplySocket::bind("127.0.0.1:0")?;
    fake_clock(&mut host);
    host.route = |_, _| Ok(IpAddr::from([192, 0, 2, 9]));
    let peer: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let pin: IpAddr = [192, 0, 2, 2].into();
    let refused = |host: &ReplySocket| {
        let (result, source) = host
            .send_pinned(peer, Some(pin), |source| {
                Ok::<_, std::convert::Infallible>(match source {
                    Some(_) => Err(ADDRESS_UNAVAILABLE),
                    None => Ok(()),
                })
            })
            .unwrap();
        assert_eq!((result, source), (Ok(()), None));
    };
    host.answer_from(peer, Some(pin));
    assert_eq!(host.source(peer), Some(pin));
    refused(&host);
    advance(REFUSAL - std::time::Duration::from_millis(1));
    host.answer_from(peer, Some(pin));
    assert_eq!(host.source(peer), None, "still refused");
    advance(std::time::Duration::from_millis(1));
    host.answer_from(peer, Some(pin));
    assert_eq!(host.source(peer), Some(pin), "pinned again");
    assert!(host.sources.read().unwrap().refused.is_empty());
    // Refused again, it lapses anew.
    refused(&host);
    advance(REFUSAL - std::time::Duration::from_millis(1));
    host.answer_from(peer, Some(pin));
    assert_eq!(host.source(peer), None);
    Ok(())
}

/// A full table evicts the oldest pin, not every pin.
#[test]
fn a_full_table_evicts_the_oldest_pin() -> Result<()> {
    let mut host = ReplySocket::bind("127.0.0.1:0")?;
    host.route = |_, _| Ok(IpAddr::from([192, 0, 2, 9]));
    let local = Some(IpAddr::from([192, 0, 2, 2]));
    let peers: Vec<SocketAddr> = (0..=REPLY_SOURCES as u16)
        .map(|port| SocketAddr::from(([192, 0, 2, 1], 1000 + port)))
        .collect();
    for peer in &peers[..REPLY_SOURCES] {
        host.answer_from(*peer, local);
    }
    // The first peer's newer datagram makes the second the oldest.
    host.answer_from(peers[0], Some(IpAddr::from([192, 0, 2, 3])));
    host.answer_from(peers[REPLY_SOURCES], local);
    assert_eq!(host.source(peers[1]), None);
    assert_eq!(host.source(peers[0]), Some(IpAddr::from([192, 0, 2, 3])));
    for peer in &peers[2..] {
        assert_eq!(host.source(*peer), local, "{peer}");
    }
    host.forget(peers[2]);
    assert_eq!(host.source(peers[2]), None);
    Ok(())
}

/// The address the fake route below answers with.
static ROUTED: std::sync::Mutex<Option<IpAddr>> = std::sync::Mutex::new(None);

/// A peer whose route leaves from the address it reached is answered
/// unpinned and one whose route leaves from elsewhere pinned. A route
/// that changes is noticed on the first datagram a second after the last
/// check, or RECHECK after it once a send failed as when a VPN came up.
#[test]
fn the_route_decides_whether_replies_are_pinned() -> Result<()> {
    let mut host = ReplySocket::bind("127.0.0.1:0")?;
    fake_clock(&mut host);
    host.route = |_, _| Ok(ROUTED.lock().unwrap().unwrap());
    let route = |address: [u8; 4]| *ROUTED.lock().unwrap() = Some(address.into());
    let peer: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let local = IpAddr::from([192, 0, 2, 2]);
    route([192, 0, 2, 2]);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), None, "routed from the address reached");
    route([192, 0, 2, 9]);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), None, "checked within a second");
    advance(ROUTE_CHECK);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), Some(local), "routed from elsewhere");
    route([192, 0, 2, 2]);
    advance(ROUTE_CHECK);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), None, "routed back");
    assert!(
        !host.any_pinned.load(Ordering::Acquire),
        "sends skip the lock"
    );
    // A route that changed, found by a failed unpinned send: the next
    // datagram RECHECK after the last check pins the peer.
    route([192, 0, 2, 9]);
    let (result, source) = host.send_pinned(peer, None, |source| {
        assert_eq!(source, None);
        Ok::<_, std::convert::Infallible>(Err::<(), _>(NETWORK_UNREACHABLE))
    })?;
    assert_eq!((result, source), (Err(NETWORK_UNREACHABLE), None));
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), None, "checked within RECHECK");
    advance(RECHECK);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), Some(local), "rechecked after a failure");
    // A route Windows cannot name keeps what was decided.
    host.route = |_, _| Err(std::io::Error::from_raw_os_error(NETWORK_UNREACHABLE.0));
    advance(ROUTE_CHECK);
    host.answer_from(peer, Some(local));
    assert_eq!(host.source(peer), Some(local));
    host.forget(peer);
    assert!(!host.any_pinned.load(Ordering::Acquire));
    Ok(())
}

/// Route lookups by the fake route below.
static LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Failed sends never ask Windows for the route themselves, and however
/// many fail, the receiving thread asks at most once per RECHECK.
#[test]
fn failed_sends_check_the_route_at_most_once_per_recheck() -> Result<()> {
    let mut host = ReplySocket::bind("127.0.0.1:0")?;
    fake_clock(&mut host);
    host.route = |_, _| {
        LOOKUPS.fetch_add(1, Ordering::Relaxed);
        Ok(IpAddr::from([192, 0, 2, 2]))
    };
    let peer: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let local = IpAddr::from([192, 0, 2, 2]);
    host.answer_from(peer, Some(local));
    assert_eq!(LOOKUPS.load(Ordering::Relaxed), 1);
    let fail = |host: &ReplySocket| {
        let (result, _) = host
            .send_pinned(peer, None, |_| {
                Ok::<_, std::convert::Infallible>(Err::<(), _>(NETWORK_UNREACHABLE))
            })
            .unwrap();
        assert_eq!(result, Err(NETWORK_UNREACHABLE));
    };
    for _ in 0..1000 {
        fail(&host);
    }
    assert_eq!(
        LOOKUPS.load(Ordering::Relaxed),
        1,
        "not on the sending thread"
    );
    advance(RECHECK);
    for _ in 0..1000 {
        fail(&host);
        host.answer_from(peer, Some(local));
    }
    assert_eq!(LOOKUPS.load(Ordering::Relaxed), 2, "once per RECHECK");
    Ok(())
}

/// A connected UDP client (as Nightjar opens for video and audio) drops every
/// reply that leaves from another local address than the one it connected to.
/// Proves both the unpinned drop and that `ReplySocket` delivers control,
/// audio, video batches, video slabs, and unsegmented fallbacks to the
/// connected client when the host listens on the wildcard across two local
/// addresses on one machine.
#[test]
fn connected_client_receives_all_media_paths_from_reached_second_address() -> Result<()> {
    let addresses: Vec<IpAddr> = unicast_addresses()?
        .into_iter()
        .filter(|ip| ip.is_ipv4())
        .collect();
    let mut tested = false;
    'pairs: for &client_ip in &addresses {
        for &reached in &addresses {
            if client_ip == reached {
                continue;
            }
            let host = ReplySocket::new(UdpSocket::bind("0.0.0.0:0")?)?;
            let Ok(client) = UdpSocket::bind((client_ip, 0)) else {
                continue;
            };
            host.set_read_timeout(Some(std::time::Duration::from_millis(300)))?;
            let target = SocketAddr::new(reached, host.local_addr()?.port());
            if client.connect(target).is_err() || client.send(b"ping").is_err() {
                continue;
            }
            let mut buffer = [0u8; 2048];
            let Ok((size, peer, local)) = host.receive(&mut buffer) else {
                continue;
            };
            assert_eq!(&buffer[..size], b"ping");
            assert_eq!(local, Some(reached));

            // Without pinning, if the OS routes replies to `client_ip` from a
            // different address than `reached`, the connected client drops it.
            if let Ok(routed) = crate::platform::routed_source(crate::platform::raw(&host), peer)
                && routed != reached
            {
                client.set_read_timeout(Some(std::time::Duration::from_millis(120)))?;
                host.send_to(b"unpinned", peer)?;
                let dropped = client.recv(&mut buffer);
                assert!(
                    matches!(
                        dropped,
                        Err(ref e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            )
                    ),
                    "connected client on {client_ip} connected to {reached} should drop unpinned reply routed via {routed}, got {dropped:?}"
                );
            }

            client.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
            host.answer_from(peer, local);
            let sources = reply_sources(&host, &client, peer, local, &|_| {})?;
            assert!(
                sources.iter().all(|source| *source == reached),
                "{client_ip} connected to {reached}; replies came from {sources:?}"
            );
            tested = true;
            break 'pairs;
        }
    }
    if !tested {
        println!(
            "skipped connected_client_receives_all_media_paths: fewer than two reachable IPv4 addresses among {addresses:?}"
        );
    }
    Ok(())
}

/// On macOS, a wildcard `ReplySocket` always pins non-loopback peers even when
/// `routed_source` currently agrees with `local`, so a multi-homed Mac with
/// multiple same-subnet interfaces cannot drift replies to another interface
/// between pings or route checks.
#[cfg(target_os = "macos")]
#[test]
fn wildcard_socket_pins_non_loopback_even_when_route_matches() -> Result<()> {
    let mut host = ReplySocket::new(UdpSocket::bind("0.0.0.0:0")?)?;
    let lan = IpAddr::from([192, 0, 2, 10]);
    host.route = |_, _| Ok(IpAddr::from([192, 0, 2, 10]));
    let peer: SocketAddr = "192.0.2.50:50000".parse().unwrap();
    host.answer_from(peer, Some(lan));
    assert_eq!(
        host.source(peer),
        Some(lan),
        "wildcard macOS socket must keep non-loopback pin even when route currently matches"
    );
    Ok(())
}
