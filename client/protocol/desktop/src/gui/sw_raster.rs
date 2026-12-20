//! Fast premultiplied-alpha `ARGB8888` CPU rasterizer for KMS software overlay canvases.
//!
//! Replaces SDL3's software `SDL_RenderGeometryRaw` path (`SDL_BlitTriangle_Slow`, which runs
//! 64-bit divisions per pixel and rejects custom premultiplied blend modes) with direct fast paths
//! for solid axis-aligned quads (such as the 4K Control Center scrim and HUD capsules), 1:1 font
//! atlas glyph quads, and exact top-left span-rasterized triangles.

use std::collections::HashMap;

use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Mesh, Primitive, Vertex};
use egui::{Rect, TextureFilter, TextureId};

/// Writable `ARGB8888` (`0xAARRGGBB` native-endian) pixel buffer.
pub(crate) struct CanvasMut<'a> {
    pub pixels: &'a mut [u8],
    pub pitch: usize,
    pub width: usize,
    pub height: usize,
}

/// CPU-resident premultiplied `RGBA` (`[r, g, b, a]`) texture synced from egui's `TexturesDelta`.
pub(crate) struct SwTexture {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
    nearest: bool,
}

impl SwTexture {
    #[inline]
    fn texel(&self, x: isize, y: isize) -> [u8; 4] {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        self.pixels[y * self.width + x]
    }

    fn sample_nearest(&self, u: f32, v: f32) -> [u8; 4] {
        let x = (u * self.width as f32).floor() as isize;
        let y = (v * self.height as f32).floor() as isize;
        self.texel(x, y)
    }

    fn sample_bilinear(&self, u: f32, v: f32) -> [u8; 4] {
        let fx = u * self.width as f32 - 0.5;
        let fy = v * self.height as f32 - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let wx = ((fx - x0) * 256.0).round().clamp(0.0, 256.0) as u32;
        let wy = ((fy - y0) * 256.0).round().clamp(0.0, 256.0) as u32;
        let xi = x0 as isize;
        let yi = y0 as isize;
        if wx == 0 && wy == 0 {
            return self.texel(xi, yi);
        }
        let a = self.texel(xi, yi);
        let b = self.texel(xi.saturating_add(1), yi);
        let c = self.texel(xi, yi.saturating_add(1));
        let d = self.texel(xi.saturating_add(1), yi.saturating_add(1));
        let iwx = 256 - wx;
        let iwy = 256 - wy;
        let w00 = iwx * iwy;
        let w10 = wx * iwy;
        let w01 = iwx * wy;
        let w11 = wx * wy;
        std::array::from_fn(|ch| {
            let sum = u32::from(a[ch]) * w00
                + u32::from(b[ch]) * w10
                + u32::from(c[ch]) * w01
                + u32::from(d[ch]) * w11;
            ((sum + 32_768) >> 16).min(255) as u8
        })
    }

    #[inline]
    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        if self.nearest {
            self.sample_nearest(u, v)
        } else {
            self.sample_bilinear(u, v)
        }
    }
}

/// Software texture table mirrored from egui `TexturesDelta` while targeting a KMS overlay canvas.
#[derive(Default)]
pub(crate) struct SwTextures {
    textures: HashMap<TextureId, SwTexture>,
}

impl SwTextures {
    pub(crate) fn apply_image_delta(&mut self, id: TextureId, change: &ImageDelta) {
        let ImageData::Color(image) = &change.image;
        let [w, h] = image.size;
        if w == 0 || h == 0 {
            return;
        }
        let nearest = change.options.magnification == TextureFilter::Nearest;
        match change.pos {
            None => {
                let pixels = image.pixels.iter().map(|c| c.to_array()).collect();
                self.textures.insert(
                    id,
                    SwTexture {
                        width: w,
                        height: h,
                        pixels,
                        nearest,
                    },
                );
            }
            Some([px, py]) => {
                let Some(tex) = self.textures.get_mut(&id) else {
                    return;
                };
                tex.nearest = nearest;
                let copy_w = w.min(tex.width.saturating_sub(px));
                let copy_h = h.min(tex.height.saturating_sub(py));
                for row in 0..copy_h {
                    let src_start = row * w;
                    let dst_start = (py + row) * tex.width + px;
                    for col in 0..copy_w {
                        tex.pixels[dst_start + col] =
                            image.pixels[src_start + col].to_array();
                    }
                }
            }
        }
    }

    pub(crate) fn remove(&mut self, id: &TextureId) {
        self.textures.remove(id);
    }

    pub(crate) fn clear(&mut self) {
        self.textures.clear();
    }

    pub(crate) fn get(&self, id: TextureId) -> Option<&SwTexture> {
        self.textures.get(&id)
    }
}

/// Exact rounded `x / 255` for all `x` in `0..=65025` (`255 * 255`).
#[inline(always)]
fn div255(x: u32) -> u32 {
    (x + 128 + ((x + 128) >> 8)) >> 8
}

#[inline(always)]
fn pack_argb(rgba: [u8; 4]) -> [u8; 4] {
    let word = (u32::from(rgba[3]) << 24)
        | (u32::from(rgba[0]) << 16)
        | (u32::from(rgba[1]) << 8)
        | u32::from(rgba[2]);
    word.to_ne_bytes()
}

#[inline(always)]
fn unpack_argb(bytes: [u8; 4]) -> [u8; 4] {
    let word = u32::from_ne_bytes(bytes);
    [
        ((word >> 16) & 0xFF) as u8,
        ((word >> 8) & 0xFF) as u8,
        (word & 0xFF) as u8,
        (word >> 24) as u8,
    ]
}

#[inline(always)]
fn modulate_premul(a: [u8; 4], b: [u8; 4]) -> [u8; 4] {
    if b == [255, 255, 255, 255] {
        return a;
    }
    if a == [255, 255, 255, 255] {
        return b;
    }
    [
        div255(u32::from(a[0]) * u32::from(b[0])) as u8,
        div255(u32::from(a[1]) * u32::from(b[1])) as u8,
        div255(u32::from(a[2]) * u32::from(b[2])) as u8,
        div255(u32::from(a[3]) * u32::from(b[3])) as u8,
    ]
}

#[inline(always)]
fn blend_premul_pixel(dst: &mut [u8; 4], src: [u8; 4]) {
    let sa = src[3];
    if sa == 255 {
        *dst = pack_argb(src);
        return;
    }
    if src == [0, 0, 0, 0] {
        return;
    }
    let inv = 255 - u32::from(sa);
    let d = unpack_argb(*dst);
    let out = [
        (u32::from(src[0]) + div255(u32::from(d[0]) * inv)).min(255) as u8,
        (u32::from(src[1]) + div255(u32::from(d[1]) * inv)).min(255) as u8,
        (u32::from(src[2]) + div255(u32::from(d[2]) * inv)).min(255) as u8,
        (u32::from(sa) + div255(u32::from(d[3]) * inv)).min(255) as u8,
    ];
    *dst = pack_argb(out);
}

#[inline]
fn blend_solid_span(row: &mut [u8], x0: usize, x1: usize, src: [u8; 4], overwrite: bool) {
    if x0 >= x1 {
        return;
    }
    let slice = &mut row[x0 * 4..x1 * 4];
    if overwrite || src[3] == 255 {
        let packed = pack_argb(src);
        for px in slice.as_chunks_mut::<4>().0 {
            *px = packed;
        }
        return;
    }
    if src == [0, 0, 0, 0] {
        return;
    }
    let inv = 255 - u32::from(src[3]);
    let (sr, sg, sb, sa) = (
        u32::from(src[0]),
        u32::from(src[1]),
        u32::from(src[2]),
        u32::from(src[3]),
    );
    for px in slice.as_chunks_mut::<4>().0 {
        let d = unpack_argb(*px);
        let out = [
            (sr + div255(u32::from(d[0]) * inv)).min(255) as u8,
            (sg + div255(u32::from(d[1]) * inv)).min(255) as u8,
            (sb + div255(u32::from(d[2]) * inv)).min(255) as u8,
            (sa + div255(u32::from(d[3]) * inv)).min(255) as u8,
        ];
        *px = pack_argb(out);
    }
}

fn clip_pixels(clip: Rect, ppp: f32, width: usize, height: usize) -> Option<[usize; 4]> {
    if !clip.min.x.is_finite()
        || !clip.min.y.is_finite()
        || !clip.max.x.is_finite()
        || !clip.max.y.is_finite()
    {
        return None;
    }
    let x0 = ((clip.min.x * ppp).round().max(0.0) as usize).min(width);
    let y0 = ((clip.min.y * ppp).round().max(0.0) as usize).min(height);
    let x1 = ((clip.max.x * ppp).round().max(0.0) as usize).min(width);
    let y1 = ((clip.max.y * ppp).round().max(0.0) as usize).min(height);
    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

/// Converts a continuous pixel span `[a, b)` into the exact integer pixel indices whose centers
/// `p + 0.5` satisfy `a <= p + 0.5 < b` (matching top-left triangle rasterization).
#[inline]
fn pixel_span(a: f32, b: f32, lo: usize, hi: usize) -> (usize, usize) {
    let start = ((a - 0.5).ceil().max(0.0) as usize).clamp(lo, hi);
    let end = ((b - 0.5).ceil().max(0.0) as usize).clamp(lo, hi);
    (start, end)
}

enum AxisQuad {
    Solid {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        rgba: [u8; 4],
    },
    Textured {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        color: [u8; 4],
    },
}

fn detect_axis_aligned_quad(
    vertices: &[Vertex],
    t0: [u32; 3],
    t1: [u32; 3],
    texture: &SwTexture,
    ppp: f32,
) -> Option<AxisQuad> {
    let idx = [t0[0], t0[1], t0[2], t1[0], t1[1], t1[2]];
    let mut vs = [Vertex::default(); 6];
    for (dst, &i) in vs.iter_mut().zip(&idx) {
        *dst = *vertices.get(i as usize)?;
        if !dst.pos.x.is_finite()
            || !dst.pos.y.is_finite()
            || !dst.uv.x.is_finite()
            || !dst.uv.y.is_finite()
        {
            return None;
        }
    }
    let color = vs[0].color;
    if vs[1..].iter().any(|v| v.color != color) {
        return None;
    }
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y0 = f32::INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for v in &vs {
        x0 = x0.min(v.pos.x);
        x1 = x1.max(v.pos.x);
        y0 = y0.min(v.pos.y);
        y1 = y1.max(v.pos.y);
    }
    if !(x0 < x1 && y0 < y1) {
        return None;
    }
    // Each of the 6 vertices must sit exactly on one of the 4 corners, and t0 / t1 must form
    // opposite halves of the rectangle (each covering 3 distinct corners with distinct missing
    // corners).
    let corner_of = |v: &Vertex| -> Option<usize> {
        let cx = if v.pos.x == x0 {
            0
        } else if v.pos.x == x1 {
            1
        } else {
            return None;
        };
        let cy = if v.pos.y == y0 {
            0
        } else if v.pos.y == y1 {
            2
        } else {
            return None;
        };
        Some(cx | cy)
    };
    let mut mask0 = 0u8;
    let mut mask1 = 0u8;
    let mut corner_uv = [None; 4];
    for (slot, v) in vs.iter().enumerate() {
        let c = corner_of(v)?;
        if slot < 3 {
            mask0 |= 1 << c;
        } else {
            mask1 |= 1 << c;
        }
        match corner_uv[c] {
            None => corner_uv[c] = Some(v.uv),
            Some(prev) if prev == v.uv => {}
            Some(_) => return None,
        }
    }
    if mask0.count_ones() != 3
        || mask1.count_ones() != 3
        || !matches!(mask0 ^ mask1, 0b1001 | 0b0110)
    {
        return None;
    }
    let uv00 = corner_uv[0]?;
    let uv10 = corner_uv[1]?;
    let uv01 = corner_uv[2]?;
    let uv11 = corner_uv[3]?;
    let (px0, py0, px1, py1) = (x0 * ppp, y0 * ppp, x1 * ppp, y1 * ppp);
    if uv00 == uv10 && uv00 == uv01 && uv00 == uv11 {
        let texel = texture.sample(uv00.x, uv00.y);
        let rgba = modulate_premul(texel, color.to_array());
        return Some(AxisQuad::Solid {
            x0: px0,
            y0: py0,
            x1: px1,
            y1: py1,
            rgba,
        });
    }
    if uv00.x == uv01.x
        && uv10.x == uv11.x
        && uv00.y == uv10.y
        && uv01.y == uv11.y
        && uv00.x <= uv10.x
        && uv00.y <= uv01.y
    {
        return Some(AxisQuad::Textured {
            x0: px0,
            y0: py0,
            x1: px1,
            y1: py1,
            u0: uv00.x,
            v0: uv00.y,
            u1: uv10.x,
            v1: uv01.y,
            color: color.to_array(),
        });
    }
    None
}

/// If the very first non-empty drawable primitive starts with a solid axis-aligned quad (such as
/// the Control Center's full-screen `DRAWER_SCRIM`), returns its clipped pixel bounds `[x0, y0,
/// x1, y1]` so the caller can skip clearing previously dirty canvas pixels that it will overwrite.
pub(crate) fn leading_solid_cover(
    primitives: &[ClippedPrimitive],
    textures: &SwTextures,
    ppp: f32,
    width: usize,
    height: usize,
) -> Option<[i32; 4]> {
    if !ppp.is_finite() || ppp <= 0.0 || width == 0 || height == 0 {
        return None;
    }
    for ClippedPrimitive { clip_rect, primitive } in primitives {
        let Primitive::Mesh(mesh) = primitive else {
            return None;
        };
        if mesh.indices.is_empty() || mesh.vertices.is_empty() {
            continue;
        }
        let clip = clip_pixels(*clip_rect, ppp, width, height)?;
        let texture = textures.get(mesh.texture_id)?;
        if mesh.indices.len() < 6 {
            return None;
        }
        let t0 = [mesh.indices[0], mesh.indices[1], mesh.indices[2]];
        let t1 = [mesh.indices[3], mesh.indices[4], mesh.indices[5]];
        if let Some(AxisQuad::Solid { x0, y0, x1, y1, .. }) =
            detect_axis_aligned_quad(&mesh.vertices, t0, t1, texture, ppp)
        {
            let (sx0, sx1) = pixel_span(x0, x1, clip[0], clip[2]);
            let (sy0, sy1) = pixel_span(y0, y1, clip[1], clip[3]);
            if sx0 < sx1 && sy0 < sy1 {
                return Some([sx0 as i32, sy0 as i32, sx1 as i32, sy1 as i32]);
            }
        }
        return None;
    }
    None
}

/// Paints `primitives` into `canvas` using premultiplied-alpha sRGB `SrcOver` blending.
/// When `canvas_clean` is true, the first solid axis-aligned quad overwrites directly without
/// reading destination bytes (valid because the canvas is zeroed outside any skipped dirty region
/// contained within that quad).
pub(crate) fn paint_primitives(
    canvas: &mut CanvasMut<'_>,
    textures: &SwTextures,
    primitives: &[ClippedPrimitive],
    ppp: f32,
    canvas_clean: bool,
) {
    if !ppp.is_finite() || ppp <= 0.0 || canvas.width == 0 || canvas.height == 0 {
        return;
    }
    let mut pristine = canvas_clean;
    for ClippedPrimitive { clip_rect, primitive } in primitives {
        let Primitive::Mesh(mesh) = primitive else {
            continue;
        };
        if mesh.indices.is_empty() || mesh.vertices.is_empty() {
            continue;
        }
        let Some(clip) = clip_pixels(*clip_rect, ppp, canvas.width, canvas.height) else {
            continue;
        };
        let Some(texture) = textures.get(mesh.texture_id) else {
            continue;
        };
        paint_mesh(canvas, clip, mesh, texture, ppp, &mut pristine);
    }
}

fn paint_mesh(
    canvas: &mut CanvasMut<'_>,
    clip: [usize; 4],
    mesh: &Mesh,
    texture: &SwTexture,
    ppp: f32,
    pristine: &mut bool,
) {
    let indices = &mesh.indices;
    let mut i = 0;
    while i + 2 < indices.len() {
        let t0 = [indices[i], indices[i + 1], indices[i + 2]];
        if i + 5 < indices.len() {
            let t1 = [indices[i + 3], indices[i + 4], indices[i + 5]];
            if let Some(quad) = detect_axis_aligned_quad(&mesh.vertices, t0, t1, texture, ppp) {
                match quad {
                    AxisQuad::Solid { x0, y0, x1, y1, rgba } => {
                        let overwrite = *pristine;
                        fill_solid_rect(canvas, clip, (x0, y0, x1, y1), rgba, overwrite);
                    }
                    AxisQuad::Textured {
                        x0,
                        y0,
                        x1,
                        y1,
                        u0,
                        v0,
                        u1,
                        v1,
                        color,
                    } => {
                        blit_textured_rect(canvas, clip, texture, (x0, y0, x1, y1), (u0, v0, u1, v1), color);
                    }
                }
                *pristine = false;
                i += 6;
                continue;
            }
        }
        let Some(v0) = mesh.vertices.get(t0[0] as usize).copied() else {
            i += 3;
            continue;
        };
        let Some(v1) = mesh.vertices.get(t0[1] as usize).copied() else {
            i += 3;
            continue;
        };
        let Some(v2) = mesh.vertices.get(t0[2] as usize).copied() else {
            i += 3;
            continue;
        };
        rasterize_triangle(canvas, clip, texture, [v0, v1, v2], ppp);
        *pristine = false;
        i += 3;
    }
}

fn fill_solid_rect(
    canvas: &mut CanvasMut<'_>,
    clip: [usize; 4],
    rect: (f32, f32, f32, f32),
    rgba: [u8; 4],
    overwrite: bool,
) {
    let (x0, y0, x1, y1) = rect;
    let (sx0, sx1) = pixel_span(x0, x1, clip[0], clip[2]);
    let (sy0, sy1) = pixel_span(y0, y1, clip[1], clip[3]);
    if sx0 >= sx1 || sy0 >= sy1 {
        return;
    }
    for y in sy0..sy1 {
        let row = &mut canvas.pixels[y * canvas.pitch..y * canvas.pitch + canvas.width * 4];
        blend_solid_span(row, sx0, sx1, rgba, overwrite);
    }
}

fn blit_textured_rect(
    canvas: &mut CanvasMut<'_>,
    clip: [usize; 4],
    texture: &SwTexture,
    rect: (f32, f32, f32, f32),
    uv: (f32, f32, f32, f32),
    color: [u8; 4],
) {
    let (x0, y0, x1, y1) = rect;
    let (u0, v0, u1, v1) = uv;
    let (sx0, sx1) = pixel_span(x0, x1, clip[0], clip[2]);
    let (sy0, sy1) = pixel_span(y0, y1, clip[1], clip[3]);
    if sx0 >= sx1 || sy0 >= sy1 {
        return;
    }
    let rw = x1 - x0;
    let rh = y1 - y0;
    let du_dx = (u1 - u0) / rw;
    let dv_dy = (v1 - v0) / rh;
    let tw = texture.width as f32;
    let th = texture.height as f32;

    // Fast path for 1:1 pixel-aligned egui font-atlas glyphs: direct texel indexing with zero
    // interpolation or division in the inner loop.
    let step_u_px = du_dx * tw;
    let step_v_px = dv_dy * th;
    let start_u_px = (u0 + ((sx0 as f32 + 0.5) - x0) * du_dx) * tw - 0.5;
    let start_v_px = (v0 + ((sy0 as f32 + 0.5) - y0) * dv_dy) * th - 0.5;
    let u_round = start_u_px.round();
    let v_round = start_v_px.round();
    if (step_u_px - 1.0).abs() < 1e-4
        && (step_v_px - 1.0).abs() < 1e-4
        && (start_u_px - u_round).abs() < 1e-3
        && (start_v_px - v_round).abs() < 1e-3
        && u_round.is_finite()
        && v_round.is_finite()
        && u_round >= 0.0
        && v_round >= 0.0
        && (u_round as usize)
            .checked_add(sx1 - sx0)
            .is_some_and(|end| end <= texture.width)
        && (v_round as usize)
            .checked_add(sy1 - sy0)
            .is_some_and(|end| end <= texture.height)
    {
        let tx0 = u_round as usize;
        let ty0 = v_round as usize;
        let count = sx1 - sx0;
        for dy in 0..(sy1 - sy0) {
            let src_row = &texture.pixels[(ty0 + dy) * texture.width + tx0..][..count];
            let dst_row = &mut canvas.pixels[(sy0 + dy) * canvas.pitch + sx0 * 4..][..count * 4];
            for (dst_px, &texel) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(src_row) {
                if texel == [0, 0, 0, 0] {
                    continue;
                }
                let src = modulate_premul(texel, color);
                blend_premul_pixel(dst_px, src);
            }
        }
        return;
    }

    // General scaled axis-aligned textured quad: direct linear UV, zero divisions per pixel.
    let u_start = u0 + ((sx0 as f32 + 0.5) - x0) * du_dx;
    let v_start = v0 + ((sy0 as f32 + 0.5) - y0) * dv_dy;
    for (row_idx, y) in (sy0..sy1).enumerate() {
        let v = v_start + row_idx as f32 * dv_dy;
        let dst_row = &mut canvas.pixels[y * canvas.pitch + sx0 * 4..y * canvas.pitch + sx1 * 4];
        for (col_idx, dst_px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let u = u_start + col_idx as f32 * du_dx;
            let texel = texture.sample(u, v);
            if texel != [0, 0, 0, 0] {
                let src = modulate_premul(texel, color);
                blend_premul_pixel(dst_px, src);
            }
        }
    }
}

/// Solves the horizontal interval `[span_x0, span_x1)` within `[min_x, max_x)` where all three
/// edge functions `w_i(x) = w_row[i] + dx[i] * (x - min_x)` satisfy the top-left fill rule.
#[inline]
fn solve_triangle_span(
    min_x: usize,
    max_x: usize,
    w_row: [f32; 3],
    dx: [f32; 3],
    own: [bool; 3],
) -> (usize, usize) {
    let mut lo = min_x;
    let mut hi = max_x;
    for i in 0..3 {
        let w = w_row[i];
        let step = dx[i];
        let ok = |x: usize| {
            let val = w + step * (x - min_x) as f32;
            val > 0.0 || (val == 0.0 && own[i])
        };
        if step > 0.0 {
            if !ok(lo) {
                let t = (-w / step).max(0.0);
                let mut cand = min_x.saturating_add(t.floor() as usize).min(hi);
                while cand < hi && !ok(cand) {
                    cand += 1;
                }
                while cand > lo && ok(cand - 1) {
                    cand -= 1;
                }
                lo = cand;
            }
        } else if step < 0.0 {
            if !ok(lo) {
                return (min_x, min_x);
            }
            if hi > lo && !ok(hi - 1) {
                let t = (w / -step).max(0.0);
                let mut cand = min_x.saturating_add((t.ceil() as usize).saturating_add(1)).min(hi);
                while cand > lo && !ok(cand - 1) {
                    cand -= 1;
                }
                while cand < hi && ok(cand) {
                    cand += 1;
                }
                hi = cand;
            }
        } else if !ok(lo) {
            return (min_x, min_x);
        }
        if lo >= hi {
            return (lo, lo);
        }
    }
    (lo, hi)
}

fn rasterize_triangle(
    canvas: &mut CanvasMut<'_>,
    clip: [usize; 4],
    texture: &SwTexture,
    mut v: [Vertex; 3],
    ppp: f32,
) {
    let mut p = v.map(|vert| (vert.pos.x * ppp, vert.pos.y * ppp));
    if p.iter().any(|&(x, y)| !x.is_finite() || !y.is_finite()) {
        return;
    }
    let edge = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| {
        (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0)
    };
    let mut area = edge(p[0], p[1], p[2].0, p[2].1);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    if area < 0.0 {
        v.swap(1, 2);
        p.swap(1, 2);
        area = -area;
    }
    // Top-left fill rule for CW Y-down triangles (positive signed area):
    // top edge goes right (`dy == 0 && dx > 0`), left edge goes up (`dy < 0`).
    let owns = |a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        dy < 0.0 || (dy == 0.0 && dx > 0.0)
    };
    let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
    let own = edges.map(|(a, b)| owns(a, b));
    let min_x = (p[0].0.min(p[1].0).min(p[2].0).floor().max(0.0) as usize).clamp(clip[0], clip[2]);
    let max_x = (p[0].0.max(p[1].0).max(p[2].0).ceil().max(0.0) as usize).clamp(clip[0], clip[2]);
    let min_y = (p[0].1.min(p[1].1).min(p[2].1).floor().max(0.0) as usize).clamp(clip[1], clip[3]);
    let max_y = (p[0].1.max(p[1].1).max(p[2].1).ceil().max(0.0) as usize).clamp(clip[1], clip[3]);
    if min_x >= max_x || min_y >= max_y {
        return;
    }

    // Edge linear steps: edge(a, b, x, y) = (b.0 - a.0)*(y - a.1) - (b.1 - a.1)*(x - a.0)
    // => d/dx = -(b.1 - a.1) = a.1 - b.1, d/dy = b.0 - a.0.
    let dx = edges.map(|(a, b)| a.1 - b.1);
    let dy = edges.map(|(a, b)| b.0 - a.0);
    let start_x = min_x as f32 + 0.5;
    let start_y = min_y as f32 + 0.5;
    let mut w_row = edges.map(|(a, b)| edge(a, b, start_x, start_y));

    let uniform_uv = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
    let uniform_color = v[0].color == v[1].color && v[1].color == v[2].color;

    if uniform_uv && uniform_color {
        let texel = texture.sample(v[0].uv.x, v[0].uv.y);
        let rgba = modulate_premul(texel, v[0].color.to_array());
        if rgba == [0, 0, 0, 0] {
            return;
        }
        for y in min_y..max_y {
            let (sx0, sx1) = solve_triangle_span(min_x, max_x, w_row, dx, own);
            if sx0 < sx1 {
                let row = &mut canvas.pixels[y * canvas.pitch..y * canvas.pitch + canvas.width * 4];
                blend_solid_span(row, sx0, sx1, rgba, false);
            }
            for i in 0..3 {
                w_row[i] += dy[i];
            }
        }
        return;
    }

    let inv_area = 1.0 / area;
    let d_u_dx = (dx[0] * v[0].uv.x + dx[1] * v[1].uv.x + dx[2] * v[2].uv.x) * inv_area;
    let d_v_dx = (dx[0] * v[0].uv.y + dx[1] * v[1].uv.y + dx[2] * v[2].uv.y) * inv_area;
    let cols = v.map(|vert| vert.color.to_array().map(f32::from));
    let d_c_dx: [f32; 4] = std::array::from_fn(|ch| {
        (dx[0] * cols[0][ch] + dx[1] * cols[1][ch] + dx[2] * cols[2][ch]) * inv_area
    });
    let flat_color = v[0].color.to_array();

    for y in min_y..max_y {
        let (sx0, sx1) = solve_triangle_span(min_x, max_x, w_row, dx, own);
        if sx0 < sx1 {
            let offset = (sx0 - min_x) as f32;
            let b0 = (w_row[0] + dx[0] * offset) * inv_area;
            let b1 = (w_row[1] + dx[1] * offset) * inv_area;
            let b2 = (w_row[2] + dx[2] * offset) * inv_area;
            let mut u = b0 * v[0].uv.x + b1 * v[1].uv.x + b2 * v[2].uv.x;
            let mut tv = b0 * v[0].uv.y + b1 * v[1].uv.y + b2 * v[2].uv.y;
            let mut c: [f32; 4] = std::array::from_fn(|ch| {
                b0 * cols[0][ch] + b1 * cols[1][ch] + b2 * cols[2][ch]
            });
            let dst_row = &mut canvas.pixels[y * canvas.pitch + sx0 * 4..y * canvas.pitch + sx1 * 4];
            for dst_px in dst_row.as_chunks_mut::<4>().0 {
                let texel = if uniform_uv {
                    texture.sample(v[0].uv.x, v[0].uv.y)
                } else {
                    texture.sample(u, tv)
                };
                if texel != [0, 0, 0, 0] {
                    let color = if uniform_color {
                        flat_color
                    } else {
                        [
                            c[0].round().clamp(0.0, 255.0) as u8,
                            c[1].round().clamp(0.0, 255.0) as u8,
                            c[2].round().clamp(0.0, 255.0) as u8,
                            c[3].round().clamp(0.0, 255.0) as u8,
                        ]
                    };
                    let src = modulate_premul(texel, color);
                    blend_premul_pixel(dst_px, src);
                }
                u += d_u_dx;
                tv += d_v_dx;
                if !uniform_color {
                    for ch in 0..4 {
                        c[ch] += d_c_dx[ch];
                    }
                }
            }
        }
        for i in 0..3 {
            w_row[i] += dy[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, ColorImage, Pos2, TextureOptions, Vec2};
    use egui::epaint::ImageDelta;

    fn white_atlas(options: TextureOptions) -> SwTextures {
        let mut tex = SwTextures::default();
        let mut img = ColorImage::filled([8, 8], Color32::TRANSPARENT);
        img.pixels[0] = Color32::WHITE;
        for y in 2..6 {
            for x in 2..6 {
                img.pixels[y * 8 + x] =
                    Color32::from_rgba_premultiplied(200, 120, 60, 220);
            }
        }
        tex.apply_image_delta(TextureId::default(), &ImageDelta::full(img, options));
        tex
    }

    fn rect_mesh(min: (f32, f32), max: (f32, f32), uv0: (f32, f32), uv1: (f32, f32), color: Color32) -> Mesh {
        Mesh {
            vertices: vec![
                Vertex { pos: Pos2::new(min.0, min.1), uv: Pos2::new(uv0.0, uv0.1), color },
                Vertex { pos: Pos2::new(max.0, min.1), uv: Pos2::new(uv1.0, uv0.1), color },
                Vertex { pos: Pos2::new(max.0, max.1), uv: Pos2::new(uv1.0, uv1.1), color },
                Vertex { pos: Pos2::new(min.0, max.1), uv: Pos2::new(uv0.0, uv1.1), color },
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        }
    }

    #[test]
    fn div255_is_exact_across_all_byte_products() {
        for a in 0..=255u32 {
            for b in 0..=255u32 {
                let prod = a * b;
                assert_eq!(div255(prod), (prod + 127) / 255, "mismatch at {a}*{b}");
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn solid_quad_fast_path_matches_general_triangle_rasterizer(
            x0_half in 0i32..48,
            y0_half in 0i32..48,
            w_half in 1i32..32,
            h_half in 1i32..32,
            cx0 in 0i32..16,
            cy0 in 0i32..16,
            cw in 1i32..24,
            ch in 1i32..24,
            r in 0u8..=255,
            g in 0u8..=255,
            b in 0u8..=255,
            a in 0u8..=255,
            bg_r in 0u8..=255,
            bg_a in 0u8..=255,
        ) {
            let (sw, sh) = (32usize, 32usize);
            let pitch = sw * 4;
            let tex = white_atlas(TextureOptions::NEAREST);
            let color = Color32::from_rgba_premultiplied(r.min(a), g.min(a), b.min(a), a);
            let bg = pack_argb([bg_r.min(bg_a), 0, 0, bg_a]);
            let mut fast_buf = vec![0u8; pitch * sh];
            for px in fast_buf.as_chunks_mut::<4>().0 {
                *px = bg;
            }
            let mut ref_buf = fast_buf.clone();

            let clip_rect = Rect::from_min_size(
                Pos2::new(cx0 as f32, cy0 as f32),
                Vec2::new(cw as f32, ch as f32),
            );
            let x0 = x0_half as f32 * 0.5;
            let y0 = y0_half as f32 * 0.5;
            let x1 = (x0_half + w_half) as f32 * 0.5;
            let y1 = (y0_half + h_half) as f32 * 0.5;
            let mesh = rect_mesh((x0, y0), (x1, y1), (0.0, 0.0), (0.0, 0.0), color);
            let prim = ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh.clone()) };
            paint_primitives(
                &mut CanvasMut { pixels: &mut fast_buf, pitch, width: sw, height: sh },
                &tex,
                &[prim],
                1.0,
                false,
            );

            // Reference: rasterize the two triangles individually through the general path.
            if let Some(clip) = clip_pixels(clip_rect, 1.0, sw, sh) {
                let t = tex.get(TextureId::default()).unwrap();
                let mut ref_canvas = CanvasMut { pixels: &mut ref_buf, pitch, width: sw, height: sh };
                rasterize_triangle(&mut ref_canvas, clip, t, [mesh.vertices[0], mesh.vertices[1], mesh.vertices[2]], 1.0);
                rasterize_triangle(&mut ref_canvas, clip, t, [mesh.vertices[0], mesh.vertices[2], mesh.vertices[3]], 1.0);
            }
            proptest::prop_assert_eq!(fast_buf, ref_buf);
        }

        #[test]
        fn textured_quad_fast_path_matches_general_triangle_rasterizer(
            x0 in 0i32..20,
            y0 in 0i32..20,
            w in 2i32..12,
            h in 2i32..12,
            u_idx in 0usize..4,
            v_idx in 0usize..4,
            one_to_one in proptest::bool::ANY,
            r in 0u8..=255,
            g in 0u8..=255,
            b in 0u8..=255,
            a in 0u8..=255,
        ) {
            let (sw, sh) = (32usize, 32usize);
            let pitch = sw * 4;
            let options = if one_to_one { TextureOptions::NEAREST } else { TextureOptions::LINEAR };
            let tex = white_atlas(options);
            let color = Color32::from_rgba_premultiplied(r.min(a), g.min(a), b.min(a), a);
            let mut fast_buf = vec![0u8; pitch * sh];
            let mut ref_buf = vec![0u8; pitch * sh];

            let (rw, rh) = if one_to_one { (4.0f32, 4.0f32) } else { (w as f32, h as f32) };
            let u0 = u_idx as f32 / 8.0;
            let v0 = v_idx as f32 / 8.0;
            let u1 = (u_idx + 4) as f32 / 8.0;
            let v1 = (v_idx + 4) as f32 / 8.0;

            let clip_rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(sw as f32, sh as f32));
            let mesh = rect_mesh(
                (x0 as f32, y0 as f32),
                (x0 as f32 + rw, y0 as f32 + rh),
                (u0, v0),
                (u1, v1),
                color,
            );
            let prim = ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh.clone()) };
            paint_primitives(
                &mut CanvasMut { pixels: &mut fast_buf, pitch, width: sw, height: sh },
                &tex,
                &[prim],
                1.0,
                false,
            );

            let clip = clip_pixels(clip_rect, 1.0, sw, sh).unwrap();
            let t = tex.get(TextureId::default()).unwrap();
            let mut ref_canvas = CanvasMut { pixels: &mut ref_buf, pitch, width: sw, height: sh };
            rasterize_triangle(&mut ref_canvas, clip, t, [mesh.vertices[0], mesh.vertices[1], mesh.vertices[2]], 1.0);
            rasterize_triangle(&mut ref_canvas, clip, t, [mesh.vertices[0], mesh.vertices[2], mesh.vertices[3]], 1.0);
            if one_to_one {
                proptest::prop_assert_eq!(fast_buf, ref_buf);
            } else {
                for (a_byte, b_byte) in fast_buf.iter().zip(&ref_buf) {
                    proptest::prop_assert!(a_byte.abs_diff(*b_byte) <= 1);
                }
            }
        }

        #[test]
        fn leading_solid_overwrite_matches_clear_plus_blend(
            r in 0u8..=255,
            g in 0u8..=255,
            b in 0u8..=255,
            a in 0u8..=255,
        ) {
            let (sw, sh) = (16usize, 16usize);
            let pitch = sw * 4;
            let tex = white_atlas(TextureOptions::NEAREST);
            let color = Color32::from_rgba_premultiplied(r.min(a), g.min(a), b.min(a), a);
            let clip_rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(sw as f32, sh as f32));
            let mesh = rect_mesh((0.0, 0.0), (sw as f32, sh as f32), (0.0, 0.0), (0.0, 0.0), color);
            let prim = [ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh) }];

            // Dirty buffer skipped clear because leading_solid_cover covers the whole surface.
            let mut skipped = vec![0xCCu8; pitch * sh];
            let cover = leading_solid_cover(&prim, &tex, 1.0, sw, sh);
            proptest::prop_assert_eq!(cover, Some([0, 0, sw as i32, sh as i32]));
            paint_primitives(
                &mut CanvasMut { pixels: &mut skipped, pitch, width: sw, height: sh },
                &tex,
                &prim,
                1.0,
                true,
            );

            // Cleared buffer blended normally.
            let mut cleared = vec![0u8; pitch * sh];
            paint_primitives(
                &mut CanvasMut { pixels: &mut cleared, pitch, width: sw, height: sh },
                &tex,
                &prim,
                1.0,
                false,
            );
            proptest::prop_assert_eq!(skipped, cleared);
        }

        #[test]
        fn triangle_span_solver_matches_pixel_edge_test(
            x0_half in 0i32..48,
            y0_half in 0i32..48,
            x1_half in 0i32..48,
            y1_half in 0i32..48,
            x2_half in 0i32..48,
            y2_half in 0i32..48,
        ) {
            let mut p = [
                (x0_half as f32 * 0.5, y0_half as f32 * 0.5),
                (x1_half as f32 * 0.5, y1_half as f32 * 0.5),
                (x2_half as f32 * 0.5, y2_half as f32 * 0.5),
            ];
            let edge = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| {
                (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0)
            };
            let area = edge(p[0], p[1], p[2].0, p[2].1);
            if area == 0.0 {
                return Ok(());
            }
            if area < 0.0 {
                p.swap(1, 2);
            }
            let owns = |a: (f32, f32), b: (f32, f32)| {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                dy < 0.0 || (dy == 0.0 && dx > 0.0)
            };
            let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
            let own = edges.map(|(a, b)| owns(a, b));
            let dx = edges.map(|(a, b)| a.1 - b.1);
            let dy = edges.map(|(a, b)| b.0 - a.0);
            let mut w_row = edges.map(|(a, b)| edge(a, b, 0.5, 0.5));
            for y in 0..24usize {
                let (sx0, sx1) = solve_triangle_span(0, 24, w_row, dx, own);
                for x in 0..24usize {
                    let cx = x as f32 + 0.5;
                    let cy = y as f32 + 0.5;
                    let inside = (0..3).all(|i| {
                        let w = edge(edges[i].0, edges[i].1, cx, cy);
                        w > 0.0 || (w == 0.0 && own[i])
                    });
                    let in_span = x >= sx0 && x < sx1;
                    proptest::prop_assert_eq!(in_span, inside, "mismatch at ({},{}) for {:?}", x, y, p);
                }
                for i in 0..3 {
                    w_row[i] += dy[i];
                }
            }
        }

        #[test]
        fn detect_axis_aligned_quad_requires_diagonal_triangle_partition(
            missing0 in 0usize..4,
            missing1 in 0usize..4,
        ) {
            let tex = white_atlas(TextureOptions::NEAREST);
            let t = tex.get(TextureId::default()).unwrap();
            let corners = [
                Vertex { pos: Pos2::new(2.0, 3.0), uv: Pos2::ZERO, color: Color32::WHITE },
                Vertex { pos: Pos2::new(10.0, 3.0), uv: Pos2::ZERO, color: Color32::WHITE },
                Vertex { pos: Pos2::new(2.0, 9.0), uv: Pos2::ZERO, color: Color32::WHITE },
                Vertex { pos: Pos2::new(10.0, 9.0), uv: Pos2::ZERO, color: Color32::WHITE },
            ];
            let tri = |missing: usize| -> [u32; 3] {
                let mut out = [0u32; 3];
                let mut idx = 0;
                for c in 0..4 {
                    if c != missing {
                        out[idx] = c as u32;
                        idx += 1;
                    }
                }
                out
            };
            let t0 = tri(missing0);
            let t1 = tri(missing1);
            let detected = detect_axis_aligned_quad(&corners, t0, t1, t, 1.0).is_some();
            // Corner encoding: 0=(0,0), 1=(1,0), 2=(0,1), 3=(1,1); opposite corners XOR to 3.
            let diagonally_opposite = (missing0 ^ missing1) == 0b11;
            proptest::prop_assert_eq!(detected, diagonally_opposite);
        }

        #[test]
        fn extreme_finite_uvs_never_overflow_or_panic(
            u0_exp in -20i32..=37,
            v0_exp in -20i32..=37,
            u0_neg in proptest::bool::ANY,
            v0_neg in proptest::bool::ANY,
            du_exp in -20i32..=37,
            dv_exp in -20i32..=37,
            nearest in proptest::bool::ANY,
        ) {
            let (sw, sh) = (16usize, 16usize);
            let pitch = sw * 4;
            let options = if nearest { TextureOptions::NEAREST } else { TextureOptions::LINEAR };
            let tex = white_atlas(options);
            let signed = |exp: i32, neg: bool| {
                let mag = 10.0f32.powi(exp);
                if neg { -mag } else { mag }
            };
            let u0 = signed(u0_exp, u0_neg);
            let v0 = signed(v0_exp, v0_neg);
            let u1 = (u0 + 10.0f32.powi(du_exp)).clamp(-1e37, 1e37);
            let v1 = (v0 + 10.0f32.powi(dv_exp)).clamp(-1e37, 1e37);
            let clip_rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(sw as f32, sh as f32));
            let mesh = rect_mesh((1.0, 1.0), (10.0, 10.0), (u0, v0), (u1, v1), Color32::WHITE);
            let prim = [ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh.clone()) }];
            let mut buf = vec![0u8; pitch * sh];
            paint_primitives(
                &mut CanvasMut { pixels: &mut buf, pitch, width: sw, height: sh },
                &tex,
                &prim,
                1.0,
                false,
            );
            let clip = clip_pixels(clip_rect, 1.0, sw, sh).unwrap();
            let t = tex.get(TextureId::default()).unwrap();
            let mut tri_buf = vec![0u8; pitch * sh];
            let mut tri_canvas = CanvasMut { pixels: &mut tri_buf, pitch, width: sw, height: sh };
            rasterize_triangle(&mut tri_canvas, clip, t, [mesh.vertices[0], mesh.vertices[1], mesh.vertices[2]], 1.0);
        }
    }
}
