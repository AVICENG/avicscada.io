#include "mqtt_telemetry_publisher.h"

#include "avic_worker_data_v1.h"
#include "avic_worker_uds_client.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

#define MQTT_DP_MAX_BINDINGS 512u
#define MQTT_DP_MAX_POINT_ID 128u
#ifdef _WIN32
#define MQTT_DP_MAX_ENDPOINT 240u
#else
#define MQTT_DP_MAX_ENDPOINT 100u
#endif
#define MQTT_DP_RETRY_ATTEMPTS 3u
#define MQTT_DP_RETRY_INITIAL_MS 25u
#define MQTT_DP_RETRY_MAX_MS 100u
#define MQTT_DP_RETRY_DEADLINE_MS 500u

typedef struct {
    char point_id[MQTT_DP_MAX_POINT_ID + 1u];
    uint64_t next_sequence;
} mqtt_dp_binding;

struct avic_mqtt_telemetry_publisher {
    avic_worker_uds_config transport;
    char endpoint[MQTT_DP_MAX_ENDPOINT + 1u];
    char worker_id[AVIC_WORKER_ID_CAPACITY];
#ifdef _WIN32
    char server_sid[184];
#else
    uid_t server_uid;
    gid_t server_gid;
#endif
    uint64_t generation;
    uint64_t next_frame_sequence;
    mqtt_dp_binding *bindings;
    size_t binding_count;
};

static int exact_keys(const json_t *object, const char *const *keys, size_t count)
{
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach((json_t *)object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < count; ++i) {
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

static int read_u32(const json_t *object, const char *key, uint32_t *out)
{
    json_t *value = json_object_get((json_t *)object, key);
    if (!json_is_integer(value)) return 0;
    json_int_t number = json_integer_value(value);
    if (number < 0 || (uint64_t)number > UINT32_MAX) return 0;
    *out = (uint32_t)number;
    return 1;
}

static int read_positive_u32(const json_t *object, const char *key, uint32_t *out)
{
    return read_u32(object, key, out) && *out > 0;
}

static int valid_text_value(const json_t *value, size_t maximum)
{
    if (!json_is_string(value)) return 0;
    const char *text = json_string_value(value);
    size_t length = json_string_length(value);
    if (!text || length == 0 || length > maximum || strlen(text) != length) return 0;
    for (size_t i = 0; i < length; ++i) {
        unsigned char ch = (unsigned char)text[i];
        if (ch < 0x20u || ch == 0x7fu) return 0;
    }
    return 1;
}

static int valid_point_id(const char *point_id)
{
    if (!point_id || !*point_id || strlen(point_id) > MQTT_DP_MAX_POINT_ID) return 0;
    for (const unsigned char *p = (const unsigned char *)point_id; *p; ++p) {
        if (*p < 0x20u || *p == 0x7fu) return 0;
    }
    return 1;
}

static int valid_endpoint(const char *endpoint)
{
    if (!endpoint) return 0;
#ifdef _WIN32
    static const char prefix[] = "\\\\.\\pipe\\avic-worker-";
    size_t length = strlen(endpoint);
    if (length <= sizeof(prefix) - 1u || length > MQTT_DP_MAX_ENDPOINT
        || memcmp(endpoint, prefix, sizeof(prefix) - 1u) != 0) return 0;
    for (size_t i = sizeof(prefix) - 1u; i < length; ++i) {
        unsigned char ch = (unsigned char)endpoint[i];
        if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')
            || (ch >= '0' && ch <= '9') || ch == '-' || ch == '_' || ch == '.' || ch == ':'))
            return 0;
    }
    return 1;
#else
    size_t path_length = strlen(endpoint);
    if (endpoint[0] != '/' || path_length <= 1u
        || path_length > MQTT_DP_MAX_ENDPOINT || endpoint[path_length - 1u] == '/') return 0;
    const char *segment = endpoint + 1;
    for (const char *p = segment;; ++p) {
        if (*p == '/' || *p == '\\0') {
            size_t length = (size_t)(p - segment);
            if (length == 0u || (length == 1u && segment[0] == '.')
                || (length == 2u && segment[0] == '.' && segment[1] == '.'))
                return 0;
            if (*p == '\\0') break;
            segment = p + 1;
        }
    }
    return 1;
#endif
}

int avic_mqtt_telemetry_build_batch(
    const char *point_id,
    const json_t *typed_value,
    uint64_t sequence,
    json_t **out)
{
    static const char *const typed_keys[] = {"value", "value_type"};
    if (out) *out = NULL;
    if (!out || !valid_point_id(point_id) || !json_is_object(typed_value)
        || sequence == 0 || sequence > (uint64_t)INT64_MAX
        || !exact_keys(typed_value, typed_keys, 2u)) return 0;

    json_t *value = json_object_get((json_t *)typed_value, "value");
    json_t *type = json_object_get((json_t *)typed_value, "value_type");
    if (!value || !json_is_string(type)) return 0;
    const char *type_name = json_string_value(type);
    if (!type_name) return 0;
    if ((strcmp(type_name, "number") == 0 && !json_is_number(value))
        || (strcmp(type_name, "boolean") == 0 && !json_is_boolean(value))
        || (strcmp(type_name, "string") == 0 && !json_is_string(value))
        || (strcmp(type_name, "number") != 0 && strcmp(type_name, "boolean") != 0
            && strcmp(type_name, "string") != 0)) return 0;

    json_t *item = json_object();
    json_t *items = json_array();
    json_t *root = json_object();
    json_t *value_copy = json_deep_copy(value);
    if (!item || !items || !root || !value_copy) goto fail;

    json_t *point_value = json_string(point_id);
    if (!point_value) goto fail;
    if (json_object_set_new(item, "point_id", point_value) != 0) goto fail;
    if (json_object_set_new(item, "value", value_copy) != 0) goto fail;
    value_copy = NULL;
    if (json_object_set_new(item, "quality", json_string("GOOD")) != 0
        || json_object_set_new(item, "sequence", json_integer((json_int_t)sequence)) != 0
        || json_object_set_new(item, "source_timestamp_ns", json_null()) != 0
        || json_object_set_new(item, "status_flags", json_integer(0)) != 0
        || json_array_append(items, item) != 0
        || json_object_set_new(root, "schema_version", json_integer(1)) != 0
        || json_object_set(root, "items", items) != 0) goto fail;

    json_decref(item);
    json_decref(items);
    *out = root;
    return 1;

fail:
    if (value_copy) json_decref(value_copy);
    if (item) json_decref(item);
    if (items) json_decref(items);
    if (root) json_decref(root);
    return 0;
}

int avic_mqtt_telemetry_publisher_configure(
    avic_mqtt_telemetry_publisher **publisher_out,
    const json_t *worker_config,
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
    json_t *data_plane;
    json_t *bindings;
    const char *descriptor_worker;
    uint32_t server_pid, connect_timeout, io_timeout;
    avic_mqtt_telemetry_publisher *publisher = NULL;

    if (!publisher_out) return -1;
    *publisher_out = NULL;
    if (!json_is_object(worker_config)) return -1;
    data_plane = json_object_get((json_t *)worker_config, "data_plane");
    bindings = json_object_get((json_t *)worker_config, "bindings");
    if (!valid_point_id(worker_id)
        || strlen(worker_id) >= AVIC_WORKER_ID_CAPACITY || generation == 0
        || !exact_keys(data_plane, data_plane_keys,
            sizeof(data_plane_keys) / sizeof(data_plane_keys[0]))
        || !json_is_array(bindings) || json_array_size(bindings) == 0
        || json_array_size(bindings) > MQTT_DP_MAX_BINDINGS) return -1;

    json_t *endpoint_value = json_object_get(data_plane, "endpoint");
    if (!valid_text_value(endpoint_value, MQTT_DP_MAX_ENDPOINT)
        || !valid_endpoint(json_string_value(endpoint_value))
        || !read_positive_u32(data_plane, "expected_server_pid", &server_pid)
        || !read_positive_u32(data_plane, "connect_timeout_ms", &connect_timeout)
        || connect_timeout > 60000u
        || !read_positive_u32(data_plane, "io_timeout_ms", &io_timeout)
        || io_timeout > 60000u) return -1;
    const char *endpoint = json_string_value(endpoint_value);
    descriptor_worker = json_string_value(json_object_get(data_plane, "worker_id"));
    json_t *generation_value = json_object_get(data_plane, "generation");
    json_t *runtime_generation = json_object_get(data_plane, "runtime_generation");
    json_t *epoch = json_object_get(data_plane, "epoch");
    json_t *session_id = json_object_get(data_plane, "session_id");
    if (!valid_text_value(json_object_get(data_plane, "worker_id"), 36u)
        || strcmp(descriptor_worker, worker_id) != 0
        || !json_is_integer(generation_value) || json_integer_value(generation_value) <= 0
        || (uint64_t)json_integer_value(generation_value) != generation
        || !json_is_integer(runtime_generation) || json_integer_value(runtime_generation) <= 0
        || !json_is_integer(epoch) || json_integer_value(epoch) <= 0
        || json_integer_value(runtime_generation) != json_integer_value(epoch)
        || !valid_text_value(session_id, 128u)) return -1;
#ifndef _WIN32
    if (server_pid > (uint32_t)INT_MAX) return -1;
#endif

    publisher = (avic_mqtt_telemetry_publisher *)calloc(1u, sizeof(*publisher));
    if (!publisher) return -1;
    publisher->bindings = (mqtt_dp_binding *)calloc(json_array_size(bindings), sizeof(mqtt_dp_binding));
    if (!publisher->bindings) goto fail;
    memcpy(publisher->endpoint, endpoint, strlen(endpoint) + 1u);
    memcpy(publisher->worker_id, worker_id, strlen(worker_id) + 1u);
    publisher->generation = generation;
    publisher->next_frame_sequence = 1;
    publisher->transport.socket_path = publisher->endpoint;
    publisher->transport.expected_server_pid = (avic_worker_pid_t)server_pid;
    publisher->transport.connect_timeout_ms = connect_timeout;
    publisher->transport.io_timeout_ms = io_timeout;
#ifdef _WIN32
    {
        json_t *sid_value = json_object_get(data_plane, "expected_server_sid");
        if (!valid_text_value(sid_value, sizeof(publisher->server_sid) - 1u)) goto fail;
        memcpy(publisher->server_sid, json_string_value(sid_value),
               json_string_length(sid_value) + 1u);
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
        json_t *binding = json_array_get(bindings, i);
        json_t *point_value = json_object_get(binding, "point_id");
        if (!valid_text_value(point_value, MQTT_DP_MAX_POINT_ID)) goto fail;
        const char *point = json_string_value(point_value);
        memcpy(publisher->bindings[i].point_id, point,
               json_string_length(point_value) + 1u);
        publisher->bindings[i].next_sequence = 1;
        for (size_t j = 0; j < i; ++j) {
            if (strcmp(publisher->bindings[j].point_id, point) == 0) goto fail;
        }
    }
    publisher->binding_count = json_array_size(bindings);
    *publisher_out = publisher;
    return 1;

fail:
    avic_mqtt_telemetry_publisher_destroy(publisher);
    return -1;
}

int avic_mqtt_telemetry_publish(
    avic_mqtt_telemetry_publisher *publisher,
    const char *point_id,
    const json_t *typed_value)
{
    mqtt_dp_binding *binding = NULL;
    json_t *batch = NULL;
    char *payload = NULL;
    uint8_t *frame = NULL;
    size_t payload_length, frame_length, written = 0;
    uint16_t nack_code = 0;
    avic_worker_frame_fields fields;
    const avic_worker_retry_policy retry = {
        MQTT_DP_RETRY_ATTEMPTS, MQTT_DP_RETRY_INITIAL_MS,
        MQTT_DP_RETRY_MAX_MS, MQTT_DP_RETRY_DEADLINE_MS
    };

    if (!publisher || !valid_point_id(point_id) || !typed_value) return -1;
    for (size_t i = 0; i < publisher->binding_count; ++i) {
        if (strcmp(publisher->bindings[i].point_id, point_id) == 0) {
            binding = &publisher->bindings[i];
            break;
        }
    }
    if (!binding || publisher->next_frame_sequence == 0
        || publisher->next_frame_sequence > (uint64_t)INT64_MAX
        || binding->next_sequence == 0
        || binding->next_sequence > (uint64_t)INT64_MAX) return -1;

    uint64_t frame_sequence = publisher->next_frame_sequence++;
    uint64_t point_sequence = binding->next_sequence++;
    if (!avic_mqtt_telemetry_build_batch(point_id, typed_value, point_sequence, &batch))
        goto fail;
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
    fields.sequence = frame_sequence;
    fields.correlation_id = frame_sequence;
    if (avic_worker_frame_encode(frame, frame_length, &fields,
            (const uint8_t *)payload, payload_length, &written) != AVIC_WORKER_FRAME_OK
        || written != frame_length) goto fail;

    avic_worker_uds_status status = avic_worker_uds_send_telemetry_with_retry(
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

void avic_mqtt_telemetry_publisher_destroy(
    avic_mqtt_telemetry_publisher *publisher)
{
    if (!publisher) return;
    free(publisher->bindings);
    free(publisher);
}
