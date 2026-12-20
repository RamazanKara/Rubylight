//! A stream's video or audio socket, which learns where the client listens from its pings.

use anyhow::Result;
use rubylight_wire::crypto;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::{
    cell::{Cell, RefCell},
    io::{self, ErrorKind, IoSlice},
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

/// The most packets that Linux splits one send into, on every version that can.
const SEGMENTS: usize = 64;
/// The most bytes one send may have, with room for the headers.
const SEND_BYTES: usize = 65_000;

/// How long to pause before trying a full queue again. Polling for room would wake only once half
/// the send buffer has drained, far later than a batch fits again.
const SPIN: Duration = Duration::from_micros(100);
/// How long a single packet, such as audio, may wait for room.
const PACKET_WAIT: Duration = Duration::from_millis(5);
/// The shortest time between two reports of dropped packets.
const REPORT_EVERY: Duration = Duration::from_secs(1);

/// The secret a client repeats in its pings, handed to it over encrypted RTSP.
pub(crate) type Ping = [u8; 16];

/// A bound UDP socket with room for a burst of packets.
pub(crate) fn bind(address: IpAddr, port: u16) -> Result<UdpSocket> {
    let address = SocketAddr::new(address, port);
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    socket.bind(&address.into())?;
    // The system may give less; more only helps.
    let wanted = 4 << 20;
    if let Err(error) = socket.set_send_buffer_size(wanted) {
        tracing::warn!("could not enlarge the send buffer: {error}");
    }
    // Linux reports twice what it granted, for its own bookkeeping, and never above `wmem_max`.
    match socket.send_buffer_size() {
        Ok(granted) => tracing::info!(wanted, granted, "the send buffer of a stream socket"),
        Err(error) => tracing::warn!("could not read the send buffer size: {error}"),
    }
    let _ = socket.set_recv_buffer_size(1 << 20);
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// Waits until `descriptors` have something to read, or for `time`.
pub(crate) fn poll(descriptors: &mut [libc::pollfd], time: Duration) {
    // Rounded up, so a short wait is not a busy one.
    let milliseconds =
        libc::c_int::try_from(time.as_micros().div_ceil(1000)).unwrap_or(libc::c_int::MAX);
    let count = descriptors.len() as libc::nfds_t;
    // SAFETY: The pointer and count describe the slice. A failed wait is only a shorter one.
    unsafe { libc::poll(descriptors.as_mut_ptr(), count, milliseconds) };
}

pub(crate) fn readable(descriptor: &impl AsRawFd) -> libc::pollfd {
    libc::pollfd {
        fd: descriptor.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }
}

pub(crate) struct Media {
    socket: UdpSocket,
    ping: Ping,
    client: Option<SocketAddr>,
    /// Whether the system still takes several packets at once.
    batches: Cell<bool>,
    /// Packets dropped since the last report.
    dropped: Cell<usize>,
    /// What stopped the latest of them, if it was not a full queue.
    cause: RefCell<Option<String>>,
    reported: Cell<Option<Instant>>,
}

/// How long one frame's packets may wait for room in a full socket queue. Once a packet of the
/// frame is dropped the budget is exhausted: the frame's other packets get one try each and are
/// dropped if the queue is still full, so a stuck socket can't stall the stream.
pub(crate) struct Budget {
    deadline: Instant,
}

impl Budget {
    pub(crate) fn within(wait: Duration) -> Self {
        Self {
            deadline: Instant::now() + wait,
        }
    }

    fn exhaust(&mut self) {
        self.deadline = Instant::now();
    }
}

impl Media {
    pub(crate) fn new(socket: UdpSocket, ping: Ping) -> Self {
        Self {
            socket,
            ping,
            client: None,
            batches: Cell::new(true),
            dropped: Cell::new(0),
            cause: RefCell::new(None),
            reported: Cell::new(None),
        }
    }

    /// Reads the waiting pings. True once the client's address is known.
    pub(crate) fn learn(&mut self) -> bool {
        let mut datagram = [0; 64];
        // Bounded, so a flood can't hold up the stream.
        for _ in 0..64 {
            match self.socket.recv_from(&mut datagram) {
                Ok((length, from)) => {
                    let sent = datagram.get(..self.ping.len().min(length));
                    if sent.is_some_and(|sent| crypto::equal(sent, &self.ping))
                        && self.client.replace(from) != Some(from)
                    {
                        tracing::info!(%from, "the client listens here");
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                // Says that an earlier packet did not arrive.
                Err(_) => {}
            }
        }
        self.client.is_some()
    }

    pub(crate) fn wait(&self, time: Duration) {
        poll(&mut [readable(&self.socket)], time);
    }

    /// Sends one packet; like one lost on the way, a failed one is not sent again.
    pub(crate) fn send(&self, packet: &[u8]) {
        let Some(client) = self.client else { return };
        self.report_drops();
        self.send_one(packet, client, Instant::now() + PACKET_WAIT);
    }

    /// Sends one packet. Gives the error if it failed for a reason other than a full queue.
    fn send_one(
        &self,
        packet: &[u8],
        client: SocketAddr,
        deadline: Instant,
    ) -> Option<(io::ErrorKind, bool)> {
        let one = std::slice::from_ref(&packet);
        let sent = |_: &[&[u8]]| self.socket.send_to(packet, client).map(|_| 1);
        match deliver(one, deadline, sent, |time| self.wait_writable(time)) {
            Delivery::Done => None,
            Delivery::Dropped(count) => {
                self.note_drops(count, None);
                Some((ErrorKind::WouldBlock, true))
            }
            Delivery::Failed(error, lost) => {
                self.note_drops(lost.len(), Some(&error));
                Some((error.kind(), false))
            }
        }
    }

    /// Pauses briefly before a full queue is tried again, never past `time`.
    fn wait_writable(&self, time: Duration) {
        std::thread::sleep(time.min(SPIN));
    }

    /// Counts packets that were not sent, and says so at most once a second.
    fn note_drops(&self, count: usize, error: Option<&io::Error>) {
        self.dropped.set(self.dropped.get().saturating_add(count));
        if let Some(error) = error {
            *self.cause.borrow_mut() = Some(error.to_string());
        }
        self.report_drops();
    }

    /// Reports the drops not yet reported, once a second has passed since the last report.
    fn report_drops(&self) {
        if self.dropped.get() == 0
            || self
                .reported
                .get()
                .is_some_and(|at| at.elapsed() < REPORT_EVERY)
        {
            return;
        }
        let packets = self.dropped.replace(0);
        match self.cause.take() {
            Some(cause) => {
                tracing::warn!(packets, %cause, "dropped packets, which could not be sent")
            }
            None => tracing::warn!(
                packets,
                "dropped packets, because the socket's queue stayed full"
            ),
        }
        self.reported.set(Some(Instant::now()));
    }

    #[cfg(test)]
    pub(crate) fn batches(&self) -> bool {
        self.batches.get()
    }

    /// Sends what `batch` returned, with one call if the system can. A full queue is waited out
    /// while the frame's `budget` lasts, and only then are the packets that still have no room
    /// dropped, and so are the rest of the frame's that find the queue full.
    pub(crate) fn send_all(&self, packets: &[Vec<u8>], budget: &mut Budget) {
        let Some(client) = self.client else { return };
        self.report_drops();
        for chunk in packets.chunks(SEGMENTS) {
            let mut rest = chunk;
            let mut failed = None;
            if self.batches.get()
                && let [first, _, ..] = chunk
                && let Ok(size) = u16::try_from(first.len())
            {
                let mut slices = [IoSlice::new(&[]); SEGMENTS];
                for (slot, packet) in slices.iter_mut().zip(chunk) {
                    *slot = IoSlice::new(packet);
                }
                let chunk_slices = slices.get(..chunk.len()).unwrap_or(&[]);
                let send = |tail: &[Vec<u8>]| match tail {
                    [_, _, ..] => {
                        let tail = suffix(chunk_slices, tail.len());
                        send_split(&self.socket, client, tail, size).map(|_| tail.len())
                    }
                    [one] => self.socket.send_to(one, client).map(|_| 1),
                    [] => Ok(0),
                };
                match deliver(chunk, budget.deadline, send, |time| {
                    self.wait_writable(time)
                }) {
                    Delivery::Done => continue,
                    Delivery::Dropped(count) => {
                        budget.exhaust();
                        self.note_drops(count, None);
                        continue;
                    }
                    Delivery::Failed(error, tail) => {
                        if matches!(
                            error.raw_os_error(),
                            Some(libc::EINVAL | libc::EIO | libc::EMSGSIZE | libc::EOPNOTSUPP)
                        ) {
                            tracing::warn!(
                                "sending packets one by one, which takes longer: {error}"
                            );
                            self.batches.set(false);
                        }
                        failed = Some(error.kind());
                        rest = tail;
                    }
                }
            }
            for (index, packet) in rest.iter().enumerate() {
                match self.send_one(packet, client, budget.deadline) {
                    None => {}
                    Some((_, true)) => budget.exhaust(),
                    // The same failure again means the others would fail too.
                    Some((kind, false)) if failed == Some(kind) => {
                        let left = rest.len() - index - 1;
                        self.note_drops(left, None);
                        break;
                    }
                    Some((kind, false)) => failed = Some(kind),
                }
            }
        }
    }
}

/// How `deliver` ended.
#[derive(Debug)]
enum Delivery<'a, T> {
    Done,
    /// This many packets found no room before the deadline.
    Dropped(usize),
    /// The send failed for another reason; these packets are not sent.
    Failed(io::Error, &'a [T]),
}

/// The last `len` of `all`, which are the ones not yet sent.
fn suffix<T>(all: &[T], len: usize) -> &[T] {
    all.get(all.len().saturating_sub(len)..).unwrap_or(&[])
}

/// What is left of `packets` once `taken` of them are sent.
fn unsent<T>(packets: &[T], taken: usize) -> &[T] {
    packets.get(taken..).unwrap_or(&[])
}

/// Calls `send` with what is left of `packets` until all are sent. It returns how many it took.
/// While the queue is full, `wait` gets the time left, and once the deadline passes the rest is
/// dropped. The first attempt is made at once, so there is no delay when the queue has room.
fn deliver<'a, T>(
    packets: &'a [T],
    deadline: Instant,
    mut send: impl FnMut(&[T]) -> io::Result<usize>,
    mut wait: impl FnMut(Duration),
) -> Delivery<'a, T> {
    let mut rest = packets;
    while !rest.is_empty() {
        match send(rest) {
            Ok(0) => return Delivery::Failed(ErrorKind::WriteZero.into(), rest),
            Ok(taken) => rest = unsent(rest, taken),
            Err(error) if error.kind() == ErrorKind::Interrupted => {
                if Instant::now() >= deadline {
                    return Delivery::Dropped(rest.len());
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Delivery::Dropped(rest.len());
                }
                wait(left);
            }
            Err(error) => return Delivery::Failed(error, rest),
        }
    }
    Delivery::Done
}

/// Splits off the packets to send together: at least one, of about `limit` bytes at most. All are
/// as large as the first, except that the last may be smaller, as the system asks.
pub(crate) fn batch(packets: &[Vec<u8>], limit: usize) -> (&[Vec<u8>], &[Vec<u8>]) {
    let size = packets.first().map_or(0, Vec::len);
    let most = (limit.min(SEND_BYTES) / size.max(1)).clamp(1, SEGMENTS);
    let equal = packets
        .iter()
        .take(most)
        .take_while(|packet| packet.len() == size)
        .count();
    let smaller = packets
        .get(equal)
        .is_some_and(|packet| equal < most && (1..size).contains(&packet.len()));
    packets
        .split_at_checked(equal + usize::from(smaller))
        .unwrap_or((packets, &[]))
}

/// Sends `packets` as one buffer that the system, or the network card, splits every `size` bytes.
fn send_split(
    socket: &UdpSocket,
    to: SocketAddr,
    packets: &[IoSlice<'_>],
    size: u16,
) -> io::Result<usize> {
    const DATA: libc::c_uint = size_of::<u16>() as libc::c_uint;
    // SAFETY: Only computes a size.
    const SPACE: usize = unsafe { libc::CMSG_SPACE(DATA) } as usize;
    /// Aligned like the header that goes into it.
    #[repr(C)]
    union Control {
        _header: libc::cmsghdr,
        bytes: [u8; SPACE],
    }
    let mut control = Control { bytes: [0; SPACE] };
    let to = SockAddr::from(to);
    // SAFETY: The structure holds only integers and pointers, which may be zero.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_name = to.as_ptr().cast_mut().cast();
    message.msg_namelen = to.len();
    message.msg_iov = packets.as_ptr().cast_mut().cast();
    message.msg_iovlen = packets.len() as _;
    message.msg_control = (&raw mut control).cast();
    message.msg_controllen = SPACE as _;
    // SAFETY: `control` is aligned and has room for one header with its data, so the first header
    // is there. `IoSlice` is laid out like `iovec`, and the call changes neither the address nor
    // the packets, which outlive it.
    let sent = unsafe {
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_UDP;
        (*header).cmsg_type = libc::UDP_SEGMENT;
        (*header).cmsg_len = libc::CMSG_LEN(DATA) as _;
        libc::CMSG_DATA(header).cast::<u16>().write_unaligned(size);
        libc::sendmsg(socket.as_raw_fd(), &raw const message, 0)
    };
    usize::try_from(sent).map_err(|_| io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// What the fake socket does on one send.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// Takes up to this many of the packets offered.
        Take(usize),
        Full,
        Fail(ErrorKind),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (1_usize..70).prop_map(Step::Take),
            Just(Step::Full),
            Just(Step::Fail(ErrorKind::PermissionDenied)),
        ]
    }

    proptest! {
        /// However the queue fills up, sends fail or the deadline passes, the packets that reach
        /// the socket are a prefix of those given, in order, each once, and everything else is
        /// accounted for: dropped, or handed back as the unsent tail.
        #[test]
        fn every_packet_is_sent_dropped_or_handed_back(
            count in 0_usize..200,
            script in proptest::collection::vec(step(), 0..80),
            expired in any::<bool>(),
        ) {
            let packets: Vec<usize> = (0..count).collect();
            let mut script = script.into_iter();
            let mut wire = Vec::new();
            let deadline = if expired {
                Instant::now()
            } else {
                Instant::now() + Duration::from_secs(3600)
            };
            let result = deliver(
                &packets,
                deadline,
                |rest| match script.next() {
                    Some(Step::Full) => Err(ErrorKind::WouldBlock.into()),
                    Some(Step::Fail(kind)) => Err(kind.into()),
                    Some(Step::Take(most)) => {
                        let taken = most.min(rest.len());
                        wire.extend_from_slice(rest.get(..taken).unwrap_or(&[]));
                        Ok(taken)
                    }
                    None => {
                        wire.extend_from_slice(rest);
                        Ok(rest.len())
                    }
                },
                |_| {},
            );
            match result {
                Delivery::Done => prop_assert_eq!(&wire, &packets),
                Delivery::Dropped(lost) => {
                    prop_assert_eq!(wire.as_slice(), packets.get(..wire.len()).unwrap_or(&[]));
                    prop_assert_eq!(wire.len() + lost, packets.len());
                }
                Delivery::Failed(_, tail) => {
                    wire.extend_from_slice(tail);
                    prop_assert_eq!(&wire, &packets);
                    prop_assert_eq!(suffix(&packets, tail.len()), tail);
                }
            }
        }
    }
}
