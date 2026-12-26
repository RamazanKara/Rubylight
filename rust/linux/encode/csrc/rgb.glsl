// Sampling, transfer functions and overlays shared by image and buffer outputs.
// BT.2100 HLG follows the host's color.hlsl reference, adapted from Foundation
// Sunshine (AlkaidLab/foundation-sunshine 880f1ef, Foundation Sunshine authors, GPL-3.0).
layout(binding = 2, std430) readonly buffer Layers { uint rgba[]; };
// A shader of its own, so that a picture shown pixel for pixel pays nothing for this
layout(constant_id = 3) const bool SHRINK = false;
layout(push_constant) uniform Parameters {
	vec4 luma, cb, cr;  // rows of the matrix, then what is added, in codes
	vec2 texel;         // one pixel of the target in the source's coordinates
	float code;
	uint pitch, height, width;
	vec2 origin;
	float white;
	uint flags;
	ivec2 cursorAt;
	uvec2 cursorSize;
	ivec2 menuAt;
	uvec2 menuSize;
	uint scale, visible;
} p;

// Source PQ, target PQ, HLG, BT.2020 SDR, compress highlights, pointer, panel, letterbox.
const uint PQ_IN = 1u, PQ_OUT = 2u, HLG = 4u, WIDE_SDR = 8u, TONE_MAP = 16u;
const uint CURSOR = 32u, MENU = 64u, BARS = 128u, SMPTE_C = 256u;

vec3 linear709(vec3 v)
{
	return mix(pow((v + .055) / 1.055, vec3(2.4)), v / 12.92, lessThanEqual(v, vec3(.04045)));
}
vec3 to2020(vec3 v)
{
	return v * mat3(.627404, .329283, .043313, .069097, .919540, .011362, .016391, .088013, .895595);
}
// SMPTE ST 2084 absolute display light, in nits. c2 - c3 = 1 - c1 = .1640625.
// Use that identity in both directions to avoid cancellation near the gamut limit.
vec3 nits(vec3 v)
{
	vec3 q = pow(v, vec3(1. / 78.84375));
	return 10000. * pow(max(q - .8359375, 0.) / (.1640625 + 18.6875 * (1. - q)), vec3(1. / .1593017578125));
}
vec3 pq(vec3 light)
{
	vec3 q = pow(light / 10000., vec3(.1593017578125));
	return pow(1. - .1640625 * (1. - q) / (1. + 18.6875 * q), vec3(78.84375));
}
vec3 to709(vec3 v)
{
	return v * mat3(1.660491, -.587641, -.072850, -.124550, 1.1329, -.008349,
	                  -.018151, -.100579, 1.11873);
}

// BT.2446-1 Method B and ICtCp gamut limiting, after Foundation Sunshine's
// MethodBScRgbToSdr and LimitSdrGamut (AlkaidLab/foundation-sunshine 9d761ba,
// PR #1387, Foundation Sunshine authors, GPL-3.0). Rubylight (RamazanKara,
// https://github.com/RamazanKara/Rubylight), 2026-12-24: port color.hlsl to GLSL.
bool inside(vec3 v)
{
	return all(greaterThanEqual(v, vec3(0.))) && all(lessThanEqual(v, vec3(1.)));
}
vec3 limitGamut(vec3 rgb709, vec3 target, mat3 lmsToTarget)
{
	if (inside(target)) return target;
	if (all(greaterThanEqual(target, vec3(1.)))) return vec3(1.);
	vec3 lms = rgb709 * mat3(.295809355, .623101305, .081089341,
	                         .156248976, .727325725, .116425299,
	                         .035135663, .156574727, .808289610);
	vec3 encoded = pq(clamp(lms * 100., 0., 10000.));
	float intensity = (encoded.x + encoded.y) * .5;
	if (intensity >= .50807842) return vec3(1.);
	float lo = 0., hi = 1.;
	vec3 inner = nits(vec3(intensity)) * .01, outer = target;
	// Reduce chroma at fixed intensity and hue, then intersect the last chord with the cube.
	for (int i = 0; i < 5; i++) {
		float mid = (lo + hi) * .5;
		vec3 trial = (nits(mix(vec3(intensity), encoded, mid)) * .01) * lmsToTarget;
		if (inside(trial)) { lo = mid; inner = trial; }
		else { hi = mid; outer = trial; }
	}
	if (hi == 1. && any(lessThan(lms, vec3(0.)))) return clamp(target, 0., 1.);
	vec3 chord = outer - inner;
	float reach = 1.;
	for (int i = 0; i < 3; i++) {
		if (outer[i] > 1.) reach = min(reach, (1. - inner[i]) / chord[i]);
		else if (outer[i] < 0.) reach = min(reach, -inner[i] / chord[i]);
	}
	return clamp(inner + chord * max(0., reach), 0., 1.);
}
vec3 methodB(vec3 light)
{
	vec3 v = to709(light);
	float y = dot(v, vec3(.212639, .715169, .072192));
	if (y <= 0.) return vec3(0.);
	float peak = float(p.flags >> 16);
	float gamma = 1.2 + .1264326 * log2(peak / 1000.);
	float bridge = 291. * pow(y / peak, 1. / gamma);
	const float knee = 55.0842, width = 16.44899;
	float luminance = bridge <= knee ? bridge : knee + width * log(1. + (bridge - knee) / width);
	v *= luminance / (100. * y);
	v = limitGamut(v, v, mat3(6.173362742, -5.320380568, .147017826,
	                         -1.324311500, 2.560226421, -.235914921,
	                         -.011816903, -.264672035, 1.276488938));
	if ((p.flags & WIDE_SDR) != 0u) v = to2020(v);
	else if ((p.flags & SMPTE_C) != 0u) {
		vec3 target = v * mat3(1.065379, -.055401, -.009978, -.019633, 1.036363,
		                       -.016730, .001632, .004412, .993956);
		v = limitGamut(v, target, mat3(6.650457157, -5.807419747, .156962590,
		                               -1.493468713, 2.762204921, -.268736208,
		                               -.007513590, -.260458703, 1.267972293));
	}
	return pow(max(v, 0.), vec3(1. / 2.4));
}
vec3 encodeLight(vec3 light)
{
	if ((p.flags & PQ_OUT) != 0u) return pq(light);
	if ((p.flags & HLG) != 0u) {
		// BT.2100 reference display at 1000 nits, system gamma 1.2.
		vec3 display = light / 1000.;
		vec3 scene = display * pow(max(dot(display, vec3(.2627, .6780, .0593)), 1e-6), -1. / 6.);
		return mix(.17883277 * log(max(12. * scene - .28466892, 1e-6)) + .55991073,
		           sqrt(3. * scene), lessThanEqual(scene, vec3(1. / 12.)));
	}
	vec3 v = light / p.white;
	if ((p.flags & WIDE_SDR) != 0u)
		return mix(1.099 * pow(v, vec3(.45)) - .099, 4.5 * v, lessThan(v, vec3(.018)));
	v = max(to709(v), 0.);
	return min(mix(1.055 * pow(v, vec3(1. / 2.4)) - .055, 12.92 * v, lessThanEqual(v, vec3(.0031308))), 1.);
}
// The part of the source that a pixel of a smaller picture shows: from, to. Taking one sample of it would
// drop lines that lie between two. The edges are rounded so that whole pixels stay whole.
vec4 shownBy(vec2 uv)
{
	vec2 size = vec2(textureSize(source, 0)), wide = clamp(size * p.texel, 1., 8.);
	vec2 from = floor((uv * size - wide * .5) * 256. + .5) / 256.;
	return vec4(from, from + floor(wide * 256. + .5) / 256.);
}
// How much of the pixels from `at` on lies in there
vec2 covered(vec4 part, vec2 at)
{
	return clamp(min(part.zw, at + 1.) - max(part.xy, at), 0., 1.);
}
vec3 mean(vec4 part)
{
	vec2 size = vec2(textureSize(source, 0)), from = floor(part.xy);
	vec3 sum = vec3(0.);
	// The sampler mixes two pixels at a time, in the ratio that the place between them gives.
	for (float y = from.y; y < part.w; y += 2.) {
		for (float x = from.x; x < part.z; x += 2.) {
			vec2 first = covered(part, vec2(x, y)), second = covered(part, vec2(x, y) + 1.);
			vec2 both = first + second;
			sum += textureLod(source, (vec2(x, y) + .5 + second / both) / size, 0.).rgb * (both.x * both.y);
		}
	}
	return sum / ((part.z - part.x) * (part.w - part.y));
}
vec4 pointerAt(ivec2 at)
{
	uvec2 xy = uvec2(at - p.cursorAt);
	if (any(greaterThanEqual(xy, p.cursorSize))) return vec4(0.);
	return unpackUnorm4x8(rgba[p.menuSize.x * p.menuSize.y + xy.y * p.cursorSize.x + xy.x]);
}
vec4 meanPointer(vec4 part)
{
	vec4 sum = vec4(0.);
	ivec2 from = max(ivec2(floor(part.xy)), p.cursorAt);
	ivec2 to = min(ivec2(ceil(part.zw)), p.cursorAt + ivec2(p.cursorSize));
	for (int y = from.y; y < to.y; y++) {
		for (int x = from.x; x < to.x; x++) {
			vec4 v = pointerAt(ivec2(x, y));
			vec2 share = covered(part, vec2(x, y));
			sum += vec4(v.rgb * v.a, v.a) * (share.x * share.y);
		}
	}
	return sum.a > 0. ? vec4(sum.rgb / sum.a, sum.a / ((part.z - part.x) * (part.w - part.y))) : vec4(0.);
}
vec3 rgb(vec2 at)
{
	vec2 uv = (at - p.origin) * p.texel;
	vec4 part = SHRINK ? shownBy(uv) : vec4(0.);
	vec3 v = SHRINK ? mean(part) : textureLod(source, uv, 0.).rgb;
	if (p.flags == 0u) return v;
	bool hdr = (p.flags & PQ_IN) != 0u;
	if ((p.flags & BARS) != 0u && (any(lessThan(uv, vec2(0.))) || any(greaterThanEqual(uv, vec2(1.)))))
		v = vec3(0.);
	if ((p.flags & MENU) != 0u) {
		uvec2 xy = uvec2(ivec2(at) - p.menuAt) / p.scale;
		if (all(lessThan(xy, p.menuSize))) {
			v = unpackUnorm4x8(rgba[xy.y * p.menuSize.x + xy.x]).rgb;
			hdr = false;
		}
	}
	vec4 arrow = vec4(0.);
	if ((p.flags & CURSOR) != 0u && all(greaterThanEqual(uv, vec2(0.))) && all(lessThan(uv, vec2(1.)))) {
		arrow = SHRINK ? meanPointer(part) : pointerAt(ivec2(uv * textureSize(source, 0)));
	}
	if (!hdr && (p.flags & (PQ_OUT | HLG | WIDE_SDR)) == 0u) return mix(v, arrow.rgb, arrow.a);
	if (hdr && (p.flags & PQ_OUT) != 0u && arrow.a == 0.) return v;
	vec3 light = hdr ? nits(v) : to2020(linear709(v)) * p.white;
	if (arrow.a > 0.) light = mix(light, to2020(linear709(arrow.rgb)) * p.white, arrow.a);
	if (hdr && (p.flags & TONE_MAP) != 0u) return methodB(light);
	return encodeLight(light);
}
