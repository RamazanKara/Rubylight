/*
 * The encoders of libavcodec: VA-API, NVENC, Vulkan and Quick Sync on the GPU, and x265 and
 * SVT-AV1 on the CPU.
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
#include "wave.h"
#include "import.h"

/* VULKAN is PyroWave and the frame warp; video codecs do not use it. */
enum kind { SOFTWARE, VAAPI, NVENC, VULKAN };

struct rl_av {
	struct rl_settings s;
	char *codec_name, *device_name, *preset, *options;
	const AVCodec *codec;
	enum kind kind;
	enum AVPixelFormat memory_format;  /* what planes() offers */
	AVCodecContext *ctx;
	AVFrame *input;                    /* the picture planes() hands out */
	AVPacket *packet;
	AVBufferRef *device;               /* the encoder's */
	AVBufferRef *upload;               /* frames that pictures from memory go to */
	/* GPU conversion */
	AVBufferRef *drm, *drm_frames;
	AVFilterGraph *graph;
	AVFilterContext *source, *sink;    /* VA-API */
	AVBufferRef *vulkan, *vulkan_frames;
	struct rl_convert *convert;        /* NVENC, VA-API and Vulkan */
	struct rl_wave *wave;
	const struct rl_warp *warp;
	size_t budget;
	struct rl_surfaces *surfaces;              /* VA-API or CUDA output buffers */
	struct rl_import *import;          /* cache of a compositor’s buffers */
	uint32_t in_width, in_height, in_fourcc;
	int by_dmabuf;
};

static __thread char log_line[256];
static void log_message(void *context, int level, const char *format, va_list arguments)
{
	(void)context;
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

/* A hardware encoder returning EIO can mean a kernel video-ring reset. Nothing
 * else in this process may submit another picture. Ordinary import refusals
 * and software-codec failures do not trip the latch. */
static atomic_int gpu_stopped;
_Thread_local int rl_out_of_memory;
int rl_gpu_stopped(void) { return atomic_load(&gpu_stopped); }
void rl_gpu_stop(void) { atomic_store(&gpu_stopped, 1); }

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

static void set(void *options, const char *key, const char *value)
{
	/* Not every version of an encoder has every option. */
	(void)av_opt_set(options, key, value, 0);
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

static int open_codec(struct rl_av *e, AVBufferRef *frames, char *error, size_t room)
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
	c->rc_initial_buffer_occupancy = c->rc_buffer_size * 3 / 4;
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
		c->pix_fmt = ((AVHWFramesContext *)frames->data)->format;
	} else {
		c->pix_fmt = e->memory_format;
	}

	switch (e->kind) {
	case VAAPI:
		set(c->priv_data, "async_depth", "1");
		set(c->priv_data, "idr_interval", "0");
		break;
	case NVENC:
		set(c->priv_data, "preset", e->preset ? e->preset : "p1");
		set(c->priv_data, "tune", "ull");
		set(c->priv_data, "rc", "cbr");
		set(c->priv_data, "delay", "0");
		set(c->priv_data, "zerolatency", "1");
		set(c->priv_data, "forced-idr", "1");
		/* With two passes NVENC's AV1 sends several times the bitrate asked for on noisy pictures. */
		snprintf(text, sizeof(text), "%d", e->codec->id == AV_CODEC_ID_AV1 ? 0 : s->multipass);
		set(c->priv_data, "multipass", text);
		/* H.264 cannot be split, and has no such option. */
		snprintf(text, sizeof(text), "%d", s->split);
		set(c->priv_data, "split_encode_mode", text);
		set(c->priv_data, "aud", "0");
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
			set(c->priv_data, "preset", e->preset ? e->preset : "ultrafast");
			set(c->priv_data, "tune", "zerolatency");
			set(c->priv_data, "forced-idr", "1");
			set(c->priv_data, "x265-params", text);
		} else if (!strcmp(e->codec->name, "libaom-av1")) {
			/* Not SVT-AV1: libavcodec asks that for output only when the next picture comes. */
			set(c->priv_data, "usage", "realtime");
			/* libavcodec's own option ends at 8, and refuses more; libaom goes on to 10. */
			snprintf(text, sizeof(text), "cpu-used=%s", e->preset ? e->preset : "10");
			set(c->priv_data, "cpu-used", "8");
			set(c->priv_data, "aom-params", text);
			set(c->priv_data, "lag-in-frames", "0");
			set(c->priv_data, "row-mt", "1");
			set(c->priv_data, "tiles", s->threads > 3 ? "2x2" : s->threads > 1 ? "2x1" : "1x1");
			set(c->priv_data, "aq-mode", "3");
			set(c->priv_data, "error-resilience", "0");
			set(c->priv_data, "enable-cdef", "1");
			set(c->priv_data, "enable-global-motion", "0");
		}
		break;
	}
	if (e->kind == NVENC && (ret = hdr_from_start(s, c)) < 0) goto failed;
	if (e->options && (ret = av_set_options_string(c->priv_data, e->options, "=", ":")) < 0) goto failed;
	log_line[0] = 0;
	if (e->kind != SOFTWARE && rl_gpu_stopped()) ret = stopped(error, room);
	else ret = avcodec_open2(c, e->codec, NULL);
	if (ret >= 0) return 0;
failed:
	fail(error, room, e->codec->name, ret);
	avcodec_free_context(&e->ctx);
	return ret;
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
	struct rl_av *e = av_mallocz(sizeof(*e));
	enum AVHWDeviceType type = AV_HWDEVICE_TYPE_NONE;
	int ret;

	if (!e) return NULL;
	start_log();
	log_line[0] = 0;
	e->s = *s;
	e->codec_name = av_strdup(s->codec);
	e->device_name = s->device ? av_strdup(s->device) : NULL;
	if (!e->codec_name || (s->device && !e->device_name)) {
		fail(error, room, "copying encoder settings", AVERROR(ENOMEM));
		goto fail;
	}
	e->preset = s->preset ? av_strdup(s->preset) : NULL;
	e->options = s->options && s->options[0] ? av_strdup(s->options) : NULL;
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

void rl_av_close(struct rl_av *e)
{
	avcodec_free_context(&e->ctx);
	avfilter_graph_free(&e->graph);
	if (rl_convert_close(e->convert)) {
		rl_surfaces_close(e->surfaces);
		rl_wave_close(e->wave);
	}
	rl_import_close(e->import);
	av_buffer_unref(&e->vulkan_frames);
	av_buffer_unref(&e->vulkan);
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

/* One Vulkan device for each GPU as long as the process lives. A mapped picture of FFmpeg's keeps its
 * device alive in a circle, so a new one for each encoder would stay behind, and it takes long to make. */
static int shared_vulkan(struct rl_av *e)
{
	static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
	/* A different card can acquire the same renderD number after hotplug.
	 * Key the cache by the open DRM node, including its inode. */
	static struct { dev_t fs, device; ino_t ino; AVBufferRef *vulkan; } known[8];
	const AVDRMDeviceContext *drm = ((AVHWDeviceContext *)e->drm->data)->hwctx;
	struct stat node;
	int ret = 0, i;
	if (fstat(drm->fd, &node) < 0) return AVERROR(errno);

	pthread_mutex_lock(&lock);
	for (i = 0; i < 8 && known[i].vulkan; i++) {
		if (known[i].fs == node.st_dev && known[i].device == node.st_rdev && known[i].ino == node.st_ino)
			break;
	}
	if (i < 8 && known[i].vulkan) {
		e->vulkan = av_buffer_ref(known[i].vulkan);
		if (!e->vulkan) ret = AVERROR(ENOMEM);
	} else {
		ret = av_hwdevice_ctx_create_derived(&e->vulkan, AV_HWDEVICE_TYPE_VULKAN, e->drm, 0);
		if (ret >= 0 && i < 8) {
			known[i].fs = node.st_dev;
			known[i].device = node.st_rdev;
			known[i].ino = node.st_ino;
			known[i].vulkan = av_buffer_ref(e->vulkan);
		}
	}
	pthread_mutex_unlock(&lock);
	return ret;
}

int rl_av_prepare(const char *device, char *error, size_t room)
{
	if (rl_gpu_stopped()) return stopped(error, room);
	struct rl_av e = { .device_name = (char *)device };
	int ret;

	start_log();
	log_line[0] = 0;
	ret = av_hwdevice_ctx_create(&e.drm, AV_HWDEVICE_TYPE_DRM, device, NULL, 0);
	if (ret >= 0) ret = shared_vulkan(&e);
	av_buffer_unref(&e.vulkan);
	av_buffer_unref(&e.drm);
	return ret < 0 ? fail(error, room, "opening the GPU with Vulkan", ret) : 0;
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
			output = e->s.yuv444 ? (e->s.ten_bit ? AV_PIX_FMT_YUV444P16 : AV_PIX_FMT_YUV444P) :
					       (e->s.ten_bit ? AV_PIX_FMT_YUV420P16 : AV_PIX_FMT_YUV420P);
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
		rl_surfaces_next(e->surfaces, &to);
		ret = rl_convert_to_buffer(e->convert, mapped, &to, view, error, room);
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
	 * caller's: the picture is encoded before this returns. */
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
	if (ret == AVERROR(ETIMEDOUT) || ret == AVERROR(EMFILE) || ret == AVERROR(ENFILE)) return ret;
	if (!rl_out_of_memory && ret != AVERROR(ENOMEM)) return RL_REFUSED;
	if (atomic_fetch_add(&short_of_memory, 1) < 14) return AVERROR(ENOMEM);
	atomic_store(&short_of_memory, 0);
	return RL_REFUSED;
}

struct rl_av *rl_warp_open(const char *node)
{
	struct rl_av *e = av_mallocz(sizeof(*e));
	if (!e) return NULL;
	e->kind = VULKAN;
	e->device_name = av_strdup(node);
	if (!e->device_name) { av_free(e); return NULL; }
	return e;
}

int rl_warp_run(struct rl_av *e, const struct rl_dmabuf *image, const struct rl_warp *pass, char *error, size_t room)
{
	if (rl_gpu_stopped()) return stopped(error, room);
	e->warp = pass;
	int ret = from_dmabuf(e, image, NULL, error, room);
	e->warp = NULL;
	return ret;
}

int rl_av_wave(struct rl_av *e, const struct rl_dmabuf *image, size_t budget, size_t boundary,
	       size_t *bytes, size_t *count, char *error, size_t room)
{
	int ret;
	if (rl_gpu_stopped()) return stopped(error, room);
	if (!e->wave || !boundary || budget < 16) return fail(error, room, "invalid PyroWave request", AVERROR(EINVAL));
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
	if (rl_gpu_stopped()) return stopped(error, room);
	return rl_wave_packetize(e->wave, boundary, count, packets, bytes, size, error, room);
}

void rl_av_hdr(struct rl_av *e, const struct rl_hdr *metadata)
{
	if (e->s.hdr) e->s.metadata = *metadata;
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

int rl_av_encode(struct rl_av *e, const struct rl_dmabuf *image, int64_t number, int keyframe,
		 rl_emit emit, void *context, char *error, size_t room)
{
	if (e->kind != SOFTWARE && rl_gpu_stopped()) return stopped(error, room);
	if (e->wave) return fail(error, room, "PyroWave requires a frame budget", AVERROR(EINVAL));
	AVFrame *frame = av_frame_alloc();
	int ret;

	if (!frame) return fail(error, room, "no memory for a picture", AVERROR(ENOMEM));
	if (image) {
		if (e->input) {
			ret = fail(error, room, "the encoder takes pictures from memory", AVERROR(EINVAL));
			goto done;
		}
		e->by_dmabuf = 1;
		ret = imported(from_dmabuf(e, image, frame, error, room));
		if (ret >= 0 && !e->ctx) ret = open_codec(e, frame->hw_frames_ctx, error, room);
		if (ret < 0) goto done;
	} else {
		if (!e->input) {
			ret = fail(error, room, "no picture was given", AVERROR(EINVAL));
			goto done;
		}
		/* A failed bitrate change left the input planes but closed the codec. */
		if (!e->ctx && (ret = open_codec(e, e->upload, error, room)) < 0) goto done;
		if (e->upload) {
			ret = av_hwframe_get_buffer(e->upload, frame, 0);
			if (ret >= 0) ret = av_hwframe_transfer_data(frame, e->input, 0);
		} else {
			ret = av_frame_ref(frame, e->input);
		}
		if (ret < 0) {
			fail(error, room, "handing over the picture", ret);
			goto done;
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
	ret = add_hdr(&e->s, frame);
	log_line[0] = 0;
	if (e->kind != SOFTWARE && rl_gpu_stopped()) ret = stopped(error, room);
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
	av_frame_free(&frame);
	return ret;
}

void rl_av_close_codec(struct rl_av *e)
{
	avcodec_free_context(&e->ctx);
}

int rl_av_bitrate(struct rl_av *e, int32_t kbps, int32_t vbv_kbits, char *error, size_t room)
{
	AVBufferRef *frames;
	int ret;

	if (e->kind != SOFTWARE && rl_gpu_stopped()) return stopped(error, room);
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
 * `slices`: 2 for a buffer. `out` gets the planes one after the other without gaps. */
int rl_convert_once(const struct rl_settings *s, const uint8_t *bgr0, int width, int height, const struct rl_view *view,
		    uint8_t *out, size_t length, int times, char *error, size_t room)
{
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
	convert = rl_convert_open(device, s, gpu_format(s), s->slices == 2 ? RL_BUFFER : RL_IMAGES, 0,
				  error, room);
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
