//! Moonlight audio parity and video FEC scheme. Both transports use the engine's GF(2^8) code.

pub use nightjar_engine::fec::{FecError, MAX_SHARDS, ReedSolomon, gf_mul};

mod negotiation;
pub use negotiation::AUDIO_PARITY_MATRIX;

/// The GF(2^16) Leopard-RS code of a stream that negotiated it, past this code's 255 shards a
/// block and four blocks a frame.
pub use crate::fec_gf16::{Gf16Decoder, Gf16Frame, Gf16FrameAssembler};

/// The code that frames a stream's video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FecScheme {
    /// This module's GF(2^8) code, as every Moonlight host sends it.
    #[default]
    Gf8,
    /// GF(2^16) Leopard-RS ([`Gf16FrameAssembler`]).
    Gf16,
}

impl FecScheme {
    /// The most data and parity shards one block of this scheme holds.
    pub fn max_block_shards(self) -> usize {
        use rubylight_protocol::fec_gf16::{MAX_BLOCK_DATA_SHARDS, MAX_BLOCK_PARITY_SHARDS};
        match self {
            Self::Gf8 => MAX_SHARDS,
            Self::Gf16 => MAX_BLOCK_DATA_SHARDS + MAX_BLOCK_PARITY_SHARDS,
        }
    }
}
