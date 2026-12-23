#include "value_codec.h"

#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>

#include "bacnet/bacapp.h"
#include "bacnet/calendar_entry.h"
#include "bacnet/bacstr.h"

#define MAX_VALUE_BYTES 4096u

static void bytes_to_hex(const uint8_t *bytes, size_t length, char *out)
{
    static const char digits[] = "0123456789abcdef";
    for (size_t i = 0; i < length; ++i) {
        out[i * 2u] = digits[(bytes[i] >> 4) & 0x0fu];
        out[i * 2u + 1u] = digits[bytes[i] & 0x0fu];
    }
    out[length * 2u] = '\0';
}

static json_t *typed_value(const char *type, json_t *value,
                           const uint8_t *raw, size_t raw_length)
{
    if (!type || !value || raw_length > MAX_VALUE_BYTES) {
        if (value) json_decref(value);
        return NULL;
    }
    char hex[MAX_VALUE_BYTES * 2u + 1u];
    bytes_to_hex(raw, raw_length, hex);
    json_t *result = json_object();
    if (!result) {
        json_decref(value);
        return NULL;
    }
    if (json_object_set_new(result, "value_type", json_string(type)) != 0 ||
        json_object_set_new(result, "value", value) != 0 ||
        json_object_set_new(result, "raw_hex", json_string(hex)) != 0) {
        json_decref(result);
        return NULL;
    }
    return result;
}

static json_t *schedule_primitive_value(const BACNET_PRIMITIVE_DATA_VALUE *value)
{
    if (!value) return NULL;
    json_t *result = json_object();
    if (!result) return NULL;
    const char *type = NULL;
    json_t *item = NULL;
    switch (value->tag) {
        case BACNET_APPLICATION_TAG_NULL:
            type = "null"; item = json_null(); break;
        case BACNET_APPLICATION_TAG_BOOLEAN:
            type = "boolean"; item = json_boolean(value->type.Boolean); break;
        case BACNET_APPLICATION_TAG_UNSIGNED_INT:
            type = "unsigned";
            if (value->type.Unsigned_Int > (BACNET_UNSIGNED_INTEGER)INT64_MAX) {
                json_decref(result); return NULL;
            }
            item = json_integer((json_int_t)value->type.Unsigned_Int); break;
#if BACNET_USE_SIGNED
        case BACNET_APPLICATION_TAG_SIGNED_INT:
            type = "signed"; item = json_integer(value->type.Signed_Int); break;
#endif
        case BACNET_APPLICATION_TAG_REAL:
            if (!isfinite(value->type.Real)) { json_decref(result); return NULL; }
            type = "real"; item = json_real((double)value->type.Real); break;
#if BACNET_USE_DOUBLE
        case BACNET_APPLICATION_TAG_DOUBLE:
            if (!isfinite(value->type.Double)) { json_decref(result); return NULL; }
            type = "double"; item = json_real(value->type.Double); break;
#endif
        case BACNET_APPLICATION_TAG_ENUMERATED:
            type = "enumerated";
            item = json_integer((json_int_t)value->type.Enumerated); break;
        case BACNET_APPLICATION_TAG_CHARACTER_STRING: {
            char *utf8 = characterstring_utf8_strdup(
                &value->type.Character_String);
            if (!utf8) { json_decref(result); return NULL; }
            type = "character_string";
            item = json_string(utf8);
            free(utf8);
            break;
        }
        default:
            json_decref(result); return NULL;
    }
    if (!item || json_object_set_new(result, "value_type", json_string(type)) != 0 ||
        json_object_set_new(result, "value", item) != 0) {
        if (item) json_decref(item);
        json_decref(result);
        return NULL;
    }
    return result;
}

static json_t *schedule_time_values(const BACNET_DAILY_SCHEDULE *day)
{
    if (!day || day->TV_Count > BACNET_DAILY_SCHEDULE_TIME_VALUES_SIZE) return NULL;
    json_t *values = json_array();
    if (!values) return NULL;
    for (uint16_t i = 0; i < day->TV_Count; ++i) {
        const BACNET_TIME_VALUE *entry = &day->Time_Values[i];
        if (entry->Time.hour > 23u || entry->Time.min > 59u ||
            entry->Time.sec > 59u || entry->Time.hundredths > 99u) {
            json_decref(values); return NULL;
        }
        json_t *value = schedule_primitive_value(&entry->Value);
        json_t *row = json_pack("{s:{s:i,s:i,s:i,s:i},s:o}",
            "time", "hour", (int)entry->Time.hour,
            "minute", (int)entry->Time.min, "second", (int)entry->Time.sec,
            "hundredths", (int)entry->Time.hundredths, "value", value);
        if (!row || json_array_append_new(values, row) != 0) {
            if (row) json_decref(row);
            json_decref(values); return NULL;
        }
    }
    return values;
}

static json_t *schedule_calendar_entry(const BACNET_CALENDAR_ENTRY *entry)
{
    if (!entry) return NULL;
    switch (entry->tag) {
        case BACNET_CALENDAR_DATE:
            return json_pack("{s:s,s:{s:i,s:i,s:i,s:i}}",
                "kind", "date", "value",
                "year", (int)entry->type.Date.year,
                "month", (int)entry->type.Date.month,
                "day", (int)entry->type.Date.day,
                "weekday", (int)entry->type.Date.wday);
        case BACNET_CALENDAR_DATE_RANGE:
            return json_pack("{s:s,s:{s:{s:i,s:i,s:i,s:i},s:{s:i,s:i,s:i,s:i}}}",
                "kind", "date_range", "value",
                "start", "year", (int)entry->type.DateRange.startdate.year,
                "month", (int)entry->type.DateRange.startdate.month,
                "day", (int)entry->type.DateRange.startdate.day,
                "weekday", (int)entry->type.DateRange.startdate.wday,
                "end", "year", (int)entry->type.DateRange.enddate.year,
                "month", (int)entry->type.DateRange.enddate.month,
                "day", (int)entry->type.DateRange.enddate.day,
                "weekday", (int)entry->type.DateRange.enddate.wday);
        case BACNET_CALENDAR_WEEK_N_DAY:
            return json_pack("{s:s,s:{s:i,s:i,s:i}}",
                "kind", "week_n_day", "value",
                "month", (int)entry->type.WeekNDay.month,
                "week_of_month", (int)entry->type.WeekNDay.weekofmonth,
                "day_of_week", (int)entry->type.WeekNDay.dayofweek);
        default:
            return NULL;
    }
}

/* Convert the pinned BACnet Stack's typed schedule structures to stable JSON.
 * Unsupported primitive values fail closed; raw bytes remain available to the
 * caller for diagnostics, but are never guessed into engineering values. */
static json_t *schedule_application_value(const BACNET_APPLICATION_DATA_VALUE *decoded)
{
    if (!decoded || decoded->context_specific) return NULL;
    if (decoded->tag == BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE) {
        json_t *week = json_array();
        if (!week) return NULL;
        for (size_t day = 0; day < BACNET_WEEKLY_SCHEDULE_SIZE; ++day) {
            json_t *values = schedule_time_values(
                &decoded->type.Weekly_Schedule.weeklySchedule[day]);
            if (!values || json_array_append_new(week, values) != 0) {
                if (values) json_decref(values);
                json_decref(week); return NULL;
            }
        }
        return week;
    }
    if (decoded->tag == BACNET_APPLICATION_TAG_SPECIAL_EVENT) {
        const BACNET_SPECIAL_EVENT *event = &decoded->type.Special_Event;
        json_t *period = NULL;
        if (event->periodTag == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY) {
            period = schedule_calendar_entry(&event->period.calendarEntry);
        } else if (event->periodTag == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE) {
            period = json_pack("{s:s,s:{s:i,s:i}}",
                "kind", "calendar_reference", "value",
                "object_type", (int)event->period.calendarReference.type,
                "instance", (int)event->period.calendarReference.instance);
        }
        json_t *values = schedule_time_values(&event->timeValues);
        if (!period || !values) {
            if (period) json_decref(period);
            if (values) json_decref(values);
            return NULL;
        }
        return json_pack("{s:o,s:o,s:i}", "period", period,
            "time_values", values, "priority", (int)event->priority);
    }
    if (decoded->tag == BACNET_APPLICATION_TAG_CALENDAR_ENTRY) {
        return schedule_calendar_entry(&decoded->type.Calendar_Entry);
    }
    return NULL;
}

/* Decode exactly one BACnet application value; never infer a type from bytes. */
static json_t *decode_application_value_decoded(
    const BACNET_APPLICATION_DATA_VALUE *decoded,
    const uint8_t *raw,
    size_t raw_length)
{
    switch (decoded->tag) {
        case BACNET_APPLICATION_TAG_NULL:
            return typed_value("null", json_null(), raw, raw_length);
        case BACNET_APPLICATION_TAG_BOOLEAN:
            return typed_value("boolean",
                json_boolean(decoded->type.Boolean), raw, raw_length);
        case BACNET_APPLICATION_TAG_UNSIGNED_INT:
            if (decoded->type.Unsigned_Int <= (BACNET_UNSIGNED_INTEGER)INT64_MAX) {
                return typed_value("unsigned",
                    json_integer((json_int_t)decoded->type.Unsigned_Int),
                    raw, raw_length);
            } else {
                char decimal[32];
                (void)snprintf(decimal, sizeof(decimal), "%llu",
                    (unsigned long long)decoded->type.Unsigned_Int);
                json_t *value = json_string(decimal);
                json_t *result = typed_value("unsigned", value, raw, raw_length);
                if (result) json_object_set_new(
                    result, "value_encoding", json_string("decimal_string"));
                return result;
            }
        case BACNET_APPLICATION_TAG_SIGNED_INT:
            return typed_value("signed",
                json_integer((json_int_t)decoded->type.Signed_Int),
                raw, raw_length);
        case BACNET_APPLICATION_TAG_REAL:
            if (!isfinite(decoded->type.Real)) return NULL;
            return typed_value("real",
                json_real((double)decoded->type.Real), raw, raw_length);
        case BACNET_APPLICATION_TAG_DOUBLE:
            if (!isfinite(decoded->type.Double)) return NULL;
            return typed_value("double",
                json_real(decoded->type.Double), raw, raw_length);
        case BACNET_APPLICATION_TAG_ENUMERATED:
            return typed_value("enumerated",
                json_integer((json_int_t)decoded->type.Enumerated),
                raw, raw_length);
        case BACNET_APPLICATION_TAG_CHARACTER_STRING: {
            char *utf8 = characterstring_utf8_strdup(
                &decoded->type.Character_String);
            if (!utf8) return NULL;
            json_t *value = json_string(utf8);
            free(utf8);
            json_t *result = typed_value("character_string", value, raw, raw_length);
            if (result && json_object_set_new(result, "character_set",
                    json_integer(decoded->type.Character_String.encoding)) != 0) {
                json_decref(result);
                return NULL;
            }
            return result;
        }
        case BACNET_APPLICATION_TAG_OCTET_STRING: {
            const BACNET_OCTET_STRING *octets = &decoded->type.Octet_String;
            if (octets->length > MAX_VALUE_BYTES) return NULL;
            char hex[MAX_VALUE_BYTES * 2u + 1u];
            bytes_to_hex(octets->value, octets->length, hex);
            return typed_value("octet_string",
                json_string(hex), raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_BIT_STRING: {
            const BACNET_BIT_STRING *bits = &decoded->type.Bit_String;
            json_t *array = json_array();
            if (!array) return NULL;
            for (uint8_t bit = 0; bit < bits->bits_used; ++bit) {
                if (json_array_append_new(
                    array, json_boolean(bitstring_bit(bits, bit))) != 0) {
                    json_decref(array);
                    return NULL;
                }
            }
            return typed_value("bit_string", array, raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_DATE: {
            const BACNET_DATE *date = &decoded->type.Date;
            json_t *value = json_pack("{s:i,s:i,s:i,s:i}",
                "year", (int)date->year, "month", (int)date->month,
                "day", (int)date->day, "weekday", (int)date->wday);
            return typed_value("date", value, raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_TIME: {
            const BACNET_TIME *time = &decoded->type.Time;
            json_t *value = json_pack("{s:i,s:i,s:i,s:i}",
                "hour", (int)time->hour, "minute", (int)time->min,
                "second", (int)time->sec,
                "hundredths", (int)time->hundredths);
            return typed_value("time", value, raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_OBJECT_ID: {
            const BACNET_OBJECT_ID *object = &decoded->type.Object_Id;
            json_t *value = json_pack("{s:i,s:i}",
                "object_type", (int)object->type,
                "instance", (int)object->instance);
            return typed_value("object_identifier", value, raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_DEVICE_OBJECT_PROPERTY_REFERENCE: {
            const BACNET_DEVICE_OBJECT_PROPERTY_REFERENCE *reference =
                &decoded->type.Device_Object_Property_Reference;
            json_t *value = json_pack("{s:i,s:i,s:i,s:I,s:i,s:I}",
                "object_type", (int)reference->objectIdentifier.type,
                "object_instance", (int)reference->objectIdentifier.instance,
                "property_id", (int)reference->propertyIdentifier,
                "array_index", (json_int_t)reference->arrayIndex,
                "device_object_type", (int)reference->deviceIdentifier.type,
                "device_instance", (json_int_t)reference->deviceIdentifier.instance);
            return typed_value("device_object_property_reference",
                value, raw, raw_length);
        }
        case BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE:
        case BACNET_APPLICATION_TAG_SPECIAL_EVENT:
        case BACNET_APPLICATION_TAG_CALENDAR_ENTRY: {
            json_t *value = schedule_application_value(decoded);
            if (!value) return NULL;
            const char *type = decoded->tag == BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE
                ? "weekly_schedule" :
                (decoded->tag == BACNET_APPLICATION_TAG_SPECIAL_EVENT
                    ? "special_event" : "calendar_entry");
            return typed_value(type, value, raw, raw_length);
        }
        default:
            return NULL;
    }
}

json_t *avic_bacnet_decode_application_value(const uint8_t *raw, size_t raw_length)
{
    if (!raw || raw_length == 0u || raw_length > MAX_VALUE_BYTES ||
        raw_length > UINT32_MAX) {
        return NULL;
    }
    /* BACNET_APPLICATION_DATA_VALUE includes a full WeeklySchedule with
     * fixed-capacity CharacterStrings. Never put this hundreds-of-KiB union
     * on the Windows Worker/test stack, including nested array decoding. */
    BACNET_APPLICATION_DATA_VALUE *decoded =
        calloc(1u, sizeof(*decoded));
    if (!decoded) return NULL;
    int consumed = bacapp_decode_application_data(
        raw, (uint32_t)raw_length, decoded);
    if (consumed <= 0 || (size_t)consumed != raw_length ||
        decoded->context_specific) {
        free(decoded);
        return NULL;
    }
    json_t *result = decode_application_value_decoded(decoded, raw, raw_length);
    free(decoded);
    return result;
}


/* Weekly_Schedule is a constructed BACnet property value. It is not
 * an application-tagged scalar, so decode it with the object/property-aware
 * stack path rather than bacapp_decode_application_data(). */
json_t *avic_bacnet_decode_calendar_entry_value(
    const uint8_t *raw, size_t raw_length)
{
    if (!raw || raw_length == 0u || raw_length > MAX_VALUE_BYTES ||
        raw_length > UINT32_MAX) {
        return NULL;
    }
    BACNET_CALENDAR_ENTRY *entry = calloc(1u, sizeof(*entry));
    if (!entry) return NULL;
    int consumed = bacnet_calendar_entry_decode(
        raw, (uint32_t)raw_length, entry);
    if (consumed <= 0 || (size_t)consumed != raw_length) {
        free(entry);
        return NULL;
    }
    json_t *value = schedule_calendar_entry(entry);
    free(entry);
    if (!value) return NULL;
    return typed_value("calendar_entry", value, raw, raw_length);
}

json_t *avic_bacnet_decode_weekly_schedule_property(
    const uint8_t *raw, size_t raw_length)
{
    /* WeeklySchedule holds 7 * 10 fixed-size CharacterStrings. The decoded
     * BACnet value is hundreds of KiB, so do not place it on the Windows stack. */
    if (!raw || raw_length == 0u || raw_length > MAX_VALUE_BYTES ||
        raw_length > INT_MAX) {
        return NULL;
    }
    BACNET_APPLICATION_DATA_VALUE *decoded = calloc(1u, sizeof(*decoded));
    if (!decoded) return NULL;
    int consumed = bacapp_decode_known_property(
        raw, (int)raw_length, decoded, OBJECT_SCHEDULE, PROP_WEEKLY_SCHEDULE);
    if (consumed <= 0 || (size_t)consumed != raw_length ||
        decoded->context_specific ||
        decoded->tag != BACNET_APPLICATION_TAG_WEEKLY_SCHEDULE) {
        free(decoded);
        return NULL;
    }
    json_t *value = schedule_application_value(decoded);
    free(decoded);
    if (!value) return NULL;
    return typed_value("weekly_schedule", value, raw, raw_length);
}

/* Decode a BACnet property value that may contain one scalar application
 * value or a sequence of application values (for BACnet array properties). */
json_t *avic_bacnet_decode_application_value_or_sequence(
    const uint8_t *raw, size_t raw_length)
{
    json_t *scalar = avic_bacnet_decode_application_value(raw, raw_length);
    if (scalar) return scalar;
    if (!raw || raw_length == 0u || raw_length > MAX_VALUE_BYTES ||
        raw_length > UINT32_MAX) return NULL;

    json_t *values = json_array();
    if (!values) return NULL;
    size_t offset = 0u;
    size_t count = 0u;
    while (offset < raw_length) {
        BACNET_APPLICATION_DATA_VALUE *decoded =
            calloc(1u, sizeof(*decoded));
        if (!decoded) {
            json_decref(values);
            return NULL;
        }
        int consumed = bacapp_decode_application_data(
            raw + offset, (uint32_t)(raw_length - offset), decoded);
        if (consumed <= 0 || (size_t)consumed > raw_length - offset ||
            decoded->context_specific) {
            free(decoded);
            json_decref(values);
            return NULL;
        }
        free(decoded);
        json_t *item = avic_bacnet_decode_application_value(
            raw + offset, (size_t)consumed);
        if (!item || json_array_append_new(values, item) != 0) {
            if (item) json_decref(item);
            json_decref(values);
            return NULL;
        }
        offset += (size_t)consumed;
        count++;
        if (count > MAX_VALUE_BYTES) {
            json_decref(values);
            return NULL;
        }
    }
    if (count < 2u) {
        json_decref(values);
        return NULL;
    }
    return values;
}




json_t *avic_bacnet_value_codec_to_station_rpc(const json_t *decoded)
{
    const char *value_type;
    const char *kind;
    json_t *value;
    json_t *result;
    if (!json_is_object((json_t *)decoded))
        return NULL;
    value_type = json_string_value(json_object_get((json_t *)decoded, "value_type"));
    value = json_object_get((json_t *)decoded, "value");
    if (!value_type || !value)
        return NULL;
    if (strcmp(value_type, "enumerated") == 0) {
        kind = "unsigned";
        if (!json_is_integer(value) || json_integer_value(value) < 0)
            return NULL;
    } else if (strcmp(value_type, "character_string") == 0) {
        kind = "text";
        if (!json_is_string(value))
            return NULL;
    } else if (strcmp(value_type, "null") == 0) {
        kind = "null";
        if (!json_is_null(value))
            return NULL;
    } else if (strcmp(value_type, "real") == 0) {
        kind = "real";
        if (!json_is_number(value))
            return NULL;
    } else if (strcmp(value_type, "boolean") == 0) {
        kind = "boolean";
        if (!json_is_boolean(value))
            return NULL;
    } else if (strcmp(value_type, "unsigned") == 0) {
        kind = "unsigned";
        if (!json_is_integer(value) || json_integer_value(value) < 0)
            return NULL;
    } else if (strcmp(value_type, "signed") == 0) {
        kind = "signed";
        if (!json_is_integer(value))
            return NULL;
    } else {
        /* Double, octet/bit strings, dates and sequences are not the current
         * Station WriteProperty value contract. Reject rather than coerce. */
        return NULL;
    }
    result = json_object();
    if (!result
        || json_object_set_new(result, "kind", json_string(kind)) != 0) {
        json_decref(result);
        return NULL;
    }
    if (strcmp(kind, "null") != 0
        && json_object_set(result, "value", value) != 0) {
        json_decref(result);
        return NULL;
    }
    return result;
}

int avic_bacnet_priority_slot_matches_write_value(uint32_t object_type,
                                                    const json_t *slot,
                                                    const json_t *requested)
{
    const char *kind;
    const char *slot_type;
    const json_t *requested_value;
    const json_t *slot_value;

    if (!json_is_object(slot) || !json_is_object(requested)) return 0;
    kind = json_string_value(json_object_get((json_t *)requested, "kind"));
    slot_type = json_string_value(json_object_get((json_t *)slot, "value_type"));
    requested_value = json_object_get((json_t *)requested, "value");
    slot_value = json_object_get((json_t *)slot, "value");
    if (!kind || !slot_type || !requested_value || !slot_value) return 0;

    if (strcmp(kind, "null") == 0)
        return strcmp(slot_type, "null") == 0 && json_is_null(slot_value);
    if (strcmp(kind, "real") == 0) {
        return strcmp(slot_type, "real") == 0 &&
            json_is_number(requested_value) && json_is_number(slot_value) &&
            (float)json_number_value(requested_value) ==
                (float)json_number_value(slot_value);
    }
    if (strcmp(kind, "boolean") == 0) {
        return strcmp(slot_type, "boolean") == 0 &&
            json_is_boolean(requested_value) && json_is_boolean(slot_value) &&
            json_is_true(requested_value) == json_is_true(slot_value);
    }
    if (strcmp(kind, "signed") == 0) {
        return strcmp(slot_type, "signed") == 0 &&
            json_is_integer(requested_value) && json_is_integer(slot_value) &&
            json_integer_value(requested_value) == json_integer_value(slot_value);
    }
    if (strcmp(kind, "unsigned") == 0 || strcmp(kind, "enumerated") == 0) {
        const char *wire_type = kind;
        if (strcmp(kind, "enumerated") == 0 &&
            (object_type == 14u || object_type == 19u)) {
            /* BACnet MSO/MSV Present_Value is encoded as BACnetUnsigned,
             * although Niagara exposes it as an enumerated state. */
            wire_type = "unsigned";
        }
        return strcmp(slot_type, wire_type) == 0 &&
            json_is_integer(requested_value) && json_is_integer(slot_value) &&
            json_integer_value(requested_value) == json_integer_value(slot_value);
    }
    return 0;
}
int avic_bacnet_read_ack_matches(uint32_t expected_object_type,
                                 uint32_t expected_object_instance,
                                 uint32_t expected_property_id,
                                 uint32_t expected_array_index,
                                 uint32_t actual_object_type,
                                 uint32_t actual_object_instance,
                                 uint32_t actual_property_id,
                                 uint32_t actual_array_index)
{
    return expected_object_type == actual_object_type &&
        expected_object_instance == actual_object_instance &&
        expected_property_id == actual_property_id &&
        expected_array_index == actual_array_index;
}

int avic_bacnet_multistate_present_value_in_range(
    uint32_t object_type,
    const json_t *write_value,
    const json_t *number_of_states)
{
    const json_t *kind;
    const json_t *requested;
    const json_t *limit_type;
    const json_t *limit;

    if (object_type != 14u && object_type != 19u) return 1;
    if (!json_is_object(write_value)) return 0;

    kind = json_object_get((json_t *)write_value, "kind");
    requested = json_object_get((json_t *)write_value, "value");
    if (json_is_string(kind) &&
        strcmp(json_string_value(kind), "null") == 0 &&
        json_is_null(requested)) {
        return 1;
    }
    if (!json_is_string(kind) ||
        strcmp(json_string_value(kind), "enumerated") != 0 ||
        !json_is_integer(requested) || json_integer_value(requested) < 1 ||
        !json_is_object(number_of_states)) {
        return 0;
    }

    limit_type = json_object_get((json_t *)number_of_states, "value_type");
    limit = json_object_get((json_t *)number_of_states, "value");
    return json_is_string(limit_type) &&
        strcmp(json_string_value(limit_type), "unsigned") == 0 &&
        json_is_integer(limit) && json_integer_value(limit) >= 1 &&
        json_integer_value(requested) <= json_integer_value(limit);
}
