#include "bacnet_network_layer.h"

#include "bacnet/npdu.h"

#include <limits.h>
#include <stdint.h>
#include <string.h>

/* Router-Busy is a monotonic deadline. Saturate rather than wrapping into
 * the past when the clock is near the uint64_t limit. */
static uint64_t router_busy_deadline(uint64_t now_ms)
{
    return now_ms > UINT64_MAX - AVIC_BACNET_ROUTER_BUSY_TIMEOUT_MS ?
        UINT64_MAX : now_ms + AVIC_BACNET_ROUTER_BUSY_TIMEOUT_MS;
}

static avic_bacnet_network_route *find_route_any(
    avic_bacnet_network_layer *layer, uint16_t destination_network)
{
    if (layer == NULL) return NULL;
    for (size_t i = 0u; i < layer->route_count; ++i) {
        if (layer->routes[i].destination_network == destination_network)
            return &layer->routes[i];
    }
    return NULL;
}

static void purge_expired_pending(
    avic_bacnet_network_layer *layer);
static int request_router_for_network(
    avic_bacnet_network_layer *layer, uint16_t destination_network,
    uint16_t exclude_network);
static void forget_route_discovery(
    avic_bacnet_network_layer *layer, uint16_t destination_network);
static void flush_pending_for_route(
    avic_bacnet_network_layer *layer, uint16_t destination_network);
static avic_bacnet_network_result send_pending_npdu(
    avic_bacnet_network_layer *layer,
    avic_bacnet_pending_npdu *pending,
    avic_bacnet_network_route *route);
static void build_source_address(
    BACNET_ADDRESS *routed_source, uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source);
static avic_bacnet_network_layer_port *find_port(
    avic_bacnet_network_layer *layer, uint16_t network_number)
{
    if (layer == NULL) return NULL;
    for (size_t i = 0u; i < layer->port_count; ++i) {
        avic_bacnet_network_layer_port *port = &layer->ports[i];
        if (port->network_number == network_number && port->enabled != 0u)
            return port;
    }
    return NULL;
}

static avic_bacnet_network_layer_port *find_port_any(
    avic_bacnet_network_layer *layer, uint16_t network_number)
{
    if (layer == NULL) return NULL;
    for (size_t i = 0u; i < layer->port_count; ++i) {
        avic_bacnet_network_layer_port *port = &layer->ports[i];
        if (port->network_number == network_number)
            return port;
    }
    return NULL;
}

void avic_bacnet_network_layer_init(
    avic_bacnet_network_layer *layer,
    avic_bacnet_network_deliver_fn deliver,
    void *deliver_context)
{
    if (layer == NULL) return;
    memset(layer, 0, sizeof(*layer));
    layer->deliver = deliver;
    layer->deliver_context = deliver_context;
}

static int valid_port_source_address(
    const BACNET_ADDRESS *source_address,
    uint16_t network_number)
{
    return source_address != NULL &&
        network_number != 0u &&
        network_number != BACNET_BROADCAST_NETWORK &&
        source_address->net == network_number &&
        source_address->len != 0u &&
        source_address->len <= MAX_MAC_LEN &&
        source_address->mac_len == source_address->len &&
        memcmp(source_address->adr, source_address->mac,
            source_address->len) == 0;
}

avic_bacnet_network_result avic_bacnet_network_layer_set_source_address(
    avic_bacnet_network_layer *layer,
    const BACNET_ADDRESS *source_address)
{
    if (layer == NULL) return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    if (source_address == NULL) {
        memset(&layer->local_source_address, 0,
            sizeof(layer->local_source_address));
        layer->local_source_address_set = 0u;
        return AVIC_BACNET_NETWORK_OK;
    }
    if (!valid_port_source_address(source_address, source_address->net))
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    if (find_port(layer, source_address->net) == NULL)
        return AVIC_BACNET_NETWORK_NO_ROUTE;
    layer->local_source_address = *source_address;
    layer->local_source_address_set = 1u;
    return AVIC_BACNET_NETWORK_OK;
}

avic_bacnet_network_result avic_bacnet_network_layer_set_port_source_address(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    const BACNET_ADDRESS *source_address)
{
    avic_bacnet_network_layer_port *port;
    if (layer == NULL ||
        !valid_port_source_address(source_address, network_number))
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    port = find_port(layer, network_number);
    if (port == NULL) return AVIC_BACNET_NETWORK_NO_ROUTE;
    port->source_address = *source_address;
    port->source_address_set = 1u;
    return AVIC_BACNET_NETWORK_OK;
}

avic_bacnet_network_result avic_bacnet_network_layer_add_port(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    avic_bacnet_network_send_fn send,
    void *context)
{
    if (layer == NULL || send == NULL || network_number == 0u ||
        network_number == BACNET_BROADCAST_NETWORK)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    if (layer->port_count >= AVIC_BACNET_NETWORK_LAYER_MAX_PORTS)
        return AVIC_BACNET_NETWORK_CAPACITY;
    for (size_t i = 0u; i < layer->port_count; ++i) {
        if (layer->ports[i].network_number == network_number)
            return AVIC_BACNET_NETWORK_DUPLICATE_NETWORK;
    }
    avic_bacnet_network_layer_port *port = &layer->ports[layer->port_count++];
    port->network_number = network_number;
    port->port_id = (uint8_t)(layer->port_count);
    if (port->port_id == 0u) return AVIC_BACNET_NETWORK_CAPACITY;
    port->send = send;
    port->context = context;
    port->enabled = 1u;
    return AVIC_BACNET_NETWORK_OK;
}

avic_bacnet_network_result avic_bacnet_network_layer_set_port_enabled(
    avic_bacnet_network_layer *layer,
    uint16_t network_number,
    unsigned enabled)
{
    if (layer == NULL || enabled > 1u)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    for (size_t i = 0u; i < layer->port_count; ++i) {
        avic_bacnet_network_layer_port *port = &layer->ports[i];
        if (port->network_number == network_number) {
            port->enabled = enabled;
            if (enabled == 0u) {
                /* Niagara removes router-table entries when a port stops. */
                size_t route_index = 0u;
                while (route_index < layer->route_count) {
                    if (layer->routes[route_index].egress_network ==
                            network_number) {
                        uint16_t destination_network =
                            layer->routes[route_index].destination_network;
                        layer->routes[route_index] =
                            layer->routes[layer->route_count - 1u];
                        memset(&layer->routes[layer->route_count - 1u], 0,
                            sizeof(layer->routes[layer->route_count - 1u]));
                        --layer->route_count;

                        /* A stopped egress invalidates its learned routes.
                         * Preserve accepted application NPDUs and restart
                         * discovery through the remaining live ports. */
                        forget_route_discovery(layer, destination_network);
                        for (size_t pending_index = 0u;
                             pending_index < layer->pending_count;
                             ++pending_index) {
                            if (layer->pending[pending_index].used != 0u &&
                                layer->pending[pending_index].destination_network ==
                                    destination_network) {
                                (void)request_router_for_network(
                                    layer, destination_network,
                                    layer->pending[pending_index].source_network);
                            }
                        }
                    } else {
                        ++route_index;
                    }
                }
            }
            return AVIC_BACNET_NETWORK_OK;
        }
    }
    return AVIC_BACNET_NETWORK_NO_ROUTE;
}

void avic_bacnet_network_layer_set_time(
    avic_bacnet_network_layer *layer, uint64_t now_ms)
{
    if (layer != NULL) layer->now_ms = now_ms;
}

size_t avic_bacnet_network_layer_purge_expired(
    avic_bacnet_network_layer *layer, uint64_t now_ms,
    uint64_t lifetime_ms)
{
    size_t removed = 0u;
    if (layer == NULL || lifetime_ms == 0u) return 0u;
    layer->now_ms = now_ms;
    size_t index = 0u;
    while (index < layer->route_count) {
        avic_bacnet_network_route *route = &layer->routes[index];
        if (now_ms >= route->last_update_ms &&
            now_ms - route->last_update_ms >= lifetime_ms) {
            uint16_t expired_network = route->destination_network;
            forget_route_discovery(layer, expired_network);
            layer->routes[index] = layer->routes[layer->route_count - 1u];
            memset(&layer->routes[layer->route_count - 1u], 0,
                sizeof(layer->routes[layer->route_count - 1u]));
            --layer->route_count;
            ++removed;

            /* A route can age out while application NPDUs are waiting behind
             * a Busy router. Preserve those NPDUs and restart discovery now;
             * do not leave the queue dependent on a later application send. */
            for (size_t pending_index = 0u;
                 pending_index < layer->pending_count; ++pending_index) {
                if (layer->pending[pending_index].used != 0u &&
                    layer->pending[pending_index].destination_network ==
                        expired_network) {
                    (void)request_router_for_network(layer, expired_network,
                        layer->pending[pending_index].source_network);
                }
            }
        } else {
            if (route->router_status == AVIC_BACNET_ROUTER_BUSY &&
                now_ms >= route->busy_until_ms) {
                route->router_status = AVIC_BACNET_ROUTER_AVAILABLE;
                route->busy_until_ms = 0u;
                forget_route_discovery(layer, route->destination_network);
                flush_pending_for_route(layer, route->destination_network);
            }
            ++index;
        }
    }
    /* Resolve Busy timeouts before aging pending NPDUs. The transition to
     * AVAILABLE flushes the bounded queue through the normal route path. */
    purge_expired_pending(layer);
    return removed;
}

static void forget_route_discovery(
    avic_bacnet_network_layer *layer, uint16_t destination_network);
static void flush_pending_for_route(
    avic_bacnet_network_layer *layer, uint16_t destination_network);

avic_bacnet_network_result avic_bacnet_network_layer_add_route(
    avic_bacnet_network_layer *layer,
    uint16_t destination_network,
    uint16_t egress_network,
    const BACNET_ADDRESS *next_hop)
{
    if (layer == NULL || next_hop == NULL ||
        destination_network == 0u ||
        destination_network == BACNET_BROADCAST_NETWORK ||
        next_hop->mac_len == 0u || next_hop->mac_len > MAX_MAC_LEN ||
        find_port(layer, egress_network) == NULL)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    /* A configured local network remains directly connected while its
     * port is disabled. Never let a learned remote route shadow that DNET;
     * otherwise re-enabling the port creates an ambiguous router table. */
    if (find_port_any(layer, destination_network) != NULL)
        return AVIC_BACNET_NETWORK_DUPLICATE_NETWORK;
    for (size_t i = 0u; i < layer->route_count; ++i) {
        avic_bacnet_network_route *route = &layer->routes[i];
        if (route->destination_network == destination_network) {
            route->egress_network = egress_network;
            route->next_hop = *next_hop;
            route->enabled = 1u;
            route->learned = 0u;
            route->last_update_ms = layer->now_ms;
            route->router_status = AVIC_BACNET_ROUTER_AVAILABLE;
            route->busy_until_ms = 0u;
            forget_route_discovery(layer, destination_network);
            flush_pending_for_route(layer, destination_network);
            return AVIC_BACNET_NETWORK_OK;
        }
    }
    if (layer->route_count >= AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES)
        return AVIC_BACNET_NETWORK_CAPACITY;
    avic_bacnet_network_route *route = &layer->routes[layer->route_count++];
    memset(route, 0, sizeof(*route));
    route->destination_network = destination_network;
    route->egress_network = egress_network;
    route->next_hop = *next_hop;
    route->enabled = 1u;
    route->learned = 0u;
    route->last_update_ms = layer->now_ms;
    route->router_status = AVIC_BACNET_ROUTER_AVAILABLE;
    route->busy_until_ms = 0u;
    forget_route_discovery(layer, destination_network);
    flush_pending_for_route(layer, destination_network);
    return AVIC_BACNET_NETWORK_OK;
}

avic_bacnet_network_result avic_bacnet_network_layer_remove_route(
    avic_bacnet_network_layer *layer,
    uint16_t destination_network)
{
    if (layer == NULL || destination_network == 0u ||
        destination_network == BACNET_BROADCAST_NETWORK)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    for (size_t i = 0u; i < layer->route_count; ++i) {
        if (layer->routes[i].destination_network == destination_network) {
            layer->routes[i] = layer->routes[layer->route_count - 1u];
            memset(&layer->routes[layer->route_count - 1u], 0,
                sizeof(layer->routes[layer->route_count - 1u]));
            --layer->route_count;
            forget_route_discovery(layer, destination_network);
            /* Explicit route withdrawal has the same recovery semantics as
             * a stopped egress or an aged router entry: accepted application
             * NPDUs remain queued while the remaining ports rediscover DNET. */
            for (size_t pending_index = 0u;
                 pending_index < layer->pending_count; ++pending_index) {
                if (layer->pending[pending_index].used != 0u &&
                    layer->pending[pending_index].destination_network ==
                        destination_network) {
                    (void)request_router_for_network(
                        layer, destination_network,
                        layer->pending[pending_index].source_network);
                }
            }
            return AVIC_BACNET_NETWORK_OK;
        }
    }
    return AVIC_BACNET_NETWORK_NO_ROUTE;
}

static avic_bacnet_network_route *find_route(
    avic_bacnet_network_layer *layer, uint16_t destination_network)
{
    if (layer == NULL) return NULL;
    for (size_t i = 0u; i < layer->route_count; ++i) {
        avic_bacnet_network_route *route = &layer->routes[i];
        if (route->enabled != 0u &&
            route->router_status == AVIC_BACNET_ROUTER_AVAILABLE &&
            route->destination_network == destination_network &&
            find_port(layer, route->egress_network) != NULL)
            return route;
    }
    return NULL;
}

/* Niagara's getRouter() returns Busy/Unknown routes, initiates connection
 * establishment for NotConnected, and treats Unavailable as no route.
 * Transit forwarding applies the stricter status checks in find_route(). */
static avic_bacnet_network_route *find_station_send_route(
    avic_bacnet_network_layer *layer, uint16_t destination_network)
{
    avic_bacnet_network_route *route =
        find_route_any(layer, destination_network);
    if (route == NULL || route->enabled == 0u ||
        route->router_status == AVIC_BACNET_ROUTER_UNAVAILABLE ||
        (route->learned != 0u &&
            route->router_status == AVIC_BACNET_ROUTER_BUSY) ||
        find_port(layer, route->egress_network) == NULL)
        return NULL;
    return route;
}

/* Niagara's getRouter() initiates EstablishConnectionToNetwork when a
 * learned router is marked NotConnected, then returns that router so the
 * application request is still sent. Its default termination time is 120 s. */
static void request_route_connection(
    avic_bacnet_network_route *route,
    avic_bacnet_network_layer_port *egress)
{
    uint8_t packet[16];
    BACNET_NPDU_DATA network_data;
    int header_length;
    if (route == NULL || egress == NULL || egress->send == NULL ||
        route->next_hop.mac_len == 0u ||
        route->next_hop.mac_len > MAX_MAC_LEN)
        return;
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ESTABLISH_CONNECTION_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    if (header_length <= 0 ||
        (size_t)header_length + 3u > sizeof(packet))
        return;
    packet[header_length] =
        (uint8_t)(route->destination_network >> 8);
    packet[header_length + 1u] =
        (uint8_t)route->destination_network;
    packet[header_length + 2u] =
        AVIC_BACNET_NETWORK_LAYER_DEFAULT_TERMINATION_SECONDS;
    (void)egress->send(egress->context, &route->next_hop, packet,
        (uint16_t)(header_length + 3u));
}

static void purge_expired_pending(
    avic_bacnet_network_layer *layer)
{
    size_t index = 0u;
    while (index < layer->pending_count) {
        avic_bacnet_pending_npdu *pending = &layer->pending[index];
        if (layer->now_ms >= pending->queued_at_ms &&
            layer->now_ms - pending->queued_at_ms >=
                AVIC_BACNET_NETWORK_LAYER_PENDING_LIFETIME_MS) {
            avic_bacnet_network_route *route =
                find_route(layer, pending->destination_network);
            avic_bacnet_network_result send_status =
                route != NULL ? send_pending_npdu(layer, pending, route) :
                AVIC_BACNET_NETWORK_NO_ROUTE;
            if (send_status == AVIC_BACNET_NETWORK_OK ||
                send_status == AVIC_BACNET_NETWORK_HOP_LIMIT ||
                send_status == AVIC_BACNET_NETWORK_MALFORMED_NPDU) {
                layer->pending[index] =
                    layer->pending[layer->pending_count - 1u];
                memset(&layer->pending[layer->pending_count - 1u], 0,
                    sizeof(layer->pending[layer->pending_count - 1u]));
                --layer->pending_count;
                continue;
            }
            if (pending->retry_count <
                AVIC_BACNET_NETWORK_LAYER_MAX_PENDING_RETRIES) {
                ++pending->retry_count;
                pending->queued_at_ms = layer->now_ms;
                if (route == NULL) {
                    avic_bacnet_network_route *known_route = find_route_any(
                        layer, pending->destination_network);
                    if (known_route == NULL ||
                        known_route->router_status != AVIC_BACNET_ROUTER_BUSY)
                        (void)request_router_for_network(
                            layer, pending->destination_network,
                            pending->source_network);
                }
                ++index;
            } else {
                layer->pending[index] =
                    layer->pending[layer->pending_count - 1u];
                memset(&layer->pending[layer->pending_count - 1u], 0,
                    sizeof(layer->pending[layer->pending_count - 1u]));
                --layer->pending_count;
            }
        } else {
            ++index;
        }
    }
}

static int queue_pending_npdu(
    avic_bacnet_network_layer *layer, uint16_t destination_network,
    const uint8_t *npdu, uint16_t npdu_length, int transit,
    uint16_t ingress_network, uint16_t source_network,
    const BACNET_ADDRESS *link_source)
{
    if (layer == NULL || npdu == NULL || npdu_length == 0u ||
        npdu_length > AVIC_BACNET_NETWORK_LAYER_MAX_PDU ||
        (transit != 0 && (link_source == NULL ||
            link_source->mac_len == 0u ||
            link_source->mac_len > MAX_MAC_LEN)))
        return 0;
    purge_expired_pending(layer);
    if (layer->pending_count >= AVIC_BACNET_NETWORK_LAYER_MAX_PENDING_NPDUS)
        return 0;
    avic_bacnet_pending_npdu *pending =
        &layer->pending[layer->pending_count++];
    memset(pending, 0, sizeof(*pending));
    pending->destination_network = destination_network;
    pending->npdu_length = npdu_length;
    pending->transit = transit != 0 ? 1u : 0u;
    pending->ingress_network = ingress_network;
    pending->source_network = source_network;
    if (link_source != NULL) pending->link_source = *link_source;
    pending->queued_at_ms = layer->now_ms;
    pending->used = 1u;
    memcpy(pending->npdu, npdu, npdu_length);
    return 1;
}

static void flush_pending_for_route(
    avic_bacnet_network_layer *layer, uint16_t destination_network)
{
    if (layer == NULL) return;
    avic_bacnet_network_route *route =
        find_route(layer, destination_network);
    if (route == NULL) return;
    avic_bacnet_network_layer_port *egress =
        find_port(layer, route->egress_network);
    if (egress == NULL) return;
    purge_expired_pending(layer);
    size_t index = 0u;
    while (index < layer->pending_count) {
        avic_bacnet_pending_npdu *pending = &layer->pending[index];
        if (pending->destination_network != destination_network) {
            ++index;
            continue;
        }
        avic_bacnet_network_result send_status =
            send_pending_npdu(layer, pending, route);
        if (send_status != AVIC_BACNET_NETWORK_OK &&
            send_status != AVIC_BACNET_NETWORK_HOP_LIMIT &&
            send_status != AVIC_BACNET_NETWORK_MALFORMED_NPDU) {
            ++index;
            continue;
        }
        layer->pending[index] = layer->pending[layer->pending_count - 1u];
        memset(&layer->pending[layer->pending_count - 1u], 0,
            sizeof(layer->pending[layer->pending_count - 1u]));
        --layer->pending_count;
    }
}

static void forget_route_discovery(
    avic_bacnet_network_layer *layer, uint16_t destination_network)
{
    if (layer == NULL) return;
    size_t index = 0u;
    while (index < layer->discovery_count) {
        avic_bacnet_network_discovery *entry = &layer->discoveries[index];
        if (entry->used != 0u &&
            entry->destination_network == destination_network) {
            *entry = layer->discoveries[layer->discovery_count - 1u];
            memset(&layer->discoveries[layer->discovery_count - 1u], 0,
                sizeof(layer->discoveries[layer->discovery_count - 1u]));
            --layer->discovery_count;
            continue;
        }
        ++index;
    }
}

static int request_router_for_network(
    avic_bacnet_network_layer *layer, uint16_t destination_network,
    uint16_t exclude_network)
{
    uint8_t packet[8];
    BACNET_NPDU_DATA network_data;
    BACNET_ADDRESS broadcast;
    int header_length;
    size_t slot = AVIC_BACNET_NETWORK_LAYER_MAX_DISCOVERIES;
    size_t index = 0u;
    if (layer == NULL || destination_network == 0u ||
        destination_network == BACNET_BROADCAST_NETWORK)
        return 0;

    /* Expire unanswered lookups so the bounded table cannot fill forever. */
    while (index < layer->discovery_count) {
        avic_bacnet_network_discovery *entry = &layer->discoveries[index];
        if (layer->now_ms >= entry->last_request_ms &&
            layer->now_ms - entry->last_request_ms >=
                AVIC_BACNET_NETWORK_LAYER_DISCOVERY_LIFETIME_MS) {
            *entry = layer->discoveries[layer->discovery_count - 1u];
            memset(&layer->discoveries[layer->discovery_count - 1u], 0,
                sizeof(layer->discoveries[layer->discovery_count - 1u]));
            --layer->discovery_count;
            continue;
        }
        if (entry->used != 0u &&
            entry->destination_network == destination_network &&
            entry->exclude_network == exclude_network) {
            if (layer->now_ms >= entry->last_request_ms &&
                layer->now_ms - entry->last_request_ms <
                    AVIC_BACNET_NETWORK_LAYER_DISCOVERY_RETRY_MS)
                return 0;
            entry->last_request_ms = layer->now_ms;
            slot = index;
            break;
        }
        ++index;
    }
    if (slot == AVIC_BACNET_NETWORK_LAYER_MAX_DISCOVERIES) {
        if (layer->discovery_count >=
            AVIC_BACNET_NETWORK_LAYER_MAX_DISCOVERIES)
            return 0;
        slot = layer->discovery_count++;
        memset(&layer->discoveries[slot], 0, sizeof(layer->discoveries[slot]));
        layer->discoveries[slot].destination_network = destination_network;
        layer->discoveries[slot].exclude_network = exclude_network;
        layer->discoveries[slot].last_request_ms = layer->now_ms;
        layer->discoveries[slot].used = 1u;
    }
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    if (header_length <= 0 || (size_t)header_length + 2u > sizeof(packet))
        return 0;
    packet[header_length] = (uint8_t)(destination_network >> 8);
    packet[header_length + 1u] = (uint8_t)destination_network;
    memset(&broadcast, 0, sizeof(broadcast));
    int sent = 0;
    for (size_t port_index = 0u; port_index < layer->port_count; ++port_index) {
        avic_bacnet_network_layer_port *port = &layer->ports[port_index];
        if (port->enabled != 0u &&
            port->network_number != exclude_network &&
            port->send(port->context, &broadcast, packet,
                (uint16_t)(header_length + 2)))
            sent = 1;
    }
    if (sent == 0) {
        /* Do not leave a rate-limit entry for a discovery packet that never
         * reached any link. A transiently unavailable set of ports must not
         * suppress the next application retry for the full retry interval. */
        if (slot < layer->discovery_count &&
            layer->discoveries[slot].used != 0u &&
            layer->discoveries[slot].destination_network ==
                destination_network &&
            layer->discoveries[slot].exclude_network == exclude_network) {
            layer->discoveries[slot] =
                layer->discoveries[layer->discovery_count - 1u];
            memset(&layer->discoveries[layer->discovery_count - 1u], 0,
                sizeof(layer->discoveries[layer->discovery_count - 1u]));
            --layer->discovery_count;
        }
    }
    return sent;
}


#define AVIC_BACNET_ROUTER_BUSY_TIMEOUT_MS 30000u

static int build_router_source_address(
    avic_bacnet_network_layer *layer, uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source,
    uint16_t *router_network, BACNET_ADDRESS *router_address)
{
    if (layer == NULL || link_source == NULL || decoded_source == NULL ||
        router_network == NULL || router_address == NULL)
        return 0;
    memset(router_address, 0, sizeof(*router_address));
    if (decoded_source->net != 0u && decoded_source->len != 0u) {
        if (decoded_source->len > MAX_MAC_LEN) return 0;
        *router_network = decoded_source->net;
        router_address->mac_len = decoded_source->len;
        memcpy(router_address->mac, decoded_source->adr,
            decoded_source->len);
    } else {
        *router_network = ingress_network;
        *router_address = *link_source;
    }
    return find_port(layer, *router_network) != NULL;
}

static int router_address_matches(
    const avic_bacnet_network_route *route, uint16_t router_network,
    const BACNET_ADDRESS *source)
{
    return route != NULL && source != NULL &&
        route->egress_network == router_network &&
        route->next_hop.mac_len == source->mac_len &&
        source->mac_len != 0u && source->mac_len <= MAX_MAC_LEN &&
        memcmp(route->next_hop.mac, source->mac, source->mac_len) == 0;
}

static void set_router_status(
    avic_bacnet_network_layer *layer, uint16_t destination_network,
    avic_bacnet_router_status status)
{
    for (size_t i = 0u; i < layer->route_count; ++i) {
        avic_bacnet_network_route *route = &layer->routes[i];
        if (route->destination_network != destination_network)
            continue;
        route->router_status = status;
        route->last_update_ms = layer->now_ms;
        route->busy_until_ms = status == AVIC_BACNET_ROUTER_BUSY ?
            router_busy_deadline(layer->now_ms) : 0u;
        if (status == AVIC_BACNET_ROUTER_AVAILABLE) {
            forget_route_discovery(layer, destination_network);
            flush_pending_for_route(layer, destination_network);
        }
        return;
    }
}

static void update_router_address(
    avic_bacnet_network_layer *layer, uint16_t destination_network,
    uint16_t router_network, const BACNET_ADDRESS *router_address)
{
    size_t pending_count = layer->pending_count;
    layer->pending_count = 0u;
    avic_bacnet_network_result status =
        avic_bacnet_network_layer_add_route(
            layer, destination_network, router_network, router_address);
    layer->pending_count = pending_count;
    if (status != AVIC_BACNET_NETWORK_OK) return;
    for (size_t i = 0u; i < layer->route_count; ++i) {
        if (layer->routes[i].destination_network == destination_network) {
            layer->routes[i].learned = 1u;
            break;
        }
    }
    set_router_status(layer, destination_network,
        AVIC_BACNET_ROUTER_NOT_CONNECTED);
}

static avic_bacnet_network_result process_router_busy_or_available(
    avic_bacnet_network_layer *layer, uint16_t router_network,
    const BACNET_ADDRESS *source, const uint8_t *payload,
    uint16_t payload_length, avic_bacnet_router_status status)
{
    if (layer == NULL || source == NULL || source->mac_len == 0u ||
        source->mac_len > MAX_MAC_LEN ||
        (payload_length != 0u && payload == NULL))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    if (payload_length == 0u) {
        for (size_t i = 0u; i < layer->route_count; ++i) {
            avic_bacnet_network_route *route = &layer->routes[i];
            if (!router_address_matches(route, router_network, source))
                continue;
            route->router_status = status;
            route->last_update_ms = layer->now_ms;
            route->busy_until_ms = status == AVIC_BACNET_ROUTER_BUSY ?
                router_busy_deadline(layer->now_ms) : 0u;
            if (status == AVIC_BACNET_ROUTER_AVAILABLE) {
                forget_route_discovery(layer, route->destination_network);
                flush_pending_for_route(layer, route->destination_network);
            }
        }
        return AVIC_BACNET_NETWORK_OK;
    }
    if ((payload_length & 1u) != 0u)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
        uint16_t dnet = (uint16_t)(
            ((uint16_t)payload[offset] << 8) | payload[offset + 1u]);
        if (dnet == 0u || dnet == BACNET_BROADCAST_NETWORK)
            return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    }
    /* Niagara's BBacnetNetworkLayer.processRouterBusyToNetwork and
     * processRouterAvailableToNetwork update an existing DNET entry or call
     * updateRouterAddress when the DNET is not yet known. Apply the whole
     * advertised list to a private candidate so route-capacity failure cannot
     * leave a partially learned/updated table. */
    avic_bacnet_network_layer candidate = *layer;
    /* add_route normally flushes pending NPDUs. Defer all replay I/O until
     * every DNET has been accepted and the candidate is published. */
    candidate.pending_count = 0u;
    for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
        uint16_t dnet = (uint16_t)(
            ((uint16_t)payload[offset] << 8) | payload[offset + 1u]);
        avic_bacnet_network_route *route = find_route_any(&candidate, dnet);

        if (route == NULL) {
            avic_bacnet_network_result add_status =
                avic_bacnet_network_layer_add_route(
                    &candidate, dnet, router_network, source);
            if (add_status == AVIC_BACNET_NETWORK_DUPLICATE_NETWORK)
                continue; /* A configured local port is directly connected. */
            if (add_status != AVIC_BACNET_NETWORK_OK)
                return add_status;
            route = find_route_any(&candidate, dnet);
            if (route != NULL) route->learned = 1u;
        } else if (!router_address_matches(route, router_network, source)) {
            /* Do not let an unrelated router replace an established next hop. */
            continue;
        }

        if (route == NULL)
            return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
        route->router_status = status;
        route->last_update_ms = candidate.now_ms;
        route->busy_until_ms = status == AVIC_BACNET_ROUTER_BUSY ?
            router_busy_deadline(candidate.now_ms) : 0u;
        forget_route_discovery(&candidate, dnet);
    }

    /* Restore the untouched accepted queue and publish all route changes
     * before replaying any queued application NPDU. */
    candidate.pending_count = layer->pending_count;
    *layer = candidate;
    if (status == AVIC_BACNET_ROUTER_AVAILABLE) {
        for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
            uint16_t dnet = (uint16_t)(
                ((uint16_t)payload[offset] << 8) | payload[offset + 1u]);
            avic_bacnet_network_route *route = find_route_any(layer, dnet);
            if (router_address_matches(route, router_network, source))
                flush_pending_for_route(layer, dnet);
        }
    }
    return AVIC_BACNET_NETWORK_OK;
}

static avic_bacnet_network_result process_router_reject(
    avic_bacnet_network_layer *layer, const uint8_t *payload,
    uint16_t payload_length)
{
    if (payload == NULL || payload_length != 3u)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    uint16_t dnet = (uint16_t)(
        ((uint16_t)payload[1] << 8) | payload[2]);
    if (dnet == 0u || dnet == BACNET_BROADCAST_NETWORK)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    if (payload[0] == NETWORK_REJECT_NO_ROUTE) {
        set_router_status(layer, dnet, AVIC_BACNET_ROUTER_UNAVAILABLE);
    } else if (payload[0] == NETWORK_REJECT_ROUTER_BUSY) {
        set_router_status(layer, dnet, AVIC_BACNET_ROUTER_BUSY);
    }
    return AVIC_BACNET_NETWORK_OK;
}

static avic_bacnet_network_result forward_network_message_to_peer_ports(
    avic_bacnet_network_layer *layer, uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source,
    const BACNET_NPDU_DATA *network_data,
    const uint8_t *payload, uint16_t payload_length)
{
    uint8_t packet[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    BACNET_ADDRESS routed_source, broadcast;
    int header_length;
    int failed = 0;
    if (layer == NULL || link_source == NULL || decoded_source == NULL ||
        network_data == NULL || link_source->mac_len == 0u ||
        link_source->mac_len > MAX_MAC_LEN ||
        decoded_source->len > MAX_MAC_LEN ||
        (payload_length != 0u && payload == NULL))
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    memset(&routed_source, 0, sizeof(routed_source));
    if (decoded_source->net != 0u && decoded_source->len != 0u) {
        routed_source = *decoded_source;
    } else {
        routed_source.net = ingress_network;
        routed_source.len = link_source->mac_len;
        memcpy(routed_source.adr, link_source->mac, link_source->mac_len);
    }
    header_length = npdu_encode_pdu(
        packet, NULL, &routed_source, network_data);
    if (header_length <= 0 ||
        (size_t)header_length + payload_length > sizeof(packet))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    if (payload_length != 0u)
        memcpy(packet + header_length, payload, payload_length);
    memset(&broadcast, 0, sizeof(broadcast));
    for (size_t i = 0u; i < layer->port_count; ++i) {
        avic_bacnet_network_layer_port *port = &layer->ports[i];
        if (port->enabled != 0u &&
            port->network_number != ingress_network &&
            !port->send(port->context, &broadcast, packet,
                (uint16_t)((size_t)header_length + payload_length)))
            failed = 1;
    }
    return failed ? AVIC_BACNET_NETWORK_DELIVERY_FAILED :
        AVIC_BACNET_NETWORK_OK;
}

static avic_bacnet_network_result learn_router_table(
    avic_bacnet_network_layer *layer,
    uint16_t router_network,
    const BACNET_ADDRESS *router,
    const uint8_t *payload,
    uint16_t payload_length)
{
    uint16_t offset = 1u;
    uint8_t count;
    if (payload == NULL || payload_length < 1u ||
        router == NULL || router->mac_len == 0u ||
        router->mac_len > MAX_MAC_LEN)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    count = payload[0];

    /* Niagara's BBacnetRouterEntry wire shape is DNET(2), portId(1),
     * portInfoLength(1), portInfo(n). A zero portId removes the DNET. */
    for (uint16_t i = 0u; i < count; ++i) {
        uint8_t info_length;
        if ((uint16_t)(payload_length - offset) < 4u)
            return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
        info_length = payload[offset + 3u];
        if ((uint16_t)(payload_length - offset - 4u) < info_length)
            return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
        offset = (uint16_t)(offset + 4u + info_length);
    }
    if (offset != payload_length)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;

    /* Apply all updates on a private snapshot: malformed/capacity errors
     * cannot expose a partially changed router table. */
    avic_bacnet_network_layer candidate = *layer;
    /* Build the candidate table without I/O side effects. Initialize-
     * Routing-Table entries remain UNKNOWN; pending traffic is released only
     * by a subsequent I-Am-Router or Router-Available confirmation. */
    candidate.discovery_count = 0u;
    candidate.pending_count = 0u;
    offset = 1u;
    for (uint16_t i = 0u; i < count; ++i) {
        uint16_t network_number = (uint16_t)(
            ((uint16_t)payload[offset] << 8) | payload[offset + 1u]);
        uint8_t remote_port_id = payload[offset + 2u];
        uint8_t info_length = payload[offset + 3u];
        if (network_number == 0u ||
            network_number == BACNET_BROADCAST_NETWORK)
            return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
        if (remote_port_id == 0u) {
            avic_bacnet_network_result status =
                avic_bacnet_network_layer_remove_route(
                    &candidate, network_number);
            if (status != AVIC_BACNET_NETWORK_OK &&
                status != AVIC_BACNET_NETWORK_NO_ROUTE)
                return status;
        } else {
            avic_bacnet_network_result status =
                avic_bacnet_network_layer_add_route(
                    &candidate, network_number, router_network, router);
            if (status != AVIC_BACNET_NETWORK_OK &&
                status != AVIC_BACNET_NETWORK_DUPLICATE_NETWORK)
                return status;
            if (status == AVIC_BACNET_NETWORK_OK) {
                for (size_t route_index = 0u;
                     route_index < candidate.route_count; ++route_index) {
                    if (candidate.routes[route_index].destination_network ==
                        network_number) {
                        candidate.routes[route_index].learned = 1u;
                        break;
                    }
                }
            }
            for (size_t route_index = 0u;
                 route_index < candidate.route_count; ++route_index) {
                avic_bacnet_network_route *route =
                    &candidate.routes[route_index];
                if (route->destination_network == network_number) {
                    route->port_info_length = info_length;
                    memset(route->port_info, 0, sizeof(route->port_info));
                    if (info_length != 0u)
                        memcpy(route->port_info, payload + offset + 4u,
                            info_length);
                    break;
                }
            }
        }
        offset = (uint16_t)(offset + 4u + info_length);
    }
    memcpy(layer->routes, candidate.routes, sizeof(layer->routes));
    layer->route_count = candidate.route_count;

    /* Commit route status only after the complete Initialize-Routing-Table
     * was accepted. These entries remain UNKNOWN until a router availability
     * message confirms that the advertised path can carry traffic. */
    offset = 1u;
    for (uint16_t i = 0u; i < count; ++i) {
        uint16_t network_number = (uint16_t)(
            ((uint16_t)payload[offset] << 8) | payload[offset + 1u]);
        uint8_t remote_port_id = payload[offset + 2u];
        uint8_t info_length = payload[offset + 3u];
        if (remote_port_id != 0u) {
            /* Niagara's Initialize-Routing-Table entries start UNKNOWN.
             * They are not used for forwarding until I-Am-Router or
             * Router-Available confirms the path. */
            for (size_t route_index = 0u;
                 route_index < layer->route_count; ++route_index) {
                avic_bacnet_network_route *route =
                    &layer->routes[route_index];
                if (route->destination_network == network_number) {
                    route->router_status = AVIC_BACNET_ROUTER_UNKNOWN;
                    route->busy_until_ms = 0u;
                    break;
                }
            }
        }
        offset = (uint16_t)(offset + 4u + info_length);
    }
    return AVIC_BACNET_NETWORK_OK;
}

static avic_bacnet_network_result reply_init_routing_table_ack(
    avic_bacnet_network_layer *layer,
    uint16_t router_network,
    const BACNET_ADDRESS *router_address,
    int include_local_table)
{
    uint8_t response[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    BACNET_NPDU_DATA response_data;
    int header_length;
    avic_bacnet_network_layer_port *reply_port;
    size_t entry_count = 0u;
    size_t table_bytes = 0u;
    if (router_address == NULL || router_address->mac_len == 0u ||
        router_address->mac_len > MAX_MAC_LEN)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    reply_port = find_port(layer, router_network);
    if (reply_port == NULL) return AVIC_BACNET_NETWORK_NO_ROUTE;

    npdu_encode_npdu_network(&response_data,
        NETWORK_MESSAGE_INIT_RT_TABLE_ACK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        response, NULL, NULL, &response_data);
    if (header_length <= 0 ||
        (size_t)header_length + 1u > sizeof(response))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;

    if (include_local_table) {
        for (size_t i = 0u; i < layer->port_count; ++i) {
            if (layer->ports[i].enabled != 0u) {
                ++entry_count;
                table_bytes += 4u;
            }
        }
        for (size_t i = 0u; i < layer->route_count; ++i) {
            const avic_bacnet_network_route *route = &layer->routes[i];
            if (route->enabled != 0u &&
                find_port(layer, route->egress_network) != NULL) {
                ++entry_count;
                table_bytes += 4u + route->port_info_length;
            }
        }
    }
    if (entry_count > UINT8_MAX ||
        table_bytes > sizeof(response) ||
        (size_t)header_length + 1u + table_bytes > sizeof(response))
        return AVIC_BACNET_NETWORK_CAPACITY;

    size_t cursor = (size_t)header_length;
    response[cursor++] = (uint8_t)entry_count;
    if (include_local_table) {
        for (size_t i = 0u; i < layer->port_count; ++i) {
            const avic_bacnet_network_layer_port *port = &layer->ports[i];
            if (port->enabled == 0u) continue;
            response[cursor++] = (uint8_t)(port->network_number >> 8);
            response[cursor++] = (uint8_t)port->network_number;
            response[cursor++] = port->port_id;
            response[cursor++] = 0u; /* no proprietary portInfo bytes */
        }
        for (size_t i = 0u; i < layer->route_count; ++i) {
            const avic_bacnet_network_route *route = &layer->routes[i];
            avic_bacnet_network_layer_port *egress;
            if (route->enabled == 0u) continue;
            egress = find_port(layer, route->egress_network);
            if (egress == NULL) continue;
            response[cursor++] = (uint8_t)(route->destination_network >> 8);
            response[cursor++] = (uint8_t)route->destination_network;
            response[cursor++] = egress->port_id;
            response[cursor++] = route->port_info_length;
            if (route->port_info_length != 0u) {
                memcpy(response + cursor, route->port_info,
                    route->port_info_length);
                cursor += route->port_info_length;
            }
        }
    }
    return reply_port->send(reply_port->context, router_address, response,
        (uint16_t)cursor)
        ? AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
}

avic_bacnet_network_result avic_bacnet_network_layer_announce_port(
    avic_bacnet_network_layer *layer,
    uint16_t network_number)
{
    uint8_t router_message[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    uint8_t number_message[16];
    BACNET_ADDRESS broadcast;
    BACNET_NPDU_DATA network_data;
    avic_bacnet_network_layer_port *port;
    uint16_t announced[AVIC_BACNET_NETWORK_LAYER_MAX_PORTS +
        AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES];
    size_t announced_count = 0u;
    int header_length;

    if (layer == NULL || network_number == 0u)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    port = find_port(layer, network_number);
    if (port == NULL || port->enabled == 0u)
        return AVIC_BACNET_NETWORK_NO_ROUTE;
    memset(&broadcast, 0, sizeof(broadcast));

    for (size_t i = 0u; i < layer->port_count; ++i) {
        const avic_bacnet_network_layer_port *candidate = &layer->ports[i];
        if (candidate->enabled == 0u ||
            candidate->network_number == network_number)
            continue;
        announced[announced_count++] = candidate->network_number;
    }
    for (size_t i = 0u; i < layer->route_count; ++i) {
        const avic_bacnet_network_route *route = &layer->routes[i];
        int duplicate = 0;
        if (route->enabled == 0u ||
            route->egress_network == network_number ||
            find_port(layer, route->egress_network) == NULL)
            continue;
        for (size_t j = 0u; j < announced_count; ++j)
            if (announced[j] == route->destination_network) duplicate = 1;
        if (!duplicate) announced[announced_count++] = route->destination_network;
    }

    if (announced_count != 0u) {
        npdu_encode_npdu_network(&network_data,
            NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
            MESSAGE_PRIORITY_NORMAL);
        header_length = npdu_encode_pdu(
            router_message, NULL, NULL, &network_data);
        if (header_length <= 0 ||
            (size_t)header_length + announced_count * 2u >
                sizeof(router_message))
            return AVIC_BACNET_NETWORK_CAPACITY;
        size_t cursor = (size_t)header_length;
        for (size_t i = 0u; i < announced_count; ++i) {
            router_message[cursor++] = (uint8_t)(announced[i] >> 8);
            router_message[cursor++] = (uint8_t)announced[i];
        }
        if (!port->send(port->context, &broadcast, router_message,
                (uint16_t)cursor))
            return AVIC_BACNET_NETWORK_DELIVERY_FAILED;
    }

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_NETWORK_NUMBER_IS, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        number_message, NULL, NULL, &network_data);
    if (header_length <= 0 ||
        (size_t)header_length + 3u > sizeof(number_message))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    number_message[header_length] = (uint8_t)(network_number >> 8);
    number_message[header_length + 1u] = (uint8_t)network_number;
    number_message[header_length + 2u] = NETWORK_NUMBER_CONFIGURED;
    return port->send(port->context, &broadcast, number_message,
        (uint16_t)(header_length + 3u))
        ? AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
}

static avic_bacnet_network_result reply_network_reject(
    avic_bacnet_network_layer *layer, uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source, uint16_t rejected_network,
    uint8_t reject_reason)
{
    BACNET_ADDRESS reply_destination;
    BACNET_NPDU_DATA response_data;
    uint8_t reject_payload[3];
    if (layer == NULL || link_source == NULL || decoded_source == NULL ||
        link_source->mac_len == 0u || link_source->mac_len > MAX_MAC_LEN ||
        decoded_source->len > MAX_MAC_LEN)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;

    memset(&reply_destination, 0, sizeof(reply_destination));
    if (decoded_source->net != 0u && decoded_source->len != 0u) {
        reply_destination = *decoded_source;
        reply_destination.mac_len = decoded_source->len;
        memcpy(reply_destination.mac, decoded_source->adr,
            decoded_source->len);
    } else {
        reply_destination.net = ingress_network;
        reply_destination.mac_len = link_source->mac_len;
        memcpy(reply_destination.mac, link_source->mac,
            link_source->mac_len);
    }
    npdu_encode_npdu_network(&response_data,
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    reject_payload[0] = reject_reason;
    reject_payload[1] = (uint8_t)(rejected_network >> 8);
    reject_payload[2] = (uint8_t)rejected_network;
    return avic_bacnet_network_layer_send(
        layer, &reply_destination, &response_data,
        reject_payload, sizeof(reject_payload)) > 0 ?
        AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
}

static avic_bacnet_network_result reply_network_number_is(
    avic_bacnet_network_layer *layer,
    uint16_t ingress_network,
    const BACNET_ADDRESS *link_source)
{
    uint8_t response[16];
    BACNET_ADDRESS broadcast;
    BACNET_NPDU_DATA response_data;
    int header_length;
    avic_bacnet_network_layer_port *ingress;
    if (link_source == NULL || link_source->mac_len == 0u)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    ingress = find_port(layer, ingress_network);
    if (ingress == NULL) return AVIC_BACNET_NETWORK_NO_ROUTE;
    memset(&broadcast, 0, sizeof(broadcast));
    npdu_encode_npdu_network(&response_data,
        NETWORK_MESSAGE_NETWORK_NUMBER_IS, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        response, NULL, NULL, &response_data);
    if (header_length <= 0 ||
        (size_t)header_length + 3u > sizeof(response))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    response[header_length] = (uint8_t)(ingress_network >> 8);
    response[header_length + 1] = (uint8_t)ingress_network;
    response[header_length + 2] = 1u; /* configured network number */
    return ingress->send(ingress->context, &broadcast, response,
        (uint16_t)(header_length + 3u))
        ? AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
}

static avic_bacnet_network_result reply_who_is_router(
    avic_bacnet_network_layer *layer,
    uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source,
    const uint8_t *payload,
    uint16_t payload_length)
{
    uint16_t requested_network = 0u;
    uint16_t reply_network = decoded_source != NULL &&
        decoded_source->net != 0u ? decoded_source->net : ingress_network;
    uint16_t advertised[AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES];
    size_t advertised_count = 0u;
    uint8_t response[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    BACNET_ADDRESS broadcast;
    BACNET_NPDU_DATA response_data;
    int header_length;

    if (link_source == NULL || decoded_source == NULL ||
        link_source->mac_len == 0u ||
        link_source->mac_len > MAX_MAC_LEN ||
        decoded_source->len > MAX_MAC_LEN ||
        (payload_length != 0u && payload_length != 2u))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;

    if (payload_length == 2u) {
        requested_network = (uint16_t)(
            ((uint16_t)payload[0] << 8) | payload[1]);
        if (requested_network == 0u ||
            requested_network == BACNET_BROADCAST_NETWORK)
            return AVIC_BACNET_NETWORK_MALFORMED_NPDU;

        avic_bacnet_network_layer_port *direct =
            find_port_any(layer, requested_network);
        if (direct != NULL) {
            if (direct->enabled == 0u ||
                direct->network_number == reply_network)
                return AVIC_BACNET_NETWORK_OK;
            advertised[advertised_count++] = requested_network;
        } else {
            avic_bacnet_network_route *route = NULL;
            for (size_t i = 0u; i < layer->route_count; ++i) {
                if (layer->routes[i].enabled != 0u &&
                    layer->routes[i].destination_network == requested_network &&
                    find_port(layer, layer->routes[i].egress_network) != NULL) {
                    route = &layer->routes[i];
                    break;
                }
            }
            if (route != NULL) {
                if (route->egress_network == ingress_network)
                    return AVIC_BACNET_NETWORK_OK;
                advertised[advertised_count++] = requested_network;
            } else {
                /* Niagara forwards an unknown DNET lookup to every other
                 * link, preserving the original SNET/SADR identity. */
                BACNET_ADDRESS routed_source;
                memset(&routed_source, 0, sizeof(routed_source));
                if (decoded_source->net != 0u && decoded_source->len != 0u) {
                    routed_source = *decoded_source;
                } else {
                    routed_source.net = ingress_network;
                    routed_source.len = link_source->mac_len;
                    memcpy(routed_source.adr, link_source->mac,
                        link_source->mac_len);
                }
                npdu_encode_npdu_network(&response_data,
                    NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, false,
                    MESSAGE_PRIORITY_NORMAL);
                header_length = npdu_encode_pdu(
                    response, NULL, &routed_source, &response_data);
                if (header_length <= 0 ||
                    (size_t)header_length + 2u > sizeof(response))
                    return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
                response[header_length] =
                    (uint8_t)(requested_network >> 8);
                response[header_length + 1u] = (uint8_t)requested_network;
                memset(&broadcast, 0, sizeof(broadcast));
                int failed = 0;
                for (size_t i = 0u; i < layer->port_count; ++i) {
                    avic_bacnet_network_layer_port *port = &layer->ports[i];
                    if (port->enabled != 0u &&
                        port->network_number != ingress_network &&
                        !port->send(port->context, &broadcast, response,
                            (uint16_t)(header_length + 2)))
                        failed = 1;
                }
                return failed ? AVIC_BACNET_NETWORK_DELIVERY_FAILED :
                    AVIC_BACNET_NETWORK_OK;
            }
        }
    } else {
        /* An unqualified Who-Is-Router request is answered with the remote
         * DNETs reachable through routes other than the ingress port. */
        for (size_t i = 0u; i < layer->route_count; ++i) {
            const avic_bacnet_network_route *route = &layer->routes[i];
            if (route->enabled == 0u ||
                route->egress_network == ingress_network ||
                find_port(layer, route->egress_network) == NULL)
                continue;
            if (advertised_count < AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES)
                advertised[advertised_count++] = route->destination_network;
        }
        if (advertised_count == 0u)
            return AVIC_BACNET_NETWORK_OK;
    }

    npdu_encode_npdu_network(&response_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        response, NULL, NULL, &response_data);
    if (header_length <= 0 ||
        (size_t)header_length + advertised_count * 2u > sizeof(response))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    for (size_t i = 0u; i < advertised_count; ++i) {
        response[header_length + i * 2u] =
            (uint8_t)(advertised[i] >> 8);
        response[header_length + i * 2u + 1u] =
            (uint8_t)advertised[i];
    }
    avic_bacnet_network_layer_port *reply_port =
        find_port(layer, reply_network);
    if (reply_port == NULL) return AVIC_BACNET_NETWORK_OK;
    memset(&broadcast, 0, sizeof(broadcast));
    return reply_port->send(reply_port->context, &broadcast, response,
        (uint16_t)((size_t)header_length + advertised_count * 2u))
        ? AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
}

static void build_source_address(
    BACNET_ADDRESS *routed_source,
    uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source)
{
    memset(routed_source, 0, sizeof(*routed_source));
    if (decoded_source->net != 0u && decoded_source->len != 0u) {
        *routed_source = *decoded_source;
        return;
    }
    if (ingress_network == 0u || link_source->mac_len == 0u) return;
    routed_source->net = ingress_network;
    routed_source->len = link_source->mac_len;
    memcpy(routed_source->adr, link_source->mac, link_source->mac_len);
}

static void build_station_source(
    BACNET_ADDRESS *station_source,
    uint16_t ingress_network,
    const BACNET_ADDRESS *link_source,
    const BACNET_ADDRESS *decoded_source)
{
    *station_source = *link_source;
    if (decoded_source->net != 0u) {
        /* Preserve previous-hop MAC for replies, but expose original SNET/SADR. */
        station_source->net = decoded_source->net;
        station_source->len = decoded_source->len;
        memcpy(station_source->adr, decoded_source->adr,
            decoded_source->len);
    } else {
        station_source->net = ingress_network;
    }
}

static avic_bacnet_network_result forward_one(
    avic_bacnet_network_layer_port *egress,
    const BACNET_ADDRESS *link_destination,
    const BACNET_ADDRESS *routed_source,
    const BACNET_NPDU_DATA *received_npdu_data,
    const uint8_t *apdu,
    uint16_t apdu_length,
    const BACNET_ADDRESS *routed_destination,
    int decrement_hop_count)
{
    uint8_t outgoing[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    BACNET_NPDU_DATA outgoing_data = *received_npdu_data;
    BACNET_ADDRESS destination;
    BACNET_ADDRESS source;
    int header_length;
    size_t total_length;

    if (decrement_hop_count != 0) {
        /* Niagara decrements a routed NPDU and drops it when the
         * resulting hop count reaches zero. */
        if (received_npdu_data->hop_count <= 1u)
            return AVIC_BACNET_NETWORK_HOP_LIMIT;
        outgoing_data.hop_count =
            (uint8_t)(received_npdu_data->hop_count - 1u);
    }
    source = *routed_source;
    if (routed_destination != NULL) {
        destination = *routed_destination;
        header_length = npdu_encode_pdu(
            NULL, &destination, &source, &outgoing_data);
    } else {
        header_length = npdu_encode_pdu(
            NULL, NULL, &source, &outgoing_data);
    }
    if (header_length <= 0 ||
        (size_t)header_length + apdu_length > sizeof(outgoing))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    if (routed_destination != NULL) {
        header_length = npdu_encode_pdu(
            outgoing, &destination, &source, &outgoing_data);
    } else {
        header_length = npdu_encode_pdu(
            outgoing, NULL, &source, &outgoing_data);
    }
    if (header_length <= 0) return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    total_length = (size_t)header_length + apdu_length;
    if (apdu_length != 0u)
        memcpy(outgoing + header_length, apdu, apdu_length);
    if (!egress->send(egress->context, link_destination,
            outgoing, (uint16_t)total_length))
        return AVIC_BACNET_NETWORK_DELIVERY_FAILED;
    return AVIC_BACNET_NETWORK_OK;
}

static avic_bacnet_network_result send_pending_npdu(
    avic_bacnet_network_layer *layer,
    avic_bacnet_pending_npdu *pending,
    avic_bacnet_network_route *route)
{
    if (layer == NULL || pending == NULL || route == NULL ||
        pending->npdu_length == 0u ||
        pending->npdu_length > AVIC_BACNET_NETWORK_LAYER_MAX_PDU)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    avic_bacnet_network_layer_port *egress =
        find_port(layer, route->egress_network);
    if (egress == NULL) return AVIC_BACNET_NETWORK_NO_ROUTE;
    if (pending->transit == 0u) {
        return egress->send(egress->context, &route->next_hop,
            pending->npdu, pending->npdu_length) ?
            AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
    }

    BACNET_ADDRESS destination, decoded_source, routed_source;
    BACNET_ADDRESS link_destination = route->next_hop;
    BACNET_NPDU_DATA npdu_data;
    int apdu_offset = bacnet_npdu_decode(
        pending->npdu, pending->npdu_length,
        &destination, &decoded_source, &npdu_data);
    if (apdu_offset <= 0 ||
        destination.net != pending->destination_network ||
        destination.net == 0u ||
        destination.net == BACNET_BROADCAST_NETWORK ||
        destination.len > MAX_MAC_LEN)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    build_source_address(&routed_source, pending->ingress_network,
        &pending->link_source, &decoded_source);
    return forward_one(
        egress, &link_destination, &routed_source, &npdu_data,
        pending->npdu + apdu_offset,
        (uint16_t)(pending->npdu_length - (uint16_t)apdu_offset),
        &destination, 1);
}

avic_bacnet_network_result avic_bacnet_network_layer_receive(
    avic_bacnet_network_layer *layer,
    uint16_t ingress_network,
    const BACNET_ADDRESS *source,
    const uint8_t *npdu,
    uint16_t npdu_length)
{
    BACNET_ADDRESS destination;
    BACNET_ADDRESS decoded_source;
    BACNET_ADDRESS routed_source;
    BACNET_NPDU_DATA npdu_data;
    int apdu_offset;
    uint16_t apdu_length;

    if (layer == NULL || source == NULL || source->mac_len == 0u ||
        source->mac_len > MAX_MAC_LEN || source->len > 6u ||
        npdu == NULL || npdu_length < 2u ||
        npdu_length > AVIC_BACNET_NETWORK_LAYER_MAX_PDU)
        return AVIC_BACNET_NETWORK_INVALID_ARGUMENT;
    if (find_port(layer, ingress_network) == NULL)
        return AVIC_BACNET_NETWORK_NO_ROUTE;

    memset(&destination, 0, sizeof(destination));
    memset(&decoded_source, 0, sizeof(decoded_source));
    memset(&npdu_data, 0, sizeof(npdu_data));
    apdu_offset = bacnet_npdu_decode(
        npdu, npdu_length, &destination, &decoded_source, &npdu_data);
    /* BACnet DADR/SADR are bounded to six octets; MAX_MAC_LEN is a
     * link-layer storage bound and is deliberately not used for NPDU addresses. */
    if (apdu_offset <= 0 || apdu_offset > npdu_length ||
        destination.len > 6u ||
        decoded_source.len > 6u ||
        (decoded_source.net != 0u && decoded_source.len == 0u) ||
        (destination.net == BACNET_BROADCAST_NETWORK &&
         destination.len != 0u))
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    apdu_length = (uint16_t)(npdu_length - (uint16_t)apdu_offset);

    /* Network-layer messages are consumed by the Station/router control
     * path. Never misdeliver them to an APDU service handler. */
    if (npdu_data.network_layer_message) {
        uint16_t payload_length =
            (uint16_t)(npdu_length - (uint16_t)apdu_offset);
        uint16_t router_network = ingress_network;
        BACNET_ADDRESS router_address;
        int router_source_valid = build_router_source_address(
            layer, ingress_network, source, &decoded_source,
            &router_network, &router_address);
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK) {
            if ((payload_length & 1u) != 0u || source->mac_len == 0u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            /* Validate and learn the complete DNET list atomically. */
            for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
                uint16_t advertised_network = (uint16_t)(
                    ((uint16_t)npdu[apdu_offset + offset] << 8) |
                    npdu[apdu_offset + offset + 1u]);
                if (advertised_network == 0u ||
                    advertised_network == BACNET_BROADCAST_NETWORK)
                    return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            }
            if (router_source_valid != 0) {
                avic_bacnet_network_layer candidate = *layer;
                candidate.discovery_count = 0u;
                candidate.pending_count = 0u;
                for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
                    uint16_t advertised_network = (uint16_t)(
                        ((uint16_t)npdu[apdu_offset + offset] << 8) |
                        npdu[apdu_offset + offset + 1u]);
                    avic_bacnet_network_result route_status =
                        avic_bacnet_network_layer_add_route(
                            &candidate, advertised_network, router_network,
                            &router_address);
                    if (route_status != AVIC_BACNET_NETWORK_OK &&
                        route_status != AVIC_BACNET_NETWORK_DUPLICATE_NETWORK)
                        return route_status;
                    if (route_status == AVIC_BACNET_NETWORK_OK) {
                        for (size_t route_index = 0u;
                             route_index < candidate.route_count; ++route_index) {
                            if (candidate.routes[route_index].destination_network ==
                                advertised_network) {
                                candidate.routes[route_index].learned = 1u;
                                break;
                            }
                        }
                    }
                }
                memcpy(layer->routes, candidate.routes, sizeof(layer->routes));
                layer->route_count = candidate.route_count;
                for (uint16_t offset = 0u; offset < payload_length; offset += 2u) {
                    uint16_t advertised_network = (uint16_t)(
                        ((uint16_t)npdu[apdu_offset + offset] << 8) |
                        npdu[apdu_offset + offset + 1u]);
                    forget_route_discovery(layer, advertised_network);
                    flush_pending_for_route(layer, advertised_network);
                }
            }
            if (payload_length == 0u)
                return AVIC_BACNET_NETWORK_OK;
            return forward_network_message_to_peer_ports(
                layer, ingress_network, source, &decoded_source,
                &npdu_data, npdu + apdu_offset, payload_length);
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_I_COULD_BE_ROUTER_TO_NETWORK) {
            if (payload_length != 2u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            uint16_t destination_network = (uint16_t)(
                ((uint16_t)npdu[apdu_offset] << 8) |
                npdu[apdu_offset + 1u]);
            if (destination_network == 0u ||
                destination_network == BACNET_BROADCAST_NETWORK)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            if (router_source_valid != 0)
                update_router_address(layer, destination_network,
                    router_network, &router_address);
            return AVIC_BACNET_NETWORK_OK;
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK) {
            {
                avic_bacnet_network_result status =
                    router_source_valid != 0 ?
                    process_router_busy_or_available(
                        layer, router_network, &router_address,
                        npdu + apdu_offset, payload_length,
                        AVIC_BACNET_ROUTER_BUSY) :
                    AVIC_BACNET_NETWORK_OK;
                if (status != AVIC_BACNET_NETWORK_OK) return status;
                return forward_network_message_to_peer_ports(
                    layer, ingress_network, source, &decoded_source,
                    &npdu_data, npdu + apdu_offset, payload_length);
            }
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK) {
            {
                avic_bacnet_network_result status =
                    router_source_valid != 0 ?
                    process_router_busy_or_available(
                        layer, router_network, &router_address,
                        npdu + apdu_offset, payload_length,
                        AVIC_BACNET_ROUTER_AVAILABLE) :
                    AVIC_BACNET_NETWORK_OK;
                if (status != AVIC_BACNET_NETWORK_OK) return status;
                return forward_network_message_to_peer_ports(
                    layer, ingress_network, source, &decoded_source,
                    &npdu_data, npdu + apdu_offset, payload_length);
            }
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK) {
            return router_source_valid != 0 ?
                process_router_reject(
                    layer, npdu + apdu_offset, payload_length) :
                AVIC_BACNET_NETWORK_OK;
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_INIT_RT_TABLE) {
            const uint8_t *table = npdu + apdu_offset;
            if (payload_length < 1u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            if (router_source_valid == 0)
                return AVIC_BACNET_NETWORK_OK;
            if (payload_length == 1u && table[0] == 0u)
                return reply_init_routing_table_ack(
                    layer, router_network, &router_address, 1);
            avic_bacnet_network_result status = learn_router_table(
                layer, router_network, &router_address, table, payload_length);
            if (status != AVIC_BACNET_NETWORK_OK) return status;
            /* Acknowledge the complete routing-table update before emitting
             * any follow-up discovery traffic. Niagara treats the table ACK
             * as the response to this request; a withdrawn DNET then triggers
             * a fresh Who-Is-Router while queued application traffic remains. */
            status = reply_init_routing_table_ack(
                layer, router_network, &router_address, 0);
            if (status != AVIC_BACNET_NETWORK_OK) return status;
            uint16_t cursor = 1u;
            for (uint16_t i = 0u; i < table[0]; ++i) {
                uint16_t network_number = (uint16_t)(
                    ((uint16_t)table[cursor] << 8) | table[cursor + 1u]);
                uint8_t remote_port_id = table[cursor + 2u];
                uint8_t info_length = table[cursor + 3u];
                if (remote_port_id == 0u) {
                    forget_route_discovery(layer, network_number);
                    for (size_t pending_index = 0u;
                         pending_index < layer->pending_count; ++pending_index) {
                        avic_bacnet_pending_npdu *pending =
                            &layer->pending[pending_index];
                        if (pending->used != 0u &&
                            pending->destination_network == network_number) {
                            (void)request_router_for_network(
                                layer, network_number, pending->source_network);
                            /* Each pending NPDU may have originated on a
                             * different local BACnet network. Restart one
                             * discovery per (DNET, source network), as the
                             * Network Layer does for route withdrawal. */
                        }
                    }
                }
                cursor = (uint16_t)(cursor + 4u + info_length);
            }
            return AVIC_BACNET_NETWORK_OK;
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_INIT_RT_TABLE_ACK) {
            /* Niagara logs this acknowledgement but does not learn routes
             * from it; only Initialize-Routing-Table updates the table. */
            return AVIC_BACNET_NETWORK_OK;
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK) {
            return reply_who_is_router(layer, ingress_network, source,
                &decoded_source, npdu + apdu_offset, payload_length);
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_WHAT_IS_NETWORK_NUMBER) {
            if (payload_length != 0u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            /* These number-management messages are link-local and shall
             * never carry routed SNET/SADR or DNET/DADR fields. */
            if (destination.net != 0u || destination.len != 0u ||
                decoded_source.net != 0u || decoded_source.len != 0u)
                return AVIC_BACNET_NETWORK_OK;
            return reply_network_number_is(layer, ingress_network, source);
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_ESTABLISH_CONNECTION_TO_NETWORK) {
            if (payload_length != 3u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            uint16_t network_number = (uint16_t)(
                ((uint16_t)npdu[apdu_offset] << 8) |
                npdu[apdu_offset + 1u]);
            if (network_number == 0u ||
                network_number == BACNET_BROADCAST_NETWORK)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            return reply_network_reject(layer, ingress_network, source,
                &decoded_source, network_number,
                NETWORK_REJECT_UNKNOWN_ERROR);
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_DISCONNECT_CONNECTION_TO_NETWORK) {
            if (payload_length != 2u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            uint16_t network_number = (uint16_t)(
                ((uint16_t)npdu[apdu_offset] << 8) |
                npdu[apdu_offset + 1u]);
            if (network_number == 0u ||
                network_number == BACNET_BROADCAST_NETWORK)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            return reply_network_reject(layer, ingress_network, source,
                &decoded_source, network_number,
                NETWORK_REJECT_UNKNOWN_ERROR);
        }
        if (npdu_data.network_message_type ==
                NETWORK_MESSAGE_NETWORK_NUMBER_IS) {
            if (payload_length != 3u ||
                (((uint16_t)npdu[apdu_offset] << 8) |
                    npdu[apdu_offset + 1u]) == 0u ||
                (((uint16_t)npdu[apdu_offset] << 8) |
                    npdu[apdu_offset + 1u]) == BACNET_BROADCAST_NETWORK ||
                npdu[apdu_offset + 2u] > 1u)
                return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
            if (destination.net != 0u || destination.len != 0u ||
                decoded_source.net != 0u || decoded_source.len != 0u)
                return AVIC_BACNET_NETWORK_OK;
            /* Niagara records a warning when the advertised network number
             * differs from the ingress port; it does not learn from this msg. */
            return AVIC_BACNET_NETWORK_OK;
        }
        /* Other network-layer messages are not APDUs. Consume unsupported
         * router-control messages rather than misdelivering them to Station. */
        return AVIC_BACNET_NETWORK_OK;
    }

    if (destination.net == 0u) {
        BACNET_ADDRESS local_source;
        if (layer->deliver == NULL)
            return AVIC_BACNET_NETWORK_NO_ROUTE;
        build_station_source(&local_source, ingress_network, source,
            &decoded_source);
        return layer->deliver(layer->deliver_context, &local_source,
            npdu, npdu_length)
            ? AVIC_BACNET_NETWORK_OK : AVIC_BACNET_NETWORK_DELIVERY_FAILED;
    }

    build_source_address(&routed_source, ingress_network, source,
        &decoded_source);

    if (destination.net == BACNET_BROADCAST_NETWORK) {
        int forwarding_failed = 0;
        int local_delivery_failed = 0;
        BACNET_ADDRESS local_source;

        /* Niagara's Network Layer routes a global broadcast independently
         * of local APDU consumption. A missing Station handler, or a local
         * handler failure, must not prevent delivery to the other ports. */
        if (layer->deliver != NULL) {
            build_station_source(&local_source, ingress_network, source,
                &decoded_source);
            if (!layer->deliver(layer->deliver_context, &local_source,
                    npdu, npdu_length))
                local_delivery_failed = 1;
        }
        if (npdu_data.hop_count <= 1u)
            return local_delivery_failed != 0
                ? AVIC_BACNET_NETWORK_DELIVERY_FAILED
                : AVIC_BACNET_NETWORK_OK;
        for (size_t i = 0u; i < layer->port_count; ++i) {
            avic_bacnet_network_layer_port *egress = &layer->ports[i];
            BACNET_ADDRESS broadcast;
            BACNET_ADDRESS global_destination;
            avic_bacnet_network_result send_result;
            if (egress->enabled == 0u ||
                egress->network_number == ingress_network)
                continue;
            memset(&broadcast, 0, sizeof(broadcast));
            memset(&global_destination, 0, sizeof(global_destination));
            global_destination.net = BACNET_BROADCAST_NETWORK;
            send_result = forward_one(egress, &broadcast, &routed_source,
                &npdu_data, npdu + apdu_offset, apdu_length,
                &global_destination, 1);
            if (send_result != AVIC_BACNET_NETWORK_OK)
                forwarding_failed = 1;
        }
        if (forwarding_failed != 0 || local_delivery_failed != 0)
            return AVIC_BACNET_NETWORK_DELIVERY_FAILED;
        return AVIC_BACNET_NETWORK_OK;
    }

    avic_bacnet_network_layer_port *egress =
        find_port(layer, destination.net);
    avic_bacnet_network_route *route = NULL;
    BACNET_ADDRESS link_destination;
    const BACNET_ADDRESS *routed_destination = NULL;
    int decrement_hop_count = 1;
    if (destination.len > MAX_MAC_LEN)
        return AVIC_BACNET_NETWORK_MALFORMED_NPDU;
    memset(&link_destination, 0, sizeof(link_destination));
    if (egress != NULL) {
        /* Never reflect a directly-connected DNET back onto its ingress
         * link. A router must not loop a packet onto the network it arrived
         * from; a remote DNET uses the learned-route path below instead. */
        if (egress->network_number == ingress_network)
            return AVIC_BACNET_NETWORK_NO_ROUTE;
        /* A directly connected DNET is delivered on its link without
         * consuming a router hop, matching Niagara's direct-port path. */
        decrement_hop_count = 0;
        link_destination.mac_len = destination.len;
        if (destination.len != 0u)
            memcpy(link_destination.mac, destination.adr, destination.len);
    } else {
        route = find_route(layer, destination.net);
        if (route == NULL) {
            avic_bacnet_network_route *known_route =
                find_route_any(layer, destination.net);
            if (known_route != NULL) {
                uint8_t reject_reason =
                    known_route->router_status == AVIC_BACNET_ROUTER_BUSY ?
                    NETWORK_REJECT_ROUTER_BUSY : NETWORK_REJECT_NO_ROUTE;
                return reply_network_reject(
                    layer, ingress_network, source, &routed_source,
                    destination.net, reject_reason);
            }
            avic_bacnet_network_layer_port *configured_direct =
                find_port_any(layer, destination.net);
            if (configured_direct != NULL &&
                configured_direct->enabled == 0u)
                return AVIC_BACNET_NETWORK_NO_ROUTE;
            if (npdu_data.hop_count <= 1u)
                return AVIC_BACNET_NETWORK_HOP_LIMIT;
            if (!queue_pending_npdu(layer, destination.net,
                    npdu, npdu_length, 1, ingress_network,
                    routed_source.net, source))
                return AVIC_BACNET_NETWORK_CAPACITY;
            (void)request_router_for_network(
                layer, destination.net, routed_source.net);
            return AVIC_BACNET_NETWORK_OK;
        }
        egress = find_port(layer, route->egress_network);
        if (egress == NULL) return AVIC_BACNET_NETWORK_NO_ROUTE;
        link_destination = route->next_hop;
        routed_destination = &destination;
    }
    return forward_one(egress, &link_destination, &routed_source,
        &npdu_data, npdu + apdu_offset, apdu_length, routed_destination,
        decrement_hop_count);
}

/*
 * The BACnet Stack's normal services pass an already encoded NPDU to
 * datalink_send_pdu(), while the Station COV transport historically passed
 * a raw APDU at that same hook. Accept both forms, but encode exactly once:
 * wrapping an NPDU again corrupts ReadProperty/WriteProperty responses.
 */
static int network_layer_build_packet(
    uint8_t *packet, unsigned packet_capacity,
    BACNET_ADDRESS *destination, const BACNET_ADDRESS *source_address,
    BACNET_NPDU_DATA *npdu_data, const uint8_t *pdu, unsigned pdu_length,
    int pdu_is_encoded)
{
    int header_length;
    if (packet == NULL || npdu_data == NULL ||
        (pdu_length != 0u && pdu == NULL))
        return 0;
    if (pdu_is_encoded != 0) {
        if (pdu_length < 2u || pdu_length > packet_capacity ||
            pdu[0] != 0x01u || (pdu[1] & 0x50u) != 0u ||
            (((pdu[1] & 0x80u) != 0u) !=
                (npdu_data->network_layer_message != 0u)))
            return 0;
        memcpy(packet, pdu, pdu_length);
        return (int)pdu_length;
    }
    header_length = npdu_encode_pdu(
        packet, destination, (BACNET_ADDRESS *)source_address, npdu_data);
    if (header_length <= 0 ||
        (unsigned)header_length + pdu_length > packet_capacity)
        return 0;
    if (pdu_length != 0u)
        memcpy(packet + header_length, pdu, pdu_length);
    return header_length + (int)pdu_length;
}
static int network_layer_send_payload(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length,
    int pdu_is_encoded)
{
    uint8_t packet[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    BACNET_ADDRESS local_destination;
    BACNET_ADDRESS link_destination;
    avic_bacnet_network_layer_port *egress = NULL;
    avic_bacnet_network_route *route = NULL;
    const BACNET_ADDRESS *source_address =
        layer != NULL && layer->local_source_address_set != 0u ?
        &layer->local_source_address : NULL;
    uint16_t encoded_length;
    int header_length;
    unsigned sent = 0u;
    if (layer == NULL || npdu_data == NULL ||
        (apdu_length != 0u && apdu == NULL) ||
        (destination != NULL &&
            (destination->mac_len > MAX_MAC_LEN ||
             destination->len > MAX_MAC_LEN)) ||
        apdu_length > sizeof(packet))
        return 0;
    if (source_address != NULL &&
        find_port(layer, source_address->net) == NULL)
        return 0;
    memset(&local_destination, 0, sizeof(local_destination));
    memset(&link_destination, 0, sizeof(link_destination));

    if (destination == NULL ||
        (destination->net == 0u && destination->mac_len == 0u)) {
        /* DNET 0 is a local-network broadcast, not a global broadcast. */
        uint16_t source_network = source_address != NULL ?
            source_address->net : 0u;
        if (source_network == 0u) {
            for (size_t i = 0u; i < layer->port_count; ++i) {
                if (layer->ports[i].enabled != 0u) {
                    source_network = layer->ports[i].network_number;
                    break;
                }
            }
        }
        egress = find_port(layer, source_network);
        if (egress == NULL) return 0;
        header_length = network_layer_build_packet(
            packet, sizeof(packet), NULL, source_address, npdu_data,
            apdu, apdu_length, pdu_is_encoded);
        if (header_length <= 0)
            return 0;
        encoded_length = (uint16_t)header_length;
        memset(&link_destination, 0, sizeof(link_destination));
        return egress->send(egress->context, &link_destination,
            packet, encoded_length) ? (int)encoded_length : 0;
    }

    if (destination->net == BACNET_BROADCAST_NETWORK &&
        destination->len == 0u) {
        /* DNET 0xFFFF is a global broadcast and is sent on every enabled
         * BACnet port while retaining the global DNET in the NPDU. */
        header_length = network_layer_build_packet(
            packet, sizeof(packet), destination, source_address, npdu_data,
            apdu, apdu_length, pdu_is_encoded);
        if (header_length <= 0)
            return 0;
        encoded_length = (uint16_t)header_length;
        for (size_t i = 0u; i < layer->port_count; ++i) {
            avic_bacnet_network_layer_port *port = &layer->ports[i];
            if (port->enabled != 0u &&
                port->send(port->context, &link_destination,
                    packet, encoded_length))
                sent += encoded_length;
        }
        return sent > (unsigned)INT_MAX ? INT_MAX : (int)sent;
    }

    local_destination = *destination;
    if (destination->net == 0u) {
        /* Unqualified local addresses use the Station's configured source
         * network, falling back to the first enabled port for legacy callers. */
        uint16_t source_network = source_address != NULL ?
            source_address->net : 0u;
        if (source_network == 0u) {
            for (size_t i = 0u; i < layer->port_count; ++i) {
                if (layer->ports[i].enabled != 0u) {
                    source_network = layer->ports[i].network_number;
                    break;
                }
            }
        }
        egress = find_port(layer, source_network);
        link_destination = local_destination;
    } else {
        egress = find_port(layer, destination->net);
        if (egress != NULL) {
            /* The destination is directly attached: DNET/DADR are not
             * repeated inside an NPDU on that same physical network. */
            local_destination.net = 0u;
            local_destination.len = 0u;
        } else {
            route = find_station_send_route(layer, destination->net);
            if (route != NULL) {
                /* Niagara distinguishes Station-originated requests from
                 * transit forwarding: Router-Busy blocks forwarded traffic,
                 * but does not suppress a request explicitly issued by the
                 * local Station through its configured next hop. */
                egress = find_port(layer, route->egress_network);
                link_destination = route->next_hop;
            }

        }
    }
    if (egress == NULL || egress->enabled == 0u) {
        if (destination->net == 0u ||
            destination->net == BACNET_BROADCAST_NETWORK)
            return 0;
        avic_bacnet_network_layer_port *configured_direct =
            find_port_any(layer, destination->net);
        if (configured_direct != NULL &&
            configured_direct->enabled == 0u)
            return 0;
        if (configured_direct != NULL)
            return 0;
        header_length = network_layer_build_packet(
            packet, sizeof(packet), &local_destination, source_address, npdu_data,
            apdu, apdu_length, pdu_is_encoded);
        if (header_length <= 0)
            return 0;
        encoded_length = (uint16_t)header_length;
        if (!queue_pending_npdu(
                layer, destination->net, packet, encoded_length,
                0, 0u,
                layer->local_source_address_set != 0u ?
                    layer->local_source_address.net : 0u,
                NULL))
            return 0;
        avic_bacnet_network_route *known_route =
            find_route_any(layer, destination->net);
        if (known_route == NULL ||
            known_route->router_status != AVIC_BACNET_ROUTER_BUSY)
            (void)request_router_for_network(layer, destination->net,
                layer->local_source_address_set != 0u ?
                    layer->local_source_address.net : 0u);
        /* Positive means accepted by the bounded pending queue, not yet
         * physically transmitted. This preserves datalink_send semantics. */
        return (int)encoded_length;
    }
    if (link_destination.mac_len == 0u)
        link_destination = local_destination;
    if (route != NULL &&
        route->router_status == AVIC_BACNET_ROUTER_NOT_CONNECTED)
        request_route_connection(route, egress);
    header_length = network_layer_build_packet(
        packet, sizeof(packet), &local_destination, source_address, npdu_data,
        apdu, apdu_length, pdu_is_encoded);
    if (header_length <= 0)
        return 0;
    encoded_length = (uint16_t)header_length;
    return egress->send(egress->context, &link_destination,
        packet, encoded_length) ? (int)encoded_length : 0;
}

int avic_bacnet_network_layer_send(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length)
{
    return network_layer_send_payload(
        layer, destination, npdu_data, apdu, apdu_length, 0);
}

int avic_bacnet_network_layer_send_npdu(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length)
{
    return network_layer_send_payload(
        layer, destination, npdu_data, npdu, npdu_length, 1);
}

static avic_bacnet_network_layer_port *destination_source_port(
    avic_bacnet_network_layer *layer,
    const BACNET_ADDRESS *destination)
{
    avic_bacnet_network_layer_port *port;
    avic_bacnet_network_route *route;
    if (layer == NULL || destination == NULL || destination->net == 0u ||
        destination->net == BACNET_BROADCAST_NETWORK)
        return NULL;

    port = find_port(layer, destination->net);
    if (port != NULL) return port;
    if (find_port_any(layer, destination->net) != NULL)
        return NULL; /* configured direct network is disabled */

    route = find_route_any(layer, destination->net);
    if (route == NULL) return NULL;
    return find_port(layer, route->egress_network);
}

static int rewrite_npdu_source_identity(
    uint8_t *output, unsigned output_capacity,
    const uint8_t *input, unsigned input_length,
    const BACNET_ADDRESS *source_address)
{
    BACNET_ADDRESS destination;
    BACNET_ADDRESS decoded_source;
    BACNET_NPDU_DATA npdu_data;
    int decoded_length;
    int header_length;
    unsigned payload_length;

    if (output == NULL || input == NULL || source_address == NULL ||
        input_length < 2u || input_length > output_capacity)
        return 0;
    decoded_length = bacnet_npdu_decode(
        input, (uint16_t)input_length, &destination,
        &decoded_source, &npdu_data);
    if (decoded_length <= 0 || npdu_data.network_layer_message != 0u)
        return 0;
    payload_length = input_length - (unsigned)decoded_length;
    header_length = npdu_encode_pdu(
        output, &destination, (BACNET_ADDRESS *)source_address, &npdu_data);
    if (header_length <= 0 ||
        (unsigned)header_length + payload_length > output_capacity)
        return 0;
    if (payload_length != 0u)
        memmove(output + header_length, input + decoded_length, payload_length);
    return header_length + (int)payload_length;
}

static int send_with_destination_source(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *payload,
    unsigned payload_length,
    int payload_is_npdu)
{
    avic_bacnet_network_layer_port *port =
        destination_source_port(layer, destination);
    BACNET_ADDRESS previous_source;
    unsigned previous_source_set;
    int result;

    if (port == NULL) {
        /* Unknown remote DNETs must retain the Station identity while
         * Who-Is-Router discovery is broadcast and the original NPDU queued. */
        return payload_is_npdu ?
            avic_bacnet_network_layer_send_npdu(
                layer, destination, npdu_data, payload, payload_length) :
            avic_bacnet_network_layer_send(
                layer, destination, npdu_data, payload, payload_length);
    }
    if (port->source_address_set == 0u) return 0;

    previous_source = layer->local_source_address;
    previous_source_set = layer->local_source_address_set;
    layer->local_source_address = port->source_address;
    layer->local_source_address_set = 1u;
    if (payload_is_npdu != 0) {
        uint8_t rewritten_npdu[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
        int rewritten_length = rewrite_npdu_source_identity(
            rewritten_npdu, sizeof(rewritten_npdu), payload,
            payload_length, &port->source_address);
        if (rewritten_length <= 0) {
            layer->local_source_address = previous_source;
            layer->local_source_address_set = previous_source_set;
            return 0;
        }
        result = avic_bacnet_network_layer_send_npdu(
            layer, destination, npdu_data, rewritten_npdu,
            (unsigned)rewritten_length);
    } else {
        result = avic_bacnet_network_layer_send(
            layer, destination, npdu_data, payload, payload_length);
    }
    layer->local_source_address = previous_source;
    layer->local_source_address_set = previous_source_set;
    return result;
}

int avic_bacnet_network_layer_send_to_destination(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length)
{
    return send_with_destination_source(
        layer, destination, npdu_data, apdu, apdu_length, 0);
}

int avic_bacnet_network_layer_send_npdu_to_destination(
    avic_bacnet_network_layer *layer,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length)
{
    return send_with_destination_source(
        layer, destination, npdu_data, npdu, npdu_length, 1);
}

int avic_bacnet_network_layer_send_from_network(
    avic_bacnet_network_layer *layer,
    uint16_t source_network,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length)
{
    avic_bacnet_network_layer_port *port;
    BACNET_ADDRESS previous_source;
    unsigned previous_source_set;
    int result;
    if (layer == NULL || source_network == 0u ||
        source_network == BACNET_BROADCAST_NETWORK)
        return 0;
    port = find_port(layer, source_network);
    if (port == NULL || port->source_address_set == 0u)
        return 0;
    /* The Worker is single-threaded and APDU response dispatch is
     * synchronous. Scope the ingress identity to this send and restore the
     * Station-originated identity before the next independent command. */
    previous_source = layer->local_source_address;
    previous_source_set = layer->local_source_address_set;
    layer->local_source_address = port->source_address;
    layer->local_source_address_set = 1u;
    result = avic_bacnet_network_layer_send(
        layer, destination, npdu_data, apdu, apdu_length);
    layer->local_source_address = previous_source;
    layer->local_source_address_set = previous_source_set;
    return result;
}

int avic_bacnet_network_layer_send_npdu_from_network(
    avic_bacnet_network_layer *layer,
    uint16_t source_network,
    BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *npdu,
    unsigned npdu_length)
{
    avic_bacnet_network_layer_port *port;
    BACNET_ADDRESS previous_source;
    unsigned previous_source_set;
    int result;
    if (layer == NULL || source_network == 0u ||
        source_network == BACNET_BROADCAST_NETWORK)
        return 0;
    port = find_port(layer, source_network);
    if (port == NULL || port->source_address_set == 0u)
        return 0;
    previous_source = layer->local_source_address;
    previous_source_set = layer->local_source_address_set;
    layer->local_source_address = port->source_address;
    layer->local_source_address_set = 1u;
    result = avic_bacnet_network_layer_send_npdu(
        layer, destination, npdu_data, npdu, npdu_length);
    layer->local_source_address = previous_source;
    layer->local_source_address_set = previous_source_set;
    return result;
}


int avic_bacnet_network_layer_send_local_broadcast_all_ports(
    avic_bacnet_network_layer *layer,
    BACNET_NPDU_DATA *npdu_data,
    const uint8_t *apdu,
    unsigned apdu_length)
{
    uint8_t packet[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    int header_length;
    uint16_t packet_length;
    unsigned sent = 0u;
    if (layer == NULL || npdu_data == NULL ||
        (apdu_length != 0u && apdu == NULL) ||
        apdu_length > sizeof(packet) - 16u)
        return 0;
    /* This is a Station-originated local broadcast on each enabled link.
     * SNET/SADR identify a routed source, not the local source identity of
     * whichever port happens to be configured as the Station default. */
    header_length = npdu_encode_pdu(packet, NULL, NULL, npdu_data);
    if (header_length <= 0 ||
        (unsigned)header_length + apdu_length > sizeof(packet))
        return 0;
    if (apdu_length != 0u)
        memcpy(packet + header_length, apdu, apdu_length);
    packet_length = (uint16_t)((unsigned)header_length + apdu_length);
    BACNET_ADDRESS broadcast;
    memset(&broadcast, 0, sizeof(broadcast));
    for (size_t i = 0u; i < layer->port_count; ++i) {
        avic_bacnet_network_layer_port *port = &layer->ports[i];
        if (port->enabled != 0u &&
            port->send(port->context, &broadcast, packet, packet_length))
            sent += packet_length;
    }
    return sent > (unsigned)INT_MAX ? INT_MAX : (int)sent;
}

const char *avic_bacnet_network_result_string(
    avic_bacnet_network_result result)
{
    switch (result) {
    case AVIC_BACNET_NETWORK_OK: return "ok";
    case AVIC_BACNET_NETWORK_INVALID_ARGUMENT: return "invalid-argument";
    case AVIC_BACNET_NETWORK_CAPACITY: return "capacity-exceeded";
    case AVIC_BACNET_NETWORK_DUPLICATE_NETWORK: return "duplicate-network";
    case AVIC_BACNET_NETWORK_NO_ROUTE: return "no-route";
    case AVIC_BACNET_NETWORK_MALFORMED_NPDU: return "malformed-npdu";
    case AVIC_BACNET_NETWORK_HOP_LIMIT: return "hop-limit-exceeded";
    case AVIC_BACNET_NETWORK_DELIVERY_FAILED: return "delivery-failed";
    default: return "unknown";
    }
}
