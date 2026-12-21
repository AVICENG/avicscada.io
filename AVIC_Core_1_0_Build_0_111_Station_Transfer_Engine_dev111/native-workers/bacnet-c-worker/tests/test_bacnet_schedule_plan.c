#include "bacnet_schedule_plan.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <math.h>
#include <stdio.h>

static avic_schedule_value_t boolean_value(int value)
{
    avic_schedule_value_t result = {0};
    result.kind = AVIC_SCHEDULE_VALUE_BOOLEAN;
    result.value.boolean_value = value;
    return result;
}

static void test_gaps_and_day_boundaries(void)
{
    const avic_schedule_value_t default_value = boolean_value(0);
    const avic_schedule_interval_t intervals[] = {
        { 8u * 3600000u, 10u * 3600000u, { .kind = AVIC_SCHEDULE_VALUE_BOOLEAN, .value.boolean_value = 1 } },
        { 13u * 3600000u, 17u * 3600000u, { .kind = AVIC_SCHEDULE_VALUE_BOOLEAN, .value.boolean_value = 1 } }
    };
    avic_schedule_transition_t output[8];
    size_t count = 0u;
    assert(avic_bacnet_schedule_normalize_day(intervals, 2u,
        &default_value, output, 8u, &count) == AVIC_SCHEDULE_PLAN_OK);
    assert(count == 5u);
    assert(output[0].time_ms == 0u && output[0].value.value.boolean_value == 0);
    assert(output[1].time_ms == 8u * 3600000u && output[1].value.value.boolean_value == 1);
    assert(output[2].time_ms == 10u * 3600000u && output[2].value.value.boolean_value == 0);
    assert(output[3].time_ms == 13u * 3600000u && output[3].value.value.boolean_value == 1);
    assert(output[4].time_ms == 17u * 3600000u && output[4].value.value.boolean_value == 0);
}

static void test_sort_adjacency_and_empty_day(void)
{
    const avic_schedule_interval_t intervals[] = {
        { 12u * 3600000u, 14u * 3600000u, { .kind = AVIC_SCHEDULE_VALUE_ENUM, .value.enum_value = 2 } },
        { 8u * 3600000u, 12u * 3600000u, { .kind = AVIC_SCHEDULE_VALUE_ENUM, .value.enum_value = 1 } }
    };
    avic_schedule_transition_t output[8];
    size_t count = 0u;
    assert(avic_bacnet_schedule_normalize_day(intervals, 2u,
        NULL, output, 8u, &count) == AVIC_SCHEDULE_PLAN_OK);
    assert(count == 4u);
    assert(output[0].time_ms == 0u && !output[0].has_value);
    assert(output[1].time_ms == 8u * 3600000u);
    assert(output[2].time_ms == 12u * 3600000u);
    assert(output[2].value.value.enum_value == 2);
    assert(output[3].time_ms == 14u * 3600000u && !output[3].has_value);

    assert(avic_bacnet_schedule_normalize_day(NULL, 0u,
        NULL, output, 8u, &count) == AVIC_SCHEDULE_PLAN_OK);
    assert(count == 1u && output[0].time_ms == 0u && !output[0].has_value);
}

static void test_invalid_intervals_and_capacity(void)
{
    avic_schedule_transition_t output[8];
    size_t count = 0u;
    const avic_schedule_interval_t reversed[] = {
        { 10u, 10u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC, .value.numeric_value = 1.0 } }
    };
    assert(avic_bacnet_schedule_normalize_day(reversed, 1u,
        NULL, output, 8u, &count) == AVIC_SCHEDULE_PLAN_INVALID_INTERVAL);

    const avic_schedule_interval_t overlap[] = {
        { 10u, 30u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC, .value.numeric_value = 1.0 } },
        { 20u, 40u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC, .value.numeric_value = 2.0 } }
    };
    assert(avic_bacnet_schedule_normalize_day(overlap, 2u,
        NULL, output, 8u, &count) == AVIC_SCHEDULE_PLAN_OVERLAPPING_INTERVALS);
    const avic_schedule_interval_t valid[] = {
        { 10u, 30u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC, .value.numeric_value = 1.0 } }
    };
    assert(avic_bacnet_schedule_normalize_day(valid, 1u,
        NULL, output, 0u, &count) == AVIC_SCHEDULE_PLAN_OUTPUT_TOO_SMALL);
}

static void test_rejects_invalid_typed_values(void)
{
    avic_schedule_transition_t output[4];
    size_t count = 0u;
    const avic_schedule_interval_t invalid_boolean[] = {
        { 10u, 20u, { .kind = AVIC_SCHEDULE_VALUE_BOOLEAN,
            .value.boolean_value = 2 } }
    };
    assert(avic_bacnet_schedule_normalize_day(invalid_boolean, 1u,
        NULL, output, 4u, &count) == AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT);

    const avic_schedule_interval_t non_finite_numeric[] = {
        { 10u, 20u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC,
            .value.numeric_value = NAN } }
    };
    assert(avic_bacnet_schedule_normalize_day(non_finite_numeric, 1u,
        NULL, output, 4u, &count) == AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT);

    const avic_schedule_interval_t infinite_numeric[] = {
        { 10u, 20u, { .kind = AVIC_SCHEDULE_VALUE_NUMERIC,
            .value.numeric_value = INFINITY } }
    };
    assert(avic_bacnet_schedule_normalize_day(infinite_numeric, 1u,
        NULL, output, 4u, &count) == AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT);
}

int main(void)
{
    test_gaps_and_day_boundaries();
    test_sort_adjacency_and_empty_day();
    test_invalid_intervals_and_capacity();
    test_rejects_invalid_typed_values();
    puts("BACnet Niagara Schedule plan tests passed");
    return 0;
}
