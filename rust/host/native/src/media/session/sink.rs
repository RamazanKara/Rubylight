//! The shared audio and video workers submit independently. A change of
//! attachment interrupts even a paced keyframe at the next batch.
use super::{Active, State};
use crate::media::{
    Link,
    packet::{Frame, Pictures, Small},
};
use anyhow::Result;
use butterpollo_media_policy::{encoded::Encoded, network_pacing, performance::Claims};
use butterpollo_stream::{state::Session, stream::native::Sink};
use rubylight_native::wire::{
    datagram::{item, kind},
    picture::{self, Description, PictureHead, PictureKind},
    record::{Urgent, reason},
};
use rubylight_native_api::stream::Track;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Video {
    packets: Pictures,
    beside: Small,
    number: u32,
    epoch: u16,
    description: Option<Description>,
}

fn describe(s: &Session) -> Description {
    let n = s.effective_config();
    let mut desc = Description {
        width: n.width as u16,
        height: n.height as u16,
        rate_millihz: n.fps_millihz(),
        codec: n.codec + 1,
        bits: if n.ten_bit() { 10 } else { 8 },
        chroma: if n.chroma_packing != 0 {
            picture::chroma::PACKED444
        } else if n.yuv444 {
            picture::chroma::YUV444
        } else {
            picture::chroma::YUV420
        },
        flags: if n.csc_mode & 1 != 0 {
            picture::FULL_RANGE
        } else {
            0
        },
        primaries: if n.hdr { 9 } else { 1 },
        transfer: if n.hdr { 16 } else { 1 },
        matrix: if n.hdr { 9 } else { 1 },
        hdr: if n.hdr { n.hdr_format } else { 0 },
        ..Default::default()
    };
    if n.hdr
        && let Some(m) = s.hdr_metadata.read().unwrap().as_ref()
    {
        desc.flags |= picture::HDR_VALUES;
        desc.hdr_values[..6].copy_from_slice(m.primaries.as_flattened());
        desc.hdr_values[6..8].copy_from_slice(&m.white);
        desc.hdr_values[8..].copy_from_slice(&[
            m.maximum_nits,
            m.minimum,
            m.max_cll,
            m.max_fall,
            m.full_frame_nits,
        ]);
    }
    desc
}

fn captured(link: &Link, when: Instant) -> u64 {
    when.saturating_duration_since(link.output.start)
        .as_micros() as u64
}

impl State {
    fn sending(&self, link: &Link, track: Track) -> bool {
        self.on(link)
            && !self.parked()
            && self
                .answer
                .tracks
                .pictures
                .first()
                .is_some_and(|p| p.track == track)
    }
}

impl Sink for Active {
    fn attached(&self, session: &Arc<Session>) {
        let _ = self.session.set(Arc::downgrade(session));
        if self.state.lock().unwrap().ending {
            session.stop();
        }
    }
    fn ended(&self, failed: bool) {
        let mut state = self.state.lock().unwrap();
        let reason = if self.host.upgrade().is_some_and(|service| {
            service.h.moves.owner_revision() != state.answer.attachment.owner_revision
        }) {
            reason::MOVED
        } else if failed {
            reason::ENCODER
        } else if state.ending {
            reason::ASKED
        } else {
            reason::GONE
        };
        state.ending = true;
        if let Some(link) = state.link.upgrade() {
            for track in state
                .answer
                .tracks
                .pictures
                .iter()
                .map(|p| p.track)
                .chain(state.answer.tracks.sounds.iter().map(|s| s.track))
            {
                link.notify(Urgent::TrackEnded {
                    track: track.id,
                    reason,
                });
            }
        }
        self.wake.notify_all();
    }

    fn peer(&self) -> SocketAddr {
        self.state
            .lock()
            .unwrap()
            .link
            .upgrade()
            .map_or_else(|| ([0, 0, 0, 0], 0).into(), |link| link.output.peer)
    }
    fn paused(&self) -> bool {
        self.state.lock().unwrap().parked()
    }
    fn wait(&self, timeout: Duration) {
        let state = self.state.lock().unwrap();
        if state.parked() && !state.ending {
            drop(self.wake.wait_timeout(state, timeout).unwrap());
        }
    }
    fn has_sound(&self) -> bool {
        !self.state.lock().unwrap().answer.tracks.sounds.is_empty()
    }

    fn audio(&self, data: &[u8], when: Instant, position: u64) -> Result<()> {
        let (link, a) = {
            let state = self.state.lock().unwrap();
            let Some(link) = state.link.upgrade().filter(|l| l.live() && !state.ending) else {
                return Ok(());
            };
            let Some(a) = state.answer.tracks.sounds.first() else {
                return Ok(());
            };
            (link, *a)
        };
        let result = self.audio.lock().unwrap().sound(
            &link.output,
            a.track,
            a.format,
            position as u32,
            captured(&link, when) as u32,
            data,
        );
        let mut state = self.state.lock().unwrap();
        if state.on(&link) && link.live() && !state.ending {
            result?;
            if !state.sounding {
                state.sounding = true;
                link.notify(Urgent::TrackReady {
                    track: a.track.id,
                    epoch: a.track.epoch,
                    picture: 0,
                    format: a.format,
                });
            }
        }
        Ok(())
    }

    fn video(
        &self,
        s: &Session,
        frame: &Encoded,
        latency: Duration,
        claims: &mut Claims,
    ) -> Result<()> {
        let claim = claims.take(frame.presentation, frame.ready_at);
        let mut video = self.video.lock().unwrap();
        let desc = describe(s);
        let (link, track) = {
            let mut state = self.state.lock().unwrap();
            let Some(link) = state
                .link
                .upgrade()
                .filter(|link| link.live() && !state.parked())
            else {
                return Ok(());
            };
            let Some(p) = state.answer.tracks.pictures.first() else {
                return Ok(());
            };
            let mut track = p.track;
            if state.ready
                && let Some(old) = video.description
                && old != desc
            {
                let reason = if old.width != desc.width
                    || old.height != desc.height
                    || old.rate_millihz != desc.rate_millihz
                {
                    reason::SIZE
                } else if old.codec != desc.codec {
                    reason::CODEC
                } else {
                    reason::COLOUR
                };
                track.epoch = track
                    .epoch
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("picture epoch exhausted"))?;
                state.answer.tracks.pictures[0].track = track;
                crate::launch::plan::apply(&mut state.answer.plan, &s.effective_config());
                state.ready = false;
                link.notify(Urgent::TrackChanged {
                    track: track.id,
                    epoch: track.epoch,
                    format: 0,
                    reason,
                });
            }
            if !state.ready && !frame.idr {
                s.request_host_keyframe();
                return Ok(());
            }
            (link, track)
        };
        if video.epoch != track.epoch {
            video.number = 0;
            video.epoch = track.epoch;
        }
        video.description = Some(desc);
        video.number = video.number.wrapping_add(1);
        let number = video.number;
        let when = claim.as_ref().map(|c| c.presented).or(frame.presentation);
        let head = PictureHead {
            kind: if frame.idr {
                PictureKind::Keyframe
            } else if frame.after_invalidation {
                PictureKind::Recovery
            } else {
                PictureKind::Follows
            },
            description: frame.idr.then_some(desc),
            captured_us: when.map_or_else(|| link.output.now(), |at| captured(&link, at)),
            reference: if frame.idr { 0 } else { number.wrapping_sub(1) },
            timed_picture: number,
            encode_us: frame
                .latency
                .unwrap_or(latency)
                .as_micros()
                .min(u32::MAX as u128) as u32,
        };
        if link.hello.kinds.contains(&kind::BESIDE) {
            s.frame_warp.tag(number, when);
            let outgoing = s.frame_warp.take_outgoing();
            let mut send = |item, data: &[u8]| {
                // Optional information never holds up a subsequent picture.
                let _ = video
                    .beside
                    .beside(&link.output, track, number, track.epoch, item, data);
            };
            for tags in &outgoing.tags {
                send(item::WARP_TAGS, tags);
            }
            for meta in &outgoing.metas {
                send(item::WARP_META, meta);
            }
            for cover in &outgoing.covers {
                send(item::MOTION, cover);
            }
            if let Some(mask) = &outgoing.mask {
                send(item::WARP_MASK, mask);
            }
        }
        let fec = s
            .video_fec_percent(frame.idr || frame.after_invalidation, frame.wire_len())
            .min(100) as u8;
        let kbps = s.paced_bitrate();
        let needed = u64::from(kbps) * 10 * (100 + u64::from(fec));
        let pace = network_pacing::rate_bps(0, kbps, 0, s.config.client_wireless, needed);
        let result = video.packets.send(
            &link.output,
            Frame {
                track,
                number,
                head,
                data: frame.payload()?,
                fec,
                rate_bps: s.adaptive_pacing_bps(pace),
                period: s.stream_mode().period(),
            },
            || !s.stopping() && link.live() && self.state.lock().unwrap().sending(&link, track),
        );
        let mut state = self.state.lock().unwrap();
        if state.sending(&link, track) && link.live() && result? && !state.ready {
            state.ready = true;
            link.notify(Urgent::TrackReady {
                track: track.id,
                epoch: track.epoch,
                picture: number,
                format: 0,
            });
        }
        Ok(())
    }
}
