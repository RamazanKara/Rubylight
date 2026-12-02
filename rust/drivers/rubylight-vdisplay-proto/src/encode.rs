//! In-driver encode control structs, flags, tokens, AU shared-memory layout, and pool slots.
//!
//! Adapted from punktfunk's `pf-driver-proto::encode` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>), with Rubylight's hand-encoded
//! fixed-layout wire conventions and `session_id` monitor addressing.

pub mod au;
pub mod nvenc_abi;
pub mod slots;

use crate::control::WireError;

/// Codec identifiers matching Rubylight's `Negotiated::codec`.
pub mod codec {
    pub const H264: u32 = 0;
    pub const HEVC: u32 = 1;
    pub const AV1: u32 = 2;

    #[must_use]
    pub const fn valid(c: u32) -> bool {
        c <= AV1
    }
}

/// Requested or selected in-driver hardware encoder backend.
pub mod backend {
    /// Let the driver pick based on the render GPU vendor (AMF on AMD, NVENC on NVIDIA).
    pub const AUTO: u32 = 0;
    /// AMD AMF (`amfrt64.dll`).
    pub const AMF: u32 = 1;
    /// NVIDIA NVENC (`nvEncodeAPI64.dll`).
    pub const NVENC: u32 = 2;

    #[must_use]
    pub const fn valid(b: u32) -> bool {
        b <= NVENC
    }
}

/// [`SetEncodeRequest::flags`].
pub mod flags {
    /// 10-bit PQ HDR10 bitstream.
    pub const HDR: u32 = 1 << 0;
    /// 10-bit pixel precision (HDR10 or 10-bit SDR).
    pub const TEN_BIT: u32 = 1 << 1;
    /// Full-range YUV output (0..255 / 0..1023).
    pub const FULL_RANGE: u32 = 1 << 2;
    /// Native 4:4:4 chroma subsampling (NVENC only).
    pub const YUV444: u32 = 1 << 3;
    /// Enable encoder intra-refresh where supported.
    pub const INTRA_REFRESH: u32 = 1 << 4;
    /// Variable-refresh low-latency pacing.
    pub const VRR: u32 = 1 << 5;
    /// Allow zero-copy `Place::Direct` bypass holding the acquired IddCx surface.
    pub const ALLOW_BYPASS: u32 = 1 << 6;
    /// HLG (ARIB STD-B67, transfer 18) HDR signalling.
    pub const HLG: u32 = 1 << 7;

    pub const ALL: u32 =
        HDR | TEN_BIT | FULL_RANGE | YUV444 | INTRA_REFRESH | VRR | ALLOW_BYPASS | HLG;
}

/// [`SetEncodeReply::status`].
pub mod reply_status {
    pub const OK: u32 = 0;
    pub const NO_DEVICE: u32 = 1;
    pub const NO_BACKEND: u32 = 2;
    pub const OPEN_FAILED: u32 = 3;
    pub const TIMEOUT: u32 = 4;
    pub const THREAD_FAILED: u32 = 5;
    pub const NO_MONITOR: u32 = 6;
}

/// [`SetEncodeReply::flags`].
pub mod reply_flags {
    /// Encoder ingests the desktop BGRA/FP16 surface directly without a colour-conversion copy.
    pub const DIRECT_RGB: u32 = 1 << 0;
    /// Encoder clamped output to studio range (e.g. RDNA4 BGRA CSC quirk).
    pub const STUDIO_RANGE: u32 = 1 << 1;
    /// Hardware long-term reference invalidation is active.
    pub const LTR_ACTIVE: u32 = 1 << 2;
    /// Zero-copy `Place::Direct` bypass is eligible for this session.
    pub const BYPASS_ELIGIBLE: u32 = 1 << 3;
    /// Multi-slice / subframe output (`AU_FIRST` / `AU_LAST` per slice) is active.
    pub const SUBFRAME_SLICES: u32 = 1 << 4;
}

/// [`EncodeCtlRequest::op`].
pub mod ctl_op {
    pub const REQUEST_KEYFRAME: u32 = 1;
    pub const INVALIDATE_REF_FRAMES: u32 = 2;
    pub const RECONFIGURE_BITRATE: u32 = 3;
    pub const SET_HDR_META: u32 = 4;
    pub const FLUSH: u32 = 5;
    pub const RESET: u32 = 6;
    pub const CLOSE: u32 = 7;
    /// Update per-frame compressed AU byte cap (`arg0` = max bytes, 0 = driver default).
    pub const SET_MAX_AU_BYTES: u32 = 8;

    #[must_use]
    pub const fn valid(op: u32) -> bool {
        op >= REQUEST_KEYFRAME && op <= SET_MAX_AU_BYTES
    }
}

/// [`au::AuHeader::driver_status`] diagnostic codes.
pub mod driver_status {
    pub const OK: u32 = 0;
    pub const DEVICE_REMOVED: u32 = 1;
    pub const SUBMIT_FAILED: u32 = 2;
    pub const POLL_FAILED: u32 = 3;
    pub const SIZE_MISMATCH: u32 = 4;
    pub const WEDGED: u32 = 5;
}

/// Packed 64-bit publish token stored atomically in [`au::H_LATEST`].
///
/// Layout: `generation (24 bits) | seq (32 bits) | slot (8 bits)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameToken {
    pub generation: u32,
    pub seq: u32,
    pub slot: u8,
}

impl FrameToken {
    pub const GENERATION_MASK: u32 = (1 << 24) - 1;

    #[must_use]
    pub const fn pack(self) -> u64 {
        ((self.generation & Self::GENERATION_MASK) as u64) << 40
            | (self.seq as u64) << 8
            | (self.slot as u64)
    }

    #[must_use]
    pub const fn unpack(raw: u64) -> Self {
        Self {
            generation: ((raw >> 40) as u32) & Self::GENERATION_MASK,
            seq: (raw >> 8) as u32,
            slot: raw as u8,
        }
    }
}

/// `IOCTL_SET_ENCODE` input. Fixed 96-byte little-endian layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetEncodeRequest {
    pub session_id: u64,
    pub generation: u32,
    pub wire_seq_base: u32,
    pub codec: u32,
    pub backend: u32,
    pub width: u32,
    pub height: u32,
    pub fps_millihz: u32,
    pub bitrate_kbps: u32,
    pub flags: u32,
    pub color_matrix: u32,
    pub ltr_frames: u32,
    pub max_ref_frames: u32,
    pub slices: u32,
    pub quality_preset: u32,
    pub adapter_luid_low: u32,
    pub adapter_luid_high: i32,
    pub section_bytes: u32,
    /// Per-frame compressed AU byte cap (`0` = driver default / no explicit cap).
    pub max_au_bytes: u32,
    pub section: u64,
    pub event: u64,
}

impl SetEncodeRequest {
    pub const SIZE: usize = 96;

    #[must_use]
    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut buf = [0u8; Self::SIZE];
        let mut at = 0usize;
        let mut put = |bytes: &[u8]| {
            buf[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        put(&self.session_id.to_le_bytes());
        put(&self.generation.to_le_bytes());
        put(&self.wire_seq_base.to_le_bytes());
        put(&self.codec.to_le_bytes());
        put(&self.backend.to_le_bytes());
        put(&self.width.to_le_bytes());
        put(&self.height.to_le_bytes());
        put(&self.fps_millihz.to_le_bytes());
        put(&self.bitrate_kbps.to_le_bytes());
        put(&self.flags.to_le_bytes());
        put(&self.color_matrix.to_le_bytes());
        put(&self.ltr_frames.to_le_bytes());
        put(&self.max_ref_frames.to_le_bytes());
        put(&self.slices.to_le_bytes());
        put(&self.quality_preset.to_le_bytes());
        put(&self.adapter_luid_low.to_le_bytes());
        put(&self.adapter_luid_high.to_le_bytes());
        put(&self.section_bytes.to_le_bytes());
        put(&self.max_au_bytes.to_le_bytes());
        put(&self.section.to_le_bytes());
        put(&self.event.to_le_bytes());
        assert_eq!(at, Self::SIZE);
        buf
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != Self::SIZE {
            return Err(WireError::Size {
                expected: Self::SIZE,
                got: bytes.len(),
            });
        }
        struct Rd<'a>(&'a [u8], usize);
        impl<'a> Rd<'a> {
            fn take<const N: usize>(&mut self) -> [u8; N] {
                let mut b = [0u8; N];
                b.copy_from_slice(&self.0[self.1..self.1 + N]);
                self.1 += N;
                b
            }
            fn u32(&mut self) -> u32 {
                u32::from_le_bytes(self.take())
            }
            fn i32(&mut self) -> i32 {
                i32::from_le_bytes(self.take())
            }
            fn u64(&mut self) -> u64 {
                u64::from_le_bytes(self.take())
            }
        }
        let mut r = Rd(bytes, 0);
        let session_id = r.u64();
        let generation = r.u32();
        let wire_seq_base = r.u32();
        let codec = r.u32();
        let backend = r.u32();
        let width = r.u32();
        let height = r.u32();
        let fps_millihz = r.u32();
        let bitrate_kbps = r.u32();
        let flags = r.u32();
        let color_matrix = r.u32();
        let ltr_frames = r.u32();
        let max_ref_frames = r.u32();
        let slices = r.u32();
        let quality_preset = r.u32();
        let adapter_luid_low = r.u32();
        let adapter_luid_high = r.i32();
        let section_bytes = r.u32();
        let max_au_bytes = r.u32();
        let section = r.u64();
        let event = r.u64();
        debug_assert_eq!(r.1, Self::SIZE);
        let req = Self {
            session_id,
            generation,
            wire_seq_base,
            codec,
            backend,
            width,
            height,
            fps_millihz,
            bitrate_kbps,
            flags,
            color_matrix,
            ltr_frames,
            max_ref_frames,
            slices,
            quality_preset,
            adapter_luid_low,
            adapter_luid_high,
            section_bytes,
            max_au_bytes,
            section,
            event,
        };
        req.validate()?;
        Ok(req)
    }

    pub fn validate(&self) -> Result<(), WireError> {
        if self.session_id == 0 {
            return Err(WireError::Invalid("session id"));
        }
        if self.generation == 0 || self.generation > FrameToken::GENERATION_MASK {
            return Err(WireError::Invalid("generation"));
        }
        if !codec::valid(self.codec) {
            return Err(WireError::Invalid("codec"));
        }
        if !backend::valid(self.backend) {
            return Err(WireError::Invalid("backend"));
        }
        if self.width < 64 || self.height < 64 || self.width > 16384 || self.height > 16384 {
            return Err(WireError::Invalid("size"));
        }
        if self.fps_millihz < 1_000 || self.fps_millihz > 1_000_000 {
            return Err(WireError::Invalid("fps"));
        }
        if self.bitrate_kbps == 0 {
            return Err(WireError::Invalid("bitrate"));
        }
        if self.flags & !flags::ALL != 0 {
            return Err(WireError::Invalid("flags"));
        }
        if self.color_matrix > 2 {
            return Err(WireError::Invalid("color matrix"));
        }
        if self.quality_preset > 2 {
            return Err(WireError::Invalid("quality preset"));
        }
        if (self.section_bytes as usize) < au::HEAP_OFFSET + au::HEAP_MIN_BYTES as usize {
            return Err(WireError::Invalid("section size"));
        }
        if self.section == 0 || self.event == 0 {
            return Err(WireError::Invalid("handle"));
        }
        if self.section == self.event {
            return Err(WireError::Invalid("duplicate handles"));
        }
        Ok(())
    }

    /// Rounded whole-frame fps for encoder rate control.
    #[must_use]
    pub const fn fps(&self) -> u32 {
        let hz = (self.fps_millihz + 500) / 1000;
        if hz == 0 { 1 } else { hz }
    }
}

/// `IOCTL_SET_ENCODE` reply. Fixed 32-byte little-endian layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetEncodeReply {
    pub status: u32,
    pub backend_used: u32,
    pub applied_bitrate_kbps: u32,
    pub flags: u32,
    pub generation: u32,
    pub hresult: i32,
    pub detail_code: u32,
}

impl SetEncodeReply {
    pub const SIZE: usize = 32;

    #[must_use]
    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut buf = [0u8; Self::SIZE];
        buf[0..4].copy_from_slice(&self.status.to_le_bytes());
        buf[4..8].copy_from_slice(&self.backend_used.to_le_bytes());
        buf[8..12].copy_from_slice(&self.applied_bitrate_kbps.to_le_bytes());
        buf[12..16].copy_from_slice(&self.flags.to_le_bytes());
        buf[16..20].copy_from_slice(&self.generation.to_le_bytes());
        buf[20..24].copy_from_slice(&self.hresult.to_le_bytes());
        buf[24..28].copy_from_slice(&self.detail_code.to_le_bytes());
        buf[28..32].copy_from_slice(&0u32.to_le_bytes());
        buf
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != Self::SIZE {
            return Err(WireError::Size {
                expected: Self::SIZE,
                got: bytes.len(),
            });
        }
        let u32_at = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let i32_at = |off: usize| i32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        Ok(Self {
            status: u32_at(0),
            backend_used: u32_at(4),
            applied_bitrate_kbps: u32_at(8),
            flags: u32_at(12),
            generation: u32_at(16),
            hresult: i32_at(20),
            detail_code: u32_at(24),
        })
    }
}

/// `IOCTL_ENCODE_CTL` input. Fixed 56-byte little-endian layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodeCtlRequest {
    pub session_id: u64,
    pub op: u32,
    pub arg0: u32,
    pub arg1: u32,
    /// Optional 28-byte payload (HDR10 static mastering display + MaxCLL/MaxFALL metadata).
    pub payload: [u8; 28],
}

impl EncodeCtlRequest {
    pub const SIZE: usize = 56;

    #[must_use]
    pub const fn simple(session_id: u64, op: u32, arg0: u32, arg1: u32) -> Self {
        Self {
            session_id,
            op,
            arg0,
            arg1,
            payload: [0; 28],
        }
    }

    #[must_use]
    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut buf = [0u8; Self::SIZE];
        buf[0..8].copy_from_slice(&self.session_id.to_le_bytes());
        buf[8..12].copy_from_slice(&self.op.to_le_bytes());
        buf[12..16].copy_from_slice(&self.arg0.to_le_bytes());
        buf[16..20].copy_from_slice(&self.arg1.to_le_bytes());
        buf[20..24].copy_from_slice(&0u32.to_le_bytes());
        buf[24..52].copy_from_slice(&self.payload);
        buf[52..56].copy_from_slice(&0u32.to_le_bytes());
        buf
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != Self::SIZE {
            return Err(WireError::Size {
                expected: Self::SIZE,
                got: bytes.len(),
            });
        }
        let session_id = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let op = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let arg0 = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let arg1 = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
        let res0 = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
        let res1 = u32::from_le_bytes(bytes[52..56].try_into().unwrap());
        if res0 != 0 || res1 != 0 {
            return Err(WireError::Invalid("reserved"));
        }
        if session_id == 0 {
            return Err(WireError::Invalid("session id"));
        }
        if !ctl_op::valid(op) {
            return Err(WireError::Invalid("op"));
        }
        let mut payload = [0u8; 28];
        payload.copy_from_slice(&bytes[24..52]);
        Ok(Self {
            session_id,
            op,
            arg0,
            arg1,
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_token_round_trips() {
        let tok = FrameToken {
            generation: 0x00AB_CDEF,
            seq: 0x1234_5678,
            slot: 15,
        };
        assert_eq!(FrameToken::unpack(tok.pack()), tok);
    }

    #[test]
    fn set_encode_request_and_reply_round_trip() {
        let req = SetEncodeRequest {
            session_id: 0x6000_0000_0000_0001,
            generation: 7,
            wire_seq_base: 42,
            codec: codec::HEVC,
            backend: backend::AMF,
            width: 3840,
            height: 2160,
            fps_millihz: 120_000,
            bitrate_kbps: 150_000,
            flags: flags::HDR | flags::TEN_BIT | flags::ALLOW_BYPASS | flags::HLG,
            color_matrix: 2,
            ltr_frames: 2,
            max_ref_frames: 4,
            slices: 1,
            quality_preset: 0,
            adapter_luid_low: 0x1234,
            adapter_luid_high: 0,
            section_bytes: au::section_bytes(au::heap_bytes_for(150_000, 120)),
            max_au_bytes: 512 * 1024,
            section: 0x100,
            event: 0x104,
        };
        let bytes = req.encode();
        assert_eq!(bytes.len(), SetEncodeRequest::SIZE);
        assert_eq!(SetEncodeRequest::decode(&bytes), Ok(req));
        assert_eq!(req.fps(), 120);

        let bad_dup = SetEncodeRequest {
            event: req.section,
            ..req
        };
        assert_eq!(
            SetEncodeRequest::decode(&bad_dup.encode()),
            Err(WireError::Invalid("duplicate handles"))
        );

        let reply = SetEncodeReply {
            status: reply_status::OK,
            backend_used: backend::AMF,
            applied_bitrate_kbps: 150_000,
            flags: reply_flags::DIRECT_RGB | reply_flags::BYPASS_ELIGIBLE,
            generation: 7,
            hresult: 0,
            detail_code: 0,
        };
        assert_eq!(SetEncodeReply::decode(&reply.encode()), Ok(reply));
    }

    #[test]
    fn encode_ctl_round_trips_and_validates() {
        let mut req = EncodeCtlRequest::simple(99, ctl_op::SET_HDR_META, 0, 0);
        req.payload = [7u8; 28];
        let bytes = req.encode();
        assert_eq!(bytes.len(), EncodeCtlRequest::SIZE);
        assert_eq!(EncodeCtlRequest::decode(&bytes), Ok(req));

        let cap_req = EncodeCtlRequest::simple(99, ctl_op::SET_MAX_AU_BYTES, 650_000, 0);
        assert_eq!(EncodeCtlRequest::decode(&cap_req.encode()), Ok(cap_req));

        let bad_op = EncodeCtlRequest::simple(99, 99, 0, 0);
        assert_eq!(
            EncodeCtlRequest::decode(&bad_op.encode()),
            Err(WireError::Invalid("op"))
        );
    }
}
