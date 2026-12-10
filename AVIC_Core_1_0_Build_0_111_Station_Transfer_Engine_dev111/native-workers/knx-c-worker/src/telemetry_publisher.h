#ifndef AVIC_KNX_TELEMETRY_PUBLISHER_H
#define AVIC_KNX_TELEMETRY_PUBLISHER_H

#include <jansson.h>
#include <stdint.h>

typedef struct avic_knx_telemetry_publisher avic_knx_telemetry_publisher;

/* Configuration is accepted only from the authenticated Supervisor envelope.
 * Returns 1 when enabled, 0 when there are no point bindings, -1 on invalid
 * or incomplete data-plane configuration. */
int avic_knx_telemetry_publisher_configure(
    avic_knx_telemetry_publisher **publisher,
    json_t *worker_config,
    const char *worker_id,
    uint64_t generation);

/* 1 = Runtime ingress ACK, 0 = no configured point, -1 = delivery/validation
 * failure. ACK is ingress admission, not physical readback. */
int avic_knx_telemetry_publish(
    avic_knx_telemetry_publisher *publisher,
    uint16_t group_address,
    const char *dpt,
    const char *point_id,
    const json_t *value,
    const char *value_type,
    const char *quality,
    uint32_t status_flags);

void avic_knx_telemetry_publisher_destroy(
    avic_knx_telemetry_publisher *publisher);

#endif
