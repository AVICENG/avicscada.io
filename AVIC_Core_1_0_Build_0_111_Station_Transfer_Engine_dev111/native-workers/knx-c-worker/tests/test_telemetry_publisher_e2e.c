#define _GNU_SOURCE
#include "telemetry_publisher.h"
#include "avic_worker_data_v1.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <signal.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#define WORKER_ID "11111111-1111-4111-8111-111111111111"

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

static int read_exact(int fd, uint8_t *buffer, size_t length)
{
    size_t offset = 0;
    while (offset < length) {
        ssize_t count = recv(fd, buffer + offset, length - offset, 0);
        if (count > 0) offset += (size_t)count;
        else if (count < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}

static int write_exact(int fd, const uint8_t *buffer, size_t length)
{
    size_t offset = 0;
    while (offset < length) {
        ssize_t count = send(fd, buffer + offset, length - offset, MSG_NOSIGNAL);
        if (count > 0) offset += (size_t)count;
        else if (count < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}

static int receive_and_ack(int client)
{
    uint8_t *frame = NULL;
    uint8_t response[AVIC_WORKER_HEADER_SIZE];
    uint32_t payload_length;
    size_t frame_length, response_length = 0;
    avic_worker_frame_view request;
    avic_worker_frame_fields ack;
    json_error_t json_error;
    json_t *batch = NULL;
    json_t *items;
    json_t *item;
    int result = 1;

    frame = (uint8_t *)malloc(AVIC_WORKER_HEADER_SIZE + AVIC_WORKER_MAX_PAYLOAD_BYTES);
    if (!frame) return 20;
    if (!read_exact(client, frame, AVIC_WORKER_HEADER_SIZE)) { result = 21; goto done; }
    payload_length = ((uint32_t)frame[16] << 24)
                   | ((uint32_t)frame[17] << 16)
                   | ((uint32_t)frame[18] << 8) | (uint32_t)frame[19];
    if (payload_length == 0 || payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES) {
        result = 22;
        goto done;
    }
    if (!read_exact(client, frame + AVIC_WORKER_HEADER_SIZE, payload_length)) {
        result = 23;
        goto done;
    }
    frame_length = AVIC_WORKER_HEADER_SIZE + payload_length;
    if (avic_worker_frame_decode(frame, frame_length, &request) != AVIC_WORKER_FRAME_OK
        || request.message_kind != AVIC_WORKER_TELEMETRY_BATCH
        || strcmp(request.worker_id, WORKER_ID) != 0
        || request.station_generation != 7u
        || request.sequence != 1u
        || request.correlation_id != 1u) {
        result = 24;
        goto done;
    }

    batch = json_loadb((const char *)request.payload, request.payload_length,
                       JSON_REJECT_DUPLICATES, &json_error);
    if (!json_is_object(batch)
        || json_integer_value(json_object_get(batch, "schema_version")) != 1) {
        result = 25;
        goto done;
    }
    items = json_object_get(batch, "items");
    if (!json_is_array(items) || json_array_size(items) != 1u) {
        result = 26;
        goto done;
    }
    item = json_array_get(items, 0);
    if (!json_is_object(item)) {
        result = 27;
        goto done;
    }
    {
        json_t *point_id = json_object_get(item, "point_id");
        json_t *value = json_object_get(item, "value");
        json_t *quality = json_object_get(item, "quality");
        json_t *sequence = json_object_get(item, "sequence");
        json_t *source_timestamp = json_object_get(item, "source_timestamp_ns");
        json_t *status_flags = json_object_get(item, "status_flags");
        if (!json_is_string(point_id)
            || strcmp(json_string_value(point_id), "ahu.supply_fan") != 0
            || !json_is_true(value)
            || !json_is_string(quality)
            || strcmp(json_string_value(quality), "GOOD") != 0
            || !json_is_integer(sequence) || json_integer_value(sequence) != 1
            || !json_is_null(source_timestamp)
            || !json_is_integer(status_flags) || json_integer_value(status_flags) != 0) {
            result = 27;
            goto done;
        }
    }

    memset(&ack, 0, sizeof(ack));
    ack.message_kind = AVIC_WORKER_ACK;
    ack.worker_id = request.worker_id;
    ack.station_generation = request.station_generation;
    ack.sequence = request.sequence;
    ack.correlation_id = request.correlation_id;
    if (avic_worker_frame_encode(response, sizeof(response), &ack, NULL, 0,
            &response_length) != AVIC_WORKER_FRAME_OK
        || response_length != sizeof(response)
        || !write_exact(client, response, response_length)) {
        result = 28;
        goto done;
    }
    result = 0;

done:
    if (batch) json_decref(batch);
    free(frame);
    return result;
}

static pid_t start_runtime_ingress(const char *path)
{
    int ready_pipe[2];
    pid_t pid;
    if (pipe(ready_pipe) != 0) return -1;
    pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        int listener, client, code;
        struct sockaddr_un address;
        char ready = 'R';
        close(ready_pipe[0]);
        listener = socket(AF_UNIX, SOCK_STREAM, 0);
        if (listener < 0) _exit(30);
        memset(&address, 0, sizeof(address));
        address.sun_family = AF_UNIX;
        if (strlen(path) >= sizeof(address.sun_path)) _exit(31);
        memcpy(address.sun_path, path, strlen(path) + 1u);
        if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
            || chmod(path, 0600) != 0 || listen(listener, 1) != 0)
            _exit(32);
        if (write(ready_pipe[1], &ready, 1) != 1) _exit(33);
        close(ready_pipe[1]);
        client = accept(listener, NULL, NULL);
        if (client < 0) _exit(34);
        code = receive_and_ack(client);
        close(client);
        close(listener);
        unlink(path);
        _exit(code);
    }
    close(ready_pipe[1]);
    {
        char ready = 0;
        ssize_t count;
        do { count = read(ready_pipe[0], &ready, 1); }
        while (count < 0 && errno == EINTR);
        close(ready_pipe[0]);
        if (count != 1 || ready != 'R') {
            (void)waitpid(pid, NULL, 0);
            return -1;
        }
    }
    return pid;
}

int main(void)
{
    char directory[] = "/tmp/avic-knx-publisher-XXXXXX";
    char endpoint[sizeof(((struct sockaddr_un *)0)->sun_path)];
    char *created = mkdtemp(directory);
    avic_knx_telemetry_publisher *publisher = NULL;
    json_t *config = NULL;
    json_t *bindings = NULL;
    json_t *data_plane = NULL;
    json_t *sample = json_true();
    pid_t server;
    int status = 0;
    int delivered = 0;

    CHECK(created != NULL);
    if (!created) return 1;
    (void)snprintf(endpoint, sizeof(endpoint), "%s/runtime.sock", directory);
    server = start_runtime_ingress(endpoint);
    CHECK(server > 0);
    if (server <= 0) goto cleanup;

    bindings = json_pack("[{s:s,s:s,s:i}]",
        "point_id", "ahu.supply_fan", "dpt", "1.001", "group_address", 1000);
    data_plane = json_pack("{s:s,s:i,s:i,s:i,s:s,s:i,s:i,s:i,s:s,s:i,s:i}",
        "endpoint", endpoint,
        "expected_server_pid", (int)server,
        "connect_timeout_ms", 1000,
        "io_timeout_ms", 1000,
        "worker_id", WORKER_ID,
        "generation", 7,
        "runtime_generation", 99,
        "epoch", 99,
        "session_id", "knx-session-99",
        "expected_server_uid", (int)getuid(),
        "expected_server_gid", (int)getgid());
    config = json_object();
    CHECK(bindings && data_plane && config);
    if (!bindings || !data_plane || !config) goto cleanup;
    CHECK(json_object_set_new(config, "point_bindings", bindings) == 0);
    bindings = NULL;
    CHECK(json_object_set_new(config, "data_plane", data_plane) == 0);
    data_plane = NULL;

    CHECK(avic_knx_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 7u) == 1);
    CHECK(publisher != NULL);
    if (!publisher) goto cleanup;
    delivered = avic_knx_telemetry_publish(
        publisher, 1000u, "1.001", "ahu.supply_fan", sample, "boolean", "GOOD", 0u);
    CHECK(delivered == 1);

cleanup:
    avic_knx_telemetry_publisher_destroy(publisher);
    if (sample) json_decref(sample);
    if (bindings) json_decref(bindings);
    if (data_plane) json_decref(data_plane);
    if (config) json_decref(config);
    if (server > 0) {
        if (delivered != 1) (void)kill(server, SIGTERM);
        if (waitpid(server, &status, 0) < 0
            || !WIFEXITED(status)
            || (delivered == 1 && WEXITSTATUS(status) != 0))
            ++failures;
    }
    (void)unlink(endpoint);
    (void)rmdir(directory);
    if (failures) {
        fprintf(stderr, "KNX telemetry publisher E2E failed: %d\n", failures);
        return 1;
    }
    puts("KNX telemetry publisher UDS/ACK E2E passed");
    return 0;
}
