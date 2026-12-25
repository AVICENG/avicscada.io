#include "telemetry_publisher.h"

#include "avic_worker_data_v1.h"
#include "avic_worker_uds_client.h"
#include "telemetry_batch.h"

#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_BINDINGS 4096u
#ifdef _WIN32
#define MAX_ENDPOINT 240u
#else
#define MAX_ENDPOINT 100u
#endif
#define MAX_POINT_ID 128u
#define RETRY_ATTEMPTS 3u
#define RETRY_INITIAL_BACKOFF_MS 25u
#define RETRY_MAX_BACKOFF_MS 100u
#define RETRY_TOTAL_DEADLINE_MS 500u

typedef struct {
    uint32_t device_instance;
    uint32_t object_type;
    uint32_t object_instance;
    uint32_t property_id;
    uint32_t array_index;
    char point_id[MAX_POINT_ID + 1u];
} point_binding;

typedef struct {
    uint32_t device_instance;
    uint32_t object_type;
    uint32_t object_instance;
    uint32_t status_flags;
} object_status_cache;

struct avic_bacnet_telemetry_publisher {
    avic_worker_uds_config transport;
    char endpoint[MAX_ENDPOINT + 1u];
#ifdef _WIN32
    char server_sid[184];
#else
    uid_t server_uid;
    gid_t server_gid;
#endif
    char worker_id[AVIC_WORKER_ID_CAPACITY];
    uint64_t generation;
    uint64_t worker_epoch;
    uint64_t next_sequence;
    point_binding *bindings;
    size_t binding_count;
    object_status_cache status_cache[MAX_BINDINGS];
    size_t status_cache_count;
};

static int exact_keys(json_t *object, const char *const *keys, size_t count)
{
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach(object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < count; ++i) {
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

static int read_u32(json_t *object, const char *key, uint32_t *out)
{
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value)) return 0;
    json_int_t number = json_integer_value(value);
    if (number < 0 || (uint64_t)number > UINT32_MAX) return 0;
    *out = (uint32_t)number;
    return 1;
}

static int read_positive_u32(json_t *object, const char *key, uint32_t *out)
{
    return read_u32(object, key, out) && *out > 0;
}

static int valid_text(const char *value, size_t maximum)
{
    if (!value || !*value || strlen(value) > maximum) return 0;
    for (const unsigned char *p = (const unsigned char *)value; *p; ++p) {
        if (*p < 0x20u || *p == 0x7fu) return 0;
    }
    return 1;
}

static int parse_binding(json_t *value, point_binding *binding)
{
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance", "property_id", "array_index", "point_id"
    };
    uint32_t array_index = UINT32_MAX;
    const char *point_id;
    if (!exact_keys(value, allowed, sizeof(allowed) / sizeof(allowed[0]))
        || !read_u32(value, "device_instance", &binding->device_instance)
        || binding->device_instance > 4194302u
        || !read_u32(value, "object_type", &binding->object_type)
        || !read_u32(value, "object_instance", &binding->object_instance)
        || !read_u32(value, "property_id", &binding->property_id)) return 0;
    if (json_object_get(value, "array_index")
        && !read_u32(value, "array_index", &array_index)) return 0;
    point_id = json_string_value(json_object_get(value, "point_id"));
    if (!valid_text(point_id, MAX_POINT_ID)) return 0;
    memcpy(binding->point_id, point_id, strlen(point_id) + 1u);
    binding->array_index = array_index;
    return 1;
}

int avic_bacnet_telemetry_publisher_configure(
    avic_bacnet_telemetry_publisher **publisher_out,
    json_t *worker_config,
    const char *worker_id,
    uint64_t generation)
{
    static const char *const data_plane_keys[] = {
        "endpoint", "expected_server_pid", "connect_timeout_ms", "io_timeout_ms",
        "worker_id", "generation", "runtime_generation", "epoch", "session_id",
#ifdef _WIN32
        "expected_server_sid"
#else
        "expected_server_uid", "expected_server_gid"
#endif
    };
    static const char *const root_keys[] = {
        "protocol", "host", "port", "local_port", "network_number",
        "device_instance", "timeout_ms", "data_plane", "point_bindings",
        "ports", "ip_port_id", "router_entry_lifetime_ms",
        "serial_port", "baud_rate", "node_role", "station_mac",
        "max_master", "max_info_frames", "data_bits", "stop_bits",
        "parity", "direction_control"
    };
    json_t *data_plane;
    json_t *bindings;
    const char *endpoint;
    uint32_t server_pid, connect_timeout, io_timeout;
    uint64_t descriptor_generation;
    uint64_t descriptor_epoch;
    const char *descriptor_worker_id;
    avic_bacnet_telemetry_publisher *publisher;
    if (!publisher_out || !json_is_object(worker_config) || !valid_text(worker_id, 36)
        || generation == 0 || strlen(worker_id) >= AVIC_WORKER_ID_CAPACITY) return -1;
    *publisher_out = NULL;
    if (!json_object_get(worker_config, "data_plane")
        && !json_object_get(worker_config, "point_bindings")) return 0;
    if (!exact_keys(worker_config, root_keys, sizeof(root_keys) / sizeof(root_keys[0])))
        return -1;
    data_plane = json_object_get(worker_config, "data_plane");
    bindings = json_object_get(worker_config, "point_bindings");
    if (!exact_keys(data_plane, data_plane_keys,
            sizeof(data_plane_keys) / sizeof(data_plane_keys[0]))
        || !json_is_array(bindings) || json_array_size(bindings) == 0
        || json_array_size(bindings) > MAX_BINDINGS) return -1;
    endpoint = json_string_value(json_object_get(data_plane, "endpoint"));
    if (!valid_text(endpoint, MAX_ENDPOINT)
        || !read_positive_u32(data_plane, "expected_server_pid", &server_pid)
        || !read_positive_u32(data_plane, "connect_timeout_ms", &connect_timeout)
        || connect_timeout > 60000u
        || !read_positive_u32(data_plane, "io_timeout_ms", &io_timeout)
        || io_timeout > 60000u) return -1;
    descriptor_worker_id = json_string_value(json_object_get(data_plane, "worker_id"));
    {
        json_t *generation_value = json_object_get(data_plane, "generation");
        json_t *runtime_generation_value = json_object_get(data_plane, "runtime_generation");
        json_t *epoch_value = json_object_get(data_plane, "epoch");
        const char *session_id = json_string_value(json_object_get(data_plane, "session_id"));
        if (!valid_text(descriptor_worker_id, 36) || strcmp(descriptor_worker_id, worker_id) != 0
            || !json_is_integer(generation_value) || json_integer_value(generation_value) <= 0
            || !json_is_integer(runtime_generation_value) || json_integer_value(runtime_generation_value) <= 0
            || !json_is_integer(epoch_value) || json_integer_value(epoch_value) <= 0
            || json_integer_value(runtime_generation_value) != json_integer_value(epoch_value)
            || !valid_text(session_id, 128))
            return -1;
        descriptor_generation = (uint64_t)json_integer_value(generation_value);
        descriptor_epoch = (uint64_t)json_integer_value(epoch_value);
        if (descriptor_generation != generation) return -1;
    }
#ifndef _WIN32
    if (server_pid > (uint32_t)INT_MAX) return -1;
#endif

    publisher = (avic_bacnet_telemetry_publisher *)calloc(1u, sizeof(*publisher));
    if (!publisher) return -1;
    publisher->bindings = (point_binding *)calloc(json_array_size(bindings), sizeof(point_binding));
    if (!publisher->bindings) { free(publisher); return -1; }
    memcpy(publisher->endpoint, endpoint, strlen(endpoint) + 1u);
    memcpy(publisher->worker_id, worker_id, strlen(worker_id) + 1u);
    publisher->generation = generation;
    publisher->worker_epoch = descriptor_epoch;
    publisher->next_sequence = 1;
    publisher->transport.socket_path = publisher->endpoint;
    publisher->transport.expected_server_pid = (avic_worker_pid_t)server_pid;
    publisher->transport.connect_timeout_ms = connect_timeout;
    publisher->transport.io_timeout_ms = io_timeout;
#ifdef _WIN32
    {
        const char *sid = json_string_value(json_object_get(data_plane, "expected_server_sid"));
        if (!valid_text(sid, sizeof(publisher->server_sid) - 1u)) goto fail;
        memcpy(publisher->server_sid, sid, strlen(sid) + 1u);
        publisher->transport.expected_server_sid = publisher->server_sid;
    }
#else
    {
        uint32_t uid, gid;
        if (!read_u32(data_plane, "expected_server_uid", &uid)
            || !read_u32(data_plane, "expected_server_gid", &gid)) goto fail;
        publisher->server_uid = (uid_t)uid;
        publisher->server_gid = (gid_t)gid;
        if ((uint32_t)publisher->server_uid != uid
            || (uint32_t)publisher->server_gid != gid) goto fail;
        publisher->transport.expected_server_uid = publisher->server_uid;
        publisher->transport.expected_server_gid = publisher->server_gid;
    }
#endif
    for (size_t i = 0; i < json_array_size(bindings); ++i) {
        if (!parse_binding(json_array_get(bindings, i), &publisher->bindings[i])) goto fail;
        for (size_t previous = 0; previous < i; ++previous) {
            const point_binding *a = &publisher->bindings[previous];
            const point_binding *b = &publisher->bindings[i];
            if ((a->device_instance == b->device_instance
                    && a->object_type == b->object_type
                    && a->object_instance == b->object_instance
                    && a->property_id == b->property_id
                    && a->array_index == b->array_index)
                || strcmp(a->point_id, b->point_id) == 0) goto fail;
        }
    }
    publisher->binding_count = json_array_size(bindings);
    *publisher_out = publisher;
    return 1;

fail:
    avic_bacnet_telemetry_publisher_destroy(publisher);
    return -1;
}

static int object_has_binding(
    const avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance)
{
    if (!publisher) return 0;
    for (size_t i = 0; i < publisher->binding_count; ++i) {
        const point_binding *binding = &publisher->bindings[i];
        if (binding->device_instance == device_instance
            && binding->object_type == object_type
            && binding->object_instance == object_instance) return 1;
    }
    return 0;
}

int avic_bacnet_telemetry_remap_device_instance(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t old_instance,
    uint32_t new_instance)
{
    size_t matching_bindings = 0u;
    size_t matching_status = 0u;
    if (!publisher || old_instance > 4194302u ||
        new_instance > 4194302u || old_instance == new_instance) return -1;

    for (size_t i = 0; i < publisher->binding_count; ++i) {
        const point_binding *binding = &publisher->bindings[i];
        if (binding->device_instance == old_instance) {
            matching_bindings += 1u;
        } else if (binding->device_instance == new_instance) {
            return -1;
        }
    }
    for (size_t i = 0; i < publisher->status_cache_count; ++i) {
        const object_status_cache *entry = &publisher->status_cache[i];
        if (entry->device_instance == old_instance) {
            matching_status += 1u;
        } else if (entry->device_instance == new_instance) {
            return -1;
        }
    }
    if (matching_bindings == 0u && matching_status == 0u) return 0;

    for (size_t i = 0; i < publisher->binding_count; ++i) {
        point_binding *binding = &publisher->bindings[i];
        if (binding->device_instance == old_instance)
            binding->device_instance = new_instance;
    }
    for (size_t i = 0; i < publisher->status_cache_count; ++i) {
        object_status_cache *entry = &publisher->status_cache[i];
        if (entry->device_instance == old_instance)
            entry->device_instance = new_instance;
    }
    return 1;
}

int avic_bacnet_telemetry_update_status_flags(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t status_flags)
{
    if (!publisher) return 0;
    if ((status_flags & ~0x0fu) != 0u) return -1;
    if (!object_has_binding(publisher, device_instance, object_type, object_instance))
        return 0;
    for (size_t i = 0; i < publisher->status_cache_count; ++i) {
        object_status_cache *entry = &publisher->status_cache[i];
        if (entry->device_instance == device_instance
            && entry->object_type == object_type
            && entry->object_instance == object_instance) {
            entry->status_flags = status_flags;
            return 1;
        }
    }
    if (publisher->status_cache_count >= MAX_BINDINGS) return -1;
    object_status_cache *entry = &publisher->status_cache[publisher->status_cache_count++];
    entry->device_instance = device_instance;
    entry->object_type = object_type;
    entry->object_instance = object_instance;
    entry->status_flags = status_flags;
    return 1;
}

int avic_bacnet_telemetry_publish_cov_read(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    uint32_t array_index,
    const json_t *typed_value)
{
    if (!publisher) return 2;
    for (size_t i = 0; i < publisher->status_cache_count; ++i) {
        const object_status_cache *entry = &publisher->status_cache[i];
        if (entry->device_instance == device_instance
            && entry->object_type == object_type
            && entry->object_instance == object_instance) {
            return avic_bacnet_telemetry_publish_read(
                publisher, device_instance, object_type, object_instance,
                property_id, array_index, typed_value, entry->status_flags);
        }
    }
    return 0; /* no trusted flags yet: PollList remains the source of truth */
}

int avic_bacnet_telemetry_publish_read(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    uint32_t array_index,
    const json_t *typed_value,
    uint32_t status_flags)
{
    const point_binding *binding = NULL;
    json_t *batch = NULL;
    char *payload = NULL;
    uint8_t *frame = NULL;
    size_t payload_length, frame_length, written = 0;
    uint64_t sequence;
    uint16_t nack_code = 0;
    avic_worker_frame_fields fields;
    avic_worker_retry_policy retry = {
        RETRY_ATTEMPTS, RETRY_INITIAL_BACKOFF_MS,
        RETRY_MAX_BACKOFF_MS, RETRY_TOTAL_DEADLINE_MS
    };
    avic_worker_uds_status status;

    if (!publisher) return 2;
    if (!typed_value) return -1;
    for (size_t i = 0; i < publisher->binding_count; ++i) {
        const point_binding *candidate = &publisher->bindings[i];
        if (candidate->device_instance == device_instance
            && candidate->object_type == object_type
            && candidate->object_instance == object_instance
            && candidate->property_id == property_id
            && candidate->array_index == array_index) {
            binding = candidate;
            break;
        }
    }
    if (!binding) return 0;
    if (avic_bacnet_telemetry_update_status_flags(
            publisher, device_instance, object_type, object_instance,
            status_flags) < 0) return -1;
    if (publisher->next_sequence == 0 || publisher->next_sequence > (uint64_t)INT64_MAX)
        return -1;
    sequence = publisher->next_sequence++;
    batch = avic_bacnet_build_telemetry_batch(
        binding->point_id, typed_value, sequence, 0, status_flags);
    if (!batch) goto fail;
    payload = json_dumps(batch, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!payload) goto fail;
    payload_length = strlen(payload);
    if (payload_length == 0 || payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES) goto fail;
    frame_length = AVIC_WORKER_HEADER_SIZE + payload_length;
    frame = (uint8_t *)malloc(frame_length);
    if (!frame) goto fail;
    memset(&fields, 0, sizeof(fields));
    fields.message_kind = AVIC_WORKER_TELEMETRY_BATCH;
    fields.worker_id = publisher->worker_id;
    fields.station_generation = publisher->generation;
    fields.sequence = sequence;
    fields.correlation_id = sequence;
    if (avic_worker_frame_encode(frame, frame_length, &fields,
            (const uint8_t *)payload, payload_length, &written) != AVIC_WORKER_FRAME_OK
        || written != frame_length) goto fail;
    status = avic_worker_uds_send_telemetry_with_retry(
        &publisher->transport, frame, frame_length, &retry, &nack_code);
    free(frame);
    free(payload);
    json_decref(batch);
    return status == AVIC_WORKER_UDS_OK ? 1 : -1;

fail:
    if (frame) free(frame);
    if (payload) free(payload);
    if (batch) json_decref(batch);
    return -1;
}


/* Rust serializes BacnetServerRpcOutcome as a tagged enum nested in the
 * response's "outcome" field. The APDU service handlers consume the normalized
 * flat form: {"outcome":"ack","encoded_value":...}. Keep this compatibility
 * translation at the single C/Rust transport boundary so every service
 * (Read/Write, RPM/WPM, File, Device and COV) observes the same contract. */
static int flatten_bacnet_server_outcome(json_t **response_io)
{
    json_t *response, *nested, *tag, *normalized;
    const char *tag_value;
    const char *key;
    json_t *value;

    if (!response_io || !json_is_object(*response_io)) return 0;
    response = *response_io;
    nested = json_object_get(response, "outcome");
    if (json_is_string(nested)) return 1; /* legacy flat response */
    if (!json_is_object(nested)) return 0;
    tag = json_object_get(nested, "outcome");
    if (!json_is_string(tag)) return 0;
    tag_value = json_string_value(tag);

    normalized = json_deep_copy(response);
    if (!normalized) return 0;
    json_object_del(normalized, "outcome");
    if (json_object_set_new(normalized, "outcome", json_string(tag_value)) != 0) {
        json_decref(normalized);
        return 0;
    }
    json_object_foreach(nested, key, value) {
        if (strcmp(key, "outcome") == 0) continue;
        /* Never let an outcome payload overwrite authenticated RPC metadata. */
        if (json_object_get(normalized, key) != NULL ||
            json_object_set(normalized, key, value) != 0) {
            json_decref(normalized);
            return 0;
        }
    }

    json_decref(response);
    *response_io = normalized;
    return 1;
}

static int worker_rpc_exchange(
    avic_bacnet_telemetry_publisher *publisher,
    const json_t *request,
    uint16_t request_kind,
    uint16_t response_kind,
    json_t **response_out)
{
    char *payload = NULL;
    uint8_t *frame = NULL;
    uint8_t *reply = NULL;
    size_t payload_length, frame_length, written = 0, reply_length = 0;
    uint64_t sequence;
    avic_worker_frame_fields fields;
    avic_worker_frame_view reply_view;
    json_error_t json_error;
    json_t *response = NULL;
    avic_worker_uds_status status;

    if (!publisher || !json_is_object((json_t *)request) || !response_out)
        return publisher ? -1 : 0;
    *response_out = NULL;
    if (publisher->next_sequence == 0 || publisher->next_sequence > (uint64_t)INT64_MAX)
        return -1;
    sequence = publisher->next_sequence++;
    payload = json_dumps((json_t *)request, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!payload) goto fail;
    payload_length = strlen(payload);
    if (payload_length == 0 || payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES) goto fail;
    frame_length = AVIC_WORKER_HEADER_SIZE + payload_length;
    frame = (uint8_t *)malloc(frame_length);
    reply = (uint8_t *)malloc(AVIC_WORKER_MAX_FRAME_BYTES);
    if (!frame || !reply) goto fail;
    memset(&fields, 0, sizeof(fields));
    fields.message_kind = request_kind;
    fields.worker_id = publisher->worker_id;
    fields.station_generation = publisher->generation;
    fields.sequence = sequence;
    fields.correlation_id = sequence;
    if (avic_worker_frame_encode(frame, frame_length, &fields,
            (const uint8_t *)payload, payload_length, &written) != AVIC_WORKER_FRAME_OK
        || written != frame_length) goto fail;
    status = avic_worker_uds_exchange_rpc(
        &publisher->transport, frame, frame_length, reply,
        AVIC_WORKER_MAX_FRAME_BYTES, &reply_length);
    if (status != AVIC_WORKER_UDS_OK
        || avic_worker_frame_decode(reply, reply_length, &reply_view) != AVIC_WORKER_FRAME_OK
        || reply_view.message_kind != response_kind
        || strcmp(reply_view.worker_id, publisher->worker_id) != 0
        || reply_view.station_generation != publisher->generation
        || reply_view.sequence != sequence
        || reply_view.correlation_id != sequence)
        goto fail;
    response = json_loadb((const char *)reply_view.payload,
                          reply_view.payload_length, JSON_REJECT_DUPLICATES, &json_error);
    if (!json_is_object(response)
        || !json_equal(json_object_get(response, "rpc_id"), json_object_get((json_t *)request, "rpc_id"))
        || !json_equal(json_object_get(response, "station_generation"), json_object_get((json_t *)request, "station_generation"))
        || !json_equal(json_object_get(response, "worker_epoch"), json_object_get((json_t *)request, "worker_epoch")))
        goto fail;
    if (request_kind == AVIC_WORKER_APP_REQUEST_1) {
        if (!json_equal(json_object_get(response, "invoke_id"), json_object_get((json_t *)request, "invoke_id"))
            || !json_equal(json_object_get(response, "service"), json_object_get((json_t *)request, "service"))
            || !flatten_bacnet_server_outcome(&response))
            goto fail;
    } else if (!json_equal(json_object_get(response, "action"), json_object_get((json_t *)request, "action"))) {
        goto fail;
    }
    free(frame);
    free(reply);
    free(payload);
    *response_out = response;
    return 1;

fail:
    if (response) json_decref(response);
    free(frame);
    free(reply);
    free(payload);
    return -1;
}


int avic_bacnet_server_rpc_exchange(
    avic_bacnet_telemetry_publisher *publisher,
    const json_t *request,
    json_t **response_out)
{
    return worker_rpc_exchange(
        publisher, request,
        AVIC_WORKER_APP_REQUEST_1,
        AVIC_WORKER_APP_RESPONSE_1,
        response_out);
}

int avic_bacnet_server_peer_endpoint(
    const uint8_t *mac,
    uint8_t mac_length,
    uint16_t source_network,
    const uint8_t *source_adr,
    uint8_t source_adr_length,
    uint16_t ingress_network,
    char endpoint[97],
    uint16_t *port)
{
    if (!mac || !endpoint || !port
        || (source_adr_length != 0u && source_adr == NULL)
        || (source_adr_length != 0u
            && source_adr_length != 1u && source_adr_length != 6u)
        || (source_adr_length != 0u && source_network == 0u))
        return 0;

    /* A routed NPDU carries the original peer in SNET/SADR. Preserve that
     * address rather than recording the router's link-layer MAC. */
    if (source_network != 0u && source_adr_length == 1u) {
        if (source_adr[0] > 127u || source_network == 0xffffu)
            return 0;
        if (snprintf(endpoint, 97, "mstp://%u/%u",
                (unsigned)source_network, (unsigned)source_adr[0]) <= 0)
            return 0;
        *port = 0u;
        return 1;
    }
    if (source_network != 0u && source_adr_length == 6u) {
        uint16_t udp_port = (uint16_t)(((uint16_t)source_adr[4] << 8) | source_adr[5]);
        if (source_network == 0xffffu || udp_port == 0u
            || snprintf(endpoint, 97, "bip://%u/%u.%u.%u.%u:%u",
                (unsigned)source_network, (unsigned)source_adr[0],
                (unsigned)source_adr[1], (unsigned)source_adr[2],
                (unsigned)source_adr[3], (unsigned)udp_port) <= 0)
            return 0;
        *port = 0u;
        return 1;
    }

    if (mac_length == 6u) {
        uint16_t udp_port = (uint16_t)(((uint16_t)mac[4] << 8) | mac[5]);
        if (source_network != 0u) {
            if (source_network == 0xffffu || udp_port == 0u
                || snprintf(endpoint, 97, "bip://%u/%u.%u.%u.%u:%u",
                    (unsigned)source_network, (unsigned)mac[0],
                    (unsigned)mac[1], (unsigned)mac[2],
                    (unsigned)mac[3], (unsigned)udp_port) <= 0)
                return 0;
            *port = 0u;
            return 1;
        }
        if (snprintf(endpoint, 97, "%u.%u.%u.%u",
                (unsigned)mac[0], (unsigned)mac[1],
                (unsigned)mac[2], (unsigned)mac[3]) <= 0)
            return 0;
        *port = udp_port;
        return *port != 0u;
    }
    if (mac_length == 1u && mac[0] <= 127u) {
        uint16_t network = source_network != 0u
            ? source_network : ingress_network;
        if (network == 0u || network == 0xffffu)
            return 0;
        if (snprintf(endpoint, 97, "mstp://%u/%u",
                (unsigned)network, (unsigned)mac[0]) <= 0)
            return 0;
        *port = 0u;
        return 1;
    }
    return 0;
}

static int valid_rpc_source(const char *source, uint16_t source_port)
{
    if (!source || !*source || strlen(source) > 96u) return 0;
    for (const unsigned char *p = (const unsigned char *)source; *p; ++p) {
        if (*p < 0x20u || *p == 0x7fu) return 0;
    }
    if (source_port != 0u) return 1; /* BACnet/IP: canonical IPv4/IPv6 text + UDP port. */

    /* BACnet MS/TP has no UDP port. Use a canonical, unambiguous peer key. */
    if (strncmp(source, "mstp://", 7u) == 0) {
        char *end = NULL;
        unsigned long network = strtoul(source + 7u, &end, 10);
        if (end == source + 7u || *end != '/' || network == 0u || network > 65534u)
            return 0;
        const char *mac_text = end + 1u;
        if (!*mac_text) return 0;
        unsigned long mac = strtoul(mac_text, &end, 10);
        return end != mac_text && *end == '\0' && mac <= 127u;
    }
    if (strncmp(source, "bip://", 6u) == 0) {
        char *end = NULL;
        unsigned long network = strtoul(source + 6u, &end, 10);
        if (end == source + 6u || *end != '/' || network == 0u || network > 65534u)
            return 0;
        const char *ip = end + 1u;
        const char *colon = strrchr(ip, ':');
        if (!colon || colon == ip || strchr(ip, '/') != NULL) return 0;
        unsigned dots = 0u;
        for (const char *p = ip; p < colon; ++p) {
            if (*p == '.') ++dots;
            else if (*p < '0' || *p > '9') return 0;
        }
        if (dots != 3u) return 0;
        unsigned long udp_port = strtoul(colon + 1u, &end, 10);
        return end != colon + 1u && *end == '\0' && udp_port > 0u
            && udp_port <= UINT16_MAX;
    }
    return 0;
}

static int valid_rpc_service(const char *service)
{
    static const char *const services[] = {
        "read_property", "read_property_multiple",
        "write_property", "write_property_multiple",
        "read_range", "atomic_read_file", "atomic_write_file",
        "subscribe_cov", "subscribe_cov_property",
        "device_communication_control", "reinitialize_device",
        "delete_object", "create_object"
    };
    if (!service) return 0;
    for (size_t i = 0; i < sizeof(services) / sizeof(services[0]); ++i) {
        if (strcmp(service, services[i]) == 0) return 1;
    }
    return 0;
}

/* rpc_id is an idempotency/correlation key, not an authentication secret.
 * The generation, process epoch and monotonic frame sequence make it unique
 * for one Worker session without depending on a platform RNG in APDU context. */
static void make_rpc_id(
    const avic_bacnet_telemetry_publisher *publisher,
    char output[37])
{
    uint64_t sequence = publisher->next_sequence;
    uint64_t epoch = publisher->worker_epoch;
    uint64_t generation = publisher->generation;
    uint32_t a = (uint32_t)(generation ^ (epoch >> 32) ^ sequence);
    uint16_t b = (uint16_t)(epoch ^ (sequence >> 32));
    uint16_t c = (uint16_t)((sequence & 0x0fffu) | 0x4000u);
    uint16_t d = (uint16_t)(((epoch ^ generation) & 0x3fffu) | 0x8000u);
    uint64_t e = ((epoch << 24) ^ (generation << 8) ^ sequence) & 0xffffffffffffULL;
    (void)snprintf(output, 37, "%08x-%04x-%04x-%04x-%012llx",
        a, b, c, d, (unsigned long long)e);
}

int avic_bacnet_server_rpc_call(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    const char *service,
    const json_t *decoded_request,
    json_t **response_out)
{
    if (!publisher || !response_out || !valid_rpc_source(source, source_port)
        || !valid_rpc_service(service)
        || !json_is_object((json_t *)decoded_request)
        || publisher->worker_epoch == 0
        || publisher->next_sequence == 0
        || publisher->next_sequence > (uint64_t)INT64_MAX)
        return -1;
    *response_out = NULL;
    char rpc_id[37];
    make_rpc_id(publisher, rpc_id);
    /* Let Station Owner return its bounded APDU timeout before the UDS
     * transport deadline fires; the remaining margin is for queue polling
     * and response framing, not extra time to retry the physical write. */
    uint32_t station_deadline_ms = publisher->transport.io_timeout_ms > 500u
        ? publisher->transport.io_timeout_ms - 500u
        : publisher->transport.io_timeout_ms;
    json_t *request = json_pack("{s:i,s:s,s:i,s:s,s:s,s:i,s:I,s:I,s:i,s:s,s:o}",
        "schema_version", 1,
        "rpc_id", rpc_id,
        "invoke_id", (int)invoke_id,
        "transport", source_port == 0u && strncmp(source, "mstp://", 7u) == 0
            ? "bacnet_mstp" : "bacnet_ip",
        "source", source,
        "source_port", (int)source_port,
        "station_generation", (json_int_t)publisher->generation,
        "worker_epoch", (json_int_t)publisher->worker_epoch,
        "deadline_budget_ms", (int)station_deadline_ms,
        "service", service,
        "decoded_request", json_deep_copy((json_t *)decoded_request));
    if (!request) return -1;
    int status = avic_bacnet_server_rpc_exchange(publisher, request, response_out);
    json_decref(request);
    return status;
}

int avic_bacnet_cov_delivery_rpc(
    avic_bacnet_telemetry_publisher *publisher,
    const char *action,
    uint64_t lease_ms,
    uint64_t delivery_id,
    json_t **response_out)
{
    if (!publisher || !response_out || !action || publisher->worker_epoch == 0
        || publisher->next_sequence == 0
        || publisher->next_sequence > (uint64_t)INT64_MAX)
        return -1;
    int is_claim = strcmp(action, "claim") == 0;
    int is_complete = strcmp(action, "complete") == 0;
    int is_fail = strcmp(action, "fail") == 0;
    if ((!is_claim && !is_complete && !is_fail)
        || (is_claim && (lease_ms == 0 || lease_ms > 60000u || delivery_id != 0))
        || (!is_claim && (lease_ms != 0 || delivery_id == 0)))
        return -1;
    *response_out = NULL;
    char rpc_id[37];
    make_rpc_id(publisher, rpc_id);
    json_t *request = json_object();
    if (!request) return -1;
    json_object_set_new(request, "schema_version", json_integer(1));
    json_object_set_new(request, "rpc_id", json_string(rpc_id));
    json_object_set_new(request, "action", json_string(action));
    json_object_set_new(request, "station_generation",
        json_integer((json_int_t)publisher->generation));
    json_object_set_new(request, "worker_epoch",
        json_integer((json_int_t)publisher->worker_epoch));
    if (is_claim) {
        json_object_set_new(request, "lease_ms", json_integer((json_int_t)lease_ms));
    } else {
        json_object_set_new(request, "delivery_id", json_integer((json_int_t)delivery_id));
    }
    int status = worker_rpc_exchange(
        publisher, request,
        AVIC_WORKER_APP_REQUEST_2,
        AVIC_WORKER_APP_RESPONSE_2,
        response_out);
    json_decref(request);
    if (status != 1) return status;
    json_t *version = json_object_get(*response_out, "schema_version");
    json_t *action_value = json_object_get(*response_out, "action");
    json_t *generation = json_object_get(*response_out, "station_generation");
    json_t *epoch = json_object_get(*response_out, "worker_epoch");
    json_t *lease = json_object_get(*response_out, "lease");
    if (!json_is_integer(version) || json_integer_value(version) != 1
        || !json_is_string(action_value) || strcmp(json_string_value(action_value), action) != 0
        || !json_is_integer(generation)
        || (uint64_t)json_integer_value(generation) != publisher->generation
        || !json_is_integer(epoch)
        || (uint64_t)json_integer_value(epoch) != publisher->worker_epoch
        || (!is_claim && !json_is_null(lease))
        || (is_claim && !json_is_null(lease) && !json_is_object(lease))) {
        json_decref(*response_out);
        *response_out = NULL;
        return -1;
    }
    return 1;
}

uint64_t avic_bacnet_telemetry_publisher_generation(
    const avic_bacnet_telemetry_publisher *publisher)
{
    return publisher ? publisher->generation : 0u;
}

uint64_t avic_bacnet_telemetry_publisher_worker_epoch(
    const avic_bacnet_telemetry_publisher *publisher)
{
    return publisher ? publisher->worker_epoch : 0u;
}

void avic_bacnet_telemetry_publisher_destroy(
    avic_bacnet_telemetry_publisher *publisher)
{
    if (!publisher) return;
    free(publisher->bindings);
    free(publisher);
}
