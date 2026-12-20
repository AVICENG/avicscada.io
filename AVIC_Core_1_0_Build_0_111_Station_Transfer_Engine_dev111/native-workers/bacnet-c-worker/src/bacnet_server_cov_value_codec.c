#include "bacnet_server_cov_value_codec.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdint.h>
#include <string.h>

#include "bacnet/bacstr.h"

int avic_bacnet_cov_decode_value(json_t *source, BACNET_APPLICATION_DATA_VALUE *value)
{
    const char *kind = NULL;
    json_t *payload = NULL;
    if (!json_is_object(source) || !value) return 0;
    memset(value, 0, sizeof(*value));

    /* Canonical Rust BacnetServerValue representation:
     * {"kind":"real","value":21.5}, {"kind":"boolean","value":true},
     * {"kind":"null","value":null}, etc. */
    if (json_object_size(source) == 2u) {
        json_t *kind_value = json_object_get(source, "kind");
        payload = json_object_get(source, "value");
        if (!json_is_string(kind_value) || !payload) return 0;
        kind = json_string_value(kind_value);
    } else if (json_object_size(source) == 1u) {
        /* Accept the older externally-tagged shape for persisted fixtures. */
        static const char *const legacy[] = {
            "Null", "Real", "Boolean", "Unsigned", "Signed", "Text"
        };
        for (size_t i = 0; i < sizeof(legacy) / sizeof(legacy[0]); ++i) {
            json_t *candidate = json_object_get(source, legacy[i]);
            if (candidate) {
                if (kind) return 0;
                kind = legacy[i];
                payload = candidate;
            }
        }
        if (!kind) return 0;
    } else {
        return 0;
    }

    if (strcmp(kind, "null") == 0 || strcmp(kind, "Null") == 0) {
        if (!json_is_null(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_NULL;
        return 1;
    }
    if (strcmp(kind, "real") == 0 || strcmp(kind, "Real") == 0) {
        if (!json_is_number(payload)) return 0;
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX)
            return 0;
        value->tag = BACNET_APPLICATION_TAG_REAL;
        value->type.Real = (float)number;
        return 1;
    }
    if (strcmp(kind, "boolean") == 0 || strcmp(kind, "Boolean") == 0) {
        if (!json_is_boolean(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_BOOLEAN;
        value->type.Boolean = json_is_true(payload);
        return 1;
    }
    if (strcmp(kind, "unsigned") == 0 || strcmp(kind, "Unsigned") == 0) {
        if (!json_is_integer(payload) || json_integer_value(payload) < 0
            || (uint64_t)json_integer_value(payload) > UINT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        value->type.Unsigned_Int = (uint32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "signed") == 0 || strcmp(kind, "Signed") == 0) {
        if (!json_is_integer(payload)
            || json_integer_value(payload) < INT32_MIN
            || json_integer_value(payload) > INT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        value->type.Signed_Int = (int32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "text") == 0 || strcmp(kind, "Text") == 0) {
        if (!json_is_string(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
        return characterstring_init_ansi(
            &value->type.Character_String, json_string_value(payload));
    }
    return 0;
}
