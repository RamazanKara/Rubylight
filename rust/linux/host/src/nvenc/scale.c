// Draws an app's picture in a client's size, like `Fit::draw` in scale.rs, on the GPU: one thread
// for each pixel of the client's picture. Compiled to PTX by build.rs.

typedef unsigned int u32;
typedef unsigned long long u64;

#define BLOCK_WIDTH 16
#define BLOCK_HEIGHT 8

struct sample {
    u32 before, after, share;
};

static inline struct sample sample(u32 at, u32 from, u32 to) {
    u64 place = (2ull * at + 1) * from * 128 / to;
    place = place > 128 ? place - 128 : 0;
    u32 last = from - 1;
    u32 before = (u32)(place >> 8);
    before = before < last ? before : last;
    struct sample found = {before, before < last ? before + 1 : last, (u32)(place & 255)};
    return found;
}

static inline u32 mix(u32 a, u32 b, u32 share) {
    const u32 even = 0x00ff00ffu;
    u32 low = ((a & even) * (256 - share) + (b & even) * share) >> 8;
    u32 high = ((a >> 8) & even) * (256 - share) + ((b >> 8) & even) * share;
    return (low & even) | (high & ~even);
}

static inline u32 pixel(const unsigned char *from, u64 pitch, u32 x, u32 y) {
    return *(const u32 *)(from + y * pitch + x * 4ull);
}

static inline u32 drawn(const unsigned char *from, u64 pitch, u32 from_width, u32 from_height,
                        u32 x, u32 y, u32 left, u32 top, u32 width, u32 height) {
    // Wraps around to a large number before the picture.
    x -= left;
    y -= top;
    if (x >= width || y >= height)
        return 0;
    struct sample across = sample(x, from_width, width);
    struct sample down = sample(y, from_height, height);
    u32 before = mix(pixel(from, pitch, across.before, down.before),
                     pixel(from, pitch, across.before, down.after), down.share);
    u32 after = mix(pixel(from, pitch, across.after, down.before),
                    pixel(from, pitch, across.after, down.after), down.share);
    return mix(before, after, across.share);
}

#ifdef __NVPTX__
__attribute__((nvptx_kernel)) void
scale(const unsigned char *from, unsigned char *to, u64 from_pitch, u64 to_pitch, u32 from_width,
      u32 from_height, u32 to_width, u32 to_height, u32 left, u32 top, u32 width, u32 height) {
    u32 x = __nvvm_read_ptx_sreg_ctaid_x() * BLOCK_WIDTH + __nvvm_read_ptx_sreg_tid_x();
    u32 y = __nvvm_read_ptx_sreg_ctaid_y() * BLOCK_HEIGHT + __nvvm_read_ptx_sreg_tid_y();
    if (x < to_width && y < to_height)
        *(u32 *)(to + y * to_pitch + x * 4ull) = drawn(from, from_pitch, from_width, from_height,
                                                      x, y, left, top, width, height);
}
#endif
