#include "telemetry_publisher.h"

#include "avic_worker_data_v1.h"
#include "avic_worker_uds_client.h"
#include "telemetry_batch.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

#define MAX_BINDINGS 4096u
#define MAX_ENDPOINT 240u
#define MAX_POINT_ID 128u
#define RETRY_ATTEMPTS 3u
#define RETRY_INITIAL_BACKOFF_MS 25u
#define RETRY_MAX_BACKOFF_MS 100u
#define RETRY_TOTAL_DEADLINE_MS 500u

typedef struct {
    uint16_t group_address;
    char point_id[MAX_POINT_ID + 1u];
    char dpt[16];
} point_binding;

struct avic_knx_telemetry_publisher {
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
    uint64_t next_sequence;
    point_binding *bindings;
    size_t binding_count;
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
    json_int_t number;
    if (!json_is_integer(value)) return 0;
    number = json_integer_value(value);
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
    static const char *const allowed[] = {"point_id", "dpt", "group_address"};
    const char *point_id;
    const char *dpt;
    uint32_t group_address;
    if (!exact_keys(value, allowed, sizeof(allowed) / sizeof(allowed[0]))
        || !read_u32(value, "group_address", &group_address)
        || group_address > UINT16_MAX)
        return 0;
    point_id = json_string_value(json_object_get(value, "point_id"));
    dpt = json_string_value(json_object_get(value, "dpt"));
    if (!valid_text(point_id, MAX_POINT_ID) || !valid_text(dpt, 15u))
        return 0;
    if (strcmp(dpt, "1.001") != 0 && strcmp(dpt, "5.001") != 0
        && strcmp(dpt, "9.001") != 0 && strcmp(dpt, "14.000") != 0)
        return 0;
    memcpy(binding->point_id, point_id, strlen(point_id) + 1u);
    memcpy(binding->dpt, dpt, strlen(dpt) + 1u);
    binding->group_address = (uint16_t)group_address;
    return 1;
}

int avic_knx_telemetry_publisher_configure(
    avic_knx_telemetry_publisher **publisher_out,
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
    json_t *data_plane;
    json_t *bindings;
    const char *endpoint;
    const char *descriptor_worker_id;
    uint32_t server_pid, connect_timeout, io_timeout;
    avic_knx_telemetry_publisher *publisher;

    if (!publisher_out || !json_is_object(worker_config)
        || !valid_text(worker_id, 36u) || generation == 0
        || strlen(worker_id) >= AVIC_WORKER_ID_CAPACITY)
        return -1;
    *publisher_out = NULL;
    bindings = json_object_get(worker_config, "point_bindings");
    if (!bindings || !json_is_array(bindings) || json_array_size(bindings) == 0)
        return 0;
    if (json_array_size(bindings) > MAX_BINDINGS) return -1;

    data_plane = json_object_get(worker_config, "data_plane");
    if (!exact_keys(data_plane, data_plane_keys,
            sizeof(data_plane_keys) / sizeof(data_plane_keys[0])))
        return -1;
    endpoint = json_string_value(json_object_get(data_plane, "endpoint"));
    descriptor_worker_id = json_string_value(json_object_get(data_plane, "worker_id"));
    if (!valid_text(endpoint, MAX_ENDPOINT)
        || !read_positive_u32(data_plane, "expected_server_pid", &server_pid)
        || !read_positive_u32(data_plane, "connect_timeout_ms", &connect_timeout)
        || connect_timeout > 60000u
        || !read_positive_u32(data_plane, "io_timeout_ms", &io_timeout)
        || io_timeout > 60000u
        || !valid_text(descriptor_worker_id, 36u)
        || strcmp(descriptor_worker_id, worker_id) != 0)
        return -1;

    {
        json_t *generation_value = json_object_get(data_plane, "generation");
        json_t *runtime_generation = json_object_get(data_plane, "runtime_generation");
        json_t *epoch = json_object_get(data_plane, "epoch");
        const char *session_id = json_string_value(json_object_get(data_plane, "session_id"));
        if (!json_is_integer(generation_value) || json_integer_value(generation_value) <= 0
            || (uint64_t)json_integer_value(generation_value) != generation
            || !json_is_integer(runtime_generation) || json_integer_value(runtime_generation) <= 0
            || !json_is_integer(epoch) || json_integer_value(epoch) <= 0
            || json_integer_value(runtime_generation) != json_integer_value(epoch)
            || !valid_text(session_id, 128u))
            return -1;
    }
#ifndef _WIN32
    if (server_pid > (uint32_t)INT_MAX) return -1;
#endif

    publisher = (avic_knx_telemetry_publisher *)calloc(1u, sizeof(*publisher));
    if (!publisher) return -1;
    publisher->bindings = (point_binding *)calloc(json_array_size(bindings),
                                                    sizeof(point_binding));
    if (!publisher->bindings) { free(publisher); return -1; }
    memcpy(publisher->endpoint, endpoint, strlen(endpoint) + 1u);
    memcpy(publisher->worker_id, worker_id, strlen(worker_id) + 1u);
    publisher->generation = generation;
    publisher->next_sequence = 1u;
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
        if (!parse_binding(json_array_get(bindings, i), &publisher->bindings[i]))
            goto fail;
        for (size_t previous = 0; previous < i; ++previous) {
            if (publisher->bindings[previous].group_address
                    == publisher->bindings[i].group_address
                || strcmp(publisher->bindings[previous].point_id,
                          publisher->bindings[i].point_id) == 0)
                goto fail;
        }
    }
    publisher->binding_count = json_array_size(bindings);
    *publisher_out = publisher;
    return 1;

fail:
    avic_knx_telemetry_publisher_destroy(publisher);
    return -1;
}

int avic_knx_telemetry_publish(
    avic_knx_telemetry_publisher *publisher,
    uint16_t group_address,
    const char *dpt,
    const char *point_id,
    const json_t *value,
    const char *value_type,
    const char *quality,
    uint32_t status_flags)
{
    json_t *typed_value = NULL;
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
    int found = 0;

    if (!publisher || !valid_text(point_id, MAX_POINT_ID)
        || !valid_text(dpt, 15u) || !value || !valid_text(value_type, 16u)
        || !quality)
        return -1;
    if (strcmp(quality, "GOOD") == 0) {
        if ((strcmp(dpt, "1.001") == 0 && strcmp(value_type, "boolean") != 0)
            || (strcmp(dpt, "1.001") != 0 && strcmp(value_type, "number") != 0))
            return -1;
    } else if ((strcmp(quality, "UNCERTAIN") != 0 && strcmp(quality, "BAD") != 0
                && strcmp(quality, "COMM_LOST") != 0)
               || strcmp(value_type, "null") != 0 || !json_is_null(value)) {
        return -1;
    }
    for (size_t i = 0; i < publisher->binding_count; ++i) {
        if (publisher->bindings[i].group_address == group_address
            && strcmp(publisher->bindings[i].dpt, dpt) == 0
            && strcmp(publisher->bindings[i].point_id, point_id) == 0) {
            found = 1;
            break;
        }
    }
    if (!found) return 0;
    if (publisher->next_sequence == 0
        || publisher->next_sequence > (uint64_t)INT64_MAX)
        return -1;

    typed_value = json_object();
    if (!typed_value
        || json_object_set(typed_value, "value", (json_t *)value) != 0
        || json_object_set_new(typed_value, "value_type", json_string(value_type)) != 0)
        goto fail;
    sequence = publisher->next_sequence++;
    batch = avic_knx_build_telemetry_batch(point_id, typed_value, quality,
                                            sequence, 0u, status_flags);
    if (!batch) goto fail;
    payload = json_dumps(batch, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!payload) goto fail;
    payload_length = strlen(payload);
    if (payload_length == 0 || payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES)
        goto fail;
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
        || written != frame_length)
        goto fail;

    status = avic_worker_uds_send_telemetry_with_retry(
        &publisher->transport, frame, frame_length, &retry, &nack_code);
    free(frame);
    free(payload);
    json_decref(batch);
    json_decref(typed_value);
    return status == AVIC_WORKER_UDS_OK ? 1 : -1;

fail:
    if (frame) free(frame);
    if (payload) free(payload);
    if (batch) json_decref(batch);
    if (typed_value) json_decref(typed_value);
    return -1;
}

void avic_knx_telemetry_publisher_destroy(
    avic_knx_telemetry_publisher *publisher)
{
    if (!publisher) return;
    free(publisher->bindings);
    free(publisher);
}
