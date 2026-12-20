#include "bacnet_server_cov_value_codec.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <string.h>

#include "bacnet/bacstr.h"

int avic_bacnet_cov_decode_value(json_t *source, BACNET_APPLICATION_DATA_VALUE *value)
{
    const char *kind;
    json_t *payload = NULL;
    const char *const supported[] = {
        "Null", "Real", "Boolean", "Unsigned", "Signed", "Text"
    };
    size_t matches = 0u;
    memset(value, 0, sizeof(*value));
    if (!json_is_object(source) || json_object_size(source) != 1u)
        return 0;

    /* serde externally-tagged enum representation:
     * {"Real": 21.5}, {"Boolean": true}, {"Null": null}, etc. */
    kind = NULL;
    for (size_t i = 0; i < sizeof(supported) / sizeof(supported[0]); ++i) {
        json_t *candidate = json_object_get(source, supported[i]);
        if (candidate) {
            kind = supported[i];
            payload = candidate;
            ++matches;
        }
    }
    if (matches != 1u || !kind) return 0;

    if (strcmp(kind, "Null") == 0) {
        if (!json_is_null(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_NULL;
        return 1;
    }
    if (strcmp(kind, "Real") == 0) {
        if (!json_is_number(payload)) return 0;
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX)
            return 0;
        value->tag = BACNET_APPLICATION_TAG_REAL;
        value->type.Real = (float)number;
        return 1;
    }
    if (strcmp(kind, "Boolean") == 0) {
        if (!json_is_boolean(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_BOOLEAN;
        value->type.Boolean = json_is_true(payload);
        return 1;
    }
    if (strcmp(kind, "Unsigned") == 0) {
        if (!json_is_integer(payload) || json_integer_value(payload) < 0
            || (uint64_t)json_integer_value(payload) > UINT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        value->type.Unsigned_Int = (uint32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "Signed") == 0) {
        if (!json_is_integer(payload)
            || json_integer_value(payload) < INT32_MIN
            || json_integer_value(payload) > INT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        value->type.Signed_Int = (int32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "Text") == 0) {
        if (!json_is_string(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
        return characterstring_init_ansi(
            &value->type.Character_String, json_string_value(payload));
    }
    return 0;
}

