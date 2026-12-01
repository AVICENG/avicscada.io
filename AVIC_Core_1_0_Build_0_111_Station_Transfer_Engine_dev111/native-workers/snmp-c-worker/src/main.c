#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <limits.h>
#ifdef _WIN32
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#define MAX_FRAME (1024u * 1024u)
#define IPC_FIELD_COUNT 14u

typedef struct {
    char installation[129];
    char project[129];
    char station[129];
    char driver[129];
    char worker[37];
    uint64_t generation;
    uint64_t incoming_sequence;
    uint64_t outgoing_sequence;
    int initialized;
} scope_t;

static int read_exact(uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t count = fread(buffer + done, 1, length - done, stdin);
        if (count == 0) return 0;
        done += count;
    }
    return 1;
}

static int write_frame(json_t *value) {
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (body == NULL) return 0;
    size_t length = strlen(body);
    if (length == 0 || length > MAX_FRAME) {
        free(body);
        return 0;
    }
    uint8_t header[4] = {
        (uint8_t)(length >> 24), (uint8_t)(length >> 16),
        (uint8_t)(length >> 8), (uint8_t)length
    };
    int ok = fwrite(header, 1, sizeof(header), stdout) == sizeof(header)
          && fwrite(body, 1, length, stdout) == length
          && fflush(stdout) == 0;
    free(body);
    return ok;
}

static const char *string_value(json_t *object, const char *key) {
    json_t *value = json_object_get(object, key);
    return json_is_string(value) ? json_string_value(value) : NULL;
}

static int positive_integer(json_t *object, const char *key, uint64_t *out) {
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value) || json_integer_value(value) <= 0) return 0;
    *out = (uint64_t)json_integer_value(value);
    return 1;
}

static int copy_required(char *destination, size_t capacity,
                         json_t *object, const char *key) {
    const char *value = string_value(object, key);
    if (value == NULL || value[0] == '\0' || strlen(value) >= capacity) return 0;
    memcpy(destination, value, strlen(value) + 1);
    return 1;
}

static int valid_uuid(const char *value) {
    if (value == NULL || strlen(value) != 36) return 0;
    for (size_t i = 0; i < 36; ++i) {
        if (i == 8 || i == 13 || i == 18 || i == 23) {
            if (value[i] != '-') return 0;
        } else if (!((value[i] >= '0' && value[i] <= '9')
                  || (value[i] >= 'a' && value[i] <= 'f')
                  || (value[i] >= 'A' && value[i] <= 'F'))) {
            return 0;
        }
    }
    return 1;
}

static int valid_utc_timestamp(const char *value) {
    size_t length;
    if (value == NULL) return 0;
    length = strlen(value);
    if ((length != 20 && length != 24) || value[length - 1] != 'Z' ||
        value[4] != '-' || value[7] != '-' || value[10] != 'T' ||
        value[13] != ':' || value[16] != ':' ||
        (length == 24 && value[19] != '.')) return 0;
    for (size_t i = 0; i < length - 1; ++i) {
        if (i == 4 || i == 7 || i == 10 || i == 13 || i == 16 ||
            (i == 19 && length == 24)) continue;
        if (value[i] < '0' || value[i] > '9') return 0;
    }
    return 1;
}

static int utc_timestamp(char output[21]) {
    time_t now = time(NULL);
    struct tm utc;
#ifdef _WIN32
    if (gmtime_s(&utc, &now) != 0) return 0;
#else
    if (gmtime_r(&now, &utc) == NULL) return 0;
#endif
    return strftime(output, 21, "%Y-%m-%dT%H:%M:%SZ", &utc) == 20;
}

static int make_uuid(char output[37]) {
#ifdef _WIN32
    UUID value;
    RPC_CSTR text = NULL;
    RPC_STATUS status = UuidCreate(&value);
    if (status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) return 0;
    if (UuidToStringA(&value, &text) != RPC_S_OK || text == NULL) return 0;
    memcpy(output, text, 36);
    output[36] = '\0';
    RpcStringFreeA(&text);
#else
    uuid_t value;
    uuid_generate_random(value);
    uuid_unparse_lower(value, output);
#endif
    return 1;
}

/* avic.driver.ipc v1 has exactly fourteen top-level fields. */
static int valid_request_envelope(json_t *request, const char *expected_kind) {
    uint64_t version, sequence;
    const char *kind = string_value(request, "kind");
    json_t *correlation = json_object_get(request, "correlation_id");
    return json_is_object(request)
        && json_object_size(request) == IPC_FIELD_COUNT
        && strcmp(string_value(request, "contract") ? string_value(request, "contract") : "",
                  "avic.driver.ipc") == 0
        && positive_integer(request, "version", &version) && version == 1
        && kind != NULL && (expected_kind == NULL || strcmp(kind, expected_kind) == 0)
        && valid_uuid(string_value(request, "message_id"))
        && positive_integer(request, "sequence", &sequence)
        && valid_utc_timestamp(string_value(request, "sent_at"))
        && json_is_null(correlation)
        && json_is_object(json_object_get(request, "payload"));
}

static int initialize_scope(scope_t *scope, json_t *request) {
    uint64_t generation, sequence;
    if (!valid_request_envelope(request, "initialize")
        || !positive_integer(request, "generation", &generation)
        || !positive_integer(request, "sequence", &sequence) || sequence != 1
        || !copy_required(scope->installation, sizeof(scope->installation), request, "installation_id")
        || !copy_required(scope->project, sizeof(scope->project), request, "project_id")
        || !copy_required(scope->station, sizeof(scope->station), request, "station_id")
        || !copy_required(scope->driver, sizeof(scope->driver), request, "driver_instance_id")
        || !copy_required(scope->worker, sizeof(scope->worker), request, "worker_id")
        || !valid_uuid(scope->worker)) {
        return 0;
    }
    scope->generation = generation;
    scope->incoming_sequence = sequence;
    return 1;
}

static int matches_scope(scope_t *scope, json_t *request) {
    uint64_t generation, sequence;
    if (!valid_request_envelope(request, NULL)
        || !positive_integer(request, "generation", &generation)
        || !positive_integer(request, "sequence", &sequence)
        || generation != scope->generation || sequence <= scope->incoming_sequence
        || strcmp(string_value(request, "installation_id") ? string_value(request, "installation_id") : "",
                  scope->installation) != 0
        || strcmp(string_value(request, "project_id") ? string_value(request, "project_id") : "",
                  scope->project) != 0
        || strcmp(string_value(request, "station_id") ? string_value(request, "station_id") : "",
                  scope->station) != 0
        || strcmp(string_value(request, "driver_instance_id") ? string_value(request, "driver_instance_id") : "",
                  scope->driver) != 0
        || strcmp(string_value(request, "worker_id") ? string_value(request, "worker_id") : "",
                  scope->worker) != 0) {
        return 0;
    }
    scope->incoming_sequence = sequence;
    return 1;
}

static int send_response(scope_t *scope, json_t *request,
                         const char *kind, json_t *payload) {
    if (scope->outgoing_sequence >= (uint64_t)INT64_MAX || payload == NULL) {
        if (payload != NULL) json_decref(payload);
        return 0;
    }
    json_t *response = json_deep_copy(request);
    char message_id[37];
    char sent_at[21];
    if (response == NULL || !make_uuid(message_id) || !utc_timestamp(sent_at)) {
        if (response != NULL) json_decref(response);
        json_decref(payload);
        return 0;
    }
    const char *request_id = string_value(request, "message_id");
    if (request_id == NULL
        || json_object_set_new(response, "message_id", json_string(message_id)) != 0
        || json_object_set_new(response, "kind", json_string(kind)) != 0
        || json_object_set_new(response, "sequence",
                               json_integer((json_int_t)(scope->outgoing_sequence + 1))) != 0
        || json_object_set_new(response, "sent_at", json_string(sent_at)) != 0
        || json_object_set_new(response, "correlation_id", json_string(request_id)) != 0
        || json_object_set_new(response, "payload", payload) != 0) {
        json_decref(response);
        return 0;
    }
    scope->outgoing_sequence++;
    int ok = write_frame(response);
    json_decref(response);
    return ok;
}

static int send_message(scope_t *scope, json_t *request,
                        const char *kind, const char *message) {
    json_t *payload = json_object();
    if (payload == NULL) return 0;
    if (message != NULL
        && json_object_set_new(payload, "message", json_string(message)) != 0) {
        json_decref(payload);
        return 0;
    }
    return send_response(scope, request, kind, payload);
}

static int exact_stop_payload(json_t *payload, const char **attempt) {
    json_t *version = json_object_get(payload, "stop_version");
    json_t *id = json_object_get(payload, "lifecycle_attempt_id");
    if (!json_is_object(payload) || json_object_size(payload) != 2
        || !json_is_integer(version) || json_integer_value(version) != 1
        || !json_is_string(id) || !valid_uuid(json_string_value(id))) return 0;
    *attempt = json_string_value(id);
    return 1;
}

int main(void) {
    scope_t scope;
    memset(&scope, 0, sizeof(scope));

    for (;;) {
        int first = fgetc(stdin);
        if (first == EOF) return feof(stdin) ? 0 : 2;

        uint8_t header[4] = {(uint8_t)first, 0, 0, 0};
        if (!read_exact(header + 1, 3)) return 2;
        uint32_t length = ((uint32_t)header[0] << 24)
                        | ((uint32_t)header[1] << 16)
                        | ((uint32_t)header[2] << 8)
                        | (uint32_t)header[3];
        if (length == 0 || length > MAX_FRAME) return 2;

        char *body = (char *)malloc(length);
        if (body == NULL) return 2;
        if (!read_exact((uint8_t *)body, length)) {
            free(body);
            return 2;
        }
        json_error_t error;
        json_t *request = json_loadb(body, length, JSON_REJECT_DUPLICATES, &error);
        free(body);
        if (request == NULL || !json_is_object(request)) {
            if (request != NULL) json_decref(request);
            return 2;
        }

        const char *kind = string_value(request, "kind");
        int ok = 0;
        if (!scope.initialized) {
            json_t *payload = json_object_get(request, "payload");
            uint64_t handshake_version = 0;
            const char *driver_id = string_value(payload, "driver_id");
            if (initialize_scope(&scope, request)
                && driver_id != NULL && strcmp(driver_id, "snmp") == 0
                && positive_integer(payload, "handshake_version", &handshake_version)
                && handshake_version == 1) {
                scope.initialized = 1;
                json_t *ready = json_pack(
                    "{s:s,s:s,s:s,s:o}",
                    "driver_id", "snmp",
                    "package_version", "0.1.0",
                    "ipc_contract_version", "1.0",
                    "capabilities", json_pack("[s]", "diagnostics.read"));
                ok = send_response(&scope, request, "ready", ready);
            }
        } else if (matches_scope(&scope, request)) {
            json_t *payload = json_object_get(request, "payload");
            if (kind != NULL && strcmp(kind, "heartbeat") == 0) {
                const char *nonce = string_value(payload, "nonce");
                json_t *ack = json_object();
                if (nonce != NULL && *nonce != '\0' && strlen(nonce) <= 128
                    && ack != NULL
                    && json_object_set_new(ack, "heartbeat_version", json_integer(1)) == 0
                    && json_object_set_new(ack, "nonce", json_string(nonce)) == 0) {
                    ok = send_response(&scope, request, "heartbeat_ack", ack);
                } else if (ack != NULL) {
                    json_decref(ack);
                }
            } else if (kind != NULL && strcmp(kind, "configure") == 0) {
                const char *host = string_value(payload, "remote_host");
                const char *profile = string_value(payload, "credential_profile");
                if (host != NULL && *host != '\0' && profile != NULL && *profile != '\0') {
                    ok = send_message(&scope, request, "configured",
                        "target and credential profile accepted; secret material is not accepted over ordinary configuration IPC");
                }
            } else if (kind != NULL && strcmp(kind, "poll") == 0) {
                ok = send_message(&scope, request, "not_ready",
                    "SNMP UDP polling, SNMPv3 security and SecretStore delivery are not implemented");
            } else if (kind != NULL && strcmp(kind, "stop") == 0) {
                json_t *stopped = json_pack("{s:s}", "state", "STOPPED");
                ok = send_response(&scope, request, "status", stopped);
            } else if (kind != NULL && strcmp(kind, "stop") == 0) {
                const char *attempt = NULL;
                if (!exact_stop_payload(payload, &attempt)) {
                    json_decref(request);
                    return 3;
                }
                json_t *ack = json_pack("{s:i,s:s}",
                    "stop_version", 1, "lifecycle_attempt_id", attempt);
                ok = send_response(&scope, request, "stop_ack", ack);
                json_decref(request);
                return ok ? 0 : 4;
            } else if (kind != NULL && strcmp(kind, "shutdown") == 0) {
                json_t *error = json_pack("{s:s,s:s}",
                    "code", "STOP_ACK_REQUIRED",
                    "message", "Use correlated STOP v1; shutdown is not a supported lifecycle command");
                ok = send_response(&scope, request, "error", error);
            } else if (kind != NULL && strcmp(kind, "start") == 0) {
                ok = send_message(&scope, request, "error",
                    "SNMP polling is not implemented; Worker remains fail-closed");
            }
        }

        json_decref(request);
        if (!ok) return 3;
    }
}
