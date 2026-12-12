#ifndef AVIC_KNX_TELEMETRY_BATCH_H
#define AVIC_KNX_TELEMETRY_BATCH_H

#include <jansson.h>
#include <stdint.h>

json_t *avic_knx_build_telemetry_batch(
    const char *point_id,
    const json_t *typed_value,
    const char *quality,
    uint64_t sequence,
    uint64_t source_timestamp_ns,
    uint32_t status_flags);

#endif
