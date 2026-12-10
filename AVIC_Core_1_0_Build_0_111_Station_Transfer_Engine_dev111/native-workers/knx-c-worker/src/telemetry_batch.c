#include "telemetry_batch.h"

#include <limits.h>
#include <string.h>

#define AVIC_KNX_POINT_ID_MAX 128u

static int valid_point_id(const char *point_id)
{
    if (!point_id || !*point_id || strlen(point_id) > AVIC_KNX_POINT_ID_MAX)
        return 0;
    for (const unsigned char *p = (const unsigned char *)point_id; *p; ++p) {
        if (*p < 0x20u || *p == 0x7fu) return 0;
    }
    return 1;
}

json_t *avic_knx_build_telemetry_batch(
    const char *point_id,
    const json_t *typed_value,
    const char *quality,
    uint64_t sequence,
    uint64_t source_timestamp_ns,
    uint32_t status_flags)
{
    json_t *value;
    json_t *type;
    json_t *item = NULL;
    json_t *items = NULL;
    json_t *root = NULL;

    if (!valid_point_id(point_id) || !json_is_object(typed_value)
        || !quality || (strcmp(quality, "GOOD") != 0
            && strcmp(quality, "UNCERTAIN") != 0
            && strcmp(quality, "BAD") != 0
            && strcmp(quality, "COMM_LOST") != 0)
        || sequence == 0 || sequence > (uint64_t)INT64_MAX
        || source_timestamp_ns > (uint64_t)INT64_MAX)
        return NULL;

    value = json_object_get((json_t *)typed_value, "value");
    type = json_object_get((json_t *)typed_value, "value_type");
    if (!value || !json_is_string(type)) return NULL;
    if (strcmp(quality, "GOOD") == 0) {
        if (strcmp(json_string_value(type), "boolean") == 0) {
            if (!json_is_boolean(value)) return NULL;
        } else if (strcmp(json_string_value(type), "number") == 0) {
            if (!json_is_integer(value) && !json_is_real(value)) return NULL;
        } else {
            return NULL;
        }
    } else if (strcmp(json_string_value(type), "null") != 0 || !json_is_null(value)) {
        return NULL;
    }

    item = json_object();
    items = json_array();
    root = json_object();
    if (!item || !items || !root) goto fail;

    if (json_object_set_new(item, "point_id", json_string(point_id)) != 0
        || json_object_set(item, "value", value) != 0
        || json_object_set_new(item, "quality", json_string(quality)) != 0
        || json_object_set_new(item, "sequence", json_integer((json_int_t)sequence)) != 0)
        goto fail;

    if (source_timestamp_ns == 0) {
        if (json_object_set(item, "source_timestamp_ns", json_null()) != 0)
            goto fail;
    } else if (json_object_set_new(item, "source_timestamp_ns",
                   json_integer((json_int_t)source_timestamp_ns)) != 0) {
        goto fail;
    }

    if (json_object_set_new(item, "status_flags",
            json_integer((json_int_t)status_flags)) != 0
        || json_array_append(items, item) != 0
        || json_object_set_new(root, "schema_version", json_integer(1)) != 0
        || json_object_set(root, "items", items) != 0)
        goto fail;

    json_decref(item);
    json_decref(items);
    return root;

fail:
    if (item) json_decref(item);
    if (items) json_decref(items);
    if (root) json_decref(root);
    return NULL;
}
