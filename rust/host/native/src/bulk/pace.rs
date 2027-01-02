//! Download pacing follows the current child, including a QUIC migration.
//! The client paces uploads with its own ACKs and the signal in each credit.
use crate::{device::Device, media::window::Window};
use rubylight_native::{
    file::{
        STALL,
        pace::{Pressure, Turns},
    },
    wire::stream::close,
};

pub(super) struct Pace {
    peer: std::net::SocketAddr,
    kib: u32,
    turns: Option<Turns>,
}

pub(super) fn pressure(device: &Device) -> Pressure {
    device
        .service
        .hub
        .as_ref()
        .map_or(Pressure::Idle, |h| h.pressure())
}
impl Pace {
    pub fn new(device: &Device, kib: u32) -> Self {
        Self {
            peer: device.connection.remote_address(),
            kib,
            turns: None,
        }
    }
    pub async fn take(&mut self, device: &Device, limit: usize) -> Result<usize, u32> {
        let Some(hub) = &device.service.hub else {
            return Ok(limit);
        };
        let peer = device.connection.remote_address();
        if self.peer != peer {
            // Quinn reuses the old controller on a port-only move. Its
            // queue and delivery samples may describe a different line.
            if let Some(window) = Window::of(&device.connection) {
                window.reset_files(std::time::Instant::now());
            }
            self.turns = None;
            self.peer = peer;
        }
        if self.turns.is_none() {
            if hub.pressure() == Pressure::Idle {
                return Ok(limit);
            }
            let window = Window::of(&device.connection).ok_or(close::CANCELLED)?;
            let hub = hub.clone();
            self.turns = Some(
                Turns::new(
                    window.files.clone(),
                    self.kib,
                    move || hub.pressure(),
                    butterpollo_stream::stream::native::wait,
                )
                .map_err(|_| close::LIMIT)?,
            );
        }
        tokio::time::timeout(STALL, self.turns.as_ref().unwrap().take(limit))
            .await
            .map_err(|_| close::TIME)?
            .map_err(|_| close::CANCELLED)
    }
}
