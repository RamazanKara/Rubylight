//! The host half of the GPU-free loopback harness: the doubles a session meets, and its ports. The
//! client half, with the host's listeners, is `butterpollo-gamestream`'s.
use anyhow::Result;
use butterpollo_config::config::Ports;
use std::{
    net::{SocketAddr, UdpSocket},
    sync::atomic::{AtomicU16, Ordering},
    time::{Duration, Instant},
};

pub mod fixture;
pub mod foldable;
pub use fixture::{Fixture, Slot, access_unit, audio_payload};
pub use foldable::Foldable;

pub const WAIT: Duration = Duration::from_secs(5);

pub async fn until(
    message: impl std::fmt::Display,
    timeout: Duration,
    mut condition: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out: {message}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The host's default ports and the release harness's, which no fixture takes.
pub fn reserved(port: u16) -> bool {
    (47984..=48010).contains(&port) || (48518..=48544).contains(&port)
}
pub fn address(port: u16) -> SocketAddr {
    assert!(!reserved(port));
    ([127, 0, 0, 1], port).into()
}
const CLIENT_PORTS: u16 = 64000 - 52000;

/// A client socket. Each test process starts at its own port, as `free_ports` does.
pub fn udp() -> UdpSocket {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % u32::from(CLIENT_PORTS)) as u16;
    loop {
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(index < CLIENT_PORTS, "fixture UDP port range exhausted");
        if let Ok(socket) = UdpSocket::bind(address(52000 + (start + index) % CLIENT_PORTS)) {
            socket.set_nonblocking(true).unwrap();
            return socket;
        }
    }
}
pub const PORT_SLOTS: u16 = (40000 - 22000) / 32;

/// A slot's spare port, which no slot's `Ports` use (they span `base - 5` to `base + 21`).
pub const CLAIM: u16 = 22;

// Each test process starts at its own slot, so two `cargo test` runs at once
// rarely try the same ports.
pub fn port_base(start: u16, index: u16) -> u16 {
    assert!(index < PORT_SLOTS, "fixture host port range exhausted");
    22000 + (start.wrapping_add(index) % PORT_SLOTS) * 32
}
/// The slot at `base` if it is free, with a socket on its spare port that claims it while it
/// is held. The host binds its ports a while after `reserve` lets go of them (after loading
/// its identity, and the listeners in their own tasks); another run of this binary that
/// checked the same slot meanwhile took them, and one of the two failed with "address in
/// use" (os error 10048). A run skips a slot another holds the claim of.
pub fn claim_slot(base: u16) -> Option<(Ports, UdpSocket)> {
    let claim = UdpSocket::bind(address(base + CLAIM)).ok()?;
    let ports = Ports::from_base(base);
    reserve(ports).ok()?;
    Some((ports, claim))
}
pub fn free_ports() -> (Ports, UdpSocket) {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % u32::from(PORT_SLOTS)) as u16;
    loop {
        if let Some(slot) = claim_slot(port_base(start, NEXT.fetch_add(1, Ordering::Relaxed))) {
            return slot;
        }
    }
}

pub fn reserve(ports: Ports) -> Result<(Vec<std::net::TcpListener>, Vec<UdpSocket>)> {
    let tcp = [ports.http, ports.https, ports.web, ports.rtsp]
        .into_iter()
        .map(|p| std::net::TcpListener::bind(address(p)))
        .collect::<std::io::Result<_>>()?;
    let udp = [ports.video, ports.control, ports.audio, ports.mic]
        .into_iter()
        .map(|p| UdpSocket::bind(address(p)))
        .collect::<std::io::Result<_>>()?;
    Ok((tcp, udp))
}
