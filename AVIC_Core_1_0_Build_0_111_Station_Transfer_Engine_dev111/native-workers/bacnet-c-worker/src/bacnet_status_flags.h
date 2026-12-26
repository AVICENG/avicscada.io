#ifndef AVIC_BACNET_STATUS_FLAGS_H
#define AVIC_BACNET_STATUS_FLAGS_H

#include <stdint.h>
#include <jansson.h>

/* Decode the four standard BACnet Status_Flags bits:
 * bit 0 In_Alarm, bit 1 Fault, bit 2 Overridden, bit 3 Out_Of_Service.
 * Returns 1 only for a complete, correctly typed four-bit value. */
int avic_bacnet_status_flags_decode(const json_t *typed_value, uint32_t *flags);

#endif
