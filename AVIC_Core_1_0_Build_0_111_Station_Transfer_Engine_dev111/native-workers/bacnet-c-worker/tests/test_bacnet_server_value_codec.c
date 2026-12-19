#include "bacnet_server_value_codec.h"

#include <stdio.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bactimevalue.h"

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "%s:%d: check failed: %s\\n", __FILE__, __LINE__, #condition); \
        return 0; \
    } \
} while (0)

static int encode_json(const char *json, uint8_t *buffer, size_t capacity)
{
    json_error_t error;
    json_t *value = json_loads(json, 0, &error);
    int length;
    if (!value) {
        fprintf(stderr, "invalid test JSON at line %d: %s\\n", error.line, error.text);
        return -1;
    }
    length = avic_bacnet_server_encode_read_value(value, buffer, capacity);
    json_decref(value);
    return length;
}

static int test_date_time_round_trip(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    const char *json =
        "{\\"kind\\":\\"date_time\\",\\"value\\":{"
        "\\"date\\":{\\"year\\":126,\\"month\\":12,\\"day\\":19,\\"weekday\\":6},"
        "\\"time\\":{\\"hour\\":14,\\"minute\\":35,\\"second\\":42,\\"hundredths\\":25}}}";
    int length = encode_json(json, buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_DATETIME);
    CHECK(decoded.type.Date_Time.date.year == 2026);
    CHECK(decoded.type.Date_Time.date.month == 12);
    CHECK(decoded.type.Date_Time.date.day == 19);
    CHECK(decoded.type.Date_Time.date.wday == 6);
    CHECK(decoded.type.Date_Time.time.hour == 14);
    CHECK(decoded.type.Date_Time.time.min == 35);
    CHECK(decoded.type.Date_Time.time.sec == 42);
    CHECK(decoded.type.Date_Time.time.hundredths == 25);
    return 1;
}

static int test_calendar_entry_choices(void)
{
    static const char *const values[] = {
        "{\\"kind\\":\\"calendar_entry\\",\\"value\\":{\\"kind\\":\\"date\\","
        "\\"date\\":{\\"year\\":126,\\"month\\":12,\\"day\\":19,\\"weekday\\":6}}}",
        "{\\"kind\\":\\"calendar_entry\\",\\"value\\":{\\"kind\\":\\"date_range\\","
        "\\"start\\":{\\"year\\":126,\\"month\\":12,\\"day\\":19,\\"weekday\\":255},"
        "\\"end\\":{\\"year\\":126,\\"month\\":12,\\"day\\":25,\\"weekday\\":255}}}",
        "{\\"kind\\":\\"calendar_entry\\",\\"value\\":{\\"kind\\":\\"week_n_day\\","
        "\\"month\\":12,\\"week\\":3,\\"weekday\\":5}}"
    };
    static const uint8_t expected_tags[] = {
        BACNET_CALENDAR_DATE,
        BACNET_CALENDAR_DATE_RANGE,
        BACNET_CALENDAR_WEEK_N_DAY
    };
    size_t i;
    for (i = 0; i < sizeof(values) / sizeof(values[0]); ++i) {
        uint8_t buffer[MAX_APDU];
        BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
        int length = encode_json(values[i], buffer, sizeof(buffer));
        CHECK(length > 0);
        CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
        CHECK(decoded.tag == BACNET_APPLICATION_TAG_CALENDAR_ENTRY);
        CHECK(decoded.type.Calendar_Entry.tag == expected_tags[i]);
        if (i == 0) {
            CHECK(decoded.type.Calendar_Entry.type.Date.year == 2026);
            CHECK(decoded.type.Calendar_Entry.type.Date.month == 12);
            CHECK(decoded.type.Calendar_Entry.type.Date.day == 19);
        } else if (i == 1) {
            CHECK(decoded.type.Calendar_Entry.type.DateRange.startdate.day == 19);
            CHECK(decoded.type.Calendar_Entry.type.DateRange.enddate.day == 25);
        } else {
            CHECK(decoded.type.Calendar_Entry.type.WeekNDay.month == 12);
            CHECK(decoded.type.Calendar_Entry.type.WeekNDay.weekofmonth == 3);
            CHECK(decoded.type.Calendar_Entry.type.WeekNDay.dayofweek == 5);
        }
    }
    return 1;
}

static int test_schedule_date_range_and_time_value(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    BACNET_TIME_VALUE time_value = { 0 };
    int length = encode_json(
        "{\\"kind\\":\\"schedule_date_range\\",\\"value\\":{"
        "\\"start\\":{\\"year\\":2026,\\"month\\":12,\\"day\\":19},"
        "\\"end\\":{\\"year\\":2026,\\"month\\":12,\\"day\\":25}}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_DATERANGE);
    CHECK(decoded.type.Date_Range.startdate.year == 2026);
    CHECK(decoded.type.Date_Range.startdate.day == 19);
    CHECK(decoded.type.Date_Range.enddate.day == 25);

    length = encode_json(
        "{\\"kind\\":\\"schedule_time_value\\",\\"value\\":{"
        "\\"minute_of_day\\":615,\\"value\\":{"
        "\\"kind\\":\\"real\\",\\"value\\":22.5}}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_time_value_decode(buffer, length, &time_value) == length);
    CHECK(time_value.Time.hour == 10);
    CHECK(time_value.Time.min == 15);
    CHECK(time_value.Value.tag == BACNET_APPLICATION_TAG_REAL);
    CHECK(time_value.Value.type.Real == 22.5f);

    length = encode_json(
        "{\\"kind\\":\\"schedule_value\\",\\"value\\":{"
        "\\"kind\\":\\"boolean\\",\\"value\\":true}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_BOOLEAN);
    CHECK(decoded.type.Boolean);
    return 1;
}

static int test_weekly_schedule_encoding(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    int length = encode_json(
        "{\\"kind\\":\\"array\\",\\"value\\":["
        "[{\\"kind\\":\\"schedule_time_value\\",\\"value\\":{"
        "\\"minute_of_day\\":360,\\"value\\":{\\"kind\\":\\"real\\","
        "\\"value\\":20.5}}}],[],[],[],[],[],[]]}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE);
    CHECK(decoded.type.Weekly_Schedule.weeklySchedule[0].TV_Count == 1);
    CHECK(decoded.type.Weekly_Schedule.weeklySchedule[0].Time_Values[0].Time.hour == 6);
    CHECK(decoded.type.Weekly_Schedule.weeklySchedule[0].Time_Values[0].Value.tag ==
        BACNET_APPLICATION_TAG_REAL);
    CHECK(decoded.type.Weekly_Schedule.weeklySchedule[0].Time_Values[0].Value.type.Real ==
        20.5f);
    return 1;
}

static int test_schedule_exception_and_target_reference(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    const char *exception =
        "{\\"kind\\":\\"schedule_exception\\",\\"value\\":{"
        "\\"dates\\":["
        "{\\"kind\\":\\"calendar_entry\\",\\"entry\\":{\\"kind\\":\\"date\\","
        "\\"date\\":{\\"year\\":126,\\"month\\":12,\\"day\\":24,\\"weekday\\":4}}},"
        "{\\"kind\\":\\"calendar_reference\\",\\"instance\\":4}],"
        "\\"daily_program\\":{\\"entries\\":[{\\"minute_of_day\\":450,"
        "\\"value\\":{\\"kind\\":\\"real\\",\\"value\\":19.0}}]},"
        "\\"event_priority\\":2}}";
    int length = encode_json(exception, buffer, sizeof(buffer));
    int first_length;
    CHECK(length > 0);
    first_length = bacapp_decode_application_data(buffer, (uint32_t)length, &decoded);
    CHECK(first_length > 0);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_SPECIAL_EVENT);
    CHECK(decoded.type.Special_Event.periodTag ==
        BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY);
    CHECK(decoded.type.Special_Event.priority == 2);
    CHECK(decoded.type.Special_Event.timeValues.TV_Count == 1);
    CHECK(decoded.type.Special_Event.timeValues.Time_Values[0].Time.hour == 7);
    CHECK(decoded.type.Special_Event.timeValues.Time_Values[0].Time.min == 30);

    memset(&decoded, 0, sizeof(decoded));
    CHECK(bacapp_decode_application_data(
        buffer + first_length, (uint32_t)(length - first_length), &decoded) ==
        length - first_length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_SPECIAL_EVENT);
    CHECK(decoded.type.Special_Event.periodTag ==
        BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE);
    CHECK(decoded.type.Special_Event.period.calendarReference.type == OBJECT_CALENDAR);
    CHECK(decoded.type.Special_Event.period.calendarReference.instance == 4);

    length = encode_json(
        "{\\"kind\\":\\"schedule_object_property_reference\\",\\"value\\":{"
        "\\"object_type\\":0,\\"object_instance\\":3,\\"property_id\\":85,"
        "\\"array_index\\":null}}",
        buffer, sizeof(buffer));
    CHECK(length > 0);
    memset(&decoded, 0, sizeof(decoded));
    CHECK(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_DEVICE_OBJECT_PROPERTY_REFERENCE);
    CHECK(decoded.type.Device_Object_Property_Reference.objectIdentifier.type ==
        OBJECT_ANALOG_INPUT);
    CHECK(decoded.type.Device_Object_Property_Reference.objectIdentifier.instance == 3);
    CHECK(decoded.type.Device_Object_Property_Reference.propertyIdentifier == 85);
    CHECK(decoded.type.Device_Object_Property_Reference.arrayIndex == BACNET_ARRAY_ALL);
    return 1;
}

static int test_reject_invalid_typed_values(void)
{
    uint8_t buffer[MAX_APDU];
    CHECK(encode_json(
        "{\\"kind\\":\\"date_time\\",\\"value\\":{"
        "\\"date\\":{\\"year\\":256,\\"month\\":1,\\"day\\":1,\\"weekday\\":1},"
        "\\"time\\":{\\"hour\\":0,\\"minute\\":0,\\"second\\":0,\\"hundredths\\":0}}}",
        buffer, sizeof(buffer)) < 0);
    CHECK(encode_json(
        "{\\"kind\\":\\"calendar_entry\\",\\"value\\":{\\"kind\\":\\"unsupported\\"}}",
        buffer, sizeof(buffer)) < 0);
    return 1;
}

int main(void)
{
    int failures = 0;
    failures += !test_date_time_round_trip();
    failures += !test_calendar_entry_choices();
    failures += !test_schedule_date_range_and_time_value();
    failures += !test_weekly_schedule_encoding();
    failures += !test_schedule_exception_and_target_reference();
    failures += !test_reject_invalid_typed_values();
    if (failures) {
        fprintf(stderr, "bacnet_server_value_codec_failures=%d\\n", failures);
        return 1;
    }
    puts("BACnet server typed read value codec tests passed");
    return 0;
}
