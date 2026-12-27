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
