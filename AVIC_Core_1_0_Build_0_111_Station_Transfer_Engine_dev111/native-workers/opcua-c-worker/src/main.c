#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <errno.h>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <windows.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#define MAX_FRAME (1024u * 1024u)
#define MAX_ID 128u

typedef struct {
    char installation_id[MAX_ID], project_id[MAX_ID], station_id[MAX_ID];
    char driver_instance_id[MAX_ID], worker_id[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized, supervisor_handshake, configured, started, stopping;
} worker_t;

static int read_exact(FILE *stream, uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fread(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return 1;
}
static int read_frame(json_t **out) {
    uint8_t h[4];
    int first = fgetc(stdin);
    if (first == EOF) return feof(stdin) ? 0 : -1;
    h[0] = (uint8_t)first;
    if (!read_exact(stdin, h + 1, 3)) return -1;
    uint32_t n = ((uint32_t)h[0] << 24) | ((uint32_t)h[1] << 16) |
                 ((uint32_t)h[2] << 8) | h[3];
    if (n == 0 || n > MAX_FRAME) return -1;
    char *body = (char *)malloc((size_t)n);
    if (!body) return -1;
    if (!read_exact(stdin, (uint8_t *)body, n)) { free(body); return -1; }
    json_error_t error;
    *out = json_loadb(body, n, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return *out && json_is_object(*out) ? 1 : -1;
}
static int write_exact(FILE *stream, const uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fwrite(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return fflush(stream) == 0;
}
static int write_frame(json_t *value) {
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) return 0;
    size_t n = strlen(body);
    if (!n || n > MAX_FRAME) { free(body); return 0; }
    uint8_t h[4] = {(uint8_t)(n >> 24), (uint8_t)(n >> 16),
                    (uint8_t)(n >> 8), (uint8_t)n};
    int ok = write_exact(stdout, h, sizeof(h)) &&
             write_exact(stdout, (const uint8_t *)body, n);
    free(body);
    return ok;
}
static int make_uuid(char out[37]) {
#ifdef _WIN32
    UUID id; RPC_CSTR text = NULL;
    RPC_STATUS status = UuidCreate(&id);
    if ((status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) ||
        UuidToStringA(&id, &text) != RPC_S_OK || !text) return 0;
    memcpy(out, (const char *)text, 36); out[36] = '\0'; RpcStringFreeA(&text);
#else
    uuid_t id; uuid_generate_random(id); uuid_unparse_lower(id, out);
#endif
    return 1;
}
static void utc_now(char out[32]) {
    time_t now = time(NULL); struct tm value;
#ifdef _WIN32
    gmtime_s(&value, &now);
#else
    gmtime_r(&now, &value);
#endif
    (void)strftime(out, 32, "%Y-%m-%dT%H:%M:%SZ", &value);
}
static const char *get_string(const json_t *o, const char *key) {
    json_t *v = json_object_get((json_t *)o, key);
    return json_is_string(v) ? json_string_value(v) : NULL;
}
static int get_integer(const json_t *o, const char *key, json_int_t *out) {
    json_t *v = json_object_get((json_t *)o, key);
    if (!json_is_integer(v)) return 0;
    *out = json_integer_value(v); return 1;
}
static int copy_string(char *dst, size_t cap, const char *src) {
    if (!src || !*src || strlen(src) >= cap) return 0;
    memcpy(dst, src, strlen(src) + 1); return 1;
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
static int copy_scope(worker_t *w, json_t *r) {
    json_int_t generation;
    if (!copy_string(w->installation_id, sizeof(w->installation_id), get_string(r, "installation_id")) ||
        !copy_string(w->project_id, sizeof(w->project_id), get_string(r, "project_id")) ||
        !copy_string(w->station_id, sizeof(w->station_id), get_string(r, "station_id")) ||
        !copy_string(w->driver_instance_id, sizeof(w->driver_instance_id), get_string(r, "driver_instance_id")) ||
        !copy_string(w->worker_id, sizeof(w->worker_id), get_string(r, "worker_id")) ||
        !valid_uuid(w->worker_id) || !get_integer(r, "generation", &generation) ||
        generation <= 0) return 0;
    w->generation = (uint64_t)generation;
    return 1;
}
static int scope_matches(worker_t *w, json_t *r) {
    json_int_t generation;
    return get_integer(r, "generation", &generation) && generation > 0 &&
        (uint64_t)generation == w->generation &&
        get_string(r, "installation_id") && strcmp(get_string(r, "installation_id"), w->installation_id) == 0 &&
        get_string(r, "project_id") && strcmp(get_string(r, "project_id"), w->project_id) == 0 &&
        get_string(r, "station_id") && strcmp(get_string(r, "station_id"), w->station_id) == 0 &&
        get_string(r, "driver_instance_id") && strcmp(get_string(r, "driver_instance_id"), w->driver_instance_id) == 0 &&
        get_string(r, "worker_id") && strcmp(get_string(r, "worker_id"), w->worker_id) == 0;
}
static int endpoint_allowed(const char *endpoint) {
    if (!endpoint || strncmp(endpoint, "opc.tcp://", 10) != 0 ||
        strchr(endpoint, '?') || strchr(endpoint, '#')) return 0;
    const char *authority = endpoint + 10;
    const char *end = strpbrk(authority, "/?#");
    size_t length = end ? (size_t)(end - authority) : strlen(authority);
    if (!length || length > 255 || memchr(authority, '@', length)) return 0;
    for (size_t i = 0; i < length; ++i) {
        unsigned char ch = (unsigned char)authority[i];
        if (ch <= 0x20 || ch == 0x7f) return 0;
    }
    const char *port_text = NULL;
    if (authority[0] == '[') {
        const char *close = (const char *)memchr(authority, ']', length);
        if (!close || close + 1 >= authority + length || close[1] != ':') return 0;
        port_text = close + 2;
    } else {
        const char *colon = (const char *)memchr(authority, ':', length);
        if (!colon || colon == authority ||
            memchr(colon + 1, ':', (size_t)((authority + length) - (colon + 1)))) return 0;
        port_text = colon + 1;
    }
    if (!port_text || port_text >= authority + length) return 0;
    size_t n = (size_t)((authority + length) - port_text);
    if (!n || n >= 8) return 0;
    char port[8]; memcpy(port, port_text, n); port[n] = '\0';
    for (size_t i = 0; i < n; ++i)
        if (port[i] < '0' || port[i] > '9') return 0;
    char *tail = NULL;
    unsigned long value = strtoul(port, &tail, 10);
    return tail != port && *tail == '\0' && value >= 1 && value <= 65535;
}

static int only_keys(json_t *o, const char *const *keys, size_t count) {
    if (!json_is_object(o)) return 0;
    const char *key; json_t *value;
    json_object_foreach(o, key, value) {
        (void)value; int found = 0;
        for (size_t i = 0; i < count; ++i)
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        if (!found) return 0;
    }
    return 1;
}
static json_t *make_response(worker_t *w, json_t *request,
                             const char *kind, json_t *payload) {
    json_t *reply = json_deep_copy(request);
    char id[37], stamp[32];
    if (!reply || !make_uuid(id)) { if (reply) json_decref(reply); return NULL; }
    utc_now(stamp);
    json_object_set_new(reply, "message_id", json_string(id));
    json_object_set_new(reply, "kind", json_string(kind));
    json_object_set_new(reply, "sequence", json_integer((json_int_t)++w->outgoing_sequence));
    json_object_set_new(reply, "sent_at", json_string(stamp));
    json_object_set_new(reply, "correlation_id",
                        json_deep_copy(json_object_get(request, "message_id")));
    json_object_set_new(reply, "payload", payload ? payload : json_object());
    return reply;
}
static int send_response(worker_t *w, json_t *request, const char *kind, json_t *payload) {
    json_t *reply = make_response(w, request, kind, payload);
    if (!reply) return 0;
    int ok = write_frame(reply);
    json_decref(reply);
    return ok;
}
static int valid_envelope(json_t *r) {
    json_int_t version, sequence;
    const char *contract = get_string(r, "contract");
    const char *sent_at = get_string(r, "sent_at");
    return contract && strcmp(contract, "avic.driver.ipc") == 0 &&
        get_integer(r, "version", &version) && version == 1 &&
        get_integer(r, "sequence", &sequence) && sequence > 0 &&
        valid_uuid(get_string(r, "message_id")) &&
        sent_at && strlen(sent_at) >= 20 && sent_at[strlen(sent_at)-1] == 'Z' &&
        json_is_object(json_object_get(r, "payload"));
}

static int bounded_text(const char *value, size_t max_length) {
    if (!value || !*value || strlen(value) > max_length) return 0;
    for (const unsigned char *p = (const unsigned char *)value; *p; ++p)
        if (*p < 0x20 || *p == 0x7f) return 0;
    return 1;
}
static int valid_point_id(const char *value) {
    if (!bounded_text(value, 128)) return 0;
    for (const unsigned char *p = (const unsigned char *)value; *p; ++p) {
        if (!( (*p >= 'a' && *p <= 'z') || (*p >= 'A' && *p <= 'Z') ||
               (*p >= '0' && *p <= '9') || *p == '_' || *p == '-' ||
               *p == '.' || *p == ':' ))
            return 0;
    }
    return 1;
}
static int valid_binding(json_t *binding) {
    static const char *const keys[] = {
        "point_id", "namespace_uri", "identifier_type",
        "identifier_value", "attribute_id"
    };
    json_int_t attribute_id;
    const char *ns, *type, *value;
    if (!only_keys(binding, keys, sizeof(keys) / sizeof(keys[0])) ||
        !valid_point_id(get_string(binding, "point_id")) ||
        !(ns = get_string(binding, "namespace_uri")) ||
        !bounded_text(ns, 512) ||
        !(strncmp(ns, "urn:", 4) == 0 || strncmp(ns, "http://", 7) == 0 ||
          strncmp(ns, "https://", 8) == 0) ||
        !(type = get_string(binding, "identifier_type")) ||
        !(value = get_string(binding, "identifier_value")) ||
        !bounded_text(value, 512) ||
        !get_integer(binding, "attribute_id", &attribute_id) || attribute_id != 13)
        return 0;
    if (strcmp(type, "numeric") == 0) {
        if (!*value) return 0;
        unsigned long long number = 0;
        for (const unsigned char *p = (const unsigned char *)value; *p; ++p) {
            if (*p < '0' || *p > '9') return 0;
            unsigned digit = (unsigned)(*p - '0');
            if (number > (4294967295ULL - digit) / 10ULL) return 0;
            number = number * 10ULL + digit;
        }
        return 1;
    }
    if (strcmp(type, "string") == 0) return 1;
    if (strcmp(type, "guid") == 0) return valid_uuid(value);
    if (strcmp(type, "opaque") == 0) {
        /* Canonical padded Base64 is validated by the UA binding layer in DEV4. */
        return strlen(value) <= 512;
    }
    return 0;
}
static int valid_bindings(json_t *bindings) {
    if (!json_is_array(bindings) || json_array_size(bindings) > 4096) return 0;
    size_t count = json_array_size(bindings);
    for (size_t i = 0; i < count; ++i) {
        json_t *current = json_array_get(bindings, i);
        if (!valid_binding(current)) return 0;
        const char *point = get_string(current, "point_id");
        for (size_t j = 0; j < i; ++j) {
            const char *previous = get_string(json_array_get(bindings, j), "point_id");
            if (previous && strcmp(previous, point) == 0) return 0;
        }
    }
    return 1;
}
static int bounded_integer(json_t *object, const char *key,
                           json_int_t minimum, json_int_t maximum) {
    json_int_t value;
    return get_integer(object, key, &value) && value >= minimum && value <= maximum;
}
static int valid_limits(json_t *limits) {
    static const char *const keys[] = {
        "connect_timeout_ms", "request_timeout_ms", "max_bindings",
        "max_notifications", "max_payload_bytes", "publishing_interval_ms",
        "queue_size", "reconnect_max_ms"
    };
    return only_keys(limits, keys, sizeof(keys) / sizeof(keys[0])) &&
        bounded_integer(limits, "connect_timeout_ms", 100, 60000) &&
        bounded_integer(limits, "request_timeout_ms", 100, 120000) &&
        bounded_integer(limits, "max_bindings", 1, 4096) &&
        bounded_integer(limits, "max_notifications", 1, 100000) &&
        bounded_integer(limits, "max_payload_bytes", 1024, 1048576) &&
        bounded_integer(limits, "publishing_interval_ms", 100, 3600000) &&
        bounded_integer(limits, "queue_size", 1, 10000) &&
        bounded_integer(limits, "reconnect_max_ms", 1000, 300000);
}

static int process(worker_t *w, json_t *r, int *stop_after_ack) {
    const char *kind = get_string(r, "kind");
    json_t *p = json_object_get(r, "payload");
    json_int_t seq;
    if (!valid_envelope(r) || !kind || !get_integer(r, "sequence", &seq)) return 0;
    if (!w->initialized) {
        if (strcmp(kind, "initialize") != 0 || !copy_scope(w, r)) return 0;
        w->initialized = 1;
    } else if (!scope_matches(w, r)) return 0;
    if ((uint64_t)seq <= w->incoming_sequence) return 0;
    w->incoming_sequence = (uint64_t)seq;

    if (strcmp(kind, "initialize") == 0) {
        json_int_t handshake;
        const char *driver = get_string(p, "driver_id");
        if (!get_integer(p, "handshake_version", &handshake) || handshake != 1 ||
            !driver || strcmp(driver, "opcua") != 0) return 0;
        w->supervisor_handshake = 1;
        return send_response(w, r, "ready",
            json_pack("{s:s,s:s,s:s,s:o}", "driver_id", "opcua",
                      "package_version", "0.1.0", "ipc_contract_version", "1.0",
                      "capabilities", json_pack("[s,s,s]", "opcua.browse",
                                                "opcua.read", "opcua.subscribe")));
    }
    if (!w->supervisor_handshake) return 0;

    if (strcmp(kind, "configure") == 0) {
        static const char *const allowed[] = {
            "endpoint", "application_uri", "security_policy_uri",
            "security_mode", "server_trust_ref", "client_identity_ref",
            "bindings", "limits"
        };
        /* References are opaque Host-issued IDs; secrets and filesystem paths are forbidden. */
        if (w->started || !only_keys(p, allowed, sizeof(allowed)/sizeof(allowed[0])) ||
            !endpoint_allowed(get_string(p, "endpoint")) ||
            !get_string(p, "application_uri") || strncmp(get_string(p, "application_uri"), "urn:", 4) != 0 ||
            !get_string(p, "security_policy_uri") ||
            (strcmp(get_string(p, "security_policy_uri"),
                    "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256") != 0 &&
             strcmp(get_string(p, "security_policy_uri"),
                    "http://opcfoundation.org/UA/SecurityPolicy#Aes128_Sha256_RsaOaep") != 0 &&
             strcmp(get_string(p, "security_policy_uri"),
                    "http://opcfoundation.org/UA/SecurityPolicy#Aes256_Sha256_RsaPss") != 0) ||
            !get_string(p, "security_mode") ||
            (strcmp(get_string(p, "security_mode"), "Sign") != 0 &&
             strcmp(get_string(p, "security_mode"), "SignAndEncrypt") != 0) ||
            !get_string(p, "server_trust_ref") || !get_string(p, "client_identity_ref") ||
            !valid_bindings(json_object_get(p, "bindings")) ||
            !valid_limits(json_object_get(p, "limits")) ||
            json_array_size(json_object_get(p, "bindings")) >
                (size_t)json_integer_value(json_object_get(json_object_get(p, "limits"), "max_bindings")))
            return send_response(w, r, "error", json_pack("{s:s}",
                "code", "INVALID_CONFIGURATION"));
        w->configured = 1;
        return send_response(w, r, "configured", json_pack("{s:b,s:b}",
            "configured", 1, "field_io_enabled", 0));
    }
    if (strcmp(kind, "start") == 0) {
        /* Do not report RUNNING until the open62541 session engine is integrated. */
        return send_response(w, r, "error", json_pack("{s:s,s:s}",
            "code", "OPCUA_ENGINE_NOT_LINKED",
            "message", "DEV2 lifecycle shell has no protocol session engine"));
    }
    if (strcmp(kind, "get_status") == 0) {
        return send_response(w, r, "status", json_pack("{s:s,s:b,s:b}",
            "state", w->started ? "RUNNING" : "STOPPED",
            "configured", w->configured, "field_io_enabled", 0));
    }
    if (strcmp(kind, "stop") == 0) {
        static const char *const stop_keys[] = {"stop_version", "lifecycle_attempt_id"};
        json_int_t stop_version;
        const char *attempt = get_string(p, "lifecycle_attempt_id");
        if (!only_keys(p, stop_keys, 2) ||
            !get_integer(p, "stop_version", &stop_version) || stop_version != 1 ||
            !valid_uuid(attempt)) return 0;
        w->started = 0; w->stopping = 1;
        json_t *ack = json_pack("{s:i,s:s}", "stop_version", 1,
                                "lifecycle_attempt_id", attempt);
        if (!send_response(w, r, "stop_ack", ack)) return 0;
        *stop_after_ack = 1;
        return 1;
    }
    if (strcmp(kind, "write") == 0 || strcmp(kind, "call") == 0)
        return send_response(w, r, "error", json_pack("{s:s}",
            "code", "OPCUA_WRITE_DISABLED"));
    return send_response(w, r, "error", json_pack("{s:s}",
        "code", "UNKNOWN_COMMAND"));
}
static int wait_for_eof(void) {
    int ch = fgetc(stdin);
    if (ch == EOF && feof(stdin)) return 1;
    return 0; /* STOP v1 forbids any trailing frame or byte after ACK. */
}
int main(void) {
#ifdef _WIN32
    if (_setmode(_fileno(stdin), _O_BINARY) == -1 ||
        _setmode(_fileno(stdout), _O_BINARY) == -1) return 4;
#endif
    worker_t worker; memset(&worker, 0, sizeof(worker));
    for (;;) {
        json_t *request = NULL;
        int status = read_frame(&request);
        if (status == 0) return worker.stopping ? 0 : (worker.initialized ? 2 : 0);
        if (status < 0) { fprintf(stderr, "OPC UA C Worker: malformed IPC frame\n"); return 2; }
        int stop_after_ack = 0;
        int ok = process(&worker, request, &stop_after_ack);
        json_decref(request);
        if (!ok) { fprintf(stderr, "OPC UA C Worker: rejected IPC command\n"); return 3; }
        if (stop_after_ack) return wait_for_eof() ? 0 : 5;
    }
}
