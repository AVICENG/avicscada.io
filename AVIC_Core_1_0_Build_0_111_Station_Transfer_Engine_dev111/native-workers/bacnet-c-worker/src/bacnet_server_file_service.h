#ifndef AVIC_BACNET_SERVER_FILE_SERVICE_H
#define AVIC_BACNET_SERVER_FILE_SERVICE_H
#include "telemetry_publisher.h"

/* Install the configured Worker RPC transport and register inbound BACnet
 * AtomicReadFile, AtomicWriteFile and ReadRange confirmed-service callbacks. */
void avic_bacnet_server_file_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher);
void avic_bacnet_server_file_service_register(void);

#endif
