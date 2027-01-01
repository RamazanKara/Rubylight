/*
 * The encoders of libavcodec: VA-API, NVENC, Vulkan and Quick Sync on the GPU, and x265 and
 * libaom on the CPU.
 *
 * Pictures come from memory, or as DMA-BUFs that the GPU converts without a copy through the
 * CPU: DRM frame -> mapped into VA-API or Vulkan -> scaled and converted -> encoder. NVENC reads
 * what the conversion wrote through CUDA, without a copy.
 */
#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <drm_fourcc.h>
#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_drm.h>
#include <libavutil/hwcontext_vulkan.h>
#include <libavutil/imgutils.h>
#include <libavutil/mastering_display_metadata.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include "encode.h"
#include "convert.h"
#include "surfaces.h"
#include "pipeline.h"
#include "wave.h"
#include "import.h"
#include "priority.h"
#include "worker.h"

/* VULKAN is PyroWave and the frame warp; video codecs do not use it. */
enum kind { SOFTWARE, VAAPI, NVENC, VULKAN };

struct rl_av {
	unsigned card;
	struct rl_settings s;
	char *codec_name, *device_name, *preset, *options;
	const AVCodec *codec;
	enum kind kind;
	enum AVPixelFormat memory_format;  /* what planes() offers */
	AVCodecContext *ctx;
	AVFrame *converted;                /* last completed GPU input, until the next conversion */
	AVFrame *input;                    /* the picture planes() hands out */
	int input_hdr;                     /* current metadata attached to input */
	AVPacket *packet;
	struct rl_pipeline pipeline;
	AVBufferRef *device;               /* the encoder's */
	AVBufferRef *upload;               /* frames that pictures from memory go to */
	/* GPU conversion */
	AVBufferRef *drm, *drm_frames;
	AVFilterGraph *graph;
	AVFilterContext *source, *sink;    /* VA-API */
	AVBufferRef *vulkan, *vulkan_frames;
	struct shared_device *shared;
	struct rl_convert *convert;        /* NVENC, VA-API and Vulkan */
	struct rl_wave *wave;
	struct rl_worker *worker;
	int try_worker;
	const struct rl_warp *warp;
	size_t budget;
	struct rl_surfaces *surfaces;              /* VA-API or CUDA output buffers */
	struct rl_import *import;          /* cache of a compositor’s buffers */
	uint32_t in_width, in_height, in_fourcc;
	int by_dmabuf;
};

static __thread char log_line[256];
/* FFmpeg reports several different missing NVENC capabilities as ENOSYS, then
 * overwrites the reason with a generic error. Match only this context's warning. */
static _Thread_local AVCodecContext *checking_refs;
static _Thread_local int unsupported_refs;
static void log_message(void *context, int level, const char *format, va_list arguments)
{
	if (checking_refs && context == checking_refs && level == AV_LOG_WARNING &&
	    !strcmp(format, "Multiple reference frames are not supported by the device\n"))
		unsupported_refs = 1;
	if (level > AV_LOG_ERROR) return;
	vsnprintf(log_line, sizeof(log_line), format, arguments);
	log_line[strcspn(log_line, "\n")] = 0;
}

static void use_own_callback(void) { av_log_set_callback(log_message); }
static void start_log(void)
{
	static pthread_once_t once = PTHREAD_ONCE_INIT;
	pthread_once(&once, use_own_callback);
}

static int fail(char *error, size_t room, const char *what, int code)
{
	char reason[AV_ERROR_MAX_STRING_SIZE] = "";
	if (code < 0) av_strerror(code, reason, sizeof(reason));
	snprintf(error, room, "%s%s%s%s%s%s", what, reason[0] ? ": " : "", reason,
		 log_line[0] ? " (" : "", log_line, log_line[0] ? ")" : "");
	return code < 0 ? code : AVERROR_UNKNOWN;
}

/* DRM's render nodes have distinct minor numbers below 256. The
 * unnamed/default device has its own slot. No locks on submissions. */
static atomic_int failed[257], any_failed;
static _Thread_local unsigned current_card;
_Thread_local int rl_out_of_memory;

/* A card token also identifies the wake cycle in which it was opened.
 * Work from a previous cycle must never trip the new device's latch. */
#define CARD_MASK 511u
static atomic_uint generation;
static atomic_int sleeping;
/* Order only faults against power changes. Submissions never take this lock. */
static pthread_mutex_t power = PTHREAD_MUTEX_INITIALIZER;

static unsigned node_index(const char *node)
{
	if (!node) return 0;
	const char *base = strrchr(node, '/');
	base = base ? base + 1 : node;
	if (strncmp(base, "renderD", 7) || !base[7]) return 0;
	unsigned id = 0;
	for (base += 7; *base; ++base) {
		if (*base < '0' || *base > '9') return 0;
		id = 10 * id + (*base - '0');
		if (id >= 256) return 0;
	}
	return id + 1;
}

unsigned rl_gpu_node(const char *node) { return atomic_load(&generation) | node_index(node); }
void rl_gpu_sleep(int preparing)
{
	pthread_mutex_lock(&power);
	atomic_store(&sleeping, 1);
	atomic_fetch_add(&generation, CARD_MASK + 1);
	if (!preparing) atomic_store(&sleeping, 0);
	pthread_mutex_unlock(&power);
}
int rl_gpu_stale(unsigned card)
{
	return (card & ~CARD_MASK) != atomic_load(&generation) || atomic_load(&sleeping);
}
int rl_gpu_failed(unsigned card) { return rl_gpu_stale(card) || atomic_load(&failed[card & CARD_MASK]); }
void rl_gpu_fail(unsigned card)
{
	pthread_mutex_lock(&power);
	if (!rl_gpu_stale(card)) {
		atomic_store(&failed[card & CARD_MASK], 1);
		atomic_store(&any_failed, 1);
	}
	pthread_mutex_unlock(&power);
}
int rl_gpu_any_failed(void) { return atomic_load(&any_failed); }
unsigned rl_gpu_current(void) { return current_card; }
unsigned rl_gpu_enter(unsigned card)
{
	unsigned previous = current_card;
	current_card = card;
	return previous;
}
void rl_gpu_leave(unsigned *previous) { current_card = *previous; }
int rl_gpu_stopped(void) { return rl_gpu_failed(current_card); }
void rl_gpu_stop(void) { rl_gpu_fail(current_card); }

static int stopped(char *error, size_t room)
{
	snprintf(error, room, "GPU work stopped after a driver failure. Restart the host before using hardware encoding");
	return AVERROR(EIO);
}

static enum AVPixelFormat gpu_format(const struct rl_settings *s)
{
	if (s->yuv444) return s->ten_bit ? AV_PIX_FMT_YUV444P16 : AV_PIX_FMT_YUV444P;
	return s->ten_bit ? AV_PIX_FMT_P010 : AV_PIX_FMT_NV12;
}

static int add_hdr(const struct rl_settings *s, AVFrame *frame);

/* NVENC writes the display's metadata only when it is there as the encoder opens. */
static int hdr_from_start(const struct rl_settings *s, AVCodecContext *c)
{
	int ret = 0;
#if LIBAVCODEC_VERSION_MAJOR >= 61
	AVFrame *frame = av_frame_alloc();

	ret = frame ? add_hdr(s, frame) : AVERROR(ENOMEM);
	for (int i = 0; frame && ret >= 0 && i < frame->nb_side_data; i++)
		ret = av_frame_side_data_clone(&c->decoded_side_data, &c->nb_decoded_side_data, frame->side_data[i], 0);
	av_frame_free(&frame);
#endif
	return ret;
}

typedef int (*codec_open)(AVCodecContext *, const AVCodec *, AVDictionary **);

static int try_codec(struct rl_av *e, AVBufferRef *frames, char *error, size_t room, codec_open open)
{
	const struct rl_settings *s = &e->s;
	char text[512];
	AVCodecContext *c = e->ctx = avcodec_alloc_context3(e->codec);
	int ret;

	if (!c) return fail(error, room, "no memory for the encoder", AVERROR(ENOMEM));
	c->width = s->width;
	c->height = s->height;
	c->time_base = (AVRational){ s->fps_den, s->fps_num };
	c->framerate = (AVRational){ s->fps_num, s->fps_den };
	c->bit_rate = c->rc_max_rate = (int64_t)s->bitrate_kbps * 1000;
	if (e->kind != SOFTWARE || strcmp(e->codec->name, "libx265")) c->rc_min_rate = c->bit_rate;
	c->rc_buffer_size = s->vbv_kbits * 1000;
	c->rc_initial_buffer_occupancy = (int64_t)c->rc_buffer_size * 3 / 4;
	/* VA-API keeps the length of a group in 16 bits. */
	c->gop_size = e->kind == VAAPI ? INT16_MAX : INT_MAX;
	c->keyint_min = c->gop_size;
	c->max_b_frames = 0;
	c->refs = e->kind == SOFTWARE ? 1 : s->references;
	c->slices = e->kind == SOFTWARE ? 0 : s->slices;
	c->thread_count = e->kind == SOFTWARE ? s->threads : 1;
	c->thread_type = FF_THREAD_SLICE;
	c->flags |= AV_CODEC_FLAG_CLOSED_GOP | AV_CODEC_FLAG_LOW_DELAY;
	c->color_primaries = s->primaries;
	c->color_trc = s->transfer;
	c->colorspace = s->matrix;
	c->color_range = s->full_range ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
	c->chroma_sample_location = s->yuv444 ? AVCHROMA_LOC_UNSPECIFIED : AVCHROMA_LOC_LEFT;
	if (frames) {
		c->hw_frames_ctx = av_buffer_ref(frames);
		if (!c->hw_frames_ctx) {
			ret = AVERROR(ENOMEM);
			goto failed;
		}
		c->pix_fmt = ((AVHWFramesContext *)frames->data)->format;
	} else {
		c->pix_fmt = e->memory_format;
	}

	/* Some tuning knobs are absent on older FFmpeg or individual codecs.
	 * A present option with a rejected value is always an error. */
#define SET_OPTION(key, value, optional) do { \
	ret = av_opt_set(c->priv_data, key, value, 0); \
	if (ret < 0 && !((optional) && ret == AVERROR_OPTION_NOT_FOUND)) { \
		avcodec_free_context(&e->ctx); \
		snprintf(text, sizeof(text), "%s option %s", e->codec->name, key); \
		return fail(error, room, text, ret); \
	} \
} while (0)
#define SET(key, value) SET_OPTION(key, value, 0)
#define OPTIONAL(key, value) SET_OPTION(key, value, 1)
	log_line[0] = 0;
	switch (e->kind) {
	case VAAPI:
		OPTIONAL("async_depth", "1");
		OPTIONAL("idr_interval", "0");
		break;
	case NVENC:
		SET("preset", e->preset ? e->preset : "p1");
		SET("tune", "ull");
		SET("rc", "cbr");
		/* send_frame itself can pull output. NVENC's readiness threshold
		 * must allow the second submission before the first lock. */
		SET("delay", e->pipeline.io ? "2" : "0");
		SET("zerolatency", "1");
		SET("forced-idr", "1");
		/* With two passes NVENC's AV1 sends several times the bitrate asked for on noisy pictures. */
		snprintf(text, sizeof(text), "%d", e->codec->id == AV_CODEC_ID_AV1 ? 0 : s->multipass);
		SET("multipass", text);
		/* H.264 cannot be split, and has no such option. */
		snprintf(text, sizeof(text), "%d", s->split);
		OPTIONAL("split_encode_mode", text);
		SET("spatial-aq", s->spatial_aq ? "1" : "0");
		OPTIONAL("ldkfs", "1");
		OPTIONAL("aud", "0");
		break;
	case VULKAN: /* no codec of FFmpeg's */
		break;
	case SOFTWARE:
		if (!strcmp(e->codec->name, "libx265")) {
			/* x265 returns a picture at once only without slices; rows run in parallel. */
			int n = snprintf(text, sizeof(text), "log-level=error:info=0:keyint=-1:repeat-headers=1:"
					 "frame-threads=1:slices=1:wpp=1:pools=%d", s->threads);
			if (s->hdr)
				snprintf(text + n, sizeof(text) - n,
					 ":hdr10=1:master-display=G(%u,%u)B(%u,%u)R(%u,%u)WP(%u,%u)L(%u,%u):max-cll=%u,%u",
					 s->metadata.display_primaries[1][0], s->metadata.display_primaries[1][1],
					 s->metadata.display_primaries[2][0], s->metadata.display_primaries[2][1],
					 s->metadata.display_primaries[0][0], s->metadata.display_primaries[0][1],
					 s->metadata.white_point[0], s->metadata.white_point[1],
					 s->metadata.max_luminance, s->metadata.min_luminance, s->metadata.max_cll, s->metadata.max_fall);
			SET("preset", e->preset ? e->preset : "ultrafast");
			SET("tune", "zerolatency");
			SET("forced-idr", "1");
			SET("x265-params", text);
		} else if (!strcmp(e->codec->name, "libaom-av1")) {
			if (!e->preset) { ret = AVERROR(EINVAL); goto failed; }
			/* Custom option sets can replace cpu-used. */
			const int tune = !e->options && !strcmp(e->preset, "9");
			const char *tiles = s->threads > 3 ? "2x2" : s->threads > 1 ? "2x1" : "1x1";
			/* Give eight workers a tile each, keeping at least 128 lines per row. */
			if (tune && s->threads >= 8 && s->width >= 512 && s->height >= 512)
				tiles = "2x4";
			/* Not SVT-AV1: libavcodec asks that for output only when the next picture comes. */
			SET("usage", "realtime");
			/* libavcodec's own option ends at 8, and refuses more; libaom goes on to 10. */
			snprintf(text, sizeof(text), "cpu-used=%s", e->preset);
			SET("cpu-used", "8");
			SET("aom-params", text);
			SET("lag-in-frames", "0");
			SET("row-mt", "1");
			SET("tiles", tiles);
			SET("aq-mode", "3");
			SET("error-resilience", "0");
			OPTIONAL("enable-cdef", "1");
			OPTIONAL("enable-global-motion", "0");
			/* At speed 9, refining intra prediction angles can stall a keyframe on
			 * sharp edges between block boundaries. Keep the base directions. */
			if (tune)
				OPTIONAL("enable-angle-delta", "0");
		}
		break;
	}
	if (e->kind == NVENC && (ret = hdr_from_start(s, c)) < 0) goto failed;
	if (e->options) {
		/* The encoder's own ones, and those of every encoder, as qmin. */
		AVDictionary *options = NULL;
		ret = av_dict_parse_string(&options, e->options, "=", ":", 0);
		if (ret >= 0) ret = av_opt_set_dict2(c, &options, AV_OPT_SEARCH_CHILDREN);
		if (ret >= 0 && av_dict_count(options)) ret = AVERROR_OPTION_NOT_FOUND;
		av_dict_free(&options);
		if (ret < 0) goto failed;
	}
#undef SET
#undef OPTIONAL
#undef SET_OPTION
	log_line[0] = 0;
	if (e->kind != SOFTWARE && rl_gpu_stopped()) ret = stopped(error, room);
	else {
		checking_refs = e->kind == NVENC && c->refs ? c : NULL;
		unsupported_refs = 0;
		ret = open(c, e->codec, NULL);
		checking_refs = NULL;
		/* Without NV_ENC_CAPS_SUPPORT_MULTIPLE_REF_FRAMES even an explicit
		 * one is refused. Rebuild the same session with driver-selected refs. */
		if (ret == AVERROR(ENOSYS) && unsupported_refs && e->kind == NVENC && e->s.references) {
			avcodec_free_context(&e->ctx);
			e->s.references = 0;
			return try_codec(e, frames, error, room, open);
		}
	}
	if (ret >= 0) return 0;
failed:
	fail(error, room, e->codec->name, ret);
	avcodec_free_context(&e->ctx);
	return ret;
}

static int open_codec(struct rl_av *e, AVBufferRef *frames, char *error, size_t room)
{
	return try_codec(e, frames, error, room, avcodec_open2);
}

static int shared_vulkan(struct rl_av *e);

static int memory_input(struct rl_av *e, char *error, size_t room)
{
	AVBufferRef *frames = NULL;
	int ret;

	/* NVENC must use the selected render node for uploaded frames too. Asking
	 * FFmpeg to choose a CUDA ordinal can silently select a different board. */
	if (e->kind == NVENC && !e->device) {
		ret = av_hwdevice_ctx_create(&e->drm, AV_HWDEVICE_TYPE_DRM, e->device_name, NULL, 0);
		if (ret >= 0) ret = shared_vulkan(e);
		if (ret >= 0) ret = av_hwdevice_ctx_create_derived(&e->device, AV_HWDEVICE_TYPE_CUDA, e->vulkan, 0);
		if (ret < 0) return fail(error, room, "opening CUDA on the selected GPU", ret);
	}
	if (e->kind != SOFTWARE && !e->wave) {
		AVHWFramesContext *f;
		frames = av_hwframe_ctx_alloc(e->device);
		if (!frames) return fail(error, room, "no memory for GPU pictures", AVERROR(ENOMEM));
		f = (AVHWFramesContext *)frames->data;
		f->format = e->kind == VAAPI ? AV_PIX_FMT_VAAPI : AV_PIX_FMT_CUDA;
		f->sw_format = e->memory_format;
		f->width = e->s.width;
		f->height = e->s.height;
		f->initial_pool_size = 8;
		ret = av_hwframe_ctx_init(frames);
		if (ret < 0) {
			av_buffer_unref(&frames);
			return fail(error, room, "GPU pictures", ret);
		}
	}
	av_buffer_unref(&e->upload);
	e->upload = frames;
	if (!e->wave && (ret = open_codec(e, frames, error, room)) < 0) return ret;
	e->input = av_frame_alloc();
	if (!e->input) return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
	e->input->format = e->memory_format;
	e->input->width = e->s.width;
	e->input->height = e->s.height;
	ret = av_frame_get_buffer(e->input, 64);
	return ret < 0 ? fail(error, room, "no memory for a picture", ret) : 0;
}

void *rl_vaapi_open(const char *node, char *error, size_t room)
{
	RL_GPU_SCOPE(rl_gpu_node(node));
	AVBufferRef *device = NULL;
	if (rl_gpu_stopped()) { stopped(error, room); return NULL; }
	start_log();
	log_line[0] = 0;
	int ret = av_hwdevice_ctx_create(&device, AV_HWDEVICE_TYPE_VAAPI, node, NULL, 0);
	if (ret < 0) fail(error, room, "opening VA-API", ret);
	return device;
}

void rl_vaapi_close(void *device)
{
	AVBufferRef *ref = device;
	av_buffer_unref(&ref);
}

struct rl_av *rl_av_open(const struct rl_settings *s, void *vaapi, char *error, size_t room)
{
	RL_GPU_SCOPE(rl_gpu_node(s->device));
	struct rl_av *e = av_mallocz(sizeof(*e));
	enum AVHWDeviceType type = AV_HWDEVICE_TYPE_NONE;
	int ret;

	if (!e) return NULL;
	start_log();
	log_line[0] = 0;
	e->card = current_card;
	e->s = *s;
	e->codec_name = av_strdup(s->codec);
	e->s.codec = e->codec_name;
	e->device_name = s->device ? av_strdup(s->device) : NULL;
	e->preset = s->preset ? av_strdup(s->preset) : NULL;
	e->options = s->options && s->options[0] ? av_strdup(s->options) : NULL;
	if (!e->codec_name || (s->device && !e->device_name) || (s->preset && !e->preset) ||
	    (s->options && s->options[0] && !e->options)) {
		fail(error, room, "copying encoder settings", AVERROR(ENOMEM));
		goto fail;
	}
	if (!strcmp(s->codec, "pyrowave")) {
		if (rl_gpu_stopped()) { stopped(error, room); goto fail; }
		e->kind = VULKAN;
		e->memory_format = s->yuv444 ? (s->ten_bit ? AV_PIX_FMT_YUV444P10 : AV_PIX_FMT_YUV444P) :
					       (s->ten_bit ? AV_PIX_FMT_YUV420P10 : AV_PIX_FMT_YUV420P);
		ret = av_hwdevice_ctx_create(&e->drm, AV_HWDEVICE_TYPE_DRM, e->device_name, NULL, 0);
		if (ret >= 0) ret = shared_vulkan(e);
		if (ret < 0) {
			fail(error, room, "opening Vulkan for PyroWave", ret);
			goto fail;
		}
		e->try_worker = rl_priority_worker() && !rl_priority_high(e->vulkan);
		e->wave = rl_wave_open(e->vulkan, s, error, room);
		if (e->wave) return e;
		goto fail;
	}
	e->packet = av_packet_alloc();
	e->codec = avcodec_find_encoder_by_name(s->codec);
	if (!e->codec) {
		snprintf(error, room, "this FFmpeg has no encoder %s", s->codec);
		goto fail;
	}
	if (strstr(s->codec, "_vaapi")) { e->kind = VAAPI; type = AV_HWDEVICE_TYPE_VAAPI; }
	else if (strstr(s->codec, "_nvenc")) { e->kind = NVENC; type = AV_HWDEVICE_TYPE_CUDA; }
	if (e->kind != SOFTWARE && rl_gpu_stopped()) { stopped(error, room); goto fail; }
	e->memory_format = gpu_format(s);
	if (e->kind == SOFTWARE) {
		e->memory_format = s->yuv444 ? (s->ten_bit ? AV_PIX_FMT_YUV444P10 : AV_PIX_FMT_YUV444P) :
					       (s->ten_bit ? AV_PIX_FMT_YUV420P10 : AV_PIX_FMT_YUV420P);
	} else if (s->yuv444 && s->ten_bit && e->kind != NVENC) {
		snprintf(error, room, "this encoder does not take 10-bit 4:4:4 GPU surfaces");
		goto fail;
	}
	if (type == AV_HWDEVICE_TYPE_VAAPI && vaapi) {
		e->device = av_buffer_ref(vaapi);
		ret = e->device ? 0 : AVERROR(ENOMEM);
	} else if (type == AV_HWDEVICE_TYPE_NONE || type == AV_HWDEVICE_TYPE_CUDA) {
		/* CUDA is derived from the exact GPU's Vulkan device at input setup. */
		ret = 0;
	} else {
		ret = av_hwdevice_ctx_create(&e->device, type, e->device_name, NULL, 0);
	}
	if (ret < 0) {
		fail(error, room, "the GPU's encoder is not available", ret);
		goto fail;
	}
	if (e->packet) return e;
	snprintf(error, room, "no memory for the encoder");
fail:
	rl_av_close(e);
	return NULL;
}

static const struct rl_codec_io codec_io = { avcodec_send_frame, avcodec_receive_packet };

int rl_av_supports(struct rl_av *e)
{
	RL_GPU_SCOPE(e->card);
	if (e->kind != VAAPI || !e->device || rl_gpu_stopped()) return -1;
	return rl_vaapi_supports(e->device, &e->s);
}

int rl_av_pipeline(struct rl_av *e)
{
	if (e->kind != NVENC || e->ctx || e->input) return AVERROR(EINVAL);
	e->pipeline.io = &codec_io;
	e->by_dmabuf = 1;
	return 0;
}

int rl_av_wait_inputs(struct rl_av *e)
{
	RL_GPU_SCOPE(e->card);
	if (rl_convert_wait_inputs(e->convert)) return 1;
	rl_gpu_stop();
	return 0;
}

int rl_av_drain(struct rl_av *e, rl_emit emit, void *context, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	if (!e->pipeline.held) return 0;
	int ret = rl_gpu_stopped() ? AVERROR(EIO) :
		rl_pipeline_step(&e->pipeline, e->ctx, NULL, e->packet, emit, context);
	/* EOS is terminal. A subsequent DMA-BUF opens a new session. */
	e->pipeline.held = 0;
	avcodec_free_context(&e->ctx);
	if (ret >= 0) return 0;
	gpu_result(ret);
	return fail(error, room, "draining NVENC", ret);
}

void rl_av_close_codec(struct rl_av *e)
{
	av_frame_free(&e->converted);
	char error[256];
	if (rl_av_drain(e, NULL, NULL, error, sizeof(error)) < 0)
		av_log(NULL, AV_LOG_ERROR, "%s\n", error);
	avcodec_free_context(&e->ctx);
}

/* Keep the original process lifetime unless the host explicitly allows
 * idle release for this node. AMD's launch and teardown order stays intact. */
static atomic_int can_idle[257], sessions[257];
static atomic_long last_session[257];
static long awake_seconds(void)
{
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	return now.tv_sec;
}

void rl_gpu_set_idle(unsigned card, int enable)
{
	atomic_store(&can_idle[card & CARD_MASK], enable);
}
void rl_gpu_session(unsigned card, int open)
{
	unsigned index = card & CARD_MASK;
	if (!open) atomic_store(&last_session[index], awake_seconds());
	atomic_fetch_add(&sessions[index], open ? 1 : -1);
}

struct shared_device {
	dev_t fs, device;
	ino_t ino;
	pthread_mutex_t opening;
	AVBufferRef *vulkan;
	unsigned card, users;
	long last_use;
	int watching, managed, high; /* high: the setting asked for it when this was opened */
};

/* Called under opening. A session still owns this device between encoders.
 * Wait from the most recent of encoder teardown and session end. */
static long take_idle(struct shared_device *slot, long now, AVBufferRef **idle)
{
	unsigned index = slot->card & CARD_MASK;
	if (slot->users || !slot->vulkan || !atomic_load(&can_idle[index]))
		return 0; /* The next last release arms a fresh timer. */
	if (atomic_load(&sessions[index])) return 30;
	long end = atomic_load(&last_session[index]);
	long left = 30 + (slot->last_use > end ? slot->last_use : end) - now;
	if (left > 0) return left;
	*idle = slot->vulkan;
	slot->vulkan = NULL;
	return 0;
}

static void *expire_vulkan(void *data)
{
	struct shared_device *slot = data;
	AVBufferRef *idle = NULL;
	long delay = 30;
	do {
		struct timespec wait = { .tv_sec = delay };
		while (nanosleep(&wait, &wait) && errno == EINTR) {}
		pthread_mutex_lock(&slot->opening);
		delay = take_idle(slot, awake_seconds(), &idle);
		if (!delay) slot->watching = 0;
		pthread_mutex_unlock(&slot->opening);
	} while (delay);
	av_buffer_unref(&idle);
	return NULL;
}

/* Static cache slots alone may start a timer. Never run driver teardown
 * under the slot lock, or on the video thread at an encoder rebuild. */
static void release_vulkan(struct rl_av *e)
{
	struct shared_device *slot = e->shared;
	if (slot) {
		pthread_mutex_lock(&slot->opening);
		if (slot->vulkan && slot->vulkan->buffer == e->vulkan->buffer && !--slot->users &&
		    slot->managed && atomic_load(&can_idle[slot->card & CARD_MASK])) {
			slot->last_use = awake_seconds();
			if (!slot->watching) {
				pthread_t worker;
				if (!pthread_create(&worker, NULL, expire_vulkan, slot)) {
					slot->watching = 1;
					pthread_detach(worker);
				} else {
					/* Keep the device through this rebuild. Retry
					 * the timer on the next last release. */
					av_log(NULL, AV_LOG_WARNING, "Could not start idle GPU timer\n");
				}
			}
		}
		pthread_mutex_unlock(&slot->opening);
		e->shared = NULL;
	}
	av_buffer_unref(&e->vulkan);
}

void rl_av_close(struct rl_av *e)
{
	RL_GPU_SCOPE(e->card);
	rl_worker_close(e->worker);
	rl_av_close_codec(e);
	avfilter_graph_free(&e->graph);
	if (rl_convert_close(e->convert)) {
		rl_surfaces_close(e->surfaces);
		rl_wave_close(e->wave);
	}
	rl_import_close(e->import);
	av_buffer_unref(&e->vulkan_frames);
	release_vulkan(e);
	av_frame_free(&e->input);
	av_packet_free(&e->packet);
	av_buffer_unref(&e->upload);
	av_buffer_unref(&e->drm_frames);
	av_buffer_unref(&e->drm);
	av_buffer_unref(&e->device);
	av_freep(&e->codec_name);
	av_freep(&e->device_name);
	av_freep(&e->preset);
	av_freep(&e->options);
	av_free(e);
}

int rl_av_planes(struct rl_av *e, struct rl_plane planes[3], char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	int ret, i;

	if (e->kind != SOFTWARE && rl_gpu_stopped()) return stopped(error, room);
	if (e->by_dmabuf) return fail(error, room, "the encoder takes GPU buffers", AVERROR(EINVAL));
	if (!e->input && (ret = memory_input(e, error, room)) < 0) return ret;
	if (!e->input) return fail(error, room, "the encoder did not start", AVERROR(EINVAL));
	/* The encoder may still hold the last picture; then this makes a new one. */
	ret = av_frame_make_writable(e->input);
	if (ret < 0) return fail(error, room, "no memory for a picture", ret);
	for (i = 0; i < 3 && e->input->data[i]; i++)
		planes[i] = (struct rl_plane){ e->input->data[i], e->input->linesize[i] };
	return i;
}

/* The source's format as FFmpeg names it, for the few layouts compositors use */
static enum AVPixelFormat source_format(uint32_t fourcc)
{
	switch (fourcc) {
	case DRM_FORMAT_XRGB8888: case DRM_FORMAT_ARGB8888: return AV_PIX_FMT_BGR0;
	case DRM_FORMAT_XBGR8888: case DRM_FORMAT_ABGR8888: return AV_PIX_FMT_RGB0;
	case DRM_FORMAT_XRGB2101010: case DRM_FORMAT_ARGB2101010: return AV_PIX_FMT_X2RGB10;
	case DRM_FORMAT_XBGR2101010: case DRM_FORMAT_ABGR2101010: return AV_PIX_FMT_X2BGR10;
	default: return AV_PIX_FMT_NONE;
	}
}

static int drm_input(struct rl_av *e, const struct rl_dmabuf *image, enum AVPixelFormat format, char *error, size_t room)
{
	AVHWFramesContext *f;
	int ret;

	av_buffer_unref(&e->drm_frames);
	log_line[0] = 0;
	if (!e->drm) {
		ret = av_hwdevice_ctx_create(&e->drm, AV_HWDEVICE_TYPE_DRM, e->device_name, NULL, 0);
		if (ret < 0) return fail(error, room, "opening the GPU", ret);
	}
	e->drm_frames = av_hwframe_ctx_alloc(e->drm);
	if (!e->drm_frames) return fail(error, room, "no memory", AVERROR(ENOMEM));
	f = (AVHWFramesContext *)e->drm_frames->data;
	f->format = AV_PIX_FMT_DRM_PRIME;
	f->sw_format = format;
	f->width = image->width;
	f->height = image->height;
	ret = av_hwframe_ctx_init(e->drm_frames);
	if (ret < 0) return fail(error, room, "GPU buffers", ret);
	return 0;
}

/* One Vulkan device per live render node and wake cycle. */
static int acquire_vulkan(struct shared_device *slot, struct rl_av *e,
                          int (*create)(struct rl_av *))
{
	int ret = 0, high = rl_priority_chosen_high();
	AVBufferRef *previous = NULL;
	if (!slot) return create(e);
	pthread_mutex_lock(&slot->opening);
	if (rl_gpu_failed(e->card)) {
		ret = AVERROR(EIO);
	} else if (slot->vulkan && slot->card == e->card && slot->high == high) {
		e->vulkan = av_buffer_ref(slot->vulkan);
		if (!e->vulkan) ret = AVERROR(ENOMEM);
	} else {
		/* Old encoders still own their references and close them separately. */
		previous = slot->vulkan;
		slot->vulkan = NULL;
		slot->users = 0;
		slot->card = e->card;
		slot->high = high;
		ret = create(e);
		if (ret >= 0) slot->vulkan = av_buffer_ref(e->vulkan);
	}
	if (ret >= 0 && slot->vulkan) {
		e->shared = slot;
		slot->users++;
	}
	pthread_mutex_unlock(&slot->opening);
	av_buffer_unref(&previous);
	return ret;
}

static int create_vulkan(struct rl_av *e)
{
	int ret = av_hwdevice_ctx_create_derived(&e->vulkan, AV_HWDEVICE_TYPE_VULKAN, e->drm, 0);
	if (ret >= 0 && rl_priority_enabled()) {
		int result = rl_priority_try(&e->vulkan);
		if (result) fprintf(stderr, "Rubylight: Vulkan HIGH unavailable (%d), keeping normal GPU priority.\n", result);
	}
	return ret;
}

static int shared_vulkan(struct rl_av *e)
{
	if (e->vulkan) return 0;
	static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
	/* A different card can acquire the same renderD number after hotplug.
	 * Key the cache by the open DRM node, including its inode. */
	static struct shared_device known[8];
	static int used;
	const AVDRMDeviceContext *drm = ((AVHWDeviceContext *)e->drm->data)->hwctx;
	struct stat node;
	int ret = 0, i;
	if (fstat(drm->fd, &node) < 0) return AVERROR(errno);

	pthread_mutex_lock(&lock);
	for (i = 0; i < used; i++) {
		if (known[i].fs == node.st_dev && known[i].device == node.st_rdev && known[i].ino == node.st_ino)
			break;
	}
	/* Reserve the slot before opening. Only another caller on this
	 * device should wait if the driver stalls during initialization. */
	if (i == used && i < 8) {
		ret = pthread_mutex_init(&known[i].opening, NULL);
		if (ret) {
			pthread_mutex_unlock(&lock);
			return AVERROR(ret);
		}
		known[i].managed = 1;
		known[i].fs = node.st_dev;
		known[i].device = node.st_rdev;
		known[i].ino = node.st_ino;
		used++;
	}
	pthread_mutex_unlock(&lock);
	return acquire_vulkan(i < 8 ? &known[i] : NULL, e, create_vulkan);
}

/* Mesa takes 0.8 s to translate the conversion for an Intel GPU. Its cache on disk has it for the first picture. */
static int translate(AVBufferRef *vulkan, int hdr, char *error, size_t room)
{
	const struct rl_settings s = { .width = 64, .height = 64, .ten_bit = hdr,
		.matrix = hdr ? AVCOL_SPC_BT2020_NCL : AVCOL_SPC_BT709, .transfer = hdr ? AVCOL_TRC_SMPTE2084 : AVCOL_TRC_BT709 };
	struct rl_convert *c = rl_convert_open(vulkan, &s, gpu_format(&s), RL_BUFFER, 0, error, room);
	if (!c) return -1;
	rl_convert_close(c);
	return 0;
}

/* `hdr`: the stream whose conversion is made ready too, or -1 */
static int prepare(const char *device, int require_high, int hdr, char *error, size_t room)
{
	RL_GPU_SCOPE(rl_gpu_node(device));
	if (rl_gpu_stopped()) return stopped(error, room);
	struct rl_av e = { .card = current_card, .device_name = (char *)device };
	int ret;

	start_log();
	log_line[0] = 0;
	ret = av_hwdevice_ctx_create(&e.drm, AV_HWDEVICE_TYPE_DRM, device, NULL, 0);
	if (ret >= 0) ret = shared_vulkan(&e);
	if (ret >= 0 && require_high && !rl_priority_high(e.vulkan)) ret = AVERROR(EACCES);
	int ready = ret < 0 || hdr < 0 ? 0 : translate(e.vulkan, hdr, error, room);
	release_vulkan(&e);
	av_buffer_unref(&e.drm);
	return ret < 0 ? fail(error, room, "opening the GPU with Vulkan", ret) : ready;
}

int rl_av_prepare(const char *device, char *error, size_t room)
{
	return prepare(device, 0, -1, error, room);
}

int rl_av_prepare_conversion(const char *device, int hdr, char *error, size_t room)
{
	return prepare(device, 0, !!hdr, error, room);
}

int rl_prepare_high(const char *node)
{
	char reason[256];
	return prepare(node, 1, -1, reason, sizeof(reason));
}

static enum AVPixelFormat wave_format(const struct rl_settings *s)
{
	return s->yuv444 ? (s->ten_bit ? AV_PIX_FMT_YUV444P16 : AV_PIX_FMT_YUV444P) :
			   (s->ten_bit ? AV_PIX_FMT_YUV420P16 : AV_PIX_FMT_YUV420P);
}

/* The secure worker has no user shader cache. Compile and run the actual
 * converter and wavelet transform before the host starts waiting for replies.
 * No captured buffer is borrowed while the host encodes locally. */
int rl_worker_prime(struct rl_av *e)
{
	RL_GPU_SCOPE(e->card);
	char error[256];
	static const uint8_t black[64 * 64 * 4];
	AVFrame *rgb = av_frame_alloc(), *planes = av_frame_alloc();
	AVBufferRef *frames = av_hwframe_ctx_alloc(e->vulkan);
	int ok = 0;
	if (!rgb || !planes || !frames) goto done;
	AVHWFramesContext *pool = (AVHWFramesContext *)frames->data;
	pool->format = AV_PIX_FMT_VULKAN;
	pool->sw_format = AV_PIX_FMT_BGR0;
	pool->width = pool->height = 64;
	if (av_hwframe_ctx_init(frames) < 0 || av_hwframe_get_buffer(frames, rgb, 0) < 0 ||
	    av_hwframe_transfer_data(rgb, &(AVFrame){
		.format = AV_PIX_FMT_BGR0, .width = 64, .height = 64,
		.data = { (uint8_t *)black }, .linesize = { 64 * 4 } }, 0) < 0) goto done;
	e->convert = rl_convert_open(e->vulkan, &e->s, wave_format(&e->s), RL_PLANAR, 0, error, sizeof(error));
	/* A desktop can change size or switch to PQ after the worker is ready.
	 * Build every variant outside the reply deadline, then exercise both sizes. */
	ok = e->convert && rl_convert_prime(e->convert) >= 0;
	for (int i = 0; ok && i < 2; i++) {
		const struct rl_view view = { .active = { 0, 0, i ? 32 : 0, i ? 32 : 0 } };
		av_frame_unref(planes);
		ok = rl_convert_run(e->convert, rgb, planes, &view, e->wave, 240000, error, sizeof(error)) >= 0;
	}
done:
	av_frame_free(&planes);
	av_frame_free(&rgb);
	av_buffer_unref(&frames);
	return ok;
}

/* Run the worker's real startup without the optional wavelet SDK. */
int rl_test_worker_prime(int hdr)
{
	struct rl_av e = { .card = current_card, .s = { .width = 96, .height = 96, .ten_bit = hdr,
		.matrix = hdr ? AVCOL_SPC_BT2020_NCL : AVCOL_SPC_BT709, .transfer = hdr ? AVCOL_TRC_SMPTE2084 : AVCOL_TRC_BT709 } };
	if (av_hwdevice_ctx_create(&e.vulkan, AV_HWDEVICE_TYPE_VULKAN, NULL, NULL, 0) < 0) return 1;
	int ready = rl_worker_prime(&e) && rl_convert_prime(e.convert) == 0;
	int closed = rl_convert_close(e.convert);
	av_buffer_unref(&e.vulkan);
	return ready && closed ? 0 : -1;
}

/* The way through Vulkan: the source is mapped into it and a shader of ours writes the planes. */
static int make_convert(struct rl_av *e, const struct rl_dmabuf *image, char *error, size_t room)
{
	enum AVPixelFormat format = source_format(image->fourcc);
	int ret;

	if (format == AV_PIX_FMT_NONE) return fail(error, room, "the GPU buffer's format is unknown", AVERROR(EINVAL));
	ret = drm_input(e, image, format, error, room);
	if (ret < 0) return ret;
	if (!e->vulkan) {
		ret = shared_vulkan(e);
		if (ret < 0) return fail(error, room, "opening the GPU with Vulkan", ret);
	}
	ret = av_hwframe_ctx_create_derived(&e->vulkan_frames, AV_PIX_FMT_VULKAN, e->vulkan, e->drm_frames, AV_HWFRAME_MAP_READ);
	if (ret >= 0) e->import = rl_import_open(e->vulkan_frames, &ret);
	if (ret < 0) return fail(error, room, "GPU buffers in Vulkan", ret);
	/* It keeps no size of the source: only the target's, which stays. */
	if (!e->convert) {
		enum AVPixelFormat output = gpu_format(&e->s);
		enum rl_target target = RL_BUFFER;
		if (e->warp) target = RL_WARP;
		else if (e->wave) {
			target = RL_PLANAR;
			output = wave_format(&e->s);
		}
		e->convert = rl_convert_open(e->vulkan, &e->s, output, target, image->view.packing, error, room);
		if (!e->convert) return AVERROR_EXTERNAL;
	}
	if (!e->surfaces && (e->kind == NVENC || e->kind == VAAPI)) {
		e->surfaces = rl_surfaces_open(e->vulkan, e->kind == VAAPI ? e->device : NULL, e->drm,
					       &e->s, gpu_format(&e->s), error, room);
		if (!e->surfaces) return AVERROR_EXTERNAL;
	}
	return 0;
}
static int through_vulkan(struct rl_av *e, AVFrame *source, AVFrame *converted, const struct rl_view *view,
			  char *error, size_t room)
{
	AVFrame *mapped = av_frame_alloc();
	int ret = AVERROR(ENOMEM);

	if (mapped && (mapped->hw_frames_ctx = av_buffer_ref(e->vulkan_frames))) {
		mapped->format = AV_PIX_FMT_VULKAN;
		/* Keep dedicated allocations on adapters that require them. */
		ret = e->import ?
			rl_import_run(e->import, source, mapped) : av_hwframe_map(mapped, source, AV_HWFRAME_MAP_READ);
	}
	if (ret < 0) {
		/* The producer's fence and DMA-BUF descriptors can fail independently of
		 * our device. Only classify the encoder's work after a successful import. */
		av_frame_free(&mapped);
		return fail(error, room, "reading the GPU buffer", ret);
	}
	if (e->warp) {
		ret = rl_convert_warp(e->convert, mapped, e->warp, error, room);
	} else if (e->surfaces) {
		struct rl_linear to;
		ret = rl_surfaces_next(e->surfaces, &to, error, room);
		if (ret >= 0) ret = rl_convert_to_buffer(e->convert, mapped, &to, view, error, room);
		if (ret >= 0) ret = rl_surfaces_frame(e->surfaces, converted, error, room);
	} else {
		ret = rl_convert_run(e->convert, mapped, converted, view, e->wave, e->budget, error, room);
	}
	gpu_result(ret);
	av_frame_free(&mapped);
	return ret;
}

static int make_graph(struct rl_av *e, const struct rl_dmabuf *image, char *error, size_t room)
{
	const struct rl_settings *s = &e->s;
	enum AVPixelFormat format = source_format(image->fourcc);
	AVBufferSrcParameters *parameters = NULL;
	AVFilterInOut *in = NULL, *out = NULL;
	char text[512];
	int ret;

	if (format == AV_PIX_FMT_NONE) return fail(error, room, "the GPU buffer's format is unknown", AVERROR(EINVAL));
	ret = drm_input(e, image, format, error, room);
	if (ret < 0) return ret;

	e->graph = avfilter_graph_alloc();
	parameters = av_buffersrc_parameters_alloc();
	in = avfilter_inout_alloc();
	out = avfilter_inout_alloc();
	ret = AVERROR(ENOMEM);
	if (!e->graph || !parameters || !in || !out) goto done;
	e->source = avfilter_graph_alloc_filter(e->graph, avfilter_get_by_name("buffer"), "in");
	if (!e->source) goto done;
	parameters->format = AV_PIX_FMT_DRM_PRIME;
	parameters->width = image->width;
	parameters->height = image->height;
	parameters->time_base = (AVRational){ s->fps_den, s->fps_num };
	parameters->hw_frames_ctx = e->drm_frames;
	ret = av_buffersrc_parameters_set(e->source, parameters);
	if (ret < 0 || (ret = avfilter_init_str(e->source, NULL)) < 0) goto done;
	ret = avfilter_graph_create_filter(&e->sink, avfilter_get_by_name("buffersink"), "out", NULL, NULL, e->graph);
	if (ret < 0) goto done;
	/* Keep the same aspect ratio and bars as the CPU and compute converters. */
	const uint32_t *rect = image->view.active;
	int width = rect[2] ? (int)rect[2] : s->width, height = rect[3] ? (int)rect[3] : s->height;
	char pad[128] = "";
	if (width != s->width || height != s->height) {
		const int w = ((uint64_t)image->width * s->width + width / 2) / width;
		const int h = ((uint64_t)image->height * s->height + height / 2) / height;
		snprintf(pad, sizeof(pad), "pad_vaapi=w=%d:h=%d:x=%u:y=%u,", w, h,
			 (w - image->width) / 2, (h - image->height) / 2);
	}
	snprintf(text, sizeof(text),
		 "hwmap=mode=read,%sscale_vaapi=w=%d:h=%d:format=%s:mode=fast:out_color_matrix=%s:out_range=%s",
		 pad, s->width, s->height, av_get_pix_fmt_name(gpu_format(s)),
		 s->matrix == AVCOL_SPC_BT2020_NCL ? "bt2020nc" : s->matrix == AVCOL_SPC_BT709 ? "bt709" : "smpte170m",
		 s->full_range ? "full" : "limited");
	out->name = av_strdup("in");
	out->filter_ctx = e->source;
	in->name = av_strdup("out");
	in->filter_ctx = e->sink;
	ret = avfilter_graph_parse_ptr(e->graph, text, &in, &out, NULL);
	/* VASurfaceID belongs to a display. Use the same one as the encoder and
	 * Vulkan outputs, even if a format change rebuilds this filter graph. */
	if (ret >= 0) {
		AVFilterContext *map = e->source->outputs[0]->dst;
		map->hw_device_ctx = av_buffer_ref(e->device);
		if (!map->hw_device_ctx) ret = AVERROR(ENOMEM);
	}
	if (ret >= 0) ret = avfilter_graph_config(e->graph, NULL);
done:
	avfilter_inout_free(&in);
	avfilter_inout_free(&out);
	av_free(parameters);
	if (ret < 0) {
		avfilter_graph_free(&e->graph);
		return fail(error, room, "converting on the GPU", ret);
	}
	return 0;
}

static void no_free(void *opaque, uint8_t *data) { (void)opaque; av_free(data); }

static int from_dmabuf(struct rl_av *e, const struct rl_dmabuf *image, AVFrame *converted, char *error, size_t room)
{
	AVDRMFrameDescriptor *drm;
	AVFrame *frame;
	int ret, i;

	/* A compositor can share an implicit modifier with VA-API, but Vulkan requires
	 * the exact layout. Never guess linear storage for a tiled buffer. */
	const int explicit_layout = image->modifier != DRM_FORMAT_MOD_INVALID;
	const int vulkan = e->kind == NVENC || e->kind == VULKAN || (e->kind == VAAPI && explicit_layout);
	const struct rl_view *view = &image->view;
	rl_out_of_memory = 0;
	if (vulkan && !explicit_layout)
		return fail(error, room, "Vulkan needs the compositor's buffer layout", AVERROR(ENOSYS));
	if (!vulkan && (view->packing || view->cursor.rgba || view->menu.rgba ||
	    view->source_pq != (e->s.transfer == AVCOL_TRC_SMPTE2084) ||
	    e->s.transfer == AVCOL_TRC_BT2020_10 || e->s.transfer == AVCOL_TRC_ARIB_STD_B67))
		return fail(error, room, "this conversion needs an explicit buffer layout", AVERROR(ENOSYS));

	/* A compositor can change between implicit and explicit modifiers without
	 * changing size or format. Only reuse the input context it was made for. */
	if ((vulkan ? !e->vulkan_frames : !e->graph) || e->in_width != image->width ||
	    e->in_height != image->height || e->in_fourcc != image->fourcc) {
		e->in_width = 0;
		avfilter_graph_free(&e->graph);
		rl_import_close(e->import);
		e->import = NULL;
		av_buffer_unref(&e->vulkan_frames);
		ret = vulkan ? make_convert(e, image, error, room) : make_graph(e, image, error, room);
		if (ret < 0) return ret;
		e->in_width = image->width;
		e->in_height = image->height;
		e->in_fourcc = image->fourcc;
	}
	frame = av_frame_alloc();
	drm = av_mallocz(sizeof(*drm));
	if (!frame || !drm) {
		av_frame_free(&frame);
		av_free(drm);
		return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
	}
	/* One object per plane; the same buffer twice is allowed. The descriptors stay the
	 * caller's until the corresponding packet is returned. */
	drm->nb_objects = image->planes;
	drm->nb_layers = 1;
	drm->layers[0].format = image->fourcc;
	drm->layers[0].nb_planes = image->planes;
	for (i = 0; i < image->planes; i++) {
		off_t size = lseek(image->fds[i], 0, SEEK_END);
		drm->objects[i].fd = image->fds[i];
		drm->objects[i].size = size > 0 ? (size_t)size : 0;
		drm->objects[i].format_modifier = image->modifier;
		drm->layers[0].planes[i] = (AVDRMPlaneDescriptor){ i, image->offsets[i], image->strides[i] };
	}
	frame->format = AV_PIX_FMT_DRM_PRIME;
	frame->width = image->width;
	frame->height = image->height;
	frame->data[0] = (uint8_t *)drm;
	frame->buf[0] = av_buffer_create((uint8_t *)drm, sizeof(*drm), no_free, NULL, 0);
	if (!frame->buf[0]) av_free(drm);
	frame->hw_frames_ctx = av_buffer_ref(e->drm_frames);
	if (!frame->buf[0] || !frame->hw_frames_ctx) {
		av_frame_free(&frame);
		return fail(error, room, "no memory for a GPU frame", AVERROR(ENOMEM));
	}
	frame->color_range = AVCOL_RANGE_JPEG;
	frame->colorspace = AVCOL_SPC_RGB;
	frame->color_primaries = e->s.primaries;
	frame->color_trc = e->s.transfer;
	log_line[0] = 0;
	if (vulkan) {
		ret = through_vulkan(e, frame, converted, &image->view, error, room);
		av_frame_free(&frame);
		return ret;
	}
	ret = av_buffersrc_add_frame(e->source, frame);
	av_frame_free(&frame);
	if (ret >= 0) ret = av_buffersink_get_frame(e->sink, converted);
	return ret < 0 ? fail(error, room, "converting on the GPU", ret) : 0;
}

/* What became of reading a buffer. A late picture, or a moment without memory or descriptors, says
 * nothing about whether this GPU can. Memory still short after 15 encoders, some two seconds, does:
 * the pictures then go through ours. */
static int imported(int ret)
{
	static atomic_int short_of_memory;

	if (rl_gpu_stopped()) return AVERROR(EIO);
	if (ret >= 0) {
		atomic_store(&short_of_memory, 0);
		return ret;
	}
	if (ret == AVERROR(EBUSY) || ret == AVERROR(ETIMEDOUT) || ret == AVERROR(EMFILE) || ret == AVERROR(ENFILE)) return ret;
	if (!rl_out_of_memory && ret != AVERROR(ENOMEM)) return RL_REFUSED;
	if (atomic_fetch_add(&short_of_memory, 1) < 14) return AVERROR(ENOMEM);
	atomic_store(&short_of_memory, 0);
	return RL_REFUSED;
}

/* Exercise exactly the import, shader, VA mapping and completion wait of
 * the first stream picture, without starting a second VCN encode session. */
int rl_av_check_import(struct rl_av *e, const struct rl_dmabuf *image, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	if (rl_gpu_stopped()) return stopped(error, room);
	if (e->kind != VAAPI || e->ctx || e->input) return fail(error, room, "expected a new VA-API device", AVERROR(EINVAL));
	AVFrame *frame = av_frame_alloc();
	if (!frame) return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
	int ret = imported(from_dmabuf(e, image, frame, error, room));
	av_frame_free(&frame);
	return ret;
}

/* No render node: a bad layout must fail before any driver work, exactly
 * as a normal encode would, and without even allocating a codec context. */
int rl_test_check_import(void)
{
	struct rl_av e = { .kind = VAAPI };
	struct rl_dmabuf source = { .width = 960, .height = 540 };
	char error[128];
	if (rl_av_check_import(&e, &source, error, sizeof(error)) != RL_REFUSED ||
	    !strstr(error, "format is unknown") || e.ctx) return 0;
	source.fourcc = DRM_FORMAT_XRGB8888;
	source.modifier = DRM_FORMAT_MOD_INVALID;
	source.view.packing = 1;
	return rl_av_check_import(&e, &source, error, sizeof(error)) == RL_REFUSED &&
	       strstr(error, "needs an explicit buffer layout") && !e.ctx;
}

struct rl_av *rl_warp_open(const char *node)
{
	struct rl_av *e = av_mallocz(sizeof(*e));
	if (!e) return NULL;
	e->kind = VULKAN;
	e->card = rl_gpu_node(node);
	e->device_name = av_strdup(node);
	if (!e->device_name) { av_free(e); return NULL; }
	return e;
}

int rl_warp_run(struct rl_av *e, const struct rl_dmabuf *image, const struct rl_warp *pass, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	if (rl_gpu_stopped()) return stopped(error, room);
	e->warp = pass;
	int ret = from_dmabuf(e, image, NULL, error, room);
	e->warp = NULL;
	return ret;
}

int rl_av_wave(struct rl_av *e, const struct rl_dmabuf *image, size_t budget, size_t boundary,
	       size_t *bytes, size_t *count, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	int ret;
	if (rl_gpu_stopped()) return stopped(error, room);
	if (!e->wave || !boundary || budget < 16) return fail(error, room, "invalid PyroWave request", AVERROR(EINVAL));
	/* Only launch for a DMA-BUF stream, after delivering its first picture. */
	if (image && e->by_dmabuf && e->try_worker) {
		e->try_worker = 0;
		e->worker = rl_worker_start(&e->s, e->device_name);
	}
	if (e->worker && rl_worker_frame(&e->worker, image, 1, budget, boundary, bytes, count)) {
		return 0;
	}
	if (image) {
		AVFrame *converted = av_frame_alloc();
		if (!converted) return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
		e->by_dmabuf = 1;
		e->budget = budget;
		ret = imported(from_dmabuf(e, image, converted, error, room));
		av_frame_free(&converted);
		if (ret < 0) return ret;
	} else {
		if (!e->input) return fail(error, room, "no picture was given", AVERROR(EINVAL));
		ret = rl_wave_upload(e->wave, e->input, budget, error, room);
		if (ret < 0) return ret;
	}
	return rl_wave_size(e->wave, boundary, bytes, count, error, room);
}

int rl_av_packetize(struct rl_av *e, size_t boundary, size_t *count, void *packets, void *bytes, size_t size,
		    char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	if (rl_gpu_stopped()) return stopped(error, room);
	if (rl_worker_copy(e->worker, count, packets, bytes, size)) return 0;
	return rl_wave_packetize(e->wave, boundary, count, packets, bytes, size, error, room);
}

void rl_av_hdr(struct rl_av *e, const struct rl_hdr *metadata)
{
	if (!e->s.hdr) return;
	av_frame_free(&e->converted);
	e->s.metadata = *metadata;
	e->input_hdr = 0;
}

static int add_hdr(const struct rl_settings *s, AVFrame *frame)
{
	AVMasteringDisplayMetadata *m;
	AVContentLightMetadata *l;

	if (!s->hdr) return 0;
	av_frame_remove_side_data(frame, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
	av_frame_remove_side_data(frame, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
	m = av_mastering_display_metadata_create_side_data(frame);
	l = av_content_light_metadata_create_side_data(frame);
	if (!m || !l) return AVERROR(ENOMEM);
	for (int i = 0; i < 3; i++)
		for (int j = 0; j < 2; j++)
			m->display_primaries[i][j] = av_make_q(s->metadata.display_primaries[i][j], 50000);
	for (int j = 0; j < 2; j++) m->white_point[j] = av_make_q(s->metadata.white_point[j], 50000);
	m->max_luminance = av_make_q(s->metadata.max_luminance, 10000);
	m->min_luminance = av_make_q(s->metadata.min_luminance, 10000);
	m->has_primaries = m->has_luminance = 1;
	l->MaxCLL = s->metadata.max_cll;
	l->MaxFALL = s->metadata.max_fall;
	return 0;
}

/* Only repeat after synchronous output, once the codec has returned
 * every input reference. Mapped VA frames have one more permanent owner
 * in the conversion pool. A pending NVENC input keeps its own lease. */
int rl_av_can_repeat(const struct rl_av *e)
{
	if (!e->ctx || e->pipeline.io || e->wave) return 0;
	if (e->kind == SOFTWARE) return e->input && av_frame_is_writable(e->input);
	if (!e->converted || !e->converted->buf[0]) return 0;
	int owners = 1 + (e->surfaces && e->kind == VAAPI);
	return av_buffer_get_ref_count(e->converted->buf[0]) == owners;
}

int rl_av_encode(struct rl_av *e, const struct rl_dmabuf *image, int64_t number, int keyframe, int repeat,
		 rl_emit emit, void *context, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	if (e->kind != SOFTWARE && rl_gpu_stopped()) return stopped(error, room);
	if (e->wave) return fail(error, room, "PyroWave requires a frame budget", AVERROR(EINVAL));
	if (repeat && !rl_av_can_repeat(e)) return fail(error, room, "the encoder still holds the picture", AVERROR(EBUSY));
	if (!repeat) av_frame_free(&e->converted);
	if (!image && !e->input && !repeat) return fail(error, room, "no picture was given", AVERROR(EINVAL));
	if (image && e->input) return fail(error, room, "the encoder takes pictures from memory", AVERROR(EINVAL));

	/* avcodec_send_frame takes its own reference. Only GPU transfers need a
	 * separate destination. planes() makes the input writable before reuse. */
	AVFrame *frame = repeat ? (e->converted ? e->converted : e->input) :
		image || e->upload ? av_frame_alloc() : e->input;
	e->converted = NULL;
	int ret = 0;

	if (!frame) return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
	if (image && !repeat) {
		e->by_dmabuf = 1;
		ret = imported(from_dmabuf(e, image, frame, error, room));
		if (ret >= 0 && !e->ctx) ret = open_codec(e, frame->hw_frames_ctx, error, room);
		if (ret < 0) goto done;
	} else if (!repeat) {
		/* A failed bitrate change left the input planes but closed the codec. */
		if (!e->ctx && (ret = open_codec(e, e->upload, error, room)) < 0) goto done;
		if (e->upload) {
			ret = av_hwframe_get_buffer(e->upload, frame, 0);
			if (ret >= 0) ret = av_hwframe_transfer_data(frame, e->input, 0);
			if (ret < 0) {
				fail(error, room, "handing over the picture", ret);
				goto done;
			}
		}
	}
	frame->pts = number;
	frame->pict_type = keyframe ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
	if (keyframe) {
#ifdef AV_FRAME_FLAG_KEY
		frame->flags |= AV_FRAME_FLAG_KEY;
#endif
	} else {
#ifdef AV_FRAME_FLAG_KEY
		frame->flags &= ~AV_FRAME_FLAG_KEY;
#endif
	}
	frame->color_primaries = e->s.primaries;
	frame->color_trc = e->s.transfer;
	frame->colorspace = e->s.matrix;
	frame->color_range = e->s.full_range ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
	if (e->s.hdr && (frame != e->input || !e->input_hdr)) {
		ret = add_hdr(&e->s, frame);
		if (ret >= 0 && frame == e->input) e->input_hdr = 1;
	}
	log_line[0] = 0;
	if (e->kind != SOFTWARE && rl_gpu_stopped()) ret = stopped(error, room);
	if (ret >= 0 && e->pipeline.io) {
		ret = rl_pipeline_step(&e->pipeline, e->ctx, frame, e->packet, emit, context);
		if (ret < 0) {
			gpu_result(ret);
			fail(error, room, "NVENC two-picture pipeline", ret);
			e->pipeline.held = 0;
			avcodec_free_context(&e->ctx);
		}
		goto done;
	}
	if (ret >= 0) ret = avcodec_send_frame(e->ctx, frame);
	if (ret < 0) {
		if (e->kind != SOFTWARE) gpu_result(ret);
		fail(error, room, "encoding", ret);
		goto done;
	}
	/* One picture in, one out: an encoder that says "again" waits for the next picture. */
	ret = avcodec_receive_packet(e->ctx, e->packet);
	if (ret == AVERROR(EAGAIN)) {
		fail(error, room, "the encoder holds pictures back", ret);
		goto done;
	}
	if (ret < 0) {
		if (e->kind != SOFTWARE) gpu_result(ret);
		fail(error, room, "encoding", ret);
		goto done;
	}
	ret = !!(e->packet->flags & AV_PKT_FLAG_KEY);
	emit(context, &(struct rl_piece){ e->packet->data, e->packet->size, 1, ret });
	av_packet_unref(e->packet);
done:
	if (frame != e->input) {
		if (ret >= 0 && !e->pipeline.io) e->converted = frame;
		else av_frame_free(&frame);
	}
	return ret;
}

/* The packages' FFmpeg says so of an open encoder (rust/tools/build_codecs_linux.sh). A
 * distribution's has no such option: there a new bitrate starts VA-API over. */
int rl_av_live_bitrate(const struct rl_av *e)
{
	int64_t live = 0;
	return e->kind == VAAPI && e->ctx &&
	       av_opt_get_int(e->ctx->priv_data, "rubylight_live_rate", 0, &live) >= 0 && live;
}

int rl_av_bitrate(struct rl_av *e, int32_t kbps, int32_t vbv_kbits, char *error, size_t room)
{
	RL_GPU_SCOPE(e->card);
	AVBufferRef *frames;
	int ret;

	if (e->kind != SOFTWARE && rl_gpu_stopped()) return stopped(error, room);
	if (e->pipeline.held) return fail(error, room, "drain NVENC before changing rate", AVERROR(EBUSY));
	av_frame_free(&e->converted);
	e->s.bitrate_kbps = kbps;
	e->s.vbv_kbits = vbv_kbits;
	if (!e->ctx) return 0;
	if (e->kind == NVENC) {
		/* It compares these before each picture. */
		e->ctx->bit_rate = e->ctx->rc_max_rate = (int64_t)kbps * 1000;
		e->ctx->rc_buffer_size = vbv_kbits * 1000;
		/* libavcodec starts NVENC over with a keyframe for any change. */
		return 1;
	}
	if (rl_av_live_bitrate(e)) {
		/* The next picture takes these to the driver and stays a predicted one. Mesa reads
		 * a new buffer only together with a new bitrate, and the host changes both.
		 *
		 * The stream's header stays as well. Above the bitrate the encoder opened with, its
		 * level, and in H.264 its HRD, name less than arrives, as x264's level does then.
		 * Decoders take that: the vaapi_climbs_above_the_first_bitrate_of_* tests go from 10
		 * to 80 Mbit/s and decode on the CPU and the GPU. So a raise costs no keyframe either. */
		e->ctx->bit_rate = e->ctx->rc_max_rate = e->ctx->rc_min_rate = (int64_t)kbps * 1000;
		e->ctx->rc_buffer_size = vbv_kbits * 1000;
		return 0;
	}
	frames = e->ctx->hw_frames_ctx ? av_buffer_ref(e->ctx->hw_frames_ctx) : NULL;
	rl_av_close_codec(e);
	ret = open_codec(e, frames, error, room);
	av_buffer_unref(&frames);
	if (ret < 0) avcodec_free_context(&e->ctx);
	return ret < 0 ? ret : 1;
}

/* Converts into memory that the CPU can read, as rl_convert_once does. */
static int convert_to_host(struct rl_convert *convert, AVBufferRef *device, const struct rl_settings *s, AVFrame *rgb,
			   const struct rl_view *view, uint8_t *out, size_t length, int times, char *error, size_t room)
{
	AVVulkanDeviceContext *vk = ((AVHWDeviceContext *)device->data)->hwctx;
	PFN_vkGetDeviceProcAddr get = (PFN_vkGetDeviceProcAddr)vk->get_proc_addr(vk->inst, "vkGetDeviceProcAddr");
#define VK(name) ((PFN_vk##name)get(vk->act_dev, "vk" #name))
	const int bytes = s->ten_bit ? 2 : 1, wide = s->width * bytes;
	struct rl_linear to = { .pitch = ((uint32_t)wide + 255) & ~255u, .host = 1 };
	const int rows = s->yuv444 ? s->height * 3 : s->height + (s->height + 1) / 2;
	const VkSemaphoreTypeCreateInfo timeline = {
		.sType = VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, .semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE };
	VkMemoryRequirements needs;
	VkDeviceMemory memory = VK_NULL_HANDLE;
	void *mapped;
	int ret = AVERROR_EXTERNAL;

	if (vk_result(VK(CreateSemaphore)(vk->act_dev, &(VkSemaphoreCreateInfo){
		.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, .pNext = &timeline }, NULL, &to.done)) != VK_SUCCESS ||
	    vk_result(VK(CreateBuffer)(vk->act_dev, &(VkBufferCreateInfo){
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = (VkDeviceSize)to.pitch * rows,
		.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT }, NULL, &to.buffer)) != VK_SUCCESS) goto done;
	VK(GetBufferMemoryRequirements)(vk->act_dev, to.buffer, &needs);
	/* The first kind that can be mapped. A lost device cannot try another type. */
	for (uint32_t kind = 0; kind < 32 && !rl_gpu_stopped(); kind++) {
		if (!(needs.memoryTypeBits >> kind & 1)) continue;
		VkDeviceMemory candidate;
		if (vk_result(VK(AllocateMemory)(vk->act_dev, &(VkMemoryAllocateInfo){
			.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = needs.size, .memoryTypeIndex = kind },
			NULL, &candidate)) != VK_SUCCESS) continue;
		if (vk_result(VK(MapMemory)(vk->act_dev, candidate, 0, VK_WHOLE_SIZE, 0, &mapped)) == VK_SUCCESS) {
			memory = candidate;
			break;
		}
		VK(FreeMemory)(vk->act_dev, candidate, NULL);
	}
	if (!memory || rl_gpu_stopped() || vk_result(VK(BindBufferMemory)(vk->act_dev, to.buffer, memory, 0)) != VK_SUCCESS) goto done;
	for (int i = 0; i < times; i++) {
		to.value++;
		if ((ret = rl_convert_to_buffer(convert, rgb, &to, view, error, room)) < 0) goto done;
	}
	ret = vk_result(VK(WaitSemaphores)(vk->act_dev, &(VkSemaphoreWaitInfo){
		.sType = VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO, .semaphoreCount = 1, .pSemaphores = &to.done, .pValues = &to.value },
		10000000000ull)) == VK_SUCCESS && (size_t)rows * wide <= length ? 0 : AVERROR_EXTERNAL;
	for (int y = 0; y < rows && ret >= 0; y++) memcpy(out + (size_t)y * wide, (uint8_t *)mapped + (size_t)y * to.pitch, wide);
done:
	/* A picture may still be on its way after an error. */
	if (vk_result(VK(DeviceWaitIdle)(vk->act_dev)) != VK_SUCCESS) ret = AVERROR_EXTERNAL;
	if (to.buffer) VK(DestroyBuffer)(vk->act_dev, to.buffer, NULL);
	if (memory) VK(FreeMemory)(vk->act_dev, memory, NULL);
	if (to.done) VK(DestroySemaphore)(vk->act_dev, to.done, NULL);
#undef VK
	return ret;
}

/* For tests: converts one BGR0 picture on the first Vulkan device, which may run on the CPU.
 * `slices`: 2 for a buffer, 3 for PyroWave planes. `out` gets the planes one after the other without gaps. */
int rl_convert_once(const struct rl_settings *s, const uint8_t *bgr0, int width, int height, const struct rl_view *view,
		    uint8_t *out, size_t length, int times, char *error, size_t room)
{
	RL_GPU_SCOPE(rl_gpu_node(s->device));
	if (rl_gpu_stopped()) return stopped(error, room);
	AVBufferRef *device = NULL, *frames = NULL;
	AVFrame *memory = av_frame_alloc(), *rgb = av_frame_alloc(), *planes = av_frame_alloc(), *back = av_frame_alloc();
	struct rl_convert *convert = NULL;
	AVHWFramesContext *f;
	int ret;

	start_log();
	log_line[0] = 0;
	ret = av_hwdevice_ctx_create(&device, AV_HWDEVICE_TYPE_VULKAN, NULL, NULL, 0);
	if (ret < 0) {
		gpu_result(ret);
		if (!rl_gpu_stopped()) ret = 1;
		goto done;
	}
	enum rl_target target = s->slices == 3 ? RL_PLANAR : s->slices == 2 ? RL_BUFFER : RL_IMAGES;
	convert = rl_convert_open(device, s, target == RL_PLANAR ? wave_format(s) : gpu_format(s),
				  target, 0, error, room);
	if (!convert) { ret = AVERROR_EXTERNAL; goto done; }
	frames = av_hwframe_ctx_alloc(device);
	f = (AVHWFramesContext *)frames->data;
	f->format = AV_PIX_FMT_VULKAN;
	f->sw_format = AV_PIX_FMT_BGR0;
	f->width = width;
	f->height = height;
	if ((ret = av_hwframe_ctx_init(frames)) < 0) goto failed;
	memory->format = AV_PIX_FMT_BGR0;
	memory->width = width;
	memory->height = height;
	memory->data[0] = (uint8_t *)bgr0;
	memory->linesize[0] = width * 4;
	if ((ret = av_hwframe_get_buffer(frames, rgb, 0)) < 0 || (ret = av_hwframe_transfer_data(rgb, memory, 0)) < 0) goto failed;
	if (s->slices == 2) {
		ret = convert_to_host(convert, device, s, rgb, view, out, length, times, error, room);
		goto done;
	}
	for (int i = 0; i < times; i++) {
		av_frame_unref(planes);
		if ((ret = rl_convert_run(convert, rgb, planes, view, NULL, 0, error, room)) < 0) goto done;
	}
	if ((ret = av_hwframe_transfer_data(back, planes, 0)) < 0) goto failed;
	ret = av_image_copy_to_buffer(out, length, (const uint8_t *const *)back->data, back->linesize, back->format, s->width,
				      s->height, 1);
failed:
	if (ret < 0) fail(error, room, "the test picture", ret);
	else ret = 0;
done:
	gpu_result(ret);
	rl_convert_close(convert);
	av_frame_free(&memory);
	av_frame_free(&rgb);
	av_frame_free(&planes);
	av_frame_free(&back);
	av_buffer_unref(&frames);
	av_buffer_unref(&device);
	return ret;
}

/* A fake avcodec_open2 for the NVENC capability check. No driver is loaded. */
static int fake_nvenc(AVCodecContext *ctx, const AVCodec *codec, AVDictionary **options)
{
	if (!ctx->refs) return ctx->width == 5 ? AVERROR(EIO) : 0;
	if (ctx->width == 1) return 0;
	if (ctx->width != 2)
		av_log(ctx, AV_LOG_WARNING, "Multiple reference frames are not supported by the device\n");
	av_log(ctx, AV_LOG_FATAL, "Provided device doesn't support required NVENC features\n");
	return ctx->width == 3 ? AVERROR(ENOMEM) : AVERROR(ENOSYS);
}

int rl_test_nvenc_refs(int scenario, int refs)
{
	struct rl_av e = { .kind = NVENC, .codec = avcodec_find_encoder_by_name("h264_nvenc"),
			   .s = { .width = scenario, .references = refs } };
	char error[256];
	if (!e.codec) return -1;
	start_log();
	int ret = try_codec(&e, NULL, error, sizeof(error), fake_nvenc);
	if (ret == 0) ret = e.ctx->refs;
	avcodec_free_context(&e.ctx);
	return ret;
}

int rl_test_nvenc_options(const char *codec_name, int spatial_aq, int *out_saq, int *out_ldkfs, int pipeline)
{
	struct rl_av e = { .kind = NVENC, .codec = avcodec_find_encoder_by_name(codec_name),
			   .s = { .width = 1, .height = 1080, .fps_num = 60, .fps_den = 1,
				  .bitrate_kbps = 20000, .vbv_kbits = 333, .slices = 1,
				  .references = 1, .spatial_aq = spatial_aq } };
	char error[256];
	if (!e.codec) return -1;
	if (pipeline && rl_av_pipeline(&e) < 0) return -1;
	start_log();
	int ret = try_codec(&e, NULL, error, sizeof(error), fake_nvenc);
	if (ret == 0) {
		int64_t saq = -1, ldkfs = -1, delay = -1;
		(void)av_opt_get_int(e.ctx->priv_data, "delay", 0, &delay);
		if (delay != (pipeline ? 2 : 0)) ret = AVERROR_INVALIDDATA;
		(void)av_opt_get_int(e.ctx->priv_data, "spatial-aq", 0, &saq);
		(void)av_opt_get_int(e.ctx->priv_data, "ldkfs", 0, &ldkfs);
		*out_saq = (int)saq;
		*out_ldkfs = (int)ldkfs;
	}
	avcodec_free_context(&e.ctx);
	return ret;
}

/* Exercise FFmpeg's real option table before a fake driver open. */
int rl_test_nvenc_depth(const char *name, int ten_bit, int bad_preset)
{
	struct rl_av e = { .kind = NVENC, .codec = avcodec_find_encoder_by_name(name),
			   .s = { .width = 1, .ten_bit = ten_bit },
			   .preset = bad_preset ? "invalid-preset" : NULL };
	char error[256];
	if (!e.codec) return -1;
	start_log();
	e.memory_format = gpu_format(&e.s);
	int ret = try_codec(&e, NULL, error, sizeof(error), fake_nvenc);
	if (ret < 0) return !e.ctx && strstr(error, "option preset") ? -2 : -1;
	int result = e.ctx->pix_fmt == AV_PIX_FMT_P010 ? 10 : e.ctx->pix_fmt == AV_PIX_FMT_NV12 ? 8 : 0;
	avcodec_free_context(&e.ctx);
	return result;
}

/* The lowest quantizer a VA-API encoder opens with, or an error. No driver is loaded. */
int rl_test_vaapi_options(const char *options, int *rate_control)
{
	struct rl_av e = { .kind = VAAPI, .codec = avcodec_find_encoder_by_name("hevc_vaapi"),
			   .memory_format = AV_PIX_FMT_NV12, .options = (char *)options,
			   .s = { .width = 1, .height = 1080, .fps_num = 60, .fps_den = 1,
				  .bitrate_kbps = 20000, .vbv_kbits = 333, .slices = 1, .references = 1 } };
	char error[256];
	int64_t mode = -1;
	int ret;

	if (!e.codec) return -1;
	start_log();
	ret = try_codec(&e, NULL, error, sizeof(error), fake_nvenc);
	if (ret == 0) {
		(void)av_opt_get_int(e.ctx->priv_data, "rc_mode", 0, &mode);
		*rate_control = (int)mode;
		ret = e.ctx->qmin;
	}
	avcodec_free_context(&e.ctx);
	return ret;
}

/* What a new bitrate does to a VA-API encoder of which only the options are real: 1 changes it
 * in place, 2 closes it and opens it again, which fails here without a GPU. */
int rl_test_vaapi_bitrate(int patched, int live)
{
	struct private { const AVClass *class; int live; };
	static const AVOption options[] = {
		{ .name = "rubylight_live_rate", .offset = offsetof(struct private, live), .type = AV_OPT_TYPE_BOOL,
		  .max = 1, .flags = AV_OPT_FLAG_EXPORT | AV_OPT_FLAG_READONLY },
		{ .name = NULL } };
	static const AVClass classes[2] = {
		{ .class_name = "plain", .item_name = av_default_item_name, .version = LIBAVUTIL_VERSION_INT },
		{ .class_name = "patched", .item_name = av_default_item_name, .option = options,
		  .version = LIBAVUTIL_VERSION_INT } };
	struct rl_av e = { .kind = VAAPI, .codec = avcodec_find_encoder_by_name("h264_vaapi"),
			   .memory_format = AV_PIX_FMT_NV12,
			   .s = { .width = 1920, .height = 1080, .fps_num = 60, .fps_den = 1,
				  .bitrate_kbps = 20000, .vbv_kbits = 333, .slices = 1, .references = 1 } };
	struct private *private = av_mallocz(sizeof(*private));
	AVCodecContext *open = e.ctx = avcodec_alloc_context3(NULL);
	char error[256];
	int ret = -1;

	if (!private || !open) av_free(private);
	else {
		*private = (struct private){ &classes[patched], live };
		open->priv_data = private;
		open->qmin = 18;
	}
	start_log();
	if (e.codec && open && open->priv_data) {
		ret = rl_av_bitrate(&e, 5000, 83, error, sizeof(error));
		if (e.s.bitrate_kbps != 5000 || e.s.vbv_kbits != 83) ret = -1;
		else if (ret < 0) ret = e.ctx ? -1 : 2;
		else ret = e.ctx == open && !ret && open->bit_rate == 5000000 && open->rc_max_rate == 5000000 &&
			   open->rc_buffer_size == 83000 && open->qmin == 18 ? 1 : -1;
	}
	avcodec_free_context(&e.ctx);
	return ret;
}

/* A synchronous packet can be returned before the codec releases its
 * last reference. Only the mapped pool and this encoder may own a repeat. */
int rl_test_repeat(void)
{
	AVCodecContext context = { 0 };
	AVFrame frame = { 0 };
	struct rl_av e = { .ctx = &context, .converted = &frame, .kind = NVENC };
	AVBufferRef *held;
	int ok;
	frame.buf[0] = av_buffer_alloc(1);
	if (!frame.buf[0]) return 0;
	ok = rl_av_can_repeat(&e);
	held = av_buffer_ref(frame.buf[0]);
	ok &= held && !rl_av_can_repeat(&e);
	e.kind = VAAPI;
	e.surfaces = (struct rl_surfaces *)&context; /* permanent VA pool reference */
	ok &= rl_av_can_repeat(&e);
	AVBufferRef *busy = av_buffer_ref(frame.buf[0]);
	ok &= busy && !rl_av_can_repeat(&e);
	av_buffer_unref(&busy);
	av_buffer_unref(&held);
	av_buffer_unref(&frame.buf[0]);
	return ok;
}

/* Close a real AVCodecContext around a fake outstanding picture. */
int rl_test_nvenc_close(const struct rl_codec_io *io, void *opaque, int flush)
{
	struct rl_av *e = av_mallocz(sizeof(*e));
	char error[256];
	int ret = AVERROR(ENOMEM);
	if (!e) return ret;
	e->kind = NVENC;
	e->packet = av_packet_alloc();
	e->ctx = avcodec_alloc_context3(NULL);
	if (e->packet && e->ctx) {
		e->ctx->opaque = opaque;
		e->pipeline = (struct rl_pipeline){ .io = io, .held = 1, .pts = 17 };
		ret = rl_av_bitrate(e, 5000, 100, error, sizeof(error));
		if (ret == AVERROR(EBUSY)) {
			ret = flush ? rl_av_drain(e, NULL, NULL, error, sizeof(error)) : 0;
			if (flush && (e->ctx || e->pipeline.held)) ret = AVERROR_BUG;
		} else ret = AVERROR_BUG;
	}
	rl_av_close(e);
	return ret;
}

/* Fake render nodes only. Exercise the same fatal paths as submission,
 * including a nested operation on a healthy second card. */
int rl_test_two_cards(void)
{
	unsigned a = rl_gpu_node("/dev/dri/renderD249"), b = rl_gpu_node("/dev/dri/renderD250");
	RL_GPU_SCOPE(a);
	gpu_result(AVERROR(EIO));
	if (!rl_gpu_stopped()) return 0;
	{
		RL_GPU_SCOPE(b);
		gpu_result(AVERROR(EAGAIN));
		if (rl_gpu_stopped()) return 0;
	}
	return rl_gpu_stopped() && !rl_gpu_failed(b);
}

/* Exercise the cache with plain, reference-counted bytes. No driver is loaded. */
static int fake_device(struct rl_av *e)
{
	e->vulkan = av_buffer_alloc(1);
	return e->vulkan ? 0 : AVERROR(ENOMEM);
}

int rl_test_vulkan_lifetime(void)
{
	struct shared_device slot = { .opening = PTHREAD_MUTEX_INITIALIZER };
	const char *node = "renderD241";
	struct rl_av first = { .card = rl_gpu_node(node) }, second = { .card = first.card };
	if (acquire_vulkan(&slot, &first, fake_device)) return 0;
	release_vulkan(&first);
	if (!slot.vulkan || slot.users) return 0; /* retained between startup checks */
	AVBuffer *opened = slot.vulkan->buffer;
	AVBufferRef *idle = NULL;
	if (take_idle(&slot, awake_seconds() + 120, &idle) || idle) return 0; /* AMD */
	rl_gpu_set_idle(first.card, 1);
	rl_gpu_session(first.card, 1);
	for (int rebuild = 0; rebuild < 3; rebuild++) {
		if (acquire_vulkan(&slot, &first, fake_device) || first.vulkan->buffer != opened) return 0;
		release_vulkan(&first);
		if (!take_idle(&slot, awake_seconds() + 120, &idle) || idle) return 0;
	}
	rl_gpu_session(first.card, 0);
	long end = atomic_load(&last_session[first.card & CARD_MASK]);
	if (!take_idle(&slot, end + 29, &idle) || idle) return 0;
	if (acquire_vulkan(&slot, &first, fake_device) || acquire_vulkan(&slot, &second, fake_device) ||
	    first.vulkan->buffer != second.vulkan->buffer || slot.users != 2) return 0;
	release_vulkan(&first);
	if (!slot.vulkan || slot.users != 1) return 0;
	rl_gpu_sleep(1);
	rl_gpu_fail(second.card);
	rl_gpu_sleep(0);
	struct rl_av current = { .card = rl_gpu_node(node) };
	if (acquire_vulkan(&slot, &current, fake_device) || current.vulkan->buffer == second.vulkan->buffer)
		return 0;
	rl_gpu_fail(second.card); /* late driver reply from the old session */
	release_vulkan(&second);
	if (!slot.vulkan || slot.users != 1 || rl_gpu_failed(current.card)) return 0;
	release_vulkan(&current);
	if (take_idle(&slot, end + 30, &idle) || !idle || slot.vulkan) return 0;
	av_buffer_unref(&idle);
	rl_gpu_set_idle(current.card, 0);
	pthread_mutex_destroy(&slot.opening);
	return !slot.vulkan && !slot.users;
}

/* A changed setting opens the next stream's device again. The running stream keeps its own. */
int rl_test_priority_change(void)
{
	struct shared_device slot = { .opening = PTHREAD_MUTEX_INITIALIZER };
	struct rl_av old = { .card = rl_gpu_node("renderD241") }, next = { .card = old.card },
		     third = { .card = old.card };
	if (acquire_vulkan(&slot, &old, fake_device)) return 0;
	rl_priority_set(RL_PRIORITY_NORMAL); /* the device is the same as with Automatic */
	if (acquire_vulkan(&slot, &next, fake_device) || next.vulkan->buffer != old.vulkan->buffer) return 0;
	release_vulkan(&next);
	rl_priority_set(RL_PRIORITY_HIGH);
	if (acquire_vulkan(&slot, &next, fake_device) || next.vulkan->buffer == old.vulkan->buffer) return 0;
	release_vulkan(&old);
	if (slot.users != 1) return 0;
	if (acquire_vulkan(&slot, &third, fake_device) || third.vulkan->buffer != next.vulkan->buffer) return 0;
	release_vulkan(&third);
	release_vulkan(&next);
	rl_priority_set(RL_PRIORITY_AUTO);
	av_buffer_unref(&slot.vulkan);
	pthread_mutex_destroy(&slot.opening);
	return !slot.users;
}

int rl_test_warm_sharing(unsigned count)
{
	struct shared_device slot = { .opening = PTHREAD_MUTEX_INITIALIZER };
	struct rl_av first = { .card = rl_gpu_node("renderD241") }, next = { .card = first.card };
	if (acquire_vulkan(&slot, &first, fake_device)) return 0;
	for (unsigned i = 0; i < count; ++i) {
		if (acquire_vulkan(&slot, &next, fake_device) || next.vulkan->buffer != first.vulkan->buffer)
			return 0;
		release_vulkan(&next);
	}
	release_vulkan(&first);
	av_buffer_unref(&slot.vulkan);
	pthread_mutex_destroy(&slot.opening);
	return !slot.vulkan && !slot.users;
}
