#include "bacnet_schedule_plan.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

static void stable_sort_intervals(
    avic_schedule_interval_t *items,
    size_t count)
{
    for (size_t i = 1u; i < count; ++i) {
        avic_schedule_interval_t value = items[i];
        size_t j = i;
        while (j > 0u && items[j - 1u].start_ms > value.start_ms) {
            items[j] = items[j - 1u];
            --j;
        }
        items[j] = value;
    }
}

static avic_schedule_plan_result_t append_transition(
    avic_schedule_transition_t *output,
    size_t capacity,
    size_t *count,
    uint32_t time_ms,
    const avic_schedule_value_t *value)
{
    if (*count > 0u && output[*count - 1u].time_ms == time_ms) {
        return AVIC_SCHEDULE_PLAN_OK;
    }
    if (*count >= capacity) return AVIC_SCHEDULE_PLAN_OUTPUT_TOO_SMALL;
    output[*count].time_ms = time_ms;
    output[*count].has_value = value != NULL;
    if (value) output[*count].value = *value;
    else memset(&output[*count].value, 0, sizeof(output[*count].value));
    ++*count;
    return AVIC_SCHEDULE_PLAN_OK;
}

avic_schedule_plan_result_t avic_bacnet_schedule_normalize_day(
    const avic_schedule_interval_t *intervals,
    size_t interval_count,
    const avic_schedule_value_t *default_value,
    avic_schedule_transition_t *output,
    size_t output_capacity,
    size_t *output_count)
{
    if (!output_count || !output || (interval_count > 0u && !intervals) ||
        interval_count > AVIC_BACNET_SCHEDULE_MAX_INTERVALS) {
        return AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT;
    }
    *output_count = 0u;

    avic_schedule_interval_t *ordered = NULL;
    if (interval_count > 0u) {
        ordered = (avic_schedule_interval_t *)malloc(
            interval_count * sizeof(*ordered));
        if (!ordered) return AVIC_SCHEDULE_PLAN_OUT_OF_MEMORY;
        memcpy(ordered, intervals, interval_count * sizeof(*ordered));
    }

    for (size_t i = 0u; i < interval_count; ++i) {
        if (ordered[i].start_ms > AVIC_BACNET_SCHEDULE_DAY_MS ||
            ordered[i].finish_ms > AVIC_BACNET_SCHEDULE_DAY_MS) {
            free(ordered);
            return AVIC_SCHEDULE_PLAN_INVALID_TIME;
        }
        if (ordered[i].start_ms >= ordered[i].finish_ms) {
            free(ordered);
            return AVIC_SCHEDULE_PLAN_INVALID_INTERVAL;
        }
        if (ordered[i].value.kind < AVIC_SCHEDULE_VALUE_BOOLEAN ||
            ordered[i].value.kind > AVIC_SCHEDULE_VALUE_STRING ||
            (ordered[i].value.kind == AVIC_SCHEDULE_VALUE_BOOLEAN &&
             ordered[i].value.value.boolean_value != 0 &&
             ordered[i].value.value.boolean_value != 1) ||
            (ordered[i].value.kind == AVIC_SCHEDULE_VALUE_NUMERIC &&
             !isfinite(ordered[i].value.value.numeric_value)) ||
            (ordered[i].value.kind == AVIC_SCHEDULE_VALUE_STRING &&
             !ordered[i].value.value.string_value)) {
            free(ordered);
            return AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT;
        }
    }

    stable_sort_intervals(ordered, interval_count);
    for (size_t i = 1u; i < interval_count; ++i) {
        if (ordered[i - 1u].finish_ms > ordered[i].start_ms) {
            free(ordered);
            return AVIC_SCHEDULE_PLAN_OVERLAPPING_INTERVALS;
        }
    }

    avic_schedule_plan_result_t result;
    if (interval_count == 0u || ordered[0].start_ms > 0u) {
        result = append_transition(output, output_capacity, output_count,
            0u, default_value);
        if (result != AVIC_SCHEDULE_PLAN_OK) {
            free(ordered);
            return result;
        }
    }

    for (size_t i = 0u; i < interval_count; ++i) {
        if (i > 0u && ordered[i - 1u].finish_ms != ordered[i].start_ms) {
            result = append_transition(output, output_capacity, output_count,
                ordered[i - 1u].finish_ms, default_value);
            if (result != AVIC_SCHEDULE_PLAN_OK) {
                free(ordered);
                return result;
            }
        }
        result = append_transition(output, output_capacity, output_count,
            ordered[i].start_ms, &ordered[i].value);
        if (result != AVIC_SCHEDULE_PLAN_OK) {
            free(ordered);
            return result;
        }
    }

    if (interval_count > 0u && ordered[interval_count - 1u].finish_ms > 0u) {
        result = append_transition(output, output_capacity, output_count,
            ordered[interval_count - 1u].finish_ms, default_value);
        if (result != AVIC_SCHEDULE_PLAN_OK) {
            free(ordered);
            return result;
        }
    }

    free(ordered);
    return AVIC_SCHEDULE_PLAN_OK;
}
