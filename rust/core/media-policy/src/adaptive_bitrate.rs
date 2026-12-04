//! Wire-rate budgeting for Moonlight and PyroWave video streams.
//!
//! Converts between total wire bitrates (video, FEC parity, audio, encryption,
//! and IP/UDP framing) and encoder video bitrates, used by link-rate and
//! congestion control.
use std::time::Duration;

use crate::{packet::VideoPacketizer, rtsp::Negotiated};

#[derive(Clone, Copy)]
pub struct WireBudget {
    pub packet_size: usize,
    pub min_fec: usize,
    pub encrypted: bool,
    pub audio_bps: u64,
    /// Records already budget wire bytes; legacy PyroWave budgets image bytes.
    pub pyrowave_records: Option<bool>,
}

impl WireBudget {
    pub fn of(stream: &Negotiated) -> Self {
        // Audio plus 4:2 audio FEC, encryption/framing and control traffic.
        // Reserve the negotiated maximum even when audio is muted/quiet.
        let audio_kbps = match stream.audio_codec {
            rubylight_protocol::audio_ext::CODEC_PCM => u64::from(stream.audio_channels) * 768,
            rubylight_protocol::audio_ext::CODEC_AC3 => {
                u64::from(
                    crate::audio_passthrough::Codec::Ac3
                        .bitrate(stream.audio_channels)
                        .unwrap_or(640_000),
                ) / 1000
            }
            rubylight_protocol::audio_ext::CODEC_EAC3 => {
                u64::from(
                    crate::audio_passthrough::Codec::Eac3
                        .bitrate(stream.audio_channels)
                        .unwrap_or(1_536_000),
                ) / 1000
            }
            _ => u64::from(stream.audio_channels) * if stream.audio_quality { 256 } else { 96 },
        };
        Self {
            packet_size: stream.packet_size,
            min_fec: stream.min_fec,
            encrypted: stream.encryption & 2 != 0,
            audio_bps: audio_kbps * 1500 + 500_000,
            pyrowave_records: (stream.codec == 3).then_some(stream.pyrowave_records),
        }
    }

    pub fn video_bps(&self, kbps: u32, fec: usize, period: Duration) -> u64 {
        if let Some(records) = self.pyrowave_records {
            return crate::network_pacing::pyrowave_wire_rate_bps(
                kbps,
                self.packet_size,
                records,
                period,
            );
        }
        let packetizer = VideoPacketizer {
            sequence: 0,
            frame: 1,
            iv_counter: 0,
            packet_size: self.packet_size,
            fec_percent: fec,
            min_fec: self.min_fec,
            key: self.encrypted.then_some([0; 16]),
        };
        // IPv6 overhead is a conservative bound for both address families.
        crate::network_pacing::video_wire_rate_bps(&packetizer, kbps, period, true)
    }

    pub fn encoder_kbps(&self, total_bps: u64, ceiling: u32, fec: usize, period: Duration) -> u32 {
        // Keep 10% video headroom for rate control overshoot/keyframes. Packet
        // rounding, minimum parity, encryption and IP framing all count.
        let video = total_bps.saturating_sub(self.audio_bps) * 9 / 10;
        let (mut lo, mut hi) = (1, ceiling.max(1));
        if self.video_bps(hi, fec, period) <= video {
            return hi;
        }
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.video_bps(mid, fec, period) <= video {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    }

    pub(crate) fn total_bps(&self, kbps: u32, fec: usize, period: Duration) -> u64 {
        // Round up so converting this wire allowance back to an encoder
        // bitrate cannot lose the last Kbps of a minimum viable frame.
        (self.video_bps(kbps, fec, period) * 10).div_ceil(9) + self.audio_bps
    }

    pub(crate) fn minimum_encoder_kbps(
        &self,
        ceiling: u32,
        fec: usize,
        period: Duration,
    ) -> Option<u32> {
        if ceiling == 0 {
            return None;
        }
        let Some(records) = self.pyrowave_records else {
            return Some(1);
        };
        // PyroWave skips encoding below 16 image bytes. Records must first
        // pay for whole wire packets and their minimum critical parity;
        // legacy framing also reserves parity inside its picture allowance.
        let fits = |kbps| {
            crate::pyrowave::budget_with_minimum(
                kbps,
                period,
                self.packet_size,
                records,
                fec.min(255) as u32,
                self.min_fec,
            ) >= 16
        };
        if !fits(ceiling) {
            return None;
        }
        if fits(1) {
            return Some(1);
        }
        let (mut lo, mut hi) = (1, ceiling);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if fits(mid) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        Some(lo)
    }
}

/// Encoder bitrate floor and ceiling (kbps) shared by link-rate and congestion control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitrateBounds {
    pub ceiling_kbps: u32,
    pub floor_kbps: u32,
    /// True for PyroWave streams whose ceiling is already at or below PyroWave's detail floor.
    pub pyrowave_no_room: bool,
}

impl BitrateBounds {
    /// Encoder kbps floor for conventional codecs (H.264, HEVC, AV1).
    pub const FLOOR_KBPS: u32 = 2_000;

    /// Compute ceiling and floor encoder kbps for `stream` under optional `max_kbps` (`0`: none).
    pub fn for_stream(stream: &Negotiated, max_kbps: u32, cap_at_rtsp_max: bool) -> Self {
        let mut ceiling = stream.bitrate_kbps;
        if cap_at_rtsp_max {
            ceiling = ceiling.min(crate::rtsp::max_bitrate_kbps_for(stream.codec));
        }
        if max_kbps > 0 {
            ceiling = ceiling.min(max_kbps);
        }
        let pyrowave = stream.codec == 3;
        let lowest = if pyrowave {
            crate::link_rate::pyrowave_floor_kbps(stream)
        } else {
            Self::FLOOR_KBPS
        };
        let pyrowave_no_room = pyrowave && lowest >= ceiling;
        let floor_kbps = if pyrowave_no_room {
            (ceiling / 2).max(1).min(ceiling)
        } else {
            lowest.min(ceiling)
        };
        Self {
            ceiling_kbps: ceiling,
            floor_kbps,
            pyrowave_no_room,
        }
    }
}

#[cfg(test)]
mod tests;
