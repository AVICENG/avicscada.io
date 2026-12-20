#ifndef AVIC_BACNET_SCHEDULE_PLAN_H
#define AVIC_BACNET_SCHEDULE_PLAN_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_BACNET_SCHEDULE_DAY_MS UINT32_C(86400000)
#define AVIC_BACNET_SCHEDULE_MAX_INTERVALS 512u

typedef enum {
    AVIC_SCHEDULE_VALUE_NONE = 0,
    AVIC_SCHEDULE_VALUE_BOOLEAN = 1,
    AVIC_SCHEDULE_VALUE_NUMERIC = 2,
    AVIC_SCHEDULE_VALUE_ENUM = 3,
    AVIC_SCHEDULE_VALUE_STRING = 4
} avic_schedule_value_kind_t;

typedef struct {
    avic_schedule_value_kind_t kind;
    union {
        int boolean_value;
        double numeric_value;
        int32_t enum_value;
        const char *string_value;
    } value;
} avic_schedule_value_t;

typedef struct {
    uint32_t start_ms;
    uint32_t finish_ms;
    avic_schedule_value_t value;
} avic_schedule_interval_t;

typedef struct {
    uint32_t time_ms;
    int has_value;
    avic_schedule_value_t value;
} avic_schedule_transition_t;

typedef enum {
    AVIC_SCHEDULE_PLAN_OK = 0,
    AVIC_SCHEDULE_PLAN_INVALID_ARGUMENT = 1,
    AVIC_SCHEDULE_PLAN_INVALID_TIME = 2,
    AVIC_SCHEDULE_PLAN_INVALID_INTERVAL = 3,
    AVIC_SCHEDULE_PLAN_OVERLAPPING_INTERVALS = 4,
    AVIC_SCHEDULE_PLAN_OUTPUT_TOO_SMALL = 5,
    AVIC_SCHEDULE_PLAN_OUT_OF_MEMORY = 6
} avic_schedule_plan_result_t;

/* Mirrors Niagara ScheduleSupport0/4.makeDay() transition normalization.
 * Values are borrowed; string_value storage must outlive the returned plan.
 * Equal-time transitions keep the first inserted value, as in Niagara's
 * TreeSet comparator which compares TimeValue by time only. */
avic_schedule_plan_result_t avic_bacnet_schedule_normalize_day(
    const avic_schedule_interval_t *intervals,
    size_t interval_count,
    const avic_schedule_value_t *default_value,
    avic_schedule_transition_t *output,
    size_t output_capacity,
    size_t *output_count);

#endif
