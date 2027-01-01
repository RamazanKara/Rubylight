//! Moonlight's front end: GameStream's HTTP, XML, plain pairing and RTSP/SDP, answered by the
//! protocol-neutral host in `butterpollo-stream`.
//!
//! Frozen: only compatibility and security fixes go in here, and the recordings in
//! `tests/host/tests/gamestream` pin every answer byte for byte. New features belong in the
//! shared host and the native protocol. Nothing but the host binary and the tests may depend on
//! this crate (`tools/arch_check.py`).

pub mod nvhttp;
#[cfg(any(test, feature = "test-support"))]
pub mod reconnect_harness;
pub mod rtsp_server;
