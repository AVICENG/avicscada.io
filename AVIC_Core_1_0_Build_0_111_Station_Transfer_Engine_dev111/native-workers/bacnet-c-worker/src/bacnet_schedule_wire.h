#ifndef AVIC_BACNET_SCHEDULE_WIRE_H
#define AVIC_BACNET_SCHEDULE_WIRE_H

#include <jansson.h>
#include <stddef.h>
#include <stdint.h>

typedef enum {
    AVIC_BACNET_SCHEDULE_KIND_BOOLEAN = 1,
    AVIC_BACNET_SCHEDULE_KIND_NUMERIC = 2,
    AVIC_BACNET_SCHEDULE_KIND_ENUM = 3,
    AVIC_BACNET_SCHEDULE_KIND_STRING = 4
} avic_bacnet_schedule_kind_t;

/* Decode one indexed DailySchedule value (BACnet array index 1..7). */
json_t *avic_bacnet_decode_daily_schedule(
    const uint8_t *raw,
    size_t raw_length,
    uint8_t day_index,
    avic_bacnet_schedule_kind_t schedule_kind);

/* Decode Weekly_Schedule: exactly seven ordered DailySchedule values. */
json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw,
    size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind);

/* Decode Niagara's Effective_Period: two ordered application Date values. */
json_t *avic_bacnet_decode_effective_period(
    const uint8_t *raw,
    size_t raw_length);

/* Decode Exception_Schedule: ordered SpecialEvent records, including
 * CalendarEntry periods and external Calendar object references. */
json_t *avic_bacnet_decode_exception_schedule(
    const uint8_t *raw,
    size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind);

/* Decode a Calendar object's Date_List into its ordered CalendarEntry list. */
json_t *avic_bacnet_decode_calendar_date_list(
    const uint8_t *raw,
    size_t raw_length);

#endif
