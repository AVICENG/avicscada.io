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
