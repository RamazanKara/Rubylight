//! No clock or worker for an idle child. Once a transfer shares a path with
//! a player, wait for its turns away from both the UDP and media workers.
use crate::{device::Device, media::window::Window};
use rubylight_native::{file::STALL, wire::stream::close};
use std::sync::{Arc, mpsc};
use tokio::sync::oneshot;

struct Pull {
    limit: usize,
    download: bool,
    ready: oneshot::Sender<usize>,
}

pub(super) struct Pace {
    window: Option<Arc<Window>>,
    peer: std::net::SocketAddr,
    sender: Option<mpsc::Sender<Pull>>,
}

impl Pace {
    pub fn new(device: &Device) -> Self {
        Self {
            peer: device.connection.remote_address(),
            window: Window::of(&device.connection),
            sender: None,
        }
    }

    pub fn received(&self, n: usize) {
        if let Some(window) = &self.window {
            window.delivered(n as u64);
        }
    }

    pub async fn take(
        &mut self,
        device: &Device,
        limit: usize,
        download: bool,
    ) -> Result<usize, u32> {
        let Some(hub) = &device.service.hub else {
            return Ok(limit);
        };
        let peer = device.connection.remote_address();
        if self.peer != peer {
            // Quinn retains its controller on a port-only rebind but can
            // replace it on a new IP. Refresh both pieces together.
            self.peer = peer;
            self.window = Window::of(&device.connection);
            self.sender = None;
        }
        if self.sender.is_none() {
            let certificate = device.peer.certificate.as_ref().ok_or(close::REVOKED)?;
            if hub.player(certificate).is_none() {
                if let Some(window) = &self.window {
                    window.clear();
                }
                return Ok(limit);
            }
            let window = self.window.clone().ok_or(close::CANCELLED)?;
            let hub = hub.clone();
            let certificate = certificate.clone();
            // The producer can have exactly one pull outstanding. Dropping
            // the task releases both a blocked receiver and a waiting turn.
            let (sender, pulls) = mpsc::channel::<Pull>();
            std::thread::Builder::new()
                .name("file pace".into())
                .spawn(move || {
                    while let Ok(pull) = pulls.recv() {
                        while !pull.ready.is_closed() {
                            let Some(player) = hub.player(&certificate) else {
                                window.clear();
                                let _ = pull.ready.send(pull.limit);
                                break;
                            };
                            match player.file_turn(
                                &window,
                                pull.limit,
                                pull.download.then_some(peer),
                            ) {
                                Ok(bytes) => {
                                    let _ = pull.ready.send(bytes);
                                    break;
                                }
                                Err(wait) => butterpollo_stream::stream::native::wait(wait),
                            }
                        }
                    }
                })
                .map_err(|_| close::LIMIT)?;
            self.sender = Some(sender);
        }
        let (ready, grant) = oneshot::channel();
        self.sender
            .as_ref()
            .unwrap()
            .send(Pull {
                limit,
                download,
                ready,
            })
            .map_err(|_| close::CANCELLED)?;
        tokio::time::timeout(STALL, grant)
            .await
            .map_err(|_| close::TIME)?
            .map_err(|_| close::CANCELLED)
    }
}
