#define VK_NO_PROTOTYPES
#include "convert.h"
#include "wave.h"
#include "convert.spv.h"
#include "convert_buffer.spv.h"
#include "frame_warp_thumb_cs.spv.h"
#include "frame_warp_hud_cs.spv.h"
#include "frame_warp_score_cs.spv.h"
#include "frame_warp_bits_cs.spv.h"
#include <libavutil/error.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_vulkan.h>
#include <libavutil/mem.h>
#include <libavutil/version.h>
#include <stdio.h>
#include <string.h>

#define NEW_QUEUES (LIBAVUTIL_VERSION_INT >= AV_VERSION_INT(59, 34, 100))
/* FFmpeg 9 may create its queues with flags, and only this call finds such a queue. */
#if LIBAVUTIL_VERSION_MAJOR >= 61
#define QUEUE2(X) X(GetDeviceQueue2)
#else
#define QUEUE2(X)
#endif
#define DEVICE_FUNCTIONS(X) \
	X(CreateSampler) X(DestroySampler) X(CreateDescriptorSetLayout) X(DestroyDescriptorSetLayout) \
	X(CreatePipelineLayout) X(DestroyPipelineLayout) X(CreateShaderModule) X(DestroyShaderModule) \
	X(CreateComputePipelines) X(DestroyPipeline) X(CreateDescriptorPool) X(DestroyDescriptorPool) \
	X(AllocateDescriptorSets) X(UpdateDescriptorSets) X(CreateCommandPool) X(DestroyCommandPool) \
	X(AllocateCommandBuffers) X(BeginCommandBuffer) X(EndCommandBuffer) X(CmdPipelineBarrier) \
	X(CmdBindPipeline) X(CmdBindDescriptorSets) X(CmdPushConstants) X(CmdDispatch) X(CreateFence) \
	X(DestroyFence) X(WaitForFences) X(ResetFences) X(CreateImageView) X(DestroyImageView) \
	X(CreateBuffer) X(GetBufferMemoryRequirements) X(BindBufferMemory) X(DestroyBuffer) \
	X(AllocateMemory) X(MapMemory) X(UnmapMemory) X(FreeMemory) \
	X(GetDeviceQueue) QUEUE2(X) X(QueueSubmit) X(CmdCopyBuffer) X(GetFenceStatus) X(CmdFillBuffer)
#define SLOTS 4

/* Shared with convert_buffer.comp. Keep below Vulkan's guaranteed push constant limit. */
struct parameters {
	float rows[3][4], texel[2], code;
	uint32_t pitch, height, width;
	float origin[2], white;
	uint32_t flags;
	int32_t cursor_at[2];
	uint32_t cursor_size[2];
	int32_t menu_at[2];
	uint32_t menu_size[2], scale, visible;
};
_Static_assert(sizeof(struct parameters) <= 128, "Vulkan push constant size");

struct layers {
	VkBuffer buffer;
	VkDeviceMemory memory;
	uint8_t *mapped;
	size_t capacity, menu_bytes;
	uint64_t revision;
};

/* What one submission uses until its fence says that it is done */
struct slot {
	VkCommandBuffer commands;
	VkDescriptorSet set;
	VkFence fence;
	VkImageView views[4];
	AVFrame *from, *to;
	struct layers layers;
	int busy;
};

struct rl_convert {
	AVBufferRef *device_ref, *frames;
	AVHWDeviceContext *device;
	VkDevice vk;
	const VkAllocationCallbacks *alloc;
	int family;
	VkQueue queue;
	VkSampler sampler;
	VkDescriptorSetLayout set_layout;
	VkPipelineLayout layout;
	VkPipeline pipelines[4];  /* Frame Warp's passes; otherwise the conversion, and the one that also shrinks */
	int shrinks;
	struct layers history, readback;
	VkDescriptorPool sets;
	VkCommandPool pool;
	struct slot slots[SLOTS];
	unsigned next;
	int planes, full_chroma, width, height;
	uint32_t transfer, packing, tone_flags;
	enum rl_target target;
	struct parameters parameters;
#define X(name) PFN_vk##name name;
	DEVICE_FUNCTIONS(X)
#undef X
};

static int fail(char *error, size_t room, const char *what, VkResult code)
{
	vk_result(code);
	snprintf(error, room, "converting on the GPU: %s (Vulkan %d)", what, code);
	return AVERROR_EXTERNAL;
}

/* A family that only computes runs beside the graphics of a game, not behind them. */
static int compute_family(const AVVulkanDeviceContext *vk)
{
#if NEW_QUEUES
	int any = -1;
	for (int i = 0; i < vk->nb_qf; i++) {
		if (!(vk->qf[i].flags & VK_QUEUE_COMPUTE_BIT) || vk->qf[i].num < 1) continue;
		if (!(vk->qf[i].flags & VK_QUEUE_GRAPHICS_BIT)) return vk->qf[i].idx;
		if (any < 0) any = vk->qf[i].idx;
	}
	return any;
#else
	return vk->nb_comp_queues > 0 ? vk->queue_family_comp_index : -1;
#endif
}

static void lock_queue(struct rl_convert *c, int lock)
{
#if !NEW_QUEUES || FF_API_VULKAN_SYNC_QUEUES
	AVVulkanDeviceContext *vk = c->device->hwctx;
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
	if (lock && vk->lock_queue) vk->lock_queue(c->device, c->family, 0);
	if (!lock && vk->unlock_queue) vk->unlock_queue(c->device, c->family, 0);
#pragma GCC diagnostic pop
#endif
}

static void set_parameters(struct rl_convert *c, const struct rl_settings *s)
{
	const double red = s->matrix == AVCOL_SPC_BT709 ? .2126 : s->matrix == AVCOL_SPC_BT2020_NCL ? .2627 : .299;
	const double blue = s->matrix == AVCOL_SPC_BT709 ? .0722 : s->matrix == AVCOL_SPC_BT2020_NCL ? .0593 : .114;
	const double green = 1 - red - blue, unit = s->ten_bit ? 4 : 1, most = s->ten_bit ? 1023 : 255;
	const double luma = s->full_range ? most : 219 * unit, chroma = s->full_range ? most : 224 * unit;
	const double middle = 128 * unit, rows[3][4] = {
		{ red * luma, green * luma, blue * luma, s->full_range ? 0 : 16 * unit },
		{ -red / (2 - 2 * blue) * chroma, -green / (2 - 2 * blue) * chroma, chroma / 2, middle },
		{ chroma / 2, -green / (2 - 2 * red) * chroma, -blue / (2 - 2 * red) * chroma, middle },
	};
	for (int i = 0; i < 3; i++)
		for (int j = 0; j < 4; j++) c->parameters.rows[i][j] = rows[i][j];
	c->transfer = s->transfer == AVCOL_TRC_SMPTE2084 ? 2 : s->transfer == AVCOL_TRC_ARIB_STD_B67 ? 4 :
		      s->transfer == AVCOL_TRC_BT2020_10 ? 8 : 0;
	c->tone_flags = 16u | (s->matrix == AVCOL_SPC_SMPTE170M ? 256u : 0u);
	c->parameters.texel[0] = 1.f / s->width;
	c->parameters.texel[1] = 1.f / s->height;
	/* P010 and its like keep the ten bits at the top of sixteen. */
	c->parameters.code = s->ten_bit ? (c->target == RL_PLANAR ? 1.f / 1023 : 64.f / 65535) : 1.f / 255;
}

static VkResult build(struct rl_convert *c, unsigned index)
{
	/* The four Frame Warp passes share their layout and their original HLSL. */
	struct shader { const char *entry; const uint32_t *code; size_t bytes; };
#define PASS(name) { #name, rl_##name##_code, sizeof(rl_##name##_code) }
	const struct shader passes[] = {
		PASS(frame_warp_thumb_cs), PASS(frame_warp_hud_cs), PASS(frame_warp_score_cs), PASS(frame_warp_bits_cs) };
#undef PASS
	const int warp = c->target == RL_WARP, buffer = c->target == RL_BUFFER;
	const struct shader rgb = { "main", buffer ? rl_convert_buffer_code : rl_convert_code,
		buffer ? sizeof(rl_convert_buffer_code) : sizeof(rl_convert_code) };
	const struct shader *shader = warp ? &passes[index] : &rgb;
	const uint32_t choices[] = { c->full_chroma, buffer ? c->parameters.code != 1.f / 255 : c->target == RL_PLANAR, c->packing,
		index };
	const VkSpecializationMapEntry entries[] = { { 0, 0, 4 }, { 1, 4, 4 }, { 2, 8, 4 }, { 3, 12, 4 } };
	const VkSpecializationInfo constants = { 4, entries, sizeof(choices), choices };
	VkShaderModule module;
	VkResult r = c->CreateShaderModule(c->vk, &(VkShaderModuleCreateInfo){
		.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = shader->bytes, .pCode = shader->code },
		c->alloc, &module);
	if (r != VK_SUCCESS) return r;
	r = c->CreateComputePipelines(c->vk, VK_NULL_HANDLE, 1, &(VkComputePipelineCreateInfo){
		.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO, .layout = c->layout, .stage = {
			.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_COMPUTE_BIT,
			.module = module, .pName = shader->entry, .pSpecializationInfo = warp ? NULL : &constants } },
		c->alloc, &c->pipelines[index]);
	c->DestroyShaderModule(c->vk, module, c->alloc);
	return r;
}

static int make_pipeline(struct rl_convert *c, char *error, size_t room)
{
	const int warp = c->target == RL_WARP;
	const int buffer = c->target == RL_BUFFER || warp;
	const VkDescriptorType input = warp ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE : VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
	const VkDescriptorType written = buffer ? VK_DESCRIPTOR_TYPE_STORAGE_BUFFER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
	const VkDescriptorSetLayoutBinding bindings[] = {
		{ 0, input, 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL },
		{ warp ? 8 : 1, written, buffer ? 1 : 3, VK_SHADER_STAGE_COMPUTE_BIT, NULL },
		{ 2, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL },
	};
	const VkPushConstantRange range = { VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(struct parameters) };
	const VkDescriptorPoolSize sizes[] = {
		{ input, SLOTS }, { written, 3 * SLOTS },
		{ VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, SLOTS },
	};
	VkDescriptorSetLayout layouts[SLOTS];
	VkDescriptorSet sets[SLOTS];
	VkCommandBuffer commands[SLOTS];
	VkResult r;

#define TRY(call) if ((r = c->call) != VK_SUCCESS) return fail(error, room, #call, r)
	TRY(CreateSampler(c->vk, &(VkSamplerCreateInfo){
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, .magFilter = VK_FILTER_LINEAR, .minFilter = VK_FILTER_LINEAR,
		.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
		.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE }, c->alloc, &c->sampler));
	TRY(CreateDescriptorSetLayout(c->vk, &(VkDescriptorSetLayoutCreateInfo){
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = warp ? 2 : 3, .pBindings = bindings },
		c->alloc, &c->set_layout));
	TRY(CreatePipelineLayout(c->vk, &(VkPipelineLayoutCreateInfo){
		.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .setLayoutCount = 1, .pSetLayouts = &c->set_layout,
		.pushConstantRangeCount = 1, .pPushConstantRanges = &range }, c->alloc, &c->layout));
	for (int i = 0; i < (warp ? 4 : 1); ++i)
		if ((r = build(c, i)) != VK_SUCCESS) return fail(error, room, "the shader", r);
	TRY(CreateDescriptorPool(c->vk, &(VkDescriptorPoolCreateInfo){
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = SLOTS, .poolSizeCount = buffer ? 2 : 3,
		.pPoolSizes = sizes }, c->alloc, &c->sets));
	for (int i = 0; i < SLOTS; i++) layouts[i] = c->set_layout;
	TRY(AllocateDescriptorSets(c->vk, &(VkDescriptorSetAllocateInfo){
		.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, .descriptorPool = c->sets,
		.descriptorSetCount = SLOTS, .pSetLayouts = layouts }, sets));
	TRY(CreateCommandPool(c->vk, &(VkCommandPoolCreateInfo){
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = c->family }, c->alloc, &c->pool));
	TRY(AllocateCommandBuffers(c->vk, &(VkCommandBufferAllocateInfo){
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = c->pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = SLOTS }, commands));
	for (int i = 0; i < SLOTS; i++) {
		c->slots[i].set = sets[i];
		c->slots[i].commands = commands[i];
		TRY(CreateFence(c->vk, &(VkFenceCreateInfo){ .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO }, c->alloc,
				&c->slots[i].fence));
	}
	return 0;
#undef TRY
}

static struct rl_convert *open_queue(AVBufferRef *device, char *error, size_t room)
{
	struct rl_convert *c = av_mallocz(sizeof(*c));
	AVVulkanDeviceContext *vk;
	PFN_vkGetDeviceProcAddr get;

	if (!c || !(c->device_ref = av_buffer_ref(device))) {
		snprintf(error, room, "no memory for the conversion");
		av_free(c);
		return NULL;
	}
	c->device = (AVHWDeviceContext *)device->data;
	vk = c->device->hwctx;
	c->vk = vk->act_dev;
	c->alloc = vk->alloc;
	c->family = compute_family(vk);
	if (c->family < 0) {
		snprintf(error, room, "the Vulkan driver has no compute queue");
		goto fail;
	}
	get = (PFN_vkGetDeviceProcAddr)vk->get_proc_addr(vk->inst, "vkGetDeviceProcAddr");
#define X(name) if (!get || !(c->name = (PFN_vk##name)get(c->vk, "vk" #name))) { \
		snprintf(error, room, "the Vulkan driver has no vk" #name); goto fail; }
	DEVICE_FUNCTIONS(X)
#undef X
#if LIBAVUTIL_VERSION_MAJOR >= 61
	if (vk->queue_flags) c->GetDeviceQueue2(c->vk, &(VkDeviceQueueInfo2){
		.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2, .flags = vk->queue_flags, .queueFamilyIndex = c->family }, &c->queue);
	else
#endif
	c->GetDeviceQueue(c->vk, c->family, 0, &c->queue);
	if (!c->queue) {
		snprintf(error, room, "the Vulkan driver gives no queue to convert pictures on");
		goto fail;
	}
	return c;
fail:
	rl_convert_close(c);
	return NULL;
}

struct rl_convert *rl_convert_open(AVBufferRef *device, const struct rl_settings *s, enum AVPixelFormat to,
				   enum rl_target target, uint32_t packing, char *error, size_t room)
{
	struct rl_convert *c = open_queue(device, error, room);
	AVHWFramesContext *frames;
	int ret;
	if (!c) return NULL;
	const AVVulkanDeviceContext *vk = c->device->hwctx;
	c->width = s->width;
	c->height = s->height;
	c->full_chroma = s->yuv444;
	c->planes = s->yuv444 || target == RL_PLANAR ? 3 : 2;
	c->target = target;
	c->packing = packing;
	if (target != RL_BUFFER && target != RL_WARP && !vk->device_features.features.shaderStorageImageWriteWithoutFormat) {
		snprintf(error, room, "this GPU's Vulkan driver cannot convert pictures");
		goto fail;
	}
	if (target != RL_WARP) set_parameters(c, s);
	if (make_pipeline(c, error, room) < 0) goto fail;
	if (target == RL_BUFFER || target == RL_WARP) return c;

	c->frames = av_hwframe_ctx_alloc(device);
	if (!c->frames) {
		snprintf(error, room, "no memory for GPU pictures");
		goto fail;
	}
	frames = (AVHWFramesContext *)c->frames->data;
	frames->format = AV_PIX_FMT_VULKAN;
	frames->sw_format = to;
	frames->width = s->width;
	frames->height = s->height;
	if (target == RL_IMAGES || target == RL_PLANAR) ((AVVulkanFramesContext *)frames->hwctx)->flags = AV_VK_FRAME_FLAG_DISABLE_MULTIPLANE;
	ret = av_hwframe_ctx_init(c->frames);
	if (ret >= 0 && ((AVVulkanFramesContext *)frames->hwctx)->usage & VK_IMAGE_USAGE_STORAGE_BIT) return c;
	if (ret >= 0) ret = AVERROR(ENOSYS);
	snprintf(error, room, "GPU pictures for the encoder: %s", av_err2str(ret));
fail:
	rl_convert_close(c);
	return NULL;
}

/* Waits until the GPU is done with a slot and lets go of what it used. */
static VkResult retire(struct rl_convert *c, struct slot *slot)
{
	VkResult r = VK_SUCCESS;

	if (slot->busy) r = c->WaitForFences(c->vk, 1, &slot->fence, VK_TRUE, 1000000000ull);
	if (r != VK_SUCCESS) return r;
	if (slot->busy) r = c->ResetFences(c->vk, 1, &slot->fence);
	slot->busy = 0;
	for (int i = 0; i < 4; i++) {
		if (slot->views[i]) c->DestroyImageView(c->vk, slot->views[i], c->alloc);
		slot->views[i] = VK_NULL_HANDLE;
	}
	av_frame_free(&slot->from);
	av_frame_free(&slot->to);
	return r;
}

static void free_layers(struct rl_convert *c, struct layers *l)
{
	if (l->mapped) c->UnmapMemory(c->vk, l->memory);
	if (l->buffer) c->DestroyBuffer(c->vk, l->buffer, c->alloc);
	if (l->memory) c->FreeMemory(c->vk, l->memory, c->alloc);
	*l = (struct layers){0};
}

int rl_convert_close(struct rl_convert *c)
{
	if (!c) return 1;
	for (int i = 0; i < SLOTS; i++) {
		/* A GPU that hangs keeps its objects: freeing them would be worse than the leak. */
		if (c->slots[i].fence && vk_result(retire(c, &c->slots[i])) == VK_TIMEOUT) return 0;
		free_layers(c, &c->slots[i].layers);
		if (c->slots[i].fence) c->DestroyFence(c->vk, c->slots[i].fence, c->alloc);
	}
	if (c->pool) c->DestroyCommandPool(c->vk, c->pool, c->alloc);
	if (c->sets) c->DestroyDescriptorPool(c->vk, c->sets, c->alloc);
	for (int i = 0; i < 4; i++) if (c->pipelines[i]) c->DestroyPipeline(c->vk, c->pipelines[i], c->alloc);
	free_layers(c, &c->history);
	free_layers(c, &c->readback);
	if (c->layout) c->DestroyPipelineLayout(c->vk, c->layout, c->alloc);
	if (c->set_layout) c->DestroyDescriptorSetLayout(c->vk, c->set_layout, c->alloc);
	if (c->sampler) c->DestroySampler(c->vk, c->sampler, c->alloc);
	av_buffer_unref(&c->frames);
	av_buffer_unref(&c->device_ref);
	av_free(c);
	return 1;
}

static int images_of(const AVVkFrame *f)
{
	int n = 0;
	while (n < AV_NUM_DATA_POINTERS && f->img[n]) n++;
	return n;
}

static VkResult view(struct rl_convert *c, VkImage image, VkFormat format, VkImageAspectFlags aspect, VkImageUsageFlags usage,
		     int swap, VkImageView *view)
{
	const VkImageViewUsageCreateInfo use = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO, .usage = usage };
	return c->CreateImageView(c->vk, &(VkImageViewCreateInfo){
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .pNext = &use, .image = image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D, .format = format,
		.components = { .r = swap ? VK_COMPONENT_SWIZZLE_B : VK_COMPONENT_SWIZZLE_IDENTITY,
				.b = swap ? VK_COMPONENT_SWIZZLE_R : VK_COMPONENT_SWIZZLE_IDENTITY },
		.subresourceRange = { aspect, 0, 1, 0, 1 } }, c->alloc, view);
}

/* Takes a picture's images over for `layout`, and collects what to wait for and to signal. */
static void take(struct rl_convert *c, VkCommandBuffer commands, AVVkFrame *f, int n, VkImageLayout layout, VkAccessFlags access,
		 VkSemaphore *sems, uint64_t *waits, uint64_t *signals, uint32_t *count)
{
	VkImageMemoryBarrier barriers[AV_NUM_DATA_POINTERS];

	for (int i = 0; i < n; i++) {
		const uint32_t from = f->queue_family[i];
		const int moves = from != VK_QUEUE_FAMILY_IGNORED && from != (uint32_t)c->family;
		barriers[i] = (VkImageMemoryBarrier){
			.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .srcAccessMask = 0, .dstAccessMask = access,
			.oldLayout = f->layout[i], .newLayout = layout,
			.srcQueueFamilyIndex = moves ? from : VK_QUEUE_FAMILY_IGNORED,
			.dstQueueFamilyIndex = moves ? (uint32_t)c->family : VK_QUEUE_FAMILY_IGNORED,
			.image = f->img[i], .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
		sems[*count] = f->sem[i];
		waits[*count] = f->sem_value[i];
		signals[(*count)++] = f->sem_value[i] + 1;
	}
	c->CmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, NULL, 0,
			      NULL, n, barriers);
}
/* The submission was accepted: the picture's state is what it leaves behind. */
static void leave(struct rl_convert *c, AVVkFrame *f, int n, VkImageLayout layout, VkAccessFlags access)
{
	for (int i = 0; i < n; i++) {
		f->sem_value[i]++;
		f->layout[i] = layout;
		f->access[i] = access;
		if (f->queue_family[i] != VK_QUEUE_FAMILY_IGNORED) f->queue_family[i] = c->family;
	}
}

/* A slot that nothing uses any more, with a view of the source in it */
static struct slot *begin(struct rl_convert *c, const AVFrame *from, VkDescriptorImageInfo *source, char *error, size_t room)
{
	struct slot *slot = &c->slots[c->next++ % SLOTS];
	const AVHWFramesContext *frames = (const AVHWFramesContext *)from->hw_frames_ctx->data;
	const AVVulkanFramesContext *vk = frames->hwctx;
	/* FFmpeg 9 keeps blue-first pictures, imported ones too, in images of a red-first format. */
	const int swap = (frames->sw_format == AV_PIX_FMT_BGR0 || frames->sw_format == AV_PIX_FMT_BGRA) &&
			 vk->format[0] == VK_FORMAT_R8G8B8A8_UNORM;
	VkResult r;

	if ((r = retire(c, slot)) != VK_SUCCESS) {
		fail(error, room, "the GPU does not answer", r);
		return NULL;
	}
	slot->from = av_frame_clone(from);
	if (!slot->from) {
		snprintf(error, room, "no memory for a picture");
		return NULL;
	}
	r = view(c, ((AVVkFrame *)from->data[0])->img[0], vk->format[0], VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_USAGE_SAMPLED_BIT, swap,
		 &slot->views[3]);
	if (r != VK_SUCCESS) {
		fail(error, room, "a view of a picture", r);
		return NULL;
	}
	*source = (VkDescriptorImageInfo){ c->sampler, slot->views[3], VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
	return slot;
}

/* Each invocation of the shader does `across` x `down` pixels. */
static void dispatch(struct rl_convert *c, const struct slot *slot, int across, int down)
{
	/* A group is 8x8 of them. */
	across *= 8;
	down *= 8;
	c->CmdBindPipeline(slot->commands, VK_PIPELINE_BIND_POINT_COMPUTE, c->pipelines[c->shrinks]);
	c->CmdBindDescriptorSets(slot->commands, VK_PIPELINE_BIND_POINT_COMPUTE, c->layout, 0, 1, &slot->set, 0, NULL);
	c->CmdPushConstants(slot->commands, c->layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(c->parameters), &c->parameters);
	c->CmdDispatch(slot->commands, (c->width + across - 1) / across, (c->height + down - 1) / down, 1);
}

/* `sems` first has the `waits` ones to wait for; all are signalled. */
static VkResult submit(struct rl_convert *c, struct slot *slot, const VkSemaphore *sems, const uint64_t *wait_values, uint32_t waits,
		       const uint64_t *signal_values, uint32_t signals)
{
	VkPipelineStageFlags stages[2 * AV_NUM_DATA_POINTERS];
	const VkTimelineSemaphoreSubmitInfo values = {
		.sType = VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO, .waitSemaphoreValueCount = waits,
		.pWaitSemaphoreValues = wait_values, .signalSemaphoreValueCount = signals, .pSignalSemaphoreValues = signal_values };
	VkResult r;

	for (uint32_t i = 0; i < waits; i++) stages[i] = VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT;
	lock_queue(c, 1);
	r = rl_gpu_stopped() ? VK_ERROR_DEVICE_LOST : c->QueueSubmit(c->queue, 1, &(VkSubmitInfo){
		.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .pNext = &values, .waitSemaphoreCount = waits, .pWaitSemaphores = sems,
		.pWaitDstStageMask = stages, .commandBufferCount = 1, .pCommandBuffers = &slot->commands,
		.signalSemaphoreCount = signals, .pSignalSemaphores = sems }, slot->fence);
	lock_queue(c, 0);
	if (r == VK_SUCCESS) slot->busy = 1;
	return r;
}

static const VkCommandBufferBeginInfo once = {
	.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };

static VkResult compose(struct rl_convert *c, const AVFrame *from, struct layers *l, const struct rl_view *v);

int rl_convert_run(struct rl_convert *c, AVFrame *from, AVFrame *to, const struct rl_view *v, struct rl_wave *wave,
		   size_t budget, char *error, size_t room)
{
	static const VkFormat singles[2] = { VK_FORMAT_R8_UNORM, VK_FORMAT_R16_UNORM };
	static const VkFormat pairs[2] = { VK_FORMAT_R8G8_UNORM, VK_FORMAT_R16G16_UNORM };
	const int wide = c->parameters.code != 1.f / 255;
	AVHWFramesContext *in_frames = (AVHWFramesContext *)from->hw_frames_ctx->data, *out_frames;
	AVVulkanFramesContext *in_vk = in_frames->hwctx, *out_vk;
	AVVkFrame *in = (AVVkFrame *)from->data[0], *out;
	VkSemaphore sems[2 * AV_NUM_DATA_POINTERS];
	uint64_t waits[2 * AV_NUM_DATA_POINTERS], signals[2 * AV_NUM_DATA_POINTERS];
	VkDescriptorImageInfo source, target[3];
	struct slot *slot = begin(c, from, &source, error, room);
	uint32_t count = 0;
	int ret, images;
	VkResult r = VK_SUCCESS;

	if (!slot) return AVERROR_EXTERNAL;
	ret = av_hwframe_get_buffer(c->frames, to, 0);
	if (ret < 0) {
		snprintf(error, room, "no GPU picture for the encoder: %s", av_err2str(ret));
		return ret;
	}
	slot->to = av_frame_clone(to);
	if (!slot->to) {
		snprintf(error, room, "no memory for a picture");
		return AVERROR(ENOMEM);
	}
	out = (AVVkFrame *)to->data[0];
	out_frames = (AVHWFramesContext *)c->frames->data;
	out_vk = out_frames->hwctx;
	images = images_of(out);
	if (wave && images != 3) {
		snprintf(error, room, "PyroWave needs three separate Vulkan image planes");
		return AVERROR(ENOSYS);
	}
	c->parameters.width = c->width;
	c->parameters.height = c->height;
	r = compose(c, from, &slot->layers, v);
	if (r != VK_SUCCESS) return fail(error, room, "the shader, menu or pointer", r);

	for (int i = 0; i < c->planes && r == VK_SUCCESS; i++) {
		/* One image for each plane, or one with all */
		r = view(c, out->img[images > 1 ? i : 0], i && c->planes == 2 ? pairs[wide] : singles[wide],
			 images > 1 ? VK_IMAGE_ASPECT_COLOR_BIT : VK_IMAGE_ASPECT_PLANE_0_BIT << i, VK_IMAGE_USAGE_STORAGE_BIT, 0,
			 &slot->views[i]);
	}
	if (r != VK_SUCCESS) return fail(error, room, "a view of a picture", r);
	for (int i = 0; i < 3; i++)
		target[i] = (VkDescriptorImageInfo){ VK_NULL_HANDLE, slot->views[i < c->planes ? i : 1], VK_IMAGE_LAYOUT_GENERAL };
	c->UpdateDescriptorSets(c->vk, 3, (VkWriteDescriptorSet[]){
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 0, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .pImageInfo = &source },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 1, .descriptorCount = 3,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, .pImageInfo = target },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 2, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .pBufferInfo = &(VkDescriptorBufferInfo){
			slot->layers.buffer, 0, slot->layers.capacity } } }, 0, NULL);

	in_vk->lock_frame(in_frames, in);
	out_vk->lock_frame(out_frames, out);
	r = c->BeginCommandBuffer(slot->commands, &once);
	if (r == VK_SUCCESS) {
		take(c, slot->commands, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT, sems, waits, signals,
		     &count);
		take(c, slot->commands, out, images, VK_IMAGE_LAYOUT_GENERAL, VK_ACCESS_SHADER_WRITE_BIT, sems, waits, signals, &count);
		dispatch(c, slot, c->full_chroma ? 1 : 2, c->full_chroma ? 1 : 2);
		if (wave) {
			const VkMemoryBarrier ready = {
				.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT,
				.dstAccessMask = VK_ACCESS_SHADER_READ_BIT };
			c->CmdPipelineBarrier(slot->commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
				VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1, &ready, 0, NULL, 0, NULL);
			ret = rl_wave_record(wave, slot->commands, to, budget, error, room);
		}
		r = c->EndCommandBuffer(slot->commands);
		if (ret < 0) r = VK_ERROR_UNKNOWN;
	}
	if (r == VK_SUCCESS) r = submit(c, slot, sems, waits, count, signals, count);
	if (r == VK_SUCCESS) {
		leave(c, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT);
		leave(c, out, images, VK_IMAGE_LAYOUT_GENERAL, VK_ACCESS_SHADER_WRITE_BIT);
	}
	out_vk->unlock_frame(out_frames, out);
	in_vk->unlock_frame(in_frames, in);
	if (ret < 0) return ret;
	/* Packetization reads host-visible memory written by this submission. */
	if (wave && r == VK_SUCCESS) r = retire(c, slot);
	return r == VK_SUCCESS ? 0 : fail(error, room, "starting the conversion", r);
}

/* Each in-flight command owns its layer pixels. The fence in begin() permits
 * writing them again. A hidden panel costs no upload or allocation. */
static VkResult grow_layers(struct rl_convert *c, struct layers *l, size_t size)
{
	const AVVulkanDeviceContext *vk = c->device->hwctx;
	PFN_vkGetPhysicalDeviceMemoryProperties get = (PFN_vkGetPhysicalDeviceMemoryProperties)
		vk->get_proc_addr(vk->inst, "vkGetPhysicalDeviceMemoryProperties");
	const int local = l == &c->history;
	const VkMemoryPropertyFlags flags = local ? VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT :
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
	const VkBufferUsageFlags usage = local ? VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT :
		l == &c->readback ? VK_BUFFER_USAGE_TRANSFER_DST_BIT : VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
	VkPhysicalDeviceMemoryProperties memory;
	VkMemoryRequirements needs;
	VkResult r;
	uint32_t kind = 0;

	if (!get || size > 128u * 1024 * 1024) return VK_ERROR_OUT_OF_HOST_MEMORY;
	free_layers(c, l);
	r = c->CreateBuffer(c->vk, &(VkBufferCreateInfo){
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = size, .usage = usage },
		c->alloc, &l->buffer);
	if (r != VK_SUCCESS) return r;
	c->GetBufferMemoryRequirements(c->vk, l->buffer, &needs);
	get(vk->phys_dev, &memory);
	while (kind < memory.memoryTypeCount && (!(needs.memoryTypeBits >> kind & 1) ||
	       (memory.memoryTypes[kind].propertyFlags & flags) != flags)) kind++;
	if (kind == memory.memoryTypeCount) return VK_ERROR_FEATURE_NOT_PRESENT;
	r = c->AllocateMemory(c->vk, &(VkMemoryAllocateInfo){ .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
		.allocationSize = needs.size, .memoryTypeIndex = kind }, c->alloc, &l->memory);
	if (r == VK_SUCCESS) r = c->BindBufferMemory(c->vk, l->buffer, l->memory, 0);
	if (r == VK_SUCCESS && !local) r = c->MapMemory(c->vk, l->memory, 0, VK_WHOLE_SIZE, 0, (void **)&l->mapped);
	if (r == VK_SUCCESS) l->capacity = size;
	return r;
}

static VkResult compose(struct rl_convert *c, const AVFrame *from, struct layers *l, const struct rl_view *v)
{
	const AVHWFramesContext *source = (const AVHWFramesContext *)from->hw_frames_ctx->data;
	struct parameters *p = &c->parameters;
	const uint32_t width = v->active[2] ? v->active[2] : p->width;
	const uint32_t height = v->active[3] ? v->active[3] : p->height;
	const size_t menu = (size_t)v->menu.size[0] * v->menu.size[1] * 4;
	const size_t cursor = (size_t)v->cursor.size[0] * v->cursor.size[1] * 4;
	const size_t bytes = menu + cursor ? menu + cursor : (c->target == RL_BUFFER ? 0 : 4);
	c->shrinks = (uint32_t)source->width > width || (uint32_t)source->height > height;
	/* Built with the first picture that needs it: most streams have the desktop's size. */
	if (!c->pipelines[c->shrinks]) {
		VkResult r = build(c, c->shrinks);
		if (r != VK_SUCCESS) return r;
	}
	if (bytes > l->capacity) {
		VkResult r = grow_layers(c, l, bytes);
		if (r != VK_SUCCESS) return r;
	}
	if (menu && (l->revision != v->revision || l->menu_bytes != menu)) {
		memcpy(l->mapped, v->menu.rgba, menu);
		l->revision = v->revision;
	}
	l->menu_bytes = menu;
	if (cursor) memcpy(l->mapped + menu, v->cursor.rgba, cursor);
	memcpy(p->cursor_at, v->cursor.at, sizeof(p->cursor_at));
	memcpy(p->cursor_size, v->cursor.size, sizeof(p->cursor_size));
	memcpy(p->menu_at, v->menu.at, sizeof(p->menu_at));
	memcpy(p->menu_size, v->menu.size, sizeof(p->menu_size));
	p->origin[0] = v->active[0];
	p->origin[1] = v->active[1];
	p->texel[0] = 1.f / width;
	p->texel[1] = 1.f / height;
	p->scale = v->scale ? v->scale : 1;
	if (c->packing != v->packing) return VK_ERROR_FORMAT_NOT_SUPPORTED;
	if (c->packing) {
		if (c->target != RL_BUFFER || c->full_chroma || c->packing > 2 || !v->visible[0] || !v->visible[1] ||
		    ((v->visible[0] + 63u) & ~63u) != p->width || 2 * ((v->visible[1] + 7u) & ~7u) != p->height)
			return VK_ERROR_FORMAT_NOT_SUPPORTED;
		p->visible = v->visible[0] | (v->visible[1] << 16);
	}
	p->white = v->white_nits >= 80.f && v->white_nits <= 1000.f ? v->white_nits : 203.f;
	p->flags = c->transfer | v->source_pq | (cursor ? 32 : 0) | (menu ? 64 : 0) |
		   (width != p->width || height != p->height ? 128 : 0);
	/* Keep the 128-byte push constant block. The top half of flags holds peak nits. */
	if (v->source_pq && v->tone_map_peak) p->flags |= c->tone_flags | (v->tone_map_peak << 16);
	return VK_SUCCESS;
}

int rl_convert_to_buffer(struct rl_convert *c, AVFrame *from, const struct rl_linear *to, const struct rl_view *view,
			 char *error, size_t room)
{
	AVHWFramesContext *frames = (AVHWFramesContext *)from->hw_frames_ctx->data;
	AVVulkanFramesContext *vk = frames->hwctx;
	AVVkFrame *in = (AVVkFrame *)from->data[0];
	VkSemaphore sems[2] = { VK_NULL_HANDLE, to->done };
	uint64_t waits[1], signals[2] = { 0, to->value };
	uint32_t count = 0;
	VkDescriptorImageInfo source;
	struct slot *slot = begin(c, from, &source, error, room);
	VkResult r;

	if (!slot) return AVERROR_EXTERNAL;
	c->parameters.pitch = to->pitch / 4;
	c->parameters.height = (uint32_t)c->height;
	c->parameters.width = (uint32_t)c->width;
	r = compose(c, from, &slot->layers, view);
	if (r != VK_SUCCESS) return fail(error, room, "the shader, menu or pointer", r);
	/* Without any layers the shader never reads this binding. */
	const VkDescriptorBufferInfo layers = slot->layers.buffer ?
		(VkDescriptorBufferInfo){ slot->layers.buffer, 0, slot->layers.capacity } :
		(VkDescriptorBufferInfo){ to->buffer, 0, 4 };
	c->UpdateDescriptorSets(c->vk, 3, (VkWriteDescriptorSet[]){
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 0, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .pImageInfo = &source },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 1, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
		  .pBufferInfo = &(VkDescriptorBufferInfo){ to->buffer, 0, VK_WHOLE_SIZE } },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 2, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .pBufferInfo = &layers } }, 0, NULL);

	vk->lock_frame(frames, in);
	r = c->BeginCommandBuffer(slot->commands, &once);
	if (r == VK_SUCCESS) {
		take(c, slot->commands, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT, sems, waits, signals,
		     &count);
		dispatch(c, slot, c->packing ? 8 : 4, c->packing ? 4 : 2);
		/* To whoever reads it outside of this device */
		c->CmdPipelineBarrier(slot->commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0,
				      NULL, 1, &(VkBufferMemoryBarrier){
			.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT,
			.dstAccessMask = to->host ? VK_ACCESS_MEMORY_READ_BIT : 0,
			.srcQueueFamilyIndex = to->host ? VK_QUEUE_FAMILY_IGNORED : (uint32_t)c->family,
			.dstQueueFamilyIndex = to->host ? VK_QUEUE_FAMILY_IGNORED : VK_QUEUE_FAMILY_EXTERNAL,
			.buffer = to->buffer, .size = VK_WHOLE_SIZE }, 0, NULL);
		r = c->EndCommandBuffer(slot->commands);
	}
	if (r == VK_SUCCESS) r = submit(c, slot, sems, waits, count, signals, count + 1);
	if (r == VK_SUCCESS) leave(c, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT);
	vk->unlock_frame(frames, in);
	return r == VK_SUCCESS ? 0 : fail(error, room, "starting the conversion", r);
}

/* Each pass consumes the previous pass's writes. The HUD codes and scores
 * stay on the GPU between submissions, even on thumbnail-only frames. */
static void warp_barrier(struct rl_convert *c, VkCommandBuffer cmd, int copy)
{
	const VkMemoryBarrier memory = {
		.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT,
		.dstAccessMask = copy ? VK_ACCESS_TRANSFER_READ_BIT : VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT };
	c->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
		copy ? VK_PIPELINE_STAGE_TRANSFER_BIT : VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0,
		1, &memory, 0, NULL, 0, NULL);
}

static void warp_dispatch(struct rl_convert *c, VkCommandBuffer cmd, unsigned pipeline, uint32_t x, uint32_t y)
{
	c->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, c->pipelines[pipeline]);
	c->CmdDispatch(cmd, x, y, 1);
}

/* This runs on the independent analysis thread. A frame's only readback is a small
 * luma thumbnail plus the mask bits when requested, never the RGB capture. */
int rl_convert_warp(struct rl_convert *c, AVFrame *from, const struct rl_warp *pass, char *error, size_t room)
{
	AVHWFramesContext *frames = (AVHWFramesContext *)from->hw_frames_ctx->data;
	AVVulkanFramesContext *vk = frames->hwctx;
	AVVkFrame *in = (AVVkFrame *)from->data[0];
	VkSemaphore sem;
	uint64_t wait, signal;
	uint32_t n = 0;
	VkDescriptorImageInfo source;
	struct slot *slot = begin(c, from, &source, error, room);
	if (!slot) return AVERROR_EXTERNAL;
	const uint32_t *p = pass->constants;
	const size_t read = pass->thumbnail_bytes + pass->mask_bytes;
	VkResult r = VK_SUCCESS;
	if (pass->history_bytes > c->history.capacity) r = grow_layers(c, &c->history, pass->history_bytes);
	if (r == VK_SUCCESS && read > c->readback.capacity) r = grow_layers(c, &c->readback, read);
	if (r != VK_SUCCESS) return fail(error, room, "Frame Warp buffers", r);
	c->UpdateDescriptorSets(c->vk, 2, (VkWriteDescriptorSet[]){
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 0, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .pImageInfo = &source },
		{ .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = slot->set, .dstBinding = 8, .descriptorCount = 1,
		  .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
		  .pBufferInfo = &(VkDescriptorBufferInfo){ c->history.buffer, 0, c->history.capacity } } }, 0, NULL);
	VkCommandBuffer cmd = slot->commands;
	vk->lock_frame(frames, in);
	r = c->BeginCommandBuffer(cmd, &once);
	if (r == VK_SUCCESS) {
		take(c, cmd, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT, &sem, &wait, &signal, &n);
		c->CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, c->layout, 0, 1, &slot->set, 0, NULL);
		c->CmdPushConstants(cmd, c->layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(pass->constants), p);
		warp_dispatch(c, cmd, 0, (p[2] + 31) / 32, (p[3] + 7) / 8);
		if (p[4]) {
			warp_barrier(c, cmd, 0);
			warp_dispatch(c, cmd, 1, (p[0] + 15) / 16, (p[1] + 15) / 16);
			warp_barrier(c, cmd, 0);
			warp_dispatch(c, cmd, 2, (p[4] + 7) / 8, (p[5] + 7) / 8);
			if (pass->mask_bytes) {
				warp_barrier(c, cmd, 0);
				warp_dispatch(c, cmd, 3, (p[13] + 7) / 8, (p[5] + 7) / 8);
			}
		}
		warp_barrier(c, cmd, 1);
		c->CmdCopyBuffer(cmd, c->history.buffer, c->readback.buffer, pass->mask_bytes ? 2 : 1, (VkBufferCopy[]){
			{ 0, 0, pass->thumbnail_bytes }, { (VkDeviceSize)p[12] * 4, pass->thumbnail_bytes, pass->mask_bytes } });
		r = c->EndCommandBuffer(cmd);
	}
	if (r == VK_SUCCESS) r = submit(c, slot, &sem, &wait, n, &signal, n);
	if (r == VK_SUCCESS) leave(c, in, 1, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_SHADER_READ_BIT);
	vk->unlock_frame(frames, in);
	if (r == VK_SUCCESS) r = retire(c, slot);
	if (r != VK_SUCCESS) return fail(error, room, "reading the Frame Warp analysis", r);
	memcpy(pass->thumbnail, c->readback.mapped, pass->thumbnail_bytes);
	if (pass->mask_bytes) memcpy(pass->mask, c->readback.mapped + pass->thumbnail_bytes, pass->mask_bytes);
	return 0;
}

/* Each stall check gets a fresh device, independent of the encoder and any
 * queues the process has kept. A four-byte write makes it actual GPU work.
 * Record once. Neither issue nor done waits for the GPU. */
struct rl_convert *rl_probe_open(const char *node, char *error, size_t room)
{
	if (rl_gpu_stopped()) {
		snprintf(error, room, "GPU work stopped after a driver failure");
		return NULL;
	}
	AVBufferRef *drm = NULL, *device = NULL;
	int ret = av_hwdevice_ctx_create(&drm, AV_HWDEVICE_TYPE_DRM, node, NULL, 0);
	if (ret >= 0) ret = av_hwdevice_ctx_create_derived(&device, AV_HWDEVICE_TYPE_VULKAN, drm, 0);
	av_buffer_unref(&drm);
	if (ret < 0) {
		snprintf(error, room, "opening a Vulkan probe: %s", av_err2str(ret));
		return NULL;
	}
	struct rl_convert *c = open_queue(device, error, room);
	av_buffer_unref(&device);
	if (!c) return NULL;
	struct slot *slot = &c->slots[0];
	VkResult r = grow_layers(c, &c->readback, sizeof(uint32_t));
	if (r == VK_SUCCESS) r = c->CreateCommandPool(c->vk, &(VkCommandPoolCreateInfo){
		.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = c->family }, c->alloc, &c->pool);
	if (r == VK_SUCCESS) r = c->AllocateCommandBuffers(c->vk, &(VkCommandBufferAllocateInfo){
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = c->pool,
		.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 }, &slot->commands);
	if (r == VK_SUCCESS) r = c->CreateFence(c->vk, &(VkFenceCreateInfo){
		.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO }, c->alloc, &slot->fence);
	if (r == VK_SUCCESS) r = c->BeginCommandBuffer(slot->commands, &(VkCommandBufferBeginInfo){
		.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO });
	if (r == VK_SUCCESS) {
		c->CmdFillBuffer(slot->commands, c->readback.buffer, 0, sizeof(uint32_t), 1);
		r = c->EndCommandBuffer(slot->commands);
	}
	if (r == VK_SUCCESS) return c;
	fail(error, room, "preparing a GPU probe", r);
	rl_convert_close(c);
	return NULL;
}
int rl_probe_issue(struct rl_convert *c)
{
	if (rl_gpu_stopped()) return VK_ERROR_DEVICE_LOST;
	struct slot *slot = &c->slots[0];
	if (slot->busy) {
		VkResult r = c->GetFenceStatus(c->vk, slot->fence);
		if (r == VK_SUCCESS) r = c->ResetFences(c->vk, 1, &slot->fence);
		if (r != VK_SUCCESS) return vk_result(r);
		slot->busy = 0;
	}
	return vk_result(submit(c, slot, NULL, NULL, 0, NULL, 0));
}
int rl_probe_done(struct rl_convert *c)
{
	if (rl_gpu_stopped()) return VK_ERROR_DEVICE_LOST;
	return vk_result(c->GetFenceStatus(c->vk, c->slots[0].fence));
}
