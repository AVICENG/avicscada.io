#ifndef AVIC_BACNET_TELEMETRY_BATCH_H
#define AVIC_BACNET_TELEMETRY_BATCH_H

#include <jansson.h>
#include <stdint.h>

/* Build one strict Worker Data Plane v1 telemetry payload from a successful
 * BACnet ReadProperty application value. source_timestamp_ns=0 means unknown
 * and is serialized as JSON null because ReadProperty ACK carries no source
 * timestamp. The caller owns the returned JSON. */
json_t *avic_bacnet_build_telemetry_batch(
    const char *point_id,
    const json_t *typed_value,
    uint64_t sequence,
    uint64_t source_timestamp_ns,
    uint32_t status_flags);

#endif
