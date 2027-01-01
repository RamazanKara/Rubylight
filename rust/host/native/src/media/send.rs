//! One turn per batch, one packet for sound or metadata. Producers keep
//! their own buffers, including while waiting for the pacer outside the lock.
pub(super) mod files;
use super::feedback::Reports;
use anyhow::{Result, ensure};
use butterpollo_media_policy::network_pacing;
use rubylight_native::{
    quinn::{
        AsyncUdpSocket,
        udp::{Transmit, UdpSocketState},
    },
    wire::datagram::{self as dg, FIRST_DATAGRAM as MTU, PartHead, Step, kind},
};
use rubylight_wire::{
    native_budget::{Budget, Class},
    native_media::{Candidate, Sealer},
};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Never more than one 64 KiB UDP segmentation request.
pub(super) const BATCH: usize = 65507 / MTU;

pub(super) struct Socket {
    udp: UdpSocket,
    state: UdpSocketState,
}

impl Socket {
    pub fn new(udp: UdpSocket) -> io::Result<Arc<Self>> {
        udp.set_nonblocking(true)?;
        let state = UdpSocketState::new((&udp).into())?;
        Ok(Arc::new(Self { udp, state }))
    }

    pub(super) fn send(
        &self,
        destination: SocketAddr,
        bytes: &[u8],
        stride: usize,
    ) -> io::Result<()> {
        let segments = self.state.max_gso_segments().clamp(1, BATCH);
        for contents in bytes.chunks(stride * segments) {
            let tx = Transmit {
                destination,
                ecn: None,
                contents,
                segment_size: (contents.len() > stride).then_some(stride),
                src_ip: None,
            };
            if let Err(e) = self.state.try_send((&self.udp).into(), &tx) {
                if e.kind() == io::ErrorKind::WouldBlock {
                    // Local pressure is loss. Never retry a stale batch under the send lock.
                    return Ok(());
                }
                if tx.segment_size.is_none() {
                    return Err(e);
                }
                // A route may reject offload even though the socket supports it.
                for packet in contents.chunks(stride) {
                    self.udp.send_to(packet, destination)?;
                }
            }
        }
        Ok(())
    }
}

struct Pictures {
    peer: SocketAddr,
    token: [u8; 16],
    candidate: Candidate,
    confirmed: bool,
}

struct Order {
    budget: Budget,
    pictures: Option<Pictures>,
    reports: Reports,
    files: files::Rate,
    stopped: bool,
    window: Option<Arc<super::window::Window>>,
    playing: bool,
}

impl Order {
    fn refresh(&self, now: u64) {
        if self.playing
            && let Some(window) = &self.window
        {
            window.update(&self.budget, now);
        }
    }
}

const CLASSES: [Class; 7] = [
    Class::Urgent,
    Class::Feedback,
    Class::Sound,
    Class::Metadata,
    Class::Resend,
    Class::Picture,
    Class::Parity,
];

pub(super) struct Output {
    pub peer: SocketAddr,
    pub start: Instant,
    socket: Arc<Socket>,
    sealer: Sealer,
    order: Mutex<Order>,
    heads: [AtomicUsize; CLASSES.len()],
    changed: Condvar,
}

impl Output {
    pub fn new(socket: Arc<Socket>, peer: SocketAddr, sealer: Sealer) -> Self {
        Self {
            socket,
            peer,
            start: Instant::now(),
            sealer,
            order: Mutex::new(Order {
                budget: Budget::default(),
                pictures: None,
                reports: Reports::default(),
                files: Default::default(),
                stopped: false,
                window: None,
                playing: false,
            }),
            heads: Default::default(),
            changed: Condvar::new(),
        }
    }

    pub fn bind_window(&self, connection: &rubylight_native::Connection) -> Result<()> {
        let window = super::window::Window::of(connection)
            .ok_or_else(|| anyhow::anyhow!("missing Play controller"))?;
        self.order.lock().unwrap().window = Some(window);
        Ok(())
    }

    pub fn end_stream(&self) {
        let mut order = self.order.lock().unwrap();
        order.playing = false;
        if let Some(window) = &order.window {
            window.clear();
        }
    }

    pub fn now(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    pub fn configure(&self, rate_kbps: u32, buffer_kib: u32, period: Duration) {
        let slots = (u64::from(rate_kbps) * 500 / (8 * MTU as u64)).clamp(2048, 131072);
        let mut budget = Budget::new(slots as usize);
        let reports = Reports::new(rate_kbps, period);
        let mut order = self.order.lock().unwrap();
        budget.receiver(
            buffer_kib,
            order.pictures.as_ref().is_some_and(|p| p.confirmed),
        );
        order.budget = budget;
        order.reports = reports;
        order.files = Default::default();
        order.playing = true;
        order.refresh(self.now());
    }

    pub fn feedback(
        &self,
        report: &rubylight_native::wire::feedback::Feedback,
        rtt: Duration,
    ) -> bool {
        let mut order = self.order.lock().unwrap();
        let Order {
            budget,
            reports,
            files,
            ..
        } = &mut *order;
        let applied = reports.apply(budget, files, report, self.now(), rtt);
        order.refresh(self.now());
        applied
    }

    pub fn repeat_sound(&self) -> bool {
        let order = self.order.lock().unwrap();
        self.now() < order.reports.sound_loss_until
    }

    pub fn retry_fits(&self, deadline: Instant) -> bool {
        let order = self.order.lock().unwrap();
        order.budget.clear(self.now())
            && deadline.saturating_duration_since(Instant::now()) > order.reports.retry_delay()
    }

    pub fn pace(&self, requested: u64) -> u64 {
        self.order.lock().unwrap().reports.pace(requested)
    }

    pub fn stop(&self) {
        let mut order = self.order.lock().unwrap();
        order.stopped = true;
        self.sealer.stop();
        self.changed.notify_all();
    }

    /// The caller presents its head before taking the lock. Other producers
    /// see it even while one of them is sealing. A losing head sleeps until
    /// the winner leaves. No packet queue or periodic wakeup.
    fn turn<T>(&self, class: Class, send: impl FnOnce(&mut Order, u64) -> T) -> T {
        let index = CLASSES.iter().position(|&c| c == class).unwrap();
        self.heads[index].fetch_add(1, Ordering::SeqCst);
        let mut order = self.order.lock().unwrap();
        let now = loop {
            let now = self.now();
            let ready = CLASSES
                .into_iter()
                .zip(&self.heads)
                .filter_map(|(c, n)| (n.load(Ordering::SeqCst) > 0).then_some(c));
            let grant = order
                .budget
                .grant(now, 0, ready)
                .expect("a foreground head");
            if grant.class == class {
                break now;
            }
            order = self.changed.wait(order).unwrap();
        };
        self.heads[index].fetch_sub(1, Ordering::SeqCst);
        let result = send(&mut order, now);
        self.changed.notify_all();
        result
    }

    pub fn quic(&self, socket: &dyn AsyncUdpSocket, tx: &Transmit<'_>) -> io::Result<()> {
        self.turn(Class::Urgent, |order, now| {
            socket.try_send(tx)?;
            let len = tx.contents.len();
            let n = len.div_ceil(tx.segment_size.unwrap_or(len).max(1));
            let bytes = len + n * network_pacing::overhead(self.peer.is_ipv6());
            order.budget.quic_sent(now, Class::Urgent, bytes as u32);
            order.refresh(now);
            Ok(())
        })
    }

    /// A second receive socket is bound to the proven peer's IP. Only a
    /// sealed echo of our challenge can redirect picture batches to its port.
    pub fn path(&self, from: SocketAddr, path: dg::Path) -> Result<()> {
        ensure!(
            path.class == dg::Class::Pictures && self.peer.ip() == from.ip() && from != self.peer
        );
        self.turn(Class::Feedback, |order, now| {
            ensure!(!order.stopped);
            match path.step {
                Step::Probe => {
                    if order.pictures.as_ref().is_none_or(|p| p.peer != from) {
                        ensure!(!order.pictures.as_ref().is_some_and(|p| p.confirmed));
                        let candidate = self
                            .sealer
                            .candidate(from)
                            .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))?;
                        order.pictures = Some(Pictures {
                            peer: from,
                            candidate,
                            token: rand::random(),
                            confirmed: false,
                        });
                    }
                }
                Step::Confirm => {
                    let p = order
                        .pictures
                        .as_mut()
                        .ok_or(io::Error::from(io::ErrorKind::NotConnected))?;
                    ensure!(p.peer == from && p.token == path.token);
                    p.confirmed = true;
                }
                _ => anyhow::bail!("unexpected path step"),
            }
            let p = order.pictures.as_ref().unwrap();
            let answer = dg::Path {
                step: if path.step == Step::Probe {
                    Step::Challenge
                } else {
                    Step::Moved
                },
                token: p.token,
                ..path
            };
            let mut packet = [0; dg::MIN_DATAGRAM + dg::PATH_BYTES];
            let head = PartHead {
                kind: kind::PATH,
                ..Default::default()
            };
            let at = dg::HEADER_BYTES + dg::PART_HEAD_BYTES;
            packet[dg::HEADER_BYTES..at].copy_from_slice(&head.encode());
            packet[at..at + dg::PATH_BYTES].copy_from_slice(&answer.encode());
            self.seal_send(order, now, Class::Feedback, 0, 0, &mut packet, true)
        })
    }

    pub fn send(&self, class: Class, track: u16, picture: u32, bytes: &mut [u8]) -> Result<()> {
        let video = matches!(class, Class::Picture | Class::Parity | Class::Resend);
        ensure!(
            !bytes.is_empty()
                && if video {
                    bytes.len().is_multiple_of(MTU) && bytes.len() <= BATCH * MTU
                } else {
                    bytes.len() <= MTU
                }
        );
        self.turn(class, |order, now| {
            self.seal_send(order, now, class, track, picture, bytes, video)
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one grant identifies both the batch and its destination"
    )]
    fn seal_send(
        &self,
        order: &mut Order,
        now: u64,
        class: Class,
        track: u16,
        picture: u32,
        bytes: &mut [u8],
        video: bool,
    ) -> Result<()> {
        ensure!(!order.stopped);
        let stride = bytes.len().min(MTU);
        let count = (bytes.len() / stride) as u16;
        let mut batch = match &order.pictures {
            // A challenge is the sole reply to an unconfirmed candidate.
            Some(p) if video && (p.confirmed || class == Class::Feedback) => {
                self.sealer.claim_for(&p.candidate, count)
            }
            _ => self.sealer.claim(count),
        }
        .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))?;
        let destination = batch.destination();
        let wire = (stride + network_pacing::overhead(destination.is_ipv6())) as u32;
        for packet in bytes.chunks_exact_mut(stride) {
            let class = if class == Class::Picture && packet[dg::HEADER_BYTES] == kind::PARITY {
                Class::Parity
            } else {
                class
            };
            order
                .budget
                .media(now, track, picture, class, wire, || batch.seal(packet))
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        }
        self.socket.send(destination, bytes, stride)?;
        Ok(())
    }
}

#[cfg(test)]
impl Output {
    #[cfg(target_os = "linux")]
    pub(super) fn high_guess(&self) {
        self.order.lock().unwrap().files.high = true;
    }
    pub(super) fn close_file_window(&self, closed: bool) {
        let mut order = self.order.lock().unwrap();
        order.files.closed = closed;
        if closed {
            order.budget.bulk_delayed(self.now());
        }
    }
    pub(super) fn model_path(&self, standing: bool) {
        let path = rubylight_wire::native_budget::Path {
            measured_bps: 80_000_000,
            delivery_bps: 80_000_000,
            rtt_us: 900,
            standing,
            ..Default::default()
        };
        self.order.lock().unwrap().budget.feedback(self.now(), path);
    }
}
