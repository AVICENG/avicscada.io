#ifndef AVIC_BACNET_TELEMETRY_PUBLISHER_H
#define AVIC_BACNET_TELEMETRY_PUBLISHER_H

#include <jansson.h>
#include <stdint.h>

typedef struct avic_bacnet_telemetry_publisher avic_bacnet_telemetry_publisher;

/* Configure only from the authenticated Supervisor configure envelope.
 * Returns 1 when configured, 0 when both optional fields are absent, -1 on
 * malformed/partial/untrusted configuration. */
int avic_bacnet_telemetry_publisher_configure(
    avic_bacnet_telemetry_publisher **publisher,
    json_t *worker_config,
    const char *worker_id,
    uint64_t generation);

/* Update the cached Status_Flags for an object from a validated COV notification.
 * Returns 1 when the object is part of the signed point bindings, 0 when it is
 * not bound, and -1 for invalid flags or an internal capacity failure. */
/* Remap every signed point binding and cached quality entry after a
 * verified remote Device Object_Identifier change. Returns 1 when remapped,
 * 0 when the old instance has no cached bindings, and -1 on collision. */
int avic_bacnet_telemetry_remap_device_instance(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t old_instance,
    uint32_t new_instance);

int avic_bacnet_telemetry_update_status_flags(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t status_flags);

/* Publish a COV property only when a trusted Status_Flags snapshot is cached.
 * A cold cache deliberately falls back to the normal PollList path (0). */
int avic_bacnet_telemetry_publish_cov_read(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    uint32_t array_index,
    const json_t *typed_value);

/* 1 = matching point was admitted by Runtime, 0 = no binding for this tuple,
 * 2 = Data Plane publisher is not configured, -1 = matched binding delivery failed. */
int avic_bacnet_telemetry_publish_read(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t device_instance,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    uint32_t array_index,
    const json_t *typed_value,
    uint32_t status_flags);

/* Normalize the peer address of the active ingress link for Station RPC.
 * Direct IPv4 returns address + UDP port; routed IPv4 returns
 * bip://network/address:port + port 0; MS/TP returns mstp://network/mac + port 0. */
int avic_bacnet_server_peer_endpoint(
    const uint8_t *mac,
    uint8_t mac_length,
    uint16_t source_network,
    const uint8_t *source_adr,
    uint8_t source_adr_length,
    uint16_t ingress_network,
    char endpoint[97],
    uint16_t *port);

/* The Worker captures this while dispatching an NPDU from a specific port. */
uint16_t avic_bacnet_worker_active_receive_network(void);

/* Send one decoded inbound BACnet APDU to the Rust Station RPC path.
 * Request is a complete BacnetServerRpcRequest JSON object. No retry is
 * performed because a timeout may follow a committed Station write. */
int avic_bacnet_server_rpc_exchange(
    avic_bacnet_telemetry_publisher *publisher,
    const json_t *request,
    json_t **response);

/* Build a trusted-shape RPC envelope from decoded BACnet APDU fields.
 * source is transport metadata only; it is never interpreted as a principal. */
int avic_bacnet_server_rpc_call(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    const char *service,
    const json_t *decoded_request,
    json_t **response);

/* Dedicated Station-owned COV delivery lease RPC. action is claim,
 * complete or fail; claim uses lease_ms and the others use delivery_id. */
int avic_bacnet_cov_delivery_rpc(
    avic_bacnet_telemetry_publisher *publisher,
    const char *action,
    uint64_t lease_ms,
    uint64_t delivery_id,
    json_t **response);

uint64_t avic_bacnet_telemetry_publisher_generation(
    const avic_bacnet_telemetry_publisher *publisher);
uint64_t avic_bacnet_telemetry_publisher_worker_epoch(
    const avic_bacnet_telemetry_publisher *publisher);

void avic_bacnet_telemetry_publisher_destroy(
    avic_bacnet_telemetry_publisher *publisher);

#endif
