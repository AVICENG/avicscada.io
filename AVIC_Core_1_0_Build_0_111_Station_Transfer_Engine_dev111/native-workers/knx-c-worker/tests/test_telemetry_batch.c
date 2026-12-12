#include "telemetry_batch.h"

#include <stdio.h>
#include <string.h>

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

int main(void)
{
    json_t *typed = json_pack("{s:b,s:s}", "value", 1, "value_type", "boolean");
    json_t *batch = avic_knx_build_telemetry_batch(
        "ahu.supply_fan", typed, "GOOD", 1u, 0u, 0u);
    CHECK(batch != NULL);
    CHECK(json_integer_value(json_object_get(batch, "schema_version")) == 1);
    json_t *items = json_object_get(batch, "items");
    CHECK(json_is_array(items));
    CHECK(json_array_size(items) == 1u);
    json_t *item = json_array_get(items, 0);
    CHECK(strcmp(json_string_value(json_object_get(item, "point_id")),
                 "ahu.supply_fan") == 0);
    CHECK(json_is_true(json_object_get(item, "value")));
    CHECK(strcmp(json_string_value(json_object_get(item, "quality")), "GOOD") == 0);
    CHECK(json_is_null(json_object_get(item, "source_timestamp_ns")));
    json_decref(batch);

    json_t *bad = json_pack("{s:n,s:s}", "value", "value_type", "null");
    batch = avic_knx_build_telemetry_batch(
        "ahu.supply_fan", bad, "BAD", 2u, 0u, 0u);
    CHECK(batch != NULL);
    items = json_object_get(batch, "items");
    item = json_array_get(items, 0);
    CHECK(json_is_null(json_object_get(item, "value")));
    CHECK(strcmp(json_string_value(json_object_get(item, "quality")), "BAD") == 0);
    json_decref(batch);
    json_decref(bad);

    batch = avic_knx_build_telemetry_batch("bad\npoint", typed, "GOOD", 1u, 0u, 0u);
    CHECK(batch == NULL);
    batch = avic_knx_build_telemetry_batch("ahu.supply_fan", typed, "GOOD", 0u, 0u, 0u);
    CHECK(batch == NULL);
    json_decref(typed);

    if (failures) return 1;
    puts("KNX telemetry batch tests passed");
    return 0;
}
