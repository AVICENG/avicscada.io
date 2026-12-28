#ifndef AVIC_BACNET_SERVER_COV_WORKER_H
#define AVIC_BACNET_SERVER_COV_WORKER_H

#include <stdint.h>
#include "telemetry_publisher.h"

/* Runs the Station lease pump from the BACnet Worker idle loop. */
int avic_bacnet_cov_worker_pump(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t local_device_instance,
    uint64_t now_monotonic_ms);
void avic_bacnet_cov_worker_reset(void);

#endif
