//! Send mono Opus as one sealed sample block. The clock belongs to the
//! socket pair, so a rate-only PLAN preserves it and a return starts at zero.
use super::*;
use nightjar_engine::{
    session::Shared,
    stream_settings::{MicrophoneState, NegotiatedStream, StreamConfig},
};
use rubylight_wire::native_budget::Class;
use wire::datagram::{self as dg, PartHead, Sound};

#[derive(Default)]
pub(super) struct Voice {
    position: u32,
    packet: Vec<u8>,
}
pub(super) fn only(plan: &Plan) -> bool {
    plan.microphone && plan.pictures.is_empty() && plan.sounds.is_empty()
}

impl Play {
    pub fn microphone_only(&self) -> bool {
        only(&self.live.current().answer.plan)
    }
    pub fn microphone_available(&self) -> bool {
        !self.ended() && self.live.current().answer.tracks.microphone.is_some()
    }
    pub fn send_microphone(&self, opus: &[u8]) -> io::Result<()> {
        let active = self.live.current();
        let track = active
            .answer
            .tracks
            .microphone
            .filter(|_| !self.ended())
            .ok_or(io::ErrorKind::NotConnected)?;
        let samples = rubylight_wire::mic::samples(opus).ok_or(io::ErrorKind::InvalidInput)?;
        if opus.len() > dg::FIRST_DATAGRAM - dg::MIN_DATAGRAM - 8 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut voice = active.sockets.voice.lock().unwrap();
        let audio = Sound {
            position: voice.position,
            captured_us: None,
            format: 1,
            piece: 0,
            pieces: 1,
            packet: opus,
            copies: Default::default(),
        };
        let packet = &mut voice.packet;
        packet.clear();
        packet.resize(dg::HEADER_BYTES, 0);
        packet.extend_from_slice(
            &PartHead {
                kind: kind::MICROPHONE,
                track: track.id,
                epoch: track.epoch,
                ..Default::default()
            }
            .encode(),
        );
        if !audio.encode_into(kind::MICROPHONE, packet) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        packet.resize(packet.len() + dg::TAG_BYTES, 0);
        active.sockets.send(packet, Class::Sound, track.id)?;
        voice.position = voice.position.wrapping_add(samples);
        Ok(())
    }
    pub fn start_microphone(
        &self,
        config: StreamConfig,
        shared: &Arc<Shared>,
    ) -> Option<NegotiatedStream> {
        if !self.microphone_only() || self.ended() {
            return None;
        }
        self.live.shared.set(Arc::downgrade(shared)).ok()?;
        shared.listener.connection_started();
        Some(NegotiatedStream {
            config,
            negotiated_video_format: 0,
            encryption_enabled: 9,
            host_control_messages: Vec::new(),
            host_roaming: false,
            host_direct_input: false,
            host_pen_barrel_roll: false,
            host_pen_touch: false,
            microphone: MicrophoneState::On,
            audio_codec: 0,
            audio_unchunked: false,
            audio_pcm_format: None,
            host_packed444_modes: 0,
            pyrowave_records_enabled: false,
            packed_hdr10_plus: false,
            capture_timing: false,
            fec_gf16: false,
            wifi_keepawake_ms: 0,
        })
    }
}
