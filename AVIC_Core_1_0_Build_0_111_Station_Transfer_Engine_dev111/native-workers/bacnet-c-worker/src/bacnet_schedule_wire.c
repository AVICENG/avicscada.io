#include "bacnet_schedule_wire.h"

#include <limits.h>

#include "bacnet/bacapp.h"
#include "bacnet/bacdcode.h"
#include "value_codec.h"

#define AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES 65536u
#define AVIC_BACNET_SCHEDULE_WIRE_MAX_TIME_VALUES 512u

static const char *schedule_value_type(uint8_t tag)
{
    switch (tag) {
        case BACNET_APPLICATION_TAG_NULL: return "null";
        case BACNET_APPLICATION_TAG_BOOLEAN: return "boolean";
        case BACNET_APPLICATION_TAG_UNSIGNED_INT: return "unsigned";
        case BACNET_APPLICATION_TAG_SIGNED_INT: return "signed";
        case BACNET_APPLICATION_TAG_REAL: return "real";
        case BACNET_APPLICATION_TAG_DOUBLE: return "double";
        case BACNET_APPLICATION_TAG_OCTET_STRING: return "octet_string";
        case BACNET_APPLICATION_TAG_CHARACTER_STRING: return "character_string";
        case BACNET_APPLICATION_TAG_BIT_STRING: return "bit_string";
        case BACNET_APPLICATION_TAG_ENUMERATED: return "enumerated";
        case BACNET_APPLICATION_TAG_DATE: return "date";
        case BACNET_APPLICATION_TAG_TIME: return "time";
        case BACNET_APPLICATION_TAG_OBJECT_ID: return "object_identifier";
        default: return NULL;
    }
}

static int valid_schedule_time(const BACNET_TIME *time, int *unspecified)
{
    if (!time || !unspecified) return 0;
    *unspecified = time->hour == 255u && time->min == 255u &&
        time->sec == 255u && time->hundredths == 255u;
    if (*unspecified) return 1;
    return time->hour <= 23u && time->min <= 59u &&
        time->sec <= 59u && time->hundredths <= 99u;
}

static json_t *decode_daily_schedule(
    const uint8_t *raw,
    size_t raw_length,
    size_t *consumed,
    int day_index,
    size_t *total_time_values,
    int *schedule_tag)
{
    size_t offset = 0u;
    int tag_length = 0;
    int closed = 0;
    json_t *values = NULL;
    json_t *day = NULL;

    if (!raw || !consumed || !total_time_values || !schedule_tag ||
        raw_length > UINT32_MAX ||
        !bacnet_is_opening_tag_number(raw, (uint32_t)raw_length, 0u,
            &tag_length) || tag_length <= 0 ||
        (size_t)tag_length > raw_length) {
        return NULL;
    }
    offset = (size_t)tag_length;
    values = json_array();
    if (!values) return NULL;

    while (offset < raw_length) {
        if (bacnet_is_closing_tag_number(raw + offset,
                (uint32_t)(raw_length - offset), 0u, &tag_length)) {
            if (tag_length <= 0) break;
            offset += (size_t)tag_length;
            closed = 1;
            break;
        }

        BACNET_TIME time = { 0 };
        BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
        int time_length = bacnet_time_application_decode(
            raw + offset, (uint32_t)(raw_length - offset), &time);
        int unspecified = 0;
        if (time_length <= 0 || !valid_schedule_time(&time, &unspecified)) {
            json_decref(values);
            return NULL;
        }
        offset += (size_t)time_length;

        int value_length = bacapp_decode_application_data(
            raw + offset, (uint32_t)(raw_length - offset), &decoded);
        if (value_length <= 0 || decoded.context_specific ||
            (size_t)value_length > raw_length - offset) {
            json_decref(values);
            return NULL;
        }
        if (!schedule_value_type(decoded.tag)) {
            json_decref(values);
            return NULL;
        }
        if (decoded.tag != BACNET_APPLICATION_TAG_NULL) {
            if (*schedule_tag < 0) {
                *schedule_tag = (int)decoded.tag;
            } else if (*schedule_tag != (int)decoded.tag) {
                json_decref(values);
                return NULL;
            }
        }

        json_t *typed_value = avic_bacnet_decode_application_value(
            raw + offset, (size_t)value_length);
        json_t *time_json = json_pack(
            "{s:i,s:i,s:i,s:i,s:b}",
            "hour", (int)time.hour,
            "minute", (int)time.min,
            "second", (int)time.sec,
            "hundredths", (int)time.hundredths,
            "unspecified", unspecified);
        json_t *entry = json_object();
        if (!typed_value || !time_json || !entry ||
            json_object_set_new(entry, "time", time_json) != 0) {
            if (typed_value) json_decref(typed_value);
            if (time_json) json_decref(time_json);
            if (entry) json_decref(entry);
            json_decref(values);
            return NULL;
        }
        if (json_object_set_new(entry, "typed_value", typed_value) != 0 ||
            json_array_append_new(values, entry) != 0) {
            json_decref(entry);
            json_decref(values);
            return NULL;
        }

        offset += (size_t)value_length;
        ++(*total_time_values);
        if (*total_time_values > AVIC_BACNET_SCHEDULE_WIRE_MAX_TIME_VALUES) {
            json_decref(values);
            return NULL;
        }
    }

    if (!closed) {
        json_decref(values);
        return NULL;
    }
    day = json_pack("{s:i}", "day_index", day_index);
    if (!day || json_object_set_new(day, "time_values", values) != 0) {
        if (day) json_decref(day);
        else json_decref(values);
        return NULL;
    }
    *consumed = offset;
    return day;
}

json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw, size_t raw_length)
{
    if (!raw || raw_length == 0u ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX) {
        return NULL;
    }

    json_t *days = json_array();
    if (!days) return NULL;
    size_t offset = 0u;
    size_t total_time_values = 0u;
    int schedule_tag = -1;

    for (int day_index = 0; day_index < 7; ++day_index) {
        size_t day_length = 0u;
        json_t *day = decode_daily_schedule(
            raw + offset, raw_length - offset, &day_length,
            day_index, &total_time_values, &schedule_tag);
        if (!day || day_length == 0u ||
            json_array_append_new(days, day) != 0) {
            if (day) json_decref(day);
            json_decref(days);
            return NULL;
        }
        offset += day_length;
    }

    if (offset != raw_length) {
        json_decref(days);
        return NULL;
    }

    json_t *result = json_object();
    if (!result ||
        json_object_set_new(result, "days", days) != 0 ||
        json_object_set_new(result, "day_count", json_integer(7)) != 0 ||
        json_object_set_new(result, "time_value_count",
            json_integer((json_int_t)total_time_values)) != 0 ||
        json_object_set_new(result, "value_type",
            json_string(schedule_tag < 0 ? "unspecified" :
                schedule_value_type((uint8_t)schedule_tag))) != 0) {
        if (result) json_decref(result);
        else json_decref(days);
        return NULL;
    }
    if (schedule_tag < 0) {
        if (json_object_set_new(result, "value_tag", json_null()) != 0) {
            json_decref(result);
            return NULL;
        }
    } else if (json_object_set_new(result, "value_tag",
            json_integer(schedule_tag)) != 0) {
        json_decref(result);
        return NULL;
    }
    return result;
}
