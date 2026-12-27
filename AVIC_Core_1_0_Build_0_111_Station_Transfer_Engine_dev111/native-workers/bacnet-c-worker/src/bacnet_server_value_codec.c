#include "bacnet_server_value_codec.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bacenum.h"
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
    json_t *year;
    if (!json_is_object(value)) return 0;
    year = json_object_get((json_t *)value, "year");
    if (!json_is_integer(year) ||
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
    if (strcmp(kind, "null") == 0 && json_is_null(payload)) {
        primitive->tag = BACNET_APPLICATION_TAG_NULL;
    } else if (strcmp(kind, "boolean") == 0 && json_is_boolean(payload)) {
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
    } else if ((strcmp(kind, "character_string") == 0 ||
            strcmp(kind, "string") == 0) && json_is_string(payload)) {
        const char *text = json_string_value(payload);
        size_t text_length = json_string_length(payload);
        if (text_length > 4096u || memchr(text, '\0', text_length) != NULL ||
            !characterstring_init(&primitive->type.Character_String,
                CHARACTER_UTF8, text, text_length)) return 0;
        primitive->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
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
    const char *kind;
    if (!json_is_object(value)) return 0;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    if (kind && strcmp(kind, "schedule_wire_time_value") == 0) {
        json_t *payload = json_object_get((json_t *)value, "value");
        json_t *time = json_is_object(payload)
            ? json_object_get(payload, "time") : NULL;
        schedule_value = json_is_object(payload)
            ? json_object_get(payload, "value") : NULL;
        if (!json_time(time, &time_value->Time) ||
            time_value->Time.hour > 23u || time_value->Time.min > 59u ||
            time_value->Time.sec > 59u || time_value->Time.hundredths > 99u ||
            !json_schedule_primitive(schedule_value, &time_value->Value)) return 0;
        return 1;
    }
    if (kind && strcmp(kind, "schedule_time_value") == 0) {
        value = json_object_get((json_t *)value, "value");
        if (!json_is_object(value)) return 0;
    }
    minute = json_object_get((json_t *)value, "minute_of_day");
    schedule_value = json_object_get((json_t *)value, "value");
    if (!json_is_integer(minute) || json_integer_value(minute) < 0 ||
        json_integer_value(minute) > 1439) {
        fprintf(stderr, "schedule minute invalid: integer=%d\\n", json_is_integer(minute));
        return 0;
    }
    if (!json_schedule_primitive(schedule_value, &time_value->Value)) {
        const char *value_kind = json_is_object(schedule_value)
            ? json_string_value(json_object_get(schedule_value, "kind")) : NULL;
        fprintf(stderr, "schedule primitive invalid: kind=%s\\n",
            value_kind ? value_kind : "(null)");
        return 0;
    }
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
    const json_t *value, BACNET_CALENDAR_ENTRY *entry);

/* Wire Schedule path keeps Time's seconds/hundredths; never route it through minute-only values. */
static int json_schedule_application_value(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    BACNET_APPLICATION_DATA_VALUE app = { 0 };
    const char *kind;
    json_t *payload;
    json_int_t integer;
    uint8_t encoded[MAX_APDU];
    int length;
    if (!json_is_object(value) || !buffer || capacity == 0u) return -1;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    payload = json_object_get((json_t *)value, "value");
    if (!kind) return -1;
    if (strcmp(kind, "null") == 0 && json_is_null(payload)) {
        app.tag = BACNET_APPLICATION_TAG_NULL;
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
    } else if (strcmp(kind, "string") == 0 && json_is_string(payload)) {
        const char *text = json_string_value(payload);
        size_t text_length = json_string_length(payload);
        if (text_length > 4096u || memchr(text, '\0', text_length) != NULL ||
            !characterstring_init(&app.type.Character_String,
                CHARACTER_UTF8, text, text_length)) return -1;
        app.tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
    } else {
        return -1;
    }
    length = bacapp_encode_application_data(encoded, &app);
    if (length <= 0 || (size_t)length > capacity ||
        (size_t)length > sizeof(encoded)) return -1;
    memcpy(buffer, encoded, (size_t)length);
    return length;
}

static int json_schedule_wire_time_value_encode(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    json_t *payload;
    json_t *time_json;
    json_t *schedule_value;
    const char *kind;
    BACNET_TIME time = { 0 };
    int time_length;
    int value_length;
    if (!json_is_object(value) || !buffer || capacity == 0u) return -1;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    if (!kind || strcmp(kind, "schedule_wire_time_value") != 0) return -1;
    payload = json_object_get((json_t *)value, "value");
    time_json = json_is_object(payload)
        ? json_object_get(payload, "time") : NULL;
    schedule_value = json_is_object(payload)
        ? json_object_get(payload, "value") : NULL;
    if (!json_time(time_json, &time)) return -1;
    {
        int unspecified = time.hour == 255u && time.min == 255u &&
            time.sec == 255u && time.hundredths == 255u;
        if (!unspecified && (time.hour > 23u || time.min > 59u ||
            time.sec > 59u || time.hundredths > 99u)) return -1;
    }
    time_length = bacnet_time_application_encode(
        buffer, (uint32_t)capacity, &time);
    if (time_length <= 0 || (size_t)time_length > capacity) return -1;
    value_length = json_schedule_application_value(
        schedule_value, buffer + time_length, capacity - (size_t)time_length);
    if (value_length <= 0 || (size_t)value_length > capacity - (size_t)time_length)
        return -1;
    return time_length + value_length;
}

static int json_schedule_any_time_value_encode(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    const char *kind = json_is_object(value)
        ? json_string_value(json_object_get((json_t *)value, "kind")) : NULL;
    if (kind && strcmp(kind, "schedule_wire_time_value") == 0) {
        return json_schedule_wire_time_value_encode(value, buffer, capacity);
    }
    {
        BACNET_TIME_VALUE time_value = { 0 };
        int length;
        if (!json_schedule_time_value(value, &time_value)) return -1;
        length = bacnet_time_value_encode(buffer, &time_value);
        return length > 0 && (size_t)length <= capacity ? length : -1;
    }
}

static int json_weekly_schedule_wire_encode(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    size_t day_index;
    size_t used = 0u;
    if (!json_is_array(value) ||
        json_array_size(value) != BACNET_WEEKLY_SCHEDULE_SIZE ||
        !buffer || capacity == 0u) return -1;
    for (day_index = 0; day_index < BACNET_WEEKLY_SCHEDULE_SIZE; ++day_index) {
        json_t *entries = json_array_get((json_t *)value, day_index);
        size_t entry_index;
        int length;
        if (!json_is_array(entries) ||
            json_array_size(entries) > BACNET_DAILY_SCHEDULE_TIME_VALUES_SIZE)
            return -1;
        if (used >= capacity) return -1;
        length = encode_opening_tag(buffer + used, 0u);
        if (length <= 0 || (size_t)length > capacity - used) return -1;
        used += (size_t)length;
        for (entry_index = 0; entry_index < json_array_size(entries); ++entry_index) {
            length = json_schedule_any_time_value_encode(
                json_array_get(entries, entry_index), buffer + used, capacity - used);
            if (length <= 0 || (size_t)length > capacity - used) return -1;
            used += (size_t)length;
        }
        length = encode_closing_tag(buffer + used, 0u);
        if (length <= 0 || (size_t)length > capacity - used) return -1;
        used += (size_t)length;
    }
    return used <= (size_t)INT_MAX ? (int)used : -1;
}

static int json_schedule_wire_exception_encode(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    json_t *dates;
    json_t *daily;
    json_t *entries;
    json_t *priority_value;
    json_int_t priority;
    size_t date_index;
    size_t used = 0u;
    if (!json_is_object(value) || !buffer || capacity == 0u) return -1;
    dates = json_object_get((json_t *)value, "dates");
    daily = json_object_get((json_t *)value, "daily_program");
    entries = json_is_object(daily)
        ? json_object_get(daily, "entries") : NULL;
    priority_value = json_object_get((json_t *)value, "event_priority");
    if (!json_is_array(dates) || json_array_size(dates) == 0u ||
        json_array_size(dates) > 256u || !json_is_array(entries) ||
        json_array_size(entries) > BACNET_DAILY_SCHEDULE_TIME_VALUES_SIZE ||
        !json_is_integer(priority_value)) return -1;
    priority = json_integer_value(priority_value);
    if (priority < 1 || priority > 16) return -1;
    for (date_index = 0; date_index < json_array_size(dates); ++date_index) {
        json_t *date = json_array_get(dates, date_index);
        const char *date_kind = json_is_object(date)
            ? json_string_value(json_object_get(date, "kind")) : NULL;
        int length;
        size_t entry_index;
        if (!date_kind || used >= capacity) return -1;
        if (strcmp(date_kind, "calendar_entry") == 0) {
            BACNET_CALENDAR_ENTRY entry = { 0 };
            if (!json_calendar_entry(json_object_get(date, "entry"), &entry))
                return -1;
            length = encode_opening_tag(buffer + used, 0u);
            if (length <= 0 || (size_t)length > capacity - used) return -1;
            used += (size_t)length;
            {
                uint8_t encoded_entry[MAX_APDU];
                length = bacnet_calendar_entry_encode(encoded_entry, &entry);
                if (length <= 0 || (size_t)length > capacity - used ||
                    (size_t)length > sizeof(encoded_entry)) return -1;
                memcpy(buffer + used, encoded_entry, (size_t)length);
                used += (size_t)length;
            }
            length = encode_closing_tag(buffer + used, 0u);
            if (length <= 0 || (size_t)length > capacity - used) return -1;
            used += (size_t)length;
        } else if (strcmp(date_kind, "calendar_reference") == 0) {
            json_t *instance = json_object_get(date, "instance");
            if (!json_is_integer(instance) || json_integer_value(instance) < 0 ||
                json_integer_value(instance) > 4194303) return -1;
            {
                uint8_t encoded_reference[8];
                length = encode_context_object_id(encoded_reference, 1u,
                    OBJECT_CALENDAR, (uint32_t)json_integer_value(instance));
                if (length <= 0 || (size_t)length > capacity - used ||
                    (size_t)length > sizeof(encoded_reference)) return -1;
                memcpy(buffer + used, encoded_reference, (size_t)length);
                used += (size_t)length;
            }
        } else {
            return -1;
        }
        if (used >= capacity) return -1;
        length = encode_opening_tag(buffer + used, 2u);
        if (length <= 0 || (size_t)length > capacity - used) return -1;
        used += (size_t)length;
        for (entry_index = 0; entry_index < json_array_size(entries); ++entry_index) {
            length = json_schedule_any_time_value_encode(
                json_array_get(entries, entry_index), buffer + used, capacity - used);
            if (length <= 0 || (size_t)length > capacity - used) return -1;
            used += (size_t)length;
        }
        length = encode_closing_tag(buffer + used, 2u);
        if (length <= 0 || (size_t)length > capacity - used) return -1;
        used += (size_t)length;
        {
            uint8_t encoded_priority[8];
            length = encode_context_unsigned(
                encoded_priority, 3u, (uint32_t)priority);
            if (length <= 0 || (size_t)length > capacity - used ||
                (size_t)length > sizeof(encoded_priority)) return -1;
            memcpy(buffer + used, encoded_priority, (size_t)length);
            used += (size_t)length;
        }
    }
    return used <= (size_t)INT_MAX ? (int)used : -1;
}

static int json_schedule_exception_encode(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    json_t *dates;
    json_t *daily;
    json_t *entries;
    json_t *priority_value;
    json_int_t priority;
    size_t date_index, used = 0;
    if (!json_is_object(value)) return -1;
    dates = json_object_get((json_t *)value, "dates");
    daily = json_object_get((json_t *)value, "daily_program");
    entries = json_is_object(daily)
        ? json_object_get(daily, "entries") : NULL;
    priority_value = json_object_get((json_t *)value, "event_priority");
    if (!json_is_array(dates) || json_array_size(dates) == 0 ||
        json_array_size(dates) > 256u || !json_is_array(entries) ||
        json_array_size(entries) > BACNET_DAILY_SCHEDULE_TIME_VALUES_SIZE ||
        !json_is_integer(priority_value)) return -1;
    priority = json_integer_value(priority_value);
    if (priority < 1 || priority > 16) return -1;
    for (date_index = 0; date_index < json_array_size(dates); ++date_index) {
        json_t *date = json_array_get(dates, date_index);
        const char *date_kind = json_is_object(date)
            ? json_string_value(json_object_get(date, "kind")) : NULL;
        BACNET_SPECIAL_EVENT *special = calloc(1u, sizeof(*special));
        BACNET_APPLICATION_DATA_VALUE *app = calloc(1u, sizeof(*app));
        uint8_t encoded[MAX_APDU];
        size_t entry_index;
        int length;
        if (!app || !special) {
            free(app);
            free(special);
            return -1;
        }
        if (!date_kind) {
            free(app);
            free(special);
            return -1;
        }
        if (strcmp(date_kind, "calendar_entry") == 0) {
            if (!json_calendar_entry(json_object_get(date, "entry"),
                    &special->period.calendarEntry)) {
                free(app);
                free(special);
                return -1;
            }
            special->periodTag = BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY;
        } else if (strcmp(date_kind, "calendar_reference") == 0) {
            json_t *instance = json_object_get(date, "instance");
            if (!json_is_integer(instance) || json_integer_value(instance) < 0 ||
                json_integer_value(instance) > 4194303) {
                free(app);
                free(special);
                return -1;
            }
            special->periodTag = BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE;
            special->period.calendarReference.type = OBJECT_CALENDAR;
            special->period.calendarReference.instance =
                (uint32_t)json_integer_value(instance);
        } else {
            free(app);
            free(special);
            return -1;
        }
        special->timeValues.TV_Count = (uint16_t)json_array_size(entries);
        for (entry_index = 0; entry_index < json_array_size(entries); ++entry_index) {
            if (!json_schedule_time_value(
                    json_array_get(entries, entry_index),
                    &special->timeValues.Time_Values[entry_index])) {
                free(app);
                free(special);
                return -1;
            }
        }
        special->priority = (uint8_t)priority;
        app->tag = BACNET_APPLICATION_TAG_SPECIAL_EVENT;
        app->type.Special_Event = *special;
        length = bacapp_encode_application_data(encoded, app);
        free(app);
        free(special);
        if (length <= 0 || (size_t)length > capacity - used ||
            (size_t)length > sizeof(encoded)) return -1;
        memcpy(buffer + used, encoded, (size_t)length);
        used += (size_t)length;
    }
    return used <= (size_t)INT_MAX ? (int)used : -1;
}

static int json_schedule_object_property_reference(
    const json_t *value, BACNET_DEVICE_OBJECT_PROPERTY_REFERENCE *reference)
{
    json_t *object_type;
    json_t *instance;
    json_t *property;
    json_t *array_index;
    if (!json_is_object(value)) return 0;
    object_type = json_object_get((json_t *)value, "object_type");
    instance = json_object_get((json_t *)value, "object_instance");
    property = json_object_get((json_t *)value, "property_id");
    array_index = json_object_get((json_t *)value, "array_index");
    if (!json_is_integer(object_type) ||
        !json_is_integer(instance) || !json_is_integer(property) ||
        json_integer_value(object_type) < 0 || json_integer_value(object_type) > 1023 ||
        json_integer_value(instance) < 0 || json_integer_value(instance) > 4194303 ||
        json_integer_value(property) < 0 || json_integer_value(property) > UINT32_MAX)
        return 0;
    reference->objectIdentifier.type = (BACNET_OBJECT_TYPE)json_integer_value(object_type);
    reference->objectIdentifier.instance = (uint32_t)json_integer_value(instance);
    reference->propertyIdentifier = (BACNET_PROPERTY_ID)json_integer_value(property);
    reference->arrayIndex = BACNET_ARRAY_ALL;
    if (json_is_integer(array_index)) {
        if (json_integer_value(array_index) < 0 ||
            (uint64_t)json_integer_value(array_index) > UINT32_MAX) return 0;
        reference->arrayIndex = (BACNET_UNSIGNED_INTEGER)json_integer_value(array_index);
    } else if (!json_is_null(array_index)) {
        return 0;
    }
    /* The schedule target is local to this Device; a non-Device sentinel
     * suppresses the optional device-identifier field on the wire. */
    reference->deviceIdentifier.type = OBJECT_ANALOG_INPUT;
    reference->deviceIdentifier.instance = 0;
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

static int hex_nibble(char value)
{
    if (value >= '0' && value <= '9') return value - '0';
    if (value >= 'a' && value <= 'f') return value - 'a' + 10;
    if (value >= 'A' && value <= 'F') return value - 'A' + 10;
    return -1;
}

/* Rust owns Schedule/Calendar ASN.1 semantics. The worker accepts a bounded
 * pre-encoded property payload and only copies it into the BACnet APDU path. */
static int json_encoded_property(
    const json_t *payload, uint8_t *buffer, size_t capacity)
{
    const char *hex;
    size_t length, i;
    if (!json_is_string(payload) || !buffer) return -1;
    hex = json_string_value(payload);
    length = json_string_length(payload);
    if (length == 0u || (length & 1u) != 0u || length / 2u > capacity ||
        length / 2u > 65536u) return -1;
    for (i = 0; i < length; i += 2u) {
        int high = hex_nibble(hex[i]);
        int low = hex_nibble(hex[i + 1u]);
        if (high < 0 || low < 0) return -1;
        buffer[i / 2u] = (uint8_t)((high << 4) | low);
    }
    return length / 2u <= (size_t)INT_MAX ? (int)(length / 2u) : -1;
}

static int server_encode_read_value_inner(
    const json_t *value, uint8_t *buffer, size_t capacity,
    BACNET_APPLICATION_DATA_VALUE *app)
{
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
    if (strcmp(kind, "bacnet_encoded_property") == 0) {
        return json_encoded_property(payload, buffer, capacity);
    }
    if (strcmp(kind, "null") == 0) {
        app->tag = BACNET_APPLICATION_TAG_NULL;
    } else if (strcmp(kind, "weekly_schedule") == 0 && json_is_array(payload)) {
        int wire_length = json_weekly_schedule_wire_encode(
            payload, buffer, capacity);
        if (wire_length > 0) return wire_length;
        BACNET_WEEKLY_SCHEDULE *weekly = calloc(1u, sizeof(*weekly));
        int weekly_status;
        if (!weekly) return -1;
        weekly_status = json_weekly_schedule(payload, weekly);
        if (weekly_status <= 0) {
            free(weekly);
            return -1;
        }
        length = bacnet_weeklyschedule_encode(buffer, weekly);
        free(weekly);
        return length > 0 && (size_t)length <= capacity ? length : -1;
    } else if (strcmp(kind, "array") == 0 && json_is_array(payload)) {
        for (i = 0; i < json_array_size(payload); ++i) {
            int item_length = avic_bacnet_server_encode_read_value(
                json_array_get(payload, i), buffer + used, capacity - used);
            if (item_length <= 0 || (size_t)item_length > capacity - used)
                return -1;
            used += (size_t)item_length;
        }
        return used <= (size_t)INT_MAX ? (int)used : -1;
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
        app->tag = BACNET_APPLICATION_TAG_BIT_STRING;
        app->type.Bit_String = bits;
    } else if (strcmp(kind, "boolean") == 0 && json_is_boolean(payload)) {
        app->tag = BACNET_APPLICATION_TAG_BOOLEAN;
        app->type.Boolean = json_is_true(payload);
    } else if (strcmp(kind, "unsigned") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return -1;
        app->tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        app->type.Unsigned_Int = (BACNET_UNSIGNED_INTEGER)integer;
    } else if (strcmp(kind, "signed") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < INT32_MIN || integer > INT32_MAX) return -1;
        app->tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        app->type.Signed_Int = (int32_t)integer;
    } else if (strcmp(kind, "real") == 0 && json_is_number(payload)) {
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX) return -1;
        app->tag = BACNET_APPLICATION_TAG_REAL;
        app->type.Real = (float)number;
    } else if (strcmp(kind, "enumerated") == 0 && json_is_integer(payload)) {
        integer = json_integer_value(payload);
        if (integer < 0 || (uint64_t)integer > UINT32_MAX) return -1;
        app->tag = BACNET_APPLICATION_TAG_ENUMERATED;
        app->type.Enumerated = (uint32_t)integer;
    } else if (strcmp(kind, "character_string") == 0 && json_is_string(payload)) {
        const char *text = json_string_value(payload);
        size_t text_length = json_string_length(payload);
        if (text_length > 4096u || memchr(text, '\0', text_length) != NULL ||
            !characterstring_init(&app->type.Character_String,
                CHARACTER_UTF8, text, text_length)) return -1;
        app->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
    } else if (strcmp(kind, "object_identifier") == 0 && json_is_object(payload)) {
        json_t *object_type = json_object_get(payload, "object_type");
        json_t *instance = json_object_get(payload, "instance");
        if (!json_is_integer(object_type) || !json_is_integer(instance) ||
            json_integer_value(object_type) < 0 || json_integer_value(object_type) > 1023 ||
            json_integer_value(instance) < 0 || json_integer_value(instance) > 4194303)
            return -1;
        app->tag = BACNET_APPLICATION_TAG_OBJECT_ID;
        app->type.Object_Id.type = (BACNET_OBJECT_TYPE)json_integer_value(object_type);
        app->type.Object_Id.instance = (uint32_t)json_integer_value(instance);
    } else if (strcmp(kind, "date_time") == 0 && json_is_object(payload)) {
        json_t *date = json_object_get(payload, "date");
        json_t *time = json_object_get(payload, "time");
        if (!json_date(date, &app->type.Date_Time.date) ||
            !json_time(time, &app->type.Date_Time.time)) return -1;
        app->tag = BACNET_APPLICATION_TAG_DATETIME;
    } else if (strcmp(kind, "calendar_entry") == 0) {
        if (!json_calendar_entry(payload, &app->type.Calendar_Entry)) return -1;
        app->tag = BACNET_APPLICATION_TAG_CALENDAR_ENTRY;
    } else if (strcmp(kind, "schedule_date_range") == 0 && json_is_object(payload)) {
        json_t *start = json_object_get(payload, "start");
        json_t *end = json_object_get(payload, "end");
        if (!json_schedule_date(start, &app->type.Date_Range.startdate) ||
            !json_schedule_date(end, &app->type.Date_Range.enddate)) return -1;
        app->tag = BACNET_APPLICATION_TAG_DATERANGE;
    } else if (strcmp(kind, "schedule_wire_time_value") == 0 &&
        json_is_object(payload)) {
        return json_schedule_wire_time_value_encode(value, buffer, capacity);
    } else if (strcmp(kind, "schedule_time_value") == 0 && json_is_object(payload)) {
        BACNET_TIME_VALUE time_value = { 0 };
        int encoded_length;
        if (!json_schedule_time_value(payload, &time_value)) return -1;
        encoded_length = bacnet_time_value_encode(buffer, &time_value);
        return encoded_length > 0 && (size_t)encoded_length <= capacity
            ? encoded_length : -1;
    } else if (strcmp(kind, "schedule_wire_exception") == 0 &&
        json_is_object(payload)) {
        return json_schedule_wire_exception_encode(payload, buffer, capacity);
    } else if (strcmp(kind, "schedule_exception") == 0 && json_is_object(payload)) {
        return json_schedule_exception_encode(payload, buffer, capacity);
    } else if (strcmp(kind, "schedule_object_property_reference") == 0 &&
        json_is_object(payload)) {
        if (!json_schedule_object_property_reference(
                payload, &app->type.Device_Object_Property_Reference)) return -1;
        app->tag = BACNET_APPLICATION_TAG_DEVICE_OBJECT_PROPERTY_REFERENCE;
    } else if (strcmp(kind, "schedule_value") == 0) {
        const char *schedule_kind = json_is_object(payload)
            ? json_string_value(json_object_get(payload, "kind")) : NULL;
        json_t *schedule_payload = json_is_object(payload)
            ? json_object_get(payload, "value") : NULL;
        if (schedule_kind && strcmp(schedule_kind, "string") == 0 &&
            json_is_string(schedule_payload)) {
            const char *text = json_string_value(schedule_payload);
            size_t text_length = json_string_length(schedule_payload);
            if (text_length > 4096u || memchr(text, '\0', text_length) != NULL ||
                !characterstring_init(&app->type.Character_String,
                    CHARACTER_UTF8, text, text_length)) return -1;
            app->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
            {
                uint8_t encoded[MAX_APDU];
                int encoded_length = bacapp_encode_application_data(encoded, app);
                if (encoded_length <= 0 ||
                    (size_t)encoded_length > capacity ||
                    (size_t)encoded_length > sizeof(encoded)) return -1;
                memcpy(buffer, encoded, (size_t)encoded_length);
                return encoded_length;
            }
        }
        BACNET_PRIMITIVE_DATA_VALUE primitive = { 0 };
        if (!json_schedule_primitive(payload, &primitive)) return -1;
        app->tag = primitive.tag;
        switch (primitive.tag) {
            case BACNET_APPLICATION_TAG_NULL:
                break;
            case BACNET_APPLICATION_TAG_BOOLEAN:
                app->type.Boolean = primitive.type.Boolean;
                break;
            case BACNET_APPLICATION_TAG_UNSIGNED_INT:
                app->type.Unsigned_Int = primitive.type.Unsigned_Int;
                break;
            case BACNET_APPLICATION_TAG_SIGNED_INT:
                app->type.Signed_Int = primitive.type.Signed_Int;
                break;
            case BACNET_APPLICATION_TAG_REAL:
                app->type.Real = primitive.type.Real;
                break;
            case BACNET_APPLICATION_TAG_ENUMERATED:
                app->type.Enumerated = primitive.type.Enumerated;
                break;
            case BACNET_APPLICATION_TAG_CHARACTER_STRING:
                app->type.Character_String = primitive.type.Character_String;
                break;
            default:
                return -1;
        }
    } else {
        return -1;
    }

    {
        uint8_t encoded[MAX_APDU];
        length = bacapp_encode_application_data(encoded, app);
        if (length <= 0 || (size_t)length > capacity ||
            (size_t)length > sizeof(encoded)) return -1;
        memcpy(buffer, encoded, (size_t)length);
    }
    return length;
}

 
int avic_bacnet_server_encode_read_value(
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    BACNET_APPLICATION_DATA_VALUE *app;
    int result;
    if (!value || !buffer || capacity == 0u) return -1;
    app = calloc(1u, sizeof(*app));
    if (!app) return -1;
    result = server_encode_read_value_inner(value, buffer, capacity, app);
    free(app);
    return result;
}

/* Niagara BEnum values are BACnetUnsigned on Multi-State Output/Value
 * Present_Value. Keep the engineering representation as enumerated and
 * translate only at this protocol boundary. */
int avic_bacnet_server_encode_point_write_value(
    uint32_t object_type, uint32_t property_id,
    const json_t *value, uint8_t *buffer, size_t capacity)
{
    const json_t *kind;
    json_t *wire_value;
    int result;

    if (!value || !json_is_object(value)) return -1;
    kind = json_object_get((json_t *)value, "kind");
    if (property_id != PROP_PRESENT_VALUE ||
        (object_type != OBJECT_MULTI_STATE_OUTPUT &&
         object_type != OBJECT_MULTI_STATE_VALUE) ||
        !json_is_string(kind) ||
        strcmp(json_string_value(kind), "enumerated") != 0) {
        return avic_bacnet_server_encode_read_value(value, buffer, capacity);
    }

    wire_value = json_pack("{s:s,s:O}",
        "kind", "unsigned", "value",
        json_object_get((json_t *)value, "value"));
    if (!wire_value) return -1;
    result = avic_bacnet_server_encode_read_value(
        wire_value, buffer, capacity);
    json_decref(wire_value);
    return result;
}
