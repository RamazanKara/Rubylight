//! The shared audio and video workers submit independently. A change of
//! attachment interrupts even a paced keyframe at the next batch.
use super::{Active, State};
use crate::media::{
    Link,
    packet::{Frame, Pictures, Small},
};
use anyhow::Result;
use butterpollo_media_policy::{encoded::Encoded, network_pacing, performance::Claims};
use butterpollo_session::session::timing_report::NativeOrigin;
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
    pub(super) packets: Pictures,
    pub(super) recent: Option<Encoded>,
    previous_us: u32,
    model: u16,
    beside: Small,
    number: u32,
    encoder_frame: u64,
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
        bits: n.bit_depth(),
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
        primaries: match n.color_matrix() {
            0 => 6,
            2 => 9,
            _ => 1,
        },
        transfer: if n.hlg() {
            18
        } else if n.hdr {
            16
        } else {
            1
        },
        matrix: match n.color_matrix() {
            0 => 6,
            2 => 9,
            _ => 1,
        },
        setup: if n.codec == 3 {
            u32::from_str_radix(rubylight_protocol::pyrowave::BITSTREAM_ID, 16)
                .expect("PyroWave bitstream id")
        } else {
            0
        },
        hdr: if n.hdr { n.hdr_format } else { 0 },
        hdr_values: [0; 13],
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
    pub(super) fn sending(&self, link: &Link, track: Track) -> bool {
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

impl NativeOrigin for Active {
    fn next_picture(&self) -> Option<(u32, u16, u32, Instant)> {
        let video = self.video.try_lock().ok()?;
        let state = self.state.try_lock().ok()?;
        let link = state.link.upgrade()?;
        let epoch = state.answer.tracks.pictures.first()?.track.epoch;
        let number = if video.epoch == epoch {
            video.number.wrapping_add(1)
        } else {
            1
        };
        let path = link
            .output
            .picture_path
            .load(std::sync::atomic::Ordering::Acquire);
        Some((number, epoch, path as u32, link.output.start))
    }
}

impl Sink for Active {
    fn input_session(&self) -> Option<Arc<Session>> {
        self.session()
            .filter(|s| !s.launch.sound_only() && !s.launch.isolated)
    }
    fn input(&self, desk: &mut butterpollo_stream::stream::native::InputDesk<'_>) {
        self.poll_input(desk);
    }
    fn stop_input(&self) {
        self.silence_pads();
    }
    fn attached(self: Arc<Self>, session: &Arc<Session>) {
        let source = Arc::downgrade(&self);
        let _ = session.timing_report.native.set(source);
        if (!session.launch.sound_only() || session.launch.mic_only())
            && let Some(host) = self.host.upgrade()
            && let Some(media) = &host.pipeline
        {
            let _ = self
                .screen
                .set(butterpollo_stream::stream::native::Screen::watch(
                    media, &host.h,
                ));
        }
        let _ = self.session.set(Arc::downgrade(session));
        let mut state = self.state.lock().unwrap();
        state.access_warning =
            butterpollo_stream::extensions::access_notice_stream(&session.launch).then_some(0);
        session.timing_report.attachment.store(
            u64::from(state.answer.attachment.id),
            std::sync::atomic::Ordering::Release,
        );
        if state.ending {
            session.stop();
        }
    }
    fn ended(&self, failed: bool) {
        use butterpollo_session::session::session_return::Switch;
        self.silence_pads();
        let switch = self.session_switch_decision();
        let mut state = self.state.lock().unwrap();
        let reason = if self.host.upgrade().is_some_and(|service| {
            service.h.moves.owner_revision() != state.answer.attachment.owner_revision
        }) {
            reason::MOVED
        } else if switch == Switch::StaysAway {
            reason::GONE
        } else if failed {
            reason::ENCODER
        } else if state.ending && state.lost.is_none() {
            reason::ASKED
        } else {
            reason::GONE
        };
        state.ending = true;
        if let Some(link) = state.link.upgrade()
            && link
                .current()
                .is_some_and(|active| std::ptr::eq(active.as_ref(), self))
        {
            link.voice_track
                .store(0, std::sync::atomic::Ordering::Release);
            link.output.end_stream();
            if self.session.get().is_none() {
                // Refused at the last PLAY gate. No track ever started.
                *link.active.lock().unwrap() = None;
                return;
            }
            if self.session().is_some_and(|s| s.access_ended())
                && self.send_access_ended_locked(&mut state, &link)
            {
                self.wake.notify_all();
                return;
            }
            if switch == Switch::ComesBack && self.send_session_switch_locked(&mut state, &link) {
                self.wake.notify_all();
                return;
            }
            if state.session_switch_sent {
                self.wake.notify_all();
                return;
            }
            for track in state
                .answer
                .tracks
                .pictures
                .iter()
                .map(|p| p.track)
                .chain(state.answer.tracks.sounds.iter().map(|s| s.track))
                .chain(state.answer.tracks.microphone)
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
            .map_or_else(|| ([0, 0, 0, 0], 0).into(), |link| link.output.peer())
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
        let Some(session) = self.session().filter(|s| !s.stopping()) else {
            return Ok(());
        };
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
        if !link.viewer() {
            self.stop(&mut self.state.lock().unwrap());
            return Ok(());
        }
        let result = self.audio.lock().unwrap().sound(
            &link.output,
            a.track,
            a.format,
            position as u32,
            captured(&link, when) as u32,
            data,
        );
        let mut state = self.state.lock().unwrap();
        if state.on(&link) && !session.stopping() && link.live() && !state.ending && link.viewer() {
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
        frame: Encoded,
        latency: Duration,
        claims: &mut Claims,
    ) -> Result<()> {
        let claim = claims.take(frame.presentation, frame.ready_at);
        let mut video = self.video.lock().unwrap();
        video.encoder_frame = video.encoder_frame.wrapping_add(1);
        let encoder_frame = video.encoder_frame;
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
                state.feedback.reset(track.epoch);
                link.notify(Urgent::TrackChanged {
                    track: track.id,
                    epoch: track.epoch,
                    format: 0,
                    reason,
                });
            }
            if !state.ready && !frame.idr {
                if !s.idr.load(std::sync::atomic::Ordering::Acquire) {
                    s.request_host_keyframe();
                }
                return Ok(());
            }
            (link, track)
        };
        if !link.viewer() {
            self.stop(&mut self.state.lock().unwrap());
            return Ok(());
        }
        if video.epoch != track.epoch {
            video.previous_us = 0;
            video.number = 0;
            video.epoch = track.epoch;
        }
        video.description = Some(desc);
        video.number = video.number.wrapping_add(1);
        let number = video.number;
        let reference = self.refs.lock().unwrap().record(
            track.epoch,
            number,
            encoder_frame,
            frame.idr,
            frame.ltr_marked,
            frame.after_invalidation,
        );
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
            reference,
            timed_picture: number.wrapping_sub(1),
            encode_us: video.previous_us,
        };
        video.previous_us = frame
            .latency
            .unwrap_or(latency)
            .as_micros()
            .min(u32::MAX as u128) as u32;
        if link.hello.kinds.contains(&kind::BESIDE) {
            s.frame_warp.tag(number, when);
            let outgoing = s.frame_warp.take_outgoing();
            use rubylight_native::wire::record::Message;
            use rubylight_protocol::{frame_warp as warp, frame_warp_v2::FrameWarpV2Meta};
            if let Some(model) = outgoing.model
                && let Some(data) = warp::Model::decode(&model)
            {
                video.model = data.generation;
                link.notify(Urgent::Message(Message {
                    action: false,
                    scope: track.id,
                    epoch: track.epoch,
                    id: warp::FRAME_WARP_MODEL_MESSAGE_TYPE,
                    payload: &model,
                }));
            }
            let generation = video.model;
            let mut send = |item, picture, revision, data: &[u8]| {
                let _ = video
                    .beside
                    .beside(&link.output, track, picture, revision, item, data);
            };
            for tags in &outgoing.tags {
                // Already encoded by the host. Read the newest tag without
                // rebuilding a vector of tags on the picture worker.
                if let Some(last) = tags.last_chunk::<{ warp::TAG_BYTES }>() {
                    let picture = u32::from_le_bytes(last[..4].try_into().unwrap());
                    let revision = u16::from_le_bytes([tags[2], tags[3]]);
                    send(item::WARP_TAGS, picture, revision, tags);
                }
            }
            for meta in &outgoing.metas {
                if let Some(data) = FrameWarpV2Meta::decode(meta) {
                    send(item::WARP_META, data.frame, data.model_generation, meta);
                }
            }
            for cover in &outgoing.covers {
                if let Some(frame) = cover.get(4..8) {
                    send(
                        item::MOTION,
                        u32::from_le_bytes(frame.try_into().unwrap()),
                        0,
                        cover,
                    );
                }
            }
            if let Some(mask) = &outgoing.mask {
                send(item::WARP_MASK, number, generation, mask);
            }
        }
        let fec = s
            .video_fec_percent(frame.idr || frame.after_invalidation, frame.wire_len())
            .min(100) as u8;
        let kbps = s.paced_bitrate();
        let needed = u64::from(kbps) * 10 * (100 + u64::from(fec));
        let pace = network_pacing::rate_bps(0, kbps, 0, s.config.client_wireless, needed);
        let encode_dur = frame.latency.unwrap_or(latency);
        let period = s.stream_mode().period();
        let captured_us = head.captured_us;
        let result = video.packets.send_timed(
            &link.output,
            Frame {
                track,
                number,
                head,
                data: frame.payload()?,
                fec,
                rate_bps: s.adaptive_pacing_bps(pace),
                period,
            },
            || !s.stopping() && link.live() && self.state.lock().unwrap().sending(&link, track),
            true,
        );
        if let Some(t) = video.packets.timing.take() {
            use std::sync::atomic::Ordering;
            let ok = matches!(result, Ok(true));
            let encode_us = encode_dur.as_micros().min(u128::from(u64::MAX)) as u64;
            s.stats.latency_us.store(encode_us, Ordering::Relaxed);
            if t.sent_packets > 0 {
                s.stats
                    .packets
                    .fetch_add(t.sent_packets as u64, Ordering::Relaxed);
                s.stats
                    .bytes
                    .fetch_add(t.sent_bytes as u64, Ordering::Relaxed);
                s.record_link_sent(number, t.sent_packets, t.sent_bytes as u64);
            }
            if ok {
                s.stats.frames.fetch_add(1, Ordering::Relaxed);
                s.stats
                    .video_frame
                    .store(encoder_frame.wrapping_add(1), Ordering::Release);
            } else {
                s.stats.frames_abandoned.fetch_add(1, Ordering::Relaxed);
            }
            let stamps = claim.as_ref().filter(|_| ok).map(|c| {
                let mut stamps = c.sent(
                    frame.ready_at.unwrap_or(t.packetized),
                    t.packetized,
                    t.first.unwrap_or(t.last),
                    t.last,
                );
                stamps.prepared = t.prepared;
                stamps
            });
            let claimed = claim
                .as_ref()
                .map(|c| c.claimed)
                .unwrap_or_else(|| t.packetized.checked_sub(encode_dur).unwrap_or(t.packetized));
            let age_us = claim.as_ref().map_or(0, |c| {
                c.claimed
                    .saturating_duration_since(c.presented)
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64
            });
            let host_us = t
                .packetized
                .saturating_duration_since(claimed)
                .as_micros()
                .min(u128::from(u64::MAX)) as u64;
            let sent_us = t
                .last
                .saturating_duration_since(claimed)
                .as_micros()
                .min(u128::from(u64::MAX)) as u64;
            let moonlight_host_us = claim
                .as_ref()
                .filter(|_| ok)
                .and_then(|c| t.packetized.checked_duration_since(c.key))
                .map_or(0, |d| {
                    (d.as_micros().min(u128::from(u64::MAX)) as u64).max(1)
                });
            let rtp_timestamp = ((u128::from(captured_us) * 9) / 100) as u32;
            let record_epoch = s.media_epoch.read().unwrap().unwrap_or(link.output.start);
            s.record_video_frame_sent(
                number,
                rtp_timestamp,
                t.last,
                butterpollo_media_policy::performance::Timing {
                    period,
                    encode: encode_us,
                    host: host_us,
                    age: age_us,
                    sent: sent_us,
                },
                t.sent_bytes as u64,
                stamps.as_ref(),
                moonlight_host_us,
                record_epoch,
                !ok,
            );
            s.timing_report
                .record(|| butterpollo_session::session::timing_report::Sample {
                    wire: number,
                    epoch: track.epoch,
                    path: link.output.picture_path.load(Ordering::Acquire) as u32,
                    clock: link.output.start,
                    at: t.last,
                    stamps,
                    first: t.first,
                    rtp: None,
                    bytes: frame.wire_len(),
                    kind: if frame.idr {
                        1
                    } else if frame.after_invalidation {
                        3
                    } else {
                        2
                    },
                    abandoned: !ok,
                    shards: Some(t.shards),
                });
        }
        let is_recovery = frame.idr || frame.after_invalidation;
        // Ownership moves from the encoder pool for at most one picture.
        // A retry can read it without keeping a second plaintext slab.
        video.recent = result.as_ref().is_ok_and(|sent| *sent).then_some(frame);
        let mut state = self.state.lock().unwrap();
        if state.sending(&link, track) && !s.stopping() && link.live() && link.viewer() && result? {
            if is_recovery {
                state.feedback.on_keyframe_sent(track.epoch, Instant::now());
            }
            if !state.ready {
                state.ready = true;
                butterpollo_stream::stream::first_picture::sent(s);
                link.notify(Urgent::TrackReady {
                    track: track.id,
                    epoch: track.epoch,
                    picture: number,
                    format: 0,
                });
            }
        }
        Ok(())
    }
}
