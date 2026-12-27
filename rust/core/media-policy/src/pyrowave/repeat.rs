//! Static repeat-frame caching and 3-bit PyroWave sequence-counter patching.
//!
//! When constant-rate capture or frame pacing repeats an unchanged frame in
//! record-framed PyroWave mode, the first repeat caches the flat wire bytes
//! and every non-padding record's sequence-byte offset. Subsequent identical
//! repeats copy the cached frame from `frame_pool`, advance `seq_offset`
//! modulo 8, and patch the 3-bit sequence counter in place without running
//! colour conversion, Vulkan encoding, or record framing. Future fresh encodes
//! from the SDK shift their raw sequence counter by `seq_offset` before
//! framing so the decoder observes a strictly monotonic `(seq + 1) & 7` stream.

use super::{Payload, visit_records, word};
use crate::{
    capture_policy::picture::{Pixel, PointerShape, quantize_sdr_white_nits},
    overlay::Overlay,
};
use anyhow::Result;
use std::sync::Arc;

#[inline]
fn patch_byte(byte3: u8, seq: u8) -> u8 {
    (byte3 & 0x8f) | ((seq & 7) << 4)
}

/// The same complete record validation as packet framing. Remember byte 3 of
/// the header and each non-padding record, before changing any of them.
fn sequence_offsets(bytes: &[u8], offsets: &mut Vec<usize>) -> Result<u8> {
    offsets.clear();
    if bytes.len() >= 8 {
        let records = (word(bytes, 4) & 0x00ff_ffff) as usize;
        offsets.reserve((records + 1).min(65_536).min(bytes.len() / 8));
    }
    offsets.push(3);
    visit_records(&mut Payload::Bytes(bytes).reader(), |record| {
        offsets.push(record.offset + 3);
    })?;
    Ok((bytes[3] >> 4) & 7)
}

#[cfg(test)]
fn scan_sequence_offsets(bytes: &[u8]) -> Result<(u8, Vec<usize>)> {
    let mut offsets = Vec::new();
    let seq = sequence_offsets(bytes, &mut offsets)?;
    Ok((seq, offsets))
}

/// Shifts the 3-bit sequence counter in the header and every non-padding record
/// of `bytes` by `+delta` modulo 8 in place, skipping `0xFFFF_FFFF` padding.
/// Validates the bitstream in a single pass while recording byte-3 offsets into
/// `scratch` so errors leave `bytes` untouched and valid frames avoid a second
/// full-buffer record walk.
fn shift_sequence_with_scratch(
    bytes: &mut [u8],
    delta: u8,
    scratch: &mut Vec<usize>,
) -> Result<()> {
    let delta = delta & 7;
    if delta == 0 {
        return Ok(());
    }
    let old_seq = sequence_offsets(bytes, scratch)?;
    let new_seq = (old_seq + delta) & 7;
    for &byte_offset in scratch.iter() {
        bytes[byte_offset] = patch_byte(bytes[byte_offset], new_seq);
    }
    Ok(())
}

/// Shifts the 3-bit sequence counter in the header and every non-padding record
/// of `bytes` by `+delta` modulo 8 in place, skipping `0xFFFF_FFFF` padding.
/// Validates the bitstream before mutating any byte so errors leave `bytes`
/// untouched.
#[cfg(test)]
fn shift_sequence(bytes: &mut [u8], delta: u8) -> Result<()> {
    let mut scratch = Vec::new();
    shift_sequence_with_scratch(bytes, delta, &mut scratch)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorKey {
    position: [i32; 2],
    width: u32,
    height: u32,
    logic: bool,
    sdr_white_nits: u16,
    pixels_ptr: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OverlayKey {
    revision: u64,
    origin: [u32; 2],
    size: [u32; 2],
    scale: u32,
    rgba_ptr: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MetaKey {
    source: (u32, u32, Pixel),
    display_in_hdr: Option<bool>,
    origin: u64,
    ready: Option<(usize, u64)>,
    luminance: [u32; 2],
    peak: u16,
    cursor: Option<CursorKey>,
    overlay: Option<OverlayKey>,
    kbps: u32,
}

/// A borrowed capture. The platform supplies its own texture and, where
/// applicable, the identity and value of its ready fence.
pub struct Frame<'a, T> {
    pub texture: &'a Arc<T>,
    pub source: (u32, u32, Pixel),
    pub display_in_hdr: Option<bool>,
    pub origin: u64,
    pub ready: Option<(usize, u64)>,
    pub cursor: Option<PointerShape<'a>>,
}

/// Compare any number of in-flight frames without retaining their textures.
pub struct Candidate<'a, T> {
    texture: &'a Arc<T>,
    cursor_pixels: Option<&'a Arc<[u8]>>,
    meta: MetaKey,
}

impl<T> Candidate<'_, T> {
    /// Windows uses both luminance values for white and linear scale.
    pub fn with_peak(mut self, peak: u16) -> Self {
        self.meta.peak = peak;
        self
    }
}

impl<'a, T> Frame<'a, T> {
    pub fn candidate(
        self,
        luminance: [f32; 2],
        overlay: Option<&Overlay>,
        kbps: u32,
    ) -> Candidate<'a, T> {
        let meta = MetaKey {
            source: self.source,
            display_in_hdr: self.display_in_hdr,
            origin: self.origin,
            ready: self.ready,
            luminance: luminance.map(f32::to_bits),
            peak: 0,
            cursor: self.cursor.as_ref().map(|cursor| CursorKey {
                position: cursor.position,
                width: cursor.width,
                height: cursor.height,
                logic: cursor.logic,
                sdr_white_nits: quantize_sdr_white_nits(cursor.sdr_white_nits),
                pixels_ptr: Arc::as_ptr(cursor.pixels).cast::<u8>() as usize,
            }),
            overlay: overlay.map(|overlay| OverlayKey {
                revision: overlay.revision,
                origin: overlay.origin,
                size: overlay.size,
                scale: overlay.scale,
                rgba_ptr: Arc::as_ptr(&overlay.rgba).cast::<u8>() as usize,
            }),
            kbps,
        };
        Candidate {
            texture: self.texture,
            cursor_pixels: self.cursor.map(|c| c.pixels),
            meta,
        }
    }
}

/// Keep the texture and cursor/overlay images alive while encoding or caching
/// so their allocations cannot be recycled and mistaken for the same picture.
#[derive(Clone)]
pub struct RepeatKey<T> {
    source_texture: Arc<T>,
    _cursor_pixels: Option<Arc<[u8]>>,
    _overlay_rgba: Option<Arc<[u8]>>,
    meta: MetaKey,
}

impl<T> std::fmt::Debug for RepeatKey<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepeatKey")
            .field("texture", &(Arc::as_ptr(&self.source_texture) as usize))
            .field("meta", &self.meta)
            .finish()
    }
}

impl<T> PartialEq for RepeatKey<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source_texture, &other.source_texture) && self.meta == other.meta
    }
}
impl<T> Eq for RepeatKey<T> {}

impl<T> Candidate<'_, T> {
    /// Only a miss needs to retain the pictures for the SDK submission.
    pub fn retain(&self, overlay: Option<&Overlay>) -> RepeatKey<T> {
        RepeatKey {
            source_texture: self.texture.clone(),
            _cursor_pixels: self.cursor_pixels.cloned(),
            _overlay_rgba: overlay.map(|o| o.rgba.clone()),
            meta: self.meta,
        }
    }
}

impl<T> RepeatKey<T> {
    pub fn matches(&self, candidate: &Candidate<'_, T>) -> bool {
        Arc::ptr_eq(&self.source_texture, candidate.texture) && self.meta == candidate.meta
    }
}

struct CachedFrame<T> {
    key: RepeatKey<T>,
    bytes: Vec<u8>,
    sdk_seq: u8,
    seq_offsets: Vec<usize>,
}

/// Per-encoder repeat-frame cache and persistent 3-bit sequence offset.
pub struct RepeatCache<T> {
    cached: Option<CachedFrame<T>>,
    /// Reusable payload buffer preserved across `clear()` and `store()` so
    /// repeat-frame caching avoids allocating a fresh `Vec<u8>` every frame.
    spare_bytes: Vec<u8>,
    /// Both shifting and caching collect the same offsets. Move this buffer
    /// into a cached frame, then reclaim it on replacement or eviction.
    shift_scratch: Vec<usize>,
    seq_offset: u8,
}

impl<T> Default for RepeatCache<T> {
    fn default() -> Self {
        Self {
            cached: None,
            spare_bytes: Vec::new(),
            shift_scratch: Vec::new(),
            seq_offset: 0,
        }
    }
}

impl<T> RepeatCache<T> {
    /// Drop the cached frame while preserving `seq_offset` (and retaining the
    /// payload buffer's capacity for reuse) so subsequent SDK frames continue
    /// monotonically from the last emitted sequence number.
    pub fn clear(&mut self) {
        if let Some(old) = self.cached.take() {
            self.spare_bytes = old.bytes;
            self.spare_bytes.clear();
            if old.seq_offsets.capacity() > self.shift_scratch.capacity() {
                self.shift_scratch = old.seq_offsets;
            }
        }
    }

    pub fn seq_offset(&self) -> u8 {
        self.seq_offset
    }

    pub fn shift_sequence(&mut self, bytes: &mut [u8], delta: u8) -> Result<()> {
        shift_sequence_with_scratch(bytes, delta, &mut self.shift_scratch)
    }

    /// Store the flat wire bytes emitted for a repeat frame whose raw SDK
    /// bitstream was shifted by `flight_seq_offset`, reusing any previously
    /// allocated byte storage.
    pub fn store(
        &mut self,
        key: RepeatKey<T>,
        payload: Payload<'_>,
        flight_seq_offset: u8,
    ) -> Result<()> {
        let len = payload.len();
        self.spare_bytes.resize(len, 0);
        payload.copy_to(0, &mut self.spare_bytes);
        let wire_seq = sequence_offsets(&self.spare_bytes, &mut self.shift_scratch)?;
        let seq_offsets = std::mem::take(&mut self.shift_scratch);
        let sdk_seq = (wire_seq + 8 - (flight_seq_offset & 7)) & 7;
        let bytes = std::mem::take(&mut self.spare_bytes);
        if let Some(old) = self.cached.replace(CachedFrame {
            key,
            bytes,
            sdk_seq,
            seq_offsets,
        }) {
            self.spare_bytes = old.bytes;
            self.spare_bytes.clear();
            self.shift_scratch = old.seq_offsets;
        }
        Ok(())
    }

    pub fn matches(&self, candidate: &Candidate<'_, T>, limit: usize) -> bool {
        self.cached
            .as_ref()
            .is_some_and(|cached| cached.bytes.len() <= limit && cached.key.matches(candidate))
    }

    /// Emit a sequence-patched copy if both the key and the wire size fit.
    pub fn try_hit(&mut self, candidate: &Candidate<'_, T>, limit: usize) -> Option<Vec<u8>> {
        let cached = self.cached.as_ref()?;
        if cached.bytes.len() > limit || !cached.key.matches(candidate) {
            return None;
        }
        self.seq_offset = (self.seq_offset + 1) & 7;
        let target_seq = (cached.sdk_seq + self.seq_offset) & 7;
        let mut out = crate::frame_pool::copy(&cached.bytes);
        for &offset in &cached.seq_offsets {
            out[offset] = patch_byte(out[offset], target_seq);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyrowave::{Framing, PADDING};
    const HEADER_BIT: u32 = 0x8000_0000;

    /// Build a minimal valid PyroWave record bitstream with `seq`, `records`
    /// block records, and optional `padding_words` padding inserted after the
    /// first record.
    fn make_frame(
        seq: u8,
        width: u32,
        height: u32,
        records: usize,
        padding_words: Option<u32>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let w0 = HEADER_BIT
            | (u32::from(seq & 7) << 28)
            | (((height - 1) & 0x3fff) << 14)
            | ((width - 1) & 0x3fff);
        let w1 = records as u32;
        out.extend_from_slice(&w0.to_le_bytes());
        out.extend_from_slice(&w1.to_le_bytes());
        for i in 0..records {
            let words = 3u32; // 12 bytes (header + meta + 1 payload word)
            let rw0 = (u32::from(seq & 7) << 28) | ((words & 0xfff) << 16) | (i as u32 & 0xffff);
            let rw1 = (i as u32) << 8;
            out.extend_from_slice(&rw0.to_le_bytes());
            out.extend_from_slice(&rw1.to_le_bytes());
            out.extend_from_slice(&(0xa5a5_0000u32 | i as u32).to_le_bytes());
            if i == 0
                && let Some(pad_words) = padding_words
            {
                out.extend_from_slice(&PADDING.to_le_bytes());
                out.extend_from_slice(&pad_words.to_le_bytes());
                out.resize(out.len() + pad_words as usize * 4, 0);
            }
        }
        out
    }

    #[test]
    fn scan_and_patch_skip_padding_and_preserve_header_bits() -> Result<()> {
        let frame = make_frame(3, 1920, 1080, 4, Some(2));
        let (seq, offsets) = scan_sequence_offsets(&frame)?;
        assert_eq!(seq, 3);
        // Header byte 3 + 4 non-padding records = 5 offsets; padding skipped.
        assert_eq!(offsets.len(), 5);
        assert_eq!(offsets[0], 3);
        // Padding starts at offset 8 + 12 = 20 (bytes 20..36); must not be in offsets.
        assert!(!offsets.contains(&23));

        let mut patched = frame.clone();
        for &at in &offsets {
            patched[at] = patch_byte(patched[at], 6);
        }
        // Padding header word remains 0xFFFF_FFFF untouched.
        assert_eq!(word(&patched, 20), PADDING);
        // Header bit 31 and width/height bits are preserved while sequence became 6.
        assert_eq!(
            word(&patched, 0) & 0x8fff_ffff,
            word(&frame, 0) & 0x8fff_ffff
        );
        assert_eq!((word(&patched, 0) >> 28) & 7, 6);
        let (new_seq, new_offsets) = scan_sequence_offsets(&patched)?;
        assert_eq!((new_seq, new_offsets), (6, offsets));
        // Patched frame still passes media-policy's record parser cleanly.
        Framing::records(&patched, 1024, 1_000_000, false)?;
        Ok(())
    }

    #[test]
    fn shift_sequence_wraps_mod_8_across_all_pairs() -> Result<()> {
        for start in 0..8u8 {
            for delta in 0..8u8 {
                let mut frame = make_frame(start, 640, 360, 3, Some(1));
                let orig_header_other = word(&frame, 0) & 0x8fff_ffff;
                shift_sequence(&mut frame, delta)?;
                let (got, _) = scan_sequence_offsets(&frame)?;
                assert_eq!(got, (start + delta) & 7);
                assert_eq!(word(&frame, 0) & 0x8fff_ffff, orig_header_other);
                assert_eq!(word(&frame, 20), PADDING);
            }
        }
        Ok(())
    }

    #[test]
    fn repeat_cache_hits_and_fresh_resume_preserve_monotonic_sequence() -> Result<()> {
        let mut cache = RepeatCache::default();
        let texture = Arc::new(());
        let candidate = |origin| {
            Frame {
                texture: &texture,
                source: (320, 180, Pixel::Bgra8),
                display_in_hdr: None,
                origin,
                ready: None,
                cursor: None,
            }
            .candidate([80.0, 1000.0], None, 10_000)
        };
        let key = candidate(42);
        let mut sdk_seq = 0u8;
        let mut emitted = Vec::new();
        let limit = 1_000_000;

        // Frame 0: fresh SDK encode (not cached yet)
        let mut f0 = make_frame(sdk_seq, 320, 180, 2, None);
        sdk_seq = (sdk_seq + 1) & 7;
        shift_sequence(&mut f0, cache.seq_offset())?;
        emitted.push(scan_sequence_offsets(&f0)?.0);

        // Frame 1: repeat #1 (SDK encode at flight_seq_offset + store into RepeatCache)
        let flight_offset = cache.seq_offset();
        let mut f1 = make_frame(sdk_seq, 320, 180, 2, Some(1));
        sdk_seq = (sdk_seq + 1) & 7;
        shift_sequence(&mut f1, flight_offset)?;
        emitted.push(scan_sequence_offsets(&f1)?.0);
        cache.store(key.retain(None), f1.as_slice().into(), flight_offset)?;
        assert!(cache.matches(&key, limit));
        let bright = candidate(42).with_peak(1000);
        let dim = candidate(42).with_peak(650);
        assert!(!bright.retain(None).matches(&dim));
        assert!(!cache.matches(&dim, limit));
        assert!(!cache.matches(&key, f1.len() - 1));
        let first_ptr = cache.cached.as_ref().unwrap().bytes.as_ptr();
        let first_cap = cache.cached.as_ref().unwrap().bytes.capacity();
        let offsets = cache.cached.as_ref().unwrap().seq_offsets.as_ptr();
        // Clearing then storing another payload of equal or smaller size reuses the buffer allocation.
        cache.clear();
        cache.store(key.retain(None), f1.as_slice().into(), flight_offset)?;
        assert_eq!(cache.cached.as_ref().unwrap().bytes.as_ptr(), first_ptr);
        assert_eq!(cache.cached.as_ref().unwrap().bytes.capacity(), first_cap);
        assert_eq!(cache.cached.as_ref().unwrap().seq_offsets.as_ptr(), offsets);

        // Frames 2..=10: 9 consecutive cached repeat hits through RepeatCache::try_hit
        for _ in 0..9 {
            let hit = cache
                .try_hit(&key, limit)
                .expect("cached key must hit cleanly within limit");
            emitted.push(scan_sequence_offsets(&hit)?.0);
        }

        // Different key misses; clearing cache preserves seq_offset for subsequent fresh frames.
        assert!(cache.try_hit(&candidate(99), limit).is_none());
        assert_eq!(Arc::strong_count(&texture), 2);
        cache.clear();
        assert_eq!(Arc::strong_count(&texture), 1);

        // Frames 11..=13: fresh SDK encodes resume monotonically using preserved cache.seq_offset()
        for _ in 0..3 {
            let mut fresh = make_frame(sdk_seq, 320, 180, 2, None);
            sdk_seq = (sdk_seq + 1) & 7;
            shift_sequence(&mut fresh, cache.seq_offset())?;
            emitted.push(scan_sequence_offsets(&fresh)?.0);
        }

        let expected: Vec<u8> = (0..emitted.len()).map(|i| (i as u8) & 7).collect();
        assert_eq!(emitted, expected);
        Ok(())
    }

    #[test]
    fn scan_and_shift_reject_malformed_bitstreams() {
        // Short header
        assert!(scan_sequence_offsets(&[0; 4]).is_err());
        assert!(shift_sequence(&mut [0; 4], 1).is_err());

        // Missing header bit 31
        let mut bad = make_frame(1, 320, 180, 1, None);
        bad[3] &= 0x7f;
        assert!(scan_sequence_offsets(&bad).is_err());

        // Mismatched sequence in record 1
        let mut bad = make_frame(2, 320, 180, 2, None);
        bad[8 + 12 + 3] = patch_byte(bad[8 + 12 + 3], 5);
        assert!(scan_sequence_offsets(&bad).is_err());
        let before = bad.clone();
        assert!(shift_sequence(&mut bad, 1).is_err());
        assert_eq!(bad, before, "failed shift must leave bytes unchanged");

        // Wrong record count
        let mut bad = make_frame(0, 320, 180, 2, None);
        bad[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(scan_sequence_offsets(&bad).is_err());

        // Padding size past end of buffer
        let mut bad = make_frame(0, 320, 180, 2, Some(1));
        bad[24..28].copy_from_slice(&100u32.to_le_bytes());
        assert!(scan_sequence_offsets(&bad).is_err());
    }

    #[test]
    fn cursor_key_distinguishes_sdr_white_nits() {
        let base = CursorKey {
            position: [10, 20],
            width: 32,
            height: 32,
            logic: false,
            sdr_white_nits: quantize_sdr_white_nits(Some(200.0)),
            pixels_ptr: 0x2000,
        };
        let mut other = base;
        other.sdr_white_nits = quantize_sdr_white_nits(Some(300.0));
        assert_ne!(base, other);
        other.sdr_white_nits = quantize_sdr_white_nits(None);
        assert_ne!(base, other);
    }
}
