#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#define MAX_FRAME (1024u * 1024u)
#define IPC_FIELDS 14u

typedef struct {
    char installation[129], project[129], station[129];
    char driver[129], worker[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized;
} worker_t;

static int readn(uint8_t *p, size_t n) {
    size_t done = 0;
    while (done < n) {
        size_t got = fread(p + done, 1, n - done, stdin);
        if (!got) return 0;
        done += got;
    }
    return 1;
}

static int writej(json_t *j) {
    char *body = json_dumps(j, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) return 0;
    size_t n = strlen(body);
    uint8_t h[4] = {(uint8_t)(n >> 24), (uint8_t)(n >> 16),
                    (uint8_t)(n >> 8), (uint8_t)n};
    int ok = n > 0 && n <= MAX_FRAME &&
        fwrite(h, 1, 4, stdout) == 4 &&
        fwrite(body, 1, n, stdout) == n && fflush(stdout) == 0;
    free(body);
    return ok;
}

static int copy_string(char *dst, size_t cap, json_t *obj, const char *key) {
    json_t *v = json_object_get(obj, key);
    if (!json_is_string(v)) return 0;
    const char *s = json_string_value(v);
    size_t n = json_string_length(v);
    if (!s || n == 0 || n >= cap || strlen(s) != n) return 0;
    memcpy(dst, s, n + 1);
    return 1;
}

static int positive_u64(json_t *obj, const char *key, uint64_t *out) {
    json_t *v = json_object_get(obj, key);
    if (!json_is_integer(v) || json_integer_value(v) <= 0) return 0;
    *out = (uint64_t)json_integer_value(v);
    return 1;
}

static int valid_uuid(const char *s) {
    if (!s || strlen(s) != 36) return 0;
    for (size_t i = 0; i < 36; ++i) {
        if (i == 8 || i == 13 || i == 18 || i == 23) {
            if (s[i] != '-') return 0;
        } else if (!((s[i] >= '0' && s[i] <= '9') ||
                     (s[i] >= 'a' && s[i] <= 'f') ||
                     (s[i] >= 'A' && s[i] <= 'F'))) return 0;
    }
    return 1;
}

static int make_uuid(char out[37]) {
#ifdef _WIN32
    UUID id;
    RPC_CSTR text = NULL;
    RPC_STATUS status = UuidCreate(&id);
    if ((status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) ||
        UuidToStringA(&id, &text) != RPC_S_OK || !text) return 0;
    memcpy(out, text, 36);
    out[36] = '\0';
    RpcStringFreeA(&text);
#else
    uuid_t id;
    uuid_generate_random(id);
    uuid_unparse_lower(id, out);
#endif
    return 1;
}

static int utc_now(char out[32]) {
    time_t now = time(NULL);
    struct tm value;
#ifdef _WIN32
    if (gmtime_s(&value, &now) != 0) return 0;
#else
    if (!gmtime_r(&now, &value)) return 0;
#endif
    return strftime(out, 32, "%Y-%m-%dT%H:%M:%SZ", &value) != 0;
}

static int valid_utc_timestamp(const char *s) {
    size_t length;
    if (!s) return 0;
    length = strlen(s);
    if (length < 20 || s[length - 1] != 'Z') return 0;
    size_t body = length - 1;
    if (body < 19 || s[4] != '-' || s[7] != '-' ||
        s[10] != 'T' || s[13] != ':' || s[16] != ':') return 0;
    for (size_t i = 0; i < body; ++i) {
        if (i == 4 || i == 7 || i == 10 || i == 13 || i == 16) continue;
        if (i == 19 && body > 19 && s[i] == '.') continue;
        if (s[i] < '0' || s[i] > '9') return 0;
    }
    return body == 19 || (body >= 21 && s[19] == '.');
}

static int validate_envelope(json_t *j, uint64_t *sequence) {
    static const char *required[IPC_FIELDS] = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload"
    };
    if (!json_is_object(j) || json_object_size(j) != IPC_FIELDS) return 0;
    for (size_t i = 0; i < IPC_FIELDS; ++i)
        if (!json_object_get(j, required[i])) return 0;

    json_t *contract = json_object_get(j, "contract");
    json_t *version = json_object_get(j, "version");
    json_t *message_id = json_object_get(j, "message_id");
    json_t *kind = json_object_get(j, "kind");
    json_t *sent_at = json_object_get(j, "sent_at");
    json_t *correlation = json_object_get(j, "correlation_id");
    json_t *payload = json_object_get(j, "payload");
    json_t *stamp;
    if (!json_is_string(contract) ||
        strcmp(json_string_value(contract), "avic.driver.ipc") != 0 ||
        !json_is_integer(version) || json_integer_value(version) != 1 ||
        !json_is_string(message_id) ||
        !valid_uuid(json_string_value(message_id)) ||
        !json_is_string(kind) || !*json_string_value(kind) ||
        !json_is_string(sent_at) ||
        !valid_utc_timestamp(json_string_value(sent_at)) ||
        !(json_is_null(correlation)) ||
        !json_is_object(payload) ||
        !positive_u64(j, "generation", &(uint64_t){0}) ||
        !positive_u64(j, "sequence", sequence)) return 0;
    stamp = json_object_get(j, "sent_at");
    return stamp != NULL;
}

static int initialize_scope(worker_t *w, json_t *j) {
    return copy_string(w->installation, sizeof(w->installation), j, "installation_id") &&
        copy_string(w->project, sizeof(w->project), j, "project_id") &&
        copy_string(w->station, sizeof(w->station), j, "station_id") &&
        copy_string(w->driver, sizeof(w->driver), j, "driver_instance_id") &&
        copy_string(w->worker, sizeof(w->worker), j, "worker_id") &&
        valid_uuid(w->worker) &&
        positive_u64(j, "generation", &w->generation);
}

static int scope_matches(const worker_t *w, json_t *j) {
    uint64_t generation = 0;
    const char *keys[] = {"installation_id", "project_id", "station_id",
                          "driver_instance_id", "worker_id"};
    const char *expected[] = {w->installation, w->project, w->station,
                              w->driver, w->worker};
    if (!positive_u64(j, "generation", &generation) ||
        generation != w->generation) return 0;
    for (size_t i = 0; i < 5; ++i) {
        json_t *v = json_object_get(j, keys[i]);
        if (!json_is_string(v) || strcmp(json_string_value(v), expected[i]) != 0)
            return 0;
    }
    return 1;
}

static json_t *make_response(worker_t *w, json_t *request,
                             const char *kind, json_t *payload) {
    json_t *response = json_deep_copy(request);
    char id[37], stamp[32];
    if (!response || !make_uuid(id) || !utc_now(stamp)) {
        if (response) json_decref(response);
        return NULL;
    }
    json_object_set_new(response, "message_id", json_string(id));
    json_object_set_new(response, "kind", json_string(kind));
    json_object_set_new(response, "sequence",
                        json_integer((json_int_t)++w->outgoing_sequence));
    json_object_set_new(response, "sent_at", json_string(stamp));
    json_object_set_new(response, "correlation_id",
                        json_deep_copy(json_object_get(request, "message_id")));
    json_object_set_new(response, "payload", payload ? payload : json_object());
    return response;
}

static int send_response(worker_t *w, json_t *request,
                         const char *kind, json_t *payload) {
    json_t *response = make_response(w, request, kind, payload);
    if (!response) return 0;
    int ok = writej(response);
    json_decref(response);
    return ok;
}

static int exact_stop_payload(json_t *payload, const char **attempt) {
    json_t *version = json_object_get(payload, "stop_version");
    json_t *id = json_object_get(payload, "lifecycle_attempt_id");
    if (json_object_size(payload) != 2 || !json_is_integer(version) ||
        json_integer_value(version) != 1 || !json_is_string(id) ||
        !valid_uuid(json_string_value(id))) return 0;
    *attempt = json_string_value(id);
    return 1;
}

int main(void) {
    worker_t w;
    memset(&w, 0, sizeof(w));
    for (;;) {
        int first = fgetc(stdin);
        if (first == EOF) return feof(stdin) ? 0 : 2;
        uint8_t h[4] = {(uint8_t)first, 0, 0, 0};
        if (!readn(h + 1, 3)) return 2;
        uint32_t n = ((uint32_t)h[0] << 24) | ((uint32_t)h[1] << 16) |
                     ((uint32_t)h[2] << 8) | h[3];
        if (!n || n > MAX_FRAME) return 2;
        char *body = (char *)malloc(n);
        if (!body) return 2;
        if (!readn((uint8_t *)body, n)) { free(body); return 2; }
        json_error_t error;
        json_t *request = json_loadb(body, n, JSON_REJECT_DUPLICATES, &error);
        free(body);
        if (!request || !json_is_object(request)) {
            if (request) json_decref(request);
            return 2;
        }

        uint64_t sequence = 0;
        if (!validate_envelope(request, &sequence)) {
            json_decref(request);
            return 3;
        }
        const char *kind = json_string_value(json_object_get(request, "kind"));
        json_t *payload = json_object_get(request, "payload");
        int ok = 0;

        if (!w.initialized) {
            json_t *driver = json_object_get(payload, "driver_id");
            uint64_t handshake = 0;
            if (strcmp(kind, "initialize") == 0 && sequence == 1 &&
                json_is_string(driver) &&
                strcmp(json_string_value(driver), "snmp") == 0 &&
                positive_u64(payload, "handshake_version", &handshake) &&
                handshake == 1 && initialize_scope(&w, request)) {
                w.initialized = 1;
                w.incoming_sequence = sequence;
                ok = send_response(&w, request, "ready",
                    json_pack("{s:s}", "message", "SNMP C Worker READY v1; BER codec loaded"));
            }
        } else if (scope_matches(&w, request) &&
                   sequence > w.incoming_sequence) {
            w.incoming_sequence = sequence;
            if (strcmp(kind, "heartbeat") == 0) {
                ok = send_response(&w, request, "heartbeat_ack", json_object());
            } else if (strcmp(kind, "configure") == 0) {
                json_t *host = json_object_get(payload, "remote_host");
                json_t *profile = json_object_get(payload, "credential_profile");
                if (json_is_string(host) && *json_string_value(host) &&
                    json_is_string(profile) && *json_string_value(profile)) {
                    ok = send_response(&w, request, "configured",
                        json_pack("{s:s}", "message",
                          "target and credential profile accepted; secret material is not accepted over ordinary configuration IPC"));
                }
            } else if (strcmp(kind, "poll") == 0) {
                ok = send_response(&w, request, "not_ready",
                    json_pack("{s:s}", "message",
                      "UDP polling, SNMPv3 security and SecretStore delivery are not yet implemented"));
            } else if (strcmp(kind, "stop") == 0) {
                const char *attempt = NULL;
                if (exact_stop_payload(payload, &attempt)) {
                    json_t *ack = json_pack("{s:i,s:s}",
                        "stop_version", 1, "lifecycle_attempt_id", attempt);
                    ok = ack && send_response(&w, request, "stop_ack", ack);
                    json_decref(request);
                    return ok ? 0 : 4;
                }
            } else if (strcmp(kind, "shutdown") == 0) {
                json_t *stop_error = json_pack("{s:s,s:s}",
                    "code", "STOP_ACK_REQUIRED",
                    "message", "Use correlated STOP v1; shutdown is not a supported lifecycle command");
                ok = stop_error && send_response(&w, request, "error", stop_error);
                if (stop_error) json_decref(stop_error);
            }
        }

        json_decref(request);
        if (!ok) return 3;
    }
}
