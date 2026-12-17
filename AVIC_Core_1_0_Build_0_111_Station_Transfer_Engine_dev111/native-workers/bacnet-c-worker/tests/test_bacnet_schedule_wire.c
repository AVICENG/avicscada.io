#include "bacnet_schedule_wire.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static size_t append_day_value(uint8_t *raw, size_t offset,
    uint8_t hour, const uint8_t *value, size_t value_length)
{
    raw[offset++] = 0x0eu; /* opening context tag 0: DailySchedule */
    raw[offset++] = 0xb4u; /* application TIME */
    raw[offset++] = hour;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    memcpy(raw + offset, value, value_length);
    offset += value_length;
    raw[offset++] = 0x0fu; /* closing context tag 0 */
    return offset;
}

static size_t append_day_boolean(uint8_t *raw, size_t offset, uint8_t hour, int value)
{
    const uint8_t encoded[] = { value ? 0x11u : 0x10u };
    return append_day_value(raw, offset, hour, encoded, sizeof(encoded));
}

static size_t append_day_binary_enum(uint8_t *raw, size_t offset)
{
    const uint8_t encoded[] = { 0x91u, 1u };
    return append_day_value(raw, offset, 8u, encoded, sizeof(encoded));
}

static size_t append_day_real(uint8_t *raw, size_t offset, uint8_t hour)
{
    const uint8_t encoded[] = { 0x44u, 0x3fu, 0x80u, 0u, 0u };
    return append_day_value(raw, offset, hour, encoded, sizeof(encoded));
}

static size_t append_day_unsigned(uint8_t *raw, size_t offset, uint8_t hour)
{
    const uint8_t encoded[] = { 0x21u, 42u };
    return append_day_value(raw, offset, hour, encoded, sizeof(encoded));
}

static size_t append_day_signed(uint8_t *raw, size_t offset, uint8_t hour)
{
    const uint8_t encoded[] = { 0x31u, 0xd6u }; /* signed -42 */
    return append_day_value(raw, offset, hour, encoded, sizeof(encoded));
}

static size_t append_day_string(uint8_t *raw, size_t offset)
{
    const uint8_t encoded[] = { 0x73u, 0u, 'O', 'N' };
    return append_day_value(raw, offset, 9u, encoded, sizeof(encoded));
}

static size_t append_day_null(uint8_t *raw, size_t offset)
{
    const uint8_t encoded[] = { 0x00u };
    return append_day_value(raw, offset, 12u, encoded, sizeof(encoded));
}

static size_t append_empty_day(uint8_t *raw, size_t offset)
{
    raw[offset++] = 0x0eu;
    raw[offset++] = 0x0fu;
    return offset;
}

static void test_seven_day_boolean_schedule(void)
{
    uint8_t raw[7u * 8u];
    size_t length = 0u;
    for (uint8_t day = 0u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(6u + day), 1);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "day_count")) == 7);
    assert(json_integer_value(json_object_get(decoded, "time_value_count")) == 7);
    assert(strcmp(json_string_value(json_object_get(decoded, "schedule_kind")),
        "boolean") == 0);
    json_t *days = json_object_get(decoded, "days");
    assert(json_is_array(days) && json_array_size(days) == 7);
    json_t *monday_values = json_object_get(json_array_get(days, 0), "time_values");
    assert(json_is_array(monday_values) && json_array_size(monday_values) == 1);
    json_t *entry = json_array_get(monday_values, 0);
    json_t *time = json_object_get(entry, "time");
    assert(json_integer_value(json_object_get(time, "hour")) == 6);
    assert(json_is_true(json_object_get(entry, "value")));
    json_t *typed = json_object_get(entry, "typed_value");
    assert(strcmp(json_string_value(json_object_get(typed, "value_type")),
        "boolean") == 0);
    json_decref(decoded);
}

static void test_boolean_schedule_accepts_binary_enumerated(void)
{
    uint8_t raw[7u * 9u];
    size_t length = 0u;
    for (size_t day = 0u; day < 7u; ++day)
        length = append_day_binary_enum(raw, length);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    json_t *entry = json_array_get(
        json_object_get(json_array_get(json_object_get(decoded, "days"), 0),
            "time_values"), 0);
    assert(json_is_true(json_object_get(entry, "value")));
    assert(strcmp(json_string_value(json_object_get(
        json_object_get(entry, "typed_value"), "value_type")), "enumerated") == 0);
    json_decref(decoded);
}

static void test_numeric_schedule_real_values(void)
{
    uint8_t raw[7u * 12u];
    size_t length = 0u;
    for (size_t day = 0u; day < 7u; ++day)
        length = append_day_real(raw, length, (uint8_t)(day + 1u));

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_NUMERIC);
    assert(decoded);
    json_t *entry = json_array_get(
        json_object_get(json_array_get(json_object_get(decoded, "days"), 0),
            "time_values"), 0);
    assert(json_real_value(json_object_get(entry, "value")) == 1.0);
    assert(strcmp(json_string_value(json_object_get(
        json_object_get(entry, "typed_value"), "value_type")), "real") == 0);
    json_decref(decoded);
}

static void test_enum_schedule_accepts_unsigned_and_signed_values(void)
{
    uint8_t raw[7u * 9u];
    size_t length = 0u;
    length = append_day_unsigned(raw, length, 8u);
    length = append_day_signed(raw, length, 9u);
    for (uint8_t day = 2u; day < 7u; ++day)
        length = append_day_unsigned(raw, length, (uint8_t)(day + 8u));

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_ENUM);
    assert(decoded);
    json_t *days = json_object_get(decoded, "days");
    json_t *first = json_array_get(
        json_object_get(json_array_get(days, 0), "time_values"), 0);
    json_t *second = json_array_get(
        json_object_get(json_array_get(days, 1), "time_values"), 0);
    assert(json_integer_value(json_object_get(first, "value")) == 42);
    assert(json_integer_value(json_object_get(second, "value")) == -42);
    json_decref(decoded);
}

static void test_string_schedule_values(void)
{
    uint8_t raw[7u * 11u];
    size_t length = 0u;
    for (size_t day = 0u; day < 7u; ++day)
        length = append_day_string(raw, length);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_STRING);
    assert(decoded);
    json_t *entry = json_array_get(
        json_object_get(json_array_get(json_object_get(decoded, "days"), 0),
            "time_values"), 0);
    assert(strcmp(json_string_value(json_object_get(entry, "value")), "ON") == 0);
    assert(strcmp(json_string_value(json_object_get(
        json_object_get(entry, "typed_value"), "value_type")),
        "character_string") == 0);
    json_decref(decoded);
}

static void test_null_and_empty_daily_schedules(void)
{
    uint8_t raw[7u * 8u];
    size_t length = 0u;
    length = append_day_null(raw, length);
    for (size_t day = 1u; day < 7u; ++day)
        length = append_empty_day(raw, length);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_NUMERIC);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "time_value_count")) == 1);
    json_t *days = json_object_get(decoded, "days");
    json_t *first = json_array_get(
        json_object_get(json_array_get(days, 0), "time_values"), 0);
    assert(json_is_null(json_object_get(first, "value")));
    assert(json_array_size(json_object_get(
        json_array_get(days, 1), "time_values")) == 0);
    json_decref(decoded);
}

static void test_rejects_malformed_and_incompatible_values(void)
{
    uint8_t raw[128];
    size_t length = 0u;
    for (uint8_t day = 0u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    assert(avic_bacnet_decode_weekly_schedule(
        raw, length - 1u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);

    /* A Boolean schedule cannot contain a REAL TimeValue. */
    length = append_day_real(raw, 0u, 7u);
    for (uint8_t day = 1u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    assert(avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);

    /* Partial special times are invalid; Niagara accepts all-or-none. */
    length = 0u;
    raw[length++] = 0x0eu;
    raw[length++] = 0xb4u;
    raw[length++] = 255u;
    raw[length++] = 0u;
    raw[length++] = 0u;
    raw[length++] = 0u;
    raw[length++] = 0x10u;
    raw[length++] = 0x0fu;
    for (uint8_t day = 1u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(day + 7u), 1);
    assert(avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);

    length = 0u;
    for (uint8_t day = 0u; day < 6u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    assert(avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
}


static size_t append_exception_calendar_date(uint8_t *raw, size_t offset,
    uint8_t priority, uint8_t hour)
{
    raw[offset++] = 0x0eu; /* period: opening context tag 0 */
    raw[offset++] = 0x0cu; /* CalendarEntry date choice [0] */
    raw[offset++] = 126u; /* 2026 */
    raw[offset++] = 12u;
    raw[offset++] = 17u;
    raw[offset++] = 4u;
    raw[offset++] = 0x0fu; /* close period */
    raw[offset++] = 0x2eu; /* list-of-time-values [2] */
    raw[offset++] = 0xb4u;
    raw[offset++] = hour;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0x11u;
    raw[offset++] = 0x2fu;
    raw[offset++] = 0x39u; /* event-priority [3] */
    raw[offset++] = priority;
    return offset;
}

static size_t append_exception_calendar_reference(uint8_t *raw, size_t offset,
    uint8_t priority)
{
    raw[offset++] = 0x1cu; /* calendar-reference [1], four octets */
    raw[offset++] = 0x01u; /* Calendar object type (6) + instance 42 */
    raw[offset++] = 0x80u;
    raw[offset++] = 0u;
    raw[offset++] = 42u;
    raw[offset++] = 0x2eu;
    raw[offset++] = 0xb4u;
    raw[offset++] = 12u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0x10u;
    raw[offset++] = 0x2fu;
    raw[offset++] = 0x39u;
    raw[offset++] = priority;
    return offset;
}

static void test_exception_schedule_calendar_period_and_priority(void)
{
    uint8_t raw[64];
    size_t length = 0u;
    length = append_exception_calendar_date(raw, length, 8u, 8u);
    length = append_exception_calendar_reference(raw, length, 2u);

    json_t *decoded = avic_bacnet_decode_exception_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "event_count")) == 2);
    json_t *events = json_object_get(decoded, "events");
    assert(json_array_size(events) == 2);

    json_t *first = json_array_get(events, 0);
    assert(strcmp(json_string_value(json_object_get(first, "period_kind")),
        "calendar_entry") == 0);
    assert(json_integer_value(json_object_get(first, "priority")) == 8);
    json_t *date = json_object_get(json_object_get(first, "period"), "date");
    assert(json_integer_value(json_object_get(date, "year")) == 126);
    assert(json_integer_value(json_object_get(date, "month")) == 12);
    assert(json_integer_value(json_object_get(date, "day")) == 17);

    json_t *second = json_array_get(events, 1);
    assert(strcmp(json_string_value(json_object_get(second, "period_kind")),
        "calendar_reference") == 0);
    assert(json_integer_value(json_object_get(second, "priority")) == 2);
    json_t *reference = json_object_get(second, "period");
    assert(json_integer_value(json_object_get(reference, "object_type")) == 6);
    assert(json_integer_value(json_object_get(reference, "instance")) == 42);
    json_decref(decoded);
}

static void test_exception_schedule_rejects_invalid_priority(void)
{
    uint8_t raw[32];
    size_t length = append_exception_calendar_date(raw, 0u, 0u, 8u);
    assert(avic_bacnet_decode_exception_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
    length = append_exception_calendar_date(raw, 0u, 17u, 8u);
    assert(avic_bacnet_decode_exception_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
}

static void test_calendar_date_list_choices(void)
{
    const uint8_t raw[] = {
        0x0cu, 126u, 12u, 17u, 4u, /* Date */
        0x1eu,                    /* DateRange opening */
        0x0cu, 126u, 1u, 1u, 2u, /* start date */
        0x1cu, 126u, 12u, 31u, 4u, /* end date */
        0x1fu,                    /* DateRange closing */
        0x2cu, 3u, 5u, 255u       /* WeekNDay */
    };
    json_t *decoded = avic_bacnet_decode_calendar_date_list(raw, sizeof(raw));
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "entry_count")) == 3);
    json_t *entries = json_object_get(decoded, "entries");
    assert(strcmp(json_string_value(json_object_get(
        json_array_get(entries, 0), "kind")), "date") == 0);
    assert(strcmp(json_string_value(json_object_get(
        json_array_get(entries, 1), "kind")), "date_range") == 0);
    assert(strcmp(json_string_value(json_object_get(
        json_array_get(entries, 2), "kind")), "week_n_day") == 0);
    json_decref(decoded);
}

static void test_empty_exception_and_calendar_lists(void)
{
    json_t *exceptions = avic_bacnet_decode_exception_schedule(
        NULL, 0u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    json_t *calendar = avic_bacnet_decode_calendar_date_list(NULL, 0u);
    assert(exceptions && calendar);
    assert(json_array_size(json_object_get(exceptions, "events")) == 0);
    assert(json_array_size(json_object_get(calendar, "entries")) == 0);
    json_decref(exceptions);
    json_decref(calendar);
}


static void test_accepts_fully_unspecified_time(void)
{
    uint8_t raw[7u * 8u];
    size_t length = 0u;
    raw[length++] = 0x0eu;
    raw[length++] = 0xb4u;
    raw[length++] = 255u;
    raw[length++] = 255u;
    raw[length++] = 255u;
    raw[length++] = 255u;
    raw[length++] = 0x11u;
    raw[length++] = 0x0fu;
    for (uint8_t day = 1u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(day + 6u), 1);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    json_t *entry = json_array_get(
        json_object_get(json_array_get(json_object_get(decoded, "days"), 0),
            "time_values"), 0);
    json_t *time = json_object_get(entry, "time");
    assert(json_is_true(json_object_get(time, "unspecified")));
    assert(json_integer_value(json_object_get(time, "hour")) == 255);
    json_decref(decoded);
}

int main(void)
{
    test_seven_day_boolean_schedule();
    test_boolean_schedule_accepts_binary_enumerated();
    test_numeric_schedule_real_values();
    test_enum_schedule_accepts_unsigned_and_signed_values();
    test_string_schedule_values();
    test_null_and_empty_daily_schedules();
    test_accepts_fully_unspecified_time();
    test_rejects_malformed_and_incompatible_values();
    test_exception_schedule_calendar_period_and_priority();
    test_exception_schedule_rejects_invalid_priority();
    test_calendar_date_list_choices();
    test_empty_exception_and_calendar_lists();
    puts("BACnet Weekly_Schedule wire decoder tests passed");
    return 0;
}
