//! Play can change protocol only before dispatch, and only on silence.
//! A peer's application code takes precedence over the socket error kind.
use super::{Failure, close, error};
use error::NativeFailure as Reason;
use rubylight_native::quinn::{ConnectionError, ReadError, VarInt, WriteError};
use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Cause {
    Silent,
    Ended,
    Again,
    Rejected(Reason),
}

impl Cause {
    fn application(code: VarInt) -> Self {
        match u32::try_from(code.into_inner()).ok() {
            Some(close::DONE | close::MOVED | close::CANCELLED) => Self::Ended,
            Some(close::NOT_ALLOWED) => Self::Rejected(Reason::Denied),
            Some(close::REVOKED) => Self::Rejected(Reason::Revoked),
            Some(close::LIMIT) => Self::Rejected(Reason::Limit),
            Some(close::FORMAT | close::UNKNOWN_STREAM) => Self::Rejected(Reason::Format),
            _ => Self::Rejected(Reason::Refused),
        }
    }

    fn transport(code: u64) -> Self {
        // QUIC's CRYPTO_ERROR range carries the TLS alert.
        Self::Rejected(if (0x100..=0x1ff).contains(&code) {
            Reason::Identity
        } else {
            Reason::Transport
        })
    }

    pub(super) fn connection(e: &ConnectionError) -> Self {
        match e {
            ConnectionError::TimedOut => Self::Silent,
            ConnectionError::ApplicationClosed(e) if e.error_code == close::AGAIN.into() => {
                Self::Again
            }
            ConnectionError::ApplicationClosed(e) => Self::application(e.error_code),
            ConnectionError::ConnectionClosed(e) => Self::transport(e.error_code.into()),
            ConnectionError::TransportError(e) => Self::transport(e.code.into()),
            _ => Self::Rejected(Reason::Transport),
        }
    }

    pub(super) fn stream(e: &io::Error) -> Self {
        if let Some(inner) = e.get_ref() {
            if let Some(e) = inner.downcast_ref::<ConnectionError>() {
                return Self::connection(e);
            }
            if let Some(e) = inner.downcast_ref::<ReadError>() {
                return match e {
                    ReadError::ConnectionLost(e) => Self::connection(e),
                    ReadError::Reset(code) => Self::application(*code),
                    _ => Self::Rejected(Reason::Transport),
                };
            }
            if let Some(e) = inner.downcast_ref::<WriteError>() {
                return match e {
                    WriteError::ConnectionLost(e) => Self::connection(e),
                    WriteError::Stopped(code) => Self::application(*code),
                    _ => Self::Rejected(Reason::Transport),
                };
            }
        }
        match e.kind() {
            io::ErrorKind::TimedOut
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::ConnectionRefused => Self::Silent,
            io::ErrorKind::PermissionDenied => Self::Rejected(Reason::Denied),
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
                Self::Rejected(Reason::Format)
            }
            _ => Self::Rejected(Reason::Transport),
        }
    }

    pub(super) fn dial(e: io::Error) -> Failure {
        match Self::stream(&e) {
            Self::Silent => Failure::Offline,
            Self::Ended => Failure::Stale,
            Self::Again => Failure::Connection(Reason::Refused),
            Self::Rejected(why) => Failure::Connection(why),
        }
    }

    /// Only a live attachment can honor the PC's explicit reconnect request.
    pub(super) fn termination(self) -> Option<i32> {
        match self {
            Self::Silent | Self::Again => None,
            Self::Ended => Some(error::GRACEFUL),
            Self::Rejected(why) => Some(why as i32),
        }
    }
}

impl Failure {
    pub(super) fn termination(self) -> i32 {
        use rubylight_native_api::stream::Reason as Refusal;
        match self {
            Self::Offline => error::DISCONNECTED,
            Self::Stale => error::GRACEFUL,
            Self::Connection(reason) => reason as i32,
            Self::Refused(_, refusal) => match refusal.reason {
                Refusal::Moved | Refusal::Stale => error::GRACEFUL,
                Refusal::Forbidden => Reason::Denied as i32,
                Refusal::Unpaired => Reason::Revoked as i32,
                _ => Reason::Refused as i32,
            },
            Self::Invalid => Reason::Format as i32,
            Self::Unknown => error::HOST_FAILED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_silence_can_switch_protocol_or_report_a_disconnect() {
        for kind in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
        ] {
            assert!(matches!(Cause::dial(kind.into()), Failure::Offline));
        }
        for e in [
            io::Error::other("unknown"),
            io::ErrorKind::UnexpectedEof.into(),
            ConnectionError::Reset.into(),
            ReadError::Reset(close::REVOKED.into()).into(),
            WriteError::Stopped(close::NOT_ALLOWED.into()).into(),
            ReadError::ConnectionLost(ConnectionError::VersionMismatch).into(),
        ] {
            let code = Cause::stream(&e).termination().unwrap();
            assert!(Reason::from_code(code).is_some());
            assert_eq!(code, Cause::dial(e).termination());
        }
    }
}
