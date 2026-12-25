#include "bacnet_schedule_wire.h"
#include "bacnet/calendar_entry.h"
#include "bacnet/bacdcode.h"
#include "bacnet/special_event.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static size_t append_time_value(uint8_t *raw, size_t offset,
    uint8_t hour, uint8_t minute, const uint8_t *value, size_t value_length)
{
    raw[offset++] = 0xb4u; /* application TIME */
    raw[offset++] = hour;
    raw[offset++] = minute;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    memcpy(raw + offset, value, value_length);
    return offset + value_length;
}

static size_t append_day_value(uint8_t *raw, size_t offset,
    uint8_t hour, const uint8_t *value, size_t value_length)
{
    raw[offset++] = 0x0eu; /* opening context tag 0: DailySchedule */
    offset = append_time_value(raw, offset, hour, 0u, value, value_length);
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

static void test_daily_schedule_enforces_station_entry_limit(void)
{
    uint8_t raw[1u + 49u * 6u + 1u];
    size_t length = 0u;
    const uint8_t encoded_true[] = { 0x11u };
    const uint8_t encoded_false[] = { 0x10u };
    raw[length++] = 0x0eu; /* one DailySchedule containing 48 TimeValues */
    for (size_t i = 0u; i < 48u; ++i) {
        length = append_time_value(raw, length, (uint8_t)(i / 2u),
            (uint8_t)((i % 2u) * 30u), encoded_true, sizeof(encoded_true));
    }
    raw[length++] = 0x0fu;

    json_t *decoded = avic_bacnet_decode_daily_schedule(
        raw, length, 1u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "time_value_count")) == 48);
    json_decref(decoded);

    /* Insert a 49th value before the single closing tag. */
    --length;
    length = append_time_value(raw, length, 23u, 30u,
        encoded_false, sizeof(encoded_false));
    raw[length++] = 0x0fu;
    assert(avic_bacnet_decode_daily_schedule(
        raw, length, 1u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
}

static void test_weekly_schedule_requires_complete_wire_payload(void)
{
    assert(avic_bacnet_decode_weekly_schedule(
        NULL, 0u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);

    const uint8_t unused = 0u;
    assert(avic_bacnet_decode_weekly_schedule(
        &unused, 0u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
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
    json_t *monday = json_array_get(days, 0);
    json_t *sunday = json_array_get(days, 6);
    assert(json_integer_value(json_object_get(monday, "day_index")) == 1);
    assert(json_integer_value(json_object_get(sunday, "day_index")) == 7);
    json_t *monday_values = json_object_get(monday, "time_values");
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


static void test_single_indexed_daily_schedule_decoder(void)
{
    uint8_t raw[8];
    size_t length = append_day_boolean(raw, 0u, 14u, 0);
    json_t *decoded = avic_bacnet_decode_daily_schedule(
        raw, length, 7u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "day_index")) == 7);
    assert(json_integer_value(json_object_get(decoded, "time_value_count")) == 1);
    json_t *entry = json_array_get(json_object_get(decoded, "time_values"), 0);
    assert(json_is_false(json_object_get(entry, "value")));
    json_decref(decoded);
    assert(avic_bacnet_decode_daily_schedule(
        raw, length, 0u, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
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
    BACNET_SPECIAL_EVENT event = { 0 };
    event.periodTag = BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY;
    event.period.calendarEntry.tag = BACNET_CALENDAR_DATE;
    event.period.calendarEntry.type.Date.year = 2026u;
    event.period.calendarEntry.type.Date.month = 12u;
    event.period.calendarEntry.type.Date.day = 17u;
    event.period.calendarEntry.type.Date.wday = 4u;
    event.timeValues.TV_Count = 1u;
    event.timeValues.Time_Values[0].Time.hour = hour;
    event.timeValues.Time_Values[0].Time.min = 0u;
    event.timeValues.Time_Values[0].Time.sec = 0u;
    event.timeValues.Time_Values[0].Time.hundredths = 0u;
    event.timeValues.Time_Values[0].Value.tag = BACNET_APPLICATION_TAG_BOOLEAN;
    event.timeValues.Time_Values[0].Value.type.Boolean = true;
    event.priority = priority;
    int encoded = bacnet_special_event_encode(raw + offset, &event);
    assert(encoded > 0);
    return offset + (size_t)encoded;
}

static size_t append_exception_calendar_reference(uint8_t *raw, size_t offset,
    uint8_t priority)
{
    BACNET_SPECIAL_EVENT event = { 0 };
    event.periodTag = BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE;
    event.period.calendarReference.type = OBJECT_CALENDAR;
    event.period.calendarReference.instance = 42u;
    event.timeValues.TV_Count = 1u;
    event.timeValues.Time_Values[0].Time.hour = 12u;
    event.timeValues.Time_Values[0].Time.min = 0u;
    event.timeValues.Time_Values[0].Time.sec = 0u;
    event.timeValues.Time_Values[0].Time.hundredths = 0u;
    event.timeValues.Time_Values[0].Value.tag = BACNET_APPLICATION_TAG_BOOLEAN;
    event.timeValues.Time_Values[0].Value.type.Boolean = false;
    event.priority = priority;
    int encoded = bacnet_special_event_encode(raw + offset, &event);
    assert(encoded > 0);
    return offset + (size_t)encoded;
}

static void test_exception_schedule_enforces_station_event_limit(void)
{
    uint8_t raw[65536];
    size_t length = 0u;
    for (size_t i = 0u; i < 256u; ++i)
        length = append_exception_calendar_date(raw, length, 1u, 8u);

    json_t *decoded = avic_bacnet_decode_exception_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "event_count")) == 256);
    json_decref(decoded);

    length = append_exception_calendar_date(raw, length, 1u, 9u);
    assert(avic_bacnet_decode_exception_schedule(
        raw, length, AVIC_BACNET_SCHEDULE_KIND_BOOLEAN) == NULL);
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
    assert(json_integer_value(json_object_get(date, "year")) == 2026);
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
    uint8_t raw[64];
    size_t length = 0u;
    BACNET_CALENDAR_ENTRY entry = { 0 };

    entry.tag = BACNET_CALENDAR_DATE;
    entry.type.Date.year = 2026u;
    entry.type.Date.month = 12u;
    entry.type.Date.day = 17u;
    entry.type.Date.wday = 4u;
    int encoded = bacnet_calendar_entry_encode(raw + length, &entry);
    assert(encoded > 0);
    length += (size_t)encoded;

    memset(&entry, 0, sizeof(entry));
    entry.tag = BACNET_CALENDAR_DATE_RANGE;
    entry.type.DateRange.startdate.year = 2026u;
    entry.type.DateRange.startdate.month = 1u;
    entry.type.DateRange.startdate.day = 1u;
    entry.type.DateRange.startdate.wday = 4u;
    entry.type.DateRange.enddate.year = 2026u;
    entry.type.DateRange.enddate.month = 12u;
    entry.type.DateRange.enddate.day = 31u;
    entry.type.DateRange.enddate.wday = 4u;
    encoded = bacnet_calendar_entry_encode(raw + length, &entry);
    assert(encoded > 0);
    length += (size_t)encoded;

    memset(&entry, 0, sizeof(entry));
    entry.tag = BACNET_CALENDAR_WEEK_N_DAY;
    entry.type.WeekNDay.month = 13u;
    entry.type.WeekNDay.weekofmonth = 5u;
    entry.type.WeekNDay.dayofweek = 255u;
    encoded = bacnet_calendar_entry_encode(raw + length, &entry);
    assert(encoded > 0);
    length += (size_t)encoded;

    json_t *decoded = avic_bacnet_decode_calendar_date_list(raw, length);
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


static void test_effective_period_application_date_range(void)
{
    uint8_t raw[16];
    BACNET_DATE start = { 2026u, 1u, 1u, 4u };
    BACNET_DATE end = { 2026u, 12u, 31u, 4u };
    int start_length = bacnet_date_application_encode(raw, sizeof(raw), &start);
    assert(start_length > 0);
    int end_length = bacnet_date_application_encode(
        raw + start_length, sizeof(raw) - (size_t)start_length, &end);
    assert(end_length > 0);

    json_t *decoded = avic_bacnet_decode_effective_period(
        raw, (size_t)(start_length + end_length));
    assert(decoded);
    json_t *start_json = json_object_get(decoded, "start");
    json_t *end_json = json_object_get(decoded, "end");
    assert(json_integer_value(json_object_get(start_json, "month")) == 1);
    assert(json_integer_value(json_object_get(end_json, "month")) == 12);
    assert(json_integer_value(json_object_get(end_json, "day")) == 31);
    json_decref(decoded);
    assert(avic_bacnet_decode_effective_period(
        raw, (size_t)start_length) == NULL);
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
    test_daily_schedule_enforces_station_entry_limit();
    test_weekly_schedule_requires_complete_wire_payload();
    test_seven_day_boolean_schedule();
    test_single_indexed_daily_schedule_decoder();
    test_boolean_schedule_accepts_binary_enumerated();
    test_numeric_schedule_real_values();
    test_enum_schedule_accepts_unsigned_and_signed_values();
    test_string_schedule_values();
    test_null_and_empty_daily_schedules();
    test_accepts_fully_unspecified_time();
    test_rejects_malformed_and_incompatible_values();
    test_exception_schedule_enforces_station_event_limit();
    test_exception_schedule_calendar_period_and_priority();
    test_exception_schedule_rejects_invalid_priority();
    test_calendar_date_list_choices();
    test_effective_period_application_date_range();
    test_empty_exception_and_calendar_lists();
    puts("BACnet Weekly_Schedule wire decoder tests passed");
    return 0;
}
