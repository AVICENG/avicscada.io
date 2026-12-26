#ifndef AVIC_BACNET_SERVER_OBJECT_SERVICE_H
#define AVIC_BACNET_SERVER_OBJECT_SERVICE_H

#include "telemetry_publisher.h"

void avic_bacnet_server_object_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher);
void avic_bacnet_server_object_service_register(void);

#endif
