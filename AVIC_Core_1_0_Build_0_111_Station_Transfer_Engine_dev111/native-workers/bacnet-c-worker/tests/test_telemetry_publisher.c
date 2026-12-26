#include "telemetry_publisher.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <string.h>

#ifdef _WIN32
#define VALID_CONFIG \
    "{\"data_plane\":{\"endpoint\":\"\\\\\\\\.\\\\pipe\\\\avic-worker-test\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_sid\":\"S-1-5-18\"},\"point_bindings\":[{\"device_instance\":123,\"object_type\":0,\"object_instance\":1,\"property_id\":85,\"point_id\":\"ahu.supply_temp\"}]}"
#else
#define VALID_CONFIG \
    "{\"data_plane\":{\"endpoint\":\"/run/avic/station/worker.sock\",\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\",\"expected_server_uid\":0,\"expected_server_gid\":0},\"point_bindings\":[{\"device_instance\":123,\"object_type\":0,\"object_instance\":1,\"property_id\":85,\"point_id\":\"ahu.supply_temp\"}]}"
#endif

static void test_peer_endpoint_normalizes_ip_and_mstp(void)
{
    char endpoint[97];
    uint16_t port = 0u;
    const uint8_t ip_mac[6] = {192u, 0u, 2u, 10u, 0xbau, 0xc0u};
    const uint8_t mstp_mac[1] = {42u};
    const uint8_t invalid_mac[1] = {128u};

    assert(avic_bacnet_server_peer_endpoint(
        ip_mac, 6u, 0u, NULL, 0u, 0u, endpoint, &port) == 1);
    assert(strcmp(endpoint, "192.0.2.10") == 0);
    assert(port == 47808u);

    assert(avic_bacnet_server_peer_endpoint(
        mstp_mac, 1u, 2001u, NULL, 0u, 2001u, endpoint, &port) == 1);
    assert(strcmp(endpoint, "mstp://2001/42") == 0);
    assert(port == 0u);

    assert(avic_bacnet_server_peer_endpoint(
        mstp_mac, 1u, 0u, NULL, 0u, 0u, endpoint, &port) == 0);
    assert(avic_bacnet_server_peer_endpoint(
        mstp_mac, 1u, 0u, NULL, 0u, 0xffffu, endpoint, &port) == 0);
    assert(avic_bacnet_server_peer_endpoint(
        invalid_mac, 1u, 2001u, NULL, 0u, 2001u, endpoint, &port) == 0);
    const uint8_t routed_mstp_mac[1] = {99u};
    assert(avic_bacnet_server_peer_endpoint(
        mstp_mac, 1u, 3001u, routed_mstp_mac, 1u,
        2001u, endpoint, &port) == 1);
    assert(strcmp(endpoint, "mstp://3001/99") == 0);
    assert(port == 0u);
    assert(avic_bacnet_server_peer_endpoint(
        ip_mac, 6u, 3001u, ip_mac, 6u,
        2001u, endpoint, &port) == 1);
    assert(strcmp(endpoint, "bip://3001/192.0.2.10:47808") == 0);
    assert(port == 0u);
}

static void test_configure_and_unmapped_read(void)
{
    json_error_t error;
    json_t *config = json_loads(VALID_CONFIG, JSON_REJECT_DUPLICATES, &error);
    avic_bacnet_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 1);
    assert(publisher != NULL);
    json_t *typed = json_pack("{s:s,s:f}", "value_type", "real", "value", 21.5);
    assert(typed != NULL);
    /* No exact object/property binding means no publication and no network I/O. */
    assert(avic_bacnet_telemetry_publish_read(
        publisher, 123, 0, 2, 85, UINT32_MAX, typed, 0) == 0);
    json_decref(typed);
    avic_bacnet_telemetry_publisher_destroy(publisher);

    json_t *stale = json_loads(VALID_CONFIG, 0, &error);
    assert(stale != NULL);
    json_t *data_plane = json_object_get(stale, "data_plane");
    assert(json_object_set_new(data_plane, "generation", json_integer(10)) == 0);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, stale, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(stale);

    stale = json_loads(VALID_CONFIG, 0, &error);
    assert(stale != NULL);
    data_plane = json_object_get(stale, "data_plane");
    assert(json_object_set_new(data_plane, "runtime_generation", json_integer(100)) == 0);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, stale, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(stale);

    stale = json_loads(VALID_CONFIG, 0, &error);
    assert(stale != NULL);
    data_plane = json_object_get(stale, "data_plane");
    assert(json_object_set_new(data_plane, "session_id", json_string("")) == 0);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, stale, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(stale);
    json_decref(config);
}

static void test_partial_and_duplicate_configuration_fail_closed(void)
{
    json_error_t error;
    avic_bacnet_telemetry_publisher *publisher = NULL;
    json_t *partial = json_loads("{\"data_plane\":{}}", 0, &error);
    assert(partial != NULL);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, partial, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(partial);

#ifndef _WIN32
    const char *duplicate_json =
        "{\"data_plane\":{\"endpoint\":\"/run/avic/station/worker.sock\","
        "\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,"
        "\"worker_id\":\"12345678-1234-4234-8234-123456789abc\",\"generation\":9,\"runtime_generation\":99,\"epoch\":99,\"session_id\":\"session-99\","
        "\"expected_server_uid\":0,\"expected_server_gid\":0},"
        "\"point_bindings\":["
        "{\"device_instance\":123,\"object_type\":0,\"object_instance\":1,\"property_id\":85,\"point_id\":\"p1\"},"
        "{\"device_instance\":123,\"object_type\":0,\"object_instance\":1,\"property_id\":85,\"point_id\":\"p2\"}]}";
    json_t *duplicate = json_loads(duplicate_json, 0, &error);
    assert(duplicate != NULL);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, duplicate, "12345678-1234-4234-8234-123456789abc", 9) == -1);
    assert(publisher == NULL);
    json_decref(duplicate);
#endif
}

static void test_device_scoped_bindings_allow_same_object_tuple(void)
{
    json_error_t error;
    json_t *config = json_loads(VALID_CONFIG, JSON_REJECT_DUPLICATES, &error);
    avic_bacnet_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    json_t *bindings = json_array();
    assert(bindings != NULL);
    assert(json_array_append_new(bindings, json_pack(
        "{s:i,s:i,s:i,s:i,s:s}",
        "device_instance", 1001,
        "object_type", 0,
        "object_instance", 1,
        "property_id", 85,
        "point_id", "ahu1.supply_temp")) == 0);
    assert(json_array_append_new(bindings, json_pack(
        "{s:i,s:i,s:i,s:i,s:s}",
        "device_instance", 1002,
        "object_type", 0,
        "object_instance", 1,
        "property_id", 85,
        "point_id", "ahu2.supply_temp")) == 0);
    assert(json_object_set_new(config, "point_bindings", bindings) == 0);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 1);
    assert(publisher != NULL);
    json_t *typed = json_pack("{s:s,s:f}", "value_type", "real", "value", 22.0);
    assert(typed != NULL);
    /* COV is fail-closed until PollList has supplied a trusted quality snapshot. */
    assert(avic_bacnet_telemetry_publish_cov_read(
        publisher, 1001, 0, 1, 85, UINT32_MAX, typed) == 0);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 1001, 0, 1, 0) == 1);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 9999, 0, 1, 0) == 0);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 1001, 0, 1, 16) == -1);
    json_decref(typed);
    avic_bacnet_telemetry_publisher_destroy(publisher);
    json_decref(config);
}

static void test_device_instance_remap_is_atomic_and_collision_safe(void)
{
    json_error_t error;
    json_t *config = json_loads(VALID_CONFIG, JSON_REJECT_DUPLICATES, &error);
    avic_bacnet_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 1);
    assert(publisher != NULL);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 123, 0, 1, 0) == 1);
    assert(avic_bacnet_telemetry_remap_device_instance(
        publisher, 123, 456) == 1);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 123, 0, 1, 0) == 0);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 456, 0, 1, 0) == 1);
    assert(avic_bacnet_telemetry_remap_device_instance(
        publisher, 456, 456) == -1);
    assert(avic_bacnet_telemetry_remap_device_instance(
        publisher, 456, 4194303u) == -1);
    avic_bacnet_telemetry_publisher_destroy(publisher);
    publisher = NULL;
    json_decref(config);

    config = json_loads(VALID_CONFIG, JSON_REJECT_DUPLICATES, &error);
    assert(config != NULL);
    json_t *bindings = json_array();
    assert(bindings != NULL);
    assert(json_array_append_new(bindings, json_pack(
        "{s:i,s:i,s:i,s:i,s:s}",
        "device_instance", 123,
        "object_type", 0,
        "object_instance", 1,
        "property_id", 85,
        "point_id", "ahu1.supply_temp")) == 0);
    assert(json_array_append_new(bindings, json_pack(
        "{s:i,s:i,s:i,s:i,s:s}",
        "device_instance", 456,
        "object_type", 0,
        "object_instance", 1,
        "property_id", 85,
        "point_id", "ahu2.supply_temp")) == 0);
    assert(json_object_set_new(config, "point_bindings", bindings) == 0);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 1);
    assert(avic_bacnet_telemetry_remap_device_instance(
        publisher, 123, 456) == -1);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 123, 0, 1, 0) == 1);
    assert(avic_bacnet_telemetry_update_status_flags(
        publisher, 456, 0, 1, 0) == 1);
    avic_bacnet_telemetry_publisher_destroy(publisher);
    json_decref(config);
}

static void test_absent_data_plane_is_disabled_not_authority(void)
{
    json_error_t error;
    json_t *config = json_loads("{\"protocol\":\"bacnet-ip\"}", 0, &error);
    avic_bacnet_telemetry_publisher *publisher = NULL;
    assert(config != NULL);
    assert(avic_bacnet_telemetry_publisher_configure(
        &publisher, config, "12345678-1234-4234-8234-123456789abc", 9) == 0);
    assert(publisher == NULL);
    json_t *typed = json_pack("{s:s,s:f}", "value_type", "real", "value", 20.0);
    assert(typed != NULL);
    assert(avic_bacnet_telemetry_publish_read(
        publisher, 123, 0, 1, 85, UINT32_MAX, typed, 0) == 2);
    json_decref(typed);
    json_decref(config);
}

int main(void)
{
    test_peer_endpoint_normalizes_ip_and_mstp();
    test_configure_and_unmapped_read();
    test_partial_and_duplicate_configuration_fail_closed();
    test_device_scoped_bindings_allow_same_object_tuple();
    test_device_instance_remap_is_atomic_and_collision_safe();
    test_absent_data_plane_is_disabled_not_authority();
    return 0;
}
