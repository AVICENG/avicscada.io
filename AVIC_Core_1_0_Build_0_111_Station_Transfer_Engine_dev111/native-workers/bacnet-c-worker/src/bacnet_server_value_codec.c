#include "bacnet_server_value_codec.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bacstr.h"

static int json_octet(const json_t *object, const char *name, uint8_t *value)
{
    json_t *field = json_object_get((json_t *)object, name);
    json_int_t number;
    if (!json_is_integer(field)) return 0;
    number = json_integer_value(field);
    if (number < 0 || number > UINT8_MAX) return 0;
    *value = (uint8_t)number;
    return 1;
}

static int json_date(const json_t *value, BACNET_DATE *date)
{
    uint8_t year, month, day, weekday;
    if (!json_is_object(value) ||
        !json_octet(value, "year", &year) ||
        !json_octet(value, "month", &month) ||
        !json_octet(value, "day", &day) ||
        !json_octet(value, "weekday", &weekday)) return 0;
    date->year = year == 255u ? 255u : (uint16_t)(1900u + year);
    date->month = month;
    date->day = day;
    date->wday = weekday;
    return 1;
}

static int json_time(const json_t *value, BACNET_TIME *time)
{
    return json_is_object(value) &&
        json_octet(value, "hour", &time->hour) &&
        json_octet(value, "minute", &time->min) &&
        json_octet(value, "second", &time->sec) &&
        json_octet(value, "hundredths", &time->hundredths);
}

static int json_schedule_date(const json_t *value, BACNET_DATE *date)
{
    json_t *year = json_object_get((json_t *)value, "year");
    if (!json_is_object(value) || !json_is_integer(year) ||
        json_integer_value(year) < 1900 || json_integer_value(year) > 2154 ||
        !json_octet(value, "month", &date->month) ||
        !json_octet(value, "day", &date->day)) return 0;
    if (date->month < 1u || date->month > 12u ||
        date->day < 1u || date->day > 31u) return 0;
    date->year = (uint16_t)json_integer_value(year);
    date->wday = 255u;
    return 1;
}

static int json_schedule_primitive(
    const json_t *value, BACNET_PRIMITIVE_DATA_VALUE *primitive)
{
    const char *kind;
    json_t *payload;
    json_int_t integer;
    if (!json_is_object(value)) return 0;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    payload = json_object_get((json_t *)value, "value");
    if (!kind) return 0;
    if (strcmp(kind, "boolean") == 0 && json_is_boolean(payload)) {
        primitive->tag = BACNET_APPLICATION_TAG_BOOLEAN;
        primitive->type.Boolean = json_is_true(payload);
    } else if (strcmp(kind, "unsigned") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return 0;
        primitive->tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        primitive->type.Unsigned_Int = (BACNET_UNSIGNED_INTEGER)integer;
    } else if (strcmp(kind, "signed") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < INT32_MIN || integer > INT32_MAX) return 0;
        primitive->tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        primitive->type.Signed_Int = (int32_t)integer;
    } else if (strcmp(kind, "real") == 0 && json_is_number(payload)) {
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX) return 0;
        primitive->tag = BACNET_APPLICATION_TAG_REAL;
        primitive->type.Real = (float)number;
    } else if (strcmp(kind, "enumerated") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return 0;
        primitive->tag = BACNET_APPLICATION_TAG_ENUMERATED;
        primitive->type.Enumerated = (uint32_t)integer;
    } else {
        return 0;
    }
    return 1;
}

static int json_schedule_time_value(
    const json_t *value, BACNET_TIME_VALUE *time_value)
{
    json_t *minute;
    json_t *schedule_value;
    if (!json_is_object(value)) return 0;
    minute = json_object_get((json_t *)value, "minute_of_day");
    schedule_value = json_object_get((json_t *)value, "value");
    if (!json_is_integer(minute) || json_integer_value(minute) < 0 ||
        json_integer_value(minute) > 1439 ||
        !json_schedule_primitive(schedule_value, &time_value->Value)) return 0;
    time_value->Time.hour = (uint8_t)(json_integer_value(minute) / 60);
    time_value->Time.min = (uint8_t)(json_integer_value(minute) % 60);
    time_value->Time.sec = 0;
    time_value->Time.hundredths = 0;
    return 1;
}

static int json_weekly_schedule(
    const json_t *value, BACNET_WEEKLY_SCHEDULE *weekly)
{
    size_t day_index;
    if (!json_is_array(value) || json_array_size(value) != BACNET_WEEKLY_SCHEDULE_SIZE)
        return 0;
    memset(weekly, 0, sizeof(*weekly));
    for (day_index = 0; day_index < BACNET_WEEKLY_SCHEDULE_SIZE; ++day_index) {
        json_t *entries = json_array_get(value, day_index);
        size_t entry_index;
        if (!json_is_array(entries)) return 0;
        if (json_array_size(entries) > BACNET_DAILY_SCHEDULE_TIME_VALUES_SIZE)
            return -1;
        weekly->weeklySchedule[day_index].TV_Count = (uint16_t)json_array_size(entries);
        for (entry_index = 0; entry_index < json_array_size(entries); ++entry_index) {
            if (!json_schedule_time_value(
                    json_array_get(entries, entry_index),
                    &weekly->weeklySchedule[day_index].Time_Values[entry_index]))
                return -1;
        }
    }
    weekly->singleDay = false;
    return 1;
}

static int json_calendar_entry(
    const json_t *value, BACNET_CALENDAR_ENTRY *entry)
{
    const char *kind;
    json_t *field;
    if (!json_is_object(value)) return 0;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    if (!kind) return 0;
    if (strcmp(kind, "date") == 0) {
        field = json_object_get((json_t *)value, "date");
        if (!json_date(field, &entry->type.Date)) return 0;
        entry->tag = BACNET_CALENDAR_DATE;
    } else if (strcmp(kind, "date_range") == 0) {
        json_t *start = json_object_get((json_t *)value, "start");
        json_t *end = json_object_get((json_t *)value, "end");
        if (!json_date(start, &entry->type.DateRange.startdate) ||
            !json_date(end, &entry->type.DateRange.enddate)) return 0;
        entry->tag = BACNET_CALENDAR_DATE_RANGE;
    } else if (strcmp(kind, "week_n_day") == 0) {
        if (!json_octet(value, "month", &entry->type.WeekNDay.month) ||
            !json_octet(value, "week", &entry->type.WeekNDay.weekofmonth) ||
            !json_octet(value, "weekday", &entry->type.WeekNDay.dayofweek)) return 0;
        entry->tag = BACNET_CALENDAR_WEEK_N_DAY;
    } else {
        return 0;
    }
    entry->next = NULL;
    return 1;
}

int avic_bacnet_server_encode_read_value(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    BACNET_APPLICATION_DATA_VALUE app = { 0 };
    const char *kind = NULL;
    json_t *payload = NULL;
    json_int_t integer;
    int length;
    size_t i, used = 0;

    if (!value || !buffer || capacity == 0) return -1;
    /* BacnetReadPropertyValue is serde's internally tagged
     * { "kind": "...", "value": ... } representation. Also accept the
     * externally-tagged form used by legacy RPC fixtures. */
    if (!json_is_object(value)) return -1;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    if (kind) {
        payload = json_object_get((json_t *)value, "value");
    } else if (json_object_size((json_t *)value) == 1u) {
        void *iter = json_object_iter((json_t *)value);
        if (!iter) return -1;
        kind = json_object_iter_key(iter);
        payload = json_object_iter_value(iter);
    }
    if (!kind) return -1;
    if (strcmp(kind, "null") == 0) {
        app.tag = BACNET_APPLICATION_TAG_NULL;
    } else if (strcmp(kind, "array") == 0 && json_is_array(payload)) {
        if (json_array_size(payload) == BACNET_WEEKLY_SCHEDULE_SIZE) {
            BACNET_WEEKLY_SCHEDULE weekly = { 0 };
            int weekly_status = json_weekly_schedule(payload, &weekly);
            if (weekly_status < 0) return -1;
            if (weekly_status > 0) {
                app.tag = BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE;
                app.type.Weekly_Schedule = weekly;
            } else {
                for (i = 0; i < json_array_size(payload); ++i) {
                    int item_length = avic_bacnet_server_encode_read_value(
                        json_array_get(payload, i), buffer + used, capacity - used);
                    if (item_length <= 0 || (size_t)item_length > capacity - used)
                        return -1;
                    used += (size_t)item_length;
                }
                return used <= (size_t)INT_MAX ? (int)used : -1;
            }
        } else {
            for (i = 0; i < json_array_size(payload); ++i) {
                int item_length = avic_bacnet_server_encode_read_value(
                    json_array_get(payload, i), buffer + used, capacity - used);
                if (item_length <= 0 || (size_t)item_length > capacity - used)
                    return -1;
                used += (size_t)item_length;
            }
            return used <= (size_t)INT_MAX ? (int)used : -1;
        }
    } else if (strcmp(kind, "bit_string") == 0 && json_is_array(payload)) {
        BACNET_BIT_STRING bits;
        if (json_array_size(payload) != 4u) return -1;
        bitstring_init(&bits);
        for (i = 0; i < 4u; ++i) {
            json_t *bit = json_array_get(payload, i);
            if (!json_is_boolean(bit)) return -1;
            bitstring_set_bit(&bits, (uint8_t)i, json_is_true(bit));
        }
        if (!bitstring_bits_used_set(&bits, 4u)) return -1;
        app.tag = BACNET_APPLICATION_TAG_BIT_STRING;
        app.type.Bit_String = bits;
    } else if (strcmp(kind, "boolean") == 0 && json_is_boolean(payload)) {
        app.tag = BACNET_APPLICATION_TAG_BOOLEAN;
        app.type.Boolean = json_is_true(payload);
    } else if (strcmp(kind, "unsigned") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return -1;
        app.tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        app.type.Unsigned_Int = (BACNET_UNSIGNED_INTEGER)integer;
    } else if (strcmp(kind, "signed") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < INT32_MIN || integer > INT32_MAX) return -1;
        app.tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        app.type.Signed_Int = (int32_t)integer;
    } else if (strcmp(kind, "real") == 0 && json_is_number(payload)) {
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX) return -1;
        app.tag = BACNET_APPLICATION_TAG_REAL;
        app.type.Real = (float)number;
    } else if (strcmp(kind, "enumerated") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return -1;
        app.tag = BACNET_APPLICATION_TAG_ENUMERATED;
        app.type.Enumerated = (uint32_t)integer;
    } else if (strcmp(kind, "character_string") == 0 && json_is_string(payload)) {
        const char *text = json_string_value(payload);
        size_t text_length = json_string_length(payload);
        if (text_length > 4096u || memchr(text, '\0', text_length) != NULL ||
            !characterstring_init(&app.type.Character_String,
                CHARACTER_UTF8, text, text_length)) return -1;
        app.tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
    } else if (strcmp(kind, "object_identifier") == 0 && json_is_object(payload)) {
        json_t *object_type = json_object_get(payload, "object_type");
        json_t *instance = json_object_get(payload, "instance");
        if (!json_is_integer(object_type) || !json_is_integer(instance) ||
            json_integer_value(object_type) < 0 || json_integer_value(object_type) > 1023 ||
            json_integer_value(instance) < 0 || json_integer_value(instance) > 4194303)
            return -1;
        app.tag = BACNET_APPLICATION_TAG_OBJECT_ID;
        app.type.Object_Id.type = (BACNET_OBJECT_TYPE)json_integer_value(object_type);
        app.type.Object_Id.instance = (uint32_t)json_integer_value(instance);
    } else if (strcmp(kind, "date_time") == 0 && json_is_object(payload)) {
        json_t *date = json_object_get(payload, "date");
        json_t *time = json_object_get(payload, "time");
        if (!json_date(date, &app.type.Date_Time.date) ||
            !json_time(time, &app.type.Date_Time.time)) return -1;
        app.tag = BACNET_APPLICATION_TAG_DATETIME;
    } else if (strcmp(kind, "calendar_entry") == 0) {
        if (!json_calendar_entry(payload, &app.type.Calendar_Entry)) return -1;
        app.tag = BACNET_APPLICATION_TAG_CALENDAR_ENTRY;
    } else if (strcmp(kind, "schedule_date_range") == 0 && json_is_object(payload)) {
        json_t *start = json_object_get(payload, "start");
        json_t *end = json_object_get(payload, "end");
        if (!json_schedule_date(start, &app.type.Date_Range.startdate) ||
            !json_schedule_date(end, &app.type.Date_Range.enddate)) return -1;
        app.tag = BACNET_APPLICATION_TAG_DATERANGE;
    } else if (strcmp(kind, "schedule_time_value") == 0 && json_is_object(payload)) {
        BACNET_TIME_VALUE time_value = { 0 };
        int encoded_length;
        if (!json_schedule_time_value(payload, &time_value)) return -1;
        encoded_length = bacnet_time_value_encode(buffer, &time_value);
        return encoded_length > 0 && (size_t)encoded_length <= capacity
            ? encoded_length : -1;
    } else if (strcmp(kind, "schedule_value") == 0) {
        BACNET_PRIMITIVE_DATA_VALUE primitive = { 0 };
        if (!json_schedule_primitive(value, &primitive)) return -1;
        app.tag = primitive.tag;
        memcpy(&app.type, &primitive.type, sizeof(primitive.type));
    } else {
        return -1;
    }

    {
        uint8_t encoded[MAX_APDU];
        length = bacapp_encode_application_data(encoded, &app);
        if (length <= 0 || (size_t)length > capacity ||
            (size_t)length > sizeof(encoded)) return -1;
        memcpy(buffer, encoded, (size_t)length);
    }
    return length;
}
