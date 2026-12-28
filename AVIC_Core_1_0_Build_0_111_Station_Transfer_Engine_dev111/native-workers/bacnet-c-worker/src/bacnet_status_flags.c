#include "bacnet_status_flags.h"

#include <string.h>

int avic_bacnet_status_flags_decode(const json_t *typed_value, uint32_t *flags)
{
    if (!json_is_object(typed_value) || !flags) return 0;

    const json_t *type = json_object_get((json_t *)typed_value, "value_type");
    const json_t *value = json_object_get((json_t *)typed_value, "value");
    if (!json_is_string(type) ||
        strcmp(json_string_value(type), "bit_string") != 0 ||
        !json_is_array(value) || json_array_size(value) != 4u) {
        return 0;
    }

    uint32_t decoded = 0u;
    for (size_t bit = 0u; bit < 4u; ++bit) {
        const json_t *item = json_array_get(value, bit);
        if (!json_is_boolean(item)) return 0;
        if (json_is_true(item)) decoded |= (uint32_t)(1u << bit);
    }

    *flags = decoded;
    return 1;
}
