// Canonical HDR capture is full-range 10-bit BT.2020 PQ with one Y and CbCr per pixel.
// Average RGB in linear light so a bright stroke keeps its colour on a dark background.
#include <metal_stdlib>
using namespace metal;

constant float3 weights = float3(.2627, .6780, .0593);

float3 light(float y, float2 uv) {
    float2 br = y + uv * (2.0 * (1.0 - weights.br));
    float g = (y - dot(br, weights.br)) / weights.g;
    float3 pq = saturate(float3(br.y, g, br.x) / 1023.0);
    float3 p = pow(pq, 1.0 / 78.84375);
    return pow(max(p - .8359375, 0.0) / (18.8515625 - 18.6875 * p), 1.0 / .1593017578125);
}

float2 chroma(float3 linear) {
    float3 p = pow(linear, .1593017578125);
    float3 rgb = pow((.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
    return (rgb.br - dot(rgb, weights)) / (2.0 * (1.0 - weights.br));
}

kernel void subsample(texture2d<ushort, access::read> yIn [[texture(0)]],
                      texture2d<ushort, access::read> uvIn [[texture(1)]],
                      texture2d<ushort, access::write> yOut [[texture(2)]],
                      texture2d<ushort, access::write> uvOut [[texture(3)]],
                      constant uint &full [[buffer(0)]],
                      constant ushort *luma [[buffer(1)]],
                      uint2 at [[thread_position_in_grid]]) {
    if (at.x >= uvOut.get_width() || at.y >= uvOut.get_height()) return;
    float3 sum = 0.0;
    // Left-sited 4:2:0. Centre on the even column, halfway between rows.
    for (uint row = 0; row < 2; ++row) {
        for (int dx = -1; dx <= 1; ++dx) {
            uint2 pos = uint2(max(0, int(at.x * 2) + dx), at.y * 2 + row);
            ushort y = yIn.read(pos).x >> 6;
            float2 uv = float2(uvIn.read(pos).xy >> 6) - 512.0;
            sum += light(y, uv) * (dx == 0 ? .25 : .125);
            if (dx >= 0) {
                yOut.write(ushort4(full ? (y << 6) : luma[y]), pos);
            }
        }
    }
    float2 code = 512.0 + chroma(sum) * (full ? 1023.0 : 896.0);
    uvOut.write(ushort4(ushort2(clamp(code + .5, 0.0, 1023.0)) << 6, 0, 0), at);
}
