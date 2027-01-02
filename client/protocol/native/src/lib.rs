//! Play endpoint shared by Rubylight and Nightjar. The caller supplies the UDP socket and
//! identities. Only the side opening a bidirectional stream writes its type and version.
//! Open URGENT first, exchange the two hellos, then use one REQUEST stream per call.
//! The host opens STATE to publish changes. Pairing uses the existing PAKE JSON, identify
//! returns {"paired":bool}, and (un)subscribe takes {"resources":[resource numbers]}.

#[cfg(not(any(feature = "ring", feature = "pq")))]
compile_error!("rubylight-native needs either the ring or the pq feature");

mod config;
pub mod fetch;
pub mod file;
pub mod push;
pub mod routes;
mod socket;
mod stream;

pub use config::{Identity, client_config, client_transport, server_config, server_transport};
pub use quinn;
pub use rubylight_protocol::native as wire;
pub use socket::{Fallback, Packets, endpoint, rebind, rebind_keeping};
pub use stream::{Answer, Connection, Request, Stream, UrgentReader, UrgentWriter};

#[cfg(test)]
mod tests;
