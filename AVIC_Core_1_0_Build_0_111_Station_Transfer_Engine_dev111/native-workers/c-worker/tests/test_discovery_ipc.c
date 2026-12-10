#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <modbus.h>
#include <uuid/uuid.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MAX_FRAME (1024u * 1024u)
#define WORKER_ID "12345678-1234-4234-8234-123456789abc"

static int write_all(int fd, const void *data, size_t length)
{
    const uint8_t *bytes = (const uint8_t *)data;
    size_t offset = 0;
    while (offset < length) {
        ssize_t written = write(fd, bytes + offset, length - offset);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return 0;
        offset += (size_t)written;
    }
    return 1;
}

static int read_exact_timeout(int fd, void *data, size_t length, int timeout_ms)
{
    uint8_t *bytes = (uint8_t *)data;
    size_t offset = 0;
    while (offset < length) {
        struct pollfd descriptor = { fd, POLLIN, 0 };
        int ready = poll(&descriptor, 1, timeout_ms);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0 || (descriptor.revents & (POLLERR | POLLNVAL)) != 0) return 0;
        ssize_t received = read(fd, bytes + offset, length - offset);
        if (received < 0 && errno == EINTR) continue;
        if (received <= 0) return 0;
        offset += (size_t)received;
    }
    return 1;
}

static int send_frame(int fd, json_t *request)
{
    char *body = json_dumps(request, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) return 0;
    size_t length = strlen(body);
    if (length == 0 || length > MAX_FRAME) {
        free(body);
        return 0;
    }
    uint32_t size = (uint32_t)length;
    uint8_t header[4] = {
        (uint8_t)(size >> 24), (uint8_t)(size >> 16),
        (uint8_t)(size >> 8), (uint8_t)size
    };
    int ok = write_all(fd, header, sizeof(header))
        && write_all(fd, body, length);
    free(body);
    return ok;
}

static json_t *receive_frame(int fd)
{
    uint8_t header[4];
    if (!read_exact_timeout(fd, header, sizeof(header), 5000)) return NULL;
    uint32_t length = ((uint32_t)header[0] << 24)
        | ((uint32_t)header[1] << 16)
        | ((uint32_t)header[2] << 8)
        | (uint32_t)header[3];
    if (length == 0 || length > MAX_FRAME) return NULL;
    char *body = (char *)malloc((size_t)length);
    if (!body) return NULL;
    if (!read_exact_timeout(fd, body, length, 5000)) {
        free(body);
        return NULL;
    }
    json_error_t error;
    json_t *response = json_loadb(body, length, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return response;
}

static json_t *worker_request(int input_fd, int output_fd, uint64_t sequence,
                              const char *kind, json_t *payload)
{
    uuid_t message_uuid;
    char message_id[37];
    uuid_generate_random(message_uuid);
    uuid_unparse_lower(message_uuid, message_id);

    json_t *request = json_object();
    if (!request) {
        json_decref(payload);
        return NULL;
    }
    int ok = json_object_set_new(request, "contract", json_string("avic.driver.ipc")) == 0
        && json_object_set_new(request, "version", json_integer(1)) == 0
        && json_object_set_new(request, "sequence", json_integer((json_int_t)sequence)) == 0
        && json_object_set_new(request, "message_id", json_string(message_id)) == 0
        && json_object_set_new(request, "kind", json_string(kind)) == 0
        && json_object_set_new(request, "installation_id", json_string("install-sim")) == 0
        && json_object_set_new(request, "project_id", json_string("project-sim")) == 0
        && json_object_set_new(request, "station_id", json_string("station-sim")) == 0
        && json_object_set_new(request, "driver_instance_id", json_string("driver-modbus-tcp")) == 0
        && json_object_set_new(request, "worker_id", json_string(WORKER_ID)) == 0
        && json_object_set_new(request, "generation", json_integer(7)) == 0
        && json_object_set_new(request, "payload", payload) == 0;
    if (!ok || !send_frame(input_fd, request)) {
        json_decref(request);
        return NULL;
    }
    json_decref(request);
    return receive_frame(output_fd);
}

static int response_kind_is(const json_t *response, const char *expected)
{
    const char *kind = json_string_value(json_object_get((json_t *)response, "kind"));
    return kind && strcmp(kind, expected) == 0;
}

static void stop_child(pid_t child)
{
    if (child <= 0) return;
    (void)kill(child, SIGTERM);
    int status = 0;
    for (int attempt = 0; attempt < 20; ++attempt) {
        pid_t result = waitpid(child, &status, WNOHANG);
        if (result == child) return;
        struct timespec pause = { 0, 50000000L };
        (void)nanosleep(&pause, NULL);
    }
    (void)kill(child, SIGKILL);
    (void)waitpid(child, &status, 0);
}

static int verify_register_readback(const char *host, int port, int unit_id,
                                   int address, uint16_t expected)
{
    modbus_t *client = modbus_new_tcp(host, port);
    if (!client) return 0;
    struct timeval response_timeout = { 2, 0 };
    if (modbus_set_response_timeout(client, response_timeout.tv_sec,
                                    response_timeout.tv_usec) == -1
        || modbus_connect(client) == -1
        || modbus_set_slave(client, unit_id) == -1) {
        modbus_free(client);
        return 0;
    }
    uint16_t actual = 0;
    int count = modbus_read_registers(client, address, 1, &actual);
    modbus_close(client);
    modbus_free(client);
    if (count != 1 || actual != expected) {
        fprintf(stderr, "Independent Modbus readback mismatch: expected=%u actual=%u count=%d\n",
                (unsigned)expected, (unsigned)actual, count);
        return 0;
    }
    printf("Modbus simulator independent readback: PASS (Unit ID %d, holding register %d = %u)\n",
           unit_id, address, (unsigned)actual);
    return 1;
}

static int run_acceptance(const char *worker_path, const char *simulator_path)
{
    int worker_input[2] = { -1, -1 };
    int worker_output[2] = { -1, -1 };
    pid_t simulator = -1;
    pid_t worker = -1;
    int result = 1;

    simulator = fork();
    if (simulator == 0) {
        int null_fd = open("/dev/null", O_WRONLY);
        if (null_fd >= 0) {
            (void)dup2(null_fd, STDOUT_FILENO);
            (void)dup2(null_fd, STDERR_FILENO);
            close(null_fd);
        }
        execl(simulator_path, simulator_path, "15020", (char *)NULL);
        _exit(127);
    }
    if (simulator < 0 || pipe(worker_input) != 0 || pipe(worker_output) != 0) goto cleanup;

    worker = fork();
    if (worker == 0) {
        close(worker_input[1]);
        close(worker_output[0]);
        (void)dup2(worker_input[0], STDIN_FILENO);
        (void)dup2(worker_output[1], STDOUT_FILENO);
        int null_fd = open("/dev/null", O_WRONLY);
        if (null_fd >= 0) {
            (void)dup2(null_fd, STDERR_FILENO);
            close(null_fd);
        }
        close(worker_input[0]);
        close(worker_output[1]);
        execl(worker_path, worker_path, (char *)NULL);
        _exit(127);
    }
    if (worker < 0) goto cleanup;
    close(worker_input[0]);
    worker_input[0] = -1;
    close(worker_output[1]);
    worker_output[1] = -1;

    struct timespec startup = { 0, 300000000L };
    (void)nanosleep(&startup, NULL);

    json_t *payload = json_pack("{s:i,s:s}",
        "handshake_version", 1, "driver_id", "modbus-tcp");
    json_t *response = worker_request(worker_input[1], worker_output[0], 1,
        "initialize", payload);
    if (!response || !response_kind_is(response, "ready")) {
        fprintf(stderr, "Modbus Worker did not complete READY handshake\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);

    payload = json_object();
    if (!payload
        || json_object_set_new(payload, "protocol", json_string("modbus-tcp")) != 0
        || json_object_set_new(payload, "host", json_string("127.0.0.1")) != 0
        || json_object_set_new(payload, "port", json_integer(15020)) != 0
        || json_object_set_new(payload, "unit_id", json_integer(7)) != 0
        || json_object_set_new(payload, "unit_ids",
            json_pack("[i,i]", 7, 8)) != 0
        || json_object_set_new(payload, "timeout", json_real(2.0)) != 0) {
        if (payload) json_decref(payload);
        goto cleanup;
    }
    response = worker_request(worker_input[1], worker_output[0], 2,
        "configure", payload);
    if (!response || !response_kind_is(response, "configured")) {
        fprintf(stderr, "Modbus Worker rejected simulator configuration\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);

    response = worker_request(worker_input[1], worker_output[0], 3,
        "start", json_object());
    if (!response || !response_kind_is(response, "status")) {
        fprintf(stderr, "Modbus Worker did not enter RUNNING state\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);

    payload = json_pack("{s:s,s:i,s:i,s:i,s:o}",
        "protocol", "modbus-tcp", "function", 3, "address", 0, "count", 2,
        "unit_ids", json_pack("[i]", 9));
    response = worker_request(worker_input[1], worker_output[0], 4,
        "discover", payload);
    if (!response || !response_kind_is(response, "discover_error")) {
        fprintf(stderr, "Modbus Worker accepted an out-of-scope Unit ID\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);

    payload = json_pack("{s:s,s:[i],s:i,s:i,s:i}",
        "protocol", "modbus-tcp", "unit_ids", 7,
        "function", 3, "address", 0, "count", 2);
    response = worker_request(worker_input[1], worker_output[0], 5,
        "discover", payload);
    if (!response || !response_kind_is(response, "discover_result")) {
        fprintf(stderr, "Modbus Worker discovery command failed\n");
        if (response) json_decref(response);
        goto cleanup;
    }

    json_t *body = json_object_get(response, "payload");
    json_t *observations = body ? json_object_get(body, "observations") : NULL;
    json_t *non_responding = body ? json_object_get(body, "non_responding_unit_ids") : NULL;
    json_t *candidate = json_is_array(observations)
        ? json_array_get(observations, 0) : NULL;
    const char *address = candidate
        ? json_string_value(json_object_get(candidate, "protocol_address")) : NULL;
    const char *protocol = candidate
        ? json_string_value(json_object_get(candidate, "protocol")) : NULL;
    const char *source_driver = candidate
        ? json_string_value(json_object_get(candidate, "source_driver_id")) : NULL;
    json_t *confidence = candidate
        ? json_object_get(candidate, "confidence_basis_points") : NULL;
    int valid = json_is_array(observations) && json_array_size(observations) == 1
        && json_is_array(non_responding) && json_array_size(non_responding) == 0
        && address && strcmp(address, "127.0.0.1:15020/unit/7") == 0
        && protocol && strcmp(protocol, "modbus") == 0
        && source_driver && strcmp(source_driver, "driver-modbus-tcp") == 0
        && json_is_integer(confidence) && json_integer_value(confidence) == 5000;
    json_decref(response);
    if (!valid) {
        fprintf(stderr, "Modbus simulator discovery candidate did not match the expected scoped observation\n");
        goto cleanup;
    }
    puts("Modbus TCP simulator -> C Worker discovery: PASS (Unit ID 7, FC03, address 0, count 2)");

    payload = json_pack("{s:s,s:s,s:i,s:i,s:i,s:i,s:i,s:s,s:i}",
        "protocol", "modbus-tcp", "host", "127.0.0.1",
        "port", 15020, "unit_id", 9, "timeout_ms", 2000,
        "function", 6, "address", 0, "point_id", "sim/holding/40001", "value", 231);
    response = worker_request(worker_input[1], worker_output[0], 6,
        "write", payload);
    if (!response || !response_kind_is(response, "write_error")) {
        fprintf(stderr, "Modbus Worker accepted a write to an out-of-scope Unit ID\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);

    payload = json_pack("{s:s,s:s,s:i,s:i,s:i,s:i,s:i,s:s,s:i}",
        "protocol", "modbus-tcp", "host", "127.0.0.1",
        "port", 15020, "unit_id", 7, "timeout_ms", 2000,
        "function", 6, "address", 0, "point_id", "sim/holding/40001", "value", 231);
    response = worker_request(worker_input[1], worker_output[0], 7,
        "write", payload);
    if (!response || !response_kind_is(response, "write_result")) {
        char *diagnostic = response ? json_dumps(response, JSON_COMPACT | JSON_ENSURE_ASCII) : NULL;
        fprintf(stderr, "Modbus Worker failed to write holding register 40001: %s\n",
                diagnostic ? diagnostic : "<no response>");
        free(diagnostic);
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);
    puts("Modbus TCP simulator <- C Worker write: PASS (Unit ID 7, FC06, address 0, value 231)");

    uuid_t attempt_uuid;
    char attempt_id[37];
    uuid_generate_random(attempt_uuid);
    uuid_unparse_lower(attempt_uuid, attempt_id);
    payload = json_pack("{s:i,s:s}", "stop_version", 1,
        "lifecycle_attempt_id", attempt_id);
    response = worker_request(worker_input[1], worker_output[0], 8,
        "stop", payload);
    if (!response || !response_kind_is(response, "stop_ack")) {
        fprintf(stderr, "Modbus Worker STOP v1 acknowledgement failed\n");
        if (response) json_decref(response);
        goto cleanup;
    }
    json_decref(response);
    result = 0;

cleanup:
    for (size_t i = 0; i < 2; ++i) {
        if (worker_input[i] >= 0) close(worker_input[i]);
        if (worker_output[i] >= 0) close(worker_output[i]);
    }
    if (worker > 0) {
        int status = 0;
        if (result == 0) {
            if (waitpid(worker, &status, 0) != worker || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
                fprintf(stderr, "Modbus Worker did not exit cleanly after STOP v1\n");
                result = 1;
            }
        } else {
            stop_child(worker);
        }
    }
    if (result == 0 && !verify_register_readback("127.0.0.1", 15020, 7, 0, 231))
        result = 1;
    if (simulator > 0) stop_child(simulator);
    return result;
}

int main(int argc, char **argv)
{
    if (argc != 3) {
        fprintf(stderr, "usage: %s <modbus-worker> <modbus-simulator>\n", argv[0]);
        return 2;
    }
    return run_acceptance(argv[1], argv[2]);
}
