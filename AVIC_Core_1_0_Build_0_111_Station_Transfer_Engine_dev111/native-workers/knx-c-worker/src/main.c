#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <fcntl.h>
#include <io.h>
#include <rpc.h>
#include <windows.h>
typedef SOCKET socket_t;
#define CLOSE_SOCKET closesocket
#else
#include <sys/types.h>
#include <sys/socket.h>
#include <sys/select.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <unistd.h>
#include <uuid/uuid.h>
typedef int socket_t;
#define INVALID_SOCKET (-1)
#define SOCKET_ERROR (-1)
#define CLOSE_SOCKET close
#endif
#include "knxnetip_codec.h"
#include "tunneling_transport.h"
#include "telemetry_publisher.h"

#define MAX_CONTROL_FRAME (1024u * 1024u)
#define DEFAULT_KNX_PORT 3671u
#define DEFAULT_MULTICAST "224.0.23.12"
#define MAX_KNX_POINT_BINDINGS 4096u

typedef struct {
    char point_id[129];
    char dpt[16];
    uint16_t group_address;
} point_binding_t;

typedef struct {
    char installation_id[129], project_id[129], station_id[129];
    char driver_instance_id[129], worker_id[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized, ready, configured, started;
    socket_t socket_fd;
    unsigned local_port;
    unsigned remote_port;
    unsigned connect_timeout_ms;
    char mode[16];
    char remote_host[64];
    char multicast[16];
    uint8_t local_ip[4];
    uint8_t channel_id;
    uint8_t tunnel_rx_sequence;
    struct sockaddr_in remote_endpoint;
    struct sockaddr_in data_endpoint;
    int tunnel_connected;
    unsigned reconnect_attempts;
    uint64_t reconnect_at_ms;
    avic_knx_tunnel_transport tunnel;
    avic_knx_telemetry_publisher *telemetry;
    point_binding_t *bindings;
    size_t binding_count;
} worker_t;

static int read_exact(FILE *stream, uint8_t *buffer, size_t length)
{
    size_t done = 0;
    while (done < length) {
        size_t n = fread(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return 1;
}
static int write_exact(FILE *stream, const uint8_t *buffer, size_t length)
{
    size_t done = 0;
    while (done < length) {
        size_t n = fwrite(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return fflush(stream) == 0;
}
static int read_frame(json_t **out)
{
    uint8_t header[4]; int first = fgetc(stdin);
    if (first == EOF) return feof(stdin) ? 0 : -1;
    header[0] = (uint8_t)first;
    if (!read_exact(stdin, header + 1, 3)) return -1;
    uint32_t length = ((uint32_t)header[0] << 24) | ((uint32_t)header[1] << 16) |
                      ((uint32_t)header[2] << 8) | header[3];
    if (length == 0 || length > MAX_CONTROL_FRAME) return -1;
    char *body = (char *)malloc((size_t)length);
    if (body == NULL) return -1;
    if (!read_exact(stdin, (uint8_t *)body, length)) { free(body); return -1; }
    json_error_t error;
    *out = json_loadb(body, length, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return *out != NULL && json_is_object(*out) ? 1 : -1;
}
static int write_frame(json_t *value)
{
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (body == NULL) return 0;
    size_t length = strlen(body);
    if (length == 0 || length > MAX_CONTROL_FRAME) { free(body); return 0; }
    uint8_t header[4] = {(uint8_t)(length >> 24), (uint8_t)(length >> 16),
                         (uint8_t)(length >> 8), (uint8_t)length};
    int ok = write_exact(stdout, header, sizeof(header)) &&
             write_exact(stdout, (const uint8_t *)body, length);
    free(body);
    return ok;
}
static int make_uuid(char out[37])
{
#ifdef _WIN32
    UUID id; RPC_CSTR value = NULL;
    RPC_STATUS status = UuidCreate(&id);
    if (status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) return 0;
    if (UuidToStringA(&id, &value) != RPC_S_OK || value == NULL) return 0;
    memcpy(out, value, 36); out[36] = 0; RpcStringFreeA(&value);
#else
    uuid_t id; uuid_generate_random(id); uuid_unparse_lower(id, out);
#endif
    return 1;
}
static const char *strval(json_t *object, const char *key)
{
    json_t *value = json_object_get(object, key);
    return json_is_string(value) ? json_string_value(value) : NULL;
}
static int intval(json_t *object, const char *key, json_int_t *out)
{
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value)) return 0;
    *out = json_integer_value(value); return 1;
}
static int copystr(char *dst, size_t capacity, json_t *object, const char *key)
{
    const char *value = strval(object, key);
    if (value == NULL || *value == 0 || strlen(value) >= capacity) return 0;
    memcpy(dst, value, strlen(value) + 1); return 1;
}
static int valid_uuid(const char *value)
{
    if (value == NULL || strlen(value) != 36) return 0;
    for (int i = 0; i < 36; ++i) {
        if (i == 8 || i == 13 || i == 18 || i == 23) {
            if (value[i] != '-') return 0;
        } else if (!((value[i] >= '0' && value[i] <= '9') ||
                     (value[i] >= 'a' && value[i] <= 'f') ||
                     (value[i] >= 'A' && value[i] <= 'F'))) return 0;
    }
    return 1;
}
static int copy_scope(worker_t *worker, json_t *request)
{
    json_int_t generation;
    if (!copystr(worker->installation_id, sizeof(worker->installation_id), request, "installation_id") ||
        !copystr(worker->project_id, sizeof(worker->project_id), request, "project_id") ||
        !copystr(worker->station_id, sizeof(worker->station_id), request, "station_id") ||
        !copystr(worker->driver_instance_id, sizeof(worker->driver_instance_id), request, "driver_instance_id") ||
        !copystr(worker->worker_id, sizeof(worker->worker_id), request, "worker_id") ||
        !valid_uuid(worker->worker_id) || !intval(request, "generation", &generation) || generation <= 0)
        return 0;
    worker->generation = (uint64_t)generation;
    return 1;
}
static int parse_point_bindings(worker_t *worker, json_t *configuration)
{
    json_t *items = json_object_get(configuration, "point_bindings");
    point_binding_t *bindings = NULL;
    size_t count = 0;

    if (items == NULL) {
        free(worker->bindings);
        worker->bindings = NULL;
        worker->binding_count = 0;
        return 1;
    }
    if (!json_is_array(items) || json_array_size(items) > MAX_KNX_POINT_BINDINGS)
        return 0;

    count = json_array_size(items);
    if (count > 0) {
        bindings = (point_binding_t *)calloc(count, sizeof(*bindings));
        if (bindings == NULL) return 0;
    }
    for (size_t i = 0; i < count; ++i) {
        json_t *item = json_array_get(items, i);
        const char *point_id;
        const char *dpt;
        json_int_t group_address;
        if (!json_is_object(item)) goto fail;
        point_id = strval(item, "point_id");
        dpt = strval(item, "dpt");
        if (point_id == NULL || point_id[0] == 0 ||
            strlen(point_id) >= sizeof(bindings[0].point_id) ||
            dpt == NULL || strlen(dpt) >= sizeof(bindings[0].dpt) ||
            !intval(item, "group_address", &group_address) ||
            group_address < 0 || group_address > 65535 ||
            (strcmp(dpt, "1.001") != 0 && strcmp(dpt, "5.001") != 0 &&
             strcmp(dpt, "9.001") != 0 && strcmp(dpt, "14.000") != 0))
            goto fail;
        for (size_t j = 0; j < i; ++j) {
            if (bindings[j].group_address == (uint16_t)group_address ||
                strcmp(bindings[j].point_id, point_id) == 0)
                goto fail;
        }
        (void)snprintf(bindings[i].point_id, sizeof(bindings[i].point_id), "%s", point_id);
        (void)snprintf(bindings[i].dpt, sizeof(bindings[i].dpt), "%s", dpt);
        bindings[i].group_address = (uint16_t)group_address;
    }

    free(worker->bindings);
    worker->bindings = bindings;
    worker->binding_count = count;
    return 1;

fail:
    free(bindings);
    return 0;
}

static const point_binding_t *find_point_binding(const worker_t *worker, uint16_t group_address)
{
    for (size_t i = 0; i < worker->binding_count; ++i)
        if (worker->bindings[i].group_address == group_address) return &worker->bindings[i];
    return NULL;
}

static int scope_matches(worker_t *worker, json_t *request)
{
    json_int_t generation;
    return intval(request, "generation", &generation) && generation > 0 &&
        (uint64_t)generation == worker->generation &&
        strval(request, "installation_id") != NULL &&
        strcmp(strval(request, "installation_id"), worker->installation_id) == 0 &&
        strval(request, "project_id") != NULL &&
        strcmp(strval(request, "project_id"), worker->project_id) == 0 &&
        strval(request, "station_id") != NULL &&
        strcmp(strval(request, "station_id"), worker->station_id) == 0 &&
        strval(request, "driver_instance_id") != NULL &&
        strcmp(strval(request, "driver_instance_id"), worker->driver_instance_id) == 0 &&
        strval(request, "worker_id") != NULL &&
        strcmp(strval(request, "worker_id"), worker->worker_id) == 0;
}
static json_t *error_payload(const char *code, const char *message)
{
    return json_pack("{s:s,s:s}", "code", code, "message", message);
}
static json_t *make_response(worker_t *worker, json_t *request,
                             const char *kind, json_t *payload)
{
    json_t *reply = json_deep_copy(request); char message_id[37];
    if (reply == NULL || !make_uuid(message_id)) {
        if (reply != NULL) json_decref(reply);
        return NULL;
    }
    json_object_set_new(reply, "message_id", json_string(message_id));
    json_object_set_new(reply, "kind", json_string(kind));
    json_object_set_new(reply, "sequence", json_integer((json_int_t)++worker->outgoing_sequence));
    json_object_set_new(reply, "correlation_id",
                        json_deep_copy(json_object_get(request, "message_id")));
    json_object_set_new(reply, "payload", payload);
    return reply;
}
static uint64_t monotonic_milliseconds(void)
{
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0) return 0u;
    return (uint64_t)value.tv_sec * 1000u + (uint64_t)value.tv_nsec / 1000000u;
#endif
}

static unsigned reconnect_backoff_ms(unsigned attempt)
{
    unsigned shift = attempt > 7u ? 6u : (attempt > 0u ? attempt - 1u : 0u);
    unsigned delay = 500u << shift;
    return delay > 30000u ? 30000u : delay;
}

static void schedule_tunnel_reconnect(worker_t *worker)
{
    if (worker == NULL || strcmp(worker->mode, "tunneling") != 0 || !worker->started)
        return;
    avic_knx_tunnel_close(&worker->tunnel);
    worker->tunnel_connected = 0;
    worker->channel_id = 0u;
    if (worker->reconnect_attempts < 32u) worker->reconnect_attempts++;
    worker->reconnect_at_ms = monotonic_milliseconds() +
        reconnect_backoff_ms(worker->reconnect_attempts);
}

static void stop_socket(worker_t *worker)
{
    if (worker->socket_fd != INVALID_SOCKET) {
        CLOSE_SOCKET(worker->socket_fd);
        worker->socket_fd = INVALID_SOCKET;
    }
    avic_knx_tunnel_close(&worker->tunnel);
    worker->started = 0;
    worker->tunnel_connected = 0;
    worker->channel_id = 0;
    worker->reconnect_attempts = 0u;
    worker->reconnect_at_ms = 0u;
}
static void reset_configuration(worker_t *worker)
{
    if (worker == NULL) return;
    free(worker->bindings);
    worker->bindings = NULL;
    worker->binding_count = 0;
    avic_knx_telemetry_publisher_destroy(worker->telemetry);
    worker->telemetry = NULL;
    worker->configured = 0;
    worker->mode[0] = 0;
    worker->local_port = 0u;
    worker->remote_host[0] = 0;
    worker->remote_port = 0u;
    worker->connect_timeout_ms = 0u;
    worker->multicast[0] = 0;
}

static void destroy_worker(worker_t *worker)
{
    if (worker == NULL) return;
    stop_socket(worker);
    reset_configuration(worker);
}

static int start_tunneling(worker_t *worker)
{
    if (!avic_knx_tunnel_open(&worker->tunnel, worker->remote_host,
            (uint16_t)worker->remote_port, worker->connect_timeout_ms)) return 0;
    worker->local_port = worker->tunnel.local_port;
    worker->started = 1;
    worker->tunnel_connected = 1;
    worker->channel_id = worker->tunnel.channel_id;
    worker->reconnect_attempts = 0u;
    worker->reconnect_at_ms = 0u;
    return 1;
}

static int start_routing(worker_t *worker)
{
    struct sockaddr_in local_address;
    struct ip_mreq membership;
    int reuse = 1;
    struct in_addr multicast_address;
    worker->socket_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (worker->socket_fd == INVALID_SOCKET) return 0;
    (void)setsockopt(worker->socket_fd, SOL_SOCKET, SO_REUSEADDR,
                     (const char *)&reuse, (int)sizeof(reuse));
    memset(&local_address, 0, sizeof(local_address));
    local_address.sin_family = AF_INET;
    local_address.sin_addr.s_addr = htonl(INADDR_ANY);
    local_address.sin_port = htons((uint16_t)worker->local_port);
    if (bind(worker->socket_fd, (struct sockaddr *)&local_address,
             (int)sizeof(local_address)) == SOCKET_ERROR) {
        stop_socket(worker); return 0;
    }
    if (inet_pton(AF_INET, worker->multicast, &multicast_address) != 1 ||
        !IN_MULTICAST(ntohl(multicast_address.s_addr))) {
        stop_socket(worker); return 0;
    }
    memset(&membership, 0, sizeof(membership));
    membership.imr_multiaddr = multicast_address;
    membership.imr_interface.s_addr = htonl(INADDR_ANY);
    if (setsockopt(worker->socket_fd, IPPROTO_IP, IP_ADD_MEMBERSHIP,
                   (const char *)&membership, (int)sizeof(membership)) == SOCKET_ERROR) {
        stop_socket(worker); return 0;
    }
    worker->started = 1;
    return 1;
}
static json_int_t unix_timestamp_ms(void)
{
    struct timespec now;
    if (timespec_get(&now, TIME_UTC) == TIME_UTC)
        return (json_int_t)now.tv_sec * 1000 + (json_int_t)(now.tv_nsec / 1000000L);
    return (json_int_t)time(NULL) * 1000;
}

static json_t *make_telegram_payload(const worker_t *worker, const avic_knx_cemi_view *cemi, const char *source_ip)
{
    char tpdu_hex[AVIC_KNX_CEMI_MAX_TPDU * 2u + 1u];
    static const char hex[] = "0123456789abcdef";
    uint16_t apci = UINT16_MAX;
    const point_binding_t *binding = NULL;
    json_t *payload = json_object();
    json_t *typed_value = NULL;
    const char *quality = "NOT_BOUND";
    if (payload == NULL) return NULL;
    for (size_t i = 0; i < cemi->tpdu_length; ++i) {
        tpdu_hex[i * 2u] = hex[cemi->tpdu[i] >> 4];
        tpdu_hex[i * 2u + 1u] = hex[cemi->tpdu[i] & 0x0fu];
    }
    tpdu_hex[cemi->tpdu_length * 2u] = 0;
    (void)avic_knx_apci_decode(cemi->tpdu, cemi->tpdu_length, &apci);
    if (cemi->destination_is_group) binding = find_point_binding(worker, cemi->destination_address);
    if (binding == NULL) quality = "NOT_BOUND";
    else if (apci != 0x01u && apci != 0x02u) quality = "NO_VALUE";
    else if (strcmp(binding->dpt, "1.001") == 0) {
        uint8_t value = 0u;
        if (avic_knx_dpt1_decode(cemi->tpdu, cemi->tpdu_length, &value) == AVIC_KNX_OK) {
            typed_value = json_boolean(value != 0u); quality = "GOOD";
        } else quality = "BAD_VALUE";
    } else if (strcmp(binding->dpt, "5.001") == 0) {
        float value = 0.0f;
        if (avic_knx_dpt5_001_decode(cemi->tpdu, cemi->tpdu_length, &value) == AVIC_KNX_OK) {
            typed_value = json_real((double)value); quality = "GOOD";
        } else quality = "BAD_VALUE";
    } else if (strcmp(binding->dpt, "9.001") == 0) {
        float value = 0.0f;
        if (avic_knx_dpt9_decode(cemi->tpdu, cemi->tpdu_length, &value) == AVIC_KNX_OK) {
            typed_value = json_real((double)value); quality = "GOOD";
        } else quality = "BAD_VALUE";
    } else if (strcmp(binding->dpt, "14.000") == 0) {
        float value = 0.0f;
        if (avic_knx_dpt14_decode(cemi->tpdu, cemi->tpdu_length, &value) == AVIC_KNX_OK) {
            typed_value = json_real((double)value); quality = "GOOD";
        } else quality = "BAD_VALUE";
    } else quality = "UNSUPPORTED_DPT";
    json_object_set_new(payload, "source_ip", json_string(source_ip));
    json_object_set_new(payload, "worker_id", json_string(worker->worker_id));
    json_object_set_new(payload, "driver_instance_id", json_string(worker->driver_instance_id));
    json_object_set_new(payload, "generation", json_integer((json_int_t)worker->generation));
    json_object_set_new(payload, "source_address", json_integer((json_int_t)cemi->source_address));
    json_object_set_new(payload, "destination_address", json_integer((json_int_t)cemi->destination_address));
    json_object_set_new(payload, "destination_is_group", json_boolean(cemi->destination_is_group != 0u));
    json_object_set_new(payload, "hop_count", json_integer((json_int_t)cemi->hop_count));
    json_object_set_new(payload, "message_code", json_integer((json_int_t)cemi->message_code));
    json_object_set_new(payload, "apci", json_integer((json_int_t)apci));
    json_object_set_new(payload, "tpdu_hex", json_string(tpdu_hex));
    json_object_set_new(payload, "tpdu_length", json_integer((json_int_t)cemi->tpdu_length));
    json_object_set_new(payload, "quality", json_string(quality));
    json_object_set_new(payload, "server_timestamp_unix_ms", json_integer(unix_timestamp_ms()));
    if (binding != NULL) {
        json_object_set_new(payload, "point_id", json_string(binding->point_id));
        json_object_set_new(payload, "dpt", json_string(binding->dpt));
    }
    if (typed_value != NULL) json_object_set_new(payload, "value", typed_value);
    return payload;
}

static int publish_telegram(worker_t *worker,
                            const avic_knx_cemi_view *cemi,
                            const json_t *payload)
{
    const char *quality = strval((json_t *)payload, "quality");
    const char *point_id = strval((json_t *)payload, "point_id");
    const char *dpt = strval((json_t *)payload, "dpt");
    json_t *value = json_object_get((json_t *)payload, "value");
    const char *value_type;

    const char *publish_quality;
    if (!quality) return 0;
    if (strcmp(quality, "NOT_BOUND") == 0 || strcmp(quality, "NO_VALUE") == 0)
        return 1;
    if (!worker->telemetry || !cemi || !cemi->destination_is_group
        || !point_id || !dpt)
        return 0;
    if (strcmp(quality, "GOOD") == 0) {
        if (!value) return 0;
        value_type = strcmp(dpt, "1.001") == 0 ? "boolean" : "number";
        publish_quality = "GOOD";
    } else if (strcmp(quality, "BAD_VALUE") == 0
               || strcmp(quality, "UNSUPPORTED_DPT") == 0) {
        value = json_null();
        value_type = "null";
        publish_quality = "BAD";
    } else {
        return 0;
    }
    return avic_knx_telemetry_publish(worker->telemetry,
        cemi->destination_address, dpt, point_id, value, value_type,
        publish_quality, 0u) == 1;
}

static json_t *poll_routing(worker_t *worker, unsigned timeout_ms, const char **kind)
{
    fd_set read_set; struct timeval timeout; uint8_t datagram[AVIC_KNXNETIP_MAX_DATAGRAM];
    struct sockaddr_in peer;
#ifdef _WIN32
    int peer_length = (int)sizeof(peer);
#else
    socklen_t peer_length = (socklen_t)sizeof(peer);
#endif
    int ready; avic_knxnetip_view packet; avic_knx_cemi_view cemi;
    FD_ZERO(&read_set); FD_SET(worker->socket_fd, &read_set);
    timeout.tv_sec = (long)(timeout_ms / 1000u);
    timeout.tv_usec = (long)((timeout_ms % 1000u) * 1000u);
#ifdef _WIN32
    ready = select(0, &read_set, NULL, NULL, &timeout);
#else
    ready = select(worker->socket_fd + 1, &read_set, NULL, NULL, &timeout);
#endif
    if (ready == 0) { *kind = "poll_timeout"; return json_pack("{s:i}", "timeout_ms", (int)timeout_ms); }
    if (ready < 0) { *kind = "poll_error"; return error_payload("SOCKET_SELECT_FAILED", "KNX routing socket select failed"); }
    int received = (int)recvfrom(worker->socket_fd, (char *)datagram, (int)sizeof(datagram), 0,
                                 (struct sockaddr *)&peer, &peer_length);
    if (received <= 0) { *kind = "poll_error"; return error_payload("SOCKET_RECEIVE_FAILED", "KNX UDP receive failed"); }
    avic_knx_status status = avic_knxnetip_decode(datagram, (size_t)received, &packet);
    if (status != AVIC_KNX_OK || packet.service_type != 0x0530u) {
        *kind = "frame_rejected";
        return json_pack("{s:s,s:i}", "reason", avic_knx_status_string(status),
                         "service_type", status == AVIC_KNX_OK ? (int)packet.service_type : -1);
    }
    status = avic_knx_cemi_decode(packet.body, packet.body_length, &cemi);
    if (status != AVIC_KNX_OK) {
        *kind = "frame_rejected";
        return json_pack("{s:s}", "reason", avic_knx_status_string(status));
    }
    char peer_text[INET_ADDRSTRLEN] = {0};
    (void)inet_ntop(AF_INET, &peer.sin_addr, peer_text, sizeof(peer_text));
    json_t *telegram = make_telegram_payload(worker, &cemi, peer_text);
    if (!telegram || !publish_telegram(worker, &cemi, telegram)) {
        if (telegram) json_decref(telegram);
        *kind = "poll_error";
        return error_payload("DATA_PLANE_PUBLISH_FAILED",
            "KNX telemetry was not admitted by the Rust Station Runtime ingress");
    }
    *kind = "telegram";
    return telegram;
}

static json_t *poll_tunneling(worker_t *worker, unsigned timeout_ms, const char **kind)
{
    avic_knx_cemi_view cemi;
    char source_ip[16] = {0};
    int duplicate = 0;

    if (!worker->tunnel_connected || !worker->tunnel.connected) {
        uint64_t now = monotonic_milliseconds();
        if (worker->reconnect_at_ms != 0u && now < worker->reconnect_at_ms) {
            *kind = "reconnect_wait";
            return json_pack("{s:b,s:i,s:i}",
                "connected", 0,
                "attempt", (int)worker->reconnect_attempts,
                "retry_after_ms", (int)(worker->reconnect_at_ms - now));
        }
        unsigned next_attempt = worker->reconnect_attempts + 1u;
        if (start_tunneling(worker)) {
            *kind = "reconnected";
            return json_pack("{s:b,s:i,s:i}",
                "connected", 1,
                "attempt", (int)next_attempt,
                "channel_id", (int)worker->channel_id);
        }
        schedule_tunnel_reconnect(worker);
        *kind = "reconnect_wait";
        return json_pack("{s:b,s:i,s:i}",
            "connected", 0,
            "attempt", (int)worker->reconnect_attempts,
            "retry_after_ms", (int)reconnect_backoff_ms(worker->reconnect_attempts));
    }

    int result = avic_knx_tunnel_poll(&worker->tunnel, timeout_ms, &cemi, source_ip, &duplicate);
    worker->tunnel_connected = worker->tunnel.connected;
    if (!worker->tunnel_connected) {
        schedule_tunnel_reconnect(worker);
        *kind = "reconnect_scheduled";
        return json_pack("{s:b,s:i}",
            "connected", 0, "retry_after_ms", (int)reconnect_backoff_ms(worker->reconnect_attempts));
    }
    if (result == 0) {
        if (duplicate) {
            *kind = "duplicate_frame";
            return json_pack("{s:s}", "disposition", "ACKED_NOT_REPUBLISHED");
        }
        *kind = "poll_timeout";
        return json_pack("{s:i}", "timeout_ms", (int)timeout_ms);
    }
    if (result < 0) {
        *kind = "poll_error";
        return error_payload("TUNNEL_FRAME_REJECTED",
            "KNX tunneling frame failed peer, channel, sequence or cEMI validation");
    }
    json_t *telegram = make_telegram_payload(worker, &cemi, source_ip);
    if (!telegram || !publish_telegram(worker, &cemi, telegram)) {
        if (telegram) json_decref(telegram);
        *kind = "poll_error";
        return error_payload("DATA_PLANE_PUBLISH_FAILED",
            "KNX telemetry was not admitted by the Rust Station Runtime ingress");
    }
    *kind = "telegram";
    return telegram;
}

static void bytes_to_hex(const uint8_t *bytes, size_t length, char *out, size_t capacity)
{
    static const char hex[] = "0123456789abcdef";
    if (capacity < length * 2u + 1u) { if (capacity) out[0] = 0; return; }
    for (size_t i = 0; i < length; ++i) {
        out[i * 2u] = hex[bytes[i] >> 4];
        out[i * 2u + 1u] = hex[bytes[i] & 0x0fu];
    }
    out[length * 2u] = 0;
}

/* Niagara BDiscoverDevicesJob equivalent: one Core Search Request, then
 * collect and validate Core Search Responses until the bounded deadline. */
static json_t *discover_installations(worker_t *worker, unsigned timeout_ms)
{
    socket_t fd = INVALID_SOCKET, route_fd = INVALID_SOCKET;
    struct sockaddr_in multicast_endpoint, local_endpoint, bind_endpoint;
    struct ip_mreq membership;
    uint8_t request[64], datagram[AVIC_KNXNETIP_MAX_DATAGRAM], local_ip[4], multicast_ip[4];
    size_t request_length = 0;
#ifdef _WIN32
    int local_length = (int)sizeof(local_endpoint);
#else
    socklen_t local_length = (socklen_t)sizeof(local_endpoint);
#endif
    json_t *observations = json_array();
    json_t *result = NULL;
    uint64_t deadline;
    if (observations == NULL) return NULL;
    fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    route_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (fd == INVALID_SOCKET || route_fd == INVALID_SOCKET) goto failed;
    memset(&multicast_endpoint, 0, sizeof(multicast_endpoint));
    multicast_endpoint.sin_family = AF_INET;
    multicast_endpoint.sin_port = htons(DEFAULT_KNX_PORT);
    if (inet_pton(AF_INET, worker->multicast[0] ? worker->multicast : DEFAULT_MULTICAST,
                  &multicast_endpoint.sin_addr) != 1 ||
        !IN_MULTICAST(ntohl(multicast_endpoint.sin_addr.s_addr))) goto failed;
    /* A short-lived connected UDP socket asks the OS which local interface
     * would route to the KNX multicast group. The receive socket stays
     * unconnected so unicast Core Search Responses are not peer-filtered. */
    if (connect(route_fd, (struct sockaddr *)&multicast_endpoint,
                (int)sizeof(multicast_endpoint)) == SOCKET_ERROR) goto failed;
    memset(&local_endpoint, 0, sizeof(local_endpoint));
    if (getsockname(route_fd, (struct sockaddr *)&local_endpoint, &local_length) == SOCKET_ERROR ||
        local_endpoint.sin_addr.s_addr == htonl(INADDR_ANY)) goto failed;
    memcpy(local_ip, &local_endpoint.sin_addr, sizeof(local_ip));
    CLOSE_SOCKET(route_fd);
    route_fd = INVALID_SOCKET;
    memset(&bind_endpoint, 0, sizeof(bind_endpoint));
    bind_endpoint.sin_family = AF_INET;
    memcpy(&bind_endpoint.sin_addr, local_ip, sizeof(local_ip));
    bind_endpoint.sin_port = 0u;
    if (bind(fd, (struct sockaddr *)&bind_endpoint, (int)sizeof(bind_endpoint)) == SOCKET_ERROR)
        goto failed;
#ifdef _WIN32
    local_length = (int)sizeof(local_endpoint);
#else
    local_length = (socklen_t)sizeof(local_endpoint);
#endif
    if (getsockname(fd, (struct sockaddr *)&local_endpoint, &local_length) == SOCKET_ERROR ||
        local_endpoint.sin_port == 0u) goto failed;
    memcpy(multicast_ip, &multicast_endpoint.sin_addr, sizeof(multicast_ip));
    memset(&membership, 0, sizeof(membership));
    membership.imr_multiaddr = multicast_endpoint.sin_addr;
    memcpy(&membership.imr_interface, local_ip, sizeof(local_ip));
    if (setsockopt(fd, IPPROTO_IP, IP_MULTICAST_IF,
            (const char *)&membership.imr_interface,
            (int)sizeof(membership.imr_interface)) == SOCKET_ERROR ||
        setsockopt(fd, IPPROTO_IP, IP_ADD_MEMBERSHIP,
            (const char *)&membership, (int)sizeof(membership)) == SOCKET_ERROR)
        goto failed;
    if (avic_knx_search_request_encode(multicast_ip, ntohs(local_endpoint.sin_port),
            request, sizeof(request), &request_length) != AVIC_KNX_OK) goto failed;
    if (sendto(fd, (const char *)request, (int)request_length, 0,
            (struct sockaddr *)&multicast_endpoint, (int)sizeof(multicast_endpoint)) == SOCKET_ERROR)
        goto failed;
    deadline = monotonic_milliseconds() + timeout_ms;
    while (monotonic_milliseconds() < deadline && json_array_size(observations) < 128u) {
        fd_set read_set;
        struct timeval wait;
        uint64_t remaining = deadline - monotonic_milliseconds();
        int ready;
        struct sockaddr_in peer;
#ifdef _WIN32
        int peer_length = (int)sizeof(peer);
#else
        socklen_t peer_length = (socklen_t)sizeof(peer);
#endif
        FD_ZERO(&read_set);
        FD_SET(fd, &read_set);
        wait.tv_sec = (long)(remaining / 1000u);
        wait.tv_usec = (long)((remaining % 1000u) * 1000u);
#ifdef _WIN32
        ready = select(0, &read_set, NULL, NULL, &wait);
#else
        ready = select(fd + 1, &read_set, NULL, NULL, &wait);
#endif
        if (ready == 0) break;
        if (ready < 0) goto failed;
        int received = (int)recvfrom(fd, (char *)datagram, (int)sizeof(datagram), 0,
            (struct sockaddr *)&peer, &peer_length);
        if (received <= 0) continue;
        avic_knx_search_response response;
        if (avic_knx_search_response_decode(datagram, (size_t)received, &response) != AVIC_KNX_OK)
            continue;
        char control_ip[INET_ADDRSTRLEN] = {0};
        char serial[13], mac[13];
        (void)inet_ntop(AF_INET, response.control_endpoint.address,
                        control_ip, sizeof(control_ip));
        bytes_to_hex(response.serial_number, sizeof(response.serial_number), serial, sizeof(serial));
        bytes_to_hex(response.mac_address, sizeof(response.mac_address), mac, sizeof(mac));
        char observation_id[37], protocol_address[256];
        (void)snprintf(protocol_address, sizeof(protocol_address),
            "%s:%u/individual-address/0x%04x/mac/%s",
            control_ip, (unsigned)response.control_endpoint.port,
            (unsigned)response.individual_address, mac);
        int duplicate = 0;
        for (size_t i = 0; i < json_array_size(observations); ++i) {
            json_t *prior = json_array_get(observations, i);
            json_t *prior_evidence = json_object_get(prior, "identity_evidence");
            for (size_t j = 0; json_is_array(prior_evidence) &&
                 j < json_array_size(prior_evidence); ++j) {
                json_t *evidence = json_array_get(prior_evidence, j);
                const char *field = strval(evidence, "field");
                const char *value = strval(evidence, "value");
                if (field && value && strcmp(field, "hardware_address") == 0 &&
                    strcmp(value, mac) == 0) { duplicate = 1; break; }
            }
            if (duplicate) break;
        }
        if (duplicate) continue;
        if (!make_uuid(observation_id)) goto failed;
        json_t *identity_evidence = json_array();
        if (identity_evidence == NULL) goto failed;
        if (json_array_append_new(identity_evidence, json_pack("{s:s,s:s,s:s,s:s}",
                "id", "knx.mac_address", "field", "hardware_address",
                "value", mac, "source", "knxnetip.device_info_dib")) != 0 ||
            json_array_append_new(identity_evidence, json_pack("{s:s,s:s,s:s,s:s}",
                "id", "knx.serial_number", "field", "serial_number",
                "value", serial, "source", "knxnetip.device_info_dib")) != 0) {
            json_decref(identity_evidence);
            goto failed;
        }
        if (response.friendly_name[0] != 0 &&
            json_array_append_new(identity_evidence, json_pack("{s:s,s:s,s:s,s:s}",
                "id", "knx.friendly_name", "field", "device_name",
                "value", response.friendly_name, "source", "knxnetip.device_info_dib")) != 0) {
            json_decref(identity_evidence);
            goto failed;
        }
        json_t *item = json_pack("{s:s,s:s,s:s,s:s,s:I,s:i,s:O}",
            "id", observation_id,
            "source_driver_id", worker->driver_instance_id,
            "protocol", "knx",
            "protocol_address", protocol_address,
            "observed_at_unix_ms", (json_int_t)unix_timestamp_ms(),
            "confidence_basis_points", 9000,
            "identity_evidence", identity_evidence);
        if (item == NULL) goto failed;
        if (json_array_append_new(observations, item) != 0) goto failed;
    }
    result = json_pack("{s:O,s:i,s:i}",
        "observations", observations,
        "count", (int)json_array_size(observations),
        "timeout_ms", (int)timeout_ms);
    observations = NULL;
    goto done;
failed:
    if (observations) json_decref(observations);
    observations = NULL;
done:
    if (route_fd != INVALID_SOCKET) CLOSE_SOCKET(route_fd);
    if (fd != INVALID_SOCKET) CLOSE_SOCKET(fd);
    return result;
}

static int process(worker_t *worker, json_t *request, int *exit_after)
{
    const char *kind = strval(request, "kind");
    const char *contract = strval(request, "contract");
    json_t *payload = json_object_get(request, "payload");
    json_int_t version, sequence;
    const char *reply_kind = "error"; json_t *reply_payload = NULL;
    if (kind == NULL || contract == NULL || strcmp(contract, "avic.driver.ipc") != 0 ||
        !intval(request, "version", &version) || version != 1 ||
        !intval(request, "sequence", &sequence) || sequence <= 0 ||
        !json_is_object(payload) || !valid_uuid(strval(request, "message_id"))) return 0;
    if (!worker->initialized) {
        if (strcmp(kind, "initialize") != 0 || !copy_scope(worker, request)) return 0;
        worker->initialized = 1;
    } else if (!scope_matches(worker, request)) return 0;
    if ((uint64_t)sequence <= worker->incoming_sequence) return 0;
    worker->incoming_sequence = (uint64_t)sequence;

    if (strcmp(kind, "initialize") == 0) {
        json_t *handshake = json_object_get(payload, "handshake_version");
        const char *driver_id = strval(payload, "driver_id");
        if (!json_is_integer(handshake) || json_integer_value(handshake) != 1 ||
            driver_id == NULL || strcmp(driver_id, "knxnet-ip") != 0) {
            reply_payload = error_payload("UNSUPPORTED_HANDSHAKE",
                "KNX C Worker requires Supervisor READY v1 and driver_id knxnet-ip");
        } else {
            worker->ready = 1; reply_kind = "ready";
            reply_payload = json_pack("{s:s,s:s,s:s,s:o}", "driver_id", "knxnet-ip",
                "package_version", "0.1.0", "ipc_contract_version", "1.0",
                "capabilities", json_pack("[s,s,s,s,s,s]", "routing.receive", "tunneling.receive", "core.search",
                    "cemi.decode", "group_address.decode", "dpt.decode.1.001/5.001/9.001/14.000"));
        }
    } else if (strcmp(kind, "heartbeat") == 0) {
        const char *nonce = strval(payload, "nonce");
        json_int_t heartbeat_version;
        if (!worker->ready || !intval(payload, "heartbeat_version", &heartbeat_version) ||
            heartbeat_version != 1 || nonce == NULL || strlen(nonce) == 0 || strlen(nonce) > 64) {
            reply_payload = error_payload("INVALID_HEARTBEAT", "READY v1 heartbeat nonce is invalid");
        } else { reply_kind = "heartbeat_ack"; reply_payload = json_pack("{s:i,s:s}",
            "heartbeat_version", 1, "nonce", nonce); }
    } else if (strcmp(kind, "configure") == 0) {
        const char *mode = strval(payload, "mode");
        const char *multicast = strval(payload, "multicast");
        const char *remote_host = strval(payload, "remote_host");
        json_int_t port;
        if (!worker->ready || worker->started || mode == NULL) {
            reply_payload = error_payload("INVALID_CONFIGURATION", "READY Worker and explicit routing/tunneling mode are required");
            goto configure_done;
        }
        /* A failed reconfiguration must never leave the previous profile startable. */
        reset_configuration(worker);
        if (strcmp(mode, "routing") == 0) {
            struct in_addr group_address;
            if (!intval(payload, "local_port", &port) || port < 1 || port > 65535 ||
                !parse_point_bindings(worker, payload) ||
                (multicast != NULL && strlen(multicast) >= sizeof(worker->multicast)) ||
                inet_pton(AF_INET, multicast == NULL ? DEFAULT_MULTICAST : multicast, &group_address) != 1 ||
                !IN_MULTICAST(ntohl(group_address.s_addr))) {
                reply_payload = error_payload("INVALID_CONFIGURATION",
                    "Routing requires local_port 1..65535 and a valid KNX multicast IPv4 group");
            } else {
                int telemetry_status = avic_knx_telemetry_publisher_configure(
                    &worker->telemetry, payload, worker->worker_id, worker->generation);
                if (telemetry_status < 0) {
                    reply_payload = error_payload("INVALID_DATA_PLANE",
                        "KNX point bindings require a valid generation-fenced Worker Data Plane descriptor");
                    goto configure_done;
                }
                worker->local_port = (unsigned)port;
                (void)snprintf(worker->multicast, sizeof(worker->multicast), "%s",
                    multicast == NULL ? DEFAULT_MULTICAST : multicast);
                (void)snprintf(worker->mode, sizeof(worker->mode), "%s", "routing");
                worker->configured = 1; reply_kind = "configured";
                reply_payload = json_pack("{s:b,s:s,s:s,s:i}", "configured", 1,
                    "mode", "routing", "multicast", worker->multicast, "local_port", (int)worker->local_port);
            }
        } else if (strcmp(mode, "tunneling") == 0) {
            struct in_addr remote_address;
            json_int_t remote_port, connect_timeout;
            if (remote_host == NULL || strlen(remote_host) >= sizeof(worker->remote_host) ||
                !parse_point_bindings(worker, payload) ||
                inet_pton(AF_INET, remote_host, &remote_address) != 1 ||
                !intval(payload, "remote_port", &remote_port) || remote_port < 1 || remote_port > 65535 ||
                !intval(payload, "connect_timeout_ms", &connect_timeout) ||
                connect_timeout < 100 || connect_timeout > 10000) {
                reply_payload = error_payload("INVALID_CONFIGURATION",
                    "Tunneling requires remote_host IPv4, remote_port 1..65535 and connect_timeout_ms 100..10000");
            } else {
                int telemetry_status = avic_knx_telemetry_publisher_configure(
                    &worker->telemetry, payload, worker->worker_id, worker->generation);
                if (telemetry_status < 0) {
                    reply_payload = error_payload("INVALID_DATA_PLANE",
                        "KNX point bindings require a valid generation-fenced Worker Data Plane descriptor");
                    goto configure_done;
                }
                (void)snprintf(worker->remote_host, sizeof(worker->remote_host), "%s", remote_host);
                worker->remote_port = (unsigned)remote_port;
                worker->connect_timeout_ms = (unsigned)connect_timeout;
                (void)snprintf(worker->mode, sizeof(worker->mode), "%s", "tunneling");
                worker->configured = 1; reply_kind = "configured";
                reply_payload = json_pack("{s:b,s:s,s:s,s:i}", "configured", 1,
                    "mode", "tunneling", "remote_host", worker->remote_host,
                    "remote_port", (int)worker->remote_port);
            }
        } else {
            reply_payload = error_payload("UNSUPPORTED_MODE", "Only KNXnet/IP routing and tunneling modes are supported");
        }
    } else if (strcmp(kind, "start") == 0) {
        if (!worker->configured) reply_payload = error_payload("CONFIGURE_REQUIRED", "Configure KNXnet/IP before start");
        else if (strcmp(worker->mode, "routing") == 0 && !start_routing(worker))
            reply_payload = error_payload("ROUTING_SOCKET_FAILED", "Unable to bind UDP port or join KNX multicast group");
        else if (strcmp(worker->mode, "tunneling") == 0 && !start_tunneling(worker))
            reply_payload = error_payload("TUNNEL_CONNECT_FAILED", "KNXnet/IP CONNECT_REQUEST failed, timed out or returned an invalid channel/data endpoint");
        else { reply_kind = "status"; reply_payload = json_pack("{s:s,s:s}", "state", "RUNNING", "mode", worker->mode); }
    } else if (strcmp(kind, "discover") == 0) {
        json_int_t timeout;
        if (!worker->ready || !worker->configured ||
            !intval(payload, "timeout_ms", &timeout) || timeout < 1000 || timeout > 10000) {
            reply_payload = error_payload("INVALID_DISCOVERY_REQUEST",
                "KNX Core Search requires a configured READY worker and timeout_ms 1000..10000");
        } else {
            reply_payload = discover_installations(worker, (unsigned)timeout);
            if (reply_payload != NULL) reply_kind = "discover_result";
            else reply_payload = error_payload("KNX_SEARCH_FAILED",
                "Unable to select an egress interface or send/collect KNX Core Search traffic");
        }
    } else if (strcmp(kind, "poll") == 0) {
        json_int_t timeout;
        if (!worker->started) reply_payload = error_payload("DRIVER_NOT_RUNNING", "KNXnet/IP socket is not running");
        else if (!intval(payload, "timeout_ms", &timeout) || timeout < 1 || timeout > 5000)
            reply_payload = error_payload("INVALID_TIMEOUT", "poll timeout must be in range 1..5000 ms");
        else if (strcmp(worker->mode, "tunneling") == 0)
            reply_payload = poll_tunneling(worker, (unsigned)timeout, &reply_kind);
        else reply_payload = poll_routing(worker, (unsigned)timeout, &reply_kind);
    } else if (strcmp(kind, "keepalive") == 0) {
        json_int_t timeout;
        if (!worker->started || strcmp(worker->mode, "tunneling") != 0 ||
            !intval(payload, "timeout_ms", &timeout) || timeout < 100 || timeout > 5000) {
            reply_payload = error_payload("INVALID_KEEPALIVE", "Tunneling keepalive requires a running tunnel and timeout_ms 100..5000");
        } else if (!avic_knx_tunnel_keepalive(&worker->tunnel, (unsigned)timeout)) {
            schedule_tunnel_reconnect(worker);
            reply_payload = json_pack("{s:s,s:i}",
                "code", "TUNNEL_KEEPALIVE_FAILED",
                "retry_after_ms", (int)reconnect_backoff_ms(worker->reconnect_attempts));
        } else {
            reply_kind = "keepalive_ack";
            reply_payload = json_pack("{s:b,s:i}", "connected", 1, "channel_id", (int)worker->tunnel.channel_id);
        }
    } else if (strcmp(kind, "get_status") == 0) {
        reply_kind = "status"; reply_payload = json_pack("{s:s,s:b,s:b,s:s}",
            "state", worker->started ? "RUNNING" : "STOPPED",
            "configured", worker->configured, "tunneling_supported", 1,
            "mode", worker->mode[0] == 0 ? "unconfigured" : worker->mode);
    } else if (strcmp(kind, "stop") == 0) {
        json_t *stop_version = json_object_get(payload, "stop_version");
        const char *attempt_id = strval(payload, "lifecycle_attempt_id");
        if (json_object_size(payload) != 2 || !json_is_integer(stop_version) ||
            json_integer_value(stop_version) != 1 || !valid_uuid(attempt_id)) {
            reply_payload = error_payload("INVALID_STOP",
                "STOP requires exactly stop_version=1 and a UUID lifecycle_attempt_id");
        } else {
            stop_socket(worker);
            *exit_after = 1;
            reply_kind = "stop_ack";
            reply_payload = json_pack("{s:i,s:s}", "stop_version", 1,
                "lifecycle_attempt_id", attempt_id);
        }
    } else if (strcmp(kind, "shutdown") == 0) {
        stop_socket(worker); *exit_after = 1; reply_kind = "status";
        reply_payload = json_pack("{s:s,s:b}", "state", "STOPPED", "shutdown", 1);
    } else if (strcmp(kind, "write") == 0 || strcmp(kind, "write_group") == 0) {
        reply_payload = error_payload("COMMAND_PATH_NOT_CONNECTED",
            "KNX writes remain disabled until Station Runtime Command Engine IPC is integrated");
    } else {
        reply_payload = error_payload("UNKNOWN_COMMAND", "Unsupported KNX Worker command");
    }
configure_done:
    if (reply_payload == NULL) return 0;
    json_t *reply = make_response(worker, request, reply_kind, reply_payload);
    if (reply == NULL) return 0;
    int ok = write_frame(reply); json_decref(reply); return ok;
}
int main(int argc, char **argv)
{
    (void)argv;
    if (argc != 1) return 64;
#ifdef _WIN32
    if (_setmode(_fileno(stdin), _O_BINARY) == -1 ||
        _setmode(_fileno(stdout), _O_BINARY) == -1) return 4;
    WSADATA winsock_data;
    if (WSAStartup(MAKEWORD(2, 2), &winsock_data) != 0) return 5;
#endif
    worker_t worker; memset(&worker, 0, sizeof(worker));
    worker.socket_fd = INVALID_SOCKET;
    avic_knx_tunnel_init(&worker.tunnel);
    (void)snprintf(worker.multicast, sizeof(worker.multicast), "%s", DEFAULT_MULTICAST);
    for (;;) {
        json_t *request = NULL; int read_result = read_frame(&request);
        if (read_result == 0) break;
        if (read_result < 0) { destroy_worker(&worker); return 2; }
        int exit_after = 0; int ok = process(&worker, request, &exit_after);
        json_decref(request);
        if (!ok) { destroy_worker(&worker); return 3; }
        if (exit_after) {
            /* STOP ACK is not process exit: wait for Supervisor to close stdin.
             * Any post-STOP frame is a protocol violation. */
            int trailing = fgetc(stdin);
            if (trailing != EOF || ferror(stdin)) {
                destroy_worker(&worker);
                return 3;
            }
            break;
        }
    }
    destroy_worker(&worker);
#ifdef _WIN32
    WSACleanup();
#endif
    return 0;
}
