#include "bacnet_schedule_wire.h"

#include <limits.h>
#include <string.h>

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
        const char *value_type = schedule_value_type(decoded.tag);
        if (!value_type) {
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
        if (!typed_value) {
            json_decref(values);
            return NULL;
        }

        json_t *time_json = json_pack(
            "{s:i,s:i,s:i,s:i,s:b}",
            "hour", (int)time.hour,
            "minute", (int)time.min,
            "second", (int)time.sec,
            "hundredths", (int)time.hundredths,
            "unspecified", unspecified);
        json_t *entry = json_pack("{s:o,s:o}",
            "time", time_json,
            "typed_value", typed_value);
        if (!entry || json_array_append_new(values, entry) != 0) {
            if (entry) json_decref(entry);
            else {
                if (time_json) json_decref(time_json);
                if (typed_value) json_decref(typed_value);
            }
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

    if (!bacnet_is_closing_tag_number(raw + offset, 0u, 0u, &tag_length)) {
        /* The closing tag is checked against the remaining input below. */
        json_decref(values);
        return NULL;
    }
    (void)day_index;
    (void)value_type;
    return NULL;
}

json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw, size_t raw_length)
{
    (void)raw;
    (void)raw_length;
    return NULL;
}
