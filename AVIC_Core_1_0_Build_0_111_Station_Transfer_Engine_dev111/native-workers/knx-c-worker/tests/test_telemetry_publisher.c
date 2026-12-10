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
    avic_knx_telemetry_publisher_destroy(publisher);
    publisher = NULL;
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 8u) == -1);
    CHECK(publisher == NULL);
    json_decref(config);

    config = json_loads(
        "{\"point_bindings\":[{\"point_id\":\"p1\",\"dpt\":\"1.001\",\"group_address\":1},"
        "{\"point_id\":\"p2\",\"dpt\":\"1.001\",\"group_address\":1}]}",
        0, NULL);
    CHECK(config != NULL);
    CHECK(avic_knx_telemetry_publisher_configure(&publisher, config, worker_id, 7u) == -1);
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
