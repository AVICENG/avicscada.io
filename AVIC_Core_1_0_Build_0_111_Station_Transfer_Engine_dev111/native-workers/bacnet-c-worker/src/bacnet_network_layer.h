#ifndef AVIC_BACNET_NETWORK_LAYER_H
#define AVIC_BACNET_NETWORK_LAYER_H

#include <stddef.h>
#include <stdint.h>
#include "bacnet/bacdef.h"
#include "bacnet/npdu.h"

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_BACNET_NETWORK_LAYER_MAX_PORTS 255u
#define AVIC_BACNET_NETWORK_LAYER_MAX_PDU 4096u
#define AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES 128u
#define AVIC_BACNET_NETWORK_LAYER_MAX_DISCOVERIES 128u
#define AVIC_BACNET_NETWORK_LAYER_DISCOVERY_RETRY_MS 5000u
#define AVIC_BACNET_NETWORK_LAYER_DISCOVERY_LIFETIME_MS 60000u
#define AVIC_BACNET_NETWORK_LAYER_MAX_PENDING_NPDUS 32u
#define AVIC_BACNET_NETWORK_LAYER_PENDING_LIFETIME_MS 5000u
#define AVIC_BACNET_NETWORK_LAYER_MAX_PENDING_RETRIES 6u
/* Niagara Router-Busy-To-Network recovery interval. */
#define AVIC_BACNET_ROUTER_BUSY_TIMEOUT_MS 30000u
/* Niagara BBacnetNetworkLayer.terminationTimeValue default (seconds). */
#define AVIC_BACNET_NETWORK_LAYER_DEFAULT_TERMINATION_SECONDS 120u

typedef int (*avic_bacnet_network_send_fn)(
    void *context, const BACNET_ADDRESS *link_destination,
    const uint8_t *npdu, uint16_t npdu_length);

typedef int (*avic_bacnet_network_deliver_fn)(
    void *context, const BACNET_ADDRESS *source,
    const uint8_t *npdu, uint16_t npdu_length);

typedef struct avic_bacnet_network_layer_port {
    uint16_t network_number;
    uint8_t port_id;
    avic_bacnet_network_send_fn send;
    void *context;
    BACNET_ADDRESS source_address;
    unsigned source_address_set;
    unsigned enabled;
} avic_bacnet_network_layer_port;

typedef enum avic_bacnet_router_status {
    AVIC_BACNET_ROUTER_UNKNOWN = 0,
    AVIC_BACNET_ROUTER_AVAILABLE = 1,
    AVIC_BACNET_ROUTER_UNAVAILABLE = 2,
    AVIC_BACNET_ROUTER_BUSY = 3,
    AVIC_BACNET_ROUTER_NOT_CONNECTED = 4
} avic_bacnet_router_status;

typedef struct avic_bacnet_network_route {
    uint16_t destination_network;
    uint16_t egress_network;
    BACNET_ADDRESS next_hop;
    unsigned enabled;
    /* Configured routes and learned router advertisements have distinct
     * Router-Busy handling; learned routes hold application NPDUs until
     * Router-Available while explicitly configured next hops remain usable. */
    unsigned learned;
    uint64_t last_update_ms;
    uint64_t busy_until_ms;
    avic_bacnet_router_status router_status;
    uint8_t port_info_length;
    uint8_t port_info[UINT8_MAX];
} avic_bacnet_network_route;

typedef struct avic_bacnet_network_discovery {
    uint16_t destination_network;
    uint16_t exclude_network;
    uint64_t last_request_ms;
    unsigned used;
} avic_bacnet_network_discovery;

typedef struct avic_bacnet_pending_npdu {
    uint16_t destination_network;
    uint16_t npdu_length;
    uint64_t queued_at_ms;
    uint8_t retry_count;
    uint8_t transit;
    uint16_t ingress_network;
    uint16_t source_network;
    unsigned used;
    BACNET_ADDRESS link_source;
    uint8_t npdu[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
} avic_bacnet_pending_npdu;

typedef struct avic_bacnet_network_layer {
    avic_bacnet_network_layer_port ports[AVIC_BACNET_NETWORK_LAYER_MAX_PORTS];
    size_t port_count;
    avic_bacnet_network_route routes[AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES];
    size_t route_count;
    avic_bacnet_network_discovery discoveries[AVIC_BACNET_NETWORK_LAYER_MAX_DISCOVERIES];
    size_t discovery_count;
    avic_bacnet_pending_npdu pending[AVIC_BACNET_NETWORK_LAYER_MAX_PENDING_NPDUS];
    size_t pending_count;
    avic_bacnet_network_deliver_fn deliver;
    void *deliver_context;
    BACNET_ADDRESS local_source_address;
    unsigned local_source_address_set;
    /* Monotonic clock supplied by the owning Worker event loop. */
    uint64_t now_ms;
} avic_bacnet_network_layer;

typedef enum avic_bacnet_network_result {
    AVIC_BACNET_NETWORK_OK = 0,
    AVIC_BACNET_NETWORK_INVALID_ARGUMENT,
    AVIC_BACNET_NETWORK_CAPACITY,
    AVIC_BACNET_NETWORK_DUPLICATE_NETWORK,
    AVIC_BACNET_NETWORK_NO_ROUTE,
    AVIC_BACNET_NETWORK_MALFORMED_NPDU,
    AVIC_BACNET_NETWORK_HOP_LIMIT,
    AVIC_BACNET_NETWORK_DELIVERY_FAILED
} avic_bacnet_network_result;

void avic_bacnet_network_layer_init(
    avic_bacnet_network_layer *layer,
    avic_bacnet_network_deliver_fn deliver,
    void *deliver_context);

avic_bacnet_network_result avic_bacnet_network_layer_add_port(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    avic_bacnet_network_send_fn send,
    void *context);
/* Station-originated NPDUs carry this local SNET/SADR identity. */
avic_bacnet_network_result avic_bacnet_network_layer_set_source_address(
    avic_bacnet_network_layer *layer,
    const BACNET_ADDRESS *source_address);

/* Set the Station's link identity for replies originating on one ingress
 * network. This is distinct from the default Station-originated source. */
avic_bacnet_network_result avic_bacnet_network_layer_set_port_source_address(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    const BACNET_ADDRESS *source_address);

avic_bacnet_network_result avic_bacnet_network_layer_announce_port(
    avic_bacnet_network_layer *layer,
    uint16_t network_number);

avic_bacnet_network_result avic_bacnet_network_layer_set_port_enabled(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    unsigned enabled);

/* Set monotonic Worker time before processing incoming router advertisements. */
void avic_bacnet_network_layer_set_time(
    avic_bacnet_network_layer *layer, uint64_t now_ms);

/* Remove learned routes older than lifetime_ms. Directly connected networks
 * are represented by ports and are never aged out. Returns removed count. */
size_t avic_bacnet_network_layer_purge_expired(
    avic_bacnet_network_layer *layer, uint64_t now_ms,
    uint64_t lifetime_ms);

avic_bacnet_network_result avic_bacnet_network_layer_add_route(
    avic_bacnet_network_layer *layer,
    uint16_t destination_network,
    uint16_t egress_network,
    const BACNET_ADDRESS *next_hop);

avic_bacnet_network_result avic_bacnet_network_layer_remove_route(
    avic_bacnet_network_layer *layer,
    uint16_t destination_network);

/* Build a local APDU NPDU and route it through the configured Network
 * Layer ports. A NULL/zero-MAC destination is broadcast on every enabled
 * local network; routed destinations use the learned router table. Returns
 * encoded bytes sent, or bytes accepted into the bounded discovery queue;
 * zero means the packet was neither sent nor queued. */
/* Station-originated application APDU; this function encodes its NPDU. */
int avic_bacnet_network_layer_send(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length);

/* Stack datalink callback: pdu already contains a complete NPDU. */
int avic_bacnet_network_layer_send_npdu(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length);
/* Station-originated directed traffic selects the source identity of
 * the directly connected destination port or the learned route's egress.
 * Unknown destinations retain the configured Station source identity for
 * router discovery. */
int avic_bacnet_network_layer_send_to_destination(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length);
int avic_bacnet_network_layer_send_npdu_to_destination(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length);
/* Send a response using the local SNET/SADR identity of its ingress port.
 * Returns the same sent-or-queued byte count as send(). */
/* APDU response scoped to the BACnet ingress network. */
int avic_bacnet_network_layer_send_from_network(
    avic_bacnet_network_layer *layer,
    uint16_t source_network,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length);

/* Pre-encoded Stack NPDU scoped to the BACnet ingress network. */
int avic_bacnet_network_layer_send_npdu_from_network(
    avic_bacnet_network_layer *layer,
    uint16_t source_network,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length);
/* Explicit management operation: emit a DNET-0 broadcast on every
 * enabled local BACnet port. Ordinary Station local broadcasts still use
 * only the Station source network. */
int avic_bacnet_network_layer_send_local_broadcast_all_ports(
    avic_bacnet_network_layer *layer,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length);

/* source is the link-layer sender address returned by the ingress driver.
 * The router preserves SNET/SADR, decrements hop count, and sends through the
 * selected egress port. Local APDUs are passed intact to deliver(). */
avic_bacnet_network_result avic_bacnet_network_layer_receive(
    avic_bacnet_network_layer *layer,
    uint16_t ingress_network,
    const BACNET_ADDRESS *source,
    const uint8_t *npdu,
    uint16_t npdu_length);

const char *avic_bacnet_network_result_string(
    avic_bacnet_network_result result);

#ifdef __cplusplus
}
#endif
#endif
