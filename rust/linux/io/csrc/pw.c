// A small PipeWire client for Rubylight: one connection with a mirror of the nodes and the
// default devices, capture and playback streams, and virtual sinks. Everything runs on one
// pw_thread_loop; the callbacks reach Rust from PipeWire's data thread (stream data) or the loop
// thread (changes).
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <spa/utils/hook.h>

#include <pipewire/extensions/metadata.h>
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <spa/param/props.h>
#include <spa/utils/result.h>

#define MAX_CHANNELS 16

// Names are issued by audio_route/gamescope.rs, one per game.
static bool game_sink(const char *name)
{
	static const char prefix[] = "rubylight-gamescope-";
	return name && !strncmp(name, prefix, sizeof(prefix) - 1);
}

typedef void (*rl_changed)(void *user);
typedef void (*rl_data)(void *user, float *samples, uint32_t frames, uint32_t channels,
			uint64_t first_ns);
typedef void (*rl_state)(void *user, int state, const char *error);

struct node {
	struct spa_list link;
	uint32_t id, client_id;
	uint64_t serial;
	uint32_t channels;
	char *name, *description, *class, *position, *binary, *app, *driver;
	char *target, *target_type;
	uint64_t target_revision;
	struct pw_node *proxy;
	struct spa_hook listener;
	struct rl_pw *pw;
	bool running;
};
struct client {
	struct spa_list link;
	uint32_t id, sec_pid;
	bool pulse;
	int32_t pid;
	char *binary;
	struct pw_client *proxy;
	struct spa_hook listener;
	struct rl_pw *pw;
};

struct rl_pw {
	struct pw_thread_loop *loop;
	struct pw_context *context;
	struct pw_core *core;
	struct pw_registry *registry;
	struct pw_metadata *metadata;
	uint32_t metadata_id, cookie;
	uint64_t metadata_generation;
	struct spa_hook core_listener, registry_listener, metadata_listener;
	struct spa_list nodes, clients;
	// Current and user-configured default sink and source names.
	char *defaults[4];
	atomic_bool game_is_default;
	// A Work lease must notice even a default that changed and changed back.
	atomic_uint_fast64_t topology;
	bool isolated;
	struct spa_list waits, streams;
	atomic_bool broken;
	rl_changed changed;
	void *user;
};

struct rl_stream {
	struct spa_list link;
	struct rl_pw *pw;
	struct pw_stream *stream;
	struct spa_hook listener;
	rl_data data;
	rl_state state;
	void *user;
	uint32_t channels, rate, sink;
	bool playback;
	bool private_capture;
};

static char *copy(const char *text) { return text ? strdup(text) : NULL; }
static void replace(char **slot, const char *text)
{
	if (text) {
		free(*slot);
		*slot = strdup(text);
	}
}
static void tell(struct rl_pw *pw)
{
	if (pw->changed)
		pw->changed(pw->user);
}

static struct client *client_by_id(struct rl_pw *pw, uint32_t id)
{
	struct client *client;
	spa_list_for_each(client, &pw->clients, link)
		if (client->id == id)
			return client;
	return NULL;
}

static bool endpoint(const char *class)
{
	return class && (!strncmp(class, "Audio/Sink", 10) ||
			 !strncmp(class, "Audio/Source", 12) || !strcmp(class, "Audio/Duplex"));
}

static void read_node(struct node *node, const struct spa_dict *props)
{
	const char *text;
	if (!props)
		return;
	const char *class = spa_dict_lookup(props, PW_KEY_MEDIA_CLASS);
	const char *name = spa_dict_lookup(props, PW_KEY_NODE_NAME);
	if ((endpoint(node->class) || endpoint(class)) &&
	    ((class && (!node->class || strcmp(node->class, class))) ||
	     (name && (!node->name || strcmp(node->name, name)))))
		atomic_fetch_add(&node->pw->topology, 1);
	replace(&node->name, name);
	replace(&node->description, spa_dict_lookup(props, PW_KEY_NODE_DESCRIPTION));
	replace(&node->class, class);
	replace(&node->position, spa_dict_lookup(props, "audio.position"));
	replace(&node->binary, spa_dict_lookup(props, PW_KEY_APP_PROCESS_BINARY));
	replace(&node->app, spa_dict_lookup(props, PW_KEY_APP_NAME));
	replace(&node->driver, spa_dict_lookup(props, "device.api"));
	if ((text = spa_dict_lookup(props, PW_KEY_OBJECT_SERIAL))) {
		uint64_t serial = strtoull(text, NULL, 10);
		if (node->serial && node->serial != serial && endpoint(node->class))
			atomic_fetch_add(&node->pw->topology, 1);
		node->serial = serial;
	}
	if ((text = spa_dict_lookup(props, PW_KEY_AUDIO_CHANNELS)))
		node->channels = atoi(text);
}
static void node_info(void *data, const struct pw_node_info *info)
{
	struct node *node = data;
	bool running = info->state == PW_NODE_STATE_RUNNING;
	if (info->change_mask & PW_NODE_CHANGE_MASK_PROPS)
		read_node(node, info->props);
	node->running = running;
	tell(node->pw);
}
static const struct pw_node_events node_events = {
	PW_VERSION_NODE_EVENTS,
	.info = node_info,
};
static void client_info(void *data, const struct pw_client_info *info)
{
	struct client *client = data;
	const char *text;
	if (!info->props)
		return;
	// application.process.id is an application hint. Only the protocol's peer
	// credentials can authorize a private game stream.
	if ((text = spa_dict_lookup(info->props, PW_KEY_SEC_PID)))
		client->sec_pid = strtoul(text, NULL, 10);
	text = spa_dict_lookup(info->props, "pulse.server.type");
	client->pulse = text && !strcmp(text, "unix");
	if ((text = spa_dict_lookup(info->props, PW_KEY_APP_PROCESS_ID)))
		client->pid = atoi(text);
	replace(&client->binary, spa_dict_lookup(info->props, PW_KEY_APP_PROCESS_BINARY));
	tell(client->pw);
}
static const struct pw_client_events client_events = {
	PW_VERSION_CLIENT_EVENTS,
	.info = client_info,
};

static char *json_name(const char *value)
{
	// {"name":"..."}; node names hold no escapes.
	const char *start = value ? strstr(value, "\"name\"") : NULL, *end;
	if (!start || !(start = strchr(start + 6, ':')) || !(start = strchr(start, '"')))
		return NULL;
	if (!(end = strchr(++start, '"')))
		return NULL;
	return strndup(start, end - start);
}
static void stream_target(struct node *node, const char *type, const char *value)
{
	free(node->target);
	free(node->target_type);
	node->target = copy(value);
	node->target_type = value ? copy(type) : NULL;
	node->target_revision++;
}

static int metadata_property(void *data, uint32_t subject, const char *key, const char *type,
			     const char *value)
{
	static const char *const keys[4] = {
		"default.audio.sink", "default.audio.source",
		"default.configured.audio.sink", "default.configured.audio.source",
	};
	struct rl_pw *pw = data;
	if (subject != PW_ID_CORE) {
		if (!key || !strcmp(key, "target.object")) {
			struct node *node;
			spa_list_for_each(node, &pw->nodes, link)
				if (node->id == subject) {
					stream_target(node, type, key ? value : NULL);
					tell(pw);
					break;
				}
		}
		return 0;
	}
	for (int i = 0; i < 4; i++) {
		if (!key || !strcmp(key, keys[i])) {
			char *name = key ? json_name(value) : NULL;
			if ((name || pw->defaults[i]) &&
			    (!name || !pw->defaults[i] || strcmp(name, pw->defaults[i])))
				atomic_fetch_add(&pw->topology, 1);
			free(pw->defaults[i]);
			pw->defaults[i] = name;
			if (i == 0)
				atomic_store(&pw->game_is_default, game_sink(pw->defaults[i]));
		}
	}
	tell(pw);
	return 0;
}
static const struct pw_metadata_events metadata_events = {
	PW_VERSION_METADATA_EVENTS,
	.property = metadata_property,
};

static void global(void *data, uint32_t id, uint32_t permissions, const char *type,
		   uint32_t version, const struct spa_dict *props)
{
	struct rl_pw *pw = data;
	(void)permissions;
	(void)version;
	if (!strcmp(type, PW_TYPE_INTERFACE_Node)) {
		struct node *node = calloc(1, sizeof(*node));
		node->id = id;
		const char *client = props ? spa_dict_lookup(props, PW_KEY_CLIENT_ID) : NULL;
		node->client_id = client ? strtoul(client, NULL, 10) : PW_ID_ANY;
		node->pw = pw;
		read_node(node, props);
		node->proxy = pw_registry_bind(pw->registry, id, type, PW_VERSION_NODE, 0);
		if (node->proxy)
			pw_node_add_listener(node->proxy, &node->listener, &node_events, node);
		spa_list_append(&pw->nodes, &node->link);
	} else if (!strcmp(type, PW_TYPE_INTERFACE_Client)) {
		struct client *client = calloc(1, sizeof(*client));
		client->id = id;
		client->pw = pw;
		client->proxy = pw_registry_bind(pw->registry, id, type, PW_VERSION_CLIENT, 0);
		if (client->proxy)
			pw_client_add_listener(client->proxy, &client->listener, &client_events, client);
		spa_list_append(&pw->clients, &client->link);
	} else if (!strcmp(type, PW_TYPE_INTERFACE_Metadata) && props) {
		const char *name = spa_dict_lookup(props, PW_KEY_METADATA_NAME);
		if (name && !strcmp(name, "default")) {
			atomic_fetch_add(&pw->topology, 1);
			if (pw->metadata)
				return;
			pw->metadata = pw_registry_bind(pw->registry, id, type, PW_VERSION_METADATA, 0);
			pw->metadata_id = id;
			if (pw->metadata)
				pw_metadata_add_listener(pw->metadata, &pw->metadata_listener,
							 &metadata_events, pw);
		}
	}
}
static void free_node(struct node *node)
{
	spa_list_remove(&node->link);
	if (node->proxy) {
		spa_hook_remove(&node->listener);
		pw_proxy_destroy((struct pw_proxy *)node->proxy);
	}
	free(node->name);
	free(node->description);
	free(node->class);
	free(node->position);
	free(node->binary);
	free(node->app);
	free(node->driver);
	free(node->target);
	free(node->target_type);
	free(node);
}
static void free_client(struct client *client)
{
	spa_list_remove(&client->link);
	if (client->proxy) {
		spa_hook_remove(&client->listener);
		pw_proxy_destroy((struct pw_proxy *)client->proxy);
	}
	free(client->binary);
	free(client);
}
static void drop_metadata(struct rl_pw *pw)
{
	if (pw->metadata) {
		atomic_fetch_add(&pw->topology, 1);
		spa_hook_remove(&pw->metadata_listener);
		pw_proxy_destroy((struct pw_proxy *)pw->metadata);
		pw->metadata = NULL;
		pw->metadata_generation++;
		for (int i = 0; i < 4; i++) {
			free(pw->defaults[i]);
			pw->defaults[i] = NULL;
		}
		struct node *node;
		spa_list_for_each(node, &pw->nodes, link)
			stream_target(node, NULL, NULL);
	}
}
static void global_remove(void *data, uint32_t id)
{
	struct rl_pw *pw = data;
	struct node *node;
	struct client *client;
	struct rl_stream *stream;
	// The session manager links such a stream to the default output next, whose sound may
	// not be meant for the client. Which sink follows is the audio route's decision.
	spa_list_for_each(stream, &pw->streams, link)
		if (stream->sink == id)
			stream->state(stream->user, PW_STREAM_STATE_ERROR, "the audio output went away");
	spa_list_for_each(node, &pw->nodes, link)
		if (node->id == id) {
			if (endpoint(node->class))
				atomic_fetch_add(&pw->topology, 1);
			free_node(node);
			tell(pw);
			return;
		}
	if ((client = client_by_id(pw, id)))
		free_client(client);
	else if (pw->metadata && pw->metadata_id == id) {
		drop_metadata(pw);
		tell(pw);
	}
}
static const struct pw_registry_events registry_events = {
	PW_VERSION_REGISTRY_EVENTS,
	.global = global,
	.global_remove = global_remove,
};
static void core_info(void *data, const struct pw_core_info *info)
{
	struct rl_pw *pw = data;
	if (pw->cookie != info->cookie)
		atomic_fetch_add(&pw->topology, 1);
	pw->cookie = info->cookie;
}
// Waits release the loop lock. Keep each sync until its own caller wakes.
struct sync_wait {
	struct spa_list link;
	int seq;
	bool done;
};
static void core_done(void *data, uint32_t id, int seq)
{
	struct rl_pw *pw = data;
	if (id == PW_ID_CORE) {
		struct sync_wait *wait;
		spa_list_for_each(wait, &pw->waits, link)
			if (wait->seq == seq)
				wait->done = true;
		pw_thread_loop_signal(pw->loop, false);
	}
}
static void core_error(void *data, uint32_t id, int seq, int res, const char *message)
{
	struct rl_pw *pw = data;
	(void)seq;
	(void)message;
	if (id == PW_ID_CORE && res == -EPIPE) {
		pw->broken = true;
		tell(pw);
		pw_thread_loop_signal(pw->loop, false);
	}
}
static const struct pw_core_events core_events = {
	PW_VERSION_CORE_EVENTS,
	.info = core_info,
	.done = core_done,
	.error = core_error,
};

// Waits, with the loop locked, until the server handled everything sent so far.
static int round_trip(struct rl_pw *pw)
{
	if (pw->broken)
		return -EPIPE;
	struct timespec deadline;
	int result = pw_thread_loop_get_time(pw->loop, &deadline, 2 * SPA_NSEC_PER_SEC);
	if (result < 0)
		return result;
	struct sync_wait wait = { .seq = pw_core_sync(pw->core, PW_ID_CORE, 0) };
	if (wait.seq < 0)
		return wait.seq;
	spa_list_append(&pw->waits, &wait.link);
	while (!wait.done && !pw->broken && !result)
		result = pw_thread_loop_timed_wait_full(pw->loop, &deadline);
	spa_list_remove(&wait.link);
	return pw->broken ? -EPIPE : result;
}

void rl_pw_close(struct rl_pw *pw);
struct rl_pw *rl_pw_open(rl_changed changed, void *user, int *error, int fd)
{
	static pthread_once_t once = PTHREAD_ONCE_INIT;
	extern void rl_pw_init_once(void);
	pthread_once(&once, rl_pw_init_once);
	struct rl_pw *pw = calloc(1, sizeof(*pw));
	spa_list_init(&pw->nodes);
	spa_list_init(&pw->clients);
	atomic_init(&pw->game_is_default, false);
	atomic_init(&pw->topology, 0);
	pw->isolated = fd >= 0;
	spa_list_init(&pw->waits);
	spa_list_init(&pw->streams);
	pw->loop = pw_thread_loop_new("rubylight-audio", NULL);
	pw->context = pw_context_new(pw_thread_loop_get_loop(pw->loop), NULL, 0);
	if (!pw->context || pw_thread_loop_start(pw->loop) < 0) {
		*error = -errno;
		if (fd >= 0)
			close(fd);
		rl_pw_close(pw);
		return NULL;
	}
	pw_thread_loop_lock(pw->loop);
	struct pw_properties *props =
		pw_properties_new(PW_KEY_APP_NAME, "Rubylight", PW_KEY_APP_ICON_NAME, "rubylight", NULL);
	pw->core = fd >= 0 ? pw_context_connect_fd(pw->context, fd, props, 0)
			   : pw_context_connect(pw->context, props, 0);
	if (!pw->core) {
		*error = -errno;
		pw_thread_loop_unlock(pw->loop);
		rl_pw_close(pw);
		return NULL;
	}
	pw_core_add_listener(pw->core, &pw->core_listener, &core_events, pw);
	pw->registry = pw_core_get_registry(pw->core, PW_VERSION_REGISTRY, 0);
	pw_registry_add_listener(pw->registry, &pw->registry_listener, &registry_events, pw);
	// The first trip brings the objects, the second what was bound for them.
	*error = round_trip(pw);
	if (!*error)
		*error = round_trip(pw);
	pw->changed = changed;
	pw->user = user;
	pw_thread_loop_unlock(pw->loop);
	if (*error) {
		rl_pw_close(pw);
		return NULL;
	}
	return pw;
}
void rl_pw_init_once(void) { pw_init(NULL, NULL); }

void rl_pw_close(struct rl_pw *pw)
{
	struct node *node, *next_node;
	struct client *client, *next_client;
	if (pw->loop)
		pw_thread_loop_stop(pw->loop);
	spa_list_for_each_safe(node, next_node, &pw->nodes, link) free_node(node);
	spa_list_for_each_safe(client, next_client, &pw->clients, link) free_client(client);
	drop_metadata(pw);
	if (pw->registry)
		pw_proxy_destroy((struct pw_proxy *)pw->registry);
	if (pw->core)
		pw_core_disconnect(pw->core);
	if (pw->context)
		pw_context_destroy(pw->context);
	if (pw->loop)
		pw_thread_loop_destroy(pw->loop);
	free(pw);
}
int rl_pw_broken(struct rl_pw *pw) { return pw->broken; }
uint64_t rl_pw_topology(struct rl_pw *pw) { return atomic_load(&pw->topology); }
uint32_t rl_pw_cookie(struct rl_pw *pw)
{
	pw_thread_loop_lock(pw->loop);
	uint32_t cookie = pw->cookie;
	pw_thread_loop_unlock(pw->loop);
	return cookie;
}

// Pin the video endpoint on the very connection holding the game's private audio sink.
// The producer may have announced its ID before our registry received its client info.
uint64_t rl_pw_game_video(struct rl_pw *pw, uint32_t id, uint32_t pid, uint32_t *cookie)
{
	uint64_t serial = 0;
	struct node *node;
	pw_thread_loop_lock(pw->loop);
	if (!pw->broken && pid != 0) {
		spa_list_for_each(node, &pw->nodes, link) {
			if (node->id != id)
				continue;
			struct client *owner = client_by_id(pw, node->client_id);
			if (owner && owner->sec_pid == pid) {
				*cookie = pw->cookie;
				serial = node->serial;
			}
			break;
		}
	}
	pw_thread_loop_unlock(pw->loop);
	return serial;
}

struct rl_node {
	uint32_t id;
	uint64_t serial;
	uint32_t pid, pulse_server;
	uint32_t channels;
	int32_t running;
	const char *name, *description, *class, *position, *binary, *app, *driver;
	const char *target, *target_type;
	uint64_t target_revision;
};
void rl_pw_nodes(struct rl_pw *pw, void (*each)(void *user, const struct rl_node *node), void *user)
{
	struct node *node;
	pw_thread_loop_lock(pw->loop);
	spa_list_for_each(node, &pw->nodes, link) {
		// Native streams belong to the authenticated client, regardless of
		// application.process.id on individual nodes. A local Pulse server
		// forwards the program's identity separately from its own.
		struct client *owner = client_by_id(pw, node->client_id);
		struct rl_node out = {
			.id = node->id,
			.serial = node->serial,
			.pid = owner && owner->sec_pid && owner->pulse && owner->pid > 0 ? (uint32_t)owner->pid : owner ? owner->sec_pid : 0,
			.pulse_server = owner && owner->pulse ? owner->sec_pid : 0,
			.channels = node->channels,
			.running = node->running,
			.name = node->name,
			.description = node->description,
			.class = node->class,
			.position = node->position,
			.binary = node->binary ? node->binary : owner ? owner->binary : NULL,
			.app = node->app,
			.driver = node->driver,
			.target = node->target,
			.target_type = node->target_type,
			.target_revision = node->target_revision,
		};
		each(user, &out);
	}
	pw_thread_loop_unlock(pw->loop);
}
// which: 0 sink, 1 source, 2 configured sink, 3 configured source. The caller frees the text.
char *rl_pw_default(struct rl_pw *pw, int which)
{
	pw_thread_loop_lock(pw->loop);
	char *name = copy(pw->defaults[which]);
	pw_thread_loop_unlock(pw->loop);
	return name;
}
// Whether there is a session manager, which keeps the default devices and takes them along.
int rl_pw_has_defaults(struct rl_pw *pw)
{
	pw_thread_loop_lock(pw->loop);
	int has = pw->metadata != NULL;
	pw_thread_loop_unlock(pw->loop);
	return has;
}
// A missing configured choice is legitimate only in a complete snapshot.
int rl_pw_restore_needed(uint64_t before, uint64_t after, const char *current,
                         const char *configured, const char *applied)
{
	if (before != after || (!current && !configured))
		return -EAGAIN;
	return configured && !strcmp(configured, applied);
}

// Synchronize the initial metadata events, then compare and enqueue under
// one lock. A round trip drops the lock and can outlive the session manager.
int rl_pw_restore_default(struct rl_pw *pw, int source, const char *applied, const char *value)
{
	pw_thread_loop_lock(pw->loop);
	uint64_t generation = pw->metadata_generation;
	int result = pw->metadata ? round_trip(pw) : -EAGAIN;
	if (!result)
		result = rl_pw_restore_needed(generation, pw->metadata_generation,
		                              pw->defaults[source], pw->defaults[source + 2], applied);
	if (result > 0) {
		const char *key = source ? "default.configured.audio.source" : "default.configured.audio.sink";
		result = pw_metadata_set_property(pw->metadata, PW_ID_CORE, key,
		                                  value ? "Spa:String:JSON" : NULL, value);
		if (result >= 0)
			result = round_trip(pw);
		if (!result && generation != pw->metadata_generation)
			result = -EAGAIN;
	}
	pw_thread_loop_unlock(pw->loop);
	return result;
}
// Enqueue only if no new user choice or recycled node displaced the snapshot.
int rl_pw_set_metadata(struct rl_pw *pw, uint32_t subject, uint64_t serial, uint64_t target_revision,
		       const char *key, const char *type, const char *value)
{
	int result = -ENOENT;
	pw_thread_loop_lock(pw->loop);
	bool valid = subject == PW_ID_CORE && serial == 0;
	if (!valid && serial != 0) {
		struct node *node;
		spa_list_for_each(node, &pw->nodes, link) {
			if (node->id == subject && node->serial == serial) {
				valid = node->target_revision == target_revision;
				if (!valid)
					result = -EAGAIN;
				break;
			}
		}
	}
	if (valid && pw->metadata)
		result = pw_metadata_set_property(pw->metadata, subject, key, type, value);
	pw_thread_loop_unlock(pw->loop);
	return result;
}
int rl_pw_sync(struct rl_pw *pw)
{
	pw_thread_loop_lock(pw->loop);
	int result = round_trip(pw);
	pw_thread_loop_unlock(pw->loop);
	return result;
}

struct sink_error {
	struct rl_pw *pw;
	int result;
};
static void sink_failed(void *data, int seq, int res, const char *message)
{
	struct sink_error *error = data;
	(void)seq;
	(void)message;
	error->result = res;
}
static const struct pw_proxy_events sink_events = {
	PW_VERSION_PROXY_EVENTS,
	.error = sink_failed,
};
// A null sink that lives as long as the returned proxy or this connection. While it plays, its
// graph runs `quantum` frames per cycle, whatever the programs on it ask for.
struct pw_proxy *rl_pw_create_sink(struct rl_pw *pw, const char *name, const char *description,
				   uint32_t channels, const char *position, uint32_t rate,
				   uint32_t quantum, uint32_t *id, int *error)
{
	char channel_text[16], rate_text[16], quantum_text[16];
	struct sink_error failed = { .pw = pw };
	struct spa_hook listener;
	snprintf(channel_text, sizeof(channel_text), "%u", channels);
	snprintf(rate_text, sizeof(rate_text), "%u", rate);
	snprintf(quantum_text, sizeof(quantum_text), "%u", quantum);
	pw_thread_loop_lock(pw->loop);
	struct pw_properties *props = pw_properties_new(
		PW_KEY_FACTORY_NAME, "support.null-audio-sink",
		PW_KEY_NODE_NAME, name,
		PW_KEY_NODE_DESCRIPTION, description,
		PW_KEY_MEDIA_CLASS, "Audio/Sink",
		PW_KEY_NODE_VIRTUAL, "true",
		PW_KEY_AUDIO_CHANNELS, channel_text,
		"audio.position", position,
		PW_KEY_AUDIO_RATE, rate_text,
		"node.force-quantum", quantum_text,
		"monitor.channel-volumes", "true",
		"priority.session", "0",
		"priority.driver", "2000",
		NULL);
	if (game_sink(name)) {
		// Leave WirePlumber's dummy output in place on a PC without speakers.
		pw_properties_set(props, "wireplumber.is-fallback", "true");
		pw_properties_set(props, PW_KEY_PRIORITY_SESSION, "-10000");
	}
	struct pw_proxy *proxy = pw_core_create_object(pw->core, "adapter", PW_TYPE_INTERFACE_Node,
						       PW_VERSION_NODE, &props->dict, 0);
	pw_properties_free(props);
	if (!proxy) {
		*error = -errno;
	} else {
		spa_zero(listener);
		pw_proxy_add_listener(proxy, &listener, &sink_events, &failed);
		*error = round_trip(pw);
		if (!*error)
			*error = round_trip(pw);
		if (!*error)
			*error = failed.result;
		spa_hook_remove(&listener);
		if (*error) {
			pw_proxy_destroy(proxy);
			proxy = NULL;
		} else
			*id = pw_proxy_get_bound_id(proxy);
	}
	pw_thread_loop_unlock(pw->loop);
	return proxy;
}
void rl_pw_destroy_proxy(struct rl_pw *pw, struct pw_proxy *proxy)
{
	pw_thread_loop_lock(pw->loop);
	pw_proxy_destroy(proxy);
	round_trip(pw);
	pw_thread_loop_unlock(pw->loop);
}

// Only the Work graph has a fixed clock and needs the device timestamp on
// the wire. Keep the driver's monotonic timestamp, including positive graph
// delay and the portion still buffered. Never re-date an undated packet.
static uint64_t first_sample(struct rl_stream *s, uint32_t frames)
{
	struct pw_time t = { 0 };
	if (!s->rate || pw_stream_get_time_n(s->stream, &t, sizeof(t)) < 0 || t.now <= 0 ||
	    t.rate.num != 1 || t.rate.denom != s->rate || t.delay > s->rate ||
	    t.buffered > s->rate || t.queued > s->rate)
		return 0;
	uint64_t count = (uint64_t)frames + t.buffered + t.queued + SPA_MAX(t.delay, 0);
	uint64_t duration = (count * SPA_NSEC_PER_SEC + s->rate - 1) / s->rate;
	return (uint64_t)t.now > duration ? t.now - duration : 0;
}

static void stream_process(void *data)
{
	struct rl_stream *stream = data;
	struct pw_buffer *buffer = pw_stream_dequeue_buffer(stream->stream);
	if (!buffer)
		return;
	struct spa_data *plane = &buffer->buffer->datas[0];
	uint32_t stride = stream->channels * sizeof(float);
	// If a user directs the desktop to this sink, stop even before Rust's
	// endpoint watcher has time to tear down the stream and show its warning.
	if (plane->data && !(stream->private_capture && atomic_load(&stream->pw->game_is_default))) {
		if (stream->playback) {
			uint32_t frames = plane->maxsize / stride;
#if PW_CHECK_VERSION(0, 3, 49)
			if (buffer->requested)
				frames = SPA_MIN(frames, buffer->requested);
#endif
			stream->data(stream->user, plane->data, frames, stream->channels, 0);
			plane->chunk->offset = 0;
			plane->chunk->stride = stride;
			plane->chunk->size = frames * stride;
		} else {
			uint32_t offset = SPA_MIN(plane->chunk->offset, plane->maxsize);
			uint32_t size = SPA_MIN(plane->chunk->size, plane->maxsize - offset);
			if (size >= stride)
				stream->data(stream->user, SPA_PTROFF(plane->data, offset, float),
					     size / stride, stream->channels,
					     stream->pw->isolated ? first_sample(stream, size / stride) : 0);
		}
	}
	pw_stream_queue_buffer(stream->stream, buffer);
}
static void stream_changed(void *data, enum pw_stream_state old, enum pw_stream_state state,
			   const char *error)
{
	struct rl_stream *stream = data;
	(void)old;
	stream->state(stream->user, state, error);
	pw_thread_loop_signal(stream->pw->loop, false);
}
static const struct pw_stream_events stream_events = {
	PW_VERSION_STREAM_EVENTS,
	.state_changed = stream_changed,
	.process = stream_process,
};

static uint32_t sink_id(struct rl_pw *pw, const char *name)
{
	struct node *node;
	spa_list_for_each(node, &pw->nodes, link)
		if (name && node->name && node->class && !strcmp(node->name, name) &&
		    (!strcmp(node->class, "Audio/Sink") || !strcmp(node->class, "Audio/Duplex")))
			return node->id;
	return PW_ID_ANY;
}

// Opens a stream of interleaved 32-bit float samples.
//   kind 0: capture what plays on the sink `target`, until that sink goes away
//   kind 1: play to the sink `target`
//   kind 2: a virtual microphone other programs record from; `target` is its node name
//   kind 3: capture what one program's output stream plays; `target` is its serial
//   kind 4: a private sink's monitor, pinned to its object serial
struct rl_stream *rl_pw_stream(struct rl_pw *pw, int kind, const char *target, const char *name,
			       uint32_t rate, uint32_t channels, const uint32_t *positions,
			       uint32_t latency_frames, int64_t timeout_ns, rl_data data, rl_state state, void *user,
			       int *error)
{
	struct timespec deadline;
	*error = pw_thread_loop_get_time(pw->loop, &deadline, timeout_ns);
	if (*error < 0)
		return NULL;
	uint8_t pod[1024];
	struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(pod, sizeof(pod));
	const struct spa_pod *params[1];
	struct spa_audio_info_raw info = {
		.format = SPA_AUDIO_FORMAT_F32,
		.rate = rate,
		.channels = channels,
	};
	if (channels == 0 || channels > MAX_CHANNELS) {
		*error = -EINVAL;
		return NULL;
	}
	for (uint32_t i = 0; i < channels; i++)
		info.position[i] = positions[i];
	params[0] = spa_format_audio_raw_build(&builder, SPA_PARAM_EnumFormat, &info);

	struct rl_stream *stream = calloc(1, sizeof(*stream));
	stream->pw = pw;
	stream->data = data;
	stream->state = state;
	stream->user = user;
	stream->channels = channels;
	stream->rate = rate;
	stream->playback = kind == 1 || kind == 2;
	stream->private_capture = kind == 4;
	struct pw_properties *props = pw_properties_new(
		PW_KEY_MEDIA_TYPE, "Audio",
		PW_KEY_MEDIA_CATEGORY, stream->playback ? "Playback" : "Capture",
		PW_KEY_MEDIA_ROLE, "Game",
		PW_KEY_NODE_NAME, name,
		PW_KEY_NODE_DESCRIPTION, name,
		"channelmix.upmix", "false",
		"node.dont-reconnect", kind == 1 || kind == 3 ? "true" : "false",
		NULL);
	pw_properties_setf(props, PW_KEY_NODE_LATENCY, "%u/%u", latency_frames, rate);
	if (kind == 0 || kind == 4)
		pw_properties_set(props, PW_KEY_STREAM_CAPTURE_SINK, "true");
	if (kind == 0 || kind == 3 || kind == 4) {
		pw_properties_set(props, "node.dont-fallback", "true");
		pw_properties_set(props, "node.dont-move", "true");
		pw_properties_set(props, PW_KEY_NODE_DONT_RECONNECT, "true");
	}
	if (kind == 2) {
		pw_properties_set(props, PW_KEY_NODE_NAME, target);
		// This stream produces samples directly. Audio/Source/Virtual makes
		// WirePlumber look for a monitor on a sink and leaves it unlinked.
		pw_properties_set(props, PW_KEY_MEDIA_CLASS, "Audio/Source");
		pw_properties_set(props, PW_KEY_NODE_VIRTUAL, "true");
		// In the Work graph WirePlumber 0.4 may otherwise prefer the
		// sink's monitor when the two candidates have equal priority.
		if (pw->isolated)
			pw_properties_set(props, PW_KEY_PRIORITY_SESSION, "1000");
	} else if (target) {
		pw_properties_set(props, PW_KEY_TARGET_OBJECT, target);
	}
	pw_thread_loop_lock(pw->loop);
	stream->sink = kind == 0 ? sink_id(pw, target) : PW_ID_ANY;
	if (kind == 0 && stream->sink == PW_ID_ANY) {
		pw_properties_free(props);
		errno = ENOENT;
	} else {
		stream->stream = pw_stream_new(pw->core, name, props);
	}
	if (!stream->stream) {
		*error = -errno;
		pw_thread_loop_unlock(pw->loop);
		free(stream);
		return NULL;
	}
	spa_list_append(&pw->streams, &stream->link);
	pw_stream_add_listener(stream->stream, &stream->listener, &stream_events, stream);
	enum pw_stream_flags flags = PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_RT_PROCESS;
	if (kind != 2)
		flags |= PW_STREAM_FLAG_AUTOCONNECT;
	if (kind == 0 || kind == 3 || kind == 4)
		flags |= PW_STREAM_FLAG_DONT_RECONNECT;
	*error = pw_stream_connect(stream->stream,
				   stream->playback ? PW_DIRECTION_OUTPUT : PW_DIRECTION_INPUT,
				   PW_ID_ANY, flags, params, 1);
	while (!*error) {
		const char *message = NULL;
		enum pw_stream_state now = pw_stream_get_state(stream->stream, &message);
		if (now == PW_STREAM_STATE_ERROR)
			*error = -ENODEV;
		// Paused is as far as a virtual microphone nobody records from gets.
		else if (now >= PW_STREAM_STATE_PAUSED)
			break;
		else if (pw->broken)
			*error = -EPIPE;
		else
			*error = pw_thread_loop_timed_wait_full(pw->loop, &deadline);
	}
	pw_thread_loop_unlock(pw->loop);
	if (*error) {
		extern void rl_pw_stream_close(struct rl_stream *);
		rl_pw_stream_close(stream);
		return NULL;
	}
	return stream;
}
void rl_pw_stream_close(struct rl_stream *stream)
{
	pw_thread_loop_lock(stream->pw->loop);
	spa_list_remove(&stream->link);
	spa_hook_remove(&stream->listener);
	pw_stream_destroy(stream->stream);
	pw_thread_loop_unlock(stream->pw->loop);
	free(stream);
}
