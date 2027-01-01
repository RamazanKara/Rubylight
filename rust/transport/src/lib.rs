//! Shared UDP transport for video, audio, control, and browser media.
//!
//! Every sender uses the same packet boundaries, deadline and error policy.
//! The platform modules own native socket calls, control messages and timers.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]
#![warn(clippy::undocumented_unsafe_blocks)]

mod batch;
mod datagram;
mod error;
mod reply;

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(any(target_os = "linux", target_os = "macos"), path = "linux.rs")]
mod platform;

pub use batch::{Batch, BatchDropDelta, BatchDrops, Segments, Sent, UNSEGMENTED_FOR};
pub use datagram::{
    AUDIO_ENOBUFS_WAIT, DatagramPass, DatagramSend, DatagramWait, SEND_BUFFER_DEFAULT,
    SegmentedFailure, WRITABLE_WAIT, WritableWaits, configure_udp, datagram_lost,
    datagram_too_large, receive_datagram, segmented_failure, send_datagram, send_datagram_pass,
    send_datagram_pass_outcome, send_datagram_with_wait, set_dont_fragment, wait_readable,
    wait_readable_many, wait_readable_or_wake,
};
pub use platform::Timer;
pub use reply::ReplySocket;

#[cfg(test)]
mod tests;
