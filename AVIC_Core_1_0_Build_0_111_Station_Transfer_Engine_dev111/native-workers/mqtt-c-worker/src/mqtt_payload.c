#include "mqtt_payload.h"

#include <string.h>

static int exact_keys(const json_t *object, const char *const *keys, size_t count)
{
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach((json_t *)object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < count; ++i) {
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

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
    if (!result
        || json_object_set_new(result, "value", decoded) != 0
        || json_object_set_new(result, "value_type", json_string(value_type)) != 0) {
        if (result) json_decref(result);
        else json_decref(decoded);
        return NULL;
    }
    return result;
}
