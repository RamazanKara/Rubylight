//! Decoder buffers refer to the assembled picture. AVC and HEVC decoders
//! can take parameter sets individually, other codecs get a single range.
use super::*;
use nightjar_engine::video::{BufferType, FrameBuffer};
use rubylight_native::wire::{
    datagram::item,
    picture::{HDR_VALUES, PictureKind, codec},
};
use rubylight_protocol::{
    cursor_shape::CursorState,
    frame_warp::{Mask, Tags},
    frame_warp_v2::FrameWarpV2Meta,
    motion_cover::Moves,
};

fn next(data: &[u8], start: usize) -> Option<(usize, usize)> {
    let i = data.get(start..)?.windows(3).position(|w| w == [0, 0, 1])? + start;
    let prefix = if i > start && data[i - 1] == 0 {
        i - 1
    } else {
        i
    };
    (i + 3 < data.len()).then_some((prefix, i + 3))
}

fn buffers(data: &[u8], codec: u8, out: &mut Vec<FrameBuffer>) {
    let mut pos = 0;
    if matches!(codec, codec::H264 | codec::HEVC) {
        while let Some((at, nal)) = next(data, pos) {
            let kind = match (codec, data[nal] & 31, (data[nal] >> 1) & 63) {
                (codec::H264, 7, _) | (codec::HEVC, _, 33) => BufferType::Sps,
                (codec::H264, 8, _) | (codec::HEVC, _, 34) => BufferType::Pps,
                (codec::HEVC, _, 32) => BufferType::Vps,
                _ => break,
            };
            // Parameter sets are a small prefix, not an unbounded NAL list.
            if pos != at || out.len() == 16 {
                break;
            }
            let end = next(data, nal + 1).map_or(data.len(), |(n, _)| n);
            out.push(FrameBuffer {
                kind,
                range: at..end,
            });
            pos = end;
        }
    }
    if pos < data.len() {
        out.push(FrameBuffer {
            kind: BufferType::PicData,
            range: pos..data.len(),
        });
    }
}

fn host_processing_tenths_ms(encode_us: u32) -> u16 {
    if encode_us == 0 {
        0
    } else {
        ((u64::from(encode_us) + 50) / 100).clamp(1, u64::from(u16::MAX)) as u16
    }
}

impl Source {
    pub(super) fn frame(
        &mut self,
        picture: Picture,
        active: &Active,
        config: &SessionConfig,
        shared: &Shared,
        now: u64,
    ) -> Option<Frame> {
        let p = &active.answer.plan.pictures[0];
        let key = picture.head.kind == PictureKind::Keyframe;
        if let Some(desc) = picture.head.description
            && (desc.codec != p.codec
                || desc.width != p.width
                || desc.height != p.height
                || desc.bits != p.bits
                || desc.chroma != p.chroma)
        {
            shared.terminate(error::UNUSABLE_ANSWER);
            return None;
        }
        if let Some(desc) = picture.head.description {
            let enabled = desc.hdr != 0;
            let metadata = (enabled && desc.flags & HDR_VALUES != 0).then(|| {
                let [
                    rx,
                    ry,
                    gx,
                    gy,
                    bx,
                    by,
                    wx,
                    wy,
                    max,
                    min,
                    light,
                    average,
                    full,
                ] = desc.hdr_values;
                nightjar_engine::control::HdrMetadata {
                    display_primaries: [(rx, ry), (gx, gy), (bx, by)],
                    white_point: (wx, wy),
                    max_display_luminance: max,
                    min_display_luminance: min,
                    max_content_light_level: light,
                    max_frame_average_light_level: average,
                    max_full_frame_luminance: full,
                }
            });
            let next = (enabled, metadata);
            let old = std::mem::replace(&mut *active.hdr.lock().unwrap(), next);
            if old != next {
                shared
                    .listener
                    .control_event(ControlEvent::HdrMode { enabled, metadata });
            }
        }
        let warp = config.frame_warp.as_ref();
        self.video.metadata(&picture, |kind, _, bytes| match kind {
            item::CURSOR => {
                if let Some(state) = CursorState::decode(bytes) {
                    shared
                        .listener
                        .control_event(ControlEvent::CursorState(state));
                }
            }
            item::WARP_TAGS => {
                if let (Some(w), Some(tags)) = (warp, Tags::decode(bytes)) {
                    w.on_tags(&tags);
                }
            }
            item::WARP_META => {
                if let (Some(w), Some(meta)) = (warp, FrameWarpV2Meta::decode(bytes)) {
                    w.on_meta(meta);
                }
            }
            item::WARP_MASK => {
                if let (Some(w), Some(mask)) = (warp, Mask::decode(bytes)) {
                    w.on_mask(mask);
                }
            }
            item::MOTION => {
                if let (Some(w), Some(moves)) = (warp, Moves::decode(bytes)) {
                    w.on_moves(&moves);
                }
            }
            _ => {}
        });
        let mut parts = self.buffers.pop().unwrap_or_default();
        let mut enqueued = now;
        if key {
            // Even two keyframes in one batch must identify different anchors.
            self.key_us = now.max(self.key_us + 1);
            enqueued = self.key_us;
            buffers(picture.data.as_slice(), p.codec, &mut parts);
        } else {
            parts.push(FrameBuffer {
                kind: BufferType::PicData,
                range: 0..picture.data.as_slice().len(),
            });
        }
        let stamp = picture.head.captured_us;
        let time = if stamp == 0 { now } else { stamp };
        let pts = time.saturating_sub(*self.origin.get_or_insert(time));
        Some(Frame {
            number: picture.number,
            frame_type: if key { FrameType::Idr } else { FrameType::P },
            after_invalidation: picture.head.kind == PictureKind::Recovery,
            receive_time_us: picture.received_us,
            enqueue_time_us: enqueued,
            presentation_time_us: pts,
            rtp_timestamp: ((u128::from(pts) * 9) / 100) as u32,
            capture_start_host_us: stamp,
            data: picture.data,
            buffers: parts,
            hdr_active: p.hdr != 0,
            colorspace: config.stream.color_space as u8,
            ltr: false,
            host_processing_latency: host_processing_tenths_ms(picture.head.encode_us),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_only_the_parameter_set_prefix() {
        let mut out = vec![];
        let data = [0, 0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 0, 0, 1, 0x65, 1];
        buffers(&data, codec::H264, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].range, 0..6);
        assert_eq!(out[1].kind, BufferType::Pps);
        assert_eq!(out[2].range, 10..15);
    }

    #[test]
    fn converts_encode_us_to_tenths_ms() {
        assert_eq!(host_processing_tenths_ms(0), 0);
        assert_eq!(host_processing_tenths_ms(1), 1);
        assert_eq!(host_processing_tenths_ms(49), 1);
        assert_eq!(host_processing_tenths_ms(2_340), 23);
        assert_eq!(host_processing_tenths_ms(2_350), 24);
        assert_eq!(host_processing_tenths_ms(u32::MAX), u16::MAX);
    }
}
