#include "bacnet_server_value_codec.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bactimevalue.h"

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #condition); \
        return 0; \
    } \
} while (0)

static int encode_json(const char *json, uint8_t *buffer, size_t capacity)
{
    json_error_t error;
    json_t *value = json_loads(json, 0, &error);
    int length;
    if (!value) {
        fprintf(stderr, "invalid test JSON at line %d: %s\n", error.line, error.text);
        return -1;
    }
    length = avic_bacnet_server_encode_read_value(value, buffer, capacity);
    json_decref(value);
    return length;
}

static int test_rust_encoded_property_passthrough(void)
{
    uint8_t buffer[MAX_APDU];
    static const uint8_t expected[] = { 0x0e, 0xb4, 6, 30, 15, 25, 0x11, 0x0f };
    int length = encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"0eb4061e0f19110f\\"}",
        buffer, sizeof(buffer));
    CHECK(length == (int)sizeof(expected));
    CHECK(memcmp(buffer, expected, sizeof(expected)) == 0);
    CHECK(encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"0xz1\\"}",
        buffer, sizeof(buffer)) < 0);
    CHECK(encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"abc\\"}",
        buffer, sizeof(buffer)) < 0);
    return 1;
}

static int test_date_time_round_trip(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_DATE_TIME decoded = { 0 };
    const char *json =
        "{\"kind\":\"date_time\",\"value\":{"
        "\"date\":{\"year\":126,\"month\":12,\"day\":19,\"weekday\":6},"
        "\"time\":{\"hour\":14,\"minute\":35,\"second\":42,\"hundredths\":25}}}";
    int length = encode_json(json, buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_datetime_decode(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.date.year == 2026);
    CHECK(decoded.date.month == 12);
    CHECK(decoded.date.day == 19);
    CHECK(decoded.date.wday == 6);
    CHECK(decoded.time.hour == 14);
    CHECK(decoded.time.min == 35);
    CHECK(decoded.time.sec == 42);
    CHECK(decoded.time.hundredths == 25);
    return 1;
}

static int test_calendar_entry_choices(void)
{
    static const char *const values[] = {
        "{\"kind\":\"calendar_entry\",\"value\":{\"kind\":\"date\","
        "\"date\":{\"year\":126,\"month\":12,\"day\":19,\"weekday\":6}}}",
        "{\"kind\":\"calendar_entry\",\"value\":{\"kind\":\"date_range\","
        "\"start\":{\"year\":126,\"month\":12,\"day\":19,\"weekday\":255},"
        "\"end\":{\"year\":126,\"month\":12,\"day\":25,\"weekday\":255}}}",
        "{\"kind\":\"calendar_entry\",\"value\":{\"kind\":\"week_n_day\","
        "\"month\":12,\"week\":3,\"weekday\":5}}"
    };
    static const uint8_t expected_tags[] = {
        BACNET_CALENDAR_DATE,
        BACNET_CALENDAR_DATE_RANGE,
        BACNET_CALENDAR_WEEK_N_DAY
    };
    size_t i;
    for (i = 0; i < sizeof(values) / sizeof(values[0]); ++i) {
        uint8_t buffer[MAX_APDU];
        BACNET_CALENDAR_ENTRY decoded = { 0 };
        int length = encode_json(values[i], buffer, sizeof(buffer));
        CHECK(length > 0);
        CHECK(bacnet_calendar_entry_decode(buffer, (uint32_t)length, &decoded) == length);
        CHECK(decoded.tag == expected_tags[i]);
        if (i == 0) {
            CHECK(decoded.type.Date.year == 2026);
            CHECK(decoded.type.Date.month == 12);
            CHECK(decoded.type.Date.day == 19);
        } else if (i == 1) {
            CHECK(decoded.type.DateRange.startdate.day == 19);
            CHECK(decoded.type.DateRange.enddate.day == 25);
        } else {
            CHECK(decoded.type.WeekNDay.month == 12);
            CHECK(decoded.type.WeekNDay.weekofmonth == 3);
            CHECK(decoded.type.WeekNDay.dayofweek == 5);
        }
    }
    return 1;
}

static int test_schedule_date_range_and_time_value(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_DATE_RANGE date_range = { 0 };
    BACNET_TIME_VALUE time_value = { 0 };
    BACNET_APPLICATION_DATA_VALUE *decoded = calloc(1u, sizeof(*decoded));
    CHECK(decoded != NULL);
    int length = encode_json(
        "{\"kind\":\"schedule_date_range\",\"value\":{"
        "\"start\":{\"year\":2026,\"month\":12,\"day\":19},"
        "\"end\":{\"year\":2026,\"month\":12,\"day\":25}}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_daterange_decode(buffer, (uint32_t)length, &date_range) == length);
    CHECK(date_range.startdate.year == 2026);
    CHECK(date_range.startdate.day == 19);
    CHECK(date_range.enddate.day == 25);

    length = encode_json(
        "{\"kind\":\"schedule_time_value\",\"value\":{"
        "\"minute_of_day\":615,\"value\":{"
        "\"kind\":\"real\",\"value\":22.5}}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_time_value_decode(buffer, length, &time_value) == length);
    CHECK(time_value.Time.hour == 10);
    CHECK(time_value.Time.min == 15);
    CHECK(time_value.Value.tag == BACNET_APPLICATION_TAG_REAL);
    CHECK(time_value.Value.type.Real == 22.5f);

    length = encode_json(
        "{\"kind\":\"schedule_value\",\"value\":{"
        "\"kind\":\"boolean\",\"value\":true}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, decoded) == length);
    CHECK(decoded->tag == BACNET_APPLICATION_TAG_BOOLEAN);
    CHECK(decoded->type.Boolean);
    free(decoded);
    return 1;
}

static int test_weekly_schedule_encoding(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_WEEKLY_SCHEDULE *decoded = calloc(1u, sizeof(*decoded));
    int length;
    CHECK(decoded != NULL);
    length = encode_json(
        "{\"kind\":\"weekly_schedule\",\"value\":["
        "[{\"kind\":\"schedule_time_value\",\"value\":{"
        "\"minute_of_day\":360,\"value\":{\"kind\":\"real\","
        "\"value\":20.5}}}],[],[],[],[],[],[]]}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_weeklyschedule_decode(buffer, (uint32_t)length, decoded) == length);
    CHECK(decoded->weeklySchedule[0].TV_Count == 1);
    CHECK(decoded->weeklySchedule[0].Time_Values[0].Time.hour == 6);
    CHECK(decoded->weeklySchedule[0].Time_Values[0].Value.tag ==
        BACNET_APPLICATION_TAG_REAL);
    CHECK(decoded->weeklySchedule[0].Time_Values[0].Value.type.Real == 20.5f);
    free(decoded);
    return 1;
}

static int test_generic_seven_item_array_is_not_weekly_schedule(void)
{
    uint8_t buffer[MAX_APDU];
    size_t offset = 0;
    int length = encode_json(
        "{\"kind\":\"array\",\"value\":["
        "{\"kind\":\"unsigned\",\"value\":1},"
        "{\"kind\":\"unsigned\",\"value\":2},"
        "{\"kind\":\"unsigned\",\"value\":3},"
        "{\"kind\":\"unsigned\",\"value\":4},"
        "{\"kind\":\"unsigned\",\"value\":5},"
        "{\"kind\":\"unsigned\",\"value\":6},"
        "{\"kind\":\"unsigned\",\"value\":7}]}",
        buffer, sizeof(buffer));
    size_t index;
    CHECK(length > 0);
    for (index = 0; index < 7u; ++index) {
        BACNET_APPLICATION_DATA_VALUE *decoded =
            calloc(1u, sizeof(*decoded));
        int consumed;
        CHECK(decoded != NULL);
        consumed = bacapp_decode_application_data(
            buffer + offset, (uint32_t)((size_t)length - offset), decoded);
        CHECK(consumed > 0);
        CHECK(decoded->tag == BACNET_APPLICATION_TAG_UNSIGNED_INT);
        CHECK(decoded->type.Unsigned_Int == index + 1u);
        free(decoded);
        offset += (size_t)consumed;
    }
    CHECK(offset == (size_t)length);
    return 1;
}

static int test_schedule_exception_and_target_reference(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_SPECIAL_EVENT *decoded = calloc(1u, sizeof(*decoded));
    CHECK(decoded != NULL);
    const char *exception =
        "{\"kind\":\"schedule_exception\",\"value\":{"
        "\"dates\":["
        "{\"kind\":\"calendar_entry\",\"entry\":{\"kind\":\"date\","
        "\"date\":{\"year\":126,\"month\":12,\"day\":24,\"weekday\":4}}},"
        "{\"kind\":\"calendar_reference\",\"instance\":4}],"
        "\"daily_program\":{\"entries\":[{\"minute_of_day\":450,"
        "\"value\":{\"kind\":\"real\",\"value\":19.0}}]},"
        "\"event_priority\":2}}";
    int length = encode_json(exception, buffer, sizeof(buffer));
    int first_length;
    CHECK(length > 0);
    first_length = bacnet_special_event_decode(buffer, (uint32_t)length, decoded);
    CHECK(first_length > 0);
    CHECK(decoded->periodTag == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY);
    CHECK(decoded->priority == 2);
    CHECK(decoded->timeValues.TV_Count == 1);
    CHECK(decoded->timeValues.Time_Values[0].Time.hour == 7);
    CHECK(decoded->timeValues.Time_Values[0].Time.min == 30);

    memset(decoded, 0, sizeof(*decoded));
    CHECK(bacnet_special_event_decode(
        buffer + first_length, (uint32_t)(length - first_length), decoded) ==
        length - first_length);
    CHECK(decoded->periodTag == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE);
    CHECK(decoded->period.calendarReference.type == OBJECT_CALENDAR);
    CHECK(decoded->period.calendarReference.instance == 4);

    BACNET_DEVICE_OBJECT_PROPERTY_REFERENCE reference = { 0 };
    length = encode_json(
        "{\"kind\":\"schedule_object_property_reference\",\"value\":{"
        "\"object_type\":0,\"object_instance\":3,\"property_id\":85,"
        "\"array_index\":null}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    memset(&reference, 0, sizeof(reference));
    CHECK(bacnet_device_object_property_reference_decode(
        buffer, (uint32_t)length, &reference) == length);
    CHECK(reference.objectIdentifier.type == OBJECT_ANALOG_INPUT);
    CHECK(reference.objectIdentifier.instance == 3);
    CHECK(reference.propertyIdentifier == 85);
    CHECK(reference.arrayIndex == BACNET_ARRAY_ALL);
    free(decoded);
    return 1;
}

static int test_reject_invalid_typed_values(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    int null_length = encode_json(
        "{\"kind\":\"null\",\"value\":null}",
        buffer, sizeof(buffer));
    CHECK(null_length > 0);
    CHECK(bacapp_decode_application_data(
        buffer, (uint32_t)null_length, &decoded) == null_length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_NULL);
    CHECK(encode_json(
        "{\"kind\":\"date_time\",\"value\":{"
        "\"date\":{\"year\":256,\"month\":1,\"day\":1,\"weekday\":1},"
        "\"time\":{\"hour\":0,\"minute\":0,\"second\":0,\"hundredths\":0}}}",
        buffer, sizeof(buffer)) < 0);
    CHECK(encode_json(
        "{\"kind\":\"calendar_entry\",\"value\":{\"kind\":\"unsupported\"}}",
        buffer, sizeof(buffer)) < 0);
    return 1;
}

int main(void)
{
    int failures = 0;
    failures += !test_rust_encoded_property_passthrough();
    failures += !test_date_time_round_trip();
    failures += !test_calendar_entry_choices();
    failures += !test_schedule_date_range_and_time_value();
    failures += !test_weekly_schedule_encoding();
    failures += !test_generic_seven_item_array_is_not_weekly_schedule();
    failures += !test_schedule_exception_and_target_reference();
    failures += !test_reject_invalid_typed_values();
    if (failures) {
        fprintf(stderr, "bacnet_server_value_codec_failures=%d\n", failures);
        return 1;
    }
    puts("BACnet server typed read value codec tests passed");
    return 0;
}
