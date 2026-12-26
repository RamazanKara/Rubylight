//! Native datagram errors with the same retry meaning on each platform.
#[cfg(windows)]
pub(super) use windows::Win32::Networking::WinSock::{
    WSA_ERROR as Code, WSAEADDRNOTAVAIL as ADDRESS_UNAVAILABLE, WSAECONNRESET as PORT_UNREACHABLE,
    WSAEHOSTDOWN as HOST_DOWN, WSAEHOSTUNREACH as HOST_UNREACHABLE, WSAEINVAL as INVALID,
    WSAEMSGSIZE as TOO_LARGE, WSAENETDOWN as NETWORK_DOWN, WSAENETRESET as NETWORK_RESET,
    WSAENETUNREACH as NETWORK_UNREACHABLE, WSAENOBUFS as NO_BUFFER, WSAENOPROTOOPT as NO_OPTION,
    WSAEOPNOTSUPP as UNSUPPORTED, WSAEWOULDBLOCK as WOULD_BLOCK,
};
#[cfg(all(windows, test))]
pub(super) use windows::Win32::Networking::WinSock::{
    WSAEACCES as DENIED, WSAEFAULT as BAD_ADDRESS, WSAENOTSOCK as NOT_SOCKET,
};

#[cfg(target_os = "linux")]
mod posix {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct Code(pub i32);
    pub(crate) const WOULD_BLOCK: Code = Code(libc::EWOULDBLOCK);
    pub(crate) const TOO_LARGE: Code = Code(libc::EMSGSIZE);
    pub(crate) const INVALID: Code = Code(libc::EINVAL);
    #[cfg(test)]
    pub(crate) const DENIED: Code = Code(libc::EACCES);
    #[cfg(test)]
    pub(crate) const BAD_ADDRESS: Code = Code(libc::EFAULT);
    #[cfg(test)]
    pub(crate) const NOT_SOCKET: Code = Code(libc::ENOTSOCK);
    pub(crate) const NO_BUFFER: Code = Code(libc::ENOBUFS);
    pub(crate) const ADDRESS_UNAVAILABLE: Code = Code(libc::EADDRNOTAVAIL);
    pub(crate) const NETWORK_RESET: Code = Code(libc::ENETRESET);
    pub(crate) const NETWORK_UNREACHABLE: Code = Code(libc::ENETUNREACH);
    pub(crate) const NETWORK_DOWN: Code = Code(libc::ENETDOWN);
    pub(crate) const HOST_UNREACHABLE: Code = Code(libc::EHOSTUNREACH);
    pub(crate) const HOST_DOWN: Code = Code(libc::EHOSTDOWN);
    pub(crate) const UNSUPPORTED: Code = Code(libc::EOPNOTSUPP);
    pub(crate) const NO_OPTION: Code = Code(libc::ENOPROTOOPT);
    /// A segmented send over a device without checksum offload (Linux before 6.11) or IPsec.
    pub(crate) const NO_OFFLOAD: Code = Code(libc::EIO);
    // An earlier ICMP port-unreachable arrives as a refused connection on Linux.
    pub(crate) const PORT_UNREACHABLE: Code = Code(libc::ECONNREFUSED);
}
#[cfg(target_os = "linux")]
pub(super) use posix::*;
