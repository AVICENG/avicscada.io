#include "bacnet_schedule_wire.h"

#include <limits.h>

#include "bacnet/bacapp.h"
#include "bacnet/calendar_entry.h"
#include "bacnet/special_event.h"
#include "bacnet/bacdcode.h"
#include "value_codec.h"

#define AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES 65536u
#define AVIC_BACNET_SCHEDULE_WIRE_MAX_TIME_VALUES 512u
#define AVIC_BACNET_SCHEDULE_WIRE_MAX_DAILY_VALUES 48u

static const char *application_value_type(uint8_t tag)
{
    switch (tag) {
        case BACNET_APPLICATION_TAG_NULL: return "null";
        case BACNET_APPLICATION_TAG_BOOLEAN: return "boolean";
        case BACNET_APPLICATION_TAG_UNSIGNED_INT: return "unsigned";
        case BACNET_APPLICATION_TAG_SIGNED_INT: return "signed";
        case BACNET_APPLICATION_TAG_REAL: return "real";
        case BACNET_APPLICATION_TAG_CHARACTER_STRING: return "character_string";
        case BACNET_APPLICATION_TAG_ENUMERATED: return "enumerated";
        default: return NULL;
    }
}

static const char *schedule_kind_name(avic_bacnet_schedule_kind_t kind)
{
    switch (kind) {
        case AVIC_BACNET_SCHEDULE_KIND_BOOLEAN: return "boolean";
        case AVIC_BACNET_SCHEDULE_KIND_NUMERIC: return "numeric";
        case AVIC_BACNET_SCHEDULE_KIND_ENUM: return "enum";
        case AVIC_BACNET_SCHEDULE_KIND_STRING: return "string";
        default: return NULL;
    }
}

/* Mirrors ScheduleSupport0.decodeTimeValueBoolean/Numeric/Enum/String:
 * Boolean accepts BOOLEAN or binary ENUMERATED; Numeric accepts REAL;
 * Enum accepts unsigned/signed/enumerated; String accepts CHARACTER_STRING.
 * NULL is accepted for all four schedule types.
 */
static int value_matches_schedule_kind(
    avic_bacnet_schedule_kind_t kind,
    const BACNET_APPLICATION_DATA_VALUE *value)
{
    if (!value) return 0;
    if (value->tag == BACNET_APPLICATION_TAG_NULL) return 1;
    switch (kind) {
        case AVIC_BACNET_SCHEDULE_KIND_BOOLEAN:
            return value->tag == BACNET_APPLICATION_TAG_BOOLEAN ||
                (value->tag == BACNET_APPLICATION_TAG_ENUMERATED &&
                    value->type.Enumerated <= 1u);
        case AVIC_BACNET_SCHEDULE_KIND_NUMERIC:
            return value->tag == BACNET_APPLICATION_TAG_REAL;
        case AVIC_BACNET_SCHEDULE_KIND_ENUM:
            if (value->tag == BACNET_APPLICATION_TAG_UNSIGNED_INT)
                return value->type.Unsigned_Int <= (BACNET_UNSIGNED_INTEGER)INT32_MAX;
            if (value->tag == BACNET_APPLICATION_TAG_SIGNED_INT)
                return 1;
            return value->tag == BACNET_APPLICATION_TAG_ENUMERATED &&
                value->type.Enumerated <= (uint32_t)INT32_MAX;
        case AVIC_BACNET_SCHEDULE_KIND_STRING:
            return value->tag == BACNET_APPLICATION_TAG_CHARACTER_STRING;
        default:
            return 0;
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
    uint8_t context_tag,
    size_t *total_time_values,
    int *first_wire_tag,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    size_t offset = 0u;
    int tag_length = 0;
    int closed = 0;
    json_t *values = NULL;
    json_t *day = NULL;

    if (!raw || !consumed || !total_time_values || !first_wire_tag ||
        raw_length > UINT32_MAX ||
        !bacnet_is_opening_tag_number(raw, (uint32_t)raw_length, context_tag,
            &tag_length) || tag_length <= 0 ||
        (size_t)tag_length > raw_length) {
        return NULL;
    }
    offset = (size_t)tag_length;
    values = json_array();
    if (!values) return NULL;

    while (offset < raw_length) {
        if (bacnet_is_closing_tag_number(raw + offset,
                (uint32_t)(raw_length - offset), context_tag, &tag_length)) {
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
            (size_t)value_length > raw_length - offset ||
            !application_value_type(decoded.tag) ||
            !value_matches_schedule_kind(schedule_kind, &decoded)) {
            json_decref(values);
            return NULL;
        }
        if (decoded.tag != BACNET_APPLICATION_TAG_NULL &&
            *first_wire_tag < 0) {
            *first_wire_tag = (int)decoded.tag;
        }

        json_t *typed_value = avic_bacnet_decode_application_value(
            raw + offset, (size_t)value_length);
        json_t *canonical_value = NULL;
        if (typed_value) {
            if (decoded.tag == BACNET_APPLICATION_TAG_NULL) {
                canonical_value = json_null();
            } else if (schedule_kind == AVIC_BACNET_SCHEDULE_KIND_BOOLEAN &&
                decoded.tag == BACNET_APPLICATION_TAG_ENUMERATED) {
                canonical_value = json_boolean(decoded.type.Enumerated != 0u);
            } else {
                canonical_value = json_deep_copy(
                    json_object_get(typed_value, "value"));
            }
        }
        json_t *time_json = json_pack(
            "{s:i,s:i,s:i,s:i,s:b}",
            "hour", (int)time.hour,
            "minute", (int)time.min,
            "second", (int)time.sec,
            "hundredths", (int)time.hundredths,
            "unspecified", unspecified);
        json_t *entry = json_object();
        int entry_ok = typed_value && canonical_value && time_json && entry &&
            json_object_set(entry, "time", time_json) == 0 &&
            json_object_set(entry, "value", canonical_value) == 0 &&
            json_object_set(entry, "typed_value", typed_value) == 0;
        if (typed_value) json_decref(typed_value);
        if (canonical_value) json_decref(canonical_value);
        if (time_json) json_decref(time_json);
        if (!entry_ok) {
            if (entry) json_decref(entry);
            json_decref(values);
            return NULL;
        }
        if (json_array_append_new(values, entry) != 0) {
            json_decref(entry);
            json_decref(values);
            return NULL;
        }

        offset += (size_t)value_length;
        ++(*total_time_values);
        if (*total_time_values > AVIC_BACNET_SCHEDULE_WIRE_MAX_TIME_VALUES ||
            json_array_size(values) > AVIC_BACNET_SCHEDULE_WIRE_MAX_DAILY_VALUES) {
            json_decref(values);
            return NULL;
        }
    }

    if (!closed) {
        json_decref(values);
        return NULL;
    }
    day = json_pack("{s:i}", "day_index", day_index);
    if (!day || json_object_set(day, "time_values", values) != 0) {
        if (day) json_decref(day);
        json_decref(values);
        return NULL;
    }
    json_decref(values);
    *consumed = offset;
    return day;
}

json_t *avic_bacnet_decode_daily_schedule(
    const uint8_t *raw,
    size_t raw_length,
    uint8_t day_index,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    const char *kind_name = schedule_kind_name(schedule_kind);
    if (!raw || raw_length == 0u ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX || day_index < 1u || day_index > 7u ||
        !kind_name) {
        return NULL;
    }

    size_t consumed = 0u;
    size_t total_time_values = 0u;
    int first_wire_tag = -1;
    json_t *day = decode_daily_schedule(
        raw, raw_length, &consumed, (int)day_index, 0u,
        &total_time_values, &first_wire_tag, schedule_kind);
    if (!day || consumed != raw_length) {
        if (day) json_decref(day);
        return NULL;
    }

    if (json_object_set_new(day, "schedule_kind",
            json_string(kind_name)) != 0 ||
        json_object_set_new(day, "time_value_count",
            json_integer((json_int_t)total_time_values)) != 0) {
        json_decref(day);
        return NULL;
    }
    if (first_wire_tag < 0) {
        if (json_object_set_new(day, "first_wire_value_tag",
                json_null()) != 0) {
            json_decref(day);
            return NULL;
        }
    } else if (json_object_set_new(day, "first_wire_value_tag",
            json_integer(first_wire_tag)) != 0) {
        json_decref(day);
        return NULL;
    }
    return day;
}

json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw,
    size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    const char *kind_name = schedule_kind_name(schedule_kind);
    if (!raw || raw_length == 0u ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX || !kind_name) {
        return NULL;
    }

    json_t *days = json_array();
    if (!days) return NULL;
    size_t offset = 0u;
    size_t total_time_values = 0u;
    int first_wire_tag = -1;

    for (int day_index = 0; day_index < 7; ++day_index) {
        size_t day_length = 0u;
        json_t *day = decode_daily_schedule(
            raw + offset, raw_length - offset, &day_length,
            day_index + 1, 0u, &total_time_values, &first_wire_tag, schedule_kind);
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
        json_object_set_new(result, "schedule_kind",
            json_string(kind_name)) != 0) {
        if (result) json_decref(result);
        else json_decref(days);
        return NULL;
    }
    if (first_wire_tag < 0) {
        if (json_object_set_new(result, "first_wire_value_tag",
                json_null()) != 0) {
            json_decref(result);
            return NULL;
        }
    } else if (json_object_set_new(result, "first_wire_value_tag",
            json_integer(first_wire_tag)) != 0) {
        json_decref(result);
        return NULL;
    }
    return result;
}


static json_t *calendar_date_json(const BACNET_DATE *date)
{
    if (!date) return NULL;
    return json_pack("{s:i,s:i,s:i,s:i}",
        "year", (int)date->year,
        "month", (int)date->month,
        "day", (int)date->day,
        "weekday", (int)date->wday);
}

json_t *avic_bacnet_decode_effective_period(
    const uint8_t *raw, size_t raw_length)
{
    if (!raw || raw_length == 0u ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX) {
        return NULL;
    }
    BACNET_DATE start = { 0 };
    BACNET_DATE end = { 0 };
    int start_length = bacnet_date_application_decode(
        raw, (uint32_t)raw_length, &start);
    if (start_length <= 0 || (size_t)start_length > raw_length) {
        return NULL;
    }
    int end_length = bacnet_date_application_decode(
        raw + start_length, (uint32_t)(raw_length - (size_t)start_length), &end);
    if (end_length <= 0 ||
        (size_t)start_length + (size_t)end_length != raw_length) {
        return NULL;
    }
    json_t *start_json = calendar_date_json(&start);
    json_t *end_json = calendar_date_json(&end);
    if (!start_json || !end_json) {
        if (start_json) json_decref(start_json);
        if (end_json) json_decref(end_json);
        return NULL;
    }
    json_t *result = json_object();
    int ok = result &&
        json_object_set_new(result, "start", start_json) == 0 &&
        json_object_set_new(result, "end", end_json) == 0;
    if (!ok) {
        if (result) json_decref(result);
        return NULL;
    }
    return result;
}

static json_t *calendar_entry_json(const BACNET_CALENDAR_ENTRY *entry)
{
    if (!entry) return NULL;
    switch (entry->tag) {
        case BACNET_CALENDAR_DATE:
            return json_pack("{s:s,s:o}",
                "kind", "date",
                "date", calendar_date_json(&entry->type.Date));
        case BACNET_CALENDAR_DATE_RANGE: {
            json_t *start = calendar_date_json(&entry->type.DateRange.startdate);
            json_t *end = calendar_date_json(&entry->type.DateRange.enddate);
            if (!start || !end) {
                if (start) json_decref(start);
                if (end) json_decref(end);
                return NULL;
            }
            json_t *result = json_object();
            int ok = result &&
                json_object_set_new(result, "kind", json_string("date_range")) == 0 &&
                json_object_set(result, "start", start) == 0 &&
                json_object_set(result, "end", end) == 0;
            json_decref(start);
            json_decref(end);
            if (!ok) {
                if (result) json_decref(result);
                return NULL;
            }
            return result;
        }
        case BACNET_CALENDAR_WEEK_N_DAY:
            return json_pack("{s:s,s:i,s:i,s:i}",
                "kind", "week_n_day",
                "month", (int)entry->type.WeekNDay.month,
                "week_of_month", (int)entry->type.WeekNDay.weekofmonth,
                "day_of_week", (int)entry->type.WeekNDay.dayofweek);
        default:
            return NULL;
    }
}

json_t *avic_bacnet_decode_exception_schedule(
    const uint8_t *raw,
    size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    const char *kind_name = schedule_kind_name(schedule_kind);
    if ((!raw && raw_length != 0u) ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX || !kind_name) {
        return NULL;
    }

    json_t *events = json_array();
    if (!events) return NULL;
    size_t offset = 0u;
    size_t total_time_values = 0u;
    int first_wire_tag = -1;
    size_t event_count = 0u;

    while (offset < raw_length) {
        /* Enforce the Station Creator's 256-event bound before decoding or
         * allocating the next SpecialEvent. */
        if (event_count >= 256u) {
            json_decref(events);
            return NULL;
        }
        BACNET_TAG period_tag = { 0 };
        int tag_length = bacnet_tag_decode(
            raw + offset, (uint32_t)(raw_length - offset), &period_tag);
        if (tag_length <= 0) {
            fprintf(stderr, "schedule exception: invalid period tag at %zu\\n", offset);
            json_decref(events);
            return NULL;
        }

        json_t *period = NULL;
        const char *period_kind = NULL;
        if (period_tag.opening &&
            period_tag.number == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_ENTRY) {
            BACNET_CALENDAR_ENTRY calendar_entry = { 0 };
            int consumed = bacnet_calendar_entry_context_decode(
                raw + offset, (uint32_t)(raw_length - offset), 0u,
                &calendar_entry);
            if (consumed <= 0) {
                fprintf(stderr, "schedule exception: CalendarEntry decode failed at %zu\\n", offset);
                json_decref(events);
                return NULL;
            }
            period = calendar_entry_json(&calendar_entry);
            period_kind = "calendar_entry";
            offset += (size_t)consumed;
        } else if (period_tag.context &&
            period_tag.number == BACNET_SPECIAL_EVENT_PERIOD_CALENDAR_REFERENCE) {
            BACNET_OBJECT_TYPE object_type = OBJECT_DEVICE;
            uint32_t object_instance = 0u;
            int consumed = bacnet_object_id_context_decode(
                raw + offset, (uint32_t)(raw_length - offset), 1u,
                &object_type, &object_instance);
            if (consumed <= 0) {
                fprintf(stderr, "schedule exception: Calendar reference decode failed at %zu\\n", offset);
                json_decref(events);
                return NULL;
            }
            period = json_pack("{s:i,s:i}",
                "object_type", (int)object_type,
                "instance", (int)object_instance);
            period_kind = "calendar_reference";
            offset += (size_t)consumed;
        } else {
            json_decref(events);
            return NULL;
        }
        if (!period) {
            fprintf(stderr, "schedule exception: period JSON failed at %zu\\n", offset);
            json_decref(events);
            return NULL;
        }

        size_t time_values_length = 0u;
        json_t *time_values_holder = decode_daily_schedule(
            raw + offset, raw_length - offset, &time_values_length,
            -1, 2u, &total_time_values, &first_wire_tag, schedule_kind);
        if (!time_values_holder || time_values_length == 0u) {
            fprintf(stderr, "schedule exception: TimeValue list decode failed at %zu\\n", offset);
            json_decref(period);
            if (time_values_holder) json_decref(time_values_holder);
            json_decref(events);
            return NULL;
        }
        json_t *time_values = json_deep_copy(
            json_object_get(time_values_holder, "time_values"));
        json_decref(time_values_holder);
        if (!time_values) {
            fprintf(stderr, "schedule exception: TimeValue JSON copy failed at %zu\\n", offset);
            json_decref(period);
            json_decref(events);
            return NULL;
        }
        offset += time_values_length;

        BACNET_UNSIGNED_INTEGER priority = 0u;
        int priority_length = bacnet_unsigned_context_decode(
            raw + offset, (uint32_t)(raw_length - offset), 3u, &priority);
        if (priority_length <= 0 || priority < 1u || priority > 16u) {
            fprintf(stderr, "schedule exception: priority decode failed at %zu len=%d value=%u\\n", offset, priority_length, (unsigned)priority);
            json_decref(period);
            json_decref(time_values);
            json_decref(events);
            return NULL;
        }
        offset += (size_t)priority_length;

        json_t *event = json_object();
        int event_ok = event &&
            json_object_set_new(event, "source_index",
                json_integer((json_int_t)event_count)) == 0 &&
            json_object_set_new(event, "period_kind",
                json_string(period_kind)) == 0 &&
            json_object_set(event, "period", period) == 0 &&
            json_object_set(event, "time_values", time_values) == 0 &&
            json_object_set_new(event, "priority",
                json_integer((json_int_t)priority)) == 0;
        json_decref(period);
        json_decref(time_values);
        if (!event_ok) {
            fprintf(stderr, "schedule exception: event JSON build failed at %zu\\n", offset);
            if (event) json_decref(event);
            json_decref(events);
            return NULL;
        }
        if (json_array_append_new(events, event) != 0) {
            json_decref(event);
            json_decref(events);
            return NULL;
        }
        ++event_count;
    }

    json_t *result = json_object();
    if (!result ||
        json_object_set_new(result, "events", events) != 0 ||
        json_object_set_new(result, "event_count",
            json_integer((json_int_t)event_count)) != 0 ||
        json_object_set_new(result, "time_value_count",
            json_integer((json_int_t)total_time_values)) != 0 ||
        json_object_set_new(result, "schedule_kind",
            json_string(kind_name)) != 0) {
        if (result) json_decref(result);
        else json_decref(events);
        return NULL;
    }
    return result;
}

json_t *avic_bacnet_decode_calendar_date_list(
    const uint8_t *raw, size_t raw_length)
{
    if ((!raw && raw_length != 0u) ||
        raw_length > AVIC_BACNET_SCHEDULE_WIRE_MAX_BYTES ||
        raw_length > UINT32_MAX) {
        return NULL;
    }
    json_t *entries = json_array();
    if (!entries) return NULL;
    size_t offset = 0u;
    size_t count = 0u;
    while (offset < raw_length) {
        BACNET_CALENDAR_ENTRY entry = { 0 };
        int consumed = bacnet_calendar_entry_decode(
            raw + offset, (uint32_t)(raw_length - offset), &entry);
        if (consumed <= 0) {
            json_decref(entries);
            return NULL;
        }
        json_t *decoded = calendar_entry_json(&entry);
        if (!decoded || json_array_append_new(entries, decoded) != 0) {
            if (decoded) json_decref(decoded);
            json_decref(entries);
            return NULL;
        }
        offset += (size_t)consumed;
        ++count;
        if (count > 1024u) {
            json_decref(entries);
            return NULL;
        }
    }
    json_t *result = json_object();
    if (!result ||
        json_object_set_new(result, "entries", entries) != 0 ||
        json_object_set_new(result, "entry_count",
            json_integer((json_int_t)count)) != 0) {
        if (result) json_decref(result);
        else json_decref(entries);
        return NULL;
    }
    return result;
}
