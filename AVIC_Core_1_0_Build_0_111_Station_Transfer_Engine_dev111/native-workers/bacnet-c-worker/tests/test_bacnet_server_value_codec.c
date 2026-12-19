#include "bacnet_server_value_codec.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bactimevalue.h"

static int encode_json(const char *json, uint8_t *buffer, size_t capacity)
{
    json_error_t error;
    json_t *value = json_loads(json, 0, &error);
    int length;
    assert(value != NULL);
    length = avic_bacnet_server_encode_read_value(value, buffer, capacity);
    json_decref(value);
    return length;
}

static void test_date_time_round_trip(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    const char *json =
        "{\"kind\":\"date_time\",\"value\":{"
        "\"date\":{\"year\":126,\"month\":12,\"day\":19,\"weekday\":6},"
        "\"time\":{\"hour\":14,\"minute\":35,\"second\":42,\"hundredths\":25}}}";
    int length = encode_json(json, buffer, sizeof(buffer));
    assert(length > 0);
    assert(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    assert(decoded.tag == BACNET_APPLICATION_TAG_DATETIME);
    assert(decoded.type.Date_Time.date.year == 2026);
    assert(decoded.type.Date_Time.date.month == 12);
    assert(decoded.type.Date_Time.date.day == 19);
    assert(decoded.type.Date_Time.date.wday == 6);
    assert(decoded.type.Date_Time.time.hour == 14);
    assert(decoded.type.Date_Time.time.min == 35);
    assert(decoded.type.Date_Time.time.sec == 42);
    assert(decoded.type.Date_Time.time.hundredths == 25);
}

static void test_calendar_entry_choices(void)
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
        BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
        int length = encode_json(values[i], buffer, sizeof(buffer));
        assert(length > 0);
        assert(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
        assert(decoded.tag == BACNET_APPLICATION_TAG_CALENDAR_ENTRY);
        assert(decoded.type.Calendar_Entry.tag == expected_tags[i]);
        if (i == 0) {
            assert(decoded.type.Calendar_Entry.type.Date.year == 2026);
            assert(decoded.type.Calendar_Entry.type.Date.month == 12);
            assert(decoded.type.Calendar_Entry.type.Date.day == 19);
        } else if (i == 1) {
            assert(decoded.type.Calendar_Entry.type.DateRange.startdate.day == 19);
            assert(decoded.type.Calendar_Entry.type.DateRange.enddate.day == 25);
        } else {
            assert(decoded.type.Calendar_Entry.type.WeekNDay.month == 12);
            assert(decoded.type.Calendar_Entry.type.WeekNDay.weekofmonth == 3);
            assert(decoded.type.Calendar_Entry.type.WeekNDay.dayofweek == 5);
        }
    }
}

static void test_schedule_date_range_and_time_value(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    BACNET_TIME_VALUE time_value = { 0 };
    int length = encode_json(
        "{\\"kind\\":\\"schedule_date_range\\",\\"value\\":{"
        "\\"start\\":{\\"year\\":2026,\\"month\\":12,\\"day\\":19},"
        "\\"end\\":{\\"year\\":2026,\\"month\\":12,\\"day\\":25}}}",
        buffer, sizeof(buffer));
    assert(length > 0);
    assert(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    assert(decoded.tag == BACNET_APPLICATION_TAG_DATERANGE);
    assert(decoded.type.Date_Range.startdate.year == 2026);
    assert(decoded.type.Date_Range.startdate.day == 19);
    assert(decoded.type.Date_Range.enddate.day == 25);

    length = encode_json(
        "{\\"kind\\":\\"schedule_time_value\\",\\"value\\":{"
        "\\"minute_of_day\\":615,\\"value\\":{"
        "\\"kind\\":\\"real\\",\\"value\\":22.5}}}",
        buffer, sizeof(buffer));
    assert(length > 0);
    assert(bacnet_time_value_decode(buffer, length, &time_value) == length);
    assert(time_value.Time.hour == 10);
    assert(time_value.Time.min == 15);
    assert(time_value.Value.tag == BACNET_APPLICATION_TAG_REAL);
    assert(time_value.Value.type.Real == 22.5f);

    length = encode_json(
        "{\\"kind\\":\\"schedule_value\\",\\"value\\":{"
        "\\"kind\\":\\"boolean\\",\\"value\\":true}}",
        buffer, sizeof(buffer));
    assert(length > 0);
    assert(bacapp_decode_application_data(buffer, (uint32_t)length, &decoded) == length);
    assert(decoded.tag == BACNET_APPLICATION_TAG_BOOLEAN);
    assert(decoded.type.Boolean);
}

static void test_reject_invalid_typed_values(void)
{
    uint8_t buffer[MAX_APDU];
    assert(encode_json(
        "{\"kind\":\"date_time\",\"value\":{"
        "\"date\":{\"year\":256,\"month\":1,\"day\":1,\"weekday\":1},"
        "\"time\":{\"hour\":0,\"minute\":0,\"second\":0,\"hundredths\":0}}}",
        buffer, sizeof(buffer)) < 0);
    assert(encode_json(
        "{\"kind\":\"calendar_entry\",\"value\":{\"kind\":\"unsupported\"}}",
        buffer, sizeof(buffer)) < 0);
}

int main(void)
{
    test_date_time_round_trip();
    test_calendar_entry_choices();
    test_schedule_date_range_and_time_value();
    test_reject_invalid_typed_values();
    puts("BACnet server typed read value codec tests passed");
    return 0;
}
