#ifndef AVIC_BACNET_SERVER_OBJECT_SERVICE_H
#define AVIC_BACNET_SERVER_OBJECT_SERVICE_H

#include <stdint.h>
#include "telemetry_publisher.h"

void avic_bacnet_server_object_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher);
void avic_bacnet_server_object_service_register(void);

/* Current ingress BACnet network, captured by the shared Network Layer. */
uint16_t avic_bacnet_worker_active_receive_network(void);

#endif
