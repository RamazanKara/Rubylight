/* The C side of rubylight-linux-encode. Every struct matches one in src/ffi.rs. */
#ifndef RL_ENCODE_H
#define RL_ENCODE_H
#include <stdint.h>
#include <stddef.h>

struct rl_hdr {
	uint16_t display_primaries[3][2]; /* red, green, blue; 0.00002 */
	uint16_t white_point[2];
	uint32_t max_luminance, min_luminance; /* 0.0001 nits */
	uint16_t max_cll, max_fall;
};

struct rl_settings {
	const char *codec;      /* libavcodec's name of the encoder; unused by x264 */
	const char *device;     /* render node, or NULL */
	const char *preset;
	const char *options;    /* key=value:key=value for the encoder, or NULL */
	int32_t width, height, fps_num, fps_den;
	int32_t bitrate_kbps, vbv_kbits;
	int32_t slices, threads, references;
	int32_t ten_bit, yuv444, whole_frames;
	int32_t multipass, split, spatial_aq; /* NVENC: its own numbers */
	int32_t reserved; /* The PyroWave worker receives this struct verbatim in rl_start v1. */
	/* ITU-T H.273 numbers */
	int32_t primaries, transfer, matrix, full_range;
	int32_t hdr;            /* the fields below are set */
	struct rl_hdr metadata;
};

struct rl_layer {
	const uint8_t *rgba;
	int32_t at[2];
	uint32_t size[2];
};
struct rl_view {
	uint32_t active[4]; /* x, y, width, height in stream pixels */
	float white_nits;
	uint32_t source_pq, tone_map_peak, scale;
	struct rl_layer cursor, menu;
	uint64_t revision;
	uint32_t packing, visible[2];
};

struct rl_dmabuf {
	int32_t planes;
	int32_t fds[4];
	uint32_t offsets[4], strides[4];
	uint32_t fourcc, width, height;
	uint64_t modifier;
	struct rl_view view;
};

struct rl_plane { uint8_t *data; int32_t stride; };

/* A piece of a frame, in the order it goes on the wire. */
struct rl_piece { const uint8_t *data; size_t size; int32_t last, keyframe; };
typedef void (*rl_emit)(void *context, const struct rl_piece *piece);

struct rl_x264;
struct rl_x264 *rl_x264_open(const struct rl_settings *settings, char *error, size_t room);
void rl_x264_close(struct rl_x264 *e);
int rl_x264_planes(struct rl_x264 *e, struct rl_plane planes[3]);
int rl_x264_focus(const struct rl_x264 *e);
int rl_x264_encode(struct rl_x264 *e, int64_t number, int keyframe, float *deltas,
	size_t cells, rl_emit emit, void *context);

struct rl_qp;
struct rl_qp *rl_qp_open(void);
void rl_qp_close(struct rl_qp *q);
int rl_qp_read(struct rl_qp *q, const uint8_t *data, size_t bytes, uint32_t *values, size_t cells);
int rl_x264_bitrate(struct rl_x264 *e, int32_t kbps, int32_t vbv_kbits);
int rl_x264_invalidate(struct rl_x264 *e, int64_t from);

/* Terminal I/O errors belong to one DRM render node. Each public entry
 * selects its card for nested Vulkan, CUDA and codec calls, restoring the
 * previous one even when an output callback re-enters the library. */
unsigned rl_gpu_node(const char *node);
int rl_gpu_failed(unsigned card);
int rl_gpu_stale(unsigned card);
void rl_gpu_sleep(int preparing);
void rl_gpu_session(unsigned card, int open);
void rl_gpu_set_idle(unsigned card, int enable);
void rl_gpu_fail(unsigned card);
int rl_gpu_any_failed(void);
unsigned rl_gpu_current(void);
unsigned rl_gpu_enter(unsigned card);
void rl_gpu_leave(unsigned *previous);
#define RL_GPU_SCOPE(card) unsigned previous_card __attribute__((cleanup(rl_gpu_leave))) = rl_gpu_enter(card)
int rl_gpu_stopped(void);
void rl_gpu_stop(void);
struct rl_av;
/* The Frame Warp worker owns its own command buffers and import cache. Only the
 * thumbnail and the optional packed HUD mask ever leave device memory. */
struct rl_warp {
	uint32_t constants[16];
	size_t history_bytes, thumbnail_bytes, mask_bytes;
	uint8_t *thumbnail;
	uint32_t *mask;
};
struct rl_av *rl_warp_open(const char *node);
int rl_warp_run(struct rl_av *e, const struct rl_dmabuf *image, const struct rl_warp *pass, char *error, size_t room);
/* Opens what NVENC needs to take GPU buffers from `device`, a render node or NULL, and keeps it for the
 * process: 0.3 s the first time, which the first picture would take otherwise. Nothing after that. */
int rl_av_prepare(const char *device, char *error, size_t room);
/* The same, and has the driver translate the shader that converts the first picture of an SDR or HDR stream. */
int rl_av_prepare_conversion(const char *device, int hdr, char *error, size_t room);
void *rl_vaapi_open(const char *node, char *error, size_t room);
void rl_vaapi_close(void *device);
int rl_vaapi_supports(void *device, const struct rl_settings *s);
int rl_av_supports(struct rl_av *e);
int rl_vaapi_packed(void *device, int av1, int ten_bit, int width, int height);
struct rl_av *rl_av_open(const struct rl_settings *settings, void *vaapi, char *error, size_t room);
void rl_av_close(struct rl_av *e);
int rl_av_pipeline(struct rl_av *e);
int rl_av_wait_inputs(struct rl_av *e);
int rl_av_drain(struct rl_av *e, rl_emit emit, void *context, char *error, size_t room);
void rl_av_hdr(struct rl_av *e, const struct rl_hdr *metadata);
int rl_av_planes(struct rl_av *e, struct rl_plane planes[3], char *error, size_t room);
/* What rl_av_encode returns when this GPU cannot read the buffer */
#define RL_REFUSED (-0x7265)
int rl_av_can_repeat(const struct rl_av *e);
int rl_av_check_import(struct rl_av *e, const struct rl_dmabuf *image, char *error, size_t room);
int rl_av_encode(struct rl_av *e, const struct rl_dmabuf *image, int64_t number, int keyframe, int repeat,
		 rl_emit emit, void *context, char *error, size_t room);
/* PyroWave 1.x: encode and size, then packetize straight into the caller's buffer. */
int rl_av_wave(struct rl_av *e, const struct rl_dmabuf *image, size_t budget, size_t boundary,
	       size_t *bytes, size_t *count, char *error, size_t room);
int rl_av_packetize(struct rl_av *e, size_t boundary, size_t *count, void *packets, void *bytes, size_t size,
		    char *error, size_t room);
/* Whether rl_av_bitrate leaves the open encoder running, without a keyframe */
int rl_av_live_bitrate(const struct rl_av *e);
/* 1 when the encoder was started again and its next picture is a keyframe */
int rl_av_bitrate(struct rl_av *e, int32_t kbps, int32_t vbv_kbits, char *error, size_t room);
#endif
