#ifndef AVIC_BACNET_SCHEDULE_WIRE_H
#define AVIC_BACNET_SCHEDULE_WIRE_H

#include <jansson.h>
#include <stddef.h>
#include <stdint.h>

/* Decode the BACnet Schedule object's Weekly_Schedule property.
 * The decoder preserves Niagara's seven-day order and each TimeValue's
 * original typed application value. Input is borrowed and never modified.
 * Returns NULL for malformed, truncated, mixed-type, or oversized data.
 */
json_t *avic_bacnet_decode_weekly_schedule(
    const uint8_t *raw, size_t raw_length);

#endif
