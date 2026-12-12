#include "telemetry_publisher.h"

#include <stdio.h>
#include <string.h>
#ifndef _WIN32
#include <unistd.h>
#endif

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

static json_t *valid_config(void)
{
#ifdef _WIN32
    return json_loads(
        "{\"point_bindings\":[{\"point_id\":\"ahu.supply_fan\",\"dpt\":\"1.001\",\"group_address\":1000}],"
        "\"data_plane\":{\"endpoint\":\"runtime-pipe\","
        "\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,"
        "\"worker_id\":\"11111111-1111-4111-8111-111111111111\",\"generation\":7,"
        "\"runtime_generation\":7,\"epoch\":7,\"session_id\":\"session-7\","
        "\"expected_server_sid\":\"S-1-5-18\"}}", 0, NULL);
#else
    char json[1024];
    (void)snprintf(json, sizeof(json),
        "{\"point_bindings\":[{\"point_id\":\"ahu.supply_fan\",\"dpt\":\"1.001\",\"group_address\":1000}],"
        "\"data_plane\":{\"endpoint\":\"/run/avic/runtime.sock\","
        "\"expected_server_pid\":1,\"connect_timeout_ms\":1000,\"io_timeout_ms\":1000,"
        "\"worker_id\":\"11111111-1111-4111-8111-111111111111\",\"generation\":7,"
        "\"runtime_generation\":7,\"epoch\":7,\"session_id\":\"session-7\","
        "\"expected_server_uid\":%lu,\"expected_server_gid\":%lu}}",
        (unsigned long)getuid(), (unsigned long)getgid());
    return json_loads(json, 0, NULL);
#endif
}

int main(void)
{
    const char *worker_id = "11111111-1111-4111-8111-111111111111";
    avic_knx_telemetry_publisher *publisher = NULL;
    json_t *config = valid_config();
    CHECK(config != NULL);
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 7u) == 1);
    CHECK(publisher != NULL);
    json_t *sample = json_true();
    /* Unmapped group addresses and point IDs are ignored, never published. */
    CHECK(avic_knx_telemetry_publish(
        publisher, 1001u, "1.001", "ahu.supply_fan", sample, "boolean", "GOOD", 0u) == 0);
    CHECK(avic_knx_telemetry_publish(
        publisher, 1000u, "1.001", "ahu.return_fan", sample, "boolean", "GOOD", 0u) == 0);
    /* A mapped DPT with the wrong AVIC value type is rejected. */
    CHECK(avic_knx_telemetry_publish(
        publisher, 1000u, "1.001", "ahu.supply_fan", sample, "number", "GOOD", 0u) == -1);
    json_decref(sample);
    avic_knx_telemetry_publisher_destroy(publisher);
    publisher = NULL;
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 8u) == -1);
    CHECK(publisher == NULL);
    json_decref(config);

    config = valid_config();
    CHECK(config != NULL);
    json_t *bindings = json_object_get(config, "point_bindings");
    CHECK(json_array_append_new(bindings, json_pack(
        "{s:s,s:s,s:i}", "point_id", "ahu.return_fan", "dpt", "1.001",
        "group_address", 1000)) == 0);
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 7u) == -1);
    CHECK(publisher == NULL);
    json_decref(config);

    config = json_loads("{\"point_bindings\":[]}", 0, NULL);
    CHECK(config != NULL);
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 7u) == 0);
    CHECK(publisher == NULL);
    json_decref(config);

    if (failures) return 1;
    puts("KNX telemetry publisher tests passed");
    return 0;
}
