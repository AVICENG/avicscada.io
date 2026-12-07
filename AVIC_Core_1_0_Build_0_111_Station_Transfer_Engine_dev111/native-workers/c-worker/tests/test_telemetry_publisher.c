#ifndef _WIN32
#define _GNU_SOURCE
#endif
#include "telemetry_publisher.h"
#ifndef _WIN32
#include "avic_worker_data_v1.h"
#endif

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <string.h>
#ifndef _WIN32
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#endif
#ifndef _WIN32
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

#ifdef _WIN32
#define VALID_CONFIG \
    "{\"protocol\":\"modbus-tcp\",\"host\":\"127.0.0.1\",\"port\":1502,\"unit_id\":1,\"timeout\":2.0,\"data_plane\":{\"endpoint\":\"\\\\\\\\.\\\\pipe\\\\avic-worker-test\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_sid\":\"S-1-5-18\"},\"point_bindings\":[{\"unit_id\":1,\"function\":3,\"address\":10,\"point_id\":\"ahu.supply_temp\"}]}"
#else
#define VALID_CONFIG \
    "{\"protocol\":\"modbus-tcp\",\"host\":\"127.0.0.1\",\"port\":1502,\"unit_id\":1,\"timeout\":2.0,\"data_plane\":{\"endpoint\":\"/run/avic/station/worker.sock\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_uid\":0,\"expected_server_gid\":0},\"point_bindings\":[{\"unit_id\":1,\"function\":3,\"address\":10,\"point_id\":\"ahu.supply_temp\"}]}"
#endif

#ifdef _WIN32
#define VALID_RTU_CONFIG \
    "{\"protocol\":\"modbus-rtu\",\"serial_port\":\"COM10\",\"baud_rate\":9600,\"unit_id\":7,\"unit_ids\":[7,8],\"timeout\":2,\"parity\":\"N\",\"data_bits\":8,\"stop_bits\":1,\"rts_mode\":\"none\",\"data_plane\":{\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"endpoint\":\"\\\\\\\\.\\\\pipe\\\\avic-worker-test\",\"expected_server_sid\":\"S-1-5-18\"},\"point_bindings\":[{\"unit_id\":7,\"function\":3,\"address\":0,\"point_id\":\"rtu.supply_temp\"}]}"
#else
#define VALID_RTU_CONFIG \
    "{\"protocol\":\"modbus-rtu\",\"serial_port\":\"/dev/ttyUSB0\",\"baud_rate\":9600,\"unit_id\":7,\"unit_ids\":[7,8],\"timeout\":2,\"parity\":\"N\",\"data_bits\":8,\"stop_bits\":1,\"rts_mode\":\"none\",\"data_plane\":{\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"endpoint\":\"/run/avic/station/worker.sock\",\"expected_server_uid\":0,\"expected_server_gid\":0},\"point_bindings\":[{\"unit_id\":7,\"function\":3,\"address\":0,\"point_id\":\"rtu.supply_temp\"}]}"
#endif

#define WORKER_ID "12345678-1234-4234-8234-123456789abc"

static json_t *load_valid(void)
{
    json_error_t error;
    json_t *config = json_loads(VALID_CONFIG, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    return config;
}

static void assert_rejected(json_t *config)
{
    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == -1);
    assert(publisher == NULL);
}

static void test_valid_configuration_and_unmapped_point(void)
{
    json_t *config = load_valid();
    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == 1);
    assert(publisher != NULL);
    json_t *value = json_integer(1234);
    assert(value != NULL);
    /* Unmapped reads are intentionally not sent to Runtime. */
    assert(avic_modbus_telemetry_publish_read(publisher, 1, 3, 11, value) == 0);
    json_decref(value);
    avic_modbus_telemetry_publisher_destroy(publisher);
    json_decref(config);
}

static void test_rtu_configuration_and_unmapped_point(void)
{
    json_error_t error;
    json_t *config = json_loads(VALID_RTU_CONFIG, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == 1);
    assert(publisher != NULL);
    json_t *value = json_integer(1234);
    assert(value != NULL);
    /* The RTU publisher uses the same allowlist/admission contract as TCP. */
    assert(avic_modbus_telemetry_publish_read(publisher, 8, 3, 0, value) == 0);
    json_decref(value);
    avic_modbus_telemetry_publisher_destroy(publisher);
    json_decref(config);
}

static void test_batch_skips_unmapped_registers_without_splitting_delivery(void)
{
    json_t *config = load_valid();
    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == 1);
    json_t *values = json_array();
    assert(values != NULL);
    assert(json_array_append_new(values, json_integer(100)) == 0);
    assert(json_array_append_new(values, json_integer(200)) == 0);
    /* Addresses 11 and 12 are unmapped; the publisher emits no frame. */
    assert(avic_modbus_telemetry_publish_batch(publisher, 1, 3, 11, values) == 0);
    json_decref(values);
    avic_modbus_telemetry_publisher_destroy(publisher);
    json_decref(config);
}

static void test_generation_worker_and_endpoint_validation(void)
{
    json_t *config = load_valid();
    json_t *dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "generation", json_integer(10)) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "worker_id",
        json_string("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "endpoint", json_string("")) == 0);
    assert_rejected(config);
    json_decref(config);
}

static void test_binding_validation(void)
{
    json_t *config = load_valid();
    json_t *binding = json_array_get(json_object_get(config, "point_bindings"), 0);
    assert(json_object_set_new(binding, "function", json_integer(5)) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    json_t *dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "runtime_generation", json_integer(100)) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "session_id", json_string("")) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    json_t *bindings = json_object_get(config, "point_bindings");
    json_t *duplicate = json_deep_copy(json_array_get(bindings, 0));
    assert(duplicate != NULL);
    assert(json_array_append_new(bindings, duplicate) == 0);
    assert_rejected(config);
    json_decref(config);

    config = load_valid();
    bindings = json_object_get(config, "point_bindings");
    duplicate = json_deep_copy(json_array_get(bindings, 0));
    assert(duplicate != NULL);
    assert(json_object_set_new(duplicate, "address", json_integer(11)) == 0);
    assert(json_array_append_new(bindings, duplicate) == 0);
    assert_rejected(config);
    json_decref(config);
}

static void test_partial_and_unknown_configuration_fail_closed(void)
{
    json_error_t error;
    json_t *partial = json_loads("{\"data_plane\":{}}", 0, &error);
    assert(partial != NULL);
    assert_rejected(partial);
    json_decref(partial);

    json_t *config = load_valid();
    assert(json_object_set_new(config, "unexpected", json_true()) == 0);
    assert_rejected(config);
    json_decref(config);
}

static void test_absent_data_plane_is_not_authority(void)
{
    json_error_t error;
    json_t *config = json_loads("{\"protocol\":\"modbus-tcp\"}", 0, &error);
    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == 0);
    assert(publisher == NULL);
    json_t *value = json_integer(1);
    assert(value != NULL);
    assert(avic_modbus_telemetry_publish_read(NULL, 1, 3, 10, value) == 2);
    json_decref(value);
    json_decref(config);
}


#ifndef _WIN32
static int read_all(int fd, uint8_t *buffer, size_t length)
{
    size_t offset = 0;
    while (offset < length) {
        ssize_t count = read(fd, buffer + offset, length - offset);
        if (count > 0) offset += (size_t)count;
        else if (count < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}

static int write_all(int fd, const uint8_t *buffer, size_t length)
{
    size_t offset = 0;
    while (offset < length) {
        ssize_t count = write(fd, buffer + offset, length - offset);
        if (count > 0) offset += (size_t)count;
        else if (count < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}

/* A local authenticated UDS peer verifies the exact frame emitted by the
 * production publisher. This is a transport/payload contract test, not a
 * substitute for the Rust Station Runtime integration acceptance. */
static void test_mapped_batch_delivers_only_allowlisted_points(void)
{
    char directory[] = "/tmp/avic-modbus-publisher-XXXXXX";
    assert(mkdtemp(directory) != NULL);
    char endpoint[sizeof(((struct sockaddr_un *)0)->sun_path)];
    assert(snprintf(endpoint, sizeof(endpoint), "%s/worker.sock", directory) > 0);

    int ready_pipe[2];
    assert(pipe(ready_pipe) == 0);
    pid_t server_pid = fork();
    assert(server_pid >= 0);
    if (server_pid == 0) {
        close(ready_pipe[0]);
        int listener = socket(AF_UNIX, SOCK_STREAM, 0);
        if (listener < 0) _exit(10);
        struct sockaddr_un address;
        memset(&address, 0, sizeof(address));
        address.sun_family = AF_UNIX;
        if (strlen(endpoint) >= sizeof(address.sun_path)) _exit(11);
        memcpy(address.sun_path, endpoint, strlen(endpoint) + 1);
        if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
            || chmod(endpoint, 0600) != 0 || listen(listener, 1) != 0) _exit(12);
        const uint8_t ready = 1;
        if (write(ready_pipe[1], &ready, sizeof(ready)) != (ssize_t)sizeof(ready))
            _exit(13);
        close(ready_pipe[1]);

        int client = accept(listener, NULL, NULL);
        if (client < 0) _exit(14);
        uint8_t frame[AVIC_WORKER_HEADER_SIZE + 4096];
        if (!read_all(client, frame, AVIC_WORKER_HEADER_SIZE)) _exit(15);
        uint32_t payload_length = ((uint32_t)frame[16] << 24)
            | ((uint32_t)frame[17] << 16) | ((uint32_t)frame[18] << 8)
            | (uint32_t)frame[19];
        if (payload_length == 0 || payload_length > 4096
            || !read_all(client, frame + AVIC_WORKER_HEADER_SIZE, payload_length))
            _exit(16);

        avic_worker_frame_view request;
        if (avic_worker_frame_decode(frame, AVIC_WORKER_HEADER_SIZE + payload_length,
                                     &request) != AVIC_WORKER_FRAME_OK
            || request.message_kind != AVIC_WORKER_TELEMETRY_BATCH
            || strcmp(request.worker_id, WORKER_ID) != 0
            || request.station_generation != 9 || request.sequence != 1
            || request.correlation_id != 1) _exit(17);

        json_error_t error;
        json_t *batch = json_loadb((const char *)request.payload,
                                   request.payload_length, JSON_REJECT_DUPLICATES, &error);
        json_t *items = batch ? json_object_get(batch, "items") : NULL;
        json_t *item = json_is_array(items) && json_array_size(items) == 1
            ? json_array_get(items, 0) : NULL;
        if (!json_is_object(batch)
            || json_integer_value(json_object_get(batch, "schema_version")) != 1
            || !json_is_object(item)
            || !json_is_string(json_object_get(item, "point_id"))
            || strcmp(json_string_value(json_object_get(item, "point_id")),
                      "ahu.supply_temp") != 0
            || json_integer_value(json_object_get(item, "value")) != 1234
            || !json_is_string(json_object_get(item, "quality"))
            || strcmp(json_string_value(json_object_get(item, "quality")), "GOOD") != 0
            || json_integer_value(json_object_get(item, "sequence")) != 1
            || !json_is_null(json_object_get(item, "source_timestamp_ns"))
            || json_integer_value(json_object_get(item, "status_flags")) != 0) {
            if (batch) json_decref(batch);
            _exit(18);
        }
        json_decref(batch);

        uint8_t response[AVIC_WORKER_HEADER_SIZE];
        avic_worker_frame_fields ack = {
            AVIC_WORKER_ACK, 0, request.worker_id, request.station_generation,
            request.sequence, request.correlation_id
        };
        size_t response_length = 0;
        if (avic_worker_frame_encode(response, sizeof(response), &ack, NULL, 0,
                                     &response_length) != AVIC_WORKER_FRAME_OK
            || !write_all(client, response, response_length)) _exit(19);
        close(client);
        close(listener);
        unlink(endpoint);
        _exit(0);
    }

    close(ready_pipe[1]);
    uint8_t ready = 0;
    assert(read(ready_pipe[0], &ready, sizeof(ready)) == (ssize_t)sizeof(ready));
    close(ready_pipe[0]);
    assert(ready == 1);

    json_t *config = load_valid();
    json_t *dp = json_object_get(config, "data_plane");
    assert(json_object_set_new(dp, "endpoint", json_string(endpoint)) == 0);
    assert(json_object_set_new(dp, "expected_server_pid",
                               json_integer((json_int_t)server_pid)) == 0);
    assert(json_object_set_new(dp, "expected_server_uid",
                               json_integer((json_int_t)getuid())) == 0);
    assert(json_object_set_new(dp, "expected_server_gid",
                               json_integer((json_int_t)getgid())) == 0);

    avic_modbus_telemetry_publisher *publisher = NULL;
    assert(avic_modbus_telemetry_publisher_configure(
        &publisher, config, WORKER_ID, 9) == 1);
    json_t *values = json_array();
    assert(values != NULL);
    assert(json_array_append_new(values, json_integer(1234)) == 0);
    assert(json_array_append_new(values, json_integer(5678)) == 0);
    /* Address 10 is mapped; address 11 is not. One atomic frame must contain
       only the mapped point and the publisher must wait for the matching ACK. */
    assert(avic_modbus_telemetry_publish_batch(publisher, 1, 3, 10, values) == 1);

    json_decref(values);
    avic_modbus_telemetry_publisher_destroy(publisher);
    json_decref(config);
    int child_status = 0;
    assert(waitpid(server_pid, &child_status, 0) == server_pid);
    assert(WIFEXITED(child_status) && WEXITSTATUS(child_status) == 0);
    unlink(endpoint);
    assert(rmdir(directory) == 0);
}
#endif

int main(void)
{
    test_valid_configuration_and_unmapped_point();
    test_rtu_configuration_and_unmapped_point();
    test_batch_skips_unmapped_registers_without_splitting_delivery();
    test_generation_worker_and_endpoint_validation();
    test_binding_validation();
    test_partial_and_unknown_configuration_fail_closed();
    test_absent_data_plane_is_not_authority();
#ifndef _WIN32
    test_mapped_batch_delivers_only_allowlisted_points();
#endif
    return 0;
}
