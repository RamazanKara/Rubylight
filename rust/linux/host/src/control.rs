//! The control connection: input and requests from the client, rumble to it.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/stream/control` of Rubylight, by
//! RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{
    frames::Recovery,
    input::{Input, Rumble},
    media,
    video::Viewer,
};
use anyhow::{Context, Result, anyhow, bail};
use butterpollo_media_policy::packet::{ControlCipher, ReplayWindow};
use rusty_enet::{EventNoRef, Host, HostSettings, MTU_MAX, Packet, PacketReceived, PeerID, Socket};
use std::{
    convert::Infallible,
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const PING: u16 = 0x0200;
const INVALIDATE: u16 = 0x0301;
const WHOLE_PICTURE: u16 = 0x0302;
const FEC_STATUS: u16 = 0x5502;
const INPUT: u16 = 0x0206;
const TERMINATION: u16 = 0x0109;
const RUMBLE: u16 = 0x010b;
/// "The host ended the stream", which clients don't show as a failure.
const ENDED: u32 = 0x8003_0023;

/// How long the client has to connect, and to come back after it was last heard.
const SILENCE: Duration = Duration::from_secs(15);

/// ENet's socket. A datagram that can't be sent or read counts as lost, which ENet repairs.
struct Datagrams(UdpSocket);

impl Socket for Datagrams {
    type Address = SocketAddr;
    type Error = Infallible;

    fn send(&mut self, address: SocketAddr, buffer: &[u8]) -> Result<usize, Infallible> {
        Ok(match self.0.send_to(buffer, address) {
            Ok(sent) => sent,
            Err(error) if error.kind() == ErrorKind::WouldBlock => 0,
            Err(_) => buffer.len(),
        })
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> Result<Option<(SocketAddr, PacketReceived)>, Infallible> {
        // A few errors in a row are reports about datagrams sent earlier.
        for _ in 0..16 {
            match self.0.recv_from(buffer) {
                Ok((length, from)) => return Ok(Some((from, PacketReceived::Complete(length)))),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {}
            }
        }
        Ok(None)
    }
}

struct Control {
    enet: Host<Datagrams>,
    cipher: ControlCipher,
    received: ReplayWindow,
    sent: u32,
    connect_data: u32,
    client: Option<PeerID>,
    heard: Instant,
}

/// Serves the client until it leaves, `stop` is set or something fails.
pub(crate) fn run(
    socket: UdpSocket,
    key: &[u8; 16],
    connect_data: u32,
    viewer: &Viewer,
    mut input: Input,
    stop: &AtomicBool,
) -> Result<()> {
    let waker = socket.try_clone()?;
    let mut control = Control {
        enet: Host::new(
            Datagrams(socket),
            HostSettings {
                peer_limit: 4,
                channel_limit: 255,
                round_up_srtt: true,
                ..HostSettings::default()
            },
        )
        .map_err(|error| anyhow!("{error}"))?,
        cipher: ControlCipher::new(key, true),
        received: ReplayWindow::default(),
        sent: 0,
        connect_data,
        client: None,
        heard: Instant::now(),
    };
    let result = control.serve(&waker, viewer, &mut input, stop);
    input.release();
    // The stream is over, though saying so takes a moment.
    stop.store(true, Ordering::Relaxed);
    control.leave();
    result
}

impl Control {
    fn serve(
        &mut self,
        waker: &UdpSocket,
        viewer: &Viewer,
        input: &mut Input,
        stop: &AtomicBool,
    ) -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let mut waiting = vec![media::readable(waker)];
            waiting.extend(input.descriptors());
            media::poll(&mut waiting, Duration::from_millis(4));
            while let Some(event) = self.enet.service().map(|event| event.map(|e| e.no_ref()))? {
                match event {
                    EventNoRef::Connect { peer, data } if data == self.connect_data => {
                        tracing::info!("the client connected");
                        self.heard = Instant::now();
                        self.client = Some(peer);
                    }
                    EventNoRef::Connect { peer, .. } => {
                        self.enet.peer_mut(peer).disconnect_now(0);
                    }
                    EventNoRef::Disconnect { peer, .. } if self.client == Some(peer) => {
                        // Long after its last message, its connection broke instead.
                        let quiet_ms = self.heard.elapsed().as_millis();
                        tracing::info!(quiet_ms, "the client left");
                        return Ok(());
                    }
                    EventNoRef::Disconnect { .. } => {}
                    EventNoRef::Receive { peer, packet, .. } if self.client == Some(peer) => {
                        if !self.receive(packet.data(), viewer, input) {
                            return Ok(());
                        }
                    }
                    EventNoRef::Receive { .. } => {}
                }
            }
            input.update()?;
            for rumble in input.rumbles() {
                self.rumble(rumble)?;
            }
            if self.heard.elapsed() > SILENCE {
                bail!("the client went silent");
            }
        }
        Ok(())
    }

    /// Handles one message. False once the client ends the stream.
    fn receive(&mut self, packet: &[u8], viewer: &Viewer, input: &mut Input) -> bool {
        let (sequence, kind, payload) = match self.cipher.open(packet) {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!("ignored a control message: {error:#}");
                return true;
            }
        };
        if !self.received.accept(sequence) {
            return true;
        }
        self.heard = Instant::now();
        match kind {
            PING | FEC_STATUS => {}
            WHOLE_PICTURE => viewer.recover(Recovery::Whole),
            INVALIDATE => viewer.recover(lost(&payload)),
            INPUT => match rubylight_wire::input::decode(&payload) {
                Ok(event) => input.apply(event),
                Err(error) => tracing::debug!("ignored input: {error:#}"),
            },
            TERMINATION => {
                tracing::info!("the client ended the stream");
                return false;
            }
            _ => tracing::debug!(kind, "ignored a control message"),
        }
        true
    }

    fn rumble(&mut self, rumble: Rumble) -> Result<()> {
        let mut payload = Vec::with_capacity(10);
        payload.extend(0x00c0_ffee_u32.to_le_bytes());
        for value in [u16::from(rumble.controller), rumble.strong, rumble.weak] {
            payload.extend(value.to_le_bytes());
        }
        self.send(RUMBLE, &payload)
    }

    fn send(&mut self, kind: u16, payload: &[u8]) -> Result<()> {
        let Some(client) = self.client else {
            return Ok(());
        };
        let packet = self.cipher.seal(self.sent, kind, payload)?;
        // Using a number twice would give the key away.
        self.sent = self
            .sent
            .checked_add(1)
            .context("too many control messages")?;
        self.enet
            .peer_mut(client)
            .send(0, &Packet::reliable(packet.as_slice()))
            .map_err(|error| anyhow!("{error}"))
    }

    /// Tells the client that the stream is over.
    fn leave(&mut self) {
        // It may be gone already.
        let _ = self.send(TERMINATION, &ENDED.to_be_bytes());
        if let Some(client) = self.client.take() {
            self.enet.peer_mut(client).disconnect_later(0);
        }
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(300) {
            if let Ok(Some(event)) = self.enet.service()
                && let EventNoRef::Disconnect { .. } = event.no_ref()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Which frames the client says it lost.
pub(crate) fn lost(payload: &[u8]) -> Recovery {
    let number = |at: usize| {
        let bytes = payload.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    match (number(0), number(8)) {
        (Some(first), Some(last)) if first <= last => Recovery::Without { first, last },
        _ => Recovery::Whole,
    }
}
