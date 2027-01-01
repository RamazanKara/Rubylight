//! A microphone track uses its own sample clock. Recheck the attachment
//! at playout, as an authenticated packet may have waited while rights changed.
use super::Link;
use butterpollo_stream::{state::Session, stream::native::Microphone};
use rubylight_native::wire::datagram::{PartHead, Sound};
use std::sync::Arc;

impl Link {
    pub(in crate::media) fn voice(self: &Arc<Self>, head: PartHead, sound: Sound<'_>) {
        // Keep packets without a negotiated track out of the shared worker queue.
        let key = (u32::from(head.track) << 16) | u32::from(head.epoch);
        if key == 0
            || self.voice_track.load(std::sync::atomic::Ordering::Acquire) != key
            || self.closed.load(std::sync::atomic::Ordering::Acquire)
            || sound.pieces != 1
            || sound.format != 1
            || sound.copies[0].is_some()
        {
            return;
        }
        let Some(samples) = rubylight_wire::mic::samples(sound.packet) else {
            return;
        };
        let Some(service) = self.host.upgrade() else {
            return;
        };
        let Some(media) = &service.pipeline else {
            return;
        };
        let source: Arc<dyn Microphone> = self.clone();
        media.voice(
            Arc::downgrade(&source),
            head.track,
            head.epoch,
            sound.position,
            samples,
            sound.packet,
        );
    }
}
impl Microphone for Link {
    fn speaking(&self, track: u16, epoch: u16) -> Option<Arc<Session>> {
        let service = self.host.upgrade()?;
        let active = self.current()?;
        let s = active.session()?;
        let route = active.input_route.lock().unwrap().clone();
        let key = (u32::from(track) << 16) | u32::from(epoch);
        if key == 0
            || self.voice_track.load(std::sync::atomic::Ordering::Acquire) != key
            || !std::ptr::eq(route.link.as_ptr(), self)
            || s.stopping()
            || !self.live()
            || service.h.moves.owner_revision() != route.attachment.owner_revision
            || active.screen.get().is_none_or(|screen| screen.private())
        {
            return None;
        }
        let rights = self.rights();
        if rights == 0
            || s.launch.mic_only() && rights & butterpollo_session::state::LAUNCH_APPS == 0
        {
            return None;
        }
        let version = service
            .h
            .config_version
            .load(std::sync::atomic::Ordering::Acquire);
        let mut policy = active.mic_policy.lock().unwrap();
        if let Some((old, permitted)) = *policy
            && version == old
        {
            return permitted.then_some(s);
        }
        let permitted = crate::launch::check_microphone(&service.h, &s.launch).is_ok();
        *policy = Some((version, permitted));
        permitted.then_some(s)
    }
}
