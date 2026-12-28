#ifndef AVIC_BACNET_SERVER_READ_RANGE_H
#define AVIC_BACNET_SERVER_READ_RANGE_H

#include <stddef.h>
#include <stdint.h>
#include <jansson.h>

#include "telemetry_publisher.h"

/* Decode one confirmed ReadRange request, ask the Rust Station history owner,
 * and encode the BACnet ReadRange-ACK only from the Station response.
 * Return values: 2 = ACK encoded; 1 = Rust Error/Reject/Abort response;
 * 0 = local decode, transport, or response-schema failure. */
int avic_bacnet_server_read_range_dispatch(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    const uint8_t *service_request,
    uint16_t service_length,
    uint8_t *ack_apdu,
    size_t ack_capacity,
    size_t *ack_length,
    json_t **rpc_response);

#endif
