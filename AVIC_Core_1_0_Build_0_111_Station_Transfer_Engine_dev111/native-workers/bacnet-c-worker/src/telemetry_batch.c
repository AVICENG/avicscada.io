#include "telemetry_batch.h"

#include <stdint.h>
#include <string.h>

#define AVIC_BACNET_POINT_ID_MAX 128u

/* BACnet Status_Flags: In_Alarm=bit 0, Fault=bit 1,
 * Overridden=bit 2, Out_Of_Service=bit 3.
 * In_Alarm is alarm state, not source quality. Fault makes the sample BAD;
 * Overridden or Out_Of_Service makes it UNCERTAIN unless Fault is also set.
 * Fault has precedence when multiple status bits are set. */
static const char *point_quality_from_status_flags(uint32_t status_flags)
{
    if ((status_flags & (UINT32_C(1) << 1)) != 0u) return "BAD";
    if ((status_flags & ((UINT32_C(1) << 2) | (UINT32_C(1) << 3))) != 0u)
        return "UNCERTAIN";
    return "GOOD";
}

static int valid_point_id(const char *point_id)
{
    if (!point_id || !*point_id || strlen(point_id) > AVIC_BACNET_POINT_ID_MAX)
        return 0;
    for (const unsigned char *p = (const unsigned char *)point_id; *p; ++p) {
        if (*p < 0x20u || *p == 0x7fu) return 0;
    }
    return 1;
}

json_t *avic_bacnet_build_telemetry_batch(
    const char *point_id,
    const json_t *typed_value,
    uint64_t sequence,
    uint64_t source_timestamp_ns,
    uint32_t status_flags)
{
    if (!valid_point_id(point_id) || !json_is_object(typed_value)
        || sequence == 0 || sequence > (uint64_t)INT64_MAX
        || source_timestamp_ns > (uint64_t)INT64_MAX
        || (status_flags & ~UINT32_C(0x0f)) != 0u) {
        return NULL;
    }

    json_t *value = json_object_get((json_t *)typed_value, "value");
    json_t *type = json_object_get((json_t *)typed_value, "value_type");
    if (!value || !json_is_string(type)) return NULL;

    json_t *item = json_object();
    json_t *items = json_array();
    json_t *root = json_object();
    if (!item || !items || !root) goto fail;

    if (json_object_set_new(item, "point_id", json_string(point_id)) != 0
        || json_object_set(item, "value", value) != 0
        || json_object_set_new(item, "quality",
               json_string(point_quality_from_status_flags(status_flags))) != 0
        || json_object_set_new(item, "sequence", json_integer((json_int_t)sequence)) != 0) {
        goto fail;
    }
    if (source_timestamp_ns == 0) {
        if (json_object_set(item, "source_timestamp_ns", json_null()) != 0) goto fail;
    } else if (json_object_set_new(item, "source_timestamp_ns",
                   json_integer((json_int_t)source_timestamp_ns)) != 0) {
        goto fail;
    }
    if (json_object_set_new(item, "status_flags",
            json_integer((json_int_t)status_flags)) != 0
        || json_array_append(items, item) != 0
        || json_object_set_new(root, "schema_version", json_integer(1)) != 0
        || json_object_set(root, "items", items) != 0) {
        goto fail;
    }

    json_decref(item);
    json_decref(items);
    return root;

fail:
    if (item) json_decref(item);
    if (items) json_decref(items);
    if (root) json_decref(root);
    return NULL;
}
