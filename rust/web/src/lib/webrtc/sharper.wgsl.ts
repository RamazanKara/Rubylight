// The shaders of the sharper picture (sharper.ts).
//
// AMD FidelityFX FSR 1 (EASU and RCAS), Copyright (c) 2021 Advanced Micro Devices, Inc. MIT license:
// rust/web/public/licenses/FSR1-MIT.txt, https://github.com/GPUOpen-Effects/FidelityFX-FSR.
// Ported 2026-12-25 for RamazanKara/Rubylight from Nightjar's GLSL port
// (client/app/src/main/assets/shaders/easu.frag and rcas.frag): WGSL, exact texel loads, flat
// areas left early, and one conversion of the browser's video texture ahead of both passes: every
// load from that texture converts its colours anew, and EASU makes twelve for each pixel it draws.

const COMMON = /* wgsl */ `
struct Picture {
  shown: vec2f,   // the picture inside the video, in the video's pixels
  size: vec2f,    // what is drawn, in the screen's pixels
  sharpness: f32, // RCAS: 0 leaves the picture as it is, 1 is the most
}
@group(0) @binding(0) var<uniform> picture: Picture;

@vertex fn corners(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
`;

export const COPY_SHADER = /* wgsl */ `${COMMON}
@group(0) @binding(1) var video: texture_external;

// The picture without the padding below and to the right of it, which lies past the target's edge.
@fragment fn copy(@builtin(position) at: vec4f) -> @location(0) vec4f {
  return vec4f(textureLoad(video, vec2i(at.xy)).rgb, 1.0);
}
`;

export const ENLARGE_SHADER = /* wgsl */ `${COMMON}
@group(0) @binding(1) var video: texture_2d<f32>;

fn load(p: vec2i) -> vec3f {
  return textureLoad(video, clamp(p, vec2i(0), vec2i(picture.shown) - 1), 0).rgb;
}

fn luma(c: vec3f) -> f32 { return c.b * 0.5 + (c.r * 0.5 + c.g); }

struct Edge { dir: vec2f, len: f32 }

fn edge(sum: Edge, w: f32, a: f32, b: f32, c: f32, d: f32, e: f32) -> Edge {
  let gradient = vec2f(d - b, e - a);
  let reversal = max(abs(vec2f(d, e) - c), abs(c - vec2f(b, a)));
  let along = clamp(abs(gradient) / max(reversal, vec2f(1.0e-3)), vec2f(0.0), vec2f(1.0));
  return Edge(sum.dir + gradient * w, sum.len + dot(along, along) * w);
}

// The colour in rgb with its weight in a.
fn tap(off: vec2f, dir: vec2f, len: vec2f, lob: f32, clp: f32, c: vec3f) -> vec4f {
  let v = vec2f(dot(off, dir), dot(off, vec2f(-dir.y, dir.x))) * len;
  let d2 = min(dot(v, v), clp);
  var wB = 0.4 * d2 - 1.0;
  var wA = lob * d2 - 1.0;
  wB *= wB;
  wA *= wA;
  wB = 1.5625 * wB - 0.5625;
  return vec4f(c, 1.0) * (wB * wA);
}

@fragment fn enlarge(@builtin(position) at: vec4f) -> @location(0) vec4f {
  let source = at.xy * picture.shown / picture.size - 0.5;
  let base = floor(source);
  let pp = source - base;
  let p = vec2i(base);
  let b = load(p + vec2i(0, -1));
  let c = load(p + vec2i(1, -1));
  let e = load(p + vec2i(-1, 0));
  let f = load(p);
  let g = load(p + vec2i(1, 0));
  let h = load(p + vec2i(2, 0));
  let i = load(p + vec2i(-1, 1));
  let j = load(p + vec2i(0, 1));
  let k = load(p + vec2i(1, 1));
  let l = load(p + vec2i(2, 1));
  let n = load(p + vec2i(0, 2));
  let o = load(p + vec2i(1, 2));
  let low = min(min(f, g), min(j, k));
  let high = max(max(f, g), max(j, k));
  // Nothing between these four to shape: the result is clamped to them anyway.
  if (all(high - low < vec3f(1.0 / 255.0))) { return vec4f(f, 1.0); }
  let lf = luma(f);
  let lg = luma(g);
  let lj = luma(j);
  let lk = luma(k);
  var sum = Edge(vec2f(0.0), 0.0);
  sum = edge(sum, (1.0 - pp.x) * (1.0 - pp.y), luma(b), luma(e), lf, lg, lj);
  sum = edge(sum, pp.x * (1.0 - pp.y), luma(c), lf, lg, luma(h), lk);
  sum = edge(sum, (1.0 - pp.x) * pp.y, lf, luma(i), lj, lk, luma(n));
  sum = edge(sum, pp.x * pp.y, lg, lj, lk, luma(l), luma(o));
  let square = dot(sum.dir, sum.dir);
  var dir = vec2f(1.0, 0.0);
  if (square >= 1.0 / 32768.0) { dir = sum.dir * inverseSqrt(square); }
  var len = sum.len * 0.5;
  len *= len;
  let stretch = dot(dir, dir) / max(abs(dir.x), abs(dir.y));
  let len2 = vec2f(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
  let lob = 0.5 + ((0.25 - 0.04) - 0.5) * len;
  let clp = 1.0 / lob;
  var sums = tap(vec2f(0.0, -1.0) - pp, dir, len2, lob, clp, b);
  sums += tap(vec2f(1.0, -1.0) - pp, dir, len2, lob, clp, c);
  sums += tap(vec2f(-1.0, 1.0) - pp, dir, len2, lob, clp, i);
  sums += tap(vec2f(0.0, 1.0) - pp, dir, len2, lob, clp, j);
  sums += tap(-pp, dir, len2, lob, clp, f);
  sums += tap(vec2f(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
  sums += tap(vec2f(1.0, 1.0) - pp, dir, len2, lob, clp, k);
  sums += tap(vec2f(2.0, 1.0) - pp, dir, len2, lob, clp, l);
  sums += tap(vec2f(2.0, 0.0) - pp, dir, len2, lob, clp, h);
  sums += tap(vec2f(1.0, 0.0) - pp, dir, len2, lob, clp, g);
  sums += tap(vec2f(1.0, 2.0) - pp, dir, len2, lob, clp, o);
  sums += tap(vec2f(0.0, 2.0) - pp, dir, len2, lob, clp, n);
  return vec4f(clamp(sums.rgb / sums.a, low, high), 1.0);
}
`;

export const SHARPEN_SHADER = /* wgsl */ `${COMMON}
@group(0) @binding(1) var scaled: texture_2d<f32>;

fn load(p: vec2i) -> vec3f {
  return textureLoad(scaled, clamp(p, vec2i(0), vec2i(picture.size) - 1), 0).rgb;
}

@fragment fn sharpen(@builtin(position) at: vec4f) -> @location(0) vec4f {
  let p = vec2i(at.xy);
  let b = load(p + vec2i(0, -1));
  let d = load(p + vec2i(-1, 0));
  let e = load(p);
  let f = load(p + vec2i(1, 0));
  let h = load(p + vec2i(0, 1));
  let low = min(min(b, d), min(f, h));
  let high = max(max(b, d), max(f, h));
  let hitLow = min(low, e) / max(4.0 * high, vec3f(1.0e-3));
  let hitHigh = (1.0 - max(high, e)) / min(4.0 * low - 4.0, vec3f(-1.0e-3));
  let lobes = max(-hitLow, hitHigh);
  let lobe = max(-0.1875, min(max(max(lobes.r, lobes.g), lobes.b), 0.0)) * picture.sharpness;
  return vec4f((lobe * (b + d + f + h) + e) / (4.0 * lobe + 1.0), 1.0);
}
`;
