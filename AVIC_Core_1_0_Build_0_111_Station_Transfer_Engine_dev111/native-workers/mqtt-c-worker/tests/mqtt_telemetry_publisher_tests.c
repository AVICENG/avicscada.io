#include "mqtt_telemetry_publisher.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <string.h>

#ifdef _WIN32
#define DATA_PLANE \
    "\"data_plane\":{\"endpoint\":\"\\\\\\\\.\\\\pipe\\\\avic-worker-mqtt-ci\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_sid\":\"S-1-5-18\"}"
#else
#define DATA_PLANE \
    "\"data_plane\":{\"endpoint\":\"/run/avic/station/mqtt-ci.sock\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_uid\":0,\"expected_server_gid\":0}"
#endif

static const char *valid_config =
    "{" DATA_PLANE ",\"bindings\":["
    "{\"point_id\":\"ahu.supply_temp\",\"topic\":\"site/ahu/temp\",\"qos\":1,\"decoder\":\"json-number\"},"
    "{\"point_id\":\"ahu.enable\",\"topic\":\"site/ahu/enable\",\"qos\":1,\"decoder\":\"json-boolean\"}]}";

static void test_batch_schema(void)
{
    json_error_t error;
    json_t *typed = json_loads("{\"value\":21.5,\"value_type\":\"number\"}", 0, &error);
    json_t *batch = NULL;
    assert(typed != NULL);
    assert(avic_mqtt_telemetry_build_batch("ahu.supply_temp", typed, 7, &batch) == 1);
    assert(json_is_object(batch));
    assert(json_integer_value(json_object_get(batch, "schema_version")) == 1);
    json_t *items = json_object_get(batch, "items");
    assert(json_is_array(items) && json_array_size(items) == 1);
    json_t *item = json_array_get(items, 0);
    assert(strcmp(json_string_value(json_object_get(item, "point_id")), "ahu.supply_temp") == 0);
    assert(json_real_value(json_object_get(item, "value")) == 21.5);
    assert(strcmp(json_string_value(json_object_get(item, "quality")), "GOOD") == 0);
    assert(json_integer_value(json_object_get(item, "sequence")) == 7);
    assert(json_is_null(json_object_get(item, "source_timestamp_ns")));
    assert(json_integer_value(json_object_get(item, "status_flags")) == 0);
    json_decref(batch);
    json_decref(typed);

    typed = json_loads("{\"value\":true,\"value_type\":\"boolean\"}", 0, &error);
    assert(typed != NULL);
    assert(avic_mqtt_telemetry_build_batch("ahu.enable", typed, 1, &batch) == 1);
    json_decref(batch);
    json_decref(typed);

    typed = json_loads("{\"value\":true,\"value_type\":\"number\"}", 0, &error);
    assert(typed != NULL);
    assert(avic_mqtt_telemetry_build_batch("ahu.enable", typed, 1, &batch) == 0);
    assert(batch == NULL);
    json_decref(typed);
    assert(avic_mqtt_telemetry_build_batch("bad\npoint", NULL, 1, &batch) == 0);
    assert(avic_mqtt_telemetry_build_batch("ahu.enable", NULL, 0, &batch) == 0);
}

static void test_descriptor_binding_and_generation(void)
{
    json_error_t error;
    json_t *config = json_loads(valid_config, JSON_REJECT_DUPLICATES, &error);
    avic_mqtt_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 1);
    assert(publisher != NULL);
    avic_mqtt_telemetry_publisher_destroy(publisher);
    publisher = NULL;

    json_t *data_plane = json_object_get(config, "data_plane");
    assert(json_object_set_new(data_plane, "generation", json_integer(10)) == 0);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(config);

    config = json_loads(valid_config, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    data_plane = json_object_get(config, "data_plane");
    assert(json_object_set_new(data_plane, "session_id", json_string("")) == 0);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(config);
}

static void test_missing_or_mismatched_descriptor_fails_closed(void)
{
    json_error_t error;
    avic_mqtt_telemetry_publisher *publisher = NULL;
    json_t *config = json_loads(
        "{\"bindings\":[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"json-number\"}]}",
        JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(config);

    config = json_loads(valid_config, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", 9) == -1);
    assert(publisher == NULL);
    json_decref(config);
}


static void test_endpoint_namespace_fails_closed(void)
{
    json_error_t error;
    avic_mqtt_telemetry_publisher *publisher = NULL;
    json_t *config = json_loads(valid_config, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    json_t *data_plane = json_object_get(config, "data_plane");
#ifdef _WIN32
    const char *invalid_endpoint = "\\\\server\\pipe\\avic-worker-mqtt-ci";
#else
    const char *invalid_endpoint = "relative.sock";
#endif
    assert(json_object_set_new(data_plane, "endpoint", json_string(invalid_endpoint)) == 0);
    assert(avic_mqtt_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(config);
}

int main(void)
{
    test_batch_schema();
    test_descriptor_binding_and_generation();
    test_missing_or_mismatched_descriptor_fails_closed();
    test_endpoint_namespace_fails_closed();
    return 0;
}
