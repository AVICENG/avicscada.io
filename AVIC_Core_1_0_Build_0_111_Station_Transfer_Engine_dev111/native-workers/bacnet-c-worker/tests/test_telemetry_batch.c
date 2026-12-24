#include "telemetry_batch.h"

/* Keep assertions active in Release builds; test expressions validate data. */
#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <string.h>

static void test_status_flags_determine_source_quality(void)
{
    json_t *typed = json_pack("{s:s,s:f,s:s}",
        "value_type", "real", "value", 21.5, "raw_hex", "41ac0000");
    assert(typed != NULL);
    json_t *batch = avic_bacnet_build_telemetry_batch(
        "ahu.supply_temp", typed, 7, UINT64_C(1700000000000000000), 1);
    assert(batch != NULL);
    assert(json_integer_value(json_object_get(batch, "schema_version")) == 1);
    json_t *items = json_object_get(batch, "items");
    assert(json_is_array(items) && json_array_size(items) == 1);
    json_t *item = json_array_get(items, 0);
    assert(strcmp(json_string_value(json_object_get(item, "point_id")),
        "ahu.supply_temp") == 0);
    assert(strcmp(json_string_value(json_object_get(item, "quality")), "GOOD") == 0);
    assert(json_integer_value(json_object_get(item, "sequence")) == 7);
    assert(json_integer_value(json_object_get(item, "status_flags")) == 1);
    assert(json_integer_value(json_object_get(item, "source_timestamp_ns"))
        == INT64_C(1700000000000000000));
    assert(json_number_value(json_object_get(item, "value")) == 21.5);
    json_decref(batch);
    json_decref(typed);
}

static void test_invalid_or_missing_inputs_fail_closed(void)
{
    json_t *typed = json_pack("{s:s,s:i}", "value_type", "unsigned", "value", 42);
    assert(typed != NULL);
    assert(avic_bacnet_build_telemetry_batch("", typed, 1, 1, 0) == NULL);
    assert(avic_bacnet_build_telemetry_batch("p", typed, 0, 1, 0) == NULL);
    assert(avic_bacnet_build_telemetry_batch("p", typed, 1, 1, 16) == NULL);
    json_t *without_source_time = avic_bacnet_build_telemetry_batch("p", typed, 1, 0, 0);
    assert(without_source_time != NULL);
    json_t *items = json_object_get(without_source_time, "items");
    json_t *item = json_array_get(items, 0);
    assert(json_is_null(json_object_get(item, "source_timestamp_ns")));
    assert(strcmp(json_string_value(json_object_get(item, "quality")), "GOOD") == 0);
    json_decref(without_source_time);
    assert(avic_bacnet_build_telemetry_batch("p", json_null(), 1, 1, 0) == NULL);
    json_decref(typed);
}

static void expect_quality(uint32_t flags, const char *expected)
{
    json_t *typed = json_pack("{s:s,s:i}", "value_type", "unsigned", "value", 42);
    assert(typed != NULL);
    json_t *batch = avic_bacnet_build_telemetry_batch("p", typed, 1, 0, flags);
    assert(batch != NULL);
    json_t *item = json_array_get(json_object_get(batch, "items"), 0);
    assert(strcmp(json_string_value(json_object_get(item, "quality")), expected) == 0);
    assert(json_integer_value(json_object_get(item, "status_flags")) == flags);
    json_decref(batch);
    json_decref(typed);
}

static void test_bacnet_status_flag_quality_policy(void)
{
    /* In_Alarm is independent of quality; overridden values are uncertain. */
    expect_quality(0u, "GOOD");
    expect_quality(1u, "GOOD");
    expect_quality(4u, "UNCERTAIN");
    expect_quality(5u, "UNCERTAIN");
    expect_quality(6u, "BAD");
    expect_quality(7u, "BAD");
    /* Fault is BAD; Out_Of_Service and Overridden are UNCERTAIN. */
    expect_quality(2u, "BAD");
    expect_quality(3u, "BAD");
    expect_quality(8u, "UNCERTAIN");
    expect_quality(9u, "UNCERTAIN");
    expect_quality(10u, "BAD");
    expect_quality(11u, "BAD");
    expect_quality(12u, "UNCERTAIN");
    expect_quality(13u, "UNCERTAIN");
    expect_quality(14u, "BAD");
    expect_quality(15u, "BAD");
}

int main(void)
{
    test_status_flags_determine_source_quality();
    test_invalid_or_missing_inputs_fail_closed();
    test_bacnet_status_flag_quality_policy();
    return 0;
}
