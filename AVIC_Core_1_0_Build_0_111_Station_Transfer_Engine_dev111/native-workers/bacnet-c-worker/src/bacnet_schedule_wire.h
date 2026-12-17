#ifndef AVIC_BACNET_SCHEDULE_WIRE_H
#define AVIC_BACNET_SCHEDULE_WIRE_H

#include <jansson.h>
#include <stddef.h>
#include <stdint.h>

typedef enum {
    AVIC_BACNET_SCHEDULE_KIND_BOOLEAN = 1,
    AVIC_BACNET_SCHEDULE_KIND_NUMERIC = 2,
    AVIC_BACNET_SCHEDULE_KIND_ENUM = 3,
    AVIC_BACNET_SCHEDULE_KIND_STRING = 4
} avic_bacnet_schedule_kind_t;

/* Decode the BACnet Schedule object's Weekly_Schedule property using the
 * Niagara-inferred Schedule type. Preserves seven-day order and raw typed
 * TimeValue values; NULL values are valid for every schedule type.
 * Returns NULL for malformed, truncated, incompatible, or oversized data.
 */
json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw,
    size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind);

#endif
