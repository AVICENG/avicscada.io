#include "telemetry_publisher.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <string.h>

#ifdef _WIN32
#define VALID_CONFIG \
    "{\"protocol\":\"modbus-tcp\",\"host\":\"127.0.0.1\",\"port\":1502,\"unit_id\":7,\"unit_ids\":[7,8],\"timeout\":2.0,\"data_plane\":{\"endpoint\":\"\\\\\\\\.\\\\pipe\\\\avic-worker-test\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_sid\":\"S-1-5-18\"},\"point_bindings\":[{\"unit_id\":7,\"function\":3,\"address\":10,\"point_id\":\"ahu.supply_temp\"}]}"
#else
#define VALID_CONFIG \
    "{\"protocol\":\"modbus-tcp\",\"host\":\"127.0.0.1\",\"port\":1502,\"unit_id\":7,\"unit_ids\":[7,8],\"timeout\":2.0,\"data_plane\":{\"endpoint\":\"/run/avic/station/worker.sock\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_uid\":0,\"expected_server_gid\":0},\"point_bindings\":[{\"unit_id\":7,\"function\":3,\"address\":10,\"point_id\":\"ahu.supply_temp\"}]}"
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
    assert(avic_modbus_telemetry_publish_read(publisher, 7, 3, 11, value) == 0);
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
    json_t *outside_scope = json_array_get(bindings, 0);
    assert(json_object_set_new(outside_scope, "unit_id", json_integer(9)) == 0);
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

int main(void)
{
    test_valid_configuration_and_unmapped_point();
    test_rtu_configuration_and_unmapped_point();
    test_batch_skips_unmapped_registers_without_splitting_delivery();
    test_generation_worker_and_endpoint_validation();
    test_binding_validation();
    test_partial_and_unknown_configuration_fail_closed();
    test_absent_data_plane_is_not_authority();
    return 0;
}
