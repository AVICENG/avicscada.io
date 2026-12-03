#include "mstp_ipc_stop.h"

#include <limits.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#define STOP_VERSION 1u
#define IPC_REQUIRED_FIELDS 14u

static const char *const envelope_fields[] = {
    "contract", "version", "message_id", "kind", "installation_id",
    "project_id", "station_id", "driver_instance_id", "worker_id",
    "generation", "sequence", "sent_at", "correlation_id", "payload"
};

static int exact_keys(json_t *object, const char *const *keys, size_t count)
{
    if (!json_is_object(object) || json_object_size(object) != count) return 0;
    for (size_t i = 0; i < count; ++i)
        if (!json_object_get(object, keys[i])) return 0;
    return 1;
}

int avic_mstp_ipc_uuid_valid(const char *value)
{
    if (value == NULL || strlen(value) != 36u) return 0;
    for (size_t i = 0; i < 36u; ++i) {
        const char ch = value[i];
        if (i == 8u || i == 13u || i == 18u || i == 23u) {
            if (ch != '-') return 0;
        } else if (!((ch >= '0' && ch <= '9') ||
                     (ch >= 'a' && ch <= 'f') ||
                     (ch >= 'A' && ch <= 'F'))) return 0;
    }
    return 1;
}

static int copy_json_string(char *target, size_t capacity,
                            json_t *object, const char *key)
{
    json_t *value = json_object_get(object, key);
    const char *text;
    size_t length;
    if (!json_is_string(value)) return 0;
    text = json_string_value(value);
    length = json_string_length(value);
    if (text == NULL || length == 0u || length >= capacity ||
        strlen(text) != length) return 0;
    memcpy(target, text, length + 1u);
    return 1;
}

static unsigned decimal_pair(const char *value, size_t offset)
{
    return (unsigned)(value[offset] - '0') * 10u +
           (unsigned)(value[offset + 1u] - '0');
}

static int valid_timestamp(const char *value)
{
    size_t n;
    unsigned month, day, hour, minute, second, days_in_month;
    unsigned year;
    if (value == NULL) return 0;
    n = strlen(value);
    if ((n != 20u && n < 22u) || value[n - 1u] != 'Z' ||
        value[4] != '-' || value[7] != '-' || value[10] != 'T' ||
        value[13] != ':' || value[16] != ':') return 0;
    for (size_t i = 0; i < n - 1u; ++i) {
        if (i == 4u || i == 7u || i == 10u || i == 13u || i == 16u) continue;
        if (i == 19u && value[i] == '.' && n >= 22u) continue;
        if (value[i] < '0' || value[i] > '9') return 0;
    }
    if (n > 20u && value[19] != '.') return 0;
    year = (unsigned)(value[0] - '0') * 1000u +
           (unsigned)(value[1] - '0') * 100u +
           (unsigned)(value[2] - '0') * 10u +
           (unsigned)(value[3] - '0');
    month = decimal_pair(value, 5u);
    day = decimal_pair(value, 8u);
    hour = decimal_pair(value, 11u);
    minute = decimal_pair(value, 14u);
    second = decimal_pair(value, 17u);
    if (month < 1u || month > 12u || hour > 23u ||
        minute > 59u || second > 59u) return 0;
    days_in_month = (month == 4u || month == 6u || month == 9u || month == 11u)
        ? 30u : 31u;
    if (month == 2u) {
        const int leap = (year % 4u == 0u && year % 100u != 0u) ||
                         year % 400u == 0u;
        days_in_month = leap ? 29u : 28u;
    }
    return day >= 1u && day <= days_in_month;
}

static int validate_common(json_t *envelope, const char *expected_kind,
                            uint64_t *generation, uint64_t *sequence)
{
    json_t *version, *gen, *seq, *payload, *correlation;
    json_int_t g, s;
    const char *contract, *kind, *message_id, *sent_at;
    if (!exact_keys(envelope, envelope_fields, IPC_REQUIRED_FIELDS))
        return 0;
    contract = json_string_value(json_object_get(envelope, "contract"));
    kind = json_string_value(json_object_get(envelope, "kind"));
    message_id = json_string_value(json_object_get(envelope, "message_id"));
    sent_at = json_string_value(json_object_get(envelope, "sent_at"));
    version = json_object_get(envelope, "version");
    gen = json_object_get(envelope, "generation");
    seq = json_object_get(envelope, "sequence");
    payload = json_object_get(envelope, "payload");
    correlation = json_object_get(envelope, "correlation_id");
    if (contract == NULL || strcmp(contract, "avic.driver.ipc") != 0 ||
        kind == NULL || strcmp(kind, expected_kind) != 0 ||
        !avic_mstp_ipc_uuid_valid(message_id) ||
        !valid_timestamp(sent_at) ||
        !json_is_integer(version) || json_integer_value(version) != 1 ||
        !json_is_integer(gen) || !json_is_integer(seq) ||
        !json_is_object(payload) || !json_is_null(correlation)) return 0;
    g = json_integer_value(gen);
    s = json_integer_value(seq);
    if (g <= 0 || s <= 0) return 0;
    *generation = (uint64_t)g;
    *sequence = (uint64_t)s;
    return 1;
}

avic_mstp_ipc_status avic_mstp_ipc_accept_initialize(
    avic_mstp_ipc_context *context, json_t *envelope)
{
    uint64_t generation = 0u, sequence = 0u;
    avic_mstp_ipc_scope scope;
    if (context == NULL || context->initialized)
        return AVIC_MSTP_IPC_INVALID_STATE;
    if (!validate_common(envelope, "initialize", &generation, &sequence) ||
        sequence != 1u)
        return AVIC_MSTP_IPC_INVALID_ENVELOPE;
    memset(&scope, 0, sizeof(scope));
    if (!copy_json_string(scope.installation_id, sizeof(scope.installation_id),
                          envelope, "installation_id") ||
        !copy_json_string(scope.project_id, sizeof(scope.project_id),
                          envelope, "project_id") ||
        !copy_json_string(scope.station_id, sizeof(scope.station_id),
                          envelope, "station_id") ||
        !copy_json_string(scope.driver_instance_id, sizeof(scope.driver_instance_id),
                          envelope, "driver_instance_id") ||
        !copy_json_string(scope.worker_id, sizeof(scope.worker_id),
                          envelope, "worker_id") ||
        !avic_mstp_ipc_uuid_valid(scope.worker_id))
        return AVIC_MSTP_IPC_IDENTITY_REJECTED;
    context->scope = scope;
    context->generation = generation;
    context->incoming_sequence = sequence;
    context->initialized = 1;
    return AVIC_MSTP_IPC_OK;
}


static int scope_matches(const avic_mstp_ipc_context *context, json_t *envelope)
{
    const char *installation_id = json_string_value(json_object_get(envelope, "installation_id"));
    const char *project_id = json_string_value(json_object_get(envelope, "project_id"));
    const char *station_id = json_string_value(json_object_get(envelope, "station_id"));
    const char *driver_instance_id = json_string_value(json_object_get(envelope, "driver_instance_id"));
    const char *worker_id = json_string_value(json_object_get(envelope, "worker_id"));
    return installation_id != NULL && project_id != NULL && station_id != NULL &&
        driver_instance_id != NULL && worker_id != NULL &&
        strcmp(installation_id, context->scope.installation_id) == 0 &&
        strcmp(project_id, context->scope.project_id) == 0 &&
        strcmp(station_id, context->scope.station_id) == 0 &&
        strcmp(driver_instance_id, context->scope.driver_instance_id) == 0 &&
        strcmp(worker_id, context->scope.worker_id) == 0;
}

static int validate_next_control(
    avic_mstp_ipc_context *context, json_t *envelope,
    const char *kind, uint64_t expected_sequence)
{
    uint64_t generation = 0u, sequence = 0u;
    if (context == NULL || !context->initialized || context->stopping ||
        context->incoming_sequence + 1u != expected_sequence)
        return 0;
    if (!validate_common(envelope, kind, &generation, &sequence) ||
        generation != context->generation || sequence != expected_sequence ||
        !scope_matches(context, envelope))
        return 0;
    return 1;
}

avic_mstp_ipc_status avic_mstp_ipc_accept_configure(
    avic_mstp_ipc_context *context, json_t *envelope,
    avic_mstp_config *config, uint32_t *inter_octet_timeout_ms,
    uint32_t *tx_timeout_ms)
{
    static const char *const fields[] = {
        "protocol", "baud_rate", "node_role", "station_mac",
        "remote_station_mac", "max_master", "max_info_frames",
        "data_bits", "stop_bits", "parity", "direction_control",
        "inter_octet_timeout_ms", "tx_timeout_ms"
    };
    json_t *payload;
    const char *protocol, *role, *parity, *direction;
    json_int_t baud, station, remote, max_master, max_info;
    json_int_t data_bits, stop_bits, inter_octet, tx_timeout;
    avic_mstp_config parsed;
    if (context == NULL || envelope == NULL || config == NULL ||
        inter_octet_timeout_ms == NULL || tx_timeout_ms == NULL)
        return AVIC_MSTP_IPC_INVALID_ARGUMENT;
    if (!validate_next_control(context, envelope, "configure", 2u))
        return AVIC_MSTP_IPC_INVALID_ENVELOPE;
    payload = json_object_get(envelope, "payload");
    if (!exact_keys(payload, fields, sizeof(fields) / sizeof(fields[0])))
        return AVIC_MSTP_IPC_INVALID_CONFIGURATION;
    protocol = json_string_value(json_object_get(payload, "protocol"));
    role = json_string_value(json_object_get(payload, "node_role"));
    parity = json_string_value(json_object_get(payload, "parity"));
    direction = json_string_value(json_object_get(payload, "direction_control"));
    if (protocol == NULL || strcmp(protocol, "bacnet-mstp") != 0 ||
        role == NULL || parity == NULL || direction == NULL ||
        !json_is_integer(json_object_get(payload, "baud_rate")) ||
        !json_is_integer(json_object_get(payload, "station_mac")) ||
        !json_is_integer(json_object_get(payload, "remote_station_mac")) ||
        !json_is_integer(json_object_get(payload, "max_master")) ||
        !json_is_integer(json_object_get(payload, "max_info_frames")) ||
        !json_is_integer(json_object_get(payload, "data_bits")) ||
        !json_is_integer(json_object_get(payload, "stop_bits")) ||
        !json_is_integer(json_object_get(payload, "inter_octet_timeout_ms")) ||
        !json_is_integer(json_object_get(payload, "tx_timeout_ms")))
        return AVIC_MSTP_IPC_INVALID_CONFIGURATION;
    baud = json_integer_value(json_object_get(payload, "baud_rate"));
    station = json_integer_value(json_object_get(payload, "station_mac"));
    remote = json_integer_value(json_object_get(payload, "remote_station_mac"));
    max_master = json_integer_value(json_object_get(payload, "max_master"));
    max_info = json_integer_value(json_object_get(payload, "max_info_frames"));
    data_bits = json_integer_value(json_object_get(payload, "data_bits"));
    stop_bits = json_integer_value(json_object_get(payload, "stop_bits"));
    inter_octet = json_integer_value(json_object_get(payload, "inter_octet_timeout_ms"));
    tx_timeout = json_integer_value(json_object_get(payload, "tx_timeout_ms"));
    if (baud <= 0 || baud > UINT32_MAX || station < 0 || station > UINT8_MAX ||
        remote < 0 || remote > UINT8_MAX || max_master < 0 || max_master > UINT8_MAX ||
        max_info < 0 || max_info > UINT8_MAX || data_bits != 8 || stop_bits != 1 ||
        inter_octet <= 0 || inter_octet > UINT32_MAX ||
        tx_timeout <= 0 || tx_timeout > UINT32_MAX || strcmp(parity, "N") != 0)
        return AVIC_MSTP_IPC_INVALID_CONFIGURATION;

    memset(&parsed, 0, sizeof(parsed));
    parsed.baud_rate = (uint32_t)baud;
    parsed.node_role = strcmp(role, "master") == 0 ? AVIC_MSTP_NODE_MASTER :
        (strcmp(role, "slave") == 0 ? AVIC_MSTP_NODE_SLAVE : (avic_mstp_node_role)-1);
    parsed.station_mac = (uint8_t)station;
    parsed.remote_station_mac = (uint8_t)remote;
    parsed.max_master = (uint8_t)max_master;
    parsed.max_info_frames = (uint8_t)max_info;
    parsed.data_bits = (uint8_t)data_bits;
    parsed.stop_bits = (uint8_t)stop_bits;
    parsed.parity = parity[0];
    if (strcmp(direction, "none") == 0) parsed.direction_control = AVIC_MSTP_DIRECTION_NONE;
    else if (strcmp(direction, "active_high") == 0) parsed.direction_control = AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH;
    else if (strcmp(direction, "active_low") == 0) parsed.direction_control = AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW;
    else if (strcmp(direction, "kernel_rs485") == 0) parsed.direction_control = AVIC_MSTP_DIRECTION_KERNEL_RS485;
    else return AVIC_MSTP_IPC_INVALID_CONFIGURATION;

    if (avic_mstp_config_validate(&parsed) != AVIC_MSTP_CONFIG_OK)
        return AVIC_MSTP_IPC_INVALID_CONFIGURATION;
    *config = parsed;
    *inter_octet_timeout_ms = (uint32_t)inter_octet;
    *tx_timeout_ms = (uint32_t)tx_timeout;
    context->incoming_sequence = 2u;
    return AVIC_MSTP_IPC_OK;
}

avic_mstp_ipc_status avic_mstp_ipc_accept_start(
    avic_mstp_ipc_context *context, json_t *envelope)
{
    static const char *const empty_fields[] = { NULL };
    json_t *payload;
    if (context == NULL || envelope == NULL)
        return AVIC_MSTP_IPC_INVALID_ARGUMENT;
    if (!validate_next_control(context, envelope, "start", 3u))
        return AVIC_MSTP_IPC_INVALID_ENVELOPE;
    payload = json_object_get(envelope, "payload");
    (void)empty_fields;
    if (!json_is_object(payload) || json_object_size(payload) != 0u)
        return AVIC_MSTP_IPC_INVALID_ENVELOPE;
    context->incoming_sequence = 3u;
    return AVIC_MSTP_IPC_OK;
}

json_t *avic_mstp_ipc_build_response(
    avic_mstp_ipc_context *context, json_t *request,
    const char *kind, json_t *payload, const char *sent_at_utc)
{
    char message_id[37];
    const char *correlation_id;
    json_t *response, *payload_copy;
    if (context == NULL || request == NULL || kind == NULL ||
        payload == NULL || !json_is_object(payload) ||
        !context->initialized || context->outgoing_sequence >= (uint64_t)INT64_MAX ||
        !valid_timestamp(sent_at_utc) ||
        (correlation_id = json_string_value(json_object_get(request, "message_id"))) == NULL ||
        !avic_mstp_ipc_uuid_valid(correlation_id) || !create_uuid(message_id))
        return NULL;
    payload_copy = json_deep_copy(payload);
    if (payload_copy == NULL) return NULL;
    response = json_pack("{s:s,s:i,s:s,s:s,s:s,s:s,s:s,s:s,s:s,s:I,s:I,s:s,s:s,s:o}",
        "contract", "avic.driver.ipc",
        "version", 1,
        "message_id", message_id,
        "kind", kind,
        "installation_id", context->scope.installation_id,
        "project_id", context->scope.project_id,
        "station_id", context->scope.station_id,
        "driver_instance_id", context->scope.driver_instance_id,
        "worker_id", context->scope.worker_id,
        "generation", (json_int_t)context->generation,
        "sequence", (json_int_t)(context->outgoing_sequence + 1u),
        "sent_at", sent_at_utc,
        "correlation_id", correlation_id,
        "payload", payload_copy);
    if (response != NULL) ++context->outgoing_sequence;
    return response;
}

avic_mstp_ipc_status avic_mstp_ipc_accept_stop(
    avic_mstp_ipc_context *context, json_t *envelope)
{
    uint64_t generation = 0u, sequence = 0u;
    json_t *payload, *version, *attempt;
    const char *message_id;
    static const char *const stop_fields[] = {
        "stop_version", "lifecycle_attempt_id"
    };
    if (context == NULL || !context->initialized || context->stopping)
        return AVIC_MSTP_IPC_INVALID_STATE;
    if (!validate_common(envelope, "stop", &generation, &sequence))
        return AVIC_MSTP_IPC_INVALID_ENVELOPE;
    if (generation != context->generation)
        return AVIC_MSTP_IPC_GENERATION_MISMATCH;
    if (sequence <= context->incoming_sequence)
        return AVIC_MSTP_IPC_SEQUENCE_REJECTED;
    {
        const char *installation_id = json_string_value(json_object_get(envelope, "installation_id"));
        const char *project_id = json_string_value(json_object_get(envelope, "project_id"));
        const char *station_id = json_string_value(json_object_get(envelope, "station_id"));
        const char *driver_instance_id = json_string_value(json_object_get(envelope, "driver_instance_id"));
        const char *worker_id = json_string_value(json_object_get(envelope, "worker_id"));
        if (installation_id == NULL || project_id == NULL || station_id == NULL ||
            driver_instance_id == NULL || worker_id == NULL ||
            strcmp(installation_id, context->scope.installation_id) != 0 ||
            strcmp(project_id, context->scope.project_id) != 0 ||
            strcmp(station_id, context->scope.station_id) != 0 ||
            strcmp(driver_instance_id, context->scope.driver_instance_id) != 0 ||
            strcmp(worker_id, context->scope.worker_id) != 0)
            return AVIC_MSTP_IPC_SCOPE_MISMATCH;
    }

    payload = json_object_get(envelope, "payload");
    if (!exact_keys(payload, stop_fields, 2u))
        return AVIC_MSTP_IPC_INVALID_STOP_PAYLOAD;
    version = json_object_get(payload, "stop_version");
    attempt = json_object_get(payload, "lifecycle_attempt_id");
    if (!json_is_integer(version) || json_integer_value(version) != STOP_VERSION ||
        !json_is_string(attempt) || json_string_length(attempt) != 36u ||
        !avic_mstp_ipc_uuid_valid(json_string_value(attempt)))
        return AVIC_MSTP_IPC_INVALID_STOP_PAYLOAD;
    message_id = json_string_value(json_object_get(envelope, "message_id"));
    if (message_id == NULL) return AVIC_MSTP_IPC_INVALID_ENVELOPE;

    context->incoming_sequence = sequence;
    memcpy(context->correlation_id, message_id, 37u);
    memcpy(context->lifecycle_attempt_id, json_string_value(attempt), 37u);
    context->stopping = 1;
    return AVIC_MSTP_IPC_OK;
}

static int create_uuid(char output[37])
{
#ifdef _WIN32
    UUID uuid;
    RPC_CSTR text = NULL;
    RPC_STATUS status = UuidCreate(&uuid);
    if ((status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) ||
        UuidToStringA(&uuid, &text) != RPC_S_OK || text == NULL) return 0;
    memcpy(output, text, 36u);
    output[36] = '\0';
    RpcStringFreeA(&text);
#else
    uuid_t uuid;
    uuid_generate_random(uuid);
    uuid_unparse_lower(uuid, output);
#endif
    return 1;
}

json_t *avic_mstp_ipc_build_stop_ack(avic_mstp_ipc_context *context,
                                     const char *sent_at_utc)
{
    char message_id[37];
    json_t *payload, *envelope;
    if (context == NULL || !context->initialized || !context->stopping ||
        context->outgoing_sequence >= (uint64_t)INT64_MAX ||
        !valid_timestamp(sent_at_utc) || !create_uuid(message_id))
        return NULL;
    payload = json_pack("{s:i,s:s}",
        "stop_version", STOP_VERSION,
        "lifecycle_attempt_id", context->lifecycle_attempt_id);
    if (payload == NULL) return NULL;
    envelope = json_pack("{s:s,s:i,s:s,s:s,s:s,s:s,s:s,s:s,s:s,s:I,s:I,s:s,s:s,s:o}",
        "contract", "avic.driver.ipc",
        "version", 1,
        "message_id", message_id,
        "kind", "stop_ack",
        "installation_id", context->scope.installation_id,
        "project_id", context->scope.project_id,
        "station_id", context->scope.station_id,
        "driver_instance_id", context->scope.driver_instance_id,
        "worker_id", context->scope.worker_id,
        "generation", (json_int_t)context->generation,
        "sequence", (json_int_t)(context->outgoing_sequence + 1u),
        "sent_at", sent_at_utc,
        "correlation_id", context->correlation_id,
        "payload", payload);
    if (envelope == NULL) return NULL;
    ++context->outgoing_sequence;
    return envelope;
}
