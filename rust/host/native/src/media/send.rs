//! One turn per batch, one packet for sound or metadata. Producers keep
//! their own buffers, including while waiting for the pacer outside the lock.
pub(super) mod files;
mod path;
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
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering, fence},
    },
    time::{Duration, Instant},
};

/// Never more than one 64 KiB UDP segmentation request.
pub(super) const BATCH: usize = 65507 / MTU;

/// True only for native IPv6 destinations (IPv4-mapped `[::ffff:a.b.c.d]`
/// leaves a dual-stack socket as IPv4 on the wire).
pub(super) fn is_ipv6_wire(addr: SocketAddr) -> bool {
    addr.ip().to_canonical().is_ipv6()
}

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
        refused: &mut Option<(SocketAddr, Instant)>,
    ) -> io::Result<()> {
        let segments = if refused.is_some_and(|(peer, at)| {
            peer == destination && at.elapsed() < butterpollo_stream::network::UNSEGMENTED_FOR
        }) {
            1
        } else {
            self.state.max_gso_segments().clamp(1, BATCH)
        };
        for contents in bytes.chunks(stride * segments) {
            let tx = Transmit {
                destination,
                ecn: None,
                contents,
                segment_size: (contents.len() > stride).then_some(stride),
                src_ip: None,
            };
            if let Err(error) = self.state.try_send((&self.udp).into(), &tx)
                && fallback(error, contents, stride, |packet| {
                    self.udp.send_to(packet, destination).map(|_| ())
                })?
            {
                *refused = Some((destination, Instant::now()));
            }
        }
        Ok(())
    }
}

/// Return true when the route refused segmentation. Under local socket
/// pressure, give each smaller datagram its own chance to get through.
fn fallback(
    error: io::Error,
    contents: &[u8],
    stride: usize,
    mut send: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<bool> {
    use butterpollo_stream::network::{SegmentedFailure, datagram_lost, segmented_failure};
    if contents.len() <= stride {
        return if datagram_lost(&error) {
            Ok(false)
        } else {
            Err(error)
        };
    }
    let disable = match segmented_failure(&error) {
        SegmentedFailure::DisableOffload => true,
        SegmentedFailure::FallbackDatagrams => false,
        SegmentedFailure::DropBatch => return Ok(false),
        SegmentedFailure::Fatal => return Err(error),
    };
    for packet in contents.chunks(stride) {
        if let Err(error) = send(packet)
            && !datagram_lost(&error)
        {
            return Err(error);
        }
    }
    Ok(disable)
}

struct Order {
    #[cfg(test)]
    batches: [usize; 2],
    winner: Option<Class>,
    refused: Option<(SocketAddr, Instant)>,
    link: Option<std::sync::Weak<super::Link>>,
    budget: Budget,
    paths: path::Paths,
    settings: Option<(u32, Duration)>,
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
    Class::Feedback,
    Class::Sound,
    Class::Metadata,
    Class::Haptics,
    Class::Resend,
    Class::Picture,
    Class::Parity,
];

/// Lock-free single-writer seqlock for the proven peer address, read on every
/// incoming datagram without taking a lock or allocating.
struct PeerAddr {
    seq: AtomicU64,
    words: [AtomicU64; 4],
}

impl PeerAddr {
    fn new(addr: SocketAddr) -> Self {
        Self {
            seq: AtomicU64::new(0),
            words: Self::encode(addr).map(AtomicU64::new),
        }
    }

    fn encode(addr: SocketAddr) -> [u64; 4] {
        match addr {
            SocketAddr::V4(v4) => [u64::from(u32::from(*v4.ip())), 0, u64::from(v4.port()), 0],
            SocketAddr::V6(v6) => {
                let bytes = v6.ip().octets();
                [
                    u64::from_ne_bytes(bytes[..8].try_into().unwrap()),
                    u64::from_ne_bytes(bytes[8..].try_into().unwrap()),
                    (1u64 << 63) | (u64::from(v6.scope_id()) << 16) | u64::from(v6.port()),
                    u64::from(v6.flowinfo()),
                ]
            }
        }
    }

    fn decode(words: [u64; 4]) -> SocketAddr {
        let port = words[2] as u16;
        if (words[2] >> 63) == 0 {
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(words[0] as u32), port))
        } else {
            let mut bytes = [0u8; 16];
            bytes[..8].copy_from_slice(&words[0].to_ne_bytes());
            bytes[8..].copy_from_slice(&words[1].to_ne_bytes());
            let scope = ((words[2] >> 16) & 0xffff_ffff) as u32;
            let flow = words[3] as u32;
            SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(bytes), port, flow, scope))
        }
    }

    fn load(&self) -> SocketAddr {
        loop {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let words = [
                self.words[0].load(Ordering::Relaxed),
                self.words[1].load(Ordering::Relaxed),
                self.words[2].load(Ordering::Relaxed),
                self.words[3].load(Ordering::Relaxed),
            ];
            fence(Ordering::Acquire);
            if s1 == self.seq.load(Ordering::Relaxed) {
                return Self::decode(words);
            }
        }
    }

    /// Writers must be serialized (always called under `Output::order`).
    fn store(&self, addr: SocketAddr) {
        let encoded = Self::encode(addr);
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, value) in self.words.iter().zip(encoded) {
            slot.store(value, Ordering::Relaxed);
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }
}

pub(super) struct Output {
    peer: PeerAddr,
    pub start: Instant,
    pub picture_path: AtomicUsize,
    socket: Arc<Socket>,
    sealer: Sealer,
    order: Mutex<Order>,
    heads: [AtomicUsize; CLASSES.len()],
    changed: Condvar,
    quic_bytes: AtomicUsize,
}

impl Output {
    pub fn new(socket: Arc<Socket>, peer: SocketAddr, sealer: Sealer) -> Self {
        Self {
            socket,
            peer: PeerAddr::new(peer),
            start: Instant::now(),
            picture_path: Default::default(),
            sealer,
            order: Mutex::new(Order {
                #[cfg(test)]
                batches: [0; 2],
                winner: None,
                refused: None,
                link: None,
                budget: Budget::default(),
                paths: Default::default(),
                settings: None,
                reports: Reports::default(),
                files: Default::default(),
                stopped: false,
                window: None,
                playing: false,
            }),
            heads: Default::default(),
            changed: Condvar::new(),
            quic_bytes: AtomicUsize::new(0),
        }
    }

    pub fn bind(&self, link: &Arc<super::Link>) {
        let mut order = self.order.lock().unwrap();
        order.link = Some(Arc::downgrade(link));
        order.window = Some(link.window.clone());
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
        budget.receiver(buffer_kib, order.paths.pictures.is_some());
        order.budget = budget;
        order.reports = reports;
        order.settings = Some((rate_kbps, period));
        order.files = Default::default();
        order.playing = true;
        order.refresh(self.now());
    }

    pub fn set_bitrate(&self, rate_kbps: u32) {
        let mut order = self.order.lock().unwrap();
        if let Some((_, period)) = order.settings {
            order.settings = Some((rate_kbps, period));
        }
        order.reports.set_bitrate(rate_kbps);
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

    /// One grant stays with its producer, even if a waiting picture becomes
    /// overdue before that producer runs. Only the media workers and the blocking receive worker wait here.
    fn turn<T>(&self, class: Class, send: impl FnOnce(&mut Order, u64) -> T) -> T {
        let head = CLASSES
            .iter()
            .position(|&c| c == class)
            .map(|i| &self.heads[i]);
        if let Some(head) = head {
            head.fetch_add(1, Ordering::SeqCst);
        }
        let mut order = self.order.lock().unwrap();
        if let Some(head) = head {
            while !order.stopped {
                if order.winner.is_none() {
                    let ready = CLASSES
                        .into_iter()
                        .zip(&self.heads)
                        .filter_map(|(c, n)| (n.load(Ordering::SeqCst) > 0).then_some(c));
                    order.winner = Some(
                        order
                            .budget
                            .grant(self.now(), 0, ready)
                            .expect("a foreground head")
                            .class,
                    );
                    self.changed.notify_all();
                }
                if order.winner == Some(class) {
                    order.winner = None;
                    break;
                }
                order = self
                    .changed
                    .wait_timeout(order, Duration::from_millis(1))
                    .unwrap()
                    .0;
            }
            head.fetch_sub(1, Ordering::SeqCst);
        }
        let result = send(&mut order, self.now());
        self.charge_quic(&mut order);
        self.changed.notify_all();
        result
    }

    fn charge_quic(&self, order: &mut Order) {
        let bytes = self.quic_bytes.swap(0, Ordering::Relaxed);
        if bytes != 0 {
            let now = self.now();
            let extra = order.files.unpaid(now, bytes as u64);
            if extra != 0 {
                order.budget.quic_sent(now, Class::Urgent, extra as u32);
            }
            order.refresh(now);
        }
    }

    /// The endpoint driver never queues behind a media batch. When a
    /// producer holds the budget it picks up this charge on its way out.
    pub fn quic(&self, socket: &dyn AsyncUdpSocket, tx: &Transmit<'_>) -> io::Result<()> {
        socket.try_send(tx)?;
        let len = tx.contents.len();
        let n = len.div_ceil(tx.segment_size.unwrap_or(len).max(1));
        let bytes = len + n * network_pacing::overhead(is_ipv6_wire(tx.destination));
        self.note_quic(bytes);
        Ok(())
    }

    fn note_quic(&self, bytes: usize) {
        self.quic_bytes.fetch_add(bytes, Ordering::Relaxed);
        if let Ok(mut order) = self.order.try_lock() {
            self.charge_quic(&mut order);
        }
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
        // Check after winning the turn. Even producers already waiting here
        // must not send a second batch on either socket after a stop.
        if let Some(link) = &order.link {
            ensure!(link.upgrade().is_some_and(|link| link.may_send()));
        }
        let stride = bytes.len().min(MTU);
        let count = (bytes.len() / stride) as u16;
        let mut batch = match &order.paths.pictures {
            Some(p) if video => self.sealer.claim_for(p, count),
            _ => self.sealer.claim(count),
        }
        .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))?;
        let destination = batch.destination();
        let wire = (stride + network_pacing::overhead(is_ipv6_wire(destination))) as u32;
        let result = if matches!(class, Class::Picture | Class::Parity) {
            let packets = bytes.chunks_exact_mut(stride).map(|packet| {
                let kind = if packet[dg::HEADER_BYTES] == kind::PARITY {
                    Class::Parity
                } else {
                    class
                };
                batch.seal(packet).map(|sequence| (kind, sequence))
            });
            order
                .budget
                .picture_batch(now, track, picture, wire, packets)
        } else {
            debug_assert_eq!(count, 1);
            order
                .budget
                .media(now, track, picture, class, wire, || batch.seal(bytes))
                .map(|_| ())
        };
        result.map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        self.socket
            .send(destination, bytes, stride, &mut order.refused)?;
        #[cfg(test)]
        {
            order.batches[usize::from(destination != self.peer())] += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
impl Output {
    pub(super) fn with_picture_turn(&self, check: impl FnOnce()) {
        // A sender stalled in a picture syscall may hold the turn indefinitely.
        std::thread::scope(|scope| {
            let (ready, wait) = std::sync::mpsc::channel();
            let (finish, done) = std::sync::mpsc::channel();
            let worker = scope.spawn(move || {
                let _turn = self.order.lock().unwrap();
                ready.send(()).unwrap();
                done.recv_timeout(Duration::from_secs(2)).is_ok()
            });
            wait.recv().unwrap();
            check();
            let _ = finish.send(());
            assert!(
                worker.join().unwrap(),
                "control worker waited for a picture"
            );
        });
    }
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
    pub(super) fn batches(&self) -> [usize; 2] {
        self.order.lock().unwrap().batches
    }

    pub(crate) fn configured_bitrate_kbps(&self) -> Option<u32> {
        self.order.lock().unwrap().settings.map(|(kbps, _)| kbps)
    }

    pub(crate) fn report_max_kbps(&self) -> Option<u32> {
        self.order
            .lock()
            .unwrap()
            .reports
            .max_bps()
            .map(|bps| (bps / 1000) as u32)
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

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_wire::{
        aead_media::{MediaSuite, StreamRole},
        native_media::{Zeroizing, connection},
    };
    use std::{sync::mpsc, thread};

    fn output() -> Arc<Output> {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let peer = socket.local_addr().unwrap();
        let (seal, _) = connection(
            Zeroizing::new([2; 32]),
            MediaSuite::Aes128Gcm,
            StreamRole::Host,
            peer,
        );
        Arc::new(Output::new(Socket::new(socket).unwrap(), peer, seal))
    }

    #[test]
    fn native_stream_recheck_emsgsize_gso_fallback_repro() {
        let too_large = if cfg!(windows) {
            10040
        } else if cfg!(target_os = "macos") {
            40
        } else {
            90
        };
        for error in [
            io::Error::from_raw_os_error(too_large),
            io::ErrorKind::WouldBlock.into(),
        ] {
            let mut sent = 0;
            let rejected = error.raw_os_error().is_some();
            let disable = fallback(error, &[0; 8], 4, |packet| {
                assert_eq!(packet.len(), 4);
                sent += 1;
                if sent == 1 {
                    Err(io::ErrorKind::WouldBlock.into())
                } else {
                    Ok(())
                }
            })
            .unwrap();
            assert_eq!(sent, 2);
            assert_eq!(disable, rejected);
        }
    }

    #[test]
    fn native_stream_recheck_resend_bypasses_sound_winner_repro() {
        // A higher-priority report arriving after a grant also waits for
        // its winner. New grants rank feedback above sound and resends below.
        for class in [Class::Resend, Class::Feedback] {
            let out = output();
            out.order.lock().unwrap().winner = Some(Class::Sound);
            let (done, rx) = mpsc::channel();
            let worker = out.clone();
            let sender = thread::spawn(move || {
                worker.turn(class, |_, _| done.send(()).unwrap());
            });
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            out.turn(Class::Sound, |_, _| assert!(rx.try_recv().is_err()));
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            sender.join().unwrap();
        }
    }

    #[test]
    fn native_stream_datagram_loss_does_not_end_the_worker() {
        use io::ErrorKind::{Unsupported, WouldBlock};
        let offload = || io::Error::from(Unsupported);
        for lost in [
            io::Error::from(WouldBlock),
            io::Error::from_raw_os_error(if cfg!(windows) {
                10051
            } else if cfg!(target_os = "macos") {
                51
            } else {
                101
            }),
        ] {
            let same = || {
                lost.raw_os_error().map_or_else(
                    || io::Error::from(lost.kind()),
                    io::Error::from_raw_os_error,
                )
            };
            if lost.kind() != WouldBlock {
                fallback(same(), &[0; 8], 4, |_| panic!("do not retry a lost route")).unwrap();
            }
            fallback(same(), &[0; 4], 4, |_| unreachable!()).unwrap();
            fallback(offload(), &[0; 8], 4, |_| Err(same())).unwrap();
        }
        assert!(fallback(offload(), &[0; 8], 4, |_| Err(offload())).is_err());
        assert!(fallback(offload(), &[0; 4], 4, |_| unreachable!()).is_err());
    }

    #[test]
    fn native_stream_repro_output_turn_deadlock() {
        let out = output();
        let (done, rx) = mpsc::channel();
        // Sound has presented its head but is preempted before taking the
        // lock. Picture picks it, then becomes overdue while it is away.
        let sound = &out.heads[CLASSES.iter().position(|&c| c == Class::Sound).unwrap()];
        sound.fetch_add(1, Ordering::SeqCst);
        let guard = out.order.lock().unwrap();
        let worker = out.clone();
        let report = done.clone();
        let picture = thread::spawn(move || {
            worker.turn(Class::Picture, |_, _| report.send(Class::Picture).unwrap());
        });
        let (order, _) = out
            .changed
            .wait_timeout_while(guard, Duration::from_secs(2), |order| {
                order.winner.is_none()
            })
            .unwrap();
        assert_eq!(order.winner, Some(Class::Sound));
        thread::sleep(Duration::from_millis(3));
        // Even while a worker holds the order lock, Quinn must progress.
        let driver = out.clone();
        let report = done.clone();
        let urgent = thread::spawn(move || {
            driver.note_quic(100);
            report.send(Class::Urgent).unwrap();
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Class::Urgent
        );
        sound.fetch_sub(1, Ordering::SeqCst);
        drop(order);
        out.turn(Class::Sound, |_, _| done.send(Class::Sound).unwrap());
        for class in [Class::Sound, Class::Picture] {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), class);
        }
        urgent.join().unwrap();
        picture.join().unwrap();
        assert_eq!(out.quic_bytes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn native_stream_overdue_picture_goes_before_more_sound() {
        let out = output();
        let classes = [Class::Sound, Class::Picture];
        let first = out
            .order
            .lock()
            .unwrap()
            .budget
            .grant(0, 0, classes)
            .unwrap();
        assert_eq!(first.class, Class::Sound);
        thread::sleep(Duration::from_millis(3));
        // Both workers have work again, and sound takes the lock first.
        let picture = &out.heads[CLASSES.iter().position(|&c| c == Class::Picture).unwrap()];
        picture.fetch_add(1, Ordering::SeqCst);
        let guard = out.order.lock().unwrap();
        let worker = out.clone();
        let (done, rx) = mpsc::channel();
        let sound = thread::spawn(move || {
            worker.turn(Class::Sound, |_, _| done.send(()).unwrap());
        });
        let (order, _) = out
            .changed
            .wait_timeout_while(guard, Duration::from_secs(2), |order| {
                order.winner.is_none()
            })
            .unwrap();
        assert_eq!(order.winner, Some(Class::Picture));
        picture.fetch_sub(1, Ordering::SeqCst);
        drop(order);
        out.turn(Class::Picture, |_, _| assert!(rx.try_recv().is_err()));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        sound.join().unwrap();
    }

    #[test]
    fn native_stream_concurrent_media_and_driver_make_progress() {
        let out = output();
        let (done, rx) = mpsc::channel();
        let classes = [
            Class::Picture,
            Class::Parity,
            Class::Sound,
            Class::Urgent,
            Class::Feedback,
            Class::Resend,
            Class::Metadata,
            Class::Haptics,
        ];
        let start = Arc::new(std::sync::Barrier::new(classes.len()));
        let mut threads = Vec::new();
        for class in classes {
            let (out, done, start) = (out.clone(), done.clone(), start.clone());
            threads.push(thread::spawn(move || {
                start.wait();
                for _ in 0..256 {
                    if class == Class::Urgent {
                        out.note_quic(16);
                    } else {
                        out.turn(class, |_, _| ());
                    }
                }
                done.send(()).unwrap();
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        for _ in &threads {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn review_m7_ipv4_mapped_ipv6_uses_ipv4_overhead() {
        use rubylight_native::quinn::{UdpPoller, udp::RecvMeta};
        use std::{
            io::IoSliceMut,
            pin::Pin,
            task::{Context, Poll},
        };
        #[derive(Debug)]
        struct NoopSocket;
        impl AsyncUdpSocket for NoopSocket {
            fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
                unreachable!("NoopSocket only tests try_send")
            }
            fn try_send(&self, _transmit: &Transmit<'_>) -> io::Result<()> {
                Ok(())
            }
            fn poll_recv(
                &self,
                _cx: &mut Context<'_>,
                _bufs: &mut [IoSliceMut<'_>],
                _meta: &mut [RecvMeta],
            ) -> Poll<io::Result<usize>> {
                Poll::Pending
            }
            fn local_addr(&self) -> io::Result<SocketAddr> {
                Err(io::ErrorKind::Unsupported.into())
            }
        }
        let v4: SocketAddr = "127.0.0.1:9999".parse().unwrap();
        let v4_mapped: SocketAddr = "[::ffff:127.0.0.1]:9999".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:9999".parse().unwrap();
        assert!(!is_ipv6_wire(v4));
        assert!(!is_ipv6_wire(v4_mapped));
        assert!(is_ipv6_wire(v6));

        let out = output();
        let payload = [0u8; 100];
        let tx = Transmit {
            destination: v4_mapped,
            ecn: None,
            contents: &payload,
            segment_size: None,
            src_ip: None,
        };
        let _guard = out.order.lock().unwrap();
        out.quic(&NoopSocket, &tx).unwrap();
        assert_eq!(
            out.quic_bytes.swap(0, Ordering::Relaxed),
            payload.len() + network_pacing::overhead(false),
            "IPv4-mapped IPv6 address must use IPv4 overhead (28 B), not IPv6 (48 B)"
        );
    }

    #[test]
    fn review_l2_peer_addr_seqlock_roundtrip_and_concurrency() {
        let v4 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 42), 51234));
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 1, 2, 3, 4),
            61234,
            0x12345,
            9,
        ));
        let cell = Arc::new(PeerAddr::new(v4));
        assert_eq!(cell.load(), v4);
        cell.store(v6);
        assert_eq!(cell.load(), v6);
        let reader = cell.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = stop.clone();
        let t = thread::spawn(move || {
            let mut reads = 0usize;
            while !done.load(Ordering::Relaxed) || reads < 1000 {
                let addr = reader.load();
                assert!(addr == v4 || addr == v6, "torn read: {addr:?}");
                reads += 1;
            }
        });
        for i in 0..2000 {
            cell.store(if i % 2 == 0 { v4 } else { v6 });
        }
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    }
}
