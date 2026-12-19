#ifndef AVIC_BACNET_SERVER_FILE_RPC_H
#define AVIC_BACNET_SERVER_FILE_RPC_H

#include <stddef.h>
#include <stdint.h>
#include <jansson.h>
#include "bacnet_server_file_apdu.h"
#include "telemetry_publisher.h"

/* Decode one confirmed Atomic File service request, synchronously dispatch it
 * to the Rust Station RPC owner, and encode an ACK only after Rust returns a
 * successful committed/read snapshot response.
 *
 * Returns: 2 = ACK APDU encoded; 1 = valid Rust Error/Reject/Abort response
 * (caller must encode that outcome); 0 = local decode/transport/schema failure.
 * rpc_response is always returned for a valid Rust response and owned by caller.
 */
int avic_bacnet_server_file_rpc_dispatch(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    avic_bacnet_file_operation_t operation,
    const uint8_t *service_request,
    uint16_t service_length,
    uint8_t *ack_apdu,
    size_t ack_capacity,
    size_t *ack_length,
    json_t **rpc_response);

#endif
