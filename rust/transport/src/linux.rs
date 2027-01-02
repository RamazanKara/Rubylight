//! Native Unix datagrams. Cached control buffers go directly to sendmsg and
//! sendmmsg. No per-packet translation, extra copy, or heap allocation.
use crate::error::Code;
pub(super) use std::os::fd::RawFd as RawSocket;
use std::{
    io::{self, IoSlice},
    mem::size_of,
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

#[inline]
pub(super) fn raw(socket: &UdpSocket) -> RawSocket {
    socket.as_raw_fd()
}

fn option(socket: &UdpSocket, level: i32, key: i32, value: i32) -> io::Result<()> {
    // SAFETY: the option is an integer and the open socket and value outlive the call.
    if unsafe {
        libc::setsockopt(
            raw(socket),
            level,
            key,
            (&raw const value).cast(),
            size_of::<i32>() as _,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
pub(super) fn set_dont_fragment(socket: &UdpSocket, enabled: bool) -> anyhow::Result<()> {
    // Darwin netinet6/in6.h, not yet exported by libc.
    const IPV6_DONTFRAG: i32 = 62;
    if socket.local_addr()?.is_ipv6() {
        option(socket, libc::IPPROTO_IPV6, IPV6_DONTFRAG, enabled.into())?;
    } else {
        option(socket, libc::IPPROTO_IP, libc::IP_DONTFRAG, enabled.into())?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn set_dont_fragment(socket: &UdpSocket, enabled: bool) -> anyhow::Result<()> {
    let v4 = if enabled {
        libc::IP_PMTUDISC_DO
    } else {
        libc::IP_PMTUDISC_WANT
    };
    option(socket, libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, v4)?;
    if socket.local_addr()?.is_ipv6() {
        let v6 = if enabled {
            libc::IPV6_PMTUDISC_DO
        } else {
            libc::IPV6_PMTUDISC_WANT
        };
        option(socket, libc::IPPROTO_IPV6, libc::IPV6_MTU_DISCOVER, v6)?;
    }
    Ok(())
}

pub(super) fn routed_source(_: RawSocket, peer: SocketAddr) -> io::Result<IpAddr> {
    // A connected UDP socket exposes the route without sending any traffic.
    let peer = socket2::SockAddr::from(peer);
    let probe = socket2::Socket::new(peer.domain(), socket2::Type::DGRAM, None)?;
    probe.connect(&peer)?;
    probe
        .local_addr()?
        .as_socket()
        .map(|addr| addr.ip().to_canonical())
        .ok_or_else(|| io::Error::other("no local IP address for the route"))
}

fn poll(entries: &mut [libc::pollfd], timeout_ms: i32) -> io::Result<()> {
    let end = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
    let mut left = timeout_ms;
    loop {
        // SAFETY: all entries are initialized and exclusively borrowed until poll returns.
        if unsafe { libc::poll(entries.as_mut_ptr(), entries.len() as _, left) } >= 0 {
            if entries
                .iter()
                .any(|entry| entry.revents & libc::POLLNVAL != 0)
            {
                return Err(io::Error::from_raw_os_error(libc::ENOTSOCK));
            }
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
        if let Some(end) = end {
            left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
        }
    }
}

pub(super) fn poll_readable<const N: usize>(
    sockets: [RawSocket; N],
    timeout_ms: i32,
) -> io::Result<[bool; N]> {
    let mut entries = sockets.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    poll(&mut entries, timeout_ms)?;
    Ok(entries.map(|entry| entry.revents != 0))
}

pub(super) fn poll_writable(socket: &UdpSocket, timeout_ms: i32) -> bool {
    let mut entries = [libc::pollfd {
        fd: raw(socket),
        events: libc::POLLOUT,
        revents: 0,
    }];
    poll(&mut entries, timeout_ms).is_ok() && entries[0].revents & libc::POLLOUT != 0
}

#[repr(C, align(8))]
pub(super) struct Ancillary {
    bytes: [u8; 64],
    len: usize,
}

impl Default for Ancillary {
    fn default() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
        }
    }
}

impl Ancillary {
    /// Linux UDP_SEGMENT takes a native-endian u16, IP_PKTINFO an in_pktinfo
    /// with the local source in ipi_spec_dst.
    #[cfg(target_os = "linux")]
    pub(super) fn segment(&mut self, size: u32) {
        self.push(libc::IPPROTO_UDP, libc::UDP_SEGMENT, size as u16);
    }

    pub(super) fn source(&mut self, source: IpAddr) {
        match source.to_canonical() {
            IpAddr::V4(ip) => self.push(
                libc::IPPROTO_IP,
                libc::IP_PKTINFO,
                libc::in_pktinfo {
                    ipi_ifindex: 0,
                    ipi_spec_dst: libc::in_addr {
                        s_addr: u32::from_ne_bytes(ip.octets()),
                    },
                    ipi_addr: libc::in_addr { s_addr: 0 },
                },
            ),
            IpAddr::V6(ip) => self.push(
                libc::IPPROTO_IPV6,
                libc::IPV6_PKTINFO,
                libc::in6_pktinfo {
                    ipi6_ifindex: 0,
                    ipi6_addr: libc::in6_addr {
                        s6_addr: ip.octets(),
                    },
                },
            ),
        }
    }

    fn push<T: Copy>(&mut self, level: i32, kind: i32, value: T) {
        let size = size_of::<T>() as u32;
        // SAFETY: only the fixed-size Linux options above reach this method.
        let space = unsafe { libc::CMSG_SPACE(size) } as usize;
        assert!(self.len + space <= self.bytes.len());
        // SAFETY: the aligned buffer holds this entire header and payload,
        // starting after the last padded option. Existing bytes are zeroed.
        unsafe {
            let at = self
                .bytes
                .as_mut_ptr()
                .add(self.len)
                .cast::<libc::cmsghdr>();
            (*at).cmsg_len = libc::CMSG_LEN(size) as _;
            (*at).cmsg_level = level;
            (*at).cmsg_type = kind;
            libc::CMSG_DATA(at).cast::<T>().write_unaligned(value);
        }
        self.len += space;
    }
}

// Once Darwin caches a route, IP_PKTINFO can accept a source even after
// that address is gone. Verify each IPv4 pin locally, amortized over the
// same interval as the receiver's route check.
#[cfg(target_os = "macos")]
pub(super) fn check_source(ip: IpAddr) -> Result<(), Code> {
    use std::cell::Cell;
    thread_local! {
        static VERIFIED: Cell<Option<(IpAddr, Instant)>> = const { Cell::new(None) };
    }
    let ip = ip.to_canonical();
    if ip.is_ipv4()
        && !VERIFIED
            .get()
            .is_some_and(|(last, at)| ip == last && at.elapsed() < crate::reply::ROUTE_CHECK)
    {
        UdpSocket::bind((ip, 0))
            .map_err(|e| Code(e.raw_os_error().unwrap_or(libc::EADDRNOTAVAIL)))?;
        VERIFIED.set(Some((ip, Instant::now())));
    }
    Ok(())
}

pub(super) fn send_message(
    socket: &UdpSocket,
    buffers: &[IoSlice<'_>],
    peer: &socket2::SockAddr,
    control: &Ancillary,
) -> Result<usize, Code> {
    // SAFETY: zero is a valid initial value for every field in msghdr.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_name = peer.as_ptr().cast_mut().cast();
    header.msg_namelen = peer.len();
    header.msg_iov = buffers.as_ptr().cast_mut().cast();
    header.msg_iovlen = buffers.len() as _;
    header.msg_control = control.bytes.as_ptr().cast_mut().cast();
    header.msg_controllen = control.len as _;
    loop {
        // SAFETY: IoSlice is ABI-compatible with iovec. The kernel only
        // reads these buffers, all borrowed for this synchronous call.
        let sent = unsafe {
            libc::sendmsg(
                raw(socket),
                &header,
                libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
            )
        };
        if sent >= 0 {
            return Ok(sent as usize);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(Code(error.raw_os_error().unwrap_or(libc::EINVAL)));
        }
    }
}

/// Only retire the prefix actually submitted. Retry or report the first
/// unsent datagram using the remaining budget of this same frame.
#[cfg(target_os = "linux")]
pub(super) fn send_many<'a>(
    socket: &UdpSocket,
    peer: SocketAddr,
    source: Option<IpAddr>,
    packets: impl Iterator<Item = &'a [u8]>,
) -> usize {
    let peer = socket2::SockAddr::from(peer);
    let mut control = Ancillary::default();
    use std::mem::MaybeUninit;
    let mut vectors = [MaybeUninit::<libc::iovec>::uninit(); 64];
    let mut messages = [MaybeUninit::<libc::mmsghdr>::uninit(); 64];
    // SAFETY: zero is a valid initial value for every field in mmsghdr.
    let mut message: libc::mmsghdr = unsafe { std::mem::zeroed() };
    message.msg_hdr.msg_name = peer.as_ptr().cast_mut().cast();
    message.msg_hdr.msg_namelen = peer.len();
    message.msg_hdr.msg_iovlen = 1;
    if let Some(ip) = source {
        control.source(ip);
        message.msg_hdr.msg_control = control.bytes.as_mut_ptr().cast();
        message.msg_hdr.msg_controllen = control.len as _;
    }
    let mut count = 0;
    for ((slot, vector), packet) in messages.iter_mut().zip(&mut vectors).zip(packets) {
        message.msg_hdr.msg_iov = vector.write(libc::iovec {
            iov_base: packet.as_ptr().cast_mut().cast(),
            iov_len: packet.len(),
        });
        slot.write(message);
        count += 1;
    }
    // SAFETY: the initialized prefix references the live vectors, slices, peer
    // and optional packet info. The kernel writes only to the message lengths.
    let sent = unsafe {
        libc::sendmmsg(
            socket.as_raw_fd(),
            messages.as_mut_ptr().cast(),
            count,
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        )
    };
    sent.max(0) as usize
}

pub(super) struct Receiver;

impl Receiver {
    pub(super) fn new(socket: &UdpSocket) -> io::Result<Self> {
        let local = socket.local_addr()?.ip();
        // Darwin reports IPv4-mapped destinations as IPV6_PKTINFO and
        // rejects IPv4 socket options on an IPv6 socket.
        #[cfg(target_os = "macos")]
        if local.is_ipv6() {
            option(socket, libc::IPPROTO_IPV6, libc::IPV6_RECVPKTINFO, 1)?;
            return Ok(Self);
        }
        if local.is_ipv4()
            || local.to_canonical().is_ipv4()
            || (local.is_unspecified() && !socket2::SockRef::from(socket).only_v6()?)
        {
            option(socket, libc::IPPROTO_IP, libc::IP_PKTINFO, 1)?;
        }
        if local.to_canonical().is_ipv6() {
            option(socket, libc::IPPROTO_IPV6, libc::IPV6_RECVPKTINFO, 1)?;
        }
        Ok(Self)
    }

    pub(super) fn receive(
        &self,
        socket: &UdpSocket,
        buffer: &mut [u8],
    ) -> io::Result<(usize, SocketAddr, Option<IpAddr>)> {
        #[repr(C, align(8))]
        struct Control([u8; 128]);
        let mut control = Control([0; 128]);
        let mut data = libc::iovec {
            iov_base: buffer.as_mut_ptr().cast(),
            iov_len: buffer.len(),
        };
        // SAFETY: zero is a valid initial value for every field in msghdr.
        let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
        header.msg_iov = &mut data;
        header.msg_iovlen = 1;
        header.msg_control = control.0.as_mut_ptr().cast();
        header.msg_controllen = control.0.len() as _;
        // SAFETY: recvmsg initializes the peer address within try_init's storage.
        // The borrowed packet and aligned control buffers outlive this call.
        let (size, peer) = unsafe {
            socket2::SockAddr::try_init(|storage, len| {
                header.msg_name = storage.cast();
                header.msg_namelen = *len;
                let size = libc::recvmsg(raw(socket), &mut header, 0);
                if size < 0 {
                    return Err(io::Error::last_os_error());
                }
                *len = header.msg_namelen;
                Ok(size as usize)
            })
        }?;
        if header.msg_flags & libc::MSG_TRUNC != 0 {
            return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
        }
        let peer = peer.as_socket().ok_or(io::ErrorKind::InvalidData)?;
        // A socket bound to a mapped address can report an AF_INET
        // sender, but accepts only AF_INET6 destinations on reply.
        #[cfg(target_os = "macos")]
        let peer = match peer {
            SocketAddr::V4(v4) if socket.local_addr()?.is_ipv6() => {
                SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
            }
            _ => peer,
        };
        // SAFETY: recvmsg filled the live, aligned control buffer. Walk
        // only kernel-reported messages, checking each payload's size.
        let local = unsafe {
            let mut item = libc::CMSG_FIRSTHDR(&header);
            let mut address = None;
            while !item.is_null() {
                let info = &*item;
                let data = libc::CMSG_DATA(item);
                match (info.cmsg_level, info.cmsg_type) {
                    (libc::IPPROTO_IP, libc::IP_PKTINFO)
                        if info.cmsg_len
                            >= libc::CMSG_LEN(size_of::<libc::in_pktinfo>() as _) as _ =>
                    {
                        let packet = data.cast::<libc::in_pktinfo>().read_unaligned();
                        #[cfg(target_os = "linux")]
                        let ip = packet.ipi_spec_dst;
                        #[cfg(target_os = "macos")]
                        let ip = packet.ipi_addr;
                        address = Some(IpAddr::from(ip.s_addr.to_ne_bytes()));
                        break;
                    }
                    (libc::IPPROTO_IPV6, libc::IPV6_PKTINFO)
                        if info.cmsg_len
                            >= libc::CMSG_LEN(size_of::<libc::in6_pktinfo>() as _) as _ =>
                    {
                        let ip = data.cast::<libc::in6_pktinfo>().read_unaligned().ipi6_addr;
                        address = Some(IpAddr::from(ip.s6_addr).to_canonical());
                        break;
                    }
                    _ => item = libc::CMSG_NXTHDR(&header, item),
                }
            }
            address
        };
        Ok((size, peer, local))
    }
}
/// Sleeps to a deadline. On Linux the thread's timer slack
/// (50 us by default) is cut to the minimum when the timer is created.
pub struct Timer(());
impl Timer {
    pub fn new() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        // SAFETY: PR_SET_TIMERSLACK only changes the calling thread's own slack.
        unsafe {
            libc::prctl(libc::PR_SET_TIMERSLACK, 1usize)
        };
        Ok(Self(()))
    }
    pub fn until(&self, deadline: Instant) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining > Duration::ZERO {
            std::thread::sleep(remaining);
        }
    }
}
