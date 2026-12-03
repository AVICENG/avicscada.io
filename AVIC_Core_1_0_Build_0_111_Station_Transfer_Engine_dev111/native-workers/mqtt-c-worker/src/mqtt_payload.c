#include "mqtt_payload.h"

#include <string.h>

json_t *avic_mqtt_decode_payload(
    const char *decoder,
    const void *payload,
    size_t payload_length)
{
    if (!decoder || !payload || payload_length == 0 || payload_length > 262144u)
        return NULL;

    json_error_t error;
    json_t *decoded = json_loadb((const char *)payload, payload_length,
        JSON_REJECT_DUPLICATES | JSON_DECODE_ANY, &error);
    if (!decoded) return NULL;

    const char *value_type = NULL;
    int valid = 0;
    if (strcmp(decoder, "json-number") == 0) {
        valid = json_is_integer(decoded) || json_is_real(decoded);
        value_type = "number";
    } else if (strcmp(decoder, "json-boolean") == 0) {
        valid = json_is_boolean(decoded);
        value_type = "boolean";
    } else if (strcmp(decoder, "json-string") == 0) {
        valid = json_is_string(decoded)
            && json_string_length(decoded) == strlen(json_string_value(decoded));
        value_type = "string";
    }

    if (!valid) {
        json_decref(decoded);
        return NULL;
    }

    json_t *result = json_object();
    json_t *type_value = json_string(value_type);
    if (!result || !type_value) {
        if (result) json_decref(result);
        if (type_value) json_decref(type_value);
        json_decref(decoded);
        return NULL;
    }
    if (json_object_set_new(result, "value", decoded) != 0) {
        json_decref(result);
        return NULL;
    }
    if (json_object_set_new(result, "value_type", type_value) != 0) {
        json_decref(result);
        return NULL;
    }
    return result;
}
