//! A stream's video or audio socket, which learns where the client listens from its pings.

use anyhow::Result;
use rubylight_wire::crypto;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::{
    cell::Cell,
    io::{self, ErrorKind, IoSlice},
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

/// The most packets that Linux splits one send into, on every version that can.
const SEGMENTS: usize = 64;
/// The most bytes one send may have, with room for the headers.
const SEND_BYTES: usize = 65_000;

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
    let _ = socket.set_send_buffer_size(4 << 20);
    let _ = socket.set_recv_buffer_size(1 << 20);
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// Waits until `descriptors` have something to read, or for `time`.
pub(crate) fn poll(descriptors: &mut [libc::pollfd], time: Duration) {
    let milliseconds = libc::c_int::try_from(time.as_millis()).unwrap_or(libc::c_int::MAX);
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
}

impl Media {
    pub(crate) fn new(socket: UdpSocket, ping: Ping) -> Self {
        Self {
            socket,
            ping,
            client: None,
            batches: Cell::new(true),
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
        let _ = patiently(|| self.socket.send_to(packet, client));
    }

    #[cfg(test)]
    pub(crate) fn batches(&self) -> bool {
        self.batches.get()
    }

    /// Sends what `batch` returned, with one call if the system can.
    pub(crate) fn send_all(&self, packets: &[Vec<u8>]) {
        let Some(client) = self.client else { return };
        if self.batches.get()
            && let [first, _, ..] = packets
            && let Ok(size) = u16::try_from(first.len())
        {
            let slices: Vec<_> = packets.iter().map(|packet| IoSlice::new(packet)).collect();
            let Err(error) = patiently(|| send_split(&self.socket, client, &slices, size)) else {
                return;
            };
            match error.raw_os_error() {
                // A full queue stays full for packets sent one by one.
                _ if error.kind() == ErrorKind::WouldBlock => return,
                Some(libc::EINVAL | libc::EIO | libc::EMSGSIZE | libc::EOPNOTSUPP) => {
                    tracing::warn!("sending packets one by one, which takes longer: {error}");
                    self.batches.set(false);
                }
                _ => {}
            }
        }
        for packet in packets {
            self.send(packet);
        }
    }
}

/// Tries again for a moment while the socket's queue is full.
fn patiently(mut send: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
    let began = Instant::now();
    loop {
        match send() {
            Err(error)
                if error.kind() == ErrorKind::WouldBlock
                    && began.elapsed() <= Duration::from_millis(5) =>
            {
                std::thread::sleep(Duration::from_micros(100));
            }
            result => return result,
        }
    }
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
