//! Native Play supplies the delivery ends to the same session workers as
//! other transports. The session table remains the only owner of admission.
use super::{
    Media,
    audio_sink::{AudioSendLoss, AudioSink},
};
use crate::{state::Session, webrtc_bridge::WebRtcVideoSink};
use anyhow::{Context, Result};
use butterpollo_media_policy::{encoded::Encoded, performance::Claims};
use butterpollo_session::session::Transport;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

pub use butterpollo_win_graphics::timing::wait;

pub trait Sink: Send + Sync {
    fn attached(&self, session: &Arc<Session>);
    fn ended(&self, failed: bool);
    fn peer(&self) -> SocketAddr;
    fn paused(&self) -> bool;
    fn wait(&self, timeout: Duration);
    fn has_sound(&self) -> bool;
    fn audio(&self, data: &[u8], captured: Instant, position: u64) -> Result<()>;
    fn video(
        &self,
        session: &Session,
        frame: &Encoded,
        latency: Duration,
        claims: &mut Claims,
    ) -> Result<()>;
}

impl Media {
    /// Installed before consuming the pending launch. No media can be looked
    /// up by address and an old teardown cannot remove a new launch.
    pub fn register_native(&self, id: &str, sink: Arc<dyn Sink>) {
        self.native.lock().unwrap().insert(id.to_owned(), sink);
    }

    pub fn remove_native(&self, id: &str, failed: bool) {
        let sink = self.native.lock().unwrap().remove(id);
        if let Some(sink) = sink {
            sink.ended(failed);
        }
    }

    pub(super) fn native_sink(&self, s: &Session) -> Result<Option<Arc<dyn Sink>>> {
        if s.launch.transport != Transport::Native {
            return Ok(None);
        }
        self.native
            .lock()
            .unwrap()
            .get(&s.launch.id)
            .cloned()
            .map(Some)
            .context("native connection ended before media started")
    }
}

pub(super) struct Audio(pub Arc<dyn Sink>);
impl AudioSink for Audio {
    fn ready(&mut self) -> bool {
        true
    }
    fn send(&mut self, data: &[u8], captured: Instant, position: u64) -> Result<AudioSendLoss> {
        self.0.audio(data, captured, position)?;
        Ok(AudioSendLoss::default())
    }
}

/// Both connection-oriented video transports consume encoded access units
/// directly. The shared loop parks the encoder while a receiver is paused.
pub(super) struct Video(pub Arc<dyn Sink>);
impl WebRtcVideoSink for Video {
    fn peer(&self) -> Option<SocketAddr> {
        Some(self.0.peer())
    }
    fn simulated_losses(&self) -> Option<u64> {
        None
    }
    fn has_receivers(&self) -> bool {
        !self.0.paused()
    }
    fn wait_for_receivers(&self, timeout: Duration) {
        self.0.wait(timeout)
    }
    fn submit(
        &self,
        session: &Session,
        frames: std::vec::Drain<'_, Encoded>,
        latency: Duration,
        _started: Instant,
        claims: &mut Claims,
    ) -> Result<()> {
        for frame in frames {
            self.0.video(session, &frame, latency, claims)?;
        }
        Ok(())
    }
}
