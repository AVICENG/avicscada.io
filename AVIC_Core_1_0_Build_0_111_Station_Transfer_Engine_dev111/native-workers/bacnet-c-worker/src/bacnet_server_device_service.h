#ifndef AVIC_BACNET_SERVER_DEVICE_SERVICE_H
#define AVIC_BACNET_SERVER_DEVICE_SERVICE_H

#include "telemetry_publisher.h"

/* Register Niagara DeviceHandler confirmed services. All policy, state,
 * password verification, audit and intent persistence remain Station-owned. */
void avic_bacnet_server_device_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher);
void avic_bacnet_server_device_service_register(void);

#endif
