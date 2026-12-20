//! Dirty-rectangle tracking and atomic commit-mode rules for the KMS ARGB8888 overlay plane.
//!
//! Video and the stats/menu overlay live on separate KMS hardware planes, so an unchanged overlay
//! stays on screen with zero CPU work while video frames flip underneath it. When the overlay does
//! change (typically once a second), only the painted rectangle is cleared on the software canvas
//! and synced into the back dumb buffer, and an already-enabled overlay plane flips its `FB_ID`
//! without `DRM_MODE_ATOMIC_ALLOW_MODESET`.

/// Non-empty pixel rectangle `[x0..x1, y0..y1]` (`x0 < x1`, `y0 < y1`) within a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl DirtyRect {
    /// Clamps `[x0, y0, x1, y1]` to `0..width` and `0..height`, returning `None` when empty.
    pub fn clamped(bounds: [i32; 4], width: u32, height: u32) -> Option<Self> {
        let clamp_u32 = |v: i32, limit: u32| -> u32 {
            if v <= 0 {
                0
            } else {
                (v as u32).min(limit)
            }
        };
        let x0 = clamp_u32(bounds[0], width);
        let y0 = clamp_u32(bounds[1], height);
        let x1 = clamp_u32(bounds[2], width);
        let y1 = clamp_u32(bounds[3], height);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    /// True when `other` lies completely inside `self`.
    pub fn contains(self, other: Self) -> bool {
        self.x0 <= other.x0 && self.y0 <= other.y0 && self.x1 >= other.x1 && self.y1 >= other.y1
    }

    /// Smallest rectangle covering both `self` and `other`.
    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn area(self) -> u64 {
        u64::from(self.x1 - self.x0) * u64::from(self.y1 - self.y0)
    }

    fn touches_within(self, other: Self, gap: u32) -> bool {
        self.x0 <= other.x1.saturating_add(gap)
            && other.x0 <= self.x1.saturating_add(gap)
            && self.y0 <= other.y1.saturating_add(gap)
            && other.y0 <= self.y1.saturating_add(gap)
    }
}

/// Maximum disjoint dirty rectangles tracked per KMS overlay buffer before merging the closest pair.
pub const MAX_DIRTY_RECTS: usize = 4;

/// Pixel gap within which adjacent HUD rectangles merge into one span (avoids fragmenting
/// elements inside a single capsule while keeping a corner HUD and bottom toast disjoint).
const MERGE_GAP_PX: u32 = 16;

/// Bounded set of dirty rectangles on a KMS overlay surface or dumb buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRegion {
    rects: [DirtyRect; MAX_DIRTY_RECTS],
    len: usize,
}

impl Default for DirtyRegion {
    fn default() -> Self {
        Self {
            rects: [DirtyRect { x0: 0, y0: 0, x1: 0, y1: 0 }; MAX_DIRTY_RECTS],
            len: 0,
        }
    }
}

impl DirtyRegion {
    /// Clamps and coalesces raw `[x0, y0, x1, y1]` bounds into at most [`MAX_DIRTY_RECTS`] boxes.
    pub fn from_bounds(bounds: &[[i32; 4]], width: u32, height: u32) -> Self {
        let mut region = Self::default();
        for &b in bounds {
            if let Some(rect) = DirtyRect::clamped(b, width, height) {
                region.push(rect);
            }
        }
        region
    }

    /// Inserts `rect`, merging with any nearby/overlapping box or collapsing the lowest-waste pair
    /// when all [`MAX_DIRTY_RECTS`] slots are full.
    pub fn push(&mut self, mut rect: DirtyRect) {
        if rect.x0 >= rect.x1 || rect.y0 >= rect.y1 {
            return;
        }
        // Absorb any existing rects that overlap or sit within MERGE_GAP_PX; repeat since merging
        // may bridge two previously separate boxes.
        loop {
            let mut merged = false;
            let mut i = 0;
            while i < self.len {
                if rect.touches_within(self.rects[i], MERGE_GAP_PX) {
                    rect = rect.union(self.rects[i]);
                    self.len -= 1;
                    self.rects[i] = self.rects[self.len];
                    merged = true;
                } else {
                    i += 1;
                }
            }
            if !merged {
                break;
            }
        }
        if self.len < MAX_DIRTY_RECTS {
            self.rects[self.len] = rect;
            self.len += 1;
            return;
        }
        // All slots full: pick the pair among the existing rects and `rect` whose union adds the
        // fewest extra pixels.
        let mut candidates = [rect; MAX_DIRTY_RECTS + 1];
        candidates[..MAX_DIRTY_RECTS].copy_from_slice(&self.rects);
        candidates[MAX_DIRTY_RECTS] = rect;
        let mut best = (0usize, 1usize, u64::MAX);
        for i in 0..candidates.len() {
            for j in (i + 1)..candidates.len() {
                let u = candidates[i].union(candidates[j]);
                let waste = u.area().saturating_sub(candidates[i].area() + candidates[j].area());
                if waste < best.2 {
                    best = (i, j, waste);
                }
            }
        }
        let (a, b, _) = best;
        candidates[a] = candidates[a].union(candidates[b]);
        let mut out = 0;
        for (idx, &c) in candidates.iter().enumerate() {
            if idx != b {
                self.rects[out] = c;
                out += 1;
            }
        }
        self.len = MAX_DIRTY_RECTS;
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[DirtyRect] {
        &self.rects[..self.len]
    }

    /// True when every rectangle in `self` is completely contained inside `cover`.
    pub fn covered_by(&self, cover: DirtyRect) -> bool {
        self.as_slice().iter().all(|&r| cover.contains(r))
    }

    /// Removes all rectangles from `self` and returns the previous value.
    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }
}

/// Raw writable `ARGB8888` pixel buffer for direct CPU overlay painting without SDL's software
/// triangle fallback.
#[derive(Clone, Copy, Debug)]
pub struct SoftwareCanvas {
    pub pixels: *mut u8,
    pub pitch: usize,
    pub width: u32,
    pub height: u32,
}

/// Whether the KMS overlay plane already holds the current frame on screen with no pending hide/flip.
pub fn overlay_keeps_frame(engaged: bool, shown: bool, change: Option<bool>) -> bool {
    engaged && shown && change.is_none()
}

/// How an atomic commit updates the overlay plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayCommit {
    /// Overlay plane state and `FB_ID` stay as they are on screen.
    None,
    /// Overlay plane is already active on the CRTC at full size; only swap its `FB_ID`.
    FlipFb,
    /// Overlay plane is being enabled (`show: true`) or disabled (`show: false`), setting CRTC/rect.
    FullPlane { show: bool },
}

pub fn overlay_commit_mode(already_shown: bool, change: Option<bool>) -> OverlayCommit {
    match change {
        None => OverlayCommit::None,
        Some(true) if already_shown => OverlayCommit::FlipFb,
        Some(show) => OverlayCommit::FullPlane { show },
    }
}

/// ARGB8888 source canvas and write-combined destination dumb buffer.
pub struct OverlayBuffers {
    pub src: *const u8,
    pub src_pitch: usize,
    pub dst: *mut u8,
    pub dst_pitch: usize,
    pub width: u32,
    pub height: u32,
}

fn clamp_rect(rect: DirtyRect, width: u32, height: u32) -> Option<DirtyRect> {
    let r = DirtyRect {
        x0: rect.x0.min(width),
        y0: rect.y0.min(height),
        x1: rect.x1.min(width),
        y1: rect.y1.min(height),
    };
    (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
}

/// Zeroes `rect` (clamped to `width` x `height`) in an ARGB8888 buffer of stride `dst_pitch`.
///
/// # Safety
/// `dst` must be valid for `height` rows of `width * 4` bytes at stride `dst_pitch`.
pub unsafe fn clear_rect_bytes(
    dst: *mut u8,
    dst_pitch: usize,
    width: u32,
    height: u32,
    rect: DirtyRect,
) {
    let Some(r) = clamp_rect(rect, width, height) else { return };
    let start_byte = (r.x0 as usize) * 4;
    let len_bytes = ((r.x1 - r.x0) as usize) * 4;
    for row in r.y0 as usize..r.y1 as usize {
        // SAFETY: `r` is clamped to `width` x `height` and caller guarantees `dst` covers it.
        unsafe {
            std::ptr::write_bytes(dst.add(row * dst_pitch + start_byte), 0, len_bytes);
        }
    }
}

/// Updates `buffers.dst` so it contains `next_src` from `buffers.src` and zeros any stale pixels
/// left in `buffers.dst` from `prev_dst` outside `next_src`, touching no bytes outside
/// `prev_dst ∪ next_src` and writing each touched byte at most once in ascending address order.
///
/// # Safety
/// `buffers.src` and `buffers.dst` must be valid for `buffers.height` rows of `buffers.width * 4`
/// bytes at `buffers.src_pitch` and `buffers.dst_pitch` respectively, and must not overlap.
pub unsafe fn sync_overlay_rect(
    buffers: OverlayBuffers,
    prev_dst: Option<DirtyRect>,
    next_src: Option<DirtyRect>,
) {
    let OverlayBuffers { src, src_pitch, dst, dst_pitch, width, height } = buffers;
    let old = prev_dst.and_then(|r| clamp_rect(r, width, height));
    let new = next_src.and_then(|r| clamp_rect(r, width, height));
    match (old, new) {
        (None, None) => {}
        (Some(old), None) => {
            // SAFETY: caller guarantees `dst` covers `width` x `height` at `dst_pitch`.
            unsafe { clear_rect_bytes(dst, dst_pitch, width, height, old) };
        }
        (None, Some(new)) => {
            let start = (new.x0 as usize) * 4;
            let bytes = ((new.x1 - new.x0) as usize) * 4;
            for row in new.y0 as usize..new.y1 as usize {
                // SAFETY: `new` is clamped to `width` x `height`; `src` and `dst` do not overlap.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src.add(row * src_pitch + start),
                        dst.add(row * dst_pitch + start),
                        bytes,
                    );
                }
            }
        }
        (Some(old), Some(new)) => {
            let zero_span = |row: u32, x0: u32, x1: u32| {
                if x0 < x1 {
                    let start = (x0 as usize) * 4;
                    let bytes = ((x1 - x0) as usize) * 4;
                    // SAFETY: `x0..x1 <= width` and `row < height`.
                    unsafe { std::ptr::write_bytes(dst.add(row as usize * dst_pitch + start), 0, bytes) };
                }
            };
            let copy_span = |row: u32, x0: u32, x1: u32| {
                if x0 < x1 {
                    let start = (x0 as usize) * 4;
                    let bytes = ((x1 - x0) as usize) * 4;
                    // SAFETY: `x0..x1 <= width` and `row < height`; `src` and `dst` do not overlap.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            src.add(row as usize * src_pitch + start),
                            dst.add(row as usize * dst_pitch + start),
                            bytes,
                        );
                    }
                }
            };
            for row in old.y0..old.y1.min(new.y0) {
                zero_span(row, old.x0, old.x1);
            }
            for row in new.y0..new.y1 {
                if old.y0 <= row && row < old.y1 {
                    if old.x0 < new.x0 {
                        zero_span(row, old.x0, old.x1.min(new.x0));
                    }
                    copy_span(row, new.x0, new.x1);
                    if old.x1 > new.x1 {
                        zero_span(row, old.x0.max(new.x1), old.x1);
                    }
                } else {
                    copy_span(row, new.x0, new.x1);
                }
            }
            for row in old.y0.max(new.y1)..old.y1 {
                zero_span(row, old.x0, old.x1);
            }
        }
    }
}

/// Zeroes every rectangle in `region` (clamped to `width` x `height`) in an ARGB8888 buffer.
///
/// # Safety
/// `dst` must be valid for `height` rows of `width * 4` bytes at stride `dst_pitch`.
pub unsafe fn clear_region_bytes(
    dst: *mut u8,
    dst_pitch: usize,
    width: u32,
    height: u32,
    region: &DirtyRegion,
) {
    for &rect in region.as_slice() {
        // SAFETY: caller guarantees `dst` covers `width` x `height` at `dst_pitch`.
        unsafe { clear_rect_bytes(dst, dst_pitch, width, height, rect) };
    }
}

/// Merges a small unsorted list of `(x0, x1)` spans into disjoint, sorted spans in-place.
fn merge_spans(spans: &mut [(u32, u32)], len: usize) -> usize {
    if len <= 1 {
        return len;
    }
    spans[..len].sort_unstable_by_key(|&(x0, x1)| (x0, x1));
    let mut out = 0usize;
    for i in 1..len {
        let (x0, x1) = spans[i];
        if x0 <= spans[out].1 {
            spans[out].1 = spans[out].1.max(x1);
        } else {
            out += 1;
            spans[out] = (x0, x1);
        }
    }
    out + 1
}

/// Multi-rectangle counterpart of [`sync_overlay_rect`]: copies every pixel in `next_src` from
/// `buffers.src` into `buffers.dst` and zeroes any stale pixel in `prev_dst \ next_src`, touching
/// no bytes outside `prev_dst ∪ next_src` and writing each touched byte at most once in ascending
/// address order.
///
/// # Safety
/// `buffers.src` and `buffers.dst` must be valid for `buffers.height` rows of `buffers.width * 4`
/// bytes at `buffers.src_pitch` and `buffers.dst_pitch` respectively, and must not overlap.
pub unsafe fn sync_overlay_region(
    buffers: OverlayBuffers,
    prev_dst: &DirtyRegion,
    next_src: &DirtyRegion,
) {
    let OverlayBuffers { src, src_pitch, dst, dst_pitch, width, height } = buffers;
    let mut old_rects = [DirtyRect { x0: 0, y0: 0, x1: 0, y1: 0 }; MAX_DIRTY_RECTS];
    let mut old_len = 0usize;
    for &r in prev_dst.as_slice() {
        if let Some(c) = clamp_rect(r, width, height) {
            old_rects[old_len] = c;
            old_len += 1;
        }
    }
    let mut new_rects = [DirtyRect { x0: 0, y0: 0, x1: 0, y1: 0 }; MAX_DIRTY_RECTS];
    let mut new_len = 0usize;
    for &r in next_src.as_slice() {
        if let Some(c) = clamp_rect(r, width, height) {
            new_rects[new_len] = c;
            new_len += 1;
        }
    }
    if old_len == 0 && new_len == 0 {
        return;
    }
    let mut ys = [0u32; MAX_DIRTY_RECTS * 4];
    let mut y_len = 0usize;
    for &r in &old_rects[..old_len] {
        ys[y_len] = r.y0;
        ys[y_len + 1] = r.y1;
        y_len += 2;
    }
    for &r in &new_rects[..new_len] {
        ys[y_len] = r.y0;
        ys[y_len + 1] = r.y1;
        y_len += 2;
    }
    ys[..y_len].sort_unstable();
    let mut unique_y = 0usize;
    for i in 0..y_len {
        if unique_y == 0 || ys[i] != ys[unique_y - 1] {
            ys[unique_y] = ys[i];
            unique_y += 1;
        }
    }
    for band in ys[..unique_y].windows(2) {
        let (by0, by1) = (band[0], band[1]);
        if by0 >= by1 {
            continue;
        }
        let mut copies = [(0u32, 0u32); MAX_DIRTY_RECTS];
        let mut copy_len = 0usize;
        for &r in &new_rects[..new_len] {
            if r.y0 <= by0 && r.y1 >= by1 {
                copies[copy_len] = (r.x0, r.x1);
                copy_len += 1;
            }
        }
        copy_len = merge_spans(&mut copies, copy_len);

        let mut olds = [(0u32, 0u32); MAX_DIRTY_RECTS];
        let mut old_x_len = 0usize;
        for &r in &old_rects[..old_len] {
            if r.y0 <= by0 && r.y1 >= by1 {
                olds[old_x_len] = (r.x0, r.x1);
                old_x_len += 1;
            }
        }
        old_x_len = merge_spans(&mut olds, old_x_len);
        if copy_len == 0 && old_x_len == 0 {
            continue;
        }

        // Subtract `copies` from `olds` to obtain disjoint zero spans.
        let mut zeros = [(0u32, 0u32); MAX_DIRTY_RECTS * 2];
        let mut zero_len = 0usize;
        for &(mut ox0, ox1) in &olds[..old_x_len] {
            for &(cx0, cx1) in &copies[..copy_len] {
                if cx1 <= ox0 {
                    continue;
                }
                if cx0 >= ox1 {
                    break;
                }
                if ox0 < cx0 {
                    zeros[zero_len] = (ox0, cx0);
                    zero_len += 1;
                }
                ox0 = cx1.min(ox1);
                if ox0 >= ox1 {
                    break;
                }
            }
            if ox0 < ox1 {
                zeros[zero_len] = (ox0, ox1);
                zero_len += 1;
            }
        }

        // Merge sorted `copies` and `zeros` into strictly ascending x order for WC-friendly writes.
        let mut ops = [(0u32, 0u32, false); MAX_DIRTY_RECTS * 3];
        let mut op_len = 0usize;
        let (mut ci, mut zi) = (0usize, 0usize);
        while ci < copy_len || zi < zero_len {
            let take_copy = match (ci < copy_len, zi < zero_len) {
                (true, true) => copies[ci].0 < zeros[zi].0,
                (true, false) => true,
                _ => false,
            };
            if take_copy {
                ops[op_len] = (copies[ci].0, copies[ci].1, true);
                ci += 1;
            } else {
                ops[op_len] = (zeros[zi].0, zeros[zi].1, false);
                zi += 1;
            }
            op_len += 1;
        }

        for row in by0 as usize..by1 as usize {
            for &(x0, x1, is_copy) in &ops[..op_len] {
                let start = (x0 as usize) * 4;
                let bytes = ((x1 - x0) as usize) * 4;
                if is_copy {
                    // SAFETY: `x0..x1 <= width`, `row < height`; `src` and `dst` do not overlap.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            src.add(row * src_pitch + start),
                            dst.add(row * dst_pitch + start),
                            bytes,
                        );
                    }
                } else {
                    // SAFETY: `x0..x1 <= width`, `row < height`.
                    unsafe {
                        std::ptr::write_bytes(dst.add(row * dst_pitch + start), 0, bytes);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_mode_flips_fb_only_when_already_shown_and_uses_full_plane_on_edges() {
        assert_eq!(overlay_commit_mode(false, None), OverlayCommit::None);
        assert_eq!(overlay_commit_mode(true, None), OverlayCommit::None);
        assert_eq!(overlay_commit_mode(false, Some(true)), OverlayCommit::FullPlane { show: true });
        assert_eq!(overlay_commit_mode(true, Some(true)), OverlayCommit::FlipFb);
        assert_eq!(overlay_commit_mode(true, Some(false)), OverlayCommit::FullPlane { show: false });
        assert_eq!(overlay_commit_mode(false, Some(false)), OverlayCommit::FullPlane { show: false });

        assert!(overlay_keeps_frame(true, true, None));
        assert!(!overlay_keeps_frame(false, true, None));
        assert!(!overlay_keeps_frame(true, false, None));
        assert!(!overlay_keeps_frame(true, true, Some(false)));
    }

    #[test]
    fn disjoint_corner_move_across_double_buffers_clears_old_corner_without_touching_middle() {
        let (w, h) = (8u32, 8u32);
        let pitch = (w as usize) * 4;
        let mut canvas = vec![0u8; pitch * h as usize];
        let mut buf_a = vec![0xAAu8; pitch * h as usize];
        let mut buf_b = vec![0xAAu8; pitch * h as usize];

        let top_left = DirtyRect::clamped([0, 0, 2, 2], w, h).unwrap();
        let bottom_right = DirtyRect::clamped([6, 6, 8, 8], w, h).unwrap();

        // Paint top-left in canvas and sync into buf_b (prev = None).
        for y in 0..2usize {
            for x in 0..2usize {
                canvas[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&[1, 2, 3, 255]);
            }
        }
        unsafe {
            sync_overlay_rect(
                OverlayBuffers { src: canvas.as_ptr(), src_pitch: pitch, dst: buf_b.as_mut_ptr(), dst_pitch: pitch, width: w, height: h },
                None,
                Some(top_left),
            );
        }
        assert_eq!(&buf_b[0..4], &[1, 2, 3, 255]);
        assert_eq!(&buf_b[3 * pitch + 3 * 4..3 * pitch + 3 * 4 + 4], &[0xAA; 4], "middle stays untouched");

        // Clear top-left on canvas, paint bottom-right, sync into buf_a (prev = None), then into buf_b (prev = top_left).
        unsafe { clear_rect_bytes(canvas.as_mut_ptr(), pitch, w, h, top_left) };
        for y in 6..8usize {
            for x in 6..8usize {
                canvas[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&[9, 8, 7, 255]);
            }
        }
        unsafe {
            sync_overlay_rect(
                OverlayBuffers { src: canvas.as_ptr(), src_pitch: pitch, dst: buf_a.as_mut_ptr(), dst_pitch: pitch, width: w, height: h },
                None,
                Some(bottom_right),
            );
            sync_overlay_rect(
                OverlayBuffers { src: canvas.as_ptr(), src_pitch: pitch, dst: buf_b.as_mut_ptr(), dst_pitch: pitch, width: w, height: h },
                Some(top_left),
                Some(bottom_right),
            );
        }
        // Top-left in buf_b was zeroed; bottom-right has the new pixels; middle row 3 still has 0xAA!
        for y in 0..2usize {
            for x in 0..2usize {
                assert_eq!(&buf_b[y * pitch + x * 4..y * pitch + x * 4 + 4], &[0, 0, 0, 0]);
            }
        }
        for y in 6..8usize {
            for x in 6..8usize {
                assert_eq!(&buf_b[y * pitch + x * 4..y * pitch + x * 4 + 4], &[9, 8, 7, 255]);
            }
        }
        assert_eq!(&buf_b[3 * pitch..4 * pitch], &vec![0xAAu8; pitch], "rows between disjoint corners are never written");
    }

    #[test]
    fn sync_overlay_rect_matches_full_surface_reference_for_all_relative_positions() {
        let (w, h) = (6u32, 5u32);
        let pitch = (w as usize) * 4;
        let rects = [
            None,
            DirtyRect::clamped([0, 0, 2, 2], w, h),
            DirtyRect::clamped([1, 1, 4, 3], w, h),
            DirtyRect::clamped([2, 0, 6, 5], w, h),
            DirtyRect::clamped([4, 3, 6, 5], w, h),
            DirtyRect::clamped([0, 2, 6, 4], w, h),
            DirtyRect::clamped([2, 1, 3, 4], w, h),
        ];
        for &old in &rects {
            for &new in &rects {
                let mut dst = vec![0u8; pitch * h as usize];
                if let Some(r) = old {
                    for y in r.y0 as usize..r.y1 as usize {
                        for x in r.x0 as usize..r.x1 as usize {
                            dst[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&[0xCC; 4]);
                        }
                    }
                }
                let mut src = vec![0u8; pitch * h as usize];
                if let Some(r) = new {
                    for y in r.y0 as usize..r.y1 as usize {
                        for x in r.x0 as usize..r.x1 as usize {
                            let px = [(x as u8) + 1, (y as u8) + 10, 0x55, 0xFF];
                            src[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&px);
                        }
                    }
                }
                unsafe {
                    sync_overlay_rect(
                        OverlayBuffers { src: src.as_ptr(), src_pitch: pitch, dst: dst.as_mut_ptr(), dst_pitch: pitch, width: w, height: h },
                        old,
                        new,
                    );
                }
                assert_eq!(dst, src, "mismatch for old={old:?}, new={new:?}");
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn sync_overlay_region_matches_reference_and_preserves_untouched_pixels(
            old_raw in proptest::collection::vec((0i32..64, 0i32..48, 1i32..24, 1i32..16), 0..6),
            new_raw in proptest::collection::vec((0i32..64, 0i32..48, 1i32..24, 1i32..16), 0..6),
        ) {
            let (w, h) = (64u32, 48u32);
            let pitch = (w as usize) * 4;
            let to_bounds = |v: &[(i32, i32, i32, i32)]| -> Vec<[i32; 4]> {
                v.iter().map(|&(x, y, rw, rh)| [x, y, x + rw, y + rh]).collect()
            };
            let old_region = DirtyRegion::from_bounds(&to_bounds(&old_raw), w, h);
            let new_region = DirtyRegion::from_bounds(&to_bounds(&new_raw), w, h);

            let in_region = |region: &DirtyRegion, x: u32, y: u32| {
                region.as_slice().iter().any(|r| r.x0 <= x && x < r.x1 && r.y0 <= y && y < r.y1)
            };

            let sentinel = [0xAAu8; 4];
            let mut dst = vec![0xAAu8; pitch * h as usize];
            let mut src = vec![0u8; pitch * h as usize];
            for y in 0..h {
                for x in 0..w {
                    let off = y as usize * pitch + x as usize * 4;
                    if in_region(&old_region, x, y) {
                        dst[off..off + 4].copy_from_slice(&[0xCC; 4]);
                    }
                    if in_region(&new_region, x, y) {
                        src[off..off + 4].copy_from_slice(&[(x as u8).wrapping_mul(3), (y as u8).wrapping_mul(5), 0x77, 0xEE]);
                    }
                }
            }

            unsafe {
                sync_overlay_region(
                    OverlayBuffers {
                        src: src.as_ptr(),
                        src_pitch: pitch,
                        dst: dst.as_mut_ptr(),
                        dst_pitch: pitch,
                        width: w,
                        height: h,
                    },
                    &old_region,
                    &new_region,
                );
            }

            for y in 0..h {
                for x in 0..w {
                    let off = y as usize * pitch + x as usize * 4;
                    let got = &dst[off..off + 4];
                    if in_region(&new_region, x, y) {
                        proptest::prop_assert_eq!(got, &src[off..off + 4]);
                    } else if in_region(&old_region, x, y) {
                        proptest::prop_assert_eq!(got, &[0u8; 4]);
                    } else {
                        proptest::prop_assert_eq!(got, &sentinel);
                    }
                }
            }
        }

        #[test]
        fn dirty_region_covers_all_clamped_inputs_within_cap_and_matches_covered_by(
            raw in proptest::collection::vec((-16i32..80, -16i32..64, -8i32..40, -8i32..32), 0..16),
            cover_raw in (-16i32..80, -16i32..64, 1i32..96, 1i32..80),
        ) {
            let (w, h) = (64u32, 48u32);
            let bounds: Vec<[i32; 4]> = raw
                .iter()
                .map(|&(x, y, rw, rh)| [x, y, x + rw, y + rh])
                .collect();
            let region = DirtyRegion::from_bounds(&bounds, w, h);

            proptest::prop_assert!(region.as_slice().len() <= MAX_DIRTY_RECTS);
            for &r in region.as_slice() {
                proptest::prop_assert!(r.x0 < r.x1 && r.y0 < r.y1);
                proptest::prop_assert!(r.x1 <= w && r.y1 <= h);
            }

            let clamped_inputs: Vec<DirtyRect> = bounds
                .iter()
                .filter_map(|&b| DirtyRect::clamped(b, w, h))
                .collect();
            proptest::prop_assert_eq!(region.is_empty(), clamped_inputs.is_empty());

            // Every pixel in any clamped input rect must be covered by the resulting DirtyRegion.
            for input in &clamped_inputs {
                for y in input.y0..input.y1 {
                    for x in input.x0..input.x1 {
                        let covered = region
                            .as_slice()
                            .iter()
                            .any(|r| r.x0 <= x && x < r.x1 && r.y0 <= y && y < r.y1);
                        proptest::prop_assert!(
                            covered,
                            "pixel ({x},{y}) from {input:?} missing from {:?}",
                            region.as_slice()
                        );
                    }
                }
            }

            if let Some(cover) = DirtyRect::clamped(
                [cover_raw.0, cover_raw.1, cover_raw.0 + cover_raw.2, cover_raw.1 + cover_raw.3],
                w,
                h,
            ) {
                let expected = region.as_slice().iter().all(|&r| cover.contains(r));
                proptest::prop_assert_eq!(region.covered_by(cover), expected);
            }
        }
    }
}
